//! Distance-based world chunk streaming component (`WorldStreamer`).
//!
//! Tracks spatial chunk descriptors (bounds + scene asset path) and incrementally loads/unloads additive chunk scenes
//! based on camera/anchor distance with hysteresis (`unload_distance >= load_distance`) and per-tick budgets.

use serde_json::json;
use zengine_core::Json;
use zengine_math::Vec3;

use crate::{Component, describe_fields, p, p_range};

/// Action produced by [`WorldStreamer::evaluate`] or [`WorldStreamer::step`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChunkOp {
    Load(usize),
    Unload(usize),
}

/// One streamable world chunk referencing an additive `.scene` asset.
#[derive(Clone, Debug, PartialEq)]
pub struct StreamingChunk {
    /// Human-readable chunk identifier (optional).
    pub name: String,
    /// Project-relative path of the chunk scene asset.
    pub scene_path: String,
    /// World-space center of the chunk bounding box.
    pub center: Vec3,
    /// Half-extents of the chunk bounding box (0 for a point chunk).
    pub extents: Vec3,
    /// Load when anchor distance to chunk bounds is `<= load_distance` (`<= 0` uses streamer default).
    pub load_distance: f32,
    /// Unload when anchor distance to chunk bounds is `> unload_distance` (`<= 0` uses streamer default; clamped
    /// to at least `load_distance` to prevent boundary thrashing).
    pub unload_distance: f32,
}

impl Default for StreamingChunk {
    fn default() -> Self {
        Self {
            name: String::new(),
            scene_path: String::new(),
            center: Vec3::ZERO,
            extents: Vec3::ZERO,
            load_distance: 150.0,
            unload_distance: 200.0,
        }
    }
}

impl StreamingChunk {
    /// Shortest Euclidean distance from `pos` to this chunk's axis-aligned bounding box.
    #[inline]
    pub fn distance_to(&self, pos: Vec3) -> f32 {
        let ex = self.extents.x.max(0.0);
        let ey = self.extents.y.max(0.0);
        let ez = self.extents.z.max(0.0);
        let cx = pos.x.clamp(self.center.x - ex, self.center.x + ex);
        let cy = pos.y.clamp(self.center.y - ey, self.center.y + ey);
        let cz = pos.z.clamp(self.center.z - ez, self.center.z + ez);
        (Vec3::new(cx, cy, cz) - pos).length()
    }
}

/// Manages distance-based additive loading and unloading of world chunks around a camera/player anchor.
#[derive(Clone, Debug)]
pub struct WorldStreamer {
    pub enabled_streaming: bool,
    pub max_loads_per_tick: i32,
    pub max_unloads_per_tick: i32,
    pub default_load_distance: f32,
    pub default_unload_distance: f32,
    pub chunks: Vec<StreamingChunk>,

    // Runtime state (not serialized).
    loaded: Vec<bool>,
    pub last_anchor: Option<Vec3>,
}

impl Default for WorldStreamer {
    fn default() -> Self {
        Self {
            enabled_streaming: true,
            max_loads_per_tick: 1,
            max_unloads_per_tick: 1,
            default_load_distance: 150.0,
            default_unload_distance: 200.0,
            chunks: Vec::new(),
            loaded: Vec::new(),
            last_anchor: None,
        }
    }
}

impl WorldStreamer {
    fn sync_state(&mut self) {
        if self.loaded.len() != self.chunks.len() {
            self.loaded.resize(self.chunks.len(), false);
        }
    }

    /// Appends a streaming chunk descriptor (starts unloaded).
    pub fn add_chunk(&mut self, chunk: StreamingChunk) {
        self.sync_state();
        self.chunks.push(chunk);
        self.loaded.push(false);
    }

    /// Whether chunk `index` is currently marked loaded.
    pub fn is_loaded(&self, index: usize) -> bool {
        self.loaded.get(index).copied().unwrap_or(false)
    }

    /// Explicitly sets the loaded state of chunk `index` (e.g. after confirming or rolling back an async load).
    pub fn mark_loaded(&mut self, index: usize, loaded: bool) {
        self.sync_state();
        if let Some(slot) = self.loaded.get_mut(index) {
            *slot = loaded;
        }
    }

    /// Number of chunks currently marked loaded.
    pub fn loaded_count(&self) -> usize {
        self.loaded.iter().filter(|&&l| l).count()
    }

    fn effective_thresholds(&self, c: &StreamingChunk) -> (f32, f32) {
        let load = if c.load_distance > 0.0 { c.load_distance } else { self.default_load_distance.max(0.0) };
        let unload = if c.unload_distance > 0.0 { c.unload_distance } else { self.default_unload_distance.max(0.0) };
        (load, unload.max(load))
    }

    /// Computes load/unload operations for `anchor` without mutating internal loaded flags.
    ///
    /// Loads are prioritized closest-first; unloads are prioritized farthest-first.
    pub fn evaluate(&self, anchor: Vec3) -> Vec<ChunkOp> {
        if !self.enabled_streaming || self.chunks.is_empty() {
            return Vec::new();
        }
        let load_budget = self.max_loads_per_tick.max(1) as usize;
        let unload_budget = self.max_unloads_per_tick.max(1) as usize;

        let mut to_load: Vec<(usize, f32)> = Vec::new();
        let mut to_unload: Vec<(usize, f32)> = Vec::new();

        for (i, c) in self.chunks.iter().enumerate() {
            if c.scene_path.is_empty() {
                continue;
            }
            let dist = c.distance_to(anchor);
            let (load_dist, unload_dist) = self.effective_thresholds(c);
            let is_loaded = self.is_loaded(i);
            if !is_loaded && dist <= load_dist {
                to_load.push((i, dist));
            } else if is_loaded && dist > unload_dist {
                to_unload.push((i, dist));
            }
        }

        to_load.sort_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)));
        to_unload.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));

        let mut ops = Vec::with_capacity(to_load.len().min(load_budget) + to_unload.len().min(unload_budget));
        for (i, _) in to_unload.into_iter().take(unload_budget) {
            ops.push(ChunkOp::Unload(i));
        }
        for (i, _) in to_load.into_iter().take(load_budget) {
            ops.push(ChunkOp::Load(i));
        }
        ops
    }

    /// Evaluates streaming operations for `anchor`, commits the state transitions to `loaded`, and returns the ops.
    pub fn step(&mut self, anchor: Vec3) -> Vec<ChunkOp> {
        self.sync_state();
        self.last_anchor = Some(anchor);
        let ops = self.evaluate(anchor);
        for &op in &ops {
            match op {
                ChunkOp::Load(i) => self.loaded[i] = true,
                ChunkOp::Unload(i) => self.loaded[i] = false,
            }
        }
        ops
    }
}

impl Component for WorldStreamer {
    fn type_name(&self) -> &'static str {
        "WorldStreamer"
    }

    describe_fields!(self, ar => {
        bool(p("enabledStreaming"), self.enabled_streaming);
        int(p_range("maxLoadsPerTick", 1.0, 64.0), self.max_loads_per_tick);
        int(p_range("maxUnloadsPerTick", 1.0, 64.0), self.max_unloads_per_tick);
        float(p_range("defaultLoadDistance", 0.0, 100_000.0), self.default_load_distance);
        float(p_range("defaultUnloadDistance", 0.0, 100_000.0), self.default_unload_distance);
        custom {
            read => {
                if ar.wants_raw() && !self.chunks.is_empty() {
                    let raw = Json::Array(
                        self.chunks
                            .iter()
                            .map(|c| {
                                json!({
                                    "name": c.name,
                                    "scenePath": c.scene_path,
                                    "center": [c.center.x, c.center.y, c.center.z],
                                    "extents": [c.extents.x, c.extents.y, c.extents.z],
                                    "loadDistance": c.load_distance,
                                    "unloadDistance": c.unload_distance,
                                })
                            })
                            .collect(),
                    );
                    ar.raw(&p("chunks").hidden(), &raw);
                }
            },
            write => {
                if ar.wants_raw() && (ar.reading() || !self.chunks.is_empty()) {
                    let mut raw = if ar.reading() {
                        Json::Null
                    } else {
                        Json::Array(
                            self.chunks
                                .iter()
                                .map(|c| {
                                    json!({
                                        "name": c.name,
                                        "scenePath": c.scene_path,
                                        "center": [c.center.x, c.center.y, c.center.z],
                                        "extents": [c.extents.x, c.extents.y, c.extents.z],
                                        "loadDistance": c.load_distance,
                                        "unloadDistance": c.unload_distance,
                                    })
                                })
                                .collect(),
                        )
                    };
                    ar.raw(&p("chunks").hidden(), &mut raw);
                    if ar.reading() {
                        self.chunks = raw
                            .as_array()
                            .map(|arr| {
                                arr.iter()
                                    .filter_map(|item| {
                                        let o = item.as_object()?;
                                        let v3 = |key: &str| -> Vec3 {
                                            let Some(a) = o.get(key).and_then(Json::as_array) else { return Vec3::ZERO };
                                            let f = |i: usize| a.get(i).and_then(Json::as_f64).unwrap_or(0.0) as f32;
                                            Vec3::new(f(0), f(1), f(2))
                                        };
                                        let load = o
                                            .get("loadDistance")
                                            .and_then(Json::as_f64)
                                            .unwrap_or(self.default_load_distance as f64)
                                            as f32;
                                        let unload = o
                                            .get("unloadDistance")
                                            .and_then(Json::as_f64)
                                            .unwrap_or(self.default_unload_distance as f64)
                                            as f32;
                                        Some(StreamingChunk {
                                            name: o.get("name").and_then(Json::as_str).unwrap_or("").to_owned(),
                                            scene_path: o.get("scenePath").and_then(Json::as_str).unwrap_or("").to_owned(),
                                            center: v3("center"),
                                            extents: v3("extents"),
                                            load_distance: load.max(0.0),
                                            unload_distance: unload.max(load.max(0.0)),
                                        })
                                    })
                                    .collect()
                            })
                            .unwrap_or_default();
                        self.loaded.clear();
                        self.loaded.resize(self.chunks.len(), false);
                    }
                }
            }
        };
        on_read {
            self.max_loads_per_tick = self.max_loads_per_tick.max(1);
            self.max_unloads_per_tick = self.max_unloads_per_tick.max(1);
            self.default_load_distance = self.default_load_distance.max(0.0);
            self.default_unload_distance = self.default_unload_distance.max(self.default_load_distance);
        };
    });
}
