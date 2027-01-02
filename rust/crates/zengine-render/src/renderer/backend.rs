//! The renderer behind one face for every graphics backend (backlog G-1). Each method picks the backend's state;
//! the methods themselves are documented on the backends (`renderer/core`).
//!
//! Windows renders on the engine's own D3D12 or Vulkan backend, Linux on its own Vulkan, web builds on its own
//! WebGPU or WebGL 2 (one renderer built for each, `renderer/core`).
//! Parts the backends share move up here as plain data when the second backend needs them, as the UI pass shares
//! [`super::merge_ui_batches`] and the pipeline cache [`crate::program::RenderStates`].

use super::occlusion::OcclusionCounts;
use std::sync::Arc;
use zengine_assets::{AssetDatabase, Mesh, Texture};
use zengine_core::{ObjectId, log_info, log_warn};
use zengine_math::{Aabb, Color, Mat4, Vec3};
use zengine_scene::Scene;

use crate::capture::FrameEvent;
use crate::gpu::GraphicsApi;
use crate::resources::View;
use crate::rhi;
use crate::shaders::ShaderLibrary;
use crate::target::RenderTarget;

#[cfg(windows)]
type D3d12State = zengine_render_d3d12::D3d12Renderer;
#[cfg(not(target_os = "emscripten"))]
type VulkanState = zengine_render_vulkan::VulkanRenderer;
#[cfg(target_os = "emscripten")]
type WebGlState = zengine_render_webgl::WebGlRenderer;
#[cfg(target_os = "emscripten")]
type WebGpuState = zengine_render_webgpu::WebGpuRenderer;
use super::*;
use zengine_gi_data::rt::{ProbeStats, RtObject};

/// Pixels of a render target on their way to memory ([`Renderer::readback_rgba_start`]), of `width` x `height`.
pub struct PendingReadBack {
    inner: Option<Pending>,
    pub width: u32,
    pub height: u32,
}

enum Pending {
    #[cfg(not(target_os = "emscripten"))]
    Ready(Option<Vec<u8>>),
    #[cfg(target_os = "emscripten")]
    WebGpu(crate::webgpu::PendingReadBack),
    #[cfg(target_os = "emscripten")]
    WebGl(crate::webgl::PendingReadBack),
}

pub struct Renderer {
    backend: Backend,
}

enum Backend {
    #[cfg(windows)]
    D3d12(D3d12State),
    /// The same renderer on the engine's own Vulkan backend (backlog G-1, stage 2): asked for by
    /// [`BACKEND_VAR`] while it is brought up.
    #[cfg(not(target_os = "emscripten"))]
    Vulkan(VulkanState),
    /// WebGPU backend (web builds; [`Backend::WebGl`] is the WebGL 2 fallback).
    #[cfg(target_os = "emscripten")]
    WebGpu(WebGpuState),
    /// The same renderer on the engine's own WebGL 2 backend (web builds where the page gets no WebGPU device).
    #[cfg(target_os = "emscripten")]
    WebGl(WebGlState),
}

/// `ZENGINE_BACKEND=vulkan` runs the renderer on the engine's own Vulkan backend instead of the platform's API
/// (`ZENGINE_VULKAN_DEBUG=1` adds the validation layer).
#[cfg(not(target_os = "emscripten"))]
pub const BACKEND_VAR: &str = "ZENGINE_BACKEND";

#[cfg(not(target_os = "emscripten"))]
fn own_vulkan_asked() -> bool {
    std::env::var(BACKEND_VAR).is_ok_and(|v| v.eq_ignore_ascii_case("vulkan"))
}

#[cfg(not(target_os = "emscripten"))]
pub(crate) fn vulkan_debug() -> bool {
    std::env::var_os("ZENGINE_VULKAN_DEBUG").is_some_and(|v| v == "1")
        || zengine_platform::profiler::diag_switches().vulkan_validation
}

/// Whether `ZENGINE_D3D12_DEBUG=1` or Project Settings requests the D3D12 debug layer.
#[cfg(windows)]
pub(crate) fn d3d12_debug() -> bool {
    std::env::var_os("ZENGINE_D3D12_DEBUG").is_some_and(|v| v == "1")
        || zengine_platform::profiler::diag_switches().d3d12_debug
}

impl Renderer {
    /// A renderer without a window on the platform's backend (`ZENGINE_D3D12_DEBUG=1` adds the debug layer to the
    /// engine's own D3D12 one).
    pub fn headless() -> Result<Renderer, String> {
        #[cfg(not(target_os = "emscripten"))]
        {
            Self::headless_for(&[])
        }
        #[cfg(target_os = "emscripten")]
        {
            Err("A browser has no renderer without a window".to_owned())
        }
    }

    /// A renderer without a window on the first API of `order` that works, as [`Renderer::for_window`] picks them
    /// (players and editors with `--headless`).
    pub fn headless_for(order: &[GraphicsApi]) -> Result<Renderer, String> {
        #[cfg(not(target_os = "emscripten"))]
        {
            Self::first_own(order, |api| match api {
                GraphicsApi::Vulkan => Self::own_vulkan(VulkanState::headless(vulkan_debug())),
                #[cfg(windows)]
                GraphicsApi::D3D12 => Self::own_d3d12_chosen(|| D3d12State::headless(d3d12_debug())),
                other => Err(format!("{} is not an API of this platform", other.name())),
            })
        }
        #[cfg(target_os = "emscripten")]
        {
            _ = order;
            Self::headless()
        }
    }

    /// A renderer without a window on the engine's own D3D12 backend; `debug`: with the D3D12 debug layer.
    #[cfg(windows)]
    pub fn headless_d3d12(debug: bool) -> Result<Renderer, String> {
        Ok(Renderer { backend: Backend::D3d12(D3d12State::headless(debug)?) })
    }

    /// A renderer without a window on the engine's own Vulkan backend; `debug`: with the validation layer.
    #[cfg(not(target_os = "emscripten"))]
    pub fn headless_vulkan(debug: bool) -> Result<Renderer, String> {
        Self::own_vulkan(VulkanState::headless(debug))
    }

    /// The renderer of the first of the engine's own APIs in `order` that opens (empty: the platform's order);
    /// [`BACKEND_VAR`] puts Vulkan first.
    #[cfg(not(target_os = "emscripten"))]
    fn first_own(
        order: &[GraphicsApi],
        open: impl Fn(GraphicsApi) -> Result<Renderer, String>,
    ) -> Result<Renderer, String> {
        let mut order: Vec<GraphicsApi> =
            order.iter().copied().filter(|g| GraphicsApi::supported().contains(g)).collect();
        if order.is_empty() {
            order = GraphicsApi::supported();
        }
        if own_vulkan_asked() {
            order.retain(|g| *g != GraphicsApi::Vulkan);
            order.insert(0, GraphicsApi::Vulkan);
        }
        let mut errors = Vec::new();
        for (i, api) in order.iter().enumerate() {
            match open(*api) {
                Ok(r) => return Ok(r),
                Err(e) => {
                    if let Some(next) = order.get(i + 1) {
                        log_warn!("{}: {e}; trying {}", api.name(), next.name());
                    }
                    errors.push(format!("{}: {e}", api.name()));
                }
            }
        }
        Err(match errors.len() {
            1 => errors.remove(0).split_once(": ").map(|(_, e)| e.to_owned()).unwrap_or_default(),
            _ => format!("No graphics API works ({})", errors.join("; ")),
        })
    }

    /// The renderer of an opened Vulkan state. Its shaders are the SPIR-V of a build with the listings of its DXIL,
    /// or DXC's.
    #[cfg(not(target_os = "emscripten"))]
    fn own_vulkan(state: Result<VulkanState, String>) -> Result<Renderer, String> {
        if !crate::program::shipped_has_spirv() && !crate::dxc::found() {
            return Err("Vulkan has no shaders: the build carries none and DXC was not found \
                        (scripts/fetch-dxc.ps1 fetches it, ZENGINE_DXC names another)"
                .to_owned());
        }
        let state = state?;
        log_info!("GPU: {}", state.description());
        Ok(Renderer { backend: Backend::Vulkan(state) })
    }

    /// Whether this renderer runs on the engine's own Vulkan backend.
    pub fn is_vulkan(&self) -> bool {
        match &self.backend {
            #[cfg(not(target_os = "emscripten"))]
            Backend::Vulkan(_) => true,
            #[cfg(target_os = "emscripten")]
            Backend::WebGpu(_) => false,
            #[cfg(target_os = "emscripten")]
            Backend::WebGl(_) => false,
            #[allow(unreachable_patterns)]
            _ => false,
        }
    }

    /// Whether this renderer runs on the engine's own D3D12 backend.
    pub fn is_d3d12(&self) -> bool {
        match &self.backend {
            #[cfg(windows)]
            Backend::D3d12(_) => true,
            #[cfg(not(target_os = "emscripten"))]
            Backend::Vulkan(_) => false,
            #[cfg(target_os = "emscripten")]
            Backend::WebGpu(_) => false,
            #[cfg(target_os = "emscripten")]
            Backend::WebGl(_) => false,
        }
    }

    /// The graphics API and adapter, for the user.
    pub fn description(&self) -> String {
        match &self.backend {
            #[cfg(windows)]
            Backend::D3d12(d) => d.description(),
            #[cfg(not(target_os = "emscripten"))]
            Backend::Vulkan(d) => d.description(),
            #[cfg(target_os = "emscripten")]
            Backend::WebGpu(d) => d.description(),
            #[cfg(target_os = "emscripten")]
            Backend::WebGl(d) => d.description(),
        }
    }

    /// How long the GPU worked on the presented frames it finished since the last call, in milliseconds, and their
    /// number; `None` when none finished or on backends without GPU timing (WebGL 2).
    pub fn take_gpu_time(&self) -> Option<(f32, u32)> {
        match &self.backend {
            #[cfg(windows)]
            Backend::D3d12(d) => d.take_gpu_time(),
            #[cfg(not(target_os = "emscripten"))]
            Backend::Vulkan(d) => d.take_gpu_time(),
            #[cfg(target_os = "emscripten")]
            Backend::WebGpu(d) => d.take_gpu_time(),
            #[cfg(target_os = "emscripten")]
            Backend::WebGl(d) => d.take_gpu_time(),
        }
    }

    /// Whether compute kernels run: everywhere but on WebGL 2.
    pub fn compute_shaders(&self) -> bool {
        #[cfg(target_os = "emscripten")]
        return !matches!(self.backend, Backend::WebGl(_));
        #[cfg(not(target_os = "emscripten"))]
        true
    }

    /// Whether scripts can trace rays (ray queries).
    pub fn ray_tracing(&self) -> bool {
        match &self.backend {
            #[cfg(windows)]
            Backend::D3d12(d) => d.ray_tracing(),
            #[cfg(not(target_os = "emscripten"))]
            Backend::Vulkan(d) => d.ray_tracing(),
            #[cfg(target_os = "emscripten")]
            Backend::WebGpu(d) => d.ray_tracing(),
            #[cfg(target_os = "emscripten")]
            Backend::WebGl(d) => d.ray_tracing(),
        }
    }

    /// The debug layer's messages so far (empty without the layer).
    pub fn debug_messages(&self) -> Vec<String> {
        match &self.backend {
            #[cfg(windows)]
            Backend::D3d12(d) => d.debug_messages(),
            #[cfg(not(target_os = "emscripten"))]
            Backend::Vulkan(d) => d.debug_messages(),
            #[cfg(target_os = "emscripten")]
            Backend::WebGpu(d) => d.debug_messages(),
            #[cfg(target_os = "emscripten")]
            Backend::WebGl(d) => d.debug_messages(),
        }
    }

    pub fn has_gpu_mesh(&self, mesh: &Arc<Mesh>) -> bool {
        match &self.backend {
            #[cfg(windows)]
            Backend::D3d12(d) => d.has_gpu_mesh(mesh),
            #[cfg(not(target_os = "emscripten"))]
            Backend::Vulkan(d) => d.has_gpu_mesh(mesh),
            #[cfg(target_os = "emscripten")]
            Backend::WebGpu(d) => d.has_gpu_mesh(mesh),
            #[cfg(target_os = "emscripten")]
            Backend::WebGl(d) => d.has_gpu_mesh(mesh),
        }
    }

    pub fn has_gpu_texture(&self, texture: &Arc<Texture>) -> bool {
        match &self.backend {
            #[cfg(windows)]
            Backend::D3d12(d) => d.has_gpu_texture(texture),
            #[cfg(not(target_os = "emscripten"))]
            Backend::Vulkan(d) => d.has_gpu_texture(texture),
            #[cfg(target_os = "emscripten")]
            Backend::WebGpu(d) => d.has_gpu_texture(texture),
            #[cfg(target_os = "emscripten")]
            Backend::WebGl(d) => d.has_gpu_texture(texture),
        }
    }

    pub fn stats(&self) -> &RendererStats {
        match &self.backend {
            #[cfg(windows)]
            Backend::D3d12(d) => d.stats(),
            #[cfg(not(target_os = "emscripten"))]
            Backend::Vulkan(d) => d.stats(),
            #[cfg(target_os = "emscripten")]
            Backend::WebGpu(d) => d.stats(),
            #[cfg(target_os = "emscripten")]
            Backend::WebGl(d) => d.stats(),
        }
    }

    pub fn restore_stats(&mut self, s: RendererStats) {
        match &mut self.backend {
            #[cfg(windows)]
            Backend::D3d12(d) => d.restore_stats(s),
            #[cfg(not(target_os = "emscripten"))]
            Backend::Vulkan(d) => d.restore_stats(s),
            #[cfg(target_os = "emscripten")]
            Backend::WebGpu(d) => d.restore_stats(s),
            #[cfg(target_os = "emscripten")]
            Backend::WebGl(d) => d.restore_stats(s),
        }
    }

    pub fn create_render_target(&self, width: u32, height: u32) -> RenderTarget {
        match &self.backend {
            #[cfg(windows)]
            Backend::D3d12(d) => d.create_render_target(width, height),
            #[cfg(not(target_os = "emscripten"))]
            Backend::Vulkan(d) => d.create_render_target(width, height),
            #[cfg(target_os = "emscripten")]
            Backend::WebGpu(d) => d.create_render_target(width, height),
            #[cfg(target_os = "emscripten")]
            Backend::WebGl(d) => d.create_render_target(width, height),
        }
    }

    /// Starts reading the pixels of `rt` back ([`Renderer::readback_rgba`] waits for the GPU, which a browser cannot):
    /// [`Renderer::readback_rgba_take`] has them, at once on the desktop and frames later in a browser.
    pub fn readback_rgba_start(&self, rt: &RenderTarget) -> PendingReadBack {
        let inner = match &self.backend {
            #[cfg(target_os = "emscripten")]
            Backend::WebGpu(d) => d.readback_rgba_start(rt).map(Pending::WebGpu),
            #[cfg(target_os = "emscripten")]
            Backend::WebGl(d) => d.readback_rgba_start(rt).map(Pending::WebGl),
            #[cfg(not(target_os = "emscripten"))]
            _ => Some(Pending::Ready(self.readback_rgba(rt))),
        };
        PendingReadBack { inner, width: rt.width, height: rt.height }
    }

    /// The pixels of a [`Renderer::readback_rgba_start`] once they are read: `Some(None)` when reading failed.
    pub fn readback_rgba_take(&self, r: &mut PendingReadBack) -> Option<Option<Vec<u8>>> {
        match (&self.backend, &mut r.inner) {
            (_, None) => Some(None),
            #[cfg(not(target_os = "emscripten"))]
            (_, Some(Pending::Ready(px))) => Some(px.take()),
            #[cfg(target_os = "emscripten")]
            (Backend::WebGpu(d), Some(Pending::WebGpu(p))) => d.readback_rgba_take(p),
            #[cfg(target_os = "emscripten")]
            (Backend::WebGl(d), Some(Pending::WebGl(p))) => d.readback_rgba_take(p),
            #[cfg(target_os = "emscripten")]
            _ => Some(None),
        }
    }

    pub fn readback_rgba(&self, rt: &RenderTarget) -> Option<Vec<u8>> {
        match &self.backend {
            #[cfg(windows)]
            Backend::D3d12(d) => d.readback_rgba(rt),
            #[cfg(not(target_os = "emscripten"))]
            Backend::Vulkan(d) => d.readback_rgba(rt),
            #[cfg(target_os = "emscripten")]
            Backend::WebGpu(d) => d.readback_rgba(rt),
            #[cfg(target_os = "emscripten")]
            Backend::WebGl(d) => d.readback_rgba(rt),
        }
    }

    pub fn resize_render_target(&self, rt: &mut RenderTarget, width: u32, height: u32) {
        match &self.backend {
            #[cfg(windows)]
            Backend::D3d12(d) => d.resize_render_target(rt, width, height),
            #[cfg(not(target_os = "emscripten"))]
            Backend::Vulkan(d) => d.resize_render_target(rt, width, height),
            #[cfg(target_os = "emscripten")]
            Backend::WebGpu(d) => d.resize_render_target(rt, width, height),
            #[cfg(target_os = "emscripten")]
            Backend::WebGl(d) => d.resize_render_target(rt, width, height),
        }
    }

    /// A renderer presenting to `window`, on the first API of `order` that works. Windows has the engine's own
    /// Direct3D 12 and, second by default, its own Vulkan; a browser WebGPU and then WebGL 2.
    pub fn for_window(order: &[GraphicsApi], window: &zengine_platform::Window) -> Result<Renderer, String> {
        #[cfg(not(target_os = "emscripten"))]
        {
            Self::first_own(order, |api| match api {
                GraphicsApi::Vulkan => Self::own_vulkan(VulkanState::for_window(window, vulkan_debug())),
                #[cfg(windows)]
                GraphicsApi::D3D12 => Self::own_d3d12_chosen(|| D3d12State::for_window(window, d3d12_debug())),
                other => Err(format!("{} is not an API of this platform", other.name())),
            })
        }
        #[cfg(target_os = "emscripten")]
        {
            // WebGPU first where the page got a device, WebGL 2 after it.
            let order = if order.is_empty() { GraphicsApi::supported() } else { order.to_vec() };
            Self::first_working(&order, |api| match api {
                GraphicsApi::WebGpu => {
                    let state = WebGpuState::for_window(window, false)?;
                    log_info!("GPU: {}", state.description());
                    Ok(Renderer { backend: Backend::WebGpu(state) })
                }
                _ => {
                    let state = WebGlState::for_window(window, false)?;
                    log_info!("GPU: {}", state.description());
                    Ok(Renderer { backend: Backend::WebGl(state) })
                }
            })
        }
    }

    /// The renderer of the first API of `order` that `open` opens.
    #[cfg(target_os = "emscripten")]
    fn first_working(
        order: &[GraphicsApi],
        open: impl Fn(GraphicsApi) -> Result<Renderer, String>,
    ) -> Result<Renderer, String> {
        let mut errors = Vec::new();
        for (i, api) in order.iter().enumerate() {
            match open(*api) {
                Ok(r) => return Ok(r),
                Err(e) => {
                    if let Some(next) = order.get(i + 1) {
                        log_warn!("{}: {e}; trying {}", api.name(), next.name());
                    }
                    errors.push(format!("{}: {e}", api.name()));
                }
            }
        }
        Err(format!("No graphics API works ({})", errors.join("; ")))
    }

    #[cfg(windows)]
    fn own_d3d12_chosen(open: impl FnOnce() -> Result<D3d12State, String>) -> Result<Renderer, String> {
        if std::env::var_os("WGPU_BACKEND").is_some() {
            log_warn!("WGPU_BACKEND is ignored: Windows renders on the engine's own Direct3D 12");
        }
        if !crate::program::shipped_has_dxil() && !crate::dxc::found() {
            return Err("Direct3D 12 has no shaders: the build carries no DXIL and DXC was not found \
                        (scripts\\fetch-dxc.ps1 fetches it, ZENGINE_DXC names another)"
                .to_owned());
        }
        let state = open()?;
        log_info!("GPU: {}", state.description());
        Ok(Renderer { backend: Backend::D3d12(state) })
    }

    pub fn backbuffer(&mut self) -> &mut RenderTarget {
        match &mut self.backend {
            #[cfg(windows)]
            Backend::D3d12(d) => d.backbuffer(),
            #[cfg(not(target_os = "emscripten"))]
            Backend::Vulkan(d) => d.backbuffer(),
            #[cfg(target_os = "emscripten")]
            Backend::WebGpu(d) => d.backbuffer(),
            #[cfg(target_os = "emscripten")]
            Backend::WebGl(d) => d.backbuffer(),
        }
    }

    pub fn resize_backbuffer(&mut self, width: u32, height: u32) {
        match &mut self.backend {
            #[cfg(windows)]
            Backend::D3d12(d) => d.resize_backbuffer(width, height),
            #[cfg(not(target_os = "emscripten"))]
            Backend::Vulkan(d) => d.resize_backbuffer(width, height),
            #[cfg(target_os = "emscripten")]
            Backend::WebGpu(d) => d.resize_backbuffer(width, height),
            #[cfg(target_os = "emscripten")]
            Backend::WebGl(d) => d.resize_backbuffer(width, height),
        }
    }

    pub fn begin_backbuffer(&mut self, rgba: [f32; 4]) {
        match &mut self.backend {
            #[cfg(windows)]
            Backend::D3d12(d) => d.begin_backbuffer(rgba),
            #[cfg(not(target_os = "emscripten"))]
            Backend::Vulkan(d) => d.begin_backbuffer(rgba),
            #[cfg(target_os = "emscripten")]
            Backend::WebGpu(d) => d.begin_backbuffer(rgba),
            #[cfg(target_os = "emscripten")]
            Backend::WebGl(d) => d.begin_backbuffer(rgba),
        }
    }

    pub fn present(&mut self, vsync: bool) {
        match &mut self.backend {
            #[cfg(windows)]
            Backend::D3d12(d) => d.present(vsync),
            #[cfg(not(target_os = "emscripten"))]
            Backend::Vulkan(d) => d.present(vsync),
            #[cfg(target_os = "emscripten")]
            Backend::WebGpu(d) => d.present(vsync),
            #[cfg(target_os = "emscripten")]
            Backend::WebGl(d) => d.present(vsync),
        }
    }

    pub fn show_backbuffer(&mut self, target: &View, format: rhi::Format, cw: u32, ch: u32) {
        match &mut self.backend {
            #[cfg(windows)]
            Backend::D3d12(d) => d.show_backbuffer(target, format, cw, ch),
            #[cfg(not(target_os = "emscripten"))]
            Backend::Vulkan(d) => d.show_backbuffer(target, format, cw, ch),
            #[cfg(target_os = "emscripten")]
            Backend::WebGpu(d) => d.show_backbuffer(target, format, cw, ch),
            #[cfg(target_os = "emscripten")]
            Backend::WebGl(d) => d.show_backbuffer(target, format, cw, ch),
        }
    }

    pub fn render_to_texture(
        &mut self,
        db: &mut AssetDatabase,
        scene: &mut Scene,
        vp: &ViewParams<'_>,
        tex: &Arc<Texture>,
    ) {
        match &mut self.backend {
            #[cfg(windows)]
            Backend::D3d12(d) => d.render_to_texture(db, scene, vp, tex),
            #[cfg(not(target_os = "emscripten"))]
            Backend::Vulkan(d) => d.render_to_texture(db, scene, vp, tex),
            #[cfg(target_os = "emscripten")]
            Backend::WebGpu(d) => d.render_to_texture(db, scene, vp, tex),
            #[cfg(target_os = "emscripten")]
            Backend::WebGl(d) => d.render_to_texture(db, scene, vp, tex),
        }
    }

    pub fn render_texture_target(&mut self, tex: &Arc<Texture>) -> Option<&mut RenderTarget> {
        match &mut self.backend {
            #[cfg(windows)]
            Backend::D3d12(d) => d.render_texture_target(tex),
            #[cfg(not(target_os = "emscripten"))]
            Backend::Vulkan(d) => d.render_texture_target(tex),
            #[cfg(target_os = "emscripten")]
            Backend::WebGpu(d) => d.render_texture_target(tex),
            #[cfg(target_os = "emscripten")]
            Backend::WebGl(d) => d.render_texture_target(tex),
        }
    }

    pub fn texture_view(&mut self, tex: &Arc<Texture>) -> Option<View> {
        match &mut self.backend {
            #[cfg(windows)]
            Backend::D3d12(d) => d.texture_view(tex),
            #[cfg(not(target_os = "emscripten"))]
            Backend::Vulkan(d) => d.texture_view(tex),
            #[cfg(target_os = "emscripten")]
            Backend::WebGpu(d) => d.texture_view(tex),
            #[cfg(target_os = "emscripten")]
            Backend::WebGl(d) => d.texture_view(tex),
        }
    }

    pub fn is_capturing(&self) -> bool {
        match &self.backend {
            #[cfg(windows)]
            Backend::D3d12(d) => d.is_capturing(),
            #[cfg(not(target_os = "emscripten"))]
            Backend::Vulkan(d) => d.is_capturing(),
            #[cfg(target_os = "emscripten")]
            Backend::WebGpu(d) => d.is_capturing(),
            #[cfg(target_os = "emscripten")]
            Backend::WebGl(d) => d.is_capturing(),
        }
    }

    pub fn set_frame_capture(&mut self, on: bool, limit: i32) {
        match &mut self.backend {
            #[cfg(windows)]
            Backend::D3d12(d) => d.set_frame_capture(on, limit),
            #[cfg(not(target_os = "emscripten"))]
            Backend::Vulkan(d) => d.set_frame_capture(on, limit),
            #[cfg(target_os = "emscripten")]
            Backend::WebGpu(d) => d.set_frame_capture(on, limit),
            #[cfg(target_os = "emscripten")]
            Backend::WebGl(d) => d.set_frame_capture(on, limit),
        }
    }

    pub fn frame_events(&self) -> &[FrameEvent] {
        match &self.backend {
            #[cfg(windows)]
            Backend::D3d12(d) => d.frame_events(),
            #[cfg(not(target_os = "emscripten"))]
            Backend::Vulkan(d) => d.frame_events(),
            #[cfg(target_os = "emscripten")]
            Backend::WebGpu(d) => d.frame_events(),
            #[cfg(target_os = "emscripten")]
            Backend::WebGl(d) => d.frame_events(),
        }
    }

    pub fn gpu_timing_available(&self) -> bool {
        match &self.backend {
            #[cfg(windows)]
            Backend::D3d12(d) => d.gpu_timing_available(),
            #[cfg(not(target_os = "emscripten"))]
            Backend::Vulkan(d) => d.gpu_timing_available(),
            #[cfg(target_os = "emscripten")]
            Backend::WebGpu(d) => d.gpu_timing_available(),
            #[cfg(target_os = "emscripten")]
            Backend::WebGl(d) => d.gpu_timing_available(),
        }
    }

    pub fn gpu_pass_parts_timed(&self) -> bool {
        match &self.backend {
            #[cfg(windows)]
            Backend::D3d12(d) => d.gpu_pass_parts_timed(),
            #[cfg(not(target_os = "emscripten"))]
            Backend::Vulkan(d) => d.gpu_pass_parts_timed(),
            #[cfg(target_os = "emscripten")]
            Backend::WebGpu(d) => d.gpu_pass_parts_timed(),
            #[cfg(target_os = "emscripten")]
            Backend::WebGl(d) => d.gpu_pass_parts_timed(),
        }
    }

    pub fn collect_gpu_timings(&mut self, wait: bool) -> Vec<(&'static str, f64)> {
        match &mut self.backend {
            #[cfg(windows)]
            Backend::D3d12(d) => d.collect_gpu_timings(wait),
            #[cfg(not(target_os = "emscripten"))]
            Backend::Vulkan(d) => d.collect_gpu_timings(wait),
            #[cfg(target_os = "emscripten")]
            Backend::WebGpu(d) => d.collect_gpu_timings(wait),
            #[cfg(target_os = "emscripten")]
            Backend::WebGl(d) => d.collect_gpu_timings(wait),
        }
    }

    pub fn draw_line(&mut self, a: Vec3, b: Vec3, c: Color, depth_test: bool) {
        match &mut self.backend {
            #[cfg(windows)]
            Backend::D3d12(d) => d.draw_line(a, b, c, depth_test),
            #[cfg(not(target_os = "emscripten"))]
            Backend::Vulkan(d) => d.draw_line(a, b, c, depth_test),
            #[cfg(target_os = "emscripten")]
            Backend::WebGpu(d) => d.draw_line(a, b, c, depth_test),
            #[cfg(target_os = "emscripten")]
            Backend::WebGl(d) => d.draw_line(a, b, c, depth_test),
        }
    }

    pub fn draw_box(&mut self, b: &Aabb, c: Color, depth_test: bool) {
        match &mut self.backend {
            #[cfg(windows)]
            Backend::D3d12(d) => d.draw_box(b, c, depth_test),
            #[cfg(not(target_os = "emscripten"))]
            Backend::Vulkan(d) => d.draw_box(b, c, depth_test),
            #[cfg(target_os = "emscripten")]
            Backend::WebGpu(d) => d.draw_box(b, c, depth_test),
            #[cfg(target_os = "emscripten")]
            Backend::WebGl(d) => d.draw_box(b, c, depth_test),
        }
    }

    pub fn draw_oriented_box(&mut self, world: &Mat4, center: Vec3, ext: Vec3, c: Color, depth_test: bool) {
        match &mut self.backend {
            #[cfg(windows)]
            Backend::D3d12(d) => d.draw_oriented_box(world, center, ext, c, depth_test),
            #[cfg(not(target_os = "emscripten"))]
            Backend::Vulkan(d) => d.draw_oriented_box(world, center, ext, c, depth_test),
            #[cfg(target_os = "emscripten")]
            Backend::WebGpu(d) => d.draw_oriented_box(world, center, ext, c, depth_test),
            #[cfg(target_os = "emscripten")]
            Backend::WebGl(d) => d.draw_oriented_box(world, center, ext, c, depth_test),
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn draw_circle(&mut self, center: Vec3, u: Vec3, v: Vec3, r: f32, c: Color, depth_test: bool, segments: u32) {
        match &mut self.backend {
            #[cfg(windows)]
            Backend::D3d12(d) => d.draw_circle(center, u, v, r, c, depth_test, segments),
            #[cfg(not(target_os = "emscripten"))]
            Backend::Vulkan(d) => d.draw_circle(center, u, v, r, c, depth_test, segments),
            #[cfg(target_os = "emscripten")]
            Backend::WebGpu(d) => d.draw_circle(center, u, v, r, c, depth_test, segments),
            #[cfg(target_os = "emscripten")]
            Backend::WebGl(d) => d.draw_circle(center, u, v, r, c, depth_test, segments),
        }
    }

    pub fn draw_arrow_head(&mut self, tip: Vec3, dir: Vec3, length: f32, radius: f32, c: Color, depth_test: bool) {
        match &mut self.backend {
            #[cfg(windows)]
            Backend::D3d12(d) => d.draw_arrow_head(tip, dir, length, radius, c, depth_test),
            #[cfg(not(target_os = "emscripten"))]
            Backend::Vulkan(d) => d.draw_arrow_head(tip, dir, length, radius, c, depth_test),
            #[cfg(target_os = "emscripten")]
            Backend::WebGpu(d) => d.draw_arrow_head(tip, dir, length, radius, c, depth_test),
            #[cfg(target_os = "emscripten")]
            Backend::WebGl(d) => d.draw_arrow_head(tip, dir, length, radius, c, depth_test),
        }
    }

    pub fn stash_lines(&mut self) {
        match &mut self.backend {
            #[cfg(windows)]
            Backend::D3d12(d) => d.stash_lines(),
            #[cfg(not(target_os = "emscripten"))]
            Backend::Vulkan(d) => d.stash_lines(),
            #[cfg(target_os = "emscripten")]
            Backend::WebGpu(d) => d.stash_lines(),
            #[cfg(target_os = "emscripten")]
            Backend::WebGl(d) => d.stash_lines(),
        }
    }

    pub fn restore_lines(&mut self) {
        match &mut self.backend {
            #[cfg(windows)]
            Backend::D3d12(d) => d.restore_lines(),
            #[cfg(not(target_os = "emscripten"))]
            Backend::Vulkan(d) => d.restore_lines(),
            #[cfg(target_os = "emscripten")]
            Backend::WebGpu(d) => d.restore_lines(),
            #[cfg(target_os = "emscripten")]
            Backend::WebGl(d) => d.restore_lines(),
        }
    }

    pub fn clear_lines(&mut self) {
        match &mut self.backend {
            #[cfg(windows)]
            Backend::D3d12(d) => d.clear_lines(),
            #[cfg(not(target_os = "emscripten"))]
            Backend::Vulkan(d) => d.clear_lines(),
            #[cfg(target_os = "emscripten")]
            Backend::WebGpu(d) => d.clear_lines(),
            #[cfg(target_os = "emscripten")]
            Backend::WebGl(d) => d.clear_lines(),
        }
    }

    pub fn queued_line_count(&self) -> usize {
        match &self.backend {
            #[cfg(windows)]
            Backend::D3d12(d) => d.queued_line_count(),
            #[cfg(not(target_os = "emscripten"))]
            Backend::Vulkan(d) => d.queued_line_count(),
            #[cfg(target_os = "emscripten")]
            Backend::WebGpu(d) => d.queued_line_count(),
            #[cfg(target_os = "emscripten")]
            Backend::WebGl(d) => d.queued_line_count(),
        }
    }

    pub fn render_scene(
        &mut self,
        db: &mut AssetDatabase,
        scene: &mut Scene,
        vp: &ViewParams<'_>,
        rt: &mut RenderTarget,
    ) {
        let off = passes_off::view(vp);
        let vp = off.as_ref().unwrap_or(vp);
        match &mut self.backend {
            #[cfg(windows)]
            Backend::D3d12(d) => d.render_scene(db, scene, vp, rt),
            #[cfg(not(target_os = "emscripten"))]
            Backend::Vulkan(d) => d.render_scene(db, scene, vp, rt),
            #[cfg(target_os = "emscripten")]
            Backend::WebGpu(d) => d.render_scene(db, scene, vp, rt),
            #[cfg(target_os = "emscripten")]
            Backend::WebGl(d) => d.render_scene(db, scene, vp, rt),
        }
    }

    pub fn prepare_extracted_scene(
        &mut self,
        db: &mut AssetDatabase,
        scene: &mut Scene,
        world: super::world::RenderWorld,
        vp: &ViewParams<'_>,
        temporal: bool,
    ) -> super::world::RenderWorld {
        let off = passes_off::view(vp);
        let vp = off.as_ref().unwrap_or(vp);
        match &mut self.backend {
            #[cfg(windows)]
            Backend::D3d12(d) => d.prepare_extracted_scene(db, scene, world, vp, temporal),
            #[cfg(not(target_os = "emscripten"))]
            Backend::Vulkan(d) => d.prepare_extracted_scene(db, scene, world, vp, temporal),
            #[cfg(target_os = "emscripten")]
            Backend::WebGpu(d) => d.prepare_extracted_scene(db, scene, world, vp, temporal),
            #[cfg(target_os = "emscripten")]
            Backend::WebGl(d) => d.prepare_extracted_scene(db, scene, world, vp, temporal),
        }
    }

    pub fn render_prepared_view(
        &mut self,
        db: &mut AssetDatabase,
        vp: &ViewParams<'_>,
        rt: &mut RenderTarget,
    ) -> Vec<(ObjectId, f32, i32)> {
        let off = passes_off::view(vp);
        let vp = off.as_ref().unwrap_or(vp);
        match &mut self.backend {
            #[cfg(windows)]
            Backend::D3d12(d) => d.render_prepared_view(db, vp, rt),
            #[cfg(not(target_os = "emscripten"))]
            Backend::Vulkan(d) => d.render_prepared_view(db, vp, rt),
            #[cfg(target_os = "emscripten")]
            Backend::WebGpu(d) => d.render_prepared_view(db, vp, rt),
            #[cfg(target_os = "emscripten")]
            Backend::WebGl(d) => d.render_prepared_view(db, vp, rt),
        }
    }

    pub fn render_prepared_to_texture(
        &mut self,
        db: &mut AssetDatabase,
        vp: &ViewParams<'_>,
        tex: &Arc<Texture>,
    ) -> Vec<(ObjectId, f32, i32)> {
        let off = passes_off::view(vp);
        let vp = off.as_ref().unwrap_or(vp);
        match &mut self.backend {
            #[cfg(windows)]
            Backend::D3d12(d) => d.render_prepared_to_texture(db, vp, tex),
            #[cfg(not(target_os = "emscripten"))]
            Backend::Vulkan(d) => d.render_prepared_to_texture(db, vp, tex),
            #[cfg(target_os = "emscripten")]
            Backend::WebGpu(d) => d.render_prepared_to_texture(db, vp, tex),
            #[cfg(target_os = "emscripten")]
            Backend::WebGl(d) => d.render_prepared_to_texture(db, vp, tex),
        }
    }

    pub fn shaders(&mut self) -> &mut ShaderLibrary {
        match &mut self.backend {
            #[cfg(windows)]
            Backend::D3d12(d) => d.shaders(),
            #[cfg(not(target_os = "emscripten"))]
            Backend::Vulkan(d) => d.shaders(),
            #[cfg(target_os = "emscripten")]
            Backend::WebGpu(d) => d.shaders(),
            #[cfg(target_os = "emscripten")]
            Backend::WebGl(d) => d.shaders(),
        }
    }

    pub fn shader_error(&self, project_path: &str) -> &str {
        match &self.backend {
            #[cfg(windows)]
            Backend::D3d12(d) => d.shader_error(project_path),
            #[cfg(not(target_os = "emscripten"))]
            Backend::Vulkan(d) => d.shader_error(project_path),
            #[cfg(target_os = "emscripten")]
            Backend::WebGpu(d) => d.shader_error(project_path),
            #[cfg(target_os = "emscripten")]
            Backend::WebGl(d) => d.shader_error(project_path),
        }
    }

    pub fn take_low_res(&mut self, width: u32, height: u32, scale: f32) -> RenderTarget {
        match &mut self.backend {
            #[cfg(windows)]
            Backend::D3d12(d) => d.take_low_res(width, height, scale),
            #[cfg(not(target_os = "emscripten"))]
            Backend::Vulkan(d) => d.take_low_res(width, height, scale),
            #[cfg(target_os = "emscripten")]
            Backend::WebGpu(d) => d.take_low_res(width, height, scale),
            #[cfg(target_os = "emscripten")]
            Backend::WebGl(d) => d.take_low_res(width, height, scale),
        }
    }

    pub fn put_low_res(&mut self, rt: RenderTarget) {
        match &mut self.backend {
            #[cfg(windows)]
            Backend::D3d12(d) => d.put_low_res(rt),
            #[cfg(not(target_os = "emscripten"))]
            Backend::Vulkan(d) => d.put_low_res(rt),
            #[cfg(target_os = "emscripten")]
            Backend::WebGpu(d) => d.put_low_res(rt),
            #[cfg(target_os = "emscripten")]
            Backend::WebGl(d) => d.put_low_res(rt),
        }
    }

    pub fn upscale(&mut self, src: &RenderTarget, dst: &RenderTarget, fsr: bool, sharpness: f32) {
        match &mut self.backend {
            #[cfg(windows)]
            Backend::D3d12(d) => d.upscale(src, dst, fsr, sharpness),
            #[cfg(not(target_os = "emscripten"))]
            Backend::Vulkan(d) => d.upscale(src, dst, fsr, sharpness),
            #[cfg(target_os = "emscripten")]
            Backend::WebGpu(d) => d.upscale(src, dst, fsr, sharpness),
            #[cfg(target_os = "emscripten")]
            Backend::WebGl(d) => d.upscale(src, dst, fsr, sharpness),
        }
    }

    pub fn draw_ui(&mut self, data: &UiDrawData, rt: &RenderTarget) {
        match &mut self.backend {
            #[cfg(windows)]
            Backend::D3d12(d) => d.draw_ui(data, rt),
            #[cfg(not(target_os = "emscripten"))]
            Backend::Vulkan(d) => d.draw_ui(data, rt),
            #[cfg(target_os = "emscripten")]
            Backend::WebGpu(d) => d.draw_ui(data, rt),
            #[cfg(target_os = "emscripten")]
            Backend::WebGl(d) => d.draw_ui(data, rt),
        }
    }

    /// Draws UI onto the back buffer and presents in a single command list and queue submit (backlog G-13.5).
    pub fn draw_ui_and_present(&mut self, data: &UiDrawData, vsync: bool) {
        match &mut self.backend {
            #[cfg(windows)]
            Backend::D3d12(d) => d.draw_ui_and_present(data, vsync),
            #[cfg(not(target_os = "emscripten"))]
            Backend::Vulkan(d) => d.draw_ui_and_present(data, vsync),
            #[cfg(target_os = "emscripten")]
            Backend::WebGpu(d) => d.draw_ui_and_present(data, vsync),
            #[cfg(target_os = "emscripten")]
            Backend::WebGl(d) => d.draw_ui_and_present(data, vsync),
        }
    }

    pub fn draw_ui_gamma(&mut self, data: &UiDrawData) {
        match &mut self.backend {
            #[cfg(windows)]
            Backend::D3d12(d) => d.draw_ui_gamma(data),
            #[cfg(not(target_os = "emscripten"))]
            Backend::Vulkan(d) => d.draw_ui_gamma(data),
            #[cfg(target_os = "emscripten")]
            Backend::WebGpu(d) => d.draw_ui_gamma(data),
            #[cfg(target_os = "emscripten")]
            Backend::WebGl(d) => d.draw_ui_gamma(data),
        }
    }

    pub fn gpu_memory_mb(&self) -> f64 {
        match &self.backend {
            #[cfg(windows)]
            Backend::D3d12(d) => d.gpu_memory_mb(),
            #[cfg(not(target_os = "emscripten"))]
            Backend::Vulkan(d) => d.gpu_memory_mb(),
            #[cfg(target_os = "emscripten")]
            Backend::WebGpu(d) => d.gpu_memory_mb(),
            #[cfg(target_os = "emscripten")]
            Backend::WebGl(d) => d.gpu_memory_mb(),
        }
    }

    pub fn vram_budget_mb(&self) -> f64 {
        match &self.backend {
            #[cfg(windows)]
            Backend::D3d12(d) => d.vram_budget_mb(),
            #[cfg(not(target_os = "emscripten"))]
            Backend::Vulkan(d) => d.vram_budget_mb(),
            #[cfg(target_os = "emscripten")]
            Backend::WebGpu(d) => d.vram_budget_mb(),
            #[cfg(target_os = "emscripten")]
            Backend::WebGl(d) => d.vram_budget_mb(),
        }
    }

    pub fn gpu_memory_breakdown(&self) -> GpuMemoryBreakdown {
        match &self.backend {
            #[cfg(windows)]
            Backend::D3d12(d) => d.gpu_memory_breakdown(),
            #[cfg(not(target_os = "emscripten"))]
            Backend::Vulkan(d) => d.gpu_memory_breakdown(),
            #[cfg(target_os = "emscripten")]
            Backend::WebGpu(d) => d.gpu_memory_breakdown(),
            #[cfg(target_os = "emscripten")]
            Backend::WebGl(d) => d.gpu_memory_breakdown(),
        }
    }

    pub fn reload_shaders(&mut self) {
        match &mut self.backend {
            #[cfg(windows)]
            Backend::D3d12(d) => d.reload_shaders(),
            #[cfg(not(target_os = "emscripten"))]
            Backend::Vulkan(d) => d.reload_shaders(),
            #[cfg(target_os = "emscripten")]
            Backend::WebGpu(d) => d.reload_shaders(),
            #[cfg(target_os = "emscripten")]
            Backend::WebGl(d) => d.reload_shaders(),
        }
    }

    pub fn compute_find_kernel(&mut self, db: &mut AssetDatabase, shader_ref: &str, name: &str) -> i32 {
        match &mut self.backend {
            #[cfg(windows)]
            Backend::D3d12(d) => d.compute_find_kernel(db, shader_ref, name),
            #[cfg(not(target_os = "emscripten"))]
            Backend::Vulkan(d) => d.compute_find_kernel(db, shader_ref, name),
            #[cfg(target_os = "emscripten")]
            Backend::WebGpu(d) => d.compute_find_kernel(db, shader_ref, name),
            #[cfg(target_os = "emscripten")]
            Backend::WebGl(d) => d.compute_find_kernel(db, shader_ref, name),
        }
    }

    pub fn compute_thread_group_size(
        &mut self,
        db: &mut AssetDatabase,
        shader_ref: &str,
        kernel: i32,
    ) -> Option<[u32; 3]> {
        match &mut self.backend {
            #[cfg(windows)]
            Backend::D3d12(d) => d.compute_thread_group_size(db, shader_ref, kernel),
            #[cfg(not(target_os = "emscripten"))]
            Backend::Vulkan(d) => d.compute_thread_group_size(db, shader_ref, kernel),
            #[cfg(target_os = "emscripten")]
            Backend::WebGpu(d) => d.compute_thread_group_size(db, shader_ref, kernel),
            #[cfg(target_os = "emscripten")]
            Backend::WebGl(d) => d.compute_thread_group_size(db, shader_ref, kernel),
        }
    }

    pub fn compute_set_value(&mut self, db: &mut AssetDatabase, shader_ref: &str, name: &str, data: &[u8]) {
        match &mut self.backend {
            #[cfg(windows)]
            Backend::D3d12(d) => d.compute_set_value(db, shader_ref, name, data),
            #[cfg(not(target_os = "emscripten"))]
            Backend::Vulkan(d) => d.compute_set_value(db, shader_ref, name, data),
            #[cfg(target_os = "emscripten")]
            Backend::WebGpu(d) => d.compute_set_value(db, shader_ref, name, data),
            #[cfg(target_os = "emscripten")]
            Backend::WebGl(d) => d.compute_set_value(db, shader_ref, name, data),
        }
    }

    pub fn compute_set_buffer(
        &mut self,
        db: &mut AssetDatabase,
        shader_ref: &str,
        kernel: i32,
        name: &str,
        buffer: i32,
    ) {
        match &mut self.backend {
            #[cfg(windows)]
            Backend::D3d12(d) => d.compute_set_buffer(db, shader_ref, kernel, name, buffer),
            #[cfg(not(target_os = "emscripten"))]
            Backend::Vulkan(d) => d.compute_set_buffer(db, shader_ref, kernel, name, buffer),
            #[cfg(target_os = "emscripten")]
            Backend::WebGpu(d) => d.compute_set_buffer(db, shader_ref, kernel, name, buffer),
            #[cfg(target_os = "emscripten")]
            Backend::WebGl(d) => d.compute_set_buffer(db, shader_ref, kernel, name, buffer),
        }
    }

    pub fn compute_set_texture(
        &mut self,
        db: &mut AssetDatabase,
        shader_ref: &str,
        kernel: i32,
        name: &str,
        texture_ref: &str,
    ) {
        match &mut self.backend {
            #[cfg(windows)]
            Backend::D3d12(d) => d.compute_set_texture(db, shader_ref, kernel, name, texture_ref),
            #[cfg(not(target_os = "emscripten"))]
            Backend::Vulkan(d) => d.compute_set_texture(db, shader_ref, kernel, name, texture_ref),
            #[cfg(target_os = "emscripten")]
            Backend::WebGpu(d) => d.compute_set_texture(db, shader_ref, kernel, name, texture_ref),
            #[cfg(target_os = "emscripten")]
            Backend::WebGl(d) => d.compute_set_texture(db, shader_ref, kernel, name, texture_ref),
        }
    }

    pub fn compute_dispatch(
        &mut self,
        db: &mut AssetDatabase,
        shader_ref: &str,
        kernel: i32,
        x: u32,
        y: u32,
        z: u32,
    ) -> bool {
        match &mut self.backend {
            #[cfg(windows)]
            Backend::D3d12(d) => d.compute_dispatch(db, shader_ref, kernel, x, y, z),
            #[cfg(not(target_os = "emscripten"))]
            Backend::Vulkan(d) => d.compute_dispatch(db, shader_ref, kernel, x, y, z),
            #[cfg(target_os = "emscripten")]
            Backend::WebGpu(d) => d.compute_dispatch(db, shader_ref, kernel, x, y, z),
            #[cfg(target_os = "emscripten")]
            Backend::WebGl(d) => d.compute_dispatch(db, shader_ref, kernel, x, y, z),
        }
    }

    pub fn compute_create_buffer(&mut self, count: i32, stride: i32) -> i32 {
        match &mut self.backend {
            #[cfg(windows)]
            Backend::D3d12(d) => d.compute_create_buffer(count, stride),
            #[cfg(not(target_os = "emscripten"))]
            Backend::Vulkan(d) => d.compute_create_buffer(count, stride),
            #[cfg(target_os = "emscripten")]
            Backend::WebGpu(d) => d.compute_create_buffer(count, stride),
            #[cfg(target_os = "emscripten")]
            Backend::WebGl(d) => d.compute_create_buffer(count, stride),
        }
    }

    pub fn compute_set_data(&mut self, buffer: i32, data: &[u8], offset: usize) -> bool {
        match &mut self.backend {
            #[cfg(windows)]
            Backend::D3d12(d) => d.compute_set_data(buffer, data, offset),
            #[cfg(not(target_os = "emscripten"))]
            Backend::Vulkan(d) => d.compute_set_data(buffer, data, offset),
            #[cfg(target_os = "emscripten")]
            Backend::WebGpu(d) => d.compute_set_data(buffer, data, offset),
            #[cfg(target_os = "emscripten")]
            Backend::WebGl(d) => d.compute_set_data(buffer, data, offset),
        }
    }

    pub fn compute_get_data(&mut self, buffer: i32, out: &mut [u8], offset: usize) -> bool {
        match &mut self.backend {
            #[cfg(windows)]
            Backend::D3d12(d) => d.compute_get_data(buffer, out, offset),
            #[cfg(not(target_os = "emscripten"))]
            Backend::Vulkan(d) => d.compute_get_data(buffer, out, offset),
            #[cfg(target_os = "emscripten")]
            Backend::WebGpu(d) => d.compute_get_data(buffer, out, offset),
            #[cfg(target_os = "emscripten")]
            Backend::WebGl(d) => d.compute_get_data(buffer, out, offset),
        }
    }

    /// Starts reading a compute buffer without waiting for the GPU: the read's id, 0 when it cannot start.
    pub fn compute_read_start(&mut self, buffer: i32, offset: usize, len: usize) -> i32 {
        match &mut self.backend {
            // WebGL 2 has no compute shaders.
            #[cfg(windows)]
            Backend::D3d12(d) => d.compute_read_start(buffer, offset, len),
            #[cfg(not(target_os = "emscripten"))]
            Backend::Vulkan(d) => d.compute_read_start(buffer, offset, len),
            #[cfg(target_os = "emscripten")]
            Backend::WebGpu(d) => d.compute_read_start(buffer, offset, len),
            #[cfg(target_os = "emscripten")]
            Backend::WebGl(d) => d.compute_read_start(buffer, offset, len),
        }
    }

    /// A read [`Renderer::compute_read_start`] started: 1 when its bytes are in `out`, 0 while the GPU has not copied
    /// them, -1 for a read that failed or is not there. `wait` waits for the GPU first (not in a browser).
    pub fn compute_read_poll(&mut self, id: i32, out: &mut [u8], wait: bool) -> i32 {
        match &mut self.backend {
            #[cfg(windows)]
            Backend::D3d12(d) => d.compute_read_poll(id, out, wait),
            #[cfg(not(target_os = "emscripten"))]
            Backend::Vulkan(d) => d.compute_read_poll(id, out, wait),
            #[cfg(target_os = "emscripten")]
            Backend::WebGpu(d) => d.compute_read_poll(id, out, wait),
            #[cfg(target_os = "emscripten")]
            Backend::WebGl(d) => d.compute_read_poll(id, out, wait),
        }
    }

    pub fn compute_release_buffer(&mut self, buffer: i32) {
        match &mut self.backend {
            #[cfg(windows)]
            Backend::D3d12(d) => d.compute_release_buffer(buffer),
            #[cfg(not(target_os = "emscripten"))]
            Backend::Vulkan(d) => d.compute_release_buffer(buffer),
            #[cfg(target_os = "emscripten")]
            Backend::WebGpu(d) => d.compute_release_buffer(buffer),
            #[cfg(target_os = "emscripten")]
            Backend::WebGl(d) => d.compute_release_buffer(buffer),
        }
    }

    pub fn rtas_create(&mut self, automatic: bool, layer_mask: u32) -> i32 {
        match &mut self.backend {
            #[cfg(windows)]
            Backend::D3d12(d) => d.rtas_create(automatic, layer_mask),
            #[cfg(not(target_os = "emscripten"))]
            Backend::Vulkan(d) => d.rtas_create(automatic, layer_mask),
            #[cfg(target_os = "emscripten")]
            Backend::WebGpu(d) => d.rtas_create(automatic, layer_mask),
            #[cfg(target_os = "emscripten")]
            Backend::WebGl(d) => d.rtas_create(automatic, layer_mask),
        }
    }

    pub fn rtas_release(&mut self, rtas: i32) {
        match &mut self.backend {
            #[cfg(windows)]
            Backend::D3d12(d) => d.rtas_release(rtas),
            #[cfg(not(target_os = "emscripten"))]
            Backend::Vulkan(d) => d.rtas_release(rtas),
            #[cfg(target_os = "emscripten")]
            Backend::WebGpu(d) => d.rtas_release(rtas),
            #[cfg(target_os = "emscripten")]
            Backend::WebGl(d) => d.rtas_release(rtas),
        }
    }

    pub fn rtas_add_renderer(
        &mut self,
        db: &mut AssetDatabase,
        scene: &mut Scene,
        rtas: i32,
        go: ObjectId,
        mask: u8,
        id: u32,
    ) -> i32 {
        match &mut self.backend {
            #[cfg(windows)]
            Backend::D3d12(d) => d.rtas_add_renderer(db, scene, rtas, go, mask, id),
            #[cfg(not(target_os = "emscripten"))]
            Backend::Vulkan(d) => d.rtas_add_renderer(db, scene, rtas, go, mask, id),
            #[cfg(target_os = "emscripten")]
            Backend::WebGpu(d) => d.rtas_add_renderer(db, scene, rtas, go, mask, id),
            #[cfg(target_os = "emscripten")]
            Backend::WebGl(d) => d.rtas_add_renderer(db, scene, rtas, go, mask, id),
        }
    }

    pub fn rtas_remove(&mut self, rtas: i32, handle: i32, go: ObjectId) {
        match &mut self.backend {
            #[cfg(windows)]
            Backend::D3d12(d) => d.rtas_remove(rtas, handle, go),
            #[cfg(not(target_os = "emscripten"))]
            Backend::Vulkan(d) => d.rtas_remove(rtas, handle, go),
            #[cfg(target_os = "emscripten")]
            Backend::WebGpu(d) => d.rtas_remove(rtas, handle, go),
            #[cfg(target_os = "emscripten")]
            Backend::WebGl(d) => d.rtas_remove(rtas, handle, go),
        }
    }

    pub fn rtas_update(
        &mut self,
        db: &mut AssetDatabase,
        scene: &mut Scene,
        rtas: i32,
        go: ObjectId,
        mask: Option<u8>,
        id: Option<u32>,
    ) {
        match &mut self.backend {
            #[cfg(windows)]
            Backend::D3d12(d) => d.rtas_update(db, scene, rtas, go, mask, id),
            #[cfg(not(target_os = "emscripten"))]
            Backend::Vulkan(d) => d.rtas_update(db, scene, rtas, go, mask, id),
            #[cfg(target_os = "emscripten")]
            Backend::WebGpu(d) => d.rtas_update(db, scene, rtas, go, mask, id),
            #[cfg(target_os = "emscripten")]
            Backend::WebGl(d) => d.rtas_update(db, scene, rtas, go, mask, id),
        }
    }

    pub fn rtas_clear(&mut self, rtas: i32) {
        match &mut self.backend {
            #[cfg(windows)]
            Backend::D3d12(d) => d.rtas_clear(rtas),
            #[cfg(not(target_os = "emscripten"))]
            Backend::Vulkan(d) => d.rtas_clear(rtas),
            #[cfg(target_os = "emscripten")]
            Backend::WebGpu(d) => d.rtas_clear(rtas),
            #[cfg(target_os = "emscripten")]
            Backend::WebGl(d) => d.rtas_clear(rtas),
        }
    }

    pub fn rtas_instance_count(&self, rtas: i32) -> usize {
        match &self.backend {
            #[cfg(windows)]
            Backend::D3d12(d) => d.rtas_instance_count(rtas),
            #[cfg(not(target_os = "emscripten"))]
            Backend::Vulkan(d) => d.rtas_instance_count(rtas),
            #[cfg(target_os = "emscripten")]
            Backend::WebGpu(d) => d.rtas_instance_count(rtas),
            #[cfg(target_os = "emscripten")]
            Backend::WebGl(d) => d.rtas_instance_count(rtas),
        }
    }

    pub fn rtas_build(&mut self, db: &mut AssetDatabase, scene: &mut Scene, rtas: i32) -> bool {
        match &mut self.backend {
            #[cfg(windows)]
            Backend::D3d12(d) => d.rtas_build(db, scene, rtas),
            #[cfg(not(target_os = "emscripten"))]
            Backend::Vulkan(d) => d.rtas_build(db, scene, rtas),
            #[cfg(target_os = "emscripten")]
            Backend::WebGpu(d) => d.rtas_build(db, scene, rtas),
            #[cfg(target_os = "emscripten")]
            Backend::WebGl(d) => d.rtas_build(db, scene, rtas),
        }
    }

    pub fn lighting_stats(&self) -> ProbeStats {
        match &self.backend {
            #[cfg(windows)]
            Backend::D3d12(d) => d.lighting_stats(),
            #[cfg(not(target_os = "emscripten"))]
            Backend::Vulkan(d) => d.lighting_stats(),
            #[cfg(target_os = "emscripten")]
            Backend::WebGpu(d) => d.lighting_stats(),
            #[cfg(target_os = "emscripten")]
            Backend::WebGl(d) => d.lighting_stats(),
        }
    }

    pub fn lighting_settled(&self) -> bool {
        match &self.backend {
            #[cfg(windows)]
            Backend::D3d12(d) => d.lighting_settled(),
            #[cfg(not(target_os = "emscripten"))]
            Backend::Vulkan(d) => d.lighting_settled(),
            #[cfg(target_os = "emscripten")]
            Backend::WebGpu(d) => d.lighting_settled(),
            #[cfg(target_os = "emscripten")]
            Backend::WebGl(d) => d.lighting_settled(),
        }
    }

    pub fn lighting_refined(&self) -> bool {
        match &self.backend {
            #[cfg(windows)]
            Backend::D3d12(d) => d.lighting_refined(),
            #[cfg(not(target_os = "emscripten"))]
            Backend::Vulkan(d) => d.lighting_refined(),
            #[cfg(target_os = "emscripten")]
            Backend::WebGpu(d) => d.lighting_refined(),
            #[cfg(target_os = "emscripten")]
            Backend::WebGl(d) => d.lighting_refined(),
        }
    }

    /// Tests of the real-time light probes: `rays` (origin and how far, direction and from where) through `objects` on
    /// the GPU. Per ray the nearest hit, the nearest from `from` on (t, instance, triangle, back face; t -1 for none) and
    /// whether anything is in the way; and the ids of the objects of the instances.
    #[doc(hidden)]
    pub fn probe_rays(&mut self, objects: Vec<RtObject>, rays: &[[f32; 8]]) -> Option<(Vec<[f32; 12]>, Vec<u64>)> {
        let traced = match &mut self.backend {
            #[cfg(windows)]
            Backend::D3d12(d) => d.probe_rays(objects, rays),
            #[cfg(not(target_os = "emscripten"))]
            Backend::Vulkan(d) => d.probe_rays(objects, rays),
            #[cfg(target_os = "emscripten")]
            Backend::WebGpu(d) => d.probe_rays(objects, rays),
            #[cfg(target_os = "emscripten")]
            Backend::WebGl(d) => d.probe_rays(objects, rays),
        };
        traced.inspect_err(|e| zengine_core::log_error!("Probe rays: {e}")).ok()
    }

    pub fn update_effects(&mut self, db: &mut AssetDatabase, scene: &Scene, time: f32) {
        match &mut self.backend {
            #[cfg(windows)]
            Backend::D3d12(d) => d.update_effects(db, scene, time),
            #[cfg(not(target_os = "emscripten"))]
            Backend::Vulkan(d) => d.update_effects(db, scene, time),
            #[cfg(target_os = "emscripten")]
            Backend::WebGpu(d) => d.update_effects(db, scene, time),
            #[cfg(target_os = "emscripten")]
            Backend::WebGl(d) => d.update_effects(db, scene, time),
        }
    }

    pub fn effect_particles(&mut self, component: ObjectId) -> Option<Vec<[f32; 16]>> {
        match &mut self.backend {
            #[cfg(windows)]
            Backend::D3d12(d) => d.effect_particles(component),
            #[cfg(not(target_os = "emscripten"))]
            Backend::Vulkan(d) => d.effect_particles(component),
            #[cfg(target_os = "emscripten")]
            Backend::WebGpu(d) => d.effect_particles(component),
            #[cfg(target_os = "emscripten")]
            Backend::WebGl(d) => d.effect_particles(component),
        }
    }

    pub fn effect_alive_count(&mut self, component: ObjectId) -> Option<u32> {
        match &mut self.backend {
            #[cfg(windows)]
            Backend::D3d12(d) => d.effect_alive_count(component),
            #[cfg(not(target_os = "emscripten"))]
            Backend::Vulkan(d) => d.effect_alive_count(component),
            #[cfg(target_os = "emscripten")]
            Backend::WebGpu(d) => d.effect_alive_count(component),
            #[cfg(target_os = "emscripten")]
            Backend::WebGl(d) => d.effect_alive_count(component),
        }
    }

    pub fn gpu_particle_alive_count(&mut self, component: ObjectId) -> Option<u32> {
        match &mut self.backend {
            #[cfg(windows)]
            Backend::D3d12(d) => d.gpu_particle_alive_count(component),
            #[cfg(not(target_os = "emscripten"))]
            Backend::Vulkan(d) => d.gpu_particle_alive_count(component),
            #[cfg(target_os = "emscripten")]
            Backend::WebGpu(d) => d.gpu_particle_alive_count(component),
            #[cfg(target_os = "emscripten")]
            Backend::WebGl(d) => d.gpu_particle_alive_count(component),
        }
    }

    pub fn set_occlusion_min_triangles(&mut self, triangles: u64) {
        match &mut self.backend {
            #[cfg(windows)]
            Backend::D3d12(d) => d.set_occlusion_min_triangles(triangles),
            #[cfg(not(target_os = "emscripten"))]
            Backend::Vulkan(d) => d.set_occlusion_min_triangles(triangles),
            #[cfg(target_os = "emscripten")]
            Backend::WebGpu(d) => d.set_occlusion_min_triangles(triangles),
            #[cfg(target_os = "emscripten")]
            Backend::WebGl(d) => d.set_occlusion_min_triangles(triangles),
        }
    }

    pub fn bindless_supported(&self) -> bool {
        match &self.backend {
            #[cfg(windows)]
            Backend::D3d12(d) => d.bindless_supported(),
            #[cfg(not(target_os = "emscripten"))]
            Backend::Vulkan(d) => d.bindless_supported(),
            #[cfg(target_os = "emscripten")]
            Backend::WebGpu(d) => d.bindless_supported(),
            #[cfg(target_os = "emscripten")]
            Backend::WebGl(d) => d.bindless_supported(),
        }
    }

    pub fn set_bindless(&mut self, on: bool) {
        match &mut self.backend {
            #[cfg(windows)]
            Backend::D3d12(d) => d.set_bindless(on),
            #[cfg(not(target_os = "emscripten"))]
            Backend::Vulkan(d) => d.set_bindless(on),
            #[cfg(target_os = "emscripten")]
            Backend::WebGpu(d) => d.set_bindless(on),
            #[cfg(target_os = "emscripten")]
            Backend::WebGl(d) => d.set_bindless(on),
        }
    }

    pub fn occlusion_counts(&self, rt: &RenderTarget, camera: u64) -> Option<OcclusionCounts> {
        match &self.backend {
            #[cfg(windows)]
            Backend::D3d12(d) => d.occlusion_counts(rt, camera),
            #[cfg(not(target_os = "emscripten"))]
            Backend::Vulkan(d) => d.occlusion_counts(rt, camera),
            #[cfg(target_os = "emscripten")]
            Backend::WebGpu(d) => d.occlusion_counts(rt, camera),
            #[cfg(target_os = "emscripten")]
            Backend::WebGl(d) => d.occlusion_counts(rt, camera),
        }
    }

    pub fn bake_reflection_probes(&mut self) {
        match &mut self.backend {
            #[cfg(windows)]
            Backend::D3d12(d) => d.bake_reflection_probes(),
            #[cfg(not(target_os = "emscripten"))]
            Backend::Vulkan(d) => d.bake_reflection_probes(),
            #[cfg(target_os = "emscripten")]
            Backend::WebGpu(d) => d.bake_reflection_probes(),
            #[cfg(target_os = "emscripten")]
            Backend::WebGl(d) => d.bake_reflection_probes(),
        }
    }

    pub fn set_texture_streaming(&mut self, settings: Option<TextureStreaming>) {
        match &mut self.backend {
            #[cfg(windows)]
            Backend::D3d12(d) => d.set_texture_streaming(settings),
            #[cfg(not(target_os = "emscripten"))]
            Backend::Vulkan(d) => d.set_texture_streaming(settings),
            #[cfg(target_os = "emscripten")]
            Backend::WebGpu(d) => d.set_texture_streaming(settings),
            #[cfg(target_os = "emscripten")]
            Backend::WebGl(d) => d.set_texture_streaming(settings),
        }
    }

    pub fn streaming_stats(&self) -> StreamingStats {
        match &self.backend {
            #[cfg(windows)]
            Backend::D3d12(d) => d.streaming_stats(),
            #[cfg(not(target_os = "emscripten"))]
            Backend::Vulkan(d) => d.streaming_stats(),
            #[cfg(target_os = "emscripten")]
            Backend::WebGpu(d) => d.streaming_stats(),
            #[cfg(target_os = "emscripten")]
            Backend::WebGl(d) => d.streaming_stats(),
        }
    }

    pub fn loaded_mip_level(&self, tex: &Arc<Texture>) -> Option<u32> {
        match &self.backend {
            #[cfg(windows)]
            Backend::D3d12(d) => d.loaded_mip_level(tex),
            #[cfg(not(target_os = "emscripten"))]
            Backend::Vulkan(d) => d.loaded_mip_level(tex),
            #[cfg(target_os = "emscripten")]
            Backend::WebGpu(d) => d.loaded_mip_level(tex),
            #[cfg(target_os = "emscripten")]
            Backend::WebGl(d) => d.loaded_mip_level(tex),
        }
    }

    pub fn supports_virtual_textures(&self) -> bool {
        match &self.backend {
            #[cfg(windows)]
            Backend::D3d12(d) => d.supports_virtual_textures(),
            #[cfg(not(target_os = "emscripten"))]
            Backend::Vulkan(d) => d.supports_virtual_textures(),
            #[cfg(target_os = "emscripten")]
            Backend::WebGpu(d) => d.supports_virtual_textures(),
            #[cfg(target_os = "emscripten")]
            Backend::WebGl(d) => d.supports_virtual_textures(),
        }
    }

    pub fn set_lightmap_stream_distance(&mut self, distance: f32) {
        match &mut self.backend {
            #[cfg(windows)]
            Backend::D3d12(d) => d.set_lightmap_stream_distance(distance),
            #[cfg(not(target_os = "emscripten"))]
            Backend::Vulkan(d) => d.set_lightmap_stream_distance(distance),
            #[cfg(target_os = "emscripten")]
            Backend::WebGpu(d) => d.set_lightmap_stream_distance(distance),
            #[cfg(target_os = "emscripten")]
            Backend::WebGl(d) => d.set_lightmap_stream_distance(distance),
        }
    }

    pub fn lightmap_resident_atlases(&self) -> usize {
        match &self.backend {
            #[cfg(windows)]
            Backend::D3d12(d) => d.lightmap_resident_atlases(),
            #[cfg(not(target_os = "emscripten"))]
            Backend::Vulkan(d) => d.lightmap_resident_atlases(),
            #[cfg(target_os = "emscripten")]
            Backend::WebGpu(d) => d.lightmap_resident_atlases(),
            #[cfg(target_os = "emscripten")]
            Backend::WebGl(d) => d.lightmap_resident_atlases(),
        }
    }

    pub fn virtual_texture_stats(&self) -> VirtualTextureStats {
        match &self.backend {
            #[cfg(windows)]
            Backend::D3d12(d) => d.virtual_texture_stats(),
            #[cfg(not(target_os = "emscripten"))]
            Backend::Vulkan(d) => d.virtual_texture_stats(),
            #[cfg(target_os = "emscripten")]
            Backend::WebGpu(d) => d.virtual_texture_stats(),
            #[cfg(target_os = "emscripten")]
            Backend::WebGl(d) => d.virtual_texture_stats(),
        }
    }

    pub fn virtual_texture_residency(&self, tex: &Arc<Texture>) -> Option<(u32, usize)> {
        match &self.backend {
            #[cfg(windows)]
            Backend::D3d12(d) => d.virtual_texture_residency(tex),
            #[cfg(not(target_os = "emscripten"))]
            Backend::Vulkan(d) => d.virtual_texture_residency(tex),
            #[cfg(target_os = "emscripten")]
            Backend::WebGpu(d) => d.virtual_texture_residency(tex),
            #[cfg(target_os = "emscripten")]
            Backend::WebGl(d) => d.virtual_texture_residency(tex),
        }
    }

    pub fn execute_command_buffer(
        &mut self,
        db: &mut AssetDatabase,
        cb: &crate::renderer::CommandBuffer,
        active_rt: Option<&RenderTarget>,
    ) -> Result<(), String> {
        match &mut self.backend {
            #[cfg(windows)]
            Backend::D3d12(d) => d.execute_cmd_buffer(db, cb, active_rt),
            #[cfg(not(target_os = "emscripten"))]
            Backend::Vulkan(d) => d.execute_cmd_buffer(db, cb, active_rt),
            #[cfg(target_os = "emscripten")]
            Backend::WebGpu(d) => d.execute_cmd_buffer(db, cb, active_rt),
            #[cfg(target_os = "emscripten")]
            Backend::WebGl(d) => d.execute_cmd_buffer(db, cb, active_rt),
        }
    }

    pub fn last_render_graph(&self) -> Option<&crate::renderer::CompiledGraph> {
        match &self.backend {
            #[cfg(windows)]
            Backend::D3d12(d) => d.last_render_graph(),
            #[cfg(not(target_os = "emscripten"))]
            Backend::Vulkan(d) => d.last_render_graph(),
            #[cfg(target_os = "emscripten")]
            Backend::WebGpu(d) => d.last_render_graph(),
            #[cfg(target_os = "emscripten")]
            Backend::WebGl(d) => d.last_render_graph(),
        }
    }
}

#[cfg(not(target_os = "emscripten"))]
const _: () = {
    fn assert_send<T: Send>() {}
    let _ = assert_send::<Renderer>;
};
