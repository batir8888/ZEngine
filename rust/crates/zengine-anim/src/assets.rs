//! Animation assets in the asset database: models (glTF, FBX) and their sub-assets, animation clips (`.anim` and model
//! clips `"<guid>#anim<i>"`) and animator controllers (`.controller`). Port of the AssetDatabase functions
//! LoadModel / LoadAnimationClip / LoadAnimatorController / Save* / CreateControllerAsset.
//!
//! The caches live in [`AnimAssets`], the asset database's [`SubAssetProvider`]: install it once with
//! [`install`]. Without it, models and clips are loaded but not cached.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use zengine_assets::{AssetDatabase, AssetRecord, AssetType, Material, Mesh, SubAssetProvider, Texture};
use zengine_core::{Guid, Json, files, log_error};

use crate::cache::{MODEL_CACHE_FILE, model_cache_current, model_settings_hash, model_source_stamp, write_model_cache};
use crate::clip::AnimationClip;
use crate::controller::AnimatorController;
use crate::model::{ModelData, apply_model_import_settings, load_gltf, model_import_settings};

/// Loader hook for source `.zmodel` files (registered by editor/CLI via `zengine-model`;
/// shipped game builds pack `.zmodel` as GLB bytes so players do not need `zengine-model`).
pub type ZModelLoader = fn(&Path, &str) -> Result<ModelData, String>;

static ZMODEL_LOADER: OnceLock<ZModelLoader> = OnceLock::new();

/// Registers the `.zmodel` source loader once for the process (idempotent).
pub fn register_zmodel_loader(loader: ZModelLoader) {
    let _ = ZMODEL_LOADER.set(loader);
}

/// Loader hook for source `.fbx` files (registered by editor/CLI via `zengine-fbx`;
/// shipped game builds pack `.fbx` models into `model.pmdl` so players do not link `ufbx`).
pub type FbxLoader = fn(&Path, &str) -> Result<ModelData, String>;

/// External-image scanner hook for source `.fbx` files (registered alongside [`FbxLoader`]).
pub type FbxExternalImages = fn(&Path) -> Vec<PathBuf>;

static FBX_LOADER: OnceLock<FbxLoader> = OnceLock::new();
static FBX_EXTERNAL_IMAGES: OnceLock<FbxExternalImages> = OnceLock::new();

/// Registers the `.fbx` loader and external-image scanner once for the process (idempotent).
pub fn register_fbx_loader(loader: FbxLoader, external_images: FbxExternalImages) {
    let _ = FBX_LOADER.set(loader);
    let _ = FBX_EXTERNAL_IMAGES.set(external_images);
}

/// Loads an `.fbx` model using the registered [`FbxLoader`] (`zengine-fbx`).
pub fn load_fbx(file: &Path, model_ref: &str) -> Result<ModelData, String> {
    if let Some(loader) = FBX_LOADER.get() {
        loader(file, model_ref)
    } else {
        Err("no .fbx loader registered in this binary".into())
    }
}

pub(crate) fn fbx_external_images(file: &Path) -> Vec<PathBuf> {
    FBX_EXTERNAL_IMAGES.get().map_or_else(Vec::new, |f| f(file))
}

/// Caches of models, clips and controllers; serves model meshes, textures and materials to the asset database.
#[derive(Clone, Default)]
pub struct AnimAssets {
    models: HashMap<String, Option<Arc<ModelData>>>,
    clips: HashMap<String, Option<Arc<AnimationClip>>>,
    controllers: HashMap<String, Option<Arc<AnimatorController>>>,
}

/// Installs [`AnimAssets`] as the database's sub-asset provider.
pub fn install(db: &mut AssetDatabase) {
    db.set_provider(Some(Box::new(AnimAssets::default())));
}

fn is_model_guid(db: &AssetDatabase, guid: &str) -> bool {
    db.find_by_guid(Guid::parse(guid)).is_some_and(|r| r.asset_type == AssetType::Model)
}

fn stem(path: &str) -> String {
    Path::new(path).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
}

fn pretty(j: &Json) -> String {
    serde_json::to_string_pretty(j).unwrap_or_default() + "\n"
}

/// Index after `prefix` in a sub-asset name ("anim3" -> 3).
fn sub_index(sub: &str, prefix: &str) -> Option<usize> {
    sub.strip_prefix(prefix)?.parse().ok()
}

fn load_model_from_source(file: &Path, guid: &str) -> Result<ModelData, String> {
    let ext = file.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    if ext == "fbx" {
        load_fbx(file, guid)
    } else if ext == "zmodel" {
        // Packed game builds ship compiled GLB bytes under the `.zmodel` path so players stay lean.
        let is_packed_glb = files::read_binary_file(file).is_ok_and(|b| b.starts_with(b"glTF"));
        if is_packed_glb {
            load_gltf(file, guid)
        } else if let Some(loader) = ZMODEL_LOADER.get() {
            loader(file, guid)
        } else {
            Err("no .zmodel loader registered in this binary".into())
        }
    } else {
        load_gltf(file, guid)
    }
}

fn import_model(db: &AssetDatabase, guid: &str) -> Option<Arc<ModelData>> {
    let path = db.path_from_ref(guid);
    if path.is_empty() {
        return None;
    }
    let file = db.absolute_path(&path);
    let cache = db.imported_dir(guid).join(MODEL_CACHE_FILE);
    let stamp = model_source_stamp(&file);
    let settings = model_import_settings(db, &path);
    let shash = model_settings_hash(&settings, guid);
    let player_zmodel =
        ZMODEL_LOADER.get().is_none() && file.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("zmodel"));
    if let Ok(bytes) = files::read_binary_file(&cache)
        && let Some(cached) = crate::cache::decode_import(&bytes, stamp, shash, player_zmodel)
    {
        return Some(Arc::new(cached));
    }
    if stamp == 0 {
        log_error!("Failed to import model '{path}': source and import cache are missing");
        return None;
    }
    match load_model_from_source(&file, guid) {
        Ok(mut m) => {
            apply_model_import_settings(&mut m, &settings);
            if !files::has_pak(db.project_root()) {
                write_model_cache(&cache, stamp, shash, &m);
            }
            Some(Arc::new(m))
        }
        Err(e) => {
            log_error!("Failed to import model '{path}': {e}");
            None
        }
    }
}

/// Brings the `Library/Imported/<guid>/model.pmdl` import caches of `guids` up to date on worker threads without
/// holding every decoded model in memory at once. Returns how many models were freshly imported.
pub fn import_models(db: &AssetDatabase, guids: &[String]) -> usize {
    let jobs: Vec<_> = guids
        .iter()
        .filter_map(|guid| {
            let path = db.path_from_ref(guid);
            if path.is_empty() {
                return None;
            }
            let file = db.absolute_path(&path);
            let stamp = model_source_stamp(&file);
            if stamp == 0 {
                return None;
            }
            let settings = model_import_settings(db, &path);
            let shash = model_settings_hash(&settings, guid);
            let cache = db.imported_dir(guid).join(MODEL_CACHE_FILE);
            if model_cache_current(&cache, stamp, shash) {
                return None;
            }
            Some((guid.clone(), path, file, cache, settings, stamp, shash))
        })
        .collect();
    if jobs.is_empty() {
        return 0;
    }
    let imported = std::sync::atomic::AtomicUsize::new(0);
    zengine_core::JobSystem::get().parallel_for(jobs.len(), |i| {
        let (guid, path, file, cache, settings, stamp, shash) = &jobs[i];
        match load_model_from_source(file, guid) {
            Ok(mut m) => {
                apply_model_import_settings(&mut m, settings);
                if write_model_cache(cache, *stamp, *shash, &m) {
                    imported.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                }
            }
            Err(e) => log_error!("Failed to import model '{path}': {e}"),
        }
    });
    imported.into_inner()
}

impl AnimAssets {
    fn model(&mut self, db: &AssetDatabase, guid: &str) -> Option<Arc<ModelData>> {
        if let Some(m) = self.models.get(guid) {
            return m.clone();
        }
        let m = import_model(db, guid);
        self.models.insert(guid.to_owned(), m.clone());
        m
    }
}

impl SubAssetProvider for AnimAssets {
    fn handles(&self, db: &AssetDatabase, guid: &str) -> bool {
        is_model_guid(db, guid)
    }

    /// `"m<mesh>.<primitive>"`, the whole skinned mesh `"m<mesh>"`, or `""` for the combined static mesh of a bare
    /// model asset reference.
    fn mesh(&mut self, db: &mut AssetDatabase, guid: &str, sub: &str) -> Option<Arc<Mesh>> {
        let model = self.model(db, guid)?;
        if sub.is_empty() {
            return model.combined_static_mesh();
        }
        let sub = sub.strip_prefix('m')?;
        let Some((mi, pi)) = sub.split_once('.') else {
            return model.meshes.get(sub.parse::<usize>().ok()?)?.combined_skin().map(Arc::new);
        };
        let (mi, pi): (usize, usize) = (mi.parse().ok()?, pi.parse().ok()?);
        model.meshes.get(mi)?.primitives.get(pi)?.mesh.clone()
    }

    /// `"tex<i>"`.
    fn texture(&mut self, db: &mut AssetDatabase, guid: &str, sub: &str) -> Option<Arc<Texture>> {
        let model = self.model(db, guid)?;
        model.textures.get(sub_index(sub, "tex")?)?.clone()
    }

    /// `"mat<i>"` (or `""` for the model's first embedded material), after the model's import settings: no materials,
    /// or embedded ones remapped to external ones.
    fn material(&mut self, db: &mut AssetDatabase, guid: &str, sub: &str) -> Option<Arc<Material>> {
        let model = self.model(db, guid)?;
        let idx =
            if sub.is_empty() { model.materials.iter().position(Option::is_some)? } else { sub_index(sub, "mat")? };
        let mat = model.materials.get(idx)?.clone();
        let settings = model_import_settings(db, &db.path_from_ref(guid));
        if settings.materials == 1 {
            return db.load_material("builtin:Default");
        }
        if let Some(m) = &mat
            && let Some(r) = settings.remap.get(&m.name)
            && let Some(ext) = db.load_material(r)
        {
            return Some(ext);
        }
        mat
    }

    fn invalidate(&mut self, guid: &str) {
        let prefix = format!("{guid}#");
        self.models.remove(guid);
        self.clips.retain(|k, _| k != guid && !k.starts_with(&prefix));
        self.controllers.remove(guid);
    }

    fn invalidate_all(&mut self) {
        self.models.clear();
        self.clips.clear();
        self.controllers.clear();
    }

    fn as_any_mut(&mut self) -> &mut dyn std::any::Any {
        self
    }

    fn clone_for_render(&self) -> Option<Box<dyn SubAssetProvider>> {
        Some(Box::new(self.clone()))
    }

    fn current_import_cache(&self, db: &AssetDatabase, rec: &AssetRecord) -> Option<PathBuf> {
        if rec.asset_type != AssetType::Model {
            return None;
        }
        let file = db.absolute_path(&rec.path);
        let stamp = model_source_stamp(&file);
        if stamp == 0 {
            return None;
        }
        let guid = rec.guid.to_string();
        let settings = model_import_settings(db, &rec.path);
        let shash = model_settings_hash(&settings, &guid);
        let cache = db.imported_dir(&guid).join(MODEL_CACHE_FILE);
        model_cache_current(&cache, stamp, shash).then_some(cache)
    }
}

/// The imported model `guid` (cached when [`AnimAssets`] is installed).
pub fn load_model(db: &mut AssetDatabase, guid: &str) -> Option<Arc<ModelData>> {
    db.with_provider_as::<AnimAssets, _>(|p, db| p.model(db, guid)).unwrap_or_else(|| import_model(db, guid))
}

fn load_clip_uncached(db: &mut AssetDatabase, r: &str) -> Option<Arc<AnimationClip>> {
    if let Some((guid, sub)) = r.split_once('#') {
        // Custom importers produce no clips.
        if !is_model_guid(db, guid) {
            return None;
        }
        let model = load_model(db, guid)?;
        return model.clips.get(sub_index(sub, "anim")?).cloned();
    }
    let path = db.path_from_ref(r);
    if path.is_empty() {
        return None;
    }
    let text = files::read_text_file(db.absolute_path(&path)).ok()?;
    match serde_json::from_str::<Json>(&text) {
        Ok(j) => Some(AnimationClip::from_json(&j, &stem(&path))),
        Err(_) => {
            log_error!("Animation '{path}' is not valid JSON");
            None
        }
    }
}

/// An `.anim` file or a model clip (`"<model guid>#anim<i>"`).
pub fn load_clip(db: &mut AssetDatabase, r: &str) -> Option<Arc<AnimationClip>> {
    if r.is_empty() {
        return None;
    }
    if let Some(Some(c)) = db.with_provider_as::<AnimAssets, _>(|p, _| p.clips.get(r).cloned()) {
        return c;
    }
    let clip = load_clip_uncached(db, r);
    db.with_provider_as::<AnimAssets, _>(|p, _| p.clips.insert(r.to_owned(), clip.clone()));
    clip
}

fn load_controller_uncached(db: &AssetDatabase, r: &str) -> Option<Arc<AnimatorController>> {
    let path = db.path_from_ref(r);
    if path.is_empty() {
        return None;
    }
    let text = files::read_text_file(db.absolute_path(&path)).ok()?;
    match serde_json::from_str::<Json>(&text) {
        Ok(j) => Some(AnimatorController::from_json(&j, &stem(&path))),
        Err(_) => {
            log_error!("Animator controller '{path}' is not valid JSON");
            None
        }
    }
}

pub fn load_controller(db: &mut AssetDatabase, r: &str) -> Option<Arc<AnimatorController>> {
    if r.is_empty() {
        return None;
    }
    if let Some(Some(c)) = db.with_provider_as::<AnimAssets, _>(|p, _| p.controllers.get(r).cloned()) {
        return c;
    }
    let c = load_controller_uncached(db, r);
    db.with_provider_as::<AnimAssets, _>(|p, _| p.controllers.insert(r.to_owned(), c.clone()));
    c
}

pub fn save_clip(db: &mut AssetDatabase, r: &str, clip: &AnimationClip) -> bool {
    let path = db.path_from_ref(r);
    if path.is_empty() {
        return false;
    }
    let ok = files::write_text_file(db.absolute_path(&path), &pretty(&clip.to_json())).is_ok();
    db.with_provider_as::<AnimAssets, _>(|p, _| p.clips.remove(r));
    ok
}

pub fn save_controller(db: &mut AssetDatabase, r: &str, controller: &AnimatorController) -> bool {
    let path = db.path_from_ref(r);
    if path.is_empty() {
        return false;
    }
    let ok = files::write_text_file(db.absolute_path(&path), &pretty(&controller.to_json())).is_ok();
    db.with_provider_as::<AnimAssets, _>(|p, _| p.controllers.remove(r));
    ok
}

/// Writes an empty controller `<folder>/<name>.controller` (unique name) and returns its project path.
pub fn create_controller_asset(db: &mut AssetDatabase, folder: &str, name: &str) -> String {
    let rel = db.unique_path(folder, name, ".controller");
    let c = AnimatorController { name: name.to_owned(), ..Default::default() };
    let _ = files::write_text_file(db.absolute_path(&rel), &pretty(&c.to_json()));
    db.refresh();
    rel
}
