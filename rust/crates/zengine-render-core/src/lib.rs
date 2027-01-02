//! Backend-generic ZEngine renderer core (`State<B: RenderBackend>`) shared by parallel concrete backend crates.

#![cfg_attr(not(test), deny(clippy::unwrap_used))]

#[doc(hidden)]
pub mod backend_macro;
pub mod capture;
pub mod gpu;
#[cfg(all(test, windows))]
#[path = "../../zengine-render/tests/it/isolated.rs"]
mod isolated;
pub mod pipeline;
pub mod raytracing;
pub mod renderdoc;
pub mod renderer;
pub mod sprites;
mod tilemaps;

#[cfg(windows)]
pub use zengine_render_shaders::d3d12;
#[cfg(not(target_os = "emscripten"))]
pub use zengine_render_shaders::vulkan;
#[cfg(target_os = "emscripten")]
pub use zengine_render_shaders::webgl;
#[cfg(target_os = "emscripten")]
pub use zengine_render_shaders::webgpu;
pub use zengine_render_shaders::{
    builtin_hlsl, cb, compute, custom, dxc, dxil_reflect, glsl, passthrough, program, resources, rhi, shader,
    shader_analysis, shadergraph, shaders, target, vfx, wgsl,
};

pub use capture::FrameEvent;
pub use gpu::GraphicsApi;
pub use pipeline::{
    GeometryMode, LOCAL_SHADOW_RESOLUTIONS, NearGi, PipelineRendererKind, ReflectionMode, RenderConfig,
    RenderPipelineAsset, RendererFeature, RendererFeatureKind, SHADOW_RESOLUTIONS, ShadowMode, VolumetricQuality,
    clamp_resolution,
};
pub use target::RenderTarget;
