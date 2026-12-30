//! Build asset dependency discovery, incremental file sync, directory walks, and lighting/zmodel packing.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use zengine_assets::AssetType;
use zengine_core::log_warn;
use zengine_editor_core::platform;

use super::BuildReport;

/// The report category of a file of the build (C++ `Category`).
pub(super) fn category(rel: &str) -> &'static str {
    let p = Path::new(rel);
    let e = p.extension().map(|e| format!(".{}", e.to_string_lossy().to_lowercase())).unwrap_or_default();
    let top = rel.split('/').next().unwrap_or("");
    match e.as_str() {
        ".meta" => return "Metadata",
        _ if rel.starts_with("Library/ShaderCache/") => return "Shaders",
        _ if rel.starts_with("managed/GameAssembly.") => return "Scripts",
        _ if rel.ends_with("/texture.ptex") => return "Textures",
        _ if rel.ends_with("/mesh.pmesh") || rel.ends_with("/model.pmdl") => return "Models",
        _ if top == "Library" => return "Scripts",
        _ if matches!(top, "managed" | "dotnet" | "fonts" | "dxc") || e == ".exe" => return "Engine",
        _ if top == "ProjectSettings" => return "Settings",
        _ => {}
    }
    match e.as_str() {
        ".scene" => "Scenes",
        ".prefab" => "Prefabs",
        ".png" | ".jpg" | ".jpeg" | ".tga" | ".bmp" | ".hdr" => "Textures",
        ".gltf" | ".glb" | ".fbx" | ".obj" | ".bin" => "Models",
        ".wav" | ".mp3" | ".flac" | ".ogg" => "Audio",
        ".mat" => "Materials",
        ".anim" | ".controller" => "Animation",
        ".ttf" | ".otf" => "Fonts",
        _ => "Other",
    }
}

/// Copies when the destination is missing or differs (size or time); keeps the source's time so later builds can
/// skip it (C++ `SyncFile`).
pub(super) fn sync_file(src: &Path, dst: &Path, r: &mut BuildReport) -> bool {
    let src_meta = std::fs::metadata(src).ok();
    let src_time = src_meta.as_ref().and_then(|m| m.modified().ok());
    let src_size = src_meta.as_ref().map_or(0, |m| m.len());
    if let Ok(d) = std::fs::metadata(dst)
        && d.len() == src_size
        && d.modified().ok() == src_time
        && src_time.is_some()
    {
        r.skipped += 1;
        return true;
    }
    if let Some(dir) = dst.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Err(e) = std::fs::copy(src, dst) {
        r.warnings.push(format!("Cannot copy {}: {e}", src.display()));
        return false;
    }
    if let Some(t) = src_time
        && let Ok(f) = std::fs::OpenOptions::new().write(true).open(dst)
    {
        let _ = f.set_modified(t);
    }
    r.copied += 1;
    true
}

/// Every file below `dir` (recursively); the error that stopped the walk, if any.
pub(super) fn walk_files(dir: &Path) -> (Vec<PathBuf>, Option<String>) {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let rd = match std::fs::read_dir(&d) {
            Ok(rd) => rd,
            Err(e) if d == dir && e.kind() == std::io::ErrorKind::NotFound => return (out, None),
            Err(e) => return (out, Some(e.to_string())),
        };
        let mut entries: Vec<PathBuf> = rd.filter_map(|e| e.ok().map(|e| e.path())).collect();
        entries.sort();
        for p in entries.into_iter().rev() {
            if p.is_dir() {
                stack.push(p);
            } else if p.is_file() {
                out.push(p);
            }
        }
    }
    out.sort();
    (out, None)
}

/// `p` relative to `base` with '/' separators.
/// `p` with `.` and `..` resolved lexically (glTF image URIs may climb out of the model's folder).
pub(super) fn lexical_normal(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                out.pop();
            }
            c => out.push(c),
        }
    }
    out
}

/// Removes empty directories below `dir` (skipping `Logs/`), bottom-up.
pub(super) fn remove_empty_dirs(dir: &Path) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        if !p.is_dir() {
            continue;
        }
        if p.file_name().is_some_and(|n| n == "Logs") {
            continue;
        }
        remove_empty_dirs(&p);
        let _ = std::fs::remove_dir(&p);
    }
}

/// Scans `text` for 32-hex GUIDs and `Assets/...` / `Packages/...` asset paths that exist in `db`.
pub(super) fn collect_text_asset_refs(text: &str, db: &zengine_assets::AssetDatabase, out: &mut Vec<String>) {
    let b = text.as_bytes();
    // 32-hex GUIDs (not preceded/followed by another hex digit).
    let mut i = 0;
    while i + 32 <= b.len() {
        if b[i].is_ascii_hexdigit() && (i == 0 || !b[i - 1].is_ascii_hexdigit()) {
            let mut j = i;
            while j < b.len() && b[j].is_ascii_hexdigit() {
                j += 1;
            }
            if j - i == 32
                && let Some(rec) = db.find_by_guid(zengine_core::Guid::parse(&text[i..j]))
            {
                out.push(rec.path.clone());
            }
            i = j;
        } else {
            i += 1;
        }
    }
    // Project-relative paths ("Assets/..." or "Packages/...").
    for prefix in ["Assets/", "Packages/"] {
        let mut rest = text;
        while let Some(pos) = rest.find(prefix) {
            let tail = &rest[pos..];
            let end = tail.find(['"', '\'', '\n', '\r', '\t', ')', ']', '>', ',', ';']).unwrap_or(tail.len());
            let cand = tail[..end].trim_end().replace('\\', "/");
            if db.find_by_path(&cand).is_some() {
                out.push(cand);
            }
            rest = &tail[prefix.len()..];
        }
    }
}

/// Assets reachable from build scenes, ProjectSettings, Resources/, StreamingAssets/ and shaders.
pub(super) struct BuildAssetSet {
    /// Reachable asset paths (whose GUID records and `Library/Imported/<guid>/` caches are needed).
    pub(super) paths: HashSet<String>,
    /// GUIDs of `paths`.
    pub(super) guids: HashSet<String>,
    /// External files loaded from disk by each reachable model (`model_path -> [rel paths of images/buffers]`).
    /// Only needed for models that did not produce an up-to-date `model.pmdl` cache.
    pub(super) model_externals: BTreeMap<String, Vec<String>>,
}

impl BuildAssetSet {
    /// Builds the exact allowed relative file paths under `Assets/` and `Packages/` plus the set of external
    /// model files still required by models that are not shipped as `cache_only` (`model.pmdl`).
    pub(super) fn allowed_files(&self, cached_models: &HashSet<String>) -> (HashSet<String>, HashSet<String>) {
        let mut model_external_paths: HashSet<String> = HashSet::new();
        for (model_path, exts) in &self.model_externals {
            if !cached_models.contains(model_path) {
                model_external_paths.extend(exts.iter().cloned());
            }
        }
        let mut allowed_files: HashSet<String> = HashSet::new();
        let mut used_packages: HashSet<String> = HashSet::new();
        for p in self.paths.iter().chain(&model_external_paths) {
            allowed_files.insert(p.clone());
            allowed_files.insert(format!("{p}.meta"));
            let mut cur = p.as_str();
            while let Some((parent, _)) = cur.rsplit_once('/') {
                allowed_files.insert(format!("{parent}.meta"));
                cur = parent;
            }
            if let Some(rest) = p.strip_prefix("Packages/")
                && let Some((pkg, _)) = rest.split_once('/')
            {
                used_packages.insert(pkg.to_owned());
            }
        }
        for pkg in used_packages {
            allowed_files.insert(format!("Packages/{pkg}/package.json"));
            allowed_files.insert(format!("Packages/{pkg}/package.json.meta"));
        }
        (allowed_files, model_external_paths)
    }
}

pub(super) fn is_always_included_asset(rel: &str) -> bool {
    if rel == "Assets/link.xml"
        || rel.starts_with("Assets/Resources/")
        || rel.contains("/Resources/")
        || rel.starts_with("Assets/StreamingAssets/")
    {
        return true;
    }
    let lower = rel.to_ascii_lowercase();
    matches!(
        Path::new(&lower).extension().and_then(|e| e.to_str()),
        Some("shader" | "hlsl" | "cginc" | "shadergraph" | "compute" | "vfx")
    )
}

pub(super) fn collect_build_assets(
    db: &mut zengine_assets::AssetDatabase,
    root: &Path,
    scenes: &[String],
    settings_json: &str,
) -> BuildAssetSet {
    let mut queue: Vec<String> = Vec::new();
    for s in scenes {
        queue.push(s.replace('\\', "/"));
    }
    collect_text_asset_refs(settings_json, db, &mut queue);
    let always: Vec<String> =
        db.all().iter().filter(|r| !r.is_folder && is_always_included_asset(&r.path)).map(|r| r.path.clone()).collect();
    queue.extend(always);

    let mut paths: HashSet<String> = HashSet::new();
    let mut guids: HashSet<String> = HashSet::new();
    let mut model_externals: BTreeMap<String, Vec<String>> = BTreeMap::new();

    while let Some(path) = queue.pop() {
        if !paths.insert(path.clone()) {
            continue;
        }
        let Some(rec) = db.find_by_path(&path).cloned() else { continue };
        guids.insert(rec.guid.to_string());
        let abs = db.absolute_path(&path);
        let ext = abs.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
        let is_text = rec.asset_type.is_textual()
            || matches!(ext.as_str(), "shader" | "hlsl" | "cginc" | "shadergraph" | "compute" | "vfx" | "uxml" | "uss");
        // Read textual assets at most once and feed the text to both GUID reference discovery and path/ref scanning.
        let text = if is_text { zengine_core::files::read_text_file(&abs).ok() } else { None };
        for g in db.referenced_guids_with_text(&path, text.as_deref()) {
            if let Some(dep) = db.find_by_guid(zengine_core::Guid::parse(&g)).map(|r| r.path.clone())
                && !paths.contains(&dep)
            {
                queue.push(dep);
            }
        }
        if let Some(text) = &text {
            let mut extra = Vec::new();
            collect_text_asset_refs(text, db, &mut extra);
            for dep in extra {
                if !paths.contains(&dep) {
                    queue.push(dep);
                }
            }
        }
        if rec.asset_type == AssetType::Model {
            let mut exts = Vec::new();
            for ext_path in zengine_anim::model_externals(&abs) {
                let norm = lexical_normal(&ext_path);
                if let Ok(rel) = norm.strip_prefix(root) {
                    exts.push(rel.to_string_lossy().replace('\\', "/"));
                }
            }
            if !exts.is_empty() {
                model_externals.insert(path.clone(), exts);
            }
        }
    }

    BuildAssetSet { paths, guids, model_externals }
}

pub(super) fn rel_path(p: &Path, base: &Path) -> String {
    p.trim_prefix(base).to_string_lossy().replace('\\', "/")
}

/// The extension of a file, or of the asset a .meta file belongs to (lowercase, with the dot).
/// The baked lighting file `src` (asset path `rel`) in the packed form builds ship: BC6H UF16 lightmaps on desktop
/// (`Library/BuildLighting/bc6h/`) or planar half floats for web (`Library/BuildLighting/`), deflated; None for
/// other files and for one that is packed already or unreadable (it goes as it is).
pub(super) fn packed_lighting(src: &Path, root: &Path, rel: &str, bc6h: bool) -> Option<PathBuf> {
    if !rel.to_ascii_lowercase().ends_with(".lighting") {
        return None;
    }
    let staged = if bc6h {
        root.join("Library").join("BuildLighting").join("bc6h").join(rel)
    } else {
        root.join("Library").join("BuildLighting").join(rel)
    };
    let modified = |p: &Path| std::fs::metadata(p).and_then(|m| m.modified()).ok();
    let is_v3 = |p: &Path| -> bool {
        use std::io::Read;
        let mut magic = [0u8; 8];
        std::fs::File::open(p)
            .is_ok_and(|mut f| f.read_exact(&mut magic).is_ok() && magic == *zengine_gi::data::PACKED_MAGIC_V3)
    };
    if let (Some(s), Some(t)) = (modified(src), modified(&staged))
        && t >= s
        && is_v3(&staged)
    {
        return Some(staged); // packed by an earlier build
    }
    let bytes = std::fs::read(src).ok()?;
    if zengine_gi::data::is_packed_magic(&bytes) {
        return None;
    }
    let Some(data) = zengine_gi::LightingData::from_bytes(&bytes) else {
        log_warn!("Build: {rel} is not lighting data, copied as it is");
        return None;
    };
    let packed = if bc6h {
        data.to_packed_bc6h(|texels, w, h| zengine_basisu_encode::encode_bc6h(texels, w, h, 1))
    } else {
        data.to_packed()
    };
    std::fs::create_dir_all(staged.parent()?).ok()?;
    std::fs::write(&staged, packed).ok()?;
    Some(staged)
}

/// Compiles an editable `.zmodel` source file into a compact GLB binary cached in `Library/BuildModels/`
/// so shipped desktop and web players load it with `zengine-anim`'s GLB reader without linking `zengine-model`.
pub(super) fn packed_zmodel(src: &Path, root: &Path, rel: &str) -> Option<PathBuf> {
    if !rel.to_ascii_lowercase().ends_with(".zmodel") {
        return None;
    }
    let staged = root.join("Library").join("BuildModels").join(rel);
    let modified = |p: &Path| std::fs::metadata(p).and_then(|m| m.modified()).ok();
    if let (Some(s), Some(t)) = (modified(src), modified(&staged))
        && t >= s
    {
        return Some(staged);
    }
    let doc = match zengine_model::ModelDocument::load_file(src) {
        Ok(d) => d,
        Err(e) => {
            log_warn!("Build: failed to load .zmodel {rel}: {e}");
            return None;
        }
    };
    let glb = match zengine_model::glb::export_glb_bytes(&doc) {
        Ok(b) => b,
        Err(e) => {
            log_warn!("Build: failed to compile .zmodel {rel} to GLB: {e}");
            return None;
        }
    };
    std::fs::create_dir_all(staged.parent()?).ok()?;
    std::fs::write(&staged, glb).ok()?;
    Some(staged)
}

pub(super) fn inner_ext(p: &Path) -> String {
    let ext = |p: &Path| p.extension().map(|e| format!(".{}", e.to_string_lossy().to_lowercase())).unwrap_or_default();
    let e = ext(p);
    if e == ".meta" { p.file_stem().map(|s| ext(Path::new(s))).unwrap_or_default() } else { e }
}

/// "YYYY-MM-DD HH:MM:SS" (local time).
pub(super) fn now_text() -> String {
    let secs = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
    platform::local_time_text(secs, "%Y-%m-%d %H:%M:%S")
}
