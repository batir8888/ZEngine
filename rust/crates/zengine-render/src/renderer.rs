//! Forward renderer facade: re-exports backend-neutral types from `zengine-render-core` and wraps the concrete
//! platform backends ([`Renderer`]) and dedicated render thread ([`RenderThread`]).

use zengine_render_core::renderer::passes_off;
pub use zengine_render_core::renderer::{
    Antialiasing, BUILTIN_BINDLESS_STAGES, BUILTIN_NATIVE_STAGES, BUILTIN_STAGES, CameraEvent, CommandBuffer,
    CompiledGraph, DoubleBufferedWorld, DrawMode, GpuMemoryBreakdown, LOCAL_SHADOW_SIZE, LOCAL_SHADOW_SLICES,
    PASS_NAMES, PassDecl, PassStage, RenderCommand, RenderGraph, RenderTargetId, RenderWorld, RendererStats,
    ResourceDecl, ResourceId, ResourceKind, SHADOW_CASCADES, SHADOW_SIZE, StreamingStats, TextureStreaming, UiBatch,
    UiDraw, UiDrawData, UiGpuVertex, UiVertex, UiView, ViewParams, VirtualTextureStats, command_buffer, graph,
    merge_ui_batches, occlusion, set_passes_off, ui_pipeline_key, world,
};
#[cfg(not(target_os = "emscripten"))]
pub use zengine_render_core::renderer::{
    cascade_kernels, culling_kernels, ddgi_kernel_source, fsr3_kernels, restir_kernel_source,
    rt_reflections_kernel_source,
};

mod backend;
pub mod thread;

#[cfg(not(target_os = "emscripten"))]
pub use backend::BACKEND_VAR;
pub use backend::{PendingReadBack, Renderer};
pub use thread::{CompletedShot, RenderFrameJob, RenderFrameResult, RenderThread, RenderViewJob};
