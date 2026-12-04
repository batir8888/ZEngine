//! Cloth and jiggle bones (simulated by `zengine-cloth`) and the colliders they push against.
//!
//! One [`Cloth`] component simulates bone chains (hair, tails, skirts), spring bones (jiggling soft parts) or the
//! vertices of a skinned mesh. Settings can change at any time; changing what is simulated (bones, renderer,
//! pinning) restarts the simulation from the animated pose.

use zengine_core::ObjectId;
use zengine_math::Vec3;

use crate::{Archive, Component, PropInfo, p, p_asset, p_range};

pub const CLOTH_TYPE_NAMES: &[&str] = &["Bone Cloth", "Bone Spring", "Mesh Cloth"];
pub const CLOTH_CONNECTION_NAMES: &[&str] = &["Lines", "Sequence", "Loop"];
pub const CLOTH_COLLISION_NAMES: &[&str] = &["None", "Point", "Edge"];
pub const CLOTH_TELEPORT_NAMES: &[&str] = &["Reset", "Keep"];
pub const CLOTH_PRESET_NAMES: &[&str] = &["Hair", "Long Hair", "Tail", "Skirt", "Cape", "Accessory", "Soft Body"];
pub const CLOTH_AXIS_NAMES: &[&str] = &["X", "Y", "Z"];

/// `Cloth::cloth_type`: chains of bones that hang from fixed roots.
pub const CLOTH_BONE: i32 = 0;
/// `Cloth::cloth_type`: bones held to their animated pose by springs (soft body jiggle).
pub const CLOTH_SPRING: i32 = 1;
/// `Cloth::cloth_type`: the vertices of a skinned mesh.
pub const CLOTH_MESH: i32 = 2;

/// `Cloth::connection`: each chain on its own, neighbouring chains tied in list order, or tied into a ring.
pub const CLOTH_LINES: i32 = 0;
pub const CLOTH_SEQUENCE: i32 = 1;
pub const CLOTH_LOOP: i32 = 2;

/// `Cloth::collision_mode`.
pub const CLOTH_COLLIDE_NONE: i32 = 0;
pub const CLOTH_COLLIDE_POINT: i32 = 1;
pub const CLOTH_COLLIDE_EDGE: i32 = 2;

/// `Cloth::teleport_mode`: restart from the animated pose, or carry the shape and its motion along.
pub const CLOTH_TELEPORT_RESET: i32 = 0;
pub const CLOTH_TELEPORT_KEEP: i32 = 1;

/// What scripts asked of the simulation since its last update; not stored in scenes.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ClothCommands {
    /// Restart from the animated pose.
    pub reset: bool,
    /// Velocity added to the moving particles (the further from the roots, the more), m/s.
    pub add_velocity: Vec3,
    /// Velocity every moving particle takes, m/s.
    pub set_velocity: Option<Vec3>,
}

/// A cloth, spring bone or mesh cloth simulation. Distances are in world units, strengths are per step of a
/// 90 Hz simulation (other frequencies are converted, so the motion stays about the same).
#[derive(Clone, Debug, PartialEq)]
pub struct Cloth {
    /// [`CLOTH_BONE`], [`CLOTH_SPRING`] or [`CLOTH_MESH`].
    pub cloth_type: i32,
    /// 0: the animated pose, 1: the simulation.
    pub blend_weight: f32,
    /// Simulation steps per second.
    pub frequency: f32,
    /// Camera distance beyond which simulation pauses and moves rigidly (0: never culled).
    pub cull_distance: f32,
    /// The simulation takes no steps: the cloth keeps its shape over the animated pose and goes along with its
    /// object rigidly.
    pub paused: bool,

    // ---- bones
    /// The first bone of each chain (their children follow); for a skirt, in order around it.
    pub root_bones: Vec<ObjectId>,
    pub connection: i32,
    /// Length of the virtual particle that lets the last bone of a chain turn (0: that of the segment above).
    pub tip_length: f32,
    /// Its direction in the last bone's space (zero: continue from the parent).
    pub tip_axis: Vec3,

    // ---- mesh
    /// The object with the SkinnedMeshRenderer (0: this object).
    pub renderer: ObjectId,
    /// Objects whose SkinnedMeshRenderers are further parts of the same garment: one cloth with that of `renderer`.
    pub additional_renderers: Vec<ObjectId>,
    /// Red pins a vertex, green simulates it, other colours leave it to the bones.
    pub paint_map: String,
    /// Vertices skinned mostly to these bones are pinned.
    pub fixed_bones: Vec<ObjectId>,
    /// Without a paint map: this top share of the mesh's height is pinned.
    pub pin_height: f32,
    /// Vertices closer than this share a particle.
    pub reduction: f32,
    pub bend_stiffness: f32,
    /// A sphere behind each vertex (against its normal) that it cannot enter; 0: off.
    pub backstop_radius: f32,
    pub backstop_distance: f32,

    // ---- motion
    /// Times the physics gravity.
    pub gravity: f32,
    pub damping: f32,
    /// How firmly segments keep their length.
    pub stiffness: f32,
    /// Ties between neighbouring chains and the diagonals.
    pub lateral_stiffness: f32,
    /// How strongly bones return to their animated angle.
    pub restoration: f32,
    /// Share of `restoration` left at the tips.
    pub restoration_tip: f32,
    /// Share of the returning motion that does not become speed.
    pub restoration_damping: f32,
    /// Most degrees a segment bends away from its animated angle (180: no limit).
    pub angle_limit: f32,
    /// How much longer than the chain the distance to its root may get (share).
    pub tether_stretch: f32,
    /// How much closer than in the animated pose a particle may come to its root (share).
    pub tether_compression: f32,
    /// Farthest from the animated position, growing from the roots to the tips (0: no limit).
    pub max_distance: f32,

    // ---- spring bones
    /// How strongly a spring bone returns to its animated position.
    pub spring_stiffness: f32,
    /// Farthest a spring bone moves from it.
    pub spring_limit: f32,
    /// Share of that limit along `spring_axis` (0: no motion along it).
    pub spring_normal_ratio: f32,
    /// In the spring bone's space.
    pub spring_axis: Vec3,

    // ---- collisions
    pub collision_mode: i32,
    /// Particle radius at the roots.
    pub radius: f32,
    /// Times `radius` at the tips.
    pub radius_tip: f32,
    pub friction: f32,
    /// Objects with cloth colliders; the cloths on a listed object collide too (this one yields to them).
    pub colliders: Vec<ObjectId>,
    /// Keeps the cloth's own surface (or, for loose chains, its strands) from passing through itself.
    pub self_collision: bool,
    /// The distance kept between cloth surfaces: its own with `self_collision`, and those of listed cloths.
    pub thickness: f32,

    // ---- inertia and wind
    /// Share of the object's own motion that the cloth feels (0: it moves along rigidly).
    pub inertia: f32,
    /// Reduces the inertia near the roots.
    pub depth_inertia: f32,
    /// Faster motion of the object than this is carried along rigidly (m/s, 0: no limit).
    pub movement_speed_limit: f32,
    /// The same for turning (degrees/s, 0: no limit).
    pub rotation_speed_limit: f32,
    /// Fastest a particle moves (m/s, 0: no limit).
    pub particle_speed_limit: f32,
    /// The object moving farther than this in one frame is a teleport (0: never).
    pub teleport_distance: f32,
    /// The same for turning, degrees.
    pub teleport_angle: f32,
    pub teleport_mode: i32,
    /// How strongly wind zones push the cloth.
    pub wind: f32,

    pub commands: ClothCommands,
}

impl Default for Cloth {
    fn default() -> Self {
        Self {
            cloth_type: CLOTH_BONE,
            blend_weight: 1.0,
            frequency: 90.0,
            cull_distance: 0.0,
            paused: false,
            root_bones: Vec::new(),
            connection: CLOTH_LINES,
            tip_length: 0.0,
            tip_axis: Vec3::ZERO,
            renderer: 0,
            additional_renderers: Vec::new(),
            paint_map: String::new(),
            fixed_bones: Vec::new(),
            pin_height: 0.1,
            reduction: 0.0,
            bend_stiffness: 0.2,
            backstop_radius: 0.0,
            backstop_distance: 0.0,
            gravity: 1.0,
            damping: 0.1,
            stiffness: 1.0,
            lateral_stiffness: 0.5,
            restoration: 0.1,
            restoration_tip: 0.5,
            restoration_damping: 0.8,
            angle_limit: 180.0,
            tether_stretch: 0.05,
            tether_compression: 0.5,
            max_distance: 0.0,
            spring_stiffness: 0.05,
            spring_limit: 0.05,
            spring_normal_ratio: 1.0,
            spring_axis: Vec3::new(0.0, 0.0, 1.0),
            collision_mode: CLOTH_COLLIDE_POINT,
            radius: 0.02,
            radius_tip: 1.0,
            friction: 0.1,
            colliders: Vec::new(),
            self_collision: false,
            thickness: 0.01,
            inertia: 1.0,
            depth_inertia: 0.0,
            movement_speed_limit: 5.0,
            rotation_speed_limit: 720.0,
            particle_speed_limit: 6.0,
            teleport_distance: 0.5,
            teleport_angle: 90.0,
            teleport_mode: CLOTH_TELEPORT_RESET,
            wind: 1.0,
            commands: ClothCommands::default(),
        }
    }
}

/// The property, drawn in the Inspector only when the cloth type uses it.
fn used(mut info: PropInfo, by_type: bool) -> PropInfo {
    info.hidden = !by_type;
    info
}

impl Cloth {
    /// Replaces the motion settings with those of a preset ([`CLOTH_PRESET_NAMES`]); what is simulated stays.
    pub fn apply_preset(&mut self, name: &str) -> bool {
        let d = Cloth::default();
        // damping, restoration, restoration at tips, its damping, angle limit, radius, collision mode, inertia
        let (damping, restoration, tip, attenuation, limit, radius, collision, inertia) = match name {
            "Hair" => (0.1, 0.12, 0.4, 0.8, 120.0, 0.02, CLOTH_COLLIDE_POINT, 0.9),
            "Long Hair" => (0.12, 0.05, 0.3, 0.8, 180.0, 0.02, CLOTH_COLLIDE_EDGE, 0.85),
            "Tail" => (0.15, 0.25, 0.6, 0.7, 60.0, 0.05, CLOTH_COLLIDE_EDGE, 0.8),
            "Skirt" => (0.15, 0.05, 0.5, 0.8, 90.0, 0.03, CLOTH_COLLIDE_EDGE, 0.8),
            "Cape" => (0.15, 0.02, 0.5, 0.8, 180.0, 0.03, CLOTH_COLLIDE_EDGE, 0.9),
            "Accessory" => (0.15, 0.3, 0.8, 0.5, 45.0, 0.02, CLOTH_COLLIDE_POINT, 1.0),
            "Soft Body" => (0.1, 0.3, 1.0, 0.6, 45.0, 0.03, CLOTH_COLLIDE_NONE, 1.0),
            _ => return false,
        };
        (self.damping, self.restoration, self.restoration_tip) = (damping, restoration, tip);
        (self.restoration_damping, self.angle_limit, self.radius) = (attenuation, limit, radius);
        (self.collision_mode, self.inertia) = (collision, inertia);
        (self.gravity, self.stiffness, self.radius_tip) = (d.gravity, d.stiffness, d.radius_tip);
        (self.spring_stiffness, self.spring_limit) = (d.spring_stiffness, d.spring_limit);
        self.spring_normal_ratio = if name == "Soft Body" { 0.5 } else { d.spring_normal_ratio };
        true
    }

    /// Adds `velocity` to the moving particles (tips take all of it, particles by the roots less), or with
    /// `replace` gives each of them exactly it; applied by the next simulation step.
    pub fn add_velocity(&mut self, velocity: Vec3, replace: bool) {
        if replace {
            self.commands.set_velocity = Some(velocity);
            self.commands.add_velocity = Vec3::ZERO;
        } else {
            self.commands.add_velocity += velocity;
        }
    }
}

impl Component for Cloth {
    fn type_name(&self) -> &'static str {
        "Cloth"
    }

    fn describe(&mut self, ar: &mut dyn Archive) {
        ar.choice(&p("clothType"), &mut self.cloth_type, CLOTH_TYPE_NAMES);
        let bones = self.cloth_type != CLOTH_MESH;
        let mesh = self.cloth_type == CLOTH_MESH;
        let spring = self.cloth_type == CLOTH_SPRING;
        ar.float(&p_range("blendWeight", 0.0, 1.0), &mut self.blend_weight);
        ar.float(&p_range("frequency", 30.0, 240.0), &mut self.frequency);
        ar.float(&p_range("cullDistance", 0.0, 500.0), &mut self.cull_distance);
        ar.bool(&p("paused"), &mut self.paused);

        ar.object_refs(&used(p("rootBones"), bones), &mut self.root_bones);
        ar.choice(&used(p("connection"), self.cloth_type == CLOTH_BONE), &mut self.connection, CLOTH_CONNECTION_NAMES);
        ar.float(&used(p("tipLength"), bones), &mut self.tip_length);
        ar.vector(&used(p("tipAxis"), bones), &mut self.tip_axis);

        ar.object_ref(&used(p("renderer"), mesh), &mut self.renderer);
        ar.object_refs(&used(p("additionalRenderers"), mesh), &mut self.additional_renderers);
        ar.asset_ref(&used(p_asset("paintMap", "Texture"), mesh), &mut self.paint_map);
        ar.object_refs(&used(p("fixedBones"), mesh), &mut self.fixed_bones);
        ar.float(&used(p_range("pinHeight", 0.0, 1.0), mesh), &mut self.pin_height);
        ar.float(&used(p("reduction").speed(0.005), mesh), &mut self.reduction);
        ar.float(&used(p_range("bendStiffness", 0.0, 1.0), mesh), &mut self.bend_stiffness);
        ar.float(&used(p("backstopRadius").speed(0.005), mesh), &mut self.backstop_radius);
        ar.float(&used(p("backstopDistance").speed(0.005), mesh), &mut self.backstop_distance);

        ar.float(&used(p("gravity"), !spring), &mut self.gravity);
        ar.float(&p_range("damping", 0.0, 1.0), &mut self.damping);
        ar.float(&p_range("stiffness", 0.0, 1.0), &mut self.stiffness);
        let ties = self.cloth_type == CLOTH_BONE;
        ar.float(&used(p_range("lateralStiffness", 0.0, 1.0), ties), &mut self.lateral_stiffness);
        ar.float(&p_range("restoration", 0.0, 1.0), &mut self.restoration);
        ar.float(&p_range("restorationTip", 0.0, 1.0), &mut self.restoration_tip);
        ar.float(&p_range("restorationDamping", 0.0, 1.0), &mut self.restoration_damping);
        ar.float(&p_range("angleLimit", 0.0, 180.0), &mut self.angle_limit);
        ar.float(&p_range("tetherStretch", 0.0, 1.0), &mut self.tether_stretch);
        ar.float(&p_range("tetherCompression", 0.0, 1.0), &mut self.tether_compression);
        ar.float(&p("maxDistance").speed(0.01), &mut self.max_distance);

        ar.float(&used(p_range("springStiffness", 0.0, 1.0), spring), &mut self.spring_stiffness);
        ar.float(&used(p("springLimit").speed(0.005), spring), &mut self.spring_limit);
        ar.float(&used(p_range("springNormalRatio", 0.0, 1.0), spring), &mut self.spring_normal_ratio);
        ar.vector(&used(p("springAxis"), spring), &mut self.spring_axis);

        ar.choice(&p("collisionMode"), &mut self.collision_mode, CLOTH_COLLISION_NAMES);
        ar.float(&p("radius").speed(0.002), &mut self.radius);
        ar.float(&p("radiusTip").speed(0.01), &mut self.radius_tip);
        ar.float(&p_range("friction", 0.0, 1.0), &mut self.friction);
        ar.object_refs(&p("colliders"), &mut self.colliders);
        ar.bool(&p("selfCollision"), &mut self.self_collision);
        ar.float(&p("thickness").speed(0.001), &mut self.thickness);

        ar.float(&p_range("inertia", 0.0, 1.0), &mut self.inertia);
        ar.float(&p_range("depthInertia", 0.0, 1.0), &mut self.depth_inertia);
        ar.float(&p("movementSpeedLimit"), &mut self.movement_speed_limit);
        ar.float(&p("rotationSpeedLimit"), &mut self.rotation_speed_limit);
        ar.float(&p("particleSpeedLimit"), &mut self.particle_speed_limit);
        ar.float(&p("teleportDistance"), &mut self.teleport_distance);
        ar.float(&p("teleportAngle"), &mut self.teleport_angle);
        ar.choice(&p("teleportMode"), &mut self.teleport_mode, CLOTH_TELEPORT_NAMES);
        ar.float(&p("wind"), &mut self.wind);
    }

    fn remap_object_refs(&mut self, map: &dyn Fn(ObjectId) -> ObjectId) {
        let lists = self.root_bones.iter_mut().chain(&mut self.fixed_bones).chain(&mut self.colliders);
        for id in lists.chain(&mut self.additional_renderers) {
            *id = map(*id);
        }
        self.renderer = map(self.renderer);
    }
}

/// A ball the cloth cannot enter.
#[derive(Clone, Debug)]
pub struct ClothSphereCollider {
    pub center: Vec3,
    pub radius: f32,
}

impl Default for ClothSphereCollider {
    fn default() -> Self {
        Self { center: Vec3::ZERO, radius: 0.1 }
    }
}

impl Component for ClothSphereCollider {
    fn type_name(&self) -> &'static str {
        "ClothSphereCollider"
    }
    fn describe(&mut self, ar: &mut dyn Archive) {
        ar.vector(&p("center"), &mut self.center);
        ar.float(&p("radius").speed(0.005), &mut self.radius);
    }
}

/// A capsule along one local axis whose ends may differ in radius (limbs, torsos).
#[derive(Clone, Debug)]
pub struct ClothCapsuleCollider {
    pub center: Vec3,
    /// 0 X, 1 Y, 2 Z.
    pub direction: i32,
    /// At the end toward the negative axis.
    pub radius: f32,
    /// At the other end (0: the same as `radius`).
    pub end_radius: f32,
    /// From tip to tip, caps included.
    pub height: f32,
}

impl Default for ClothCapsuleCollider {
    fn default() -> Self {
        Self { center: Vec3::ZERO, direction: 1, radius: 0.1, end_radius: 0.0, height: 0.4 }
    }
}

impl Component for ClothCapsuleCollider {
    fn type_name(&self) -> &'static str {
        "ClothCapsuleCollider"
    }
    fn describe(&mut self, ar: &mut dyn Archive) {
        ar.vector(&p("center"), &mut self.center);
        ar.choice(&p("direction"), &mut self.direction, CLOTH_AXIS_NAMES);
        ar.float(&p("radius").speed(0.005), &mut self.radius);
        ar.float(&p("endRadius").speed(0.005), &mut self.end_radius);
        ar.float(&p("height").speed(0.01), &mut self.height);
    }
}

/// An endless plane through the object, facing its up axis: cloth stays on that side (floors).
#[derive(Clone, Debug, Default)]
pub struct ClothPlaneCollider {
    pub center: Vec3,
}

impl Component for ClothPlaneCollider {
    fn type_name(&self) -> &'static str {
        "ClothPlaneCollider"
    }
    fn describe(&mut self, ar: &mut dyn Archive) {
        ar.vector(&p("center"), &mut self.center);
    }
}
