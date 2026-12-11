//! VFX Graph window state and forwarding hooks (implementation in `zengine-editor-graphs`).

use zengine_core::Json;
use zengine_render::vfx::VfxAsset;

use crate::app::EditorApp;

#[derive(Default)]
pub struct State {
    pub open: bool,
    pub dirty: bool,
    pub path: String,
    pub asset: VfxAsset,
    pub last_state: Json,
    pub undo: Vec<Json>,
    pub redo: Vec<Json>,
}

impl EditorApp {
    pub fn vfx_graph_open(&self) -> bool {
        self.vfx_graph_window.open
    }
    pub fn open_vfx_graph(&mut self, path: &str) {
        (crate::hooks::get().graphs.open_vfx_graph)(self, path);
    }
    pub fn save_vfx_graph(&mut self) {
        (crate::hooks::get().graphs.save_vfx_graph)(self);
    }
    pub fn vfx_commit(&mut self) {
        (crate::hooks::get().graphs.vfx_commit)(self);
    }
    pub fn vfx_undo(&mut self, redo: bool) {
        (crate::hooks::get().graphs.vfx_undo)(self, redo);
    }
    pub fn create_vfx_asset(&mut self, folder: &str) -> String {
        (crate::hooks::get().graphs.create_vfx_asset)(self, folder)
    }
    pub fn draw_vfx_graph_window(&mut self) {
        (crate::hooks::get().graphs.draw_vfx_graph_window)(self);
    }
    pub fn vfx_graph_test_command(&mut self, c: &str) -> bool {
        (crate::hooks::get().graphs.vfx_graph_test_command)(self, c)
    }
}
