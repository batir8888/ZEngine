//! ZEngine renderer: the engine's own D3D12 and Vulkan on Windows, its own Vulkan on Linux, wgpu in web builds.
//!
//! Port of Renderer, Shader and ShaderGraph. HLSL stays the shader language: built-in shaders, `.shader`
//! assets and generated shader graph code go through DXC, to DXIL for D3D12 and SPIR-V for Vulkan, in web builds to
//! SPIR-V and through naga into wgpu.

pub mod capture;
pub mod cb;
pub mod compute;
pub mod custom;
#[cfg(windows)]
pub mod d3d12;
#[cfg(not(target_os = "emscripten"))]
mod driver;
pub mod dxc;
pub mod dxil_reflect;
#[cfg(target_os = "emscripten")]
mod egl_web;
pub mod glsl;
pub mod gpu;
// Lighting bakes run in the editor and the CLI; wgpu types are not Send in web builds.
#[cfg(not(target_os = "emscripten"))]
pub mod gpu_bake;
pub mod passthrough;
pub mod precompile;
pub mod program;
pub mod raytracing;
pub mod renderer;
pub mod resources;
pub mod rhi;
pub mod shader;
pub mod shadergraph;
pub mod shaders;
pub mod sprites;
pub mod target;
mod tilemaps;
pub mod uniforms;
pub mod vfx;
#[cfg(not(target_os = "emscripten"))]
pub mod vulkan;
#[cfg(target_os = "emscripten")]
pub mod webgpu;
pub mod wgsl;

pub use capture::FrameEvent;
#[cfg(target_os = "emscripten")]
pub use gpu::Gpu;
pub use gpu::GraphicsApi;
pub use renderer::occlusion::OcclusionCounts;
pub use renderer::{
    DrawMode, PASS_NAMES, PendingReadBack, Renderer, RendererStats, StreamingStats, TextureStreaming, UiBatch, UiDraw,
    UiDrawData, UiGpuVertex, UiVertex, ViewParams, VirtualTextureStats, merge_ui_batches, set_passes_off,
};
pub use target::RenderTarget;
