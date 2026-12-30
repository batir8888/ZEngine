//! 2D physics components (port of Physics2D.h): Rigidbody2D, colliders (family "Collider2D"), joints (family
//! "Joint2D") and effectors. Bodies live in the XY plane and rotate about Z; the simulation is in zengine-physics.

use serde_json::json;
use zengine_core::{Json, ObjectId};
use zengine_math::Vec2;

use crate::{Archive, Component, ReadArchive, describe_fields, p, p_range};

pub const COLLIDER2D_FAMILY: &str = "Collider2D";
pub const JOINT2D_FAMILY: &str = "Joint2D";

#[derive(Clone, Debug)]
pub struct Rigidbody2D {
    /// 0 dynamic, 1 kinematic, 2 static.
    pub body_type: i32,
    pub mass: f32,
    pub linear_drag: f32,
    pub angular_drag: f32,
    pub gravity_scale: f32,
    pub freeze_rotation: bool,
    /// Bitmask: 1 FreezePositionX, 2 FreezePositionY, 4 FreezeRotation (Unity `RigidbodyConstraints2D`).
    pub constraints: i32,
    /// 0 None, 1 Interpolate, 2 Extrapolate (Unity `RigidbodyInterpolation2D`).
    pub interpolation: i32,
    pub continuous: bool,
    pub simulated: bool,
}

impl Default for Rigidbody2D {
    fn default() -> Self {
        Self {
            body_type: 0,
            mass: 1.0,
            linear_drag: 0.0,
            angular_drag: 0.05,
            gravity_scale: 1.0,
            freeze_rotation: false,
            constraints: 0,
            interpolation: 0,
            continuous: false,
            simulated: true,
        }
    }
}

impl Component for Rigidbody2D {
    fn type_name(&self) -> &'static str {
        "Rigidbody2D"
    }
    describe_fields!(self, ar => {
        choice(p("bodyType"), self.body_type, &["Dynamic", "Kinematic", "Static"]);
        float(p_range("mass", 0.0001, 10000.0), self.mass);
        float(p_range("linearDrag", 0.0, 100.0), self.linear_drag);
        float(p_range("angularDrag", 0.0, 100.0), self.angular_drag);
        float(p("gravityScale"), self.gravity_scale);
        custom {
            read => {
                ar.bool(&p("freezeRotation"), self.freeze_rotation);
                ar.int(&p("constraints"), self.constraints);
            },
            write => {
                let prev_fr = self.freeze_rotation;
                let prev_c = self.constraints;
                ar.bool(&p("freezeRotation"), &mut self.freeze_rotation);
                ar.int(&p("constraints"), &mut self.constraints);
                if ar.reading() {
                    if self.freeze_rotation != prev_fr {
                        if self.freeze_rotation {
                            self.constraints |= 4;
                        } else {
                            self.constraints &= !4;
                        }
                    } else if self.constraints != prev_c {
                        self.freeze_rotation = (self.constraints & 4) != 0;
                    }
                }
            }
        };
        choice(p("interpolation"), self.interpolation, &["None", "Interpolate", "Extrapolate"]);
        bool(p("continuous"), self.continuous);
        bool(p("simulated"), self.simulated);
    });
}

// ---- colliders ---------------------------------------------------------------------------------

/// Fields shared by every 2D collider (C++ base class `Collider2D`).
#[derive(Clone, Debug)]
pub struct Collider2DBase {
    pub offset: Vec2,
    pub is_trigger: bool,
    pub used_by_effector: bool,
    pub used_by_composite: bool,
    pub friction: f32,
    pub bounciness: f32,
    /// Additional layers this collider can contact (OR'd with the layer collision matrix row).
    pub include_layers: i32,
    /// Layers this collider never contacts (applied after `include_layers`).
    pub exclude_layers: i32,
}

impl Default for Collider2DBase {
    fn default() -> Self {
        Self {
            offset: Vec2::new(0.0, 0.0),
            is_trigger: false,
            used_by_effector: false,
            used_by_composite: false,
            friction: 0.4,
            bounciness: 0.0,
            include_layers: 0,
            exclude_layers: 0,
        }
    }
}

impl Collider2DBase {
    describe_fields!(pub self, ar => {
        vector2(p("offset"), self.offset);
        bool(p("isTrigger"), self.is_trigger);
        bool(p("usedByEffector"), self.used_by_effector);
        bool(p("usedByComposite"), self.used_by_composite);
        float(p_range("friction", 0.0, 2.0), self.friction);
        float(p_range("bounciness", 0.0, 1.0), self.bounciness);
        int(p("includeLayers").layer_mask(), self.include_layers);
        int(p("excludeLayers").layer_mask(), self.exclude_layers);
    });
}

/// Reads a `points` array (`[[x, y], ...]`), skipping malformed entries.
pub fn points2d(points: &Json) -> Vec<Vec2> {
    let Some(a) = points.as_array() else { return Vec::new() };
    a.iter()
        .filter_map(|p| {
            let p = p.as_array().filter(|p| p.len() >= 2)?;
            Some(Vec2::new(p[0].as_f64().unwrap_or(0.0) as f32, p[1].as_f64().unwrap_or(0.0) as f32))
        })
        .collect()
}

#[derive(Clone, Debug)]
pub struct BoxCollider2D {
    pub base: Collider2DBase,
    pub size: Vec2,
    pub edge_radius: f32,
}

impl Default for BoxCollider2D {
    fn default() -> Self {
        Self { base: Collider2DBase::default(), size: Vec2::new(1.0, 1.0), edge_radius: 0.0 }
    }
}

impl Component for BoxCollider2D {
    fn type_name(&self) -> &'static str {
        "BoxCollider2D"
    }
    fn family(&self) -> Option<&'static str> {
        Some(COLLIDER2D_FAMILY)
    }
    describe_fields!(self, ar => {
        nested(self.base);
        vector2(p("size"), self.size);
        float(p_range("edgeRadius", 0.0, 5.0), self.edge_radius);
    });
}

#[derive(Clone, Debug)]
pub struct CircleCollider2D {
    pub base: Collider2DBase,
    pub radius: f32,
}

impl Default for CircleCollider2D {
    fn default() -> Self {
        Self { base: Collider2DBase::default(), radius: 0.5 }
    }
}

impl Component for CircleCollider2D {
    fn type_name(&self) -> &'static str {
        "CircleCollider2D"
    }
    fn family(&self) -> Option<&'static str> {
        Some(COLLIDER2D_FAMILY)
    }
    describe_fields!(self, ar => {
        nested(self.base);
        float(p_range("radius", 0.001, 1000.0), self.radius);
    });
}

#[derive(Clone, Debug)]
pub struct CapsuleCollider2D {
    pub base: Collider2DBase,
    pub size: Vec2,
    /// 0 vertical, 1 horizontal.
    pub direction: i32,
}

impl Default for CapsuleCollider2D {
    fn default() -> Self {
        Self { base: Collider2DBase::default(), size: Vec2::new(0.5, 1.0), direction: 0 }
    }
}

impl Component for CapsuleCollider2D {
    fn type_name(&self) -> &'static str {
        "CapsuleCollider2D"
    }
    fn family(&self) -> Option<&'static str> {
        Some(COLLIDER2D_FAMILY)
    }
    describe_fields!(self, ar => {
        nested(self.base);
        vector2(p("size"), self.size);
        choice(p("direction"), self.direction, &["Vertical", "Horizontal"]);
    });
}

#[derive(Clone, Debug)]
pub struct PolygonCollider2D {
    pub base: Collider2DBase,
    /// `[[x, y], ...]` in the object's local space; concave outlines are triangulated.
    pub points: Json,
}

impl Default for PolygonCollider2D {
    fn default() -> Self {
        Self { base: Collider2DBase::default(), points: json!([[-0.5, -0.5], [0.5, -0.5], [0.5, 0.5], [-0.5, 0.5]]) }
    }
}

impl Component for PolygonCollider2D {
    fn type_name(&self) -> &'static str {
        "PolygonCollider2D"
    }
    fn family(&self) -> Option<&'static str> {
        Some(COLLIDER2D_FAMILY)
    }
    describe_fields!(self, ar => {
        nested(self.base);
        raw(p("points").hidden(), self.points);
        on_read {
            if !self.points.is_array() {
                self.points = Json::Array(Vec::new());
            }
        };
    });
}

#[derive(Clone, Debug)]
pub struct EdgeCollider2D {
    pub base: Collider2DBase,
    /// `[[x, y], ...]`: a chain of segments.
    pub points: Json,
    pub edge_radius: f32,
}

impl Default for EdgeCollider2D {
    fn default() -> Self {
        Self { base: Collider2DBase::default(), points: json!([[-1.0, 0.0], [1.0, 0.0]]), edge_radius: 0.0 }
    }
}

impl Component for EdgeCollider2D {
    fn type_name(&self) -> &'static str {
        "EdgeCollider2D"
    }
    fn family(&self) -> Option<&'static str> {
        Some(COLLIDER2D_FAMILY)
    }
    describe_fields!(self, ar => {
        nested(self.base);
        raw(p("points").hidden(), self.points);
        on_read {
            if !self.points.is_array() {
                self.points = Json::Array(Vec::new());
            }
        };
        float(p_range("edgeRadius", 0.0, 5.0), self.edge_radius);
    });
}

/// Groups the colliders of the object and its children (marked "used by composite") into its Rigidbody2D.
#[derive(Clone, Debug, Default)]
pub struct CompositeCollider2D;

impl Component for CompositeCollider2D {
    fn type_name(&self) -> &'static str {
        "CompositeCollider2D"
    }
}

/// A 2D collider component seen through its concrete type (C++: `dynamic_cast<...Collider2D*>`).
#[derive(Clone, Copy)]
pub enum Collider2DRef<'a> {
    Box(&'a BoxCollider2D),
    Circle(&'a CircleCollider2D),
    Capsule(&'a CapsuleCollider2D),
    Polygon(&'a PolygonCollider2D),
    Edge(&'a EdgeCollider2D),
    Tilemap(&'a super::TilemapCollider2D),
}

impl<'a> Collider2DRef<'a> {
    pub fn of(c: &'a dyn Component) -> Option<Self> {
        if let Some(b) = c.downcast_ref::<BoxCollider2D>() {
            Some(Self::Box(b))
        } else if let Some(ci) = c.downcast_ref::<CircleCollider2D>() {
            Some(Self::Circle(ci))
        } else if let Some(cap) = c.downcast_ref::<CapsuleCollider2D>() {
            Some(Self::Capsule(cap))
        } else if let Some(poly) = c.downcast_ref::<PolygonCollider2D>() {
            Some(Self::Polygon(poly))
        } else if let Some(e) = c.downcast_ref::<EdgeCollider2D>() {
            Some(Self::Edge(e))
        } else {
            c.downcast_ref::<super::TilemapCollider2D>().map(Self::Tilemap)
        }
    }

    pub fn base(self) -> &'a Collider2DBase {
        match self {
            Self::Box(c) => &c.base,
            Self::Circle(c) => &c.base,
            Self::Capsule(c) => &c.base,
            Self::Polygon(c) => &c.base,
            Self::Edge(c) => &c.base,
            Self::Tilemap(c) => &c.base,
        }
    }
}

// ---- joints ------------------------------------------------------------------------------------

/// Fields shared by every 2D joint (C++ base class `Joint2D`).
#[derive(Clone, Debug)]
pub struct Joint2DBase {
    /// GameObject with a Rigidbody2D (0 = a point in the world).
    pub connected_body: ObjectId,
    pub anchor: Vec2,
    pub connected_anchor: Vec2,
    pub auto_configure_connected_anchor: bool,
    pub enable_collision: bool,
}

impl Default for Joint2DBase {
    fn default() -> Self {
        Self {
            connected_body: 0,
            anchor: Vec2::new(0.0, 0.0),
            connected_anchor: Vec2::new(0.0, 0.0),
            auto_configure_connected_anchor: true,
            enable_collision: false,
        }
    }
}

impl Joint2DBase {
    describe_fields!(pub self, ar => {
        object_ref(p("connectedBody"), self.connected_body);
        vector2(p("anchor"), self.anchor);
        vector2(p("connectedAnchor"), self.connected_anchor);
        bool(p("autoConfigureConnectedAnchor"), self.auto_configure_connected_anchor);
        bool(p("enableCollision"), self.enable_collision);
    });
    pub fn remap_object_refs(&mut self, map: &dyn Fn(ObjectId) -> ObjectId) {
        self.connected_body = map(self.connected_body);
    }
}

macro_rules! joint2d_component {
    ($t:ident, $name:literal) => {
        impl Component for $t {
            fn type_name(&self) -> &'static str {
                $name
            }
            fn family(&self) -> Option<&'static str> {
                Some(JOINT2D_FAMILY)
            }
            fn describe_read(&self, ar: &mut dyn ReadArchive) {
                self.base.describe_read(ar);
                self.describe_own_read(ar);
            }
            fn describe(&mut self, ar: &mut dyn Archive) {
                self.base.describe(ar);
                self.describe_own(ar);
            }
            fn remap_object_refs(&mut self, map: &dyn Fn(ObjectId) -> ObjectId) {
                self.base.remap_object_refs(map);
            }
        }
    };
}

#[derive(Clone, Debug)]
pub struct HingeJoint2D {
    pub base: Joint2DBase,
    pub use_motor: bool,
    pub use_limits: bool,
    /// Degrees per second.
    pub motor_speed: f32,
    pub max_motor_torque: f32,
    pub lower_angle: f32,
    pub upper_angle: f32,
}

impl Default for HingeJoint2D {
    fn default() -> Self {
        Self {
            base: Joint2DBase::default(),
            use_motor: false,
            use_limits: false,
            motor_speed: 0.0,
            max_motor_torque: 10000.0,
            lower_angle: -45.0,
            upper_angle: 45.0,
        }
    }
}

impl HingeJoint2D {
    describe_fields!(fn describe_own_read / describe_own (self, ar) => {
        bool(p("useMotor"), self.use_motor);
        float(p("motorSpeed"), self.motor_speed);
        float(p("maxMotorTorque"), self.max_motor_torque);
        bool(p("useLimits"), self.use_limits);
        float(p("lowerAngle"), self.lower_angle);
        float(p("upperAngle"), self.upper_angle);
    });
}
joint2d_component!(HingeJoint2D, "HingeJoint2D");

#[derive(Clone, Debug)]
pub struct DistanceJoint2D {
    pub base: Joint2DBase,
    /// < 0: the distance when the game starts.
    pub distance: f32,
    pub max_distance_only: bool,
}

impl Default for DistanceJoint2D {
    fn default() -> Self {
        Self { base: Joint2DBase::default(), distance: -1.0, max_distance_only: false }
    }
}

impl DistanceJoint2D {
    describe_fields!(fn describe_own_read / describe_own (self, ar) => {
        float(p("distance"), self.distance);
        bool(p("maxDistanceOnly"), self.max_distance_only);
    });
}
joint2d_component!(DistanceJoint2D, "DistanceJoint2D");

#[derive(Clone, Debug)]
pub struct SpringJoint2D {
    pub base: Joint2DBase,
    /// < 0: the distance when the game starts.
    pub distance: f32,
    pub frequency: f32,
    pub damping_ratio: f32,
}

impl Default for SpringJoint2D {
    fn default() -> Self {
        Self { base: Joint2DBase::default(), distance: -1.0, frequency: 1.0, damping_ratio: 0.3 }
    }
}

impl SpringJoint2D {
    describe_fields!(fn describe_own_read / describe_own (self, ar) => {
        float(p("distance"), self.distance);
        float(p_range("frequency", 0.0, 100.0), self.frequency);
        float(p_range("dampingRatio", 0.0, 1.0), self.damping_ratio);
    });
}
joint2d_component!(SpringJoint2D, "SpringJoint2D");

#[derive(Clone, Debug)]
pub struct SliderJoint2D {
    pub base: Joint2DBase,
    /// Axis direction (degrees, in the body's frame).
    pub angle: f32,
    pub use_limits: bool,
    pub use_motor: bool,
    pub lower_translation: f32,
    pub upper_translation: f32,
    pub motor_speed: f32,
    pub max_motor_force: f32,
}

impl Default for SliderJoint2D {
    fn default() -> Self {
        Self {
            base: Joint2DBase::default(),
            angle: 0.0,
            use_limits: false,
            use_motor: false,
            lower_translation: -1.0,
            upper_translation: 1.0,
            motor_speed: 0.0,
            max_motor_force: 10000.0,
        }
    }
}

impl SliderJoint2D {
    describe_fields!(fn describe_own_read / describe_own (self, ar) => {
        float(p("angle"), self.angle);
        bool(p("useLimits"), self.use_limits);
        float(p("lowerTranslation"), self.lower_translation);
        float(p("upperTranslation"), self.upper_translation);
        bool(p("useMotor"), self.use_motor);
        float(p("motorSpeed"), self.motor_speed);
        float(p("maxMotorForce"), self.max_motor_force);
    });
}
joint2d_component!(SliderJoint2D, "SliderJoint2D");

#[derive(Clone, Debug)]
pub struct WheelJoint2D {
    pub base: Joint2DBase,
    pub suspension_frequency: f32,
    pub suspension_damping: f32,
    /// Suspension axis (degrees, in the body's frame).
    pub suspension_angle: f32,
    pub use_motor: bool,
    /// Degrees per second.
    pub motor_speed: f32,
    pub max_motor_torque: f32,
}

impl Default for WheelJoint2D {
    fn default() -> Self {
        Self {
            base: Joint2DBase::default(),
            suspension_frequency: 2.0,
            suspension_damping: 0.7,
            suspension_angle: 90.0,
            use_motor: false,
            motor_speed: 0.0,
            max_motor_torque: 10000.0,
        }
    }
}

impl WheelJoint2D {
    describe_fields!(fn describe_own_read / describe_own (self, ar) => {
        float(p_range("suspensionFrequency", 0.0, 100.0), self.suspension_frequency);
        float(p_range("suspensionDamping", 0.0, 1.0), self.suspension_damping);
        float(p("suspensionAngle"), self.suspension_angle);
        bool(p("useMotor"), self.use_motor);
        float(p("motorSpeed"), self.motor_speed);
        float(p("maxMotorTorque"), self.max_motor_torque);
    });
}
joint2d_component!(WheelJoint2D, "WheelJoint2D");

#[derive(Clone, Debug, Default)]
pub struct FixedJoint2D {
    pub base: Joint2DBase,
    /// 0 = rigid.
    pub frequency: f32,
    pub damping_ratio: f32,
}

impl FixedJoint2D {
    describe_fields!(fn describe_own_read / describe_own (self, ar) => {
        float(p_range("frequency", 0.0, 100.0), self.frequency);
        float(p_range("dampingRatio", 0.0, 1.0), self.damping_ratio);
    });
}
joint2d_component!(FixedJoint2D, "FixedJoint2D");

/// A 2D joint component seen through its concrete type.
#[derive(Clone, Copy)]
pub enum Joint2DRef<'a> {
    Hinge(&'a HingeJoint2D),
    Distance(&'a DistanceJoint2D),
    Spring(&'a SpringJoint2D),
    Slider(&'a SliderJoint2D),
    Wheel(&'a WheelJoint2D),
    Fixed(&'a FixedJoint2D),
}

impl<'a> Joint2DRef<'a> {
    pub fn of(c: &'a dyn Component) -> Option<Self> {
        if let Some(j) = c.downcast_ref::<HingeJoint2D>() {
            Some(Self::Hinge(j))
        } else if let Some(j) = c.downcast_ref::<DistanceJoint2D>() {
            Some(Self::Distance(j))
        } else if let Some(j) = c.downcast_ref::<SpringJoint2D>() {
            Some(Self::Spring(j))
        } else if let Some(j) = c.downcast_ref::<SliderJoint2D>() {
            Some(Self::Slider(j))
        } else if let Some(j) = c.downcast_ref::<WheelJoint2D>() {
            Some(Self::Wheel(j))
        } else {
            c.downcast_ref::<FixedJoint2D>().map(Self::Fixed)
        }
    }

    pub fn base(self) -> &'a Joint2DBase {
        match self {
            Self::Hinge(j) => &j.base,
            Self::Distance(j) => &j.base,
            Self::Spring(j) => &j.base,
            Self::Slider(j) => &j.base,
            Self::Wheel(j) => &j.base,
            Self::Fixed(j) => &j.base,
        }
    }
}

// ---- effectors ---------------------------------------------------------------------------------
// An effector acts through the colliders of its object marked "used by effector": trigger colliders push the
// bodies inside them (area, point, buoyancy), solid ones change their contacts (surface, platform).

#[derive(Clone, Debug)]
pub struct AreaEffector2D {
    pub force_angle: f32,
    pub force_magnitude: f32,
    pub linear_drag: f32,
    pub use_global_angle: bool,
}

impl Default for AreaEffector2D {
    fn default() -> Self {
        Self { force_angle: 0.0, force_magnitude: 10.0, linear_drag: 0.0, use_global_angle: false }
    }
}

impl Component for AreaEffector2D {
    fn type_name(&self) -> &'static str {
        "AreaEffector2D"
    }
    describe_fields!(self, ar => {
        float(p("forceAngle"), self.force_angle);
        float(p("forceMagnitude"), self.force_magnitude);
        float(p_range("linearDrag", 0.0, 100.0), self.linear_drag);
        bool(p("useGlobalAngle"), self.use_global_angle);
    });
}

#[derive(Clone, Debug)]
pub struct PointEffector2D {
    /// Negative attracts.
    pub force_magnitude: f32,
    pub distance_scale: f32,
    /// 0 constant, 1 inverse linear, 2 inverse squared.
    pub force_mode: i32,
}

impl Default for PointEffector2D {
    fn default() -> Self {
        Self { force_magnitude: -10.0, distance_scale: 1.0, force_mode: 1 }
    }
}

impl Component for PointEffector2D {
    fn type_name(&self) -> &'static str {
        "PointEffector2D"
    }
    describe_fields!(self, ar => {
        float(p("forceMagnitude"), self.force_magnitude);
        float(p_range("distanceScale", 0.01, 100.0), self.distance_scale);
        choice(p("forceMode"), self.force_mode, &["Constant", "Inverse Linear", "Inverse Squared"]);
    });
}

/// Conveyor: contacts with its colliders get a tangential speed.
#[derive(Clone, Debug)]
pub struct SurfaceEffector2D {
    pub speed: f32,
}

impl Default for SurfaceEffector2D {
    fn default() -> Self {
        Self { speed: 2.0 }
    }
}

impl Component for SurfaceEffector2D {
    fn type_name(&self) -> &'static str {
        "SurfaceEffector2D"
    }
    describe_fields!(self, ar => {
        float(p("speed"), self.speed);
    });
}

/// One-way platform: contacts only within `surface_arc` around the object's up direction.
#[derive(Clone, Debug)]
pub struct PlatformEffector2D {
    pub use_one_way: bool,
    pub surface_arc: f32,
}

impl Default for PlatformEffector2D {
    fn default() -> Self {
        Self { use_one_way: true, surface_arc: 180.0 }
    }
}

impl Component for PlatformEffector2D {
    fn type_name(&self) -> &'static str {
        "PlatformEffector2D"
    }
    describe_fields!(self, ar => {
        bool(p("useOneWay"), self.use_one_way);
        float(p_range("surfaceArc", 1.0, 360.0), self.surface_arc);
    });
}

#[derive(Clone, Debug)]
pub struct BuoyancyEffector2D {
    /// World height of the surface (relative to the object).
    pub surface_level: f32,
    pub density: f32,
    pub linear_drag: f32,
    pub angular_drag: f32,
}

impl Default for BuoyancyEffector2D {
    fn default() -> Self {
        Self { surface_level: 0.0, density: 2.0, linear_drag: 1.0, angular_drag: 1.0 }
    }
}

impl Component for BuoyancyEffector2D {
    fn type_name(&self) -> &'static str {
        "BuoyancyEffector2D"
    }
    describe_fields!(self, ar => {
        float(p("surfaceLevel"), self.surface_level);
        float(p_range("density", 0.0, 100.0), self.density);
        float(p_range("linearDrag", 0.0, 100.0), self.linear_drag);
        float(p_range("angularDrag", 0.0, 100.0), self.angular_drag);
    });
}

/// Registers the 2D physics components (C++ `RegisterPhysics2DComponents()`).
pub(crate) fn register_physics2d_components() {
    use crate::ComponentRegistry as R;
    R::register_type::<Rigidbody2D>("Rigidbody2D", true);
    R::register_type::<BoxCollider2D>("BoxCollider2D", true);
    R::register_type::<CircleCollider2D>("CircleCollider2D", true);
    R::register_type::<CapsuleCollider2D>("CapsuleCollider2D", true);
    R::register_type::<PolygonCollider2D>("PolygonCollider2D", true);
    R::register_type::<EdgeCollider2D>("EdgeCollider2D", true);
    R::register_type::<CompositeCollider2D>("CompositeCollider2D", true);
    R::register_type::<HingeJoint2D>("HingeJoint2D", true);
    R::register_type::<DistanceJoint2D>("DistanceJoint2D", true);
    R::register_type::<SpringJoint2D>("SpringJoint2D", true);
    R::register_type::<SliderJoint2D>("SliderJoint2D", true);
    R::register_type::<WheelJoint2D>("WheelJoint2D", true);
    R::register_type::<FixedJoint2D>("FixedJoint2D", true);
    R::register_type::<AreaEffector2D>("AreaEffector2D", true);
    R::register_type::<PointEffector2D>("PointEffector2D", true);
    R::register_type::<SurfaceEffector2D>("SurfaceEffector2D", true);
    R::register_type::<PlatformEffector2D>("PlatformEffector2D", true);
    R::register_type::<BuoyancyEffector2D>("BuoyancyEffector2D", true);
}
