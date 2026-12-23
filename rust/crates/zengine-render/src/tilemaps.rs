//! Tilemap quads for the sprite pass: local-space chunk caches for Rectangle, Isometric and Hexagon layouts
//! (backlog G-15.4).
//!
//! Chunks are built in local space (moving/rotating the Tilemap updates only `ObjectCb.model` in the shader),
//! updated incrementally per dirty chunk on cell edits, and animated tiles patch only their own 6 UV vertices in
//! place without rebuilding the chunk. Each chunk carries a monotonic `version` so backends can keep retained GPU
//! vertex buffers with zero per-frame copies or uploads on static frames.

use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::sync::{Arc, OnceLock};
use std::time::Instant;

use zengine_assets::{AssetDatabase, Texture};
use zengine_core::{FastMap, FastSet, ObjectId};
use zengine_math::{Aabb, Color, Frustum, Mat4, Vec3};
use zengine_scene::Scene;
use zengine_scene::components::{
    Grid, GridLayout, TILE_FLIP_X, TILE_FLIP_Y, TILE_ROT_MASK, Tilemap, TilemapRenderer, tile_key, tile_key_x,
    tile_key_y,
};
use zengine_tilemap::{Resolved, frame_at, library, resolved_cells};

use crate::cb::{self, SpriteLitVertex, SpriteVertex};
use crate::renderer::world::WorldTilemap;

/// A run of sprite-pass vertices: (texture, point filter, vertex count).
pub(crate) type SpriteBatch = (Option<Arc<Texture>>, bool, u32);

const CHUNK: i32 = 16;
/// Caches of tilemaps not drawn for this many rendered views are dropped.
const KEEP_FRAMES: u64 = 600;

/// One animated cell inside a cached [`TileChunk`]: patches only its own 6 vertices' UVs when its frame ticks.
struct AnimatedCell {
    vert_offset: usize,
    resolved: Resolved,
    tex_dims: Option<(u32, u32)>,
    last_frame: i32,
}

#[derive(Default)]
struct TileChunk {
    local_bounds: Aabb,
    cells_hash: u64,
    /// Sorted cells `(tile_key, tint, sort_y)`.
    cells: Vec<(i64, Color, f32)>,
    /// Local-space vertices (transformed in the shader via `ObjectCb.model`).
    verts: Vec<SpriteVertex>,
    /// Lazily populated local-space lit vertices (`axis = [1, 0, 1, 1]`, rotated by `ObjectCb.model`).
    lit_verts: Vec<SpriteLitVertex>,
    lit_synced_version: u64,
    batches: Vec<SpriteBatch>,
    animated: Vec<AnimatedCell>,
    /// Monotonic version bumped whenever `verts` changes (drives retained GPU vertex buffers).
    version: u64,
}

/// View of one visible cached tilemap chunk passed to the sprite/overlay collector.
pub(crate) struct VisibleTileChunk<'a> {
    pub chunk_key: i64,
    pub version: u64,
    pub verts: &'a [SpriteVertex],
    pub lit_verts: &'a [SpriteLitVertex],
    pub batches: &'a [SpriteBatch],
}

#[derive(Default)]
struct TilemapCache {
    /// Tilemap component id.
    map: ObjectId,
    revision: u64,
    tiles: u64,
    assets_epoch: u64,
    last_frame: u64,
    /// Local appearance key: color, anchor, cell size/gap, layout, filter (excludes `world` transform).
    appearance_key: [u32; 12],
    /// Per-tilemap texture lookup cache keyed by sprite ref, invalidated on `assets_epoch`.
    tex_cache: FastMap<String, Option<Arc<Texture>>>,
    chunks: FastMap<i64, TileChunk>,
    /// Deterministic back-to-front draw order of chunk keys.
    chunk_order: Vec<i64>,
    next_version: u64,
}

/// Chunk caches of tilemaps (all grid layouts), per TilemapRenderer component.
#[derive(Default)]
pub(crate) struct TilemapCaches {
    caches: FastMap<ObjectId, TilemapCache>,
    frame: u64,
}

impl TilemapCaches {
    /// Called once per rendered view: drops the caches of tilemaps that are gone.
    pub fn begin_frame(&mut self) {
        self.frame += 1;
        let frame = self.frame;
        self.caches.retain(|_, c| frame - c.last_frame <= KEEP_FRAMES);
    }

    pub fn frame(&self) -> u64 {
        self.frame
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

/// Computes the 4 corner UVs `[TL, TR, BR, BL]` for `frame` of `r` with flips and 90-degree rotations applied.
fn tile_uvs(r: &Resolved, tex_dims: Option<(u32, u32)>, frame: i32) -> [[f32; 2]; 4] {
    let ta = &*r.asset;
    let (cols, rows) = (ta.columns.max(1), ta.rows.max(1));
    let frame = frame.clamp(0, cols * rows - 1);
    let mut u0 = (frame % cols) as f32 / cols as f32;
    let mut u1 = u0 + 1.0 / cols as f32;
    let mut v0 = (frame / cols) as f32 / rows as f32;
    let mut v1 = v0 + 1.0 / rows as f32;
    if let Some((w, h)) = tex_dims {
        // Keep filtering from bleeding into the neighbouring cells of a sheet.
        let (iu, iv) = (0.5 / w.max(1) as f32, 0.5 / h.max(1) as f32);
        u0 += iu;
        u1 -= iu;
        v0 += iv;
        v1 -= iv;
    }
    let mut uv = [[u0, v0], [u1, v0], [u1, v1], [u0, v1]];
    if r.flags & TILE_FLIP_X != 0 {
        uv.swap(0, 1);
        uv.swap(2, 3);
    }
    if r.flags & TILE_FLIP_Y != 0 {
        uv.swap(0, 3);
        uv.swap(1, 2);
    }
    uv.rotate_left((r.flags & TILE_ROT_MASK) as usize);
    uv
}

/// Transforms a local AABB into a conservative world-space AABB for frustum culling.
fn world_aabb(local: &Aabb, world: &Mat4) -> Aabb {
    let (mn, mx) = (local.min, local.max);
    let corners = [
        world.transform_point(Vec3::new(mn.x, mn.y, mn.z)),
        world.transform_point(Vec3::new(mx.x, mn.y, mn.z)),
        world.transform_point(Vec3::new(mn.x, mx.y, mn.z)),
        world.transform_point(Vec3::new(mx.x, mx.y, mn.z)),
        world.transform_point(Vec3::new(mn.x, mn.y, mx.z)),
        world.transform_point(Vec3::new(mx.x, mn.y, mx.z)),
        world.transform_point(Vec3::new(mn.x, mx.y, mx.z)),
        world.transform_point(Vec3::new(mx.x, mx.y, mx.z)),
    ];
    Aabb::from_points(corners)
}

/// What every cell of one tilemap shares (local space).
struct MapView<'a> {
    grid: &'a Grid,
    color: Color,
    anchor: Vec3,
    /// The tilemap's animation frame rate.
    rate: f32,
    point: bool,
    iso: bool,
    now: f32,
}

fn load_tile_tex(
    tex_cache: &mut FastMap<String, Option<Arc<Texture>>>,
    db: &mut AssetDatabase,
    sprite: &str,
) -> Option<Arc<Texture>> {
    if sprite.is_empty() {
        return None;
    }
    if let Some(t) = tex_cache.get(sprite) {
        return t.clone();
    }
    let t = db.load_texture(sprite);
    tex_cache.insert(sprite.to_owned(), t.clone());
    t
}

/// Appends the local-space quad of one cell to `ch`.
fn emit_cell_local(
    m: &MapView<'_>,
    tex_cache: &mut FastMap<String, Option<Arc<Texture>>>,
    db: &mut AssetDatabase,
    r: &Resolved,
    tint: Color,
    k: i64,
    ch: &mut TileChunk,
) {
    let (cx, cy) = (tile_key_x(k), tile_key_y(k));
    let ta = &*r.asset;
    let tex = load_tile_tex(tex_cache, db, &ta.sprite);
    let tex_dims = tex.as_ref().map(|t| (t.width.max(1) as u32, t.height.max(1) as u32));
    let (cols, rows) = (ta.columns.max(1), ta.rows.max(1));
    let frame = frame_at(r, m.now, m.rate).clamp(0, cols * rows - 1);
    let uv = tile_uvs(r, tex_dims, frame);
    let c = m.grid.cell_center_local(cx, cy);
    let (csx, csy) = (m.grid.cell_size.x, m.grid.cell_size.y);
    let (w, mut h) = (csx, csy);
    let ox = (m.anchor.x - 0.5) * csx;
    let mut oy = (m.anchor.y - 0.5) * csy;
    if m.iso
        && let Some((tw, th)) = tex_dims
    {
        // Isometric tiles keep the sprite's aspect, standing on the cell's bottom corner.
        let aspect = (th as f32 / rows as f32) / (tw as f32 / cols as f32).max(1.0);
        h = w * aspect;
        oy += (h - csy) * 0.5;
    }
    let (x, y) = (c.x + ox, c.y + oy);
    let q = [
        Vec3::new(x - w * 0.5, y + h * 0.5, c.z),
        Vec3::new(x + w * 0.5, y + h * 0.5, c.z),
        Vec3::new(x + w * 0.5, y - h * 0.5, c.z),
        Vec3::new(x - w * 0.5, y - h * 0.5, c.z),
    ];
    ch.local_bounds.encapsulate_points(q);
    let col = Color::rgba(
        ta.color.r * m.color.r * tint.r,
        ta.color.g * m.color.g * tint.g,
        ta.color.b * m.color.b * tint.b,
        ta.color.a * m.color.a * tint.a,
    );
    let rgb = [cb::gamma_to_linear(col.r), cb::gamma_to_linear(col.g), cb::gamma_to_linear(col.b)];
    let vert_offset = ch.verts.len();
    for i in [0, 1, 2, 0, 2, 3] {
        ch.verts.push(SpriteVertex {
            pos: [q[i].x, q[i].y, q[i].z],
            uv: uv[i],
            color: [rgb[0], rgb[1], rgb[2], col.a],
        });
    }
    push_batch(&mut ch.batches, &tex, m.point, 6);
    if r.frames().len() > 1 {
        ch.animated.push(AnimatedCell { vert_offset, resolved: r.clone(), tex_dims, last_frame: frame });
    }
}

fn rebuild_chunk(
    m: &MapView<'_>,
    tex_cache: &mut FastMap<String, Option<Arc<Texture>>>,
    db: &mut AssetDatabase,
    resolved: &HashMap<i64, Resolved>,
    ch: &mut TileChunk,
    next_version: &mut u64,
) {
    ch.verts.clear();
    ch.batches.clear();
    ch.animated.clear();
    ch.local_bounds = Aabb::default();
    for i in 0..ch.cells.len() {
        let (k, tint, _) = ch.cells[i];
        if let Some(r) = resolved.get(&k) {
            emit_cell_local(m, tex_cache, db, r, tint, k, ch);
        }
    }
    *next_version = next_version.wrapping_add(1).max(1);
    ch.version = *next_version;
}

/// Patches only the animated cells whose frame actually changed since last view, leaving static cells untouched.
fn update_animated_chunk(ch: &mut TileChunk, now: f32, rate: f32, next_version: &mut u64) {
    let mut changed = false;
    for slot in &mut ch.animated {
        let ta = &*slot.resolved.asset;
        let max_frame = ta.columns.max(1) * ta.rows.max(1) - 1;
        let frame = frame_at(&slot.resolved, now, rate).clamp(0, max_frame);
        if frame == slot.last_frame {
            continue;
        }
        slot.last_frame = frame;
        let uv = tile_uvs(&slot.resolved, slot.tex_dims, frame);
        let base = slot.vert_offset;
        for (vi, &corner) in [0, 1, 2, 0, 2, 3].iter().enumerate() {
            ch.verts[base + vi].uv = uv[corner];
            if ch.lit_verts.len() == ch.verts.len() {
                ch.lit_verts[base + vi].uv = uv[corner];
            }
        }
        changed = true;
    }
    if changed {
        *next_version = next_version.wrapping_add(1).max(1);
        ch.version = *next_version;
        if ch.lit_verts.len() == ch.verts.len() {
            ch.lit_synced_version = ch.version;
        }
    }
}

fn ensure_lit_verts(ch: &mut TileChunk) {
    if ch.lit_synced_version == ch.version && ch.lit_verts.len() == ch.verts.len() {
        return;
    }
    ch.lit_verts.clear();
    ch.lit_verts.reserve(ch.verts.len());
    // Local +X axis; VSSprite rotates it into world space via `ObjectCb.model`.
    let local_axis = [1.0, 0.0, 1.0, 1.0];
    for v in &ch.verts {
        ch.lit_verts.push(SpriteLitVertex { pos: v.pos, uv: v.uv, color: v.color, axis: local_axis });
    }
    ch.lit_synced_version = ch.version;
}

fn hash_chunk_cells(cells: &[(i64, Color, f32)], resolved: &HashMap<i64, Resolved>) -> u64 {
    let mut h = rustc_hash::FxHasher::default();
    cells.len().hash(&mut h);
    for &(k, tint, _) in cells {
        k.hash(&mut h);
        tint.r.to_bits().hash(&mut h);
        tint.g.to_bits().hash(&mut h);
        tint.b.to_bits().hash(&mut h);
        tint.a.to_bits().hash(&mut h);
        if let Some(r) = resolved.get(&k) {
            (Arc::as_ptr(&r.asset) as usize).hash(&mut h);
            r.flags.hash(&mut h);
            r.frames().len().hash(&mut h);
            for &f in r.frames() {
                f.hash(&mut h);
            }
        }
    }
    h.finish()
}

/// Brings the resolved cells of every drawn tilemap up to date (and notices changed tile files): the renderer's world
/// update, before views read them through [`visit_visible_chunks`] with `&Scene`.
pub(crate) fn resolve_tilemaps(db: &AssetDatabase, scene: &mut Scene) {
    let count = scene.view::<TilemapRenderer>().len();
    for i in 0..count {
        let tr = scene.view::<TilemapRenderer>()[i];
        let Some(map_id) = scene.component_owner(tr).and_then(|go| scene.find_component::<Tilemap>(go)) else {
            continue;
        };
        if let Some(map) = scene.get_as_mut::<Tilemap>(map_id) {
            resolved_cells(db, map);
        }
    }
}

/// Visits every frustum-visible local-space chunk of tilemap `tm` (for TilemapRenderer `tr`) in deterministic
/// back-to-front order without baking `world` into vertices (backlog G-15.4).
#[allow(clippy::too_many_arguments)]
pub(crate) fn visit_visible_chunks(
    caches: &mut TilemapCaches,
    db: &mut AssetDatabase,
    tr: ObjectId,
    world: Mat4,
    tm: &WorldTilemap,
    now: f32,
    frustum: &Frustum,
    need_lit: bool,
    mut visit: impl FnMut(VisibleTileChunk<'_>),
) {
    let grid = &tm.grid;
    let point = tm.point_filter;
    let resolved = &tm.data.resolved;
    let rectangle = grid.cell_layout == GridLayout::Rectangle as i32;
    let m = MapView {
        grid,
        color: tm.color,
        anchor: tm.anchor,
        rate: tm.animation_frame_rate,
        point,
        iso: grid.cell_layout == GridLayout::Isometric as i32,
        now,
    };

    let cache = caches.caches.entry(tr).or_default();
    cache.last_frame = caches.frame;
    let (c, a) = (tm.color, tm.anchor);
    let appearance_key = [
        c.r.to_bits(),
        c.g.to_bits(),
        c.b.to_bits(),
        c.a.to_bits(),
        a.x.to_bits(),
        a.y.to_bits(),
        grid.cell_size.x.to_bits(),
        grid.cell_size.y.to_bits(),
        grid.cell_gap.x.to_bits(),
        grid.cell_gap.y.to_bits(),
        grid.cell_layout as u32,
        u32::from(point),
    ];
    let assets_epoch = db.resolve_epoch();
    let tiles = library::generation();
    let (map_id, revision) = (tm.map_id, tm.revision);
    if cache.assets_epoch != assets_epoch {
        cache.tex_cache.clear();
    }
    let appearance_changed = cache.map != map_id
        || cache.tiles != tiles
        || cache.assets_epoch != assets_epoch
        || cache.appearance_key != appearance_key;
    let cells_changed = appearance_changed || cache.revision != revision;

    if cells_changed {
        cache.map = map_id;
        cache.revision = revision;
        cache.tiles = tiles;
        cache.assets_epoch = assets_epoch;
        cache.appearance_key = appearance_key;

        // Group cells into spatial chunks: 16x16 grid chunks for Rectangle, disjoint Y-bands x X-buckets for
        // Isometric/Hexagon so cross-chunk draw order is strictly back-to-front with full frustum culling.
        let mut buckets: FastMap<i64, Vec<(i64, Color, f32)>> = FastMap::default();
        if rectangle {
            for (&k, &color) in &tm.data.cells {
                let ck = tile_key(tile_key_x(k).div_euclid(CHUNK), tile_key_y(k).div_euclid(CHUNK));
                buckets.entry(ck).or_default().push((k, color, 0.0));
            }
        } else {
            let stripe_w = (grid.cell_size.x.abs().max(0.01)) * CHUNK as f32;
            let stripe_h = (grid.cell_size.y.abs().max(0.01)) * CHUNK as f32;
            for (&k, &color) in &tm.data.cells {
                let local = grid.cell_center_local(tile_key_x(k), tile_key_y(k));
                let bx = (local.x / stripe_w).floor() as i32;
                let by = (local.y / stripe_h).floor() as i32;
                buckets.entry(tile_key(bx, by)).or_default().push((k, color, local.y));
            }
        }

        // Drop chunks that became empty; rebuild ONLY chunks whose content or appearance actually changed.
        let live_keys: FastSet<i64> = buckets.keys().copied().collect();
        cache.chunks.retain(|k, _| live_keys.contains(k));
        cache.chunk_order.clear();
        cache.chunk_order.extend(live_keys.iter().copied());
        if rectangle {
            cache.chunk_order.sort_unstable();
        } else {
            // Disjoint Y-bands drawn top (highest Y) to bottom (lowest Y), ties broken by X.
            cache.chunk_order.sort_unstable_by(|&a, &b| {
                tile_key_y(b).cmp(&tile_key_y(a)).then_with(|| tile_key_x(a).cmp(&tile_key_x(b)))
            });
        }

        for (ck, mut cells) in buckets {
            if rectangle {
                cells.sort_unstable_by_key(|c| c.0);
            } else {
                cells.sort_by(|a, b| b.2.total_cmp(&a.2).then(a.0.cmp(&b.0)));
            }
            let cells_hash = hash_chunk_cells(&cells, resolved);
            let ch = cache.chunks.entry(ck).or_default();
            if appearance_changed || ch.version == 0 || ch.cells_hash != cells_hash {
                ch.cells = cells;
                ch.cells_hash = cells_hash;
                rebuild_chunk(&m, &mut cache.tex_cache, db, resolved, ch, &mut cache.next_version);
            }
        }
    }

    for i in 0..cache.chunk_order.len() {
        let ck = cache.chunk_order[i];
        let Some(ch) = cache.chunks.get_mut(&ck) else { continue };
        if ch.verts.is_empty() {
            continue;
        }
        if ch.local_bounds.is_valid() && !frustum.intersects_aabb(&world_aabb(&ch.local_bounds, &world)) {
            continue;
        }
        if !ch.animated.is_empty() && !cells_changed {
            update_animated_chunk(ch, now, m.rate, &mut cache.next_version);
        }
        if need_lit {
            ensure_lit_verts(ch);
        }
        visit(VisibleTileChunk {
            chunk_key: ck,
            version: ch.version,
            verts: &ch.verts,
            lit_verts: if need_lit { &ch.lit_verts } else { &[] },
            batches: &ch.batches,
        });
    }
}
