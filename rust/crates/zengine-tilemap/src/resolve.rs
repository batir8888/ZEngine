//! What each cell of a Tilemap shows: rule tiles evaluated against their neighbours, animation selection.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use zengine_assets::AssetDatabase;
use zengine_scene::components::{TILE_FLIP_X, TILE_FLIP_Y, TILE_ROT_MASK, Tilemap, tile_key, tile_key_x, tile_key_y};

use crate::asset::{Neighbor, RuleOutput, RuleTransform, TileAsset, TileKind};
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
    resolved: HashMap<i64, Resolved>,
    last_poll: Instant,
}

const NEIGHBOR_OFFSETS: [(i32, i32); 8] = [(-1, 1), (0, 1), (1, 1), (-1, 0), (1, 0), (-1, -1), (0, -1), (1, -1)];

fn hash_cell(x: i32, y: i32) -> u32 {
    let mut h = (x as u32).wrapping_mul(73856093) ^ (y as u32).wrapping_mul(19349663);
    h ^= h >> 13;
    h = h.wrapping_mul(0x5bd1e995);
    h ^ (h >> 15)
}

fn rebuild(db: &AssetDatabase, tm: &Tilemap) -> HashMap<i64, Resolved> {
    let assets: Vec<Option<Arc<TileAsset>>> = tm.tile_refs().iter().map(|r| library::load(db, r)).collect();
    let cells = tm.cells();
    let mut out = HashMap::with_capacity(cells.len());
    for (&k, cell) in cells {
        let Some(Some(a)) = assets.get(cell.tile as usize) else { continue };
        let (x, y) = (tile_key_x(k), tile_key_y(k));
        let mut r = Resolved {
            asset: a.clone(),
            rule: None,
            speed: 0.0,
            frame_offset: 0,
            flags: cell.flags,
            collider: a.collider,
        };
        if a.kind == TileKind::Animated as i32 {
            r.speed = a.speed;
            r.frame_offset = (a.start_time * a.speed).round() as i32;
        } else if a.kind == TileKind::Rule as i32 {
            let same = |dx: i32, dy: i32| cells.get(&tile_key(x + dx, y + dy)).is_some_and(|c| c.tile == cell.tile);
            const TF_NONE: &[(u8, bool, bool)] = &[(0, false, false)];
            const TF_ROTATED: &[(u8, bool, bool)] =
                &[(0, false, false), (1, false, false), (2, false, false), (3, false, false)];
            const TF_MIRROR_X: &[(u8, bool, bool)] = &[(0, false, false), (0, true, false)];
            const TF_MIRROR_Y: &[(u8, bool, bool)] = &[(0, false, false), (0, false, true)];
            const TF_MIRROR_XY: &[(u8, bool, bool)] =
                &[(0, false, false), (0, true, false), (0, false, true), (0, true, true)];
            'rules: for (ri, rule) in a.rules.iter().enumerate() {
                // Candidate transforms: (rotation steps, mirror x, mirror y).
                let tfs: &[(u8, bool, bool)] = match rule.transform {
                    t if t == RuleTransform::Rotated as i32 => TF_ROTATED,
                    t if t == RuleTransform::MirrorX as i32 => TF_MIRROR_X,
                    t if t == RuleTransform::MirrorY as i32 => TF_MIRROR_Y,
                    t if t == RuleTransform::MirrorXY as i32 => TF_MIRROR_XY,
                    _ => TF_NONE,
                };
                for &(rot, mx, my) in tfs {
                    let ok = (0..8).all(|i| {
                        if rule.neighbors[i] == Neighbor::Any as i32 {
                            return true;
                        }
                        let (mut dx, mut dy) = NEIGHBOR_OFFSETS[i];
                        if mx {
                            dx = -dx;
                        }
                        if my {
                            dy = -dy;
                        }
                        for _ in 0..rot {
                            (dx, dy) = (-dy, dx); // 90 degrees counter-clockwise
                        }
                        let has = same(dx, dy);
                        if rule.neighbors[i] == Neighbor::This as i32 { has } else { !has }
                    });
                    if !ok {
                        continue;
                    }
                    r.rule = Some(ri);
                    r.flags = (cell.flags & !TILE_ROT_MASK) | (cell.flags.wrapping_add(rot) & TILE_ROT_MASK);
                    if mx {
                        r.flags ^= TILE_FLIP_X;
                    }
                    if my {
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
                    break 'rules;
                }
            }
        }
        out.insert(k, r);
    }
    out
}

/// Every resolved cell of `tm` (rebuilt when the cells or a tile asset changed; tile files are checked for changes
/// on disk at most every half second).
pub fn resolved_cells<'a>(db: &AssetDatabase, tm: &'a mut Tilemap) -> &'a HashMap<i64, Resolved> {
    let revision = tm.revision();
    let fresh = |c: &Cache| c.revision == revision && c.generation == library::generation();
    let valid = tm.resolve_cache.as_ref().and_then(|c| c.downcast_ref::<Cache>()).is_some_and(fresh);
    if !valid {
        let resolved = rebuild(db, tm);
        let c =
            Cache { revision: tm.revision(), generation: library::generation(), resolved, last_poll: Instant::now() };
        tm.resolve_cache = Some(Box::new(c));
    }
    let poll = tm
        .resolve_cache
        .as_ref()
        .and_then(|c| c.downcast_ref::<Cache>())
        .is_some_and(|c| c.last_poll.elapsed() > Duration::from_millis(500));
    if poll {
        for r in tm.tile_refs() {
            library::load(db, r);
        }
        let stale = tm.resolve_cache.as_ref().and_then(|c| c.downcast_ref::<Cache>()).is_some_and(|c| !fresh(c));
        let resolved = if stale { Some(rebuild(db, tm)) } else { None };
        let (revision, generation) = (tm.revision(), library::generation());
        if let Some(c) = tm.resolve_cache.as_mut().and_then(|c| c.downcast_mut::<Cache>()) {
            c.last_poll = Instant::now();
            if let Some(r) = resolved {
                (c.resolved, c.revision, c.generation) = (r, revision, generation);
            }
        }
    }
    static EMPTY: std::sync::LazyLock<HashMap<i64, Resolved>> = std::sync::LazyLock::new(HashMap::new);
    tm.resolve_cache.as_ref().and_then(|c| c.downcast_ref::<Cache>()).map_or(&*EMPTY, |c| &c.resolved)
}

/// The resolved cells of `tm` as [`resolved_cells`] last left them, without checking them: `None` before its first
/// call. For readers that only get `&Tilemap` (the renderer's views, after its world update called it).
pub fn cached_cells(tm: &Tilemap) -> Option<&HashMap<i64, Resolved>> {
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
