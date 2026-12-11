//! Tile Palette window state and forwarding hooks (implementation in `zengine-editor-graphs`).

use zengine_math::{Ray, Vec2};
use zengine_scene::ObjectId;
use zengine_tilemap::TileAsset;

use crate::app::EditorApp;
use crate::gui;
use crate::panels::canvas_uitk::Canvas;
use crate::panels::dialogs_uitk::SliceSheetDialog;

/// One cell of the brush (offset from the painted cell, tile reference, orientation flags).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BrushCell {
    pub dx: i32,
    pub dy: i32,
    pub tile: String,
    pub flags: u8,
}

/// C++ `TilesState` (+ `sheetCellOutline_`).
pub struct State {
    pub palette: String,
    pub target: ObjectId,
    pub tool: i32,
    pub brush: Vec<BrushCell>,
    pub brush_from_palette: bool,
    pub flags: u8,
    pub stroking: bool,
    pub boxing: bool,
    pub box_x: i32,
    pub box_y: i32,
    pub last_x: i32,
    pub last_y: i32,
    pub hover_x: i32,
    pub hover_y: i32,
    pub pal_drag: bool,
    pub pal_x0: i32,
    pub pal_y0: i32,
    pub edit_palette: bool,
    pub slice: SliceSheetDialog,
    pub zoom: f32,
    pub pan: Vec2,
    pub canvas: Canvas,
    pub sheet_cell_outline: gui::Col32,
}

impl Default for State {
    fn default() -> Self {
        Self {
            palette: String::new(),
            target: 0,
            tool: 0,
            brush: Vec::new(),
            brush_from_palette: false,
            flags: 0,
            stroking: false,
            boxing: false,
            box_x: 0,
            box_y: 0,
            last_x: 0,
            last_y: 0,
            hover_x: 0,
            hover_y: 0,
            pal_drag: false,
            pal_x0: 0,
            pal_y0: 0,
            edit_palette: false,
            slice: SliceSheetDialog { columns: 1, rows: 1, ..Default::default() },
            zoom: 40.0,
            pan: Vec2::default(),
            canvas: Canvas::new("Tile Palette"),
            sheet_cell_outline: 0,
        }
    }
}

impl EditorApp {
    pub fn tile_target(&mut self) -> Option<ObjectId> {
        (crate::hooks::get().graphs.tile_target)(self)
    }
    pub fn draw_tile_sprite(&mut self, tile_ref: &str, size: Vec2, frame_override: i32) -> bool {
        (crate::hooks::get().graphs.draw_tile_sprite)(self, tile_ref, size, frame_override)
    }
    pub fn create_tile_asset(&mut self, folder: &str, name: &str, t: &TileAsset) -> String {
        (crate::hooks::get().graphs.create_tile_asset)(self, folder, name, t)
    }
    pub fn paint_brush_at(&mut self, tm: ObjectId, x: i32, y: i32) {
        (crate::hooks::get().graphs.paint_brush_at)(self, tm, x, y);
    }
    pub fn erase_brush_at(&mut self, tm: ObjectId, x: i32, y: i32) {
        (crate::hooks::get().graphs.erase_brush_at)(self, tm, x, y);
    }
    pub fn box_fill_brush(&mut self, tm: ObjectId, x0: i32, y0: i32, x1: i32, y1: i32, erase: bool) {
        (crate::hooks::get().graphs.box_fill_brush)(self, tm, x0, y0, x1, y1, erase);
    }
    pub fn create_tilemap_object(&mut self, layout: i32) {
        (crate::hooks::get().graphs.create_tilemap_object)(self, layout);
    }
    pub fn draw_tile_palette_window(&mut self) {
        (crate::hooks::get().graphs.draw_tile_palette_window)(self);
    }
    pub fn tile_test_command(&mut self, c: &str) -> bool {
        (crate::hooks::get().graphs.tile_test_command)(self, c)
    }
    pub fn draw_tilemap_inspector(&mut self, tilemap: ObjectId) {
        (crate::hooks::get().graphs.draw_tilemap_inspector)(self, tilemap);
    }
    pub fn draw_tile_asset_inspector(&mut self, asset_ref: &str) {
        (crate::hooks::get().graphs.draw_tile_asset_inspector)(self, asset_ref);
    }
    pub fn tilemap_scene_tool(&mut self, ray: &Ray) -> bool {
        (crate::hooks::get().graphs.tilemap_scene_tool)(self, ray)
    }
    pub fn create_palette_asset(&mut self, folder: &str, name: &str) -> String {
        (crate::hooks::get().graphs.create_palette_asset)(self, folder, name)
    }
    pub fn slice_sheet_into_palette(&mut self, palette_ref: &str, sheet_path: &str, columns: i32, rows: i32) -> i32 {
        (crate::hooks::get().graphs.slice_sheet_into_palette)(self, palette_ref, sheet_path, columns, rows)
    }
}
