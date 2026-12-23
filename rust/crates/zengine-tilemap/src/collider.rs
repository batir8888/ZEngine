//! TilemapCollider2D shapes: cached per-tile / per-sprite `.meta` physics polygons for `TileCollider::Sprite` tiles,
//! dirty-chunk incremental rebuilds with cross-chunk greedy rectangle merging, and collider invalidation decoupled
//! from unrelated `AssetDatabase::version()` bumps.

use std::sync::Arc;

use zengine_assets::{AssetDatabase, split_sub_ref};
use zengine_core::{FastMap, FastSet, ObjectId};
use zengine_math::Vec2;
use zengine_scene::Scene;
use zengine_scene::components::{
    Grid, GridLayout, TILE_FLIP_X, TILE_FLIP_Y, TILE_ROT_MASK, TILEMAP_CHUNK_SIZE, Tilemap, TilemapCollider2D, grid_of,
    tile_key, tile_key_x, tile_key_y,
};

use crate::asset::{ShapeList, TileAsset, TileCollider};
use crate::library;
use crate::resolve::{Resolved, resolved_cells};

/// A key that changes whenever the collider shapes of the Tilemap on `go` would ("none" without a Tilemap/Grid).
pub fn shape_key(scene: &Scene, go: ObjectId) -> String {
    let (Some(tm), Some(g)) =
        (scene.get_component::<Tilemap>(go), grid_of(scene, go).and_then(|g| scene.get_as::<Grid>(g)))
    else {
        return "none".into();
    };
    format!(
        "{}|{}|{},{},{},{}|{}",
        tm.revision(),
        library::generation(),
        g.cell_size.x,
        g.cell_size.y,
        g.cell_gap.x,
        g.cell_gap.y,
        g.cell_layout
    )
}

/// Resolves custom physics shapes for a tile in normalized `[0..1, 0..1]` cell space (bottom-left origin), cached on
/// [`TileAsset`] so `.meta` files are read and parsed at most once per tile/version instead of once per cell:
/// 1. `TileAsset::physics_shapes` if present;
/// 2. Sprite subregion `physicsShape` (or single-sprite `spritePhysicsShape`) from the texture's `.meta`.
fn custom_tile_shapes(db: &AssetDatabase, asset: &TileAsset) -> ShapeList {
    if !asset.physics_shapes.is_empty() {
        return Arc::from(asset.physics_shapes.as_slice());
    }
    if asset.sprite.is_empty() {
        static EMPTY: std::sync::LazyLock<ShapeList> = std::sync::LazyLock::new(|| Arc::from([]));
        return Arc::clone(&EMPTY);
    }
    let db_ver = db.version();
    if let Some(cached) = asset.sprite_shapes_cache.get(db_ver, &asset.sprite) {
        return cached;
    }
    let mut parsed: Vec<Vec<Vec2>> = Vec::new();
    let (base, sub) = match split_sub_ref(&asset.sprite) {
        Some((g, s)) => (g, Some(s)),
        None => (asset.sprite.as_str(), None),
    };
    let path = db.path_from_ref(base);
    if !path.is_empty() {
        let meta = db.sprite_meta(&path);
        if let Some(sub_name) = sub {
            let reg = meta
                .sprites
                .iter()
                .find(|s| s.name == sub_name)
                .or_else(|| sub_name.parse::<usize>().ok().and_then(|i| meta.sprites.get(i)));
            if let Some(reg) = reg
                && !reg.physics_shape.is_empty()
            {
                let rw = reg.rect[2].max(1.0);
                let rh = reg.rect[3].max(1.0);
                parsed = reg
                    .physics_shape
                    .iter()
                    .filter(|ring| ring.len() >= 3)
                    .map(|ring| ring.iter().map(|&[x, y]| Vec2::new(x / rw, y / rh)).collect())
                    .collect();
            }
        } else if !meta.physics_shape.is_empty() {
            // Single-sprite shape: if points already lie in [0..1], treat as normalized; otherwise normalize by max extent.
            let max_coord =
                meta.physics_shape.iter().flat_map(|r| r.iter()).fold(0.0f32, |m, &[x, y]| m.max(x.abs()).max(y.abs()));
            let scale = if max_coord > 1.001 { 1.0 / max_coord } else { 1.0 };
            parsed = meta
                .physics_shape
                .iter()
                .filter(|ring| ring.len() >= 3)
                .map(|ring| ring.iter().map(|&[x, y]| Vec2::new(x * scale, y * scale)).collect())
                .collect();
        }
    }
    let arc: Arc<[Vec<Vec2>]> = Arc::from(parsed);
    asset.sprite_shapes_cache.set(db_ver, &asset.sprite, Arc::clone(&arc));
    arc
}

/// Applies tile cell flags (flip X, flip Y, CCW 90° rotations) to a normalized `[0..1, 0..1]` polygon around `(0.5, 0.5)`.
fn transform_normalized_poly(poly: &[Vec2], flags: u8) -> Vec<Vec2> {
    let fx = flags & TILE_FLIP_X != 0;
    let fy = flags & TILE_FLIP_Y != 0;
    let rot = flags & TILE_ROT_MASK;
    let mut out: Vec<Vec2> = poly
        .iter()
        .map(|&p| {
            let mut x = if fx { 1.0 - p.x } else { p.x } - 0.5;
            let mut y = if fy { 1.0 - p.y } else { p.y } - 0.5;
            for _ in 0..rot {
                (x, y) = (-y, x);
            }
            Vec2::new(x + 0.5, y + 0.5)
        })
        .collect();
    if fx ^ fy {
        out.reverse();
    }
    out
}

/// Maps a normalized `[0..1, 0..1]` polygon into local tilemap space for cell `(cx, cy)` on `g`.
fn map_poly_to_cell(g: &Grid, cx: i32, cy: i32, norm: &[Vec2]) -> Vec<Vec2> {
    if g.cell_layout == GridLayout::Rectangle as i32 {
        let ox = cx as f32 * (g.cell_size.x + g.cell_gap.x);
        let oy = cy as f32 * (g.cell_size.y + g.cell_gap.y);
        return norm.iter().map(|&p| Vec2::new(ox + p.x * g.cell_size.x, oy + p.y * g.cell_size.y)).collect();
    }
    let shape = g.cell_shape(cx, cy);
    let (mut min_x, mut min_y, mut max_x, mut max_y) =
        (f32::INFINITY, f32::INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY);
    for p in &shape {
        min_x = min_x.min(p.x);
        min_y = min_y.min(p.y);
        max_x = max_x.max(p.x);
        max_y = max_y.max(p.y);
    }
    let (w, h) = (max_x - min_x, max_y - min_y);
    norm.iter().map(|&p| Vec2::new(min_x + p.x * w, min_y + p.y * h)).collect()
}

/// Per-chunk cached collider shapes for incremental dirty-chunk updates.
#[derive(Default)]
struct ChunkCollider {
    /// Custom polygons (emitted in `(y, x)` order) and non-merged cell shapes (for hex/iso/gapped grids).
    polys: Vec<Vec<Vec2>>,
    /// Greedy-merged integer cell rectangles `(x0, y0, x1, y1)` inclusive (when `merge == true`).
    rects: Vec<(i32, i32, i32, i32)>,
}

struct ColliderCache {
    revision: u64,
    generation: u64,
    grid_key: [u32; 5],
    chunks: FastMap<i64, ChunkCollider>,
}

fn grid_key(g: &Grid) -> [u32; 5] {
    [
        g.cell_size.x.to_bits(),
        g.cell_size.y.to_bits(),
        g.cell_gap.x.to_bits(),
        g.cell_gap.y.to_bits(),
        g.cell_layout as u32,
    ]
}

fn build_chunk_collider(
    db: &AssetDatabase,
    g: &Grid,
    merge: bool,
    resolved: &FastMap<i64, Resolved>,
    chunk_key: i64,
) -> ChunkCollider {
    let bx = tile_key_x(chunk_key) * TILEMAP_CHUNK_SIZE;
    let by = tile_key_y(chunk_key) * TILEMAP_CHUNK_SIZE;
    let mut out = ChunkCollider::default();
    let mut full_cells: FastSet<i64> = FastSet::default();
    let mut full_keys: Vec<i64> = Vec::new();
    for dy in 0..TILEMAP_CHUNK_SIZE {
        let y = by + dy;
        for dx in 0..TILEMAP_CHUNK_SIZE {
            let x = bx + dx;
            let k = tile_key(x, y);
            let Some(r) = resolved.get(&k) else { continue };
            if r.collider == TileCollider::None as i32 {
                continue;
            }
            if r.collider == TileCollider::Sprite as i32 {
                let shapes = custom_tile_shapes(db, &r.asset);
                if !shapes.is_empty() {
                    for poly in shapes.iter() {
                        let transformed = transform_normalized_poly(poly, r.flags);
                        out.polys.push(map_poly_to_cell(g, x, y, &transformed));
                    }
                    continue;
                }
            }
            if merge {
                full_cells.insert(k);
                full_keys.push(k);
            } else {
                out.polys.push(g.cell_shape(x, y));
            }
        }
    }
    if merge && !full_keys.is_empty() {
        let mut used: FastSet<i64> = FastSet::default();
        for k in full_keys {
            if used.contains(&k) {
                continue;
            }
            let (x0, y0) = (tile_key_x(k), tile_key_y(k));
            let (mut x1, mut y1) = (x0, y0);
            let free = |used: &FastSet<i64>, x: i32, y: i32| {
                let q = tile_key(x, y);
                full_cells.contains(&q) && !used.contains(&q)
            };
            while free(&used, x1 + 1, y0) {
                x1 += 1;
            }
            while (x0..=x1).all(|x| free(&used, x, y1 + 1)) {
                y1 += 1;
            }
            for y in y0..=y1 {
                for x in x0..=x1 {
                    used.insert(tile_key(x, y));
                }
            }
            out.rects.push((x0, y0, x1, y1));
        }
    }
    out
}

/// Merges adjacent chunk-local rectangles across chunk borders (horizontally then vertically) so large flat
/// floors/walls produce minimal collider rectangles identical to a full-map merge.
fn merge_and_emit_rects(g: &Grid, mut rects: Vec<(i32, i32, i32, i32)>, out: &mut Vec<Vec<Vec2>>) {
    if rects.is_empty() {
        return;
    }
    // Horizontal pass: group by (y0, y1) and merge contiguous x intervals.
    rects.sort_unstable_by_key(|&(x0, y0, _, y1)| (y0, y1, x0));
    let mut horiz: Vec<(i32, i32, i32, i32)> = Vec::with_capacity(rects.len());
    for r in rects {
        if let Some(last) = horiz.last_mut()
            && last.1 == r.1
            && last.3 == r.3
            && last.2 + 1 == r.0
        {
            last.2 = r.2;
        } else {
            horiz.push(r);
        }
    }
    // Vertical pass: group by (x0, x1) and merge contiguous y intervals.
    horiz.sort_unstable_by_key(|&(x0, y0, x1, _)| (x0, x1, y0));
    let mut merged: Vec<(i32, i32, i32, i32)> = Vec::with_capacity(horiz.len());
    for r in horiz {
        if let Some(last) = merged.last_mut()
            && last.0 == r.0
            && last.2 == r.2
            && last.3 + 1 == r.1
        {
            last.3 = r.3;
        } else {
            merged.push(r);
        }
    }
    merged.sort_unstable_by_key(|&(x0, y0, _, _)| (y0, x0));
    let (px, py) = (g.cell_size.x, g.cell_size.y);
    for (x0, y0, x1, y1) in merged {
        let (fx0, fy0, fx1, fy1) = (x0 as f32 * px, y0 as f32 * py, (x1 + 1) as f32 * px, (y1 + 1) as f32 * py);
        out.push(vec![Vec2::new(fx0, fy0), Vec2::new(fx1, fy0), Vec2::new(fx1, fy1), Vec2::new(fx0, fy1)]);
    }
}

fn assemble_polygons_from_chunks(g: &Grid, chunks: &FastMap<i64, ChunkCollider>) -> Vec<Vec<Vec2>> {
    let mut chunk_keys: Vec<i64> = chunks.keys().copied().collect();
    chunk_keys.sort_unstable_by_key(|&ck| (tile_key_y(ck), tile_key_x(ck)));
    let mut out = Vec::new();
    let mut rects = Vec::new();
    for ck in chunk_keys {
        if let Some(ch) = chunks.get(&ck) {
            out.extend(ch.polys.iter().cloned());
            rects.extend_from_slice(&ch.rects);
        }
    }
    merge_and_emit_rects(g, rects, &mut out);
    out
}

/// Builds collider polygons from a `Grid`, tile ref table, and cell list (for `Send + Sync` callers like `RenderWorld`).
pub fn build_polygons_from_cells(
    db: &AssetDatabase,
    g: &Grid,
    tile_refs: &[String],
    cells: &[(i64, zengine_scene::components::TileCell)],
) -> Vec<Vec<Vec2>> {
    let mut tm = Tilemap::default();
    for (k, cell) in cells {
        if let Some(r) = tile_refs.get(cell.tile as usize) {
            tm.set_tile(tile_key_x(*k), tile_key_y(*k), r, cell.flags);
        }
    }
    build_polygons_for_tilemap(db, g, &mut tm)
}

/// Builds collider polygons directly from a `Grid` and `Tilemap` (usable in both edit mode and play mode,
/// and shared with `ShadowCaster2D` and 2D NavMesh baking).
pub fn build_polygons_for_tilemap(db: &AssetDatabase, g: &Grid, tm: &mut Tilemap) -> Vec<Vec<Vec2>> {
    let mut out = Vec::new();
    let mut full_cells: FastSet<i64> = FastSet::default();
    let mut custom_cells: Vec<(i64, ShapeList, u8)> = Vec::new();

    let resolved = resolved_cells(db, tm);
    for (&k, r) in resolved {
        if r.collider == TileCollider::None as i32 {
            continue;
        }
        if r.collider == TileCollider::Sprite as i32 {
            let shapes = custom_tile_shapes(db, &r.asset);
            if !shapes.is_empty() {
                custom_cells.push((k, shapes, r.flags));
                continue;
            }
        }
        full_cells.insert(k);
    }

    // Emit custom physics polygons in deterministic bottom-to-top, left-to-right order.
    custom_cells.sort_by_key(|(k, _, _)| (tile_key_y(*k), tile_key_x(*k)));
    for (k, shapes, flags) in custom_cells {
        let (cx, cy) = (tile_key_x(k), tile_key_y(k));
        for poly in shapes.iter() {
            let transformed = transform_normalized_poly(poly, flags);
            out.push(map_poly_to_cell(g, cx, cy, &transformed));
        }
    }

    if full_cells.is_empty() {
        return out;
    }
    let merge = g.cell_layout == GridLayout::Rectangle as i32 && g.cell_gap.x == 0.0 && g.cell_gap.y == 0.0;
    let mut keys: Vec<i64> = full_cells.iter().copied().collect();
    // Rows bottom to top, cells left to right (a stable order for both paths).
    keys.sort_by_key(|&k| (tile_key_y(k), tile_key_x(k)));
    if !merge {
        out.extend(keys.into_iter().map(|k| g.cell_shape(tile_key_x(k), tile_key_y(k))));
        return out;
    }
    // Greedy rectangles: extend right, then up while the whole row is solid and unused.
    let mut used: FastSet<i64> = FastSet::default();
    let (px, py) = (g.cell_size.x, g.cell_size.y);
    for k in keys {
        if used.contains(&k) {
            continue;
        }
        let (x0, y0) = (tile_key_x(k), tile_key_y(k));
        let (mut x1, mut y1) = (x0, y0);
        let free = |used: &FastSet<i64>, x: i32, y: i32| {
            let q = tile_key(x, y);
            full_cells.contains(&q) && !used.contains(&q)
        };
        while free(&used, x1 + 1, y0) {
            x1 += 1;
        }
        while (x0..=x1).all(|x| free(&used, x, y1 + 1)) {
            y1 += 1;
        }
        for y in y0..=y1 {
            for x in x0..=x1 {
                used.insert(tile_key(x, y));
            }
        }
        let (fx0, fy0, fx1, fy1) = (x0 as f32 * px, y0 as f32 * py, (x1 + 1) as f32 * px, (y1 + 1) as f32 * py);
        out.push(vec![Vec2::new(fx0, fy0), Vec2::new(fx1, fy0), Vec2::new(fx1, fy1), Vec2::new(fx0, fy1)]);
    }
    out
}

/// Collider polygons of the Tilemap on `go`, in its local XY plane (cells live in the tilemap object's own space;
/// the Grid only supplies the layout).
pub fn build_polygons(db: &AssetDatabase, scene: &mut Scene, go: ObjectId) -> Vec<Vec<Vec2>> {
    let Some(g) = grid_of(scene, go).and_then(|g| scene.get_as::<Grid>(g)).cloned() else { return Vec::new() };
    let Some(tm) = scene.get_component_mut::<Tilemap>(go) else { return Vec::new() };
    build_polygons_for_tilemap(db, &g, tm)
}

/// FNV-1a hash of the collider shape inputs (decoupled from global `AssetDatabase::version()`), formatted into a
/// stack buffer with zero heap allocations.
fn shape_key_hex(scene: &Scene, go: ObjectId) -> [u8; 16] {
    let mut h: u64 = 0xcbf29ce484222325;
    let mut mix = |v: u64| {
        h ^= v;
        h = h.wrapping_mul(0x100000001b3);
    };
    if let (Some(tm), Some(g)) =
        (scene.get_component::<Tilemap>(go), grid_of(scene, go).and_then(|g| scene.get_as::<Grid>(g)))
    {
        mix(1);
        mix(tm.revision());
        mix(library::generation());
        mix(g.cell_size.x.to_bits() as u64);
        mix(g.cell_size.y.to_bits() as u64);
        mix(g.cell_gap.x.to_bits() as u64);
        mix(g.cell_gap.y.to_bits() as u64);
        mix(g.cell_layout as u64);
    } else {
        mix(0);
    }
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = [0u8; 16];
    for (i, b) in out.iter_mut().enumerate() {
        *b = HEX[((h >> (60 - i * 4)) & 0xf) as usize];
    }
    out
}

/// Refreshes the shapes of every TilemapCollider2D whose tilemap changed, updating only dirty chunks when possible.
/// Call before each 2D physics step (the physics world rebuilds a collider when its shape key changes).
pub fn update_tilemap_colliders(db: &AssetDatabase, scene: &mut Scene) {
    let count = scene.view::<TilemapCollider2D>().len();
    if count == 0 {
        return;
    }
    let mut dirty: Vec<(ObjectId, ObjectId, [u8; 16])> = Vec::new();
    for e in scene.entries::<TilemapCollider2D>() {
        let hex = shape_key_hex(scene, e.owner);
        if e.data.shape_key.as_bytes() != hex {
            dirty.push((e.id, e.owner, hex));
        }
    }
    for (id, go, hex) in dirty {
        let Some(g) = grid_of(scene, go).and_then(|gid| scene.get_as::<Grid>(gid)).cloned() else {
            if let Some(c) = scene.get_as_mut::<TilemapCollider2D>(id) {
                c.polygons.clear();
                c.collider_cache = None;
                c.shape_key = std::str::from_utf8(&hex).unwrap_or("").to_owned();
            }
            continue;
        };
        let mut cache_box = scene.get_as_mut::<TilemapCollider2D>(id).and_then(|c| c.collider_cache.take());
        let gkey = grid_key(&g);
        let lib_gen = library::generation();
        let merge = g.cell_layout == GridLayout::Rectangle as i32 && g.cell_gap.x == 0.0 && g.cell_gap.y == 0.0;
        let polygons = if let Some(tm) = scene.get_component_mut::<Tilemap>(go) {
            let revision = tm.revision();
            let full_rev = tm.full_rebuild_rev();
            let dirty_chunks: Vec<i64> = match cache_box.as_ref().and_then(|b| b.downcast_ref::<ColliderCache>()) {
                Some(cc) if cc.generation == lib_gen && cc.grid_key == gkey && full_rev <= cc.revision => {
                    tm.chunk_revs().iter().filter(|&(_, &r)| r > cc.revision).map(|(&ck, _)| ck).collect()
                }
                _ => Vec::new(),
            };
            let can_patch = cache_box
                .as_ref()
                .and_then(|b| b.downcast_ref::<ColliderCache>())
                .is_some_and(|cc| cc.generation == lib_gen && cc.grid_key == gkey && full_rev <= cc.revision);
            let resolved = resolved_cells(db, tm);
            if can_patch {
                if let Some(cc) = cache_box.as_mut().and_then(|b| b.downcast_mut::<ColliderCache>()) {
                    for ck in dirty_chunks {
                        let ch = build_chunk_collider(db, &g, merge, resolved, ck);
                        if ch.polys.is_empty() && ch.rects.is_empty() {
                            cc.chunks.remove(&ck);
                        } else {
                            cc.chunks.insert(ck, ch);
                        }
                    }
                    cc.revision = revision;
                    assemble_polygons_from_chunks(&g, &cc.chunks)
                } else {
                    Vec::new()
                }
            } else {
                // Full chunked build populating the cache for subsequent incremental edits.
                let mut active_chunks: FastSet<i64> = FastSet::default();
                for &k in resolved.keys() {
                    active_chunks.insert(tile_key(
                        tile_key_x(k).div_euclid(TILEMAP_CHUNK_SIZE),
                        tile_key_y(k).div_euclid(TILEMAP_CHUNK_SIZE),
                    ));
                }
                let mut chunks: FastMap<i64, ChunkCollider> = FastMap::default();
                for ck in active_chunks {
                    let ch = build_chunk_collider(db, &g, merge, resolved, ck);
                    if !ch.polys.is_empty() || !ch.rects.is_empty() {
                        chunks.insert(ck, ch);
                    }
                }
                let polys = assemble_polygons_from_chunks(&g, &chunks);
                cache_box = Some(Box::new(ColliderCache { revision, generation: lib_gen, grid_key: gkey, chunks }));
                polys
            }
        } else {
            cache_box = None;
            Vec::new()
        };
        if let Some(c) = scene.get_as_mut::<TilemapCollider2D>(id) {
            c.polygons = polygons;
            c.collider_cache = cache_box;
            c.shape_key = std::str::from_utf8(&hex).unwrap_or("").to_owned();
        }
    }
}
