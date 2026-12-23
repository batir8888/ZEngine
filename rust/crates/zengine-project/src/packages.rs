//! Packages and dependencies (FR-PKG-01..03).
//!
//! Packages/manifest.json lists the project's direct dependencies, name -> spec:
//! - `"1.2.0"`: a version from a registry (the editor's offline cache, folder or HTTP registries)
//! - `"file:../Shared/com.x"`: a package folder on disk, used in place (relative paths start at Packages/)
//! - `"file:../com.x-1.0.0.zip"`: an archive (.zip / .tgz / .tar.gz / .tar), extracted into the cache
//! - `"https://host/repo.git#v1"`: a Git repository (optional #branch, tag or commit; `?path=sub/folder`)
//!
//! A folder `Packages/<name>/` with a package.json is an embedded package and wins over any other source.
//! `"scopedRegistries": [{"name", "url", "scopes": ["com.company"]}]` route names with those prefixes to a registry;
//! `"registry": "<url or folder>"` adds a default registry.
//!
//! Resolution follows dependencies of dependencies (the highest requested version wins; a direct dependency always
//! wins), checks the "zengine" minimum editor version and writes Packages/packages-lock.json. Resolved packages are
//! mounted as `Packages/<name>/...` for the asset database and the script compiler (Library/PackageCache/mounts.json).

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::time::{Duration, UNIX_EPOCH};

use serde_json::Map;
use zengine_core::Json;
use zengine_core::files::{read_text_file, write_text_file};
use zengine_core::log_warn;
use zengine_platform::http::{self, HttpRequestSpec, HttpResultKind};

use crate::dump_json;
use crate::vcs::run_process;
use crate::version::EDITOR_VERSION;

const OFFLINE_CACHE: &str = "ZEngine (offline cache)";

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PackageSample {
    pub display_name: String,
    pub description: String,
    /// Path inside the package, usually "Samples~`/<name>"`.
    pub path: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PackageInfo {
    pub name: String,
    pub version: String,
    pub display_name: String,
    pub description: String,
    pub author: String,
    pub license: String,
    pub documentation_url: String,
    /// "zengine": the minimum editor version.
    pub min_editor: String,
    pub category: String,
    pub keywords: Vec<String>,
    /// name -> version
    pub dependencies: BTreeMap<String, String>,
    pub samples: Vec<PackageSample>,
}

fn str_or(j: &Json, key: &str, default: &str) -> String {
    j.get(key).and_then(Json::as_str).unwrap_or(default).to_owned()
}

impl PackageInfo {
    /// Reads a package.json document (missing fields get their defaults).
    pub fn from_json(j: &Json) -> Self {
        let mut p = PackageInfo::default();
        if !j.is_object() {
            return p;
        }
        p.name = str_or(j, "name", "");
        p.version = str_or(j, "version", "0.0.0");
        p.display_name = str_or(j, "displayName", &p.name);
        p.description = str_or(j, "description", "");
        p.license = str_or(j, "license", "");
        p.documentation_url = str_or(j, "documentationUrl", "");
        p.min_editor = str_or(j, "zengine", "");
        p.category = str_or(j, "category", "");
        if let Some(a) = j.get("author") {
            p.author = match a.as_str() {
                Some(s) => s.to_owned(),
                None => str_or(a, "name", ""),
            };
        }
        if let Some(Json::Array(k)) = j.get("keywords") {
            p.keywords = k.iter().filter_map(Json::as_str).map(str::to_owned).collect();
        }
        if let Some(Json::Object(d)) = j.get("dependencies") {
            for (k, v) in d {
                if let Some(v) = v.as_str() {
                    p.dependencies.insert(k.clone(), v.to_owned());
                }
            }
        }
        if let Some(Json::Array(s)) = j.get("samples") {
            p.samples = s
                .iter()
                .map(|s| PackageSample {
                    display_name: str_or(s, "displayName", "Sample"),
                    description: str_or(s, "description", ""),
                    path: str_or(s, "path", ""),
                })
                .collect();
        }
        p
    }

    /// Reads `<package_dir>/package.json`; `None` when it is missing, invalid or has no name.
    pub fn load(package_dir: &Path) -> Option<Self> {
        let text = read_text_file(package_dir.join("package.json")).ok()?;
        let j: Json = serde_json::from_str(&text).ok()?;
        if !j.is_object() || j.get("name").is_none() {
            return None;
        }
        let p = Self::from_json(&j);
        (!p.name.is_empty()).then_some(p)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PackageSource {
    #[default]
    Registry,
    Embedded,
    Local,
    Archive,
    Git,
    Builtin,
}

impl PackageSource {
    /// Display name.
    pub fn name(self) -> &'static str {
        match self {
            PackageSource::Embedded => "Embedded",
            PackageSource::Local => "Local",
            PackageSource::Archive => "Archive",
            PackageSource::Git => "Git",
            PackageSource::Builtin => "Built-in",
            PackageSource::Registry => "Registry",
        }
    }

    /// The "source" value in packages-lock.json.
    fn lock_name(self) -> &'static str {
        match self {
            PackageSource::Git => "git",
            PackageSource::Local => "local",
            PackageSource::Embedded => "embedded",
            PackageSource::Archive => "archive",
            PackageSource::Builtin => "builtin",
            PackageSource::Registry => "registry",
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct ResolvedPackage {
    pub info: PackageInfo,
    pub source: PackageSource,
    /// What the manifest asked for ("dependency" for indirect ones).
    pub spec: String,
    /// Registry name (registry packages).
    pub registry: String,
    /// Commit of a Git package.
    pub git_hash: String,
    /// Package contents.
    pub dir: PathBuf,
    pub direct: bool,
    pub depth: i32,
    pub required_by: Vec<String>,
}

/// A package version a registry offers.
#[derive(Clone, Debug, Default)]
pub struct RegistryPackage {
    pub info: PackageInfo,
    pub registry: String,
    /// Folder registries: package folder.
    pub dir: PathBuf,
    /// HTTP registries: archive to download.
    pub archive_url: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PackageRegistry {
    pub name: String,
    /// Folder path or http(s) URL with index.json.
    pub url: String,
    /// Empty: default registry.
    pub scopes: Vec<String>,
}

// ------------------------------------------------------------------ versions
/// Semantic versions: "1.2.3", "1.2.3-preview.1". Returns -1, 0 or 1.
pub fn compare_sem_ver(a: &str, b: &str) -> i32 {
    fn split(v: &str) -> (Vec<i64>, &str) {
        let (core, pre) = v.split_once('-').unwrap_or((v, ""));
        let mut nums: Vec<i64> = core.split('.').map(atoll).collect();
        while nums.len() < 3 {
            nums.push(0);
        }
        (nums, pre)
    }
    let ((na, pa), (nb, pb)) = (split(a), split(b));
    for i in 0..na.len().max(nb.len()) {
        let x = na.get(i).copied().unwrap_or(0);
        let y = nb.get(i).copied().unwrap_or(0);
        if x != y {
            return if x < y { -1 } else { 1 };
        }
    }
    if pa == pb {
        return 0;
    }
    if pa.is_empty() {
        return 1; // a release is newer than its pre-releases
    }
    if pb.is_empty() {
        return -1;
    }
    if pa < pb { -1 } else { 1 }
}

/// `std::atoll`: optional whitespace and sign, then leading digits.
fn atoll(s: &str) -> i64 {
    let s = s.trim_start();
    let (neg, digits) = match s.as_bytes().first() {
        Some(b'-') => (true, &s[1..]),
        Some(b'+') => (false, &s[1..]),
        _ => (false, s),
    };
    let mut v: i64 = 0;
    for c in digits.bytes().take_while(u8::is_ascii_digit) {
        v = v.wrapping_mul(10).wrapping_add((c - b'0') as i64);
    }
    if neg { -v } else { v }
}

// ------------------------------------------------------------------ helpers
fn is_http(s: &str) -> bool {
    s.starts_with("http://") || s.starts_with("https://")
}

fn is_git_spec(s: &str) -> bool {
    let base = &s[..s.find(['#', '?']).unwrap_or(s.len())];
    s.starts_with("git+")
        || s.starts_with("git@")
        || s.starts_with("ssh://")
        || (base.len() > 4 && base.ends_with(".git"))
}

fn is_archive(p: &Path) -> bool {
    let n = p.file_name().map(|n| n.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    [".zip", ".tgz", ".tar.gz", ".tar"].iter().any(|e| n.ends_with(e))
}

fn fnv(s: &str) -> u64 {
    let mut h: u64 = 1469598103934665603;
    for c in s.bytes() {
        h = (h ^ c as u64).wrapping_mul(1099511628211);
    }
    h
}

/// The low 10 hex digits of `v` (cache folder names).
fn hex(v: u64) -> String {
    let s = format!("{v:016x}");
    s[16 - 10..].to_owned()
}

fn path_str(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

/// '/' separators (`fs::path::generic_string`).
fn generic(p: &Path) -> String {
    let s = path_str(p);
    if cfg!(windows) { s.replace('\\', "/") } else { s }
}

/// `fs::weakly_canonical` without resolving symbolic links: an absolute path with "." and ".." folded away.
fn weakly_canonical(p: &Path) -> PathBuf {
    let abs = std::path::absolute(p).unwrap_or_else(|_| p.to_path_buf());
    let mut out = PathBuf::new();
    for c in abs.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

fn make_writable(dir: &Path) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        if let Ok(m) = fs::symlink_metadata(&p) {
            let mut perm = m.permissions();
            if perm.readonly() {
                #[allow(clippy::permissions_set_readonly_false)]
                perm.set_readonly(false);
                let _ = fs::set_permissions(&p, perm);
            }
            if m.is_dir() {
                make_writable(&p);
            }
        }
    }
}

fn remove_tree(dir: &Path) {
    if !dir.exists() {
        return;
    }
    make_writable(dir); // Git objects are read-only
    let _ = fs::remove_dir_all(dir);
}

fn copy_tree(from: &Path, to: &Path) -> bool {
    fn copy(from: &Path, to: &Path) -> std::io::Result<()> {
        fs::create_dir_all(to)?;
        for e in fs::read_dir(from)? {
            let e = e?;
            let dst = to.join(e.file_name());
            if e.file_type()?.is_dir() {
                copy(&e.path(), &dst)?;
            } else {
                fs::copy(e.path(), &dst)?;
            }
        }
        Ok(())
    }
    copy(from, to).is_ok()
}

fn sorted_subdirs(dir: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = fs::read_dir(dir)
        .map(|rd| rd.flatten().filter(|e| e.path().is_dir()).map(|e| e.path()).collect())
        .unwrap_or_default();
    v.sort();
    v
}

/// The folder holding package.json inside an extracted archive or clone (the top level or a sub-folder).
fn find_package_root(dir: &Path) -> Option<PathBuf> {
    if dir.join("package.json").exists() {
        return Some(dir.to_path_buf());
    }
    sorted_subdirs(dir).into_iter().find(|d| d.join("package.json").exists())
}

/// Extracts a .zip, .tar.gz / .tgz or .tar archive into `dest` (the format is told by the file's first bytes, so
/// downloaded ".pkg" files work too). Entries that would land outside `dest` are skipped.
fn extract_archive(file: &Path, dest: &Path) -> Result<(), String> {
    let mut f = fs::File::open(file).map_err(|e| e.to_string())?;
    let mut magic = [0u8; 4];
    let n = f.read(&mut magic).map_err(|e| e.to_string())?;
    drop(f);
    // Buffered: the decoders read in small pieces.
    let f = std::io::BufReader::new(fs::File::open(file).map_err(|e| e.to_string())?);
    fs::create_dir_all(dest).map_err(|e| e.to_string())?;
    if n >= 4 && magic == *b"PK\x03\x04" {
        let mut z = zip::ZipArchive::new(f).map_err(|e| e.to_string())?;
        z.extract(dest).map_err(|e| e.to_string())
    } else if n >= 2 && magic[..2] == [0x1f, 0x8b] {
        tar::Archive::new(flate2::read::GzDecoder::new(f)).unpack(dest).map_err(|e| e.to_string())
    } else {
        tar::Archive::new(f).unpack(dest).map_err(|e| e.to_string())
    }
}

fn download(url: &str, to: &Path) -> Result<(), String> {
    if let Some(dir) = to.parent() {
        let _ = fs::create_dir_all(dir);
    }
    let r = http::fetch(HttpRequestSpec { url: url.to_owned(), ..Default::default() });
    if r.kind != HttpResultKind::Success || r.status >= 400 {
        return Err(format!("Download failed: {url}"));
    }
    fs::write(to, &r.body).map_err(|_| format!("Cannot write {}", path_str(to)))
}

fn join_url(base: &str, rel: &str) -> String {
    if is_http(rel) {
        return rel.to_owned();
    }
    let mut b = base.to_owned();
    if !b.is_empty() && !b.ends_with('/') {
        b.push('/');
    }
    b + rel
}

fn tmp_name(seed: &str) -> String {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let n = SEQ.fetch_add(1, Ordering::Relaxed);
    format!("tmp-{}", hex(fnv(&format!("{seed}-{n}-{}", zengine_platform::os::tick_count_ms()))))
}

fn read_json(path: &Path) -> Option<Json> {
    serde_json::from_str(&read_text_file(path).ok()?).ok()
}

// ------------------------------------------------------------------ manager
/// The project's package manager. The C++ engine kept one global instance (`PackageManager::Get`); here the
/// caller owns it.
#[derive(Debug, Default)]
pub struct PackageManager {
    root: PathBuf,
    builtin: PathBuf,
    resolved: Vec<ResolvedPackage>,
    available: Vec<RegistryPackage>,
    available_valid: bool,
    generation: u64,
}

impl PackageManager {
    pub fn new() -> Self {
        Self::default()
    }

    /// Project folder and the editor's offline package cache (a folder registry shipped next to the executable).
    pub fn set_project(&mut self, project_root: &Path, builtin_registry: &Path) {
        self.root = project_root.to_path_buf();
        self.builtin = builtin_registry.to_path_buf();
        self.resolved.clear();
        self.available_valid = false;
    }

    pub fn project_root(&self) -> &Path {
        &self.root
    }

    fn cache_dir(&self) -> PathBuf {
        self.root.join("Library").join("PackageCache")
    }

    fn manifest_path(&self) -> PathBuf {
        self.root.join("Packages").join("manifest.json")
    }

    /// Packages/manifest.json; always an object with a "dependencies" object.
    pub fn manifest(&self) -> Json {
        let mut j = match read_json(&self.manifest_path()) {
            Some(Json::Object(m)) => m,
            _ => Map::new(),
        };
        if !j.get("dependencies").is_some_and(Json::is_object) {
            j.insert("dependencies".into(), Json::Object(Map::new()));
        }
        Json::Object(j)
    }

    /// Writes the manifest; keeps the previous one for [`undo_last_change`](Self::undo_last_change).
    pub fn save_manifest(&mut self, manifest: &Json) -> bool {
        let _ = fs::create_dir_all(self.cache_dir());
        if let Ok(old) = read_text_file(self.manifest_path()) {
            let _ = write_text_file(self.cache_dir().join("manifest.previous.json"), &old);
        }
        let _ = fs::create_dir_all(self.root.join("Packages"));
        self.available_valid = false;
        write_text_file(self.manifest_path(), &dump_json(manifest)).is_ok()
    }

    pub fn add_dependency(&mut self, name: &str, spec: &str) -> bool {
        if name.is_empty() || spec.is_empty() {
            return false;
        }
        let mut m = self.manifest();
        m["dependencies"][name] = Json::String(spec.to_owned());
        self.save_manifest(&m)
    }

    pub fn remove_dependency(&mut self, name: &str) -> bool {
        let mut m = self.manifest();
        // shift_remove keeps the order of the remaining dependencies (like ordered_json::erase).
        let Some(deps) = m["dependencies"].as_object_mut() else { return false };
        if deps.shift_remove(name).is_none() {
            return false;
        }
        self.save_manifest(&m)
    }

    pub fn can_undo(&self) -> bool {
        self.cache_dir().join("manifest.previous.json").exists()
    }

    /// Restores the manifest before the last change (a second undo restores it again).
    pub fn undo_last_change(&mut self) -> bool {
        let prev_path = self.cache_dir().join("manifest.previous.json");
        let Ok(prev) = read_text_file(&prev_path) else { return false };
        let current = read_text_file(self.manifest_path()).unwrap_or_default();
        if write_text_file(self.manifest_path(), &prev).is_err() {
            return false;
        }
        let _ = write_text_file(&prev_path, &current); // undo the undo
        true
    }

    pub fn registries(&self) -> Vec<PackageRegistry> {
        let mut out = Vec::new();
        if !self.builtin.as_os_str().is_empty() {
            out.push(PackageRegistry { name: OFFLINE_CACHE.into(), url: path_str(&self.builtin), scopes: vec![] });
        }
        let m = self.manifest();
        if let Some(r) = m.get("registry").and_then(Json::as_str) {
            out.push(PackageRegistry { name: "Default".into(), url: r.to_owned(), scopes: vec![] });
        }
        if let Some(Json::Array(regs)) = m.get("scopedRegistries") {
            for r in regs {
                let mut pr =
                    PackageRegistry { name: str_or(r, "name", "Scoped"), url: str_or(r, "url", ""), scopes: vec![] };
                if let Some(Json::Array(s)) = r.get("scopes") {
                    pr.scopes = s.iter().filter_map(Json::as_str).map(str::to_owned).collect();
                }
                if !pr.url.is_empty() {
                    out.push(pr);
                }
            }
        }
        out
    }

    /// Every version every registry offers (sorted by name, newest version first). Cached until the manifest
    /// changes or `refresh` is set.
    pub fn available(&mut self, refresh: bool) -> &[RegistryPackage] {
        if self.available_valid && !refresh {
            return &self.available;
        }
        let regs = self.registries();
        let cache_dir = self.cache_dir();
        let in_scope =
            |scope: &str, name: &str| name == scope || name.strip_prefix(scope).is_some_and(|r| r.starts_with('.'));
        let load_reg = |reg: &PackageRegistry| -> Vec<RegistryPackage> {
            let mut out = Vec::new();
            let scoped = |name: &str| reg.scopes.is_empty() || reg.scopes.iter().any(|s| in_scope(s, name));
            if is_http(&reg.url) {
                let idx = cache_dir.join("registries").join(format!("{}.json", hex(fnv(&reg.url))));
                if let Err(err) = download(&join_url(&reg.url, "index.json"), &idx)
                    && !idx.exists()
                {
                    log_warn!("{err}");
                    return out;
                }
                let Some(Json::Object(j)) = read_json(&idx) else { return out };
                let packages: Vec<&Json> = match j.get("packages") {
                    Some(Json::Array(a)) => a.iter().collect(),
                    Some(Json::Object(o)) => o.values().collect(),
                    _ => return out,
                };
                for p in packages {
                    let rp = RegistryPackage {
                        info: PackageInfo::from_json(p),
                        registry: reg.name.clone(),
                        dir: PathBuf::new(),
                        archive_url: join_url(&reg.url, &str_or(p, "archive", "")),
                    };
                    if !rp.info.name.is_empty() && scoped(&rp.info.name) {
                        out.push(rp);
                    }
                }
                return out;
            }
            // Folder registry: every folder (up to three levels deep) with a package.json is one package version.
            let dir = PathBuf::from(reg.url.strip_prefix("file:").unwrap_or(&reg.url));
            if !dir.is_dir() {
                return out;
            }
            fn walk(
                d: &Path,
                depth: i32,
                reg: &PackageRegistry,
                scoped: &dyn Fn(&str) -> bool,
                out: &mut Vec<RegistryPackage>,
            ) {
                if let Some(info) = PackageInfo::load(d) {
                    if scoped(&info.name) {
                        out.push(RegistryPackage {
                            info,
                            registry: reg.name.clone(),
                            dir: d.to_path_buf(),
                            archive_url: String::new(),
                        });
                    }
                    return;
                }
                if depth >= 3 {
                    return;
                }
                for s in sorted_subdirs(d) {
                    walk(&s, depth + 1, reg, scoped, out);
                }
            }
            walk(&dir, 0, reg, &scoped, &mut out);
            out
        };

        let mut available = Vec::new();
        if regs.len() <= 1 {
            for reg in &regs {
                available.extend(load_reg(reg));
            }
        } else {
            let slots: Vec<Mutex<Vec<RegistryPackage>>> = (0..regs.len()).map(|_| Mutex::new(Vec::new())).collect();
            let next = AtomicUsize::new(0);
            let workers = regs.len().min(4);
            std::thread::scope(|s| {
                for _ in 0..workers {
                    s.spawn(|| {
                        loop {
                            let i = next.fetch_add(1, Ordering::Relaxed);
                            let Some(reg) = regs.get(i) else { break };
                            *slots[i].lock().unwrap_or_else(|e| e.into_inner()) = load_reg(reg);
                        }
                    });
                }
            });
            for slot in slots {
                available.extend(slot.into_inner().unwrap_or_else(|e| e.into_inner()));
            }
        }
        // Scoped registries own their names: drop the same names from other registries.
        let owner_of = |name: &str| -> Option<&str> {
            regs.iter().find(|r| r.scopes.iter().any(|s| in_scope(s, name))).map(|r| r.name.as_str())
        };
        available.retain(|p| owner_of(&p.info.name).is_none_or(|o| o == p.registry));
        available.sort_by(|a, b| {
            a.info.name.cmp(&b.info.name).then_with(|| compare_sem_ver(&b.info.version, &a.info.version).cmp(&0))
        });
        // One entry per name+version (the first registry wins).
        available.dedup_by(|b, a| a.info.name == b.info.name && a.info.version == b.info.version);
        self.available = available;
        self.available_valid = true;
        &self.available
    }

    pub fn versions_of(&mut self, name: &str) -> Vec<String> {
        self.available(false).iter().filter(|p| p.info.name == name).map(|p| p.info.version.clone()).collect()
    }

    /// Releases first: a pre-release is only "latest" when nothing else exists.
    pub fn latest_version(&mut self, name: &str) -> String {
        let (mut best, mut best_pre) = (String::new(), String::new());
        for v in self.versions_of(name) {
            let slot = if v.contains('-') { &mut best_pre } else { &mut best };
            if slot.is_empty() || compare_sem_ver(&v, slot) > 0 {
                *slot = v;
            }
        }
        if best.is_empty() { best_pre } else { best }
    }

    pub fn resolved(&self) -> &[ResolvedPackage] {
        &self.resolved
    }

    pub fn find(&self, name: &str) -> Option<&ResolvedPackage> {
        self.resolved.iter().find(|p| p.info.name == name)
    }

    /// Package name -> folder, as used for `"Packages/<name>/..."` paths.
    pub fn mounts(&self) -> Vec<(String, PathBuf)> {
        self.resolved.iter().map(|p| (p.info.name.clone(), p.dir.clone())).collect()
    }

    /// Bumped by every successful [`resolve`](Self::resolve).
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// Mounts of a project without resolving (player builds and tools): mounts.json, else Packages/* folders.
    pub fn read_mounts(project_root: &Path) -> Vec<(String, PathBuf)> {
        if let Some(Json::Object(j)) = read_json(&project_root.join("Library").join("PackageCache").join("mounts.json"))
        {
            return j
                .iter()
                .filter_map(|(k, v)| v.as_str().map(|v| (k.clone(), PathBuf::from(v))))
                .filter(|(_, p)| p.is_dir())
                .collect();
        }
        let mut m: Vec<(String, PathBuf)> = zengine_core::files::read_dir(project_root.join("Packages"))
            .map(|entries| {
                entries
                    .into_iter()
                    .filter(|e| e.is_dir)
                    .filter_map(|e| PackageInfo::load(&e.path).map(|i| (i.name, e.path)))
                    .collect()
            })
            .unwrap_or_default();
        m.sort();
        m
    }

    // -------------------------------------------------------------- fetching
    fn fetch_registry(&self, rp: &RegistryPackage) -> Result<PathBuf, String> {
        let out_dir = self.cache_dir().join(format!("{}@{}", rp.info.name, rp.info.version));
        if out_dir.join("package.json").exists() {
            return Ok(out_dir);
        }
        let tmp = self.cache_dir().join(tmp_name(&format!("{}{}", rp.info.name, rp.info.version)));
        remove_tree(&tmp);
        let result = if !rp.archive_url.is_empty() {
            let file = self.cache_dir().join("downloads").join(format!("{}-{}.pkg", rp.info.name, rp.info.version));
            download(&rp.archive_url, &file).and_then(|()| {
                let r = extract_archive(&file, &tmp);
                match (r, find_package_root(&tmp)) {
                    (Ok(()), Some(pr)) => fs::rename(pr, &out_dir).map_err(|e| e.to_string()),
                    (Ok(()), None) => Err(format!("Could not extract {}: no package.json inside", rp.archive_url)),
                    (Err(e), _) => Err(format!("Could not extract {}: {e}", rp.archive_url)),
                }
            })
        } else if copy_tree(&rp.dir, &tmp) && fs::rename(&tmp, &out_dir).is_ok() {
            Ok(())
        } else {
            Err(format!("Could not copy {}", path_str(&rp.dir)))
        };
        remove_tree(&tmp);
        result.map(|()| out_dir)
    }

    fn fetch_archive(&self, archive: &Path, name: &str) -> Result<PathBuf, String> {
        let Ok(meta) = fs::metadata(archive) else { return Err(format!("Archive not found: {}", path_str(archive))) };
        // Any stamp that changes with the file will do: it only names the cache folder.
        let mtime = meta.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).unwrap_or(Duration::ZERO);
        let stamp = (mtime.as_nanos() / 100) as u64 ^ meta.len();
        let out_dir = self.cache_dir().join(format!("{name}@{}", hex(fnv(&path_str(archive)) ^ stamp)));
        if out_dir.join("package.json").exists() {
            return Ok(out_dir);
        }
        let tmp = self.cache_dir().join(tmp_name(name));
        remove_tree(&tmp);
        let result = match extract_archive(archive, &tmp) {
            Ok(()) => match find_package_root(&tmp) {
                Some(pr) => {
                    fs::rename(pr, &out_dir).map_err(|e| format!("Could not extract {}: {e}", path_str(archive)))
                }
                None => Err(format!("Could not extract {}: no package.json inside", path_str(archive))),
            },
            Err(e) => Err(format!("Could not extract {}: {e}", path_str(archive))),
        };
        remove_tree(&tmp);
        result.map(|()| out_dir)
    }

    /// `url[?path=sub/folder][#revision]`; returns the package folder and the commit hash.
    fn fetch_git(&self, spec: &str, name: &str, locked_hash: &str) -> Result<(PathBuf, String), String> {
        let mut url = spec.strip_prefix("git+").unwrap_or(spec).to_owned();
        let mut rev = String::new();
        let mut sub = String::new();
        if let Some(h) = url.find('#') {
            rev = url[h + 1..].to_owned();
            url.truncate(h);
        }
        if let Some(q) = url.find("?path=") {
            sub = url[q + 6..].to_owned();
            url.truncate(q);
        }
        let sub = sub.trim_start_matches('/').to_owned();
        let key = format!("{name}@{}", hex(fnv(&format!("{url}|{sub}"))));
        let short = |h: &str| h.chars().take(10).collect::<String>();
        if !locked_hash.is_empty() {
            let out_dir = self.cache_dir().join(format!("{key}-{}", short(locked_hash)));
            if out_dir.join("package.json").exists() {
                return Ok((out_dir, locked_hash.to_owned()));
            }
        }
        let tmp = self.cache_dir().join(tmp_name(name));
        remove_tree(&tmp);
        let tmp_s = path_str(&tmp);
        let mut args: Vec<&str> = vec!["-c", "credential.interactive=never", "clone", "-q"];
        let shallow = locked_hash.is_empty() && (rev.is_empty() || rev.len() < 40);
        if shallow {
            args.extend(["--depth", "1"]);
            if !rev.is_empty() {
                args.extend(["--branch", rev.as_str()]);
            }
        }
        args.push(&url);
        args.push(&tmp_s);
        let git_timeout = Some(Duration::from_millis(300_000));
        let mut r = run_process("git", &args, Path::new(""), git_timeout);
        if r.ok && !shallow {
            let target = if !locked_hash.is_empty() { locked_hash } else { rev.as_str() };
            if !target.is_empty() {
                r = run_process(
                    "git",
                    &["-c", "advice.detachedHead=false", "checkout", "-q", target],
                    &tmp,
                    Some(crate::vcs::DEFAULT_PROCESS_TIMEOUT),
                );
            }
        }
        if !r.ok {
            remove_tree(&tmp);
            return Err(format!("git: {}", r.output));
        }
        let head = run_process("git", &["rev-parse", "HEAD"], &tmp, Some(crate::vcs::DEFAULT_PROCESS_TIMEOUT));
        let hash = head.output.split(['\r', '\n']).next().unwrap_or_default().to_owned();
        let pkg = if sub.is_empty() { tmp.clone() } else { tmp.join(&sub) };
        if !pkg.join("package.json").exists() {
            remove_tree(&tmp);
            return Err(format!("No package.json in {spec}"));
        }
        let out_dir = self.cache_dir().join(format!("{key}-{}", short(&hash)));
        remove_tree(&out_dir);
        remove_tree(&pkg.join(".git"));
        let ok = fs::rename(&pkg, &out_dir).is_ok() || copy_tree(&pkg, &out_dir);
        remove_tree(&tmp);
        if ok { Ok((out_dir, hash)) } else { Err("Could not copy the cloned package".into()) }
    }

    // -------------------------------------------------------------- resolution
    /// Resolves the manifest, fetches what is missing and writes the lock file and Library/PackageCache/mounts.json.
    /// False on errors (the previous resolution stays in effect); `errors` lists them.
    ///
    /// The C++ version also handed the mounts to the asset database; here the caller applies `mounts`
    /// (Self::mounts) to the asset database after a successful resolve.
    pub fn resolve(&mut self, errors: &mut Vec<String>) -> bool {
        errors.clear();
        if self.root.as_os_str().is_empty() {
            return false;
        }
        let _ = fs::create_dir_all(self.cache_dir());
        let manifest = self.manifest();
        // Git revisions pinned by the previous lock file (so a resolve does not jump to a newer commit by itself).
        let mut locked_git: HashMap<String, String> = HashMap::new();
        if let Some(Json::Object(l)) = read_json(&self.root.join("Packages").join("packages-lock.json"))
            && let Some(Json::Object(deps)) = l.get("dependencies")
        {
            for (k, v) in deps {
                if v.get("source").and_then(Json::as_str) == Some("git") {
                    locked_git.insert(format!("{k}|{}", str_or(v, "spec", "")), str_or(v, "hash", ""));
                }
            }
        }

        let mut fixed: BTreeMap<String, ResolvedPackage> = BTreeMap::new(); // embedded, local, archive, git
        let mut direct_registry: BTreeMap<String, String> = BTreeMap::new(); // name -> version asked by the manifest
        // Embedded packages are always part of the project.
        for d in sorted_subdirs(&self.root.join("Packages")) {
            let Some(info) = PackageInfo::load(&d) else { continue };
            let rp = ResolvedPackage {
                info: info.clone(),
                source: PackageSource::Embedded,
                spec: "embedded".into(),
                dir: d,
                direct: true,
                ..Default::default()
            };
            fixed.insert(info.name, rp);
        }
        enum FixedTask {
            Error(String),
            Ready { name: String, spec: String, source: PackageSource, dir: PathBuf },
            Archive { name: String, spec: String, archive: PathBuf },
            Git { name: String, spec: String, locked: String },
        }
        let empty = Map::new();
        let mut tasks: Vec<FixedTask> = Vec::new();
        for (name, spec_j) in manifest["dependencies"].as_object().unwrap_or(&empty) {
            let Some(spec) = spec_j.as_str() else {
                tasks.push(FixedTask::Error(format!("{name}: the version must be a string")));
                continue;
            };
            if let Some(f) = fixed.get_mut(name) {
                f.spec = format!("{spec} (embedded)");
                continue;
            }
            if let Some(rel) = spec.strip_prefix("file:") {
                let mut p = PathBuf::from(rel);
                if p.is_relative() {
                    p = self.root.join("Packages").join(p);
                }
                let p = weakly_canonical(&p);
                if p.is_dir() {
                    tasks.push(FixedTask::Ready {
                        name: name.clone(),
                        spec: spec.to_owned(),
                        source: PackageSource::Local,
                        dir: p,
                    });
                } else if is_archive(&p) {
                    tasks.push(FixedTask::Archive { name: name.clone(), spec: spec.to_owned(), archive: p });
                } else {
                    tasks.push(FixedTask::Error(format!("{name}: {spec} is neither a folder nor an archive")));
                }
            } else if is_git_spec(spec) {
                let locked = locked_git.get(&format!("{name}|{spec}")).cloned().unwrap_or_default();
                tasks.push(FixedTask::Git { name: name.clone(), spec: spec.to_owned(), locked });
            } else {
                direct_registry.insert(name.clone(), spec.to_owned());
            }
        }

        // Fetch archives and Git repositories in parallel when multiple are requested.
        let fetch_indices: Vec<usize> = tasks
            .iter()
            .enumerate()
            .filter_map(|(i, t)| matches!(t, FixedTask::Archive { .. } | FixedTask::Git { .. }).then_some(i))
            .collect();
        type FetchOutcome = Result<(PathBuf, String), String>;
        let mut fetched: Vec<Option<FetchOutcome>> = (0..tasks.len()).map(|_| None).collect();
        if fetch_indices.len() <= 1 {
            for idx in fetch_indices {
                fetched[idx] = Some(match &tasks[idx] {
                    FixedTask::Archive { name, archive, .. } => {
                        self.fetch_archive(archive, name).map(|d| (d, String::new()))
                    }
                    FixedTask::Git { name, spec, locked } => self.fetch_git(spec, name, locked),
                    _ => unreachable!(),
                });
            }
        } else {
            let slots: Vec<Mutex<Option<FetchOutcome>>> = (0..fetch_indices.len()).map(|_| Mutex::new(None)).collect();
            let next = AtomicUsize::new(0);
            let workers = fetch_indices.len().min(4);
            std::thread::scope(|s| {
                for _ in 0..workers {
                    s.spawn(|| {
                        loop {
                            let k = next.fetch_add(1, Ordering::Relaxed);
                            let Some(&idx) = fetch_indices.get(k) else { break };
                            let res = match &tasks[idx] {
                                FixedTask::Archive { name, archive, .. } => {
                                    self.fetch_archive(archive, name).map(|d| (d, String::new()))
                                }
                                FixedTask::Git { name, spec, locked } => self.fetch_git(spec, name, locked),
                                _ => unreachable!(),
                            };
                            *slots[k].lock().unwrap_or_else(|e| e.into_inner()) = Some(res);
                        }
                    });
                }
            });
            for (k, idx) in fetch_indices.into_iter().enumerate() {
                fetched[idx] = slots[k].lock().unwrap_or_else(|e| e.into_inner()).take();
            }
        }

        for (idx, task) in tasks.into_iter().enumerate() {
            let (name, spec, source, dir, git_hash) = match task {
                FixedTask::Error(e) => {
                    errors.push(e);
                    continue;
                }
                FixedTask::Ready { name, spec, source, dir } => (name, spec, source, dir, String::new()),
                FixedTask::Archive { name, spec, .. } => match fetched[idx].take().expect("archive result") {
                    Ok((d, h)) => (name, spec, PackageSource::Archive, d, h),
                    Err(e) => {
                        errors.push(format!("{name}: {e}"));
                        continue;
                    }
                },
                FixedTask::Git { name, spec, .. } => match fetched[idx].take().expect("git result") {
                    Ok((d, h)) => (name, spec, PackageSource::Git, d, h),
                    Err(e) => {
                        errors.push(format!("{name}: {e}"));
                        continue;
                    }
                },
            };
            let Some(info) = PackageInfo::load(&dir) else {
                errors.push(format!("{name}: package.json is missing or invalid in {}", path_str(&dir)));
                continue;
            };
            if info.name != name {
                errors.push(format!("{name}: the package at {spec} is named '{}'", info.name));
                continue;
            }
            fixed.insert(
                name,
                ResolvedPackage { info, source, spec, dir, git_hash, direct: true, ..Default::default() },
            );
        }

        // Only refresh registries when the manifest or a fixed package actually needs a registry dependency.
        let needs_registry = !direct_registry.is_empty()
            || fixed.values().any(|p| p.info.dependencies.keys().any(|dn| !fixed.contains_key(dn)));

        let mut result: Vec<ResolvedPackage> = fixed.values().cloned().collect();
        if needs_registry {
            self.available(true);
            let avail_ref = &self.available;
            let find_avail = |n: &str, v: &str| avail_ref.iter().find(|p| p.info.name == n && p.info.version == v);
            let mut chosen: BTreeMap<String, String> = BTreeMap::new(); // registry name -> version
            for _ in 0..32 {
                let mut requests: BTreeMap<String, Vec<(String, String)>> = BTreeMap::new();
                for (n, v) in &direct_registry {
                    requests.entry(n.clone()).or_default().push((v.clone(), "manifest".into()));
                }
                let mut add_deps = |info: &PackageInfo| {
                    for (dn, dv) in &info.dependencies {
                        if !fixed.contains_key(dn) {
                            requests.entry(dn.clone()).or_default().push((dv.clone(), info.name.clone()));
                        }
                    }
                };
                for p in fixed.values() {
                    add_deps(&p.info);
                }
                for (n, v) in &chosen {
                    if let Some(rp) = find_avail(n, v) {
                        add_deps(&rp.info);
                    }
                }
                let mut next = BTreeMap::new();
                for (n, reqs) in requests {
                    if let Some(v) = direct_registry.get(&n) {
                        next.insert(n, v.clone()); // a direct dependency always wins
                        continue;
                    }
                    let mut best = String::new();
                    for (v, _from) in reqs {
                        if best.is_empty() || compare_sem_ver(&v, &best) > 0 {
                            best = v;
                        }
                    }
                    next.insert(n, best);
                }
                if next == chosen {
                    break;
                }
                chosen = next;
            }

            let mut to_fetch: Vec<(&str, &RegistryPackage)> = Vec::new();
            for (n, v) in &chosen {
                if let Some(rp) = find_avail(n, v) {
                    to_fetch.push((n.as_str(), rp));
                } else {
                    let versions: Vec<&str> =
                        avail_ref.iter().filter(|p| p.info.name == *n).map(|p| p.info.version.as_str()).collect();
                    let avail = if versions.is_empty() {
                        String::new()
                    } else {
                        format!(" (available: {})", versions.join(", "))
                    };
                    errors.push(format!("{n}@{v} was not found in any registry{avail}"));
                }
            }

            // Fetch registry packages in parallel when multiple are needed.
            let fetched_reg: Vec<Result<PathBuf, String>> = if to_fetch.len() <= 1 {
                to_fetch.iter().map(|(_, rp)| self.fetch_registry(rp)).collect()
            } else {
                let slots: Vec<Mutex<Option<Result<PathBuf, String>>>> =
                    (0..to_fetch.len()).map(|_| Mutex::new(None)).collect();
                let next = AtomicUsize::new(0);
                let workers = to_fetch.len().min(4);
                std::thread::scope(|s| {
                    for _ in 0..workers {
                        s.spawn(|| {
                            loop {
                                let k = next.fetch_add(1, Ordering::Relaxed);
                                let Some(&(_, rp)) = to_fetch.get(k) else { break };
                                let res = self.fetch_registry(rp);
                                *slots[k].lock().unwrap_or_else(|e| e.into_inner()) = Some(res);
                            }
                        });
                    }
                });
                slots
                    .into_iter()
                    .map(|m| m.into_inner().unwrap_or_else(|e| e.into_inner()).expect("registry fetch result"))
                    .collect()
            };

            for ((n, rp), res) in to_fetch.into_iter().zip(fetched_reg) {
                match res {
                    Ok(dir) => {
                        let direct = direct_registry.contains_key(n);
                        result.push(ResolvedPackage {
                            info: rp.info.clone(),
                            registry: rp.registry.clone(),
                            source: if rp.registry == OFFLINE_CACHE {
                                PackageSource::Builtin
                            } else {
                                PackageSource::Registry
                            },
                            direct,
                            spec: if direct { direct_registry[n].clone() } else { "dependency".into() },
                            dir,
                            ..Default::default()
                        });
                    }
                    Err(e) => errors.push(format!("{n}: {e}")),
                }
            }
        }

        // Requirements, depth and compatibility.
        let by_name: HashMap<String, usize> =
            result.iter().enumerate().map(|(i, r)| (r.info.name.clone(), i)).collect();
        for i in 0..result.len() {
            let deps: Vec<(String, String)> =
                result[i].info.dependencies.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
            let rname = result[i].info.name.clone();
            for (dn, dv) in deps {
                let Some(&di) = by_name.get(&dn) else { continue };
                result[di].required_by.push(rname.clone());
                let d = &result[di];
                if d.source != PackageSource::Registry && d.source != PackageSource::Builtin {
                    continue;
                }
                if compare_sem_ver(&d.info.version, &dv) < 0 {
                    log_warn!("Packages: {rname} needs {dn} {dv} or newer, but the project pins {}", d.info.version);
                }
            }
            let r = &result[i];
            if !r.info.min_editor.is_empty() && compare_sem_ver(&r.info.min_editor, EDITOR_VERSION) > 0 {
                errors.push(format!(
                    "{}@{} requires ZEngine {} (this editor is {EDITOR_VERSION})",
                    r.info.name, r.info.version, r.info.min_editor
                ));
            }
        }
        for r in &mut result {
            r.depth = if r.direct { 0 } else { -1 };
        }
        let mut changed = true;
        while changed {
            changed = false;
            for i in 0..result.len() {
                for by in result[i].required_by.clone() {
                    let bd = result[by_name[&by]].depth;
                    let r = &mut result[i];
                    if bd >= 0 && (r.depth < 0 || r.depth > bd + 1) {
                        r.depth = bd + 1;
                        changed = true;
                    }
                }
            }
        }
        if !errors.is_empty() {
            return false;
        }
        result.sort_by(|a, b| a.info.name.cmp(&b.info.name));

        // Lock file and mounts.
        let mut deps = Map::new();
        let mut mounts = Map::new();
        for r in &result {
            let mut d = Map::new();
            d.insert("version".into(), r.info.version.clone().into());
            d.insert("depth".into(), r.depth.into());
            d.insert("source".into(), r.source.lock_name().into());
            d.insert("spec".into(), r.spec.clone().into());
            if !r.registry.is_empty() {
                d.insert("registry".into(), r.registry.clone().into());
            }
            if !r.git_hash.is_empty() {
                d.insert("hash".into(), r.git_hash.clone().into());
            }
            let dd: Map<String, Json> =
                r.info.dependencies.iter().map(|(k, v)| (k.clone(), v.clone().into())).collect();
            d.insert("dependencies".into(), Json::Object(dd));
            deps.insert(r.info.name.clone(), Json::Object(d));
            mounts.insert(r.info.name.clone(), generic(&r.dir).into());
        }
        let mut lock = Map::new();
        lock.insert("dependencies".into(), Json::Object(deps));
        let _ = write_text_file(self.root.join("Packages").join("packages-lock.json"), &dump_json(&Json::Object(lock)));
        let _ = write_text_file(self.cache_dir().join("mounts.json"), &dump_json(&Json::Object(mounts)));
        self.resolved = result;
        self.generation += 1;
        true
    }

    // -------------------------------------------------------------- samples and documents
    /// Copies Samples~`/<sample>` into `Assets/Samples/<package display name>/<version>/<sample>`; returns that folder
    /// (project-relative). .meta files are skipped: fresh GUIDs let a sample be imported more than once.
    pub fn import_sample(&self, name: &str, sample_index: usize) -> Option<String> {
        let p = self.find(name)?;
        let s = p.info.samples.get(sample_index)?;
        let src = p.dir.join(&s.path);
        if !src.is_dir() {
            return None;
        }
        let rel = format!("Assets/Samples/{}/{}/{}", p.info.display_name, p.info.version, s.display_name);
        let dst = self.root.join(&rel);
        fn copy(src: &Path, dst: &Path) {
            let _ = fs::create_dir_all(dst);
            let Ok(rd) = fs::read_dir(src) else { return };
            for e in rd.flatten() {
                let from = e.path();
                let to = dst.join(e.file_name());
                if from.is_dir() {
                    copy(&from, &to);
                } else if from.extension().is_none_or(|x| x != "meta") {
                    let _ = fs::copy(&from, &to);
                }
            }
        }
        copy(&src, &dst);
        Some(rel)
    }

    pub fn read_changelog(&self, name: &str) -> String {
        self.find(name).and_then(|p| read_text_file(p.dir.join("CHANGELOG.md")).ok()).unwrap_or_default()
    }
}
