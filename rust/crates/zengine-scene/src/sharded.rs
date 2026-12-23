//! Sharded scene format (`<scene>.d/`) for conflict-free multi-agent and git workflows.
//!
//! A standard `zengine.scene` document can be split losslessly into one file per root subtree:
//! - `<scene>.d/manifest.json`: scene metadata (`name`, `settings`), ordered `roots` list, and `shards` map.
//! - `<scene>.d/objects/<slug>_<rootId>.json`: one root `GameObject` and all of its descendants in preorder.
//!
//! When merging shards back into a `zengine.scene` document, any new `.json` shard file dropped into
//! `<scene>.d/objects/` is automatically discovered even if `manifest.json` was not updated, so two agents
//! adding different root subtrees never conflict on the manifest.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::Serialize;
use serde_json::{Map, json};
use zengine_core::{FastMap, Json, NULL_ID, ObjectId, files};

pub const MANIFEST_FORMAT: &str = "zengine.scene.sharded";
pub const SHARD_FORMAT: &str = "zengine.scene.shard";
pub const VERSION: i64 = 1;

/// Summary of a [`write_sharded`] operation.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ShardWriteStats {
    pub total_shards: usize,
    pub written: usize,
    pub unchanged: usize,
    pub pruned: usize,
    pub manifest_written: bool,
}

/// Summary of a [`merge_sharded`] operation.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ShardMergeStats {
    pub shard_count: usize,
    pub discovered_shards: usize,
    pub object_count: usize,
}

/// Returns the sharded directory adjacent to a `.scene` file (e.g. `Main.scene` -> `Main.scene.d`).
pub fn shard_dir(scene_file: &Path) -> PathBuf {
    let mut os = scene_file.as_os_str().to_os_string();
    os.push(".d");
    PathBuf::from(os)
}

fn slugify(name: &str) -> String {
    let mut out = String::new();
    let mut prev_sep = false;
    for ch in name.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            prev_sep = false;
        } else if !prev_sep && !out.is_empty() {
            out.push('_');
            prev_sep = true;
        }
        if out.len() >= 40 {
            break;
        }
    }
    let trimmed = out.trim_matches('_');
    if trimmed.is_empty() { "object".to_owned() } else { trimmed.to_owned() }
}

/// Deterministic filename inside `<scene>.d/objects/` for a root subtree.
pub fn shard_filename(root_name: &str, root_id: ObjectId) -> String {
    format!("{}_{}.json", slugify(root_name), root_id)
}

fn obj_id(obj: &Json) -> Option<ObjectId> {
    obj.get("id").and_then(Json::as_u64).map(|v| v as ObjectId)
}

fn obj_parent(obj: &Json) -> ObjectId {
    obj.get("parent").and_then(Json::as_u64).map_or(NULL_ID, |v| v as ObjectId)
}

fn obj_name(obj: &Json) -> &str {
    obj.get("name").and_then(Json::as_str).unwrap_or("Object")
}

fn dump_serializable<T: Serialize>(doc: &T) -> Result<String, String> {
    serde_json::to_string_pretty(doc).map(|s| s + "\n").map_err(|e| format!("cannot serialize JSON: {e}"))
}

#[derive(Serialize)]
struct BorrowedShard<'a> {
    format: &'static str,
    version: i64,
    #[serde(rename = "rootId")]
    root_id: ObjectId,
    #[serde(rename = "rootName")]
    root_name: &'a str,
    objects: &'a [&'a Json],
}

fn write_if_changed(path: &Path, text: &str) -> Result<bool, String> {
    if let Ok(existing) = files::read_text_file(path)
        && existing == text
    {
        return Ok(false);
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("cannot create {}: {e}", parent.display()))?;
    }
    files::write_text_file(path, text).map_err(|e| format!("cannot write {}: {e}", path.display()))?;
    Ok(true)
}

/// Splits a `zengine.scene` JSON document into `<dir>/manifest.json` + `<dir>/objects/*.json`.
///
/// Only files whose content actually changed are rewritten on disk, preserving timestamps and minimizing
/// filesystem watcher noise. When `prune` is true, stale `.json` files in `<dir>/objects/` that no longer
/// correspond to any root object are deleted.
pub fn write_sharded(scene_doc: &Json, dir: &Path, prune: bool) -> Result<ShardWriteStats, String> {
    if scene_doc.get("format").and_then(Json::as_str) != Some("zengine.scene") {
        return Err("expected a 'zengine.scene' JSON document".into());
    }
    let name = scene_doc.get("name").and_then(Json::as_str).unwrap_or("Untitled");
    let settings = scene_doc.get("settings");
    let objects = scene_doc
        .get("objects")
        .and_then(Json::as_array)
        .ok_or_else(|| "scene document is missing 'objects' array".to_owned())?;

    let mut parent_by_id: FastMap<ObjectId, ObjectId> =
        FastMap::with_capacity_and_hasher(objects.len(), Default::default());
    for obj in objects {
        let Some(id) = obj_id(obj) else {
            return Err("scene object is missing numeric 'id'".into());
        };
        if parent_by_id.insert(id, obj_parent(obj)).is_some() {
            return Err(format!("duplicate object id {id} in scene document"));
        }
    }

    // Resolve each object to its root ancestor (with cycle protection).
    let find_root = |start: ObjectId| -> ObjectId {
        let mut cur = start;
        let mut hops = 0usize;
        while hops <= parent_by_id.len() {
            let parent = parent_by_id.get(&cur).copied().unwrap_or(NULL_ID);
            if parent == NULL_ID || !parent_by_id.contains_key(&parent) {
                return cur;
            }
            cur = parent;
            hops += 1;
        }
        start
    };

    let mut root_order: Vec<ObjectId> = Vec::new();
    let mut root_names: FastMap<ObjectId, &str> = FastMap::default();
    let mut groups: FastMap<ObjectId, Vec<&Json>> = FastMap::default();
    for obj in objects {
        let Some(id) = obj_id(obj) else { continue };
        let root_id = find_root(id);
        if !groups.contains_key(&root_id) {
            root_order.push(root_id);
        }
        if id == root_id {
            root_names.insert(root_id, obj_name(obj));
        }
        groups.entry(root_id).or_default().push(obj);
    }

    let objects_dir = dir.join("objects");
    std::fs::create_dir_all(&objects_dir).map_err(|e| format!("cannot create {}: {e}", objects_dir.display()))?;

    let mut stats = ShardWriteStats { total_shards: root_order.len(), ..Default::default() };
    let mut keep_files: HashSet<String> = HashSet::with_capacity(root_order.len());
    let mut shards_map = Map::new();

    struct ShardJob<'a> {
        root_id: ObjectId,
        root_name: &'a str,
        path: PathBuf,
        objects: Vec<&'a Json>,
    }

    let mut jobs: Vec<ShardJob<'_>> = Vec::with_capacity(root_order.len());
    for &root_id in &root_order {
        let root_name = root_names.get(&root_id).copied().unwrap_or("Object");
        let file_name = shard_filename(root_name, root_id);
        let rel_path = format!("objects/{file_name}");
        keep_files.insert(file_name.clone());
        shards_map.insert(root_id.to_string(), Json::String(rel_path));
        let shard_objects = groups.remove(&root_id).unwrap_or_default();
        jobs.push(ShardJob { root_id, root_name, path: objects_dir.join(&file_name), objects: shard_objects });
    }

    let write_one = |job: &ShardJob<'_>| -> Result<bool, String> {
        let shard_doc = BorrowedShard {
            format: SHARD_FORMAT,
            version: VERSION,
            root_id: job.root_id,
            root_name: job.root_name,
            objects: &job.objects,
        };
        let text = dump_serializable(&shard_doc)?;
        write_if_changed(&job.path, &text)
    };

    if jobs.len() >= 4 && !cfg!(target_os = "emscripten") {
        type WriteSlot = Mutex<Option<Result<bool, String>>>;
        let results: Vec<WriteSlot> = (0..jobs.len()).map(|_| Mutex::new(None)).collect();
        zengine_platform::JobSystem::get().parallel_for(jobs.len(), |i| {
            *results[i].lock().unwrap_or_else(|e| e.into_inner()) = Some(write_one(&jobs[i]));
        });
        for slot in results {
            let res = slot.into_inner().unwrap_or_else(|e| e.into_inner()).expect("shard job ran")?;
            if res {
                stats.written += 1;
            } else {
                stats.unchanged += 1;
            }
        }
    } else {
        for job in &jobs {
            if write_one(job)? {
                stats.written += 1;
            } else {
                stats.unchanged += 1;
            }
        }
    }

    if prune && let Ok(rd) = std::fs::read_dir(&objects_dir) {
        for entry in rd.flatten() {
            let p = entry.path();
            if p.extension().is_some_and(|e| e.eq_ignore_ascii_case("json"))
                && let Some(fname) = p.file_name().and_then(|n| n.to_str())
                && !keep_files.contains(fname)
                && std::fs::remove_file(&p).is_ok()
            {
                stats.pruned += 1;
            }
        }
    }

    let mut manifest = Map::new();
    manifest.insert("format".into(), MANIFEST_FORMAT.into());
    manifest.insert("version".into(), VERSION.into());
    manifest.insert("name".into(), name.into());
    manifest.insert("settings".into(), settings.cloned().unwrap_or_else(|| json!({})));
    manifest.insert("roots".into(), Json::Array(root_order.into_iter().map(Json::from).collect()));
    manifest.insert("shards".into(), Json::Object(shards_map));
    let manifest_text = dump_serializable(&Json::Object(manifest))?;
    stats.manifest_written = write_if_changed(&dir.join("manifest.json"), &manifest_text)?;

    Ok(stats)
}

fn validate_shard_rel_path(rel: &str) -> Result<PathBuf, String> {
    let norm = rel.replace('\\', "/");
    if norm.is_empty() || norm.starts_with('/') || norm.contains("..") {
        return Err(format!("invalid shard relative path '{rel}'"));
    }
    Ok(PathBuf::from(norm))
}

/// Reassembles a standard `zengine.scene` JSON document from `<dir>/manifest.json` and `<dir>/objects/*.json`.
///
/// Shards listed in `manifest.json` are loaded in manifest `roots` order; any additional `.json` shard files
/// present in `<dir>/objects/` are auto-discovered in sorted filename order and appended. Duplicate object IDs
/// across shards are rejected with a clear error naming both shard files.
pub fn merge_sharded(dir: &Path) -> Result<(Json, ShardMergeStats), String> {
    let manifest_path = dir.join("manifest.json");
    let manifest_text =
        files::read_text_file(&manifest_path).map_err(|e| format!("cannot read {}: {e}", manifest_path.display()))?;
    let manifest: Json = serde_json::from_str(&manifest_text)
        .map_err(|e| format!("{} is not valid JSON: {e}", manifest_path.display()))?;
    if manifest.get("format").and_then(Json::as_str) != Some(MANIFEST_FORMAT) {
        return Err(format!("{} is not a '{MANIFEST_FORMAT}' manifest", manifest_path.display()));
    }

    let name = manifest.get("name").and_then(Json::as_str).unwrap_or("Untitled").to_owned();
    let settings = manifest.get("settings").cloned().unwrap_or_else(|| json!({}));
    let shards_map = manifest.get("shards").and_then(Json::as_object);

    let mut ordered_shards: Vec<(String, PathBuf, bool)> = Vec::new();
    let mut listed_paths: HashSet<String> = HashSet::new();

    if let Some(roots) = manifest.get("roots").and_then(Json::as_array) {
        for r in roots {
            let Some(root_id) = r.as_u64() else { continue };
            let key = root_id.to_string();
            let Some(rel) = shards_map.and_then(|m| m.get(&key)).and_then(Json::as_str) else {
                return Err(format!("manifest lists root {root_id} without a matching entry in 'shards'"));
            };
            let rel_norm = rel.replace('\\', "/");
            let rel_pb = validate_shard_rel_path(&rel_norm)?;
            if listed_paths.insert(rel_norm.clone()) {
                ordered_shards.push((rel_norm, dir.join(rel_pb), false));
            }
        }
    }

    // Include any manifest `shards` entries not referenced in `roots` (sorted by key for determinism).
    if let Some(map) = shards_map {
        let mut extra: Vec<(&String, &Json)> = map.iter().collect();
        extra.sort_by_key(|(k, _)| *k);
        for (_, v) in extra {
            let Some(rel) = v.as_str() else { continue };
            let rel_norm = rel.replace('\\', "/");
            let rel_pb = validate_shard_rel_path(&rel_norm)?;
            if listed_paths.insert(rel_norm.clone()) {
                ordered_shards.push((rel_norm, dir.join(rel_pb), false));
            }
        }
    }

    // Auto-discover any extra `.json` shard files in `<dir>/objects/` not listed in manifest.json.
    let objects_dir = dir.join("objects");
    if let Ok(rd) = std::fs::read_dir(&objects_dir) {
        let mut extra_files: Vec<(String, PathBuf)> = Vec::new();
        for entry in rd.flatten() {
            let p = entry.path();
            if p.is_file()
                && p.extension().is_some_and(|e| e.eq_ignore_ascii_case("json"))
                && let Some(fname) = p.file_name().and_then(|n| n.to_str())
            {
                let rel_norm = format!("objects/{fname}");
                if !listed_paths.contains(&rel_norm) {
                    extra_files.push((rel_norm, p));
                }
            }
        }
        extra_files.sort_by(|a, b| a.0.cmp(&b.0));
        for (rel_norm, p) in extra_files {
            listed_paths.insert(rel_norm.clone());
            ordered_shards.push((rel_norm, p, true));
        }
    }

    let read_one = |(rel_norm, path, _): &(String, PathBuf, bool)| -> Result<Vec<Json>, String> {
        let text = files::read_text_file(path)
            .map_err(|e| format!("cannot read shard '{rel_norm}' ({}): {e}", path.display()))?;
        let mut shard: Json =
            serde_json::from_str(&text).map_err(|e| format!("shard '{rel_norm}' is not valid JSON: {e}"))?;
        if let Some(fmt) = shard.get("format").and_then(Json::as_str)
            && fmt != SHARD_FORMAT
        {
            return Err(format!("shard '{rel_norm}' has unexpected format '{fmt}' (expected '{SHARD_FORMAT}')"));
        }
        let Some(Json::Array(objs)) = shard.get_mut("objects").map(std::mem::take) else {
            return Err(format!("shard '{rel_norm}' is missing 'objects' array"));
        };
        Ok(objs)
    };

    let parsed: Vec<Result<Vec<Json>, String>> = if ordered_shards.len() >= 4 && !cfg!(target_os = "emscripten") {
        type ReadSlot = Mutex<Option<Result<Vec<Json>, String>>>;
        let slots: Vec<ReadSlot> = (0..ordered_shards.len()).map(|_| Mutex::new(None)).collect();
        zengine_platform::JobSystem::get().parallel_for(ordered_shards.len(), |i| {
            *slots[i].lock().unwrap_or_else(|e| e.into_inner()) = Some(read_one(&ordered_shards[i]));
        });
        slots.into_iter().map(|s| s.into_inner().unwrap_or_else(|e| e.into_inner()).expect("shard read ran")).collect()
    } else {
        ordered_shards.iter().map(read_one).collect()
    };

    let mut merged_objects: Vec<Json> = Vec::new();
    let mut seen_ids: FastMap<ObjectId, usize> = FastMap::default();
    let mut discovered_shards = 0usize;

    for (shard_idx, res) in parsed.into_iter().enumerate() {
        let objs = res?;
        let (rel_norm, _, discovered) = &ordered_shards[shard_idx];
        merged_objects.reserve(objs.len());
        for obj in objs {
            let Some(id) = obj_id(&obj) else {
                return Err(format!("shard '{rel_norm}' contains an object without numeric 'id'"));
            };
            if let Some(prev_idx) = seen_ids.insert(id, shard_idx) {
                let prev = &ordered_shards[prev_idx].0;
                return Err(format!("duplicate object id {id} in shard '{rel_norm}' (already defined in '{prev}')"));
            }
            merged_objects.push(obj);
        }
        if *discovered {
            discovered_shards += 1;
        }
    }

    let stats =
        ShardMergeStats { shard_count: ordered_shards.len(), discovered_shards, object_count: merged_objects.len() };

    let mut doc = Map::new();
    doc.insert("format".into(), "zengine.scene".into());
    doc.insert("version".into(), VERSION.into());
    doc.insert("name".into(), name.into());
    doc.insert("settings".into(), settings);
    doc.insert("objects".into(), Json::Array(merged_objects));
    Ok((Json::Object(doc), stats))
}

fn newest_mtime_in(dir: &Path) -> Option<std::time::SystemTime> {
    let mut best: Option<std::time::SystemTime> = None;
    let mut visit = |p: &Path| {
        if let Ok(t) = std::fs::metadata(p).and_then(|m| m.modified())
            && best.is_none_or(|b| t > b)
        {
            best = Some(t);
        }
    };
    visit(&dir.join("manifest.json"));
    if let Ok(rd) = std::fs::read_dir(dir.join("objects")) {
        for e in rd.flatten() {
            let p = e.path();
            if p.is_file() && p.extension().is_some_and(|x| x.eq_ignore_ascii_case("json")) {
                visit(&p);
            }
        }
    }
    best
}

/// True when `<scene_file>.d/manifest.json` exists and either `<scene_file>` is missing or any shard/manifest
/// inside `<scene_file>.d` is newer than `<scene_file>`.
pub fn sharded_is_newer(scene_file: &Path) -> bool {
    let dir = shard_dir(scene_file);
    if !dir.join("manifest.json").is_file() {
        return false;
    }
    let Ok(file_mtime) = std::fs::metadata(scene_file).and_then(|m| m.modified()) else {
        return true;
    };
    newest_mtime_in(&dir).is_some_and(|t| t > file_mtime)
}

/// Reads a scene document transparently from either `<scene>.d/` (when `path` is a sharded directory or an adjacent
/// `<path>.d/` has newer shards than `<path>`) or the flat `.scene` file.
pub fn read_scene_doc(path: &Path) -> Result<Json, String> {
    if path.is_dir() && path.join("manifest.json").is_file() {
        return merge_sharded(path).map(|(doc, _)| doc);
    }
    if sharded_is_newer(path) {
        return merge_sharded(&shard_dir(path)).map(|(doc, _)| doc);
    }
    let text = files::read_text_file(path).map_err(|e| format!("cannot read '{}': {e}", path.display()))?;
    serde_json::from_str::<Json>(&text).map_err(|e| format!("'{}' is not valid JSON: {e}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Scene, SceneSerializer};

    fn temp_dir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("zengine_sharded_test_{tag}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn round_trip_and_incremental_writes() {
        crate::components::register_builtin_components();
        let mut scene = Scene::new();
        scene.name = "Level1".into();
        let cam = scene.create("Main Camera", None);
        let player = scene.create("Player", None);
        let weapon = scene.create("Weapon", Some(player));
        let _tip = scene.create("Muzzle", Some(weapon));
        let _env = scene.create("Environment", None);

        let orig = SceneSerializer::save(&mut scene);
        let dir = temp_dir("roundtrip");
        let sdir = shard_dir(&dir.join("Level1.scene"));

        let st1 = write_sharded(&orig, &sdir, true).unwrap();
        assert_eq!(st1.total_shards, 3);
        assert_eq!(st1.written, 3);
        assert_eq!(st1.unchanged, 0);
        assert!(st1.manifest_written);
        assert!(sdir.join("objects").join(shard_filename("Main Camera", cam)).exists());

        // Re-sharding unchanged document writes nothing.
        let st2 = write_sharded(&orig, &sdir, true).unwrap();
        assert_eq!(st2.written, 0);
        assert_eq!(st2.unchanged, 3);
        assert!(!st2.manifest_written);

        // Merge back is lossless.
        let (merged, mstats) = merge_sharded(&sdir).unwrap();
        assert_eq!(mstats.shard_count, 3);
        assert_eq!(mstats.discovered_shards, 0);
        assert_eq!(mstats.object_count, 5);
        assert_eq!(merged, orig);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn auto_discovers_new_shard_and_rejects_duplicate_ids() {
        crate::components::register_builtin_components();
        let mut scene = Scene::new();
        scene.name = "Arena".into();
        let a = scene.create("Hero", None);
        let orig = SceneSerializer::save(&mut scene);

        let dir = temp_dir("discover");
        let sdir = shard_dir(&dir.join("Arena.scene"));
        write_sharded(&orig, &sdir, true).unwrap();

        // Simulate another agent dropping a brand-new shard file without touching manifest.json.
        let new_id: ObjectId = 0x1234_0001;
        let extra = json!({
            "format": SHARD_FORMAT,
            "version": VERSION,
            "rootId": new_id,
            "rootName": "Enemy",
            "objects": [{
                "id": new_id,
                "name": "Enemy",
                "active": true,
                "parent": 0,
                "components": []
            }]
        });
        files::write_text_file(
            sdir.join("objects").join(shard_filename("Enemy", new_id)),
            &dump_serializable(&extra).unwrap(),
        )
        .unwrap();

        let (merged, mstats) = merge_sharded(&sdir).unwrap();
        assert_eq!(mstats.shard_count, 2);
        assert_eq!(mstats.discovered_shards, 1);
        assert_eq!(mstats.object_count, 2);
        assert_eq!(merged["objects"].as_array().unwrap().len(), 2);

        // Now drop a conflicting shard reusing `a` id -> must fail with clear error.
        let dup = json!({
            "format": SHARD_FORMAT,
            "version": VERSION,
            "rootId": a,
            "rootName": "Duplicate",
            "objects": [{
                "id": a,
                "name": "Duplicate",
                "active": true,
                "parent": 0,
                "components": []
            }]
        });
        files::write_text_file(sdir.join("objects").join("duplicate_conflict.json"), &dump_serializable(&dup).unwrap())
            .unwrap();
        let err = merge_sharded(&sdir).unwrap_err();
        assert!(err.contains("duplicate object id"), "unexpected error: {err}");

        // Prune cleans up both unreferenced shards when writing the original scene again.
        let st = write_sharded(&orig, &sdir, true).unwrap();
        assert_eq!(st.pruned, 2);

        // read_scene_doc reads directly from `<scene>.d` when the flat `.scene` file is missing or older.
        let flat = dir.join("Arena.scene");
        let loaded = read_scene_doc(&flat).unwrap();
        assert_eq!(loaded["format"], "zengine.scene");
        assert_eq!(loaded["objects"].as_array().unwrap().len(), 1);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
