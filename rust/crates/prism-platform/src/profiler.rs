//! Lightweight CPU profiler: named scopes accumulated per frame with a short history.
//!
//! ```ignore
//! let _p = prism_platform::profile!("Physics");
//! ```

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex, MutexGuard};
use std::time::Instant;

pub const HISTORY: usize = 240;

#[derive(Clone, Debug)]
pub struct Track {
    pub name: &'static str,
    /// Ring buffer, milliseconds per frame.
    pub history: Vec<f32>,
    pub last: f32,
    pub average: f32,
    pub peak: f32,
    /// Current frame.
    pub accum: f64,
}

#[derive(Default)]
pub struct Profiler {
    index: HashMap<&'static str, usize>,
    /// Stable order of first use.
    tracks: Vec<Track>,
    write_index: usize,
    frames: u64,
}

static INSTANCE: LazyLock<Mutex<Profiler>> = LazyLock::new(Default::default);

impl Profiler {
    pub fn get() -> MutexGuard<'static, Profiler> {
        INSTANCE.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn add(&mut self, name: &'static str, ms: f64) {
        let i = *self.index.entry(name).or_insert_with(|| {
            self.tracks.push(Track {
                name,
                history: vec![0.0; HISTORY],
                last: 0.0,
                average: 0.0,
                peak: 0.0,
                accum: 0.0,
            });
            self.tracks.len() - 1
        });
        self.tracks[i].accum += ms;
    }

    /// Call once per frame (editor main loop / player loop); closes the current frame.
    pub fn next_frame(&mut self) {
        for t in &mut self.tracks {
            let v = t.accum as f32;
            t.accum = 0.0;
            t.history[self.write_index] = v;
            t.last = v;
            // Average and peak over the visible history.
            let sum: f64 = t.history.iter().map(|&h| h as f64).sum();
            t.average = (sum / HISTORY as f64) as f32;
            t.peak = t.history.iter().copied().fold(0.0, f32::max);
        }
        self.write_index = (self.write_index + 1) % HISTORY;
        self.frames += 1;
    }

    pub fn tracks(&self) -> &[Track] {
        &self.tracks
    }
    pub fn write_index(&self) -> usize {
        self.write_index
    }
    pub fn frames(&self) -> u64 {
        self.frames
    }

    pub fn reset(&mut self) {
        for t in &mut self.tracks {
            t.history.fill(0.0);
            t.accum = 0.0;
            t.last = 0.0;
            t.average = 0.0;
            t.peak = 0.0;
        }
        self.frames = 0;
    }
}

/// Adds the time until drop to the named track.
pub struct Scope {
    name: &'static str,
    start: Instant,
}

impl Scope {
    pub fn new(name: &'static str) -> Self {
        Self { name, start: Instant::now() }
    }
}

impl Drop for Scope {
    fn drop(&mut self) {
        let ms = self.start.elapsed().as_secs_f64() * 1000.0;
        Profiler::get().add(self.name, ms);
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

#[cfg(not(windows))]
pub fn process_memory_mb() -> f64 {
    // /proc/self/statm: size resident shared ... in pages (4 KiB on the supported targets).
    let Ok(s) = std::fs::read_to_string("/proc/self/statm") else { return 0.0 };
    let resident: f64 = s.split_whitespace().nth(1).and_then(|v| v.parse().ok()).unwrap_or(0.0);
    resident * 4096.0 / (1024.0 * 1024.0)
}
