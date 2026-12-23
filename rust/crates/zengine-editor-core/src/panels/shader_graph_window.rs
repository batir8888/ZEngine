//! Shader Graph window state and forwarding hooks (implementation in `zengine-editor-graphs`).

use zengine_core::Json;
use zengine_math::Vec2;
use zengine_render::RenderTarget;
use zengine_render::shadergraph::ShaderGraph;
use zengine_scene::Scene;

use crate::app::EditorApp;
use crate::panels::canvas_uitk::Canvas;

/// C++ `GraphEditorState` (+ `graphValueEdit_`).
pub struct State {
    pub open: bool,
    pub dirty: bool,
    pub show_code: bool,
    pub moved: bool,
    pub panned: bool,
    pub pending_commit: bool,
    pub want_undo: bool,
    pub want_redo: bool,
    pub path: String,
    pub code: String,
    pub graph: ShaderGraph,
    pub last_saved: Json,
    pub last_state: Json,
    pub undo: Vec<Json>,
    pub redo: Vec<Json>,
    pub pan: Vec2,
    pub zoom: f32,
    pub add_at: Vec2,
    pub selected: i32,
    pub selection: Vec<i32>,
    pub selected_group: i32,
    pub drag_group: i32,
    pub ctx_group: i32,
    pub band: Option<Vec2>,
    pub minimap: bool,
    pub minimap_drag: bool,
    pub drag_from_node: i32,
    pub drag_from_port: i32,
    pub connect_from_node: i32,
    pub connect_from_port: i32,
    pub preview_node: i32,
    pub preview_port: i32,
    pub drag_node: i32,
    pub field_node: i32,
    pub field_port: i32,
    pub field_comp: i32,
    pub ctx_node: i32,
    pub field_start_x: f32,
    pub field_start_v: f32,
    pub right_pending: bool,
    pub yaw: f32,
    pub pitch: f32,
    pub version: u64,
    pub material_version: u64,
    pub main_preview_version: u64,
    pub main_material_version: u64,
    pub node_preview_version: u64,
    pub node_material_version: u64,
    pub node_preview_key: i32,
    pub main_preview_render_sig: u64,
    pub node_preview_render_sig: u64,
    pub last_compile_time: f64,
    pub errors: Vec<String>,
    pub preview_keywords: Vec<String>,
    pub preview_scene: Option<Scene>,
    pub main_rt: Option<RenderTarget>,
    pub node_rt: Option<RenderTarget>,
    pub value_edit: bool,
    pub uniform_edit: bool,
    pub canvas: Canvas,
    pub drag_installed: bool,
}

impl Default for State {
    fn default() -> Self {
        Self {
            open: false,
            dirty: false,
            show_code: false,
            moved: false,
            panned: false,
            pending_commit: false,
            want_undo: false,
            want_redo: false,
            path: String::new(),
            code: String::new(),
            graph: ShaderGraph::new_graph(false),
            last_saved: Json::Null,
            last_state: Json::Null,
            undo: Vec::new(),
            redo: Vec::new(),
            pan: Vec2::new(40.0, 40.0),
            zoom: 1.0,
            add_at: Vec2::default(),
            selected: -1,
            selection: Vec::new(),
            selected_group: -1,
            drag_group: -1,
            ctx_group: -1,
            band: None,
            minimap: true,
            minimap_drag: false,
            drag_from_node: -1,
            drag_from_port: 0,
            connect_from_node: -1,
            connect_from_port: 0,
            preview_node: -1,
            preview_port: 0,
            drag_node: -1,
            field_node: -1,
            field_port: 0,
            field_comp: 0,
            ctx_node: -1,
            field_start_x: 0.0,
            field_start_v: 0.0,
            right_pending: false,
            yaw: 25.0,
            pitch: 15.0,
            version: 1,
            material_version: 1,
            main_preview_version: 0,
            main_material_version: 0,
            node_preview_version: 0,
            node_material_version: 0,
            node_preview_key: -1,
            main_preview_render_sig: 0,
            node_preview_render_sig: 0,
            last_compile_time: -1.0,
            errors: Vec::new(),
            preview_keywords: Vec::new(),
            preview_scene: None,
            main_rt: None,
            node_rt: None,
            value_edit: false,
            uniform_edit: false,
            canvas: Canvas::new("Shader Graph"),
            drag_installed: false,
        }
    }
}

impl State {
    /// Selects one node (none for -1).
    pub fn select_node(&mut self, id: i32) {
        self.selected = id;
        self.selection = if id >= 0 { vec![id] } else { Vec::new() };
    }
}

impl EditorApp {
    pub fn shader_graph_open(&self) -> bool {
        self.shader_graph_window.open
    }
    pub fn open_shader_graph(&mut self, path: &str) {
        (crate::hooks::get().graphs.open_shader_graph)(self, path);
    }
    pub fn save_shader_graph(&mut self) {
        (crate::hooks::get().graphs.save_shader_graph)(self);
    }
    pub fn graph_commit(&mut self) {
        (crate::hooks::get().graphs.graph_commit)(self);
    }
    pub fn create_graph_node(&mut self, created: &str) {
        (crate::hooks::get().graphs.create_graph_node)(self, created);
    }
    pub fn draw_shader_graph_window(&mut self) {
        (crate::hooks::get().graphs.draw_shader_graph_window)(self);
    }
    pub fn shader_graph_test_command(&mut self, c: &str) -> bool {
        (crate::hooks::get().graphs.shader_graph_test_command)(self, c)
    }
    pub fn create_shader_graph_asset(&mut self, folder: &str, subgraph: bool, target: &str) -> String {
        (crate::hooks::get().graphs.create_shader_graph_asset)(self, folder, subgraph, target)
    }
}
