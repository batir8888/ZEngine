//! `zengine package ...`: dependencies of Packages/manifest.json through the engine's package manager.

use std::path::{Path, PathBuf};

use serde_json::{Map, json};
use zengine_core::Json;
use zengine_project::packages::{PackageManager, ResolvedPackage};

use crate::cli::{Global, PackageCmd};
use crate::cmd::meta::managed_dir;
use zengine_remote::ops::project::read_json;
use crate::exit::{CliError, CliResult, Kind, err};
use crate::output::Report;
use crate::project;
use crate::spawn::{self, Tool};

pub fn run(g: &Global, cmd: &PackageCmd) -> CliResult<Report> {
    let root = project::find(g.project.as_deref())?;
    let mut pm = PackageManager::new();
    pm.set_project(&root, &builtin_registry(g));
    match cmd {
        PackageCmd::List => list(&root, &pm),
        PackageCmd::Add { spec, registry, w } => add(&root, &mut pm, spec, registry.as_deref(), w.dry_run),
        PackageCmd::Remove { name, w } => {
            let mut m = pm.manifest();
            let deps = m["dependencies"].as_object_mut().expect("manifest() always has dependencies");
            let Some(old) = deps.shift_remove(name) else {
                let names: Vec<&String> = deps.keys().collect();
                return err(Kind::NotFound, format!("'{name}' is not a dependency (dependencies: {names:?})"));
            };
            change(&root, &mut pm, &m, w.dry_run, json!({"name": name, "removed": old}), format!("Removed {name}"))
        }
        PackageCmd::Resolve { w } if w.dry_run => {
            // What would be resolved, and what the lock file says now; nothing is fetched or written.
            let mut r = list(&root, &pm)?;
            r.data["dryRun"] = json!(true);
            Ok(r)
        }
        PackageCmd::Resolve { .. } => {
            project::ensure_closed(&root)?;
            let resolved = resolve(&mut pm)?;
            let human = resolved_text(&resolved);
            Ok(Report::new(json!({"resolved": resolved})).human(human))
        }
    }
}

/// The offline package cache shipped with the editor (`packages/` next to the managed folder).
fn builtin_registry(g: &Global) -> PathBuf {
    let editor = spawn::find_tool(Tool::Editor, g.editor.as_deref()).ok();
    let candidates = [
        managed_dir(editor.as_deref()).and_then(|d| d.parent().map(|p| p.join("packages"))),
        editor.as_deref().and_then(Path::parent).map(|d| d.join("packages")),
    ];
    candidates.into_iter().flatten().find(|p| p.is_dir()).unwrap_or_default()
}

fn package_json(p: &ResolvedPackage) -> Json {
    json!({
        "name": p.info.name,
        "version": p.info.version,
        "displayName": p.info.display_name,
        "source": p.source.name(),
        "spec": p.spec,
        "registry": p.registry,
        "dir": p.dir.display().to_string(),
        "direct": p.direct,
        "depth": p.depth,
        "requiredBy": p.required_by,
    })
}

fn resolved_text(resolved: &[Json]) -> String {
    let s: String = resolved
        .iter()
        .map(|p| {
            format!(
                "{} {} ({}){}\n",
                p["name"].as_str().unwrap_or(""),
                p["version"].as_str().unwrap_or(""),
                p["source"].as_str().unwrap_or(""),
                if p["direct"] == true { "" } else { "  [dependency]" }
            )
        })
        .collect();
    if s.is_empty() { "No packages".into() } else { s }
}

fn resolve(pm: &mut PackageManager) -> CliResult<Vec<Json>> {
    let mut errors = Vec::new();
    if !pm.resolve(&mut errors) {
        return Err(CliError::new(Kind::ResolveFailed, errors.join("; ")).with_data(json!({"errors": errors})));
    }
    Ok(pm.resolved().iter().map(package_json).collect())
}

fn list(root: &Path, pm: &PackageManager) -> CliResult<Report> {
    let m = pm.manifest();
    let lock = read_json(&root.join("Packages").join("packages-lock.json"))
        .and_then(|l| l.get("dependencies").cloned())
        .unwrap_or_else(|| json!({}));
    let mounts: Map<String, Json> =
        PackageManager::read_mounts(root).into_iter().map(|(n, d)| (n, json!(d.display().to_string()))).collect();
    let mut human = String::new();
    let deps: Vec<Json> = m["dependencies"]
        .as_object()
        .into_iter()
        .flatten()
        .map(|(name, spec)| {
            let locked = lock.get(name).cloned().unwrap_or(Json::Null);
            let version = locked.get("version").and_then(Json::as_str).unwrap_or("");
            human += &format!(
                "{name} {}{}\n",
                spec.as_str().unwrap_or(""),
                if version.is_empty() { String::new() } else { format!(" -> {version}") }
            );
            json!({"name": name, "spec": spec, "locked": locked, "mounted": mounts.get(name)})
        })
        .collect();
    if deps.is_empty() {
        human = "No dependencies".into();
    }
    let data = json!({
        "dependencies": deps,
        "lock": lock,
        "mounts": mounts,
        "registry": m.get("registry"),
        "scopedRegistries": m.get("scopedRegistries"),
        "registries": pm.registries().iter().map(|r| json!({"name": r.name, "url": r.url, "scopes": r.scopes})).collect::<Vec<_>>(),
    });
    Ok(Report::new(data).human(human))
}

fn add(root: &Path, pm: &mut PackageManager, spec: &str, registry: Option<&str>, dry_run: bool) -> CliResult<Report> {
    let (name, version) = match spec.split_once('@') {
        Some((n, v)) if !n.is_empty() && !v.is_empty() => (n.to_owned(), Some(v.to_owned())),
        Some(_) => return err(Kind::Usage, format!("'{spec}' is not NAME or NAME@VERSION")),
        None => (spec.to_owned(), None),
    };
    let mut m = pm.manifest();
    if let Some(url) = registry {
        // A scoped registry for exactly this package.
        if !m.get("scopedRegistries").is_some_and(Json::is_array) {
            m["scopedRegistries"] = json!([]);
        }
        let regs = m["scopedRegistries"].as_array_mut().expect("array");
        match regs.iter_mut().find(|r| r.get("url").and_then(Json::as_str) == Some(url)) {
            Some(r) => {
                if !r.get("scopes").is_some_and(Json::is_array) {
                    r["scopes"] = json!([]);
                }
                let scopes = r["scopes"].as_array_mut().expect("array");
                if !scopes.iter().any(|s| s.as_str() == Some(&name)) {
                    scopes.push(json!(name));
                }
            }
            None => regs.push(json!({"name": url, "url": url, "scopes": [name]})),
        }
    }
    let version = match version {
        Some(v) => v,
        None if registry.is_some() => {
            return err(Kind::Usage, "With --registry give the version too: NAME@VERSION");
        }
        None => {
            let v = pm.latest_version(&name);
            if v.is_empty() {
                return err(
                    Kind::NotFound,
                    format!("No registry offers '{name}'; give NAME@VERSION (or a file: / git URL)"),
                );
            }
            v
        }
    };
    let old = m["dependencies"].get(&name).cloned();
    m["dependencies"][&name] = json!(version);
    change(root, pm, &m, dry_run, json!({"name": name, "spec": version, "old": old}), format!("Added {name}@{version}"))
}

/// Writes the manifest and resolves it; on failure the previous manifest is restored.
fn change(
    root: &Path,
    pm: &mut PackageManager,
    m: &Json,
    dry_run: bool,
    mut data: Json,
    human: String,
) -> CliResult<Report> {
    if dry_run {
        data["dryRun"] = json!(true);
        data["manifest"] = m.clone();
        return Ok(Report::new(data).human(format!("(dry run) {human}")));
    }
    project::ensure_closed(root)?;
    let before = zengine_core::files::read_text_file(root.join("Packages").join("manifest.json")).ok();
    if !pm.save_manifest(m) {
        return err(Kind::Internal, "Cannot write Packages/manifest.json");
    }
    match resolve(pm) {
        Ok(resolved) => {
            data["dryRun"] = json!(false);
            let text = format!("{human}\n{}", resolved_text(&resolved));
            data["resolved"] = json!(resolved);
            Ok(Report::new(data).human(text))
        }
        Err(e) => {
            if let Some(b) = before {
                let _ = zengine_core::files::write_text_file(root.join("Packages").join("manifest.json"), &b);
            }
            Err(CliError { message: format!("{} (Packages/manifest.json was restored)", e.message), ..e })
        }
    }
}
