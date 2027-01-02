//! The asset database: project scan, `.meta` files and GUIDs, references, loading and caching of meshes,
//! textures and materials, prefab documents, packages and custom importers.
//!
//! Port of the C++ `AssetDatabase`. The C++ singleton becomes a value the engine owns; asset kinds that live
//! in later crates (models, animation, audio, shaders) plug in through [`SubAssetProvider`] and the generic
//! importer-settings / file-stamp helpers.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, mpsc};

use serde_json::Map;
use zengine_core::{FastMap, Guid, JobSystem, Json, ObjectId, base64, files, log_error, log_warn};

use crate::import::{self, TextureJob, file_stamp, source_stamp};
use crate::prefab::PrefabState;
use crate::primitives;
use crate::types::{AssetRecord, AssetType, Material, MemoryItem, Mesh, PackageItem, Texture, TextureImportSettings};
use zengine_math::Color;

/// Resolves `"<guid>#<sub>"` references of asset kinds this crate does not import itself (glTF models).
pub trait SubAssetProvider: Send {
    /// Whether `guid` is handled by this provider (e.g. it is a model).
    fn handles(&self, db: &AssetDatabase, guid: &str) -> bool;
    fn mesh(&mut self, db: &mut AssetDatabase, guid: &str, sub: &str) -> Option<Arc<Mesh>>;
    fn texture(&mut self, db: &mut AssetDatabase, guid: &str, sub: &str) -> Option<Arc<Texture>>;
    fn material(&mut self, db: &mut AssetDatabase, guid: &str, sub: &str) -> Option<Arc<Material>>;
    /// Drops cached imports of `guid`.
    fn invalidate(&mut self, guid: &str);
    fn invalidate_all(&mut self);
    /// The provider as `Any`, for [`AssetDatabase::with_provider_as`].
    fn as_any_mut(&mut self) -> &mut dyn std::any::Any;
    /// Clones cached sub-asset handles for a dedicated render-thread database mirror (backlog A-1).
    fn clone_for_render(&self) -> Option<Box<dyn SubAssetProvider>> {
        None
    }
    /// Up-to-date import cache file that can stand for this asset's source in player builds (`CacheOnlyAssets`).
    fn current_import_cache(&self, _db: &AssetDatabase, _rec: &AssetRecord) -> Option<PathBuf> {
        None
    }
}

/// Runs the ScriptedImporter for `path`, writing artifacts and manifest.json into `out_dir`.
pub type ImportFn = Box<dyn FnMut(&str, &str, &Path, &mut String) -> bool + Send>;
/// AssetPostprocessors: new/changed, deleted, moved assets and where they moved from. Returns assets whose import
/// settings were changed.
pub type ChangedFn = Box<dyn FnMut(&[String], &[String], &[String], &[String]) -> Vec<String> + Send>;

/// Editor hooks into the managed asset pipeline (FR-AST-08).
#[derive(Default)]
pub struct ImportHooks {
    pub import: Option<ImportFn>,
    pub changed: Option<ChangedFn>,
}

pub(crate) struct PrefabEntry {
    pub doc: Option<Arc<Json>>,
    pub stamp: u64,
    pub deps: Vec<String>,
}

pub const BUILTIN_MATERIALS: [&str; 7] = ["Default", "Checker", "Red", "Green", "Blue", "Yellow", "Unlit"];
pub const BUILTIN_TEXTURES: [&str; 3] = ["White", "Checker", "Soft"];

/// Project-relative file of a player build that lists the assets it ships as their import cache alone (textures,
/// OBJ meshes), without their source files: `{"assets": [{"guid": "...", "path": "Assets/..."}]}`. Their `.meta`
/// files stay, so import settings still read.
pub const CACHE_ONLY_ASSETS: &str = "Library/CacheOnlyAssets.json";

type TerrainLodKey = (ObjectId, u32, [u32; 4]);
type ImporterCache = FastMap<String, (u64, u64, Option<Json>)>;

/// Default RAM budget for decoded/compressed CPU textures kept in `AssetDatabase::texture_cache` (512 MiB).
pub const DEFAULT_TEXTURE_CACHE_BUDGET: usize = 512 * 1024 * 1024;
/// Default RAM budget for CPU meshes kept in `AssetDatabase::mesh_cache` (256 MiB).
pub const DEFAULT_MESH_CACHE_BUDGET: usize = 256 * 1024 * 1024;

enum BgResult {
    Texture { reference: String, path: String, tex: Option<Arc<Texture>>, error: String, epoch: u64 },
    Mesh { reference: String, mesh: Option<Arc<Mesh>>, epoch: u64 },
}

fn mesh_ram_bytes(m: &Mesh) -> usize {
    m.vertices.len() * std::mem::size_of::<crate::types::Vertex>()
        + m.indices.len() * 4
        + m.skin.len() * std::mem::size_of::<crate::types::SkinWeight>()
        + m.bind_poses.len() * 64
        + m.uv1.len() * 8
}

fn texture_ram_bytes(t: &Texture) -> usize {
    t.rgba.len() + t.mips.iter().map(Vec::len).sum::<usize>()
}

pub struct AssetDatabase {
    root: PathBuf,
    records: Vec<AssetRecord>,
    by_guid: FastMap<Guid, usize>,
    by_path: FastMap<String, usize>,
    version: u64,
    cache_generation: u64,
    /// Transient bindings and changes to the set of runtime mesh names.
    transient_version: u64,
    /// Replacing vertex data need not flush material, texture or canvas caches.
    mesh_revision: u64,
    mounts: Vec<(String, PathBuf)>,
    force_rescan: bool,
    /// GUIDs read from .meta files, by meta path; re-read only when the file's write time changes.
    meta_guids: HashMap<PathBuf, (u64, Guid)>,
    /// Parsed `.meta` `"importer"` objects cached by project-relative path: `(stamp_epoch, mtime, importer)`.
    importer_cache: Mutex<ImporterCache>,
    custom_importers: BTreeMap<String, i32>,
    hooks: ImportHooks,
    provider: Option<Box<dyn SubAssetProvider>>,

    mesh_cache: FastMap<String, Option<Arc<Mesh>>>,
    texture_cache: FastMap<String, Option<Arc<Texture>>>,
    material_cache: FastMap<String, Option<Arc<Material>>>,
    lru_clock: u64,
    mesh_lru: FastMap<String, (u64, usize)>,
    texture_lru: FastMap<String, (u64, usize)>,
    mesh_cache_bytes: usize,
    texture_cache_bytes: usize,
    mesh_cache_budget: usize,
    texture_cache_budget: usize,
    async_loading: bool,
    bg_epoch: u64,
    bg_tx: mpsc::Sender<BgResult>,
    bg_rx: mpsc::Receiver<BgResult>,
    bg_in_flight_textures: FastMap<String, u64>,
    bg_in_flight_meshes: FastMap<String, u64>,
    transient_materials: FastMap<String, Arc<Material>>,
    transient_textures: FastMap<String, Arc<Texture>>,
    transient_meshes: FastMap<String, (Arc<Mesh>, u64)>,
    /// Retired runtime uploads. Readers on the render thread or in a probe job may still own a snapshot.
    retired_meshes: Vec<Arc<Mesh>>,
    pub(crate) prefab_cache: HashMap<String, PrefabEntry>,
    pub(crate) resolved_prefab_cache: HashMap<String, PrefabEntry>,
    pub(crate) prefab: PrefabState,
    stamp_epoch: u64,
    file_stamps: HashMap<String, (u64, u64)>,
    ref_cache: HashMap<String, (u64, Vec<String>)>,
    /// ScriptableObject asset path -> (file stamp, class name).
    class_cache: HashMap<String, (u64, String)>,
    /// Terrain component id -> (revision, mesh) for picking and bounds.
    terrain_meshes: HashMap<ObjectId, (u32, Arc<Mesh>)>,
    /// Terrain geomipmap LOD cache: `(component, lod, neighbor_lods) -> (revision, mesh)`.
    terrain_lod_meshes: HashMap<TerrainLodKey, (u32, Arc<Mesh>)>,
    /// Assets a player build ships without their source files ([`CACHE_ONLY_ASSETS`]): scans add them.
    cache_only: Vec<AssetRecord>,
    /// Root mounted via `files::mount_pak` by this database (unmounted on drop or root change).
    mounted_pak: Option<PathBuf>,
}

impl Drop for AssetDatabase {
    fn drop(&mut self) {
        if let Some(root) = self.mounted_pak.take() {
            files::unmount_pak(&root);
        }
    }
}

impl Default for AssetDatabase {
    fn default() -> Self {
        Self::new()
    }
}

fn parse_json(text: &str) -> Option<Json> {
    serde_json::from_str(text).ok()
}

fn pretty(j: &Json) -> String {
    serde_json::to_string_pretty(j).unwrap_or_default() + "\n"
}

fn meta_path(p: &Path) -> PathBuf {
    let mut m = p.as_os_str().to_owned();
    m.push(".meta");
    PathBuf::from(m)
}

/// The records of a [`CACHE_ONLY_ASSETS`] file (none when there is no such file).
fn read_cache_only(file: &Path) -> Vec<AssetRecord> {
    let Some(j) = files::read_text_file(file).ok().and_then(|t| parse_json(&t)) else { return Vec::new() };
    let items = j.get("assets").and_then(Json::as_array).map(Vec::as_slice).unwrap_or_default();
    items
        .iter()
        .filter_map(|a| {
            let path = a.get("path").and_then(Json::as_str)?.to_owned();
            let guid = Guid::parse(a.get("guid").and_then(Json::as_str)?);
            let asset_type = AssetType::from_extension(&ext_lower(&path));
            (!guid.is_null()).then_some(AssetRecord { guid, path, asset_type, is_folder: false })
        })
        .collect()
}

fn ext_lower(path: &str) -> String {
    Path::new(path).extension().map(|e| format!(".{}", e.to_string_lossy().to_ascii_lowercase())).unwrap_or_default()
}

fn stem(path: &str) -> String {
    Path::new(path).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
}

/// "<guid>#<sub>" -> (guid, sub).
pub fn split_sub_ref(r: &str) -> Option<(&str, &str)> {
    r.split_once('#')
}

/// A material drawn with another shader ([`Material::with_shader`]): "<material>?shader=<.shader asset: GUID or
/// project path>".
const SHADER_VARIANT: &str = "?shader=";

/// Fixed GUIDs of the "Packages" root and the package folders (they have no .meta of their own).
fn folder_guid(key: &str) -> Guid {
    let (mut a, mut b) = (1469598103934665603u64, 0x9E37_79B9_7F4A_7C15u64);
    for c in key.bytes() {
        a = (a ^ c as u64).wrapping_mul(1099511628211);
        b = (b ^ c as u64).wrapping_mul(0x1_0000_01B3).wrapping_add(7);
    }
    Guid { hi: a, lo: b }
}

/// 32-digit lowercase GUIDs mentioned in a text ("<guid>" or "<guid>#sub").
fn collect_guids(text: &str, out: &mut Vec<String>) {
    let b = text.as_bytes();
    let hex = |c: u8| c.is_ascii_digit() || (b'a'..=b'f').contains(&c);
    let mut run = 0usize;
    for i in 0..=b.len() {
        if i < b.len() && hex(b[i]) {
            run += 1;
            continue;
        }
        if run == 32 && (i == run || !b[i - run - 1].is_ascii_alphanumeric()) {
            out.push(text[i - run..i].to_owned());
        }
        run = 0;
    }
}

/// Copies `src`'s .meta to `dst` with a fresh GUID (the copy keeps the import settings).
fn copy_meta_new_guid(src: &Path, dst: &Path) {
    let mut j = files::read_text_file(meta_path(src))
        .ok()
        .and_then(|t| parse_json(&t))
        .filter(Json::is_object)
        .unwrap_or(Json::Object(Map::new()));
    j["guid"] = Guid::generate().to_string().into();
    let _ = files::write_text_file(meta_path(dst), &pretty(&j));
}

fn new_meta(guid: Guid, folder: bool) -> String {
    let mut j = Map::new();
    j.insert("fileFormatVersion".into(), 1.into());
    j.insert("guid".into(), guid.to_string().into());
    if folder {
        j.insert("folderAsset".into(), true.into());
    }
    pretty(&Json::Object(j))
}

impl AssetDatabase {
    pub fn new() -> Self {
        let (bg_tx, bg_rx) = mpsc::channel();
        Self {
            root: PathBuf::new(),
            records: Vec::new(),
            by_guid: FastMap::default(),
            by_path: FastMap::default(),
            version: 0,
            cache_generation: 0,
            transient_version: 0,
            mesh_revision: 0,
            mounts: Vec::new(),
            force_rescan: false,
            meta_guids: HashMap::new(),
            importer_cache: Mutex::new(FastMap::default()),
            custom_importers: BTreeMap::new(),
            hooks: ImportHooks::default(),
            provider: None,
            mesh_cache: FastMap::default(),
            texture_cache: FastMap::default(),
            material_cache: FastMap::default(),
            lru_clock: 0,
            mesh_lru: FastMap::default(),
            texture_lru: FastMap::default(),
            mesh_cache_bytes: 0,
            texture_cache_bytes: 0,
            mesh_cache_budget: DEFAULT_MESH_CACHE_BUDGET,
            texture_cache_budget: DEFAULT_TEXTURE_CACHE_BUDGET,
            async_loading: false,
            bg_epoch: 0,
            bg_tx,
            bg_rx,
            bg_in_flight_textures: FastMap::default(),
            bg_in_flight_meshes: FastMap::default(),
            transient_materials: FastMap::default(),
            transient_textures: FastMap::default(),
            transient_meshes: FastMap::default(),
            retired_meshes: Vec::new(),
            prefab_cache: HashMap::new(),
            resolved_prefab_cache: HashMap::new(),
            prefab: PrefabState::default(),
            stamp_epoch: 0,
            file_stamps: HashMap::new(),
            ref_cache: HashMap::new(),
            class_cache: HashMap::new(),
            terrain_meshes: HashMap::new(),
            terrain_lod_meshes: HashMap::new(),
            cache_only: Vec::new(),
            mounted_pak: None,
        }
    }

    // ------------------------------------------------------------------ project and scan

    pub fn set_project_root(&mut self, root: &Path) {
        if let Some(prev) = self.mounted_pak.take() {
            files::unmount_pak(&prev);
        }
        self.root = root.to_path_buf();
        if !root.as_os_str().is_empty() {
            let pak = root.join("game.pak");
            if pak.is_file() && files::mount_pak(root, &pak).is_ok() {
                self.mounted_pak = Some(root.to_path_buf());
            }
        }
        self.mounts = if root.as_os_str().is_empty() { Vec::new() } else { files::read_package_mounts(root) };
        self.cache_only = read_cache_only(&root.join(CACHE_ONLY_ASSETS));
        self.records.clear();
        self.by_guid.clear();
        self.by_path.clear();
        self.invalidate_caches();
        self.version += 1;
    }

    pub fn project_root(&self) -> &Path {
        &self.root
    }
    pub fn assets_root(&self) -> PathBuf {
        self.root.join("Assets")
    }

    /// Package folders visible as `Packages/<name>/` (set by the package manager).
    pub fn set_package_mounts(&mut self, mounts: Vec<(String, PathBuf)>) {
        self.mounts = mounts;
        self.force_rescan = true;
    }
    pub fn package_mounts(&self) -> &[(String, PathBuf)] {
        &self.mounts
    }

    /// Package that owns a project-relative path (`"Packages/<name>/..."`), empty for Assets/.
    pub fn package_of(&self, p: &str) -> String {
        p.strip_prefix("Packages/").map(|rest| rest.split('/').next().unwrap_or("").to_owned()).unwrap_or_default()
    }

    pub fn absolute_path(&self, rel: &str) -> PathBuf {
        // Packages/<name>/... lives wherever the package was resolved to.
        if let Some(rest) = rel.strip_prefix("Packages/") {
            let (name, inner) = rest.split_once('/').map_or((rest, None), |(n, i)| (n, Some(i)));
            if let Some((_, dir)) = self.mounts.iter().find(|(n, _)| n == name) {
                return inner.map_or_else(|| dir.clone(), |i| dir.join(i));
            }
        }
        self.root.join(rel)
    }

    pub fn set_provider(&mut self, provider: Option<Box<dyn SubAssetProvider>>) {
        self.provider = provider;
    }

    fn with_provider<R>(&mut self, f: impl FnOnce(&mut dyn SubAssetProvider, &mut AssetDatabase) -> R) -> Option<R> {
        let mut p = self.provider.take()?;
        let r = f(p.as_mut(), self);
        if self.provider.is_none() {
            self.provider = Some(p);
        }
        Some(r)
    }

    /// Runs `f` with the installed provider when it is a `T` (the crate that owns the provider reaches its own
    /// caches this way). `None` when there is no provider or it is another type.
    pub fn with_provider_as<T: 'static, R>(&mut self, f: impl FnOnce(&mut T, &mut AssetDatabase) -> R) -> Option<R> {
        let mut p = self.provider.take()?;
        let r = p.as_any_mut().downcast_mut::<T>().map(|t| f(t, self));
        if self.provider.is_none() {
            self.provider = Some(p);
        }
        r
    }

    fn provider_handles(&self, guid: &str) -> bool {
        self.provider.as_ref().is_some_and(|p| p.handles(self, guid))
    }

    /// Records for everything below `dir`, whose project path is `rel` ("Assets/", "Packages/<name>/", ...).
    fn scan_directory(
        &mut self,
        dir: &Path,
        out: &mut Vec<AssetRecord>,
        rel: &str,
        pending: &mut Vec<(PathBuf, String)>,
        missing_metas: &mut Vec<(PathBuf, String)>,
        read_only: bool,
    ) {
        let Ok(entries) = files::read_dir(dir) else { return };
        // Write times of the .meta files come with the directory listing.
        let mut meta_times: HashMap<String, u64> = HashMap::new();
        for e in &entries {
            if e.name.ends_with(".meta") {
                meta_times.insert(e.name.clone(), e.mtime);
            }
        }
        for e in entries {
            let p = e.path;
            let fname = e.name;
            if fname.is_empty() || fname.starts_with('.') || fname.ends_with('~') {
                continue;
            }
            if p.extension().is_some_and(|x| x == "meta" || x == "tmp") {
                continue;
            }
            let is_dir = e.is_dir;
            let path = format!("{rel}{fname}");
            let mut asset_type = if is_dir { AssetType::Folder } else { AssetType::from_extension(&ext_lower(&fname)) };
            if asset_type == AssetType::Unknown && self.custom_importers.contains_key(&ext_lower(&fname)) {
                asset_type = AssetType::Custom;
            }

            let meta = meta_path(&p);
            let meta_name = format!("{fname}.meta");
            let mt = meta_times.get(&meta_name).copied();
            let mut guid = Guid::NULL;
            match (mt, self.meta_guids.get(&meta)) {
                (Some(t), Some(&(ct, g))) if ct == t => guid = g,
                _ => {
                    if let Some(g) = files::read_text_file(&meta)
                        .ok()
                        .and_then(|t| parse_json(&t))
                        .and_then(|j| j.get("guid").and_then(Json::as_str).map(Guid::parse))
                    {
                        guid = g;
                    }
                    if let (Some(t), false) = (mt, guid.is_null()) {
                        self.meta_guids.insert(meta.clone(), (t, guid));
                    }
                }
            }
            if guid.is_null() {
                guid = Guid::generate();
                if mt.is_none() {
                    missing_metas.push((meta.clone(), path.clone()));
                }
                if !read_only {
                    pending.push((meta, new_meta(guid, is_dir))); // written in parallel after the scan
                }
            }
            out.push(AssetRecord { guid, path: path.clone(), asset_type, is_folder: is_dir });
            if is_dir {
                self.scan_directory(&p, out, &format!("{path}/"), pending, missing_metas, read_only);
            }
        }
    }

    /// Scans Assets/ and the mounted packages, creating .meta files for new assets. True if anything changed.
    pub fn refresh(&mut self) -> bool {
        self.refresh_tracking_metas(true).0
    }

    /// Like [`refresh`](Self::refresh), returning `(changed, missing_metas)` where `missing_metas` lists
    /// `(meta_file_path, project_rel_path)` for assets that had no `.meta` file on disk before this scan.
    /// When `write_missing` is `false`, no new `.meta` files are written to disk (true read-only scan).
    pub fn refresh_tracking_metas(&mut self, write_missing: bool) -> (bool, Vec<(PathBuf, String)>) {
        self.new_stamp_epoch();
        if self.root.as_os_str().is_empty() {
            return (false, Vec::new());
        }
        let read_only = !write_missing || files::has_pak(&self.root);
        let assets = self.assets_root();
        if !read_only {
            let _ = std::fs::create_dir_all(&assets);
        }
        let mut fresh = Vec::new();
        let mut missing_metas = Vec::new();
        {
            let meta = meta_path(&assets);
            let meta_exists = meta.exists();
            let mut guid = files::read_text_file(&meta)
                .ok()
                .and_then(|t| parse_json(&t))
                .and_then(|j| j.get("guid").and_then(Json::as_str).map(Guid::parse))
                .unwrap_or(Guid::NULL);
            if guid.is_null() {
                guid = Guid::generate();
                if !meta_exists {
                    missing_metas.push((meta.clone(), "Assets".into()));
                }
                if !read_only {
                    let _ = files::write_text_file(&meta, &new_meta(guid, true));
                }
            }
            fresh.push(AssetRecord { guid, path: "Assets".into(), asset_type: AssetType::Folder, is_folder: true });
        }
        let mut pending = Vec::new();
        self.scan_directory(&assets, &mut fresh, "Assets/", &mut pending, &mut missing_metas, read_only);
        if !self.mounts.is_empty() {
            fresh.push(AssetRecord {
                guid: folder_guid("Packages"),
                path: "Packages".into(),
                asset_type: AssetType::Folder,
                is_folder: true,
            });
            for (name, dir) in self.mounts.clone() {
                let path = format!("Packages/{name}");
                fresh.push(AssetRecord {
                    guid: folder_guid(&path),
                    path: path.clone(),
                    asset_type: AssetType::Folder,
                    is_folder: true,
                });
                self.scan_directory(&dir, &mut fresh, &format!("{path}/"), &mut pending, &mut missing_metas, read_only);
            }
        }
        if !self.cache_only.is_empty() {
            let found: HashSet<&str> = fresh.iter().map(|r| r.path.as_str()).collect();
            let missing: Vec<AssetRecord> =
                self.cache_only.iter().filter(|r| !found.contains(r.path.as_str())).cloned().collect();
            fresh.extend(missing);
        }
        // New .meta files (a first import writes thousands): on the worker threads, written in place.
        if !pending.is_empty() {
            JobSystem::get().parallel_for(pending.len(), |i| {
                let _ = std::fs::write(&pending[i].0, &pending[i].1);
            });
        }

        let forced = self.force_rescan;
        let mut changed = forced || fresh.len() != self.records.len();
        self.force_rescan = false;
        if !changed {
            changed = fresh
                .iter()
                .zip(&self.records)
                .any(|(a, b)| a.path != b.path || a.guid != b.guid || a.asset_type != b.asset_type);
        }
        if !changed {
            let reimported = self.update_custom_imports();
            if !reimported.is_empty() {
                self.run_changed_hook(&reimported, &[], &[], &[]);
            }
            return (!reimported.is_empty(), missing_metas);
        }

        // Lists for the asset postprocessors: new, deleted and moved (same GUID, other path) assets.
        let (mut imported, mut deleted, mut moved, mut moved_from) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
        let mut invalidated_assets: Vec<(Guid, String, Option<String>, AssetType)> = Vec::new();
        let initial = self.records.is_empty();
        {
            let before: FastMap<Guid, (&str, AssetType)> = self
                .records
                .iter()
                .filter(|r| !r.is_folder)
                .map(|r| (r.guid, (r.path.as_str(), r.asset_type)))
                .collect();
            let mut now = HashSet::new();
            for r in fresh.iter().filter(|r| !r.is_folder) {
                now.insert(r.guid);
                match before.get(&r.guid) {
                    None => imported.push(r.path.clone()),
                    Some(&(old, old_ty)) if old != r.path => {
                        moved.push(r.path.clone());
                        moved_from.push(old.to_owned());
                        invalidated_assets.push((r.guid, old.to_owned(), Some(r.path.clone()), old_ty));
                    }
                    Some(&(old, old_ty)) if old_ty != r.asset_type => {
                        invalidated_assets.push((r.guid, old.to_owned(), None, old_ty));
                    }
                    _ => {}
                }
            }
            for (&g, &(p, ty)) in &before {
                if !now.contains(&g) {
                    deleted.push(p.to_owned());
                    invalidated_assets.push((g, p.to_owned(), None, ty));
                }
            }
        }

        self.records = fresh;
        self.by_guid.clear();
        self.by_path.clear();
        for (i, r) in self.records.iter().enumerate() {
            if let Some(&prev) = self.by_guid.get(&r.guid) {
                log_error!("Duplicate asset GUID: {} and {}", self.records[prev].path, r.path);
            }
            self.by_guid.insert(r.guid, i);
            self.by_path.insert(r.path.clone(), i);
        }
        if initial || forced {
            self.invalidate_caches();
        } else {
            // Targeted invalidation: keep unrelated cached meshes, textures, materials, prefabs, terrains and models warm.
            let mut shader_or_mat_changed = false;
            let mut prefab_changed = false;
            for (guid, old_path, new_path, ty) in &invalidated_assets {
                let g = guid.to_string();
                self.invalidate_asset_entries(&g, Some(old_path));
                if let Some(np) = new_path {
                    self.invalidate_path_entries(np);
                }
                if matches!(ty, AssetType::Material | AssetType::Shader) {
                    shader_or_mat_changed = true;
                }
                if *ty == AssetType::Prefab {
                    prefab_changed = true;
                }
            }
            let mut dropped_negative = false;
            if !imported.is_empty() {
                for p in &imported {
                    self.invalidate_path_entries(p);
                }
                // Drop negative (`None`) cache entries so newly imported assets resolve on next lookup.
                let (m0, t0, mat0) = (self.mesh_cache.len(), self.texture_cache.len(), self.material_cache.len());
                self.mesh_cache.retain(|_, v| v.is_some());
                self.texture_cache.retain(|_, v| v.is_some());
                self.material_cache.retain(|_, v| v.is_some());
                dropped_negative =
                    self.mesh_cache.len() != m0 || self.texture_cache.len() != t0 || self.material_cache.len() != mat0;
            }
            if shader_or_mat_changed {
                self.drop_shader_variants();
            }
            if prefab_changed {
                self.resolved_prefab_cache.clear();
            }
            if !invalidated_assets.is_empty() || dropped_negative {
                self.cache_generation += 1;
            }
        }
        self.version += 1;
        for p in self.update_custom_imports() {
            if !imported.contains(&p) {
                imported.push(p);
            }
        }
        if !initial && (!imported.is_empty() || !deleted.is_empty() || !moved.is_empty()) {
            self.run_changed_hook(&imported, &deleted, &moved, &moved_from);
        }
        (true, missing_metas)
    }

    fn run_changed_hook(&mut self, imported: &[String], deleted: &[String], moved: &[String], moved_from: &[String]) {
        let Some(mut hook) = self.hooks.changed.take() else { return };
        let changed = hook(imported, deleted, moved, moved_from);
        if self.hooks.changed.is_none() {
            self.hooks.changed = Some(hook);
        }
        for p in changed {
            if let Some(g) = self.find_by_path(&p).map(|r| r.guid.to_string()) {
                self.invalidate_asset(&g);
            }
        }
    }

    pub fn find_by_guid(&self, g: Guid) -> Option<&AssetRecord> {
        self.by_guid.get(&g).map(|&i| &self.records[i])
    }
    pub fn find_by_path(&self, p: &str) -> Option<&AssetRecord> {
        self.by_path.get(p).map(|&i| &self.records[i])
    }
    pub fn all(&self) -> &[AssetRecord] {
        &self.records
    }
    pub fn version(&self) -> u64 {
        self.version
    }
    /// Bumped whenever a cached mesh, texture or material may be replaced: holders of resolved assets look them
    /// up again.
    pub fn cache_generation(&self) -> u64 {
        self.cache_generation
    }
    /// Changes whenever [`AssetDatabase::load_mesh`] or [`AssetDatabase::load_material`] could return something
    /// different for the same reference (cache invalidation, reimport, database changes, transient materials):
    /// callers that keep resolved handles across frames compare it to know when to look them up again.
    pub fn resolve_epoch(&self) -> u64 {
        self.binding_epoch().wrapping_add(self.mesh_revision)
    }

    /// Asset bindings, excluding geometry updates to already registered runtime meshes.
    pub fn binding_epoch(&self) -> u64 {
        self.cache_generation.wrapping_add(self.version).wrapping_add(self.transient_version)
    }

    /// Current runtime geometry revision and the last replacement of a particular mesh.
    pub fn mesh_revision(&self) -> u64 {
        self.mesh_revision
    }

    pub fn transient_mesh_revision(&self, name: &str) -> Option<u64> {
        self.transient_meshes.get(name).map(|(_, revision)| *revision)
    }

    /// Reference string (`"<guid>"`) of a project path; empty when unknown.
    pub fn ref_from_path(&self, p: &str) -> String {
        self.find_by_path(p).map(|r| r.guid.to_string()).unwrap_or_default()
    }
    /// Project path of a reference; empty for builtin and unknown references.
    pub fn path_from_ref(&self, r: &str) -> String {
        if r.is_empty() || r.starts_with("builtin:") {
            return String::new();
        }
        self.find_by_guid(Guid::parse(r)).map(|x| x.path.clone()).unwrap_or_default()
    }

    // ------------------------------------------------------------------ caches, LRU, background loading and stamps

    /// Enables or disables non-blocking background decoding/BC compression/OBJ parsing on `load_texture` and
    /// `load_mesh` misses. Disabled by default so synchronous callers and tests load deterministically.
    pub fn set_async_loading(&mut self, enabled: bool) {
        self.async_loading = enabled;
    }

    pub fn async_loading(&self) -> bool {
        self.async_loading
    }

    /// Sets the CPU RAM budget in bytes for cached textures (default [`DEFAULT_TEXTURE_CACHE_BUDGET`]).
    pub fn set_texture_cache_budget(&mut self, bytes: usize) {
        self.texture_cache_budget = bytes;
        if self.texture_cache_bytes > self.texture_cache_budget {
            self.evict_texture_cache("");
        }
    }

    /// Sets the CPU RAM budget in bytes for cached meshes (default [`DEFAULT_MESH_CACHE_BUDGET`]).
    pub fn set_mesh_cache_budget(&mut self, bytes: usize) {
        self.mesh_cache_budget = bytes;
        if self.mesh_cache_bytes > self.mesh_cache_budget {
            self.evict_mesh_cache("");
        }
    }

    pub fn texture_cache_bytes(&self) -> usize {
        self.texture_cache_bytes
    }

    pub fn mesh_cache_bytes(&self) -> usize {
        self.mesh_cache_bytes
    }

    pub fn has_pending_background_loads(&self) -> bool {
        !self.bg_in_flight_textures.is_empty() || !self.bg_in_flight_meshes.is_empty()
    }

    fn insert_mesh_cache(&mut self, key: String, mesh: Option<Arc<Mesh>>, protect_key: Option<&str>) {
        if let Some((_, old_bytes)) = self.mesh_lru.remove(&key) {
            self.mesh_cache_bytes = self.mesh_cache_bytes.saturating_sub(old_bytes);
        }
        let bytes = mesh.as_deref().map_or(0, mesh_ram_bytes);
        self.lru_clock = self.lru_clock.wrapping_add(1);
        let tick = self.lru_clock;
        self.mesh_cache.insert(key.clone(), mesh);
        if bytes > 0 {
            self.mesh_lru.insert(key.clone(), (tick, bytes));
            self.mesh_cache_bytes = self.mesh_cache_bytes.saturating_add(bytes);
            if self.mesh_cache_bytes > self.mesh_cache_budget {
                let keep = protect_key.unwrap_or(&key).to_owned();
                self.evict_mesh_cache(&keep);
            }
        }
    }

    fn insert_texture_cache(
        &mut self,
        key: String,
        tex: Option<Arc<Texture>>,
        is_alias: bool,
        protect_key: Option<&str>,
    ) {
        if let Some((_, old_bytes)) = self.texture_lru.remove(&key) {
            self.texture_cache_bytes = self.texture_cache_bytes.saturating_sub(old_bytes);
        }
        let bytes = if is_alias { 0 } else { tex.as_deref().map_or(0, texture_ram_bytes) };
        self.lru_clock = self.lru_clock.wrapping_add(1);
        let tick = self.lru_clock;
        self.texture_cache.insert(key.clone(), tex);
        if bytes > 0 {
            self.texture_lru.insert(key.clone(), (tick, bytes));
            self.texture_cache_bytes = self.texture_cache_bytes.saturating_add(bytes);
            if self.texture_cache_bytes > self.texture_cache_budget {
                let keep = protect_key.unwrap_or(&key).to_owned();
                self.evict_texture_cache(&keep);
            }
        }
    }

    fn remove_mesh_cache_key(&mut self, key: &str) {
        self.mesh_cache.remove(key);
        if let Some((_, b)) = self.mesh_lru.remove(key) {
            self.mesh_cache_bytes = self.mesh_cache_bytes.saturating_sub(b);
        }
    }

    fn remove_texture_cache_prefix(&mut self, guid: &str, path: Option<&str>) {
        let g_prefix = format!("{guid}#");
        let p_prefix = path.map(|p| format!("{p}#"));
        let drop_key = |k: &String| {
            k == guid
                || k.starts_with(&g_prefix)
                || path.is_some_and(|p| k == p)
                || p_prefix.as_deref().is_some_and(|pp| k.starts_with(pp))
        };
        self.texture_cache.retain(|k, _| !drop_key(k));
        self.texture_lru.retain(|k, (_, b)| {
            if drop_key(k) {
                self.texture_cache_bytes = self.texture_cache_bytes.saturating_sub(*b);
                false
            } else {
                true
            }
        });
        self.bg_in_flight_textures.retain(|k, _| !drop_key(k));
    }

    fn remove_mesh_cache_prefix(&mut self, guid: &str, path: Option<&str>) {
        let g_prefix = format!("{guid}#");
        let p_prefix = path.map(|p| format!("{p}#"));
        let drop_key = |k: &String| {
            k == guid
                || k.starts_with(&g_prefix)
                || path.is_some_and(|p| k == p)
                || p_prefix.as_deref().is_some_and(|pp| k.starts_with(pp))
        };
        self.mesh_cache.retain(|k, _| !drop_key(k));
        self.mesh_lru.retain(|k, (_, b)| {
            if drop_key(k) {
                self.mesh_cache_bytes = self.mesh_cache_bytes.saturating_sub(*b);
                false
            } else {
                true
            }
        });
        self.bg_in_flight_meshes.retain(|k, _| !drop_key(k));
    }

    fn evict_texture_cache(&mut self, keep_key: &str) {
        if self.texture_cache_bytes <= self.texture_cache_budget {
            return;
        }
        let mut candidates: Vec<(String, bool, u64, usize)> = self
            .texture_lru
            .iter()
            .filter(|(k, (_, b))| *b > 0 && k.as_str() != keep_key)
            .map(|(k, &(tick, b))| {
                let unreferenced =
                    self.texture_cache.get(k).and_then(|v| v.as_ref()).is_none_or(|arc| Arc::strong_count(arc) == 1);
                (k.clone(), unreferenced, tick, b)
            })
            .collect();
        // Evict unreferenced entries first (oldest first), then oldest overall if still above budget.
        candidates.sort_by_key(|&(_, unref, tick, _)| (!unref, tick));
        let mut evicted_any = false;
        for (k, _, _, _) in candidates {
            if self.texture_cache_bytes <= self.texture_cache_budget {
                break;
            }
            self.remove_texture_cache_prefix(&k, None);
            evicted_any = true;
        }
        if evicted_any {
            self.cache_generation += 1;
        }
    }

    fn evict_mesh_cache(&mut self, keep_key: &str) {
        if self.mesh_cache_bytes <= self.mesh_cache_budget {
            return;
        }
        let mut candidates: Vec<(String, bool, u64, usize)> = self
            .mesh_lru
            .iter()
            .filter(|(k, (_, b))| *b > 0 && k.as_str() != keep_key)
            .map(|(k, &(tick, b))| {
                let unreferenced =
                    self.mesh_cache.get(k).and_then(|v| v.as_ref()).is_none_or(|arc| Arc::strong_count(arc) == 1);
                (k.clone(), unreferenced, tick, b)
            })
            .collect();
        candidates.sort_by_key(|&(_, unref, tick, _)| (!unref, tick));
        let mut evicted_any = false;
        for (k, _, _, _) in candidates {
            if self.mesh_cache_bytes <= self.mesh_cache_budget {
                break;
            }
            self.remove_mesh_cache_prefix(&k, None);
            evicted_any = true;
        }
        if evicted_any {
            self.cache_generation += 1;
        }
    }

    fn apply_bg_result(&mut self, res: BgResult) -> bool {
        match res {
            BgResult::Texture { reference, path, tex, error, epoch } => {
                let expected = self.bg_in_flight_textures.get(&reference).copied();
                if expected == Some(epoch) {
                    self.bg_in_flight_textures.remove(&reference);
                } else {
                    return false;
                }
                if epoch != self.bg_epoch {
                    return false;
                }
                if tex.is_none() && !error.is_empty() {
                    log_error!("Failed to decode texture '{path}': {error}");
                }
                self.insert_texture_cache(reference, tex, false, None);
                self.cache_generation += 1;
                true
            }
            BgResult::Mesh { reference, mesh, epoch } => {
                let expected = self.bg_in_flight_meshes.get(&reference).copied();
                if expected == Some(epoch) {
                    self.bg_in_flight_meshes.remove(&reference);
                } else {
                    return false;
                }
                if epoch != self.bg_epoch {
                    return false;
                }
                self.insert_mesh_cache(reference, mesh, None);
                self.cache_generation += 1;
                true
            }
        }
    }

    /// Returns a texture already resident in RAM cache without performing synchronous disk I/O or decoding.
    pub fn cached_texture(&self, r: &str) -> Option<Arc<Texture>> {
        if r.is_empty() {
            return None;
        }
        if let Some(t) = self.transient_textures.get(r) {
            return Some(Arc::clone(t));
        }
        if let Some(entry) = self.texture_cache.get(r) {
            return entry.clone();
        }
        let base = split_sub_ref(r).map_or(r, |(g, _)| g);
        if let Some(t) = self.transient_textures.get(base) {
            return Some(Arc::clone(t));
        }
        if let Some(entry) = self.texture_cache.get(base) {
            return entry.clone();
        }
        None
    }

    /// Harvests completed background texture/mesh loads into the RAM caches without blocking.
    /// Returns the number of newly loaded assets.
    pub fn poll_background_loads(&mut self) -> usize {
        if self.bg_in_flight_textures.is_empty() && self.bg_in_flight_meshes.is_empty() {
            return 0;
        }
        let mut count = 0usize;
        while let Ok(res) = self.bg_rx.try_recv() {
            if self.apply_bg_result(res) {
                count += 1;
            }
        }
        count
    }

    /// Blocks until all in-flight background texture/mesh loads have completed and been inserted into the caches.
    pub fn wait_background_loads(&mut self) {
        while !self.bg_in_flight_textures.is_empty() || !self.bg_in_flight_meshes.is_empty() {
            match self.bg_rx.recv() {
                Ok(res) => {
                    self.apply_bg_result(res);
                }
                Err(_) => break,
            }
        }
    }

    fn wait_for_bg_texture(&mut self, key: &str) {
        while self.bg_in_flight_textures.contains_key(key) {
            match self.bg_rx.recv() {
                Ok(res) => {
                    self.apply_bg_result(res);
                }
                Err(_) => break,
            }
        }
    }

    fn wait_for_bg_mesh(&mut self, key: &str) {
        while self.bg_in_flight_meshes.contains_key(key) {
            match self.bg_rx.recv() {
                Ok(res) => {
                    self.apply_bg_result(res);
                }
                Err(_) => break,
            }
        }
    }

    /// Queues a plain texture asset for background decoding/BC compression on a worker thread.
    /// Returns `true` if the texture is already available in cache, `false` if queued or invalid.
    pub fn request_texture(&mut self, r: &str) -> bool {
        if !self.bg_in_flight_textures.is_empty() {
            self.poll_background_loads();
        }
        if r.is_empty() {
            return false;
        }
        if self.transient_textures.contains_key(r) || self.texture_cache.contains_key(r) {
            return true;
        }
        let base = if let Some((guid, _)) = split_sub_ref(r) {
            if self.is_texture_base(guid) {
                guid
            } else {
                return false;
            }
        } else {
            r
        };
        if self.transient_textures.contains_key(base)
            || self.texture_cache.contains_key(base)
            || base.starts_with("builtin:")
        {
            return true;
        }
        if self.bg_in_flight_textures.contains_key(base) {
            return false;
        }
        let Some(mut job) = self.make_texture_job(base) else { return false };
        let path = self.path_from_ref(base);
        let epoch = self.bg_epoch;
        let tx = self.bg_tx.clone();
        self.bg_in_flight_textures.insert(base.to_owned(), epoch);
        JobSystem::get().submit(move || {
            import::run_texture_job(&mut job);
            let tex = job.tex.map(|t| Arc::new(Self::attach_sprite_meta_from_json(job.importer_json.as_ref(), t)));
            let _ = tx.send(BgResult::Texture { reference: job.reference, path, tex, error: job.error, epoch });
        });
        false
    }

    /// Queues a plain OBJ mesh asset for background cache read / parsing on a worker thread.
    /// Returns `true` if the mesh is already available in cache, `false` if queued or invalid.
    pub fn request_mesh(&mut self, r: &str) -> bool {
        if !self.bg_in_flight_meshes.is_empty() {
            self.poll_background_loads();
        }
        if r.is_empty() {
            return false;
        }
        if self.transient_meshes.contains_key(r) || self.mesh_cache.contains_key(r) {
            return true;
        }
        if r.starts_with("builtin:") || split_sub_ref(r).is_some() || self.resolve_provider_guid(r).is_some() {
            return false;
        }
        if self.bg_in_flight_meshes.contains_key(r) {
            return false;
        }
        let path = self.path_from_ref(r);
        if path.is_empty() {
            return false;
        }
        let file = self.absolute_path(&path);
        let cache = self.find_by_path(&path).map(|rec| self.imported_dir(&rec.guid.to_string()).join("mesh.pmesh"));
        let name = stem(&path);
        let reference = r.to_owned();
        let epoch = self.bg_epoch;
        let tx = self.bg_tx.clone();
        self.bg_in_flight_meshes.insert(reference.clone(), epoch);
        JobSystem::get().submit(move || {
            let mesh = load_obj_file(&file, cache.as_deref(), &name, &path).map(Arc::new);
            let _ = tx.send(BgResult::Mesh { reference, mesh, epoch });
        });
        false
    }

    pub fn invalidate_caches(&mut self) {
        self.cache_generation += 1;
        self.bg_epoch = self.bg_epoch.wrapping_add(1);
        self.bg_in_flight_textures.clear();
        self.bg_in_flight_meshes.clear();
        self.mesh_cache.clear();
        self.texture_cache.clear();
        self.material_cache.clear();
        self.mesh_lru.clear();
        self.texture_lru.clear();
        self.mesh_cache_bytes = 0;
        self.texture_cache_bytes = 0;
        self.prefab_cache.clear();
        self.resolved_prefab_cache.clear();
        self.terrain_meshes.clear();
        self.terrain_lod_meshes.clear();
        self.importer_cache.lock().unwrap_or_else(|e| e.into_inner()).clear();
        if let Some(p) = self.provider.as_mut() {
            p.invalidate_all();
        }
    }

    fn invalidate_path_entries(&mut self, path: &str) {
        if path.is_empty() {
            return;
        }
        self.importer_cache.lock().unwrap_or_else(|e| e.into_inner()).remove(path);
        self.ref_cache.remove(path);
        self.class_cache.remove(path);
    }

    fn invalidate_asset_entries(&mut self, guid: &str, path: Option<&str>) {
        let prefix = format!("{guid}#");
        let keep = |k: &String| k != guid && !k.starts_with(&prefix) && path.is_none_or(|p| k != p);
        self.remove_mesh_cache_prefix(guid, path);
        self.remove_texture_cache_prefix(guid, path);
        self.material_cache.retain(|k, _| keep(k));
        self.prefab_cache.remove(guid);
        if let Some(p) = path {
            self.invalidate_path_entries(p);
        }
        if let Some(p) = self.provider.as_mut() {
            p.invalidate(guid);
        }
    }

    /// Current CPU RAM bytes held in `(mesh_cache, texture_cache)`.
    pub fn cache_ram_bytes(&self) -> (usize, usize) {
        (self.mesh_cache_bytes, self.texture_cache_bytes)
    }

    /// Evicts cached CPU meshes, textures, materials, prefabs and sub-assets belonging to `paths` (project-relative
    /// paths such as `"Assets/Levels/L1/Rock.obj"` or GUID strings). Returns the number of paths that had entries
    /// invalidated.
    pub fn evict_asset_paths(&mut self, paths: &[String]) -> usize {
        if paths.is_empty() {
            return 0;
        }
        let mut evicted = 0usize;
        for raw in paths {
            let norm = raw.replace('\\', "/");
            let norm = norm.trim_start_matches('/');
            if norm.is_empty() {
                continue;
            }
            let guid = self.find_by_path(norm).map(|r| r.guid.to_string());
            let before =
                (self.mesh_cache.len(), self.texture_cache.len(), self.material_cache.len(), self.prefab_cache.len());
            if let Some(g) = guid.as_deref() {
                self.invalidate_asset_entries(g, Some(norm));
            } else {
                self.invalidate_asset_entries(norm, Some(norm));
            }
            self.prefab_cache.remove(norm);
            let after =
                (self.mesh_cache.len(), self.texture_cache.len(), self.material_cache.len(), self.prefab_cache.len());
            if after != before || guid.is_some() {
                evicted += 1;
            }
        }
        if evicted > 0 {
            self.drop_shader_variants();
            self.resolved_prefab_cache.clear();
            self.cache_generation += 1;
        }
        evicted
    }

    /// Drops every cached import of an asset and its sub-assets (`"<guid>#..."`).
    pub fn invalidate_asset(&mut self, guid: &str) {
        let path = self.path_from_ref(guid);
        self.invalidate_asset_entries(guid, (!path.is_empty()).then_some(path.as_str()));
        self.drop_shader_variants();
        self.cache_generation += 1;
        self.version += 1;
    }

    /// Last write time of an asset file (0 if unknown).
    pub fn asset_file_stamp(&self, r: &str) -> u64 {
        let path = self.path_from_ref(r);
        if path.is_empty() { 0 } else { file_stamp(&self.absolute_path(&path)) }
    }

    /// [`AssetDatabase::asset_file_stamp`], checked once per stamp epoch.
    pub fn cached_file_stamp(&mut self, r: &str) -> u64 {
        let epoch = self.stamp_epoch;
        if let Some(&(e, s)) = self.file_stamps.get(r)
            && e == epoch
        {
            return s;
        }
        let s = self.asset_file_stamp(r);
        self.file_stamps.insert(r.to_owned(), (epoch, s));
        s
    }

    /// Starts a new stamp epoch (every rendered view, every refresh).
    pub fn new_stamp_epoch(&mut self) {
        self.stamp_epoch += 1;
    }
    pub fn stamp_epoch(&self) -> u64 {
        self.stamp_epoch
    }

    /// In-memory materials (editor previews), looked up before files; `None` removes one.
    pub fn register_transient_material(&mut self, r: &str, m: Option<Arc<Material>>) {
        match m {
            Some(m) => self.transient_materials.insert(r.to_owned(), m),
            None => self.transient_materials.remove(r),
        };
        self.drop_shader_variants();
        self.transient_version += 1;
    }

    /// Forgets the materials with other shaders: the ones they are made of may have changed.
    fn drop_shader_variants(&mut self) {
        self.material_cache.retain(|k, _| !k.contains(SHADER_VARIANT));
    }

    /// In-memory textures (render textures made by scripts), looked up before files; `None` removes one.
    pub fn register_transient_texture(&mut self, r: &str, t: Option<Arc<Texture>>) {
        match t {
            Some(t) => {
                if self.transient_textures.get(r).is_some_and(|old| Arc::ptr_eq(old, &t)) {
                    return;
                }
                self.transient_textures.insert(r.to_owned(), t);
            }
            None if self.transient_textures.remove(r).is_none() => return,
            None => {}
        }
        self.remove_texture_cache_prefix(r, None);
        self.transient_version += 1;
    }

    /// Forgets every in-memory texture (the end of play mode).
    pub fn clear_transient_textures(&mut self) {
        if !self.transient_textures.is_empty() {
            for name in std::mem::take(&mut self.transient_textures).keys() {
                self.remove_texture_cache_prefix(name, None);
            }
            self.transient_version += 1;
        }
    }

    /// Get empty vertex and index storage for a procedural mesh. Unwrapping drops the old Arc identity
    /// so GPU caches keyed by weak references cannot confuse the two versions.
    pub fn runtime_mesh_storage(&mut self, vertex_count: usize, index_count: usize) -> Mesh {
        let best =
            self.retired_meshes.iter().enumerate().filter(|(_, m)| Arc::strong_count(m) == 1).min_by_key(|(_, m)| {
                let v = m.vertices.capacity();
                let i = m.indices.capacity();
                (v < vertex_count || i < index_count, v.abs_diff(vertex_count) * 8 + i.abs_diff(index_count))
            });
        if let Some((index, _)) = best
            && let Ok(mut mesh) = Arc::try_unwrap(self.retired_meshes.swap_remove(index))
        {
            mesh.name.clear();
            mesh.vertices.clear();
            mesh.indices.clear();
            mesh.uv1.clear();
            mesh.bounds = Default::default();
            return mesh;
        }
        Mesh::default()
    }

    /// In-memory meshes built at runtime from C# (`ZEngine.Mesh.UploadMeshData`), looked up before files;
    /// `None` removes one.
    pub fn register_transient_mesh(&mut self, r: &str, m: Option<Arc<Mesh>>) {
        match m {
            Some(m) => {
                if let Some((old, revision)) = self.transient_meshes.get_mut(r) {
                    if !Arc::ptr_eq(old, &m) {
                        self.mesh_revision += 1;
                        let retired = std::mem::replace(old, m);
                        *revision = self.mesh_revision;
                        // Limit retained payloads to 8 x 512 KiB. Only simple procedural meshes
                        // can donate their buffers. Imported or skinned meshes may own other streams.
                        if r.starts_with("mesh:")
                            && retired.sub_meshes.capacity() == 0
                            && retired.skin.capacity() == 0
                            && retired.bind_poses.capacity() == 0
                            && retired.extra_uvs.is_empty()
                            && retired.blend_shapes.capacity() == 0
                            && retired.tangents.capacity() == 0
                            && retired.material_uv_set.is_none()
                            && retired.vertices.capacity() * size_of::<crate::Vertex>()
                                + retired.indices.capacity() * size_of::<u32>()
                                + retired.uv1.capacity() * size_of::<zengine_math::Vec2>()
                                + retired.name.capacity()
                                <= 512 * 1024
                        {
                            if self.retired_meshes.len() == 8 {
                                self.retired_meshes.remove(0);
                            }
                            self.retired_meshes.push(retired);
                        }
                    }
                    return;
                }
                self.transient_meshes.insert(r.to_owned(), (m, self.mesh_revision));
            }
            None if self.transient_meshes.remove(r).is_none() => return,
            None if self.transient_meshes.is_empty() => self.retired_meshes.clear(),
            None => {}
        }
        self.remove_mesh_cache_key(r);
        self.transient_version += 1;
    }

    /// Forgets every in-memory runtime mesh (the end of play mode).
    pub fn clear_transient_meshes(&mut self) {
        self.retired_meshes.clear();
        if !self.transient_meshes.is_empty() {
            let keys: Vec<String> = self.transient_meshes.keys().cloned().collect();
            for k in &keys {
                self.remove_mesh_cache_key(k);
            }
            self.transient_meshes.clear();
            self.transient_version += 1;
        }
    }

    // ------------------------------------------------------------------ meshes

    fn resolve_provider_guid(&self, r: &str) -> Option<String> {
        if self.provider_handles(r) {
            return Some(r.to_owned());
        }
        let g = self.ref_from_path(r);
        (!g.is_empty() && self.provider_handles(&g)).then_some(g)
    }

    pub fn load_mesh(&mut self, r: &str) -> Option<Arc<Mesh>> {
        if r.is_empty() {
            return None;
        }
        if !self.bg_in_flight_meshes.is_empty() {
            self.poll_background_loads();
        }
        if let Some((m, _)) = self.transient_meshes.get(r) {
            return Some(m.clone());
        }
        if let Some(m) = self.mesh_cache.get(r) {
            let out = m.clone();
            if let Some(entry) = self.mesh_lru.get_mut(r) {
                self.lru_clock = self.lru_clock.wrapping_add(1);
                entry.0 = self.lru_clock;
            }
            return out;
        }
        let mesh = if let Some((guid, sub)) = split_sub_ref(r) {
            if self.provider_handles(guid) {
                self.with_provider(|p, db| p.mesh(db, guid, sub)).flatten()
            } else {
                self.load_imported_mesh(guid, sub).map(Arc::new)
            }
        } else if let Some(name) = r.strip_prefix("builtin:") {
            primitives::create_builtin_mesh(name).map(Arc::new)
        } else if let Some(guid) = self.resolve_provider_guid(r) {
            self.with_provider(|p, db| p.mesh(db, &guid, "")).flatten()
        } else {
            if self.bg_in_flight_meshes.contains_key(r) {
                if self.async_loading {
                    return None;
                }
                self.wait_for_bg_mesh(r);
                return self.mesh_cache.get(r).and_then(|v| v.clone());
            }
            if self.async_loading {
                self.request_mesh(r);
                if JobSystem::get().worker_count() == 0 {
                    self.poll_background_loads();
                    return self.mesh_cache.get(r).and_then(|v| v.clone());
                }
                return None;
            }
            self.load_obj(r).map(Arc::new)
        };
        self.insert_mesh_cache(r.to_owned(), mesh.clone(), None);
        mesh
    }

    /// Imports a batch of OBJ meshes into their import cache (`Library/Imported/<guid>/mesh.pmesh`) in parallel.
    pub fn import_obj_meshes(&self, refs: &[String]) -> usize {
        let jobs: Vec<(PathBuf, PathBuf, String, String)> = refs
            .iter()
            .filter_map(|r| {
                let path = self.path_from_ref(r);
                if path.is_empty() {
                    return None;
                }
                let rec = self.find_by_path(&path)?;
                let file = self.absolute_path(&path);
                let cache = self.imported_dir(&rec.guid.to_string()).join("mesh.pmesh");
                if self.current_import_cache(rec).is_some() {
                    return None;
                }
                Some((file, cache, stem(&path), path))
            })
            .collect();
        if jobs.is_empty() {
            return 0;
        }
        let imported = std::sync::atomic::AtomicUsize::new(0);
        JobSystem::get().parallel_for(jobs.len(), |i| {
            let (file, cache, name, path) = &jobs[i];
            if load_obj_file(file, Some(cache.as_path()), name, path).is_some() {
                imported.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }
        });
        imported.into_inner()
    }

    /// OBJ text is parsed once: the mesh is kept in the import cache (Library/Imported/<guid>/mesh.pmesh).
    fn load_obj(&self, r: &str) -> Option<Mesh> {
        let path = self.path_from_ref(r);
        if path.is_empty() {
            return None;
        }
        let file = self.absolute_path(&path);
        let cache = self.find_by_path(&path).map(|rec| self.imported_dir(&rec.guid.to_string()).join("mesh.pmesh"));
        let name = stem(&path);
        load_obj_file(&file, cache.as_deref(), &name, &path)
    }

    /// Returns the cached terrain mesh (LOD 0 or geomipmap LOD) without mutating the `Terrain` component.
    pub fn cached_terrain_mesh(
        &self,
        component: ObjectId,
        revision: u32,
        mesh_dirty: bool,
        lod: u32,
        neighbor_lods: [u32; 4],
    ) -> Option<Arc<Mesh>> {
        if lod == 0 && neighbor_lods == [0; 4] {
            if mesh_dirty {
                return None;
            }
            self.terrain_meshes.get(&component).filter(|(rev, _)| *rev == revision).map(|(_, m)| m.clone())
        } else {
            let key = (component, lod, neighbor_lods);
            self.terrain_lod_meshes.get(&key).filter(|(rev, _)| *rev == revision).map(|(_, m)| m.clone())
        }
    }

    /// Mesh of a Terrain component, rebuilt when its heights change (picking and bounds).
    pub fn terrain_mesh(&mut self, component: ObjectId, terrain: &mut zengine_scene::components::Terrain) -> Arc<Mesh> {
        if let Some((rev, m)) = self.terrain_meshes.get(&component)
            && *rev == terrain.revision
            && !terrain.mesh_dirty
        {
            return m.clone();
        }
        terrain.ensure_data();
        let g = terrain.build_geometry();
        let mut mesh = Mesh { name: "Terrain".into(), indices: g.indices, uv1: g.uv1, ..Default::default() };
        mesh.vertices = (0..g.positions.len())
            .map(|i| crate::types::Vertex {
                position: g.positions[i],
                normal: g.normals.get(i).copied().unwrap_or_default(),
                uv: g.uvs.get(i).copied().unwrap_or_default(),
            })
            .collect();
        mesh.recalculate_bounds();
        let m = Arc::new(mesh);
        self.terrain_meshes.insert(component, (terrain.revision, m.clone()));
        m
    }

    /// Geomipmap LOD mesh of a Terrain component, cached by `(component, lod, neighbor_lods)` and rebuilt when its
    /// revision changes.
    pub fn terrain_mesh_lod(
        &mut self,
        component: ObjectId,
        terrain: &mut zengine_scene::components::Terrain,
        lod: u32,
        neighbor_lods: [u32; 4],
        neighbors: zengine_scene::components::TerrainNeighbors<'_>,
    ) -> Arc<Mesh> {
        let key = (component, lod, neighbor_lods);
        if let Some((rev, m)) = self.terrain_lod_meshes.get(&key)
            && *rev == terrain.revision
        {
            return m.clone();
        }
        terrain.ensure_data();
        let g = terrain.build_lod_geometry_with_neighbors(lod, neighbor_lods, neighbors);
        let mut mesh = Mesh { name: format!("Terrain_LOD{lod}"), indices: g.indices, uv1: g.uv1, ..Default::default() };
        mesh.vertices = (0..g.positions.len())
            .map(|i| crate::types::Vertex {
                position: g.positions[i],
                normal: g.normals.get(i).copied().unwrap_or_default(),
                uv: g.uvs.get(i).copied().unwrap_or_default(),
            })
            .collect();
        mesh.recalculate_bounds();
        let m = Arc::new(mesh);
        self.terrain_lod_meshes.insert(key, (terrain.revision, m.clone()));
        m
    }

    // ------------------------------------------------------------------ textures

    pub fn imported_dir(&self, guid: &str) -> PathBuf {
        self.root.join("Library").join("Imported").join(guid)
    }

    /// A texture import job for a plain texture asset reference.
    pub fn make_texture_job(&self, r: &str) -> Option<TextureJob> {
        let path = self.path_from_ref(r);
        if path.is_empty() {
            return None;
        }
        let importer_json = self.importer_settings(&path);
        let settings = importer_json.as_ref().map(TextureImportSettings::from_json).unwrap_or_default();
        Some(TextureJob {
            reference: r.to_owned(),
            name: stem(&path),
            file: self.absolute_path(&path),
            cache: self
                .find_by_path(&path)
                .map(|rec| self.imported_dir(&rec.guid.to_string()).join("texture.ptex"))
                .unwrap_or_default(),
            settings,
            importer_json,
            ..Default::default()
        })
    }

    /// The import cache that stands for an asset's source file when it is up to date with it and its import
    /// settings (textures and OBJ meshes; None for other assets): a player build ships that file instead of the
    /// source ([`CACHE_ONLY_ASSETS`]).
    pub fn current_import_cache(&self, rec: &AssetRecord) -> Option<PathBuf> {
        let file = self.absolute_path(&rec.path);
        let stamp = source_stamp(&file);
        if stamp == 0 {
            return None;
        }
        let guid = rec.guid.to_string();
        match rec.asset_type {
            AssetType::Texture => {
                let job = self.make_texture_job(&guid)?;
                import::texture_cache_current(&job.cache, stamp, import::settings_hash(&job.settings))
                    .then_some(job.cache)
            }
            AssetType::Mesh if ext_lower(&rec.path) == ".obj" => {
                let cache = self.imported_dir(&guid).join("mesh.pmesh");
                import::mesh_cache_current(&cache, stamp).then_some(cache)
            }
            AssetType::Model => self.provider.as_ref().and_then(|p| p.current_import_cache(self, rec)),
            _ => None,
        }
    }

    /// Loads the textures in `refs` that are not cached yet, decoding them on worker threads.
    pub fn prefetch_textures(&mut self, refs: &[String]) {
        self.import_textures(refs, true);
    }

    /// Brings the import cache of `refs` up to date on worker threads; `keep_loaded` also keeps them in memory.
    /// Returns how many textures had to be decoded.
    pub fn import_textures(&mut self, refs: &[String], keep_loaded: bool) -> usize {
        let mut seen = HashSet::new();
        let jobs: Vec<Mutex<TextureJob>> = refs
            .iter()
            .filter_map(|r| {
                if r.is_empty() || r.starts_with("builtin:") {
                    return None;
                }
                let base = if let Some((guid, _)) = split_sub_ref(r) {
                    // Sprite sheet sub-ref: prefetch the underlying Texture asset; model sub-assets load via provider.
                    let is_tex =
                        self.find_by_guid(Guid::parse(guid)).is_some_and(|rec| rec.asset_type == AssetType::Texture)
                            || self.find_by_path(guid).is_some_and(|rec| rec.asset_type == AssetType::Texture);
                    if !is_tex {
                        return None;
                    }
                    guid
                } else {
                    r.as_str()
                };
                if self.texture_cache.contains_key(base) || !seen.insert(base.to_owned()) {
                    return None;
                }
                self.make_texture_job(base).map(Mutex::new)
            })
            .collect();
        if jobs.is_empty() {
            return 0;
        }
        let decoded = std::sync::atomic::AtomicUsize::new(0);
        JobSystem::get().parallel_for(jobs.len(), |i| {
            let mut job = jobs[i].lock().unwrap_or_else(|e| e.into_inner());
            if import::run_texture_job(&mut job) {
                decoded.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }
            if !keep_loaded {
                job.tex = None; // cooking: only the cache file is wanted
            }
        });
        for job in jobs {
            let job = job.into_inner().unwrap_or_else(|e| e.into_inner());
            if job.tex.is_none() && !job.error.is_empty() {
                log_error!("Failed to decode texture '{}': {}", job.file.display(), job.error);
            }
            if keep_loaded {
                let tex = job.tex.map(|t| Arc::new(Self::attach_sprite_meta_from_json(job.importer_json.as_ref(), t)));
                self.insert_texture_cache(job.reference, tex, false, None);
            }
        }
        decoded.into_inner()
    }

    fn attach_sprite_meta_from_json(importer: Option<&Json>, mut t: Texture) -> Texture {
        let Some(j) = importer else { return t };
        t.normal_map = j
            .get("secondaryTextures")
            .and_then(Json::as_object)
            .and_then(|s| s.get("_NormalMap"))
            .and_then(Json::as_str)
            .unwrap_or("")
            .to_owned();
        let sm = crate::types::SpriteMeta::from_importer_json(j);
        t.sprite_pivot = sm.pivot;
        t.sprite_pixels_per_unit = sm.pixels_per_unit;
        t.sprite_physics_shape = sm.physics_shape;
        t.sprites = sm.sprites;
        t
    }

    fn is_texture_base(&self, base: &str) -> bool {
        self.transient_textures.contains_key(base)
            || base.starts_with("builtin:")
            || self.find_by_guid(Guid::parse(base)).is_some_and(|rec| rec.asset_type == AssetType::Texture)
            || self.find_by_path(base).is_some_and(|rec| rec.asset_type == AssetType::Texture)
    }

    pub fn load_texture(&mut self, r: &str) -> Option<Arc<Texture>> {
        if r.is_empty() {
            return None;
        }
        if !self.bg_in_flight_textures.is_empty() {
            self.poll_background_loads();
        }
        if let Some(t) = self.transient_textures.get(r) {
            return Some(t.clone());
        }
        if let Some(t) = self.texture_cache.get(r) {
            let out = t.clone();
            if let Some(entry) = self.texture_lru.get_mut(r) {
                self.lru_clock = self.lru_clock.wrapping_add(1);
                entry.0 = self.lru_clock;
            }
            return out;
        }
        let render_texture = (!r.starts_with("builtin:") && !r.contains('#'))
            .then(|| self.find_by_guid(Guid::parse(r)))
            .flatten()
            .filter(|rec| rec.asset_type == AssetType::RenderTexture)
            .map(|rec| rec.path.clone());
        if let Some(path) = render_texture {
            let (name, file) = (stem(&path), self.absolute_path(&path));
            let j = files::read_text_file(file).ok().and_then(|t| parse_json(&t)).unwrap_or(Json::Null);
            let tex = Some(Arc::new(Texture::render_texture_from_json(&name, &j)));
            self.insert_texture_cache(r.to_owned(), tex.clone(), false, None);
            return tex;
        }
        let tex3d_path = (!r.starts_with("builtin:") && !r.contains('#'))
            .then(|| self.find_by_guid(Guid::parse(r)).or_else(|| self.find_by_path(r)))
            .flatten()
            .filter(|rec| rec.path.to_ascii_lowercase().ends_with(".tex3d"))
            .map(|rec| rec.path.clone());
        if let Some(path) = tex3d_path {
            let (name, file) = (stem(&path), self.absolute_path(&path));
            let tex = files::read_binary_file(file)
                .ok()
                .and_then(|bytes| Texture::from_tex3d_bytes(&name, &bytes))
                .map(Arc::new);
            self.insert_texture_cache(r.to_owned(), tex.clone(), false, None);
            return tex;
        }
        let tex = if let Some((guid, sub)) = split_sub_ref(r) {
            if self.is_texture_base(guid) {
                // Sprite sheet subregion: share the underlying Texture Arc and cache the `guid#sub` key directly.
                let base = self.load_texture(guid);
                if base.is_some() || !self.bg_in_flight_textures.contains_key(guid) {
                    self.insert_texture_cache(r.to_owned(), base.clone(), true, Some(guid));
                }
                return base;
            } else if self.provider_handles(guid) {
                self.with_provider(|p, db| p.texture(db, guid, sub)).flatten()
            } else {
                self.load_imported_texture(guid, sub).map(Arc::new)
            }
        } else if let Some(name) = r.strip_prefix("builtin:") {
            Some(Arc::new(builtin_texture(name)))
        } else {
            if self.bg_in_flight_textures.contains_key(r) {
                if self.async_loading {
                    return None;
                }
                self.wait_for_bg_texture(r);
                return self.texture_cache.get(r).and_then(|v| v.clone());
            }
            if self.async_loading {
                self.request_texture(r);
                if JobSystem::get().worker_count() == 0 {
                    self.poll_background_loads();
                    return self.texture_cache.get(r).and_then(|v| v.clone());
                }
                return None;
            }
            // Import cache (Library/Imported/<guid>/texture.ptex), else decode the file (and fill the cache).
            self.make_texture_job(r).and_then(|mut job| {
                import::run_texture_job(&mut job);
                if job.tex.is_none() && !job.error.is_empty() {
                    log_error!("Failed to decode texture '{}': {}", self.path_from_ref(r), job.error);
                }
                job.tex.map(|t| Arc::new(Self::attach_sprite_meta_from_json(job.importer_json.as_ref(), t)))
            })
        };
        self.insert_texture_cache(r.to_owned(), tex.clone(), false, None);
        tex
    }

    // ------------------------------------------------------------------ import settings in .meta

    /// The "importer" object of an asset's .meta (cached by stamp epoch and `.meta` mtime).
    pub fn importer_settings(&self, path: &str) -> Option<Json> {
        if path.is_empty() {
            return None;
        }
        let epoch = self.stamp_epoch;
        {
            let cache = self.importer_cache.lock().unwrap_or_else(|e| e.into_inner());
            if let Some((cached_epoch, _, val)) = cache.get(path)
                && *cached_epoch == epoch
            {
                return val.clone();
            }
        }
        let meta = meta_path(&self.absolute_path(path));
        let mtime = file_stamp(&meta);
        {
            let mut cache = self.importer_cache.lock().unwrap_or_else(|e| e.into_inner());
            if let Some((cached_epoch, cached_mtime, val)) = cache.get_mut(path)
                && *cached_mtime == mtime
            {
                *cached_epoch = epoch;
                return val.clone();
            }
        }
        let val = files::read_text_file(&meta).ok().and_then(|text| parse_json(&text)?.get("importer").cloned());
        self.importer_cache
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(path.to_owned(), (epoch, mtime, val.clone()));
        val
    }

    /// Rewrites the "importer" object of an asset of type `expected` in its .meta.
    pub fn set_importer_settings(&mut self, path: &str, expected: AssetType, importer: Json) -> bool {
        let Some(rec) = self.find_by_path(path).filter(|r| r.asset_type == expected) else { return false };
        let guid = rec.guid.to_string();
        let meta = meta_path(&self.absolute_path(path));
        let mut o = files::read_text_file(&meta)
            .ok()
            .and_then(|t| parse_json(&t))
            .and_then(|v| match v {
                Json::Object(m) => Some(m),
                _ => None,
            })
            .unwrap_or_default();
        o.insert("fileFormatVersion".into(), 1.into());
        o.insert("guid".into(), guid.into());
        o.insert("importer".into(), importer.clone());
        self.version += 1;
        let ok = files::write_text_file(&meta, &pretty(&Json::Object(o))).is_ok();
        let mut cache = self.importer_cache.lock().unwrap_or_else(|e| e.into_inner());
        if ok {
            let mtime = file_stamp(&meta);
            cache.insert(path.to_owned(), (self.stamp_epoch, mtime, Some(importer)));
        } else {
            cache.remove(path);
        }
        ok
    }

    /// Texture import settings (defaults when the .meta has none).
    pub fn texture_import_settings(&self, path: &str) -> TextureImportSettings {
        self.importer_settings(path).map(|j| TextureImportSettings::from_json(&j)).unwrap_or_default()
    }

    /// Sprite sheet and single-sprite metadata from the texture's `.meta` (`sprites`, `spritePivot`,
    /// `spritePixelsPerUnit`, `spritePhysicsShape`).
    pub fn sprite_meta(&self, path: &str) -> crate::types::SpriteMeta {
        self.importer_settings(path).map(|j| crate::types::SpriteMeta::from_importer_json(&j)).unwrap_or_default()
    }

    /// Writes sprite sheet / single-sprite metadata into the texture's `.meta` without disturbing other importer
    /// settings or invalidating the binary pixel cache, and clears the in-memory texture cache entry.
    pub fn set_sprite_meta(&mut self, path: &str, meta: &crate::types::SpriteMeta) -> bool {
        let mut o = self
            .importer_settings(path)
            .and_then(|v| match v {
                Json::Object(m) => Some(m),
                _ => None,
            })
            .unwrap_or_default();
        meta.apply_to_importer_json(&mut o);
        if !self.set_importer_settings(path, AssetType::Texture, Json::Object(o)) {
            return false;
        }
        let guid = self.ref_from_path(path);
        self.remove_texture_cache_prefix(&guid, Some(path));
        self.cache_generation += 1;
        true
    }

    /// The secondary textures of a sprite texture (`importer.secondaryTextures`: name -> texture reference).
    pub fn secondary_textures(&self, path: &str) -> Map<String, Json> {
        self.importer_settings(path)
            .and_then(|j| j.get("secondaryTextures").and_then(Json::as_object).cloned())
            .unwrap_or_default()
    }

    /// The normal map of the sprite texture `r` lit by 2D lights (secondary texture `_NormalMap`), "" without one.
    pub fn sprite_normal_map(&self, r: &str) -> String {
        let path = self.path_from_ref(r);
        let s = self.secondary_textures(&path);
        s.get("_NormalMap").and_then(Json::as_str).unwrap_or("").to_owned()
    }

    /// Sets (or with "" removes) a secondary texture of a sprite texture in its .meta.
    pub fn set_secondary_texture(&mut self, path: &str, name: &str, texture: &str) -> bool {
        let mut o = self
            .importer_settings(path)
            .and_then(|v| match v {
                Json::Object(m) => Some(m),
                _ => None,
            })
            .unwrap_or_default();
        let mut s = self.secondary_textures(path);
        if texture.is_empty() {
            s.remove(name);
        } else {
            s.insert(name.to_owned(), texture.into());
        }
        if s.is_empty() {
            o.remove("secondaryTextures");
        } else {
            o.insert("secondaryTextures".into(), Json::Object(s));
        }
        if !self.set_importer_settings(path, AssetType::Texture, Json::Object(o)) {
            return false;
        }
        let guid = self.ref_from_path(path);
        self.remove_texture_cache_prefix(&guid, Some(path));
        self.cache_generation += 1;
        true
    }

    /// Rewrites the .meta; the next load reimports with the new settings (the secondary textures are kept).
    pub fn set_texture_import_settings(&mut self, path: &str, s: &TextureImportSettings) -> bool {
        let mut importer = s.to_json();
        let secondary = self.secondary_textures(path);
        if !secondary.is_empty() {
            importer["secondaryTextures"] = Json::Object(secondary);
        }
        if !self.set_importer_settings(path, AssetType::Texture, importer) {
            return false;
        }
        let guid = self.ref_from_path(path);
        self.remove_texture_cache_prefix(&guid, Some(path));
        self.cache_generation += 1;
        true
    }

    // ------------------------------------------------------------------ materials

    pub fn load_material(&mut self, r: &str) -> Option<Arc<Material>> {
        if let Some(m) = self.transient_materials.get(r) {
            return Some(m.clone());
        }
        if r.is_empty() {
            return None;
        }
        if let Some(m) = self.material_cache.get(r) {
            return m.clone();
        }
        let mat = if let Some((base, shader)) = r.split_once(SHADER_VARIANT) {
            let shader = match shader.starts_with("Assets/") || shader.starts_with("Packages/") {
                true => self.ref_from_path(shader),
                false => shader.to_owned(),
            };
            if !Material::is_custom_shader(&shader) {
                log_error!("Material '{r}': there is no such shader asset");
            }
            self.load_material(base).map(|m| match Material::is_custom_shader(&shader) {
                true => Arc::new(m.with_shader(&shader)),
                false => m,
            })
        } else if let Some((guid, sub)) = split_sub_ref(r) {
            if self.provider_handles(guid) {
                self.with_provider(|p, db| p.material(db, guid, sub)).flatten()
            } else {
                self.load_imported_material(guid, sub).map(Arc::new)
            }
        } else if let Some(name) = r.strip_prefix("builtin:") {
            Some(Arc::new(builtin_material(name)))
        } else if let Some(guid) = self.resolve_provider_guid(r) {
            self.with_provider(|p, db| p.material(db, &guid, "")).flatten()
        } else {
            let path = self.path_from_ref(r);
            files::read_text_file(self.absolute_path(&path)).ok().filter(|_| !path.is_empty()).and_then(|text| {
                match parse_json(&text) {
                    Some(j) => Some(Arc::new(Material::from_json(&j, &stem(&path)))),
                    None => {
                        log_error!("Material '{path}' is not valid JSON");
                        None
                    }
                }
            })
        };
        self.material_cache.insert(r.to_owned(), mat.clone());
        mat
    }

    pub fn save_material(&mut self, r: &str, m: &Material) -> bool {
        let path = self.path_from_ref(r);
        if path.is_empty() {
            return false;
        }
        let ok = files::write_text_file(self.absolute_path(&path), &pretty(&m.to_json())).is_ok();
        self.drop_shader_variants();
        self.material_cache.remove(r);
        self.cache_generation += 1;
        ok
    }

    // ------------------------------------------------------------------ authoring helpers

    /// `folder/base.ext`, or `folder/base N.ext` when taken.
    pub fn unique_path(&self, folder: &str, base: &str, ext: &str) -> String {
        let mut candidate = format!("{folder}/{base}{ext}");
        let mut i = 1;
        while self.absolute_path(&candidate).exists() {
            candidate = format!("{folder}/{base} {i}{ext}");
            i += 1;
        }
        candidate
    }

    pub fn create_material_asset(&mut self, folder: &str, name: &str) -> String {
        let rel = self.unique_path(folder, name, ".mat");
        let m = Material { name: name.to_owned(), ..Default::default() };
        let _ = files::write_text_file(self.absolute_path(&rel), &pretty(&m.to_json()));
        self.refresh();
        rel
    }

    /// Writes `text` as a new asset (unique name) and refreshes; returns its path.
    pub fn create_text_asset(&mut self, folder: &str, name: &str, ext: &str, text: &str) -> String {
        let rel = self.unique_path(folder, name, ext);
        let _ = files::write_text_file(self.absolute_path(&rel), text);
        self.refresh();
        rel
    }

    /// Class of a ScriptableObject asset (its `scriptType`; "" for other assets or unreadable files). Cached until
    /// the file changes.
    pub fn scriptable_class(&mut self, path: &str) -> String {
        if self.find_by_path(path).is_none_or(|r| r.asset_type != AssetType::ScriptableObject) {
            return String::new();
        }
        let file = self.absolute_path(path);
        let stamp = file_stamp(&file);
        if let Some((s, c)) = self.class_cache.get(path)
            && *s == stamp
        {
            return c.clone();
        }
        let class = files::read_text_file(&file)
            .ok()
            .and_then(|t| serde_json::from_str::<Json>(&t).ok())
            .and_then(|j| j.get("scriptType").and_then(Json::as_str).map(str::to_owned))
            .unwrap_or_default();
        self.class_cache.insert(path.to_owned(), (stamp, class.clone()));
        class
    }

    // ------------------------------------------------------------------ references (FR-AST-10)

    /// GUIDs mentioned by an asset (its content and import settings), sorted, without its own.
    pub fn referenced_guids(&mut self, path: &str) -> Vec<String> {
        self.referenced_guids_with_text(path, None)
    }

    /// Like [`Self::referenced_guids`], reusing `pre_read_text` when the caller already loaded the textual asset
    /// file from disk (avoiding a redundant file read during build asset discovery).
    pub fn referenced_guids_with_text(&mut self, path: &str, pre_read_text: Option<&str>) -> Vec<String> {
        let Some(rec) = self.find_by_path(path).filter(|r| !r.is_folder).cloned() else { return Vec::new() };
        let file = self.absolute_path(path);
        let meta = meta_path(&file);
        let stamp = file_stamp(&file) ^ file_stamp(&meta).wrapping_mul(31);
        if let Some((s, g)) = self.ref_cache.get(path)
            && *s == stamp
        {
            return g.clone();
        }
        let mut guids = Vec::new();
        if rec.asset_type.is_textual() {
            if let Some(text) = pre_read_text {
                collect_guids(text, &mut guids);
            } else if let Ok(text) = files::read_text_file(&file) {
                collect_guids(&text, &mut guids);
            }
        }
        // Import settings (e.g. remapped materials), not the asset's own guid.
        if let Some(imp) =
            files::read_text_file(&meta).ok().and_then(|t| parse_json(&t)).and_then(|j| j.get("importer").cloned())
        {
            collect_guids(&serde_json::to_string(&imp).unwrap_or_default(), &mut guids);
        }
        guids.sort();
        guids.dedup();
        let own = rec.guid.to_string();
        guids.retain(|g| *g != own);
        self.ref_cache.insert(path.to_owned(), (stamp, guids.clone()));
        guids
    }

    /// Asset paths an asset depends on (optionally transitive), sorted.
    pub fn dependencies(&mut self, path: &str, recursive: bool) -> Vec<String> {
        let mut out = Vec::new();
        let mut seen: HashSet<String> = HashSet::from([path.to_owned()]);
        let mut todo = vec![path.to_owned()];
        while let Some(cur) = todo.pop() {
            for g in self.referenced_guids(&cur) {
                let Some(dep) = self.find_by_guid(Guid::parse(&g)).map(|r| r.path.clone()) else { continue };
                if !seen.insert(dep.clone()) {
                    continue;
                }
                out.push(dep.clone());
                if recursive {
                    todo.push(dep);
                }
            }
        }
        out.sort();
        out
    }

    /// Assets that reference `path`.
    pub fn find_references(&mut self, path: &str) -> Vec<String> {
        let Some(guid) = self.find_by_path(path).map(|r| r.guid.to_string()) else { return Vec::new() };
        let candidates: Vec<String> =
            self.records.iter().filter(|r| !r.is_folder && r.path != path).map(|r| r.path.clone()).collect();
        candidates.into_iter().filter(|p| self.referenced_guids(p).binary_search(&guid).is_ok()).collect()
    }

    /// Copies an asset next to itself ("Name 1.ext") with a new GUID; the copy keeps the import settings.
    /// Returns the new path, or `None` on failure.
    pub fn duplicate_asset(&mut self, path: &str) -> Option<String> {
        self.find_by_path(path).filter(|r| !r.is_folder)?;
        let folder = path.rsplit_once('/').map_or("Assets", |(f, _)| f).to_owned();
        let src = self.absolute_path(path);
        let ext = ext_lower(path);
        let ext = Path::new(path).extension().map(|e| format!(".{}", e.display())).unwrap_or(ext);
        let dst = self.unique_path(&folder, &stem(path), &ext);
        let dst_abs = self.absolute_path(&dst);
        if dst_abs.exists() || std::fs::copy(&src, &dst_abs).is_err() {
            return None;
        }
        copy_meta_new_guid(&src, &dst_abs);
        self.refresh();
        Some(dst)
    }

    /// Copies an asset into a folder (a folder with everything inside); every copy gets a new GUID while the
    /// import settings are kept. Returns the new path, or `None` on failure.
    pub fn copy_asset_to_folder(&mut self, path: &str, folder: &str) -> Option<String> {
        let rec = self.find_by_path(path).cloned()?;
        if folder == path || folder.starts_with(&format!("{path}/")) {
            return None;
        }
        let src_abs = self.absolute_path(path);
        if !rec.is_folder {
            let ext = Path::new(path).extension().map(|e| format!(".{}", e.display())).unwrap_or_default();
            let dst = self.unique_path(folder, &stem(path), &ext);
            let dst_abs = self.absolute_path(&dst);
            if dst_abs.exists() || std::fs::copy(&src_abs, &dst_abs).is_err() {
                return None;
            }
            copy_meta_new_guid(&src_abs, &dst_abs);
            self.refresh();
            return Some(dst);
        }
        let name = Path::new(path).file_name()?.to_string_lossy().into_owned();
        let dst = self.unique_path(folder, &name, "");
        let dst_abs = self.absolute_path(&dst);
        std::fs::create_dir_all(&dst_abs).ok()?;
        // The database lists everything below the folder: files copy, subfolders are created.
        let kids: Vec<(bool, String)> = self
            .all()
            .iter()
            .filter(|r| r.path.starts_with(&format!("{path}/")))
            .map(|r| (r.is_folder, r.path.clone()))
            .collect();
        for (is_folder, k) in &kids {
            let to = dst_abs.join(&k[path.len() + 1..]);
            let from = self.absolute_path(k);
            if *is_folder {
                std::fs::create_dir_all(&to).ok()?;
            } else if std::fs::copy(&from, &to).is_err() {
                return None;
            }
            copy_meta_new_guid(&from, &to);
        }
        copy_meta_new_guid(&src_abs, &dst_abs);
        self.refresh();
        Some(dst)
    }

    // ------------------------------------------------------------------ packages (FR-AST-12)

    /// One JSON file with the assets (files and .meta, GUIDs kept) as base64.
    pub fn export_package(&self, paths: &[String], file: &Path) -> Result<(), String> {
        let mut assets = Vec::new();
        for p in paths {
            let Some(rec) = self.find_by_path(p).filter(|r| !r.is_folder) else { continue };
            let data = files::read_binary_file(self.absolute_path(p)).map_err(|_| format!("cannot read {p}"))?;
            let meta = files::read_text_file(meta_path(&self.absolute_path(p))).unwrap_or_default();
            let mut a = Map::new();
            a.insert("path".into(), p.clone().into());
            a.insert("guid".into(), rec.guid.to_string().into());
            a.insert("meta".into(), meta.into());
            a.insert("data".into(), base64::encode(&data).into());
            assets.push(Json::Object(a));
        }
        if assets.is_empty() {
            return Err("nothing to export".into());
        }
        let mut doc = Map::new();
        doc.insert("format".into(), "zengine.package".into());
        doc.insert("version".into(), 1.into());
        doc.insert("assets".into(), Json::Array(assets));
        let text = serde_json::to_string(&Json::Object(doc)).unwrap_or_default();
        files::write_text_file(file, &text).map_err(|_| format!("cannot write {}", file.display()))
    }

    pub fn read_package(&self, file: &Path) -> Result<Vec<PackageItem>, String> {
        let text = files::read_text_file(file).map_err(|_| "cannot read the package".to_owned())?;
        let doc = parse_json(&text)
            .filter(|d| d.get("format").and_then(Json::as_str) == Some("zengine.package") && d.get("assets").is_some())
            .ok_or_else(|| "not a ZEngine package".to_owned())?;
        let mut items = Vec::new();
        for a in doc["assets"].as_array().into_iter().flatten() {
            let s = |k: &str| a.get(k).and_then(Json::as_str).unwrap_or("").to_owned();
            let mut it =
                PackageItem { path: s("path"), guid: s("guid"), meta: s("meta"), selected: true, ..Default::default() };
            if !it.path.starts_with("Assets/") || it.path.contains("..") {
                continue; // stay inside Assets/
            }
            it.data = base64::decode(&s("data"));
            // An asset with the same GUID is replaced where it is now.
            if let Some(existing) = self.find_by_guid(Guid::parse(&it.guid)) {
                it.target = existing.path.clone();
                it.status = 1;
            } else {
                it.target = it.path.clone();
                it.status = if self.absolute_path(&it.path).exists() { 2 } else { 0 };
            }
            items.push(it);
        }
        Ok(items)
    }

    /// Returns the number of assets written.
    pub fn import_package(&mut self, items: &[PackageItem]) -> usize {
        let mut n = 0;
        for it in items.iter().filter(|i| i.selected) {
            let mut target = it.target.clone();
            if it.status == 2 {
                // Keep the existing file: import under a unique name.
                let folder = target.rsplit_once('/').map_or("", |(f, _)| f).to_owned();
                let ext = Path::new(&target).extension().map(|e| format!(".{}", e.display())).unwrap_or_default();
                target = self.unique_path(&folder, &stem(&target), &ext);
            }
            let dst = self.absolute_path(&target);
            if let Some(d) = dst.parent() {
                let _ = std::fs::create_dir_all(d);
            }
            if std::fs::write(&dst, &it.data).is_err() {
                continue;
            }
            let mut j = parse_json(&it.meta).filter(Json::is_object).unwrap_or(Json::Object(Map::new()));
            j["guid"] = it.guid.clone().into();
            let _ = files::write_text_file(meta_path(&dst), &pretty(&j));
            self.invalidate_asset(&it.guid);
            n += 1;
        }
        self.refresh();
        n
    }

    // ------------------------------------------------------------------ custom importers (FR-AST-08)
    //
    // A ScriptedImporter (C#) turns a file with its own extension into artifacts in Library/Imported/<guid>:
    // manifest.json {"version", "stamp", "deps": [{"path", "stamp"}], "main", "objects": [{"id", "kind", "file", ...}]}.
    // Sub-assets are referenced as "<guid>#<id>". Artifacts are rebuilt when the file, a dependency or the importer
    // version changes.

    pub fn set_import_hooks(&mut self, hooks: ImportHooks) {
        self.hooks = hooks;
    }

    /// Extension (".ext", lowercase) -> importer version.
    pub fn set_custom_importers(&mut self, ext_to_version: BTreeMap<String, i32>) {
        if ext_to_version == self.custom_importers {
            return;
        }
        self.custom_importers = ext_to_version;
        self.force_rescan = true; // asset types change
        self.refresh();
    }
    pub fn custom_importers(&self) -> &BTreeMap<String, i32> {
        &self.custom_importers
    }

    pub fn import_manifest(&self, guid: &str) -> Option<Json> {
        let text = files::read_text_file(self.imported_dir(guid).join("manifest.json")).ok()?;
        parse_json(&text).filter(Json::is_object)
    }

    fn needs_custom_import(&self, rec: &AssetRecord) -> bool {
        let Some(&version) = self.custom_importers.get(&ext_lower(&rec.path)) else { return false };
        let Some(m) = self.import_manifest(&rec.guid.to_string()) else { return true };
        if m.get("version").and_then(Json::as_i64) != Some(version as i64) {
            return true;
        }
        let stamp = |p: &str| file_stamp(&self.absolute_path(p)) as i64;
        if m.get("stamp").and_then(Json::as_i64).unwrap_or(0) != stamp(&rec.path) {
            return true;
        }
        m.get("deps").and_then(Json::as_array).into_iter().flatten().any(|d| {
            stamp(d.get("path").and_then(Json::as_str).unwrap_or(""))
                != d.get("stamp").and_then(Json::as_i64).unwrap_or(0)
        })
    }

    fn import_custom(&mut self, rec: &AssetRecord) -> Result<(), String> {
        let guid = rec.guid.to_string();
        let dir = self.imported_dir(&guid);
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::create_dir_all(&dir);
        let mut hook = self.hooks.import.take().ok_or_else(|| "no importer available".to_owned())?;
        let mut error = String::new();
        let ok = hook(&rec.path, &guid, &dir, &mut error);
        if self.hooks.import.is_none() {
            self.hooks.import = Some(hook);
        }
        if !ok {
            return Err(error);
        }
        // Stamps are recorded here so the importer cannot get them wrong.
        let mut m = self.import_manifest(&guid).ok_or_else(|| "the importer wrote no manifest".to_owned())?;
        let stamp = |db: &Self, p: &str| file_stamp(&db.absolute_path(p)) as i64;
        m["version"] = self.custom_importers.get(&ext_lower(&rec.path)).copied().unwrap_or(0).into();
        m["stamp"] = stamp(self, &rec.path).into();
        if let Some(deps) = m.get_mut("deps").and_then(Json::as_array_mut) {
            for d in deps {
                let p = d.get("path").and_then(Json::as_str).unwrap_or("").to_owned();
                d["stamp"] = stamp(self, &p).into();
            }
        }
        let _ =
            files::write_text_file(dir.join("manifest.json"), &serde_json::to_string_pretty(&m).unwrap_or_default());
        self.invalidate_asset(&guid);
        Ok(())
    }

    /// Imports custom assets whose artifacts are missing or stale; returns their paths.
    fn update_custom_imports(&mut self) -> Vec<String> {
        if self.custom_importers.is_empty() {
            return Vec::new();
        }
        let todo: Vec<AssetRecord> = self
            .records
            .iter()
            .filter(|r| r.asset_type == AssetType::Custom && self.needs_custom_import(r))
            .cloned()
            .collect();
        let mut done = Vec::new();
        for r in todo {
            match self.import_custom(&r) {
                Ok(()) => done.push(r.path),
                Err(e) => log_error!("Import of '{}' failed: {e}", r.path),
            }
        }
        done
    }

    pub fn reimport_custom(&mut self, path: &str) -> bool {
        let Some(rec) = self.find_by_path(path).filter(|r| r.asset_type == AssetType::Custom).cloned() else {
            return false;
        };
        match self.import_custom(&rec) {
            Ok(()) => true,
            Err(e) => {
                log_error!("Import of '{path}' failed: {e}");
                false
            }
        }
    }

    /// One artifact of a custom-imported asset.
    fn imported_object(&self, guid: &str, id: &str) -> Option<Json> {
        let m = self.import_manifest(guid)?;
        m.get("objects")?.as_array()?.iter().find(|o| o.get("id").and_then(Json::as_str) == Some(id)).cloned()
    }

    fn imported_file(&self, guid: &str, o: &Json) -> PathBuf {
        self.imported_dir(guid).join(o.get("file").and_then(Json::as_str).unwrap_or(""))
    }

    fn load_imported_mesh(&self, guid: &str, id: &str) -> Option<Mesh> {
        let o = self.imported_object(guid, id).filter(|o| o.get("kind").and_then(Json::as_str) == Some("mesh"))?;
        let j = parse_json(&files::read_text_file(self.imported_file(guid, &o)).ok()?).filter(Json::is_object)?;
        let floats = |k: &str| -> Option<Vec<f32>> {
            j.get(k).and_then(Json::as_array).map(|a| a.iter().map(|v| v.as_f64().unwrap_or(0.0) as f32).collect())
        };
        let pos = floats("positions").unwrap_or_default();
        let nrm = floats("normals");
        let uv = floats("uvs");
        let uv1 = floats("uv1s");
        let n = pos.len() / 3;
        let mut mesh =
            Mesh { name: j.get("name").and_then(Json::as_str).unwrap_or(id).to_owned(), ..Default::default() };
        mesh.vertices = (0..n)
            .map(|i| {
                let mut v = crate::types::Vertex {
                    position: zengine_math::Vec3::new(pos[i * 3], pos[i * 3 + 1], pos[i * 3 + 2]),
                    ..Default::default()
                };
                if let Some(nr) = nrm.as_ref().filter(|nr| nr.len() >= (i + 1) * 3) {
                    v.normal = zengine_math::Vec3::new(nr[i * 3], nr[i * 3 + 1], nr[i * 3 + 2]);
                }
                if let Some(t) = uv.as_ref().filter(|t| t.len() >= (i + 1) * 2) {
                    v.uv = zengine_math::Vec2::new(t[i * 2], t[i * 2 + 1]);
                }
                v
            })
            .collect();
        if let Some(t1) = uv1.as_ref().filter(|t1| t1.len() >= n * 2 && n > 0) {
            mesh.uv1 = (0..n).map(|i| zengine_math::Vec2::new(t1[i * 2], t1[i * 2 + 1])).collect();
        }
        mesh.indices = j
            .get("indices")
            .and_then(Json::as_array)
            .into_iter()
            .flatten()
            .filter_map(|v| v.as_u64())
            .filter(|&i| (i as usize) < n)
            .map(|i| i as u32)
            .collect();
        mesh.indices.truncate(mesh.indices.len() / 3 * 3);
        if nrm.is_none() {
            mesh.recalculate_normals();
        }
        mesh.recalculate_bounds();
        Some(mesh)
    }

    fn load_imported_texture(&self, guid: &str, id: &str) -> Option<Texture> {
        let o = self.imported_object(guid, id).filter(|o| o.get("kind").and_then(Json::as_str) == Some("texture"))?;
        let mut px = files::read_binary_file(self.imported_file(guid, &o)).ok()?;
        let int = |k: &str, d: i64| o.get(k).and_then(Json::as_i64).unwrap_or(d) as i32;
        let (w, h) = (int("width", 0), int("height", 0));
        if w <= 0 || h <= 0 || px.len() < (w * h * 4) as usize {
            return None;
        }
        px.truncate((w * h * 4) as usize);
        Some(Texture {
            name: id.to_owned(),
            width: w,
            height: h,
            source_width: w,
            source_height: h,
            srgb: o.get("srgb").and_then(Json::as_bool).unwrap_or(true),
            mipmaps: o.get("mipmaps").and_then(Json::as_bool).unwrap_or(true),
            filter_mode: int("filter", 2),
            wrap_mode: int("wrap", 0),
            rgba: px,
            ..Default::default()
        })
    }

    fn load_imported_material(&self, guid: &str, id: &str) -> Option<Material> {
        let o = self.imported_object(guid, id).filter(|o| o.get("kind").and_then(Json::as_str) == Some("material"))?;
        let j = parse_json(&files::read_text_file(self.imported_file(guid, &o)).ok()?).filter(Json::is_object)?;
        Some(Material::from_json(&j, id))
    }

    // ------------------------------------------------------------------ prefab documents

    /// Last write time of the prefab file.
    pub fn prefab_file_stamp(&self, r: &str) -> u64 {
        self.asset_file_stamp(r)
    }

    /// Changes when the file or any prefab it depends on changes.
    pub fn prefab_stamp(&mut self, r: &str) -> u64 {
        let mut visiting = Vec::new();
        self.prefab_stamp_rec(r, &mut visiting)
    }

    fn prefab_stamp_rec(&mut self, r: &str, visiting: &mut Vec<String>) -> u64 {
        let mut s = self.cached_file_stamp(r);
        if visiting.iter().any(|v| v == r) {
            return s; // cycle: stop
        }
        visiting.push(r.to_owned());
        for d in self.prefab_dependencies(r) {
            s = s.wrapping_mul(1099511628211) ^ self.prefab_stamp_rec(&d, visiting);
        }
        visiting.pop();
        s
    }

    /// Prefab assets this prefab links to directly (nested prefabs and the variant base).
    pub fn prefab_dependencies(&mut self, r: &str) -> Vec<String> {
        if self.load_prefab_raw_doc(r).is_none() {
            return Vec::new();
        }
        self.prefab_cache.get(r).map(|e| e.deps.clone()).unwrap_or_default()
    }

    pub fn invalidate_prefab(&mut self, r: &str) {
        self.prefab_cache.remove(r);
        self.file_stamps.remove(r);
        self.resolved_prefab_cache.clear(); // prefabs nesting this one resolve differently now
    }

    /// The file as stored: objects of nested prefabs / of the variant base carry "prefab" links and overrides.
    pub fn load_prefab_raw_doc(&mut self, r: &str) -> Option<Arc<Json>> {
        if r.is_empty() {
            return None;
        }
        let stamp = self.cached_file_stamp(r);
        if let Some(e) = self.prefab_cache.get(r)
            && e.stamp == stamp
        {
            return e.doc.clone();
        }
        let path = self.path_from_ref(r);
        let mut doc = None;
        if !path.is_empty()
            && let Ok(text) = files::read_text_file(self.absolute_path(&path))
        {
            match parse_json(&text).filter(|j| j.get("objects").is_some_and(Json::is_array)) {
                Some(j) => doc = Some(Arc::new(j)),
                None => log_error!("Prefab '{path}' is not valid"),
            }
        }
        let mut deps: Vec<String> = Vec::new();
        if let Some(d) = &doc {
            for o in d["objects"].as_array().into_iter().flatten() {
                if let Some(a) = o.get("prefab").and_then(|p| p.get("asset")).and_then(Json::as_str)
                    && !a.is_empty()
                    && a != r
                    && !deps.iter().any(|x| x == a)
                {
                    deps.push(a.to_owned());
                }
            }
        }
        self.prefab_cache.insert(r.to_owned(), PrefabEntry { doc: doc.clone(), stamp, deps });
        doc
    }

    /// The prefab as instances see it: nested prefabs and the base of a variant are resolved (flattened).
    pub fn load_prefab_doc(&mut self, r: &str) -> Option<Arc<Json>> {
        let raw = self.load_prefab_raw_doc(r)?;
        if self.prefab_cache.get(r).is_none_or(|e| e.deps.is_empty()) {
            return Some(raw);
        }
        // Resolving instantiates the nested prefabs, which loads them in turn; a prefab that (indirectly) contains
        // itself is used unresolved on the second visit.
        if self.prefab.resolving.iter().any(|x| x == r) {
            log_warn!("Prefab '{}' contains itself", self.path_from_ref(r));
            return Some(raw);
        }
        let stamp = self.prefab_stamp(r);
        if let Some(e) = self.resolved_prefab_cache.get(r)
            && e.stamp == stamp
        {
            return e.doc.clone();
        }
        self.prefab.resolving.push(r.to_owned());
        let doc = Arc::new(crate::prefab::resolve_doc(self, &raw));
        self.prefab.resolving.pop();
        self.resolved_prefab_cache
            .insert(r.to_owned(), PrefabEntry { doc: Some(doc.clone()), stamp, deps: Vec::new() });
        Some(doc)
    }

    // ------------------------------------------------------------------ diagnostics

    /// Loaded assets with their CPU footprint (memory profiler). GPU sizes are added by the renderer.
    pub fn memory_items(&self) -> Vec<MemoryItem> {
        self.memory_items_with_gpu(|_| false, |_| false)
    }

    /// [`AssetDatabase::memory_items`] with GPU sizes for the meshes and textures the renderer has a copy of.
    pub fn memory_items_with_gpu(
        &self,
        gpu_mesh: impl Fn(&Arc<Mesh>) -> bool,
        gpu_texture: impl Fn(&Arc<Texture>) -> bool,
    ) -> Vec<MemoryItem> {
        let mut out = Vec::new();
        let name = |id: &str, fallback: &str| {
            let p = self.path_from_ref(id.split('#').next().unwrap_or(""));
            if p.is_empty() {
                return if fallback.is_empty() { id.to_owned() } else { fallback.to_owned() };
            }
            match id.split_once('#') {
                None => p,
                Some((_, sub)) => format!("{p} / {}", if fallback.is_empty() { sub } else { fallback }),
            }
        };
        let mut seen_m = HashSet::new();
        for (id, m) in &self.mesh_cache {
            let Some(m) = m.as_ref().filter(|m| seen_m.insert(Arc::as_ptr(m))) else { continue };
            let bytes = m.vertices.len() * std::mem::size_of::<crate::types::Vertex>()
                + m.indices.len() * 4
                + m.skin.len() * std::mem::size_of::<crate::types::SkinWeight>()
                + m.bind_poses.len() * 64;
            out.push(MemoryItem {
                category: "Mesh".into(),
                name: name(id, &m.name),
                id: id.clone(),
                bytes: bytes as u64,
                gpu: if gpu_mesh(m) {
                    (m.vertices.len() * std::mem::size_of::<crate::types::Vertex>()
                        + m.indices.len() * 4
                        + m.skin.len() * std::mem::size_of::<crate::types::SkinWeight>()) as u64
                } else {
                    0
                },
            });
        }
        let mut seen_t = HashSet::new();
        for (id, t) in &self.texture_cache {
            let Some(t) = t.as_ref().filter(|t| seen_t.insert(Arc::as_ptr(t))) else { continue };
            let compressed = t.mips.iter().map(Vec::len).sum::<usize>() as u64;
            let gpu = match gpu_texture(t) {
                false => 0,
                true if t.format != crate::types::TextureFormat::Rgba8 => compressed,
                true => t.width as u64 * t.height as u64 * 4 * if t.mipmaps { 4 } else { 3 } / 3,
            };
            out.push(MemoryItem {
                category: "Texture".into(),
                name: name(id, &t.name),
                id: id.clone(),
                bytes: t.rgba.len() as u64 + compressed,
                gpu,
            });
        }
        for (id, m) in &self.material_cache {
            if let Some(m) = m {
                let bytes = std::mem::size_of::<Material>() + m.name.len() + m.albedo_map.len() + m.normal_map.len();
                out.push(MemoryItem {
                    category: "Material".into(),
                    name: name(id, &m.name),
                    id: id.clone(),
                    bytes: bytes as u64,
                    ..Default::default()
                });
            }
        }
        for (id, p) in &self.prefab_cache {
            if let Some(d) = &p.doc {
                let bytes = serde_json::to_string(&**d).map_or(0, |s| s.len());
                out.push(MemoryItem {
                    category: "Prefab".into(),
                    name: name(id, ""),
                    id: id.clone(),
                    bytes: bytes as u64,
                    ..Default::default()
                });
            }
        }
        out
    }

    /// Incrementally synchronizes `mirror` for use by the dedicated render thread (backlog A-1).
    /// Zero work when project version, transient assets, cache generation, and cache lengths are unchanged.
    pub fn sync_render_mirror(&self, mirror: &mut AssetDatabase) {
        if mirror.root != self.root {
            mirror.root = self.root.clone();
        }
        let version_changed = mirror.version != self.version;
        let transient_changed = mirror.transient_version != self.transient_version;
        let gen_changed = mirror.cache_generation != self.cache_generation;
        if version_changed {
            mirror.records = self.records.clone();
            mirror.by_guid = self.by_guid.clone();
            mirror.by_path = self.by_path.clone();
            mirror.mounts = self.mounts.clone();
            mirror.cache_only = self.cache_only.clone();
            mirror.version = self.version;
        }
        if transient_changed {
            mirror.transient_materials = self.transient_materials.clone();
            // A cached sprite sub-reference may still refer to the old texture.
            let old = std::mem::take(&mut mirror.transient_textures);
            for (name, texture) in &old {
                if self.transient_textures.get(name).is_none_or(|t| !Arc::ptr_eq(texture, t)) {
                    mirror.remove_texture_cache_prefix(name, None);
                }
            }
            for name in self.transient_textures.keys() {
                if !old.contains_key(name) {
                    mirror.remove_texture_cache_prefix(name, None);
                }
            }
            mirror.transient_textures = self.transient_textures.clone();
            mirror.transient_meshes = self.transient_meshes.clone();
            mirror.transient_version = self.transient_version;
        } else if mirror.mesh_revision != self.mesh_revision {
            // Membership is unchanged. Keep names and unchanged handles in the render mirror.
            for (name, entry) in &self.transient_meshes {
                if entry.1 > mirror.mesh_revision
                    && let Some(slot) = mirror.transient_meshes.get_mut(name)
                {
                    slot.clone_from(entry);
                }
            }
        }
        mirror.mesh_revision = self.mesh_revision;
        if gen_changed {
            mirror.mesh_cache.clear();
            mirror.texture_cache.clear();
            mirror.material_cache.clear();
            mirror.cache_generation = self.cache_generation;
        }
        sync_arc_cache(&self.mesh_cache, &mut mirror.mesh_cache);
        sync_arc_cache(&self.texture_cache, &mut mirror.texture_cache);
        sync_arc_cache(&self.material_cache, &mut mirror.material_cache);
        if mirror.stamp_epoch != self.stamp_epoch || version_changed || gen_changed {
            mirror.stamp_epoch = self.stamp_epoch;
            if self.file_stamps.len() != mirror.file_stamps.len() || version_changed || gen_changed {
                mirror.file_stamps = self.file_stamps.clone();
            }
        }
        if (mirror.provider.is_none() || version_changed || gen_changed)
            && let Some(provider) = &self.provider
            && let Some(cloned) = provider.clone_for_render()
        {
            mirror.provider = Some(cloned);
        }
    }
}

fn load_obj_file(file: &Path, cache: Option<&Path>, name: &str, path: &str) -> Option<Mesh> {
    let stamp = source_stamp(file);
    // Without the source file (stamp 0) the cache is all there is: player builds leave out the OBJ files.
    if let Some(c) = cache
        && let Some(m) = import::read_mesh_cache(c, stamp, name)
    {
        return Some(m);
    }
    let text = files::read_text_file(file).ok()?;
    let mesh = import::parse_obj(&text, name);
    match &mesh {
        None => log_error!("Failed to import mesh '{path}'"),
        Some(m) => {
            if let Some(c) = cache.filter(|_| stamp != 0) {
                import::write_mesh_cache(c, stamp, m);
            }
        }
    }
    mesh
}

fn sync_arc_cache<T>(src: &FastMap<String, Option<Arc<T>>>, dst: &mut FastMap<String, Option<Arc<T>>>) {
    if src.len() > dst.len() {
        for (k, v) in src {
            if !dst.contains_key(k) {
                dst.insert(k.clone(), v.clone());
            }
        }
    }
}

const _: () = {
    fn assert_send<T: Send>() {}
    let _ = assert_send::<AssetDatabase>;
};

/// 64x64 builtin 2D textures ("Checker", "Soft", white) and 32^3 builtin 3D textures ("Noise3D", "Curl3D").
fn builtin_texture(n: &str) -> Texture {
    if n == "Noise3D" {
        return Texture::procedural_noise_3d(n, 32, "noise");
    }
    if n == "Curl3D" {
        return Texture::procedural_noise_3d(n, 32, "curl");
    }
    let mut tex =
        Texture { name: n.to_owned(), width: 64, height: 64, rgba: vec![0; 64 * 64 * 4], ..Default::default() };
    for y in 0..64 {
        for x in 0..64 {
            let mut v = 255u8;
            let mut a = 255u8;
            if n == "Checker" {
                v = if ((x / 8) + (y / 8)) & 1 == 1 { 235 } else { 90 };
            }
            if n == "Soft" {
                let (dx, dy) = ((x as f32 + 0.5) / 32.0 - 1.0, (y as f32 + 0.5) / 32.0 - 1.0);
                let t = zengine_math::clamp(1.0 - (dx * dx + dy * dy).sqrt(), 0.0, 1.0);
                a = (t * t * (3.0 - 2.0 * t) * 255.0).round() as u8;
            }
            let p = (y * 64 + x) * 4;
            tex.rgba[p..p + 4].copy_from_slice(&[v, v, v, a]);
        }
    }
    tex
}

fn builtin_material(n: &str) -> Material {
    let mut m = Material { name: n.to_owned(), ..Default::default() };
    match n {
        "Default" => m.color = Color::rgba(0.8, 0.8, 0.8, 1.0),
        "Checker" => m.albedo_map = "builtin:Checker".into(),
        "Red" => m.color = Color::rgba(0.85, 0.15, 0.12, 1.0),
        "Green" => m.color = Color::rgba(0.2, 0.7, 0.25, 1.0),
        "Blue" => m.color = Color::rgba(0.15, 0.3, 0.85, 1.0),
        "Yellow" => m.color = Color::rgba(0.95, 0.8, 0.15, 1.0),
        "Unlit" => m.shader = "Unlit".into(),
        _ => {}
    }
    m
}
