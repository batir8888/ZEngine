//! The project an operation works on: the asset database (GUIDs from the .meta files), scenes loaded and saved
//! through the prefab system, object addresses (`12`, `Root/Child`, `Name#2`) and asset references (`Assets/...`,
//! a 32-hex GUID, `builtin:Name`). The CLI opens one with its own database ([`Workspace::open`]); the editor attaches
//! one to its database ([`Workspace::attach`]).
//!
//! A read-only command leaves the project as it found it: the database scan writes a .meta (with a new GUID) for
//! every asset that has none yet, so those files are removed again when the workspace is dropped, and their GUIDs
//! are reported as unknown rather than as values that would not survive.

use std::collections::HashSet;
use std::ops::{Deref, DerefMut};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use zengine_assets::{AssetDatabase, AssetType, BUILTIN_MATERIALS, BUILTIN_MESHES, BUILTIN_TEXTURES, prefab};
use zengine_core::{Guid, Json, ObjectId};
use zengine_scene::{ComponentRegistry, Scene};

use super::project;
use crate::error::{CliError, CliResult, Kind, err};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    /// Leaves the project unchanged (reads and `--dry-run`).
    Read,
    /// Fails with `PROJECT_LOCKED` while an editor has the project open; keeps the .meta files it creates.
    Write,
}

/// The asset database of a workspace: its own (the CLI), or the editor's.
pub enum Db<'a> {
    Owned(Box<AssetDatabase>),
    Borrowed(&'a mut AssetDatabase),
}

impl Deref for Db<'_> {
    type Target = AssetDatabase;
    fn deref(&self) -> &AssetDatabase {
        match self {
            Db::Owned(d) => d,
            Db::Borrowed(d) => d,
        }
    }
}

impl DerefMut for Db<'_> {
    fn deref_mut(&mut self) -> &mut AssetDatabase {
        match self {
            Db::Owned(d) => d,
            Db::Borrowed(d) => d,
        }
    }
}

pub struct Workspace<'a> {
    pub root: PathBuf,
    pub db: Db<'a>,
    pub access: Access,
    /// The editor's database (the project is open in it; no lock check, no .meta bookkeeping).
    attached: bool,
    /// Project paths of assets that had no .meta (read access: their GUIDs are temporary).
    missing: HashSet<String>,
    /// .meta files the scan wrote for a read-only command; removed on drop.
    temp_metas: Vec<PathBuf>,
    /// Project paths of assets that got a .meta (write access).
    created: Vec<String>,
}

/// .meta files a writing command created when it opened the project; removed again when the command fails before
/// writing anything ([`discard_new_metas`]).
static NEW_METAS: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

/// Removes the .meta files created by [`Workspace::open`] for writing (the command failed, nothing refers to them).
pub fn discard_new_metas() {
    let metas = std::mem::take(&mut *NEW_METAS.lock().unwrap_or_else(|e| e.into_inner()));
    for m in metas {
        let _ = std::fs::remove_file(m);
    }
}

fn meta_of(p: &Path) -> PathBuf {
    let mut m = p.as_os_str().to_owned();
    m.push(".meta");
    PathBuf::from(m)
}

/// Assets below `dir` (project path `rel`) whose .meta does not exist, as the database scan sees them.
fn missing_metas(dir: &Path, rel: &str, out: &mut Vec<(PathBuf, String)>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let mut entries: Vec<_> = rd.flatten().collect();
    entries.sort_by_key(|e| e.file_name());
    for e in entries {
        let name = e.file_name().to_string_lossy().into_owned();
        let p = e.path();
        if name.is_empty() || name.starts_with('.') || name.ends_with('~') {
            continue;
        }
        if p.extension().is_some_and(|x| x == "meta" || x == "tmp") {
            continue;
        }
        let path = format!("{rel}{name}");
        let meta = meta_of(&p);
        if !meta.exists() {
            out.push((meta, path.clone()));
        }
        if e.file_type().is_ok_and(|t| t.is_dir()) {
            missing_metas(&p, &format!("{path}/"), out);
        }
    }
}

impl Workspace<'static> {
    pub fn open(root: &Path, access: Access) -> CliResult<Workspace<'static>> {
        zengine_scene::components::register_builtin_components();
        if access == Access::Write {
            project::ensure_closed(root)?;
        }
        let mut missing = Vec::new();
        let assets = root.join("Assets");
        if !meta_of(&assets).exists() {
            missing.push((meta_of(&assets), "Assets".to_string()));
        }
        missing_metas(&assets, "Assets/", &mut missing);
        for (name, dir) in zengine_project::packages::PackageManager::read_mounts(root) {
            missing_metas(&dir, &format!("Packages/{name}/"), &mut missing);
        }
        let mut db = AssetDatabase::new();
        db.set_project_root(root);
        #[cfg(feature = "modeling")]
        super::model::register_zmodel_loader();
        zengine_anim::install(&mut db);
        db.refresh();
        let mut ws = Workspace {
            root: root.to_path_buf(),
            db: Db::Owned(Box::new(db)),
            access,
            attached: false,
            missing: HashSet::new(),
            temp_metas: Vec::new(),
            created: Vec::new(),
        };
        for (meta, path) in missing {
            match access {
                Access::Read => {
                    if meta.exists() {
                        ws.temp_metas.push(meta);
                    }
                    ws.missing.insert(path);
                }
                Access::Write => {
                    if meta.exists() {
                        ws.created.push(path);
                        NEW_METAS.lock().unwrap_or_else(|e| e.into_inner()).push(meta);
                    }
                }
            }
        }
        Ok(ws)
    }
}

impl<'a> Workspace<'a> {
    /// The project open in the editor, with the editor's asset database.
    pub fn attach(root: &Path, db: &'a mut AssetDatabase) -> Workspace<'a> {
        zengine_scene::components::register_builtin_components();
        Workspace {
            root: root.to_path_buf(),
            db: Db::Borrowed(db),
            access: Access::Write,
            attached: true,
            missing: HashSet::new(),
            temp_metas: Vec::new(),
            created: Vec::new(),
        }
    }

    /// Whether this is the editor's database.
    pub fn attached(&self) -> bool {
        self.attached
    }

    /// Assets that got a .meta when the project was opened (write access), or would get one (read access).
    pub fn created_metas(&self) -> Vec<String> {
        match self.access {
            Access::Write => self.created.clone(),
            Access::Read => {
                let mut v: Vec<String> = self.missing.iter().cloned().collect();
                v.sort();
                v
            }
        }
    }

    /// Whether the asset had no .meta when the command started (its GUID is not known yet).
    pub fn meta_missing(&self, path: &str) -> bool {
        self.missing.contains(path)
    }

    /// The asset's GUID as JSON (`null` when it is only temporary).
    pub fn guid_json(&self, path: &str, guid: &str) -> Json {
        if self.meta_missing(path) { Json::Null } else { Json::from(guid) }
    }

    /// A warning about assets without .meta files (read access), for the report.
    pub fn warnings(&self) -> Vec<String> {
        if !self.created.is_empty() {
            return vec![format!("Created {} .meta file(s) (new GUIDs) for assets that had none", self.created.len())];
        }
        if self.missing.is_empty() {
            return Vec::new();
        }
        vec![format!(
            "{} file(s) and folder(s) have no .meta yet, so their GUIDs are not known (guid: null); \
             `zengine asset refresh` (or opening the project in the editor) creates them",
            self.missing.len()
        )]
    }

    pub fn absolute(&self, path: &str) -> PathBuf {
        self.db.absolute_path(path)
    }

    /// A project path from what the user typed: `Assets/...`, `Packages/...`, or a file path inside the project.
    pub fn project_path(&self, input: &str) -> String {
        let s = input.trim().replace('\\', "/");
        let s = s.trim_end_matches('/').to_string();
        if s.starts_with("Assets") || s.starts_with("Packages/") {
            return s;
        }
        let p = Path::new(input);
        if p.is_absolute() || p.exists() {
            let abs = std::path::absolute(p).unwrap_or_else(|_| p.to_path_buf());
            if let Ok(r) = abs.strip_prefix(&self.root) {
                return r.to_string_lossy().replace('\\', "/");
            }
        }
        s
    }

    /// The asset named by a project path or GUID (`#sub` asset suffix allowed).
    pub fn asset(&self, input: &str) -> CliResult<AssetRef> {
        let input = input.trim();
        if input.starts_with("builtin:") {
            return err(Kind::Usage, format!("'{input}' is a built-in asset, not a file of the project"));
        }
        let (head, sub) = match input.split_once('#') {
            Some((h, s)) => (h, s.to_owned()),
            None => (input, String::new()),
        };
        let rec = if is_guid(head) {
            self.db
                .find_by_guid(Guid::parse(head))
                .ok_or_else(|| CliError::new(Kind::NotFound, format!("No asset with GUID {head}")))?
        } else {
            let path = self.project_path(head);
            self.db.find_by_path(&path).ok_or_else(|| {
                CliError::new(
                    Kind::NotFound,
                    format!("No asset '{path}' (paths start with Assets/; see `zengine asset list`)"),
                )
            })?
        };
        Ok(AssetRef {
            path: rec.path.clone(),
            guid: rec.guid.to_string(),
            sub,
            asset_type: rec.asset_type,
            is_folder: rec.is_folder,
        })
    }

    /// A value for an asset reference field: `""` (none), `builtin:Name`, or a project asset (path or GUID, with an
    /// optional `#sub` asset) as its GUID reference. `expected` is the field's asset type ("Mesh", "Material"...).
    pub fn asset_value(&self, v: &str, expected: Option<&str>, warnings: &mut Vec<String>) -> CliResult<String> {
        if v.is_empty() {
            return Ok(String::new());
        }
        if let Some(name) = v.strip_prefix("builtin:") {
            let known: &[&str] = match expected {
                Some("Mesh") => &BUILTIN_MESHES,
                Some("Material") => &BUILTIN_MATERIALS,
                Some("Texture") => &BUILTIN_TEXTURES,
                _ => &[],
            };
            if !known.is_empty() && !known.contains(&name) {
                warnings.push(format!(
                    "'{v}' is not a built-in {}; known: {}",
                    expected.unwrap_or(""),
                    known.join(", ")
                ));
            }
            return Ok(v.to_owned());
        }
        let a = self.asset(v)?;
        if let Some(e) = expected {
            if !type_fits(e, a.asset_type, !a.sub.is_empty()) {
                warnings.push(format!("{} is a {}, the field expects a {e}", a.path, a.asset_type.name()));
            } else if e == "Mesh" && a.asset_type == AssetType::Model && a.sub.is_empty() {
                warnings.push(format!(
                    "{} is a Model asset: MeshRenderer renders its combined mesh with one material (use `prefab.instantiate` to keep all sub-meshes and materials, or pick a sub-mesh like '{}#m0.0')",
                    a.path, a.path
                ));
            }
        }
        if self.access == Access::Read && self.meta_missing(&a.path) {
            warnings.push(format!("{} has no .meta yet: the GUID shown is temporary", a.path));
        }
        Ok(a.reference())
    }

    /// The scene a command works on: `--scene` (path or GUID), else the project's start scene.
    pub fn scene_path(&self, arg: Option<&str>) -> CliResult<String> {
        let input = match arg {
            Some(a) => a.to_owned(),
            None => {
                let s = project::settings(&self.root)?.start_scene;
                if s.is_empty() {
                    return err(Kind::Usage, "The project has no start scene; pass --scene <Assets/...scene>");
                }
                s
            }
        };
        let a = self.asset(&input)?;
        if a.asset_type != AssetType::Scene {
            return err(Kind::Usage, format!("{} is not a scene ({})", a.path, a.asset_type.name()));
        }
        Ok(a.path)
    }

    /// Loads a scene; prefab instances are brought up to date with their assets, as the editor does.
    pub fn load_scene(&mut self, path: &str) -> CliResult<SceneFile> {
        let file = self.absolute(path);
        let text = zengine_core::files::read_text_file(&file)
            .map_err(|e| CliError::new(Kind::NotFound, format!("Cannot read {path}: {e}")))?;
        let doc: Json = serde_json::from_str(&text)
            .map_err(|e| CliError::new(Kind::ProjectInvalid, format!("{path} is not valid JSON: {e}")))?;
        let unknown_types = unknown_component_types(&doc);
        let mut scene = Scene::new();
        if !prefab::load_scene(&mut self.db, &mut scene, &doc) {
            return err(Kind::ProjectInvalid, format!("{path} is not a zengine.scene document"));
        }
        scene.path = path.to_owned();
        Ok(SceneFile { path: path.to_owned(), scene, unknown_types })
    }

    /// Writes the scene back (deterministic JSON, prefab overrides recorded). Refuses when the file had component
    /// types this CLI does not know: saving would drop them.
    pub fn save_scene(&mut self, f: &mut SceneFile) -> CliResult<()> {
        if !f.unknown_types.is_empty() {
            return err(
                Kind::ValidationFailed,
                format!(
                    "{} has component types this version does not know ({}); saving would lose them",
                    f.path,
                    f.unknown_types.join(", ")
                ),
            );
        }
        let doc = prefab::save_scene(&mut self.db, &mut f.scene);
        self.write_text(&f.path, &project::dump(&doc))
    }

    /// Moves a file or folder with its .meta (the GUID stays) and rescans.
    pub fn move_with_meta(&mut self, from: &str, to: &str) -> CliResult<()> {
        let (a, b) = (self.absolute(from), self.absolute(to));
        if let Some(d) = b.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        std::fs::rename(&a, &b)
            .map_err(|e| CliError::new(Kind::Internal, format!("Cannot move {from} to {to}: {e}")))?;
        let (ma, mb) = (meta_of(&a), meta_of(&b));
        if ma.exists() {
            std::fs::rename(&ma, &mb)
                .map_err(|e| CliError::new(Kind::Internal, format!("Cannot move {from}.meta: {e}")))?;
        }
        self.db.refresh();
        Ok(())
    }

    pub fn write_text(&self, path: &str, text: &str) -> CliResult<()> {
        let file = self.absolute(path);
        if let Some(d) = file.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        zengine_core::files::write_text_file(&file, text)
            .map_err(|e| CliError::new(Kind::Internal, format!("Cannot write {path}: {e}")))
    }
}

impl Drop for Workspace<'_> {
    fn drop(&mut self) {
        for m in &self.temp_metas {
            let _ = std::fs::remove_file(m);
        }
    }
}

#[derive(Clone, Debug)]
pub struct AssetRef {
    pub path: String,
    pub guid: String,
    /// Sub-asset of a model ("m0.0", "mat1", "anim0"), empty for the asset itself.
    pub sub: String,
    pub asset_type: AssetType,
    pub is_folder: bool,
}

impl AssetRef {
    /// The reference string stored in scenes and materials.
    pub fn reference(&self) -> String {
        if self.sub.is_empty() { self.guid.clone() } else { format!("{}#{}", self.guid, self.sub) }
    }
}

pub struct SceneFile {
    pub path: String,
    pub scene: Scene,
    /// Component types of the file that are not registered.
    pub unknown_types: Vec<String>,
}

/// 32 hex digits.
pub fn is_guid(s: &str) -> bool {
    s.len() == 32 && s.bytes().all(|c| c.is_ascii_hexdigit())
}

/// Whether an asset of type `t` can fill a field that expects `expected`.
fn type_fits(expected: &str, t: AssetType, sub: bool) -> bool {
    use AssetType::*;
    let ok: &[AssetType] = match expected {
        "Mesh" => &[Mesh, Model, Custom],
        "Material" => &[Material, Model, Custom],
        "Texture" => &[Texture, Model, Custom],
        "AnimationClip" => &[Animation, Model],
        "AnimatorController" => &[Controller],
        "Audio" => &[Audio],
        "Font" => &[Font],
        "StyleSheet" => &[StyleSheet],
        "VisualTreeAsset" => &[VisualTreeAsset],
        "Timeline" => &[Timeline],
        _ => return true,
    };
    ok.contains(&t) || (sub && t == Model)
}

/// Component types in a scene/prefab document that the registry does not know.
pub fn unknown_component_types(doc: &Json) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for o in doc.get("objects").and_then(Json::as_array).into_iter().flatten() {
        for c in o.get("components").and_then(Json::as_array).into_iter().flatten() {
            let ty = c.get("type").and_then(Json::as_str).unwrap_or("");
            if ty != "Transform" && !ComponentRegistry::has(ty) && !out.iter().any(|x| x == ty) {
                out.push(ty.to_owned());
            }
        }
    }
    out
}

// ------------------------------------------------------------------------------------------------ object addresses

/// Children of `parent` (roots for `None`) in sibling order.
pub fn children_of(scene: &Scene, parent: Option<ObjectId>) -> Vec<ObjectId> {
    match parent {
        None => scene.roots().to_vec(),
        Some(p) => scene.transform(p).children().to_vec(),
    }
}

/// The unique hierarchy path of an object: names joined by `/`, `#n` (1-based) on the n-th of same-named siblings.
pub fn object_path(scene: &Scene, id: ObjectId) -> String {
    let mut parts = Vec::new();
    let mut cur = Some(id);
    while let Some(g) = cur {
        let parent = scene.transform(g).parent();
        let name = scene.get(g).map(|o| o.name.clone()).unwrap_or_default();
        let same: Vec<ObjectId> =
            children_of(scene, parent).into_iter().filter(|&s| scene.get(s).is_some_and(|o| o.name == name)).collect();
        let n = same.iter().position(|&s| s == g).unwrap_or(0);
        parts.push(if n == 0 { name } else { format!("{name}#{}", n + 1) });
        cur = parent;
    }
    parts.reverse();
    parts.join("/")
}

/// An object by id (`12`) or hierarchy path (`Root/Child`, `Enemy#2`); a leading `@` is allowed.
pub fn find_object(scene: &Scene, addr: &str) -> CliResult<ObjectId> {
    let addr = addr.strip_prefix('@').unwrap_or(addr).trim();
    if let Ok(id) = addr.parse::<ObjectId>()
        && scene.get(id).is_some()
    {
        return Ok(id);
    }
    let mut parent = None;
    let mut found = None;
    for seg in addr.trim_matches('/').split('/') {
        let (name, nth) = match seg.rsplit_once('#') {
            Some((n, i)) if i.parse::<usize>().is_ok_and(|i| i >= 1) => (n, i.parse::<usize>().unwrap_or(1)),
            _ => (seg, 1),
        };
        let hit = children_of(scene, parent)
            .into_iter()
            .filter(|&c| scene.get(c).is_some_and(|o| o.name == name))
            .nth(nth - 1);
        match hit {
            Some(h) => {
                found = Some(h);
                parent = Some(h);
            }
            None => {
                return err(
                    Kind::NotFound,
                    format!(
                        "No object '{addr}' in the scene (address objects by id or path; see `zengine scene tree`)"
                    ),
                );
            }
        }
    }
    found.ok_or_else(|| CliError::new(Kind::Usage, "Empty object address"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bare_model_for_mesh_field_warns_with_guidance() {
        let dir = std::env::temp_dir().join(format!("zengine_ws_model_warn_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("Assets/Models")).unwrap();
        std::fs::write(dir.join("ProjectSettings.json"), r#"{"name":"Test"}"#).unwrap();
        std::fs::write(dir.join("Assets/Models/Rock.glb"), b"glTF").unwrap();

        let ws = Workspace::open(&dir, Access::Write).unwrap();
        let mut bare_warnings = Vec::new();
        let bare_ref = ws.asset_value("Assets/Models/Rock.glb", Some("Mesh"), &mut bare_warnings).unwrap();
        assert!(!bare_ref.is_empty());
        assert!(
            bare_warnings.iter().any(|w| w.contains("prefab.instantiate") && w.contains("#m0.0")),
            "expected actionable bare Model warning, got: {bare_warnings:?}"
        );

        let mut sub_warnings = Vec::new();
        let sub_ref = ws.asset_value("Assets/Models/Rock.glb#m0.0", Some("Mesh"), &mut sub_warnings).unwrap();
        assert!(sub_ref.ends_with("#m0.0"));
        assert!(sub_warnings.is_empty(), "sub-mesh ref should not warn: {sub_warnings:?}");

        let _ = std::fs::remove_dir_all(&dir);
    }
}
