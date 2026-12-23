//! Building blocks for editor windows made with UI Toolkit (C++ `UITKForm.h` / `.cpp`): a form builder whose fields
//! are bound two-way to editor state, toolbars, sections, rows, blocks rebuilt when their data changes, the object
//! field, the searchable list popup and a window wrapper that owns the hosted panel.
//!
//! # Binding to the editor state
//!
//! C++ forms captured `this` (the EditorApp) in their callbacks. Here a form is generic over its context `C` (the
//! [`crate::EditorApp`] for editor windows, any struct in tests) and never holds it:
//!
//! - getters and per-frame code run in [`Form::sync`], which receives `&mut C` (call it once per frame before the
//!   panel is drawn; [`FormWindow::draw`] does);
//! - user edits and clicks arrive during the panel's event dispatch, where the context is not available: they are
//!   queued as `FnOnce(&mut C)` and run by [`Form::apply`] right after the panel was drawn. Panel code that registers
//!   its own toolkit callbacks queues work the same way through [`Form::queue`].
//!
//! Lenses (`|app| &mut app.field`) replace the C++ `bool&` / `float&` references of the `*_at` methods.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use zengine_core::Json;
use zengine_math::{Color, Vec2};
use zengine_ui::uitk::{
    self, Button, ColorField, DropdownField, Element, Event, EventType, FieldData, Foldout, Handle, HelpBox,
    HelpBoxType, Key, Kind, Label, ListView, NumericField, Owned, PanelInner, ProgressBar, Rect, ScrollMode,
    ScrollView, Slider, StyleSheet, TextField, Toggle, VectorField, VisualElement,
};

use crate::host::{ImmediateGui, UiHost};

const FORM_USS: &str = r#"
.ed-window { flex-grow: 1; }
.ed-scroll { flex-grow: 1; }
.ed-scroll > .unity-scroll-view__viewport > .unity-scroll-view__content-container { padding: 3px 4px 12px 2px; }
.ed-window .unity-base-field__label { width: 42%; min-width: 110px; max-width: 280px; }
.ed-window .unity-composite-field__field > .unity-base-field__label { width: auto; min-width: 12px; max-width: 40px; }
.ed-window .unity-toggle--no-label .unity-toggle__input { flex-grow: 0; }
.ed-section { margin: 1px 0 3px 0; }
.ed-section > .unity-foldout__toggle {
    background-color: var(--bg-header); margin: 0; padding: 0 2px; min-height: 20px; border-top-width: 1px; border-bottom-width: 1px; border-color: var(--line);
}
.ed-section > .unity-foldout__toggle:hover { background-color: var(--bg-raised); }
.ed-section > .unity-foldout__content { margin-left: 8px; padding: 3px 0 2px 0; }
.ed-row { flex-direction: row; align-items: center; flex-shrink: 0; margin: 1px 0; }
.ed-row > .unity-base-field { flex-grow: 1; }
.ed-row > .unity-base-field, .ed-footer > .unity-base-field, .ed-toolbar > .unity-base-field { flex-shrink: 1; min-width: 40px; }
.ed-row > .unity-button, .ed-footer > .unity-button, .ed-toolbar > .unity-button { flex-shrink: 0; }
.ed-row > .unity-button { margin: 1px 2px; }
.ed-toolbar {
    flex-direction: row; align-items: center; padding: 1px 3px; border-bottom-width: 1px; border-color: var(--line);
    flex-shrink: 0; background-color: var(--bg-header); flex-wrap: wrap; min-height: 21px;
}
.ed-toolbar .unity-button { min-height: 18px; margin: 1px 2px; padding: 0 8px; }
.ed-toolbar .unity-base-field { margin: 1px 3px; }
.ed-toolbar .unity-base-field__label { width: auto; min-width: 0; max-width: none; }
.ed-toolbar .unity-toggle__input { flex-grow: 0; }
.ed-tool-toggle { margin: 1px 2px; }
.ed-tool-toggle .unity-toggle__checkmark { width: 0; height: 0; border-width: 0; margin: 0; }
.ed-tool-toggle .unity-toggle__input {
    background-color: var(--button); border-radius: var(--radius); padding: 0 8px; min-height: 18px; border-width: 1px; border-color: var(--line);
}
.ed-tool-toggle .unity-toggle__input:hover { background-color: var(--button-hover); }
.ed-tool-toggle:checked .unity-toggle__input { background-color: var(--button-pressed); }
.ed-tool-toggle .unity-toggle__text { margin: 0; padding: 0; }
.ed-flex { flex-grow: 1; }
.ed-popup { background-color: var(--menu); border-width: 1px; border-color: var(--line-strong); border-radius: var(--radius-panel); padding: 6px; box-shadow: 0 6px 14px var(--shadow); }
.ed-block { flex-shrink: 0; }
.ed-note { color: var(--text-muted); white-space: normal; padding: 2px 4px; }
.ed-header { -unity-font-style: bold; padding: 4px 4px 2px 4px; }
.ed-info { flex-direction: row; align-items: center; margin: 1px 3px; min-height: 18px; flex-shrink: 0; }
.ed-info__label { width: 42%; min-width: 110px; max-width: 280px; padding: 0 4px 0 2px; color: var(--text-label); white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
.ed-info__value { flex-grow: 1; flex-shrink: 1; padding: 0; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
.ed-split { flex-direction: row; flex-grow: 1; }
.ed-side { width: 220px; flex-shrink: 0; border-right-width: 1px; border-color: var(--line); }
.ed-main { flex-grow: 1; flex-shrink: 1; }
.ed-list { flex-grow: 1; }
.ed-list-row { flex-direction: row; align-items: center; flex-grow: 1; padding-right: 4px; }
.ed-cell { padding: 0 4px; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; flex-shrink: 0; }
.ed-cell--grow { flex-grow: 1; flex-shrink: 1; }
.ed-cell--right { -unity-text-align: middle-right; }
.ed-cell--dim { color: var(--text-muted); }
.ed-table-header { flex-direction: row; align-items: center; background-color: var(--bg-header); border-bottom-width: 1px; border-color: var(--line); min-height: 20px; flex-shrink: 0; padding: 0 14px 0 4px; margin: 0; }
.ed-toolbar .unity-dropdown-field { min-width: 160px; }
.ed-table-header .ed-cell { -unity-font-style: bold; color: var(--text); }
.ed-ok { color: var(--ok); }
.ed-warn { color: var(--warn); }
.ed-error { color: var(--error); }
.ed-mini { min-height: 18px; padding: 0 6px; margin: 0 2px; }
.ed-footer { flex-direction: row; align-items: center; padding: 4px; border-top-width: 1px; border-color: var(--line); flex-shrink: 0; }
.ed-matrix-head, .ed-matrix-row { flex-direction: row; align-items: center; flex-shrink: 0; }
.ed-matrix-name { width: 120px; flex-shrink: 0; padding: 0 4px; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
.ed-matrix-col { width: 58px; flex-shrink: 0; font-size: 85%; color: var(--text-label); padding: 0 2px; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; -unity-text-align: middle-center; }
.ed-window .ed-matrix-cell { width: 58px; flex-grow: 0; margin: 0; justify-content: center; }
.ed-matrix-cell .unity-toggle__input { flex-grow: 0; }
.ed-footer .unity-button { min-height: 20px; padding: 0 12px; }
.zengine-object-field__input {
    flex-direction: row; align-items: center; background-color: var(--input); border-width: 1px; border-color: var(--input-border);
    border-radius: var(--radius); padding: 0 0 0 5px; min-height: 18px;
}
.zengine-object-field__input:hover { border-color: var(--input-hover); }
.zengine-object-field--drop .zengine-object-field__input { border-color: var(--focus); background-color: var(--accent-tint); }
.zengine-object-field__value { flex-grow: 1; flex-shrink: 1; padding: 0; white-space: nowrap; text-overflow: ellipsis; overflow: hidden; }
.zengine-object-field__value--none { color: var(--text-muted); }
.zengine-object-field__picker { width: 20px; height: 18px; flex-shrink: 0; border-left-width: 1px; border-color: var(--input-border); }
.zengine-object-field__picker:hover { background-color: var(--button-hover); }
.zengine-search-popup { background-color: var(--menu); border-width: 1px; border-color: var(--line-strong); border-radius: var(--radius-panel); padding: 4px; box-shadow: 0 6px 14px var(--shadow); }
.zengine-search-popup .unity-text-field { margin: 0 0 4px 0; }
.zengine-search-popup .unity-list-view { height: 220px; }
"#;

thread_local! {
    static FORM_SHEET: Rc<StyleSheet> = StyleSheet::parse(FORM_USS, "builtin:editor-forms.uss");
    /// Monotonic stamp set by the host (e.g. `scene.meta_version() ^ db.version()`) so unchanged
    /// `Form::object` fields skip calling `ObjectField::refresh()` every frame.
    static OBJECT_REFRESH_STAMP: Cell<u64> = const { Cell::new(0) };
}

/// Updates the shared metadata stamp checked by [`Form::object`] fields before refreshing unchanged values.
pub fn set_object_refresh_stamp(stamp: u64) {
    OBJECT_REFRESH_STAMP.with(|s| s.set(stamp));
}

/// Style sheet shared by form-based editor windows (ed-* classes).
pub fn form_sheet() -> Rc<StyleSheet> {
    FORM_SHEET.with(|s| s.clone())
}

/// Adds space-separated classes.
pub fn add_classes(e: Element, cls: &str) {
    for c in cls.split(' ').filter(|c| !c.is_empty()) {
        e.add_class(c);
    }
}

/// `"12px"` (C++ `%gpx`).
pub fn px(v: f32) -> String {
    format!("{}px", uitk_g(v))
}

fn uitk_g(v: f32) -> String {
    let s = format!("{}", v as f64);
    if s.contains('e') { format!("{v}") } else { s }
}

/// True while `e` (or something inside it) has keyboard focus or the pointer capture.
pub fn editing(e: Element) -> bool {
    let Some(p) = e.panel() else { return false };
    let f = p.focused();
    let c = p.pointer_capture();
    f.is_some_and(|f| f == e || e.is_ancestor_of(f)) || c.is_some_and(|c| c == e || e.is_ancestor_of(c))
}

/// True while an interactive value field inside `e` has focus (text/number typing) or `e` holds pointer capture.
/// Plain `Button` and `Toggle` clicks keep focus after finishing; they must not stall block rebuilds.
fn editing_block(e: Element) -> bool {
    let Some(p) = e.panel() else { return false };
    let c = p.pointer_capture();
    if c.is_some_and(|c| c == e || e.is_ancestor_of(c)) {
        return true;
    }
    let Some(f) = p.focused() else { return false };
    if !(f == e || e.is_ancestor_of(f)) {
        return false;
    }
    f.downcast::<Button>().is_none() && f.downcast::<Toggle>().is_none()
}

/// Work queued by toolkit callbacks for the context (run by [`Form::apply`]).
pub type Deferred<C> = Box<dyn FnOnce(&mut C)>;

/// A shared queue of deferred work.
pub struct Queue<C>(Rc<RefCell<Vec<Deferred<C>>>>);

impl<C> Clone for Queue<C> {
    fn clone(&self) -> Self {
        Queue(self.0.clone())
    }
}
impl<C> Default for Queue<C> {
    fn default() -> Self {
        Queue(Rc::new(RefCell::new(Vec::new())))
    }
}
impl<C: 'static> Queue<C> {
    pub fn push(&self, f: impl FnOnce(&mut C) + 'static) {
        self.0.borrow_mut().push(Box::new(f));
    }
    /// Runs the queued work (and work queued by it) in order.
    pub fn run(&self, ctx: &mut C) {
        loop {
            let pending = std::mem::take(&mut *self.0.borrow_mut());
            if pending.is_empty() {
                break;
            }
            for f in pending {
                f(ctx);
            }
        }
    }
    pub fn is_empty(&self) -> bool {
        self.0.borrow().is_empty()
    }
}

type Syncer<C> = Box<dyn FnMut(&mut C)>;
type BuildFn<C> = Rc<dyn Fn(&mut Form<C>, &mut C)>;

struct Block<C: 'static> {
    container: Element,
    key: Box<dyn FnMut(&mut C) -> String>,
    build: BuildFn<C>,
    last: String,
    built: bool,
    form: Option<Form<C>>,
}

struct ListBinding<C: 'static> {
    list: Handle<ListView>,
    /// Row element handle -> item index, recorded when the list binds a row.
    rows: Rc<RefCell<Vec<(Element, i32)>>>,
    /// Set by `bind_item` whenever `ListView` recycles or binds rows during drawing.
    rows_dirty: Rc<Cell<bool>>,
    /// Reusable scratch buffer for `bind_lists` (avoids per-frame `Vec` allocation).
    scratch: Vec<(Element, i32)>,
    bind: Box<dyn FnMut(&mut C, Element, i32)>,
}

/// The form builder (C++ `UITKForm`).
pub struct Form<C: 'static> {
    root: Element,
    stack: Vec<Element>,
    last: Option<Element>,
    syncers: Vec<Syncer<C>>,
    blocks: Vec<Block<C>>,
    lists: Vec<ListBinding<C>>,
    queue: Queue<C>,
}

impl<C: 'static> Form<C> {
    pub fn new(root: Element) -> Self {
        Self::with_queue(root, Queue::default())
    }
    /// A form whose deferred work goes to `queue` (nested blocks share their parent's queue).
    pub fn with_queue(root: Element, queue: Queue<C>) -> Self {
        Self { root, stack: vec![root], last: None, syncers: Vec::new(), blocks: Vec::new(), lists: Vec::new(), queue }
    }
    pub fn root(&self) -> Element {
        self.root
    }
    pub fn current(&self) -> Element {
        *self.stack.last().expect("form stack")
    }
    pub fn last(&self) -> Option<Element> {
        self.last
    }
    pub fn queue(&self) -> Queue<C> {
        self.queue.clone()
    }
    /// Queues work for the context (runs in [`Form::apply`]).
    pub fn defer(&self, f: impl FnOnce(&mut C) + 'static) {
        self.queue.push(f);
    }
    /// A toolkit callback that queues `f` with the event's data it needs (`f` gets the context and the event).
    pub fn callback(&self, f: impl Fn(&mut C, &Event) + 'static) -> impl Fn(&mut Event) + 'static {
        let q = self.queue.clone();
        let f = Rc::new(f);
        move |e: &mut Event| {
            let ev = e.clone();
            let f = f.clone();
            q.push(move |c| f(c, &ev));
        }
    }

    pub fn add<T: ?Sized>(&mut self, e: Owned<T>) -> Handle<T> {
        let h = self.current().add(e);
        self.last = Some(h.el());
        h
    }

    // ------------------------------------------------------------------ structure

    pub fn begin_section(&mut self, title: &str, open: bool) -> Handle<Foldout> {
        let f = self.add(Foldout::new(title));
        f.add_class("ed-section");
        f.set_value(open, false);
        self.stack.push(f.el());
        f
    }
    pub fn begin_row(&mut self, cls: &str) -> Element {
        let r = self.add(VisualElement::new()).el();
        r.add_class("ed-row");
        add_classes(r, cls);
        self.stack.push(r);
        r
    }
    pub fn begin_toolbar(&mut self) -> Element {
        let r = self.add(VisualElement::new()).el();
        r.add_class("ed-toolbar");
        self.stack.push(r);
        r
    }
    pub fn begin_box(&mut self, cls: &str) -> Element {
        let r = self.add(VisualElement::new()).el();
        add_classes(r, cls);
        self.stack.push(r);
        r
    }
    pub fn begin_scroll(&mut self, cls: &str) -> Handle<ScrollView> {
        let s = self.add(ScrollView::new(ScrollMode::Vertical));
        s.add_class("ed-scroll");
        add_classes(s.el(), cls);
        self.stack.push(s.el());
        s
    }
    pub fn end(&mut self) {
        if self.stack.len() > 1 {
            self.stack.pop();
        }
    }
    pub fn push(&mut self, e: Element) {
        self.stack.push(e);
    }

    // ------------------------------------------------------------------ text and decorations

    pub fn text(&mut self, text: &str, cls: &str) -> Handle<Label> {
        let l = self.add(Label::new(text));
        add_classes(l.el(), cls);
        l
    }
    pub fn note(&mut self, text: &str) -> Handle<Label> {
        self.text(text, "ed-note")
    }
    pub fn header(&mut self, text: &str) -> Handle<Label> {
        self.text(text, "ed-header")
    }
    /// Text refreshed every frame.
    pub fn dyn_text(&mut self, text: impl FnMut(&mut C) -> String + 'static, cls: &str) -> Handle<Label> {
        let l = self.text("", cls);
        let mut text = text;
        self.syncers.push(Box::new(move |c| {
            let t = text(c);
            if t != l.text() {
                l.set_text(&t);
            }
        }));
        l
    }
    /// A read-only "label  value" row.
    pub fn info(&mut self, label: &str, value: impl FnMut(&mut C) -> String + 'static) -> Handle<Label> {
        let row = self.add(VisualElement::new()).el();
        row.add_class("ed-info");
        row.add(Label::new(label)).add_class("ed-info__label");
        let v = row.add(Label::new(""));
        v.add_class("ed-info__value");
        let mut value = value;
        self.syncers.push(Box::new(move |c| {
            let t = value(c);
            if t != v.text() {
                v.set_text(&t);
            }
        }));
        self.last = Some(row);
        v
    }
    /// 1 info, 2 warning, 3 error.
    pub fn help(&mut self, text: &str, ty: i32) -> Handle<HelpBox> {
        let t = match ty {
            2 => HelpBoxType::Warning,
            3 => HelpBoxType::Error,
            0 => HelpBoxType::None,
            _ => HelpBoxType::Info,
        };
        self.add(HelpBox::new(text, t))
    }
    /// A button whose click runs `click` with the context.
    pub fn btn(&mut self, text: &str, click: impl Fn(&mut C) + 'static, cls: &str) -> Handle<Button> {
        let b = self.add(Button::new(text));
        add_classes(b.el(), cls);
        let q = self.queue.clone();
        let click = Rc::new(click);
        b.set_clicked(move || {
            let click = click.clone();
            q.push(move |c| click(c));
        });
        b
    }
    /// A button without an action (set one with `set_clicked`).
    pub fn btn_plain(&mut self, text: &str, cls: &str) -> Handle<Button> {
        let b = self.add(Button::new(text));
        add_classes(b.el(), cls);
        b
    }
    pub fn tool_toggle(
        &mut self,
        text: &str,
        get: impl Fn(&mut C) -> bool + 'static,
        set: impl Fn(&mut C, bool) + 'static,
    ) -> Handle<Toggle> {
        let t = self.add(Toggle::new(""));
        t.add_class("ed-tool-toggle");
        t.add_class("unity-toggle--no-label");
        t.set_text(text);
        self.bind_change(t.el(), move |e| e.downcast::<Toggle>().map(|t| t.value()).unwrap_or(false), set);
        self.syncers.push(Box::new(move |c| {
            let v = get(c);
            if t.value() != v {
                t.set_value(v, false);
            }
        }));
        t
    }
    pub fn space(&mut self, px_: f32) -> Element {
        let s = self.add(VisualElement::new()).el();
        s.set_inline_style(&format!("width: {}; height: {}; flex-shrink: 0", px(px_), px(px_)));
        s
    }
    /// Flexible spacer inside rows and toolbars.
    pub fn flex(&mut self) -> Element {
        let s = self.add(VisualElement::new()).el();
        s.add_class("ed-flex");
        s
    }
    /// An immediate-mode block (`crate::imtk::ui` calls) rebuilt every frame in [`Form::sync`].
    pub fn imgui(&mut self, gui: impl FnMut(&mut C) + 'static) -> Element {
        let e = self.add(ImmediateGui::new(None)).el();
        e.set_style("flex-shrink", "0");
        let mut gui = gui;
        self.syncers.push(Box::new(move |c| {
            if e.is_alive() {
                crate::imtk::ui::pass(e, || gui(c));
            }
        }));
        e
    }
    pub fn tip(&mut self, tooltip: &str) {
        if let Some(l) = self.last {
            l.set_tooltip(tooltip);
        }
    }

    // ------------------------------------------------------------------ bound fields

    /// Registers a Change callback on `e` that queues `set(ctx, value(e))`.
    fn bind_change<V: 'static>(
        &self,
        e: Element,
        value: impl Fn(Element) -> V + 'static,
        set: impl Fn(&mut C, V) + 'static,
    ) {
        let q = self.queue.clone();
        let set = Rc::new(set);
        e.register_callback(EventType::Change, move |ev| {
            if ev.target != Some(e) {
                return;
            }
            let v = value(e);
            let set = set.clone();
            q.push(move |c| set(c, v));
        });
    }

    /// A toggle: `get` is polled every frame (not while it is being edited), `set` receives edits.
    pub fn bool(
        &mut self,
        label: &str,
        get: impl Fn(&mut C) -> bool + 'static,
        set: impl Fn(&mut C, bool) + 'static,
    ) -> Handle<Toggle> {
        let t = self.add(Toggle::new(""));
        if label.is_empty() {
            t.add_class("unity-toggle--no-label");
        } else {
            t.set_label(label);
        }
        self.bind_change(t.el(), |e| e.downcast::<Toggle>().map(|t| t.value()).unwrap_or(false), set);
        self.syncers.push(Box::new(move |c| {
            let v = get(c);
            if !editing(t.el()) && t.value() != v {
                t.set_value(v, false);
            }
        }));
        t
    }
    pub fn bool_at(&mut self, label: &str, r: impl Fn(&mut C) -> &mut bool + 'static) -> Handle<Toggle> {
        self.bool_at_with(label, r, |_| {})
    }
    pub fn bool_at_with(
        &mut self,
        label: &str,
        r: impl Fn(&mut C) -> &mut bool + 'static,
        changed: impl Fn(&mut C) + 'static,
    ) -> Handle<Toggle> {
        let r = Rc::new(r);
        let r2 = r.clone();
        self.bool(
            label,
            move |c| *r(c),
            move |c, v| {
                *r2(c) = v;
                changed(c);
            },
        )
    }

    pub fn number(
        &mut self,
        label: &str,
        integer: bool,
        get: impl Fn(&mut C) -> f64 + 'static,
        set: impl Fn(&mut C, f64) + 'static,
    ) -> Handle<NumericField> {
        let f = self.add(NumericField::new(integer, label));
        self.bind_change(f.el(), |e| e.downcast::<NumericField>().map(|f| f.value()).unwrap_or(0.0), set);
        self.syncers.push(Box::new(move |c| {
            let v = get(c);
            if !editing(f.el()) && v != f.value() {
                f.set_value(v, false);
            }
        }));
        f
    }
    pub fn float_at(
        &mut self,
        label: &str,
        r: impl Fn(&mut C) -> &mut f32 + 'static,
        lo: f32,
        hi: f32,
    ) -> Handle<NumericField> {
        self.float_at_with(label, r, lo, hi, |_| {})
    }
    pub fn float_at_with(
        &mut self,
        label: &str,
        r: impl Fn(&mut C) -> &mut f32 + 'static,
        lo: f32,
        hi: f32,
        changed: impl Fn(&mut C) + 'static,
    ) -> Handle<NumericField> {
        let r = Rc::new(r);
        let r2 = r.clone();
        self.number(
            label,
            false,
            move |c| *r(c) as f64,
            move |c, x| {
                *r2(c) = x.clamp(lo as f64, hi as f64) as f32;
                changed(c);
            },
        )
    }
    pub fn int_at(
        &mut self,
        label: &str,
        r: impl Fn(&mut C) -> &mut i32 + 'static,
        lo: i32,
        hi: i32,
    ) -> Handle<NumericField> {
        self.int_at_with(label, r, lo, hi, |_| {})
    }
    pub fn int_at_with(
        &mut self,
        label: &str,
        r: impl Fn(&mut C) -> &mut i32 + 'static,
        lo: i32,
        hi: i32,
        changed: impl Fn(&mut C) + 'static,
    ) -> Handle<NumericField> {
        let r = Rc::new(r);
        let r2 = r.clone();
        self.number(
            label,
            true,
            move |c| *r(c) as f64,
            move |c, x| {
                *r2(c) = x.round().clamp(lo as f64, hi as f64) as i32;
                changed(c);
            },
        )
    }

    pub fn range(
        &mut self,
        label: &str,
        lo: f32,
        hi: f32,
        get: impl Fn(&mut C) -> f32 + 'static,
        set: impl Fn(&mut C, f32) + 'static,
        integer: bool,
    ) -> Handle<Slider> {
        let s = self.add(if integer { Slider::new_int(label, lo, hi) } else { Slider::new(label, lo, hi) });
        s.show_input_field(true);
        self.bind_change(s.el(), |e| e.downcast::<Slider>().map(|s| s.value()).unwrap_or(0.0), set);
        self.syncers.push(Box::new(move |c| {
            let v = get(c);
            if !editing(s.el()) && v != s.value() {
                s.set_value(v, false);
            }
        }));
        s
    }
    pub fn range_at(
        &mut self,
        label: &str,
        r: impl Fn(&mut C) -> &mut f32 + 'static,
        lo: f32,
        hi: f32,
    ) -> Handle<Slider> {
        let r = Rc::new(r);
        let r2 = r.clone();
        self.range(label, lo, hi, move |c| *r(c), move |c, x| *r2(c) = x, false)
    }
    pub fn range_int_at(
        &mut self,
        label: &str,
        r: impl Fn(&mut C) -> &mut i32 + 'static,
        lo: i32,
        hi: i32,
    ) -> Handle<Slider> {
        let r = Rc::new(r);
        let r2 = r.clone();
        self.range(label, lo as f32, hi as f32, move |c| *r(c) as f32, move |c, x| *r2(c) = x.round() as i32, true)
    }

    pub fn choice(
        &mut self,
        label: &str,
        choices: impl FnMut(&mut C) -> Vec<String> + 'static,
        get: impl Fn(&mut C) -> i32 + 'static,
        set: impl Fn(&mut C, i32) + 'static,
    ) -> Handle<DropdownField> {
        let d = self.add(DropdownField::new(label, Vec::new(), -1));
        self.bind_change(d.el(), |e| e.downcast::<DropdownField>().map(|d| d.index()).unwrap_or(-1), set);
        let mut choices = choices;
        self.syncers.push(Box::new(move |c| {
            if editing(d.el()) {
                return;
            }
            let list = choices(c);
            let i = get(c);
            if list != d.choices() {
                d.set_choices(list);
                d.set_index(-1, false);
            }
            if i != d.index() {
                d.set_index(i, false);
            }
            if d.index() < 0 && d.text_element().text().is_empty() {
                d.text_element().set_text("(none)");
            }
        }));
        d
    }
    /// Dropdown with static choices set once on creation (zero per-frame `Vec<String>` cloning).
    pub fn choice_static(
        &mut self,
        label: &str,
        choices: Vec<String>,
        get: impl Fn(&mut C) -> i32 + 'static,
        set: impl Fn(&mut C, i32) + 'static,
    ) -> Handle<DropdownField> {
        let d = self.add(DropdownField::new(label, choices, -1));
        self.bind_change(d.el(), |e| e.downcast::<DropdownField>().map(|d| d.index()).unwrap_or(-1), set);
        self.syncers.push(Box::new(move |c| {
            if editing(d.el()) {
                return;
            }
            let i = get(c);
            if i != d.index() {
                d.set_index(i, false);
            }
            if d.index() < 0 && d.text_element().text().is_empty() {
                d.text_element().set_text("(none)");
            }
        }));
        d
    }
    pub fn choice_at(
        &mut self,
        label: &str,
        choices: Vec<String>,
        r: impl Fn(&mut C) -> &mut i32 + 'static,
    ) -> Handle<DropdownField> {
        self.choice_at_with(label, choices, r, |_| {})
    }
    pub fn choice_at_with(
        &mut self,
        label: &str,
        choices: Vec<String>,
        r: impl Fn(&mut C) -> &mut i32 + 'static,
        changed: impl Fn(&mut C) + 'static,
    ) -> Handle<DropdownField> {
        let d = self.add(DropdownField::new(label, choices, -1));
        let r = Rc::new(r);
        let r2 = r.clone();
        self.bind_change(
            d.el(),
            |e| e.downcast::<DropdownField>().map(|d| d.index()).unwrap_or(-1),
            move |c, i| {
                *r2(c) = i;
                changed(c);
            },
        );
        // Static choices are set once; the per-frame syncer only compares the selected index (zero Vec clones).
        self.syncers.push(Box::new(move |c| {
            if editing(d.el()) {
                return;
            }
            let i = *r(c);
            if i != d.index() {
                d.set_index(i, false);
            }
            if d.index() < 0 && d.text_element().text().is_empty() {
                d.text_element().set_text("(none)");
            }
        }));
        d
    }

    pub fn text_in(
        &mut self,
        label: &str,
        get: impl Fn(&mut C) -> String + 'static,
        set: impl Fn(&mut C, String) + 'static,
        delayed: bool,
    ) -> Handle<TextField> {
        let t = self.add(TextField::new(label));
        t.kind().is_delayed.set(delayed);
        self.bind_change(t.el(), |e| e.downcast::<TextField>().map(|t| t.value()).unwrap_or_default(), set);
        self.syncers.push(Box::new(move |c| {
            if editing(t.el()) {
                return;
            }
            let v = get(c);
            if v != t.value() {
                t.set_value(&v, false);
            }
        }));
        t
    }
    pub fn text_at(
        &mut self,
        label: &str,
        r: impl Fn(&mut C) -> &mut String + 'static,
        delayed: bool,
    ) -> Handle<TextField> {
        self.text_at_with(label, r, delayed, |_| {})
    }
    pub fn text_at_with(
        &mut self,
        label: &str,
        r: impl Fn(&mut C) -> &mut String + 'static,
        delayed: bool,
        changed: impl Fn(&mut C) + 'static,
    ) -> Handle<TextField> {
        let r = Rc::new(r);
        let r2 = r.clone();
        self.text_in(
            label,
            move |c| r(c).clone(),
            move |c, v| {
                *r2(c) = v;
                changed(c);
            },
            delayed,
        )
    }

    /// `n` floats (2..4) at `r`.
    pub fn vector_at(
        &mut self,
        label: &str,
        n: usize,
        r: impl Fn(&mut C) -> &mut [f32] + 'static,
    ) -> Handle<VectorField> {
        let f = self.add(VectorField::new(n));
        if !label.is_empty() {
            f.set_label(label);
        }
        let r = Rc::new(r);
        let r2 = r.clone();
        self.bind_change(
            f.el(),
            |e| e.get_value_json(),
            move |c, a: Json| {
                let v = r2(c);
                for (i, x) in v.iter_mut().enumerate().take(n) {
                    if let Some(j) = a.get(i).and_then(|j| j.as_f64()) {
                        *x = j as f32;
                    }
                }
            },
        );
        self.syncers.push(Box::new(move |c| {
            if editing(f.el()) {
                return;
            }
            let a = Json::Array(r(c).iter().take(n).map(|&x| Json::from(x as f64)).collect());
            if a != f.el().get_value_json() {
                f.el().set_value_json(&a, false);
            }
        }));
        f
    }

    /// A colour (RGBA floats at `r`; `alpha`: the alpha channel is edited too).
    pub fn color_at(
        &mut self,
        label: &str,
        r: impl Fn(&mut C) -> &mut [f32; 4] + 'static,
        alpha: bool,
    ) -> Handle<ColorField> {
        self.color_at_with(label, r, alpha, |_| {})
    }
    pub fn color_at_with(
        &mut self,
        label: &str,
        r: impl Fn(&mut C) -> &mut [f32; 4] + 'static,
        alpha: bool,
        changed: impl Fn(&mut C) + 'static,
    ) -> Handle<ColorField> {
        let f = self.add(ColorField::new(label));
        f.kind().show_alpha.set(alpha);
        let r = Rc::new(r);
        let r2 = r.clone();
        self.bind_change(
            f.el(),
            |e| e.downcast::<ColorField>().map(|f| f.value()).unwrap_or_default(),
            move |c, col: Color| {
                let v = r2(c);
                v[0] = col.r;
                v[1] = col.g;
                v[2] = col.b;
                if alpha {
                    v[3] = col.a;
                }
                changed(c);
            },
        );
        self.syncers.push(Box::new(move |c| {
            let v = *r(c);
            let col = Color::rgba(v[0], v[1], v[2], if alpha { v[3] } else { 1.0 });
            let cur = f.value();
            if !editing(f.el()) && (col.r != cur.r || col.g != cur.g || col.b != cur.b || col.a != cur.a) {
                f.set_value(col, false);
            }
        }));
        f
    }

    pub fn progress(
        &mut self,
        value01: impl Fn(&mut C) -> f32 + 'static,
        title: Option<Box<dyn Fn(&mut C) -> String>>,
    ) -> Handle<ProgressBar> {
        let p = self.add(ProgressBar::new());
        p.kind().low_value.set(0.0);
        p.kind().high_value.set(1.0);
        self.syncers.push(Box::new(move |c| {
            let v = value01(c);
            if v != p.value() {
                p.set_value(v);
            }
            if let Some(t) = &title {
                let t = t(c);
                if t != p.title().text() {
                    p.set_title(&t);
                }
            }
        }));
        p
    }

    /// An object reference field (see [`ObjectField`]): `get` / `set` move the value, the field's own closures
    /// (`choices`, `describe`, `accept_drop`, `ping`) are set on the returned handle's kind.
    pub fn object(
        &mut self,
        label: &str,
        get: impl Fn(&mut C) -> Json + 'static,
        set: impl Fn(&mut C, Json) + 'static,
    ) -> Handle<ObjectField> {
        let f = self.add(ObjectField::new(label));
        self.bind_change(f.el(), |e| e.get_value_json(), set);
        let mut last_stamp = 0u64;
        self.syncers.push(Box::new(move |c| {
            let v = get(c);
            let stamp = OBJECT_REFRESH_STAMP.with(Cell::get);
            if f.el().get_value_json() != v {
                last_stamp = stamp;
                f.el().set_value_json(&v, false);
            } else if stamp == 0 || stamp != last_stamp {
                last_stamp = stamp;
                f.refresh();
            }
        }));
        f
    }

    /// A virtualised list of `count` rows: `make_row` builds a recycled row, `bind_row` fills it for item i. Visible
    /// rows are rebound in [`Form::sync`] (so they follow the data); handlers inside a row get its item
    /// with [`row_index`].
    pub fn list(
        &mut self,
        count: impl FnMut(&mut C) -> i32 + 'static,
        make_row: impl Fn() -> Owned + 'static,
        bind_row: impl FnMut(&mut C, Element, i32) + 'static,
        cls: &str,
    ) -> Handle<ListView> {
        let list = self.add(ListView::new());
        add_classes(list.el(), cls);
        list.set_fixed_item_height(20.0);
        list.set_make_item(make_row);
        let rows: Rc<RefCell<Vec<(Element, i32)>>> = Rc::new(RefCell::new(Vec::new()));
        let rows_dirty = Rc::new(Cell::new(false));
        let (rows2, dirty2) = (rows.clone(), rows_dirty.clone());
        list.set_bind_item(move |row, i| {
            row.set_user_value("i", i);
            let mut r = rows2.borrow_mut();
            r.retain(|(e, _)| *e != row && e.is_alive());
            r.push((row, i));
            dirty2.set(true);
        });
        let mut count = count;
        self.syncers.push(Box::new(move |c| {
            let n = count(c);
            if n != list.item_count() {
                list.set_item_count(n);
            }
        }));
        self.lists.push(ListBinding { list, rows, rows_dirty, scratch: Vec::new(), bind: Box::new(bind_row) });
        list
    }

    // ------------------------------------------------------------------ conditions and blocks

    pub fn show_if(&mut self, e: impl Into<Element>, pred: impl FnMut(&mut C) -> bool + 'static) {
        let e = e.into();
        let mut state = -1;
        let mut pred = pred;
        self.syncers.push(Box::new(move |c| {
            let show = pred(c) as i32;
            if show == state {
                return;
            }
            state = show;
            e.set_style("display", if show != 0 { "" } else { "none" });
        }));
    }
    pub fn enable_if(&mut self, e: impl Into<Element>, pred: impl FnMut(&mut C) -> bool + 'static) {
        let e = e.into();
        let mut pred = pred;
        self.syncers.push(Box::new(move |c| {
            let on = pred(c);
            if on != e.enabled_self() {
                e.set_enabled(on);
            }
        }));
    }
    /// A block rebuilt whenever `key` changes (variable-length lists, data-dependent layouts). It is built by the
    /// next [`Form::sync`] (C++ built it at once).
    pub fn rebuilding(
        &mut self,
        key: impl FnMut(&mut C) -> String + 'static,
        build: impl Fn(&mut Form<C>, &mut C) + 'static,
        cls: &str,
    ) -> Element {
        let c = self.add(VisualElement::new()).el();
        c.add_class("ed-block");
        add_classes(c, cls);
        self.blocks.push(Block {
            container: c,
            key: Box::new(key),
            build: Rc::new(build),
            last: String::new(),
            built: false,
            form: None,
        });
        c
    }
    /// Code run every frame in [`Form::sync`].
    pub fn on_sync(&mut self, f: impl FnMut(&mut C) + 'static) {
        self.syncers.push(Box::new(f));
    }

    /// Pulls values into controls, applies conditions, rebuilds blocks and rebinds visible list rows. Call once per
    /// frame before drawing.
    pub fn sync(&mut self, ctx: &mut C) {
        for s in &mut self.syncers {
            s(ctx);
        }
        self.bind_lists(ctx, false);
        for b in &mut self.blocks {
            let k = (b.key)(ctx);
            if !b.built || k != b.last {
                // Keep the text being typed: a block whose field has focus is rebuilt once editing ends.
                if !(b.built && editing_block(b.container)) {
                    b.container.clear();
                    let mut form = Form::with_queue(b.container, self.queue.clone());
                    (b.build.clone())(&mut form, ctx);
                    b.form = Some(form);
                    b.last = k;
                    b.built = true;
                }
            }
            if let Some(f) = &mut b.form {
                f.sync(ctx);
            }
        }
    }

    fn bind_lists(&mut self, ctx: &mut C, only_dirty: bool) {
        for l in &mut self.lists {
            if !l.list.is_alive() {
                continue;
            }
            let dirty = l.rows_dirty.replace(false);
            if only_dirty && !dirty {
                continue;
            }
            let n = l.list.item_count();
            l.scratch.clear();
            {
                let mut r = l.rows.borrow_mut();
                r.retain(|(e, _)| e.is_alive());
                l.scratch.extend_from_slice(&r);
            }
            for &(row, i) in &l.scratch {
                if i >= 0 && i < n && row.parent().is_some() {
                    (l.bind)(ctx, row, i);
                }
            }
        }
    }

    /// Runs the work queued by this frame's input (edits, clicks) and fills rows the lists bound while drawing.
    pub fn apply(&mut self, ctx: &mut C) {
        let ran = !self.queue.is_empty();
        if ran {
            self.queue.run(ctx);
        }
        self.bind_lists(ctx, !ran);
        for b in &mut self.blocks {
            if let Some(f) = &mut b.form {
                f.bind_lists(ctx, !ran);
            }
        }
    }
}

/// The item of a list row (or an element inside one); -1 outside lists.
pub fn row_index(e: Element) -> i32 {
    let mut cur = Some(e);
    while let Some(x) = cur {
        if let Some(i) = x.user_value("i").and_then(|v| v.as_i64()) {
            return i as i32;
        }
        cur = x.parent();
    }
    -1
}

// ------------------------------------------------------------------ object field

type ChoicesFn = Rc<dyn Fn() -> Vec<(String, Json)>>;
type DescribeFn = Rc<dyn Fn(&Json) -> String>;
type AcceptFn = Rc<dyn Fn(&Json) -> Json>;
type PingFn = Rc<dyn Fn(&Json)>;

/// Object reference field: shows the referenced asset / object, opens a searchable picker, accepts drag & drop
/// (C++ `ObjectField`). Its closures reach editor data through `Engine::current()` (they run during event dispatch).
pub struct ObjectField {
    pub field: FieldData,
    /// (label, value) entries of the picker ("None" is added first).
    pub choices: RefCell<Option<ChoicesFn>>,
    pub describe: RefCell<Option<DescribeFn>>,
    /// Payload JSON -> value; null when the payload does not fit.
    pub accept_drop: RefCell<Option<AcceptFn>>,
    pub ping: RefCell<Option<PingFn>>,
    pub value: RefCell<Json>,
    pub value_label: std::cell::Cell<Handle<Label>>,
    pub picker: std::cell::Cell<Element>,
}

impl ObjectField {
    #[allow(clippy::new_ret_no_self)]
    pub fn new(label: &str) -> Owned<ObjectField> {
        let o = Owned::new(ObjectField {
            field: FieldData::default(),
            choices: RefCell::new(None),
            describe: RefCell::new(None),
            accept_drop: RefCell::new(None),
            ping: RefCell::new(None),
            value: RefCell::new(Json::Null),
            value_label: std::cell::Cell::new(Handle::NONE),
            picker: std::cell::Cell::new(Element::NONE),
        });
        uitk::init_base_field(o.el());
        o.add_class("zengine-object-field");
        if !label.is_empty() {
            o.set_label(label);
        }
        let input = o.kind().field.input_element.get();
        input.add_class("zengine-object-field__input");
        let value_label = input.hierarchy_add(Label::new(""));
        value_label.add_class("zengine-object-field__value");
        let picker = input.hierarchy_add(VisualElement::new()).el();
        picker.add_class("zengine-object-field__picker");
        picker.set_tooltip("Select");
        picker.set_generate_visual_content(|p, r| {
            let c = r.w.min(r.h) * 0.22;
            p.fill_rect(
                Rect::new(r.w * 0.5 - c, r.h * 0.5 - c, c * 2.0, c * 2.0),
                Color::rgba(0.75, 0.75, 0.8, 1.0),
                Some(&[c; 4]),
            );
        });
        o.kind().value_label.set(value_label);
        o.kind().picker.set(picker);
        o.handle().refresh();
        o
    }
}

/// The ObjectField API on its handle.
pub trait ObjectFieldExt {
    fn refresh(self);
    fn set_choices(self, f: impl Fn() -> Vec<(String, Json)> + 'static);
    fn set_describe(self, f: impl Fn(&Json) -> String + 'static);
    fn set_accept_drop(self, f: impl Fn(&Json) -> Json + 'static);
    fn set_ping(self, f: impl Fn(&Json) + 'static);
}

impl ObjectFieldExt for Handle<ObjectField> {
    fn refresh(self) {
        let k = self.kind();
        let v = k.value.borrow().clone();
        let describe = k.describe.borrow().clone();
        let d = match describe {
            Some(f) => f(&v),
            None => {
                if v.is_null() {
                    String::new()
                } else {
                    v.to_string()
                }
            }
        };
        let none = d.is_empty();
        let l = k.value_label.get();
        l.set_text(if none { "None" } else { &d });
        l.enable_class("zengine-object-field__value--none", none);
    }
    fn set_choices(self, f: impl Fn() -> Vec<(String, Json)> + 'static) {
        *self.kind().choices.borrow_mut() = Some(Rc::new(f));
    }
    fn set_describe(self, f: impl Fn(&Json) -> String + 'static) {
        *self.kind().describe.borrow_mut() = Some(Rc::new(f));
        self.refresh();
    }
    fn set_accept_drop(self, f: impl Fn(&Json) -> Json + 'static) {
        *self.kind().accept_drop.borrow_mut() = Some(Rc::new(f));
    }
    fn set_ping(self, f: impl Fn(&Json) + 'static) {
        *self.kind().ping.borrow_mut() = Some(Rc::new(f));
    }
}

impl Kind for ObjectField {
    fn type_name(&self) -> &'static str {
        "ObjectField"
    }
    fn field_data(&self) -> Option<&FieldData> {
        Some(&self.field)
    }
    fn is_bindable(&self) -> bool {
        true
    }
    fn get_value_json(&self) -> Json {
        self.value.borrow().clone()
    }
    fn set_value_json(&self, e: Element, v: &Json, notify: bool) {
        if *v == *self.value.borrow() {
            return;
        }
        let prev = std::mem::replace(&mut *self.value.borrow_mut(), v.clone());
        if let Some(h) = e.downcast::<ObjectField>() {
            h.refresh();
        }
        if notify {
            e.send_change(prev, v.clone());
        }
    }
    fn handle_event(&self, e: Element, ev: &mut Event) {
        if ev.current_target != Some(e) {
            return;
        }
        let input = self.field.input_element.get();
        let picker = self.picker.get();
        let on = |x: Element| ev.target.is_some_and(|t| t == x || x.is_ancestor_of(t));
        match ev.ty {
            EventType::PointerDown if ev.button == 0 && on(picker) => {
                let Some(panel) = e.panel() else { return };
                let wb = input.world_bound();
                let mut items = vec![("None".to_string(), Json::Null)];
                if let Some(c) = self.choices.borrow().clone() {
                    items.extend(c());
                }
                let target = e;
                show_search_popup(
                    &panel,
                    Vec2::new(wb.x, wb.bottom() + 1.0),
                    wb.w,
                    items,
                    Rc::new(move |v: &Json| target.set_value_json(v, true)),
                );
                ev.stop_propagation();
            }
            EventType::PointerDown if ev.button == 0 && on(input) => {
                if let Some(p) = self.ping.borrow().clone() {
                    p(&self.value.borrow().clone());
                }
                ev.stop_propagation();
            }
            EventType::DragUpdated => {
                let ok = self.accept_drop.borrow().clone().is_some_and(|f| !f(&ev.new_value).is_null());
                e.enable_class("zengine-object-field--drop", ok);
                if e.panel().is_some() {
                    // Clear the highlight shortly after the drag leaves.
                    e.schedule(move || e.remove_class("zengine-object-field--drop"), 120, 0);
                }
            }
            EventType::DragPerform => {
                e.remove_class("zengine-object-field--drop");
                let v = self.accept_drop.borrow().clone().map(|f| f(&ev.new_value)).unwrap_or(Json::Null);
                if !v.is_null() {
                    e.set_value_json(&v, true);
                }
                ev.stop_propagation();
            }
            _ => {}
        }
    }
    fn set_attribute(&self, e: Element, attr: &str, value: &str) -> bool {
        uitk::field_set_attribute(e, attr, value)
    }
}

// ------------------------------------------------------------------ search popup

/// Searchable list popup in the panel overlay (the object picker). `pick` runs when an item is chosen.
pub fn show_search_popup(
    panel: &Rc<PanelInner>,
    pos: Vec2,
    width: f32,
    items: Vec<(String, Json)>,
    pick: Rc<dyn Fn(&Json)>,
) {
    let layer = VisualElement::new();
    layer.add_class("unity-menu-layer");
    layer.set_inline_style("position: absolute; left: 0; top: 0; right: 0; bottom: 0");
    let wp = Rc::downgrade(panel);
    {
        let wp = wp.clone();
        let l = layer.el();
        layer.register_callback(EventType::PointerDown, move |e| {
            if e.target == Some(l)
                && let Some(p) = wp.upgrade()
            {
                uitk::close_menus(&p);
                e.stop_propagation();
            }
        });
    }
    let bx = VisualElement::new();
    bx.add_class("zengine-search-popup");
    let area = panel.popup_area();
    let w = width.max(220.0);
    let h = 262.0;
    let x = area.x.max(pos.x.min(area.right() - w));
    let y = if pos.y + h > area.bottom() { area.y.max(pos.y - h - 22.0) } else { pos.y };
    bx.set_inline_style(&format!("position: absolute; left: {}; top: {}; width: {}", px(x), px(y), px(w)));
    let filter = bx.el().hierarchy_add(TextField::new(""));
    filter.input().set_placeholder("Search");
    let list = bx.el().hierarchy_add(ListView::new());
    let shown: Rc<RefCell<Vec<usize>>> = Rc::new(RefCell::new(Vec::new()));
    let all = Rc::new(items);
    let refilter = {
        let (shown, all) = (shown.clone(), all.clone());
        Rc::new(move || {
            let f = filter.value().to_lowercase();
            let mut s = shown.borrow_mut();
            s.clear();
            for (i, (label, _)) in all.iter().enumerate() {
                if f.is_empty() || label.to_lowercase().contains(&f) {
                    s.push(i);
                }
            }
            let n = s.len() as i32;
            drop(s);
            list.set_item_count(n);
            list.set_selection(if n == 0 { &[] } else { &[0] }, false);
        })
    };
    {
        let (shown, all) = (shown.clone(), all.clone());
        list.set_bind_item(move |e, i| {
            if let Some(&k) = shown.borrow().get(i as usize) {
                e.set_text(&all[k].0);
            }
        });
    }
    let choose = {
        let (shown, all, wp) = (shown.clone(), all.clone(), wp.clone());
        Rc::new(move |sel: &[i32]| {
            let Some(&first) = sel.first() else { return };
            let Some(&k) = shown.borrow().get(first as usize) else { return };
            let v = all[k].1.clone();
            if let Some(p) = wp.upgrade() {
                uitk::close_menus(&p);
            }
            pick(&v);
        })
    };
    {
        let choose = choose.clone();
        list.set_on_items_chosen(move |sel| choose(sel));
    }
    {
        let choose = choose.clone();
        list.register_callback(EventType::Click, move |_| choose(&list.selected_indices()));
    }
    {
        let refilter = refilter.clone();
        filter.register_callback(EventType::Change, move |e| {
            e.stop_propagation();
            refilter();
        });
    }
    {
        let wp = wp.clone();
        filter.register_trickle_callback(EventType::KeyDown, move |e| match e.key {
            Key::Enter => {
                choose(&list.selected_indices());
                e.prevent_default();
                e.stop_propagation();
            }
            Key::Escape => {
                if let Some(p) = wp.upgrade() {
                    uitk::close_menus(&p);
                }
                e.prevent_default();
                e.stop_propagation();
            }
            Key::Down | Key::Up => {
                let n = list.item_count();
                let cur = list.selected_index();
                if n > 0 {
                    let next = (cur + if e.key == Key::Down { 1 } else { -1 }).clamp(0, n - 1);
                    list.set_selection(&[next], false);
                    list.scroll_to_item(next);
                }
                e.prevent_default();
                e.stop_propagation();
            }
            _ => {}
        });
    }
    let l = layer.el();
    l.hierarchy_add(bx);
    panel.overlay().hierarchy_add(layer);
    refilter();
    filter.input().focus();
}

// ------------------------------------------------------------------ window wrapper

/// An editor window drawn with a toolkit panel: built on first use, then synced and drawn every frame inside the
/// current window (C++ `UITKWindow`).
pub struct FormWindow<C: 'static> {
    host: Option<UiHost>,
    form: Option<Form<C>>,
}

impl<C: 'static> Default for FormWindow<C> {
    fn default() -> Self {
        Self { host: None, form: None }
    }
}

impl<C: 'static> FormWindow<C> {
    /// Builds (first call), syncs, draws and applies the form. `height > 0`: a strip of that height (toolbars)
    /// instead of all the available space.
    pub fn draw(
        &mut self,
        ctx: &mut C,
        name: &str,
        build: impl FnOnce(&mut Form<C>, &mut C),
        uss: Option<&str>,
        height: f32,
        width: f32,
    ) {
        if self.host.is_none() {
            let host = UiHost::new(name);
            if let Some(uss) = uss {
                host.panel().add_theme_sheet(StyleSheet::parse(uss, &format!("builtin:{name}.uss")));
            }
            host.root().add_class("ed-window");
            let mut form = Form::new(host.root());
            build(&mut form, ctx);
            self.form = Some(form);
            self.host = Some(host);
        }
        let form = self.form.as_mut().expect("form");
        form.sync(ctx);
        self.host.as_mut().expect("host").draw(name, Vec2::new(width, height));
        self.form.as_mut().expect("form").apply(ctx);
    }
    pub fn host(&self) -> Option<&UiHost> {
        self.host.as_ref()
    }
    pub fn host_mut(&mut self) -> Option<&mut UiHost> {
        self.host.as_mut()
    }
    pub fn form(&mut self) -> Option<&mut Form<C>> {
        self.form.as_mut()
    }
    pub fn reset(&mut self) {
        self.form = None;
        self.host = None;
    }
}
