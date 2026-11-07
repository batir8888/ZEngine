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

use super::*;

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
#[derive(Default)]
pub(super) struct DrawList {
    /// [`Scene::uid`] (0: none).
    scene: u64,
    valid: bool,
    assets: u64,
    /// [`Scene::change_stamp`] the list is up to date with.
    stamp: u64,
    /// Grows when a record appears, goes, moves or changes.
    version: u64,
    recs: Vec<Option<DrawRec>>,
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
    instance_buffers: Vec<wgpu::Buffer>,
    /// Culling on the GPU of the big ones, by batch ([`super::instance_cull`]).
    pub(super) culls: Vec<Option<instance_cull::CullBatch>>,
    instance_scratch: Vec<InstanceData>,
    chunk_bounds: Vec<Aabb>,
}

/// Instances of a batch per chunk record: culled together, drawn from the batch's instance buffer.
const CHUNK_INSTANCES: usize = 256;

/// The instances a chunk record draws: `count` from `first` of its batch's buffer.
#[derive(Clone, Debug)]
pub(super) struct InstanceRange {
    pub buffer: wgpu::Buffer,
    /// Chunked batch (instance buffer) index: chunks of one batch draw together.
    pub batch: u32,
    pub first: u32,
    pub count: u32,
    /// Instances of the whole batch.
    pub total: u32,
}

impl DrawList {
    /// Version of the scene's instance batches the tail records were made for.
    pub(super) fn tail_version(&self) -> u64 {
        self.tail_version
    }
    /// World bounds of every slot, by slot.
    pub(super) fn bounds(&self) -> &AabbSoa {
        &self.bounds
    }
    pub(super) fn version(&self) -> u64 {
        self.version
    }
    /// The records (renderers and instance batches) with their slots.
    pub(super) fn live_records(&self) -> impl Iterator<Item = (usize, &DrawRec)> {
        self.recs.iter().enumerate().filter_map(|(i, r)| r.as_ref().map(|r| (i, r)))
    }
    pub(super) fn len(&self) -> usize {
        self.recs.len()
    }
    fn rec_mut(&mut self, i: usize) -> &mut DrawRec {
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
    fn alloc(&mut self, r: DrawRec, seq: u64) -> usize {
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

impl Index<usize> for DrawList {
    type Output = DrawRec;
    fn index(&self, i: usize) -> &DrawRec {
        self.recs[i].as_ref().expect("live record")
    }
}

/// Lists of other scenes (previews, thumbnails) kept at most, and for at most this many gathers unused.
const OTHER_LISTS: usize = 4;
const OTHER_LIST_TTL: u64 = 600;

fn mesh_bounds(mesh: &Mesh, world: &Mat4) -> Aabb {
    if mesh.bounds.is_valid() { mesh.bounds.transformed(world) } else { Aabb::default() }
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

impl WgpuState {
    /// Fills `frame_draws` with this view's draws: slots of `draws`, the list of `scene`'s renderers.
    pub(super) fn gather_draws(&mut self, db: &mut AssetDatabase, scene: &mut Scene, vp: &ViewParams<'_>) {
        self.select_draw_list(scene.uid());
        self.update_draw_list(db, scene);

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
                DrawKind::Terrain(tid) => self.update_terrain(db, scene, i, tid),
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
        if self.draws.tail_version != scene.instances_version() {
            self.build_instance_tail(db, scene);
        }
        if vp.static_flags == 0 && self.draws.tail_version != 0 {
            for i in self.draws.tail..self.draws.recs.len() {
                if ((vp.culling_mask >> (self.draws[i].layer & 31)) & 1) != 0 {
                    self.frame_draws.push(i);
                }
            }
        }
    }

    /// Makes the records of the scene's instance batches, without a game object (`go` 0). Batches of built-in
    /// opaque materials get one record per [`CHUNK_INSTANCES`] instances, bounded by them, with the instance data
    /// uploaded once per version: the passes cull the chunks and draw each batch's visible chunks as instance runs
    /// of its buffer. Alpha-blended batches (sorted back to front per instance) and custom shaders (drawn per record
    /// with the record's matrix) get one plain mesh record per instance, culled, sorted and shadowed like mesh
    /// renderers.
    fn build_instance_tail(&mut self, db: &mut AssetDatabase, scene: &Scene) {
        self.draws.version += 1;
        self.draws.drop_tail();
        let tail = self.draws.recs.len();
        let mut chunked = 0;
        for b in scene.instances() {
            let Some(mesh) = db.load_mesh(&b.mesh) else { continue };
            let Some(gpu) = self.gpu_mesh(&mesh) else { continue };
            let mat = db.load_material(&b.material);
            let cast = b.cast_shadows && !mat.as_ref().is_some_and(|m| m.blend_mode == 2);
            let per_instance = mat.as_ref().is_some_and(|m| m.blend_mode == 2 || Material::is_custom_shader(&m.shader));
            if !per_instance && !b.matrices.is_empty() {
                let mut chunk_bounds = std::mem::take(&mut self.draws.chunk_bounds);
                let buffer = self.instance_buffer(chunked, &b.matrices, &mesh.bounds, &mut chunk_bounds);
                let list = &mut self.draws;
                for (k, ws) in b.matrices.chunks(CHUNK_INSTANCES).enumerate() {
                    let bounds = chunk_bounds[k];
                    list.recs.push(Some(DrawRec {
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
            let list = &mut self.draws;
            for w in &b.matrices {
                let bounds = mesh_bounds(&mesh, w);
                list.recs.push(Some(DrawRec {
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
        self.draws.instance_buffers.truncate(chunked);
        self.draws.tail = tail;
        self.draws.tail_version = scene.instances_version();
    }

    /// Instance buffer `k` of the list holding the instance data of `matrices` (written for the next submission);
    /// `bounds` gets the world bounds of each chunk of instances of a mesh bounded by `mesh`.
    fn instance_buffer(&mut self, k: usize, matrices: &[Mat4], mesh: &Aabb, bounds: &mut Vec<Aabb>) -> wgpu::Buffer {
        let list = &mut self.draws;
        let size = (matrices.len() * std::mem::size_of::<InstanceData>()) as u64;
        let storage = if self.opengl { wgpu::BufferUsages::empty() } else { wgpu::BufferUsages::STORAGE };
        if list.instance_buffers.get(k).is_none_or(|b| b.size() < size) {
            let buffer = self.gpu.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("instances"),
                size: size.next_power_of_two(),
                usage: storage | wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            match list.instance_buffers.get_mut(k) {
                Some(b) => *b = buffer,
                None => list.instance_buffers.push(buffer),
            }
        }
        // Written chunk by chunk into the upload memory (no copy of the whole batch on the side).
        let stride = std::mem::size_of::<InstanceData>();
        let mut view = self.gpu.queue.write_buffer_with(&list.instance_buffers[k], 0, size.try_into().expect("size"));
        let data = &mut list.instance_scratch;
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
        list.instance_buffers[k].clone()
    }

    /// Makes `draws` the list of scene `uid`, keeping a few lists of other scenes rendered by this renderer.
    fn select_draw_list(&mut self, uid: u64) {
        self.gathers += 1;
        if self.draws.scene != uid {
            let current = match self.other_draws.iter().position(|l| l.scene == uid) {
                Some(i) => self.other_draws.swap_remove(i),
                None => DrawList { scene: uid, ..Default::default() },
            };
            let previous = std::mem::replace(&mut self.draws, current);
            if previous.scene != 0 {
                self.other_draws.push(previous);
            }
        }
        self.draws.last_used = self.gathers;
        let now = self.gathers;
        self.other_draws.retain(|l| now - l.last_used < OTHER_LIST_TTL);
        if self.other_draws.len() > OTHER_LISTS {
            self.other_draws.sort_by_key(|l| std::cmp::Reverse(l.last_used));
            self.other_draws.truncate(OTHER_LISTS);
        }
    }

    /// Brings `draws` up to date with the scene.
    fn update_draw_list(&mut self, db: &mut AssetDatabase, scene: &mut Scene) {
        scene.track_changes::<MeshRenderer>();
        scene.track_changes::<SkinnedMeshRenderer>();
        scene.track_changes::<Terrain>();
        scene.track_changes::<StructureChange>();
        scene.track_changes::<SubtreeChange>();
        scene.track_changes::<GameObject>();
        scene.track_changes::<Transform>();
        let since = self.draws.stamp;
        let mut rebuild = !self.draws.valid || self.draws.assets != db.resolve_epoch();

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
            self.apply_draw_changes(db, scene, touched);
            // Mostly free slots (many objects gone): pack the list again.
            rebuild = self.draws.free.len() > self.draws.order.len().max(1024);
        }

        if rebuild {
            self.rebuild_draw_list(db, scene);
        } else {
            // Edited objects (layer) and moved objects.
            let list = &mut self.draws;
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
            let place = |list: &mut DrawList, i: usize| {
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

        let list = &mut self.draws;
        list.valid = true;
        list.assets = db.resolve_epoch();
        // Changes made while gathering (terrain meshes) are the list's own.
        list.stamp = scene.change_stamp();
    }

    /// Makes the records of `touched` objects again: added for objects that now draw, dropped for those that no
    /// longer do (destroyed, deactivated, renderer removed or disabled).
    fn apply_draw_changes(&mut self, db: &mut AssetDatabase, scene: &mut Scene, mut touched: Vec<ObjectId>) {
        if touched.is_empty() {
            return;
        }
        self.draws.version += 1;
        touched.sort_unstable();
        touched.dedup();
        let (mut freed, mut added) = (Vec::new(), Vec::new());
        for go in touched {
            let rec = self.draw_rec(db, scene, go);
            let list = &mut self.draws;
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
        let list = &mut self.draws;
        if !freed.is_empty() {
            let recs = &list.recs;
            list.order.retain(|&i| recs[i as usize].is_some());
            list.free.extend(freed); // reusable from the next change on, once out of `order`
        }
        list.insert_ordered(added);
    }

    fn rebuild_draw_list(&mut self, db: &mut AssetDatabase, scene: &mut Scene) {
        self.draws.version += 1;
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
        self.draws.clear();
        for (seq, go) in objects {
            if let Some(r) = self.draw_rec(db, scene, go) {
                let i = self.draws.alloc(r, seq);
                self.draws.order.push(i as u32);
            }
        }
    }

    /// The record of `go`'s renderer (the first enabled of MeshRenderer, SkinnedMeshRenderer, Terrain), if it
    /// draws. Skinned records get their palette and bounds per frame ([`Renderer::pose_skinned`]).
    fn draw_rec(&mut self, db: &mut AssetDatabase, scene: &mut Scene, go: ObjectId) -> Option<DrawRec> {
        if !scene.active_in_hierarchy(go) {
            return None;
        }
        let (layer, slot) = scene.get(go).map(|g| (g.layer, g.transform_slot()))?;
        let enabled = |scene: &Scene, c: ObjectId| scene.component(c).is_some_and(|e| e.enabled);
        let mut block = None;
        let mut keywords = Vec::new();
        let mut bones = Vec::new();
        let (kind, mesh, mat, tint, cast, receive) = if let Some(mid) = scene.find_component::<MeshRenderer>(go)
            && enabled(scene, mid)
        {
            let mr = scene.get_as::<MeshRenderer>(mid).expect("found");
            if mr.property_block.as_object().is_some_and(|o| !o.is_empty()) {
                block = Some(mr.property_block.clone());
            }
            keywords = mr.keywords.clone();
            let mesh = db.load_mesh(&mr.mesh);
            (DrawKind::Mesh, mesh?, db.load_material(&mr.material), mr.tint, mr.cast_shadows, mr.receive_shadows)
        } else if let Some(sid) = scene.find_component::<SkinnedMeshRenderer>(go)
            && enabled(scene, sid)
        {
            let sm = scene.get_as::<SkinnedMeshRenderer>(sid).expect("found");
            // Bone references (`{"$ref": id}`), resolved once: an edit of the renderer makes the record again.
            let ref_id = |j: &Json| {
                let r = j.as_object()?.get("$ref")?;
                r.as_u64().map(|u| u as ObjectId).or_else(|| r.as_i64().map(|i| i as ObjectId))
            };
            bones = sm.bones.as_array().map_or_else(Vec::new, |a| a.iter().map(|b| ref_id(b).unwrap_or(0)).collect());
            let mesh = db.load_mesh(&sm.mesh)?;
            if mesh.bind_poses.is_empty() {
                return None;
            }
            let mat = db.load_material(&sm.material);
            (DrawKind::Skinned(sid), mesh, mat, sm.tint, sm.cast_shadows, sm.receive_shadows)
        } else if let Some(tid) = scene.find_component::<Terrain>(go)
            && enabled(scene, tid)
        {
            let terrain = scene.get_as_mut::<Terrain>(tid).expect("found");
            let mat_ref = terrain.material.clone();
            let mesh = db.terrain_mesh(tid, terrain);
            (DrawKind::Terrain(tid), mesh, db.load_material(&mat_ref), Color::WHITE, true, true)
        } else {
            return None;
        };
        let gpu = self.gpu_mesh(&mesh)?;
        let skinned = matches!(kind, DrawKind::Skinned(_));
        if skinned && gpu.skin_vb.is_none() {
            return None; // mesh without skin data cannot be deformed
        }
        let cast = cast && !mat.as_ref().is_some_and(|m| m.blend_mode == 2); // alpha-blended objects cast no shadows
        let (world, normal, bounds) = if skinned {
            (Mat4::IDENTITY, Mat4::IDENTITY, Aabb::default()) // vertices are skinned into world space
        } else {
            let world = scene.world_at_slot(slot);
            (world, scene.normal_at_slot(slot), mesh_bounds(&mesh, &world))
        };
        Some(DrawRec {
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

    /// Bone palette (pushed for this frame's passes) and bounds of skinned record `i` from the bone positions;
    /// false when it has no bones.
    fn pose_skinned(&mut self, scene: &Scene, i: usize, sid: ObjectId) -> bool {
        if scene.get_as::<SkinnedMeshRenderer>(sid).is_none() || self.draws[i].bones.is_empty() {
            return false;
        }
        let mut skin = std::mem::take(&mut self.palette);
        let r = &self.draws[i];
        let mesh = &r.mesh;
        let joints = mesh.bind_poses.len().min(256);
        skin.clear();
        skin.resize(joints, cb::mat(&Mat4::IDENTITY));
        // Joints the vertices reference past the skin's list read zero matrices.
        skin.resize(joints.max(r.gpu.skin_joints as usize), [0.0; 16]);
        let mut bounds = Aabb::default();
        for (i, &b) in r.bones.iter().take(joints).enumerate() {
            if b != 0 && scene.is_alive(b) {
                let w = scene.local_to_world(b);
                skin[i] = cb::mat(&(mesh.bind_poses[i] * w));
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
        // The shader declares 256 bones; only the ones the mesh uses are uploaded.
        let palette = self.uniforms.push_bound(&self.gpu.device, bytemuck::cast_slice(&skin), 256 * 64);
        self.palette = skin;
        self.draws.rec_mut(i).skin = Some(palette);
        self.draws.set_bounds(i, bounds);
        true
    }

    /// Mesh (rebuilt after height edits), world matrix and bounds of terrain record `i`.
    fn update_terrain(&mut self, db: &mut AssetDatabase, scene: &mut Scene, i: usize, tid: ObjectId) -> bool {
        let Some(terrain) = scene.get_as_mut::<Terrain>(tid) else { return false };
        let mesh = db.terrain_mesh(tid, terrain);
        if !Arc::ptr_eq(&mesh, &self.draws[i].mesh) {
            self.draws.version += 1;
            let Some(gpu) = self.gpu_mesh(&mesh) else { return false };
            let r = self.draws.rec_mut(i);
            r.mesh = mesh;
            r.gpu = gpu;
        }
        let r = self.draws.rec_mut(i);
        r.world = scene.world_at_slot(r.slot);
        r.normal = scene.normal_at_slot(r.slot);
        let b = mesh_bounds(&r.mesh, &r.world);
        self.draws.set_bounds(i, b);
        true
    }
}
