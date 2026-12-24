//! Scene methods (`scene.*`, `object.*`, `component.*`): objects and components of a scene, offline on its file or
//! live on the editor's open scene.
//!
//! Offline, the scene is loaded through the prefab system (instances follow their assets, as in the editor),
//! changed and saved as deterministic JSON; `dryRun` reports without writing.

use std::collections::{BTreeSet, HashMap};
use std::path::Path;

use serde_json::{Map, json};
use zengine_assets::AssetType;
use zengine_core::{Json, ObjectId};
use zengine_math::{Quat, Vec3};
use zengine_scene::components::{ScriptComponent, add_primitive_collider};
use zengine_scene::serializer::describe_to_json;
use zengine_scene::{ComponentRegistry, Scene, SceneSerializer};

use super::project::{self, collect_refs, dump, read_json};
use super::props::{Target, display_type, find_target, set_props};
use super::workspace::{Workspace, children_of, find_object, object_path, unknown_component_types};
use super::{Params, glob};
use crate::error::{CliError, CliResult, Kind, err};
use crate::methods::Method;
use crate::report::Report;

/// The scene a method works on.
pub struct Doc<'a> {
    /// Its project path (empty for a scene the editor never saved).
    pub path: &'a str,
    pub scene: &'a mut Scene,
    /// Component types of the file that are not registered (offline).
    pub unknown_types: &'a [String],
}

/// Adds `scene` and `dryRun` to the data of a change; "(dry run)" to its text.
pub fn annotate(data: &mut Json, human: String, path: &str, dry_run: bool) -> String {
    if let Json::Object(m) = data {
        m.insert("scene".into(), json!(path));
        m.insert("dryRun".into(), json!(dry_run));
    }
    if dry_run { format!("(dry run) {human}") } else { human }
}

/// A scene method on a scene file: `scene` (path or GUID), else the start scene. Changes are saved unless `dryRun`.
pub fn run_file(ws: &mut Workspace, m: &Method, p: &Params) -> CliResult<Report> {
    let path = ws.scene_path(p.opt_str("scene"))?;
    let mut file = ws.load_scene(&path)?;
    if m.mutates && !file.unknown_types.is_empty() {
        // Saving would drop them: refuse before changing anything.
        ws.save_scene(&mut file)?;
    }
    let dry = p.bool("dryRun");
    let mut warnings = ws.warnings();
    let agent = std::env::var("ZENGINE_AGENT").ok().filter(|s| !s.trim().is_empty());
    let prev_ns = file.scene.set_id_namespace(agent.as_deref());
    let doc = Doc { path: &path, scene: &mut file.scene, unknown_types: &file.unknown_types };
    let r = call(ws, m.name, p, doc, &mut warnings);
    file.scene.restore_id_namespace(prev_ns);
    let (mut data, mut human) = r?;
    if m.mutates {
        if !dry {
            ws.save_scene(&mut file)?;
        }
        human = annotate(&mut data, human, &path, dry);
    }
    Ok(Report::new(data).human(human).warnings(warnings))
}

/// The scene methods that work on scene files rather than on one scene: `scene.list`, `scene.new`,
/// `scene.validate`.
pub fn run_project(ws: &mut Workspace, method: &str, p: &Params) -> CliResult<Report> {
    match method {
        "scene.list" => list(ws),
        "scene.new" => new(ws, p.str("path")?, p.opt_str("template").unwrap_or("default"), p.bool("dryRun")),
        "scene.validate" => validate(ws, p.opt_str("scene")),
        _ => err(Kind::NotFound, format!("Unknown method '{method}'")),
    }
}

/// Mesh of a `primitive` parameter.
fn primitive_mesh(name: &str) -> CliResult<&'static str> {
    Ok(match name.to_ascii_lowercase().as_str() {
        "cube" => "Cube",
        "sphere" => "Sphere",
        "capsule" => "Capsule",
        "cylinder" => "Cylinder",
        "plane" => "Plane",
        "quad" => "Quad",
        _ => {
            return err(
                Kind::Usage,
                format!("Unknown primitive '{name}' (cube, sphere, capsule, cylinder, plane, quad)"),
            );
        }
    })
}

/// An optional object parameter.
fn opt_object(scene: &Scene, p: &Params, k: &str) -> CliResult<Option<ObjectId>> {
    match p.get(k) {
        Some(_) => Ok(Some(find_object(scene, &p.addr(k)?)?)),
        None => Ok(None),
    }
}

/// Runs a scene method on `doc`: (data, human text). Warnings go to `warnings`.
pub fn call(
    ws: &mut Workspace,
    method: &str,
    p: &Params,
    doc: Doc,
    warnings: &mut Vec<String>,
) -> CliResult<(Json, String)> {
    let Doc { path, scene, unknown_types } = doc;
    let warn = warnings;
    match method {
        "scene.tree" => {
            let depth = p.opt_u64("depth").map(|d| d as usize);
            tree(ws, path, scene, unknown_types, depth, p.bool("components"), warn)
        }
        "object.get" => get(ws, path, scene, &p.addr("object")?, p.opt_str("component")),
        "object.find" => find(path, scene, p.opt_str("name"), p.opt_str("tag"), p.opt_str("component")),
        "object.create" => {
            let name = p.str("name")?;
            let parent = opt_object(scene, p, "parent")?;
            let (pos, rot, scale) = (p.vec3("pos")?, p.vec3("rot")?, p.vec3("scale")?);
            let mesh = p.opt_str("primitive").map(primitive_mesh).transpose()?;
            let go = scene.create(name, parent);
            if let Some(mesh) = mesh {
                if let Some(mr) = scene.add_component(go, "MeshRenderer") {
                    let mut props = Map::new();
                    props.insert("mesh".into(), json!(format!("builtin:{mesh}")));
                    set_props(ws, scene, go, Target::Component(mr), &props, false, warn)?;
                }
                add_primitive_collider(scene, go, mesh);
                let y = match mesh {
                    "Plane" | "Quad" => 0.0,
                    "Capsule" | "Cylinder" => 1.0,
                    _ => 0.5,
                };
                scene.transform_mut(go).local_position = Vec3::new(0.0, y, 0.0);
            }
            {
                let mut t = scene.transform_mut(go);
                if let Some(p) = pos {
                    t.local_position = p;
                }
                if let Some(r) = rot {
                    t.local_rotation = Quat::euler(r);
                }
                if let Some(sc) = scale {
                    t.local_scale = sc;
                }
            }
            if let Some(t) = p.opt_str("tag") {
                set_tag(ws, scene, go, t, warn)?;
            }
            let mut added = Vec::new();
            for ty in p.strs("components") {
                let t = add_component(ws, scene, go, &ty, warn)?;
                added.push(target_type(scene, t));
            }
            let path = object_path(scene, go);
            let human = format!("Created '{path}' (id {go})");
            Ok((json!({"id": go, "path": path, "name": name, "components": added}), human))
        }
        "object.delete" => {
            let go = find_object(scene, &p.addr("object")?)?;
            let path = object_path(scene, go);
            let mut ids = Vec::new();
            subtree(scene, go, &mut ids);
            scene.destroy_immediate(go);
            Ok((json!({"id": go, "path": path, "deleted": ids}), format!("Deleted '{path}' ({} object(s))", ids.len())))
        }
        "object.rename" => {
            let name = p.str("name")?;
            if name.is_empty() {
                return err(Kind::Usage, "The new name is empty");
            }
            let go = find_object(scene, &p.addr("object")?)?;
            let old = object_path(scene, go);
            if let Some(o) = scene.get_mut(go) {
                o.name = name.to_owned();
            }
            let path = object_path(scene, go);
            Ok((json!({"id": go, "oldPath": old, "path": path}), format!("Renamed '{old}' to '{path}'")))
        }
        "object.reparent" => {
            let go = find_object(scene, &p.addr("object")?)?;
            let parent = p.addr("parent")?;
            let new_parent = if parent == "/" { None } else { Some(find_object(scene, &parent)?) };
            if let Some(np) = new_parent
                && (np == go || scene.is_descendant_of(np, go))
            {
                return err(Kind::Usage, "An object cannot become a child of itself or of its own children");
            }
            let old = object_path(scene, go);
            let siblings = children_of(scene, new_parent).into_iter().filter(|&c| c != go).count();
            let index = p.opt_u64("index").map(|i| (i as usize).min(siblings));
            scene.set_parent(go, new_parent, p.bool("keepWorld"), index);
            let path = object_path(scene, go);
            Ok((
                json!({"id": go, "oldPath": old, "path": path, "parent": new_parent}),
                format!("Moved '{old}' to '{path}'"),
            ))
        }
        "object.duplicate" => {
            let go = find_object(scene, &p.addr("object")?)?;
            let clone = duplicate(scene, go)?;
            let path = object_path(scene, clone);
            Ok((json!({"source": go, "id": clone, "path": path}), format!("Duplicated as '{path}' (id {clone})")))
        }
        "object.update" => {
            let go = find_object(scene, &p.addr("object")?)?;
            let (active, tag) = (p.opt_bool("active"), p.opt_str("tag"));
            let Some((old_active, old_tag)) = scene.get(go).map(|o| (o.active_self(), o.tag.clone())) else {
                return err(Kind::NotFound, "Object no longer exists");
            };
            if let Some(a) = active {
                scene.set_active(go, a);
            }
            if let Some(t) = tag {
                set_tag(ws, scene, go, t, warn)?;
            }
            let path = object_path(scene, go);
            match (active, tag) {
                (Some(a), None) => Ok((
                    json!({"id": go, "path": path, "old": old_active, "active": a}),
                    format!("{path}: active = {a}"),
                )),
                (None, Some(t)) => {
                    Ok((json!({"id": go, "path": path, "old": old_tag, "tag": t}), format!("{path}: tag = {t}")))
                }
                (Some(a), Some(t)) => Ok((
                    json!({"id": go, "path": path, "active": a, "tag": t, "old": {"active": old_active, "tag": old_tag}}),
                    format!("{path}: active = {a}, tag = {t}"),
                )),
                (None, None) => err(Kind::Usage, "object.update: give active and/or tag"),
            }
        }
        "component.add" | "component.remove" | "component.set" => component(ws, scene, method, p, warn),
        "prefab.create" | "prefab.instantiate" | "prefab.apply" | "prefab.revert" | "prefab.unpack" => {
            super::prefab::call(ws, method, p, scene)
        }
        _ => err(Kind::NotFound, format!("Unknown method '{method}'")),
    }
}

// ------------------------------------------------------------------------------------------------ helpers

fn subtree(scene: &Scene, go: ObjectId, out: &mut Vec<ObjectId>) {
    out.push(go);
    for c in children_of(scene, Some(go)) {
        subtree(scene, c, out);
    }
}

fn target_type(scene: &Scene, t: Target) -> String {
    match t {
        Target::Transform => "Transform".into(),
        Target::Component(c) => display_type(scene, c),
    }
}

fn set_tag(ws: &Workspace, scene: &mut Scene, go: ObjectId, tag: &str, warnings: &mut Vec<String>) -> CliResult<()> {
    if tag.is_empty() {
        return err(Kind::Usage, "The tag is empty (Untagged clears it)");
    }
    let tags = project::settings(&ws.root)?.all_tags();
    if !tags.iter().any(|t| t == tag) {
        warnings.push(format!(
            "'{tag}' is not a tag of the project (known: {}); add it with `zengine project settings set tags ...`",
            tags.join(", ")
        ));
    }
    if let Some(o) = scene.get_mut(go) {
        o.tag = tag.to_owned();
    }
    Ok(())
}

/// A copy of `go` and its children right after it (the editor's Duplicate).
fn duplicate(scene: &mut Scene, go: ObjectId) -> CliResult<ObjectId> {
    let doc = SceneSerializer::save_subtree(scene, go, true);
    let parent = scene.transform(go).parent();
    let roots = SceneSerializer::instantiate(scene, &doc, parent);
    let clone = *roots.first().ok_or_else(|| CliError::new(Kind::Internal, "Could not copy the object"))?;
    if !scene.get(go).is_some_and(|g| g.prefab_root) {
        // A copy of a part of a prefab instance is a set of new objects.
        let mut ids = Vec::new();
        subtree(scene, clone, &mut ids);
        for o in ids {
            if let Some(g) = scene.get_mut(o) {
                g.prefab_asset.clear();
                g.prefab_source = 0;
                g.prefab_root = false;
                g.prefab_overrides.clear();
                g.prefab_removed.clear();
            }
        }
    }
    if parent.is_none() {
        let (p, r, s) = {
            let t = scene.transform(go);
            (t.local_position, t.local_rotation, t.local_scale)
        };
        let mut t = scene.transform_mut(clone);
        t.local_position = p;
        t.local_rotation = r;
        t.local_scale = s;
    }
    let index = scene.sibling_index(go).map(|i| i + 1);
    scene.set_parent(clone, parent, false, index);
    Ok(clone)
}

/// Project paths of all `.cs` scripts from the already-scanned asset database (no extra directory walk).
fn script_paths<'a>(ws: &'a Workspace<'_>) -> Vec<&'a str> {
    ws.db
        .all()
        .iter()
        .filter(|r| !r.is_folder && r.asset_type == AssetType::Script && r.path.ends_with(".cs"))
        .map(|r| r.path.as_str())
        .collect()
}

fn word_after<'a>(text: &'a str, keyword: &str) -> Vec<(usize, &'a str)> {
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(i) = text[from..].find(keyword) {
        let at = from + i;
        from = at + keyword.len();
        let before_ok = at == 0 || !text.as_bytes()[at - 1].is_ascii_alphanumeric() && text.as_bytes()[at - 1] != b'_';
        let rest = &text[from..];
        if !before_ok || !rest.starts_with(char::is_whitespace) {
            continue;
        }
        let rest = rest.trim_start();
        let end = rest.find(|c: char| !(c.is_alphanumeric() || c == '_' || c == '.')).unwrap_or(rest.len());
        if end > 0 {
            out.push((at, &rest[..end]));
        }
    }
    out
}

fn check_script_class(ws: &Workspace, path: &str, name: &str, class: &str) -> Option<(String, String)> {
    let text = zengine_core::files::read_text_file(ws.absolute(path)).ok()?;
    if !word_after(&text, "class").iter().any(|(_, w)| *w == class) {
        return None;
    }
    let ns = word_after(&text, "namespace").first().map(|(_, n)| n.to_string());
    let full = match ns {
        Some(ns) if !name.contains('.') => format!("{ns}.{class}"),
        _ => name.to_owned(),
    };
    if name.contains('.') && full != name {
        return None;
    }
    Some((path.to_owned(), full))
}

/// The C# class `name` ("Spinner" or "Game.Spinner"): (file, fully-qualified name).
/// Checks files whose stem matches `class` first, then scans remaining `.cs` files lazily until the first match.
fn find_script_class(ws: &Workspace, name: &str) -> Option<(String, String)> {
    let class = name.rsplit('.').next().unwrap_or(name);
    let paths = script_paths(ws);
    for &p in &paths {
        if Path::new(p).file_stem().is_some_and(|s| s.eq_ignore_ascii_case(class))
            && let Some(hit) = check_script_class(ws, p, name, class)
        {
            return Some(hit);
        }
    }
    for &p in &paths {
        if !Path::new(p).file_stem().is_some_and(|s| s.eq_ignore_ascii_case(class))
            && let Some(hit) = check_script_class(ws, p, name, class)
        {
            return Some(hit);
        }
    }
    None
}

/// Adds a component by type name, or a Script component for a C# class of the project.
fn add_component(
    ws: &Workspace,
    scene: &mut Scene,
    go: ObjectId,
    ty: &str,
    warnings: &mut Vec<String>,
) -> CliResult<Target> {
    if ty == "Transform" {
        return err(Kind::Usage, "Every object has a Transform already");
    }
    if ty == "Script" {
        return err(Kind::Usage, "Add a script by its C# class name: `zengine scene component add <object> Spinner`");
    }
    if ComponentRegistry::has(ty) {
        if scene.find_component_by_name(go, ty).is_some() {
            warnings.push(format!("The object already had a {ty}; added another one"));
        }
        let cid = scene.add_component(go, ty).ok_or_else(|| CliError::new(Kind::Internal, "Could not add it"))?;
        return Ok(Target::Component(cid));
    }
    let Some((file, full)) = find_script_class(ws, ty) else {
        return err(
            Kind::NotFound,
            format!(
                "Unknown component type '{ty}': not a built-in type (see `zengine schema components`) and no C# class \
                 '{ty}' in the project's scripts"
            ),
        );
    };
    if full != ty {
        warnings.push(format!("Stored as the fully-qualified class {full} ({file})"));
    }
    let cid = scene
        .add(go, ScriptComponent { script_type: full, ..Default::default() })
        .ok_or_else(|| CliError::new(Kind::Internal, "Could not add it"))?;
    Ok(Target::Component(cid))
}

fn component_json(scene: &mut Scene, go: ObjectId, t: Target) -> Json {
    match t {
        Target::Transform => json!({"type": "Transform", "props": scene.transform(go).props_json()}),
        Target::Component(c) => {
            let Some(e) = scene.component_mut(c) else { return Json::Null };
            let mut m = Map::new();
            m.insert("type".into(), json!(e.data.type_name()));
            if let Some(s) = e.data.downcast_ref::<ScriptComponent>() {
                m.insert("script".into(), json!(s.script_type));
            }
            m.insert("id".into(), json!(c));
            m.insert("enabled".into(), json!(e.enabled));
            m.insert("props".into(), Json::Object(describe_to_json(&mut e.data)));
            Json::Object(m)
        }
    }
}

fn targets(scene: &Scene, go: ObjectId) -> Vec<Target> {
    let mut v = vec![Target::Transform];
    v.extend(scene.get(go).map(|g| g.components().to_vec()).unwrap_or_default().into_iter().map(Target::Component));
    v
}

/// Computes `(child_id, full_path)` for every sibling in `kids` in O(K) total without re-walking ancestors.
fn sibling_paths(scene: &Scene, kids: &[ObjectId], parent_path: &str) -> Vec<(ObjectId, String)> {
    let mut counts: HashMap<&str, usize> = HashMap::with_capacity(kids.len());
    let mut out = Vec::with_capacity(kids.len());
    for &id in kids {
        let name = scene.get(id).map_or("", |o| o.name.as_str());
        let nth = counts.entry(name).or_insert(0);
        *nth += 1;
        let full = match (parent_path.is_empty(), *nth) {
            (true, 1) => name.to_owned(),
            (true, n) => format!("{name}#{n}"),
            (false, 1) => format!("{parent_path}/{name}"),
            (false, n) => format!("{parent_path}/{name}#{n}"),
        };
        out.push((id, full));
    }
    out
}

fn object_json_with_path(
    ws: &Workspace,
    scene: &mut Scene,
    go: ObjectId,
    path: String,
    full: bool,
) -> Map<String, Json> {
    let mut m = Map::new();
    let Some(o) = scene.get(go) else { return m };
    m.insert("id".into(), json!(go));
    m.insert("name".into(), json!(o.name));
    m.insert("path".into(), Json::String(path));
    m.insert("active".into(), json!(o.active_self()));
    m.insert("tag".into(), json!(o.tag));
    m.insert("layer".into(), json!(o.layer));
    if o.static_flags != 0 {
        m.insert("static".into(), json!(o.static_flags));
    }
    if !o.prefab_asset.is_empty() {
        let path = ws.db.path_from_ref(&o.prefab_asset);
        m.insert(
            "prefab".into(),
            json!({"asset": o.prefab_asset, "path": if path.is_empty() { Json::Null } else { json!(path) }, "root": o.prefab_root}),
        );
    }
    let comps: Vec<Json> = targets(scene, go)
        .into_iter()
        .map(|t| if full { component_json(scene, go, t) } else { json!(target_type(scene, t)) })
        .collect();
    m.insert("components".into(), Json::Array(comps));
    m
}

fn object_json(ws: &Workspace, scene: &mut Scene, go: ObjectId, full: bool) -> Map<String, Json> {
    let path = object_path(scene, go);
    object_json_with_path(ws, scene, go, path, full)
}

fn tree_node(ws: &Workspace, scene: &mut Scene, go: ObjectId, path: String, depth: Option<usize>, full: bool) -> Json {
    let kids = children_of(scene, Some(go));
    let mut m = object_json_with_path(ws, scene, go, path.clone(), full);
    match depth {
        Some(0) if !kids.is_empty() => {
            m.insert("childCount".into(), json!(kids.len()));
        }
        _ => {
            let next = depth.map(|d| d.saturating_sub(1));
            let c: Vec<Json> = sibling_paths(scene, &kids, &path)
                .into_iter()
                .map(|(k, kpath)| tree_node(ws, scene, k, kpath, next, full))
                .collect();
            m.insert("children".into(), Json::Array(c));
        }
    }
    Json::Object(m)
}

fn tree_text(scene: &Scene, go: ObjectId, indent: usize, depth: Option<usize>, out: &mut String) {
    let Some(o) = scene.get(go) else { return };
    let comps: Vec<String> = scene
        .get(go)
        .map(|g| g.components().to_vec())
        .unwrap_or_default()
        .iter()
        .map(|&c| display_type(scene, c))
        .collect();
    let flags = format!(
        "{}{}{}",
        if o.active_self() { "" } else { " (inactive)" },
        if o.tag != "Untagged" { format!(" #{}", o.tag) } else { String::new() },
        if o.prefab_root { " [prefab]" } else { "" }
    );
    out.push_str(&format!("{}{} [{go}]{flags}  {}\n", "  ".repeat(indent), o.name, comps.join(", ")));
    if depth == Some(0) {
        return;
    }
    for c in children_of(scene, Some(go)) {
        tree_text(scene, c, indent + 1, depth.map(|d| d.saturating_sub(1)), out);
    }
}

// ------------------------------------------------------------------------------------------------ read methods

fn list(ws: &Workspace) -> CliResult<Report> {
    let s = project::settings(&ws.root)?;
    let in_build = s.scenes_in_build();
    let mut scenes = Vec::new();
    let mut human = String::new();
    for r in ws.db.all().iter().filter(|r| r.asset_type == AssetType::Scene) {
        let guid = r.guid.to_string();
        let build = in_build.contains(&r.path);
        let start = r.path == s.start_scene;
        human +=
            &format!("{}{}{}\n", r.path, if start { "  (start)" } else { "" }, if build { "  (in build)" } else { "" });
        scenes.push(json!({"path": r.path, "guid": ws.guid_json(&r.path, &guid), "inBuild": build, "start": start}));
    }
    if scenes.is_empty() {
        human = "No scenes".into();
    }
    Ok(Report::new(json!({"scenes": scenes})).human(human).warnings(ws.warnings()))
}

fn tree(
    ws: &Workspace,
    path: &str,
    scene: &mut Scene,
    unknown_types: &[String],
    depth: Option<usize>,
    full: bool,
    warnings: &mut Vec<String>,
) -> CliResult<(Json, String)> {
    let roots = scene.roots().to_vec();
    let root_paths = sibling_paths(scene, &roots, "");
    let objects: Vec<Json> =
        root_paths.into_iter().map(|(r, rpath)| tree_node(ws, scene, r, rpath, depth, full)).collect();
    let mut human = String::new();
    for &r in &roots {
        tree_text(scene, r, 0, depth, &mut human);
    }
    let count = scene.objects().len();
    human += &format!("{} ({count} objects)", if path.is_empty() { "(unsaved scene)" } else { path });
    let data = json!({"scene": path, "name": scene.name, "count": count, "objects": objects});
    if !unknown_types.is_empty() {
        warnings.push(format!("Unknown component types (not shown): {}", unknown_types.join(", ")));
    }
    Ok((data, human))
}

fn get(
    ws: &Workspace,
    path: &str,
    scene: &mut Scene,
    object: &str,
    component: Option<&str>,
) -> CliResult<(Json, String)> {
    let go = find_object(scene, object)?;
    let mut data = match component {
        Some(ty) => {
            let t = find_target(scene, go, ty)?;
            let mut m = Map::new();
            m.insert("id".into(), json!(go));
            m.insert("path".into(), json!(object_path(scene, go)));
            m.insert("component".into(), component_json(scene, go, t));
            m
        }
        None => {
            let mut m = object_json(ws, scene, go, true);
            let parent = scene.transform(go).parent();
            m.insert("parent".into(), json!(parent));
            let kids: Vec<Json> = children_of(scene, Some(go))
                .into_iter()
                .map(|c| json!({"id": c, "name": scene.get(c).map(|o| o.name.clone())}))
                .collect();
            m.insert("children".into(), Json::Array(kids));
            m
        }
    };
    data.insert("scene".into(), json!(path));
    let human = serde_json::to_string_pretty(&Json::Object(data.clone())).unwrap_or_default();
    Ok((Json::Object(data), human))
}

fn find(
    path: &str,
    scene: &Scene,
    name: Option<&str>,
    tag: Option<&str>,
    component: Option<&str>,
) -> CliResult<(Json, String)> {
    struct FindCtx<'a> {
        scene: &'a Scene,
        name: Option<&'a str>,
        tag: Option<&'a str>,
        component: Option<&'a str>,
        hits: Vec<Json>,
        human: String,
    }
    fn visit(ctx: &mut FindCtx<'_>, kids: &[ObjectId], parent_path: &str) {
        for (go, opath) in sibling_paths(ctx.scene, kids, parent_path) {
            if let Some(o) = ctx.scene.get(go) {
                let matched = !ctx.name.is_some_and(|n| !glob(n, &o.name))
                    && !ctx.tag.is_some_and(|t| o.tag != t)
                    && ctx.component.is_none_or(|ty| find_target(ctx.scene, go, ty).is_ok());
                if matched {
                    ctx.human += &format!("{opath} [{go}]\n");
                    ctx.hits.push(json!({"id": go, "name": o.name, "path": opath}));
                }
            }
            let ch = ctx.scene.transform(go).children();
            if !ch.is_empty() {
                visit(ctx, ch, &opath);
            }
        }
    }
    let mut ctx = FindCtx { scene, name, tag, component, hits: Vec::new(), human: String::new() };
    visit(&mut ctx, scene.roots(), "");
    let (hits, mut human) = (ctx.hits, ctx.human);
    if hits.is_empty() {
        human = "No matching objects".into();
    }
    Ok((json!({"scene": path, "objects": hits}), human))
}

// ------------------------------------------------------------------------------------------------ new

fn new(ws: &mut Workspace, path: &str, template: &str, dry_run: bool) -> CliResult<Report> {
    let mut path = ws.project_path(path);
    if !path.ends_with(".scene") {
        path += ".scene";
    }
    if !path.starts_with("Assets/") {
        return err(Kind::Usage, format!("'{path}': scenes live below Assets/"));
    }
    if template != "default" && template != "empty" {
        return err(Kind::Usage, format!("Unknown scene template '{template}' (default, empty)"));
    }
    if ws.absolute(&path).exists() {
        return err(Kind::AlreadyExists, format!("{path} already exists"));
    }
    let mut scene = Scene::new();
    scene.name = Path::new(&path).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    if template == "default" {
        // As File > New Scene in the editor.
        let cam = scene.create("Main Camera", None);
        if let Some(o) = scene.get_mut(cam) {
            o.tag = "MainCamera".into();
        }
        scene.transform_mut(cam).local_position = Vec3::new(0.0, 1.5, -6.0);
        scene.add_component(cam, "Camera");
        let sun = scene.create("Directional Light", None);
        scene.transform_mut(sun).local_rotation = Quat::euler(Vec3::new(50.0, -30.0, 0.0));
        scene.add_component(sun, "Light");
    }
    let objects = scene.objects().len();
    let mut guid = Json::Null;
    if !dry_run {
        ws.write_text(&path, &dump(&SceneSerializer::save(&mut scene)))?;
        ws.db.refresh();
        guid = json!(ws.db.ref_from_path(&path));
    }
    let human = format!("{}Created {path} ({objects} objects)", if dry_run { "(dry run) " } else { "" });
    Ok(Report::new(json!({"path": path, "guid": guid, "objects": objects, "dryRun": dry_run}))
        .human(human)
        .warnings(ws.warnings()))
}

// ------------------------------------------------------------------------------------------------ components

fn changes_json(changes: &[(String, Json, Json)]) -> (Json, String) {
    let mut human = String::new();
    let list: Vec<Json> = changes
        .iter()
        .map(|(k, old, new)| {
            human += &format!("  {k}: {old} -> {new}\n");
            json!({"prop": k, "old": old, "value": new})
        })
        .collect();
    (Json::Array(list), human)
}

fn component(
    ws: &mut Workspace,
    scene: &mut Scene,
    method: &str,
    p: &Params,
    warn: &mut Vec<String>,
) -> CliResult<(Json, String)> {
    let go = find_object(scene, &p.addr("object")?)?;
    let type_name = p.str("type")?;
    let force = p.bool("force");
    match method {
        "component.add" => {
            let values = p.obj("props").cloned().unwrap_or_default();
            let t = add_component(ws, scene, go, type_name, warn)?;
            let changes = set_props(ws, scene, go, t, &values, force, warn)?;
            let (changed, text) = changes_json(&changes);
            let path = object_path(scene, go);
            let ty = target_type(scene, t);
            let cid = match t {
                Target::Component(c) => c,
                Target::Transform => 0,
            };
            Ok((
                json!({"id": go, "path": path, "component": ty, "componentId": cid, "changes": changed}),
                format!("Added {ty} to '{path}'\n{text}"),
            ))
        }
        "component.remove" => {
            let t = find_target(scene, go, type_name)?;
            let Target::Component(cid) = t else { return err(Kind::Usage, "The Transform cannot be removed") };
            let ty = display_type(scene, cid);
            scene.remove_component(cid);
            let path = object_path(scene, go);
            Ok((json!({"id": go, "path": path, "component": ty}), format!("Removed {ty} from '{path}'")))
        }
        _ => {
            let values = p.obj("props").cloned().unwrap_or_default();
            if values.is_empty() {
                return err(Kind::Usage, "component.set: no properties given");
            }
            let t = find_target(scene, go, type_name)?;
            let changes = set_props(ws, scene, go, t, &values, force, warn)?;
            let (changed, text) = changes_json(&changes);
            let path = object_path(scene, go);
            let ty = target_type(scene, t);
            Ok((json!({"id": go, "path": path, "component": ty, "changes": changed}), format!("{path} {ty}:\n{text}")))
        }
    }
}

// ------------------------------------------------------------------------------------------------ validate

struct Issues {
    errors: Vec<Json>,
    warnings: Vec<Json>,
}

impl Issues {
    fn error(&mut self, kind: &str, message: String) {
        self.errors.push(json!({"type": kind, "message": message}));
    }
    fn warn(&mut self, kind: &str, message: String) {
        self.warnings.push(json!({"type": kind, "message": message}));
    }
}

fn validate_file(ws: &mut Workspace, path: &str, classes: &BTreeSet<String>) -> Json {
    let mut is = Issues { errors: Vec::new(), warnings: Vec::new() };
    let Some(doc) = read_json(&ws.absolute(path)) else {
        is.error("json", "Not valid JSON".into());
        return json!({"scene": path, "errors": is.errors, "warnings": is.warnings});
    };
    if doc.get("format").and_then(Json::as_str) != Some("zengine.scene") {
        is.error("format", "Not a zengine.scene document".into());
    }
    if doc.get("version").and_then(Json::as_i64).unwrap_or(1) > SceneSerializer::VERSION {
        is.warn("version", "Saved by a newer editor".into());
    }
    let objects = doc.get("objects").and_then(Json::as_array).cloned().unwrap_or_default();
    let mut seen = BTreeSet::new();
    for o in &objects {
        if let Some(id) = o.get("id").and_then(Json::as_i64)
            && !seen.insert(id)
        {
            is.error("object-id", format!("Duplicate object id {id}"));
        }
    }
    for o in &objects {
        let id = o.get("id").and_then(Json::as_i64).unwrap_or(0);
        let name = o.get("name").and_then(Json::as_str).unwrap_or("");
        let parent = o.get("parent").and_then(Json::as_i64).unwrap_or(0);
        if parent != 0 && !seen.contains(&parent) {
            is.error("object-ref", format!("'{name}' ({id}) has a missing parent {parent}"));
        }
        for c in o.get("components").and_then(Json::as_array).into_iter().flatten() {
            if c.get("type").and_then(Json::as_str) == Some("Script") {
                let class = c.pointer("/props/scriptType").and_then(Json::as_str).unwrap_or("");
                let short = class.rsplit('.').next().unwrap_or(class);
                if class.is_empty() {
                    is.warn("script", format!("'{name}' ({id}) has a Script component without a class"));
                } else if !classes.contains(class) && !classes.contains(short) {
                    is.warn("script", format!("'{name}' ({id}): no C# class {class} in the project's scripts"));
                }
            }
        }
    }
    for ty in unknown_component_types(&doc) {
        is.error("component-type", format!("Unknown component type '{ty}'"));
    }
    let mut guids = Vec::new();
    let mut refs = Vec::new();
    collect_refs(&doc, "", &mut guids, &mut refs);
    // May live in a registry package that is not resolved yet.
    let packages = read_json(&ws.root.join("Packages").join("manifest.json"))
        .and_then(|m| m.get("dependencies").and_then(Json::as_object).map(|d| d.len()))
        .unwrap_or(0);
    for (gd, ptr) in guids {
        if ws.db.find_by_guid(zengine_core::Guid::parse(&gd)).is_none() {
            let msg = format!("Reference to a missing asset {gd} at {ptr}");
            if packages > 0 {
                is.warn("asset-ref", msg);
            } else {
                is.error("asset-ref", msg);
            }
        }
    }
    for (id, ptr) in refs {
        if id != 0 && !seen.contains(&id) {
            is.error("object-ref", format!("{{\"$ref\": {id}}} at {ptr}: no object with that id"));
        }
    }
    if is.errors.is_empty() {
        let mut scene = Scene::new();
        if !zengine_assets::prefab::load_scene(&mut ws.db, &mut scene, &doc) {
            is.error("load", "The scene does not load".into());
        }
    }
    json!({"scene": path, "objects": objects.len(), "errors": is.errors, "warnings": is.warnings})
}

fn validate(ws: &mut Workspace, scene: Option<&str>) -> CliResult<Report> {
    let paths: Vec<String> = match scene {
        Some(s) => vec![ws.scene_path(Some(s))?],
        None => ws.db.all().iter().filter(|r| r.asset_type == AssetType::Scene).map(|r| r.path.clone()).collect(),
    };
    let mut classes = BTreeSet::new();
    let cs_files: Vec<String> = script_paths(ws).into_iter().map(str::to_owned).collect();
    for p in cs_files {
        let Ok(text) = zengine_core::files::read_text_file(ws.absolute(&p)) else { continue };
        let ns = word_after(&text, "namespace").first().map(|(_, n)| n.to_string());
        for (_, c) in word_after(&text, "class") {
            classes.insert(c.to_owned());
            if let Some(ns) = &ns {
                classes.insert(format!("{ns}.{c}"));
            }
        }
    }
    let results: Vec<Json> = paths.iter().map(|p| validate_file(ws, p, &classes)).collect();
    let count = |k: &str| results.iter().map(|r| r[k].as_array().map_or(0, Vec::len)).sum::<usize>();
    let (ne, nw) = (count("errors"), count("warnings"));
    let mut human = String::new();
    for r in &results {
        for (k, level) in [("errors", "error"), ("warnings", "warning")] {
            for x in r[k].as_array().into_iter().flatten() {
                human += &format!(
                    "{level:<7} {}: {}\n",
                    r["scene"].as_str().unwrap_or(""),
                    x["message"].as_str().unwrap_or("")
                );
            }
        }
    }
    human += &format!("{} scene(s) checked: {ne} error(s), {nw} warning(s)", results.len());
    let data = json!({"valid": ne == 0, "scenes": results});
    if ne > 0 {
        return Err(CliError::new(Kind::ValidationFailed, format!("{ne} error(s), {nw} warning(s)"))
            .with_data(data)
            .with_human(human));
    }
    Ok(Report::new(data).human(human).warnings(ws.warnings()))
}
