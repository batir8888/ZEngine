//! Concrete monomorphized `WebGpuRenderer` compiled in parallel with sibling GPU backends.

#![cfg_attr(not(test), deny(clippy::unwrap_used))]

#[cfg(target_os = "emscripten")]
zengine_render_own::define_backend_renderer!(WebGpuRenderer, zengine_render_own::renderer::own_backend::WebGpu);
