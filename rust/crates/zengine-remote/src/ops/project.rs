//! The project's settings and facts: ProjectSettings.json by key path (`project.settings.get/set`),
//! `project.info`, whether an editor has the project open, and JSON helpers the other operations share.

use std::path::{Path, PathBuf};

use serde_json::json;
use zengine_core::Json;
use zengine_engine::ProjectSettings;
use zengine_project::{ProjectLock, VersionCheck, check_project_version, read_project_version};

use super::Params;
use crate::discovery;
use crate::error::{CliError, CliResult, Kind, err};
use crate::report::Report;

/// The process id of the editor that has the project open (0 when it cannot be read), `None` when it is closed.
pub fn editor_pid(root: &Path) -> Option<u32> {
    let temp_existed = root.join("Temp").exists();
    let mut probe = ProjectLock::new();
    let r = probe.acquire(root);
    probe.release();
    if !temp_existed {
        // acquire() creates Temp/ and the lock file; on Unix the file stays after the flock is dropped, so remove
        // it before the directory. Leave the project as it was either way.
        let _ = std::fs::remove_file(root.join("Temp/EditorLock"));
        let _ = std::fs::remove_dir(root.join("Temp"));
    }
    r.err()
}

/// Fails with `PROJECT_LOCKED` when an editor has the project open (it would overwrite or miss our changes).
pub fn ensure_closed(root: &Path) -> CliResult<()> {
    match editor_pid(root) {
        None => Ok(()),
        Some(pid) => err(
            Kind::ProjectLocked,
            format!(
                "The project is open in an editor{}; close it first",
                if pid != 0 { format!(" (process {pid})") } else { String::new() }
            ),
        ),
    }
}

pub fn settings_path(root: &Path) -> PathBuf {
    root.join("ProjectSettings").join("ProjectSettings.json")
}

/// ProjectSettings.json as stored (unknown keys kept).
pub fn read_settings_json(root: &Path) -> CliResult<Json> {
    let path = settings_path(root);
    let text = zengine_core::files::read_text_file(&path)
        .map_err(|e| CliError::new(Kind::ProjectInvalid, format!("Cannot read {}: {e}", path.display())))?;
    serde_json::from_str(&text)
        .map_err(|e| CliError::new(Kind::ProjectInvalid, format!("{} is not valid JSON: {e}", path.display())))
}

pub fn settings(root: &Path) -> CliResult<ProjectSettings> {
    Ok(ProjectSettings::from_json(&read_settings_json(root)?))
}

/// Pretty JSON with a trailing newline, as the engine writes its files.
pub fn dump(j: &Json) -> String {
    serde_json::to_string_pretty(j).unwrap_or_default() + "\n"
}

/// A path relative to the project with forward slashes (as the engine stores them).
pub fn rel(root: &Path, p: &Path) -> String {
    p.strip_prefix(root).unwrap_or(p).to_string_lossy().replace('\\', "/")
}

pub fn files_with_ext(dir: &Path, ext: &str, out: &mut Vec<PathBuf>) {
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

pub fn read_json(path: &Path) -> Option<Json> {
    serde_json::from_str(&zengine_core::files::read_text_file(path).ok()?).ok()
}

pub fn walk_all(dir: &Path, out: &mut Vec<PathBuf>) {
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

/// Asset GUIDs and `{"$ref": id}` object references in a document, with their JSON pointers.
pub fn collect_refs(j: &Json, pointer: &str, guids: &mut Vec<(String, String)>, objs: &mut Vec<(i64, String)>) {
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

/// Equal, numbers compared as the `f32` the engine stores (0.02 reads back as 0.019999999552965164).
pub fn same_value(a: &Json, b: &Json) -> bool {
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

// ------------------------------------------------------------------------------------------------ methods

/// `project.info`, `project.settings.get/set`. `attached`: run by the editor that has the project open (no lock
/// check; it reloads its settings afterwards).
pub fn run(root: &Path, method: &str, p: &Params, attached: bool) -> CliResult<Report> {
    match method {
        "project.info" => info(root),
        "project.settings.get" => settings_get(root, p.opt_str("key")),
        "project.settings.set" => settings_set(
            root,
            p.str("key")?,
            p.get("value").cloned().unwrap_or(Json::Null),
            p.bool("dryRun"),
            p.bool("force"),
            !attached,
        ),
        _ => err(Kind::NotFound, format!("Unknown method '{method}'")),
    }
}

fn version_check_name(c: VersionCheck) -> &'static str {
    match c {
        VersionCheck::Same => "same",
        VersionCheck::Older => "older",
        VersionCheck::Newer => "newer",
    }
}

fn info(root: &Path) -> CliResult<Report> {
    let s = settings(root)?;
    let v = read_project_version(root);
    let check = check_project_version(&v);
    let mut scenes = Vec::new();
    files_with_ext(&root.join("Assets"), "scene", &mut scenes);
    let mut scripts = Vec::new();
    files_with_ext(&root.join("Assets"), "cs", &mut scripts);
    let packages = read_json(&root.join("Packages").join("manifest.json"))
        .and_then(|m| m.get("dependencies").cloned())
        .unwrap_or_else(|| json!({}));
    let pid = editor_pid(root);
    let server = discovery::find(root);
    let eff = s.effective_build_profile(None).map_err(|e| CliError::new(Kind::Internal, e))?;
    let target = match eff.target {
        0 => "windows",
        1 => "linux",
        2 => "web",
        _ => "host",
    };
    let backend = if eff.target == 2 {
        "mono"
    } else if eff.scripting_backend == 1 {
        "aot"
    } else {
        "coreclr"
    };
    let scenes_in_build = s.scenes_for_profile(&eff);
    let profiles: Vec<Json> = s
        .build_profiles
        .iter()
        .map(|p| {
            let b = if p.target == 2 {
                "mono"
            } else if p.scripting_backend == 1 {
                "aot"
            } else {
                "coreclr"
            };
            json!({
                "name": p.name,
                "target": zengine_engine::BuildProfile::target_name(p.target),
                "scriptingBackend": b,
                "developmentBuild": p.development_build,
                "serverBuild": p.server_build,
                "output": p.output,
                "overrideScenes": p.override_scenes,
            })
        })
        .collect();
    let data = json!({
        "root": root.display().to_string(),
        "productName": s.product_name,
        "companyName": s.company_name,
        "version": s.version,
        "startScene": s.start_scene,
        "buildScenes": s.build_scenes.iter().map(|b| json!({"path": b.path, "enabled": b.enabled})).collect::<Vec<_>>(),
        "scenesInBuild": scenes_in_build,
        "activeBuildProfile": s.active_build_profile,
        "buildProfiles": profiles,
        "buildTarget": target,
        "developmentBuild": eff.development_build,
        "serverBuild": eff.server_build,
        "scriptingBackend": backend,
        "editorVersion": v.editor_version,
        "format": v.format,
        "versionCheck": version_check_name(check),
        "openInEditor": pid.is_some(),
        "editorPid": pid,
        "controlServer": server.as_ref().map(|d| json!({"pid": d.pid, "port": d.port, "kind": d.kind})),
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
        scenes_in_build.join(", "),
        scenes.len(),
        scripts.len()
    );
    if !s.active_build_profile.is_empty() {
        human += &format!("  build profile: {} ({target}, {backend})\n", s.active_build_profile);
    }
    if let Some(pid) = pid {
        human += &format!("  open in an editor (process {pid})\n");
    }
    if let Some(d) = server {
        human += &format!("  control server on 127.0.0.1:{}\n", d.port);
    }
    Ok(Report::new(data).human(human))
}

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

/// Logical section of `ProjectSettings.json` for a dotted key path (e.g. `"gravity.1"` -> `"physics"`).
///
/// Agents working on independent sections (`physics`, `tags_layers`, `graphics`, `audio`, `scripting`, `build`,
/// `scenes`, `navigation`, `diagnostics`, `app`) track independent section revisions and leases so concurrent edits never conflict.
pub fn setting_section(key: &str) -> &'static str {
    let top = key.split('.').next().unwrap_or("");
    match top {
        "productName"
        | "companyName"
        | "version"
        | "icon"
        | "startScene"
        | "defaultFullScreenMode"
        | "defaultCursorLocked"
        | "defaultCursorVisible" => "app",
        "buildScenes" => "scenes",
        "activeBuildProfile" | "buildProfiles" | "developmentBuild" | "serverBuild" | "buildTarget"
        | "scriptingBackend" | "buildOutput" => "build",
        "scriptSolution" | "scriptingDefines" | "reloadScriptsOnPlay" | "executionOrder" => "scripting",
        "audioMixer" | "maxRealVoices" | "audioConfig" => "audio",
        "tags" | "layers" | "sortingLayers" => "tags_layers",
        "navAreas" => "navigation",
        "gravity" | "gravity2D" | "fixedTimestep" | "collisionMatrix" | "physicsTuning" => "physics",
        "transparencySortMode"
        | "transparencySortAxis"
        | "shadowCascades"
        | "shadowDistance"
        | "shadowSplitLambda"
        | "autoLighting"
        | "rayTracing"
        | "graphicsApis"
        | "antiAliasing"
        | "upscaling"
        | "renderScale"
        | "fsrSharpness"
        | "dynamicResolution"
        | "streamingMipmaps"
        | "streamingMipmapsMemoryBudget"
        | "streamingMipmapsMaxLevelReduction"
        | "renderPipeline"
        | "renderConfig"
        | "activeQualityLevel"
        | "qualityProfiles" => "graphics",
        "diagnostics" => "diagnostics",
        _ => "general",
    }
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
    let doc = read_settings_json(root)?;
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
    Ok(Report::new(json!({"key": key, "section": setting_section(key), "value": value})).human(human))
}

fn settings_set(
    root: &Path,
    key: &str,
    new_value: Json,
    dry_run: bool,
    force: bool,
    check_lock: bool,
) -> CliResult<Report> {
    let mut doc = read_settings_json(root)?;
    if !doc.is_object() {
        return err(Kind::ProjectInvalid, "ProjectSettings.json is not a JSON object");
    }
    let path = parse_key(key)?;
    let Seg::Key(top) = &path[0] else { return err(Kind::Usage, "A settings key starts with a name") };
    let known = known_keys(&doc);
    if !known.contains(top) {
        return err(Kind::NotFound, format!("No setting '{top}'; known keys: {}", known.join(", ")));
    }
    // A key the file leaves out starts from the engine's default (so nested paths into it work).
    if doc.get(top).is_none() {
        let defaults = ProjectSettings::from_json(&doc).to_json_full();
        let d = defaults.get(top).cloned().unwrap_or(Json::Null);
        if let Some(m) = doc.as_object_mut() {
            m.insert(top.clone(), d);
        }
    }
    let Some((last, parent_path)) = path.split_last() else {
        return err(Kind::Usage, format!("Empty setting path '{key}'"));
    };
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
        if check_lock {
            ensure_closed(root)?;
        }
        zengine_core::files::write_text_file(settings_path(root), &dump(&doc))
            .map_err(|e| CliError::new(Kind::Internal, format!("Cannot write ProjectSettings.json: {e}")))?;
    }
    let data = json!({
        "key": key,
        "section": setting_section(key),
        "old": old,
        "value": new_value,
        "dryRun": dry_run,
    });
    let human = format!(
        "{}{key}: {} -> {}",
        if dry_run { "(dry run) " } else { "" },
        old.map_or("(unset)".to_string(), |o| o.to_string()),
        new_value
    );
    Ok(Report::new(data).human(human).warnings(warnings))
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

    #[test]
    fn setting_sections_cover_all_known_keys() {
        for k in ProjectSettings::KEYS {
            assert_ne!(setting_section(k), "general", "ProjectSettings key '{k}' should belong to a named section");
        }
        assert_eq!(setting_section("gravity.1"), "physics");
        assert_eq!(setting_section("layers.8"), "tags_layers");
        assert_eq!(setting_section("buildProfiles.0.target"), "build");
        assert_eq!(setting_section("customUnknownKey"), "general");
    }
}
