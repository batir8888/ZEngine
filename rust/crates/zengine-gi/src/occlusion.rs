//! Occlusion culling data (FR-GFX-10): the space of the static scene cut into cells; for every cell, which
//! occludees (renderers on objects marked Occludee Static) can be seen from somewhere inside it past the occluders
//! (Occluder Static geometry). Rays between points of the cell and points of each occludee's bounds decide it; a
//! renderer seen by any of them is visible from the cell. Cameras outside the cells, and dynamic objects, are never
//! culled by it.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use serde_json::json;
use zengine_assets::AssetDatabase;
use zengine_core::{Json, ObjectId, base64};
use zengine_math::{Aabb, Vec3};
use zengine_scene::components::MeshRenderer;
use zengine_scene::{Scene, static_flags};

use crate::bvh::{Bvh, Triangle};
use crate::trace::Rng;

/// Occlusion data of a scene (a `.occlusion` file next to it).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct OcclusionData {
    pub bounds: Aabb,
    pub cell_size: f32,
    /// Cells along x, y, z (x fastest).
    pub counts: [u32; 3],
    /// The occludees (objects), bit i of a cell's set is occludees[i].
    pub occludees: Vec<ObjectId>,
    /// Per cell, a bit set of the occludees visible from it.
    pub visible: Vec<Vec<u64>>,
}

impl OcclusionData {
    /// The cell holding `p` (None outside the cells).
    pub fn cell_of(&self, p: Vec3) -> Option<usize> {
        let mut idx = [0u32; 3];
        for a in 0..3 {
            let t = (p[a] - self.bounds.min[a]) / self.cell_size.max(1e-4);
            if t < 0.0 || t >= self.counts[a] as f32 {
                return None;
            }
            idx[a] = t as u32;
        }
        Some(((idx[2] * self.counts[1] + idx[1]) * self.counts[0] + idx[0]) as usize)
    }

    /// Whether occludee number `i` can be seen from `cell`.
    pub fn is_visible(&self, cell: usize, i: usize) -> bool {
        self.visible.get(cell).and_then(|w| w.get(i / 64)).is_none_or(|w| w >> (i % 64) & 1 == 1)
    }

    pub fn to_json(&self) -> Json {
        let words: Vec<u8> = self.visible.iter().flatten().flat_map(|w| w.to_le_bytes()).collect();
        json!({
            "format": "zengine.occlusion",
            "version": 1,
            "min": [self.bounds.min.x, self.bounds.min.y, self.bounds.min.z],
            "max": [self.bounds.max.x, self.bounds.max.y, self.bounds.max.z],
            "cellSize": self.cell_size,
            "counts": self.counts,
            "occludees": self.occludees,
            "visible": base64::encode(&words),
        })
    }

    pub fn from_json(j: &Json) -> Option<OcclusionData> {
        if j.get("format").and_then(Json::as_str) != Some("zengine.occlusion") {
            return None;
        }
        let v3 = |k: &str| -> Option<Vec3> {
            let a = j.get(k)?.as_array()?;
            let f = |i: usize| a.get(i).and_then(Json::as_f64).map(|x| x as f32);
            Some(Vec3::new(f(0)?, f(1)?, f(2)?))
        };
        let counts: Vec<u32> = j.get("counts")?.as_array()?.iter().filter_map(Json::as_u64).map(|c| c as u32).collect();
        if counts.len() != 3 {
            return None;
        }
        let occludees: Vec<ObjectId> =
            j.get("occludees")?.as_array()?.iter().filter_map(Json::as_u64).map(|o| o as ObjectId).collect();
        let per_cell = occludees.len().div_ceil(64);
        let words: Vec<u64> = base64::decode(j.get("visible")?.as_str()?)
            .as_chunks::<8>()
            .0
            .iter()
            .map(|b| u64::from_le_bytes(*b))
            .collect();
        let cells = (counts[0] * counts[1] * counts[2]) as usize;
        if words.len() != cells * per_cell {
            return None;
        }
        Some(OcclusionData {
            bounds: Aabb { min: v3("min")?, max: v3("max")? },
            cell_size: j.get("cellSize")?.as_f64()? as f32,
            counts: [counts[0], counts[1], counts[2]],
            occludees,
            visible: if per_cell == 0 {
                vec![Vec::new(); cells]
            } else {
                words.chunks(per_cell).map(<[u64]>::to_vec).collect()
            },
        })
    }
}

/// What an occlusion bake needs from the scene: occluder triangles, occludee bounds, the space to cover.
pub struct OcclusionScene {
    pub occluders: Bvh,
    pub occludees: Vec<(ObjectId, Aabb)>,
    pub bounds: Aabb,
}

impl OcclusionScene {
    /// Occluders: rigid MeshRenderers on objects marked Occluder Static; occludees: those marked Occludee Static.
    /// The cells cover all of them.
    pub fn from_scene(db: &mut AssetDatabase, scene: &Scene) -> OcclusionScene {
        let mut tris = Vec::new();
        let mut occludees = Vec::new();
        let mut bounds = Aabb::default();
        for (id, mr) in scene.iter::<MeshRenderer>() {
            let Some(go) = scene.component_owner(id) else { continue };
            let flags = scene.get(go).map_or(0, |g| g.static_flags);
            if flags & (static_flags::OCCLUDER | static_flags::OCCLUDEE) == 0 || !scene.active_in_hierarchy(go) {
                continue;
            }
            let Some(mesh) = db.load_mesh(&mr.mesh) else { continue };
            let world = scene.local_to_world(go);
            let pts: Vec<Vec3> = mesh.vertices.iter().map(|v| world.transform_point(v.position)).collect();
            let b = Aabb::from_points(pts.iter().copied());
            bounds.encapsulate(&b);
            if flags & static_flags::OCCLUDER != 0 && !mesh.is_skinned() {
                for t in mesh.indices.as_chunks::<3>().0 {
                    tris.push(Triangle { p: t.map(|i| pts[i as usize]) });
                }
            }
            if flags & static_flags::OCCLUDEE != 0 {
                occludees.push((go, b));
            }
        }
        OcclusionScene { occluders: Bvh::new(tris), occludees, bounds }
    }
}

/// Where a ray from `o` along `d` enters box `b` (0 when `o` is inside).
fn entry(b: &Aabb, o: Vec3, d: Vec3) -> f32 {
    let mut t0 = 0.0f32;
    for a in 0..3 {
        if d[a].abs() < 1e-9 {
            continue;
        }
        let (n, f) = ((b.min[a] - o[a]) / d[a], (b.max[a] - o[a]) / d[a]);
        t0 = t0.max(n.min(f));
    }
    t0
}

/// Points of a box to aim rays at: corners, face centres and the centre, slightly inside.
fn box_points(b: &Aabb) -> Vec<Vec3> {
    let c = b.center();
    let h = (b.max - b.min) * 0.49;
    let mut out = vec![c];
    for x in [-1.0f32, 1.0] {
        for y in [-1.0f32, 1.0] {
            for z in [-1.0f32, 1.0] {
                out.push(c + Vec3::new(h.x * x, h.y * y, h.z * z));
            }
        }
    }
    for a in 0..3 {
        for s in [-1.0f32, 1.0] {
            let mut d = Vec3::ZERO;
            d[a] = h[a] * s;
            out.push(c + d);
        }
    }
    out
}

/// An occlusion bake on a background thread (cells on all cores); progress, cancel, the result when done.
pub struct OcclusionJob {
    state: Arc<OcclusionState>,
    thread: Option<std::thread::JoinHandle<()>>,
}

struct OcclusionState {
    cancel: AtomicBool,
    progress: AtomicU32,
    result: Mutex<Option<Arc<OcclusionData>>>,
}

impl OcclusionJob {
    /// Bakes `scene` with cells of `cell_size` (at most 64 along an axis) and `samples` points per cell.
    pub fn start(scene: OcclusionScene, cell_size: f32, samples: u32) -> OcclusionJob {
        let state = Arc::new(OcclusionState {
            cancel: AtomicBool::new(false),
            progress: AtomicU32::new(0),
            result: Mutex::new(None),
        });
        let s = state.clone();
        let thread = std::thread::spawn(move || {
            if let Some(d) = bake(&scene, cell_size, samples, &s) {
                *s.result.lock().unwrap_or_else(|e| e.into_inner()) = Some(Arc::new(d));
            }
            s.progress.store(1000, Ordering::Relaxed);
        });
        OcclusionJob { state, thread: Some(thread) }
    }

    pub fn cancel(&self) {
        self.state.cancel.store(true, Ordering::SeqCst);
    }

    pub fn is_running(&self) -> bool {
        self.thread.as_ref().is_some_and(|t| !t.is_finished())
    }

    /// 0..1 of the cells.
    pub fn progress(&self) -> f32 {
        self.state.progress.load(Ordering::Relaxed) as f32 / 1000.0
    }

    /// The data once done (None while running or when cancelled).
    pub fn take_result(&mut self) -> Option<Arc<OcclusionData>> {
        self.state.result.lock().unwrap_or_else(|e| e.into_inner()).take()
    }

    pub fn wait(&mut self) {
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl Drop for OcclusionJob {
    fn drop(&mut self) {
        self.cancel();
        self.wait();
    }
}

fn bake(scene: &OcclusionScene, cell_size: f32, samples: u32, state: &OcclusionState) -> Option<OcclusionData> {
    let mut bounds = scene.bounds;
    if !bounds.is_valid() {
        return Some(OcclusionData::default());
    }
    let ext = bounds.max - bounds.min;
    let size = cell_size.max(ext.x.max(ext.y).max(ext.z) / 64.0).max(0.1);
    let counts = [0, 1, 2].map(|a| ((ext[a] / size).ceil() as u32).max(1));
    bounds.max = bounds.min + Vec3::new(counts[0] as f32, counts[1] as f32, counts[2] as f32) * size;
    let cells = (counts[0] * counts[1] * counts[2]) as usize;
    let words = scene.occludees.len().div_ceil(64);
    let targets: Vec<Vec<Vec3>> = scene.occludees.iter().map(|(_, b)| box_points(b)).collect();
    let next = AtomicUsize::new(0);
    let done = AtomicUsize::new(0);
    let workers = std::thread::available_parallelism().map_or(4, |n| n.get()).max(1);
    let mut visible: Vec<Vec<u64>> = vec![vec![0; words]; cells];
    let results: Vec<Vec<(usize, Vec<u64>)>> = std::thread::scope(|sc| {
        let handles: Vec<_> = (0..workers)
            .map(|_| {
                sc.spawn(|| {
                    let mut out = Vec::new();
                    while !state.cancel.load(Ordering::Relaxed) {
                        let c = next.fetch_add(1, Ordering::Relaxed);
                        if c >= cells {
                            break;
                        }
                        let (x, y, z) = (
                            c as u32 % counts[0],
                            (c as u32 / counts[0]) % counts[1],
                            c as u32 / (counts[0] * counts[1]),
                        );
                        let lo = bounds.min + Vec3::new(x as f32, y as f32, z as f32) * size;
                        let mut rng = Rng::new(c as u64 + 1);
                        let points: Vec<Vec3> = (0..samples.max(1))
                            .map(|_| lo + Vec3::new(rng.float(), rng.float(), rng.float()) * size)
                            .collect();
                        let mut bits = vec![0u64; words];
                        for (i, t) in targets.iter().enumerate() {
                            let b = &scene.occludees[i].1;
                            // Seen when nothing is in the way before the ray enters the occludee's bounds (its own
                            // surfaces do not hide it).
                            let seen = points.iter().any(|&p| {
                                t.iter().any(|&q| {
                                    let d = q - p;
                                    let len = d.length();
                                    if len < 1e-4 {
                                        return true;
                                    }
                                    let dir = d * (1.0 / len);
                                    let reach = entry(b, p, dir);
                                    reach <= 1e-3 || !scene.occluders.occluded(p, dir, reach - 1e-3)
                                })
                            });
                            if seen {
                                bits[i / 64] |= 1 << (i % 64);
                            }
                        }
                        out.push((c, bits));
                        let n = done.fetch_add(1, Ordering::Relaxed) + 1;
                        state.progress.store((n * 999 / cells) as u32, Ordering::Relaxed);
                    }
                    out
                })
            })
            .collect();
        handles.into_iter().map(|h| h.join().unwrap_or_default()).collect()
    });
    if state.cancel.load(Ordering::SeqCst) {
        return None;
    }
    let mut map: HashMap<usize, Vec<u64>> = HashMap::new();
    for (c, bits) in results.into_iter().flatten() {
        map.insert(c, bits);
    }
    for (c, v) in visible.iter_mut().enumerate() {
        if let Some(b) = map.remove(&c) {
            *v = b;
        }
    }
    Some(OcclusionData {
        bounds,
        cell_size: size,
        counts,
        occludees: scene.occludees.iter().map(|o| o.0).collect(),
        visible,
    })
}

/// Occlusion data by asset reference, read again when its file changes.
static CACHE: Mutex<Option<(String, u64, Arc<OcclusionData>)>> = Mutex::new(None);

/// The occlusion data of asset `r` (a `.occlusion` file), cached until the file changes.
pub fn load(db: &AssetDatabase, r: &str) -> Option<Arc<OcclusionData>> {
    if r.is_empty() {
        return None;
    }
    let path = db.absolute_path(&db.path_from_ref(r));
    let stamp = zengine_assets::import::file_stamp(&path);
    if stamp == 0 {
        return None;
    }
    let mut c = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((cr, cs, d)) = c.as_ref()
        && cr == r
        && *cs == stamp
    {
        return Some(d.clone());
    }
    let text = zengine_core::files::read_text_file(&path).ok()?;
    let data = Arc::new(OcclusionData::from_json(&serde_json::from_str(&text).ok()?)?);
    *c = Some((r.to_owned(), stamp, data.clone()));
    Some(data)
}
