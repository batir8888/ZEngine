//! The renderer on the engine's own D3D12 backend (backlog G-1): render targets, the UI pass, read-back and the scene
//! pass of meshes, shadows and the sky ([`scene`]) with post-processing ([`post`]). It makes no wgpu object. What is
//! not ported yet (compute, ray tracing, effects, lighting, capture) logs a warning once and does nothing: the queries
//! answer as for an empty renderer.

use std::sync::{Mutex, Weak};

use super::occlusion::OcclusionCounts;
use super::*;
use crate::d3d12::{self, DxilProgram};
use crate::rhi::{Address, Filter, Format, SamplerDesc, TextureDesc, Usage, ViewDesc};
use zengine_gi::realtime::ProbeStats;

mod post;
mod scene;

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
    /// Textures by the address of their asset (the weak pointer tells when it was dropped): views in the asset's
    /// encoding and linear.
    textures: FastMap<usize, (Weak<Texture>, View, View)>,
    meshes: Cache<Mesh, scene::D3d12Mesh>,
    scene: Option<scene::ScenePass>,
    /// Post-processing and FXAA.
    post: Option<post::PostPass>,
    stats: RendererStats,
    shaders: ShaderLibrary,
    /// Scratch: the batched UI vertex stream.
    ui_vertices: Vec<UiGpuVertex>,
    /// A target for the calls that take the back buffer (no window yet).
    backbuffer: RenderTarget,
    /// What was reported as not ported, once each.
    warned: Mutex<FastSet<&'static str>>,
}

impl D3d12State {
    /// A renderer without a window; `debug`: with the D3D12 debug layer.
    pub fn headless(debug: bool) -> Result<D3d12State, String> {
        let device = d3d12::Device::new(debug)?;
        let backbuffer = RenderTarget::new_d3d12(&device, 1, 1)?;
        Ok(D3d12State {
            device,
            pipelines: d3d12::PipelineCache::default(),
            ui: None,
            textures: FastMap::default(),
            meshes: Cache::default(),
            scene: None,
            post: None,
            stats: RendererStats::default(),
            shaders: ShaderLibrary::default(),
            ui_vertices: Vec::new(),
            backbuffer,
            warned: Mutex::new(FastSet::default()),
        })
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
        "Direct3D 12 (ZEngine)".to_owned()
    }

    pub fn has_gpu_mesh(&self, mesh: &Arc<Mesh>) -> bool {
        self.meshes.contains(mesh)
    }

    pub fn has_gpu_texture(&self, texture: &Arc<Texture>) -> bool {
        self.textures.contains_key(&(Arc::as_ptr(texture) as usize))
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

    pub fn set_surface(&mut self, _surface: Option<wgpu::Surface<'static>>, _width: u32, _height: u32) {
        self.unported("windows (surfaces)");
    }

    pub fn backbuffer(&mut self) -> &mut RenderTarget {
        &mut self.backbuffer
    }

    pub fn resize_backbuffer(&mut self, width: u32, height: u32) {
        if (width.max(1), height.max(1)) != (self.backbuffer.width, self.backbuffer.height) {
            match RenderTarget::new_d3d12(&self.device, width, height) {
                Ok(rt) => self.backbuffer = rt,
                Err(e) => self.failed("back buffer", &e),
            }
        }
    }

    pub fn begin_backbuffer(&mut self, _rgba: [f32; 4]) {
        self.unported("the back buffer");
    }

    pub fn present(&mut self, _vsync: bool) {
        self.unported("presenting");
    }

    pub fn show_backbuffer(&mut self, _target: &View, _format: wgpu::TextureFormat, _cw: u32, _ch: u32) {
        self.unported("the back buffer");
    }

    pub fn render_to_texture(
        &mut self,
        _db: &mut AssetDatabase,
        _scene: &mut Scene,
        _vp: &ViewParams<'_>,
        _tex: &Arc<Texture>,
    ) {
        self.unported("render textures");
    }

    pub fn render_texture_target(&mut self, _tex: &Arc<Texture>) -> Option<&mut RenderTarget> {
        self.unported("render textures");
        None
    }

    pub fn texture_view(&mut self, tex: &Arc<Texture>) -> Option<View> {
        let result = upload(&self.device, &mut self.textures, tex);
        result.map_err(|e| self.failed("texture upload", &e)).ok().flatten().map(|(view, _)| view)
    }

    pub fn set_frame_capture(&mut self, on: bool, _limit: i32) {
        if on {
            self.unported("frame capture");
        }
    }

    pub fn frame_events(&self) -> &[FrameEvent] {
        &[]
    }

    pub fn gpu_timing_available(&self) -> bool {
        false
    }

    pub fn gpu_pass_parts_timed(&self) -> bool {
        false
    }

    pub fn collect_gpu_timings(&mut self, _wait: bool) -> Vec<(&'static str, f64)> {
        Vec::new()
    }

    // Lines are drawn by the scene pass, which is not here yet: they are dropped.
    pub fn draw_line(&mut self, _a: Vec3, _b: Vec3, _c: Color, _depth_test: bool) {}

    pub fn draw_box(&mut self, _b: &Aabb, _c: Color, _depth_test: bool) {}

    pub fn draw_oriented_box(&mut self, _world: &Mat4, _center: Vec3, _ext: Vec3, _c: Color, _depth_test: bool) {}

    #[allow(clippy::too_many_arguments)]
    pub fn draw_circle(
        &mut self,
        _center: Vec3,
        _u: Vec3,
        _v: Vec3,
        _r: f32,
        _c: Color,
        _depth_test: bool,
        _segments: u32,
    ) {
    }

    pub fn draw_arrow_head(
        &mut self,
        _tip: Vec3,
        _dir: Vec3,
        _length: f32,
        _radius: f32,
        _c: Color,
        _depth_test: bool,
    ) {
    }

    pub fn stash_lines(&mut self) {}

    pub fn restore_lines(&mut self) {}

    pub fn render_scene(
        &mut self,
        db: &mut AssetDatabase,
        scene: &mut Scene,
        vp: &ViewParams<'_>,
        rt: &mut RenderTarget,
    ) {
        let _p = zengine_platform::profile!("Render.Scene");
        if let Err(e) = self.try_render_scene(db, scene, vp, rt) {
            self.failed("the scene pass", &e);
        }
    }

    pub fn shaders(&mut self) -> &mut ShaderLibrary {
        &mut self.shaders
    }

    pub fn shader_error(&self, _project_path: &str) -> &str {
        ""
    }

    pub fn take_low_res(&mut self, width: u32, height: u32, scale: f32) -> RenderTarget {
        let (w, h) = (((width as f32 * scale) as u32).max(1), ((height as f32 * scale) as u32).max(1));
        self.create_render_target(w, h)
    }

    pub fn put_low_res(&mut self, _rt: RenderTarget) {}

    pub fn upscale(&mut self, _src: &RenderTarget, _dst: &RenderTarget, _fsr: bool, _sharpness: f32) {
        self.unported("upscaling");
    }

    /// The UI pass: the batches merged as on wgpu ([`merge_ui_batches`]), alpha-blended over `rt`.
    pub fn draw_ui(&mut self, data: &UiDrawData, rt: &RenderTarget) {
        if data.vertices.is_empty() {
            return;
        }
        let _p = zengine_platform::profile!("Render.UI");
        let cpu_start = std::time::Instant::now();
        if let Err(e) = self.try_draw_ui(data, rt) {
            self.failed("the UI pass", &e);
        }
        cpu_track("CPU.UI", cpu_start);
    }

    fn try_draw_ui(&mut self, data: &UiDrawData, rt: &RenderTarget) -> Result<(), String> {
        let Some(target) = rt.srgb_view.as_d3d12() else { return Err("a target of another renderer".into()) };
        if self.ui.is_none() {
            self.ui = Some(ui_program(&self.device)?);
        }
        let ui = self.ui.as_ref().expect("UI program");
        let mut list = self.device.command_list()?;
        let mut failure = None;
        let mut verts = std::mem::take(&mut self.ui_vertices);
        let (device, textures) = (&self.device, &mut self.textures);
        let merged = merge_ui_batches(
            data,
            rt.width,
            rt.height,
            true,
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
        let key = ui_pipeline_key(ui.program.id, COLOR_SRGB);
        let pipeline = self.pipelines.get(&self.device, &ui.program, &key)?;
        let screen = [data.width.max(1) as f32, data.height.max(1) as f32, 0.0, 0.0];
        list.set_target(target);
        list.set_pipeline(pipeline);
        list.set_constants(3, bytemuck::cast_slice(&screen))?;
        list.set_samplers(&[ui.sampler; 3])?;
        list.set_vertex_data(0, bytemuck::cast_slice(&verts))?;
        let white = ui.white.as_d3d12().expect("white");
        for d in &merged {
            let slots: Vec<Option<&d3d12::View>> = (0..UI_TEXTURE_SLOTS)
                .map(|slot| Some(d.views.get(slot).and_then(View::as_d3d12).unwrap_or(white).as_ref()))
                .collect();
            list.set_textures(&slots)?;
            list.draw_from(d.count, 1, d.first, 0);
            self.stats.draw_calls += 1;
        }
        self.ui_vertices = verts;
        self.device.submit(list)?;
        Ok(())
    }

    pub fn draw_ui_gamma(&mut self, _data: &UiDrawData) {
        self.unported("the editor interface (back buffer)");
    }

    pub fn gpu_memory_mb(&self) -> f64 {
        0.0
    }

    pub fn reload_shaders(&mut self) {
        self.shaders.clear();
    }

    pub fn compute_find_kernel(&mut self, _db: &mut AssetDatabase, _shader_ref: &str, _name: &str) -> i32 {
        self.unported("compute shaders");
        -1
    }

    pub fn compute_thread_group_size(
        &mut self,
        _db: &mut AssetDatabase,
        _shader_ref: &str,
        _kernel: i32,
    ) -> Option<[u32; 3]> {
        self.unported("compute shaders");
        None
    }

    pub fn compute_set_value(&mut self, _db: &mut AssetDatabase, _shader_ref: &str, _name: &str, _data: &[u8]) {
        self.unported("compute shaders");
    }

    pub fn compute_set_buffer(
        &mut self,
        _db: &mut AssetDatabase,
        _shader_ref: &str,
        _kernel: i32,
        _name: &str,
        _buffer: i32,
    ) {
        self.unported("compute shaders");
    }

    pub fn compute_dispatch(
        &mut self,
        _db: &mut AssetDatabase,
        _shader_ref: &str,
        _kernel: i32,
        _x: u32,
        _y: u32,
        _z: u32,
    ) -> bool {
        self.unported("compute shaders");
        false
    }

    pub fn compute_create_buffer(&mut self, _count: i32, _stride: i32) -> i32 {
        self.unported("compute buffers");
        0
    }

    pub fn compute_set_data(&mut self, _buffer: i32, _data: &[u8], _offset: usize) -> bool {
        false
    }

    pub fn compute_get_data(&mut self, _buffer: i32, _out: &mut [u8], _offset: usize) -> bool {
        false
    }

    pub fn compute_release_buffer(&mut self, _buffer: i32) {}

    pub fn rtas_create(&mut self, _automatic: bool, _layer_mask: u32) -> i32 {
        self.unported("ray tracing");
        0
    }

    pub fn rtas_release(&mut self, _rtas: i32) {}

    #[allow(clippy::too_many_arguments)]
    pub fn rtas_add_renderer(
        &mut self,
        _db: &mut AssetDatabase,
        _scene: &mut Scene,
        _rtas: i32,
        _go: ObjectId,
        _mask: u8,
        _id: u32,
    ) -> i32 {
        -1
    }

    pub fn rtas_remove(&mut self, _rtas: i32, _handle: i32, _go: ObjectId) {}

    #[allow(clippy::too_many_arguments)]
    pub fn rtas_update(
        &mut self,
        _db: &mut AssetDatabase,
        _scene: &mut Scene,
        _rtas: i32,
        _go: ObjectId,
        _mask: Option<u8>,
        _id: Option<u32>,
    ) {
    }

    pub fn rtas_clear(&mut self, _rtas: i32) {}

    pub fn rtas_instance_count(&self, _rtas: i32) -> usize {
        0
    }

    pub fn rtas_build(&mut self, _db: &mut AssetDatabase, _scene: &mut Scene, _rtas: i32) -> bool {
        false
    }

    pub fn lighting_stats(&self) -> ProbeStats {
        ProbeStats::default()
    }

    pub fn lighting_settled(&self) -> bool {
        false
    }

    pub fn lighting_refined(&self) -> bool {
        false
    }

    pub fn update_effects(&mut self, _db: &mut AssetDatabase, _scene: &Scene, _time: f32) {}

    pub fn effect_particles(&mut self, _component: ObjectId) -> Option<Vec<[f32; 16]>> {
        None
    }

    pub fn effect_alive_count(&mut self, _component: ObjectId) -> Option<u32> {
        None
    }

    pub fn set_occlusion_min_triangles(&mut self, _triangles: u64) {}

    pub fn occlusion_counts(&self, _rt: &RenderTarget, _camera: u64) -> Option<OcclusionCounts> {
        None
    }

    pub fn bake_reflection_probes(&mut self) {
        self.unported("reflection probes");
    }

    pub fn set_texture_streaming(&mut self, _settings: Option<TextureStreaming>) {}

    pub fn streaming_stats(&self) -> StreamingStats {
        StreamingStats::default()
    }

    pub fn loaded_mip_level(&self, _tex: &Arc<Texture>) -> Option<u32> {
        None
    }

    pub fn supports_virtual_textures(&self) -> bool {
        false
    }

    pub fn virtual_texture_stats(&self) -> VirtualTextureStats {
        VirtualTextureStats::default()
    }

    pub fn virtual_texture_residency(&self, _tex: &Arc<Texture>) -> Option<(u32, usize)> {
        None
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
    let white = device.create_texture(&TextureDesc::d2(1, 1, Format::Rgba8Unorm, Usage::SAMPLED))?;
    let mut list = device.command_list()?;
    list.write_texture(&white, 0, 0, &[255; 4])?;
    device.submit(list)?;
    Ok(View::d3d12(Arc::new(device.create_view(&white, &whole(white.desc()))?)))
}

/// VSUI and PSUI, with the UI sampler and a white texture for empty slots.
fn ui_program(device: &d3d12::Device) -> Result<UiProgram, String> {
    let program = builtin_program("VSUI", Some("PSUI"))?;
    let mut sampler = SamplerDesc::new(Filter::Linear, Address::Clamp);
    sampler.mip = Filter::Linear;
    let sampler = device.create_sampler(&sampler)?;
    Ok(UiProgram { program, sampler, white: white_texture(device)? })
}

/// The views of `tex` on the GPU, in its own encoding and linear (as on wgpu), uploaded on first use with its mip chain
/// (generated for RGBA8, imported for BC1/BC3). None for a texture without pixels (render textures, empty images).
fn upload(
    device: &d3d12::Device,
    textures: &mut FastMap<usize, (Weak<Texture>, View, View)>,
    tex: &Arc<Texture>,
) -> Result<Option<(View, View)>, String> {
    let key = Arc::as_ptr(tex) as usize;
    if let Some((weak, view, linear)) = textures.get(&key)
        && weak.strong_count() > 0
    {
        return Ok(Some((view.clone(), linear.clone())));
    }
    textures.retain(|_, (weak, _, _)| weak.strong_count() > 0);
    if tex.width <= 0 || tex.height <= 0 || tex.render_target {
        return Ok(None);
    }
    let generated = resources::generate_mips(tex);
    let levels = resources::texture_levels(tex, &generated);
    let (w, h) = (tex.width as u32, tex.height as u32);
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
    textures.insert(key, (Arc::downgrade(tex), view.clone(), linear.clone()));
    Ok(Some((view, linear)))
}

/// The whole of a texture: every mip and layer, in its own format.
fn whole(desc: &TextureDesc) -> ViewDesc {
    ViewDesc { dimension: desc.view_dimension(), format: None, mips: 0..desc.mips, layers: 0..desc.layers }
}
