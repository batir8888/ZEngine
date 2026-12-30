//! Concrete monomorphized `VulkanRenderer` compiled in parallel with sibling GPU backends.

#![cfg_attr(not(test), deny(clippy::unwrap_used))]

#[cfg(not(target_os = "emscripten"))]
zengine_render_own::define_backend_renderer!(VulkanRenderer, zengine_render_own::renderer::own_backend::Vulkan);
