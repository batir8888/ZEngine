//! Prefab instances: linking, property overrides, applying/reverting and propagation of asset changes.
//!
//! An instance is an ordinary hierarchy of objects whose `prefab_*` fields point at an asset. The scene stores
//! the full state of every instance object plus the list of properties that differ from the asset
//! ("overrides"). Every other property follows the asset: it is refreshed when a scene opens and whenever the
//! asset changes.
//!
//! Port of the C++ `PrefabSystem`. Its process-wide bookkeeping (what each asset looked like when instances
//! were last synchronised) lives in the [`AssetDatabase`].

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;

use serde_json::Map;
use zengine_core::{FastMap, FastSet, Json, NULL_ID, ObjectId, files};
use zengine_scene::components::ScriptComponent;
use zengine_scene::{JsonReader, Scene, SceneSerializer, Transform};

use crate::AssetDatabase;

#[derive(Default)]
pub(crate) struct PrefabState {
    /// Prefab stamp each asset's instances were last synchronised with.
    sync_stamps: FastMap<String, u64>,
    /// The asset document each instance was last synchronised with (tells user edits from asset edits).
    last_docs: FastMap<String, Arc<Json>>,
    /// Non-zero while prefabs are resolved/merged in a scratch scene: the bookkeeping above must not change.
    scratch: u32,
    /// Prefabs being resolved (cycle detection).
    pub(crate) resolving: Vec<String>,
}

// ---------------------------------------------------------------------------------------------- helpers

fn subtree(scene: &Scene, go: ObjectId, out: &mut Vec<ObjectId>) {
    out.push(go);
    for &c in scene.transform(go).children() {
        subtree(scene, c, out);
    }
}

fn all_of(scene: &Scene, root: ObjectId) -> Vec<ObjectId> {
    let mut v = Vec::new();
    subtree(scene, root, &mut v);
    v
}

fn id_of(o: &Json, key: &str) -> ObjectId {
    o.get(key).and_then(Json::as_u64).unwrap_or(0) as ObjectId
}

fn str_of<'a>(o: &'a Json, key: &str, def: &'a str) -> &'a str {
    o.get(key).and_then(Json::as_str).unwrap_or(def)
}

fn objects(doc: &Json) -> &[Json] {
    doc.get("objects").and_then(Json::as_array).map_or(&[], Vec::as_slice)
}

fn find_object(doc: &Json, src: ObjectId) -> Option<&Json> {
    objects(doc).iter().find(|o| o.is_object() && id_of(o, "id") == src)
}

/// JSON equality with numbers compared by value (like nlohmann: 1 == 1.0).
fn json_eq(a: &Json, b: &Json) -> bool {
    match (a, b) {
        (Json::Number(x), Json::Number(y)) => match (x.as_i64(), y.as_i64(), x.as_u64(), y.as_u64()) {
            (Some(p), Some(q), _, _) => p == q,
            (_, _, Some(p), Some(q)) => p == q,
            _ => x.as_f64() == y.as_f64(),
        },
        (Json::Array(x), Json::Array(y)) => x.len() == y.len() && x.iter().zip(y).all(|(p, q)| json_eq(p, q)),
        (Json::Object(x), Json::Object(y)) => {
            x.len() == y.len() && x.iter().all(|(k, v)| y.get(k).is_some_and(|w| json_eq(v, w)))
        }
        _ => a == b,
    }
}

/// A component of a GameObject: its Transform or one of its boxed components.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Comp {
    Transform,
    Id(ObjectId),
}

fn type_of(scene: &Scene, c: Comp) -> &'static str {
    match c {
        Comp::Transform => Transform::TYPE_NAME,
        Comp::Id(id) => scene.component(id).map_or("", |e| e.data.type_name()),
    }
}

/// The `n`-th component of `type_name` on `go`.
fn nth_component(scene: &Scene, go: ObjectId, type_name: &str, n: usize) -> Option<Comp> {
    if type_name == Transform::TYPE_NAME {
        return (n == 0).then_some(Comp::Transform);
    }
    scene
        .get(go)?
        .components()
        .iter()
        .filter(|&&c| scene.component(c).is_some_and(|e| e.data.type_name() == type_name))
        .nth(n)
        .map(|&c| Comp::Id(c))
}

fn describe_json(scene: &mut Scene, go: ObjectId, c: Comp) -> Map<String, Json> {
    match c {
        Comp::Transform => scene.transform(go).props_json(),
        Comp::Id(id) => scene.describe_component_json(id).unwrap_or_default(),
    }
}

fn enabled_of(scene: &Scene, c: Comp) -> bool {
    match c {
        Comp::Transform => true,
        Comp::Id(id) => scene.component(id).is_none_or(|e| e.enabled),
    }
}

fn set_enabled(scene: &mut Scene, c: Comp, on: bool) {
    if let Comp::Id(id) = c
        && let Some(e) = scene.component_mut(id)
    {
        e.enabled = on;
    }
}

fn read_into(scene: &mut Scene, go: ObjectId, c: Comp, props: &Json) {
    match c {
        Comp::Transform => scene.transform_mut(go).describe(&mut JsonReader::new(props)),
        Comp::Id(id) => {
            if let Some(e) = scene.component_mut(id) {
                e.data.describe(&mut JsonReader::new(props));
            }
        }
    }
}

/// Rewrites `{"$ref": id}` values through `map` (ids missing from the map become 0 when `drop_missing`).
fn remap_refs(j: &mut Json, map: &HashMap<ObjectId, ObjectId>, drop_missing: bool) {
    SceneSerializer::remap_refs(j, map, drop_missing);
}

fn is_root_transform_prop(type_name: &str, key: &str) -> bool {
    type_name == Transform::TYPE_NAME && matches!(key, "position" | "rotation" | "scale")
}

/// Instance objects below `root` that belong to the same asset, keyed by their id inside the asset.
fn linked_objects(scene: &Scene, root: ObjectId) -> HashMap<ObjectId, ObjectId> {
    let Some(asset) = scene.get(root).map(|o| &o.prefab_asset) else {
        return HashMap::new();
    };
    all_of(scene, root)
        .into_iter()
        .filter_map(|g| {
            let o = scene.get(g)?;
            (o.prefab_asset == *asset && o.prefab_source != 0).then_some((o.prefab_source, g))
        })
        .collect()
}

fn instance_to_source(linked: &HashMap<ObjectId, ObjectId>) -> HashMap<ObjectId, ObjectId> {
    linked.iter().map(|(&src, &go)| (go, src)).collect()
}

/// Differences between `go` and its prefab object `pobj`.
fn compute_overrides(
    scene: &mut Scene,
    go: ObjectId,
    pobj: &Json,
    instance_root: bool,
    inst_to_src: &HashMap<ObjectId, ObjectId>,
) -> Vec<String> {
    let mut out = Vec::new();
    {
        let Some(g) = scene.get(go) else { return out };
        if str_of(pobj, "name", "") != g.name {
            out.push("GameObject.name".into());
        }
        if pobj.get("active").and_then(Json::as_bool).unwrap_or(true) != g.active_self() {
            out.push("GameObject.active".into());
        }
        if str_of(pobj, "tag", "Untagged") != g.tag {
            out.push("GameObject.tag".into());
        }
        if pobj.get("layer").and_then(Json::as_i64).unwrap_or(0) != g.layer as i64 {
            out.push("GameObject.layer".into());
        }
    }
    let mut seen: HashMap<String, usize> = HashMap::new();
    for cj in pobj.get("components").and_then(Json::as_array).into_iter().flatten() {
        let ty = str_of(cj, "type", "").to_owned();
        let idx = *seen.entry(ty.clone()).and_modify(|n| *n += 1).or_insert(0);
        let Some(c) = nth_component(scene, go, &ty, idx) else {
            out.push(format!("-{ty}"));
            continue;
        };
        if cj.get("enabled").and_then(Json::as_bool).unwrap_or(true) != enabled_of(scene, c) {
            out.push(format!("{ty}.__enabled"));
        }
        let Some(props) = cj.get("props").and_then(Json::as_object) else { continue };
        let now = describe_json(scene, go, c);
        for (key, val) in props {
            if instance_root && is_root_transform_prop(&ty, key) {
                continue;
            }
            if ty == "Script"
                && key == "fields"
                && let Some(val_obj) = val.as_object()
            {
                let mut now_fields =
                    now.get("fields").filter(|f| f.is_object()).cloned().unwrap_or(Json::Object(Map::new()));
                remap_refs(&mut now_fields, inst_to_src, false);
                for (f, fv) in val_obj {
                    if !now_fields.get(f).is_some_and(|nv| json_eq(nv, fv)) {
                        out.push(format!("Script.fields.{f}"));
                    }
                }
                continue;
            }
            if !now.get(key).is_some_and(|nv| json_eq(nv, val)) {
                out.push(format!("{ty}.{key}"));
            }
        }
    }
    out
}

/// Applies the prefab object's data to `go` except for the listed overrides.
fn apply_object(
    scene: &mut Scene,
    go: ObjectId,
    pobj: &Json,
    instance_root: bool,
    src_to_inst: &HashMap<ObjectId, ObjectId>,
) {
    let Some(ov) = scene.get(go).map(|g| g.prefab_overrides.clone()) else { return };
    let has = |s: &str| ov.iter().any(|o| o == s);
    if !has("GameObject.active") {
        scene.set_active(go, pobj.get("active").and_then(Json::as_bool).unwrap_or(true));
    }
    if let Some(g) = scene.get_mut(go) {
        if !has("GameObject.name")
            && let Some(n) = pobj.get("name").and_then(Json::as_str)
        {
            g.name = n.to_owned();
        }
        if !has("GameObject.tag") {
            g.tag = str_of(pobj, "tag", "Untagged").to_owned();
        }
        if !has("GameObject.layer") {
            g.layer = pobj.get("layer").and_then(Json::as_i64).unwrap_or(0) as i32;
        }
    }
    let mut seen: HashMap<String, usize> = HashMap::new();
    for cj in pobj.get("components").and_then(Json::as_array).into_iter().flatten() {
        let ty = str_of(cj, "type", "").to_owned();
        let idx = *seen.entry(ty.clone()).and_modify(|n| *n += 1).or_insert(0);
        let c = match nth_component(scene, go, &ty, idx) {
            Some(c) => c,
            None => {
                if has(&format!("-{ty}")) {
                    continue; // intentionally removed from this instance
                }
                match scene.add_component(go, &ty) {
                    Some(id) => Comp::Id(id),
                    None => continue,
                }
            }
        };
        if !has(&format!("{ty}.__enabled")) {
            set_enabled(scene, c, cj.get("enabled").and_then(Json::as_bool).unwrap_or(true));
        }
        let Some(props) = cj.get("props").and_then(Json::as_object) else { continue };
        let mut patch = Map::new();
        for (key, val) in props {
            if instance_root && is_root_transform_prop(&ty, key) {
                continue;
            }
            if ty == "Script"
                && key == "fields"
                && let Some(val_obj) = val.as_object()
            {
                let Comp::Id(id) = c else { continue };
                let Some(sc) = scene.get_as_mut::<ScriptComponent>(id) else { continue };
                if !sc.fields.is_object() {
                    sc.fields = Json::Object(Map::new());
                }
                for (f, fv) in val_obj {
                    if has(&format!("Script.fields.{f}")) {
                        continue;
                    }
                    let mut v = fv.clone();
                    remap_refs(&mut v, src_to_inst, false);
                    sc.fields[f] = v;
                }
                continue;
            }
            if has(&format!("{ty}.{key}")) {
                continue;
            }
            patch.insert(key.clone(), val.clone());
        }
        if !patch.is_empty() {
            read_into(scene, go, c, &Json::Object(patch));
        }
    }
}

/// Recomputes override lists of one instance by comparing it with `doc`.
fn refresh_root(scene: &mut Scene, root: ObjectId, doc: &Json) {
    let linked = linked_objects(scene, root);
    let inst_to_src = instance_to_source(&linked);
    let doc_objs = objects(doc);
    let mut by_src: FastMap<ObjectId, &Json> = FastMap::with_capacity_and_hasher(doc_objs.len(), Default::default());
    for o in doc_objs {
        if o.is_object() {
            let id = id_of(o, "id");
            if id != 0 {
                by_src.entry(id).or_insert(o);
            }
        }
    }
    for (&src, &obj) in &linked {
        let ov = match by_src.get(&src) {
            Some(&pobj) => compute_overrides(scene, obj, pobj, obj == root, &inst_to_src),
            None => Vec::new(),
        };
        if let Some(o) = scene.get_mut(obj) {
            o.prefab_overrides = ov;
        }
    }
    // Objects of the asset that no longer exist in this instance were deleted on purpose.
    let removed: Vec<ObjectId> =
        doc_objs.iter().map(|o| id_of(o, "id")).filter(|&id| id != 0 && !linked.contains_key(&id)).collect();
    if let Some(r) = scene.get_mut(root) {
        r.prefab_removed = removed;
    }
}

fn unlink(scene: &mut Scene, g: ObjectId) {
    if let Some(o) = scene.get_mut(g) {
        o.prefab_asset.clear();
        o.prefab_source = 0;
        o.prefab_root = false;
        o.prefab_overrides.clear();
        o.prefab_removed.clear();
    }
}

fn instance_roots(scene: &Scene, asset: Option<&str>) -> Vec<ObjectId> {
    scene
        .objects()
        .iter()
        .copied()
        .filter(|&g| {
            scene.get(g).is_some_and(|o| {
                o.prefab_root && !o.prefab_asset.is_empty() && asset.is_none_or(|a| o.prefab_asset == a)
            })
        })
        .collect()
}

// ---------------------------------------------------------------------------------------------- public API

/// The instance root `go` belongs to.
pub fn root_of(scene: &Scene, go: ObjectId) -> Option<ObjectId> {
    let asset = &scene.get(go)?.prefab_asset;
    let mut t = Some(go);
    while let Some(g) = t {
        let o = scene.get(g)?;
        if o.prefab_root && o.prefab_asset == *asset {
            return Some(g);
        }
        t = scene.transform(g).parent();
    }
    None
}

pub fn is_instance(scene: &Scene, go: ObjectId) -> bool {
    scene.get(go).is_some_and(|o| !o.prefab_asset.is_empty())
}

/// Name of the asset file without extension (for display).
pub fn asset_name(db: &AssetDatabase, r: &str) -> String {
    let p = db.path_from_ref(r);
    if p.is_empty() {
        "(missing prefab)".into()
    } else {
        Path::new(&p).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
    }
}

/// Creates an instance of the prefab asset below `parent`; returns the root (`None` if the asset is missing).
pub fn instantiate(db: &mut AssetDatabase, scene: &mut Scene, r: &str, parent: Option<ObjectId>) -> Option<ObjectId> {
    let doc = db.load_prefab_doc(r)?;
    let mut created = HashMap::new();
    let roots = SceneSerializer::instantiate_mapped(scene, &doc, parent, &mut created);
    let &root = roots.first()?;
    for (&src, &go) in &created {
        let Some(o) = scene.get_mut(go) else { continue };
        o.prefab_asset = r.to_owned();
        o.prefab_source = src;
        o.prefab_root = false;
        o.prefab_overrides.clear();
        o.prefab_removed.clear();
    }
    if let Some(o) = scene.get_mut(root) {
        o.prefab_root = true;
    }
    if db.prefab.scratch == 0 {
        let stamp = db.prefab_stamp(r);
        db.prefab.sync_stamps.insert(r.to_owned(), stamp);
        db.prefab.last_docs.insert(r.to_owned(), Arc::clone(&doc));
    }
    Some(root)
}

/// Properties of `go` (and its components) that differ from the asset: "Type.property" strings.
pub fn overrides(db: &mut AssetDatabase, scene: &mut Scene, go: ObjectId) -> HashSet<String> {
    let Some(asset) = scene.get(go).map(|o| o.prefab_asset.clone()).filter(|a| !a.is_empty()) else {
        return HashSet::new();
    };
    let (Some(doc), Some(root)) = (db.load_prefab_doc(&asset), root_of(scene, go)) else { return HashSet::new() };
    let Some(src) = scene.get(go).map(|o| o.prefab_source) else { return HashSet::new() };
    let Some(pobj) = find_object(&doc, src) else { return HashSet::new() };
    let linked = linked_objects(scene, root);
    compute_overrides(scene, go, pobj, go == root, &instance_to_source(&linked)).into_iter().collect()
}

/// Recomputes the override lists of all instances (before a scene is saved).
pub fn refresh_overrides(db: &mut AssetDatabase, scene: &mut Scene) {
    for root in instance_roots(scene, None) {
        let Some(asset) = scene.get(root).map(|o| o.prefab_asset.clone()) else { continue };
        // The asset as it was when the instance was last in sync (falls back to the current file).
        if let Some(last) = db.prefab.last_docs.get(&asset).cloned() {
            refresh_root(scene, root, &last);
        } else if let Some(doc) = db.load_prefab_doc(&asset) {
            refresh_root(scene, root, &doc);
        } // missing asset: keep whatever was stored
    }
}

/// Brings non-overridden properties of one instance in line with its asset.
pub fn sync(db: &mut AssetDatabase, scene: &mut Scene, root: ObjectId) {
    let Some((asset, removed)) = scene.get(root).map(|o| (o.prefab_asset.clone(), o.prefab_removed.clone())) else {
        return;
    };
    let Some(doc) = db.load_prefab_doc(&asset) else { return };
    let mut linked = linked_objects(scene, root);

    // Pass 1: make sure every prefab object has an instance (children added to the asset appear).
    let mut skipped: HashSet<ObjectId> = HashSet::new();
    for o in objects(&doc) {
        let (src, parent_src) = (id_of(o, "id"), id_of(o, "parent"));
        if removed.contains(&src) || skipped.contains(&parent_src) {
            skipped.insert(src);
            continue;
        }
        if linked.contains_key(&src) {
            continue;
        }
        let Some(&parent) = linked.get(&parent_src) else { continue };
        let go = scene.create(str_of(o, "name", "GameObject"), Some(parent));
        if let Some(g) = scene.get_mut(go) {
            g.prefab_asset = asset.clone();
            g.prefab_source = src;
        }
        linked.insert(src, go);
    }

    // Pass 2: values.
    let src_to_inst: HashMap<ObjectId, ObjectId> = linked.clone();
    for o in objects(&doc) {
        let src = id_of(o, "id");
        if skipped.contains(&src) {
            continue;
        }
        if let Some(&go) = linked.get(&src) {
            apply_object(scene, go, o, go == root, &src_to_inst);
        }
    }
    scene.bump_structure();
    if db.prefab.scratch == 0 {
        let stamp = db.prefab_stamp(&asset);
        db.prefab.sync_stamps.insert(asset.clone(), stamp);
        db.prefab.last_docs.insert(asset, Arc::clone(&doc));
    }
}

/// Brings every instance of the scene in line with its asset (after a scene was loaded).
pub fn sync_all(db: &mut AssetDatabase, scene: &mut Scene) {
    for r in instance_roots(scene, None) {
        sync(db, scene, r);
    }
}

/// Detects prefab files that changed on disk and re-synchronises their instances (keeps overrides).
pub fn check_for_changes(db: &mut AssetDatabase, scene: &mut Scene) -> bool {
    let mut assets: Vec<String> = Vec::new();
    for r in instance_roots(scene, None) {
        let Some(a) = scene.get(r).map(|o| o.prefab_asset.clone()) else { continue };
        if !assets.contains(&a) {
            assets.push(a);
        }
    }
    if assets.is_empty() {
        return false;
    }
    db.new_stamp_epoch();
    let mut changed = false;
    for a in assets {
        let now = db.prefab_stamp(&a);
        match db.prefab.sync_stamps.get(&a) {
            None => {
                db.prefab.sync_stamps.insert(a, now);
                continue;
            }
            Some(&s) if s == now => continue,
            _ => {}
        }
        // Record what the user changed against the *old* asset first, then bring the rest up to date.
        changed = true;
        let roots = instance_roots(scene, Some(&a));
        if let Some(last) = db.prefab.last_docs.get(&a).cloned() {
            for &r in &roots {
                refresh_root(scene, r, &last);
            }
        }
        for r in roots {
            sync(db, scene, r);
        }
        db.prefab.sync_stamps.insert(a, now);
    }
    changed
}

/// Saves a scene document; instances first record which properties deviate from their asset.
pub fn save_scene(db: &mut AssetDatabase, scene: &mut Scene) -> Json {
    refresh_overrides(db, scene);
    SceneSerializer::save(scene)
}

/// Replaces the scene content and brings prefab instances up to date with their assets.
pub fn load_scene(db: &mut AssetDatabase, scene: &mut Scene, doc: &Json) -> bool {
    if !SceneSerializer::load(scene, doc) {
        return false;
    }
    sync_all(db, scene);
    true
}

// ---------------------------------------------------------------------------------------------- authoring

struct Scratch<'a>(&'a mut AssetDatabase);
impl<'a> Scratch<'a> {
    fn new(db: &'a mut AssetDatabase) -> Self {
        db.prefab.scratch += 1;
        Scratch(db)
    }
}
impl Drop for Scratch<'_> {
    fn drop(&mut self) {
        self.0.prefab.scratch -= 1;
    }
}

/// Builds the asset document for an instance, assigning fresh document ids to objects without one.
fn build_asset_doc(
    scene: &mut Scene,
    root: ObjectId,
    id_map: &mut HashMap<ObjectId, ObjectId>,
    first_free: ObjectId,
) -> Json {
    let all = all_of(scene, root);
    let root_asset = scene.get(root).map(|o| o.prefab_asset.clone()).unwrap_or_default();
    let mut next = first_free;
    for &g in &all {
        let Some(o) = scene.get(g) else { continue };
        if o.prefab_asset == root_asset && o.prefab_source != 0 {
            next = next.max(o.prefab_source + 1);
        }
    }
    if root_asset.is_empty() {
        for &g in &all {
            next = next.max(g + 1);
        }
    }
    for &g in &all {
        let Some(o) = scene.get(g) else { continue };
        let id = if !root_asset.is_empty() && o.prefab_asset == root_asset && o.prefab_source != 0 {
            o.prefab_source
        } else if root_asset.is_empty() {
            g
        } else {
            next += 1;
            next - 1
        };
        id_map.insert(g, id);
    }
    write_doc(scene, root, id_map, false)
}

fn has_links(doc: &Json) -> bool {
    objects(doc).iter().any(|o| o.is_object() && o.get("prefab").is_some())
}

fn max_doc_id(doc: &Json) -> ObjectId {
    objects(doc).iter().map(|o| id_of(o, "id")).max().unwrap_or(0)
}

/// Document id for an object that a nested prefab added after the outer prefab was last saved: derived from the
/// nested instance and the object's id in the nested asset, so every resolution gives it the same id.
fn derived_id(nested_root_doc_id: ObjectId, src: ObjectId) -> ObjectId {
    let mut h = 1469598103934665603u64;
    for v in [nested_root_doc_id as u64, src as u64] {
        for i in 0..4 {
            h ^= (v >> (i * 8)) & 0xFF;
            h = h.wrapping_mul(1099511628211);
        }
    }
    0x4000_0000 | (h & 0x3FFF_FFFF) as ObjectId
}

/// The asset document an instance was synchronised with (current one in scratch scenes).
fn synced_doc(db: &mut AssetDatabase, asset: &str) -> Option<Arc<Json>> {
    if db.prefab.scratch == 0
        && let Some(d) = db.prefab.last_docs.get(asset)
    {
        return Some(Arc::clone(d));
    }
    db.load_prefab_doc(asset)
}

/// Loads a stored prefab document into a scratch scene with its nested prefabs brought up to date. Fills doc id
/// <-> object maps and returns the prefab root.
fn load_resolved(
    db: &mut AssetDatabase,
    temp: &mut Scene,
    raw: &Json,
    doc_to_go: &mut HashMap<ObjectId, ObjectId>,
    go_to_doc: &mut HashMap<ObjectId, ObjectId>,
) -> Option<ObjectId> {
    let mut created = HashMap::new();
    let roots = SceneSerializer::instantiate_mapped(temp, raw, None, &mut created);
    if roots.is_empty() {
        return None;
    }
    sync_all(db, temp);
    for (&d, &go) in &created {
        doc_to_go.insert(d, go);
        go_to_doc.insert(go, d);
    }
    for go in temp.objects().to_vec() {
        if go_to_doc.contains_key(&go) {
            continue;
        }
        let rd = root_of(temp, go).and_then(|r| go_to_doc.get(&r).copied()).unwrap_or(0);
        let src = temp.get(go).map_or(0, |o| o.prefab_source);
        let mut d = derived_id(rd, src);
        while doc_to_go.contains_key(&d) {
            d += 1;
        }
        doc_to_go.insert(d, go);
        go_to_doc.insert(go, d);
    }
    let root_doc = objects(raw).first().map_or(0, |o| id_of(o, "id"));
    Some(doc_to_go.get(&root_doc).copied().unwrap_or(roots[0]))
}

fn write_doc(scene: &mut Scene, root: ObjectId, go_to_doc: &HashMap<ObjectId, ObjectId>, links: bool) -> Json {
    let mut doc = SceneSerializer::save_asset(scene, root, go_to_doc, links);
    // Object references between objects of the prefab use document ids; outside references are dropped.
    if let Some(objs) = doc.get_mut("objects").and_then(Json::as_array_mut) {
        for o in objs {
            for c in o.get_mut("components").and_then(Json::as_array_mut).into_iter().flatten() {
                if let Some(f) = c.get_mut("props").and_then(|p| p.get_mut("fields")) {
                    remap_refs(f, go_to_doc, true);
                }
            }
        }
    }
    doc
}

fn write_prefab_file(db: &mut AssetDatabase, r: &str, path: &str, doc: &Json) -> bool {
    let text = serde_json::to_string_pretty(doc).unwrap_or_default() + "\n";
    if files::write_text_file(db.absolute_path(path), &text).is_err() {
        return false;
    }
    db.invalidate_prefab(r);
    true
}

/// Stores a flattened document as the prefab `r`. When the stored file has nested prefabs (or is a variant), the
/// flat state is merged into it so the links survive and only differences from the nested assets become overrides.
fn write_flat_doc(db: &mut AssetDatabase, r: &str, flat: &Json) -> bool {
    let path = db.path_from_ref(r);
    if path.is_empty() {
        return false;
    }
    let raw = db.load_prefab_raw_doc(r);
    let out = match raw {
        Some(raw) if has_links(&raw) => {
            let scratch = Scratch::new(db);
            let db = &mut *scratch.0;
            let mut temp = Scene::new();
            let (mut doc_to_go, mut go_to_doc) = (HashMap::new(), HashMap::new());
            if load_resolved(db, &mut temp, &raw, &mut doc_to_go, &mut go_to_doc).is_none() {
                return false;
            }
            let mut keep = HashSet::new();
            // Objects: create missing ones, then parents and plain properties.
            for fo in objects(flat) {
                let d = id_of(fo, "id");
                keep.insert(d);
                if let std::collections::hash_map::Entry::Vacant(e) = doc_to_go.entry(d) {
                    let go = temp.create(str_of(fo, "name", "GameObject"), None);
                    e.insert(go);
                    go_to_doc.insert(go, d);
                }
            }
            let doc_to_temp = doc_to_go.clone();
            for fo in objects(flat) {
                let go = doc_to_go[&id_of(fo, "id")];
                let pd = id_of(fo, "parent");
                let parent = if pd != 0 { doc_to_go.get(&pd).copied() } else { None };
                if temp.transform(go).parent() != parent {
                    temp.set_parent(go, parent, false, None);
                }
                temp.set_active(go, fo.get("active").and_then(Json::as_bool).unwrap_or(true));
                if let Some(g) = temp.get_mut(go) {
                    if let Some(n) = fo.get("name").and_then(Json::as_str) {
                        g.name = n.to_owned();
                    }
                    g.tag = str_of(fo, "tag", "Untagged").to_owned();
                    g.layer = fo.get("layer").and_then(Json::as_i64).unwrap_or(0) as i32;
                    g.static_flags = fo.get("static").and_then(Json::as_i64).unwrap_or(0) as i32;
                }
                let old_comps = temp.get(go).map(|g| g.components().to_vec()).unwrap_or_default();
                for c in old_comps {
                    temp.remove_component(c);
                }
                for cj in fo.get("components").and_then(Json::as_array).into_iter().flatten() {
                    let ty = str_of(cj, "type", "");
                    let c = if ty == Transform::TYPE_NAME {
                        Comp::Transform
                    } else {
                        match temp.add_component(go, ty) {
                            Some(id) => Comp::Id(id),
                            None => continue,
                        }
                    };
                    set_enabled(&mut temp, c, cj.get("enabled").and_then(Json::as_bool).unwrap_or(true));
                    let Some(props) = cj.get("props") else { continue };
                    let mut props = props.clone();
                    if ty == "Script"
                        && let Some(f) = props.get_mut("fields")
                    {
                        remap_refs(f, &doc_to_temp, true);
                    }
                    read_into(&mut temp, go, c, &props);
                }
            }
            // Objects deleted from the prefab (children of deleted objects go with them).
            let gone: Vec<ObjectId> = doc_to_go.iter().filter(|(d, _)| !keep.contains(*d)).map(|(_, &g)| g).collect();
            let gone_set: FastSet<ObjectId> = gone.iter().copied().collect();
            for &go in &gone {
                let mut t = temp.transform(go).parent();
                let mut under_gone = false;
                while let Some(p) = t {
                    if gone_set.contains(&p) {
                        under_gone = true;
                        break;
                    }
                    t = temp.transform(p).parent();
                }
                if !under_gone && temp.is_alive(go) {
                    temp.destroy_immediate(go);
                }
            }
            // What now differs from the nested assets / the variant base becomes their overrides.
            for g in instance_roots(&temp, None) {
                let Some(a) = temp.get(g).map(|o| o.prefab_asset.clone()) else { continue };
                if let Some(nd) = db.load_prefab_doc(&a) {
                    refresh_root(&mut temp, g, &nd);
                }
            }
            let root_doc = objects(flat).first().map_or(0, |o| id_of(o, "id"));
            let Some(&root) = doc_to_go.get(&root_doc) else { return false };
            write_doc(&mut temp, root, &go_to_doc, true)
        }
        _ => flat.clone(),
    };
    write_prefab_file(db, r, &path, &out)
}

/// Flattens a stored prefab document (resolves nested prefabs and the variant base).
pub fn resolve_doc(db: &mut AssetDatabase, raw: &Json) -> Json {
    let scratch = Scratch::new(db);
    let mut temp = Scene::new();
    let (mut doc_to_go, mut go_to_doc) = (HashMap::new(), HashMap::new());
    match load_resolved(scratch.0, &mut temp, raw, &mut doc_to_go, &mut go_to_doc) {
        Some(root) => write_doc(&mut temp, root, &go_to_doc, false),
        None => raw.clone(),
    }
}

/// The asset a variant derives from (empty for an original prefab).
pub fn base_of(db: &mut AssetDatabase, r: &str) -> String {
    let Some(raw) = db.load_prefab_raw_doc(r) else { return String::new() };
    let Some(first) = objects(&raw).first() else { return String::new() };
    match first.get("prefab") {
        Some(p) if p.get("root").and_then(Json::as_bool).unwrap_or(false) => str_of(p, "asset", "").to_owned(),
        _ => String::new(),
    }
}

/// The prefabs nested in an asset.
pub fn nested_of(db: &mut AssetDatabase, r: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let Some(raw) = db.load_prefab_raw_doc(r) else { return out };
    for o in objects(&raw).iter().skip(1) {
        let Some(p) = o.get("prefab").filter(|p| p.get("root").and_then(Json::as_bool).unwrap_or(false)) else {
            continue;
        };
        let a = str_of(p, "asset", "");
        if !a.is_empty() && !out.iter().any(|x| x == a) {
            out.push(a.to_owned());
        }
    }
    out
}

/// A new variant of the prefab asset `base_ref` next to it; returns its path.
pub fn create_variant(db: &mut AssetDatabase, base_ref: &str) -> Option<String> {
    let base_path = db.path_from_ref(base_ref);
    if base_path.is_empty() {
        return None;
    }
    let scratch = Scratch::new(db);
    let db = &mut *scratch.0;
    let mut temp = Scene::new();
    let r = instantiate(db, &mut temp, base_ref, None)?;
    let stem = Path::new(&base_path).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    if let Some(o) = temp.get_mut(r) {
        o.name = format!("{stem} Variant");
    }
    let folder = base_path.rsplit_once('/').map_or("", |(f, _)| f).to_owned();
    create_asset(db, &mut temp, r, &folder, true)
}

/// Writes `root` (and its children) to a new .prefab asset in `folder` and turns the objects into an instance;
/// returns the new asset's path. Prefab instances below `root` stay linked to their assets (nested prefabs). With
/// `variant`, `root` must be an instance root and the new asset becomes a variant of its prefab.
pub fn create_asset(
    db: &mut AssetDatabase,
    scene: &mut Scene,
    root: ObjectId,
    folder: &str,
    variant: bool,
) -> Option<String> {
    let root_name = {
        let r = scene.get(root)?;
        if variant && (!r.prefab_root || r.prefab_asset.is_empty()) {
            return None;
        }
        r.name.clone()
    };
    let out_path = db.unique_path(folder, &root_name, ".prefab");
    let all = all_of(scene, root);
    // Nested instances keep their links (with up-to-date overrides); objects of the prefab `root` belongs to are
    // copied unless a variant is made; objects whose instance root is outside the subtree become plain objects.
    for &g in &all {
        if scene.get(g).is_none_or(|o| o.prefab_asset.is_empty()) {
            continue;
        }
        let r = root_of(scene, g);
        let inside = r.is_some_and(|r| all.contains(&r));
        if !inside || (!variant && r == Some(root)) {
            unlink(scene, g);
        }
    }
    for &g in &all {
        let Some(o) = scene.get(g) else { continue };
        if o.prefab_root && !o.prefab_asset.is_empty() {
            let a = o.prefab_asset.clone();
            if let Some(d) = synced_doc(db, &a) {
                refresh_root(scene, g, &d);
            }
        }
    }
    let id_map: HashMap<ObjectId, ObjectId> = all.iter().map(|&g| (g, g)).collect();
    let doc = write_doc(scene, root, &id_map, true);
    let text = serde_json::to_string_pretty(&doc).unwrap_or_default() + "\n";
    files::write_text_file(db.absolute_path(&out_path), &text).ok()?;
    db.refresh();
    let r = db.ref_from_path(&out_path);
    if r.is_empty() {
        return None;
    }
    // The objects become one instance of the new asset (its resolved form has the same ids).
    for &g in &all {
        unlink(scene, g);
        if let Some(o) = scene.get_mut(g) {
            o.prefab_asset = r.clone();
            o.prefab_source = g;
        }
    }
    if let Some(o) = scene.get_mut(root) {
        o.prefab_root = true;
    }
    if db.prefab.scratch == 0 {
        let stamp = db.prefab_stamp(&r);
        db.prefab.sync_stamps.insert(r.clone(), stamp);
        if let Some(resolved) = db.load_prefab_doc(&r) {
            db.prefab.last_docs.insert(r.clone(), resolved);
        }
    }
    Some(out_path)
}

/// Writes the whole instance back to its asset (including added/removed objects and components).
pub fn apply(db: &mut AssetDatabase, scene: &mut Scene, root: ObjectId) -> bool {
    let asset = scene.get(root).map(|o| o.prefab_asset.clone()).unwrap_or_default();
    if asset.is_empty() || db.path_from_ref(&asset).is_empty() {
        return false;
    }
    let first_free = db.load_prefab_raw_doc(&asset).map_or(1, |raw| max_doc_id(&raw) + 1);
    let mut id_map = HashMap::new();
    let flat = build_asset_doc(scene, root, &mut id_map, first_free);
    if !write_flat_doc(db, &asset, &flat) {
        return false;
    }
    let doc = db.load_prefab_doc(&asset).unwrap_or_else(|| Arc::new(flat));
    for g in all_of(scene, root) {
        let Some(o) = scene.get_mut(g) else { continue };
        if o.prefab_asset == asset || o.prefab_asset.is_empty() {
            o.prefab_asset = asset.clone();
            o.prefab_source = id_map.get(&g).copied().unwrap_or(NULL_ID);
            o.prefab_overrides.clear();
            o.prefab_removed.clear();
        }
    }
    if let Some(o) = scene.get_mut(root) {
        o.prefab_root = true;
    }
    // Other instances follow the new asset.
    let stamp = db.prefab_stamp(&asset);
    db.prefab.sync_stamps.insert(asset.clone(), stamp);
    db.prefab.last_docs.insert(asset.clone(), doc);
    for o in instance_roots(scene, Some(&asset)) {
        if o != root {
            sync(db, scene, o);
        }
    }
    true
}

/// Writes one component (`component`: a component id or the object's Transform id) to the asset.
pub fn apply_component(db: &mut AssetDatabase, scene: &mut Scene, go: ObjectId, component: ObjectId) -> bool {
    let Some(root) = root_of(scene, go) else { return false };
    let Some(asset) = scene.get(root).map(|o| o.prefab_asset.clone()) else { return false };
    let path = db.path_from_ref(&asset);
    let Some(doc_ptr) = db.load_prefab_doc(&asset) else { return false };
    if path.is_empty() {
        return false;
    }
    let c = if scene.transform(go).id == component { Comp::Transform } else { Comp::Id(component) };
    let ty = type_of(scene, c);
    // Index of `c` among components of its type.
    let idx = match c {
        Comp::Transform => 0,
        Comp::Id(id) => scene.get(go).map_or(0, |o| {
            o.components()
                .iter()
                .take_while(|&&x| x != id)
                .filter(|&&x| scene.component(x).is_some_and(|e| e.data.type_name() == ty))
                .count()
        }),
    };
    let enabled = enabled_of(scene, c);
    let mut props = describe_json(scene, go, c);
    if ty == "Script"
        && let Some(f) = props.get_mut("fields")
    {
        // Map references to ids inside the asset.
        let linked = linked_objects(scene, root);
        remap_refs(f, &instance_to_source(&linked), true);
    }
    let Some(src) = scene.get(go).map(|o| o.prefab_source) else { return false };
    let mut doc = (*doc_ptr).clone();
    if let Some(o) =
        doc.get_mut("objects").and_then(Json::as_array_mut).and_then(|a| a.iter_mut().find(|o| id_of(o, "id") == src))
    {
        let comps = o.get_mut("components").and_then(Json::as_array_mut);
        let mut found = false;
        if let Some(comps) = comps {
            let mut n = 0;
            for cj in comps.iter_mut() {
                if str_of(cj, "type", "") != ty {
                    continue;
                }
                n += 1;
                if n - 1 != idx {
                    continue;
                }
                cj["props"] = Json::Object(props.clone());
                if let Some(m) = cj.as_object_mut() {
                    if enabled {
                        m.remove("enabled");
                    } else {
                        m.insert("enabled".into(), false.into());
                    }
                }
                found = true;
            }
            if !found {
                let mut cj = Map::new();
                cj.insert("type".into(), ty.into());
                // A new component is described without the script reference remapping (as in C++).
                cj.insert("props".into(), Json::Object(describe_json(scene, go, c)));
                comps.push(Json::Object(cj));
            }
        }
    }
    if !write_flat_doc(db, &asset, &doc) {
        return false;
    }
    for r in instance_roots(scene, Some(&asset)) {
        sync(db, scene, r);
    }
    true
}

/// Resets one component's overrides (`component`: a component id or the object's Transform id).
pub fn revert_component(db: &mut AssetDatabase, scene: &mut Scene, go: ObjectId, component: ObjectId) {
    let Some(root) = root_of(scene, go) else { return };
    let Some(asset) = scene.get(root).map(|o| o.prefab_asset.clone()) else { return };
    let Some(doc) = db.load_prefab_doc(&asset) else { return };
    if scene.get(go).is_none_or(|o| find_object(&doc, o.prefab_source).is_none()) {
        return;
    }
    let c = if scene.transform(go).id == component { Comp::Transform } else { Comp::Id(component) };
    let prefix = format!("{}.", type_of(scene, c));
    // Dropping this component's overrides and syncing restores its values.
    if let Some(o) = scene.get_mut(go) {
        o.prefab_overrides.retain(|s| !s.starts_with(&prefix));
    }
    sync(db, scene, root);
}

/// Resets every override of the instance (also restores removed objects and components).
pub fn revert(db: &mut AssetDatabase, scene: &mut Scene, root: ObjectId) {
    for g in all_of(scene, root) {
        if let Some(o) = scene.get_mut(g) {
            o.prefab_overrides.clear();
        }
    }
    if let Some(o) = scene.get_mut(root) {
        o.prefab_removed.clear();
    }
    sync(db, scene, root);
}

/// Breaks the link: the objects become plain scene objects.
pub fn unpack(scene: &mut Scene, root: ObjectId) {
    let Some(asset) = scene.get(root).map(|o| o.prefab_asset.clone()) else { return };
    for g in all_of(scene, root) {
        if scene.get(g).is_some_and(|o| o.prefab_asset == asset) {
            unlink(scene, g);
        }
    }
}
