//! ZEngine editor visual editors: Animation, Animator, Timeline, Shader Graph, VFX Graph, Shader Editor and Tile
//! Palette.

#![allow(clippy::type_complexity)]

pub mod animation_editor;
pub mod shader_editor;
pub mod shader_graph_window;
pub mod tile_palette_window;
pub mod timeline_uitk;
pub mod timeline_window;
pub mod vfx_graph_window;

use zengine_editor_core::hooks::GraphExtensions;

/// Builds the [`GraphExtensions`] table for `zengine-editor-core`.
pub fn extensions() -> GraphExtensions {
    GraphExtensions {
        open_clip_in_editor: animation_editor::open_clip_in_editor,
        open_controller_in_editor: animation_editor::open_controller_in_editor,
        animation_automation: animation_editor::animation_automation,
        stop_animation_preview: animation_editor::stop_animation_preview,
        animation_preview_playing: animation_editor::animation_preview_playing,
        update_animation_preview: animation_editor::update_animation_preview,
        draw_animation_window: animation_editor::draw_animation_window,
        draw_animator_window: animation_editor::draw_animator_window,

        open_shader_graph: shader_graph_window::open_shader_graph,
        save_shader_graph: shader_graph_window::save_shader_graph,
        graph_commit: shader_graph_window::graph_commit,
        create_graph_node: shader_graph_window::create_graph_node,
        draw_shader_graph_window: shader_graph_window::draw_shader_graph_window,
        shader_graph_test_command: shader_graph_window::shader_graph_test_command,
        create_shader_graph_asset: shader_graph_window::create_shader_graph_asset,

        open_vfx_graph: vfx_graph_window::open_vfx_graph,
        save_vfx_graph: vfx_graph_window::save_vfx_graph,
        vfx_commit: vfx_graph_window::vfx_commit,
        vfx_undo: vfx_graph_window::vfx_undo,
        create_vfx_asset: vfx_graph_window::create_vfx_asset,
        draw_vfx_graph_window: vfx_graph_window::draw_vfx_graph_window,
        vfx_graph_test_command: vfx_graph_window::vfx_graph_test_command,

        tile_target: tile_palette_window::tile_target,
        draw_tile_sprite: tile_palette_window::draw_tile_sprite,
        create_tile_asset: tile_palette_window::create_tile_asset,
        paint_brush_at: tile_palette_window::paint_brush_at,
        erase_brush_at: tile_palette_window::erase_brush_at,
        box_fill_brush: tile_palette_window::box_fill_brush,
        create_tilemap_object: tile_palette_window::create_tilemap_object,
        draw_tile_palette_window: tile_palette_window::draw_tile_palette_window,
        tile_test_command: tile_palette_window::tile_test_command,
        draw_tilemap_inspector: tile_palette_window::draw_tilemap_inspector,
        draw_tile_asset_inspector: tile_palette_window::draw_tile_asset_inspector,
        tilemap_scene_tool: tile_palette_window::tilemap_scene_tool,
        create_palette_asset: tile_palette_window::create_palette_asset,
        slice_sheet_into_palette: tile_palette_window::slice_sheet_into_palette,

        timeline_load: timeline_window::timeline_load,
        timeline_save: timeline_window::timeline_save,
        timeline_duration: timeline_window::timeline_duration,
        timeline_preview_at: timeline_window::timeline_preview_at,
        stop_timeline_preview: timeline_window::stop_timeline_preview,
        draw_timeline_window: timeline_window::draw_timeline_window,
        timeline_test_command: timeline_window::timeline_test_command,

        shader_test_command: shader_editor::shader_test_command,
        load_shader_asset: shader_editor::load_shader_asset,
        load_compute_shader_asset: shader_editor::load_compute_shader_asset,
        draw_material_shader_picker: shader_editor::draw_material_shader_picker,
        create_shader_asset: shader_editor::create_shader_asset,
        draw_shader_material_inspector: shader_editor::draw_shader_material_inspector,
        draw_shader_asset_inspector: shader_editor::draw_shader_asset_inspector,
    }
}
