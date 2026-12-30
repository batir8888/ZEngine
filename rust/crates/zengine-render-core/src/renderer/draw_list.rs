//! The mesh renderers of a scene, kept across frames (see [`Renderer::gather_draws`]).
//!
//! Walking every GameObject each frame costs a handful of cache misses per object (object, components, assets,
//! transform), all on scattered heap memory. The list keeps what a draw needs in one array instead and follows the
//! scene's change logs: records are added, made again or dropped for the objects whose structure, activation or
//! renderer components changed, and their world matrices are refreshed for the objects that moved. It is rebuilt
//! only when the loaded assets change or a log no longer reaches back far enough.

use std::ops::Index;
use std::sync::atomic::{AtomicU64, Ordering};

use zengine_core::FastMap;
use zengine_scene::{GameObject, StructureChange, SubtreeChange, Transform};

use super::frame::{self, DrawSource};
use super::*;

/// What a backend keeps of a record on the GPU: the list's records and change tracking are shared.
pub(super) trait DrawGpu {
    /// The mesh's buffers.
    type Mesh: Clone;
    /// A skinned record's bone palette of this frame.
    type Skin: Clone;
    /// A deformed mesh record's vertex buffer and monotonic version.
    type Vertices: Clone;
    /// A chunked instance batch's instance data.
    type Instances: Clone;
    /// Can the mesh be skinned (it has skin data on the GPU)?
    fn deformable(mesh: &Self::Mesh) -> bool;
    /// The joints the skinned mesh's vertices reference.
    fn skin_joints(mesh: &Self::Mesh) -> u32;
}

/// Renderable object of a scene, kept across frames ([`List`]) and shared by the shadow passes and the main pass.
pub(super) struct Rec<G: DrawGpu> {
    pub(super) go: ObjectId,
    pub(super) kind: DrawKind,
    /// The object's layer (culling masks), static flags (views of static objects) and transform slot.
    pub(super) layer: i32,
    pub(super) static_flags: i32,
    pub(super) slot: u32,
    pub(super) mesh: Arc<Mesh>,
    pub(super) gpu: G::Mesh,
    /// Relative to the mesh in the pool. Skinned primitives share the buffers and pose.
    pub(super) first_index: u32,
    pub(super) index_count: u32,
    /// None: default material.
    pub(super) mat: Option<Arc<Material>>,
    /// World space (invalid: unknown, never culled).
    pub(super) bounds: Aabb,
    pub(super) tint: Color,
    pub(super) cast_shadows: bool,
    pub(super) receive_shadows: bool,
    pub(super) world: Mat4,
    pub(super) normal: Mat4,
    /// MeshRenderer per-renderer shader properties and keywords (custom shaders).
    pub(super) block: Option<Json>,
    pub(super) keywords: Vec<String>,
    /// Skinned: the bone objects (0: missing reference), from the renderer's `bones`.
    pub(super) bones: Vec<ObjectId>,
    /// Skinned: this frame's bone palette (bind pose * bone world), shared by every pass.
    pub(super) skin: Option<G::Skin>,
    /// Deformed non-skinned MeshRenderer: per-frame vertex buffer, shared by every pass.
    pub(super) deformed_vertices: Option<G::Vertices>,
    /// A chunk of an instance batch: its instances, drawn with their matrices instead of `world`.
    pub(super) instances: Option<InstanceRange<G::Instances>>,
    /// Multi-LOD metadata shared by all records of a GPU-culled multi-LOD instance batch.
    pub(super) batch_lods: Option<Arc<BatchLodMeta>>,
    /// Optional per-batch shadow draw distance (`<= 0.0`: use the view's global shadow distance).
    pub(super) shadow_distance: f32,
    /// Optional shadow-pass LOD bias (`> 0`: shift shadow casters toward coarser LODs).
    pub(super) shadow_lod_bias: i32,
    /// Optional simplified mesh substituted in shadow passes: `(mesh, gpu, opaque)`.
    /// When `opaque` is true, bypasses `Cutout` alpha-test & two-sided culling for full Early-Z speed.
    pub(super) shadow_proxy: Option<(Arc<Mesh>, G::Mesh, bool)>,
}

/// GPU-facing multi-LOD descriptor shared across records of one [`InstanceBatch`].
#[derive(Clone, Debug)]
pub(super) struct BatchLodMeta {
    chunks: std::ops::Range<usize>,
    pub(super) count: u8,
    pub(super) index_counts: [u32; zengine_scene::MAX_INSTANCE_LODS],
    pub(super) max_dist: [f32; zengine_scene::MAX_INSTANCE_LODS],
    pub(super) min_screen: [f32; zengine_scene::MAX_INSTANCE_LODS],
    /// All buckets use the same reference sphere, independent of material sort order.
    pub(super) base_bounds: Aabb,
    /// Conservative half-size about the base centre, including the other LODs.
    pub(super) half: Vec3,
}

/// The mesh of a record on the GPU (None: it does not draw).
pub(super) type GpuMeshOf<'a, G> = dyn FnMut(&Arc<Mesh>) -> Option<<G as DrawGpu>::Mesh> + 'a;

/// A backend's upload of a chunked instance batch: into instance buffer `k` of the list's (grown when too small,
/// with scratch space for a chunk's data on its way), the instance data of the batch's matrices; fills the world
/// bounds of each chunk of a mesh with the given bounds and returns the buffer. None (no buffer): the batch's
/// instances become plain records.
pub(super) type ChunkUpload<'a, G> = dyn FnMut(
        &mut Vec<<G as DrawGpu>::Instances>,
        &mut Vec<InstanceData>,
        usize,
        &[Mat4],
        &[Color],
        &Aabb,
        &mut Vec<Aabb>,
    ) -> Option<<G as DrawGpu>::Instances>
    + 'a;

/// What a [`DrawRec`] draws: a static mesh is fully cached, skinned and terrain draws are updated every frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum DrawKind {
    Mesh,
    /// A MeshRenderer with a script or cloth deformer: vertices update when the deformer changes.
    DeformedMesh(ObjectId),
    /// The SkinnedMeshRenderer: bone palette and bounds follow the bones.
    Skinned(ObjectId),
    /// The Terrain: its mesh follows height edits.
    Terrain(ObjectId),
}

/// A moved chunk's draw slot, source, batch, matrix range, stamp and local mesh bounds.
type MovedChunk = (usize, usize, u32, u32, u32, u64, Aabb);

/// Mesh, skinned mesh and terrain renderers of one scene. Records stay in their slot while their object lives
/// (freed slots are reused); `order` lists the live slots in object creation order ([`Scene::objects`]).
pub(super) struct List<G: DrawGpu> {
    /// [`Scene::uid`] (0: none).
    scene: u64,
    valid: bool,
    assets: u64,
    mesh_revision: u64,
    /// Also track temporarily empty meshes so a later upload can make them visible.
    runtime_meshes: FastSet<ObjectId>,
    touched: Vec<ObjectId>,
    /// [`Scene::change_stamp`] the list is up to date with.
    stamp: u64,
    /// Grows when a record appears, goes, moves or changes.
    version: u64,
    /// Version at which a full invalidation (rebuild, tail drop, or dirty-log overflow) occurred (G-11.3).
    full_invalidation: u64,
    /// Bounded journal of `(version, world_aabb)` for changed/moved/removed objects so shadow cascades only
    /// invalidate when an edit intersects their frustum (G-11.3).
    dirty_log: Vec<(u64, Aabb)>,
    recs: Vec<Option<Rec<G>>>,
    /// Creation order of each slot's object (kept out of the records: the passes stream those).
    seqs: Vec<u64>,
    /// World bounds of `recs` as structure-of-arrays (culled four at a time; free slots hold stale boxes).
    bounds: AabbSoa,
    free: Vec<usize>,
    /// Live slots by creation order of their objects.
    order: Vec<u32>,
    /// Object -> live slots in primitive order. Only skinned objects can have more than one.
    index: FastMap<ObjectId, SmallVec<[usize; 1]>>,
    /// Gather count of the last use (lists of other scenes are dropped when unused for a while).
    last_used: u64,
    /// Records of the scene's instance batches ([`Scene::instances`]) come after the renderers' slots, from `tail` on,
    /// made for batches version `tail_version` (0: none). They are not in `order`, `index` or `free`; the list drops
    /// them before it grows and makes them again when the batches change.
    tail: usize,
    tail_version: u64,
    has_tail: bool,
    tail_foliage_stamp: u64,
    tail_foliage_sig: u64,
    /// The latest move of the batches' instances the tail records follow ([`Scene::instances_moved`]); the batches
    /// drawn a record per instance, by their first slot; the instance data of chunks moved by the last update on
    /// their way to the buffers (batch, first instance, range of `moved_data`).
    tail_moved: u64,
    tail_has_cpu_lod: bool,
    tail_cpu_lod_camera: Option<(Vec3, f32)>,
    /// Split point between static/GPU tail records (`tail..tail_static_end`) and dynamic CPU-LOD records
    /// (`tail_static_end..recs.len()`) so camera moves only rebuild CPU-LOD records (backlog G-14.3).
    tail_static_end: usize,
    tail_static_chunked: usize,
    tail_static_rt_len: usize,
    /// Per-chunked-batch fingerprints and cached chunk bounds for Zone A GPU buffer reuse across edits (`G-14.3`).
    tail_batch_fingerprints: Vec<u64>,
    tail_cached_bounds: Vec<Vec<Aabb>>,
    /// Per-`FoliageInstancer` cached `InstanceBatch`es so editing one component never rebuilds others (`G-14.3`).
    foliage_cache: FastMap<ObjectId, CachedFoliage>,
    foliage_next_rev: u64,
    tail_plain: Vec<(usize, usize)>,
    /// Chunked custom-shader instance batches kept so `rc_scene` includes their canopy geometry in GI probes.
    tail_rt_batches: Vec<RtCustomBatch>,
    moved: Vec<(usize, u32, std::ops::Range<usize>)>,
    moved_data: Vec<InstanceData>,
    moved_world: Vec<MovedWorldSpan>,
    moved_world_data: Vec<[f32; 16]>,
    dirty_world: Vec<MovedChunk>,
    dirty_full: Vec<MovedChunk>,
    /// GPU instance data of the chunked batches, by batch (kept across versions, grown when too small); scratch:
    /// a chunk's instance data on its way there, the chunks' bounds.
    instance_buffers: Vec<G::Instances>,
    instance_scratch: Vec<InstanceData>,
    chunk_bounds: Vec<Aabb>,
    /// Stamp of the records' make-up (see [`List::structure`]).
    structure: u64,
    /// Terrain, skinned, and deformed slots in `order`, cached for structure `deformed_at` (`G-14.4`).
    deformed: Vec<(usize, DrawKind)>,
    deformed_at: u64,
}

/// Cached built batch for one `FoliageInstancer` component (`G-14.3`).
struct CachedFoliage {
    meta_hash: u64,
    rev: u64,
    batch: Option<Arc<zengine_scene::InstanceBatch>>,
}

/// Structure stamps, unique across the lists of every scene.
static STRUCTURE: AtomicU64 = AtomicU64::new(1);

impl<G: DrawGpu> Default for List<G> {
    fn default() -> Self {
        List {
            scene: 0,
            valid: false,
            assets: 0,
            mesh_revision: 0,
            runtime_meshes: FastSet::default(),
            touched: Vec::new(),
            stamp: 0,
            version: 0,
            full_invalidation: 0,
            dirty_log: Vec::new(),
            recs: Vec::new(),
            seqs: Vec::new(),
            bounds: AabbSoa::default(),
            free: Vec::new(),
            order: Vec::new(),
            index: FastMap::default(),
            last_used: 0,
            tail: 0,
            tail_version: 0,
            has_tail: false,
            tail_foliage_stamp: 0,
            tail_foliage_sig: 0,
            tail_moved: 0,
            tail_has_cpu_lod: false,
            tail_cpu_lod_camera: None,
            tail_static_end: 0,
            tail_static_chunked: 0,
            tail_static_rt_len: 0,
            tail_batch_fingerprints: Vec::new(),
            tail_cached_bounds: Vec::new(),
            foliage_cache: FastMap::default(),
            foliage_next_rev: 0,
            tail_plain: Vec::new(),
            tail_rt_batches: Vec::new(),
            moved: Vec::new(),
            moved_data: Vec::new(),
            moved_world: Vec::new(),
            moved_world_data: Vec::new(),
            dirty_world: Vec::new(),
            dirty_full: Vec::new(),
            instance_buffers: Vec::new(),
            instance_scratch: Vec::new(),
            chunk_bounds: Vec::new(),
            structure: 0,
            deformed: Vec::new(),
            deformed_at: 0,
        }
    }
}

/// Instances of a batch per chunk record: culled together, drawn from the batch's instance buffer, moved together
/// (the scene stamps the moves of these chunks).
const CHUNK_INSTANCES: usize = zengine_scene::INSTANCE_CHUNK;

/// Instance data of a chunked custom-shader batch preserved for real-time GI probe ray tracing (`rc_scene`).
pub(super) struct RtCustomBatch {
    pub source: usize,
    pub mesh: Arc<Mesh>,
    pub mat: Option<Arc<Material>>,
    pub shadow_proxy: Option<Arc<Mesh>>,
    pub matrices: Vec<Mat4>,
    pub tints: Vec<Color>,
}

/// The instances a chunk record draws: `count` from `first` of its batch's buffer.
#[derive(Clone, Debug)]
pub(super) struct InstanceRange<B> {
    pub buffer: B,
    /// Chunked batch (instance buffer) index: chunks of one batch draw together.
    pub batch: u32,
    /// Position in the scene batch list, including batches drawn without an instance buffer.
    pub source: usize,
    pub first: u32,
    pub count: u32,
    /// Instances of the whole batch.
    pub total: u32,
    /// LOD bucket index (`0` for single-LOD batches or LOD 0 of a multi-LOD GPU batch).
    pub lod: u8,
    /// Number of LOD buckets in this GPU-culled batch (`1` for single-LOD fast path, `2..=4` for multi-LOD).
    pub lod_count: u8,
    /// Packed (columns, rows) of a baked hemi-octahedral atlas. Zero for regular meshes.
    pub octa_grid: u16,
    /// True when the batch buffer stores raw 64-byte world matrices expanded to `InstanceData` on the GPU.
    pub raw_world: bool,
    /// The scene's stamp of the chunk's last move ([`Scene::instance_stamps`]; 0: as the batches were set).
    pub stamp: u64,
}

/// The baker maps the static quad to the +Z cell (last column, first row).
/// Its UV centre determines both grid dimensions exactly, even with half-texel insets.
/// This also works for mesh assets without access to the glTF document extras.
fn octa_grid(lod: &zengine_scene::InstanceLod, mesh: &Mesh) -> u16 {
    if lod.impostor != zengine_scene::InstanceImpostorMode::Octahedral
        || mesh.indices.len() != 6
        || !mesh.bounds.is_valid()
    {
        return 0;
    }
    let mut uv_bounds = Aabb::default();
    for vertex in &mesh.vertices {
        uv_bounds.encapsulate_point(Vec3::new(vertex.uv.x, vertex.uv.y, 0.0));
    }
    let uv = uv_bounds.center();
    let cols = (0.5 / (1.0 - uv.x)).round();
    let rows = (0.5 / uv.y).round();
    if !(2.0..=16.0).contains(&cols)
        || !(2.0..=16.0).contains(&rows)
        || ((1.0 - uv.x) * cols - 0.5).abs() > 0.001
        || (uv.y * rows - 0.5).abs() > 0.001
    {
        return 0;
    }
    cols as u16 | ((rows as u16) << 8)
}

impl<G: DrawGpu> Rec<G> {
    /// Instanced batches have no lightmap. Reuse its constants for the local pivot and atlas dimensions.
    pub(super) fn set_impostor(&self, object: &mut cb::ObjectCb) {
        if let Some(c) = &self.instances
            && c.octa_grid != 0
        {
            let pivot = self.mesh.bounds.center();
            object.lod_fade[3] = -1.0;
            object.lightmap_st = [pivot.x, pivot.y, pivot.z, f32::from(c.octa_grid)];
        }
    }
}

impl<G: DrawGpu> List<G> {
    /// Version of the scene's instance batches the tail records were made for.
    pub(super) fn tail_version(&self) -> u64 {
        self.tail_version
    }
    /// Chunked custom-shader batches to include in `rc_scene` ray-tracing BVHs (previously came from `live_records`).
    pub(super) fn tail_rt_batches(&self) -> &[RtCustomBatch] {
        &self.tail_rt_batches
    }
    /// The instance data of the chunks the last [`List::update_tail`] moved: into instance buffer, at instance.
    pub(super) fn moved_instances(&self) -> impl Iterator<Item = (&G::Instances, u32, &[InstanceData])> {
        (self.moved.iter())
            .map(|(k, first, range)| (&self.instance_buffers[*k], *first, &self.moved_data[range.clone()]))
    }
    /// Raw world matrices of big GPU-culled chunks moved by the last [`List::update_tail`]: into buffer, at instance.
    /// Untinted batches borrow directly from `scene.instances()` with zero intermediate copy.
    pub(super) fn moved_world_instances<'a>(
        &'a self,
        scene: &'a Scene,
    ) -> impl Iterator<Item = (&'a G::Instances, u32, &'a [[f32; 16]])> {
        let batches = scene.instances();
        self.moved_world.iter().map(move |span| match span {
            MovedWorldSpan::Direct { batch, source, first, count } => {
                let first_u = *first as usize;
                let ws = &batches[*source].matrices[first_u..first_u + *count as usize];
                (&self.instance_buffers[*batch], *first, mat4_slice_as_worlds(ws))
            }
            MovedWorldSpan::Packed { batch, first, range } => {
                (&self.instance_buffers[*batch], *first, &self.moved_world_data[range.clone()])
            }
        })
    }
    /// World bounds of every slot, by slot.
    pub(super) fn bounds(&self) -> &AabbSoa {
        &self.bounds
    }
    #[cfg_attr(target_os = "emscripten", allow(dead_code))]
    pub(super) fn version(&self) -> u64 {
        self.version
    }
    /// Returns true if any draw record changed since `since_version` whose old or new bounds intersect `frustum`
    /// (G-11.3). Falls back to `true` after a full rebuild/tail rebuild or dirty-log overflow.
    #[cfg_attr(target_os = "emscripten", allow(dead_code))]
    pub(super) fn changed_in_frustum(&self, since_version: u64, frustum: &Frustum) -> bool {
        if since_version >= self.version {
            return false;
        }
        if since_version < self.full_invalidation {
            return true;
        }
        self.dirty_log.iter().any(|(v, b)| *v > since_version && frustum.intersects_aabb(b))
    }

    fn mark_full_invalidation(&mut self) {
        self.full_invalidation = self.version;
        self.dirty_log.clear();
    }

    fn record_dirty_bounds(&mut self, version: u64, bounds: Aabb) {
        const DIRTY_LOG_CAP: usize = 512;
        if !bounds.is_valid() {
            self.full_invalidation = self.full_invalidation.max(version);
            self.dirty_log.clear();
            return;
        }
        if self.dirty_log.len() >= DIRTY_LOG_CAP {
            let drop_n = DIRTY_LOG_CAP / 2;
            let dropped_ver = self.dirty_log[drop_n - 1].0;
            self.full_invalidation = self.full_invalidation.max(dropped_ver);
            self.dirty_log.drain(..drop_n);
        }
        self.dirty_log.push((version, bounds));
    }
    /// The records (renderers and instance batches) with their slots.
    #[cfg_attr(target_os = "emscripten", allow(dead_code))]
    pub(super) fn live_records(&self) -> impl Iterator<Item = (usize, &Rec<G>)> {
        self.recs.iter().enumerate().filter_map(|(i, r)| r.as_ref().map(|r| (i, r)))
    }
    pub(super) fn len(&self) -> usize {
        self.recs.len()
    }
    /// The renderers' slots in the creation order of their objects (not the instance batches').
    pub(super) fn order(&self) -> &[u32] {
        &self.order
    }
    /// Slots of the instance batches' records (none without batches).
    pub(super) fn tail_slots(&self) -> std::ops::Range<usize> {
        if !self.has_tail { 0..0 } else { self.tail..self.recs.len() }
    }
    /// Makes the list again on its next update (after a record could not be made for a passing reason).
    pub(super) fn invalidate(&mut self) {
        self.valid = false;
    }
    /// Changes (to a stamp no other list had) whenever records appear, go or are made again, or a terrain's mesh
    /// changes: what only depends on the records' kinds, meshes, materials, tints and shadow settings (orders of
    /// them kept across frames) holds while it stays. Moves, layers and bone poses leave it.
    pub(super) fn structure(&self) -> u64 {
        self.structure
    }
    fn restructure(&mut self) {
        self.structure = STRUCTURE.fetch_add(1, Ordering::Relaxed);
    }
    /// Copies cached terrain, skinned, and deformed-mesh records into `out` without allocating (`G-14.4`).
    pub(super) fn deformed_into(&mut self, out: &mut Vec<(usize, DrawKind)>) {
        let full = |list: &Self| -> Vec<(usize, DrawKind)> {
            let recs = &list.recs;
            list.order
                .iter()
                .filter_map(|&i| {
                    let slot = i as usize;
                    let r = recs[slot].as_ref()?;
                    (r.kind != DrawKind::Mesh && list.index[&r.go][0] == slot).then_some((slot, r.kind))
                })
                .collect()
        };
        if self.deformed_at != self.structure {
            self.deformed = full(self);
            self.deformed_at = self.structure;
        }
        debug_assert_eq!(self.deformed, full(self), "terrain and skinned slots");
        out.clear();
        out.extend_from_slice(&self.deformed);
    }
    fn rec_mut(&mut self, i: usize) -> &mut Rec<G> {
        self.recs[i].as_mut().expect("live record")
    }
    fn set_bounds(&mut self, i: usize, b: Aabb) {
        self.rec_mut(i).bounds = b;
        self.bounds.set(i, &b);
    }
    fn seq(&self, i: u32) -> u64 {
        self.seqs[i as usize]
    }
    /// The instances of chunk records `recs` as runs (record of the run's first chunk, first instance, count): by
    /// batch and position, adjacent chunks joined into one run.
    pub(super) fn chunk_runs(&self, recs: impl Iterator<Item = usize>, out: &mut Vec<(usize, u32, u32)>) {
        let mut chunks: SmallVec<[(u32, u32, u32, usize); 16]> =
            recs.filter_map(|i| self[i].instances.as_ref().map(|c| (c.batch, c.first, c.count, i))).collect();
        chunks.sort_unstable();
        out.clear();
        let mut last = u32::MAX;
        for (batch, first, count, i) in chunks {
            match out.last_mut() {
                Some((_, f, n)) if batch == last && *f + *n == first => *n += count,
                _ => out.push((i, first, count)),
            }
            last = batch;
        }
    }
    fn drop_tail(&mut self) {
        if self.has_tail {
            self.recs.truncate(self.tail);
            self.seqs.truncate(self.tail);
            self.bounds.truncate(self.tail);
            self.tail_rt_batches.clear();
            self.has_tail = false;
            self.tail_version = 0;
            self.tail_static_end = self.tail;
            self.tail_static_chunked = 0;
            self.tail_static_rt_len = 0;
        }
    }
    fn clear(&mut self) {
        self.runtime_meshes.clear();
        self.has_tail = false;
        self.tail_version = 0;
        self.tail_foliage_stamp = 0;
        self.tail_foliage_sig = 0;
        self.tail_static_end = 0;
        self.tail_static_chunked = 0;
        self.tail_static_rt_len = 0;
        self.tail_batch_fingerprints.clear();
        self.tail_cached_bounds.clear();
        self.foliage_cache.clear();
        self.tail_rt_batches.clear();
        self.recs.clear();
        self.seqs.clear();
        self.bounds.clear();
        self.free.clear();
        self.order.clear();
        self.index.clear();
    }
    /// Stores a record in a free slot (or a new one); listing it in `order` is the caller's.
    fn alloc(&mut self, r: Rec<G>, seq: u64) -> usize {
        let b = r.bounds;
        match self.free.pop() {
            Some(i) => {
                self.recs[i] = Some(r);
                self.seqs[i] = seq;
                self.bounds.set(i, &b);
                i
            }
            None => {
                self.drop_tail();
                self.recs.push(Some(r));
                self.seqs.push(seq);
                self.bounds.push(&b);
                self.recs.len() - 1
            }
        }
    }
    /// Lists the slots `added` in `order`, keeping it in creation order.
    fn insert_ordered(&mut self, mut added: Vec<u32>) {
        if added.is_empty() {
            return;
        }
        added.sort_by_key(|&i| self.seq(i));
        if self.order.last().is_none_or(|&l| self.seq(l) < self.seq(added[0])) {
            self.order.extend(added); // new objects: they come last
            return;
        }
        let old = std::mem::take(&mut self.order);
        let mut merged = Vec::with_capacity(old.len() + added.len());
        let (mut a, mut b) = (0, 0);
        while a < old.len() && b < added.len() {
            if self.seq(old[a]) <= self.seq(added[b]) {
                merged.push(old[a]);
                a += 1;
            } else {
                merged.push(added[b]);
                b += 1;
            }
        }
        merged.extend_from_slice(&old[a..]);
        merged.extend_from_slice(&added[b..]);
        self.order = merged;
    }
}

impl<G: DrawGpu> Index<usize> for List<G> {
    type Output = Rec<G>;
    fn index(&self, i: usize) -> &Rec<G> {
        self.recs[i].as_ref().expect("live record")
    }
}

/// Lists of other scenes (previews, thumbnails) kept at most, and for at most this many gathers unused.
const OTHER_LISTS: usize = 4;
const OTHER_LIST_TTL: u64 = 600;

pub(super) fn mesh_bounds(mesh: &Mesh, world: &Mat4) -> Aabb {
    if mesh.bounds.is_valid() { mesh.bounds.transformed(world) } else { Aabb::default() }
}

/// The instance data of `matrices` into `data` and the world bounds of each chunk of them into `bounds`, for a mesh
/// bounded by `mesh` (see [`ChunkUpload`]).
/// Minimum number of 256-instance chunks to fan out across worker threads (4096 instances).
const PARALLEL_CHUNKS: usize = 16;

/// Whether a chunked batch of `total` instances with `mesh` bounds is culled and expanded to `InstanceData` on the GPU.
pub(super) fn is_gpu_batch(total: usize, mesh: &Aabb) -> bool {
    total >= super::instance_cull::MIN_INSTANCES as usize && mesh.is_valid() && !crate::program::no_compute()
}

/// Moved chunk upload descriptor for GPU-culled batches (`raw_world == true`).
enum MovedWorldSpan {
    /// Zero-copy slice directly from `scene.instances()[source].matrices[first..first + count]` when `tints` is empty.
    Direct { batch: usize, source: usize, first: u32, count: u32 },
    /// Packed tinted matrices in `List::moved_world_data[range]`.
    Packed { batch: usize, first: u32, range: std::ops::Range<usize> },
}

#[inline]
fn mat4_slice_as_worlds(ws: &[Mat4]) -> &[[f32; 16]] {
    const {
        assert!(size_of::<Mat4>() == size_of::<[f32; 16]>() && align_of::<Mat4>() == align_of::<[f32; 16]>());
    }
    // SAFETY: `Mat4` is `#[repr(C)]` around `[[f32; 4]; 4]`, layout-identical to `[f32; 16]`.
    unsafe { std::slice::from_raw_parts(ws.as_ptr().cast::<[f32; 16]>(), ws.len()) }
}

/// Pushes `(batch, first, range)` into `out`, coalescing contiguous ranges within the same batch.
#[inline]
fn push_moved_range(
    out: &mut Vec<(usize, u32, std::ops::Range<usize>)>,
    batch: usize,
    first: u32,
    range: std::ops::Range<usize>,
) {
    if let Some(last) = out.last_mut()
        && last.0 == batch
        && last.1 + (last.2.len() as u32) == first
        && last.2.end == range.start
    {
        last.2.end = range.end;
        return;
    }
    out.push((batch, first, range));
}

#[inline]
fn push_moved_world_direct(out: &mut Vec<MovedWorldSpan>, batch: usize, source: usize, first: u32, count: u32) {
    if let Some(MovedWorldSpan::Direct { batch: lb, source: ls, first: lf, count: lc }) = out.last_mut()
        && *lb == batch
        && *ls == source
        && *lf + *lc == first
    {
        *lc += count;
        return;
    }
    out.push(MovedWorldSpan::Direct { batch, source, first, count });
}

#[inline]
fn push_moved_world_packed(out: &mut Vec<MovedWorldSpan>, batch: usize, first: u32, range: std::ops::Range<usize>) {
    if let Some(MovedWorldSpan::Packed { batch: lb, first: lf, range: lr }) = out.last_mut()
        && *lb == batch
        && *lf + (lr.len() as u32) == first
        && lr.end == range.start
    {
        lr.end = range.end;
        return;
    }
    out.push(MovedWorldSpan::Packed { batch, first, range });
}

/// Fast conservative world AABB for a chunk of matrices (used for big GPU-culled batches where the GPU computes
/// exact per-instance bounds and normal matrices).
fn chunk_bounds_fast(ws: &[Mat4], mesh: &Aabb) -> Aabb {
    if !mesh.is_valid() || ws.is_empty() {
        return Aabb::default();
    }
    #[cfg(target_arch = "x86_64")]
    if ws.len() >= 2 && std::arch::is_x86_feature_detected!("avx2") {
        // SAFETY: guarded by runtime AVX2 feature detection.
        return unsafe { chunk_bounds_fast_avx2(ws, mesh) };
    }
    chunk_bounds_fast_scalar(ws, mesh)
}

fn chunk_bounds_fast_scalar(ws: &[Mat4], mesh: &Aabb) -> Aabb {
    let c = mesh.center();
    let r = mesh.extents().length();
    let centered = c.x == 0.0 && c.y == 0.0 && c.z == 0.0;
    let (mut min_x, mut min_y, mut min_z) = (f32::INFINITY, f32::INFINITY, f32::INFINITY);
    let (mut max_x, mut max_y, mut max_z) = (f32::NEG_INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY);
    let mut max_s2 = 0.0f32;
    for w in ws {
        let m = &w.m;
        let (cx, cy, cz) = if centered {
            (m[3][0], m[3][1], m[3][2])
        } else {
            (
                c.x * m[0][0] + c.y * m[1][0] + c.z * m[2][0] + m[3][0],
                c.x * m[0][1] + c.y * m[1][1] + c.z * m[2][1] + m[3][1],
                c.x * m[0][2] + c.y * m[1][2] + c.z * m[2][2] + m[3][2],
            )
        };
        min_x = min_x.min(cx);
        min_y = min_y.min(cy);
        min_z = min_z.min(cz);
        max_x = max_x.max(cx);
        max_y = max_y.max(cy);
        max_z = max_z.max(cz);
        let s0 = m[0][0] * m[0][0] + m[0][1] * m[0][1] + m[0][2] * m[0][2];
        let s1 = m[1][0] * m[1][0] + m[1][1] * m[1][1] + m[1][2] * m[1][2];
        let s2 = m[2][0] * m[2][0] + m[2][1] * m[2][1] + m[2][2] * m[2][2];
        max_s2 = max_s2.max(s0).max(s1).max(s2);
    }
    let pad = r * max_s2.sqrt();
    Aabb {
        min: Vec3::new(min_x - pad, min_y - pad, min_z - pad),
        max: Vec3::new(max_x + pad, max_y + pad, max_z + pad),
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn chunk_bounds_fast_avx2(ws: &[Mat4], mesh: &Aabb) -> Aabb {
    use std::arch::x86_64::*;
    let c = mesh.center();
    let r = mesh.extents().length();
    let centered = c.x == 0.0 && c.y == 0.0 && c.z == 0.0;
    let mask_xyz = _mm256_castsi256_ps(_mm256_setr_epi32(-1, -1, -1, 0, -1, -1, -1, 0));
    let mut min_v = _mm256_set1_ps(f32::INFINITY);
    let mut max_v = _mm256_set1_ps(f32::NEG_INFINITY);
    let mut max_s2_v = _mm256_setzero_ps();

    let pairs = ws.len() / 2;
    let ptr = ws.as_ptr().cast::<f32>();
    if centered {
        for k in 0..pairs {
            let base = k * 32;
            let a01 = unsafe { _mm256_loadu_ps(ptr.add(base)) };
            let a23 = unsafe { _mm256_loadu_ps(ptr.add(base + 8)) };
            let b01 = unsafe { _mm256_loadu_ps(ptr.add(base + 16)) };
            let b23 = unsafe { _mm256_loadu_ps(ptr.add(base + 24)) };
            let r0 = _mm256_permute2f128_ps::<0x20>(a01, b01);
            let r1 = _mm256_permute2f128_ps::<0x31>(a01, b01);
            let r2 = _mm256_permute2f128_ps::<0x20>(a23, b23);
            let r3 = _mm256_permute2f128_ps::<0x31>(a23, b23);
            min_v = _mm256_min_ps(min_v, r3);
            max_v = _mm256_max_ps(max_v, r3);
            let sq0 = _mm256_and_ps(_mm256_mul_ps(r0, r0), mask_xyz);
            let sq1 = _mm256_and_ps(_mm256_mul_ps(r1, r1), mask_xyz);
            let sq2 = _mm256_and_ps(_mm256_mul_ps(r2, r2), mask_xyz);
            let h01 = _mm256_hadd_ps(sq0, sq1);
            let h22 = _mm256_hadd_ps(sq2, sq2);
            max_s2_v = _mm256_max_ps(max_s2_v, _mm256_hadd_ps(h01, h22));
        }
    } else {
        let cx_v = _mm256_set1_ps(c.x);
        let cy_v = _mm256_set1_ps(c.y);
        let cz_v = _mm256_set1_ps(c.z);
        for k in 0..pairs {
            let base = k * 32;
            let a01 = unsafe { _mm256_loadu_ps(ptr.add(base)) };
            let a23 = unsafe { _mm256_loadu_ps(ptr.add(base + 8)) };
            let b01 = unsafe { _mm256_loadu_ps(ptr.add(base + 16)) };
            let b23 = unsafe { _mm256_loadu_ps(ptr.add(base + 24)) };
            let r0 = _mm256_permute2f128_ps::<0x20>(a01, b01);
            let r1 = _mm256_permute2f128_ps::<0x31>(a01, b01);
            let r2 = _mm256_permute2f128_ps::<0x20>(a23, b23);
            let r3 = _mm256_permute2f128_ps::<0x31>(a23, b23);
            let pos = _mm256_add_ps(
                _mm256_add_ps(_mm256_mul_ps(cx_v, r0), _mm256_mul_ps(cy_v, r1)),
                _mm256_add_ps(_mm256_mul_ps(cz_v, r2), r3),
            );
            min_v = _mm256_min_ps(min_v, pos);
            max_v = _mm256_max_ps(max_v, pos);
            let sq0 = _mm256_and_ps(_mm256_mul_ps(r0, r0), mask_xyz);
            let sq1 = _mm256_and_ps(_mm256_mul_ps(r1, r1), mask_xyz);
            let sq2 = _mm256_and_ps(_mm256_mul_ps(r2, r2), mask_xyz);
            let h01 = _mm256_hadd_ps(sq0, sq1);
            let h22 = _mm256_hadd_ps(sq2, sq2);
            max_s2_v = _mm256_max_ps(max_s2_v, _mm256_hadd_ps(h01, h22));
        }
    }

    let mut min_arr = [0.0f32; 4];
    let mut max_arr = [0.0f32; 4];
    let mut s2_arr = [0.0f32; 4];
    unsafe {
        _mm_storeu_ps(
            min_arr.as_mut_ptr(),
            _mm_min_ps(_mm256_castps256_ps128(min_v), _mm256_extractf128_ps::<1>(min_v)),
        );
        _mm_storeu_ps(
            max_arr.as_mut_ptr(),
            _mm_max_ps(_mm256_castps256_ps128(max_v), _mm256_extractf128_ps::<1>(max_v)),
        );
        _mm_storeu_ps(
            s2_arr.as_mut_ptr(),
            _mm_max_ps(_mm256_castps256_ps128(max_s2_v), _mm256_extractf128_ps::<1>(max_s2_v)),
        );
    }
    let (mut min_x, mut min_y, mut min_z) = (min_arr[0], min_arr[1], min_arr[2]);
    let (mut max_x, mut max_y, mut max_z) = (max_arr[0], max_arr[1], max_arr[2]);
    let mut max_s2 = s2_arr[0].max(s2_arr[1]).max(s2_arr[2]);

    if ws.len() & 1 != 0 {
        let m = &ws[ws.len() - 1].m;
        let (cx, cy, cz) = if centered {
            (m[3][0], m[3][1], m[3][2])
        } else {
            (
                c.x * m[0][0] + c.y * m[1][0] + c.z * m[2][0] + m[3][0],
                c.x * m[0][1] + c.y * m[1][1] + c.z * m[2][1] + m[3][1],
                c.x * m[0][2] + c.y * m[1][2] + c.z * m[2][2] + m[3][2],
            )
        };
        min_x = min_x.min(cx);
        min_y = min_y.min(cy);
        min_z = min_z.min(cz);
        max_x = max_x.max(cx);
        max_y = max_y.max(cy);
        max_z = max_z.max(cz);
        let s0 = m[0][0] * m[0][0] + m[0][1] * m[0][1] + m[0][2] * m[0][2];
        let s1 = m[1][0] * m[1][0] + m[1][1] * m[1][1] + m[1][2] * m[1][2];
        let s2 = m[2][0] * m[2][0] + m[2][1] * m[2][1] + m[2][2] * m[2][2];
        max_s2 = max_s2.max(s0).max(s1).max(s2);
    }
    let pad = r * max_s2.sqrt();
    Aabb {
        min: Vec3::new(min_x - pad, min_y - pad, min_z - pad),
        max: Vec3::new(max_x + pad, max_y + pad, max_z + pad),
    }
}

/// Raw world matrices of `matrices` into `worlds` (64 B each, normal matrices computed on the GPU) and fast
/// conservative world bounds of each chunk into `bounds`. Non-white `tints` are packed into `r0.w`/`r1.w`/`r2.w`.
pub(super) fn chunk_worlds(
    matrices: &[Mat4],
    tints: &[Color],
    mesh: &Aabb,
    worlds: &mut Vec<[f32; 16]>,
    bounds: &mut Vec<Aabb>,
) {
    worlds.clear();
    worlds.reserve(matrices.len());
    bounds.clear();
    let n_chunks = matrices.len().div_ceil(CHUNK_INSTANCES);
    bounds.reserve(n_chunks);
    let untinted = tints.is_empty();
    let jobs = zengine_platform::JobSystem::get();
    let runs = if n_chunks >= PARALLEL_CHUNKS { (jobs.worker_count() + 1).min(n_chunks / 4).max(1) } else { 1 };
    if runs > 1 {
        worlds.resize(matrices.len(), [0.0; 16]);
        bounds.resize(n_chunks, Aabb::default());
        let mut world_slices: Vec<std::sync::Mutex<&mut [[f32; 16]]>> = Vec::with_capacity(runs);
        let mut bound_slices: Vec<std::sync::Mutex<&mut [Aabb]>> = Vec::with_capacity(runs);
        let (mut w_rest, mut b_rest) = (worlds.as_mut_slice(), bounds.as_mut_slice());
        let mut prev_c = 0usize;
        for r in 0..runs {
            let c1 = n_chunks * (r + 1) / runs;
            let dc = c1 - prev_c;
            let dn = ((c1 * CHUNK_INSTANCES).min(matrices.len())) - prev_c * CHUNK_INSTANCES;
            let (w_head, w_tail) = w_rest.split_at_mut(dn);
            let (b_head, b_tail) = b_rest.split_at_mut(dc);
            world_slices.push(std::sync::Mutex::new(w_head));
            bound_slices.push(std::sync::Mutex::new(b_head));
            w_rest = w_tail;
            b_rest = b_tail;
            prev_c = c1;
        }
        jobs.parallel_for(runs, |r| {
            let c0 = n_chunks * r / runs;
            let c1 = n_chunks * (r + 1) / runs;
            let first = c0 * CHUNK_INSTANCES;
            let last = (c1 * CHUNK_INSTANCES).min(matrices.len());
            let mut w_out = world_slices[r].lock().unwrap_or_else(|e| e.into_inner());
            let mut b_out = bound_slices[r].lock().unwrap_or_else(|e| e.into_inner());
            if untinted {
                w_out.copy_from_slice(mat4_slice_as_worlds(&matrices[first..last]));
                for (ci, ws) in matrices[first..last].chunks(CHUNK_INSTANCES).enumerate() {
                    b_out[ci] = chunk_bounds_fast(ws, mesh);
                }
            } else {
                for (ci, ws) in matrices[first..last].chunks(CHUNK_INSTANCES).enumerate() {
                    let dst = &mut w_out[ci * CHUNK_INSTANCES..ci * CHUNK_INSTANCES + ws.len()];
                    let base = first + ci * CHUNK_INSTANCES;
                    for (j, (slot, w)) in dst.iter_mut().zip(ws).enumerate() {
                        let tint = tints.get(base + j).copied().unwrap_or(Color::WHITE);
                        *slot = cb::mat_with_tint(w, tint);
                    }
                    b_out[ci] = chunk_bounds_fast(ws, mesh);
                }
            }
        });
        return;
    }
    if untinted {
        worlds.extend_from_slice(mat4_slice_as_worlds(matrices));
        for ws in matrices.chunks(CHUNK_INSTANCES) {
            bounds.push(chunk_bounds_fast(ws, mesh));
        }
    } else {
        for (ci, ws) in matrices.chunks(CHUNK_INSTANCES).enumerate() {
            let base = ci * CHUNK_INSTANCES;
            for (j, w) in ws.iter().enumerate() {
                let tint = tints.get(base + j).copied().unwrap_or(Color::WHITE);
                worlds.push(cb::mat_with_tint(w, tint));
            }
            bounds.push(chunk_bounds_fast(ws, mesh));
        }
    }
}

pub(super) fn chunk_instances(
    matrices: &[Mat4],
    tints: &[Color],
    mesh: &Aabb,
    data: &mut Vec<InstanceData>,
    bounds: &mut Vec<Aabb>,
) {
    data.clear();
    data.reserve(matrices.len());
    bounds.clear();
    let n_chunks = matrices.len().div_ceil(CHUNK_INSTANCES);
    bounds.reserve(n_chunks);
    let jobs = zengine_platform::JobSystem::get();
    let runs = if n_chunks >= PARALLEL_CHUNKS { (jobs.worker_count() + 1).min(n_chunks / 4).max(1) } else { 1 };
    if runs > 1 {
        data.resize(matrices.len(), bytemuck::Zeroable::zeroed());
        bounds.resize(n_chunks, Aabb::default());
        let mut data_slices: Vec<std::sync::Mutex<&mut [InstanceData]>> = Vec::with_capacity(runs);
        let mut bound_slices: Vec<std::sync::Mutex<&mut [Aabb]>> = Vec::with_capacity(runs);
        let (mut d_rest, mut b_rest) = (data.as_mut_slice(), bounds.as_mut_slice());
        let mut prev_c = 0usize;
        for r in 0..runs {
            let c1 = n_chunks * (r + 1) / runs;
            let dc = c1 - prev_c;
            let dn = ((c1 * CHUNK_INSTANCES).min(matrices.len())) - prev_c * CHUNK_INSTANCES;
            let (d_head, d_tail) = d_rest.split_at_mut(dn);
            let (b_head, b_tail) = b_rest.split_at_mut(dc);
            data_slices.push(std::sync::Mutex::new(d_head));
            bound_slices.push(std::sync::Mutex::new(b_head));
            d_rest = d_tail;
            b_rest = b_tail;
            prev_c = c1;
        }
        jobs.parallel_for(runs, |r| {
            let c0 = n_chunks * r / runs;
            let c1 = n_chunks * (r + 1) / runs;
            let first = c0 * CHUNK_INSTANCES;
            let last = (c1 * CHUNK_INSTANCES).min(matrices.len());
            let mut d_out = data_slices[r].lock().unwrap_or_else(|e| e.into_inner());
            let mut b_out = bound_slices[r].lock().unwrap_or_else(|e| e.into_inner());
            for (ci, ws) in matrices[first..last].chunks(CHUNK_INSTANCES).enumerate() {
                let mut b = Aabb::default();
                let dst = &mut d_out[ci * CHUNK_INSTANCES..ci * CHUNK_INSTANCES + ws.len()];
                let base = first + ci * CHUNK_INSTANCES;
                for (j, (slot, w)) in dst.iter_mut().zip(ws).enumerate() {
                    let tint = tints.get(base + j).copied().unwrap_or(Color::WHITE);
                    *slot = instance_data(w, tint);
                    if mesh.is_valid() {
                        b.encapsulate(&mesh.transformed(w));
                    }
                }
                b_out[ci] = b;
            }
        });
        return;
    }
    for (ci, ws) in matrices.chunks(CHUNK_INSTANCES).enumerate() {
        let mut b = Aabb::default();
        let base = ci * CHUNK_INSTANCES;
        for (j, w) in ws.iter().enumerate() {
            let tint = tints.get(base + j).copied().unwrap_or(Color::WHITE);
            data.push(instance_data(w, tint));
            if mesh.is_valid() {
                b.encapsulate(&mesh.transformed(w));
            }
        }
        bounds.push(b);
    }
}

/// The instance data of world matrix `w` (affine) and `tint`: the normal matrix is its inverse transpose, whose 3x3
/// rows are the cross products of the matrix's rows over its determinant (singular matrices: the identity).
fn instance_data(w: &Mat4, tint: Color) -> InstanceData {
    let m = &w.m;
    let (a, b, c) = (
        Vec3::new(m[0][0], m[0][1], m[0][2]),
        Vec3::new(m[1][0], m[1][1], m[1][2]),
        Vec3::new(m[2][0], m[2][1], m[2][2]),
    );
    let bc = b.cross(c);
    let det = a.dot(bc);
    let mut d = InstanceData { world: cb::mat(w), normal: [0.0; 12] };
    if det.abs() < 1e-20 {
        (d.normal[0], d.normal[5], d.normal[10]) = (1.0, 1.0, 1.0);
    } else {
        let id = 1.0 / det;
        for (r, v) in [bc, c.cross(a), a.cross(b)].into_iter().enumerate() {
            d.normal[r * 4..r * 4 + 3].copy_from_slice(&[v.x * id, v.y * id, v.z * id]);
        }
    }
    let (rg, ba) = cb::pack_tint_pair(tint);
    d.normal[7] = rg;
    d.normal[11] = ba;
    d
}

/// Appends the owners of the components of type `T` edited after `since`; false when the log does not reach.
fn edited_owners<T: 'static>(scene: &Scene, since: u64, out: &mut Vec<ObjectId>) -> bool {
    let Some(changes) = scene.changes_since::<T>(since) else { return false };
    out.extend(changes.iter().filter_map(|&(_, c)| scene.component_owner(c)));
    true
}

/// Appends the objects logged under `T` after `since`, with their descendants when `subtrees`; false when the log
/// does not reach.
fn changed_objects<T: 'static>(scene: &Scene, since: u64, subtrees: bool, out: &mut Vec<ObjectId>) -> bool {
    let Some(changes) = scene.changes_since::<T>(since) else { return false };
    for &(_, go) in changes {
        out.push(go);
        if subtrees && let Some(g) = scene.get(go) {
            let mut stack: Vec<ObjectId> = g.children().to_vec();
            while let Some(c) = stack.pop() {
                out.push(c);
                if let Some(cg) = scene.get(c) {
                    stack.extend_from_slice(cg.children());
                }
            }
        }
    }
    true
}

/// Following the scene's change logs (see the module's documentation).
impl<G: DrawGpu> List<G> {
    /// Brings the list up to date with the scene.
    pub(super) fn update(&mut self, db: &mut AssetDatabase, scene: &mut Scene, gpu_mesh: &mut GpuMeshOf<G>) {
        scene.track_changes::<MeshRenderer>();
        scene.track_changes::<SkinnedMeshRenderer>();
        scene.track_changes::<Terrain>();
        scene.track_changes::<zengine_scene::components::FoliageInstancer>();
        scene.track_changes::<StructureChange>();
        scene.track_changes::<SubtreeChange>();
        scene.track_changes::<GameObject>();
        scene.track_changes::<Transform>();
        let since = self.stamp;
        let mut rebuild = !self.valid || self.assets != db.binding_epoch();

        // Objects whose record may appear, change or go away.
        let mut touched = std::mem::take(&mut self.touched);
        touched.clear();
        if !rebuild && self.mesh_revision != db.mesh_revision() {
            let replaced = |name: &str| db.transient_mesh_revision(name).is_some_and(|v| v > self.mesh_revision);
            // Batch meshes include LODs and shadow proxies, outside the per-object index.
            rebuild = !scene.view::<zengine_scene::components::FoliageInstancer>().is_empty()
                || scene.instances().iter().any(|b| {
                    replaced(&b.mesh) || replaced(&b.shadow_proxy_mesh) || b.lods.iter().any(|l| replaced(&l.mesh))
                });
            if !rebuild {
                touched.extend(
                    self.runtime_meshes
                        .iter()
                        .copied()
                        .filter(|&go| Self::runtime_revision(db, scene, go).is_some_and(|v| v > self.mesh_revision)),
                );
            }
        }
        if !rebuild {
            rebuild = !edited_owners::<MeshRenderer>(scene, since, &mut touched)
                || !edited_owners::<SkinnedMeshRenderer>(scene, since, &mut touched)
                || !edited_owners::<Terrain>(scene, since, &mut touched)
                || !changed_objects::<StructureChange>(scene, since, false, &mut touched)
                || !changed_objects::<SubtreeChange>(scene, since, true, &mut touched);
        }
        if !rebuild {
            self.apply_changes(db, scene, &mut touched, gpu_mesh);
            // Mostly free slots (many objects gone): pack the list again.
            rebuild = self.free.len() > self.order.len().max(1024);
        }

        if rebuild {
            self.rebuild(db, scene, gpu_mesh);
        } else {
            // Edited objects (layer) and moved objects.
            let list = &mut *self;
            match scene.changes_since::<GameObject>(since) {
                Some(changes) => {
                    for &(_, go) in changes {
                        for &i in list.index.get(&go).into_iter().flatten() {
                            let (layer, flags) = scene.get(go).map_or((0, 0), |g| (g.layer, g.static_flags));
                            let r = list.recs[i].as_mut().expect("live record");
                            (r.layer, r.static_flags) = (layer, flags);
                        }
                    }
                }
                None => {
                    for k in 0..list.order.len() {
                        let r = list.rec_mut(list.order[k] as usize);
                        (r.layer, r.static_flags) = scene.get(r.go).map_or((0, 0), |g| (g.layer, g.static_flags));
                    }
                }
            }
            let place = |list: &mut Self, i: usize| {
                let r = list.rec_mut(i);
                if matches!(r.kind, DrawKind::Mesh | DrawKind::DeformedMesh(_)) {
                    let old_b = r.bounds;
                    r.world = scene.world_at_slot(r.slot);
                    r.normal = scene.normal_at_slot(r.slot);
                    let b = mesh_bounds(&r.mesh, &r.world);
                    list.set_bounds(i, b);
                    list.version += 1;
                    let v = list.version;
                    list.record_dirty_bounds(v, old_b);
                    list.record_dirty_bounds(v, b);
                }
            };
            match scene.changes_since::<Transform>(since) {
                Some(changes) => {
                    for &(_, go) in changes {
                        if let Some(&i) = list.index.get(&go).and_then(|slots| slots.first()) {
                            place(list, i);
                        }
                    }
                }
                None => {
                    scene.update_world_matrices();
                    for k in 0..list.order.len() {
                        place(list, list.order[k] as usize);
                    }
                }
            }
        }

        let list = self;
        list.valid = true;
        list.touched = touched;
        list.assets = db.binding_epoch();
        list.mesh_revision = db.mesh_revision();
        // Changes made while gathering (terrain meshes) are the list's own.
        list.stamp = scene.change_stamp();
    }

    fn runtime_revision(db: &AssetDatabase, scene: &Scene, go: ObjectId) -> Option<u64> {
        let mesh = scene.get_component::<MeshRenderer>(go).and_then(|r| db.transient_mesh_revision(&r.mesh));
        let skin = scene.get_component::<SkinnedMeshRenderer>(go).and_then(|r| db.transient_mesh_revision(&r.mesh));
        mesh.max(skin)
    }

    /// Makes the records of `touched` objects again: added for objects that now draw, dropped for those that no
    /// longer do (destroyed, deactivated, renderer removed or disabled).
    fn apply_changes(
        &mut self,
        db: &mut AssetDatabase,
        scene: &mut Scene,
        touched: &mut Vec<ObjectId>,
        gpu_mesh: &mut GpuMeshOf<G>,
    ) {
        if touched.is_empty() {
            return;
        }
        touched.sort_unstable();
        touched.dedup();
        let (mut freed, mut added) = (Vec::new(), Vec::new());
        let mut dirty_boxes: SmallVec<[Aabb; 16]> = SmallVec::new();
        let mut overflow = false;
        let mut push_box = |b: Aabb| {
            if !overflow {
                if !b.is_valid() || dirty_boxes.len() >= 128 {
                    overflow = true;
                    dirty_boxes.clear();
                } else {
                    dirty_boxes.push(b);
                }
            }
        };
        let mut changed = false;
        for &go in touched.iter() {
            if Self::runtime_revision(db, scene, go).is_some() {
                self.runtime_meshes.insert(go);
            } else {
                self.runtime_meshes.remove(&go);
            }
            let seq = scene.get(go).map_or(0, |g| g.creation_index());
            let mut slots = self.index.remove(&go).unwrap_or_default();
            let mut used = 0;
            Self::draw_recs(db, scene, go, gpu_mesh, |r| {
                changed = true;
                push_box(r.bounds);
                if let Some(&i) = slots.get(used) {
                    if let Some(old) = &self.recs[i] {
                        push_box(old.bounds);
                    }
                    self.bounds.set(i, &r.bounds);
                    self.recs[i] = Some(r);
                } else {
                    let i = self.alloc(r, seq);
                    slots.push(i);
                    added.push(i as u32);
                }
                used += 1;
            });
            for i in slots.drain(used..) {
                changed = true;
                if let Some(old) = &self.recs[i] {
                    push_box(old.bounds);
                }
                self.recs[i] = None;
                freed.push(i);
            }
            if !slots.is_empty() {
                self.index.insert(go, slots);
            }
        }
        if !changed {
            return;
        }
        self.version += 1;
        if overflow {
            self.mark_full_invalidation();
        } else {
            let v = self.version;
            for b in dirty_boxes {
                self.record_dirty_bounds(v, b);
            }
        }
        self.restructure();
        let list = self;
        if !freed.is_empty() {
            let recs = &list.recs;
            list.order.retain(|&i| recs[i as usize].is_some());
            list.free.extend(freed); // reusable from the next change on, once out of `order`
        }
        list.insert_ordered(added);
    }

    fn rebuild(&mut self, db: &mut AssetDatabase, scene: &mut Scene, gpu_mesh: &mut GpuMeshOf<G>) {
        self.version += 1;
        self.mark_full_invalidation();
        self.restructure();
        let mut objects: Vec<(u64, ObjectId)> = Vec::new();
        let mut add = |pairs: Vec<(ObjectId, ObjectId)>| {
            for (go, _) in pairs {
                if let Some(g) = scene.get(go) {
                    objects.push((g.creation_index(), go));
                }
            }
        };
        add(scene.first_of_each::<MeshRenderer>());
        add(scene.first_of_each::<SkinnedMeshRenderer>());
        add(scene.first_of_each::<Terrain>());
        objects.sort_unstable();
        objects.dedup();
        // One pass over the transform arrays; the per-object reads below then find clean matrices.
        scene.update_world_matrices();
        self.clear();
        for (seq, go) in objects {
            if Self::runtime_revision(db, scene, go).is_some() {
                self.runtime_meshes.insert(go);
            }
            Self::draw_recs(db, scene, go, gpu_mesh, |r| {
                let i = self.alloc(r, seq);
                self.index.entry(go).or_default().push(i);
                self.order.push(i as u32);
            });
        }
    }

    /// The records of `go`'s renderer (the first enabled of MeshRenderer, SkinnedMeshRenderer, Terrain), if it
    /// draws. Skinned records get their palette and bounds per frame ((`pose_skinned` of the backends)).
    fn draw_recs(
        db: &mut AssetDatabase,
        scene: &mut Scene,
        go: ObjectId,
        gpu_mesh: &mut GpuMeshOf<G>,
        mut emit: impl FnMut(Rec<G>),
    ) {
        let Some(DrawSource { kind, layer, slot, mesh, mat, tint, cast, receive, block, keywords, bones }) =
            frame::draw_source(db, scene, go)
        else {
            return;
        };
        let Some(gpu) = gpu_mesh(&mesh) else { return };
        let skinned = matches!(kind, DrawKind::Skinned(_));
        if skinned && !G::deformable(&gpu) {
            return; // mesh without skin data cannot be deformed
        }
        let (world, normal, bounds) = if skinned {
            (Mat4::IDENTITY, Mat4::IDENTITY, Aabb::default()) // vertices are skinned into world space
        } else {
            let world = scene.world_at_slot(slot);
            (world, scene.normal_at_slot(slot), mesh_bounds(&mesh, &world))
        };
        let mut rec = Rec {
            first_index: 0,
            index_count: mesh.indices.len() as u32,
            go,
            kind,
            layer,
            static_flags: scene.get(go).map_or(0, |g| g.static_flags),
            slot,
            mesh,
            gpu,
            mat,
            bounds,
            tint,
            cast_shadows: cast,
            receive_shadows: receive,
            world,
            normal,
            block,
            keywords,
            bones,
            skin: None,
            deformed_vertices: None,
            instances: None,
            batch_lods: None,
            shadow_distance: 0.0,
            shadow_lod_bias: 0,
            shadow_proxy: None,
        };
        let DrawKind::Skinned(sid) = kind else {
            emit(rec);
            return;
        };
        let sm = scene.get_as::<SkinnedMeshRenderer>(sid).expect("found");
        for i in 0..rec.mesh.sub_mesh_count() {
            if !sm.sub_mesh_visible(i) {
                continue;
            }
            let range = rec.mesh.sub_mesh_indices(i);
            let mat = db.load_material(sm.sub_mesh_material(i));
            emit(Rec {
                first_index: range.start,
                index_count: range.end - range.start,
                cast_shadows: cast && !mat.as_ref().is_some_and(|m| m.blend_mode == 2),
                mat,
                tint: sm.draw_tint(i),
                bones: std::mem::take(&mut rec.bones),
                mesh: rec.mesh.clone(),
                gpu: rec.gpu.clone(),
                block: None,
                keywords: Vec::new(),
                skin: None,
                deformed_vertices: None,
                instances: None,
                batch_lods: None,
                shadow_distance: 0.0,
                shadow_lod_bias: 0,
                shadow_proxy: None,
                ..rec
            });
        }
    }
}

/// Computes a compact metadata hash for one `FoliageInstancer` component (owner, active/enabled, layer, world matrix).
fn foliage_meta_hash(scene: &Scene, cid: ObjectId) -> Option<(u64, ObjectId, i32, Mat4, bool)> {
    use std::hash::{Hash, Hasher};
    let go = scene.component_owner(cid)?;
    let enabled = scene.component(cid).is_some_and(|e| e.enabled);
    let active = scene.active_in_hierarchy(go);
    let obj = scene.get(go)?;
    let layer = obj.layer;
    let visible = enabled && active;
    let world = if visible { scene.world_at_slot(obj.transform_slot()) } else { Mat4::IDENTITY };
    let mut h = rustc_hash::FxHasher::default();
    cid.hash(&mut h);
    go.hash(&mut h);
    enabled.hash(&mut h);
    active.hash(&mut h);
    layer.hash(&mut h);
    if visible {
        h.write(bytemuck::bytes_of(&world.m));
    }
    Some((h.finish() | 1, go, layer, world, visible))
}

/// Computes a fast fingerprint of every `FoliageInstancer`'s presence, active/enabled state, layer, and world transform.
fn foliage_signature(scene: &Scene) -> u64 {
    use std::hash::{Hash, Hasher};
    use zengine_scene::components::FoliageInstancer;
    let ids = scene.view::<FoliageInstancer>();
    if ids.is_empty() {
        return 0;
    }
    let mut h = rustc_hash::FxHasher::default();
    ids.len().hash(&mut h);
    for &cid in ids.iter() {
        cid.hash(&mut h);
        if let Some((mh, ..)) = foliage_meta_hash(scene, cid) {
            mh.hash(&mut h);
        }
    }
    h.finish() | 1
}

type DeferredCpuBatch<'a, G> = (
    &'a zengine_scene::InstanceBatch,
    Arc<Mesh>,
    Option<Arc<Material>>,
    Option<(Arc<Mesh>, <G as DrawGpu>::Mesh, bool)>,
);

#[allow(clippy::too_many_arguments)]
fn chunk_batch_fingerprint(
    is_foliage: bool,
    id: u64,
    rev: u64,
    moved: u64,
    mesh: &Arc<Mesh>,
    mat: Option<&Arc<Material>>,
    len: usize,
    is_gpu: bool,
) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = rustc_hash::FxHasher::default();
    is_foliage.hash(&mut h);
    id.hash(&mut h);
    rev.hash(&mut h);
    moved.hash(&mut h);
    (Arc::as_ptr(mesh) as usize).hash(&mut h);
    mat.map_or(0usize, |m| Arc::as_ptr(m) as usize).hash(&mut h);
    len.hash(&mut h);
    is_gpu.hash(&mut h);
    h.finish() | 1
}

/// Makes `current` the list of scene `uid`, keeping a few lists of other scenes (`others`) rendered by the same
/// renderer; `gathers` counts the calls.
pub(super) fn select_list<G: DrawGpu>(current: &mut List<G>, others: &mut Vec<List<G>>, gathers: &mut u64, uid: u64) {
    *gathers += 1;
    if current.scene != uid {
        let list = match others.iter().position(|l| l.scene == uid) {
            Some(i) => others.swap_remove(i),
            None => List { scene: uid, ..Default::default() },
        };
        let previous = std::mem::replace(current, list);
        if previous.scene != 0 {
            others.push(previous);
        }
    }
    current.last_used = *gathers;
    let now = *gathers;
    others.retain(|l| now - l.last_used < OTHER_LIST_TTL);
    if others.len() > OTHER_LISTS {
        others.sort_by_key(|l| std::cmp::Reverse(l.last_used));
        others.truncate(OTHER_LISTS);
    }
}

impl<G: DrawGpu> List<G> {
    /// Refreshes per-component `FoliageInstancer` caches incrementally, rebuilding only components whose metadata or
    /// `FoliageInstancer` state changed since `tail_foliage_stamp` (`G-14.3`).
    fn refresh_foliage_cache(
        &mut self,
        scene: &Scene,
        refresh: bool,
    ) -> Vec<(ObjectId, u64, Arc<zengine_scene::InstanceBatch>)> {
        use zengine_scene::components::FoliageInstancer;
        let ids = scene.view::<FoliageInstancer>();
        if ids.is_empty() {
            self.foliage_cache.clear();
            return Vec::new();
        }
        let changed =
            if refresh { scene.changes_since::<FoliageInstancer>(self.tail_foliage_stamp) } else { Some(&[][..]) };
        let mut live: FastSet<ObjectId> = FastSet::default();
        let mut out = Vec::with_capacity(ids.len());
        for &cid in ids.iter() {
            live.insert(cid);
            if refresh {
                let Some((meta_hash, _go, layer, world, visible)) = foliage_meta_hash(scene, cid) else { continue };
                let mutated = changed.is_none_or(|c| c.iter().any(|&(_, id)| id == cid));
                let hit = !mutated && self.foliage_cache.get(&cid).is_some_and(|e| e.meta_hash == meta_hash);
                if !hit {
                    let built = if visible {
                        scene
                            .get_as::<FoliageInstancer>(cid)
                            .filter(|f| !f.instances.is_empty() && !f.mesh.is_empty())
                            .map(|f| Arc::new(f.build_batch(&world, layer)))
                    } else {
                        None
                    };
                    self.foliage_next_rev += 1;
                    self.foliage_cache
                        .insert(cid, CachedFoliage { meta_hash, rev: self.foliage_next_rev, batch: built });
                }
            }
            if let Some(entry) = self.foliage_cache.get(&cid)
                && let Some(batch) = &entry.batch
            {
                out.push((cid, entry.rev, Arc::clone(batch)));
            }
        }
        if self.foliage_cache.len() > live.len() {
            self.foliage_cache.retain(|k, _| live.contains(k));
        }
        out
    }

    /// Emits Zone B (CPU-LOD fallback) records for one batch at `camera`.
    #[allow(clippy::too_many_arguments)]
    fn emit_cpu_lod_batch(
        &mut self,
        db: &mut AssetDatabase,
        b: &zengine_scene::InstanceBatch,
        base_mesh: &Arc<Mesh>,
        base_mat: &Option<Arc<Material>>,
        explicit_shadow_proxy: &Option<(Arc<Mesh>, G::Mesh, bool)>,
        camera: (Vec3, f32),
        gpu_mesh: &mut GpuMeshOf<G>,
        chunks: &mut Option<&mut ChunkUpload<G>>,
        can_chunk_custom: &mut impl FnMut(&mut AssetDatabase, &Material) -> bool,
        chunked: &mut usize,
    ) {
        let can_chunk_mat = |db: &mut AssetDatabase,
                             mat: Option<&Arc<Material>>,
                             can_chunk_custom: &mut dyn FnMut(&mut AssetDatabase, &Material) -> bool|
         -> bool {
            mat.is_none_or(|m| m.blend_mode != 2 && (!Material::is_custom_shader(&m.shader) || can_chunk_custom(db, m)))
        };
        let shadow_distance = b.shadow_distance.max(0.0);
        let shadow_lod_bias = b.shadow_lod_bias.max(0);
        let sphere_c = base_mesh.bounds.center();
        let sphere_r = if base_mesh.bounds.is_valid() { base_mesh.bounds.extents().length() } else { 0.0 };
        let mut buckets_m: Vec<Vec<Mat4>> = vec![Vec::new(); b.lods.len()];
        let mut buckets_t: Vec<Vec<Color>> = vec![Vec::new(); b.lods.len()];
        for (idx, w) in b.matrices.iter().enumerate() {
            let c = w.transform_point(sphere_c);
            let v0 = Vec3::new(w.m[0][0], w.m[0][1], w.m[0][2]);
            let v1 = Vec3::new(w.m[1][0], w.m[1][1], w.m[1][2]);
            let v2 = Vec3::new(w.m[2][0], w.m[2][1], w.m[2][2]);
            let scale = v0.dot(v0).max(v1.dot(v1)).max(v2.dot(v2)).sqrt();
            let dist = (c - camera.0).length();
            let sh = if camera.1 > 0.0 && dist > 1e-4 { (sphere_r * scale * camera.1) / dist } else { 1.0 };
            if let Some(l) = b.select_lod(dist, Some(sh)) {
                buckets_m[l].push(*w);
                buckets_t[l].push(b.tint_at(idx));
            }
        }
        for (l, lod) in b.lods.iter().enumerate() {
            if buckets_m[l].is_empty() {
                continue;
            }
            let lm = if lod.mesh.is_empty() {
                base_mesh.clone()
            } else {
                db.load_mesh(&lod.mesh).unwrap_or_else(|| base_mesh.clone())
            };
            let Some(lg) = gpu_mesh(&lm) else { continue };
            let lmat = if lod.material.is_empty() {
                base_mat.clone()
            } else {
                db.load_material(&lod.material).or_else(|| base_mat.clone())
            };
            let cast = b.cast_shadows && !lmat.as_ref().is_some_and(|m| m.blend_mode == 2);
            let per_inst = !can_chunk_mat(db, lmat.as_ref(), can_chunk_custom);
            let grid = octa_grid(lod, &lm);
            let lod_shadow_proxy = explicit_shadow_proxy.clone().or_else(|| {
                if shadow_lod_bias > 0 {
                    let target = (l as i32 + shadow_lod_bias).clamp(0, b.lods.len() as i32 - 1) as usize;
                    if target != l {
                        let t_lod = &b.lods[target];
                        let tm = if t_lod.mesh.is_empty() {
                            base_mesh.clone()
                        } else {
                            db.load_mesh(&t_lod.mesh).unwrap_or_else(|| base_mesh.clone())
                        };
                        return gpu_mesh(&tm).map(|tg| (tm, tg, false));
                    }
                }
                None
            });
            let mut chunk_bounds = std::mem::take(&mut self.chunk_bounds);
            let (buffers, scratch) = (&mut self.instance_buffers, &mut self.instance_scratch);
            let buffer = chunks.as_mut().filter(|_| !per_inst).and_then(|upload| {
                let mut bounds = lm.bounds;
                if grid != 0 {
                    let half = Vec3::ONE * bounds.extents().length();
                    let pivot = bounds.center();
                    bounds = Aabb { min: pivot - half, max: pivot + half };
                }
                upload(buffers, scratch, *chunked, &buckets_m[l], &buckets_t[l], &bounds, &mut chunk_bounds)
            });
            if let Some(buffer) = buffer {
                for (k, ws) in buckets_m[l].chunks(CHUNK_INSTANCES).enumerate() {
                    let bounds = chunk_bounds[k];
                    self.recs.push(Some(Rec {
                        go: 0,
                        first_index: 0,
                        index_count: lm.indices.len() as u32,
                        kind: DrawKind::Mesh,
                        layer: b.layer,
                        static_flags: 0,
                        slot: u32::MAX,
                        mesh: lm.clone(),
                        gpu: lg.clone(),
                        mat: lmat.clone(),
                        bounds,
                        tint: Color::WHITE,
                        cast_shadows: cast,
                        receive_shadows: b.receive_shadows,
                        world: Mat4::from_translation(if bounds.is_valid() { bounds.center() } else { Vec3::ZERO }),
                        normal: Mat4::IDENTITY,
                        block: None,
                        keywords: Vec::new(),
                        bones: Vec::new(),
                        skin: None,
                        deformed_vertices: None,
                        instances: Some(InstanceRange {
                            buffer: buffer.clone(),
                            batch: *chunked as u32,
                            source: usize::MAX,
                            first: (k * CHUNK_INSTANCES) as u32,
                            count: ws.len() as u32,
                            total: buckets_m[l].len() as u32,
                            lod: 0,
                            lod_count: 1,
                            octa_grid: grid,
                            raw_world: false,
                            stamp: 0,
                        }),
                        batch_lods: None,
                        shadow_distance,
                        shadow_lod_bias,
                        shadow_proxy: lod_shadow_proxy.clone(),
                    }));
                    self.seqs.push(u64::MAX);
                    self.bounds.push(&bounds);
                }
                if lmat.as_ref().is_some_and(|m| m.blend_mode != 2 && Material::is_custom_shader(&m.shader)) {
                    self.tail_rt_batches.push(RtCustomBatch {
                        source: usize::MAX,
                        mesh: lm.clone(),
                        mat: lmat.clone(),
                        shadow_proxy: lod_shadow_proxy.as_ref().filter(|p| p.2).map(|p| p.0.clone()),
                        matrices: buckets_m[l].clone(),
                        tints: buckets_t[l].clone(),
                    });
                }
                self.chunk_bounds = chunk_bounds;
                *chunked += 1;
            } else {
                self.chunk_bounds = chunk_bounds;
                for (idx, w) in buckets_m[l].iter().enumerate() {
                    let bounds = mesh_bounds(&lm, w);
                    self.recs.push(Some(Rec {
                        go: 0,
                        first_index: 0,
                        index_count: lm.indices.len() as u32,
                        kind: DrawKind::Mesh,
                        layer: b.layer,
                        static_flags: 0,
                        slot: u32::MAX,
                        mesh: lm.clone(),
                        gpu: lg.clone(),
                        mat: lmat.clone(),
                        bounds,
                        tint: buckets_t[l][idx],
                        cast_shadows: cast,
                        receive_shadows: b.receive_shadows,
                        world: *w,
                        normal: w.inverse().transposed(),
                        block: None,
                        keywords: Vec::new(),
                        bones: Vec::new(),
                        skin: None,
                        deformed_vertices: None,
                        instances: None,
                        batch_lods: None,
                        shadow_distance,
                        shadow_lod_bias,
                        shadow_proxy: lod_shadow_proxy.clone(),
                    }));
                    self.seqs.push(u64::MAX);
                    self.bounds.push(&bounds);
                }
            }
        }
    }

    /// Makes the records of the scene's instance batches, without a game object (`go` 0). Splits static/GPU batches
    /// (Zone A) from CPU-LOD batches (Zone B) and caches per-`FoliageInstancer` batches and Zone A GPU buffers so
    /// camera movement or single-foliage edits avoid dropping and re-uploading the whole scene's instances (`G-14.3`).
    pub(super) fn update_tail(
        &mut self,
        db: &mut AssetDatabase,
        scene: &Scene,
        camera: (Vec3, f32),
        gpu_mesh: &mut GpuMeshOf<G>,
        mut chunks: Option<&mut ChunkUpload<G>>,
        can_chunk_custom: &mut impl FnMut(&mut AssetDatabase, &Material) -> bool,
    ) {
        self.moved.clear();
        self.moved_world.clear();
        let foliage_sig = foliage_signature(scene);
        let foliage_changed = if foliage_sig == 0 && self.tail_foliage_sig == 0 {
            false
        } else {
            foliage_sig != self.tail_foliage_sig
                || scene
                    .changes_since::<zengine_scene::components::FoliageInstancer>(self.tail_foliage_stamp)
                    .is_none_or(|c| !c.is_empty())
        };
        let cpu_lod_moved = self.tail_has_cpu_lod
            && self.tail_cpu_lod_camera.is_none_or(|(pos, py)| {
                let d = pos - camera.0;
                d.dot(d) > 0.25 || (py - camera.1).abs() > 0.01
            });
        let instances_same = self.tail_version == scene.instances_version();
        if instances_same && !foliage_changed && !cpu_lod_moved {
            if self.tail_moved != scene.instances_moved() {
                self.move_tail(scene);
            }
            return;
        }

        let can_chunk_mat = |db: &mut AssetDatabase,
                             mat: Option<&Arc<Material>>,
                             can_chunk_custom: &mut dyn FnMut(&mut AssetDatabase, &Material) -> bool|
         -> bool {
            mat.is_none_or(|m| m.blend_mode != 2 && (!Material::is_custom_shader(&m.shader) || can_chunk_custom(db, m)))
        };

        // Fast path: only camera moved past CPU-LOD hysteresis while Zone A batches are unchanged (`G-14.3`).
        if self.has_tail && instances_same && !foliage_changed && cpu_lod_moved {
            if self.tail_moved != scene.instances_moved() {
                self.move_tail(scene);
            }
            self.version += 1;
            let ver = self.version;
            for i in self.tail_static_end..self.recs.len() {
                if let Some(r) = &self.recs[i] {
                    self.record_dirty_bounds(ver, r.bounds);
                }
            }
            self.recs.truncate(self.tail_static_end);
            self.seqs.truncate(self.tail_static_end);
            self.bounds.truncate(self.tail_static_end);
            self.tail_rt_batches.truncate(self.tail_static_rt_len);
            let mut chunked = self.tail_static_chunked;
            let foliage_batches = self.refresh_foliage_cache(scene, false);
            let mut deferred_cpu: Vec<DeferredCpuBatch<'_, G>> = Vec::new();
            for b in scene.instances().iter().chain(foliage_batches.iter().map(|(_, _, b)| b.as_ref())) {
                if b.lods.is_empty() {
                    continue;
                }
                let Some(base_mesh) = db.load_mesh(&b.mesh) else { continue };
                let Some(_base_gpu) = gpu_mesh(&base_mesh) else { continue };
                let base_mat = db.load_material(&b.material);
                let mut per_instance_base = !can_chunk_mat(db, base_mat.as_ref(), can_chunk_custom);
                let is_gpu = is_gpu_batch(b.matrices.len(), &base_mesh.bounds);
                if is_gpu && !per_instance_base && chunks.is_some() {
                    let all_ok = b.lods.iter().take(zengine_scene::MAX_INSTANCE_LODS).all(|lod| {
                        let lmat = if lod.material.is_empty() {
                            base_mat.clone()
                        } else {
                            db.load_material(&lod.material).or_else(|| base_mat.clone())
                        };
                        can_chunk_mat(db, lmat.as_ref(), can_chunk_custom)
                    });
                    if all_ok {
                        continue; // Handled on GPU in Zone A.
                    }
                    per_instance_base = true;
                }
                if !is_gpu || per_instance_base || chunks.is_none() {
                    let explicit_shadow_proxy = if !b.shadow_proxy_mesh.is_empty() {
                        db.load_mesh(&b.shadow_proxy_mesh).and_then(|pm| gpu_mesh(&pm).map(|pg| (pm, pg, true)))
                    } else {
                        None
                    };
                    deferred_cpu.push((b, base_mesh, base_mat, explicit_shadow_proxy));
                }
            }
            for (b, base_mesh, base_mat, explicit_shadow_proxy) in deferred_cpu {
                self.emit_cpu_lod_batch(
                    db,
                    b,
                    &base_mesh,
                    &base_mat,
                    &explicit_shadow_proxy,
                    camera,
                    gpu_mesh,
                    &mut chunks,
                    can_chunk_custom,
                    &mut chunked,
                );
            }
            for i in self.tail_static_end..self.recs.len() {
                if let Some(r) = &self.recs[i] {
                    self.record_dirty_bounds(ver, r.bounds);
                }
            }
            self.restructure();
            self.instance_buffers.truncate(chunked);
            self.has_tail = self.recs.len() > self.tail;
            self.tail_cpu_lod_camera = Some(camera);
            return;
        }

        // Incremental full tail rebuild: refresh only changed FoliageInstancers, emit Zone A (reusing unchanged GPU
        // buffers by fingerprint), then emit Zone B (CPU-LOD batches).
        self.version += 1;
        self.mark_full_invalidation();
        self.restructure();
        self.drop_tail();
        self.tail_plain.clear();
        let tail = self.recs.len();
        let mut chunked = 0usize;
        let mut new_fingerprints: Vec<u64> = Vec::new();
        let mut new_cached_bounds: Vec<Vec<Aabb>> = Vec::new();
        let foliage_batches = self.refresh_foliage_cache(scene, true);
        let inst_ver = scene.instances_version();
        let inst_moved = scene.instances_moved();
        let all_batches = scene
            .instances()
            .iter()
            .enumerate()
            .map(|(source, b)| (source, false, source as u64, inst_ver, inst_moved, b))
            .chain(foliage_batches.iter().map(|(cid, rev, b)| (usize::MAX, true, *cid as u64, *rev, 0u64, b.as_ref())));
        let mut deferred_cpu: Vec<DeferredCpuBatch<'_, G>> = Vec::new();

        for (source, is_foliage, batch_id, batch_rev, batch_moved, b) in all_batches {
            let Some(base_mesh) = db.load_mesh(&b.mesh) else { continue };
            let Some(base_gpu) = gpu_mesh(&base_mesh) else { continue };
            let base_mat = db.load_material(&b.material);
            let mut per_instance_base = !can_chunk_mat(db, base_mat.as_ref(), can_chunk_custom);
            let is_gpu = is_gpu_batch(b.matrices.len(), &base_mesh.bounds);
            let explicit_shadow_proxy = if !b.shadow_proxy_mesh.is_empty() {
                db.load_mesh(&b.shadow_proxy_mesh).and_then(|pm| gpu_mesh(&pm).map(|pg| (pm, pg, true)))
            } else {
                None
            };
            let shadow_distance = b.shadow_distance.max(0.0);
            let shadow_lod_bias = b.shadow_lod_bias.max(0);

            // Multi-LOD GPU path (Zone A): one raw-world buffer, per-LOD records sharing `batch` and `batch_lods`.
            if !b.lods.is_empty() && is_gpu && !per_instance_base && chunks.is_some() {
                let lod_count = b.lods.len().min(zengine_scene::MAX_INSTANCE_LODS);
                let mut resolved = Vec::with_capacity(lod_count);
                let mut grids = [0; zengine_scene::MAX_INSTANCE_LODS];
                let mut meta = BatchLodMeta {
                    chunks: self.recs.len()..self.recs.len() + b.matrices.len().div_ceil(CHUNK_INSTANCES),
                    count: lod_count as u8,
                    index_counts: [0; zengine_scene::MAX_INSTANCE_LODS],
                    max_dist: [0.0; zengine_scene::MAX_INSTANCE_LODS],
                    min_screen: [0.0; zengine_scene::MAX_INSTANCE_LODS],
                    base_bounds: base_mesh.bounds,
                    half: base_mesh.bounds.extents(),
                };
                for (l, lod) in b.lods.iter().take(lod_count).enumerate() {
                    let lm = if lod.mesh.is_empty() {
                        base_mesh.clone()
                    } else {
                        db.load_mesh(&lod.mesh).unwrap_or_else(|| base_mesh.clone())
                    };
                    let lg = gpu_mesh(&lm).unwrap_or_else(|| base_gpu.clone());
                    let lmat = if lod.material.is_empty() {
                        base_mat.clone()
                    } else {
                        db.load_material(&lod.material).or_else(|| base_mat.clone())
                    };
                    grids[l] = octa_grid(lod, &lm);
                    meta.index_counts[l] = lm.indices.len() as u32;
                    meta.max_dist[l] = lod.max_distance;
                    meta.min_screen[l] = lod.min_screen_height;
                    if lm.bounds.is_valid() {
                        let offset = lm.bounds.center() - meta.base_bounds.center();
                        let mut half = lm.bounds.extents();
                        if grids[l] != 0 {
                            half = Vec3::ONE * half.length();
                        }
                        meta.half.x = meta.half.x.max(offset.x.abs() + half.x);
                        meta.half.y = meta.half.y.max(offset.y.abs() + half.y);
                        meta.half.z = meta.half.z.max(offset.z.abs() + half.z);
                    }
                    resolved.push((lm, lg, lmat));
                }
                if !resolved.iter().all(|(_, _, lmat)| can_chunk_mat(db, lmat.as_ref(), can_chunk_custom)) {
                    per_instance_base = true;
                }
                let fp = chunk_batch_fingerprint(
                    is_foliage,
                    batch_id,
                    batch_rev,
                    batch_moved,
                    &base_mesh,
                    base_mat.as_ref(),
                    b.matrices.len(),
                    true,
                );
                let reused = !per_instance_base
                    && self.tail_batch_fingerprints.get(chunked) == Some(&fp)
                    && chunked < self.instance_buffers.len()
                    && chunked < self.tail_cached_bounds.len();
                let mut chunk_bounds = std::mem::take(&mut self.chunk_bounds);
                let buffer = if per_instance_base {
                    None
                } else if reused {
                    chunk_bounds.clear();
                    chunk_bounds.extend_from_slice(&self.tail_cached_bounds[chunked]);
                    Some(self.instance_buffers[chunked].clone())
                } else {
                    let (buffers, scratch) = (&mut self.instance_buffers, &mut self.instance_scratch);
                    chunks.as_mut().and_then(|upload| {
                        let center = meta.base_bounds.center();
                        let bounds = Aabb { min: center - meta.half, max: center + meta.half };
                        upload(buffers, scratch, chunked, &b.matrices, &b.tints, &bounds, &mut chunk_bounds)
                    })
                };
                if let Some(buffer) = buffer {
                    new_fingerprints.push(fp);
                    new_cached_bounds.push(chunk_bounds.clone());
                    let meta = Arc::new(meta);
                    let mut union_bounds = Aabb::default();
                    for cb in &chunk_bounds {
                        union_bounds.encapsulate(cb);
                    }
                    let (lm0, lg0, lmat0) = &resolved[0];
                    let cast0 = b.cast_shadows && !lmat0.as_ref().is_some_and(|m| m.blend_mode == 2);
                    for (k, ws) in b.matrices.chunks(CHUNK_INSTANCES).enumerate() {
                        let bounds = chunk_bounds[k];
                        self.recs.push(Some(Rec {
                            go: 0,
                            first_index: 0,
                            index_count: lm0.indices.len() as u32,
                            kind: DrawKind::Mesh,
                            layer: b.layer,
                            static_flags: 0,
                            slot: u32::MAX,
                            mesh: lm0.clone(),
                            gpu: lg0.clone(),
                            mat: lmat0.clone(),
                            bounds,
                            tint: Color::WHITE,
                            cast_shadows: cast0,
                            receive_shadows: b.receive_shadows,
                            world: Mat4::from_translation(if bounds.is_valid() { bounds.center() } else { Vec3::ZERO }),
                            normal: Mat4::IDENTITY,
                            block: None,
                            keywords: Vec::new(),
                            bones: Vec::new(),
                            skin: None,
                            deformed_vertices: None,
                            instances: Some(InstanceRange {
                                buffer: buffer.clone(),
                                batch: chunked as u32,
                                source,
                                first: (k * CHUNK_INSTANCES) as u32,
                                count: ws.len() as u32,
                                total: b.matrices.len() as u32,
                                lod: 0,
                                lod_count: lod_count as u8,
                                octa_grid: grids[0],
                                raw_world: true,
                                stamp: if source < scene.instances().len() {
                                    scene.instance_stamps(source).get(k).copied().unwrap_or(0)
                                } else {
                                    0
                                },
                            }),
                            batch_lods: Some(meta.clone()),
                            shadow_distance,
                            shadow_lod_bias,
                            shadow_proxy: explicit_shadow_proxy.clone(),
                        }));
                        self.seqs.push(u64::MAX);
                        self.bounds.push(&bounds);
                    }
                    // Emit one summary record per additional LOD bucket (1..lod_count).
                    for (l, (lm, lg, lmat)) in resolved.iter().enumerate().skip(1) {
                        let cast = b.cast_shadows && !lmat.as_ref().is_some_and(|m| m.blend_mode == 2);
                        self.recs.push(Some(Rec {
                            go: 0,
                            first_index: 0,
                            index_count: lm.indices.len() as u32,
                            kind: DrawKind::Mesh,
                            layer: b.layer,
                            static_flags: 0,
                            slot: u32::MAX,
                            mesh: lm.clone(),
                            gpu: lg.clone(),
                            mat: lmat.clone(),
                            bounds: union_bounds,
                            tint: Color::WHITE,
                            cast_shadows: cast,
                            receive_shadows: b.receive_shadows,
                            world: Mat4::from_translation(if union_bounds.is_valid() {
                                union_bounds.center()
                            } else {
                                Vec3::ZERO
                            }),
                            normal: Mat4::IDENTITY,
                            block: None,
                            keywords: Vec::new(),
                            bones: Vec::new(),
                            skin: None,
                            deformed_vertices: None,
                            instances: Some(InstanceRange {
                                buffer: buffer.clone(),
                                batch: chunked as u32,
                                source: usize::MAX,
                                first: 0,
                                count: b.matrices.len() as u32,
                                total: b.matrices.len() as u32,
                                lod: l as u8,
                                lod_count: lod_count as u8,
                                octa_grid: grids[l],
                                raw_world: true,
                                stamp: 0,
                            }),
                            batch_lods: Some(meta.clone()),
                            shadow_distance,
                            shadow_lod_bias,
                            shadow_proxy: explicit_shadow_proxy.clone(),
                        }));
                        self.seqs.push(u64::MAX);
                        self.bounds.push(&union_bounds);
                    }
                    if lmat0.as_ref().is_some_and(|m| m.blend_mode != 2 && Material::is_custom_shader(&m.shader)) {
                        self.tail_rt_batches.push(RtCustomBatch {
                            source,
                            mesh: lm0.clone(),
                            mat: lmat0.clone(),
                            shadow_proxy: explicit_shadow_proxy.as_ref().filter(|p| p.2).map(|p| p.0.clone()),
                            matrices: b.matrices.clone(),
                            tints: b.tints.clone(),
                        });
                    }
                    self.chunk_bounds = chunk_bounds;
                    chunked += 1;
                    continue;
                }
                self.chunk_bounds = chunk_bounds;
            }

            // Defer CPU-LOD batches to Zone B after all Zone A batches are emitted (`G-14.3`).
            if !b.lods.is_empty() && (!is_gpu || per_instance_base || chunks.is_none()) {
                deferred_cpu.push((b, base_mesh, base_mat, explicit_shadow_proxy));
                continue;
            }

            let mesh = base_mesh;
            let gpu = base_gpu;
            let mat = base_mat;
            let cast = b.cast_shadows && !mat.as_ref().is_some_and(|m| m.blend_mode == 2);
            let per_instance = per_instance_base;
            let fp = chunk_batch_fingerprint(
                is_foliage,
                batch_id,
                batch_rev,
                batch_moved,
                &mesh,
                mat.as_ref(),
                b.matrices.len(),
                is_gpu,
            );
            let reused = !per_instance
                && !b.matrices.is_empty()
                && chunks.is_some()
                && self.tail_batch_fingerprints.get(chunked) == Some(&fp)
                && chunked < self.instance_buffers.len()
                && chunked < self.tail_cached_bounds.len();
            let mut chunk_bounds = std::mem::take(&mut self.chunk_bounds);
            let buffer = if per_instance || b.matrices.is_empty() || chunks.is_none() {
                None
            } else if reused {
                chunk_bounds.clear();
                chunk_bounds.extend_from_slice(&self.tail_cached_bounds[chunked]);
                Some(self.instance_buffers[chunked].clone())
            } else {
                let (buffers, scratch) = (&mut self.instance_buffers, &mut self.instance_scratch);
                chunks.as_mut().and_then(|upload| {
                    upload(buffers, scratch, chunked, &b.matrices, &b.tints, &mesh.bounds, &mut chunk_bounds)
                })
            };
            if let Some(buffer) = buffer {
                new_fingerprints.push(fp);
                new_cached_bounds.push(chunk_bounds.clone());
                let list = &mut *self;
                for (k, ws) in b.matrices.chunks(CHUNK_INSTANCES).enumerate() {
                    let bounds = chunk_bounds[k];
                    list.recs.push(Some(Rec {
                        go: 0,
                        first_index: 0,
                        index_count: mesh.indices.len() as u32,
                        kind: DrawKind::Mesh,
                        layer: b.layer,
                        static_flags: 0,
                        slot: u32::MAX,
                        mesh: mesh.clone(),
                        gpu: gpu.clone(),
                        mat: mat.clone(),
                        bounds,
                        tint: Color::WHITE,
                        cast_shadows: cast,
                        receive_shadows: b.receive_shadows,
                        // Distance sorting and streaming measure from the chunk's centre.
                        world: Mat4::from_translation(if bounds.is_valid() { bounds.center() } else { Vec3::ZERO }),
                        normal: Mat4::IDENTITY,
                        block: None,
                        keywords: Vec::new(),
                        bones: Vec::new(),
                        skin: None,
                        deformed_vertices: None,
                        instances: Some(InstanceRange {
                            buffer: buffer.clone(),
                            batch: chunked as u32,
                            source,
                            first: (k * CHUNK_INSTANCES) as u32,
                            count: ws.len() as u32,
                            total: b.matrices.len() as u32,
                            lod: 0,
                            lod_count: 1,
                            octa_grid: 0,
                            raw_world: is_gpu,
                            stamp: if source < scene.instances().len() {
                                scene.instance_stamps(source).get(k).copied().unwrap_or(0)
                            } else {
                                0
                            },
                        }),
                        batch_lods: None,
                        shadow_distance,
                        shadow_lod_bias,
                        shadow_proxy: explicit_shadow_proxy.clone(),
                    }));
                    list.seqs.push(u64::MAX);
                    list.bounds.push(&bounds);
                }
                if mat.as_ref().is_some_and(|m| m.blend_mode != 2 && Material::is_custom_shader(&m.shader)) {
                    list.tail_rt_batches.push(RtCustomBatch {
                        source,
                        mesh: mesh.clone(),
                        mat: mat.clone(),
                        shadow_proxy: explicit_shadow_proxy.as_ref().filter(|p| p.2).map(|p| p.0.clone()),
                        matrices: b.matrices.clone(),
                        tints: b.tints.clone(),
                    });
                }
                list.chunk_bounds = chunk_bounds;
                chunked += 1;
                continue;
            }
            self.chunk_bounds = chunk_bounds;
            if source < scene.instances().len() {
                self.tail_plain.push((source, self.recs.len()));
            }
            let list = &mut *self;
            for (idx, w) in b.matrices.iter().enumerate() {
                let bounds = mesh_bounds(&mesh, w);
                list.recs.push(Some(Rec {
                    go: 0,
                    first_index: 0,
                    index_count: mesh.indices.len() as u32,
                    kind: DrawKind::Mesh,
                    layer: b.layer,
                    static_flags: 0,
                    slot: u32::MAX,
                    mesh: mesh.clone(),
                    gpu: gpu.clone(),
                    mat: mat.clone(),
                    bounds,
                    tint: b.tint_at(idx),
                    cast_shadows: cast,
                    receive_shadows: b.receive_shadows,
                    world: *w,
                    normal: w.inverse().transposed(),
                    block: None,
                    keywords: Vec::new(),
                    bones: Vec::new(),
                    skin: None,
                    deformed_vertices: None,
                    instances: None,
                    batch_lods: None,
                    shadow_distance,
                    shadow_lod_bias,
                    shadow_proxy: explicit_shadow_proxy.clone(),
                }));
                list.seqs.push(u64::MAX);
                list.bounds.push(&bounds);
            }
        }

        // Mark end of Zone A (static/GPU batches), save Zone A buffer fingerprints, then emit Zone B (CPU-LOD).
        self.tail_static_end = self.recs.len();
        self.tail_static_chunked = chunked;
        self.tail_static_rt_len = self.tail_rt_batches.len();
        self.tail_batch_fingerprints = new_fingerprints;
        self.tail_cached_bounds = new_cached_bounds;
        let has_cpu_lod = !deferred_cpu.is_empty();
        for (b, base_mesh, base_mat, explicit_shadow_proxy) in deferred_cpu {
            self.emit_cpu_lod_batch(
                db,
                b,
                &base_mesh,
                &base_mat,
                &explicit_shadow_proxy,
                camera,
                gpu_mesh,
                &mut chunks,
                can_chunk_custom,
                &mut chunked,
            );
        }

        self.instance_buffers.truncate(chunked);
        self.tail = tail;
        self.has_tail = self.recs.len() > tail;
        self.tail_version = inst_ver;
        self.tail_moved = inst_moved;
        self.tail_has_cpu_lod = has_cpu_lod;
        self.tail_cpu_lod_camera = has_cpu_lod.then_some(camera);
        self.tail_foliage_sig = foliage_sig;
        self.tail_foliage_stamp = scene.change_stamp();
    }

    /// The records of the instance chunks moved since the last update, for the batches' new matrices: the bounds
    /// (and the instance data, see [`List::moved_instances`]) of chunk records, the world of per-instance records.
    fn move_tail(&mut self, scene: &Scene) {
        let since = std::mem::replace(&mut self.tail_moved, scene.instances_moved());
        self.version += 1;
        // Parallel paths overwrite every element. Keep their lengths so resize
        // does not first zero megabytes of matrices already initialized last frame.
        let mut out_bounds = std::mem::take(&mut self.chunk_bounds);
        let batches = scene.instances();
        // Collect moved chunk descriptors first so large moves (e.g. Entities100kAll) can run on worker threads.
        let mut dirty_full = std::mem::take(&mut self.dirty_full);
        let mut dirty_world = std::mem::take(&mut self.dirty_world);
        dirty_full.clear();
        dirty_world.clear();
        for (i, slot) in self.recs.iter().enumerate().skip(self.tail) {
            let Some(r) = slot.as_ref() else { continue };
            let Some(c) = r.instances.as_ref() else { continue };
            if c.source >= batches.len() {
                continue;
            }
            let stamp = scene.instance_stamps(c.source).get(c.first as usize / CHUNK_INSTANCES).copied().unwrap_or(0);
            if stamp <= since {
                continue;
            }
            let mesh_bounds = r.batch_lods.as_ref().map_or(r.mesh.bounds, |meta| {
                let center = meta.base_bounds.center();
                Aabb { min: center - meta.half, max: center + meta.half }
            });
            let item = (i, c.source, c.batch, c.first, c.count, stamp, mesh_bounds);
            if c.raw_world {
                dirty_world.push(item);
            } else {
                dirty_full.push(item);
            }
        }
        let jobs = zengine_platform::JobSystem::get();
        // Big GPU-culled batches: upload raw 64 B world matrices + fast conservative chunk bounds.
        // Untinted batches skip intermediate copying and stream directly from `scene.instances()`.
        if !dirty_world.is_empty() {
            let runs = if dirty_world.len() >= PARALLEL_CHUNKS {
                (jobs.worker_count() + 1).min(dirty_world.len() / 4).max(1)
            } else {
                1
            };
            let packed_total: usize =
                dirty_world.iter().filter(|d| !batches[d.1].tints.is_empty()).map(|d| d.4 as usize).sum();
            if runs > 1 {
                self.moved_world_data.resize(packed_total, [0.0; 16]);
                out_bounds.resize(dirty_world.len(), Aabb::default());
                let mut world_slices: SmallVec<[_; 16]> = SmallVec::new();
                let mut bound_slices: SmallVec<[_; 16]> = SmallVec::new();
                let (mut w_rest, mut b_rest) = (self.moved_world_data.as_mut_slice(), out_bounds.as_mut_slice());
                for r in 0..runs {
                    let d0 = dirty_world.len() * r / runs;
                    let d1 = dirty_world.len() * (r + 1) / runs;
                    let dn: usize = dirty_world[d0..d1]
                        .iter()
                        .filter(|d| !batches[d.1].tints.is_empty())
                        .map(|d| d.4 as usize)
                        .sum();
                    let (w_head, w_tail) = w_rest.split_at_mut(dn);
                    let (b_head, b_tail) = b_rest.split_at_mut(d1 - d0);
                    world_slices.push(std::sync::Mutex::new(w_head));
                    bound_slices.push(std::sync::Mutex::new(b_head));
                    w_rest = w_tail;
                    b_rest = b_tail;
                }
                jobs.parallel_for(runs, |r| {
                    let d0 = dirty_world.len() * r / runs;
                    let d1 = dirty_world.len() * (r + 1) / runs;
                    let mut w_out = world_slices[r].lock().unwrap_or_else(|e| e.into_inner());
                    let mut b_out = bound_slices[r].lock().unwrap_or_else(|e| e.into_inner());
                    let mut pos = 0usize;
                    for (ci, &(_, source, _, first, count, _, mesh_b)) in dirty_world[d0..d1].iter().enumerate() {
                        let first = first as usize;
                        let count = count as usize;
                        let ws = &batches[source].matrices[first..first + count];
                        let tints = &batches[source].tints;
                        if !tints.is_empty() {
                            for (j, (slot, w)) in w_out[pos..pos + count].iter_mut().zip(ws).enumerate() {
                                let tint = tints.get(first + j).copied().unwrap_or(Color::WHITE);
                                *slot = cb::mat_with_tint(w, tint);
                            }
                            pos += count;
                        }
                        b_out[ci] = chunk_bounds_fast(ws, &mesh_b);
                    }
                });
                drop((world_slices, bound_slices));
                let mut offset = 0usize;
                for (&(i, source, batch, first, count, stamp, _), bounds) in
                    dirty_world.iter().zip(out_bounds.iter().copied())
                {
                    self.move_chunk(i, stamp, bounds);
                    if batches[source].tints.is_empty() {
                        push_moved_world_direct(&mut self.moved_world, batch as usize, source, first, count);
                    } else {
                        let end = offset + count as usize;
                        push_moved_world_packed(&mut self.moved_world, batch as usize, first, offset..end);
                        offset = end;
                    }
                }
            } else {
                self.moved_world_data.clear();
                for &(i, source, batch, first, count, stamp, mesh_b) in &dirty_world {
                    let first_u = first as usize;
                    let ws = &batches[source].matrices[first_u..first_u + count as usize];
                    let tints = &batches[source].tints;
                    let bounds = chunk_bounds_fast(ws, &mesh_b);
                    self.move_chunk(i, stamp, bounds);
                    if tints.is_empty() {
                        push_moved_world_direct(&mut self.moved_world, batch as usize, source, first, count);
                    } else {
                        let at = self.moved_world_data.len();
                        for (j, w) in ws.iter().enumerate() {
                            let tint = tints.get(first_u + j).copied().unwrap_or(Color::WHITE);
                            self.moved_world_data.push(cb::mat_with_tint(w, tint));
                        }
                        push_moved_world_packed(
                            &mut self.moved_world,
                            batch as usize,
                            first,
                            at..self.moved_world_data.len(),
                        );
                    }
                }
            }
        } else {
            self.moved_world_data.clear();
        }
        // Small / non-compute chunked batches: upload full 112 B InstanceData.
        let dirty = dirty_full;
        let runs =
            if dirty.len() >= PARALLEL_CHUNKS { (jobs.worker_count() + 1).min(dirty.len() / 4).max(1) } else { 1 };
        if runs > 1 {
            let total: usize = dirty.iter().map(|d| d.4 as usize).sum();
            self.moved_data.resize(total, bytemuck::Zeroable::zeroed());
            out_bounds.resize(dirty.len(), Aabb::default());
            let mut data_slices: SmallVec<[_; 16]> = SmallVec::new();
            let mut bound_slices: SmallVec<[_; 16]> = SmallVec::new();
            let (mut d_rest, mut b_rest) = (self.moved_data.as_mut_slice(), out_bounds.as_mut_slice());
            for r in 0..runs {
                let d0 = dirty.len() * r / runs;
                let d1 = dirty.len() * (r + 1) / runs;
                let dn: usize = dirty[d0..d1].iter().map(|d| d.4 as usize).sum();
                let (d_head, d_tail) = d_rest.split_at_mut(dn);
                let (b_head, b_tail) = b_rest.split_at_mut(d1 - d0);
                data_slices.push(std::sync::Mutex::new(d_head));
                bound_slices.push(std::sync::Mutex::new(b_head));
                d_rest = d_tail;
                b_rest = b_tail;
            }
            jobs.parallel_for(runs, |r| {
                let d0 = dirty.len() * r / runs;
                let d1 = dirty.len() * (r + 1) / runs;
                let mut d_out = data_slices[r].lock().unwrap_or_else(|e| e.into_inner());
                let mut b_out = bound_slices[r].lock().unwrap_or_else(|e| e.into_inner());
                let mut pos = 0usize;
                for (ci, &(_, source, _, first, count, _, mesh_b)) in dirty[d0..d1].iter().enumerate() {
                    let first = first as usize;
                    let count = count as usize;
                    let mut bounds = Aabb::default();
                    let tints = &batches[source].tints;
                    for (j, (slot, w)) in d_out[pos..pos + count]
                        .iter_mut()
                        .zip(&batches[source].matrices[first..first + count])
                        .enumerate()
                    {
                        let tint = tints.get(first + j).copied().unwrap_or(Color::WHITE);
                        *slot = instance_data(w, tint);
                        if mesh_b.is_valid() {
                            bounds.encapsulate(&mesh_b.transformed(w));
                        }
                    }
                    b_out[ci] = bounds;
                    pos += count;
                }
            });
            drop((data_slices, bound_slices));
            let mut offset = 0usize;
            for (&(i, _, batch, first, count, stamp, _), bounds) in dirty.iter().zip(out_bounds.iter().copied()) {
                self.move_chunk(i, stamp, bounds);
                let end = offset + count as usize;
                push_moved_range(&mut self.moved, batch as usize, first, offset..end);
                offset = end;
            }
        } else {
            self.moved_data.clear();
            for &(i, source, batch, first, count, stamp, mesh_b) in &dirty {
                let (first_u, at) = (first as usize, self.moved_data.len());
                let mut bounds = Aabb::default();
                let tints = &batches[source].tints;
                for (j, w) in batches[source].matrices[first_u..first_u + count as usize].iter().enumerate() {
                    let tint = tints.get(first_u + j).copied().unwrap_or(Color::WHITE);
                    self.moved_data.push(instance_data(w, tint));
                    if mesh_b.is_valid() {
                        bounds.encapsulate(&mesh_b.transformed(w));
                    }
                }
                self.move_chunk(i, stamp, bounds);
                push_moved_range(&mut self.moved, batch as usize, first, at..self.moved_data.len());
            }
        }
        for index in 0..self.tail_plain.len() {
            let (source, slot) = self.tail_plain[index];
            let matrices = &batches[source].matrices;
            for (k, _) in scene.instance_stamps(source).iter().enumerate().filter(|(_, s)| **s > since) {
                for j in k * CHUNK_INSTANCES..((k + 1) * CHUNK_INSTANCES).min(matrices.len()) {
                    let Some(r) = self.recs[slot + j].as_mut() else { continue };
                    let w = &matrices[j];
                    r.world = *w;
                    r.normal = w.inverse().transposed();
                    let old = r.bounds;
                    r.bounds = mesh_bounds(&r.mesh, w);
                    let new = r.bounds;
                    self.bounds.set(slot + j, &new);
                    self.record_dirty_bounds(self.version, old);
                    self.record_dirty_bounds(self.version, new);
                }
            }
        }
        for rt in &mut self.tail_rt_batches {
            if rt.source < batches.len() {
                let src = &batches[rt.source];
                for (k, _) in scene.instance_stamps(rt.source).iter().enumerate().filter(|(_, s)| **s > since) {
                    let end = ((k + 1) * CHUNK_INSTANCES).min(src.matrices.len()).min(rt.matrices.len());
                    let start = (k * CHUNK_INSTANCES).min(end);
                    rt.matrices[start..end].copy_from_slice(&src.matrices[start..end]);
                    for j in start..end {
                        if let Some(t) = rt.tints.get_mut(j) {
                            *t = src.tint_at(j);
                        }
                    }
                }
            }
        }
        // Chunks are emitted in batch order. Only multi-LOD batches have summary records.
        let mut last = None;
        for &(slot, _, batch, ..) in &dirty_world {
            if last == Some(batch) {
                continue;
            }
            last = Some(batch);
            let Some(meta) = self[slot].batch_lods.as_ref().filter(|m| m.count > 1) else { continue };
            let summaries = meta.chunks.end..meta.chunks.end + meta.count as usize - 1;
            let mut union = Aabb::default();
            for index in meta.chunks.clone() {
                union.encapsulate(&self[index].bounds);
            }
            for i in summaries {
                let r = self.recs[i].as_mut().expect("live");
                r.bounds = union;
                r.world = Mat4::from_translation(if union.is_valid() { union.center() } else { Vec3::ZERO });
                self.bounds.set(i, &union);
            }
        }
        self.chunk_bounds = out_bounds;
        self.dirty_full = dirty;
        self.dirty_world = dirty_world;
    }

    fn move_chunk(&mut self, i: usize, stamp: u64, bounds: Aabb) {
        let r = self.recs[i].as_mut().expect("live");
        let old = r.bounds;
        let chunk = r.instances.as_mut().expect("chunk");
        chunk.stamp = stamp;
        if let Some(cached) = self
            .tail_cached_bounds
            .get_mut(chunk.batch as usize)
            .and_then(|b| b.get_mut(chunk.first as usize / CHUNK_INSTANCES))
        {
            *cached = bounds;
        }
        r.bounds = bounds;
        r.world = Mat4::from_translation(if bounds.is_valid() { bounds.center() } else { Vec3::ZERO });
        self.bounds.set(i, &bounds);
        self.record_dirty_bounds(self.version, old);
        self.record_dirty_bounds(self.version, bounds);
    }
}

impl<G: DrawGpu> List<G> {
    /// The bone palette (bind pose * bone world, then zero matrices up to the joints the vertices reference) of
    /// skinned record `i` into `palette`, and the bounds around its bones; None when it has no bones.
    pub(super) fn pose(&self, scene: &Scene, i: usize, sid: ObjectId, palette: &mut Vec<[f32; 16]>) -> Option<Aabb> {
        let renderer = scene.get_as::<SkinnedMeshRenderer>(sid)?;
        if self[i].bones.is_empty() {
            return None;
        }
        let r = &self[i];
        let mesh = &r.mesh;
        // How far the deformers move vertices in mesh space, and the most the bones stretch it.
        let reach: f32 = renderer.deformers_of(mesh.vertices.len()).map(|d| d.reach()).sum();
        let mut stretch = 0.0f32;
        let joints = mesh.bind_poses.len().min(256);
        palette.clear();
        palette.resize(joints, cb::mat(&Mat4::IDENTITY));
        // Joints the vertices reference past the skin's list read zero matrices.
        palette.resize(joints.max(G::skin_joints(&r.gpu) as usize), [0.0; 16]);
        let mut bounds = Aabb::default();
        for (i, &b) in r.bones.iter().take(joints).enumerate() {
            if b != 0 && scene.is_alive(b) {
                let w = scene.local_to_world(b);
                let joint = mesh.bind_poses[i] * w;
                palette[i] = cb::mat(&joint);
                bounds.encapsulate_point(w.translation());
                if reach > 0.0 {
                    let axis = |a: usize| Vec3::new(joint.m[a][0], joint.m[a][1], joint.m[a][2]).length();
                    stretch = stretch.max(axis(0)).max(axis(1)).max(axis(2));
                }
            }
        }
        if bounds.is_valid() && mesh.bounds.is_valid() {
            let pad = (mesh.bounds.extents().length() * 0.35).max(0.05) + reach * stretch;
            let p = Vec3::new(pad, pad, pad);
            let (lo, hi) = (bounds.min - p, bounds.max + p);
            bounds.encapsulate_point(lo);
            bounds.encapsulate_point(hi);
        }
        Some(bounds)
    }

    /// Skinned record `i` posed for this frame: its bone palette on the GPU and the bounds around its bones.
    pub(super) fn posed(&mut self, i: usize, skin: G::Skin, bounds: Aabb) {
        for &slot in &self.index[&self[i].go] {
            let r = self.recs[slot].as_mut().expect("live record");
            r.skin = Some(skin.clone());
            r.bounds = bounds;
            self.bounds.set(slot, &bounds);
        }
    }

    /// Deformed MeshRenderer record `i` updated for this frame: its GPU vertex buffer and padded world bounds.
    pub(super) fn deformed_mesh(&mut self, i: usize, vertices: Option<G::Vertices>, reach: f32) {
        let (world, mesh, mut bounds) = {
            let r = self.rec_mut(i);
            r.deformed_vertices = vertices;
            (r.world, r.mesh.clone(), mesh_bounds(&r.mesh, &r.world))
        };
        if reach > 0.0 && bounds.is_valid() {
            let axis = |a: usize| Vec3::new(world.m[a][0], world.m[a][1], world.m[a][2]).length();
            let scale = axis(0).max(axis(1)).max(axis(2));
            let pad = Vec3::new(reach * scale, reach * scale, reach * scale);
            let _ = &mesh;
            bounds.encapsulate_point(bounds.min - pad);
            bounds.encapsulate_point(bounds.max + pad);
        }
        self.set_bounds(i, bounds);
    }

    /// Distance-based geomipmap LOD update for terrain record `i` with neighbor transition stitching.
    pub(super) fn update_terrain_lod(
        &mut self,
        db: &mut AssetDatabase,
        scene: &mut Scene,
        i: usize,
        tid: ObjectId,
        (lod, neighbor_lods): (u32, [u32; 4]),
        gpu_mesh: &mut GpuMeshOf<G>,
    ) -> bool {
        let cached = {
            let Some(terrain) = scene.get_as::<Terrain>(tid) else { return false };
            db.cached_terrain_mesh(tid, terrain.revision, terrain.mesh_dirty, lod, neighbor_lods)
        };
        let mesh = match cached {
            Some(m) => m,
            None => {
                let Some(terrain) = scene.get_as_mut::<Terrain>(tid) else { return false };
                if lod == 0 && neighbor_lods == [0; 4] {
                    db.terrain_mesh(tid, terrain)
                } else {
                    db.terrain_mesh_lod(
                        tid,
                        terrain,
                        lod,
                        neighbor_lods,
                        zengine_scene::components::TerrainNeighbors::default(),
                    )
                }
            }
        };
        let old_b = self[i].bounds;
        let mut mesh_changed = false;
        if !Arc::ptr_eq(&mesh, &self[i].mesh) {
            self.version += 1;
            mesh_changed = true;
            self.restructure();
            let Some(gpu) = gpu_mesh(&mesh) else { return false };
            let r = self.rec_mut(i);
            r.index_count = mesh.indices.len() as u32;
            r.mesh = mesh;
            r.gpu = gpu;
        }
        let r = self.rec_mut(i);
        r.world = scene.world_at_slot(r.slot);
        r.normal = scene.normal_at_slot(r.slot);
        let b = mesh_bounds(&r.mesh, &r.world);
        self.set_bounds(i, b);
        if mesh_changed {
            let v = self.version;
            self.record_dirty_bounds(v, old_b);
            self.record_dirty_bounds(v, b);
        }
        true
    }
}

#[cfg(test)]
mod bounds_tests {
    use super::*;
    use zengine_math::Quat;

    #[test]
    fn chunk_bounds_fast_avx2_matches_scalar_centered_and_offset() {
        let matrices: Vec<Mat4> = (0..13)
            .map(|i| {
                let f = i as f32;
                let t = Vec3::new(f * 3.5 - 12.0, (f * 0.7).sin() * 4.0, -f * 2.1);
                let r = Quat::euler(Vec3::new(f * 17.0, f * 29.0, f * 11.0));
                let s = Vec3::new(0.5 + (i % 3) as f32 * 0.75, 1.0 + (i % 4) as f32 * 0.5, 0.8 + (i % 2) as f32);
                Mat4::trs(t, r, s)
            })
            .collect();
        for mesh in [
            Aabb { min: Vec3::new(-0.5, -0.5, -0.5), max: Vec3::new(0.5, 0.5, 0.5) },
            Aabb { min: Vec3::new(-0.2, 0.4, -1.0), max: Vec3::new(1.3, 2.2, 0.6) },
        ] {
            for len in [1usize, 2, 3, 8, 13] {
                let slice = &matrices[..len];
                let expected = chunk_bounds_fast_scalar(slice, &mesh);
                let actual = chunk_bounds_fast(slice, &mesh);
                assert!((actual.min - expected.min).length() < 1e-4, "min {actual:?} vs {expected:?} (len={len})");
                assert!((actual.max - expected.max).length() < 1e-4, "max {actual:?} vs {expected:?} (len={len})");
            }
        }
    }
}
