//! Navigation in the editor (C++ `NavigationWindow.cpp`, 123 lines): the Navigation window (areas, bake of the
//! scene's NavMeshSurfaces), the surface inspector, the nav mesh and path overlays of the Scene view.
//!
//! STUB. To port: `BakeNavSurface`, `ClearNavSurface`, `DrawNavSurfaceInspector`, `DrawNavigationWindow`,
//! `DrawNavMeshOverlay`; C++ members `showNavMesh_`, `showNavPaths_`, `navReport_`. Automation: "nav-bake",
//! `"nav-destination:<agent>|x y z"`.

use prism_math::Vec2;

use crate::app::EditorApp;
use prism_core::ObjectId;

#[derive(Default)]
pub struct State {}

impl EditorApp {
    pub fn draw_navigation_window(&mut self) {
        self.dock_window(
            "Navigation",
            Vec2::new(380.0, 420.0),
            |a| &mut a.show.navigation,
            |app| app.placeholder_content("Navigation"),
        );
    }

    pub fn navigation_test_command(&mut self, _c: &str) -> bool {
        false
    }
}

/// Entry points other modules call (Inspector, Scene view).
impl EditorApp {
    /// The NavMeshSurface component's inspector (immediate-mode items of an Inspector pass).
    pub fn draw_nav_surface_inspector(&mut self, _surface: ObjectId) {}

    /// Bakes one NavMeshSurface component: true on success.
    pub fn bake_nav_surface(&mut self, _surface: ObjectId) -> bool {
        false
    }

    pub fn clear_nav_surface(&mut self, _surface: ObjectId) {}

    /// The baked nav mesh and agent paths over the Scene view.
    pub fn draw_nav_mesh_overlay(&mut self) {}
}
