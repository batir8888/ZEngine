//! The Scene and Game views (C++ `SceneView.cpp`, 1626 lines): rendering the views into render targets
//! (`RenderViews`), the editor camera (`EditorApp::cam`), picking, box selection, gizmos (move / rotate / scale /
//! rect / transform tools, `EditorApp::tool`), the orientation gizmo, scene icons, collider shapes and the physics
//! debugger, scene visibility (`EditorApp::scene_hidden` / `scene_pick_locked`, saved per scene), the Game view
//! sizes and its settings, terrain sculpting.
//!
//! STUB. To port: `DrawSceneView`, `DrawGameView`, `RenderViews`, `BuildSceneOverlays`, `UpdateGizmo`,
//! `DrawGizmo`, `DrawSceneIcons`, `GizmoSize`, `GizmoAxis`, `ToolHas`, `RectFrame`, `NearestVertex`,
//! `HandlePosition`, `BoxSelect`, `AlignSceneView`, `DrawOrientationGizmo`, `PickObject`, `AddLayerIgnores`,
//! `SyncSceneVisibility`, `SaveSceneVisibility`, `SetSceneFlag`, `ToggleSelectionVisibility`, `DrawColliderShapes`,
//! `DrawPhysicsDebug`, `DrawPhysicsDebugger`, `LoadGameViewSettings`, `SaveGameViewSettings`.
//! C++ members: `sceneRT_`, `gameRT_`, `sceneSize_`, `gameSize_`, `gizmo_` (GizmoState), `groupStart_`,
//! `boxArmed_` / `boxActive_` / `boxStart_`, `viewAnim*`, `sceneImageMin_` / `sceneImageSize_`, `sceneView_`,
//! `sceneProj_`, `eulerCache*`, `gameSizes_`, `gameSizeIndex_`, `customGame*`, `gameScale_`, `showStats_`,
//! `gameGizmos_`, `gameRender_`, `muteAudio_`, `physDebug_`, `physDebugStats_`, `terrain*`, `visibilityScene_`,
//! `liveFieldCache_`, `uiDragMode_`. Shared with other modules (in `EditorApp`): `cam`, `tool`, `local_space`,
//! `handle_center`, `draw_mode`, `show_grid`, `show_gizmos`, `snap`, `scene_fx`, `layer_hidden`, `layer_locked`,
//! `scene_hidden`, `scene_pick_locked`, `scene_hovered` / `focused` / `shown`, `game_*`, `camera_drag`.

use prism_math::Vec2;

use crate::app::EditorApp;

#[derive(Default)]
pub struct State {
    /// GameObject > 3D Object > Terrain turns sculpting on.
    pub terrain_sculpt: bool,
}

impl EditorApp {
    pub fn draw_scene_view(&mut self) {
        self.dock_window(
            "Scene",
            Vec2::default(),
            |a| &mut a.show.scene,
            |app| {
                app.scene_shown = true;
                app.placeholder_content("Scene");
            },
        );
    }

    pub fn draw_game_view(&mut self) {
        self.dock_window(
            "Game",
            Vec2::default(),
            |a| &mut a.show.game,
            |app| {
                app.game_shown = true;
                app.placeholder_content("Game");
            },
        );
    }

    /// Renders the Scene and Game views that were shown this frame into their targets.
    pub fn render_views(&mut self) {}

    pub fn draw_physics_debugger(&mut self) {
        self.dock_window(
            "Physics Debugger",
            Vec2::new(360.0, 300.0),
            |a| &mut a.show.physics_debugger,
            |app| app.placeholder_content("Physics Debugger"),
        );
    }

    pub fn load_game_view_settings(&mut self) {}

    /// Scene View/Toggle Visibility (H): hides or shows the selection in the Scene view.
    pub fn toggle_selection_visibility(&mut self) {
        let objs = self.selected_objects();
        let hide = objs.iter().any(|id| !self.scene_hidden.contains(id));
        for id in objs {
            if hide {
                self.scene_hidden.insert(id);
            } else {
                self.scene_hidden.remove(&id);
            }
        }
    }

    pub fn terrain_sculpt_requested(&mut self) {
        self.scene_view.terrain_sculpt = true;
    }

    /// Automation: "physics-debug" (debugger with colliders and contacts).
    pub fn scene_view_test_command(&mut self, c: &str) -> bool {
        if c == "physics-debug" {
            self.show.physics_debugger = true;
            return true;
        }
        false
    }
}
