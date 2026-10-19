//! `zengine project ...`: offline commands on the project's files.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde_json::json;
use zengine_core::Json;
use zengine_engine::{ProjectSettings, create_project_from_template, is_project_directory};
use zengine_project::{
    EDITOR_VERSION, PROJECT_FORMAT, VersionCheck, check_project_version, read_project_version, upgrade_project,
};

use crate::cli::{Global, ProjectCmd, SettingsCmd};
use crate::exit::{CliError, CliResult, Kind, err};
use crate::output::{Out, Report};
use crate::project::{self, dump, rel};
use crate::spawn::{self, Tool};

pub fn run(g: &Global, cmd: &ProjectCmd, _out: &Out) -> CliResult<Report> {
    match cmd {
        ProjectCmd::New { dir, name, empty } => new(dir, name.as_deref(), *empty),
        ProjectCmd::Info => info(&project::find(g.project.as_deref())?),
        ProjectCmd::Settings(SettingsCmd::Get { key }) => {
            settings_get(&project::find(g.project.as_deref())?, key.as_deref())
        }
        ProjectCmd::Settings(SettingsCmd::Set { key, value, dry_run, force }) => {
            settings_set(&project::find(g.project.as_deref())?, key, value, *dry_run, *force)
        }
        ProjectCmd::Validate => validate(&project::find(g.project.as_deref())?),
        ProjectCmd::Upgrade { dry_run } => upgrade(&project::find(g.project.as_deref())?, *dry_run),
        ProjectCmd::Clean { library, temp, logs, all, dry_run } => {
            clean(&project::find(g.project.as_deref())?, *library || *all, *temp || *all, *logs || *all, *dry_run)
        }
        ProjectCmd::Open { scene } => open(g, &project::find(g.project.as_deref())?, scene.as_deref()),
    }
}

fn new(dir: &Path, name: Option<&str>, empty: bool) -> CliResult<Report> {
    let root = std::path::absolute(dir).unwrap_or_else(|_| dir.to_path_buf());
    if is_project_directory(&root) {
        return err(Kind::AlreadyExists, format!("'{}' already holds a project", root.display()));
    }
    let name = match name {
        Some(n) => n.to_owned(),
        None => root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "New Project".into()),
    };
    if !create_project_from_template(&root, &name, !empty) {
        return err(Kind::Internal, format!("Could not create the project in '{}'", root.display()));
    }
    let data = json!({
        "root": root.display().to_string(),
        "name": name,
        "template": if empty { "empty" } else { "demo" },
        "startScene": "Assets/Scenes/Main.scene",
    });
    Ok(Report::new(data).human(format!("Created project '{name}' at {}", root.display())))
}

pub(crate) fn files_with_ext(dir: &Path, ext: &str, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let mut entries: Vec<_> = rd.flatten().map(|e| e.path()).collect();
    entries.sort();
    for p in entries {
        if p.is_dir() {
            files_with_ext(&p, ext, out);
        } else if p.extension().is_some_and(|e| e.eq_ignore_ascii_case(ext)) {
            out.push(p);
        }
    }
}

pub(crate) fn read_json(path: &Path) -> Option<Json> {
    serde_json::from_str(&zengine_core::files::read_text_file(path).ok()?).ok()
}

fn version_check_name(c: VersionCheck) -> &'static str {
    match c {
        VersionCheck::Same => "same",
        VersionCheck::Older => "older",
        VersionCheck::Newer => "newer",
    }
}

fn info(root: &Path) -> CliResult<Report> {
    let s = project::settings(root)?;
    let v = read_project_version(root);
    let check = check_project_version(&v);
    let mut scenes = Vec::new();
    files_with_ext(&root.join("Assets"), "scene", &mut scenes);
    let mut scripts = Vec::new();
    files_with_ext(&root.join("Assets"), "cs", &mut scripts);
    let packages = read_json(&root.join("Packages").join("manifest.json"))
        .and_then(|m| m.get("dependencies").cloned())
        .unwrap_or_else(|| json!({}));
    let pid = project::editor_pid(root);
    let target = match s.build_target {
        0 => "windows",
        1 => "linux",
        _ => "host",
    };
    let data = json!({
        "root": root.display().to_string(),
        "productName": s.product_name,
        "companyName": s.company_name,
        "version": s.version,
        "startScene": s.start_scene,
        "buildScenes": s.build_scenes.iter().map(|b| json!({"path": b.path, "enabled": b.enabled})).collect::<Vec<_>>(),
        "scenesInBuild": s.scenes_in_build(),
        "buildTarget": target,
        "developmentBuild": s.development_build,
        "serverBuild": s.server_build,
        "editorVersion": v.editor_version,
        "format": v.format,
        "versionCheck": version_check_name(check),
        "openInEditor": pid.is_some(),
        "editorPid": pid,
        "packages": packages,
        "scenes": scenes.iter().map(|p| rel(root, p)).collect::<Vec<_>>(),
        "scripts": scripts.len(),
    });
    let mut human = format!(
        "{} ({}) {}\n  root:         {}\n  editor:       {} format {} ({})\n  start scene:  {}\n  in build:     {}\n  scenes:       {}\n  scripts:      {}\n",
        s.product_name,
        s.company_name,
        s.version,
        root.display(),
        if v.editor_version.is_empty() { "?" } else { &v.editor_version },
        v.format,
        version_check_name(check),
        s.start_scene,
        s.scenes_in_build().join(", "),
        scenes.len(),
        scripts.len()
    );
    if let Some(pid) = pid {
        human += &format!("  open in an editor (process {pid})\n");
    }
    Ok(Report::new(data).human(human))
}

// ------------------------------------------------------------------------------------------------ settings

enum Seg {
    Key(String),
    Index(usize),
}

fn parse_key(key: &str) -> CliResult<Vec<Seg>> {
    if key.is_empty() {
        return err(Kind::Usage, "Empty settings key");
    }
    Ok(key
        .split('.')
        .map(|s| match s.parse::<usize>() {
            Ok(i) => Seg::Index(i),
            Err(_) => Seg::Key(s.to_owned()),
        })
        .collect())
}

// A number indexes an array, or names a string key in an object ("layers": {"0": "Default", ...}).
fn lookup<'a>(mut j: &'a Json, path: &[Seg]) -> Option<&'a Json> {
    for s in path {
        j = match (s, j) {
            (Seg::Key(k), _) => j.get(k)?,
            (Seg::Index(i), Json::Object(m)) => m.get(&i.to_string())?,
            (Seg::Index(i), _) => j.get(*i)?,
        };
    }
    Some(j)
}

fn lookup_mut<'a>(mut j: &'a mut Json, path: &[Seg]) -> Option<&'a mut Json> {
    for s in path {
        j = match (s, j) {
            (Seg::Key(k), j) => j.get_mut(k)?,
            (Seg::Index(i), Json::Object(m)) => m.get_mut(&i.to_string())?,
            (Seg::Index(i), j) => j.get_mut(*i)?,
        };
    }
    Some(j)
}

fn known_keys(doc: &Json) -> Vec<String> {
    let mut keys: Vec<String> = ProjectSettings::KEYS.iter().map(|k| k.to_string()).collect();
    for k in doc.as_object().into_iter().flat_map(|m| m.keys()) {
        if !keys.contains(k) {
            keys.push(k.clone());
        }
    }
    keys
}

fn settings_get(root: &Path, key: Option<&str>) -> CliResult<Report> {
    let doc = project::read_settings_json(root)?;
    let Some(key) = key else {
        return Ok(Report::new(doc));
    };
    let path = parse_key(key)?;
    // Keys the file leaves out read as the engine's defaults.
    let defaults = ProjectSettings::from_json(&doc).to_json_full();
    let value = lookup(&doc, &path).or_else(|| lookup(&defaults, &path)).cloned().ok_or_else(|| {
        CliError::new(Kind::NotFound, format!("No setting '{key}'; known keys: {}", known_keys(&doc).join(", ")))
    })?;
    let human = match &value {
        Json::String(s) => s.clone(),
        other => serde_json::to_string_pretty(other).unwrap_or_default(),
    };
    Ok(Report::new(json!({"key": key, "value": value})).human(human))
}

fn settings_set(root: &Path, key: &str, value: &str, dry_run: bool, force: bool) -> CliResult<Report> {
    let mut doc = project::read_settings_json(root)?;
    if !doc.is_object() {
        return err(Kind::ProjectInvalid, "ProjectSettings.json is not a JSON object");
    }
    let path = parse_key(key)?;
    let Seg::Key(top) = &path[0] else { return err(Kind::Usage, "A settings key starts with a name") };
    let known = known_keys(&doc);
    if !known.contains(top) {
        return err(Kind::NotFound, format!("No setting '{top}'; known keys: {}", known.join(", ")));
    }
    let new_value: Json = serde_json::from_str(value).unwrap_or_else(|_| Json::String(value.to_owned()));
    // A key the file leaves out starts from the engine's default (so nested paths into it work).
    if doc.get(top).is_none() {
        let defaults = ProjectSettings::from_json(&doc).to_json_full();
        let d = defaults.get(top).cloned().unwrap_or(Json::Null);
        doc.as_object_mut().expect("object").insert(top.clone(), d);
    }
    let (last, parent_path) = path.split_last().expect("non-empty");
    let parent = lookup_mut(&mut doc, parent_path)
        .ok_or_else(|| CliError::new(Kind::NotFound, format!("No setting '{key}'")))?;
    let old = match (last, parent) {
        (Seg::Key(k), Json::Object(m)) => m.insert(k.clone(), new_value.clone()),
        (Seg::Index(i), Json::Object(m)) => m.insert(i.to_string(), new_value.clone()),
        (Seg::Index(i), Json::Array(a)) if *i < a.len() => Some(std::mem::replace(&mut a[*i], new_value.clone())),
        (Seg::Index(i), Json::Array(a)) if *i == a.len() => {
            a.push(new_value.clone());
            None
        }
        _ => return err(Kind::NotFound, format!("No setting '{key}'")),
    };
    let mut warnings = Vec::new();
    let normalized = ProjectSettings::from_json(&doc).to_json_full();
    let read_back = match lookup(&normalized, &path) {
        Some(n) if !same_value(n, &new_value) => Some(n.to_string()),
        // An engine key whose new value is not read back at all is dropped (e.g. a string build scene).
        None if ProjectSettings::KEYS.contains(&top.as_str()) && !(new_value.is_null() || new_value == "") => {
            Some("nothing".to_owned())
        }
        _ => None,
    };
    if let Some(n) = read_back {
        let msg = format!("The engine would read '{key}' as {n}, not {new_value} (wrong type or out of range)");
        if !force {
            return err(Kind::ValidationFailed, format!("{msg}; nothing written (--force writes it anyway)"));
        }
        warnings.push(msg);
    }
    if !dry_run {
        project::ensure_closed(root)?;
        zengine_core::files::write_text_file(project::settings_path(root), &dump(&doc))
            .map_err(|e| CliError::new(Kind::Internal, format!("Cannot write ProjectSettings.json: {e}")))?;
    }
    let data = json!({"key": key, "old": old, "value": new_value, "dryRun": dry_run});
    let human = format!(
        "{}{key}: {} -> {}",
        if dry_run { "(dry run) " } else { "" },
        old.map_or("(unset)".to_string(), |o| o.to_string()),
        new_value
    );
    Ok(Report::new(data).human(human).warnings(warnings))
}

/// Equal, numbers compared as the `f32` the engine stores (0.02 reads back as 0.019999999552965164).
pub(crate) fn same_value(a: &Json, b: &Json) -> bool {
    match (a, b) {
        (Json::Number(x), Json::Number(y)) => {
            let (x, y) = (x.as_f64().unwrap_or(f64::NAN), y.as_f64().unwrap_or(f64::NAN));
            x == y || (x - y).abs() <= 1e-6 * x.abs().max(y.abs()).max(1.0)
        }
        (Json::Array(x), Json::Array(y)) => x.len() == y.len() && x.iter().zip(y).all(|(p, q)| same_value(p, q)),
        (Json::Object(x), Json::Object(y)) => {
            x.len() == y.len() && x.iter().all(|(k, v)| y.get(k).is_some_and(|w| same_value(v, w)))
        }
        _ => a == b,
    }
}

// ------------------------------------------------------------------------------------------------ validate

struct Issues {
    errors: Vec<Json>,
    warnings: Vec<Json>,
}

impl Issues {
    fn error(&mut self, kind: &str, file: &str, message: String) {
        self.errors.push(json!({"type": kind, "file": file, "message": message}));
    }
    fn warn(&mut self, kind: &str, file: &str, message: String) {
        self.warnings.push(json!({"type": kind, "file": file, "message": message}));
    }
}

pub(crate) fn walk_all(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let mut entries: Vec<_> = rd.flatten().map(|e| e.path()).collect();
    entries.sort();
    for p in entries {
        out.push(p.clone());
        if p.is_dir() {
            walk_all(&p, out);
        }
    }
}

/// A GUID reference: 32 hex digits, optionally followed by `#sub-asset`.
fn guid_ref(s: &str) -> Option<String> {
    let head = s.get(..32)?;
    if !head.bytes().all(|c| c.is_ascii_hexdigit()) || (s.len() > 32 && s.as_bytes()[32] != b'#') {
        return None;
    }
    let g = head.to_ascii_lowercase();
    (g != "0".repeat(32)).then_some(g)
}

pub(crate) fn collect_refs(j: &Json, pointer: &str, guids: &mut Vec<(String, String)>, objs: &mut Vec<(i64, String)>) {
    match j {
        Json::String(s) => {
            if let Some(g) = guid_ref(s) {
                guids.push((g, pointer.to_owned()));
            }
        }
        Json::Array(a) => {
            for (i, x) in a.iter().enumerate() {
                collect_refs(x, &format!("{pointer}/{i}"), guids, objs);
            }
        }
        Json::Object(m) => {
            if m.len() == 1
                && let Some(id) = m.get("$ref").and_then(Json::as_i64)
            {
                objs.push((id, pointer.to_owned()));
                return;
            }
            for (k, x) in m {
                collect_refs(x, &format!("{pointer}/{k}"), guids, objs);
            }
        }
        _ => {}
    }
}

const REF_FILES: [&str; 7] = ["scene", "prefab", "mat", "controller", "anim", "mixer", "asset"];

fn validate(root: &Path) -> CliResult<Report> {
    let mut is = Issues { errors: Vec::new(), warnings: Vec::new() };
    let v = read_project_version(root);
    if check_project_version(&v) == VersionCheck::Newer {
        is.error(
            "version",
            "ProjectSettings/ProjectVersion.json",
            format!("Saved by editor {} (format {}); this is {EDITOR_VERSION} (format {PROJECT_FORMAT})", v.editor_version, v.format),
        );
    }

    // .meta files and GUIDs.
    let assets = root.join("Assets");
    let mut entries = Vec::new();
    walk_all(&assets, &mut entries);
    let mut known: BTreeMap<String, String> = BTreeMap::new();
    let mut meta_dirs = vec![(assets.clone(), entries.clone())];
    let packages_dir = root.join("Packages");
    let mut pkg_entries = Vec::new();
    walk_all(&packages_dir, &mut pkg_entries);
    meta_dirs.push((packages_dir, pkg_entries));
    let mut missing_meta = Vec::new();
    for (base, list) in &meta_dirs {
        let in_assets = *base == assets;
        for p in list {
            let r = rel(root, p);
            let is_meta = p.extension().is_some_and(|e| e == "meta");
            if !is_meta {
                if in_assets && !PathBuf::from(format!("{}.meta", p.display())).exists() {
                    missing_meta.push(r);
                }
                continue;
            }
            let target = p.with_extension("");
            if in_assets && !target.exists() {
                is.warn("meta", &r, "Orphan .meta: the asset it describes does not exist".into());
            }
            let Some(meta) = read_json(p) else {
                if in_assets {
                    is.error("meta", &r, "Not valid JSON".into());
                }
                continue;
            };
            let guid = meta.get("guid").and_then(Json::as_str).unwrap_or("");
            if guid.len() != 32 || !guid.bytes().all(|c| c.is_ascii_hexdigit()) {
                if in_assets {
                    is.error("guid", &r, format!("Invalid guid '{guid}' (32 hex digits expected)"));
                }
                continue;
            }
            let target_rel = rel(root, &target);
            if let Some(prev) = known.insert(guid.to_ascii_lowercase(), target_rel.clone()) {
                is.error("guid", &r, format!("Duplicate guid {guid}: also used by {prev}"));
            }
        }
    }

    if !missing_meta.is_empty() {
        let n = missing_meta.len();
        is.warnings.push(json!({
            "type": "meta",
            "file": "Assets",
            "message": format!("{n} file(s) and folder(s) have no .meta yet; the editor creates them (new GUIDs) when it opens the project"),
            "files": missing_meta,
        }));
    }

    // References inside scenes, prefabs, materials, controllers.
    let manifest_deps = read_json(&root.join("Packages").join("manifest.json"))
        .and_then(|m| m.get("dependencies").and_then(Json::as_object).map(|d| d.len()))
        .unwrap_or(0);
    let mut checked = 0;
    for p in entries.iter().filter(|p| p.extension().is_some_and(|e| REF_FILES.iter().any(|x| e == *x))) {
        let r = rel(root, p);
        let Some(doc) = read_json(p) else {
            is.error("json", &r, "Not valid JSON".into());
            continue;
        };
        checked += 1;
        let mut guids = Vec::new();
        let mut objs = Vec::new();
        collect_refs(&doc, "", &mut guids, &mut objs);
        for (g, ptr) in guids {
            if !known.contains_key(&g) {
                let msg = format!("Reference to a missing asset {g} at {ptr}");
                if manifest_deps > 0 {
                    // May live in a registry package this offline check does not resolve.
                    is.warn("asset-ref", &r, msg);
                } else {
                    is.error("asset-ref", &r, msg);
                }
            }
        }
        if let Some(objects) = doc.get("objects").and_then(Json::as_array) {
            let ids: Vec<i64> = objects.iter().filter_map(|o| o.get("id").and_then(Json::as_i64)).collect();
            let mut seen = std::collections::BTreeSet::new();
            for id in &ids {
                if !seen.insert(*id) {
                    is.error("object-id", &r, format!("Duplicate object id {id}"));
                }
            }
            for (id, ptr) in objs {
                if id != 0 && !ids.contains(&id) {
                    is.error("object-ref", &r, format!("{{\"$ref\": {id}}} at {ptr}: no object with that id"));
                }
            }
            for o in objects {
                let parent = o.get("parent").and_then(Json::as_i64).unwrap_or(0);
                if parent != 0 && !ids.contains(&parent) {
                    let id = o.get("id").and_then(Json::as_i64).unwrap_or(0);
                    is.error("object-ref", &r, format!("Object {id} has a missing parent {parent}"));
                }
            }
        }
    }

    // Scene lists.
    let s = project::settings(root)?;
    let settings_file = "ProjectSettings/ProjectSettings.json";
    if !s.start_scene.is_empty() && !root.join(&s.start_scene).is_file() {
        is.error("settings", settings_file, format!("startScene '{}' does not exist", s.start_scene));
    }
    for b in s.build_scenes.iter().filter(|b| b.enabled) {
        if !root.join(&b.path).is_file() {
            is.error("settings", settings_file, format!("Build scene '{}' does not exist", b.path));
        }
    }

    let (ne, nw) = (is.errors.len(), is.warnings.len());
    let data = json!({
        "valid": ne == 0,
        "errors": is.errors,
        "warnings": is.warnings,
        "assets": known.len(),
        "filesChecked": checked,
    });
    let line = |x: &Json, level: &str| {
        format!("{level:<7} {}: {}\n", x["file"].as_str().unwrap_or(""), x["message"].as_str().unwrap_or(""))
    };
    let mut human: String = data["errors"].as_array().into_iter().flatten().map(|x| line(x, "error")).collect();
    human += &data["warnings"].as_array().into_iter().flatten().map(|x| line(x, "warning")).collect::<String>();
    human += &format!("{} assets, {checked} scenes/prefabs/materials checked: {ne} error(s), {nw} warning(s)", known.len());
    if ne > 0 {
        return Err(CliError::new(Kind::ValidationFailed, format!("{ne} error(s), {nw} warning(s)"))
            .with_data(data)
            .with_human(human));
    }
    Ok(Report::new(data).human(human))
}

// ------------------------------------------------------------------------------------------------ upgrade, clean, open

fn upgrade(root: &Path, dry_run: bool) -> CliResult<Report> {
    let v = read_project_version(root);
    let check = check_project_version(&v);
    let from = json!({"editorVersion": v.editor_version, "format": v.format});
    let to = json!({"editorVersion": EDITOR_VERSION, "format": PROJECT_FORMAT});
    match check {
        VersionCheck::Newer => {
            return err(
                Kind::ProjectInvalid,
                format!("The project was saved by a newer editor ({}, format {}); it cannot be downgraded", v.editor_version, v.format),
            );
        }
        VersionCheck::Same => {
            return Ok(Report::new(json!({"upgraded": false, "from": from, "to": to, "steps": []}))
                .human(format!("Already up to date ({EDITOR_VERSION}, format {PROJECT_FORMAT})")));
        }
        VersionCheck::Older => {}
    }
    if dry_run {
        let human = format!(
            "(dry run) would upgrade format {} -> {PROJECT_FORMAT}, editor {} -> {EDITOR_VERSION}",
            v.format,
            if v.editor_version.is_empty() { "?" } else { &v.editor_version }
        );
        return Ok(Report::new(json!({"upgraded": false, "dryRun": true, "from": from, "to": to})).human(human));
    }
    project::ensure_closed(root)?;
    let mut steps = Vec::new();
    if !upgrade_project(root, &mut steps) {
        return Err(CliError::new(Kind::Internal, "An upgrade step failed").with_data(json!({"steps": steps})));
    }
    let human = if steps.is_empty() { "Version file updated".to_string() } else { steps.join("\n") };
    Ok(Report::new(json!({"upgraded": true, "from": from, "to": to, "steps": steps})).human(human))
}

fn dir_size(p: &Path) -> (u64, u64) {
    let mut list = Vec::new();
    walk_all(p, &mut list);
    list.iter().filter_map(|f| f.metadata().ok()).filter(|m| m.is_file()).fold((0, 0), |(n, b), m| (n + 1, b + m.len()))
}

fn clean(root: &Path, library: bool, temp: bool, logs: bool, dry_run: bool) -> CliResult<Report> {
    if !library && !temp && !logs {
        return err(Kind::Usage, "Choose what to delete: --library, --temp, --logs or --all");
    }
    if !dry_run {
        project::ensure_closed(root)?;
    }
    let mut removed = Vec::new();
    let mut human = String::new();
    for (on, name) in [(library, "Library"), (temp, "Temp"), (logs, "Logs")] {
        let dir = root.join(name);
        if !on || !dir.exists() {
            continue;
        }
        let (files, bytes) = dir_size(&dir);
        if !dry_run {
            std::fs::remove_dir_all(&dir)
                .map_err(|e| CliError::new(Kind::Internal, format!("Cannot delete {}: {e}", dir.display())))?;
        }
        human += &format!("{}{name}/: {files} files, {:.1} MB\n", if dry_run { "(dry run) " } else { "" }, bytes as f64 / 1048576.0);
        removed.push(json!({"folder": name, "files": files, "bytes": bytes}));
    }
    if removed.is_empty() {
        human = "Nothing to delete".into();
    }
    Ok(Report::new(json!({"dryRun": dry_run, "removed": removed})).human(human))
}

fn open(g: &Global, root: &Path, scene: Option<&str>) -> CliResult<Report> {
    if let Some(pid) = project::editor_pid(root) {
        return Ok(Report::new(json!({"alreadyOpen": true, "pid": pid}))
            .human(format!("The project is already open in an editor (process {pid})")));
    }
    let editor = spawn::find_tool(Tool::Editor, g.editor.as_deref())?;
    let mut cmd = std::process::Command::new(&editor);
    cmd.arg("--project").arg(root);
    if let Some(s) = scene {
        cmd.arg("--scene").arg(s);
    }
    if let Some(l) = &g.log_file {
        cmd.arg("--log-file").arg(l);
    }
    cmd.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    let child =
        cmd.spawn().map_err(|e| CliError::new(Kind::ToolMissing, format!("Cannot start {}: {e}", editor.display())))?;
    Ok(Report::new(json!({"alreadyOpen": false, "pid": child.id()}))
        .human(format!("Opening {} in the editor (process {})", root.display(), child.id())))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_keys_cover_to_json() {
        let j = ProjectSettings::default().to_json_full();
        let m = j.as_object().unwrap();
        for k in m.keys() {
            assert!(ProjectSettings::KEYS.contains(&k.as_str()), "ProjectSettings::KEYS lacks '{k}'");
        }
        for k in ProjectSettings::KEYS {
            assert!(m.contains_key(k), "to_json_full lacks '{k}'");
        }
    }

    #[test]
    fn float_tolerance() {
        assert!(same_value(&json!(0.019999999552965164), &json!(0.02)));
        assert!(!same_value(&json!(0.02), &json!("0.02")));
        assert!(same_value(&json!([0.0, -9.8100004196167]), &json!([0, -9.81])));
    }
}
