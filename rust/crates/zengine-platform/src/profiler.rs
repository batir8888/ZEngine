//! CPU/GPU profiler: named scopes with accurate parent hierarchy, per-frame GPU correlation, per-thread timeline
//! spans, per-frame subsystem/GC counters, deep C# script samples, recording save/load/compare (`.zprof.json`), and
//! Chrome Trace / Perfetto / folded-stack / CSV exports.
//!
//! ```ignore
//! let _p = zengine_platform::profile!("Physics");
//! ```

use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::{BTreeMap, VecDeque};
use std::fmt::Write as _;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{LazyLock, Mutex, MutexGuard};
use std::time::Instant;

use serde::{Deserialize, Serialize};
use zengine_core::FastMap;

/// Number of frames kept in the live ring buffer (10 s at 60 FPS).
pub const HISTORY: usize = 600;
/// Number of recent frames whose individual timeline spans remain available for the flamegraph/timeline view.
pub const TRACE_HISTORY: usize = 120;
/// Maximum frames buffered in an explicit capture session (`start_recording`).
pub const MAX_RECORD_FRAMES: usize = 3600;
/// Hard cap on dynamically interned scope names (prevents unbounded growth from buggy scripts).
const MAX_INTERNED_SCOPES: usize = 4096;

/// Epoch used for monotonic microsecond timestamps in timeline spans and Chrome Trace exports.
static EPOCH: LazyLock<Instant> = LazyLock::new(Instant::now);
static NEXT_THREAD_ID: AtomicU64 = AtomicU64::new(1);
static CURRENT_FRAME: AtomicU64 = AtomicU64::new(0);
static TRACE_ENABLED: AtomicBool = AtomicBool::new(false);
static DEEP_PROFILING: AtomicBool = AtomicBool::new(false);
static GPU_TIMING_ENABLED: AtomicBool = AtomicBool::new(true);

/// Global diagnostic toggles configurable from Project Settings / Build Profiles / Editor (`FR-DIA-06`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiagSwitches {
    pub d3d12_debug: bool,
    pub vulkan_validation: bool,
    pub vulkan_strict: bool,
    pub leak_checks: bool,
    pub deep_script_profiling: bool,
    pub gpu_timestamps: bool,
    pub renderdoc_hook: bool,
}

impl Default for DiagSwitches {
    fn default() -> Self {
        Self {
            d3d12_debug: false,
            vulkan_validation: false,
            vulkan_strict: false,
            leak_checks: false,
            deep_script_profiling: false,
            gpu_timestamps: true,
            renderdoc_hook: false,
        }
    }
}

static DIAG_SWITCHES: LazyLock<Mutex<DiagSwitches>> = LazyLock::new(|| Mutex::new(DiagSwitches::default()));

/// Returns the current runtime diagnostic switches.
pub fn diag_switches() -> DiagSwitches {
    *DIAG_SWITCHES.lock().unwrap_or_else(|e| e.into_inner())
}

/// Updates runtime diagnostic switches and mirrors fast atomic flags.
pub fn set_diag_switches(sw: DiagSwitches) {
    DEEP_PROFILING.store(sw.deep_script_profiling, Ordering::Relaxed);
    GPU_TIMING_ENABLED.store(sw.gpu_timestamps, Ordering::Relaxed);
    zengine_core::mem_track::set_leak_checks(sw.leak_checks);
    *DIAG_SWITCHES.lock().unwrap_or_else(|e| e.into_inner()) = sw;
}

pub fn trace_enabled() -> bool {
    TRACE_ENABLED.load(Ordering::Relaxed)
}

pub fn set_trace_enabled(on: bool) {
    if on {
        let _ = *EPOCH;
    }
    TRACE_ENABLED.store(on, Ordering::Relaxed);
}

pub fn deep_profiling_enabled() -> bool {
    DEEP_PROFILING.load(Ordering::Relaxed)
}

pub fn set_deep_profiling(on: bool) {
    DEEP_PROFILING.store(on, Ordering::Relaxed);
    DIAG_SWITCHES.lock().unwrap_or_else(|e| e.into_inner()).deep_script_profiling = on;
}

pub fn gpu_timing_enabled() -> bool {
    GPU_TIMING_ENABLED.load(Ordering::Relaxed)
}

pub fn set_gpu_timing_enabled(on: bool) {
    GPU_TIMING_ENABLED.store(on, Ordering::Relaxed);
    DIAG_SWITCHES.lock().unwrap_or_else(|e| e.into_inner()).gpu_timestamps = on;
}

/// Current monotonic timestamp in microseconds since profiler epoch.
#[inline]
pub fn now_us() -> f64 {
    EPOCH.elapsed().as_secs_f64() * 1_000_000.0
}

/// Interns a dynamic scope name into a bounded static string table (safe for C# markers, ECS systems, assets).
pub fn intern_scope(name: &str) -> &'static str {
    static INTERNED: LazyLock<Mutex<FastMap<String, &'static str>>> = LazyLock::new(Default::default);
    let mut map = INTERNED.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(&s) = map.get(name) {
        return s;
    }
    if map.len() >= MAX_INTERNED_SCOPES {
        return "<other>";
    }
    let leaked: &'static str = Box::leak(name.to_owned().into_boxed_str());
    map.insert(name.to_owned(), leaked);
    leaked
}

/// A single timed span for the per-thread timeline / flamegraph and Chrome Trace export.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TraceSpan {
    pub name: Cow<'static, str>,
    pub parent: Option<Cow<'static, str>>,
    pub thread_id: u64,
    pub thread_name: Cow<'static, str>,
    pub frame: u64,
    pub start_us: f64,
    pub dur_us: f64,
    pub depth: u16,
    pub is_gpu: bool,
    pub category: Cow<'static, str>,
}

/// Per-frame snapshot of renderer, GC/memory, and subsystem metrics.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct FrameCounters {
    pub frame: u64,
    pub frame_ms: f32,
    pub gpu_ms: f32,
    pub draw_calls: i32,
    pub triangles: i32,
    pub vertices: i32,
    pub objects: i32,
    pub lights: i32,
    pub culled_frustum: i32,
    pub culled_occlusion: i32,
    pub set_pass_calls: i32,
    pub instanced_draws: i32,
    pub skinned_draws: i32,
    pub static_draws: i32,
    pub shadow_passes: i32,
    pub upload_bytes: u64,
    pub shader_compiles: u32,
    pub shader_compile_ms: f32,
    pub gpu_memory_mb: f64,
    pub vram_budget_mb: f64,
    pub process_memory_mb: f64,
    pub managed_heap_bytes: u64,
    pub managed_alloc_bytes_frame: u64,
    pub gc_gen0_frame: u32,
    pub gc_gen1_frame: u32,
    pub gc_gen2_frame: u32,
    pub gc_pause_pct: f32,
    pub gc_pause_ms_frame: f32,
    pub audio_voices: u32,
    pub audio_dsp_pct: f32,
    pub audio_underruns: u32,
    pub audio_stream_kb: f32,
    pub physics3d_active: u32,
    pub physics3d_sleeping: u32,
    pub physics3d_colliders: u32,
    pub physics3d_contacts: u32,
    pub physics3d_step_ms: f32,
    pub physics2d_active: u32,
    pub physics2d_sleeping: u32,
    pub physics2d_contacts: u32,
    pub physics2d_step_ms: f32,
    pub ecs_entities: u32,
    pub ecs_archetypes: u32,
    pub ecs_chunks: u32,
    pub ecs_chunk_bytes: u64,
    pub ui_elements: u32,
    pub ui_dirty: u32,
    pub ui_layout_passes: u32,
    pub ui_batches: u32,
    pub streaming_textures: u32,
    pub streaming_budget_mb: f64,
    pub streaming_resident_mb: f64,
    pub vt_tiles_resident: u32,
    pub vt_pages_faulted: u32,
    pub probes_traced: u32,
    pub net_connections: u32,
    pub video_decoders: u32,
    pub custom: Vec<(String, f64)>,
}

/// Deep per-script profiling entry for one frame.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ScriptSample {
    pub name: String,
    pub calls: u32,
    pub ms: f64,
    pub alloc_bytes: u64,
}

#[derive(Clone, Debug)]
pub struct Track {
    pub name: &'static str,
    /// Enclosing scope in the call tree (`None` at the top level).
    pub parent: Option<&'static str>,
    /// True when this track is a GPU timestamp pass (`GPU.*`).
    pub is_gpu: bool,
    /// Ring buffer, milliseconds per frame.
    pub history: Vec<f32>,
    /// Ring buffer, calls per frame (same slots as `history`).
    pub calls: Vec<u32>,
    pub last: f32,
    pub last_calls: u32,
    /// Over the frames recorded since the track appeared (at most `HISTORY`).
    pub average: f32,
    pub peak: f32,
    /// Current frame accumulation.
    pub accum: f64,
    pub accum_calls: u32,
    /// Frames recorded since the track appeared or the last reset.
    samples: usize,
    /// Running sum of `history` values for O(1) average updates.
    history_sum: f64,
}

/// Serializable track summary stored in `.zprof.json` recordings.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct RecordedTrack {
    pub name: String,
    pub parent: Option<String>,
    pub is_gpu: bool,
    pub history: Vec<f32>,
    pub calls: Vec<u32>,
    pub average: f32,
    pub peak: f32,
}

/// Metadata attached to a saved `.zprof.json` recording.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct RecordingMeta {
    pub engine_version: String,
    pub target: String,
    pub scene: String,
    pub backend: String,
    pub timestamp_utc: String,
    pub frame_count: usize,
    pub first_frame: u64,
}

/// Saved profiler recording (`.zprof.json`) that can be reloaded in the Profiler UI or compared via CLI/UI.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ProfilerRecording {
    pub meta: RecordingMeta,
    pub tracks: Vec<RecordedTrack>,
    pub counters: Vec<FrameCounters>,
    pub spans: Vec<TraceSpan>,
    pub scripts: Vec<(u64, Vec<ScriptSample>)>,
}

/// Per-track comparison row between two recordings (`FR-DIA-03`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TrackDiff {
    pub name: String,
    pub parent: Option<String>,
    pub is_gpu: bool,
    pub base_avg: f32,
    pub new_avg: f32,
    pub base_p95: f32,
    pub new_p95: f32,
    pub base_peak: f32,
    pub new_peak: f32,
    pub delta_ms: f32,
    pub delta_pct: f32,
}

/// Comparison summary between two [`ProfilerRecording`] captures.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct RecordingDiff {
    pub base_frames: usize,
    pub new_frames: usize,
    pub base_avg_ms: f32,
    pub new_avg_ms: f32,
    pub base_p95_ms: f32,
    pub new_p95_ms: f32,
    pub base_p99_ms: f32,
    pub new_p99_ms: f32,
    pub base_gpu_ms: f32,
    pub new_gpu_ms: f32,
    pub base_draw_calls: f32,
    pub new_draw_calls: f32,
    pub base_alloc_kb: f32,
    pub new_alloc_kb: f32,
    pub tracks: Vec<TrackDiff>,
}

type PendingSample = (&'static str, Option<&'static str>, f64);

/// Thread-local span and sample buffering state (avoids locking the global profiler on scope open/drop).
struct ThreadState {
    id: u64,
    name: &'static str,
    stack: Vec<&'static str>,
    pending_samples: Vec<PendingSample>,
    pending_spans: Vec<TraceSpan>,
}

impl ThreadState {
    fn new() -> Self {
        let id = NEXT_THREAD_ID.fetch_add(1, Ordering::Relaxed);
        let raw_name = std::thread::current().name().unwrap_or("worker").to_owned();
        let name = if raw_name == "main" {
            "Main"
        } else if raw_name == "zengine-render" {
            "RenderThread"
        } else {
            intern_scope(&raw_name)
        };
        Self {
            id,
            name,
            stack: Vec::with_capacity(16),
            pending_samples: Vec::with_capacity(128),
            pending_spans: Vec::with_capacity(128),
        }
    }
}

impl Drop for ThreadState {
    fn drop(&mut self) {
        if !self.pending_samples.is_empty() {
            let mut q = SAMPLE_QUEUE.lock().unwrap_or_else(|e| e.into_inner());
            if q.len() < 65_536 {
                q.append(&mut self.pending_samples);
            } else {
                self.pending_samples.clear();
            }
        }
        if !self.pending_spans.is_empty() {
            let mut q = SPAN_QUEUE.lock().unwrap_or_else(|e| e.into_inner());
            if q.len() < 65_536 {
                q.append(&mut self.pending_spans);
            } else {
                self.pending_spans.clear();
            }
        }
    }
}

thread_local! {
    static THREAD_STATE: RefCell<ThreadState> = RefCell::new(ThreadState::new());
    /// Dynamic begin/end stack for C# `Profiler.BeginSample` / `EndSample`.
    static DYNAMIC_STACK: RefCell<Vec<(&'static str, Instant, u16, bool)>> = const { RefCell::new(Vec::new()) };
}

/// Sets the friendly display name for the current thread in timeline and Chrome Trace exports.
pub fn set_thread_name(name: &str) {
    let interned = intern_scope(name);
    THREAD_STATE.with(|s| {
        s.borrow_mut().name = interned;
    });
}

/// Returns the current thread's profiler id and friendly name.
pub fn current_thread_info() -> (u64, &'static str) {
    THREAD_STATE.with(|s| {
        let st = s.borrow();
        (st.id, st.name)
    })
}

fn scope_category(name: &str) -> &'static str {
    if name.starts_with("GPU.") {
        "gpu"
    } else if name.starts_with("CPU.") || name.starts_with("Render.") {
        "render"
    } else if name.starts_with("Script") {
        "script"
    } else if name.starts_with("Physics") {
        "physics"
    } else if name.starts_with("Audio") {
        "audio"
    } else if name.starts_with("UI") {
        "ui"
    } else if name.starts_with("Entities") || name.starts_with("ECS") {
        "ecs"
    } else if name.starts_with("Wait.") || name == "Present" {
        "wait"
    } else if name.starts_with("Asset.") || name.starts_with("Shader.") || name.starts_with("Texture.") {
        "asset"
    } else {
        "engine"
    }
}

type RecordedTrackBuf = (Option<String>, bool, Vec<f32>, Vec<u32>);

/// Global profiler state.
pub struct Profiler {
    index: FastMap<&'static str, usize>,
    /// Stable order of first use.
    tracks: Vec<Track>,
    write_index: usize,
    frames: u64,
    /// Per-frame counters ring buffer indexed by `write_index`.
    counters_history: Vec<FrameCounters>,
    current_counters: FrameCounters,
    /// Recent frames' timeline spans for the live flamegraph/timeline view.
    frame_spans: VecDeque<(u64, Vec<TraceSpan>)>,
    current_spans: Vec<TraceSpan>,
    /// Pending cross-thread spans waiting to be merged on `next_frame` or export.
    incoming_spans: Vec<TraceSpan>,
    /// Per-frame deep script samples (name -> accumulated sample for the open frame).
    current_scripts: FastMap<&'static str, ScriptSample>,
    script_history: VecDeque<(u64, Vec<ScriptSample>)>,
    /// Custom profiler counters (name -> latest value).
    custom_counters: BTreeMap<String, f64>,
    /// Active explicit capture session (`start_recording`).
    recording: bool,
    trace_was_enabled: bool,
    is_global: bool,
    recorded_tracks: BTreeMap<String, RecordedTrackBuf>,
    recorded_counters: Vec<FrameCounters>,
    recorded_spans: Vec<TraceSpan>,
    recorded_scripts: Vec<(u64, Vec<ScriptSample>)>,
    recorded_first_frame: u64,
    /// Latest known GPU frame latency in frames (CPU frame minus last harvested GPU frame).
    pub gpu_lag_frames: u64,
    /// Latest harvested GPU root frame total (avoids double counting nested GPU passes).
    pub last_gpu_root_ms: f32,
}

impl Default for Profiler {
    fn default() -> Self {
        Self {
            index: FastMap::default(),
            tracks: Vec::new(),
            write_index: 0,
            frames: 0,
            counters_history: vec![FrameCounters::default(); HISTORY],
            current_counters: FrameCounters::default(),
            frame_spans: VecDeque::with_capacity(TRACE_HISTORY),
            current_spans: Vec::new(),
            incoming_spans: Vec::new(),
            current_scripts: FastMap::default(),
            script_history: VecDeque::with_capacity(TRACE_HISTORY),
            custom_counters: BTreeMap::new(),
            recording: false,
            trace_was_enabled: false,
            is_global: false,
            recorded_tracks: BTreeMap::new(),
            recorded_counters: Vec::new(),
            recorded_spans: Vec::new(),
            recorded_scripts: Vec::new(),
            recorded_first_frame: 0,
            gpu_lag_frames: 0,
            last_gpu_root_ms: 0.0,
        }
    }
}

static INSTANCE: LazyLock<Mutex<Profiler>> =
    LazyLock::new(|| Mutex::new(Profiler { is_global: true, ..Default::default() }));
/// Separate queues so threads flushing sample/span batches never block on `INSTANCE` on every scope.
static SAMPLE_QUEUE: LazyLock<Mutex<Vec<PendingSample>>> = LazyLock::new(Default::default);
static SPAN_QUEUE: LazyLock<Mutex<Vec<TraceSpan>>> = LazyLock::new(Default::default);

/// Flushes this thread's buffered samples and timeline spans into the shared queues.
pub fn flush_current_thread() {
    let _ = THREAD_STATE.try_with(|s| {
        let mut st = s.borrow_mut();
        if !st.pending_samples.is_empty() {
            let mut q = SAMPLE_QUEUE.lock().unwrap_or_else(|e| e.into_inner());
            if q.len() < 65_536 {
                q.append(&mut st.pending_samples);
            } else {
                st.pending_samples.clear();
            }
        }
        if !st.pending_spans.is_empty() {
            let mut q = SPAN_QUEUE.lock().unwrap_or_else(|e| e.into_inner());
            if q.len() < 65_536 {
                q.append(&mut st.pending_spans);
            } else {
                st.pending_spans.clear();
            }
        }
    });
}

fn flush_samples_only() {
    let _ = THREAD_STATE.try_with(|s| {
        let mut st = s.borrow_mut();
        if st.pending_samples.is_empty() {
            return;
        }
        let mut q = SAMPLE_QUEUE.lock().unwrap_or_else(|e| e.into_inner());
        if q.len() < 65_536 {
            q.append(&mut st.pending_samples);
        } else {
            st.pending_samples.clear();
        }
    });
}

fn flush_spans_only() {
    let _ = THREAD_STATE.try_with(|s| {
        let mut st = s.borrow_mut();
        if st.pending_spans.is_empty() {
            return;
        }
        let mut q = SPAN_QUEUE.lock().unwrap_or_else(|e| e.into_inner());
        if q.len() < 65_536 {
            q.append(&mut st.pending_spans);
        } else {
            st.pending_spans.clear();
        }
    });
}

impl Profiler {
    pub fn get() -> MutexGuard<'static, Profiler> {
        let mut guard = INSTANCE.lock().unwrap_or_else(|e| e.into_inner());
        guard.drain_sample_queue();
        guard
    }

    fn drain_sample_queue(&mut self) {
        if !self.is_global {
            return;
        }
        let _ = THREAD_STATE.try_with(|s| {
            let mut st = s.borrow_mut();
            for (name, parent, ms) in st.pending_samples.drain(..) {
                self.add_in(name, parent, ms);
            }
        });
        let mut q = SAMPLE_QUEUE.lock().unwrap_or_else(|e| e.into_inner());
        for (name, parent, ms) in q.drain(..) {
            self.add_in(name, parent, ms);
        }
    }

    fn frame_spans_mut(&mut self, frame: u64) -> Option<&mut Vec<TraceSpan>> {
        let front = self.frame_spans.front()?;
        if frame >= front.0 {
            let idx = (frame - front.0) as usize;
            if self.frame_spans.get(idx).is_some_and(|(f, _)| *f == frame) {
                return Some(&mut self.frame_spans[idx].1);
            }
        }
        let idx = self.frame_spans.binary_search_by_key(&frame, |(f, _)| *f).ok()?;
        Some(&mut self.frame_spans[idx].1)
    }

    /// Monotonic index of the currently open frame.
    pub fn current_frame(&self) -> u64 {
        self.frames
    }

    /// Ensures `name` exists in `tracks` and returns its index.
    fn ensure_track(&mut self, name: &'static str, parent: Option<&'static str>, force_parent: bool) -> usize {
        let is_gpu = name.starts_with("GPU.");
        let clean_parent = parent.filter(|p| *p != name);
        let idx = *self.index.entry(name).or_insert_with(|| {
            self.tracks.push(Track {
                name,
                parent: clean_parent,
                is_gpu,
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
        let t = &mut self.tracks[idx];
        if force_parent || (t.parent.is_none() && clean_parent.is_some()) {
            t.parent = clean_parent;
        }
        idx
    }

    /// Adds time to a top-level track (one call).
    pub fn add(&mut self, name: &'static str, ms: f64) {
        self.add_in(name, None, ms);
    }

    /// Adds time to a track nested in `parent` (remembers parent on first observation, upgrading `None` -> `Some`).
    pub fn add_in(&mut self, name: &'static str, parent: Option<&'static str>, ms: f64) {
        let i = self.ensure_track(name, parent, false);
        let t = &mut self.tracks[i];
        t.accum += ms;
        t.accum_calls += 1;
    }

    /// Adds time to a track with an authoritative parent (used by `CPU.*` and `GPU.*` passes so hierarchy is exact).
    pub fn add_explicit(&mut self, name: &'static str, parent: Option<&'static str>, ms: f64) {
        let i = self.ensure_track(name, parent, true);
        let t = &mut self.tracks[i];
        t.accum += ms;
        t.accum_calls += 1;
    }

    /// Records a track timing attributed to a specific `frame` (if `frame` is still in history, patches its slot
    /// directly so GPU timestamp harvests line up with the frame that issued them!).
    pub fn add_in_frame(&mut self, frame: u64, name: &'static str, parent: Option<&'static str>, ms: f64) {
        let i = self.ensure_track(name, parent, parent.is_some());
        if frame >= self.frames {
            let t = &mut self.tracks[i];
            t.accum += ms;
            t.accum_calls += 1;
            return;
        }
        let ago = (self.frames - 1 - frame) as usize;
        let rec = self.recorded();
        if ago >= rec {
            // Too old for the ring buffer: fall back to the open frame without losing the sample completely.
            let t = &mut self.tracks[i];
            t.accum += ms;
            t.accum_calls += 1;
            return;
        }
        let slot = self.slot(ago);
        let t = &mut self.tracks[i];
        let old = t.history[slot];
        let next = old + ms as f32;
        t.history[slot] = next;
        t.calls[slot] = t.calls[slot].saturating_add(1);
        t.history_sum = (t.history_sum - old as f64 + next as f64).max(0.0);
        if t.samples == 0 {
            t.samples = rec.min(HISTORY);
        }
        t.average = (t.history_sum / t.samples.max(1) as f64) as f32;
        if next > t.peak {
            t.peak = next;
        }
        if ago == 0 {
            t.last = next;
            t.last_calls = t.calls[slot];
        }
        if name.starts_with("GPU.") {
            self.gpu_lag_frames = self.frames.saturating_sub(frame);
            if !self.tracks[i].parent.is_some_and(|p| p.starts_with("GPU.")) {
                let root_sum = self.gpu_root_sum_for_slot(slot);
                if let Some(c) = self.counters_history.get_mut(slot) {
                    c.gpu_ms = root_sum;
                }
                self.last_gpu_root_ms = root_sum;
            }
        }
    }

    /// Adds a correlated GPU pass span into both the track history slot and timeline buffer of `frame`.
    #[allow(clippy::too_many_arguments)]
    pub fn add_gpu_span_for_frame(
        &mut self,
        frame: u64,
        name: &'static str,
        parent: Option<&'static str>,
        ms: f64,
        start_us: f64,
        dur_us: f64,
        depth: u16,
    ) {
        self.add_in_frame(frame, name, parent, ms);
        if !self.recording && !trace_enabled() {
            return;
        }
        let span = TraceSpan {
            name: Cow::Borrowed(name),
            parent: parent.map(Cow::Borrowed),
            thread_id: u64::MAX, // Dedicated GPU timeline lane
            thread_name: Cow::Borrowed("GPU"),
            frame,
            start_us,
            dur_us: dur_us.max(ms * 1000.0),
            depth,
            is_gpu: true,
            category: Cow::Borrowed("gpu"),
        };
        if let Some(spans) = self.frame_spans_mut(frame) {
            if spans.len() < 4096 {
                spans.push(span);
            }
        } else {
            self.current_spans.push(span);
        }
    }

    /// Sum of root `GPU.*` tracks (those not nested inside another `GPU.*` track) for `slot`.
    pub fn gpu_root_sum_for_slot(&self, slot: usize) -> f32 {
        self.tracks
            .iter()
            .filter(|t| t.is_gpu && !t.parent.is_some_and(|p| p.starts_with("GPU.")))
            .fold(0.0f32, |acc, t| acc + t.history[slot])
    }

    /// Sets a named custom numeric counter (visible in Profiler UI, `FrameCounters::custom`, and Chrome Trace).
    pub fn set_counter(&mut self, name: impl Into<String>, value: f64) {
        let name = name.into();
        self.custom_counters.insert(name.clone(), value);
        if let Some((_, v)) = self.current_counters.custom.iter_mut().find(|(k, _)| k == &name) {
            *v = value;
        } else if self.current_counters.custom.len() < 128 {
            self.current_counters.custom.push((name, value));
        }
    }

    /// Mutable access to the current frame's counters before `next_frame` closes it.
    pub fn counters_mut(&mut self) -> &mut FrameCounters {
        &mut self.current_counters
    }

    /// Records a deep script execution sample (`Script.<Type>.<Method>`) for the open frame.
    pub fn record_script_sample(&mut self, name: &str, ms: f64, alloc_bytes: u64) {
        let key = intern_scope(name);
        let entry = self.current_scripts.entry(key).or_insert_with(|| ScriptSample {
            name: key.to_owned(),
            calls: 0,
            ms: 0.0,
            alloc_bytes: 0,
        });
        entry.calls += 1;
        entry.ms += ms;
        entry.alloc_bytes = entry.alloc_bytes.saturating_add(alloc_bytes);
        self.add_in(key, Some("Scripts.Update"), ms);
    }

    /// Records a deep script execution sample attached to an explicit phase track (e.g. `Scripts.FixedUpdate`).
    pub fn record_script_sample_in(&mut self, phase: &'static str, name: &str, ms: f64, alloc_bytes: u64) {
        let key = intern_scope(name);
        let entry = self.current_scripts.entry(key).or_insert_with(|| ScriptSample {
            name: key.to_owned(),
            calls: 0,
            ms: 0.0,
            alloc_bytes: 0,
        });
        entry.calls += 1;
        entry.ms += ms;
        entry.alloc_bytes = entry.alloc_bytes.saturating_add(alloc_bytes);
        self.add_explicit(key, Some(phase), ms);
    }

    /// Starts an explicit long capture session (up to [`MAX_RECORD_FRAMES`]).
    pub fn start_recording(&mut self) {
        self.recording = true;
        if self.is_global {
            self.trace_was_enabled = trace_enabled();
            set_trace_enabled(true);
        }
        self.recorded_tracks.clear();
        self.recorded_counters.clear();
        self.recorded_spans.clear();
        self.recorded_scripts.clear();
        self.recorded_first_frame = self.frames;
    }

    /// Stops recording and returns the captured [`ProfilerRecording`].
    pub fn stop_recording(&mut self, meta: RecordingMeta) -> ProfilerRecording {
        self.recording = false;
        self.drain_span_queue();
        if self.is_global && !self.trace_was_enabled {
            set_trace_enabled(false);
        }
        let mut tracks = Vec::with_capacity(self.recorded_tracks.len());
        for (name, (parent, is_gpu, history, calls)) in std::mem::take(&mut self.recorded_tracks) {
            let n = history.len().max(1) as f32;
            let avg = history.iter().sum::<f32>() / n;
            let peak = history.iter().copied().fold(0.0f32, f32::max);
            tracks.push(RecordedTrack { name, parent, is_gpu, history, calls, average: avg, peak });
        }
        let mut rec_meta = meta;
        rec_meta.frame_count = self.recorded_counters.len();
        rec_meta.first_frame = self.recorded_first_frame;
        ProfilerRecording {
            meta: rec_meta,
            tracks,
            counters: std::mem::take(&mut self.recorded_counters),
            spans: std::mem::take(&mut self.recorded_spans),
            scripts: std::mem::take(&mut self.recorded_scripts),
        }
    }

    pub fn is_recording(&self) -> bool {
        self.recording
    }

    pub fn recorded_session_frames(&self) -> usize {
        self.recorded_counters.len()
    }

    fn drain_span_queue(&mut self) {
        if !self.is_global {
            return;
        }
        flush_spans_only();
        let mut q = SPAN_QUEUE.lock().unwrap_or_else(|e| e.into_inner());
        if !q.is_empty() {
            self.incoming_spans.append(&mut *q);
        }
    }

    /// Call once per frame (editor main loop / player loop); closes the current frame.
    pub fn next_frame(&mut self) {
        self.drain_sample_queue();
        if trace_enabled() || self.recording || !self.incoming_spans.is_empty() {
            self.drain_span_queue();
        }
        let slot = self.write_index;
        let frame_id = self.frames;
        for t in &mut self.tracks {
            let v = t.accum as f32;
            let old = t.history[slot];
            t.history[slot] = v;
            t.calls[slot] = t.accum_calls;
            t.last = v;
            t.last_calls = t.accum_calls;
            t.accum = 0.0;
            t.accum_calls = 0;
            t.samples = (t.samples + 1).min(HISTORY);
            // Maintain running sum in O(1); resync periodically when ring wraps to prevent float drift.
            if slot == 0 {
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

        // Snapshot counters for this frame.
        let mut c = std::mem::take(&mut self.current_counters);
        c.frame = frame_id;
        if let Some(ft) = self.index.get("Frame").map(|&i| self.tracks[i].history[slot]) {
            c.frame_ms = ft;
        }
        let gpu_sum = self.gpu_root_sum_for_slot(slot);
        if c.gpu_ms <= 0.0 && gpu_sum > 0.0 {
            c.gpu_ms = gpu_sum;
        }
        if c.gpu_ms > 0.0 {
            self.last_gpu_root_ms = c.gpu_ms;
        }

        // Collect spans belonging to this frame (and late spans whose frame is still in `frame_spans`).
        let mut frame_batch = std::mem::take(&mut self.current_spans);
        if !self.incoming_spans.is_empty() {
            let mut incoming = std::mem::take(&mut self.incoming_spans);
            for sp in incoming.drain(..) {
                if sp.frame == frame_id {
                    frame_batch.push(sp);
                } else if let Some(existing) = self.frame_spans_mut(sp.frame) {
                    if existing.len() < 4096 {
                        existing.push(sp);
                    }
                } else if sp.frame < frame_id {
                    frame_batch.push(sp);
                }
            }
            self.incoming_spans = incoming;
        }
        if self.recording && self.recorded_counters.len() < MAX_RECORD_FRAMES {
            let len_before = self.recorded_counters.len();
            for t in &self.tracks {
                let entry = self.recorded_tracks.entry(t.name.to_owned()).or_insert_with(|| {
                    (t.parent.map(str::to_owned), t.is_gpu, vec![0.0; len_before], vec![0; len_before])
                });
                entry.0 = t.parent.map(str::to_owned);
                entry.2.push(t.history[slot]);
                entry.3.push(t.calls[slot]);
            }
            self.recorded_counters.push(c.clone());
            if self.recorded_spans.len() + frame_batch.len() <= 200_000 {
                self.recorded_spans.extend(frame_batch.iter().cloned());
            }
        }
        self.counters_history[slot] = c;

        if self.frame_spans.len() >= TRACE_HISTORY
            && let Some((_, mut recycled)) = self.frame_spans.pop_front()
            && self.current_spans.capacity() == 0
            && recycled.capacity() > 0
        {
            recycled.clear();
            self.current_spans = recycled;
        }
        self.frame_spans.push_back((frame_id, frame_batch));

        let mut scripts: Vec<ScriptSample> = self.current_scripts.drain().map(|(_, v)| v).collect();
        scripts.sort_by(|a, b| b.ms.total_cmp(&a.ms));
        if self.recording && !scripts.is_empty() && self.recorded_scripts.len() < MAX_RECORD_FRAMES {
            self.recorded_scripts.push((frame_id, scripts.clone()));
        }
        if self.script_history.len() >= TRACE_HISTORY {
            self.script_history.pop_front();
        }
        self.script_history.push_back((frame_id, scripts));

        self.write_index = (self.write_index + 1) % HISTORY;
        self.frames += 1;
        if self.is_global {
            CURRENT_FRAME.store(self.frames, Ordering::Relaxed);
        }
    }

    /// Drops what was measured in the current frame without recording it (a paused profiler calls this instead of
    /// `next_frame`, so resuming does not record the whole pause as one frame).
    pub fn discard_frame(&mut self) {
        if self.is_global {
            flush_current_thread();
            SAMPLE_QUEUE.lock().unwrap_or_else(|e| e.into_inner()).clear();
            SPAN_QUEUE.lock().unwrap_or_else(|e| e.into_inner()).clear();
        }
        for t in &mut self.tracks {
            t.accum = 0.0;
            t.accum_calls = 0;
        }
        self.current_spans.clear();
        self.incoming_spans.clear();
        self.current_scripts.clear();
        self.current_counters = FrameCounters::default();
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
    /// Per-frame counters for `ago` frames back (0 = newest).
    pub fn counters(&self, ago: usize) -> Option<&FrameCounters> {
        if self.recorded() == 0 {
            return None;
        }
        self.counters_history.get(self.slot(ago))
    }
    /// Timeline spans captured for the frame `ago` frames back (0 = newest).
    pub fn frame_spans(&self, ago: usize) -> &[TraceSpan] {
        let len = self.frame_spans.len();
        if len == 0 || ago >= len {
            return &[];
        }
        &self.frame_spans[len - 1 - ago].1
    }
    /// All buffered timeline frames `(frame_id, spans)`.
    pub fn all_trace_frames(&self) -> &VecDeque<(u64, Vec<TraceSpan>)> {
        &self.frame_spans
    }
    /// Deep script samples for the frame `ago` frames back (0 = newest).
    pub fn script_samples(&self, ago: usize) -> &[ScriptSample] {
        let len = self.script_history.len();
        if len == 0 || ago >= len {
            return &[];
        }
        &self.script_history[len - 1 - ago].1
    }
    pub fn custom_counters(&self) -> &BTreeMap<String, f64> {
        &self.custom_counters
    }

    /// Snapshots the current ring buffer into a portable [`ProfilerRecording`] (`.zprof.json`).
    pub fn snapshot_recording(&mut self, meta: RecordingMeta) -> ProfilerRecording {
        self.drain_span_queue();
        let n = self.recorded();
        let first = self.frames - n as u64;
        let mut tracks = Vec::with_capacity(self.tracks.len());
        for t in &self.tracks {
            let mut history = Vec::with_capacity(n);
            let mut calls = Vec::with_capacity(n);
            for k in 0..n {
                let s = self.slot(n - 1 - k);
                history.push(t.history[s]);
                calls.push(t.calls[s]);
            }
            tracks.push(RecordedTrack {
                name: t.name.to_owned(),
                parent: t.parent.map(str::to_owned),
                is_gpu: t.is_gpu,
                history,
                calls,
                average: t.average,
                peak: t.peak,
            });
        }
        let mut counters = Vec::with_capacity(n);
        for k in 0..n {
            counters.push(self.counters_history[self.slot(n - 1 - k)].clone());
        }
        let spans: Vec<TraceSpan> = self.frame_spans.iter().flat_map(|(_, v)| v.iter().cloned()).collect();
        let scripts: Vec<(u64, Vec<ScriptSample>)> = self.script_history.iter().cloned().collect();
        let mut m = meta;
        m.frame_count = n;
        m.first_frame = first;
        ProfilerRecording { meta: m, tracks, counters, spans, scripts }
    }

    pub fn reset(&mut self) {
        if self.is_global {
            flush_current_thread();
            SAMPLE_QUEUE.lock().unwrap_or_else(|e| e.into_inner()).clear();
            SPAN_QUEUE.lock().unwrap_or_else(|e| e.into_inner()).clear();
            CURRENT_FRAME.store(0, Ordering::Relaxed);
        }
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
        for c in &mut self.counters_history {
            *c = FrameCounters::default();
        }
        self.current_counters = FrameCounters::default();
        self.frame_spans.clear();
        self.current_spans.clear();
        self.incoming_spans.clear();
        self.current_scripts.clear();
        self.script_history.clear();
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

    /// Extended CSV with frame counters (GPU ms, draw calls, triangles, SetPass, GC alloc, GC collections, RAM/VRAM).
    pub fn to_csv_detailed(&self) -> String {
        let mut s = String::from(
            "frame,frame_ms,gpu_ms,draw_calls,triangles,set_pass,culled_frustum,culled_occlusion,\
             managed_alloc_bytes,gc_gen0,gc_gen1,gc_gen2,memory_mb,gpu_memory_mb,audio_dsp_pct,physics3d_ms",
        );
        for t in &self.tracks {
            let safe = t.name.replace(',', ";");
            let _ = write!(s, ",{safe}_ms,{safe}_calls");
        }
        s.push('\n');
        let n = self.recorded();
        let first = self.frames - n as u64;
        for k in 0..n {
            let slot = self.slot(n - 1 - k);
            let c = &self.counters_history[slot];
            let _ = write!(
                s,
                "{},{:.4},{:.4},{},{},{},{},{},{},{},{},{},{:.2},{:.2},{:.2},{:.4}",
                first + k as u64,
                c.frame_ms,
                c.gpu_ms,
                c.draw_calls,
                c.triangles,
                c.set_pass_calls,
                c.culled_frustum,
                c.culled_occlusion,
                c.managed_alloc_bytes_frame,
                c.gc_gen0_frame,
                c.gc_gen1_frame,
                c.gc_gen2_frame,
                c.process_memory_mb,
                c.gpu_memory_mb,
                c.audio_dsp_pct,
                c.physics3d_step_ms,
            );
            for t in &self.tracks {
                let _ = write!(s, ",{:.4},{}", t.history[slot], t.calls[slot]);
            }
            s.push('\n');
        }
        s
    }

    /// Exports timeline spans and per-frame counters as Chrome Trace / Perfetto JSON (`ui.perfetto.dev`).
    pub fn to_chrome_trace_json(&mut self) -> String {
        self.drain_span_queue();
        let mut events: Vec<serde_json::Value> = Vec::new();
        let mut seen_threads: FastMap<u64, Cow<'static, str>> = FastMap::default();
        for (_, spans) in &self.frame_spans {
            for sp in spans {
                seen_threads.entry(sp.thread_id).or_insert_with(|| sp.thread_name.clone());
                events.push(serde_json::json!({
                    "name": sp.name.as_ref(),
                    "cat": sp.category.as_ref(),
                    "ph": "X",
                    "ts": sp.start_us,
                    "dur": sp.dur_us.max(0.1),
                    "pid": 1,
                    "tid": sp.thread_id,
                    "args": {
                        "frame": sp.frame,
                        "parent": sp.parent.as_deref(),
                        "gpu": sp.is_gpu,
                    }
                }));
            }
        }
        for (tid, tname) in seen_threads {
            events.push(serde_json::json!({
                "name": "thread_name",
                "ph": "M",
                "pid": 1,
                "tid": tid,
                "args": { "name": tname.as_ref() }
            }));
        }
        // Emit counter tracks & GC instant events aligned to frame start timestamps.
        let mut base_ts =
            self.frame_spans.front().and_then(|(_, v)| v.iter().map(|s| s.start_us).reduce(f64::min)).unwrap_or(0.0);
        for (frame_id, spans) in &self.frame_spans {
            let ts = spans.iter().map(|s| s.start_us).reduce(f64::min).unwrap_or(base_ts);
            base_ts = ts;
            let ago = self.frames.saturating_sub(1).saturating_sub(*frame_id) as usize;
            if ago >= self.recorded() {
                continue;
            }
            let c = &self.counters_history[self.slot(ago)];
            events.push(serde_json::json!({
                "name": "Frame",
                "ph": "C",
                "pid": 1,
                "tid": 0,
                "ts": ts,
                "args": { "frame_ms": c.frame_ms, "gpu_ms": c.gpu_ms, "draw_calls": c.draw_calls }
            }));
            events.push(serde_json::json!({
                "name": "Memory",
                "ph": "C",
                "pid": 1,
                "tid": 0,
                "ts": ts,
                "args": {
                    "process_mb": c.process_memory_mb,
                    "gpu_mb": c.gpu_memory_mb,
                    "managed_alloc_kb": c.managed_alloc_bytes_frame as f64 / 1024.0
                }
            }));
            if c.gc_gen0_frame > 0 || c.gc_gen1_frame > 0 || c.gc_gen2_frame > 0 {
                events.push(serde_json::json!({
                    "name": "GC.Collect",
                    "ph": "i",
                    "s": "g",
                    "pid": 1,
                    "tid": 0,
                    "ts": ts,
                    "args": { "gen0": c.gc_gen0_frame, "gen1": c.gc_gen1_frame, "gen2": c.gc_gen2_frame }
                }));
            }
        }
        serde_json::json!({
            "displayTimeUnit": "ms",
            "traceEvents": events,
        })
        .to_string()
    }

    /// Exports collapsed flamegraph stacks (`Thread;Parent;Child microseconds`) for speedscope / inferno.
    pub fn to_folded_stacks(&mut self) -> String {
        self.drain_span_queue();
        let mut counts: BTreeMap<String, u64> = BTreeMap::new();
        for (_, spans) in &self.frame_spans {
            for sp in spans {
                let mut chain = vec![sp.name.as_ref()];
                let mut cur_parent = sp.parent.as_deref();
                let mut guard = 0;
                while let Some(p) = cur_parent {
                    if guard > 32 || p == sp.name.as_ref() {
                        break;
                    }
                    chain.push(p);
                    cur_parent = self.track(p).and_then(|t| t.parent);
                    guard += 1;
                }
                chain.reverse();
                let key = format!("{};{}", sp.thread_name, chain.join(";"));
                *counts.entry(key).or_default() += sp.dur_us.max(0.0) as u64;
            }
        }
        let mut out = String::new();
        for (stack, us) in counts {
            if us > 0 {
                let _ = writeln!(out, "{stack} {us}");
            }
        }
        out
    }
}

/// Saves a [`ProfilerRecording`] as JSON (`.zprof.json`).
pub fn save_recording(rec: &ProfilerRecording, path: &Path) -> Result<(), String> {
    let text = serde_json::to_string(rec).map_err(|e| format!("Serialize recording: {e}"))?;
    zengine_core::files::write_text_file(path, &text).map_err(|e| format!("Write {}: {e}", path.display()))
}

/// Loads a [`ProfilerRecording`] from JSON (`.zprof.json`).
pub fn load_recording(path: &Path) -> Result<ProfilerRecording, String> {
    let text = zengine_core::files::read_text_file(path).map_err(|e| format!("Read {}: {e}", path.display()))?;
    serde_json::from_str(&text).map_err(|e| format!("Parse {}: {e}", path.display()))
}

fn percentile_f32(values: &[f32], p: f32) -> f32 {
    if values.is_empty() {
        return 0.0;
    }
    let mut v = values.to_vec();
    v.sort_by(f32::total_cmp);
    let idx = ((v.len() - 1) as f32 * p + 0.5) as usize;
    v[idx.min(v.len() - 1)]
}

/// Compares two [`ProfilerRecording`] captures and highlights regressions sorted worst-first (`FR-DIA-03`).
pub fn compare_recordings(base: &ProfilerRecording, new: &ProfilerRecording) -> RecordingDiff {
    let frame_vals = |r: &ProfilerRecording| -> Vec<f32> {
        r.tracks
            .iter()
            .find(|t| t.name == "Frame")
            .map(|t| t.history.clone())
            .unwrap_or_else(|| r.counters.iter().map(|c| c.frame_ms).collect())
    };
    let bf = frame_vals(base);
    let nf = frame_vals(new);
    let avg = |v: &[f32]| if v.is_empty() { 0.0 } else { v.iter().sum::<f32>() / v.len() as f32 };
    let avg_gpu = |r: &ProfilerRecording| {
        if r.counters.is_empty() {
            0.0
        } else {
            r.counters.iter().map(|c| c.gpu_ms).sum::<f32>() / r.counters.len() as f32
        }
    };
    let avg_dc = |r: &ProfilerRecording| {
        if r.counters.is_empty() {
            0.0
        } else {
            r.counters.iter().map(|c| c.draw_calls as f32).sum::<f32>() / r.counters.len() as f32
        }
    };
    let avg_alloc = |r: &ProfilerRecording| {
        if r.counters.is_empty() {
            0.0
        } else {
            r.counters.iter().map(|c| c.managed_alloc_bytes_frame as f32 / 1024.0).sum::<f32>()
                / r.counters.len() as f32
        }
    };

    let mut names: BTreeMap<&str, (Option<&RecordedTrack>, Option<&RecordedTrack>)> = BTreeMap::new();
    for t in &base.tracks {
        names.entry(t.name.as_str()).or_default().0 = Some(t);
    }
    for t in &new.tracks {
        names.entry(t.name.as_str()).or_default().1 = Some(t);
    }
    let mut tracks = Vec::with_capacity(names.len());
    for (name, (bt, nt)) in names {
        let base_avg = bt.map_or(0.0, |t| t.average);
        let new_avg = nt.map_or(0.0, |t| t.average);
        let base_p95 = bt.map_or(0.0, |t| percentile_f32(&t.history, 0.95));
        let new_p95 = nt.map_or(0.0, |t| percentile_f32(&t.history, 0.95));
        let base_peak = bt.map_or(0.0, |t| t.peak);
        let new_peak = nt.map_or(0.0, |t| t.peak);
        let delta_ms = new_avg - base_avg;
        let delta_pct = if base_avg > 0.0001 { delta_ms / base_avg * 100.0 } else { 0.0 };
        tracks.push(TrackDiff {
            name: name.to_owned(),
            parent: nt.or(bt).and_then(|t| t.parent.clone()),
            is_gpu: nt.or(bt).is_some_and(|t| t.is_gpu),
            base_avg,
            new_avg,
            base_p95,
            new_p95,
            base_peak,
            new_peak,
            delta_ms,
            delta_pct,
        });
    }
    tracks.sort_by(|a, b| b.delta_ms.total_cmp(&a.delta_ms));
    RecordingDiff {
        base_frames: bf.len(),
        new_frames: nf.len(),
        base_avg_ms: avg(&bf),
        new_avg_ms: avg(&nf),
        base_p95_ms: percentile_f32(&bf, 0.95),
        new_p95_ms: percentile_f32(&nf, 0.95),
        base_p99_ms: percentile_f32(&bf, 0.99),
        new_p99_ms: percentile_f32(&nf, 0.99),
        base_gpu_ms: avg_gpu(base),
        new_gpu_ms: avg_gpu(new),
        base_draw_calls: avg_dc(base),
        new_draw_calls: avg_dc(new),
        base_alloc_kb: avg_alloc(base),
        new_alloc_kb: avg_alloc(new),
        tracks,
    }
}

/// Begins a dynamic scoped sample on this thread (for C# `Profiler.BeginSample` / `ProfilerMarker`).
pub fn begin_sample(name: &str) {
    let interned = intern_scope(name);
    let tracing = trace_enabled();
    let depth = THREAD_STATE.with(|s| {
        let mut st = s.borrow_mut();
        let d = st.stack.len() as u16;
        st.stack.push(interned);
        d
    });
    DYNAMIC_STACK.with(|d| d.borrow_mut().push((interned, Instant::now(), depth, tracing)));
}

/// Ends the innermost dynamic sample on this thread.
pub fn end_sample() {
    let popped = DYNAMIC_STACK.with(|d| d.borrow_mut().pop());
    let Some((name, start, depth, tracing)) = popped else { return };
    let end = Instant::now();
    let dur_us = end.saturating_duration_since(start).as_secs_f64() * 1_000_000.0;
    let ms = dur_us * 0.001;
    let record_span = tracing && trace_enabled();
    let (flush_samples, flush_spans) = THREAD_STATE
        .try_with(|s| {
            let mut st = s.borrow_mut();
            if let Some(i) = st.stack.iter().rposition(|n| *n == name) {
                st.stack.remove(i);
            }
            let parent = st.stack.last().copied();
            if st.pending_samples.len() < 4096 {
                st.pending_samples.push((name, parent, ms));
            }
            if record_span && st.pending_spans.len() < 4096 {
                let start_us = start.saturating_duration_since(*EPOCH).as_secs_f64() * 1_000_000.0;
                let thread_id = st.id;
                let thread_name = st.name;
                st.pending_spans.push(TraceSpan {
                    name: Cow::Borrowed(name),
                    parent: parent.map(Cow::Borrowed),
                    thread_id,
                    thread_name: Cow::Borrowed(thread_name),
                    frame: CURRENT_FRAME.load(Ordering::Relaxed),
                    start_us,
                    dur_us,
                    depth,
                    is_gpu: false,
                    category: Cow::Borrowed(scope_category(name)),
                });
            }
            (st.pending_samples.len() >= 128, st.pending_spans.len() >= 256)
        })
        .unwrap_or((false, false));
    if flush_samples {
        flush_samples_only();
    }
    if flush_spans {
        flush_spans_only();
    }
}

/// Adds the time until drop to the named track, nested in the scope open on this thread, and pushes a timeline span
/// when tracing is enabled.
pub struct Scope {
    name: &'static str,
    parent: Option<&'static str>,
    start: Instant,
    depth: u16,
    tracing: bool,
}

impl Scope {
    #[inline]
    pub fn new(name: &'static str) -> Self {
        let tracing = trace_enabled();
        let (parent, depth) = THREAD_STATE.with(|s| {
            let mut st = s.borrow_mut();
            let p = st.stack.last().copied();
            let d = st.stack.len() as u16;
            st.stack.push(name);
            (p, d)
        });
        Self { name, parent, start: Instant::now(), depth, tracing }
    }
}

impl Drop for Scope {
    #[inline]
    fn drop(&mut self) {
        let end = Instant::now();
        let dur_us = end.saturating_duration_since(self.start).as_secs_f64() * 1_000_000.0;
        let ms = dur_us * 0.001;
        let record_span = self.tracing && trace_enabled();
        let (flush_samples, flush_spans) = THREAD_STATE
            .try_with(|s| {
                let mut st = s.borrow_mut();
                // Scopes drop in reverse order; tolerate one dropped out of order.
                if let Some(i) = st.stack.iter().rposition(|n| *n == self.name) {
                    st.stack.remove(i);
                }
                if st.pending_samples.len() < 4096 {
                    st.pending_samples.push((self.name, self.parent, ms));
                }
                if record_span && st.pending_spans.len() < 4096 {
                    let start_us = self.start.saturating_duration_since(*EPOCH).as_secs_f64() * 1_000_000.0;
                    let thread_id = st.id;
                    let thread_name = st.name;
                    st.pending_spans.push(TraceSpan {
                        name: Cow::Borrowed(self.name),
                        parent: self.parent.map(Cow::Borrowed),
                        thread_id,
                        thread_name: Cow::Borrowed(thread_name),
                        frame: CURRENT_FRAME.load(Ordering::Relaxed),
                        start_us,
                        dur_us,
                        depth: self.depth,
                        is_gpu: self.name.starts_with("GPU."),
                        category: Cow::Borrowed(scope_category(self.name)),
                    });
                }
                (st.pending_samples.len() >= 128, st.pending_spans.len() >= 256)
            })
            .unwrap_or((false, false));
        if flush_samples {
            flush_samples_only();
        }
        if flush_spans {
            flush_spans_only();
        }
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
