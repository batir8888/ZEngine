//! The wgpu device: one per process, shared by every renderer, window surface and offscreen target.

#[cfg(target_os = "emscripten")]
use std::path::PathBuf;
#[cfg(target_os = "emscripten")]
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

/// Optional features used when the adapter has them (each has a fallback).
#[cfg(target_os = "emscripten")]
const WANTED: wgpu::Features = wgpu::Features::TEXTURE_COMPRESSION_BC
    .union(wgpu::Features::TEXTURE_COMPRESSION_ETC2)
    .union(wgpu::Features::TEXTURE_COMPRESSION_ASTC)
    .union(wgpu::Features::ADDRESS_MODE_CLAMP_TO_BORDER)
    .union(wgpu::Features::POLYGON_MODE_LINE)
    .union(wgpu::Features::TIMESTAMP_QUERY)
    .union(wgpu::Features::TIMESTAMP_QUERY_INSIDE_PASSES)
    .union(wgpu::Features::INDIRECT_FIRST_INSTANCE);

/// Devices made from now on ask for ray queries (the project's Ray Tracing setting).
static RAY_TRACING: AtomicBool = AtomicBool::new(false);
/// wgpu devices made in this process.
static DEVICES: AtomicU64 = AtomicU64::new(0);

/// wgpu devices made in this process so far (a renderer on the engine's own backend makes none).
pub fn devices_made() -> u64 {
    DEVICES.load(Ordering::Relaxed)
}

/// Asks the devices made from now on for ray queries (inline ray tracing in compute shaders), on DX12 and Vulkan
/// adapters that have them. On DX12 they need DXC (see [`instance_descriptor`]).
pub fn request_ray_tracing(on: bool) {
    RAY_TRACING.store(on, Ordering::Relaxed);
}

/// Whether devices made from now on ask for ray queries ([`request_ray_tracing`]).
pub fn ray_tracing_requested() -> bool {
    RAY_TRACING.load(Ordering::Relaxed)
}

/// The DXC library wgpu's DX12 backend can load: next to the executable (`dxc/bin/x64`) or by the DXC in use.
#[cfg(target_os = "emscripten")]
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

/// An instance descriptor for `backends` (None: from `WGPU_BACKEND`, else the primary ones). wgpu compiles DX12
/// pipelines from HLSL at their first use, in every run: DXC takes about 2 s over the first frame where FXC takes
/// 30 s to 2 min, so DXC is asked for when its library is found (`WGPU_DX12_COMPILER` chooses another). wgpu's DX12 is
/// only the reference of the tests of the own backend.
#[cfg(target_os = "emscripten")]
fn instance_descriptor(backends: Option<wgpu::Backends>) -> wgpu::InstanceDescriptor {
    let mut desc = wgpu::InstanceDescriptor::new_without_display_handle().with_env();
    match backends {
        Some(b) => desc.backends = b,
        None if std::env::var_os("WGPU_BACKEND").is_none() => desc.backends = wgpu::Backends::PRIMARY,
        None => {}
    }
    // wgpu's validation turns the D3D12 debug layer on for the whole process, which removes the devices of the engine's
    // own backend made before it: D3D12CreateDevice gives one device per adapter and process.
    if cfg!(windows) {
        desc.flags.remove(wgpu::InstanceFlags::VALIDATION | wgpu::InstanceFlags::GPU_BASED_VALIDATION);
    }
    if std::env::var_os("WGPU_DX12_COMPILER").is_none()
        && let Some(dll) = dxcompiler_dll()
    {
        desc.backend_options.dx12.shader_compiler =
            wgpu::Dx12Compiler::DynamicDxc { dxc_path: dll.to_string_lossy().into_owned() };
    }
    desc
}

/// A graphics API the renderer runs on (the editor's Preferences list them in priority order).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum GraphicsApi {
    /// Direct3D 12 on the engine's own backend (Windows; backlog G-1). wgpu never sees it.
    D3D12,
    Vulkan,
    /// WebGL 2 in web builds (native builds have it in tests only, which check what web builds run on).
    OpenGL,
    /// WebGPU in web builds, on the engine's own backend (backlog G-1); WebGL 2 is the fallback.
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

    /// wgpu's backend for this API (None: the engine's own backend).
    #[cfg(target_os = "emscripten")]
    pub fn backend(self) -> Option<wgpu::Backend> {
        match self {
            GraphicsApi::D3D12 => None,
            GraphicsApi::Vulkan => Some(wgpu::Backend::Vulkan),
            GraphicsApi::OpenGL => Some(wgpu::Backend::Gl),
            GraphicsApi::WebGpu => None,
        }
    }

    #[cfg(target_os = "emscripten")]
    pub fn from_backend(b: wgpu::Backend) -> Option<GraphicsApi> {
        ALL_APIS.into_iter().find(|g| g.backend() == Some(b))
    }
}

#[cfg(target_os = "emscripten")]
pub struct Gpu {
    pub instance: wgpu::Instance,
    pub adapter: wgpu::Adapter,
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
}

#[cfg(target_os = "emscripten")]
impl Gpu {
    /// A device for the platform's backend (D3D12 on Windows, Vulkan on Linux). `surface` makes the adapter able to present to it.
    #[cfg(target_os = "emscripten")]
    pub fn new(instance: wgpu::Instance, surface: Option<&wgpu::Surface<'_>>) -> Result<Arc<Gpu>, String> {
        Self::new_with(instance, surface, RAY_TRACING.load(Ordering::Relaxed))
    }

    /// [`Gpu::new`], with ray queries when `ray_tracing` and the adapter has them.
    #[cfg(target_os = "emscripten")]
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
        // The compressed families the device has: what Basis textures become.
        zengine_assets::import::set_gpu_compression(
            [
                (wgpu::Features::TEXTURE_COMPRESSION_BC, zengine_assets::import::GPU_BC),
                (wgpu::Features::TEXTURE_COMPRESSION_ETC2, zengine_assets::import::GPU_ETC2),
                (wgpu::Features::TEXTURE_COMPRESSION_ASTC, zengine_assets::import::GPU_ASTC),
            ]
            .into_iter()
            .filter(|&(f, _)| features.contains(f))
            .fold(0, |families, (_, bit)| families | bit),
        );
        let info = adapter.get_info();
        zengine_core::log_info!("GPU: {} ({:?}, {:?})", info.name, info.backend, info.device_type);
        DEVICES.fetch_add(1, Ordering::Relaxed);
        Ok(Arc::new(Gpu { instance, adapter, device, queue }))
    }

    #[cfg(target_os = "emscripten")]
    pub fn new_instance() -> wgpu::Instance {
        wgpu::Instance::new(instance_descriptor(None))
    }

    /// A device on the first API of `order` that works, falling back to the next ones, with the window surface
    /// `make_surface` creates for its instance. `WGPU_BACKEND` (or an empty `order`) picks the backend as
    /// [`Gpu::new_instance`] does.
    #[cfg(target_os = "emscripten")]
    pub fn with_priority(
        order: &[GraphicsApi],
        make_surface: impl Fn(&wgpu::Instance) -> Result<wgpu::Surface<'static>, String>,
    ) -> Result<(Arc<Gpu>, wgpu::Surface<'static>), String> {
        let open = |backends: Option<wgpu::Backends>| {
            let instance = wgpu::Instance::new(instance_descriptor(backends));
            make_surface(&instance).and_then(|s| Ok((Self::new(instance, Some(&s))?, s)))
        };
        if order.is_empty() || std::env::var_os("WGPU_BACKEND").is_some() {
            return open(None);
        }
        let mut errors = Vec::new();
        for (i, api) in order.iter().enumerate() {
            let Some(backend) = api.backend() else {
                errors.push(format!("{}: not a wgpu backend", api.name()));
                continue;
            };
            match open(Some(backend.into())) {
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
    #[cfg(target_os = "emscripten")]
    pub fn headless() -> Result<Arc<Gpu>, String> {
        Self::new(Self::new_instance(), None)
    }

    /// A device without a window on `api` (tools, tests).
    #[cfg(target_os = "emscripten")]
    pub fn headless_api(api: GraphicsApi) -> Result<Arc<Gpu>, String> {
        let backend = api.backend().ok_or_else(|| format!("{}: not a wgpu backend", api.name()))?;
        Self::new(wgpu::Instance::new(instance_descriptor(Some(backend.into()))), None)
    }

    /// A device without a window with ray queries when the adapter has them (tests).
    #[cfg(target_os = "emscripten")]
    pub fn headless_ray_tracing() -> Result<Arc<Gpu>, String> {
        Self::new_with(Self::new_instance(), None, true)
    }

    /// The graphics API and the adapter, as "D3D12 (NVIDIA GeForce RTX 4070)".
    pub fn description(&self) -> String {
        let info = self.adapter.get_info();
        let api =
            GraphicsApi::from_backend(info.backend).map_or_else(|| format!("{:?}", info.backend), |g| g.name().into());
        format!("{api} ({})", info.name)
    }

    /// The device has ray queries (inline ray tracing in compute shaders).
    #[cfg(target_os = "emscripten")]
    pub fn ray_tracing(&self) -> bool {
        self.has(wgpu::Features::EXPERIMENTAL_RAY_QUERY)
    }

    #[cfg(target_os = "emscripten")]
    pub fn has(&self, f: wgpu::Features) -> bool {
        self.device.features().contains(f)
    }
}
