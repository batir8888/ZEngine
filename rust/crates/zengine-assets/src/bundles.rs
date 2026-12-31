//! Addressable content bundles, content manifest, dependency graph, incremental SHA-256 patching, and
//! ref-counted runtime mounting/unloading with CPU RAM cache eviction.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Map, json};
use zengine_core::{Json, files, hash};

use crate::AssetDatabase;

/// Default filename for the content delivery manifest shipped alongside `bundles/*.pak`.
pub const CONTENT_MANIFEST_FILE: &str = "content-manifest.json";
/// Format identifier recorded in every serialized [`ContentManifest`].
pub const CONTENT_MANIFEST_FORMAT: &str = "zengine.contentManifest";
/// Current schema version for [`ContentManifest`].
pub const CONTENT_MANIFEST_VERSION: u32 = 1;

/// One downloadable/mountable `ZENGPAK2` bundle entry inside a [`ContentManifest`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BundleEntry {
    /// Unique bundle identifier (e.g. `"base"`, `"level_01"`, `"patch_1_2"`).
    pub id: String,
    /// Relative file path under the bundles root (e.g. `"bundles/level_01.pak"`).
    pub file: String,
    /// Lowercase hex SHA-256 digest of the `.pak` file on disk.
    pub sha256: String,
    /// Size of the `.pak` file in bytes.
    pub size: u64,
    /// VFS overlay priority (higher priority overrides lower priority files; base is typically `0`).
    pub priority: i32,
    /// Other bundle ids that must be mounted before this bundle is used.
    pub dependencies: Vec<String>,
    /// Project-relative asset paths contained in this bundle (e.g. `"Assets/Levels/L1/Env.obj"`).
    pub assets: Vec<String>,
}

impl BundleEntry {
    pub fn to_json(&self) -> Json {
        json!({
            "id": self.id,
            "file": self.file,
            "sha256": self.sha256,
            "size": self.size,
            "priority": self.priority,
            "dependencies": self.dependencies,
            "assets": self.assets,
        })
    }

    pub fn from_json(j: &Json) -> Result<Self, String> {
        let obj = j.as_object().ok_or_else(|| "bundle entry must be a JSON object".to_owned())?;
        let str_field = |k: &str| -> Result<String, String> {
            obj.get(k)
                .and_then(Json::as_str)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .ok_or_else(|| format!("bundle entry missing string field '{k}'"))
        };
        let str_list = |k: &str| -> Vec<String> {
            obj.get(k)
                .and_then(Json::as_array)
                .map(|arr| arr.iter().filter_map(Json::as_str).map(normalize_asset_path).collect())
                .unwrap_or_default()
        };
        let deps = obj
            .get("dependencies")
            .and_then(Json::as_array)
            .map(|arr| arr.iter().filter_map(Json::as_str).map(str::to_owned).collect())
            .unwrap_or_default();
        Ok(Self {
            id: str_field("id")?,
            file: str_field("file")?,
            sha256: str_field("sha256")?.to_ascii_lowercase(),
            size: obj.get("size").and_then(Json::as_u64).unwrap_or(0),
            priority: obj.get("priority").and_then(Json::as_i64).unwrap_or(0) as i32,
            dependencies: deps,
            assets: str_list("assets"),
        })
    }
}

/// Content delivery manifest listing all addressable bundles, their SHA-256 hashes, priorities and dependencies.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContentManifest {
    pub format: String,
    pub version: u32,
    pub build_id: String,
    pub bundles: Vec<BundleEntry>,
}

impl Default for ContentManifest {
    fn default() -> Self {
        Self::new("")
    }
}

impl ContentManifest {
    pub fn new(build_id: impl Into<String>) -> Self {
        Self {
            format: CONTENT_MANIFEST_FORMAT.to_owned(),
            version: CONTENT_MANIFEST_VERSION,
            build_id: build_id.into(),
            bundles: Vec::new(),
        }
    }

    pub fn to_json(&self) -> Json {
        let mut root = Map::new();
        root.insert("format".into(), Json::String(self.format.clone()));
        root.insert("version".into(), Json::from(self.version));
        root.insert("buildId".into(), Json::String(self.build_id.clone()));
        root.insert("bundles".into(), Json::Array(self.bundles.iter().map(BundleEntry::to_json).collect()));
        Json::Object(root)
    }

    pub fn to_json_string(&self) -> Result<String, String> {
        serde_json::to_string_pretty(&self.to_json()).map(|s| s + "\n").map_err(|e| e.to_string())
    }

    pub fn from_json(j: &Json) -> Result<Self, String> {
        let obj = j.as_object().ok_or_else(|| "content manifest must be a JSON object".to_owned())?;
        let format = obj.get("format").and_then(Json::as_str).unwrap_or("");
        if format != CONTENT_MANIFEST_FORMAT {
            return Err(format!("unsupported content manifest format '{format}'"));
        }
        let version = obj.get("version").and_then(Json::as_u64).unwrap_or(0) as u32;
        if version == 0 || version > CONTENT_MANIFEST_VERSION {
            return Err(format!("unsupported content manifest version {version}"));
        }
        let build_id = obj.get("buildId").and_then(Json::as_str).unwrap_or("").to_owned();
        let raw_bundles = obj
            .get("bundles")
            .and_then(Json::as_array)
            .ok_or_else(|| "content manifest missing 'bundles' array".to_owned())?;
        let mut bundles = Vec::with_capacity(raw_bundles.len());
        let mut seen = BTreeSet::new();
        for item in raw_bundles {
            let entry = BundleEntry::from_json(item)?;
            if !seen.insert(entry.id.clone()) {
                return Err(format!("duplicate bundle id '{}' in content manifest", entry.id));
            }
            bundles.push(entry);
        }
        Ok(Self { format: format.to_owned(), version, build_id, bundles })
    }

    pub fn from_json_str(text: &str) -> Result<Self, String> {
        let j: Json = serde_json::from_str(text).map_err(|e| format!("invalid content manifest JSON: {e}"))?;
        Self::from_json(&j)
    }

    pub fn read_from_file(path: &Path) -> Result<Self, String> {
        let text = files::read_text_file(path).map_err(|e| format!("{}: {e}", path.display()))?;
        Self::from_json_str(&text)
    }

    pub fn write_to_file(&self, path: &Path) -> Result<(), String> {
        let text = self.to_json_string()?;
        files::write_text_file(path, &text).map_err(|e| format!("{}: {e}", path.display()))
    }

    pub fn find_bundle(&self, id: &str) -> Option<&BundleEntry> {
        self.bundles.iter().find(|b| b.id == id)
    }

    /// Finds the highest-priority bundle in this manifest that owns `asset_path`.
    pub fn bundle_of_asset(&self, asset_path: &str) -> Option<&BundleEntry> {
        let norm = normalize_asset_path(asset_path);
        self.bundles.iter().filter(|b| b.assets.iter().any(|a| same_asset_path(a, &norm))).max_by_key(|b| b.priority)
    }

    /// Returns `bundle_id` and all of its transitive dependencies in topological mount order (dependencies first).
    /// Fails if any referenced bundle is missing or if a dependency cycle exists.
    pub fn dependency_closure(&self, bundle_id: &str) -> Result<Vec<String>, String> {
        let mut out = Vec::new();
        let mut permanent = BTreeSet::new();
        let mut visiting = Vec::new();
        self.visit_deps(bundle_id, &mut permanent, &mut visiting, &mut out)?;
        Ok(out)
    }

    fn visit_deps(
        &self,
        id: &str,
        permanent: &mut BTreeSet<String>,
        visiting: &mut Vec<String>,
        out: &mut Vec<String>,
    ) -> Result<(), String> {
        if permanent.contains(id) {
            return Ok(());
        }
        if visiting.iter().any(|v| v == id) {
            visiting.push(id.to_owned());
            return Err(format!("bundle dependency cycle: {}", visiting.join(" -> ")));
        }
        let entry = self.find_bundle(id).ok_or_else(|| format!("unknown bundle '{id}' in content manifest"))?;
        visiting.push(id.to_owned());
        for dep in &entry.dependencies {
            self.visit_deps(dep, permanent, visiting, out)?;
        }
        visiting.pop();
        permanent.insert(id.to_owned());
        out.push(id.to_owned());
        Ok(())
    }

    /// Computes an incremental patch plan from `local` (if any) to `remote`.
    /// Bundles with identical `id` and `sha256` are skipped without re-downloading.
    pub fn diff(local: Option<&ContentManifest>, remote: &ContentManifest) -> PatchPlan {
        let mut download = Vec::new();
        let mut unchanged = Vec::new();
        let mut download_bytes = 0u64;

        for r in &remote.bundles {
            let matches_local = local
                .and_then(|l| l.find_bundle(&r.id))
                .is_some_and(|lb| lb.sha256.eq_ignore_ascii_case(&r.sha256) && lb.file == r.file);
            if matches_local {
                unchanged.push(r.id.clone());
            } else {
                download_bytes = download_bytes.saturating_add(r.size);
                download.push(r.clone());
            }
        }

        let mut remove = Vec::new();
        let mut remove_files = Vec::new();
        if let Some(l) = local {
            for lb in &l.bundles {
                if remote.find_bundle(&lb.id).is_none() {
                    remove.push(lb.id.clone());
                    remove_files.push(lb.file.clone());
                }
            }
        }

        PatchPlan { download, unchanged, remove, remove_files, download_bytes }
    }
}

/// Difference between a local and remote [`ContentManifest`], describing the minimal incremental update.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PatchPlan {
    /// New or modified bundles whose SHA-256 differs from the local copy.
    pub download: Vec<BundleEntry>,
    /// Bundle ids already up to date locally (skipped with zero network transfer).
    pub unchanged: Vec<String>,
    /// Obsolete bundle ids no longer present in the remote manifest.
    pub remove: Vec<String>,
    /// Relative paths of obsolete bundle files corresponding to `remove`.
    pub remove_files: Vec<String>,
    /// Total bytes to fetch across `download`.
    pub download_bytes: u64,
}

impl PatchPlan {
    pub fn is_up_to_date(&self) -> bool {
        self.download.is_empty() && self.remove.is_empty()
    }
}

/// Summary returned after [`apply_patch_plan`] finishes cleanly.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PatchApplyReport {
    pub downloaded: Vec<String>,
    pub skipped: Vec<String>,
    pub removed: Vec<String>,
    pub bytes_written: u64,
}

/// Stages `bytes` into `<target_path>.part`, verifies its SHA-256 digest on disk against `expected_sha256`,
/// and atomically replaces `target_path` only on exact match.
///
/// If the write fails or the digest does not match (truncated/corrupted transfer), the temporary `.part` file is
/// deleted and any previously installed `target_path` remains completely untouched.
pub fn stage_bundle_atomic(target_path: &Path, expected_sha256: &str, bytes: &[u8]) -> Result<(), String> {
    if let Some(parent) = target_path.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    }
    let mut part_os = target_path.as_os_str().to_owned();
    part_os.push(".part");
    let part_path = PathBuf::from(part_os);

    if let Err(e) = fs::write(&part_path, bytes) {
        let _ = fs::remove_file(&part_path);
        return Err(format!("failed writing staged bundle '{}': {e}", part_path.display()));
    }

    let actual = match hash::sha256_file_hex(&part_path) {
        Ok(h) => h,
        Err(e) => {
            let _ = fs::remove_file(&part_path);
            return Err(format!("failed hashing staged bundle '{}': {e}", part_path.display()));
        }
    };
    if !actual.eq_ignore_ascii_case(expected_sha256) {
        let _ = fs::remove_file(&part_path);
        return Err(format!(
            "SHA-256 mismatch for '{}': expected {}, got {actual}",
            target_path.display(),
            expected_sha256.to_ascii_lowercase()
        ));
    }

    if let Err(rename_err) = fs::rename(&part_path, target_path) {
        // Fallback when rename across filesystems or locked handles fails; clean up .part either way.
        if let Err(copy_err) = fs::copy(&part_path, target_path) {
            let _ = fs::remove_file(&part_path);
            return Err(format!(
                "failed committing staged bundle '{}' (rename: {rename_err}; copy: {copy_err})",
                target_path.display()
            ));
        }
        let _ = fs::remove_file(&part_path);
    }
    Ok(())
}

/// Executes `plan` under `bundles_root`, fetching only changed bundles through `fetch`, staging and verifying
/// each one atomically via [`stage_bundle_atomic`], and removing obsolete bundle files only once all downloads
/// succeed.
pub fn apply_patch_plan(
    plan: &PatchPlan,
    bundles_root: &Path,
    mut fetch: impl FnMut(&BundleEntry) -> Result<Vec<u8>, String>,
) -> Result<PatchApplyReport, String> {
    let mut downloaded = Vec::with_capacity(plan.download.len());
    let mut bytes_written = 0u64;

    for entry in &plan.download {
        let bytes = fetch(entry)?;
        let target = bundles_root.join(&entry.file);
        stage_bundle_atomic(&target, &entry.sha256, &bytes)?;
        bytes_written = bytes_written.saturating_add(bytes.len() as u64);
        downloaded.push(entry.id.clone());
    }

    let mut removed = Vec::new();
    for (id, rel) in plan.remove.iter().zip(&plan.remove_files) {
        let p = bundles_root.join(rel);
        if p.is_file() {
            let _ = fs::remove_file(&p);
        }
        removed.push(id.clone());
    }

    Ok(PatchApplyReport { downloaded, skipped: plan.unchanged.clone(), removed, bytes_written })
}

/// Runtime manager for addressable content bundles: mounts bundles and their transitive dependencies into the VFS
/// with reference counting, refreshes [`AssetDatabase`], and evicts unloaded bundle assets from CPU RAM caches.
pub struct BundleManager {
    project_root: PathBuf,
    bundles_root: PathBuf,
    manifest: ContentManifest,
    mounted_refs: BTreeMap<String, usize>,
    verify_hashes: bool,
}

impl BundleManager {
    pub fn new(project_root: impl Into<PathBuf>, bundles_root: impl Into<PathBuf>, manifest: ContentManifest) -> Self {
        Self {
            project_root: project_root.into(),
            bundles_root: bundles_root.into(),
            manifest,
            mounted_refs: BTreeMap::new(),
            verify_hashes: false,
        }
    }

    /// Enables or disables SHA-256 verification against the manifest before mounting each `.pak`.
    pub fn with_hash_verification(mut self, verify: bool) -> Self {
        self.verify_hashes = verify;
        self
    }

    pub fn manifest(&self) -> &ContentManifest {
        &self.manifest
    }

    pub fn is_mounted(&self, bundle_id: &str) -> bool {
        self.mounted_refs.get(bundle_id).copied().unwrap_or(0) > 0
    }

    pub fn ref_count(&self, bundle_id: &str) -> usize {
        self.mounted_refs.get(bundle_id).copied().unwrap_or(0)
    }

    pub fn mounted_ids(&self) -> Vec<String> {
        self.mounted_refs.keys().cloned().collect()
    }

    /// Mounts `bundle_id` and all of its transitive dependencies into the VFS (incrementing ref-counts) and refreshes
    /// `db` if any new bundle layer was mounted. Returns the ids of newly mounted bundles in dependency order.
    pub fn mount_bundle(&mut self, db: &mut AssetDatabase, bundle_id: &str) -> Result<Vec<String>, String> {
        let closure = self.manifest.dependency_closure(bundle_id)?;
        let mut newly_mounted = Vec::new();
        let mut incremented = Vec::new();

        for id in &closure {
            let cur = self.mounted_refs.get(id).copied().unwrap_or(0);
            if cur == 0 {
                let Some((entry_file, entry_sha, entry_priority)) =
                    self.manifest.find_bundle(id).map(|e| (e.file.clone(), e.sha256.clone(), e.priority))
                else {
                    self.rollback_mount(&newly_mounted, &incremented);
                    return Err(format!("unknown bundle '{id}'"));
                };
                let pak_path = self.bundles_root.join(&entry_file);
                if self.verify_hashes {
                    let actual = match hash::sha256_file_hex(&pak_path) {
                        Ok(h) => h,
                        Err(e) => {
                            self.rollback_mount(&newly_mounted, &incremented);
                            return Err(format!("{}: {e}", pak_path.display()));
                        }
                    };
                    if !actual.eq_ignore_ascii_case(&entry_sha) {
                        self.rollback_mount(&newly_mounted, &incremented);
                        return Err(format!(
                            "bundle '{id}' failed SHA-256 verification: expected {entry_sha}, got {actual}"
                        ));
                    }
                }
                if let Err(e) = files::mount_bundle(&self.project_root, id, entry_priority, &pak_path) {
                    self.rollback_mount(&newly_mounted, &incremented);
                    return Err(format!("failed mounting bundle '{id}' ({}): {e}", pak_path.display()));
                }
                newly_mounted.push(id.clone());
            }
            *self.mounted_refs.entry(id.clone()).or_insert(0) += 1;
            incremented.push(id.clone());
        }

        if !newly_mounted.is_empty() {
            db.refresh();
        }
        Ok(newly_mounted)
    }

    fn rollback_mount(&mut self, newly_mounted: &[String], incremented: &[String]) {
        for id in incremented {
            if let Some(rc) = self.mounted_refs.get_mut(id) {
                if *rc <= 1 {
                    self.mounted_refs.remove(id);
                } else {
                    *rc -= 1;
                }
            }
        }
        for id in newly_mounted {
            files::unmount_bundle(&self.project_root, id);
        }
    }

    /// Addressable lookup: finds the bundle owning `asset_path` in the manifest and mounts it plus its dependencies.
    pub fn mount_for_asset(&mut self, db: &mut AssetDatabase, asset_path: &str) -> Result<Vec<String>, String> {
        let id = self
            .manifest
            .bundle_of_asset(asset_path)
            .map(|b| b.id.clone())
            .ok_or_else(|| format!("asset '{asset_path}' is not listed in content manifest"))?;
        self.mount_bundle(db, &id)
    }

    /// Releases one reference to `bundle_id` and its transitive dependencies. Any bundle whose reference count drops
    /// to zero is unmounted from the VFS, its unique assets are evicted from `db`'s CPU RAM caches, and `db` is
    /// refreshed. Returns the ids of bundles that were fully unloaded.
    pub fn unload_bundle(&mut self, db: &mut AssetDatabase, bundle_id: &str) -> Result<Vec<String>, String> {
        let closure = self.manifest.dependency_closure(bundle_id)?;
        let mut unloaded = Vec::new();
        for id in closure.iter().rev() {
            let Some(rc) = self.mounted_refs.get_mut(id) else { continue };
            if *rc > 1 {
                *rc -= 1;
            } else {
                self.mounted_refs.remove(id);
                files::unmount_bundle(&self.project_root, id);
                unloaded.push(id.clone());
            }
        }
        if unloaded.is_empty() {
            return Ok(unloaded);
        }

        // Collect assets still owned by any remaining mounted bundle so shared overrides stay resident.
        let mut still_mounted_assets: BTreeSet<String> = BTreeSet::new();
        for id in self.mounted_refs.keys() {
            if let Some(entry) = self.manifest.find_bundle(id) {
                for a in &entry.assets {
                    still_mounted_assets.insert(asset_key(a));
                }
            }
        }
        let mut evict_paths = Vec::new();
        for id in &unloaded {
            if let Some(entry) = self.manifest.find_bundle(id) {
                for a in &entry.assets {
                    if !still_mounted_assets.contains(&asset_key(a)) {
                        evict_paths.push(a.clone());
                    }
                }
            }
        }
        db.evict_asset_paths(&evict_paths);
        db.refresh();
        Ok(unloaded)
    }
}

impl Drop for BundleManager {
    fn drop(&mut self) {
        for id in self.mounted_refs.keys() {
            files::unmount_bundle(&self.project_root, id);
        }
    }
}

fn normalize_asset_path(p: &str) -> String {
    p.replace('\\', "/").trim_start_matches('/').to_owned()
}

fn asset_key(p: &str) -> String {
    normalize_asset_path(p).to_ascii_lowercase()
}

fn same_asset_path(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b)
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use super::*;

    fn write_test_pak(path: &Path, files_in: &[(&str, &[u8])]) -> (String, u64) {
        if let Some(p) = path.parent() {
            fs::create_dir_all(p).unwrap();
        }
        let mut index = Vec::new();
        for &(rel, data) in files_in {
            index.push(json!({"path": rel, "size": data.len()}));
        }
        let idx = serde_json::to_vec(&index).unwrap();
        let mut f = fs::File::create(path).unwrap();
        f.write_all(zengine_core::pak::PAK_MAGIC).unwrap();
        f.write_all(&(idx.len() as u32).to_le_bytes()).unwrap();
        f.write_all(&idx).unwrap();
        for &(_, data) in files_in {
            f.write_all(data).unwrap();
        }
        drop(f);
        let digest = hash::sha256_file_hex(path).unwrap();
        let size = fs::metadata(path).unwrap().len();
        (digest, size)
    }

    const SAMPLE_OBJ: &[u8] = b"v 0 0 0\nv 1 0 0\nv 0 1 0\nf 1 2 3\n";

    #[test]
    fn manifest_round_trip_dependency_order_and_cycle_detection() {
        let mut m = ContentManifest::new("build-42");
        m.bundles.push(BundleEntry {
            id: "base".into(),
            file: "bundles/base.pak".into(),
            sha256: "a".repeat(64),
            size: 100,
            priority: 0,
            dependencies: vec![],
            assets: vec!["Assets/Common/Hero.obj".into()],
        });
        m.bundles.push(BundleEntry {
            id: "shared_tex".into(),
            file: "bundles/shared_tex.pak".into(),
            sha256: "b".repeat(64),
            size: 200,
            priority: 5,
            dependencies: vec!["base".into()],
            assets: vec!["Assets/Tex/Rock.png".into()],
        });
        m.bundles.push(BundleEntry {
            id: "level1".into(),
            file: "bundles/level1.pak".into(),
            sha256: "c".repeat(64),
            size: 300,
            priority: 10,
            dependencies: vec!["shared_tex".into()],
            assets: vec!["Assets/Levels/L1/Arena.obj".into()],
        });

        let text = m.to_json_string().unwrap();
        let parsed = ContentManifest::from_json_str(&text).unwrap();
        assert_eq!(parsed, m);
        assert_eq!(parsed.dependency_closure("level1").unwrap(), vec!["base", "shared_tex", "level1"]);
        assert_eq!(parsed.bundle_of_asset("Assets/Levels/L1/Arena.obj").unwrap().id, "level1");

        // Introduce a cycle base -> level1 -> shared_tex -> base and confirm error.
        let mut cyclic = parsed;
        cyclic.bundles[0].dependencies.push("level1".into());
        let err = cyclic.dependency_closure("level1").unwrap_err();
        assert!(err.contains("cycle"), "expected cycle error, got: {err}");
    }

    #[test]
    fn incremental_patch_skips_unchanged_and_rejects_corrupt_downloads_atomically() {
        let dir = tempfile::tempdir().unwrap();
        let bundles_root = dir.path().join("install");

        let base_bytes = b"ZENGPAK2-base-v1-payload".to_vec();
        let lvl1_v1_bytes = b"ZENGPAK2-level1-v1-payload".to_vec();
        let lvl1_v2_bytes = b"ZENGPAK2-level1-v2-updated-payload".to_vec();
        let old_dlc_bytes = b"ZENGPAK2-obsolete-dlc".to_vec();

        let base_hash = hash::sha256_hex(&base_bytes);
        let lvl1_v1_hash = hash::sha256_hex(&lvl1_v1_bytes);
        let lvl1_v2_hash = hash::sha256_hex(&lvl1_v2_bytes);
        let old_dlc_hash = hash::sha256_hex(&old_dlc_bytes);

        // Install initial v1 bundles on disk.
        stage_bundle_atomic(&bundles_root.join("bundles/base.pak"), &base_hash, &base_bytes).unwrap();
        stage_bundle_atomic(&bundles_root.join("bundles/level1.pak"), &lvl1_v1_hash, &lvl1_v1_bytes).unwrap();
        stage_bundle_atomic(&bundles_root.join("bundles/old_dlc.pak"), &old_dlc_hash, &old_dlc_bytes).unwrap();

        let local = ContentManifest {
            format: CONTENT_MANIFEST_FORMAT.into(),
            version: CONTENT_MANIFEST_VERSION,
            build_id: "v1".into(),
            bundles: vec![
                BundleEntry {
                    id: "base".into(),
                    file: "bundles/base.pak".into(),
                    sha256: base_hash.clone(),
                    size: base_bytes.len() as u64,
                    priority: 0,
                    dependencies: vec![],
                    assets: vec![],
                },
                BundleEntry {
                    id: "level1".into(),
                    file: "bundles/level1.pak".into(),
                    sha256: lvl1_v1_hash.clone(),
                    size: lvl1_v1_bytes.len() as u64,
                    priority: 10,
                    dependencies: vec!["base".into()],
                    assets: vec![],
                },
                BundleEntry {
                    id: "old_dlc".into(),
                    file: "bundles/old_dlc.pak".into(),
                    sha256: old_dlc_hash,
                    size: old_dlc_bytes.len() as u64,
                    priority: 10,
                    dependencies: vec![],
                    assets: vec![],
                },
            ],
        };

        // Remote v2 changes ONLY level1 and drops old_dlc; base is untouched.
        let remote = ContentManifest {
            format: CONTENT_MANIFEST_FORMAT.into(),
            version: CONTENT_MANIFEST_VERSION,
            build_id: "v2".into(),
            bundles: vec![
                local.bundles[0].clone(),
                BundleEntry {
                    id: "level1".into(),
                    file: "bundles/level1.pak".into(),
                    sha256: lvl1_v2_hash.clone(),
                    size: lvl1_v2_bytes.len() as u64,
                    priority: 10,
                    dependencies: vec!["base".into()],
                    assets: vec![],
                },
            ],
        };

        let plan = ContentManifest::diff(Some(&local), &remote);
        assert_eq!(plan.unchanged, vec!["base"]);
        assert_eq!(plan.download.len(), 1);
        assert_eq!(plan.download[0].id, "level1");
        assert_eq!(plan.download_bytes, lvl1_v2_bytes.len() as u64);
        assert_eq!(plan.remove, vec!["old_dlc"]);

        // Simulate a truncated / corrupted download: atomic staging must fail AND leave v1 intact!
        let bad_res = apply_patch_plan(&plan, &bundles_root, |_| Ok(lvl1_v2_bytes[..10].to_vec()));
        assert!(bad_res.is_err());
        assert_eq!(fs::read(bundles_root.join("bundles/level1.pak")).unwrap(), lvl1_v1_bytes);
        assert!(!bundles_root.join("bundles/level1.pak.part").exists());
        assert!(
            bundles_root.join("bundles/old_dlc.pak").is_file(),
            "obsolete bundle must not be removed on failed patch"
        );

        // Now deliver valid bytes: only level1 is fetched, base untouched, old_dlc cleaned up.
        let mut fetched_ids = Vec::new();
        let report = apply_patch_plan(&plan, &bundles_root, |entry| {
            fetched_ids.push(entry.id.clone());
            Ok(lvl1_v2_bytes.clone())
        })
        .unwrap();
        assert_eq!(fetched_ids, vec!["level1"]);
        assert_eq!(report.downloaded, vec!["level1"]);
        assert_eq!(report.skipped, vec!["base"]);
        assert_eq!(report.removed, vec!["old_dlc"]);
        assert_eq!(fs::read(bundles_root.join("bundles/level1.pak")).unwrap(), lvl1_v2_bytes);
        assert_eq!(fs::read(bundles_root.join("bundles/base.pak")).unwrap(), base_bytes);
        assert!(!bundles_root.join("bundles/old_dlc.pak").exists());
    }

    #[test]
    fn bundle_manager_mounts_dependencies_refcounts_and_evicts_ram_on_unload() {
        let dir = tempfile::tempdir().unwrap();
        let project = dir.path().join("Project");
        let bundles_root = dir.path().join("Store");
        fs::create_dir_all(&project).unwrap();

        let base_meta = b"{\"fileFormatVersion\":1,\"guid\":\"11111111111111111111111111111111\"}\n";
        let l1_meta = b"{\"fileFormatVersion\":1,\"guid\":\"22222222222222222222222222222222\"}\n";
        let l2_meta = b"{\"fileFormatVersion\":1,\"guid\":\"33333333333333333333333333333333\"}\n";

        let (base_sha, base_sz) = write_test_pak(
            &bundles_root.join("bundles/base.pak"),
            &[("Assets/Base/Cube.obj", SAMPLE_OBJ), ("Assets/Base/Cube.obj.meta", base_meta)],
        );
        let (l1_sha, l1_sz) = write_test_pak(
            &bundles_root.join("bundles/level1.pak"),
            &[("Assets/L1/Rock.obj", SAMPLE_OBJ), ("Assets/L1/Rock.obj.meta", l1_meta)],
        );
        let (l2_sha, l2_sz) = write_test_pak(
            &bundles_root.join("bundles/level2.pak"),
            &[("Assets/L2/Tree.obj", SAMPLE_OBJ), ("Assets/L2/Tree.obj.meta", l2_meta)],
        );

        let manifest = ContentManifest {
            format: CONTENT_MANIFEST_FORMAT.into(),
            version: CONTENT_MANIFEST_VERSION,
            build_id: "b1".into(),
            bundles: vec![
                BundleEntry {
                    id: "base".into(),
                    file: "bundles/base.pak".into(),
                    sha256: base_sha,
                    size: base_sz,
                    priority: 0,
                    dependencies: vec![],
                    assets: vec!["Assets/Base/Cube.obj".into()],
                },
                BundleEntry {
                    id: "level1".into(),
                    file: "bundles/level1.pak".into(),
                    sha256: l1_sha,
                    size: l1_sz,
                    priority: 10,
                    dependencies: vec!["base".into()],
                    assets: vec!["Assets/L1/Rock.obj".into()],
                },
                BundleEntry {
                    id: "level2".into(),
                    file: "bundles/level2.pak".into(),
                    sha256: l2_sha,
                    size: l2_sz,
                    priority: 10,
                    dependencies: vec!["base".into()],
                    assets: vec!["Assets/L2/Tree.obj".into()],
                },
            ],
        };

        let mut db = AssetDatabase::new();
        db.set_project_root(&project);
        let mut mgr = BundleManager::new(&project, &bundles_root, manifest).with_hash_verification(true);

        // Addressable mount of level1 pulls in its dependency `base` first.
        let mounted = mgr.mount_for_asset(&mut db, "Assets/L1/Rock.obj").unwrap();
        assert_eq!(mounted, vec!["base", "level1"]);
        assert_eq!(mgr.ref_count("base"), 1);
        assert_eq!(mgr.ref_count("level1"), 1);

        // Mounting level2 reuses already-mounted `base` (refcount -> 2).
        let mounted2 = mgr.mount_bundle(&mut db, "level2").unwrap();
        assert_eq!(mounted2, vec!["level2"]);
        assert_eq!(mgr.ref_count("base"), 2);

        // Load meshes from all three bundles into CPU RAM cache.
        assert!(db.load_mesh("11111111111111111111111111111111").is_some());
        assert!(db.load_mesh("22222222222222222222222222222222").is_some());
        assert!(db.load_mesh("33333333333333333333333333333333").is_some());
        let (mesh_bytes_all, _) = db.cache_ram_bytes();
        assert!(mesh_bytes_all > 0);

        // Unloading level1 must keep `base` mounted (refcount 2 -> 1), unmount level1, and free level1's RAM.
        let unloaded1 = mgr.unload_bundle(&mut db, "level1").unwrap();
        assert_eq!(unloaded1, vec!["level1"]);
        assert!(mgr.is_mounted("base"));
        assert_eq!(mgr.ref_count("base"), 1);
        assert!(!mgr.is_mounted("level1"));
        assert!(db.find_by_path("Assets/L1/Rock.obj").is_none());
        assert!(db.find_by_path("Assets/Base/Cube.obj").is_some());
        let (mesh_bytes_after_l1, _) = db.cache_ram_bytes();
        assert!(mesh_bytes_after_l1 < mesh_bytes_all, "unloading level1 must reduce mesh cache RAM");

        // Unloading level2 brings both level2 and base to 0 -> both unmount and CPU mesh cache drops to 0 bytes!
        let unloaded2 = mgr.unload_bundle(&mut db, "level2").unwrap();
        assert_eq!(unloaded2, vec!["level2", "base"]);
        assert!(!mgr.is_mounted("base"));
        assert!(!files::has_pak(&project));
        let (mesh_bytes_final, _) = db.cache_ram_bytes();
        assert_eq!(mesh_bytes_final, 0, "all bundle meshes must be evicted from CPU RAM");
    }
}
