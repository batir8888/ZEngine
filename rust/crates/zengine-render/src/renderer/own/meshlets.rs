//! Experimental cluster depth pass. Clusters refer to the unmodified index stream. A local remap is
//! uploaded only for mesh shaders. Compute and Work Graphs generate the same indexed commands.
use super::super::own_backend;
use super::*;
use crate::rhi::{BufferRange, BufferUsage};
use zengine_assets::Mesh;

#[cfg(not(target_os = "emscripten"))]
const SOURCE: &str = include_str!("../../../shaders/meshlets.hlsl");

fn requested() -> Option<&'static str> {
    static MODE: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    if cfg!(target_os = "emscripten") || crate::program::no_compute() {
        return None;
    }
    MODE.get_or_init(|| {
        std::env::var("ZENGINE_MESHLETS").ok().filter(|s| matches!(s.as_str(), "compute" | "mesh" | "graph"))
    })
    .as_deref()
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
            remap: data.len() as u32,
        });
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
    indices: Option<B::Buffer>,
    pub(super) args: B::Buffer,
    pub(super) count: u32,
}

impl<B: OwnBackend> Clusters<B> {
    pub(super) fn upload(
        device: &B::Device,
        list: &mut B::CommandList,
        mesh: &Mesh,
    ) -> Result<Option<Box<Self>>, String> {
        let Some(mode) = requested() else { return Ok(None) };
        if mesh.indices.len() < 3 * 1024 || !mesh.skin.is_empty() || mesh.sub_meshes.len() > 1 {
            return Ok(None);
        }
        let Some((headers, indices)) = build(mesh, mode == "mesh") else { return Ok(None) };
        Ok(Some(Box::new(Self::from_data(device, list, &headers, &indices)?)))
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
            indices: (!indices.is_empty()).then(|| upload(bytemuck::cast_slice(indices))).transpose()?,
            args: device.create_buffer(count as u64 * 20, BufferUsage::INDIRECT | BufferUsage::STORAGE)?,
            count,
        })
    }
}

type Record<B> = Box<
    dyn Fn(&mut <B as OwnBackend>::CommandList, &[u8], &[OwnBind<'_, B>], OwnBind<'_, B>, u32) -> Result<(), String>
        + Send
        + Sync,
>;

pub(crate) trait Native {
    fn native_clusters(_device: &Self::Device, _graph: bool) -> Result<Option<Record<Self>>, String>
    where
        Self: OwnBackend + Sized,
    {
        Ok(None)
    }
}

#[cfg(target_os = "windows")]
impl Native for own_backend::D3d12 {
    fn native_clusters(device: &crate::d3d12::Device, graph: bool) -> Result<Option<Record<Self>>, String> {
        Ok(device.meshlet_program(SOURCE, graph)?.map(|program| {
            let record: Record<Self> =
                Box::new(move |list, cb, resources, output, count| program.record(list, cb, resources, output, count));
            record
        }))
    }
}
#[cfg(not(target_os = "emscripten"))]
impl Native for own_backend::Vulkan {}
#[cfg(target_os = "emscripten")]
impl Native for own_backend::WebGpu {}
#[cfg(target_os = "emscripten")]
impl Native for own_backend::WebGl {}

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

    pub(super) fn new(device: &B::Device) -> Option<Self> {
        let mode = requested()?;
        if mode != "compute" {
            match B::native_clusters(device, mode == "graph") {
                Ok(Some(record)) => {
                    zengine_core::log_info!("Meshlet depth pass: {mode}");
                    return Some(Self::Native(record, mode == "mesh"));
                }
                Ok(None) => zengine_core::log_info!("Meshlet {mode} unavailable, using compute"),
                Err(e) => zengine_core::log_warn!("Meshlet {mode}: {e}, using compute"),
            }
        }
        #[cfg(not(target_os = "emscripten"))]
        match B::compile_stage(SOURCE, "CSCullClusters", Stage::Compute, &[])
            .and_then(|(code, _)| device.create_compute_pipeline(&code))
        {
            Ok(p) => return Some(Self::Compute(p)),
            Err(e) => zengine_core::log_warn!("Meshlet culling disabled: {e}"),
        }
        None
    }

    /// True for mesh shaders. Otherwise the caller consumes the generated indexed draws.
    pub(super) fn draw(
        &self,
        list: &mut B::CommandList,
        c: &Clusters<B>,
        vb: &B::Buffer,
        base: u32,
        world: &Mat4,
        view: &Mat4,
    ) -> Result<bool, String> {
        let mut params = [0u32; 36];
        params[..16].copy_from_slice(bytemuck::cast_slice(&crate::cb::mat(world)));
        params[16..32].copy_from_slice(bytemuck::cast_slice(&crate::cb::mat(view)));
        params[32] = c.count;
        params[33] = base;
        let cb = bytemuck::cast_slice(&params);
        fn buffer<B: OwnBackend>(b: &B::Buffer, stride: u32) -> OwnBind<'_, B> {
            Bind::Buffer(b, BufferRange { offset: 0, size: b.size(), stride })
        }
        let head = buffer::<B>(&c.headers, std::mem::size_of::<Cluster>() as u32);
        let output = buffer::<B>(&c.args, 20);
        match self {
            Self::Native(record, true) => {
                let indices = buffer::<B>(c.indices.as_ref().expect("mesh shader remap"), 4);
                record(list, cb, &[head, indices, buffer::<B>(vb, 16)], output, c.count)?;
                return Ok(true);
            }
            Self::Native(record, false) => record(list, cb, &[head], output, c.count)?,
            #[cfg(not(target_os = "emscripten"))]
            Self::Compute(pipeline) => {
                list.set_pipeline(pipeline);
                list.set_constants(3, cb)?;
                list.set_resources(&[head])?;
                list.set_storage(&[output])?;
                list.dispatch(c.count.div_ceil(64), 1, 1);
                list.bind_for_draws();
            }
        }
        Ok(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
        let mut passes = vec![Pass::<D3d12>::Compute(device.create_compute_pipeline(&code).unwrap())];
        if let Some(record) = D3d12::native_clusters(&device, true).unwrap() {
            passes.push(Pass::Native(record, false));
        }
        for pass in passes {
            pass.draw(&mut list, &clusters, &clusters.headers, 0, &Mat4::IDENTITY, &view).unwrap();
            list.copy_buffer(&clusters.args, 0, &read, 0, bytes);
            let fence = device.submit(list).unwrap();
            device.wait(fence).unwrap();
            let data = device.read_buffer(&read).unwrap();
            let mut triangles = 0;
            let limit = 5. * (30.0_f32.to_radians()).tan();
            for (record, c) in data.as_chunks::<20>().0.iter().zip(&headers) {
                let words: [u32; 5] = bytemuck::pod_read_unaligned(record);
                let visible = (0..2).all(|axis| c.lo[axis] <= limit && c.hi[axis] >= -limit);
                assert_eq!(words, [3 * c.triangles, u32::from(visible), c.first, 0, 0]);
                triangles += c.triangles * words[1];
            }
            assert!((1..131072).contains(&triangles));
            eprintln!("{}: {triangles}/131072 triangles in {} clusters", pass.track(), headers.len());
            list = device.command_list().unwrap();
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
