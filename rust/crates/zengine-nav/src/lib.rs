//! Navigation and AI movement (port of Navigation.h / Navigation.cpp, FR-WLD-04).
//!
//! A NavMeshSurface bakes the walkable space of its geometry into a [`NavMeshData`]: the scene is rasterized into
//! columns of solid spans (like Recast's heightfield), floors with enough head room and a gentle enough slope become
//! walkable cells, connected to neighbours within the step height and eroded by the agent radius. Several floors per
//! column are supported (bridges, multi-storey buildings). Paths are found with A* over the cells (area costs, area
//! masks, off-mesh links) and straightened by line-of-sight checks. NavMeshObstacles carve cells at run time;
//! NavMeshAgents follow paths with acceleration, braking and simple avoidance.
//!
//! The components live in zengine-scene (`zengine_scene::components`). The project's navigation areas (C++
//! `ProjectSettings::navAreas`) are passed in as a slice of [`NavArea`] until the engine settings are ported.

#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used))]

mod bake;
mod data;
mod system;

use std::any::Any;
use std::sync::Arc;

use serde_json::json;
use zengine_core::Json;

pub use bake::{bake, load, save};
pub use data::{NavMeshData, NavSpan};
pub use system::{NavHit, NavPath, NavigationSystem};
pub use zengine_scene::components::{
    NAV_AREA_JUMP, NAV_AREA_NOT_WALKABLE, NAV_AREA_WALKABLE, NAV_MAX_AREAS, NavBuildSettings, NavMeshAgent,
    NavMeshModifier, NavMeshModifierVolume, NavMeshObstacle, NavMeshSurface, NavPathStatus, OffMeshLink,
};

/// A navigation area of the project (index = area id): 0 Walkable, 1 Not Walkable, 2 Jump, then user areas. The
/// cost multiplies the distance walked through it.
#[derive(Clone, Debug, PartialEq)]
pub struct NavArea {
    pub name: String,
    pub cost: f32,
}

impl NavArea {
    pub fn new(name: &str, cost: f32) -> Self {
        Self { name: name.to_owned(), cost }
    }
}

/// The areas of a new project (C++ `ProjectSettings::navAreas` default).
pub fn default_nav_areas() -> Vec<NavArea> {
    vec![NavArea::new("Walkable", 1.0), NavArea::new("Not Walkable", 1.0), NavArea::new("Jump", 2.0)]
}

/// Area id by name, -1 when there is none (C++ `ProjectSettings::NavAreaFromName`).
pub fn nav_area_from_name(areas: &[NavArea], name: &str) -> i32 {
    areas.iter().position(|a| a.name == name).map_or(-1, |i| i as i32)
}

/// The "navAreas" array of the project settings file.
pub fn nav_areas_to_json(areas: &[NavArea]) -> Json {
    Json::Array(areas.iter().map(|a| json!({"name": a.name, "cost": a.cost})).collect())
}

/// Reads a "navAreas" array; `None` when it is missing or has fewer than the 3 built-in areas (the caller keeps
/// its current list, as C++ does). At most [`NAV_MAX_AREAS`] are kept.
pub fn nav_areas_from_json(j: &Json) -> Option<Vec<NavArea>> {
    let a = j.as_array().filter(|a| a.len() >= 3)?;
    let mut out: Vec<NavArea> = a
        .iter()
        .map(|e| NavArea {
            name: e.get("name").and_then(Json::as_str).unwrap_or_default().to_owned(),
            cost: e.get("cost").and_then(Json::as_f64).unwrap_or(1.0) as f32,
        })
        .collect();
    out.truncate(NAV_MAX_AREAS as usize);
    Some(out)
}

/// The baked data held by a NavMeshSurface (its runtime `data` field).
pub fn surface_data(surface: &NavMeshSurface) -> Option<Arc<NavMeshData>> {
    surface.data.clone()?.downcast::<NavMeshData>().ok()
}

/// Stores baked or loaded data on a NavMeshSurface (C++ `surface->data = ...`).
pub fn set_surface_data(surface: &mut NavMeshSurface, data: Option<Arc<NavMeshData>>) {
    surface.data = data.map(|d| d as Arc<dyn Any + Send + Sync>);
}
