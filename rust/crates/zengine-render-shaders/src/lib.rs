//! ZEngine shader frontend, shader graph, VFX graph, constant buffers, and GPU resource views.

#![cfg_attr(not(test), deny(clippy::unwrap_used))]

pub mod builtin_hlsl;
pub mod cb;
pub mod compute;
pub mod custom;
#[cfg(windows)]
pub use zengine_rhi::d3d12;
pub use zengine_rhi::dxc;
pub use zengine_rhi::dxil_reflect;
pub use zengine_rhi::glsl;
pub use zengine_rhi::passthrough;
pub mod program;
pub mod resources;
pub use zengine_rhi::rhi;
pub mod shader;
pub mod shader_analysis;
pub mod shadergraph;
pub mod shaders;
pub mod target;
pub mod vfx;
#[cfg(not(target_os = "emscripten"))]
pub use zengine_rhi::vulkan;
#[cfg(target_os = "emscripten")]
pub use zengine_rhi::webgl;
#[cfg(target_os = "emscripten")]
pub use zengine_rhi::webgpu;
pub use zengine_rhi::wgsl;

pub use target::RenderTarget;
