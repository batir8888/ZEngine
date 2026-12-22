//! Settings windows on UI Toolkit (C++ `SettingsUITK.cpp`, 556 lines): Preferences, Project Settings (player,
//! audio, editor, tags, sorting layers, script execution order, physics & time, shadows, layers and collision
//! matrix), the contents of the Lighting, Navigation and Physics Debugger windows, `[SettingsProvider]` pages of
//! scripts, and the shared field helpers `AssetField` / `SceneObjectField`.
//!
//! The windows around these contents belong to other modules (`lighting_window`, `navigation_window`, `scene_view`
//! for the Physics Debugger); state they own is reached through the bindings passed in ([`NavigationUiBinding`],
//! [`PhysicsDebuggerBinding`]). `[SettingsProvider]` pages are those the scripting module lists
//! (`editor_scripting.script_settings`, refreshed by `refresh_script_extras`). (`ToolkitWindow` / `ToolkitPanel` are
//! `EditorApp::toolkit_window` / `toolkit_panel`.)
//!
//! Project settings and the scene's settings live behind the engine's `RefCell`s, so their fields are bound with
//! get / set closures instead of the C++ references (`TextAt` and friends).

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use zengine_assets::AssetType;
use zengine_core::{Json, ObjectId};
use zengine_math::{Color, Vec3};
use zengine_scene::components::NavMeshSurface;
use zengine_ui::uitk::{
    ColorField, Element, EventType, Handle, StyleSheet, TabView, TextField, VectorField, VisualElement,
};

use crate::app::{Dialog, EditorApp};
use crate::form::{Form, ObjectField, ObjectFieldExt, editing};

#[derive(Default)]
pub struct State {}

/// State of the Navigation window used by its content (C++ `showNavMesh_`, `showNavPaths_`, `navReport_`).
#[derive(Clone, Copy)]
pub struct NavigationUiBinding {
    pub show_nav_mesh: fn(&mut EditorApp) -> &mut bool,
    pub show_nav_paths: fn(&mut EditorApp) -> &mut bool,
    /// The report of the last bake (empty: hidden).
    pub report: fn(&EditorApp) -> String,
}

/// State of the Physics Debugger used by its content (C++ `physDebug_`, `physDebugStats_`).
#[derive(Clone, Copy)]
pub struct PhysicsDebuggerBinding {
    pub colliders: fn(&mut EditorApp) -> &mut bool,
    pub contacts: fn(&mut EditorApp) -> &mut bool,
    pub selected_only: fn(&mut EditorApp) -> &mut bool,
    /// Colliders, awake bodies, sleeping bodies, contacts.
    pub stats: fn(&EditorApp) -> [i32; 4],
}

/// Inspector field type name -> asset type (C++ `AssetTypeForPicker`; unknown names: Texture).
pub fn asset_type_for_picker(t: &str) -> AssetType {
    match t {
        "Mesh" => AssetType::Mesh,
        "Material" => AssetType::Material,
        "Audio" => AssetType::Audio,
        "AnimationClip" => AssetType::Animation,
        "AnimatorController" => AssetType::Controller,
        "Font" => AssetType::Font,
        "Model" => AssetType::Model,
        "Prefab" => AssetType::Prefab,
        "Tile" => AssetType::Tile,
        "TilePalette" => AssetType::TilePalette,
        "Scene" => AssetType::Scene,
        "Script" => AssetType::Script,
        "Text" => AssetType::Text,
        "Shader" => AssetType::Shader,
        "Timeline" => AssetType::Timeline,
        "VisualTreeAsset" => AssetType::VisualTreeAsset,
        "StyleSheet" => AssetType::StyleSheet,
        "ScriptableObject" => AssetType::ScriptableObject,
        "RenderPipeline" => AssetType::RenderPipeline,
        "RenderTexture" => AssetType::RenderTexture,
        _ => AssetType::Texture,
    }
}

/// Whether a picker for assets of type `want` takes an asset of type `t` (texture fields take render textures).
pub fn picker_accepts(want: AssetType, t: AssetType) -> bool {
    t == want || (want == AssetType::Texture && t == AssetType::RenderTexture)
}

/// The name shown for an asset reference: the file name without extension, "X (builtin)" for builtins.
pub fn asset_display_name(r: &str) -> String {
    if r.is_empty() {
        return String::new();
    }
    if let Some(b) = r.strip_prefix("builtin:") {
        return format!("{b} (builtin)");
    }
    let Some(e) = zengine_engine::Engine::current() else { return r.to_string() };
    let Ok(db) = e.db().try_borrow() else { return r.to_string() };
    let p = db.path_from_ref(r);
    if p.is_empty() {
        return format!("{r} (missing)");
    }
    std::path::Path::new(&p).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or(p)
}

// ------------------------------------------------------------------ field helpers

/// A vector field of `n` floats bound with get / set (C++ `VectorAt` on data behind a `RefCell`).
pub fn vector_in(
    f: &mut Form<EditorApp>,
    label: &str,
    n: usize,
    get: impl Fn(&mut EditorApp) -> Vec<f32> + 'static,
    set: impl Fn(&mut EditorApp, &[f32]) + 'static,
) -> Handle<VectorField> {
    let v = f.add(VectorField::new(n));
    if !label.is_empty() {
        v.set_label(label);
    }
    let el = v.el();
    let q = f.queue();
    let set = Rc::new(set);
    el.register_callback(EventType::Change, move |ev| {
        if ev.target != Some(el) {
            return;
        }
        let a = el.get_value_json();
        let vals: Vec<f32> = (0..n).map(|i| a.get(i).and_then(|x| x.as_f64()).unwrap_or(0.0) as f32).collect();
        let set = set.clone();
        q.push(move |app| set(app, &vals));
    });
    f.on_sync(move |app| {
        if editing(el) {
            return;
        }
        let a = Json::Array(get(app).iter().take(n).map(|&x| Json::from(x as f64)).collect());
        if a != el.get_value_json() {
            el.set_value_json(&a, false);
        }
    });
    v
}

/// A colour field bound with get / set (C++ `ColorAt` on data behind a `RefCell`).
pub fn color_in(
    f: &mut Form<EditorApp>,
    label: &str,
    alpha: bool,
    get: impl Fn(&mut EditorApp) -> Color + 'static,
    set: impl Fn(&mut EditorApp, Color) + 'static,
) -> Handle<ColorField> {
    let c = f.add(ColorField::new(label));
    c.kind().show_alpha.set(alpha);
    let el = c.el();
    let q = f.queue();
    let set = Rc::new(set);
    el.register_callback(EventType::Change, move |ev| {
        if ev.target != Some(el) {
            return;
        }
        let v = c.value();
        let set = set.clone();
        q.push(move |app| set(app, v));
    });
    f.on_sync(move |app| {
        let mut v = get(app);
        if !alpha {
            v.a = 1.0;
        }
        let cur = c.value();
        if !editing(el) && (v.r != cur.r || v.g != cur.g || v.b != cur.b || v.a != cur.a) {
            c.set_value(v, false);
        }
    });
    c
}

fn vec3(v: Vec3) -> Vec<f32> {
    vec![v.x, v.y, v.z]
}

fn join(v: &[String]) -> String {
    v.iter().map(|x| format!("{x}\n")).collect()
}

/// A row of [text field][button] that adds the typed name to a list (C++ `AddNameRow`).
fn add_name_row(
    f: &mut Form<EditorApp>,
    placeholder: &str,
    button: &str,
    add: impl Fn(&mut EditorApp, &str) -> bool + 'static,
) {
    f.begin_row("");
    let t = f.add(TextField::new(""));
    t.input().set_placeholder(placeholder);
    t.set_inline_style("width: 200px; flex-grow: 0");
    let q = f.queue();
    let add = Rc::new(add);
    let commit = Rc::new(move || {
        let v = t.value();
        if v.is_empty() {
            return;
        }
        let add = add.clone();
        q.push(move |a| {
            if add(a, &v) {
                t.set_value("", false);
            }
        });
    });
    {
        let commit = commit.clone();
        t.input().set_on_commit(move || commit());
    }
    f.btn_plain(button, "ed-mini").set_clicked(move || commit());
    f.end();
}

fn solution_format_index(s: &str) -> i32 {
    match s {
        "sln" => 1,
        "slnx" => 2,
        _ => 0,
    }
}

const UI_SCALES: [f32; 8] = [0.75, 0.9, 1.0, 1.1, 1.25, 1.5, 1.75, 2.0];

// ------------------------------------------------------------------ settings window layout

const SETTINGS_USS: &str = r#"
.st-split { flex-direction: row; flex-grow: 1; flex-shrink: 1; }
.st-side { width: 200px; flex-shrink: 0; background-color: var(--bg-chrome); border-right-width: 1px; border-color: var(--line); padding: 8px 0 6px 0; }
.st-search { margin: 0 8px 8px 8px; }
.st-nav { flex-grow: 1; }
.st-nav-group { color: var(--text-muted); font-size: 12px; padding: 10px 14px 3px 14px; }
.ed-window .st-item {
    background-color: rgba(0, 0, 0, 0); border-width: 0; border-left-width: 3px; border-color: rgba(0, 0, 0, 0); border-radius: 0;
    -unity-text-align: middle-left; padding: 0 10px 0 13px; margin: 0; min-height: 26px; color: var(--text);
}
.ed-window .st-item:hover { background-color: var(--bg-header); color: var(--text-strong); }
.ed-window .st-item--on, .ed-window .st-item--on:hover { background-color: var(--accent-tint); border-color: var(--accent); color: var(--text-strong); }
.st-nav-empty { color: var(--text-muted); padding: 6px 14px; white-space: normal; }
.st-main { flex-grow: 1; flex-shrink: 1; background-color: var(--bg-panel); }
.st-block { flex-grow: 1; }
.st-page { flex-grow: 1; }
.st-title { font-size: 20px; -unity-font-style: bold; color: var(--text-strong); padding: 0 0 2px 2px; }
.st-desc { color: var(--text-muted); white-space: normal; padding: 0 0 12px 2px; }
.st-group { background-color: var(--bg-header); border-width: 1px; border-color: var(--line); border-radius: var(--radius-panel); padding: 6px 10px 8px 8px; margin: 0 0 10px 0; flex-shrink: 0; }
.st-group__title { -unity-font-style: bold; color: var(--text); padding: 2px 2px 6px 2px; }
.st-group .ed-note { padding: 2px 2px 4px 2px; }
.st-list-row { flex-direction: row; align-items: center; min-height: 22px; padding: 0 2px; border-radius: var(--radius-small); flex-shrink: 0; }
.st-list-row:hover { background-color: var(--bg-header); }
.st-list-row > .unity-label { flex-grow: 1; flex-shrink: 1; }
.st-footer { background-color: var(--bg-chrome); border-top-width: 1px; border-color: var(--line); padding: 6px 10px; }
.st-status { color: var(--text-muted); }
.st-status--dirty { color: var(--warn); }
.ed-window .st-primary { background-color: var(--accent); border-color: var(--accent); color: var(--on-accent); min-width: 96px; min-height: 24px; }
.ed-window .st-primary:hover { background-color: var(--accent); }
.ed-window .st-primary:disabled { background-color: var(--accent-tint); color: var(--text-label); }
"#;

thread_local! {
    static SETTINGS_SHEET: Rc<StyleSheet> = StyleSheet::parse(SETTINGS_USS, "builtin:settings.uss");
}

/// The styles of settings windows (st-* classes), also used by Build Settings.
pub fn use_settings_styles(f: &Form<EditorApp>) {
    f.root().add_style_sheet(SETTINGS_SHEET.with(|s| s.clone()));
}

/// A page of a settings window: its sidebar entry and its content.
struct Page {
    title: String,
    /// Sidebar group ("" for the window's own pages, "Scripts" for `[SettingsProvider]` pages).
    group: String,
    el: Element,
    /// The rebuilt block that holds the page (script pages), shown only while one of its pages is.
    holder: Option<Element>,
    /// Lower-case texts of the page's labels (search), gathered on the first search.
    keywords: Option<String>,
    visible: bool,
    shown: Option<bool>,
}

#[derive(Default)]
struct PagesState {
    pages: Vec<Page>,
    selected: String,
    search: String,
    search_field: Option<Handle<TextField>>,
    main: Option<Element>,
    /// The sidebar buttons and their pages' titles.
    nav: Vec<(String, Element)>,
}

/// The sidebar of a settings window (search, page list) and its pages, one shown at a time. Every page is built
/// up front (hidden ones have `display: none`), so fields keep their bindings whatever page is open.
#[derive(Clone, Default)]
pub struct Pages(Rc<RefCell<PagesState>>);

impl Pages {
    /// Opens the page titled `title` (clears the search so that it is listed).
    pub fn select(&self, title: &str) {
        let field = {
            let mut s = self.0.borrow_mut();
            s.selected = title.to_string();
            s.search.clear();
            s.search_field
        };
        if let Some(t) = field {
            t.set_value("", false);
        }
    }

    pub fn selected(&self) -> String {
        self.0.borrow().selected.clone()
    }

    /// Filters the pages by the search, keeps a listed page selected and shows only that one.
    fn apply(&self) {
        let mut s = self.0.borrow_mut();
        s.pages.retain(|p| p.el.is_alive());
        let q = s.search.trim().to_lowercase();
        for p in &mut s.pages {
            p.visible = q.is_empty() || p.title.to_lowercase().contains(&q) || {
                let el = p.el;
                p.keywords
                    .get_or_insert_with(|| {
                        el.query("", "", "Label").iter().map(|l| l.text().to_lowercase()).collect::<Vec<_>>().join("\n")
                    })
                    .contains(&q)
            };
        }
        if !s.pages.iter().any(|p| p.visible && p.title == s.selected)
            && let Some(first) = s.pages.iter().find(|p| p.visible).or(s.pages.first())
        {
            s.selected = first.title.clone();
        }
        let selected = s.selected.clone();
        for (title, b) in &s.nav {
            if b.has_class("st-item--on") != (*title == selected) {
                b.enable_class("st-item--on", *title == selected);
            }
        }
        for p in &mut s.pages {
            let show = p.title == selected;
            if p.shown != Some(show) {
                p.shown = Some(show);
                p.el.set_style("display", if show { "" } else { "none" });
            }
        }
        // Blocks of rebuilt pages take space only while they show one.
        let holders: Vec<(Element, bool)> =
            s.pages.iter().filter_map(|p| p.holder.map(|h| (h, p.title == selected))).collect();
        for (h, _) in &holders {
            let on = holders.iter().any(|(x, show)| x == h && *show);
            if h.has_class("st-block--on") != on {
                h.enable_class("st-block--on", on);
                h.set_style("display", if on { "" } else { "none" });
            }
        }
    }

    /// The sidebar entries: one button per listed page, under its group's caption (rebuilt when the list changes;
    /// the selection only moves a class).
    fn nav_key(&self) -> String {
        let s = self.0.borrow();
        let mut k = String::new();
        for p in s.pages.iter().filter(|p| p.visible) {
            k += "\n";
            k += &p.title;
        }
        k
    }

    fn build_nav(&self, b: &mut Form<EditorApp>) {
        let s = self.0.borrow();
        let mut group = String::new();
        let mut nav = Vec::new();
        for p in s.pages.iter().filter(|p| p.visible) {
            if p.group != group {
                group = p.group.clone();
                b.text(&group, "st-nav-group");
            }
            let item = b.btn_plain(&p.title, "st-item");
            item.enable_class("st-item--on", p.title == s.selected);
            let (pages, title) = (self.clone(), p.title.clone());
            item.set_clicked(move || pages.0.borrow_mut().selected = title.clone());
            nav.push((p.title.clone(), item.el()));
        }
        if nav.is_empty() {
            b.text("No settings match the search.", "st-nav-empty");
        }
        drop(s);
        self.0.borrow_mut().nav = nav;
    }
}

/// Starts a settings window: the sidebar, then the page area that [`begin_page`] fills; ended by [`end_pages`].
fn begin_pages(f: &mut Form<EditorApp>) -> Pages {
    use_settings_styles(f);
    let pages = Pages::default();
    f.begin_box("st-split");
    f.begin_box("st-side");
    let search = f.add(TextField::new(""));
    search.add_class("st-search");
    search.input().set_placeholder("Search");
    pages.0.borrow_mut().search_field = Some(search);
    {
        let pages = pages.clone();
        f.on_sync(move |_| {
            let v = search.value();
            if v != pages.0.borrow().search {
                pages.0.borrow_mut().search = v;
            }
        });
    }
    f.begin_scroll("st-nav");
    {
        let (a, b) = (pages.clone(), pages.clone());
        f.rebuilding(move |_| a.nav_key(), move |f, _| b.build_nav(f), "");
    }
    f.end();
    f.end();
    let main = f.begin_box("st-main");
    pages.0.borrow_mut().main = Some(main);
    pages
}

fn end_pages(f: &mut Form<EditorApp>, pages: &Pages) {
    f.end();
    f.end();
    let pages = pages.clone();
    f.on_sync(move |_| pages.apply());
}

/// A page with its title and description (ended by `f.end()`); `group`: the sidebar caption it is listed under.
fn begin_page(f: &mut Form<EditorApp>, pages: &Pages, title: &str, group: &str, desc: &str) {
    let parent = f.current();
    let page = f.begin_scroll("st-page");
    page.el().set_name(&format!("page:{title}"));
    pad_page(page.el());
    f.text(title, "st-title");
    if !desc.is_empty() {
        f.text(desc, "st-desc");
    }
    let mut s = pages.0.borrow_mut();
    let holder = (s.main != Some(parent)).then_some(parent);
    s.pages.push(Page {
        title: title.to_string(),
        group: group.to_string(),
        el: page.el(),
        holder,
        keywords: None,
        visible: true,
        shown: None,
    });
}

/// The margins of a page's content (inline: the forms' scroll views style their content too).
pub fn pad_page(page: Element) {
    for c in page.query("", "unity-scroll-view__content-container", "") {
        c.set_inline_style("padding: 14px 18px 18px 18px");
    }
}

/// A card of related fields on a page (ended by `f.end()`).
pub fn begin_group(f: &mut Form<EditorApp>, title: &str) {
    f.begin_box("st-group");
    if !title.is_empty() {
        f.text(title, "st-group__title");
    }
}

/// The Project Settings page that shows a section (search hits, the Inspector's "Add Tag...", sections of older
/// versions).
fn settings_page_of(section: &str) -> &str {
    match section {
        "Tags" | "Sorting Layers" | "Layers" => "Tags & Layers",
        "Physics & Time" | "Layers & Collision Matrix" => "Physics",
        "Shadows" | "Texture Streaming" | "LOD & Filtering" => "Quality",
        "Upscaling" | "Ray Tracing" | "Graphics APIs" | "Render Pipeline" => "Graphics",
        "Solver Tuning" => "Physics",
        "DSP & Spatial" => "Audio",
        s => s,
    }
}

impl EditorApp {
    /// An asset reference field (picker, drag & drop, ping) for forms; refs are GUIDs or "builtin:..." names
    /// (`asset_type`: an Inspector field type name, see [`asset_type_for_picker`]).
    pub fn asset_field(
        &mut self,
        f: &mut Form<EditorApp>,
        label: &str,
        get: impl Fn(&mut EditorApp) -> String + 'static,
        set: impl Fn(&mut EditorApp, String) + 'static,
        asset_type: &str,
    ) -> Handle<ObjectField> {
        let want = asset_type_for_picker(asset_type);
        let builtins: Vec<&'static str> = match asset_type {
            "Mesh" => zengine_assets::BUILTIN_MESHES.to_vec(),
            "Material" => zengine_assets::BUILTIN_MATERIALS.to_vec(),
            "Texture" => zengine_assets::BUILTIN_TEXTURES.to_vec(),
            _ => Vec::new(),
        };
        let of = f.object(
            label,
            move |a| {
                let s = get(a);
                if s.is_empty() { Json::Null } else { Json::from(s) }
            },
            move |a, v| set(a, v.as_str().unwrap_or("").to_string()),
        );
        of.set_describe(|v| v.as_str().map(asset_display_name).unwrap_or_default());
        of.set_choices(move || {
            let mut out: Vec<(String, Json)> =
                builtins.iter().map(|b| (format!("{b} (builtin)"), Json::from(format!("builtin:{b}")))).collect();
            if let Some(e) = zengine_engine::Engine::current()
                && let Ok(db) = e.db().try_borrow()
            {
                for r in db.all() {
                    if picker_accepts(want, r.asset_type) && !r.is_folder {
                        let stem = std::path::Path::new(&r.path)
                            .file_stem()
                            .map(|s| s.to_string_lossy().into_owned())
                            .unwrap_or_default();
                        out.push((stem, Json::from(r.guid.to_string())));
                    }
                }
            }
            out
        });
        of.set_accept_drop(move |p| {
            if p.get("type").and_then(|t| t.as_str()) != Some("asset") {
                return Json::Null;
            }
            let path = p.get("path").and_then(|t| t.as_str()).unwrap_or("");
            let Some(e) = zengine_engine::Engine::current() else { return Json::Null };
            let Ok(db) = e.db().try_borrow() else { return Json::Null };
            match db.find_by_path(path) {
                Some(r) if picker_accepts(want, r.asset_type) => Json::from(r.guid.to_string()),
                _ => Json::Null,
            }
        });
        of.set_ping(|v| {
            if let Some(r) = v.as_str() {
                let r = r.to_string();
                crate::app::defer(move |a| {
                    let p = a.db().path_from_ref(&r);
                    if !p.is_empty() {
                        a.ping_asset(&p);
                    }
                });
            }
        });
        of
    }

    /// A scene object reference field (picker of the open scene's objects, hierarchy drops, ping).
    pub fn scene_object_field(
        &mut self,
        f: &mut Form<EditorApp>,
        label: &str,
        get: impl Fn(&mut EditorApp) -> ObjectId + 'static,
        set: impl Fn(&mut EditorApp, ObjectId) + 'static,
    ) -> Handle<ObjectField> {
        let of = f.object(
            label,
            move |a| match get(a) {
                0 => Json::Null,
                id => Json::from(id),
            },
            move |a, v| set(a, v.as_u64().unwrap_or(0) as ObjectId),
        );
        of.set_describe(|v| {
            let Some(id) = v.as_u64() else { return String::new() };
            crate::imtk::scene_objects_matching("GameObject")
                .into_iter()
                .find(|(i, _)| *i as u64 == id)
                .map(|(_, n)| n)
                .unwrap_or_else(|| "(missing)".into())
        });
        of.set_choices(|| {
            crate::imtk::scene_objects_matching("GameObject").into_iter().map(|(id, n)| (n, Json::from(id))).collect()
        });
        of.set_accept_drop(|p| {
            if p.get("type").and_then(|t| t.as_str()) == Some("gameObject") {
                p.get("id").cloned().unwrap_or(Json::Null)
            } else {
                Json::Null
            }
        });
        of.set_ping(|v| {
            if let Some(id) = v.as_u64() {
                crate::app::defer(move |a| a.ping_object(id as ObjectId));
            }
        });
        of
    }

    /// `[SettingsProvider]` pages from scripts (`scope`: 0 user, 1 project): a sidebar page each, under "Scripts",
    /// whose guiHandler builds its UI in an immediate-mode block.
    fn script_settings_pages(&mut self, f: &mut Form<EditorApp>, pages: &Pages, scope: i64) {
        let list = move |a: &EditorApp| -> Vec<(String, i64)> {
            a.editor_scripting
                .script_settings
                .as_array()
                .map(|v| {
                    v.iter()
                        .filter(|p| p.get("scope").and_then(Json::as_i64).unwrap_or(1) == scope)
                        .map(|p| {
                            (
                                p.get("label").and_then(Json::as_str).unwrap_or("").to_string(),
                                p.get("index").and_then(Json::as_i64).unwrap_or(0),
                            )
                        })
                        .collect()
                })
                .unwrap_or_default()
        };
        let pages = pages.clone();
        f.rebuilding(
            move |a| {
                a.refresh_script_extras();
                let mut k = a.engine.scripts().code_generation().to_string();
                for (label, _) in list(a) {
                    k += "|";
                    k += &label;
                }
                k
            },
            move |b, a| {
                for (label, index) in list(a) {
                    begin_page(b, &pages, if label.is_empty() { "Settings" } else { &label }, "Scripts", "");
                    b.imgui(move |a| {
                        a.begin_script_gui_pass();
                        let cmd = serde_json::json!({"cmd": "settingsGUI", "index": index, "search": ""});
                        a.with_scripts_renderer(|a| a.engine.scripts().call(&cmd));
                        a.end_script_gui_pass();
                    });
                    b.end();
                }
            },
            "st-block",
        );
    }

    // ------------------------------------------------------------------ Preferences

    /// Preferences > Customization: the shapes and every colour of the current theme, applied as they change.
    fn build_customization_page(&mut self, f: &mut Form<EditorApp>, pages: &Pages) {
        use crate::theme::Shape;
        let apply = |a: &mut EditorApp| {
            a.apply_look();
            a.save_preferences();
        };
        begin_page(
            f,
            pages,
            "Customization",
            "",
            "Colours and shapes of the editor interface. Changes apply at once; colours are kept per theme.",
        );
        begin_group(f, "Theme");
        f.choice_at_with(
            "Editor theme",
            crate::theme::THEMES.iter().map(|t| t.to_string()).collect(),
            |a| &mut a.prefs.theme,
            apply,
        );
        f.begin_row("bs-actions");
        f.btn(
            "Reset colours",
            move |a| {
                let t = a.prefs.theme.clamp(0, crate::theme::THEMES.len() as i32 - 1) as usize;
                a.prefs.reset_theme_colors(t);
                apply(a);
            },
            "",
        );
        f.tip("Gives the current theme its own colours back.");
        f.btn(
            "Reset shapes",
            move |a| {
                a.prefs.theme_shape = Shape::default();
                apply(a);
            },
            "",
        );
        f.end();
        f.end();

        begin_group(f, "Shapes");
        let shape = |label: &str, f: &mut Form<EditorApp>, lo: f32, hi: f32, r: fn(&mut Shape) -> &mut f32| {
            f.range(
                label,
                lo,
                hi,
                move |a| *r(&mut a.prefs.theme_shape),
                move |a, v| {
                    *r(&mut a.prefs.theme_shape) = v.round();
                    apply(a);
                },
                true,
            );
        };
        shape("Control corners", f, 0.0, 9.0, |s| &mut s.radius);
        f.tip("Corner radius of buttons, fields, check boxes and list rows (pixels).");
        shape("Tab corners", f, 0.0, 12.0, |s| &mut s.tab_radius);
        shape("Panel corners", f, 0.0, 14.0, |s| &mut s.panel_radius);
        f.tip("Corner radius of menus, popups, groups and tab strips; floating windows get two pixels more.");
        shape("Field height", f, 16.0, 28.0, |s| &mut s.control_height);
        f.tip("The height of fields and buttons (pixels).");
        shape("Field spacing", f, 0.0, 6.0, |s| &mut s.spacing);
        f.tip("The space above and below each field (pixels): 0 packs fields like older editors.");
        shape("Row height", f, 16.0, 30.0, |s| &mut s.row_height);
        f.tip("The height of rows in the Hierarchy and the Project folders (pixels).");
        shape("Scroll bar width", f, 5.0, 16.0, |s| &mut s.scrollbar);
        f.end();

        let mut group = "";
        for (i, t) in crate::theme::TOKENS.iter().enumerate() {
            if t.group != group {
                if !group.is_empty() {
                    f.end();
                }
                group = t.group;
                begin_group(f, group);
            }
            let alpha = t.colors.iter().any(|c| c >> 24 != 255);
            f.color_at_with(
                t.label,
                move |a| {
                    let theme = a.prefs.theme.clamp(0, crate::theme::THEMES.len() as i32 - 1) as usize;
                    &mut a.prefs.theme_colors[theme][i]
                },
                alpha,
                apply,
            );
            f.tip(&format!("--{}", t.name));
        }
        f.end();
        f.end();
    }

    pub fn build_preferences_ui(&mut self, f: &mut Form<EditorApp>) {
        let save = |a: &mut EditorApp| a.save_preferences();
        let pages = begin_pages(f);

        begin_page(f, &pages, "General", "", "How the editor picks up changes and who may drive it.");
        begin_group(f, "Assets and scripts");
        f.bool_at_with("Auto refresh", |a| &mut a.prefs.auto_refresh, save);
        f.tip("Pick up changed assets and scripts automatically.\nOff: use Assets > Refresh.");
        f.choice_at_with(
            "Script changes while playing",
            vec![
                "Recompile after finished playing".into(),
                "Recompile and continue playing".into(),
                "Stop playing and recompile".into(),
            ],
            |a| &mut a.prefs.script_changes_while_playing,
            save,
        );
        f.tip(
            "Continue playing: running scripts switch to the new code and keep their serialized fields\n\
             (OnDisable / OnEnable are called; coroutines and non-serialized state are lost).",
        );
        f.choice_at_with(
            "Code optimization",
            vec!["Debug".into(), "Release".into()],
            |a| &mut a.prefs.code_optimization,
            |a| {
                let release = a.prefs.code_optimization == 1;
                a.set_code_optimization(release);
            },
        );
        f.tip(
            "Debug: scripts can be stepped through in a debugger, but run several times slower.\n\
             Release: the JIT optimizes them, as in a player build (which is always Release).\n\
             Switching recompiles the scripts. Also on the status bar.",
        );
        f.end();
        begin_group(f, "Automation");
        f.bool_at_with(
            "Allow local agents",
            |a| &mut a.prefs.allow_local_agents,
            |a| {
                a.save_preferences();
                a.sync_remote_server();
            },
        );
        f.tip(
            "Run the control server the zengine CLI and AI agents on this computer use to drive the editor\n\
             (127.0.0.1 only; the token is in Temp/ZEngineRemote.json). Off: only editors started with --remote.",
        );
        f.note("The zengine CLI and AI agents on this computer drive the editor through a local control server.");
        f.end();
        f.end();

        // Appearance: the interface scale applies immediately and is stored per user.
        begin_page(f, &pages, "Appearance", "", "The look and size of the editor interface.");
        begin_group(f, "Interface");
        f.choice_at_with(
            "Editor theme",
            crate::theme::THEMES.iter().map(|t| t.to_string()).collect(),
            |a| &mut a.prefs.theme,
            |a| {
                a.apply_look();
                a.save_preferences();
            },
        );
        f.tip(
            "Original: the ZEngine slate. Dark: the classic neutral greys. Light: light surfaces, dark text.\n\
               Colours and shapes of each theme can be changed on the Customization page.",
        );
        f.choice(
            "UI scale",
            |_| UI_SCALES.iter().map(|s| format!("{}%", (s * 100.0).round() as i32)).collect(),
            |a| {
                let mut best = 0;
                for (i, s) in UI_SCALES.iter().enumerate().skip(1) {
                    if (s - a.prefs.ui_scale).abs() < (UI_SCALES[best] - a.prefs.ui_scale).abs() {
                        best = i;
                    }
                }
                best as i32
            },
            |a, i| {
                a.prefs.ui_scale = UI_SCALES[i.clamp(0, UI_SCALES.len() as i32 - 1) as usize];
                a.save_preferences();
            },
        );
        f.tip(
            "Scales the whole editor interface (text, panels, menus) on top of the Windows display scale. 3D \
               views keep their sharpness.",
        );
        f.note("The scale applies at once; 3D views keep their sharpness.");
        f.end();
        f.end();

        self.build_customization_page(f, &pages);

        // Graphics: the API list is read at startup, so it is edited as a draft and applied with a restart.
        super::asset_tools_uitk::use_styles(f);
        begin_page(
            f,
            &pages,
            "Graphics",
            "",
            "The graphics API the editor renders with. Changes apply after a restart.",
        );
        begin_group(f, "Device");
        f.info("Active", |a| a.graphics_active.clone());
        f.end();
        begin_group(f, "Graphics APIs");
        f.note("The editor starts on the first API that works on this machine; the ones below it are fallbacks.");
        // A row per supported API (the count never changes): rows follow the draft, so reordering rebuilds nothing.
        for i in 0..self.graphics_api_draft.len() {
            f.begin_row("ed-check-row st-list-row");
            f.bool(
                "",
                move |a| a.graphics_api_draft.get(i).is_some_and(|r| r.1),
                move |a, v| {
                    // At least one API stays on.
                    let enabled = a.graphics_api_draft.iter().filter(|r| r.1).count();
                    if let Some(r) = a.graphics_api_draft.get_mut(i)
                        && (v || enabled > 1)
                    {
                        r.1 = v;
                    }
                },
            );
            f.tip("Off: never used.");
            f.dyn_text(
                move |a| a.graphics_api_draft.get(i).map_or("", |r| r.0.name()).to_string(),
                "ed-cell ed-cell--grow",
            );
            f.dyn_text(
                move |a| match a.graphics_api_draft.get(i) {
                    Some(r) if r.1 => a.graphics_api_draft[..=i].iter().filter(|r| r.1).count().to_string(),
                    _ => "-".to_string(),
                },
                "bs-index",
            );
            let up = f.btn(
                "",
                move |a| {
                    if i > 0 && i < a.graphics_api_draft.len() {
                        a.graphics_api_draft.swap(i, i - 1);
                    }
                },
                "ed-mini",
            );
            super::asset_tools_uitk::glyph_button(up, 0, "Move up");
            let down = f.btn(
                "",
                move |a| {
                    if i + 1 < a.graphics_api_draft.len() {
                        a.graphics_api_draft.swap(i, i + 1);
                    }
                },
                "ed-mini",
            );
            super::asset_tools_uitk::glyph_button(down, 1, "Move down");
            f.end();
        }
        let changed = |a: &mut EditorApp| {
            !a.graphics_api_draft.iter().filter(|r| r.1).map(|r| r.0).eq(a.prefs.graphics_apis.iter().copied())
        };
        f.begin_row("bs-actions");
        let revert = f.btn("Revert", |a| a.graphics_api_draft = a.prefs.graphics_api_rows(), "");
        f.enable_if(revert, changed);
        let apply = f.btn(
            "Apply",
            |a| {
                a.prefs.graphics_apis = a.graphics_api_draft.iter().filter(|r| r.1).map(|r| r.0).collect();
                a.save_preferences();
                a.dialog_text.clear();
                a.dialog = Dialog::RestartRequired;
            },
            "st-primary",
        );
        f.enable_if(apply, changed);
        f.end();
        f.end();
        f.end();

        self.script_settings_pages(f, &pages, 0); // [SettingsProvider] pages with SettingsScope.User
        end_pages(f, &pages);
    }

    // ------------------------------------------------------------------ Project Settings

    pub fn build_project_settings_ui(&mut self, f: &mut Form<EditorApp>) {
        macro_rules! text {
            ($label:expr, $field:ident) => {
                f.text_in(
                    $label,
                    |a| a.engine.settings().$field.clone(),
                    |a, v| a.engine.settings_mut().$field = v,
                    true,
                )
            };
        }
        let pages = begin_pages(f);
        // Search hits and the Inspector's "Add Tag..." open a page by the name of a section.
        {
            let pages = pages.clone();
            f.on_sync(move |a| {
                if a.settings_section.is_empty() {
                    return;
                }
                pages.select(settings_page_of(&a.settings_section));
                a.settings_section.clear();
            });
        }

        // Player
        begin_page(f, &pages, "Player", "", "What the game is called and how it starts.");
        begin_group(f, "Identification");
        text!("Product name", product_name);
        text!("Company name", company_name);
        text!("Version", version);
        let icons = |a: &mut EditorApp| -> Vec<(String, String)> {
            let mut out = vec![("None".to_string(), String::new())];
            let cur = a.engine.settings().icon.clone();
            let mut has_cur = cur.is_empty();
            for r in a.db().all().iter().filter(|r| r.asset_type == AssetType::Texture) {
                if r.guid.to_string() == cur || r.path == cur {
                    has_cur = true;
                }
                out.push((r.path.clone(), r.guid.to_string()));
            }
            if !has_cur {
                out.push((cur.clone(), cur));
            }
            out
        };
        f.choice(
            "Icon",
            move |a| icons(a).into_iter().map(|i| i.0).collect(),
            move |a| {
                let cur = a.engine.settings().icon.clone();
                icons(a).iter().position(|i| i.1 == cur || (!cur.is_empty() && i.0 == cur)).unwrap_or(0) as i32
            },
            move |a, i| {
                if let Some(entry) = icons(a).get(i.max(0) as usize).filter(|_| i >= 0) {
                    a.engine.settings_mut().icon = entry.1.clone();
                }
            },
        );
        f.end();
        begin_group(f, "Startup");
        let scenes = |a: &mut EditorApp| -> Vec<String> {
            a.db().all().iter().filter(|r| r.asset_type == AssetType::Scene).map(|r| r.path.clone()).collect()
        };
        f.choice(
            "Start scene",
            scenes,
            move |a| {
                let s = scenes(a);
                let start = a.engine.settings().start_scene.clone();
                s.iter().position(|p| *p == start).map_or(-1, |i| i as i32)
            },
            move |a, i| {
                let s = scenes(a);
                if let Some(p) = s.get(i.max(0) as usize).filter(|_| i >= 0) {
                    a.engine.settings_mut().start_scene = p.clone();
                }
            },
        );
        f.note("Builds start with the first scene of File > Build Profiles.");
        f.end();
        begin_group(f, "Window & Cursor");
        f.choice(
            "Default fullscreen mode",
            |_| zengine_engine::FULLSCREEN_MODE_NAMES.map(String::from).to_vec(),
            |a| a.engine.settings().default_fullscreen_mode,
            |a, i| a.engine.settings_mut().default_fullscreen_mode = i.clamp(0, 3),
        );
        f.bool(
            "Lock cursor on Play",
            |a| a.engine.settings().default_cursor_locked,
            |a, v| a.engine.settings_mut().default_cursor_locked = v,
        );
        f.bool(
            "Cursor visible on Play",
            |a| a.engine.settings().default_cursor_visible,
            |a, v| a.engine.settings_mut().default_cursor_visible = v,
        );
        f.end();
        begin_group(f, "Scripting");
        f.choice(
            "Script solution",
            |_| vec!["Auto".into(), ".sln".into(), ".slnx".into()],
            |a| solution_format_index(&a.engine.settings().script_solution),
            |a, i| {
                a.engine.settings_mut().script_solution = match i {
                    1 => "sln",
                    2 => "slnx",
                    _ => "auto",
                }
                .into()
            },
        );
        f.tip(
            "Solution file used to open scripts in Visual Studio / Rider.\nAuto picks .slnx when the installed Visual \
             Studio supports it.",
        );
        text!("Scripting defines", scripting_defines);
        f.tip("Preprocessor symbols for all scripts, separated by ';'.\nScripts are recompiled when this changes.");
        f.end();
        f.end();

        // Editor
        begin_page(f, &pages, "Editor", "", "How the editor runs this project.");
        begin_group(f, "Play mode");
        f.bool(
            "Reset script statics on Play",
            |a| a.engine.settings().reload_scripts_on_play,
            |a, v| a.engine.settings_mut().reload_scripts_on_play = v,
        );
        f.tip(
            "Reload script assemblies when entering Play mode, so static fields start fresh.\n\
             Turn off for faster entering of Play mode (statics then keep their values between sessions).",
        );
        f.note("Off: entering Play mode is faster, and static fields keep their values between sessions.");
        f.end();
        f.end();

        // Script execution order
        begin_page(f, &pages, "Script Execution Order", "", "The order in which script classes get their callbacks.");
        begin_group(f, "");
        f.note("Lower values run first. Unset classes use [DefaultExecutionOrder] (or 0).");
        f.rebuilding(
            |a| join(&a.engine.scripts().script_types()),
            |b, a| {
                let types = a.engine.scripts().script_types();
                if types.is_empty() {
                    b.text("No script classes yet.", "ed-cell--dim");
                }
                for ty in types.iter() {
                    b.begin_row("st-list-row");
                    let custom = {
                        let ty = ty.clone();
                        move |a: &mut EditorApp| a.engine.settings().execution_order.contains_key(&ty)
                    };
                    let order = {
                        let ty = ty.clone();
                        move |a: &mut EditorApp| {
                            let o = a.engine.settings().execution_order.get(&ty).copied();
                            o.unwrap_or_else(|| a.engine.scripts().default_execution_order(&ty))
                        }
                    };
                    {
                        let (ty, order) = (ty.clone(), order.clone());
                        b.bool("", custom.clone(), move |a, on| {
                            if on {
                                let o = order(a);
                                a.engine.settings_mut().execution_order.insert(ty.clone(), o);
                            } else {
                                a.engine.settings_mut().execution_order.remove(&ty);
                            }
                        });
                    }
                    b.tip("Override the order of this class");
                    let t2 = ty.clone();
                    let n = b.number(
                        "",
                        true,
                        move |a| order(a) as f64,
                        move |a, v| {
                            let mut s = a.engine.settings_mut();
                            if let Some(o) = s.execution_order.get_mut(&t2) {
                                *o = v.round() as i32;
                            }
                        },
                    );
                    n.set_inline_style("width: 90px; flex-grow: 0");
                    b.enable_if(n, custom);
                    b.text(ty, "");
                    b.end();
                }
            },
            "",
        );
        f.end();
        f.end();

        // Audio
        begin_page(f, &pages, "Audio", "", "The mixer the game starts with and how many voices it plays.");
        begin_group(f, "");
        let mixers = |a: &mut EditorApp| -> Vec<(String, String)> {
            let mut out = vec![("None (Master only)".to_string(), String::new())];
            out.extend(
                a.db()
                    .all()
                    .iter()
                    .filter(|r| r.asset_type == AssetType::AudioMixer)
                    .map(|r| (r.path.clone(), r.guid.to_string())),
            );
            out
        };
        f.choice(
            "Mixer",
            move |a| mixers(a).into_iter().map(|m| m.0).collect(),
            move |a| {
                let cur = a.engine.settings().audio_mixer.clone();
                mixers(a).iter().position(|m| m.1 == cur).unwrap_or(0) as i32
            },
            move |a, i| {
                if let Some(m) = mixers(a).get(i.max(0) as usize).filter(|_| i >= 0) {
                    a.engine.settings_mut().audio_mixer = m.1.clone();
                }
            },
        );
        f.range(
            "Max real voices",
            1.0,
            128.0,
            |a| a.engine.settings().max_real_voices as f32,
            |a, v| a.engine.settings_mut().max_real_voices = v.round() as i32,
            true,
        );
        f.tip("Sources beyond this count keep playing silently (lowest priority first).");
        f.end();
        begin_group(f, "DSP & Spatial");
        let sr_opts: [u32; 4] = [0, 44_100, 48_000, 96_000];
        f.choice(
            "Output sample rate",
            |_| vec!["Device default".into(), "44100 Hz".into(), "48000 Hz".into(), "96000 Hz".into()],
            move |a| {
                let r = a.engine.settings().audio_config.sample_rate;
                sr_opts.iter().position(|&x| x == r).unwrap_or(0) as i32
            },
            move |a, i| {
                let rate = sr_opts[i.clamp(0, 3) as usize];
                let mut s = a.engine.settings_mut();
                s.audio_config.sample_rate = rate;
                let cfg = s.audio_config;
                drop(s);
                a.engine.audio().borrow_mut().set_config(cfg);
            },
        );
        let buf_opts: [u32; 6] = [0, 256, 512, 1024, 2048, 4096];
        f.choice(
            "DSP buffer size",
            |_| vec!["Default".into(), "256".into(), "512".into(), "1024".into(), "2048".into(), "4096".into()],
            move |a| {
                let b = a.engine.settings().audio_config.dsp_buffer_size;
                buf_opts.iter().position(|&x| x == b).unwrap_or(0) as i32
            },
            move |a, i| {
                let b = buf_opts[i.clamp(0, 5) as usize];
                let mut s = a.engine.settings_mut();
                s.audio_config.dsp_buffer_size = b;
                let cfg = s.audio_config;
                drop(s);
                a.engine.audio().borrow_mut().set_config(cfg);
            },
        );
        f.number(
            "Speed of sound (m/s)",
            false,
            |a| a.engine.settings().audio_config.speed_of_sound as f64,
            |a, v| {
                let mut s = a.engine.settings_mut();
                s.audio_config.speed_of_sound = v.clamp(10.0, 5000.0) as f32;
                let cfg = s.audio_config;
                drop(s);
                a.engine.audio().borrow_mut().set_config(cfg);
            },
        );
        f.range(
            "Min rear channel gain",
            0.0,
            1.0,
            |a| a.engine.settings().audio_config.min_channel_gain,
            |a, v| {
                let mut s = a.engine.settings_mut();
                s.audio_config.min_channel_gain = v.clamp(0.0, 1.0);
                let cfg = s.audio_config;
                drop(s);
                a.engine.audio().borrow_mut().set_config(cfg);
            },
            false,
        );
        f.range(
            "Stream buffer ahead (s)",
            0.1,
            5.0,
            |a| a.engine.settings().audio_config.stream_ahead_seconds,
            |a, v| {
                let mut s = a.engine.settings_mut();
                s.audio_config.stream_ahead_seconds = v.clamp(0.1, 5.0);
                let cfg = s.audio_config;
                drop(s);
                a.engine.audio().borrow_mut().set_config(cfg);
            },
            false,
        );
        f.end();
        f.end();

        // Graphics
        begin_page(f, &pages, "Graphics", "", "Graphics APIs, upscaling and ray tracing of the game.");
        // The graphics APIs the game tries, in order (the editor's own are in Preferences).
        begin_group(f, "Graphics APIs");
        f.text_in(
            "Order",
            |a| a.engine.settings().graphics_apis.join(", "),
            |a, v| {
                a.engine.settings_mut().graphics_apis =
                    v.split(',').map(|s| s.trim().to_ascii_lowercase()).filter(|s| !s.is_empty()).collect();
            },
            true,
        );
        f.note("d3d12 (Windows), vulkan (Linux); empty: the platform's order.");
        f.end();
        begin_group(f, "Render Pipeline");
        self.asset_field(
            f,
            "Pipeline asset",
            |a| a.engine.settings().render_pipeline.clone(),
            |a, v| {
                a.engine.settings_mut().render_pipeline = v;
                *a.engine.pipeline_asset_cache.borrow_mut() = None;
            },
            "RenderPipeline",
        );
        f.note("Optional .rpipeline asset overriding pass toggles, defaults, and declarative Renderer Features.");
        f.bool(
            "Shadows pass",
            |a| a.engine.settings().render_config.shadows_enabled,
            |a, v| a.engine.settings_mut().render_config.shadows_enabled = v,
        );
        f.bool(
            "Skybox pass",
            |a| a.engine.settings().render_config.skybox_enabled,
            |a, v| a.engine.settings_mut().render_config.skybox_enabled = v,
        );
        f.bool(
            "Opaque pass",
            |a| a.engine.settings().render_config.opaque_enabled,
            |a, v| a.engine.settings_mut().render_config.opaque_enabled = v,
        );
        f.bool(
            "Transparent pass",
            |a| a.engine.settings().render_config.transparent_enabled,
            |a, v| a.engine.settings_mut().render_config.transparent_enabled = v,
        );
        f.bool(
            "Sprites/particles/VFX pass",
            |a| a.engine.settings().render_config.overlays_enabled,
            |a, v| a.engine.settings_mut().render_config.overlays_enabled = v,
        );
        f.bool(
            "Post-processing pass",
            |a| a.engine.settings().render_config.post_processing_enabled,
            |a, v| a.engine.settings_mut().render_config.post_processing_enabled = v,
        );
        f.end();
        begin_group(f, "Anti-aliasing");
        f.choice(
            "Anti-aliasing",
            |_| zengine_engine::ANTIALIASING_NAMES.map(String::from).to_vec(),
            |a| a.engine.settings().antialiasing,
            |a, v| a.engine.settings_mut().antialiasing = v.clamp(0, 5),
        );
        f.note(
            "For cameras that leave it to the project (a camera's Anti-aliasing). Auto: SMAA on automatically lit 3D \
             cameras. TAA is FSR 3.1 at full resolution, sharpened by FSR sharpness; WebGL 2 uses SMAA instead. With \
             FSR 3.1 upscaling the frames are already smoothed.",
        );
        f.end();
        // Upscaling of the game's frames (the scene at a lower resolution, then up to the window).
        begin_group(f, "Upscaling");
        f.choice(
            "Upscaling",
            |_| zengine_engine::UPSCALING_NAMES.map(String::from).to_vec(),
            |a| a.engine.settings().upscaling,
            |a, v| a.engine.settings_mut().upscaling = v.clamp(0, 3),
        );
        f.range(
            "Render scale",
            0.25,
            1.0,
            |a| a.engine.settings().render_scale,
            |a, v| a.engine.settings_mut().render_scale = v.clamp(0.25, 1.0),
            false,
        );
        f.range(
            "FSR sharpness",
            0.0,
            1.0,
            |a| a.engine.settings().fsr_sharpness,
            |a, v| a.engine.settings_mut().fsr_sharpness = v.clamp(0.0, 1.0),
            false,
        );
        f.note("FSR 3.1 uses motion and previous frames to reconstruct detail. WebGL 2 uses FSR 1. UI renders at display resolution.");
        f.bool(
            "Dynamic resolution",
            |a| a.engine.settings().dynamic_resolution,
            |a, v| a.engine.settings_mut().dynamic_resolution = v,
        );
        f.note("WebGPU builds lower the render scale (to half at most) while the GPU misses 60 FPS. Not with FSR 3.1.");
        f.end();
        // Ray tracing: devices with ray queries for compute kernels (RayTracingAccelerationStructure).
        begin_group(f, "Ray Tracing");
        f.bool(
            "Ray tracing (DX12, Vulkan)",
            |a| a.engine.settings().ray_tracing,
            |a, v| {
                a.engine.settings_mut().ray_tracing = v;
                // The GPU device is made when the editor starts.
                if v != zengine_render::gpu::ray_tracing_requested() {
                    a.dialog_text = "Ray Tracing changes how the GPU device is made.".into();
                    a.dialog = Dialog::RestartRequired;
                }
            },
        );
        f.tip(
            "Inline ray tracing: HLSL compute kernels trace rays through RayTracingAccelerationStructure.\n\
             Applies after restarting the editor. On DX12 shaders then compile with DXC, whose library\n\
             (about 24 MB) Windows builds include.",
        );
        f.note("Applies after restarting the editor.");
        f.end();
        begin_group(f, "Advanced Pipeline Tuning");
        f.number(
            "Occlusion min triangles",
            true,
            |a| a.engine.settings().render_config.occlusion_min_triangles as f64,
            |a, v| a.engine.settings_mut().render_config.occlusion_min_triangles = v.clamp(0.0, 100_000_000.0) as u64,
        );
        f.range(
            "Bloom levels",
            1.0,
            6.0,
            |a| a.engine.settings().render_config.bloom_levels as f32,
            |a, v| a.engine.settings_mut().render_config.bloom_levels = v.round().clamp(1.0, 6.0) as u32,
            true,
        );
        f.range(
            "SSR max steps",
            8.0,
            128.0,
            |a| a.engine.settings().render_config.ssr_steps as f32,
            |a, v| a.engine.settings_mut().render_config.ssr_steps = v.round().clamp(8.0, 128.0) as u32,
            true,
        );
        f.number(
            "Contact shadow thickness",
            false,
            |a| a.engine.settings().render_config.contact_shadow_thickness as f64,
            |a, v| a.engine.settings_mut().render_config.contact_shadow_thickness = v.clamp(0.005, 1.0) as f32,
        );
        f.number(
            "GI brightest clamp",
            false,
            |a| a.engine.settings().render_config.gi_brightest_clamp as f64,
            |a, v| a.engine.settings_mut().render_config.gi_brightest_clamp = v.clamp(0.5, 64.0) as f32,
        );
        f.number(
            "GI max rays per frame",
            true,
            |a| a.engine.settings().render_config.gi_max_rays_per_frame as f64,
            |a, v| a.engine.settings_mut().render_config.gi_max_rays_per_frame = v.clamp(32768.0, 524288.0) as u32,
        );
        f.number(
            "GI target GPU ms",
            false,
            |a| a.engine.settings().render_config.gi_target_ms as f64,
            |a, v| a.engine.settings_mut().render_config.gi_target_ms = v.clamp(0.25, 16.0) as f32,
        );
        f.range(
            "VT tiles per view",
            1.0,
            128.0,
            |a| a.engine.settings().render_config.vt_tiles_per_view as f32,
            |a, v| a.engine.settings_mut().render_config.vt_tiles_per_view = v.round().clamp(1.0, 128.0) as u32,
            true,
        );
        f.number(
            "Streaming upload MB / view",
            false,
            |a| a.engine.settings().render_config.streaming_upload_mb_per_view as f64,
            |a, v| a.engine.settings_mut().render_config.streaming_upload_mb_per_view = v.clamp(1.0, 256.0) as f32,
        );
        f.end();
        f.end();

        // Quality
        begin_page(f, &pages, "Quality", "", "Quality profiles, lighting, shadows, LOD and texture memory.");
        begin_group(f, "Quality Profiles");
        f.choice(
            "Active profile",
            |a| a.engine.settings().quality_profile_names(),
            |a| a.engine.settings().active_quality_level,
            |a, i| a.engine.settings_mut().apply_quality_level(i),
        );
        f.begin_row("bs-actions");
        f.btn(
            "Save To Profile",
            |a| {
                let mut s = a.engine.settings_mut();
                s.ensure_default_quality_profiles();
                let idx = s.active_quality_level.max(0) as usize;
                let auto_lighting = s.auto_lighting;
                let shadow_cascades = s.shadow_cascades;
                let shadow_distance = s.shadow_distance;
                let shadow_split_lambda = s.shadow_split_lambda;
                let antialiasing = s.antialiasing;
                let upscaling = s.upscaling;
                let render_scale = s.render_scale;
                let fsr_sharpness = s.fsr_sharpness;
                let dynamic_resolution = s.dynamic_resolution;
                let texture_streaming = s.texture_streaming;
                let streaming_budget_mb = s.streaming_budget_mb;
                let streaming_max_level_reduction = s.streaming_max_level_reduction;
                let render_config = s.render_config.clamped();
                if let Some(p) = s.quality_profiles.get_mut(idx) {
                    p.auto_lighting = auto_lighting;
                    p.shadow_cascades = shadow_cascades;
                    p.shadow_distance = shadow_distance;
                    p.shadow_split_lambda = shadow_split_lambda;
                    p.antialiasing = antialiasing;
                    p.upscaling = upscaling;
                    p.render_scale = render_scale;
                    p.fsr_sharpness = fsr_sharpness;
                    p.dynamic_resolution = dynamic_resolution;
                    p.texture_streaming = texture_streaming;
                    p.streaming_budget_mb = streaming_budget_mb;
                    p.streaming_max_level_reduction = streaming_max_level_reduction;
                    p.render_config = render_config;
                }
            },
            "",
        );
        f.btn(
            "Duplicate Profile",
            |a| {
                let mut s = a.engine.settings_mut();
                s.ensure_default_quality_profiles();
                let idx = s.active_quality_level.max(0) as usize;
                if let Some(mut copy) = s.quality_profiles.get(idx).cloned() {
                    copy.name = format!("{} Copy", copy.name);
                    s.quality_profiles.push(copy);
                    s.active_quality_level = (s.quality_profiles.len() - 1) as i32;
                }
            },
            "",
        );
        f.btn(
            "Reset Defaults",
            |a| {
                let mut s = a.engine.settings_mut();
                s.quality_profiles = zengine_engine::QualityProfile::default_presets();
                s.apply_quality_level(2);
            },
            "",
        );
        f.end();
        f.end();
        begin_group(f, "Lighting");
        f.bool(
            "Automatic lighting",
            |a| a.engine.settings().auto_lighting,
            |a, v| a.engine.settings_mut().auto_lighting = v,
        );
        f.note("3D cameras without a Post Process component get HDR, exposure and global illumination by themselves.");
        f.end();
        // Shadows of the directional light: cascades split the view so near shadows stay sharp in large scenes.
        begin_group(f, "Shadows");
        f.range(
            "Shadow cascades",
            1.0,
            4.0,
            |a| a.engine.settings().shadow_cascades as f32,
            |a, v| a.engine.settings_mut().shadow_cascades = v.round() as i32,
            true,
        );
        f.number(
            "Shadow distance",
            false,
            |a| a.engine.settings().shadow_distance as f64,
            |a, v| a.engine.settings_mut().shadow_distance = v.clamp(1.0, 100000.0) as f32,
        );
        f.note("Cascades split the view of the directional light, so that near shadows stay sharp in large scenes.");
        f.choice(
            "Directional shadow resolution",
            |_| zengine_render::SHADOW_RESOLUTIONS.iter().map(|r| format!("{r}x{r}")).collect(),
            |a| {
                let cur = a.engine.settings().render_config.shadow_resolution;
                zengine_render::SHADOW_RESOLUTIONS.iter().position(|&r| r == cur).unwrap_or(2) as i32
            },
            |a, i| {
                a.engine.settings_mut().render_config.shadow_resolution =
                    zengine_render::SHADOW_RESOLUTIONS[i.clamp(0, 3) as usize];
            },
        );
        f.choice(
            "Local shadow resolution",
            |_| zengine_render::LOCAL_SHADOW_RESOLUTIONS.iter().map(|r| format!("{r}x{r}")).collect(),
            |a| {
                let cur = a.engine.settings().render_config.local_shadow_resolution;
                zengine_render::LOCAL_SHADOW_RESOLUTIONS.iter().position(|&r| r == cur).unwrap_or(2) as i32
            },
            |a, i| {
                a.engine.settings_mut().render_config.local_shadow_resolution =
                    zengine_render::LOCAL_SHADOW_RESOLUTIONS[i.clamp(0, 3) as usize];
            },
        );
        f.range(
            "Max local shadow slices",
            8.0,
            64.0,
            |a| a.engine.settings().render_config.max_local_shadow_slices as f32,
            |a, v| a.engine.settings_mut().render_config.max_local_shadow_slices = v.round().clamp(8.0, 64.0) as u32,
            true,
        );
        f.range(
            "Cascade split lambda (0 = auto)",
            0.0,
            1.0,
            |a| a.engine.settings().shadow_split_lambda,
            |a, v| a.engine.settings_mut().shadow_split_lambda = v.clamp(0.0, 1.0),
            false,
        );
        f.range(
            "Cascade blend fraction",
            0.0,
            0.5,
            |a| a.engine.settings().render_config.cascade_blend_fraction,
            |a, v| a.engine.settings_mut().render_config.cascade_blend_fraction = v.clamp(0.0, 0.5),
            false,
        );
        f.number(
            "Shadow depth bias",
            true,
            |a| a.engine.settings().render_config.shadow_depth_bias as f64,
            |a, v| a.engine.settings_mut().render_config.shadow_depth_bias = v.clamp(0.0, 100_000.0) as i32,
        );
        f.number(
            "Shadow slope bias",
            false,
            |a| a.engine.settings().render_config.shadow_slope_bias_milli as f64 / 1000.0,
            |a, v| {
                a.engine.settings_mut().render_config.shadow_slope_bias_milli =
                    (v.clamp(0.0, 100.0) * 1000.0).round() as i32;
            },
        );
        f.end();
        begin_group(f, "LOD & Filtering");
        f.range(
            "LOD bias",
            0.1,
            8.0,
            |a| a.engine.settings().render_config.lod_bias,
            |a, v| a.engine.settings_mut().render_config.lod_bias = v.clamp(0.1, 8.0),
            false,
        );
        f.range(
            "Max LOD level",
            0.0,
            7.0,
            |a| a.engine.settings().render_config.max_lod_level as f32,
            |a, v| a.engine.settings_mut().render_config.max_lod_level = v.round().clamp(0.0, 7.0) as i32,
            true,
        );
        f.range(
            "Anisotropic filtering",
            1.0,
            16.0,
            |a| a.engine.settings().render_config.anisotropic_filtering as f32,
            |a, v| a.engine.settings_mut().render_config.anisotropic_filtering = v.round().clamp(1.0, 16.0) as i32,
            true,
        );
        f.end();
        // Mipmap streaming: textures imported with Streaming Mipmaps keep the levels their objects need on the GPU.
        begin_group(f, "Texture Streaming");
        f.bool(
            "Streaming mipmaps",
            |a| a.engine.settings().texture_streaming,
            |a, v| a.engine.settings_mut().texture_streaming = v,
        );
        f.number(
            "Memory budget (MB)",
            false,
            |a| a.engine.settings().streaming_budget_mb as f64,
            |a, v| a.engine.settings_mut().streaming_budget_mb = v.clamp(0.0, 1048576.0) as f32,
        );
        f.range(
            "Max level reduction",
            0.0,
            7.0,
            |a| a.engine.settings().streaming_max_level_reduction as f32,
            |a, v| a.engine.settings_mut().streaming_max_level_reduction = v.round() as i32,
            true,
        );
        f.note("For textures with Streaming Mipmaps in their import settings; the budget counts all textures.");
        f.end();
        f.end();

        // Physics
        begin_page(f, &pages, "Physics", "", "Gravity and which layers collide.");
        begin_group(f, "Gravity");
        vector_in(
            f,
            "Gravity",
            3,
            |a| vec3(a.engine.settings().gravity),
            |a, v| a.engine.settings_mut().gravity = Vec3::new(v[0], v[1], v[2]),
        );
        vector_in(
            f,
            "Gravity 2D",
            2,
            |a| {
                let g = a.engine.settings().gravity_2d;
                vec![g.x, g.y]
            },
            |a, v| a.engine.settings_mut().gravity_2d = zengine_math::Vec2::new(v[0], v[1]),
        );
        f.end();
        begin_group(f, "Layer Collision Matrix");
        f.note("Objects on two layers collide when their box is checked. Name layers on the Tags & Layers page.");
        f.rebuilding(
            |a| join(&a.engine.settings().layer_names),
            |b, a| {
                let names = a.engine.settings().layer_names.clone();
                let named: Vec<usize> = (0..32).filter(|&i| !names[i].is_empty()).collect();
                b.begin_row("ed-matrix-head");
                b.text("", "ed-matrix-name");
                for &j in &named {
                    b.text(&names[j], "ed-matrix-col").set_tooltip(&names[j]);
                }
                b.end();
                for &i in &named {
                    b.begin_row("ed-matrix-row");
                    b.text(&names[i], "ed-matrix-name");
                    for &j in &named {
                        let t = b.bool(
                            "",
                            move |a| (a.engine.settings().collision_matrix[i] >> j) & 1 != 0,
                            move |a, on| {
                                let m = &mut a.engine.settings_mut().collision_matrix;
                                if on {
                                    m[i] |= 1 << j;
                                    m[j] |= 1 << i;
                                } else {
                                    m[i] &= !(1 << j);
                                    m[j] &= !(1 << i);
                                }
                            },
                        );
                        t.add_class("ed-matrix-cell");
                        t.set_tooltip(&format!("{} / {}", names[i], names[j]));
                    }
                    b.end();
                }
            },
            "",
        );
        f.end();
        begin_group(f, "Solver Tuning");
        f.range(
            "Solver iterations",
            1.0,
            32.0,
            |a| a.engine.settings().physics_tuning.solver_iterations as f32,
            |a, v| {
                let mut s = a.engine.settings_mut();
                s.physics_tuning.solver_iterations = v.round().clamp(1.0, 32.0) as u32;
                let t = s.physics_tuning;
                drop(s);
                a.engine.physics().borrow_mut().set_tuning(t);
                a.engine.physics_2d().borrow_mut().set_tuning(t);
            },
            true,
        );
        f.range(
            "Internal PGS iterations",
            1.0,
            8.0,
            |a| a.engine.settings().physics_tuning.internal_pgs_iterations as f32,
            |a, v| {
                let mut s = a.engine.settings_mut();
                s.physics_tuning.internal_pgs_iterations = v.round().clamp(1.0, 8.0) as u32;
                let t = s.physics_tuning;
                drop(s);
                a.engine.physics().borrow_mut().set_tuning(t);
                a.engine.physics_2d().borrow_mut().set_tuning(t);
            },
            true,
        );
        f.range(
            "Max CCD substeps",
            1.0,
            16.0,
            |a| a.engine.settings().physics_tuning.max_ccd_substeps as f32,
            |a, v| {
                let mut s = a.engine.settings_mut();
                s.physics_tuning.max_ccd_substeps = v.round().clamp(1.0, 16.0) as u32;
                let t = s.physics_tuning;
                drop(s);
                a.engine.physics().borrow_mut().set_tuning(t);
                a.engine.physics_2d().borrow_mut().set_tuning(t);
            },
            true,
        );
        f.number(
            "Allowed linear error",
            false,
            |a| a.engine.settings().physics_tuning.normalized_allowed_linear_error as f64,
            |a, v| {
                let mut s = a.engine.settings_mut();
                s.physics_tuning.normalized_allowed_linear_error = v.clamp(0.0001, 0.1) as f32;
                let t = s.physics_tuning;
                drop(s);
                a.engine.physics().borrow_mut().set_tuning(t);
                a.engine.physics_2d().borrow_mut().set_tuning(t);
            },
        );
        f.number(
            "Default friction",
            false,
            |a| a.engine.settings().physics_tuning.default_friction as f64,
            |a, v| a.engine.settings_mut().physics_tuning.default_friction = v.clamp(0.0, 4.0) as f32,
        );
        f.range(
            "Default restitution",
            0.0,
            1.0,
            |a| a.engine.settings().physics_tuning.default_restitution,
            |a, v| a.engine.settings_mut().physics_tuning.default_restitution = v.clamp(0.0, 1.0),
            false,
        );
        f.number(
            "Sleep threshold scale",
            false,
            |a| a.engine.settings().physics_tuning.sleep_threshold as f64,
            |a, v| a.engine.settings_mut().physics_tuning.sleep_threshold = v.clamp(0.0, 10.0) as f32,
        );
        f.bool(
            "Auto sync transforms",
            |a| a.engine.settings().physics_tuning.auto_sync_transforms,
            |a, v| a.engine.settings_mut().physics_tuning.auto_sync_transforms = v,
        );
        f.end();
        f.end();
        begin_page(f, &pages, "Time", "", "The fixed step of physics and FixedUpdate.");
        begin_group(f, "");
        let ts = f.number(
            "Fixed timestep",
            false,
            |a| a.engine.settings().fixed_timestep as f64,
            |a, v| a.engine.settings_mut().fixed_timestep = v.clamp(0.001, 0.1) as f32,
        );
        *ts.kind().format.borrow_mut() = "%.4f".into();
        f.dyn_text(
            |a| format!("{:.1} physics steps per second", 1.0 / a.engine.settings().fixed_timestep.max(0.001)),
            "ed-note",
        );
        f.end();
        f.end();

        // Tags & layers
        begin_page(f, &pages, "Tags & Layers", "", "Tags, sorting layers of sprites and names of the 32 layers.");
        begin_group(f, "Tags");
        f.note(
            "Built-in: Untagged, Respawn, Finish, EditorOnly (removed from builds), MainCamera, Player, GameController",
        );
        f.rebuilding(
            |a| join(&a.engine.settings().tags),
            |b, a| {
                let tags = a.engine.settings().tags.clone();
                for tag in tags {
                    b.begin_row("st-list-row");
                    b.text(&tag, "");
                    let t = tag.clone();
                    let remove = b.btn("", move |a| a.engine.settings_mut().tags.retain(|x| *x != t), "ed-mini");
                    super::asset_tools_uitk::glyph_button(remove, 2, "Remove the tag");
                    b.end();
                }
            },
            "",
        );
        add_name_row(f, "New tag", "Add Tag", |a, n| {
            if a.engine.settings().all_tags().iter().any(|t| t == n) {
                return false;
            }
            a.engine.settings_mut().tags.push(n.to_string());
            true
        });
        f.end();

        begin_group(f, "Sorting Layers");
        f.note("Sprites draw layer by layer (later layers on top), then by Order in Layer.");
        f.rebuilding(
            |a| join(&a.engine.settings().sorting_layers),
            |b, a| {
                b.begin_row("st-list-row");
                b.text("Default", "ed-cell--dim");
                b.end();
                let layers = a.engine.settings().sorting_layers.clone();
                for (i, name) in layers.iter().enumerate() {
                    b.begin_row("st-list-row");
                    b.text(name, "");
                    let up = b.btn(
                        "",
                        move |a| {
                            let l = &mut a.engine.settings_mut().sorting_layers;
                            if i > 0 && i < l.len() {
                                l.swap(i, i - 1);
                            }
                        },
                        "ed-mini",
                    );
                    super::asset_tools_uitk::glyph_button(up, 0, "Move up");
                    up.set_enabled(i > 0);
                    let remove = b.btn(
                        "",
                        move |a| {
                            let l = &mut a.engine.settings_mut().sorting_layers;
                            if i < l.len() {
                                l.remove(i);
                            }
                        },
                        "ed-mini",
                    );
                    super::asset_tools_uitk::glyph_button(remove, 2, "Remove the sorting layer");
                    b.end();
                }
            },
            "",
        );
        add_name_row(f, "New sorting layer", "Add Layer", |a, n| {
            if a.engine.settings().all_sorting_layers().iter().any(|t| t == n) {
                return false;
            }
            a.engine.settings_mut().sorting_layers.push(n.to_string());
            true
        });
        f.choice(
            "Transparency Sort Mode",
            |_| vec!["Default".into(), "Perspective".into(), "Orthographic".into(), "Custom Axis".into()],
            |a| a.engine.settings().transparency_sort_mode,
            |a, i| a.engine.settings_mut().transparency_sort_mode = i,
        );
        let axis = vector_in(
            f,
            "Transparency Sort Axis",
            3,
            |a| vec3(a.engine.settings().transparency_sort_axis),
            |a, v| a.engine.settings_mut().transparency_sort_axis = Vec3::new(v[0], v[1], v[2]),
        );
        f.show_if(axis, |a| a.engine.settings().transparency_sort_mode == 3);
        f.end();

        begin_group(f, "Layers");
        for i in 0..32usize {
            f.text_in(
                &format!("Layer {i}"),
                move |a| a.engine.settings().layer_names[i].clone(),
                move |a, v| a.engine.settings_mut().layer_names[i] = v,
                true,
            );
        }
        f.end();
        f.end();

        // Diagnostics
        begin_page(f, &pages, "Diagnostics", "", "Validation layers, profiling and debugging switches.");
        begin_group(f, "Validation & Debug");
        f.bool(
            "D3D12 Debug Layer",
            |a| a.engine.settings().diagnostics.d3d12_debug,
            |a, v| a.engine.settings_mut().diagnostics.d3d12_debug = v,
        );
        f.bool(
            "Vulkan Validation",
            |a| a.engine.settings().diagnostics.vulkan_validation,
            |a, v| a.engine.settings_mut().diagnostics.vulkan_validation = v,
        );
        f.bool(
            "Vulkan Strict",
            |a| a.engine.settings().diagnostics.vulkan_strict,
            |a, v| a.engine.settings_mut().diagnostics.vulkan_strict = v,
        );
        f.bool(
            "Leak Checks",
            |a| a.engine.settings().diagnostics.leak_checks,
            |a, v| a.engine.settings_mut().diagnostics.leak_checks = v,
        );
        f.bool(
            "Deep Script Profiling",
            |a| a.engine.settings().diagnostics.deep_script_profiling,
            |a, v| a.engine.settings_mut().diagnostics.deep_script_profiling = v,
        );
        f.bool(
            "GPU Timestamps",
            |a| a.engine.settings().diagnostics.gpu_timestamps,
            |a, v| a.engine.settings_mut().diagnostics.gpu_timestamps = v,
        );
        f.bool(
            "RenderDoc Hook",
            |a| a.engine.settings().diagnostics.renderdoc_hook,
            |a, v| a.engine.settings_mut().diagnostics.renderdoc_hook = v,
        );
        f.note("Graphics validation layers and RenderDoc hook take effect on restart.");
        f.end();
        f.end();

        self.script_settings_pages(f, &pages, 1); // [SettingsProvider] pages with SettingsScope.Project
        end_pages(f, &pages);

        // Unsaved changes: the settings against ProjectSettings.json (read again when the file changes).
        let check = Rc::new(Cell::new(0u32));
        let dirty = Rc::new(Cell::new(false));
        {
            let (check, dirty) = (check.clone(), dirty.clone());
            let mut disk: (Option<std::time::SystemTime>, Json) = (None, Json::Null);
            f.on_sync(move |a| {
                let n = check.get();
                check.set(if n == 0 { 20 } else { n - 1 });
                if n != 0 {
                    return;
                }
                let file = a.project_root.join("ProjectSettings").join("ProjectSettings.json");
                let mtime = std::fs::metadata(&file).and_then(|m| m.modified()).ok();
                if mtime.is_none() || disk.0 != mtime {
                    disk = (mtime, zengine_engine::ProjectSettings::read(&a.project_root).to_json());
                }
                dirty.set(a.engine.settings().to_json() != disk.1);
            });
        }
        f.begin_box("ed-footer st-footer");
        let status = f.dyn_text(
            {
                let dirty = dirty.clone();
                move |_| if dirty.get() { "Unsaved changes" } else { "All changes saved" }.to_string()
            },
            "st-status",
        );
        f.on_sync(move |_| {
            if status.el().has_class("st-status--dirty") != dirty.get() {
                status.el().enable_class("st-status--dirty", dirty.get());
            }
        });
        f.flex();
        f.btn(
            "Save",
            move |a| {
                if a.engine.save_project_settings() {
                    a.set_status("Project settings saved", 0);
                }
                check.set(0);
            },
            "st-primary",
        );
        f.end();
    }

    // ------------------------------------------------------------------ Lighting

    /// The Lighting window's content: environment and fog of the open scene (stored in the scene file).
    pub fn build_lighting_ui(&mut self, f: &mut Form<EditorApp>) {
        let changed = |a: &mut EditorApp| a.mark_changed("Edit Lighting");
        macro_rules! color {
            ($label:expr, $field:ident) => {
                color_in(
                    f,
                    $label,
                    false,
                    |a| a.scene().settings.$field,
                    move |a, c| {
                        a.scene_mut().settings.$field = c;
                        changed(a);
                    },
                )
            };
        }
        macro_rules! float {
            ($label:expr, $field:ident, $lo:expr, $hi:expr) => {
                f.number(
                    $label,
                    false,
                    |a| a.scene().settings.$field as f64,
                    move |a, v| {
                        a.scene_mut().settings.$field = v.clamp($lo, $hi) as f32;
                        changed(a);
                    },
                )
            };
        }
        macro_rules! range {
            ($label:expr, $field:ident, $lo:expr, $hi:expr) => {
                f.range(
                    $label,
                    $lo,
                    $hi,
                    |a| a.scene().settings.$field,
                    move |a, v| {
                        a.scene_mut().settings.$field = v;
                        changed(a);
                    },
                    false,
                )
            };
        }
        f.begin_scroll("");
        f.begin_section("Environment", true);
        color!("Ambient colour", ambient);
        range!("Ambient intensity", ambient_intensity, 0.0, 3.0);
        f.choice(
            "Light falloff",
            |_| vec!["Linear (old scenes)".into(), "Inverse square".into()],
            |a| a.scene().settings.light_falloff,
            move |a, i| {
                a.scene_mut().settings.light_falloff = i;
                changed(a);
            },
        );
        f.choice(
            "Environment",
            |_| vec!["Atmosphere".into(), "Colours".into()],
            |a| a.scene().settings.environment,
            move |a, i| {
                a.scene_mut().settings.environment = i;
                changed(a);
            },
        );
        self.asset_field(
            f,
            "Sky panorama",
            |a| a.scene().settings.sky_texture.clone(),
            move |a, v| {
                a.scene_mut().settings.sky_texture = v;
                changed(a);
            },
            "Texture",
        );
        let gradient = |a: &mut EditorApp| a.scene().settings.sky_texture.is_empty();
        let e = color!("Sky top", sky_top);
        f.show_if(e, gradient);
        let e = color!("Sky horizon", sky_horizon);
        f.show_if(e, gradient);
        let e = color!("Ground", sky_ground);
        f.show_if(e, gradient);
        let e = range!("Exposure", sky_exposure, 0.0, 4.0);
        f.show_if(e, move |a| !gradient(a));
        f.end();
        f.begin_section("Fog", true);
        f.choice(
            "Mode",
            |_| vec!["Off".into(), "Linear".into(), "Exponential".into(), "Height + Aerial Perspective".into()],
            |a| a.scene().settings.fog_mode,
            move |a, i| {
                a.scene_mut().settings.fog_mode = i;
                changed(a);
            },
        );
        let e = color!("Fog colour", fog_color);
        f.show_if(e, |a| a.scene().settings.fog_mode != 0);
        let e = float!("Start", fog_start, 0.0, 10000.0);
        f.show_if(e, |a| a.scene().settings.fog_mode == 1);
        let e = float!("End", fog_end, 0.0, 10000.0);
        f.show_if(e, |a| a.scene().settings.fog_mode == 1);
        let density = float!("Density", fog_density, 0.0, 1.0);
        *density.kind().format.borrow_mut() = "%.4f".into();
        f.show_if(density, |a| matches!(a.scene().settings.fog_mode, 2 | 3));
        let e = float!("Height falloff", fog_height_falloff, 0.0, 10.0);
        f.show_if(e, |a| a.scene().settings.fog_mode == 3);
        let e = float!("Base height", fog_base_height, -10000.0, 10000.0);
        f.show_if(e, |a| a.scene().settings.fog_mode == 3);
        let e = float!("Sun scatter intensity", fog_scatter_intensity, 0.0, 10.0);
        f.show_if(e, |a| a.scene().settings.fog_mode == 3);
        let e = float!("Sun scatter exponent", fog_scatter_exponent, 1.0, 64.0);
        f.show_if(e, |a| a.scene().settings.fog_mode == 3);
        f.end();
        f.begin_section("Global Illumination", true);
        f.note(
            "Generate Lighting bakes lightmaps for the static objects (Contribute GI) and the light probes of the \
             scene's ProbeVolumes: bounced light of Mixed and Baked lights, emissive surfaces and occluded ambient \
             light, plus the direct light of Baked lights. The views update after each pass.",
        );
        f.number(
            "Samples per probe",
            true,
            |a| a.lighting_window.settings.probe_samples as f64,
            |a, v| a.lighting_window.settings.probe_samples = v.clamp(16.0, 65536.0) as u32,
        );
        f.number(
            "Samples per texel",
            true,
            |a| a.lighting_window.settings.lightmap_samples as f64,
            |a, v| a.lighting_window.settings.lightmap_samples = v.clamp(16.0, 65536.0) as u32,
        );
        f.number(
            "Bounces",
            true,
            |a| a.lighting_window.settings.bounces as f64,
            |a, v| a.lighting_window.settings.bounces = v.clamp(0.0, 8.0) as u32,
        );
        // Bright specks a few rays hit (the ceiling right above a lamp) stay out of the probes, and their light with
        // them; 0 (the default) keeps all of it.
        f.number(
            "Max bounced light",
            false,
            |a| {
                let m = a.lighting_window.settings.max_bounced;
                if m.is_finite() { m as f64 } else { 0.0 }
            },
            |a, v| a.lighting_window.settings.max_bounced = if v > 0.0 { v as f32 } else { f32::INFINITY },
        );
        f.number(
            "Lightmap texels per unit",
            false,
            |a| a.lighting_window.settings.texels_per_unit as f64,
            |a, v| a.lighting_window.settings.texels_per_unit = v.clamp(0.25, 256.0) as f32,
        );
        f.choice(
            "Max lightmap size",
            |_| ["256", "512", "1024", "2048", "4096"].map(String::from).to_vec(),
            |a| (a.lighting_window.settings.max_lightmap_size.max(256).ilog2() as i32 - 8).clamp(0, 4),
            |a, i| a.lighting_window.settings.max_lightmap_size = 256 << i.clamp(0, 4),
        );
        f.progress(
            |a| a.lighting_window.job.as_ref().map_or(0.0, |j| j.progress()),
            Some(Box::new(|a: &mut EditorApp| a.lighting_bake_status())),
        );
        f.begin_row("");
        let generate = f.btn("Generate Lighting", |a| a.generate_lighting(), "");
        f.enable_if(generate, |a| a.lighting_window.job.as_ref().is_none_or(|j| !j.is_running()));
        let cancel = f.btn(
            "Cancel",
            |a| {
                if let Some(j) = a.lighting_window.job.as_ref() {
                    j.cancel();
                }
            },
            "",
        );
        f.enable_if(cancel, |a| a.lighting_window.job.as_ref().is_some_and(|j| j.is_running()));
        let resume = f.btn(
            "Resume",
            |a| {
                if let Some(j) = a.lighting_window.job.as_mut() {
                    j.resume();
                }
            },
            "",
        );
        f.enable_if(resume, |a| a.lighting_window.job.as_ref().is_some_and(|j| !j.is_running() && !j.is_done()));
        let clear = f.btn("Clear Baked Data", |a| a.clear_baked_lighting(), "");
        f.enable_if(clear, |a| !a.scene().settings.lighting_data.is_empty());
        f.end();
        f.end();
        f.begin_section("Reflection Probes", true);
        f.note(
            "Baked probes capture the objects marked Reflection Probe Static once; bake them again after changing \
             those objects. Realtime probes capture everything (On Awake, Every Frame or Via Scripting).",
        );
        f.btn(
            "Bake Reflection Probes",
            |a| {
                if let Some(r) = a.renderer.as_mut() {
                    r.bake_reflection_probes();
                }
            },
            "",
        );
        f.end();
        f.note("Settings are stored in the scene file.");
        f.end();
    }

    // ------------------------------------------------------------------ Navigation

    /// The Navigation window's content: the scene's NavMeshSurfaces (bake / clear) and the project's areas.
    pub fn build_navigation_ui(&mut self, f: &mut Form<EditorApp>, nav: NavigationUiBinding) {
        let surfaces = |a: &EditorApp| -> Vec<(ObjectId, ObjectId)> {
            let scene = a.scene();
            scene.view::<NavMeshSurface>().iter().filter_map(|&c| scene.component_owner(c).map(|go| (go, c))).collect()
        };
        f.begin_toolbar();
        f.bool_at("", nav.show_nav_mesh).set_text("Show NavMesh");
        f.bool_at("", nav.show_nav_paths).set_text("Show Agent Paths");
        f.end();
        let tabs = f.add(TabView::new());
        tabs.set_inline_style("flex-grow: 1");
        f.push(tabs.add_tab("Surfaces").el());
        f.begin_scroll("");
        f.rebuilding(
            move |a| surfaces(a).iter().map(|(go, _)| format!("{go},")).collect(),
            move |b, a| {
                let list = surfaces(a);
                if list.is_empty() {
                    b.note(
                        "No NavMeshSurface in the scene. Add one (Add Component > NavMeshSurface) to the floor or to an \
                         empty object; it bakes everything below it, inside its volume or in the whole scene.",
                    );
                    b.begin_row("");
                    b.btn(
                        "Create Surface",
                        |a| {
                            let go = {
                                let mut scene = a.scene_mut();
                                let go = scene.create("NavMesh Surface", None);
                                scene.add(go, NavMeshSurface { use_geometry: 0, ..Default::default() });
                                go
                            };
                            a.select(go);
                            a.mark_changed("Create NavMesh Surface");
                        },
                        "",
                    );
                    b.end();
                    return;
                }
                for (go, comp) in list {
                    let name = a.scene().get(go).map(|g| g.name.clone()).unwrap_or_default();
                    b.begin_row("");
                    b.text(&name, "ed-cell").set_inline_style("width: 180px");
                    b.dyn_text(
                        move |a| {
                            let scene = a.scene();
                            match scene.get_as::<NavMeshSurface>(comp).and_then(zengine_nav::surface_data) {
                                Some(d) => format!("{} cells", d.spans.len()),
                                None => "not baked".into(),
                            }
                        },
                        "ed-cell ed-cell--dim ed-cell--grow",
                    );
                    b.btn(
                        "Bake",
                        move |a| {
                            if a.scene().get_as::<NavMeshSurface>(comp).is_some() {
                                a.bake_nav_surface(comp);
                            }
                        },
                        "ed-mini",
                    );
                    b.btn("Select", move |a| a.select(go), "ed-mini");
                    b.end();
                }
                b.begin_row("");
                b.btn(
                    "Bake All",
                    move |a| {
                        for (_, c) in surfaces(a) {
                            a.bake_nav_surface(c);
                        }
                    },
                    "",
                );
                b.btn(
                    "Clear All",
                    move |a| {
                        for (_, c) in surfaces(a) {
                            a.clear_nav_surface(c);
                        }
                    },
                    "",
                );
                b.end();
            },
            "",
        );
        let report = f.dyn_text(move |a| (nav.report)(a), "ed-note");
        f.show_if(report, move |a| !(nav.report)(a).is_empty());
        f.end();
        f.end();

        f.push(tabs.add_tab("Areas").el());
        f.begin_scroll("");
        f.note("Cost multiplies the distance walked through an area. 0-2 are built in.");
        f.rebuilding(
            |a| a.engine.settings().nav_areas.len().to_string(),
            |b, a| {
                let n = a.engine.settings().nav_areas.len();
                for i in 0..n {
                    b.begin_row("");
                    b.text(&i.to_string(), "ed-cell ed-cell--dim").set_inline_style("width: 28px");
                    let name = b.text_in(
                        "",
                        move |a| a.engine.settings().nav_areas.get(i).map(|x| x.name.clone()).unwrap_or_default(),
                        move |a, v| {
                            if let Some(x) = a.engine.settings_mut().nav_areas.get_mut(i) {
                                x.name = v;
                            }
                        },
                        true,
                    );
                    name.set_inline_style("width: 180px; flex-grow: 0");
                    name.set_enabled(i >= 3);
                    let cost = b.number(
                        "",
                        false,
                        move |a| a.engine.settings().nav_areas.get(i).map_or(0.0, |x| x.cost as f64),
                        move |a, v| {
                            if let Some(x) = a.engine.settings_mut().nav_areas.get_mut(i) {
                                x.cost = v.clamp(0.01, 1000.0) as f32;
                            }
                        },
                    );
                    cost.set_inline_style("width: 90px; flex-grow: 0");
                    cost.set_enabled(i as i32 != zengine_nav::NAV_AREA_NOT_WALKABLE);
                    if i >= 3 {
                        b.btn(
                            "-",
                            move |a| {
                                let areas = &mut a.engine.settings_mut().nav_areas;
                                if i < areas.len() {
                                    areas.remove(i);
                                }
                            },
                            "ed-mini",
                        );
                    }
                    b.end();
                }
            },
            "",
        );
        f.begin_row("");
        let add = f.btn(
            "Add Area",
            |a| {
                let areas = &mut a.engine.settings_mut().nav_areas;
                if (areas.len() as i32) < zengine_nav::NAV_MAX_AREAS {
                    let name = format!("Area {}", areas.len());
                    areas.push(zengine_nav::NavArea::new(&name, 1.0));
                }
            },
            "",
        );
        f.enable_if(add, |a| (a.engine.settings().nav_areas.len() as i32) < zengine_nav::NAV_MAX_AREAS);
        f.btn(
            "Save",
            |a| {
                a.engine.save_project_settings();
            },
            "",
        );
        f.end();
        f.end();
        f.end();
    }

    // ------------------------------------------------------------------ Physics Debugger

    /// The Physics Debugger's content: what is drawn, the colour legend and the counters of the last frame.
    pub fn build_physics_debugger_ui(&mut self, f: &mut Form<EditorApp>, dbg: PhysicsDebuggerBinding) {
        f.begin_scroll("");
        f.bool_at("Show colliders", dbg.colliders);
        f.bool_at("Show contacts", dbg.contacts);
        f.bool_at("Selected objects only", dbg.selected_only);
        f.header("Legend");
        for (colour, text) in [
            ("rgb(140, 153, 140)", "Static"),
            ("rgb(77, 255, 102)", "Dynamic, awake"),
            ("rgb(89, 140, 255)", "Dynamic, sleeping"),
            ("rgb(191, 115, 255)", "Kinematic"),
            ("rgb(255, 217, 64)", "Trigger"),
            ("rgb(255, 64, 51)", "Contact point / normal"),
        ] {
            f.begin_row("");
            f.add(VisualElement::new()).set_inline_style(&format!(
                "width: 12px; height: 12px; margin: 0 6px 0 6px; border-radius: 2px; background-color: {colour}"
            ));
            f.text(text, "");
            f.end();
        }
        f.space(6.0);
        f.dyn_text(
            move |a| {
                let s = (dbg.stats)(a);
                format!("Colliders {}   awake {}   sleeping {}   contacts {}", s[0], s[1], s[2], s[3])
            },
            "",
        );
        let note = f.note("Body states and contacts appear in Play mode.");
        f.show_if(note, |a| a.editing());
        f.end();
    }
}
