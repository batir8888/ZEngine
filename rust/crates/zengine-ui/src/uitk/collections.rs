//! Scrollers, scroll views and the virtualised list and tree views (UITKControls.cpp).

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use zengine_math::Vec2;

use super::controls::{Label, is_in};
use super::element::{Element, Handle, Kind, Owned, VisualElement};
use super::events::{Event, EventType, Key, modifiers};
use super::style::pseudo;
use super::util::{fmt_g, strtof};

fn px(v: f32) -> String {
    format!("{}px", fmt_g(v as f64))
}

// ------------------------------------------------------------------ Scroller

pub type ValueChangedFn = Rc<dyn Fn(f32)>;

pub struct Scroller {
    pub vertical: bool,
    /// Offset.
    pub value: Cell<f32>,
    /// Maximum offset.
    pub high_value: Cell<f32>,
    /// Visible fraction (0..1].
    pub view_size: Cell<f32>,
    pub value_changed: RefCell<Option<ValueChangedFn>>,
    pub dragger: Cell<Element>,
    dragging: Cell<bool>,
    grab: Cell<f32>,
}
impl Scroller {
    #[allow(clippy::new_ret_no_self)]
    pub fn new(vertical: bool) -> Owned<Scroller> {
        let o = Owned::new(Scroller {
            vertical,
            value: Cell::new(0.0),
            high_value: Cell::new(0.0),
            view_size: Cell::new(1.0),
            value_changed: RefCell::new(None),
            dragger: Cell::new(Element::NONE),
            dragging: Cell::new(false),
            grab: Cell::new(0.0),
        });
        o.add_class("unity-scroller");
        o.add_class(if vertical { "unity-scroller--vertical" } else { "unity-scroller--horizontal" });
        let dragger = o.hierarchy_add(VisualElement::new());
        dragger.add_class("unity-scroller__dragger");
        o.kind().dragger.set(dragger.el());
        let h = o.handle();
        o.register_callback(EventType::GeometryChanged, move |_| h.sync());
        o
    }
}
impl Kind for Scroller {
    fn type_name(&self) -> &'static str {
        "Scroller"
    }
    fn handle_event(&self, e: Element, ev: &mut Event) {
        if ev.current_target != Some(e) {
            return;
        }
        let r = e.layout();
        let len = if self.vertical { r.h } else { r.w };
        let dl = (len * self.view_size.get().clamp(0.0, 1.0)).max(16.0);
        let l = e.world_to_local(ev.position);
        let at = if self.vertical { l.y } else { l.x };
        let hv = self.high_value.get();
        let pos = if hv > 0.0 { self.value.get() / hv * (len - dl) } else { 0.0 };
        let set_from = |dragger_pos: f32| {
            let v = if len - dl > 0.0 { (dragger_pos / (len - dl)).clamp(0.0, 1.0) * hv } else { 0.0 };
            let f = self.value_changed.borrow().clone();
            if let Some(f) = f {
                f(v);
            }
        };
        if ev.ty == EventType::PointerDown && ev.button == 0 {
            self.dragging.set(true);
            let on_thumb = at >= pos && at <= pos + dl;
            self.grab.set(if on_thumb { at - pos } else { dl * 0.5 });
            if !on_thumb {
                set_from(at - self.grab.get());
            }
            if let Some(p) = e.panel() {
                p.capture_pointer(e);
            }
            self.dragger.get().set_pseudo(pseudo::ACTIVE, true);
            ev.stop_propagation();
        } else if ev.ty == EventType::PointerMove && self.dragging.get() {
            set_from(at - self.grab.get());
        } else if ev.ty == EventType::PointerUp && self.dragging.get() {
            self.dragging.set(false);
            self.dragger.get().set_pseudo(pseudo::ACTIVE, false);
            if let Some(p) = e.panel() {
                p.release_pointer(e);
            }
        }
    }
}
impl Handle<Scroller> {
    pub fn sync(self) {
        let (vertical, view, value, high, dragger) = {
            let k = self.kind();
            (k.vertical, k.view_size.get(), k.value.get(), k.high_value.get(), k.dragger.get())
        };
        let r = self.layout();
        let len = if vertical { r.h } else { r.w };
        let dl = (len * view.clamp(0.0, 1.0)).max(16.0);
        let pos = if high > 0.0 { (value / high).clamp(0.0, 1.0) * (len - dl).max(0.0) } else { 0.0 };
        dragger.set_style(if vertical { "height" } else { "width" }, &px(dl));
        let t = if vertical { Vec2::new(0.0, pos) } else { Vec2::new(pos, 0.0) };
        let et = dragger.extra_translate();
        if et.x != t.x || et.y != t.y {
            dragger.set_extra_translate(t);
        }
    }
    pub fn dragger(self) -> Element {
        self.kind().dragger.get()
    }
    pub fn set_value_changed(self, f: impl Fn(f32) + 'static) {
        *self.kind().value_changed.borrow_mut() = Some(Rc::new(f));
    }
}

// ------------------------------------------------------------------ ScrollView

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ScrollMode {
    #[default]
    Vertical,
    Horizontal,
    VerticalAndHorizontal,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ScrollerVisibility {
    #[default]
    Auto,
    AlwaysVisible,
    Hidden,
}

pub type ScrollFn = Rc<dyn Fn(Vec2)>;

pub struct ScrollView {
    pub viewport: Cell<Element>,
    pub content: Cell<Element>,
    pub vertical_scroller: Cell<Handle<Scroller>>,
    pub horizontal_scroller: Cell<Handle<Scroller>>,
    pub mode: Cell<ScrollMode>,
    pub on_scroll: RefCell<Option<ScrollFn>>,
    pub vertical_visibility: Cell<ScrollerVisibility>,
    pub horizontal_visibility: Cell<ScrollerVisibility>,
    pub wheel_step: Cell<f32>,
    offset: Cell<Vec2>,
}
impl ScrollView {
    #[allow(clippy::new_ret_no_self)]
    pub fn new(mode: ScrollMode) -> Owned<ScrollView> {
        let o = Owned::new(ScrollView {
            viewport: Cell::new(Element::NONE),
            content: Cell::new(Element::NONE),
            vertical_scroller: Cell::new(Handle::NONE),
            horizontal_scroller: Cell::new(Handle::NONE),
            mode: Cell::new(ScrollMode::Vertical),
            on_scroll: RefCell::new(None),
            vertical_visibility: Cell::new(ScrollerVisibility::Auto),
            horizontal_visibility: Cell::new(ScrollerVisibility::Auto),
            wheel_step: Cell::new(18.0),
            offset: Cell::new(Vec2::default()),
        });
        o.add_class("unity-scroll-view");
        let row = o.hierarchy_add(VisualElement::new());
        row.add_class("unity-scroll-view__content-and-vertical-scroll-container");
        let viewport = row.hierarchy_add(VisualElement::new());
        viewport.add_class("unity-scroll-view__content-viewport");
        let content = viewport.hierarchy_add(VisualElement::new());
        content.add_class("unity-scroll-view__content-container");
        let vs = row.hierarchy_add(Scroller::new(true));
        let hs = o.hierarchy_add(Scroller::new(false));
        {
            let k = o.kind();
            k.viewport.set(viewport.el());
            k.content.set(content.el());
            k.vertical_scroller.set(vs);
            k.horizontal_scroller.set(hs);
        }
        let h = o.handle();
        vs.set_value_changed(move |v| h.set_scroll_offset(Vec2::new(h.scroll_offset().x, v)));
        hs.set_value_changed(move |v| h.set_scroll_offset(Vec2::new(v, h.scroll_offset().y)));
        viewport.register_callback(EventType::GeometryChanged, move |_| h.update_scrollers());
        content.register_callback(EventType::GeometryChanged, move |_| h.update_scrollers());
        o.set_mode(mode);
        o
    }
}
impl Kind for ScrollView {
    fn type_name(&self) -> &'static str {
        "ScrollView"
    }
    fn content_container(&self, _e: Element) -> Element {
        self.content.get()
    }
    fn handle_event(&self, e: Element, ev: &mut Event) {
        if ev.current_target != Some(e) || ev.ty != EventType::Wheel {
            return;
        }
        let mut d = ev.delta;
        if ev.modifiers & modifiers::SHIFT != 0 && d.x == 0.0 {
            std::mem::swap(&mut d.x, &mut d.y);
        }
        let before = self.offset.get();
        let step = self.wheel_step.get();
        e.cast::<ScrollView>().set_scroll_offset(Vec2::new(before.x + d.x * step, before.y + d.y * step));
        let after = self.offset.get();
        if before.x != after.x || before.y != after.y {
            ev.stop_propagation();
        }
    }
    fn set_attribute(&self, e: Element, attr: &str, value: &str) -> bool {
        let h = e.cast::<ScrollView>();
        let vis = |v: &str| match v {
            "AlwaysVisible" => ScrollerVisibility::AlwaysVisible,
            "Hidden" => ScrollerVisibility::Hidden,
            _ => ScrollerVisibility::Auto,
        };
        match attr {
            "mode" => h.set_mode(match value {
                "Horizontal" => ScrollMode::Horizontal,
                "VerticalAndHorizontal" => ScrollMode::VerticalAndHorizontal,
                _ => ScrollMode::Vertical,
            }),
            "vertical-scroller-visibility" => {
                self.vertical_visibility.set(vis(value));
                h.update_scrollers();
            }
            "horizontal-scroller-visibility" => {
                self.horizontal_visibility.set(vis(value));
                h.update_scrollers();
            }
            _ => return e.base_set_attribute(attr, value),
        }
        true
    }
}
impl Handle<ScrollView> {
    pub fn viewport(self) -> Element {
        self.kind().viewport.get()
    }
    pub fn content(self) -> Element {
        self.kind().content.get()
    }
    pub fn vertical_scroller(self) -> Handle<Scroller> {
        self.kind().vertical_scroller.get()
    }
    pub fn horizontal_scroller(self) -> Handle<Scroller> {
        self.kind().horizontal_scroller.get()
    }
    pub fn mode(self) -> ScrollMode {
        self.kind().mode.get()
    }
    pub fn set_on_scroll(self, f: impl Fn(Vec2) + 'static) {
        *self.kind().on_scroll.borrow_mut() = Some(Rc::new(f));
    }
    pub fn set_mode(self, m: ScrollMode) {
        self.kind().mode.set(m);
        let content = self.content();
        content.enable_class("unity-scroll-view__content-container--vertical", m == ScrollMode::Vertical);
        content.enable_class("unity-scroll-view__content-container--horizontal", m == ScrollMode::Horizontal);
        content.enable_class(
            "unity-scroll-view__content-container--vertical-horizontal",
            m == ScrollMode::VerticalAndHorizontal,
        );
        self.enable_class("unity-scroll-view--vertical", m == ScrollMode::Vertical);
        self.enable_class("unity-scroll-view--horizontal", m == ScrollMode::Horizontal);
        self.enable_class("unity-scroll-view--vertical-horizontal", m == ScrollMode::VerticalAndHorizontal);
        self.update_scrollers();
    }
    pub fn scroll_offset(self) -> Vec2 {
        self.kind().offset.get()
    }
    pub fn max_offset(self) -> Vec2 {
        let v = self.viewport().layout();
        let c = self.content().layout();
        Vec2::new((c.w - v.w).max(0.0), (c.h - v.h).max(0.0))
    }
    pub fn set_scroll_offset(self, o: Vec2) {
        let mx = self.max_offset();
        let mode = self.mode();
        let o = Vec2::new(
            if mode == ScrollMode::Vertical { 0.0 } else { o.x.clamp(0.0, mx.x) },
            if mode == ScrollMode::Horizontal { 0.0 } else { o.y.clamp(0.0, mx.y) },
        );
        let (changed, content, vs, hs) = {
            let k = self.kind();
            let cur = k.offset.get();
            k.offset.set(o);
            (o.x != cur.x || o.y != cur.y, k.content.get(), k.vertical_scroller.get(), k.horizontal_scroller.get())
        };
        content.set_extra_translate(Vec2::new(-o.x.round(), -o.y.round()));
        vs.kind().value.set(o.y);
        hs.kind().value.set(o.x);
        vs.sync();
        hs.sync();
        if changed {
            let f = self.kind().on_scroll.borrow().clone();
            if let Some(f) = f {
                f(o);
            }
        }
    }
    pub fn update_scrollers(self) {
        let mx = self.max_offset();
        let v = self.viewport().layout();
        let c = self.content().layout();
        let (mode, vv, hv, vs, hs) = {
            let k = self.kind();
            (
                k.mode.get(),
                k.vertical_visibility.get(),
                k.horizontal_visibility.get(),
                k.vertical_scroller.get(),
                k.horizontal_scroller.get(),
            )
        };
        let show_v = mode != ScrollMode::Horizontal
            && (vv == ScrollerVisibility::AlwaysVisible || (vv == ScrollerVisibility::Auto && mx.y > 0.5));
        let show_h = mode != ScrollMode::Vertical
            && (hv == ScrollerVisibility::AlwaysVisible || (hv == ScrollerVisibility::Auto && mx.x > 0.5));
        if vs.style().display_none == show_v {
            vs.set_style("display", if show_v { "" } else { "none" });
        }
        if hs.style().display_none == show_h {
            hs.set_style("display", if show_h { "" } else { "none" });
        }
        {
            let k = vs.kind();
            k.high_value.set(mx.y);
            k.view_size.set(if c.h > 0.0 { v.h / c.h } else { 1.0 });
        }
        {
            let k = hs.kind();
            k.high_value.set(mx.x);
            k.view_size.set(if c.w > 0.0 { v.w / c.w } else { 1.0 });
        }
        self.set_scroll_offset(self.scroll_offset());
    }
    /// Scrolls so that `child` (inside the content) is visible.
    pub fn scroll_to<U: ?Sized>(self, child: Handle<U>) {
        if child.is_none() || !self.content().is_ancestor_of(child) {
            return;
        }
        let vb = self.viewport().world_bound();
        let cb = child.world_bound();
        let mut o = self.scroll_offset();
        if cb.y < vb.y {
            o.y -= vb.y - cb.y;
        } else if cb.bottom() > vb.bottom() {
            o.y += (cb.bottom() - vb.bottom()).min(cb.y - vb.y);
        }
        if cb.x < vb.x {
            o.x -= vb.x - cb.x;
        } else if cb.right() > vb.right() {
            o.x += (cb.right() - vb.right()).min(cb.x - vb.x);
        }
        self.set_scroll_offset(o);
    }
}

// ------------------------------------------------------------------ ListView

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SelectionType {
    None,
    #[default]
    Single,
    Multiple,
}

pub type MakeItemFn = Rc<dyn Fn() -> Owned>;
pub type BindItemFn = Rc<dyn Fn(Element, i32)>;
pub type SelectionFn = Rc<dyn Fn(&[i32])>;

#[derive(Clone, Copy)]
struct Row {
    wrapper: Element,
    index: i32,
}

/// Virtualised list: only the visible rows exist; rows are recycled through `make_item` / `bind_item`.
pub struct ListView {
    pub item_count: Cell<i32>,
    pub fixed_item_height: Cell<f32>,
    pub selection_type: Cell<SelectionType>,
    pub show_alternating_row_backgrounds: Cell<bool>,
    pub make_item: RefCell<Option<MakeItemFn>>,
    pub bind_item: RefCell<Option<BindItemFn>>,
    pub unbind_item: RefCell<Option<BindItemFn>>,
    pub on_selection_changed: RefCell<Option<SelectionFn>>,
    /// Double click / Enter.
    pub on_items_chosen: RefCell<Option<SelectionFn>>,
    pub scroll_view: Cell<Handle<ScrollView>>,
    rows: RefCell<Vec<Row>>,
    selection: RefCell<Vec<i32>>,
    anchor: Cell<i32>,
}
impl ListView {
    #[allow(clippy::new_ret_no_self)]
    pub fn new() -> Owned<ListView> {
        let o = Owned::new(ListView {
            item_count: Cell::new(0),
            fixed_item_height: Cell::new(22.0),
            selection_type: Cell::new(SelectionType::Single),
            show_alternating_row_backgrounds: Cell::new(false),
            make_item: RefCell::new(Some(Rc::new(|| Label::new("").upcast()))),
            bind_item: RefCell::new(None),
            unbind_item: RefCell::new(None),
            on_selection_changed: RefCell::new(None),
            on_items_chosen: RefCell::new(None),
            scroll_view: Cell::new(Handle::NONE),
            rows: RefCell::new(Vec::new()),
            selection: RefCell::new(Vec::new()),
            anchor: Cell::new(-1),
        });
        o.add_class("unity-list-view");
        o.add_class("unity-collection-view");
        o.set_focusable(true);
        let sv = o.hierarchy_add(ScrollView::new(ScrollMode::Vertical));
        sv.add_class("unity-list-view__scroll-view");
        sv.add_class("unity-collection-view__scroll-view");
        o.kind().scroll_view.set(sv);
        let h = o.handle();
        sv.set_on_scroll(move |_| h.update_rows());
        sv.viewport().register_callback(EventType::GeometryChanged, move |_| h.update_rows());
        o
    }
}
impl Kind for ListView {
    fn type_name(&self) -> &'static str {
        "ListView"
    }
    fn set_attribute(&self, e: Element, attr: &str, value: &str) -> bool {
        let h = e.cast::<ListView>();
        match attr {
            "fixed-item-height" | "item-height" => {
                self.fixed_item_height.set(strtof(value).max(1.0));
                h.rebuild();
            }
            "selection-type" => self.selection_type.set(match value {
                "None" => SelectionType::None,
                "Multiple" => SelectionType::Multiple,
                _ => SelectionType::Single,
            }),
            "show-alternating-row-backgrounds" => {
                self.show_alternating_row_backgrounds.set(value != "None" && value != "false");
                h.refresh_items();
            }
            _ => return e.base_set_attribute(attr, value),
        }
        true
    }
    fn handle_event(&self, e: Element, ev: &mut Event) {
        if ev.current_target != Some(e) {
            return;
        }
        let h = e.cast::<ListView>();
        if ev.ty == EventType::PointerDown && (ev.button == 0 || ev.button == 1) {
            let mut index = -1;
            for r in self.rows.borrow().iter() {
                if r.index >= 0 && is_in(r.wrapper, ev.target) {
                    index = r.index;
                }
            }
            if index < 0 {
                return;
            }
            e.focus();
            let st = self.selection_type.get();
            if st == SelectionType::Multiple && ev.modifiers & modifiers::CTRL != 0 {
                let mut s = self.selection.borrow().clone();
                match s.iter().position(|&x| x == index) {
                    Some(p) => {
                        s.remove(p);
                    }
                    None => s.push(index),
                }
                h.set_selection(&s, true);
                self.anchor.set(index);
            } else if st == SelectionType::Multiple && ev.modifiers & modifiers::SHIFT != 0 && self.anchor.get() >= 0 {
                let a = self.anchor.get();
                let s: Vec<i32> = (a.min(index)..=a.max(index)).collect();
                h.set_selection(&s, true);
            } else if ev.button == 0 || !self.selection.borrow().contains(&index) {
                h.set_selection(&[index], true);
                self.anchor.set(index);
            }
            if ev.click_count == 2 && ev.button == 0 {
                let f = self.on_items_chosen.borrow().clone();
                if let Some(f) = f {
                    let sel = self.selection.borrow().clone();
                    f(&sel);
                }
            }
        } else if ev.ty == EventType::KeyDown && e.has_focus() {
            let cur = h.selected_index();
            let n = self.item_count.get();
            if ev.key == Key::Up || ev.key == Key::Down {
                let mut next = (cur + if ev.key == Key::Up { -1 } else { 1 }).clamp(0, (n - 1).max(0));
                if cur < 0 {
                    next = 0;
                }
                h.set_selection(&[next], true);
                self.anchor.set(next);
                h.scroll_to_item(next);
                ev.prevent_default();
            } else if ev.key == Key::Home || ev.key == Key::End {
                let next = if ev.key == Key::Home { 0 } else { n - 1 };
                h.set_selection(&[next], true);
                h.scroll_to_item(next);
                ev.prevent_default();
            } else if ev.key == Key::Enter && !self.selection.borrow().is_empty() {
                let f = self.on_items_chosen.borrow().clone();
                if let Some(f) = f {
                    let sel = self.selection.borrow().clone();
                    f(&sel);
                    ev.prevent_default();
                }
            }
        }
    }
}
impl Handle<ListView> {
    pub fn scroll_view(self) -> Handle<ScrollView> {
        self.kind().scroll_view.get()
    }
    pub fn item_count(self) -> i32 {
        self.kind().item_count.get()
    }
    pub fn set_make_item(self, f: impl Fn() -> Owned + 'static) {
        *self.kind().make_item.borrow_mut() = Some(Rc::new(f));
    }
    pub fn set_bind_item(self, f: impl Fn(Element, i32) + 'static) {
        *self.kind().bind_item.borrow_mut() = Some(Rc::new(f));
    }
    pub fn set_unbind_item(self, f: impl Fn(Element, i32) + 'static) {
        *self.kind().unbind_item.borrow_mut() = Some(Rc::new(f));
    }
    pub fn set_on_selection_changed(self, f: impl Fn(&[i32]) + 'static) {
        *self.kind().on_selection_changed.borrow_mut() = Some(Rc::new(f));
    }
    pub fn set_on_items_chosen(self, f: impl Fn(&[i32]) + 'static) {
        *self.kind().on_items_chosen.borrow_mut() = Some(Rc::new(f));
    }
    /// Sets the field (C++ `fixedItemHeight = h`; call `rebuild` to apply to existing rows).
    pub fn set_fixed_item_height(self, h: f32) {
        self.kind().fixed_item_height.set(h);
    }
    pub fn set_selection_type(self, s: SelectionType) {
        self.kind().selection_type.set(s);
    }
    pub fn set_item_count(self, n: i32) {
        {
            let k = self.kind();
            let n = n.max(0);
            k.item_count.set(n);
            k.selection.borrow_mut().retain(|&i| i < n);
        }
        self.refresh_items();
    }
    /// Rebinds the visible rows.
    pub fn refresh_items(self) {
        for r in self.kind().rows.borrow_mut().iter_mut() {
            r.index = -1;
        }
        self.update_rows();
    }
    /// Recreates the rows.
    pub fn rebuild(self) {
        let (rows, unbind) = {
            let k = self.kind();
            let rows = std::mem::take(&mut *k.rows.borrow_mut());
            (rows, k.unbind_item.borrow().clone())
        };
        for r in rows {
            if let Some(f) = &unbind
                && r.index >= 0
                && r.wrapper.child_count() > 0
            {
                f(r.wrapper.child_at(0), r.index);
            }
            r.wrapper.remove();
        }
        self.update_rows();
    }
    fn update_rows(self) {
        let (sv, count, ih) = {
            let k = self.kind();
            (k.scroll_view.get(), k.item_count.get(), k.fixed_item_height.get())
        };
        let content = sv.content();
        content.set_style("height", &px(count as f32 * ih));
        let vh = sv.viewport().layout().h;
        let off = sv.scroll_offset().y;
        let first = ((off / ih).floor() as i32).max(0);
        let visible = (((vh / ih).ceil() as i32) + 1).max(1);
        let n = (count - first).min(visible).max(0);
        while (self.kind().rows.borrow().len() as i32) < n {
            let w = VisualElement::new();
            w.add_class("unity-list-view__item");
            w.add_class("unity-collection-view__item");
            w.set_inline_style(&format!("position: absolute; left: 0; right: 0; top: 0; height: {}", px(ih)));
            let make = self.kind().make_item.borrow().clone();
            if let Some(make) = make {
                w.hierarchy_add(make());
            }
            let raw = content.hierarchy_add(w);
            self.kind().rows.borrow_mut().push(Row { wrapper: raw.el(), index: -1 });
        }
        let len = self.kind().rows.borrow().len();
        for k in 0..len {
            let r = self.kind().rows.borrow()[k];
            let used = (k as i32) < n;
            r.wrapper.set_style("display", if used { "" } else { "none" });
            let (unbind, bind) = {
                let kd = self.kind();
                let (u, b) = (kd.unbind_item.borrow().clone(), kd.bind_item.borrow().clone());
                (u, b)
            };
            if !used {
                if r.index >= 0
                    && r.wrapper.child_count() > 0
                    && let Some(f) = &unbind
                {
                    f(r.wrapper.child_at(0), r.index);
                }
                self.kind().rows.borrow_mut()[k].index = -1;
                continue;
            }
            let index = first + k as i32;
            if r.index != index {
                if r.index >= 0
                    && r.wrapper.child_count() > 0
                    && let Some(f) = &unbind
                {
                    f(r.wrapper.child_at(0), r.index);
                }
                self.kind().rows.borrow_mut()[k].index = index;
                if let Some(f) = &bind
                    && r.wrapper.child_count() > 0
                {
                    f(r.wrapper.child_at(0), index);
                }
            }
            let y = index as f32 * ih;
            let mut et = r.wrapper.extra_translate();
            if et.y != y {
                et.y = y;
                r.wrapper.set_extra_translate(et);
            }
            let (sel, alt) = {
                let kd = self.kind();
                let sel = kd.selection.borrow().contains(&index);
                (sel, kd.show_alternating_row_backgrounds.get() && index % 2 == 1)
            };
            r.wrapper.set_pseudo(pseudo::SELECTED, sel);
            r.wrapper.enable_class("unity-collection-view__item--selected", sel);
            r.wrapper.enable_class("unity-collection-view__item--alternative-background", alt);
        }
    }
    pub fn selected_indices(self) -> Vec<i32> {
        self.kind().selection.borrow().clone()
    }
    pub fn selected_index(self) -> i32 {
        self.kind().selection.borrow().first().copied().unwrap_or(-1)
    }
    pub fn set_selection(self, indices: &[i32], notify: bool) {
        let s = {
            let k = self.kind();
            let n = k.item_count.get();
            let mut s: Vec<i32> = indices.iter().copied().filter(|&i| i >= 0 && i < n).collect();
            s.sort_unstable();
            s.dedup();
            match k.selection_type.get() {
                SelectionType::None => s.clear(),
                SelectionType::Single => s.truncate(1),
                SelectionType::Multiple => {}
            }
            if s == *k.selection.borrow() {
                return;
            }
            *k.selection.borrow_mut() = s.clone();
            s
        };
        self.update_rows();
        if notify {
            let f = self.kind().on_selection_changed.borrow().clone();
            if let Some(f) = f {
                f(&s);
            }
        }
    }
    pub fn clear_selection(self) {
        self.set_selection(&[], true);
    }
    pub fn scroll_to_item(self, index: i32) {
        let (sv, n, ih) = {
            let k = self.kind();
            (k.scroll_view.get(), k.item_count.get(), k.fixed_item_height.get())
        };
        if index < 0 || index >= n {
            return;
        }
        let vh = sv.viewport().layout().h;
        let y = index as f32 * ih;
        let mut off = sv.scroll_offset().y;
        if y < off {
            off = y;
        } else if y + ih > off + vh {
            off = y + ih - vh;
        }
        sv.set_scroll_offset(Vec2::new(0.0, off));
    }
}

// ------------------------------------------------------------------ TreeView

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TreeRow {
    pub id: u64,
    pub depth: i32,
    pub has_children: bool,
}

pub type ChildrenFn = Rc<dyn Fn(u64) -> Vec<u64>>;
pub type ParentFn = Rc<dyn Fn(u64) -> u64>;
pub type TreeBindFn = Rc<dyn Fn(Element, u64, i32)>;
pub type IdsFn = Rc<dyn Fn(&[u64])>;

/// Virtualised tree: items are ids (u64, 0 is the invisible root) produced by `children`; rows are recycled like
/// ListView rows. Arrows / Left / Right expand and collapse; selection is by id.
pub struct TreeView {
    pub children: RefCell<Option<ChildrenFn>>,
    /// Optional: `expand_to` / Left key to the parent.
    pub parent_of: RefCell<Option<ParentFn>>,
    pub make_item: RefCell<Option<MakeItemFn>>,
    pub bind_item: RefCell<Option<TreeBindFn>>,
    pub on_selection_changed: RefCell<Option<IdsFn>>,
    /// Double click / Enter.
    pub on_items_chosen: RefCell<Option<IdsFn>>,
    pub expanded_by_default: Cell<bool>,
    pub indent: Cell<f32>,
    pub list: Cell<Handle<ListView>>,
    rows: RefCell<Vec<TreeRow>>,
    /// Ids whose open state differs from `expanded_by_default`.
    toggled: RefCell<Vec<u64>>,
    syncing: Cell<bool>,
}
impl TreeView {
    #[allow(clippy::new_ret_no_self)]
    pub fn new() -> Owned<TreeView> {
        let o = Owned::new(TreeView {
            children: RefCell::new(None),
            parent_of: RefCell::new(None),
            make_item: RefCell::new(None),
            bind_item: RefCell::new(None),
            on_selection_changed: RefCell::new(None),
            on_items_chosen: RefCell::new(None),
            expanded_by_default: Cell::new(true),
            indent: Cell::new(14.0),
            list: Cell::new(Handle::NONE),
            rows: RefCell::new(Vec::new()),
            toggled: RefCell::new(Vec::new()),
            syncing: Cell::new(false),
        });
        o.add_class("unity-tree-view");
        o.set_focusable(false);
        let list = o.hierarchy_add(ListView::new());
        list.add_class("unity-tree-view__list");
        o.kind().list.set(list);
        let h = o.handle();
        list.set_make_item(move || {
            let row = VisualElement::new();
            row.add_class("unity-tree-view__item");
            let arrow = row.add(VisualElement::new());
            arrow.add_class("unity-tree-view__item-toggle");
            arrow.set_generate_visual_content(move |p, r| {
                let leaf = arrow.user_value("leaf").and_then(|v| v.as_bool()).unwrap_or(true);
                if leaf {
                    return;
                }
                let c = arrow.style().color;
                let (cx, cy, s) = (r.w * 0.5, r.h * 0.5, r.w.min(r.h) * 0.27);
                let open = arrow.user_value("open").and_then(|v| v.as_bool()).unwrap_or(false);
                let pts = if open {
                    [Vec2::new(cx - s, cy - s * 0.55), Vec2::new(cx + s, cy - s * 0.55), Vec2::new(cx, cy + s * 0.65)]
                } else {
                    [Vec2::new(cx - s * 0.55, cy - s), Vec2::new(cx + s * 0.65, cy), Vec2::new(cx - s * 0.55, cy + s)]
                };
                p.triangles(&pts, &[0, 1, 2], c);
            });
            arrow.register_callback(EventType::PointerDown, move |ev| {
                let leaf = arrow.user_value("leaf").and_then(|v| v.as_bool()).unwrap_or(true);
                if ev.button != 0 || leaf {
                    return;
                }
                let id = arrow.parent().and_then(|p| p.user_value("id")).and_then(|v| v.as_u64()).unwrap_or(0);
                h.set_expanded(id, !h.is_expanded(id));
                ev.stop_propagation(); // toggling does not select
            });
            let make = h.kind().make_item.borrow().clone();
            let content = make.map_or_else(|| Label::new("").upcast(), |f| f());
            content.add_class("unity-tree-view__item-content");
            row.hierarchy_add(content);
            row.upcast()
        });
        list.set_bind_item(move |row, i| {
            let r = {
                let k = h.kind();
                let rows = k.rows.borrow();
                let Some(r) = rows.get(i as usize).copied() else { return };
                r
            };
            row.set_user_value("id", r.id);
            row.set_style("padding-left", &px(2.0 + r.depth as f32 * h.kind().indent.get()));
            let arrow = row.child_at(0);
            arrow.set_user_value("leaf", !r.has_children);
            arrow.set_user_value("open", h.is_expanded(r.id));
            arrow.mark_dirty_repaint();
            let bind = h.kind().bind_item.borrow().clone();
            if let Some(f) = bind {
                f(row.child_at(1), r.id, r.depth);
            }
        });
        list.set_on_selection_changed(move |_| {
            if h.kind().syncing.get() {
                return;
            }
            let f = h.kind().on_selection_changed.borrow().clone();
            if let Some(f) = f {
                f(&h.selected_ids());
            }
        });
        list.set_on_items_chosen(move |sel| {
            let ids: Vec<u64> = {
                let k = h.kind();
                let rows = k.rows.borrow();
                sel.iter().filter_map(|&i| rows.get(i as usize).map(|r| r.id)).collect()
            };
            let f = h.kind().on_items_chosen.borrow().clone();
            if let Some(f) = f {
                f(&ids);
            }
        });
        list.register_trickle_callback(EventType::KeyDown, move |ev| {
            let cur = list.selected_index();
            let r = {
                let k = h.kind();
                let rows = k.rows.borrow();
                if cur < 0 || cur as usize >= rows.len() {
                    return;
                }
                rows[cur as usize]
            };
            if ev.key == Key::Right && r.has_children && !h.is_expanded(r.id) {
                h.set_expanded(r.id, true);
                ev.stop_propagation();
            } else if ev.key == Key::Left {
                if r.has_children && h.is_expanded(r.id) {
                    h.set_expanded(r.id, false);
                } else {
                    let parent_of = h.kind().parent_of.borrow().clone();
                    if let Some(f) = parent_of {
                        let p = f(r.id);
                        if p != 0 {
                            h.set_selected_ids(&[p], true);
                            h.scroll_to_id(p);
                        }
                    }
                }
                ev.stop_propagation();
            }
        });
        o
    }
}
impl Kind for TreeView {
    fn type_name(&self) -> &'static str {
        "TreeView"
    }
}
impl Handle<TreeView> {
    pub fn list(self) -> Handle<ListView> {
        self.kind().list.get()
    }
    pub fn set_children(self, f: impl Fn(u64) -> Vec<u64> + 'static) {
        *self.kind().children.borrow_mut() = Some(Rc::new(f));
    }
    pub fn set_parent_of(self, f: impl Fn(u64) -> u64 + 'static) {
        *self.kind().parent_of.borrow_mut() = Some(Rc::new(f));
    }
    pub fn set_make_item(self, f: impl Fn() -> Owned + 'static) {
        *self.kind().make_item.borrow_mut() = Some(Rc::new(f));
    }
    pub fn set_bind_item(self, f: impl Fn(Element, u64, i32) + 'static) {
        *self.kind().bind_item.borrow_mut() = Some(Rc::new(f));
    }
    pub fn set_on_selection_changed(self, f: impl Fn(&[u64]) + 'static) {
        *self.kind().on_selection_changed.borrow_mut() = Some(Rc::new(f));
    }
    pub fn set_on_items_chosen(self, f: impl Fn(&[u64]) + 'static) {
        *self.kind().on_items_chosen.borrow_mut() = Some(Rc::new(f));
    }
    pub fn set_item_height(self, h: f32) {
        let list = self.list();
        list.set_fixed_item_height(h);
        list.rebuild();
    }
    pub fn set_selection_type(self, s: SelectionType) {
        self.list().set_selection_type(s);
    }
    pub fn refresh_items(self) {
        self.list().refresh_items();
    }
    pub fn rows(self) -> Vec<TreeRow> {
        self.kind().rows.borrow().clone()
    }
    pub fn with_rows<R>(self, f: impl FnOnce(&[TreeRow]) -> R) -> R {
        let k = self.kind();
        let r = k.rows.borrow();
        f(&r)
    }
    pub fn is_expanded(self, id: u64) -> bool {
        let k = self.kind();
        k.expanded_by_default.get() != k.toggled.borrow().contains(&id)
    }
    pub fn set_expanded(self, id: u64, open: bool) {
        if self.is_expanded(id) == open {
            return;
        }
        {
            let k = self.kind();
            let mut t = k.toggled.borrow_mut();
            match t.iter().position(|&x| x == id) {
                Some(p) => {
                    t.remove(p);
                }
                None => t.push(id),
            }
        }
        self.rebuild();
    }
    /// Expands the ancestors of `id` (needs `parent_of`).
    pub fn expand_to(self, id: u64) {
        let Some(parent_of) = self.kind().parent_of.borrow().clone() else { return };
        let mut changed = false;
        let mut p = parent_of(id);
        while p != 0 {
            if !self.is_expanded(p) {
                let k = self.kind();
                let mut t = k.toggled.borrow_mut();
                match t.iter().position(|&x| x == p) {
                    Some(i) => {
                        t.remove(i);
                    }
                    None => t.push(p),
                }
                changed = true;
            }
            p = parent_of(p);
        }
        if changed {
            self.rebuild();
        }
    }
    fn flatten(self, children: &ChildrenFn, parent: u64, depth: i32, out: &mut Vec<TreeRow>) {
        if depth > 256 {
            return;
        }
        for id in children(parent) {
            let kids = !children(id).is_empty();
            out.push(TreeRow { id, depth, has_children: kids });
            if kids && self.is_expanded(id) {
                self.flatten(children, id, depth + 1, out);
            }
        }
    }
    /// Re-reads the tree.
    pub fn rebuild(self) {
        let sel = self.selected_ids();
        let mut rows = Vec::new();
        let children = self.kind().children.borrow().clone();
        if let Some(c) = &children {
            self.flatten(c, 0, 0, &mut rows);
        }
        let n = rows.len() as i32;
        *self.kind().rows.borrow_mut() = rows;
        self.kind().syncing.set(true);
        let list = self.list();
        list.set_item_count(n);
        list.refresh_items();
        self.set_selected_ids(&sel, false);
        self.kind().syncing.set(false);
    }
    pub fn selected_ids(self) -> Vec<u64> {
        let sel = self.list().selected_indices();
        let k = self.kind();
        let rows = k.rows.borrow();
        sel.iter().filter_map(|&i| rows.get(i as usize).map(|r| r.id)).collect()
    }
    pub fn set_selected_ids(self, ids: &[u64], notify: bool) {
        let idx: Vec<i32> = {
            let k = self.kind();
            let rows = k.rows.borrow();
            rows.iter().enumerate().filter(|(_, r)| ids.contains(&r.id)).map(|(i, _)| i as i32).collect()
        };
        let was = self.kind().syncing.get();
        self.kind().syncing.set(!notify);
        self.list().set_selection(&idx, true);
        self.kind().syncing.set(was);
    }
    pub fn scroll_to_id(self, id: u64) {
        let pos = self.kind().rows.borrow().iter().position(|r| r.id == id);
        if let Some(i) = pos {
            self.list().scroll_to_item(i as i32);
        }
    }
}
