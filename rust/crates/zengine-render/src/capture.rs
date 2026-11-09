//! Frame debugger capture (FR-GFX-13) and per-pass GPU timers.
//!
//! While capture is on, every draw (or pass) of the next views is recorded as a [`FrameEvent`]; with a limit, the
//! draws after event `limit` are not queued, so the target shows the frame as it was at that event. The views of a
//! frame (its cameras, then its UI) add to one recording, which starts when the capture is (re)requested. GPU timers time
//! render passes with timestamp queries (when the adapter has them) and add the results to the profiler as
//! `"GPU.<pass>"` a few frames later, never waiting for the GPU. Where the adapter can write timestamps inside a
//! pass, the parts of the main pass (Opaque, Transparent, Lines) get their own tracks, as the C++ markers did.
//! `cpu_track` adds the matching `"CPU.<pass>"` tracks: the time spent preparing and recording each part.

#[cfg(target_os = "emscripten")]
use std::sync::Arc;
#[cfg(target_os = "emscripten")]
use std::sync::atomic::{AtomicU8, Ordering};

/// One recorded draw (or pass) of a captured frame.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FrameEvent {
    pub pass: String,
    pub name: String,
    pub mesh: String,
    pub material: String,
    pub shader: String,
    pub blend: String,
    pub depth: String,
    pub raster: String,
    pub triangles: i32,
    pub vertices: i32,
}

impl FrameEvent {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        pass: &str,
        name: &str,
        mesh: &str,
        material: &str,
        shader: &str,
        blend: &str,
        depth: &str,
        raster: &str,
        triangles: i32,
        vertices: i32,
    ) -> Self {
        Self {
            pass: pass.into(),
            name: name.into(),
            mesh: mesh.into(),
            material: material.into(),
            shader: shader.into(),
            blend: blend.into(),
            depth: depth.into(),
            raster: raster.into(),
            triangles,
            vertices,
        }
    }
}

/// The event of a shadow caster.
pub(crate) fn shadow_event(name: &str, mesh: &str, triangles: i32, vertices: i32) -> FrameEvent {
    let (shader, blend, depth, raster) = ("Shadow (depth only)", "Opaque", "Less, write", "Solid, depth bias");
    FrameEvent::new("Shadows", name, mesh, "", shader, blend, depth, raster, triangles, vertices)
}

pub(crate) fn sky_event(panorama: bool) -> FrameEvent {
    let shader = if panorama { "Sky (panorama)" } else { "Sky (gradient)" };
    FrameEvent::new("Sky", "Skybox", "fullscreen triangle", "", shader, "Opaque", "Off", "No cull", 1, 3)
}

/// The event of a batch of `count` sprite vertices, named after its texture.
pub(crate) fn sprite_event(shader: &str, name: &str, count: u32) -> FrameEvent {
    let (t, v) = (count as i32 / 3, count as i32);
    FrameEvent::new("Sprites", name, "sprite quads", "", shader, "Alpha blend", "Test, no write", "No cull", t, v)
}

/// The event of a particle system of `vertices` billboard vertices.
pub(crate) fn particles_event(name: &str, texture: &str, additive: bool, vertices: i32) -> FrameEvent {
    let (blend, depth) = (if additive { "Additive" } else { "Alpha blend" }, "Test, no write");
    FrameEvent::new(
        "Particles",
        name,
        "billboards",
        texture,
        "Particle",
        blend,
        depth,
        "No cull",
        vertices / 3,
        vertices,
    )
}

/// The event of a visual effect of `vertices` quad vertices; `texture` is empty for the built-in one.
pub(crate) fn effect_event(name: &str, texture: &str, additive: bool, vertices: i32) -> FrameEvent {
    let tex = if texture.is_empty() { "Soft (builtin)" } else { texture };
    let (shader, blend) = ("Visual Effect", if additive { "Additive" } else { "Alpha blend" });
    let (t, v) = (vertices / 3, vertices);
    FrameEvent::new("Visual Effects", name, "particle quads", tex, shader, blend, "Test, no write", "No cull", t, v)
}

pub(crate) fn lines_event(vertices: i32) -> FrameEvent {
    let name = "Gizmos and debug lines";
    FrameEvent::new("Lines", name, "line list", "", "Line", "Alpha blend", "Test / off", "No cull", 0, vertices)
}

/// The event of post-processing; `effects` lists what runs.
pub(crate) fn post_event(effects: &str) -> FrameEvent {
    FrameEvent::new("PostProcess", effects, "fullscreen passes", "", "Post (HDR)", "Opaque", "Off", "No cull", 0, 3)
}

/// Capture state of the renderer.
pub(crate) struct Capture {
    /// Requested by the frame debugger.
    pub on: bool,
    /// Draws stop after this event (< 0: the whole frame).
    pub limit: i32,
    /// The view being rendered is recorded (`on` at the start of the last `render_scene`).
    pub capturing: bool,
    pub recording: Vec<FrameEvent>,
    /// The last complete recording.
    pub events: Vec<FrameEvent>,
    /// Scene views recorded so far in this capture.
    pub view: usize,
    /// Per scene view, the index of its post-processing event (-1: none), in this capture and in the previous one:
    /// stopping before it renders that view straight into the target.
    pub posts: Vec<i32>,
    pub prev_posts: Vec<i32>,
}

impl Default for Capture {
    fn default() -> Self {
        Self {
            on: false,
            limit: -1,
            capturing: false,
            recording: Vec::new(),
            events: Vec::new(),
            view: 0,
            posts: Vec::new(),
            prev_posts: Vec::new(),
        }
    }
}

impl Capture {
    /// A new recording (the frame debugger asks for a frame).
    pub fn restart(&mut self) {
        self.recording.clear();
        self.view = 0;
        self.prev_posts = std::mem::take(&mut self.posts);
    }

    /// Starts recording a scene view; returns its index in the capture.
    pub fn begin_view(&mut self) -> usize {
        self.view += 1;
        if self.capturing {
            self.posts.resize(self.view, -1);
        }
        self.view - 1
    }

    /// Records an event while capturing (the event is built only then). False when the draw is past the limit.
    pub fn record(&mut self, ev: impl FnOnce() -> FrameEvent) -> bool {
        if !self.capturing {
            return true;
        }
        let index = self.recording.len() as i32;
        self.recording.push(ev());
        self.limit < 0 || index <= self.limit
    }

    /// The next event's index while capturing.
    pub fn next_index(&self) -> i32 {
        if self.capturing { self.recording.len() as i32 } else { -1 }
    }

    /// Publishes the recording (end of a view or of its UI).
    pub fn publish(&mut self) {
        if self.capturing {
            self.events = self.recording.clone();
        }
    }

    pub fn stop_before_post(&self, view: usize) -> bool {
        let post = self.prev_posts.get(view).copied().unwrap_or(-1);
        self.capturing && self.limit >= 0 && post >= 0 && self.limit < post
    }
}

/// Submissions in flight that can be timed: a frame submits two or more and is read back frames later, and the ones
/// past the last free slot go untimed (with 4, a third of the GPU time of a frame was missing from the tracks).
pub(crate) const SLOTS: usize = 16;
/// Queries per submission (two per timed pass).
pub(crate) const QUERIES: u32 = 128;

#[cfg(target_os = "emscripten")]
const FREE: u8 = 0;
#[cfg(target_os = "emscripten")]
const MAPPING: u8 = 1;
#[cfg(target_os = "emscripten")]
const MAPPED: u8 = 2;
#[cfg(target_os = "emscripten")]
const FAILED: u8 = 3;

/// Adds `ms` to the results of `track`.
pub(crate) fn add_timing(out: &mut Vec<(&'static str, f64)>, track: &'static str, ms: f64) {
    match out.iter_mut().find(|(t, _)| *t == track) {
        Some((_, v)) => *v += ms,
        None => out.push((track, ms)),
    }
}

/// Adds the harvested results to the profiler and keeps them as the last ones (when there are any).
pub(crate) fn publish_timings(out: Vec<(&'static str, f64)>, last: &mut Vec<(&'static str, f64)>) {
    if !out.is_empty() {
        let mut p = zengine_platform::profiler::Profiler::get();
        for &(track, ms) in &out {
            p.add(track, ms);
        }
        *last = out;
    }
}

/// The queries of one submission and where their results go.
#[cfg(target_os = "emscripten")]
struct Slot {
    queries: wgpu::QuerySet,
    resolve: wgpu::Buffer,
    readback: wgpu::Buffer,
    /// (track, begin query) of the passes timed in this slot.
    spans: Vec<(&'static str, u32)>,
    state: Arc<AtomicU8>,
}

/// Timestamp queries around render passes, read back without waiting.
#[cfg(target_os = "emscripten")]
pub(crate) struct GpuTimers {
    slots: Vec<Slot>,
    /// The slot taking this submission's passes (None: timing unavailable or every slot still in flight).
    current: Option<usize>,
    period_ns: f32,
    /// Timestamps can be written between the draws of a pass (`TIMESTAMP_QUERY_INSIDE_PASSES`).
    inside_passes: bool,
    /// Results harvested last, per track (milliseconds).
    pub last: Vec<(&'static str, f64)>,
}

/// Adds the CPU time since `start` to the profiler track `track` (`"CPU.<pass>"`).
pub(crate) fn cpu_track(track: &'static str, start: std::time::Instant) {
    zengine_platform::profiler::Profiler::get().add(track, start.elapsed().as_secs_f64() * 1000.0);
}

#[cfg(target_os = "emscripten")]
impl GpuTimers {
    #[cfg(target_os = "emscripten")]
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> GpuTimers {
        let mut t = GpuTimers {
            slots: Vec::new(),
            current: None,
            period_ns: queue.get_timestamp_period(),
            inside_passes: device.features().contains(wgpu::Features::TIMESTAMP_QUERY_INSIDE_PASSES),
            last: Vec::new(),
        };
        if !device.features().contains(wgpu::Features::TIMESTAMP_QUERY) {
            return t;
        }
        let bytes = QUERIES as u64 * 8;
        t.slots = (0..SLOTS)
            .map(|_| Slot {
                queries: device.create_query_set(&wgpu::QuerySetDescriptor {
                    label: Some("gpu timers"),
                    ty: wgpu::QueryType::Timestamp,
                    count: QUERIES,
                }),
                resolve: device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("gpu timers resolve"),
                    size: bytes,
                    usage: wgpu::BufferUsages::QUERY_RESOLVE | wgpu::BufferUsages::COPY_SRC,
                    mapped_at_creation: false,
                }),
                readback: device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("gpu timers readback"),
                    size: bytes,
                    usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                }),
                spans: Vec::new(),
                state: Arc::new(AtomicU8::new(FREE)),
            })
            .collect();
        t
    }

    pub fn available(&self) -> bool {
        !self.slots.is_empty()
    }

    /// Whether parts of a pass can be timed ([`GpuTimers::pass`] queries written with `write_timestamp`).
    pub fn inside_passes(&self) -> bool {
        self.inside_passes && self.available()
    }

    /// Timestamp writes for a pass on `track` ("GPU.<pass>"), or None when this pass is not timed.
    #[cfg(target_os = "emscripten")]
    pub fn pass(&mut self, track: &'static str) -> Option<(wgpu::QuerySet, u32, u32)> {
        if self.current.is_none() {
            self.current =
                self.slots.iter().position(|s| s.state.load(Ordering::Acquire) == FREE && s.spans.is_empty());
        }
        let slot = &mut self.slots[self.current?];
        let begin = slot.spans.len() as u32 * 2;
        if begin + 2 > QUERIES {
            return None;
        }
        slot.spans.push((track, begin));
        Some((slot.queries.clone(), begin, begin + 1))
    }

    /// Resolves this submission's queries into the slot's readback buffer (call before finishing `enc`).
    #[cfg(target_os = "emscripten")]
    pub fn resolve(&mut self, enc: &mut wgpu::CommandEncoder) {
        let Some(i) = self.current else { return };
        let slot = &self.slots[i];
        let n = slot.spans.len() as u32 * 2;
        enc.resolve_query_set(&slot.queries, 0..n, &slot.resolve, 0);
        enc.copy_buffer_to_buffer(&slot.resolve, 0, &slot.readback, 0, n as u64 * 8);
    }

    /// After the submission: starts reading the slot's results back.
    #[cfg(target_os = "emscripten")]
    pub fn submitted(&mut self) {
        let Some(i) = self.current.take() else { return };
        let slot = &self.slots[i];
        let n = slot.spans.len() as u64 * 16;
        let state = slot.state.clone();
        state.store(MAPPING, Ordering::Release);
        slot.readback.slice(0..n).map_async(wgpu::MapMode::Read, move |r| {
            state.store(if r.is_ok() { MAPPED } else { FAILED }, Ordering::Release);
        });
    }

    /// Adds the results that arrived to the profiler (`wait`: block until every slot in flight is done).
    #[cfg(target_os = "emscripten")]
    pub fn harvest(&mut self, device: &wgpu::Device, wait: bool) {
        if self.slots.is_empty() {
            return;
        }
        let poll = if wait { wgpu::PollType::wait_indefinitely() } else { wgpu::PollType::Poll };
        let _ = device.poll(poll);
        let mut out: Vec<(&'static str, f64)> = Vec::new();
        for slot in &mut self.slots {
            match slot.state.load(Ordering::Acquire) {
                MAPPED => {
                    let n = slot.spans.len() as u64 * 16;
                    if let Ok(data) = slot.readback.slice(0..n).get_mapped_range() {
                        let ticks: &[u64] = bytemuck::cast_slice(&data);
                        for &(track, begin) in &slot.spans {
                            let (t0, t1) = (ticks[begin as usize], ticks[begin as usize + 1]);
                            if t1 >= t0 {
                                let ms = (t1 - t0) as f64 * self.period_ns as f64 / 1.0e6;
                                add_timing(&mut out, track, ms);
                            }
                        }
                    }
                    slot.readback.unmap();
                }
                FAILED => {}
                _ => continue,
            }
            slot.spans.clear();
            slot.state.store(FREE, Ordering::Release);
        }
        publish_timings(out, &mut self.last);
    }
}
