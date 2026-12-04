//! The editor's panels, windows and tools: one module per C++ source file of `editor/src`.
//!
//! Each module owns a `State` struct (held by `EditorApp` in a field named after the module) and adds its entry
//! points to `EditorApp` in `impl EditorApp` blocks. Until a module is ported its entry points are stubs: windows
//! show a placeholder, queries return neutral values. The module docs list the C++ functions and members to port.

pub mod animation_editor;
pub mod asset_tools_uitk;
pub mod audio_editor;
pub mod build_pipeline;
pub mod canvas_uitk;
pub mod cloth_tools;
pub mod code_preview;
pub mod console_uitk;
pub mod dev_tools_uitk;
pub mod diagnostics_uitk;
pub mod dialogs_uitk;
pub mod editor_scripting;
pub mod entities_window;
pub mod exe_resources;
pub mod frame_debugger;
pub mod hierarchy_uitk;
pub mod input_actions_editor;
pub mod inspector_uitk;
pub mod lighting_window;
pub mod memory_profiler;
pub mod navigation_window;
pub mod overlays;
pub mod overlays_uitk;
pub mod package_manager_window;
#[allow(clippy::module_inception)]
pub mod panels;
pub mod profiler_window;
pub mod project_uitk;
pub mod scene_view;
pub mod script_fields;
pub mod script_ide;
pub mod settings_uitk;
pub mod shader_editor;
pub mod shader_graph_window;
pub mod test_runner_window;
pub mod tile_palette_window;
pub mod timeline_uitk;
pub mod timeline_window;
pub mod ui_builder_window;
pub mod ui_debugger_window;
pub mod ui_editor;
pub mod ui_toolkit_windows;
pub mod version_control;
pub mod vfx_graph_window;
pub mod views_uitk;
#[cfg(windows)]
pub mod vs_automation;
pub mod web_server;
