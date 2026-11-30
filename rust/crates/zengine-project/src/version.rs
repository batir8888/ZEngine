//! Project format versions and upgrades (FR-PRJ-04).

use std::path::{Path, PathBuf};

use serde_json::json;
use zengine_core::Json;
use zengine_core::files::{read_text_file, write_text_file};

/// The engine's version (rust/Cargo.toml), written into ProjectSettings/ProjectVersion.json.
pub const EDITOR_VERSION: &str = env!("CARGO_PKG_VERSION");
/// Bumped whenever stored data needs an upgrade step.
pub const PROJECT_FORMAT: i32 = 2;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectVersionInfo {
    /// Empty: the project predates version files.
    pub editor_version: String,
    pub format: i32,
}

impl Default for ProjectVersionInfo {
    fn default() -> Self {
        Self { editor_version: String::new(), format: 1 }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VersionCheck {
    /// Nothing to do.
    Same,
    /// Saved by an older editor: upgrade on open.
    Older,
    /// Saved by a newer editor: opening may lose data.
    Newer,
}

fn version_file(root: &Path) -> PathBuf {
    root.join("ProjectSettings").join("ProjectVersion.json")
}

/// One upgrade step per format number: `STEPS[i]` upgrades format i+1 to i+2.
struct Step {
    description: &'static str,
    run: fn(&Path) -> bool,
}

fn format_1_to_2(root: &Path) -> bool {
    // Format 2 adds Temp/ (editor lock) to the project's ignore list; projects keep working without it.
    let ignore = root.join(".gitignore");
    let Ok(mut text) = read_text_file(&ignore) else { return true };
    if text.contains("/Temp/") {
        return true;
    }
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    text.push_str("/Temp/\n");
    write_text_file(&ignore, &text).is_ok()
}

const STEPS: &[Step] = &[Step { description: "Format 1 -> 2: add Temp/ to .gitignore", run: format_1_to_2 }];
const _: () = assert!(STEPS.len() as i32 == PROJECT_FORMAT - 1, "one upgrade step per format version");

/// Compares dotted versions ("0.4.0" < "0.10.0"); suffixes like "f1" / "-beta" are ignored. Returns -1, 0 or 1.
pub fn compare_versions(a: &str, b: &str) -> i32 {
    fn parts(s: &str) -> Vec<i64> {
        let mut v = Vec::new();
        let mut cur: i64 = 0;
        let mut any = false;
        for c in s.bytes() {
            if c.is_ascii_digit() {
                cur = cur.wrapping_mul(10).wrapping_add((c - b'0') as i64);
                any = true;
            } else if c == b'.' {
                v.push(cur);
                cur = 0;
                any = false;
            } else {
                break;
            }
        }
        if any || !v.is_empty() {
            v.push(cur);
        }
        v
    }
    let (x, y) = (parts(a), parts(b));
    for i in 0..x.len().max(y.len()) {
        let p = x.get(i).copied().unwrap_or(0);
        let q = y.get(i).copied().unwrap_or(0);
        if p != q {
            return if p < q { -1 } else { 1 };
        }
    }
    0
}

pub fn read_project_version(project_root: &Path) -> ProjectVersionInfo {
    let mut v = ProjectVersionInfo::default();
    let Ok(text) = read_text_file(version_file(project_root)) else { return v };
    let Ok(Json::Object(j)) = serde_json::from_str::<Json>(&text) else { return v };
    v.editor_version = j.get("editorVersion").and_then(Json::as_str).unwrap_or_default().to_owned();
    v.format = j.get("formatVersion").and_then(Json::as_i64).map_or(1, |f| f as i32);
    v
}

pub fn write_project_version(project_root: &Path) -> bool {
    let j = json!({ "editorVersion": EDITOR_VERSION, "formatVersion": PROJECT_FORMAT });
    write_text_file(version_file(project_root), &crate::dump_json(&j)).is_ok()
}

pub fn check_project_version(v: &ProjectVersionInfo) -> VersionCheck {
    if v.format > PROJECT_FORMAT {
        return VersionCheck::Newer;
    }
    if !v.editor_version.is_empty() && compare_versions(&v.editor_version, EDITOR_VERSION) > 0 {
        return VersionCheck::Newer;
    }
    if v.format < PROJECT_FORMAT
        || v.editor_version.is_empty()
        || compare_versions(&v.editor_version, EDITOR_VERSION) < 0
    {
        return VersionCheck::Older;
    }
    VersionCheck::Same
}

/// Runs every upgrade step from the project's format to [`PROJECT_FORMAT`] and records the new version.
/// `log` receives one line per step. Returns false when a step fails (the version file is then left untouched).
pub fn upgrade_project(project_root: &Path, log: &mut Vec<String>) -> bool {
    let v = read_project_version(project_root);
    for f in v.format.max(1)..PROJECT_FORMAT {
        let s = &STEPS[(f - 1) as usize];
        if !(s.run)(project_root) {
            log.push(format!("FAILED: {}", s.description));
            return false;
        }
        log.push(s.description.to_owned());
    }
    write_project_version(project_root)
}
