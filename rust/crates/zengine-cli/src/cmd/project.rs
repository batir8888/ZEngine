//! `zengine project ...`: offline commands on the project's files.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde_json::json;
use zengine_core::Json;
use zengine_engine::{create_project_from_template, is_project_directory};
use zengine_project::{
    EDITOR_VERSION, PROJECT_FORMAT, VersionCheck, check_project_version, read_project_version, upgrade_project,
};
use zengine_remote::ops::project::{collect_refs, read_json, walk_all};

use crate::cli::{Global, ProjectCmd, SettingsCmd};
use crate::cmd::live::run_method;
use crate::exit::{CliError, CliResult, Kind, err};
use crate::output::{Out, Report};
use crate::project::{self, rel};
use crate::props::parse_value;
use crate::spawn::{self, Tool};

pub fn run(g: &Global, cmd: &ProjectCmd, _out: &Out) -> CliResult<Report> {
    match cmd {
        ProjectCmd::New { dir, name, empty, multiplayer } => new(dir, name.as_deref(), *empty, *multiplayer),
        ProjectCmd::Info => run_method(g, "project.info", json!({})),
        ProjectCmd::Settings(SettingsCmd::Get { key }) => run_method(g, "project.settings.get", json!({"key": key})),
        ProjectCmd::Settings(SettingsCmd::Set { key, value, dry_run, force }) => run_method(
            g,
            "project.settings.set",
            json!({"key": key, "value": parse_value(value), "dryRun": dry_run, "force": force}),
        ),
        ProjectCmd::Validate => validate(&project::find(g.project.as_deref())?),
        ProjectCmd::Upgrade { dry_run } => upgrade(&project::find(g.project.as_deref())?, *dry_run),
        ProjectCmd::Clean { library, temp, logs, all, dry_run } => {
            clean(&project::find(g.project.as_deref())?, *library || *all, *temp || *all, *logs || *all, *dry_run)
        }
        ProjectCmd::Open { scene } => open(g, &project::find(g.project.as_deref())?, scene.as_deref()),
    }
}

fn new(dir: &Path, name: Option<&str>, empty: bool, multiplayer: bool) -> CliResult<Report> {
    let root = std::path::absolute(dir).unwrap_or_else(|_| dir.to_path_buf());
    if is_project_directory(&root) {
        return err(Kind::AlreadyExists, format!("'{}' already holds a project", root.display()));
    }
    let name = match name {
        Some(n) => n.to_owned(),
        None => root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "New Project".into()),
    };
    let created = if multiplayer {
        zengine_engine::create_multiplayer_project(&root, &name)
    } else {
        create_project_from_template(&root, &name, !empty)
    };
    if !created {
        return err(Kind::Internal, format!("Could not create the project in '{}'", root.display()));
    }
    let data = json!({
        "root": root.display().to_string(),
        "name": name,
        "template": if multiplayer { "multiplayer" } else if empty { "empty" } else { "demo" },
        "startScene": "Assets/Scenes/Main.scene",
    });
    Ok(Report::new(data).human(format!("Created project '{name}' at {}", root.display())))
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

const REF_FILES: [&str; 7] = ["scene", "prefab", "mat", "controller", "anim", "mixer", "asset"];

fn validate(root: &Path) -> CliResult<Report> {
    let mut is = Issues { errors: Vec::new(), warnings: Vec::new() };
    let v = read_project_version(root);
    if check_project_version(&v) == VersionCheck::Newer {
        is.error(
            "version",
            "ProjectSettings/ProjectVersion.json",
            format!(
                "Saved by editor {} (format {}); this is {EDITOR_VERSION} (format {PROJECT_FORMAT})",
                v.editor_version, v.format
            ),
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
            let mut seen = std::collections::BTreeSet::new();
            for o in objects {
                if let Some(id) = o.get("id").and_then(Json::as_i64)
                    && !seen.insert(id)
                {
                    is.error("object-id", &r, format!("Duplicate object id {id}"));
                }
            }
            for (id, ptr) in objs {
                if id != 0 && !seen.contains(&id) {
                    is.error("object-ref", &r, format!("{{\"$ref\": {id}}} at {ptr}: no object with that id"));
                }
            }
            for o in objects {
                let parent = o.get("parent").and_then(Json::as_i64).unwrap_or(0);
                if parent != 0 && !seen.contains(&parent) {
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
    for p in &s.build_profiles {
        if p.override_scenes {
            for b in p.scenes.iter().filter(|b| b.enabled) {
                if !root.join(&b.path).is_file() {
                    is.error(
                        "settings",
                        settings_file,
                        format!("Build profile '{}' scene '{}' does not exist", p.name, b.path),
                    );
                }
            }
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
    human +=
        &format!("{} assets, {checked} scenes/prefabs/materials checked: {ne} error(s), {nw} warning(s)", known.len());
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
                format!(
                    "The project was saved by a newer editor ({}, format {}); it cannot be downgraded",
                    v.editor_version, v.format
                ),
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
        human += &format!(
            "{}{name}/: {files} files, {:.1} MB\n",
            if dry_run { "(dry run) " } else { "" },
            bytes as f64 / 1048576.0
        );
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
    // With its control server: `zengine` commands then work through it while it is open.
    cmd.arg("--project").arg(root).arg("--remote");
    if let Some(s) = scene {
        cmd.arg("--scene").arg(s);
    }
    if let Some(l) = &g.log_file {
        cmd.arg("--log-file").arg(l);
    }
    cmd.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    spawn::detach_std_handles();
    let child =
        cmd.spawn().map_err(|e| CliError::new(Kind::ToolMissing, format!("Cannot start {}: {e}", editor.display())))?;
    Ok(Report::new(json!({"alreadyOpen": false, "pid": child.id()})).human(format!(
        "Opening {} in the editor (process {})",
        root.display(),
        child.id()
    )))
}
