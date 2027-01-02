//! Macro stamping a concrete non-generic backend wrapper struct around `State<B>` in each parallel backend crate.

/// Re-exports needed by [`define_backend_renderer!`] so thin backend crates only depend on `zengine-render-core`.
#[doc(hidden)]
pub mod reexports {
    pub use std::sync::Arc;
    pub use zengine_assets::{AssetDatabase, Mesh, Texture};
    pub use zengine_core::ObjectId;
    pub use zengine_gi_data::rt::{ProbeStats, RtObject};
    pub use zengine_math::{Aabb, Color, Mat4, Vec3};
    pub use zengine_platform::Window;
    pub use zengine_scene::Scene;

    pub use crate::capture::FrameEvent;
    pub use crate::renderer::backend::RenderBackend;
    pub use crate::renderer::core::State;
    pub use crate::renderer::occlusion::OcclusionCounts;
    pub use crate::renderer::world::RenderWorld;
    pub use crate::renderer::{
        CommandBuffer, CompiledGraph, GpuMemoryBreakdown, RendererStats, StreamingStats, TextureStreaming, UiDrawData,
        ViewParams, VirtualTextureStats,
    };
    pub use crate::resources::View;
    pub use crate::rhi;
    pub use crate::shaders::ShaderLibrary;
    pub use crate::target::RenderTarget;
}

/// Defines a concrete non-generic renderer wrapper `$name(Box<State<$backend>>)` so LLVM monomorphizes
/// `State<$backend>` inside its own parallel crate.
#[macro_export]
macro_rules! define_backend_renderer {
    ($name:ident, $backend:ty) => {
        use $crate::backend_macro::reexports::{
            Aabb, Arc, AssetDatabase, Color, CommandBuffer, CompiledGraph, FrameEvent, GpuMemoryBreakdown, Mat4, Mesh,
            ObjectId, OcclusionCounts, ProbeStats, RenderBackend, RenderTarget, RenderWorld, RendererStats, RtObject,
            Scene, ShaderLibrary, State, StreamingStats, Texture, TextureStreaming, UiDrawData, Vec3, View, ViewParams,
            VirtualTextureStats, Window, rhi,
        };

        pub struct $name {
            inner: Box<State<$backend>>,
        }

        impl $name {
            pub fn headless(debug: bool) -> Result<Self, String> {
                Ok(Self { inner: Box::new(State::<$backend>::headless(debug)?) })
            }

            pub fn for_window(window: &Window, debug: bool) -> Result<Self, String> {
                Ok(Self { inner: Box::new(State::<$backend>::for_window(window, debug)?) })
            }

            pub fn description(&self) -> String {
                self.inner.description()
            }

            pub fn take_gpu_time(&self) -> Option<(f32, u32)> {
                self.inner.take_gpu_time()
            }

            pub fn ray_tracing(&self) -> bool {
                self.inner.ray_tracing()
            }

            pub fn debug_messages(&self) -> Vec<String> {
                self.inner.debug_messages()
            }

            pub fn has_gpu_mesh(&self, mesh: &Arc<Mesh>) -> bool {
                self.inner.has_gpu_mesh(mesh)
            }

            pub fn has_gpu_texture(&self, texture: &Arc<Texture>) -> bool {
                self.inner.has_gpu_texture(texture)
            }

            pub fn stats(&self) -> &RendererStats {
                self.inner.stats()
            }

            pub fn restore_stats(&mut self, s: RendererStats) {
                self.inner.restore_stats(s)
            }

            pub fn create_render_target(&self, width: u32, height: u32) -> RenderTarget {
                self.inner.create_render_target(width, height)
            }

            #[cfg(target_os = "emscripten")]
            pub fn readback_rgba_start(
                &self,
                rt: &RenderTarget,
            ) -> Option<<$backend as RenderBackend>::PendingReadBack> {
                self.inner.readback_rgba_start(rt)
            }

            #[cfg(target_os = "emscripten")]
            pub fn readback_rgba_take(
                &self,
                r: &<$backend as RenderBackend>::PendingReadBack,
            ) -> Option<Option<Vec<u8>>> {
                self.inner.readback_rgba_take(r)
            }

            pub fn readback_rgba(&self, rt: &RenderTarget) -> Option<Vec<u8>> {
                self.inner.readback_rgba(rt)
            }

            pub fn resize_render_target(&self, rt: &mut RenderTarget, width: u32, height: u32) {
                self.inner.resize_render_target(rt, width, height)
            }

            pub fn backbuffer(&mut self) -> &mut RenderTarget {
                self.inner.backbuffer()
            }

            pub fn resize_backbuffer(&mut self, width: u32, height: u32) {
                self.inner.resize_backbuffer(width, height)
            }

            pub fn begin_backbuffer(&mut self, rgba: [f32; 4]) {
                self.inner.begin_backbuffer(rgba)
            }

            pub fn present(&mut self, vsync: bool) {
                self.inner.present(vsync)
            }

            pub fn show_backbuffer(&mut self, target: &View, format: rhi::Format, cw: u32, ch: u32) {
                self.inner.show_backbuffer(target, format, cw, ch)
            }

            pub fn render_to_texture(
                &mut self,
                db: &mut AssetDatabase,
                scene: &mut Scene,
                vp: &ViewParams<'_>,
                tex: &Arc<Texture>,
            ) {
                self.inner.render_to_texture(db, scene, vp, tex)
            }

            pub fn render_texture_target(&mut self, tex: &Arc<Texture>) -> Option<&mut RenderTarget> {
                self.inner.render_texture_target(tex)
            }

            pub fn texture_view(&mut self, tex: &Arc<Texture>) -> Option<View> {
                self.inner.texture_view(tex)
            }

            pub fn is_capturing(&self) -> bool {
                self.inner.is_capturing()
            }

            pub fn set_frame_capture(&mut self, on: bool, limit: i32) {
                self.inner.set_frame_capture(on, limit)
            }

            pub fn frame_events(&self) -> &[FrameEvent] {
                self.inner.frame_events()
            }

            pub fn gpu_timing_available(&self) -> bool {
                self.inner.gpu_timing_available()
            }

            pub fn gpu_pass_parts_timed(&self) -> bool {
                self.inner.gpu_pass_parts_timed()
            }

            pub fn collect_gpu_timings(&mut self, wait: bool) -> Vec<(&'static str, f64)> {
                self.inner.collect_gpu_timings(wait)
            }

            pub fn draw_line(&mut self, a: Vec3, b: Vec3, c: Color, depth_test: bool) {
                self.inner.draw_line(a, b, c, depth_test)
            }

            pub fn draw_box(&mut self, b: &Aabb, c: Color, depth_test: bool) {
                self.inner.draw_box(b, c, depth_test)
            }

            pub fn draw_oriented_box(&mut self, world: &Mat4, center: Vec3, ext: Vec3, c: Color, depth_test: bool) {
                self.inner.draw_oriented_box(world, center, ext, c, depth_test)
            }

            #[allow(clippy::too_many_arguments)]
            pub fn draw_circle(
                &mut self,
                center: Vec3,
                u: Vec3,
                v: Vec3,
                r: f32,
                c: Color,
                depth_test: bool,
                segments: u32,
            ) {
                self.inner.draw_circle(center, u, v, r, c, depth_test, segments)
            }

            pub fn draw_arrow_head(
                &mut self,
                tip: Vec3,
                dir: Vec3,
                length: f32,
                radius: f32,
                c: Color,
                depth_test: bool,
            ) {
                self.inner.draw_arrow_head(tip, dir, length, radius, c, depth_test)
            }

            pub fn stash_lines(&mut self) {
                self.inner.stash_lines()
            }

            pub fn restore_lines(&mut self) {
                self.inner.restore_lines()
            }

            pub fn clear_lines(&mut self) {
                self.inner.clear_lines()
            }

            pub fn queued_line_count(&self) -> usize {
                self.inner.queued_line_count()
            }

            pub fn render_scene(
                &mut self,
                db: &mut AssetDatabase,
                scene: &mut Scene,
                vp: &ViewParams<'_>,
                rt: &mut RenderTarget,
            ) {
                self.inner.render_scene(db, scene, vp, rt)
            }

            pub fn prepare_extracted_scene(
                &mut self,
                db: &mut AssetDatabase,
                scene: &mut Scene,
                world: RenderWorld,
                vp: &ViewParams<'_>,
                temporal: bool,
            ) -> RenderWorld {
                self.inner.prepare_extracted_scene(db, scene, world, vp, temporal)
            }

            pub fn render_prepared_view(
                &mut self,
                db: &mut AssetDatabase,
                vp: &ViewParams<'_>,
                rt: &mut RenderTarget,
            ) -> Vec<(ObjectId, f32, i32)> {
                self.inner.render_prepared_view(db, vp, rt)
            }

            pub fn render_prepared_to_texture(
                &mut self,
                db: &mut AssetDatabase,
                vp: &ViewParams<'_>,
                tex: &Arc<Texture>,
            ) -> Vec<(ObjectId, f32, i32)> {
                self.inner.render_prepared_to_texture(db, vp, tex)
            }

            pub fn shaders(&mut self) -> &mut ShaderLibrary {
                self.inner.shaders()
            }

            pub fn shader_error(&self, project_path: &str) -> &str {
                self.inner.shader_error(project_path)
            }

            pub fn take_low_res(&mut self, width: u32, height: u32, scale: f32) -> RenderTarget {
                self.inner.take_low_res(width, height, scale)
            }

            pub fn put_low_res(&mut self, rt: RenderTarget) {
                self.inner.put_low_res(rt)
            }

            pub fn upscale(&mut self, src: &RenderTarget, dst: &RenderTarget, fsr: bool, sharpness: f32) {
                self.inner.upscale(src, dst, fsr, sharpness)
            }

            pub fn draw_ui(&mut self, data: &UiDrawData, rt: &RenderTarget) {
                self.inner.draw_ui(data, rt)
            }

            pub fn draw_ui_and_present(&mut self, data: &UiDrawData, vsync: bool) {
                self.inner.draw_ui_and_present(data, vsync)
            }

            pub fn draw_ui_gamma(&mut self, data: &UiDrawData) {
                self.inner.draw_ui_gamma(data)
            }

            pub fn gpu_memory_mb(&self) -> f64 {
                self.inner.gpu_memory_mb()
            }

            pub fn vram_budget_mb(&self) -> f64 {
                self.inner.vram_budget_mb()
            }

            pub fn gpu_memory_breakdown(&self) -> GpuMemoryBreakdown {
                self.inner.gpu_memory_breakdown()
            }

            pub fn reload_shaders(&mut self) {
                self.inner.reload_shaders()
            }

            pub fn compute_find_kernel(&mut self, db: &mut AssetDatabase, shader_ref: &str, name: &str) -> i32 {
                self.inner.compute_find_kernel(db, shader_ref, name)
            }

            pub fn compute_thread_group_size(
                &mut self,
                db: &mut AssetDatabase,
                shader_ref: &str,
                kernel: i32,
            ) -> Option<[u32; 3]> {
                self.inner.compute_thread_group_size(db, shader_ref, kernel)
            }

            pub fn compute_set_value(&mut self, db: &mut AssetDatabase, shader_ref: &str, name: &str, data: &[u8]) {
                self.inner.compute_set_value(db, shader_ref, name, data)
            }

            pub fn compute_set_buffer(
                &mut self,
                db: &mut AssetDatabase,
                shader_ref: &str,
                kernel: i32,
                name: &str,
                buffer: i32,
            ) {
                self.inner.compute_set_buffer(db, shader_ref, kernel, name, buffer)
            }

            pub fn compute_set_texture(
                &mut self,
                db: &mut AssetDatabase,
                shader_ref: &str,
                kernel: i32,
                name: &str,
                texture_ref: &str,
            ) {
                self.inner.compute_set_texture(db, shader_ref, kernel, name, texture_ref)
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
                self.inner.compute_dispatch(db, shader_ref, kernel, x, y, z)
            }

            pub fn compute_create_buffer(&mut self, count: i32, stride: i32) -> i32 {
                self.inner.compute_create_buffer(count, stride)
            }

            pub fn compute_set_data(&mut self, buffer: i32, data: &[u8], offset: usize) -> bool {
                self.inner.compute_set_data(buffer, data, offset)
            }

            pub fn compute_get_data(&mut self, buffer: i32, out: &mut [u8], offset: usize) -> bool {
                self.inner.compute_get_data(buffer, out, offset)
            }

            pub fn compute_read_start(&mut self, buffer: i32, offset: usize, len: usize) -> i32 {
                self.inner.compute_read_start(buffer, offset, len)
            }

            pub fn compute_read_poll(&mut self, id: i32, out: &mut [u8], wait: bool) -> i32 {
                self.inner.compute_read_poll(id, out, wait)
            }

            pub fn compute_release_buffer(&mut self, buffer: i32) {
                self.inner.compute_release_buffer(buffer)
            }

            pub fn rtas_create(&mut self, automatic: bool, layer_mask: u32) -> i32 {
                self.inner.rtas_create(automatic, layer_mask)
            }

            pub fn rtas_release(&mut self, rtas: i32) {
                self.inner.rtas_release(rtas)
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
                self.inner.rtas_add_renderer(db, scene, rtas, go, mask, id)
            }

            pub fn rtas_remove(&mut self, rtas: i32, handle: i32, go: ObjectId) {
                self.inner.rtas_remove(rtas, handle, go)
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
                self.inner.rtas_update(db, scene, rtas, go, mask, id)
            }

            pub fn rtas_clear(&mut self, rtas: i32) {
                self.inner.rtas_clear(rtas)
            }

            pub fn rtas_instance_count(&self, rtas: i32) -> usize {
                self.inner.rtas_instance_count(rtas)
            }

            pub fn rtas_build(&mut self, db: &mut AssetDatabase, scene: &mut Scene, rtas: i32) -> bool {
                self.inner.rtas_build(db, scene, rtas)
            }

            pub fn lighting_stats(&self) -> ProbeStats {
                self.inner.lighting_stats()
            }

            pub fn lighting_settled(&self) -> bool {
                self.inner.lighting_settled()
            }

            pub fn lighting_refined(&self) -> bool {
                self.inner.lighting_refined()
            }

            pub fn probe_rays(
                &mut self,
                objects: Vec<RtObject>,
                rays: &[[f32; 8]],
            ) -> Result<(Vec<[f32; 12]>, Vec<u64>), String> {
                self.inner.probe_rays(objects, rays)
            }

            pub fn update_effects(&mut self, db: &mut AssetDatabase, scene: &Scene, time: f32) {
                self.inner.update_effects(db, scene, time)
            }

            pub fn effect_particles(&mut self, component: ObjectId) -> Option<Vec<[f32; 16]>> {
                self.inner.effect_particles(component)
            }

            pub fn effect_alive_count(&mut self, component: ObjectId) -> Option<u32> {
                self.inner.effect_alive_count(component)
            }

            pub fn gpu_particle_alive_count(&mut self, component: ObjectId) -> Option<u32> {
                self.inner.gpu_particle_alive_count(component)
            }

            pub fn set_occlusion_min_triangles(&mut self, triangles: u64) {
                self.inner.set_occlusion_min_triangles(triangles)
            }

            pub fn bindless_supported(&self) -> bool {
                self.inner.bindless_supported()
            }

            pub fn set_bindless(&mut self, on: bool) {
                self.inner.set_bindless(on)
            }

            pub fn occlusion_counts(&self, rt: &RenderTarget, camera: u64) -> Option<OcclusionCounts> {
                self.inner.occlusion_counts(rt, camera)
            }

            pub fn bake_reflection_probes(&mut self) {
                self.inner.bake_reflection_probes()
            }

            pub fn set_texture_streaming(&mut self, settings: Option<TextureStreaming>) {
                self.inner.set_texture_streaming(settings)
            }

            pub fn streaming_stats(&self) -> StreamingStats {
                self.inner.streaming_stats()
            }

            pub fn loaded_mip_level(&self, tex: &Arc<Texture>) -> Option<u32> {
                self.inner.loaded_mip_level(tex)
            }

            pub fn supports_virtual_textures(&self) -> bool {
                self.inner.supports_virtual_textures()
            }

            pub fn set_lightmap_stream_distance(&mut self, distance: f32) {
                self.inner.set_lightmap_stream_distance(distance)
            }

            pub fn lightmap_resident_atlases(&self) -> usize {
                self.inner.lightmap_resident_atlases()
            }

            pub fn virtual_texture_stats(&self) -> VirtualTextureStats {
                self.inner.virtual_texture_stats()
            }

            pub fn virtual_texture_residency(&self, tex: &Arc<Texture>) -> Option<(u32, usize)> {
                self.inner.virtual_texture_residency(tex)
            }

            pub fn execute_cmd_buffer(
                &mut self,
                db: &mut AssetDatabase,
                cb: &CommandBuffer,
                active_rt: Option<&RenderTarget>,
            ) -> Result<(), String> {
                self.inner.execute_cmd_buffer(db, cb, active_rt)
            }

            pub fn last_render_graph(&self) -> Option<&CompiledGraph> {
                self.inner.last_render_graph()
            }
        }
    };
}
