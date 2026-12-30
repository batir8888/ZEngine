//! ZEngine editor facade crate: wires `zengine-editor-core` with the panel crates and provides the `zengine-editor`
//! executable.

pub use zengine_editor_core::{
    Args, EditorApp, EditorCommand, EditorExtensions, EditorServiceBridge, app, asset_ops, automation, component_ops,
    dock, edit, form, frame, gui, host, icons, imtk, json_dump, layouts, menu, menus, platform, progress, remote,
    search, shell, shortcuts, stages, tasks, theme, undo, windows,
};

pub mod panels {
    #[cfg(windows)]
    pub use zengine_editor_core::panels::vs_automation;
    pub use zengine_editor_core::panels::{
        audio_editor, canvas_uitk, cloth_tools, console_uitk, dialogs_uitk, entities_window, frame_debugger,
        hierarchy_uitk, input_actions_editor, inspector_uitk, lighting_window, navigation_window, overlays,
        overlays_uitk, package_manager_window, panels, project_uitk, scene_view, script_ide, settings_uitk,
        test_runner_window, ui_editor, version_control, views_uitk,
    };
    pub use zengine_editor_graphs::{
        animation_editor, shader_editor, shader_graph_window, tile_palette_window, timeline_uitk, timeline_window,
        vfx_graph_window,
    };
    pub use zengine_editor_scripting::{editor_scripting, script_fields};
    pub use zengine_editor_tools::{
        asset_tools_uitk, build_pipeline, code_preview, dev_tools_uitk, diagnostics_uitk, exe_resources,
        memory_profiler, profiler_window, ui_builder_window, ui_debugger_window, ui_toolkit_windows, web_server,
    };
}

/// Builds the full [`EditorExtensions`] bundle wiring all panel crates into an [`EditorApp`].
pub fn extensions() -> EditorExtensions {
    EditorExtensions {
        build_id: zengine_build::id(),
        graphs: zengine_editor_graphs::extensions(),
        tools: zengine_editor_tools::extensions(),
        scripting: zengine_editor_scripting::extensions(),
    }
}

/// Creates an [`EditorApp`] with all panel extensions attached.
pub fn new_app(args: Args) -> EditorApp {
    EditorApp::with_extensions(args, extensions())
}

/// Runs the editor with command-line arguments and all panel extensions attached.
pub fn main_with_args(args: Vec<String>) -> i32 {
    zengine_editor_core::run_with_args(args, extensions())
}
