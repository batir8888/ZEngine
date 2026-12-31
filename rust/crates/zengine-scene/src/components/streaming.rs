//! Distance-based world chunk streaming component (`WorldStreamer`).
//!
//! Tracks spatial chunk descriptors (bounds + scene asset path) and incrementally loads/unloads additive chunk scenes
//! based on camera/anchor distance with hysteresis (`unload_distance >= load_distance`) and per-tick budgets.

use serde_json::json;
use zengine_core::Json;
use zengine_math::{Aabb, Vec3};

use crate::{Component, describe_fields, p, p_range};

/// Action produced by [`WorldStreamer::evaluate`] or [`WorldStreamer::step`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChunkOp {
    Load(usize),
    Unload(usize),
    /// Load the low-detail HLOD proxy scene while the full detail chunk is unloaded.
    LoadHlod(usize),
    /// Unload the HLOD proxy scene (either because the full chunk loaded or anchor moved beyond HLOD range).
    UnloadHlod(usize),
}

/// One streamable world chunk referencing an additive `.scene` asset (and optional HLOD proxy scene).
#[derive(Clone, Debug, PartialEq)]
pub struct StreamingChunk {
    /// Human-readable chunk identifier (optional).
    pub name: String,
    /// Project-relative path of the chunk scene asset.
    pub scene_path: String,
    /// World-space center of the chunk bounding box (relative to the current floating origin).
    pub center: Vec3,
    /// Half-extents of the chunk bounding box (0 for a point chunk).
    pub extents: Vec3,
    /// Load when anchor distance to chunk bounds is `<= load_distance` (`<= 0` uses streamer default).
    pub load_distance: f32,
    /// Unload when anchor distance to chunk bounds is `> unload_distance` (`<= 0` uses streamer default; clamped
    /// to at least `load_distance` to prevent boundary thrashing).
    pub unload_distance: f32,
    /// Optional project-relative path of the coarse HLOD proxy scene shown beyond `load_distance` (empty: disabled).
    pub hlod_scene_path: String,
    /// Load HLOD proxy when anchor distance is `<= hlod_load_distance` (`<= 0` uses streamer default).
    pub hlod_load_distance: f32,
    /// Unload HLOD proxy when anchor distance is `> hlod_unload_distance` (`<= 0` uses streamer default; clamped to
    /// at least `hlod_load_distance`).
    pub hlod_unload_distance: f32,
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
            hlod_scene_path: String::new(),
            hlod_load_distance: 0.0,
            hlod_unload_distance: 0.0,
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

/// Manages distance-based additive loading and unloading of world chunks (and optional HLOD proxies) around a
/// camera/player anchor, with optional background I/O and automatic floating-origin rebasing.
#[derive(Clone, Debug)]
pub struct WorldStreamer {
    pub enabled_streaming: bool,
    pub max_loads_per_tick: i32,
    pub max_unloads_per_tick: i32,
    pub default_load_distance: f32,
    pub default_unload_distance: f32,
    /// Default HLOD proxy load distance (`<= 0`: disabled unless overridden per chunk).
    pub default_hlod_load_distance: f32,
    /// Default HLOD proxy unload distance (`<= 0`: disabled unless overridden per chunk).
    pub default_hlod_unload_distance: f32,
    /// When `> 0`, automatically rebases the scene's floating origin whenever the streaming anchor exceeds this
    /// distance from `(0, 0, 0)` in local space (keeps single-precision coordinates near zero in large worlds).
    pub origin_shift_threshold: f32,
    /// When true, chunk `.scene` documents are read and parsed on a worker thread before committing on the main thread.
    pub async_loading: bool,
    pub chunks: Vec<StreamingChunk>,

    // Runtime state (not serialized).
    loaded: Vec<bool>,
    hlod_loaded: Vec<bool>,
    pending_load: Vec<bool>,
    pending_hlod_load: Vec<bool>,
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
            default_hlod_load_distance: 0.0,
            default_hlod_unload_distance: 0.0,
            origin_shift_threshold: 0.0,
            async_loading: false,
            chunks: Vec::new(),
            loaded: Vec::new(),
            hlod_loaded: Vec::new(),
            pending_load: Vec::new(),
            pending_hlod_load: Vec::new(),
            last_anchor: None,
        }
    }
}

impl WorldStreamer {
    fn sync_state(&mut self) {
        let n = self.chunks.len();
        if self.loaded.len() != n {
            self.loaded.resize(n, false);
        }
        if self.hlod_loaded.len() != n {
            self.hlod_loaded.resize(n, false);
        }
        if self.pending_load.len() != n {
            self.pending_load.resize(n, false);
        }
        if self.pending_hlod_load.len() != n {
            self.pending_hlod_load.resize(n, false);
        }
    }

    /// Appends a streaming chunk descriptor (starts unloaded).
    pub fn add_chunk(&mut self, chunk: StreamingChunk) {
        self.sync_state();
        self.chunks.push(chunk);
        self.loaded.push(false);
        self.hlod_loaded.push(false);
        self.pending_load.push(false);
        self.pending_hlod_load.push(false);
    }

    /// Automatically partitions world `bounds` into a uniform 2D XZ grid of `cell_size x cell_size` chunks,
    /// appending deterministic `.scene` (and optional `_hlod.scene` when `hlod_distance > unload_distance`) entries
    /// under `scene_prefix`. Returns the number of chunks added.
    pub fn partition_bounds(
        &mut self,
        bounds: Aabb,
        cell_size: f32,
        load_distance: f32,
        unload_distance: f32,
        hlod_distance: f32,
        scene_prefix: &str,
    ) -> usize {
        if !bounds.is_valid() || cell_size <= 1e-3 {
            return 0;
        }
        let prefix = scene_prefix.trim_end_matches(['/', '\\']);
        let load = load_distance.max(0.0);
        let unload = unload_distance.max(load);
        let use_hlod = hlod_distance > unload;
        let hlod_unload = if use_hlod { hlod_distance + (unload - load).max(cell_size * 0.25) } else { 0.0 };
        let gx0 = (bounds.min.x / cell_size).floor() as i32;
        let gx1 = (bounds.max.x / cell_size).ceil() as i32 - 1;
        let gz0 = (bounds.min.z / cell_size).floor() as i32;
        let gz1 = (bounds.max.z / cell_size).ceil() as i32 - 1;
        let cy = (bounds.min.y + bounds.max.y) * 0.5;
        let ey = ((bounds.max.y - bounds.min.y) * 0.5).max(1.0);
        let half = cell_size * 0.5;
        let mut added = 0;
        for gz in gz0..=gz1.max(gz0) {
            for gx in gx0..=gx1.max(gx0) {
                let name = format!("chunk_{gx}_{gz}");
                let scene_path =
                    if prefix.is_empty() { format!("{name}.scene") } else { format!("{prefix}/{name}.scene") };
                let hlod_scene_path = if use_hlod {
                    if prefix.is_empty() { format!("{name}_hlod.scene") } else { format!("{prefix}/{name}_hlod.scene") }
                } else {
                    String::new()
                };
                self.add_chunk(StreamingChunk {
                    name,
                    scene_path,
                    center: Vec3::new((gx as f32 + 0.5) * cell_size, cy, (gz as f32 + 0.5) * cell_size),
                    extents: Vec3::new(half, ey, half),
                    load_distance: load,
                    unload_distance: unload,
                    hlod_scene_path,
                    hlod_load_distance: if use_hlod { hlod_distance } else { 0.0 },
                    hlod_unload_distance: hlod_unload,
                });
                added += 1;
            }
        }
        added
    }

    /// Shifts all chunk bounding-box centers (and `last_anchor`) by `-delta` after a floating-origin rebase.
    pub fn shift_origin(&mut self, delta: Vec3) {
        for c in &mut self.chunks {
            c.center -= delta;
        }
        if let Some(a) = &mut self.last_anchor {
            *a -= delta;
        }
    }

    /// Whether detail chunk `index` is currently marked loaded.
    pub fn is_loaded(&self, index: usize) -> bool {
        self.loaded.get(index).copied().unwrap_or(false)
    }

    /// Whether the HLOD proxy for chunk `index` is currently marked loaded.
    pub fn is_hlod_loaded(&self, index: usize) -> bool {
        self.hlod_loaded.get(index).copied().unwrap_or(false)
    }

    /// Whether chunk `index` currently has an async detail load in flight.
    pub fn is_pending(&self, index: usize) -> bool {
        self.pending_load.get(index).copied().unwrap_or(false)
    }

    /// Whether chunk `index` currently has an async HLOD load in flight.
    pub fn is_hlod_pending(&self, index: usize) -> bool {
        self.pending_hlod_load.get(index).copied().unwrap_or(false)
    }

    /// Explicitly sets the loaded state of chunk `index` (e.g. after confirming or rolling back an async load).
    pub fn mark_loaded(&mut self, index: usize, loaded: bool) {
        self.sync_state();
        if let Some(slot) = self.loaded.get_mut(index) {
            *slot = loaded;
        }
        if let Some(p) = self.pending_load.get_mut(index) {
            *p = false;
        }
    }

    /// Explicitly sets the HLOD loaded state of chunk `index`.
    pub fn mark_hlod_loaded(&mut self, index: usize, loaded: bool) {
        self.sync_state();
        if let Some(slot) = self.hlod_loaded.get_mut(index) {
            *slot = loaded;
        }
        if let Some(p) = self.pending_hlod_load.get_mut(index) {
            *p = false;
        }
    }

    /// Marks chunk `index` as having an async load in flight (prevents duplicate load queueing and holds HLOD active
    /// until the detail chunk finishes loading).
    pub fn mark_pending(&mut self, index: usize, is_hlod: bool, pending: bool) {
        self.sync_state();
        let vec = if is_hlod { &mut self.pending_hlod_load } else { &mut self.pending_load };
        if let Some(slot) = vec.get_mut(index) {
            *slot = pending;
        }
    }

    /// Number of detail chunks currently marked loaded.
    pub fn loaded_count(&self) -> usize {
        self.loaded.iter().filter(|&&l| l).count()
    }

    /// Number of HLOD proxy chunks currently marked loaded.
    pub fn hlod_loaded_count(&self) -> usize {
        self.hlod_loaded.iter().filter(|&&l| l).count()
    }

    fn effective_thresholds(&self, c: &StreamingChunk) -> (f32, f32) {
        let load = if c.load_distance > 0.0 { c.load_distance } else { self.default_load_distance.max(0.0) };
        let unload = if c.unload_distance > 0.0 { c.unload_distance } else { self.default_unload_distance.max(0.0) };
        (load, unload.max(load))
    }

    fn effective_hlod_thresholds(&self, c: &StreamingChunk) -> Option<(f32, f32)> {
        if c.hlod_scene_path.is_empty() {
            return None;
        }
        let load =
            if c.hlod_load_distance > 0.0 { c.hlod_load_distance } else { self.default_hlod_load_distance.max(0.0) };
        if load <= 0.0 {
            return None;
        }
        let unload = if c.hlod_unload_distance > 0.0 {
            c.hlod_unload_distance
        } else {
            self.default_hlod_unload_distance.max(load)
        };
        Some((load, unload.max(load)))
    }

    /// Computes load/unload operations for `anchor` without mutating internal loaded flags.
    ///
    /// Loads are prioritized closest-first; unloads are prioritized farthest-first.
    /// When a chunk configures an HLOD proxy scene, the HLOD proxy stays active while the full detail chunk is
    /// unloaded and within HLOD distance, and swaps cleanly without duplicate occupancy.
    pub fn evaluate(&self, anchor: Vec3) -> Vec<ChunkOp> {
        if !self.enabled_streaming || self.chunks.is_empty() {
            return Vec::new();
        }
        let load_budget = self.max_loads_per_tick.max(1) as usize;
        let unload_budget = self.max_unloads_per_tick.max(1) as usize;

        let mut to_load: Vec<(usize, f32)> = Vec::new();
        let mut to_unload: Vec<(usize, f32)> = Vec::new();
        let mut hlod_to_load: Vec<(usize, f32)> = Vec::new();
        let mut hlod_to_unload: Vec<(usize, f32)> = Vec::new();

        for (i, c) in self.chunks.iter().enumerate() {
            if c.scene_path.is_empty() && c.hlod_scene_path.is_empty() {
                continue;
            }
            let dist = c.distance_to(anchor);
            let (load_dist, unload_dist) = self.effective_thresholds(c);
            let is_loaded = self.is_loaded(i);
            let is_pending = self.is_pending(i);
            let is_hlod = self.is_hlod_loaded(i);
            let is_hlod_pending = self.is_hlod_pending(i);

            let mut detail_will_load = is_loaded;
            if !c.scene_path.is_empty() {
                if !is_loaded && !is_pending && dist <= load_dist {
                    to_load.push((i, dist));
                    detail_will_load = true;
                } else if is_loaded && dist > unload_dist {
                    to_unload.push((i, dist));
                    detail_will_load = false;
                }
            }

            if let Some((h_load, h_unload)) = self.effective_hlod_thresholds(c) {
                if is_loaded && detail_will_load {
                    // Detail stays resident: drop any leftover HLOD proxy to prevent duplicates.
                    if is_hlod {
                        hlod_to_unload.push((i, dist));
                    }
                } else if detail_will_load {
                    // Detail is being queued now (sync `step` will commit it immediately, async holds HLOD until commit).
                    if is_hlod && !self.async_loading {
                        hlod_to_unload.push((i, dist));
                    }
                } else if !is_hlod && !is_hlod_pending && dist <= h_load {
                    hlod_to_load.push((i, dist));
                } else if is_hlod && dist > h_unload {
                    hlod_to_unload.push((i, dist));
                }
            }
        }

        to_load.sort_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)));
        to_unload.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
        hlod_to_load.sort_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)));
        hlod_to_unload.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));

        let mut ops = Vec::with_capacity(
            to_unload.len().min(unload_budget)
                + to_load.len().min(load_budget)
                + hlod_to_unload.len().min(unload_budget)
                + hlod_to_load.len().min(load_budget),
        );
        for (i, _) in to_unload.into_iter().take(unload_budget) {
            ops.push(ChunkOp::Unload(i));
        }
        for (i, _) in to_load.into_iter().take(load_budget) {
            ops.push(ChunkOp::Load(i));
        }
        for (i, _) in hlod_to_unload.into_iter().take(unload_budget) {
            ops.push(ChunkOp::UnloadHlod(i));
        }
        for (i, _) in hlod_to_load.into_iter().take(load_budget) {
            ops.push(ChunkOp::LoadHlod(i));
        }
        ops
    }

    /// Evaluates streaming operations for `anchor`, commits the state transitions, and returns the ops.
    ///
    /// When `async_loading` is true, load ops mark chunks pending rather than loaded until [`Self::mark_loaded`] /
    /// [`Self::mark_hlod_loaded`] confirms completion.
    pub fn step(&mut self, anchor: Vec3) -> Vec<ChunkOp> {
        self.sync_state();
        self.last_anchor = Some(anchor);
        let ops = self.evaluate(anchor);
        for &op in &ops {
            match op {
                ChunkOp::Load(i) => {
                    if self.async_loading {
                        self.pending_load[i] = true;
                    } else {
                        self.loaded[i] = true;
                    }
                }
                ChunkOp::Unload(i) => {
                    self.loaded[i] = false;
                    self.pending_load[i] = false;
                }
                ChunkOp::LoadHlod(i) => {
                    if self.async_loading {
                        self.pending_hlod_load[i] = true;
                    } else {
                        self.hlod_loaded[i] = true;
                    }
                }
                ChunkOp::UnloadHlod(i) => {
                    self.hlod_loaded[i] = false;
                    self.pending_hlod_load[i] = false;
                }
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
        float(p_range("defaultHlodLoadDistance", 0.0, 100_000.0), self.default_hlod_load_distance);
        float(p_range("defaultHlodUnloadDistance", 0.0, 100_000.0), self.default_hlod_unload_distance);
        float(p_range("originShiftThreshold", 0.0, 100_000.0), self.origin_shift_threshold);
        bool(p("asyncLoading"), self.async_loading);
        custom {
            read => {
                if ar.wants_raw() && !self.chunks.is_empty() {
                    let raw = Json::Array(
                        self.chunks
                            .iter()
                            .map(|c| {
                                let mut obj = json!({
                                    "name": c.name,
                                    "scenePath": c.scene_path,
                                    "center": [c.center.x, c.center.y, c.center.z],
                                    "extents": [c.extents.x, c.extents.y, c.extents.z],
                                    "loadDistance": c.load_distance,
                                    "unloadDistance": c.unload_distance,
                                });
                                if !c.hlod_scene_path.is_empty() {
                                    obj["hlodScenePath"] = json!(c.hlod_scene_path);
                                    obj["hlodLoadDistance"] = json!(c.hlod_load_distance);
                                    obj["hlodUnloadDistance"] = json!(c.hlod_unload_distance);
                                }
                                obj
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
                                    let mut obj = json!({
                                        "name": c.name,
                                        "scenePath": c.scene_path,
                                        "center": [c.center.x, c.center.y, c.center.z],
                                        "extents": [c.extents.x, c.extents.y, c.extents.z],
                                        "loadDistance": c.load_distance,
                                        "unloadDistance": c.unload_distance,
                                    });
                                    if !c.hlod_scene_path.is_empty() {
                                        obj["hlodScenePath"] = json!(c.hlod_scene_path);
                                        obj["hlodLoadDistance"] = json!(c.hlod_load_distance);
                                        obj["hlodUnloadDistance"] = json!(c.hlod_unload_distance);
                                    }
                                    obj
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
                                        let hlod_load = o
                                            .get("hlodLoadDistance")
                                            .and_then(Json::as_f64)
                                            .unwrap_or(self.default_hlod_load_distance as f64)
                                            as f32;
                                        let hlod_unload = o
                                            .get("hlodUnloadDistance")
                                            .and_then(Json::as_f64)
                                            .unwrap_or(self.default_hlod_unload_distance as f64)
                                            as f32;
                                        Some(StreamingChunk {
                                            name: o.get("name").and_then(Json::as_str).unwrap_or("").to_owned(),
                                            scene_path: o.get("scenePath").and_then(Json::as_str).unwrap_or("").to_owned(),
                                            center: v3("center"),
                                            extents: v3("extents"),
                                            load_distance: load.max(0.0),
                                            unload_distance: unload.max(load.max(0.0)),
                                            hlod_scene_path: o
                                                .get("hlodScenePath")
                                                .and_then(Json::as_str)
                                                .unwrap_or("")
                                                .to_owned(),
                                            hlod_load_distance: hlod_load.max(0.0),
                                            hlod_unload_distance: hlod_unload.max(hlod_load.max(0.0)),
                                        })
                                    })
                                    .collect()
                            })
                            .unwrap_or_default();
                        self.loaded.clear();
                        self.hlod_loaded.clear();
                        self.pending_load.clear();
                        self.pending_hlod_load.clear();
                        self.sync_state();
                    }
                }
            }
        };
        on_read {
            self.max_loads_per_tick = self.max_loads_per_tick.max(1);
            self.max_unloads_per_tick = self.max_unloads_per_tick.max(1);
            self.default_load_distance = self.default_load_distance.max(0.0);
            self.default_unload_distance = self.default_unload_distance.max(self.default_load_distance);
            self.default_hlod_load_distance = self.default_hlod_load_distance.max(0.0);
            self.default_hlod_unload_distance = self.default_hlod_unload_distance.max(self.default_hlod_load_distance);
            self.origin_shift_threshold = self.origin_shift_threshold.max(0.0);
        };
    });
}
