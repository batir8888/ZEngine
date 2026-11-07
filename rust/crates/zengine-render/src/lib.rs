//! ZEngine renderer on wgpu.
//!
//! Port of Renderer, Shader and ShaderGraph. HLSL stays the shader language: built-in shaders, `.shader`
//! assets and generated shader graph code go through DXC (HLSL -> SPIR-V) and naga into wgpu.

pub mod capture;
pub mod cb;
pub mod compute;
pub mod custom;
#[cfg(windows)]
pub mod d3d12;
pub mod dxc;
pub mod dxil_reflect;
#[cfg(target_os = "emscripten")]
mod egl_web;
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

pub use capture::FrameEvent;
pub use gpu::{Gpu, GraphicsApi};
pub use renderer::{
    DrawMode, Renderer, RendererStats, StreamingStats, TextureStreaming, UiBatch, UiDraw, UiDrawData, UiGpuVertex,
    UiVertex, ViewParams, VirtualTextureStats, merge_ui_batches,
};
pub use renderer::occlusion::OcclusionCounts;
pub use target::RenderTarget;
