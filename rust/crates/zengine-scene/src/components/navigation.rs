//! Navigation components (port of the component part of Navigation.h): NavMeshSurface, NavMeshModifier,
//! NavMeshModifierVolume, OffMeshLink, NavMeshObstacle and NavMeshAgent. Baking, paths and agent movement live in
//! zengine-nav.

use std::any::Any;
use std::sync::Arc;

use zengine_core::ObjectId;
use zengine_math::{Quat, Vec3};

use crate::{Component, describe_fields, p, p_asset, p_range};

pub const NAV_AREA_WALKABLE: i32 = 0;
pub const NAV_AREA_NOT_WALKABLE: i32 = 1;
pub const NAV_AREA_JUMP: i32 = 2;
pub const NAV_MAX_AREAS: i32 = 32;

/// Bake parameters of a NavMeshSurface (also stored in the baked data).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NavBuildSettings {
    pub agent_radius: f32,
    pub agent_height: f32,
    pub max_slope: f32,
    pub step_height: f32,
    /// 0: agent_radius / 3.
    pub cell_size: f32,
    /// Vertical rasterization step.
    pub cell_height: f32,
    /// When true, bakes in the 2D XY plane from 2D colliders and TilemapCollider2D instead of 3D XZ geometry.
    pub is_2d: bool,
}

impl Default for NavBuildSettings {
    fn default() -> Self {
        Self {
            agent_radius: 0.5,
            agent_height: 2.0,
            max_slope: 45.0,
            step_height: 0.4,
            cell_size: 0.0,
            cell_height: 0.05,
            is_2d: false,
        }
    }
}

/// Bakes the walkable space of its geometry (`zengine_nav::NavigationSystem::bake`).
#[derive(Clone, Debug)]
pub struct NavMeshSurface {
    pub build: NavBuildSettings,
    /// 0 all objects, 1 inside the volume, 2 this object's children.
    pub collect_objects: i32,
    /// Volume (local space) for `collect_objects == 1`.
    pub center: Vec3,
    pub size: Vec3,
    /// 0 render meshes, 1 physics colliders.
    pub use_geometry: i32,
    pub layer_mask: i32,
    pub default_area: i32,
    /// Asset reference of the baked data (.navmesh).
    pub nav_mesh_data: String,
    /// Runtime: the loaded or freshly built `zengine_nav::NavMeshData` (zengine-nav reads and sets it through
    /// `surface_data` / `set_surface_data`; the type lives there).
    pub data: Option<Arc<dyn Any + Send + Sync>>,
}

impl Default for NavMeshSurface {
    fn default() -> Self {
        Self {
            build: NavBuildSettings::default(),
            collect_objects: 0,
            center: Vec3::new(0.0, 2.0, 0.0),
            size: Vec3::new(20.0, 10.0, 20.0),
            use_geometry: 0,
            layer_mask: -1,
            default_area: NAV_AREA_WALKABLE,
            nav_mesh_data: String::new(),
            data: None,
        }
    }
}

impl Component for NavMeshSurface {
    fn type_name(&self) -> &'static str {
        "NavMeshSurface"
    }
    describe_fields!(self, ar => {
        float(p_range("agentRadius", 0.05, 5.0), self.build.agent_radius);
        float(p_range("agentHeight", 0.1, 10.0), self.build.agent_height);
        float(p_range("maxSlope", 0.0, 60.0), self.build.max_slope);
        float(p_range("stepHeight", 0.0, 2.0), self.build.step_height);
        float(p_range("cellSize", 0.0, 1.0), self.build.cell_size);
        bool(p("is2D"), self.build.is_2d);
        choice(
            p("collectObjects"),
            self.collect_objects,
            &["All Objects", "Volume", "Current Object Hierarchy"],
        );
        vector(p("center"), self.center);
        vector(p("size"), self.size);
        choice(p("useGeometry"), self.use_geometry, &["Render Meshes", "Physics Colliders"]);
        int(p("layerMask").layer_mask(), self.layer_mask);
        int(p_range("defaultArea", 0.0, (NAV_MAX_AREAS - 1) as f32), self.default_area);
        asset_ref(p_asset("navMeshData", "NavMesh").read_only(), self.nav_mesh_data);
    });
}

/// Overrides the area of (or excludes) an object, and optionally its children, when baking.
#[derive(Clone, Debug)]
pub struct NavMeshModifier {
    pub override_area: bool,
    pub area: i32,
    pub ignore_from_build: bool,
    pub apply_to_children: bool,
}

impl Default for NavMeshModifier {
    fn default() -> Self {
        Self { override_area: false, area: NAV_AREA_WALKABLE, ignore_from_build: false, apply_to_children: true }
    }
}

impl Component for NavMeshModifier {
    fn type_name(&self) -> &'static str {
        "NavMeshModifier"
    }
    describe_fields!(self, ar => {
        bool(p("overrideArea"), self.override_area);
        int(p_range("area", 0.0, (NAV_MAX_AREAS - 1) as f32), self.area);
        bool(p("ignoreFromBuild"), self.ignore_from_build);
        bool(p("applyToChildren"), self.apply_to_children);
    });
}

/// Paints the area of the baked cells inside a box (Not Walkable removes them).
#[derive(Clone, Debug)]
pub struct NavMeshModifierVolume {
    pub center: Vec3,
    pub size: Vec3,
    pub area: i32,
}

impl Default for NavMeshModifierVolume {
    fn default() -> Self {
        Self { center: Vec3::ZERO, size: Vec3::new(4.0, 4.0, 4.0), area: NAV_AREA_NOT_WALKABLE }
    }
}

impl Component for NavMeshModifierVolume {
    fn type_name(&self) -> &'static str {
        "NavMeshModifierVolume"
    }
    describe_fields!(self, ar => {
        vector(p("center"), self.center);
        vector(p("size"), self.size);
        int(p_range("area", 0.0, (NAV_MAX_AREAS - 1) as f32), self.area);
    });
}

/// A jump/teleport connection between two points of the navmesh.
#[derive(Clone, Debug)]
pub struct OffMeshLink {
    /// GameObjects (0 = this object for the start).
    pub start_transform: ObjectId,
    pub end_transform: ObjectId,
    pub bi_directional: bool,
    pub activated: bool,
    /// < 0: distance x area cost.
    pub cost_override: f32,
    pub area: i32,
}

impl Default for OffMeshLink {
    fn default() -> Self {
        Self {
            start_transform: 0,
            end_transform: 0,
            bi_directional: true,
            activated: true,
            cost_override: -1.0,
            area: NAV_AREA_JUMP,
        }
    }
}

impl Component for OffMeshLink {
    fn type_name(&self) -> &'static str {
        "OffMeshLink"
    }
    describe_fields!(self, ar => {
        object_ref(p("startTransform"), self.start_transform);
        object_ref(p("endTransform"), self.end_transform);
        bool(p("biDirectional"), self.bi_directional);
        bool(p("activated"), self.activated);
        float(p("costOverride"), self.cost_override);
        int(p_range("area", 0.0, (NAV_MAX_AREAS - 1) as f32), self.area);
    });
    fn remap_object_refs(&mut self, map: &dyn Fn(ObjectId) -> ObjectId) {
        self.start_transform = map(self.start_transform);
        self.end_transform = map(self.end_transform);
    }
}

/// Agents steer around it; with `carve` it cuts the cells under it out of the navmesh.
#[derive(Clone, Debug)]
pub struct NavMeshObstacle {
    /// 0 capsule, 1 box.
    pub shape: i32,
    /// Capsule: size.x = radius * 2, size.y = height.
    pub center: Vec3,
    pub size: Vec3,
    pub carve: bool,
    pub move_threshold: f32,
    // --- runtime (not serialized)
    pub carved_at: Vec3,
    pub carved_rot: Quat,
    pub carved: bool,
}

impl Default for NavMeshObstacle {
    fn default() -> Self {
        Self {
            shape: 1,
            center: Vec3::ZERO,
            size: Vec3::ONE,
            carve: false,
            move_threshold: 0.1,
            carved_at: Vec3::ZERO,
            carved_rot: Quat::IDENTITY,
            carved: false,
        }
    }
}

impl Component for NavMeshObstacle {
    fn type_name(&self) -> &'static str {
        "NavMeshObstacle"
    }
    describe_fields!(self, ar => {
        choice(p("shape"), self.shape, &["Capsule", "Box"]);
        vector(p("center"), self.center);
        vector(p("size"), self.size);
        bool(p("carve"), self.carve);
        float(p_range("moveThreshold", 0.0, 2.0), self.move_threshold);
    });
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum NavPathStatus {
    Complete = 0,
    Partial = 1,
    #[default]
    Invalid = 2,
}

/// Follows navmesh paths with acceleration, braking and simple avoidance.
#[derive(Clone, Debug)]
pub struct NavMeshAgent {
    pub speed: f32,
    pub angular_speed: f32,
    pub acceleration: f32,
    pub stopping_distance: f32,
    pub auto_braking: bool,
    pub radius: f32,
    pub height: f32,
    pub base_offset: f32,
    pub avoidance_priority: i32,
    pub area_mask: i32,
    pub update_position: bool,
    pub update_rotation: bool,
    /// When false (2D XY games), prevents tilting X/Y axes when orienting the agent.
    pub update_up_axis: bool,
    pub auto_traverse_off_mesh_link: bool,
    pub auto_repath: bool,
    // --- runtime (not serialized)
    pub has_destination: bool,
    pub is_stopped: bool,
    pub on_link: bool,
    pub destination: Vec3,
    pub velocity: Vec3,
    pub next_position: Vec3,
    pub corners: Vec<Vec3>,
    /// Remaining length from each corner (spatial, XZ, XY), built only when replacing a route.
    pub path_lengths: Vec<Vec3>,
    /// Per corner: index of an off-mesh link that starts there (-1 otherwise).
    pub link_at: Vec<i32>,
    pub corner: i32,
    pub path_status: NavPathStatus,
    pub path_version: u32,
    pub link_start: Vec3,
    pub link_end: Vec3,
    pub link_t: f32,
    pub initialized: bool,
}

impl Default for NavMeshAgent {
    fn default() -> Self {
        Self {
            speed: 3.5,
            angular_speed: 120.0,
            acceleration: 8.0,
            stopping_distance: 0.0,
            auto_braking: true,
            radius: 0.5,
            height: 2.0,
            base_offset: 0.0,
            avoidance_priority: 50,
            area_mask: -1,
            update_position: true,
            update_rotation: true,
            update_up_axis: true,
            auto_traverse_off_mesh_link: true,
            auto_repath: true,
            has_destination: false,
            is_stopped: false,
            on_link: false,
            destination: Vec3::ZERO,
            velocity: Vec3::ZERO,
            next_position: Vec3::ZERO,
            corners: Vec::new(),
            path_lengths: Vec::new(),
            link_at: Vec::new(),
            corner: 0,
            path_status: NavPathStatus::Invalid,
            path_version: 0,
            link_start: Vec3::ZERO,
            link_end: Vec3::ZERO,
            link_t: 0.0,
            initialized: false,
        }
    }
}

impl NavMeshAgent {
    pub fn replace_corners(&mut self, corners: Vec<Vec3>) {
        self.corners = corners;
        self.path_lengths.clear();
        let mut tail = Vec3::ZERO;
        self.path_lengths.resize(self.corners.len(), tail);
        for i in (0..self.corners.len().saturating_sub(1)).rev() {
            let v = self.corners[i + 1] - self.corners[i];
            tail += Vec3::new(v.length(), (v.x * v.x + v.z * v.z).sqrt(), (v.x * v.x + v.y * v.y).sqrt());
            self.path_lengths[i] = tail;
        }
    }

    pub fn remaining_distance(&self) -> f32 {
        if !self.has_destination {
            return 1e30;
        }
        let i = self.corner as usize;
        let Some(&next) = self.corners.get(i) else {
            return 0.;
        };
        (next - self.next_position).length() + self.path_lengths.get(i).map_or(0., |l| l.x)
    }
}

impl Component for NavMeshAgent {
    fn type_name(&self) -> &'static str {
        "NavMeshAgent"
    }
    describe_fields!(self, ar => {
        float(p_range("speed", 0.0, 50.0), self.speed);
        float(p_range("angularSpeed", 0.0, 1000.0), self.angular_speed);
        float(p_range("acceleration", 0.0, 100.0), self.acceleration);
        float(p_range("stoppingDistance", 0.0, 10.0), self.stopping_distance);
        bool(p("autoBraking"), self.auto_braking);
        float(p_range("radius", 0.05, 5.0), self.radius);
        float(p_range("height", 0.1, 10.0), self.height);
        float(p("baseOffset"), self.base_offset);
        int(p_range("avoidancePriority", 0.0, 99.0), self.avoidance_priority);
        int(p("areaMask"), self.area_mask);
        bool(p("updatePosition"), self.update_position);
        bool(p("updateRotation"), self.update_rotation);
        bool(p("updateUpAxis"), self.update_up_axis);
        bool(p("autoTraverseOffMeshLink"), self.auto_traverse_off_mesh_link);
        bool(p("autoRepath"), self.auto_repath);
    });
}

pub(crate) fn register_navigation_components() {
    use crate::ComponentRegistry as R;
    R::register_type::<NavMeshSurface>("NavMeshSurface", true);
    R::register_type::<NavMeshModifier>("NavMeshModifier", true);
    R::register_type::<NavMeshModifierVolume>("NavMeshModifierVolume", true);
    R::register_type::<OffMeshLink>("OffMeshLink", true);
    R::register_type::<NavMeshObstacle>("NavMeshObstacle", true);
    R::register_type::<NavMeshAgent>("NavMeshAgent", true);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn path_lengths_follow_replacement_and_distinguish_movement_planes() {
        let mut a = NavMeshAgent { has_destination: true, corner: 1, ..NavMeshAgent::default() };
        a.replace_corners(vec![Vec3::ZERO, Vec3::new(1., 0., 0.), Vec3::new(1., 3., 4.)]);
        assert_eq!(a.remaining_distance(), 6.);
        assert_eq!(a.path_lengths[1], Vec3::new(5., 4., 3.));
        a.replace_corners(vec![Vec3::ZERO, Vec3::new(0., 3., 0.), Vec3::new(0., 4., 0.)]);
        assert_eq!(a.remaining_distance(), 4.);
        a.replace_corners(Vec::new());
        assert_eq!(a.remaining_distance(), 0.);
    }
}
