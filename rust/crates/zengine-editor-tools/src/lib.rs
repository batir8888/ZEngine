//! ZEngine editor tools: build pipeline, asset tools, dev tools, diagnostics, profiler, memory profiler,
//! UI builder/debugger, code preview, exe resources and web preview server.

#![allow(clippy::type_complexity)]

pub mod asset_tools_uitk;
pub mod build_pipeline;
pub mod code_preview;
pub mod dev_tools_uitk;
pub mod diagnostics_uitk;
pub mod exe_resources;
pub mod memory_profiler;
pub mod profiler_window;
pub mod project_audit;
pub mod ui_builder_window;
pub mod ui_debugger_window;
pub mod ui_toolkit_windows;
pub mod web_server;

use zengine_editor_core::hooks::ToolExtensions;

/// Builds the [`ToolExtensions`] table for `zengine-editor-core`.
pub fn extensions() -> ToolExtensions {
    ToolExtensions {
        run_build: build_pipeline::run_build,
        run_last_build: build_pipeline::run_last_build,
        build_player: build_pipeline::build_player,
        request_build: build_pipeline::request_build,
        run_requested_build: build_pipeline::run_requested_build,
        request_build_from_dialog: build_pipeline::request_build_from_dialog,
        build_from_dialog: build_pipeline::build_from_dialog,
        draw_build_window: build_pipeline::draw_build_window,

        build_build_profiles_ui: asset_tools_uitk::build_build_profiles_ui,
        build_references_ui: asset_tools_uitk::build_references_ui,
        build_export_package_ui: asset_tools_uitk::build_export_package_ui,
        build_import_package_ui: asset_tools_uitk::build_import_package_ui,
        build_memory_profiler_ui: asset_tools_uitk::build_memory_profiler_ui,

        build_package_manager_ui: dev_tools_uitk::build_package_manager_ui,
        build_test_runner_ui: dev_tools_uitk::build_test_runner_ui,
        build_version_control_ui: dev_tools_uitk::build_version_control_ui,
        build_shortcuts_ui: dev_tools_uitk::build_shortcuts_ui,

        draw_ui_builder: ui_builder_window::draw_ui_builder,
        open_ui_builder: ui_builder_window::open_ui_builder,
        save_ui_builder: ui_builder_window::save_ui_builder,
        apply_ui_builder_style_sheet: ui_builder_window::apply_ui_builder_style_sheet,
        ui_builder_test_command: ui_builder_window::ui_builder_test_command,
        create_ui_document_asset: ui_builder_window::create_ui_document_asset,

        build_profiler_ui: diagnostics_uitk::build_profiler_ui,
        build_frame_debugger_ui: diagnostics_uitk::build_frame_debugger_ui,
        draw_code_preview: code_preview::draw_code_preview,
        draw_ui_toolkit_debugger: ui_debugger_window::draw_ui_toolkit_debugger,
        draw_profiler: profiler_window::draw_profiler,
        select_profiler_frame: profiler_window::select_profiler_frame,
        export_profiler_csv: profiler_window::export_profiler_csv,
        capture_memory_snapshot: memory_profiler::capture_memory_snapshot,
        draw_memory_profiler: memory_profiler::draw_memory_profiler,
        memory_profiler_test_command: memory_profiler::memory_profiler_test_command,
        draw_ui_toolkit_samples: ui_toolkit_windows::draw_ui_toolkit_samples,
    }
}
