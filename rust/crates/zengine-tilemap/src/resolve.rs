//! What each cell of a Tilemap shows: rule tiles evaluated against their neighbours via 8-bit bitmasks,
//! animation selection, and incremental dirty-chunk resolution cached in a `FastMap`.

use std::sync::Arc;
use std::time::{Duration, Instant};

use zengine_assets::AssetDatabase;
use zengine_core::FastMap;
use zengine_scene::components::{
    TILE_FLIP_X, TILE_FLIP_Y, TILE_ROT_MASK, TILEMAP_CHUNK_SIZE, TileCell, Tilemap, tile_key, tile_key_x, tile_key_y,
};

use crate::asset::{Neighbor, RuleOutput, RuleTransform, TileAsset, TileKind, TileRule};
use crate::library;

/// A cell after rules / animation selection.
#[derive(Clone, Debug)]
pub struct Resolved {
    pub asset: Arc<TileAsset>,
    /// The matched rule (`None`: the tile's own frames).
    pub rule: Option<usize>,
    pub speed: f32,
    /// Random rules / start time.
    pub frame_offset: i32,
    pub flags: u8,
    pub collider: i32,
}

impl Resolved {
    pub fn frames(&self) -> &[i32] {
        match self.rule {
            Some(r) => &self.asset.rules[r].frames,
            None => &self.asset.frames,
        }
    }
}

/// Kept on the Tilemap (`resolve_cache`) between calls.
struct Cache {
    revision: u64,
    generation: u64,
    resolved: FastMap<i64, Resolved>,
    last_poll: Instant,
}

const NEIGHBOR_OFFSETS: [(i32, i32); 8] = [(-1, 1), (0, 1), (1, 1), (-1, 0), (1, 0), (-1, -1), (0, -1), (1, -1)];

/// Maps an offset `(dx, dy)` in `{-1, 0, 1}^2 \ {(0,0)}` back to its bit index `0..8` in `NEIGHBOR_OFFSETS`.
const fn offset_bit(dx: i32, dy: i32) -> u8 {
    match (dx, dy) {
        (-1, 1) => 0,
        (0, 1) => 1,
        (1, 1) => 2,
        (-1, 0) => 3,
        (1, 0) => 4,
        (-1, -1) => 5,
        (0, -1) => 6,
        _ => 7,
    }
}

/// Precompiled bitmask candidate for one `(rule, transform)` orientation.
#[derive(Clone, Copy)]
struct CompiledRuleVariant {
    rule_idx: usize,
    need_this: u8,
    need_not: u8,
    rot: u8,
    mx: bool,
    my: bool,
}

fn compile_rules(rules: &[TileRule]) -> Vec<CompiledRuleVariant> {
    const TF_NONE: &[(u8, bool, bool)] = &[(0, false, false)];
    const TF_ROTATED: &[(u8, bool, bool)] =
        &[(0, false, false), (1, false, false), (2, false, false), (3, false, false)];
    const TF_MIRROR_X: &[(u8, bool, bool)] = &[(0, false, false), (0, true, false)];
    const TF_MIRROR_Y: &[(u8, bool, bool)] = &[(0, false, false), (0, false, true)];
    const TF_MIRROR_XY: &[(u8, bool, bool)] = &[(0, false, false), (0, true, false), (0, false, true), (0, true, true)];

    let mut out = Vec::with_capacity(rules.len() * 2);
    for (ri, rule) in rules.iter().enumerate() {
        let tfs: &[(u8, bool, bool)] = match rule.transform {
            t if t == RuleTransform::Rotated as i32 => TF_ROTATED,
            t if t == RuleTransform::MirrorX as i32 => TF_MIRROR_X,
            t if t == RuleTransform::MirrorY as i32 => TF_MIRROR_Y,
            t if t == RuleTransform::MirrorXY as i32 => TF_MIRROR_XY,
            _ => TF_NONE,
        };
        for &(rot, mx, my) in tfs {
            let mut need_this = 0u8;
            let mut need_not = 0u8;
            for i in 0..8 {
                let n = rule.neighbors[i];
                if n == Neighbor::Any as i32 {
                    continue;
                }
                let (mut dx, mut dy) = NEIGHBOR_OFFSETS[i];
                if mx {
                    dx = -dx;
                }
                if my {
                    dy = -dy;
                }
                for _ in 0..rot {
                    (dx, dy) = (-dy, dx);
                }
                let bit = 1u8 << offset_bit(dx, dy);
                if n == Neighbor::This as i32 {
                    need_this |= bit;
                } else {
                    need_not |= bit;
                }
            }
            out.push(CompiledRuleVariant { rule_idx: ri, need_this, need_not, rot, mx, my });
        }
    }
    out
}

fn hash_cell(x: i32, y: i32) -> u32 {
    let mut h = (x as u32).wrapping_mul(73856093) ^ (y as u32).wrapping_mul(19349663);
    h ^= h >> 13;
    h = h.wrapping_mul(0x5bd1e995);
    h ^ (h >> 15)
}

#[inline]
fn neighbor_mask(cells: &FastMap<i64, TileCell>, x: i32, y: i32, tile: i32) -> u8 {
    let mut mask = 0u8;
    for (i, &(dx, dy)) in NEIGHBOR_OFFSETS.iter().enumerate() {
        if cells.get(&tile_key(x + dx, y + dy)).is_some_and(|c| c.tile == tile) {
            mask |= 1u8 << i;
        }
    }
    mask
}

fn resolve_one_cell(
    cells: &FastMap<i64, TileCell>,
    x: i32,
    y: i32,
    cell: TileCell,
    a: &Arc<TileAsset>,
    compiled: &[CompiledRuleVariant],
) -> Resolved {
    let mut r = Resolved {
        asset: Arc::clone(a),
        rule: None,
        speed: 0.0,
        frame_offset: 0,
        flags: cell.flags,
        collider: a.collider,
    };
    if a.kind == TileKind::Animated as i32 {
        r.speed = a.speed;
        r.frame_offset = (a.start_time * a.speed).round() as i32;
    } else if a.kind == TileKind::Rule as i32 && !compiled.is_empty() {
        let mask = neighbor_mask(cells, x, y, cell.tile);
        for v in compiled {
            if (mask & v.need_this) == v.need_this && (mask & v.need_not) == 0 {
                let rule = &a.rules[v.rule_idx];
                r.rule = Some(v.rule_idx);
                r.flags = (cell.flags & !TILE_ROT_MASK) | (cell.flags.wrapping_add(v.rot) & TILE_ROT_MASK);
                if v.mx {
                    r.flags ^= TILE_FLIP_X;
                }
                if v.my {
                    r.flags ^= TILE_FLIP_Y;
                }
                if rule.output == RuleOutput::Random as i32 {
                    r.frame_offset = (hash_cell(x, y) % rule.frames.len().max(1) as u32) as i32;
                }
                if rule.output == RuleOutput::Animation as i32 {
                    r.speed = rule.speed;
                }
                if rule.collider >= 0 {
                    r.collider = rule.collider;
                }
                break;
            }
        }
    }
    r
}

fn prepare_tile_assets(db: &AssetDatabase, tm: &Tilemap) -> Vec<Option<(Arc<TileAsset>, Vec<CompiledRuleVariant>)>> {
    tm.tile_refs()
        .iter()
        .map(|r| {
            let a = library::load(db, r)?;
            let compiled = if a.kind == TileKind::Rule as i32 { compile_rules(&a.rules) } else { Vec::new() };
            Some((a, compiled))
        })
        .collect()
}

fn rebuild(db: &AssetDatabase, tm: &Tilemap) -> FastMap<i64, Resolved> {
    let assets = prepare_tile_assets(db, tm);
    let cells = tm.cells();
    let mut out = FastMap::default();
    out.reserve(cells.len());
    for (&k, &cell) in cells {
        let Some(Some((a, compiled))) = assets.get(cell.tile as usize) else { continue };
        let (x, y) = (tile_key_x(k), tile_key_y(k));
        out.insert(k, resolve_one_cell(cells, x, y, cell, a, compiled));
    }
    out
}

fn patch_dirty_chunks(db: &AssetDatabase, tm: &Tilemap, since_rev: u64, resolved: &mut FastMap<i64, Resolved>) {
    let dirty_chunks: Vec<i64> =
        tm.chunk_revs().iter().filter(|&(_, &rev)| rev > since_rev).map(|(&ck, _)| ck).collect();
    if dirty_chunks.is_empty() {
        return;
    }
    let assets = prepare_tile_assets(db, tm);
    let cells = tm.cells();
    for ck in dirty_chunks {
        let bx = tile_key_x(ck) * TILEMAP_CHUNK_SIZE;
        let by = tile_key_y(ck) * TILEMAP_CHUNK_SIZE;
        for dy in 0..TILEMAP_CHUNK_SIZE {
            let y = by + dy;
            for dx in 0..TILEMAP_CHUNK_SIZE {
                let x = bx + dx;
                let k = tile_key(x, y);
                match cells.get(&k) {
                    Some(&cell) => {
                        if let Some(Some((a, compiled))) = assets.get(cell.tile as usize) {
                            resolved.insert(k, resolve_one_cell(cells, x, y, cell, a, compiled));
                        } else {
                            resolved.remove(&k);
                        }
                    }
                    None => {
                        resolved.remove(&k);
                    }
                }
            }
        }
    }
}

/// Every resolved cell of `tm` (updated incrementally per dirty chunk when cells change; disk polling for tile
/// file edits only runs in Edit Mode, never during Play Mode).
pub fn resolved_cells<'a>(db: &AssetDatabase, tm: &'a mut Tilemap) -> &'a FastMap<i64, Resolved> {
    let revision = tm.revision();
    let full_rev = tm.full_rebuild_rev();
    let lib_gen = library::generation();
    let state = tm.resolve_cache.as_ref().and_then(|c| c.downcast_ref::<Cache>()).map(|c| (c.revision, c.generation));
    match state {
        Some((c_rev, c_gen)) if c_rev == revision && c_gen == lib_gen => {}
        Some((c_rev, c_gen)) if c_gen == lib_gen && full_rev <= c_rev && !tm.chunk_revs().is_empty() => {
            // Incremental dirty-chunk patch: avoids rebuilding the whole map.
            let mut cache = tm.resolve_cache.take();
            if let Some(c) = cache.as_mut().and_then(|b| b.downcast_mut::<Cache>()) {
                patch_dirty_chunks(db, tm, c_rev, &mut c.resolved);
                c.revision = revision;
            }
            tm.resolve_cache = cache;
        }
        _ => {
            let resolved = rebuild(db, tm);
            tm.resolve_cache =
                Some(Box::new(Cache { revision, generation: lib_gen, resolved, last_poll: Instant::now() }));
        }
    }
    if !library::is_play_mode() {
        let poll = tm
            .resolve_cache
            .as_ref()
            .and_then(|c| c.downcast_ref::<Cache>())
            .is_some_and(|c| c.last_poll.elapsed() > Duration::from_millis(500));
        if poll {
            for r in tm.tile_refs() {
                library::refresh_if_changed(db, r);
            }
            let new_gen = library::generation();
            let stale = tm
                .resolve_cache
                .as_ref()
                .and_then(|c| c.downcast_ref::<Cache>())
                .is_some_and(|c| c.generation != new_gen || c.revision != tm.revision());
            let resolved = if stale { Some(rebuild(db, tm)) } else { None };
            let revision = tm.revision();
            if let Some(c) = tm.resolve_cache.as_mut().and_then(|c| c.downcast_mut::<Cache>()) {
                c.last_poll = Instant::now();
                if let Some(r) = resolved {
                    (c.resolved, c.revision, c.generation) = (r, revision, new_gen);
                }
            }
        }
    }
    static EMPTY: std::sync::LazyLock<FastMap<i64, Resolved>> = std::sync::LazyLock::new(FastMap::default);
    tm.resolve_cache.as_ref().and_then(|c| c.downcast_ref::<Cache>()).map_or(&*EMPTY, |c| &c.resolved)
}

/// The resolved cells of `tm` as [`resolved_cells`] last left them, without checking them: `None` before its first
/// call. For readers that only get `&Tilemap` (the renderer's views, after its world update called it).
pub fn cached_cells(tm: &Tilemap) -> Option<&FastMap<i64, Resolved>> {
    tm.resolve_cache.as_ref().and_then(|c| c.downcast_ref::<Cache>()).map(|c| &c.resolved)
}

/// The resolved view of one cell; `None` for empty cells (or tiles that cannot be loaded).
pub fn resolve(db: &AssetDatabase, tm: &mut Tilemap, x: i32, y: i32) -> Option<Resolved> {
    resolved_cells(db, tm).get(&tile_key(x, y)).cloned()
}

/// Sprite cell shown at `time` (seconds) for a resolved cell of a tilemap playing at `animation_frame_rate`
/// ([`Tilemap::animation_frame_rate`]).
pub fn frame_at(r: &Resolved, time: f32, animation_frame_rate: f32) -> i32 {
    let f = r.frames();
    if f.is_empty() {
        return 0;
    }
    let n = f.len() as i32;
    let mut i = r.frame_offset;
    if r.speed > 0.0 && n > 1 {
        i += (time * r.speed * animation_frame_rate).floor() as i32;
    }
    f[i.rem_euclid(n) as usize]
}
