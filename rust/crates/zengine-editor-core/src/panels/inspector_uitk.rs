//! The Inspector's content on UI Toolkit (C++ `InspectorUITK.cpp`): the selected object's header (active, name,
//! static flags via `EditorApp::draw_static_flags`, tag, layer), the prefab bar, its components (fields generated
//! from each component's `describe` schema and bound two-way to the component; scripts, managed inspectors and
//! component extras as immediate-mode blocks), Add Component, prefab override highlights and the property filter.
//!
//! The panel is a toolkit window whose content is a [`Form::rebuilding`] block keyed by the inspector signature
//! (object, components, prefab link, play state), so it is rebuilt when the inspected object changes shape.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::{Rc, Weak};

use zengine_assets::prefab;
use zengine_core::{Json, ObjectId};
use zengine_engine::{Engine, PlayState};
use zengine_math::{Color, Quat, Vec2, Vec3};
use zengine_scene::components::{Cloth, ScriptComponent};
use zengine_scene::{JsonReader, JsonWriter, PropInfo, ReadArchive};
use zengine_ui::uitk::{
    BindingSource, Button, ColorField, DropdownField, Element, EventType, Label, NumericField, Painter, Rect, Slider,
    TextField, Toggle, VectorField, VisualElement,
};

use crate::app::EditorApp;
use crate::form::{Form, ObjectField, ObjectFieldExt};
use crate::imtk::{self, ui};
use crate::panels::panels::pretty;
use crate::{gui, icons};

const INSPECTOR_USS: &str = r#"
.ed-block.zengine-inspector-block { flex-grow: 1; flex-shrink: 1; flex-basis: 0; }
.zengine-inspector { flex-grow: 1; }
.zengine-inspector__content { padding: 2px 0 12px 0; }
.zengine-inspector .unity-base-field__label { width: 38%; min-width: 80px; }
.zengine-inspector .unity-composite-field__field > .unity-base-field__label { width: auto; min-width: 12px; }
/* Script fields (immediate-mode rows) line up with the component fields. */
.zengine-inspector .imtk-field-label { width: 38%; min-width: 80px; }
.zengine-selection-note { color: var(--warn); padding: 2px 6px; }
.zengine-go-header { flex-direction: row; align-items: center; padding: 4px 4px 2px 4px; }
.zengine-component__icon { width: 16px; height: 16px; flex-shrink: 0; margin: 0 3px 0 1px; }
.zengine-go-header__active { margin: 0 4px 0 0; flex-shrink: 0; }
.zengine-go-header__active .unity-toggle__checkmark {
    width: 24px; height: 24px; background-color: rgba(0, 0, 0, 0); border-width: 0; border-radius: 3px;
}
.zengine-go-header__active .unity-toggle__checkmark:hover { background-color: var(--bg-raised); }
.zengine-go-header__name { flex-grow: 1; margin: 0 4px 0 0; }
.zengine-go-header > .zengine-go-header__static { flex-grow: 0; width: 64px; padding: 0; }
.zengine-go-tags { flex-direction: row; align-items: center; padding: 0 2px 4px 2px; }
.zengine-go-tags > .unity-base-field { flex-grow: 1; flex-shrink: 1; flex-basis: 0; min-width: 0; }
.zengine-inspector .zengine-go-tags .unity-base-field__label { width: auto; min-width: 0; padding-right: 6px; }
.zengine-prefab-bar {
    flex-direction: row; flex-wrap: wrap; align-items: center; background-color: var(--accent-tint); border-radius: 3px;
    margin: 4px 4px 2px 4px; padding: 3px 4px; border-width: 1px; border-color: var(--accent);
}
.zengine-prefab-bar__title { flex-grow: 1; color: var(--accent-strong); padding: 0 4px 0 2px; }
.zengine-prefab-bar .unity-button { min-height: 18px; padding: 0 8px; }
.zengine-component { border-top-width: 1px; border-color: var(--line); flex-shrink: 0; }
.zengine-component__header { flex-direction: row; align-items: center; height: 22px; padding: 0 4px 0 2px; background-color: var(--bg-header); border-bottom-width: 1px; border-color: var(--line-soft); }
.zengine-component__header:hover { background-color: var(--bg-raised); }
.zengine-component__arrow { width: 16px; height: 16px; color: var(--text-label); flex-shrink: 0; }
.zengine-component__enabled { margin: 0 2px 0 0; min-height: 16px; }
.zengine-component__enabled .unity-toggle__input { flex-grow: 0; }
.zengine-component__title { flex-grow: 1; -unity-font-style: bold; padding: 0 0 0 3px; white-space: nowrap; text-overflow: ellipsis; overflow: hidden; }
.zengine-component__menu { min-height: 18px; width: 16px; padding: 0; margin: 0; background-color: rgba(0, 0, 0, 0); border-width: 0; }
.zengine-component__menu:hover { background-color: var(--button-hover); }
.zengine-component__body { padding: 3px 2px 6px 14px; }
.zengine-field--overridden > .unity-base-field__label { color: var(--accent-strong); -unity-font-style: bold; }
.insp-hidden { display: none; }
.zengine-add-component { margin: 12px 20% 4px 20%; min-height: 24px; }
"#;

#[derive(Default)]
pub struct State {
    /// The property filter ("Search properties").
    pub filter: String,
    /// The filter the panel shows (applied after rebuilds and edits).
    pub filter_applied: String,
    /// Fold state of components by key ("Rigidbody", "Script:Player"); missing = open.
    pub folds: Rc<RefCell<HashMap<String, bool>>>,
    /// Bumped to force a rebuild (e.g. "Add Tag..." opens Project Settings).
    pub nonce: u64,
    /// The signature the panel was last built for.
    pub sig: String,
    rebuilt: bool,
    /// The content root (the inspector's scroll view).
    root: Option<Element>,
    /// Pending popups: Add Component, a component's "..." menu.
    pub add_component: bool,
    pub component_menu: ObjectId,
    /// Prefab overrides of the inspected object ("Type.property"), recomputed only when scene/db versions change.
    pub overrides: HashSet<String>,
    overrides_stamp: (ObjectId, u64, u64, u64),
    /// Cached `(stamp, key)` for `inspector_key()` to avoid rebuilding formatted strings every idle frame.
    cached_key: Option<((ObjectId, usize, u64, u64, u64, u64, bool, u64, bool), String)>,
}

/// One object field of a list: true when another object was picked or dropped.
fn object_row(label: &str, id: &mut u64) -> bool {
    let mut value = if *id != 0 { Json::from(*id) } else { Json::Null };
    let changed = ui::object_picker(
        label,
        &mut value,
        || imtk::scene_objects_matching("GameObject").into_iter().map(|(id, n)| (n, Json::from(id))).collect(),
        |v| match v.as_u64().filter(|&id| id != 0) {
            Some(id) => imtk::scene_object_name(id as ObjectId).unwrap_or_else(|| "Missing".into()),
            None => String::new(),
        },
        |p| {
            if p.get("type").and_then(Json::as_str) != Some("gameObject") {
                return Json::Null;
            }
            p.get("id").cloned().unwrap_or(Json::Null)
        },
    );
    if changed {
        *id = value.as_u64().unwrap_or(0);
    }
    changed
}

// ------------------------------------------------------------------ schema of a component

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Bool,
    Int,
    Float,
    Text,
    Vector,
    Vector2,
    Rotation,
    Colour,
    Choice,
    Asset,
    Object,
    ObjectList,
}

struct SchemaEntry {
    kind: Kind,
    name: String,
    info: PropInfo,
    choices: Vec<String>,
}

/// Collects the inspectable properties a component describes.
#[derive(Default)]
struct SchemaArchive {
    entries: Vec<SchemaEntry>,
}

impl SchemaArchive {
    fn push(&mut self, kind: Kind, p: &PropInfo, choices: Vec<String>) {
        if p.hidden {
            return;
        }
        self.entries.push(SchemaEntry { kind, name: p.name.to_string(), info: *p, choices });
    }
}

impl ReadArchive for SchemaArchive {
    fn bool(&mut self, p: &PropInfo, _: bool) {
        self.push(Kind::Bool, p, Vec::new());
    }
    fn int(&mut self, p: &PropInfo, _: i32) {
        self.push(Kind::Int, p, Vec::new());
    }
    fn float(&mut self, p: &PropInfo, _: f32) {
        self.push(Kind::Float, p, Vec::new());
    }
    fn text(&mut self, p: &PropInfo, _: &str) {
        self.push(Kind::Text, p, Vec::new());
    }
    fn vector(&mut self, p: &PropInfo, _: Vec3) {
        self.push(Kind::Vector, p, Vec::new());
    }
    fn vector2(&mut self, p: &PropInfo, _: Vec2) {
        self.push(Kind::Vector2, p, Vec::new());
    }
    fn rotation(&mut self, p: &PropInfo, _: Quat) {
        self.push(Kind::Rotation, p, Vec::new());
    }
    fn colour(&mut self, p: &PropInfo, _: Color) {
        self.push(Kind::Colour, p, Vec::new());
    }
    fn choice(&mut self, p: &PropInfo, _: i32, names: &[&str]) {
        self.push(Kind::Choice, p, names.iter().map(|n| n.to_string()).collect());
    }
    fn asset_ref(&mut self, p: &PropInfo, _: &str) {
        self.push(Kind::Asset, p, Vec::new());
    }
    fn raw(&mut self, _: &PropInfo, _: &Json) {}
    fn object_ref(&mut self, p: &PropInfo, _: ObjectId) {
        self.push(Kind::Object, p, Vec::new());
    }
    fn object_refs(&mut self, p: &PropInfo, _: &[ObjectId]) {
        self.push(Kind::ObjectList, p, Vec::new());
    }
}

/// A component of the inspected object: the Transform (inside the object) or a component entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Target {
    Transform(ObjectId),
    Component(ObjectId),
}

/// Monotonic version of the target's Transform or component column (None when destroyed).
fn target_version(e: &Engine, t: Target) -> Option<u64> {
    let scene = e.scene().try_borrow().ok()?;
    match t {
        Target::Transform(go) => scene.is_alive(go).then(|| scene.transform_version(go)),
        Target::Component(c) => scene.component(c).map(|_| scene.component_version(c)),
    }
}

/// Serializes the target's properties without mutating the scene (None when gone).
fn target_props(e: &Engine, t: Target) -> Option<Json> {
    let scene = e.scene().try_borrow().ok()?;
    let mut m = serde_json::Map::new();
    match t {
        Target::Transform(go) => return scene.is_alive(go).then(|| Json::Object(scene.transform(go).props_json())),
        Target::Component(c) => scene.component(c)?.data.describe_read(&mut JsonWriter::new(&mut m)),
    }
    Some(Json::Object(m))
}

/// Writes properties into the target (the transform's world matrices follow).
fn set_target_props(e: &Engine, t: Target, patch: &Json) -> bool {
    let Ok(mut scene) = e.scene().try_borrow_mut() else { return false };
    match t {
        Target::Transform(go) => {
            if !scene.is_alive(go) {
                return false;
            }
            scene.transform_mut(go).describe(&mut JsonReader::new(patch));
        }
        Target::Component(c) => {
            let Some(owner) = scene.component_owner(c) else { return false };
            match scene.component_mut(c) {
                Some(entry) => entry.data.describe(&mut JsonReader::new(patch)),
                None => return false,
            }
            scene.mark_dirty(owner);
        }
    }
    true
}

/// A binding source made of two functions (C++ `FnSource`).
struct FnSource {
    get: Box<dyn Fn(&str) -> Json>,
    set: Box<dyn Fn(&str, &Json) -> bool>,
}

impl BindingSource for FnSource {
    fn get(&self, path: &str) -> Json {
        (self.get)(path)
    }
    fn set(&self, path: &str, value: &Json) -> bool {
        (self.set)(path, value)
    }
}

/// The component binding source: the target is serialized only when its version changes (a write drops
/// the snapshot); rotations are edited as Euler angles, 2D vectors as two numbers.
fn component_source(weak: Weak<Engine>, target: Target, kinds: HashMap<String, Kind>) -> Rc<FnSource> {
    let kinds = Rc::new(kinds);
    let snapshot: Rc<RefCell<(u64, Json)>> = Rc::new(RefCell::new((u64::MAX, Json::Null)));
    // path -> (quaternion, euler) of the last conversion, so a typed Euler value is shown back unchanged.
    let euler: Rc<RefCell<HashMap<String, (Json, Json)>>> = Rc::new(RefCell::new(HashMap::new()));
    let (w2, k2, s2, e2) = (weak.clone(), kinds.clone(), snapshot.clone(), euler.clone());
    Rc::new(FnSource {
        get: Box::new(move |path| {
            let Some(e) = weak.upgrade() else { return Json::Null };
            let Some(ver) = target_version(&e, target) else { return Json::Null };
            if snapshot.borrow().0 != ver {
                let Some(j) = target_props(&e, target) else { return Json::Null };
                *snapshot.borrow_mut() = (ver, j);
            }
            let snap = snapshot.borrow();
            let Some(v) = snap.1.get(path) else { return Json::Null };
            match kinds.get(path) {
                Some(Kind::Rotation) if v.as_array().is_some_and(|a| a.len() == 4) => {
                    if let Some((q, e)) = euler.borrow().get(path)
                        && q == v
                    {
                        return e.clone();
                    }
                    let f = |i: usize| v[i].as_f64().unwrap_or(0.0) as f32;
                    let a = Quat::new(f(0), f(1), f(2), f(3)).to_euler();
                    let ej = serde_json::json!([a.x + 0.0, a.y + 0.0, a.z + 0.0]);
                    euler.borrow_mut().insert(path.to_string(), (v.clone(), ej.clone()));
                    ej
                }
                Some(Kind::Vector2) if v.as_array().is_some_and(|a| a.len() >= 2) => {
                    Json::Array(vec![v[0].clone(), v[1].clone()])
                }
                _ => v.clone(),
            }
        }),
        set: Box::new(move |path, value| {
            let Some(e) = w2.upgrade() else { return false };
            s2.borrow_mut().0 = u64::MAX;
            let mut v = value.clone();
            match k2.get(path) {
                Some(Kind::Rotation) if v.as_array().is_some_and(|a| a.len() >= 3) => {
                    let f = |i: usize| v[i].as_f64().unwrap_or(0.0) as f32;
                    let q = Quat::euler(Vec3::new(f(0), f(1), f(2)));
                    let qj = serde_json::json!([q.x, q.y, q.z, q.w]);
                    e2.borrow_mut().insert(path.to_string(), (qj.clone(), value.clone()));
                    v = qj;
                }
                Some(Kind::Vector2) if v.as_array().is_some_and(|a| a.len() == 2) => {
                    if let Some(a) = v.as_array_mut() {
                        a.push(Json::from(0.0f32));
                    }
                }
                Some(Kind::Int) if v.is_number() => v = Json::from(v.as_f64().unwrap_or(0.0).round() as i32),
                _ => {}
            }
            let mut patch = serde_json::Map::new();
            patch.insert(path.to_string(), v);
            if !set_target_props(&e, target, &Json::Object(patch)) {
                return false;
            }
            crate::app::defer(|a| a.mark_changed("Edit Component"));
            true
        }),
    })
}

/// The fold arrow of a component header.
fn arrow(p: &mut Painter, r: Rect, open: bool, c: Color) {
    let (cx, cy, s) = (r.w * 0.5, r.h * 0.5, r.w.min(r.h) * 0.28);
    let pts = if open {
        [Vec2::new(cx - s, cy - s * 0.55), Vec2::new(cx + s, cy - s * 0.55), Vec2::new(cx, cy + s * 0.65)]
    } else {
        [Vec2::new(cx - s * 0.55, cy - s), Vec2::new(cx + s * 0.65, cy), Vec2::new(cx - s * 0.55, cy + s)]
    };
    p.triangles(&pts, &[0, 1, 2], c);
}

// ------------------------------------------------------------------ filter

/// A row the search shows or hides as a whole (a field with its sub-fields, an immediate-mode line, an info row).
fn is_filter_row(e: Element) -> bool {
    ["unity-base-field", "imtk-line", "ed-info", "zengine-object-field", "unity-help-box", "unity-button"]
        .iter()
        .any(|c| e.has_class(c))
}

/// Whether any label in the subtree contains the (lower-case) text.
fn subtree_matches(e: Element, f: &str) -> bool {
    let mut hit = false;
    e.visit(&mut |v| {
        if !hit && v.is::<Label>() && v.text().to_lowercase().contains(f) {
            hit = true;
        }
    });
    hit
}

/// Shows the matching rows under `e` (all of them when `all`); returns how many are shown.
fn filter_rows(e: Element, f: &str, all: bool) -> usize {
    let mut rows = Vec::new();
    e.visit(&mut |v| {
        if v == e || !is_filter_row(v) {
            return;
        }
        let mut p = v.parent();
        while let Some(x) = p {
            if x == e {
                break;
            }
            if is_filter_row(x) {
                return; // nested in another row
            }
            p = x.parent();
        }
        rows.push(v);
    });
    let mut shown = 0;
    for r in rows {
        let on = all || subtree_matches(r, f);
        if r.has_class("insp-hidden") == on {
            r.enable_class("insp-hidden", !on);
        }
        shown += on as usize;
    }
    shown
}

// ------------------------------------------------------------------ building

impl EditorApp {
    /// The window content (called inside the Inspector dock window when an object is selected).
    pub fn draw_uitk_inspector(&mut self) {
        let Some(go) = self.selected_object() else { return };
        self.toolkit_window(
            "Inspector",
            |f, _| {
                f.rebuilding(|a| a.inspector_key(), |f, a| a.build_uitk_inspector(f), "zengine-inspector-block");
            },
            Some(INSPECTOR_USS),
            0.0,
            0.0,
        );
        // Menus that stay popups.
        if std::mem::take(&mut self.workspace.inspector_uitk.add_component) {
            let mut items: Vec<(String, Json)> = zengine_scene::ComponentRegistry::addable_names()
                .into_iter()
                .map(|n| (n.clone(), serde_json::json!({"name": n, "script": false})))
                .collect();
            items.extend(
                self.engine
                    .scripts()
                    .script_types()
                    .iter()
                    .map(|n| (format!("{n}  (script)"), serde_json::json!({"name": n, "script": true}))),
            );
            let m = gui::mouse_pos();
            self.open_search_list(
                items,
                move |a, v| {
                    if a.scene().is_alive(go) && v.is_object() {
                        let name = v.get("name").and_then(Json::as_str).unwrap_or("").to_string();
                        let script = v.get("script").and_then(Json::as_bool).unwrap_or(false);
                        a.add_component_by_name(go, &name, script);
                    }
                },
                Vec2::new(m.x - 140.0, m.y + 12.0),
                280.0,
            );
        }
        let comp = std::mem::take(&mut self.workspace.inspector_uitk.component_menu);
        if comp != 0 {
            self.open_menu(
                move |a| {
                    let alive = a.scene().component_owner(comp) == Some(go);
                    if !alive {
                        return;
                    }
                    if a.draw_component_menu_items(go, comp) {
                        a.scene_mut().remove_component(comp);
                        a.mark_changed("Remove Component");
                    }
                },
                None,
            );
        }
    }

    /// What the panel shows: rebuilt when it changes (C++ `InspectorSignature` + the filter's emptiness).
    pub fn inspector_signature(&self, go: ObjectId) -> String {
        let scene = self.scene();
        let Some(g) = scene.get(go) else { return String::new() };
        let mut s = format!(
            "{}|{}|{}{}|{}",
            go,
            self.extra_selection.len(),
            if prefab::is_instance(&scene, go) { "P" } else { "" },
            g.prefab_asset,
            if self.engine.state() == PlayState::Edit { "e" } else { "p" }
        );
        for &c in g.components() {
            s += &format!("|{c}");
            if let Some(sc) = scene.get_as::<ScriptComponent>(c) {
                s += &format!(":{}", sc.script_type);
            }
            if let Some(cloth) = scene.get_as::<Cloth>(c) {
                s += &format!(":{}", cloth.cloth_type); // another type shows other fields
            }
        }
        s
    }

    fn inspector_key(&mut self) -> String {
        let go = self.selected_object().unwrap_or(0);
        let stamp = {
            let scene = self.scene();
            (
                go,
                self.extra_selection.len(),
                scene.structure_version(),
                scene.meta_version(),
                scene.component_type_version::<ScriptComponent>(),
                scene.component_type_version::<Cloth>(),
                self.engine.state() == PlayState::Edit,
                self.workspace.inspector_uitk.nonce,
                self.workspace.inspector_uitk.filter.is_empty(),
            )
        };
        if let Some((prev, cached)) = &self.workspace.inspector_uitk.cached_key
            && *prev == stamp
        {
            return cached.clone();
        }
        let key = format!(
            "{}#{}#{}",
            self.inspector_signature(go),
            self.workspace.inspector_uitk.nonce,
            self.workspace.inspector_uitk.filter.is_empty()
        );
        self.workspace.inspector_uitk.cached_key = Some((stamp, key.clone()));
        key
    }

    /// Builds the panel for the selected object (C++ `BuildUITKInspector`).
    fn build_uitk_inspector(&mut self, f: &mut Form<EditorApp>) {
        let Some(go) = self.selected_object() else { return };
        self.workspace.inspector_uitk.sig = self.inspector_signature(go);
        self.workspace.inspector_uitk.rebuilt = true;
        let weak = Rc::downgrade(&self.engine);
        let scroll = f.begin_scroll("zengine-inspector");
        scroll.content().add_class("zengine-inspector__content");
        self.workspace.inspector_uitk.root = Some(scroll.el());
        let (name, instance, prefab_asset, is_root) = {
            let scene = self.scene();
            let g = scene.get(go).expect("selected");
            (
                g.name.clone(),
                prefab::is_instance(&scene, go),
                g.prefab_asset.clone(),
                prefab::root_of(&scene, go).is_some(),
            )
        };
        if !self.extra_selection.is_empty() {
            f.text(
                &format!("{} objects selected (showing '{name}')", self.extra_selection.len() + 1),
                "zengine-selection-note",
            );
        }

        // Prefab bar.
        if instance {
            f.begin_box("zengine-prefab-bar");
            let title = prefab::asset_name(&self.db(), &prefab_asset);
            f.text(&format!("Prefab: {title}"), "zengine-prefab-bar__title");
            if is_root {
                f.btn(
                    "Select",
                    move |a| {
                        let asset = a.scene().get(go).map(|g| g.prefab_asset.clone()).unwrap_or_default();
                        let p = a.db().path_from_ref(&asset);
                        if !p.is_empty() {
                            a.selected_asset = p;
                            a.selected = 0;
                        }
                    },
                    "",
                );
                let run = |apply: bool| {
                    move |a: &mut EditorApp| {
                        let root = prefab::root_of(&a.scene(), go);
                        let Some(root) = root else { return };
                        {
                            let mut db = a.engine.db().borrow_mut();
                            let mut scene = a.engine.scene().borrow_mut();
                            if apply {
                                prefab::apply(&mut db, &mut scene, root);
                            } else {
                                prefab::revert(&mut db, &mut scene, root);
                            }
                        }
                        a.mark_changed(if apply { "Apply Prefab" } else { "Revert Prefab" });
                    }
                };
                f.btn("Apply", run(true), "");
                f.btn("Revert", run(false), "");
                if !self.stage.active {
                    f.btn(
                        "Open",
                        move |a| {
                            let asset = a.scene().get(go).map(|g| g.prefab_asset.clone()).unwrap_or_default();
                            let p = a.db().path_from_ref(&asset);
                            if !p.is_empty() {
                                a.open_prefab_stage(&p);
                            }
                        },
                        "",
                    );
                }
            }
            f.end();
        }

        // Header: the object's icon is its Active toggle (dimmed while inactive), name, static flags; then tag and
        // layer.
        let header = f.begin_box("zengine-go-header");
        let active = f.add(Toggle::new(""));
        active.add_class("zengine-go-header__active");
        active.set_binding_path("active");
        active.set_tooltip("Active (click the icon to toggle)");
        {
            let weak = weak.clone();
            let mark = active.checkmark();
            // Repainted when the toggle's value changes (set_value marks it), not every frame: a live element
            // repaints the whole Inspector.
            mark.set_generate_visual_content(move |p, r| {
                let Some(e) = weak.upgrade() else { return };
                let Ok(scene) = e.scene().try_borrow() else { return };
                if !scene.is_alive(go) {
                    return;
                }
                let on = active.value();
                let t = icons::default_tint();
                let tint = Color::rgba(t.r, t.g, t.b, if on { 1.0 } else { 0.3 });
                let ir = Rect::new(r.x + 3.0, r.y + 3.0, r.w - 6.0, r.h - 6.0);
                icons::draw(p, ir, icons::for_game_object(&scene, go), tint);
                if !on {
                    // A slash over the dimmed icon: inactive.
                    icons::line(
                        p,
                        Vec2::new(r.x + 4.0, r.y + r.h - 4.0),
                        Vec2::new(r.x + r.w - 4.0, r.y + 4.0),
                        Color::rgba(0.85, 0.85, 0.85, 0.8),
                        1.4,
                    );
                }
            });
        }
        let name_field = f.add(TextField::new(""));
        name_field.add_class("zengine-go-header__name");
        name_field.set_binding_path("name");
        let statics = f.imgui(move |a| a.draw_static_flags(go));
        statics.add_class("zengine-go-header__static");
        f.end();
        let (tags, layer_names) = {
            let s = self.engine.settings();
            (s.all_tags(), s.layer_names.clone())
        };
        f.begin_box("zengine-go-tags");
        let tag = f.add(DropdownField::new("Tag", Vec::new(), -1));
        let mut tag_choices = tags;
        tag_choices.push("Add Tag...".into());
        tag.set_choices(tag_choices);
        tag.set_binding_path("tag");
        let go_layer = self.scene().get(go).map_or(0, |g| g.layer);
        let mut layer_ids = Vec::new();
        let mut layer_choices = Vec::new();
        for (i, n) in layer_names.iter().enumerate() {
            if !n.is_empty() || i as i32 == go_layer {
                layer_choices.push(format!("{i}: {n}"));
                layer_ids.push(i as i32);
            }
        }
        let layer = f.add(DropdownField::new("Layer", layer_choices, -1));
        layer.set_binding_path("layer");
        f.end();
        let go_source = {
            let (w1, w2) = (weak.clone(), weak.clone());
            let ids = layer_ids.clone();
            Rc::new(FnSource {
                get: Box::new(move |p| {
                    let Some(e) = w1.upgrade() else { return Json::Null };
                    let Ok(scene) = e.scene().try_borrow() else { return Json::Null };
                    let Some(g) = scene.get(go) else { return Json::Null };
                    match p {
                        "active" => Json::from(g.active_self()),
                        "name" => Json::from(g.name.clone()),
                        "tag" => Json::from(g.tag.clone()),
                        "layer" => ids.iter().position(|&l| l == g.layer).map_or(Json::Null, Json::from),
                        _ => Json::Null,
                    }
                }),
                set: Box::new(move |p, v| {
                    let Some(e) = w2.upgrade() else { return false };
                    if p == "tag" && v.as_str() == Some("Add Tag...") {
                        crate::app::defer(|a| {
                            a.show.settings = true;
                            a.settings_section = "Tags".into();
                            a.workspace.inspector_uitk.nonce += 1;
                        });
                        return false;
                    }
                    let Ok(mut scene) = e.scene().try_borrow_mut() else { return false };
                    if !scene.is_alive(go) {
                        return false;
                    }
                    let label = match (p, v) {
                        ("active", Json::Bool(b)) => {
                            scene.set_active(go, *b);
                            "Toggle Active"
                        }
                        ("name", Json::String(s)) => {
                            scene.get_mut(go).expect("alive").name = s.clone();
                            "Rename"
                        }
                        ("tag", Json::String(s)) => {
                            scene.get_mut(go).expect("alive").tag = s.clone();
                            "Set Tag"
                        }
                        ("layer", Json::String(s)) => {
                            let digits: String = s.chars().take_while(|c| c.is_ascii_digit()).collect();
                            scene.get_mut(go).expect("alive").layer = digits.parse().unwrap_or(0);
                            "Set Layer"
                        }
                        _ => return true,
                    };
                    crate::app::defer(move |a| a.mark_changed(label));
                    true
                }),
            })
        };
        if let Some(panel) = header.panel() {
            panel.bind(header, go_source.clone());
            panel.bind(tag.el(), go_source.clone());
            panel.bind(layer.el(), go_source);
        }

        // Components: the Transform first, then the component entries.
        let comps: Vec<ObjectId> = self.scene().get(go).map(|g| g.components().to_vec()).unwrap_or_default();
        let mut targets = vec![Target::Transform(go)];
        targets.extend(comps.into_iter().map(Target::Component));
        for target in targets {
            self.build_component_box(f, go, target, &weak);
        }

        f.btn("Add Component", |a| a.workspace.inspector_uitk.add_component = true, "zengine-add-component");
        f.end();
        // After the build (and every frame): prefab overrides and the search filter.
        f.on_sync(move |a| a.inspector_post_sync(go));
    }

    fn build_component_box(&mut self, f: &mut Form<EditorApp>, go: ObjectId, target: Target, weak: &Weak<Engine>) {
        // Title, fold key, kind.
        let (type_name, script, can_disable, enabled) = {
            let scene = self.scene();
            match target {
                Target::Transform(_) => ("Transform", None, false, true),
                Target::Component(c) => {
                    let Some(e) = scene.component(c) else { return };
                    (
                        e.data.type_name(),
                        e.data.downcast_ref::<ScriptComponent>().map(|s| s.script_type.clone()),
                        e.data.can_disable(),
                        e.enabled,
                    )
                }
            }
        };
        let title = match &script {
            Some(s) if s.is_empty() => "Script".to_string(),
            Some(s) => format!("{s} (Script)"),
            None => pretty(type_name),
        };
        let fold_key = match &script {
            Some(s) => format!("Script:{s}"),
            None => type_name.to_string(),
        };
        let folds = self.workspace.inspector_uitk.folds.clone();
        let is_open = {
            let folds = folds.clone();
            let key = fold_key.clone();
            move || folds.borrow().get(&key).copied().unwrap_or(true)
        };

        f.begin_box("zengine-component");
        let hdr = f.begin_box("zengine-component__header");
        let arrow_el = f.add(VisualElement::new()).el();
        arrow_el.add_class("zengine-component__arrow");
        {
            let is_open = is_open.clone();
            arrow_el.set_generate_visual_content(move |p, r| arrow(p, r, is_open(), arrow_el.style().color));
        }
        let icon = f.add(VisualElement::new());
        icon.add_class("zengine-component__icon");
        let kind = icons::for_component(type_name);
        icon.set_generate_visual_content(move |p, r| icons::draw(p, r, kind, icons::default_tint()));
        if let (true, Target::Component(c)) = (can_disable, target) {
            let en = f.add(Toggle::new(""));
            en.add_class("zengine-component__enabled");
            en.set_value(enabled, false);
            let w = weak.clone();
            en.register_callback(EventType::Change, move |e| {
                if e.target != Some(en.el()) {
                    return;
                }
                e.stop_propagation();
                let Some(eng) = w.upgrade() else { return };
                let v = en.value();
                if let Ok(mut scene) = eng.scene().try_borrow_mut()
                    && let Some(entry) = scene.component_mut(c)
                {
                    entry.enabled = v;
                    crate::app::defer(|a| a.mark_changed("Toggle Component"));
                }
            });
            let mut last_ver = u64::MAX;
            f.on_sync(move |a| {
                let scene = a.scene();
                let ver = scene.component_version(c);
                if ver == last_ver {
                    return;
                }
                last_ver = ver;
                if let Some(entry) = scene.component(c)
                    && entry.enabled != en.value()
                {
                    en.set_value(entry.enabled, false);
                }
            });
        }
        f.text(&title, "zengine-component__title");
        if let Target::Component(c) = target {
            let menu = f.btn("", move |a| a.workspace.inspector_uitk.component_menu = c, "zengine-component__menu");
            menu.set_tooltip("Component menu");
            let me = menu.el();
            menu.set_generate_visual_content(move |p, r| {
                // A vertical "more" mark, like Unity's.
                let col = me.style().color;
                for i in -1..=1 {
                    p.fill_rect(
                        Rect::new(r.w * 0.5 - 1.1, r.h * 0.5 - 1.1 + i as f32 * 4.5, 2.2, 2.2),
                        col,
                        Some(&[1.1; 4]),
                    );
                }
            });
            hdr.register_callback(
                EventType::ContextClick,
                f.callback(move |a, _| a.workspace.inspector_uitk.component_menu = c),
            );
        }
        f.end();
        let body = f.begin_box("zengine-component__body");
        body.set_style("display", if is_open() { "" } else { "none" });
        {
            let key = fold_key.clone();
            hdr.register_callback(EventType::PointerDown, move |e| {
                let Some(t) = e.target else { return };
                let on_toggle =
                    t.is::<Toggle>() || t.parent().and_then(|p| p.parent()).is_some_and(|p| p.is::<Toggle>());
                if e.button != 0 || t.is::<Button>() || on_toggle {
                    return;
                }
                let now = !folds.borrow().get(&key).copied().unwrap_or(true);
                folds.borrow_mut().insert(key.clone(), now);
                body.set_style("display", if now { "" } else { "none" });
                arrow_el.mark_dirty_repaint();
            });
        }

        if let (Some(_), Target::Component(c)) = (&script, target) {
            // [CustomEditor] / property drawers and plain script fields are immediate-mode blocks (live values
            // while playing).
            f.imgui(move |a| {
                if a.scene().get_as::<ScriptComponent>(c).is_some() {
                    a.draw_script_inspector(c);
                }
            });
            f.end();
            f.end();
            return;
        }

        // Generic fields from the schema, bound to the component.
        let mut schema = SchemaArchive::default();
        {
            let scene = self.scene();
            match target {
                Target::Transform(_) => zengine_scene::Transform::default().describe_read(&mut schema),
                Target::Component(c) => {
                    if let Some(e) = scene.component(c) {
                        e.data.describe_read(&mut schema);
                    }
                }
            }
        }
        let kinds: HashMap<String, Kind> = schema.entries.iter().map(|e| (e.name.clone(), e.kind)).collect();
        let source = component_source(weak.clone(), target, kinds);
        let sorting_layers = self.engine.settings().all_sorting_layers();
        for en in &schema.entries {
            let label = pretty(&en.name);
            let field: Element = match en.kind {
                Kind::Bool => f.add(Toggle::new(&label)).el(),
                Kind::Int if en.info.layer_mask => {
                    let pname = en.name.clone();
                    let lbl = format!("{label}##{pname}");
                    f.imgui(move |a| {
                        let eng = a.engine.clone();
                        let Some(j) = target_props(&eng, target) else { return };
                        let mut mask = j.get(&pname).and_then(Json::as_i64).unwrap_or(0) as i32;
                        if a.layer_mask_picker(&lbl, &mut mask) {
                            let mut patch = serde_json::Map::new();
                            patch.insert(pname.clone(), Json::from(mask));
                            set_target_props(&eng, target, &Json::Object(patch));
                            a.mark_changed("Edit Component");
                        }
                    });
                    continue;
                }
                Kind::ObjectList => {
                    let name = en.name.clone();
                    f.imgui(move |a| a.object_list_field(target, &name));
                    continue;
                }
                Kind::Int => f.add(NumericField::new(true, &label)).el(),
                Kind::Float => match en.info.range {
                    Some((lo, hi)) => {
                        let s = f.add(Slider::new(&label, lo, hi));
                        s.show_input_field(true);
                        s.el()
                    }
                    None => f.add(NumericField::new(false, &label)).el(),
                },
                Kind::Text if en.info.sorting_layer => {
                    f.add(DropdownField::new(&label, sorting_layers.clone(), -1)).el()
                }
                Kind::Text => f.add(TextField::new(&label)).el(),
                Kind::Vector | Kind::Rotation => {
                    let v = f.add(VectorField::new(3));
                    v.set_label(&label);
                    v.el()
                }
                Kind::Vector2 => {
                    let v = f.add(VectorField::new(2));
                    v.set_label(&label);
                    v.el()
                }
                Kind::Colour => f.add(ColorField::new(&label)).el(),
                Kind::Choice => f.add(DropdownField::new(&label, en.choices.clone(), 0)).el(),
                Kind::Asset => {
                    let of = f.add(ObjectField::new(&label));
                    let ty = en.info.asset_type.unwrap_or("Texture").to_string();
                    let want = crate::panels::settings_uitk::asset_type_for_picker(&ty);
                    let (w1, w2, w3) = (weak.clone(), weak.clone(), weak.clone());
                    of.set_describe(move |v| {
                        let Some(s) = v.as_str() else { return String::new() };
                        let Some(e) = w1.upgrade() else { return String::new() };
                        let Ok(mut db) = e.db().try_borrow_mut() else { return String::new() };
                        let d = crate::panels::panels::asset_display_name(&mut db, s);
                        if d == "None" { String::new() } else { d }
                    });
                    let t2 = ty.clone();
                    of.set_choices(move || {
                        let builtins: Vec<&str> = match t2.as_str() {
                            "Mesh" => zengine_assets::BUILTIN_MESHES.to_vec(),
                            "Material" => zengine_assets::BUILTIN_MATERIALS.to_vec(),
                            "Texture" => zengine_assets::BUILTIN_TEXTURES.to_vec(),
                            _ => Vec::new(),
                        };
                        let mut out: Vec<(String, Json)> = builtins
                            .iter()
                            .map(|b| (format!("{b} (builtin)"), Json::from(format!("builtin:{b}"))))
                            .collect();
                        if let Some(e) = w2.upgrade()
                            && let Ok(db) = e.db().try_borrow()
                        {
                            for r in db.all() {
                                if crate::panels::settings_uitk::picker_accepts(want, r.asset_type) && !r.is_folder {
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
                        if p.get("type").and_then(Json::as_str) != Some("asset") {
                            return Json::Null;
                        }
                        let Some(e) = w3.upgrade() else { return Json::Null };
                        let Ok(db) = e.db().try_borrow() else { return Json::Null };
                        match db.find_by_path(p.get("path").and_then(Json::as_str).unwrap_or("")) {
                            Some(r) if crate::panels::settings_uitk::picker_accepts(want, r.asset_type) => {
                                Json::from(r.guid.to_string())
                            }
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
                    of.el()
                }
                Kind::Object => {
                    let of = f.add(ObjectField::new(&label));
                    let (w1, w2) = (weak.clone(), weak.clone());
                    of.set_describe(move |v| {
                        let id = v.get("$ref").and_then(Json::as_u64).unwrap_or(0) as ObjectId;
                        let Some(e) = w1.upgrade() else { return String::new() };
                        let Ok(scene) = e.scene().try_borrow() else { return String::new() };
                        if id == 0 { String::new() } else { scene.get(id).map(|g| g.name.clone()).unwrap_or_default() }
                    });
                    of.set_choices(move || {
                        let Some(e) = w2.upgrade() else { return Vec::new() };
                        let Ok(scene) = e.scene().try_borrow() else { return Vec::new() };
                        scene
                            .objects()
                            .iter()
                            .filter_map(|&o| scene.get(o))
                            .map(|g| (g.name.clone(), serde_json::json!({"$ref": g.id})))
                            .collect()
                    });
                    of.set_accept_drop(|p| {
                        if p.get("type").and_then(Json::as_str) != Some("gameObject") {
                            return Json::Null;
                        }
                        serde_json::json!({"$ref": p.get("id").and_then(Json::as_u64).unwrap_or(0)})
                    });
                    of.set_ping(|v| {
                        let id = v.get("$ref").and_then(Json::as_u64).unwrap_or(0) as ObjectId;
                        crate::app::defer(move |a| a.ping_object(id));
                    });
                    of.el()
                }
            };
            field.set_binding_path(&en.name);
            if let Some(t) = en.info.tooltip {
                field.set_tooltip(t);
            }
            if en.info.read_only {
                field.set_enabled(false);
            }
            field.set_user_value("override", format!("{type_name}.{}", en.name));
        }
        if let Some(panel) = body.panel() {
            panel.bind(body, source);
        }
        if let Target::Component(c) = target
            && self.has_component_extras(c)
        {
            f.imgui(move |a| {
                if a.scene().component_owner(c) == Some(go) {
                    a.draw_component_extras(go, c);
                }
            });
        }
        f.end();
        f.end();
    }

    /// A list of scene objects (a Cloth's root bones and colliders): a field per entry with a button that removes
    /// it, and an empty field that appends the object picked or dropped into it.
    fn object_list_field(&mut self, target: Target, name: &str) {
        let engine = self.engine.clone();
        let Some(props) = target_props(&engine, target) else { return };
        let Some(list) = props.get(name).and_then(Json::as_array) else { return };
        let mut ids: Vec<u64> = list.iter().map(|r| r.get("$ref").and_then(Json::as_u64).unwrap_or(0)).collect();
        ui::text(&format!("{} ({})", pretty(name), ids.len()));
        let mut changed = false;
        let mut removed = None;
        for (i, id) in ids.iter_mut().enumerate() {
            changed |= object_row(&format!("{i}##{name}{i}"), id);
            ui::same_line();
            if ui::small_button(&format!("-##{name}{i}")) {
                removed = Some(i);
            }
        }
        let mut added = 0;
        if object_row(&format!("Add##{name}"), &mut added) && added != 0 {
            ids.push(added);
            changed = true;
        }
        if let Some(i) = removed {
            ids.remove(i);
            changed = true;
        }
        if changed {
            let refs: Vec<Json> = ids.iter().map(|&id| serde_json::json!({"$ref": id})).collect();
            let mut patch = serde_json::Map::new();
            patch.insert(name.to_string(), Json::Array(refs));
            set_target_props(&engine, target, &Json::Object(patch));
            self.mark_changed("Edit Component");
        }
    }

    /// After a rebuild and whenever the scene or database changes: prefab override highlights; the search filter
    /// when it or the panel changed.
    fn inspector_post_sync(&mut self, go: ObjectId) {
        let rebuilt = std::mem::take(&mut self.workspace.inspector_uitk.rebuilt);
        let Some(root) = self.workspace.inspector_uitk.root.filter(|r| r.is_alive()) else { return };
        // Diffing against the prefab serializes every component: only recompute when versions actually changed.
        let stamp = {
            let scene = self.scene();
            let db = self.db();
            (go, scene.content_version(), db.version(), scene.structure_version())
        };
        if rebuilt || stamp != self.workspace.inspector_uitk.overrides_stamp {
            self.workspace.inspector_uitk.overrides_stamp = stamp;
            let (is_prefab, overrides) = {
                let mut db = self.engine.db().borrow_mut();
                let mut scene = self.engine.scene().borrow_mut();
                if prefab::is_instance(&scene, go) {
                    (true, prefab::overrides(&mut db, &mut scene, go))
                } else {
                    (false, HashSet::new())
                }
            };
            if is_prefab || !self.workspace.inspector_uitk.overrides.is_empty() {
                root.visit(&mut |e| {
                    let on_opt =
                        e.read_user_json(|j| j.get("override").and_then(|v| v.as_str()).map(|o| overrides.contains(o)));
                    if let Some(on) = on_opt
                        && e.has_class("zengine-field--overridden") != on
                    {
                        e.enable_class("zengine-field--overridden", on);
                    }
                });
            }
            self.workspace.inspector_uitk.overrides = overrides;
        }
        if rebuilt || self.workspace.inspector_uitk.filter != self.workspace.inspector_uitk.filter_applied {
            self.apply_inspector_filter();
        }
    }

    /// Shows the components and rows whose labels contain the filter text (a matching component title shows the
    /// whole component; a search opens folded components).
    pub fn apply_inspector_filter(&mut self) {
        self.workspace.inspector_uitk.filter_applied = self.workspace.inspector_uitk.filter.clone();
        let Some(root) = self.workspace.inspector_uitk.root.filter(|r| r.is_alive()) else { return };
        if self.workspace.inspector_uitk.filter.is_empty() {
            return; // the rebuild cleared every mark
        }
        let f = self.workspace.inspector_uitk.filter.to_lowercase();
        let mut boxes = Vec::new();
        root.visit(&mut |e| {
            if e.has_class("zengine-component") {
                boxes.push(e);
            }
        });
        for bx in boxes {
            let (mut title, mut body) = (None, None);
            bx.visit(&mut |v| {
                if title.is_none() && v.has_class("zengine-component__title") {
                    title = Some(v);
                }
                if body.is_none() && v.has_class("zengine-component__body") {
                    body = Some(v);
                }
            });
            let Some(body) = body else { continue };
            let title_hit = title.is_some_and(|t| subtree_matches(t, &f));
            let shown = filter_rows(body, &f, title_hit);
            let on = title_hit || shown > 0;
            if bx.has_class("insp-hidden") == on {
                bx.enable_class("insp-hidden", !on);
            }
            if on && body.style().display_none {
                body.set_style("display", "");
            }
        }
    }
}
