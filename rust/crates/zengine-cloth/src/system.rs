//! The cloth simulations of a scene: one per enabled `Cloth` component, advanced with a fixed step.

use std::hash::{Hash, Hasher};

use zengine_assets::AssetDatabase;
use zengine_core::{FastMap, ObjectId, log_warn};
use zengine_math::Vec3;
use zengine_scene::Scene;
use zengine_scene::components::{CLOTH_MESH, CLOTH_TELEPORT_RESET, Cloth, SkinnedMeshRenderer, WindSource, WindZone};

use crate::collide::{self, Shape};
use crate::solver::{Attribute, Frame, Particles, Pose, Step, Topology};
use crate::{bones, mesh};

/// Most steps a frame takes; a longer frame slows the cloth down.
const MAX_STEPS: u32 = 4;

/// What a simulation reads its animated pose from and writes its result to.
pub(crate) trait Rig {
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
    /// What the last update drew.
    drawn: Vec<Vec3>,
    /// The update that last ran it.
    seen: u64,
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
        let object = if c.renderer != 0 { c.renderer } else { owner };
        if scene.is_alive(object)
            && let Some(r) = scene.get_component::<SkinnedMeshRenderer>(object)
        {
            r.mesh.hash(&mut h);
            r.bone_objects(scene).hash(&mut h);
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

/// What a cloth would simulate, in its current pose (gizmos in edit mode). It keeps what it built: for a large mesh
/// that takes tens of milliseconds, too long for every frame.
#[derive(Default)]
pub struct Preview {
    built: Option<(u64, Built)>,
    pose: Pose,
}

impl Preview {
    /// The particles of cloth `component`; None when it has nothing to simulate.
    pub fn show(&mut self, db: &mut AssetDatabase, scene: &Scene, component: ObjectId) -> Option<ClothDebug> {
        let owner = scene.component_owner(component)?;
        let cloth = scene.get_as::<Cloth>(component)?;
        let key = setup_key(scene, owner, cloth);
        let keep = self.built.as_ref().is_some_and(|(k, built)| {
            // Chains are cheap to build and follow every change of the hierarchy that way.
            *k == key
                && cloth.cloth_type == CLOTH_MESH
                && built.as_ref().map_or(true, |(rig, _)| rig.is_valid(scene) && rig.is_current(db))
        });
        if !keep {
            self.built = Some((key, build_rig(db, scene, owner, cloth)));
        }
        let (_, built) = self.built.as_mut()?;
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
            seen: 0,
        }
    }

    /// Takes this frame's pose as both ends of the motion: nothing moved on the way to it.
    fn jump_to(&mut self, frame: Frame) {
        self.pose.clone_from(&self.next_pose);
        self.frame = frame;
        self.colliders.clone_from(&self.next_colliders);
        self.step_frame = frame;
        self.step_colliders.clone_from(&self.next_colliders);
    }

    /// Advances by `dt` and writes the result. True when it took a step, which applies velocity commands.
    fn advance(&mut self, scene: &mut Scene, cloth: &Cloth, env: &Environment, dt: f32) -> bool {
        if !self.rig.read(scene, cloth, &mut self.next_pose) {
            return false;
        }
        let frame = Frame { position: scene.position(self.owner), rotation: scene.rotation(self.owner) };
        collide::gather(scene, &cloth.colliders, &mut self.next_colliders);
        let frequency = if cloth.frequency > 0.0 { cloth.frequency.clamp(30.0, 240.0) } else { 90.0 };
        let h = 1.0 / frequency;
        let jumped = self.started && self.frame.jumped(&frame, cloth.teleport_distance, cloth.teleport_angle);
        if !self.started || cloth.commands.reset || (jumped && cloth.teleport_mode == CLOTH_TELEPORT_RESET) {
            self.particles.reset(&self.next_pose);
            self.jump_to(frame);
            self.remainder = 0.0;
            self.started = true;
        } else if jumped {
            let from = self.frame;
            self.particles.carry(&from, &frame);
            self.jump_to(frame);
        }
        let dt = if dt.is_finite() { dt.max(0.0) } else { 0.0 };
        let total = self.remainder + dt;
        let wanted = (total / h + 1e-3).floor() as u32;
        let steps = wanted.min(MAX_STEPS);
        let wind = |p: Vec3| {
            if env.wind.is_empty() { Vec3::ZERO } else { WindZone::wind_at(env.wind, p, env.time) }
        };
        for k in 1..=steps {
            // Where in this frame the step ends.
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
                    gravity: env.gravity,
                    wind: &wind,
                },
            );
            self.particles.finish_step(&self.step_pose);
            self.step_frame = to;
            std::mem::swap(&mut self.step_colliders, &mut self.mid_colliders);
        }
        let left = total - steps as f32 * h;
        self.remainder = if wanted > steps { left % h } else { left.max(0.0) };
        if !self.particles.is_finite() {
            self.particles.reset(&self.next_pose);
        }
        self.particles.blended(&self.next_pose, (self.remainder / h).clamp(0.0, 1.0), &mut self.drawn);
        self.rig.write(scene, cloth, &self.next_pose, &self.drawn);
        std::mem::swap(&mut self.pose, &mut self.next_pose);
        std::mem::swap(&mut self.colliders, &mut self.next_colliders);
        self.frame = frame;
        steps > 0
    }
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
    /// Cloths that had nothing to simulate, by the [`setup_key`] they failed with: not tried again until it changes.
    failed: FastMap<ObjectId, u64>,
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
        for (_, id, owner) in list {
            let Some(cloth) = scene.get_as::<Cloth>(id).cloned() else { continue };
            let key = setup_key(scene, owner, &cloth);
            let mut instance = self.instances.remove(&id);
            if let Some(i) = &mut instance
                && (i.key != key || !i.rig.is_valid(scene))
            {
                i.rig.release(scene);
                instance = None;
            }
            if instance.is_none() && self.failed.get(&id) != Some(&key) {
                match build_rig(db, scene, owner, &cloth) {
                    Ok((rig, topology)) => {
                        self.failed.remove(&id);
                        instance = Some(Instance::new(key, owner, rig, topology));
                    }
                    Err(why) => {
                        if !why.is_empty() {
                            let name = scene.get(owner).map(|g| g.name.clone()).unwrap_or_default();
                            log_warn!("Cloth on '{name}' does not run: {why}");
                        }
                        self.failed.insert(id, key);
                    }
                }
            }
            let Some(mut instance) = instance else { continue };
            let stepped = instance.advance(scene, &cloth, env, dt);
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

    /// How many particles a running cloth has (0: not running).
    pub fn particle_count(&self, component: ObjectId) -> usize {
        self.instances.get(&component).map_or(0, |i| i.topology.len())
    }

    /// The particles of a running cloth as it was drawn last (gizmos).
    pub fn debug(&self, scene: &Scene, component: ObjectId) -> Option<ClothDebug> {
        let instance = self.instances.get(&component)?;
        let cloth = scene.get_as::<Cloth>(component)?;
        Some(debug_of(cloth, &instance.topology, &instance.drawn))
    }
}
