//! Cloth and jiggle bones (simulated by `zengine-cloth`) and the colliders they push against.
//!
//! One [`Cloth`] component simulates bone chains (hair, tails, skirts), spring bones (jiggling soft parts) or the
//! vertices of a skinned mesh. Settings can change at any time; changing what is simulated (bones, renderer,
//! pinning) restarts the simulation from the animated pose.

use zengine_core::{Json, ObjectId};
use zengine_math::Vec3;

use crate::{Archive, Component, PropInfo, ReadArchive, describe_fields, p, p_asset, p_range};

pub const CLOTH_TYPE_NAMES: &[&str] = &["Bone Cloth", "Bone Spring", "Mesh Cloth"];
pub const CLOTH_CONNECTION_NAMES: &[&str] = &["Lines", "Sequence", "Loop"];
pub const CLOTH_COLLISION_NAMES: &[&str] = &["None", "Point", "Edge"];
pub const CLOTH_TELEPORT_NAMES: &[&str] = &["Reset", "Keep"];
pub const CLOTH_PRESET_NAMES: &[&str] = &["Hair", "Long Hair", "Tail", "Skirt", "Cape", "Accessory", "Soft Body"];
pub const CLOTH_AXIS_NAMES: &[&str] = &["X", "Y", "Z"];

/// Per-vertex paint brush overrides for [`Cloth::paint_mask`].
pub const CLOTH_PAINT_NONE: u8 = 0;
pub const CLOTH_PAINT_FIXED: u8 = 1;
pub const CLOTH_PAINT_MOVE: u8 = 2;
pub const CLOTH_PAINT_OUT: u8 = 3;

/// Smooth (clamped monotonic cubic Hermite) curve over normalized depth `t` in `0..=1` (0 = roots, 1 = tips).
/// Empty `keys` falls back to linear interpolation between `start` and `end`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DepthCurve {
    pub keys: Vec<(f32, f32)>,
}

impl DepthCurve {
    pub fn is_empty(&self) -> bool {
        self.keys.is_empty()
    }

    /// Evaluates the curve at `t` in `[0, 1]`, falling back to `start + (end - start) * t` when empty.
    pub fn evaluate(&self, t: f32, start: f32, end: f32) -> f32 {
        let t = t.clamp(0.0, 1.0);
        match self.keys.len() {
            0 => start + (end - start) * t,
            1 => self.keys[0].1,
            n => {
                if t <= self.keys[0].0 {
                    return self.keys[0].1;
                }
                if t >= self.keys[n - 1].0 {
                    return self.keys[n - 1].1;
                }
                let mut i = 0;
                while i + 1 < n && self.keys[i + 1].0 < t {
                    i += 1;
                }
                let (x0, y0) = self.keys[i];
                let (x1, y1) = self.keys[i + 1];
                let h = x1 - x0;
                if h <= 1e-6 {
                    return y0;
                }
                // Fritsch-Carlson monotonic cubic tangents at i and i+1.
                let slope = |a: usize, b: usize| {
                    let dx = self.keys[b].0 - self.keys[a].0;
                    if dx > 1e-6 { (self.keys[b].1 - self.keys[a].1) / dx } else { 0.0 }
                };
                let d_cur = slope(i, i + 1);
                let tangent = |idx: usize| -> f32 {
                    if idx == 0 || idx + 1 >= n {
                        d_cur
                    } else {
                        let dl = slope(idx - 1, idx);
                        let dr = slope(idx, idx + 1);
                        if dl * dr <= 0.0 { 0.0 } else { 0.5 * (dl + dr) }
                    }
                };
                let (mut m0, mut m1) = (tangent(i), tangent(i + 1));
                if d_cur.abs() <= 1e-9 {
                    m0 = 0.0;
                    m1 = 0.0;
                } else {
                    let a = m0 / d_cur;
                    let b = m1 / d_cur;
                    let sq = a * a + b * b;
                    if sq > 9.0 {
                        let s = 3.0 / sq.sqrt();
                        m0 = s * a * d_cur;
                        m1 = s * b * d_cur;
                    }
                }
                let u = ((t - x0) / h).clamp(0.0, 1.0);
                let u2 = u * u;
                let u3 = u2 * u;
                let h00 = 2.0 * u3 - 3.0 * u2 + 1.0;
                let h10 = u3 - 2.0 * u2 + u;
                let h01 = -2.0 * u3 + 3.0 * u2;
                let h11 = u3 - u2;
                let out = h00 * y0 + h10 * h * m0 + h01 * y1 + h11 * h * m1;
                if out.is_finite() { out } else { y0 + (y1 - y0) * u }
            }
        }
    }

    /// Inserts or replaces a keyframe near `t` (`0..=1`), keeping keys sorted by time.
    pub fn set_key(&mut self, t: f32, v: f32) {
        if !t.is_finite() || !v.is_finite() {
            return;
        }
        let t = t.clamp(0.0, 1.0);
        if let Some(existing) = self.keys.iter_mut().find(|(k, _)| (*k - t).abs() < 1e-4) {
            existing.1 = v;
        } else {
            self.keys.push((t, v));
            self.keys.sort_by(|a, b| a.0.total_cmp(&b.0));
        }
    }

    pub fn linear(start: f32, end: f32) -> Self {
        Self { keys: vec![(0.0, start), (1.0, end)] }
    }

    pub fn ease_in(start: f32, end: f32) -> Self {
        let mid = start + (end - start) * 0.15;
        Self { keys: vec![(0.0, start), (0.5, mid), (1.0, end)] }
    }

    pub fn ease_out(start: f32, end: f32) -> Self {
        let mid = start + (end - start) * 0.85;
        Self { keys: vec![(0.0, start), (0.5, mid), (1.0, end)] }
    }

    pub fn s_curve(start: f32, end: f32) -> Self {
        let d = end - start;
        Self { keys: vec![(0.0, start), (0.25, start + d * 0.1), (0.75, start + d * 0.9), (1.0, end)] }
    }
}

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
    /// Preserve the volume of each closed, consistently wound mesh shell (0: off).
    pub volume_stiffness: f32,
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

    /// Per-vertex editor pin overrides ([`CLOTH_PAINT_NONE`], [`CLOTH_PAINT_FIXED`], [`CLOTH_PAINT_MOVE`], [`CLOTH_PAINT_OUT`]).
    pub paint_mask: Vec<u8>,
    /// When true, contacts separate rest-pose layer overlaps/crossings cleanly to `thickness`.
    pub resolve_rest_penetration: bool,
    /// Number of cloth-vs-cloth / self-collision contact solver iterations per substep (default 3).
    pub contact_iterations: i32,
    /// Relaxation factor per contact solver pass (default 0.8).
    pub contact_relaxation: f32,
    /// Optional depth curves overriding or shaping the scalar/tip pairs (empty: use linear pair).
    pub restoration_curve: DepthCurve,
    pub radius_curve: DepthCurve,
    pub damping_curve: DepthCurve,
    pub inertia_curve: DepthCurve,
    pub max_distance_curve: DepthCurve,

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
            volume_stiffness: 0.0,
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
            paint_mask: Vec::new(),
            resolve_rest_penetration: true,
            contact_iterations: 3,
            contact_relaxation: 0.8,
            restoration_curve: DepthCurve::default(),
            radius_curve: DepthCurve::default(),
            damping_curve: DepthCurve::default(),
            inertia_curve: DepthCurve::default(),
            max_distance_curve: DepthCurve::default(),
            commands: ClothCommands::default(),
        }
    }
}

/// Serializes an optional [`DepthCurve`] as `[[t, v], ...]` (or null when empty).
fn describe_curve_read(ar: &mut dyn ReadArchive, name: &'static str, curve: &DepthCurve) {
    let j = if !curve.is_empty() {
        Json::Array(curve.keys.iter().map(|&(t, v)| Json::Array(vec![Json::from(t), Json::from(v)])).collect())
    } else {
        Json::Null
    };
    ar.raw(&p(name).hidden(), &j);
}

/// Serializes/deserializes an optional [`DepthCurve`] as `[[t, v], ...]` (or null when empty).
fn describe_curve(ar: &mut dyn Archive, name: &'static str, curve: &mut DepthCurve) {
    let mut j = if !ar.reading() && !curve.is_empty() {
        Json::Array(curve.keys.iter().map(|&(t, v)| Json::Array(vec![Json::from(t), Json::from(v)])).collect())
    } else {
        Json::Null
    };
    ar.raw(&p(name).hidden(), &mut j);
    if ar.reading() {
        curve.keys.clear();
        if let Some(arr) = j.as_array() {
            for item in arr {
                if let Some([t, v]) =
                    item.as_array().and_then(|pair| Some([pair.first()?.as_f64()?, pair.get(1)?.as_f64()?]))
                {
                    curve.set_key(t as f32, v as f32);
                }
            }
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
            "Soft Body" if self.cloth_type == CLOTH_MESH => {
                (0.18, 0.02, 1.0, 0.6, 180.0, 0.01, CLOTH_COLLIDE_EDGE, 1.0)
            }
            "Soft Body" => (0.1, 0.3, 1.0, 0.6, 45.0, 0.03, CLOTH_COLLIDE_POINT, 1.0),
            _ => return false,
        };
        (self.damping, self.restoration, self.restoration_tip) = (damping, restoration, tip);
        (self.restoration_damping, self.angle_limit, self.radius) = (attenuation, limit, radius);
        (self.collision_mode, self.inertia) = (collision, inertia);
        (self.gravity, self.stiffness, self.radius_tip) = (d.gravity, d.stiffness, d.radius_tip);
        (self.spring_stiffness, self.spring_limit) = (d.spring_stiffness, d.spring_limit);
        self.spring_normal_ratio = if name == "Soft Body" { 0.5 } else { d.spring_normal_ratio };
        self.volume_stiffness = d.volume_stiffness;
        if name == "Soft Body" && self.cloth_type == CLOTH_MESH {
            self.stiffness = 0.55;
            self.volume_stiffness = 0.9;
        }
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

    describe_fields!(self, ar => {
        choice(p("clothType"), self.cloth_type, CLOTH_TYPE_NAMES);
        let bones = self.cloth_type != CLOTH_MESH;
        let mesh = self.cloth_type == CLOTH_MESH;
        let spring = self.cloth_type == CLOTH_SPRING;
        float(p_range("blendWeight", 0.0, 1.0), self.blend_weight);
        float(p_range("frequency", 30.0, 240.0), self.frequency);
        float(p_range("cullDistance", 0.0, 500.0), self.cull_distance);
        bool(p("paused"), self.paused);

        object_refs(used(p("rootBones"), bones), self.root_bones);
        choice(used(p("connection"), self.cloth_type == CLOTH_BONE), self.connection, CLOTH_CONNECTION_NAMES);
        float(used(p("tipLength"), bones), self.tip_length);
        vector(used(p("tipAxis"), bones), self.tip_axis);

        object_ref(used(p("renderer"), mesh), self.renderer);
        object_refs(used(p("additionalRenderers"), mesh), self.additional_renderers);
        asset_ref(used(p_asset("paintMap", "Texture"), mesh), self.paint_map);
        object_refs(used(p("fixedBones"), mesh), self.fixed_bones);
        float(used(p_range("pinHeight", 0.0, 1.0), mesh), self.pin_height);
        float(used(p("reduction").speed(0.005), mesh), self.reduction);
        float(used(p_range("bendStiffness", 0.0, 1.0), mesh), self.bend_stiffness);
        float(used(p_range("volumeStiffness", 0.0, 1.0), mesh), self.volume_stiffness);
        float(used(p("backstopRadius").speed(0.005), mesh), self.backstop_radius);
        float(used(p("backstopDistance").speed(0.005), mesh), self.backstop_distance);

        float(used(p("gravity"), !spring), self.gravity);
        float(p_range("damping", 0.0, 1.0), self.damping);
        float(p_range("stiffness", 0.0, 1.0), self.stiffness);
        let ties = self.cloth_type == CLOTH_BONE;
        float(used(p_range("lateralStiffness", 0.0, 1.0), ties), self.lateral_stiffness);
        float(p_range("restoration", 0.0, 1.0), self.restoration);
        float(p_range("restorationTip", 0.0, 1.0), self.restoration_tip);
        float(p_range("restorationDamping", 0.0, 1.0), self.restoration_damping);
        float(p_range("angleLimit", 0.0, 180.0), self.angle_limit);
        float(p_range("tetherStretch", 0.0, 1.0), self.tether_stretch);
        float(p_range("tetherCompression", 0.0, 1.0), self.tether_compression);
        float(p("maxDistance").speed(0.01), self.max_distance);

        float(used(p_range("springStiffness", 0.0, 1.0), spring), self.spring_stiffness);
        float(used(p("springLimit").speed(0.005), spring), self.spring_limit);
        float(used(p_range("springNormalRatio", 0.0, 1.0), spring), self.spring_normal_ratio);
        vector(used(p("springAxis"), spring), self.spring_axis);

        choice(p("collisionMode"), self.collision_mode, CLOTH_COLLISION_NAMES);
        float(p("radius").speed(0.002), self.radius);
        float(p("radiusTip").speed(0.01), self.radius_tip);
        float(p_range("friction", 0.0, 1.0), self.friction);
        object_refs(p("colliders"), self.colliders);
        bool(p("selfCollision"), self.self_collision);
        float(p("thickness").speed(0.001), self.thickness);

        float(p_range("inertia", 0.0, 1.0), self.inertia);
        float(p_range("depthInertia", 0.0, 1.0), self.depth_inertia);
        float(p("movementSpeedLimit"), self.movement_speed_limit);
        float(p("rotationSpeedLimit"), self.rotation_speed_limit);
        float(p("particleSpeedLimit"), self.particle_speed_limit);
        float(p("teleportDistance"), self.teleport_distance);
        float(p("teleportAngle"), self.teleport_angle);
        choice(p("teleportMode"), self.teleport_mode, CLOTH_TELEPORT_NAMES);
        float(p("wind"), self.wind);
        bool(p("resolveRestPenetration"), self.resolve_rest_penetration);
        int(p_range("contactIterations", 1.0, 12.0), self.contact_iterations);
        float(p_range("contactRelaxation", 0.1, 1.0), self.contact_relaxation);

        custom {
            read => {
                let mask_json = if !self.paint_mask.is_empty() {
                    Json::Array(self.paint_mask.iter().map(|&v| Json::from(v)).collect())
                } else {
                    Json::Null
                };
                ar.raw(&used(p("paintMask").hidden(), mesh), &mask_json);
                describe_curve_read(ar, "restorationCurve", &self.restoration_curve);
                describe_curve_read(ar, "radiusCurve", &self.radius_curve);
                describe_curve_read(ar, "dampingCurve", &self.damping_curve);
                describe_curve_read(ar, "inertiaCurve", &self.inertia_curve);
                describe_curve_read(ar, "maxDistanceCurve", &self.max_distance_curve);
            },
            write => {
                let mut mask_json = if !ar.reading() && !self.paint_mask.is_empty() {
                    Json::Array(self.paint_mask.iter().map(|&v| Json::from(v)).collect())
                } else {
                    Json::Null
                };
                ar.raw(&used(p("paintMask").hidden(), mesh), &mut mask_json);
                if ar.reading() {
                    self.paint_mask.clear();
                    if let Some(arr) = mask_json.as_array() {
                        self.paint_mask.extend(arr.iter().map(|v| v.as_u64().unwrap_or(0).min(3) as u8));
                    }
                }
                describe_curve(ar, "restorationCurve", &mut self.restoration_curve);
                describe_curve(ar, "radiusCurve", &mut self.radius_curve);
                describe_curve(ar, "dampingCurve", &mut self.damping_curve);
                describe_curve(ar, "inertiaCurve", &mut self.inertia_curve);
                describe_curve(ar, "maxDistanceCurve", &mut self.max_distance_curve);
            }
        };
    });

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
    describe_fields!(self, ar => {
        vector(p("center"), self.center);
        float(p("radius").speed(0.005), self.radius);
    });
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
    describe_fields!(self, ar => {
        vector(p("center"), self.center);
        choice(p("direction"), self.direction, CLOTH_AXIS_NAMES);
        float(p("radius").speed(0.005), self.radius);
        float(p("endRadius").speed(0.005), self.end_radius);
        float(p("height").speed(0.01), self.height);
    });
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
    describe_fields!(self, ar => {
        vector(p("center"), self.center);
    });
}
