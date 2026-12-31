//! Trait abstraction over the engine's own GPU backends (`d3d12`, `vulkan`, `webgpu`, `webgl`).
//!
//! `renderer/core` is compiled once as generic over [`RenderBackend`], instead of duplicating its modules per backend via
//! `#[path = "renderer/core"]`. Each concrete backend implements [`RenderBackend`] through `impl_own_backend!`, so LLVM
//! still monomorphizes per backend with zero virtual dispatch while rustc type-checks and lints the 8k-line renderer
//! only once.

use std::ops::Deref;
use std::sync::Arc;

use zengine_platform::Window;

use crate::dxc::Stage;
use crate::program::PipelineKey;
use crate::resources::{OwnTexture, OwnView};
use crate::rhi::{BufferUsage, DrawIndexed, Program, SamplerDesc, TextureDesc, ViewDesc};

/// Register binding for backend `B`: alias for [`crate::rhi::Bind`] specialized to `B`'s resource types.
pub type OwnBind<'a, B> = crate::rhi::Bind<
    'a,
    <B as RenderBackend>::View,
    <B as RenderBackend>::Buffer,
    <B as RenderBackend>::AccelStructure,
>;

/// One instance entry passed to [`OwnCommandList::build_tlas`].
pub type TlasInstance<'a, A> = (&'a Arc<A>, [f32; 12], u32, u8);

/// Common interface of the engine's own graphics backends (`d3d12`, `vulkan`, `webgpu`, `webgl`).
pub trait RenderBackend: Send + Sync + super::core::meshlets::Native + 'static {
    const NAME: &'static str;
    const SRV_SLOTS: u32;
    const UAV_SLOTS: u32;
    const SUPPORTS_BUNDLES: bool;

    type Device: OwnDevice<Self>;
    type CommandList: OwnCommandList<Self>;
    type PipelineCache: OwnPipelineCache<Self>;
    type Pipeline: Send + Sync + 'static;
    type Buffer: OwnBuffer;
    type Texture: OwnTexture + Deref<Target = Self::View> + Send + Sync + 'static;
    type View: OwnView + OwnViewDesc + Send + Sync + 'static;
    type Sampler: Copy + Eq + std::hash::Hash + Send + Sync + 'static;
    type Swapchain: OwnSwapchain<Self>;
    type TimestampHeap: Send + Sync + 'static;
    type AccelStructure: Send + Sync + 'static;
    type RenderBundle: Send + Sync + 'static;
    #[cfg(target_os = "emscripten")]
    type PendingReadBack: 'static;

    fn compile_stage(source: &str, entry: &str, stage: Stage, defines: &[String]) -> Result<(Vec<u8>, String), String>;

    #[cfg_attr(not(target_os = "emscripten"), allow(dead_code))]
    fn compile_stage_hashed(
        source_hash: u64,
        entry: &str,
        stage: Stage,
        defines: &[String],
    ) -> Result<(Vec<u8>, String), String>;

    fn compile_ray_kernel(source: &str, entry: &str, defines: &[String]) -> Result<(Vec<u8>, String), String>;
}

pub trait OwnBuffer: Send + Sync + 'static {
    fn size(&self) -> u64;
}

pub trait OwnViewDesc: Send + Sync + 'static {
    fn desc(&self) -> &TextureDesc;
}

pub trait OwnSwapchain<B: RenderBackend + ?Sized>: 'static {
    fn acquire(&mut self) -> Result<(), String>;
    fn back_buffer(&self) -> &B::Texture;
    fn can_copy_to_back_buffer(&self) -> bool;
    fn has_buffers(&self) -> bool;
    fn size(&self) -> (u32, u32);
}

pub trait OwnPipelineCache<B: RenderBackend + ?Sized>: Default + 'static {
    fn get(&mut self, device: &B::Device, program: &Program, key: &PipelineKey) -> Result<&B::Pipeline, String>;
    fn main_pipeline(
        &mut self,
        device: &B::Device,
        program: &Program,
        key: &PipelineKey,
        samples: u32,
    ) -> Result<&B::Pipeline, String> {
        self.get(device, program, &PipelineKey { msaa4: samples == 4, ..*key })
    }
}

pub trait OwnDevice<B: RenderBackend + ?Sized>: 'static {
    fn new(debug: bool) -> Result<Self, String>
    where
        Self: Sized;
    fn name(&self) -> &str;
    fn command_list(&self) -> Result<B::CommandList, String>;
    fn compute_command_list(&self) -> Result<B::CommandList, String>;
    fn supports_async_compute(&self) -> bool;
    fn create_buffer(&self, size: u64, usage: BufferUsage) -> Result<B::Buffer, String>;
    fn create_compute_pipeline(&self, cs: &[u8]) -> Result<B::Pipeline, String>;
    fn create_render_pipeline(&self, d: &crate::rhi::PipelineDesc<'_>) -> Result<B::Pipeline, String>;
    fn create_sampler(&self, desc: &SamplerDesc) -> Result<B::Sampler, String>;
    fn create_swapchain(&self, window: &Window) -> Result<B::Swapchain, String>;
    fn create_texture(&self, desc: &TextureDesc) -> Result<B::Texture, String>;
    fn create_timestamps(&self, count: u32) -> Result<B::TimestampHeap, String>;
    fn create_view(&self, t: &B::Texture, desc: &ViewDesc) -> Result<B::View, String>;
    fn debug_messages(&self) -> Vec<String>;
    fn memory_used(&self) -> u64;
    fn vram_budget(&self) -> u64;
    fn present(&self, s: &mut B::Swapchain, list: B::CommandList, vsync: bool) -> Result<u64, String>;
    fn ray_queries(&self) -> bool;
    fn bindless(&self) -> bool;
    fn compact_storage(&self) -> bool;
    fn supports_indirect_first_instance(&self) -> bool;
    fn bindless_index(&self, v: &B::View) -> Option<u32>;
    fn last_submitted_fence(&self) -> u64;
    fn reached(&self, value: u64) -> bool;
    fn read_back(&self, v: &B::View) -> Result<Vec<u8>, String>;
    #[cfg(target_os = "emscripten")]
    fn read_back_start(&self, v: &B::View) -> Result<B::PendingReadBack, String>;
    #[cfg(target_os = "emscripten")]
    fn read_back_take(&self, r: &B::PendingReadBack) -> Option<Result<Vec<u8>, String>>;
    fn read_buffer(&self, b: &B::Buffer) -> Result<Vec<u8>, String>;
    fn read_buffer_now(&self, b: &B::Buffer) -> Result<Vec<u8>, String>;
    fn read_buffer_start(&self, b: &B::Buffer, len: u64) -> Result<Vec<u8>, String>;
    fn resize_swapchain(&self, s: &mut B::Swapchain, width: u32, height: u32) -> Result<(), String>;
    fn submit(&self, list: B::CommandList) -> Result<u64, String>;
    fn submit_compute(&self, list: B::CommandList, wait_direct: Option<u64>) -> Result<u64, String>;
    fn submit_many(&self, lists: Vec<B::CommandList>) -> Result<u64, String>;
    fn take_gpu_time(&self) -> Option<(f32, u32)>;
    fn timestamp_frequency(&self) -> Result<u64, String>;
    fn wait(&self, value: u64) -> Result<(), String>;
    fn wait_compute(&self, value: u64) -> Result<(), String>;
}

pub trait OwnCommandList<B: RenderBackend + ?Sized>: 'static {
    fn bind_for_draws(&mut self);
    fn build_blas(&mut self, positions: &[[f32; 3]], indices: &[u32]) -> Result<Arc<B::AccelStructure>, String>;
    fn build_blas_ex(
        &mut self,
        positions: &[[f32; 3]],
        indices: &[u32],
        opaque: bool,
    ) -> Result<Arc<B::AccelStructure>, String>;
    fn build_tlas(
        &mut self,
        instances: &[TlasInstance<'_, B::AccelStructure>],
    ) -> Result<Arc<B::AccelStructure>, String>;
    fn clear(&mut self, v: &B::View, rgba: [f32; 4]);
    fn clear_buffer(&mut self, b: &B::Buffer, offset: u64, size: u64) -> Result<(), String>;
    fn clear_depth(&mut self, v: &B::View, depth: f32, stencil: u8);
    fn copy_buffer(&mut self, src: &B::Buffer, src_offset: u64, dst: &B::Buffer, dst_offset: u64, size: u64);
    fn copy_texture(&mut self, src: &B::View, dst: &B::View);
    fn copy_texture_rect(&mut self, src: &B::View, from: [u32; 2], dst: &B::View, to: [u32; 2], size: [u32; 2]);
    fn dispatch(&mut self, x: u32, y: u32, z: u32);
    fn dispatch_indirect(&mut self, args: &B::Buffer, offset: u64);
    fn draw(&mut self, vertices: u32, instances: u32);
    fn draw_from(&mut self, vertices: u32, instances: u32, first_vertex: u32, first_instance: u32);
    fn draw_indexed(&mut self, indices: u32, instances: u32, first_index: u32, base_vertex: i32, first_instance: u32);
    fn draw_indexed_indirect(&mut self, args: &B::Buffer, offset: u64);
    fn draw_indexed_indirect_multi(&mut self, args: &B::Buffer, offset: u64, count: u32, stride: u32);
    fn draw_indexed_multi(&mut self, draws: &[DrawIndexed]) -> Result<(), String>;
    fn resolve_timestamps(&mut self, heap: &B::TimestampHeap, count: u32, dst: &B::Buffer);
    fn set_constants(&mut self, slot: u32, data: &[u8]) -> Result<(), String>;
    fn set_constant_buffer(&mut self, slot: u32, b: &B::Buffer, offset: u64);
    fn begin_bundle(&mut self, colors: &[crate::rhi::Format], depth: Option<crate::rhi::Format>) -> Result<(), String>;
    fn finish_bundle(&mut self) -> Result<B::RenderBundle, String>;
    fn execute_bundle(&mut self, bundle: &B::RenderBundle);
    fn set_index_buffer(&mut self, b: &B::Buffer, offset: u64, wide: bool);
    fn set_pipeline(&mut self, p: &B::Pipeline);
    fn set_resources(&mut self, binds: &[OwnBind<'_, B>]) -> Result<(), String>;
    fn set_samplers(&mut self, samplers: &[B::Sampler]) -> Result<(), String>;
    fn set_stencil_reference(&mut self, reference: u32);
    fn set_storage(&mut self, binds: &[OwnBind<'_, B>]) -> Result<(), String>;
    fn set_target(&mut self, t: &B::View);
    fn set_targets(&mut self, colors: &[&B::View], depth: Option<&B::View>);
    fn set_textures(&mut self, views: &[Option<&B::View>]) -> Result<(), String>;
    fn set_unordered_storage(&mut self, binds: &[OwnBind<'_, B>]) -> Result<(), String>;
    fn use_texture(&mut self, v: &B::View);
    fn set_vertex_buffer(&mut self, slot: u32, b: &B::Buffer, offset: u64);
    fn set_vertex_data(&mut self, slot: u32, data: &[u8]) -> Result<(), String>;
    fn write_buffer(&mut self, b: &B::Buffer, offset: u64, data: &[u8]) -> Result<(), String>;
    fn write_texture(&mut self, t: &B::Texture, mip: u32, layer: u32, data: &[u8]) -> Result<(), String>;
    fn write_texture_box(&mut self, v: &B::View, origin: [u32; 3], size: [u32; 3], data: &[u8]) -> Result<(), String>;
    fn begin_debug_event(&mut self, name: &str);
    fn end_debug_event(&mut self);
    #[allow(dead_code)]
    fn set_debug_marker(&mut self, name: &str);
    fn write_timestamp(&mut self, heap: &B::TimestampHeap, index: u32);
    fn wait_compute(&mut self, value: u64);
    fn release_for_compute(&mut self, v: &B::View);
}

macro_rules! impl_own_backend {
    ($tag:ident, $m:ident) => {
        pub struct $tag;

        impl RenderBackend for $tag {
            const NAME: &'static str = crate::$m::NAME;
            const SRV_SLOTS: u32 = crate::$m::SRV_SLOTS;
            const UAV_SLOTS: u32 = crate::$m::UAV_SLOTS;
            const SUPPORTS_BUNDLES: bool = crate::$m::SUPPORTS_BUNDLES;

            type Device = crate::$m::Device;
            type CommandList = crate::$m::CommandList;
            type PipelineCache = crate::$m::PipelineCache;
            type Pipeline = crate::$m::Pipeline;
            type Buffer = crate::$m::Buffer;
            type Texture = crate::$m::Texture;
            type View = crate::$m::View;
            type Sampler = crate::$m::Sampler;
            type Swapchain = crate::$m::Swapchain;
            type TimestampHeap = crate::$m::TimestampHeap;
            type AccelStructure = crate::$m::AccelStructure;
            type RenderBundle = crate::$m::RenderBundle;
            #[cfg(target_os = "emscripten")]
            type PendingReadBack = crate::$m::PendingReadBack;

            #[inline(always)]
            fn compile_stage(
                source: &str,
                entry: &str,
                stage: Stage,
                defines: &[String],
            ) -> Result<(Vec<u8>, String), String> {
                crate::$m::compile_stage(source, entry, stage, defines)
            }

            #[inline(always)]
            fn compile_stage_hashed(
                source_hash: u64,
                entry: &str,
                stage: Stage,
                defines: &[String],
            ) -> Result<(Vec<u8>, String), String> {
                crate::$m::compile_stage_hashed(source_hash, entry, stage, defines)
            }

            #[inline(always)]
            fn compile_ray_kernel(source: &str, entry: &str, defines: &[String]) -> Result<(Vec<u8>, String), String> {
                crate::$m::compile_ray_kernel(source, entry, defines)
            }
        }

        impl OwnBuffer for crate::$m::Buffer {
            #[inline(always)]
            fn size(&self) -> u64 {
                self.size
            }
        }

        impl OwnViewDesc for crate::$m::View {
            #[inline(always)]
            fn desc(&self) -> &TextureDesc {
                Self::desc(self)
            }
        }

        impl OwnSwapchain<$tag> for crate::$m::Swapchain {
            #[inline(always)]
            fn acquire(&mut self) -> Result<(), String> {
                Self::acquire(self)
            }
            #[inline(always)]
            fn back_buffer(&self) -> &crate::$m::Texture {
                Self::back_buffer(self)
            }
            #[inline(always)]
            fn can_copy_to_back_buffer(&self) -> bool {
                Self::can_copy_to_back_buffer(self)
            }
            #[inline(always)]
            fn has_buffers(&self) -> bool {
                Self::has_buffers(self)
            }
            #[inline(always)]
            fn size(&self) -> (u32, u32) {
                Self::size(self)
            }
        }

        impl OwnPipelineCache<$tag> for crate::$m::PipelineCache {
            #[inline(always)]
            fn get(
                &mut self,
                device: &crate::$m::Device,
                program: &Program,
                key: &PipelineKey,
            ) -> Result<&crate::$m::Pipeline, String> {
                Self::get(self, device, program, key)
            }
        }

        impl OwnDevice<$tag> for crate::$m::Device {
            #[inline(always)]
            fn new(debug: bool) -> Result<Self, String> {
                Self::new(debug)
            }
            #[inline(always)]
            fn name(&self) -> &str {
                &self.name
            }
            #[inline(always)]
            fn command_list(&self) -> Result<crate::$m::CommandList, String> {
                Self::command_list(self)
            }
            #[inline(always)]
            fn compute_command_list(&self) -> Result<crate::$m::CommandList, String> {
                Self::compute_command_list(self)
            }
            #[inline(always)]
            fn supports_async_compute(&self) -> bool {
                Self::supports_async_compute(self)
            }
            #[inline(always)]
            fn create_buffer(&self, size: u64, usage: BufferUsage) -> Result<crate::$m::Buffer, String> {
                Self::create_buffer(self, size, usage)
            }
            #[inline(always)]
            fn create_compute_pipeline(&self, cs: &[u8]) -> Result<crate::$m::Pipeline, String> {
                Self::create_compute_pipeline(self, cs)
            }
            #[inline(always)]
            fn create_render_pipeline(&self, d: &crate::rhi::PipelineDesc<'_>) -> Result<crate::$m::Pipeline, String> {
                Self::create_render_pipeline(self, d)
            }
            #[inline(always)]
            fn create_sampler(&self, desc: &SamplerDesc) -> Result<crate::$m::Sampler, String> {
                Self::create_sampler(self, desc)
            }
            #[inline(always)]
            fn create_swapchain(&self, window: &Window) -> Result<crate::$m::Swapchain, String> {
                Self::create_swapchain(self, window)
            }
            #[inline(always)]
            fn create_texture(&self, desc: &TextureDesc) -> Result<crate::$m::Texture, String> {
                Self::create_texture(self, desc)
            }
            #[inline(always)]
            fn create_timestamps(&self, count: u32) -> Result<crate::$m::TimestampHeap, String> {
                Self::create_timestamps(self, count)
            }
            #[inline(always)]
            fn create_view(&self, t: &crate::$m::Texture, desc: &ViewDesc) -> Result<crate::$m::View, String> {
                Self::create_view(self, t, desc)
            }
            #[inline(always)]
            fn debug_messages(&self) -> Vec<String> {
                Self::debug_messages(self)
            }
            #[inline(always)]
            fn memory_used(&self) -> u64 {
                Self::memory_used(self)
            }
            #[inline(always)]
            fn vram_budget(&self) -> u64 {
                Self::vram_budget(self)
            }
            #[inline(always)]
            fn present(
                &self,
                s: &mut crate::$m::Swapchain,
                list: crate::$m::CommandList,
                vsync: bool,
            ) -> Result<u64, String> {
                Self::present(self, s, list, vsync)
            }
            #[inline(always)]
            fn ray_queries(&self) -> bool {
                Self::ray_queries(self)
            }
            #[inline(always)]
            fn bindless(&self) -> bool {
                Self::bindless(self)
            }
            #[inline(always)]
            fn compact_storage(&self) -> bool {
                Self::compact_storage(self)
            }
            #[inline(always)]
            fn supports_indirect_first_instance(&self) -> bool {
                Self::supports_indirect_first_instance(self)
            }
            #[inline(always)]
            fn bindless_index(&self, v: &crate::$m::View) -> Option<u32> {
                Self::bindless_index(self, v)
            }
            #[inline(always)]
            fn last_submitted_fence(&self) -> u64 {
                Self::last_submitted_fence(self)
            }
            #[inline(always)]
            fn reached(&self, value: u64) -> bool {
                Self::reached(self, value)
            }
            #[inline(always)]
            fn read_back(&self, v: &crate::$m::View) -> Result<Vec<u8>, String> {
                Self::read_back(self, v)
            }
            #[cfg(target_os = "emscripten")]
            #[inline(always)]
            fn read_back_start(&self, v: &crate::$m::View) -> Result<crate::$m::PendingReadBack, String> {
                Self::read_back_start(self, v)
            }
            #[cfg(target_os = "emscripten")]
            #[inline(always)]
            fn read_back_take(&self, r: &crate::$m::PendingReadBack) -> Option<Result<Vec<u8>, String>> {
                Self::read_back_take(self, r)
            }
            #[inline(always)]
            fn read_buffer(&self, b: &crate::$m::Buffer) -> Result<Vec<u8>, String> {
                Self::read_buffer(self, b)
            }
            #[inline(always)]
            fn read_buffer_now(&self, b: &crate::$m::Buffer) -> Result<Vec<u8>, String> {
                Self::read_buffer_now(self, b)
            }
            #[inline(always)]
            fn read_buffer_start(&self, b: &crate::$m::Buffer, len: u64) -> Result<Vec<u8>, String> {
                Self::read_buffer_start(self, b, len)
            }
            #[inline(always)]
            fn resize_swapchain(&self, s: &mut crate::$m::Swapchain, width: u32, height: u32) -> Result<(), String> {
                Self::resize_swapchain(self, s, width, height)
            }
            #[inline(always)]
            fn submit(&self, list: crate::$m::CommandList) -> Result<u64, String> {
                Self::submit(self, list)
            }
            #[inline(always)]
            fn submit_compute(&self, list: crate::$m::CommandList, wait_direct: Option<u64>) -> Result<u64, String> {
                Self::submit_compute(self, list, wait_direct)
            }
            #[inline(always)]
            fn submit_many(&self, lists: Vec<crate::$m::CommandList>) -> Result<u64, String> {
                Self::submit_many(self, lists)
            }
            #[inline(always)]
            fn take_gpu_time(&self) -> Option<(f32, u32)> {
                Self::take_gpu_time(self)
            }
            #[inline(always)]
            fn timestamp_frequency(&self) -> Result<u64, String> {
                Self::timestamp_frequency(self)
            }
            #[inline(always)]
            fn wait(&self, value: u64) -> Result<(), String> {
                Self::wait(self, value)
            }
            #[inline(always)]
            fn wait_compute(&self, value: u64) -> Result<(), String> {
                Self::wait_compute(self, value)
            }
        }

        impl OwnCommandList<$tag> for crate::$m::CommandList {
            #[inline(always)]
            fn bind_for_draws(&mut self) {
                Self::bind_for_draws(self);
            }
            #[inline(always)]
            fn build_blas(
                &mut self,
                positions: &[[f32; 3]],
                indices: &[u32],
            ) -> Result<Arc<crate::$m::AccelStructure>, String> {
                Self::build_blas(self, positions, indices)
            }
            #[inline(always)]
            fn build_blas_ex(
                &mut self,
                positions: &[[f32; 3]],
                indices: &[u32],
                opaque: bool,
            ) -> Result<Arc<crate::$m::AccelStructure>, String> {
                Self::build_blas_ex(self, positions, indices, opaque)
            }
            #[inline(always)]
            fn build_tlas(
                &mut self,
                instances: &[TlasInstance<'_, crate::$m::AccelStructure>],
            ) -> Result<Arc<crate::$m::AccelStructure>, String> {
                Self::build_tlas(self, instances)
            }
            #[inline(always)]
            fn clear(&mut self, v: &crate::$m::View, rgba: [f32; 4]) {
                Self::clear(self, v, rgba);
            }
            #[inline(always)]
            fn clear_buffer(&mut self, b: &crate::$m::Buffer, offset: u64, size: u64) -> Result<(), String> {
                Self::clear_buffer(self, b, offset, size)
            }
            #[inline(always)]
            fn clear_depth(&mut self, v: &crate::$m::View, depth: f32, stencil: u8) {
                Self::clear_depth(self, v, depth, stencil);
            }
            #[inline(always)]
            fn copy_buffer(
                &mut self,
                src: &crate::$m::Buffer,
                src_offset: u64,
                dst: &crate::$m::Buffer,
                dst_offset: u64,
                size: u64,
            ) {
                Self::copy_buffer(self, src, src_offset, dst, dst_offset, size);
            }
            #[inline(always)]
            fn copy_texture(&mut self, src: &crate::$m::View, dst: &crate::$m::View) {
                Self::copy_texture(self, src, dst);
            }
            #[inline(always)]
            fn copy_texture_rect(
                &mut self,
                src: &crate::$m::View,
                from: [u32; 2],
                dst: &crate::$m::View,
                to: [u32; 2],
                size: [u32; 2],
            ) {
                Self::copy_texture_rect(self, src, from, dst, to, size);
            }
            #[inline(always)]
            fn dispatch(&mut self, x: u32, y: u32, z: u32) {
                Self::dispatch(self, x, y, z);
            }
            #[inline(always)]
            fn dispatch_indirect(&mut self, args: &crate::$m::Buffer, offset: u64) {
                Self::dispatch_indirect(self, args, offset);
            }
            #[inline(always)]
            fn draw(&mut self, vertices: u32, instances: u32) {
                Self::draw(self, vertices, instances);
            }
            #[inline(always)]
            fn draw_from(&mut self, vertices: u32, instances: u32, first_vertex: u32, first_instance: u32) {
                Self::draw_from(self, vertices, instances, first_vertex, first_instance);
            }
            #[inline(always)]
            fn draw_indexed(
                &mut self,
                indices: u32,
                instances: u32,
                first_index: u32,
                base_vertex: i32,
                first_instance: u32,
            ) {
                Self::draw_indexed(self, indices, instances, first_index, base_vertex, first_instance);
            }
            #[inline(always)]
            fn draw_indexed_indirect(&mut self, args: &crate::$m::Buffer, offset: u64) {
                Self::draw_indexed_indirect(self, args, offset);
            }
            #[inline(always)]
            fn draw_indexed_indirect_multi(&mut self, args: &crate::$m::Buffer, offset: u64, count: u32, stride: u32) {
                Self::draw_indexed_indirect_multi(self, args, offset, count, stride);
            }
            #[inline(always)]
            fn draw_indexed_multi(&mut self, draws: &[DrawIndexed]) -> Result<(), String> {
                Self::draw_indexed_multi(self, draws)
            }
            #[inline(always)]
            fn resolve_timestamps(&mut self, heap: &crate::$m::TimestampHeap, count: u32, dst: &crate::$m::Buffer) {
                Self::resolve_timestamps(self, heap, count, dst);
            }
            #[inline(always)]
            fn set_constants(&mut self, slot: u32, data: &[u8]) -> Result<(), String> {
                Self::set_constants(self, slot, data)
            }
            #[inline(always)]
            fn set_constant_buffer(&mut self, slot: u32, b: &crate::$m::Buffer, offset: u64) {
                Self::set_constant_buffer(self, slot, b, offset)
            }
            #[inline(always)]
            fn begin_bundle(
                &mut self,
                colors: &[crate::rhi::Format],
                depth: Option<crate::rhi::Format>,
            ) -> Result<(), String> {
                Self::begin_bundle(self, colors, depth)
            }
            #[inline(always)]
            fn finish_bundle(&mut self) -> Result<crate::$m::RenderBundle, String> {
                Self::finish_bundle(self)
            }
            #[inline(always)]
            fn execute_bundle(&mut self, bundle: &crate::$m::RenderBundle) {
                Self::execute_bundle(self, bundle)
            }
            #[inline(always)]
            fn set_index_buffer(&mut self, b: &crate::$m::Buffer, offset: u64, wide: bool) {
                Self::set_index_buffer(self, b, offset, wide);
            }
            #[inline(always)]
            fn set_pipeline(&mut self, p: &crate::$m::Pipeline) {
                Self::set_pipeline(self, p);
            }
            #[inline(always)]
            fn set_resources(&mut self, binds: &[OwnBind<'_, $tag>]) -> Result<(), String> {
                Self::set_resources(self, binds)
            }
            #[inline(always)]
            fn set_samplers(&mut self, samplers: &[crate::$m::Sampler]) -> Result<(), String> {
                Self::set_samplers(self, samplers)
            }
            #[inline(always)]
            fn set_stencil_reference(&mut self, reference: u32) {
                Self::set_stencil_reference(self, reference);
            }
            #[inline(always)]
            fn set_storage(&mut self, binds: &[OwnBind<'_, $tag>]) -> Result<(), String> {
                Self::set_storage(self, binds)
            }
            #[inline(always)]
            fn set_target(&mut self, t: &crate::$m::View) {
                Self::set_target(self, t);
            }
            #[inline(always)]
            fn set_targets(&mut self, colors: &[&crate::$m::View], depth: Option<&crate::$m::View>) {
                Self::set_targets(self, colors, depth);
            }
            #[inline(always)]
            fn set_textures(&mut self, views: &[Option<&crate::$m::View>]) -> Result<(), String> {
                Self::set_textures(self, views)
            }
            #[inline(always)]
            fn set_unordered_storage(&mut self, binds: &[OwnBind<'_, $tag>]) -> Result<(), String> {
                Self::set_unordered_storage(self, binds)
            }
            #[inline(always)]
            fn use_texture(&mut self, v: &crate::$m::View) {
                Self::use_texture(self, v);
            }
            #[inline(always)]
            fn set_vertex_buffer(&mut self, slot: u32, b: &crate::$m::Buffer, offset: u64) {
                Self::set_vertex_buffer(self, slot, b, offset);
            }
            #[inline(always)]
            fn set_vertex_data(&mut self, slot: u32, data: &[u8]) -> Result<(), String> {
                Self::set_vertex_data(self, slot, data)
            }
            #[inline(always)]
            fn write_buffer(&mut self, b: &crate::$m::Buffer, offset: u64, data: &[u8]) -> Result<(), String> {
                Self::write_buffer(self, b, offset, data)
            }
            #[inline(always)]
            fn write_texture(
                &mut self,
                t: &crate::$m::Texture,
                mip: u32,
                layer: u32,
                data: &[u8],
            ) -> Result<(), String> {
                Self::write_texture(self, t, mip, layer, data)
            }
            #[inline(always)]
            fn write_texture_box(
                &mut self,
                v: &crate::$m::View,
                origin: [u32; 3],
                size: [u32; 3],
                data: &[u8],
            ) -> Result<(), String> {
                Self::write_texture_box(self, v, origin, size, data)
            }
            #[inline(always)]
            fn begin_debug_event(&mut self, name: &str) {
                Self::begin_debug_event(self, name);
            }
            #[inline(always)]
            fn end_debug_event(&mut self) {
                Self::end_debug_event(self);
            }
            #[inline(always)]
            fn set_debug_marker(&mut self, name: &str) {
                Self::set_debug_marker(self, name);
            }
            #[inline(always)]
            fn write_timestamp(&mut self, heap: &crate::$m::TimestampHeap, index: u32) {
                Self::write_timestamp(self, heap, index);
            }
            #[inline(always)]
            fn wait_compute(&mut self, value: u64) {
                Self::wait_compute(self, value);
            }
            #[inline(always)]
            fn release_for_compute(&mut self, v: &crate::$m::View) {
                Self::release_for_compute(self, v);
            }
        }
    };
}

#[cfg(windows)]
impl_own_backend!(D3d12, d3d12);
#[cfg(not(target_os = "emscripten"))]
impl_own_backend!(Vulkan, vulkan);
#[cfg(target_os = "emscripten")]
impl_own_backend!(WebGpu, webgpu);
#[cfg(target_os = "emscripten")]
impl_own_backend!(WebGl, webgl);
