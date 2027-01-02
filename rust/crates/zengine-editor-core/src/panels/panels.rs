//! Hierarchy, Inspector, Project and Console windows and their shared helpers (C++ `Panels.cpp`).
//!
//! The dock windows (`draw_hierarchy` ...) host the UI Toolkit contents of `hierarchy_uitk`, `inspector_uitk`,
//! `project_uitk` and `console_uitk`. This module holds the code those panels share: the Hierarchy and Project
//! menus (menu adapter calls), drops onto Hierarchy rows, Add Component, the script field inspector, the
//! component extras (LOD Group, Terrain, Particle System, ...), the component "..." menu, the asset inspectors
//! (material, texture and model import settings, assembly definitions, prefabs, custom imports ...), the asset
//! picker, asset file operations (open, rename, move, import) and script locations in log messages.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use zengine_assets::{AssetDatabase, AssetRecord, AssetType, Material, TextureFormat, TextureImportSettings, prefab};
use zengine_core::{Json, ObjectId, files};
use zengine_math::{Color, Quat, Vec2, Vec3, Vec4};
use zengine_scene::components::{
    Animator, AudioSource, Cloth, EmitterTransform, LodGroup, MeshRenderer, NavMeshSurface, ParticleSystem,
    ScriptComponent, SpriteRenderer, Terrain, Tilemap,
};
use zengine_scene::{Scene, SceneSerializer};
use zengine_script::{ScriptFieldInfo, ScriptableClass};

use crate::app::{Dialog, EditorApp};
use crate::component_ops::{component_key, single_instance_component};
use crate::edit::ASSETS_CLIPBOARD_FORMAT;
use crate::imtk::ui;
use crate::panels::script_fields::{self, ValueCtx};
use crate::{gui, menu, platform};

/// "moveSpeed" -> "Move Speed" (C++ `Pretty`).
pub fn pretty(name: &str) -> String {
    let mut out = String::new();
    let mut prev: Option<char> = None;
    for (i, c) in name.chars().enumerate() {
        if i == 0 {
            out.extend(c.to_uppercase());
        } else if c.is_ascii_uppercase() && prev.is_some_and(|p| p.is_ascii_lowercase()) {
            out.push(' ');
            out.push(c);
        } else {
            out.push(c);
        }
        prev = Some(c);
    }
    out
}

/// Colour per asset type (Project window icons).
pub fn project_asset_color(t: AssetType) -> Color {
    let c = match t {
        AssetType::Folder => gui::rgba(222, 178, 80, 255),
        AssetType::Scene => gui::rgba(90, 190, 120, 255),
        AssetType::Prefab => gui::rgba(100, 160, 240, 255),
        AssetType::Mesh => gui::rgba(180, 140, 220, 255),
        AssetType::Texture => gui::rgba(120, 200, 210, 255),
        AssetType::Material => gui::rgba(230, 120, 120, 255),
        AssetType::Script => gui::rgba(110, 150, 235, 255),
        AssetType::AssemblyDefinition => gui::rgba(160, 130, 230, 255),
        AssetType::AudioMixer => gui::rgba(230, 170, 90, 255),
        AssetType::InputActions => gui::rgba(120, 200, 160, 255),
        AssetType::Shader => gui::rgba(210, 190, 90, 255),
        AssetType::Animation => gui::rgba(240, 150, 80, 255),
        AssetType::Controller => gui::rgba(120, 210, 150, 255),
        AssetType::Font => gui::rgba(200, 200, 120, 255),
        AssetType::Model => gui::rgba(190, 130, 230, 255),
        AssetType::Custom => gui::rgba(120, 210, 170, 255),
        AssetType::ScriptableObject => gui::rgba(110, 190, 235, 255),
        AssetType::RenderPipeline => gui::rgba(90, 210, 235, 255),
        _ => gui::rgba(150, 150, 160, 255),
    };
    gui::to_color(c)
}

/// Anything that can be instantiated into the scene by a drop.
fn is_prefab(path: &str) -> bool {
    let e = Path::new(path).extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    e == "prefab" || e == "gltf" || e == "glb" || e == "fbx" || e == "zmodel"
}

fn stem(p: &str) -> String {
    Path::new(p).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
}
fn file_name(p: &str) -> String {
    Path::new(p).file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
}
/// Parent folder of a project path ("Assets/A/b.png" -> "Assets/A").
pub fn parent_of(p: &str) -> String {
    p.rfind('/').map(|i| p[..i].to_string()).unwrap_or_default()
}
/// The project's top-level folders: the database is rooted in them, so they are not moved, renamed or deleted.
pub fn is_project_root(p: &str) -> bool {
    p == "Assets" || p == "Packages"
}
fn jstr(j: &Json, k: &str) -> String {
    j.get(k).and_then(Json::as_str).unwrap_or("").to_string()
}
/// C `atoi`: the leading integer of `s` (0 when there is none).
fn atoi(s: &str) -> i32 {
    let s = s.trim_start();
    let (sign, rest) = match s.strip_prefix('-') {
        Some(r) => (-1, r),
        None => (1, s.trim_prefix('+')),
    };
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    digits.parse::<i64>().map_or(0, |v| (v * sign) as i32)
}
fn vec4(c: Color) -> Vec4 {
    Vec4::new(c.r, c.g, c.b, c.a)
}
fn red_text() -> Vec4 {
    Vec4::new(1.0, 0.5, 0.4, 1.0)
}

/// The name shown for an asset reference: model sub-assets as "model/name", builtins as "X (builtin)", missing
/// references as "Missing (xxxxxxxx...)" (C++ `AssetDisplayName`).
pub fn asset_display_name(db: &mut AssetDatabase, r: &str) -> String {
    if r.is_empty() {
        return "None".into();
    }
    if let Some(b) = r.strip_prefix("builtin:") {
        return format!("{b} (builtin)");
    }
    if let Some(h) = r.find('#') {
        let (g, sub) = (&r[..h], &r[h + 1..]);
        let p = db.path_from_ref(g);
        let model = if p.is_empty() { "?".to_string() } else { stem(&p) };
        if let Some(m) = zengine_anim::load_model(db, g) {
            if let Some(n) = sub.strip_prefix("mat") {
                if let Some(Some(mat)) = m.materials.get(atoi(n).max(0) as usize) {
                    return format!("{model}/{}", mat.name);
                }
            } else if let Some(n) = sub.strip_prefix("anim") {
                if let Some(c) = m.clips.get(atoi(n).max(0) as usize) {
                    return format!("{model}/{}", c.name);
                }
            } else if sub.starts_with("tex") {
                return format!("{model}/{sub}");
            } else if let Some(i) = sub.strip_prefix('m').and_then(|n| n.parse::<usize>().ok())
                && let Some(mesh) = m.meshes.get(i).filter(|m| m.shared_skin())
            {
                return format!("{model}/{}", mesh.name);
            } else if sub.len() > 1
                && let Some(rest) = sub.strip_prefix('m')
                && let Some((a, b)) = rest.split_once('.')
                && let (Ok(mi), Ok(pi)) = (a.parse::<usize>(), b.parse::<usize>())
                && let Some(mesh) = m.meshes.get(mi)
            {
                let suffix = if mesh.primitives.len() > 1 { format!(".{pi}") } else { String::new() };
                return format!("{model}/{}{suffix}", mesh.name);
            }
        }
        return format!("{model}/{sub}");
    }
    let p = db.path_from_ref(r);
    if p.is_empty() {
        return format!("Missing ({}...)", r.chars().take(8).collect::<String>());
    }
    stem(&p)
}

/// (label, reference) entries of an asset picker of `t` (an Inspector field type name): builtins, assets of the
/// type, and sub-assets of models and custom imports (C++ `AssetPickerEntries`).
pub fn asset_picker_entries(db: &mut AssetDatabase, t: &str) -> Vec<(String, String)> {
    let builtins: Vec<&str> = match t {
        "Mesh" => zengine_assets::BUILTIN_MESHES.to_vec(),
        "Material" => zengine_assets::BUILTIN_MATERIALS.to_vec(),
        "Texture" => zengine_assets::BUILTIN_TEXTURES.to_vec(),
        _ => Vec::new(),
    };
    let mut out: Vec<(String, String)> =
        builtins.into_iter().map(|b| (format!("{b} (builtin)"), format!("builtin:{b}"))).collect();
    let want = crate::panels::settings_uitk::asset_type_for_picker(t);
    let records: Vec<AssetRecord> = db.all().to_vec();
    for rec in records {
        let g = rec.guid.to_string();
        let base = stem(&rec.path);
        if rec.asset_type == AssetType::Model
            && matches!(want, AssetType::Mesh | AssetType::Material | AssetType::Animation)
        {
            let Some(m) = zengine_anim::load_model(db, &g) else { continue };
            match want {
                AssetType::Mesh => {
                    for (i, mesh) in m.meshes.iter().enumerate() {
                        if mesh.shared_skin() {
                            out.push((format!("{base}/{}", mesh.name), format!("{g}#m{i}")));
                        }
                        for j in 0..mesh.primitives.len() {
                            let suffix = if mesh.primitives.len() > 1 { format!(".{j}") } else { String::new() };
                            out.push((format!("{base}/{}{suffix}", mesh.name), format!("{g}#m{i}.{j}")));
                        }
                    }
                }
                AssetType::Material => {
                    for (i, mat) in m.materials.iter().enumerate() {
                        if let Some(mat) = mat {
                            out.push((format!("{base}/{}", mat.name), format!("{g}#mat{i}")));
                        }
                    }
                }
                _ => {
                    for (i, c) in m.clips.0.iter().enumerate() {
                        if let Some(c) = c {
                            out.push((format!("{base}/{}", c.name), format!("{g}#anim{i}")));
                        }
                    }
                }
            }
            continue;
        }
        if rec.asset_type == AssetType::Custom
            && matches!(want, AssetType::Mesh | AssetType::Material | AssetType::Texture)
        {
            let Some(m) = db.import_manifest(&g) else { continue };
            let kind = match want {
                AssetType::Mesh => "mesh",
                AssetType::Material => "material",
                _ => "texture",
            };
            for o in m.get("objects").and_then(Json::as_array).into_iter().flatten() {
                if jstr(o, "kind") == kind {
                    let id = jstr(o, "id");
                    out.push((format!("{base}/{id}"), format!("{g}#{id}")));
                }
            }
            continue;
        }
        if crate::panels::settings_uitk::picker_accepts(want, rec.asset_type) {
            out.push((base, g));
        }
    }
    out
}

/// Script locations in log text: "Assets/X.cs(12,5)" (compiler) or "(at Assets/X.cs:12)" (call stacks). Returns
/// the path and the line (0 when none). Same matches as the C++ regex `(Assets/[^\s(:]+\.cs)(?:\((\d+)|:(\d+))?`.
pub fn script_location_in(text: &str) -> Option<(String, i32)> {
    let mut from = 0;
    while let Some(at) = text[from..].find("Assets/").map(|i| i + from) {
        let rest = &text[at + 7..];
        let run_len = rest.find(|c: char| c.is_whitespace() || c == '(' || c == ':').unwrap_or(rest.len());
        let run = &rest[..run_len];
        // Greedy: the last ".cs" of the run with at least one character before it.
        if let Some(i) = run.rfind(".cs").filter(|&i| i > 0) {
            let end = at + 7 + i + 3;
            let path = text[at..end].to_string();
            let after = &text[end..];
            let digits = |s: &str| -> Option<i32> {
                let d: String = s.chars().take_while(|c| c.is_ascii_digit()).collect();
                if d.is_empty() { None } else { d.parse().ok() }
            };
            let line = after
                .strip_prefix('(')
                .and_then(digits)
                .or_else(|| after.strip_prefix(':').and_then(digits))
                .unwrap_or(0);
            return Some((path, line));
        }
        from = at + 7;
    }
    None
}

/// Cached metadata summary of a `.zmodel` source document shown in the asset Inspector.
#[derive(Clone, Debug, Default)]
pub struct ZModelSummary {
    pub name: String,
    pub parts: Vec<(String, String, usize, usize, usize)>,
    pub total_verts: usize,
    pub total_faces: usize,
    pub total_modifiers: usize,
    pub materials: Vec<(String, usize)>,
    pub embedded_textures: usize,
    pub bones: usize,
    pub curves: usize,
    pub recipe_steps: Option<usize>,
    pub error: Option<String>,
}

impl ZModelSummary {
    pub fn from_file(abs: &Path) -> Self {
        match zengine_model::ModelDocument::load_file(abs) {
            Ok(doc) => {
                let mut total_verts = 0usize;
                let mut total_faces = 0usize;
                let mut total_modifiers = 0usize;
                let parts = doc
                    .parts
                    .iter()
                    .map(|p| {
                        let v = p.mesh.vert_count();
                        let f = p.mesh.face_count();
                        let m = p.modifiers.len();
                        total_verts += v;
                        total_faces += f;
                        total_modifiers += m;
                        (p.name.clone(), format!("{:?}", p.role), v, f, m)
                    })
                    .collect();
                let materials = doc
                    .materials
                    .iter()
                    .map(|m| (m.name.clone(), m.layers.as_ref().map_or(0, |s| s.layers.len())))
                    .collect();
                Self {
                    name: doc.name,
                    parts,
                    total_verts,
                    total_faces,
                    total_modifiers,
                    materials,
                    embedded_textures: doc.textures.len(),
                    bones: doc.skeleton.bones.len(),
                    curves: doc.curves.len(),
                    recipe_steps: doc.recipe.as_ref().map(|r| r.steps.len()),
                    error: None,
                }
            }
            Err(e) => Self { error: Some(e.to_string()), ..Default::default() },
        }
    }
}

/// State of the shared panel code (C++ members of `Panels.cpp`).
pub struct State {
    /// The .asmdef / .asmref edited in the Inspector, its edited and applied documents.
    pub asmdef_path: String,
    pub asmdef_doc: Json,
    pub asmdef_applied: Json,
    /// Texture import settings edited in the Inspector (applied on Apply).
    pub tex_settings_path: String,
    pub tex_settings: TextureImportSettings,
    pub tex_settings_applied: TextureImportSettings,
    /// Model import settings edited in the Inspector, and the clip names of the file.
    pub model_settings_path: String,
    pub model_settings: zengine_anim::ModelImportSettings,
    pub model_settings_applied: zengine_anim::ModelImportSettings,
    pub model_clip_names: Vec<String>,
    /// Cached `.zmodel` document summary for the Inspector (keyed by path + file stamp).
    pub zmodel_summary_path: String,
    pub zmodel_summary_stamp: u64,
    pub zmodel_summary: Option<ZModelSummary>,
    /// Live script field values while playing: script component -> (read at, values).
    pub live_field_cache: HashMap<ObjectId, (f64, Json)>,
    /// What the inspector attributes read from script instances: script component -> (read at, state).
    pub inspector_state_cache: HashMap<ObjectId, (f64, Json)>,
    /// `inspectorMembers` of script classes, for one code generation.
    pub script_members: (i32, HashMap<String, Rc<Json>>),
    /// ScriptableObject asset shown in the Inspector: (path, file modified time, content).
    pub scriptable_doc: Option<(String, Option<std::time::SystemTime>, Json)>,
    /// Terrain brush of the Terrain inspector (the Scene view sculpts with it while `scene_view.terrain_sculpt`).
    pub terrain_mode: i32,
    pub terrain_radius: f32,
    pub terrain_strength: f32,
    /// Cloth Inspector pin-painting brush & depth-curve editor state.
    pub cloth_brush_mode: i32,
    pub cloth_brush_radius: f32,
    pub cloth_curve_slot: i32,
    /// RenderPipeline asset (`.rpipeline`) edited in the Inspector.
    pub pipeline_path: String,
    pub pipeline_doc: zengine_render::RenderPipelineAsset,
    pub pipeline_applied: zengine_render::RenderPipelineAsset,
}

impl Default for State {
    fn default() -> Self {
        Self {
            asmdef_path: String::new(),
            asmdef_doc: Json::Null,
            asmdef_applied: Json::Null,
            tex_settings_path: String::new(),
            tex_settings: TextureImportSettings::default(),
            tex_settings_applied: TextureImportSettings::default(),
            model_settings_path: String::new(),
            model_settings: Default::default(),
            model_settings_applied: Default::default(),
            model_clip_names: Vec::new(),
            zmodel_summary_path: String::new(),
            zmodel_summary_stamp: 0,
            zmodel_summary: None,
            live_field_cache: HashMap::new(),
            inspector_state_cache: HashMap::new(),
            script_members: (-1, HashMap::new()),
            scriptable_doc: None,
            terrain_mode: 0,
            terrain_radius: 8.0,
            terrain_strength: 6.0,
            cloth_brush_mode: 0,
            cloth_brush_radius: 0.15,
            cloth_curve_slot: 0,
            pipeline_path: String::new(),
            pipeline_doc: zengine_render::RenderPipelineAsset::default(),
            pipeline_applied: zengine_render::RenderPipelineAsset::default(),
        }
    }
}

// ------------------------------------------------------------------ dock windows

impl EditorApp {
    pub fn draw_hierarchy(&mut self) {
        self.dock_window("Hierarchy", Vec2::default(), |a| &mut a.show.hierarchy, |app| app.draw_uitk_hierarchy());
    }

    pub fn draw_inspector(&mut self) {
        self.dock_window("Inspector", Vec2::default(), |a| &mut a.show.inspector, |app| app.draw_inspector_content());
    }

    fn draw_inspector_content(&mut self) {
        if self.selected_object().is_some() {
            self.toolkit_window(
                "Inspector Search",
                |f, _| {
                    f.root().set_inline_style("padding: 2px 4px 1px 4px");
                    let search = f.text_at("", |a| &mut a.workspace.inspector_uitk.filter, false);
                    search.input().set_placeholder("Search properties");
                    search.set_tooltip("Show the components and fields whose names contain this text");
                },
                None,
                24.0,
                0.0,
            );
            self.draw_uitk_inspector();
        } else if self.tools.entities_window.selected.is_some() {
            self.draw_entity_inspector();
        } else if !self.selected_asset.is_empty() {
            // Asset inspectors build UI Toolkit elements (ImTk) in a scrolling panel.
            self.toolkit_panel(
                "Asset Inspector",
                |f, _| {
                    f.begin_scroll("");
                    f.imgui(|app| app.draw_asset_inspector());
                    f.end();
                },
                None,
                0.0,
                0.0,
            );
        } else {
            self.toolkit_panel(
                "Inspector Empty",
                |f, _| {
                    f.note("Select an object or an asset.");
                },
                None,
                0.0,
                0.0,
            );
        }
    }

    pub fn draw_project(&mut self) {
        self.dock_window(
            "Project",
            Vec2::default(),
            |a| &mut a.show.project,
            |app| {
                if app.workspace.dialogs_uitk.drawer_open || app.workspace.dialogs_uitk.drawer_t > 0.0 {
                    // The browser is in the Content Drawer (one Project panel is shown at a time).
                    app.toolkit_window(
                        "Project Placeholder",
                        |f, _| {
                            f.note("The Project browser is open in the Content Drawer (Ctrl+Space).");
                            f.btn(
                                "Dock It Here",
                                |a| {
                                    a.workspace.dialogs_uitk.drawer_open = false;
                                    a.workspace.dialogs_uitk.drawer_t = 0.0;
                                },
                                "",
                            );
                        },
                        None,
                        0.0,
                        0.0,
                    );
                } else {
                    app.draw_uitk_project();
                }
            },
        );
    }

    pub fn draw_console(&mut self) {
        self.dock_window("Console", Vec2::default(), |a| &mut a.show.console, |app| app.draw_uitk_console());
    }
}

// ------------------------------------------------------------------ hierarchy menus and drops

impl EditorApp {
    /// "Scripting" submenu: built-in and project script templates; the new file is selected and renamed in place.
    pub fn draw_script_template_menu(&mut self) {
        if !menu::begin_menu("Scripting", true) {
            return;
        }
        let mut custom_seen = false;
        for t in zengine_script::templates::script_templates(&self.project_root.clone()) {
            if t.custom && !custom_seen {
                menu::separator();
                custom_seen = true;
            }
            if !menu::menu_item(&t.menu, None, false, true) {
                continue;
            }
            let mut name = t.default_name.clone();
            if t.extension == ".asmdef" && t.menu == "Assembly Definition" {
                // Named after the folder; scripts below it compile into their own assembly.
                let base = file_name(&self.current_folder);
                let clean: String = base
                    .chars()
                    .map(|c| if c.is_ascii_alphanumeric() || c == '.' || c == '_' { c } else { '_' })
                    .collect();
                if !clean.is_empty() && clean != "Assets" {
                    name = clean;
                }
            }
            let folder = self.current_folder.clone();
            let p = zengine_script::templates::create_from_template(&mut self.db(), &t, &folder, &name);
            self.selected_asset = p;
            self.selected = 0;
            self.renaming_asset = self.selected_asset.clone();
            self.focus_rename = true;
        }
        if !custom_seen {
            menu::separator();
            menu::caption("Own templates: Assets/ScriptTemplates/<order>-<Menu>-<Name>.cs.txt");
        }
        menu::end_menu();
    }

    /// Context menu items of a Hierarchy row. True: the object was deleted.
    pub fn draw_hierarchy_context_items(&mut self, go: ObjectId) -> bool {
        if menu::menu_item("Rename", Some("F2"), false, true) {
            self.renaming_object = go;
            self.focus_rename = true;
        }
        if menu::menu_item("Duplicate", Some("Ctrl+D"), false, true) {
            self.duplicate_object(go);
        }
        if menu::menu_item("Delete", Some("Del"), false, true) {
            self.delete_selected();
            return true;
        }
        menu::separator();
        if menu::menu_item("Create Empty Child", None, false, true) {
            let c = self.scene_mut().create("GameObject", Some(go));
            self.select(c);
            self.mark_changed("Create Object");
        }
        let (instance, root) = {
            let scene = self.scene();
            (prefab::is_instance(&scene, go), scene.get(go).is_some_and(|g| g.prefab_root))
        };
        let folder = self.current_folder.clone();
        let create = |app: &mut EditorApp, variant: bool| {
            let mut db = app.engine.db().borrow_mut();
            let mut scene = app.engine.scene().borrow_mut();
            prefab::create_asset(&mut db, &mut scene, go, &folder, variant)
        };
        if instance && root {
            if menu::menu_item("Save as Prefab Variant", None, false, true) {
                match create(self, true) {
                    Some(p) => {
                        self.set_status(&format!("Created prefab variant {p}"), 0);
                        self.mark_changed("Create Prefab Variant");
                    }
                    None => self.set_status("Could not create the variant", 0),
                }
            }
            if menu::menu_item("Save as New Original Prefab", None, false, true)
                && let Some(p) = create(self, false)
            {
                self.set_status(&format!("Created prefab {p}"), 0);
                self.mark_changed("Create Prefab");
            }
        }
        if !instance && menu::menu_item("Save as Prefab", None, false, true) {
            match create(self, false) {
                Some(p) => {
                    self.set_status(&format!("Created prefab {p}"), 0);
                    self.mark_changed("Create Prefab");
                }
                None => self.set_status("Could not create the prefab", 0),
            }
        }
        if instance && root {
            menu::separator();
            if menu::menu_item("Apply to Prefab", None, false, true) {
                {
                    let mut db = self.engine.db().borrow_mut();
                    let mut scene = self.engine.scene().borrow_mut();
                    prefab::apply(&mut db, &mut scene, go);
                }
                self.mark_changed("Apply Prefab");
            }
            if menu::menu_item("Revert Prefab", None, false, true) {
                {
                    let mut db = self.engine.db().borrow_mut();
                    let mut scene = self.engine.scene().borrow_mut();
                    prefab::revert(&mut db, &mut scene, go);
                }
                self.mark_changed("Revert Prefab");
            }
            if menu::menu_item("Unpack Prefab", None, false, true) {
                prefab::unpack(&mut self.scene_mut(), go);
                self.mark_changed("Unpack Prefab");
            }
        }
        self.draw_script_menu_items("GameObject/", 0, true);
        false
    }

    /// Items of the Hierarchy "+" menu.
    pub fn draw_hierarchy_create_items(&mut self) {
        if menu::menu_item("Create Empty", None, false, true) {
            self.create_object("GameObject", None);
        }
        for n in ["Cube", "Sphere", "Capsule", "Cylinder", "Plane", "Quad"] {
            if menu::menu_item(n, None, false, true) {
                self.create_object(n, Some(n));
            }
        }
        if menu::menu_item("Camera", None, false, true) {
            let go = self.create_object("Camera", None);
            let mut scene = self.scene_mut();
            scene.add_component(go, "Camera");
            scene.transform_mut(go).local_position = Vec3::new(0.0, 1.5, -6.0);
        }
        if menu::menu_item("Light", None, false, true) {
            let go = self.create_object("Light", None);
            let mut scene = self.scene_mut();
            scene.add_component(go, "Light");
            scene.transform_mut(go).local_rotation = Quat::euler(Vec3::new(50.0, -30.0, 0.0));
        }
    }

    /// Drop of a scene object ("ZENGINE_GO", the id) or an asset ("ZENGINE_ASSET", the path) onto a Hierarchy row
    /// (`go`; None: the empty area): reparent, instantiate a prefab, assign a material / mesh / sprite / clip ...
    pub fn drop_on_hierarchy_object(&mut self, go: Option<ObjectId>, ty: &str, value: &str) {
        if ty == "ZENGINE_GO" {
            let sg: ObjectId = value.trim().parse().unwrap_or(0);
            if !self.scene().is_alive(sg) {
                return;
            }
            let Some(go) = go else {
                self.scene_mut().set_parent(sg, None, true, None);
                self.mark_changed("Unparent");
                return;
            };
            let ok = sg != go && !self.scene().is_descendant_of(go, sg);
            if ok {
                self.scene_mut().set_parent(sg, Some(go), true, None);
                self.mark_changed("Reparent");
            }
            return;
        }
        if ty != "ZENGINE_ASSET" {
            return;
        }
        if is_prefab(value) {
            self.instantiate_prefab_asset(value, go);
            return;
        }
        let Some(rec) = self.db().find_by_path(value).cloned() else { return };
        if rec.asset_type == AssetType::Scene {
            self.request_open_scene(value);
            return;
        }
        let Some(go) = go else { return };
        let guid = rec.guid.to_string();
        let mr = self.scene().find_component::<MeshRenderer>(go);
        match rec.asset_type {
            AssetType::Material | AssetType::Mesh => {
                let Some(c) = mr else { return };
                if let Some(m) = self.scene_mut().get_as_mut::<MeshRenderer>(c) {
                    if rec.asset_type == AssetType::Material {
                        m.material = guid;
                    } else {
                        m.mesh = guid;
                    }
                }
                self.mark_changed(if rec.asset_type == AssetType::Material {
                    "Assign Material"
                } else {
                    "Assign Mesh"
                });
            }
            AssetType::Texture => {
                // A texture is a sprite: assign it, or give the object a SpriteRenderer (not onto 3D meshes).
                let mut sr = self.scene().find_component::<SpriteRenderer>(go);
                if sr.is_none() && mr.is_none() {
                    sr = self.scene_mut().add_component(go, "SpriteRenderer");
                }
                if let Some(c) = sr {
                    if let Some(s) = self.scene_mut().get_as_mut::<SpriteRenderer>(c) {
                        s.sprite = guid;
                    }
                    self.mark_changed("Assign Sprite");
                }
            }
            AssetType::Audio => {
                let mut src = self.scene().find_component::<AudioSource>(go);
                if src.is_none() {
                    src = self.scene_mut().add_component(go, "AudioSource");
                }
                if let Some(c) = src {
                    if let Some(s) = self.scene_mut().get_as_mut::<AudioSource>(c) {
                        s.clip = guid;
                    }
                    self.mark_changed("Assign Audio Clip");
                }
            }
            AssetType::Animation | AssetType::Controller => {
                let mut an = self.scene().find_component::<Animator>(go);
                if an.is_none() {
                    an = self.scene_mut().add_component(go, "Animator");
                }
                if let Some(c) = an {
                    if let Some(a) = self.scene_mut().get_as_mut::<Animator>(c) {
                        if rec.asset_type == AssetType::Controller {
                            a.controller = guid;
                        } else {
                            a.clip = guid;
                        }
                    }
                    self.mark_changed("Assign Animation");
                }
            }
            AssetType::Script => {
                self.add_component_by_name(go, &stem(value), true);
                self.mark_changed("Add Script");
            }
            _ => {}
        }
    }

    /// Add Component: a native component (UI components get a RectTransform first) or a script with its
    /// `[RequireComponent]`s; single-instance types and `[DisallowMultipleComponent]` are refused with a message.
    pub fn add_component_by_name(&mut self, go: ObjectId, n: &str, script: bool) {
        let name = self.scene().get(go).map(|g| g.name.clone()).unwrap_or_default();
        if !script {
            if single_instance_component(n) && self.scene().find_component_by_name(go, n).is_some() {
                self.set_status(&format!("'{name}' already has a {n} (only one is allowed)"), 0);
                return;
            }
            self.scene_mut().add_component(go, n);
            self.mark_changed("Add Component");
            return;
        }
        let exists = {
            let scene = self.scene();
            scene.get(go).is_some_and(|g| {
                g.components().iter().any(|&c| scene.get_as::<ScriptComponent>(c).is_some_and(|s| s.script_type == n))
            })
        };
        if exists && self.engine.scripts().disallows_multiple(n) {
            self.set_status(&format!("'{name}' already has {n} ([DisallowMultipleComponent])"), 0);
            return;
        }
        self.add_script_with_requirements(go, n);
        self.mark_changed("Add Script");
    }
}

// ------------------------------------------------------------------ script fields

impl EditorApp {
    /// The fields of a script component (immediate-mode items): `[CustomEditor]` classes draw themselves; while
    /// playing the running instance's values are shown and edits reach it too.
    pub fn draw_script_inspector(&mut self, sc: ObjectId) {
        let Some((ty, handle, stored)) = self
            .scene()
            .get_as::<ScriptComponent>(sc)
            .map(|s| (s.script_type.clone(), s.managed_handle, s.fields.clone()))
        else {
            return;
        };
        let e = self.engine.clone();
        if !e.scripts().has_type(&ty) {
            ui::text_colored(Vec4::new(1.0, 0.6, 0.3, 1.0), &format!("Script class '{ty}' was not found."));
            ui::text_disabled("Fix compile errors or restore the class.");
            return;
        }
        if self.has_managed_inspector(&ty) {
            // [CustomEditor] or property drawers.
            self.draw_managed_inspector(sc);
            return;
        }
        let fields = e.scripts().describe(&ty);
        let members = self.script_inspector_members(&ty);
        let extras: &[Json] = members.get("members").and_then(Json::as_array).map_or(&[], Vec::as_slice);
        if fields.is_empty() && extras.is_empty() {
            ui::text_styled("No serialized fields.", "sf-empty");
            return;
        }
        // While playing, show the live values; edits are applied to the running instance (and reverted on Stop).
        // The running values are read from the instance 10 times a second (a managed call and a JSON round trip).
        let live = handle != 0;
        let mut live_values = Json::Null;
        if live {
            let t = gui::get_time();
            let fresh = match self.workspace.panels.live_field_cache.get(&sc) {
                Some((at, _)) => *at == 0.0 || t - *at > 0.1 || t < *at,
                None => true,
            };
            if fresh {
                let v = e.scripts().live_fields(handle);
                self.workspace.panels.live_field_cache.insert(sc, (t, v));
            }
            live_values = self.workspace.panels.live_field_cache.get(&sc).map(|(_, v)| v.clone()).unwrap_or(Json::Null);
            if self.workspace.panels.live_field_cache.len() > 64 {
                self.workspace.panels.live_field_cache.clear();
            }
        }
        let go = self.scene().component_owner(sc).unwrap_or(0);
        // Values the attributes read from the instance (conditions on properties, dropdowns, validation).
        let state = if members.get("dynamic").and_then(Json::as_bool) == Some(true) {
            self.script_inspector_state(&ty, sc, go)
        } else {
            Json::Null
        };
        let values = script_fields::current_values(&fields, &stored, live.then_some(&live_values));
        let (edits, invoke) = {
            let (assets, classes) = self.scriptable_picker_data(&fields);
            let scene = self.scene();
            let db = self.db();
            let ctx = ValueCtx {
                scene: &scene,
                db: &db,
                scriptable_assets: assets,
                scriptable_classes: classes,
                in_asset: false,
                state: &state,
                playing: e.scripts().playing(),
                scope: &ty,
                invoke: Default::default(),
            };
            let edits = self.draw_script_members(&fields, extras, &values, &ctx);
            (edits, ctx.invoke.into_inner())
        };
        if !edits.is_empty() {
            self.workspace.panels.inspector_state_cache.remove(&sc);
        }
        for (name, out) in edits {
            if let Some(s) = self.scene_mut().get_as_mut::<ScriptComponent>(sc) {
                if !s.fields.is_object() {
                    s.fields = Json::Object(Default::default());
                }
                s.fields[name.as_str()] = out.clone();
            }
            if live {
                // Play mode: change the running instance too (shown fresh on the next frame).
                e.scripts().apply_live_field(handle, &name, &out);
                self.workspace.panels.live_field_cache.remove(&sc);
            }
            self.mark_changed("Edit Script Field");
        }
        // Buttons and [OnValueChanged]: the running instance, else the edit-mode one (its changes are stored).
        for method in invoke {
            self.script_call(
                &serde_json::json!({"cmd": "inspectorInvoke", "type": ty, "comp": sc, "go": go, "method": method}),
            );
            self.workspace.panels.live_field_cache.remove(&sc);
            self.workspace.panels.inspector_state_cache.remove(&sc);
        }
    }

    /// `[Button]` methods and `[ShowInInspector]` members of a script class (managed `inspectorMembers`), cached until
    /// the code reloads.
    fn script_inspector_members(&mut self, ty: &str) -> Rc<Json> {
        let generation = self.engine.scripts().code_generation();
        if self.workspace.panels.script_members.0 != generation {
            self.workspace.panels.script_members = (generation, HashMap::new());
        }
        if let Some(m) = self.workspace.panels.script_members.1.get(ty) {
            return m.clone();
        }
        let r = if self.engine.scripts().ready() {
            self.script_call(&serde_json::json!({"cmd": "inspectorMembers", "type": ty}))
        } else {
            Json::Null
        };
        let r = Rc::new(r);
        self.workspace.panels.script_members.1.insert(ty.to_string(), r.clone());
        r
    }

    /// What the inspector attributes of a script read from its instance (managed `inspectorState`), read 10 times a
    /// second.
    fn script_inspector_state(&mut self, ty: &str, sc: ObjectId, go: ObjectId) -> Json {
        let t = gui::get_time();
        if let Some((at, v)) = self.workspace.panels.inspector_state_cache.get(&sc)
            && t >= *at
            && t - *at <= 0.1
        {
            return v.clone();
        }
        let v = self.script_call(&serde_json::json!({"cmd": "inspectorState", "type": ty, "comp": sc, "go": go}));
        if self.workspace.panels.inspector_state_cache.len() > 64 {
            self.workspace.panels.inspector_state_cache.clear();
        }
        self.workspace.panels.inspector_state_cache.insert(sc, (t, v.clone()));
        v
    }

    /// What the asset pickers of ScriptableObject fields need: the project's ScriptableObject assets with their
    /// classes, and the classes of the loaded code (empty when no field needs them).
    fn scriptable_picker_data(&self, fields: &[ScriptFieldInfo]) -> (Rc<[(String, String)]>, Rc<[ScriptableClass]>) {
        fn needs(f: &ScriptFieldInfo) -> bool {
            !f.asset_class.is_empty() || f.element.iter().any(needs) || f.fields.iter().any(needs)
        }
        if !fields.iter().any(needs) {
            return (Rc::from(Vec::new()), Rc::from(Vec::new()));
        }
        let mut db = self.db();
        let paths: Vec<(String, String)> = db
            .all()
            .iter()
            .filter(|r| r.asset_type == AssetType::ScriptableObject)
            .map(|r| (r.guid.to_string(), r.path.clone()))
            .collect();
        let assets: Vec<(String, String)> = paths.into_iter().map(|(g, p)| (g, db.scriptable_class(&p))).collect();
        let assets = Rc::from(assets);
        (assets, self.engine.scripts().scriptable_classes())
    }

    /// Inspector of a ScriptableObject asset (.asset): the serialized fields of its class, written to the file on
    /// every edit (keys the class does not know are kept). Instances loaded from the asset (edit mode or a running
    /// game) take the new values at once.
    fn draw_render_pipeline_inspector(&mut self, path: &str) {
        if self.workspace.panels.pipeline_path != path {
            self.workspace.panels.pipeline_path = path.to_owned();
            let abs = self.db().absolute_path(path);
            let parsed = zengine_core::files::read_text_file(&abs)
                .ok()
                .and_then(|t| serde_json::from_str::<Json>(&t).ok())
                .and_then(|j| zengine_render::RenderPipelineAsset::from_json(&j))
                .unwrap_or_default();
            self.workspace.panels.pipeline_doc = parsed.clone();
            self.workspace.panels.pipeline_applied = parsed;
        }
        let doc = &mut self.workspace.panels.pipeline_doc;
        ui::separator_text("Render Pipeline Asset");
        ui::begin_field("Name");
        ui::input_text("##rpname", &mut doc.name, 1);
        ui::begin_field("Renderer");
        if ui::begin_combo("##rprenderer", doc.renderer_kind.name()) {
            for name in zengine_render::PipelineRendererKind::NAMES {
                let kind = zengine_render::PipelineRendererKind::from_name(name);
                if ui::selectable(name, doc.renderer_kind == kind) {
                    doc.renderer_kind = kind;
                    doc.config.renderer_kind = kind;
                }
            }
            ui::end_combo();
        }
        ui::begin_field("Geometry");
        if ui::begin_combo("##rpgeometry", doc.config.geometry_mode.label()) {
            for mode in zengine_render::GeometryMode::ALL {
                if ui::selectable(mode.label(), doc.config.geometry_mode == mode) {
                    doc.config.geometry_mode = mode;
                }
            }
            ui::end_combo();
        }
        if ui::is_item_hovered() {
            use zengine_render::GeometryMode;
            ui::set_tooltip(match doc.config.geometry_mode {
                GeometryMode::Auto => {
                    "Large partially visible meshes use mesh shaders or compute. Small meshes and instances keep standard batching."
                }
                GeometryMode::Standard => "Use standard indexed draws, instancing and object culling.",
                GeometryMode::Compute => "Cull clusters in the depth prepass and issue indexed indirect draws.",
                GeometryMode::MeshShader => {
                    "Use D3D12 mesh shaders for depth. Falls back to compute, then standard draws."
                }
                GeometryMode::WorkGraph => {
                    "Use D3D12 Work Graphs for LOD, visibility and material grouping. Falls back to compute, then standard draws."
                }
                GeometryMode::VulkanDgc => {
                    "Use compute and Vulkan NV generated commands. Falls back to ordinary indirect draws."
                }
            });
        }
        ui::begin_field("Virtual Geometry (Cluster LOD)");
        ui::checkbox("##rp_vgeom", &mut doc.config.virtual_geometry);
        if doc.config.virtual_geometry {
            ui::begin_field("Cluster Error (px)");
            ui::slider_float("##rp_verr", &mut doc.config.cluster_lod_error_px, 0.25, 8.0);
        }
        ui::begin_field("Auto Lighting");
        ui::checkbox("##rpauto", &mut doc.auto_lighting);
        ui::begin_field("Near GI");
        if ui::begin_combo("##rpneargi", doc.config.near_gi.name()) {
            for mode in [zengine_render::NearGi::ScreenSpace, zengine_render::NearGi::RtxHigh] {
                if ui::selectable(mode.name(), doc.config.near_gi == mode) {
                    doc.config.near_gi = mode;
                }
            }
            ui::end_combo();
        }
        ui::begin_field("Reflections");
        if ui::begin_combo("##rprefl", doc.config.reflections.name()) {
            for mode in [zengine_render::ReflectionMode::ScreenSpace, zengine_render::ReflectionMode::RayTraced] {
                if ui::selectable(mode.name(), doc.config.reflections == mode) {
                    doc.config.reflections = mode;
                }
            }
            ui::end_combo();
        }
        ui::begin_field("Async Compute (GI Overlap)");
        ui::checkbox("##rpasyncc", &mut doc.config.async_compute);
        ui::begin_field("Volumetric Quality");
        if ui::begin_combo("##rpvolq", doc.config.volumetric_quality.name()) {
            for q in zengine_render::VolumetricQuality::ALL {
                if ui::selectable(q.name(), doc.config.volumetric_quality == q) {
                    doc.config.volumetric_quality = q;
                }
            }
            ui::end_combo();
        }
        ui::begin_field("Volumetric Temporal");
        ui::checkbox("##rpvoltemp", &mut doc.config.volumetric_temporal);

        ui::separator_text("Passes");
        ui::begin_field("Shadows");
        ui::checkbox("##rp_sh", &mut doc.config.shadows_enabled);
        ui::begin_field("Skybox");
        ui::checkbox("##rp_sky", &mut doc.config.skybox_enabled);
        ui::begin_field("Opaque");
        ui::checkbox("##rp_op", &mut doc.config.opaque_enabled);
        ui::begin_field("Transparent");
        ui::checkbox("##rp_tr", &mut doc.config.transparent_enabled);
        ui::begin_field("Overlays (Sprites/VFX)");
        ui::checkbox("##rp_ov", &mut doc.config.overlays_enabled);
        ui::begin_field("Post-processing");
        ui::checkbox("##rp_pp", &mut doc.config.post_processing_enabled);

        ui::separator_text("Shadows");
        ui::begin_field("Shadow Mode");
        if ui::begin_combo("##rp_smode", doc.config.shadow_mode.name()) {
            for mode in [zengine_render::ShadowMode::Cascaded, zengine_render::ShadowMode::Virtual] {
                if ui::selectable(mode.name(), doc.config.shadow_mode == mode) {
                    doc.config.shadow_mode = mode;
                }
            }
            ui::end_combo();
        }
        if doc.config.shadow_mode == zengine_render::ShadowMode::Virtual {
            ui::begin_field("VSM Physical Pages");
            let mut pages = doc.config.vsm_physical_pages as i32;
            if ui::slider_int("##rp_vsmp", &mut pages, 64, 1024) {
                doc.config.vsm_physical_pages = pages as u32;
            }
        }
        ui::begin_field("Cascades");
        ui::slider_int("##rp_casc", &mut doc.shadow_cascades, 1, 4);
        ui::begin_field("Distance");
        ui::drag_float("##rp_sdist", &mut doc.shadow_distance, 1.0, 100_000.0);
        ui::begin_field("Split Lambda (0 = auto)");
        ui::slider_float("##rp_lam", &mut doc.shadow_split_lambda, 0.0, 1.0);
        ui::begin_field("Directional Resolution");
        let cur_res = doc.config.shadow_resolution;
        if ui::begin_combo("##rp_sres", &format!("{cur_res}x{cur_res}")) {
            for r in zengine_render::SHADOW_RESOLUTIONS {
                if ui::selectable(&format!("{r}x{r}"), r == cur_res) {
                    doc.config.shadow_resolution = r;
                }
            }
            ui::end_combo();
        }
        ui::begin_field("Local Resolution");
        let cur_lres = doc.config.local_shadow_resolution;
        if ui::begin_combo("##rp_lres", &format!("{cur_lres}x{cur_lres}")) {
            for r in zengine_render::LOCAL_SHADOW_RESOLUTIONS {
                if ui::selectable(&format!("{r}x{r}"), r == cur_lres) {
                    doc.config.local_shadow_resolution = r;
                }
            }
            ui::end_combo();
        }
        let mut slices = doc.config.max_local_shadow_slices as i32;
        ui::begin_field("Max Local Slices");
        if ui::slider_int("##rp_slc", &mut slices, 8, 64) {
            doc.config.max_local_shadow_slices = slices as u32;
        }
        ui::begin_field("Cascade Blend");
        ui::slider_float("##rp_cb", &mut doc.config.cascade_blend_fraction, 0.0, 0.5);
        ui::begin_field("Depth Bias");
        ui::drag_int("##rp_db", &mut doc.config.shadow_depth_bias, 0, 100_000);
        let mut slope_bias = doc.config.shadow_slope_bias_milli as f32 / 1000.0;
        ui::begin_field("Slope Bias");
        if ui::drag_float("##rp_sb", &mut slope_bias, 0.0, 100.0) {
            doc.config.shadow_slope_bias_milli = (slope_bias.clamp(0.0, 100.0) * 1000.0).round() as i32;
        }

        ui::separator_text("Culling & LOD");
        ui::begin_field("Occlusion Culling");
        ui::checkbox("##rp_oc", &mut doc.occlusion_culling);
        let mut occ_min = doc.config.occlusion_min_triangles.min(i32::MAX as u64) as i32;
        ui::begin_field("Occlusion Min Triangles");
        if ui::drag_int("##rp_ocmin", &mut occ_min, 0, 100_000_000) {
            doc.config.occlusion_min_triangles = occ_min.max(0) as u64;
        }
        ui::begin_field("LOD Bias");
        ui::slider_float("##rp_lodb", &mut doc.config.lod_bias, 0.1, 8.0);
        ui::begin_field("Max LOD Level");
        ui::slider_int("##rp_maxlod", &mut doc.config.max_lod_level, 0, 7);

        ui::separator_text("Quality, Post & GI");
        ui::begin_field("Anti-aliasing");
        ui::combo("##rp_aa", &mut doc.antialiasing, &zengine_engine::ANTIALIASING_NAMES);
        ui::begin_field("Upscaling");
        ui::combo("##rp_up", &mut doc.upscaling, &zengine_engine::UPSCALING_NAMES);
        ui::begin_field("Render Scale");
        ui::slider_float("##rp_rs", &mut doc.render_scale, 0.25, 1.0);
        ui::begin_field("FSR Sharpness");
        ui::slider_float("##rp_fs", &mut doc.fsr_sharpness, 0.0, 1.0);
        ui::begin_field("Dynamic Resolution");
        ui::checkbox("##rp_dr", &mut doc.dynamic_resolution);
        ui::begin_field("Anisotropy");
        ui::slider_int("##rp_aniso", &mut doc.config.anisotropic_filtering, 1, 16);
        let mut bloom = doc.config.bloom_levels as i32;
        ui::begin_field("Bloom Levels");
        if ui::slider_int("##rp_bl", &mut bloom, 1, 6) {
            doc.config.bloom_levels = bloom as u32;
        }
        let mut ssr = doc.config.ssr_steps as i32;
        ui::begin_field("SSR Steps");
        if ui::slider_int("##rp_ssr", &mut ssr, 8, 128) {
            doc.config.ssr_steps = ssr as u32;
        }
        ui::begin_field("Contact Shadow Thickness");
        ui::slider_float("##rp_cst", &mut doc.config.contact_shadow_thickness, 0.005, 1.0);
        ui::begin_field("GI Brightest Clamp");
        ui::drag_float("##rp_gib", &mut doc.config.gi_brightest_clamp, 0.5, 64.0);
        let mut gi_rays = doc.config.gi_max_rays_per_frame as i32;
        ui::begin_field("GI Max Rays / Frame");
        if ui::drag_int("##rp_girays", &mut gi_rays, 32_768, 524_288) {
            doc.config.gi_max_rays_per_frame = gi_rays.clamp(32_768, 524_288) as u32;
        }
        ui::begin_field("GI Target GPU ms");
        ui::drag_float("##rp_gims", &mut doc.config.gi_target_ms, 0.25, 16.0);

        ui::separator_text("2D Radiance Cascades");
        ui::begin_field("Enabled");
        ui::checkbox("##rp_rc2d", &mut doc.config.rc2d_enabled);
        if doc.config.rc2d_enabled {
            let mut cascades = doc.config.rc2d_cascades as i32;
            ui::begin_field("Cascades");
            if ui::slider_int("##rp_rc2dc", &mut cascades, 2, 6) {
                doc.config.rc2d_cascades = cascades as u32;
            }
            let ray_opts = ["4", "8", "16"];
            let mut ray_idx = match doc.config.rc2d_ray_count {
                0..=5 => 0,
                6..=11 => 1,
                _ => 2,
            };
            ui::begin_field("Ray Count");
            if ui::combo("##rp_rc2dr", &mut ray_idx, &ray_opts) {
                doc.config.rc2d_ray_count = match ray_idx {
                    0 => 4,
                    1 => 8,
                    _ => 16,
                };
            }
        }

        ui::separator_text("Streaming & Virtual Textures");
        ui::begin_field("Texture Streaming");
        ui::checkbox("##rp_ts", &mut doc.texture_streaming);
        ui::begin_field("Budget (MB)");
        ui::drag_float("##rp_tsb", &mut doc.streaming_budget_mb, 0.0, 1_048_576.0);
        ui::begin_field("Max Level Reduction");
        ui::slider_int("##rp_tsm", &mut doc.streaming_max_level_reduction, 0, 7);
        ui::begin_field("Upload MB / View");
        ui::drag_float("##rp_tsu", &mut doc.config.streaming_upload_mb_per_view, 1.0, 256.0);
        let mut vt = doc.config.vt_tiles_per_view as i32;
        ui::begin_field("VT Tiles / View");
        if ui::slider_int("##rp_vt", &mut vt, 1, 128) {
            doc.config.vt_tiles_per_view = vt as u32;
        }

        ui::separator_text("Renderer Features");
        let events = [
            "BeforeShadowMap",
            "AfterShadowMap",
            "BeforeForwardOpaque",
            "AfterForwardOpaque",
            "BeforeSkybox",
            "AfterSkybox",
            "BeforeForwardAlpha",
            "AfterForwardAlpha",
            "BeforeImageEffects",
            "AfterImageEffects",
            "AfterEverything",
        ];
        let mut remove_idx: Option<usize> = None;
        for (i, feat) in doc.features.iter_mut().enumerate() {
            ui::checkbox(&format!("##en_{i}"), &mut feat.enabled);
            ui::same_line();
            ui::input_text(&format!("##fn_{i}"), &mut feat.name, 1);
            let mut ev_idx = feat.event as i32;
            ui::begin_field("Stage");
            if ui::combo(&format!("##fev_{i}"), &mut ev_idx, &events)
                && let Some(ev) = zengine_render::CameraEvent::from_i32(ev_idx)
            {
                feat.event = ev;
            }
            let mut kind_idx = feat.kind.index();
            ui::begin_field("Operation");
            if ui::combo(&format!("##fk_{i}"), &mut kind_idx, &zengine_render::RendererFeatureKind::NAMES) {
                feat.kind = match kind_idx {
                    1 => zengine_render::RendererFeatureKind::DrawMesh {
                        mesh: String::new(),
                        material: String::new(),
                        submesh: 0,
                        pass: 0,
                        matrix: zengine_math::Mat4::IDENTITY,
                    },
                    2 => zengine_render::RendererFeatureKind::SetGlobalFloat { name: String::new(), value: 0.0 },
                    3 => zengine_render::RendererFeatureKind::SetGlobalVector { name: String::new(), value: [0.0; 4] },
                    4 => zengine_render::RendererFeatureKind::CommandBuffer {
                        buffer: zengine_render::CommandBuffer::new(feat.name.clone()),
                    },
                    _ => zengine_render::RendererFeatureKind::Blit { material: String::new(), pass: 0 },
                };
            }
            match &mut feat.kind {
                zengine_render::RendererFeatureKind::Blit { material, pass } => {
                    ui::begin_field("Material");
                    ui::input_text(&format!("##bmat_{i}"), material, 1);
                    ui::begin_field("Pass");
                    ui::drag_int(&format!("##bp_{i}"), pass, 0, 16);
                }
                zengine_render::RendererFeatureKind::DrawMesh { mesh, material, submesh, pass, .. } => {
                    ui::begin_field("Mesh");
                    ui::input_text(&format!("##dm_{i}"), mesh, 1);
                    ui::begin_field("Material");
                    ui::input_text(&format!("##dmat_{i}"), material, 1);
                    ui::begin_field("Submesh");
                    ui::drag_int(&format!("##ds_{i}"), submesh, 0, 64);
                    ui::begin_field("Pass");
                    ui::drag_int(&format!("##dp_{i}"), pass, 0, 16);
                }
                zengine_render::RendererFeatureKind::SetGlobalFloat { name, value } => {
                    ui::begin_field("Property");
                    ui::input_text(&format!("##gfn_{i}"), name, 1);
                    ui::begin_field("Value");
                    ui::drag_float(&format!("##gfv_{i}"), value, -10000.0, 10000.0);
                }
                zengine_render::RendererFeatureKind::SetGlobalVector { name, value } => {
                    ui::begin_field("Property");
                    ui::input_text(&format!("##gvn_{i}"), name, 1);
                    ui::begin_field("Vector");
                    ui::drag_float4(&format!("##gvv_{i}"), value, -10000.0, 10000.0);
                }
                zengine_render::RendererFeatureKind::CommandBuffer { buffer } => {
                    ui::text_disabled(&format!("Embedded CommandBuffer ({} commands)", buffer.commands.len()));
                }
            }
            if ui::button(&format!("Remove Feature##rm_{i}")) {
                remove_idx = Some(i);
            }
            ui::separator();
        }
        if let Some(i) = remove_idx {
            doc.features.remove(i);
        }
        if ui::button("Add Renderer Feature") {
            doc.features.push(zengine_render::RendererFeature::default());
        }

        let dirty = self.workspace.panels.pipeline_doc != self.workspace.panels.pipeline_applied;
        ui::begin_disabled(!dirty);
        if ui::button("Revert") {
            self.workspace.panels.pipeline_doc = self.workspace.panels.pipeline_applied.clone();
        }
        ui::same_line();
        if ui::button("Apply") {
            let clamped = self.workspace.panels.pipeline_doc.clone().clamped();
            let text = serde_json::to_string_pretty(&clamped.to_json()).unwrap_or_else(|_| "{}".into());
            write_text(&self.db().absolute_path(path), &format!("{text}\n"));
            self.workspace.panels.pipeline_doc = clamped.clone();
            self.workspace.panels.pipeline_applied = clamped;
            self.engine.invalidate_pipeline_cache();
            self.set_status(&format!("Saved render pipeline {path}"), 0);
        }
        ui::end_disabled();
        let active_ref = self.engine.active_pipeline_ref();
        let active_resolved = self.db().path_from_ref(&active_ref);
        let is_active = !active_ref.is_empty() && (active_ref == path || active_resolved == path);
        if is_active {
            ui::text_disabled("Currently active render pipeline");
        } else if ui::button("Use As Default Pipeline") {
            self.engine.settings_mut().render_pipeline = path.to_owned();
            self.engine.invalidate_pipeline_cache();
            self.engine.save_project_settings();
            self.set_status(&format!("Default render pipeline set to {path}"), 0);
        }
    }

    fn draw_scriptable_inspector(&mut self, path: &str) {
        let warn = Vec4::new(1.0, 0.6, 0.3, 1.0);
        let abs = self.db().absolute_path(path);
        let modified = std::fs::metadata(&abs).and_then(|m| m.modified()).ok();
        let cached = matches!(&self.workspace.panels.scriptable_doc, Some((p, t, _)) if p == path && *t == modified);
        if !cached {
            let doc = files::read_text_file(&abs).ok().and_then(|t| serde_json::from_str::<Json>(&t).ok());
            self.workspace.panels.scriptable_doc = doc.map(|d| (path.to_owned(), modified, d));
        }
        let Some((_, _, mut doc)) = self.workspace.panels.scriptable_doc.clone() else {
            ui::text_colored(warn, "This file is not a ScriptableObject asset (invalid JSON).");
            return;
        };
        let class = doc.get("scriptType").and_then(Json::as_str).unwrap_or("").to_owned();
        let e = self.engine.clone();
        let Some(info) = e.scripts().scriptable_class(&class) else {
            ui::text_colored(warn, &format!("ScriptableObject class '{class}' was not found."));
            ui::text_disabled("Fix compile errors or restore the class; the asset keeps its data.");
            return;
        };
        let class = info.name;
        ui::begin_field("Script");
        ui::text_disabled(&class);
        ui::separator();
        let fields = e.scripts().describe(&class);
        if fields.is_empty() {
            ui::text_styled("No serialized fields.", "sf-empty");
        }
        let stored = doc.get("fields").cloned().unwrap_or(Json::Null);
        let values = script_fields::current_values(&fields, &stored, None);
        let edits = {
            let (assets, classes) = self.scriptable_picker_data(&fields);
            let scene = self.scene();
            let db = self.db();
            // Assets have no instance in the editor: buttons and members read from one are not shown.
            let ctx = ValueCtx {
                scene: &scene,
                db: &db,
                scriptable_assets: assets,
                scriptable_classes: classes,
                in_asset: true,
                state: &Json::Null,
                playing: e.scripts().playing(),
                scope: &class,
                invoke: Default::default(),
            };
            self.draw_script_members(&fields, &[], &values, &ctx)
        };
        if edits.is_empty() {
            return;
        }
        if !doc.get("fields").is_some_and(Json::is_object) {
            doc["fields"] = Json::Object(Default::default());
        }
        for (name, v) in edits {
            doc["fields"][name.as_str()] = v;
        }
        if write_text(&abs, &(crate::json_dump(&doc, 2) + "\n")) {
            let modified = std::fs::metadata(&abs).and_then(|m| m.modified()).ok();
            self.workspace.panels.scriptable_doc = Some((path.to_owned(), modified, doc));
            let guid = self.db().ref_from_path(path);
            e.scripts().scriptable_changed(&guid);
        }
    }

    /// .asmdef / .asmref editor (immediate-mode items): edits a copy of the JSON, written on Apply (unknown keys are
    /// preserved).
    pub fn draw_assembly_definition_inspector(&mut self, path: &str) {
        let is_ref = path.ends_with(".asmref");
        let read = |db: &AssetDatabase, p: &str| -> Option<Json> {
            let text = files::read_text_file(db.absolute_path(p)).ok()?;
            crate::automation::parse_json_with_comments(&text)
        };
        if self.workspace.panels.asmdef_path != path {
            self.workspace.panels.asmdef_path = path.to_string();
            let j = read(&self.db(), path).filter(Json::is_object).unwrap_or_else(|| Json::Object(Default::default()));
            self.workspace.panels.asmdef_doc = j.clone();
            self.workspace.panels.asmdef_applied = j;
        }
        // Names of every assembly definition in the project.
        let mut names: Vec<String> = {
            let db = self.db();
            db.all()
                .iter()
                .filter(|r| {
                    r.asset_type == AssetType::AssemblyDefinition && r.path.ends_with(".asmdef") && r.path != path
                })
                .filter_map(|r| read(&db, &r.path))
                .filter_map(|d| d.get("name").and_then(Json::as_str).map(str::to_string))
                .collect()
        };
        names.sort();
        let j = &mut self.workspace.panels.asmdef_doc;
        let str_list = |j: &Json, key: &str| -> Vec<String> {
            j.get(key)
                .and_then(Json::as_array)
                .into_iter()
                .flatten()
                .filter_map(|s| s.as_str().map(str::to_string))
                .collect()
        };
        if is_ref {
            ui::text_wrapped("Scripts in this folder are compiled into the referenced assembly.");
            let cur = jstr(j, "reference");
            ui::begin_field("Assembly");
            if ui::begin_combo("##ref", if cur.is_empty() { "(none)" } else { &cur }) {
                for n in &names {
                    if ui::selectable(n, *n == cur) {
                        j["reference"] = Json::from(n.clone());
                    }
                }
                ui::end_combo();
            }
        } else {
            let mut name = jstr(j, "name");
            ui::begin_field("Name");
            if ui::input_text("##name", &mut name, 0) {
                j["name"] = Json::from(name);
            }
            let mut auto_ref = j.get("autoReferenced").and_then(Json::as_bool).unwrap_or(true);
            let mut unsafe_code = j.get("allowUnsafeCode").and_then(Json::as_bool).unwrap_or(false);
            let inc = str_list(j, "includePlatforms");
            let mut editor_only = inc.len() == 1 && inc[0] == "Editor";
            ui::begin_field("Auto Referenced");
            if ui::checkbox("##auto", &mut auto_ref) {
                j["autoReferenced"] = Json::from(auto_ref);
            }
            if ui::is_item_hovered() {
                ui::set_tooltip("Assembly-CSharp references this assembly automatically.");
            }
            ui::begin_field("Allow 'unsafe' Code");
            if ui::checkbox("##unsafe", &mut unsafe_code) {
                j["allowUnsafeCode"] = Json::from(unsafe_code);
            }
            ui::begin_field("Editor Only");
            if ui::checkbox("##editoronly", &mut editor_only) {
                j["includePlatforms"] = if editor_only { serde_json::json!(["Editor"]) } else { serde_json::json!([]) };
            }
            if ui::is_item_hovered() {
                ui::set_tooltip("Compiled in the editor only; left out of player builds.");
            }
            let mut constraints = str_list(j, "defineConstraints").join(";");
            ui::begin_field("Define Constraints");
            if ui::input_text("##constraints", &mut constraints, 0) {
                let arr: Vec<Json> = constraints
                    .split(';')
                    .map(|p| p.trim_matches(' '))
                    .filter(|p| !p.is_empty())
                    .map(|p| Json::from(p.to_string()))
                    .collect();
                j["defineConstraints"] = Json::Array(arr);
            }
            if ui::is_item_hovered() {
                ui::set_tooltip("Compiled only when every symbol is defined, e.g. FEATURE_X;!DEMO");
            }
            ui::separator_text("Assembly References");
            let mut refs = str_list(j, "references");
            if names.is_empty() {
                ui::text_disabled("No other assembly definitions in the project.");
            }
            for n in &names {
                let mut on = refs.contains(n);
                if ui::checkbox(n, &mut on) {
                    if on {
                        refs.push(n.clone());
                    } else {
                        refs.retain(|r| r != n);
                    }
                    j["references"] = Json::from(refs.clone());
                }
            }
        }
        ui::spacing();
        let unchanged = self.workspace.panels.asmdef_doc == self.workspace.panels.asmdef_applied;
        ui::begin_disabled(unchanged);
        if ui::button("Revert") {
            self.workspace.panels.asmdef_doc = self.workspace.panels.asmdef_applied.clone();
        }
        ui::same_line();
        if ui::button("Apply") {
            let text = crate::json_dump(&self.workspace.panels.asmdef_doc, 4) + "\n";
            let file = self.db().absolute_path(path);
            if files::write_text_file(&file, &text).is_ok() {
                self.workspace.panels.asmdef_applied = self.workspace.panels.asmdef_doc.clone();
                self.set_status(&format!("Saved {path}; scripts will be recompiled"), 0);
            }
        }
        ui::end_disabled();
    }
}

// ------------------------------------------------------------------ component extras and menu

impl EditorApp {
    /// Component-specific tools under the generic fields (LOD, navmesh baking, tilemaps, terrain brushes, particle
    /// playback).
    pub fn has_component_extras(&self, c: ObjectId) -> bool {
        let scene = self.scene();
        let Some(e) = scene.component(c) else { return false };
        let d = &e.data;
        d.is::<LodGroup>()
            || d.is::<NavMeshSurface>()
            || d.is::<Tilemap>()
            || d.is::<Terrain>()
            || d.is::<ParticleSystem>()
            || d.is::<Cloth>()
    }

    /// The extras of a component (immediate-mode items).
    pub fn draw_component_extras(&mut self, go: ObjectId, c: ObjectId) {
        if self.scene().get_as::<Cloth>(c).is_some() {
            self.draw_cloth_extras(c);
            return;
        }
        let (lod, nav, tilemap, terrain, particles) = {
            let scene = self.scene();
            let Some(e) = scene.component(c) else { return };
            let d = &e.data;
            (
                d.is::<LodGroup>(),
                d.is::<NavMeshSurface>(),
                d.is::<Tilemap>(),
                d.is::<Terrain>(),
                d.is::<ParticleSystem>(),
            )
        };
        if lod {
            self.draw_lod_group_inspector(go, c);
        }
        if nav {
            self.draw_nav_surface_inspector(c);
        }
        if tilemap {
            self.draw_tilemap_inspector(c);
        }
        if terrain {
            ui::spacing();
            ui::checkbox("Sculpt in Scene view", &mut self.views.scene_view.terrain_sculpt);
            if self.views.scene_view.terrain_sculpt {
                ui::combo(
                    "Brush",
                    &mut self.workspace.panels.terrain_mode,
                    &["Raise / Lower (Shift)", "Smooth", "Flatten"],
                );
                ui::slider_float("Radius", &mut self.workspace.panels.terrain_radius, 1.0, 40.0);
                ui::slider_float("Strength", &mut self.workspace.panels.terrain_strength, 0.5, 30.0);
            }
            if ui::button("Flatten All") {
                if let Some(t) = self.scene_mut().get_as_mut::<Terrain>(c) {
                    t.ensure_data();
                    t.data.fill(0);
                    t.mesh_dirty = true;
                    t.revision += 1;
                }
                self.mark_changed("Flatten Terrain");
            }
            ui::same_line();
            if ui::button("Hills") {
                if let Some(t) = self.scene_mut().get_as_mut::<Terrain>(c) {
                    t.ensure_data();
                    let n = t.resolution.max(2) as usize;
                    for j in 0..n {
                        for i in 0..n {
                            let x = i as f32 / (n - 1) as f32;
                            let z = j as f32 / (n - 1) as f32;
                            let h = 0.5
                                + 0.25 * (x * 9.0).sin() * (z * 7.0).cos()
                                + 0.15 * (x * 23.0 + z * 11.0).sin()
                                + 0.08 * (x * 51.0).sin() * (z * 47.0).sin();
                            if let Some(v) = t.data.get_mut(j * n + i) {
                                *v = ((h * 0.15).clamp(0.0, 1.0) * 65535.0) as u16;
                            }
                        }
                    }
                    t.mesh_dirty = true;
                    t.revision += 1;
                }
                self.mark_changed("Generate Hills");
            }
        }
        if particles {
            ui::spacing();
            let mut scene = self.scene_mut();
            let emitter = EmitterTransform::of(&scene, go);
            let mut count = 0;
            if let Some(ps) = scene.get_as_mut::<ParticleSystem>(c) {
                if ui::button("Play") {
                    ps.play(Some(&emitter));
                }
                ui::same_line();
                if ui::button("Stop") {
                    ps.stop(false);
                }
                ui::same_line();
                if ui::button("Restart") {
                    ps.stop(true);
                    ps.play(Some(&emitter));
                }
                ui::same_line();
                count = ps.particles.len();
            }
            drop(scene);
            ui::text_disabled(&format!("{count} particles"));
        }
    }

    /// Items of a component's "..." menu. Returns true when "Remove Component" was chosen.
    pub fn draw_component_menu_items(&mut self, go: ObjectId, c: ObjectId) -> bool {
        let mut remove = false;
        let dependent = self.component_dependent(go, c);
        if menu::menu_item("Remove Component", None, false, dependent.is_empty()) {
            remove = true;
        }
        if menu::menu_item("Reset", None, false, true) {
            self.reset_component(c);
            self.mark_changed("Reset Component");
        }
        menu::separator();
        if menu::menu_item("Move Up", None, false, true) && self.scene_mut().move_component(c, -1) {
            self.mark_changed("Move Component");
        }
        if menu::menu_item("Move Down", None, false, true) && self.scene_mut().move_component(c, 1) {
            self.mark_changed("Move Component");
        }
        menu::separator();
        if menu::menu_item("Copy Component", None, false, true) {
            self.copy_component(c);
        }
        let paste_type = component_key(&self.scene(), c);
        if menu::menu_item("Paste Component Values", None, false, self.component_clipboard_type == paste_type) {
            self.paste_component_values(c);
            self.mark_changed("Paste Component Values");
        }
        if menu::menu_item("Paste Component As New", None, false, !self.component_clipboard_type.is_empty()) {
            self.paste_component_as_new(go);
            self.mark_changed("Paste Component");
        }
        let linked = {
            let scene = self.scene();
            prefab::is_instance(&scene, go) && scene.get(go).is_some_and(|g| g.prefab_source != 0)
        };
        if linked {
            menu::separator();
            if menu::menu_item("Apply Component to Prefab", None, false, true) {
                {
                    let mut db = self.engine.db().borrow_mut();
                    let mut scene = self.engine.scene().borrow_mut();
                    prefab::apply_component(&mut db, &mut scene, go, c);
                }
                self.mark_changed("Apply Component to Prefab");
            }
            if menu::menu_item("Revert Component", None, false, true) {
                {
                    let mut db = self.engine.db().borrow_mut();
                    let mut scene = self.engine.scene().borrow_mut();
                    prefab::revert_component(&mut db, &mut scene, go, c);
                }
                self.mark_changed("Revert Component");
            }
        }
        // [MenuItem("CONTEXT/<Component>/...")]: native type name, or the script class (short or full name).
        let (script, type_name) = {
            let scene = self.scene();
            match scene.component(c) {
                Some(e) => {
                    (e.data.downcast_ref::<ScriptComponent>().map(|s| s.script_type.clone()), e.data.type_name())
                }
                None => (None, ""),
            }
        };
        if let Some(st) = script {
            if !self.draw_script_menu_items(&format!("CONTEXT/{st}/"), c, true)
                && let Some(dot) = st.rfind('.')
            {
                self.draw_script_menu_items(&format!("CONTEXT/{}/", &st[dot + 1..]), c, true);
            }
            self.draw_script_menu_items("CONTEXT/MonoBehaviour/", c, true);
        } else {
            self.draw_script_menu_items(&format!("CONTEXT/{type_name}/"), c, true);
        }
        self.draw_script_menu_items("CONTEXT/Component/", c, true);
        remove
    }

    /// LOD Group: level bar, heights, renderer lists (drop objects from the Hierarchy), auto setup.
    pub fn draw_lod_group_inspector(&mut self, go: ObjectId, c: ObjectId) {
        const COLORS: [gui::Col32; 6] = [
            gui::rgba(70, 160, 90, 255),
            gui::rgba(60, 120, 180, 255),
            gui::rgba(170, 120, 50, 255),
            gui::rgba(150, 70, 150, 255),
            gui::rgba(120, 120, 60, 255),
            gui::rgba(60, 140, 140, 255),
        ];
        let Some((mut lods, current, last_level)) =
            self.scene().get_as::<LodGroup>(c).map(|l| (l.lods.clone(), l.last_relative_height, l.last_level))
        else {
            return;
        };
        if !lods.is_array() {
            lods = Json::Array(Vec::new());
        }
        let height_of = |l: &Json, def: f32| l.get("height").and_then(Json::as_f64).map_or(def, |v| v as f32);
        // Bar: each level spans from its height up to the previous one (screen size 100% .. 0%), culled at the end.
        let w = ui::content_region_avail().x;
        let h = 26.0;
        let heights: Vec<f32> =
            lods.as_array().into_iter().flatten().map(|l| height_of(l, 0.0).clamp(0.0, 1.0)).collect();
        ui::draw("##lodbar", Vec2::new(w, h + 4.0), move |d| {
            let mut prev = 1.0f32;
            for (i, &ht) in heights.iter().enumerate() {
                let (x0, x1) = ((1.0 - prev) * w, (1.0 - ht) * w);
                d.rect(Vec2::new(x0, 2.0), Vec2::new(x1.max(x0 + 1.0), 2.0 + h), COLORS[i % 6], 0.0, true, 0.0);
                d.text(Vec2::new(x0 + 4.0, 3.0), gui::rgba(255, 255, 255, 230), &format!("LOD {i}"));
                d.text(
                    Vec2::new(x0 + 4.0, 14.0),
                    gui::rgba(255, 255, 255, 200),
                    &format!("{}%", (prev * 100.0).round() as i32),
                );
                prev = ht;
            }
            d.rect(
                Vec2::new((1.0 - prev) * w, 2.0),
                Vec2::new(w, 2.0 + h),
                gui::rgba(110, 40, 40, 255),
                0.0,
                true,
                0.0,
            );
            d.text(Vec2::new((1.0 - prev) * w + 4.0, 8.0), gui::rgba(255, 255, 255, 200), "Culled");
            if current > 0.0 {
                // Current size on screen (last rendered view).
                let x = (1.0 - current.clamp(0.0, 1.0)) * w;
                d.line(Vec2::new(x, 0.0), Vec2::new(x, h + 4.0), gui::rgba(255, 255, 255, 255), 2.0);
            }
        });
        let level = if last_level < 0 { "culled".to_string() } else { format!("LOD {last_level}") };
        ui::text_disabled(&format!("Current: {level} at {:.0}% of the view height", current * 100.0));
        let mut changed: Option<&str> = None;
        let mut remove_level = None;
        let n = lods.as_array().map_or(0, Vec::len);
        for i in 0..n {
            let l = &mut lods[i];
            let cc = gui::to_color(COLORS[i % 6]);
            ui::color_button(&format!("##c{i}"), vec4(cc), Vec2::new(12.0, 12.0));
            ui::same_line();
            let mut ht = height_of(l, 0.0) * 100.0;
            ui::set_next_item_width(160.0);
            if ui::slider_float(&format!("LOD {i}##h"), &mut ht, 0.0, 100.0) {
                l["height"] = Json::from((ht / 100.0).clamp(0.0, 1.0));
                changed = Some("LOD Height");
            }
            ui::same_line();
            if ui::small_button(&format!("Remove##{i}")) {
                remove_level = Some(i);
            }
            if !l.get("renderers").is_some_and(Json::is_array) {
                l["renderers"] = Json::Array(Vec::new());
            }
            let mut remove_r = None;
            let ids: Vec<ObjectId> = l["renderers"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|r| r.get("$ref").and_then(Json::as_u64).unwrap_or(0) as ObjectId)
                .collect();
            for (k, id) in ids.iter().enumerate() {
                let name = if *id != 0 { self.scene().get(*id).map(|g| g.name.clone()) } else { None };
                ui::indent(0.0);
                ui::bullet_text(name.as_deref().unwrap_or("(missing)"));
                ui::same_line();
                if ui::small_button(&format!("x##{i}.{k}")) {
                    remove_r = Some(k);
                }
                ui::unindent(0.0);
            }
            if let Some(k) = remove_r
                && let Some(a) = l["renderers"].as_array_mut()
            {
                a.remove(k);
                changed = Some("LOD Renderers");
            }
            ui::indent(0.0);
            ui::text_disabled("+ drop objects here");
            if let Some(pl) = ui::accept_drag_drop_payload("ZENGINE_GO")
                && let Some(id) = pl.object_id()
                && let Some(a) = l["renderers"].as_array_mut()
            {
                a.push(serde_json::json!({"$ref": id}));
                changed = Some("LOD Renderers");
            }
            ui::unindent(0.0);
        }
        if let Some(i) = remove_level
            && let Some(a) = lods.as_array_mut()
        {
            a.remove(i);
            changed = Some("Remove LOD");
        }
        if ui::button("Add Level") {
            let last = lods.as_array().and_then(|a| a.last()).map_or(1.0, |l| height_of(l, 0.1));
            if let Some(a) = lods.as_array_mut() {
                a.push(serde_json::json!({"height": last * 0.5, "renderers": []}));
            }
            changed = Some("Add LOD");
        }
        ui::same_line();
        if ui::button("Auto From Children") {
            // Children named *LOD0, *LOD1 ... (or in order) become the renderers of the levels.
            let mut found: Vec<(i32, ObjectId)> = {
                let scene = self.scene();
                scene
                    .transform(go)
                    .children()
                    .iter()
                    .enumerate()
                    .map(|(i, &k)| {
                        let n = scene.get(k).map(|g| g.name.clone()).unwrap_or_default();
                        let idx = n.rfind("LOD").map_or(i as i32, |p| atoi(&n[p + 3..]));
                        (idx, k)
                    })
                    .collect()
            };
            found.sort_by_key(|f| f.0);
            let mut ht = 0.6f32;
            let mut out = Vec::new();
            for (_, child) in found {
                out.push(serde_json::json!({"height": ht, "renderers": [{"$ref": child}]}));
                ht *= 0.5;
            }
            if !out.is_empty() {
                lods = Json::Array(out);
                changed = Some("Auto LOD");
            }
        }
        if let Some(label) = changed {
            if let Some(l) = self.scene_mut().get_as_mut::<LodGroup>(c) {
                l.lods = lods;
            }
            self.mark_changed(label);
        }
    }

    /// Layer mask picker: "Everything", "Nothing", or one checkbox per named layer (immediate-mode item).
    pub fn layer_mask_picker(&mut self, id: &str, mask: &mut i32) -> bool {
        let names: Vec<String> = self.engine.settings().layer_names.to_vec();
        let mut preview = String::new();
        let (mut named, mut on) = (0, 0);
        for (i, n) in names.iter().enumerate() {
            if n.is_empty() {
                continue;
            }
            named += 1;
            if (*mask >> i) & 1 != 0 {
                on += 1;
                if preview.len() < 40 {
                    if !preview.is_empty() {
                        preview += ", ";
                    }
                    preview += n;
                }
            }
        }
        if *mask == -1 {
            preview = "Everything".into();
        } else if *mask == 0 {
            preview = "Nothing".into();
        } else if on == named {
            preview = "Mixed (all named)".into();
        }
        ui::mask_field(id, mask, &names, &preview)
    }

    /// An asset reference picker (immediate-mode object field listing the assets of `asset_type`, sub-assets of
    /// models included; drops from the Project window). True when `r` changed.
    pub fn asset_picker(&mut self, label: &str, r: &mut String, asset_type: &str) -> bool {
        if !ui::active() {
            return false;
        }
        let weak = std::rc::Rc::downgrade(&self.engine);
        let (w1, w2, w3) = (weak.clone(), weak.clone(), weak);
        let (t1, t2) = (asset_type.to_string(), asset_type.to_string());
        let mut value = if r.is_empty() { Json::Null } else { Json::from(r.clone()) };
        let changed = ui::object_picker(
            label,
            &mut value,
            move || {
                let Some(e) = w1.upgrade() else { return Vec::new() };
                let Ok(mut db) = e.db().try_borrow_mut() else { return Vec::new() };
                asset_picker_entries(&mut db, &t1).into_iter().map(|(l, r)| (l, Json::from(r))).collect()
            },
            move |v| {
                let Some(s) = v.as_str().filter(|s| !s.is_empty()) else { return String::new() };
                let Some(e) = w2.upgrade() else { return s.to_string() };
                let Ok(mut db) = e.db().try_borrow_mut() else { return s.to_string() };
                asset_display_name(&mut db, s)
            },
            move |p| {
                if p.get("type").and_then(Json::as_str) != Some("asset") {
                    return Json::Null;
                }
                let Some(e) = w3.upgrade() else { return Json::Null };
                let Ok(db) = e.db().try_borrow() else { return Json::Null };
                let want = crate::panels::settings_uitk::asset_type_for_picker(&t2);
                match db.find_by_path(&jstr(p, "path")) {
                    Some(rec) if crate::panels::settings_uitk::picker_accepts(want, rec.asset_type) => {
                        Json::from(rec.guid.to_string())
                    }
                    _ => Json::Null,
                }
            },
        );
        if changed {
            *r = value.as_str().unwrap_or("").to_string();
        }
        changed
    }

    /// The name of an asset reference (see [`asset_display_name`]).
    pub fn asset_display_name(&self, r: &str) -> String {
        asset_display_name(&mut self.db(), r)
    }

    /// Shows an asset in the Project window (opens its folder).
    pub fn ping_asset(&mut self, path: &str) {
        let parent = parent_of(path);
        if !parent.is_empty() {
            self.current_folder = parent;
        }
        self.set_status(&format!("Located {path}"), 0);
    }

    /// Shows an object (status line).
    pub fn ping_object(&mut self, id: ObjectId) {
        let name = self.scene().get(id).map(|g| g.name.clone());
        if let Some(n) = name {
            self.set_status(&format!("Object '{n}'"), 0);
        }
    }
}

// ------------------------------------------------------------------ asset inspector

impl EditorApp {
    /// The inspector of the selected asset (immediate-mode items).
    pub fn draw_asset_inspector(&mut self) {
        let Some(rec) = self.db().find_by_path(&self.selected_asset).cloned() else {
            ui::text_disabled("Nothing selected");
            return;
        };
        ui::text(&file_name(&rec.path));
        ui::text_disabled(&format!("{} \u{2014} {}", rec.asset_type.name(), rec.path));
        ui::text_disabled(&format!("GUID {}", rec.guid));
        self.draw_vcs_asset_info(&rec.path);
        ui::separator();

        let r = rec.guid.to_string();
        if rec.asset_type == AssetType::Tile {
            self.draw_tile_asset_inspector(&r);
            return;
        }
        if rec.asset_type == AssetType::VisualTreeAsset {
            if ui::button("Open in UI Builder") {
                self.open_ui_builder(&rec.path);
            }
            ui::spacing();
        }
        if rec.asset_type == AssetType::TilePalette {
            let n = zengine_tilemap::library::load_palette(&self.db(), &r).map(|p| p.cells.len());
            if let Some(n) = n {
                ui::text(&format!("{n} tiles"));
            }
            if ui::button("Open in Tile Palette") {
                self.show.tile_palette = true;
            }
            return;
        }
        match rec.asset_type {
            AssetType::Material => self.draw_material_inspector(&r),
            AssetType::Texture => self.draw_texture_inspector(&rec, &r),
            AssetType::Script => {
                if ui::button("Open in editor") {
                    let abs = self.db().absolute_path(&rec.path);
                    self.open_script(&abs, 0);
                }
            }
            AssetType::AssemblyDefinition => self.draw_assembly_definition_inspector(&rec.path),
            AssetType::ScriptableObject => self.draw_scriptable_inspector(&rec.path),
            AssetType::RenderPipeline => self.draw_render_pipeline_inspector(&rec.path),
            AssetType::AudioMixer => self.draw_audio_mixer_inspector(&rec.path),
            AssetType::InputActions => self.draw_input_actions_inspector(&rec.path),
            AssetType::Audio => self.draw_audio_clip_inspector(&rec.path),
            AssetType::Scene => {
                if ui::button("Open Scene") {
                    self.request_open_scene(&rec.path);
                }
            }
            AssetType::Animation => {
                let clip = zengine_anim::load_clip(&mut self.db(), &r);
                if let Some(clip) = clip {
                    let n = clip.bindings.len();
                    ui::text(&format!(
                        "{n} animated propert{}, {:.2} s, {}",
                        if n == 1 { "y" } else { "ies" },
                        clip.length,
                        if clip.looping { "looping" } else { "once" }
                    ));
                    if ui::button("Open in Animation window") {
                        self.open_clip_in_editor(&rec.path);
                    }
                }
            }
            AssetType::Controller => {
                let c = zengine_anim::load_controller(&mut self.db(), &r);
                if let Some(c) = c {
                    ui::text(&format!(
                        "{} states, {} transitions, {} parameters",
                        c.states.len(),
                        c.transitions.len(),
                        c.params.len()
                    ));
                    if ui::button("Open in Animator window") {
                        self.open_controller_in_editor(&rec.path);
                    }
                }
            }
            AssetType::Model => self.draw_model_import_inspector(&rec, &r),
            AssetType::Custom => {
                let m = self.db().import_manifest(&r);
                ui::separator_text("Imported Objects");
                match &m {
                    None => ui::text_colored(red_text(), "Not imported (see Console)."),
                    Some(m) => {
                        let main = jstr(m, "main");
                        for o in m.get("objects").and_then(Json::as_array).into_iter().flatten() {
                            let id = jstr(o, "id");
                            let tail = if id == main { "  main" } else { "" };
                            ui::bullet_text(&format!("{id}  ({}){tail}", jstr(o, "kind")));
                        }
                        if let Some(deps) = m.get("deps").and_then(Json::as_array).filter(|d| !d.is_empty()) {
                            ui::separator_text("Depends On");
                            for d in deps {
                                ui::bullet_text(&jstr(d, "path"));
                            }
                        }
                    }
                }
                let ext = Path::new(&rec.path)
                    .extension()
                    .map(|e| format!(".{}", e.to_string_lossy().to_lowercase()))
                    .unwrap_or_default();
                let version = self.db().custom_importers().get(&ext).copied();
                if let Some(v) = version {
                    ui::text_disabled(&format!("Importer version {v}"));
                }
                if ui::button("Reimport") {
                    self.db().reimport_custom(&rec.path);
                }
                ui::same_line();
                if ui::button("Instantiate") {
                    self.instantiate_prefab_asset(&rec.path, None);
                }
            }
            AssetType::Mesh => {
                let m = self.db().load_mesh(&r);
                if let Some(m) = m {
                    ui::text(&format!("{} vertices, {} triangles", m.vertices.len(), m.indices.len() / 3));
                }
            }
            AssetType::Shader | AssetType::ComputeShader => self.draw_shader_asset_inspector(&rec.path),
            AssetType::Prefab => {
                let (base, nested) = {
                    let mut db = self.db();
                    let base = prefab::base_of(&mut db, &r);
                    let base = if base.is_empty() { base } else { prefab::asset_name(&db, &base) };
                    let nested: Vec<String> =
                        prefab::nested_of(&mut db, &r).iter().map(|n| prefab::asset_name(&db, n)).collect();
                    (base, nested)
                };
                if !base.is_empty() {
                    ui::text(&format!("Variant of {base}"));
                }
                if !nested.is_empty() {
                    ui::text_wrapped(&format!("Nested prefabs: {}", nested.join(", ")));
                }
                if ui::button("Open Prefab") {
                    self.open_prefab_stage(&rec.path);
                }
                ui::same_line();
                if ui::button("Instantiate") {
                    self.instantiate_prefab_asset(&rec.path, None);
                }
                ui::same_line();
                if ui::button("Create Variant") {
                    let out = prefab::create_variant(&mut self.db(), &r);
                    if let Some(out) = out {
                        self.selected_asset = out.clone();
                        self.set_status(&format!("Created variant {out}"), 0);
                    }
                }
            }
            _ => {}
        }
        if super::code_preview::has_preview(&rec) {
            self.draw_code_preview(&rec);
        }
        if matches!(rec.asset_type, AssetType::Mesh | AssetType::Material | AssetType::Model | AssetType::Prefab) {
            self.draw_asset_preview(&rec);
        }
    }

    fn draw_material_inspector(&mut self, r: &str) {
        let mat = self.db().load_material(r);
        let Some(mat) = mat else { return };
        let mut m: Material = (*mat).clone();
        let mut changed = self.draw_material_shader_picker(&mut m);
        if Material::is_custom_shader(&m.shader) {
            if changed {
                self.db().save_material(r, &m);
            }
            self.draw_shader_material_inspector(r);
            return;
        }
        ui::begin_field("Color");
        let mut col = [m.color.r, m.color.g, m.color.b, m.color.a];
        if ui::color_edit4("##color", &mut col) {
            m.color = Color::rgba(col[0], col[1], col[2], col[3]);
            changed = true;
        }
        changed |= self.asset_picker("Albedo Map", &mut m.albedo_map, "Texture");
        changed |= self.asset_picker("Normal Map", &mut m.normal_map, "Texture");
        if !m.normal_map.is_empty() {
            ui::begin_field("Normal Scale");
            changed |= ui::slider_float("##nscale", &mut m.normal_scale, 0.0, 3.0);
        }
        ui::begin_field("Emission");
        let mut em = [m.emission.r, m.emission.g, m.emission.b];
        if ui::color_edit3("##em", &mut em) {
            m.emission = Color::rgba(em[0], em[1], em[2], m.emission.a);
            changed = true;
        }
        changed |= self.asset_picker("Emission Map", &mut m.emission_map, "Texture");
        ui::begin_field("Metallic");
        changed |= ui::slider_float("##metal", &mut m.metallic, 0.0, 1.0);
        ui::begin_field("Roughness");
        changed |= ui::slider_float("##rough", &mut m.roughness, 0.0, 1.0);
        changed |= self.asset_picker("Metallic/Roughness Map", &mut m.metallic_roughness_map, "Texture");
        changed |= self.asset_picker("Occlusion Map", &mut m.occlusion_map, "Texture");
        if !m.occlusion_map.is_empty() {
            ui::begin_field("Occlusion Strength");
            changed |= ui::slider_float("##occ", &mut m.occlusion_strength, 0.0, 1.0);
        }
        ui::begin_field("Specular");
        changed |= ui::slider_float("##spec", &mut m.specular, 0.0, 2.0);
        ui::begin_field("Tiling");
        let mut tiling = [m.tiling.x, m.tiling.y];
        if ui::drag_float2("##tile", &mut tiling, 0.0, 0.0) {
            m.tiling = Vec2::new(tiling[0], tiling[1]);
            changed = true;
        }
        ui::separator_text("Detail Maps");
        changed |= self.asset_picker("Detail Mask", &mut m.detail_mask, "Texture");
        changed |= self.asset_picker("Detail Albedo", &mut m.detail_albedo_map, "Texture");
        changed |= self.asset_picker("Detail Normal", &mut m.detail_normal_map, "Texture");
        if !m.detail_normal_map.is_empty() {
            ui::begin_field("Detail Normal Scale");
            changed |= ui::slider_float("##dnscale", &mut m.detail_normal_scale, 0.0, 3.0);
        }
        if !m.detail_albedo_map.is_empty() || !m.detail_normal_map.is_empty() || !m.detail_mask.is_empty() {
            ui::begin_field("Detail Tiling");
            let mut tiling = [m.detail_tiling.x, m.detail_tiling.y];
            if ui::drag_float2("##dtile", &mut tiling, 0.0, 0.0) {
                m.detail_tiling = Vec2::new(tiling[0], tiling[1]);
                changed = true;
            }
            ui::begin_field("Detail UV");
            let mut set = i32::from(m.uv1_maps & Material::UV1_DETAIL != 0);
            if ui::combo("##duv", &mut set, &["UV0", "UV1"]) {
                m.uv1_maps = (m.uv1_maps & !Material::UV1_DETAIL) | if set == 1 { Material::UV1_DETAIL } else { 0 };
                changed = true;
            }
        }
        ui::begin_field("Double Sided");
        changed |= ui::checkbox("##ds", &mut m.double_sided);
        ui::begin_field("Blend Mode");
        changed |= ui::combo("##blend", &mut m.blend_mode, &["Opaque", "Cutout", "Transparent"]);
        if m.blend_mode == 1 {
            ui::begin_field("Alpha Cutoff");
            changed |= ui::slider_float("##cutoff", &mut m.cutoff, 0.0, 1.0);
        }
        if changed {
            self.db().save_material(r, &m);
        }
    }

    /// Texture import settings: edited on a copy and written to the .meta on Apply.
    fn draw_texture_inspector(&mut self, rec: &AssetRecord, r: &str) {
        if self.workspace.panels.tex_settings_path != rec.path {
            self.workspace.panels.tex_settings_path = rec.path.clone();
            let s = self.db().texture_import_settings(&rec.path);
            self.workspace.panels.tex_settings = s;
            self.workspace.panels.tex_settings_applied = s;
        }
        let s = &mut self.workspace.panels.tex_settings;
        ui::separator_text("Import Settings");
        ui::begin_field("Texture Type");
        let mut t = s.texture_type;
        if ui::combo("##ttype", &mut t, &["Default", "Normal Map", "Sprite (2D and UI)", "Single Channel"])
            && t != s.texture_type
        {
            s.texture_type = t;
            if t == TextureImportSettings::SPRITE {
                // Usual sprite defaults.
                s.mipmaps = false;
                s.wrap = 1;
                s.filter = 1;
            }
            if t == TextureImportSettings::NORMAL_MAP || t == TextureImportSettings::SINGLE_CHANNEL {
                s.srgb = false;
            }
        }
        if s.texture_type != TextureImportSettings::NORMAL_MAP
            && s.texture_type != TextureImportSettings::SINGLE_CHANNEL
        {
            ui::begin_field("sRGB (Color)");
            ui::checkbox("##srgb", &mut s.srgb);
        }
        if s.texture_type == TextureImportSettings::SPRITE {
            // 9-slice border in source pixels, for UI Images of type Sliced / Tiled.
            let [l, b, r, t] = &mut s.sprite_border;
            let mut lr = [*l, *r];
            let mut bt = [*b, *t];
            ui::begin_field("Border Left / Right");
            if ui::input_int2("##borderLR", &mut lr) {
                [*l, *r] = lr.map(|v| v.max(0));
            }
            ui::begin_field("Border Bottom / Top");
            if ui::input_int2("##borderBT", &mut bt) {
                [*b, *t] = bt.map(|v| v.max(0));
            }
        }
        ui::begin_field("Generate Mip Maps");
        ui::checkbox("##mips", &mut s.mipmaps);
        if s.mipmaps {
            // Mipmap streaming (Project Settings > Texture Streaming): the GPU holds the levels objects need.
            ui::begin_field("Streaming Mipmaps");
            ui::checkbox("##streaming", &mut s.streaming_mipmaps);
            if s.streaming_mipmaps {
                ui::begin_field("Mip Map Priority");
                ui::slider_int("##streamprio", &mut s.streaming_priority, -128, 127);
            }
        }
        ui::begin_field("Wrap Mode");
        ui::combo("##wrap", &mut s.wrap, &["Repeat", "Clamp", "Mirror"]);
        ui::begin_field("Filter Mode");
        ui::combo("##filter", &mut s.filter, &["Point (no filter)", "Bilinear", "Trilinear"]);
        if s.filter == 2 {
            ui::begin_field("Aniso Level");
            ui::slider_int("##aniso", &mut s.aniso, 1, 16);
        }
        ui::begin_field("Max Size");
        if ui::begin_combo("##maxsize", &s.max_size.to_string()) {
            for v in [32, 64, 128, 256, 512, 1024, 2048, 4096, 8192, 16384] {
                if ui::selectable(&v.to_string(), v == s.max_size) {
                    s.max_size = v;
                }
            }
            ui::end_combo();
        }
        ui::begin_field("Web Max Size");
        let web_label = if s.web_max_size <= 0 { "Same as Max Size".to_string() } else { s.web_max_size.to_string() };
        if ui::begin_combo("##webmaxsize", &web_label) {
            if ui::selectable("Same as Max Size", s.web_max_size <= 0) {
                s.web_max_size = 0;
            }
            for v in [32, 64, 128, 256, 512, 1024, 2048, 4096] {
                if ui::selectable(&v.to_string(), v == s.web_max_size) {
                    s.web_max_size = v;
                }
            }
            ui::end_combo();
        }
        ui::begin_field("Compression");
        // Map stored compression enum (0 None, 1 Normal, 2 High, 3 Low) to ordered combo indices.
        const COMP_VALUES: [i32; 4] = [
            TextureImportSettings::COMPRESSION_NONE,
            TextureImportSettings::COMPRESSION_LOW,
            TextureImportSettings::COMPRESSION_NORMAL,
            TextureImportSettings::COMPRESSION_HIGH,
        ];
        let mut comp_idx = COMP_VALUES.iter().position(|&v| v == s.compression).unwrap_or(0) as i32;
        ui::combo(
            "##compression",
            &mut comp_idx,
            &[
                "None",
                "Low Quality (BC1 / BC3, ETC1S)",
                "Normal Quality (BC7 / BC5, ETC1S)",
                "High Quality (BC7 / BC5, UASTC)",
            ],
        );
        s.compression = COMP_VALUES[comp_idx.clamp(0, 3) as usize];
        ui::begin_field("Alpha Is Transparency");
        ui::checkbox("##alphatrans", &mut s.alpha_is_transparency);
        ui::begin_field("Read/Write Enabled");
        ui::checkbox("##readable", &mut s.readable);
        ui::begin_field("Mipmap Bias");
        ui::slider_float("##mipbias", &mut s.mipmap_bias, -4.0, 4.0);
        ui::begin_field("Compression Quality");
        ui::slider_int("##compqual", &mut s.compression_quality, 0, 100);
        if s.texture_type == TextureImportSettings::NORMAL_MAP {
            ui::begin_field("Normal Strength");
            ui::slider_float("##nrmstr", &mut s.normal_map_strength, 0.0, 4.0);
        }
        let s = *s;
        if s.texture_type == TextureImportSettings::SPRITE {
            // Secondary textures: the normal map 2D lights read (written to the .meta right away).
            let mut normal = self.db().sprite_normal_map(r);
            if self.asset_picker("Normal Map", &mut normal, "Texture") {
                let ok = self.db().set_secondary_texture(&rec.path, "_NormalMap", &normal);
                if !ok {
                    self.set_status(&format!("Could not write the normal map of {}", rec.path), 0);
                }
            }
        }
        let dirty = s != self.workspace.panels.tex_settings_applied;
        ui::begin_disabled(!dirty);
        if ui::button("Revert") {
            self.workspace.panels.tex_settings = self.workspace.panels.tex_settings_applied;
        }
        ui::same_line();
        if ui::button("Apply") {
            let ok = self.db().set_texture_import_settings(&rec.path, &s);
            if ok {
                self.workspace.panels.tex_settings_applied = s;
                self.set_status(&format!("Reimported {}", rec.path), 0);
            } else {
                self.set_status(&format!("Could not write import settings for {}", rec.path), 0);
            }
        }
        ui::end_disabled();
        ui::spacing();
        let tex = self.db().load_texture(r);
        if let Some(tex) = tex {
            if tex.source_width != 0 && (tex.source_width != tex.width || tex.source_height != tex.height) {
                ui::text(&format!(
                    "{} x {} (source {} x {})",
                    tex.width, tex.height, tex.source_width, tex.source_height
                ));
            }
            if tex.format != TextureFormat::Rgba8 {
                let f = match tex.format {
                    TextureFormat::Bc7 => "BC7",
                    TextureFormat::Bc5 => "BC5",
                    TextureFormat::Bc4 => "BC4",
                    TextureFormat::Bc3 => "BC3",
                    TextureFormat::Bc1 => "BC1",
                    TextureFormat::Etc2Rgb => "ETC2 RGB",
                    TextureFormat::Etc2Rgba => "ETC2 RGBA",
                    TextureFormat::EacR => "EAC R11",
                    TextureFormat::EacRg => "EAC RG11",
                    TextureFormat::Astc4x4 => "ASTC 4x4",
                    TextureFormat::Basis => "Basis KTX2",
                    TextureFormat::BasisNormal => "Basis Normal",
                    TextureFormat::BasisSingle => "Basis Single",
                    TextureFormat::Rgba16Float => "RGBA16F (HDR)",
                    TextureFormat::R8 => "R8",
                    TextureFormat::Rgba8 => "RGBA8",
                };
                ui::text_disabled(&format!("{f}, {} mip levels", tex.mips.len()));
            } else if s.compression != TextureImportSettings::COMPRESSION_NONE
                && (tex.width % 4 != 0 || tex.height % 4 != 0)
            {
                ui::text_disabled("Not compressed: the size is not a multiple of 4");
            } else {
                ui::text(&format!("{} x {}", tex.width, tex.height));
            }
            let w = ui::content_region_avail().x.min(256.0);
            let h = w * tex.height as f32 / tex.width.max(1) as f32;
            ui::image(&tex, Vec2::new(w, h), Vec2::new(0.0, 0.0), Vec2::new(1.0, 1.0));
        }
    }

    /// Model import settings: edited on a copy, written to the .meta on Apply (reimport).
    pub fn draw_model_import_inspector(&mut self, rec: &AssetRecord, r: &str) {
        if rec.path.to_ascii_lowercase().ends_with(".zmodel") {
            self.draw_zmodel_source_inspector(rec, r);
            ui::separator();
        }
        if self.workspace.panels.model_settings_path != rec.path {
            self.workspace.panels.model_settings_path = rec.path.clone();
            let s = zengine_anim::model_import_settings(&self.db(), &rec.path);
            // Clip names as they are in the file (an import without renames/exclusions).
            let mut names = Vec::new();
            if let Some(m) = zengine_anim::load_model(&mut self.db(), r) {
                for (i, c) in m.clips.0.iter().enumerate() {
                    let mut name = c.as_ref().map(|c| c.name.clone()).unwrap_or_default();
                    for x in &s.clips {
                        if !x.rename.is_empty() && x.rename == name {
                            name = x.name.clone();
                        }
                    }
                    if name.is_empty()
                        && let Some(x) = s.clips.get(i)
                    {
                        name = x.name.clone();
                    }
                    names.push(name);
                }
            }
            self.workspace.panels.model_clip_names = names;
            self.workspace.panels.model_settings = s.clone();
            self.workspace.panels.model_settings_applied = s;
        }
        let model = zengine_anim::load_model(&mut self.db(), r);
        let Some(model) = model else {
            ui::text_colored(red_text(), "The model could not be imported (see Console).");
            return;
        };
        let (mut tris, mut verts) = (0, 0);
        for mesh in &model.meshes {
            for p in &mesh.primitives {
                if let Some(m) = &p.mesh {
                    tris += m.indices.len() / 3;
                    verts += m.vertices.len();
                }
            }
        }
        ui::text(&format!(
            "{} nodes, {} meshes, {verts} vertices, {tris} triangles",
            model.nodes.len(),
            model.meshes.len()
        ));
        ui::text(&format!(
            "{} materials, {} textures, {} skins",
            model.materials.len(),
            model.textures.len(),
            model.skins.len()
        ));
        if ui::begin_tab_bar("##modeltabs") {
            if ui::begin_tab_item("Model") {
                let s = &mut self.workspace.panels.model_settings;
                ui::begin_field("Scale Factor");
                ui::drag_float("##mscale", &mut s.scale, 0.0001, 10000.0);
                ui::begin_field("Normals");
                ui::combo("##mnormals", &mut s.normals, &["Import", "Calculate"]);
                if s.normals == 1 {
                    ui::begin_field("Smoothing Angle");
                    ui::slider_float("##msmooth", &mut s.smoothing_angle, 0.0, 180.0);
                }
                ui::begin_field("Weld Vertices");
                ui::checkbox("##mweld", &mut s.weld_vertices);
                ui::begin_field("Generate Colliders");
                ui::checkbox("##mcoll", &mut s.generate_colliders);
                ui::begin_field("Generate Lightmap UVs");
                ui::checkbox("##mlmuv", &mut s.generate_lightmap_uvs);
                ui::begin_field("Optimize Mesh");
                ui::checkbox("##mopt", &mut s.optimize_mesh);
                ui::begin_field("Tangents");
                ui::combo("##mtang", &mut s.import_tangents, &["Import", "Calculate", "None"]);
                ui::begin_field("Import Cameras");
                ui::checkbox("##mcam", &mut s.import_cameras);
                ui::begin_field("Import Lights");
                ui::checkbox("##mlight", &mut s.import_lights);
                ui::begin_field("Preserve Hierarchy");
                ui::checkbox("##mhier", &mut s.preserve_hierarchy);
                ui::end_tab_item();
            }
            if ui::begin_tab_item("Rig") {
                let s = &mut self.workspace.panels.model_settings;
                ui::begin_field("Animation Type");
                ui::combo("##mrig", &mut s.rig, &["None", "Generic"]);
                if s.rig == 0 {
                    ui::text_disabled("Skinning is removed: skinned meshes import as rigid meshes.");
                }
                ui::end_tab_item();
            }
            if ui::begin_tab_item("Animation") {
                let names = self.workspace.panels.model_clip_names.clone();
                let s = &mut self.workspace.panels.model_settings;
                ui::begin_field("Import Animation");
                ui::checkbox("##manim", &mut s.import_animation);
                ui::begin_disabled(!s.import_animation);
                if names.is_empty() {
                    ui::text_disabled("The file has no animations.");
                }
                for (i, name) in names.iter().enumerate() {
                    let existing = s.clips.iter().position(|x| x.name == *name);
                    let mut tmp = zengine_anim::ModelImportClip {
                        name: name.clone(),
                        rename: String::new(),
                        import: true,
                        looping: true,
                    };
                    if existing.is_none()
                        && let Some(c) = model.clips.get(i)
                    {
                        tmp.looping = c.looping;
                    }
                    let e = match existing {
                        Some(k) => &mut s.clips[k],
                        None => &mut tmp,
                    };
                    let mut changed = ui::checkbox(&format!("##imp{i}"), &mut e.import);
                    ui::same_line();
                    let label = if e.rename.is_empty() { name.clone() } else { format!("{name}  ->  {}", e.rename) };
                    ui::text(&label);
                    ui::indent(0.0);
                    ui::begin_field("Name");
                    changed |= ui::input_text(&format!("##rename{i}"), &mut e.rename, 0);
                    ui::begin_field("Loop Time");
                    changed |= ui::checkbox(&format!("##loop{i}"), &mut e.looping);
                    ui::unindent(0.0);
                    if changed && existing.is_none() {
                        s.clips.push(tmp);
                    }
                }
                ui::end_disabled();
                ui::end_tab_item();
            }
            if ui::begin_tab_item("Materials") {
                ui::begin_field("Material Creation");
                ui::combo(
                    "##mmats",
                    &mut self.workspace.panels.model_settings.materials,
                    &["Import (embedded)", "None (default material)"],
                );
                if self.workspace.panels.model_settings.materials == 0 {
                    ui::separator_text("Remapped Materials");
                    for mat in model.materials.iter().flatten() {
                        // Show the original name: a remapped slot already holds the external material.
                        let mut original = mat.name.clone();
                        let remap: Vec<(String, String)> = self
                            .workspace
                            .panels
                            .model_settings
                            .remap
                            .iter()
                            .map(|(k, v)| (k.clone(), v.clone()))
                            .collect();
                        for (k, v) in &remap {
                            let loaded = self.db().load_material(v);
                            if loaded.is_some_and(|l| Arc::ptr_eq(&l, mat)) {
                                original = k.clone();
                            }
                        }
                        let mut cur =
                            self.workspace.panels.model_settings.remap.get(&original).cloned().unwrap_or_default();
                        let label = if original.is_empty() { "(unnamed)".to_string() } else { original.clone() };
                        if self.asset_picker(&label, &mut cur, "Material") {
                            if cur.is_empty() {
                                self.workspace.panels.model_settings.remap.remove(&original);
                            } else {
                                self.workspace.panels.model_settings.remap.insert(original, cur);
                            }
                        }
                    }
                    if ui::button("Extract Materials...") {
                        let n = zengine_anim::extract_model_materials(&mut self.db(), &rec.path);
                        let s = zengine_anim::model_import_settings(&self.db(), &rec.path);
                        self.workspace.panels.model_settings = s.clone();
                        self.workspace.panels.model_settings_applied = s;
                        self.set_status(&format!("{n} material(s) extracted next to {}", rec.path), 0);
                    }
                    ui::same_line();
                    ui::text_disabled("writes .mat files and remaps to them");
                }
                ui::end_tab_item();
            }
            ui::end_tab_bar();
        }
        ui::spacing();
        let dirty = self.workspace.panels.model_settings != self.workspace.panels.model_settings_applied;
        ui::begin_disabled(!dirty);
        if ui::button("Revert") {
            self.workspace.panels.model_settings = self.workspace.panels.model_settings_applied.clone();
        }
        ui::same_line();
        if ui::button("Apply") {
            let s = self.workspace.panels.model_settings.clone();
            let ok = zengine_anim::set_model_import_settings(&mut self.db(), &rec.path, &s);
            if ok {
                self.workspace.panels.model_settings_applied = s;
                self.set_status(&format!("Reimported {}", rec.path), 0);
            }
        }
        ui::end_disabled();
        ui::same_line();
        if ui::button("Instantiate") {
            self.instantiate_prefab_asset(&rec.path, None);
        }
    }

    fn draw_zmodel_source_inspector(&mut self, rec: &AssetRecord, r: &str) {
        let stamp = self.db().asset_file_stamp(r);
        if self.workspace.panels.zmodel_summary_path != rec.path
            || self.workspace.panels.zmodel_summary_stamp != stamp
            || self.workspace.panels.zmodel_summary.is_none()
        {
            let abs = self.db().absolute_path(&rec.path);
            self.workspace.panels.zmodel_summary_path = rec.path.clone();
            self.workspace.panels.zmodel_summary_stamp = stamp;
            self.workspace.panels.zmodel_summary = Some(ZModelSummary::from_file(&abs));
        }

        ui::separator_text("ZModel Source");
        if let Some(s) = self.workspace.panels.zmodel_summary.clone() {
            if let Some(err) = &s.error {
                ui::text_colored(red_text(), &format!("Failed to read .zmodel: {err}"));
            } else {
                ui::text(&format!(
                    "{} part(s), {} base vertices, {} faces, {} modifier(s)",
                    s.parts.len(),
                    s.total_verts,
                    s.total_faces,
                    s.total_modifiers
                ));
                let layered = s.materials.iter().filter(|(_, l)| *l > 0).count();
                let recipe_str = match s.recipe_steps {
                    Some(n) => format!("recipe ({n} steps)"),
                    None => "no recipe".into(),
                };
                ui::text_disabled(&format!(
                    "{} material(s) ({layered} layered), {} texture(s), {} bone(s), {} curve(s), {recipe_str}",
                    s.materials.len(),
                    s.embedded_textures,
                    s.bones,
                    s.curves,
                ));
                if !s.parts.is_empty() && ui::collapsing_header("Parts##zmodel_parts", 0) {
                    for (name, role, v, f, m) in &s.parts {
                        if *m > 0 {
                            ui::bullet_text(&format!("{name} [{role}] — {v}v / {f}f, {m} mod(s)"));
                        } else {
                            ui::bullet_text(&format!("{name} [{role}] — {v}v / {f}f"));
                        }
                    }
                }
                if !s.materials.is_empty() && ui::collapsing_header("Materials##zmodel_mats", 0) {
                    for (name, layers) in &s.materials {
                        if *layers > 0 {
                            ui::bullet_text(&format!("{name} ({layers} layer(s))"));
                        } else {
                            ui::bullet_text(name);
                        }
                    }
                }
            }
        }

        if ui::button("Reload & Sync Scene") {
            let synced = {
                let mut db = self.engine.db().borrow_mut();
                db.invalidate_asset(r);
                let mut scene = self.engine.scene().borrow_mut();
                let n = zengine_anim::sync_model_instances(&mut db, &mut scene, r);
                let now = db.asset_file_stamp(r);
                if now != 0 {
                    self.model_sync_stamps.insert(r.to_owned(), now);
                }
                n
            };
            self.workspace.panels.zmodel_summary_stamp = 0;
            if synced > 0 {
                self.engine.mark_scene_dirty();
            }
            self.set_status(&format!("Reloaded {} ({synced} scene instance(s) synced)", file_name(&rec.path)), 0);
        }
        ui::same_line();
        if ui::button("Export GLB") {
            let abs = self.db().absolute_path(&rec.path);
            let glb_abs = abs.with_extension("glb");
            match zengine_model::ModelDocument::load_file(&abs)
                .and_then(|doc| zengine_model::glb::export_glb_file(&doc, &glb_abs))
            {
                Ok(()) => {
                    self.db().refresh();
                    let rel_glb = Path::new(&rec.path).with_extension("glb");
                    self.set_status(&format!("Exported {}", rel_glb.display()), 0);
                }
                Err(e) => {
                    self.set_status(&format!("Export GLB failed: {e}"), 2);
                }
            }
        }
    }
}

// ------------------------------------------------------------------ project

fn write_text(path: &Path, text: &str) -> bool {
    files::write_text_file(path, text).is_ok()
}

impl EditorApp {
    /// Assets > Import New Asset: files picked in a native dialog are copied into the folder open in the Project panel
    /// (as a drop from the file manager); a single file gets selected.
    pub fn import_new_assets(&mut self) {
        const MODELS: &[&str] = &["fbx", "gltf", "glb", "obj", "zmodel"];
        const TEXTURES: &[&str] = &["png", "jpg", "jpeg", "bmp", "tga", "hdr"];
        const AUDIO: &[&str] = &["wav", "ogg", "mp3"];
        const OTHER: &[&str] =
            &["ttf", "otf", "cs", "hlsl", "shader", "compute", "uxml", "uss", "txt", "json", "md", "zenginepackage"];
        let all: Vec<&str> = [MODELS, TEXTURES, AUDIO, OTHER].concat();
        let files = platform::pick_open_files(
            "Import New Asset",
            &[
                ("All supported assets", &all),
                ("Models", MODELS),
                ("Textures", TEXTURES),
                ("Audio", AUDIO),
                ("All files", &["*"]),
            ],
        );
        if files.is_empty() {
            return;
        }
        self.import_external_files(&files);
        if let [f] = files.as_slice()
            && let Some(name) = f.file_name()
        {
            let path = format!("{}/{}", self.current_folder, name.display());
            if self.db().find_by_path(&path).is_some() {
                self.select_new_asset(path);
            }
        }
        let msg = format!("Imported {} file(s) into {}", files.len(), self.current_folder);
        self.set_status(&msg, 0);
    }

    /// Files dropped on the window: copied into the folder open in the Project window (packages open the import
    /// window).
    pub fn import_external_files(&mut self, files_in: &[PathBuf]) {
        for f in files_in {
            if f.extension().is_some_and(|e| e == "zenginepackage") {
                self.open_import_package(f);
                continue;
            }
            let dest = self.db().absolute_path(&self.current_folder);
            if let Some(name) = f.file_name() {
                let _ = std::fs::copy(f, dest.join(name));
            }
        }
        self.db().refresh();
    }

    fn new_folder_in_current(&mut self) {
        let folder = self.current_folder.clone();
        let p = {
            let mut db = self.db();
            let p = db.unique_path(&folder, "New Folder", "");
            let _ = std::fs::create_dir_all(db.absolute_path(&p));
            db.refresh();
            p
        };
        self.renaming_asset = p;
        self.focus_rename = true;
    }

    fn select_new_asset(&mut self, path: String) {
        self.selected_asset = path;
        self.selected = 0;
    }

    /// A new tile asset (`<folder>/<name>.tile`, unique name): its path.
    fn new_tile_asset(&mut self, name: &str, kind: i32) -> String {
        let folder = self.current_folder.clone();
        let mut db = self.db();
        let rel = db.unique_path(&folder, name, ".tile");
        let t = zengine_tilemap::TileAsset { kind, ..Default::default() };
        write_text(&db.absolute_path(&rel), &crate::json_dump(&t.to_json(), 2));
        db.refresh();
        rel
    }

    /// A new animation clip asset (`<folder>/<name>.anim`, unique name): its path.
    fn new_animation_asset(&mut self, name: &str) -> String {
        let folder = self.current_folder.clone();
        let mut db = self.db();
        let rel = db.unique_path(&folder, name, ".anim");
        let c = zengine_anim::AnimationClip { name: name.to_string(), ..Default::default() };
        write_text(&db.absolute_path(&rel), &(crate::json_dump(&c.to_json(), 2) + "\n"));
        db.refresh();
        rel
    }

    fn new_controller_asset(&mut self, name: &str) -> String {
        let folder = self.current_folder.clone();
        zengine_anim::create_controller_asset(&mut self.db(), &folder, name)
    }

    /// "Create" entries of ScriptableObject classes with \[CreateAssetMenu\] (sorted by order; '/' in a menu name
    /// makes submenus). A picked entry creates the asset with the class's default values and selects it.
    fn draw_scriptable_create_items(&mut self) {
        fn tree<'a>(
            items: &'a [(i32, String, String, String)],
            prefix: &str,
        ) -> Option<&'a (i32, String, String, String)> {
            let mut picked = None;
            let mut subs: Vec<&str> = Vec::new();
            for item in items {
                let Some(rest) = item.1.strip_prefix(prefix) else { continue };
                match rest.split_once('/') {
                    None => {
                        if menu::menu_item(rest, None, false, true) {
                            picked = Some(item);
                        }
                    }
                    Some((sub, _)) => {
                        if subs.contains(&sub) {
                            continue;
                        }
                        subs.push(sub);
                        if menu::begin_menu(sub, true) {
                            picked = tree(items, &format!("{prefix}{sub}/")).or(picked);
                            menu::end_menu();
                        }
                    }
                }
            }
            picked
        }
        let classes = self.engine.scripts().scriptable_classes();
        let mut items: Vec<(i32, String, String, String)> = classes
            .iter()
            .filter_map(|c| c.menu.as_ref().map(|(m, f, o)| (*o, m.clone(), f.clone(), c.name.clone())))
            .collect();
        if items.is_empty() {
            return;
        }
        items.sort();
        if let Some((_, _, file, class)) = tree(&items, "").cloned()
            && let Some(p) = self.create_scriptable_asset(&class, &file)
        {
            self.select_new_asset(p);
        }
        menu::separator();
    }

    /// A new ScriptableObject asset of `class` in the folder open in the Project window: its path.
    pub fn create_scriptable_asset(&mut self, class: &str, file_name: &str) -> Option<String> {
        let json = self.engine.scripts().new_scriptable_json(class)?;
        let folder = self.current_folder.clone();
        let name = file_name.trim_suffix(".asset");
        let name = if name.is_empty() { "New Asset" } else { name };
        Some(self.db().create_text_asset(&folder, name, ".asset", &(json + "\n")))
    }

    /// The Project window's "+ Create" menu (menu adapter calls).
    pub fn draw_project_create_items(&mut self) {
        let folder = self.current_folder.clone();
        self.draw_scriptable_create_items();
        if menu::menu_item("Folder", None, false, true) {
            self.new_folder_in_current();
        }
        if menu::menu_item("C# Script", None, false, true) {
            let p = zengine_script::templates::create_script_asset(&mut self.db(), &folder, "NewBehaviour");
            self.select_new_asset(p);
        }
        self.draw_script_template_menu();
        if menu::menu_item("Material", None, false, true) {
            let p = self.db().create_material_asset(&folder, "New Material");
            self.select_new_asset(p);
        }
        if menu::menu_item("Render Texture", None, false, true) {
            let p = {
                let mut db = self.db();
                let p = db.unique_path(&folder, "New Render Texture", ".renderTexture");
                let text = r#"{"width": 256, "height": 256, "filterMode": 1, "wrapMode": 1}"#;
                write_text(&db.absolute_path(&p), &format!("{text}\n"));
                db.refresh();
                p
            };
            self.select_new_asset(p);
        }
        if menu::menu_item("Render Pipeline Asset", None, false, true) {
            let p = {
                let mut db = self.db();
                let p = db.unique_path(&folder, "New Render Pipeline", ".rpipeline");
                let asset = zengine_render::RenderPipelineAsset::default();
                let text = serde_json::to_string_pretty(&asset.to_json()).unwrap_or_else(|_| "{}".into());
                write_text(&db.absolute_path(&p), &format!("{text}\n"));
                db.refresh();
                p
            };
            self.select_new_asset(p);
        }
        if menu::begin_menu("Shader", true) {
            for (label, kind) in
                [("Unlit Shader", 0), ("Lit Shader", 1), ("Compute Shader", 2), ("Ray Tracing Shader", 3)]
            {
                if menu::menu_item(label, None, false, true) {
                    let p = self.create_shader_asset(&folder, kind);
                    self.select_new_asset(p);
                }
            }
            menu::separator();
            for (label, sub, target) in [
                ("Lit Shader Graph", false, "Lit"),
                ("Unlit Shader Graph", false, "Unlit"),
                ("Sub Graph", true, "Unlit"),
            ] {
                if menu::menu_item(label, None, false, true) {
                    let p = self.create_shader_graph_asset(&folder, sub, target);
                    self.select_new_asset(p.clone());
                    self.open_shader_graph(&p);
                }
            }
            menu::end_menu();
        }
        if menu::begin_menu("Visual Effects", true) {
            if menu::menu_item("Visual Effect Graph", None, false, true) {
                let p = self.create_vfx_asset(&folder);
                self.select_new_asset(p.clone());
                self.open_vfx_graph(&p);
            }
            menu::end_menu();
        }
        if menu::menu_item("Input Actions", None, false, true) {
            let p = self.create_input_actions_asset(&folder);
            self.select_new_asset(p);
        }
        if menu::begin_menu("UI Toolkit", true) {
            if menu::menu_item("UI Document", None, false, true) {
                let p = self.create_ui_document_asset(&folder);
                self.select_new_asset(p.clone());
                self.open_ui_builder(&p);
            }
            if menu::menu_item("Style Sheet", None, false, true) {
                let p = {
                    let mut db = self.db();
                    let p = db.unique_path(&folder, "NewStyleSheet", ".uss");
                    write_text(&db.absolute_path(&p), ".my-class {\n    color: white;\n}\n");
                    db.refresh();
                    p
                };
                self.select_new_asset(p);
            }
            menu::end_menu();
        }
        if menu::begin_menu("2D", true) {
            for (label, name, kind) in
                [("Tile", "New Tile", 0), ("Rule Tile", "New Rule Tile", 1), ("Animated Tile", "New Animated Tile", 2)]
            {
                if menu::menu_item(label, None, false, true) {
                    let p = self.new_tile_asset(name, kind);
                    self.select_new_asset(p);
                }
            }
            if menu::menu_item("Tile Palette", None, false, true) {
                let p = self.create_palette_asset(&folder, "New Palette");
                self.select_new_asset(p);
                self.show.tile_palette = true;
            }
            menu::end_menu();
        }
        if menu::menu_item("Audio Mixer", None, false, true) {
            let (p, r) = {
                let mut db = self.db();
                let p = zengine_audio::create_mixer_asset(&mut db, &folder, "New Mixer");
                let r = db.ref_from_path(&p);
                (p, r)
            };
            self.select_new_asset(p);
            let mut settings = self.engine.settings_mut();
            if settings.audio_mixer.is_empty() {
                settings.audio_mixer = r;
            }
        }
        if menu::menu_item("Animation Clip", None, false, true) {
            let p = self.new_animation_asset("New Animation");
            self.select_new_asset(p);
        }
        if menu::menu_item("Animator Controller", None, false, true) {
            let p = self.new_controller_asset("New Controller");
            self.select_new_asset(p);
        }
        if menu::menu_item("Scene", None, false, true) {
            let p = {
                let mut db = self.db();
                let p = db.unique_path(&folder, "New Scene", ".scene");
                let mut tmp = Scene::new();
                tmp.name = "New Scene".into();
                write_text(&db.absolute_path(&p), &(crate::json_dump(&SceneSerializer::save(&tmp), 2) + "\n"));
                db.refresh();
                p
            };
            self.select_new_asset(p);
        }
    }

    /// The Project window's "+ Create" menu: the create entries plus "Import New Asset..." (the "Create" submenus
    /// of the context menus keep import next to Paste instead).
    pub fn draw_project_plus_create_items(&mut self) {
        self.draw_project_create_items();
        menu::separator();
        if menu::menu_item("Import New Asset...", None, false, true) {
            self.import_new_assets();
        }
    }

    /// Context menu items of an asset in the Project window; "Delete" sets `delete_request`.
    pub fn draw_asset_context_items(&mut self, rec: &AssetRecord, delete_request: &mut String) {
        let r = rec;
        // A folder gets the same create entries as "+ Create"; the new asset goes into that folder.
        if r.is_folder && menu::begin_menu("Create", true) {
            let previous = std::mem::replace(&mut self.current_folder, r.path.clone());
            self.draw_project_create_items();
            self.current_folder = previous;
            menu::end_menu();
            menu::separator();
        }
        if r.asset_type == AssetType::Scene && menu::menu_item("Open", None, false, true) {
            self.request_open_scene(&r.path);
        }
        if matches!(r.asset_type, AssetType::Prefab | AssetType::Model)
            && menu::menu_item("Instantiate", None, false, true)
        {
            self.instantiate_prefab_asset(&r.path, None);
        }
        if r.asset_type == AssetType::Prefab && menu::menu_item("Open Prefab", None, false, true) {
            self.open_prefab_stage(&r.path);
        }
        if r.asset_type == AssetType::Prefab && menu::menu_item("Create Prefab Variant", None, false, true) {
            let out = prefab::create_variant(&mut self.db(), &r.guid.to_string());
            match out {
                Some(out) => {
                    self.selected_asset = out.clone();
                    self.set_status(&format!("Created variant {out}"), 0);
                }
                None => self.set_status("Could not create the variant", 0),
            }
        }
        if r.asset_type == AssetType::Script && menu::menu_item("Open in editor", None, false, true) {
            let abs = self.db().absolute_path(&r.path);
            self.open_script(&abs, 0);
        }
        if menu::menu_item("Rename", Some("F2"), false, true) {
            self.renaming_asset = r.path.clone();
            self.focus_rename = true;
        }
        if menu::menu_item("Show in Explorer", None, false, true) {
            platform::reveal_in_explorer(&self.db().absolute_path(&r.path));
        }
        if menu::menu_item("Copy", self.shortcut_text("Edit/Copy").as_deref(), false, true) {
            self.copy_assets_to_clipboard(std::slice::from_ref(&r.path), false);
        }
        if menu::menu_item("Cut", self.shortcut_text("Edit/Cut").as_deref(), false, true) {
            self.copy_assets_to_clipboard(std::slice::from_ref(&r.path), true);
        }
        // Paste goes into a folder; on a file it would have no target.
        if r.is_folder
            && menu::menu_item("Paste", self.shortcut_text("Edit/Paste").as_deref(), false, self.clipboard_has_assets())
        {
            self.paste_assets_into(&r.path);
        }
        if !r.is_folder && menu::menu_item("Duplicate", None, false, true) {
            let copy = self.db().duplicate_asset(&r.path);
            if let Some(copy) = copy.filter(|c| !c.is_empty()) {
                self.selected_asset = copy.clone();
                self.set_status(&format!("Duplicated as {copy}"), 0);
            }
        }
        if menu::menu_item("Delete", None, false, true) {
            *delete_request = r.path.clone();
        }
        menu::separator();
        if !r.is_folder && menu::menu_item("Reimport", None, false, true) {
            self.reimport_asset(&r.path);
        }
        if !r.is_folder && menu::menu_item("Select Dependencies", None, false, true) {
            self.show_asset_dependencies(&r.path);
        }
        if !r.is_folder && menu::menu_item("Find References In Project", None, false, true) {
            self.show_asset_references(&r.path, false);
        }
        if !r.is_folder && menu::menu_item("Find References In Scene", None, false, true) {
            self.show_asset_references(&r.path, true);
        }
        if menu::menu_item("Export Package...", None, false, true) {
            self.open_export_package(std::slice::from_ref(&r.path));
        }
        self.draw_script_menu_items("Assets/", 0, true);
    }

    /// Context menu of the empty area of the Project window: a "Create" submenu with the same entries as
    /// "+ Create", then clipboard and import actions.
    pub fn draw_project_background_items(&mut self) {
        let folder = self.current_folder.clone();
        if menu::begin_menu("Create", true) {
            self.draw_project_create_items();
            menu::end_menu();
        }
        menu::separator();
        if menu::menu_item("Paste", self.shortcut_text("Edit/Paste").as_deref(), false, self.clipboard_has_assets()) {
            self.paste_assets_into(&folder);
        }
        if menu::menu_item("Import New Asset...", None, false, true) {
            self.import_new_assets();
        }
        if menu::menu_item("Show in Explorer", None, false, true) {
            platform::reveal_in_explorer(&self.db().absolute_path(&folder));
        }
        self.draw_script_menu_items("Assets/", 0, true);
    }

    /// Opens an asset with its editor, as a double click in the Project window does (folders open in the Project
    /// window).
    pub fn open_asset(&mut self, path: &str) {
        let Some(r) = self.db().find_by_path(path).cloned() else { return };
        let is_graph = r.path.ends_with(".shadergraph") || r.path.ends_with(".shadersubgraph");
        if r.is_folder {
            self.current_folder = r.path.clone();
        } else if r.asset_type == AssetType::Scene {
            self.request_open_scene(&r.path);
        } else if r.asset_type == AssetType::Prefab {
            self.open_prefab_stage(&r.path);
        } else if is_graph {
            self.open_shader_graph(&r.path);
        } else if r.asset_type == AssetType::VisualEffect {
            self.open_vfx_graph(&r.path);
        } else if r.asset_type == AssetType::TilePalette {
            self.show.tile_palette = true;
        } else if r.asset_type == AssetType::VisualTreeAsset {
            self.open_ui_builder(&r.path);
        } else if matches!(r.asset_type, AssetType::Model | AssetType::Custom) {
            self.instantiate_prefab_asset(&r.path, None);
        } else if r.asset_type == AssetType::Animation {
            self.open_clip_in_editor(&r.path);
        } else if r.asset_type == AssetType::Controller {
            self.open_controller_in_editor(&r.path);
        } else if r.asset_type == AssetType::Script {
            let abs = self.db().absolute_path(&r.path);
            self.open_script(&abs, 0);
        } else if r.asset_type == AssetType::Text {
            platform::open_with_shell(&self.db().absolute_path(&r.path));
        }
    }

    /// Renames an asset file or folder (keeps the extension and the .meta file).
    pub fn rename_asset(&mut self, path: &str, new_name: &str) -> bool {
        if new_name.is_empty() || is_project_root(path) {
            return false;
        }
        let mut db = self.db();
        let from = db.absolute_path(path);
        let ext = if from.is_dir() {
            String::new()
        } else {
            from.extension().map(|e| format!(".{}", e.display())).unwrap_or_default()
        };
        let Some(parent) = from.parent() else { return false };
        let to = parent.join(format!("{new_name}{ext}"));
        if to == from || to.exists() || std::fs::rename(&from, &to).is_err() {
            return false;
        }
        let meta = |p: &Path| PathBuf::from(format!("{}.meta", p.display()));
        if meta(&from).exists() {
            let _ = std::fs::rename(meta(&from), meta(&to));
        }
        db.refresh();
        true
    }

    /// Moves an asset (with its .meta) into a folder.
    pub fn move_asset_to_folder(&mut self, src: &str, folder: &str) -> bool {
        let mut db = self.db();
        let from = db.absolute_path(src);
        let Some(name) = from.file_name() else { return false };
        let to = db.absolute_path(folder).join(name);
        if from == to || to.exists() || folder == src || folder.starts_with(&format!("{src}/")) {
            return false;
        }
        if std::fs::rename(&from, &to).is_err() {
            return false;
        }
        let meta = |p: &Path| PathBuf::from(format!("{}.meta", p.display()));
        if meta(&from).exists() {
            let _ = std::fs::rename(meta(&from), meta(&to));
        }
        db.refresh();
        true
    }

    /// Puts assets on the clipboard (a cut is a deferred move: the asset stays until it is pasted).
    pub fn copy_assets_to_clipboard(&mut self, paths: &[String], cut: bool) {
        // The top-level folders are the database roots: they are copied as a whole at most, never cut.
        let paths: Vec<String> = paths
            .iter()
            .filter(|p| self.db().find_by_path(p).is_some() && !(cut && is_project_root(p)))
            .cloned()
            .collect();
        if paths.is_empty() {
            return;
        }
        self.cut_asset = if cut { paths[0].clone() } else { String::new() };
        let text = serde_json::json!({"format": ASSETS_CLIPBOARD_FORMAT, "cut": cut, "paths": paths});
        gui::set_clipboard_text(&serde_json::to_string(&text).unwrap_or_default());
        let verb = if cut { "Cut" } else { "Copied" };
        self.set_status(&format!("{verb} {}", paths.join(", ")), 0);
    }

    /// Whether the clipboard holds copied assets.
    pub fn clipboard_has_assets(&self) -> bool {
        gui::clipboard_text().contains(ASSETS_CLIPBOARD_FORMAT)
    }

    /// Pastes the clipboard assets into a folder: a cut asset moves (its GUID is kept), a copied one is copied
    /// with new GUIDs. The pasted asset becomes the selection. Returns whether anything was pasted.
    pub fn paste_assets_into(&mut self, folder: &str) -> bool {
        let Ok(j) = serde_json::from_str::<Json>(&gui::clipboard_text()) else { return false };
        if j.get("format").and_then(Json::as_str) != Some(ASSETS_CLIPBOARD_FORMAT) {
            return false;
        }
        let cut = j.get("cut").and_then(Json::as_bool).unwrap_or(false);
        let paths: Vec<String> = j
            .get("paths")
            .and_then(Json::as_array)
            .map(|a| a.iter().filter_map(|p| p.as_str().map(str::to_string)).collect())
            .unwrap_or_default();
        let mut moved: Vec<String> = Vec::new();
        let mut out = String::new();
        let mut ok = 0;
        for path in &paths {
            if cut {
                if self.move_asset_to_folder(path, folder) {
                    let name =
                        Path::new(path).file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
                    let to = format!("{folder}/{name}");
                    moved.push(to.clone());
                    out = to;
                    ok += 1;
                }
            } else if let Some(copy) = self.db().copy_asset_to_folder(path, folder) {
                out = copy;
                ok += 1;
            }
        }
        if ok == 0 {
            self.set_status(&format!("Could not paste into {folder}"), 0);
            return false;
        }
        if cut {
            // The cut is consumed: what is on the clipboard now copies.
            let text = serde_json::json!({"format": ASSETS_CLIPBOARD_FORMAT, "cut": false, "paths": moved});
            gui::set_clipboard_text(&serde_json::to_string(&text).unwrap_or_default());
            self.cut_asset.clear();
        }
        self.select_new_asset(out.clone());
        let verb = if cut { "Moved to" } else { "Pasted as" };
        let msg = if ok == 1 { format!("{verb} {out}") } else { format!("Pasted {ok} assets into {folder}") };
        self.set_status(&msg, 0);
        true
    }

    /// Opens the Delete confirmation for an asset.
    pub fn request_delete_asset(&mut self, path: &str) {
        if is_project_root(path) {
            self.set_status(&format!("{path} is a project folder and cannot be deleted"), 0);
            return;
        }
        self.dialog_text = path.to_string();
        self.dialog = Dialog::DeleteAsset;
    }
}

#[cfg(test)]
mod zmodel_inspector_tests {
    use super::*;

    #[test]
    fn zmodel_summary_reads_parts_materials_layers_and_skeleton() {
        let mut doc = zengine_model::ModelDocument::new("Crate");
        let mut body = zengine_model::ModelPart::new(
            "Body",
            zengine_model::primitives::cube(zengine_math::Vec3::ONE, zengine_math::Vec3::ZERO, 1),
        );
        body.modifiers.push(zengine_model::Modifier::WeightedNormals { auto_smooth_deg: 60.0 });
        doc.parts.push(body);
        doc.parts.push(zengine_model::ModelPart::new(
            "Lid",
            zengine_model::primitives::cube(zengine_math::Vec3::new(1.0, 0.2, 1.0), zengine_math::Vec3::ZERO, 1),
        ));

        let mut stack = zengine_model::material_stack::MaterialStack { size: 16, padding: 2, layers: Vec::new() };
        stack.layers.push(zengine_model::material_stack::MaterialLayer {
            name: "Paint".into(),
            visible: true,
            locked: false,
            opacity: 1.0,
            blend: zengine_model::paint::Blend::Normal,
            channels: Vec::new(),
            mask: None,
            kind: zengine_model::material_stack::LayerKind::Fill {
                albedo: Some([200, 50, 25]),
                roughness: Some(0.5),
                metallic: Some(0.0),
                emissive: None,
                height: None,
                normal: None,
                occlusion: None,
            },
        });
        doc.materials[0].name = "PaintedWood".into();
        doc.materials[0].layers = Some(stack);

        doc.skeleton.bones.push(zengine_model::SkeletonBone {
            name: "Root".into(),
            parent: None,
            head: [0.0, 0.0, 0.0],
            tail: [0.0, 1.0, 0.0],
            roll_deg: 0.0,
            inverse_bind_matrix: None,
        });

        let path = std::env::temp_dir().join(format!("zengine_m110_summary_{}.zmodel", std::process::id()));
        doc.save_file(&path).unwrap();

        let summary = ZModelSummary::from_file(&path);
        assert!(summary.error.is_none(), "unexpected error: {:?}", summary.error);
        assert_eq!(summary.name, "Crate");
        assert_eq!(summary.parts.len(), 2);
        assert_eq!(summary.total_verts, 16);
        assert_eq!(summary.total_faces, 12);
        assert_eq!(summary.total_modifiers, 1);
        assert_eq!(summary.materials, vec![("PaintedWood".to_owned(), 1)]);
        assert_eq!(summary.bones, 1);
        assert!(is_prefab("Assets/Models/crate.zmodel"));

        let _ = std::fs::remove_file(&path);
    }
}
