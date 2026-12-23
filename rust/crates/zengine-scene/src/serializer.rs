//! Scene / prefab (de)serialization to deterministic, diff-friendly JSON — the same documents the C++ engine
//! reads and writes.
//!
//! Prefab override tracking (`PrefabSystem::RefreshOverrides` / `SyncAll` in C++) needs the asset database;
//! the prefab system calls into this module around [`SceneSerializer::save`] / [`SceneSerializer::load`].

use std::collections::HashMap;

use serde_json::Map;
use zengine_core::{FastMap, Json, NULL_ID, ObjectId, log_warn};
use zengine_math::{Color, Quat, Vec3};

use crate::components::ScriptComponent;
use crate::{Archive, JsonReader, JsonWriter, PropInfo, Scene, SceneSettings, Transform};

pub struct SceneSerializer;

fn color_to_json(c: Color) -> Json {
    Json::Array(vec![Json::from(c.r), Json::from(c.g), Json::from(c.b), Json::from(c.a)])
}

fn color_from_json(j: Option<&Json>, def: Color) -> Color {
    match j.and_then(Json::as_array) {
        Some(a) if a.len() >= 3 => {
            let n = |v: &Json| v.as_f64().unwrap_or(0.0) as f32;
            Color::rgba(n(&a[0]), n(&a[1]), n(&a[2]), a.get(3).map_or(1.0, n))
        }
        _ => def,
    }
}

fn get_u32(o: &Map<String, Json>, k: &str) -> Option<ObjectId> {
    o.get(k).and_then(Json::as_u64).map(|v| v as ObjectId)
}
fn get_f32(o: &Map<String, Json>, k: &str, def: f32) -> f32 {
    o.get(k).and_then(Json::as_f64).map_or(def, |v| v as f32)
}
fn get_i32(o: &Map<String, Json>, k: &str, def: i32) -> i32 {
    o.get(k).and_then(Json::as_i64).map_or(def, |v| v as i32)
}
fn get_str(o: &Map<String, Json>, k: &str, def: &str) -> String {
    o.get(k).and_then(Json::as_str).unwrap_or(def).to_owned()
}
fn get_bool(o: &Map<String, Json>, k: &str, def: bool) -> bool {
    o.get(k).and_then(Json::as_bool).unwrap_or(def)
}

impl SceneSerializer {
    pub const VERSION: i64 = 1;

    fn write_object(
        scene: &mut Scene,
        go: ObjectId,
        parent_id: ObjectId,
        objects: &mut Vec<Json>,
        id_map: Option<&HashMap<ObjectId, ObjectId>>,
        links: bool,
    ) {
        let Some(g) = scene.get(go) else { return };
        let component_ids = g.components().to_vec();
        let children = g.children().to_vec();
        let doc_id = id_map.and_then(|m| m.get(&go)).copied().unwrap_or(go);
        let mut o = Map::new();
        o.insert("id".into(), doc_id.into());
        o.insert("name".into(), g.name.clone().into());
        o.insert("active".into(), g.active_self().into());
        if g.tag != "Untagged" {
            o.insert("tag".into(), g.tag.clone().into());
        }
        if g.layer != 0 {
            o.insert("layer".into(), g.layer.into());
        }
        if g.static_flags != 0 {
            o.insert("static".into(), g.static_flags.into());
        }
        o.insert("parent".into(), parent_id.into());
        if links && !g.prefab_asset.is_empty() {
            let mut p = Map::new();
            p.insert("asset".into(), g.prefab_asset.clone().into());
            p.insert("src".into(), g.prefab_source.into());
            if g.prefab_root {
                p.insert("root".into(), true.into());
            }
            if !g.prefab_overrides.is_empty() {
                p.insert("overrides".into(), g.prefab_overrides.clone().into());
            }
            if !g.prefab_removed.is_empty() {
                p.insert("removed".into(), g.prefab_removed.clone().into());
            }
            o.insert("prefab".into(), Json::Object(p));
        }
        let mut comps = Vec::with_capacity(g.components().len() + 1);
        {
            // The Transform is always first.
            let props = scene.transform(go).props_json();
            let mut cj = Map::new();
            cj.insert("type".into(), Transform::TYPE_NAME.into());
            cj.insert("props".into(), Json::Object(props));
            comps.push(Json::Object(cj));
        }
        for cid in component_ids {
            let Some((ty, enabled, props)) = scene.describe_component_untracked(cid) else { continue };
            let mut cj = Map::new();
            cj.insert("type".into(), ty.into());
            if !enabled {
                cj.insert("enabled".into(), false.into());
            }
            cj.insert("props".into(), Json::Object(props));
            comps.push(Json::Object(cj));
        }
        o.insert("components".into(), Json::Array(comps));
        objects.push(Json::Object(o));
        for child in children {
            Self::write_object(scene, child, doc_id, objects, id_map, links);
        }
    }

    /// Whole scene (all root objects + settings).
    pub fn save(scene: &mut Scene) -> Json {
        let s = scene.settings.clone();
        let mut st = Map::new();
        st.insert("ambient".into(), color_to_json(s.ambient));
        st.insert("skyTop".into(), color_to_json(s.sky_top));
        st.insert("skyHorizon".into(), color_to_json(s.sky_horizon));
        st.insert("skyGround".into(), color_to_json(s.sky_ground));
        st.insert("ambientIntensity".into(), s.ambient_intensity.into());
        st.insert("environment".into(), s.environment.into());
        st.insert("lightFalloff".into(), s.light_falloff.into());
        if !s.sky_texture.is_empty() {
            st.insert("skyTexture".into(), s.sky_texture.clone().into());
        }
        st.insert("skyExposure".into(), s.sky_exposure.into());
        st.insert("fogMode".into(), s.fog_mode.into());
        st.insert("fogColor".into(), color_to_json(s.fog_color));
        st.insert("fogDensity".into(), s.fog_density.into());
        st.insert("fogStart".into(), s.fog_start.into());
        st.insert("fogEnd".into(), s.fog_end.into());
        st.insert("fogHeightFalloff".into(), s.fog_height_falloff.into());
        st.insert("fogBaseHeight".into(), s.fog_base_height.into());
        st.insert("fogScatterIntensity".into(), s.fog_scatter_intensity.into());
        st.insert("fogScatterExponent".into(), s.fog_scatter_exponent.into());
        if !s.lighting_data.is_empty() {
            st.insert("lightingData".into(), s.lighting_data.clone().into());
        }

        let mut objects = Vec::new();
        for r in scene.roots().to_vec() {
            Self::write_object(scene, r, NULL_ID, &mut objects, None, true);
        }
        let mut doc = Map::new();
        doc.insert("format".into(), "zengine.scene".into());
        doc.insert("version".into(), Self::VERSION.into());
        doc.insert("name".into(), scene.name.clone().into());
        doc.insert("settings".into(), Json::Object(st));
        doc.insert("objects".into(), Json::Array(objects));
        Json::Object(doc)
    }

    fn prefab_doc(objects: Vec<Json>) -> Json {
        let mut doc = Map::new();
        doc.insert("format".into(), "zengine.prefab".into());
        doc.insert("version".into(), Self::VERSION.into());
        doc.insert("objects".into(), Json::Array(objects));
        Json::Object(doc)
    }

    /// Clones `root` and its entire subtree directly in memory (without `serde_json::Value` DOM round-trip),
    /// attaching the cloned root under `parent`. Internal object references are remapped to the cloned objects;
    /// external references are kept.
    pub fn clone_subtree(
        scene: &mut Scene,
        root: ObjectId,
        parent: Option<ObjectId>,
        prefab_links: bool,
    ) -> Option<ObjectId> {
        if !scene.is_alive(root) {
            return None;
        }
        let mut order: Vec<(ObjectId, ObjectId)> = Vec::new();
        fn collect(scene: &Scene, go: ObjectId, parent_src: ObjectId, out: &mut Vec<(ObjectId, ObjectId)>) {
            out.push((go, parent_src));
            if let Some(g) = scene.get(go) {
                for &c in g.children() {
                    if scene.is_alive(c) {
                        collect(scene, c, go, out);
                    }
                }
            }
        }
        collect(scene, root, NULL_ID, &mut order);

        let mut created: FastMap<ObjectId, ObjectId> =
            FastMap::with_capacity_and_hasher(order.len(), Default::default());
        let mut scripts = Vec::new();
        let mut all_components = Vec::new();
        let mut copy_buf = CopyArchive::default();

        // Pass 1: create objects (unattached to avoid O(N^2) roots.retain, backlog C-2.1) and copy components.
        for &(src, _) in &order {
            let (name, active, tag, layer, static_flags, prefab_meta, comp_ids, tf_copy) = {
                let Some(g) = scene.get(src) else { continue };
                let pm = if prefab_links && !g.prefab_asset.is_empty() {
                    Some((
                        g.prefab_asset.clone(),
                        g.prefab_source,
                        g.prefab_root,
                        g.prefab_overrides.clone(),
                        g.prefab_removed.clone(),
                    ))
                } else {
                    None
                };
                let tr = *scene.transform(src);
                (
                    g.name.clone(),
                    g.active_self(),
                    g.tag.clone(),
                    g.layer,
                    g.static_flags,
                    pm,
                    g.components().to_vec(),
                    (tr.local_position, tr.local_rotation, tr.local_scale),
                )
            };
            let dst = scene.create_unattached(&name, NULL_ID, NULL_ID);
            if !active {
                scene.set_active(dst, false);
            }
            if let Some(g) = scene.get_mut(dst) {
                g.tag = tag;
                g.layer = layer;
                g.static_flags = static_flags;
                if let Some((asset, source, is_root, overrides, removed)) = prefab_meta {
                    g.prefab_asset = asset;
                    g.prefab_source = source;
                    g.prefab_root = is_root;
                    g.prefab_overrides = overrides;
                    g.prefab_removed = removed;
                }
            }
            {
                let mut tr = scene.transform_mut(dst);
                tr.local_position = tf_copy.0;
                tr.local_rotation = tf_copy.1;
                tr.local_scale = tf_copy.2;
            }
            created.insert(src, dst);

            for src_cid in comp_ids {
                // Direct serialized clone fast-path (skips CopyArchive + ComponentRegistry for hot types, C-2.1).
                let direct = scene.component(src_cid).and_then(|e| {
                    let is_script = e.data.is::<ScriptComponent>();
                    let en = e.enabled;
                    e.data.clone_serialized().map(|cloned| (cloned, en, is_script))
                });
                if let Some((cloned, enabled, is_script)) = direct {
                    let Some(dst_cid) = scene.add_component_boxed(dst, cloned) else { continue };
                    if !enabled && let Some(e) = scene.component_mut(dst_cid) {
                        e.enabled = false;
                    }
                    if is_script {
                        scripts.push(dst_cid);
                    }
                    all_components.push(dst_cid);
                    continue;
                }
                copy_buf.reset_write();
                let Some((ty, enabled)) = scene.inspect_component_untracked(src_cid, |e| {
                    let ty = e.data.type_name();
                    let en = e.enabled;
                    e.data.describe(&mut copy_buf);
                    (ty, en)
                }) else {
                    continue;
                };
                let Some(dst_cid) = scene.add_component(dst, ty) else { continue };
                copy_buf.reset_read();
                let Some(e) = scene.component_mut(dst_cid) else { continue };
                e.enabled = enabled;
                e.data.describe(&mut copy_buf);
                if e.data.is::<ScriptComponent>() {
                    scripts.push(dst_cid);
                }
                all_components.push(dst_cid);
            }
        }

        // Pass 2: attach directly to parents/roots in O(1) per object (no `roots.retain`).
        for &(src, src_parent) in &order {
            let dst = created[&src];
            if src_parent != NULL_ID {
                let dst_parent = created[&src_parent];
                scene.attach_initial_parent(dst, Some(dst_parent));
            } else {
                scene.attach_initial_parent(dst, parent);
            }
        }

        // Pass 3: remap internal object references.
        for cid in scripts {
            if let Some(sc) = scene.get_as_mut::<ScriptComponent>(cid) {
                Self::remap_refs_fast(&mut sc.fields, &created, false);
            }
        }
        let translate = |old: ObjectId| -> ObjectId {
            if old == 0 {
                return 0;
            }
            created.get(&old).copied().unwrap_or(old)
        };
        for cid in all_components {
            if let Some(e) = scene.component_mut(cid) {
                e.data.remap_object_refs(&translate);
            }
        }
        created.get(&root).copied()
    }

    /// A single object subtree (duplicate, copy/paste, script Instantiate). Prefab links are kept on request.
    pub fn save_subtree(scene: &mut Scene, root: ObjectId, prefab_links: bool) -> Json {
        let mut objects = Vec::new();
        Self::write_object(scene, root, NULL_ID, &mut objects, None, prefab_links);
        Self::prefab_doc(objects)
    }

    /// A prefab asset document for `root`. `id_map` translates scene object ids to document ids (missing =
    /// unchanged). With `prefab_links`, objects of nested prefabs keep their link to those assets.
    pub fn save_asset(
        scene: &mut Scene,
        root: ObjectId,
        id_map: &HashMap<ObjectId, ObjectId>,
        prefab_links: bool,
    ) -> Json {
        let mut objects = Vec::new();
        Self::write_object(scene, root, NULL_ID, &mut objects, Some(id_map), prefab_links);
        Self::prefab_doc(objects)
    }

    /// Replaces the scene content. False when `doc` is not a scene document.
    pub fn load(scene: &mut Scene, doc: &Json) -> bool {
        let Some(d) = doc.as_object() else { return false };
        if d.get("format").and_then(Json::as_str) != Some("zengine.scene") {
            return false;
        }
        let version = d.get("version").and_then(Json::as_i64).unwrap_or(Self::VERSION);
        if version > Self::VERSION {
            log_warn!(
                "Scene '{}' was saved by a newer ZEngine Editor (format {version}); unknown data may be lost when it is saved",
                get_str(d, "name", "")
            );
        }
        scene.clear();
        scene.name = get_str(d, "name", "Untitled");
        Self::apply_settings(scene, doc);
        Self::build(scene, doc, None, true, true, None);
        true
    }

    /// Applies scene environment, sky, fog, and lighting settings from `doc` onto `scene`.
    pub fn apply_settings(scene: &mut Scene, doc: &Json) {
        let Some(d) = doc.as_object() else { return };
        if let Some(s) = d.get("settings").and_then(Json::as_object) {
            let st = &mut scene.settings;
            st.ambient = color_from_json(s.get("ambient"), st.ambient);
            st.sky_top = color_from_json(s.get("skyTop"), st.sky_top);
            st.sky_horizon = color_from_json(s.get("skyHorizon"), st.sky_horizon);
            st.sky_ground = color_from_json(s.get("skyGround"), st.sky_ground);
            st.ambient_intensity = get_f32(s, "ambientIntensity", 1.0);
            // Scenes from before the setting: colours somebody chose stay.
            let stock = SceneSettings::default();
            let chosen = (st.ambient, st.sky_top, st.sky_horizon, st.sky_ground)
                != (stock.ambient, stock.sky_top, stock.sky_horizon, stock.sky_ground);
            st.environment = get_i32(s, "environment", if chosen { 1 } else { 0 });
            // Scenes from before the setting keep their look.
            st.light_falloff = get_i32(s, "lightFalloff", 0);
            st.sky_texture = get_str(s, "skyTexture", "");
            st.sky_exposure = get_f32(s, "skyExposure", 1.0);
            st.fog_mode = get_i32(s, "fogMode", 0);
            st.fog_color = color_from_json(s.get("fogColor"), st.fog_color);
            st.fog_density = get_f32(s, "fogDensity", 0.02);
            st.fog_start = get_f32(s, "fogStart", 20.0);
            st.fog_end = get_f32(s, "fogEnd", 120.0);
            st.fog_height_falloff = get_f32(s, "fogHeightFalloff", 0.025);
            st.fog_base_height = get_f32(s, "fogBaseHeight", 0.0);
            st.fog_scatter_intensity = get_f32(s, "fogScatterIntensity", 0.85);
            st.fog_scatter_exponent = get_f32(s, "fogScatterExponent", 6.0);
            st.lighting_data = get_str(s, "lightingData", "");
        }
    }

    /// Appends all objects from scene JSON `doc` into `scene` under `scene_handle` with fresh remapped ids.
    pub fn load_additive(scene: &mut Scene, doc: &Json, scene_handle: i32) -> Option<(String, Vec<ObjectId>)> {
        let d = doc.as_object()?;
        if d.get("format").and_then(Json::as_str) != Some("zengine.scene") {
            return None;
        }
        let name = get_str(d, "name", "Untitled");
        let roots = Self::build(scene, doc, None, true, false, None);
        for &r in &roots {
            scene.set_scene_handle_recursive(r, scene_handle);
        }
        Some((name, roots))
    }

    /// Adds the objects described by `doc` under `parent`; returns the created roots. Ids are remapped;
    /// references to objects outside the document are kept.
    pub fn instantiate(scene: &mut Scene, doc: &Json, parent: Option<ObjectId>) -> Vec<ObjectId> {
        Self::build(scene, doc, parent, false, false, None)
    }

    /// Same, also reporting which scene object was created for every document object id.
    pub fn instantiate_mapped(
        scene: &mut Scene,
        doc: &Json,
        parent: Option<ObjectId>,
        file_to_object: &mut HashMap<ObjectId, ObjectId>,
    ) -> Vec<ObjectId> {
        Self::build(scene, doc, parent, false, false, Some(file_to_object))
    }

    fn build(
        scene: &mut Scene,
        doc: &Json,
        parent: Option<ObjectId>,
        drop_external_refs: bool,
        preserve_ids: bool,
        map_out: Option<&mut HashMap<ObjectId, ObjectId>>,
    ) -> Vec<ObjectId> {
        let mut roots = Vec::new();
        let Some(objs) = doc.get("objects").and_then(Json::as_array) else { return roots };
        let mut created: FastMap<ObjectId, ObjectId> =
            FastMap::with_capacity_and_hasher(objs.len(), Default::default());
        let mut scripts = Vec::new();
        let mut all_components = Vec::new();

        // Keep file ids free so objects can be restored with their original ids.
        if preserve_ids {
            let max_id = objs.iter().filter_map(|o| o.as_object().and_then(|o| get_u32(o, "id"))).max().unwrap_or(0);
            scene.reserve_ids(max_id);
        }

        // Pass 1: create objects unattached (eliminates O(N^2) `roots.retain`, backlog C-2.1) and components.
        for o in objs.iter().filter_map(Json::as_object) {
            let file_id = get_u32(o, "id").unwrap_or(0);
            let go = scene.create_unattached(
                &get_str(o, "name", "GameObject"),
                if preserve_ids { file_id } else { NULL_ID },
                NULL_ID,
            );
            scene.set_active(go, get_bool(o, "active", true));
            if let Some(g) = scene.get_mut(go) {
                g.tag = get_str(o, "tag", "Untagged");
                g.layer = get_i32(o, "layer", 0);
                g.static_flags = get_i32(o, "static", 0);
                if let Some(p) = o.get("prefab").and_then(Json::as_object) {
                    g.prefab_asset = get_str(p, "asset", "");
                    g.prefab_source = get_u32(p, "src").unwrap_or(0);
                    g.prefab_root = get_bool(p, "root", false);
                    if let Some(a) = p.get("overrides").and_then(Json::as_array) {
                        g.prefab_overrides.extend(a.iter().filter_map(Json::as_str).map(str::to_owned));
                    }
                    if let Some(a) = p.get("removed").and_then(Json::as_array) {
                        g.prefab_removed.extend(a.iter().filter_map(Json::as_u64).map(|v| v as ObjectId));
                    }
                }
            }
            created.insert(file_id, go);

            for cj in o.get("components").and_then(Json::as_array).into_iter().flatten() {
                let ty = cj.get("type").and_then(Json::as_str).unwrap_or("");
                let enabled = cj.get("enabled").and_then(Json::as_bool).unwrap_or(true);
                let props = cj.get("props");
                if ty == Transform::TYPE_NAME {
                    if let Some(props) = props {
                        let mut t = scene.transform_mut(go);
                        t.describe(&mut JsonReader::new(props));
                    }
                    continue;
                }
                let Some(cid) = scene.add_component(go, ty) else { continue };
                let Some(e) = scene.component_mut(cid) else { continue };
                e.enabled = enabled;
                if let Some(props) = props {
                    e.data.describe(&mut JsonReader::new(props));
                }
                if e.data.is::<ScriptComponent>() {
                    scripts.push(cid);
                }
                all_components.push(cid);
            }
        }

        // Pass 2: attach directly to parents/roots in O(1) per object (no `roots.retain`).
        for o in objs.iter().filter_map(Json::as_object) {
            let file_id = get_u32(o, "id").unwrap_or(0);
            let parent_file = get_u32(o, "parent").unwrap_or(0);
            let Some(&go) = created.get(&file_id) else { continue };
            match created.get(&parent_file) {
                Some(&p) if parent_file != 0 => scene.attach_initial_parent(go, Some(p)),
                _ => {
                    roots.push(go);
                    scene.attach_initial_parent(go, parent);
                }
            }
        }

        // Pass 3: remap object references.
        for cid in scripts {
            if let Some(sc) = scene.get_as_mut::<ScriptComponent>(cid) {
                Self::remap_refs_fast(&mut sc.fields, &created, drop_external_refs);
            }
        }
        let translate = |old: ObjectId| -> ObjectId {
            if old == 0 {
                return 0;
            }
            match created.get(&old) {
                Some(&n) => n,
                None if drop_external_refs => 0,
                None => old,
            }
        };
        for cid in all_components {
            if let Some(e) = scene.component_mut(cid) {
                e.data.remap_object_refs(&translate);
            }
        }
        if let Some(m) = map_out {
            m.clear();
            m.reserve(created.len());
            for (k, v) in created {
                m.insert(k, v);
            }
        }
        roots
    }

    fn remap_refs_fast(j: &mut Json, map: &FastMap<ObjectId, ObjectId>, drop_external: bool) {
        match j {
            Json::Object(o) => {
                if let Some(r) = o.get_mut("$ref")
                    && let Some(old) = r.as_u64()
                {
                    match map.get(&(old as ObjectId)) {
                        Some(&n) => *r = n.into(),
                        None if drop_external => *r = 0.into(),
                        None => {}
                    }
                    return;
                }
                for v in o.values_mut() {
                    Self::remap_refs_fast(v, map, drop_external);
                }
            }
            Json::Array(a) => {
                for v in a {
                    Self::remap_refs_fast(v, map, drop_external);
                }
            }
            _ => {}
        }
    }

    /// Rewrites `{"$ref": id}` objects inside free-form JSON (script fields).
    pub fn remap_refs(j: &mut Json, map: &HashMap<ObjectId, ObjectId>, drop_external: bool) {
        match j {
            Json::Object(o) => {
                if let Some(r) = o.get_mut("$ref")
                    && let Some(old) = r.as_u64()
                {
                    match map.get(&(old as ObjectId)) {
                        Some(&n) => *r = n.into(),
                        None if drop_external => *r = 0.into(),
                        None => {}
                    }
                    return;
                }
                for v in o.values_mut() {
                    Self::remap_refs(v, map, drop_external);
                }
            }
            Json::Array(a) => {
                for v in a {
                    Self::remap_refs(v, map, drop_external);
                }
            }
            _ => {}
        }
    }
}

/// Serialized properties of a component.
pub fn describe_to_json(c: &mut dyn crate::Component) -> Map<String, Json> {
    let mut props = Map::new();
    c.describe(&mut JsonWriter::new(&mut props));
    props
}

enum CopyVal {
    Bool(bool),
    Int(i32),
    Float(f32),
    Text(String),
    Vec3(Vec3),
    Quat(Quat),
    Color(Color),
    Raw(Json),
}

/// Flat in-memory `Archive` for fast component cloning without `serde_json::Map` DOM overhead.
#[derive(Default)]
struct CopyArchive {
    vals: Vec<CopyVal>,
    cursor: usize,
    reading: bool,
}

impl CopyArchive {
    fn reset_write(&mut self) {
        self.vals.clear();
        self.cursor = 0;
        self.reading = false;
    }
    fn reset_read(&mut self) {
        self.cursor = 0;
        self.reading = true;
    }
}

impl Archive for CopyArchive {
    fn reading(&self) -> bool {
        self.reading
    }
    fn bool(&mut self, _p: &PropInfo, x: &mut bool) {
        if self.reading {
            if let Some(CopyVal::Bool(v)) = self.vals.get(self.cursor) {
                *x = *v;
            }
            self.cursor += 1;
        } else {
            self.vals.push(CopyVal::Bool(*x));
        }
    }
    fn int(&mut self, _p: &PropInfo, x: &mut i32) {
        if self.reading {
            if let Some(CopyVal::Int(v)) = self.vals.get(self.cursor) {
                *x = *v;
            }
            self.cursor += 1;
        } else {
            self.vals.push(CopyVal::Int(*x));
        }
    }
    fn float(&mut self, _p: &PropInfo, x: &mut f32) {
        if self.reading {
            if let Some(CopyVal::Float(v)) = self.vals.get(self.cursor) {
                *x = *v;
            }
            self.cursor += 1;
        } else {
            self.vals.push(CopyVal::Float(*x));
        }
    }
    fn text(&mut self, _p: &PropInfo, x: &mut String) {
        if self.reading {
            if let Some(CopyVal::Text(v)) = self.vals.get_mut(self.cursor) {
                *x = std::mem::take(v);
            }
            self.cursor += 1;
        } else {
            self.vals.push(CopyVal::Text(x.clone()));
        }
    }
    fn vector(&mut self, _p: &PropInfo, x: &mut Vec3) {
        if self.reading {
            if let Some(CopyVal::Vec3(v)) = self.vals.get(self.cursor) {
                *x = *v;
            }
            self.cursor += 1;
        } else {
            self.vals.push(CopyVal::Vec3(*x));
        }
    }
    fn rotation(&mut self, _p: &PropInfo, x: &mut Quat) {
        if self.reading {
            if let Some(CopyVal::Quat(v)) = self.vals.get(self.cursor) {
                *x = *v;
            }
            self.cursor += 1;
        } else {
            self.vals.push(CopyVal::Quat(*x));
        }
    }
    fn colour(&mut self, _p: &PropInfo, x: &mut Color) {
        if self.reading {
            if let Some(CopyVal::Color(v)) = self.vals.get(self.cursor) {
                *x = *v;
            }
            self.cursor += 1;
        } else {
            self.vals.push(CopyVal::Color(*x));
        }
    }
    fn choice(&mut self, p: &PropInfo, x: &mut i32, _names: &[&str]) {
        self.int(p, x);
    }
    fn asset_ref(&mut self, p: &PropInfo, x: &mut String) {
        self.text(p, x);
    }
    fn raw(&mut self, _p: &PropInfo, x: &mut Json) {
        if self.reading {
            if let Some(CopyVal::Raw(v)) = self.vals.get_mut(self.cursor) {
                *x = std::mem::take(v);
            }
            self.cursor += 1;
        } else {
            self.vals.push(CopyVal::Raw(x.clone()));
        }
    }
}
