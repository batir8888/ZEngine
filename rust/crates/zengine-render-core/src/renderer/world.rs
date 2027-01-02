//! Extracted render world (`RenderWorld`, backlog A-7): a `Send + Sync` snapshot of everything views and GPU passes
//! read from `Scene` (settings, lights, reflection probes, GI probe biases, LOD groups, entity instance batches, 2D
//! sprites/tilemaps/lights/shadow casters, particle systems, visual effects, and object names while capturing).
//!
//! Populated once in the world-update phase (`RenderWorld::extract`) so that view preparation and command recording
//! never borrow `&Scene`.

use std::sync::Arc;

use zengine_assets::AssetDatabase;
use zengine_core::{FastMap, FastSet, Json, ObjectId};
use zengine_math::{Aabb, Color, DEG2RAD, Mat4, Vec3, clamp};
use zengine_scene::components::{
    Grid, Light, Light2D, LodGroup, Particle, ParticleSystem, ProbeVolume, ReflectionProbe, ShadowCaster2D,
    SortingGroup, SpriteRenderer, Tilemap, TilemapCollider2D, TilemapRenderer, VisualEffect, grid_of,
};
use zengine_scene::{INSTANCE_CHUNK, Scene, SceneSettings};
use zengine_tilemap::{Resolved, cached_cells, library};

use super::{LightInfo, ViewParams};
use crate::sprites::LodState;

/// Snapshot of one entity instance batch (for motion vectors and real-time GI raytracing).
pub(crate) struct WorldInstanceBatch {
    pub mesh: String,
    pub material: String,
    pub matrices: Arc<Vec<Mat4>>,
    pub stamps: Vec<u64>,
}

/// Extracted enabled reflection probe with its world capture position and influence box.
pub(crate) struct WorldReflectionProbe {
    pub cid: ObjectId,
    pub go: ObjectId,
    pub probe: ReflectionProbe,
    pub pos: Vec3,
    pub bounds: Aabb,
}

/// Extracted enabled LOD group with its world center, reference size, levels and thresholds.
pub(crate) struct WorldLodGroup {
    pub cid: ObjectId,
    pub center: Vec3,
    pub size: f32,
    pub cross_fade: bool,
    pub fade_width: f32,
    pub levels: Vec<Vec<ObjectId>>,
    pub heights: Vec<f32>,
}

/// Cached resolved cells and cell tints of a tilemap (rebuilt only when revision or tile library changes).
pub(crate) struct WorldTilemapCells {
    pub cells: FastMap<i64, Color>,
    pub resolved: FastMap<i64, Resolved>,
}

/// Extracted tilemap renderer data for a 2D view.
pub(crate) struct WorldTilemap {
    pub sorting_layer: String,
    pub map_id: ObjectId,
    pub revision: u64,
    pub grid: Grid,
    pub color: Color,
    pub anchor: Vec3,
    pub animation_frame_rate: f32,
    pub point_filter: bool,
    pub data: Arc<WorldTilemapCells>,
}

/// Payload of a 2D item (sprite or tilemap).
pub(crate) enum World2dKind {
    Sprite(SpriteRenderer),
    Tilemap(WorldTilemap),
}

/// One enabled, active 2D drawable (SpriteRenderer or TilemapRenderer) in scene creation order.
pub(crate) struct World2dItem {
    pub go: ObjectId,
    pub cid: ObjectId,
    pub layer: i32,
    pub world: Mat4,
    pub pos: Vec3,
    pub sorting_group: Option<(String, i32)>,
    pub sorting_order: i32,
    pub kind: World2dKind,
}

pub(super) type Sort2dKey = (i32, i32, i32, i32, u32, usize);

/// Reclaim strings from the previous snapshot, even when the item at this index has changed.
fn snapshot_text(src: &str, previous: Option<&mut String>) -> String {
    let Some(text) = previous else { return src.to_owned() };
    if text != src {
        src.clone_into(text);
    }
    std::mem::take(text)
}

fn snapshot_sprite(src: &SpriteRenderer, old: Option<&mut World2dItem>) -> SpriteRenderer {
    let Some(World2dItem { kind: World2dKind::Sprite(sp), .. }) = old else { return src.clone() };
    SpriteRenderer {
        sprite: snapshot_text(&src.sprite, Some(&mut sp.sprite)),
        material: snapshot_text(&src.material, Some(&mut sp.material)),
        sorting_layer: snapshot_text(&src.sorting_layer, Some(&mut sp.sorting_layer)),
        ..*src
    }
}

/// Extracted enabled 2D light.
pub(crate) struct WorldLight2d {
    pub world: Mat4,
    pub pos: Vec3,
    pub light: Light2D,
}

type ShadowPolygons = Arc<Vec<Vec<[f32; 2]>>>;

/// Extracted enabled 2D shadow caster (with optional fallback sprite or cached tilemap polygons when the caster has
/// no explicit polygon).
pub(crate) struct WorldShadowCaster2d {
    pub go: ObjectId,
    pub world: Mat4,
    pub caster: ShadowCaster2D,
    pub fallback_sprite: Option<(ObjectId, SpriteRenderer)>,
    pub fallback_tilemap_polygons: ShadowPolygons,
}

/// Extracted enabled, non-empty particle system (compact render fields + recycled `Vec<Particle>` buffer, G-14.4).
pub(crate) struct WorldParticleSystem {
    pub go: ObjectId,
    pub layer: i32,
    pub world: Mat4,
    pub bounds: Aabb,
    pub texture: String,
    pub size_end: f32,
    pub world_space: bool,
    pub blend: i32,
    pub particles: Vec<Particle>,
}

/// Extracted enabled GPU-simulated particle system drawn via compute compaction + indirect draw.
pub(crate) struct WorldGpuParticleSystem {
    pub cid: ObjectId,
    pub go: ObjectId,
    pub layer: i32,
    pub world: Mat4,
    pub texture: String,
    pub start_color: Color,
    pub end_color: Color,
    pub size_end: f32,
    pub world_space: bool,
    pub blend: i32,
    pub soft_particles: f32,
    pub stretch_billboard: f32,
}

/// Cached parsed LOD group data keyed by config fingerprint and transform versions (`G-14.4`).
struct CachedLodGroup {
    config_hash: u64,
    root_tf_ver: u32,
    bound_objs: Vec<(ObjectId, u32)>,
    data: WorldLodGroup,
}

/// Extracted enabled visual effect.
pub(crate) struct WorldVisualEffect {
    pub cid: ObjectId,
    pub go: ObjectId,
    pub layer: i32,
    pub world: Mat4,
    pub effect: VisualEffect,
}

/// Full `Send + Sync` render world extracted from a `Scene` before preparing views or recording GPU commands.
#[derive(Default)]
pub struct RenderWorld {
    pub scene_uid: u64,
    pub settings: SceneSettings,
    /// Unready terrains / skinned renderers skipped during this update.
    pub left_out: FastSet<ObjectId>,
    /// Object names by id, populated only while Frame Debugger capture is active.
    pub names: FastMap<ObjectId, String>,
    /// Entity instance batches (incrementally synced on `move_instances`).
    pub(crate) instances: Vec<WorldInstanceBatch>,
    pub instances_version: u64,
    pub instances_moved: u64,
    /// True when [`Self::instances`] is up to date for the current [`Self::extract`] call.
    pub has_instances: bool,
    /// Enabled, active real-time 3D lights (directional / point / spot).
    pub(super) lights: Vec<LightInfo>,
    /// `ProbeVolume::normal_bias` by owner GameObject id.
    pub probe_biases: FastMap<ObjectId, f32>,
    /// Enabled, active reflection probes.
    pub(crate) reflection_probes: Vec<WorldReflectionProbe>,
    /// Enabled, active LOD groups.
    pub(crate) lod_groups: Vec<WorldLodGroup>,
    /// Enabled, active 2D sprites and tilemaps in scene creation order.
    pub(crate) items_2d: Vec<World2dItem>,
    /// Enabled, active 2D lights.
    pub(crate) lights_2d: Vec<WorldLight2d>,
    /// Enabled, active 2D shadow casters.
    pub(crate) shadow_casters_2d: Vec<WorldShadowCaster2d>,
    /// Enabled, active, non-empty CPU particle systems.
    pub(crate) particles: Vec<WorldParticleSystem>,
    /// Enabled, active GPU-simulated particle systems.
    pub(crate) gpu_particles: Vec<WorldGpuParticleSystem>,
    /// Enabled, active visual effects.
    pub(crate) effects: Vec<WorldVisualEffect>,
    /// Cache of tilemap cells/resolved entries keyed by TilemapRenderer id: (map_id, revision, tile_gen, data).
    tilemap_cache: FastMap<ObjectId, (ObjectId, u64, u64, Arc<WorldTilemapCells>)>,
    /// Cache of parsed `LodGroup` levels/bounds keyed by component id (`G-14.4`).
    lod_cache: FastMap<ObjectId, CachedLodGroup>,
    lod_structure_ver: u64,
    lod_assets_epoch: u64,
    /// Cache of fallback 2D shadow tilemap polygons keyed by `go` -> `(key_hash, polygons)` (`G-14.4`).
    shadow_tilemap_cache: FastMap<ObjectId, (u64, ShadowPolygons)>,
    /// Recycled `Vec<Particle>` buffers reused across `extract` calls (`G-14.4`).
    particle_pool: Vec<Vec<Particle>>,
}

// Compile-time guarantee: RenderWorld can move to and be shared across worker / render threads (A-1 / A-7).
const _: () = {
    fn assert_send_sync<T: Send + Sync>() {}
    let _ = assert_send_sync::<RenderWorld>;
};

fn subtree(scene: &Scene, go: ObjectId, out: &mut Vec<ObjectId>) {
    let mut stack = vec![go];
    while let Some(g) = stack.pop() {
        out.push(g);
        stack.extend(scene.transform(g).children().iter().copied());
    }
}

impl RenderWorld {
    /// Name of object `go` (non-empty only when extracted with `capturing == true`).
    pub fn name_of(&self, go: ObjectId) -> &str {
        self.names.get(&go).map_or("", String::as_str)
    }

    /// Extracts all scene data needed by view preparation and command recording into `self`.
    /// `need_instances`: copy entity batch matrices only when motion vectors (TAA/FSR) or real-time GI probes need them.
    pub fn extract(&mut self, db: &mut AssetDatabase, scene: &mut Scene, capturing: bool, need_instances: bool) {
        let uid = scene.uid();
        if self.scene_uid != uid {
            self.scene_uid = uid;
            self.instances.clear();
            self.instances_version = u64::MAX;
            self.instances_moved = u64::MAX;
            self.tilemap_cache.clear();
            self.lod_cache.clear();
            self.shadow_tilemap_cache.clear();
        }
        // Keep tilemap caches resolved before snapshotting cells.
        crate::tilemaps::resolve_tilemaps(db, scene);
        // Ensure world transforms are fresh before reading positions/matrices.
        scene.update_world_matrices();

        self.settings = scene.settings.clone();
        self.left_out.clear();

        // 1. Object names (only while capturing for Frame Debugger).
        self.names.clear();
        if capturing {
            for &go in scene.objects() {
                if let Some(obj) = scene.get(go) {
                    self.names.insert(go, obj.name.clone());
                }
            }
        }

        // 2. Entity instance batches (only when TAA/FSR motion vectors or real-time RC probes read them).
        if need_instances {
            self.extract_instances(scene);
        } else {
            self.has_instances = false;
        }

        // 3. Real-time 3D lights.
        self.extract_lights(scene);

        // 4. ProbeVolume normal biases for baked GI.
        self.probe_biases.clear();
        for &cid in scene.view::<ProbeVolume>().iter() {
            if let (Some(go), Some(v)) = (scene.component_owner(cid), scene.get_as::<ProbeVolume>(cid)) {
                self.probe_biases.insert(go, v.normal_bias);
            }
        }

        // 5. Reflection probes.
        self.reflection_probes.clear();
        for &cid in scene.view::<ReflectionProbe>().iter() {
            let Some(go) = scene.component_owner(cid) else { continue };
            let Some(e) = scene.component(cid) else { continue };
            if !e.enabled || !scene.active_in_hierarchy(go) {
                continue;
            }
            let Some(p) = e.data.downcast_ref::<ReflectionProbe>() else { continue };
            let pos = scene.position(go);
            let half = Vec3::new(p.size.x.abs(), p.size.y.abs(), p.size.z.abs()) * 0.5;
            let c = pos + p.center;
            let bounds = Aabb { min: c - half, max: c + half };
            self.reflection_probes.push(WorldReflectionProbe { cid, go, probe: p.clone(), pos, bounds });
        }

        // 6. LOD groups (computes world bounds once here, avoiding &mut Scene during views).
        self.extract_lod_groups(db, scene);

        // 7. 2D sprites, tilemaps, 2D lights, 2D shadow casters.
        self.extract_2d(db, scene);

        // 8. Particle systems (recycle particle Vecs and copy only render fields, G-14.4).
        for mut old in self.particles.drain(..) {
            old.particles.clear();
            self.particle_pool.push(old.particles);
        }
        self.gpu_particles.clear();
        for &cid in scene.view::<ParticleSystem>().iter() {
            let Some(go) = scene.component_owner(cid) else { continue };
            if !scene.component(cid).is_some_and(|e| e.enabled) || !scene.active_in_hierarchy(go) {
                continue;
            }
            let sys = scene.get_as::<ParticleSystem>(cid).expect("found");
            if sys.gpu_simulation {
                let layer = scene.get(go).map_or(0, |g| g.layer);
                let world = scene.local_to_world(go);
                self.gpu_particles.push(WorldGpuParticleSystem {
                    cid,
                    go,
                    layer,
                    world,
                    texture: sys.texture.clone(),
                    start_color: sys.start_color,
                    end_color: sys.end_color,
                    size_end: sys.size_end,
                    world_space: sys.world_space,
                    blend: sys.blend,
                    soft_particles: sys.soft_particles,
                    stretch_billboard: sys.stretch_billboard,
                });
                continue;
            }
            if sys.particles.is_empty() {
                continue;
            }
            let layer = scene.get(go).map_or(0, |g| g.layer);
            let world = scene.local_to_world(go);
            let mut particles = self.particle_pool.pop().unwrap_or_default();
            particles.extend_from_slice(&sys.particles);
            let max_size_mul = sys.size_end.max(1.0);
            let mut bounds = Aabb::default();
            for p in &particles {
                let c = if sys.world_space { p.position } else { world.transform_point(p.position) };
                let r = 0.71 * p.size.abs() * max_size_mul;
                let ext = Vec3::new(r, r, r);
                bounds.encapsulate_point(c - ext);
                bounds.encapsulate_point(c + ext);
            }
            self.particles.push(WorldParticleSystem {
                go,
                layer,
                world,
                bounds,
                texture: sys.texture.clone(),
                size_end: sys.size_end,
                world_space: sys.world_space,
                blend: sys.blend,
                particles,
            });
        }

        // 9. Visual effects.
        self.effects.clear();
        for &cid in scene.view::<VisualEffect>().iter() {
            let (Some(go), Some(e)) = (scene.component_owner(cid), scene.component(cid)) else { continue };
            if !e.enabled || !scene.active_in_hierarchy(go) {
                continue;
            }
            let Some(ve) = e.data.downcast_ref::<VisualEffect>() else { continue };
            let layer = scene.get(go).map_or(0, |g| g.layer);
            self.effects.push(WorldVisualEffect {
                cid,
                go,
                layer,
                world: scene.local_to_world(go),
                effect: ve.clone(),
            });
        }
    }

    /// Extracts or incrementally updates entity instance matrices when TAA or real-time probes need them.
    pub fn extract_instances(&mut self, scene: &Scene) {
        self.has_instances = true;
        let ver = scene.instances_version();
        let moved = scene.instances_moved();
        if self.instances_version != ver {
            self.instances = scene
                .instances()
                .iter()
                .enumerate()
                .map(|(k, b)| WorldInstanceBatch {
                    mesh: b.mesh.clone(),
                    material: b.material.clone(),
                    matrices: Arc::new(b.matrices.clone()),
                    stamps: scene.instance_stamps(k).to_vec(),
                })
                .collect();
            self.instances_version = ver;
            self.instances_moved = moved;
        } else if self.instances_moved != moved {
            for (k, (src, dst)) in scene.instances().iter().zip(&mut self.instances).enumerate() {
                let stamps = scene.instance_stamps(k);
                let any_moved = stamps.iter().any(|&s| s > self.instances_moved);
                if dst.matrices.len() == src.matrices.len() {
                    if any_moved {
                        let mats = Arc::make_mut(&mut dst.matrices);
                        for (c, &s) in stamps.iter().enumerate() {
                            if s > self.instances_moved {
                                let range = c * INSTANCE_CHUNK..((c + 1) * INSTANCE_CHUNK).min(mats.len());
                                mats[range.clone()].copy_from_slice(&src.matrices[range]);
                            }
                        }
                    }
                } else {
                    dst.matrices = Arc::new(src.matrices.clone());
                }
                if any_moved || dst.stamps.len() != stamps.len() {
                    dst.stamps.clear();
                    dst.stamps.extend_from_slice(stamps);
                }
            }
            self.instances_moved = moved;
        }
    }

    fn extract_lights(&mut self, scene: &Scene) {
        self.lights.clear();
        let inv_sq = scene.settings.light_falloff == 1;
        for (id, l) in scene.iter::<Light>() {
            let go = scene.component_owner(id).expect("live component");
            if !scene.component(id).is_some_and(|e| e.enabled)
                || !scene.active_in_hierarchy(go)
                || l.lightmapping == 2
                || l.light_type >= 3
            {
                continue;
            }
            let (cos_half, cos_inner) = l.spot_cosines();
            self.lights.push(LightInfo {
                id: Some(id),
                light_type: l.light_type,
                pos: scene.position(go),
                dir: scene.forward(go),
                color: Color::rgba(l.color.r * l.intensity, l.color.g * l.intensity, l.color.b * l.intensity, 1.0),
                range: l.range,
                cos_half,
                cos_inner,
                inverse_square: inv_sq,
                shadows: l.shadows,
                strength: l.shadow_strength,
                bias: l.shadow_bias,
                spot_half: clamp(l.spot_angle * 0.5, 0.5, 85.0) * DEG2RAD,
                slice: -1,
                texel_per_dist: 0.0,
                soft: if l.light_type == 0 {
                    (l.shadow_angle.clamp(0.0, 90.0) * 0.5 * DEG2RAD).tan()
                } else {
                    l.shadow_radius.max(0.0)
                },
            });
        }
    }

    fn extract_lod_groups(&mut self, db: &mut AssetDatabase, scene: &mut Scene) {
        use std::hash::{Hash, Hasher};
        self.lod_groups.clear();
        let groups: Vec<ObjectId> = scene.view::<LodGroup>().to_vec();
        if groups.is_empty() {
            self.lod_cache.clear();
            return;
        }
        let structure_ver = scene.structure_version();
        let assets_epoch = db.resolve_epoch();
        if self.lod_structure_ver != structure_ver || self.lod_assets_epoch != assets_epoch {
            self.lod_cache.clear();
            self.lod_structure_ver = structure_ver;
            self.lod_assets_epoch = assets_epoch;
        }
        let mut live_ids: FastSet<ObjectId> = FastSet::default();
        for id in groups {
            let go = scene.component_owner(id).expect("live");
            if !scene.component(id).is_some_and(|e| e.enabled) || !scene.active_in_hierarchy(go) {
                continue;
            }
            live_ids.insert(id);
            let root_tf_ver = scene.transform(go).version();
            // Hash LodGroup config by reference (zero JSON clone, zero subtree walk on cache hit, G-14.4).
            let config_hash = {
                let lg = scene.get_as::<LodGroup>(id).expect("found");
                let Some(arr) = lg.lods.as_array().filter(|a| !a.is_empty()) else { continue };
                let mut h = rustc_hash::FxHasher::default();
                lg.size.to_bits().hash(&mut h);
                lg.cross_fade.hash(&mut h);
                lg.fade_width.to_bits().hash(&mut h);
                arr.len().hash(&mut h);
                for l in arr {
                    let height = clamp(l.get("height").and_then(Json::as_f64).unwrap_or(0.0) as f32, 0.0, 1.0);
                    height.to_bits().hash(&mut h);
                    let rs = l.get("renderers").and_then(Json::as_array);
                    rs.map_or(0, Vec::len).hash(&mut h);
                    for r in rs.into_iter().flatten() {
                        r.get("$ref").and_then(Json::as_u64).unwrap_or(0).hash(&mut h);
                    }
                }
                h.finish()
            };
            if let Some(cached) = self.lod_cache.get(&id)
                && cached.config_hash == config_hash
                && cached.root_tf_ver == root_tf_ver
                && cached.bound_objs.iter().all(|&(o, v)| scene.is_alive(o) && scene.transform(o).version() == v)
            {
                self.lod_groups.push(WorldLodGroup {
                    cid: cached.data.cid,
                    center: cached.data.center,
                    size: cached.data.size,
                    cross_fade: cached.data.cross_fade,
                    fade_width: cached.data.fade_width,
                    levels: cached.data.levels.clone(),
                    heights: cached.data.heights.clone(),
                });
                continue;
            }
            let (size_setting, cross_fade, fade_width, levels, heights) = {
                let lg = scene.get_as::<LodGroup>(id).expect("found");
                let Some(arr) = lg.lods.as_array().filter(|a| !a.is_empty()) else { continue };
                let mut levels: Vec<Vec<ObjectId>> = Vec::with_capacity(arr.len());
                let mut heights = Vec::with_capacity(arr.len());
                for l in arr {
                    let mut objs = Vec::new();
                    for r in l.get("renderers").and_then(Json::as_array).into_iter().flatten() {
                        let rid = r.get("$ref").and_then(Json::as_u64).unwrap_or(0) as ObjectId;
                        if rid != 0 && scene.is_alive(rid) {
                            subtree(scene, rid, &mut objs);
                        }
                    }
                    levels.push(objs);
                    heights.push(clamp(l.get("height").and_then(Json::as_f64).unwrap_or(0.0) as f32, 0.0, 1.0));
                }
                (lg.size, lg.cross_fade, lg.fade_width, levels, heights)
            };
            let mut bounds = Aabb::default();
            let mut bound_objs = Vec::new();
            for lv in &levels {
                for &o in lv {
                    bound_objs.push((o, scene.transform(o).version()));
                    if let Some(b) = zengine_assets::object_bounds(db, scene, o) {
                        bounds.encapsulate(&b);
                    }
                }
                if bounds.is_valid() {
                    break;
                }
            }
            let center = if bounds.is_valid() { bounds.center() } else { scene.position(go) };
            let size = if size_setting > 0.0 {
                size_setting
            } else if bounds.is_valid() {
                let e = bounds.extents();
                e.x.max(e.y).max(e.z) * 2.0
            } else {
                1.0
            };
            let data = WorldLodGroup {
                cid: id,
                center,
                size,
                cross_fade,
                fade_width,
                levels: levels.clone(),
                heights: heights.clone(),
            };
            self.lod_cache.insert(id, CachedLodGroup { config_hash, root_tf_ver, bound_objs, data });
            self.lod_groups.push(WorldLodGroup { cid: id, center, size, cross_fade, fade_width, levels, heights });
        }
        if self.lod_cache.len() > live_ids.len() {
            self.lod_cache.retain(|k, _| live_ids.contains(k));
        }
    }

    fn extract_2d(&mut self, db: &mut AssetDatabase, scene: &Scene) {
        let mut written = 0;
        self.lights_2d.clear();
        self.shadow_casters_2d.clear();

        let sprites = scene.entries::<SpriteRenderer>();
        let tilemaps = scene.entries::<TilemapRenderer>();
        if !sprites.is_empty() || !tilemaps.is_empty() {
            // Both columns already follow object creation order. Merge them without a set
            // of sprite owners or a second sort. The first component of each type wins.
            let (mut prev_sp, mut prev_tm) = (None, None);
            let mut sprites = sprites.filter(|e| prev_sp.replace(e.owner) != Some(e.owner) && e.enabled).peekable();
            let mut tilemaps = tilemaps.filter(|e| prev_tm.replace(e.owner) != Some(e.owner) && e.enabled).peekable();
            let has_groups = !scene.view::<SortingGroup>().is_empty();
            let tile_gen = library::generation();
            let mut live_tilemaps = FastSet::default();
            let created = |go| scene.get(go).map_or(0, |g| g.creation_index());
            loop {
                let take_sprite = match (sprites.peek(), tilemaps.peek()) {
                    (None, None) => break,
                    (None, Some(_)) => false,
                    (Some(_), None) => true,
                    (Some(sp), Some(tm)) if sp.owner == tm.owner => {
                        tilemaps.next();
                        true
                    }
                    (Some(sp), Some(tm)) => created(sp.owner) <= created(tm.owner),
                };
                let (go, cid, sprite) = if take_sprite {
                    let sp = sprites.next().expect("peeked a sprite");
                    (sp.owner, sp.id, Some(&sp.data))
                } else {
                    let tm = tilemaps.next().expect("peeked a tilemap");
                    (tm.owner, tm.id, None)
                };
                if !scene.active_in_hierarchy(go) {
                    continue;
                }
                let layer = scene.get(go).map_or(0, |g| g.layer);
                let world = scene.local_to_world(go);
                let pos = scene.position(go);
                let sorting_group = if has_groups {
                    let mut t = Some(go);
                    let mut found = None;
                    while let Some(g) = t {
                        if let Some(gid) = scene.find_component::<SortingGroup>(g)
                            && scene.component(gid).is_some_and(|e| e.enabled)
                        {
                            let sg = scene.get_as::<SortingGroup>(gid).expect("found");
                            let previous = self
                                .items_2d
                                .get_mut(written)
                                .and_then(|item| item.sorting_group.as_mut())
                                .map(|g| &mut g.0);
                            found = Some((snapshot_text(&sg.sorting_layer, previous), sg.sorting_order));
                            break;
                        }
                        t = scene.transform(g).parent();
                    }
                    found
                } else {
                    None
                };
                let previous = self.items_2d.get_mut(written);
                let (kind, sorting_order) = if let Some(sp) = sprite {
                    (World2dKind::Sprite(snapshot_sprite(sp, previous)), sp.sorting_order)
                } else {
                    let tr = scene.get_as::<TilemapRenderer>(cid).expect("found");
                    let Some(map_id) = scene.find_component::<Tilemap>(go) else { continue };
                    let Some(grid) = grid_of(scene, go).and_then(|g| scene.get_as::<Grid>(g)).cloned() else {
                        continue;
                    };
                    let Some(map) = scene.get_as::<Tilemap>(map_id) else { continue };
                    let Some(resolved) = cached_cells(map) else { continue };
                    live_tilemaps.insert(cid);
                    let rev = map.revision();
                    let data = match self.tilemap_cache.get(&cid) {
                        Some((m, r, g, cached)) if *m == map_id && *r == rev && *g == tile_gen => cached.clone(),
                        _ => {
                            let cells = map.cells().iter().map(|(&k, c)| (k, c.color)).collect();
                            let built = Arc::new(WorldTilemapCells { cells, resolved: resolved.clone() });
                            self.tilemap_cache.insert(cid, (map_id, rev, tile_gen, built.clone()));
                            built
                        }
                    };
                    let old_layer = previous.and_then(|item| match &mut item.kind {
                        World2dKind::Tilemap(old) => Some(&mut old.sorting_layer),
                        World2dKind::Sprite(_) => None,
                    });
                    let tm = WorldTilemap {
                        sorting_layer: snapshot_text(&tr.sorting_layer, old_layer),
                        map_id,
                        revision: rev,
                        grid,
                        color: map.color,
                        anchor: map.tile_anchor,
                        animation_frame_rate: map.animation_frame_rate,
                        point_filter: tr.point_filter,
                        data,
                    };
                    (World2dKind::Tilemap(tm), tr.sorting_order)
                };
                let item = World2dItem { go, cid, layer, world, pos, sorting_group, sorting_order, kind };
                if written == self.items_2d.len() {
                    self.items_2d.push(item);
                } else {
                    self.items_2d[written] = item;
                }
                written += 1;
            }
            if self.tilemap_cache.len() > live_tilemaps.len() {
                self.tilemap_cache.retain(|k, _| live_tilemaps.contains(k));
            }
        } else {
            self.tilemap_cache.clear();
        }

        self.items_2d.truncate(written);

        // 2D lights & shadow casters (only if any 2D items exist or any Light2D exists).
        for &cid in scene.view::<Light2D>().iter() {
            let (Some(go), Some(e)) = (scene.component_owner(cid), scene.component(cid)) else { continue };
            let Some(l) = e.data.downcast_ref::<Light2D>() else { continue };
            if !e.enabled || !scene.active_in_hierarchy(go) {
                continue;
            }
            self.lights_2d.push(WorldLight2d {
                world: scene.local_to_world(go),
                pos: scene.position(go),
                light: l.clone(),
            });
        }
        if !self.lights_2d.is_empty() {
            use std::hash::{Hash, Hasher};
            let empty_polys: Arc<Vec<Vec<[f32; 2]>>> = Arc::new(Vec::new());
            let mut live_shadow_tm: FastSet<ObjectId> = FastSet::default();
            let assets_epoch = db.resolve_epoch();
            for &cid in scene.view::<ShadowCaster2D>().iter() {
                let (Some(go), Some(e)) = (scene.component_owner(cid), scene.component(cid)) else { continue };
                let Some(sc) = e.data.downcast_ref::<ShadowCaster2D>() else { continue };
                if !e.enabled || !sc.casts_shadows || !scene.active_in_hierarchy(go) {
                    continue;
                }
                let mut fallback_sprite = None;
                let mut fallback_tilemap_polygons = Arc::clone(&empty_polys);
                if sc.points().len() < 2 {
                    if let Some(tc) = scene.get_component::<TilemapCollider2D>(go)
                        && !tc.polygons.is_empty()
                    {
                        live_shadow_tm.insert(go);
                        let mut h = rustc_hash::FxHasher::default();
                        1u8.hash(&mut h);
                        tc.polygons.len().hash(&mut h);
                        for p in &tc.polygons {
                            p.len().hash(&mut h);
                            if let Some(first) = p.first() {
                                first.x.to_bits().hash(&mut h);
                                first.y.to_bits().hash(&mut h);
                            }
                            if let Some(last) = p.last() {
                                last.x.to_bits().hash(&mut h);
                                last.y.to_bits().hash(&mut h);
                            }
                        }
                        let key = h.finish();
                        if let Some((k, cached)) = self.shadow_tilemap_cache.get(&go)
                            && *k == key
                        {
                            fallback_tilemap_polygons = Arc::clone(cached);
                        } else {
                            let built = Arc::new(
                                tc.polygons
                                    .iter()
                                    .filter(|p| p.len() >= 2)
                                    .map(|p| p.iter().map(|v| [v.x, v.y]).collect())
                                    .collect(),
                            );
                            self.shadow_tilemap_cache.insert(go, (key, Arc::clone(&built)));
                            fallback_tilemap_polygons = built;
                        }
                    } else if let (Some(tm), Some(g)) = (
                        scene.get_component::<Tilemap>(go),
                        grid_of(scene, go).and_then(|gid| scene.get_as::<Grid>(gid)),
                    ) {
                        live_shadow_tm.insert(go);
                        let mut h = rustc_hash::FxHasher::default();
                        2u8.hash(&mut h);
                        tm.revision().hash(&mut h);
                        assets_epoch.hash(&mut h);
                        g.cell_layout.hash(&mut h);
                        g.cell_size.x.to_bits().hash(&mut h);
                        g.cell_size.y.to_bits().hash(&mut h);
                        g.cell_gap.x.to_bits().hash(&mut h);
                        g.cell_gap.y.to_bits().hash(&mut h);
                        let key = h.finish();
                        if let Some((k, cached)) = self.shadow_tilemap_cache.get(&go)
                            && *k == key
                        {
                            fallback_tilemap_polygons = Arc::clone(cached);
                        } else {
                            let refs = tm.tile_refs();
                            let cells: Vec<(i64, _)> = tm.cells().iter().map(|(&k, &c)| (k, c)).collect();
                            let built = Arc::new(
                                zengine_tilemap::build_polygons_from_cells(db, g, refs, &cells)
                                    .into_iter()
                                    .filter(|p| p.len() >= 2)
                                    .map(|p| p.into_iter().map(|v| [v.x, v.y]).collect())
                                    .collect(),
                            );
                            self.shadow_tilemap_cache.insert(go, (key, Arc::clone(&built)));
                            fallback_tilemap_polygons = built;
                        }
                    } else {
                        fallback_sprite = scene
                            .find_component::<SpriteRenderer>(go)
                            .and_then(|sid| scene.get_as::<SpriteRenderer>(sid).map(|sp| (sid, sp.clone())));
                    }
                }
                self.shadow_casters_2d.push(WorldShadowCaster2d {
                    go,
                    world: scene.local_to_world(go),
                    caster: sc.clone(),
                    fallback_sprite,
                    fallback_tilemap_polygons,
                });
            }
            if self.shadow_tilemap_cache.len() > live_shadow_tm.len() {
                self.shadow_tilemap_cache.retain(|k, _| live_shadow_tm.contains(k));
            }
        } else {
            self.shadow_tilemap_cache.clear();
        }
    }

    /// Lights for view `vp` (directional first, shadow-casting directional first).
    pub(super) fn gather_lights(&self, vp: &ViewParams<'_>, shadows: bool) -> Vec<LightInfo> {
        let mut lights: Vec<LightInfo> = if vp.scene_lighting {
            self.lights
                .iter()
                .cloned()
                .map(|mut l| {
                    l.shadows = l.shadows && shadows;
                    l
                })
                .collect()
        } else {
            vec![LightInfo {
                id: None,
                light_type: 0,
                pos: Vec3::ZERO,
                dir: vp.default_light_dir.normalize(),
                color: Color::WHITE,
                range: 0.0,
                cos_half: 0.0,
                cos_inner: 1.0,
                inverse_square: false,
                shadows: false,
                strength: 1.0,
                bias: 1.0,
                spot_half: 0.0,
                slice: -1,
                texel_per_dist: 0.0,
                soft: 0.0,
            }]
        };
        lights.sort_by_key(|l| (l.light_type != 0, !(l.light_type == 0 && l.shadows)));
        lights
    }

    /// Evaluates LOD levels and cross-fade amounts for view `vp` purely from `RenderWorld`, returning `(LodState,
    /// feedback)` where `feedback` holds `(cid, relative_height, level)` for editor Inspector sync.
    pub fn compute_lods(&self, vp: &ViewParams<'_>) -> (LodState, Vec<(ObjectId, f32, i32)>) {
        let mut st = LodState::default();
        if self.lod_groups.is_empty() {
            return (st, Vec::new());
        }
        let ortho = vp.proj.m[2][3].abs() < 1e-6;
        let proj_y = vp.proj.m[1][1].abs();
        let lod_bias = vp.config.lod_bias.clamp(0.1, 8.0);
        let max_lod = vp.config.max_lod_level.clamp(0, 7) as usize;
        let mut feedback = Vec::with_capacity(self.lod_groups.len());
        for lg in &self.lod_groups {
            let dist = (lg.center - vp.camera_pos).length().max(1e-3);
            let rel = if ortho { lg.size * proj_y * 0.5 } else { lg.size * proj_y * 0.5 / dist } * lod_bias;
            let raw_level = lg.heights.iter().position(|&h| rel >= h).map_or(-1, |i| i as i32);
            let level = if raw_level >= 0 && !lg.levels.is_empty() {
                (raw_level as usize).max(max_lod.min(lg.levels.len() - 1)) as i32
            } else {
                raw_level
            };
            feedback.push((lg.cid, rel, level));
            if level < 0 {
                for lv in &lg.levels {
                    st.hidden.extend(lv.iter().copied());
                }
                continue;
            }
            let level = level as usize;
            let mut crossfade_next: Option<usize> = None;
            if lg.cross_fade && lg.fade_width > 0.0 {
                let upper = if level == 0 { 1.0 } else { lg.heights[level - 1] };
                let zone = lg.fade_width * (upper - lg.heights[level]);
                if zone > 1e-5 && rel < lg.heights[level] + zone {
                    let t = clamp((rel - lg.heights[level]) / zone, 0.0, 1.0);
                    for &o in &lg.levels[level] {
                        st.fade.insert(o, (0.5 + 0.5 * t, false));
                    }
                    if let Some(next) = lg.levels.get(level + 1) {
                        crossfade_next = Some(level + 1);
                        for &o in next {
                            st.fade.insert(o, (0.5 - 0.5 * t, true));
                        }
                    }
                }
            }
            // Insert only inactive levels into `st.hidden` (avoids insert + remove of visible level, G-14.4).
            for (idx, lv) in lg.levels.iter().enumerate() {
                if idx != level && crossfade_next != Some(idx) {
                    st.hidden.extend(lv.iter().copied());
                }
            }
            // If an object is shared between the active level and an inactive level, keep it visible.
            for o in &lg.levels[level] {
                st.hidden.remove(o);
            }
            if let Some(next) = crossfade_next {
                for o in &lg.levels[next] {
                    st.hidden.remove(o);
                }
            }
        }
        (st, feedback)
    }

    /// Writes computed LOD inspector feedback back into `scene` after rendering.
    pub fn apply_lod_feedback(scene: &mut Scene, feedback: &[(ObjectId, f32, i32)]) {
        for &(cid, rel, level) in feedback {
            if let Some(lg) = scene.get_as_mut::<LodGroup>(cid) {
                lg.last_relative_height = rel;
                lg.last_level = level;
            }
        }
    }

    /// Indices into [`RenderWorld::items_2d`] sorted back to front for view `vp` (matching [`crate::sprites::draw_2d_order`]).
    pub fn draw_2d_order(&self, cam_pos: Vec3, cam_fwd: Vec3, vp: &ViewParams<'_>) -> Vec<usize> {
        if self.items_2d.is_empty() {
            return Vec::new();
        }
        let layer_map: FastMap<&str, i32> =
            vp.sorting_layers.iter().enumerate().map(|(i, s)| (s.as_str(), i as i32 + 1)).collect();
        let mut items = Vec::new();
        self.sort_2d_into(cam_pos, cam_fwd, vp, &layer_map, &mut items);
        items.into_iter().map(|k| k.5).collect()
    }

    pub(super) fn sort_2d_into<S: std::borrow::Borrow<str> + Eq + std::hash::Hash>(
        &self,
        cam_pos: Vec3,
        cam_fwd: Vec3,
        vp: &ViewParams<'_>,
        layer_map: &FastMap<S, i32>,
        items: &mut Vec<Sort2dKey>,
    ) {
        let layer_of = |name: &str| layer_map.get(name).copied().unwrap_or(0);
        items.clear();
        items.reserve(self.items_2d.len());
        for (idx, it) in self.items_2d.iter().enumerate() {
            let dist = match vp.transparency_sort_mode {
                1 => (it.pos - cam_pos).length(),
                3 => it.pos.dot(vp.transparency_sort_axis),
                _ => (it.pos - cam_pos).dot(cam_fwd),
            };
            let layer = layer_of(match &it.kind {
                World2dKind::Sprite(sp) => &sp.sorting_layer,
                World2dKind::Tilemap(tm) => &tm.sorting_layer,
            });
            let (gl, go) = match &it.sorting_group {
                Some((sg_layer, sg_order)) => (layer_of(sg_layer), *sg_order),
                None => (layer, it.sorting_order),
            };
            let back_to_front = {
                let b = dist.to_bits();
                !(if b >> 31 == 1 { !b } else { b | 0x8000_0000 })
            };
            items.push((gl, go, layer, it.sorting_order, back_to_front, idx));
        }
        items.sort_unstable();
    }
}

/// Ping-pong pair of [`RenderWorld`] snapshots: the main thread extracts into [`Self::back_mut`] while the render
/// thread reads [`Self::front`], swapping at the frame boundary without reallocating (backlog A-1).
#[derive(Default)]
pub struct DoubleBufferedWorld {
    slots: [RenderWorld; 2],
    front: usize,
}

const _: () = {
    fn assert_send_sync<T: Send + Sync>() {}
    let _ = assert_send_sync::<DoubleBufferedWorld>;
};

impl DoubleBufferedWorld {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn front(&self) -> &RenderWorld {
        &self.slots[self.front]
    }

    pub fn back_mut(&mut self) -> &mut RenderWorld {
        &mut self.slots[self.front ^ 1]
    }

    pub fn swap(&mut self) {
        self.front ^= 1;
    }

    /// Places `next` into the back slot, makes it [`Self::front`], and returns the displaced slot for reuse.
    pub fn swap_in(&mut self, next: RenderWorld) -> RenderWorld {
        let prev = std::mem::replace(self.back_mut(), next);
        self.swap();
        prev
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sprite_snapshots_reuse_strings_and_merge_tilemaps_in_scene_order() {
        zengine_scene::components::register_builtin_components();
        let mut scene = Scene::new();
        let mut world = RenderWorld::default();
        let mut db = AssetDatabase::new();
        let grid = scene.create("grid", None);
        scene.add_component(grid, "Grid").unwrap();
        let a = scene.create("first", None);
        let map = scene.create("middle", Some(grid));
        let b = scene.create("last", None);
        // Add renderers out of order to exercise the indirect component iterator.
        let last = scene.add_component(b, "SpriteRenderer").unwrap();
        scene.add_component(map, "Tilemap").unwrap();
        let tile = scene.add_component(map, "TilemapRenderer").unwrap();
        let first = scene.add_component(a, "SpriteRenderer").unwrap();
        let sp = scene.get_as_mut::<SpriteRenderer>(first).unwrap();
        sp.sprite = "before.png".into();
        sp.material = "old.mat".into();
        let vp = ViewParams { sorting_layers: Arc::from(["Default".into(), "Top".into()]), ..Default::default() };
        let check_order = |s: &Scene, w: &RenderWorld| {
            let ids: Vec<_> =
                w.draw_2d_order(Vec3::ZERO, Vec3::FORWARD, &vp).iter().map(|&i| w.items_2d[i].cid).collect();
            assert_eq!(ids, crate::sprites::draw_2d_order(s, Vec3::ZERO, Vec3::FORWARD, &vp));
        };
        world.extract(&mut db, &mut scene, false, false);
        assert_eq!(world.items_2d.iter().map(|item| item.cid).collect::<Vec<_>>(), [first, tile, last]);
        check_order(&scene, &world);
        let World2dKind::Sprite(sp) = &world.items_2d[0].kind else { panic!() };
        let ptrs = (sp.sprite.as_ptr(), sp.material.as_ptr(), sp.sorting_layer.as_ptr());
        let next = scene.get_as_mut::<SpriteRenderer>(first).unwrap();
        next.sprite = "after.png".into();
        next.material = "new.mat".into();
        next.sorting_layer = "Top".into();
        next.frame = 2;
        next.flip_x = true;
        assert_eq!(sp.sprite, "before.png");
        world.extract(&mut db, &mut scene, false, false);
        let World2dKind::Sprite(sp) = &world.items_2d[0].kind else { panic!() };
        assert_eq!((sp.sprite.as_ptr(), sp.material.as_ptr(), sp.sorting_layer.as_ptr()), ptrs);
        assert_eq!(
            (sp.sprite.as_str(), sp.material.as_str(), sp.sorting_layer.as_str()),
            ("after.png", "new.mat", "Top")
        );
        assert!(sp.flip_x && sp.frame == 2);
        check_order(&scene, &world);
        let sprite = scene.add_component(map, "SpriteRenderer").unwrap();
        world.extract(&mut db, &mut scene, false, false);
        assert_eq!(world.items_2d[1].cid, sprite);
        check_order(&scene, &world);
        scene.remove_component(sprite);
        scene.set_active(a, false);
        world.extract(&mut db, &mut scene, false, false);
        assert_eq!(world.items_2d.len(), 2);
        assert_eq!(world.items_2d[0].cid, tile);
        check_order(&scene, &world);
        scene.set_active(b, false);
        scene.set_active(map, false);
        world.extract(&mut db, &mut scene, false, false);
        assert!(world.items_2d.is_empty());
    }

    #[test]
    fn compute_lods_applies_lod_bias_and_max_lod_level() {
        let mut world = RenderWorld::default();
        let o0 = 10 as ObjectId;
        let o1 = 11 as ObjectId;
        let o2 = 12 as ObjectId;
        world.lod_groups.push(WorldLodGroup {
            cid: 1 as ObjectId,
            center: Vec3::new(0.0, 0.0, 10.0),
            size: 2.0,
            heights: vec![0.5, 0.2, 0.05],
            levels: vec![vec![o0], vec![o1], vec![o2]],
            cross_fade: false,
            fade_width: 0.0,
        });
        let proj = Mat4::perspective_fov_lh(60.0 * std::f32::consts::PI / 180.0, 16.0 / 9.0, 0.1, 100.0);
        let vp_base = ViewParams { proj, ..Default::default() };
        let (_, fb_base) = world.compute_lods(&vp_base);
        // At dist=10, size=2, proj_y~=1.732 => rel ~= 0.173 => level 2 (height >= 0.05)
        assert_eq!(fb_base[0].2, 2);

        let vp_boost = ViewParams {
            proj,
            config: crate::pipeline::RenderConfig { lod_bias: 4.0, ..Default::default() },
            ..Default::default()
        };
        let (_, fb_boost) = world.compute_lods(&vp_boost);
        assert_eq!(fb_boost[0].2, 0);

        let vp_cap = ViewParams {
            proj,
            config: crate::pipeline::RenderConfig { lod_bias: 4.0, max_lod_level: 1, ..Default::default() },
            ..Default::default()
        };
        let (_, fb_cap) = world.compute_lods(&vp_cap);
        assert_eq!(fb_cap[0].2, 1);
    }
}
