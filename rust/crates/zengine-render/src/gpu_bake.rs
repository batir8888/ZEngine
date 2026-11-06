//! Baking global illumination on the GPU (Unity's Progressive GPU): `shaders/bake.hlsl` traces what a
//! [`zengine_gi::BakeJob`] asks for over the BVH of its scene, in compute shaders on any DX12, Vulkan or Metal GPU
//! (no ray tracing hardware needed).
//!
//! The baker has a device of its own, not the one the editor draws with: it can ask for the buffer sizes a large scene
//! needs, it works while the editor runs on OpenGL, and a device lost to it costs a bake, not the editor (the job goes
//! on on the CPU). Dispatches are kept short by measuring them, since drivers reset a GPU that does not answer for
//! about two seconds and the rest of the machine waits for it meanwhile.

use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use bytemuck::{Pod, Zeroable};
use wgpu::util::DeviceExt;
use zengine_gi::{BakeScene, ProbeSum, RayTracer, TexelSum, TracePass, TracerFactory};
use zengine_math::Vec3;

use crate::dxc::Stage;
use crate::gpu::Gpu;
use crate::program::build_stage;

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

/// A scene on the GPU, ready to trace.
pub struct GpuBaker {
    device: wgpu::Device,
    queue: wgpu::Queue,
    layout: wgpu::BindGroupLayout,
    pipelines: Vec<wgpu::ComputePipeline>,
    params: wgpu::Buffer,
    nodes: wgpu::Buffer,
    tris: wgpu::Buffer,
    surfaces: wgpu::Buffer,
    lights: wgpu::Buffer,
    base: Params,
    /// Rays a dispatch can take within [`TARGET`]: of paths, and of the direct light (64 shadow rays per sized light).
    budgets: [f64; 2],
    /// The first error the device reported outside an error scope (a lost device, memory running out).
    error: Arc<Mutex<Option<String>>>,
}

impl GpuBaker {
    /// Uploads `scene`; an error when there is no GPU that can do it (a software one would be slower than the CPU).
    pub fn new(scene: &BakeScene) -> Result<GpuBaker, String> {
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

        let bvh = &scene.bvh;
        let nodes: Vec<GpuNode> = bvh
            .nodes()
            .iter()
            .map(|n| GpuNode { min: v3(n.bounds.min), first: n.first, max: v3(n.bounds.max), count: n.count })
            .collect();
        let tris: Vec<GpuTri> = bvh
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
        let surfaces: Vec<GpuSurface> = scene
            .surfaces
            .iter()
            .map(|s| GpuSurface { albedo: s.albedo, double_sided: s.double_sided as u32, emission: s.emission, pad: 0 })
            .collect();
        let lights: Vec<GpuLight> = scene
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
        let most_binding = device.limits().max_storage_buffer_binding_size;
        if tris.len() as u64 * size_of::<GpuTri>() as u64 > most_binding {
            return Err(format!("{} triangles do not fit in a buffer of {most_binding} bytes", tris.len()));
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
        let baker = GpuBaker {
            params: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("baker params"),
                size: size_of::<Params>() as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            nodes: buffer("baker nodes", bytemuck::cast_slice(&nodes)),
            tris: buffer("baker triangles", bytemuck::cast_slice(&tris)),
            surfaces: buffer("baker surfaces", bytemuck::cast_slice(&surfaces)),
            lights: buffer("baker lights", bytemuck::cast_slice(&lights)),
            base: Params {
                first: 0,
                count: 0,
                ray_start: 0,
                ray_count: 0,
                pass_rays: 0,
                pass_index: 0,
                batch: 0,
                bounces: 0,
                node_count: nodes.len() as u32,
                light_count: lights.len() as u32,
                max_bounced: f32::INFINITY,
                pad: 0,
                ambient: scene.ambient,
                pad1: 0,
            },
            layout,
            pipelines,
            budgets: [FIRST_BUDGET; 2],
            error,
            device,
            queue,
        };
        zengine_core::log_info!("Baking on {} ({:?})", info.name, info.backend);
        Ok(baker)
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
        let units = self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("baker units"),
            contents: bytemuck::cast_slice(run.units),
            usage: wgpu::BufferUsages::STORAGE,
        });
        let size = (n.min(MOST_UNITS) * run.stride * size_of::<[f32; 4]>()) as u64;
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
        let budget = matches!(run.kernel, Kernel::ProbeDirect | Kernel::TexelDirect) as usize;
        let pipeline = self.pipelines[run.kernel as usize].clone();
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
                self.queue.write_buffer(&self.params, 0, bytemuck::bytes_of(&params));
                let mut enc = self.device.create_command_encoder(&Default::default());
                {
                    let mut pass = enc.begin_compute_pass(&Default::default());
                    pass.set_pipeline(&pipeline);
                    pass.set_bind_group(0, &group, &[]);
                    pass.dispatch_workgroups((count as u32).div_ceil(32), 1, 1);
                }
                let bytes = (count * run.stride * size_of::<[f32; 4]>()) as u64;
                enc.copy_buffer_to_buffer(&output, 0, &staging, 0, bytes);
                self.queue.submit([enc.finish()]);
                let slice = staging.slice(..bytes);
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
                out(first, bytemuck::cast_slice(&view));
                drop(view);
                staging.unmap();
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
