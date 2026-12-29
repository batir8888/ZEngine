//! The particle solver: position based dynamics with a fixed step, every particle held to the animated pose it
//! was built from by its constraints.

use zengine_math::{Quat, Vec3};
use zengine_scene::components::{
    CLOTH_COLLIDE_EDGE, CLOTH_COLLIDE_NONE, CLOTH_SPRING, Cloth, ClothCommands, DepthCurve, WindSource, WindZone,
};

use crate::collide::{Contact, Shape, Sweep};
use crate::contact::{Contacts, Neighbours, Pass, Surface};
use crate::math::{Spring, angle_between, angle_of, finite, from_to, part_of, per_step, spring_step, turn_toward};
use crate::parallel::Plan;
use crate::volume::Volumes;

/// Lightweight snapshot of the simulation parameters of a [`Cloth`] component, omitting large setup-only arrays
/// such as `paint_mask`, `root_bones`, `fixed_bones`, `additional_renderers`, `colliders`, and `paint_map`.
#[derive(Clone, Debug)]
pub(crate) struct SimCloth {
    pub cloth_type: i32,
    pub blend_weight: f32,
    pub frequency: f32,
    pub cull_distance: f32,
    pub paused: bool,
    pub bend_stiffness: f32,
    pub volume_stiffness: f32,
    pub backstop_radius: f32,
    pub backstop_distance: f32,
    pub gravity: f32,
    pub damping: f32,
    pub stiffness: f32,
    pub lateral_stiffness: f32,
    pub restoration: f32,
    pub restoration_tip: f32,
    pub restoration_damping: f32,
    pub angle_limit: f32,
    pub tether_stretch: f32,
    pub tether_compression: f32,
    pub max_distance: f32,
    pub spring_stiffness: f32,
    pub spring_limit: f32,
    pub spring_normal_ratio: f32,
    pub spring_axis: Vec3,
    pub collision_mode: i32,
    pub radius: f32,
    pub radius_tip: f32,
    pub friction: f32,
    pub self_collision: bool,
    pub thickness: f32,
    pub inertia: f32,
    pub depth_inertia: f32,
    pub movement_speed_limit: f32,
    pub rotation_speed_limit: f32,
    pub particle_speed_limit: f32,
    pub teleport_distance: f32,
    pub teleport_angle: f32,
    pub teleport_mode: i32,
    pub wind: f32,
    pub resolve_rest_penetration: bool,
    pub contact_iterations: i32,
    pub contact_relaxation: f32,
    pub restoration_curve: DepthCurve,
    pub radius_curve: DepthCurve,
    pub damping_curve: DepthCurve,
    pub inertia_curve: DepthCurve,
    pub max_distance_curve: DepthCurve,
    pub commands: ClothCommands,
}

impl SimCloth {
    pub(crate) fn from_cloth(c: &Cloth) -> Self {
        Self {
            cloth_type: c.cloth_type,
            blend_weight: c.blend_weight,
            frequency: c.frequency,
            cull_distance: c.cull_distance,
            paused: c.paused,
            bend_stiffness: c.bend_stiffness,
            volume_stiffness: c.volume_stiffness,
            backstop_radius: c.backstop_radius,
            backstop_distance: c.backstop_distance,
            gravity: c.gravity,
            damping: c.damping,
            stiffness: c.stiffness,
            lateral_stiffness: c.lateral_stiffness,
            restoration: c.restoration,
            restoration_tip: c.restoration_tip,
            restoration_damping: c.restoration_damping,
            angle_limit: c.angle_limit,
            tether_stretch: c.tether_stretch,
            tether_compression: c.tether_compression,
            max_distance: c.max_distance,
            spring_stiffness: c.spring_stiffness,
            spring_limit: c.spring_limit,
            spring_normal_ratio: c.spring_normal_ratio,
            spring_axis: c.spring_axis,
            collision_mode: c.collision_mode,
            radius: c.radius,
            radius_tip: c.radius_tip,
            friction: c.friction,
            self_collision: c.self_collision,
            thickness: c.thickness,
            inertia: c.inertia,
            depth_inertia: c.depth_inertia,
            movement_speed_limit: c.movement_speed_limit,
            rotation_speed_limit: c.rotation_speed_limit,
            particle_speed_limit: c.particle_speed_limit,
            teleport_distance: c.teleport_distance,
            teleport_angle: c.teleport_angle,
            teleport_mode: c.teleport_mode,
            wind: c.wind,
            resolve_rest_penetration: c.resolve_rest_penetration,
            contact_iterations: c.contact_iterations,
            contact_relaxation: c.contact_relaxation,
            restoration_curve: c.restoration_curve.clone(),
            radius_curve: c.radius_curve.clone(),
            damping_curve: c.damping_curve.clone(),
            inertia_curve: c.inertia_curve.clone(),
            max_distance_curve: c.max_distance_curve.clone(),
            commands: c.commands,
        }
    }
}

fn curve_hash(c: &DepthCurve) -> u64 {
    let mut h = 0xcbf29ce484222325u64;
    for &(x, y) in &c.keys {
        h ^= x.to_bits() as u64;
        h = h.wrapping_mul(0x100000001b3);
        h ^= y.to_bits() as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h ^ (c.keys.len() as u64)
}

/// No particle (a root's parent, a free particle's anchor).
pub const NONE: u32 = u32::MAX;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Attribute {
    /// Stays at its animated position.
    Fixed,
    /// Simulated.
    Move,
    /// Simulated and pulled to its animated position by a spring.
    Spring,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LinkKind {
    /// Along a chain, or an edge of a mesh: keeps `stiffness`.
    Structural,
    /// Between chains and across their quads: keeps `lateral_stiffness`.
    Lateral,
}

/// Two particles that keep their animated distance.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Link {
    pub a: u32,
    pub b: u32,
    pub kind: LinkKind,
}

/// Two triangles that share an edge, kept at the angle they have in the mesh: the corners off the edge, the edge,
/// and that angle.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Bend {
    pub corners: [u32; 4],
    pub rest: f32,
}

/// What the particles are and how they are tied, built once from the bones or the mesh. A parent comes before its
/// children.
#[derive(Clone, Debug, Default)]
pub struct Topology {
    pub attributes: Vec<Attribute>,
    /// The particle each one bends against ([`NONE`]: none).
    pub parents: Vec<u32>,
    /// The ancestor each one is tethered to ([`NONE`]: none).
    pub anchors: Vec<u32>,
    /// 0 at the roots, 1 at the farthest tips.
    pub depths: Vec<f32>,
    pub links: Vec<Link>,
    /// Segments that collide in edge mode.
    pub edges: Vec<[u32; 2]>,
    pub bends: Vec<Bend>,
    /// The surface the particles span: a mesh's triangles or the quads between tied chains (loose chains have none).
    pub triangles: Vec<[u32; 3]>,
}

impl Topology {
    pub fn len(&self) -> usize {
        self.attributes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.attributes.is_empty()
    }

    /// How easily constraints move a particle: those near the roots are heavier, so tips follow roots; a spring
    /// particle is heavy against its chain, which hangs from it.
    pub(crate) fn inverse_mass(&self, i: usize) -> f32 {
        match self.attributes[i] {
            Attribute::Fixed => 0.0,
            Attribute::Spring => 0.25,
            Attribute::Move => 1.0 / (1.0 + 2.0 * (1.0 - self.depths[i])),
        }
    }
}

/// The animated pose the particles follow at one instant, world space.
#[derive(Clone, Debug, Default)]
pub struct Pose {
    pub positions: Vec<Vec3>,
    /// Surface normals (mesh cloth; empty for bones).
    pub normals: Vec<Vec3>,
    /// The spring axis of spring particles, zero for the others (empty without springs).
    pub axes: Vec<Vec3>,
}

impl Pose {
    /// Sets this pose to the one the share `t` of the way from `from` to `to`.
    pub(crate) fn between(&mut self, from: &Pose, to: &Pose, t: f32) {
        let mix = |out: &mut Vec<Vec3>, a: &[Vec3], b: &[Vec3]| {
            out.clear();
            out.extend(a.iter().zip(b).map(|(&a, &b)| a.lerp(b, t)));
        };
        mix(&mut self.positions, &from.positions, &to.positions);
        mix(&mut self.normals, &from.normals, &to.normals);
        mix(&mut self.axes, &from.axes, &to.axes);
    }
}

/// Where the cloth's own object is: its motion is what inertia feels.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Frame {
    pub position: Vec3,
    pub rotation: Quat,
}

impl Frame {
    pub(crate) fn between(&self, to: &Frame, t: f32) -> Frame {
        Frame { position: self.position.lerp(to.position, t), rotation: Quat::slerp(self.rotation, to.rotation, t) }
    }

    /// The motion from this frame to `to`: the translation and the rotation.
    fn motion_to(&self, to: &Frame) -> (Vec3, Quat) {
        (to.position - self.position, (to.rotation * self.rotation.inverse()).normalized())
    }

    /// Whether the object jumped on the way to `to`: farther than `distance` or turned more than `angle` degrees
    /// (a limit of 0 never trips).
    pub(crate) fn jumped(&self, to: &Frame, distance: f32, angle: f32) -> bool {
        let (moved, turned) = self.motion_to(to);
        (distance > 0.0 && moved.length() > distance) || (angle > 0.0 && angle_of(turned).to_degrees() > angle)
    }
}

/// What one step reads besides the settings.
pub(crate) struct Step<'a> {
    pub dt: f32,
    /// The animated pose at the end of the step.
    pub base: &'a Pose,
    /// The object at the start and at the end of the step.
    pub from: Frame,
    pub to: Frame,
    /// The colliders at the end of the step and at its start (their motion drags particles by friction).
    pub colliders: &'a [Shape],
    pub colliders_before: &'a [Shape],
    pub gravity: Vec3,
    pub wind: &'a [WindSource],
    pub time: f32,
    /// The cloths listed as colliders.
    pub surfaces: &'a [Surface<'a>],
}

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Touch {
    pub(crate) normal: Vec3,
    velocity: Vec3,
    count: u32,
}

/// The state of a simulation.
#[derive(Clone, Debug, Default)]
pub(crate) struct Particles {
    pub positions: Vec<Vec3>,
    pub velocities: Vec<Vec3>,
    /// Offsets from the animated pose after the step before the last one and after the last one: what is drawn is
    /// between them.
    earlier: Vec<Vec3>,
    offsets: Vec<Vec3>,
    // ---- scratch of a step
    /// Where the particles were when the step began: contacts keep them on the side they were then.
    pub start: Vec<Vec3>,
    /// Last contact iteration that displaced each particle, reset per substep.
    pub(crate) contact_pass: Vec<u8>,
    /// How far the object's own motion carried each particle in this step.
    pub carried: Vec<Vec3>,
    /// Where each particle would be had it not moved: velocities come from the difference.
    pub old: Vec<Vec3>,
    /// Per particle: how far its segment turned from the animated pose.
    turns: Vec<Quat>,
    /// Length of the chain from the root, in the pose of the step.
    lengths: Vec<f32>,
    touches: Vec<Touch>,
    // ---- cached per-topology and per-step tables
    pub(crate) inv_masses: Vec<f32>,
    /// Precomputed `(wa, wb, 1.0 / (wa + wb))` per link (0 inv_sum for fixed pairs).
    link_weights: Vec<(f32, f32, f32)>,
    /// Rest lengths of links computed once per substep and reused across both `distances()` passes.
    link_rest_lens: Vec<f32>,
    stretch_plan: Plan<2>,
    bend_plan: Plan<4>,
    #[cfg(target_arch = "x86_64")]
    moving_runs: Vec<std::ops::Range<usize>>,
    /// Cached per-particle collision radii (`radius * radius_curve(depth)`).
    radii: Vec<f32>,
    radii_key: (u32, u32, u64),
    max_radius: f32,
    outcodes: Vec<u8>,
    /// Cached per-particle velocity retention factor `1 - per_step(0.2 * d, h)` (avoids `powf` in `integrate`).
    damping_keep: Vec<f32>,
    damping_key: (u32, u32, u64),
    volumes: Volumes,
    wind_normals: Vec<Vec3>,
}

impl Particles {
    pub(crate) fn new(count: usize, volumes: Volumes) -> Particles {
        let zero = vec![Vec3::ZERO; count];
        Particles {
            positions: zero.clone(),
            velocities: zero.clone(),
            earlier: zero.clone(),
            offsets: zero.clone(),
            start: zero.clone(),
            contact_pass: vec![0; count],
            carried: zero.clone(),
            old: zero,
            turns: vec![Quat::IDENTITY; count],
            lengths: vec![0.0; count],
            touches: vec![Touch::default(); count],
            inv_masses: Vec::new(),
            link_weights: Vec::new(),
            link_rest_lens: Vec::new(),
            stretch_plan: Plan::default(),
            bend_plan: Plan::default(),
            #[cfg(target_arch = "x86_64")]
            moving_runs: Vec::new(),
            radii: Vec::new(),
            radii_key: (u32::MAX, u32::MAX, u64::MAX),
            max_radius: 0.0,
            outcodes: Vec::new(),
            damping_keep: Vec::new(),
            damping_key: (u32::MAX, u32::MAX, u64::MAX),
            volumes,
            wind_normals: Vec::new(),
        }
    }

    fn ensure_topo_cache(&mut self, topology: &Topology) {
        if self.inv_masses.len() != topology.len() {
            self.stretch_plan = Plan::build(topology.len(), topology.links.len(), 768, |i| {
                let link = topology.links[i];
                [link.a, link.b]
            });
            self.bend_plan = Plan::build(topology.len(), topology.bends.len(), 256, |i| topology.bends[i].corners);
            #[cfg(target_arch = "x86_64")]
            {
                self.moving_runs.clear();
                let mut start = 0;
                for (i, &attr) in topology.attributes.iter().enumerate() {
                    if attr == Attribute::Fixed {
                        if start < i {
                            self.moving_runs.push(start..i);
                        }
                        start = i + 1;
                    }
                }
                if start < topology.len() {
                    self.moving_runs.push(start..topology.len());
                }
            }
            self.inv_masses.clear();
            self.inv_masses.extend((0..topology.len()).map(|i| topology.inverse_mass(i)));
        }
        if self.link_weights.len() != topology.links.len() {
            self.link_weights.clear();
            self.link_weights.reserve(topology.links.len());
            for link in &topology.links {
                let wa = self.inv_masses[link.a as usize];
                let wb = self.inv_masses[link.b as usize];
                let sum = wa + wb;
                self.link_weights.push((wa, wb, if sum > 0.0 { 1.0 / sum } else { 0.0 }));
            }
        }
    }

    fn ensure_radii(&mut self, topology: &Topology, s: &SimCloth) {
        let key = (s.radius.to_bits(), s.radius_tip.to_bits(), curve_hash(&s.radius_curve));
        if self.radii.len() == topology.len() && self.radii_key == key {
            return;
        }
        self.radii.clear();
        self.radii.reserve(topology.len());
        let mut max_r = 0.0f32;
        for &d in &topology.depths {
            let r = (s.radius * s.radius_curve.evaluate(d, 1.0, s.radius_tip)).max(0.0);
            max_r = max_r.max(r);
            self.radii.push(r);
        }
        self.max_radius = max_r;
        self.radii_key = key;
    }

    fn ensure_damping_keep(&mut self, topology: &Topology, s: &SimCloth, h: f32) {
        if s.damping_curve.is_empty() {
            return;
        }
        let key = (s.damping.to_bits(), h.to_bits(), curve_hash(&s.damping_curve));
        if self.damping_keep.len() == topology.len() && self.damping_key == key {
            return;
        }
        let base_damp = s.damping.clamp(0.0, 1.0);
        self.damping_keep.clear();
        self.damping_keep.reserve(topology.len());
        for &depth in &topology.depths {
            let d = (base_damp * s.damping_curve.evaluate(depth, 1.0, 1.0)).clamp(0.0, 1.0);
            self.damping_keep.push(1.0 - per_step(0.2 * d, h));
        }
        self.damping_key = key;
    }

    /// Puts every particle on the animated pose, at rest.
    pub(crate) fn reset(&mut self, base: &Pose) {
        self.positions.copy_from_slice(&base.positions);
        self.velocities.fill(Vec3::ZERO);
        self.earlier.fill(Vec3::ZERO);
        self.offsets.fill(Vec3::ZERO);
    }

    /// Carries the cloth and its motion along with the object (a teleport that keeps the shape).
    pub(crate) fn carry(&mut self, from: &Frame, to: &Frame) {
        let (_, turn) = from.motion_to(to);
        for p in &mut self.positions {
            *p = to.position + turn.rotate(*p - from.position);
        }
        for list in [&mut self.velocities, &mut self.earlier, &mut self.offsets] {
            for v in list {
                *v = turn.rotate(*v);
            }
        }
    }

    /// Applies a script's velocity changes to the moving particles.
    pub(crate) fn push(&mut self, topology: &Topology, add: Vec3, set: Option<Vec3>) {
        for (i, v) in self.velocities.iter_mut().enumerate() {
            if topology.attributes[i] == Attribute::Fixed {
                continue;
            }
            if let Some(set) = set {
                *v = set;
            }
            let share = if topology.attributes[i] == Attribute::Spring { 1.0 } else { topology.depths[i] };
            *v += add * share;
        }
    }

    pub(crate) fn step(
        &mut self,
        topology: &Topology,
        cache_id: u64,
        neighbours: Option<&Neighbours>,
        s: &SimCloth,
        step: &Step,
        contacts: &mut Contacts,
    ) {
        self.step_pre_contacts(topology, s, step);
        if s.thickness > 0.0 && (s.self_collision || !step.surfaces.is_empty()) {
            let pass = Pass {
                topology,
                cache_id,
                neighbours,
                base: &step.base.positions,
                surfaces: step.surfaces,
                itself: s.self_collision,
                thickness: s.thickness,
                resolve_rest: s.resolve_rest_penetration,
                iterations: s.contact_iterations.clamp(1, 12) as usize,
                relaxation: s.contact_relaxation,
                dt: step.dt,
            };
            contacts.solve(self, &pass);
        }
        self.step_post_contacts(topology, s, step);
    }

    /// Integrates external forces and internal structural/bending constraints before cloth-vs-cloth contacts.
    pub(crate) fn step_pre_contacts(&mut self, topology: &Topology, s: &SimCloth, step: &Step) {
        let h = step.dt;
        self.ensure_topo_cache(topology);
        self.start.copy_from_slice(&self.positions);
        self.carried.fill(Vec3::ZERO);
        self.carry_inertia(topology, s, step);
        self.integrate(topology, s, step);
        self.chain_lengths(topology, &step.base.positions);
        self.tether(topology, s, &step.base.positions);
        self.compute_link_rest_lens(topology, &step.base.positions);
        self.distances(topology, s, h);
        self.angles(topology, s, &step.base.positions, h);
        self.bending(topology, s, h);
        self.touches.fill(Touch::default());
        if s.collision_mode != CLOTH_COLLIDE_NONE && !step.colliders.is_empty() {
            self.collisions(topology, s, step);
        }
    }

    /// Finishes distance/limit constraints, final collider push-out and velocities after cloth-vs-cloth contacts.
    pub(crate) fn step_post_contacts(&mut self, topology: &Topology, s: &SimCloth, step: &Step) {
        let h = step.dt;
        self.distances(topology, s, h);
        self.spring_limit(topology, s, step.base);
        self.enforce_limits(topology, s, step);
        if !self.volumes.is_empty() {
            // Measure compression with travel limits and obstacles in place, then
            // recheck them after the shell expands.
            self.volumes.solve(
                &mut self.positions,
                &step.base.positions,
                &self.inv_masses,
                &self.touches,
                per_step(s.volume_stiffness, h),
            );
            self.enforce_limits(topology, s, step);
        }
        let gravity_mag = if s.cloth_type == CLOTH_SPRING { 0.0 } else { (step.gravity * s.gravity).length() };
        self.finish_velocities(topology, s, h, gravity_mag);
    }

    fn enforce_limits(&mut self, topology: &Topology, s: &SimCloth, step: &Step) {
        self.motion_limit(topology, s, step.base);
        if s.collision_mode != CLOTH_COLLIDE_NONE && !step.colliders.is_empty() {
            self.collisions(topology, s, step);
        }
    }

    /// Moves part of the object's own motion into the particles: with full inertia they stay where they were and the
    /// constraints drag them, with none they ride along.
    fn carry_inertia(&mut self, topology: &Topology, s: &SimCloth, step: &Step) {
        let (moved, turned) = step.from.motion_to(&step.to);
        let angle = angle_of(turned);
        if moved.dot(moved) < 1e-14 && angle < 1e-6 {
            return;
        }
        // What is faster than the limits is carried rigidly.
        let over = |amount: f32, limit: f32| {
            if limit > 0.0 && amount > limit * step.dt { 1.0 - limit * step.dt / amount } else { 0.0 }
        };
        let over_move = over(moved.length(), s.movement_speed_limit);
        let over_turn = over(angle, s.rotation_speed_limit.to_radians());
        for i in 0..self.positions.len() {
            if topology.attributes[i] == Attribute::Fixed {
                continue;
            }
            let near = 1.0 - topology.depths[i];
            let depth_factor = if s.inertia_curve.is_empty() {
                1.0 - s.depth_inertia * near * near
            } else {
                s.inertia_curve.evaluate(topology.depths[i], 1.0 - s.depth_inertia, 1.0)
            };
            let inertia = (s.inertia * depth_factor).clamp(0.0, 1.0);
            let ride_move = 1.0 - inertia * (1.0 - over_move);
            let ride_turn = part_of(turned, 1.0 - inertia * (1.0 - over_turn));
            let p = self.positions[i] - step.from.position;
            let before = self.positions[i];
            self.positions[i] = step.from.position + ride_turn.rotate(p) + moved * ride_move;
            self.carried[i] = self.positions[i] - before;
            self.velocities[i] = ride_turn.rotate(self.velocities[i]);
        }
    }

    fn integrate(&mut self, topology: &Topology, s: &SimCloth, step: &Step) {
        let h = step.dt;
        let base_damp = s.damping.clamp(0.0, 1.0);
        let scalar_keep = 1.0 - per_step(0.2 * base_damp, h);
        let has_damping_curve = !s.damping_curve.is_empty();
        if has_damping_curve {
            self.ensure_damping_keep(topology, s, h);
        }
        // Spring bones rest on their animated pose: gravity is already part of it.
        let gravity = if s.cloth_type == CLOTH_SPRING { Vec3::ZERO } else { step.gravity * s.gravity };
        let spring = (s.cloth_type == CLOTH_SPRING && s.spring_stiffness > 0.0)
            .then(|| Spring::new(s.spring_stiffness, base_damp * s.damping_curve.evaluate(0.0, 1.0, 1.0), h));
        let windy = s.wind != 0.0 && !step.wind.is_empty();
        #[cfg(target_arch = "x86_64")]
        if !windy && !has_damping_curve && spring.is_none() && topology.len() >= 32 {
            let mut first = 0;
            for run in &self.moving_runs {
                let fixed = first..run.start;
                self.positions[fixed.clone()].copy_from_slice(&step.base.positions[fixed.clone()]);
                self.old[fixed.clone()].copy_from_slice(&step.base.positions[fixed.clone()]);
                self.velocities[fixed].fill(Vec3::ZERO);
                crate::simd::integrate(
                    &mut self.positions[run.clone()],
                    &self.velocities[run.clone()],
                    &mut self.old[run.clone()],
                    scalar_keep,
                    gravity * h,
                    h,
                );
                first = run.end;
            }
            self.positions[first..].copy_from_slice(&step.base.positions[first..]);
            self.old[first..].copy_from_slice(&step.base.positions[first..]);
            self.velocities[first..].fill(Vec3::ZERO);
            return;
        }
        let pressure = windy && !topology.triangles.is_empty();
        if pressure {
            crate::mesh::surface_normals(&topology.triangles, &self.positions, &mut self.wind_normals);
        }
        for i in 0..self.positions.len() {
            if topology.attributes[i] == Attribute::Fixed {
                self.positions[i] = step.base.positions[i];
                self.old[i] = step.base.positions[i];
                self.velocities[i] = Vec3::ZERO;
                continue;
            }
            let mut impulse = gravity * h;
            if windy {
                let mut wind = WindZone::wind_at(step.wind, self.positions[i], step.time);
                if pressure {
                    // WindZone supplies acceleration. Retain normal pressure on either face
                    // and a small skin drag when the flow is parallel to the fabric.
                    let n = self.wind_normals[i];
                    let sq = n.dot(n);
                    if sq > 1e-16 {
                        wind = wind.lerp(n * (wind.dot(n) / sq), 0.95);
                    }
                }
                impulse += wind * (s.wind * h);
            }
            if topology.attributes[i] == Attribute::Spring
                && let Some(spring) = spring
            {
                let target = step.base.positions[i];
                let (offset, speed) = spring.advance(self.positions[i] - target, self.velocities[i] + impulse);
                self.positions[i] = target + offset;
                // Preserve the integrated speed plus subsequent constraint impulses in finish_velocities.
                self.old[i] = self.positions[i] - speed * h;
            } else {
                let keep = if has_damping_curve { self.damping_keep[i] } else { scalar_keep };
                self.old[i] = self.positions[i];
                self.positions[i] += (self.velocities[i] * keep + impulse) * h;
            }
        }
    }

    fn chain_lengths(&mut self, topology: &Topology, base: &[Vec3]) {
        for i in 0..self.lengths.len() {
            let p = topology.parents[i];
            self.lengths[i] =
                if p == NONE { 0.0 } else { self.lengths[p as usize] + (base[i] - base[p as usize]).length() };
        }
    }

    /// Keeps every particle between the straight distance to its anchor (compressed) and the length of the chain
    /// between them (stretched): chains neither collapse nor drift apart however fast the roots move.
    fn tether(&mut self, topology: &Topology, s: &SimCloth, base: &[Vec3]) {
        for i in 0..self.positions.len() {
            let anchor = topology.anchors[i];
            if anchor == NONE || topology.attributes[i] == Attribute::Fixed {
                continue;
            }
            let a = anchor as usize;
            let farthest = (self.lengths[i] - self.lengths[a]) * (1.0 + s.tether_stretch.max(0.0));
            let nearest = (base[i] - base[a]).length() * (1.0 - s.tether_compression.clamp(0.0, 1.0));
            let d = self.positions[i] - self.positions[a];
            let len = d.length();
            if len > farthest && len > 1e-6 {
                self.positions[i] = self.positions[a] + d * (farthest / len);
            } else if len < nearest && len > 1e-6 {
                self.positions[i] = self.positions[a] + d * (nearest / len);
            }
        }
    }

    fn compute_link_rest_lens(&mut self, topology: &Topology, base: &[Vec3]) {
        self.link_rest_lens.clear();
        self.link_rest_lens.reserve(topology.links.len());
        for link in &topology.links {
            self.link_rest_lens.push((base[link.b as usize] - base[link.a as usize]).length());
        }
    }

    fn distances(&mut self, topology: &Topology, s: &SimCloth, h: f32) {
        let structural = per_step(s.stiffness, h);
        let lateral = per_step(s.lateral_stiffness, h);
        let weights = &self.link_weights;
        let lengths = &self.link_rest_lens;
        let project = |i: usize, _: [u32; 2], p: &mut [Vec3; 2]| {
            let (wa, wb, inv_sum) = weights[i];
            if inv_sum <= 0.0 {
                return;
            }
            let d = p[1] - p[0];
            let len = d.length();
            if len <= 1e-6 {
                return;
            }
            let k = match topology.links[i].kind {
                LinkKind::Structural => structural,
                LinkKind::Lateral => lateral,
            };
            let correction = d * ((len - lengths[i]) / len * k * inv_sum);
            p[0] += correction * wa;
            p[1] -= correction * wb;
        };
        if !self.stretch_plan.project(&mut self.positions, project) {
            for (i, link) in topology.links.iter().enumerate() {
                let (a, b) = (link.a as usize, link.b as usize);
                let mut p = [self.positions[a], self.positions[b]];
                project(i, [link.a, link.b], &mut p);
                [self.positions[a], self.positions[b]] = p;
            }
        }
    }

    /// From the roots to the tips: each segment is held within the angle limit of its animated direction, as turned
    /// by the segments before it, and eased back toward it.
    fn angles(&mut self, topology: &Topology, s: &SimCloth, base: &[Vec3], h: f32) {
        if s.restoration <= 0.0 && s.angle_limit >= 180.0 {
            return;
        }
        let limit = s.angle_limit.max(0.0).to_radians();
        let keep_speed = 1.0 - s.restoration_damping.clamp(0.0, 1.0);
        for i in 0..self.positions.len() {
            let p = topology.parents[i];
            if p == NONE || topology.attributes[i] == Attribute::Fixed {
                self.turns[i] = Quat::IDENTITY;
                continue;
            }
            let p = p as usize;
            let before = self.turns[p];
            let target = before.rotate(base[i] - base[p]).normalize();
            let segment = self.positions[i] - self.positions[p];
            let len = segment.length();
            if len <= 1e-6 || target == Vec3::ZERO {
                self.turns[i] = before;
                continue;
            }
            let mut dir = segment / len;
            if s.angle_limit < 180.0 {
                let angle = angle_between(target, dir);
                if angle > limit {
                    dir = turn_toward(target, dir, limit / angle);
                    let held = self.positions[p] + dir * len;
                    // The limit takes the motion past it away.
                    self.old[i] += held - self.positions[i];
                    self.positions[i] = held;
                }
            }
            let tip = s.restoration_curve.evaluate(topology.depths[i], 1.0, s.restoration_tip).max(0.0);
            let back = spring_step(s.restoration * tip, h);
            if back > 0.0 {
                dir = turn_toward(dir, target, back);
                let eased = self.positions[p] + dir * len;
                self.old[i] += (eased - self.positions[i]) * (1.0 - keep_speed);
                self.positions[i] = eased;
            }
            self.turns[i] = (from_to(target, dir) * before).normalized();
        }
    }

    fn bending(&mut self, topology: &Topology, s: &SimCloth, h: f32) {
        let k = per_step(s.bend_stiffness, h);
        if k <= 0.0 {
            return;
        }
        let masses = &self.inv_masses;
        if self.bend_plan.project(&mut self.positions, |i, corners, p| {
            unfold(p, corners.map(|j| masses[j as usize]), topology.bends[i].rest, k);
        }) {
            return;
        }
        for bend in &topology.bends {
            let corners = bend.corners.map(|i| i as usize);
            let mut p = corners.map(|i| self.positions[i]);
            unfold(&mut p, corners.map(|i| self.inv_masses[i]), bend.rest, k);
            for (i, p) in corners.into_iter().zip(p) {
                self.positions[i] = p;
            }
        }
    }

    /// Spring particles stay within `spring_limit` of their animated position, less of it along the spring axis.
    fn spring_limit(&mut self, topology: &Topology, s: &SimCloth, base: &Pose) {
        if s.cloth_type != CLOTH_SPRING {
            return;
        }
        let limit = s.spring_limit.max(0.0);
        let ratio = s.spring_normal_ratio.clamp(0.0, 1.0);
        for i in 0..self.positions.len() {
            if topology.attributes[i] != Attribute::Spring {
                continue;
            }
            let mut offset = self.positions[i] - base.positions[i];
            let axis = base.axes.get(i).copied().unwrap_or(Vec3::ZERO).normalize();
            let mut along = offset.dot(axis);
            offset -= axis * along;
            // The limit is an ellipsoid: measure with the axis stretched to a sphere.
            along = if ratio > 1e-4 { along / ratio } else { 0.0 };
            let size = (offset.dot(offset) + along * along).sqrt();
            let scale = if size > limit && size > 1e-9 { limit / size } else { 1.0 };
            let held = base.positions[i] + (offset + axis * (along * ratio)) * scale;
            self.positions[i] = held;
        }
    }

    fn motion_limit(&mut self, topology: &Topology, s: &SimCloth, base: &Pose) {
        let backstop = s.backstop_radius > 0.0 && base.normals.len() == self.positions.len();
        if s.max_distance <= 0.0 && !backstop {
            return;
        }
        for i in 0..self.positions.len() {
            if topology.attributes[i] == Attribute::Fixed {
                continue;
            }
            if s.max_distance > 0.0 {
                let farthest = s.max_distance * s.max_distance_curve.evaluate(topology.depths[i], 0.0, 1.0).max(0.0);
                let d = self.positions[i] - base.positions[i];
                let len = d.length();
                if len > farthest {
                    self.positions[i] = base.positions[i] + d * (farthest / len.max(1e-9));
                }
            }
            if backstop {
                let center = base.positions[i] - base.normals[i] * (s.backstop_distance + s.backstop_radius);
                let d = self.positions[i] - center;
                let len = d.length();
                if len < s.backstop_radius && len > 1e-6 {
                    self.positions[i] = center + d * (s.backstop_radius / len);
                }
            }
        }
    }

    pub(crate) fn touch(&mut self, i: usize, contact: &Contact, velocity: Vec3) {
        let t = &mut self.touches[i];
        t.normal += contact.normal;
        t.velocity += velocity;
        t.count += 1;
    }

    /// A position projection resolves penetration. Only the relative velocity of the
    /// contacting surfaces should impart momentum, not the size of the initial overlap.
    fn collider_push(&mut self, i: usize, delta: Vec3, contact: &Contact, velocity: Vec3, h: f32) {
        self.positions[i] += delta;
        self.old[i] += delta;
        self.touch(i, contact, velocity - self.carried[i] / h);
    }

    fn collisions(&mut self, topology: &Topology, s: &SimCloth, step: &Step) {
        if self.positions.is_empty() {
            return;
        }
        self.ensure_radii(topology, s);
        let pad = Vec3::new(self.max_radius, self.max_radius, self.max_radius);
        let mut low = self.positions[0];
        let mut high = low;
        let mut max_sq = 0.0f32;
        for (&p, &q) in self.positions.iter().zip(&self.start) {
            low = low.min(p.min(q));
            high = high.max(p.max(q));
            max_sq = max_sq.max((p - q).dot(p - q));
        }
        let travel = max_sq.sqrt();
        let cloth = (low - pad, high + pad);
        let edges = s.collision_mode == CLOTH_COLLIDE_EDGE;
        if edges {
            self.outcodes.resize(self.positions.len(), 0);
        }

        for (k, shape) in step.colliders.iter().enumerate() {
            let before = step.colliders_before.get(k).unwrap_or(shape);
            let (lo, hi) = shape.bounds();
            let (old_lo, old_hi) = before.bounds();
            let bounds = (lo.min(old_lo), hi.max(old_hi));
            if !crate::grid::overlap(&cloth, &bounds) {
                continue;
            }
            let Some(sweep) = Sweep::new(before, shape) else {
                // Distance to a plane is linear along each edge. Only the endpoints matter.
                // Keep the normal impulse in the predicted motion for subsequent pile contacts.
                for i in 0..self.positions.len() {
                    if self.inv_masses[i] > 0.0
                        && let Some(hit) = shape.touch_point(self.positions[i], self.radii[i])
                    {
                        let delta = hit.normal * hit.depth;
                        if self.touches[i].count > 0 && hit.depth < 0.002 {
                            self.old[i] += delta;
                        }
                        self.positions[i] += delta;
                        let surface = shape.velocity_at(before, hit.at, step.dt) - self.carried[i] / step.dt;
                        self.touch(i, &hit, surface);
                    }
                }
                continue;
            };
            let fast = sweep.fast(travel).then_some(&sweep);
            let (lo, hi) = if fast.is_some() { bounds } else { (lo, hi) };
            let (lo, hi) = (lo - pad, hi + pad);
            if !edges && fast.is_none() {
                let visit = |this: &mut Self, i: usize| {
                    if this.inv_masses[i] > 0.0
                        && let Some(hit) = shape.touch_point(this.positions[i], this.radii[i])
                    {
                        let velocity = shape.velocity_at(before, hit.at, step.dt);
                        this.collider_push(i, hit.normal * hit.depth, &hit, velocity, step.dt);
                    }
                };
                #[cfg(target_arch = "x86_64")]
                let tail = {
                    let test = crate::simd::BoxTest::new(lo, hi);
                    let mut first = 0;
                    while let Some(points) = self.positions[first..].first_chunk() {
                        let mut mask = test.candidates(points);
                        while mask != 0 {
                            visit(self, first + mask.trailing_zeros() as usize / 3);
                            mask &= mask - 1;
                        }
                        first += 4;
                    }
                    first
                };
                #[cfg(not(target_arch = "x86_64"))]
                let tail = 0;
                for i in tail..self.positions.len() {
                    let p = self.positions[i];
                    if p.x < lo.x || p.x > hi.x || p.y < lo.y || p.y > hi.y || p.z < lo.z || p.z > hi.z {
                        continue;
                    }
                    visit(self, i);
                }
                continue;
            }
            // Six separating planes per vertex. A single AND rejects an entire edge or face.
            let code = |p: Vec3| {
                (p.x < lo.x) as u8
                    | (((p.y < lo.y) as u8) << 1)
                    | (((p.z < lo.z) as u8) << 2)
                    | (((p.x > hi.x) as u8) << 3)
                    | (((p.y > hi.y) as u8) << 4)
                    | (((p.z > hi.z) as u8) << 5)
            };
            let outside = |p, q| if fast.is_some() { code(p) & code(q) } else { code(p) };

            if edges {
                for (i, (&p, out)) in self.positions.iter().zip(&mut self.outcodes).enumerate() {
                    *out = outside(p, self.start[i]);
                }
                for &[a, b] in &topology.edges {
                    let (a, b) = (a as usize, b as usize);
                    if self.outcodes[a] & self.outcodes[b] != 0 {
                        continue;
                    }
                    let (wa, wb) = (self.inv_masses[a], self.inv_masses[b]);
                    if wa + wb <= 0.0 {
                        continue;
                    }
                    let (ra, rb) = (self.radii[a], self.radii[b]);
                    let (p0, p1) = (self.positions[a], self.positions[b]);
                    // A segment held by a pinned end inside the collider cannot get out (hair rooted in a head).
                    if (wa <= 0.0 && shape.touch_point(p0, ra).is_some())
                        || (wb <= 0.0 && shape.touch_point(p1, rb).is_some())
                    {
                        continue;
                    }
                    let hit = fast
                        .and_then(|s| s.segment([self.start[a], self.start[b]], [p0, p1], [ra, rb]))
                        .or_else(|| shape.touch_segment(p0, p1, ra, rb));
                    let Some(hit) = hit else { continue };
                    let (ta, tb) = (1.0 - hit.along, hit.along);
                    // Near a pinned end the free one would have to move many times the depth.
                    if (wa <= 0.0 && tb < 0.5) || (wb <= 0.0 && ta < 0.5) {
                        continue;
                    }
                    let weight = ta * ta * wa + tb * tb * wb;
                    if weight <= 1e-6 {
                        continue;
                    }
                    let push = hit.contact.normal * (hit.contact.depth / weight);
                    let velocity = shape.velocity_at(before, hit.contact.at, step.dt);
                    for (i, t, w) in [(a, ta, wa), (b, tb, wb)] {
                        if t * w > 0.0 {
                            self.collider_push(i, push * (t * w), &hit.contact, velocity, step.dt);
                            self.outcodes[i] = 0;
                        }
                    }
                }
                for &face in &topology.triangles {
                    let ids = face.map(|i| i as usize);
                    let [a, b, c] = ids;
                    if self.outcodes[a] & self.outcodes[b] & self.outcodes[c] != 0 {
                        continue;
                    }
                    let Some((contact, w)) = sweep.face(
                        ids.map(|i| self.start[i]),
                        ids.map(|i| self.positions[i]),
                        ids.map(|i| self.radii[i]),
                    ) else {
                        continue;
                    };
                    let weights = [0, 1, 2].map(|i| self.inv_masses[ids[i]] * w[i]);
                    let total = weights[0] * w[0] + weights[1] * w[1] + weights[2] * w[2];
                    // Avoid lever amplification at a pin. The adjacent edges still collide.
                    if total <= 1e-6 || weights.iter().any(|&v| v > total * 2.0) {
                        continue;
                    }
                    let velocity = shape.velocity_at(before, contact.at, step.dt);
                    let delta = contact.normal * (contact.depth / total);
                    for (i, weight) in ids.into_iter().zip(weights) {
                        if weight > 0.0 {
                            self.collider_push(i, delta * weight, &contact, velocity, step.dt);
                            self.outcodes[i] = 0;
                        }
                    }
                }
            }
            for i in 0..self.positions.len() {
                let p = self.positions[i];
                let out = if edges { self.outcodes[i] } else { outside(p, self.start[i]) };
                if out != 0 || topology.attributes[i] == Attribute::Fixed {
                    continue;
                }
                let r = self.radii[i];
                let hit = fast
                    .and_then(|s| s.segment([self.start[i]; 2], [p; 2], [r; 2]))
                    .map(|hit| hit.contact)
                    .or_else(|| shape.touch_point(p, r));
                if let Some(contact) = hit {
                    let velocity = shape.velocity_at(before, contact.at, step.dt);
                    self.collider_push(i, contact.normal * contact.depth, &contact, velocity, step.dt);
                }
            }
        }
    }

    fn finish_velocities(&mut self, topology: &Topology, s: &SimCloth, h: f32, gravity_mag: f32) {
        let drag = per_step(s.friction, h);
        let g_step = gravity_mag * h;
        let normal_sleep = g_step * 1.5;
        let tangent_sleep = g_step * 1.5 * s.friction.clamp(0.0, 1.0);
        for i in 0..self.positions.len() {
            if topology.attributes[i] == Attribute::Fixed {
                continue;
            }
            let mut v = (self.positions[i] - self.old[i]) / h;
            let touch = self.touches[i];
            if touch.count > 0 {
                let normal = touch.normal.normalize();
                let surface = touch.velocity / touch.count as f32;
                let relative = v - surface;
                let mut into = relative.dot(normal);
                let mut sliding = relative - normal * into;
                if into > 0.0 && into <= normal_sleep {
                    into = 0.0;
                }
                if sliding.length() <= tangent_sleep {
                    sliding = Vec3::ZERO;
                } else {
                    sliding *= 1.0 - drag;
                }
                v = surface + sliding + normal * into.max(0.0);
            }
            if s.particle_speed_limit > 0.0 {
                let speed = v.length();
                if speed > s.particle_speed_limit {
                    v *= s.particle_speed_limit / speed;
                }
            }
            self.velocities[i] = v;
        }
    }

    /// Remembers where the particles ended up relative to the pose of the step just taken.
    pub(crate) fn finish_step(&mut self, base: &Pose) {
        std::mem::swap(&mut self.earlier, &mut self.offsets);
        for ((o, p), b) in self.offsets.iter_mut().zip(&self.positions).zip(&base.positions) {
            *o = *p - *b;
        }
    }

    /// What to draw over the pose `base`, `t` of a step after the one before the last.
    pub(crate) fn blended(&self, base: &Pose, t: f32, out: &mut Vec<Vec3>) {
        out.clear();
        out.extend(
            base.positions.iter().zip(self.earlier.iter().zip(&self.offsets)).map(|(&b, (&a, &z))| b + a.lerp(z, t)),
        );
    }

    pub(crate) fn is_finite(&self) -> bool {
        self.positions.iter().chain(&self.velocities).all(|&v| finite(v))
    }
}

/// The signed angle between the triangles (`a`, `c`, `d`) and (`b`, `d`, `c`) about their edge `c`-`d`, zero when
/// they lie flat on opposite sides of it. None for degenerate ones.
pub(crate) fn fold_angle(a: Vec3, b: Vec3, c: Vec3, d: Vec3) -> Option<f32> {
    let edge = d - c;
    let n1 = (c - a).cross(d - a);
    let n2 = (d - b).cross(c - b);
    let len = edge.length();
    if len <= 1e-6 || n1.dot(n1) <= 1e-14 || n2.dot(n2) <= 1e-14 {
        return None;
    }
    Some((n1.cross(n2).dot(edge) / len).atan2(n1.dot(n2)))
}

/// Moves the four corners the share `k` of the way to the fold angle `rest` (Bridson et al. 2003).
fn unfold(p: &mut [Vec3; 4], w: [f32; 4], rest: f32, k: f32) {
    let [a, b, c, d] = *p;
    let edge = d - c;
    let n1 = (c - a).cross(d - a);
    let n2 = (d - b).cross(c - b);
    let len = edge.length();
    let n1_sq = n1.dot(n1);
    let n2_sq = n2.dot(n2);
    if len <= 1e-6 || n1_sq <= 1e-14 || n2_sq <= 1e-14 {
        return;
    }
    let inv_len = 1.0 / len;
    let angle = (n1.cross(n2).dot(edge) * inv_len).atan2(n1.dot(n2));
    let mut error = angle - rest;
    if error > std::f32::consts::PI {
        error -= std::f32::consts::TAU;
    } else if error < -std::f32::consts::PI {
        error += std::f32::consts::TAU;
    }
    // A limit on the correction of a step: folds that are far off come back over several.
    let error = error.clamp(-0.5, 0.5);
    let (n1, n2) = (n1 / n1_sq, n2 / n2_sq);
    // The angle changes by minus these per unit each corner moves.
    let grad = [
        n1 * len,
        n2 * len,
        n1 * ((a - d).dot(edge) * inv_len) + n2 * ((b - d).dot(edge) * inv_len),
        n1 * ((c - a).dot(edge) * inv_len) + n2 * ((c - b).dot(edge) * inv_len),
    ];
    let sum: f32 = grad.iter().zip(w).map(|(g, w)| w * g.dot(*g)).sum();
    if sum <= 1e-12 {
        return;
    }
    let scale = error / sum * k;
    for i in 0..4 {
        p[i] += grad[i] * (scale * w[i]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(x: f32, y: f32, z: f32) -> Vec3 {
        Vec3::new(x, y, z)
    }

    #[test]
    fn fold_angle_and_its_correction() {
        let flat = [v(0.5, 0.0, 1.0), v(0.5, 0.0, -1.0), v(0.0, 0.0, 0.0), v(1.0, 0.0, 0.0)];
        assert!(fold_angle(flat[0], flat[1], flat[2], flat[3]).expect("flat").abs() < 1e-6);
        let mut p = flat;
        p[0] = v(0.5, 0.8, 0.6);
        let folded = fold_angle(p[0], p[1], p[2], p[3]).expect("folded");
        assert!(folded.abs() > 0.5);
        // The gradients agree with the angle's change: one step takes a small share of the error, repeats take it all.
        let mut q = p;
        unfold(&mut q, [1.0; 4], 0.0, 0.1);
        let after = fold_angle(q[0], q[1], q[2], q[3]).expect("after");
        let error = folded.abs().min(0.5);
        assert!((folded.abs() - after.abs() - error * 0.1).abs() < error * 0.02, "{folded} -> {after}");
        for _ in 0..200 {
            unfold(&mut q, [1.0; 4], 0.0, 0.5);
        }
        assert!(fold_angle(q[0], q[1], q[2], q[3]).expect("settled").abs() < 1e-3);
        // Toward a rest angle of the other sign, and with pinned corners, which stay.
        let mut r = p;
        for _ in 0..200 {
            unfold(&mut r, [0.0, 1.0, 1.0, 0.0], -folded * 0.5, 0.5);
        }
        assert!((fold_angle(r[0], r[1], r[2], r[3]).expect("rest") + folded * 0.5).abs() < 1e-2);
        assert_eq!((r[0], r[3]), (p[0], p[3]));
        assert!(fold_angle(v(0.0, 0.0, 0.0), flat[1], flat[2], flat[3]).is_none());
    }

    /// The gradient of the fold angle, measured: moving each corner changes the angle as `unfold` assumes.
    #[test]
    fn fold_gradient_matches_finite_differences() {
        let p = [v(0.4, 0.5, 0.9), v(0.7, -0.1, -0.8), v(-0.1, 0.0, 0.1), v(1.1, 0.2, -0.1)];
        let angle = |p: &[Vec3; 4]| fold_angle(p[0], p[1], p[2], p[3]).expect("angle");
        for corner in 0..4 {
            let mut weights = [0.0; 4];
            weights[corner] = 1.0;
            let mut q = p;
            unfold(&mut q, weights, angle(&p) - 0.01, 1.0);
            // One corner alone removes the whole of a small error.
            assert!((angle(&q) - (angle(&p) - 0.01)).abs() < 2e-3, "corner {corner}: {} {}", angle(&p), angle(&q));
        }
    }
    #[test]
    #[cfg(not(target_os = "emscripten"))]
    fn parallel_stretch_and_folds_keep_the_serial_trajectory() {
        // Four strips joined by crossing constraints, with downstream rows
        // sharing the boundary. All other rows can run in parallel.
        let mut topo = Topology::default();
        let mut base = Vec::new();
        for i in 0..2048 {
            let x = i % 64;
            let y = i / 64;
            base.push(v(x as f32 * 0.02, y as f32 * 0.02, (i as f32).sin() * 0.0007));
            topo.depths.push(x as f32 / 64.0);
            topo.attributes.push(if x == 0 { Attribute::Fixed } else { Attribute::Move });
        }
        for band in 0..4 {
            for j in 0..512 {
                let i = band * 512 + j;
                let b = band * 512 + (j + 1) % 512;
                topo.links.push(Link { a: i, b, kind: LinkKind::Structural });
                topo.links.push(Link { a: i, b: band * 512 + (j + 64) % 512, kind: LinkKind::Lateral });
                let k = band * 512 + j % 447;
                topo.bends.push(Bend { corners: [k, k + 65, k + 1, k + 64], rest: 0.03 });
            }
        }
        for i in 0..3 {
            let k = (i + 1) * 512;
            topo.links.push(Link { a: k - 57, b: k + 7, kind: LinkKind::Structural });
            topo.links.push(Link { a: k + 7, b: k + 8, kind: LinkKind::Structural });
            topo.bends.push(Bend { corners: [k - 57, k + 8, k - 56, k + 7], rest: 0.02 });
            topo.bends.push(Bend { corners: [k + 7, k + 72, k + 8, k + 71], rest: 0.01 });
        }
        let mut p = Particles::new(topo.len(), Default::default());
        p.ensure_topo_cache(&topo);
        if zengine_platform::JobSystem::get().worker_count() == 0 {
            return;
        }
        assert!(p.stretch_plan.project(&mut p.positions, |_, _, _| {}));
        assert!(p.bend_plan.project(&mut p.positions, |_, _, _| {}));
        p.positions.clone_from(&base);
        p.compute_link_rest_lens(&topo, &base);
        let mut serial = p.clone();
        serial.stretch_plan = Default::default();
        serial.bend_plan = Default::default();
        let mut cloth = SimCloth::from_cloth(&Cloth::default());
        cloth.stiffness = 0.63;
        cloth.lateral_stiffness = 0.72;
        cloth.bend_stiffness = 0.37;
        for frame in 0..32 {
            for state in [&mut p, &mut serial] {
                state.positions[519].z += (frame as f32).cos() * 0.003;
                state.distances(&topo, &cloth, 1.0 / 90.0);
                state.bending(&topo, &cloth, 1.0 / 90.0);
                state.distances(&topo, &cloth, 1.0 / 90.0);
            }
            for (a, b) in p.positions.iter().zip(&serial.positions) {
                let bits = |p: &Vec3| [p.x.to_bits(), p.y.to_bits(), p.z.to_bits()];
                assert_eq!(bits(a), bits(b), "frame {frame}");
            }
        }
    }
}
