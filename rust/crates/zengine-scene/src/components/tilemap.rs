//! Tilemap components (C++ Tilemap.h, FR-2D-02): Grid layouts, Tilemap layers (cell storage and editing),
//! TilemapRenderer and TilemapCollider2D. Tile assets, rule resolution and collider shapes live in zengine-tilemap.
//!
//! A Grid owns Tilemap layers on child objects; cell positions are in each tilemap object's own space, so offsetting
//! a layer moves its tiles. A Tilemap stores cells (x, y) -> tile asset + per-cell flip / rotation / tint.

use std::any::Any;
use std::cell::RefCell;
use std::collections::{HashSet, VecDeque};

use zengine_core::{FastMap, Json, ObjectId};
use zengine_math::{Color, Vec2, Vec3};

use super::physics2d::{COLLIDER2D_FAMILY, Collider2DBase};
use crate::{Archive, Component, PropInfo, ReadArchive, Scene, describe_fields, p};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GridLayout {
    Rectangle = 0,
    Hexagon = 1,
    Isometric = 2,
    HexagonFlat = 3,
}

/// Per-cell transform flags: 90-degree rotation steps (counter-clockwise) and flips.
pub const TILE_ROT_MASK: u8 = 3;
pub const TILE_FLIP_X: u8 = 4;
pub const TILE_FLIP_Y: u8 = 8;

#[derive(Clone, Debug)]
pub struct Grid {
    pub cell_size: Vec3,
    pub cell_gap: Vec3,
    /// [`GridLayout`] as an int.
    pub cell_layout: i32,
}

impl Default for Grid {
    fn default() -> Self {
        Self { cell_size: Vec3::new(1.0, 1.0, 0.0), cell_gap: Vec3::ZERO, cell_layout: 0 }
    }
}

impl Component for Grid {
    fn type_name(&self) -> &'static str {
        "Grid"
    }
    describe_fields!(self, ar => {
        vector(p("cellSize"), self.cell_size);
        vector(p("cellGap"), self.cell_gap);
        choice(
            p("cellLayout"),
            self.cell_layout,
            &["Rectangle", "Hexagon", "Isometric", "Hexagon (flat top)"],
        );
    });
}

impl Grid {
    fn layout(&self) -> GridLayout {
        match self.cell_layout {
            1 => GridLayout::Hexagon,
            2 => GridLayout::Isometric,
            3 => GridLayout::HexagonFlat,
            _ => GridLayout::Rectangle,
        }
    }

    /// Local (grid object space) centre of a cell.
    pub fn cell_center_local(&self, x: i32, y: i32) -> Vec3 {
        let (px, py) = (self.cell_size.x + self.cell_gap.x, self.cell_size.y + self.cell_gap.y);
        let (fx, fy) = (x as f32, y as f32);
        match self.layout() {
            GridLayout::Hexagon => Vec3::new((fx + 0.5 * (y & 1) as f32) * px, fy * py * 0.75, 0.0),
            GridLayout::HexagonFlat => Vec3::new(fx * px * 0.75, (fy + 0.5 * (x & 1) as f32) * py, 0.0),
            GridLayout::Isometric => Vec3::new((fx - fy) * px * 0.5, (fx + fy + 1.0) * py * 0.5, 0.0),
            GridLayout::Rectangle => Vec3::new((fx + 0.5) * px, (fy + 0.5) * py, 0.0),
        }
    }

    /// The cell containing a local point.
    pub fn local_to_cell(&self, l: Vec3) -> (i32, i32) {
        let px = (self.cell_size.x + self.cell_gap.x).max(1e-4);
        let py = (self.cell_size.y + self.cell_gap.y).max(1e-4);
        match self.layout() {
            GridLayout::Isometric => {
                let (u, v) = (l.x / (px * 0.5), l.y / (py * 0.5) - 1.0);
                (((u + v) * 0.5).round() as i32, ((v - u) * 0.5).round() as i32)
            }
            GridLayout::Hexagon | GridLayout::HexagonFlat => {
                // Nearest centre among the candidates around the estimate (in cell-normalized space).
                let flat = self.layout() == GridLayout::HexagonFlat;
                let ex = if flat { (l.x / (px * 0.75)).round() } else { (l.x / px).round() } as i32;
                let ey = if flat { (l.y / py).round() } else { (l.y / (py * 0.75)).round() } as i32;
                let (mut best, mut out) = (f32::MAX, (ex, ey));
                for dy in -1..=1 {
                    for dx in -1..=1 {
                        let c = self.cell_center_local(ex + dx, ey + dy);
                        let (nx, ny) = ((l.x - c.x) / px, (l.y - c.y) / py);
                        let d = nx * nx + ny * ny;
                        if d < best {
                            best = d;
                            out = (ex + dx, ey + dy);
                        }
                    }
                }
                out
            }
            GridLayout::Rectangle => ((l.x / px).floor() as i32, (l.y / py).floor() as i32),
        }
    }

    /// The cell's outline around its centre (local XY), for gizmos and colliders.
    pub fn cell_shape(&self, x: i32, y: i32) -> Vec<Vec2> {
        let c = self.cell_center_local(x, y);
        let (hx, hy) = (self.cell_size.x * 0.5, self.cell_size.y * 0.5);
        let s: Vec<(f32, f32)> = match self.layout() {
            GridLayout::Hexagon => {
                vec![(0.0, hy), (-hx, hy * 0.5), (-hx, -hy * 0.5), (0.0, -hy), (hx, -hy * 0.5), (hx, hy * 0.5)]
            }
            GridLayout::HexagonFlat => {
                vec![(hx, 0.0), (hx * 0.5, hy), (-hx * 0.5, hy), (-hx, 0.0), (-hx * 0.5, -hy), (hx * 0.5, -hy)]
            }
            GridLayout::Isometric => vec![(0.0, hy), (-hx, 0.0), (0.0, -hy), (hx, 0.0)],
            GridLayout::Rectangle => vec![(-hx, -hy), (hx, -hy), (hx, hy), (-hx, hy)],
        };
        s.into_iter().map(|(x, y)| Vec2::new(x + c.x, y + c.y)).collect()
    }
}

/// One painted cell.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TileCell {
    /// Index into [`Tilemap::tile_refs`].
    pub tile: i32,
    pub flags: u8,
    pub color: Color,
}

pub fn tile_key(x: i32, y: i32) -> i64 {
    ((x as i64) << 32) ^ (y as u32 as i64)
}
pub fn tile_key_x(k: i64) -> i32 {
    (k >> 32) as i32
}
pub fn tile_key_y(k: i64) -> i32 {
    (k & 0xFFFF_FFFF) as u32 as i32
}

/// Size of one tilemap dirty-tracking chunk along each axis (in cells).
pub const TILEMAP_CHUNK_SIZE: i32 = 16;

/// A layer of cells below a Grid.
pub struct Tilemap {
    pub color: Color,
    pub tile_anchor: Vec3,
    pub animation_frame_rate: f32,
    tiles: Vec<String>,
    cells: FastMap<i64, TileCell>,
    revision: u64,
    /// Revision of the last change that invalidated the whole map (load, clear, bulk touch).
    full_rebuild_rev: u64,
    /// Per-chunk (`TILEMAP_CHUNK_SIZE` x `TILEMAP_CHUNK_SIZE`) latest revision of edits affecting that chunk
    /// (including immediate neighbor chunks on borders for rule-tile re-evaluation).
    chunk_revs: FastMap<i64, u64>,
    /// Serialized cells (rebuilt lazily when the revision changes).
    cells_json: RefCell<(u64, Json, Json, Json)>,
    /// Rule / asset resolution state kept by zengine-tilemap between frames.
    pub resolve_cache: Option<Box<dyn Any + Send>>,
}

impl Default for Tilemap {
    fn default() -> Self {
        Self {
            color: Color::WHITE,
            tile_anchor: Vec3::new(0.5, 0.5, 0.0),
            animation_frame_rate: 1.0,
            tiles: Vec::new(),
            cells: FastMap::default(),
            revision: 1,
            full_rebuild_rev: 1,
            chunk_revs: FastMap::default(),
            cells_json: RefCell::new((0, Json::Null, Json::Null, Json::Null)),
            resolve_cache: None,
        }
    }
}

impl std::fmt::Debug for Tilemap {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Tilemap").field("tiles", &self.tiles).field("cells", &self.cells.len()).finish()
    }
}

fn hidden(name: &'static str) -> PropInfo {
    p(name).hidden()
}

fn is_white(c: &Color) -> bool {
    c.r == 1.0 && c.g == 1.0 && c.b == 1.0 && c.a == 1.0
}

impl Tilemap {
    fn refresh_cells_cache(&self) -> std::cell::Ref<'_, (u64, Json, Json, Json)> {
        if self.cells_json.borrow().0 != self.revision {
            // Cells: flat [x, y, tile, flags, ...]; tints of non-white cells: [x, y, r, g, b, a, ...].
            let mut keys: Vec<i64> = self.cells.keys().copied().collect();
            keys.sort_unstable();
            let (mut flat, mut tints) = (Vec::new(), Vec::new());
            for k in keys {
                let c = &self.cells[&k];
                let (x, y) = (tile_key_x(k), tile_key_y(k));
                flat.extend([Json::from(x), Json::from(y), Json::from(c.tile), Json::from(c.flags as i32)]);
                if !is_white(&c.color) {
                    tints.extend([x as f32, y as f32, c.color.r, c.color.g, c.color.b, c.color.a].map(Json::from));
                }
            }
            let tiles = Json::Array(self.tiles.iter().map(|t| Json::from(t.as_str())).collect());
            *self.cells_json.borrow_mut() = (self.revision, tiles, Json::Array(flat), Json::Array(tints));
        }
        self.cells_json.borrow()
    }
}

impl Component for Tilemap {
    fn type_name(&self) -> &'static str {
        "Tilemap"
    }
    fn describe_read(&self, ar: &mut dyn ReadArchive) {
        ar.colour(&p("color"), self.color);
        ar.vector(&p("tileAnchor"), self.tile_anchor);
        ar.float(&p("animationFrameRate"), self.animation_frame_rate);
        if ar.wants_raw() {
            let cache = self.refresh_cells_cache();
            ar.raw(&hidden("tiles"), &cache.1);
            ar.raw(&hidden("cells"), &cache.2);
            ar.raw(&hidden("tints"), &cache.3);
        }
    }
    fn describe(&mut self, ar: &mut dyn Archive) {
        ar.colour(&p("color"), &mut self.color);
        ar.vector(&p("tileAnchor"), &mut self.tile_anchor);
        ar.float(&p("animationFrameRate"), &mut self.animation_frame_rate);
        if !ar.reading() {
            let (mut t, mut c, mut tn) = {
                let cache = self.refresh_cells_cache();
                (cache.1.clone(), cache.2.clone(), cache.3.clone())
            };
            ar.raw(&hidden("tiles"), &mut t);
            ar.raw(&hidden("cells"), &mut c);
            ar.raw(&hidden("tints"), &mut tn);
            return;
        }
        let (mut t, mut c, mut tn) = (Json::Null, Json::Null, Json::Null);
        ar.raw(&hidden("tiles"), &mut t);
        ar.raw(&hidden("cells"), &mut c);
        ar.raw(&hidden("tints"), &mut tn);
        if t.is_null() && c.is_null() {
            return; // archives that do not carry raw data
        }
        self.tiles.clear();
        self.cells.clear();
        if let Some(a) = t.as_array() {
            self.tiles = a.iter().map(|r| r.as_str().unwrap_or_default().to_owned()).collect();
        }
        let int = |v: &Json| v.as_i64().or_else(|| v.as_f64().map(|f| f as i64)).unwrap_or(0);
        let num = |v: &Json| v.as_f64().unwrap_or(0.0) as f32;
        if let Some(a) = c.as_array() {
            for q in a.as_chunks::<4>().0 {
                let cell = TileCell { tile: int(&q[2]) as i32, flags: int(&q[3]) as u8, color: Color::WHITE };
                if cell.tile >= 0 && (cell.tile as usize) < self.tiles.len() {
                    self.cells.insert(tile_key(int(&q[0]) as i32, int(&q[1]) as i32), cell);
                }
            }
        }
        if let Some(a) = tn.as_array() {
            for q in a.as_chunks::<6>().0 {
                if let Some(cell) = self.cells.get_mut(&tile_key(num(&q[0]) as i32, num(&q[1]) as i32)) {
                    cell.color = Color::rgba(num(&q[2]), num(&q[3]), num(&q[4]), num(&q[5]));
                }
            }
        }
        self.touch();
    }
}

impl Tilemap {
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Revision of the latest full-map invalidation (load, clear, bulk touch).
    pub fn full_rebuild_rev(&self) -> u64 {
        self.full_rebuild_rev
    }

    /// Per-chunk (`TILEMAP_CHUNK_SIZE`) latest edit revision for incremental cache updates.
    pub fn chunk_revs(&self) -> &FastMap<i64, u64> {
        &self.chunk_revs
    }

    /// Marks the entire map changed (bulk operations / deserialization).
    pub fn touch(&mut self) {
        self.revision += 1;
        self.full_rebuild_rev = self.revision;
        self.chunk_revs.clear();
    }

    fn mark_cell_dirty(&mut self, x: i32, y: i32) {
        self.revision += 1;
        let rev = self.revision;
        // Include adjacent chunks when editing a cell on a chunk border (rule tiles inspect 8 neighbors).
        let cx0 = (x - 1).div_euclid(TILEMAP_CHUNK_SIZE);
        let cx1 = (x + 1).div_euclid(TILEMAP_CHUNK_SIZE);
        let cy0 = (y - 1).div_euclid(TILEMAP_CHUNK_SIZE);
        let cy1 = (y + 1).div_euclid(TILEMAP_CHUNK_SIZE);
        for cy in cy0..=cy1 {
            for cx in cx0..=cx1 {
                self.chunk_revs.insert(tile_key(cx, cy), rev);
            }
        }
    }

    pub fn cells(&self) -> &FastMap<i64, TileCell> {
        &self.cells
    }

    pub fn tile_refs(&self) -> &[String] {
        &self.tiles
    }

    pub fn cell_count(&self) -> usize {
        self.cells.len()
    }

    pub fn has_tile(&self, x: i32, y: i32) -> bool {
        self.cells.contains_key(&tile_key(x, y))
    }

    pub fn cell(&self, x: i32, y: i32) -> Option<&TileCell> {
        self.cells.get(&tile_key(x, y))
    }

    /// The tile reference of a cell (empty when there is none).
    pub fn tile(&self, x: i32, y: i32) -> &str {
        self.cell(x, y).map_or("", |c| &self.tiles[c.tile as usize])
    }

    fn tile_index(&mut self, r: &str) -> i32 {
        if let Some(i) = self.tiles.iter().position(|t| t == r) {
            return i as i32;
        }
        // Reuse a slot no cell uses any more.
        let mut used = vec![false; self.tiles.len()];
        for c in self.cells.values() {
            if let Some(u) = used.get_mut(c.tile as usize) {
                *u = true;
            }
        }
        if let Some(i) = used.iter().position(|u| !u) {
            self.tiles[i] = r.to_owned();
            return i as i32;
        }
        self.tiles.push(r.to_owned());
        self.tiles.len() as i32 - 1
    }

    /// Paints a cell (an empty reference erases it).
    pub fn set_tile(&mut self, x: i32, y: i32, r: &str, flags: u8) {
        let k = tile_key(x, y);
        if r.is_empty() {
            if self.cells.remove(&k).is_some() {
                self.mark_cell_dirty(x, y);
            }
            return;
        }
        let idx = self.tile_index(r);
        if self.cells.get(&k).is_some_and(|c| c.tile == idx && c.flags == flags) {
            return;
        }
        self.cells.insert(k, TileCell { tile: idx, flags, color: Color::WHITE });
        self.mark_cell_dirty(x, y);
    }

    pub fn set_flags(&mut self, x: i32, y: i32, flags: u8) {
        if let Some(c) = self.cells.get_mut(&tile_key(x, y))
            && c.flags != flags
        {
            c.flags = flags;
            self.mark_cell_dirty(x, y);
        }
    }

    pub fn set_color(&mut self, x: i32, y: i32, color: Color) {
        if let Some(c) = self.cells.get_mut(&tile_key(x, y)) {
            c.color = color;
            self.mark_cell_dirty(x, y);
        }
    }

    pub fn box_fill(&mut self, x0: i32, y0: i32, x1: i32, y1: i32, r: &str, flags: u8) {
        let (x0, x1) = (x0.min(x1), x0.max(x1));
        let (y0, y1) = (y0.min(y1), y0.max(y1));
        for y in y0..=y1 {
            for x in x0..=x1 {
                self.set_tile(x, y, r, flags);
            }
        }
    }

    /// Fills the 4-connected region of cells holding the same tile as (x, y); empty regions stay inside the used
    /// bounds (grown by one cell). Returns the number of cells changed.
    pub fn flood_fill(&mut self, x: i32, y: i32, r: &str, flags: u8, max_cells: usize) -> usize {
        let target = self.tile(x, y).to_owned();
        if target == r {
            return 0;
        }
        let (mut bx0, mut by0, mut bx1, mut by1) = (x, y, x, y);
        if target.is_empty() {
            // An empty region is bounded by the used area (plus a one-cell margin).
            let Some((a, b, c, d)) = self.bounds() else {
                self.set_tile(x, y, r, flags);
                return 1;
            };
            (bx0, by0, bx1, by1) = (a.min(x) - 1, b.min(y) - 1, c.max(x) + 1, d.max(y) + 1);
        }
        let mut q = VecDeque::from([(x, y)]);
        let mut seen = HashSet::from([tile_key(x, y)]);
        let mut region = Vec::new();
        while region.len() < max_cells
            && let Some((cx, cy)) = q.pop_front()
        {
            region.push((cx, cy));
            for (dx, dy) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
                let (nx, ny) = (cx + dx, cy + dy);
                if target.is_empty() && (nx < bx0 || nx > bx1 || ny < by0 || ny > by1) {
                    continue;
                }
                if !seen.insert(tile_key(nx, ny)) {
                    continue;
                }
                if self.tile(nx, ny) == target {
                    q.push_back((nx, ny));
                }
            }
        }
        for &(cx, cy) in &region {
            self.set_tile(cx, cy, r, flags);
        }
        region.len()
    }

    /// Replaces every cell of tile `from` with `to` (keeping flags and tints). Returns the number of cells.
    pub fn swap_tile(&mut self, from: &str, to: &str) -> usize {
        let keys: Vec<i64> =
            self.cells.iter().filter(|(_, c)| self.tiles[c.tile as usize] == from).map(|(k, _)| *k).collect();
        for &k in &keys {
            let c = self.cells[&k];
            self.set_tile(tile_key_x(k), tile_key_y(k), to, c.flags);
            if !to.is_empty()
                && let Some(n) = self.cells.get_mut(&k)
            {
                n.color = c.color;
            }
        }
        keys.len()
    }

    pub fn clear_all(&mut self) {
        if self.cells.is_empty() && self.tiles.is_empty() {
            return;
        }
        self.cells.clear();
        self.tiles.clear();
        self.touch();
    }

    /// (min x, min y, max x, max y) of the painted cells.
    pub fn bounds(&self) -> Option<(i32, i32, i32, i32)> {
        if self.cells.is_empty() {
            return None;
        }
        let mut b = (i32::MAX, i32::MAX, i32::MIN, i32::MIN);
        for &k in self.cells.keys() {
            let (x, y) = (tile_key_x(k), tile_key_y(k));
            b = (b.0.min(x), b.1.min(y), b.2.max(x), b.3.max(y));
        }
        Some(b)
    }
}

/// The Grid component on `go` or its nearest ancestor (component id).
pub fn grid_of(scene: &Scene, go: ObjectId) -> Option<ObjectId> {
    let mut t = Some(go);
    while let Some(g) = t {
        if let Some(id) = scene.find_component::<Grid>(g) {
            return Some(id);
        }
        t = scene.transform(g).parent();
    }
    None
}

#[derive(Clone, Debug)]
pub struct TilemapRenderer {
    pub sorting_layer: String,
    pub sorting_order: i32,
    pub point_filter: bool,
}

impl Default for TilemapRenderer {
    fn default() -> Self {
        Self { sorting_layer: "Default".into(), sorting_order: 0, point_filter: true }
    }
}

impl Component for TilemapRenderer {
    fn type_name(&self) -> &'static str {
        "TilemapRenderer"
    }
    describe_fields!(self, ar => {
        text(p("sortingLayer").sorting_layer(), self.sorting_layer);
        int(p("sortingOrder"), self.sorting_order);
        bool(p("pointFilter"), self.point_filter);
    });
}

/// Collision shapes of the solid cells of the Tilemap on the same object.
#[derive(Default)]
pub struct TilemapCollider2D {
    pub base: Collider2DBase,
    /// Runtime: polygons in the tilemap object's local XY plane, and a key that changes whenever they would.
    /// Filled by `zengine_tilemap::update_tilemap_colliders` before the 2D physics step.
    pub polygons: Vec<Vec<Vec2>>,
    pub shape_key: String,
    /// Per-chunk cached collider polygons kept by zengine-tilemap for incremental rebuilds.
    pub collider_cache: Option<Box<dyn Any + Send>>,
}

impl Clone for TilemapCollider2D {
    fn clone(&self) -> Self {
        Self {
            base: self.base.clone(),
            polygons: self.polygons.clone(),
            shape_key: self.shape_key.clone(),
            collider_cache: None,
        }
    }
}

impl std::fmt::Debug for TilemapCollider2D {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TilemapCollider2D")
            .field("base", &self.base)
            .field("polygons", &self.polygons.len())
            .field("shape_key", &self.shape_key)
            .finish()
    }
}

impl Component for TilemapCollider2D {
    fn type_name(&self) -> &'static str {
        "TilemapCollider2D"
    }
    fn family(&self) -> Option<&'static str> {
        Some(COLLIDER2D_FAMILY)
    }
    describe_fields!(self, ar => {
        nested(self.base);
    });
}
