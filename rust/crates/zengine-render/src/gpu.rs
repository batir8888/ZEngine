//! The wgpu device: one per process, shared by every renderer, window surface and offscreen target.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// Optional features used when the adapter has them (each has a fallback).
const WANTED: wgpu::Features = wgpu::Features::TEXTURE_COMPRESSION_BC
    .union(wgpu::Features::ADDRESS_MODE_CLAMP_TO_BORDER)
    .union(wgpu::Features::POLYGON_MODE_LINE)
    .union(wgpu::Features::TIMESTAMP_QUERY)
    .union(wgpu::Features::TIMESTAMP_QUERY_INSIDE_PASSES);

/// Devices made from now on ask for ray queries (the project's Ray Tracing setting).
static RAY_TRACING: AtomicBool = AtomicBool::new(false);

/// Asks the devices made from now on for ray queries (inline ray tracing in compute shaders), on DX12 and Vulkan
/// adapters that have them. On DX12 wgpu then compiles shaders with DXC (`dxcompiler.dll` of the shader compiler
/// folder), which ray queries need.
pub fn request_ray_tracing(on: bool) {
    RAY_TRACING.store(on, Ordering::Relaxed);
}

/// Whether devices made from now on ask for ray queries ([`request_ray_tracing`]).
pub fn ray_tracing_requested() -> bool {
    RAY_TRACING.load(Ordering::Relaxed)
}

/// The DXC library wgpu's DX12 backend can load: next to the executable (`dxc/bin/x64`) or by the DXC in use.
fn dxcompiler_dll() -> Option<PathBuf> {
    let name = if cfg!(windows) { "dxcompiler.dll" } else { "libdxcompiler.so" };
    let arch = if cfg!(target_arch = "aarch64") { "arm64" } else { "x64" };
    let mut candidates = Vec::new();
    if let Some(dir) = std::env::current_exe().ok().and_then(|e| e.parent().map(|p| p.to_path_buf())) {
        candidates.push(dir.join("dxc").join("bin").join(arch).join(name));
    }
    if let Some(dir) = crate::dxc::dxc_path().parent() {
        candidates.push(dir.join(name));
    }
    candidates.into_iter().find(|p| p.is_file())
}

/// An instance descriptor for `backends` (None: from `WGPU_BACKEND`, else the primary ones), DX12 compiling with
/// DXC when ray tracing is asked for.
fn instance_descriptor(backends: Option<wgpu::Backends>, ray_tracing: bool) -> wgpu::InstanceDescriptor {
    let mut desc = wgpu::InstanceDescriptor::new_without_display_handle().with_env();
    match backends {
        Some(b) => desc.backends = b,
        None if std::env::var_os("WGPU_BACKEND").is_none() => desc.backends = wgpu::Backends::PRIMARY,
        None => {}
    }
    if ray_tracing && let Some(dll) = dxcompiler_dll() {
        desc.backend_options.dx12.shader_compiler =
            wgpu::Dx12Compiler::DynamicDxc { dxc_path: dll.to_string_lossy().into_owned() };
    }
    desc
}

/// A graphics API the renderer runs on (the editor's Preferences list them in priority order).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum GraphicsApi {
    D3D12,
    Vulkan,
    Metal,
    /// OpenGL (desktop) or OpenGL ES through EGL / WGL: the fallback for machines without the others.
    OpenGL,
}

const ALL_APIS: [GraphicsApi; 4] = [GraphicsApi::D3D12, GraphicsApi::Vulkan, GraphicsApi::Metal, GraphicsApi::OpenGL];

impl GraphicsApi {
    /// The APIs of this platform, in the default priority order.
    pub fn supported() -> Vec<GraphicsApi> {
        if cfg!(target_os = "emscripten") {
            vec![GraphicsApi::OpenGL] // WebGL 2
        } else if cfg!(windows) {
            vec![GraphicsApi::D3D12, GraphicsApi::Vulkan, GraphicsApi::OpenGL]
        } else if cfg!(target_vendor = "apple") {
            vec![GraphicsApi::Metal]
        } else {
            vec![GraphicsApi::Vulkan, GraphicsApi::OpenGL]
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            GraphicsApi::D3D12 => "Direct3D 12",
            GraphicsApi::Vulkan => "Vulkan",
            GraphicsApi::Metal => "Metal",
            GraphicsApi::OpenGL => "OpenGL",
        }
    }

    /// The name in settings files.
    pub fn key(self) -> &'static str {
        match self {
            GraphicsApi::D3D12 => "d3d12",
            GraphicsApi::Vulkan => "vulkan",
            GraphicsApi::Metal => "metal",
            GraphicsApi::OpenGL => "opengl",
        }
    }

    pub fn from_key(key: &str) -> Option<GraphicsApi> {
        ALL_APIS.into_iter().find(|g| g.key() == key)
    }

    pub fn backend(self) -> wgpu::Backend {
        match self {
            GraphicsApi::D3D12 => wgpu::Backend::Dx12,
            GraphicsApi::Vulkan => wgpu::Backend::Vulkan,
            GraphicsApi::Metal => wgpu::Backend::Metal,
            GraphicsApi::OpenGL => wgpu::Backend::Gl,
        }
    }

    pub fn from_backend(b: wgpu::Backend) -> Option<GraphicsApi> {
        ALL_APIS.into_iter().find(|g| g.backend() == b)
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
        Self::new_with(instance, surface, RAY_TRACING.load(Ordering::Relaxed))
    }

    /// [`Gpu::new`], with ray queries when `ray_tracing` and the adapter has them.
    pub fn new_with(
        instance: wgpu::Instance,
        surface: Option<&wgpu::Surface<'_>>,
        ray_tracing: bool,
    ) -> Result<Arc<Gpu>, String> {
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            force_fallback_adapter: false,
            compatible_surface: surface,
            apply_limit_buckets: false,
        }))
        .map_err(|e| format!("no GPU adapter: {e}"))?;
        let mut features = adapter.features() & WANTED;
        // WebGL 2 is below wgpu's default limits (no storage buffers or compute): web builds take what it has.
        let mut limits = if cfg!(target_os = "emscripten") {
            adapter.limits()
        } else {
            wgpu::Limits::default().using_resolution(adapter.limits())
        };
        let ray_query = ray_tracing && adapter.features().contains(wgpu::Features::EXPERIMENTAL_RAY_QUERY);
        if ray_query {
            features |= wgpu::Features::EXPERIMENTAL_RAY_QUERY;
            limits = limits.using_minimum_supported_acceleration_structure_values();
            // HLSL ray query kernels go to the device as DXC compiled them (naga cannot read them).
            features |= adapter.features() & wgpu::Features::PASSTHROUGH_SHADERS;
        }
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("ZEngine"),
            required_features: features,
            required_limits: limits,
            // SAFETY: only the ray query features are experimental; asked for by the project's setting.
            experimental_features: if ray_query {
                unsafe { wgpu::ExperimentalFeatures::enabled() }
            } else {
                wgpu::ExperimentalFeatures::disabled()
            },
            ..Default::default()
        }))
        .map_err(|e| format!("cannot create the GPU device: {e}"))?;
        if ray_query {
            zengine_core::log_info!("Ray tracing: ray queries on");
        } else if ray_tracing {
            zengine_core::log_warn!("Ray tracing: this GPU or graphics API has no ray queries (DX12 needs DXC)");
        }
        let info = adapter.get_info();
        zengine_core::log_info!("GPU: {} ({:?}, {:?})", info.name, info.backend, info.device_type);
        Ok(Arc::new(Gpu { instance, adapter, device, queue }))
    }

    pub fn new_instance() -> wgpu::Instance {
        wgpu::Instance::new(instance_descriptor(None, RAY_TRACING.load(Ordering::Relaxed)))
    }

    /// An instance for the primary backends with DX12 compiling with DXC when it can be found: FXC takes about a minute
    /// over the loops of a long compute shader.
    pub fn new_instance_for_compute() -> wgpu::Instance {
        wgpu::Instance::new(instance_descriptor(None, true))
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
            let desc = instance_descriptor(Some(api.backend().into()), RAY_TRACING.load(Ordering::Relaxed));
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
        match Self::new(Self::new_instance(), None) {
            // Without D3D12 / Vulkan / Metal: OpenGL.
            Err(e) if std::env::var_os("WGPU_BACKEND").is_none() => {
                Self::headless_api(GraphicsApi::OpenGL).map_err(|gl| format!("{e}; OpenGL: {gl}"))
            }
            r => r,
        }
    }

    /// A device without a window on `api` (tools, tests).
    pub fn headless_api(api: GraphicsApi) -> Result<Arc<Gpu>, String> {
        let ray_tracing = RAY_TRACING.load(Ordering::Relaxed);
        Self::new_with(
            wgpu::Instance::new(instance_descriptor(Some(api.backend().into()), ray_tracing)),
            None,
            ray_tracing,
        )
    }

    /// A device without a window with ray queries when the adapter has them (tests).
    pub fn headless_ray_tracing() -> Result<Arc<Gpu>, String> {
        Self::new_with(wgpu::Instance::new(instance_descriptor(None, true)), None, true)
    }

    /// The device has ray queries (inline ray tracing in compute shaders).
    pub fn ray_tracing(&self) -> bool {
        self.has(wgpu::Features::EXPERIMENTAL_RAY_QUERY)
    }

    pub fn has(&self, f: wgpu::Features) -> bool {
        self.device.features().contains(f)
    }
}
