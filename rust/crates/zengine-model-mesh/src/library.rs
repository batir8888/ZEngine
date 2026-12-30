//! M-69: Shared modeling asset library — catalog of brushes, masks, decals, palettes, and materials
//! with search, variants, dependency verification, and clean-project bundle export/import.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::{ModelError, Result};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum LibraryKind {
    Brush,
    Mask,
    Decal,
    Palette,
    Material,
}

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct LibraryEntry {
    pub id: String,
    pub name: String,
    pub kind: LibraryKind,
    #[serde(default)]
    pub tags: Vec<String>,
    /// Relative path inside the library root (e.g. `"brushes/chisel.json"`).
    pub path: String,
    /// Optional base entry id when this entry is a variant of another resource.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub variant_of: Option<String>,
    /// Entry ids or relative asset paths required by this entry.
    #[serde(default)]
    pub dependencies: Vec<String>,
    #[serde(default)]
    pub metadata: BTreeMap<String, String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct AssetLibrary {
    pub name: String,
    #[serde(default = "default_version")]
    pub version: u32,
    #[serde(default)]
    pub entries: Vec<LibraryEntry>,
}

fn default_version() -> u32 {
    1
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct LibraryVerifyReport {
    pub total_entries: usize,
    pub missing_files: Vec<String>,
    pub missing_dependencies: Vec<(String, String)>,
    pub ok: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct BundleReport {
    pub entries_copied: usize,
    pub files_copied: usize,
}

impl AssetLibrary {
    pub fn new(name: impl Into<String>) -> Self {
        Self { name: name.into(), version: 1, entries: Vec::new() }
    }

    pub fn load_file(path: &Path) -> Result<Self> {
        let text = std::fs::read_to_string(path).map_err(|e| ModelError::io(format!("read library: {e}")))?;
        serde_json::from_str(&text).map_err(|e| ModelError::invalid(format!("parse library json: {e}")))
    }

    pub fn save_file(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| ModelError::io(e.to_string()))?;
        }
        let text = serde_json::to_string_pretty(self).map_err(|e| ModelError::io(e.to_string()))?;
        std::fs::write(path, text).map_err(|e| ModelError::io(format!("write library: {e}")))
    }

    pub fn add_entry(&mut self, entry: LibraryEntry) {
        if let Some(pos) = self.entries.iter().position(|e| e.id == entry.id) {
            self.entries[pos] = entry;
        } else {
            self.entries.push(entry);
        }
    }

    pub fn get(&self, id: &str) -> Option<&LibraryEntry> {
        self.entries.iter().find(|e| e.id == id)
    }

    /// Searches entries by optional kind, tag, and case-insensitive substring query.
    pub fn search(&self, query: Option<&str>, kind: Option<LibraryKind>, tag: Option<&str>) -> Vec<&LibraryEntry> {
        let q = query.map(|s| s.to_ascii_lowercase());
        let t = tag.map(|s| s.to_ascii_lowercase());
        self.entries
            .iter()
            .filter(|e| kind.is_none_or(|k| e.kind == k))
            .filter(|e| t.as_ref().is_none_or(|want| e.tags.iter().any(|et| et.to_ascii_lowercase() == *want)))
            .filter(|e| {
                q.as_ref().is_none_or(|needle| {
                    e.id.to_ascii_lowercase().contains(needle)
                        || e.name.to_ascii_lowercase().contains(needle)
                        || e.tags.iter().any(|et| et.to_ascii_lowercase().contains(needle))
                })
            })
            .collect()
    }

    /// Returns all entries marked as variants of `base_id`.
    pub fn variants_of(&self, base_id: &str) -> Vec<&LibraryEntry> {
        self.entries.iter().filter(|e| e.variant_of.as_deref() == Some(base_id)).collect()
    }

    /// Checks that every entry file and transitive dependency exists under `root`.
    pub fn verify(&self, root: &Path) -> LibraryVerifyReport {
        let ids: BTreeSet<&str> = self.entries.iter().map(|e| e.id.as_str()).collect();
        let mut missing_files = Vec::new();
        let mut missing_dependencies = Vec::new();

        for e in &self.entries {
            if !root.join(&e.path).is_file() {
                missing_files.push(e.path.clone());
            }
            for dep in &e.dependencies {
                if !ids.contains(dep.as_str()) && !root.join(dep).is_file() {
                    missing_dependencies.push((e.id.clone(), dep.clone()));
                }
            }
        }
        let ok = missing_files.is_empty() && missing_dependencies.is_empty();
        LibraryVerifyReport { total_entries: self.entries.len(), missing_files, missing_dependencies, ok }
    }

    /// Exports `entry_ids` and all their transitive dependencies into a self-contained bundle under `dst_dir`.
    pub fn export_bundle(&self, src_root: &Path, entry_ids: &[&str], dst_dir: &Path) -> Result<BundleReport> {
        std::fs::create_dir_all(dst_dir).map_err(|e| ModelError::io(e.to_string()))?;

        let mut selected_ids = BTreeSet::new();
        let mut extra_files = BTreeSet::new();
        let mut queue: VecDeque<String> = entry_ids.iter().map(|s| (*s).to_owned()).collect();

        while let Some(id) = queue.pop_front() {
            if !selected_ids.insert(id.clone()) {
                continue;
            }
            let entry =
                self.get(&id).ok_or_else(|| ModelError::not_found(format!("library entry '{id}' not found")))?;
            if let Some(ref base) = entry.variant_of {
                queue.push_back(base.clone());
            }
            for dep in &entry.dependencies {
                if self.get(dep).is_some() {
                    queue.push_back(dep.clone());
                } else {
                    extra_files.insert(dep.clone());
                }
            }
        }

        let mut out_lib = AssetLibrary::new(format!("{}_bundle", self.name));
        let mut files_copied = 0usize;
        let copy_rel = |rel: &str, count: &mut usize| -> Result<()> {
            let src = src_root.join(rel);
            let dst = dst_dir.join(rel);
            if !src.is_file() {
                return Err(ModelError::not_found(format!("missing asset file '{rel}'")));
            }
            if let Some(p) = dst.parent() {
                std::fs::create_dir_all(p).map_err(|e| ModelError::io(e.to_string()))?;
            }
            std::fs::copy(&src, &dst).map_err(|e| ModelError::io(format!("copy '{rel}': {e}")))?;
            *count += 1;
            Ok(())
        };

        for id in &selected_ids {
            if let Some(e) = self.get(id) {
                copy_rel(&e.path, &mut files_copied)?;
                out_lib.add_entry(e.clone());
            }
        }
        for rel in &extra_files {
            copy_rel(rel, &mut files_copied)?;
        }

        out_lib.save_file(&dst_dir.join("library.json"))?;
        Ok(BundleReport { entries_copied: out_lib.entries.len(), files_copied })
    }

    /// Imports a bundle directory into `dst_root`, merging entries into `self`.
    pub fn import_bundle(&mut self, bundle_dir: &Path, dst_root: &Path) -> Result<BundleReport> {
        let bundle = Self::load_file(&bundle_dir.join("library.json"))?;
        let mut files_copied = 0usize;
        for e in &bundle.entries {
            let src = bundle_dir.join(&e.path);
            let dst = dst_root.join(&e.path);
            if let Some(p) = dst.parent() {
                std::fs::create_dir_all(p).map_err(|err| ModelError::io(err.to_string()))?;
            }
            std::fs::copy(&src, &dst).map_err(|err| ModelError::io(format!("import '{}': {err}", e.path)))?;
            files_copied += 1;
            for dep in &e.dependencies {
                let dsrc = bundle_dir.join(dep);
                if dsrc.is_file() {
                    let ddst = dst_root.join(dep);
                    if let Some(p) = ddst.parent() {
                        std::fs::create_dir_all(p).map_err(|err| ModelError::io(err.to_string()))?;
                    }
                    std::fs::copy(&dsrc, &ddst).map_err(|err| ModelError::io(err.to_string()))?;
                    files_copied += 1;
                }
            }
            self.add_entry(e.clone());
        }
        Ok(BundleReport { entries_copied: bundle.entries.len(), files_copied })
    }
}
