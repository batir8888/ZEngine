//! Physics components: rigidbodies, colliders (family "Collider"), character controllers and joints
//! (family "Joint").

use zengine_core::ObjectId;
use zengine_math::Vec3;

use crate::{Component, Scene, describe_fields, p, p_asset, p_range};

pub const COLLIDER_FAMILY: &str = "Collider";
pub const JOINT_FAMILY: &str = "Joint";

#[derive(Clone, Debug)]
pub struct Rigidbody {
    pub mass: f32,
    pub drag: f32,
    pub angular_drag: f32,
    pub use_gravity: bool,
    pub is_kinematic: bool,
    pub freeze_rotation: bool,
    /// Continuous collision detection against static geometry.
    pub continuous: bool,
    /// Per-axis position locks (world axes).
    pub freeze_position: [bool; 3],
    pub freeze_rotation_axis: [bool; 3],
}

impl Default for Rigidbody {
    fn default() -> Self {
        Self {
            mass: 1.0,
            drag: 0.05,
            angular_drag: 0.05,
            use_gravity: true,
            is_kinematic: false,
            freeze_rotation: false,
            continuous: false,
            freeze_position: [false; 3],
            freeze_rotation_axis: [false; 3],
        }
    }
}

impl Component for Rigidbody {
    fn type_name(&self) -> &'static str {
        "Rigidbody"
    }
    fn clone_serialized(&self) -> Option<Box<dyn Component>> {
        Some(Box::new(self.clone()))
    }
    describe_fields!(self, ar => {
        float(p("mass"), self.mass);
        float(p_range("drag", 0.0, 10.0), self.drag);
        float(p_range("angularDrag", 0.0, 10.0), self.angular_drag);
        bool(p("useGravity"), self.use_gravity);
        bool(p("isKinematic"), self.is_kinematic);
        bool(p("freezeRotation"), self.freeze_rotation);
        bool(p("continuous"), self.continuous);
        bool(p("freezePosX"), self.freeze_position[0]);
        bool(p("freezePosY"), self.freeze_position[1]);
        bool(p("freezePosZ"), self.freeze_position[2]);
        bool(p("freezeRotX"), self.freeze_rotation_axis[0]);
        bool(p("freezeRotY"), self.freeze_rotation_axis[1]);
        bool(p("freezeRotZ"), self.freeze_rotation_axis[2]);
    });
}

// ---- colliders ---------------------------------------------------------------------------------

/// Fields shared by every collider (C++ base class `Collider`).
#[derive(Clone, Debug)]
pub struct ColliderBase {
    pub is_trigger: bool,
    pub center: Vec3,
    pub friction: f32,
    pub bounciness: f32,
}

impl Default for ColliderBase {
    fn default() -> Self {
        Self { is_trigger: false, center: Vec3::ZERO, friction: 0.5, bounciness: 0.0 }
    }
}

impl ColliderBase {
    describe_fields!(pub self, ar => {
        bool(p("isTrigger"), self.is_trigger);
        vector(p("center"), self.center);
        float(p_range("friction", 0.0, 2.0), self.friction);
        float(p_range("bounciness", 0.0, 1.0), self.bounciness);
    });
}

#[derive(Clone, Debug)]
pub struct BoxCollider {
    pub base: ColliderBase,
    pub size: Vec3,
}

impl Default for BoxCollider {
    fn default() -> Self {
        Self { base: ColliderBase::default(), size: Vec3::new(1.0, 1.0, 1.0) }
    }
}

impl Component for BoxCollider {
    fn type_name(&self) -> &'static str {
        "BoxCollider"
    }
    fn clone_serialized(&self) -> Option<Box<dyn Component>> {
        Some(Box::new(self.clone()))
    }
    fn family(&self) -> Option<&'static str> {
        Some(COLLIDER_FAMILY)
    }
    describe_fields!(self, ar => {
        nested(self.base);
        vector(p("size"), self.size);
    });
}

#[derive(Clone, Debug)]
pub struct SphereCollider {
    pub base: ColliderBase,
    pub radius: f32,
}

impl Default for SphereCollider {
    fn default() -> Self {
        Self { base: ColliderBase::default(), radius: 0.5 }
    }
}

impl Component for SphereCollider {
    fn type_name(&self) -> &'static str {
        "SphereCollider"
    }
    fn clone_serialized(&self) -> Option<Box<dyn Component>> {
        Some(Box::new(self.clone()))
    }
    fn family(&self) -> Option<&'static str> {
        Some(COLLIDER_FAMILY)
    }
    describe_fields!(self, ar => {
        nested(self.base);
        float(p("radius"), self.radius);
    });
}

#[derive(Clone, Debug)]
pub struct CapsuleCollider {
    pub base: ColliderBase,
    pub radius: f32,
    /// Y axis, includes the caps.
    pub height: f32,
}

impl Default for CapsuleCollider {
    fn default() -> Self {
        Self { base: ColliderBase::default(), radius: 0.5, height: 2.0 }
    }
}

impl Component for CapsuleCollider {
    fn type_name(&self) -> &'static str {
        "CapsuleCollider"
    }
    fn family(&self) -> Option<&'static str> {
        Some(COLLIDER_FAMILY)
    }
    describe_fields!(self, ar => {
        nested(self.base);
        float(p("radius"), self.radius);
        float(p("height"), self.height);
    });
}

/// Collision geometry taken from a mesh (convex hull for moving bodies, exact triangles for static ones).
#[derive(Clone, Debug)]
pub struct MeshCollider {
    pub base: ColliderBase,
    /// Empty = the MeshRenderer's mesh.
    pub mesh: String,
    pub convex: bool,
}

impl Default for MeshCollider {
    fn default() -> Self {
        Self { base: ColliderBase::default(), mesh: String::new(), convex: true }
    }
}

impl Component for MeshCollider {
    fn type_name(&self) -> &'static str {
        "MeshCollider"
    }
    fn family(&self) -> Option<&'static str> {
        Some(COLLIDER_FAMILY)
    }
    describe_fields!(self, ar => {
        nested(self.base);
        asset_ref(p_asset("mesh", "Mesh"), self.mesh);
        bool(p("convex"), self.convex);
    });
}

/// Capsule character moved with collide-and-slide (no physics-driven motion).
#[derive(Clone, Debug)]
pub struct CharacterController {
    pub height: f32,
    pub radius: f32,
    pub center: Vec3,
    pub slope_limit: f32,
    pub step_offset: f32,
    pub skin_width: f32,
}

impl Default for CharacterController {
    fn default() -> Self {
        Self { height: 2.0, radius: 0.5, center: Vec3::ZERO, slope_limit: 45.0, step_offset: 0.3, skin_width: 0.05 }
    }
}

impl Component for CharacterController {
    fn type_name(&self) -> &'static str {
        "CharacterController"
    }
    describe_fields!(self, ar => {
        float(p("height"), self.height);
        float(p("radius"), self.radius);
        vector(p("center"), self.center);
        float(p_range("slopeLimit", 0.0, 89.0), self.slope_limit);
        float(p("stepOffset"), self.step_offset);
        float(p("skinWidth"), self.skin_width);
    });
}

// ---- joints ------------------------------------------------------------------------------------

/// Fields shared by every joint (C++ base class `Joint`).
#[derive(Clone, Debug, Default)]
pub struct JointBase {
    /// Another object with a Rigidbody; 0 = fixed to the world.
    pub connected_body: ObjectId,
    /// In this object's local space.
    pub anchor: Vec3,
    /// May the two bodies collide with each other.
    pub enable_collision: bool,
}

impl JointBase {
    describe_fields!(pub self, ar => {
        object_ref(p("connectedBody"), self.connected_body);
        vector(p("anchor"), self.anchor);
        bool(p("enableCollision"), self.enable_collision);
    });
    pub fn remap_object_refs(&mut self, map: &dyn Fn(ObjectId) -> ObjectId) {
        self.connected_body = map(self.connected_body);
    }
}

#[derive(Clone, Debug, Default)]
pub struct FixedJoint {
    pub base: JointBase,
}

impl Component for FixedJoint {
    fn type_name(&self) -> &'static str {
        "FixedJoint"
    }
    fn family(&self) -> Option<&'static str> {
        Some(JOINT_FAMILY)
    }
    describe_fields!(self, ar => {
        nested(self.base);
    });
    fn remap_object_refs(&mut self, map: &dyn Fn(ObjectId) -> ObjectId) {
        self.base.remap_object_refs(map);
    }
}

#[derive(Clone, Debug)]
pub struct HingeJoint {
    pub base: JointBase,
    /// Local space.
    pub axis: Vec3,
    pub use_limits: bool,
    pub min_angle: f32,
    pub max_angle: f32,
}

impl Default for HingeJoint {
    fn default() -> Self {
        Self {
            base: JointBase::default(),
            axis: Vec3::new(0.0, 1.0, 0.0),
            use_limits: false,
            min_angle: -45.0,
            max_angle: 45.0,
        }
    }
}

impl Component for HingeJoint {
    fn type_name(&self) -> &'static str {
        "HingeJoint"
    }
    fn family(&self) -> Option<&'static str> {
        Some(JOINT_FAMILY)
    }
    describe_fields!(self, ar => {
        nested(self.base);
        vector(p("axis"), self.axis);
        bool(p("useLimits"), self.use_limits);
        float(p_range("minAngle", -180.0, 180.0), self.min_angle);
        float(p_range("maxAngle", -180.0, 180.0), self.max_angle);
    });
    fn remap_object_refs(&mut self, map: &dyn Fn(ObjectId) -> ObjectId) {
        self.base.remap_object_refs(map);
    }
}

#[derive(Clone, Debug)]
pub struct SpringJoint {
    pub base: JointBase,
    /// Oscillations per second.
    pub frequency: f32,
    /// Damping ratio.
    pub damping: f32,
    pub min_distance: f32,
    /// 0 = the distance at start.
    pub max_distance: f32,
}

impl Default for SpringJoint {
    fn default() -> Self {
        Self { base: JointBase::default(), frequency: 2.0, damping: 0.3, min_distance: 0.0, max_distance: 0.0 }
    }
}

impl Component for SpringJoint {
    fn type_name(&self) -> &'static str {
        "SpringJoint"
    }
    fn family(&self) -> Option<&'static str> {
        Some(JOINT_FAMILY)
    }
    describe_fields!(self, ar => {
        nested(self.base);
        float(p("frequency"), self.frequency);
        float(p_range("damping", 0.0, 1.0), self.damping);
        float(p("minDistance"), self.min_distance);
        float(p("maxDistance"), self.max_distance);
    });
    fn remap_object_refs(&mut self, map: &dyn Fn(ObjectId) -> ObjectId) {
        self.base.remap_object_refs(map);
    }
}

/// Adds a collider matching a builtin primitive mesh ("Cube", "Sphere", ...) to `go`. No-op for other names.
pub fn add_primitive_collider(scene: &mut Scene, go: ObjectId, mesh_name: &str) {
    match mesh_name {
        "Cube" => {
            scene.add_component(go, "BoxCollider");
        }
        "Sphere" => {
            scene.add_component(go, "SphereCollider");
        }
        "Capsule" => {
            scene.add_component(go, "CapsuleCollider");
        }
        "Cylinder" => {
            if let Some(id) = scene.add_component(go, "CapsuleCollider")
                && let Some(c) = scene.get_as_mut::<CapsuleCollider>(id)
            {
                c.radius = 0.5;
                c.height = 2.0;
            }
        }
        "Plane" | "Quad" => {
            let size = if mesh_name == "Plane" { Vec3::new(10.0, 0.02, 10.0) } else { Vec3::new(1.0, 1.0, 0.02) };
            if let Some(id) = scene.add_component(go, "BoxCollider")
                && let Some(b) = scene.get_as_mut::<BoxCollider>(id)
            {
                b.size = size;
            }
        }
        _ => {}
    }
}
