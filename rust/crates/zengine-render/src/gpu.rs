//! The wgpu device: one per process, shared by every renderer, window surface and offscreen target.

use std::sync::Arc;

/// Optional features used when the adapter has them (each has a fallback).
const WANTED: wgpu::Features = wgpu::Features::TEXTURE_COMPRESSION_BC
    .union(wgpu::Features::ADDRESS_MODE_CLAMP_TO_BORDER)
    .union(wgpu::Features::POLYGON_MODE_LINE)
    .union(wgpu::Features::TIMESTAMP_QUERY)
    .union(wgpu::Features::TIMESTAMP_QUERY_INSIDE_PASSES);

/// A graphics API the renderer runs on (the editor's Preferences list them in priority order).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum GraphicsApi {
    D3D12,
    Vulkan,
    Metal,
}

impl GraphicsApi {
    /// The APIs of this platform, in the default priority order.
    pub fn supported() -> Vec<GraphicsApi> {
        if cfg!(windows) {
            vec![GraphicsApi::D3D12, GraphicsApi::Vulkan]
        } else if cfg!(target_vendor = "apple") {
            vec![GraphicsApi::Metal]
        } else {
            vec![GraphicsApi::Vulkan]
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            GraphicsApi::D3D12 => "Direct3D 12",
            GraphicsApi::Vulkan => "Vulkan",
            GraphicsApi::Metal => "Metal",
        }
    }

    /// The name in settings files.
    pub fn key(self) -> &'static str {
        match self {
            GraphicsApi::D3D12 => "d3d12",
            GraphicsApi::Vulkan => "vulkan",
            GraphicsApi::Metal => "metal",
        }
    }

    pub fn from_key(key: &str) -> Option<GraphicsApi> {
        [GraphicsApi::D3D12, GraphicsApi::Vulkan, GraphicsApi::Metal].into_iter().find(|g| g.key() == key)
    }

    pub fn backend(self) -> wgpu::Backend {
        match self {
            GraphicsApi::D3D12 => wgpu::Backend::Dx12,
            GraphicsApi::Vulkan => wgpu::Backend::Vulkan,
            GraphicsApi::Metal => wgpu::Backend::Metal,
        }
    }

    pub fn from_backend(b: wgpu::Backend) -> Option<GraphicsApi> {
        [GraphicsApi::D3D12, GraphicsApi::Vulkan, GraphicsApi::Metal].into_iter().find(|g| g.backend() == b)
    }
}

pub struct Gpu {
    pub instance: wgpu::Instance,
    pub adapter: wgpu::Adapter,
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
}

impl Gpu {
    /// A device for the primary backend (D3D12, Vulkan or Metal). `surface` makes the adapter able to present to it.
    pub fn new(instance: wgpu::Instance, surface: Option<&wgpu::Surface<'_>>) -> Result<Arc<Gpu>, String> {
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            force_fallback_adapter: false,
            compatible_surface: surface,
            apply_limit_buckets: false,
        }))
        .map_err(|e| format!("no GPU adapter: {e}"))?;
        let features = adapter.features() & WANTED;
        let limits = wgpu::Limits::default().using_resolution(adapter.limits());
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("ZEngine"),
            required_features: features,
            required_limits: limits,
            ..Default::default()
        }))
        .map_err(|e| format!("cannot create the GPU device: {e}"))?;
        let info = adapter.get_info();
        zengine_core::log_info!("GPU: {} ({:?}, {:?})", info.name, info.backend, info.device_type);
        Ok(Arc::new(Gpu { instance, adapter, device, queue }))
    }

    pub fn new_instance() -> wgpu::Instance {
        let mut desc = wgpu::InstanceDescriptor::new_without_display_handle().with_env();
        if std::env::var_os("WGPU_BACKEND").is_none() {
            desc.backends = wgpu::Backends::PRIMARY;
        }
        wgpu::Instance::new(desc)
    }

    /// A device on the first API of `order` that works, falling back to the next ones, with the window surface
    /// `make_surface` creates for its instance. `WGPU_BACKEND` (or an empty `order`) picks the backend as
    /// [`Gpu::new_instance`] does.
    pub fn with_priority(
        order: &[GraphicsApi],
        make_surface: impl Fn(&wgpu::Instance) -> Result<wgpu::Surface<'static>, String>,
    ) -> Result<(Arc<Gpu>, wgpu::Surface<'static>), String> {
        if order.is_empty() || std::env::var_os("WGPU_BACKEND").is_some() {
            let instance = Self::new_instance();
            let surface = make_surface(&instance)?;
            return Ok((Self::new(instance, Some(&surface))?, surface));
        }
        let mut errors = Vec::new();
        for (i, api) in order.iter().enumerate() {
            let mut desc = wgpu::InstanceDescriptor::new_without_display_handle().with_env();
            desc.backends = api.backend().into();
            let instance = wgpu::Instance::new(desc);
            match make_surface(&instance).and_then(|s| Ok((Self::new(instance, Some(&s))?, s))) {
                Ok(r) => return Ok(r),
                Err(e) => {
                    if i + 1 < order.len() {
                        zengine_core::log_warn!("{}: {e}; trying {}", api.name(), order[i + 1].name());
                    }
                    errors.push(format!("{}: {e}", api.name()));
                }
            }
        }
        Err(format!("No graphics API works ({})", errors.join("; ")))
    }

    /// A device without a window (tools, tests, headless runs).
    pub fn headless() -> Result<Arc<Gpu>, String> {
        Self::new(Self::new_instance(), None)
    }

    pub fn has(&self, f: wgpu::Features) -> bool {
        self.device.features().contains(f)
    }
}
