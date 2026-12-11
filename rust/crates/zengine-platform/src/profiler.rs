//! Lightweight CPU profiler: named scopes accumulated per frame with a short history.
//!
//! ```ignore
//! let _p = zengine_platform::profile!("Physics");
//! ```
//!
//! Scopes nest: a track remembers the scope that enclosed it when it was first seen (`Track::parent`), so the
//! Profiler window can show a call tree with self times. Tracks also count their calls per frame.

use std::cell::RefCell;
use std::fmt::Write as _;
use std::sync::{LazyLock, Mutex, MutexGuard};
use std::time::Instant;

use zengine_core::FastMap;

pub const HISTORY: usize = 240;

#[derive(Clone, Debug)]
pub struct Track {
    pub name: &'static str,
    /// The scope that enclosed this one when it was first recorded (`None` at the top level).
    pub parent: Option<&'static str>,
    /// Ring buffer, milliseconds per frame.
    pub history: Vec<f32>,
    /// Ring buffer, calls per frame (same slots as `history`).
    pub calls: Vec<u32>,
    pub last: f32,
    pub last_calls: u32,
    /// Over the frames recorded since the track appeared (at most `HISTORY`).
    pub average: f32,
    pub peak: f32,
    /// Current frame.
    pub accum: f64,
    pub accum_calls: u32,
    /// Frames recorded since the track appeared or the last reset.
    samples: usize,
    /// Running sum of `history` values for O(1) average updates.
    history_sum: f64,
}

#[derive(Default)]
pub struct Profiler {
    index: FastMap<&'static str, usize>,
    /// Stable order of first use.
    tracks: Vec<Track>,
    write_index: usize,
    frames: u64,
}

static INSTANCE: LazyLock<Mutex<Profiler>> = LazyLock::new(Default::default);

thread_local! {
    /// Names of the scopes open on this thread, innermost last.
    static STACK: RefCell<Vec<&'static str>> = const { RefCell::new(Vec::new()) };
}

impl Profiler {
    pub fn get() -> MutexGuard<'static, Profiler> {
        INSTANCE.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Adds time to a top-level track (one call).
    pub fn add(&mut self, name: &'static str, ms: f64) {
        self.add_in(name, None, ms);
    }

    /// Adds time to a track nested in `parent` (the parent is remembered the first time the track is seen).
    pub fn add_in(&mut self, name: &'static str, parent: Option<&'static str>, ms: f64) {
        let i = *self.index.entry(name).or_insert_with(|| {
            self.tracks.push(Track {
                name,
                parent: parent.filter(|p| *p != name),
                history: vec![0.0; HISTORY],
                calls: vec![0; HISTORY],
                last: 0.0,
                last_calls: 0,
                average: 0.0,
                peak: 0.0,
                accum: 0.0,
                accum_calls: 0,
                samples: 0,
                history_sum: 0.0,
            });
            self.tracks.len() - 1
        });
        let t = &mut self.tracks[i];
        t.accum += ms;
        t.accum_calls += 1;
    }

    /// Call once per frame (editor main loop / player loop); closes the current frame.
    pub fn next_frame(&mut self) {
        for t in &mut self.tracks {
            let v = t.accum as f32;
            let old = t.history[self.write_index];
            t.history[self.write_index] = v;
            t.calls[self.write_index] = t.accum_calls;
            t.last = v;
            t.last_calls = t.accum_calls;
            t.accum = 0.0;
            t.accum_calls = 0;
            t.samples = (t.samples + 1).min(HISTORY);
            // Maintain running sum in O(1); resync periodically when ring wraps to prevent float drift.
            if self.write_index == 0 {
                t.history_sum = t.history.iter().map(|&h| h as f64).sum();
            } else {
                t.history_sum = (t.history_sum - old as f64 + v as f64).max(0.0);
            }
            t.average = (t.history_sum / t.samples as f64) as f32;
            if v >= t.peak {
                t.peak = v;
            } else if old >= t.peak {
                t.peak = t.history.iter().copied().fold(0.0, f32::max);
            }
        }
        self.write_index = (self.write_index + 1) % HISTORY;
        self.frames += 1;
    }

    /// Drops what was measured in the current frame without recording it (a paused profiler calls this instead of
    /// `next_frame`, so resuming does not record the whole pause as one frame).
    pub fn discard_frame(&mut self) {
        for t in &mut self.tracks {
            t.accum = 0.0;
            t.accum_calls = 0;
        }
    }

    pub fn tracks(&self) -> &[Track] {
        &self.tracks
    }
    pub fn track(&self, name: &str) -> Option<&Track> {
        self.index.get(name).map(|&i| &self.tracks[i])
    }
    pub fn write_index(&self) -> usize {
        self.write_index
    }
    pub fn frames(&self) -> u64 {
        self.frames
    }
    /// Frames of history that hold data (at most `HISTORY`).
    pub fn recorded(&self) -> usize {
        (self.frames as usize).min(HISTORY)
    }
    /// History slot of the frame `ago` frames before the newest recorded one (0 = newest).
    pub fn slot(&self, ago: usize) -> usize {
        (self.write_index + HISTORY - 1 - ago % HISTORY) % HISTORY
    }

    pub fn reset(&mut self) {
        for t in &mut self.tracks {
            t.history.fill(0.0);
            t.calls.fill(0);
            t.accum = 0.0;
            t.accum_calls = 0;
            t.last = 0.0;
            t.last_calls = 0;
            t.average = 0.0;
            t.peak = 0.0;
            t.samples = 0;
            t.history_sum = 0.0;
        }
        self.frames = 0;
    }

    /// The recorded history as CSV: a row per frame (oldest first), a column per track (milliseconds).
    pub fn to_csv(&self) -> String {
        let mut s = String::from("frame");
        for t in &self.tracks {
            let _ = write!(s, ",{}", t.name.replace(',', ";"));
        }
        s.push('\n');
        let n = self.recorded();
        let first = self.frames - n as u64;
        for k in 0..n {
            let slot = self.slot(n - 1 - k);
            let _ = write!(s, "{}", first + k as u64);
            for t in &self.tracks {
                let _ = write!(s, ",{:.4}", t.history[slot]);
            }
            s.push('\n');
        }
        s
    }
}

/// Adds the time until drop to the named track, nested in the scope open on this thread.
pub struct Scope {
    name: &'static str,
    parent: Option<&'static str>,
    start: Instant,
}

impl Scope {
    pub fn new(name: &'static str) -> Self {
        let parent = STACK.with(|s| {
            let mut s = s.borrow_mut();
            let p = s.last().copied();
            s.push(name);
            p
        });
        Self { name, parent, start: Instant::now() }
    }
}

impl Drop for Scope {
    fn drop(&mut self) {
        let ms = self.start.elapsed().as_secs_f64() * 1000.0;
        STACK.with(|s| {
            let mut s = s.borrow_mut();
            // Scopes drop in reverse order; tolerate one dropped out of order.
            if let Some(i) = s.iter().rposition(|n| *n == self.name) {
                s.remove(i);
            }
        });
        Profiler::get().add_in(self.name, self.parent, ms);
    }
}

#[macro_export]
macro_rules! profile {
    ($name:expr) => {
        $crate::profiler::Scope::new($name)
    };
}

/// Resident memory of the process in megabytes (0 when unavailable).
#[cfg(windows)]
pub fn process_memory_mb() -> f64 {
    use windows_sys::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    let mut pmc: PROCESS_MEMORY_COUNTERS = unsafe { std::mem::zeroed() };
    pmc.cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
    // SAFETY: `pmc` is a properly sized, writable struct.
    if unsafe { GetProcessMemoryInfo(GetCurrentProcess(), &mut pmc, pmc.cb) } != 0 {
        pmc.WorkingSetSize as f64 / (1024.0 * 1024.0)
    } else {
        0.0
    }
}

#[cfg(windows)]
fn process_times() -> Option<(u64, u64, u64)> {
    use windows_sys::Win32::Foundation::FILETIME;
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};
    let z = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
    let (mut created, mut exited, mut kernel, mut user) = (z, z, z, z);
    // SAFETY: four writable FILETIMEs.
    if unsafe { GetProcessTimes(GetCurrentProcess(), &mut created, &mut exited, &mut kernel, &mut user) } == 0 {
        return None;
    }
    let t = |f: &FILETIME| ((f.dwHighDateTime as u64) << 32) | f.dwLowDateTime as u64;
    Some((t(&created), t(&kernel), t(&user)))
}

/// Milliseconds from process creation until now (C++ `BenchRecorder::ProcessUptimeMs`; 0 when unavailable).
#[cfg(windows)]
pub fn process_uptime_ms() -> f64 {
    use windows_sys::Win32::Foundation::FILETIME;
    use windows_sys::Win32::System::SystemInformation::GetSystemTimePreciseAsFileTime;
    let Some((created, _, _)) = process_times() else { return 0.0 };
    let mut now = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
    // SAFETY: writable FILETIME.
    unsafe { GetSystemTimePreciseAsFileTime(&mut now) };
    let now = ((now.dwHighDateTime as u64) << 32) | now.dwLowDateTime as u64;
    now.saturating_sub(created) as f64 / 10000.0
}

/// CPU time (user + kernel, all threads) the process has used so far, in milliseconds.
#[cfg(windows)]
pub fn process_cpu_ms() -> f64 {
    process_times().map_or(0.0, |(_, k, u)| (k + u) as f64 / 10000.0)
}

/// Fields of /proc/self/stat after the command name (field 3 = index 0).
#[cfg(not(windows))]
fn proc_stat_fields() -> Vec<String> {
    let Ok(s) = std::fs::read_to_string("/proc/self/stat") else { return Vec::new() };
    let Some(i) = s.rfind(')') else { return Vec::new() };
    s[i + 1..].split_whitespace().map(str::to_owned).collect()
}

/// Clock ticks per second of /proc (USER_HZ, 100 on the supported targets).
#[cfg(not(windows))]
const CLK_TCK: f64 = 100.0;

#[cfg(not(windows))]
pub fn process_uptime_ms() -> f64 {
    // Process start (clock ticks since boot, field 22) against the machine's uptime.
    let f = proc_stat_fields();
    let Some(start) = f.get(19).and_then(|v| v.parse::<f64>().ok()) else { return 0.0 };
    let up = std::fs::read_to_string("/proc/uptime")
        .ok()
        .and_then(|s| s.split_whitespace().next().and_then(|v| v.parse::<f64>().ok()))
        .unwrap_or(0.0);
    ((up - start / CLK_TCK) * 1000.0).max(0.0)
}

#[cfg(not(windows))]
pub fn process_cpu_ms() -> f64 {
    // utime and stime (fields 14 and 15).
    let f = proc_stat_fields();
    let t = |i: usize| f.get(i).and_then(|v| v.parse::<f64>().ok()).unwrap_or(0.0);
    (t(11) + t(12)) / CLK_TCK * 1000.0
}

/// In a browser: the module's linear memory, which grows to the most the game ever held and never shrinks.
#[cfg(target_os = "emscripten")]
pub fn process_memory_mb() -> f64 {
    core::arch::wasm32::memory_size::<0>() as f64 * 65536.0 / (1024.0 * 1024.0)
}

#[cfg(not(any(windows, target_os = "emscripten")))]
pub fn process_memory_mb() -> f64 {
    // /proc/self/statm: size resident shared ... in pages (4 KiB on the supported targets).
    let Ok(s) = std::fs::read_to_string("/proc/self/statm") else { return 0.0 };
    let resident: f64 = s.split_whitespace().nth(1).and_then(|v| v.parse().ok()).unwrap_or(0.0);
    resident * 4096.0 / (1024.0 * 1024.0)
}
