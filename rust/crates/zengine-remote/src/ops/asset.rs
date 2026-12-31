//! Asset methods (`asset.*`): the asset database: listing, .meta and import settings, creating, moving and deleting
//! assets with their .meta (GUIDs kept), references, materials and asset packages.

use std::path::{Path, PathBuf};

use serde_json::{Map, json};
use zengine_assets::{AssetType, Material, TextureImportSettings, prefab};
use zengine_core::Json;
use zengine_scene::{Scene, SceneSerializer};

use super::project::{self, dump, read_json, same_value};
use super::workspace::{AssetRef, Workspace};
use super::{Params, glob};
use crate::error::{CliError, CliResult, Kind, err};
use crate::report::Report;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AssetKind {
    Folder,
    Material,
    Scene,
    Prefab,
    Script,
    Shader,
    Shadergraph,
    Compute,
    Controller,
    Animation,
    Pipeline,
    Text,
    ScriptableObject,
}

impl AssetKind {
    pub fn parse(s: &str) -> CliResult<AssetKind> {
        Ok(match s {
            "folder" => AssetKind::Folder,
            "material" => AssetKind::Material,
            "scene" => AssetKind::Scene,
            "prefab" => AssetKind::Prefab,
            "script" => AssetKind::Script,
            "shader" => AssetKind::Shader,
            "shadergraph" => AssetKind::Shadergraph,
            "compute" => AssetKind::Compute,
            "controller" => AssetKind::Controller,
            "animation" => AssetKind::Animation,
            "pipeline" | "render-pipeline" | "rpipeline" => AssetKind::Pipeline,
            "text" => AssetKind::Text,
            "scriptable-object" | "config" => AssetKind::ScriptableObject,
            _ => {
                return err(
                    Kind::Usage,
                    format!(
                        "Unknown asset kind '{s}' (folder, material, scene, prefab, script, shader, shadergraph, \
                         compute, controller, animation, pipeline, text, scriptable-object)"
                    ),
                );
            }
        })
    }
}

/// Runs an `asset.*` method.
pub fn run(ws: &mut Workspace, method: &str, p: &Params) -> CliResult<Report> {
    let dry = p.bool("dryRun");
    match method {
        "asset.list" => list(ws, p.opt_str("type"), p.opt_str("path")),
        "asset.info" => info(ws, p.str("asset")?),
        "asset.refresh" => refresh(ws, dry),
        "asset.create" => {
            let kind = AssetKind::parse(p.str("kind")?)?;
            create(ws, kind, p.str("path")?, p.obj("props"), p.opt_str("class"), dry)
        }
        "asset.move" => {
            let a = movable(ws, p.str("src")?)?;
            let dst = ws.project_path(p.str("dst")?);
            let dst = if ws.absolute(&dst).is_dir() { format!("{dst}/{}", file_name(&a.path)) } else { dst };
            move_asset(ws, &a, &dst, dry)
        }
        "asset.rename" => {
            let a = movable(ws, p.str("asset")?)?;
            let name = p.str("name")?;
            if name.is_empty() || name.contains('/') || name.contains('\\') {
                return err(Kind::Usage, format!("'{name}' is not a file name"));
            }
            let ext = if a.is_folder { String::new() } else { extension(&a.path) };
            let dst = format!("{}/{name}{ext}", parent(&a.path));
            move_asset(ws, &a, &dst, dry)
        }
        "asset.duplicate" => duplicate(ws, p.str("asset")?, p.opt_str("dst"), dry),
        "scripts.new" => new_script(ws, p.str("name")?, p.opt_str("template"), p.opt_str("dir"), dry),
        "asset.delete" => delete(ws, p.str("asset")?, p.bool("force"), dry),
        "asset.refs" => {
            let a = ws.asset(p.str("asset")?)?;
            let refs = references(ws, &a);
            let human = if refs.is_empty() { format!("Nothing references {}", a.path) } else { refs.join("\n") };
            Ok(Report::new(json!({"asset": a.path, "references": refs})).human(human).warnings(ws.warnings()))
        }
        "asset.deps" => {
            let a = ws.asset(p.str("asset")?)?;
            let mut deps = ws.db.dependencies(&a.path, p.bool("recursive"));
            deps.retain(|d| d != &a.path);
            let missing = missing_refs(ws, &a.path);
            let human =
                if deps.is_empty() { format!("{} references no other assets", a.path) } else { deps.join("\n") };
            Ok(Report::new(json!({"asset": a.path, "dependencies": deps, "missing": missing}))
                .human(human)
                .warnings(ws.warnings()))
        }
        "asset.importSettings.get" => {
            let a = ws.asset(p.str("asset")?)?;
            let (settings, defaults) = importer(ws, &a);
            let human = serde_json::to_string_pretty(&settings).unwrap_or_default();
            Ok(Report::new(
                json!({"asset": a.path, "type": a.asset_type.name(), "importer": settings, "defaults": defaults}),
            )
            .human(human)
            .warnings(ws.warnings()))
        }
        "asset.importSettings.set" => {
            let given = p
                .obj("settings")
                .ok_or_else(|| CliError::new(Kind::Usage, "The import settings must be a JSON object"))?;
            import_settings_set(ws, p.str("asset")?, given, p.bool("replace"), dry)
        }
        "asset.material.set" => {
            let values = p.obj("props").cloned().unwrap_or_default();
            material_set(ws, p.str("material")?, &values, p.bool("force"), dry)
        }
        "asset.material.shader" => {
            let mut values = Map::new();
            values.insert("shader".into(), Json::String(p.str("shader")?.to_owned()));
            material_set(ws, p.str("material")?, &values, false, dry)
        }
        "asset.exportPackage" => export_package(ws, Path::new(p.str("out")?), &p.strs("paths"), p.bool("deps")),
        "asset.importPackage" => import_package(ws, Path::new(p.str("file")?), dry),
        _ => err(Kind::NotFound, format!("Unknown method '{method}'")),
    }
}

// ------------------------------------------------------------------------------------------------ paths

fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

fn parent(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(d, _)| d)
}

/// ".ext" (as written), empty when none.
fn extension(path: &str) -> String {
    Path::new(file_name(path)).extension().map(|e| format!(".{}", e.display())).unwrap_or_default()
}

fn stem(path: &str) -> String {
    Path::new(file_name(path)).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
}

/// A path for a new asset: below Assets/, not taken.
fn new_path(ws: &Workspace, path: &str) -> CliResult<String> {
    if !path.starts_with("Assets/") || path.contains("..") {
        return err(Kind::Usage, format!("'{path}': assets live below Assets/"));
    }
    if ws.absolute(path).exists() {
        return err(Kind::AlreadyExists, format!("{path} already exists"));
    }
    Ok(path.to_owned())
}

/// An asset of Assets/ that may be moved, renamed or deleted.
fn movable(ws: &Workspace, input: &str) -> CliResult<AssetRef> {
    let a = ws.asset(input)?;
    if a.path == "Assets" || !a.path.starts_with("Assets/") {
        return err(Kind::Usage, format!("{} cannot be moved or deleted (only assets below Assets/)", a.path));
    }
    if !a.sub.is_empty() {
        return err(Kind::Usage, "A sub-asset is part of its model; name the model file");
    }
    Ok(a)
}

/// Every asset (not folder) at or below `a`.
fn files_of(ws: &Workspace, a: &AssetRef) -> Vec<String> {
    if !a.is_folder {
        return vec![a.path.clone()];
    }
    let prefix = format!("{}/", a.path);
    ws.db.all().iter().filter(|r| !r.is_folder && r.path.starts_with(&prefix)).map(|r| r.path.clone()).collect()
}

/// Assets outside `a` that reference it (or, for a folder, anything inside it).
fn references(ws: &mut Workspace, a: &AssetRef) -> Vec<String> {
    let inside = files_of(ws, a);
    let prefix = format!("{}/", a.path);
    let mut out = std::collections::BTreeSet::new();
    for f in &inside {
        for r in ws.db.find_references(f) {
            if r != a.path && !r.starts_with(&prefix) {
                out.insert(r);
            }
        }
    }
    out.into_iter().collect()
}

/// GUIDs an asset mentions that are not in the project.
fn missing_refs(ws: &mut Workspace, path: &str) -> Vec<String> {
    ws.db
        .referenced_guids(path)
        .into_iter()
        .filter(|g| ws.db.find_by_guid(zengine_core::Guid::parse(g)).is_none())
        .collect()
}

// ------------------------------------------------------------------------------------------------ list, info, refresh

/// Whether `filter` ("material", "Animator Controller", "controller"...) names the type `t`.
fn type_matches(filter: &str, t: AssetType) -> bool {
    let norm = |s: &str| s.chars().filter(|c| c.is_alphanumeric()).collect::<String>().to_ascii_lowercase();
    let f = norm(filter);
    if f == norm(t.name()) {
        return true;
    }
    let aliases: &[(&str, AssetType)] = &[
        ("controller", AssetType::Controller),
        ("clip", AssetType::Animation),
        ("compute", AssetType::ComputeShader),
        ("asmdef", AssetType::AssemblyDefinition),
        ("mixer", AssetType::AudioMixer),
        ("uxml", AssetType::VisualTreeAsset),
        ("uss", AssetType::StyleSheet),
        ("palette", AssetType::TilePalette),
        ("config", AssetType::ScriptableObject),
        ("asset", AssetType::ScriptableObject),
    ];
    aliases.iter().any(|(a, at)| *a == f && *at == t)
}

const ALL_TYPES: [AssetType; 26] = [
    AssetType::Folder,
    AssetType::Scene,
    AssetType::Prefab,
    AssetType::Mesh,
    AssetType::Texture,
    AssetType::Material,
    AssetType::Script,
    AssetType::Shader,
    AssetType::Audio,
    AssetType::Text,
    AssetType::Animation,
    AssetType::Controller,
    AssetType::Font,
    AssetType::Model,
    AssetType::AssemblyDefinition,
    AssetType::AudioMixer,
    AssetType::InputActions,
    AssetType::Custom,
    AssetType::ComputeShader,
    AssetType::Timeline,
    AssetType::Tile,
    AssetType::TilePalette,
    AssetType::VisualTreeAsset,
    AssetType::StyleSheet,
    AssetType::ScriptableObject,
    AssetType::Unknown,
];

fn list(ws: &Workspace, ty: Option<&str>, path: Option<&str>) -> CliResult<Report> {
    if let Some(t) = ty
        && !ALL_TYPES.iter().any(|&x| type_matches(t, x))
    {
        let names: Vec<&str> = ALL_TYPES.iter().map(|t| t.name()).collect();
        return err(Kind::Usage, format!("Unknown asset type '{t}'; types: {}", names.join(", ")));
    }
    let pattern = path.map(|p| ws.project_path(p));
    let mut assets = Vec::new();
    let mut human = String::new();
    for r in ws.db.all() {
        if r.path == "Assets" || r.path == "Packages" {
            continue;
        }
        if ty.is_some_and(|t| !type_matches(t, r.asset_type)) {
            continue;
        }
        if let Some(p) = &pattern {
            let hit = if p.contains(['*', '?']) {
                glob(p, &r.path)
            } else {
                r.path.eq_ignore_ascii_case(p)
                    || r.path.to_ascii_lowercase().starts_with(&format!("{}/", p.to_ascii_lowercase()))
            };
            if !hit {
                continue;
            }
        }
        let guid = r.guid.to_string();
        let g = ws.guid_json(&r.path, &guid);
        human += &format!("{:<32} {:<20} {}\n", g.as_str().unwrap_or("(no .meta)"), r.asset_type.name(), r.path);
        assets.push(json!({"path": r.path, "guid": g, "type": r.asset_type.name(), "folder": r.is_folder}));
    }
    human += &format!("{} asset(s)", assets.len());
    Ok(Report::new(json!({"assets": assets})).human(human).warnings(ws.warnings()))
}

/// The importer settings stored in the .meta (or null), and the defaults the importer uses without them.
fn importer(ws: &Workspace, a: &AssetRef) -> (Json, Json) {
    let stored = ws.db.importer_settings(&a.path).unwrap_or(Json::Null);
    let defaults = match a.asset_type {
        AssetType::Texture => TextureImportSettings::default().to_json(),
        AssetType::Model => zengine_anim::ModelImportSettings::default().to_json(),
        _ => Json::Null,
    };
    (stored, defaults)
}

fn info(ws: &mut Workspace, input: &str) -> CliResult<Report> {
    let a = ws.asset(input)?;
    let abs = ws.absolute(&a.path);
    let meta_file = PathBuf::from(format!("{}.meta", abs.display()));
    let meta = if ws.meta_missing(&a.path) { Json::Null } else { read_json(&meta_file).unwrap_or(Json::Null) };
    let (importer, defaults) = importer(ws, &a);
    let mut m = Map::new();
    m.insert("path".into(), json!(a.path));
    m.insert("guid".into(), ws.guid_json(&a.path, &a.guid));
    m.insert("type".into(), json!(a.asset_type.name()));
    m.insert("folder".into(), json!(a.is_folder));
    m.insert("bytes".into(), json!(std::fs::metadata(&abs).map(|x| x.len()).unwrap_or(0)));
    m.insert("meta".into(), meta);
    m.insert("importer".into(), importer);
    if !defaults.is_null() {
        m.insert("importerDefaults".into(), defaults);
    }
    let shown = if ws.meta_missing(&a.path) { "(no .meta yet)".to_string() } else { a.guid.clone() };
    let mut human = format!("{}\n  guid: {shown}\n  type: {}\n", a.path, a.asset_type.name());
    match a.asset_type {
        AssetType::Folder => {
            let n = files_of(ws, &a).len();
            m.insert("assets".into(), json!(n));
            human += &format!("  assets inside: {n}\n");
        }
        AssetType::Model => {
            if let Some(model) = zengine_anim::load_model(&mut ws.db, &a.guid) {
                let g = &a.guid;
                let meshes: Vec<Json> = model
                    .meshes
                    .iter()
                    .enumerate()
                    .flat_map(|(i, mesh)| {
                        let whole = mesh.shared_skin().then(|| json!({"ref": format!("{g}#m{i}"), "name": mesh.name}));
                        whole.into_iter().chain(
                            (0..mesh.primitives.len())
                                .map(move |j| json!({"ref": format!("{g}#m{i}.{j}"), "name": mesh.name})),
                        )
                    })
                    .collect();
                let materials: Vec<Json> = model
                    .materials
                    .iter()
                    .enumerate()
                    .map(|(i, mat)| json!({"ref": format!("{g}#mat{i}"), "name": mat.as_ref().map(|x| x.name.clone())}))
                    .collect();
                let textures: Vec<Json> =
                    (0..model.textures.len()).map(|i| json!({"ref": format!("{g}#tex{i}")})).collect();
                let clips: Vec<Json> = model
                    .clips
                    .0
                    .iter()
                    .enumerate()
                    .filter_map(|(i, c)| c.as_ref().map(|c| json!({"ref": format!("{g}#anim{i}"), "name": c.name})))
                    .collect();
                human += &format!(
                    "  meshes: {}, materials: {}, textures: {}, clips: {}, nodes: {}\n",
                    meshes.len(),
                    materials.len(),
                    textures.len(),
                    clips.len(),
                    model.nodes.len()
                );
                m.insert(
                    "subAssets".into(),
                    json!({"meshes": meshes, "materials": materials, "textures": textures, "clips": clips}),
                );
                m.insert("nodes".into(), json!(model.nodes.len()));
            }
        }
        AssetType::Prefab => {
            let base = prefab::base_of(&mut ws.db, &a.guid);
            let nested: Vec<String> =
                prefab::nested_of(&mut ws.db, &a.guid).iter().map(|r| ws.db.path_from_ref(r)).collect();
            let base_path = ws.db.path_from_ref(&base);
            if !base.is_empty() {
                human += &format!("  variant of: {base_path}\n");
            }
            m.insert("variantOf".into(), if base.is_empty() { Json::Null } else { json!(base_path) });
            m.insert("nested".into(), json!(nested));
        }
        AssetType::Material => {
            m.insert("material".into(), read_json(&abs).unwrap_or(Json::Null));
        }
        AssetType::RenderPipeline => {
            m.insert("pipeline".into(), read_json(&abs).unwrap_or(Json::Null));
        }
        _ => {}
    }
    if !a.is_folder {
        let deps = ws.db.dependencies(&a.path, false);
        human += &format!("  references: {}\n", deps.len());
        m.insert("dependencies".into(), json!(deps));
    }
    Ok(Report::new(Json::Object(m)).human(human).warnings(ws.warnings()))
}

fn refresh(ws: &Workspace, dry_run: bool) -> CliResult<Report> {
    let created = ws.created_metas();
    let assets = ws.db.all().len();
    let human = if created.is_empty() {
        format!("{assets} assets; every asset has a .meta")
    } else if dry_run {
        format!("(dry run) {} .meta file(s) would be created:\n{}", created.len(), created.join("\n"))
    } else {
        format!("Created {} .meta file(s):\n{}", created.len(), created.join("\n"))
    };
    Ok(Report::new(json!({"assets": assets, "createdMetas": created, "dryRun": dry_run})).human(human))
}

// ------------------------------------------------------------------------------------------------ create

const UNLIT_SHADER: &str = r#"Shader "Custom/#NAME#"
Properties {
    _Color ("Color", Color) = (1, 1, 1, 1)
    _MainTex ("Texture", 2D) = "white" {}
}
Cull Back
HLSLPROGRAM
#pragma vertex vert
#pragma fragment frag
#include "ZEngine.hlsl"

struct V2F {
    float4 pos : SV_POSITION;
    float2 uv : TEXCOORD0;
};

V2F vert(ZEngineAttributes v) {
    V2F o;
    o.pos = ZEngineObjectToClip(v.positionOS);
    o.uv = TRANSFORM_TEX(v.uv, _MainTex);
    return o;
}

float4 frag(V2F i) : SV_Target {
    return _MainTex.Sample(sampler_MainTex, i.uv) * _Color;
}
ENDHLSL
"#;

const COMPUTE_SHADER: &str = r#"#pragma kernel CSMain

RWTexture2D<float4> Result;

[numthreads(8, 8, 1)]
void CSMain(uint3 id : SV_DispatchThreadID) {
    Result[id.xy] = float4((id.x & 15) / 15.0, (id.y & 15) / 15.0, 0.0, 1.0);
}
"#;

/// The command-line key of a script template: "MonoBehaviour Script" -> monobehaviour, "Edit Mode Test Script" ->
/// edit-mode-test, "C# Interface" -> interface.
fn template_key(menu: &str) -> String {
    let m = menu.to_ascii_lowercase().replace("c#", "");
    let m = m.trim().trim_end_matches(" script").trim();
    m.split_whitespace().collect::<Vec<_>>().join("-")
}

fn key_of(t: &zengine_script::ScriptTemplate) -> String {
    template_key(&t.menu)
}

/// `scripts new`: a script (or assembly definition) from a template of Create > Scripting, named `name`.
fn new_script(
    ws: &mut Workspace,
    name: &str,
    template: Option<&str>,
    dir: Option<&str>,
    dry_run: bool,
) -> CliResult<Report> {
    let templates = zengine_script::script_templates(&ws.root);
    let wanted = template.unwrap_or("monobehaviour");
    let squash = |s: &str| s.to_ascii_lowercase().replace(['-', '_', ' '], "");
    let Some(t) = templates
        .iter()
        .find(|t| squash(&template_key(&t.menu)) == squash(wanted) || t.menu.eq_ignore_ascii_case(wanted))
    else {
        let keys: Vec<String> = templates.iter().map(|t| template_key(&t.menu)).collect();
        return err(Kind::NotFound, format!("No script template '{wanted}' (templates: {})", keys.join(", ")));
    };
    let valid = !name.is_empty()
        && !name.starts_with(|c: char| c.is_ascii_digit())
        && name.chars().all(|c| c.is_alphanumeric() || c == '_' || (t.extension != ".cs" && c == '.'));
    if !valid {
        return err(
            Kind::Usage,
            format!("'{name}' is not a valid {} name", if t.extension == ".cs" { "class" } else { "file" }),
        );
    }
    // Edit Mode tests live in editor code (an Editor folder): elsewhere they would be Play Mode tests.
    let default_dir = match key_of(t).as_str() {
        "edit-mode-test" => "Assets/Editor/Tests",
        "play-mode-test" => "Assets/Tests",
        _ => "Assets/Scripts",
    };
    let folder = ws.project_path(dir.unwrap_or(default_dir)).trim_end_matches('/').to_owned();
    if !(folder == "Assets" || folder.starts_with("Assets/")) || folder.contains("..") {
        return err(Kind::Usage, format!("'{folder}': scripts live below Assets/"));
    }
    let path = new_path(ws, &format!("{folder}/{name}{}", t.extension))?;
    let key = key_of(t);
    if !dry_run {
        std::fs::create_dir_all(ws.absolute(&folder))
            .map_err(|e| CliError::new(Kind::Internal, format!("Cannot create {folder}: {e}")))?;
        ws.db.refresh();
        let made = zengine_script::create_from_template(&mut ws.db, t, &folder, name);
        if made != path {
            ws.move_with_meta(&made, &path)?;
        }
    }
    let guid = if dry_run { Json::Null } else { json!(ws.db.ref_from_path(&path)) };
    Ok(Report::new(json!({"path": path, "guid": guid, "template": key, "class": name, "dryRun": dry_run}))
        .human(format!("{}Created {path} ({})", if dry_run { "(dry run) " } else { "" }, t.menu))
        .warnings(ws.warnings()))
}

fn merge_json_object(dst: &mut Json, patch: &Map<String, Json>) {
    let Some(dst_obj) = dst.as_object_mut() else { return };
    for (k, v) in patch {
        if let (Some(dst_sub), Some(patch_sub)) = (dst_obj.get_mut(k), v.as_object())
            && dst_sub.is_object()
        {
            merge_json_object(dst_sub, patch_sub);
        } else {
            dst_obj.insert(k.clone(), v.clone());
        }
    }
}

fn kind_ext(kind: AssetKind) -> &'static str {
    match kind {
        AssetKind::Folder => "",
        AssetKind::Material => ".mat",
        AssetKind::Scene => ".scene",
        AssetKind::Prefab => ".prefab",
        AssetKind::Script => ".cs",
        AssetKind::Shader => ".shader",
        AssetKind::Shadergraph => ".shadergraph",
        AssetKind::Compute => ".compute",
        AssetKind::Controller => ".controller",
        AssetKind::Animation => ".anim",
        AssetKind::Pipeline => ".rpipeline",
        AssetKind::Text => ".txt",
        AssetKind::ScriptableObject => ".asset",
    }
}

fn create(
    ws: &mut Workspace,
    kind: AssetKind,
    input: &str,
    props: Option<&Map<String, Json>>,
    class: Option<&str>,
    dry_run: bool,
) -> CliResult<Report> {
    let mut path = ws.project_path(input);
    let ext = kind_ext(kind);
    if !ext.is_empty() && extension(&path).is_empty() {
        path += ext;
    }
    let path = new_path(ws, &path)?;
    if props.is_some() && !matches!(kind, AssetKind::Material | AssetKind::Pipeline | AssetKind::ScriptableObject) {
        return err(Kind::Usage, "--props is for materials, pipelines, and scriptable-object assets");
    }
    if class.is_some() != (kind == AssetKind::ScriptableObject) {
        return err(Kind::Usage, "--class is required for scriptable-object assets (and only for them)");
    }
    let name = stem(&path);
    let folder = parent(&path).to_owned();
    let mut warnings = ws.warnings();
    // Contents first: a bad --props fails before anything is written.
    let text = match kind {
        AssetKind::Folder | AssetKind::Script | AssetKind::Controller => None,
        AssetKind::Material => {
            let mut j = Material { name: name.clone(), ..Default::default() }.to_json();
            if let Some(values) = props {
                j = apply_material(ws, j, &name, values, false, &mut warnings)?.0;
            }
            Some(dump(&j))
        }
        AssetKind::Scene => {
            let mut s = Scene::new();
            s.name = name.clone();
            let cam = s.create("Main Camera", None);
            if let Some(o) = s.get_mut(cam) {
                o.tag = "MainCamera".into();
            }
            s.transform_mut(cam).local_position = zengine_math::Vec3::new(0.0, 1.5, -6.0);
            s.add_component(cam, "Camera");
            let sun = s.create("Directional Light", None);
            s.transform_mut(sun).local_rotation = zengine_math::Quat::euler(zengine_math::Vec3::new(50.0, -30.0, 0.0));
            s.add_component(sun, "Light");
            Some(dump(&SceneSerializer::save(&s)))
        }
        AssetKind::Prefab => {
            let mut s = Scene::new();
            let root = s.create(&name, None);
            Some(dump(&SceneSerializer::save_subtree(&s, root, false)))
        }
        AssetKind::Shader => Some(UNLIT_SHADER.replace("#NAME#", &name)),
        AssetKind::Compute => Some(COMPUTE_SHADER.to_owned()),
        AssetKind::Shadergraph => {
            let mut g = zengine_render::shadergraph::ShaderGraph::new_graph(false);
            g.target = "Lit".into();
            Some(dump(&g.to_json()))
        }
        AssetKind::Animation => {
            Some(dump(&zengine_anim::AnimationClip { name: name.clone(), ..Default::default() }.to_json()))
        }
        AssetKind::Pipeline => {
            let mut doc = zengine_render::RenderPipelineAsset { name: name.clone(), ..Default::default() }.to_json();
            if let Some(values) = props {
                merge_json_object(&mut doc, values);
            }
            let normalized = zengine_render::RenderPipelineAsset::from_json(&doc).unwrap_or_default().to_json();
            Some(dump(&normalized))
        }
        AssetKind::Text => Some(String::new()),
        AssetKind::ScriptableObject => {
            // Fields not given keep the class's defaults (the class is only known when the scripts run).
            let fields = match props {
                None => Json::Object(Map::new()),
                Some(m) => super::props::convert_raw(ws, &Scene::new(), &Json::Object(m.clone()), true, &mut warnings),
            };
            warnings.push(format!(
                "The class {} and its fields are not checked offline (they are only known when the scripts run)",
                class.unwrap_or_default()
            ));
            Some(dump(&json!({"scriptType": class.unwrap_or_default(), "fields": fields})))
        }
    };
    if !dry_run {
        let _ = std::fs::create_dir_all(ws.absolute(&folder));
        let made = match (kind, text) {
            (AssetKind::Folder, _) => {
                std::fs::create_dir_all(ws.absolute(&path))
                    .map_err(|e| CliError::new(Kind::Internal, format!("Cannot create {path}: {e}")))?;
                ws.db.refresh();
                path.clone()
            }
            (AssetKind::Script, _) => zengine_script::templates::create_script_asset(&mut ws.db, &folder, &name),
            (AssetKind::Controller, _) => zengine_anim::create_controller_asset(&mut ws.db, &folder, &name),
            (_, Some(t)) => {
                ws.write_text(&path, &t)?;
                ws.db.refresh();
                path.clone()
            }
            (_, None) => return err(Kind::Internal, format!("No template for {path}")),
        };
        if made != path {
            ws.move_with_meta(&made, &path)?;
        }
    }
    let guid = if dry_run { Json::Null } else { json!(ws.db.ref_from_path(&path)) };
    let human = format!("{}Created {path}", if dry_run { "(dry run) " } else { "" });
    Ok(Report::new(
        json!({"path": path, "guid": guid, "kind": format!("{kind:?}").to_ascii_lowercase(), "dryRun": dry_run}),
    )
    .human(human)
    .warnings(warnings))
}

// ------------------------------------------------------------------------------------------------ move, duplicate, delete

/// Rewrites startScene / buildScenes entries at or below `from` to `to` (None: reports those that would break).
fn fix_scene_settings(root: &Path, from: &str, to: Option<&str>, dry_run: bool) -> CliResult<Vec<String>> {
    let mut doc = project::read_settings_json(root)?;
    let moved = |p: &str| p == from || p.starts_with(&format!("{from}/"));
    let mut touched = Vec::new();
    if let Some(s) = doc.get_mut("startScene")
        && let Some(v) = s.as_str().map(str::to_owned)
        && moved(&v)
    {
        touched.push(format!("startScene: {v}"));
        if let Some(t) = to {
            *s = json!(format!("{t}{}", &v[from.len()..]));
        }
    }
    for b in doc.get_mut("buildScenes").and_then(Json::as_array_mut).into_iter().flatten() {
        if let Some(p) = b.get_mut("path")
            && let Some(v) = p.as_str().map(str::to_owned)
            && moved(&v)
        {
            touched.push(format!("buildScenes: {v}"));
            if let Some(t) = to {
                *p = json!(format!("{t}{}", &v[from.len()..]));
            }
        }
    }
    if to.is_some() && !touched.is_empty() && !dry_run {
        zengine_core::files::write_text_file(project::settings_path(root), &dump(&doc))
            .map_err(|e| CliError::new(Kind::Internal, format!("Cannot write ProjectSettings.json: {e}")))?;
    }
    Ok(touched)
}

fn move_asset(ws: &mut Workspace, a: &AssetRef, dst: &str, dry_run: bool) -> CliResult<Report> {
    let dst = new_path(ws, dst)?;
    if dst == a.path || dst.starts_with(&format!("{}/", a.path)) {
        return err(Kind::Usage, format!("Cannot move {} into itself", a.path));
    }
    let mut warnings = ws.warnings();
    if !a.is_folder && AssetType::from_extension(&extension(&dst)) != a.asset_type {
        warnings.push(format!(
            "The new extension makes it a {} (was {})",
            AssetType::from_extension(&extension(&dst)).name(),
            a.asset_type.name()
        ));
    }
    if !dry_run {
        ws.move_with_meta(&a.path, &dst)?;
    }
    let settings = fix_scene_settings(&ws.root, &a.path, Some(&dst), dry_run)?;
    if !settings.is_empty() {
        warnings.push(format!("Updated the scene lists of ProjectSettings.json: {}", settings.join(", ")));
    }
    let human = format!("{}Moved {} to {dst} (GUID {})", if dry_run { "(dry run) " } else { "" }, a.path, a.guid);
    Ok(Report::new(json!({"from": a.path, "path": dst, "guid": ws.guid_json(&a.path, &a.guid), "settings": settings, "dryRun": dry_run}))
        .human(human)
        .warnings(warnings))
}

fn duplicate(ws: &mut Workspace, input: &str, dst: Option<&str>, dry_run: bool) -> CliResult<Report> {
    let a = movable(ws, input)?;
    if a.is_folder {
        return err(Kind::Usage, "Folders cannot be duplicated; duplicate the assets inside");
    }
    let target = match dst {
        Some(d) => {
            let mut d = ws.project_path(d);
            if ws.absolute(&d).is_dir() {
                d = format!("{d}/{}", file_name(&a.path));
            }
            Some(new_path(ws, &d)?)
        }
        None => None,
    };
    let planned =
        target.clone().unwrap_or_else(|| ws.db.unique_path(parent(&a.path), &stem(&a.path), &extension(&a.path)));
    let mut guid = Json::Null;
    if !dry_run {
        let made = ws
            .db
            .duplicate_asset(&a.path)
            .ok_or_else(|| CliError::new(Kind::Internal, format!("Could not copy {}", a.path)))?;
        if made != planned {
            ws.move_with_meta(&made, &planned)?;
        }
        guid = json!(ws.db.ref_from_path(&planned));
    }
    let human = format!("{}Copied {} to {planned}", if dry_run { "(dry run) " } else { "" }, a.path);
    Ok(Report::new(json!({"from": a.path, "path": planned, "guid": guid, "dryRun": dry_run}))
        .human(human)
        .warnings(ws.warnings()))
}

fn delete(ws: &mut Workspace, input: &str, force: bool, dry_run: bool) -> CliResult<Report> {
    let a = movable(ws, input)?;
    let refs = references(ws, &a);
    let files = files_of(ws, &a);
    if !refs.is_empty() && !force {
        let human = format!("Referenced by:\n{}", refs.join("\n"));
        return Err(CliError::new(
            Kind::ValidationFailed,
            format!("{} is referenced by {} asset(s); --force deletes it anyway", a.path, refs.len()),
        )
        .with_data(json!({"asset": a.path, "references": refs}))
        .with_human(human));
    }
    let mut warnings = ws.warnings();
    let settings = fix_scene_settings(&ws.root, &a.path, None, dry_run)?;
    if !settings.is_empty() {
        warnings.push(format!("ProjectSettings.json still lists the deleted scene(s): {}", settings.join(", ")));
    }
    if !refs.is_empty() {
        warnings.push(format!("References left broken in: {}", refs.join(", ")));
    }
    if !dry_run {
        let abs = ws.absolute(&a.path);
        let r = if a.is_folder { std::fs::remove_dir_all(&abs) } else { std::fs::remove_file(&abs) };
        r.map_err(|e| CliError::new(Kind::Internal, format!("Cannot delete {}: {e}", a.path)))?;
        let _ = std::fs::remove_file(format!("{}.meta", abs.display()));
        ws.db.refresh();
    }
    let human = format!(
        "{}Deleted {}{}",
        if dry_run { "(dry run) " } else { "" },
        a.path,
        if a.is_folder { format!(" ({} assets)", files.len()) } else { String::new() }
    );
    Ok(Report::new(json!({"path": a.path, "guid": a.guid, "assets": files, "references": refs, "dryRun": dry_run}))
        .human(human)
        .warnings(warnings))
}

// ------------------------------------------------------------------------------------------------ import settings

fn import_settings_set(
    ws: &mut Workspace,
    input: &str,
    given: &Map<String, Json>,
    replace: bool,
    dry_run: bool,
) -> CliResult<Report> {
    let a = ws.asset(input)?;
    if a.is_folder || !a.sub.is_empty() {
        return err(Kind::Usage, format!("{input} has no import settings of its own"));
    }
    let (stored, defaults) = importer(ws, &a);
    let mut merged = match (&stored, replace) {
        (Json::Object(m), false) => m.clone(),
        _ => Map::new(),
    };
    let old = stored.clone();
    for (k, v) in given {
        merged.insert(k.clone(), v.clone());
    }
    let mut warnings = ws.warnings();
    if let Json::Object(d) = &defaults {
        let unknown: Vec<&String> = given.keys().filter(|k| !d.contains_key(*k)).collect();
        if !unknown.is_empty() {
            warnings.push(format!(
                "The {} importer has no setting {} (known: {})",
                a.asset_type.name(),
                unknown.iter().map(|k| format!("'{k}'")).collect::<Vec<_>>().join(", "),
                d.keys().cloned().collect::<Vec<_>>().join(", ")
            ));
        }
    }
    let merged = Json::Object(merged);
    if !dry_run && !ws.db.set_importer_settings(&a.path, a.asset_type, merged.clone()) {
        return err(Kind::Internal, format!("Cannot write {}.meta", a.path));
    }
    let human = format!(
        "{}{}: {}",
        if dry_run { "(dry run) " } else { "" },
        a.path,
        serde_json::to_string_pretty(&merged).unwrap_or_default()
    );
    Ok(Report::new(json!({"asset": a.path, "old": old, "importer": merged, "dryRun": dry_run}))
        .human(human)
        .warnings(warnings))
}

// ------------------------------------------------------------------------------------------------ materials

const MATERIAL_TEXTURES: [&str; 7] = [
    "albedoMap",
    "normalMap",
    "metallicRoughnessMap",
    "occlusionMap",
    "emissionMap",
    "detailAlbedoMap",
    "detailNormalMap",
];
/// Values `Material::to_json` leaves out while they hold their defaults.
const MATERIAL_OPTIONAL: [&str; 3] = ["detailNormalScale", "detailTiling", "uv1Maps"];

/// The shader value of a material: Standard / Unlit, or a shader asset as its GUID.
fn shader_value(ws: &Workspace, v: &str, warnings: &mut Vec<String>) -> CliResult<String> {
    if v == "Standard" || v == "Unlit" {
        return Ok(v.to_owned());
    }
    let a =
        ws.asset(v).map_err(|e| CliError::new(e.kind, format!("{}; built-in shaders: Standard, Unlit", e.message)))?;
    if a.asset_type != AssetType::Shader {
        return err(Kind::Usage, format!("{} is a {}, not a shader", a.path, a.asset_type.name()));
    }
    if a.path.ends_with(".shadersubgraph") || a.path.ends_with(".hlsl") {
        warnings.push(format!("{} is not a complete shader (use a .shader or .shadergraph)", a.path));
    }
    Ok(a.guid)
}

/// Property names of a custom shader (parsed from the asset; shader graphs are generated first).
fn shader_properties(ws: &Workspace, shader_ref: &str) -> Option<Vec<(String, zengine_render::shader::PropertyType)>> {
    let path = ws.db.path_from_ref(shader_ref);
    if path.is_empty() {
        return None;
    }
    let text = zengine_core::files::read_text_file(ws.absolute(&path)).ok()?;
    let text = if path.ends_with(".shadergraph") {
        let g = zengine_render::shadergraph::ShaderGraph::from_json(&serde_json::from_str(&text).ok()?)?;
        let loader = zengine_render::shadergraph::database_loader(&ws.db);
        zengine_render::shadergraph::generate_shader(&g, &stem(&path), &path, None, 0, &loader).shader_text
    } else {
        text
    };
    let asset = zengine_render::shader::ShaderAsset::parse(&text, &path);
    Some(asset.properties.iter().map(|p| (p.name.clone(), p.prop_type)).collect())
}

/// Applies material values to the material JSON `j`; returns the JSON to write and the changes.
fn apply_material(
    ws: &Workspace,
    j: Json,
    name: &str,
    values: &Map<String, Json>,
    force: bool,
    warnings: &mut Vec<String>,
) -> CliResult<(Json, Vec<Json>)> {
    let current = Material::from_json(&j, name);
    let mut doc = current.to_json();
    let known: Vec<String> = doc
        .as_object()
        .map(|m| m.keys().filter(|k| *k != "format" && *k != "version").cloned().collect())
        .unwrap_or_default();
    let mut changes = Vec::new();
    let mut checks = Vec::new();
    for (k, v) in values {
        let mut v = v.clone();
        if k == "shader" {
            let s = v.as_str().ok_or_else(|| CliError::new(Kind::ValidationFailed, "'shader' expects a string"))?;
            v = json!(shader_value(ws, s, warnings)?);
        } else if MATERIAL_TEXTURES.contains(&k.as_str())
            || MATERIAL_OPTIONAL.contains(&k.as_str())
            || k == "properties"
            || k == "keywords"
            || known.contains(k)
        {
            if MATERIAL_TEXTURES.contains(&k.as_str()) {
                let s = v
                    .as_str()
                    .ok_or_else(|| CliError::new(Kind::ValidationFailed, format!("'{k}' expects a texture")))?;
                v = json!(ws.asset_value(s, Some("Texture"), warnings)?);
            }
            if (k == "color" || k == "emission")
                && let Some(a) = v.as_array().filter(|a| a.len() == 3)
            {
                let mut a = a.clone();
                a.push(json!(1.0));
                v = Json::Array(a);
            }
        } else if Material::is_custom_shader(&current.shader) {
            // A property of the material's own shader.
            let props = shader_properties(ws, &current.shader).unwrap_or_default();
            let Some((_, ty)) = props.iter().find(|(n, _)| n == k) else {
                let names: Vec<&str> = props.iter().map(|(n, _)| n.as_str()).collect();
                return err(
                    Kind::NotFound,
                    format!(
                        "No material property '{k}'; known: {}; shader properties: {}",
                        known.join(", "),
                        names.join(", ")
                    ),
                );
            };
            if *ty == zengine_render::shader::PropertyType::Texture
                && let Some(s) = v.as_str()
            {
                v = json!(ws.asset_value(s, Some("Texture"), warnings)?);
            }
            let old = doc.pointer(&format!("/properties/{k}")).cloned().unwrap_or(Json::Null);
            if !doc.get("properties").is_some_and(Json::is_object) {
                doc["properties"] = json!({});
            }
            doc["properties"][k] = v.clone();
            changes.push(json!({"prop": format!("properties.{k}"), "old": old, "value": v}));
            continue;
        } else {
            return err(Kind::NotFound, format!("No material property '{k}'; known: {}", known.join(", ")));
        }
        let old = doc.get(k).cloned().unwrap_or(Json::Null);
        doc[k] = v.clone();
        checks.push((k.clone(), v.clone()));
        changes.push(json!({"prop": k, "old": old, "value": v}));
    }
    // The material as the engine will read it.
    let read = Material::from_json(&doc, name).to_json();
    for (k, want) in checks {
        let got = read.get(&k).cloned().unwrap_or(Json::Null);
        if !same_value(&got, &want) {
            let msg = format!("The material reads '{k}' as {got}, not {want}");
            if !force {
                return err(Kind::ValidationFailed, format!("{msg}; nothing written (--force writes it anyway)"));
            }
            warnings.push(msg);
        }
    }
    Ok((if force { doc } else { read }, changes))
}

fn material_set(
    ws: &mut Workspace,
    input: &str,
    values: &Map<String, Json>,
    force: bool,
    dry_run: bool,
) -> CliResult<Report> {
    let a = ws.asset(input)?;
    if a.asset_type != AssetType::Material || !a.sub.is_empty() {
        return err(Kind::Usage, format!("{} is not a material asset", a.path));
    }
    let j = read_json(&ws.absolute(&a.path))
        .ok_or_else(|| CliError::new(Kind::ProjectInvalid, format!("{} is not valid JSON", a.path)))?;
    let mut warnings = ws.warnings();
    let (doc, changes) = apply_material(ws, j, &stem(&a.path), values, force, &mut warnings)?;
    if !dry_run {
        ws.write_text(&a.path, &dump(&doc))?;
    }
    let mut human = format!("{}{}\n", if dry_run { "(dry run) " } else { "" }, a.path);
    human.extend(
        changes.iter().map(|c| format!("  {}: {} -> {}\n", c["prop"].as_str().unwrap_or(""), c["old"], c["value"])),
    );
    Ok(Report::new(json!({"material": a.path, "changes": changes, "dryRun": dry_run})).human(human).warnings(warnings))
}

// ------------------------------------------------------------------------------------------------ packages

fn export_package(ws: &mut Workspace, out: &Path, inputs: &[String], deps: bool) -> CliResult<Report> {
    let mut paths: Vec<String> = Vec::new();
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    for i in inputs {
        let a = ws.asset(i)?;
        for f in files_of(ws, &a) {
            if seen.insert(f.clone()) {
                paths.push(f);
            }
        }
    }
    if deps {
        let initial_len = paths.len();
        for idx in 0..initial_len {
            let p = paths[idx].clone();
            for d in ws.db.dependencies(&p, true) {
                if seen.insert(d.clone()) {
                    paths.push(d);
                }
            }
        }
    }
    let no_meta: Vec<&String> = paths.iter().filter(|p| ws.meta_missing(p)).collect();
    if !no_meta.is_empty() {
        return err(
            Kind::ValidationFailed,
            format!(
                "{} asset(s) have no .meta yet, so the package would carry GUIDs that do not exist; run `zengine asset refresh` first",
                no_meta.len()
            ),
        );
    }
    let mut out = std::path::absolute(out).unwrap_or_else(|_| out.to_path_buf());
    if out.extension().is_none() {
        out.set_extension("zenginepackage");
    }
    ws.db.export_package(&paths, &out).map_err(|e| CliError::new(Kind::Internal, format!("Export failed: {e}")))?;
    let bytes = std::fs::metadata(&out).map(|m| m.len()).unwrap_or(0);
    let human = format!("Exported {} asset(s) to {} ({bytes} bytes)", paths.len(), out.display());
    Ok(Report::new(json!({"file": out.display().to_string(), "assets": paths, "bytes": bytes})).human(human))
}

fn import_package(ws: &mut Workspace, file: &Path, dry_run: bool) -> CliResult<Report> {
    if !file.is_file() {
        return err(Kind::NotFound, format!("No package file {}", file.display()));
    }
    let mut items =
        ws.db.read_package(file).map_err(|e| CliError::new(Kind::Usage, format!("{}: {e}", file.display())))?;
    let status = |s: i32| match s {
        1 => "replace",
        2 => "renamed",
        _ => "new",
    };
    let mut human = String::new();
    let list: Vec<Json> = items
        .iter()
        .map(|it| {
            human += &format!("{:<8} {} -> {}\n", status(it.status), it.path, it.target);
            json!({"path": it.path, "guid": it.guid, "target": it.target, "status": status(it.status)})
        })
        .collect();
    let mut written = 0;
    if !dry_run {
        for it in &mut items {
            it.selected = true;
        }
        written = ws.db.import_package(&items);
    }
    human += &format!(
        "{}{} asset(s)",
        if dry_run { "(dry run) " } else { "Imported " },
        if dry_run { list.len() } else { written }
    );
    Ok(Report::new(json!({"file": file.display().to_string(), "assets": list, "written": written, "dryRun": dry_run}))
        .human(human)
        .warnings(ws.warnings()))
}
