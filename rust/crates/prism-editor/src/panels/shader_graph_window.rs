//! The Shader Graph editor (C++ `ShaderGraphWindow.cpp`, 974 lines): node canvas, blackboard, inspector, generated
//! code view, node and main previews (rendered with the renderer), its own undo stack.
//!
//! STUB. To port: `OpenShaderGraph`, `SaveShaderGraph`, `GraphCommit`, `CreateShaderGraphAsset`,
//! `RenderGraphPreview`, `DrawShaderGraphWindow`, `DrawShaderGraphPreviews`, `CreateGraphNode`, `OpenAddNodeMenu`,
//! `BuildShaderGraphToolbarUI`, `BuildShaderGraphBlackboardUI`, `BuildShaderGraphInspectorUI`, `BuildShaderCodeUI`;
//! C++ members `graph_` (GraphEditorState: this module's `State`), `graphValueEdit_`. Automation commands
//! `"create-graph:<sub|unlit|lit>"`, `"graph-add:<type>|x y"`, "graph-connect:a b c d", `"graph-preview:<node>"`,
//! "graph-save".

use prism_math::Vec2;

use crate::app::EditorApp;

#[derive(Default)]
pub struct State {
    pub open: bool,
    pub path: String,
}

impl EditorApp {
    pub fn shader_graph_open(&self) -> bool {
        self.shader_graph_window.open
    }

    pub fn open_shader_graph(&mut self, path: &str) {
        self.shader_graph_window.open = true;
        self.shader_graph_window.path = path.to_string();
    }

    pub fn draw_shader_graph_window(&mut self) {
        self.dock_window(
            "Shader Graph",
            Vec2::new(900.0, 600.0),
            |a| &mut a.shader_graph_window.open,
            |app| app.placeholder_content("Shader Graph"),
        );
    }

    pub fn shader_graph_test_command(&mut self, _c: &str) -> bool {
        false
    }
}

/// Entry points other modules call (Project window).
impl EditorApp {
    /// A new shader graph (`subgraph`, or a `target` "Lit" / "Unlit" graph): the asset's path (empty: failed).
    pub fn create_shader_graph_asset(&mut self, _folder: &str, _subgraph: bool, _target: &str) -> String {
        String::new()
    }
}
