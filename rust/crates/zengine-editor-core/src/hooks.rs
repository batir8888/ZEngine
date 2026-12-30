//! Panel hook tables: allow leaf editor crates (`zengine-editor-graphs`, `zengine-editor-tools`,
//! `zengine-editor-scripting`) to register their window/inspector/test-command implementations with
//! `zengine-editor-core` without cyclic crate dependencies.

use std::path::Path;
use std::sync::{Arc, OnceLock};

use zengine_assets::{AssetRecord, Material};
use zengine_core::Json;
use zengine_math::{Mat4, Ray, Vec2};
use zengine_render::shader::{ComputeShaderAsset, ShaderAsset};
use zengine_scene::ObjectId;
use zengine_script::ScriptFieldInfo;
use zengine_tilemap::TileAsset;

use crate::app::EditorApp;
use crate::form::Form;
use crate::panels::build_pipeline::BuildReport;
use crate::panels::editor_scripting::HandleCanvas;
use crate::panels::script_fields::ValueCtx;

/// Hooks supplied by `zengine-editor-graphs`.
pub struct GraphHooks {
    pub open_clip_in_editor: fn(&mut EditorApp, &str),
    pub open_controller_in_editor: fn(&mut EditorApp, &str),
    pub animation_automation: fn(&mut EditorApp, &str) -> bool,
    pub stop_animation_preview: fn(&mut EditorApp),
    pub animation_preview_playing: fn(&EditorApp) -> bool,
    pub update_animation_preview: fn(&mut EditorApp),
    pub draw_animation_window: fn(&mut EditorApp),
    pub draw_animator_window: fn(&mut EditorApp),

    pub open_shader_graph: fn(&mut EditorApp, &str),
    pub save_shader_graph: fn(&mut EditorApp),
    pub graph_commit: fn(&mut EditorApp),
    pub create_graph_node: fn(&mut EditorApp, &str),
    pub draw_shader_graph_window: fn(&mut EditorApp),
    pub shader_graph_test_command: fn(&mut EditorApp, &str) -> bool,
    pub create_shader_graph_asset: fn(&mut EditorApp, &str, bool, &str) -> String,

    pub open_vfx_graph: fn(&mut EditorApp, &str),
    pub save_vfx_graph: fn(&mut EditorApp),
    pub vfx_commit: fn(&mut EditorApp),
    pub vfx_undo: fn(&mut EditorApp, bool),
    pub create_vfx_asset: fn(&mut EditorApp, &str) -> String,
    pub draw_vfx_graph_window: fn(&mut EditorApp),
    pub vfx_graph_test_command: fn(&mut EditorApp, &str) -> bool,

    pub tile_target: fn(&mut EditorApp) -> Option<ObjectId>,
    pub draw_tile_sprite: fn(&mut EditorApp, &str, Vec2, i32) -> bool,
    pub create_tile_asset: fn(&mut EditorApp, &str, &str, &TileAsset) -> String,
    pub paint_brush_at: fn(&mut EditorApp, ObjectId, i32, i32),
    pub erase_brush_at: fn(&mut EditorApp, ObjectId, i32, i32),
    pub box_fill_brush: fn(&mut EditorApp, ObjectId, i32, i32, i32, i32, bool),
    pub create_tilemap_object: fn(&mut EditorApp, i32),
    pub draw_tile_palette_window: fn(&mut EditorApp),
    pub tile_test_command: fn(&mut EditorApp, &str) -> bool,
    pub draw_tilemap_inspector: fn(&mut EditorApp, ObjectId),
    pub draw_tile_asset_inspector: fn(&mut EditorApp, &str),
    pub tilemap_scene_tool: fn(&mut EditorApp, &Ray) -> bool,
    pub create_palette_asset: fn(&mut EditorApp, &str, &str) -> String,
    pub slice_sheet_into_palette: fn(&mut EditorApp, &str, &str, i32, i32) -> i32,

    pub timeline_load: fn(&mut EditorApp),
    pub timeline_save: fn(&mut EditorApp),
    pub timeline_duration: fn(&EditorApp) -> f64,
    pub timeline_preview_at: fn(&mut EditorApp, f64, bool),
    pub stop_timeline_preview: fn(&mut EditorApp),
    pub draw_timeline_window: fn(&mut EditorApp),
    pub timeline_test_command: fn(&mut EditorApp, &str) -> bool,

    pub shader_test_command: fn(&mut EditorApp, &str) -> bool,
    pub load_shader_asset: fn(&mut EditorApp, &str) -> Option<Arc<ShaderAsset>>,
    pub load_compute_shader_asset: fn(&mut EditorApp, &str) -> Option<Arc<ComputeShaderAsset>>,
    pub draw_material_shader_picker: fn(&mut EditorApp, &mut Material) -> bool,
    pub create_shader_asset: fn(&mut EditorApp, &str, i32) -> String,
    pub draw_shader_material_inspector: fn(&mut EditorApp, &str) -> bool,
    pub draw_shader_asset_inspector: fn(&mut EditorApp, &str),
}

impl Default for GraphHooks {
    fn default() -> Self {
        Self {
            open_clip_in_editor: |_, _| {},
            open_controller_in_editor: |_, _| {},
            animation_automation: |_, _| false,
            stop_animation_preview: |_| {},
            animation_preview_playing: |_| false,
            update_animation_preview: |_| {},
            draw_animation_window: |_| {},
            draw_animator_window: |_| {},

            open_shader_graph: |_, _| {},
            save_shader_graph: |_| {},
            graph_commit: |_| {},
            create_graph_node: |_, _| {},
            draw_shader_graph_window: |_| {},
            shader_graph_test_command: |_, _| false,
            create_shader_graph_asset: |_, _, _, _| String::new(),

            open_vfx_graph: |_, _| {},
            save_vfx_graph: |_| {},
            vfx_commit: |_| {},
            vfx_undo: |_, _| {},
            create_vfx_asset: |_, _| String::new(),
            draw_vfx_graph_window: |_| {},
            vfx_graph_test_command: |_, _| false,

            tile_target: |_| None,
            draw_tile_sprite: |_, _, _, _| false,
            create_tile_asset: |_, _, _, _| String::new(),
            paint_brush_at: |_, _, _, _| {},
            erase_brush_at: |_, _, _, _| {},
            box_fill_brush: |_, _, _, _, _, _, _| {},
            create_tilemap_object: |_, _| {},
            draw_tile_palette_window: |_| {},
            tile_test_command: |_, _| false,
            draw_tilemap_inspector: |_, _| {},
            draw_tile_asset_inspector: |_, _| {},
            tilemap_scene_tool: |_, _| false,
            create_palette_asset: |_, _, _| String::new(),
            slice_sheet_into_palette: |_, _, _, _, _| 0,

            timeline_load: |_| {},
            timeline_save: |_| {},
            timeline_duration: |_| 0.0,
            timeline_preview_at: |_, _, _| {},
            stop_timeline_preview: |_| {},
            draw_timeline_window: |_| {},
            timeline_test_command: |_, _| false,

            shader_test_command: |_, _| false,
            load_shader_asset: |_, _| None,
            load_compute_shader_asset: |_, _| None,
            draw_material_shader_picker: |_, _| false,
            create_shader_asset: |_, _, _| String::new(),
            draw_shader_material_inspector: |_, _| false,
            draw_shader_asset_inspector: |_, _| {},
        }
    }
}

/// Hooks supplied by `zengine-editor-tools`.
pub struct ToolHooks {
    pub run_build: fn(&mut EditorApp, &Path, bool) -> BuildReport,
    pub run_last_build: fn(&mut EditorApp) -> bool,
    pub build_player: fn(&mut EditorApp, &Path) -> (bool, String),
    pub request_build: fn(&mut EditorApp, bool),
    pub run_requested_build: fn(&mut EditorApp),
    pub request_build_from_dialog: fn(&mut EditorApp),
    pub build_from_dialog: fn(&mut EditorApp),
    pub draw_build_window: fn(&mut EditorApp),

    pub build_build_profiles_ui: fn(&mut EditorApp, &mut Form<EditorApp>),
    pub build_references_ui: fn(&mut EditorApp, &mut Form<EditorApp>),
    pub build_export_package_ui: fn(&mut EditorApp, &mut Form<EditorApp>),
    pub build_import_package_ui: fn(&mut EditorApp, &mut Form<EditorApp>),
    pub build_memory_profiler_ui: fn(&mut EditorApp, &mut Form<EditorApp>),

    pub build_package_manager_ui: fn(&mut EditorApp, &mut Form<EditorApp>),
    pub build_test_runner_ui: fn(&mut EditorApp, &mut Form<EditorApp>),
    pub build_version_control_ui: fn(&mut EditorApp, &mut Form<EditorApp>),
    pub build_shortcuts_ui: fn(&mut EditorApp, &mut Form<EditorApp>),

    pub draw_ui_builder: fn(&mut EditorApp),
    pub open_ui_builder: fn(&mut EditorApp, &str),
    pub save_ui_builder: fn(&mut EditorApp),
    pub apply_ui_builder_style_sheet: fn(&mut EditorApp),
    pub ui_builder_test_command: fn(&mut EditorApp, &str) -> bool,
    pub create_ui_document_asset: fn(&mut EditorApp, &str) -> String,

    pub build_profiler_ui: fn(&mut EditorApp, &mut Form<EditorApp>),
    pub build_frame_debugger_ui: fn(&mut EditorApp, &mut Form<EditorApp>),
    pub draw_code_preview: fn(&mut EditorApp, &AssetRecord),
    pub draw_ui_toolkit_debugger: fn(&mut EditorApp),
    pub draw_profiler: fn(&mut EditorApp),
    pub select_profiler_frame: fn(&mut EditorApp, Option<usize>),
    pub export_profiler_csv: fn(&mut EditorApp, &Path) -> bool,
    pub capture_memory_snapshot: fn(&mut EditorApp),
    pub draw_memory_profiler: fn(&mut EditorApp),
    pub memory_profiler_test_command: fn(&mut EditorApp, &str) -> bool,
    pub draw_ui_toolkit_samples: fn(&mut EditorApp),
}

impl Default for ToolHooks {
    fn default() -> Self {
        Self {
            run_build: |_, _, _| BuildReport::default(),
            run_last_build: |_| false,
            build_player: |_, _| (false, String::new()),
            request_build: |_, _| {},
            run_requested_build: |_| {},
            request_build_from_dialog: |_| {},
            build_from_dialog: |_| {},
            draw_build_window: |_| {},

            build_build_profiles_ui: |_, _| {},
            build_references_ui: |_, _| {},
            build_export_package_ui: |_, _| {},
            build_import_package_ui: |_, _| {},
            build_memory_profiler_ui: |_, _| {},

            build_package_manager_ui: |_, _| {},
            build_test_runner_ui: |_, _| {},
            build_version_control_ui: |_, _| {},
            build_shortcuts_ui: |_, _| {},

            draw_ui_builder: |_| {},
            open_ui_builder: |_, _| {},
            save_ui_builder: |_| {},
            apply_ui_builder_style_sheet: |_| {},
            ui_builder_test_command: |_, _| false,
            create_ui_document_asset: |_, _| String::new(),

            build_profiler_ui: |_, _| {},
            build_frame_debugger_ui: |_, _| {},
            draw_code_preview: |_, _| {},
            draw_ui_toolkit_debugger: |_| {},
            draw_profiler: |_| {},
            select_profiler_frame: |_, _| {},
            export_profiler_csv: |_, _| false,
            capture_memory_snapshot: |_| {},
            draw_memory_profiler: |_| {},
            memory_profiler_test_command: |_, _| false,
            draw_ui_toolkit_samples: |_| {},
        }
    }
}

/// Hooks supplied by `zengine-editor-scripting`.
pub struct ScriptingHooks {
    pub install_editor_hooks: fn(&mut EditorApp),
    pub sync_service_mirror: fn(&EditorApp),
    pub script_call: fn(&mut EditorApp, &Json) -> Json,
    pub refresh_script_menus: fn(&mut EditorApp),
    pub invoke_script_menu: fn(&mut EditorApp, &str, u32) -> bool,
    pub draw_script_menu_items: fn(&mut EditorApp, &str, u32, bool) -> bool,
    pub draw_script_top_menus: fn(&mut EditorApp),
    pub run_pending_script_menus: fn(&mut EditorApp),
    pub update_script_windows: fn(&mut EditorApp),
    pub draw_script_window_menu: fn(&mut EditorApp),
    pub save_script_windows: fn(&mut EditorApp),
    pub restore_script_windows: fn(&mut EditorApp),
    pub refresh_script_extras: fn(&mut EditorApp),
    pub refresh_custom_tools: fn(&mut EditorApp),
    pub custom_tool_available: fn(&EditorApp, &str) -> bool,
    pub set_custom_tool: fn(&mut EditorApp, &str),
    pub update_script_gizmos: fn(&mut EditorApp),
    pub draw_gizmo_menu: fn(&mut EditorApp),
    pub load_gizmo_settings: fn(&mut EditorApp),
    pub gizmo_settings_json: fn(&EditorApp) -> Json,
    pub save_gizmo_settings: fn(&mut EditorApp),
    pub run_execute_method_batch: fn(&mut EditorApp, &Path) -> i32,
    pub execute_method: fn(&mut EditorApp, &str) -> i32,
    pub has_managed_inspector: fn(&mut EditorApp, &str) -> bool,
    pub draw_managed_inspector: fn(&mut EditorApp, ObjectId),
    pub apply_script_changes: fn(&mut EditorApp, &Json),
    pub begin_script_gui_pass: fn(&mut EditorApp),
    pub end_script_gui_pass: fn(&mut EditorApp),
    pub draw_scene_handles: fn(&mut EditorApp, &mut dyn HandleCanvas, Vec2, i32, i32, Mat4, bool) -> bool,
    pub draw_script_members: fn(&[ScriptFieldInfo], &[Json], &Json, &ValueCtx<'_>) -> Vec<(String, Json)>,
}

impl Default for ScriptingHooks {
    fn default() -> Self {
        Self {
            install_editor_hooks: |_| {},
            sync_service_mirror: |_| {},
            script_call: |_, _| Json::Null,
            refresh_script_menus: |_| {},
            invoke_script_menu: |_, _, _| false,
            draw_script_menu_items: |_, _, _, _| false,
            draw_script_top_menus: |_| {},
            run_pending_script_menus: |_| {},
            update_script_windows: |_| {},
            draw_script_window_menu: |_| {},
            save_script_windows: |_| {},
            restore_script_windows: |_| {},
            refresh_script_extras: |_| {},
            refresh_custom_tools: |_| {},
            custom_tool_available: |_, _| false,
            set_custom_tool: |_, _| {},
            update_script_gizmos: |_| {},
            draw_gizmo_menu: |_| {},
            load_gizmo_settings: |_| {},
            gizmo_settings_json: |_| Json::Null,
            save_gizmo_settings: |_| {},
            run_execute_method_batch: |_, _| 0,
            execute_method: |_, _| 0,
            has_managed_inspector: |_, _| false,
            draw_managed_inspector: |_, _| {},
            apply_script_changes: |_, _| {},
            begin_script_gui_pass: |_| {},
            end_script_gui_pass: |_| {},
            draw_scene_handles: |_, _, _, _, _, _, _| false,
            draw_script_members: |_, _, _, _| Vec::new(),
        }
    }
}

/// Function pointers supplied by the top-level `zengine-editor` crate when registering panel crates.
pub struct PanelHooks {
    pub build_id: fn() -> &'static str,
    pub graphs: GraphHooks,
    pub tools: ToolHooks,
    pub scripting: ScriptingHooks,
}

impl Default for PanelHooks {
    fn default() -> Self {
        Self {
            build_id: || "dev",
            graphs: GraphHooks::default(),
            tools: ToolHooks::default(),
            scripting: ScriptingHooks::default(),
        }
    }
}

static HOOKS: OnceLock<PanelHooks> = OnceLock::new();
static DEFAULT_HOOKS: OnceLock<PanelHooks> = OnceLock::new();

/// Installs the panel hooks. Safe to call multiple times (only the first call takes effect).
pub fn install(hooks: PanelHooks) {
    let _ = HOOKS.set(hooks);
}

/// Returns the installed panel hooks (or default no-ops if `install` has not been called).
pub fn get() -> &'static PanelHooks {
    HOOKS.get().unwrap_or_else(|| DEFAULT_HOOKS.get_or_init(PanelHooks::default))
}
