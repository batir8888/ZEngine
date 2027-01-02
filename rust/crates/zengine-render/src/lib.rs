//! ZEngine renderer: the engine's own D3D12 and Vulkan on Windows, its own Vulkan on Linux, its own WebGPU and
//! WebGL 2 in web builds.
//!
//! Port of Renderer, Shader and ShaderGraph. HLSL stays the shader language: built-in shaders, `.shader`
//! assets and generated shader graph code go through DXC, to DXIL for D3D12 and SPIR-V for Vulkan; web builds carry
//! the WGSL and GLSL ES naga translated that SPIR-V to when the editor built the game.

#![cfg_attr(not(test), deny(clippy::unwrap_used))]

pub use zengine_render_core::capture;
pub use zengine_render_core::gpu;
pub use zengine_render_core::pipeline;
#[doc(hidden)]
pub use zengine_render_shaders::builtin_hlsl;
pub use zengine_render_shaders::cb;
pub use zengine_render_shaders::compute;
pub use zengine_render_shaders::custom;
#[cfg(windows)]
pub use zengine_render_shaders::d3d12;
pub use zengine_render_shaders::dxc;
pub use zengine_render_shaders::dxil_reflect;
pub use zengine_render_shaders::glsl;
pub use zengine_render_shaders::passthrough;
pub mod precompile;
pub use zengine_render_core::raytracing;
pub use zengine_render_core::renderdoc;
pub use zengine_render_shaders::program;
pub mod renderer;
pub use zengine_render_core::sprites;
pub use zengine_render_shaders::resources;
pub use zengine_render_shaders::rhi;
pub use zengine_render_shaders::shader;
pub use zengine_render_shaders::shader_analysis;
pub use zengine_render_shaders::shadergraph;
pub use zengine_render_shaders::shaders;
pub use zengine_render_shaders::target;
pub use zengine_render_shaders::vfx;
#[cfg(not(target_os = "emscripten"))]
pub use zengine_render_shaders::vulkan;
#[cfg(target_os = "emscripten")]
pub use zengine_render_shaders::webgl;
#[cfg(target_os = "emscripten")]
pub use zengine_render_shaders::webgpu;
pub use zengine_render_shaders::wgsl;

pub use capture::FrameEvent;
pub use gpu::GraphicsApi;
pub use pipeline::{
    GeometryMode, LOCAL_SHADOW_RESOLUTIONS, NearGi, PipelineRendererKind, ReflectionMode, RenderConfig,
    RenderPipelineAsset, RendererFeature, RendererFeatureKind, SHADOW_RESOLUTIONS, ShadowMode, VolumetricQuality,
    clamp_resolution,
};
pub use renderer::occlusion::OcclusionCounts;
pub use renderer::{
    Antialiasing, CameraEvent, CommandBuffer, CompiledGraph, CompletedShot, DoubleBufferedWorld, DrawMode,
    GpuMemoryBreakdown, PASS_NAMES, PassDecl, PassStage, PendingReadBack, RenderCommand, RenderFrameJob,
    RenderFrameResult, RenderGraph, RenderTargetId, RenderThread, RenderViewJob, RenderWorld, Renderer, RendererStats,
    ResourceDecl, ResourceId, ResourceKind, StreamingStats, TextureStreaming, UiBatch, UiDraw, UiDrawData, UiGpuVertex,
    UiVertex, UiView, ViewParams, VirtualTextureStats, merge_ui_batches, set_passes_off,
};
pub use target::RenderTarget;
