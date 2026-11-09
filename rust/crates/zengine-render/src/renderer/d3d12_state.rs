//! The renderer on the engine's own D3D12 backend (backlog G-1): windows (a swap chain the back buffer is copied to),
//! render targets, the UI pass, read-back and the scene pass of meshes, shadows and the sky ([`scene`]) with
//! post-processing ([`post`]), compute shaders of scripts ([`compute`]) and their ray tracing structures
//! ([`raytracing`]), and visual effects ([`effects`]). It makes no wgpu object.

use std::sync::{Mutex, Weak};

use super::occlusion::OcclusionCounts;
use super::streaming::Store;
use super::*;
use crate::d3d12::{self, DxilProgram};
use crate::rhi::{Address, Filter, Format, SamplerDesc, TextureDesc, Usage, ViewDesc};
use zengine_gi::realtime::ProbeStats;

mod compute;
mod custom;
mod effects;
mod instance_cull;
mod light_probes;
pub(super) mod occlusion;
mod post;
mod raytracing;
mod reflection_probes;
mod scene;
mod timers;
mod virtual_textures;

/// The UI program, built on first use.
struct UiProgram {
    program: DxilProgram,
    sampler: d3d12::Sampler,
    white: View,
}

pub(crate) struct D3d12State {
    device: d3d12::Device,
    pipelines: d3d12::PipelineCache,
    ui: Option<UiProgram>,
    virtual_textures: virtual_textures::VirtualTextures,
    textures: Textures,
    meshes: Cache<Mesh, scene::D3d12Mesh>,
    /// The mesh renderers of the scene drawn last and of a few others, kept across frames as on wgpu; scratch: what
    /// a view's frustum keeps of them, by slot.
    draws: scene::DrawList,
    other_draws: Vec<scene::DrawList>,
    gathers: u64,
    visible: Vec<bool>,
    scene: Option<scene::ScenePass>,
    /// Post-processing and FXAA.
    post: Option<post::PostPass>,
    timers: timers::Timers,
    capture: Capture,
    stats: RendererStats,
    shaders: ShaderLibrary,
    /// Errors of shader files by path, for the editor.
    shader_errors: HashMap<String, String>,
    /// Materials with their own shaders.
    custom: custom::Customs,
    compute: compute::D3d12Compute,
    /// Ray tracing acceleration structures of scripts, bottom level structures by mesh.
    rtas: raytracing::D3d12Rtas,
    occlusion: occlusion::Occlusion,
    /// Scratch: the batched UI vertex stream.
    ui_vertices: Vec<UiGpuVertex>,
    /// The target a frame is drawn into, copied to the window by [`D3d12State::present`].
    backbuffer: RenderTarget,
    /// The window's swap chain (none without a window).
    swapchain: Option<d3d12::Swapchain>,
    /// The target of the view drawn into part of another (see [`D3d12State::render_viewport`]).
    viewport_rt: Option<RenderTarget>,
    /// The target of the frame drawn at a lower resolution, kept for the next frame.
    low_res: Option<RenderTarget>,
    /// Reflection probes: their cubemaps and slots.
    reflection: reflection_probes::Probes,
    /// Gizmos and debug lines for the next view that draws them.
    lines: super::debug_lines::DebugLines,
    /// The quads of the sprite pass, with its caches.
    sprites: super::sprite_quads::SpriteQuads,
    /// Visual effects: their programs by asset version and particle buffers by component.
    effects: effects::Effects,
    /// What was reported as not ported, once each.
    warned: Mutex<FastSet<&'static str>>,
}

impl D3d12State {
    /// A renderer without a window; `debug`: with the D3D12 debug layer.
    pub fn headless(debug: bool) -> Result<D3d12State, String> {
        let device = d3d12::Device::new(debug)?;
        let backbuffer = RenderTarget::new_d3d12(&device, 1, 1)?;
        let timers = timers::Timers::new(&device);
        Ok(D3d12State {
            timers,
            capture: Capture::default(),
            device,
            pipelines: d3d12::PipelineCache::default(),
            ui: None,
            virtual_textures: Default::default(),
            textures: Textures::default(),
            meshes: Cache::default(),
            draws: Default::default(),
            other_draws: Vec::new(),
            gathers: 0,
            visible: Vec::new(),
            scene: None,
            post: None,
            stats: RendererStats::default(),
            shaders: ShaderLibrary::default(),
            shader_errors: HashMap::new(),
            custom: Default::default(),
            compute: Default::default(),
            rtas: Default::default(),
            occlusion: Default::default(),
            ui_vertices: Vec::new(),
            backbuffer,
            swapchain: None,
            viewport_rt: None,
            low_res: None,
            reflection: Default::default(),
            lines: Default::default(),
            sprites: Default::default(),
            effects: Default::default(),
            warned: Mutex::new(FastSet::default()),
        })
    }

    /// A renderer presenting to `window`; `debug`: with the D3D12 debug layer.
    pub fn for_window(window: &zengine_platform::Window, debug: bool) -> Result<D3d12State, String> {
        let mut s = D3d12State::headless(debug)?;
        s.swapchain = Some(s.device.create_swapchain(window)?);
        s.resize_backbuffer(window.width(), window.height());
        Ok(s)
    }

    /// The D3D12 debug layer's messages so far (empty without it).
    pub fn debug_messages(&self) -> Vec<String> {
        self.device.debug_messages()
    }

    /// Logs once that `what` is not on this backend yet.
    fn unported(&self, what: &'static str) {
        let mut warned = self.warned.lock().unwrap_or_else(|e| e.into_inner());
        if warned.insert(what) {
            log_warn!("Renderer: not on the engine's own D3D12 backend yet (backlog G-1): {what}");
        }
    }

    /// Logs a failure once per kind.
    fn failed(&self, what: &'static str, e: &str) {
        let mut warned = self.warned.lock().unwrap_or_else(|e| e.into_inner());
        if warned.insert(what) {
            log_error!("Renderer (D3D12): {what}: {e}");
        }
    }

    pub fn description(&self) -> String {
        format!("Direct3D 12 (ZEngine) on {}", self.device.name)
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
        // Like wgpu, which panics on a texture it cannot make: there is nothing to return.
        RenderTarget::new_d3d12(&self.device, width, height).unwrap_or_else(|e| panic!("D3D12 render target: {e}"))
    }

    pub fn readback_rgba(&self, rt: &RenderTarget) -> Option<Vec<u8>> {
        let view = rt.unorm_view.as_d3d12()?;
        self.device.read_back(view).map_err(|e| self.failed("read-back", &e)).ok()
    }

    pub fn resize_render_target(&self, rt: &mut RenderTarget, width: u32, height: u32) {
        if (width.max(1), height.max(1)) != (rt.width, rt.height) {
            *rt = self.create_render_target(width, height);
        }
    }

    /// Without a surface the back buffer stays an offscreen target; a wgpu surface cannot be shown here.
    pub fn set_surface(&mut self, surface: Option<wgpu::Surface<'static>>, width: u32, height: u32) {
        if surface.is_some() {
            self.unported("wgpu surfaces (a window takes `Renderer::for_window`)");
            return;
        }
        self.swapchain = None;
        self.resize_backbuffer(width, height);
    }

    pub fn backbuffer(&mut self) -> &mut RenderTarget {
        &mut self.backbuffer
    }

    pub fn resize_backbuffer(&mut self, width: u32, height: u32) {
        let (w, h) = (width.max(1), height.max(1));
        if (w, h) != (self.backbuffer.width, self.backbuffer.height) {
            match RenderTarget::new_d3d12(&self.device, w, h) {
                Ok(rt) => self.backbuffer = rt,
                Err(e) => self.failed("back buffer", &e),
            }
        }
        if let Some(chain) = &mut self.swapchain {
            let back = chain.back_buffer();
            if (back.width, back.height) != (w, h)
                && let Err(e) = self.device.resize_swapchain(chain, w, h)
            {
                self.failed("resizing the window's buffers", &e);
                self.swapchain = None;
            }
        }
    }

    /// Clears the back buffer (`rgba` in gamma space, as authored).
    pub fn begin_backbuffer(&mut self, rgba: [f32; 4]) {
        let lin = |c: f32| c.max(0.0).powf(2.2);
        let Some(target) = self.backbuffer.srgb_view.as_d3d12() else { return };
        let result = self.device.command_list().and_then(|mut list| {
            list.clear(target, [lin(rgba[0]), lin(rgba[1]), lin(rgba[2]), rgba[3]]);
            self.device.submit(list)
        });
        if let Err(e) = result {
            self.failed("clearing the back buffer", &e);
        }
    }

    /// Shows the back buffer in the window (a no-op without one). `vsync`: at the next vertical blank.
    pub fn present(&mut self, vsync: bool) {
        let Some(chain) = self.swapchain.take() else { return };
        let back = chain.back_buffer();
        let (w, h) = (back.width, back.height);
        let result = self.device.command_list().and_then(|mut list| {
            self.show_backbuffer_in(&mut list, back, wgpu::TextureFormat::Rgba8Unorm, w, h)?;
            self.device.present(&chain, list, vsync)
        });
        self.swapchain = Some(chain);
        if let Err(e) = result {
            self.failed("presenting", &e);
        }
    }

    /// Copies the encoded image of the back buffer to `target` (`format`, `cw` x `ch`), as [`D3d12State::present`]
    /// does to the window.
    pub fn show_backbuffer(&mut self, target: &View, format: wgpu::TextureFormat, cw: u32, ch: u32) {
        let Some(target) = target.as_d3d12() else { return };
        let result = self.device.command_list().and_then(|mut list| {
            self.show_backbuffer_in(&mut list, target, format, cw, ch)?;
            self.device.submit(list)
        });
        if let Err(e) = result {
            self.failed("showing the back buffer", &e);
        }
    }

    /// [`D3d12State::show_backbuffer`] recorded into `list`: a full-screen UI quad of the back buffer's linear view.
    fn show_backbuffer_in(
        &mut self,
        list: &mut d3d12::CommandList,
        target: &d3d12::View,
        format: wgpu::TextureFormat,
        cw: u32,
        ch: u32,
    ) -> Result<(), String> {
        let (w, h) = (cw as f32, ch as f32);
        let quad = UiDrawData {
            width: cw,
            height: ch,
            vertices: [[0.0, 0.0], [w, 0.0], [w, h], [0.0, 0.0], [w, h], [0.0, h]]
                .iter()
                .map(|p| UiVertex { pos: *p, uv: [p[0] / w, p[1] / h], color: [1.0; 4] })
                .collect(),
            batches: vec![UiBatch {
                first: 0,
                count: 6,
                texture: None,
                view: Some(self.backbuffer.unorm_view.clone()),
                clip: None,
            }],
        };
        self.draw_ui_in(list, &quad, target, format, (cw, ch), false)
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
        if !tex.render_target || self.render_texture_target(tex).is_none() {
            return;
        }
        let key = Arc::as_ptr(tex) as usize;
        let Some(mut rt) = self.textures.targets.get_mut(&key).and_then(|t| t.1.take()) else { return };
        self.textures.drawing_into = key;
        self.render_scene(db, scene, vp, &mut rt);
        self.textures.drawing_into = 0;
        if let Some(t) = self.textures.targets.get_mut(&key) {
            t.1 = Some(rt);
        }
    }

    /// The target of render texture `tex` (created on first use), e.g. to draw UI into it or read it back.
    pub fn render_texture_target(&mut self, tex: &Arc<Texture>) -> Option<&mut RenderTarget> {
        if let Err(e) = render_texture(&self.device, &mut self.textures, tex) {
            self.failed("render texture", &e);
            return None;
        }
        self.textures.targets.get_mut(&(Arc::as_ptr(tex) as usize)).and_then(|t| t.1.as_mut())
    }

    pub fn texture_view(&mut self, tex: &Arc<Texture>) -> Option<View> {
        let result = upload(&self.device, &mut self.textures, tex);
        result.map_err(|e| self.failed("texture upload", &e)).ok().flatten().map(|(view, _)| view)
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

    pub fn render_scene(
        &mut self,
        db: &mut AssetDatabase,
        scene: &mut Scene,
        vp: &ViewParams<'_>,
        rt: &mut RenderTarget,
    ) {
        if let Some([x, y, w, h]) = vp.viewport {
            let (x, y) = (x.min(rt.width), y.min(rt.height));
            let rect = [x, y, w.min(rt.width - x), h.min(rt.height - y)];
            if rect != [0, 0, rt.width, rt.height] {
                if let Err(e) = self.render_viewport(db, scene, vp, rt, rect) {
                    self.failed("a viewport", &e);
                }
                return;
            }
        }
        let _p = zengine_platform::profile!("Render.Scene");
        db.new_stamp_epoch(); // shader files are checked for changes once per rendered view
        if let Err(e) = self.try_render_scene(db, scene, vp, rt) {
            self.timers.discard();
            self.failed("the scene pass", &e);
        }
        self.capture.publish();
    }

    /// The view `vp` into the `rect` (x, y, width, height) of `rt` only, as on wgpu: drawn into a target of the
    /// rectangle's size (with `keep_color`, what `rt` holds there copied in first) and copied into place.
    fn render_viewport(
        &mut self,
        db: &mut AssetDatabase,
        scene: &mut Scene,
        vp: &ViewParams<'_>,
        rt: &mut RenderTarget,
        rect: [u32; 4],
    ) -> Result<(), String> {
        let [x, y, w, h] = rect;
        if w == 0 || h == 0 {
            return Ok(());
        }
        let mut sub = match self.viewport_rt.take() {
            Some(t) if (t.width, t.height) == (w, h) => t,
            _ => RenderTarget::new_d3d12(&self.device, w, h)?,
        };
        let view = |rt: &RenderTarget| rt.unorm_view.as_d3d12().cloned().ok_or("a target of another renderer");
        let (whole, part) = (view(rt)?, view(&sub)?);
        if vp.keep_color {
            let mut list = self.device.command_list()?;
            list.copy_texture_rect(&whole, [x, y], &part, [0, 0], [w, h]);
            self.device.submit(list)?;
        }
        let inner = ViewParams { viewport: None, keep_depth: false, ..vp.clone() };
        sub.has_prev = false; // the scratch target is shared: history only through `vp.history`
        self.render_scene(db, scene, &inner, &mut sub);
        let mut list = self.device.command_list()?;
        list.copy_texture_rect(&part, [0, 0], &whole, [x, y], [w, h]);
        self.device.submit(list)?;
        self.viewport_rt = Some(sub);
        Ok(())
    }

    pub fn shaders(&mut self) -> &mut ShaderLibrary {
        &mut self.shaders
    }

    pub fn shader_error(&self, project_path: &str) -> &str {
        self.shader_errors.get(project_path).map_or("", String::as_str)
    }

    pub fn take_low_res(&mut self, width: u32, height: u32, scale: f32) -> RenderTarget {
        let s = scale.clamp(0.25, 1.0);
        let (w, h) = (((width as f32 * s).round() as u32).max(1), ((height as f32 * s).round() as u32).max(1));
        match self.low_res.take() {
            Some(rt) if (rt.width, rt.height) == (w, h) => rt,
            _ => self.create_render_target(w, h),
        }
    }

    pub fn put_low_res(&mut self, rt: RenderTarget) {
        self.low_res = Some(rt);
    }

    /// Upscales `src` into `dst`: FidelityFX Super Resolution 1 when `fsr` (sharpened by `sharpness` stops), else
    /// bilinear, as on wgpu.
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
        self.device.submit(list).map(drop)
    }

    /// The UI pass: the batches merged as on wgpu ([`merge_ui_batches`]), alpha-blended over `rt`.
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
        let Some(target) = rt.srgb_view.as_d3d12() else { return Err("a target of another renderer".into()) };
        let mut list = self.device.command_list()?;
        let span = self.timers.begin(&mut list, "GPU.UI");
        self.draw_ui_in(&mut list, data, target, COLOR_SRGB, (rt.width, rt.height), true)?;
        self.timers.end(&mut list, span);
        self.submit_timed(list).map(drop)
    }

    /// Submits `list` with the timers' spans in it.
    fn submit_timed(&mut self, mut list: d3d12::CommandList) -> Result<u64, String> {
        self.timers.resolve(&mut list);
        let fence = self.device.submit(list)?;
        self.timers.submitted(fence);
        Ok(fence)
    }

    /// The UI pass recorded into `list`: `data` alpha-blended over `target` (`format`, `size`); `count_stats`: its
    /// draws count as the frame's.
    fn draw_ui_in(
        &mut self,
        list: &mut d3d12::CommandList,
        data: &UiDrawData,
        target: &d3d12::View,
        format: wgpu::TextureFormat,
        size: (u32, u32),
        count_stats: bool,
    ) -> Result<(), String> {
        if self.ui.is_none() {
            self.ui = Some(ui_program(&self.device)?);
        }
        let ui = self.ui.as_ref().expect("UI program");
        let mut failure = None;
        let mut verts = std::mem::take(&mut self.ui_vertices);
        let (device, textures) = (&self.device, &mut self.textures);
        let merged = merge_ui_batches(
            data,
            size.0,
            size.1,
            format.is_srgb(),
            |b| {
                let view = match (&b.view, &b.texture) {
                    (Some(v), _) => Some(v.clone()),
                    (None, Some(t)) => {
                        upload(device, textures, t).map(|v| v.map(|(view, _)| view)).unwrap_or_else(|e| {
                            failure = Some(e);
                            None
                        })
                    }
                    _ => None,
                };
                let view = view.filter(|v| v.as_d3d12().is_some())?;
                let (id, decoded) = (view.id, view.decoded);
                Some((view, id, decoded))
            },
            &mut verts,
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
        list.set_samplers(&[ui.sampler; 3])?;
        list.set_vertex_data(0, bytemuck::cast_slice(&verts))?;
        let white = ui.white.as_d3d12().expect("white");
        for d in &merged {
            if count_stats && !self.capture.record(|| ui_event(data, d.batches.clone(), d.count, size.0, size.1)) {
                continue;
            }
            let slots: Vec<Option<&d3d12::View>> = (0..UI_TEXTURE_SLOTS)
                .map(|slot| Some(d.views.get(slot).and_then(View::as_d3d12).unwrap_or(white).as_ref()))
                .collect();
            list.set_textures(&slots)?;
            list.draw_from(d.count, 1, d.first, 0);
            if count_stats {
                self.stats.draw_calls += 1;
            }
        }
        self.ui_vertices = verts;
        Ok(())
    }

    /// Draws UI geometry with gamma-space colours into the back buffer (the editor's interface): blended on its linear
    /// view, as on wgpu outside OpenGL.
    pub fn draw_ui_gamma(&mut self, data: &UiDrawData) {
        if data.vertices.is_empty() {
            return;
        }
        let _p = zengine_platform::profile!("Render.UI");
        let Some(target) = self.backbuffer.unorm_view.as_d3d12().cloned() else { return };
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

    pub fn set_occlusion_min_triangles(&mut self, triangles: u64) {
        self.occlusion.min_triangles = triangles;
    }

    pub fn occlusion_counts(&self, rt: &RenderTarget, camera: u64) -> Option<OcclusionCounts> {
        let view = rt.occlusion_d3d12.iter().find(|v| v.camera == camera)?;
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
        textures.views.retain(|_, (weak, ..)| weak.strong_count() > 0);
        let mut streaming = std::mem::take(&mut textures.streaming);
        let mut store = TextureStore { device: &self.device, textures, failed: None };
        streaming.update(&mut store);
        let failed = store.failed;
        self.textures.streaming = streaming;
        failed.map_or(Ok(()), Err)
    }

    pub fn supports_virtual_textures(&self) -> bool {
        true
    }

    pub fn virtual_texture_stats(&self) -> VirtualTextureStats {
        self.virtual_textures.policy.stats()
    }

    pub fn virtual_texture_residency(&self, tex: &Arc<Texture>) -> Option<(u32, usize)> {
        self.virtual_textures.policy.residency(tex)
    }
}

/// Entry points `vs` and `ps` of the built-in shaders as a DXIL program (through the disk cache), one colour target
/// (none without a fragment stage).
fn builtin_program(vs: &str, ps: Option<&str>) -> Result<DxilProgram, String> {
    let source = format!("{ZENGINE_LIBRARY}{BUILTIN_SHADERS}");
    let (vs, listing) = crate::program::compile_dxil_cached(&source, vs, Stage::Vertex, &[])?;
    let ps = match ps {
        Some(ps) => Some(crate::program::compile_dxil_cached(&source, ps, Stage::Fragment, &[])?.0),
        None => None,
    };
    let semantics = crate::dxil_reflect::input_semantics(&listing)?;
    let outputs = ps.is_some() as u32;
    Ok(DxilProgram { id: resources::next_id(), vs, ps, semantics, outputs })
}

/// A 1x1 white texture for empty texture registers.
fn white_texture(device: &d3d12::Device) -> Result<View, String> {
    solid_texture(device, [255; 4])
}

/// A 1x1 texture of `rgba`.
fn solid_texture(device: &d3d12::Device, rgba: [u8; 4]) -> Result<View, String> {
    let texture = device.create_texture(&TextureDesc::d2(1, 1, Format::Rgba8Unorm, Usage::SAMPLED))?;
    let mut list = device.command_list()?;
    list.write_texture(&texture, 0, 0, &rgba)?;
    device.submit(list)?;
    Ok(View::d3d12(Arc::new(device.create_view(&texture, &whole(texture.desc()))?)))
}

/// VSUI and PSUI, with the UI sampler and a white texture for empty slots.
fn ui_program(device: &d3d12::Device) -> Result<UiProgram, String> {
    let program = builtin_program("VSUI", Some("PSUI"))?;
    let mut sampler = SamplerDesc::new(Filter::Linear, Address::Clamp);
    sampler.mip = Filter::Linear;
    let sampler = device.create_sampler(&sampler)?;
    Ok(UiProgram { program, sampler, white: white_texture(device)? })
}

/// Textures on the GPU by the address of their asset (the weak pointers tell when one was dropped).
#[derive(Default)]
struct Textures {
    /// Views in the asset's encoding and linear, and the bytes of an uploaded texture (0: a render texture's target).
    views: FastMap<usize, (Weak<Texture>, View, View, u64)>,
    /// The targets of render textures (out while a camera draws into one).
    targets: FastMap<usize, (Weak<Texture>, Option<RenderTarget>)>,
    /// The render texture a camera is drawing into: it samples black meanwhile.
    drawing_into: usize,
    black: Option<View>,
    streaming: Streaming,
}

/// The textures streaming uploads into.
struct TextureStore<'a> {
    device: &'a d3d12::Device,
    textures: &'a mut Textures,
    failed: Option<String>,
}

impl Store for TextureStore<'_> {
    fn holds(&self, key: usize) -> bool {
        self.textures.views.contains_key(&key)
    }

    fn other_bytes(&self, streamed: &dyn Fn(usize) -> bool) -> u64 {
        self.textures.views.iter().filter(|(k, _)| !streamed(**k)).map(|(_, v)| v.3).sum()
    }

    fn upload(&mut self, tex: &Arc<Texture>, generated: &[Vec<u8>], top: u32) -> bool {
        match upload_levels(self.device, self.textures, tex, generated, top) {
            Ok(views) => views.is_some(),
            Err(e) => {
                self.failed = Some(e);
                false
            }
        }
    }

    fn forget(&mut self, key: usize) {
        self.textures.views.remove(&key);
    }
}

/// Makes the target of render texture `tex` on first use (at the texture's size), its views those of the texture.
fn render_texture(device: &d3d12::Device, textures: &mut Textures, tex: &Arc<Texture>) -> Result<(View, View), String> {
    let key = Arc::as_ptr(tex) as usize;
    if let Some((weak, view, linear, _)) = textures.views.get(&key)
        && weak.strong_count() > 0
        && textures.targets.contains_key(&key)
    {
        return Ok((view.clone(), linear.clone()));
    }
    textures.targets.retain(|_, (weak, _)| weak.strong_count() > 0);
    let rt = RenderTarget::new_d3d12(device, tex.width.max(1) as u32, tex.height.max(1) as u32)?;
    let views = (rt.srgb_view.clone(), rt.unorm_view.clone());
    textures.views.insert(key, (Arc::downgrade(tex), views.0.clone(), views.1.clone(), 0));
    textures.targets.insert(key, (Arc::downgrade(tex), Some(rt)));
    Ok(views)
}

/// The views of `tex` on the GPU, in its own encoding and linear (as on wgpu), uploaded on first use with its mip chain
/// (generated for RGBA8, imported for BC1/BC3; of a streamed texture, the levels its objects need); a render texture's
/// target (black while a camera draws into it). None for a texture without pixels.
fn upload(device: &d3d12::Device, textures: &mut Textures, tex: &Arc<Texture>) -> Result<Option<(View, View)>, String> {
    let key = Arc::as_ptr(tex) as usize;
    if tex.render_target {
        if key == textures.drawing_into {
            if textures.black.is_none() {
                textures.black = Some(solid_texture(device, [0, 0, 0, 255])?);
            }
            let black = textures.black.clone().expect("made");
            return Ok(Some((black.clone(), black)));
        }
        return render_texture(device, textures, tex).map(Some);
    }
    // Before the lookup: every use of a streamed texture counts for the level it needs.
    let streamed = if tex.streaming_mipmaps { textures.streaming.request(tex) } else { None };
    if let Some((weak, view, linear, _)) = textures.views.get(&key)
        && weak.strong_count() > 0
    {
        return Ok(Some((view.clone(), linear.clone())));
    }
    textures.views.retain(|_, (weak, ..)| weak.strong_count() > 0);
    match streamed {
        Some((top, generated)) => upload_levels(device, textures, tex, &generated, top),
        None => upload_levels(device, textures, tex, &resources::generate_mips(tex), 0),
    }
}

/// Uploads the levels `top..` of `tex` (`generated`: its generated mipmaps), a texture the size of level `top`, in place
/// of the copy on the GPU; None for a texture without pixels.
fn upload_levels(
    device: &d3d12::Device,
    textures: &mut Textures,
    tex: &Arc<Texture>,
    generated: &[Vec<u8>],
    top: u32,
) -> Result<Option<(View, View)>, String> {
    if tex.width <= 0 || tex.height <= 0 {
        return Ok(None);
    }
    let levels = resources::texture_levels(tex, generated);
    let Some(levels) = levels.get(top as usize..).filter(|l| !l.is_empty()) else { return Ok(None) };
    let (w, h) = (((tex.width as u32) >> top).max(1), ((tex.height as u32) >> top).max(1));
    let compressed = tex.format != zengine_assets::TextureFormat::Rgba8 && !tex.mips.is_empty();
    let format = match (compressed, tex.format == zengine_assets::TextureFormat::Bc3, tex.srgb) {
        (true, false, false) => Format::Bc1,
        (true, false, true) => Format::Bc1Srgb,
        (true, true, false) => Format::Bc3,
        (true, true, true) => Format::Bc3Srgb,
        (false, _, false) => Format::Rgba8Unorm,
        (false, _, true) => Format::Rgba8UnormSrgb,
    };
    if !compressed && levels.first().is_none_or(|l| l.len() < (w * h * 4) as usize) {
        return Ok(None);
    }
    let mut desc = TextureDesc::d2(w, h, format, Usage::SAMPLED);
    desc.mips = levels.len() as u32;
    desc.other_format = tex.srgb;
    let texture = device.create_texture(&desc)?;
    let mut list = device.command_list()?;
    for (level, data) in levels.iter().enumerate() {
        list.write_texture(&texture, level as u32, 0, data)?;
    }
    device.submit(list)?;
    let view = View::d3d12(Arc::new(device.create_view(&texture, &whole(&desc))?));
    let linear = match format {
        Format::Rgba8UnormSrgb => Some(Format::Rgba8Unorm),
        Format::Bc1Srgb => Some(Format::Bc1),
        Format::Bc3Srgb => Some(Format::Bc3),
        _ => None,
    };
    let linear = match linear {
        Some(format) => {
            let desc = ViewDesc { format: Some(format), ..whole(&desc) };
            View::d3d12(Arc::new(device.create_view(&texture, &desc)?))
        }
        None => view.clone(),
    };
    let bytes = levels.iter().map(|l| l.len() as u64).sum();
    textures.views.insert(Arc::as_ptr(tex) as usize, (Arc::downgrade(tex), view.clone(), linear.clone(), bytes));
    Ok(Some((view, linear)))
}

/// The whole of a texture: every mip and layer, in its own format.
fn whole(desc: &TextureDesc) -> ViewDesc {
    ViewDesc { dimension: desc.view_dimension(), format: None, mips: 0..desc.mips, layers: 0..desc.layers }
}
