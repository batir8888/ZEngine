//! Finding the project, its settings and whether an editor has it open.

use std::path::{Path, PathBuf};

use zengine_core::Json;
use zengine_engine::{ProjectSettings, is_project_directory};
use zengine_project::ProjectLock;

use crate::exit::{CliError, CliResult, Kind, err};

/// The project: `--project` / `ZENGINE_PROJECT`, else the current folder or the nearest parent holding one.
pub fn find(explicit: Option<&Path>) -> CliResult<PathBuf> {
    if let Some(p) = explicit {
        let abs = std::path::absolute(p).unwrap_or_else(|_| p.to_path_buf());
        if !abs.exists() {
            return err(Kind::ProjectNotFound, format!("'{}' does not exist", abs.display()));
        }
        if !is_project_directory(&abs) {
            return err(
                Kind::ProjectNotFound,
                format!("'{}' is not a ZEngine project (no ProjectSettings/ProjectSettings.json and Assets/)", abs.display()),
            );
        }
        return Ok(abs);
    }
    let cwd = std::env::current_dir().map_err(|e| CliError::new(Kind::Internal, e.to_string()))?;
    let mut dir = Some(cwd.as_path());
    while let Some(d) = dir {
        if is_project_directory(d) {
            return Ok(d.to_path_buf());
        }
        dir = d.parent();
    }
    err(
        Kind::ProjectNotFound,
        format!("No project in '{}' or its parents; pass --project <dir> or set ZENGINE_PROJECT", cwd.display()),
    )
}

/// The process id of the editor that has the project open (0 when it cannot be read), `None` when it is closed.
pub fn editor_pid(root: &Path) -> Option<u32> {
    let temp_existed = root.join("Temp").exists();
    let mut probe = ProjectLock::new();
    let r = probe.acquire(root);
    probe.release();
    if !temp_existed {
        // acquire() creates Temp/; leave the project as it was.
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
                "The project is open in an editor{}; close it first (live editing through the editor is not available yet)",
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
