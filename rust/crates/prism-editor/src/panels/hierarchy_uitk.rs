//! The Hierarchy window's content on UI Toolkit (C++ `HierarchyUITK.cpp`, 387 lines): the scene tree (TreeView),
//! selection (click, Ctrl, Shift with `EditorApp::range_select` over `hierarchy_order`), rename, drag & drop
//! re-parenting, visibility / pickability toggles, context menus (`draw_hierarchy_context_items`).
//!
//! STUB. To port: `DrawUITKHierarchy`; C++ members `uitkHierarchy_` (a `UiHost`), `hierarchyOrder_` (shared:
//! `EditorApp::hierarchy_order`), `hierarchyDirty_` (`EditorApp::hierarchy_dirty`).

use crate::app::EditorApp;

#[derive(Default)]
pub struct State {}

impl EditorApp {
    /// The window content (called inside the Hierarchy dock window).
    pub fn draw_uitk_hierarchy(&mut self) {
        self.hierarchy_order_prev = std::mem::take(&mut self.hierarchy_order);
        self.placeholder_content("Hierarchy");
    }
}
