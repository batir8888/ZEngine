//! Frame-rate cap. Frame slots sit on a fixed grid of deadlines, so time spent outside `wait` does not
//! stretch the period. A late frame restarts the grid immediately, without an extra period. The wait sleeps
//! (std uses a high-resolution timer on Windows) and spins only the last fraction of a millisecond.
//!
//! Rare oversleep spikes (> 1.5 ms past the deadline) are classified via OS thread CPU time into scheduler
//! preemptions (the thread slept/waited off-CPU while the OS held the core) versus CPU/spin contention, and
//! surfaced as profiler counters (`Wait.FrameLimiter.*`) without hot-path overhead on normal frames.

use std::time::{Duration, Instant};

/// Oversleep threshold beyond the target deadline (1.5 ms) treated as a frame-pacing spike.
pub const OVERSLEEP_SPIKE_US: u64 = 1_500;

/// Diagnostic counters collected by [`FrameLimiter`] to separate OS scheduler stalls from spin contention.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FrameLimiterStats {
    /// Total calls to [`FrameLimiter::wait`] with a positive target FPS.
    pub wait_calls: u64,
    /// Number of wakeups that exceeded the deadline by at least [`OVERSLEEP_SPIKE_US`] microseconds.
    pub oversleep_count: u64,
    /// Oversleep spikes where the thread consumed `< oversleep / 2` CPU time (OS scheduler delay / preemption).
    pub scheduler_preemptions: u64,
    /// Oversleep spikes where the thread consumed `>= oversleep / 2` CPU time (CPU / spin contention).
    pub spin_contentions: u64,
    /// Worst observed oversleep past the deadline in microseconds.
    pub max_oversleep_us: u64,
    /// Most recent oversleep past the deadline in microseconds.
    pub last_oversleep_us: u64,
}

#[derive(Debug, Default)]
pub struct FrameLimiter {
    deadline: Option<Instant>,
    stats: FrameLimiterStats,
}

impl FrameLimiter {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn stats(&self) -> FrameLimiterStats {
        self.stats
    }

    pub fn reset_stats(&mut self) {
        self.stats = FrameLimiterStats::default();
    }

    fn next_slot(&self, now: Instant, fps: f64) -> Option<Instant> {
        let period = Duration::try_from_secs_f64(1.0 / fps).ok()?;
        if period.is_zero() {
            return None;
        }
        let target = self.deadline.unwrap_or(now).checked_add(period)?;
        Some(target.max(now))
    }

    // At 144 Hz on Windows a 0.75 ms guard absorbed most late wakeups. Keep the
    // old guard for low-power caps and taper the extra spin at high refresh rates.
    fn sleep_guard(fps: f64) -> Duration {
        let base = Duration::from_micros(500);
        if cfg!(windows) && fps >= 60. {
            Duration::from_secs_f64(1. / (8. * fps)).clamp(base, Duration::from_micros(750))
        } else {
            base
        }
    }

    fn record_oversleep(&mut self, over_us: u64, cpu_delta_us: Option<u64>) {
        self.stats.last_oversleep_us = over_us;
        if over_us > self.stats.max_oversleep_us {
            self.stats.max_oversleep_us = over_us;
        }
        if over_us < OVERSLEEP_SPIKE_US {
            return;
        }
        self.stats.oversleep_count += 1;
        let is_spin = cpu_delta_us.is_some_and(|cpu| cpu.saturating_mul(2) >= over_us);
        if is_spin {
            self.stats.spin_contentions += 1;
        } else {
            self.stats.scheduler_preemptions += 1;
        }
        let mut prof = crate::Profiler::get();
        prof.set_counter("Wait.FrameLimiter.OversleepUs", over_us as f64);
        prof.set_counter("Wait.FrameLimiter.Preemptions", self.stats.scheduler_preemptions as f64);
        prof.set_counter("Wait.FrameLimiter.SpinContentions", self.stats.spin_contentions as f64);
    }

    /// Waits for the next frame slot; `fps <= 0` means no cap.
    pub fn wait(&mut self, fps: f64) {
        let start = Instant::now();
        let Some(deadline) = self.next_slot(start, fps) else {
            self.reset();
            return;
        };
        self.stats.wait_calls += 1;
        let guard = Self::sleep_guard(fps);
        let mut cpu_before: Option<u64> = None;
        loop {
            let now = Instant::now();
            if now >= deadline {
                let over = now - deadline;
                let over_us = over.as_micros() as u64;
                if over_us >= OVERSLEEP_SPIKE_US {
                    let cpu_delta = cpu_before.and_then(|b| current_thread_cpu_us().map(|a| a.saturating_sub(b)));
                    self.record_oversleep(over_us, cpu_delta);
                } else {
                    self.stats.last_oversleep_us = over_us;
                    if over_us > self.stats.max_oversleep_us {
                        self.stats.max_oversleep_us = over_us;
                    }
                }
                // Preserve the grid for ordinary timer jitter, but do not follow a significant
                // oversleep with a burst of catch-up frames.
                self.deadline = Some(if over > Duration::from_micros(500) { now } else { deadline });
                break;
            }
            let left = deadline - now;
            if left > Duration::from_micros(800) {
                if cpu_before.is_none() {
                    cpu_before = current_thread_cpu_us();
                }
                std::thread::sleep(left - guard);
            } else {
                std::hint::spin_loop();
            }
        }
    }

    pub fn reset(&mut self) {
        self.deadline = None;
    }
}

/// Returns total kernel + user CPU time consumed by the calling thread in microseconds, when available from the OS.
fn current_thread_cpu_us() -> Option<u64> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::FILETIME;
        use windows_sys::Win32::System::Threading::{GetCurrentThread, GetThreadTimes};
        let mut creation = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
        let mut exit = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
        let mut kernel = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
        let mut user = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
        // SAFETY: `GetCurrentThread()` returns a pseudo-handle valid for the calling thread and all out-pointers are valid.
        let ok = unsafe { GetThreadTimes(GetCurrentThread(), &mut creation, &mut exit, &mut kernel, &mut user) };
        if ok == 0 {
            return None;
        }
        let ft = |f: FILETIME| ((f.dwHighDateTime as u64) << 32) | (f.dwLowDateTime as u64);
        Some(ft(kernel).saturating_add(ft(user)) / 10)
    }
    #[cfg(all(unix, not(target_os = "emscripten")))]
    {
        let mut ts = libc::timespec { tv_sec: 0, tv_nsec: 0 };
        // SAFETY: `ts` is a valid mutable pointer for `clock_gettime`.
        if unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut ts) } != 0 {
            return None;
        }
        Some((ts.tv_sec.max(0) as u64).saturating_mul(1_000_000).saturating_add((ts.tv_nsec.max(0) as u64) / 1_000))
    }
    #[cfg(target_os = "emscripten")]
    {
        None
    }
}

#[test]
fn sleep_guard_limits_active_wait_at_low_and_high_caps() {
    let base = Duration::from_micros(500);
    assert_eq!(FrameLimiter::sleep_guard(10.), base);
    assert_eq!(FrameLimiter::sleep_guard(30.), base);
    assert_eq!(FrameLimiter::sleep_guard(144.), if cfg!(windows) { Duration::from_micros(750) } else { base });
    assert_eq!(FrameLimiter::sleep_guard(200.), if cfg!(windows) { Duration::from_micros(625) } else { base });
    assert_eq!(FrameLimiter::sleep_guard(360.), base);
}

#[test]
fn missed_slots_do_not_add_a_second_wait_or_cause_a_catch_up_burst() {
    let start = Instant::now();
    let mut limiter = FrameLimiter::new();
    let period = Duration::from_millis(10);
    let normal = limiter.next_slot(start, 100.).unwrap();
    assert_eq!(normal, start + period);
    limiter.deadline = Some(normal);
    assert_eq!(limiter.next_slot(normal + period / 2, 100.), Some(normal + period));
    for late in [period, period + period / 2, period * 3, Duration::from_secs(2)] {
        assert_eq!(limiter.next_slot(normal + late, 100.), Some(normal + late));
    }
    let delayed = normal + period * 3;
    limiter.deadline = limiter.next_slot(delayed, 100.);
    assert_eq!(limiter.next_slot(delayed + period / 2, 100.), Some(delayed + period));
    assert_eq!(limiter.next_slot(delayed, 200.), Some(delayed + period / 2));
    for fps in [0., -1., f64::NAN, f64::INFINITY] {
        assert!(limiter.next_slot(delayed, fps).is_none());
    }
}

#[test]
fn oversleep_classification_separates_scheduler_preemption_and_spin_contention() {
    let mut limiter = FrameLimiter::new();
    // Normal wakeup (< 1.5 ms) updates max/last without flagging a spike.
    limiter.record_oversleep(400, Some(10));
    assert_eq!(limiter.stats().oversleep_count, 0);
    assert_eq!(limiter.stats().max_oversleep_us, 400);

    // 12.99 ms oversleep with only 0.2 ms of thread CPU time -> OS scheduler preemption.
    limiter.record_oversleep(12_990, Some(200));
    assert_eq!(limiter.stats().oversleep_count, 1);
    assert_eq!(limiter.stats().scheduler_preemptions, 1);
    assert_eq!(limiter.stats().spin_contentions, 0);
    assert_eq!(limiter.stats().max_oversleep_us, 12_990);

    // 3.0 ms oversleep with 2.4 ms of thread CPU time -> CPU / spin contention.
    limiter.record_oversleep(3_000, Some(2_400));
    assert_eq!(limiter.stats().oversleep_count, 2);
    assert_eq!(limiter.stats().scheduler_preemptions, 1);
    assert_eq!(limiter.stats().spin_contentions, 1);
    assert_eq!(limiter.stats().last_oversleep_us, 3_000);

    limiter.reset_stats();
    assert_eq!(limiter.stats(), FrameLimiterStats::default());
}

#[test]
fn thread_cpu_time_is_monotonic_on_desktop() {
    if let (Some(t0), Some(t1)) = (current_thread_cpu_us(), current_thread_cpu_us()) {
        assert!(t1 >= t0);
    }
}
