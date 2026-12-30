//! The panel: owns a tree of elements, restyles, lays out, paints, dispatches input, keeps focus, schedules
//! callbacks and polls data bindings (UIToolkit.h `Panel`, UITKElement.cpp).

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::ops::Deref;
use std::rc::{Rc, Weak};
use std::sync::Arc;

use zengine_assets::Texture;
use zengine_core::Json;
use zengine_math::Vec2;

use super::element::{
    Element, MatchedCallbacks, Node, NodeData, VisualElement, geometry_trickle_used, node_of, try_node, try_with_node,
    with_node,
};
use super::events::{BindingSource, Event, EventType, Key, PickingMode, modifiers};
use super::geometry::{Affine, Rect};
use super::layout::{Placed, calculate_layout};
use super::paint::{DrawList, Painter, paint_element};
use super::style::{
    ComputedStyle, Cursor, Prop, StyleScratch, StyleSheet, affects_layout, affects_transform, compute_style_ex,
    ease_value, get_animatable, layout_differs, prop_name, pseudo, set_animatable, transform_differs,
};
use super::util::fmt_g;

pub(crate) type ScheduledFn = Rc<dyn Fn()>;

struct Scheduled {
    id: i32,
    owner: Option<Element>,
    f: ScheduledFn,
    due: f64,
    interval: f32,
}

struct Binding {
    root: Element,
    source: Rc<dyn BindingSource>,
    last: HashMap<Element, Json>,
    /// Cached `(element, binding_path)` pairs for `root`, rebuilt only when `structure_version` changes.
    fields_version: u64,
    fields: Vec<(Element, String)>,
}

struct State {
    size: Vec2,
    theme: Vec<Rc<StyleSheet>>,
    time: f64,
    style_dirty: bool,
    layout_dirty: bool,
    /// Full tree transform update requested.
    transform_dirty: bool,
    /// Subtree roots whose transforms changed (e.g. scroll offset) so `update_transforms` skips untouched subtrees.
    transform_dirty_roots: Vec<Element>,
    repaint: bool,
    live_content: bool,
    layout_passes: i32,
    style_passes: i32,
    paint_passes: i32,
    hovered: Option<Element>,
    focused: Option<Element>,
    capture: Option<Element>,
    pressed: Option<Element>,
    pointer: Vec2,
    hover_since: f64,
    scheduled: Vec<Scheduled>,
    next_scheduled: i32,
    bindings: Vec<Binding>,
    geometry_changed: Vec<Element>,
    /// Elements with transitions in flight.
    animating: Vec<Element>,
    /// `text_scale` of the kept layout results (text is measured in atlas pixels).
    layout_text_scale: f32,
    structure_version: u64,
    /// Painted bounds kept on the elements are valid for this value; bumped when something may have changed the
    /// picture without saying which element (clicks, keys, scheduled callbacks).
    ink_epoch: u64,
}

type ClipboardGet = Rc<dyn Fn() -> String>;
type ClipboardSet = Rc<dyn Fn(&str)>;
type TextureLoader = Rc<dyn Fn(&str) -> Option<Arc<Texture>>>;

/// The shared part of a panel: what elements reach through `Element::panel()`. Owned by a [`Panel`].
pub struct PanelInner {
    me: Weak<PanelInner>,
    root: Element,
    overlay: Element,
    editor: bool,
    st: RefCell<State>,
    /// Physical pixels per logical pixel.
    pub scale: Cell<f32>,
    render_scale: Cell<f32>,
    /// Where popups (menus, dropdown lists) may go, in panel coordinates; empty: the panel. Hosts whose popups can
    /// leave the panel (editor toolbars, docked windows) set a larger area, e.g. the whole window.
    pub popup_area: Cell<Rect>,
    get_clipboard: RefCell<Option<ClipboardGet>>,
    set_clipboard: RefCell<Option<ClipboardSet>>,
    load_texture: RefCell<Option<TextureLoader>>,
    /// Debugging (UI Toolkit Debugger).
    pub debug_name: RefCell<String>,
}

/// A panel (C++ `uitk::Panel`). Dropping it destroys its elements.
pub struct Panel {
    inner: Rc<PanelInner>,
}

thread_local! {
    static PANELS: RefCell<Vec<Weak<PanelInner>>> = const { RefCell::new(Vec::new()) };
}

/// Every live panel of this thread (UI Toolkit Debugger).
pub fn all_panels() -> Vec<Rc<PanelInner>> {
    PANELS.with(|p| p.borrow().iter().filter_map(Weak::upgrade).collect())
}

impl Deref for Panel {
    type Target = PanelInner;
    fn deref(&self) -> &PanelInner {
        &self.inner
    }
}

impl Default for Panel {
    fn default() -> Self {
        Self::new(false)
    }
}

impl Panel {
    pub fn new(editor_panel: bool) -> Panel {
        let root = VisualElement::new().into_handle().el();
        let overlay = VisualElement::new().into_handle().el();
        let inner = Rc::new_cyclic(|me| PanelInner {
            me: me.clone(),
            root,
            overlay,
            editor: editor_panel,
            st: RefCell::new(State {
                size: Vec2::new(800.0, 600.0),
                theme: Vec::new(),
                time: 0.0,
                style_dirty: true,
                layout_dirty: true,
                transform_dirty: false,
                transform_dirty_roots: Vec::new(),
                repaint: true,
                live_content: false,
                layout_passes: 0,
                style_passes: 0,
                paint_passes: 0,
                hovered: None,
                focused: None,
                capture: None,
                pressed: None,
                pointer: Vec2::default(),
                hover_since: 0.0,
                scheduled: Vec::new(),
                next_scheduled: 1,
                bindings: Vec::new(),
                geometry_changed: Vec::new(),
                animating: Vec::new(),
                layout_text_scale: 0.0,
                structure_version: 1,
                ink_epoch: 1,
            }),
            scale: Cell::new(1.0),
            render_scale: Cell::new(1.0),
            popup_area: Cell::new(Rect::default()),
            get_clipboard: RefCell::new(None),
            set_clipboard: RefCell::new(None),
            load_texture: RefCell::new(None),
            debug_name: RefCell::new(String::new()),
        });
        PANELS.with(|p| p.borrow_mut().push(Rc::downgrade(&inner)));
        root.set_name("root");
        root.add_class(if editor_panel { "unity-editor-panel" } else { "unity-runtime-panel" });
        root.add_class("unity-panel");
        root.set_pseudo(pseudo::ROOT, true);
        overlay.set_name("overlay");
        overlay.set_picking_mode(PickingMode::Ignore);
        overlay.set_pseudo(pseudo::ROOT, true);
        overlay.add_class("unity-panel");
        overlay.add_class("unity-panel-overlay");
        overlay.add_class(if editor_panel { "unity-editor-panel" } else { "unity-runtime-panel" });
        root.set_panel(Some(&inner));
        overlay.set_panel(Some(&inner));
        let size = inner.st.borrow().size;
        inner.set_size(size.x, size.y);
        Panel { inner }
    }

    /// The shared panel (what elements see).
    pub fn inner(&self) -> &Rc<PanelInner> {
        &self.inner
    }
    /// Whether `p` is this panel.
    pub fn is(&self, p: &Rc<PanelInner>) -> bool {
        Rc::ptr_eq(&self.inner, p)
    }
}

impl Drop for Panel {
    fn drop(&mut self) {
        let _ =
            PANELS.try_with(|p| p.borrow_mut().retain(|w| w.upgrade().is_some_and(|x| !Rc::ptr_eq(&x, &self.inner))));
        {
            let mut st = self.inner.st.borrow_mut();
            st.hovered = None;
            st.focused = None;
            st.capture = None;
            st.pressed = None;
        }
        let bindings = std::mem::take(&mut self.inner.st.borrow_mut().bindings);
        let scheduled = std::mem::take(&mut self.inner.st.borrow_mut().scheduled);
        drop(bindings);
        drop(scheduled);
        // Elements must not call back into a half-destroyed panel.
        for r in [self.inner.root, self.inner.overlay] {
            if r.is_alive() {
                r.visit(&mut |e| {
                    if let Some(n) = try_node(e.handle()) {
                        n.d.borrow_mut().panel = Weak::new();
                    }
                });
            }
        }
        drop(super::element::Owned::from_handle(self.inner.root));
        drop(super::element::Owned::from_handle(self.inner.overlay));
    }
}

fn bubbles(t: EventType) -> bool {
    !matches!(
        t,
        EventType::PointerEnter
            | EventType::PointerLeave
            | EventType::AttachToPanel
            | EventType::DetachFromPanel
            | EventType::GeometryChanged
    )
}

fn is_input(t: EventType) -> bool {
    matches!(
        t,
        EventType::PointerDown
            | EventType::PointerUp
            | EventType::Click
            | EventType::Wheel
            | EventType::KeyDown
            | EventType::KeyUp
            | EventType::TextInput
            | EventType::ContextClick
            | EventType::Submit
            | EventType::DragUpdated
            | EventType::DragPerform
    )
}

fn inherited_differ(a: &ComputedStyle, b: &ComputedStyle) -> bool {
    a.color != b.color
        || a.font_size != b.font_size
        || a.font != b.font
        || a.font_style != b.font_style
        || a.text_align != b.text_align
        || a.no_wrap != b.no_wrap
        || a.letter_spacing != b.letter_spacing
        || a.hidden != b.hidden
        || match (&a.variables, &b.variables) {
            (None, None) => false,
            (Some(x), Some(y)) => !Rc::ptr_eq(x, y),
            _ => true,
        }
}

fn transition_matches(name: &str, p: Prop) -> bool {
    let pn = prop_name(p);
    if name == "all" || name == pn {
        return true;
    }
    match name {
        "margin" | "padding" => pn.starts_with(&format!("{name}-")),
        "border-color" => pn.starts_with("border-") && pn.ends_with("-color"),
        "border-width" => pn.starts_with("border-") && pn.ends_with("-width"),
        "border-radius" => pn.starts_with("border-") && pn.ends_with("-radius"),
        _ => false,
    }
}

impl PanelInner {
    pub fn root(&self) -> Element {
        self.root
    }
    /// Popups and menus, above the root.
    pub fn overlay(&self) -> Element {
        self.overlay
    }
    pub fn is_editor_panel(&self) -> bool {
        self.editor
    }
    /// Logical pixels.
    pub fn set_size(&self, w: f32, h: f32) {
        self.st.borrow_mut().size = Vec2::new(w, h);
        // The document owns the remaining inline declarations, including layout and background.
        self.root.set_style("width", &format!("{}px", fmt_g(w as f64)));
        self.root.set_style("height", &format!("{}px", fmt_g(h as f64)));
        self.overlay.set_inline_style(&format!(
            "position: absolute; left: 0; top: 0; width: {}px; height: {}px",
            fmt_g(w as f64),
            fmt_g(h as f64)
        ));
        self.request_layout();
    }
    pub fn size(&self) -> Vec2 {
        self.st.borrow().size
    }
    /// Where popups may go: `popup_area`, or the panel when it is empty.
    pub fn popup_area(&self) -> Rect {
        let a = self.popup_area.get();
        if a.w > 0.0 && a.h > 0.0 {
            a
        } else {
            let s = self.size();
            Rect::new(0.0, 0.0, s.x, s.y)
        }
    }
    /// Device pixels per drawn unit when the host stretches the painted panel (the editor's UI scale): text
    /// atlases are rasterized at `scale * render_scale` and glyphs snap to that pixel grid. 1: drawn 1:1.
    pub fn render_scale(&self) -> f32 {
        self.render_scale.get()
    }
    pub fn set_render_scale(&self, s: f32) {
        if s > 0.0 && s != self.render_scale.get() {
            self.render_scale.set(s);
            self.mark_all_dirty();
        }
    }
    pub fn text_scale(&self) -> f32 {
        self.scale.get() * self.render_scale.get()
    }
    pub fn add_theme_sheet(&self, s: Rc<StyleSheet>) {
        self.st.borrow_mut().theme.push(s);
        self.mark_all_dirty();
    }
    pub fn clear_theme_sheets(&self) {
        self.st.borrow_mut().theme.clear();
        self.mark_all_dirty();
    }
    pub fn theme_sheets(&self) -> Vec<Rc<StyleSheet>> {
        self.st.borrow().theme.clone()
    }
    pub fn time(&self) -> f64 {
        self.st.borrow().time
    }

    pub fn set_get_clipboard(&self, f: impl Fn() -> String + 'static) {
        *self.get_clipboard.borrow_mut() = Some(Rc::new(f));
    }
    pub fn set_set_clipboard(&self, f: impl Fn(&str) + 'static) {
        *self.set_clipboard.borrow_mut() = Some(Rc::new(f));
    }
    /// Resolves url()/resource() paths of styles and images to textures.
    pub fn set_load_texture(&self, f: impl Fn(&str) -> Option<Arc<Texture>> + 'static) {
        *self.load_texture.borrow_mut() = Some(Rc::new(f));
    }
    pub fn has_get_clipboard(&self) -> bool {
        self.get_clipboard.borrow().is_some()
    }
    pub fn has_set_clipboard(&self) -> bool {
        self.set_clipboard.borrow().is_some()
    }
    pub fn get_clipboard(&self) -> Option<String> {
        let f = self.get_clipboard.borrow().clone();
        f.map(|f| f())
    }
    pub fn set_clipboard(&self, s: &str) {
        let f = self.set_clipboard.borrow().clone();
        if let Some(f) = f {
            f(s);
        }
    }
    pub fn load_texture(&self, path: &str) -> Option<Arc<Texture>> {
        let f = self.load_texture.borrow().clone();
        f.and_then(|f| f(path))
    }

    pub fn needs_repaint(&self) -> bool {
        self.st.borrow().repaint
    }
    /// The last paint drew an element with live content (its picture can change without the panel being marked
    /// dirty).
    pub fn has_live_content(&self) -> bool {
        self.st.borrow().live_content
    }
    pub(crate) fn note_live_content(&self) {
        self.st.borrow_mut().live_content = true;
    }
    /// A counter bumped on hierarchy changes.
    pub fn structure_version(&self) -> u64 {
        self.st.borrow().structure_version
    }
    pub fn bump_structure(&self) {
        self.st.borrow_mut().structure_version += 1;
    }
    pub fn layout_passes(&self) -> i32 {
        self.st.borrow().layout_passes
    }
    pub fn style_passes(&self) -> i32 {
        self.st.borrow().style_passes
    }
    pub fn paint_passes(&self) -> i32 {
        self.st.borrow().paint_passes
    }
    pub fn request_layout(&self) {
        let mut st = self.st.borrow_mut();
        st.layout_dirty = true;
        st.repaint = true;
    }
    /// Repaints everything on the next paint (no subtree is skipped by its kept bounds).
    pub fn request_repaint(&self) {
        let mut st = self.st.borrow_mut();
        st.repaint = true;
        st.ink_epoch += 1;
    }
    /// An element asked for a repaint (and dropped its kept bounds itself).
    pub(crate) fn note_repaint(&self) {
        self.st.borrow_mut().repaint = true;
    }
    /// World transforms changed across the panel: recomputed on the next update.
    pub fn request_transforms(&self) {
        let mut st = self.st.borrow_mut();
        st.transform_dirty = true;
        st.transform_dirty_roots.clear();
        st.repaint = true;
    }
    /// World transform changed on a single subtree (e.g. scroll offset): only that subtree is updated.
    pub(crate) fn request_transform_subtree(&self, root: Element) {
        let mut st = self.st.borrow_mut();
        if !st.transform_dirty && !st.transform_dirty_roots.contains(&root) {
            st.transform_dirty_roots.push(root);
        }
        st.repaint = true;
    }
    pub fn request_style(&self) {
        let mut st = self.st.borrow_mut();
        st.style_dirty = true;
        st.repaint = true;
    }
    pub fn mark_all_dirty(&self) {
        self.root.mark_dirty_style();
        self.overlay.mark_dirty_style();
        self.request_style();
        self.invalidate_all_layout();
        self.request_repaint();
    }
    /// Drops every kept measurement and layout result.
    fn invalidate_all_layout(&self) {
        for r in [self.root, self.overlay] {
            r.visit_live(&mut |e| {
                let node = node_of(e);
                let mut d = node.d.borrow_mut();
                d.measure_cache.clear();
                d.flex.dirty = true;
            });
        }
        self.request_layout();
        self.request_repaint();
    }

    // -------------------------------------------------------------- scheduling

    /// Runs `f` after `delay_ms`, then every `interval_ms` (0 = once). `owner`: removed with it.
    pub fn add_scheduled(&self, owner: Option<Element>, f: ScheduledFn, delay_ms: i32, interval_ms: i32) -> i32 {
        let mut st = self.st.borrow_mut();
        let id = st.next_scheduled;
        st.next_scheduled += 1;
        let due = st.time + delay_ms as f64 / 1000.0;
        st.scheduled.push(Scheduled { id, owner, f, due, interval: interval_ms as f32 / 1000.0 });
        id
    }
    pub fn remove_scheduled(&self, id: i32) {
        self.st.borrow_mut().scheduled.retain(|s| s.id != id);
    }

    // -------------------------------------------------------------- element notifications

    /// Whether `x` is alive and still attached to this panel (O(1) slab check).
    fn owns_element(&self, x: Element) -> bool {
        try_with_node(x.handle(), |n| std::ptr::eq(n.d.borrow().panel.as_ptr(), self.me.as_ptr())).unwrap_or(false)
    }

    /// Shared cleanup for detached subtrees matching `pred`.
    fn detach_matching(&self, pred: impl Fn(Element) -> bool) {
        let inside = |x: Option<Element>| x.is_some_and(&pred);
        // Collected before borrowing the state: `pred` may inspect element parents.
        let (hov, foc, cap, pre, owners, roots, lasts, geo, tr_roots) = {
            let st = self.st.borrow();
            (
                st.hovered,
                st.focused,
                st.capture,
                st.pressed,
                st.scheduled.iter().map(|s| s.owner).collect::<Vec<_>>(),
                st.bindings.iter().map(|b| b.root).collect::<Vec<_>>(),
                st.bindings.iter().map(|b| b.last.keys().copied().collect::<Vec<_>>()).collect::<Vec<_>>(),
                st.geometry_changed.clone(),
                st.transform_dirty_roots.clone(),
            )
        };
        let (hov, foc, cap, pre) = (inside(hov), inside(foc), inside(cap), inside(pre));
        let drop_owner: Vec<bool> = owners.iter().map(|o| inside(*o)).collect();
        let drop_root: Vec<bool> = roots.iter().map(|r| inside(Some(*r))).collect();
        let drop_last: Vec<Vec<Element>> =
            lasts.iter().map(|l| l.iter().copied().filter(|x| inside(Some(*x))).collect()).collect();
        let keep_geo: Vec<Element> = geo.into_iter().filter(|x| !inside(Some(*x))).collect();
        let keep_tr: Vec<Element> = tr_roots.into_iter().filter(|x| !inside(Some(*x))).collect();
        let mut st = self.st.borrow_mut();
        if hov {
            st.hovered = None;
        }
        if foc {
            st.focused = None;
        }
        if cap {
            st.capture = None;
        }
        if pre {
            st.pressed = None;
        }
        let mut k = 0;
        st.scheduled.retain(|_| {
            k += 1;
            !drop_owner.get(k - 1).copied().unwrap_or(false)
        });
        for (b, gone) in st.bindings.iter_mut().zip(&drop_last) {
            for x in gone {
                b.last.remove(x);
            }
        }
        let mut k = 0;
        st.bindings.retain(|_| {
            k += 1;
            !drop_root.get(k - 1).copied().unwrap_or(false)
        });
        st.geometry_changed = keep_geo;
        st.transform_dirty_roots = keep_tr;
        st.layout_dirty = true;
        st.repaint = true;
    }

    /// An element (and its subtree) left the panel.
    pub fn element_detached(&self, e: Element) {
        self.detach_matching(|x| x == e || (x.is_alive() && e.is_ancestor_of(x)));
    }

    /// All children of `parent` (and their subtrees) left the panel in a single batch (`Element::clear`).
    pub(crate) fn children_detached(&self, parent: Element) {
        self.detach_matching(|x| x != parent && !self.owns_element(x) && x.is_alive() && parent.is_ancestor_of(x));
    }

    pub fn queue_geometry_changed(&self, e: Element) {
        self.st.borrow_mut().geometry_changed.push(e);
    }

    // -------------------------------------------------------------- update: style, transitions, layout

    fn restyle(&self) {
        {
            // Cleared first: restyle callbacks that dirty other elements ask for another pass.
            let mut st = self.st.borrow_mut();
            st.style_passes += 1;
            st.style_dirty = false;
        }
        let mut sheets = self.theme_sheets();
        let mut scratch = StyleScratch::default();
        let mut ancestors = Vec::new();
        self.restyle_rec(self.root, None, false, false, &mut sheets, &mut ancestors, &mut scratch);
        self.restyle_rec(self.overlay, None, false, false, &mut sheets, &mut ancestors, &mut scratch);
    }

    /// Restyles the dirty elements under `e`. `force`: the parent's inherited properties changed;
    /// `parent_changed`: the parent's style changed (for children that `inherit` other properties). Returns whether
    /// a style in the subtree changed (its painted bounds are dropped).
    #[allow(clippy::too_many_arguments)]
    fn restyle_rec(
        &self,
        e: Element,
        parent: Option<&Rc<ComputedStyle>>,
        force: bool,
        parent_changed: bool,
        sheets: &mut Vec<Rc<StyleSheet>>,
        ancestors: &mut Vec<Rc<Node>>,
        scratch: &mut StyleScratch,
    ) -> bool {
        let node = node_of(e);
        let (dirty, child_dirty) = {
            let d = node.d.borrow();
            (force || d.style_dirty || (parent_changed && d.style_uses_parent), d.child_style_dirty)
        };
        if !dirty && !child_dirty {
            return false;
        }
        let mut repaint = false;
        let n = sheets.len();
        sheets.extend(node.d.borrow().sheets.iter().cloned());
        let mut force_children = false;
        let mut old_style = None;
        if dirty {
            let old = node.d.borrow().style.clone();
            let (mut target_rc, uses_parent) = compute_style_ex(e, parent, sheets, Some(ancestors), scratch);
            // Same custom properties: keep sharing them (a new map would restyle the whole subtree).
            if let (Some(a), Some(b)) = (&old.variables, &target_rc.variables)
                && !Rc::ptr_eq(a, b)
                && a == b
            {
                Rc::make_mut(&mut target_rc).variables = Some(a.clone());
            }
            let (has_style, time) = (node.d.borrow().has_style, self.time());
            let animated =
                has_style && (!target_rc.transition_property.is_empty() || !node.d.borrow().transitions.is_empty());
            if animated {
                let target = Rc::make_mut(&mut target_rc);
                // Transitions: animate the properties listed in the new style that changed.
                let mut transitions = std::mem::take(&mut node.d.borrow_mut().transitions);
                for pi in 0..Prop::COUNT {
                    let Some(p) = Prop::from_index(pi) else { continue };
                    let Some(to) = get_animatable(target, p) else { continue };
                    let running = transitions.iter().position(|t| t.prop == p);
                    if let Some(ri) = running
                        && transitions[ri].to == to
                    {
                        // Keep animating towards the same target.
                        if let Some(cur) = get_animatable(&old, p) {
                            set_animatable(target, p, &cur);
                        }
                        continue;
                    }
                    let from = get_animatable(&old, p);
                    let Some(from) = from.filter(|f| *f != to) else {
                        if let Some(ri) = running {
                            transitions.remove(ri);
                        }
                        continue;
                    };
                    let ti = target.transition_property.iter().rposition(|name| transition_matches(name, p));
                    let Some(ti) = ti else {
                        if let Some(ri) = running {
                            transitions.remove(ri);
                        }
                        continue;
                    };
                    let pick = |v: &Vec<f32>| if v.is_empty() { 0.0 } else { v[ti % v.len()] };
                    let dur = pick(&target.transition_duration);
                    if dur <= 0.0 {
                        if let Some(ri) = running {
                            transitions.remove(ri);
                        }
                        continue;
                    }
                    let t = super::element::Transition {
                        prop: p,
                        from,
                        to,
                        start: time,
                        duration: dur,
                        delay: pick(&target.transition_delay),
                        ease: if target.transition_ease.is_empty() {
                            super::style::Ease::Ease
                        } else {
                            target.transition_ease[ti % target.transition_ease.len()]
                        },
                    };
                    match running {
                        Some(ri) => transitions[ri] = t,
                        None => transitions.push(t),
                    }
                    set_animatable(target, p, &from);
                }
                let running = !transitions.is_empty();
                node.d.borrow_mut().transitions = transitions;
                if running {
                    let mut st = self.st.borrow_mut();
                    if !st.animating.contains(&e) {
                        st.animating.push(e);
                    }
                }
            }
            force_children = !has_style || inherited_differ(&old, &target_rc);
            let relayout = !has_style || layout_differs(&old, &target_rc);
            let moved = transform_differs(&old, &target_rc);
            // Restyled: its painted bounds go (comparing the whole style costs more than painting it once).
            repaint = true;
            {
                let mut d = node.d.borrow_mut();
                d.style = target_rc;
                d.has_style = true;
                d.style_dirty = false;
                d.style_uses_parent = uses_parent;
                if relayout {
                    d.measure_cache.clear();
                }
            }
            if relayout {
                e.invalidate_layout();
            }
            node.kind.on_style_resolved(e);
            {
                let mut st = self.st.borrow_mut();
                st.layout_dirty |= relayout;
                if moved && !st.transform_dirty && !st.transform_dirty_roots.contains(&e) {
                    st.transform_dirty_roots.push(e);
                }
            }
            old_style = Some(old);
        }
        node.d.borrow_mut().child_style_dirty = false;
        let style = node.d.borrow().style.clone();
        // Whether the style changed at all, for children that inherit non-inherited properties (rare).
        let mut changed: Option<bool> = None;
        ancestors.push(node.clone());
        let mut i = 0;
        loop {
            let c = node.d.borrow().children.get(i).copied();
            let Some(c) = c else { break };
            i += 1;
            let uses_parent = with_node(c, |n| n.d.borrow().style_uses_parent);
            let parent_changed =
                uses_parent && *changed.get_or_insert_with(|| old_style.as_ref().is_some_and(|o| **o != *style));
            repaint |= self.restyle_rec(c, Some(&style), force_children, parent_changed, sheets, ancestors, scratch);
        }
        ancestors.pop();
        sheets.truncate(n);
        if repaint {
            node.d.borrow_mut().ink_epoch = 0;
        }
        repaint
    }

    /// The element's transform relative to its parent: layout position, style transform, scroll offset.
    fn local_transform(d: &NodeData) -> Affine {
        let (r, s) = (d.layout, &d.style);
        let mut local = Affine::translate(r.x, r.y);
        let tx = s.translate[0].resolve(r.w);
        let ty = s.translate[1].resolve(r.h);
        if s.rotate != 0.0 || s.scale.x != 1.0 || s.scale.y != 1.0 {
            let ox = s.origin[0].resolve(r.w);
            let oy = s.origin[1].resolve(r.h);
            local = local
                * Affine::translate(ox + tx, oy + ty)
                * Affine::rotate(s.rotate)
                * Affine::scale(s.scale.x, s.scale.y)
                * Affine::translate(-ox, -oy);
        } else if tx != 0.0 || ty != 0.0 {
            local = local * Affine::translate(tx, ty);
        }
        let et = d.extra_translate;
        if et.x != 0.0 || et.y != 0.0 {
            local = local * Affine::translate(et.x, et.y);
        }
        local
    }

    /// Takes the results of a layout pass; elements whose boxes changed (and their ancestors) lose their painted
    /// bounds. Returns whether any element's box changed.
    fn read_layout(&self, root: Element, placed: &[Placed]) -> bool {
        let mut worlds: Vec<Affine> = Vec::with_capacity(placed.len());
        let mut changed_in = vec![false; placed.len()];
        // Children of each entry seen so far (entries are in pre-order, siblings in child order).
        let mut seen = vec![0usize; placed.len()];
        let trickle = geometry_trickle_used();
        let mut any_changed = false;
        let mut notify = Vec::new();
        for (i, p) in placed.iter().enumerate() {
            let (e, parent_world) = match p.parent {
                usize::MAX => (root, Affine::IDENTITY),
                k => {
                    let c = placed[k].node.d.borrow().children[seen[k]];
                    seen[k] += 1;
                    (c, worlds[k])
                }
            };
            let (changed, pb_changed, moved, world, count, has_cb) = {
                let mut d = p.node.d.borrow_mut();
                let (changed, pb_changed) = (p.rect != d.layout, p.pb != d.pb);
                d.layout = p.rect;
                d.pb = p.pb;
                let old = d.world;
                d.world = parent_world * Self::local_transform(&d);
                let has_cb = changed && (trickle || d.callbacks.iter().any(|c| c.ty == EventType::GeometryChanged));
                (changed, pb_changed, d.world != old, d.world, d.children.len(), has_cb)
            };
            if changed {
                any_changed = true;
                if has_cb || p.node.kind.handles_geometry_changed() {
                    notify.push(e);
                }
            }
            // A kept subtree moves with its root.
            if p.kept && moved {
                for k in 0..count {
                    let c = p.node.d.borrow().children[k];
                    Self::update_world(c, world);
                }
            }
            changed_in[i] = changed || pb_changed;
            worlds.push(world);
        }
        if !notify.is_empty() {
            self.st.borrow_mut().geometry_changed.extend(notify);
        }
        for (i, p) in placed.iter().enumerate().rev() {
            if changed_in[i] {
                p.node.d.borrow_mut().ink_epoch = 0;
                if p.parent != usize::MAX {
                    changed_in[p.parent] = true;
                }
            }
        }
        any_changed
    }

    /// World transforms from the current layout (no layout pass).
    fn update_world(e: Element, parent_world: Affine) {
        let (world, count) = with_node(e, |node| {
            let mut d = node.d.borrow_mut();
            d.world = parent_world * Self::local_transform(&d);
            (d.world, d.children.len())
        });
        for i in 0..count {
            let c = with_node(e, |node| node.d.borrow().children[i]);
            Self::update_world(c, world);
        }
    }

    fn do_layout(&self) {
        let size = {
            let mut st = self.st.borrow_mut();
            st.layout_passes += 1;
            st.size
        };
        let mut any_changed = false;
        for r in [self.root, self.overlay] {
            let placed = calculate_layout(r, size.x, size.y);
            any_changed |= self.read_layout(r, &placed);
        }
        // Transforms changed inside subtrees the pass skipped.
        self.update_transforms();
        let changed = {
            let mut st = self.st.borrow_mut();
            st.layout_dirty = false;
            if any_changed {
                st.repaint = true;
            }
            std::mem::take(&mut st.geometry_changed)
        };
        if !changed.is_empty() {
            self.st.borrow_mut().repaint = true;
        }
        for e in changed {
            if !e.is_alive() {
                continue;
            }
            let mut ev = Event::new(EventType::GeometryChanged);
            if e.has_callback(EventType::GeometryChanged) || geometry_trickle_used() {
                e.send_event(&mut ev);
            } else {
                // Nobody listens (the event does not bubble): only the element's default action.
                ev.target = Some(e);
                ev.current_target = Some(e);
                ev.phase = 2;
                ev.local_position = e.world_to_local(ev.position);
                e.handle_event(&mut ev);
            }
        }
    }

    /// Runs scheduled items and transitions, restyles and lays out what changed. `dt` in seconds.
    pub fn update(&self, dt: f32) {
        self.st.borrow_mut().time += dt as f64;
        // Scheduled callbacks (may add or remove items).
        let due: Vec<i32> = {
            let st = self.st.borrow();
            st.scheduled.iter().filter(|s| s.due <= st.time).map(|s| s.id).collect()
        };
        for id in due {
            let f = {
                let mut st = self.st.borrow_mut();
                let time = st.time;
                let Some(i) = st.scheduled.iter().position(|s| s.id == id) else { continue };
                let f = st.scheduled[i].f.clone();
                if st.scheduled[i].interval > 0.0 {
                    let interval = st.scheduled[i].interval;
                    st.scheduled[i].due = time + interval as f64;
                } else {
                    st.scheduled.remove(i);
                }
                f
            };
            f();
        }
        self.poll_bindings();
        let ts = self.text_scale();
        if self.st.borrow().layout_text_scale != ts {
            self.st.borrow_mut().layout_text_scale = ts;
            self.invalidate_all_layout();
        }
        for _ in 0..3 {
            if !self.st.borrow().style_dirty {
                break;
            }
            self.restyle();
        }
        // Transitions.
        let time = self.time();
        let animating = std::mem::take(&mut self.st.borrow_mut().animating);
        let mut still = Vec::with_capacity(animating.len());
        for e in animating {
            let Some(node) = try_node(e.handle()) else { continue };
            if node.d.borrow().transitions.is_empty() || !std::ptr::eq(node.d.borrow().panel.as_ptr(), self.me.as_ptr())
            {
                continue;
            }
            let (mut layout, mut moved) = (false, false);
            {
                let mut d = node.d.borrow_mut();
                let mut transitions = std::mem::take(&mut d.transitions);
                let style = Rc::make_mut(&mut d.style);
                transitions.retain(|tr| {
                    let t = if dt > 0.0 || tr.duration > 0.0 {
                        ((time - tr.start - tr.delay as f64) / tr.duration as f64) as f32
                    } else {
                        1.0
                    };
                    let k = ease_value(tr.ease, t.max(0.0));
                    let v: [f32; 4] = std::array::from_fn(|i| tr.from[i] + (tr.to[i] - tr.from[i]) * k);
                    set_animatable(style, tr.prop, &v);
                    layout |= affects_layout(tr.prop);
                    moved |= affects_transform(tr.prop);
                    t < 1.0
                });
                if !transitions.is_empty() {
                    still.push(e);
                }
                d.transitions = transitions;
                if layout {
                    d.measure_cache.clear();
                }
            }
            if layout {
                e.invalidate_layout();
            }
            e.invalidate_ink();
            let mut st = self.st.borrow_mut();
            st.layout_dirty |= layout;
            if moved && !st.transform_dirty && !st.transform_dirty_roots.contains(&e) {
                st.transform_dirty_roots.push(e);
            }
            st.repaint = true;
        }
        self.st.borrow_mut().animating.extend(still);
        for _ in 0..3 {
            let (style_dirty, layout_dirty) = {
                let st = self.st.borrow();
                (st.style_dirty, st.layout_dirty)
            };
            if !style_dirty && !layout_dirty {
                break;
            }
            if style_dirty {
                self.restyle();
            }
            if self.st.borrow().layout_dirty {
                self.do_layout();
            }
        }
        self.update_transforms();
    }

    fn update_transforms(&self) {
        let (full, roots) = {
            let mut st = self.st.borrow_mut();
            let full = std::mem::take(&mut st.transform_dirty);
            let roots = std::mem::take(&mut st.transform_dirty_roots);
            (full, roots)
        };
        if full {
            Self::update_world(self.root, Affine::IDENTITY);
            Self::update_world(self.overlay, Affine::IDENTITY);
            return;
        }
        if roots.is_empty() {
            return;
        }
        let multi = roots.len() > 1;
        for &e in &roots {
            if !e.is_alive() {
                continue;
            }
            // Skip descendants whose ancestor is also queued (ancestor's walk updates them first).
            if multi && roots.iter().any(|&other| other != e && other.is_alive() && other.is_ancestor_of(e)) {
                continue;
            }
            let parent_world = e.parent().map_or(Affine::IDENTITY, |p| p.world_transform());
            Self::update_world(e, parent_world);
        }
    }

    fn painter_pass(&self, out: &mut DrawList, roots: &[Element], reset_live: bool) {
        out.clear();
        {
            let mut st = self.st.borrow_mut();
            st.paint_passes += 1;
            if reset_live {
                st.live_content = false;
            }
        }
        let mut p = Painter::new(out);
        p.pixel_ratio = self.render_scale.get();
        p.ink_epoch = self.st.borrow().ink_epoch;
        for &r in roots {
            paint_element(r, &mut p);
        }
    }

    pub fn paint(&self, out: &mut DrawList) {
        self.painter_pass(out, &[self.root, self.overlay], true);
        self.st.borrow_mut().repaint = false;
    }
    /// The tree without the popups (hosts that draw their own content between the two: IMGUIContainers).
    pub fn paint_root(&self, out: &mut DrawList) {
        self.painter_pass(out, &[self.root], true);
        self.st.borrow_mut().repaint = false;
    }
    pub fn paint_overlay(&self, out: &mut DrawList) {
        self.painter_pass(out, &[self.overlay], false);
    }

    // -------------------------------------------------------------- picking and dispatch

    fn pick_in(&self, e: Element, p: Vec2) -> Option<Element> {
        let node = node_of(e);
        let (display_none, overflow_hidden, hidden, layout, picking, world, count) = {
            let d = node.d.borrow();
            let s = &d.style;
            (s.display_none, s.overflow_hidden, s.hidden, d.layout, d.picking_mode, d.world, d.children.len())
        };
        if display_none {
            return None;
        }
        let l = world.inverse().apply(p);
        let inside = l.x >= 0.0 && l.y >= 0.0 && l.x < layout.w && l.y < layout.h;
        if overflow_hidden && !inside {
            return None;
        }
        for i in (0..count).rev() {
            let c = node.d.borrow().children.get(i).copied();
            if let Some(hit) = c.and_then(|c| self.pick_in(c, p)) {
                return Some(hit);
            }
        }
        (inside && !hidden && picking == PickingMode::Position).then_some(e)
    }

    pub fn pick(&self, p: Vec2) -> Option<Element> {
        self.pick_in(self.overlay, p).or_else(|| self.pick_in(self.root, p))
    }

    /// Dispatches `ev` to `ev.target`: trickle-down callbacks, target, default action, bubble-up.
    pub fn dispatch(&self, ev: &mut Event) {
        let Some(target) = ev.target else { return };
        if !target.is_alive() {
            return;
        }
        let mut path = Vec::new();
        let mut a = Some(target);
        while let Some(x) = a {
            path.push(x);
            a = x.parent();
        }
        path.reverse(); // root .. target
        let input = is_input(ev.ty);
        let invoke = |el: Element, trickle: bool, ev: &mut Event| {
            if !el.is_alive() || (input && !el.enabled_in_hierarchy()) {
                return;
            }
            // Avoid cloning `Vec<Callback>` when no callbacks match (the common case on PointerMove).
            match el.matching_callbacks(ev.ty, trickle) {
                MatchedCallbacks::None => {}
                MatchedCallbacks::One(f) => {
                    ev.current_target = Some(el);
                    ev.local_position = el.world_to_local(ev.position);
                    f(ev);
                }
                MatchedCallbacks::Many(cbs) => {
                    ev.current_target = Some(el);
                    ev.local_position = el.world_to_local(ev.position);
                    for f in cbs {
                        f(ev);
                        if ev.stopped {
                            break;
                        }
                    }
                }
            }
        };
        // Trickle down (ancestors), then the target, then bubble up.
        for &el in &path[..path.len() - 1] {
            if ev.stopped {
                break;
            }
            ev.phase = 1;
            invoke(el, true, ev);
        }
        if !ev.stopped {
            ev.phase = 2;
            invoke(target, true, ev);
            if !ev.stopped {
                invoke(target, false, ev);
            }
        }
        if !ev.default_prevented && target.is_alive() && !(input && !target.enabled_in_hierarchy()) {
            ev.current_target = Some(target);
            ev.local_position = target.world_to_local(ev.position);
            target.handle_event(ev);
        }
        if bubbles(ev.ty) {
            for &el in path[..path.len() - 1].iter().rev() {
                if ev.stopped {
                    break;
                }
                ev.phase = 3;
                invoke(el, false, ev);
                if !ev.stopped && !ev.default_prevented && el.is_alive() && !(input && !el.enabled_in_hierarchy()) {
                    ev.current_target = Some(el);
                    ev.local_position = el.world_to_local(ev.position);
                    el.handle_event(ev);
                }
            }
        }
        // Pointer movement is the bulk of the events and rarely changes the picture: hover styles restyle (which
        // repaints) and handlers that draw from moving state mark the element dirty themselves. Other events repaint.
        // Clicks and keys may change what any element paints without saying so: nothing is skipped on the next paint.
        // A wheel scrolls (the moved content says so).
        if !matches!(ev.ty, EventType::PointerMove | EventType::PointerEnter | EventType::PointerLeave) {
            if ev.ty == EventType::Wheel {
                self.note_repaint();
            } else {
                self.request_repaint();
            }
        }
    }

    fn chain(e: Option<Element>) -> Vec<Element> {
        let mut out = Vec::new();
        let mut a = e.filter(|x| x.is_alive());
        while let Some(x) = a {
            out.push(x);
            a = x.parent();
        }
        out
    }

    fn update_hover(&self, p: Vec2, mods: u32) {
        let capture = self.st.borrow().capture;
        let hit = if capture.is_some() { capture } else { self.pick(p) };
        let hovered = self.st.borrow().hovered;
        if hit == hovered {
            return;
        }
        let old_chain = Self::chain(hovered);
        let new_chain = Self::chain(hit);
        for &a in &old_chain {
            if !new_chain.contains(&a) && a.is_alive() {
                a.set_pseudo(pseudo::HOVER, false);
                let mut ev = Event::new(EventType::PointerLeave);
                ev.position = p;
                ev.modifiers = mods;
                ev.target = Some(a);
                self.dispatch(&mut ev);
            }
        }
        for &a in new_chain.iter().rev() {
            if !old_chain.contains(&a) && a.is_alive() {
                a.set_pseudo(pseudo::HOVER, true);
                let mut ev = Event::new(EventType::PointerEnter);
                ev.position = p;
                ev.modifiers = mods;
                ev.target = Some(a);
                self.dispatch(&mut ev);
            }
        }
        let mut st = self.st.borrow_mut();
        st.hovered = hit;
        st.hover_since = st.time;
    }

    /// Input in panel (logical) coordinates. Returns true when the panel used the event.
    pub fn pointer_move(&self, p: Vec2, mods: u32) -> bool {
        let delta = {
            let mut st = self.st.borrow_mut();
            let d = Vec2::new(p.x - st.pointer.x, p.y - st.pointer.y);
            st.pointer = p;
            d
        };
        self.update_hover(p, mods);
        let target = {
            let st = self.st.borrow();
            st.capture.or(st.hovered)
        };
        let Some(target) = target else { return false };
        let mut e = Event::new(EventType::PointerMove);
        e.position = p;
        e.delta = delta;
        e.modifiers = mods;
        e.button = -1;
        e.target = Some(target);
        self.dispatch(&mut e);
        true
    }

    pub fn pointer_down(&self, p: Vec2, button: i32, click_count: i32, mods: u32) -> bool {
        self.st.borrow_mut().pointer = p;
        self.update_hover(p, mods);
        let target = {
            let st = self.st.borrow();
            st.capture.or(st.hovered)
        };
        let Some(target) = target else {
            self.set_focus(None);
            return false;
        };
        // Focus the first focusable element from the target upwards.
        let f = Self::chain(Some(target)).into_iter().find(|a| a.focusable() && a.enabled_in_hierarchy());
        if f != self.focused() {
            self.set_focus(f);
        }
        self.st.borrow_mut().pressed = Some(target);
        let mut e = Event::new(EventType::PointerDown);
        e.position = p;
        e.button = button;
        e.click_count = click_count;
        e.modifiers = mods;
        e.target = Some(target);
        self.dispatch(&mut e);
        if button == 1 {
            let mut c = Event::new(EventType::ContextClick);
            c.position = p;
            c.button = 1;
            c.modifiers = mods;
            c.target = Some(target);
            self.dispatch(&mut c);
        }
        true
    }

    pub fn pointer_up(&self, p: Vec2, button: i32, mods: u32) -> bool {
        self.st.borrow_mut().pointer = p;
        let capture = self.st.borrow().capture;
        let target = if capture.is_some() { capture } else { self.pick(p) };
        let pressed = self.st.borrow_mut().pressed.take();
        if let Some(t) = target {
            let mut e = Event::new(EventType::PointerUp);
            e.position = p;
            e.button = button;
            e.modifiers = mods;
            e.target = Some(t);
            self.dispatch(&mut e);
        }
        // Click: released over the pressed element (or inside it).
        let under = self.pick(p);
        if let (Some(pressed), Some(under)) = (pressed.filter(|x| x.is_alive()), under)
            && button == 0
            && (under == pressed || pressed.is_ancestor_of(under))
        {
            let mut c = Event::new(EventType::Click);
            c.position = p;
            c.button = button;
            c.modifiers = mods;
            c.target = Some(pressed);
            self.dispatch(&mut c);
        }
        self.update_hover(p, mods);
        target.is_some()
    }

    pub fn wheel(&self, p: Vec2, delta: Vec2, mods: u32) -> bool {
        let Some(target) = self.pick(p) else { return false };
        let mut e = Event::new(EventType::Wheel);
        e.position = p;
        e.delta = delta;
        e.modifiers = mods;
        e.target = Some(target);
        self.dispatch(&mut e);
        true
    }

    pub fn key_down(&self, key: Key, mods: u32) -> bool {
        let target = self.focused().unwrap_or(self.root);
        let mut e = Event::new(EventType::KeyDown);
        e.key = key;
        e.modifiers = mods;
        e.target = Some(target);
        e.position = self.pointer_position();
        self.dispatch(&mut e);
        if !e.default_prevented && !e.stopped && key == Key::Tab {
            self.focus_next(mods & modifiers::SHIFT != 0);
            return true;
        }
        self.focused().is_some() || e.stopped || e.default_prevented
    }

    pub fn key_up(&self, key: Key, mods: u32) -> bool {
        let Some(f) = self.focused() else { return false };
        let mut e = Event::new(EventType::KeyUp);
        e.key = key;
        e.modifiers = mods;
        e.target = Some(f);
        self.dispatch(&mut e);
        true
    }

    pub fn text_input(&self, cp: u32) -> bool {
        let Some(f) = self.focused() else { return false };
        let mut e = Event::new(EventType::TextInput);
        e.character = cp;
        e.target = Some(f);
        self.dispatch(&mut e);
        true
    }

    pub fn pointer_left_panel(&self) {
        if self.st.borrow().capture.is_some() {
            return;
        }
        let hovered = self.st.borrow().hovered;
        for a in Self::chain(hovered) {
            a.set_pseudo(pseudo::HOVER, false);
            let mut ev = Event::new(EventType::PointerLeave);
            ev.target = Some(a);
            self.dispatch(&mut ev);
        }
        self.st.borrow_mut().hovered = None;
    }

    pub fn hovered(&self) -> Option<Element> {
        self.st.borrow().hovered
    }
    pub fn focused(&self) -> Option<Element> {
        self.st.borrow().focused
    }
    pub fn set_focus(&self, e: Option<Element>) {
        let old = self.focused();
        if e == old {
            return;
        }
        self.st.borrow_mut().focused = e;
        if let Some(old) = old.filter(|o| o.is_alive()) {
            old.set_pseudo(pseudo::FOCUS, false);
            let mut ev = Event::new(EventType::FocusOut);
            ev.target = Some(old);
            ev.related_target = e;
            self.dispatch(&mut ev);
        }
        if let Some(e) = e
            && self.focused() == Some(e)
        {
            e.set_pseudo(pseudo::FOCUS, true);
            let mut ev = Event::new(EventType::FocusIn);
            ev.target = Some(e);
            ev.related_target = old;
            self.dispatch(&mut ev);
        }
        self.request_repaint();
    }
    pub fn capture_pointer(&self, e: Element) {
        self.st.borrow_mut().capture = Some(e);
    }
    pub fn release_pointer(&self, e: Element) {
        let mut st = self.st.borrow_mut();
        if st.capture == Some(e) {
            st.capture = None;
        }
    }
    pub fn pointer_capture(&self) -> Option<Element> {
        self.st.borrow().capture
    }
    pub fn pointer_position(&self) -> Vec2 {
        self.st.borrow().pointer
    }

    fn focus_next(&self, backwards: bool) {
        let mut order = Vec::new();
        self.root.visit(&mut |e| {
            let s = e.style();
            if e.focusable() && e.tab_index() >= 0 && e.enabled_in_hierarchy() && !s.display_none && !s.hidden {
                order.push(e);
            }
        });
        if order.is_empty() {
            return;
        }
        let n = order.len();
        let idx = match order.iter().position(|&e| Some(e) == self.focused()) {
            None => {
                if backwards {
                    n - 1
                } else {
                    0
                }
            }
            Some(i) => {
                if backwards {
                    (i + n - 1) % n
                } else {
                    (i + 1) % n
                }
            }
        };
        self.set_focus(Some(order[idx]));
    }

    pub fn wants_text_input(&self) -> bool {
        self.focused().is_some_and(|f| f.has_class("unity-text-input"))
    }
    pub fn current_cursor(&self) -> Cursor {
        let start = {
            let st = self.st.borrow();
            st.capture.or(st.hovered)
        };
        for a in Self::chain(start) {
            let c = a.style().cursor;
            if c != Cursor::Arrow {
                return c;
            }
        }
        Cursor::Arrow
    }
    /// Tooltip of the element under the pointer after it rested for a moment ("" otherwise).
    pub fn active_tooltip(&self) -> String {
        let (hovered, capture, rest) = {
            let st = self.st.borrow();
            (st.hovered, st.capture, st.time - st.hover_since)
        };
        if hovered.is_none() || capture.is_some() || rest < 0.6 {
            return String::new();
        }
        Self::chain(hovered).into_iter().map(|a| a.tooltip()).find(|t| !t.is_empty()).unwrap_or_default()
    }

    // -------------------------------------------------------------- data binding

    /// Data binding of a subtree to a source (fields with a binding path). Values are polled every `update`.
    pub fn bind(&self, root: Element, source: Rc<dyn BindingSource>) {
        self.unbind(root);
        self.st.borrow_mut().bindings.push(Binding {
            root,
            source: source.clone(),
            last: HashMap::new(),
            fields_version: 0,
            fields: Vec::new(),
        });
        // Field edits write back to the source.
        let me = self.me.clone();
        let id = root.register_callback(EventType::Change, move |e| {
            let Some(panel) = me.upgrade() else { return };
            let Some(t) = e.target else { return };
            let path = t.binding_path();
            if path.is_empty() || !t.is_bindable() {
                return;
            }
            let sources: Vec<Rc<dyn BindingSource>> = panel
                .st
                .borrow()
                .bindings
                .iter()
                .filter(|b| b.root == root && Rc::ptr_eq(&b.source, &source))
                .map(|b| b.source.clone())
                .collect();
            for s in sources {
                s.set(&path, &e.new_value);
            }
            for b in panel.st.borrow_mut().bindings.iter_mut() {
                if b.root == root && Rc::ptr_eq(&b.source, &source) {
                    b.last.insert(t, e.new_value.clone());
                }
            }
        });
        root.set_user_value("__bindCallback", id);
        self.poll_bindings();
    }

    pub fn unbind(&self, root: Element) {
        if let Some(id) = root.user_value("__bindCallback").and_then(|v| v.as_i64()) {
            root.unregister_callback(id as i32);
            root.with_user_json(|j| {
                if let Some(o) = j.as_object_mut() {
                    o.remove("__bindCallback");
                }
            });
        }
        self.st.borrow_mut().bindings.retain(|b| b.root != root);
    }

    fn poll_bindings(&self) {
        if self.st.borrow().bindings.is_empty() {
            return;
        }
        let structure_version = self.structure_version();
        let list: Vec<(Element, Rc<dyn BindingSource>, bool)> = self
            .st
            .borrow()
            .bindings
            .iter()
            .map(|b| (b.root, b.source.clone(), b.fields_version == structure_version))
            .collect();
        let focused = self.focused();
        for (bi, (root, source, cache_valid)) in list.into_iter().enumerate() {
            if !root.is_alive() {
                continue;
            }
            let fields: Vec<(Element, String)> = if cache_valid {
                let st = self.st.borrow();
                let Some(b) = st.bindings.get(bi) else { break };
                b.fields.clone()
            } else {
                let mut found = Vec::new();
                root.visit(&mut |e| {
                    if e.is_bindable() {
                        let path = e.binding_path();
                        if !path.is_empty() {
                            found.push((e, path));
                        }
                    }
                });
                let mut st = self.st.borrow_mut();
                if let Some(b) = st.bindings.get_mut(bi) {
                    b.fields = found.clone();
                    b.fields_version = structure_version;
                }
                found
            };
            for (e, path) in &fields {
                let e = *e;
                if !e.is_alive() {
                    continue;
                }
                // Do not fight the user while a field is being edited.
                if let Some(f) = focused.filter(|f| f.is_alive())
                    && (f == e || e.is_ancestor_of(f))
                    && e.has_class("unity-text-field-base")
                {
                    continue;
                }
                let v = source.get(path);
                {
                    let mut st = self.st.borrow_mut();
                    let Some(b) = st.bindings.get_mut(bi) else { break };
                    if b.last.get(&e) == Some(&v) {
                        continue;
                    }
                    b.last.insert(e, v.clone());
                }
                if !v.is_null() {
                    e.set_value_json(&v, false);
                }
            }
        }
    }
}

/// Elements of `e`'s subtree, for debugging tools.
pub fn element_count(e: Element) -> usize {
    let mut n = 0;
    e.visit(&mut |_| n += 1);
    n
}
