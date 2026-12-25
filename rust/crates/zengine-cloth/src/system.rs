//! The cloth simulations of a scene: one per enabled `Cloth` component, advanced with a fixed step.

use std::hash::{Hash, Hasher};
use std::sync::Arc;

use zengine_assets::{AssetDatabase, Texture};
use zengine_core::{FastMap, FastSet, ObjectId, log_warn};
use zengine_math::Vec3;
use zengine_scene::Scene;
use zengine_scene::components::{
    CLOTH_COLLIDE_NONE, CLOTH_MESH, CLOTH_TELEPORT_RESET, Cloth, MeshRenderer, SkinnedMeshRenderer, WindSource,
};

use crate::collide::{self, Shape};
use crate::contact::{Contacts, CoupledBody, Neighbours, Surface};
use crate::solver::{Attribute, Frame, Particles, Pose, SimCloth, Step, Topology};
use crate::volume::Volumes;
use crate::{bones, mesh};

/// Most steps a frame takes; a longer frame slows the cloth down.
const MAX_STEPS: u32 = 4;

/// What a simulation reads its animated pose from and writes its result to.
pub(crate) trait Rig: Send {
    /// Whether what it was built from is still there and as it was (`check_bones = false` skips re-parsing
    /// `SkinnedMeshRenderer::bones` when no external write touched skinned renderers since the last frame).
    fn is_valid(&self, scene: &Scene, check_bones: bool) -> bool;
    /// Whether the assets it was built from have not been imported again.
    fn is_current(&self, _db: &mut AssetDatabase) -> bool {
        true
    }
    /// Sequential phase of reading from `Scene` (palettes, world transforms, blend weights).
    fn gather_scene(&mut self, scene: &Scene, cloth: &SimCloth, pose: &mut Pose) -> bool;
    /// Parallelizable CPU phase that finishes computing `pose` without touching `Scene`.
    fn build_pose(&mut self, cloth: &SimCloth, pose: &mut Pose) -> bool;
    /// Convenience full read (`gather_scene` + `build_pose`).
    fn read(&mut self, scene: &Scene, cloth: &SimCloth, pose: &mut Pose) -> bool {
        self.gather_scene(scene, cloth, pose) && self.build_pose(cloth, pose)
    }
    /// Parallelizable CPU phase of `write` that computes deformer offsets / target bone rotations without touching `Scene`.
    fn compute_write(&mut self, cloth: &SimCloth, pose: &Pose, positions: &[Vec3]);
    /// Sequential phase of `write` that commits computed results into `Scene`.
    fn commit_write(&mut self, scene: &mut Scene, cloth: &SimCloth, pose: &Pose, positions: &[Vec3]);
    /// Before a frame's logic: gives back what `write` replaced of the pose it reads.
    fn restore(&mut self, scene: &mut Scene);
    /// The simulation ends: nothing of it stays in the scene.
    fn release(&mut self, scene: &mut Scene) {
        self.restore(scene);
    }
}

/// What the world does to every cloth this frame.
pub struct Environment<'a> {
    pub gravity: Vec3,
    pub wind: &'a [WindSource],
    /// Seconds since play began (wind pulses and turbulence).
    pub time: f32,
    /// Active camera position for [`Cloth::cull_distance`] (None disables distance culling).
    pub camera: Option<Vec3>,
}

struct Instance {
    /// [`setup_key`] of what it was built from.
    key: u64,
    owner: ObjectId,
    rig: Box<dyn Rig>,
    topology: Topology,
    /// Prebuilt adjacency table for contact filtering, reused across frames and clusters.
    neighbours: Neighbours,
    particles: Particles,
    /// False until the first update, which puts the particles on the pose.
    started: bool,
    // ---- the frame before
    pose: Pose,
    frame: Frame,
    colliders: Vec<Shape>,
    shape_ids: Vec<ObjectId>,
    next_shape_ids: Vec<ObjectId>,
    // ---- the last step
    step_frame: Frame,
    step_colliders: Vec<Shape>,
    /// Time since the last step.
    remainder: f32,
    // ---- scratch
    next_pose: Pose,
    step_pose: Pose,
    next_colliders: Vec<Shape>,
    mid_colliders: Vec<Shape>,
    /// What the last update drew, and the one before.
    drawn: Vec<Vec3>,
    drawn_before: Vec<Vec3>,
    contacts: Contacts,
    /// The cloths this one lists as colliders, as it sees them.
    others: Vec<Other>,
    /// Scratch buffer reused when ordering `others`.
    other_ids_scratch: Vec<ObjectId>,
    /// The update that last ran it.
    seen: u64,
    /// The update in which it last jumped to the pose (start, reset, teleport).
    jumped: u64,
}

/// Another cloth as the one that collides with it follows it through a frame's steps.
#[derive(Default)]
struct Other {
    id: ObjectId,
    /// Its particles at the end of the step being taken and at the end of the one before.
    now: Vec<Vec3>,
    before: Vec<Vec3>,
    /// Its animated pose at the end of the step being taken.
    base: Vec<Vec3>,
    /// Whether `before` holds a step.
    followed: bool,
}

/// Where a cloth's particles are at the start and the end of this frame, drawn and animated.
struct Motion<'a> {
    from: &'a [Vec3],
    to: &'a [Vec3],
    base_from: &'a [Vec3],
    base_to: &'a [Vec3],
}

impl Instance {
    /// This cloth's motion over frame `update` as another cloth sees it; None before it has drawn anything. A cloth
    /// that has not run yet this frame (two listing each other) or has just jumped is seen standing still.
    fn motion(&self, update: u64) -> Option<Motion<'_>> {
        let count = self.topology.len();
        if self.drawn.len() != count || self.pose.positions.len() != count {
            return None;
        }
        let moving = self.seen == update && self.jumped != update;
        let earlier = |list: &'_ [Vec3]| moving && list.len() == count;
        Some(Motion {
            from: if earlier(&self.drawn_before) { &self.drawn_before } else { &self.drawn },
            to: &self.drawn,
            // After a frame's end the buffer of the next pose holds the frame before.
            base_from: if earlier(&self.next_pose.positions) {
                &self.next_pose.positions
            } else {
                &self.pose.positions
            },
            base_to: &self.pose.positions,
        })
    }
}

/// A particle of a cloth, for gizmos and tools.
#[derive(Clone, Copy, Debug)]
pub struct DebugParticle {
    pub position: Vec3,
    pub radius: f32,
    pub attribute: Attribute,
}

/// What a cloth is made of right now.
#[derive(Clone, Debug, Default)]
pub struct ClothDebug {
    pub particles: Vec<DebugParticle>,
    /// Pairs of particles that keep their distance.
    pub links: Vec<[u32; 2]>,
}

fn debug_of(cloth: &Cloth, topology: &Topology, positions: &[Vec3]) -> ClothDebug {
    let particles = positions
        .iter()
        .zip(&topology.attributes)
        .zip(&topology.depths)
        .map(|((&position, &attribute), &depth)| DebugParticle {
            position,
            radius: cloth.radius * cloth.radius_curve.evaluate(depth, 1.0, cloth.radius_tip),
            attribute,
        })
        .collect();
    ClothDebug { particles, links: topology.links.iter().map(|l| [l.a, l.b]).collect() }
}

/// A number that changes with the settings a rig is built from, and for mesh cloth with what the renderer draws.
/// Uses `bones_hash_cache` (when provided) to avoid re-parsing `SkinnedMeshRenderer::bones` JSON every frame.
fn setup_key(scene: &Scene, owner: ObjectId, c: &Cloth, mut bones_cache: Option<&mut FastMap<ObjectId, u64>>) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (
        owner,
        c.cloth_type,
        c.connection,
        c.renderer,
        &c.paint_map,
        &c.paint_mask,
        c.resolve_rest_penetration,
        &c.root_bones,
        &c.fixed_bones,
    )
        .hash(&mut h);
    for f in [c.tip_length, c.tip_axis.x, c.tip_axis.y, c.tip_axis.z, c.pin_height, c.reduction] {
        f.to_bits().hash(&mut h);
    }
    if c.cloth_type == CLOTH_MESH {
        (c.volume_stiffness > 0.0).hash(&mut h);
        let first = if c.renderer != 0 { c.renderer } else { owner };
        for object in std::iter::once(first).chain(c.additional_renderers.iter().copied()) {
            let alive = scene.is_alive(object);
            (object, alive).hash(&mut h);
            if alive {
                if let Some(r) = scene.get_component::<SkinnedMeshRenderer>(object) {
                    (1u8, &r.mesh).hash(&mut h);
                    if let Some(cache) = bones_cache.as_deref_mut() {
                        let bh = *cache.entry(object).or_insert_with(|| {
                            let mut bh = std::collections::hash_map::DefaultHasher::new();
                            r.hash_bone_objects(scene, &mut bh);
                            bh.finish()
                        });
                        bh.hash(&mut h);
                    } else {
                        r.hash_bone_objects(scene, &mut h);
                    }
                } else if let Some(r) = scene.get_component::<MeshRenderer>(object) {
                    (2u8, &r.mesh).hash(&mut h);
                }
            }
        }
    }
    h.finish()
}

/// What the cloth simulates. An error says why there is nothing, empty when that needs no saying (no roots yet).
fn build_rig(db: &mut AssetDatabase, scene: &Scene, owner: ObjectId, cloth: &Cloth) -> Built {
    if cloth.cloth_type == CLOTH_MESH {
        let (rig, topology) = mesh::build(db, scene, owner, cloth)?;
        let volumes = if cloth.volume_stiffness > 0.0 { Volumes::new(&topology) } else { Volumes::default() };
        if !topology.attributes.contains(&Attribute::Fixed) && volumes.vertex_count() != topology.len() {
            return Err("unpinned soft bodies require closed, consistently wound mesh shells".into());
        }
        Ok((Box::new(rig), topology, volumes))
    } else {
        let (rig, topology) = bones::build(scene, cloth).ok_or_else(String::new)?;
        Ok((Box::new(rig), topology, Volumes::default()))
    }
}

/// A rig and what it is made of, or why there is none.
type Built = Result<(Box<dyn Rig>, Topology, Volumes), String>;

/// Current loaded paint map asset handle if this mesh cloth reads one.
fn current_paint_map(db: &mut AssetDatabase, cloth: &Cloth) -> Option<Arc<Texture>> {
    (!cloth.paint_map.is_empty() && cloth.cloth_type == CLOTH_MESH).then(|| db.load_texture(&cloth.paint_map)).flatten()
}

fn same_texture(a: &Option<Arc<Texture>>, b: &Option<Arc<Texture>>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(x), Some(y)) => Arc::ptr_eq(x, y),
        _ => false,
    }
}

/// What a cloth would simulate, in its current pose (gizmos in edit mode). It keeps what it built: for a large mesh
/// that takes tens of milliseconds, too long for every frame.
#[derive(Default)]
pub struct Preview {
    built: Option<(u64, Option<Arc<Texture>>, Built)>,
    pose: Pose,
}

impl Preview {
    /// The particles of cloth `component`; None when it has nothing to simulate.
    pub fn show(&mut self, db: &mut AssetDatabase, scene: &Scene, component: ObjectId) -> Option<ClothDebug> {
        let owner = scene.component_owner(component)?;
        let cloth = scene.get_as::<Cloth>(component)?;
        let key = setup_key(scene, owner, cloth, None);
        let paint = current_paint_map(db, cloth);
        let keep = self.built.as_ref().is_some_and(|(k, saved_paint, built)| {
            // Chains are cheap to build and follow every change of the hierarchy that way.
            *k == key
                && same_texture(saved_paint, &paint)
                && cloth.cloth_type == CLOTH_MESH
                && built.as_ref().map_or(true, |(rig, ..)| rig.is_valid(scene, true) && rig.is_current(db))
        });
        if !keep {
            self.built = Some((key, paint, build_rig(db, scene, owner, cloth)));
        }
        let (_, _, built) = self.built.as_mut()?;
        let (rig, topology, _) = built.as_mut().ok()?;
        let sim = SimCloth::from_cloth(cloth);
        rig.read(scene, &sim, &mut self.pose).then(|| debug_of(cloth, topology, &self.pose.positions))
    }
}

/// [`Preview::show`] once.
pub fn preview(db: &mut AssetDatabase, scene: &Scene, component: ObjectId) -> Option<ClothDebug> {
    Preview::default().show(db, scene, component)
}

impl Instance {
    fn new(key: u64, owner: ObjectId, rig: Box<dyn Rig>, topology: Topology, volumes: Volumes) -> Instance {
        let neighbours = Neighbours::of(&topology);
        Instance {
            key,
            owner,
            particles: Particles::new(topology.len(), volumes),
            rig,
            topology,
            neighbours,
            started: false,
            pose: Pose::default(),
            frame: Frame::default(),
            colliders: Vec::new(),
            shape_ids: Vec::new(),
            next_shape_ids: Vec::new(),
            step_frame: Frame::default(),
            step_colliders: Vec::new(),
            remainder: 0.0,
            next_pose: Pose::default(),
            step_pose: Pose::default(),
            next_colliders: Vec::new(),
            mid_colliders: Vec::new(),
            drawn: Vec::new(),
            drawn_before: Vec::new(),
            contacts: Contacts::default(),
            others: Vec::new(),
            other_ids_scratch: Vec::new(),
            seen: 0,
            jumped: 0,
        }
    }

    /// Takes this frame's pose as both ends of the motion: nothing moved on the way to it.
    fn jump_to(&mut self, frame: Frame) {
        self.pose.clone_from(&self.next_pose);
        self.frame = frame;
        self.colliders.clone_from(&self.next_colliders);
        self.step_frame = frame;
        self.step_colliders.clone_from(&self.next_colliders);
        for other in &mut self.others {
            other.followed = false;
        }
    }

    /// Sequential phase of `prepare`: reads bone palettes, frame, and colliders from `Scene`.
    fn gather_prepare(
        &mut self,
        scene: &Scene,
        cloth: &SimCloth,
        collider_ids: &[ObjectId],
        listed: &[(ObjectId, &Instance)],
        update: u64,
    ) -> Option<Frame> {
        if !self.rig.gather_scene(scene, cloth, &mut self.next_pose) {
            return None;
        }
        let frame = Frame { position: scene.position(self.owner), rotation: scene.rotation(self.owner) };
        self.next_shape_ids.clear();
        collide::gather(scene, collider_ids, &mut self.next_colliders, |id| self.next_shape_ids.push(id));
        if self.shape_ids != self.next_shape_ids {
            // A disabled, replaced or reordered collider must never sweep from another collider's old position.
            let remap = |shapes: &mut Vec<Shape>| {
                let old = std::mem::take(shapes);
                for (&id, &shape) in self.next_shape_ids.iter().zip(&self.next_colliders) {
                    let previous = self.shape_ids.iter().position(|&i| i == id).and_then(|i| old.get(i));
                    shapes.push(previous.copied().unwrap_or(shape));
                }
            };
            remap(&mut self.colliders);
            remap(&mut self.step_colliders);
            std::mem::swap(&mut self.shape_ids, &mut self.next_shape_ids);
        }
        self.others.retain(|o| listed.iter().any(|&(id, _)| id == o.id));
        self.other_ids_scratch.clear();
        for &(id, other) in listed {
            if other.motion(update).is_none() {
                continue;
            }
            self.other_ids_scratch.push(id);
            if !self.others.iter().any(|o| o.id == id) {
                self.others.push(Other { id, ..Other::default() });
            }
            if other.jumped == update
                && let Some(o) = self.others.iter_mut().find(|o| o.id == id)
            {
                o.followed = false;
            }
        }
        let ids = &self.other_ids_scratch;
        self.others.sort_by_key(|o| ids.iter().position(|&id| id == o.id).unwrap_or(usize::MAX));
        Some(frame)
    }

    /// Parallelizable CPU phase of `prepare`: builds the skinned pose and handles reset/teleport/cull/step count.
    fn finish_prepare(
        &mut self,
        cloth: &SimCloth,
        camera: Option<Vec3>,
        dt: f32,
        frame: Frame,
        update: u64,
    ) -> Option<(u32, u32, f32, f32)> {
        if !self.rig.build_pose(cloth, &mut self.next_pose) {
            return None;
        }
        let frequency = if cloth.frequency > 0.0 { cloth.frequency.clamp(30.0, 240.0) } else { 90.0 };
        let h = 1.0 / frequency;
        let culled = cloth.cull_distance > 0.0
            && camera.is_some_and(|cam| {
                let d = frame.position - cam;
                d.dot(d) > cloth.cull_distance * cloth.cull_distance
            });
        let paused = cloth.paused || culled;
        let leapt = self.started && self.frame.jumped(&frame, cloth.teleport_distance, cloth.teleport_angle);
        let teleported = leapt && !paused;
        if !self.started || cloth.commands.reset || (teleported && cloth.teleport_mode == CLOTH_TELEPORT_RESET) {
            self.particles.reset(&self.next_pose);
            self.jump_to(frame);
            self.remainder = 0.0;
            self.started = true;
            self.jumped = update;
        } else if teleported || paused {
            if self.frame != frame {
                let from = self.frame;
                self.particles.carry(&from, &frame);
            }
            self.jump_to(frame);
            if leapt {
                self.jumped = update;
            }
        }
        let dt = if dt.is_finite() && !paused { dt.max(0.0) } else { 0.0 };
        let total = self.remainder + dt;
        let wanted = (total / h + 1e-3).floor() as u32;
        let steps = if paused { 0 } else { wanted.min(MAX_STEPS) };
        Some((steps, wanted, h, dt))
    }

    /// Runs XPBD substeps without touching [`Scene`] (safe to run concurrently across independent cloths).
    #[allow(clippy::too_many_arguments)]
    fn solve(
        &mut self,
        id: ObjectId,
        cloth: &SimCloth,
        gravity: Vec3,
        wind_sources: &[WindSource],
        time: f32,
        seen: &[(Motion<'_>, &Topology)],
        frame: Frame,
        steps: u32,
        wanted: u32,
        h: f32,
        dt: f32,
    ) {
        let total = self.remainder + dt;
        for k in 1..=steps {
            let at = if wanted > steps {
                k as f32 / steps as f32
            } else {
                ((k as f32 * h - self.remainder) / dt.max(1e-6)).clamp(0.0, 1.0)
            };
            self.step_pose.between(&self.pose, &self.next_pose, at);
            let to = self.frame.between(&frame, at);
            self.mid_colliders.clear();
            self.mid_colliders.extend(
                self.next_colliders
                    .iter()
                    .enumerate()
                    .map(|(i, c)| Shape::between(self.colliders.get(i).unwrap_or(c), c, at)),
            );
            if k == 1 {
                self.particles.push(&self.topology, cloth.commands.add_velocity, cloth.commands.set_velocity);
            }
            for (other, (motion, _)) in self.others.iter_mut().zip(seen) {
                let mix = |out: &mut Vec<Vec3>, from: &[Vec3], to: &[Vec3]| {
                    out.clear();
                    out.extend(from.iter().zip(to).map(|(&a, &b)| a.lerp(b, at)));
                };
                mix(&mut other.now, motion.from, motion.to);
                mix(&mut other.base, motion.base_from, motion.base_to);
                if !other.followed || other.before.len() != other.now.len() {
                    other.before.clone_from(&other.now);
                    other.followed = true;
                }
            }
            let surfaces: Vec<Surface<'_>> = if seen.is_empty() {
                Vec::new()
            } else {
                self.others
                    .iter()
                    .zip(seen)
                    .map(|(o, (_, topology))| Surface { now: &o.now, before: &o.before, base: &o.base, topology })
                    .collect()
            };
            self.particles.step(
                &self.topology,
                id as u64,
                Some(&self.neighbours),
                cloth,
                &Step {
                    dt: h,
                    base: &self.step_pose,
                    from: self.step_frame,
                    to,
                    colliders: &self.mid_colliders,
                    colliders_before: &self.step_colliders,
                    gravity,
                    wind: wind_sources,
                    time,
                    surfaces: &surfaces,
                },
                &mut self.contacts,
            );
            drop(surfaces);
            for other in &mut self.others {
                std::mem::swap(&mut other.before, &mut other.now);
            }
            self.particles.finish_step(&self.step_pose);
            self.step_frame = to;
            std::mem::swap(&mut self.step_colliders, &mut self.mid_colliders);
        }
        let left = total - steps as f32 * h;
        self.remainder = if wanted > steps { left % h } else { left.max(0.0) };
        if !self.particles.is_finite() {
            self.particles.reset(&self.next_pose);
        }
        std::mem::swap(&mut self.drawn, &mut self.drawn_before);
        self.particles.blended(&self.next_pose, (self.remainder / h).clamp(0.0, 1.0), &mut self.drawn);
    }

    /// Parallelizable CPU phase of `finish`: computes deformer/bone write buffers without touching `Scene`.
    fn compute_finish(&mut self, cloth: &SimCloth) {
        self.rig.compute_write(cloth, &self.next_pose, &self.drawn);
    }

    /// Sequential phase of `finish`: commits deformer/bone results into `Scene` and swaps frame buffers.
    fn commit_finish(&mut self, scene: &mut Scene, cloth: &SimCloth, frame: Frame, steps: u32) -> bool {
        self.rig.commit_write(scene, cloth, &self.next_pose, &self.drawn);
        std::mem::swap(&mut self.pose, &mut self.next_pose);
        std::mem::swap(&mut self.colliders, &mut self.next_colliders);
        self.frame = frame;
        steps > 0
    }

    /// Advances by `dt` and writes the result, colliding with the cloths `listed`. True when it took a step, which
    /// applies velocity commands.
    #[allow(clippy::too_many_arguments)]
    fn advance(
        &mut self,
        id: ObjectId,
        scene: &mut Scene,
        cloth: &SimCloth,
        collider_ids: &[ObjectId],
        env: &Environment,
        dt: f32,
        listed: &[(ObjectId, &Instance)],
        update: u64,
    ) -> bool {
        let Some(frame) = self.gather_prepare(scene, cloth, collider_ids, listed, update) else {
            return false;
        };
        let Some((steps, wanted, h, dt)) = self.finish_prepare(cloth, env.camera, dt, frame, update) else {
            return false;
        };
        let seen: Vec<(Motion<'_>, &Topology)> =
            listed.iter().filter_map(|&(_, other)| Some((other.motion(update)?, &other.topology))).collect();
        self.solve(id, cloth, env.gravity, env.wind, env.time, &seen, frame, steps, wanted, h, dt);
        self.compute_finish(cloth);
        self.commit_finish(scene, cloth, frame, steps)
    }
}

/// The cloths on the objects `component`'s cloth lists as colliders (it collides with their surfaces).
fn listed_cloths(scene: &Scene, component: ObjectId) -> Vec<ObjectId> {
    let Some(cloth) = scene.get_as::<Cloth>(component) else { return Vec::new() };
    let mut out = Vec::new();
    if cloth.collision_mode == CLOTH_COLLIDE_NONE {
        return out;
    }
    for &go in &cloth.colliders {
        if go == 0 || !scene.is_alive(go) {
            continue;
        }
        for &c in scene.get(go).map_or(&[][..], |g| g.components()) {
            if c != component && scene.get_as::<Cloth>(c).is_some() && !out.contains(&c) {
                out.push(c);
            }
        }
    }
    out
}

/// `list` (height, component, owner) reordered so that every cloth comes after those it lists, keeping the order
/// otherwise; cloths that list each other keep it too, and one of them sees the other a frame late.
fn after_what_they_list(
    list: &[(u32, ObjectId, ObjectId)],
    listed: &FastMap<ObjectId, Vec<ObjectId>>,
) -> Vec<(ObjectId, ObjectId)> {
    fn visit(
        id: ObjectId,
        owners: &FastMap<ObjectId, ObjectId>,
        listed: &FastMap<ObjectId, Vec<ObjectId>>,
        seen: &mut FastSet<ObjectId>,
        out: &mut Vec<(ObjectId, ObjectId)>,
    ) {
        let Some(&owner) = owners.get(&id) else { return };
        if !seen.insert(id) {
            return;
        }
        for &other in listed.get(&id).into_iter().flatten() {
            visit(other, owners, listed, seen, out);
        }
        out.push((id, owner));
    }
    let owners = list.iter().map(|&(_, id, owner)| (id, owner)).collect();
    let (mut seen, mut out) = (FastSet::default(), Vec::with_capacity(list.len()));
    for &(_, id, _) in list {
        visit(id, &owners, listed, &mut seen, &mut out);
    }
    out
}

/// Levels of the hierarchy above an object.
fn height_of(scene: &Scene, mut go: ObjectId) -> u32 {
    let mut n = 0;
    while go != 0 && scene.is_alive(go) {
        go = scene.transform(go).parent().unwrap_or(0);
        n += 1;
    }
    n
}

#[derive(Default)]
pub struct ClothSystem {
    instances: FastMap<ObjectId, Instance>,
    /// Scratch contacts buffer reused when two-way coupled clusters solve together.
    cluster_contacts: Contacts,
    /// Reusable substep scratch for coupled clusters.
    cluster_step_targets: Vec<Frame>,
    /// Cloths that had nothing to simulate, by the `(setup_key, paint_map)` they failed with: not tried again until
    /// one of those changes.
    failed: FastMap<ObjectId, (u64, Option<Arc<Texture>>)>,
    /// Cached bone-list hashes per renderer object, invalidated only on external `SkinnedMeshRenderer` or structure edits.
    bones_hash_cache: FastMap<ObjectId, u64>,
    scene_uid: u64,
    last_struct_ver: u64,
    last_skmr_stamp: u64,
    skmr_dirty_any: bool,
    updates: u64,
}

impl ClothSystem {
    pub fn new() -> ClothSystem {
        ClothSystem::default()
    }

    /// Forgets every simulation without touching the scene (the scene is replaced or restored).
    pub fn clear(&mut self) {
        self.instances.clear();
        self.failed.clear();
        self.bones_hash_cache.clear();
        self.scene_uid = 0;
    }

    fn sync_bones_cache(&mut self, scene: &mut Scene) {
        let uid = scene.uid();
        if self.scene_uid != uid {
            scene.track_changes::<SkinnedMeshRenderer>();
            self.scene_uid = uid;
            self.bones_hash_cache.clear();
            self.last_struct_ver = scene.structure_version();
            self.last_skmr_stamp = scene.change_stamp();
            self.skmr_dirty_any = true;
            return;
        }
        let sv = scene.structure_version();
        if sv != self.last_struct_ver {
            self.bones_hash_cache.clear();
            self.last_struct_ver = sv;
            self.last_skmr_stamp = scene.change_stamp();
            self.skmr_dirty_any = true;
            return;
        }
        let since = self.last_skmr_stamp;
        self.last_skmr_stamp = scene.change_stamp();
        let Some(changes) = scene.changes_since::<SkinnedMeshRenderer>(since) else {
            self.bones_hash_cache.clear();
            self.skmr_dirty_any = true;
            return;
        };
        if changes.is_empty() {
            self.skmr_dirty_any = false;
            return;
        }
        self.skmr_dirty_any = true;
        for &(_, comp_id) in changes {
            if let Some(owner) = scene.component_owner(comp_id) {
                self.bones_hash_cache.remove(&owner);
            } else {
                self.bones_hash_cache.clear();
                break;
            }
        }
    }

    /// Gives bones back their own pose. Called before a frame's logic, so that scripts and animation work from it
    /// and the next update starts from what they leave.
    pub fn restore(&mut self, scene: &mut Scene) {
        for instance in self.instances.values_mut() {
            instance.rig.restore(scene);
        }
    }

    /// Advances every cloth by `dt` from the pose the frame's logic left and writes the results into the scene.
    pub fn update(&mut self, db: &mut AssetDatabase, scene: &mut Scene, env: &Environment, dt: f32) {
        self.updates += 1;
        self.sync_bones_cache(scene);
        let mut list: Vec<(u32, ObjectId, ObjectId)> = Vec::new();
        for &id in scene.view::<Cloth>().iter() {
            let Some(entry) = scene.component(id) else { continue };
            if !entry.enabled || !scene.active_in_hierarchy(entry.owner) {
                continue;
            }
            let Some(cloth) = entry.data.downcast_ref::<Cloth>() else { continue };
            // A cloth hanging from another's bones runs after it.
            let first = cloth.root_bones.iter().copied().find(|&r| r != 0 && scene.is_alive(r));
            list.push((height_of(scene, first.unwrap_or(entry.owner)), id, entry.owner));
        }
        list.sort_by_key(|&(height, ..)| height);
        let listed: FastMap<ObjectId, Vec<ObjectId>> =
            list.iter().map(|&(_, id, _)| (id, listed_cloths(scene, id))).collect();
        let list = after_what_they_list(&list, &listed);
        let running: FastSet<ObjectId> = list.iter().map(|&(id, _)| id).collect();
        let mut referenced_in_listed: FastSet<ObjectId> = FastSet::default();
        for deps in listed.values() {
            for &dep in deps {
                if running.contains(&dep) {
                    referenced_in_listed.insert(dep);
                }
            }
        }
        let mut owner_counts: FastMap<ObjectId, usize> = FastMap::default();
        let mut renderer_counts: FastMap<ObjectId, usize> = FastMap::default();
        for &(id, owner) in &list {
            *owner_counts.entry(owner).or_insert(0) += 1;
            if let Some(c) = scene.get_as::<Cloth>(id)
                && c.cloth_type == CLOTH_MESH
            {
                let r = if c.renderer != 0 { c.renderer } else { owner };
                *renderer_counts.entry(r).or_insert(0) += 1;
                for &extra in &c.additional_renderers {
                    *renderer_counts.entry(extra).or_insert(0) += 1;
                }
            }
        }
        let is_independent = |id: ObjectId, owner: ObjectId| -> bool {
            listed.get(&id).is_some_and(Vec::is_empty)
                && !referenced_in_listed.contains(&id)
                && owner_counts.get(&owner).copied().unwrap_or(0) == 1
                && scene.get_as::<Cloth>(id).is_none_or(|c| {
                    c.cloth_type != CLOTH_MESH
                        || (c.additional_renderers.is_empty()
                            && renderer_counts
                                .get(&(if c.renderer != 0 { c.renderer } else { owner }))
                                .copied()
                                .unwrap_or(0)
                                == 1)
                })
        };
        let mut independent = Vec::new();
        let mut dependent = Vec::new();
        for (id, owner) in list {
            if is_independent(id, owner) {
                independent.push((id, owner));
            } else {
                dependent.push((id, owner));
            }
        }
        if independent.len() < 2 || cfg!(target_os = "emscripten") {
            dependent.splice(0..0, independent);
        } else {
            struct Job {
                id: ObjectId,
                cloth: SimCloth,
                instance: Instance,
                frame: Frame,
                ran: bool,
                steps: u32,
            }
            let mut jobs = Vec::with_capacity(independent.len());
            for (id, owner) in independent {
                let Some(sim) = scene.get_as::<Cloth>(id).map(SimCloth::from_cloth) else { continue };
                let Some(mut instance) = self.acquire_instance(db, scene, id, owner) else { continue };
                let frame_opt = {
                    let colliders = scene.get_as::<Cloth>(id).map_or(&[][..], |c| c.colliders.as_slice());
                    instance.gather_prepare(scene, &sim, colliders, &[], self.updates)
                };
                if let Some(frame) = frame_opt {
                    jobs.push(Job { id, cloth: sim, instance, frame, ran: false, steps: 0 });
                } else {
                    instance.seen = self.updates;
                    self.instances.insert(id, instance);
                }
            }
            let updates = self.updates;
            // SAFETY: each worker accesses a distinct index `i` in `jobs[..jobs.len()]`.
            let jobs_ptr = jobs.as_mut_ptr() as usize;
            zengine_platform::JobSystem::get().parallel_for(jobs.len(), |i| {
                let job = unsafe { &mut *(jobs_ptr as *mut Job).add(i) };
                if let Some((steps, wanted, h, dt)) =
                    job.instance.finish_prepare(&job.cloth, env.camera, dt, job.frame, updates)
                {
                    job.instance.solve(
                        job.id,
                        &job.cloth,
                        env.gravity,
                        env.wind,
                        env.time,
                        &[],
                        job.frame,
                        steps,
                        wanted,
                        h,
                        dt,
                    );
                    job.instance.compute_finish(&job.cloth);
                    job.ran = true;
                    job.steps = steps;
                }
            });
            for mut job in jobs {
                let stepped =
                    if job.ran { job.instance.commit_finish(scene, &job.cloth, job.frame, job.steps) } else { false };
                job.instance.seen = self.updates;
                if let Some(c) = scene.get_as_mut::<Cloth>(job.id) {
                    c.commands.reset = false;
                    if stepped {
                        c.commands = Default::default();
                    }
                }
                self.instances.insert(job.id, job.instance);
            }
        }

        let mut processed: FastSet<ObjectId> = FastSet::default();
        for &(id, owner) in &dependent {
            if !processed.insert(id) {
                continue;
            }
            // Find connected component under symmetric mutual cloth listing (`a` lists `b` AND `b` lists `a`).
            let mut cluster_ids = vec![(id, owner)];
            let mut cursor = 0;
            while cursor < cluster_ids.len() {
                let cur = cluster_ids[cursor].0;
                cursor += 1;
                for &other in listed.get(&cur).into_iter().flatten() {
                    if running.contains(&other)
                        && listed.get(&other).is_some_and(|l| l.contains(&cur))
                        && !cluster_ids.iter().any(|&(k, _)| k == other)
                    {
                        let other_owner = dependent.iter().find(|&&(k, _)| k == other).map_or(0, |&(_, o)| o);
                        if other_owner != 0 {
                            processed.insert(other);
                            cluster_ids.push((other, other_owner));
                        }
                    }
                }
            }
            if cluster_ids.len() == 1 {
                let Some(sim) = scene.get_as::<Cloth>(id).map(SimCloth::from_cloth) else { continue };
                let Some(mut instance) = self.acquire_instance(db, scene, id, owner) else { continue };
                let collider_ids = scene.get_as::<Cloth>(id).map(|c| c.colliders.clone()).unwrap_or_default();
                let others: Vec<(ObjectId, &Instance)> = listed[&id]
                    .iter()
                    .filter(|&other| running.contains(other))
                    .filter_map(|&other| Some((other, self.instances.get(&other)?)))
                    .collect();
                let stepped = instance.advance(id, scene, &sim, &collider_ids, env, dt, &others, self.updates);
                instance.seen = self.updates;
                if let Some(c) = scene.get_as_mut::<Cloth>(id) {
                    c.commands.reset = false;
                    if stepped {
                        c.commands = Default::default();
                    }
                }
                self.instances.insert(id, instance);
            } else {
                self.advance_cluster(db, scene, &cluster_ids, &listed, &running, env, dt);
            }
        }
        // Cloths that were removed or disabled let go of what they drove.
        let updates = self.updates;
        self.instances.retain(|_, i| {
            let keep = i.seen == updates;
            if !keep {
                i.rig.release(scene);
            }
            keep
        });
        // Record stamp after our own `cloth_deformer` writes so they do not trigger bone re-parsing next frame.
        self.last_struct_ver = scene.structure_version();
        self.last_skmr_stamp = scene.change_stamp();
    }

    /// No simulation is running.
    pub fn is_empty(&self) -> bool {
        self.instances.is_empty()
    }

    fn acquire_instance(
        &mut self,
        db: &mut AssetDatabase,
        scene: &mut Scene,
        id: ObjectId,
        owner: ObjectId,
    ) -> Option<Instance> {
        let (key, paint) = {
            let cloth = scene.get_as::<Cloth>(id)?;
            let key = setup_key(scene, owner, cloth, Some(&mut self.bones_hash_cache));
            let paint = current_paint_map(db, cloth);
            (key, paint)
        };
        let mut instance = self.instances.remove(&id);
        let check_bones = self.skmr_dirty_any;
        if let Some(i) = &mut instance
            && (i.key != key || !i.rig.is_valid(scene, check_bones) || !i.rig.is_current(db))
        {
            i.rig.release(scene);
            instance = None;
        }
        if instance.is_none() && !self.failed.get(&id).is_some_and(|(k, p)| *k == key && same_texture(p, &paint)) {
            let cloth = scene.get_as::<Cloth>(id)?.clone();
            match build_rig(db, scene, owner, &cloth) {
                Ok((rig, topology, volumes)) => {
                    self.failed.remove(&id);
                    instance = Some(Instance::new(key, owner, rig, topology, volumes));
                }
                Err(why) => {
                    if !why.is_empty() {
                        let name = scene.get(owner).map(|g| g.name.clone()).unwrap_or_default();
                        log_warn!("Cloth on '{name}' does not run: {why}");
                    }
                    self.failed.insert(id, (key, paint));
                }
            }
        }
        instance
    }

    /// Advances a mutually-listed cluster of `>= 2` cloths in lockstep so cross-cloth collisions are two-way.
    #[allow(clippy::too_many_arguments)]
    fn advance_cluster(
        &mut self,
        db: &mut AssetDatabase,
        scene: &mut Scene,
        cluster_ids: &[(ObjectId, ObjectId)],
        listed: &FastMap<ObjectId, Vec<ObjectId>>,
        running: &FastSet<ObjectId>,
        env: &Environment,
        dt: f32,
    ) {
        let cluster_set: FastSet<ObjectId> = cluster_ids.iter().map(|&(id, _)| id).collect();
        // External (one-sided) cloths listed by any cluster member, indexed cleanly across the lockstep solve.
        let mut ext_ids: Vec<ObjectId> = Vec::new();
        for &(id, _) in cluster_ids {
            for &other in listed.get(&id).into_iter().flatten() {
                if !cluster_set.contains(&other)
                    && running.contains(&other)
                    && self.instances.get(&other).and_then(|i| i.motion(self.updates)).is_some()
                    && !ext_ids.contains(&other)
                {
                    ext_ids.push(other);
                }
            }
        }
        struct Member {
            id: ObjectId,
            cloth: SimCloth,
            instance: Instance,
            frame: Frame,
            dt: f32,
            m_wanted: u32,
            m_h: f32,
            ready: bool,
            peers: Vec<u32>,
            ext_peers: Vec<u32>,
        }
        let mut members: Vec<Member> = Vec::with_capacity(cluster_ids.len());
        for &(id, owner) in cluster_ids {
            let Some(sim) = scene.get_as::<Cloth>(id).map(SimCloth::from_cloth) else { continue };
            let Some(mut instance) = self.acquire_instance(db, scene, id, owner) else { continue };
            let ext_list: Vec<(ObjectId, &Instance)> =
                ext_ids.iter().filter_map(|&eid| Some((eid, self.instances.get(&eid)?))).collect();
            let frame_opt = {
                let colliders = scene.get_as::<Cloth>(id).map_or(&[][..], |c| c.colliders.as_slice());
                instance.gather_prepare(scene, &sim, colliders, &ext_list, self.updates)
            };
            if let Some(frame) = frame_opt {
                members.push(Member {
                    id,
                    cloth: sim,
                    instance,
                    frame,
                    dt: 0.0,
                    m_wanted: 0,
                    m_h: f32::MAX,
                    ready: false,
                    peers: Vec::new(),
                    ext_peers: Vec::new(),
                });
            } else {
                instance.seen = self.updates;
                self.instances.insert(id, instance);
            }
        }
        if members.is_empty() {
            return;
        }
        let updates = self.updates;
        let run_parallel = members.len() >= 2 && !cfg!(target_os = "emscripten");
        if run_parallel {
            let ptr = members.as_mut_ptr() as usize;
            zengine_platform::JobSystem::get().parallel_for(members.len(), |i| {
                let m = unsafe { &mut *(ptr as *mut Member).add(i) };
                if let Some((_, m_wanted, m_h, m_dt)) =
                    m.instance.finish_prepare(&m.cloth, env.camera, dt, m.frame, updates)
                {
                    m.dt = m_dt;
                    m.m_wanted = m_wanted;
                    m.m_h = m_h;
                    m.ready = true;
                }
            });
        } else {
            for m in &mut members {
                if let Some((_, m_wanted, m_h, m_dt)) =
                    m.instance.finish_prepare(&m.cloth, env.camera, dt, m.frame, updates)
                {
                    m.dt = m_dt;
                    m.m_wanted = m_wanted;
                    m.m_h = m_h;
                    m.ready = true;
                }
            }
        }
        // Return any member whose pose failed to build.
        let mut kept_members = Vec::with_capacity(members.len());
        for mut m in members {
            if m.ready {
                kept_members.push(m);
            } else {
                m.instance.seen = self.updates;
                self.instances.insert(m.id, m.instance);
            }
        }
        let mut members = kept_members;
        if members.is_empty() {
            return;
        }
        let mut h = f32::MAX;
        let mut wanted = 0u32;
        for m in &members {
            h = h.min(m.m_h);
            if m.dt > 0.0 {
                wanted = wanted.max(m.m_wanted);
            }
        }
        let steps = wanted.min(MAX_STEPS);
        for a in 0..members.len() {
            let id = members[a].id;
            for &other in listed.get(&id).into_iter().flatten() {
                if let Some(pos) = members.iter().position(|m| m.id == other) {
                    if pos != a {
                        members[a].peers.push(pos as u32);
                    }
                } else if let Some(epos) = ext_ids.iter().position(|&eid| eid == other) {
                    members[a].ext_peers.push(epos as u32);
                }
            }
        }
        let mut ext_states: Vec<Other> = ext_ids
            .iter()
            .map(|&eid| {
                let mut o = members
                    .iter()
                    .find_map(|m| m.instance.others.iter().find(|o| o.id == eid))
                    .map(|old| Other {
                        id: old.id,
                        now: old.now.clone(),
                        before: old.before.clone(),
                        base: old.base.clone(),
                        followed: old.followed,
                    })
                    .unwrap_or_else(|| Other { id: eid, ..Other::default() });
                if self.instances.get(&eid).is_some_and(|i| i.jumped == self.updates) {
                    o.followed = false;
                }
                o
            })
            .collect();

        let run_parallel = members.len() >= 2 && !cfg!(target_os = "emscripten");
        let mut step_targets = std::mem::take(&mut self.cluster_step_targets);
        step_targets.resize(members.len(), Frame::default());
        let contact_iters = members.iter().map(|m| m.cloth.contact_iterations.clamp(1, 12) as usize).max().unwrap_or(3);
        let contact_relax = members.iter().map(|m| m.cloth.contact_relaxation.clamp(0.1, 1.0)).fold(1.0f32, f32::min);

        for k in 1..=steps {
            let at = if wanted > steps {
                k as f32 / steps as f32
            } else {
                let max_rem = members.iter().map(|m| m.instance.remainder).fold(0.0f32, f32::max);
                let max_dt = members.iter().map(|m| m.dt).fold(0.0f32, f32::max);
                ((k as f32 * h - max_rem) / max_dt.max(1e-6)).clamp(0.0, 1.0)
            };
            let mix = |out: &mut Vec<Vec3>, from: &[Vec3], to: &[Vec3]| {
                out.clear();
                out.extend(from.iter().zip(to).map(|(&a, &b)| a.lerp(b, at)));
            };
            for (o, &eid) in ext_states.iter_mut().zip(&ext_ids) {
                if let Some(ext) = self.instances.get(&eid)
                    && let Some(motion) = ext.motion(updates)
                {
                    mix(&mut o.now, motion.from, motion.to);
                    mix(&mut o.base, motion.base_from, motion.base_to);
                    if !o.followed || o.before.len() != o.now.len() {
                        o.before.clone_from(&o.now);
                        o.followed = true;
                    }
                }
            }
            if run_parallel {
                let m_ptr = members.as_mut_ptr() as usize;
                let t_ptr = step_targets.as_mut_ptr() as usize;
                zengine_platform::JobSystem::get().parallel_for(members.len(), |i| {
                    let m = unsafe { &mut *(m_ptr as *mut Member).add(i) };
                    let target = unsafe { &mut *(t_ptr as *mut Frame).add(i) };
                    let inst = &mut m.instance;
                    inst.step_pose.between(&inst.pose, &inst.next_pose, at);
                    let to = inst.frame.between(&m.frame, at);
                    inst.mid_colliders.clear();
                    inst.mid_colliders.extend(
                        inst.next_colliders
                            .iter()
                            .enumerate()
                            .map(|(ci, c)| Shape::between(inst.colliders.get(ci).unwrap_or(c), c, at)),
                    );
                    if k == 1 {
                        inst.particles.push(
                            &inst.topology,
                            m.cloth.commands.add_velocity,
                            m.cloth.commands.set_velocity,
                        );
                    }
                    *target = to;
                    let step = Step {
                        dt: h,
                        base: &inst.step_pose,
                        from: inst.step_frame,
                        to,
                        colliders: &inst.mid_colliders,
                        colliders_before: &inst.step_colliders,
                        gravity: env.gravity,
                        wind: env.wind,
                        time: env.time,
                        surfaces: &[],
                    };
                    inst.particles.step_pre_contacts(&inst.topology, &m.cloth, &step);
                });
            } else {
                for (m, target) in members.iter_mut().zip(step_targets.iter_mut()) {
                    let inst = &mut m.instance;
                    inst.step_pose.between(&inst.pose, &inst.next_pose, at);
                    let to = inst.frame.between(&m.frame, at);
                    inst.mid_colliders.clear();
                    inst.mid_colliders.extend(
                        inst.next_colliders
                            .iter()
                            .enumerate()
                            .map(|(ci, c)| Shape::between(inst.colliders.get(ci).unwrap_or(c), c, at)),
                    );
                    if k == 1 {
                        inst.particles.push(
                            &inst.topology,
                            m.cloth.commands.add_velocity,
                            m.cloth.commands.set_velocity,
                        );
                    }
                    *target = to;
                    let step = Step {
                        dt: h,
                        base: &inst.step_pose,
                        from: inst.step_frame,
                        to,
                        colliders: &inst.mid_colliders,
                        colliders_before: &inst.step_colliders,
                        gravity: env.gravity,
                        wind: env.wind,
                        time: env.time,
                        surfaces: &[],
                    };
                    inst.particles.step_pre_contacts(&inst.topology, &m.cloth, &step);
                }
            }
            let ext_surfaces: Vec<Surface<'_>> = if ext_ids.is_empty() {
                Vec::new()
            } else {
                ext_ids
                    .iter()
                    .enumerate()
                    .filter_map(|(ei, &eid)| {
                        let ext = self.instances.get(&eid)?;
                        let o = &ext_states[ei];
                        Some(Surface { now: &o.now, before: &o.before, base: &o.base, topology: &ext.topology })
                    })
                    .collect()
            };
            {
                let mut coupled: Vec<CoupledBody<'_>> = members
                    .iter_mut()
                    .map(|m| CoupledBody {
                        particles: &mut m.instance.particles,
                        topology: &m.instance.topology,
                        cache_id: m.id as u64,
                        neighbours: Some(&m.instance.neighbours),
                        base: &m.instance.step_pose.positions,
                        thickness: m.cloth.thickness,
                        self_collision: m.cloth.self_collision,
                        resolve_rest: m.cloth.resolve_rest_penetration,
                        peers: &m.peers,
                        external_peers: &m.ext_peers,
                    })
                    .collect();
                self.cluster_contacts.solve_coupled_tuned(&mut coupled, &ext_surfaces, h, contact_iters, contact_relax);
            }
            drop(ext_surfaces);
            for o in &mut ext_states {
                std::mem::swap(&mut o.before, &mut o.now);
            }
            if run_parallel {
                let m_ptr = members.as_mut_ptr() as usize;
                let t_ref = &step_targets;
                zengine_platform::JobSystem::get().parallel_for(members.len(), |i| {
                    let m = unsafe { &mut *(m_ptr as *mut Member).add(i) };
                    let to = t_ref[i];
                    let inst = &mut m.instance;
                    let step = Step {
                        dt: h,
                        base: &inst.step_pose,
                        from: inst.step_frame,
                        to,
                        colliders: &inst.mid_colliders,
                        colliders_before: &inst.step_colliders,
                        gravity: env.gravity,
                        wind: env.wind,
                        time: env.time,
                        surfaces: &[],
                    };
                    inst.particles.step_post_contacts(&inst.topology, &m.cloth, &step);
                    inst.particles.finish_step(&inst.step_pose);
                    inst.step_frame = to;
                    std::mem::swap(&mut inst.step_colliders, &mut inst.mid_colliders);
                });
            } else {
                for (m, &to) in members.iter_mut().zip(&step_targets) {
                    let inst = &mut m.instance;
                    let step = Step {
                        dt: h,
                        base: &inst.step_pose,
                        from: inst.step_frame,
                        to,
                        colliders: &inst.mid_colliders,
                        colliders_before: &inst.step_colliders,
                        gravity: env.gravity,
                        wind: env.wind,
                        time: env.time,
                        surfaces: &[],
                    };
                    inst.particles.step_post_contacts(&inst.topology, &m.cloth, &step);
                    inst.particles.finish_step(&inst.step_pose);
                    inst.step_frame = to;
                    std::mem::swap(&mut inst.step_colliders, &mut inst.mid_colliders);
                }
            }
        }
        self.cluster_step_targets = step_targets;
        if let Some(first) = members.first_mut() {
            first.instance.others = ext_states;
        }
        if run_parallel {
            let m_ptr = members.as_mut_ptr() as usize;
            zengine_platform::JobSystem::get().parallel_for(members.len(), |i| {
                let m = unsafe { &mut *(m_ptr as *mut Member).add(i) };
                let total = m.instance.remainder + m.dt;
                let left = total - steps as f32 * h;
                m.instance.remainder = if wanted > steps { left % h } else { left.max(0.0) };
                if !m.instance.particles.is_finite() {
                    m.instance.particles.reset(&m.instance.next_pose);
                }
                std::mem::swap(&mut m.instance.drawn, &mut m.instance.drawn_before);
                m.instance.particles.blended(
                    &m.instance.next_pose,
                    (m.instance.remainder / h).clamp(0.0, 1.0),
                    &mut m.instance.drawn,
                );
                m.instance.compute_finish(&m.cloth);
            });
        } else {
            for m in &mut members {
                let total = m.instance.remainder + m.dt;
                let left = total - steps as f32 * h;
                m.instance.remainder = if wanted > steps { left % h } else { left.max(0.0) };
                if !m.instance.particles.is_finite() {
                    m.instance.particles.reset(&m.instance.next_pose);
                }
                std::mem::swap(&mut m.instance.drawn, &mut m.instance.drawn_before);
                m.instance.particles.blended(
                    &m.instance.next_pose,
                    (m.instance.remainder / h).clamp(0.0, 1.0),
                    &mut m.instance.drawn,
                );
                m.instance.compute_finish(&m.cloth);
            }
        }
        for mut m in members {
            let stepped = m.instance.commit_finish(scene, &m.cloth, m.frame, steps);
            m.instance.seen = self.updates;
            if let Some(c) = scene.get_as_mut::<Cloth>(m.id) {
                c.commands.reset = false;
                if stepped {
                    c.commands = Default::default();
                }
            }
            self.instances.insert(m.id, m.instance);
        }
    }

    /// How many particles a running cloth has (0: not running).
    pub fn particle_count(&self, component: ObjectId) -> usize {
        self.instances.get(&component).map_or(0, |i| i.topology.len())
    }

    /// The particles of a running cloth in its last update, in world space: where the animated pose had them and
    /// where the simulation drew them (before `blend_weight`). None until it has run.
    pub fn positions(&self, component: ObjectId) -> Option<(&[Vec3], &[Vec3])> {
        let instance = self.instances.get(&component)?;
        let (posed, drawn) = (&instance.pose.positions, &instance.drawn);
        (posed.len() == drawn.len()).then_some((posed.as_slice(), drawn.as_slice()))
    }

    /// The particles of a running cloth as it was drawn last (gizmos).
    pub fn debug(&self, scene: &Scene, component: ObjectId) -> Option<ClothDebug> {
        let instance = self.instances.get(&component)?;
        let cloth = scene.get_as::<Cloth>(component)?;
        Some(debug_of(cloth, &instance.topology, &instance.drawn))
    }
}
