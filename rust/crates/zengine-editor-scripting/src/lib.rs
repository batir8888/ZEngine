//! ZEngine editor scripting bridge: C# EditorWindow/Handles/MenuItem/Gizmos/EditorTool integration and script
//! inspector fields.

#![allow(clippy::type_complexity)]

pub mod editor_scripting;
pub mod script_fields;

use zengine_editor_core::hooks::ScriptingExtensions;

/// Builds the [`ScriptingExtensions`] table for `zengine-editor-core`.
pub fn extensions() -> ScriptingExtensions {
    ScriptingExtensions {
        install_editor_hooks: editor_scripting::install_editor_hooks,
        shutdown_windows: editor_scripting::shutdown_windows,
        script_call: editor_scripting::script_call,
        refresh_script_menus: editor_scripting::refresh_script_menus,
        invoke_script_menu: editor_scripting::invoke_script_menu,
        draw_script_menu_items: editor_scripting::draw_script_menu_items,
        draw_script_top_menus: editor_scripting::draw_script_top_menus,
        run_pending_script_menus: editor_scripting::run_pending_script_menus,
        update_script_windows: editor_scripting::update_script_windows,
        draw_script_window_menu: editor_scripting::draw_script_window_menu,
        save_script_windows: editor_scripting::save_script_windows,
        restore_script_windows: editor_scripting::restore_script_windows,
        refresh_script_extras: editor_scripting::refresh_script_extras,
        refresh_custom_tools: editor_scripting::refresh_custom_tools,
        custom_tool_available: editor_scripting::custom_tool_available,
        set_custom_tool: editor_scripting::set_custom_tool,
        update_script_gizmos: editor_scripting::update_script_gizmos,
        draw_gizmo_menu: editor_scripting::draw_gizmo_menu,
        load_gizmo_settings: editor_scripting::load_gizmo_settings,
        gizmo_settings_json: editor_scripting::gizmo_settings_json,
        save_gizmo_settings: editor_scripting::save_gizmo_settings,
        run_execute_method_batch: editor_scripting::run_execute_method_batch,
        execute_method: editor_scripting::execute_method,
        has_managed_inspector: editor_scripting::has_managed_inspector,
        draw_managed_inspector: editor_scripting::draw_managed_inspector,
        apply_script_changes: editor_scripting::apply_script_changes,
        begin_script_gui_pass: editor_scripting::begin_script_gui_pass,
        end_script_gui_pass: editor_scripting::end_script_gui_pass,
        draw_scene_handles: editor_scripting::handles::draw_scene_handles,
        draw_script_members: script_fields::draw_script_members,
    }
}
