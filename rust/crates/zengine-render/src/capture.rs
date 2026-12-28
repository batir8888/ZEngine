//! Frame debugger capture (FR-GFX-13) and per-pass GPU timers.
//!
//! While capture is on, every draw (or pass) of the next views is recorded as a [`FrameEvent`]; with a limit, the
//! draws after event `limit` are not queued, so the target shows the frame as it was at that event. The views of a
//! frame (its cameras, then its UI) add to one recording, which starts when the capture is (re)requested. GPU timers time
//! render passes with timestamp queries (when the adapter has them) and add the results to the profiler as
//! `"GPU.<pass>"` a few frames later, never waiting for the GPU. Where the adapter can write timestamps inside a
//! pass, the parts of the main pass (Opaque, Transparent, Lines) get their own tracks, as the C++ markers did.
//! `cpu_track` adds the matching `"CPU.<pass>"` tracks: the time spent preparing and recording each part.

/// One recorded draw (or pass) of a captured frame.
#[derive(Clone, Debug, Default, PartialEq)]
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
    pub instances: i32,
    pub is_compute: bool,
    pub shader_keywords: String,
    pub batch_break_reason: String,
    pub textures: Vec<String>,
    pub cbuffer_summary: String,
    pub render_target: String,
    pub gpu_ms: f32,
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
            instances: 1,
            is_compute: false,
            shader_keywords: String::new(),
            batch_break_reason: String::new(),
            textures: Vec::new(),
            cbuffer_summary: String::new(),
            render_target: String::new(),
            gpu_ms: 0.0,
        }
    }

    pub fn with_details(
        mut self,
        instances: i32,
        keywords: String,
        batch_break: String,
        textures: Vec<String>,
        render_target: String,
    ) -> Self {
        self.instances = instances.max(1);
        self.shader_keywords = keywords;
        self.batch_break_reason = batch_break;
        self.textures = textures;
        self.render_target = render_target;
        self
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

/// Canonical parent track for `GPU.*` passes so the Profiler call tree and GPU total never double-count.
pub(crate) fn gpu_parent_of(track: &'static str) -> Option<&'static str> {
    match track {
        "GPU.Opaque"
        | "GPU.Transparent"
        | "GPU.Sky"
        | "GPU.Sprites"
        | "GPU.Particles"
        | "GPU.VisualEffects"
        | "GPU.Lines"
        | "GPU.Occlusion.Late"
        | "GPU.DeferredLight"
        | "GPU.ForwardFallback" => Some("GPU.Main"),
        "GPU.GBuffer" | "GPU.ZPrepass" => Some("GPU.Opaque"),
        t if t.starts_with("GPU.Meshlets.") => Some("GPU.ZPrepass"),
        t if t.starts_with("GPU.Post.") => Some("GPU.PostProcess"),
        "GPU.Occlusion.Early" => Some("GPU.Occlusion"),
        _ => None,
    }
}

/// Canonical parent track for `CPU.*` passes so `Hierarchy` view shows nested render sub-stages accurately.
pub(crate) fn cpu_parent_of(track: &'static str) -> Option<&'static str> {
    if track.starts_with("CPU.Items.") {
        Some("CPU.Items")
    } else if track.starts_with("CPU.Shadows.") {
        Some("CPU.Shadows")
    } else if track.starts_with("CPU.Submit.") {
        Some("CPU.Submit")
    } else if track.starts_with("CPU.") {
        Some("Render.Scene")
    } else {
        None
    }
}

/// Adds `ms` to the results of `track`.
pub(crate) fn add_timing(out: &mut Vec<(&'static str, f64)>, track: &'static str, ms: f64) {
    match out.iter_mut().find(|(t, _)| *t == track) {
        Some((_, v)) => *v += ms,
        None => out.push((track, ms)),
    }
}

/// Publishes harvested per-slot GPU timings correlated directly with the frame that issued the command list.
pub(crate) fn publish_slot_timings(
    frame_id: u64,
    spans: &[(&'static str, f64, f64, f64)], // (track, ms, start_us, dur_us)
    last: &mut Vec<(&'static str, f64)>,
) {
    if spans.is_empty() {
        return;
    }
    let mut agg = Vec::new();
    {
        let mut p = zengine_platform::profiler::Profiler::get();
        for &(track, ms, start_us, dur_us) in spans {
            let parent = gpu_parent_of(track);
            let depth = if parent.is_some() { 1 } else { 0 };
            p.add_gpu_span_for_frame(frame_id, track, parent, ms, start_us, dur_us, depth);
            add_timing(&mut agg, track, ms);
        }
    }
    *last = agg;
}

/// Adds the CPU time since `start` to the profiler track `track` (`"CPU.<pass>"`) under its canonical parent.
pub(crate) fn cpu_track(track: &'static str, start: std::time::Instant) {
    zengine_platform::profiler::Profiler::get().add_explicit(
        track,
        cpu_parent_of(track),
        start.elapsed().as_secs_f64() * 1000.0,
    );
}
