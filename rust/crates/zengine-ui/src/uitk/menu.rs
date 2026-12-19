//! Popup menus in the panel overlay (dropdowns, context menus): submenus open on hover (or Right / Enter);
//! `shortcut` is shown right-aligned. Keyboard: Up / Down move, Right / Enter open or choose, Left closes a
//! submenu, Escape closes the menu (UITKControls.cpp).

use std::any::Any;
use std::cell::RefCell;
use std::rc::{Rc, Weak};

use zengine_math::{Color, Vec2};

use super::controls::Label;
use super::element::{Element, VisualElement};
use super::events::{EventType, Key};
use super::panel::PanelInner;
use super::util::fmt_g;

pub type MenuAction = Rc<dyn Fn()>;

#[derive(Clone)]
pub struct MenuItem {
    pub text: String,
    pub action: Option<MenuAction>,
    pub enabled: bool,
    pub checked: bool,
    pub separator: bool,
    pub shortcut: String,
    pub children: Vec<MenuItem>,
}

impl Default for MenuItem {
    fn default() -> Self {
        Self {
            text: String::new(),
            action: None,
            enabled: true,
            checked: false,
            separator: false,
            shortcut: String::new(),
            children: Vec::new(),
        }
    }
}

impl MenuItem {
    /// An item that runs `action` when chosen.
    pub fn new(text: &str, action: impl Fn() + 'static) -> Self {
        Self { text: text.to_string(), action: Some(Rc::new(action)), ..Default::default() }
    }
    /// An item without an action (a submenu parent, or a disabled placeholder).
    pub fn label(text: &str) -> Self {
        Self { text: text.to_string(), ..Default::default() }
    }
    pub fn separator() -> Self {
        Self { separator: true, ..Default::default() }
    }
    /// A submenu.
    pub fn submenu(text: &str, children: Vec<MenuItem>) -> Self {
        Self { text: text.to_string(), children, ..Default::default() }
    }
    pub fn with_shortcut(mut self, s: &str) -> Self {
        self.shortcut = s.to_string();
        self
    }
    pub fn with_enabled(mut self, on: bool) -> Self {
        self.enabled = on;
        self
    }
    pub fn with_checked(mut self, on: bool) -> Self {
        self.checked = on;
        self
    }
}

/// One open menu level inside a menu layer: its element, its items, the hot row and the submenu it opened.
struct MenuLevel {
    box_: Element,
    items: Vec<MenuItem>,
    /// Per item (None for separators).
    rows: Vec<Option<Element>>,
    hot: i32,
    open_child: i32,
}

struct MenuState {
    panel: Weak<PanelInner>,
    layer: Element,
    levels: Vec<MenuLevel>,
    on_closed: Option<MenuAction>,
}

type St = Rc<RefCell<MenuState>>;

/// Closes the menus open now (deferred to the next `update`: menus usually close from inside their own event
/// handlers; a menu opened right after this call stays).
pub fn close_menus(panel: &PanelInner) {
    let o = panel.overlay();
    let open: Vec<u32> =
        o.children().into_iter().filter(|c| c.has_class("unity-menu-layer")).map(|c| c.handle()).collect();
    if open.is_empty() {
        return;
    }
    panel.add_scheduled(
        None,
        Rc::new(move || {
            for &h in &open {
                if let Some(e) = Element::from_handle(h)
                    && e.parent().is_some()
                {
                    e.remove();
                }
            }
        }),
        0,
        0,
    );
}

fn close_from(st: &St, level: usize) {
    let boxes = {
        let mut s = st.borrow_mut();
        let mut v = Vec::new();
        while s.levels.len() > level
            && let Some(lv) = s.levels.pop()
        {
            v.push(lv.box_);
        }
        if level > 0 && level <= s.levels.len() {
            s.levels[level - 1].open_child = -1;
        }
        v
    };
    for b in boxes {
        if b.is_alive() && b.parent().is_some() {
            b.remove();
        }
    }
}

fn open_child(st: &St, level: usize, i: i32) {
    {
        let s = st.borrow();
        let Some(l) = s.levels.get(level) else { return };
        if l.open_child == i && s.levels.len() > level + 1 {
            return;
        }
    }
    close_from(st, level + 1);
    let (children, row, box_) = {
        let s = st.borrow();
        let Some(l) = s.levels.get(level) else { return };
        if i < 0 || i as usize >= l.items.len() {
            return;
        }
        let it = &l.items[i as usize];
        if it.children.is_empty() || !it.enabled {
            return;
        }
        let Some(row) = l.rows[i as usize] else { return };
        (it.children.clone(), row, l.box_)
    };
    let r = row.world_bound();
    st.borrow_mut().levels[level].open_child = i;
    let anchor = box_.world_bound().x;
    open_level(st, children, Vec2::new(r.right() + 2.0, r.y - 3.0), 0.0, level + 1, anchor);
}

fn choose(st: &St, level: usize, i: i32) {
    let (has_children, action) = {
        let s = st.borrow();
        let Some(l) = s.levels.get(level) else { return };
        if i < 0 || i as usize >= l.items.len() {
            return;
        }
        let it = &l.items[i as usize];
        if !it.enabled || it.separator {
            return;
        }
        (!it.children.is_empty(), it.action.clone())
    };
    if has_children {
        open_child(st, level, i);
        if st.borrow().levels.len() > level + 1 {
            set_hot(st, level + 1, 0);
        }
        return;
    }
    let panel = st.borrow().panel.upgrade();
    if let Some(p) = panel {
        close_menus(&p);
    }
    if let Some(a) = action {
        a();
    }
}

fn set_hot(st: &St, level: usize, i: i32) {
    let rows = {
        let s = st.borrow();
        let Some(l) = s.levels.get(level) else { return };
        if l.items.is_empty() {
            return;
        }
        l.rows.clone()
    };
    let i = i.clamp(0, rows.len() as i32 - 1);
    for (k, r) in rows.iter().enumerate() {
        if let Some(r) = r {
            r.enable_class("unity-base-dropdown__item--hot", k as i32 == i);
        }
    }
    if let Some(l) = st.borrow_mut().levels.get_mut(level) {
        l.hot = i;
    }
}

fn next_selectable(l: &MenuLevel, from: i32, dir: i32) -> i32 {
    let n = l.items.len() as i32;
    for k in 1..=n {
        let i = ((from + dir * k) % n + n) % n;
        let it = &l.items[i as usize];
        if !it.separator && it.enabled {
            return i;
        }
    }
    from
}

fn open_level(st: &St, items: Vec<MenuItem>, position: Vec2, min_width: f32, level: usize, anchor_left: f32) {
    let (panel, layer) = {
        let s = st.borrow();
        (s.panel.upgrade(), s.layer)
    };
    let Some(panel) = panel else { return };
    let menu = VisualElement::new();
    menu.add_class("unity-base-dropdown");
    menu.add_class("unity-base-dropdown__container-outer");
    let item_h = 20.0;
    let mut h = 6.0;
    let mut w = min_width.max(120.0);
    let any_shortcut = items.iter().any(|it| !it.shortcut.is_empty());
    let any_sub = items.iter().any(|it| !it.children.is_empty());
    for it in &items {
        h += if it.separator { 7.0 } else { item_h };
        // Rough width estimate for placement (the menu sizes itself).
        let tw = it.text.len() as f32 * 7.5
            + if it.shortcut.is_empty() { 0.0 } else { it.shortcut.len() as f32 * 7.0 + 30.0 }
            + 50.0;
        w = w.max(tw);
    }
    let area = panel.popup_area();
    let (mut x, mut y) = (position.x, position.y);
    if x + w > area.right() {
        x = if level > 0 { area.x.max(anchor_left - w - 2.0) } else { area.x.max(area.right() - w) };
    }
    if y + h > area.bottom() {
        y = if level > 0 { area.y.max(area.bottom() - h) } else { area.y.max(position.y - h) };
    }
    menu.set_inline_style(&format!(
        "position: absolute; left: {}px; top: {}px; min-width: {}px",
        fmt_g(x as f64),
        fmt_g(y as f64),
        fmt_g(min_width as f64)
    ));
    let mut rows = Vec::new();
    for (idx, it) in items.iter().enumerate() {
        if it.separator {
            let sep = VisualElement::new();
            sep.add_class("unity-base-dropdown__separator");
            menu.hierarchy_add(sep);
            rows.push(None);
            continue;
        }
        let row = VisualElement::new();
        row.add_class("unity-base-dropdown__item");
        let check = VisualElement::new();
        check.add_class("unity-base-dropdown__checkmark");
        let checked = it.checked;
        check.set_generate_visual_content(move |p, r| {
            if !checked {
                return;
            }
            p.begin_path();
            p.move_to(Vec2::new(r.w * 0.2, r.h * 0.5));
            p.line_to(Vec2::new(r.w * 0.42, r.h * 0.72));
            p.line_to(Vec2::new(r.w * 0.82, r.h * 0.26));
            p.stroke(Color::rgba(0.85, 0.85, 0.85, 1.0), 1.6);
        });
        row.hierarchy_add(check);
        let label = Label::new(&it.text);
        label.add_class("unity-base-dropdown__label");
        row.hierarchy_add(label);
        if any_shortcut || any_sub {
            let sc = Label::new(&it.shortcut);
            sc.add_class("unity-base-dropdown__shortcut");
            row.hierarchy_add(sc);
        }
        if any_sub {
            let arrow = VisualElement::new();
            arrow.add_class("unity-base-dropdown__arrow");
            let sub = !it.children.is_empty();
            let ap = arrow.el();
            arrow.set_generate_visual_content(move |p, r| {
                if !sub {
                    return;
                }
                let c = ap.style().color;
                let (cx, cy, s) = (r.w * 0.5, r.h * 0.5, r.w.min(r.h) * 0.25);
                p.triangles(
                    &[Vec2::new(cx - s * 0.6, cy - s), Vec2::new(cx + s * 0.7, cy), Vec2::new(cx - s * 0.6, cy + s)],
                    &[0, 1, 2],
                    c,
                );
            });
            row.hierarchy_add(arrow);
        }
        row.set_enabled(it.enabled);
        let i = idx as i32;
        let s1 = st.clone();
        row.register_callback(EventType::PointerEnter, move |_| {
            if level >= s1.borrow().levels.len() {
                return;
            }
            set_hot(&s1, level, i);
            // Hovering a row opens its submenu (and closes deeper ones).
            open_child(&s1, level, i);
        });
        let s2 = st.clone();
        row.register_callback(EventType::Click, move |ev| {
            ev.stop_propagation();
            if level < s2.borrow().levels.len() {
                choose(&s2, level, i);
            }
        });
        rows.push(Some(menu.hierarchy_add(row).el()));
    }
    let box_ = layer.hierarchy_add(menu).el();
    // Once laid out, keep the menu inside the popup area with its real size (submenus flip to the left side).
    let pw = Rc::downgrade(&panel);
    box_.register_callback(EventType::GeometryChanged, move |_| {
        let Some(pn) = pw.upgrade() else { return };
        let r = box_.layout();
        let area = pn.popup_area();
        let (mut nx, mut ny) = (r.x, r.y);
        if r.right() > area.right() {
            nx = if level > 0 { anchor_left - r.w - 2.0 } else { area.right() - r.w };
        } else if level == 0 && position.x + r.w <= area.right() {
            nx = position.x; // the estimate was too wide
        }
        if r.bottom() > area.bottom() {
            ny = area.bottom() - r.h;
        }
        nx = nx.max(area.x);
        ny = ny.max(area.y);
        if nx != r.x || ny != r.y {
            box_.set_style("left", &format!("{}px", fmt_g(nx as f64)));
            box_.set_style("top", &format!("{}px", fmt_g(ny as f64)));
        }
    });
    st.borrow_mut().levels.push(MenuLevel { box_, items, rows, hot: -1, open_child: -1 });
}

/// Shows a menu in the panel overlay at `position` (panel coordinates). Returns the menu's first level.
pub fn show_menu(panel: &PanelInner, position: Vec2, items: Vec<MenuItem>, min_width: f32) -> Element {
    let layer = VisualElement::new();
    layer.add_class("unity-menu-layer");
    layer.set_inline_style("position: absolute; left: 0; top: 0; right: 0; bottom: 0");
    layer.set_focusable(true);
    let Some(panel_rc) = panel.overlay().panel() else { return layer.el() };
    let st: St = Rc::new(RefCell::new(MenuState {
        panel: Rc::downgrade(&panel_rc),
        layer: layer.el(),
        levels: Vec::new(),
        on_closed: None,
    }));
    let pw = Rc::downgrade(&panel_rc);
    layer.register_callback(EventType::PointerDown, move |ev| {
        if ev.target == ev.current_target {
            if let Some(p) = pw.upgrade() {
                close_menus(&p);
            }
            ev.stop_propagation();
        }
    });
    // Keyboard navigation in the deepest open level.
    let s1 = st.clone();
    layer.register_callback(EventType::KeyDown, move |ev| {
        let (level, hot, has_children, next_down, next_up) = {
            let s = s1.borrow();
            if s.levels.is_empty() {
                return;
            }
            let level = s.levels.len() - 1;
            let l = &s.levels[level];
            let hot = l.hot;
            let has_children = hot >= 0 && (hot as usize) < l.items.len() && !l.items[hot as usize].children.is_empty();
            let next_down = if l.items.is_empty() { 0 } else { next_selectable(l, if hot < 0 { -1 } else { hot }, 1) };
            let next_up = if l.items.is_empty() { 0 } else { next_selectable(l, if hot < 0 { 0 } else { hot }, -1) };
            (level, hot, has_children, next_down, next_up)
        };
        match ev.key {
            Key::Down => set_hot(&s1, level, next_down),
            Key::Up => set_hot(&s1, level, next_up),
            Key::Right => {
                if hot >= 0 && has_children {
                    choose(&s1, level, hot);
                }
            }
            Key::Left => {
                if level > 0 {
                    close_from(&s1, level);
                }
            }
            Key::Enter => choose(&s1, level, hot),
            Key::Escape => {
                let p = s1.borrow().panel.upgrade();
                if let Some(p) = p {
                    close_menus(&p);
                }
            }
            _ => return,
        }
        ev.stop_propagation();
        ev.prevent_default();
    });
    let s2 = st.clone();
    layer.register_callback(EventType::DetachFromPanel, move |ev| {
        if ev.target != ev.current_target {
            return;
        }
        let f = {
            let mut s = s2.borrow_mut();
            s.levels.clear();
            s.on_closed.take()
        };
        if let Some(f) = f {
            f();
        }
    });
    let lp = panel.overlay().hierarchy_add(layer);
    open_level(&st, items, position, min_width, 0, position.x);
    // The state lives as long as the layer: its callbacks hold it.
    lp.set_user_data(Some(st.clone() as Rc<dyn Any>));
    lp.set_user_value("menuState", true);
    lp.focus();
    st.borrow().levels.first().map_or(lp.el(), |l| l.box_)
}

/// Called when the menu shown by `show_menu` closes (chosen, Escape or a click outside).
pub fn on_menu_closed(menu: Element, f: impl Fn() + 'static) {
    let mut a = Some(menu);
    while let Some(e) = a {
        if e.user_value("menuState").is_some()
            && let Some(st) = e.user_data().and_then(|d| d.downcast::<RefCell<MenuState>>().ok())
        {
            st.borrow_mut().on_closed = Some(Rc::new(f));
            return;
        }
        a = e.parent();
    }
}
