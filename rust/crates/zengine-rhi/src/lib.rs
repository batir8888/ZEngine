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
#[cfg(not(target_os = "emscripten"))]
mod ranges;
pub mod rhi;
#[cfg(not(target_os = "emscripten"))]
pub mod vulkan;
#[cfg(target_os = "emscripten")]
pub mod webgl;
#[cfg(target_os = "emscripten")]
pub mod webgpu;
pub mod wgsl;

/// Keep common GPU labels inline. An embedded NUL must not leave a debug region unbalanced.
#[cfg(not(target_os = "emscripten"))]
fn debug_label(name: &str) -> smallvec::SmallVec<[u8; 96]> {
    let mut bytes = smallvec::SmallVec::from_slice(name.split('\0').next().unwrap_or_default().as_bytes());
    bytes.push(0);
    bytes
}
