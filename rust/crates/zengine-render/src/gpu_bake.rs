//! Baking global illumination on the GPU (Unity's Progressive GPU): `shaders/bake.hlsl` traces what a
//! [`zengine_gi::BakeJob`] asks for over the BVH of its scene, in compute shaders on any DX12, Vulkan or Metal GPU
//! (no ray tracing hardware needed), on wgpu or the engine's own D3D12 backend (backlog G-1).
//!
//! The baker has a device of its own, not the one the editor draws with: it can ask for the buffer sizes a large scene
//! needs, it works while the editor runs on OpenGL, and a device lost to it costs a bake, not the editor (the job goes
//! on on the CPU). Dispatches are kept short by measuring them, since drivers reset a GPU that does not answer for
//! about two seconds and the rest of the machine waits for it meanwhile.

use std::sync::atomic::Ordering;
#[cfg(target_os = "emscripten")]
use std::sync::{Arc, Mutex};
use std::time::Instant;

use bytemuck::{Pod, Zeroable};
#[cfg(target_os = "emscripten")]
use wgpu::util::DeviceExt;
use zengine_gi::{BakeScene, ProbeSum, RayTracer, TexelSum, TracePass, TracerFactory};
use zengine_math::Vec3;

// The baker runs on the platform's own backend: the two have one interface.
#[cfg(windows)]
use crate::d3d12 as gpu;
use crate::dxc::Stage;
#[cfg(target_os = "emscripten")]
use crate::gpu::Gpu;
#[cfg(target_os = "emscripten")]
use crate::program::build_stage;
#[cfg(not(target_os = "emscripten"))]
use crate::rhi::{BufferRange, BufferUsage};
#[cfg(not(windows))]
use crate::vulkan as gpu;
use gpu::Bind;

/// HLSL, compiled through the shader cache: baking needs DXC (the editor and `zengine` have it), and the engine's own
/// backends take it as they take the renderer's shaders.
const SOURCE: &str = include_str!("../shaders/bake.hlsl");

/// How long a dispatch should take, seconds.
const TARGET: f64 = 0.05;
/// Rays of the first dispatch: little enough for any GPU and scene.
const FIRST_BUDGET: f64 = 4096.0;
/// Most probes or texels of a dispatch.
const MOST_UNITS: usize = 1 << 20;
/// Probes or texels of a dispatch at the least, while dispatches are short. The time of a dispatch narrower than the GPU
/// is that of its slowest group, whatever the number of rays: narrowing it further would only waste the GPU.
const WIDE: f64 = 4096.0;
/// Most rays per probe or texel of a dispatch: where a dispatch reaches expensive surfaces after cheap ones (the rays of
/// a wall's outside end at once) it is still short.
const MOST_RAYS: u32 = 64;

#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
struct Params {
    first: u32,
    count: u32,
    ray_start: u32,
    ray_count: u32,
    pass_rays: u32,
    pass_index: u32,
    batch: u32,
    bounces: u32,
    node_count: u32,
    light_count: u32,
    max_bounced: f32,
    pad: u32,
    ambient: [f32; 3],
    pad1: u32,
}

#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
struct GpuNode {
    min: [f32; 3],
    first: u32,
    max: [f32; 3],
    count: u32,
}

#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
struct GpuTri {
    p0: [f32; 3],
    id: u32,
    e1: [f32; 3],
    surface: u32,
    e2: [f32; 3],
    pad0: u32,
    n0: [f32; 3],
    pad1: u32,
    n1: [f32; 3],
    pad2: u32,
    n2: [f32; 3],
    pad3: u32,
}

#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
struct GpuSurface {
    albedo: [f32; 3],
    double_sided: u32,
    emission: [f32; 3],
    pad: u32,
}

#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
struct GpuLight {
    position: [f32; 3],
    kind: i32,
    direction: [f32; 3],
    range: f32,
    right: [f32; 3],
    cos_half: f32,
    up: [f32; 3],
    size: f32,
    color: [f32; 3],
    shadows: u32,
    area: [f32; 2],
    mode: u32,
    inverse_square: u32,
    cos_inner: f32,
    /// `BakeLight::bounces`.
    bounces: u32,
    pad: [u32; 2],
}

#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
struct Unit {
    position: [f32; 4],
    normal: [f32; 4],
}

// The layouts of bake.hlsl: its cbuffer packs `ambient` at 48, its structured buffers are tightly packed.
const _: () = assert!(size_of::<Params>() == 64 && size_of::<GpuNode>() == 32 && size_of::<GpuTri>() == 96);
const _: () = assert!(size_of::<GpuSurface>() == 32 && size_of::<GpuLight>() == 112 && size_of::<Unit>() == 32);

fn v3(v: Vec3) -> [f32; 3] {
    [v.x, v.y, v.z]
}

fn unit(position: Vec3, normal: Vec3) -> Unit {
    Unit { position: [position.x, position.y, position.z, 0.0], normal: [normal.x, normal.y, normal.z, 0.0] }
}

/// The kernels of bake.hlsl.
#[derive(Clone, Copy)]
enum Kernel {
    Probes,
    Texels,
    ProbeDirect,
    TexelDirect,
    Hits,
}

const KERNELS: [&str; 5] = ["probes", "texels", "probe_direct", "texel_direct", "hits"];

/// One pass of a kernel over units, as the dispatches need it.
struct Run<'a> {
    kernel: Kernel,
    /// vec4s of output per unit.
    stride: usize,
    units: &'a [Unit],
    /// Rays per unit, 1 for kernels that do not trace by the ray.
    rays: u32,
    pass: u32,
    batch: u32,
    bounces: u32,
    /// `TracePass::max_bounced`.
    max_bounced: f32,
    cancel: Option<&'a std::sync::atomic::AtomicBool>,
    advance: Option<&'a dyn Fn(usize)>,
}

/// The scene as bake.hlsl reads it.
struct GpuScene {
    nodes: Vec<GpuNode>,
    tris: Vec<GpuTri>,
    surfaces: Vec<GpuSurface>,
    lights: Vec<GpuLight>,
}

impl GpuScene {
    fn new(scene: &BakeScene) -> GpuScene {
        let bvh = &scene.bvh;
        let nodes = bvh
            .nodes()
            .iter()
            .map(|n| GpuNode { min: v3(n.bounds.min), first: n.first, max: v3(n.bounds.max), count: n.count })
            .collect();
        let tris = bvh
            .order()
            .iter()
            .map(|&id| {
                let (t, n, i) = (&bvh.triangles()[id as usize], &scene.normals[id as usize], id as usize);
                GpuTri {
                    p0: v3(t.p[0]),
                    id,
                    e1: v3(t.p[1] - t.p[0]),
                    surface: scene.surface_of[i],
                    e2: v3(t.p[2] - t.p[0]),
                    pad0: 0,
                    n0: v3(n[0]),
                    pad1: 0,
                    n1: v3(n[1]),
                    pad2: 0,
                    n2: v3(n[2]),
                    pad3: 0,
                }
            })
            .collect();
        let surfaces = scene
            .surfaces
            .iter()
            .map(|s| GpuSurface { albedo: s.albedo, double_sided: s.double_sided as u32, emission: s.emission, pad: 0 })
            .collect();
        let lights = scene
            .lights
            .iter()
            .map(|l| GpuLight {
                position: v3(l.position),
                kind: l.kind,
                direction: v3(l.direction),
                range: l.range,
                right: v3(l.right),
                cos_half: l.cos_half,
                up: v3(l.up),
                size: l.size,
                color: l.color,
                shadows: l.shadows as u32,
                area: l.area,
                mode: match l.mode {
                    zengine_gi::LightMode::Realtime => 0,
                    zengine_gi::LightMode::Mixed => 1,
                    zengine_gi::LightMode::Baked => 2,
                },
                inverse_square: l.inverse_square as u32,
                cos_inner: l.cos_inner,
                bounces: l.bounces as u32,
                pad: [0; 2],
            })
            .collect();
        GpuScene { nodes, tris, surfaces, lights }
    }
}

/// Where a baker traces: a wgpu device of its own, or a device of the engine's own D3D12 backend (backlog G-1).
enum Backend {
    #[cfg(target_os = "emscripten")]
    Wgpu(WgpuBaker),
    #[cfg(not(target_os = "emscripten"))]
    D3d12(D3d12Baker),
}

/// The buffers of one [`Run`]: its units, its output and the copy the output is read back from.
enum RunBuffers {
    #[cfg(target_os = "emscripten")]
    Wgpu(WgpuRun),
    #[cfg(not(target_os = "emscripten"))]
    D3d12(D3d12Run),
}

/// A scene on the GPU, ready to trace.
pub struct GpuBaker {
    backend: Backend,
    base: Params,
    /// Rays a dispatch can take within [`TARGET`]: of paths, and of the direct light (64 shadow rays per sized light).
    budgets: [f64; 2],
}

impl GpuBaker {
    /// Uploads `scene`; an error when there is no GPU that can do it (a software one would be slower than the CPU). On
    /// the engine's own D3D12 backend on Windows (`ZENGINE_D3D12_DEBUG=1` adds the debug layer), else on wgpu.
    pub fn new(scene: &BakeScene) -> Result<GpuBaker, String> {
        #[cfg(windows)]
        {
            Self::new_own(scene, crate::renderer::d3d12_debug())
        }
        #[cfg(all(not(windows), not(target_os = "emscripten")))]
        {
            Self::new_own(scene, crate::renderer::vulkan_debug())
        }
        #[cfg(target_os = "emscripten")]
        {
            Self::new_wgpu(scene)
        }
    }

    /// [`GpuBaker::new`] on a wgpu device of its own.
    #[cfg(target_os = "emscripten")]
    pub fn new_wgpu(scene: &BakeScene) -> Result<GpuBaker, String> {
        let g = GpuScene::new(scene);
        Ok(Self::with(Backend::Wgpu(WgpuBaker::new(&g)?), scene, &g))
    }

    /// [`GpuBaker::new`] on a device of the engine's own D3D12 backend, with its debug layer if `debug`.
    #[cfg(windows)]
    pub fn new_d3d12(scene: &BakeScene, debug: bool) -> Result<GpuBaker, String> {
        Self::new_own(scene, debug)
    }

    /// [`GpuBaker::new`] on a device of the platform's own backend (D3D12 on Windows, Vulkan elsewhere), with its
    /// debug layer if `debug`.
    pub fn new_own(scene: &BakeScene, debug: bool) -> Result<GpuBaker, String> {
        let g = GpuScene::new(scene);
        Ok(Self::with(Backend::D3d12(D3d12Baker::new(&g, debug)?), scene, &g))
    }

    fn with(backend: Backend, scene: &BakeScene, g: &GpuScene) -> GpuBaker {
        let base = Params {
            first: 0,
            count: 0,
            ray_start: 0,
            ray_count: 0,
            pass_rays: 0,
            pass_index: 0,
            batch: 0,
            bounces: 0,
            node_count: g.nodes.len() as u32,
            light_count: g.lights.len() as u32,
            max_bounced: f32::INFINITY,
            pad: 0,
            ambient: scene.ambient,
            pad1: 0,
        };
        GpuBaker { backend, base, budgets: [FIRST_BUDGET; 2] }
    }

    /// Whether the baker runs on the engine's own D3D12 backend.
    pub fn is_own_d3d12(&self) -> bool {
        cfg!(windows)
    }

    /// What the D3D12 debug layer reported (nothing on wgpu or without the layer).
    pub fn debug_messages(&self) -> Vec<String> {
        #[cfg(not(target_os = "emscripten"))]
        {
            let Backend::D3d12(b) = &self.backend;
            b.device.debug_messages()
        }
        #[cfg(target_os = "emscripten")]
        Vec::new()
    }

    /// The nearest hit of each ray (origin, direction): distance and triangle index of the scene. The traversal alone
    /// (tests).
    pub fn closest_hits(&mut self, rays: &[(Vec3, Vec3)]) -> Result<Vec<Option<(f32, u32)>>, String> {
        let units: Vec<Unit> = rays.iter().map(|&(o, d)| unit(o, d)).collect();
        let mut hits = vec![None; rays.len()];
        self.run(
            &Run {
                kernel: Kernel::Hits,
                stride: 1,
                units: &units,
                rays: 1,
                pass: 0,
                batch: 0,
                bounces: 0,
                max_bounced: f32::INFINITY,
                cancel: None,
                advance: None,
            },
            |first, out| {
                for (h, o) in hits[first..].iter_mut().zip(out) {
                    *h = (o[0] >= 0.0).then_some((o[0], o[1] as u32));
                }
            },
        )?;
        Ok(hits)
    }

    /// Dispatches `run` until every unit has all its rays; `out(first unit, output)` per dispatch. Ok(false) when
    /// cancelled.
    fn run(&mut self, run: &Run<'_>, mut out: impl FnMut(usize, &[[f32; 4]])) -> Result<bool, String> {
        if run.units.is_empty() {
            return Ok(true);
        }
        let n = run.units.len();
        let size = (n.min(MOST_UNITS) * run.stride * size_of::<[f32; 4]>()) as u64;
        let buffers = match &mut self.backend {
            #[cfg(target_os = "emscripten")]
            Backend::Wgpu(b) => RunBuffers::Wgpu(b.buffers(run.units, size)),
            #[cfg(not(target_os = "emscripten"))]
            Backend::D3d12(b) => RunBuffers::D3d12(b.buffers(run.units, size)?),
        };
        let budget = matches!(run.kernel, Kernel::ProbeDirect | Kernel::TexelDirect) as usize;
        let (mut traced, mut reported, mut ray) = (0u64, 0usize, 0u32);
        while ray < run.rays {
            let step = ((self.budgets[budget] / WIDE.min(n as f64)) as u32).clamp(1, MOST_RAYS.min(run.rays - ray));
            let mut first = 0;
            while first < n {
                if run.cancel.is_some_and(|c| c.load(Ordering::SeqCst)) {
                    return Ok(false);
                }
                // Below WIDE the budget is what a dispatch that took too long left: then narrow, whatever it wastes.
                let budgeted = self.budgets[budget];
                let wanted = if budgeted < WIDE { budgeted / step as f64 } else { (budgeted / step as f64).max(WIDE) };
                let count = (wanted as usize).clamp(1, (n - first).min(MOST_UNITS));
                let start = Instant::now();
                let params = Params {
                    first: first as u32,
                    count: count as u32,
                    ray_start: ray,
                    ray_count: step,
                    pass_rays: run.rays,
                    pass_index: run.pass,
                    batch: run.batch,
                    bounces: run.bounces,
                    max_bounced: run.max_bounced,
                    ..self.base
                };
                let bytes = (count * run.stride * size_of::<[f32; 4]>()) as u64;
                let mut read = |data: &[[f32; 4]]| out(first, data);
                match (&mut self.backend, &buffers) {
                    #[cfg(target_os = "emscripten")]
                    (Backend::Wgpu(b), RunBuffers::Wgpu(r)) => {
                        b.dispatch(r, run.kernel, &params, count, bytes, &mut read)?
                    }
                    #[cfg(not(target_os = "emscripten"))]
                    (Backend::D3d12(b), RunBuffers::D3d12(r)) => {
                        b.dispatch(r, run.kernel, &params, count, bytes, &mut read)?
                    }
                }
                // Towards the target, but never much more at once: scenes get slower where the rays go next.
                let seconds = start.elapsed().as_secs_f64().max(1e-4);
                let rate = (TARGET / seconds).clamp(0.25, 2.0);
                let least = if seconds < 4.0 * TARGET { WIDE } else { 32.0 };
                self.budgets[budget] = (self.budgets[budget] * rate).clamp(least, 1e9);
                first += count;
                traced += count as u64 * step as u64;
                if let Some(advance) = run.advance {
                    let whole = (traced / run.rays as u64) as usize;
                    advance(whole - reported);
                    reported = whole;
                }
            }
            ray += step;
        }
        Ok(true)
    }
}

/// The baker's wgpu device. It is a device of its own, not the one the editor draws with: it can ask for the buffer
/// sizes a large scene needs, it works while the editor runs on OpenGL, and a device lost to it costs a bake, not the
/// editor (the job goes on on the CPU).
#[cfg(target_os = "emscripten")]
struct WgpuBaker {
    device: wgpu::Device,
    queue: wgpu::Queue,
    layout: wgpu::BindGroupLayout,
    pipelines: Vec<wgpu::ComputePipeline>,
    params: wgpu::Buffer,
    nodes: wgpu::Buffer,
    tris: wgpu::Buffer,
    surfaces: wgpu::Buffer,
    lights: wgpu::Buffer,
    /// The first error the device reported outside an error scope (a lost device, memory running out).
    error: Arc<Mutex<Option<String>>>,
}

#[cfg(target_os = "emscripten")]
struct WgpuRun {
    group: wgpu::BindGroup,
    output: wgpu::Buffer,
    staging: wgpu::Buffer,
}

#[cfg(target_os = "emscripten")]
impl WgpuBaker {
    #[cfg(target_os = "emscripten")]
    fn new(g: &GpuScene) -> Result<WgpuBaker, String> {
        let instance = Gpu::new_instance();
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            force_fallback_adapter: false,
            compatible_surface: None,
            apply_limit_buckets: false,
        }))
        .map_err(|e| format!("no GPU adapter: {e}"))?;
        let info = adapter.get_info();
        if info.device_type == wgpu::DeviceType::Cpu || info.backend == wgpu::Backend::Gl {
            return Err(format!("{} ({:?}) cannot bake", info.name, info.backend));
        }
        let most = adapter.limits();
        let limits = wgpu::Limits {
            max_storage_buffer_binding_size: most.max_storage_buffer_binding_size,
            max_buffer_size: most.max_buffer_size,
            ..wgpu::Limits::default()
        };
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("ZEngine baker"),
            required_limits: limits,
            ..Default::default()
        }))
        .map_err(|e| format!("cannot create the GPU device: {e}"))?;
        let error = Arc::new(Mutex::new(None));
        let sink = error.clone();
        device.on_uncaptured_error(Arc::new(move |e| {
            let mut slot = sink.lock().unwrap_or_else(|p: std::sync::PoisonError<_>| p.into_inner());
            slot.get_or_insert_with(|| e.to_string());
        }));

        let most_binding = device.limits().max_storage_buffer_binding_size;
        if g.tris.len() as u64 * size_of::<GpuTri>() as u64 > most_binding {
            return Err(format!("{} triangles do not fit in a buffer of {most_binding} bytes", g.tris.len()));
        }

        let storage = |binding: u32, read_only: bool| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Storage { read_only },
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("baker"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                storage(1, true),
                storage(2, true),
                storage(3, true),
                storage(4, true),
                storage(5, true),
                storage(6, false),
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("baker"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let shaders: Result<Vec<_>, String> =
            KERNELS.iter().map(|&entry| build_stage(&device, SOURCE, entry, Stage::Compute, &[])).collect();
        let pipelines = shaders.map(|shaders| {
            KERNELS
                .iter()
                .zip(&shaders)
                .map(|(&entry, shader)| {
                    device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                        label: Some(entry),
                        layout: Some(&pipeline_layout),
                        module: &shader.module,
                        entry_point: Some(entry),
                        compilation_options: Default::default(),
                        cache: None,
                    })
                })
                .collect::<Vec<_>>()
        });
        // Popped before any return: a compile failure leaves no scope behind on the device.
        let invalid = pollster::block_on(scope.pop());
        let pipelines = pipelines.map_err(|e| format!("bake.hlsl: {e}"))?;
        if let Some(e) = invalid {
            return Err(format!("bake.hlsl: {e}"));
        }

        let buffer = |label, contents: &[u8]| {
            // A binding cannot be empty (a scene with no lights or no geometry).
            let contents = if contents.is_empty() { &[0u8; 96][..] } else { contents };
            device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some(label),
                contents,
                usage: wgpu::BufferUsages::STORAGE,
            })
        };
        let baker = WgpuBaker {
            params: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("baker params"),
                size: size_of::<Params>() as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            nodes: buffer("baker nodes", bytemuck::cast_slice(&g.nodes)),
            tris: buffer("baker triangles", bytemuck::cast_slice(&g.tris)),
            surfaces: buffer("baker surfaces", bytemuck::cast_slice(&g.surfaces)),
            lights: buffer("baker lights", bytemuck::cast_slice(&g.lights)),
            layout,
            pipelines,
            error,
            device,
            queue,
        };
        zengine_core::log_info!("Baking on {} ({:?})", info.name, info.backend);
        Ok(baker)
    }

    /// The buffers of a run of `units` with `size` bytes of output.
    #[cfg(target_os = "emscripten")]
    fn buffers(&self, units: &[Unit], size: u64) -> WgpuRun {
        let units = self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("baker units"),
            contents: bytemuck::cast_slice(units),
            usage: wgpu::BufferUsages::STORAGE,
        });
        let output = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("baker output"),
            size,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let staging = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("baker readback"),
            size,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("baker"),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: self.params.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: self.nodes.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 2, resource: self.tris.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 3, resource: self.surfaces.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 4, resource: self.lights.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 5, resource: units.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 6, resource: output.as_entire_binding() },
            ],
        });
        WgpuRun { group, output, staging }
    }

    /// One dispatch of `kernel` over `count` units, its first `bytes` of output to `read`.
    #[cfg(target_os = "emscripten")]
    fn dispatch(
        &mut self,
        r: &WgpuRun,
        kernel: Kernel,
        params: &Params,
        count: usize,
        bytes: u64,
        read: &mut dyn FnMut(&[[f32; 4]]),
    ) -> Result<(), String> {
        self.queue.write_buffer(&self.params, 0, bytemuck::bytes_of(params));
        let mut enc = self.device.create_command_encoder(&Default::default());
        {
            let mut pass = enc.begin_compute_pass(&Default::default());
            pass.set_pipeline(&self.pipelines[kernel as usize]);
            pass.set_bind_group(0, &r.group, &[]);
            pass.dispatch_workgroups((count as u32).div_ceil(32), 1, 1);
        }
        enc.copy_buffer_to_buffer(&r.output, 0, &r.staging, 0, bytes);
        self.queue.submit([enc.finish()]);
        let slice = r.staging.slice(..bytes);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |r| {
            let _ = tx.send(r);
        });
        let _ = self.device.poll(wgpu::PollType::wait_indefinitely());
        if let Some(e) = self.error.lock().unwrap_or_else(|p| p.into_inner()).take() {
            return Err(e);
        }
        match rx.recv() {
            Ok(Ok(())) => {}
            Ok(Err(e)) => return Err(e.to_string()),
            Err(e) => return Err(e.to_string()),
        }
        let view = slice.get_mapped_range().map_err(|e| e.to_string())?;
        read(bytemuck::cast_slice(&view));
        drop(view);
        r.staging.unmap();
        Ok(())
    }
}

/// The baker on a device of the engine's own D3D12 backend: also a device of its own, for the same reasons. The
/// kernels are bake.hlsl compiled to DXIL in the registers of the root signature.
#[cfg(not(target_os = "emscripten"))]
struct D3d12Baker {
    device: gpu::Device,
    pipelines: Vec<gpu::Pipeline>,
    nodes: Structured,
    tris: Structured,
    surfaces: Structured,
    lights: Structured,
}

/// A structured buffer and the range its view takes.
#[cfg(not(target_os = "emscripten"))]
struct Structured {
    buffer: gpu::Buffer,
    range: BufferRange,
}

#[cfg(not(target_os = "emscripten"))]
impl Structured {
    fn bind(&self) -> Bind<'_> {
        Bind::Buffer(&self.buffer, self.range)
    }
}

#[cfg(not(target_os = "emscripten"))]
struct D3d12Run {
    units: Structured,
    output: Structured,
    staging: gpu::Buffer,
}

/// A buffer of `data` (one zeroed element of `stride` bytes when empty: a view cannot be) recorded into `list`.
#[cfg(not(target_os = "emscripten"))]
fn structured(
    device: &gpu::Device,
    list: &mut gpu::CommandList,
    data: &[u8],
    stride: usize,
) -> Result<Structured, String> {
    let zero = vec![0u8; stride];
    let data = if data.is_empty() { &zero[..] } else { data };
    let buffer = device.create_buffer(data.len() as u64, BufferUsage::READ)?;
    list.write_buffer(&buffer, 0, data)?;
    Ok(Structured { buffer, range: BufferRange { offset: 0, size: data.len() as u64, stride: stride as u32 } })
}

#[cfg(not(target_os = "emscripten"))]
impl D3d12Baker {
    fn new(g: &GpuScene, debug: bool) -> Result<D3d12Baker, String> {
        let device = gpu::Device::new(debug).map_err(|e| format!("cannot bake on {}: {e}", gpu::NAME))?;
        let pipelines = KERNELS
            .iter()
            .map(|&entry| {
                let (code, _) = gpu::compile_stage(SOURCE, entry, Stage::Compute, &[])?;
                device.create_compute_pipeline(&code)
            })
            .collect::<Result<Vec<_>, String>>()
            .map_err(|e| format!("bake.hlsl: {e}"))?;
        let mut list = device.command_list()?;
        let nodes = structured(&device, &mut list, bytemuck::cast_slice(&g.nodes), size_of::<GpuNode>())?;
        let tris = structured(&device, &mut list, bytemuck::cast_slice(&g.tris), size_of::<GpuTri>())?;
        let surfaces = structured(&device, &mut list, bytemuck::cast_slice(&g.surfaces), size_of::<GpuSurface>())?;
        let lights = structured(&device, &mut list, bytemuck::cast_slice(&g.lights), size_of::<GpuLight>())?;
        device.submit(list)?;
        zengine_core::log_info!("Baking on {} (the engine's own {})", device.name, gpu::NAME);
        Ok(D3d12Baker { device, pipelines, nodes, tris, surfaces, lights })
    }

    /// The buffers of a run of `units` with `size` bytes of output.
    fn buffers(&self, units: &[Unit], size: u64) -> Result<D3d12Run, String> {
        let mut list = self.device.command_list()?;
        let units = structured(&self.device, &mut list, bytemuck::cast_slice(units), size_of::<Unit>())?;
        self.device.submit(list)?;
        let output = self.device.create_buffer(size, BufferUsage::STORAGE)?;
        let stride = size_of::<[f32; 4]>() as u32;
        let output = Structured { buffer: output, range: BufferRange { offset: 0, size, stride } };
        let staging = self.device.create_buffer(size, BufferUsage::MAP_READ)?;
        Ok(D3d12Run { units, output, staging })
    }

    /// One dispatch of `kernel` over `count` units, its first `bytes` of output to `read`.
    fn dispatch(
        &mut self,
        r: &D3d12Run,
        kernel: Kernel,
        params: &Params,
        count: usize,
        bytes: u64,
        read: &mut dyn FnMut(&[[f32; 4]]),
    ) -> Result<(), String> {
        let mut list = self.device.command_list()?;
        list.set_pipeline(&self.pipelines[kernel as usize]);
        list.set_constants(0, bytemuck::bytes_of(params))?;
        let srvs = [self.nodes.bind(), self.tris.bind(), self.surfaces.bind(), self.lights.bind(), r.units.bind()];
        list.set_resources(&srvs)?;
        list.set_storage(&[r.output.bind()])?;
        list.dispatch((count as u32).div_ceil(32), 1, 1);
        list.copy_buffer(&r.output.buffer, 0, &r.staging, 0, bytes);
        self.device.submit(list)?;
        // Only what the dispatch wrote: the staging buffer has room for the largest.
        let data = self.device.read_buffer_start(&r.staging, bytes)?;
        // Read back as bytes: copied out into floats, whatever the alignment.
        let out: Vec<[f32; 4]> = bytemuck::pod_collect_to_vec(&data);
        read(&out);
        Ok(())
    }
}

impl RayTracer for GpuBaker {
    fn trace_probes(&mut self, at: &[Vec3], pass: &TracePass<'_>, sums: &mut [ProbeSum]) -> Result<bool, String> {
        let units: Vec<Unit> = at.iter().map(|&p| unit(p, Vec3::ZERO)).collect();
        let base = Run {
            kernel: Kernel::Probes,
            stride: 4,
            units: &units,
            rays: pass.rays,
            pass: pass.pass,
            batch: pass.batch,
            bounces: pass.bounces,
            max_bounced: pass.max_bounced,
            cancel: Some(pass.cancel),
            advance: Some(pass.advance),
        };
        if pass.pass == 0 {
            let direct = Run { kernel: Kernel::ProbeDirect, rays: 1, advance: None, ..base };
            let done = self.run(&direct, |first, out| {
                for (s, o) in sums[first..].iter_mut().zip(out.as_chunks::<4>().0) {
                    for (d, c) in s.direct.as_chunks_mut::<4>().0.iter_mut().zip(o) {
                        *d = *c;
                    }
                }
            })?;
            if !done {
                return Ok(false);
            }
        }
        // The rays of a probe can come in several dispatches, each adding to its sums.
        let done = self.run(&base, |first, out| {
            for (s, o) in sums[first..].iter_mut().zip(out.as_chunks::<4>().0) {
                for (sum, v) in s.sum.iter_mut().zip(o.as_flattened()) {
                    *sum += *v as f64;
                }
                s.back += o[3][0] as u32;
            }
        })?;
        if done {
            for s in sums.iter_mut() {
                s.rays += pass.rays;
            }
        }
        Ok(done)
    }

    fn trace_texels(
        &mut self,
        at: &[zengine_gi::Texel],
        pass: &TracePass<'_>,
        sums: &mut [TexelSum],
    ) -> Result<bool, String> {
        // A little off the surface, as on the CPU (rays from a texel at a wall must not start behind it).
        let units: Vec<Unit> =
            at.iter().map(|t| unit(t.position + t.normal * (t.size * 0.25).clamp(1e-3, 0.05), t.normal)).collect();
        let base = Run {
            kernel: Kernel::Texels,
            stride: 1,
            units: &units,
            rays: pass.rays,
            pass: pass.pass,
            batch: pass.batch,
            bounces: pass.bounces,
            max_bounced: pass.max_bounced,
            cancel: Some(pass.cancel),
            advance: Some(pass.advance),
        };
        if pass.pass == 0 {
            let direct = Run { kernel: Kernel::TexelDirect, rays: 1, advance: None, ..base };
            let done = self.run(&direct, |first, out| {
                for (s, o) in sums[first..].iter_mut().zip(out) {
                    s.direct = [o[0], o[1], o[2]];
                }
            })?;
            if !done {
                return Ok(false);
            }
        }
        let done = self.run(&base, |first, out| {
            for (s, o) in sums[first..].iter_mut().zip(out) {
                for (sum, v) in s.sum.iter_mut().zip(o) {
                    *sum += *v as f64;
                }
                s.back += o[3] as u32;
            }
        })?;
        if done {
            for s in sums.iter_mut() {
                s.rays += pass.rays;
            }
        }
        Ok(done)
    }
}

/// What [`zengine_gi::BakeJob::start_on`] takes to bake on the GPU.
pub fn tracer() -> TracerFactory {
    Box::new(|scene| Ok(Box::new(GpuBaker::new(scene)?) as Box<dyn RayTracer>))
}
