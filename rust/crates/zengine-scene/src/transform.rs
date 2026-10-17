use std::cell::Cell;

use zengine_core::{NULL_ID, ObjectId};
use zengine_math::{Mat4, Quat, Vec3};

use crate::{Archive, p};

/// Position, rotation and scale of a GameObject, and its place in the hierarchy.
///
/// Local values are public; after changing them through [`crate::Scene::transform_mut`] the guard marks the
/// subtree dirty. World values are computed lazily by the scene ([`crate::Scene::local_to_world`] and friends).
#[derive(Debug)]
pub struct Transform {
    /// Component id of the Transform (distinct from the GameObject id).
    pub id: ObjectId,
    pub local_position: Vec3,
    pub local_rotation: Quat,
    pub local_scale: Vec3,
    pub(crate) parent: Option<ObjectId>,
    pub(crate) children: Vec<ObjectId>,
    pub(crate) world: Cell<Mat4>,
    pub(crate) world_rotation: Cell<Quat>,
    pub(crate) normal: Cell<Mat4>,
    pub(crate) normal_version: Cell<u32>,
    pub(crate) dirty: Cell<bool>,
    pub(crate) version: u32,
}

impl Default for Transform {
    fn default() -> Self {
        Self {
            id: NULL_ID,
            local_position: Vec3::ZERO,
            local_rotation: Quat::IDENTITY,
            local_scale: Vec3::ONE,
            parent: None,
            children: Vec::new(),
            world: Cell::new(Mat4::IDENTITY),
            world_rotation: Cell::new(Quat::IDENTITY),
            normal: Cell::new(Mat4::IDENTITY),
            normal_version: Cell::new(u32::MAX),
            dirty: Cell::new(true),
            version: 0,
        }
    }
}

impl Transform {
    pub const TYPE_NAME: &'static str = "Transform";

    /// The parent GameObject.
    pub fn parent(&self) -> Option<ObjectId> {
        self.parent
    }
    /// Child GameObjects in sibling order.
    pub fn children(&self) -> &[ObjectId] {
        &self.children
    }
    pub fn local_matrix(&self) -> Mat4 {
        Mat4::trs(self.local_position, self.local_rotation, self.local_scale)
    }
    /// Changes whenever this transform or an ancestor moves: lets systems skip objects that did not move.
    pub fn version(&self) -> u32 {
        self.version
    }
    pub fn euler_angles(&self) -> Vec3 {
        self.local_rotation.to_euler()
    }

    /// The serialized properties as JSON (writing does not need `&mut`).
    pub fn props_json(&self) -> serde_json::Map<String, zengine_core::Json> {
        let mut props = serde_json::Map::new();
        let mut ar = crate::JsonWriter::new(&mut props);
        let (mut pos, mut rot, mut scale) = (self.local_position, self.local_rotation, self.local_scale);
        ar.vector(&p("position"), &mut pos);
        ar.rotation(&p("rotation"), &mut rot);
        ar.vector(&p("scale"), &mut scale);
        props
    }

    /// Serialized properties (the caller marks the transform dirty after reading).
    pub fn describe(&mut self, ar: &mut dyn Archive) {
        ar.vector(&p("position"), &mut self.local_position);
        ar.rotation(&p("rotation"), &mut self.local_rotation);
        ar.vector(&p("scale"), &mut self.local_scale);
    }
}
