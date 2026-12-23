//! Baking global illumination on the GPU (Unity's Progressive GPU): `shaders/bake.hlsl` traces what a
//! [`zengine_gi::BakeJob`] asks for over DXR 1.1 / `VK_KHR_ray_query` acceleration structures (when supported) or the
//! software BVH fallback, on the engine's own D3D12 or Vulkan backend (backlog G-1, G-18.1).
//!
//! The baker has a device of its own, not the one the editor draws with: it can ask for the buffer sizes a large scene
//! needs, and a device lost to it costs a bake, not the editor. Dispatches are kept short by measuring them, since
//! drivers reset a GPU that does not answer for about two seconds and the rest of the machine waits for it meanwhile.
//! Chunks are double-buffered with async readback so GPU tracing overlaps with CPU accumulation.

use std::hash::{BuildHasher, Hasher};
use std::sync::atomic::Ordering;
use std::time::Instant;

use bytemuck::{Pod, Zeroable};
use zengine_gi::{BakeScene, ProbeSum, RayTracer, TexelSum, TracePass, TracerFactory};
use zengine_math::Vec3;
use zengine_render::dxc::Stage;
use zengine_render::rhi::{BufferRange, BufferUsage};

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
/// Compute workgroup size matching `[numthreads(64, 1, 1)]` in `bake.hlsl`.
const WORKGROUP_SIZE: u32 = 64;

const LIGHT_HAS_BAKED: u32 = 1 << 30;
const LIGHT_HAS_BOUNCES: u32 = 1 << 31;
const LIGHT_LEAF: usize = 4;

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
    tri_count: u32,
    ambient: [f32; 3],
    dir_light_count: u32,
    light_node_count: u32,
    local_light_count: u32,
    pad2: u32,
    pad3: u32,
}

#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
struct GpuNode {
    min: [f32; 3],
    first: u32,
    max: [f32; 3],
    count: u32,
}

/// Compact 64-byte triangle (1 cache line) with octahedral snorm16-packed vertex normals (backlog G-18.1).
#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
struct GpuTri {
    p0: [f32; 3],
    id: u32,
    e1: [f32; 3],
    surface: u32,
    e2: [f32; 3],
    n0: u32,
    n1: u32,
    n2: u32,
    pad: [u32; 2],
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
struct GpuLightNode {
    min: [f32; 3],
    first: u32,
    max: [f32; 3],
    count_flags: u32,
    power_bounces: f32,
    power_baked: f32,
    pad: [u32; 2],
}

#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
struct Unit {
    position: [f32; 4],
    normal: [f32; 4],
}

// The layouts of bake.hlsl: cbuffer packs `ambient` at 48, structured buffers are tightly packed.
const _: () = assert!(size_of::<Params>() == 80 && size_of::<GpuNode>() == 32 && size_of::<GpuTri>() == 64);
const _: () = assert!(
    size_of::<GpuSurface>() == 32
        && size_of::<GpuLight>() == 112
        && size_of::<GpuLightNode>() == 48
        && size_of::<Unit>() == 32
);

fn v3(v: Vec3) -> [f32; 3] {
    [v.x, v.y, v.z]
}

fn unit(position: Vec3, normal: Vec3) -> Unit {
    Unit { position: [position.x, position.y, position.z, 0.0], normal: [normal.x, normal.y, normal.z, 0.0] }
}

/// Encodes a unit normal into 2x16-bit signed normalized octahedral coordinates.
fn encode_oct_snorm16(n: Vec3) -> u32 {
    let len = n.length();
    let v = if len > 1e-12 { n * (1.0 / len) } else { Vec3::UP };
    let sum = v.x.abs() + v.y.abs() + v.z.abs();
    let inv = if sum > 1e-12 { 1.0 / sum } else { 1.0 };
    let mut ox = v.x * inv;
    let mut oy = v.y * inv;
    if v.z < 0.0 {
        let sx = if ox >= 0.0 { 1.0 } else { -1.0 };
        let sy = if oy >= 0.0 { 1.0 } else { -1.0 };
        let nx = (1.0 - oy.abs()) * sx;
        let ny = (1.0 - ox.abs()) * sy;
        ox = nx;
        oy = ny;
    }
    let ix = (ox.clamp(-1.0, 1.0) * 32767.0).round() as i16 as u16;
    let iy = (oy.clamp(-1.0, 1.0) * 32767.0).round() as i16 as u16;
    (ix as u32) | ((iy as u32) << 16)
}

fn hash_units(units: &[Unit]) -> u64 {
    let mut h = zengine_core::FastMap::<(), ()>::default().hasher().build_hasher();
    h.write(bytemuck::cast_slice(units));
    h.finish()
}

/// Builds a compact spatial + power BVH over `lights[base..]` (all finite local lights) in-place.
fn build_light_bvh(lights: &mut [GpuLight], base: usize) -> Vec<GpuLightNode> {
    let local_len = lights.len().saturating_sub(base);
    if local_len == 0 {
        return Vec::new();
    }
    let mut nodes = Vec::with_capacity(local_len.saturating_mul(2));
    nodes.push(GpuLightNode::zeroed());
    build_light_node(lights, base, local_len, 0, &mut nodes);
    nodes
}

fn light_bounds_and_power(l: &GpuLight) -> ([f32; 3], [f32; 3], f32, f32) {
    let ext = if l.kind >= 3 { l.area[0].max(l.area[1]) * 0.5 } else { l.size };
    // Pad slightly so floating-point rounding never rejects a point right on a light's range sphere.
    let r = (l.range + ext).max(1e-3) + 1e-3;
    let lo = [l.position[0] - r, l.position[1] - r, l.position[2] - r];
    let hi = [l.position[0] + r, l.position[1] + r, l.position[2] + r];
    let luma = (0.2126 * l.color[0] + 0.7152 * l.color[1] + 0.0722 * l.color[2]).max(1e-4);
    let power = luma * r * r;
    let p_bounces = if l.bounces != 0 { power } else { 0.0 };
    let p_baked = if l.mode == 2 { power } else { 0.0 };
    (lo, hi, p_bounces, p_baked)
}

fn build_light_node(lights: &mut [GpuLight], first: usize, count: usize, idx: usize, nodes: &mut Vec<GpuLightNode>) {
    let (mut bmin, mut bmax) = ([f32::MAX; 3], [f32::MIN; 3]);
    let (mut cmin, mut cmax) = ([f32::MAX; 3], [f32::MIN; 3]);
    let (mut p_bounces, mut p_baked) = (0.0f32, 0.0f32);
    let mut flags = 0u32;
    for l in &lights[first..first + count] {
        let (lo, hi, pb, pk) = light_bounds_and_power(l);
        for a in 0..3 {
            bmin[a] = bmin[a].min(lo[a]);
            bmax[a] = bmax[a].max(hi[a]);
            cmin[a] = cmin[a].min(l.position[a]);
            cmax[a] = cmax[a].max(l.position[a]);
        }
        p_bounces += pb;
        p_baked += pk;
        if l.mode == 2 {
            flags |= LIGHT_HAS_BAKED;
        }
        if l.bounces != 0 {
            flags |= LIGHT_HAS_BOUNCES;
        }
    }
    if count <= LIGHT_LEAF {
        nodes[idx] = GpuLightNode {
            min: bmin,
            first: first as u32,
            max: bmax,
            count_flags: (count as u32) | flags,
            power_bounces: p_bounces,
            power_baked: p_baked,
            pad: [0; 2],
        };
        return;
    }
    let ext = [cmax[0] - cmin[0], cmax[1] - cmin[1], cmax[2] - cmin[2]];
    let axis = if ext[0] >= ext[1] && ext[0] >= ext[2] {
        0
    } else if ext[1] >= ext[2] {
        1
    } else {
        2
    };
    let mid = count / 2;
    if ext[axis] > 1e-6 {
        lights[first..first + count].select_nth_unstable_by(mid, |a, b| a.position[axis].total_cmp(&b.position[axis]));
    }
    let left = nodes.len();
    nodes.push(GpuLightNode::zeroed());
    nodes.push(GpuLightNode::zeroed());
    nodes[idx] = GpuLightNode {
        min: bmin,
        first: left as u32,
        max: bmax,
        count_flags: flags,
        power_bounces: p_bounces,
        power_baked: p_baked,
        pad: [0; 2],
    };
    build_light_node(lights, first, mid, left, nodes);
    build_light_node(lights, first + mid, count - mid, left + 1, nodes);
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
    light_nodes: Vec<GpuLightNode>,
    dir_light_count: u32,
    local_light_count: u32,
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
                    n0: encode_oct_snorm16(n[0]),
                    n1: encode_oct_snorm16(n[1]),
                    n2: encode_oct_snorm16(n[2]),
                    pad: [0; 2],
                }
            })
            .collect();
        let surfaces = scene
            .surfaces
            .iter()
            .map(|s| GpuSurface { albedo: s.albedo, double_sided: s.double_sided as u32, emission: s.emission, pad: 0 })
            .collect();
        let mut lights: Vec<GpuLight> = scene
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
        // Partition directional lights to the front; build a spatial Light BVH over the finite local lights.
        let mut dir_count = 0usize;
        for i in 0..lights.len() {
            if lights[i].kind == 0 {
                lights.swap(i, dir_count);
                dir_count += 1;
            }
        }
        let local_light_count = (lights.len() - dir_count) as u32;
        let light_nodes = build_light_bvh(&mut lights, dir_count);
        GpuScene { nodes, tris, surfaces, lights, light_nodes, dir_light_count: dir_count as u32, local_light_count }
    }
}

/// Where a baker traces: a device of the engine's own D3D12 (Windows) or Vulkan backend.
enum Backend {
    #[cfg(windows)]
    D3d12(d3d12_baker::Baker),
    Vulkan(vulkan_baker::Baker),
}

/// An in-flight async chunk on one of the two double-buffered output/staging slots.
struct InFlight {
    fence: u64,
    slot: usize,
    first: usize,
    count: usize,
    step: u32,
    bytes: u64,
}

/// A scene on the GPU, ready to trace.
pub struct GpuBaker {
    backend: Backend,
    base: Params,
    /// Rays a dispatch can take within [`TARGET`]: of paths, and of the direct light (64 shadow rays per sized light).
    budgets: [f64; 2],
}

impl GpuBaker {
    /// Uploads `scene`; an error when there is no GPU that can do it. On Windows uses the engine's own D3D12 backend
    /// by default (`ZENGINE_D3D12_DEBUG=1` adds the debug layer), or Vulkan when `ZENGINE_OWN_BACKEND=vulkan`
    /// (`ZENGINE_VULKAN_DEBUG=1`). Elsewhere uses Vulkan.
    pub fn new(scene: &BakeScene) -> Result<GpuBaker, String> {
        #[cfg(windows)]
        {
            if std::env::var("ZENGINE_OWN_BACKEND").as_deref() == Ok("vulkan") {
                return Self::new_vulkan(scene, std::env::var_os("ZENGINE_VULKAN_DEBUG").is_some_and(|v| v == "1"));
            }
            Self::new_d3d12(scene, std::env::var_os("ZENGINE_D3D12_DEBUG").is_some_and(|v| v == "1"))
        }
        #[cfg(not(windows))]
        {
            Self::new_vulkan(scene, std::env::var_os("ZENGINE_VULKAN_DEBUG").is_some_and(|v| v == "1"))
        }
    }

    /// [`GpuBaker::new`] on a device of the engine's own D3D12 backend, with its debug layer if `debug`.
    #[cfg(windows)]
    pub fn new_d3d12(scene: &BakeScene, debug: bool) -> Result<GpuBaker, String> {
        let g = GpuScene::new(scene);
        Ok(Self::with(Backend::D3d12(d3d12_baker::Baker::new(&g, debug)?), scene, &g))
    }

    /// [`GpuBaker::new`] on a device of the engine's own Vulkan backend, with its validation layer if `debug`.
    pub fn new_vulkan(scene: &BakeScene, debug: bool) -> Result<GpuBaker, String> {
        let g = GpuScene::new(scene);
        Ok(Self::with(Backend::Vulkan(vulkan_baker::Baker::new(&g, debug)?), scene, &g))
    }

    /// [`GpuBaker::new`] on a device of the platform's default own backend (D3D12 on Windows, Vulkan elsewhere),
    /// with its debug layer if `debug`.
    pub fn new_own(scene: &BakeScene, debug: bool) -> Result<GpuBaker, String> {
        #[cfg(windows)]
        {
            Self::new_d3d12(scene, debug)
        }
        #[cfg(not(windows))]
        {
            Self::new_vulkan(scene, debug)
        }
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
            tri_count: g.tris.len() as u32,
            ambient: scene.ambient,
            dir_light_count: g.dir_light_count,
            light_node_count: g.light_nodes.len() as u32,
            local_light_count: g.local_light_count,
            pad2: 0,
            pad3: 0,
        };
        GpuBaker { backend, base, budgets: [FIRST_BUDGET; 2] }
    }

    /// Whether the baker runs on the engine's own D3D12 backend.
    pub fn is_own_d3d12(&self) -> bool {
        #[cfg(windows)]
        {
            matches!(self.backend, Backend::D3d12(_))
        }
        #[cfg(not(windows))]
        {
            false
        }
    }

    /// Whether the baker runs on the engine's own Vulkan backend.
    pub fn is_own_vulkan(&self) -> bool {
        matches!(self.backend, Backend::Vulkan(_))
    }

    /// What the debug layer reported (nothing without the layer).
    pub fn debug_messages(&self) -> Vec<String> {
        match &self.backend {
            #[cfg(windows)]
            Backend::D3d12(b) => b.device.debug_messages(),
            Backend::Vulkan(b) => b.device.debug_messages(),
        }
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

    fn prepare_buffers(&mut self, units: &[Unit], size: u64) -> Result<(), String> {
        let hash = hash_units(units);
        match &mut self.backend {
            #[cfg(windows)]
            Backend::D3d12(b) => b.prepare_buffers(units, hash, size),
            Backend::Vulkan(b) => b.prepare_buffers(units, hash, size),
        }
    }

    fn submit_dispatch(
        &mut self,
        slot: usize,
        kernel: Kernel,
        params: &Params,
        count: usize,
        bytes: u64,
    ) -> Result<u64, String> {
        match &mut self.backend {
            #[cfg(windows)]
            Backend::D3d12(b) => b.submit_dispatch(slot, kernel, params, count, bytes),
            Backend::Vulkan(b) => b.submit_dispatch(slot, kernel, params, count, bytes),
        }
    }

    fn finish_slot(
        &mut self,
        slot: usize,
        fence: u64,
        bytes: u64,
        read: &mut dyn FnMut(&[[f32; 4]]),
    ) -> Result<(), String> {
        match &mut self.backend {
            #[cfg(windows)]
            Backend::D3d12(b) => b.finish_slot(slot, fence, bytes, read),
            Backend::Vulkan(b) => b.finish_slot(slot, fence, bytes, read),
        }
    }

    fn wait_fence(&mut self, fence: u64) -> Result<(), String> {
        match &mut self.backend {
            #[cfg(windows)]
            Backend::D3d12(b) => b.device.wait(fence),
            Backend::Vulkan(b) => b.device.wait(fence),
        }
    }

    /// Dispatches `run` with double-buffered async readback until every unit has all its rays; `out(first unit, output)`
    /// per dispatch. Ok(false) when cancelled.
    fn run(&mut self, run: &Run<'_>, mut out: impl FnMut(usize, &[[f32; 4]])) -> Result<bool, String> {
        if run.units.is_empty() {
            return Ok(true);
        }
        let n = run.units.len();
        let size = (n.min(MOST_UNITS) * run.stride * size_of::<[f32; 4]>()) as u64;
        self.prepare_buffers(run.units, size)?;
        let budget = matches!(run.kernel, Kernel::ProbeDirect | Kernel::TexelDirect) as usize;
        let (mut traced, mut reported, mut ray) = (0u64, 0usize, 0u32);
        let mut pending: Option<InFlight> = None;
        let mut next_slot = 0usize;
        let mut last_done = Instant::now();

        let retire = |baker: &mut GpuBaker,
                      flight: InFlight,
                      last_done: &mut Instant,
                      traced: &mut u64,
                      reported: &mut usize,
                      out: &mut dyn FnMut(usize, &[[f32; 4]])|
         -> Result<(), String> {
            let mut read = |data: &[[f32; 4]]| out(flight.first, data);
            baker.finish_slot(flight.slot, flight.fence, flight.bytes, &mut read)?;
            let now = Instant::now();
            let seconds = now.duration_since(*last_done).as_secs_f64().max(1e-4);
            *last_done = now;
            let rate = (TARGET / seconds).clamp(0.25, 2.0);
            let least = if seconds < 4.0 * TARGET { WIDE } else { 32.0 };
            baker.budgets[budget] = (baker.budgets[budget] * rate).clamp(least, 1e9);
            *traced += flight.count as u64 * flight.step as u64;
            if let Some(advance) = run.advance {
                let whole = (*traced / run.rays as u64) as usize;
                advance(whole - *reported);
                *reported = whole;
            }
            Ok(())
        };

        while ray < run.rays {
            let step = ((self.budgets[budget] / WIDE.min(n as f64)) as u32).clamp(1, MOST_RAYS.min(run.rays - ray));
            let mut first = 0;
            while first < n {
                if run.cancel.is_some_and(|c| c.load(Ordering::SeqCst)) {
                    if let Some(prev) = pending.take() {
                        let _ = self.wait_fence(prev.fence);
                    }
                    return Ok(false);
                }
                // Below WIDE the budget is what a dispatch that took too long left: then narrow, whatever it wastes.
                let budgeted = self.budgets[budget];
                let wanted = if budgeted < WIDE { budgeted / step as f64 } else { (budgeted / step as f64).max(WIDE) };
                let count = (wanted as usize).clamp(1, (n - first).min(MOST_UNITS));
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
                if pending.is_none() {
                    last_done = Instant::now();
                }
                let slot = next_slot;
                next_slot ^= 1;
                let fence = self.submit_dispatch(slot, run.kernel, &params, count, bytes)?;
                // Overlap: retire the previous chunk while the GPU is already tracing the new one.
                if let Some(prev) = pending.take() {
                    retire(self, prev, &mut last_done, &mut traced, &mut reported, &mut out)?;
                }
                pending = Some(InFlight { fence, slot, first, count, step, bytes });
                first += count;
            }
            ray += step;
        }
        if let Some(prev) = pending.take() {
            retire(self, prev, &mut last_done, &mut traced, &mut reported, &mut out)?;
        }
        Ok(true)
    }
}

/// Generates a compute baker module for one of the engine's own backends (`d3d12` or `vulkan`).
macro_rules! own_baker {
    ($mod_name:ident, $gpu:path) => {
        mod $mod_name {
            use std::sync::Arc;

            use super::{
                BufferRange, BufferUsage, GpuLight, GpuLightNode, GpuNode, GpuScene, GpuSurface, GpuTri, KERNELS,
                Kernel, Params, SOURCE, Stage, Unit, WORKGROUP_SIZE,
            };
            use gpu::Bind;
            use $gpu as gpu;

            pub(super) struct Baker {
                pub(super) device: gpu::Device,
                pipelines: Vec<gpu::Pipeline>,
                nodes: Structured,
                tris: Structured,
                surfaces: Structured,
                lights: Structured,
                light_nodes: Structured,
                tlas: Option<Arc<gpu::AccelStructure>>,
                run_bufs: Option<RunBufs>,
            }

            struct Structured {
                buffer: gpu::Buffer,
                range: BufferRange,
            }

            impl Structured {
                fn bind(&self) -> Bind<'_> {
                    Bind::Buffer(&self.buffer, self.range)
                }
            }

            struct OutputSlot {
                output: Structured,
                staging: gpu::Buffer,
            }

            struct RunBufs {
                units: Structured,
                units_cap: u64,
                units_hash: u64,
                units_len: usize,
                slots: [OutputSlot; 2],
                slot_cap: u64,
            }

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
                Ok(Structured {
                    buffer,
                    range: BufferRange { offset: 0, size: data.len() as u64, stride: stride as u32 },
                })
            }

            fn make_slot(device: &gpu::Device, size: u64) -> Result<OutputSlot, String> {
                let size = size.max(16);
                let output = device.create_buffer(size, BufferUsage::STORAGE)?;
                let stride = size_of::<[f32; 4]>() as u32;
                let output = Structured { buffer: output, range: BufferRange { offset: 0, size, stride } };
                let staging = device.create_buffer(size, BufferUsage::MAP_READ)?;
                Ok(OutputSlot { output, staging })
            }

            impl Baker {
                pub(super) fn new(g: &GpuScene, debug: bool) -> Result<Baker, String> {
                    let device = gpu::Device::new(debug).map_err(|e| format!("cannot bake on {}: {e}", gpu::NAME))?;
                    let use_rq = device.ray_queries() && std::env::var_os("ZENGINE_GI_NO_RAY_QUERY").is_none();
                    let rq_defines = ["ZENGINE_RAY_QUERY=1".to_owned()];
                    let pipelines = KERNELS
                        .iter()
                        .map(|&entry| {
                            let (code, _) = if use_rq {
                                gpu::compile_ray_kernel(SOURCE, entry, &rq_defines)?
                            } else {
                                gpu::compile_stage(SOURCE, entry, Stage::Compute, &[])?
                            };
                            device.create_compute_pipeline(&code)
                        })
                        .collect::<Result<Vec<_>, String>>()
                        .map_err(|e| format!("bake.hlsl: {e}"))?;
                    let mut list = device.command_list()?;
                    // When hardware RayQuery is active, `nodes` is unused — upload a minimal placeholder to save VRAM.
                    let nodes_slice: &[u8] = if use_rq { &[] } else { bytemuck::cast_slice(&g.nodes) };
                    let nodes = structured(&device, &mut list, nodes_slice, size_of::<GpuNode>())?;
                    let tris = structured(&device, &mut list, bytemuck::cast_slice(&g.tris), size_of::<GpuTri>())?;
                    let surfaces =
                        structured(&device, &mut list, bytemuck::cast_slice(&g.surfaces), size_of::<GpuSurface>())?;
                    let lights =
                        structured(&device, &mut list, bytemuck::cast_slice(&g.lights), size_of::<GpuLight>())?;
                    let light_nodes = structured(
                        &device,
                        &mut list,
                        bytemuck::cast_slice(&g.light_nodes),
                        size_of::<GpuLightNode>(),
                    )?;
                    let tlas = if use_rq {
                        let tlas = if g.tris.is_empty() {
                            list.build_tlas(&[])?
                        } else {
                            let mut positions = Vec::with_capacity(g.tris.len() * 3);
                            let mut indices = Vec::with_capacity(g.tris.len() * 3);
                            for t in &g.tris {
                                let base = positions.len() as u32;
                                let p0 = t.p0;
                                let p1 = [p0[0] + t.e1[0], p0[1] + t.e1[1], p0[2] + t.e1[2]];
                                let p2 = [p0[0] + t.e2[0], p0[1] + t.e2[1], p0[2] + t.e2[2]];
                                positions.push(p0);
                                positions.push(p1);
                                positions.push(p2);
                                indices.push(base);
                                indices.push(base + 1);
                                indices.push(base + 2);
                            }
                            let blas = list.build_blas(&positions, &indices)?;
                            let id = [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0];
                            list.build_tlas(&[(&blas, id, 0, 0xFF)])?
                        };
                        Some(tlas)
                    } else {
                        None
                    };
                    device.submit(list)?;
                    zengine_core::log_info!(
                        "Baking on {} (the engine's own {}, {})",
                        device.name,
                        gpu::NAME,
                        if tlas.is_some() { "hardware RayQuery" } else { "software BVH" }
                    );
                    Ok(Baker { device, pipelines, nodes, tris, surfaces, lights, light_nodes, tlas, run_bufs: None })
                }

                /// Ensures persistent `units` and double-buffered `(output, staging)` buffers exist and match `units`,
                /// avoiding per-pass buffer recreation and redundant uploads across progressive passes (backlog G-18.1).
                pub(super) fn prepare_buffers(&mut self, units: &[Unit], hash: u64, size: u64) -> Result<(), String> {
                    let units_bytes = (units.len() * size_of::<Unit>()) as u64;
                    let needed_slot = size.max(16);
                    match &mut self.run_bufs {
                        Some(bufs) => {
                            let need_upload = bufs.units_len != units.len() || bufs.units_hash != hash;
                            if need_upload {
                                if units_bytes > bufs.units_cap {
                                    let mut list = self.device.command_list()?;
                                    bufs.units = structured(
                                        &self.device,
                                        &mut list,
                                        bytemuck::cast_slice(units),
                                        size_of::<Unit>(),
                                    )?;
                                    self.device.submit(list)?;
                                    bufs.units_cap = units_bytes;
                                } else {
                                    let mut list = self.device.command_list()?;
                                    list.write_buffer(&bufs.units.buffer, 0, bytemuck::cast_slice(units))?;
                                    self.device.submit(list)?;
                                    bufs.units.range.size = units_bytes;
                                }
                                bufs.units_hash = hash;
                                bufs.units_len = units.len();
                            }
                            if needed_slot > bufs.slot_cap {
                                bufs.slots =
                                    [make_slot(&self.device, needed_slot)?, make_slot(&self.device, needed_slot)?];
                                bufs.slot_cap = needed_slot;
                            }
                        }
                        None => {
                            let mut list = self.device.command_list()?;
                            let u =
                                structured(&self.device, &mut list, bytemuck::cast_slice(units), size_of::<Unit>())?;
                            self.device.submit(list)?;
                            let slots = [make_slot(&self.device, needed_slot)?, make_slot(&self.device, needed_slot)?];
                            self.run_bufs = Some(RunBufs {
                                units: u,
                                units_cap: units_bytes,
                                units_hash: hash,
                                units_len: units.len(),
                                slots,
                                slot_cap: needed_slot,
                            });
                        }
                    }
                    Ok(())
                }

                pub(super) fn submit_dispatch(
                    &mut self,
                    slot: usize,
                    kernel: Kernel,
                    params: &Params,
                    count: usize,
                    bytes: u64,
                ) -> Result<u64, String> {
                    let bufs = self.run_bufs.as_ref().expect("prepare_buffers called before submit_dispatch");
                    let s = &bufs.slots[slot];
                    let mut list = self.device.command_list()?;
                    list.set_pipeline(&self.pipelines[kernel as usize]);
                    list.set_constants(0, bytemuck::bytes_of(params))?;
                    if let Some(tlas) = &self.tlas {
                        let srvs = [
                            self.nodes.bind(),
                            self.tris.bind(),
                            self.surfaces.bind(),
                            self.lights.bind(),
                            bufs.units.bind(),
                            self.light_nodes.bind(),
                            Bind::Accel(tlas),
                        ];
                        list.set_resources(&srvs)?;
                    } else {
                        let srvs = [
                            self.nodes.bind(),
                            self.tris.bind(),
                            self.surfaces.bind(),
                            self.lights.bind(),
                            bufs.units.bind(),
                            self.light_nodes.bind(),
                        ];
                        list.set_resources(&srvs)?;
                    }
                    list.set_storage(&[s.output.bind()])?;
                    list.dispatch((count as u32).div_ceil(WORKGROUP_SIZE), 1, 1);
                    list.copy_buffer(&s.output.buffer, 0, &s.staging, 0, bytes);
                    self.device.submit(list)
                }

                pub(super) fn finish_slot(
                    &mut self,
                    slot: usize,
                    fence: u64,
                    bytes: u64,
                    read: &mut dyn FnMut(&[[f32; 4]]),
                ) -> Result<(), String> {
                    self.device.wait(fence)?;
                    let bufs = self.run_bufs.as_ref().expect("prepare_buffers called before finish_slot");
                    let data = self.device.read_buffer_start_now(&bufs.slots[slot].staging, bytes)?;
                    match bytemuck::try_cast_slice::<u8, [f32; 4]>(&data) {
                        Ok(slice) => read(slice),
                        Err(_) => {
                            let out: Vec<[f32; 4]> = bytemuck::pod_collect_to_vec(&data);
                            read(&out);
                        }
                    }
                    Ok(())
                }
            }
        }
    };
}

#[cfg(windows)]
own_baker!(d3d12_baker, zengine_render::d3d12);
own_baker!(vulkan_baker, zengine_render::vulkan);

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

/// A factory for [`BakeJob::start`]: bakes on the GPU, on the engine's own D3D12 (Windows) or Vulkan backend.
pub fn tracer() -> TracerFactory {
    Box::new(|scene| Ok(Box::new(GpuBaker::new(scene)?)))
}
