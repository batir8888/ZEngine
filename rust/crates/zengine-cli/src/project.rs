//! Finding the project, its settings and whether an editor has it open.

use std::path::Path;

use zengine_engine::is_project_directory;
pub use zengine_remote::ops::project::{editor_pid, ensure_closed, rel, settings};

use crate::exit::{CliError, CliResult, Kind, err};

/// The project: `--project` / `ZENGINE_PROJECT`, else the current folder or the nearest parent holding one.
pub fn find(explicit: Option<&Path>) -> CliResult<std::path::PathBuf> {
    if let Some(p) = explicit {
        let abs = std::path::absolute(p).unwrap_or_else(|_| p.to_path_buf());
        if !abs.exists() {
            return err(Kind::ProjectNotFound, format!("'{}' does not exist", abs.display()));
        }
        if !is_project_directory(&abs) {
            return err(
                Kind::ProjectNotFound,
                format!(
                    "'{}' is not a ZEngine project (no ProjectSettings/ProjectSettings.json and Assets/)",
                    abs.display()
                ),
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
