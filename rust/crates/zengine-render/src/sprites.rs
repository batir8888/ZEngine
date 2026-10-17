//! LOD selection (FR-GFX-10) and 2D drawing order of sprites and tilemaps.

use std::collections::HashMap;

use zengine_assets::AssetDatabase;
use zengine_core::{Json, ObjectId};
use zengine_math::{Aabb, Vec3, clamp};
use zengine_scene::Scene;
use zengine_scene::components::{LodGroup, SortingGroup, SpriteRenderer, Tilemap, TilemapRenderer};

use crate::renderer::ViewParams;

/// Objects hidden by their LOD group, and cross-fade amounts: object -> (kept part, complementary).
#[derive(Default)]
pub struct LodState {
    pub hidden: zengine_core::FastSet<ObjectId>,
    pub fade: HashMap<ObjectId, (f32, bool)>,
}

fn subtree(scene: &Scene, go: ObjectId, out: &mut Vec<ObjectId>) {
    let mut stack = vec![go];
    while let Some(g) = stack.pop() {
        out.push(g);
        stack.extend(scene.transform(g).children().iter().copied());
    }
}

/// Hides inactive LOD levels and sets cross-fade amounts for this view.
pub fn compute_lods(db: &mut AssetDatabase, scene: &mut Scene, vp: &ViewParams<'_>) -> LodState {
    let mut st = LodState::default();
    let ortho = vp.proj.m[2][3].abs() < 1e-6;
    let proj_y = vp.proj.m[1][1].abs();
    let groups: Vec<ObjectId> = scene.view::<LodGroup>().to_vec();
    for id in groups {
        let go = scene.component_owner(id).expect("live");
        if !scene.component(id).is_some_and(|e| e.enabled) || !scene.active_in_hierarchy(go) {
            continue;
        }
        let lg = scene.get_as::<LodGroup>(id).expect("found");
        let Some(lods) = lg.lods.as_array().filter(|a| !a.is_empty()).cloned() else { continue };
        let (size_setting, cross_fade, fade_width) = (lg.size, lg.cross_fade, lg.fade_width);
        // Objects of each level (referenced objects and their children).
        let mut levels: Vec<Vec<ObjectId>> = Vec::new();
        let mut heights = Vec::new();
        for l in &lods {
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
        let mut bounds = Aabb::default();
        for lv in &levels {
            for &o in lv {
                if let Some(b) = zengine_assets::object_bounds(db, scene, o) {
                    bounds.encapsulate(&b);
                }
            }
            if bounds.is_valid() {
                break; // the first level that has geometry defines the size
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
        let dist = (center - vp.camera_pos).length().max(1e-3);
        let rel = if ortho { size * proj_y * 0.5 } else { size * proj_y * 0.5 / dist };
        let level = heights.iter().position(|&h| rel >= h).map_or(-1, |i| i as i32);
        if let Some(lg) = scene.get_as_mut::<LodGroup>(id) {
            lg.last_relative_height = rel;
            lg.last_level = level;
        }
        for lv in &levels {
            st.hidden.extend(lv.iter().copied());
        }
        if level < 0 {
            continue;
        }
        let level = level as usize;
        for o in &levels[level] {
            st.hidden.remove(o);
        }
        if !cross_fade || fade_width <= 0.0 {
            continue;
        }
        let upper = if level == 0 { 1.0 } else { heights[level - 1] };
        let zone = fade_width * (upper - heights[level]);
        if zone <= 1e-5 || rel >= heights[level] + zone {
            continue;
        }
        let t = clamp((rel - heights[level]) / zone, 0.0, 1.0); // 1 = fully this level
        for &o in &levels[level] {
            st.fade.insert(o, (0.5 + 0.5 * t, false));
        }
        if let Some(next) = levels.get(level + 1) {
            for &o in next {
                st.hidden.remove(&o);
                st.fade.insert(o, (0.5 - 0.5 * t, true));
            }
        }
    }
    st
}

/// Index of a sorting layer: unknown names (and "Default") sort as 0.
pub fn sorting_layer_index(layers: &[String], name: &str) -> i32 {
    layers.iter().position(|l| l == name).map_or(0, |i| i as i32 + 1)
}

/// Sprite and tilemap renderers (component ids of SpriteRenderer / TilemapRenderer) back to front: sorting group
/// (layer, order) if any, the renderer's own (layer, order), then depth by the project's transparency sort mode.
/// Ties keep the scene object order. One renderer per object: the first enabled SpriteRenderer, else the first
/// TilemapRenderer (when it is enabled and the object has a Tilemap).
pub fn draw_2d_order(scene: &Scene, cam_pos: Vec3, cam_fwd: Vec3, vp: &ViewParams<'_>) -> Vec<ObjectId> {
    struct Item {
        id: ObjectId,
        dist: f32,
        key: (i32, i32, i32, i32),
    }
    let sprites = scene.view::<SpriteRenderer>().to_vec();
    let tilemaps = scene.view::<TilemapRenderer>().to_vec();
    if sprites.is_empty() && tilemaps.is_empty() {
        return Vec::new();
    }
    let enabled = |id: ObjectId| scene.component(id).is_some_and(|e| e.enabled);
    // Both lists are in object order: walk the objects once and take each object's renderers from their fronts.
    let mut picked: Vec<(ObjectId, &str, i32)> = Vec::with_capacity(sprites.len() + tilemaps.len());
    let (mut si, mut ti) = (0, 0);
    for &go in scene.objects() {
        if si >= sprites.len() && ti >= tilemaps.len() {
            break;
        }
        let mut taken = false;
        while si < sprites.len() && scene.component_owner(sprites[si]) == Some(go) {
            let id = sprites[si];
            si += 1;
            if !taken && enabled(id) && scene.find_component::<SpriteRenderer>(go) == Some(id) {
                let sp = scene.get_as::<SpriteRenderer>(id).expect("found");
                picked.push((id, &sp.sorting_layer, sp.sorting_order));
                taken = true;
            }
        }
        while ti < tilemaps.len() && scene.component_owner(tilemaps[ti]) == Some(go) {
            let id = tilemaps[ti];
            ti += 1;
            if !taken
                && enabled(id)
                && scene.find_component::<Tilemap>(go).is_some()
                && scene.find_component::<TilemapRenderer>(go) == Some(id)
            {
                let tr = scene.get_as::<TilemapRenderer>(id).expect("found");
                picked.push((id, &tr.sorting_layer, tr.sorting_order));
                taken = true;
            }
        }
    }
    let groups = !scene.view::<SortingGroup>().is_empty();
    let mut items = Vec::with_capacity(picked.len());
    for (id, sorting_layer, sorting_order) in picked {
        let go = scene.component_owner(id).expect("live");
        if !scene.active_in_hierarchy(go) {
            continue;
        }
        let pos = scene.position(go);
        let dist = match vp.transparency_sort_mode {
            1 => (pos - cam_pos).length(),
            3 => pos.dot(vp.transparency_sort_axis),
            _ => (pos - cam_pos).dot(cam_fwd),
        };
        let layer = sorting_layer_index(&vp.sorting_layers, sorting_layer);
        let mut key = (layer, sorting_order, layer, sorting_order);
        if groups {
            let mut t = Some(go);
            while let Some(g) = t {
                if let Some(gid) = scene.find_component::<SortingGroup>(g)
                    && scene.component(gid).is_some_and(|e| e.enabled)
                {
                    let sg = scene.get_as::<SortingGroup>(gid).expect("found");
                    key.0 = sorting_layer_index(&vp.sorting_layers, &sg.sorting_layer);
                    key.1 = sg.sorting_order;
                    break;
                }
                t = scene.transform(g).parent();
            }
        }
        items.push(Item { id, dist, key });
    }
    items.sort_by(|a, b| a.key.cmp(&b.key).then(b.dist.total_cmp(&a.dist)));
    items.into_iter().map(|i| i.id).collect()
}
