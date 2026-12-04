//! The cloth simulations of a scene: one per enabled `Cloth` component, advanced with a fixed step.

use std::hash::{Hash, Hasher};
use std::sync::Arc;

use zengine_assets::{AssetDatabase, Texture};
use zengine_core::{FastMap, FastSet, ObjectId, log_warn};
use zengine_math::Vec3;
use zengine_scene::Scene;
use zengine_scene::components::{
    CLOTH_COLLIDE_NONE, CLOTH_MESH, CLOTH_TELEPORT_RESET, Cloth, SkinnedMeshRenderer, WindSource, WindZone,
};

use crate::collide::{self, Shape};
use crate::contact::{Contacts, Surface};
use crate::solver::{Attribute, Frame, Particles, Pose, Step, Topology};
use crate::{bones, mesh};

/// Most steps a frame takes; a longer frame slows the cloth down.
const MAX_STEPS: u32 = 4;

/// What a simulation reads its animated pose from and writes its result to.
pub(crate) trait Rig: Send {
    /// Whether what it was built from is still there and as it was.
    fn is_valid(&self, scene: &Scene) -> bool;
    /// Whether the assets it was built from have not been imported again.
    fn is_current(&self, _db: &mut AssetDatabase) -> bool {
        true
    }
    /// The animated pose of this frame. False when it cannot be read.
    fn read(&mut self, scene: &Scene, cloth: &Cloth, pose: &mut Pose) -> bool;
    /// Shows the simulated positions in place of the pose that was read.
    fn write(&mut self, scene: &mut Scene, cloth: &Cloth, pose: &Pose, positions: &[Vec3]);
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
    particles: Particles,
    /// False until the first update, which puts the particles on the pose.
    started: bool,
    // ---- the frame before
    pose: Pose,
    frame: Frame,
    colliders: Vec<Shape>,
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
            radius: cloth.radius * (1.0 + (cloth.radius_tip - 1.0) * depth),
            attribute,
        })
        .collect();
    ClothDebug { particles, links: topology.links.iter().map(|l| [l.a, l.b]).collect() }
}

/// A number that changes with the settings a rig is built from, and for mesh cloth with what the renderer draws.
fn setup_key(scene: &Scene, owner: ObjectId, c: &Cloth) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (owner, c.cloth_type, c.connection, c.renderer, &c.paint_map, &c.root_bones, &c.fixed_bones).hash(&mut h);
    for f in [c.tip_length, c.tip_axis.x, c.tip_axis.y, c.tip_axis.z, c.pin_height, c.reduction] {
        f.to_bits().hash(&mut h);
    }
    if c.cloth_type == CLOTH_MESH {
        let first = if c.renderer != 0 { c.renderer } else { owner };
        for object in std::iter::once(first).chain(c.additional_renderers.iter().copied()) {
            let alive = scene.is_alive(object);
            (object, alive).hash(&mut h);
            if alive && let Some(r) = scene.get_component::<SkinnedMeshRenderer>(object) {
                r.mesh.hash(&mut h);
                r.bone_objects(scene).hash(&mut h);
            }
        }
    }
    h.finish()
}

/// What the cloth simulates. An error says why there is nothing, empty when that needs no saying (no roots yet).
fn build_rig(db: &mut AssetDatabase, scene: &Scene, owner: ObjectId, cloth: &Cloth) -> Built {
    if cloth.cloth_type == CLOTH_MESH {
        let (rig, topology) = mesh::build(db, scene, owner, cloth)?;
        Ok((Box::new(rig), topology))
    } else {
        let (rig, topology) = bones::build(scene, cloth).ok_or_else(String::new)?;
        Ok((Box::new(rig), topology))
    }
}

/// A rig and what it is made of, or why there is none.
type Built = Result<(Box<dyn Rig>, Topology), String>;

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
        let key = setup_key(scene, owner, cloth);
        let paint = current_paint_map(db, cloth);
        let keep = self.built.as_ref().is_some_and(|(k, saved_paint, built)| {
            // Chains are cheap to build and follow every change of the hierarchy that way.
            *k == key
                && same_texture(saved_paint, &paint)
                && cloth.cloth_type == CLOTH_MESH
                && built.as_ref().map_or(true, |(rig, _)| rig.is_valid(scene) && rig.is_current(db))
        });
        if !keep {
            self.built = Some((key, paint, build_rig(db, scene, owner, cloth)));
        }
        let (_, _, built) = self.built.as_mut()?;
        let (rig, topology) = built.as_mut().ok()?;
        rig.read(scene, cloth, &mut self.pose).then(|| debug_of(cloth, topology, &self.pose.positions))
    }
}

/// [`Preview::show`] once.
pub fn preview(db: &mut AssetDatabase, scene: &Scene, component: ObjectId) -> Option<ClothDebug> {
    Preview::default().show(db, scene, component)
}

impl Instance {
    fn new(key: u64, owner: ObjectId, rig: Box<dyn Rig>, topology: Topology) -> Instance {
        Instance {
            key,
            owner,
            particles: Particles::new(topology.len()),
            rig,
            topology,
            started: false,
            pose: Pose::default(),
            frame: Frame::default(),
            colliders: Vec::new(),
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

    /// Gathers scene poses and colliders, handles reset/teleport/cull, and prepares the step parameters.
    #[allow(clippy::type_complexity)]
    fn prepare(
        &mut self,
        scene: &Scene,
        cloth: &Cloth,
        env: &Environment,
        dt: f32,
        listed: &[(ObjectId, &Instance)],
        update: u64,
    ) -> Option<(Frame, u32, u32, f32, f32)> {
        if !self.rig.read(scene, cloth, &mut self.next_pose) {
            return None;
        }
        let frame = Frame { position: scene.position(self.owner), rotation: scene.rotation(self.owner) };
        collide::gather(scene, &cloth.colliders, &mut self.next_colliders);
        let frequency = if cloth.frequency > 0.0 { cloth.frequency.clamp(30.0, 240.0) } else { 90.0 };
        let h = 1.0 / frequency;
        let culled = cloth.cull_distance > 0.0
            && env.camera.is_some_and(|cam| {
                let d = frame.position - cam;
                d.dot(d) > cloth.cull_distance * cloth.cull_distance
            });
        let paused = cloth.paused || culled;
        let leapt = self.started && self.frame.jumped(&frame, cloth.teleport_distance, cloth.teleport_angle);
        // A paused or culled cloth goes along with its object however far: nothing of its shape is up to the teleport mode.
        let teleported = leapt && !paused;
        if !self.started || cloth.commands.reset || (teleported && cloth.teleport_mode == CLOTH_TELEPORT_RESET) {
            self.particles.reset(&self.next_pose);
            self.jump_to(frame);
            self.remainder = 0.0;
            self.started = true;
            self.jumped = update;
        } else if teleported || paused {
            // An object that did not move leaves the shape untouched to the last bit.
            if self.frame != frame {
                let from = self.frame;
                self.particles.carry(&from, &frame);
            }
            self.jump_to(frame);
            if leapt {
                self.jumped = update;
            }
        }
        self.others.retain(|o| listed.iter().any(|&(id, _)| id == o.id));
        for &(id, other) in listed {
            if other.motion(update).is_none() {
                continue;
            }
            if !self.others.iter().any(|o| o.id == id) {
                self.others.push(Other { id, ..Other::default() });
            }
            if other.jumped == update
                && let Some(o) = self.others.iter_mut().find(|o| o.id == id)
            {
                o.followed = false;
            }
        }
        let ids: Vec<ObjectId> =
            listed.iter().filter(|(_, other)| other.motion(update).is_some()).map(|&(id, _)| id).collect();
        self.others.sort_by_key(|o| ids.iter().position(|&id| id == o.id).unwrap_or(usize::MAX));
        let dt = if dt.is_finite() && !paused { dt.max(0.0) } else { 0.0 };
        let total = self.remainder + dt;
        let wanted = (total / h + 1e-3).floor() as u32;
        let steps = if paused { 0 } else { wanted.min(MAX_STEPS) };
        Some((frame, steps, wanted, h, dt))
    }

    /// Runs XPBD substeps without touching [`Scene`] (safe to run concurrently across independent cloths).
    #[allow(clippy::too_many_arguments)]
    fn solve(
        &mut self,
        cloth: &Cloth,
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
        let wind = |p: Vec3| {
            if wind_sources.is_empty() { Vec3::ZERO } else { WindZone::wind_at(wind_sources, p, time) }
        };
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
            let surfaces: Vec<Surface> = self
                .others
                .iter()
                .zip(seen)
                .map(|(o, (_, topology))| Surface { now: &o.now, before: &o.before, base: &o.base, topology })
                .collect();
            self.particles.step(
                &self.topology,
                cloth,
                &Step {
                    dt: h,
                    base: &self.step_pose,
                    from: self.step_frame,
                    to,
                    colliders: &self.mid_colliders,
                    colliders_before: &self.step_colliders,
                    gravity,
                    wind: &wind,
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

    /// Writes solved particle positions back into the scene and rotates double-buffered frame state.
    fn finish(&mut self, scene: &mut Scene, cloth: &Cloth, frame: Frame, steps: u32) -> bool {
        self.rig.write(scene, cloth, &self.next_pose, &self.drawn);
        std::mem::swap(&mut self.pose, &mut self.next_pose);
        std::mem::swap(&mut self.colliders, &mut self.next_colliders);
        self.frame = frame;
        steps > 0
    }

    /// Advances by `dt` and writes the result, colliding with the cloths `listed`. True when it took a step, which
    /// applies velocity commands.
    fn advance(
        &mut self,
        scene: &mut Scene,
        cloth: &Cloth,
        env: &Environment,
        dt: f32,
        listed: &[(ObjectId, &Instance)],
        update: u64,
    ) -> bool {
        let Some((frame, steps, wanted, h, dt)) = self.prepare(scene, cloth, env, dt, listed, update) else {
            return false;
        };
        let seen: Vec<(Motion<'_>, &Topology)> =
            listed.iter().filter_map(|&(_, other)| Some((other.motion(update)?, &other.topology))).collect();
        self.solve(cloth, env.gravity, env.wind, env.time, &seen, frame, steps, wanted, h, dt);
        self.finish(scene, cloth, frame, steps)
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
    /// Cloths that had nothing to simulate, by the `(setup_key, paint_map)` they failed with: not tried again until
    /// one of those changes.
    failed: FastMap<ObjectId, (u64, Option<Arc<Texture>>)>,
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
        let mut list: Vec<(u32, ObjectId, ObjectId)> = Vec::new();
        for &id in scene.view::<Cloth>() {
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
                cloth: Cloth,
                instance: Instance,
                params: (Frame, u32, u32, f32, f32),
            }
            let mut jobs = Vec::with_capacity(independent.len());
            for (id, owner) in independent {
                let Some(cloth) = scene.get_as::<Cloth>(id).cloned() else { continue };
                let Some(mut instance) = self.acquire_instance(db, scene, id, owner, &cloth) else { continue };
                if let Some(params) = instance.prepare(scene, &cloth, env, dt, &[], self.updates) {
                    jobs.push(std::sync::Mutex::new(Job { id, cloth, instance, params }));
                } else {
                    instance.seen = self.updates;
                    self.instances.insert(id, instance);
                }
            }
            zengine_platform::JobSystem::get().parallel_for(jobs.len(), |i| {
                let mut g = jobs[i].lock().unwrap_or_else(|e| e.into_inner());
                let (frame, steps, wanted, h, dt) = g.params;
                let cloth = g.cloth.clone();
                g.instance.solve(&cloth, env.gravity, env.wind, env.time, &[], frame, steps, wanted, h, dt);
            });
            for slot in jobs {
                let mut job = slot.into_inner().unwrap_or_else(|e| e.into_inner());
                let (frame, steps, ..) = job.params;
                let stepped = job.instance.finish(scene, &job.cloth, frame, steps);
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

        for (id, owner) in dependent {
            let Some(cloth) = scene.get_as::<Cloth>(id).cloned() else { continue };
            let Some(mut instance) = self.acquire_instance(db, scene, id, owner, &cloth) else { continue };
            let others: Vec<(ObjectId, &Instance)> = listed[&id]
                .iter()
                .filter(|&other| running.contains(other))
                .filter_map(|&other| Some((other, self.instances.get(&other)?)))
                .collect();
            let stepped = instance.advance(scene, &cloth, env, dt, &others, self.updates);
            instance.seen = self.updates;
            if let Some(c) = scene.get_as_mut::<Cloth>(id) {
                c.commands.reset = false;
                if stepped {
                    c.commands = Default::default();
                }
            }
            self.instances.insert(id, instance);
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
        cloth: &Cloth,
    ) -> Option<Instance> {
        let key = setup_key(scene, owner, cloth);
        let paint = current_paint_map(db, cloth);
        let mut instance = self.instances.remove(&id);
        if let Some(i) = &mut instance
            && (i.key != key || !i.rig.is_valid(scene) || !i.rig.is_current(db))
        {
            i.rig.release(scene);
            instance = None;
        }
        if instance.is_none() && !self.failed.get(&id).is_some_and(|(k, p)| *k == key && same_texture(p, &paint)) {
            match build_rig(db, scene, owner, cloth) {
                Ok((rig, topology)) => {
                    self.failed.remove(&id);
                    instance = Some(Instance::new(key, owner, rig, topology));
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
