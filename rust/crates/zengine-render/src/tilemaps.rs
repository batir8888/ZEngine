//! Tilemap quads for the sprite pass (C++ `Renderer::AppendTilemap` and the tilemap path of the sprite pass).
//!
//! Rectangle tilemaps keep their quads between frames in 16x16-cell chunks per TilemapRenderer (rebuilt when the
//! tilemap, its transform or the tile assets change; chunks with animated tiles every frame); chunks outside the
//! view are skipped. Other layouts emit every cell each frame, sorted back (top) to front; isometric tiles keep the
//! sprite's aspect, standing on the cell's bottom corner.

use std::collections::HashMap;
use std::sync::{Arc, OnceLock};
use std::time::Instant;

use zengine_assets::{AssetDatabase, Texture};
use zengine_core::ObjectId;
use zengine_math::{Aabb, Color, Frustum, Mat4, Vec3};
use zengine_scene::Scene;
use zengine_scene::components::{
    Grid, GridLayout, TILE_FLIP_X, TILE_FLIP_Y, TILE_ROT_MASK, Tilemap, TilemapRenderer, grid_of, tile_key, tile_key_x,
    tile_key_y,
};
use zengine_tilemap::{Resolved, cached_cells, frame_at, library, resolved_cells};

use crate::cb::{self, SpriteVertex};

/// A run of sprite-pass vertices: (texture, point filter, vertex count).
pub(crate) type SpriteBatch = (Option<Arc<Texture>>, bool, u32);

const CHUNK: i32 = 16;
/// Caches of tilemaps not drawn for this many rendered views are dropped.
const KEEP_FRAMES: u64 = 600;

#[derive(Default)]
struct TileChunk {
    bounds: Aabb,
    /// Cell keys (sorted) with the cell tint.
    cells: Vec<(i64, Color)>,
    verts: Vec<SpriteVertex>,
    batches: Vec<SpriteBatch>,
    animated: bool,
}

#[derive(Default)]
struct TilemapCache {
    /// Tilemap component id.
    map: ObjectId,
    revision: u64,
    tiles: u64,
    assets: u64,
    last_frame: u64,
    /// Transform, colour, anchor, cell size / gap, filter.
    key: [f32; 24],
    chunks: Vec<TileChunk>,
}

/// Chunk caches of rectangle tilemaps, per TilemapRenderer component.
#[derive(Default)]
pub(crate) struct TilemapCaches {
    caches: HashMap<ObjectId, TilemapCache>,
    frame: u64,
}

impl TilemapCaches {
    /// Called once per rendered view: drops the caches of tilemaps that are gone.
    pub fn begin_frame(&mut self) {
        self.frame += 1;
        let frame = self.frame;
        self.caches.retain(|_, c| frame - c.last_frame <= KEEP_FRAMES);
    }
}

/// Seconds since the first call (monotonic): the clock of animated tiles.
pub(crate) fn now() -> f32 {
    static T0: OnceLock<Instant> = OnceLock::new();
    T0.get_or_init(Instant::now).elapsed().as_secs_f32()
}

fn push_batch(batches: &mut Vec<SpriteBatch>, tex: &Option<Arc<Texture>>, point: bool, count: u32) {
    match batches.last_mut() {
        Some(b) if b.1 == point && b.0.as_ref().map(Arc::as_ptr) == tex.as_ref().map(Arc::as_ptr) => b.2 += count,
        _ => batches.push((tex.clone(), point, count)),
    }
}

/// What every cell of one tilemap shares.
struct MapView<'a> {
    world: Mat4,
    grid: &'a Grid,
    color: Color,
    anchor: Vec3,
    /// The tilemap's animation frame rate.
    rate: f32,
    point: bool,
    iso: bool,
    now: f32,
}

/// Appends the quad of one cell. Returns whether the cell is animated.
#[allow(clippy::too_many_arguments)]
fn emit_cell(
    m: &MapView<'_>,
    db: &mut AssetDatabase,
    r: &Resolved,
    tint: Color,
    k: i64,
    verts: &mut Vec<SpriteVertex>,
    batches: &mut Vec<SpriteBatch>,
    bounds: Option<&mut Aabb>,
) -> bool {
    let (cx, cy) = (tile_key_x(k), tile_key_y(k));
    let ta = &*r.asset;
    let tex = if ta.sprite.is_empty() { None } else { db.load_texture(&ta.sprite) };
    let (cols, rows) = (ta.columns.max(1), ta.rows.max(1));
    let frame = frame_at(r, m.now, m.rate).clamp(0, cols * rows - 1);
    let mut u0 = (frame % cols) as f32 / cols as f32;
    let mut u1 = u0 + 1.0 / cols as f32;
    let mut v0 = (frame / cols) as f32 / rows as f32;
    let mut v1 = v0 + 1.0 / rows as f32;
    if let Some(t) = &tex {
        // Keep filtering from bleeding into the neighbouring cells of a sheet.
        let (iu, iv) = (0.5 / t.width as f32, 0.5 / t.height as f32);
        u0 += iu;
        u1 -= iu;
        v0 += iv;
        v1 -= iv;
    }
    let c = m.grid.cell_center_local(cx, cy);
    let (csx, csy) = (m.grid.cell_size.x, m.grid.cell_size.y);
    let (w, mut h) = (csx, csy);
    let ox = (m.anchor.x - 0.5) * csx;
    let mut oy = (m.anchor.y - 0.5) * csy;
    if m.iso
        && let Some(t) = &tex
    {
        // Isometric tiles keep the sprite's aspect, standing on the cell's bottom corner.
        let aspect = (t.height as f32 / rows as f32) / (t.width as f32 / cols as f32).max(1.0);
        h = w * aspect;
        oy += (h - csy) * 0.5;
    }
    // Corners (top-left, top-right, bottom-right, bottom-left) with flips and 90-degree rotations.
    let mut uv = [[u0, v0], [u1, v0], [u1, v1], [u0, v1]];
    if r.flags & TILE_FLIP_X != 0 {
        uv.swap(0, 1);
        uv.swap(2, 3);
    }
    if r.flags & TILE_FLIP_Y != 0 {
        uv.swap(0, 3);
        uv.swap(1, 2);
    }
    uv.rotate_left((r.flags & TILE_ROT_MASK) as usize); // rotate the image counter-clockwise
    let (x, y) = (c.x + ox, c.y + oy);
    let q = [
        m.world.transform_point(Vec3::new(x - w * 0.5, y + h * 0.5, c.z)),
        m.world.transform_point(Vec3::new(x + w * 0.5, y + h * 0.5, c.z)),
        m.world.transform_point(Vec3::new(x + w * 0.5, y - h * 0.5, c.z)),
        m.world.transform_point(Vec3::new(x - w * 0.5, y - h * 0.5, c.z)),
    ];
    if let Some(b) = bounds {
        b.encapsulate_points(q);
    }
    let col = Color::rgba(
        ta.color.r * m.color.r * tint.r,
        ta.color.g * m.color.g * tint.g,
        ta.color.b * m.color.b * tint.b,
        ta.color.a * m.color.a * tint.a,
    );
    let rgb = [cb::gamma_to_linear(col.r), cb::gamma_to_linear(col.g), cb::gamma_to_linear(col.b)];
    for i in [0, 1, 2, 0, 2, 3] {
        verts.push(SpriteVertex { pos: [q[i].x, q[i].y, q[i].z], uv: uv[i], color: [rgb[0], rgb[1], rgb[2], col.a] });
    }
    push_batch(batches, &tex, m.point, 6);
    r.frames().len() > 1
}

fn rebuild_chunk(m: &MapView<'_>, db: &mut AssetDatabase, resolved: &HashMap<i64, Resolved>, ch: &mut TileChunk) {
    ch.verts.clear();
    ch.batches.clear();
    ch.bounds = Aabb::default();
    ch.animated = false;
    for &(k, tint) in &ch.cells {
        if let Some(r) = resolved.get(&k) {
            ch.animated |= emit_cell(m, db, r, tint, k, &mut ch.verts, &mut ch.batches, Some(&mut ch.bounds));
        }
    }
}

/// Brings the resolved cells of every drawn tilemap up to date (and notices changed tile files): the renderer's world
/// update, before views read them through [`append_tilemap`] with `&Scene`.
pub(crate) fn resolve_tilemaps(db: &AssetDatabase, scene: &mut Scene) {
    for i in 0..scene.view::<TilemapRenderer>().len() {
        let tr = scene.view::<TilemapRenderer>()[i];
        let Some(map_id) = scene.component_owner(tr).and_then(|go| scene.find_component::<Tilemap>(go)) else {
            continue;
        };
        if let Some(map) = scene.get_as_mut::<Tilemap>(map_id) {
            resolved_cells(db, map);
        }
    }
}

/// Appends the quads of the tilemap drawn by TilemapRenderer `tr` (component id) to the sprite pass; its cells were
/// resolved by [`resolve_tilemaps`].
#[allow(clippy::too_many_arguments)]
pub(crate) fn append_tilemap(
    caches: &mut TilemapCaches,
    db: &mut AssetDatabase,
    scene: &Scene,
    tr: ObjectId,
    now: f32,
    frustum: &Frustum,
    verts: &mut Vec<SpriteVertex>,
    batches: &mut Vec<SpriteBatch>,
) {
    let Some(go) = scene.component_owner(tr) else { return };
    let Some(point) = scene.get_as::<TilemapRenderer>(tr).map(|t| t.point_filter) else { return };
    let Some(map_id) = scene.find_component::<Tilemap>(go) else { return };
    let Some(grid) = grid_of(scene, go).and_then(|g| scene.get_as::<Grid>(g)).cloned() else { return };
    let world = scene.local_to_world(go); // cells live in the tilemap's own space
    let Some(map) = scene.get_as::<Tilemap>(map_id) else { return };
    let Some(resolved) = cached_cells(map) else { return };
    let rectangle = grid.cell_layout == GridLayout::Rectangle as i32;
    let m = MapView {
        world,
        grid: &grid,
        color: map.color,
        anchor: map.tile_anchor,
        rate: map.animation_frame_rate,
        point,
        iso: grid.cell_layout == GridLayout::Isometric as i32,
        now,
    };

    if !rectangle {
        let mut cells: Vec<(i64, Color, f32)> = map
            .cells()
            .iter()
            .map(|(&k, c)| (k, c.color, grid.cell_center_local(tile_key_x(k), tile_key_y(k)).y))
            .collect();
        // Back (top) to front; the key keeps ties in a stable order.
        cells.sort_by(|a, b| b.2.total_cmp(&a.2).then(a.0.cmp(&b.0)));
        for (k, tint, _) in cells {
            if let Some(r) = resolved.get(&k) {
                emit_cell(&m, db, r, tint, k, verts, batches, None);
            }
        }
        return;
    }

    let cache = caches.caches.entry(tr).or_default();
    cache.last_frame = caches.frame;
    let mut key = [0.0f32; 24];
    for (i, row) in world.m.iter().enumerate() {
        key[i * 4..i * 4 + 4].copy_from_slice(row);
    }
    let (c, a) = (map.color, map.tile_anchor);
    key[16..20].copy_from_slice(&[c.r, c.g, c.b, c.a]);
    key[20] = a.x * 7.0 + a.y;
    key[21] = grid.cell_size.x * 7.0 + grid.cell_size.y;
    key[22] = grid.cell_gap.x * 7.0 + grid.cell_gap.y;
    key[23] = if point { 1.0 } else { 0.0 };
    let (revision, tiles, assets) = (map.revision(), library::generation(), db.version());
    let stale = cache.map != map_id
        || cache.revision != revision
        || cache.tiles != tiles
        || cache.assets != assets
        || cache.key != key;
    if stale {
        cache.map = map_id;
        cache.revision = revision;
        cache.tiles = tiles;
        cache.assets = assets;
        cache.key = key;
        cache.chunks.clear();
        let mut index: HashMap<i64, usize> = HashMap::new();
        for (&k, cell) in map.cells() {
            let ck = tile_key(tile_key_x(k).div_euclid(CHUNK), tile_key_y(k).div_euclid(CHUNK));
            let i = *index.entry(ck).or_insert_with(|| {
                cache.chunks.push(TileChunk::default());
                cache.chunks.len() - 1
            });
            cache.chunks[i].cells.push((k, cell.color));
        }
    }
    for ch in &mut cache.chunks {
        if stale {
            ch.cells.sort_by_key(|c| c.0); // stable order between rebuilds
            rebuild_chunk(&m, db, resolved, ch);
        }
    }
    for ch in &mut cache.chunks {
        if ch.bounds.is_valid() && !frustum.intersects_aabb(&ch.bounds) {
            continue;
        }
        if ch.animated && !stale {
            rebuild_chunk(&m, db, resolved, ch);
        }
        verts.extend_from_slice(&ch.verts);
        for (tex, point, count) in &ch.batches {
            push_batch(batches, tex, *point, *count);
        }
    }
}
