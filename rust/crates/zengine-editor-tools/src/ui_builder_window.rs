//! The UI Builder (C++ `UIBuilderWindow.cpp`, FR-UIS-03), built with UI Toolkit: edits .uxml documents visually. A
//! library of elements, the hierarchy, a live preview (click to select), an inspector for attributes and inline
//! styles, the document's style sheet as text, undo, and saving back to the .uxml / .uss files.
//!
//! Automation (tests): `ub-open:<path>`, `ub-select:<preorder index>`, `ub-add:<type>`, `ub-attr:<name>=<value>`,
//! `ub-style:<prop>=<value>`, `ub-save`.

use std::cell::RefCell;
use std::rc::Rc;

use zengine_core::files::{read_text_file, write_text_file};
use zengine_math::Vec2;
use zengine_ui::uitk::{
    self, Button, DropdownField, Element, EventType, Foldout, Label, ListView, ScrollMode, ScrollView, StyleSheet,
    TabView, TextField, UxmlNode, VisualElement, VisualTreeAsset,
};

use zengine_editor_core::app::{EditorApp, defer};
use zengine_editor_core::gui;
use zengine_editor_core::host::{self, UiHost};

const BUILDER_USS: &str = r#"
.ub-toolbar { flex-direction: row; align-items: center; padding: 3px; border-bottom-width: 1px; border-color: var(--line); flex-shrink: 0; }
.ub-toolbar .unity-button { min-height: 22px; }
.ub-file { flex-grow: 1; padding: 0 6px; -unity-font-style: bold; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
.ub-dirty { color: var(--warn); }
.ub-toolbar .unity-dropdown-field { width: 170px; }
.ub-toolbar .unity-dropdown-field .unity-base-field__label { width: 50px; min-width: 50px; }
.ub-main { flex-direction: row; flex-grow: 1; }
.ub-left { width: 230px; border-right-width: 1px; border-color: var(--line); }
.ub-right { width: 300px; border-left-width: 1px; border-color: var(--line); }
.ub-header { -unity-font-style: bold; padding: 4px 6px; background-color: var(--bg-header); border-bottom-width: 1px; border-color: var(--line); flex-shrink: 0; }
.ub-library-scroll { height: 38%; flex-shrink: 0; border-bottom-width: 1px; border-color: var(--line); }
.ub-library { flex-direction: row; flex-wrap: wrap; padding: 3px; }
.ub-library .unity-button { margin: 1px; min-height: 20px; padding: 0 6px; }
.ub-hier-tools { flex-direction: row; padding: 2px 4px; flex-shrink: 0; }
.ub-hier-tools .unity-button { min-height: 20px; padding: 0 6px; margin: 1px; }
.ub-hierarchy { flex-grow: 1; min-height: 80px; }
.ub-row { flex-direction: row; align-items: center; height: 20px; }
.ub-row__label { padding: 0; white-space: nowrap; }
.ub-center { flex-grow: 1; background-color: var(--bg-code); }
.ub-canvas-scroll { flex-grow: 1; }
.ub-canvas-host { padding: 24px; align-items: flex-start; }
.ub-canvas { overflow: hidden; border-width: 1px; border-color: var(--line-strong); }
.ub-canvas--dark { background-color: #383838; }
.ub-canvas--runtime { background-color: #C8C8C8; }
.ub-canvas .unity-button, .ub-canvas .unity-button:hover, .ub-canvas .unity-button:active { border-radius: 3px; border-color: var(--border); }
.ub-canvas .unity-button:focus { border-color: var(--focus); }
.ub-canvas .unity-text-input, .ub-canvas .unity-color-field__input { border-radius: 3px; }
.ub-canvas .unity-base-popup-field__input { border-radius: 3px; border-color: var(--border); }
.ub-canvas .unity-toggle__checkmark { color: var(--text); border-radius: 3px; }
.ub-canvas .unity-toggle__checkmark:checked, .ub-canvas .unity-toggle__checkmark:checked:hover { background-color: var(--input); border-color: var(--input-border); }
.ub-canvas .unity-foldout__toggle .unity-toggle__checkmark,
.ub-canvas .unity-foldout__toggle .unity-toggle__checkmark:checked { background-color: rgba(0, 0, 0, 0); color: var(--text); }
.ub-canvas .unity-radio-button__checkmark-background { color: var(--text); }
.ub-canvas .unity-base-slider__dragger { border-color: var(--input-border); }
.ub-canvas .unity-progress-bar__background { border-radius: 3px; }
.ub-canvas .unity-progress-bar__progress { border-radius: 2px; }
.ub-canvas .unity-scroller--vertical { width: 10px; }
.ub-canvas .unity-scroller--horizontal { height: 10px; }
.ub-canvas .unity-scroller__dragger { border-radius: 4px; }
.ub-canvas .unity-collection-view__item--selected { color: var(--text); }
.ub-canvas .unity-help-box { border-radius: 3px; border-color: var(--border); }
.ub-canvas .unity-tab__header { border-radius: 3px 3px 0 0; }
.ub-canvas .unity-base-field { margin-top: 1px; margin-bottom: 1px; }
.ub-canvas .unity-button, .ub-canvas .unity-base-dropdown__item, .ub-canvas .unity-collection-view__item,
.ub-canvas .unity-toggle__checkmark, .ub-canvas .unity-base-text-field__input { transition: none; }
.ub-inspector { flex-grow: 1; }
.ub-inspector-content { padding: 4px; }
.ub-inspector .unity-base-field__label { width: 42%; min-width: 70px; }
.ub-note { color: var(--text-muted); padding: 4px 6px; white-space: normal; }
.ub-uss { min-height: 160px; }
"#;

const LIBRARY: [&str; 24] = [
    "VisualElement",
    "Label",
    "Button",
    "Image",
    "Toggle",
    "TextField",
    "IntegerField",
    "FloatField",
    "Slider",
    "SliderInt",
    "ProgressBar",
    "DropdownField",
    "RadioButtonGroup",
    "Foldout",
    "ScrollView",
    "ListView",
    "GroupBox",
    "Box",
    "HelpBox",
    "TabView",
    "Tab",
    "Vector2Field",
    "Vector3Field",
    "ColorField",
];

const STYLE_PROPS: [&str; 38] = [
    "display",
    "position",
    "left",
    "top",
    "right",
    "bottom",
    "width",
    "height",
    "min-width",
    "min-height",
    "max-width",
    "max-height",
    "flex-direction",
    "flex-grow",
    "flex-shrink",
    "flex-basis",
    "flex-wrap",
    "align-items",
    "align-self",
    "justify-content",
    "margin",
    "padding",
    "border-width",
    "border-color",
    "border-radius",
    "background-color",
    "background-image",
    "color",
    "font-size",
    "-unity-font-style",
    "-unity-text-align",
    "white-space",
    "opacity",
    "overflow",
    "rotate",
    "scale",
    "translate",
    "transition",
];

/// Attributes offered in the inspector by element type (the generic ones apply to every element).
pub fn attributes_for(ty: &str) -> Vec<&'static str> {
    let mut a = vec!["name", "class", "tooltip", "binding-path", "picking-mode", "focusable"];
    if matches!(ty, "Label" | "Button" | "TextElement") {
        a.push("text");
    }
    if ty == "Toggle" {
        a.extend(["label", "text", "value"]);
    }
    if ty == "TextField" {
        a.extend(["label", "value", "multiline", "password", "max-length", "placeholder-text", "is-delayed"]);
    }
    if matches!(ty, "IntegerField" | "FloatField" | "Vector2Field" | "Vector3Field" | "ColorField") {
        a.extend(["label", "value"]);
    }
    if matches!(ty, "Slider" | "SliderInt") {
        a.extend(["label", "low-value", "high-value", "value", "show-input-field"]);
    }
    if ty == "ProgressBar" {
        a.extend(["low-value", "high-value", "value", "title"]);
    }
    if ty == "DropdownField" {
        a.extend(["label", "choices", "index"]);
    }
    if ty == "RadioButtonGroup" {
        a.extend(["label", "choices", "value"]);
    }
    if ty == "Foldout" {
        a.extend(["text", "value"]);
    }
    if ty == "ScrollView" {
        a.push("mode");
    }
    if ty == "ListView" {
        a.extend(["fixed-item-height", "selection-type", "show-alternating-row-backgrounds"]);
    }
    if ty == "Image" {
        a.extend(["source", "scale-mode"]);
    }
    if ty == "HelpBox" {
        a.extend(["text", "message-type"]);
    }
    if ty == "GroupBox" {
        a.push("text");
    }
    if ty == "Tab" {
        a.push("label");
    }
    if ty == "Instance" {
        a.push("template");
    }
    a
}

fn attr(n: &UxmlNode, k: &str) -> String {
    n.attr(k).unwrap_or("").to_string()
}

/// Sets an attribute ("" removes it), keeping the attribute order.
pub fn set_attr(n: &mut UxmlNode, k: &str, v: &str) {
    if let Some(i) = n.attributes.iter().position(|(a, _)| a == k) {
        if v.is_empty() {
            n.attributes.remove(i);
        } else {
            n.attributes[i].1 = v.to_string();
        }
        return;
    }
    if !v.is_empty() {
        n.attributes.push((k.to_string(), v.to_string()));
    }
}

/// Inline style "a: b; c: d" -> ordered pairs.
pub fn parse_inline(s: &str) -> Vec<(String, String)> {
    s.split(';')
        .filter_map(|d| {
            let (k, v) = d.split_once(':')?;
            let k = k.trim();
            (!k.is_empty()).then(|| (k.to_string(), v.trim().to_string()))
        })
        .collect()
}

/// Ordered pairs -> "a: b; c: d;" (empty values left out).
pub fn join_inline(p: &[(String, String)]) -> String {
    p.iter().filter(|(_, v)| !v.is_empty()).map(|(k, v)| format!("{k}: {v};")).collect::<Vec<_>>().join(" ")
}

fn is_element_node(n: &UxmlNode) -> bool {
    n.ty != "Style" && n.ty != "Template" && n.ty != "AttributeOverrides"
}

/// Pre-order paths of the element nodes.
fn collect(n: &UxmlNode, path: &mut Vec<usize>, out: &mut Vec<Vec<usize>>) {
    for (i, c) in n.children.iter().enumerate() {
        if !is_element_node(c) {
            continue;
        }
        path.push(i);
        out.push(path.clone());
        collect(c, path, out);
        path.pop();
    }
}

fn at_path<'a>(root: &'a UxmlNode, path: &[usize]) -> Option<&'a UxmlNode> {
    path.iter().try_fold(root, |n, &i| n.children.get(i))
}
fn at_path_mut<'a>(root: &'a mut UxmlNode, path: &[usize]) -> Option<&'a mut UxmlNode> {
    path.iter().try_fold(root, |n, &i| n.children.get_mut(i))
}

/// A copy with "data-ub" ids (pre-order index) on element nodes, for mapping preview elements back to nodes.
fn annotate(n: &mut UxmlNode, counter: &mut usize) {
    for c in n.children.iter_mut().filter(|c| is_element_node(c)) {
        c.attributes.push(("data-ub".into(), counter.to_string()));
        *counter += 1;
        annotate(c, counter);
    }
}

/// The document being edited (C++ `g_ub`), shared with the toolkit callbacks.
pub struct BuilderState {
    /// Project path of the .uxml.
    pub path: String,
    /// The document's root node (None: no document open).
    pub doc: Option<UxmlNode>,
    undo: Vec<UxmlNode>,
    pub dirty: bool,
    /// Path of the selected node (empty: none).
    pub selected: Vec<usize>,
    rebuild_preview: bool,
    rebuild_hierarchy: bool,
    rebuild_inspector: bool,
    pub canvas_w: i32,
    pub canvas_h: i32,
    pub runtime_theme: bool,
    pub uss_path: String,
    pub uss_text: String,
    pub uss_dirty: bool,
    flat: Vec<Vec<usize>>,
}

impl Default for BuilderState {
    fn default() -> Self {
        Self {
            path: String::new(),
            doc: None,
            undo: Vec::new(),
            dirty: false,
            selected: Vec::new(),
            rebuild_preview: true,
            rebuild_hierarchy: true,
            rebuild_inspector: true,
            canvas_w: 600,
            canvas_h: 400,
            runtime_theme: true,
            uss_path: String::new(),
            uss_text: String::new(),
            uss_dirty: false,
            flat: Vec::new(),
        }
    }
}

impl BuilderState {
    fn snapshot(&mut self) {
        if let Some(d) = &self.doc {
            self.undo.push(d.clone());
            if self.undo.len() > 100 {
                self.undo.remove(0);
            }
        }
    }

    fn changed(&mut self, hierarchy: bool) {
        self.dirty = true;
        self.rebuild_preview = true;
        if hierarchy {
            self.rebuild_hierarchy = true;
        }
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn undo(&mut self) {
        let Some(prev) = self.undo.pop() else { return };
        self.doc = Some(prev);
        self.selected.clear();
        self.changed(true);
        self.rebuild_inspector = true;
    }

    /// The pre-order element paths of the document.
    pub fn element_paths(&self) -> Vec<Vec<usize>> {
        let mut out = Vec::new();
        if let Some(d) = &self.doc {
            collect(d, &mut Vec::new(), &mut out);
        }
        out
    }

    pub fn selected_node(&self) -> Option<&UxmlNode> {
        let d = self.doc.as_ref()?;
        if self.selected.is_empty() { None } else { at_path(d, &self.selected) }
    }

    /// Adds an element inside the selected one (or the document root) and selects it. `full_defaults`: the library
    /// buttons' default labels (the automation command only gives Label / Button a text).
    pub fn add_element(&mut self, ty: &str, full_defaults: bool) {
        if self.doc.is_none() {
            return;
        }
        self.snapshot();
        let mut n = UxmlNode { ty: ty.to_string(), ..Default::default() };
        if matches!(ty, "Label" | "Button") {
            n.attributes.push(("text".into(), ty.into()));
        }
        if full_defaults {
            if matches!(
                ty,
                "Toggle"
                    | "TextField"
                    | "Slider"
                    | "SliderInt"
                    | "IntegerField"
                    | "FloatField"
                    | "DropdownField"
                    | "Vector2Field"
                    | "Vector3Field"
                    | "ColorField"
            ) {
                n.attributes.push(("label".into(), ty.into()));
            }
            if matches!(ty, "Foldout" | "GroupBox") {
                n.attributes.push(("text".into(), ty.into()));
            }
            if ty == "Tab" {
                n.attributes.push(("label".into(), "Tab".into()));
            }
        }
        let sel = self.selected.clone();
        let doc = self.doc.as_mut().expect("doc");
        let in_root = sel.is_empty() || at_path(doc, &sel).is_none();
        let parent = if in_root { doc } else { at_path_mut(doc, &sel).expect("node") };
        parent.children.push(n);
        let i = parent.children.len() - 1;
        if in_root {
            self.selected = vec![i];
        } else {
            self.selected.push(i);
        }
        self.changed(true);
        self.rebuild_inspector = true;
    }

    /// Moves the selected element among its siblings.
    pub fn move_selected(&mut self, delta: i32) {
        let Some((&i, parent_path)) = self.selected.split_last() else { return };
        let parent_path = parent_path.to_vec();
        let Some(parent) = self.doc.as_ref().and_then(|d| at_path(d, &parent_path)) else { return };
        let j = i as i32 + delta;
        if j < 0 || j as usize >= parent.children.len() {
            return;
        }
        self.snapshot();
        let parent = at_path_mut(self.doc.as_mut().expect("doc"), &parent_path).expect("parent");
        parent.children.swap(i, j as usize);
        *self.selected.last_mut().expect("selected") = j as usize;
        self.changed(true);
    }

    pub fn duplicate_selected(&mut self) {
        let Some((&i, parent_path)) = self.selected.split_last() else { return };
        let parent_path = parent_path.to_vec();
        let Some(copy) =
            self.doc.as_ref().and_then(|d| at_path(d, &parent_path)).and_then(|p| p.children.get(i)).cloned()
        else {
            return;
        };
        self.snapshot();
        let parent = at_path_mut(self.doc.as_mut().expect("doc"), &parent_path).expect("parent");
        parent.children.insert(i + 1, copy);
        *self.selected.last_mut().expect("selected") += 1;
        self.changed(true);
        self.rebuild_inspector = true;
    }

    pub fn delete_selected(&mut self) {
        let Some((&i, parent_path)) = self.selected.split_last() else { return };
        let parent_path = parent_path.to_vec();
        if self.doc.as_ref().and_then(|d| at_path(d, &parent_path)).is_none_or(|p| i >= p.children.len()) {
            return;
        }
        self.snapshot();
        let parent = at_path_mut(self.doc.as_mut().expect("doc"), &parent_path).expect("parent");
        parent.children.remove(i);
        self.selected = parent_path;
        self.changed(true);
        self.rebuild_inspector = true;
    }

    /// Sets an attribute of the node at `path` (recorded for undo).
    pub fn set_node_attr(&mut self, path: &[usize], k: &str, v: &str) {
        if self.doc.as_ref().and_then(|d| at_path(d, path)).is_none() {
            return;
        }
        self.snapshot();
        if let Some(n) = self.doc.as_mut().and_then(|d| at_path_mut(d, path)) {
            set_attr(n, k, v);
        }
        self.changed(true);
    }

    /// Sets one inline style property of the node at `path` (recorded for undo).
    pub fn set_node_style(&mut self, path: &[usize], prop: &str, v: &str) {
        if self.doc.as_ref().and_then(|d| at_path(d, path)).is_none() {
            return;
        }
        self.snapshot();
        if let Some(n) = self.doc.as_mut().and_then(|d| at_path_mut(d, path)) {
            let mut list = parse_inline(&attr(n, "style"));
            match list.iter_mut().find(|(k, _)| k == prop) {
                Some(e) => e.1 = v.to_string(),
                None => list.push((prop.to_string(), v.to_string())),
            }
            set_attr(n, "style", &join_inline(&list));
        }
        self.changed(false);
    }

    /// The document as UXML text.
    pub fn serialize(&self) -> String {
        let a = VisualTreeAsset { root: self.doc.clone().unwrap_or_default(), ..Default::default() };
        a.serialize()
    }
}

pub use zengine_editor_core::panels::ui_builder_window::State;

pub fn ub(s: &mut State) -> Rc<RefCell<BuilderState>> {
    s.inner
        .get_or_insert_with(|| Box::new(Rc::new(RefCell::new(BuilderState::default()))))
        .downcast_ref::<Rc<RefCell<BuilderState>>>()
        .expect("BuilderState")
        .clone()
}

fn build_builder(ub: &Rc<RefCell<BuilderState>>) -> UiHost {
    let host = UiHost::new("UI Builder");
    host.panel().add_theme_sheet(StyleSheet::parse(BUILDER_USS, "builtin:builder.uss"));
    let root = host.root();
    let bar = root.add(VisualElement::new());
    bar.add_class("ub-toolbar");
    let file = bar.add(Label::new(""));
    file.set_name("file");
    file.add_class("ub-file");
    let u = ub.clone();
    bar.add(Button::new("Undo")).set_clicked(move || u.borrow_mut().undo());
    bar.add(Button::new("Save")).set_clicked(|| defer(|a| a.save_ui_builder()));
    let sizes = ["600 x 400", "800 x 600", "1280 x 720", "1920 x 1080", "400 x 700"];
    let size = bar.add(DropdownField::new("Canvas", sizes.iter().map(|s| s.to_string()).collect(), 0));
    let u = ub.clone();
    size.register_callback(EventType::Change, move |_| {
        let v = size.value();
        let mut it = v.split(" x ").map(|p| p.trim().parse::<i32>());
        if let (Some(Ok(w)), Some(Ok(h))) = (it.next(), it.next()) {
            let mut u = u.borrow_mut();
            u.canvas_w = w;
            u.canvas_h = h;
            u.rebuild_preview = true;
        }
    });
    let runtime = ub.borrow().runtime_theme;
    let theme =
        bar.add(DropdownField::new("Theme", vec!["Runtime".into(), "Dark".into()], if runtime { 0 } else { 1 }));
    let u = ub.clone();
    theme.register_callback(EventType::Change, move |_| {
        let mut u = u.borrow_mut();
        u.runtime_theme = theme.index() == 0;
        u.rebuild_preview = true;
    });

    let main = root.add(VisualElement::new());
    main.add_class("ub-main");
    // Left: library + hierarchy.
    let left = main.add(VisualElement::new());
    left.add_class("ub-left");
    left.add(Label::new("Library")).add_class("ub-header");
    let lib_scroll = left.add(ScrollView::new(ScrollMode::Vertical));
    lib_scroll.add_class("ub-library-scroll");
    let lib = lib_scroll.add(VisualElement::new());
    lib.add_class("ub-library");
    for t in LIBRARY {
        let b = lib.add(Button::new(t));
        let u = ub.clone();
        // Adds the element inside the selected one (or the document root).
        b.set_clicked(move || u.borrow_mut().add_element(t, true));
        b.set_tooltip(&format!("Add {t} to the selected element"));
    }
    left.add(Label::new("Hierarchy")).add_class("ub-header");
    let tools = left.add(VisualElement::new());
    tools.add_class("ub-hier-tools");
    let u = ub.clone();
    tools.add(Button::new("Up")).set_clicked(move || u.borrow_mut().move_selected(-1));
    let u = ub.clone();
    tools.add(Button::new("Down")).set_clicked(move || u.borrow_mut().move_selected(1));
    let u = ub.clone();
    tools.add(Button::new("Duplicate")).set_clicked(move || u.borrow_mut().duplicate_selected());
    let u = ub.clone();
    tools.add(Button::new("Delete")).set_clicked(move || u.borrow_mut().delete_selected());
    let hier = left.add(ListView::new());
    hier.set_name("hierarchy");
    hier.add_class("ub-hierarchy");
    hier.set_fixed_item_height(20.0);
    hier.set_make_item(|| {
        let row = VisualElement::new();
        row.add_class("ub-row");
        row.add(Label::new("")).add_class("ub-row__label");
        row.upcast()
    });
    let u = ub.clone();
    hier.set_bind_item(move |row, i| {
        let u = u.borrow();
        let Some(path) = usize::try_from(i).ok().and_then(|i| u.flat.get(i)) else { return };
        let Some(n) = u.doc.as_ref().and_then(|d| at_path(d, path)) else { return };
        row.set_style("padding-left", &format!("{}px", 4 + (path.len() as i32 - 1) * 12));
        let mut label = n.ty.clone();
        let name = attr(n, "name");
        if !name.is_empty() {
            label += &format!(" #{name}");
        }
        let cls = attr(n, "class");
        if !cls.is_empty() {
            label += &format!(" .{cls}");
        }
        let text = attr(n, "text");
        if !text.is_empty() {
            label += &format!("  \"{text}\"");
        }
        row.child_at(0).set_text(&label);
    });
    let u = ub.clone();
    hier.set_on_selection_changed(move |sel| {
        let mut u = u.borrow_mut();
        let Some(p) = sel.first().and_then(|&i| usize::try_from(i).ok()).and_then(|i| u.flat.get(i)).cloned() else {
            return;
        };
        if u.selected != p {
            u.selected = p;
            u.rebuild_inspector = true;
        }
    });
    // Center: the preview canvas.
    let center = main.add(VisualElement::new());
    center.add_class("ub-center");
    let cscroll = center.add(ScrollView::new(ScrollMode::VerticalAndHorizontal));
    cscroll.add_class("ub-canvas-scroll");
    cscroll.content().add_class("ub-canvas-host");
    let canvas = cscroll.add(VisualElement::new());
    canvas.set_name("canvas");
    canvas.add_class("ub-canvas");
    let u = ub.clone();
    let canvas_el = canvas.el();
    canvas.register_trickle_callback(EventType::PointerDown, move |e| {
        // Select the node of the clicked preview element; the preview itself does not react to the click.
        let mut a = e.target;
        while let Some(x) = a {
            if x == canvas_el {
                break;
            }
            let id =
                x.user_json().get("uxml").and_then(|u| u.get("data-ub")).and_then(|v| v.as_str()).map(str::to_string);
            if let Some(id) = id {
                if let Ok(id) = id.parse::<usize>() {
                    let mut u = u.borrow_mut();
                    if let Some(p) = u.flat.get(id).cloned() {
                        u.selected = p;
                        u.rebuild_inspector = true;
                        u.rebuild_hierarchy = true;
                    }
                }
                break;
            }
            a = x.parent();
        }
        e.stop_propagation();
    });
    // Right: inspector and style sheet.
    let right = main.add(VisualElement::new());
    right.add_class("ub-right");
    let tabs = right.add(TabView::new());
    let insp_tab = tabs.add_tab("Inspector");
    let insp = insp_tab.add(ScrollView::new(ScrollMode::Vertical));
    insp.set_name("inspector");
    insp.add_class("ub-inspector");
    insp.content().add_class("ub-inspector-content");
    let uss_tab = tabs.add_tab("Style Sheet");
    let uss_path = ub.borrow().uss_path.clone();
    let note = uss_tab.add(Label::new(if uss_path.is_empty() {
        "This document has no <Style src> sheet."
    } else {
        &uss_path
    }));
    note.add_class("ub-note");
    let uss = uss_tab.add(TextField::new(""));
    uss.set_name("uss");
    uss.add_class("ub-uss");
    uss.set_multiline(true);
    uss.set_value(&ub.borrow().uss_text, false);
    uss.set_enabled(!uss_path.is_empty());
    let u = ub.clone();
    uss.register_callback(EventType::Change, move |e| {
        if e.target != Some(uss.el()) {
            return;
        }
        let mut u = u.borrow_mut();
        u.uss_text = uss.value();
        u.uss_dirty = true;
    });
    uss_tab.add(Button::new("Apply Style Sheet")).set_clicked(|| defer(|a| a.apply_ui_builder_style_sheet()));
    {
        let mut u = ub.borrow_mut();
        u.rebuild_preview = true;
        u.rebuild_hierarchy = true;
        u.rebuild_inspector = true;
    }
    host
}

/// The inspector of the selected node.
fn build_inspector(ub: &Rc<RefCell<BuilderState>>, insp: Element) {
    insp.clear();
    let u = ub.borrow();
    let Some(n) = u.selected_node() else {
        insp.add(Label::new(
            "Select an element in the hierarchy or the canvas. Library buttons add elements to the selection.",
        ))
        .add_class("ub-note");
        return;
    };
    let path = u.selected.clone();
    insp.add(Label::new(&n.ty)).add_class("ub-header");
    let attrs = insp.add(Foldout::new("Attributes"));
    let field = |parent: Element, label: &str, value: &str| {
        let f = parent.add(TextField::new(label));
        f.kind().is_delayed.set(true);
        f.set_value(value, false);
        f
    };
    for a in attributes_for(&n.ty) {
        let f = field(attrs.el(), a, &attr(n, a));
        let (u, p) = (ub.clone(), path.clone());
        f.register_callback(EventType::Change, move |e| {
            if e.target == Some(f.el()) {
                u.borrow_mut().set_node_attr(&p, a, &f.value());
            }
        });
    }
    if !n.children.is_empty() || n.ty == "Label" || n.ty == "Button" {
        let tf = field(attrs.el(), "inner text", &n.text);
        let (u, p) = (ub.clone(), path.clone());
        tf.register_callback(EventType::Change, move |e| {
            if e.target != Some(tf.el()) {
                return;
            }
            let mut u = u.borrow_mut();
            if u.doc.as_ref().and_then(|d| at_path(d, &p)).is_some() {
                u.snapshot();
                if let Some(nn) = u.doc.as_mut().and_then(|d| at_path_mut(d, &p)) {
                    nn.text = tf.value();
                }
                u.changed(true);
            }
        });
    }
    let styles = insp.add(Foldout::new("Inline Styles"));
    let props = parse_inline(&attr(n, "style"));
    for prop in STYLE_PROPS {
        let value = props.iter().rev().find(|(k, _)| k == prop).map(|(_, v)| v.clone()).unwrap_or_default();
        let f = field(styles.el(), prop, &value);
        f.input().set_placeholder("-");
        let (u, p) = (ub.clone(), path.clone());
        f.register_callback(EventType::Change, move |e| {
            if e.target == Some(f.el()) {
                u.borrow_mut().set_node_style(&p, prop, &f.value());
            }
        });
    }
}

// Entry points other modules call (Project window).

pub(crate) trait UiBuilderExt {
    fn draw_ui_builder(&mut self);
    fn draw_ui_builder_content(&mut self);
    fn open_ui_builder(&mut self, uxml_path: &str);
    fn save_ui_builder(&mut self);
    fn apply_ui_builder_style_sheet(&mut self);
    fn ui_builder_test_command(&mut self, c: &str) -> bool;
    fn create_ui_document_asset(&mut self, folder: &str) -> String;
}

impl UiBuilderExt for EditorApp {
    fn draw_ui_builder(&mut self) {
        self.dock_window(
            "UI Builder###UIBuilder",
            Vec2::new(1100.0, 680.0),
            |a| &mut a.show.ui_builder,
            |app| app.draw_ui_builder_content(),
        );
    }

    fn draw_ui_builder_content(&mut self) {
        let ub = ub(&mut self.tools.ui_builder_window);
        if ub.borrow().doc.is_none() {
            self.toolkit_panel(
                "UI Builder Empty",
                |f, _| {
                    f.note("Open a .uxml document (double-click it in the Project window) or create one:");
                    f.btn(
                        "Create UI Document",
                        |a| {
                            let folder = a.current_folder.clone();
                            let p = a.create_ui_document_asset(&folder);
                            a.open_ui_builder(&p);
                        },
                        "",
                    )
                    .set_style("align-self", "flex-start");
                },
                None,
                0.0,
                0.0,
            );
            return;
        }
        let host = self.tools.ui_builder_window.host.get_or_insert_with(|| build_builder(&ub));
        let root = host.root();
        let (Some(file), Some(hier), Some(canvas), Some(insp)) = (
            root.q_as::<Label>("file", ""),
            root.q_as::<ListView>("hierarchy", ""),
            root.q_name("canvas"),
            root.q_as::<ScrollView>("inspector", ""),
        ) else {
            return;
        };
        let (dirty, title) = {
            let u = ub.borrow();
            (u.dirty || u.uss_dirty, u.path.clone())
        };
        file.set_text(&format!("{title}{}", if dirty { "  *" } else { "" }));
        file.enable_class("ub-dirty", dirty);

        let (rebuild_hierarchy, count, sel_index) = {
            let mut u = ub.borrow_mut();
            u.flat = u.element_paths();
            let sel = u.flat.iter().position(|p| *p == u.selected).map(|i| i as i32);
            (std::mem::replace(&mut u.rebuild_hierarchy, false), u.flat.len() as i32, sel)
        };
        if rebuild_hierarchy {
            hier.set_item_count(count);
            hier.refresh_items();
        }
        if hier.selected_index() != sel_index.unwrap_or(-1) {
            hier.set_selection(sel_index.as_slice(), false);
            if let Some(i) = sel_index {
                hier.scroll_to_item(i);
            }
        }

        // Preview: re-parse the annotated document so styles and templates resolve exactly as at runtime.
        let preview = {
            let mut u = ub.borrow_mut();
            if std::mem::replace(&mut u.rebuild_preview, false) {
                let mut annotated = u.doc.clone().unwrap_or_default();
                annotate(&mut annotated, &mut 0);
                let text = VisualTreeAsset { root: annotated, ..Default::default() }.serialize();
                Some((text, u.path.clone(), u.canvas_w, u.canvas_h, u.runtime_theme))
            } else {
                None
            }
        };
        if let Some((text, path, w, h, runtime)) = preview {
            canvas.clear();
            for s in canvas.style_sheets() {
                canvas.remove_style_sheet(&s);
            }
            canvas.set_inline_style(&format!("width: {w}px; height: {h}px"));
            // The theme applies to the canvas subtree; "unity-panel" gives the preview the theme's variables and font.
            canvas.add_class("unity-panel");
            canvas.enable_class("ub-canvas--runtime", runtime);
            canvas.enable_class("ub-canvas--dark", !runtime);
            canvas.add_style_sheet(uitk::default_theme(if runtime { "runtime" } else { "dark" }));
            let db = self.engine.db().borrow();
            let doc = VisualTreeAsset::parse_in(Some(&*db), &text, &path);
            doc.clone_tree(Some(&*db), canvas);
        }
        // Outline the selected element in the preview.
        host::set_highlight(0);
        if let Some(i) = sel_index {
            let want = i.to_string();
            canvas.visit(&mut |e| {
                if e.user_json().get("uxml").and_then(|u| u.get("data-ub")).and_then(|v| v.as_str())
                    == Some(want.as_str())
                {
                    host::set_highlight(e.handle());
                }
            });
        }

        // Inspector of the selected node.
        let host = self.tools.ui_builder_window.host.as_mut().expect("builder host");
        let editing = host.panel().focused().is_some_and(|f| insp.is_ancestor_of(f));
        let rebuild = ub.borrow().rebuild_inspector && !editing;
        if rebuild {
            ub.borrow_mut().rebuild_inspector = false;
            build_inspector(&ub, insp.el());
        }
        host.draw("builder", Vec2::default());
        // Keyboard shortcuts.
        if gui::is_window_focused() && !host.panel().wants_text_input() && gui::io().key_ctrl {
            if gui::is_key_pressed(gui::letter('S'), false) {
                self.save_ui_builder();
            }
            if gui::is_key_pressed(gui::letter('Z'), false) {
                ub.borrow_mut().undo();
            }
        }
    }

    /// Opens a .uxml document (project path) in the UI Builder; its first `<Style src>` is the sheet edited there.
    fn open_ui_builder(&mut self, uxml_path: &str) {
        let abs = self.db().absolute_path(uxml_path);
        let Ok(text) = read_text_file(&abs) else {
            self.set_status(&format!("Cannot read {uxml_path}"), 0);
            return;
        };
        let doc = VisualTreeAsset::parse(&text, uxml_path);
        let mut st = BuilderState { path: uxml_path.to_string(), doc: Some(doc.root.clone()), ..Default::default() };
        if let Some(src) =
            doc.root.children.iter().filter(|c| c.ty == "Style").find_map(|c| c.attr("src").filter(|s| !s.is_empty()))
        {
            st.uss_path = uitk::resolve_asset_path(uxml_path, src);
            st.uss_text = read_text_file(self.db().absolute_path(&st.uss_path)).unwrap_or_default();
        }
        *ub(&mut self.tools.ui_builder_window).borrow_mut() = st;
        self.show.ui_builder = true;
        self.tools.ui_builder_window.host = None; // rebuild the window for the new document
    }

    /// Writes the document (and the edited style sheet) back to the project.
    fn save_ui_builder(&mut self) {
        let (path, text, uss) = {
            let ub = ub(&mut self.tools.ui_builder_window);
            let u = ub.borrow();
            if u.doc.is_none() {
                return;
            }
            let uss = (!u.uss_path.is_empty() && u.uss_dirty).then(|| (u.uss_path.clone(), u.uss_text.clone()));
            (u.path.clone(), u.serialize(), uss)
        };
        let mut ok = write_text_file(self.db().absolute_path(&path), &text).is_ok();
        if let Some((p, t)) = uss {
            ok &= write_text_file(self.db().absolute_path(&p), &t).is_ok();
        }
        if ok {
            let ub = ub(&mut self.tools.ui_builder_window);
            let mut u = ub.borrow_mut();
            u.dirty = false;
            u.uss_dirty = false;
            drop(u);
            self.set_status(&format!("Saved {path}"), 0);
        } else {
            self.set_status(&format!("Could not save {path}"), 0);
        }
        self.db().refresh();
    }

    /// "Apply Style Sheet": writes the edited sheet and refreshes the preview.
    fn apply_ui_builder_style_sheet(&mut self) {
        let (p, t) = {
            let ub = ub(&mut self.tools.ui_builder_window);
            let u = ub.borrow();
            (u.uss_path.clone(), u.uss_text.clone())
        };
        if p.is_empty() {
            return;
        }
        let _ = write_text_file(self.db().absolute_path(&p), &t);
        let ub = ub(&mut self.tools.ui_builder_window);
        let mut u = ub.borrow_mut();
        u.uss_dirty = false;
        u.rebuild_preview = true;
    }

    /// Automation: `ub-open:<path>`, `ub-select:<preorder index>`, `ub-add:<type>`, `ub-attr:<name>=<value>`,
    /// `ub-style:<prop>=<value>`, `ub-save`.
    fn ui_builder_test_command(&mut self, c: &str) -> bool {
        if let Some(p) = c.strip_prefix("ub-open:") {
            self.open_ui_builder(p);
            return true;
        }
        let ub = ub(&mut self.tools.ui_builder_window);
        if ub.borrow().doc.is_none() {
            return false;
        }
        let kv = |s: &str| match s.split_once('=') {
            Some((k, v)) => (k.to_string(), v.to_string()),
            None => (s.to_string(), String::new()),
        };
        if let Some(i) = c.strip_prefix("ub-select:") {
            let mut u = ub.borrow_mut();
            let flat = u.element_paths();
            if let Some(p) = i.trim().parse::<usize>().ok().and_then(|i| flat.get(i)) {
                u.selected = p.clone();
                u.rebuild_inspector = true;
            }
            return true;
        }
        if let Some(t) = c.strip_prefix("ub-add:") {
            ub.borrow_mut().add_element(t, false);
            return true;
        }
        if let Some(a) = c.strip_prefix("ub-attr:") {
            let (k, v) = kv(a);
            let mut u = ub.borrow_mut();
            let sel = u.selected.clone();
            if u.doc.as_ref().and_then(|d| at_path(d, &sel)).is_some() {
                u.set_node_attr(&sel, &k, &v);
                u.rebuild_inspector = true;
            }
            return true;
        }
        if let Some(a) = c.strip_prefix("ub-style:") {
            let (k, v) = kv(a);
            let mut u = ub.borrow_mut();
            let sel = u.selected.clone();
            if u.doc.as_ref().and_then(|d| at_path(d, &sel)).is_some() {
                u.set_node_style(&sel, &k, &v);
                u.rebuild_inspector = true;
            }
            return true;
        }
        if c == "ub-save" {
            self.save_ui_builder();
            return true;
        }
        false
    }

    /// A new UXML document (and its style sheet) in `folder`: the new asset's path.
    fn create_ui_document_asset(&mut self, folder: &str) -> String {
        let mut db = self.db();
        let uxml = db.unique_path(folder, "NewUIDocument", ".uxml");
        let p = std::path::Path::new(&uxml);
        let stem = p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        let parent = p.parent().map(|s| s.to_string_lossy().replace('\\', "/")).unwrap_or_default();
        let uss = format!("{parent}/{stem}.uss");
        let _ = write_text_file(db.absolute_path(&uss), ".root {\n    flex-grow: 1;\n    padding: 10px;\n}\n");
        let _ = write_text_file(
            db.absolute_path(&uxml),
            &format!(
                "<ui:UXML xmlns:ui=\"UnityEngine.UIElements\">\n    <ui:Style src=\"{stem}.uss\" />\n    <ui:VisualElement name=\"root\" class=\"root\" />\n</ui:UXML>\n"
            ),
        );
        db.refresh();
        uxml
    }
}

pub fn draw_ui_builder(app: &mut EditorApp) {
    <EditorApp as UiBuilderExt>::draw_ui_builder(app);
}
pub fn open_ui_builder(app: &mut EditorApp, uxml_path: &str) {
    <EditorApp as UiBuilderExt>::open_ui_builder(app, uxml_path);
}
pub fn save_ui_builder(app: &mut EditorApp) {
    <EditorApp as UiBuilderExt>::save_ui_builder(app);
}
pub fn apply_ui_builder_style_sheet(app: &mut EditorApp) {
    <EditorApp as UiBuilderExt>::apply_ui_builder_style_sheet(app);
}
pub fn ui_builder_test_command(app: &mut EditorApp, c: &str) -> bool {
    <EditorApp as UiBuilderExt>::ui_builder_test_command(app, c)
}
pub fn create_ui_document_asset(app: &mut EditorApp, folder: &str) -> String {
    <EditorApp as UiBuilderExt>::create_ui_document_asset(app, folder)
}
