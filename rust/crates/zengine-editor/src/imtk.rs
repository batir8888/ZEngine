//! Immediate-mode GUI on UI Toolkit (C++ `ImTk.h` / `.cpp`).
//!
//! Two front ends share one engine: the GuiOp backend of C# GUILayout/EditorGUILayout ([`call`], used by the
//! editor scripting bridge) and the [`ui`] functions, which have the shape of the immediate-mode calls used by the
//! editor's inspectors. Inside a toolkit pass ([`ui::pass`], an `ImmediateGui` container or `Form::imgui`) the calls
//! build UI Toolkit elements; outside one they do nothing.
//!
//! A pass walks the containers in call order and reuses the element at the same position when its kind and key
//! (label, choices) match; the rest of a container is rebuilt. User edits are kept on the element and reported by
//! the next pass (the call returns true and writes the value), as an IMGUI control does on the frame of the edit.

use std::cell::RefCell;
use std::rc::Rc;

use zengine_core::{Json, ObjectId};
use zengine_math::{Color, Vec2};
use zengine_ui::uitk::{
    self, Button, ColorField, DropdownField, Element, EventType, Foldout, Handle, HelpBox, HelpBoxType, Label,
    MenuItem, NumericField, Owned, ProgressBar, ScrollMode, ScrollView, Slider, StyleSheet, TextField, Toggle,
    VectorField, VisualElement,
};

use crate::form::{self, ObjectField, ObjectFieldExt};

/// Op codes of `ZEngine.GuiOp` (managed/ZEngine/EditorApi/Gui.cs).
pub mod op {
    pub const LABEL: i32 = 0;
    pub const BUTTON: i32 = 1;
    pub const TOGGLE: i32 = 2;
    pub const FLOAT_FIELD: i32 = 3;
    pub const INT_FIELD: i32 = 4;
    pub const SLIDER: i32 = 5;
    pub const INT_SLIDER: i32 = 6;
    pub const TEXT_FIELD: i32 = 7;
    pub const TEXT_AREA: i32 = 8;
    pub const VECTOR: i32 = 9;
    pub const COLOR: i32 = 10;
    pub const FOLDOUT: i32 = 11;
    pub const HELP_BOX: i32 = 12;
    pub const POPUP: i32 = 13;
    pub const SPACE: i32 = 14;
    pub const SEPARATOR: i32 = 15;
    pub const BEGIN_HORIZONTAL: i32 = 16;
    pub const END_HORIZONTAL: i32 = 17;
    pub const BEGIN_SCROLL: i32 = 18;
    pub const END_SCROLL: i32 = 19;
    pub const BEGIN_DISABLED: i32 = 20;
    pub const END_DISABLED: i32 = 21;
    pub const INDENT: i32 = 22;
    pub const LABEL_FIELD: i32 = 23;
    pub const WINDOW_INFO: i32 = 25;
    pub const PROGRESS_BAR: i32 = 26;
    pub const OBJECT_FIELD: i32 = 27;
    pub const NEXT_WIDTH: i32 = 28;
    pub const BEGIN_VERTICAL: i32 = 29;
    pub const END_VERTICAL: i32 = 30;
    pub const TOOLBAR: i32 = 31;
    pub const BOLD_LABEL: i32 = 32;
    pub const LAST_TEXT: i32 = 99;
}

const USS: &str = r#"
.sg-root { padding: 2px 2px 6px 2px; }
.sg-row { flex-direction: row; align-items: center; flex-shrink: 0; }
.sg-row > .unity-base-field { flex-grow: 1; flex-shrink: 1; min-width: 30px; }
.sg-row > .unity-button { flex-shrink: 0; }
.sg-col { flex-shrink: 0; }
.sg-label { white-space: normal; padding: 1px 3px; flex-shrink: 0; }
.sg-row > .sg-label { white-space: nowrap; }
.sg-bold { -unity-font-style: bold; padding: 6px 3px 2px 3px; border-bottom-width: 1px; border-color: var(--line); margin-bottom: 2px; }
.sg-separator { height: 1px; background-color: var(--line); margin: 4px 0; flex-shrink: 0; }
.imtk-line > .sg-bold, .imtk-line > .sg-separator { flex-grow: 1; }
.sg-info { flex-direction: row; align-items: center; min-height: 18px; margin: 1px 3px; flex-shrink: 0; }
.sg-info__label { width: 42%; min-width: 90px; max-width: 280px; color: var(--text-label); white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
.sg-info__value { flex-grow: 1; flex-shrink: 1; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
.sg-toolbar { flex-direction: row; flex-shrink: 0; margin: 2px 3px; }
.sg-toolbar > .unity-button { flex-grow: 1; margin: 0 1px; border-radius: 0; }
.sg-toolbar > .sg-toolbar__on { background-color: var(--button-pressed); }
.sg-foldout { flex-shrink: 0; }
.sg-scroll { flex-shrink: 1; }
.unity-base-field.sg-nolabel > .unity-base-field__label { display: none; }
.imtk-line { flex-direction: row; align-items: center; flex-shrink: 0; min-height: 18px; flex-wrap: nowrap; }
.imtk-line > .unity-base-field { flex-grow: 1; flex-shrink: 1; min-width: 40px; }
.unity-base-field.imtk-inline > .unity-base-field__label { width: auto; min-width: 0; padding-right: 4px; }
.imtk-line > .unity-button { flex-shrink: 0; margin: 1px 2px; }
.imtk-line > .sg-label { white-space: nowrap; flex-shrink: 1; overflow: hidden; text-overflow: ellipsis; }
.imtk-wrap { white-space: normal; flex-shrink: 1; flex-grow: 1; }
.imtk-dim { color: var(--text-muted); }
.imtk-field-label { width: 42%; min-width: 110px; max-width: 280px; padding: 0 4px 0 3px; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; flex-shrink: 0; }
.imtk-small { min-height: 18px; padding: 0 6px; }
.imtk-selectable { padding: 1px 4px; flex-grow: 1; border-radius: 2px; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
.imtk-selectable:hover { background-color: var(--bg-raised); }
.imtk-selectable--on { background-color: var(--selection); }
.imtk-combo { flex-grow: 1; flex-shrink: 1; min-width: 60px; }
.imtk-combo__button { flex-direction: row; align-items: center; background-color: var(--input); border-width: 1px; border-color: var(--input-border); border-radius: var(--radius); padding: 0 4px 0 6px; min-height: 18px; flex-grow: 1; }
.imtk-combo__button:hover { border-color: var(--input-hover); }
.imtk-combo__text { flex-grow: 1; flex-shrink: 1; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; padding: 0; }
.imtk-combo__arrow { width: 10px; height: 10px; flex-shrink: 0; }
.imtk-group { flex-direction: column; flex-shrink: 1; }
.imtk-tree { flex-shrink: 0; flex-grow: 1; }
.imtk-tree > .unity-foldout__content { margin-left: 12px; }
.imtk-header { flex-grow: 1; flex-shrink: 0; margin: 2px 0; }
.imtk-header > .unity-foldout__toggle { background-color: var(--bg-header); padding: 0 2px; min-height: 20px; }
.imtk-tabs { flex-grow: 1; flex-shrink: 0; }
.imtk-tabs__bar { flex-direction: row; border-bottom-width: 1px; border-color: var(--line); margin-bottom: 4px; flex-shrink: 0; }
.imtk-tabs__bar > .unity-button { margin: 0 1px 0 0; border-radius: var(--radius) var(--radius) 0 0; min-height: 18px; }
.imtk-tabs__bar > .imtk-tab--on { background-color: var(--button-pressed); }
.imtk-table { flex-grow: 1; flex-shrink: 0; }
.imtk-table__row { flex-direction: row; align-items: center; flex-shrink: 0; min-height: 18px; }
.imtk-table__row--odd { background-color: var(--row-alt); }
.imtk-table__head { -unity-font-style: bold; color: var(--text); }
.imtk-cell { flex-grow: 1; flex-basis: 0; flex-shrink: 1; min-width: 0; overflow: hidden; }
.imtk-swatch { border-width: 1px; border-color: var(--line); border-radius: 2px; flex-shrink: 0; }
.imtk-image { flex-shrink: 0; }
.imtk-mask { flex-grow: 1; flex-shrink: 1; }
.imtk-container { flex-direction: column; flex-grow: 1; flex-shrink: 1; min-width: 0; }
.imtk-container--row { flex-direction: row; align-items: flex-start; }
.imtk-drag-bar { flex-grow: 1; flex-shrink: 1; min-width: 30px; margin: 1px 3px; }
.imtk-menu-button { width: 16px; min-height: 16px; -unity-text-align: middle-center; padding: 0; margin: 0 1px; border-radius: 2px; color: var(--text-label); flex-shrink: 0; }
.imtk-menu-button:hover { background-color: var(--button-hover); color: var(--text-strong); }
.imtk-line > .sg-toolbar { flex-grow: 1; flex-shrink: 1; }
.sf-prop .imtk-tree, .sf-foldout-group .imtk-tree { flex-shrink: 1; min-width: 0; }
.sf-prop .unity-foldout__content, .sf-foldout-group .unity-foldout__content { min-width: 0; }
.sf-prop .imtk-line > .unity-help-box, .sf-box .imtk-line > .unity-help-box { flex-grow: 1; flex-shrink: 1; margin: 2px 3px; }
.sf-header { -unity-font-style: bold; padding: 7px 3px 1px 3px; flex-grow: 1; }
.sf-title { -unity-font-style: bold; padding: 7px 3px 1px 3px; flex-grow: 1; }
.sf-title--plain { -unity-font-style: normal; }
.sf-subtitle { color: var(--text-muted); padding: 0 3px 1px 3px; flex-grow: 1; }
.sf-ruled { border-bottom-width: 1px; border-color: var(--line-strong); margin-bottom: 3px; padding-bottom: 2px; }
.sf-box { border-width: 1px; border-color: var(--line-soft); border-radius: var(--radius-small); background-color: var(--row-alt); margin: 3px 0 4px 0; padding: 0 2px 3px 0; }
.sf-box__title { -unity-font-style: bold; padding: 3px 4px; flex-grow: 1; border-bottom-width: 1px; border-color: var(--line-soft); margin-bottom: 2px; }
.sf-box__title--center { -unity-text-align: middle-center; }
.sf-group-foldout { margin: 2px 0; border-width: 1px; border-color: var(--line-soft); border-radius: var(--radius-small); }
.sf-group-foldout > .unity-foldout__toggle { background-color: var(--bg-header); min-height: 20px; padding: 0 2px; -unity-font-style: bold; }
.sf-group-foldout > .unity-foldout__toggle:hover { background-color: var(--bg-raised); }
.imtk-tree.sf-group-foldout > .unity-foldout__content { margin-left: 6px; padding: 2px 2px 3px 0; }
.sf-group-title { -unity-font-style: bold; padding: 4px 3px 1px 3px; }
.sf-hgroup__row { flex-grow: 1; }
.sf-hgroup__col { flex-grow: 1; flex-basis: 0; min-width: 0; margin-right: 3px; }
.sf-hgroup__col .imtk-field-label { width: auto; min-width: 0; max-width: 50%; padding-right: 6px; }
.sf-tabs { margin: 3px 0 4px 0; border-width: 1px; border-color: var(--line-soft); border-radius: var(--radius-small); }
.sf-tabs .sg-toolbar { margin: 0; }
.sf-tabs__page { padding: 3px 2px 2px 0; }
.sf-list__header { flex-grow: 1; }
.sf-list { margin: 0 0 3px 14px; border-width: 1px; border-color: var(--line-soft); border-radius: var(--radius-small); background-color: var(--bg-sunken); padding: 2px 2px 0 0; }
.sf-list__index { color: var(--text-muted); min-width: 20px; -unity-text-align: middle-right; padding: 0 6px 0 0; flex-shrink: 0; }
.sf-list__empty { color: var(--text-dim); -unity-font-style: italic; padding: 2px 6px; }
.sf-list__pager { color: var(--text-muted); flex-grow: 1; }
.sf-list__footer { justify-content: flex-end; margin: 1px 0 2px 0; flex-grow: 1; }
.sf-list__footer > .unity-button { min-width: 22px; margin: 0 1px; }
.sf-suffix { color: var(--text-muted); padding: 0 4px 0 2px; flex-shrink: 0; }
.sf-shown { color: var(--text); flex-grow: 1; padding: 1px 3px; }
.sf-empty { color: var(--text-dim); -unity-font-style: italic; padding: 2px 3px; }
.sf-button { margin: 2px 3px; }
.imtk-code { flex-grow: 1; flex-shrink: 1; flex-basis: 0; min-width: 0; margin: 2px 3px; background-color: var(--bg-code); border-width: 1px; border-color: var(--line-soft); border-radius: var(--radius-small); }
"#;

thread_local! {
    static SHEET: Rc<StyleSheet> = StyleSheet::parse(USS, "builtin:immediate-gui.uss");
    static TK: RefCell<Vec<Gui>> = const { RefCell::new(Vec::new()) };
    static LAST_TEXT: RefCell<String> = const { RefCell::new(String::new()) };
}

pub fn sheet() -> Rc<StyleSheet> {
    SHEET.with(|s| s.clone())
}

/// The text of the last edited text field (GuiOp LastText).
pub fn last_text() -> String {
    LAST_TEXT.with(|s| s.borrow().clone())
}
fn set_last_text(t: String) {
    LAST_TEXT.with(|s| *s.borrow_mut() = t);
}

pub fn split_lines(s: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut cur = String::new();
    for ch in s.chars() {
        if ch == '\n' {
            out.push(std::mem::take(&mut cur));
        } else {
            cur.push(ch);
        }
    }
    if !cur.is_empty() || !out.is_empty() {
        out.push(cur);
    }
    out
}

#[derive(Clone)]
struct Frame {
    parent: Element,
    next: usize,
    horizontal: bool,
    /// Line layout: items go into rows ("lines"), same_line keeps the row.
    lines: bool,
    line: Option<Element>,
    line_next: usize,
}

/// The state of one pass (C++ `imtk::Gui`).
pub struct Gui {
    root: Element,
    stack: Vec<Frame>,
    disabled: i32,
    indent: f32,
    /// -2 none, -1 stretch, else pixels.
    next_width: f32,
    pub focused: bool,
    pub hovered: bool,
    /// A ui:: pass (lines layout).
    imgui: bool,
    same_line: bool,
    /// The last item (is_item_hovered, set_tooltip, drag & drop targets).
    last: Option<Element>,
    combos: Vec<ComboState>,
    tabs: Vec<TabState>,
    tables: Vec<TableState>,
    disabled_stack: Vec<bool>,
}

struct ComboState {
    el: Element,
    items: Vec<MenuItem>,
    pick: i32,
    index: i32,
}
#[derive(Clone, Copy)]
struct TabState {
    bar: Element,
    content: Element,
    el: Element,
    index: usize,
    selected: usize,
}
#[derive(Default)]
struct TableState {
    row: i32,
    in_row: bool,
    in_cell: bool,
    headers: Vec<String>,
}

fn with_tk<R>(f: impl FnOnce(&mut Gui) -> R) -> Option<R> {
    TK.with(|t| t.borrow_mut().last_mut().map(f))
}

/// Inside a pass.
pub fn active_pass() -> bool {
    TK.with(|t| !t.borrow().is_empty())
}

/// Starts a pass building into `root` (`imgui_layout`: ui:: line layout; false: GUILayout's vertical stacking).
pub fn begin(root: Element, imgui_layout: bool) {
    let f = Frame {
        parent: root.content_container(),
        next: 0,
        horizontal: false,
        lines: imgui_layout,
        line: None,
        line_next: 0,
    };
    if !root.has_class("sg-root") {
        root.add_class("sg-root");
        root.add_class("ed-window");
        root.add_style_sheet(form::form_sheet());
        root.add_style_sheet(sheet());
    }
    TK.with(|t| {
        t.borrow_mut().push(Gui {
            root,
            stack: vec![f],
            disabled: 0,
            indent: 0.0,
            next_width: -2.0,
            focused: false,
            hovered: false,
            imgui: imgui_layout,
            same_line: false,
            last: None,
            combos: Vec::new(),
            tabs: Vec::new(),
            tables: Vec::new(),
            disabled_stack: Vec::new(),
        })
    });
}

/// Ends the pass: the children no call reached are removed.
pub fn end() {
    let g = TK.with(|t| t.borrow_mut().pop());
    if let Some(g) = g {
        for f in g.stack.iter().rev() {
            trim(f);
        }
    }
}

/// Sets the window state reported by GuiOp WindowInfo.
pub fn set_window_state(focused: bool, hovered: bool) {
    with_tk(|t| {
        t.focused = focused;
        t.hovered = hovered;
    });
}

fn trim_from(parent: Element, keep: usize) {
    while parent.child_count() > keep {
        parent.child_at(parent.child_count() - 1).remove();
    }
}
/// Removes the children of a container (and of its open line) that this pass did not reach.
fn trim(f: &Frame) {
    if f.lines
        && let Some(l) = f.line
        && l.is_alive()
    {
        trim_from(l, f.line_next);
    }
    if f.parent.is_alive() {
        trim_from(f.parent, f.next);
    }
}

fn slot(parent: Element, next: &mut usize, op: i32, key: &str, make: &dyn Fn() -> Owned) -> (Element, bool) {
    let mut e = None;
    if *next < parent.child_count() {
        let c = parent.child_at(*next);
        let matches = c.read_user_json(|j| {
            j.get("op").and_then(|v| v.as_i64()) == Some(op as i64)
                && j.get("key").and_then(|v| v.as_str()) == Some(key)
        });
        if matches {
            e = Some(c);
        } else {
            trim_from(parent, *next);
        }
    }
    let mut made = false;
    let e = match e {
        Some(e) => e,
        None => {
            let m = make();
            m.set_user_json(serde_json::json!({"op": op, "key": key}));
            made = true;
            parent.add(m)
        }
    };
    *next += 1;
    (e, made)
}

/// Pushes a container as the target of the next items (popped with [`pop`]).
pub fn push(container: Element, lines: bool, horizontal: bool) {
    with_tk(|t| {
        t.stack.push(Frame { parent: container, next: 0, horizontal, lines, line: None, line_next: 0 });
        t.same_line = false;
    });
}

pub fn pop() {
    with_tk(|t| {
        if t.stack.len() <= 1 {
            return;
        }
        let f = t.stack.pop().expect("frame");
        trim(&f);
        t.same_line = false;
    });
}

/// The element at the current position of the open container (reused when kind and key match, else made).
pub fn take(op: i32, key: &str, make: &dyn Fn() -> Owned) -> Option<Element> {
    with_tk(|t| {
        let indent = t.indent;
        let same_line = t.same_line;
        let f = t.stack.last_mut().expect("frame");
        let mut in_line = false;
        let e;
        let made;
        if f.lines && !f.horizontal {
            if !same_line || f.line.is_none() {
                if let Some(l) = f.line {
                    trim_from(l, f.line_next);
                }
                let indent_key: std::borrow::Cow<'static, str> = if indent == 0.0 {
                    std::borrow::Cow::Borrowed("0")
                } else {
                    std::borrow::Cow::Owned(format!("{}", indent as f64))
                };
                let (l, _) = slot(f.parent, &mut f.next, -100, &indent_key, &|| {
                    let l = VisualElement::new();
                    l.add_class("imtk-line");
                    if indent > 0.0 {
                        l.set_style("margin-left", &form::px(indent));
                    }
                    l.upcast()
                });
                f.line = Some(l);
                f.line_next = 0;
            }
            in_line = f.line_next > 0;
            let line = f.line.expect("line");
            (e, made) = slot(line, &mut f.line_next, op, key, make);
        } else {
            (e, made) = slot(f.parent, &mut f.next, op, key, make);
        }
        let (lines, horizontal) = (f.lines, f.horizontal);
        t.same_line = false;
        if made {
            let label = e.label_element();
            let labelled = label.is_some() && !e.has_class("sg-nolabel") && !e.label().is_empty();
            if t.next_width >= 0.0 && labelled {
                // The item width is the input's: the label keeps its own width.
                if let Some(input) = e.input_element() {
                    input.set_style("width", &form::px(t.next_width));
                    input.set_style("flex-grow", "0");
                }
                e.add_class("imtk-inline");
                e.set_style("flex-grow", "0");
            } else if t.next_width >= 0.0 {
                e.set_style("width", &form::px(t.next_width));
                e.set_style("flex-grow", "0");
                e.set_style("flex-shrink", "0");
            } else if t.next_width == -1.0 {
                e.set_style("flex-grow", "1");
            }
            if in_line {
                e.add_class("imtk-inline");
            }
            if t.indent != 0.0 && !lines && !horizontal {
                e.set_style("margin-left", &form::px(t.indent));
            }
        }
        if e.enabled_self() != (t.disabled == 0) {
            e.set_enabled(t.disabled == 0);
        }
        t.next_width = -2.0;
        t.last = Some(e);
        e
    })
}

fn take_as<T: uitk::Kind>(op: i32, key: &str, make: &dyn Fn() -> Owned) -> Option<Handle<T>> {
    take(op, key, make).and_then(|e| e.downcast::<T>())
}

/// A user edit since the last pass (cleared when reported).
pub fn changed(e: Element) -> bool {
    if e.user_value("changed").and_then(|v| v.as_bool()) != Some(true) {
        return false;
    }
    e.set_user_value("changed", false);
    true
}

/// Records Change events of the element.
pub fn watch(e: Element) {
    if e.user_value("watched").and_then(|v| v.as_bool()) == Some(true) {
        return;
    }
    e.set_user_value("watched", true);
    e.register_callback(EventType::Change, move |ev| {
        if ev.target == Some(e) {
            e.set_user_value("changed", true);
        }
    });
}

fn labelled(e: Element, label: &str) {
    if label.is_empty() {
        e.add_class("sg-nolabel");
    } else {
        e.set_label(label);
    }
}

/// One GuiOp of the GUILayout backend: `inp` are the call's numbers, `out` receives the results; the return value
/// is the op's result (1: changed / clicked / open).
pub fn call(op_code: i32, label: &str, label_right: bool, text: Option<&str>, inp: &[f32], out: &mut [f32]) -> i32 {
    if !active_pass() {
        return 0;
    }
    let input = |i: usize, d: f32| inp.get(i).copied().unwrap_or(d);
    let mut result = 0;
    let label_s = label.to_string();
    match op_code {
        op::LABEL | op::BOLD_LABEL => {
            let cls = if op_code == op::LABEL { "sg-label" } else { "sg-bold" };
            if let Some(l) = take(op_code, "", &|| Label::new("").upcast()) {
                l.add_class(cls);
                if l.text() != label {
                    l.set_text(label);
                }
            }
        }
        op::LABEL_FIELD => {
            let ls = label_s.clone();
            if let Some(row) = take(op_code, label, &move || {
                let r = VisualElement::new();
                r.add_class("sg-info");
                r.add(Label::new(&ls)).add_class("sg-info__label");
                r.add(Label::new("")).add_class("sg-info__value");
                r.upcast()
            }) {
                let v = row.child_at(1);
                let s = text.unwrap_or("");
                if v.text() != s {
                    v.set_text(s);
                }
            }
        }
        op::BUTTON => {
            let ls = label_s.clone();
            if let Some(b) = take(op_code, label, &move || {
                let b = Button::new(&ls);
                let raw = b.el();
                b.set_clicked(move || raw.set_user_value("changed", true));
                b.upcast()
            }) {
                result = changed(b) as i32;
            }
        }
        op::TOGGLE => {
            let key = format!("{label}{}", if label_right { "\u{2}" } else { "" });
            let ls = label_s.clone();
            if let Some(t) = take_as::<Toggle>(op_code, &key, &move || {
                let x = Toggle::new("");
                if label_right {
                    x.add_class("unity-toggle--no-label");
                    x.set_text(&ls);
                } else {
                    labelled(x.el(), &ls);
                }
                x.upcast()
            }) {
                watch(t.el());
                let want = input(0, 0.0) != 0.0;
                if changed(t.el()) {
                    result = 1;
                } else if !form::editing(t.el()) && t.value() != want {
                    t.set_value(want, false);
                }
                if let Some(o) = out.get_mut(0) {
                    *o = if t.value() { 1.0 } else { 0.0 };
                }
            }
        }
        op::FLOAT_FIELD | op::INT_FIELD => {
            let integer = op_code == op::INT_FIELD;
            let ls = label_s.clone();
            if let Some(f) = take_as::<NumericField>(op_code, label, &move || {
                let x = NumericField::new(integer, "");
                labelled(x.el(), &ls);
                x.upcast()
            }) {
                watch(f.el());
                if changed(f.el()) {
                    result = 1;
                } else if !form::editing(f.el()) && f.value() != input(0, 0.0) as f64 {
                    f.set_value(input(0, 0.0) as f64, false);
                }
                if let Some(o) = out.get_mut(0) {
                    *o = f.value() as f32;
                }
            }
        }
        op::SLIDER | op::INT_SLIDER => {
            let integer = op_code == op::INT_SLIDER;
            let ls = label_s.clone();
            if let Some(s) = take_as::<Slider>(op_code, label, &move || {
                let x = if integer { Slider::new_int("", 0.0, 1.0) } else { Slider::new("", 0.0, 1.0) };
                labelled(x.el(), &ls);
                x.show_input_field(true);
                x.upcast()
            }) {
                let (lo, hi) = (input(1, 0.0), input(2, 1.0));
                if s.low_value() != lo || s.high_value() != hi {
                    s.set_range(lo, hi);
                }
                watch(s.el());
                if changed(s.el()) {
                    result = 1;
                } else if !form::editing(s.el()) && s.value() != input(0, 0.0) {
                    s.set_value(input(0, 0.0), false);
                }
                if let Some(o) = out.get_mut(0) {
                    *o = s.value();
                }
            }
        }
        op::TEXT_FIELD | op::TEXT_AREA => {
            let area = op_code == op::TEXT_AREA;
            let lines = if area { (input(0, 4.0) as i32).max(2) } else { 0 };
            let ls = label_s.clone();
            if let Some(f) = take_as::<TextField>(op_code, label, &move || {
                let x = TextField::new("");
                labelled(x.el(), &ls);
                if area {
                    x.set_multiline(true);
                    x.input().set_style("height", &format!("{}px", lines * 16 + 6));
                }
                x.upcast()
            }) {
                watch(f.el());
                let cur = text.unwrap_or("");
                if changed(f.el()) {
                    result = 1;
                    set_last_text(f.value());
                } else if !form::editing(f.el()) && f.value() != cur {
                    f.set_value(cur, false);
                }
            }
        }
        op::VECTOR => {
            let n = inp.len().clamp(2, 4);
            let ls = label_s.clone();
            if let Some(f) = take(op_code, &format!("{label}{n}"), &move || {
                let x = VectorField::new(n);
                labelled(x.el(), &ls);
                x.upcast()
            }) {
                watch(f);
                if changed(f) {
                    result = 1;
                } else if !form::editing(f) {
                    let a = Json::Array((0..n).map(|i| Json::from(input(i, 0.0) as f64)).collect());
                    if a != f.get_value_json() {
                        f.set_value_json(&a, false);
                    }
                }
                let a = f.get_value_json();
                for (i, o) in out.iter_mut().enumerate().take(n) {
                    if let Some(v) = a.get(i).and_then(|v| v.as_f64()) {
                        *o = v as f32;
                    }
                }
            }
        }
        op::COLOR => {
            let ls = label_s.clone();
            if let Some(f) = take_as::<ColorField>(op_code, label, &move || {
                let x = ColorField::new("");
                labelled(x.el(), &ls);
                x.upcast()
            }) {
                watch(f.el());
                let c = Color::rgba(input(0, 1.0), input(1, 1.0), input(2, 1.0), input(3, 1.0));
                if changed(f.el()) {
                    result = 1;
                } else if !form::editing(f.el()) {
                    let v = f.value();
                    if v.r != c.r || v.g != c.g || v.b != c.b || v.a != c.a {
                        f.set_value(c, false);
                    }
                }
                let v = f.value();
                for (o, x) in out.iter_mut().zip([v.r, v.g, v.b, v.a]) {
                    *o = x;
                }
            }
        }
        op::FOLDOUT => {
            let ls = label_s.clone();
            if let Some(f) = take_as::<Foldout>(op_code, label, &move || {
                let x = Foldout::new(&ls);
                x.add_class("sg-foldout");
                x.upcast()
            }) {
                watch(f.el());
                let mut open = input(0, 0.0) != 0.0;
                if changed(f.el()) {
                    open = f.value();
                } else if f.value() != open {
                    f.set_value(open, false);
                }
                result = open as i32;
            }
        }
        op::HELP_BOX => {
            if let Some(h) = take_as::<HelpBox>(op_code, "", &|| HelpBox::create().upcast()) {
                let ty = match (input(0, 0.0) as i32).clamp(0, 3) {
                    1 => HelpBoxType::Info,
                    2 => HelpBoxType::Warning,
                    3 => HelpBoxType::Error,
                    _ => HelpBoxType::None,
                };
                if h.help_type() != ty {
                    h.set_type(ty);
                }
                let s = text.unwrap_or("");
                if h.label_handle().text() != s {
                    h.set_text(s);
                }
            }
        }
        op::POPUP => {
            let items = split_lines(text.unwrap_or(""));
            let ls = label_s.clone();
            if let Some(d) = take_as::<DropdownField>(op_code, label, &move || {
                let x = DropdownField::new("", Vec::new(), -1);
                labelled(x.el(), &ls);
                x.upcast()
            }) {
                if d.choices() != items {
                    d.set_choices(items);
                    d.set_index(-1, false);
                }
                watch(d.el());
                let mut sel = input(0, 0.0) as i32;
                if changed(d.el()) {
                    result = (d.index() != sel) as i32;
                    sel = d.index();
                } else if !form::editing(d.el()) && d.index() != sel {
                    d.set_index(sel, false);
                }
                if let Some(o) = out.get_mut(0) {
                    *o = sel as f32;
                }
            }
        }
        op::TOOLBAR => {
            let items = split_lines(text.unwrap_or(""));
            let key: String = items.iter().map(|s| format!("{s}\n")).collect();
            let its = items.clone();
            if let Some(row) = take(op_code, &key, &move || {
                let r = VisualElement::new();
                r.add_class("sg-toolbar");
                let raw = r.el();
                for (i, s) in its.iter().enumerate() {
                    r.add(Button::with_click(s, move || {
                        raw.set_user_value("changed", true);
                        raw.set_user_value("pick", i as i32);
                    }));
                }
                r.upcast()
            }) {
                let mut sel = input(0, 0.0) as i32;
                if changed(row) {
                    let pick = row.user_value("pick").and_then(|v| v.as_i64()).map_or(sel, |v| v as i32);
                    if pick != sel {
                        sel = pick;
                        result = 1;
                    }
                }
                for (i, c) in row.children().into_iter().enumerate() {
                    c.enable_class("sg-toolbar__on", i as i32 == sel);
                }
                if let Some(o) = out.get_mut(0) {
                    *o = sel as f32;
                }
            }
        }
        op::SPACE => {
            let px = input(0, 6.0);
            let h = with_tk(|t| t.stack.last().is_some_and(|f| f.horizontal)).unwrap_or(false);
            take(op_code, &format!("{}", px as f64), &move || {
                let s = VisualElement::new();
                s.set_inline_style(&format!(
                    "{}: {}; flex-shrink: 0",
                    if h { "width" } else { "height" },
                    form::px(px)
                ));
                s.upcast()
            });
        }
        op::SEPARATOR => {
            take(op_code, "", &|| {
                let s = VisualElement::new();
                s.add_class("sg-separator");
                s.upcast()
            });
        }
        op::BEGIN_HORIZONTAL | op::BEGIN_VERTICAL => {
            let h = op_code == op::BEGIN_HORIZONTAL;
            if let Some(b) = take(op_code, "", &move || {
                let b = VisualElement::new();
                b.add_class(if h { "sg-row" } else { "sg-col" });
                b.upcast()
            }) {
                push(b.content_container(), false, h);
            }
        }
        op::END_HORIZONTAL | op::END_VERTICAL => {
            let want = op_code == op::END_HORIZONTAL;
            let ok =
                with_tk(|t| t.stack.len() > 1 && t.stack.last().is_some_and(|f| f.horizontal == want)).unwrap_or(false);
            if ok {
                pop();
            }
        }
        op::BEGIN_SCROLL => {
            let h = input(2, 0.0);
            let start = Vec2::new(input(0, 0.0), input(1, 0.0));
            if let Some(sv) = take_as::<ScrollView>(op_code, &format!("{}", h as f64), &move || {
                let s = ScrollView::new(ScrollMode::VerticalAndHorizontal);
                s.add_class("sg-scroll");
                if h > 0.0 {
                    s.set_style("height", &form::px(h));
                } else {
                    s.set_style("flex-grow", "1");
                }
                s.upcast()
            }) {
                if sv.el().user_value("placed").and_then(|v| v.as_bool()) != Some(true) {
                    sv.el().set_user_value("placed", true);
                    sv.set_scroll_offset(start);
                }
                let o = sv.scroll_offset();
                if out.len() >= 2 {
                    out[0] = o.x;
                    out[1] = o.y;
                }
                push(sv.el().content_container(), false, false);
            }
            return 1;
        }
        op::END_SCROLL => pop(),
        op::BEGIN_DISABLED => {
            with_tk(|t| t.disabled += 1);
            return 1;
        }
        op::END_DISABLED => {
            with_tk(|t| t.disabled = (t.disabled - 1).max(0));
            return 1;
        }
        op::INDENT => {
            with_tk(|t| t.indent = (t.indent + input(0, 0.0) * 15.0).max(0.0));
        }
        op::NEXT_WIDTH => {
            with_tk(|t| t.next_width = if input(0, 0.0) < 0.0 { -2.0 } else { input(0, 0.0) });
        }
        op::WINDOW_INFO => {
            if out.len() >= 4
                && let Some((r, focused, hovered)) = with_tk(|t| (t.root.layout(), t.focused, t.hovered))
            {
                out[0] = r.w;
                out[1] = r.h;
                out[2] = if focused { 1.0 } else { 0.0 };
                out[3] = if hovered { 1.0 } else { 0.0 };
            }
        }
        op::PROGRESS_BAR => {
            if let Some(p) = take_as::<ProgressBar>(op_code, "", &|| {
                let x = ProgressBar::new();
                x.kind().low_value.set(0.0);
                x.kind().high_value.set(1.0);
                x.upcast()
            }) {
                p.set_value(input(0, 0.0).clamp(0.0, 1.0));
                let t = text.unwrap_or("");
                if p.title().text() != t {
                    p.set_title(t);
                }
            }
        }
        op::OBJECT_FIELD => {
            // A GameObject (or an object with the requested component) of the open scene; hierarchy rows can be
            // dropped on it.
            let ty = text.unwrap_or("GameObject").to_string();
            let ls = label_s.clone();
            let ty2 = ty.clone();
            if let Some(of) = take_as::<ObjectField>(op_code, &format!("{label}|{ty}"), &move || {
                let x = ObjectField::new("");
                labelled(x.el(), &ls);
                let h = x.handle();
                let t = ty2.clone();
                h.set_describe(move |v| {
                    let Some(id) = v.as_u64() else { return String::new() };
                    scene_object_name(id as ObjectId).map(|n| format!("{n} ({t})")).unwrap_or_default()
                });
                let t = ty2.clone();
                h.set_choices(move || {
                    scene_objects_matching(&t).into_iter().map(|(id, n)| (n, Json::from(id))).collect()
                });
                let t = ty2.clone();
                h.set_accept_drop(move |p| {
                    if p.get("type").and_then(|v| v.as_str()) != Some("gameObject") {
                        return Json::Null;
                    }
                    let id = p.get("id").and_then(|v| v.as_u64()).unwrap_or(0) as ObjectId;
                    if scene_objects_matching(&t).iter().any(|(i, _)| *i == id) { Json::from(id) } else { Json::Null }
                });
                x.upcast()
            }) {
                watch(of.el());
                let cur = input(0, 0.0) as ObjectId;
                let mut picked = cur;
                let v = of.el().get_value_json();
                let vid = v.as_u64().unwrap_or(0) as ObjectId;
                if changed(of.el()) {
                    picked = vid;
                } else if vid != cur {
                    of.el().set_value_json(&if cur != 0 { Json::from(cur) } else { Json::Null }, false);
                } else {
                    of.refresh();
                }
                result = (picked != cur) as i32;
                if let Some(o) = out.get_mut(0) {
                    *o = picked as f32;
                }
            }
        }
        _ => {}
    }
    result
}

pub(crate) fn scene_object_name(id: ObjectId) -> Option<String> {
    let e = zengine_engine::Engine::current()?;
    let s = e.scene().try_borrow().ok()?;
    s.get(id).map(|g| g.name.clone())
}

/// Objects of the open scene that have a component (or script class, by full or short name) `ty` ("GameObject":
/// all).
pub fn scene_objects_matching(ty: &str) -> Vec<(ObjectId, String)> {
    let Some(e) = zengine_engine::Engine::current() else { return Vec::new() };
    let Ok(s) = e.scene().try_borrow() else { return Vec::new() };
    let mut out = Vec::new();
    for &id in s.objects() {
        let Some(go) = s.get(id) else { continue };
        let ok = ty == "GameObject"
            || go.components().iter().any(|&c| {
                let Some(entry) = s.component(c) else { return false };
                if entry.data.type_name() == ty {
                    return true;
                }
                if let Some(sc) = entry.data.downcast_ref::<zengine_scene::components::ScriptComponent>() {
                    let st = &sc.script_type;
                    return st == ty || st.rsplit('.').next() == Some(ty);
                }
                false
            });
        if ok {
            out.push((id, go.name.clone()));
        }
    }
    out
}

// ============================================================================ ui:: (immediate-mode calls)

/// The immediate-mode calls of the editor's inspectors (Dear ImGui-shaped). Labels may carry a "##id" suffix that
/// is not shown.
pub mod ui {
    use std::cell::RefCell;
    use std::collections::HashMap;
    use std::rc::Rc;
    use std::sync::Arc;

    use zengine_assets::Texture;
    use zengine_core::Json;
    use zengine_math::{Color, Vec2, Vec4};
    use zengine_ui::FontLibrary;
    use zengine_ui::uitk::{
        self, Button, ColorField, Element, EventType, Foldout, Label, MenuItem, Owned, Painter, Rect, ScrollMode,
        ScrollView, TextAnchor, TextField, TextLayout, VisualElement,
    };

    use super::{op, take, take_as, with_tk};
    use crate::form::{self, ObjectField, ObjectFieldExt};
    use crate::gui;
    use crate::host::ImmediateGui;

    /// Flags.
    pub const DEFAULT_OPEN: i32 = 1;
    pub const NO_TREE_PUSH: i32 = 2;

    // Item kinds of the ui:: calls (GuiOp values are used where the GUILayout backend builds the element).
    const K_TEXT: i32 = 1000;
    const K_BUTTON: i32 = 1001;
    const K_SELECTABLE: i32 = 1002;
    const K_SWATCH: i32 = 1004;
    const K_HEADER: i32 = 1005;
    const K_TREE: i32 = 1006;
    const K_TABS: i32 = 1007;
    const K_TABLE: i32 = 1008;
    const K_ROW: i32 = 1009;
    const K_CELL: i32 = 1010;
    const K_GROUP: i32 = 1011;
    const K_SPACER: i32 = 1012;
    const K_COMBO: i32 = 1013;
    const K_DRAW: i32 = 1015;
    const K_OBJECT: i32 = 1016;
    const K_MASK: i32 = 1017;
    const K_CODE: i32 = 1018;
    const K_CONTAINER: i32 = 1019;
    const K_DRAG_BAR: i32 = 1020;
    const K_MENU_BUTTON: i32 = 1021;

    thread_local! {
        /// Menus of combos and masks, by element handle.
        static COMBO_MENUS: RefCell<HashMap<u32, Vec<MenuItem>>> = RefCell::new(HashMap::new());
        /// Draw functions of `draw` items, by element handle.
        static DRAW_FNS: RefCell<HashMap<u32, Rc<dyn Fn(&mut dyn Drawing)>>> = RefCell::new(HashMap::new());
        static PRUNE: std::cell::Cell<i32> = const { std::cell::Cell::new(0) };
    }

    fn display(label: &str) -> String {
        crate::menu::display_text(label)
    }

    fn prune() {
        let n = PRUNE.with(|c| {
            c.set(c.get() + 1);
            c.get()
        });
        if n % 300 != 0 {
            return;
        }
        COMBO_MENUS.with(|m| m.borrow_mut().retain(|h, _| Element::from_handle(*h).is_some()));
        DRAW_FNS.with(|m| m.borrow_mut().retain(|h, _| Element::from_handle(*h).is_some()));
    }

    fn col(c: gui::Col32) -> Color {
        gui::to_color(c)
    }

    /// Inside a ui:: pass.
    pub fn active() -> bool {
        with_tk(|t| t.imgui).unwrap_or(false)
    }
    fn recording() -> bool {
        with_tk(|t| !t.combos.is_empty()).unwrap_or(false)
    }
    fn last() -> Option<Element> {
        with_tk(|t| t.last).flatten()
    }

    /// Runs `gui` (ui:: calls) as a toolkit pass building into `into`.
    pub fn pass(into: Element, gui: impl FnOnce()) {
        super::begin(into, true);
        gui();
        while with_tk(|t| !t.tables.is_empty()).unwrap_or(false) {
            end_table();
        }
        super::end();
        prune();
    }

    /// An ImmediateGui element whose content is `gui` (ui:: calls), rebuilt every frame by its host.
    pub fn add_immediate(parent: Element, gui: impl Fn() + 'static) -> Element {
        let gui = Rc::new(gui);
        let e = parent.add(ImmediateGui::new(Some(Rc::new(move |me: Element| {
            let g = gui.clone();
            pass(me, move || g());
        }))));
        e.set_style("flex-shrink", "0");
        e.el()
    }

    fn text_item(text: &str, cls: &str, color: Option<Vec4>) {
        let c = cls.to_string();
        let Some(l) = take(K_TEXT, cls, &move || {
            let x = Label::new("");
            x.add_class("sg-label");
            form::add_classes(x.el(), &c);
            x.upcast()
        }) else {
            return;
        };
        if l.text() != text {
            l.set_text(text);
        }
        if let Some(c) = color {
            l.set_style(
                "color",
                &format!(
                    "rgba({}, {}, {}, {})",
                    (c.x * 255.0) as i32,
                    (c.y * 255.0) as i32,
                    (c.z * 255.0) as i32,
                    c.w as f64
                ),
            );
        }
    }

    /// A menu item recorded inside a combo.
    fn record_item(text: &str, checked: bool, enabled: bool, separator: bool) {
        with_tk(|t| {
            let c = t.combos.last_mut().expect("combo");
            let el = c.el;
            let index = c.index;
            let action: Option<Rc<dyn Fn()>> = (!separator && enabled).then(|| {
                Rc::new(move || {
                    el.set_user_value("pick", index);
                    el.set_user_value("changed", true);
                }) as Rc<dyn Fn()>
            });
            c.items.push(MenuItem {
                text: text.to_string(),
                checked,
                enabled,
                separator,
                action,
                ..Default::default()
            });
        });
    }

    // ---------------------------------------------------------------- text

    pub fn text(s: &str) {
        if !active() {
            return;
        }
        if recording() {
            record_item(s, false, false, false);
            return;
        }
        text_item(s, "", None);
    }
    pub fn text_disabled(s: &str) {
        if !active() {
            return;
        }
        if recording() {
            record_item(s, false, false, false);
            return;
        }
        text_item(s, "imtk-dim", None);
    }
    pub fn text_colored(c: Vec4, s: &str) {
        if !active() {
            return;
        }
        if recording() {
            record_item(s, false, false, false);
            return;
        }
        text_item(s, "colored", Some(c));
    }
    pub fn text_wrapped(s: &str) {
        if active() {
            text_item(s, "imtk-wrap", None);
        }
    }
    pub fn bullet_text(s: &str) {
        if active() {
            text_item(&format!("\u{2022} {s}"), "", None);
        }
    }
    pub fn separator_text(label: &str) {
        if active() {
            text_item(&display(label), "sg-bold", None);
        }
    }
    pub fn separator() {
        if !active() {
            return;
        }
        if recording() {
            record_item("", false, true, true);
            return;
        }
        take(K_SPACER, "sep", &|| {
            let s = VisualElement::new();
            s.add_class("sg-separator");
            s.upcast()
        });
    }
    pub fn spacing() {
        if active() {
            dummy(Vec2::new(0.0, 4.0));
        }
    }
    pub fn new_line() {
        if active() {
            with_tk(|t| t.same_line = false);
            dummy(Vec2::new(0.0, 6.0));
        }
    }
    /// The next item goes on the same line.
    pub fn same_line() {
        if active() {
            with_tk(|t| t.same_line = true);
        }
    }
    pub fn indent(w: f32) {
        if active() {
            with_tk(|t| t.indent += if w > 0.0 { w } else { 16.0 });
        }
    }
    pub fn unindent(w: f32) {
        if active() {
            with_tk(|t| t.indent = (t.indent - if w > 0.0 { w } else { 16.0 }).max(0.0));
        }
    }
    pub fn dummy(size: Vec2) {
        if !active() {
            return;
        }
        take(K_SPACER, &format!("{}x{}", size.x as f64, size.y as f64), &move || {
            let e = VisualElement::new();
            e.set_style("width", &form::px(size.x));
            e.set_style("height", &form::px(size.y));
            e.set_style("flex-shrink", "0");
            e.upcast()
        });
    }

    // ---------------------------------------------------------------- buttons and choices

    fn set_size(e: Element, size: Vec2) {
        if size.x > 0.0 {
            e.set_style("width", &form::px(size.x));
            e.set_style("flex-grow", "0");
        } else if size.x < 0.0 {
            e.set_style("flex-grow", "1");
        }
        if size.y > 0.0 {
            e.set_style("height", &form::px(size.y));
        }
    }

    pub fn button(label: &str) -> bool {
        button_sized(label, Vec2::default())
    }
    pub fn button_sized(label: &str, size: Vec2) -> bool {
        if !active() {
            return false;
        }
        let d = display(label);
        let Some(b) = take(K_BUTTON, label, &move || {
            let x = Button::new(&d);
            let raw = x.el();
            x.set_clicked(move || raw.set_user_value("changed", true));
            x.upcast()
        }) else {
            return false;
        };
        set_size(b, size);
        super::changed(b)
    }
    pub fn small_button(label: &str) -> bool {
        if !active() {
            return false;
        }
        let r = button(label);
        if let Some(l) = last() {
            l.add_class("imtk-small");
        }
        r
    }

    pub fn checkbox(label: &str, v: &mut bool) -> bool {
        if !active() {
            return false;
        }
        if recording() {
            let hit = with_tk(|t| {
                let c = t.combos.last().expect("combo");
                c.index == c.pick
            })
            .unwrap_or(false);
            record_item(&display(label), *v, true, false);
            with_tk(|t| t.combos.last_mut().expect("combo").index += 1);
            if hit {
                *v = !*v;
                return true;
            }
            return false;
        }
        let mut out = [0.0];
        let r = super::call(op::TOGGLE, &display(label), false, None, &[if *v { 1.0 } else { 0.0 }], &mut out);
        if r != 0 {
            *v = out[0] != 0.0;
        }
        r != 0
    }
    /// A checkbox with its text on the right.
    pub fn checkbox_right(label: &str, v: &mut bool) -> bool {
        if !active() || recording() {
            return checkbox(label, v);
        }
        let mut out = [0.0];
        let r = super::call(op::TOGGLE, &display(label), true, None, &[if *v { 1.0 } else { 0.0 }], &mut out);
        if r != 0 {
            *v = out[0] != 0.0;
        }
        r != 0
    }

    pub fn combo(label: &str, current: &mut i32, items: &[&str]) -> bool {
        if !active() {
            return false;
        }
        let text = items.join("\n");
        let mut out = [*current as f32];
        let r = super::call(op::POPUP, &display(label), false, Some(&text), &[*current as f32], &mut out);
        if r != 0 {
            *current = out[0] as i32;
        }
        r != 0
    }

    /// A field-looking button that opens a menu (combos, masks).
    fn menu_field(kind: i32, key: &str, label: &str, text: &str) -> Option<Element> {
        let label = label.to_string();
        let f = take(kind, key, &move || {
            let x = VisualElement::new();
            x.add_class("unity-base-field");
            x.add_class("imtk-combo");
            x.set_inline_style("flex-direction: row; align-items: center");
            if !label.is_empty() {
                x.add(Label::new(&label)).add_class("unity-base-field__label");
            }
            let b = x.add(VisualElement::new());
            b.add_class("imtk-combo__button");
            b.set_name("button");
            b.add(Label::new("")).add_class("imtk-combo__text");
            let arrow = b.add(VisualElement::new());
            arrow.add_class("imtk-combo__arrow");
            arrow.set_generate_visual_content(|p: &mut Painter, r: Rect| {
                p.begin_path();
                p.move_to(Vec2::new(r.w * 0.15, r.h * 0.3));
                p.line_to(Vec2::new(r.w * 0.85, r.h * 0.3));
                p.line_to(Vec2::new(r.w * 0.5, r.h * 0.75));
                p.close_path();
                p.fill(Color::rgba(0.75, 0.75, 0.8, 1.0));
            });
            x.upcast()
        })?;
        let button = f.child_at(f.child_count() - 1);
        let t = button.child_at(0);
        if t.text() != text {
            t.set_text(text);
        }
        if f.user_value("menuHooked").and_then(|v| v.as_bool()) != Some(true) {
            f.set_user_value("menuHooked", true);
            let h = f.handle();
            button.register_callback(EventType::PointerDown, move |e| {
                if e.button != 0 {
                    return;
                }
                let Some(panel) = button.panel() else { return };
                let items = COMBO_MENUS.with(|m| m.borrow().get(&h).cloned()).unwrap_or_default();
                if items.is_empty() {
                    return;
                }
                let wb = button.world_bound();
                uitk::show_menu(&panel, Vec2::new(wb.x, wb.bottom() + 1.0), items, wb.w);
                e.stop_propagation();
            });
        }
        Some(f)
    }

    /// A combo whose body (selectable / checkbox / text calls) is recorded as its menu and runs the picked item.
    pub fn begin_combo(label: &str, preview: &str) -> bool {
        if !active() {
            return false;
        }
        let Some(f) = menu_field(K_COMBO, label, &display(label), preview) else { return false };
        let pick =
            if super::changed(f) { f.user_value("pick").and_then(|v| v.as_i64()).map_or(-1, |v| v as i32) } else { -1 };
        with_tk(|t| t.combos.push(super::ComboState { el: f, items: Vec::new(), pick, index: 0 }));
        true
    }
    pub fn end_combo() {
        if !active() {
            return;
        }
        let c = with_tk(|t| t.combos.pop()).flatten();
        let Some(mut c) = c else { return };
        while c.items.last().is_some_and(|i| i.separator) {
            c.items.pop();
        }
        COMBO_MENUS.with(|m| m.borrow_mut().insert(c.el.handle(), c.items));
        with_tk(|t| t.last = Some(c.el));
    }

    pub fn selectable(label: &str, selected: bool) -> bool {
        if !active() {
            return false;
        }
        if recording() {
            let hit = with_tk(|t| {
                let c = t.combos.last().expect("combo");
                c.index == c.pick
            })
            .unwrap_or(false);
            record_item(&display(label), selected, true, false);
            with_tk(|t| t.combos.last_mut().expect("combo").index += 1);
            return hit;
        }
        let d = display(label);
        let Some(l) = take(K_SELECTABLE, label, &move || {
            let x = Label::new(&d);
            x.add_class("imtk-selectable");
            let raw = x.el();
            x.register_callback(EventType::PointerDown, move |e| {
                if e.button == 0 {
                    raw.set_user_value("changed", true);
                }
            });
            x.upcast()
        }) else {
            return false;
        };
        l.enable_class("imtk-selectable--on", selected);
        super::changed(l)
    }

    // ---------------------------------------------------------------- numbers and text

    fn numeric(op_code: i32, label: &str, v: &mut [f32], lo: f32, hi: f32) -> bool {
        let mut out = [0.0f32; 4];
        out[..v.len()].copy_from_slice(v);
        let r = if op_code == op::SLIDER || op_code == op::INT_SLIDER {
            super::call(op_code, &display(label), false, None, &[v[0], lo, hi], &mut out)
        } else {
            super::call(op_code, &display(label), false, None, v, &mut out)
        };
        if r == 0 {
            return false;
        }
        let clamp = hi > lo && op_code != op::SLIDER && op_code != op::INT_SLIDER;
        for (i, x) in v.iter_mut().enumerate() {
            *x = if clamp { out[i].clamp(lo, hi) } else { out[i] };
        }
        true
    }

    /// A float field (`min < max`: clamped).
    pub fn drag_float(label: &str, v: &mut f32, min: f32, max: f32) -> bool {
        active() && numeric(op::FLOAT_FIELD, label, std::slice::from_mut(v), min, max)
    }
    pub fn drag_float2(label: &str, v: &mut [f32; 2], min: f32, max: f32) -> bool {
        active() && numeric(op::VECTOR, label, v, min, max)
    }
    pub fn drag_float3(label: &str, v: &mut [f32; 3], min: f32, max: f32) -> bool {
        active() && numeric(op::VECTOR, label, v, min, max)
    }
    pub fn drag_float4(label: &str, v: &mut [f32; 4], min: f32, max: f32) -> bool {
        active() && numeric(op::VECTOR, label, v, min, max)
    }
    pub fn drag_int(label: &str, v: &mut i32, min: i32, max: i32) -> bool {
        if !active() {
            return false;
        }
        let mut f = *v as f32;
        if !numeric(op::INT_FIELD, label, std::slice::from_mut(&mut f), min as f32, max as f32) {
            return false;
        }
        *v = f.round() as i32;
        true
    }
    pub fn slider_float(label: &str, v: &mut f32, min: f32, max: f32) -> bool {
        active() && numeric(op::SLIDER, label, std::slice::from_mut(v), min, max)
    }
    pub fn slider_int(label: &str, v: &mut i32, min: i32, max: i32) -> bool {
        if !active() {
            return false;
        }
        let mut f = *v as f32;
        if !numeric(op::INT_SLIDER, label, std::slice::from_mut(&mut f), min as f32, max as f32) {
            return false;
        }
        *v = f.round() as i32;
        true
    }
    pub fn input_int(label: &str, v: &mut i32) -> bool {
        drag_int(label, v, 0, 0)
    }
    pub fn input_int2(label: &str, v: &mut [i32; 2]) -> bool {
        if !active() {
            return false;
        }
        let mut f = [v[0] as f32, v[1] as f32];
        if !numeric(op::VECTOR, label, &mut f, 0.0, 0.0) {
            return false;
        }
        v[0] = f[0].round() as i32;
        v[1] = f[1].round() as i32;
        true
    }
    pub fn input_float(label: &str, v: &mut f32) -> bool {
        drag_float(label, v, 0.0, 0.0)
    }

    /// A text field (`lines > 0`: a multi-line area).
    pub fn input_text(label: &str, s: &mut String, lines: i32) -> bool {
        if !active() {
            return false;
        }
        let op_code = if lines > 0 { op::TEXT_AREA } else { op::TEXT_FIELD };
        let r = super::call(op_code, &display(label), false, Some(s), &[lines.max(2) as f32], &mut []);
        if r != 0 {
            *s = super::last_text();
        }
        r != 0
    }
    pub fn input_text_with_hint(label: &str, hint: &str, s: &mut String) -> bool {
        if !active() {
            return false;
        }
        let r = input_text(label, s, 0);
        if let Some(f) = last().and_then(|e| e.downcast::<TextField>())
            && *f.input().kind().placeholder.borrow() != hint
        {
            f.input().set_placeholder(hint);
        }
        r
    }
    /// A label column before the next item on the same line (EditorUtil's BeginField).
    pub fn begin_field(label: &str) {
        if !active() {
            return;
        }
        text_item(&display(label), "imtk-field-label", None);
        with_tk(|t| t.same_line = true);
    }

    pub fn color_edit3(label: &str, c: &mut [f32; 3]) -> bool {
        if !active() {
            return false;
        }
        let mut out = [0.0; 4];
        let r = super::call(op::COLOR, &display(label), false, None, &[c[0], c[1], c[2], 1.0], &mut out);
        if let Some(f) = last().and_then(|e| e.downcast::<ColorField>()) {
            f.kind().show_alpha.set(false);
        }
        if r != 0 {
            c.copy_from_slice(&out[..3]);
        }
        r != 0
    }
    pub fn color_edit4(label: &str, c: &mut [f32; 4]) -> bool {
        if !active() {
            return false;
        }
        let mut out = [0.0; 4];
        let r = super::call(op::COLOR, &display(label), false, None, c, &mut out);
        if r != 0 {
            *c = out;
        }
        r != 0
    }
    pub fn color_button(id: &str, c: Vec4, size: Vec2) -> bool {
        if !active() {
            return false;
        }
        let Some(e) = take(K_SWATCH, id, &|| {
            let x = VisualElement::new();
            x.add_class("imtk-swatch");
            let raw = x.el();
            x.register_callback(EventType::PointerDown, move |ev| {
                if ev.button == 0 {
                    raw.set_user_value("changed", true);
                }
            });
            x.upcast()
        }) else {
            return false;
        };
        e.set_style("width", &form::px(if size.x > 0.0 { size.x } else { 16.0 }));
        e.set_style("height", &form::px(if size.y > 0.0 { size.y } else { 16.0 }));
        e.set_style(
            "background-color",
            &format!(
                "rgba({}, {}, {}, {})",
                (c.x * 255.0) as i32,
                (c.y * 255.0) as i32,
                (c.z * 255.0) as i32,
                c.w as f64
            ),
        );
        super::changed(e)
    }

    // ---------------------------------------------------------------- sections

    pub fn collapsing_header(label: &str, fl: i32) -> bool {
        if !active() {
            return false;
        }
        let d = display(label);
        let open0 = fl & DEFAULT_OPEN != 0;
        let Some(f) = take_as::<Foldout>(K_HEADER, label, &move || {
            let x = Foldout::new(&d);
            x.add_class("imtk-header");
            x.set_value(open0, false);
            x.upcast()
        }) else {
            return false;
        };
        with_tk(|t| {
            if let Some(fr) = t.stack.last()
                && fr.lines
                && let Some(l) = fr.line
            {
                l.set_style("flex-grow", "0");
            }
        });
        f.value()
    }
    pub fn tree_node_ex(label: &str, fl: i32) -> bool {
        if !active() {
            return false;
        }
        let d = display(label);
        let open0 = fl & DEFAULT_OPEN != 0;
        let Some(f) = take_as::<Foldout>(K_TREE, label, &move || {
            let x = Foldout::new(&d);
            x.add_class("imtk-tree");
            x.set_value(open0, false);
            x.upcast()
        }) else {
            return false;
        };
        let open = f.value();
        if open && fl & NO_TREE_PUSH == 0 {
            super::push(f.el().content_container(), true, false);
        }
        open
    }
    pub fn tree_node(label: &str) -> bool {
        tree_node_ex(label, 0)
    }
    pub fn tree_pop() {
        if active() {
            super::pop();
        }
    }

    pub fn begin_tab_bar(id: &str) -> bool {
        if !active() {
            return false;
        }
        let Some(e) = take(K_TABS, id, &|| {
            let x = VisualElement::new();
            x.add_class("imtk-tabs");
            x.add(VisualElement::new()).add_class("imtk-tabs__bar");
            x.add(VisualElement::new()).add_class("imtk-tabs__content");
            x.upcast()
        }) else {
            return false;
        };
        let selected = e.user_value("tab").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
        with_tk(|t| {
            t.tabs.push(super::TabState { bar: e.child_at(0), content: e.child_at(1), el: e, index: 0, selected })
        });
        true
    }
    pub fn end_tab_bar() {
        if !active() {
            return;
        }
        let Some(Some(s)) = with_tk(|t| t.tabs.pop()) else { return };
        while s.bar.child_count() > s.index {
            s.bar.child_at(s.bar.child_count() - 1).remove();
        }
        if s.selected >= s.index && s.index > 0 {
            s.el.set_user_value("tab", 0);
        }
    }
    pub fn begin_tab_item(label: &str) -> bool {
        if !active() {
            return false;
        }
        let Some(Some(s)) = with_tk(|t| {
            t.tabs.last_mut().map(|s| {
                let c = *s;
                s.index += 1;
                c
            })
        }) else {
            return false;
        };
        let idx = s.index;
        let d = display(label);
        let b = if idx < s.bar.child_count() {
            let b = s.bar.child_at(idx);
            if b.text() != d {
                b.set_text(&d);
            }
            b
        } else {
            let el = s.el;
            s.bar.add(Button::with_click(&d, move || el.set_user_value("tab", idx as u64))).el()
        };
        b.enable_class("imtk-tab--on", idx == s.selected);
        if idx != s.selected {
            return false;
        }
        super::push(s.content, true, false);
        true
    }
    pub fn end_tab_item() {
        if active() {
            super::pop();
        }
    }

    pub fn begin_table(id: &str, columns: i32) -> bool {
        if !active() {
            return false;
        }
        let Some(e) = take(K_TABLE, &format!("{id}{columns}"), &|| {
            let x = VisualElement::new();
            x.add_class("imtk-table");
            x.upcast()
        }) else {
            return false;
        };
        super::push(e, false, false);
        with_tk(|t| t.tables.push(super::TableState { row: -1, ..Default::default() }));
        true
    }
    pub fn table_setup_column(label: &str) {
        if active() {
            with_tk(|t| {
                if let Some(s) = t.tables.last_mut() {
                    s.headers.push(display(label));
                }
            });
        }
    }
    pub fn table_next_row() {
        if !active() {
            return;
        }
        let Some(Some((in_cell, in_row))) = with_tk(|t| t.tables.last().map(|s| (s.in_cell, s.in_row))) else { return };
        if in_cell {
            super::pop();
        }
        if in_row {
            super::pop();
        }
        let row = with_tk(|t| {
            let s = t.tables.last_mut().expect("table");
            s.in_cell = false;
            s.in_row = false;
            s.row += 1;
            s.row
        })
        .unwrap_or(0);
        let Some(r) = take(K_ROW, "", &|| {
            let x = VisualElement::new();
            x.add_class("imtk-table__row");
            x.upcast()
        }) else {
            return;
        };
        r.enable_class("imtk-table__row--odd", row & 1 != 0);
        super::push(r, false, true);
        with_tk(|t| t.tables.last_mut().expect("table").in_row = true);
    }
    pub fn table_next_column() -> bool {
        if !active() {
            return false;
        }
        let Some(Some((in_cell, in_row))) = with_tk(|t| t.tables.last().map(|s| (s.in_cell, s.in_row))) else {
            return false;
        };
        if in_cell {
            super::pop();
            with_tk(|t| t.tables.last_mut().expect("table").in_cell = false);
        }
        if !in_row {
            table_next_row();
        }
        let Some(c) = take(K_CELL, "", &|| {
            let x = VisualElement::new();
            x.add_class("imtk-cell");
            x.upcast()
        }) else {
            return false;
        };
        super::push(c, true, false);
        with_tk(|t| t.tables.last_mut().expect("table").in_cell = true);
        true
    }
    pub fn table_headers_row() {
        if !active() {
            return;
        }
        let Some(Some(headers)) = with_tk(|t| t.tables.last().map(|s| s.headers.clone())) else { return };
        table_next_row();
        for h in headers {
            table_next_column();
            text_item(&h, "imtk-table__head", None);
        }
    }
    pub fn end_table() {
        if !active() {
            return;
        }
        let Some(Some(s)) = with_tk(|t| t.tables.pop()) else { return };
        if s.in_cell {
            super::pop();
        }
        if s.in_row {
            super::pop();
        }
        super::pop();
    }

    pub fn begin_group() {
        if !active() {
            return;
        }
        if let Some(e) = take(K_GROUP, "", &|| {
            let x = VisualElement::new();
            x.add_class("imtk-group");
            x.upcast()
        }) {
            super::push(e, true, false);
        }
    }
    pub fn end_group() {
        if !active() {
            return;
        }
        let group = with_tk(|t| t.stack.last().map(|f| f.parent)).flatten();
        super::pop();
        with_tk(|t| t.last = group);
    }

    pub fn begin_disabled(disabled: bool) {
        if active() {
            with_tk(|t| {
                t.disabled_stack.push(disabled);
                if disabled {
                    t.disabled += 1;
                }
            });
        }
    }
    pub fn end_disabled() {
        if active() {
            with_tk(|t| {
                if let Some(d) = t.disabled_stack.pop()
                    && d
                {
                    t.disabled -= 1;
                }
            });
        }
    }

    // ---------------------------------------------------------------- items

    /// Width of the next item (< 0: stretch).
    pub fn set_next_item_width(w: f32) {
        if active() {
            with_tk(|t| t.next_width = if w < 0.0 { -1.0 } else { w });
        }
    }
    pub fn is_item_hovered() -> bool {
        active() && last().is_some_and(|e| e.pseudo_states() & uitk::pseudo::HOVER != 0)
    }
    /// Watches clicks of the last item (reported by the next pass).
    pub fn is_item_clicked(button: i32) -> bool {
        if !active() {
            return false;
        }
        let Some(e) = last() else { return false };
        if e.user_value("clickHooked").and_then(|v| v.as_bool()) != Some(true) {
            e.set_user_value("clickHooked", true);
            e.register_callback(EventType::PointerDown, move |ev| {
                if (0..3).contains(&ev.button) {
                    e.set_user_value(&format!("clicked{}", ev.button), true);
                }
            });
        }
        let k = format!("clicked{button}");
        let c = e.user_value(&k).and_then(|v| v.as_bool()) == Some(true);
        if c {
            e.set_user_value(&k, false);
        }
        c
    }
    pub fn set_tooltip(s: &str) {
        if active()
            && let Some(l) = last()
            && l.tooltip() != s
        {
            l.set_tooltip(s);
        }
    }
    pub fn content_region_avail() -> Vec2 {
        if !active() {
            return Vec2::default();
        }
        with_tk(|t| {
            let mut r = t.stack.last().map(|f| f.parent.layout()).unwrap_or_default();
            if r.w <= 0.0 {
                r = t.root.layout();
            }
            Vec2::new((r.w - 8.0).max(40.0), r.h.max(0.0))
        })
        .unwrap_or_default()
    }

    /// A drop on the last item (since the last pass): the payload JSON ({"type": "asset", "path"} / {"type":
    /// "gameObject", "id"} / {"type": "sgProperty", "name"}). Taken once.
    pub fn accept_drop() -> Option<Json> {
        if !active() {
            return None;
        }
        let e = last()?;
        if e.user_value("dropHooked").and_then(|v| v.as_bool()) != Some(true) {
            e.set_user_value("dropHooked", true);
            e.register_callback(EventType::DragPerform, move |ev| {
                e.set_user_value("drop", ev.new_value.clone());
                ev.stop_propagation();
            });
        }
        let d = e.user_value("drop").filter(|d| !d.is_null())?;
        e.with_user_json(|j| {
            if let Some(o) = j.as_object_mut() {
                o.remove("drop");
            }
        });
        Some(d)
    }
    /// [`accept_drop`] as a window-layer payload of `ty` ("ZENGINE_ASSET", "ZENGINE_GO", "SG_PROPERTY").
    pub fn accept_drag_drop_payload(ty: &str) -> Option<gui::Payload> {
        let e = last()?;
        let peek = e.user_value("drop").filter(|d| !d.is_null());
        let t = peek.as_ref().and_then(|d| d.get("type")).and_then(|v| v.as_str()).unwrap_or("").to_string();
        let fits = matches!(
            (ty, t.as_str()),
            ("ZENGINE_ASSET", "asset") | ("ZENGINE_GO", "gameObject") | ("SG_PROPERTY", "sgProperty")
        );
        if peek.is_none() && active() {
            accept_drop();
            return None;
        }
        if !fits {
            return None;
        }
        let d = accept_drop()?;
        Some(match ty {
            "ZENGINE_ASSET" => gui::Payload::asset(d.get("path").and_then(|v| v.as_str()).unwrap_or("")),
            "ZENGINE_GO" => gui::Payload::object(d.get("id").and_then(|v| v.as_u64()).unwrap_or(0) as u32, ""),
            _ => {
                let mut data = d.get("name").and_then(|v| v.as_str()).unwrap_or("").as_bytes().to_vec();
                data.push(0);
                gui::Payload { ty: ty.into(), data, label: String::new() }
            }
        })
    }

    pub fn image(tex: &Arc<Texture>, size: Vec2, uv0: Vec2, uv1: Vec2) {
        if !active() {
            return;
        }
        let tex = tex.clone();
        draw("##image", size, move |d| d.image(&tex, Vec2::default(), size, uv0, uv1, gui::WHITE));
    }

    /// An image that can be dragged (orbiting previews): returns the drag movement of this frame.
    pub fn drag_image(id: &str, tex: &Arc<Texture>, size: Vec2) -> Vec2 {
        if !active() {
            return Vec2::default();
        }
        let tex = tex.clone();
        draw(id, size, move |d| d.image(&tex, Vec2::default(), size, Vec2::default(), Vec2::new(1.0, 1.0), gui::WHITE));
        let Some(e) = last() else { return Vec2::default() };
        if e.user_value("dragHooked").and_then(|v| v.as_bool()) != Some(true) {
            e.set_user_value("dragHooked", true);
            e.set_style("cursor", "move-arrow");
            e.register_callback(EventType::PointerDown, move |ev| {
                let Some(p) = e.panel() else { return };
                if ev.button != 0 {
                    return;
                }
                p.capture_pointer(e);
                e.set_user_value("dragAt", serde_json::json!([ev.position.x, ev.position.y]));
                ev.stop_propagation();
            });
            e.register_callback(EventType::PointerMove, move |ev| {
                let Some(p) = e.panel() else { return };
                if p.pointer_capture() != Some(e) {
                    return;
                }
                let Some(at) = e.user_value("dragAt") else { return };
                let (px, py) = (at[0].as_f64().unwrap_or(0.0) as f32, at[1].as_f64().unwrap_or(0.0) as f32);
                let dx = e.user_value("dx").and_then(|v| v.as_f64()).unwrap_or(0.0) as f32 + ev.position.x - px;
                let dy = e.user_value("dy").and_then(|v| v.as_f64()).unwrap_or(0.0) as f32 + ev.position.y - py;
                e.set_user_value("dx", dx);
                e.set_user_value("dy", dy);
                e.set_user_value("dragAt", serde_json::json!([ev.position.x, ev.position.y]));
            });
            e.register_callback(EventType::PointerUp, move |_| {
                if let Some(p) = e.panel()
                    && p.pointer_capture() == Some(e)
                {
                    p.release_pointer(e);
                }
                e.with_user_json(|j| {
                    if let Some(o) = j.as_object_mut() {
                        o.remove("dragAt");
                    }
                });
            });
        }
        let d = Vec2::new(
            e.user_value("dx").and_then(|v| v.as_f64()).unwrap_or(0.0) as f32,
            e.user_value("dy").and_then(|v| v.as_f64()).unwrap_or(0.0) as f32,
        );
        e.set_user_value("dx", 0.0);
        e.set_user_value("dy", 0.0);
        d
    }

    /// Custom drawing into an item's rectangle (local coordinates) with the toolkit Painter.
    pub trait Drawing {
        fn rect(&mut self, a: Vec2, b: Vec2, col: gui::Col32, rounding: f32, filled: bool, thickness: f32);
        fn line(&mut self, a: Vec2, b: Vec2, col: gui::Col32, thickness: f32);
        fn text(&mut self, p: Vec2, col: gui::Col32, text: &str);
        fn image(&mut self, tex: &Arc<Texture>, a: Vec2, b: Vec2, uv0: Vec2, uv1: Vec2, tint: gui::Col32);
        /// The size of the item.
        fn size(&self) -> Vec2;
        /// The size of `text` in the item's font.
        fn text_size(&self, text: &str) -> Vec2;
    }

    struct PainterDrawing<'a, 'b> {
        p: &'a mut Painter<'b>,
        font: String,
        font_size: f32,
        scale: f32,
        size: Vec2,
    }

    impl Drawing for PainterDrawing<'_, '_> {
        fn rect(&mut self, a: Vec2, b: Vec2, c: gui::Col32, rounding: f32, filled: bool, thickness: f32) {
            let r = Rect::new(a.x.min(b.x), a.y.min(b.y), (b.x - a.x).abs(), (b.y - a.y).abs());
            let radii = [rounding; 4];
            if filled {
                self.p.fill_rect(r, col(c), (rounding > 0.0).then_some(&radii));
                return;
            }
            let cc = col(c);
            self.p.border(r, &[thickness; 4], &[cc; 4], Some(&radii));
        }
        fn line(&mut self, a: Vec2, b: Vec2, c: gui::Col32, thickness: f32) {
            self.p.begin_path();
            self.p.move_to(a);
            self.p.line_to(b);
            self.p.stroke(col(c), thickness);
        }
        fn text(&mut self, at: Vec2, c: gui::Col32, text: &str) {
            let t = uitk::layout_text(
                text,
                &self.font,
                self.font_size,
                self.scale,
                0.0,
                false,
                TextAnchor::UpperLeft,
                0.0,
                0.0,
            );
            self.p.text(&t, at, col(c));
        }
        fn image(&mut self, tex: &Arc<Texture>, a: Vec2, b: Vec2, uv0: Vec2, uv1: Vec2, tint: gui::Col32) {
            self.p.image(
                Rect::new(a.x, a.y, b.x - a.x, b.y - a.y),
                Some(tex),
                Rect::new(uv0.x, uv0.y, uv1.x - uv0.x, uv1.y - uv0.y),
                col(tint),
            );
        }
        fn size(&self) -> Vec2 {
            self.size
        }
        fn text_size(&self, text: &str) -> Vec2 {
            let t =
                uitk::layout_text(text, &self.font, self.font_size, 1.0, 0.0, false, TextAnchor::UpperLeft, 0.0, 0.0);
            Vec2::new(t.width, t.line_height)
        }
    }

    /// Paints a `draw` / `drag_bar` item with its draw function.
    fn paint_drawn(raw: Element, p: &mut Painter, r: Rect) {
        let Some(f) = DRAW_FNS.with(|m| m.borrow().get(&raw.handle()).cloned()) else { return };
        let st = raw.style();
        let scale = raw.panel().map_or(1.0, |p| p.text_scale());
        let mut d = PainterDrawing {
            p,
            font: st.font.clone(),
            font_size: if st.font_size > 0.0 { st.font_size } else { 13.0 },
            scale,
            size: Vec2::new(r.w, r.h),
        };
        f(&mut d);
    }

    /// A custom-drawn item (`draw` paints into its rectangle, local coordinates). True when it was clicked (left).
    pub fn draw(id: &str, size: Vec2, draw: impl Fn(&mut dyn Drawing) + 'static) -> bool {
        if !active() {
            return false;
        }
        let Some(e) = take(K_DRAW, id, &|| {
            let x = VisualElement::new();
            x.add_class("imtk-image");
            let raw = x.el();
            x.set_generate_visual_content(move |p: &mut Painter, r: Rect| paint_drawn(raw, p, r));
            x.register_callback(EventType::PointerDown, move |ev| {
                if ev.button == 0 {
                    raw.set_user_value("changed", true);
                }
            });
            x.upcast()
        }) else {
            return false;
        };
        if size.x > 0.0 {
            e.set_style("width", &form::px(size.x));
        } else {
            e.set_style("flex-grow", "1");
        }
        e.set_style("height", &form::px(size.y.max(1.0)));
        DRAW_FNS.with(|m| m.borrow_mut().insert(e.handle(), Rc::new(draw)));
        e.mark_dirty_repaint();
        super::changed(e)
    }

    /// Read-only source text for [`code_view`]: lines of colored runs drawn in one font, numbered in a gutter.
    pub struct CodeText {
        /// Font reference (`"file:<path>"`, "" for the UI font) and size in logical pixels.
        pub font: String,
        pub font_size: f32,
        pub lines: Vec<Vec<(String, Color)>>,
    }

    /// Glyph layouts of a [`CodeText`] at one UI scale: per line, its runs with their x offsets.
    struct CodeLayout {
        scale: f32,
        generation: u64,
        lines: Vec<Vec<(TextLayout, f32, Color)>>,
        numbers: Vec<TextLayout>,
    }

    const CODE_PAD: f32 = 4.0;
    const CODE_NUMBER: Color = Color::rgba(0.43, 0.46, 0.51, 1.0);
    const CODE_GUTTER: Color = Color::rgba(0.0, 0.0, 0.0, 0.18);

    fn code_layout(code: &CodeText, s: &str, scale: f32) -> TextLayout {
        uitk::layout_text(s, &code.font, code.font_size, scale, 0.0, false, TextAnchor::UpperLeft, 0.0, 0.0)
    }

    fn layout_code(code: &CodeText, scale: f32, generation: u64) -> CodeLayout {
        let mut lines = Vec::with_capacity(code.lines.len());
        for runs in &code.lines {
            let whole: String = runs.iter().map(|r| r.0.as_str()).collect();
            let full = code_layout(code, &whole, scale);
            let mut at = 0;
            let mut out = Vec::with_capacity(runs.len());
            for (text, color) in runs {
                if !text.trim().is_empty() {
                    let x = full.caret_x.get(at).copied().unwrap_or(0.0);
                    out.push((code_layout(code, text, scale), x, *color));
                }
                at += text.len();
            }
            lines.push(out);
        }
        let numbers = (1..=code.lines.len()).map(|n| code_layout(code, &n.to_string(), scale)).collect();
        CodeLayout { scale, generation, lines, numbers }
    }

    fn build_code_view(code: Rc<CodeText>) -> Owned {
        let probe = code_layout(&code, "0", 1.0);
        let line_height = probe.line_height.max(1.0);
        let digits = code.lines.len().max(1).to_string().len() as f32;
        let gutter = digits * probe.width.max(1.0) + 3.0 * CODE_PAD;
        let width = code
            .lines
            .iter()
            .map(|runs| code_layout(&code, &runs.iter().map(|r| r.0.as_str()).collect::<String>(), 1.0).width)
            .fold(0.0, f32::max);
        let height = code.lines.len() as f32 * line_height + 2.0 * CODE_PAD;

        // Long lines scroll sideways; the vertical wheel goes on to the panel around.
        let sv = ScrollView::new(ScrollMode::Horizontal);
        sv.add_class("imtk-code");
        sv.set_style("height", &form::px(height + 12.0));
        let body = VisualElement::new();
        body.set_style("width", &form::px(gutter + width + 4.0 * CODE_PAD));
        body.set_style("height", &form::px(height));
        body.set_style("flex-shrink", "0");
        let raw = body.el();
        let cache: RefCell<Option<CodeLayout>> = RefCell::new(None);
        body.set_generate_visual_content(move |p: &mut Painter, r: Rect| {
            let scale = raw.panel().map_or(1.0, |p| p.text_scale());
            let generation = FontLibrary::generation();
            let mut cache = cache.borrow_mut();
            if cache.as_ref().is_none_or(|c| c.scale != scale || c.generation != generation) {
                *cache = Some(layout_code(&code, scale, generation));
            }
            let Some(c) = cache.as_ref() else { return };
            p.fill_rect(Rect::new(0.0, 0.0, gutter, r.h), CODE_GUTTER, None);
            for (i, runs) in c.lines.iter().enumerate() {
                let y = CODE_PAD + i as f32 * line_height;
                let n = &c.numbers[i];
                p.text(n, Vec2::new(gutter - CODE_PAD - n.width, y), CODE_NUMBER);
                for (t, x, color) in runs {
                    p.text(t, Vec2::new(gutter + CODE_PAD + x, y), *color);
                }
            }
        });
        sv.content().add(body);
        sv.upcast()
    }

    /// A read-only code block: monospaced colored runs with line numbers, scrolling sideways for long lines. `key`
    /// names the text; a new key rebuilds the block (its layout is cached until then).
    pub fn code_view(key: &str, code: Rc<CodeText>) {
        if !active() {
            return;
        }
        take(K_CODE, key, &move || build_code_view(code.clone()));
    }

    /// A layer / flags mask chooser: a button opening a menu of checkable names (bit i: `names[i]`, empty names
    /// skipped).
    pub fn mask_field(label: &str, mask: &mut i32, names: &[String], preview: &str) -> bool {
        if !active() {
            return false;
        }
        let Some(f) = menu_field(K_MASK, label, &display(label), preview) else { return false };
        f.add_class("imtk-mask");
        let mut changed = false;
        if super::changed(f) {
            let m = f.user_value("mask").and_then(|v| v.as_i64()).map_or(*mask, |v| v as i32);
            if m != *mask {
                *mask = m;
                changed = true;
            }
        }
        // The menu: Nothing, Everything, then one checkable entry per named bit.
        let cur = *mask;
        let set = move |m: i32| {
            f.set_user_value("mask", m);
            f.set_user_value("changed", true);
        };
        let mut items = vec![
            MenuItem {
                text: "Nothing".into(),
                checked: cur == 0,
                action: Some(Rc::new(move || set(0))),
                ..Default::default()
            },
            MenuItem {
                text: "Everything".into(),
                checked: cur == -1,
                action: Some(Rc::new(move || set(-1))),
                ..Default::default()
            },
            MenuItem::separator(),
        ];
        for (i, n) in names.iter().enumerate().take(32) {
            if n.is_empty() {
                continue;
            }
            let bit = 1u32 << i;
            let on = (cur as u32 & bit) != 0;
            items.push(MenuItem {
                text: format!("{i}: {n}"),
                checked: on,
                action: Some(Rc::new(move || {
                    set(if on { (cur as u32 & !bit) as i32 } else { (cur as u32 | bit) as i32 })
                })),
                ..Default::default()
            });
        }
        COMBO_MENUS.with(|m| m.borrow_mut().insert(f.handle(), items));
        changed
    }

    /// An object picker (ObjectField in a pass): returns true when `value` changed.
    pub fn object_picker(
        label: &str,
        value: &mut Json,
        choices: impl Fn() -> Vec<(String, Json)> + 'static,
        describe: impl Fn(&Json) -> String + 'static,
        accept_drop: impl Fn(&Json) -> Json + 'static,
    ) -> bool {
        if !active() {
            return false;
        }
        let d = display(label);
        let Some(of) = take_as::<ObjectField>(K_OBJECT, label, &move || {
            let x = ObjectField::new("");
            if d.is_empty() {
                x.add_class("sg-nolabel");
            } else {
                x.set_label(&d);
            }
            x.upcast()
        }) else {
            return false;
        };
        of.set_choices(choices);
        *of.kind().describe.borrow_mut() = Some(Rc::new(describe));
        of.set_accept_drop(accept_drop);
        super::watch(of.el());
        if super::changed(of.el()) {
            *value = of.el().get_value_json();
            return true;
        }
        if of.el().get_value_json() != *value {
            of.el().set_value_json(value, false);
        } else {
            of.refresh();
        }
        false
    }

    /// The last item of the pass (for code that styles it further).
    pub fn last_item() -> Option<Element> {
        last()
    }

    // ---------------------------------------------------------------- containers and composite items

    /// A container for the next items, matched by `key` (so its items survive changes of the items before it): rows
    /// of items when `lines`, else items side by side (`horizontal`) or stacked. `cls`: its classes. Ended with
    /// [`end_container`]; returns the element for styles that change between passes.
    pub fn begin_container(key: &str, cls: &str, lines: bool, horizontal: bool) -> Option<Element> {
        if !active() {
            return None;
        }
        let c = cls.to_string();
        let e = take(K_CONTAINER, &format!("{cls}|{key}"), &move || {
            let x = VisualElement::new();
            x.add_class("imtk-container");
            form::add_classes(x.el(), &c);
            x.upcast()
        })?;
        e.enable_class("imtk-container--row", horizontal);
        super::push(e, lines, horizontal);
        Some(e)
    }
    pub fn end_container() {
        end_group();
    }

    /// A message box (`kind`: 0 none, 1 info, 2 warning, 3 error).
    pub fn help_box(text: &str, kind: i32) {
        if active() {
            super::call(op::HELP_BOX, "", false, Some(text), &[kind as f32], &mut []);
        }
    }

    /// A label with the classes `cls`.
    pub fn text_styled(s: &str, cls: &str) {
        if active() {
            text_item(s, cls, None);
        }
    }

    /// A row of buttons with `selected` highlighted. Returns the clicked index.
    pub fn toolbar(items: &[String], selected: i32) -> Option<i32> {
        if !active() {
            return None;
        }
        let mut out = [selected as f32];
        let r = super::call(op::TOOLBAR, "", false, Some(&items.join("\n")), &[selected as f32], &mut out);
        (r != 0).then_some(out[0] as i32)
    }

    /// A custom-drawn bar that follows the pointer while the left button drags on it: returns the pointer's x as a
    /// fraction of the width (0..1) and whether the press started since the last pass.
    pub fn drag_bar(id: &str, height: f32, draw: impl Fn(&mut dyn Drawing) + 'static) -> Option<(f32, bool)> {
        if !active() {
            return None;
        }
        let e = take(K_DRAG_BAR, id, &|| {
            let x = VisualElement::new();
            x.add_class("imtk-drag-bar");
            let raw = x.el();
            x.set_generate_visual_content(move |p: &mut Painter, r: Rect| paint_drawn(raw, p, r));
            let at = move |pos: Vec2| {
                let w = raw.layout().w.max(1.0);
                raw.set_user_value("frac", (pos.x / w).clamp(0.0, 1.0) as f64);
                raw.set_user_value("changed", true);
            };
            x.register_callback(EventType::PointerDown, move |ev| {
                if ev.button != 0 {
                    return;
                }
                if let Some(p) = raw.panel() {
                    p.capture_pointer(raw);
                }
                raw.set_user_value("drag", true);
                raw.set_user_value("press", true);
                at(ev.local_position);
                ev.stop_propagation();
            });
            x.register_callback(EventType::PointerMove, move |ev| {
                if raw.user_value("drag").and_then(|v| v.as_bool()) == Some(true) {
                    at(ev.local_position);
                }
            });
            x.register_callback(EventType::PointerUp, move |_| {
                raw.set_user_value("drag", false);
                if let Some(p) = raw.panel() {
                    p.release_pointer(raw);
                }
            });
            x.upcast()
        })?;
        e.set_style("height", &form::px(height.max(1.0)));
        DRAW_FNS.with(|m| m.borrow_mut().insert(e.handle(), Rc::new(draw)));
        e.mark_dirty_repaint();
        if !super::changed(e) {
            return None;
        }
        let frac = e.user_value("frac").and_then(|v| v.as_f64()).unwrap_or(0.0) as f32;
        let press = e.user_value("press").and_then(|v| v.as_bool()) == Some(true);
        e.set_user_value("press", false);
        Some((frac, press))
    }

    /// A small button (`text`, or a "more" mark when empty) that opens a menu of `items` ("" = separator). Returns
    /// the picked index.
    pub fn menu_button(id: &str, text: &str, tooltip: &str, items: &[&str]) -> Option<usize> {
        if !active() {
            return None;
        }
        let t = text.to_string();
        let b = take(K_MENU_BUTTON, id, &move || {
            let x = Label::new(&t);
            x.add_class("imtk-menu-button");
            let raw = x.el();
            if t.is_empty() {
                // A vertical "more" mark.
                x.set_generate_visual_content(move |p: &mut Painter, r: Rect| {
                    let c = raw.style().color;
                    for i in -1..=1 {
                        let y = r.h * 0.5 - 1.0 + i as f32 * 4.0;
                        p.fill_rect(Rect::new(r.w * 0.5 - 1.0, y, 2.0, 2.0), c, Some(&[1.0; 4]));
                    }
                });
            }
            x.register_callback(EventType::PointerDown, move |ev| {
                if ev.button != 0 {
                    return;
                }
                let Some(panel) = raw.panel() else { return };
                let items = COMBO_MENUS.with(|m| m.borrow().get(&raw.handle()).cloned()).unwrap_or_default();
                if items.is_empty() {
                    return;
                }
                let wb = raw.world_bound();
                uitk::show_menu(&panel, Vec2::new(wb.x, wb.bottom() + 1.0), items, 120.0);
                ev.stop_propagation();
            });
            x.upcast()
        })?;
        if b.tooltip() != tooltip {
            b.set_tooltip(tooltip);
        }
        let pick =
            if super::changed(b) { b.user_value("pick").and_then(|v| v.as_u64()).map(|v| v as usize) } else { None };
        let menu = items
            .iter()
            .enumerate()
            .map(|(i, s)| {
                if s.is_empty() {
                    return MenuItem::separator();
                }
                MenuItem {
                    text: s.to_string(),
                    action: Some(Rc::new(move || {
                        b.set_user_value("pick", i as u64);
                        b.set_user_value("changed", true);
                    })),
                    ..Default::default()
                }
            })
            .collect();
        COMBO_MENUS.with(|m| m.borrow_mut().insert(b.handle(), menu));
        pick
    }
}
