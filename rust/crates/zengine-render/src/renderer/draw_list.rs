//! The mesh renderers of a scene, kept across frames (see [`Renderer::gather_draws`]).
//!
//! Walking every GameObject each frame costs a handful of cache misses per object (object, components, assets,
//! transform), all on scattered heap memory. The list keeps what a draw needs in one contiguous vector instead:
//! it is rebuilt when the scene's structure, activation or loaded assets change, patched for the renderer
//! components and objects the scene logs as edited, and its world matrices are refreshed for the objects whose
//! transform changed.

use std::ops::Index;

use zengine_core::FastMap;
use zengine_scene::{GameObject, Transform};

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

/// Mesh, skinned mesh and terrain renderers of one scene, in object creation order ([`Scene::objects`]).
#[derive(Default)]
pub(super) struct DrawList {
    /// [`Scene::uid`] (0: none).
    scene: u64,
    valid: bool,
    structure: u64,
    active: u64,
    assets: u64,
    /// [`Scene::change_stamp`] the list is up to date with.
    stamp: u64,
    recs: Vec<DrawRec>,
    /// World bounds of `recs` as structure-of-arrays (culled four at a time).
    bounds: AabbSoa,
    /// Object -> index in `recs`.
    index: FastMap<ObjectId, usize>,
    /// Gather count of the last use (lists of other scenes are dropped when unused for a while).
    last_used: u64,
}

impl DrawList {
    /// World bounds of every record, by record index.
    pub(super) fn bounds(&self) -> &AabbSoa {
        &self.bounds
    }
    fn set_bounds(&mut self, i: usize, b: Aabb) {
        self.recs[i].bounds = b;
        self.bounds.set(i, &b);
    }
}

impl Index<usize> for DrawList {
    type Output = DrawRec;
    fn index(&self, i: usize) -> &DrawRec {
        &self.recs[i]
    }
}

/// Lists of other scenes (previews, thumbnails) kept at most, and for at most this many gathers unused.
const OTHER_LISTS: usize = 4;
const OTHER_LIST_TTL: u64 = 600;

fn mesh_bounds(mesh: &Mesh, world: &Mat4) -> Aabb {
    if mesh.bounds.is_valid() { mesh.bounds.transformed(world) } else { Aabb::default() }
}

/// Appends the owners of the components of type `T` edited after `since`; false when the log does not reach.
fn edited_owners<T: 'static>(scene: &Scene, since: u64, out: &mut Vec<ObjectId>) -> bool {
    let Some(changes) = scene.changes_since::<T>(since) else { return false };
    out.extend(changes.iter().filter_map(|&(_, c)| scene.component_owner(c)));
    true
}

impl Renderer {
    /// Fills `frame_draws` with this view's draws: indices into `draws`, the list of `scene`'s renderers.
    pub(super) fn gather_draws(&mut self, db: &mut AssetDatabase, scene: &mut Scene, vp: &ViewParams<'_>) {
        self.select_draw_list(scene.uid());
        self.update_draw_list(db, scene);

        self.frame_draws.clear();
        let hidden = vp.hidden.filter(|h| !h.is_empty());
        let lod_hidden = std::mem::take(&mut self.lod.hidden);
        let capturing = self.capture.capturing;
        for i in 0..self.draws.recs.len() {
            let r = &self.draws.recs[i];
            let (go, kind) = (r.go, r.kind);
            if ((vp.culling_mask >> (r.layer & 31)) & 1) == 0
                || hidden.is_some_and(|h| h.contains(&go))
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
            let r = &mut self.draws.recs[i];
            if capturing {
                r.name.clone_from(&scene.get(go).map_or_else(String::new, |g| g.name.clone()));
            } else if !r.name.is_empty() {
                r.name.clear();
            }
            self.frame_draws.push(i);
        }
        self.lod.hidden = lod_hidden;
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
        scene.track_changes::<GameObject>();
        scene.track_changes::<Transform>();
        let l = &self.draws;
        let since = l.stamp;
        let mut rebuild = !l.valid
            || l.structure != scene.structure_version()
            || l.active != scene.active_version()
            || l.assets != db.resolve_epoch();

        // Edited renderer components: their objects' records are made again.
        let mut edited = Vec::new();
        if !rebuild {
            rebuild = !edited_owners::<MeshRenderer>(scene, since, &mut edited)
                || !edited_owners::<SkinnedMeshRenderer>(scene, since, &mut edited)
                || !edited_owners::<Terrain>(scene, since, &mut edited);
        }
        if !rebuild {
            edited.sort_unstable();
            edited.dedup();
            for go in edited {
                let rec = self.draw_rec(db, scene, go);
                match (self.draws.index.get(&go).copied(), rec) {
                    (Some(i), Some(r)) => {
                        let b = r.bounds;
                        self.draws.recs[i] = r;
                        self.draws.set_bounds(i, b);
                    }
                    (None, None) => {}
                    _ => {
                        rebuild = true; // a draw appears or goes away
                        break;
                    }
                }
            }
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
                            list.recs[i].layer = scene.get(go).map_or(0, |g| g.layer);
                        }
                    }
                }
                None => {
                    for r in &mut list.recs {
                        r.layer = scene.get(r.go).map_or(0, |g| g.layer);
                    }
                }
            }
            let place = |list: &mut DrawList, i: usize| {
                let r = &mut list.recs[i];
                if r.kind == DrawKind::Mesh {
                    r.world = scene.world_at_slot(r.slot);
                    r.normal = scene.normal_at_slot(r.slot);
                    let b = mesh_bounds(&r.mesh, &r.world);
                    list.set_bounds(i, b);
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
                    (0..list.recs.len()).for_each(|i| place(list, i));
                }
            }
        }

        let list = &mut self.draws;
        list.valid = true;
        list.structure = scene.structure_version();
        list.active = scene.active_version();
        list.assets = db.resolve_epoch();
        // Changes made while gathering (terrain meshes) are the list's own.
        list.stamp = scene.change_stamp();
    }

    fn rebuild_draw_list(&mut self, db: &mut AssetDatabase, scene: &mut Scene) {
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
        self.draws.recs.clear();
        self.draws.bounds.clear();
        self.draws.index.clear();
        for (_, go) in objects {
            if let Some(r) = self.draw_rec(db, scene, go) {
                self.draws.index.insert(go, self.draws.recs.len());
                self.draws.bounds.push(&r.bounds);
                self.draws.recs.push(r);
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
            skin: None,
        })
    }

    /// Bone palette and bounds of skinned record `i` from the bone positions; false when it has no bones.
    fn pose_skinned(&mut self, scene: &Scene, i: usize, sid: ObjectId) -> bool {
        let Some(sm) = scene.get_as::<SkinnedMeshRenderer>(sid) else { return false };
        let bones = sm.bone_objects(scene);
        if bones.is_empty() {
            return false;
        }
        let r = &mut self.draws.recs[i];
        let mesh = &r.mesh;
        let joints = mesh.bind_poses.len().min(256);
        let mut skin = vec![cb::mat(&Mat4::IDENTITY); joints];
        let mut bounds = Aabb::default();
        for (i, bone) in bones.iter().take(joints).enumerate() {
            if let Some(b) = bone {
                let w = scene.local_to_world(*b);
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
        r.skin = Some(Arc::new(skin));
        self.draws.set_bounds(i, bounds);
        true
    }

    /// Mesh (rebuilt after height edits), world matrix and bounds of terrain record `i`.
    fn update_terrain(&mut self, db: &mut AssetDatabase, scene: &mut Scene, i: usize, tid: ObjectId) -> bool {
        let Some(terrain) = scene.get_as_mut::<Terrain>(tid) else { return false };
        let mesh = db.terrain_mesh(tid, terrain);
        if !Arc::ptr_eq(&mesh, &self.draws.recs[i].mesh) {
            let Some(gpu) = self.gpu_mesh(&mesh) else { return false };
            let r = &mut self.draws.recs[i];
            r.mesh = mesh;
            r.gpu = gpu;
        }
        let r = &mut self.draws.recs[i];
        r.world = scene.world_at_slot(r.slot);
        r.normal = scene.normal_at_slot(r.slot);
        let b = mesh_bounds(&r.mesh, &r.world);
        self.draws.set_bounds(i, b);
        true
    }
}
