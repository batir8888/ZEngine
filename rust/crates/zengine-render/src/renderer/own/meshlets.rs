//! Experimental cluster depth pass. Clusters refer to the unmodified index stream. A local remap is
//! uploaded only for mesh shaders. Work Graphs emit counted streams shared with the colour pass.
use super::super::own_backend;
use super::*;
use crate::GeometryMode;
use crate::rhi::{BufferRange, BufferUsage};
use std::sync::OnceLock;
use zengine_assets::Mesh;

#[cfg(not(target_os = "emscripten"))]
const SOURCE: &str = include_str!("../../../shaders/meshlets.hlsl");

// Keep legacy launch switches for isolated benchmark processes. Explicit asset modes always win.
pub(super) fn requested(config: GeometryMode) -> (GeometryMode, bool) {
    if cfg!(target_os = "emscripten") || crate::program::no_compute() {
        return (GeometryMode::Standard, false);
    }
    if config != GeometryMode::Auto {
        return (config, config == GeometryMode::VulkanDgc);
    }
    static OVERRIDE: OnceLock<(GeometryMode, bool)> = OnceLock::new();
    *OVERRIDE.get_or_init(|| {
        let mode = match std::env::var("ZENGINE_MESHLETS").as_deref() {
            Ok("off") => GeometryMode::Standard,
            Ok("compute") => GeometryMode::Compute,
            Ok("mesh") => GeometryMode::MeshShader,
            Ok("graph") => GeometryMode::WorkGraph,
            _ => GeometryMode::Auto,
        };
        (mode, std::env::var("ZENGINE_DGC").as_deref() == Ok("1"))
    })
}

/// Use a conservative size and overlap test. A shallow frustum clip rarely amortizes a dispatch.
/// This is a performance hint only: the shader still performs all visibility tests.
pub(super) fn auto_candidate(indices: u32, bounds: &Aabb, frustum: &Frustum) -> bool {
    if indices < 3 * 8192 || !bounds.is_valid() {
        return false;
    }
    let c = bounds.center();
    let e = bounds.extents();
    frustum.planes.iter().any(|p| {
        let radius = p.x.abs() * e.x + p.y.abs() * e.y + p.z.abs() * e.z;
        let distance = p.x * c.x + p.y * c.y + p.z * c.z + p.w;
        radius > 0. && distance < 0.75 * radius && distance > -radius
    })
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Cluster {
    lo: [f32; 3],
    first: u32,
    hi: [f32; 3],
    triangles: u32,
    remap: u32,
    vertices: u32,
}

// Local indices are packed into the low three bytes. Keep shared vertices inside each cluster and
// never split a triangle, even on a mesh without any sharing.
fn build(mesh: &Mesh, local: bool) -> Option<(Vec<Cluster>, Vec<u32>)> {
    if !mesh.indices.len().is_multiple_of(3) {
        return None;
    }
    let mut groups = Vec::new();
    let mut data = Vec::new();
    let mut first = 0;
    // Keep headers identical when the local index stream is uploaded only on a later mode switch.
    let mut remap = 0;
    while first < mesh.indices.len() {
        if groups.len() >= 65535 {
            return None;
        }
        let mut vertices = SmallVec::<[u32; 64]>::new();
        let mut triangles = SmallVec::<[u32; 64]>::new();
        let mut lo = [f32::INFINITY; 3];
        let mut hi = [f32::NEG_INFINITY; 3];
        for tri in mesh.indices[first..].as_chunks::<3>().0.iter().take(64) {
            if vertices.len() + tri.iter().filter(|v| !vertices.contains(v)).count() > 64 {
                break;
            }
            let mut ids = 0;
            for (lane, &index) in tri.iter().enumerate() {
                let id = match vertices.iter().position(|&i| i == index) {
                    Some(id) => id,
                    None => {
                        let p = mesh.vertices.get(index as usize)?.position;
                        for (i, c) in [p.x, p.y, p.z].into_iter().enumerate() {
                            if !c.is_finite() {
                                return None;
                            }
                            lo[i] = lo[i].min(c);
                            hi[i] = hi[i].max(c);
                        }
                        vertices.push(index);
                        vertices.len() - 1
                    }
                };
                ids |= (id as u32) << (lane * 8);
            }
            triangles.push(ids);
        }
        groups.push(Cluster {
            lo,
            hi,
            first: first as u32,
            triangles: triangles.len() as u32,
            vertices: vertices.len() as u32,
            remap,
        });
        remap += (vertices.len() + triangles.len()) as u32;
        first += triangles.len() * 3;
        if local {
            data.extend_from_slice(&vertices);
            data.extend_from_slice(&triangles);
        }
    }
    Some((groups, data))
}

pub(super) struct Clusters<B: OwnBackend> {
    headers: B::Buffer,
    indices: OnceLock<B::Buffer>,
    pub(super) args: B::Buffer,
    pub(super) count: u32,
}

// Split small meshes across several spans for parallelism and DGC. A large
// mesh already has enough clusters. The dispatch never exceeds 65535 groups.
fn slices(count: u32) -> u32 {
    (64 / count).max(1)
}

pub(super) enum Input<'a, B: OwnBackend> {
    Single(&'a Mat4),
    Batch { visible: &'a B::Buffer, args: &'a B::Buffer, offset: u64, total: u32 },
}

impl<B: OwnBackend> Clusters<B> {
    /// The mode may change after the mesh was uploaded. Defer cluster allocation until first use
    /// and add the local remap on demand when switching from compute or a graph to mesh shaders.
    pub(super) fn prepare<'a>(
        slot: &'a OnceLock<Option<Box<Self>>>,
        device: &B::Device,
        list: &mut B::CommandList,
        mesh: &Mesh,
        local: bool,
    ) -> Result<Option<&'a Self>, String> {
        if slot.get().is_none() {
            let data = match build(mesh, local) {
                Some((headers, indices)) if !headers.is_empty() => {
                    Some(Box::new(Self::from_data(device, list, &headers, &indices)?))
                }
                _ => None,
            };
            let _ = slot.set(data);
        }
        let Some(Some(clusters)) = slot.get() else { return Ok(None) };
        if local && clusters.indices.get().is_none() {
            let Some((_, indices)) = build(mesh, true) else { return Ok(None) };
            let bytes = bytemuck::cast_slice(&indices);
            let buffer = device.create_buffer(bytes.len() as u64, BufferUsage::READ)?;
            list.write_buffer(&buffer, 0, bytes)?;
            let _ = clusters.indices.set(buffer);
        }
        Ok(Some(clusters))
    }

    fn from_data(
        device: &B::Device,
        list: &mut B::CommandList,
        headers: &[Cluster],
        indices: &[u32],
    ) -> Result<Self, String> {
        let mut upload = |data: &[u8]| -> Result<_, String> {
            let buffer = device.create_buffer(data.len() as u64, BufferUsage::READ)?;
            list.write_buffer(&buffer, 0, data)?;
            Ok(buffer)
        };
        let count = headers.len() as u32;
        Ok(Self {
            headers: upload(bytemuck::cast_slice(headers))?,
            indices: if indices.is_empty() {
                OnceLock::new()
            } else {
                OnceLock::from(upload(bytemuck::cast_slice(indices))?)
            },
            args: device.create_buffer(u64::from(count.max(64)) * 20, BufferUsage::INDIRECT | BufferUsage::STORAGE)?,
            count,
        })
    }
}

#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
#[repr(C)]
pub(super) struct GraphParams {
    pub batch: crate::renderer::occlusion::BatchParams,
    pub counts: [u32; 4],
    pub first: u32,
    pub depth: u32,
    pub materials: u32,
    pub pad: u32,
    pub bins: [[u32; 4]; 16],
}

type Record<B> = Box<
    dyn Fn(&mut <B as OwnBackend>::CommandList, &[u8], &[OwnBind<'_, B>], OwnBind<'_, B>, u32) -> Result<(), String>
        + Send
        + Sync,
>;

pub(crate) trait Native {
    fn set_dgc(_list: &mut Self::CommandList, _enabled: bool)
    where
        Self: OwnBackend + Sized,
    {
    }

    fn draw_counted(_list: &mut Self::CommandList, _args: &Self::Buffer, _offset: u64, _counter: u64, _capacity: u32)
    where
        Self: OwnBackend + Sized,
    {
        unreachable!("only a native graph produces counted draws")
    }

    fn native_clusters(_device: &Self::Device, _graph: bool, _batch: bool) -> Result<Option<Record<Self>>, String>
    where
        Self: OwnBackend + Sized,
    {
        Ok(None)
    }
}

#[cfg(target_os = "windows")]
impl Native for own_backend::D3d12 {
    fn draw_counted(
        list: &mut crate::d3d12::CommandList,
        args: &crate::d3d12::Buffer,
        offset: u64,
        counter: u64,
        capacity: u32,
    ) {
        list.draw_indexed_counted(args, offset, counter, capacity);
    }
    fn native_clusters(
        device: &crate::d3d12::Device,
        graph: bool,
        batch: bool,
    ) -> Result<Option<Record<Self>>, String> {
        let source = if graph {
            concat!(
                include_str!("../../../shaders/instance_lod.hlsl"),
                "\n",
                include_str!("../../../shaders/occlusion_test.hlsl"),
                "\n",
                include_str!("../../../shaders/meshlet_graph.hlsl")
            )
        } else {
            SOURCE
        };
        let program =
            if batch { device.instanced_meshlet_program(source)? } else { device.meshlet_program(source, graph)? };
        Ok(program.map(|program| {
            let record: Record<Self> =
                Box::new(move |list, cb, resources, output, count| program.record(list, cb, resources, output, count));
            record
        }))
    }
}
#[cfg(not(target_os = "emscripten"))]
impl Native for own_backend::Vulkan {
    fn set_dgc(list: &mut crate::vulkan::CommandList, enabled: bool) {
        list.set_generated_commands(enabled);
    }
}
#[cfg(target_os = "emscripten")]
impl Native for own_backend::WebGpu {}
#[cfg(target_os = "emscripten")]
impl Native for own_backend::WebGl {}

/// Native programs and failures are device-specific. A setting change reuses existing programs.
pub(super) struct Passes<B: OwnBackend> {
    mesh: OnceLock<Option<Pass<B>>>,
    graph: OnceLock<Option<Pass<B>>>,
    compute: OnceLock<Option<Pass<B>>>,
    batch_mesh: OnceLock<Option<Pass<B>>>,
    batch_compute: OnceLock<Option<Pass<B>>>,
}

impl<B: OwnBackend> Default for Passes<B> {
    fn default() -> Self {
        Self {
            mesh: OnceLock::new(),
            graph: OnceLock::new(),
            compute: OnceLock::new(),
            batch_mesh: OnceLock::new(),
            batch_compute: OnceLock::new(),
        }
    }
}

impl<B: OwnBackend> Passes<B> {
    pub(super) fn select(&self, device: &B::Device, mode: GeometryMode, batch: bool) -> Option<&Pass<B>> {
        let graph = mode == GeometryMode::WorkGraph;
        if mode == GeometryMode::Standard {
            return None;
        }
        if matches!(mode, GeometryMode::Auto | GeometryMode::MeshShader | GeometryMode::WorkGraph) {
            let slot = if graph {
                &self.graph
            } else if batch {
                &self.batch_mesh
            } else {
                &self.mesh
            };
            let native = slot.get_or_init(|| match B::native_clusters(device, graph, batch) {
                Ok(Some(record)) => {
                    let pass = Pass::Native(record, !graph);
                    zengine_core::log_info!("Geometry pipeline: {}", pass.track());
                    Some(pass)
                }
                Ok(None) => None,
                Err(e) => {
                    zengine_core::log_warn!("Geometry pipeline unavailable ({e}), trying compute");
                    None
                }
            });
            if native.is_some() {
                return native.as_ref();
            }
        }
        if mode == GeometryMode::Auto && !device.supports_indirect_first_instance() {
            return None;
        }
        let compute = if batch { &self.batch_compute } else { &self.compute };
        compute
            .get_or_init(|| {
                #[cfg(not(target_os = "emscripten"))]
                let defines = if batch { vec!["INSTANCE_BATCH=1".to_string()] } else { Vec::new() };
                #[cfg(not(target_os = "emscripten"))]
                match B::compile_stage(SOURCE, "CSCullClusters", Stage::Compute, &defines)
                    .and_then(|(code, _)| device.create_compute_pipeline(&code))
                {
                    Ok(p) => return Some(Pass::Compute(p)),
                    Err(e) => zengine_core::log_warn!("Meshlet culling disabled: {e}"),
                }
                None
            })
            .as_ref()
    }
}

pub(super) enum Pass<B: OwnBackend> {
    Native(Record<B>, bool),
    #[cfg(not(target_os = "emscripten"))]
    Compute(B::Pipeline),
}
impl<B: OwnBackend> Pass<B> {
    pub(super) fn track(&self) -> &'static str {
        match self {
            Self::Native(_, true) => "GPU.Meshlets.MeshShader",
            Self::Native(_, false) => "GPU.Meshlets.WorkGraph",
            #[cfg(not(target_os = "emscripten"))]
            Self::Compute(_) => "GPU.Meshlets.Compute",
        }
    }

    pub(super) fn local(&self) -> bool {
        matches!(self, Self::Native(_, true))
    }

    pub(super) fn graph(&self) -> bool {
        matches!(self, Self::Native(_, false))
    }
    pub(super) fn dispatch_graph(
        &self,
        list: &mut B::CommandList,
        params: &GraphParams,
        meshes: &[&Clusters<B>],
        instances: &B::Buffer,
        depth: Option<&B::View>,
        args: &B::Buffer,
    ) -> Result<(), String> {
        let Self::Native(record, false) = self else { unreachable!() };
        fn buffer<B: OwnBackend>(b: &B::Buffer, stride: u32) -> OwnBind<'_, B> {
            Bind::Buffer(b, BufferRange { offset: 0, size: b.size() / u64::from(stride) * u64::from(stride), stride })
        }
        let mut resources = [Bind::None; 6];
        for (binding, m) in resources.iter_mut().zip(meshes) {
            *binding = buffer::<B>(&m.headers, std::mem::size_of::<Cluster>() as u32);
        }
        resources[4] = buffer::<B>(instances, std::mem::size_of::<crate::cb::InstanceData>() as u32);
        resources[5] = depth.map_or(Bind::None, Bind::Texture);
        record(list, bytemuck::bytes_of(params), &resources, buffer::<B>(args, 4), params.batch.cull.count)
    }

    /// Returns the number of generated indexed draws. Mesh shaders draw immediately.
    pub(super) fn draw(
        &self,
        list: &mut B::CommandList,
        c: &Clusters<B>,
        vb: &B::Buffer,
        base: u32,
        input: Input<'_, B>,
        view: &Mat4,
    ) -> Result<Option<u32>, String> {
        let mut params = [0u32; 36];
        let mut batch = SmallVec::<[OwnBind<'_, B>; 2]>::new();
        let mut groups = c.count;
        match input {
            Input::Single(world) => params[..16].copy_from_slice(bytemuck::cast_slice(&crate::cb::mat(world))),
            Input::Batch { visible, args, offset, total } => {
                let stride = std::mem::size_of::<crate::cb::InstanceData>() as u32;
                batch.push(buffer::<B>(visible, stride));
                batch.push(buffer::<B>(args, 4));
                params[34] = (offset / 4) as u32;
                params[35] = slices(c.count);
                groups = if self.local() { total.div_ceil(32) } else { c.count * params[35] };
            }
        }
        params[16..32].copy_from_slice(bytemuck::cast_slice(&crate::cb::mat(view)));
        params[32] = c.count;
        params[33] = base;
        let cb = bytemuck::cast_slice(&params);
        fn buffer<B: OwnBackend>(b: &B::Buffer, stride: u32) -> OwnBind<'_, B> {
            Bind::Buffer(b, BufferRange { offset: 0, size: b.size() / u64::from(stride) * u64::from(stride), stride })
        }
        let head = buffer::<B>(&c.headers, std::mem::size_of::<Cluster>() as u32);
        let output = buffer::<B>(&c.args, 20);
        match self {
            Self::Native(record, true) => {
                let indices = buffer::<B>(c.indices.get().expect("mesh shader remap"), 4);
                let mut resources = SmallVec::<[OwnBind<'_, B>; 5]>::new();
                resources.extend([head, indices, buffer::<B>(vb, 16)]);
                resources.extend(batch);
                record(list, cb, &resources, output, groups)?;
                Ok(None)
            }
            Self::Native(_, false) => unreachable!("graph draws are dispatched per batch"),
            #[cfg(not(target_os = "emscripten"))]
            Self::Compute(pipeline) => {
                list.set_pipeline(pipeline);
                list.set_constants(3, cb)?;
                let dispatch = if batch.is_empty() { groups.div_ceil(64) } else { groups };
                let mut resources = SmallVec::<[OwnBind<'_, B>; 3]>::new();
                resources.push(head);
                resources.extend(batch);
                list.set_resources(&resources)?;
                list.set_storage(&[output])?;
                list.dispatch(dispatch, 1, 1);
                list.bind_for_draws();
                Ok(Some(groups))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auto_requires_a_large_mesh_and_significant_clipping() {
        let f = Frustum::from_view_proj(&Mat4::IDENTITY);
        let bounds = |max| Aabb::from_points([Vec3::new(0., 0., 0.2), Vec3::new(max, 0.5, 0.7)]);
        assert!(!auto_candidate(3 * 8192 - 3, &bounds(2.), &f));
        assert!(!auto_candidate(3 * 8192, &bounds(0.9), &f));
        assert!(!auto_candidate(3 * 8192, &bounds(1.01), &f));
        assert!(auto_candidate(3 * 8192, &bounds(2.), &f));
    }

    #[test]
    #[cfg(target_os = "windows")]
    fn gpu_cluster_draws_match_the_visible_region() {
        use own_backend::D3d12;
        // Same partially visible grid as tests/it/draw_list.rs. Read commands back only in this test.
        let device = crate::d3d12::Device::new(false).expect("D3D12 device");
        let mut mesh = Mesh::default();
        for y in 0..=256 {
            for x in 0..=256 {
                let position = Vec3::new(x as f32 / 8. - 16., y as f32 / 8. - 16., 0.);
                mesh.vertices.push(zengine_assets::Vertex { position, ..Default::default() });
                if x < 256 && y < 256 {
                    let i = y * 257 + x;
                    mesh.indices.extend([i, i + 257, i + 258, i, i + 258, i + 1]);
                }
            }
        }
        let (headers, _) = build(&mesh, false).unwrap();
        let mut list = device.command_list().unwrap();
        let clusters = Clusters::<D3d12>::from_data(&device, &mut list, &headers, &[]).unwrap();
        let bytes = headers.len() as u64 * 20;
        let read = device.create_buffer(bytes, BufferUsage::MAP_READ).unwrap();
        let view = Mat4::look_at_lh(Vec3::new(0., 0., -5.), Vec3::ZERO, Vec3::UP)
            * Mat4::perspective_fov_lh(60.0_f32.to_radians(), 1., 0.1, 100.).to_reversed_z();
        let (code, _) = D3d12::compile_stage(SOURCE, "CSCullClusters", Stage::Compute, &[]).unwrap();
        let pass = Pass::<D3d12>::Compute(device.create_compute_pipeline(&code).unwrap());
        pass.draw(&mut list, &clusters, &clusters.headers, 0, Input::Single(&Mat4::IDENTITY), &view).unwrap();
        list.copy_buffer(&clusters.args, 0, &read, 0, bytes);
        let fence = device.submit(list).unwrap();
        device.wait(fence).unwrap();
        let data = device.read_buffer(&read).unwrap();
        let mut expected = Vec::new();
        let limit = 5. * (30.0_f32.to_radians()).tan();
        for (record, c) in data.as_chunks::<20>().0.iter().zip(&headers) {
            let words: [u32; 5] = bytemuck::pod_read_unaligned(record);
            let visible = (0..2).all(|axis| c.lo[axis] <= limit && c.hi[axis] >= -limit);
            assert_eq!(words, [3 * c.triangles, u32::from(visible), c.first, 0, 0]);
            if visible {
                expected.push(words);
            }
        }
        let triangles = expected.iter().map(|w| w[0] / 3).sum::<u32>();
        assert!((1..131072).contains(&triangles));
        eprintln!("{}: {triangles}/131072 triangles in {} clusters", pass.track(), headers.len());

        let Some(record) = D3d12::native_clusters(&device, true, false).unwrap() else { return };
        let graph = Pass::<D3d12>::Native(record, false);
        use crate::cb::InstanceData;
        let instances = [
            InstanceData::with_material(&Mat4::IDENTITY, None, 23),
            InstanceData::with_material(&Mat4::IDENTITY, None, 11),
            InstanceData::with_material(&Mat4::from_translation(Vec3::new(500., 0., 0.)), None, 23),
        ];
        let stream = device.create_buffer(std::mem::size_of_val(&instances) as u64, BufferUsage::READ).unwrap();
        let capacity = headers.len() as u32;
        let size = 8 + 3 * bytes;
        let args = device.create_buffer(size, BufferUsage::STORAGE | BufferUsage::INDIRECT).unwrap();
        let read = device.create_buffer(size, BufferUsage::MAP_READ).unwrap();
        let depth = device.create_texture(&TextureDesc::d2(2, 2, Format::R32Float, Usage::SAMPLED)).unwrap();
        let mut params = GraphParams { counts: [capacity, 0, 0, 0], materials: 2, ..bytemuck::Zeroable::zeroed() };
        params.batch.cull.count = 3;
        params.batch.cull.lod_count = 1;
        params.batch.cull.planes = crate::renderer::instance_cull::normalized_planes(&view);
        params.batch.rows = crate::cb::mat(&view);
        params.batch.half = [16., 16., 0., 0.];
        params.bins[0] = [11, 0, 2, capacity];
        params.bins[1] = [23, 1, 2 + 5 * capacity, 2 * capacity];
        // An abandoned recording must not publish the initialization flag. Subsequent submissions
        // change the depth SRV without resetting the program or retaining stale counters.
        for (n, occluder) in [None, None, Some(1.0f32), Some(0.0)].into_iter().enumerate() {
            let mut list = device.command_list().unwrap();
            list.write_buffer(&stream, 0, bytemuck::cast_slice(&instances)).unwrap();
            list.clear_buffer(&args, 0, 8).unwrap();
            if let Some(z) = occluder {
                list.write_texture(&depth, 0, 0, bytemuck::cast_slice(&[z; 4])).unwrap();
            }
            params.depth = u32::from(occluder.is_some());
            graph.dispatch_graph(&mut list, &params, &[&clusters], &stream, occluder.map(|_| &*depth), &args).unwrap();
            if n == 0 {
                continue;
            }
            list.copy_buffer(&args, 0, &read, 0, size);
            let fence = device.submit(list).unwrap();
            device.wait(fence).unwrap();
            let data = device.read_buffer(&read).unwrap();
            let counts: [u32; 2] = bytemuck::pod_read_unaligned(&data[..8]);
            let visible = if occluder == Some(1.) { 0 } else { expected.len() };
            assert_eq!(counts, [visible as u32; 2]);
            for (bucket, instance) in [1, 0].into_iter().enumerate() {
                let at = 4 * params.bins[bucket][2] as usize;
                let mut draws: Vec<[u32; 5]> = data[at..at + visible * 20]
                    .as_chunks::<20>()
                    .0
                    .iter()
                    .map(|record| bytemuck::pod_read_unaligned(record))
                    .collect();
                draws.sort_unstable_by_key(|cmd| cmd[2]);
                for (got, reference) in draws.iter().zip(&expected) {
                    let mut command = *reference;
                    command[4] = instance;
                    assert_eq!(*got, command);
                }
            }
            eprintln!("{}: {counts:?} compact commands with Hi-Z {occluder:?}", graph.track());
        }
    }

    #[test]
    fn remap_preserves_index_order_and_bounds() {
        let mut mesh = Mesh::default();
        for i in 0..300 {
            mesh.vertices.push(zengine_assets::Vertex { position: Vec3::new(i as f32, -1., 3.), ..Default::default() });
            mesh.indices.push(i);
        }
        mesh.indices.extend([2, 4, 0].repeat(90));
        let (groups, data) = build(&mesh, true).unwrap();
        let (headers, absent) = build(&mesh, false).unwrap();
        assert!(absent.is_empty());
        assert_eq!(bytemuck::cast_slice::<_, u8>(&headers), bytemuck::cast_slice::<_, u8>(&groups));
        let mut original = Vec::new();
        for c in groups {
            assert!(c.vertices <= 64 && c.triangles <= 64 && c.triangles > 0);
            assert_eq!(c.first as usize, original.len());
            let start = c.remap as usize;
            let ids = &data[start..start + c.vertices as usize];
            for j in 0..c.triangles as usize {
                let packed = data[start + ids.len() + j];
                for lane in 0..3 {
                    let global = ids[((packed >> (lane * 8)) & 255) as usize];
                    assert!((c.lo[0]..=c.hi[0]).contains(&(global as f32)));
                    original.push(global);
                }
            }
        }
        assert_eq!(original, mesh.indices);
        mesh.indices.extend([0, 1, u32::MAX]);
        assert!(build(&mesh, false).is_none());
    }
}
