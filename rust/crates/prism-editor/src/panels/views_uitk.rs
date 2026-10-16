//! The Scene and Game view toolbars on UI Toolkit (C++ `ViewsUITK.cpp`, 419 lines): tools, pivot / space, draw
//! mode, 2D, lighting and effects, gizmos, layers menu, snap popup; Game view sizes, scale, stats, maximize on play.
//!
//! STUB. To port: `BuildSceneToolbarUI`, `BuildGameToolbarUI`, `DrawLayersMenu`, `OpenSnapPopup` (uses
//! `EditorApp::open_popup_form`); C++ member `gameCustomRow_`, `snapMenuRequest_`. (`ToScreen` is
//! `EditorApp::to_screen`.) Automation: "snap-menu", `"game-size:<name>"`, "game-stats".

use crate::app::EditorApp;

#[derive(Default)]
pub struct State {}

impl EditorApp {
    pub fn views_test_command(&mut self, _c: &str) -> bool {
        false
    }
}
