//! The Project window's content on UI Toolkit (C++ `ProjectUITK.cpp`, 389 lines): the folder tree, the asset grid
//! / list of `EditorApp::current_folder`, selection (`EditorApp::selected_asset`), rename, drag & drop (payloads
//! "PRISM_ASSET"), context menus, the VCS badges.
//!
//! STUB. To port: `DrawUITKProject`; C++ member `uitkProject_`.

use crate::app::EditorApp;

#[derive(Default)]
pub struct State {}

impl EditorApp {
    /// The window content (called inside the Project dock window and the Content Drawer).
    pub fn draw_uitk_project(&mut self) {
        self.placeholder_content("Project");
    }
}
