//! Platform graphics APIs and shader caches shared by the renderer and offline tools.
#![cfg_attr(not(test), deny(clippy::unwrap_used))]

#[cfg(windows)]
pub mod d3d12;
#[cfg(not(target_os = "emscripten"))]
mod driver;
pub mod dxc;
pub mod dxil_reflect;
pub mod glsl;
pub mod manifest;
pub mod passthrough;
pub mod program;
pub mod rhi;
#[cfg(not(target_os = "emscripten"))]
pub mod vulkan;
#[cfg(target_os = "emscripten")]
pub mod webgl;
#[cfg(target_os = "emscripten")]
pub mod webgpu;
pub mod wgsl;
