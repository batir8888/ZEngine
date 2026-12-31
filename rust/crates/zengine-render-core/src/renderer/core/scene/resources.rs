//! GPU mesh, pose, morph, lightmap, sampler and material binding resources for [`super::ScenePass`].

use super::super::custom;
use super::super::mesh_pool;
use super::super::*;
use crate::renderer::draw_list::{self, DrawGpu};
use crate::renderer::frame::{self, Item};
use crate::renderer::lightmaps::LightmapGpu;
use crate::rhi::{BufferRange, BufferUsage};
use zengine_gi_data::SkyImage;

use super::items::Draw;

/// A mesh on the GPU: 48-byte vertices (position, normal, UV, tangent) and 32-bit indices; a skinned one with its skin stream
/// (joints and weights, the second vertex buffer) and the joints its vertices reference.
pub(in crate::renderer) struct OwnMesh<B: RenderBackend> {
    pub(super) clusters: std::sync::OnceLock<Option<Box<super::super::meshlets::Clusters<B>>>>,
    pub(super) id: u64,
    /// The vertices and indices: a page of the mesh pool shared with other meshes ([`mesh_pool`]), or buffers of the
    /// mesh's own ([`NO_PAGE`]: lightmapped copies), from `first_vertex` and `first_index`.
    pub(in super::super) vb: Arc<B::Buffer>,
    pub(in super::super) ib: Arc<B::Buffer>,
    pub(super) page: u32,
    pub(super) first_vertex: u32,
    pub(super) first_index: u32,
    pub(in super::super) indices: u32,
    pub(super) skin: Option<B::Buffer>,
    pub(super) skin_joints: u32,
    /// Second UV set (`TEXCOORD_1`) for non-skinned meshes when not lightmapped.
    pub(super) uv1: Option<B::Buffer>,
    pub(super) _slot: Option<mesh_pool::Slot<B>>,
}

/// [`OwnMesh::page`] of a mesh in buffers of its own.
pub(super) const NO_PAGE: u32 = u32::MAX;

impl<B: RenderBackend> OwnMesh<B> {
    /// Where the mesh's vertices and indices start in its buffers, in bytes.
    pub(in super::super) fn vb_offset(&self) -> u64 {
        self.first_vertex as u64 * mesh_pool::VERTEX_BYTES
    }
    pub(in super::super) fn ib_offset(&self) -> u64 {
        self.first_index as u64 * mesh_pool::INDEX_BYTES
    }
}

/// Samplers of a draw with a material's own shader: s0..s15.
pub(super) const CUSTOM_SAMPLERS: usize = 16;
/// Registers of a mesh draw: t0..t34 (`t34` holds the bindless material table).
pub(in super::super) const MESH_SRVS: usize = 37;

/// Samplers of textures by their import settings: filter, wrap, anisotropy, mipmap LOD bias (milli-levels).
pub(in super::super) struct TextureSamplers<B: RenderBackend> {
    map: FastMap<(i32, i32, i32, i16), B::Sampler>,
    global_aniso: i32,
}

impl<B: RenderBackend> Default for TextureSamplers<B> {
    fn default() -> Self {
        Self { map: FastMap::default(), global_aniso: 8 }
    }
}

/// Computes the sampler cache key `(filter, wrap, aniso, mip_lod_bias_milli)` for a texture and global anisotropy.
pub(in super::super) fn sampler_key_for(tex: &Texture, global_aniso: i32) -> (i32, i32, i32, i16) {
    let filter = tex.filter_mode.clamp(0, 2);
    let wrap = tex.wrap_mode.clamp(0, 2);
    let aniso = if filter == 2 && global_aniso != 8 { global_aniso.clamp(1, 16) } else { tex.aniso_level.clamp(1, 16) };
    let bias_milli = (tex.mipmap_bias.clamp(-4.0, 4.0) * 1000.0).round() as i16;
    (filter, wrap, aniso, bias_milli)
}

impl<B: RenderBackend> TextureSamplers<B> {
    /// Sets the view's global anisotropic filtering override (`8` = default, preserve per-texture setting).
    pub(in super::super) fn set_global_aniso(&mut self, aniso: i32) {
        self.global_aniso = aniso.clamp(1, 16);
    }

    /// The sampler for a texture's import settings.
    pub(in super::super) fn get(&mut self, device: &B::Device, tex: &Texture) -> Result<B::Sampler, String> {
        let key = sampler_key_for(tex, self.global_aniso);
        if let Some(s) = self.map.get(&key) {
            return Ok(*s);
        }
        let (filter, wrap, aniso, bias_milli) = key;
        let address = match wrap {
            1 => Address::Clamp,
            2 => Address::Mirror,
            _ => Address::Repeat,
        };
        let mut desc = SamplerDesc::new(if filter > 0 { Filter::Linear } else { Filter::Nearest }, address);
        desc.mip = if filter == 2 { Filter::Linear } else { Filter::Nearest };
        desc.anisotropy = if filter == 2 { aniso as u8 } else { 1 };
        desc.mip_lod_bias_milli = bias_milli;
        let s = device.create_sampler(&desc)?;
        self.map.insert(key, s);
        Ok(s)
    }
}

/// What the mesh draws of a view read besides their material: the sky, reflection probes, light probes, shadow maps
/// and the light grid's cells.
pub(in super::super) struct SceneViews<'a, B: RenderBackend> {
    pub(in super::super) sky: Option<&'a B::View>,
    pub(in super::super) reflections: Option<&'a B::View>,
    pub(in super::super) probes: Option<&'a [B::View; 3]>,
    pub(in super::super) cascades: Option<&'a B::View>,
    pub(in super::super) local: Option<&'a B::View>,
    pub(in super::super) vsm_table: Option<(&'a B::Buffer, BufferRange)>,
    pub(in super::super) cells: Option<(&'a B::Buffer, BufferRange)>,
    pub(in super::super) materials: Option<(&'a B::Buffer, BufferRange)>,
    pub(in super::super) scene_depth: Option<&'a B::View>,
    pub(in super::super) scene_color: Option<&'a B::View>,
}

impl<B: RenderBackend> Clone for SceneViews<'_, B> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<B: RenderBackend> Copy for SceneViews<'_, B> {}

impl<B: RenderBackend> Default for SceneViews<'_, B> {
    fn default() -> Self {
        Self {
            sky: None,
            reflections: None,
            probes: None,
            cascades: None,
            local: None,
            vsm_table: None,
            cells: None,
            materials: None,
            scene_depth: None,
            scene_color: None,
        }
    }
}

impl<'a, B: RenderBackend> SceneViews<'a, B> {
    pub(in super::super) fn bind(&self, binds: &mut [OwnBind<'a, B>; MESH_SRVS]) {
        if let Some(v) = self.sky {
            binds[3] = Bind::Texture(v);
        }
        if let Some(v) = self.reflections {
            binds[20] = Bind::Texture(v);
        }
        if let Some(g) = self.probes {
            (binds[21], binds[22], binds[23]) = (Bind::Texture(&g[0]), Bind::Texture(&g[1]), Bind::Texture(&g[2]));
        }
        if let Some(m) = self.cascades {
            (binds[1], binds[25]) = (Bind::Texture(m), Bind::Texture(m));
        }
        if let Some(m) = self.local {
            (binds[18], binds[26]) = (Bind::Texture(m), Bind::Texture(m));
        }
        if let Some((buffer, range)) = self.vsm_table {
            binds[32] = Bind::Buffer(buffer, range);
        }
        if let Some((buffer, range)) = self.cells {
            binds[33] = Bind::Buffer(buffer, range);
        }
        if let Some((buffer, range)) = self.materials {
            binds[34] = Bind::Buffer(buffer, range);
        }
        if let Some(v) = self.scene_depth {
            binds[35] = Bind::Texture(v);
        }
        if let Some(v) = self.scene_color {
            binds[36] = Bind::Texture(v);
        }
    }
}

/// A material's constants, textures and sampler, once per view.
pub(super) struct MaterialBinds<B: RenderBackend> {
    pub(super) cb: MaterialCb,
    /// Texture registers and views: albedo, normal map, metallic-roughness, occlusion, emission.
    pub(super) views: Vec<(usize, View)>,
    pub(super) sampler: B::Sampler,
}

/// What the backend keeps of a draw list record: the mesh's buffers, a skinned one's pose of this frame and the
/// instance buffers of entity batches.
pub(in crate::renderer) struct OwnDraws<B: RenderBackend>(std::marker::PhantomData<fn() -> B>);

/// The pose of a skinned record this frame: its bone palette and, with its blend shapes or deformer applied, the
/// vertices it draws instead of the mesh's ([`Morphs`]).
pub(in crate::renderer) struct OwnPose<B: RenderBackend> {
    pub(super) palette: Arc<Vec<[f32; 16]>>,
    /// Deformed vertex buffer and monotonic version; None means the mesh's rest vertices (version 0).
    pub(super) vertices: Option<(Arc<B::Buffer>, u64)>,
}

impl<B: RenderBackend> OwnPose<B> {
    /// The vertex buffer and offset the record draws from.
    pub(super) fn vertices<'a>(&'a self, mesh: &'a OwnMesh<B>) -> (&'a B::Buffer, u64) {
        match &self.vertices {
            Some((b, _)) => (b, 0),
            None => (&mesh.vb, mesh.vb_offset()),
        }
    }
}

/// The morphed and deformed vertices of a skinned renderer: written into a ring buffer so the motion pass can still
/// read the previous frame's vertices alongside the current frame's.
pub(super) struct Morph<B: RenderBackend> {
    buffers: [Option<Arc<B::Buffer>>; 3],
    slot: usize,
    version: u64,
    /// Cached mesh-space displacement reach for `MeshRenderer` bounds padding (`G-14.1`).
    reach: f32,
    /// What the current slot holds: the mesh (its address and vertex count), the weights and the versions of the
    /// deformers that move anything (0 past the last).
    mesh: (usize, usize),
    weights: Vec<f32>,
    deformers: [u64; 2],
    /// Binding keys of active GPU deformers for liveness retention when `same == true` (`G-14.1`/`G-14.2`).
    deformer_bindings: [usize; 2],
    /// The update that last drew it (unused ones are dropped).
    pub(super) used: u64,
}

impl<B: RenderBackend> Default for Morph<B> {
    fn default() -> Self {
        Self {
            buffers: [None, None, None],
            slot: 0,
            version: 0,
            reach: 0.0,
            mesh: (0, 0),
            weights: Vec::new(),
            deformers: [0; 2],
            deformer_bindings: [0; 2],
            used: 0,
        }
    }
}

/// Deformed non-skinned vertex buffer, version, and max displacement reach in mesh space.
pub(super) type DeformedMesh<B> = ((Arc<<B as RenderBackend>::Buffer>, u64), f32);

/// Maximum blend shapes evaluated in one `CSMorph` dispatch (matches `float4 weights[16]` in `morph.hlsl`).
const MAX_GPU_MORPH_SHAPES: usize = 64;
/// Maximum dense delta entries (`vertices * shapes`, 32 B each -> <= 32 MiB) cached per mesh on the GPU.
const MAX_GPU_MORPH_ENTRIES: usize = 1_000_000;

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct MorphParams {
    vertex_count: u32,
    shape_count: u32,
    defer_normals: u32,
    _pad: u32,
    weights: [f32; MAX_GPU_MORPH_SHAPES],
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct DeformParams {
    /// `[vertex_count, moves_normals (0/1), in_place (0/1), surface (0: off, 1: start, 2: continue)]`.
    params: [u32; 4],
}

/// Static base vertices and (optionally) dense blend-shape deltas uploaded once per morphed/deformed mesh.
struct GpuMorphMesh<B: RenderBackend> {
    base: Arc<B::Buffer>,
    deltas: Option<Arc<B::Buffer>>,
    adjacency: Option<Arc<B::Buffer>>,
    vertex_count: u32,
    shape_count: u32,
    used: u64,
}

/// Static CSR vertex-to-node binding of a `VertexDeformer` uploaded once per immutable `Arc<Binding>` (`G-14.2`).
struct GpuDeformerBinding<B: RenderBackend> {
    starts: Arc<B::Buffer>,
    influences: Arc<B::Buffer>,
    used: u64,
}

/// Per-deformer reusable GPU buffer holding packed per-node `(dpos.xyz, 0, dnrm.xyz, 0)` offsets (`G-14.2`).
struct GpuDeformerNodes<B: RenderBackend> {
    buffer: Arc<B::Buffer>,
    version: u64,
    used: u64,
}

/// One pending `CSMorph` compute dispatch for the current scene sync.
struct GpuMorphDispatch<B: RenderBackend> {
    base: Arc<B::Buffer>,
    deltas: Arc<B::Buffer>,
    out: Arc<B::Buffer>,
    params: MorphParams,
}

type SharedBuf<B> = Arc<<B as RenderBackend>::Buffer>;
type ResolvedDeformer<B> = (SharedBuf<B>, SharedBuf<B>, SharedBuf<B>, bool);

/// One pending `CSDeform` compute dispatch for the current scene sync (`G-14.2`).
struct GpuDeformDispatch<B: RenderBackend> {
    base: Arc<B::Buffer>,
    starts: Arc<B::Buffer>,
    influences: Arc<B::Buffer>,
    nodes: Arc<B::Buffer>,
    out: Arc<B::Buffer>,
    params: DeformParams,
}

struct GpuNormalDispatch<B: RenderBackend> {
    adjacency: Arc<B::Buffer>,
    out: Arc<B::Buffer>,
    vertex_count: u32,
}

/// For each vertex, the oriented opposite edge of each incident triangle, in source order.
/// The prefix contains absolute word offsets into this same array. Ignore malformed triangles as the CPU does.
fn normal_adjacency(n: usize, indices: &[u32]) -> Option<Vec<u32>> {
    let count = u32::try_from(n).ok()?;
    let triangles = indices.as_chunks::<3>().0.iter().filter(|t| t.iter().all(|&i| i < count));
    let mut next = vec![0u32; n + 1];
    next[0] = count.checked_add(1)?;
    for tri in triangles.clone() {
        for &v in tri {
            let slot = &mut next[v as usize + 1];
            *slot = slot.checked_add(2)?;
        }
    }
    for i in 1..=n {
        next[i] = next[i].checked_add(next[i - 1])?;
    }
    let mut data = Vec::with_capacity(next[n] as usize);
    data.extend_from_slice(&next);
    data.resize(next[n] as usize, 0);
    for &[a, b, c] in triangles {
        for (v, j, k) in [(a, b, c), (b, c, a), (c, a, b)] {
            let slot = &mut next[v as usize];
            data[*slot as usize] = j;
            data[*slot as usize + 1] = k;
            *slot += 2;
        }
    }
    Some(data)
}

fn needs_surface_normals(mesh: &zengine_assets::Mesh, defs: &[&zengine_scene::components::VertexDeformer]) -> bool {
    !crate::program::no_compute() && !mesh.indices.is_empty() && defs.iter().any(|d| !d.moves_normals())
}

/// Two scratch float4s per vertex after the vertex stream, only for indexed position-only deformation.
fn deform_size(count: u64, surface: bool) -> u64 {
    count * (mesh_pool::VERTEX_BYTES + if surface { 32 } else { 0 })
}

/// Cached per-skinned-renderer bone palette and world bounds keyed by bone transform versions (`G-14.2`).
pub(super) struct CachedPose<B: RenderBackend> {
    pub(super) mesh: std::sync::Weak<Mesh>,
    pub(super) bone_versions: SmallVec<[(ObjectId, u32); 64]>,
    pub(super) reach: f32,
    pub(super) morph_ver: u64,
    pub(super) bounds: Aabb,
    pub(super) pose: Arc<OwnPose<B>>,
    pub(super) used: u64,
}

/// Persistent cache of skinned renderer bone palettes so stationary skeletons skip matrix multiplies and `Arc` clones
/// (`G-14.2`).
pub(super) struct PoseCache<B: RenderBackend> {
    pub(super) entries: FastMap<(u64, ObjectId), CachedPose<B>>,
    pub(super) versions_scratch: SmallVec<[(ObjectId, u32); 64]>,
    pub(super) palette_scratch: Vec<[f32; 16]>,
}

impl<B: RenderBackend> Default for PoseCache<B> {
    fn default() -> Self {
        Self { entries: FastMap::default(), versions_scratch: SmallVec::new(), palette_scratch: Vec::new() }
    }
}

/// The vertices of the skinned and morphed renderers that draw their own, by scene and object, the count of updates,
/// CPU vertex uploads, and GPU `CSMorph`/`CSDeform` dispatches queued for this update.
pub(super) struct Morphs<B: RenderBackend> {
    pub(super) of: FastMap<(u64, ObjectId), Morph<B>>,
    pub(super) update: u64,
    next_version: u64,
    vertices: Vec<zengine_assets::Vertex>,
    node_scratch: Vec<[f32; 4]>,
    pub(super) writes: Vec<(Arc<B::Buffer>, Vec<u8>)>,
    pipeline: Option<B::Pipeline>,
    deform_pipeline: Option<B::Pipeline>,
    normal_pipeline: Option<B::Pipeline>,
    normal_dispatches: Vec<GpuNormalDispatch<B>>,
    gpu_meshes: FastMap<(usize, usize), GpuMorphMesh<B>>,
    /// Cached per-shape max vertex position displacement (`sqrt(max_d2)`) per `(mesh_ptr, vcount)` (`G-14.1`).
    shape_max_disp: FastMap<(usize, usize), (Vec<f32>, u64)>,
    gpu_deformer_bindings: FastMap<usize, GpuDeformerBinding<B>>,
    gpu_deformer_nodes: FastMap<(u64, ObjectId, usize), GpuDeformerNodes<B>>,
    dispatches: Vec<GpuMorphDispatch<B>>,
    deform_dispatches: Vec<GpuDeformDispatch<B>>,
}

impl<B: RenderBackend> Default for Morphs<B> {
    fn default() -> Self {
        Self {
            of: FastMap::default(),
            update: 0,
            next_version: 0,
            vertices: Vec::new(),
            node_scratch: Vec::new(),
            writes: Vec::new(),
            pipeline: None,
            deform_pipeline: None,
            normal_pipeline: None,
            normal_dispatches: Vec::new(),
            gpu_meshes: FastMap::default(),
            shape_max_disp: FastMap::default(),
            gpu_deformer_bindings: FastMap::default(),
            gpu_deformer_nodes: FastMap::default(),
            dispatches: Vec::new(),
            deform_dispatches: Vec::new(),
        }
    }
}

impl<B: RenderBackend> Morphs<B> {
    fn can_gpu_morph(mesh: &zengine_assets::Mesh, weights: &[f32]) -> bool {
        !crate::program::no_compute()
            && !weights.is_empty()
            && !mesh.vertices.is_empty()
            && mesh.blend_shapes.len() <= MAX_GPU_MORPH_SHAPES
            && mesh.vertices.len().saturating_mul(mesh.blend_shapes.len()) <= MAX_GPU_MORPH_ENTRIES
    }

    fn touch_gpu_caches(&mut self, scene_uid: u64, oid: ObjectId, key: (usize, usize), bindings: [usize; 2]) {
        let update = self.update;
        if let Some(g) = self.gpu_meshes.get_mut(&key) {
            g.used = update;
        }
        if let Some(d) = self.shape_max_disp.get_mut(&key) {
            d.1 = update;
        }
        for (slot, bkey) in bindings.into_iter().enumerate() {
            if bkey != 0 {
                if let Some(b) = self.gpu_deformer_bindings.get_mut(&bkey) {
                    b.used = update;
                }
                if let Some(n) = self.gpu_deformer_nodes.get_mut(&(scene_uid, oid, slot)) {
                    n.used = update;
                }
            }
        }
    }

    fn blend_shape_reach(&mut self, mesh: &Arc<zengine_assets::Mesh>, weights: &[f32]) -> f32 {
        let key = (Arc::as_ptr(mesh) as usize, mesh.vertices.len());
        let update = self.update;
        let max_disps = self.shape_max_disp.entry(key).or_insert_with(|| {
            let disps = mesh
                .blend_shapes
                .iter()
                .map(|shape| {
                    let mut max_d2 = 0.0f32;
                    for &d in &shape.positions {
                        max_d2 = max_d2.max(d.dot(d));
                    }
                    max_d2.sqrt()
                })
                .collect();
            (disps, update)
        });
        max_disps.1 = update;
        max_disps.0.iter().zip(weights).map(|(&d, &w)| if w == 0.0 { 0.0 } else { d * w.abs() }).sum()
    }

    fn ensure_gpu_mesh(
        &mut self,
        device: &B::Device,
        mesh: &Arc<zengine_assets::Mesh>,
        need_deltas: bool,
    ) -> Option<&GpuMorphMesh<B>> {
        let key = (Arc::as_ptr(mesh) as usize, mesh.vertices.len());
        let vcount = mesh.vertices.len();
        let scount = mesh.blend_shapes.len();
        if self.gpu_meshes.contains_key(&key) {
            let need_upload_deltas = need_deltas && scount > 0 && self.gpu_meshes[&key].deltas.is_none();
            if need_upload_deltas {
                let deltas = self.build_delta_buffer(device, mesh, vcount, scount)?;
                let entry = self.gpu_meshes.get_mut(&key)?;
                entry.deltas = Some(deltas);
            }
            let entry = self.gpu_meshes.get_mut(&key)?;
            entry.used = self.update;
            return Some(entry);
        }
        let base_bytes = resources::mesh_vertex_bytes(mesh);
        let base = Arc::new(device.create_buffer(base_bytes.len().max(48) as u64, BufferUsage::READ).ok()?);
        self.writes.push((base.clone(), base_bytes));
        let deltas =
            if need_deltas && scount > 0 { Some(self.build_delta_buffer(device, mesh, vcount, scount)?) } else { None };
        let entry = GpuMorphMesh {
            base,
            deltas,
            adjacency: None,
            vertex_count: vcount as u32,
            shape_count: scount as u32,
            used: self.update,
        };
        Some(self.gpu_meshes.entry(key).or_insert(entry))
    }

    fn ensure_adjacency(&mut self, device: &B::Device, mesh: &Arc<zengine_assets::Mesh>) -> Option<SharedBuf<B>> {
        let key = (Arc::as_ptr(mesh) as usize, mesh.vertices.len());
        let entry = self.gpu_meshes.get_mut(&key)?;
        if let Some(adjacency) = &entry.adjacency {
            return Some(adjacency.clone());
        }
        let data = normal_adjacency(mesh.vertices.len(), &mesh.indices)?;
        let bytes = bytemuck::cast_slice(&data);
        let buffer = Arc::new(device.create_buffer(bytes.len() as u64, BufferUsage::READ).ok()?);
        self.writes.push((buffer.clone(), bytes.to_vec()));
        entry.adjacency = Some(buffer.clone());
        Some(buffer)
    }

    fn build_delta_buffer(
        &mut self,
        device: &B::Device,
        mesh: &zengine_assets::Mesh,
        vcount: usize,
        scount: usize,
    ) -> Option<Arc<B::Buffer>> {
        // Dense pairs of float4s: (dpos.xyz, 0), (dnrm.xyz, 0) per (shape, vertex).
        let mut delta_f4 = vec![[0.0f32; 4]; scount * vcount * 2];
        for (si, shape) in mesh.blend_shapes.iter().enumerate() {
            let base_idx = si * vcount;
            for (k, &vi) in shape.vertices.iter().enumerate() {
                let vi = vi as usize;
                if vi >= vcount {
                    continue;
                }
                let dst = (base_idx + vi) * 2;
                if let Some(&dp) = shape.positions.get(k) {
                    delta_f4[dst] = [dp.x, dp.y, dp.z, 0.0];
                }
                if let Some(&dn) = shape.normals.get(k) {
                    delta_f4[dst + 1] = [dn.x, dn.y, dn.z, 0.0];
                }
            }
        }
        let delta_bytes: Vec<u8> = bytemuck::cast_slice(&delta_f4).to_vec();
        let deltas = Arc::new(device.create_buffer(delta_bytes.len().max(32) as u64, BufferUsage::READ).ok()?);
        self.writes.push((deltas.clone(), delta_bytes));
        Some(deltas)
    }

    fn ensure_deformer_binding(
        &mut self,
        device: &B::Device,
        deformer: &zengine_scene::components::VertexDeformer,
    ) -> Option<(SharedBuf<B>, SharedBuf<B>)> {
        let bkey = deformer.binding_key();
        if let Some(entry) = self.gpu_deformer_bindings.get_mut(&bkey) {
            entry.used = self.update;
            return Some((entry.starts.clone(), entry.influences.clone()));
        }
        let starts_bytes = bytemuck::cast_slice(deformer.binding_starts()).to_vec();
        let starts = Arc::new(device.create_buffer(starts_bytes.len().max(16) as u64, BufferUsage::READ).ok()?);
        self.writes.push((starts.clone(), starts_bytes));
        let inf = deformer.binding_influences();
        let mut packed_inf: Vec<[u32; 2]> = Vec::with_capacity(inf.len().max(1));
        for &(node, w) in inf {
            packed_inf.push([node, w.to_bits()]);
        }
        if packed_inf.is_empty() {
            packed_inf.push([0, 0]);
        }
        let inf_bytes = bytemuck::cast_slice(&packed_inf).to_vec();
        let influences = Arc::new(device.create_buffer(inf_bytes.len().max(16) as u64, BufferUsage::READ).ok()?);
        self.writes.push((influences.clone(), inf_bytes));
        let entry = GpuDeformerBinding { starts: starts.clone(), influences: influences.clone(), used: self.update };
        self.gpu_deformer_bindings.insert(bkey, entry);
        Some((starts, influences))
    }

    fn ensure_deformer_nodes(
        &mut self,
        device: &B::Device,
        scene_uid: u64,
        oid: ObjectId,
        slot: usize,
        deformer: &zengine_scene::components::VertexDeformer,
    ) -> Option<Arc<B::Buffer>> {
        let key = (scene_uid, oid, slot);
        let ver = deformer.version();
        let pos = deformer.node_positions();
        let nrm = deformer.node_normals();
        let need_bytes = (pos.len().max(1) * 32) as u64;
        if let Some(entry) = self.gpu_deformer_nodes.get_mut(&key) {
            entry.used = self.update;
            if entry.version == ver && entry.buffer.size() >= need_bytes {
                return Some(entry.buffer.clone());
            }
        }
        self.node_scratch.clear();
        self.node_scratch.reserve(pos.len().max(1) * 2);
        for (i, p) in pos.iter().enumerate() {
            self.node_scratch.push([p.x, p.y, p.z, 0.0]);
            if let Some(n) = nrm.get(i) {
                self.node_scratch.push([n.x, n.y, n.z, 0.0]);
            } else {
                self.node_scratch.push([0.0; 4]);
            }
        }
        if self.node_scratch.is_empty() {
            self.node_scratch.push([0.0; 4]);
            self.node_scratch.push([0.0; 4]);
        }
        let bytes = bytemuck::cast_slice(&self.node_scratch).to_vec();
        let reuse =
            self.gpu_deformer_nodes.get(&key).filter(|e| e.buffer.size() >= need_bytes).map(|e| e.buffer.clone());
        let buffer = match reuse {
            Some(b) => b,
            None => Arc::new(device.create_buffer(need_bytes.next_power_of_two().max(256), BufferUsage::READ).ok()?),
        };
        self.writes.push((buffer.clone(), bytes));
        self.gpu_deformer_nodes
            .insert(key, GpuDeformerNodes { buffer: buffer.clone(), version: ver, used: self.update });
        Some(buffer)
    }

    #[allow(clippy::too_many_arguments)]
    fn queue_gpu_morph_and_deform(
        &mut self,
        device: &B::Device,
        scene_uid: u64,
        oid: ObjectId,
        mesh: &Arc<zengine_assets::Mesh>,
        weights: &[f32],
        deformers: &[&zengine_scene::components::VertexDeformer],
        out: Arc<B::Buffer>,
    ) -> bool {
        let has_weights = weights.iter().any(|&w| w != 0.0);
        let surface = needs_surface_normals(mesh, deformers);
        if has_weights && !Self::can_gpu_morph(mesh, weights) {
            return false;
        }
        if crate::program::no_compute() || mesh.vertices.is_empty() {
            return false;
        }
        let Some(gpu) = self.ensure_gpu_mesh(device, mesh, has_weights) else {
            return false;
        };
        let (base, deltas, vertex_count, shape_count) =
            (gpu.base.clone(), gpu.deltas.clone(), gpu.vertex_count, gpu.shape_count);

        let adjacency = if surface {
            let Some(data) = self.ensure_adjacency(device, mesh) else { return false };
            Some(data)
        } else {
            None
        };
        // Pre-resolve all deformer buffers before mutating dispatch queues so partial failure falls back cleanly.
        let mut resolved_deformers: SmallVec<[ResolvedDeformer<B>; 2]> = SmallVec::new();
        for (slot, &d) in deformers.iter().enumerate() {
            let Some((starts, influences)) = self.ensure_deformer_binding(device, d) else {
                return false;
            };
            let Some(nodes) = self.ensure_deformer_nodes(device, scene_uid, oid, slot, d) else {
                return false;
            };
            resolved_deformers.push((starts, influences, nodes, d.moves_normals()));
        }

        let mut in_place = false;
        if has_weights {
            let Some(deltas) = deltas else { return false };
            let mut params = MorphParams {
                vertex_count,
                shape_count: (weights.len() as u32).min(shape_count),
                defer_normals: u32::from(surface),
                _pad: 0,
                weights: [0.0; MAX_GPU_MORPH_SHAPES],
            };
            for (dst, &w) in params.weights.iter_mut().zip(weights) {
                *dst = w;
            }
            self.dispatches.push(GpuMorphDispatch { base: base.clone(), deltas, out: out.clone(), params });
            in_place = true;
        }
        for (index, (starts, influences, nodes, moves_normals)) in resolved_deformers.into_iter().enumerate() {
            let phase = if surface { 1 + index as u32 } else { 0 };
            self.deform_dispatches.push(GpuDeformDispatch {
                base: base.clone(),
                starts,
                influences,
                nodes,
                out: out.clone(),
                params: DeformParams { params: [vertex_count, u32::from(moves_normals), u32::from(in_place), phase] },
            });
            in_place = true;
        }
        if let Some(adjacency) = adjacency {
            self.normal_dispatches.push(GpuNormalDispatch { adjacency, out, vertex_count });
        }
        true
    }

    fn compute_pipeline(device: &B::Device, entry: &str) -> Result<B::Pipeline, String> {
        #[cfg(target_os = "emscripten")]
        let (code, _) = B::compile_stage_hashed(crate::program::shader_hashes::MORPH_HASH, entry, Stage::Compute, &[])?;
        #[cfg(not(target_os = "emscripten"))]
        let (code, _) = {
            let (source, _) = culling_kernels().into_iter().find(|k| k.1 == entry).expect("a morph kernel");
            B::compile_stage(&source, entry, Stage::Compute, &[])?
        };
        device.create_compute_pipeline(&code)
    }

    /// Upload static mesh and node data, then dispatch morphs, deformers and surface normals in dependency order.
    pub(super) fn flush(&mut self, device: &B::Device, list: &mut B::CommandList) -> Result<(), String> {
        let update = self.update;
        self.gpu_meshes.retain(|_, m| m.used == update);
        self.shape_max_disp.retain(|_, (_, u)| *u == update);
        self.gpu_deformer_bindings.retain(|_, b| b.used == update);
        self.gpu_deformer_nodes.retain(|_, n| n.used == update);
        for (buffer, bytes) in self.writes.drain(..) {
            list.write_buffer(&buffer, 0, &bytes)?;
        }
        if !self.dispatches.is_empty() {
            if self.pipeline.is_none() {
                self.pipeline = Some(Self::compute_pipeline(device, "CSMorph")?);
            }
            let pipe = self.pipeline.as_ref().expect("made");
            list.set_pipeline(pipe);
            for d in self.dispatches.drain(..) {
                let v_bytes = d.params.vertex_count as u64 * mesh_pool::VERTEX_BYTES;
                let base_range = BufferRange { offset: 0, size: v_bytes, stride: 16 };
                let delta_range = BufferRange { offset: 0, size: d.deltas.size(), stride: 16 };
                let out_range = BufferRange { offset: 0, size: v_bytes, stride: 16 };
                list.set_constants(0, bytemuck::bytes_of(&d.params))?;
                list.set_resources(&[Bind::Buffer(&d.base, base_range), Bind::Buffer(&d.deltas, delta_range)])?;
                // Each morphed renderer writes to its own distinct output buffer (backlog G-12.1).
                list.set_unordered_storage(&[Bind::Buffer(&d.out, out_range)])?;
                list.dispatch(d.params.vertex_count.div_ceil(64), 1, 1);
            }
        }
        if !self.deform_dispatches.is_empty() {
            if self.deform_pipeline.is_none() {
                self.deform_pipeline = Some(Self::compute_pipeline(device, "CSDeform")?);
            }
            let pipe = self.deform_pipeline.as_ref().expect("made");
            list.set_pipeline(pipe);
            for d in self.deform_dispatches.drain(..) {
                let v_bytes = d.params.params[0] as u64 * mesh_pool::VERTEX_BYTES;
                let base_range = BufferRange { offset: 0, size: v_bytes, stride: 16 };
                let starts_range = BufferRange { offset: 0, size: d.starts.size(), stride: 4 };
                let inf_range = BufferRange { offset: 0, size: d.influences.size(), stride: 8 };
                let nodes_range = BufferRange { offset: 0, size: d.nodes.size(), stride: 16 };
                let size = deform_size(d.params.params[0] as u64, d.params.params[3] != 0);
                let out_range = BufferRange { offset: 0, size, stride: 16 };
                list.set_constants(1, bytemuck::bytes_of(&d.params))?;
                list.set_resources(&[
                    Bind::Buffer(&d.base, base_range),
                    Bind::None,
                    Bind::Buffer(&d.starts, starts_range),
                    Bind::Buffer(&d.influences, inf_range),
                    Bind::Buffer(&d.nodes, nodes_range),
                ])?;
                if d.params.params[2] != 0 {
                    // In-place deform after `CSMorph` or an earlier `CSDeform` waits on `d.out` via per-resource barrier.
                    list.set_storage(&[Bind::Buffer(&d.out, out_range)])?;
                } else {
                    list.set_unordered_storage(&[Bind::Buffer(&d.out, out_range)])?;
                }
                list.dispatch(d.params.params[0].div_ceil(64), 1, 1);
            }
        }
        if !self.normal_dispatches.is_empty() {
            if self.normal_pipeline.is_none() {
                self.normal_pipeline = Some(Self::compute_pipeline(device, "CSDeformNormals")?);
            }
            list.set_pipeline(self.normal_pipeline.as_ref().expect("made"));
            for d in self.normal_dispatches.drain(..) {
                let range = BufferRange { offset: 0, size: d.adjacency.size(), stride: 4 };
                let out = BufferRange { offset: 0, size: deform_size(u64::from(d.vertex_count), true), stride: 16 };
                list.set_constants(1, bytemuck::cast_slice(&[d.vertex_count, 0, 0, 0]))?;
                list.set_resources(&[Bind::None, Bind::None, Bind::Buffer(&d.adjacency, range)])?;
                // This per-resource UAV barrier makes the entire snapshot visible to neighbouring vertices.
                list.set_storage(&[Bind::Buffer(&d.out, out)])?;
                list.dispatch(d.vertex_count.div_ceil(64), 1, 1);
            }
        }
        Ok(())
    }

    /// The vertices of skinned renderer `sid` with its blend shape weights and its deformers applied to `mesh` (via
    /// GPU `CSMorph`/`CSDeform` when compute is available, else on the CPU before GPU skinning).
    pub(super) fn of(
        &mut self,
        device: &B::Device,
        scene: &Scene,
        sid: ObjectId,
        mesh: &Arc<zengine_assets::Mesh>,
    ) -> Option<(Arc<B::Buffer>, u64)> {
        let renderer = scene.get_as::<SkinnedMeshRenderer>(sid)?;
        let weights = &renderer.blend_shape_weights;
        let weights = &weights[..weights.len().min(mesh.blend_shapes.len())];
        let mut active_defs: SmallVec<[&zengine_scene::components::VertexDeformer; 2]> = SmallVec::new();
        let mut versions = [0u64; 2];
        let mut bindings = [0usize; 2];
        for (idx, d) in renderer.deformers_of(mesh.vertices.len()).filter(|d| !d.is_rest()).take(2).enumerate() {
            versions[idx] = d.version();
            bindings[idx] = d.binding_key();
            active_defs.push(d);
        }
        if versions[0] == 0 && weights.iter().all(|&w| w == 0.0) {
            return None;
        }
        let scene_uid = scene.uid();
        let key = (Arc::as_ptr(mesh) as usize, mesh.vertices.len());
        let same_result = {
            let m = self.of.entry((scene_uid, sid)).or_default();
            m.used = self.update;
            let same = m.mesh == key && m.weights == weights && m.deformers == versions;
            if same { m.buffers[m.slot].as_ref().map(|b| (b.clone(), m.version, m.deformer_bindings)) } else { None }
        };
        if let Some((b, ver, bkeys)) = same_result {
            // Keep cached GPU base/deltas/deformer buffers alive across stationary frames (backlog G-14.1).
            self.touch_gpu_caches(scene_uid, sid, key, bkeys);
            return Some((b, ver));
        }
        let size = deform_size(mesh.vertices.len() as u64, needs_surface_normals(mesh, &active_defs));
        let usage = if !crate::program::no_compute() {
            BufferUsage::VERTEX | BufferUsage::STORAGE
        } else {
            BufferUsage::VERTEX
        };
        let (buffer, ver) = {
            let m = self.of.get_mut(&(scene_uid, sid)).expect("inserted");
            m.slot = (m.slot + 1) % m.buffers.len();
            if m.buffers[m.slot].as_ref().is_none_or(|b| b.size() < size || Arc::strong_count(b) > 1) {
                // Leave any previous buffer still held by temporal history untouched.
                m.buffers[m.slot] = Some(Arc::new(device.create_buffer(size, usage).ok()?));
            }
            let buffer = m.buffers[m.slot].clone().expect("made");
            self.next_version += 1;
            m.version = self.next_version;
            (m.mesh, m.weights, m.deformers, m.deformer_bindings) = (key, weights.to_vec(), versions, bindings);
            (buffer, m.version)
        };
        if !self.queue_gpu_morph_and_deform(device, scene_uid, sid, mesh, weights, &active_defs, buffer.clone()) {
            mesh.deformed_vertices(weights, active_defs.iter().copied(), &mut self.vertices);
            self.writes.push((buffer.clone(), resources::vertex_bytes(&self.vertices)));
        }
        Some((buffer, ver))
    }

    /// The vertices of non-skinned mesh renderer `mid` with its blend shapes and deformers applied to `mesh`, queued
    /// in `writes`/GPU dispatches when they change; None when nothing moves (returns buffer, version, and reach).
    pub(super) fn of_mesh(
        &mut self,
        device: &B::Device,
        scene: &Scene,
        mid: ObjectId,
        mesh: &Arc<zengine_assets::Mesh>,
    ) -> Option<DeformedMesh<B>> {
        let renderer = scene.get_as::<MeshRenderer>(mid)?;
        let weights = &renderer.blend_shape_weights;
        let weights = &weights[..weights.len().min(mesh.blend_shapes.len())];
        let mut active_defs: SmallVec<[&zengine_scene::components::VertexDeformer; 2]> = SmallVec::new();
        let mut versions = [0u64; 2];
        let mut bindings = [0usize; 2];
        let mut def_reach = 0.0f32;
        for (idx, d) in renderer.deformers_of(mesh.vertices.len()).filter(|d| !d.is_rest()).take(2).enumerate() {
            versions[idx] = d.version();
            bindings[idx] = d.binding_key();
            def_reach += d.reach();
            active_defs.push(d);
        }
        let has_weights = weights.iter().any(|&w| w != 0.0);
        if versions[0] == 0 && !has_weights {
            return None;
        }
        let scene_uid = scene.uid();
        let key = (Arc::as_ptr(mesh) as usize, mesh.vertices.len());
        let same_result = {
            let m = self.of.entry((scene_uid, mid)).or_default();
            m.used = self.update;
            let same = m.mesh == key && m.weights == weights && m.deformers == versions;
            if same {
                m.buffers[m.slot].as_ref().map(|b| (b.clone(), m.version, m.reach, m.deformer_bindings))
            } else {
                None
            }
        };
        if let Some((b, ver, reach, bkeys)) = same_result {
            // Early exit before computing blend-shape reach, while refreshing GPU cache liveness (backlog G-14.1).
            self.touch_gpu_caches(scene_uid, mid, key, bkeys);
            return Some(((b, ver), reach));
        }
        let reach = def_reach + if has_weights { self.blend_shape_reach(mesh, weights) } else { 0.0 };
        let size = deform_size(mesh.vertices.len() as u64, needs_surface_normals(mesh, &active_defs));
        let usage = if !crate::program::no_compute() {
            BufferUsage::VERTEX | BufferUsage::STORAGE
        } else {
            BufferUsage::VERTEX
        };
        let (buffer, ver) = {
            let m = self.of.get_mut(&(scene_uid, mid)).expect("inserted");
            m.slot = (m.slot + 1) % m.buffers.len();
            if m.buffers[m.slot].as_ref().is_none_or(|b| b.size() < size || Arc::strong_count(b) > 1) {
                m.buffers[m.slot] = Some(Arc::new(device.create_buffer(size, usage).ok()?));
            }
            let buffer = m.buffers[m.slot].clone().expect("made");
            self.next_version += 1;
            m.version = self.next_version;
            m.reach = reach;
            (m.mesh, m.weights, m.deformers, m.deformer_bindings) = (key, weights.to_vec(), versions, bindings);
            (buffer, m.version)
        };
        if !self.queue_gpu_morph_and_deform(device, scene_uid, mid, mesh, weights, &active_defs, buffer.clone()) {
            mesh.deformed_vertices(weights, active_defs.iter().copied(), &mut self.vertices);
            self.writes.push((buffer.clone(), resources::vertex_bytes(&self.vertices)));
        }
        Some(((buffer, ver), reach))
    }
}

impl<B: RenderBackend> DrawGpu for OwnDraws<B> {
    type Mesh = Arc<OwnMesh<B>>;
    type Skin = Arc<OwnPose<B>>;
    type Vertices = (Arc<B::Buffer>, u64);
    type Instances = Arc<B::Buffer>;
    fn deformable(mesh: &Arc<OwnMesh<B>>) -> bool {
        mesh.skin.is_some()
    }
    fn skin_joints(mesh: &Arc<OwnMesh<B>>) -> u32 {
        mesh.skin_joints
    }
}

pub(in crate::renderer) type DrawList<B> = draw_list::List<OwnDraws<B>>;

/// The samplers every custom shader can read.
pub(in super::super) struct CustomSamplers<B: RenderBackend> {
    pub(in super::super) linear: B::Sampler,
    pub(in super::super) compare: B::Sampler,
    pub(in super::super) point: B::Sampler,
    pub(in super::super) clamped: B::Sampler,
}

impl<B: RenderBackend> Clone for CustomSamplers<B> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<B: RenderBackend> Copy for CustomSamplers<B> {}

pub(super) type CustomBindSet<'a, B> = ([OwnBind<'a, B>; MESH_SRVS], [<B as RenderBackend>::Sampler; CUSTOM_SAMPLERS]);

/// What a draw with a custom shader reads: black where no property writes, then the properties' `textures`.
pub(in super::super) fn custom_binds<'a, B: RenderBackend>(
    samplers: &CustomSamplers<B>,
    black: &'a B::View,
    textures: &'a custom::CustomTextures<B>,
) -> Result<CustomBindSet<'a, B>, String> {
    // Shadow comparisons in s1, shadow maps read as values in s2, reflection probes in s3.
    let mut table = [samplers.linear; CUSTOM_SAMPLERS];
    (table[1], table[2], table[3]) = (samplers.compare, samplers.point, samplers.clamped);
    let mut binds = [Bind::None; MESH_SRVS];
    for reg in [0, 2, 16, 17, 19].into_iter().chain(4..16) {
        binds[reg] = Bind::Texture(black);
    }
    for (reg, view, sampler) in textures {
        binds[*reg as usize] = Bind::Texture(view.as_own::<B>().ok_or("a texture of another renderer")?);
        table[*reg as usize] = *sampler;
    }
    Ok((binds, table))
}

/// Reusable GPU texture for the automatic sky atmosphere (avoids recreating the texture and submitting an extra
/// command list every time the sun moves, backlog G-15.5).
pub(super) struct SkyGpuTexture<B: RenderBackend> {
    texture: B::Texture,
    view: View,
    width: u32,
    height: u32,
    mips: u32,
}

/// Uploads `image` into a reusable GPU sky texture on the frame's `list` (no extra `device.submit`).
pub(super) fn sky_texture<B: RenderBackend>(
    cache: &mut Option<SkyGpuTexture<B>>,
    device: &B::Device,
    list: &mut B::CommandList,
    image: &SkyImage,
) -> Result<Option<View>, String> {
    if image.mips.is_empty() {
        return Ok(None);
    }
    let mips = image.mips.len() as u32;
    let need_new = cache.as_ref().is_none_or(|c| c.width != image.width || c.height != image.height || c.mips != mips);
    if need_new {
        let mut desc = TextureDesc::d2(image.width, image.height, Format::Rgba16Float, Usage::SAMPLED);
        desc.mips = mips;
        let texture = device.create_texture(&desc)?;
        let view = View::own(Arc::new(device.create_view(&texture, &whole(&desc))?));
        *cache = Some(SkyGpuTexture { texture, view, width: image.width, height: image.height, mips });
    }
    let slot = cache.as_ref().expect("made");
    for (level, bytes) in image.mips.iter().enumerate() {
        list.write_texture(&slot.texture, level as u32, 0, bytes)?;
    }
    Ok(Some(slot.view.clone()))
}

/// A lightmapped renderer's mesh on the GPU: the split vertices and the lightmap UVs (the second stream), placed in a
/// shared page of the lightmap mesh pool.
pub(in crate::renderer) struct OwnLightmapMesh<B: RenderBackend> {
    pub(super) mesh: OwnMesh<B>,
    pub(super) uv2: Arc<B::Buffer>,
}

impl<B: RenderBackend> OwnLightmapMesh<B> {
    /// Byte offset of this mesh's lightmap UVs in its pool page.
    pub(super) fn uv2_offset(&self) -> u64 {
        self.mesh.first_vertex as u64 * mesh_pool::UV2_BYTES
    }
}

/// [`LightmapGpu`] here, through the frame's list; the first failure kept for the pass to return.
pub(super) struct OwnLightmaps<'a, B: RenderBackend> {
    pub(super) device: &'a B::Device,
    pub(super) pool: &'a mesh_pool::MeshPool<B>,
    pub(super) list: &'a mut B::CommandList,
    pub(super) failed: Option<String>,
}

impl<B: RenderBackend> OwnLightmaps<'_, B> {
    fn try_atlas(&mut self, width: u32, height: u32, format: Format, texels: &[u8]) -> Result<View, String> {
        let desc = TextureDesc::d2(width, height, format, Usage::SAMPLED);
        let texture = self.device.create_texture(&desc)?;
        self.list.write_texture(&texture, 0, 0, texels)?;
        Ok(View::own(Arc::new(self.device.create_view(&texture, &whole(&desc))?)))
    }

    fn try_mesh(&mut self, vertices: &[u8], indices: &[u32], uv2: &[u8]) -> Result<OwnLightmapMesh<B>, String> {
        let index_bytes: &[u8] = bytemuck::cast_slice(indices);
        let placed = self.pool.place_uv2(self.device, self.list, vertices, index_bytes, uv2)?;
        let uv2_buf = placed.uv2.expect("lightmap pool has uv2");
        let mesh = OwnMesh {
            clusters: Default::default(),
            id: resources::next_id(),
            vb: placed.vb,
            ib: placed.ib,
            page: placed.page,
            first_vertex: placed.first_vertex,
            first_index: placed.first_index,
            indices: indices.len() as u32,
            skin: None,
            skin_joints: 0,
            uv1: None,
            _slot: Some(placed.slot),
        };
        Ok(OwnLightmapMesh { mesh, uv2: uv2_buf })
    }
}

impl<B: RenderBackend> LightmapGpu for OwnLightmaps<'_, B> {
    type Mesh = OwnLightmapMesh<B>;

    fn atlas(&mut self, width: u32, height: u32, format: Format, texels: &[u8]) -> Option<View> {
        self.try_atlas(width, height, format, texels)
            .inspect_err(|e| _ = self.failed.get_or_insert_with(|| e.clone()))
            .ok()
    }

    fn mesh(&mut self, vertices: &[u8], indices: &[u32], uv2: &[u8]) -> Option<OwnLightmapMesh<B>> {
        self.try_mesh(vertices, indices, uv2).inspect_err(|e| _ = self.failed.get_or_insert_with(|| e.clone())).ok()
    }
}

/// `mesh` on the GPU, in a page of `pool`, written by `list`; None without vertices or indices.
pub(in super::super) fn upload_mesh<B: RenderBackend>(
    device: &B::Device,
    pool: &mut mesh_pool::MeshPool<B>,
    list: &mut B::CommandList,
    mesh: &Mesh,
) -> Result<Option<OwnMesh<B>>, String> {
    if mesh.vertices.is_empty() || mesh.indices.is_empty() {
        return Ok(None);
    }
    let placed = pool.place(device, list, mesh)?;
    let (skin, skin_joints) = match resources::mesh_skin_bytes(mesh) {
        Some((bytes, joints)) => {
            let skin = device.create_buffer(bytes.len() as u64, BufferUsage::VERTEX)?;
            list.write_buffer(&skin, 0, &bytes)?;
            (Some(skin), joints)
        }
        None => (None, 0),
    };
    let material_uvs = mesh.material_uvs();
    let uv1 = if skin.is_none() && material_uvs.len() == mesh.vertices.len() {
        // Same layout as the lightmap pool. No atlas in the first two lanes for regular meshes.
        let raw: Vec<[f32; 4]> = material_uvs.iter().map(|u| [0., 0., u.x, u.y]).collect();
        let bytes: &[u8] = bytemuck::cast_slice(&raw);
        let buf = device.create_buffer(bytes.len() as u64, BufferUsage::VERTEX)?;
        list.write_buffer(&buf, 0, bytes)?;
        Some(buf)
    } else {
        None
    };
    Ok(Some(OwnMesh {
        clusters: Default::default(),
        id: resources::next_id(),
        vb: placed.vb,
        ib: placed.ib,
        page: placed.page,
        first_vertex: placed.first_vertex,
        first_index: placed.first_index,
        indices: mesh.indices.len() as u32,
        skin,
        skin_joints,
        uv1,
        _slot: Some(placed.slot),
    }))
}

/// Material constants and textures (once per material per view) plus cutout caster albedos.
pub(super) type CutoutBinds<B> = FastMap<usize, (MaterialCb, Option<View>, <B as RenderBackend>::Sampler)>;
type MaterialMeta = (Weak<Material>, SmallVec<[Arc<Texture>; 4]>);

/// Persistent cache of resolved material bindings, cutout caster albedos, and the incremental GPU bindless material
/// table (`t34`) across views and frames, invalidated when asset epoch, anisotropic settings, active render-texture
/// target, or uploaded texture views change (backlog G-12.4).
pub(super) struct MaterialCache<B: RenderBackend> {
    epoch: (u64, i32, usize, u64),
    initialized: bool,
    pub(super) materials: FastMap<usize, MaterialBinds<B>>,
    material_meta: FastMap<usize, MaterialMeta>,
    pub(super) cutouts: CutoutBinds<B>,
    cutout_weak: FastMap<usize, Weak<Material>>,
    /// Incremental GPU bindless material table (`t34`) mirror and deduplicated view list for `list.use_texture`.
    bindless_ids: FastMap<usize, u32>,
    bindless_entries: Vec<crate::cb::BindlessMaterial>,
    bindless_views: Vec<View>,
    bindless_seen_views: FastSet<usize>,
    bindless_uploaded: usize,
    pending_bindless_mats: Vec<usize>,
    pending_bindless_cutouts: Vec<usize>,
}

impl<B: RenderBackend> Default for MaterialCache<B> {
    fn default() -> Self {
        Self {
            epoch: (0, 0, 0, 0),
            initialized: false,
            materials: FastMap::default(),
            material_meta: FastMap::default(),
            cutouts: FastMap::default(),
            cutout_weak: FastMap::default(),
            bindless_ids: FastMap::default(),
            bindless_entries: Vec::new(),
            bindless_views: Vec::new(),
            bindless_seen_views: FastSet::default(),
            bindless_uploaded: 0,
            pending_bindless_mats: Vec::new(),
            pending_bindless_cutouts: Vec::new(),
        }
    }
}

impl<B: RenderBackend> MaterialCache<B> {
    fn clear(&mut self) {
        self.materials.clear();
        self.material_meta.clear();
        self.cutouts.clear();
        self.cutout_weak.clear();
        self.bindless_ids.clear();
        self.bindless_entries.clear();
        self.bindless_views.clear();
        self.bindless_seen_views.clear();
        self.bindless_uploaded = 0;
        self.pending_bindless_mats.clear();
        self.pending_bindless_cutouts.clear();
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn prepare(
        &mut self,
        device: &B::Device,
        db: &mut AssetDatabase,
        textures: &mut Textures<B>,
        shaders: &mut ShaderLibrary,
        shader_of: &mut FastMap<usize, Option<Arc<ShaderAsset>>>,
        by_texture: &mut TextureSamplers<B>,
        linear: B::Sampler,
        cover: &Cover,
        opaque: &[Item<'_>],
        transparent: &[Item<'_>],
        draws: &[Draw<'_, B>],
        need_cutouts: bool,
    ) -> Result<(), String> {
        let resolve_epoch = db.binding_epoch();
        let global_aniso = by_texture.global_aniso;
        let drawing_into = textures.drawing_into;
        let key_epoch = (resolve_epoch, global_aniso, drawing_into, textures.views_version);
        if !self.initialized || self.epoch != key_epoch {
            self.clear();
            self.initialized = true;
        }
        let streaming_on = textures.streaming.settings.is_some();

        // Resolve any material not yet in the cache; cache hits skip `db.load_texture`, `upload`, and `material_cb`.
        for it in opaque.iter().chain(transparent) {
            let key = Arc::as_ptr(it.mat) as usize;
            if let Some((weak, streamed)) = self.material_meta.get(&key)
                && weak.strong_count() > 0
            {
                if streaming_on && !streamed.is_empty() {
                    textures.streaming.hint = cover.hint(it.mat);
                    for t in streamed {
                        textures.streaming.request(t);
                    }
                }
                continue;
            }
            let mat = it.mat;
            textures.streaming.hint = cover.hint(mat);
            let mut cb = frame::material_cb(mat);
            let mut views = Vec::new();
            let mut streamed: SmallVec<[Arc<Texture>; 4]> = SmallVec::new();
            let mut sampler = linear;
            let mut tex = |r: &str| -> Result<Option<(View, View, Arc<Texture>)>, String> {
                if r.is_empty() {
                    return Ok(None);
                }
                let Some(t) = db.load_texture(r) else { return Ok(None) };
                if t.streaming_mipmaps && !streamed.iter().any(|s| Arc::ptr_eq(s, &t)) {
                    streamed.push(t.clone());
                }
                Ok(upload::<B>(device, textures, &t)?.map(|(v, linear)| (v, linear, t)))
            };
            if let Some((v, _, t)) = tex(&mat.albedo_map)? {
                views.push((0, v));
                cb.misc[3] = 1.0;
                sampler = by_texture.get(device, &t)?;
            }
            if let Some((_, v, _)) = tex(&mat.metallic_roughness_map)? {
                views.push((16, v));
                cb.misc5[0] = 1.0;
            }
            if let Some((_, v, _)) = tex(&mat.occlusion_map)? {
                views.push((17, v));
                cb.misc5[1] = 1.0;
            }
            if let Some((v, _, _)) = tex(&mat.emission_map)? {
                views.push((19, v));
                cb.misc5[2] = 1.0;
            }
            if let Some((_, v, _)) = tex(&mat.normal_map)? {
                views.push((2, v));
                cb.misc3[..2].copy_from_slice(&[1.0, mat.normal_scale]);
            }
            // Detail maps, read raw: the colour's 0.5 grey is neutral.
            if let Some((_, v, _)) = tex(&mat.detail_albedo_map)? {
                views.push((8, v));
                cb.misc5[3] = 1.0;
            }
            if let Some((_, v, _)) = tex(&mat.detail_normal_map)? {
                views.push((9, v));
                cb.misc3[2..].copy_from_slice(&[1.0, mat.detail_normal_scale]);
            }
            if let Some((_, v, _)) = tex(&mat.detail_mask)? {
                views.push((10, v));
                cb.misc2[3] = 1.0;
            }
            self.materials.insert(key, MaterialBinds { cb, views, sampler });
            self.material_meta.insert(key, (Arc::downgrade(mat), streamed));
            self.pending_bindless_mats.push(key);
        }

        // Cutout casters drop the pixels their albedo's alpha drops, with the levels the visible objects ask for.
        textures.streaming.hint = StreamHint::Ignore;
        if need_cutouts {
            for d in draws.iter().filter(|d| {
                d.r.cast_shadows && d.mat.blend_mode == 1 && !d.r.shadow_proxy.as_ref().is_some_and(|p| p.2)
            }) {
                let key = Arc::as_ptr(d.mat) as usize;
                // A shader that can be used has its own caster or the built-in one for solid objects.
                if Material::is_custom_shader(&d.mat.shader)
                    && let Some(s) = shader_of.entry(key).or_insert_with(|| shaders.load(db, &d.mat.shader))
                    && s.errors.is_empty()
                {
                    self.cutouts.remove(&key);
                    self.cutout_weak.remove(&key);
                    continue;
                }
                if self.cutout_weak.get(&key).is_some_and(|w| w.strong_count() > 0) {
                    continue;
                }
                let mut cb = frame::material_cb(d.mat);
                let (mut albedo, mut sampler) = (None, linear);
                if !d.mat.albedo_map.is_empty()
                    && let Some(t) = db.load_texture(&d.mat.albedo_map)
                    && let Some((v, _)) = upload::<B>(device, textures, &t)?
                {
                    albedo = Some(v);
                    cb.misc[3] = 1.0;
                    sampler = by_texture.get(device, &t)?;
                }
                self.cutouts.insert(key, (cb, albedo, sampler));
                self.cutout_weak.insert(key, Arc::downgrade(d.mat));
                self.pending_bindless_cutouts.push(key);
            }
        }
        textures.streaming.hint = StreamHint::Full;
        // Record post-upload `views_version` so textures uploaded during this prepare don't invalidate the next view.
        self.epoch = (resolve_epoch, global_aniso, drawing_into, textures.views_version);
        Ok(())
    }

    pub(super) fn bindless_ids(&self) -> &FastMap<usize, u32> {
        &self.bindless_ids
    }

    /// Incrementally updates and uploads the GPU material table (`t34`) for bindless built-in draws, transitioning and
    /// retaining all referenced texture and lightmap-atlas views on `list` before any render pass begins. On steady-state
    /// frames this avoids both rebuilding `FastMap`/`Vec` and calling `list.write_buffer` (backlog G-12.4).
    pub(super) fn sync_bindless_table(
        &mut self,
        device: &B::Device,
        list: &mut B::CommandList,
        white: &B::View,
        lm_atlases: &[View],
        table_buf: &mut Option<B::Buffer>,
    ) -> Result<Option<BufferRange>, String> {
        let Some(white_idx) = device.bindless_index(white) else {
            return Ok(None);
        };
        list.use_texture(white);
        for atlas in lm_atlases {
            let own_v = atlas.as_own::<B>().ok_or("a texture of another renderer")?;
            if device.bindless_index(own_v).is_some() {
                list.use_texture(own_v);
            }
        }

        // Append any newly cached materials / cutouts into the GPU table mirror.
        if !self.pending_bindless_mats.is_empty() {
            for mat_key in self.pending_bindless_mats.drain(..) {
                if self.bindless_ids.contains_key(&mat_key) {
                    continue;
                }
                let Some(mb) = self.materials.get(&mat_key) else { continue };
                let mut tex0 = [white_idx; 4];
                let mut tex1 = [white_idx; 4];
                let mut ok = true;
                for (reg, v) in &mb.views {
                    let own_v = v.as_own::<B>().ok_or("a texture of another renderer")?;
                    let Some(idx) = device.bindless_index(own_v) else {
                        ok = false;
                        break;
                    };
                    let ptr = Arc::as_ptr(own_v) as usize;
                    if self.bindless_seen_views.insert(ptr) {
                        self.bindless_views.push(v.clone());
                    }
                    match *reg {
                        0 => tex0[0] = idx,
                        2 => tex0[1] = idx,
                        16 => tex0[2] = idx,
                        17 => tex0[3] = idx,
                        19 => tex1[0] = idx,
                        8 => tex1[1] = idx,
                        9 => tex1[2] = idx,
                        10 => tex1[3] = idx,
                        _ => {}
                    }
                }
                if !ok {
                    continue;
                }
                self.bindless_ids.insert(mat_key, self.bindless_entries.len() as u32);
                self.bindless_entries.push(crate::cb::BindlessMaterial { cb: mb.cb, tex0, tex1 });
            }
        }
        if !self.pending_bindless_cutouts.is_empty() {
            for mat_key in self.pending_bindless_cutouts.drain(..) {
                if self.bindless_ids.contains_key(&mat_key) {
                    continue;
                }
                let Some((cb, albedo, _)) = self.cutouts.get(&mat_key) else { continue };
                let mut tex0 = [white_idx; 4];
                if let Some(v) = albedo {
                    let own_v = v.as_own::<B>().ok_or("a texture of another renderer")?;
                    let Some(idx) = device.bindless_index(own_v) else {
                        continue;
                    };
                    let ptr = Arc::as_ptr(own_v) as usize;
                    if self.bindless_seen_views.insert(ptr) {
                        self.bindless_views.push(v.clone());
                    }
                    tex0[0] = idx;
                }
                self.bindless_ids.insert(mat_key, self.bindless_entries.len() as u32);
                self.bindless_entries.push(crate::cb::BindlessMaterial { cb: *cb, tex0, tex1: [white_idx; 4] });
            }
        }
        if self.bindless_entries.is_empty() {
            return Ok(None);
        }

        // Transition & retain every unique referenced bindless texture view on this command list.
        for v in &self.bindless_views {
            let own_v = v.as_own::<B>().ok_or("a texture of another renderer")?;
            list.use_texture(own_v);
        }

        let stride = size_of::<crate::cb::BindlessMaterial>() as u64;
        let total_bytes = self.bindless_entries.len() as u64 * stride;
        let need_alloc = table_buf.as_ref().is_none_or(|b| b.size() < total_bytes);
        if need_alloc {
            let size = total_bytes.next_power_of_two().max(4096);
            *table_buf = Some(device.create_buffer(size, BufferUsage::READ)?);
            self.bindless_uploaded = 0;
        }
        if self.bindless_uploaded < self.bindless_entries.len() {
            let buf = table_buf.as_ref().expect("made");
            let offset = self.bindless_uploaded as u64 * stride;
            let tail: &[u8] = bytemuck::cast_slice(&self.bindless_entries[self.bindless_uploaded..]);
            list.write_buffer(buf, offset, tail)?;
            self.bindless_uploaded = self.bindless_entries.len();
        }
        let range = BufferRange { offset: 0, size: total_bytes, stride: stride as u32 };
        Ok(Some(range))
    }
}

#[cfg(test)]
mod sampler_tests {
    use super::*;

    #[test]
    fn sampler_key_applies_global_aniso_and_mipmap_bias() {
        let tex = Texture { filter_mode: 2, wrap_mode: 1, aniso_level: 4, mipmap_bias: -1.25, ..Default::default() };
        // Global default (8) preserves per-texture aniso.
        assert_eq!(sampler_key_for(&tex, 8), (2, 1, 4, -1250));
        // Non-default global aniso overrides trilinear textures.
        assert_eq!(sampler_key_for(&tex, 16), (2, 1, 16, -1250));
        // Bilinear/point textures keep their own aniso slot untouched in the key.
        let bilinear = Texture { filter_mode: 1, wrap_mode: 0, aniso_level: 4, mipmap_bias: 6.0, ..Default::default() };
        assert_eq!(sampler_key_for(&bilinear, 16), (1, 0, 4, 4000));
    }
}

#[cfg(all(test, not(target_os = "emscripten")))]
mod normal_tests {
    use super::*;
    use zengine_assets::{BlendShape, Mesh, Vertex};
    use zengine_scene::components::VertexDeformer;

    #[test]
    fn adjacency_keeps_winding_and_ignores_invalid_triangles() {
        let data = normal_adjacency(4, &[0, 1, 2, 1, 3, 2, 1, 7, 2, 1]).unwrap();
        assert_eq!(data, [5, 7, 11, 15, 17, 1, 2, 2, 0, 3, 2, 0, 1, 1, 3, 2, 1]);
    }

    fn check_normals<B: RenderBackend>() {
        let device = match B::Device::new(true) {
            Ok(device) => device,
            Err(e) if std::env::var_os("ZENGINE_STRICT_TESTS").is_none_or(|v| v != "1") => {
                eprintln!("SKIP: {e}");
                return;
            }
            Err(e) => panic!("{e}"),
        };
        // One incident triangle crosses a thread-group boundary. Vertex 1 has a custom normal,
        // vertex 2 an explicit node normal, and vertices outside this quad must stay untouched.
        let mut mesh = Mesh {
            vertices: vec![Vertex { normal: Vec3::FORWARD, ..Default::default() }; 66],
            indices: vec![0, 1, 65, 0, 65, 2],
            blend_shapes: vec![BlendShape {
                vertices: vec![1],
                positions: vec![Vec3::new(0.0, 0.0, 0.5)],
                normals: vec![Vec3::new(0.1, 0.0, 0.0)],
                ..Default::default()
            }],
            ..Default::default()
        };
        mesh.vertices[1].position = Vec3::RIGHT;
        mesh.vertices[1].normal = Vec3::new(0.0, 0.6, 0.8);
        mesh.vertices[2].position = Vec3::UP;
        mesh.vertices[65].position = Vec3::new(1.0, 1.0, 0.0);
        let mesh = Arc::new(mesh);
        let mut move_corner = VertexDeformer::new("mesh", 66, 1, &[65], &[0], &[1.0]).unwrap();
        let mut explicit = VertexDeformer::new("mesh", 66, 1, &[2], &[0], &[1.0]).unwrap();
        explicit.set(0, &[0.0; 3], &[0.0, 0.5, 0.0]).unwrap();
        let mut morphs = Morphs::<B>::default();
        let size = 66 * mesh_pool::VERTEX_BYTES;
        let output = Arc::new(device.create_buffer(deform_size(66, true), BufferUsage::STORAGE).unwrap());
        let readback = device.create_buffer(size, BufferUsage::MAP_READ).unwrap();
        for (frame, (delta, weight)) in
            [([0.0, 0.0, 0.7], 0.0), ([0.0, 0.0, -0.5], 0.8), ([-2.0, -2.0, 0.0], 0.0), ([-1.0, -1.0, 0.0], 0.0)]
                .into_iter()
                .enumerate()
        {
            move_corner.set(0, &delta, &[]).unwrap();
            let defs = [&move_corner, &explicit];
            let mut reference = Vec::new();
            mesh.deformed_vertices(&[weight], defs, &mut reference);
            morphs.update += 1;
            assert!(morphs.queue_gpu_morph_and_deform(&device, 1, 1, &mesh, &[weight], &defs, output.clone()));
            assert_eq!(morphs.normal_dispatches.len(), 1);
            let mut list = device.command_list().unwrap();
            morphs.flush(&device, &mut list).unwrap();
            list.copy_buffer(&output, 0, &readback, 0, size);
            device.submit(list).unwrap();
            let bytes = device.read_buffer(&readback).unwrap();
            for (i, (vertex, data)) in reference.iter().zip(bytes.as_chunks::<48>().0).enumerate() {
                let v: [f32; 12] = bytemuck::pod_read_unaligned(data);
                let actual = Vec3::new(v[3], v[4], v[5]);
                assert!(
                    (actual - vertex.normal).length() < 1e-4,
                    "frame {frame}, vertex {i}: {actual:?} vs {:?}",
                    vertex.normal
                );
                assert!(actual.dot(Vec3::new(v[8], v[9], v[10])).abs() < 1e-4);
            }
        }
        let messages = device.debug_messages();
        assert!(messages.is_empty(), "{messages:?}");
    }

    #[cfg(windows)]
    #[test]
    fn d3d12_position_only_normals_match_cpu() {
        // Enabling D3D12 validation invalidates devices already used by other unit tests.
        if crate::isolated::alone(
            "renderer::core::scene::resources::normal_tests::d3d12_position_only_normals_match_cpu",
        ) {
            check_normals::<crate::renderer::backend::D3d12>();
        }
    }

    #[test]
    fn vulkan_position_only_normals_match_cpu() {
        check_normals::<crate::renderer::backend::Vulkan>();
    }
}
