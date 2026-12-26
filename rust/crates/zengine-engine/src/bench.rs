//! Benchmark recorder (C++ Bench.h / Bench.cpp): frame times and profiler tracks over a measured window,
//! written as JSON.
//!
//! ```ignore
//! let mut bench = BenchRecorder::new("Meshes5k", 120, 600); // warm-up frames, measured frames
//! loop { /* frame */ Profiler::get().next_frame(); bench.end_frame(); if bench.done() { break } }
//! bench.set("drawCalls", json!(n)); write(path, bench.result());
//! ```
//!
//! The C++ recorder also kept the display awake and flagged results taken while the display was off
//! (`SetThreadExecutionState` / power notifications); that part is not ported (see the crate docs).

use std::collections::BTreeMap;
use std::time::Instant;

use serde_json::{Map, json};
use zengine_core::Json;
use zengine_platform::Profiler;
use zengine_platform::profiler::{process_cpu_ms, process_uptime_ms};

use crate::Engine;

/// A frame slower than this counts as a long frame (tells a one-off hitch apart from a slow average).
const LONG_FRAME_MS: f32 = 50.0;

pub struct BenchRecorder {
    name: String,
    warmup: i32,
    measured: i32,
    frame: i32,
    last: Instant,
    started: bool,
    frame_ms: Vec<f32>,
    tracks: BTreeMap<String, Vec<f32>>,
    pending_gpu: std::collections::VecDeque<u64>,
    long_frames: i32,
    slowest: Map<String, Json>,
    cpu_start_ms: f64,
    cpu_end_ms: f64,
    last_cpu_ms: f64,
    measure_start: Instant,
    measure_end: Instant,
    extra: Map<String, Json>,
}

fn summary(mut v: Vec<f32>) -> Map<String, Json> {
    let mut j = Map::new();
    if v.is_empty() {
        return j;
    }
    v.sort_by(f32::total_cmp);
    let sum: f64 = v.iter().map(|&x| x as f64).sum();
    let pct = |p: f64| v[(v.len() - 1).min((p * (v.len() - 1) as f64 + 0.5) as usize)] as f64;
    j.insert("avg".into(), json!(sum / v.len() as f64));
    j.insert("p50".into(), json!(pct(0.50)));
    j.insert("p95".into(), json!(pct(0.95)));
    j.insert("p99".into(), json!(pct(0.99)));
    if let Some(&max) = v.last() {
        j.insert("max".into(), json!(max as f64));
    }
    j
}

// Timestamp queries patch the submitting frame's history after next_frame has already reset Track::last.
// Retire slots in batches, well before the profiler ring wraps. Never count an outstanding query as zero.
fn gpu_samples(prof: &Profiler, ids: impl Iterator<Item = u64>, tracks: &mut BTreeMap<String, Vec<f32>>) {
    for frame in ids {
        let Some(ago) = prof.frames().checked_sub(frame + 1) else { continue };
        if ago >= prof.recorded() as u64 {
            continue;
        }
        let slot = prof.slot(ago as usize);
        for t in prof.tracks().iter().filter(|t| t.is_gpu && t.calls[slot] != 0) {
            tracks.entry(t.name.to_owned()).or_default().push(t.history[slot]);
        }
    }
}

impl BenchRecorder {
    pub fn new(name: &str, warmup_frames: i32, measured_frames: i32) -> Self {
        let now = Instant::now();
        let measured = measured_frames.max(1);
        Self {
            name: name.to_owned(),
            warmup: warmup_frames.max(0),
            measured,
            frame: 0,
            last: now,
            started: false,
            frame_ms: Vec::with_capacity(measured as usize),
            tracks: BTreeMap::new(),
            pending_gpu: Default::default(),
            long_frames: 0,
            slowest: Map::new(),
            cpu_start_ms: 0.0,
            cpu_end_ms: 0.0,
            last_cpu_ms: 0.0,
            measure_start: now,
            measure_end: now,
            extra: Map::new(),
        }
    }

    pub fn measuring(&self) -> bool {
        self.frame >= self.warmup
    }
    pub fn done(&self) -> bool {
        self.frame >= self.warmup + self.measured
    }
    /// True on the frame that starts the measured window (snapshot "before" counters here).
    pub fn first_measured_frame(&self) -> bool {
        self.frame == self.warmup
    }

    /// Extra result fields (renderer stats, memory, managed GC counters, load times...).
    pub fn set(&mut self, key: &str, value: Json) {
        self.extra.insert(key.to_owned(), value);
    }

    /// Call once per frame after `Profiler::next_frame`; wall time between calls is the frame time.
    pub fn end_frame(&mut self) {
        let now = Instant::now();
        if !self.started {
            self.started = true;
            self.last = now;
            self.last_cpu_ms = process_cpu_ms();
            self.frame += 1;
            return;
        }
        let ms = now.duration_since(self.last).as_secs_f32() * 1000.0;
        let cpu = process_cpu_ms();
        if self.measuring() && !self.done() {
            if self.frame_ms.is_empty() {
                // The window starts where this frame did.
                self.cpu_start_ms = self.last_cpu_ms;
                self.measure_start = self.last;
            }
            self.frame_ms.push(ms);
            if self.frame_ms.len() as i32 == self.measured {
                self.cpu_end_ms = cpu;
                self.measure_end = now;
            }
            let prof = Profiler::get();
            self.pending_gpu.push_back(prof.frames().saturating_sub(1));
            if self.pending_gpu.len() >= 32 {
                gpu_samples(&prof, self.pending_gpu.drain(..16), &mut self.tracks);
            }
            for t in prof.tracks().iter().filter(|t| !t.is_gpu) {
                self.tracks.entry(t.name.to_owned()).or_default().push(t.last);
            }
            if ms > LONG_FRAME_MS {
                self.long_frames += 1;
            }
            if ms as f64 > self.slowest.get("ms").and_then(Json::as_f64).unwrap_or(0.0) {
                let tracks: Map<String, Json> = prof
                    .tracks()
                    .iter()
                    .filter(|t| t.last >= 0.05 && t.name != "Frame")
                    .map(|t| (t.name.to_owned(), json!(t.last as f64)))
                    .collect();
                self.slowest = json!({"ms": ms as f64, "frame": self.frame_ms.len() - 1,
                    "uptimeMs": process_uptime_ms(), "tracks": tracks})
                .as_object()
                .cloned()
                .unwrap_or_default();
            }
        }
        self.last = now;
        self.last_cpu_ms = cpu;
        self.frame += 1;
    }

    pub fn result(&self) -> Json {
        let mut r = Map::new();
        r.insert("name".into(), json!(self.name));
        r.insert("frames".into(), json!(self.frame_ms.len()));
        let mut frame = summary(self.frame_ms.clone());
        if let Some(avg) = frame.get("avg").and_then(Json::as_f64)
            && avg > 0.0
        {
            frame.insert("fps".into(), json!(1000.0 / avg));
        }
        r.insert("frame".into(), Json::Object(frame));
        r.insert("longFrames".into(), json!(self.long_frames));
        if self.cpu_end_ms > 0.0 {
            let wall = self.measure_end.duration_since(self.measure_start).as_secs_f64() * 1000.0;
            let cpu = self.cpu_end_ms - self.cpu_start_ms;
            if wall > 0.0 {
                r.insert("cpuPercent".into(), json!(cpu / wall * 100.0)); // percent of one core
            }
            r.insert("cpuMsPerFrame".into(), json!(cpu / self.frame_ms.len().max(1) as f64));
        }
        if !self.slowest.is_empty() {
            r.insert("slowestFrame".into(), Json::Object(self.slowest.clone()));
        }
        let mut tracks = Map::new();
        let mut measured = self.tracks.clone();
        if !self.pending_gpu.is_empty() {
            gpu_samples(&Profiler::get(), self.pending_gpu.iter().copied(), &mut measured);
        }
        for (name, values) in measured {
            if name == "Frame" {
                continue; // the loop's own dt; "frame" above is measured here
            }
            let t = summary(values);
            if let (Some(avg), Some(p95)) = (t.get("avg"), t.get("p95")) {
                tracks.insert(name, json!({"avg": avg, "p95": p95}));
            }
        }
        r.insert("tracks".into(), Json::Object(tracks));
        for (k, v) in &self.extra {
            r.insert(k.clone(), v.clone());
        }
        Json::Object(r)
    }

    /// Milliseconds from process creation until now.
    pub fn process_uptime_ms() -> f64 {
        process_uptime_ms()
    }
    /// CPU time (user + kernel, all threads) the process has used so far, in milliseconds.
    pub fn process_cpu_ms() -> f64 {
        process_cpu_ms()
    }
    /// {"allocated", "gen0", "gen1", "gen2"} of the managed runtime, or an empty object without scripting.
    pub fn managed_gc_stats(engine: &Engine) -> Json {
        if !engine.scripts().ready() {
            return Json::Object(Map::new());
        }
        let j = engine.scripts().call(&json!({"cmd": "gcStats"}));
        if j.is_object() { j } else { Json::Object(Map::new()) }
    }
}

#[test]
fn delayed_gpu_samples_exclude_warmup_and_pending_queries() {
    let mut prof = Profiler::default();
    for _ in 0..5 {
        prof.next_frame();
    }
    for (frame, ms) in [(0, 50.0), (1, 2.0), (1, 1.0), (2, 4.0)] {
        prof.add_in_frame(frame, "GPU.Opaque", Some("GPU.Main"), ms);
    }
    let mut tracks = BTreeMap::new();
    gpu_samples(&prof, 1..5, &mut tracks);
    assert_eq!(tracks["GPU.Opaque"], [3.0, 4.0]);
}
