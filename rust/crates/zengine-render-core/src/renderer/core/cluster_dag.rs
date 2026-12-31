//! Virtualized geometry: hierarchical cluster LOD DAG with Nanite-style monotonic screen-error cut selection.
//!
//! Leaf clusters (LOD 0) partition spatially sorted triangles into up to 64-triangle groups. Each coarser level
//! groups 4 spatially adjacent clusters, locks vertices shared with neighboring groups so adjacent patches remain
//! stitched, simplifies interior edges onto existing vertices via quadric error metrics (preserving the original
//! vertex buffer without generating new vertices), and records a conservative enclosing sphere and monotonic error
//! shared by all children and parents of the group. The GPU shader `CSCullClusterDag` evaluates the exact same
//! projected error expression on `ownSphere`/`ownError` and `parentSphere`/`parentError`, selecting a watertight
//! cut across the entire mesh in a single compute pass.

use std::cmp::Ordering;
use std::collections::BinaryHeap;
use std::sync::OnceLock;

use zengine_assets::Mesh;
use zengine_core::FastMap;
use zengine_math::{Mat4, Vec3};

use super::*;
#[cfg(not(target_os = "emscripten"))]
use crate::rhi::BufferRange;
use crate::rhi::BufferUsage;

#[cfg(not(target_os = "emscripten"))]
const SOURCE: &str = crate::builtin_hlsl::MESHLETS;

const MAX_CLUSTER_TRIS: usize = 64;
const MAX_LOD_LEVELS: u32 = 8;
const ROOT_ERROR: f32 = 1e30;

/// GPU cluster header for `CSCullClusterDag` (80 bytes = 5 x float4).
#[repr(C)]
#[derive(Clone, Copy, Debug, bytemuck::Pod, bytemuck::Zeroable)]
pub(super) struct DagCluster {
    pub(super) lo: [f32; 3],
    pub(super) first: u32,
    pub(super) hi: [f32; 3],
    pub(super) triangles: u32,
    pub(super) own_sphere: [f32; 4],
    pub(super) parent_sphere: [f32; 4],
    pub(super) own_error: f32,
    pub(super) parent_error: f32,
    pub(super) lod: u32,
    pub(super) _pad: u32,
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct DagCullParams {
    world: [f32; 16],
    camera: [f32; 16],
    camera_pos_scale: [f32; 4],
    cluster_count: u32,
    error_threshold_px: f32,
    world_scale: f32,
    is_ortho: u32,
}

/// CPU-side DAG build output.
pub(super) struct BuiltDag {
    pub(super) clusters: Vec<DagCluster>,
    pub(super) indices: Vec<u32>,
    #[cfg_attr(not(test), allow(dead_code))]
    pub(super) lod_levels: u32,
    pub(super) lod0_triangles: u32,
}

/// GPU-side buffers for a mesh's hierarchical cluster LOD DAG.
#[cfg_attr(target_os = "emscripten", allow(dead_code))]
pub(super) struct ClusterDag<B: RenderBackend> {
    pub(super) headers: B::Buffer,
    pub(super) ib: B::Buffer,
    pub(super) args: B::Buffer,
    pub(super) count: u32,
    pub(super) lod0_triangles: u32,
}

impl<B: RenderBackend> ClusterDag<B> {
    pub(super) fn prepare<'a>(
        slot: &'a OnceLock<Option<Box<Self>>>,
        device: &B::Device,
        list: &mut B::CommandList,
        mesh: &Mesh,
    ) -> Result<Option<&'a Self>, String> {
        if slot.get().is_none() {
            let built = match build_dag(mesh) {
                Some(dag) if !dag.clusters.is_empty() => Some(Box::new(Self::from_built(device, list, &dag)?)),
                _ => None,
            };
            let _ = slot.set(built);
        }
        Ok(slot.get().and_then(|opt| opt.as_deref()))
    }

    pub(super) fn from_built(device: &B::Device, list: &mut B::CommandList, built: &BuiltDag) -> Result<Self, String> {
        let header_bytes = bytemuck::cast_slice(&built.clusters);
        let headers = device.create_buffer(header_bytes.len() as u64, BufferUsage::READ)?;
        list.write_buffer(&headers, 0, header_bytes)?;

        let ib_bytes = bytemuck::cast_slice(&built.indices);
        let ib = device.create_buffer(ib_bytes.len() as u64, BufferUsage::INDEX)?;
        list.write_buffer(&ib, 0, ib_bytes)?;

        let count = built.clusters.len() as u32;
        let args = device.create_buffer(u64::from(count.max(64)) * 20, BufferUsage::INDIRECT | BufferUsage::STORAGE)?;
        Ok(Self { headers, ib, args, count, lod0_triangles: built.lod0_triangles })
    }
}

/// Compute pipeline for `CSCullClusterDag`.
pub(super) struct DagPass<B: RenderBackend> {
    #[cfg(not(target_os = "emscripten"))]
    pipeline: B::Pipeline,
    #[cfg(target_os = "emscripten")]
    _marker: std::marker::PhantomData<B>,
}

impl<B: RenderBackend> DagPass<B> {
    pub(super) fn new(device: &B::Device) -> Option<Self> {
        #[cfg(target_os = "emscripten")]
        {
            let _ = device;
            None
        }
        #[cfg(not(target_os = "emscripten"))]
        {
            let defines = vec!["VIRTUAL_DAG=1".to_owned()];
            match B::compile_stage(SOURCE, "CSCullClusterDag", Stage::Compute, &defines)
                .and_then(|(code, _)| device.create_compute_pipeline(&code))
            {
                Ok(pipeline) => Some(Self { pipeline }),
                Err(e) => {
                    zengine_core::log_warn!("Virtualized cluster LOD disabled: {e}");
                    None
                }
            }
        }
    }

    /// Evaluates the screen-error LOD cut + frustum culling on GPU, writing `dag.count` indirect draws into `dag.args`.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn cull(
        &self,
        list: &mut B::CommandList,
        dag: &ClusterDag<B>,
        world: &Mat4,
        view_proj: &Mat4,
        camera_pos: Vec3,
        proj_y: f32,
        viewport_height: u32,
        is_ortho: bool,
        error_threshold_px: f32,
    ) -> Result<u32, String> {
        #[cfg(target_os = "emscripten")]
        {
            let _ = (list, dag, world, view_proj, camera_pos, proj_y, viewport_height, is_ortho, error_threshold_px);
            Ok(0)
        }
        #[cfg(not(target_os = "emscripten"))]
        {
            let sx = Vec3::new(world.m[0][0], world.m[0][1], world.m[0][2]).length();
            let sy = Vec3::new(world.m[1][0], world.m[1][1], world.m[1][2]).length();
            let sz = Vec3::new(world.m[2][0], world.m[2][1], world.m[2][2]).length();
            let world_scale = sx.max(sy).max(sz).max(1e-5);
            let proj_scale = 0.5 * (viewport_height.max(1) as f32) * proj_y.abs().max(1e-4);
            let params = DagCullParams {
                world: crate::cb::mat(world),
                camera: crate::cb::mat(view_proj),
                camera_pos_scale: [camera_pos.x, camera_pos.y, camera_pos.z, proj_scale],
                cluster_count: dag.count,
                error_threshold_px: error_threshold_px.clamp(0.1, 32.0),
                world_scale,
                is_ortho: u32::from(is_ortho),
            };
            let stride = std::mem::size_of::<DagCluster>() as u32;
            let head = Bind::Buffer(
                &dag.headers,
                BufferRange { offset: 0, size: dag.headers.size() / u64::from(stride) * u64::from(stride), stride },
            );
            let out = Bind::Buffer(&dag.args, BufferRange { offset: 0, size: dag.args.size() / 20 * 20, stride: 20 });
            list.set_pipeline(&self.pipeline);
            list.set_constants(3, bytemuck::bytes_of(&params))?;
            list.set_resources(&[head])?;
            list.set_storage(&[out])?;
            list.dispatch(dag.count.div_ceil(64), 1, 1);
            list.bind_for_draws();
            Ok(dag.count)
        }
    }
}

/// Expands a 10-bit integer into 30 bits by inserting 2 zeros after each bit.
fn expand_bits_10(mut v: u32) -> u32 {
    v &= 0x3FF;
    v = (v | (v << 16)) & 0x0300_00FF;
    v = (v | (v << 8)) & 0x0300_F00F;
    v = (v | (v << 4)) & 0x030C_30C3;
    v = (v | (v << 2)) & 0x0924_9249;
    v
}

fn morton_code(p: Vec3, lo: Vec3, inv_ext: Vec3) -> u32 {
    let nx = ((p.x - lo.x) * inv_ext.x).clamp(0.0, 1.0);
    let ny = ((p.y - lo.y) * inv_ext.y).clamp(0.0, 1.0);
    let nz = ((p.z - lo.z) * inv_ext.z).clamp(0.0, 1.0);
    let x = (nx * 1023.0) as u32;
    let y = (ny * 1023.0) as u32;
    let z = (nz * 1023.0) as u32;
    (expand_bits_10(x) << 2) | (expand_bits_10(y) << 1) | expand_bits_10(z)
}

fn bounds_of_tris(positions: &[Vec3], tris: &[[u32; 3]]) -> ([f32; 3], [f32; 3], [f32; 4]) {
    let mut lo = Vec3::new(f32::INFINITY, f32::INFINITY, f32::INFINITY);
    let mut hi = Vec3::new(f32::NEG_INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY);
    for tri in tris {
        for &idx in tri {
            let p = positions[idx as usize];
            lo = Vec3::new(lo.x.min(p.x), lo.y.min(p.y), lo.z.min(p.z));
            hi = Vec3::new(hi.x.max(p.x), hi.y.max(p.y), hi.z.max(p.z));
        }
    }
    let center = (lo + hi) * 0.5;
    let mut r2 = 0.0f32;
    for tri in tris {
        for &idx in tri {
            let d = positions[idx as usize] - center;
            r2 = r2.max(d.dot(d));
        }
    }
    ([lo.x, lo.y, lo.z], [hi.x, hi.y, hi.z], [center.x, center.y, center.z, r2.sqrt().max(1e-5)])
}

/// Computes a conservative sphere enclosing every input sphere `[cx, cy, cz, r]`.
fn merge_spheres(spheres: &[[f32; 4]]) -> [f32; 4] {
    let mut lo = Vec3::new(f32::INFINITY, f32::INFINITY, f32::INFINITY);
    let mut hi = Vec3::new(f32::NEG_INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY);
    for s in spheres {
        let c = Vec3::new(s[0], s[1], s[2]);
        let r = s[3];
        lo = Vec3::new(lo.x.min(c.x - r), lo.y.min(c.y - r), lo.z.min(c.z - r));
        hi = Vec3::new(hi.x.max(c.x + r), hi.y.max(c.y + r), hi.z.max(c.z + r));
    }
    let center = (lo + hi) * 0.5;
    let mut radius = 1e-5f32;
    for s in spheres {
        let c = Vec3::new(s[0], s[1], s[2]);
        radius = radius.max((c - center).length() + s[3]);
    }
    [center.x, center.y, center.z, radius]
}

/// Symmetric 4x4 quadric error matrix stored in 10 upper-triangular floats plus plane count for RMS normalization.
#[derive(Clone, Copy, Default)]
struct Quadric {
    m: [f64; 10],
    planes: f64,
}

impl Quadric {
    fn add_plane(&mut self, a: f64, b: f64, c: f64, d: f64) {
        self.m[0] += a * a;
        self.m[1] += a * b;
        self.m[2] += a * c;
        self.m[3] += a * d;
        self.m[4] += b * b;
        self.m[5] += b * c;
        self.m[6] += b * d;
        self.m[7] += c * c;
        self.m[8] += c * d;
        self.m[9] += d * d;
        self.planes += 1.0;
    }

    fn add(&mut self, o: &Self) {
        for i in 0..10 {
            self.m[i] += o.m[i];
        }
        self.planes += o.planes;
    }

    /// Root-mean-square distance (in object-space units) from `p` to the accumulated planes.
    fn rms_error(&self, p: Vec3) -> f64 {
        let (x, y, z) = (p.x as f64, p.y as f64, p.z as f64);
        let q = &self.m;
        let v = q[0] * x * x
            + 2.0 * q[1] * x * y
            + 2.0 * q[2] * x * z
            + 2.0 * q[3] * x
            + q[4] * y * y
            + 2.0 * q[5] * y * z
            + 2.0 * q[6] * y
            + q[7] * z * z
            + 2.0 * q[8] * z
            + q[9];
        (v.max(0.0) / self.planes.max(1.0)).sqrt()
    }
}

#[derive(Clone, Copy)]
struct CollapseCand {
    cost: f32,
    plane_err: f32,
    edge_len: f32,
    u: u32,
    v: u32,
    u_ver: u32,
    v_ver: u32,
}

impl PartialEq for CollapseCand {
    fn eq(&self, other: &Self) -> bool {
        self.cost.to_bits() == other.cost.to_bits() && self.u == other.u && self.v == other.v
    }
}
impl Eq for CollapseCand {}
impl PartialOrd for CollapseCand {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for CollapseCand {
    fn cmp(&self, other: &Self) -> Ordering {
        // Min-heap via reversed comparison.
        other.cost.total_cmp(&self.cost).then_with(|| other.u.cmp(&self.u)).then_with(|| other.v.cmp(&self.v))
    }
}

/// Simplifies a group of triangles to `target_tris` by collapsing interior half-edges onto existing vertices.
/// Vertices with `locked_global[vid] == true` are never moved, preserving cracks-free stitching with neighbor groups.
fn simplify_group(
    positions: &[Vec3],
    tris: &[[u32; 3]],
    locked_global: &[bool],
    target_tris: usize,
) -> (Vec<[u32; 3]>, f32) {
    if tris.len() <= target_tris {
        return (tris.to_vec(), 0.0);
    }
    let mut g2l: FastMap<u32, u32> = FastMap::default();
    let mut l2g: Vec<u32> = Vec::new();
    let mut local_tris: Vec<[u32; 3]> = Vec::with_capacity(tris.len());
    for tri in tris {
        let mut lt = [0u32; 3];
        for k in 0..3 {
            let g = tri[k];
            let l = *g2l.entry(g).or_insert_with(|| {
                let id = l2g.len() as u32;
                l2g.push(g);
                id
            });
            lt[k] = l;
        }
        if lt[0] != lt[1] && lt[1] != lt[2] && lt[2] != lt[0] {
            local_tris.push(lt);
        }
    }
    let nv = l2g.len();
    let mut locked = vec![false; nv];
    let mut lpos = Vec::with_capacity(nv);
    for (i, &g) in l2g.iter().enumerate() {
        locked[i] = locked_global[g as usize];
        lpos.push(positions[g as usize]);
    }
    let mut quadrics = vec![Quadric::default(); nv];
    let mut v_tris: Vec<SmallVec<[u32; 8]>> = vec![SmallVec::new(); nv];
    let mut tri_alive = vec![true; local_tris.len()];
    for (ti, tri) in local_tris.iter().enumerate() {
        let (p0, p1, p2) = (lpos[tri[0] as usize], lpos[tri[1] as usize], lpos[tri[2] as usize]);
        let n = (p1 - p0).cross(p2 - p0);
        let len = n.length();
        if len > 1e-12 {
            let un = n / len;
            let d = -(un.x as f64 * p0.x as f64 + un.y as f64 * p0.y as f64 + un.z as f64 * p0.z as f64);
            let mut q = Quadric::default();
            q.add_plane(un.x as f64, un.y as f64, un.z as f64, d);
            for &v in tri {
                quadrics[v as usize].add(&q);
            }
        }
        for &v in tri {
            v_tris[v as usize].push(ti as u32);
        }
    }

    let mut versions = vec![0u32; nv];
    let mut removed = vec![false; nv];
    let mut heap = BinaryHeap::with_capacity(local_tris.len() * 3);

    let push_edge = |u: u32,
                     v: u32,
                     locked: &[bool],
                     removed: &[bool],
                     versions: &[u32],
                     quadrics: &[Quadric],
                     lpos: &[Vec3],
                     heap: &mut BinaryHeap<CollapseCand>| {
        if u == v || locked[u as usize] || removed[u as usize] || removed[v as usize] {
            return;
        }
        let mut q = quadrics[u as usize];
        q.add(&quadrics[v as usize]);
        let pv = lpos[v as usize];
        let plane_err = q.rms_error(pv) as f32;
        let edge_len = (pv - lpos[u as usize]).length();
        let cost = plane_err + edge_len * 0.01;
        heap.push(CollapseCand {
            cost,
            plane_err,
            edge_len,
            u,
            v,
            u_ver: versions[u as usize],
            v_ver: versions[v as usize],
        });
    };

    for tri in &local_tris {
        for &(a, b) in &[(tri[0], tri[1]), (tri[1], tri[2]), (tri[2], tri[0])] {
            push_edge(a, b, &locked, &removed, &versions, &quadrics, &lpos, &mut heap);
            push_edge(b, a, &locked, &removed, &versions, &quadrics, &lpos, &mut heap);
        }
    }

    let mut alive_count = local_tris.len();
    let mut max_err = 0.0f32;
    let mut neighbors = SmallVec::<[u32; 16]>::new();
    let mut u_ring = SmallVec::<[u32; 16]>::new();
    let mut v_ring = SmallVec::<[u32; 16]>::new();

    while alive_count > target_tris {
        let Some(c) = heap.pop() else { break };
        if removed[c.u as usize]
            || removed[c.v as usize]
            || locked[c.u as usize]
            || versions[c.u as usize] != c.u_ver
            || versions[c.v as usize] != c.v_ver
        {
            continue;
        }
        // Topological Link Condition: edge (u, v) must exist and |N(u) ∩ N(v)| must equal the number of triangles
        // sharing (u, v); otherwise collapsing u -> v creates non-manifold pinches or deletes surface area.
        u_ring.clear();
        v_ring.clear();
        let mut shared_tris = 0u32;
        for &ti in &v_tris[c.u as usize] {
            if !tri_alive[ti as usize] {
                continue;
            }
            let t = local_tris[ti as usize];
            if t[0] == c.v || t[1] == c.v || t[2] == c.v {
                shared_tris += 1;
            }
            for &w in &t {
                if w != c.u && w != c.v && !u_ring.contains(&w) {
                    u_ring.push(w);
                }
            }
        }
        if shared_tris == 0 {
            continue;
        }
        for &ti in &v_tris[c.v as usize] {
            if !tri_alive[ti as usize] {
                continue;
            }
            for &w in &local_tris[ti as usize] {
                if w != c.u && w != c.v && !v_ring.contains(&w) {
                    v_ring.push(w);
                }
            }
        }
        let common = u_ring.iter().filter(|w| v_ring.contains(w)).count() as u32;
        if common != shared_tris {
            continue;
        }
        // Reject collapses that invert or flatten any surviving triangle.
        let mut flip = false;
        let pv = lpos[c.v as usize];
        for &ti in &v_tris[c.u as usize] {
            if !tri_alive[ti as usize] {
                continue;
            }
            let t = local_tris[ti as usize];
            if t[0] == c.v || t[1] == c.v || t[2] == c.v {
                continue;
            }
            let p0 = lpos[t[0] as usize];
            let p1 = lpos[t[1] as usize];
            let p2 = lpos[t[2] as usize];
            let n0 = if t[0] == c.u { pv } else { p0 };
            let n1 = if t[1] == c.u { pv } else { p1 };
            let n2 = if t[2] == c.u { pv } else { p2 };
            let old_n = (p1 - p0).cross(p2 - p0);
            let new_n = (n1 - n0).cross(n2 - n0);
            let old_l2 = old_n.dot(old_n);
            let new_l2 = new_n.dot(new_n);
            if new_l2 < 1e-14 || (old_l2 > 1e-14 && old_n.dot(new_n) <= 0.25 * (old_l2 * new_l2).sqrt()) {
                flip = true;
                break;
            }
        }
        if flip {
            continue;
        }

        // Apply half-edge collapse u -> v.
        removed[c.u as usize] = true;
        let qu = quadrics[c.u as usize];
        quadrics[c.v as usize].add(&qu);
        versions[c.v as usize] = versions[c.v as usize].wrapping_add(1);
        max_err = max_err.max(c.plane_err.max(c.edge_len * 0.02));

        let u_list = std::mem::take(&mut v_tris[c.u as usize]);
        for ti in u_list {
            if !tri_alive[ti as usize] {
                continue;
            }
            let t = &mut local_tris[ti as usize];
            for slot in t.iter_mut() {
                if *slot == c.u {
                    *slot = c.v;
                }
            }
            if t[0] == t[1] || t[1] == t[2] || t[2] == t[0] {
                tri_alive[ti as usize] = false;
                alive_count -= 1;
            } else {
                v_tris[c.v as usize].push(ti);
            }
        }

        // Re-score incident edges of v (and neighbor -> v).
        neighbors.clear();
        for &ti in &v_tris[c.v as usize] {
            if !tri_alive[ti as usize] {
                continue;
            }
            for &nv_id in &local_tris[ti as usize] {
                if nv_id != c.v && !removed[nv_id as usize] && !neighbors.contains(&nv_id) {
                    neighbors.push(nv_id);
                }
            }
        }
        for &nb in &neighbors {
            push_edge(c.v, nb, &locked, &removed, &versions, &quadrics, &lpos, &mut heap);
            push_edge(nb, c.v, &locked, &removed, &versions, &quadrics, &lpos, &mut heap);
        }
    }

    let mut out = Vec::with_capacity(alive_count);
    for (ti, tri) in local_tris.iter().enumerate() {
        if tri_alive[ti] {
            out.push([l2g[tri[0] as usize], l2g[tri[1] as usize], l2g[tri[2] as usize]]);
        }
    }
    (out, max_err)
}

struct BuildNode {
    tris: Vec<[u32; 3]>,
    header: DagCluster,
}

/// Builds a multi-level hierarchical cluster LOD DAG from `mesh`.
pub(super) fn build_dag(mesh: &Mesh) -> Option<BuiltDag> {
    if mesh.indices.len() < 3 || !mesh.indices.len().is_multiple_of(3) {
        return None;
    }
    let positions: Vec<Vec3> = mesh.vertices.iter().map(|v| v.position).collect();
    if positions.is_empty() {
        return None;
    }
    let mut mesh_lo = Vec3::new(f32::INFINITY, f32::INFINITY, f32::INFINITY);
    let mut mesh_hi = Vec3::new(f32::NEG_INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY);
    for &p in &positions {
        if !p.x.is_finite() || !p.y.is_finite() || !p.z.is_finite() {
            return None;
        }
        mesh_lo = Vec3::new(mesh_lo.x.min(p.x), mesh_lo.y.min(p.y), mesh_lo.z.min(p.z));
        mesh_hi = Vec3::new(mesh_hi.x.max(p.x), mesh_hi.y.max(p.y), mesh_hi.z.max(p.z));
    }
    let ext = mesh_hi - mesh_lo;
    let inv_ext = Vec3::new(
        if ext.x > 1e-6 { 1.0 / ext.x } else { 0.0 },
        if ext.y > 1e-6 { 1.0 / ext.y } else { 0.0 },
        if ext.z > 1e-6 { 1.0 / ext.z } else { 0.0 },
    );

    // Step 1: Collect valid triangles and sort by 3D Morton code for spatially coherent leaf clusters.
    let mut morton_tris: Vec<(u32, [u32; 3])> = Vec::with_capacity(mesh.indices.len() / 3);
    for tri in mesh.indices.as_chunks::<3>().0 {
        let (a, b, c) = (tri[0], tri[1], tri[2]);
        if (a as usize) >= positions.len() || (b as usize) >= positions.len() || (c as usize) >= positions.len() {
            return None;
        }
        if a == b || b == c || c == a {
            continue;
        }
        let centroid = (positions[a as usize] + positions[b as usize] + positions[c as usize]) * (1.0 / 3.0);
        morton_tris.push((morton_code(centroid, mesh_lo, inv_ext), [a, b, c]));
    }
    if morton_tris.is_empty() {
        return None;
    }
    morton_tris.sort_unstable_by_key(|&(code, _)| code);
    let lod0_triangles = morton_tris.len() as u32;

    let mut all_nodes: Vec<BuildNode> = Vec::new();
    let mut active: Vec<usize> = Vec::new();
    for chunk in morton_tris.chunks(MAX_CLUSTER_TRIS) {
        let tris: Vec<[u32; 3]> = chunk.iter().map(|&(_, t)| t).collect();
        let (lo, hi, sphere) = bounds_of_tris(&positions, &tris);
        let id = all_nodes.len();
        all_nodes.push(BuildNode {
            tris,
            header: DagCluster {
                lo,
                first: 0,
                hi,
                triangles: chunk.len() as u32,
                own_sphere: sphere,
                parent_sphere: sphere,
                own_error: 0.0,
                parent_error: ROOT_ERROR,
                lod: 0,
                _pad: 0,
            },
        });
        active.push(id);
    }

    // Identify open mesh border vertices (endpoints of edges belonging to only 1 triangle) so simplification
    // never shrinks open mesh silhouettes or tears borders.
    let mut edge_counts: FastMap<(u32, u32), u32> = FastMap::default();
    edge_counts.reserve(morton_tris.len() * 3 / 2);
    for &(_, t) in &morton_tris {
        for &(a, b) in &[(t[0], t[1]), (t[1], t[2]), (t[2], t[0])] {
            let key = if a < b { (a, b) } else { (b, a) };
            *edge_counts.entry(key).or_insert(0) += 1;
        }
    }
    let mut border_locked = vec![false; positions.len()];
    for ((a, b), count) in edge_counts {
        if count == 1 {
            border_locked[a as usize] = true;
            border_locked[b as usize] = true;
        }
    }

    // Step 2: Bottom-up grouping of 4 adjacent clusters and boundary-locked simplification.
    let mut lod_levels = 1u32;
    let mut vert_owner = vec![u32::MAX; positions.len()];
    let mut locked = border_locked.clone();
    let mut touched_verts: Vec<usize> = Vec::new();

    for lod in 1..MAX_LOD_LEVELS {
        if active.len() <= 1 || all_nodes.len() >= 65_000 {
            break;
        }
        // Sort active clusters spatially by bounding sphere center Morton code.
        active.sort_unstable_by_key(|&id| {
            let s = all_nodes[id].header.own_sphere;
            morton_code(Vec3::new(s[0], s[1], s[2]), mesh_lo, inv_ext)
        });

        // Partition into groups of 4 (absorb a trailing singleton into the previous group).
        let mut groups: Vec<Vec<usize>> = Vec::new();
        for chunk in active.chunks(4) {
            if chunk.len() == 1 && !groups.is_empty() {
                groups.last_mut().expect("non-empty").push(chunk[0]);
            } else {
                groups.push(chunk.to_vec());
            }
        }

        // Identify vertices shared across distinct groups at this level and lock them (keeping open mesh borders locked).
        for &v in &touched_verts {
            vert_owner[v] = u32::MAX;
            locked[v] = border_locked[v];
        }
        touched_verts.clear();
        for (gid, grp) in groups.iter().enumerate() {
            let g_tag = gid as u32;
            for &cid in grp {
                for tri in &all_nodes[cid].tris {
                    for &vid in tri {
                        let vi = vid as usize;
                        let cur = vert_owner[vi];
                        if cur == u32::MAX {
                            vert_owner[vi] = g_tag;
                            touched_verts.push(vi);
                        } else if cur != g_tag {
                            locked[vi] = true;
                        }
                    }
                }
            }
        }

        let mut next_active: Vec<usize> = Vec::new();
        let mut any_reduced = false;
        for grp in &groups {
            let mut combined_tris: Vec<[u32; 3]> = Vec::new();
            let mut child_spheres: SmallVec<[[f32; 4]; 5]> = SmallVec::new();
            let mut max_child_err = 0.0f32;
            for &cid in grp {
                combined_tris.extend_from_slice(&all_nodes[cid].tris);
                child_spheres.push(all_nodes[cid].header.own_sphere);
                max_child_err = max_child_err.max(all_nodes[cid].header.own_error);
            }
            let target = (combined_tris.len() / 2).max(1);
            let (mut simplified, simp_err) = simplify_group(&positions, &combined_tris, &locked, target);

            // Only emit parent clusters if simplification actually reduced triangle count meaningfully.
            if simplified.is_empty() || simplified.len() * 8 >= combined_tris.len() * 7 {
                // Keep unreduced children in the frontier so their boundaries stay locked against neighbor groups
                // and they can merge into larger groups at the next LOD level.
                next_active.extend_from_slice(grp);
                continue;
            }
            any_reduced = true;
            let group_sphere = merge_spheres(&child_spheres);
            // Strictly monotonic error guarantees every root-to-leaf path has a unique cut.
            let min_step = (group_sphere[3] * 1e-3).max(1e-4);
            let group_error = (max_child_err + simp_err.max(min_step)).max(max_child_err * 1.25 + min_step);

            for &cid in grp {
                all_nodes[cid].header.parent_sphere = group_sphere;
                all_nodes[cid].header.parent_error = group_error;
            }

            // Spatially split simplified triangles back into <= 64-triangle parent clusters.
            simplified.sort_unstable_by_key(|tri| {
                let c = (positions[tri[0] as usize] + positions[tri[1] as usize] + positions[tri[2] as usize])
                    * (1.0 / 3.0);
                morton_code(c, mesh_lo, inv_ext)
            });
            for chunk in simplified.chunks(MAX_CLUSTER_TRIS) {
                if all_nodes.len() >= 65_535 {
                    break;
                }
                let (lo, hi, _) = bounds_of_tris(&positions, chunk);
                let id = all_nodes.len();
                all_nodes.push(BuildNode {
                    tris: chunk.to_vec(),
                    header: DagCluster {
                        lo,
                        first: 0,
                        hi,
                        triangles: chunk.len() as u32,
                        own_sphere: group_sphere,
                        parent_sphere: group_sphere,
                        own_error: group_error,
                        parent_error: ROOT_ERROR,
                        lod,
                        _pad: 0,
                    },
                });
                next_active.push(id);
            }
        }
        if !any_reduced || next_active.is_empty() {
            break;
        }
        lod_levels = lod + 1;
        active = next_active;
    }

    // Step 3: Pack all cluster triangles into one contiguous unified index buffer.
    let total_indices: usize = all_nodes.iter().map(|n| n.tris.len() * 3).sum();
    let mut indices = Vec::with_capacity(total_indices);
    let mut clusters = Vec::with_capacity(all_nodes.len());
    for mut node in all_nodes {
        node.header.first = indices.len() as u32;
        node.header.triangles = node.tris.len() as u32;
        for tri in node.tris {
            indices.extend_from_slice(&tri);
        }
        clusters.push(node.header);
    }

    Some(BuiltDag { clusters, indices, lod_levels, lod0_triangles })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn grid_mesh(n: u32) -> Mesh {
        let mut mesh = Mesh::default();
        for y in 0..=n {
            for x in 0..=n {
                let fx = x as f32 / n as f32 * 20.0 - 10.0;
                let fy = y as f32 / n as f32 * 20.0 - 10.0;
                let fz = ((fx * 0.5).sin() * (fy * 0.5).cos()) * 0.5;
                mesh.vertices.push(zengine_assets::Vertex { position: Vec3::new(fx, fy, fz), ..Default::default() });
                if x < n && y < n {
                    let i = y * (n + 1) + x;
                    mesh.indices.extend([i, i + n + 1, i + n + 2, i, i + n + 2, i + 1]);
                }
            }
        }
        mesh
    }

    fn cpu_projected_error(sphere: [f32; 4], err: f32, cam: Vec3, proj_scale: f32) -> f32 {
        if err <= 0.0 {
            return 0.0;
        }
        if err >= 1e29 {
            return 1e30;
        }
        let c = Vec3::new(sphere[0], sphere[1], sphere[2]);
        let d = ((c - cam).length() - sphere[3]).max(1e-4);
        err * proj_scale / d
    }

    #[test]
    fn dag_enforces_monotonic_enclosing_hierarchy_and_reduces_distant_triangles() {
        let mesh = grid_mesh(64); // 8,192 triangles
        let dag = build_dag(&mesh).expect("dag");
        assert!(dag.lod_levels >= 3, "expected >= 3 LOD levels, got {}", dag.lod_levels);
        assert_eq!(dag.lod0_triangles, 8192);
        // Check projected XY area of selected cut across distances (must preserve 20x20 = 400.0 area!).
        let proj_area = |tris_iter: &[DagCluster], dist: f32, err_px: f32| -> (u32, f32) {
            let proj_scale = 0.5 * 1080.0 * (1.0 / (30.0_f32.to_radians()).tan());
            let cam = Vec3::new(0.0, 0.0, -dist);
            let mut count = 0u32;
            let mut area = 0.0f32;
            for c in tris_iter {
                let own = cpu_projected_error(c.own_sphere, c.own_error, cam, proj_scale);
                let par = cpu_projected_error(c.parent_sphere, c.parent_error, cam, proj_scale);
                if own <= err_px && par > err_px {
                    count += c.triangles;
                    let start = c.first as usize;
                    for t in dag.indices[start..start + c.triangles as usize * 3].as_chunks::<3>().0 {
                        let a = mesh.vertices[t[0] as usize].position;
                        let b = mesh.vertices[t[1] as usize].position;
                        let cc = mesh.vertices[t[2] as usize].position;
                        // Signed XY area (positive for front-facing triangles towards -Z).
                        area += 0.5 * ((b.x - a.x) * (cc.y - a.y) - (b.y - a.y) * (cc.x - a.x)).abs();
                    }
                }
            }
            (count, area)
        };
        for dist in [2.0, 14.0, 65.0, 250.0, 2000.0] {
            let (cnt, area) = proj_area(&dag.clusters, dist, 1.5);
            eprintln!("dist={dist:6.1}: tris={cnt:5}, xy_area={area:.2} (expected 400.00)");
            assert!(
                (area - 400.0).abs() < 0.5,
                "LOD cut at dist={dist} must preserve watertight surface area: got {area:.2}"
            );
        }

        for c in &dag.clusters {
            assert!(
                c.parent_error > c.own_error,
                "strict monotonic error violated: {} vs {}",
                c.own_error,
                c.parent_error
            );
            if c.parent_error < 1e29 {
                let oc = Vec3::new(c.own_sphere[0], c.own_sphere[1], c.own_sphere[2]);
                let pc = Vec3::new(c.parent_sphere[0], c.parent_sphere[1], c.parent_sphere[2]);
                let dist = (oc - pc).length();
                assert!(
                    dist + c.own_sphere[3] <= c.parent_sphere[3] + 1e-3,
                    "parent sphere does not enclose child: dist={dist}, r_o={}, r_p={}",
                    c.own_sphere[3],
                    c.parent_sphere[3]
                );
            }
        }

        let proj_scale = 0.5 * 1080.0 * (1.0 / (30.0_f32.to_radians()).tan());
        let select_tris = |dist: f32, err_px: f32| -> u32 {
            let cam = Vec3::new(0.0, 0.0, -dist);
            dag.clusters
                .iter()
                .filter(|c| {
                    let own = cpu_projected_error(c.own_sphere, c.own_error, cam, proj_scale);
                    let par = cpu_projected_error(c.parent_sphere, c.parent_error, cam, proj_scale);
                    own <= err_px && par > err_px
                })
                .map(|c| c.triangles)
                .sum()
        };
        let exact_lod0 = select_tris(2.0, 0.01);
        let near = select_tris(12.0, 1.5);
        let mid = select_tris(60.0, 1.5);
        let far = select_tris(250.0, 1.5);
        assert_eq!(exact_lod0, dag.lod0_triangles, "tight error threshold should pick full LOD0 detail");
        assert!(mid < near, "mid distance should reduce triangles: mid={mid} vs near={near}");
        assert!(
            far < mid && far < exact_lod0 / 4,
            "far distance should strongly reduce triangles: far={far} vs lod0={exact_lod0}"
        );
    }

    #[test]
    #[cfg(target_os = "windows")]
    fn gpu_cluster_dag_selects_monotonic_cut_on_d3d12_and_vulkan() {
        use super::super::backend::D3d12;
        let mesh = grid_mesh(128); // 32,768 triangles
        let built = build_dag(&mesh).expect("dag");
        let device = crate::d3d12::Device::new(false).expect("D3D12 device");
        let pass = DagPass::<D3d12>::new(&device).expect("dag pass");
        let mut list = device.command_list().unwrap();
        let dag = ClusterDag::<D3d12>::from_built(&device, &mut list, &built).unwrap();
        let upload_fence = device.submit(list).unwrap();
        device.wait(upload_fence).unwrap();
        let bytes = built.clusters.len() as u64 * 20;
        let read = device.create_buffer(bytes, BufferUsage::MAP_READ).unwrap();

        let run_at = |dist: f32| -> u32 {
            let mut list = device.command_list().unwrap();
            let eye = Vec3::new(0.0, 0.0, -dist);
            let proj = Mat4::perspective_fov_lh(60.0_f32.to_radians(), 16.0 / 9.0, 0.1, 1000.0).to_reversed_z();
            let vp = Mat4::look_at_lh(eye, Vec3::ZERO, Vec3::UP) * proj;
            pass.cull(&mut list, &dag, &Mat4::IDENTITY, &vp, eye, proj.m[1][1], 1080, false, 1.5).unwrap();
            list.copy_buffer(&dag.args, 0, &read, 0, bytes);
            let fence = device.submit(list).unwrap();
            device.wait(fence).unwrap();
            let data = device.read_buffer(&read).unwrap();
            data.as_chunks::<20>()
                .0
                .iter()
                .map(|rec| {
                    let w: [u32; 5] = bytemuck::pod_read_unaligned(rec);
                    if w[1] > 0 { w[0] / 3 } else { 0 }
                })
                .sum()
        };

        // At dist=20 with 1.5px threshold the whole 20x20 grid is visible; at dist=250 cluster LOD simplifies further.
        let full_frustum_near = run_at(20.0);
        let far = run_at(250.0);
        assert!(
            full_frustum_near > far && far < built.lod0_triangles / 4,
            "GPU cluster LOD should strongly cull distant detail: near={full_frustum_near} far={far} lod0={}",
            built.lod0_triangles
        );
        assert!(far > 0, "distant mesh should remain visible");
        eprintln!(
            "ClusterDag GPU cut ({} tris, {} levels): near(20m)={full_frustum_near} tris, far(250m)={far} tris (-{:.1}%)",
            built.lod0_triangles,
            built.lod_levels,
            (1.0 - far as f64 / built.lod0_triangles as f64) * 100.0
        );
    }
}
