//! The mesh renderers of a scene, kept across frames (see [`Renderer::gather_draws`]).
//!
//! Walking every GameObject each frame costs a handful of cache misses per object (object, components, assets,
//! transform), all on scattered heap memory. The list keeps what a draw needs in one array instead and follows the
//! scene's change logs: records are added, made again or dropped for the objects whose structure, activation or
//! renderer components changed, and their world matrices are refreshed for the objects that moved. It is rebuilt
//! only when the loaded assets change or a log no longer reaches back far enough.

use std::ops::Index;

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
    /// A chunked instance batch's instance data.
    type Instances: Clone;
    /// Culling on the GPU of a big batch.
    type Cull;
    /// Can the mesh be skinned (it has skin data on the GPU)?
    fn deformable(mesh: &Self::Mesh) -> bool;
    /// The joints the skinned mesh's vertices reference.
    fn skin_joints(mesh: &Self::Mesh) -> u32;
}

/// The wgpu backend's.
#[cfg(target_os = "emscripten")]
pub(super) struct WgpuDraws;

#[cfg(target_os = "emscripten")]
impl DrawGpu for WgpuDraws {
    type Mesh = Arc<GpuMesh>;
    type Skin = UniformRef;
    type Instances = wgpu::Buffer;
    type Cull = instance_cull::CullBatch;
    fn deformable(mesh: &Arc<GpuMesh>) -> bool {
        mesh.skin_vb.is_some()
    }
    fn skin_joints(mesh: &Arc<GpuMesh>) -> u32 {
        mesh.skin_joints
    }
}

#[cfg(target_os = "emscripten")]
pub(super) type DrawList = List<WgpuDraws>;
#[cfg(target_os = "emscripten")]
pub(super) type DrawRec = Rec<WgpuDraws>;

/// Renderable object of a scene, kept across frames ([`List`]) and shared by the shadow passes and the main pass.
pub(super) struct Rec<G: DrawGpu> {
    pub(super) go: ObjectId,
    pub(super) kind: DrawKind,
    /// The object's layer (culling masks) and transform slot.
    pub(super) layer: i32,
    pub(super) slot: u32,
    /// The object's name while the frame is captured (frame debugger events), else empty.
    #[cfg_attr(not(target_os = "emscripten"), allow(dead_code))]
    pub(super) name: String,
    pub(super) mesh: Arc<Mesh>,
    pub(super) gpu: G::Mesh,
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
    /// A chunk of an instance batch: its instances, drawn with their matrices instead of `world`.
    pub(super) instances: Option<InstanceRange<G::Instances>>,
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
        &Aabb,
        &mut Vec<Aabb>,
    ) -> Option<<G as DrawGpu>::Instances>
    + 'a;

/// What a [`DrawRec`] draws: a static mesh is fully cached, skinned and terrain draws are updated every frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum DrawKind {
    Mesh,
    /// The SkinnedMeshRenderer: bone palette and bounds follow the bones.
    Skinned(ObjectId),
    /// The Terrain: its mesh follows height edits.
    Terrain(ObjectId),
}

/// Mesh, skinned mesh and terrain renderers of one scene. Records stay in their slot while their object lives
/// (freed slots are reused); `order` lists the live slots in object creation order ([`Scene::objects`]).
pub(super) struct List<G: DrawGpu> {
    /// [`Scene::uid`] (0: none).
    scene: u64,
    valid: bool,
    assets: u64,
    /// [`Scene::change_stamp`] the list is up to date with.
    stamp: u64,
    /// Grows when a record appears, goes, moves or changes.
    version: u64,
    recs: Vec<Option<Rec<G>>>,
    /// Creation order of each slot's object (kept out of the records: the passes stream those).
    seqs: Vec<u64>,
    /// World bounds of `recs` as structure-of-arrays (culled four at a time; free slots hold stale boxes).
    bounds: AabbSoa,
    free: Vec<usize>,
    /// Live slots by creation order of their objects.
    order: Vec<u32>,
    /// Object -> slot.
    index: FastMap<ObjectId, usize>,
    /// Gather count of the last use (lists of other scenes are dropped when unused for a while).
    last_used: u64,
    /// Records of the scene's instance batches ([`Scene::instances`]) come after the renderers' slots, from `tail` on,
    /// made for batches version `tail_version` (0: none). They are not in `order`, `index` or `free`; the list drops
    /// them before it grows and makes them again when the batches change.
    tail: usize,
    tail_version: u64,
    /// GPU instance data of the chunked batches, by batch (kept across versions, grown when too small); scratch:
    /// a chunk's instance data on its way there, the chunks' bounds.
    instance_buffers: Vec<G::Instances>,
    /// Culling on the GPU of the big ones, by batch ([`super::instance_cull`]).
    #[cfg_attr(not(target_os = "emscripten"), allow(dead_code))]
    pub(super) culls: Vec<Option<G::Cull>>,
    instance_scratch: Vec<InstanceData>,
    chunk_bounds: Vec<Aabb>,
}

impl<G: DrawGpu> Default for List<G> {
    fn default() -> Self {
        List {
            scene: 0,
            valid: false,
            assets: 0,
            stamp: 0,
            version: 0,
            recs: Vec::new(),
            seqs: Vec::new(),
            bounds: AabbSoa::default(),
            free: Vec::new(),
            order: Vec::new(),
            index: FastMap::default(),
            last_used: 0,
            tail: 0,
            tail_version: 0,
            instance_buffers: Vec::new(),
            culls: Vec::new(),
            instance_scratch: Vec::new(),
            chunk_bounds: Vec::new(),
        }
    }
}

/// Instances of a batch per chunk record: culled together, drawn from the batch's instance buffer.
const CHUNK_INSTANCES: usize = 256;

/// The instances a chunk record draws: `count` from `first` of its batch's buffer.
#[derive(Clone, Debug)]
pub(super) struct InstanceRange<B> {
    pub buffer: B,
    /// Chunked batch (instance buffer) index: chunks of one batch draw together.
    pub batch: u32,
    pub first: u32,
    pub count: u32,
    /// Instances of the whole batch.
    pub total: u32,
}

impl<G: DrawGpu> List<G> {
    /// Version of the scene's instance batches the tail records were made for.
    pub(super) fn tail_version(&self) -> u64 {
        self.tail_version
    }
    /// World bounds of every slot, by slot.
    pub(super) fn bounds(&self) -> &AabbSoa {
        &self.bounds
    }
    #[cfg_attr(target_os = "emscripten", allow(dead_code))]
    pub(super) fn version(&self) -> u64 {
        self.version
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
        if self.tail_version == 0 { 0..0 } else { self.tail..self.recs.len() }
    }
    /// Makes the list again on its next update (after a record could not be made for a passing reason).
    pub(super) fn invalidate(&mut self) {
        self.valid = false;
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
        if self.tail_version != 0 {
            self.recs.truncate(self.tail);
            self.seqs.truncate(self.tail);
            self.bounds.truncate(self.tail);
            self.tail_version = 0;
        }
    }
    fn clear(&mut self) {
        self.tail_version = 0;
        self.recs.clear();
        self.seqs.clear();
        self.bounds.clear();
        self.free.clear();
        self.order.clear();
        self.index.clear();
    }
    /// Stores a record in a free slot (or a new one); listing it in `order` is the caller's.
    fn alloc(&mut self, r: Rec<G>, seq: u64) -> usize {
        let (go, b) = (r.go, r.bounds);
        let i = match self.free.pop() {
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
        };
        self.index.insert(go, i);
        i
    }
    /// Lists the slots `added` in `order`, keeping it in creation order.
    fn insert_ordered(&mut self, mut added: Vec<u32>) {
        if added.is_empty() {
            return;
        }
        added.sort_unstable_by_key(|&i| self.seq(i));
        if self.order.last().is_none_or(|&l| self.seq(l) < self.seq(added[0])) {
            self.order.extend(added); // new objects: they come last
            return;
        }
        let old = std::mem::take(&mut self.order);
        let mut merged = Vec::with_capacity(old.len() + added.len());
        let (mut a, mut b) = (0, 0);
        while a < old.len() && b < added.len() {
            if self.seq(old[a]) < self.seq(added[b]) {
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
pub(super) fn chunk_instances(matrices: &[Mat4], mesh: &Aabb, data: &mut Vec<InstanceData>, bounds: &mut Vec<Aabb>) {
    data.clear();
    data.reserve(matrices.len());
    bounds.clear();
    for ws in matrices.chunks(CHUNK_INSTANCES) {
        let mut b = Aabb::default();
        for w in ws {
            data.push(instance_data(w));
            if mesh.is_valid() {
                b.encapsulate(&mesh.transformed(w));
            }
        }
        bounds.push(b);
    }
}

/// The instance data of world matrix `w` (affine): the normal matrix is its inverse transpose, whose 3x3 rows are
/// the cross products of the matrix's rows over its determinant (singular matrices: the identity).
fn instance_data(w: &Mat4) -> InstanceData {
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
        scene.track_changes::<StructureChange>();
        scene.track_changes::<SubtreeChange>();
        scene.track_changes::<GameObject>();
        scene.track_changes::<Transform>();
        let since = self.stamp;
        let mut rebuild = !self.valid || self.assets != db.resolve_epoch();

        // Objects whose record may appear, change or go away.
        let mut touched = Vec::new();
        if !rebuild {
            rebuild = !edited_owners::<MeshRenderer>(scene, since, &mut touched)
                || !edited_owners::<SkinnedMeshRenderer>(scene, since, &mut touched)
                || !edited_owners::<Terrain>(scene, since, &mut touched)
                || !changed_objects::<StructureChange>(scene, since, false, &mut touched)
                || !changed_objects::<SubtreeChange>(scene, since, true, &mut touched);
        }
        if !rebuild {
            self.apply_changes(db, scene, touched, gpu_mesh);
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
                        if let Some(&i) = list.index.get(&go) {
                            list.rec_mut(i).layer = scene.get(go).map_or(0, |g| g.layer);
                        }
                    }
                }
                None => {
                    for k in 0..list.order.len() {
                        let r = list.rec_mut(list.order[k] as usize);
                        r.layer = scene.get(r.go).map_or(0, |g| g.layer);
                    }
                }
            }
            let place = |list: &mut Self, i: usize| {
                let r = list.rec_mut(i);
                if r.kind == DrawKind::Mesh {
                    r.world = scene.world_at_slot(r.slot);
                    r.normal = scene.normal_at_slot(r.slot);
                    let b = mesh_bounds(&r.mesh, &r.world);
                    list.set_bounds(i, b);
                    list.version += 1;
                }
            };
            match scene.changes_since::<Transform>(since) {
                Some(changes) => {
                    for &(_, go) in changes {
                        if let Some(&i) = list.index.get(&go) {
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
        list.assets = db.resolve_epoch();
        // Changes made while gathering (terrain meshes) are the list's own.
        list.stamp = scene.change_stamp();
    }

    /// Makes the records of `touched` objects again: added for objects that now draw, dropped for those that no
    /// longer do (destroyed, deactivated, renderer removed or disabled).
    fn apply_changes(
        &mut self,
        db: &mut AssetDatabase,
        scene: &mut Scene,
        mut touched: Vec<ObjectId>,
        gpu_mesh: &mut GpuMeshOf<G>,
    ) {
        if touched.is_empty() {
            return;
        }
        self.version += 1;
        touched.sort_unstable();
        touched.dedup();
        let (mut freed, mut added) = (Vec::new(), Vec::new());
        for go in touched {
            let rec = Self::draw_rec(db, scene, go, gpu_mesh);
            let list = &mut *self;
            match (list.index.get(&go).copied(), rec) {
                (Some(i), Some(r)) => {
                    let b = r.bounds;
                    list.recs[i] = Some(r);
                    list.bounds.set(i, &b);
                }
                (Some(i), None) => {
                    list.recs[i] = None;
                    list.index.remove(&go);
                    freed.push(i);
                }
                (None, Some(r)) => {
                    let seq = scene.get(go).map_or(0, |g| g.creation_index());
                    added.push(list.alloc(r, seq) as u32);
                }
                (None, None) => {}
            }
        }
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
            if let Some(r) = Self::draw_rec(db, scene, go, gpu_mesh) {
                let i = self.alloc(r, seq);
                self.order.push(i as u32);
            }
        }
    }

    /// The record of `go`'s renderer (the first enabled of MeshRenderer, SkinnedMeshRenderer, Terrain), if it
    /// draws. Skinned records get their palette and bounds per frame ((`pose_skinned` of the backends)).
    fn draw_rec(
        db: &mut AssetDatabase,
        scene: &mut Scene,
        go: ObjectId,
        gpu_mesh: &mut GpuMeshOf<G>,
    ) -> Option<Rec<G>> {
        let DrawSource { kind, layer, slot, mesh, mat, tint, cast, receive, block, keywords, bones } =
            frame::draw_source(db, scene, go)?;
        let gpu = gpu_mesh(&mesh)?;
        let skinned = matches!(kind, DrawKind::Skinned(_));
        if skinned && !G::deformable(&gpu) {
            return None; // mesh without skin data cannot be deformed
        }
        let (world, normal, bounds) = if skinned {
            (Mat4::IDENTITY, Mat4::IDENTITY, Aabb::default()) // vertices are skinned into world space
        } else {
            let world = scene.world_at_slot(slot);
            (world, scene.normal_at_slot(slot), mesh_bounds(&mesh, &world))
        };
        Some(Rec {
            go,
            kind,
            layer,
            slot,
            name: String::new(),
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
            instances: None,
        })
    }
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
    /// Makes the records of the scene's instance batches, without a game object (`go` 0). Batches of built-in
    /// opaque materials get one record per [`CHUNK_INSTANCES`] instances, bounded by them, with the instance data
    /// uploaded once per version: the passes cull the chunks and draw each batch's visible chunks as instance runs
    /// of its buffer. Alpha-blended batches (sorted back to front per instance) and custom shaders (drawn per record
    /// with the record's matrix) get one plain mesh record per instance, culled, sorted and shadowed like mesh
    /// renderers. Without `chunks` (the backend's upload of a chunked batch, see [`ChunkUpload`]) every instance is a
    /// plain record. Nothing to do while the batches keep their version.
    pub(super) fn update_tail(
        &mut self,
        db: &mut AssetDatabase,
        scene: &Scene,
        gpu_mesh: &mut GpuMeshOf<G>,
        mut chunks: Option<&mut ChunkUpload<G>>,
    ) {
        if self.tail_version == scene.instances_version() {
            return;
        }
        self.version += 1;
        self.drop_tail();
        let tail = self.recs.len();
        let mut chunked = 0;
        for b in scene.instances() {
            let Some(mesh) = db.load_mesh(&b.mesh) else { continue };
            let Some(gpu) = gpu_mesh(&mesh) else { continue };
            let mat = db.load_material(&b.material);
            let cast = b.cast_shadows && !mat.as_ref().is_some_and(|m| m.blend_mode == 2);
            let per_instance = mat.as_ref().is_some_and(|m| m.blend_mode == 2 || Material::is_custom_shader(&m.shader));
            let mut chunk_bounds = std::mem::take(&mut self.chunk_bounds);
            let (buffers, scratch) = (&mut self.instance_buffers, &mut self.instance_scratch);
            let buffer = chunks
                .as_mut()
                .filter(|_| !per_instance && !b.matrices.is_empty())
                .and_then(|upload| upload(buffers, scratch, chunked, &b.matrices, &mesh.bounds, &mut chunk_bounds));
            if let Some(buffer) = buffer {
                let list = &mut *self;
                for (k, ws) in b.matrices.chunks(CHUNK_INSTANCES).enumerate() {
                    let bounds = chunk_bounds[k];
                    list.recs.push(Some(Rec {
                        go: 0,
                        kind: DrawKind::Mesh,
                        layer: b.layer,
                        slot: u32::MAX,
                        name: String::new(),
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
                        instances: Some(InstanceRange {
                            buffer: buffer.clone(),
                            batch: chunked as u32,
                            first: (k * CHUNK_INSTANCES) as u32,
                            count: ws.len() as u32,
                            total: b.matrices.len() as u32,
                        }),
                    }));
                    list.seqs.push(u64::MAX);
                    list.bounds.push(&bounds);
                }
                list.chunk_bounds = chunk_bounds;
                chunked += 1;
                continue;
            }
            self.chunk_bounds = chunk_bounds;
            let list = &mut *self;
            for w in &b.matrices {
                let bounds = mesh_bounds(&mesh, w);
                list.recs.push(Some(Rec {
                    go: 0,
                    kind: DrawKind::Mesh,
                    layer: b.layer,
                    slot: u32::MAX,
                    name: String::new(),
                    mesh: mesh.clone(),
                    gpu: gpu.clone(),
                    mat: mat.clone(),
                    bounds,
                    tint: Color::WHITE,
                    cast_shadows: cast,
                    receive_shadows: b.receive_shadows,
                    world: *w,
                    normal: w.inverse().transposed(),
                    block: None,
                    keywords: Vec::new(),
                    bones: Vec::new(),
                    skin: None,
                    instances: None,
                }));
                list.seqs.push(u64::MAX);
                list.bounds.push(&bounds);
            }
        }
        self.instance_buffers.truncate(chunked);
        self.tail = tail;
        self.tail_version = scene.instances_version();
    }
}

#[cfg(target_os = "emscripten")]
impl WgpuState {
    /// Fills `frame_draws` with this view's draws: slots of `draws`, the list of `scene`'s renderers.
    #[cfg(target_os = "emscripten")]
    pub(super) fn gather_draws(&mut self, db: &mut AssetDatabase, scene: &mut Scene, vp: &ViewParams<'_>) {
        select_list(&mut self.draws, &mut self.other_draws, &mut self.gathers, scene.uid());
        let (meshes, device) = (&mut self.meshes, &self.gpu.device);
        self.draws.update(db, scene, &mut |m| meshes.get_or(m, || resources::upload_mesh(device, m)));

        self.frame_draws.clear();
        let hidden = vp.hidden.filter(|h| !h.is_empty());
        let lod_hidden = std::mem::take(&mut self.lod.hidden);
        let capturing = self.capture.capturing;
        for k in 0..self.draws.order.len() {
            let i = self.draws.order[k] as usize;
            let r = &self.draws[i];
            let (go, kind) = (r.go, r.kind);
            if ((vp.culling_mask >> (r.layer & 31)) & 1) == 0
                || hidden.is_some_and(|h| h.contains(&go))
                || (vp.static_flags != 0
                    && scene.get(go).is_none_or(|g| g.static_flags & vp.static_flags != vp.static_flags))
                || (!lod_hidden.is_empty() && lod_hidden.contains(&go))
            {
                continue;
            }
            let ok = match kind {
                DrawKind::Mesh => true,
                DrawKind::Skinned(sid) => self.pose_skinned(scene, i, sid),
                DrawKind::Terrain(tid) => {
                    let (draws, meshes, gpu) = (&mut self.draws, &mut self.meshes, &self.gpu);
                    let mut gpu_mesh = |m: &Arc<Mesh>| meshes.get_or(m, || resources::upload_mesh(&gpu.device, m));
                    draws.update_terrain(db, scene, i, tid, &mut gpu_mesh)
                }
            };
            if !ok {
                continue;
            }
            let r = self.draws.rec_mut(i);
            if capturing {
                r.name.clone_from(&scene.get(go).map_or_else(String::new, |g| g.name.clone()));
            } else if !r.name.is_empty() {
                r.name.clear();
            }
            self.frame_draws.push(i);
        }
        self.lod.hidden = lod_hidden;

        // Entities: the instance records (none in views of static objects, such as probe bakes).
        let (meshes, gpu, opengl) = (&mut self.meshes, &self.gpu, self.opengl);
        self.draws.update_tail(
            db,
            scene,
            &mut |m| meshes.get_or(m, || resources::upload_mesh(&gpu.device, m)),
            Some(&mut |buffers, data, k, matrices, mesh, bounds| {
                Some(wgpu_instance_buffer(gpu, opengl, buffers, data, k, matrices, mesh, bounds))
            }),
        );
        if vp.static_flags == 0 {
            for i in self.draws.tail_slots() {
                if ((vp.culling_mask >> (self.draws[i].layer & 31)) & 1) != 0 {
                    self.frame_draws.push(i);
                }
            }
        }
    }

    /// Bone palette (pushed for this frame's passes) and bounds of skinned record `i` from the bone positions;
    /// false when it has no bones.
    fn pose_skinned(&mut self, scene: &Scene, i: usize, sid: ObjectId) -> bool {
        let mut skin = std::mem::take(&mut self.palette);
        let Some(bounds) = self.draws.pose(scene, i, sid, &mut skin) else {
            self.palette = skin;
            return false;
        };
        // The shader declares 256 bones; only the ones the mesh uses are uploaded.
        let palette = self.uniforms.push_bound(&self.gpu.device, bytemuck::cast_slice(&skin), 256 * 64);
        self.palette = skin;
        self.draws.posed(i, palette, bounds);
        true
    }
}

impl<G: DrawGpu> List<G> {
    /// The bone palette (bind pose * bone world, then zero matrices up to the joints the vertices reference) of
    /// skinned record `i` into `palette`, and the bounds around its bones; None when it has no bones.
    pub(super) fn pose(&self, scene: &Scene, i: usize, sid: ObjectId, palette: &mut Vec<[f32; 16]>) -> Option<Aabb> {
        if scene.get_as::<SkinnedMeshRenderer>(sid).is_none() || self[i].bones.is_empty() {
            return None;
        }
        let r = &self[i];
        let mesh = &r.mesh;
        let joints = mesh.bind_poses.len().min(256);
        palette.clear();
        palette.resize(joints, cb::mat(&Mat4::IDENTITY));
        // Joints the vertices reference past the skin's list read zero matrices.
        palette.resize(joints.max(G::skin_joints(&r.gpu) as usize), [0.0; 16]);
        let mut bounds = Aabb::default();
        for (i, &b) in r.bones.iter().take(joints).enumerate() {
            if b != 0 && scene.is_alive(b) {
                let w = scene.local_to_world(b);
                palette[i] = cb::mat(&(mesh.bind_poses[i] * w));
                bounds.encapsulate_point(w.translation());
            }
        }
        if bounds.is_valid() && mesh.bounds.is_valid() {
            let pad = (mesh.bounds.extents().length() * 0.35).max(0.05);
            let p = Vec3::new(pad, pad, pad);
            let (lo, hi) = (bounds.min - p, bounds.max + p);
            bounds.encapsulate_point(lo);
            bounds.encapsulate_point(hi);
        }
        Some(bounds)
    }

    /// Skinned record `i` posed for this frame: its bone palette on the GPU and the bounds around its bones.
    pub(super) fn posed(&mut self, i: usize, skin: G::Skin, bounds: Aabb) {
        self.rec_mut(i).skin = Some(skin);
        self.set_bounds(i, bounds);
    }

    /// Mesh (rebuilt after height edits, uploaded by `gpu_mesh`), world matrix and bounds of terrain record `i`; false
    /// without its terrain or the mesh on the GPU.
    pub(super) fn update_terrain(
        &mut self,
        db: &mut AssetDatabase,
        scene: &mut Scene,
        i: usize,
        tid: ObjectId,
        gpu_mesh: &mut GpuMeshOf<G>,
    ) -> bool {
        let Some(terrain) = scene.get_as_mut::<Terrain>(tid) else { return false };
        let mesh = db.terrain_mesh(tid, terrain);
        if !Arc::ptr_eq(&mesh, &self[i].mesh) {
            self.version += 1;
            let Some(gpu) = gpu_mesh(&mesh) else { return false };
            let r = self.rec_mut(i);
            r.mesh = mesh;
            r.gpu = gpu;
        }
        let r = self.rec_mut(i);
        r.world = scene.world_at_slot(r.slot);
        r.normal = scene.normal_at_slot(r.slot);
        let b = mesh_bounds(&r.mesh, &r.world);
        self.set_bounds(i, b);
        true
    }
}

/// The wgpu upload of a chunked batch ([`ChunkUpload`]): instance buffer `k` of `buffers` holding the instance data
/// of `matrices` (written for the next submission); `bounds` gets the world bounds of each chunk of instances of a
/// mesh bounded by `mesh`.
#[allow(clippy::too_many_arguments)]
#[cfg(target_os = "emscripten")]
fn wgpu_instance_buffer(
    gpu: &Gpu,
    opengl: bool,
    buffers: &mut Vec<wgpu::Buffer>,
    data: &mut Vec<InstanceData>,
    k: usize,
    matrices: &[Mat4],
    mesh: &Aabb,
    bounds: &mut Vec<Aabb>,
) -> wgpu::Buffer {
    let size = (matrices.len() * std::mem::size_of::<InstanceData>()) as u64;
    let storage = if opengl { wgpu::BufferUsages::empty() } else { wgpu::BufferUsages::STORAGE };
    if buffers.get(k).is_none_or(|b| b.size() < size) {
        let buffer = gpu.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("instances"),
            size: size.next_power_of_two(),
            usage: storage | wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        match buffers.get_mut(k) {
            Some(b) => *b = buffer,
            None => buffers.push(buffer),
        }
    }
    // Written chunk by chunk into the upload memory (no copy of the whole batch on the side).
    let stride = std::mem::size_of::<InstanceData>();
    let mut view = gpu.queue.write_buffer_with(&buffers[k], 0, size.try_into().expect("size"));
    bounds.clear();
    for (i, ws) in matrices.chunks(CHUNK_INSTANCES).enumerate() {
        let mut b = Aabb::default();
        data.clear();
        for w in ws {
            data.push(instance_data(w));
            if mesh.is_valid() {
                b.encapsulate(&mesh.transformed(w));
            }
        }
        bounds.push(b);
        if let Some(v) = &mut view {
            let at = i * CHUNK_INSTANCES * stride;
            v.slice(at..at + ws.len() * stride).copy_from_slice(bytemuck::cast_slice(data));
        }
    }
    buffers[k].clone()
}
