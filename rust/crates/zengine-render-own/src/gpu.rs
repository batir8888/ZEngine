//! The graphics APIs the renderer runs on, and the project's Ray Tracing setting for the devices made.

use std::sync::atomic::{AtomicBool, Ordering};

/// Devices made from now on ask for ray queries (the project's Ray Tracing setting).
static RAY_TRACING: AtomicBool = AtomicBool::new(false);

/// Asks the devices made from now on for ray queries (inline ray tracing in compute shaders), on DX12 and Vulkan
/// adapters that have them.
pub fn request_ray_tracing(on: bool) {
    RAY_TRACING.store(on, Ordering::Relaxed);
}

/// Whether devices made from now on ask for ray queries ([`request_ray_tracing`]).
pub fn ray_tracing_requested() -> bool {
    RAY_TRACING.load(Ordering::Relaxed)
}

/// A graphics API the renderer runs on (the editor's Preferences list them in priority order).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum GraphicsApi {
    /// Direct3D 12 on the engine's own backend (Windows; backlog G-1).
    D3D12,
    Vulkan,
    /// WebGL 2 in web builds, on the engine's own backend: the fallback where the browser has no WebGPU.
    OpenGL,
    /// WebGPU in web builds, on the engine's own backend (backlog G-1).
    WebGpu,
}

const ALL_APIS: [GraphicsApi; 4] = [GraphicsApi::D3D12, GraphicsApi::Vulkan, GraphicsApi::OpenGL, GraphicsApi::WebGpu];

impl GraphicsApi {
    /// The APIs of this platform, in the default priority order.
    pub fn supported() -> Vec<GraphicsApi> {
        if cfg!(target_os = "emscripten") {
            vec![GraphicsApi::WebGpu, GraphicsApi::OpenGL] // WebGL 2 where the browser has no WebGPU
        } else if cfg!(windows) {
            // Both on the engine's own backends; Vulkan is the second choice (backlog G-1, stage 2).
            vec![GraphicsApi::D3D12, GraphicsApi::Vulkan]
        } else {
            vec![GraphicsApi::Vulkan]
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            GraphicsApi::D3D12 => "Direct3D 12",
            GraphicsApi::Vulkan => "Vulkan",
            GraphicsApi::OpenGL => "OpenGL",
            GraphicsApi::WebGpu => "WebGPU",
        }
    }

    /// The name in settings files.
    pub fn key(self) -> &'static str {
        match self {
            GraphicsApi::D3D12 => "d3d12",
            GraphicsApi::Vulkan => "vulkan",
            GraphicsApi::OpenGL => "opengl",
            GraphicsApi::WebGpu => "webgpu",
        }
    }

    /// Also `d3d12-own`, the name of the own backend in the lists saved while wgpu had `d3d12`.
    pub fn from_key(key: &str) -> Option<GraphicsApi> {
        let key = if key == "d3d12-own" { "d3d12" } else { key };
        ALL_APIS.into_iter().find(|g| g.key() == key)
    }
}
