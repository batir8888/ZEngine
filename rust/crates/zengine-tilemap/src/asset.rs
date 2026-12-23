//! Tile assets (.tile: simple, rule, animated) and tile palettes (.palette), with their JSON formats.

use std::sync::{Arc, RwLock};

use serde_json::{Map, json};
use zengine_core::Json;
use zengine_math::{Color, Vec2};

pub(crate) type ShapeList = Arc<[Vec<Vec2>]>;
type CachedShapesEntry = (u64, String, ShapeList);

/// Per-`TileAsset` cache of sprite `.meta` physics shapes keyed by `(db_version, sprite_ref)` so
/// `custom_tile_shapes` does not re-read `.meta` files and re-parse JSON for every cell.
#[derive(Default, Debug)]
pub struct SpriteShapesCache(Arc<RwLock<Option<CachedShapesEntry>>>);

impl SpriteShapesCache {
    pub(crate) fn get(&self, db_ver: u64, sprite: &str) -> Option<ShapeList> {
        let g = self.0.read().unwrap_or_else(|e| e.into_inner());
        g.as_ref().filter(|(v, s, _)| *v == db_ver && s == sprite).map(|(_, _, sh)| Arc::clone(sh))
    }

    pub(crate) fn set(&self, db_ver: u64, sprite: &str, shapes: ShapeList) {
        let mut g = self.0.write().unwrap_or_else(|e| e.into_inner());
        *g = Some((db_ver, sprite.to_owned(), shapes));
    }
}

impl Clone for SpriteShapesCache {
    fn clone(&self) -> Self {
        let cur = self.0.read().unwrap_or_else(|e| e.into_inner()).clone();
        Self(Arc::new(RwLock::new(cur)))
    }
}

impl PartialEq for SpriteShapesCache {
    fn eq(&self, _other: &Self) -> bool {
        true
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TileKind {
    Simple = 0,
    Rule = 1,
    Animated = 2,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TileCollider {
    None = 0,
    Sprite = 1,
    Grid = 2,
}

/// Neighbour condition of a rule (order: up-left, up, up-right, left, right, down-left, down, down-right).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Neighbor {
    Any = 0,
    This = 1,
    NotThis = 2,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RuleTransform {
    Fixed = 0,
    Rotated = 1,
    MirrorX = 2,
    MirrorY = 3,
    MirrorXY = 4,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RuleOutput {
    Single = 0,
    Random = 1,
    Animation = 2,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TileRule {
    /// [`Neighbor`] values.
    pub neighbors: [i32; 8],
    /// [`RuleTransform`] as an int.
    pub transform: i32,
    /// [`RuleOutput`] as an int.
    pub output: i32,
    pub frames: Vec<i32>,
    pub speed: f32,
    /// -1: the tile's collider type.
    pub collider: i32,
}

impl Default for TileRule {
    fn default() -> Self {
        Self { neighbors: [0; 8], transform: 0, output: 0, frames: vec![0], speed: 6.0, collider: -1 }
    }
}

/// Sprites come from cells of one sprite sheet texture; rule tiles pick the sprite from the 8 neighbours, animated
/// tiles cycle frames.
#[derive(Clone, Debug, PartialEq)]
pub struct TileAsset {
    /// [`TileKind`] as an int.
    pub kind: i32,
    /// Sprite sheet texture (empty: white).
    pub sprite: String,
    pub columns: i32,
    pub rows: i32,
    /// Simple: \[cell\]; animated: the frames.
    pub frames: Vec<i32>,
    /// Animated: frames per second.
    pub speed: f32,
    /// Animated: phase offset in seconds.
    pub start_time: f32,
    pub color: Color,
    /// [`TileCollider`] as an int.
    pub collider: i32,
    /// Rule tile: the first matching rule wins, else the default sprite (frames\[0\]).
    pub rules: Vec<TileRule>,
    /// Custom physics shape polygons in normalized `[0..1, 0..1]` cell space (bottom-left origin), used when
    /// `collider == TileCollider::Sprite` (falls back to the sprite's `.meta` `physicsShape`, then to full cell).
    pub physics_shapes: Vec<Vec<Vec2>>,
    /// Cached `.meta` physics shapes resolved from `sprite` (avoids per-cell `.meta` reads).
    #[doc(hidden)]
    pub sprite_shapes_cache: SpriteShapesCache,
}

impl Default for TileAsset {
    fn default() -> Self {
        Self {
            kind: 0,
            sprite: String::new(),
            columns: 1,
            rows: 1,
            frames: vec![0],
            speed: 6.0,
            start_time: 0.0,
            color: Color::WHITE,
            collider: TileCollider::Sprite as i32,
            rules: Vec::new(),
            physics_shapes: Vec::new(),
            sprite_shapes_cache: SpriteShapesCache::default(),
        }
    }
}

fn int_list(j: Option<&Json>, def: Vec<i32>) -> Vec<i32> {
    let Some(a) = j.and_then(Json::as_array) else { return def };
    let out: Vec<i32> = a.iter().filter_map(|v| v.as_f64().map(|f| f as i32)).collect();
    if out.is_empty() { def } else { out }
}

fn color_of(j: Option<&Json>, def: Color) -> Color {
    let Some(a) = j.and_then(Json::as_array).filter(|a| a.len() >= 3) else { return def };
    let n = |v: &Json| v.as_f64().unwrap_or(0.0) as f32;
    Color::rgba(n(&a[0]), n(&a[1]), n(&a[2]), a.get(3).map_or(1.0, n))
}

fn str_of<'a>(o: &'a Map<String, Json>, k: &str, def: &'a str) -> &'a str {
    o.get(k).and_then(Json::as_str).unwrap_or(def)
}

fn f32_of(o: &Map<String, Json>, k: &str, def: f32) -> f32 {
    o.get(k).and_then(Json::as_f64).map_or(def, |v| v as f32)
}

fn i32_of(o: &Map<String, Json>, k: &str, def: i32) -> i32 {
    o.get(k).and_then(Json::as_f64).map_or(def, |v| v as i32)
}

const KINDS: [&str; 3] = ["tile", "rule", "animated"];
const COLLIDERS: [&str; 3] = ["none", "sprite", "grid"];
const TRANSFORMS: [&str; 5] = ["fixed", "rotated", "mirrorX", "mirrorY", "mirrorXY"];
const OUTPUTS: [&str; 3] = ["single", "random", "animation"];
const LAYOUTS: [&str; 4] = ["rectangle", "hexagon", "isometric", "hexagonFlat"];

fn pick(names: &[&'static str], v: i32) -> &'static str {
    names[v.clamp(0, names.len() as i32 - 1) as usize]
}

impl TileAsset {
    pub fn parse(j: &Json) -> Option<TileAsset> {
        let o = j.as_object()?;
        let mut t = TileAsset {
            kind: match str_of(o, "kind", "tile") {
                "rule" => TileKind::Rule as i32,
                "animated" => TileKind::Animated as i32,
                _ => TileKind::Simple as i32,
            },
            sprite: str_of(o, "sprite", "").to_owned(),
            columns: i32_of(o, "columns", 1).max(1),
            rows: i32_of(o, "rows", 1).max(1),
            frames: int_list(o.get("frames"), vec![0]),
            speed: f32_of(o, "speed", 6.0),
            start_time: f32_of(o, "startTime", 0.0),
            color: color_of(o.get("color"), Color::WHITE),
            collider: match str_of(o, "collider", "sprite") {
                "none" => TileCollider::None as i32,
                "grid" => TileCollider::Grid as i32,
                _ => TileCollider::Sprite as i32,
            },
            rules: Vec::new(),
            physics_shapes: parse_shapes(o.get("physicsShapes")),
            sprite_shapes_cache: SpriteShapesCache::default(),
        };
        if let Some(f) = o.get("frame").and_then(Json::as_f64) {
            t.frames = vec![f as i32];
        }
        for rj in o.get("rules").and_then(Json::as_array).into_iter().flatten() {
            let Some(rj) = rj.as_object() else { continue };
            let mut r = TileRule::default();
            for (i, n) in int_list(rj.get("neighbors"), Vec::new()).into_iter().take(8).enumerate() {
                r.neighbors[i] = n.clamp(0, 2);
            }
            r.transform = TRANSFORMS.iter().position(|&n| n == str_of(rj, "transform", "fixed")).unwrap_or(0) as i32;
            r.output = OUTPUTS.iter().position(|&n| n == str_of(rj, "output", "single")).unwrap_or(0) as i32;
            r.frames = int_list(rj.get("frames"), vec![0]);
            r.speed = f32_of(rj, "speed", 6.0);
            r.collider = COLLIDERS.iter().position(|&n| n == str_of(rj, "collider", "")).map_or(-1, |i| i as i32);
            t.rules.push(r);
        }
        Some(t)
    }

    pub fn to_json(&self) -> Json {
        let c = &self.color;
        let mut j = json!({
            "format": "zengine.tile", "version": 1, "kind": pick(&KINDS, self.kind), "sprite": self.sprite,
            "columns": self.columns, "rows": self.rows, "frames": self.frames, "color": [c.r, c.g, c.b, c.a],
            "collider": pick(&COLLIDERS, self.collider),
        });
        if let Some(o) = j.as_object_mut() {
            if self.kind == TileKind::Animated as i32 {
                o.insert("speed".into(), self.speed.into());
                o.insert("startTime".into(), self.start_time.into());
            }
            if self.kind == TileKind::Rule as i32 {
                let rules: Vec<Json> = self
                    .rules
                    .iter()
                    .map(|r| {
                        let mut rj = json!({
                            "neighbors": r.neighbors, "transform": pick(&TRANSFORMS, r.transform),
                            "output": pick(&OUTPUTS, r.output), "frames": r.frames,
                        });
                        if let Some(ro) = rj.as_object_mut() {
                            if r.output == RuleOutput::Animation as i32 {
                                ro.insert("speed".into(), r.speed.into());
                            }
                            if r.collider >= 0 {
                                ro.insert("collider".into(), pick(&COLLIDERS, r.collider).into());
                            }
                        }
                        rj
                    })
                    .collect();
                o.insert("rules".into(), Json::Array(rules));
            }
            if !self.physics_shapes.is_empty() {
                let shapes: Vec<Json> = self
                    .physics_shapes
                    .iter()
                    .map(|poly| Json::Array(poly.iter().map(|p| json!([p.x, p.y])).collect()))
                    .collect();
                o.insert("physicsShapes".into(), Json::Array(shapes));
            }
        }
        j
    }
}

fn parse_shapes(j: Option<&Json>) -> Vec<Vec<Vec2>> {
    let Some(polys) = j.and_then(Json::as_array) else { return Vec::new() };
    let mut out = Vec::new();
    for poly in polys {
        let Some(pts) = poly.as_array() else { continue };
        let mut ring = Vec::with_capacity(pts.len());
        for pt in pts {
            if let Some(a) = pt.as_array()
                && a.len() >= 2
                && let (Some(x), Some(y)) = (a[0].as_f64(), a[1].as_f64())
            {
                ring.push(Vec2::new(x as f32, y as f32));
            } else if let Some(o) = pt.as_object()
                && let (Some(x), Some(y)) = (o.get("x").and_then(Json::as_f64), o.get("y").and_then(Json::as_f64))
            {
                ring.push(Vec2::new(x as f32, y as f32));
            }
        }
        if ring.len() >= 3 {
            out.push(ring);
        }
    }
    out
}

/// One painted cell of a palette.
#[derive(Clone, Debug, PartialEq)]
pub struct PaletteCell {
    pub x: i32,
    pub y: i32,
    pub tile: String,
}

/// Tiles arranged for painting in the Tile Palette window.
#[derive(Clone, Debug, PartialEq)]
pub struct TilePaletteAsset {
    /// GridLayout as an int.
    pub layout: i32,
    pub cell_size: Vec2,
    pub cells: Vec<PaletteCell>,
}

impl Default for TilePaletteAsset {
    fn default() -> Self {
        Self { layout: 0, cell_size: Vec2::new(1.0, 1.0), cells: Vec::new() }
    }
}

impl TilePaletteAsset {
    pub fn parse(j: &Json) -> Option<TilePaletteAsset> {
        let o = j.as_object()?;
        let mut p = TilePaletteAsset {
            layout: LAYOUTS.iter().position(|&n| n == str_of(o, "layout", "rectangle")).unwrap_or(0) as i32,
            ..Default::default()
        };
        if let Some(cs) = o.get("cellSize").and_then(Json::as_array).filter(|a| a.len() >= 2) {
            p.cell_size = Vec2::new(cs[0].as_f64().unwrap_or(0.0) as f32, cs[1].as_f64().unwrap_or(0.0) as f32);
        }
        for c in o.get("cells").and_then(Json::as_array).into_iter().flatten() {
            let Some(c) = c.as_array().filter(|c| c.len() >= 3) else { continue };
            let Some(tile) = c[2].as_str() else { continue };
            let n = |v: &Json| v.as_f64().unwrap_or(0.0) as i32;
            p.cells.push(PaletteCell { x: n(&c[0]), y: n(&c[1]), tile: tile.to_owned() });
        }
        Some(p)
    }

    pub fn to_json(&self) -> Json {
        let cells: Vec<Json> = self.cells.iter().map(|c| json!([c.x, c.y, c.tile])).collect();
        json!({
            "format": "zengine.palette", "version": 1, "layout": pick(&LAYOUTS, self.layout),
            "cellSize": [self.cell_size.x, self.cell_size.y], "cells": cells,
        })
    }
}
