//! `zengine scene ...`: objects and components of scene files, offline.
//!
//! Every command loads the scene through the prefab system (instances follow their assets, as in the editor),
//! changes it and saves deterministic JSON; `--dry-run` reports without writing.

use std::collections::BTreeSet;
use std::path::Path;

use serde_json::{Map, json};
use zengine_assets::AssetType;
use zengine_core::{Json, ObjectId};
use zengine_math::{Quat, Vec3};
use zengine_scene::components::{ScriptComponent, add_primitive_collider};
use zengine_scene::serializer::describe_to_json;
use zengine_scene::{ComponentRegistry, Scene, SceneSerializer};

use crate::cli::{ComponentCmd, DryRun, Global, SceneCmd, SceneOpt, SceneTemplate};
use crate::cmd::{collect_refs, glob, read_json, walk_files};
use crate::exit::{CliError, CliResult, Kind, err};
use crate::output::{Out, Report};
use crate::project::{self, dump};
use crate::props::{Target, display_type, find_target, parse_value, parse_vec3, set_props};
use crate::workspace::{SceneFile, Workspace, children_of, find_object, object_path, unknown_component_types};

pub fn run(g: &Global, cmd: &SceneCmd, _out: &Out) -> CliResult<Report> {
    match cmd {
        SceneCmd::List => list(g),
        SceneCmd::New { path, template, w } => new(g, path, *template, w),
        SceneCmd::Tree { file, s, depth, components } => {
            tree(g, file.as_deref().or(s.scene.as_deref()), *depth, *components)
        }
        SceneCmd::Get { object, component, s } => get(g, object, component.as_deref(), s),
        SceneCmd::Find { name, tag, component, s } => find(g, name.as_deref(), tag.as_deref(), component.as_deref(), s),
        SceneCmd::Create { name, parent, pos, rot, scale, primitive, components, tag, s, w } => {
            edit(g, s, w, |ws, f, warn| {
                let parent = parent.as_deref().map(|p| find_object(&f.scene, p)).transpose()?;
                let go = f.scene.create(name, parent);
                if let Some(p) = primitive {
                    let mesh = p.mesh();
                    let mr = f.scene.add_component(go, "MeshRenderer").expect("registered");
                    let mut props = Map::new();
                    props.insert("mesh".into(), json!(format!("builtin:{mesh}")));
                    set_props(ws, &mut f.scene, go, Target::Component(mr), &props, false, warn)?;
                    add_primitive_collider(&mut f.scene, go, mesh);
                    let y = match mesh {
                        "Plane" | "Quad" => 0.0,
                        "Capsule" | "Cylinder" => 1.0,
                        _ => 0.5,
                    };
                    f.scene.transform_mut(go).local_position = Vec3::new(0.0, y, 0.0);
                }
                {
                    let mut t = f.scene.transform_mut(go);
                    if let Some(p) = pos {
                        t.local_position = parse_vec3(p)?;
                    }
                    if let Some(r) = rot {
                        t.local_rotation = Quat::euler(parse_vec3(r)?);
                    }
                    if let Some(sc) = scale {
                        t.local_scale = parse_vec3(sc)?;
                    }
                }
                if let Some(t) = tag {
                    set_tag(ws, &mut f.scene, go, t, warn)?;
                }
                let mut added = Vec::new();
                for ty in components {
                    let t = add_component(ws, &mut f.scene, go, ty, warn)?;
                    added.push(target_type(&f.scene, t));
                }
                let path = object_path(&f.scene, go);
                let human = format!("Created '{path}' (id {go})");
                Ok((json!({"id": go, "path": path, "name": name, "components": added}), human))
            })
        }
        SceneCmd::Delete { object, s, w } => edit(g, s, w, |_, f, _| {
            let go = find_object(&f.scene, object)?;
            let path = object_path(&f.scene, go);
            let mut ids = Vec::new();
            subtree(&f.scene, go, &mut ids);
            f.scene.destroy_immediate(go);
            Ok((json!({"id": go, "path": path, "deleted": ids}), format!("Deleted '{path}' ({} object(s))", ids.len())))
        }),
        SceneCmd::Rename { object, name, s, w } => edit(g, s, w, |_, f, _| {
            if name.is_empty() {
                return err(Kind::Usage, "The new name is empty");
            }
            let go = find_object(&f.scene, object)?;
            let old = object_path(&f.scene, go);
            f.scene.get_mut(go).expect("found").name = name.clone();
            let path = object_path(&f.scene, go);
            Ok((json!({"id": go, "oldPath": old, "path": path}), format!("Renamed '{old}' to '{path}'")))
        }),
        SceneCmd::Reparent { object, parent, keep_world, index, s, w } => edit(g, s, w, |_, f, _| {
            let go = find_object(&f.scene, object)?;
            let new_parent = if parent == "/" { None } else { Some(find_object(&f.scene, parent)?) };
            if let Some(p) = new_parent
                && (p == go || f.scene.is_descendant_of(p, go))
            {
                return err(Kind::Usage, "An object cannot become a child of itself or of its own children");
            }
            let old = object_path(&f.scene, go);
            let siblings = children_of(&f.scene, new_parent).into_iter().filter(|&c| c != go).count();
            f.scene.set_parent(go, new_parent, *keep_world, index.map(|i| i.min(siblings)));
            let path = object_path(&f.scene, go);
            Ok((
                json!({"id": go, "oldPath": old, "path": path, "parent": new_parent}),
                format!("Moved '{old}' to '{path}'"),
            ))
        }),
        SceneCmd::Duplicate { object, s, w } => edit(g, s, w, |_, f, _| {
            let go = find_object(&f.scene, object)?;
            let clone = duplicate(&mut f.scene, go)?;
            let path = object_path(&f.scene, clone);
            Ok((json!({"source": go, "id": clone, "path": path}), format!("Duplicated as '{path}' (id {clone})")))
        }),
        SceneCmd::SetActive { object, active, s, w } => edit(g, s, w, |_, f, _| {
            let go = find_object(&f.scene, object)?;
            let old = f.scene.get(go).expect("found").active_self();
            f.scene.set_active(go, *active);
            let path = object_path(&f.scene, go);
            Ok((json!({"id": go, "path": path, "old": old, "active": active}), format!("{path}: active = {active}")))
        }),
        SceneCmd::SetTag { object, tag, s, w } => edit(g, s, w, |ws, f, warn| {
            let go = find_object(&f.scene, object)?;
            let old = f.scene.get(go).expect("found").tag.clone();
            set_tag(ws, &mut f.scene, go, tag, warn)?;
            let path = object_path(&f.scene, go);
            Ok((json!({"id": go, "path": path, "old": old, "tag": tag}), format!("{path}: tag = {tag}")))
        }),
        SceneCmd::Component(c) => component(g, c),
        SceneCmd::Validate { file, s } => validate(g, file.as_deref().or(s.scene.as_deref())),
    }
}

// ------------------------------------------------------------------------------------------------ helpers

/// Loads the scene, runs `f`, saves unless `--dry-run`. `f` returns the data and the human text.
pub(super) fn edit(
    g: &Global,
    s: &SceneOpt,
    w: &DryRun,
    f: impl FnOnce(&mut Workspace, &mut SceneFile, &mut Vec<String>) -> CliResult<(Json, String)>,
) -> CliResult<Report> {
    let mut ws = Workspace::open_for(g.project.as_deref(), w.dry_run)?;
    let path = ws.scene_path(s.scene.as_deref())?;
    let mut file = ws.load_scene(&path)?;
    if !file.unknown_types.is_empty() {
        // Saving would drop them: refuse before changing anything.
        ws.save_scene(&mut file)?;
    }
    let mut warnings = ws.warnings();
    let (mut data, human) = f(&mut ws, &mut file, &mut warnings)?;
    if !w.dry_run {
        ws.save_scene(&mut file)?;
    }
    if let Json::Object(m) = &mut data {
        m.insert("scene".into(), json!(path));
        m.insert("dryRun".into(), json!(w.dry_run));
    }
    let human = if w.dry_run { format!("(dry run) {human}") } else { human };
    Ok(Report::new(data).human(human).warnings(warnings))
}

fn open_scene(g: &Global, scene: Option<&str>) -> CliResult<(Workspace, SceneFile)> {
    let mut ws = Workspace::read(g.project.as_deref())?;
    let path = ws.scene_path(scene)?;
    let file = ws.load_scene(&path)?;
    Ok((ws, file))
}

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
    scene.get_mut(go).expect("live object").tag = tag.to_owned();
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

/// The project's C# scripts: (project path, text).
fn scripts(ws: &Workspace) -> Vec<(String, String)> {
    let mut files = Vec::new();
    walk_files(&ws.root.join("Assets"), "cs", &mut files);
    for (_, dir) in ws.db.package_mounts() {
        walk_files(dir, "cs", &mut files);
    }
    files
        .into_iter()
        .filter_map(|p| {
            let text = zengine_core::files::read_text_file(&p).ok()?;
            Some((project::rel(&ws.root, &p), text))
        })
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

/// The C# class `name` ("Spinner" or "Game.Spinner"): (file, fully-qualified name).
fn find_script_class(ws: &Workspace, name: &str) -> Option<(String, String)> {
    let class = name.rsplit('.').next().unwrap_or(name);
    for (path, text) in scripts(ws) {
        if !word_after(&text, "class").iter().any(|(_, w)| *w == class) {
            continue;
        }
        let ns = word_after(&text, "namespace").first().map(|(_, n)| n.to_string());
        let full = match ns {
            Some(ns) if !name.contains('.') => format!("{ns}.{class}"),
            _ => name.to_owned(),
        };
        if name.contains('.') && full != name {
            continue;
        }
        return Some((path, full));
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
            let e = scene.component_mut(c).expect("component");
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

fn object_json(ws: &Workspace, scene: &mut Scene, go: ObjectId, full: bool) -> Map<String, Json> {
    let o = scene.get(go).expect("live object");
    let mut m = Map::new();
    m.insert("id".into(), json!(go));
    m.insert("name".into(), json!(o.name));
    m.insert("path".into(), json!(object_path(scene, go)));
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

fn tree_node(ws: &Workspace, scene: &mut Scene, go: ObjectId, depth: Option<usize>, full: bool) -> Json {
    let mut m = object_json(ws, scene, go, full);
    let kids = children_of(scene, Some(go));
    match depth {
        Some(0) if !kids.is_empty() => {
            m.insert("childCount".into(), json!(kids.len()));
        }
        _ => {
            let next = depth.map(|d| d.saturating_sub(1));
            let c: Vec<Json> = kids.into_iter().map(|k| tree_node(ws, scene, k, next, full)).collect();
            m.insert("children".into(), Json::Array(c));
        }
    }
    Json::Object(m)
}

fn tree_text(scene: &Scene, go: ObjectId, indent: usize, depth: Option<usize>, out: &mut String) {
    let o = scene.get(go).expect("live");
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

// ------------------------------------------------------------------------------------------------ read commands

fn list(g: &Global) -> CliResult<Report> {
    let ws = Workspace::read(g.project.as_deref())?;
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

fn tree(g: &Global, scene: Option<&str>, depth: Option<usize>, full: bool) -> CliResult<Report> {
    let (ws, mut f) = open_scene(g, scene)?;
    let roots = f.scene.roots().to_vec();
    let objects: Vec<Json> = roots.iter().map(|&r| tree_node(&ws, &mut f.scene, r, depth, full)).collect();
    let mut human = String::new();
    for &r in &roots {
        tree_text(&f.scene, r, 0, depth, &mut human);
    }
    let count = f.scene.objects().len();
    human += &format!("{} ({count} objects)", f.path);
    let data = json!({"scene": f.path, "name": f.scene.name, "count": count, "objects": objects});
    let mut warnings = ws.warnings();
    if !f.unknown_types.is_empty() {
        warnings.push(format!("Unknown component types (not shown): {}", f.unknown_types.join(", ")));
    }
    Ok(Report::new(data).human(human).warnings(warnings))
}

fn get(g: &Global, object: &str, component: Option<&str>, s: &SceneOpt) -> CliResult<Report> {
    let (ws, mut f) = open_scene(g, s.scene.as_deref())?;
    let go = find_object(&f.scene, object)?;
    let mut data = match component {
        Some(ty) => {
            let t = find_target(&f.scene, go, ty)?;
            let mut m = Map::new();
            m.insert("id".into(), json!(go));
            m.insert("path".into(), json!(object_path(&f.scene, go)));
            m.insert("component".into(), component_json(&mut f.scene, go, t));
            m
        }
        None => {
            let mut m = object_json(&ws, &mut f.scene, go, true);
            let parent = f.scene.transform(go).parent();
            m.insert("parent".into(), json!(parent));
            let kids: Vec<Json> = children_of(&f.scene, Some(go))
                .into_iter()
                .map(|c| json!({"id": c, "name": f.scene.get(c).map(|o| o.name.clone())}))
                .collect();
            m.insert("children".into(), Json::Array(kids));
            m
        }
    };
    data.insert("scene".into(), json!(f.path));
    let human = serde_json::to_string_pretty(&Json::Object(data.clone())).unwrap_or_default();
    Ok(Report::new(Json::Object(data)).human(human).warnings(ws.warnings()))
}

fn find(g: &Global, name: Option<&str>, tag: Option<&str>, component: Option<&str>, s: &SceneOpt) -> CliResult<Report> {
    let (ws, f) = open_scene(g, s.scene.as_deref())?;
    let mut hits = Vec::new();
    let mut human = String::new();
    let mut all = Vec::new();
    for r in f.scene.roots().to_vec() {
        subtree(&f.scene, r, &mut all);
    }
    for go in all {
        let o = f.scene.get(go).expect("live");
        if name.is_some_and(|n| !glob(n, &o.name)) || tag.is_some_and(|t| o.tag != t) {
            continue;
        }
        if let Some(ty) = component
            && find_target(&f.scene, go, ty).is_err()
        {
            continue;
        }
        let path = object_path(&f.scene, go);
        human += &format!("{path} [{go}]\n");
        hits.push(json!({"id": go, "name": o.name, "path": path}));
    }
    if hits.is_empty() {
        human = "No matching objects".into();
    }
    Ok(Report::new(json!({"scene": f.path, "objects": hits})).human(human).warnings(ws.warnings()))
}

// ------------------------------------------------------------------------------------------------ new

fn new(g: &Global, path: &str, template: SceneTemplate, w: &DryRun) -> CliResult<Report> {
    let mut ws = Workspace::open_for(g.project.as_deref(), w.dry_run)?;
    let mut path = ws.project_path(path);
    if !path.ends_with(".scene") {
        path += ".scene";
    }
    if !path.starts_with("Assets/") {
        return err(Kind::Usage, format!("'{path}': scenes live below Assets/"));
    }
    if ws.absolute(&path).exists() {
        return err(Kind::AlreadyExists, format!("{path} already exists"));
    }
    let mut scene = Scene::new();
    scene.name = Path::new(&path).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    if template == SceneTemplate::Default {
        // As File > New Scene in the editor.
        let cam = scene.create("Main Camera", None);
        scene.get_mut(cam).expect("created").tag = "MainCamera".into();
        scene.transform_mut(cam).local_position = Vec3::new(0.0, 1.5, -6.0);
        scene.add_component(cam, "Camera");
        let sun = scene.create("Directional Light", None);
        scene.transform_mut(sun).local_rotation = Quat::euler(Vec3::new(50.0, -30.0, 0.0));
        scene.add_component(sun, "Light");
    }
    let objects = scene.objects().len();
    let mut guid = Json::Null;
    if !w.dry_run {
        ws.write_text(&path, &dump(&SceneSerializer::save(&mut scene)))?;
        ws.db.refresh();
        guid = json!(ws.db.ref_from_path(&path));
    }
    let human = format!("{}Created {path} ({objects} objects)", if w.dry_run { "(dry run) " } else { "" });
    Ok(Report::new(json!({"path": path, "guid": guid, "objects": objects, "dryRun": w.dry_run}))
        .human(human)
        .warnings(ws.warnings()))
}

// ------------------------------------------------------------------------------------------------ components

fn props_arg(prop: Option<&str>, value: Option<&str>, props: Option<&str>) -> CliResult<Map<String, Json>> {
    if let Some(p) = props {
        return match serde_json::from_str::<Json>(p) {
            Ok(Json::Object(m)) => Ok(m),
            Ok(_) => err(Kind::Usage, "--props must be a JSON object"),
            Err(e) => err(Kind::Usage, format!("--props is not valid JSON: {e}")),
        };
    }
    match (prop, value) {
        (Some(p), Some(v)) => {
            let mut m = Map::new();
            m.insert(p.to_owned(), parse_value(v));
            Ok(m)
        }
        (Some(p), None) => err(Kind::Usage, format!("No value for '{p}'")),
        _ => err(Kind::Usage, "Give a property and a value, or --props '{...}'"),
    }
}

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

fn component(g: &Global, c: &ComponentCmd) -> CliResult<Report> {
    match c {
        ComponentCmd::Add { object, type_name, props, force, s, w } => edit(g, s, w, |ws, f, warn| {
            let go = find_object(&f.scene, object)?;
            let values = match props {
                Some(p) => props_arg(None, None, Some(p))?,
                None => Map::new(),
            };
            let t = add_component(ws, &mut f.scene, go, type_name, warn)?;
            let changes = set_props(ws, &mut f.scene, go, t, &values, *force, warn)?;
            let (changed, text) = changes_json(&changes);
            let path = object_path(&f.scene, go);
            let ty = target_type(&f.scene, t);
            let cid = match t {
                Target::Component(c) => c,
                Target::Transform => 0,
            };
            Ok((
                json!({"id": go, "path": path, "component": ty, "componentId": cid, "changes": changed}),
                format!("Added {ty} to '{path}'\n{text}"),
            ))
        }),
        ComponentCmd::Remove { object, type_name, s, w } => edit(g, s, w, |_, f, _| {
            let go = find_object(&f.scene, object)?;
            let t = find_target(&f.scene, go, type_name)?;
            let Target::Component(cid) = t else { return err(Kind::Usage, "The Transform cannot be removed") };
            let ty = display_type(&f.scene, cid);
            f.scene.remove_component(cid);
            let path = object_path(&f.scene, go);
            Ok((json!({"id": go, "path": path, "component": ty}), format!("Removed {ty} from '{path}'")))
        }),
        ComponentCmd::Set { object, type_name, prop, value, props, force, s, w } => edit(g, s, w, |ws, f, warn| {
            let go = find_object(&f.scene, object)?;
            let values = props_arg(prop.as_deref(), value.as_deref(), props.as_deref())?;
            let t = find_target(&f.scene, go, type_name)?;
            let changes = set_props(ws, &mut f.scene, go, t, &values, *force, warn)?;
            let (changed, text) = changes_json(&changes);
            let path = object_path(&f.scene, go);
            let ty = target_type(&f.scene, t);
            Ok((json!({"id": go, "path": path, "component": ty, "changes": changed}), format!("{path} {ty}:\n{text}")))
        }),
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
    let ids: Vec<i64> = objects.iter().filter_map(|o| o.get("id").and_then(Json::as_i64)).collect();
    let mut seen = BTreeSet::new();
    for id in &ids {
        if !seen.insert(*id) {
            is.error("object-id", format!("Duplicate object id {id}"));
        }
    }
    for o in &objects {
        let id = o.get("id").and_then(Json::as_i64).unwrap_or(0);
        let name = o.get("name").and_then(Json::as_str).unwrap_or("");
        let parent = o.get("parent").and_then(Json::as_i64).unwrap_or(0);
        if parent != 0 && !ids.contains(&parent) {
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
        if id != 0 && !ids.contains(&id) {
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

fn validate(g: &Global, scene: Option<&str>) -> CliResult<Report> {
    let mut ws = Workspace::read(g.project.as_deref())?;
    let paths: Vec<String> = match scene {
        Some(s) => vec![ws.scene_path(Some(s))?],
        None => ws.db.all().iter().filter(|r| r.asset_type == AssetType::Scene).map(|r| r.path.clone()).collect(),
    };
    let mut classes = BTreeSet::new();
    for (_, text) in scripts(&ws) {
        let ns = word_after(&text, "namespace").first().map(|(_, n)| n.to_string());
        for (_, c) in word_after(&text, "class") {
            classes.insert(c.to_owned());
            if let Some(ns) = &ns {
                classes.insert(format!("{ns}.{c}"));
            }
        }
    }
    let results: Vec<Json> = paths.iter().map(|p| validate_file(&mut ws, p, &classes)).collect();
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
