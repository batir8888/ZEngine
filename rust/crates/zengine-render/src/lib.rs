//! ZEngine renderer: the engine's own D3D12 and Vulkan on Windows, its own Vulkan on Linux, its own WebGPU and
//! WebGL 2 in web builds.
//!
//! Port of Renderer, Shader and ShaderGraph. HLSL stays the shader language: built-in shaders, `.shader`
//! assets and generated shader graph code go through DXC, to DXIL for D3D12 and SPIR-V for Vulkan; web builds carry
//! the WGSL and GLSL ES naga translated that SPIR-V to when the editor built the game.

#![cfg_attr(not(test), deny(clippy::unwrap_used))]

pub mod capture;
pub mod cb;
pub mod compute;
pub mod custom;
#[cfg(windows)]
pub use zengine_rhi::d3d12;
pub use zengine_rhi::dxc;
pub use zengine_rhi::dxil_reflect;
pub use zengine_rhi::glsl;
pub mod gpu;
#[cfg(all(test, windows))]
#[path = "../tests/it/isolated.rs"]
mod isolated;
pub use zengine_rhi::passthrough;
pub mod pipeline;
pub mod precompile;
pub mod program;
pub mod raytracing;
pub mod renderdoc;
pub mod renderer;
pub mod resources;
pub use zengine_rhi::rhi;
pub mod shader;
pub mod shader_analysis;
pub mod shadergraph;
pub mod shaders;
pub mod sprites;
pub mod target;
mod tilemaps;
pub mod vfx;
#[cfg(not(target_os = "emscripten"))]
pub use zengine_rhi::vulkan;
#[cfg(target_os = "emscripten")]
pub use zengine_rhi::webgl;
#[cfg(target_os = "emscripten")]
pub use zengine_rhi::webgpu;
pub use zengine_rhi::wgsl;

pub use capture::FrameEvent;
pub use gpu::GraphicsApi;
pub use pipeline::{
    GeometryMode, LOCAL_SHADOW_RESOLUTIONS, NearGi, PipelineRendererKind, RenderConfig, RenderPipelineAsset,
    RendererFeature, RendererFeatureKind, SHADOW_RESOLUTIONS, clamp_resolution,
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
