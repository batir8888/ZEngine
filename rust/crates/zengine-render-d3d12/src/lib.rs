//! Concrete monomorphized `D3d12Renderer` compiled in parallel with sibling GPU backends.

#![cfg_attr(not(test), deny(clippy::unwrap_used))]

#[cfg(windows)]
zengine_render_own::define_backend_renderer!(D3d12Renderer, zengine_render_own::renderer::own_backend::D3d12);
