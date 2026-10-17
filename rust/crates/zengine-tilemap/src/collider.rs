//! TilemapCollider2D shapes: merged rectangles for rectangle grids, one polygon per cell otherwise.

use std::collections::HashSet;

use zengine_assets::AssetDatabase;
use zengine_core::ObjectId;
use zengine_math::Vec2;
use zengine_scene::Scene;
use zengine_scene::components::{
    Grid, GridLayout, Tilemap, TilemapCollider2D, grid_of, tile_key, tile_key_x, tile_key_y,
};

use crate::asset::TileCollider;
use crate::library;
use crate::resolve::resolved_cells;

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

/// Collider polygons of the Tilemap on `go`, in its local XY plane (cells live in the tilemap object's own space;
/// the Grid only supplies the layout).
pub fn build_polygons(db: &AssetDatabase, scene: &mut Scene, go: ObjectId) -> Vec<Vec<Vec2>> {
    let mut out = Vec::new();
    let Some(g) = grid_of(scene, go).and_then(|g| scene.get_as::<Grid>(g)).cloned() else { return out };
    let Some(tm) = scene.get_component_mut::<Tilemap>(go) else { return out };
    let solid: HashSet<i64> = resolved_cells(db, tm)
        .iter()
        .filter(|(_, r)| r.collider != TileCollider::None as i32)
        .map(|(k, _)| *k)
        .collect();
    let merge = g.cell_layout == GridLayout::Rectangle as i32 && g.cell_gap.x == 0.0 && g.cell_gap.y == 0.0;
    let mut keys: Vec<i64> = solid.iter().copied().collect();
    // Rows bottom to top, cells left to right (a stable order for both paths).
    keys.sort_by_key(|&k| (tile_key_y(k), tile_key_x(k)));
    if !merge {
        for k in keys {
            out.push(g.cell_shape(tile_key_x(k), tile_key_y(k)));
        }
        return out;
    }
    // Greedy rectangles: extend right, then up while the whole row is solid and unused.
    let mut used = HashSet::new();
    let (px, py) = (g.cell_size.x, g.cell_size.y);
    for k in keys {
        if used.contains(&k) {
            continue;
        }
        let (x0, y0) = (tile_key_x(k), tile_key_y(k));
        let (mut x1, mut y1) = (x0, y0);
        let free = |used: &HashSet<i64>, x: i32, y: i32| {
            let q = tile_key(x, y);
            solid.contains(&q) && !used.contains(&q)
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

/// Refreshes the shapes of every TilemapCollider2D whose tilemap changed. Call before each 2D physics step (the
/// physics world rebuilds a collider when its shape key changes).
pub fn update_tilemap_colliders(db: &AssetDatabase, scene: &mut Scene) {
    let ids: Vec<ObjectId> = scene.view::<TilemapCollider2D>().to_vec();
    for id in ids {
        let Some(go) = scene.component_owner(id) else { continue };
        let key = shape_key(scene, go);
        if scene.get_as::<TilemapCollider2D>(id).is_some_and(|c| c.shape_key == key) {
            continue;
        }
        let polygons = build_polygons(db, scene, go);
        if let Some(c) = scene.get_as_mut::<TilemapCollider2D>(id) {
            c.polygons = polygons;
            c.shape_key = key;
        }
    }
}
