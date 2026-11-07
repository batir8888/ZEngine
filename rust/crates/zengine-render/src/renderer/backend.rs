//! The renderer behind one face for every graphics backend (backlog G-1). Each method picks the backend's state;
//! the methods themselves are documented on the backends (wgpu: [`WgpuState`]).
//!
//! Only wgpu exists so far. Parts the backends share move up here as plain data when a second backend needs them,
//! as the UI pass shares [`super::merge_ui_batches`] and the pipeline cache [`crate::program::RenderStates`].

use super::occlusion::OcclusionCounts;
use super::*;
use zengine_gi::realtime::ProbeStats;

pub struct Renderer {
    backend: Backend,
}

enum Backend {
    Wgpu(WgpuState),
}

impl Renderer {
    pub fn new(gpu: Arc<Gpu>) -> Result<Renderer, String> {
        Ok(Renderer { backend: Backend::Wgpu(WgpuState::new(gpu)?) })
    }

    pub fn headless() -> Result<Renderer, String> {
        Ok(Renderer { backend: Backend::Wgpu(WgpuState::headless()?) })
    }

    pub fn gpu(&self) -> &Arc<Gpu> {
        match &self.backend {
            Backend::Wgpu(w) => w.gpu(),
        }
    }

    pub fn has_gpu_mesh(&self, mesh: &Arc<Mesh>) -> bool {
        match &self.backend {
            Backend::Wgpu(w) => w.has_gpu_mesh(mesh),
        }
    }

    pub fn has_gpu_texture(&self, texture: &Arc<Texture>) -> bool {
        match &self.backend {
            Backend::Wgpu(w) => w.has_gpu_texture(texture),
        }
    }

    pub fn stats(&self) -> &RendererStats {
        match &self.backend {
            Backend::Wgpu(w) => w.stats(),
        }
    }

    pub fn restore_stats(&mut self, s: RendererStats) {
        match &mut self.backend {
            Backend::Wgpu(w) => w.restore_stats(s),
        }
    }

    pub fn create_render_target(&self, width: u32, height: u32) -> RenderTarget {
        match &self.backend {
            Backend::Wgpu(w) => w.create_render_target(width, height),
        }
    }

    pub fn readback_rgba(&self, rt: &RenderTarget) -> Option<Vec<u8>> {
        match &self.backend {
            Backend::Wgpu(w) => w.readback_rgba(rt),
        }
    }

    pub fn resize_render_target(&self, rt: &mut RenderTarget, width: u32, height: u32) {
        match &self.backend {
            Backend::Wgpu(w) => w.resize_render_target(rt, width, height),
        }
    }

    pub fn for_window(order: &[GraphicsApi], window: &zengine_platform::Window) -> Result<Renderer, String> {
        Ok(Renderer { backend: Backend::Wgpu(WgpuState::for_window(order, window)?) })
    }

    pub fn set_surface(&mut self, surface: Option<wgpu::Surface<'static>>, width: u32, height: u32) {
        match &mut self.backend {
            Backend::Wgpu(w) => w.set_surface(surface, width, height),
        }
    }

    pub fn backbuffer(&mut self) -> &mut RenderTarget {
        match &mut self.backend {
            Backend::Wgpu(w) => w.backbuffer(),
        }
    }

    pub fn resize_backbuffer(&mut self, width: u32, height: u32) {
        match &mut self.backend {
            Backend::Wgpu(w) => w.resize_backbuffer(width, height),
        }
    }

    pub fn begin_backbuffer(&mut self, rgba: [f32; 4]) {
        match &mut self.backend {
            Backend::Wgpu(w) => w.begin_backbuffer(rgba),
        }
    }

    pub fn present(&mut self, vsync: bool) {
        match &mut self.backend {
            Backend::Wgpu(w) => w.present(vsync),
        }
    }

    pub fn show_backbuffer(&mut self, target: &View, format: wgpu::TextureFormat, cw: u32, ch: u32) {
        match &mut self.backend {
            Backend::Wgpu(w) => w.show_backbuffer(target, format, cw, ch),
        }
    }

    pub fn render_to_texture(
        &mut self,
        db: &mut AssetDatabase,
        scene: &mut Scene,
        vp: &ViewParams<'_>,
        tex: &Arc<Texture>,
    ) {
        match &mut self.backend {
            Backend::Wgpu(w) => w.render_to_texture(db, scene, vp, tex),
        }
    }

    pub fn render_texture_target(&mut self, tex: &Arc<Texture>) -> Option<&mut RenderTarget> {
        match &mut self.backend {
            Backend::Wgpu(w) => w.render_texture_target(tex),
        }
    }

    pub fn texture_view(&mut self, tex: &Arc<Texture>) -> Option<View> {
        match &mut self.backend {
            Backend::Wgpu(w) => w.texture_view(tex),
        }
    }

    pub fn set_frame_capture(&mut self, on: bool, limit: i32) {
        match &mut self.backend {
            Backend::Wgpu(w) => w.set_frame_capture(on, limit),
        }
    }

    pub fn frame_events(&self) -> &[FrameEvent] {
        match &self.backend {
            Backend::Wgpu(w) => w.frame_events(),
        }
    }

    pub fn gpu_timing_available(&self) -> bool {
        match &self.backend {
            Backend::Wgpu(w) => w.gpu_timing_available(),
        }
    }

    pub fn gpu_pass_parts_timed(&self) -> bool {
        match &self.backend {
            Backend::Wgpu(w) => w.gpu_pass_parts_timed(),
        }
    }

    pub fn collect_gpu_timings(&mut self, wait: bool) -> Vec<(&'static str, f64)> {
        match &mut self.backend {
            Backend::Wgpu(w) => w.collect_gpu_timings(wait),
        }
    }

    pub fn draw_line(&mut self, a: Vec3, b: Vec3, c: Color, depth_test: bool) {
        match &mut self.backend {
            Backend::Wgpu(w) => w.draw_line(a, b, c, depth_test),
        }
    }

    pub fn draw_box(&mut self, b: &Aabb, c: Color, depth_test: bool) {
        match &mut self.backend {
            Backend::Wgpu(w) => w.draw_box(b, c, depth_test),
        }
    }

    pub fn draw_oriented_box(&mut self, world: &Mat4, center: Vec3, ext: Vec3, c: Color, depth_test: bool) {
        match &mut self.backend {
            Backend::Wgpu(w) => w.draw_oriented_box(world, center, ext, c, depth_test),
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn draw_circle(&mut self, center: Vec3, u: Vec3, v: Vec3, r: f32, c: Color, depth_test: bool, segments: u32) {
        match &mut self.backend {
            Backend::Wgpu(w) => w.draw_circle(center, u, v, r, c, depth_test, segments),
        }
    }

    pub fn draw_arrow_head(&mut self, tip: Vec3, dir: Vec3, length: f32, radius: f32, c: Color, depth_test: bool) {
        match &mut self.backend {
            Backend::Wgpu(w) => w.draw_arrow_head(tip, dir, length, radius, c, depth_test),
        }
    }

    pub fn stash_lines(&mut self) {
        match &mut self.backend {
            Backend::Wgpu(w) => w.stash_lines(),
        }
    }

    pub fn restore_lines(&mut self) {
        match &mut self.backend {
            Backend::Wgpu(w) => w.restore_lines(),
        }
    }

    pub fn render_scene(
        &mut self,
        db: &mut AssetDatabase,
        scene: &mut Scene,
        vp: &ViewParams<'_>,
        rt: &mut RenderTarget,
    ) {
        match &mut self.backend {
            Backend::Wgpu(w) => w.render_scene(db, scene, vp, rt),
        }
    }

    pub fn shaders(&mut self) -> &mut ShaderLibrary {
        match &mut self.backend {
            Backend::Wgpu(w) => w.shaders(),
        }
    }

    pub fn shader_error(&self, project_path: &str) -> &str {
        match &self.backend {
            Backend::Wgpu(w) => w.shader_error(project_path),
        }
    }

    pub fn take_low_res(&mut self, width: u32, height: u32, scale: f32) -> RenderTarget {
        match &mut self.backend {
            Backend::Wgpu(w) => w.take_low_res(width, height, scale),
        }
    }

    pub fn put_low_res(&mut self, rt: RenderTarget) {
        match &mut self.backend {
            Backend::Wgpu(w) => w.put_low_res(rt),
        }
    }

    pub fn upscale(&mut self, src: &RenderTarget, dst: &RenderTarget, fsr: bool, sharpness: f32) {
        match &mut self.backend {
            Backend::Wgpu(w) => w.upscale(src, dst, fsr, sharpness),
        }
    }

    pub fn draw_ui(&mut self, data: &UiDrawData, rt: &RenderTarget) {
        match &mut self.backend {
            Backend::Wgpu(w) => w.draw_ui(data, rt),
        }
    }

    pub fn draw_ui_gamma(&mut self, data: &UiDrawData) {
        match &mut self.backend {
            Backend::Wgpu(w) => w.draw_ui_gamma(data),
        }
    }

    pub fn gpu_memory_mb(&self) -> f64 {
        match &self.backend {
            Backend::Wgpu(w) => w.gpu_memory_mb(),
        }
    }

    pub fn reload_shaders(&mut self) {
        match &mut self.backend {
            Backend::Wgpu(w) => w.reload_shaders(),
        }
    }

    pub fn report(e: &str) {
        WgpuState::report(e)
    }

    pub fn compute_find_kernel(&mut self, db: &mut AssetDatabase, shader_ref: &str, name: &str) -> i32 {
        match &mut self.backend {
            Backend::Wgpu(w) => w.compute_find_kernel(db, shader_ref, name),
        }
    }

    pub fn compute_thread_group_size(
        &mut self,
        db: &mut AssetDatabase,
        shader_ref: &str,
        kernel: i32,
    ) -> Option<[u32; 3]> {
        match &mut self.backend {
            Backend::Wgpu(w) => w.compute_thread_group_size(db, shader_ref, kernel),
        }
    }

    pub fn compute_set_value(&mut self, db: &mut AssetDatabase, shader_ref: &str, name: &str, data: &[u8]) {
        match &mut self.backend {
            Backend::Wgpu(w) => w.compute_set_value(db, shader_ref, name, data),
        }
    }

    pub fn compute_set_buffer(
        &mut self,
        db: &mut AssetDatabase,
        shader_ref: &str,
        kernel: i32,
        name: &str,
        buffer: i32,
    ) {
        match &mut self.backend {
            Backend::Wgpu(w) => w.compute_set_buffer(db, shader_ref, kernel, name, buffer),
        }
    }

    pub fn compute_dispatch(
        &mut self,
        db: &mut AssetDatabase,
        shader_ref: &str,
        kernel: i32,
        x: u32,
        y: u32,
        z: u32,
    ) -> bool {
        match &mut self.backend {
            Backend::Wgpu(w) => w.compute_dispatch(db, shader_ref, kernel, x, y, z),
        }
    }

    pub fn compute_create_buffer(&mut self, count: i32, stride: i32) -> i32 {
        match &mut self.backend {
            Backend::Wgpu(w) => w.compute_create_buffer(count, stride),
        }
    }

    pub fn compute_set_data(&mut self, buffer: i32, data: &[u8], offset: usize) -> bool {
        match &mut self.backend {
            Backend::Wgpu(w) => w.compute_set_data(buffer, data, offset),
        }
    }

    pub fn compute_get_data(&mut self, buffer: i32, out: &mut [u8], offset: usize) -> bool {
        match &mut self.backend {
            Backend::Wgpu(w) => w.compute_get_data(buffer, out, offset),
        }
    }

    pub fn compute_release_buffer(&mut self, buffer: i32) {
        match &mut self.backend {
            Backend::Wgpu(w) => w.compute_release_buffer(buffer),
        }
    }

    pub fn rtas_create(&mut self, automatic: bool, layer_mask: u32) -> i32 {
        match &mut self.backend {
            Backend::Wgpu(w) => w.rtas_create(automatic, layer_mask),
        }
    }

    pub fn rtas_release(&mut self, rtas: i32) {
        match &mut self.backend {
            Backend::Wgpu(w) => w.rtas_release(rtas),
        }
    }

    pub fn rtas_add_renderer(
        &mut self,
        db: &mut AssetDatabase,
        scene: &mut Scene,
        rtas: i32,
        go: ObjectId,
        mask: u8,
        id: u32,
    ) -> i32 {
        match &mut self.backend {
            Backend::Wgpu(w) => w.rtas_add_renderer(db, scene, rtas, go, mask, id),
        }
    }

    pub fn rtas_remove(&mut self, rtas: i32, handle: i32, go: ObjectId) {
        match &mut self.backend {
            Backend::Wgpu(w) => w.rtas_remove(rtas, handle, go),
        }
    }

    pub fn rtas_update(
        &mut self,
        db: &mut AssetDatabase,
        scene: &mut Scene,
        rtas: i32,
        go: ObjectId,
        mask: Option<u8>,
        id: Option<u32>,
    ) {
        match &mut self.backend {
            Backend::Wgpu(w) => w.rtas_update(db, scene, rtas, go, mask, id),
        }
    }

    pub fn rtas_clear(&mut self, rtas: i32) {
        match &mut self.backend {
            Backend::Wgpu(w) => w.rtas_clear(rtas),
        }
    }

    pub fn rtas_instance_count(&self, rtas: i32) -> usize {
        match &self.backend {
            Backend::Wgpu(w) => w.rtas_instance_count(rtas),
        }
    }

    pub fn rtas_build(&mut self, db: &mut AssetDatabase, scene: &mut Scene, rtas: i32) -> bool {
        match &mut self.backend {
            Backend::Wgpu(w) => w.rtas_build(db, scene, rtas),
        }
    }

    pub fn lighting_stats(&self) -> ProbeStats {
        match &self.backend {
            Backend::Wgpu(w) => w.lighting_stats(),
        }
    }

    pub fn lighting_settled(&self) -> bool {
        match &self.backend {
            Backend::Wgpu(w) => w.lighting_settled(),
        }
    }

    pub fn lighting_refined(&self) -> bool {
        match &self.backend {
            Backend::Wgpu(w) => w.lighting_refined(),
        }
    }

    pub fn update_effects(&mut self, db: &mut AssetDatabase, scene: &Scene, time: f32) {
        match &mut self.backend {
            Backend::Wgpu(w) => w.update_effects(db, scene, time),
        }
    }

    pub fn effect_particles(&mut self, component: ObjectId) -> Option<Vec<[f32; 16]>> {
        match &mut self.backend {
            Backend::Wgpu(w) => w.effect_particles(component),
        }
    }

    pub fn effect_alive_count(&mut self, component: ObjectId) -> Option<u32> {
        match &mut self.backend {
            Backend::Wgpu(w) => w.effect_alive_count(component),
        }
    }

    pub fn set_occlusion_min_triangles(&mut self, triangles: u64) {
        match &mut self.backend {
            Backend::Wgpu(w) => w.set_occlusion_min_triangles(triangles),
        }
    }

    pub fn occlusion_counts(&self, rt: &RenderTarget, camera: u64) -> Option<OcclusionCounts> {
        match &self.backend {
            Backend::Wgpu(w) => w.occlusion_counts(rt, camera),
        }
    }

    pub fn bake_reflection_probes(&mut self) {
        match &mut self.backend {
            Backend::Wgpu(w) => w.bake_reflection_probes(),
        }
    }

    pub fn set_texture_streaming(&mut self, settings: Option<TextureStreaming>) {
        match &mut self.backend {
            Backend::Wgpu(w) => w.set_texture_streaming(settings),
        }
    }

    pub fn streaming_stats(&self) -> StreamingStats {
        match &self.backend {
            Backend::Wgpu(w) => w.streaming_stats(),
        }
    }

    pub fn loaded_mip_level(&self, tex: &Arc<Texture>) -> Option<u32> {
        match &self.backend {
            Backend::Wgpu(w) => w.loaded_mip_level(tex),
        }
    }

    pub fn supports_virtual_textures(&self) -> bool {
        match &self.backend {
            Backend::Wgpu(w) => w.supports_virtual_textures(),
        }
    }

    pub fn virtual_texture_stats(&self) -> VirtualTextureStats {
        match &self.backend {
            Backend::Wgpu(w) => w.virtual_texture_stats(),
        }
    }

    pub fn virtual_texture_residency(&self, tex: &Arc<Texture>) -> Option<(u32, usize)> {
        match &self.backend {
            Backend::Wgpu(w) => w.virtual_texture_residency(tex),
        }
    }
}
