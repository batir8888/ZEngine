//! Frame-rate cap. Frame slots sit on a fixed grid of deadlines, so time spent outside `wait` does not
//! stretch the period. A late frame restarts the grid immediately, without an extra period. The wait sleeps
//! (std uses a high-resolution timer on Windows) and spins only the last fraction of a millisecond.

use std::time::{Duration, Instant};

#[derive(Debug, Default)]
pub struct FrameLimiter {
    deadline: Option<Instant>,
}

impl FrameLimiter {
    pub fn new() -> Self {
        Self::default()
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

    /// Waits for the next frame slot; `fps <= 0` means no cap.
    pub fn wait(&mut self, fps: f64) {
        let Some(deadline) = self.next_slot(Instant::now(), fps) else {
            self.reset();
            return;
        };
        let guard = Self::sleep_guard(fps);
        loop {
            let now = Instant::now();
            if now >= deadline {
                // Preserve the grid for ordinary timer jitter, but do not follow a significant
                // oversleep with a burst of catch-up frames.
                self.deadline = Some(if now - deadline > Duration::from_micros(500) { now } else { deadline });
                break;
            }
            let left = deadline - now;
            if left > Duration::from_micros(800) {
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
