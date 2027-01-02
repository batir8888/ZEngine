//! The renderer on the engine's own backends (backlog G-1), one generic source specialized per backend through
//! [`super::backend::RenderBackend`]. It draws: windows (a swap chain the back buffer is copied to),
//! render targets, the UI pass, read-back and the scene pass of meshes, shadows and the sky ([`scene`]) with
//! post-processing ([`post`]), compute shaders of scripts ([`compute`]) and their ray tracing structures
//! ([`raytracing`]), and visual effects ([`effects`]).

use std::sync::{Mutex, Weak};

use super::backend::{
    OwnBind, OwnBuffer, OwnCommandList, OwnDevice, OwnPipelineCache, OwnSwapchain, OwnViewDesc, RenderBackend,
};
use super::occlusion::OcclusionCounts;
use super::streaming::Store;
use super::*;
use crate::rhi::{self, Address, Bind, Filter, Format, Program, SamplerDesc, TextureDesc, Usage, ViewDesc};
use zengine_gi_data::rt::{ProbeStats, RtObject};

pub(super) mod cluster_dag;
pub(super) mod command_buffer;
mod compute;
mod custom;
pub(super) mod ddgi;
mod effects;
mod gpu_particles;
mod instance_cull;
mod light_grid;
mod light_probes;
mod mesh_pool;
pub(super) mod meshlets;
pub(super) mod occlusion;
mod post;
pub(super) mod radiance_cascades;
mod raytracing;
mod reflection_probes;
pub(super) mod restir;
pub(super) mod rt_reflections;
mod scene;
mod temporal;
mod timers;
mod virtual_textures;
pub(super) mod volumetric;
pub(super) mod vsm;

/// The backend's view of a view of the renderer (None: one of another backend's renderer).
trait OwnViews {
    fn as_own<B: RenderBackend>(&self) -> Option<&Arc<B::View>>;
}

impl OwnViews for View {
    fn as_own<B: RenderBackend>(&self) -> Option<&Arc<B::View>> {
        self.backend_view()
    }
}

/// Deferred rectangular texture copy folded into the scene command list for [`State::render_viewport`].
struct ViewportCopy<B: RenderBackend> {
    src: Arc<B::View>,
    from: [u32; 2],
    dst: Arc<B::View>,
    to: [u32; 2],
    size: [u32; 2],
}

/// The UI program, built on first use.
struct UiProgram<B: RenderBackend> {
    program: Program,
    sampler: B::Sampler,
    point_sampler: B::Sampler,
    white: View,
}

pub struct State<B: RenderBackend> {
    device: B::Device,
    pipelines: B::PipelineCache,
    ui: Option<UiProgram<B>>,
    virtual_textures: virtual_textures::VirtualTextures<B>,
    /// Cached textures by asset address, with batched GPU uploads and GPU mipgen (backlog G-17.1).
    textures: Textures<B>,
    meshes: Cache<Mesh, scene::OwnMesh<B>>,
    /// The shared vertex and index buffers of `meshes`.
    mesh_pool: mesh_pool::MeshPool<B>,
    /// Shared vertex, lightmap-UV and index buffers for baked lightmapped meshes.
    lm_mesh_pool: mesh_pool::MeshPool<B>,
    /// The mesh renderers of the scene drawn last and of a few others, kept across frames; scratch: what
    /// a view's frustum keeps of them, by slot.
    draws: scene::DrawList<B>,
    other_draws: Vec<scene::DrawList<B>>,
    gathers: u64,
    visible: Vec<bool>,
    scene: Option<scene::ScenePass<B>>,
    /// Post-processing and FXAA.
    post: Option<post::PostPass<B>>,
    temporal: Option<temporal::Programs<B>>,
    timers: timers::Timers<B>,
    capture: Capture,
    stats: RendererStats,
    shaders: ShaderLibrary,
    /// Errors of shader files by path, for the editor.
    shader_errors: HashMap<String, String>,
    /// Materials with their own shaders.
    custom: custom::Customs<B>,
    compute: compute::OwnCompute<B>,
    /// Reads of compute buffers that do not wait for the GPU, by id ([`State::compute_read_start`]).
    compute_reads: compute::Reads<B>,
    /// Ray tracing acceleration structures of scripts, bottom level structures by mesh.
    rtas: raytracing::OwnRtas<B>,
    occlusion: occlusion::Occlusion<B>,
    /// Scratch: the batched UI vertex stream.
    ui_vertices: Vec<UiGpuVertex>,
    ui_draws: Vec<UiDraw<View>>,
    /// The target a frame is drawn into, copied to the window by [`State::present`].
    backbuffer: RenderTarget,
    /// The window's swap chain (none without a window).
    swapchain: Option<B::Swapchain>,
    /// Per-camera intermediate targets for views drawn into part of another ([`State::render_viewport`]) so
    /// split-screen cameras keep independent temporal history.
    viewport_rts: FastMap<(u64, u64), (RenderTarget, u64)>,
    viewport_frame: u64,
    /// The target of the frame drawn at a lower resolution, kept for the next frame.
    low_res: Option<RenderTarget>,
    /// The scene's target of temporal frames, apart from `low_res`: such a frame may be drawn into that one.
    temporal_low: Option<RenderTarget>,
    /// Reflection probes: their cubemaps and slots.
    reflection: reflection_probes::Probes<B>,
    /// Gizmos and debug lines for the next view that draws them.
    lines: super::debug_lines::DebugLines,
    /// The quads of the sprite pass, with its caches.
    sprites: super::sprite_quads::SpriteQuads,
    /// Visual effects: their programs by asset version and particle buffers by component.
    effects: effects::Effects<B>,
    /// GPU-simulated `ParticleSystem` compute states and indirect draw buffers.
    gpu_particles: gpu_particles::GpuParticles<B>,
    /// Double-buffered `Send + Sync` render worlds (backlog A-7 / A-1): main thread extracts into `back`, render
    /// thread reads `front` without touching `&Scene`.
    worlds: super::world::DoubleBufferedWorld,
    /// GPU upload command list recorded during [`State::prepare_extracted_scene`] and consumed by the first view of
    /// that frame on the render thread.
    pending_upload: Option<B::CommandList>,
    /// Deferred viewport `keep_color` copy-in folded into the scene command list (backlog G-13.5).
    viewport_copy_in: Option<ViewportCopy<B>>,
    /// Deferred viewport copy-out folded into the scene command list before submit (backlog G-13.5).
    viewport_copy_out: Option<ViewportCopy<B>>,
    /// Use bindless material tables + descriptor indexing when the device supports it.
    bindless_on: bool,
    /// Camera distance threshold for v3 lightmap atlas streaming (0 disables eviction/streaming).
    lightmap_stream_distance: f32,
    /// What was reported as not ported, once each.
    warned: Mutex<FastSet<&'static str>>,
    /// Reusable scratch buffers/meshes for `CommandBuffer` execution (backlog A-5).
    cmd_scratch: command_buffer::CmdScratch<B>,
    /// Last compiled per-view `RenderGraph` for inspection/testing (backlog A-5).
    last_graph: Option<crate::renderer::CompiledGraph>,
    /// Throttled shader stamp-epoch state: `(db_ptr, db_version)` and last check instant (backlog G-17.2).
    last_stamp_db: (usize, u64),
    last_stamp_time: Option<std::time::Instant>,
    /// Fence values of recent scene submissions, pacing CPU to at most 2 scene frames ahead of the GPU
    /// (prevents 2-frame beat oscillation between heavy scene submits and lightweight UI submits).
    #[cfg_attr(target_os = "emscripten", allow(dead_code))]
    scene_fences: std::collections::VecDeque<u64>,
}

impl<B: RenderBackend> State<B> {
    /// A renderer without a window; `debug`: with the backend's debug layer.
    pub fn headless(debug: bool) -> Result<State<B>, String> {
        let device = B::Device::new(debug)?;
        let backbuffer = render_target::<B>(&device, 1, 1)?;
        let timers = timers::Timers::new(&device);
        let bindless_on = device.bindless() && std::env::var_os("ZENGINE_BINDLESS").is_none_or(|v| v != "0");
        let lightmap_stream_distance = std::env::var("ZENGINE_LIGHTMAP_STREAM_DISTANCE")
            .ok()
            .and_then(|v| v.parse::<f32>().ok())
            .filter(|v| *v > 0.0)
            .unwrap_or(0.0);
        Ok(State {
            timers,
            capture: Capture::default(),
            device,
            pipelines: B::PipelineCache::default(),
            ui: None,
            virtual_textures: Default::default(),
            textures: Textures::default(),
            meshes: Cache::default(),
            mesh_pool: Default::default(),
            lm_mesh_pool: mesh_pool::MeshPool::with_uv2(),
            draws: Default::default(),
            other_draws: Vec::new(),
            gathers: 0,
            visible: Vec::new(),
            scene: None,
            post: None,
            temporal: None,
            stats: RendererStats::default(),
            shaders: ShaderLibrary::default(),
            shader_errors: HashMap::new(),
            custom: Default::default(),
            compute: Default::default(),
            compute_reads: Default::default(),
            rtas: Default::default(),
            occlusion: Default::default(),
            ui_vertices: Vec::new(),
            ui_draws: Vec::new(),
            backbuffer,
            swapchain: None,
            viewport_rts: FastMap::default(),
            viewport_frame: 0,
            low_res: None,
            temporal_low: None,
            reflection: Default::default(),
            lines: Default::default(),
            sprites: Default::default(),
            effects: Default::default(),
            gpu_particles: Default::default(),
            worlds: Default::default(),
            pending_upload: None,
            viewport_copy_in: None,
            viewport_copy_out: None,
            bindless_on,
            lightmap_stream_distance,
            warned: Mutex::new(FastSet::default()),
            cmd_scratch: Default::default(),
            last_graph: None,
            last_stamp_db: (0, u64::MAX),
            last_stamp_time: None,
            scene_fences: std::collections::VecDeque::with_capacity(4),
        })
    }

    /// A renderer presenting to `window`; `debug`: with the backend's debug layer.
    pub fn for_window(window: &zengine_platform::Window, debug: bool) -> Result<State<B>, String> {
        let mut s = State::<B>::headless(debug)?;
        s.swapchain = Some(s.device.create_swapchain(window)?);
        s.resize_backbuffer(window.width(), window.height());
        Ok(s)
    }

    /// The debug layer's messages so far (empty without it).
    pub fn debug_messages(&self) -> Vec<String> {
        self.device.debug_messages()
    }

    /// Logs a failure once per kind.
    fn failed(&self, what: &'static str, e: &str) {
        let mut warned = self.warned.lock().unwrap_or_else(|e| e.into_inner());
        if warned.insert(what) {
            log_error!("Renderer ({}): {what}: {e}", B::NAME);
        }
    }

    pub fn description(&self) -> String {
        format!("{} on {}", B::NAME, self.device.name())
    }

    pub fn take_gpu_time(&self) -> Option<(f32, u32)> {
        self.device.take_gpu_time().or_else(|| self.timers.take_gpu_time())
    }

    pub fn has_gpu_mesh(&self, mesh: &Arc<Mesh>) -> bool {
        self.meshes.contains(mesh)
    }

    pub fn has_gpu_texture(&self, texture: &Arc<Texture>) -> bool {
        self.textures.views.contains_key(&(Arc::as_ptr(texture) as usize))
    }

    pub fn stats(&self) -> &RendererStats {
        &self.stats
    }

    pub fn restore_stats(&mut self, s: RendererStats) {
        self.stats = s;
    }

    pub fn create_render_target(&self, width: u32, height: u32) -> RenderTarget {
        // A texture the device cannot make leaves nothing to return.
        render_target::<B>(&self.device, width, height).unwrap_or_else(|e| panic!("{} render target: {e}", B::NAME))
    }

    pub fn readback_rgba(&self, rt: &RenderTarget) -> Option<Vec<u8>> {
        let view = rt.unorm_view.as_own::<B>()?;
        self.device.read_back(view).map_err(|e| self.failed("read-back", &e)).ok()
    }

    /// Starts copying the pixels of `rt` to memory without waiting for the GPU (browsers cannot).
    #[cfg(target_os = "emscripten")]
    pub fn readback_rgba_start(&self, rt: &RenderTarget) -> Option<B::PendingReadBack> {
        let view = rt.unorm_view.as_own::<B>()?;
        self.device.read_back_start(view).map_err(|e| self.failed("read-back", &e)).ok()
    }

    /// The pixels of a [`State::readback_rgba_start`] once the GPU copied them: `Some(None)` when the copy failed.
    #[cfg(target_os = "emscripten")]
    pub fn readback_rgba_take(&self, r: &B::PendingReadBack) -> Option<Option<Vec<u8>>> {
        self.device.read_back_take(r).map(|px| px.map_err(|e| self.failed("read-back", &e)).ok())
    }

    pub fn resize_render_target(&self, rt: &mut RenderTarget, width: u32, height: u32) {
        if (width.max(1), height.max(1)) != (rt.width, rt.height) {
            *rt = self.create_render_target(width, height);
        }
    }

    pub fn backbuffer(&mut self) -> &mut RenderTarget {
        &mut self.backbuffer
    }

    pub fn resize_backbuffer(&mut self, width: u32, height: u32) {
        let (w, h) = (width.max(1), height.max(1));
        if (w, h) != (self.backbuffer.width, self.backbuffer.height) {
            match render_target::<B>(&self.device, w, h) {
                Ok(rt) => self.backbuffer = rt,
                Err(e) => self.failed("back buffer", &e),
            }
        }
        if let Some(chain) = &mut self.swapchain
            && chain.size() != (w, h)
            && let Err(e) = self.device.resize_swapchain(chain, w, h)
        {
            self.failed("resizing the window's buffers", &e);
            self.swapchain = None;
        }
    }

    /// Clears the back buffer (`rgba` in gamma space, as authored).
    pub fn begin_backbuffer(&mut self, rgba: [f32; 4]) {
        let lin = |c: f32| c.max(0.0).powf(2.2);
        let Some(target) = self.backbuffer.srgb_view.as_own::<B>() else { return };
        let result = self.device.command_list().and_then(|mut list| {
            list.clear(target, [lin(rgba[0]), lin(rgba[1]), lin(rgba[2]), rgba[3]]);
            self.device.submit(list)
        });
        if let Err(e) = result {
            self.failed("clearing the back buffer", &e);
        }
    }

    /// Copies `self.backbuffer` to the swap chain's `back` buffer using a direct GPU texture copy when format,
    /// dimensions, and surface usage match, falling back to the fullscreen UI blit otherwise (backlog G-13.5).
    fn blit_backbuffer_to_swapchain(
        &mut self,
        list: &mut B::CommandList,
        back: &B::Texture,
        can_copy: bool,
    ) -> Result<(), String> {
        let d = back.desc();
        let (format, w, h) = (d.format, d.width, d.height);
        if can_copy
            && let Some(src) = self.backbuffer.unorm_view.as_own::<B>().cloned()
            && src.desc().format == format
            && (self.backbuffer.width, self.backbuffer.height) == (w, h)
        {
            list.copy_texture(&src, back);
            return Ok(());
        }
        self.show_backbuffer_in(list, back, format, w, h)
    }

    /// Shows the back buffer in the window (a no-op without one). `vsync`: at the next vertical blank.
    pub fn present(&mut self, vsync: bool) {
        let Some(mut chain) = self.swapchain.take() else { return };
        let result = chain.acquire().and_then(|()| {
            self.device.command_list().and_then(|mut list| {
                let can_copy = chain.can_copy_to_back_buffer();
                let back = chain.back_buffer();
                self.blit_backbuffer_to_swapchain(&mut list, back, can_copy)?;
                self.device.present(&mut chain, list, vsync)
            })
        });
        self.swapchain = chain.has_buffers().then_some(chain);
        if let Err(e) = result {
            self.failed("presenting", &e);
        }
    }

    /// Draws UI into the back buffer and presents to the swap chain in a single command list and queue submit
    /// (backlog G-13.5), avoiding a separate UI submit when no read-back sits between UI and present.
    pub fn draw_ui_and_present(&mut self, data: &UiDrawData, vsync: bool) {
        if data.vertices.is_empty() {
            self.present(vsync);
            return;
        }
        let Some(mut chain) = self.swapchain.take() else {
            let Some(target) = self.backbuffer.srgb_view.as_own::<B>().cloned() else { return };
            let size = (self.backbuffer.width, self.backbuffer.height);
            let _p = zengine_platform::profile!("Render.UI");
            let cpu_start = std::time::Instant::now();
            let result = self.device.command_list().and_then(|mut list| {
                let span = self.timers.begin(&mut list, "GPU.UI");
                self.draw_ui_in(&mut list, data, &target, COLOR_SRGB, size, true)?;
                self.timers.end(&mut list, span);
                self.submit_timed(list).map(drop)
            });
            if let Err(e) = result {
                self.timers.discard();
                self.failed("the UI pass", &e);
            }
            self.capture.publish();
            cpu_track("CPU.UI", cpu_start);
            return;
        };
        let _p = zengine_platform::profile!("Render.UI");
        let cpu_start = std::time::Instant::now();
        let Some(target) = self.backbuffer.srgb_view.as_own::<B>().cloned() else {
            self.swapchain = Some(chain);
            return;
        };
        let size = (self.backbuffer.width, self.backbuffer.height);
        let result = chain.acquire().and_then(|()| {
            self.device.command_list().and_then(|mut list| {
                let span = self.timers.begin(&mut list, "GPU.UI");
                self.draw_ui_in(&mut list, data, &target, COLOR_SRGB, size, true)?;
                self.timers.end(&mut list, span);
                let can_copy = chain.can_copy_to_back_buffer();
                let back = chain.back_buffer();
                self.blit_backbuffer_to_swapchain(&mut list, back, can_copy)?;
                self.timers.resolve(&mut list);
                let fence = self.device.present(&mut chain, list, vsync)?;
                self.timers.submitted(fence);
                Ok(())
            })
        });
        self.swapchain = chain.has_buffers().then_some(chain);
        if let Err(e) = result {
            self.timers.discard();
            self.failed("presenting", &e);
        }
        self.capture.publish();
        cpu_track("CPU.UI", cpu_start);
    }

    /// Copies the encoded image of the back buffer to `target` (`format`, `cw` x `ch`), as [`State::present`]
    /// does to the window.
    pub fn show_backbuffer(&mut self, target: &View, format: rhi::Format, cw: u32, ch: u32) {
        let Some(target) = target.as_own::<B>() else { return };
        let result = self.device.command_list().and_then(|mut list| {
            self.show_backbuffer_in(&mut list, target, format, cw, ch)?;
            self.device.submit(list)
        });
        if let Err(e) = result {
            self.failed("showing the back buffer", &e);
        }
    }

    /// [`State::show_backbuffer`] recorded into `list`: a zero-allocation full-screen UI quad of the back buffer's
    /// linear view.
    fn show_backbuffer_in(
        &mut self,
        list: &mut B::CommandList,
        target: &B::View,
        format: rhi::Format,
        cw: u32,
        ch: u32,
    ) -> Result<(), String> {
        if self.ui.is_none() {
            self.ui = Some(ui_program::<B>(&self.device)?);
        }
        let ui = self.ui.as_ref().expect("UI program");
        let Some(src) = self.backbuffer.unorm_view.as_own::<B>() else {
            return Err("a back buffer of another renderer".into());
        };
        let (w, h) = (cw.max(1) as f32, ch.max(1) as f32);
        let encode = !format.is_srgb() && self.backbuffer.unorm_view.decoded;
        let slot = if encode { UI_ENCODE } else { 0 };
        let clip = [0.0, 0.0, w, h];
        let verts: [UiGpuVertex; 6] = [[0.0, 0.0], [w, 0.0], [w, h], [0.0, 0.0], [w, h], [0.0, h]]
            .map(|p| UiGpuVertex { pos: p, uv: [p[0] / w, p[1] / h], color: [1.0; 4], clip, slot });
        let key = ui_pipeline_key(ui.program.id, format);
        let pipeline = self.pipelines.get(&self.device, &ui.program, &key)?;
        let screen = [w, h, 0.0, 0.0];
        list.set_target(target);
        list.set_pipeline(pipeline);
        list.set_constants(3, bytemuck::cast_slice(&screen))?;
        list.set_vertex_data(0, bytemuck::cast_slice(&verts))?;
        list.set_samplers(&[ui.sampler; 3])?;
        let white = ui.white.as_own::<B>().expect("white");
        let mut slots: [Option<&B::View>; UI_TEXTURE_SLOTS] = [Some(white.as_ref()); UI_TEXTURE_SLOTS];
        slots[0] = Some(src.as_ref());
        list.set_textures(&slots)?;
        list.draw_from(6, 1, 0, 0);
        Ok(())
    }

    pub fn is_capturing(&self) -> bool {
        self.capture.on
    }

    /// Draws the scene as `vp` sees it into render texture `tex` (a texture with `render_target` set; other textures
    /// are ignored). Materials that sample `tex` read black meanwhile.
    pub fn render_to_texture(
        &mut self,
        db: &mut AssetDatabase,
        scene: &mut Scene,
        vp: &ViewParams<'_>,
        tex: &Arc<Texture>,
    ) {
        self.render_to_texture_inner(db, Some(scene), vp, tex);
    }

    /// Draws an already-prepared frame's [`RenderWorld`] into render texture `tex` without touching `Scene`.
    pub fn render_prepared_to_texture(
        &mut self,
        db: &mut AssetDatabase,
        vp: &ViewParams<'_>,
        tex: &Arc<Texture>,
    ) -> Vec<(ObjectId, f32, i32)> {
        self.render_to_texture_inner(db, None, vp, tex)
    }

    fn render_to_texture_inner(
        &mut self,
        db: &mut AssetDatabase,
        scene: Option<&mut Scene>,
        vp: &ViewParams<'_>,
        tex: &Arc<Texture>,
    ) -> Vec<(ObjectId, f32, i32)> {
        if !tex.render_target || self.render_texture_target(tex).is_none() {
            return Vec::new();
        }
        let key = Arc::as_ptr(tex) as usize;
        let Some(mut rt) = self.textures.targets.get_mut(&key).and_then(|t| t.1.take()) else {
            return Vec::new();
        };
        self.textures.drawing_into = key;
        let feedback = self.render_scene_inner(db, scene, vp, &mut rt);
        self.textures.drawing_into = 0;
        if let Some(t) = self.textures.targets.get_mut(&key) {
            t.1 = Some(rt);
        }
        feedback
    }

    /// The target of render texture `tex` (created on first use), e.g. to draw UI into it or read it back.
    pub fn render_texture_target(&mut self, tex: &Arc<Texture>) -> Option<&mut RenderTarget> {
        if let Err(e) = render_texture::<B>(&self.device, &mut self.textures, tex) {
            self.failed("render texture", &e);
            return None;
        }
        self.textures.targets.get_mut(&(Arc::as_ptr(tex) as usize)).and_then(|t| t.1.as_mut())
    }

    pub fn texture_view(&mut self, tex: &Arc<Texture>) -> Option<View> {
        let result = upload::<B>(&self.device, &mut self.textures, tex);
        let view = result.map_err(|e| self.failed("texture upload", &e)).ok().flatten().map(|(view, _)| view);
        if let Err(e) = self.textures.flush(&self.device) {
            self.failed("texture upload", &e);
        }
        view
    }

    pub fn set_frame_capture(&mut self, on: bool, limit: i32) {
        self.capture.on = on;
        self.capture.limit = limit;
        if on {
            self.capture.restart();
        }
    }

    pub fn frame_events(&self) -> &[FrameEvent] {
        &self.capture.events
    }

    pub fn gpu_timing_available(&self) -> bool {
        self.timers.available()
    }

    pub fn gpu_pass_parts_timed(&self) -> bool {
        self.timers.available()
    }

    pub fn collect_gpu_timings(&mut self, wait: bool) -> Vec<(&'static str, f64)> {
        self.timers.harvest(&self.device, wait);
        self.timers.last.clone()
    }

    pub fn draw_line(&mut self, a: Vec3, b: Vec3, c: Color, depth_test: bool) {
        self.lines.line(a, b, c, depth_test);
    }

    pub fn draw_box(&mut self, b: &Aabb, c: Color, depth_test: bool) {
        self.lines.aabb(b, c, depth_test);
    }

    pub fn draw_oriented_box(&mut self, world: &Mat4, center: Vec3, ext: Vec3, c: Color, depth_test: bool) {
        self.lines.oriented_box(world, center, ext, c, depth_test);
    }

    #[allow(clippy::too_many_arguments)]
    pub fn draw_circle(&mut self, center: Vec3, u: Vec3, v: Vec3, r: f32, c: Color, depth_test: bool, segments: u32) {
        self.lines.circle(center, u, v, r, c, depth_test, segments);
    }

    pub fn draw_arrow_head(&mut self, tip: Vec3, dir: Vec3, length: f32, radius: f32, c: Color, depth_test: bool) {
        self.lines.arrow_head(tip, dir, length, radius, c, depth_test);
    }

    /// Sets the queued lines aside (e.g. lines meant for another view) and brings them back later.
    pub fn stash_lines(&mut self) {
        self.lines.stash();
    }

    pub fn restore_lines(&mut self) {
        self.lines.restore();
    }

    pub fn clear_lines(&mut self) {
        self.lines.clear();
    }

    pub fn queued_line_count(&self) -> usize {
        self.lines.len()
    }

    pub fn render_scene(
        &mut self,
        db: &mut AssetDatabase,
        scene: &mut Scene,
        vp: &ViewParams<'_>,
        rt: &mut RenderTarget,
    ) {
        self.render_scene_inner(db, Some(scene), vp, rt);
    }

    /// Renders an already-prepared frame's [`RenderWorld`] into `rt` without borrowing `Scene` (backlog A-1).
    pub fn render_prepared_view(
        &mut self,
        db: &mut AssetDatabase,
        vp: &ViewParams<'_>,
        rt: &mut RenderTarget,
    ) -> Vec<(ObjectId, f32, i32)> {
        self.render_scene_inner(db, None, vp, rt)
    }

    fn render_scene_inner(
        &mut self,
        db: &mut AssetDatabase,
        scene: Option<&mut Scene>,
        vp: &ViewParams<'_>,
        rt: &mut RenderTarget,
    ) -> Vec<(ObjectId, f32, i32)> {
        if let Some([x, y, w, h]) = vp.viewport {
            let (x, y) = (x.min(rt.width), y.min(rt.height));
            let rect = [x, y, w.min(rt.width - x), h.min(rt.height - y)];
            if rect != [0, 0, rt.width, rt.height] {
                return match self.render_viewport(db, scene, vp, rt, rect) {
                    Ok(feedback) => feedback,
                    Err(e) => {
                        self.failed("a viewport", &e);
                        Vec::new()
                    }
                };
            }
        }
        let _p = zengine_platform::profile!("Render.Scene");
        // Only check shader file timestamps on disk when the asset DB changed or every 250 ms (backlog G-17.2).
        let db_key = (db as *const AssetDatabase as usize, db.version());
        let need_stamp = self.last_stamp_db != db_key
            || self.last_stamp_time.is_none_or(|t| t.elapsed() >= std::time::Duration::from_millis(250));
        if need_stamp {
            db.new_stamp_epoch();
            self.last_stamp_db = db_key;
            self.last_stamp_time = Some(std::time::Instant::now());
        }
        // FSR 3.1: the project's upscaling, else temporal anti-aliasing at the target's size.
        let taa = match vp.antialiasing {
            Antialiasing::Taa { sharpness } if !crate::program::no_compute() => Some((1.0, sharpness)),
            _ => None,
        };
        let temporal = vp.temporal_upscale.or(taa);
        let result = if let Some((scale, sharpness)) =
            temporal.filter(|_| !vp.keep_color && !vp.keep_depth && !self.capture.on)
        {
            self.render_temporal(db, scene, vp, rt, scale, sharpness)
        } else if matches!(vp.antialiasing, Antialiasing::FastTaa { .. })
            && !vp.keep_color
            && !vp.keep_depth
            && !self.capture.on
        {
            rt.temporal = None;
            // Apply an 8-sample Halton (2, 3) subpixel jitter to projection for single-pass FastTAA.
            let frame_idx = rt
                .fast_taa
                .as_mut()
                .and_then(|b| b.downcast_mut::<post::FastTaaHistory<B>>())
                .map(|h| {
                    let i = h.frame;
                    h.frame = h.frame.wrapping_add(1);
                    i
                })
                .unwrap_or(0);
            let mut jittered = vp.clone();
            const HALTON8: [(f32, f32); 8] = [
                (0.5000, 0.3333),
                (0.2500, 0.6667),
                (0.7500, 0.1111),
                (0.1250, 0.4444),
                (0.6250, 0.7778),
                (0.3750, 0.2222),
                (0.8750, 0.5556),
                (0.0625, 0.8889),
            ];
            let (hx, hy) = HALTON8[(frame_idx as usize) % HALTON8.len()];
            let jx = (hx - 0.5) * 2.0 / rt.width.max(1) as f32;
            let jy = (hy - 0.5) * 2.0 / rt.height.max(1) as f32;
            jittered.proj.m[2][0] += jx;
            jittered.proj.m[2][1] += jy;
            self.try_render_scene(db, scene, &jittered, rt, None)
        } else {
            if !vp.keep_color {
                rt.temporal = None;
            }
            self.try_render_scene(db, scene, vp, rt, None)
        };
        let feedback = match result {
            Ok(feedback) => feedback,
            Err(e) => {
                self.timers.discard();
                self.failed("the scene pass", &e);
                Vec::new()
            }
        };
        self.capture.publish();
        feedback
    }

    fn render_temporal(
        &mut self,
        db: &mut AssetDatabase,
        scene: Option<&mut Scene>,
        vp: &ViewParams<'_>,
        dst: &mut RenderTarget,
        scale: f32,
        sharpness: f32,
    ) -> Result<Vec<(ObjectId, f32, i32)>, String> {
        let mut low = match self.temporal_low.take() {
            Some(rt) if (rt.width, rt.height) == low_size(dst.width, dst.height, scale) => rt,
            _ => {
                let (w, h) = low_size(dst.width, dst.height, scale);
                self.create_render_target(w, h)
            }
        };
        let scene_uid = scene.as_deref().map_or_else(|| self.worlds.front().scene_uid, Scene::uid);
        let result = (|| {
            if crate::program::no_compute() {
                let saved_out = self.viewport_copy_out.take();
                let feedback = self.try_render_scene(db, scene, vp, &mut low, None)?;
                self.viewport_copy_out = saved_out;
                self.try_upscale(&low, dst, true, 2.0 * (1.0 - sharpness))?;
                return Ok(feedback);
            }
            if self.temporal.is_none() {
                self.temporal = Some(temporal::Programs::new(&self.device)?);
            }
            let size = [low.width, low.height, dst.width, dst.height];
            let camera = (scene_uid, vp.history);
            let mut history = match dst.temporal.take().and_then(|h| h.downcast::<temporal::History<B>>().ok()) {
                Some(h) if h.size == size && h.camera == camera => h,
                _ => Box::new(temporal::History::<B>::new(&self.device, size, camera)?),
            };
            history.sharpness = sharpness;
            let jittered = history.start(vp);
            let feedback = self.try_render_scene(db, scene, &jittered, &mut low, Some((&mut history, dst, vp)))?;
            dst.temporal = Some(history);
            Ok(feedback)
        })();
        self.temporal_low = Some(low);
        result
    }

    /// The view `vp` into the `rect` (x, y, width, height) of `rt` only: drawn into a target of the
    /// rectangle's size (with `keep_color`, what `rt` holds there copied in first) and copied into place.
    fn render_viewport(
        &mut self,
        db: &mut AssetDatabase,
        scene: Option<&mut Scene>,
        vp: &ViewParams<'_>,
        rt: &mut RenderTarget,
        rect: [u32; 4],
    ) -> Result<Vec<(ObjectId, f32, i32)>, String> {
        let [x, y, w, h] = rect;
        if w == 0 || h == 0 {
            return Ok(Vec::new());
        }
        self.viewport_frame += 1;
        let now = self.viewport_frame;
        self.viewport_rts.retain(|_, (_, last)| now.saturating_sub(*last) <= 64);
        let scene_uid = scene.as_deref().map_or_else(|| self.worlds.front().scene_uid, Scene::uid);
        let key = (scene_uid, vp.history);
        let own_history = vp.history != 0 && !vp.keep_color;
        let mut sub = match self.viewport_rts.remove(&key) {
            Some((t, _)) if (t.width, t.height) == (w, h) => t,
            _ => render_target::<B>(&self.device, w, h)?,
        };
        let view = |rt: &RenderTarget| rt.unorm_view.as_own::<B>().cloned().ok_or("a target of another renderer");
        let (whole, part) = (view(rt)?, view(&sub)?);
        // Fold keep_color copy-in and final copy-out directly into the single scene command list (backlog G-13.5).
        self.viewport_copy_in = vp.keep_color.then(|| ViewportCopy {
            src: whole.clone(),
            from: [x, y],
            dst: part.clone(),
            to: [0, 0],
            size: [w, h],
        });
        self.viewport_copy_out = Some(ViewportCopy { src: part, from: [0, 0], dst: whole, to: [x, y], size: [w, h] });
        let mut inner = ViewParams { viewport: None, keep_depth: false, ..vp.clone() };
        if !own_history {
            if matches!(inner.antialiasing, Antialiasing::Taa { .. }) {
                inner.antialiasing = Antialiasing::Smaa;
            }
            sub.has_prev = false;
        }
        let feedback = self.render_scene_inner(db, scene, &inner, &mut sub);
        self.viewport_copy_in = None;
        if let Some(c) = self.viewport_copy_out.take() {
            // Fallback if the inner pass exited early without consuming the copy-out.
            let mut list = self.device.command_list()?;
            list.copy_texture_rect(&c.src, c.from, &c.dst, c.to, c.size);
            self.device.submit(list)?;
        }
        self.viewport_rts.insert(key, (sub, now));
        Ok(feedback)
    }

    pub fn shaders(&mut self) -> &mut ShaderLibrary {
        &mut self.shaders
    }

    pub fn shader_error(&self, project_path: &str) -> &str {
        self.shader_errors.get(project_path).map_or("", String::as_str)
    }

    pub fn take_low_res(&mut self, width: u32, height: u32, scale: f32) -> RenderTarget {
        let (w, h) = low_size(width, height, scale);
        match self.low_res.take() {
            Some(rt) if (rt.width, rt.height) == (w, h) => rt,
            _ => self.create_render_target(w, h),
        }
    }

    pub fn put_low_res(&mut self, rt: RenderTarget) {
        self.low_res = Some(rt);
    }

    /// Upscales `src` into `dst`: FidelityFX Super Resolution 1 when `fsr` (sharpened by `sharpness` stops), else
    /// bilinear.
    pub fn upscale(&mut self, src: &RenderTarget, dst: &RenderTarget, fsr: bool, sharpness: f32) {
        if let Err(e) = self.try_upscale(src, dst, fsr, sharpness) {
            self.failed("upscaling", &e);
        }
    }

    fn try_upscale(&mut self, src: &RenderTarget, dst: &RenderTarget, fsr: bool, sharpness: f32) -> Result<(), String> {
        if self.post.is_none() {
            self.post = Some(post::PostPass::new(&self.device)?);
        }
        let post = self.post.as_mut().expect("made");
        let mut list = self.device.command_list()?;
        post.upscale(&mut list, &self.device, &mut self.pipelines, src, dst, fsr, sharpness)?;
        if let Some(c) = self.viewport_copy_out.take() {
            list.copy_texture_rect(&c.src, c.from, &c.dst, c.to, c.size);
        }
        self.device.submit(list).map(drop)
    }

    /// The UI pass: the batches merged ([`merge_ui_batches`]), alpha-blended over `rt`.
    pub fn draw_ui(&mut self, data: &UiDrawData, rt: &RenderTarget) {
        if data.vertices.is_empty() {
            return;
        }
        let _p = zengine_platform::profile!("Render.UI");
        let cpu_start = std::time::Instant::now();
        if let Err(e) = self.try_draw_ui(data, rt) {
            self.timers.discard();
            self.failed("the UI pass", &e);
        }
        self.capture.publish();
        cpu_track("CPU.UI", cpu_start);
    }

    fn try_draw_ui(&mut self, data: &UiDrawData, rt: &RenderTarget) -> Result<(), String> {
        let Some(target) = rt.srgb_view.as_own::<B>() else { return Err("a target of another renderer".into()) };
        let mut list = self.device.command_list()?;
        let span = self.timers.begin(&mut list, "GPU.UI");
        self.draw_ui_in(&mut list, data, target, COLOR_SRGB, (rt.width, rt.height), true)?;
        self.timers.end(&mut list, span);
        self.submit_timed(list).map(drop)
    }

    /// Submits `list` (preceded by any batched pending texture uploads in one `submit_many`, backlog G-17.1) with the
    /// timers' spans in it.
    fn submit_timed(&mut self, mut list: B::CommandList) -> Result<u64, String> {
        self.timers.resolve(&mut list);
        let fence = match self.textures.take_pending() {
            Some(tex_list) => self.device.submit_many(vec![tex_list, list])?,
            None => self.device.submit(list)?,
        };
        self.timers.submitted(fence);
        Ok(fence)
    }

    /// The UI pass recorded into `list`: `data` alpha-blended over `target` (`format`, `size`); `count_stats`: its
    /// draws count as the frame's.
    fn draw_ui_in(
        &mut self,
        list: &mut B::CommandList,
        data: &UiDrawData,
        target: &B::View,
        format: rhi::Format,
        size: (u32, u32),
        count_stats: bool,
    ) -> Result<(), String> {
        if self.ui.is_none() {
            self.ui = Some(ui_program::<B>(&self.device)?);
        }
        let ui = self.ui.as_ref().expect("UI program");
        let mut failure = None;
        let mut verts = std::mem::take(&mut self.ui_vertices);
        let (device, textures) = (&self.device, &mut self.textures);
        let mut merged = std::mem::take(&mut self.ui_draws);
        merge_ui_batches_into(
            data,
            size,
            format.is_srgb(),
            |b| {
                let view = match (&b.view, &b.texture) {
                    (Some(v), _) => v.downcast_ref::<View>().cloned(),
                    (None, Some(t)) => {
                        upload::<B>(device, textures, t).map(|v| v.map(|(view, _)| view)).unwrap_or_else(|e| {
                            failure = Some(e);
                            None
                        })
                    }
                    _ => None,
                };
                let view = view.filter(|v| v.as_own::<B>().is_some())?;
                let (id, decoded) = (view.id, view.decoded);
                Some((view, id, decoded))
            },
            &mut verts,
            &mut merged,
        );
        if let Some(e) = failure {
            self.failed("texture upload", &e);
        }
        let key = ui_pipeline_key(ui.program.id, format);
        let pipeline = self.pipelines.get(&self.device, &ui.program, &key)?;
        let screen = [data.width.max(1) as f32, data.height.max(1) as f32, 0.0, 0.0];
        list.set_target(target);
        list.set_pipeline(pipeline);
        list.set_constants(3, bytemuck::cast_slice(&screen))?;
        list.set_vertex_data(0, bytemuck::cast_slice(&verts))?;
        let white = ui.white.as_own::<B>().expect("white");
        let mut bound_point: Option<bool> = None;
        for d in &merged {
            if count_stats && !self.capture.record(|| ui_event(data, d.batches.clone(), d.count, size.0, size.1)) {
                continue;
            }
            if bound_point != Some(d.point) {
                let s = if d.point { ui.point_sampler } else { ui.sampler };
                list.set_samplers(&[s; 3])?;
                bound_point = Some(d.point);
            }
            let mut slots: [Option<&B::View>; UI_TEXTURE_SLOTS] = [Some(white.as_ref()); UI_TEXTURE_SLOTS];
            for (slot, dst) in slots.iter_mut().enumerate() {
                if let Some(v) = d.views.get(slot).and_then(View::as_own::<B>) {
                    *dst = Some(v.as_ref());
                }
            }
            list.set_textures(&slots)?;
            list.draw_from(d.count, 1, d.first, 0);
            if count_stats {
                self.stats.draw_calls += 1;
            }
        }
        // Keep the slot arrays, but no resource references from a previous view.
        for draw in &mut merged {
            draw.views.clear();
        }
        self.ui_draws = merged;
        self.ui_vertices = verts;
        Ok(())
    }

    /// Draws UI geometry with gamma-space colours into the back buffer (the editor's interface): blended on its linear
    /// view.
    pub fn draw_ui_gamma(&mut self, data: &UiDrawData) {
        if data.vertices.is_empty() {
            return;
        }
        let _p = zengine_platform::profile!("Render.UI");
        let Some(target) = self.backbuffer.unorm_view.as_own::<B>().cloned() else { return };
        let size = (self.backbuffer.width, self.backbuffer.height);
        let result = self.device.command_list().and_then(|mut list| {
            let span = self.timers.begin(&mut list, "GPU.UI");
            self.draw_ui_in(&mut list, data, &target, COLOR_FORMAT, size, true)?;
            self.timers.end(&mut list, span);
            self.submit_timed(list)
        });
        if let Err(e) = result {
            self.timers.discard();
            self.failed("the editor interface", &e);
        }
    }

    pub fn gpu_memory_mb(&self) -> f64 {
        self.device.memory_used() as f64 / (1024.0 * 1024.0)
    }

    pub fn vram_budget_mb(&self) -> f64 {
        self.device.vram_budget() as f64 / (1024.0 * 1024.0)
    }

    /// Detailed breakdown of live GPU memory owned by the renderer plus driver-reported usage and budget.
    pub fn gpu_memory_breakdown(&self) -> GpuMemoryBreakdown {
        let textures_bytes: u64 =
            self.textures.views.values().filter_map(|c| c.weak.strong_count().gt(&0).then_some(c.bytes)).sum();
        let mut render_targets_bytes: u64 = 0;
        let est_rt = |w: u32, h: u32| -> u64 {
            // Color SRGB (4) + HDR (8) + Depth (4) + optional G-buffer/GI (~16) ~ 24 B/px conservative estimate
            w as u64 * h as u64 * 24
        };
        for (rt, _) in self.viewport_rts.values() {
            render_targets_bytes = render_targets_bytes.saturating_add(est_rt(rt.width, rt.height));
        }
        for (w, rt) in self.textures.targets.values() {
            if w.strong_count() > 0
                && let Some(rt) = rt
            {
                render_targets_bytes = render_targets_bytes.saturating_add(est_rt(rt.width, rt.height));
            }
        }
        render_targets_bytes =
            render_targets_bytes.saturating_add(self.backbuffer.width as u64 * self.backbuffer.height as u64 * 8);
        let mesh_buffers: u64 = self
            .meshes
            .iter_live_assets()
            .map(|m| (m.vertices.len() * std::mem::size_of::<zengine_assets::Vertex>() + m.indices.len() * 4) as u64)
            .sum();
        let shadow_maps: u64 = self.scene.as_ref().map_or(0, |s| s.shadow_map_bytes());
        let total_used = self.device.memory_used();
        let budget = self.device.vram_budget();
        let tracked = textures_bytes
            .saturating_add(render_targets_bytes)
            .saturating_add(mesh_buffers)
            .saturating_add(shadow_maps);
        let other_buffers = total_used.saturating_sub(tracked);
        GpuMemoryBreakdown {
            total_used: if total_used > 0 { total_used } else { tracked },
            budget,
            render_targets: render_targets_bytes,
            shadow_maps,
            textures: textures_bytes,
            mesh_buffers,
            mesh_pools: 0,
            lightmap_pools: 0,
            compute_buffers: 0,
            accel_structs: 0,
            bindless_heaps: 0,
            other_buffers,
        }
    }

    pub fn reload_shaders(&mut self) {
        self.shaders.clear();
        self.compute.clear_kernels();
    }

    pub fn lighting_stats(&self) -> ProbeStats {
        self.scene.as_ref().map(|p| p.probes.stats()).unwrap_or_default()
    }

    pub fn lighting_settled(&self) -> bool {
        self.scene.as_ref().is_none_or(|p| p.probes.settled(self.draws.version()))
    }

    pub fn lighting_refined(&self) -> bool {
        self.scene.as_ref().is_none_or(|p| p.probes.refined(self.draws.version()))
    }

    pub fn probe_rays(
        &mut self,
        objects: Vec<RtObject>,
        rays: &[[f32; 8]],
    ) -> Result<(Vec<[f32; 12]>, Vec<u64>), String> {
        if self.scene.is_none() {
            self.scene = Some(scene::ScenePass::new(&self.device)?);
        }
        self.scene.as_mut().expect("made").probes.trace_rays(&self.device, objects, rays)
    }

    pub fn set_occlusion_min_triangles(&mut self, triangles: u64) {
        self.occlusion.min_triangles = triangles;
    }

    pub fn bindless_supported(&self) -> bool {
        self.device.bindless()
    }

    pub fn set_bindless(&mut self, on: bool) {
        self.bindless_on = on && self.device.bindless();
    }

    pub fn occlusion_counts(&self, rt: &RenderTarget, camera: u64) -> Option<OcclusionCounts> {
        let views = rt.occlusion_own.as_ref()?.downcast_ref::<Vec<occlusion::ViewCulling<B>>>()?;
        let view = views.iter().find(|v| v.camera == camera)?;
        view.counts(&self.device).inspect_err(|e| self.failed("occlusion counts", e)).ok()
    }

    pub fn bake_reflection_probes(&mut self) {
        self.reflection.slots.bake += 1;
    }

    pub fn set_texture_streaming(&mut self, settings: Option<TextureStreaming>) {
        self.textures.streaming.settings = settings;
    }

    pub fn streaming_stats(&self) -> StreamingStats {
        self.textures.streaming.stats
    }

    pub fn loaded_mip_level(&self, tex: &Arc<Texture>) -> Option<u32> {
        self.textures.streaming.loaded_level(tex)
    }

    /// Once per view: forgets the textures whose assets are gone and moves streamed ones to the levels they need.
    fn update_streaming(&mut self) -> Result<(), String> {
        let textures = &mut self.textures;
        let before = textures.views.len();
        textures.views.retain(|_, c| c.weak.strong_count() > 0);
        if textures.views.len() != before {
            textures.views_version += 1;
        }
        let mut streaming = std::mem::take(&mut textures.streaming);
        let mut store = TextureStore::<B> { device: &self.device, textures, failed: None };
        streaming.update(&mut store);
        let failed = store.failed;
        self.textures.streaming = streaming;
        failed.map_or(Ok(()), Err)
    }

    pub fn supports_virtual_textures(&self) -> bool {
        true
    }

    pub fn set_lightmap_stream_distance(&mut self, distance: f32) {
        self.lightmap_stream_distance = distance.max(0.0);
    }

    pub fn lightmap_resident_atlases(&self) -> usize {
        self.scene.as_ref().map_or(0, |s| s.lightmaps.resident_count())
    }

    pub fn virtual_texture_stats(&self) -> VirtualTextureStats {
        self.virtual_textures.policy.stats()
    }

    pub fn virtual_texture_residency(&self, tex: &Arc<Texture>) -> Option<(u32, usize)> {
        self.virtual_textures.policy.residency(tex)
    }

    pub fn last_render_graph(&self) -> Option<&crate::renderer::CompiledGraph> {
        self.last_graph.as_ref()
    }

    pub fn execute_cmd_buffer(
        &mut self,
        db: &mut AssetDatabase,
        cb: &crate::renderer::CommandBuffer,
        active_rt: Option<&RenderTarget>,
    ) -> Result<(), String> {
        self.execute_command_buffer(db, cb, active_rt)
    }
}

/// A target of `width` x `height`: the same formats and views (the colour texture viewed as sRGB to draw
/// into and as UNORM to read; the depth one sampled and drawn into).
/// A `width` x `height` image at render scale `scale` (0.25..1).
fn low_size(width: u32, height: u32, scale: f32) -> (u32, u32) {
    let s = scale.clamp(0.25, 1.0);
    (((width as f32 * s).round() as u32).max(1), ((height as f32 * s).round() as u32).max(1))
}

fn render_target<B: RenderBackend>(device: &B::Device, width: u32, height: u32) -> Result<RenderTarget, String> {
    use crate::resources::BackendTexture;
    use crate::rhi::ViewDimension;
    let (w, h) = (width.max(1), height.max(1));
    let mut desc = TextureDesc::d2(w, h, Format::Rgba8Unorm, Usage::RENDER_TARGET | Usage::SAMPLED);
    desc.other_format = true;
    let color = Arc::new(device.create_texture(&desc)?);
    let view = |format| ViewDesc { dimension: ViewDimension::D2, format: Some(format), mips: 0..1, layers: 0..1 };
    let srgb_view = View::own(Arc::new(device.create_view(&color, &view(Format::Rgba8UnormSrgb))?));
    let unorm_view = View::own(Arc::new(device.create_view(&color, &view(Format::Rgba8Unorm))?));
    let depth = TextureDesc::d2(w, h, DEPTH_FORMAT, Usage::DEPTH | Usage::SAMPLED);
    let depth = Arc::new(device.create_texture(&depth)?);
    let depth_view = View::own(Arc::new(device.create_view(&depth, &view(DEPTH_FORMAT))?));
    let (color, depth) = (BackendTexture::own(color), BackendTexture::own(depth));
    Ok(RenderTarget::from_own((w, h), color, srgb_view, unorm_view, depth, depth_view))
}

/// The occlusion culling of the cameras drawing into `rt`.
fn cullings<B: RenderBackend>(rt: &mut RenderTarget) -> &mut Vec<occlusion::ViewCulling<B>> {
    let made = rt.occlusion_own.as_ref().is_some_and(|o| o.is::<Vec<occlusion::ViewCulling<B>>>());
    if !made {
        rt.occlusion_own = Some(Box::new(Vec::<occlusion::ViewCulling<B>>::new()));
    }
    rt.occlusion_own.as_mut().and_then(|o| o.downcast_mut()).expect("made")
}

/// Entry points `vs` and `ps` of the built-in shaders as the backend's program (through the disk cache), one colour target
/// (none without a fragment stage).
fn builtin_program<B: RenderBackend>(vs: &str, ps: Option<&str>) -> Result<Program, String> {
    builtin_program_defines::<B>(vs, ps, &[])
}

fn builtin_program_defines<B: RenderBackend>(
    vs: &str,
    ps: Option<&str>,
    defines: &[String],
) -> Result<Program, String> {
    #[cfg(target_os = "emscripten")]
    let (vs, listing, ps) = {
        let hash = crate::program::shader_hashes::BUILTIN_HASH;
        let (vs, listing) = B::compile_stage_hashed(hash, vs, Stage::Vertex, defines)?;
        let ps = match ps {
            Some(ps) => Some(B::compile_stage_hashed(hash, ps, Stage::Fragment, defines)?.0),
            None => None,
        };
        (vs, listing, ps)
    };
    #[cfg(not(target_os = "emscripten"))]
    let (vs, listing, ps) = {
        let source = format!("{ZENGINE_LIBRARY}{BUILTIN_SHADERS}");
        let (vs, listing) = B::compile_stage(&source, vs, Stage::Vertex, defines)?;
        let ps = match ps {
            Some(ps) => Some(B::compile_stage(&source, ps, Stage::Fragment, defines)?.0),
            None => None,
        };
        (vs, listing, ps)
    };
    let semantics = crate::dxil_reflect::input_semantics(&listing)?;
    let outputs = ps.is_some() as u32;
    Ok(Program { id: resources::next_id(), vs, ps, semantics, outputs })
}

/// A 1x1 white texture for empty texture registers.
fn white_texture<B: RenderBackend>(device: &B::Device) -> Result<View, String> {
    solid_texture::<B>(device, [255; 4])
}

/// A 1x1 texture of `rgba`.
fn solid_texture<B: RenderBackend>(device: &B::Device, rgba: [u8; 4]) -> Result<View, String> {
    let texture = device.create_texture(&TextureDesc::d2(1, 1, Format::Rgba8Unorm, Usage::SAMPLED))?;
    let mut list = device.command_list()?;
    list.write_texture(&texture, 0, 0, &rgba)?;
    device.submit(list)?;
    Ok(View::own(Arc::new(device.create_view(&texture, &whole(texture.desc()))?)))
}

/// A 1x1x1 3D volume texture of `rgba` (for unbound `Texture3D` shader slots).
fn solid_texture_3d<B: RenderBackend>(device: &B::Device, rgba: [u8; 4]) -> Result<View, String> {
    let desc = TextureDesc::d3(1, 1, 1, Format::Rgba8Unorm, Usage::SAMPLED);
    let texture = device.create_texture(&desc)?;
    let view = Arc::new(device.create_view(&texture, &whole(&desc))?);
    let mut list = device.command_list()?;
    list.write_texture_box(&view, [0, 0, 0], [1, 1, 1], &rgba)?;
    list.use_texture(&view);
    device.submit(list)?;
    Ok(View::own(view))
}

/// VSUI and PSUI, with the UI sampler and a white texture for empty slots.
fn ui_program<B: RenderBackend>(device: &B::Device) -> Result<UiProgram<B>, String> {
    let program = builtin_program::<B>("VSUI", Some("PSUI"))?;
    let mut sampler = SamplerDesc::new(Filter::Linear, Address::Clamp);
    sampler.mip = Filter::Linear;
    let sampler = device.create_sampler(&sampler)?;
    let mut point = SamplerDesc::new(Filter::Nearest, Address::Clamp);
    point.mip = Filter::Nearest;
    let point_sampler = device.create_sampler(&point)?;
    Ok(UiProgram { program, sampler, point_sampler, white: white_texture::<B>(device)? })
}

/// Cached GPU entry for an uploaded texture or render texture (stores `B::Texture` + `loaded_top` so streaming
/// resizes can copy resident lower mips GPU-to-GPU without re-uploading, backlog G-17.1).
struct CachedTexture<B: RenderBackend> {
    weak: Weak<Texture>,
    texture: Option<B::Texture>,
    loaded_top: u32,
    view: View,
    linear: View,
    bytes: u64,
}

/// Self-contained GPU mipmap generator (`VSFull` + `PSMipDown` with bilinear clamp sampler for `Rgba8Unorm` and
/// `Rgba8UnormSrgb`, backlog G-17.1).
struct Mipgen<B: RenderBackend> {
    sampler: B::Sampler,
    /// `[0] = Rgba8Unorm`, `[1] = Rgba8UnormSrgb`.
    pipelines: [B::Pipeline; 2],
}

impl<B: RenderBackend> Mipgen<B> {
    fn new(device: &B::Device) -> Result<Self, String> {
        let program = builtin_program::<B>("VSFull", Some("PSMipDown"))?;
        let sampler = device.create_sampler(&SamplerDesc::new(Filter::Linear, Address::Clamp))?;
        let make = |format: Format| -> Result<B::Pipeline, String> {
            let target = crate::rhi::ColorTarget { format, blend: None, write_mask: 15 };
            device.create_render_pipeline(&crate::rhi::PipelineDesc {
                vs: &program.vs,
                ps: program.ps.as_deref(),
                vertex: &[],
                semantics: &program.semantics,
                targets: &[target],
                depth: None,
                topology: crate::rhi::Topology::TriangleList,
                cull: crate::rhi::Cull::None,
                wireframe: false,
                msaa4: false,
                alpha_to_coverage: false,
            })
        };
        Ok(Self { sampler, pipelines: [make(Format::Rgba8Unorm)?, make(Format::Rgba8UnormSrgb)?] })
    }

    fn generate(
        &self,
        device: &B::Device,
        list: &mut B::CommandList,
        texture: &B::Texture,
        format: Format,
        from_mip: u32,
        to_mip: u32,
    ) -> Result<(), String> {
        if from_mip >= to_mip {
            return Ok(());
        }
        let pipe = &self.pipelines[usize::from(format.is_srgb())];
        let post_cb = crate::cb::PostCb::zeroed();
        for mip in from_mip..to_mip {
            let src_desc = ViewDesc {
                dimension: crate::rhi::ViewDimension::D2,
                format: Some(format),
                mips: (mip - 1)..mip,
                layers: 0..1,
            };
            let dst_desc = ViewDesc {
                dimension: crate::rhi::ViewDimension::D2,
                format: Some(format),
                mips: mip..mip + 1,
                layers: 0..1,
            };
            let src = device.create_view(texture, &src_desc)?;
            let dst = device.create_view(texture, &dst_desc)?;
            list.set_target(&dst);
            list.set_pipeline(pipe);
            list.set_constants(3, bytemuck::bytes_of(&post_cb))?;
            list.set_textures(&[Some(&src)])?;
            list.set_samplers(&[self.sampler; 3])?;
            list.draw(3, 1);
        }
        Ok(())
    }
}

/// Textures on the GPU by the address of their asset (the weak pointers tell when one was dropped).
struct Textures<B: RenderBackend> {
    /// Views in the asset's encoding and linear, backing GPU texture, and bytes (0: a render texture's target).
    views: FastMap<usize, CachedTexture<B>>,
    /// Monotonic revision bumped whenever `views` inserts, replaces, or evicts an entry (for `MaterialCache`, G-12.4).
    views_version: u64,
    /// Batched upload command list submitted together with the next rendering list via `submit_many` (backlog G-17.1).
    pending: Option<B::CommandList>,
    /// Lazy GPU mipmap generator for uncompressed RGBA8 textures (backlog G-17.1).
    mipgen: Option<Mipgen<B>>,
    /// Amortizes dead-weak pruning to O(1) per upload instead of O(N^2) during scene loading (backlog G-17.1).
    uploads_since_prune: u32,
    /// The targets of render textures (out while a camera draws into one).
    targets: FastMap<usize, (Weak<Texture>, Option<RenderTarget>)>,
    /// The render texture a camera is drawing into: it samples black meanwhile.
    drawing_into: usize,
    black: Option<View>,
    streaming: Streaming,
}

impl<B: RenderBackend> Default for Textures<B> {
    fn default() -> Self {
        Self {
            views: FastMap::default(),
            views_version: 0,
            pending: None,
            mipgen: None,
            uploads_since_prune: 0,
            targets: FastMap::default(),
            drawing_into: 0,
            black: None,
            streaming: Streaming::default(),
        }
    }
}

impl<B: RenderBackend> Textures<B> {
    fn take_pending(&mut self) -> Option<B::CommandList> {
        self.pending.take()
    }

    fn flush(&mut self, device: &B::Device) -> Result<(), String> {
        if let Some(list) = self.pending.take() {
            device.submit(list)?;
        }
        Ok(())
    }
}

/// The textures streaming uploads into.
struct TextureStore<'a, B: RenderBackend> {
    device: &'a B::Device,
    textures: &'a mut Textures<B>,
    failed: Option<String>,
}

impl<B: RenderBackend> Store for TextureStore<'_, B> {
    fn holds(&self, key: usize) -> bool {
        self.textures.views.contains_key(&key)
    }

    fn other_bytes(&self, streamed: &dyn Fn(usize) -> bool) -> u64 {
        self.textures.views.iter().filter(|(k, _)| !streamed(**k)).map(|(_, c)| c.bytes).sum()
    }

    fn upload(&mut self, tex: &Arc<Texture>, generated: &[Vec<u8>], top: u32) -> bool {
        match upload_levels::<B>(self.device, self.textures, tex, generated, top) {
            Ok(views) => views.is_some(),
            Err(e) => {
                self.failed = Some(e);
                false
            }
        }
    }

    fn forget(&mut self, key: usize) {
        if self.textures.views.remove(&key).is_some() {
            self.textures.views_version += 1;
        }
    }
}

/// Makes the target of render texture `tex` on first use (at the texture's size), its views those of the texture.
fn render_texture<B: RenderBackend>(
    device: &B::Device,
    textures: &mut Textures<B>,
    tex: &Arc<Texture>,
) -> Result<(View, View), String> {
    let key = Arc::as_ptr(tex) as usize;
    if let Some(c) = textures.views.get(&key)
        && c.weak.strong_count() > 0
        && textures.targets.contains_key(&key)
    {
        return Ok((c.view.clone(), c.linear.clone()));
    }
    textures.targets.retain(|_, (weak, _)| weak.strong_count() > 0);
    let rt = render_target::<B>(device, tex.width.max(1) as u32, tex.height.max(1) as u32)?;
    let views = (rt.srgb_view.clone(), rt.unorm_view.clone());
    textures.views.insert(
        key,
        CachedTexture {
            weak: Arc::downgrade(tex),
            texture: None,
            loaded_top: 0,
            view: views.0.clone(),
            linear: views.1.clone(),
            bytes: 0,
        },
    );
    textures.views_version += 1;
    textures.targets.insert(key, (Arc::downgrade(tex), Some(rt)));
    Ok(views)
}

/// The views of `tex` on the GPU, in its own encoding and linear, uploaded into the batched upload list on first use
/// (GPU mipgen for uncompressed RGBA8, imported mips for BC/ETC/ASTC, GPU-to-GPU copy of resident lower mips when
/// resizing streamed textures, backlog G-17.1). None for a texture without pixels.
fn upload<B: RenderBackend>(
    device: &B::Device,
    textures: &mut Textures<B>,
    tex: &Arc<Texture>,
) -> Result<Option<(View, View)>, String> {
    let key = Arc::as_ptr(tex) as usize;
    if tex.render_target {
        if key == textures.drawing_into {
            if textures.black.is_none() {
                textures.black = Some(solid_texture::<B>(device, [0, 0, 0, 255])?);
            }
            let black = textures.black.clone().expect("made");
            return Ok(Some((black.clone(), black)));
        }
        return render_texture::<B>(device, textures, tex).map(Some);
    }
    // Before the lookup: every use of a streamed texture counts for the level it needs.
    let streamed = if tex.streaming_mipmaps { textures.streaming.request(tex) } else { None };
    if let Some(c) = textures.views.get(&key)
        && c.weak.strong_count() > 0
    {
        return Ok(Some((c.view.clone(), c.linear.clone())));
    }
    // Amortize dead-entry cleanup to every 64 uploads instead of O(N^2) scanning on every texture load.
    textures.uploads_since_prune = textures.uploads_since_prune.wrapping_add(1);
    if textures.uploads_since_prune.is_multiple_of(64) {
        let before_len = textures.views.len();
        textures.views.retain(|_, c| c.weak.strong_count() > 0);
        if textures.views.len() != before_len {
            textures.views_version += 1;
        }
    }
    match streamed {
        Some((top, generated)) => upload_levels::<B>(device, textures, tex, &generated, top),
        None => upload_levels::<B>(device, textures, tex, &[], 0),
    }
}

/// Uploads the levels `top..` of `tex` into `textures.pending` (batched, no immediate `device.submit`), copying any
/// already-resident lower mips GPU-to-GPU and generating RGBA8 mipmaps on the GPU on native/WebGPU (backlog G-17.1).
fn upload_levels<B: RenderBackend>(
    device: &B::Device,
    textures: &mut Textures<B>,
    tex: &Arc<Texture>,
    generated: &[Vec<u8>],
    top: u32,
) -> Result<Option<(View, View)>, String> {
    if tex.width <= 0 || tex.height <= 0 {
        return Ok(None);
    }
    if tex.is_volume() {
        let d = tex.depth.max(1) as u32;
        let (w, h) = (tex.width as u32, tex.height as u32);
        let Some(linear_format) = resources::level_format(tex) else { return Ok(None) };
        let format = if tex.srgb && linear_format == Format::Rgba8Unorm { linear_format.srgb() } else { linear_format };
        let bpp = tex.bytes_per_texel();
        let need = (w as usize).saturating_mul(h as usize).saturating_mul(d as usize).saturating_mul(bpp);
        let data = tex.volume_bytes();
        if data.len() < need || need == 0 {
            return Ok(None);
        }
        let mut desc = TextureDesc::d3(w, h, d, format, Usage::SAMPLED);
        desc.other_format = format != linear_format;
        let texture = device.create_texture(&desc)?;
        let own_view = Arc::new(device.create_view(&texture, &whole(&desc))?);
        if textures.pending.is_none() {
            let mut l = device.command_list()?;
            l.bind_for_draws();
            textures.pending = Some(l);
        }
        let mut list = textures.pending.take().expect("created above");
        if let Err(e) = list.write_texture_box(&own_view, [0, 0, 0], [w, h, d], &data[..need]) {
            textures.pending = Some(list);
            return Err(e);
        }
        list.use_texture(&own_view);
        textures.pending = Some(list);
        let view = View::own(own_view);
        let linear = match (format != linear_format).then_some(linear_format) {
            Some(fmt) => {
                let vdesc = ViewDesc { format: Some(fmt), ..whole(&desc) };
                View::own(Arc::new(device.create_view(&texture, &vdesc)?))
            }
            None => view.clone(),
        };
        let key = Arc::as_ptr(tex) as usize;
        textures.views.insert(
            key,
            CachedTexture {
                weak: Arc::downgrade(tex),
                texture: Some(texture),
                loaded_top: 0,
                view: view.clone(),
                linear: linear.clone(),
                bytes: need as u64,
            },
        );
        textures.views_version += 1;
        return Ok(Some((view, linear)));
    }
    let Some(linear_format) = resources::level_format(tex) else { return Ok(None) };
    let compressed = linear_format != Format::Rgba8Unorm;
    let format = if tex.srgb { linear_format.srgb() } else { linear_format };
    let key = Arc::as_ptr(tex) as usize;
    let (w0, h0) = (tex.width as u32, tex.height as u32);
    let (w, h) = ((w0 >> top).max(1), (h0 >> top).max(1));
    let use_gpu_mipgen = !compressed && B::NAME != "WebGL 2";

    let total_mips: u32 = if compressed {
        tex.mips.len() as u32
    } else if use_gpu_mipgen {
        resources::rgba8_mip_count(tex)
    } else if !generated.is_empty() {
        1 + generated.len() as u32
    } else {
        resources::rgba8_mip_count(tex)
    };
    if top >= total_mips {
        return Ok(None);
    }
    let mip_count = total_mips - top;
    if !compressed && tex.rgba.len() < (w0 * h0 * 4) as usize {
        return Ok(None);
    }

    // Grab any previous GPU texture for this asset so resident lower mips can be copied GPU-to-GPU.
    let prev = textures.views.get(&key).and_then(|c| {
        (c.weak.strong_count() > 0).then_some(())?;
        let prev_tex = c.texture.as_ref()?;
        (prev_tex.desc().format == format).then_some((prev_tex, c.loaded_top))
    });
    let prev_info: Option<(u32, u32)> = prev.map(|(t, old_top)| (old_top, t.desc().mips));

    let gpu_mip_rt = use_gpu_mipgen && mip_count > 1;
    let usage = if gpu_mip_rt { Usage::SAMPLED | Usage::RENDER_TARGET } else { Usage::SAMPLED };
    let mut desc = TextureDesc::d2(w, h, format, usage);
    desc.mips = mip_count;
    desc.other_format = tex.srgb;
    let texture = device.create_texture(&desc)?;

    if gpu_mip_rt && textures.mipgen.is_none() {
        textures.mipgen = Some(Mipgen::<B>::new(device)?);
    }
    if textures.pending.is_none() {
        let mut l = device.command_list()?;
        l.bind_for_draws();
        textures.pending = Some(l);
    }
    let mut list = textures.pending.take().expect("created above");
    let record_result: Result<u64, String> = (|| {
        // Helper to copy a contiguous range of already-resident mips from `old_tex` on the GPU.
        let copy_resident =
            |list: &mut B::CommandList, old_tex: &B::Texture, old_top: u32, start_m: u32| -> Result<(), String> {
                for m in start_m..total_mips {
                    let src_mip = m - old_top;
                    let dst_mip = m - top;
                    let src_desc = ViewDesc {
                        dimension: crate::rhi::ViewDimension::D2,
                        format: Some(format),
                        mips: src_mip..src_mip + 1,
                        layers: 0..1,
                    };
                    let dst_desc = ViewDesc {
                        dimension: crate::rhi::ViewDimension::D2,
                        format: Some(format),
                        mips: dst_mip..dst_mip + 1,
                        layers: 0..1,
                    };
                    let src_v = device.create_view(old_tex, &src_desc)?;
                    let dst_v = device.create_view(&texture, &dst_desc)?;
                    list.copy_texture(&src_v, &dst_v);
                }
                Ok(())
            };

        let bytes: u64 = if compressed {
            let levels = resources::texture_levels(tex, generated);
            let Some(slice) = levels.get(top as usize..) else { return Ok(0) };
            let resident_start = prev_info
                .filter(|&(old_top, old_mips)| old_top + old_mips == total_mips)
                .map(|(old_top, _)| old_top.max(top));
            if let Some(res_start) = resident_start {
                for m in top..res_start {
                    list.write_texture(&texture, m - top, 0, levels[m as usize])?;
                }
                let old_tex = textures.views.get(&key).and_then(|c| c.texture.as_ref()).expect("checked");
                let old_top = prev_info.expect("checked").0;
                copy_resident(&mut list, old_tex, old_top, res_start)?;
            } else {
                for (dst_mip, data) in slice.iter().enumerate() {
                    list.write_texture(&texture, dst_mip as u32, 0, data)?;
                }
            }
            slice.iter().map(|l| l.len() as u64).sum()
        } else if use_gpu_mipgen {
            let resident_start = prev_info
                .filter(|&(old_top, old_mips)| old_top + old_mips == total_mips)
                .map(|(old_top, _)| old_top.max(top));
            if let Some(res_start) = resident_start
                && res_start == top
            {
                // Coarsening a streamed RGBA8 texture: 100% GPU-to-GPU copy of resident mips (0 bytes uploaded!).
                let old_tex = textures.views.get(&key).and_then(|c| c.texture.as_ref()).expect("checked");
                let old_top = prev_info.expect("checked").0;
                copy_resident(&mut list, old_tex, old_top, top)?;
            } else {
                // Upload only the single finest requested mip (`top`), generate intermediate mips on the GPU, and copy
                // any resident coarser mips from `old_tex`.
                if top == 0 {
                    list.write_texture(&texture, 0, 0, &tex.rgba[..(w * h * 4) as usize])?;
                } else if let Some(lvl_data) = generated.get(top as usize - 1) {
                    list.write_texture(&texture, 0, 0, lvl_data)?;
                } else if let Some(lvl_data) = resources::generate_mip_level(tex, top) {
                    list.write_texture(&texture, 0, 0, &lvl_data)?;
                } else {
                    return Ok(0);
                }
                let gen_end = resident_start.map_or(mip_count, |rs| rs - top);
                if gen_end > 1
                    && let Some(mipgen) = &textures.mipgen
                {
                    mipgen.generate(device, &mut list, &texture, format, 1, gen_end)?;
                }
                if let Some(res_start) = resident_start {
                    let old_tex = textures.views.get(&key).and_then(|c| c.texture.as_ref()).expect("checked");
                    let old_top = prev_info.expect("checked").0;
                    copy_resident(&mut list, old_tex, old_top, res_start)?;
                }
            }
            resources::rgba8_level_bytes(w, h, mip_count).into_iter().sum()
        } else {
            // WebGL 2 fallback: CPU-generated mip chain.
            let owned_mips;
            let gen_slice = if generated.is_empty() && tex.mipmaps && (w0 > 1 || h0 > 1) {
                owned_mips = resources::generate_mips(tex);
                owned_mips.as_slice()
            } else {
                generated
            };
            let levels = resources::texture_levels(tex, gen_slice);
            let Some(slice) = levels.get(top as usize..) else { return Ok(0) };
            for (dst_mip, data) in slice.iter().enumerate() {
                list.write_texture(&texture, dst_mip as u32, 0, data)?;
            }
            slice.iter().map(|l| l.len() as u64).sum()
        };
        Ok(bytes)
    })();
    let bytes = match record_result {
        Ok(0) => {
            textures.pending = Some(list);
            return Ok(None);
        }
        Ok(b) => b,
        Err(e) => {
            textures.pending = Some(list);
            return Err(e);
        }
    };

    let own_view = Arc::new(device.create_view(&texture, &whole(&desc))?);
    // Transition all mips of the new texture cleanly to SHADER_READ inside the batched upload list so subsequent
    // draw command lists see `all_shader_read == true` with zero cross-list barrier races (backlog G-17.1).
    list.use_texture(&own_view);
    textures.pending = Some(list);

    let view = View::own(own_view);
    let linear = match (format != linear_format).then_some(linear_format) {
        Some(format) => {
            let desc = ViewDesc { format: Some(format), ..whole(&desc) };
            View::own(Arc::new(device.create_view(&texture, &desc)?))
        }
        None => view.clone(),
    };
    textures.views.insert(
        key,
        CachedTexture {
            weak: Arc::downgrade(tex),
            texture: Some(texture),
            loaded_top: top,
            view: view.clone(),
            linear: linear.clone(),
            bytes,
        },
    );
    textures.views_version += 1;
    Ok(Some((view, linear)))
}

/// The whole of a texture: every mip and layer, in its own format.
fn whole(desc: &TextureDesc) -> ViewDesc {
    ViewDesc { dimension: desc.view_dimension(), format: None, mips: 0..desc.mips, layers: 0..desc.layers }
}
