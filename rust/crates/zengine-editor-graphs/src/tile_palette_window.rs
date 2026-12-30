//! Tilemaps in the editor (C++ `TilePaletteWindow.cpp`): the Tile Palette window (palettes, brushes, tools: select,
//! brush, box, fill, erase, pick), painting in the Scene view, tile and palette assets, slicing a sprite sheet into a
//! palette, the Tilemap and Tile inspectors.
//!
//! The palette is a [`Canvas`]; the header and status strips are toolkit windows ("Tile Palette Header", "Tile
//! Palette Status"); the Slice Sprite Sheet dialog is `dialogs_uitk::build_slice_sheet_ui` over [`State::slice`].
//!
//! Automation: "tile-palette", "new-scene", `"scene-2d:x y halfHeight"`, `"create-tilemap:<layout>"`,
//! `"tile-target:<object>"`, `"create-palette:<folder>|<name>"`, `"palette-select:<path>"`,
//! `"palette-slice:<sheet>|cols rows"`, `"tile-brush:<tile path>"` / `"tile-brush:palette x0 y0 x1 y1"`,
//! `"tile-flags:<n>"`, `"tile-tool:<n>"`, `"tile-paint:x y"`, `"tile-box:x0 y0 x1 y1"`, `"tile-erase:x y"`,
//! `"tile-flood:x y"`, `"tile-edit:<tile path>|<json>"`, `"slice-dialog:<sheet path>"`.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use zengine_assets::{AssetType, Texture};
use zengine_core::{Json, ObjectId, files};
use zengine_math::{Color, Ray, Vec2, Vec3, Vec4};
use zengine_scene::components::{Grid, TILE_FLIP_X, TILE_FLIP_Y, TILE_ROT_MASK, Tilemap, grid_of};
use zengine_tilemap::{PaletteCell, TileAsset, TileKind, TilePaletteAsset, library};
use zengine_ui::uitk::{Rect, StyleSheet};

use zengine_editor_core::app::EditorApp;
use zengine_editor_core::form::Form;
use zengine_editor_core::gui;
use zengine_editor_core::imtk::ui;
use zengine_editor_core::panels::canvas_uitk::Canvas;

const TOOL_NAMES: [&str; 6] = ["Select", "Brush", "Box", "Fill", "Erase", "Pick"];
const TOOL_KEYS: [char; 6] = ['S', 'B', 'U', 'G', 'D', 'I'];

pub use zengine_editor_core::panels::tile_palette_window::{BrushCell, State};

/// Applies a brush orientation (quarter turns, flips) to a cell offset.
pub fn orient_offset(dx: i32, dy: i32, flags: u8) -> (i32, i32) {
    let (mut dx, mut dy) = (dx, dy);
    if flags & TILE_FLIP_X != 0 {
        dx = -dx;
    }
    if flags & TILE_FLIP_Y != 0 {
        dy = -dy;
    }
    for _ in 0..(flags & TILE_ROT_MASK) {
        (dx, dy) = (-dy, dx);
    }
    (dx, dy)
}

/// A cell's flags after painting it with a brush orientation.
pub fn compose_flags(cell: u8, brush: u8) -> u8 {
    let rot = ((cell & TILE_ROT_MASK) + (brush & TILE_ROT_MASK)) & TILE_ROT_MASK;
    rot | ((cell ^ brush) & (TILE_FLIP_X | TILE_FLIP_Y))
}

fn rotate_flags(flags: u8, quarter_turns: u8) -> u8 {
    (flags & !TILE_ROT_MASK) | (flags.wrapping_add(quarter_turns) & TILE_ROT_MASK)
}

fn ints(s: &str) -> Vec<i32> {
    s.split_whitespace().map_while(|x| x.parse().ok()).collect()
}

fn stem(path: &str) -> String {
    std::path::Path::new(path).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
}

/// UV rectangle of a sheet cell: (uv0, uv1).
fn sheet_uv(columns: i32, rows: i32, frame: i32) -> (Vec2, Vec2, i32) {
    let (cols, rws) = (columns.max(1), rows.max(1));
    let frame = frame.clamp(0, cols * rws - 1);
    let uv0 = Vec2::new((frame % cols) as f32 / cols as f32, (frame / cols) as f32 / rws as f32);
    (uv0, Vec2::new(uv0.x + 1.0 / cols as f32, uv0.y + 1.0 / rws as f32), frame)
}

const TILES_USS: &str = r#"
.tp { flex-direction: column; flex-grow: 1; padding: 2px 4px; background-color: var(--bg-header); }
.tp-row { flex-direction: row; align-items: center; height: 28px; flex-shrink: 0; }
.tp-row .unity-button { min-height: 20px; margin: 0 2px 0 0; padding: 0 8px; flex-shrink: 0; }
.tp-tool--on { background-color: var(--button-pressed); }
.tp-row .unity-toggle { margin: 0 6px 0 2px; flex-grow: 0; flex-shrink: 0; }
.tp-row .unity-toggle .unity-toggle__input { flex-grow: 0; }
.tp-row > .unity-base-field { flex-grow: 1; flex-shrink: 1; margin: 0 4px 0 0; }
.tp-row .unity-base-field > .unity-base-field__label { width: 70px; min-width: 0; }
.tp-dim { color: var(--text-muted); padding: 0 2px; }
.tp-status { flex-direction: row; align-items: center; flex-grow: 1; padding: 0 4px; background-color: var(--bg-header); }
.tp-brush { width: 36px; height: 36px; margin-right: 8px; flex-shrink: 0; }
.tp-status__text { flex-direction: column; flex-grow: 1; }
.tp-status__text .unity-label { padding: 0; }
"#;

thread_local! {
    static TILES_SHEET: Rc<StyleSheet> = StyleSheet::parse(TILES_USS, "builtin:tiles.uss");
}

fn use_tiles_styles(f: &Form<EditorApp>) {
    f.root().add_style_sheet(TILES_SHEET.with(|s| s.clone()));
}

// ------------------------------------------------------------------ helpers

pub(crate) trait TilePaletteExt {
    fn tile_target(&mut self) -> Option<ObjectId>;
    fn tilemap_grid(&self, tm: ObjectId) -> Option<Grid>;
    fn draw_tile_sprite(&mut self, tile_ref: &str, size: Vec2, frame_override: i32) -> bool;
    fn draw_sheet_cell(&mut self, sheet: &str, columns: i32, rows: i32, frame: i32, size: Vec2, tint: Color) -> bool;
    fn create_tile_asset(&mut self, folder: &str, name: &str, t: &TileAsset) -> String;
    fn paint_brush_at(&mut self, tm: ObjectId, x: i32, y: i32);
    fn erase_brush_at(&mut self, tm: ObjectId, x: i32, y: i32);
    fn box_fill_brush(&mut self, tm: ObjectId, x0: i32, y0: i32, x1: i32, y1: i32, erase: bool);
    fn create_tilemap_object(&mut self, layout: i32);
    fn draw_tile_palette_window(&mut self);
    fn tile_palette_header_height(&mut self) -> f32;
    fn draw_tile_palette_content(&mut self);
    fn draw_palette_canvas(&mut self, dl: &mut Canvas, pal: Option<&TilePaletteAsset>);
    fn build_tile_palette_header_ui(&mut self, f: &mut Form<EditorApp>);
    fn build_tile_palette_status_ui(&mut self, f: &mut Form<EditorApp>);
    fn tile_test_command(&mut self, c: &str) -> bool;
    fn draw_tilemap_inspector(&mut self, tilemap: ObjectId);
    fn draw_tile_asset_inspector(&mut self, asset_ref: &str);
    fn tilemap_scene_tool(&mut self, ray: &Ray) -> bool;
    fn create_palette_asset(&mut self, folder: &str, name: &str) -> String;
    fn slice_sheet_into_palette(&mut self, palette_ref: &str, sheet_path: &str, columns: i32, rows: i32) -> i32;
}

// ------------------------------------------------------------------ window

// ------------------------------------------------------------------ automation

// Entry points other modules call (Inspector, Project, Scene view, dialogs).

pub fn tile_target(app: &mut EditorApp) -> Option<ObjectId> {
    <EditorApp as TilePaletteExt>::tile_target(app)
}
pub fn draw_tile_sprite(app: &mut EditorApp, tile_ref: &str, size: Vec2, frame_override: i32) -> bool {
    <EditorApp as TilePaletteExt>::draw_tile_sprite(app, tile_ref, size, frame_override)
}
pub fn create_tile_asset(app: &mut EditorApp, folder: &str, name: &str, t: &TileAsset) -> String {
    <EditorApp as TilePaletteExt>::create_tile_asset(app, folder, name, t)
}
pub fn paint_brush_at(app: &mut EditorApp, tm: ObjectId, x: i32, y: i32) {
    <EditorApp as TilePaletteExt>::paint_brush_at(app, tm, x, y);
}
pub fn erase_brush_at(app: &mut EditorApp, tm: ObjectId, x: i32, y: i32) {
    <EditorApp as TilePaletteExt>::erase_brush_at(app, tm, x, y);
}
pub fn box_fill_brush(app: &mut EditorApp, tm: ObjectId, x0: i32, y0: i32, x1: i32, y1: i32, erase: bool) {
    <EditorApp as TilePaletteExt>::box_fill_brush(app, tm, x0, y0, x1, y1, erase);
}
pub fn create_tilemap_object(app: &mut EditorApp, layout: i32) {
    <EditorApp as TilePaletteExt>::create_tilemap_object(app, layout);
}
pub fn draw_tile_palette_window(app: &mut EditorApp) {
    <EditorApp as TilePaletteExt>::draw_tile_palette_window(app);
}
pub fn tile_test_command(app: &mut EditorApp, c: &str) -> bool {
    <EditorApp as TilePaletteExt>::tile_test_command(app, c)
}
pub fn draw_tilemap_inspector(app: &mut EditorApp, tilemap: ObjectId) {
    <EditorApp as TilePaletteExt>::draw_tilemap_inspector(app, tilemap);
}
pub fn draw_tile_asset_inspector(app: &mut EditorApp, asset_ref: &str) {
    <EditorApp as TilePaletteExt>::draw_tile_asset_inspector(app, asset_ref);
}
pub fn tilemap_scene_tool(app: &mut EditorApp, ray: &Ray) -> bool {
    <EditorApp as TilePaletteExt>::tilemap_scene_tool(app, ray)
}
pub fn create_palette_asset(app: &mut EditorApp, folder: &str, name: &str) -> String {
    <EditorApp as TilePaletteExt>::create_palette_asset(app, folder, name)
}
pub fn slice_sheet_into_palette(
    app: &mut EditorApp,
    palette_ref: &str,
    sheet_path: &str,
    columns: i32,
    rows: i32,
) -> i32 {
    <EditorApp as TilePaletteExt>::slice_sheet_into_palette(app, palette_ref, sheet_path, columns, rows)
}

impl TilePaletteExt for EditorApp {
    /// The Tilemap component being painted (else the selected object's tilemap, which becomes the target).
    fn tile_target(&mut self) -> Option<ObjectId> {
        let t = self.graphs.tile_palette_window.target;
        if t != 0 && self.scene().get_as::<Tilemap>(t).is_some() {
            return Some(t);
        }
        let sel = self.selected_object()?;
        let tm = self.scene().find_component::<Tilemap>(sel)?;
        self.graphs.tile_palette_window.target = tm;
        Some(tm)
    }

    /// The Grid component of a tilemap (on its object or a parent).
    fn tilemap_grid(&self, tm: ObjectId) -> Option<Grid> {
        let scene = self.scene();
        let go = scene.component_owner(tm)?;
        let g = grid_of(&scene, go)?;
        scene.get_as::<Grid>(g).cloned()
    }

    /// A tile's sprite as an immediate-mode item (`frame_override` < 0: the tile's first frame). False when the
    /// tile cannot be read.
    fn draw_tile_sprite(&mut self, tile_ref: &str, size: Vec2, frame_override: i32) -> bool {
        let Some(t) = library::load(&self.db(), tile_ref) else { return false };
        let frame = if frame_override >= 0 { frame_override } else { t.frames.first().copied().unwrap_or(0) };
        self.draw_sheet_cell(&t.sprite, t.columns, t.rows, frame, size, t.color);
        true
    }

    /// One cell of a sprite sheet as an immediate-mode item (the tint when there is no sheet), outlined with
    /// `sheet_cell_outline` when set. True when it was clicked.
    fn draw_sheet_cell(&mut self, sheet: &str, columns: i32, rows: i32, frame: i32, size: Vec2, tint: Color) -> bool {
        let (uv0, uv1, _) = sheet_uv(columns, rows, frame);
        let col = gui::from_color(tint);
        let tex: Option<Arc<Texture>> = if sheet.is_empty() { None } else { self.db().load_texture(sheet) };
        let outline = std::mem::take(&mut self.graphs.tile_palette_window.sheet_cell_outline);
        ui::draw("##cell", size, move |d| {
            match &tex {
                Some(t) => d.image(t, Vec2::default(), size, uv0, uv1, col),
                None => d.rect(Vec2::default(), size, col, 0.0, true, 1.0),
            }
            if outline != 0 {
                d.rect(Vec2::default(), size, outline, 0.0, false, 2.0);
            }
        })
    }

    /// Writes a new .tile asset (`<folder>/<name>.tile`, unique name): its path.
    fn create_tile_asset(&mut self, folder: &str, name: &str, t: &TileAsset) -> String {
        let mut db = self.db();
        let rel = db.unique_path(folder, name, ".tile");
        let _ = files::write_text_file(db.absolute_path(&rel), &zengine_editor_core::json_dump(&t.to_json(), 2));
        db.refresh();
        rel
    }

    fn paint_brush_at(&mut self, tm: ObjectId, x: i32, y: i32) {
        let s = &self.graphs.tile_palette_window;
        let (brush, flags) = (s.brush.clone(), s.flags);
        let mut scene = self.scene_mut();
        let Some(map) = scene.get_as_mut::<Tilemap>(tm) else { return };
        for b in &brush {
            let (dx, dy) = orient_offset(b.dx, b.dy, flags);
            map.set_tile(x + dx, y + dy, &b.tile, compose_flags(b.flags, flags));
        }
    }

    fn erase_brush_at(&mut self, tm: ObjectId, x: i32, y: i32) {
        let s = &self.graphs.tile_palette_window;
        let (brush, flags) = (s.brush.clone(), s.flags);
        let mut scene = self.scene_mut();
        let Some(map) = scene.get_as_mut::<Tilemap>(tm) else { return };
        if brush.is_empty() {
            map.set_tile(x, y, "", 0);
            return;
        }
        for b in &brush {
            let (dx, dy) = orient_offset(b.dx, b.dy, flags);
            map.set_tile(x + dx, y + dy, "", 0);
        }
    }

    /// Fills a box with the brush pattern (repeated over the box), or clears it (`erase` or no brush).
    fn box_fill_brush(&mut self, tm: ObjectId, x0: i32, y0: i32, x1: i32, y1: i32, erase: bool) {
        let (x0, x1) = (x0.min(x1), x0.max(x1));
        let (y0, y1) = (y0.min(y1), y0.max(y1));
        let s = &self.graphs.tile_palette_window;
        let (brush, flags) = (s.brush.clone(), s.flags);
        let mut scene = self.scene_mut();
        let Some(map) = scene.get_as_mut::<Tilemap>(tm) else { return };
        if erase || brush.is_empty() {
            map.box_fill(x0, y0, x1, y1, "", 0);
            return;
        }
        let cells: Vec<BrushCell> = brush
            .iter()
            .map(|b| {
                let (dx, dy) = orient_offset(b.dx, b.dy, flags);
                BrushCell { dx, dy, ..b.clone() }
            })
            .collect();
        let bx0 = cells.iter().map(|b| b.dx).min().unwrap_or(0);
        let by0 = cells.iter().map(|b| b.dy).min().unwrap_or(0);
        let bw = cells.iter().map(|b| b.dx).max().unwrap_or(0) - bx0 + 1;
        let bh = cells.iter().map(|b| b.dy).max().unwrap_or(0) - by0 + 1;
        for y in y0..=y1 {
            for x in x0..=x1 {
                let (ox, oy) = ((x - x0) % bw + bx0, (y - y0) % bh + by0);
                for b in &cells {
                    if b.dx == ox && b.dy == oy {
                        map.set_tile(x, y, &b.tile, compose_flags(b.flags, flags));
                    }
                }
            }
        }
    }

    /// GameObject > 2D Object > Tilemap: a Grid (the selection when it is a Grid of that layout) with a Tilemap child
    /// (layout: 0 rectangle, 1 hexagon pointy top, 2 isometric, 3 hexagon flat top).
    fn create_tilemap_object(&mut self, layout: i32) {
        const NAMES: [&str; 4] = ["Tilemap", "Tilemap (Hexagon)", "Tilemap (Isometric)", "Tilemap (Hexagon flat)"];
        let sel = self.selected_object();
        let grid_go = sel.filter(|&s| self.scene().get_component::<Grid>(s).is_some_and(|g| g.cell_layout == layout));
        let grid_go = match grid_go {
            Some(g) => g,
            None => {
                let go = self.create_object("Grid", None);
                let mut scene = self.scene_mut();
                if let Some(c) = scene.add_component(go, "Grid")
                    && let Some(g) = scene.get_as_mut::<Grid>(c)
                {
                    g.cell_layout = layout;
                    match layout {
                        2 => g.cell_size = Vec3::new(1.0, 0.5, 0.0),
                        1 => g.cell_size = Vec3::new(1.0, 1.1547, 0.0),
                        3 => g.cell_size = Vec3::new(1.1547, 1.0, 0.0),
                        _ => {}
                    }
                }
                go
            }
        };
        let (map, tm) = {
            let mut scene = self.scene_mut();
            let map = scene.create(NAMES[layout.clamp(0, 3) as usize], None);
            scene.set_parent(map, Some(grid_go), false, None);
            let tm = scene.add_component(map, "Tilemap").unwrap_or(0);
            scene.add_component(map, "TilemapRenderer");
            (map, tm)
        };
        self.select(map);
        self.graphs.tile_palette_window.target = tm;
        self.show.tile_palette = true;
        if self.graphs.tile_palette_window.tool == 0 {
            self.graphs.tile_palette_window.tool = 1;
        }
        self.mark_changed("Create Tilemap");
    }

    fn draw_tile_palette_window(&mut self) {
        self.dock_window(
            "Tile Palette",
            Vec2::new(420.0, 460.0),
            |a| &mut a.show.tile_palette,
            |app| app.draw_tile_palette_content(),
        );
    }

    fn tile_palette_header_height(&mut self) -> f32 {
        if self.tile_target().is_some() { 92.0 } else { 112.0 }
    }

    fn draw_tile_palette_content(&mut self) {
        let h = self.tile_palette_header_height();
        self.toolkit_window("Tile Palette Header", |f, a| a.build_tile_palette_header_ui(f), None, h, 0.0);
        self.tile_target();
        let pal = library::load_palette(&self.db(), &self.graphs.tile_palette_window.palette);

        let avail = gui::content_region_avail();
        let info_h = 54.0;
        let c0 = gui::cursor_screen_pos();
        let csz = Vec2::new(avail.x.max(50.0), (avail.y - info_h).max(60.0));
        let c1 = Vec2::new(c0.x + csz.x, c0.y + csz.y);
        let mut canvas = std::mem::take(&mut self.graphs.tile_palette_window.canvas);
        canvas.draw("##palcanvas", csz, |dl| self.draw_palette_canvas(dl, pal.as_deref()));
        self.graphs.tile_palette_window.canvas = canvas;

        if self.graphs.tile_palette_window.slice.open {
            self.graphs.tile_palette_window.slice.palette = self.graphs.tile_palette_window.palette.clone();
            self.toolkit_modal("Slice Sprite Sheet", Vec2::new(460.0, 0.0), |f, a| {
                a.build_slice_sheet_ui(f, |a| &mut a.graphs.tile_palette_window.slice)
            });
        }

        // Status line: brush and hovered cell.
        gui::set_cursor_screen_pos(Vec2::new(c0.x, c1.y + 4.0));
        let h = gui::content_region_avail().y.max(20.0);
        self.toolkit_window("Tile Palette Status", |f, a| a.build_tile_palette_status_ui(f), None, h, csz.x);
    }

    fn draw_palette_canvas(&mut self, dl: &mut Canvas, pal: Option<&TilePaletteAsset>) {
        let hovered = dl.hovered;
        let (p0, p1) = (dl.origin(), dl.max());
        dl.add_rect_filled(p0, p1, zengine_editor_core::theme::color("canvas"), 0.0);
        dl.push_clip_rect(p0, p1);
        let st = &mut self.graphs.tile_palette_window;
        let z = st.zoom;
        if hovered && dl.wheel != 0.0 {
            st.zoom = (z * if dl.wheel > 0.0 { 1.15 } else { 1.0 / 1.15 }).clamp(16.0, 128.0);
        }
        if dl.dragging(2, 6.0) {
            st.pan.x += dl.mouse_delta.x;
            st.pan.y += dl.mouse_delta.y;
        }
        let origin = Vec2::new(p0.x + 12.0 + st.pan.x, p0.y + 12.0 + st.pan.y);
        // Palette y grows upwards.
        let cell_pos = |x: i32, y: i32| Vec2::new(origin.x + x as f32 * z, origin.y + (-y) as f32 * z);
        let m = dl.mouse;
        let mx = ((m.x - origin.x) / z).floor() as i32;
        let my = -(((m.y - origin.y) / z).floor() as i32);
        let corner = |p: Vec2| Vec2::new(p.x + z, p.y + z);
        if let Some(pal) = pal {
            for c in &pal.cells {
                let p = cell_pos(c.x, c.y);
                let t = library::load(&self.db(), &c.tile);
                match &t {
                    Some(t) => {
                        // One cell of the sheet (the tile's first frame), or its tint without a sheet.
                        let (uv0, uv1, _) = sheet_uv(t.columns, t.rows, t.frames.first().copied().unwrap_or(0));
                        let col = gui::from_color(t.color);
                        let (a, b) = (Vec2::new(p.x + 1.0, p.y + 1.0), Vec2::new(p.x + z - 1.0, p.y + z - 1.0));
                        let tex = if t.sprite.is_empty() { None } else { self.db().load_texture(&t.sprite) };
                        match tex {
                            Some(tex) => dl.add_image(&tex, a, b, uv0, uv1, col),
                            None => dl.add_rect_filled(a, b, col, 0.0),
                        }
                        if t.kind != TileKind::Simple as i32 {
                            let k = if t.kind == TileKind::Rule as i32 { "R" } else { "A" };
                            dl.add_text(Vec2::new(p.x + 3.0, p.y + 2.0), gui::rgba(255, 255, 255, 220), k);
                        }
                    }
                    None => dl.add_rect(p, corner(p), gui::rgba(200, 80, 80, 255), 0.0, 1.0),
                }
            }
            let st = &self.graphs.tile_palette_window;
            // Brush highlight.
            if st.brush_from_palette {
                for c in &pal.cells {
                    for b in &st.brush {
                        if b.tile == c.tile {
                            let p = cell_pos(c.x, c.y);
                            dl.add_rect(p, corner(p), gui::rgba(90, 200, 255, 255), 0.0, 2.0);
                        }
                    }
                }
            }
            // Hovered cell.
            if hovered && !st.pal_drag {
                let p = cell_pos(mx, my);
                dl.add_rect(p, corner(p), gui::rgba(255, 255, 255, 60), 0.0, 1.0);
            }
        } else {
            let c = gui::rgba(170, 170, 170, 255);
            dl.add_text(Vec2::new(p0.x + 12.0, p0.y + 12.0), c, "No palette. Choose or create one above,");
            dl.add_text(Vec2::new(p0.x + 12.0, p0.y + 30.0), c, "then drop a sprite sheet or tiles here.");
        }
        // Selection: click picks one tile, drag picks a block (the brush keeps its layout).
        let st = &mut self.graphs.tile_palette_window;
        if pal.is_some() && dl.clicked(0) {
            st.pal_drag = true;
            st.pal_x0 = mx;
            st.pal_y0 = my;
        }
        if st.pal_drag {
            let (x0, x1) = (st.pal_x0.min(mx), st.pal_x0.max(mx));
            let (y0, y1) = (st.pal_y0.min(my), st.pal_y0.max(my));
            dl.add_rect(cell_pos(x0, y1), corner(cell_pos(x1, y0)), gui::rgba(255, 220, 90, 255), 0.0, 1.5);
            if !dl.down(0) || pal.is_none() {
                st.pal_drag = false;
                let brush: Vec<BrushCell> = pal
                    .map(|p| {
                        p.cells
                            .iter()
                            .filter(|c| c.x >= x0 && c.x <= x1 && c.y >= y0 && c.y <= y1)
                            .map(|c| BrushCell { dx: c.x - x0, dy: c.y - y0, tile: c.tile.clone(), flags: 0 })
                            .collect()
                    })
                    .unwrap_or_default();
                if !brush.is_empty() {
                    st.brush_from_palette = true;
                    st.flags = 0;
                    if matches!(st.tool, 0 | 4 | 5) {
                        st.tool = 1;
                    }
                    let single = (brush.len() == 1).then(|| brush[0].tile.clone());
                    st.brush = brush;
                    if let Some(t) = single {
                        let path = self.db().path_from_ref(&t);
                        self.selected_asset = path;
                        self.selected = 0;
                    }
                }
            }
        }
        // Editing the palette: right-click removes, drops add.
        let palette = self.graphs.tile_palette_window.palette.clone();
        if let Some(pal) = pal
            && self.graphs.tile_palette_window.edit_palette
            && dl.clicked(1)
        {
            let mut p = pal.clone();
            p.cells.retain(|c| !(c.x == mx && c.y == my));
            library::save_palette(&self.db(), &palette, &p);
        }
        if pal.is_some() && dl.drag_over().is_object() {
            let p = cell_pos(mx, my);
            dl.add_rect(p, corner(p), gui::rgba(90, 200, 255, 200), 0.0, 2.0);
        }
        dl.pop_clip_rect();
        let drop = dl.dropped().clone();
        if let Some(pal) = pal
            && drop.get("type").and_then(|t| t.as_str()) == Some("asset")
        {
            let path = drop.get("path").and_then(|p| p.as_str()).unwrap_or("").to_string();
            let rec = self.db().find_by_path(&path).cloned();
            match rec {
                Some(r) if r.asset_type == AssetType::Tile => {
                    let mut p = pal.clone();
                    p.cells.retain(|c| !(c.x == mx && c.y == my));
                    p.cells.push(PaletteCell { x: mx, y: my, tile: r.guid.to_string() });
                    library::save_palette(&self.db(), &palette, &p);
                }
                Some(r) if r.asset_type == AssetType::Texture => {
                    // Ask how to cut the sheet; default: 32 px cells when the size allows.
                    let tex = self.db().load_texture(&r.guid.to_string());
                    let s = &mut self.graphs.tile_palette_window.slice;
                    s.path = path;
                    if let Some(t) = tex {
                        let (w, h) = (t.width, t.height);
                        s.columns = if w % 32 == 0 { (w / 32).max(1) } else { 1 };
                        s.rows = if h % 32 == 0 { (h / 32).max(1) } else { 1 };
                    }
                    s.open = true;
                }
                _ => {}
            }
        }
    }

    fn build_tile_palette_header_ui(&mut self, f: &mut Form<EditorApp>) {
        use_tiles_styles(f);
        f.begin_box("tp");
        f.begin_row("tp-row");
        for (i, name) in TOOL_NAMES.iter().enumerate() {
            let i = i as i32;
            let b = f.btn(name, move |a| a.graphs.tile_palette_window.tool = i, "");
            b.set_tooltip(&format!("{name} ({})", TOOL_KEYS[i as usize]));
            f.on_sync(move |a| b.enable_class("tp-tool--on", a.graphs.tile_palette_window.tool == i));
        }
        f.space(8.0);
        f.btn("Rot", |a| a.graphs.tile_palette_window.flags = rotate_flags(a.graphs.tile_palette_window.flags, 1), "");
        f.tip("Rotate the brush 90 degrees ([ / ])");
        f.bool(
            "",
            |a| a.graphs.tile_palette_window.flags & TILE_FLIP_X != 0,
            |a, _| a.graphs.tile_palette_window.flags ^= TILE_FLIP_X,
        )
        .set_text("X");
        f.bool(
            "",
            |a| a.graphs.tile_palette_window.flags & TILE_FLIP_Y != 0,
            |a, _| a.graphs.tile_palette_window.flags ^= TILE_FLIP_Y,
        )
        .set_text("Y");
        f.end();

        f.begin_row("tp-row");
        let maps = |a: &EditorApp| -> Vec<(ObjectId, String)> {
            let scene = a.scene();
            scene
                .view::<Tilemap>()
                .iter()
                .map(|&c| {
                    let go = scene.component_owner(c).unwrap_or(0);
                    (c, scene.get(go).map(|g| g.name.clone()).unwrap_or_default())
                })
                .collect()
        };
        f.choice(
            "Tilemap",
            move |a| maps(a).into_iter().map(|(_, n)| n).collect(),
            move |a| {
                let t = a.tile_target();
                maps(a).iter().position(|(c, _)| Some(*c) == t).map_or(-1, |i| i as i32)
            },
            move |a, i| {
                if let Some((c, _)) = maps(a).get(i.max(0) as usize).filter(|_| i >= 0) {
                    a.graphs.tile_palette_window.target = *c;
                }
            },
        );
        f.end();
        let hint = f.text("Create one: GameObject > 2D Object > Tilemap", "tp-dim");
        f.show_if(hint, |a| a.tile_target().is_none());

        f.begin_row("tp-row");
        let palettes = |a: &EditorApp| -> Vec<(String, String)> {
            a.db()
                .all()
                .iter()
                .filter(|r| r.asset_type == AssetType::TilePalette)
                .map(|r| (stem(&r.path), r.guid.to_string()))
                .collect()
        };
        f.choice(
            "Palette",
            move |a| {
                let mut n: Vec<String> = palettes(a).into_iter().map(|p| p.0).collect();
                n.push("Create New Palette...".into());
                n
            },
            move |a| {
                let cur = a.graphs.tile_palette_window.palette.clone();
                palettes(a).iter().position(|p| p.1 == cur).map_or(-1, |i| i as i32)
            },
            move |a, i| {
                let p = palettes(a);
                if i >= 0 && (i as usize) < p.len() {
                    a.graphs.tile_palette_window.palette = p[i as usize].1.clone();
                } else if i as usize == p.len() {
                    let folder = a.current_folder.clone();
                    let path = a.create_palette_asset(&folder, "New Palette");
                    let r = a.db().ref_from_path(&path);
                    a.graphs.tile_palette_window.palette = r;
                }
            },
        );
        let edit = f.bool_at("", |a| &mut a.graphs.tile_palette_window.edit_palette);
        edit.set_text("Edit");
        edit.set_tooltip("Edit the palette: drop tiles or sprite sheets, right-click a tile to remove it");
        f.end();
        f.end();
    }

    fn build_tile_palette_status_ui(&mut self, f: &mut Form<EditorApp>) {
        use_tiles_styles(f);
        f.begin_box("tp-status");
        // The current brush: its first tile's sprite.
        type BrushLook = Option<(Option<Arc<Texture>>, Rect, Color)>;
        let look: Rc<RefCell<BrushLook>> = Rc::new(RefCell::new(None));
        let brush = f.add(zengine_ui::uitk::VisualElement::new()).el();
        brush.add_class("tp-brush");
        let l2 = look.clone();
        brush.set_generate_visual_content(move |p, r| {
            if let Some((tex, uv, tint)) = &*l2.borrow() {
                let rect = Rect::new(0.0, 0.0, r.w, r.h);
                match tex {
                    Some(t) => p.image(rect, Some(t), *uv, *tint),
                    None => p.fill_rect(rect, *tint, None),
                }
            }
        });
        f.show_if(brush, |a| !a.graphs.tile_palette_window.brush.is_empty());
        f.on_sync(move |a| {
            let first = a.graphs.tile_palette_window.brush.first().map(|b| b.tile.clone());
            let t = first.and_then(|r| library::load(&a.db(), &r));
            *look.borrow_mut() = t.map(|t| {
                let (uv0, uv1, _) = sheet_uv(t.columns, t.rows, t.frames.first().copied().unwrap_or(0));
                let tex = if t.sprite.is_empty() { None } else { a.db().load_texture(&t.sprite) };
                (tex, Rect::new(uv0.x, uv0.y, uv1.x - uv0.x, uv1.y - uv0.y), t.color)
            });
            brush.mark_dirty_repaint();
        });
        f.begin_box("tp-status__text");
        f.dyn_text(
            |a| {
                let s = &a.graphs.tile_palette_window;
                let Some(b) = s.brush.first() else {
                    return "Pick a tile in the palette, then paint in the Scene view.".into();
                };
                let bp = a.db().path_from_ref(&b.tile);
                let more = if s.brush.len() > 1 { format!(" +{}", s.brush.len() - 1) } else { String::new() };
                (if bp.is_empty() { "(runtime tile)".to_string() } else { stem(&bp) }) + &more
            },
            "",
        );
        let info = f.dyn_text(
            |a| {
                let s = &a.graphs.tile_palette_window;
                format!(
                    "rot {}{}{}   cell ({}, {})",
                    (s.flags & TILE_ROT_MASK) as i32 * 90,
                    if s.flags & TILE_FLIP_X != 0 { " flipX" } else { "" },
                    if s.flags & TILE_FLIP_Y != 0 { " flipY" } else { "" },
                    s.hover_x,
                    s.hover_y
                )
            },
            "tp-dim",
        );
        f.show_if(info, |a| !a.graphs.tile_palette_window.brush.is_empty());
        f.end();
        f.end();
    }

    fn tile_test_command(&mut self, c: &str) -> bool {
        let arg = |p: &str| c.strip_prefix(p).map(str::to_string);
        if c == "tile-palette" {
            self.show.tile_palette = true;
            return true;
        }
        if c == "new-scene" {
            self.engine.new_scene("Untitled");
            self.select(0);
            self.graphs.tile_palette_window.target = 0;
            return true;
        }
        if let Some(a) = arg("scene-2d:") {
            // 2D scene view framing (x, y, half height).
            let v: Vec<f32> = a.split_whitespace().map_while(|x| x.parse().ok()).collect();
            let (x, y, h) =
                (v.first().copied().unwrap_or(0.0), v.get(1).copied().unwrap_or(0.0), v.get(2).copied().unwrap_or(5.0));
            zengine_editor_core::panels::views_uitk::set_mode_2d(self, true);
            self.cam.pivot_distance = h / (self.cam.fov * 0.5 * zengine_math::DEG2RAD).tan();
            self.cam.position = Vec3::new(x, y, -50.0);
            return true;
        }
        if let Some(a) = arg("create-tilemap:") {
            self.create_tilemap_object(a.trim().parse().unwrap_or(0));
            return true;
        }
        if let Some(name) = arg("tile-target:") {
            let tm = {
                let scene = self.scene();
                scene.find_by_name(&name).and_then(|go| scene.find_component::<Tilemap>(go))
            };
            if let Some(tm) = tm {
                self.graphs.tile_palette_window.target = tm;
                self.show.tile_palette = true;
            }
            return true;
        }
        if let Some(a) = arg("create-palette:") {
            let (folder, name) = a.split_once('|').unwrap_or((&a, "New Palette"));
            let p = self.create_palette_asset(folder, name);
            let r = self.db().ref_from_path(&p);
            self.graphs.tile_palette_window.palette = r;
            self.show.tile_palette = true;
            return true;
        }
        if let Some(p) = arg("palette-select:") {
            let r = self.db().ref_from_path(&p);
            self.graphs.tile_palette_window.palette = r;
            self.show.tile_palette = true;
            return true;
        }
        if let Some(a) = arg("palette-slice:") {
            let (sheet, rest) = a.split_once('|').unwrap_or((&a, ""));
            let v = ints(rest);
            if v.len() >= 2 {
                let pal = self.graphs.tile_palette_window.palette.clone();
                self.slice_sheet_into_palette(&pal, sheet, v[0], v[1]);
            }
            return true;
        }
        if let Some(path) = arg("slice-dialog:") {
            // Opens the Slice Sprite Sheet dialog.
            let s = &mut self.graphs.tile_palette_window.slice;
            s.path = path;
            s.columns = 4;
            s.rows = 4;
            s.open = true;
            self.show.tile_palette = true;
            return true;
        }
        if let Some(a) = arg("tile-brush:") {
            self.graphs.tile_palette_window.brush.clear();
            self.graphs.tile_palette_window.flags = 0;
            if let Some(rest) = a.strip_prefix("palette ") {
                let v = ints(rest);
                let pal = library::load_palette(&self.db(), &self.graphs.tile_palette_window.palette);
                if let Some(pal) = pal
                    && v.len() >= 4
                {
                    for pc in &pal.cells {
                        if pc.x >= v[0] && pc.x <= v[2] && pc.y >= v[1] && pc.y <= v[3] {
                            self.graphs.tile_palette_window.brush.push(BrushCell {
                                dx: pc.x - v[0],
                                dy: pc.y - v[1],
                                tile: pc.tile.clone(),
                                flags: 0,
                            });
                        }
                    }
                }
                self.graphs.tile_palette_window.brush_from_palette = true;
            } else {
                let tile = self.db().ref_from_path(&a);
                self.graphs.tile_palette_window.brush.push(BrushCell { dx: 0, dy: 0, tile, flags: 0 });
                self.graphs.tile_palette_window.brush_from_palette = false;
                // Shows the tile in the Inspector.
                self.selected_asset = a;
                self.selected = 0;
            }
            if self.graphs.tile_palette_window.tool == 0 {
                self.graphs.tile_palette_window.tool = 1;
            }
            return true;
        }
        if let Some(a) = arg("tile-flags:") {
            self.graphs.tile_palette_window.flags = a.trim().parse::<i32>().unwrap_or(0) as u8;
            return true;
        }
        if let Some(a) = arg("tile-tool:") {
            self.graphs.tile_palette_window.tool = a.trim().parse::<i32>().unwrap_or(0).clamp(0, 5);
            return true;
        }
        if let Some(a) = arg("tile-edit:") {
            let (path, patch) = a.split_once('|').unwrap_or((&a, ""));
            let r = self.db().ref_from_path(path);
            let t = library::load(&self.db(), &r);
            if let Some(t) = t {
                let mut j = t.to_json();
                if let (Ok(Json::Object(p)), Some(o)) = (serde_json::from_str::<Json>(patch), j.as_object_mut()) {
                    for (k, v) in p {
                        o.insert(k, v);
                    }
                }
                if let Some(n) = TileAsset::parse(&j) {
                    library::save(&self.db(), &r, &n);
                }
            }
            return true;
        }
        let edits = ["tile-paint:", "tile-box:", "tile-erase:", "tile-flood:"];
        let Some(cmd) = edits.iter().find(|p| c.starts_with(**p)) else { return false };
        let v = ints(&c[cmd.len()..]);
        let Some(tm) = self.tile_target() else { return true };
        match *cmd {
            "tile-paint:" if v.len() >= 2 => {
                self.paint_brush_at(tm, v[0], v[1]);
                self.mark_changed("Paint Tiles");
            }
            "tile-box:" if v.len() >= 4 => {
                self.box_fill_brush(tm, v[0], v[1], v[2], v[3], false);
                self.mark_changed("Paint Tiles");
            }
            "tile-erase:" if v.len() >= 2 => {
                self.erase_brush_at(tm, v[0], v[1]);
                self.mark_changed("Paint Tiles");
            }
            "tile-flood:" if v.len() >= 2 && !self.graphs.tile_palette_window.brush.is_empty() => {
                let (tile, flags) =
                    (self.graphs.tile_palette_window.brush[0].tile.clone(), self.graphs.tile_palette_window.flags);
                if let Some(map) = self.scene_mut().get_as_mut::<Tilemap>(tm) {
                    map.flood_fill(v[0], v[1], &tile, flags, 100000);
                }
                self.mark_changed("Paint Tiles");
            }
            _ => {}
        }
        true
    }

    /// The Tilemap component's inspector (immediate-mode items of an Inspector pass).
    fn draw_tilemap_inspector(&mut self, tilemap: ObjectId) {
        let Some((cells, refs)) =
            self.scene().get_as::<Tilemap>(tilemap).map(|t| (t.cell_count(), t.tile_refs().len()))
        else {
            return;
        };
        ui::text_disabled(&format!("{cells} tiles, {refs} tile assets"));
        if self.tilemap_grid(tilemap).is_none() {
            ui::text_colored(Vec4::new(1.0, 0.6, 0.3, 1.0), "Needs a Grid on this object or a parent.");
        }
        if ui::button("Open Tile Palette") {
            self.show.tile_palette = true;
            self.graphs.tile_palette_window.target = tilemap;
            if self.graphs.tile_palette_window.tool == 0 {
                self.graphs.tile_palette_window.tool = 1;
            }
        }
        ui::same_line();
        if ui::button("Clear All Tiles") {
            if let Some(t) = self.scene_mut().get_as_mut::<Tilemap>(tilemap) {
                t.clear_all();
            }
            self.mark_changed("Clear Tiles");
        }
    }

    /// The inspector of a tile asset (immediate-mode items).
    fn draw_tile_asset_inspector(&mut self, asset_ref: &str) {
        let Some(cur) = library::load(&self.db(), asset_ref) else {
            ui::text_disabled("Could not read this tile.");
            return;
        };
        let mut t = (*cur).clone();
        let mut changed = false;
        // Preview.
        self.draw_tile_sprite(asset_ref, Vec2::new(64.0, 64.0), -1);
        ui::spacing();
        ui::begin_field("Kind");
        changed |= ui::combo("##kind", &mut t.kind, &["Tile", "Rule Tile", "Animated Tile"]);
        changed |= self.asset_picker("Sprite Sheet", &mut t.sprite, "Texture");
        ui::begin_field("Sheet Cells");
        let mut cr = [t.columns, t.rows];
        if ui::input_int2("##cr", &mut cr) {
            t.columns = cr[0].clamp(1, 64);
            t.rows = cr[1].clamp(1, 64);
            changed = true;
        }
        ui::begin_field("Color");
        let mut col = [t.color.r, t.color.g, t.color.b, t.color.a];
        if ui::color_edit4("##col", &mut col) {
            t.color = Color::rgba(col[0], col[1], col[2], col[3]);
            changed = true;
        }
        ui::begin_field("Collider");
        changed |= ui::combo("##coll", &mut t.collider, &["None", "Sprite", "Grid"]);

        let frame_list = |f: &[i32]| f.iter().map(|v| format!("{v} ")).collect::<String>();
        let animated = t.kind == TileKind::Animated as i32;
        // Frame picker: the sheet with its cell grid; click selects (animated: click toggles frames in order).
        ui::separator_text(if animated { "Frames" } else { "Sprite" });
        let cell = (ui::content_region_avail().x / t.columns.max(1) as f32).clamp(14.0, 40.0);
        let mut frames = t.frames.clone();
        for i in 0..t.columns * t.rows {
            if i % t.columns != 0 {
                ui::same_line();
            }
            let sel = frames.contains(&i);
            if sel {
                self.graphs.tile_palette_window.sheet_cell_outline = gui::rgba(90, 200, 255, 255);
            }
            if self.draw_sheet_cell(&t.sprite, t.columns, t.rows, i, Vec2::new(cell, cell), Color::WHITE) {
                if !animated {
                    frames = vec![i];
                } else if sel && frames.len() > 1 {
                    if let Some(p) = frames.iter().position(|f| *f == i) {
                        frames.remove(p);
                    }
                } else if !sel {
                    frames.push(i);
                }
                changed = true;
            }
        }
        t.frames = frames;
        if animated {
            let mut fl = frame_list(&t.frames);
            ui::begin_field("Frame Order");
            if ui::input_text("##fo", &mut fl, 0) {
                let v = ints(&fl);
                if !v.is_empty() {
                    t.frames = v;
                    changed = true;
                }
            }
            ui::begin_field("Speed (fps)");
            changed |= ui::drag_float("##spd", &mut t.speed, 0.0, 120.0);
            ui::begin_field("Start Time");
            changed |= ui::drag_float("##st", &mut t.start_time, 0.0, 100.0);
        }
        if t.kind == TileKind::Rule as i32 {
            ui::separator_text("Rules (first match wins)");
            let (mut remove, mut up) = (None, None);
            let n_rules = t.rules.len();
            for ri in 0..n_rules {
                ui::begin_group();
                // 3x3 neighbour grid: green = this tile, red cross = not this, empty = any.
                const ORDER: [i32; 9] = [0, 1, 2, 3, -1, 4, 5, 6, 7];
                for (g, &o) in ORDER.iter().enumerate() {
                    if g % 3 != 0 {
                        ui::same_line();
                    }
                    if o < 0 {
                        let f0 = t.rules[ri].frames.first().copied().unwrap_or(0);
                        self.draw_sheet_cell(&t.sprite, t.columns, t.rows, f0, Vec2::new(22.0, 22.0), Color::WHITE);
                        continue;
                    }
                    let n = &mut t.rules[ri].neighbors[o as usize];
                    // Neighbour cell: click cycles any / this / not this, right-click resets.
                    let state = *n;
                    let clicked = ui::draw("##n", Vec2::new(22.0, 22.0), move |d| {
                        d.rect(Vec2::default(), Vec2::new(22.0, 22.0), gui::rgba(52, 54, 60, 255), 3.0, true, 1.0);
                        if state == 1 {
                            d.rect(
                                Vec2::new(6.0, 6.0),
                                Vec2::new(16.0, 16.0),
                                gui::rgba(90, 220, 120, 255),
                                5.0,
                                true,
                                1.0,
                            );
                        }
                        if state == 2 {
                            let red = gui::rgba(240, 90, 80, 255);
                            d.line(Vec2::new(6.0, 6.0), Vec2::new(16.0, 16.0), red, 2.0);
                            d.line(Vec2::new(16.0, 6.0), Vec2::new(6.0, 16.0), red, 2.0);
                        }
                    });
                    if clicked {
                        *n = (*n + 1) % 3;
                        changed = true;
                    }
                    if ui::is_item_clicked(1) {
                        *n = 0;
                        changed = true;
                    }
                }
                ui::end_group();
                ui::same_line();
                ui::begin_group();
                let r = &mut t.rules[ri];
                ui::set_next_item_width(110.0);
                changed |= ui::combo(
                    "Transform",
                    &mut r.transform,
                    &["Fixed", "Rotated", "Mirror X", "Mirror Y", "Mirror XY"],
                );
                ui::set_next_item_width(110.0);
                changed |= ui::combo("Output", &mut r.output, &["Single", "Random", "Animation"]);
                let mut fl = frame_list(&r.frames);
                ui::set_next_item_width(110.0);
                if ui::input_text("Frames", &mut fl, 0) {
                    let v = ints(&fl);
                    if !v.is_empty() {
                        r.frames = v;
                        changed = true;
                    }
                }
                if r.output == 2 {
                    ui::set_next_item_width(110.0);
                    changed |= ui::drag_float("Speed", &mut r.speed, 0.0, 120.0);
                }
                let mut rc = r.collider + 1;
                ui::set_next_item_width(110.0);
                if ui::combo("Collider", &mut rc, &["(tile)", "None", "Sprite", "Grid"]) {
                    r.collider = rc - 1;
                    changed = true;
                }
                if ui::small_button("Up") && ri > 0 {
                    up = Some(ri);
                }
                ui::same_line();
                if ui::small_button("Remove") {
                    remove = Some(ri);
                }
                ui::end_group();
                ui::separator();
            }
            if let Some(u) = up {
                t.rules.swap(u, u - 1);
                changed = true;
            }
            if let Some(r) = remove {
                t.rules.remove(r);
                changed = true;
            }
            if ui::button("Add Rule") {
                let f0 = t.frames.first().copied().unwrap_or(0);
                t.rules.push(zengine_tilemap::TileRule { frames: vec![f0], ..Default::default() });
                changed = true;
            }
            ui::text_disabled("Neighbours: click cycles any / this tile / not this tile.");
        }
        if changed {
            library::save(&self.db(), asset_ref, &t);
        }
    }

    /// Painting with the active tile tool in the Scene view: true when the tool used the mouse ray.
    fn tilemap_scene_tool(&mut self, ray: &Ray) -> bool {
        if !self.show.tile_palette || self.graphs.tile_palette_window.tool == 0 || !self.editing() {
            return false;
        }
        let Some(tm) = self.tile_target() else { return false };
        let Some(grid) = self.tilemap_grid(tm) else { return false };
        let io = gui::io();
        if self.scene_hovered && !io.want_text_input {
            let st = &mut self.graphs.tile_palette_window;
            for (i, k) in TOOL_KEYS.iter().enumerate() {
                if gui::is_key_pressed(gui::letter(*k), false) && !io.key_ctrl {
                    st.tool = i as i32;
                }
            }
            if gui::is_key_pressed(gui::Key::LeftBracket, false) {
                st.flags = rotate_flags(st.flags, 1);
            }
            if gui::is_key_pressed(gui::Key::RightBracket, false) {
                st.flags = rotate_flags(st.flags, 3);
            }
            if st.tool == 0 {
                return false;
            }
        }
        // Mouse ray against the tilemap plane (z = 0 in the tilemap's space).
        let world = {
            let scene = self.scene();
            let Some(go) = scene.component_owner(tm) else { return false };
            scene.local_to_world(go)
        };
        let inv = world.inverse();
        let (o, d) = (inv.transform_point(ray.origin), inv.transform_dir(ray.dir));
        if d.z.abs() < 1e-6 {
            return false;
        }
        let t = -o.z / d.z;
        if t < 0.0 {
            return false;
        }
        let hit = o + d * t;
        let (cx, cy) = grid.local_to_cell(hit);
        let st = &mut self.graphs.tile_palette_window;
        st.hover_x = cx;
        st.hover_y = cy;

        // Context grid around the cursor and the brush footprint.
        let mut lines: Vec<(Vec3, Vec3, Color)> = Vec::new();
        let mut outline = |x: i32, y: i32, c: Color| {
            let s = grid.cell_shape(x, y);
            for i in 0..s.len() {
                let (a, b) = (s[i], s[(i + 1) % s.len()]);
                lines.push((
                    world.transform_point(Vec3::new(a.x, a.y, 0.0)),
                    world.transform_point(Vec3::new(b.x, b.y, 0.0)),
                    c,
                ));
            }
        };
        for y in cy - 6..=cy + 6 {
            for x in cx - 6..=cx + 6 {
                let dd = (((x - cx) * (x - cx) + (y - cy) * (y - cy)) as f32).sqrt();
                if dd <= 6.0 {
                    outline(x, y, Color::rgba(1.0, 1.0, 1.0, 0.22 * (1.0 - dd / 6.5)));
                }
            }
        }
        let hot = if st.tool == 4 { Color::rgba(1.0, 0.35, 0.3, 1.0) } else { Color::rgba(0.35, 0.85, 1.0, 1.0) };
        if st.boxing {
            for y in st.box_y.min(cy)..=st.box_y.max(cy) {
                for x in st.box_x.min(cx)..=st.box_x.max(cx) {
                    outline(x, y, hot);
                }
            }
        } else if (st.tool == 1 || st.tool == 4) && !st.brush.is_empty() {
            for b in &st.brush {
                let (dx, dy) = orient_offset(b.dx, b.dy, st.flags);
                outline(cx + dx, cy + dy, hot);
            }
        } else {
            outline(cx, cy, hot);
        }
        if let Some(r) = self.renderer.as_mut() {
            for (a, b, c) in lines {
                r.draw_line(a, b, c, false);
            }
        }

        if !self.scene_hovered || self.camera_drag != 0 || io.key_alt {
            return true;
        }
        let mut changed = false;
        if gui::is_mouse_clicked(0) {
            let st = &mut self.graphs.tile_palette_window;
            st.stroking = true;
            st.last_x = i32::MIN;
            if st.tool == 2 {
                st.boxing = true;
                st.box_x = cx;
                st.box_y = cy;
            }
            if st.tool == 3 && !st.brush.is_empty() {
                let (tile, flags) = (st.brush[0].tile.clone(), compose_flags(st.brush[0].flags, st.flags));
                if let Some(map) = self.scene_mut().get_as_mut::<Tilemap>(tm) {
                    changed = map.flood_fill(cx, cy, &tile, flags, 100000) > 0;
                }
            }
            if self.graphs.tile_palette_window.tool == 5 {
                let picked = {
                    let scene = self.scene();
                    scene
                        .get_as::<Tilemap>(tm)
                        .and_then(|m| m.cell(cx, cy).map(|c| (m.tile(cx, cy).to_string(), c.flags)))
                };
                let st = &mut self.graphs.tile_palette_window;
                st.brush.clear();
                if let Some((tile, flags)) = picked {
                    st.brush.push(BrushCell { dx: 0, dy: 0, tile, flags });
                }
                st.flags = 0;
                st.tool = 1;
            }
        }
        let st = &self.graphs.tile_palette_window;
        if st.stroking && gui::is_mouse_down(0) && (cx != st.last_x || cy != st.last_y) {
            if st.tool == 1 && !st.brush.is_empty() {
                self.paint_brush_at(tm, cx, cy);
                changed = true;
            }
            if self.graphs.tile_palette_window.tool == 4 {
                self.erase_brush_at(tm, cx, cy);
                changed = true;
            }
            self.graphs.tile_palette_window.last_x = cx;
            self.graphs.tile_palette_window.last_y = cy;
        }
        if gui::is_mouse_released(0) {
            if self.graphs.tile_palette_window.boxing {
                let (bx, by) = (self.graphs.tile_palette_window.box_x, self.graphs.tile_palette_window.box_y);
                self.box_fill_brush(tm, bx, by, cx, cy, io.key_shift);
                changed = true;
            }
            self.graphs.tile_palette_window.boxing = false;
            self.graphs.tile_palette_window.stroking = false;
        }
        if changed {
            self.mark_changed("Paint Tiles");
        }
        true
    }

    /// Project > Create > 2D > Tile Palette: the new asset's path.
    fn create_palette_asset(&mut self, folder: &str, name: &str) -> String {
        let mut db = self.db();
        let rel = db.unique_path(folder, name, ".palette");
        let _ = files::write_text_file(
            db.absolute_path(&rel),
            &zengine_editor_core::json_dump(&TilePaletteAsset::default().to_json(), 2),
        );
        db.refresh();
        rel
    }

    /// Cuts a sprite sheet into one tile per cell (next to the palette) and lays them out in the palette below the
    /// existing tiles: the number of tiles made.
    fn slice_sheet_into_palette(&mut self, palette_ref: &str, sheet_path: &str, columns: i32, rows: i32) -> i32 {
        let mut db = self.db();
        let pal = library::load_palette(&db, palette_ref);
        let sheet_ref = db.ref_from_path(sheet_path);
        let Some(pal) = pal.filter(|_| !sheet_ref.is_empty()) else { return 0 };
        let mut p = (*pal).clone();
        let pal_path = db.path_from_ref(palette_ref);
        let folder = pal_path.rsplit_once('/').map(|(f, _)| f.to_string()).unwrap_or_default();
        let base = stem(sheet_path);
        let top = if p.cells.is_empty() { 0 } else { p.cells.iter().map(|c| c.y - 1).min().unwrap_or(0).min(0) };
        let mut made = Vec::new();
        for i in 0..columns * rows {
            let t = TileAsset { sprite: sheet_ref.clone(), columns, rows, frames: vec![i], ..Default::default() };
            let rel = db.unique_path(&folder, &format!("{base}_{i}"), ".tile");
            let _ = files::write_text_file(db.absolute_path(&rel), &zengine_editor_core::json_dump(&t.to_json(), 2));
            made.push(rel);
        }
        db.refresh();
        for (i, rel) in made.iter().enumerate() {
            let i = i as i32;
            p.cells.push(PaletteCell { x: i % columns, y: top - i / columns, tile: db.ref_from_path(rel) });
        }
        library::save_palette(&db, palette_ref, &p);
        made.len() as i32
    }
}
