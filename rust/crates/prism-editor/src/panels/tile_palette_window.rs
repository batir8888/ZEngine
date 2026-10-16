//! Tilemaps in the editor (C++ `TilePaletteWindow.cpp`, 757 lines): the Tile Palette window (palettes, brushes,
//! tools: select, brush, box, fill, erase, pick), painting in the Scene view, tile and palette assets, slicing a
//! sprite sheet into a palette, the Tilemap and Tile inspectors.
//!
//! STUB. To port: `DrawTilePaletteWindow`, `TileTarget`, `DrawTileSprite`, `DrawSheetCell`, `CreateTileAsset`,
//! `CreatePaletteAsset`, `SliceSheetIntoPalette`, `CreateTilemapObject`, `PaintBrushAt`, `EraseBrushAt`,
//! `BoxFillBrush`, `TilemapSceneTool`, `DrawTilemapInspector`, `DrawTileAssetInspector`, `TileTestCommand`,
//! `BuildTilePaletteHeaderUI`, `BuildTilePaletteStatusUI`, `TilePaletteHeaderHeight`; C++ members `tiles_`
//! (TilesState: this module's `State`), `sheetCellOutline_`. Automation: "tile-*" commands, `"slice-dialog:<path>"`.

use prism_math::Vec2;

use crate::app::EditorApp;
use prism_core::ObjectId;
use prism_math::Ray;

#[derive(Default)]
pub struct State {}

impl EditorApp {
    pub fn draw_tile_palette_window(&mut self) {
        self.dock_window(
            "Tile Palette",
            Vec2::new(420.0, 520.0),
            |a| &mut a.show.tile_palette,
            |app| app.placeholder_content("Tile Palette"),
        );
    }

    /// GameObject > 2D Object > Tilemap: a Grid with a Tilemap child (layout: 0 rectangle, 1 hexagon pointy top,
    /// 2 hexagon flat top, 3 isometric). Stub: an empty object named after the layout.
    pub fn create_tilemap_object(&mut self, layout: i32) {
        let names = ["Grid", "Hexagonal Grid", "Hexagonal Grid (flat top)", "Isometric Grid"];
        self.create_object(names.get(layout as usize).copied().unwrap_or("Grid"), None);
    }

    pub fn tile_test_command(&mut self, _c: &str) -> bool {
        false
    }
}

/// Entry points other modules call (Inspector, Project, Scene view, dialogs).
impl EditorApp {
    /// The Tilemap component's inspector (immediate-mode items of an Inspector pass).
    pub fn draw_tilemap_inspector(&mut self, _tilemap: ObjectId) {}

    /// The inspector of a tile asset (immediate-mode items).
    pub fn draw_tile_asset_inspector(&mut self, _asset_ref: &str) {}

    /// Painting with the active tile tool in the Scene view: true when the tool used the mouse ray.
    pub fn tilemap_scene_tool(&mut self, _ray: &Ray) -> bool {
        false
    }

    /// Project > Create > 2D > Tile Palette: the new asset's path (empty: failed).
    pub fn create_palette_asset(&mut self, _folder: &str, _name: &str) -> String {
        String::new()
    }

    /// Cuts a sprite sheet into tiles added to a palette: the number of tiles made.
    pub fn slice_sheet_into_palette(
        &mut self,
        _palette_ref: &str,
        _sheet_path: &str,
        _columns: i32,
        _rows: i32,
    ) -> i32 {
        0
    }
}
