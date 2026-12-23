//! Window docking on UI Toolkit (C++ `DockUITK.h` / `.cpp`).
//!
//! A dock tree (splits and tab groups) is drawn by a toolkit panel (tab bars, splitters, drop-zone overlay); window
//! contents stay in their own windows of the window layer, which [`dock_begin`] places in the tree's cells (an
//! inactive tab is a hidden window, so its begin returns false). Tabs are dragged to other groups, to a group's side
//! (split) or onto their own content (floating). A floating window is a toolkit frame (title bar, close button,
//! resize edges) in a window drawn right behind the window's content; dragged by the title over the dock area it
//! docks the same way.
//!
//! The manager is per thread ([`with_dock`]; C++ `Dock()`); the tree is an arena of nodes. Toolkit callbacks of the
//! chrome only queue actions, handled after the chrome was drawn. The "open" flag of a window (C++ `bool*`) is
//! passed to every [`dock_begin`]; a close button sets it there on the next call.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::rc::Rc;

use zengine_core::Json;
use zengine_math::{Color, Vec2};
use zengine_ui::uitk::{Element, EventType, Label, Painter, Rect, StyleSheet, VisualElement};

use crate::gui;
use crate::host::{LeakOnExit, UiHost};
use crate::theme;

const TAB_BAR_H: f32 = 26.0;
const SPLITTER: f32 = 4.0;
const TITLE_H: f32 = 26.0;
const BORDER: f32 = 4.0;
const MIN_W: f32 = 160.0;
const MIN_H: f32 = 90.0;

const DOCK_USS: &str = r#"
.dock-root { background-color: var(--bg-app); }
.dock-bar {
    position: absolute; flex-direction: row; align-items: flex-end; background-color: var(--bg-chrome); overflow: hidden;
    border-radius: var(--radius-panel) var(--radius-panel) 0 0; padding-left: 2px;
}
.dock-tab {
    flex-direction: row; align-items: center; height: 24px; padding: 0 4px 0 12px; margin: 0 1px 0 0; flex-shrink: 1;
    border-radius: var(--radius-tab) var(--radius-tab) 0 0; min-width: 56px; max-width: 190px;
}
.dock-tab:hover { background-color: var(--bg-hover); }
.dock-tab--active, .dock-tab--active:hover { background-color: var(--bg-panel); }
.dock-tab__title { padding: 0 4px 0 0; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; flex-shrink: 1; color: var(--text-muted); }
.dock-tab:hover .dock-tab__title { color: var(--text-label); }
.dock-tab--active .dock-tab__title { color: var(--text); }
.dock-tab__close { width: 16px; height: 16px; border-radius: var(--radius); flex-shrink: 0; color: var(--text-muted); opacity: 0; }
.dock-tab:hover .dock-tab__close, .dock-tab--active .dock-tab__close { opacity: 1; }
.dock-tab__close:hover { background-color: var(--bg-pressed); color: var(--text-strong); }
.dock-tab--focused, .dock-tab--focused:hover { border-top-width: 2px; border-color: var(--accent); padding-bottom: 2px; }
.dock-tab--focused .dock-tab__title { color: var(--text-strong); }
.dock-bar__fill { flex-grow: 1; flex-shrink: 1; min-width: 0; height: 24px; }
.dock-bar__menu { width: 20px; height: 20px; margin: 0 3px 2px 2px; border-radius: var(--radius); flex-shrink: 0; color: var(--text-muted); }
.dock-bar__menu:hover { background-color: var(--bg-hover); color: var(--text-strong); }
.dock-bar--maximized { background-color: var(--accent-tint); }
.dock-splitter { position: absolute; }
.dock-splitter:hover { background-color: var(--accent); }
.dock-splitter--h { cursor: resize-horizontal; }
.dock-splitter--v { cursor: resize-vertical; }
.dock-drop { position: absolute; background-color: var(--accent-soft); border-width: 2px; border-color: var(--accent); border-radius: var(--radius-panel); }
.dock-drop--root { background-color: var(--accent-soft); border-color: var(--accent-strong); }
.dock-target { position: absolute; border-width: 1px; border-color: var(--accent); border-radius: var(--radius-panel); }
.dock-caret { position: absolute; width: 2px; background-color: var(--accent-strong); border-radius: 1px; }
.dock-ghost { position: absolute; background-color: var(--selection); border-radius: var(--radius-panel); padding: 3px 10px; color: var(--text-strong); box-shadow: 0 4px 10px var(--shadow); }
.dock-ghost__hint { color: var(--accent-strong); padding-left: 6px; }
.float-frame { background-color: var(--bg-chrome); border-width: 1px; border-color: var(--line-strong); border-radius: var(--radius-large); box-shadow: 0 8px 18px var(--shadow); }
.float-frame--focused { border-color: var(--accent); }
.float-title {
    position: absolute; flex-direction: row; align-items: center; padding: 0 4px 0 12px; background-color: var(--bg-chrome);
    border-radius: var(--radius-large) var(--radius-large) 0 0;
}
.float-title__text { flex-grow: 1; flex-shrink: 1; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; color: var(--text-label); }
.float-frame--focused .float-title__text { color: var(--text-strong); }
.float-title .dock-tab__close { opacity: 1; color: var(--text-label); }
.float-edge { position: absolute; }
.float-edge--h { cursor: resize-horizontal; }
.float-edge--v { cursor: resize-vertical; }
.float-edge--nwse { cursor: resize-up-left; }
.float-edge--nesw { cursor: resize-up-right; }
"#;

fn px(v: f32) -> String {
    format!("{}px", v.round() as f64)
}

fn place(e: Element, x: f32, y: f32, w: f32, h: f32) {
    e.set_style("left", &px(x));
    e.set_style("top", &px(y));
    e.set_style("width", &px(w.max(0.0)));
    e.set_style("height", &px(h.max(0.0)));
}

/// Three vertical dots (the tab bar's menu button).
fn menu_glyph(e: Element) {
    e.set_generate_visual_content(move |p: &mut Painter, r: Rect| {
        let c: Color = e.style().color;
        for i in -1..=1 {
            p.begin_path();
            p.arc_to(Vec2::new(r.w * 0.5, r.h * 0.5 + i as f32 * 4.0), 1.1, 0.0, 360.0);
            p.fill(c);
        }
    });
}

fn close_glyph(close: Element) {
    close.set_generate_visual_content(move |p: &mut Painter, r: Rect| {
        let c: Color = close.style().color;
        let (cx, cy, s) = (r.w * 0.5, r.h * 0.5, 3.5);
        p.begin_path();
        p.move_to(Vec2::new(cx - s, cy - s));
        p.line_to(Vec2::new(cx + s, cy + s));
        p.stroke(c, 1.4);
        p.begin_path();
        p.move_to(Vec2::new(cx + s, cy - s));
        p.line_to(Vec2::new(cx - s, cy + s));
        p.stroke(c, 1.4);
    });
}

/// The frame's own window ("###" in a key would make it the content window's id).
fn frame_window_name(key: &str) -> String {
    format!("##Float_{}", key.replace('#', "_"))
}

/// "Title###id" -> "###id", else the name.
pub fn key_of(name: &str) -> String {
    match name.find("###") {
        Some(p) => name[p..].to_string(),
        None => name.to_string(),
    }
}
/// The text before "##".
pub fn title_of(name: &str) -> String {
    match name.find("##") {
        Some(p) => name[..p].to_string(),
        None => name.to_string(),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Zone {
    Center,
    Left,
    Right,
    Top,
    Bottom,
    Float,
    None,
}

pub type NodeId = usize;

#[derive(Clone, Debug, Default)]
pub struct Node {
    pub split: bool,
    /// Vertical: a above b.
    pub vertical: bool,
    pub ratio: f32,
    pub a: Option<NodeId>,
    pub b: Option<NodeId>,
    /// Window keys (leaf).
    pub tabs: Vec<String>,
    pub active: String,
    pub parent: Option<NodeId>,
    /// Layout of this frame (dock-area coordinates).
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub visible: bool,
}

struct WindowInfo {
    name: String,
    title: String,
    closable: bool,
    last_frame: i32,
    last_size: Vec2,
    float_request: bool,
    placed: bool,
    float_pos: Vec2,
    has_frame: bool,
    focused: bool,
    frame_pos: Vec2,
    frame_size: Vec2,
    frame: Option<UiHost>,
    frame_sig: u64,
}

impl Default for WindowInfo {
    fn default() -> Self {
        Self {
            name: String::new(),
            title: String::new(),
            closable: false,
            last_frame: -10,
            last_size: Vec2::new(480.0, 360.0),
            float_request: false,
            placed: false,
            float_pos: Vec2::default(),
            has_frame: false,
            focused: false,
            frame_pos: Vec2::default(),
            frame_size: Vec2::default(),
            frame: None,
            frame_sig: 0,
        }
    }
}

/// What the chrome's toolkit callbacks ask for (handled after the chrome is drawn).
enum Action {
    TabDown {
        leaf: NodeId,
        key: String,
    },
    Close(String),
    SplitterDown(NodeId),
    TitleDown(String),
    EdgeDown(String, i32),
    FrameDown(String),
    /// A window's context menu (tab or floating title right click, the tab bar's menu button).
    Menu {
        key: String,
        floating: bool,
        at: Option<Vec2>,
    },
    Maximize(String),
    DockBack(String),
}

/// A context menu the editor should show for a window (the dock knows no menu items).
#[derive(Clone, Debug, PartialEq)]
pub struct MenuRequest {
    pub key: String,
    pub floating: bool,
    /// Screen position.
    pub pos: Vec2,
}

/// Distance from the dock area's left, right and bottom edges where a drop splits the whole area.
const ROOT_EDGE: f32 = 14.0;
/// Most recently closed windows remembered for "Reopen Closed Window".
const CLOSED_HISTORY: usize = 16;

/// The dock manager (C++ `DockManager`).
pub struct DockManager {
    nodes: Vec<Option<Node>>,
    root: Option<NodeId>,
    windows: BTreeMap<String, WindowInfo>,
    /// Windows docked next to an existing one when they first open (e.g. Animation next to Project).
    pub default_next_to: HashMap<String, String>,
    /// Set when the user changed the layout (saved by the editor).
    pub dirty: bool,
    chrome: Option<UiHost>,
    overlay: Option<UiHost>,
    chrome_sig: u64,
    overlay_sig: u64,
    overlay_ghost: Option<Element>,
    overlay_ghost_pos: (i32, i32),
    pos: Vec2,
    size: Vec2,
    frame: i32,
    actions: Rc<RefCell<Vec<Action>>>,
    close_requests: HashSet<String>,
    split_drag: Option<NodeId>,
    tab_press: String,
    press_at: Vec2,
    dragging: String,
    dragging_floating: bool,
    drop_zone: Zone,
    drop_leaf: Option<NodeId>,
    drop_rect: [f32; 4],
    move_drag: String,
    resize_drag: String,
    move_offset: Vec2,
    resize_mouse: Vec2,
    resize_pos: Vec2,
    resize_size: Vec2,
    resize_edges: i32,
    /// The docked window filling the whole dock area (Shift+Space, double-click on a tab); empty: none.
    maximized: String,
    /// The window with the keyboard focus (its tab is highlighted).
    focused: String,
    menu_request: Option<MenuRequest>,
    /// Tab elements of the chrome (hit testing of tab drops).
    tab_elems: Vec<(NodeId, String, Element)>,
    /// A drop on a tab bar goes before this tab (None: at the end).
    drop_before: Option<String>,
    /// The drop splits the whole dock area (drop_zone is the side).
    drop_root: bool,
    /// The drop is on a tab bar (drop_rect is the insertion caret).
    drop_on_bar: bool,
    /// Where a floating window was docked before (target window, zone, split ratio): "Dock Back".
    last_dock: HashMap<String, (String, Zone, f32)>,
    /// Windows closed by their tab, most recent last.
    closed: Vec<String>,
    /// Escape cancelled the drag: nothing more happens until the mouse button is released.
    drag_cancelled: bool,
}

impl Default for DockManager {
    fn default() -> Self {
        Self {
            nodes: Vec::new(),
            root: None,
            windows: BTreeMap::new(),
            default_next_to: HashMap::new(),
            dirty: false,
            chrome: None,
            overlay: None,
            chrome_sig: 0,
            overlay_sig: 0,
            overlay_ghost: None,
            overlay_ghost_pos: (i32::MIN, i32::MIN),
            pos: Vec2::default(),
            size: Vec2::default(),
            frame: 0,
            actions: Rc::new(RefCell::new(Vec::new())),
            close_requests: HashSet::new(),
            split_drag: None,
            tab_press: String::new(),
            press_at: Vec2::default(),
            dragging: String::new(),
            dragging_floating: false,
            drop_zone: Zone::None,
            drop_leaf: None,
            drop_rect: [0.0; 4],
            move_drag: String::new(),
            resize_drag: String::new(),
            move_offset: Vec2::default(),
            resize_mouse: Vec2::default(),
            resize_pos: Vec2::default(),
            resize_size: Vec2::default(),
            resize_edges: 0,
            maximized: String::new(),
            focused: String::new(),
            menu_request: None,
            tab_elems: Vec::new(),
            drop_before: None,
            drop_root: false,
            drop_on_bar: false,
            last_dock: HashMap::new(),
            closed: Vec::new(),
            drag_cancelled: false,
        }
    }
}

thread_local! {
    static DOCK: RefCell<LeakOnExit<DockManager>> = const { RefCell::new(LeakOnExit(None)) };
}

/// The thread's dock manager (C++ `Dock()`). Do not call dock functions from inside `f`.
pub fn with_dock<R>(f: impl FnOnce(&mut DockManager) -> R) -> R {
    let mut d = DOCK.with(|d| d.borrow_mut().0.take()).unwrap_or_default();
    let r = f(&mut d);
    DOCK.with(|slot| slot.borrow_mut().0 = Some(d));
    r
}

/// Drops the manager (tests).
pub fn reset_dock() {
    let d = DOCK.with(|d| d.borrow_mut().0.take());
    drop(d);
}

/// gui::begin for dockable editor windows (placed by the dock tree; false for an inactive tab). `open`: the
/// window's visibility flag (a close button clears it). [`gui::end`] must be called either way.
pub fn dock_begin(name: &str, open: Option<&mut bool>, flags: i32) -> bool {
    with_dock(|d| d.begin(name, open, flags))
}

impl DockManager {
    fn alloc(&mut self, n: Node) -> NodeId {
        if let Some(i) = self.nodes.iter().position(|x| x.is_none()) {
            self.nodes[i] = Some(n);
            i
        } else {
            self.nodes.push(Some(n));
            self.nodes.len() - 1
        }
    }
    pub fn node(&self, id: NodeId) -> &Node {
        self.nodes[id].as_ref().expect("live node")
    }
    fn node_mut(&mut self, id: NodeId) -> &mut Node {
        self.nodes[id].as_mut().expect("live node")
    }
    pub fn root(&self) -> Option<NodeId> {
        self.root
    }
    pub fn is_empty(&self) -> bool {
        self.root.is_none()
    }

    // ------------------------------------------------------------------ tree

    fn node_from_json(&mut self, j: &Json, parent: Option<NodeId>) -> Option<NodeId> {
        let o = j.as_object()?;
        if o.contains_key("split") {
            let vertical = j.get("split").and_then(|v| v.as_str()).unwrap_or("h") == "v";
            let ratio = (j.get("ratio").and_then(|v| v.as_f64()).unwrap_or(0.5) as f32).clamp(0.02, 0.98);
            let id = self.alloc(Node { split: true, vertical, ratio, parent, ..Default::default() });
            let a = self.node_from_json(j.get("a").unwrap_or(&Json::Null), Some(id));
            let b = self.node_from_json(j.get("b").unwrap_or(&Json::Null), Some(id));
            if a.is_none() || b.is_none() {
                // A split with one side collapses into that side.
                self.nodes[id] = None;
                let only = a.or(b)?;
                self.node_mut(only).parent = parent;
                return Some(only);
            }
            let n = self.node_mut(id);
            n.a = a;
            n.b = b;
            return Some(id);
        }
        let tabs: Vec<String> = j
            .get("tabs")
            .and_then(|t| t.as_array())
            .map(|a| a.iter().filter_map(|t| t.as_str().map(String::from)).collect())
            .unwrap_or_default();
        let active = j
            .get("active")
            .and_then(|v| v.as_str())
            .map(String::from)
            .unwrap_or_else(|| tabs.first().cloned().unwrap_or_default());
        Some(self.alloc(Node { tabs, active, parent, ratio: 0.5, ..Default::default() }))
    }

    fn node_to_json(&self, id: Option<NodeId>) -> Json {
        let Some(id) = id else { return Json::Null };
        let n = self.node(id);
        let mut o = serde_json::Map::new();
        if n.split {
            o.insert("split".into(), Json::from(if n.vertical { "v" } else { "h" }));
            o.insert("ratio".into(), Json::from(n.ratio as f64));
            o.insert("a".into(), self.node_to_json(n.a));
            o.insert("b".into(), self.node_to_json(n.b));
        } else {
            o.insert("tabs".into(), Json::Array(n.tabs.iter().map(|t| Json::from(t.as_str())).collect()));
            o.insert("active".into(), Json::from(n.active.as_str()));
        }
        Json::Object(o)
    }

    /// Builds a tree from a description: {"split": "h"|"v", "ratio": r, "a": {...}, "b": {...}} or {"tabs": [...],
    /// "active": k}, plus "floating": {key: [x, y, w, h]} on the root.
    pub fn load(&mut self, j: &Json) {
        self.nodes.clear();
        self.root = self.node_from_json(j, None);
        if let Some(r) = self.root {
            self.node_mut(r).parent = None;
            let n = self.node(r);
            if !n.split && n.tabs.is_empty() {
                self.nodes.clear();
                self.root = None;
            }
        }
        if let Some(fl) = j.get("floating").and_then(|f| f.as_object()) {
            for (k, r) in fl {
                let Some(a) = r.as_array().filter(|a| a.len() == 4) else { continue };
                let f = |i: usize| a[i].as_f64().unwrap_or(0.0) as f32;
                let w = self.windows.entry(k.clone()).or_default();
                w.has_frame = true;
                w.frame_pos = Vec2::new(f(0), f(1));
                w.frame_size = Vec2::new(f(2), f(3));
            }
        }
        self.split_drag = None;
        self.drop_leaf = None;
        self.maximized.clear();
        self.chrome_sig = 0;
    }

    pub fn save(&self) -> Json {
        let mut j = self.node_to_json(self.root);
        if !j.is_object() {
            j = serde_json::json!({"tabs": []});
        }
        let mut fl = serde_json::Map::new();
        for (k, w) in &self.windows {
            if w.has_frame && self.find_leaf(k).is_none() {
                fl.insert(
                    k.clone(),
                    Json::Array(
                        [w.frame_pos.x, w.frame_pos.y, w.frame_size.x, w.frame_size.y]
                            .iter()
                            .map(|&v| Json::from(v as f64))
                            .collect(),
                    ),
                );
            }
        }
        if !fl.is_empty() {
            j["floating"] = Json::Object(fl);
        }
        j
    }

    /// The group (leaf) holding the window `key`.
    pub fn find_leaf(&self, key: &str) -> Option<NodeId> {
        fn walk(d: &DockManager, n: Option<NodeId>, key: &str) -> Option<NodeId> {
            let id = n?;
            let node = d.node(id);
            if !node.split {
                return node.tabs.iter().any(|t| t == key).then_some(id);
            }
            walk(d, node.a, key).or_else(|| walk(d, node.b, key))
        }
        walk(self, self.root, key)
    }

    /// The screen rectangle (position, size) of the tab bar of the group a docked window is in.
    pub fn tab_bar_rect(&self, name: &str) -> Option<(Vec2, Vec2)> {
        let n = self.node(self.find_leaf(&key_of(name))?);
        Some((Vec2::new(self.pos.x + n.x, self.pos.y + n.y), Vec2::new(n.w, TAB_BAR_H)))
    }

    pub fn is_docked(&self, name: &str) -> bool {
        self.find_leaf(&key_of(name)).is_some()
    }

    fn visible(&self, key: &str) -> bool {
        self.windows.get(key).is_some_and(|w| w.last_frame >= self.frame - 1)
    }

    /// Removes a window from its group; an empty group goes away and its sibling takes the parent's place.
    fn remove(&mut self, key: &str) {
        let Some(leaf) = self.find_leaf(key) else { return };
        {
            let n = self.node_mut(leaf);
            n.tabs.retain(|t| t != key);
            if n.active == key {
                n.active = n.tabs.first().cloned().unwrap_or_default();
            }
            if !n.tabs.is_empty() {
                return;
            }
        }
        let Some(parent) = self.node(leaf).parent else {
            self.nodes.clear();
            self.root = None;
            return;
        };
        let p = self.node(parent).clone();
        let sibling = if p.a == Some(leaf) { p.b } else { p.a }.expect("split has two sides");
        self.nodes[leaf] = None;
        self.nodes[parent] = None;
        let grand = p.parent;
        self.node_mut(sibling).parent = grand;
        match grand {
            None => self.root = Some(sibling),
            Some(g) => {
                let gn = self.node_mut(g);
                if gn.a == Some(parent) {
                    gn.a = Some(sibling);
                } else {
                    gn.b = Some(sibling);
                }
            }
        }
        if self.split_drag == Some(parent) {
            self.split_drag = None;
        }
    }

    /// Docks `name` relative to the group holding `target` (Float: undocks it at the mouse).
    pub fn dock(&mut self, name: &str, target: &str, zone: Zone) {
        let (key, tkey) = (key_of(name), key_of(target));
        if zone == Zone::None {
            return;
        }
        self.maximized.clear();
        if zone == Zone::Float {
            self.float_at(&key, gui::mouse_pos());
            return;
        }
        if key == tkey && zone == Zone::Center {
            return;
        }
        // Docking next to itself as the only tab of its group would remove the target: nothing to do.
        if let Some(t) = self.find_leaf(&tkey) {
            let n = self.node(t);
            if n.tabs.len() == 1 && n.tabs[0] == key {
                return;
            }
        }
        self.remove(&key);
        let Some(target_leaf) = self.find_leaf(&tkey) else {
            if self.root.is_none() {
                let id = self.alloc(Node { tabs: vec![key.clone()], active: key, ratio: 0.5, ..Default::default() });
                self.root = Some(id);
                self.dirty = true;
            }
            return;
        };
        if zone == Zone::Center {
            let n = self.node_mut(target_leaf);
            n.tabs.push(key.clone());
            n.active = key;
        } else {
            // The leaf becomes a split of (old content, new group) in the right order.
            let (tabs, active) = {
                let n = self.node_mut(target_leaf);
                (std::mem::take(&mut n.tabs), std::mem::take(&mut n.active))
            };
            let old = self.alloc(Node { tabs, active, parent: Some(target_leaf), ratio: 0.5, ..Default::default() });
            let fresh = self.alloc(Node {
                tabs: vec![key.clone()],
                active: key,
                parent: Some(target_leaf),
                ratio: 0.5,
                ..Default::default()
            });
            let first = matches!(zone, Zone::Left | Zone::Top);
            let n = self.node_mut(target_leaf);
            n.split = true;
            n.vertical = matches!(zone, Zone::Top | Zone::Bottom);
            n.ratio = if first { 0.35 } else { 0.65 };
            if first {
                n.a = Some(fresh);
                n.b = Some(old);
            } else {
                n.a = Some(old);
                n.b = Some(fresh);
            }
        }
        self.dirty = true;
    }

    /// Shows the window's tab (docked) or brings it to the front (floating).
    pub fn focus(&mut self, name: &str) {
        let key = key_of(name);
        if let Some(leaf) = self.find_leaf(&key) {
            self.node_mut(leaf).active = key.clone();
        }
        let wname = self.windows.get(&key).map(|w| w.name.clone()).unwrap_or_else(|| name.to_string());
        gui::set_window_focus(&wname);
    }

    // ------------------------------------------------------------------ window commands

    /// The first window key of a subtree.
    fn first_tab(&self, id: Option<NodeId>) -> Option<String> {
        let n = self.node(id?);
        if n.split {
            return self.first_tab(n.a).or_else(|| self.first_tab(n.b));
        }
        n.tabs.first().cloned()
    }

    /// Where a docked window is, as a dock() call that would put it back: a tab next to another window, or a side of
    /// its sibling (with the split's ratio).
    fn place_of(&self, key: &str) -> Option<(String, Zone, f32)> {
        let leaf = self.find_leaf(key)?;
        let n = self.node(leaf);
        if let Some(other) = n.tabs.iter().find(|t| *t != key) {
            return Some((other.clone(), Zone::Center, 0.5));
        }
        let p = self.node(n.parent?);
        let first = p.a == Some(leaf);
        let target = self.first_tab(if first { p.b } else { p.a })?;
        let zone = match (p.vertical, first) {
            (true, true) => Zone::Top,
            (true, false) => Zone::Bottom,
            (false, true) => Zone::Left,
            (false, false) => Zone::Right,
        };
        Some((target, zone, p.ratio))
    }

    /// Undocks a window into a floating frame whose title is at `screen` (where it was docked is remembered).
    pub fn float_at(&mut self, name: &str, screen: Vec2) {
        let key = key_of(name);
        if let Some(place) = self.place_of(&key) {
            self.last_dock.insert(key.clone(), place);
        }
        if self.maximized == key {
            self.maximized.clear();
        }
        self.remove(&key);
        let w = self.windows.entry(key).or_default();
        w.float_request = true;
        w.float_pos = screen;
        self.dirty = true;
    }

    /// Undocks a window next to where its tab is.
    pub fn undock(&mut self, name: &str) {
        let key = key_of(name);
        let at = match self.find_leaf(&key) {
            Some(l) => {
                let n = self.node(l);
                Vec2::new(self.pos.x + n.x + 90.0, self.pos.y + n.y + TAB_BAR_H + 24.0)
            }
            None => return,
        };
        self.float_at(&key, at);
    }

    /// Splits the whole dock area: the window takes a side of it (Left, Right, Top or Bottom).
    pub fn dock_root(&mut self, name: &str, zone: Zone) {
        let key = key_of(name);
        if !matches!(zone, Zone::Left | Zone::Right | Zone::Top | Zone::Bottom) {
            return;
        }
        self.maximized.clear();
        self.remove(&key);
        let fresh = self.alloc(Node { tabs: vec![key.clone()], active: key, ratio: 0.5, ..Default::default() });
        self.dirty = true;
        let Some(old) = self.root else {
            self.root = Some(fresh);
            return;
        };
        let first = matches!(zone, Zone::Left | Zone::Top);
        let split = self.alloc(Node {
            split: true,
            vertical: matches!(zone, Zone::Top | Zone::Bottom),
            ratio: if first { 0.22 } else { 0.78 },
            a: Some(if first { fresh } else { old }),
            b: Some(if first { old } else { fresh }),
            ..Default::default()
        });
        self.node_mut(fresh).parent = Some(split);
        self.node_mut(old).parent = Some(split);
        self.root = Some(split);
    }

    /// Moves a tab within its group: before the tab `before` (None: to the end).
    pub fn move_tab(&mut self, name: &str, before: Option<&str>) {
        let key = key_of(name);
        let Some(leaf) = self.find_leaf(&key) else { return };
        let n = self.node_mut(leaf);
        let old = n.tabs.clone();
        n.tabs.retain(|t| *t != key);
        let at = before.and_then(|b| n.tabs.iter().position(|t| t == b)).unwrap_or(n.tabs.len());
        n.tabs.insert(at, key.clone());
        n.active = key;
        if n.tabs != old {
            self.dirty = true;
        }
        self.chrome_sig = 0;
    }

    /// The largest docked group (by area of the last layout), preferring visible ones.
    fn largest_leaf(&self) -> Option<NodeId> {
        let leaves = self.nodes.iter().enumerate().filter_map(|(i, n)| {
            n.as_ref().filter(|n| !n.split && !n.tabs.is_empty()).map(|n| (i, n.visible, n.w * n.h))
        });
        leaves.max_by(|a, b| (a.1, a.2).partial_cmp(&(b.1, b.2)).unwrap_or(std::cmp::Ordering::Equal)).map(|l| l.0)
    }

    /// Docks a floating window back where it was docked before (else as a tab of the largest group).
    pub fn dock_back(&mut self, name: &str) {
        let key = key_of(name);
        if self.find_leaf(&key).is_some() {
            return;
        }
        if self.root.is_none() {
            let id = self.alloc(Node { tabs: vec![key.clone()], active: key, ratio: 0.5, ..Default::default() });
            self.root = Some(id);
            self.dirty = true;
            return;
        }
        if let Some((t, z, ratio)) = self.last_dock.get(&key).cloned()
            && t != key
            && self.find_leaf(&t).is_some()
        {
            self.dock(&key, &t, z);
            if z != Zone::Center
                && let Some(p) = self.find_leaf(&key).and_then(|l| self.node(l).parent)
            {
                self.node_mut(p).ratio = ratio;
            }
            return;
        }
        if let Some(l) = self.largest_leaf() {
            let t = self.node(l).tabs[0].clone();
            self.dock(&key, &t, Zone::Center);
        }
    }

    /// Docks every floating window back.
    pub fn dock_all_floating(&mut self) {
        for k in self.floating() {
            self.dock_back(&k);
        }
    }

    /// The maximized window ("" when none).
    pub fn maximized(&self) -> &str {
        &self.maximized
    }

    /// Maximizes a docked window to the whole dock area, or restores the layout when it is the maximized one.
    pub fn toggle_maximize(&mut self, name: &str) {
        let key = key_of(name);
        if !self.maximized.is_empty() {
            self.maximized.clear();
        } else if let Some(leaf) = self.find_leaf(&key) {
            self.node_mut(leaf).active = key.clone();
            self.maximized = key;
        }
        self.chrome_sig = 0;
    }

    /// The window with the keyboard focus ("" when none).
    pub fn focused_key(&self) -> &str {
        &self.focused
    }

    /// The window key of a gui window (a docked or floating window's content, or a floating frame).
    fn key_for_window(&self, name: &str) -> Option<String> {
        if name.starts_with("##Float_") {
            return self.windows.keys().find(|k| frame_window_name(k) == name).cloned();
        }
        self.windows.iter().find(|(_, w)| w.name == name).map(|(k, _)| k.clone())
    }

    /// The window under the mouse: a floating or docked window's content, or the group whose tab bar it is over
    /// (None over menus, popups and the editor's bars).
    pub fn hovered_key(&self) -> Option<String> {
        let name = gui::window_name(gui::hovered_window()?);
        if let Some(k) = self.key_for_window(&name) {
            return Some(k);
        }
        if name != "##DockHost" {
            return None;
        }
        let m = gui::mouse_pos();
        let leaf = self.leaf_at(self.root, m.x - self.pos.x, m.y - self.pos.y)?;
        Some(self.node(leaf).active.clone()).filter(|a| !a.is_empty())
    }

    /// Whether a window has a close button (it was drawn with an open flag).
    pub fn closable(&self, name: &str) -> bool {
        self.windows.get(&key_of(name)).is_some_and(|w| w.closable)
    }

    /// The window's title as its tab shows it.
    pub fn title(&self, name: &str) -> String {
        let key = key_of(name);
        self.windows.get(&key).map(|w| w.title.clone()).unwrap_or_else(|| title_of(name))
    }

    /// Asks a window to close (its open flag is cleared at its next begin).
    pub fn close(&mut self, name: &str) {
        let key = key_of(name);
        if self.closable(&key) {
            self.close_requests.insert(key);
        }
    }

    /// The tabs shown in the window's group, in order (just the window when it floats).
    pub fn group_tabs(&self, name: &str) -> Vec<String> {
        let key = key_of(name);
        match self.find_leaf(&key) {
            Some(l) => self.node(l).tabs.iter().filter(|t| self.visible(t)).cloned().collect(),
            None => vec![key],
        }
    }

    /// Closes the other closable tabs of the window's group.
    pub fn close_others(&mut self, name: &str) {
        let key = key_of(name);
        for t in self.group_tabs(&key) {
            if t != key {
                self.close(&t);
            }
        }
    }

    /// Shows the next (`step` 1) or previous (-1) tab of the window's group and focuses it.
    pub fn cycle_tab(&mut self, name: &str, step: i32) {
        let tabs = self.group_tabs(name);
        if tabs.len() < 2 {
            return;
        }
        let key = key_of(name);
        let i = tabs.iter().position(|t| *t == key).unwrap_or(0) as i32;
        let next = tabs[(i + step).rem_euclid(tabs.len() as i32) as usize].clone();
        self.focus(&next);
        self.chrome_sig = 0;
    }

    /// The context menu a window asked for (taken once).
    pub fn take_menu_request(&mut self) -> Option<MenuRequest> {
        self.menu_request.take()
    }

    /// Asks for a window's context menu (tests and automation; the chrome does it on a right click).
    pub fn request_menu(&mut self, name: &str, pos: Vec2) {
        let key = key_of(name);
        let floating = self.find_leaf(&key).is_none();
        self.menu_request = Some(MenuRequest { key, floating, pos });
    }

    /// Windows closed with their close button or a close command, most recent last.
    pub fn closed_windows(&self) -> &[String] {
        &self.closed
    }

    /// Forgets a closed window (it was reopened).
    pub fn forget_closed(&mut self, name: &str) {
        let key = key_of(name);
        self.closed.retain(|k| *k != key);
    }

    // ------------------------------------------------------------------ layout

    fn layout(&mut self, id: NodeId, x: f32, y: f32, w: f32, h: f32) {
        {
            let n = self.node_mut(id);
            n.x = x;
            n.y = y;
            n.w = w;
            n.h = h;
        }
        let n = self.node(id).clone();
        if !n.split {
            let any = n.tabs.iter().any(|t| self.visible(t));
            let mut active = n.active.clone();
            if any
                && !self.visible(&active)
                && let Some(t) = n.tabs.iter().find(|t| self.visible(t))
            {
                active = t.clone();
            }
            let node = self.node_mut(id);
            node.visible = any;
            node.active = active;
            return;
        }
        // Lay out with the children's visibility of this frame: a side with nothing open gives its space away.
        let (a, b) = (n.a.expect("a"), n.b.expect("b"));
        self.layout(a, x, y, w, h);
        self.layout(b, x, y, w, h);
        let (av, bv) = (self.node(a).visible, self.node(b).visible);
        self.node_mut(id).visible = av || bv;
        if av && bv {
            if n.vertical {
                let ha = ((h - SPLITTER) * n.ratio).round();
                self.layout(a, x, y, w, ha);
                self.layout(b, x, y + ha + SPLITTER, w, h - ha - SPLITTER);
            } else {
                let wa = ((w - SPLITTER) * n.ratio).round();
                self.layout(a, x, y, wa, h);
                self.layout(b, x + wa + SPLITTER, y, w - wa - SPLITTER, h);
            }
        }
    }

    /// Lays the tree out in a `size` area without drawing (tests, hit testing).
    pub fn layout_area(&mut self, size: Vec2) {
        let Some(r) = self.root else { return };
        self.layout(r, 0.0, 0.0, size.x, size.y);
        if self.maximized.is_empty() {
            return;
        }
        // A maximized window's group takes the whole area; every other group is hidden. It is restored when the
        // window closes or leaves the tree.
        let Some(leaf) = self.find_leaf(&self.maximized).filter(|_| self.visible(&self.maximized)) else {
            self.maximized.clear();
            return;
        };
        for n in self.nodes.iter_mut().flatten() {
            n.visible = false;
        }
        let key = self.maximized.clone();
        let mut at = Some(leaf);
        while let Some(id) = at {
            let n = self.node_mut(id);
            (n.visible, n.x, n.y, n.w, n.h) = (true, 0.0, 0.0, size.x, size.y);
            at = n.parent;
        }
        self.node_mut(leaf).active = key;
    }

    fn leaf_at(&self, id: Option<NodeId>, x: f32, y: f32) -> Option<NodeId> {
        let id = id?;
        let n = self.node(id);
        if !n.visible || x < n.x || y < n.y || x >= n.x + n.w || y >= n.y + n.h {
            return None;
        }
        if !n.split {
            return Some(id);
        }
        self.leaf_at(n.a, x, y).or_else(|| self.leaf_at(n.b, x, y))
    }

    // ------------------------------------------------------------------ chrome

    fn signature(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        self.maximized.hash(&mut h);
        fn walk(d: &DockManager, id: Option<NodeId>, h: &mut std::collections::hash_map::DefaultHasher) {
            let Some(id) = id else { return };
            let n = d.node(id);
            if !n.visible {
                return;
            }
            (n.split, n.x.to_bits(), n.y.to_bits(), n.w.to_bits(), n.h.to_bits()).hash(h);
            if n.split {
                walk(d, n.a, h);
                walk(d, n.b, h);
                return;
            }
            n.active.hash(h);
            (n.active == d.focused).hash(h);
            for t in &n.tabs {
                if d.visible(t) {
                    let w = d.windows.get(t);
                    w.map_or(t.as_str(), |w| w.title.as_str()).hash(h);
                    w.is_some_and(|w| w.closable).hash(h);
                }
            }
        }
        walk(self, self.root, &mut h);
        h.finish().max(1)
    }

    fn build_chrome(&mut self) {
        let root = self.chrome.as_ref().expect("chrome").root();
        root.clear();
        self.tab_elems.clear();
        let actions = self.actions.clone();
        let mut stack = vec![self.root];
        while let Some(id) = stack.pop() {
            let Some(id) = id else { continue };
            let n = self.node(id).clone();
            if !n.visible {
                continue;
            }
            if n.split {
                let (a, b) = (n.a.expect("a"), n.b.expect("b"));
                if self.node(a).visible && self.node(b).visible {
                    let sp = root.add(VisualElement::new()).el();
                    sp.add_class("dock-splitter");
                    sp.add_class(if n.vertical { "dock-splitter--v" } else { "dock-splitter--h" });
                    let bn = self.node(b);
                    if n.vertical {
                        place(sp, n.x, bn.y - SPLITTER, n.w, SPLITTER);
                    } else {
                        place(sp, bn.x - SPLITTER, n.y, SPLITTER, n.h);
                    }
                    let q = actions.clone();
                    sp.register_callback(EventType::PointerDown, move |e| {
                        if e.button == 0 {
                            q.borrow_mut().push(Action::SplitterDown(id));
                        }
                        e.stop_propagation();
                    });
                }
                stack.push(n.b);
                stack.push(n.a);
                continue;
            }
            let bar = root.add(VisualElement::new()).el();
            bar.add_class("dock-bar");
            let maximized = !self.maximized.is_empty() && n.tabs.contains(&self.maximized);
            bar.enable_class("dock-bar--maximized", maximized);
            place(bar, n.x, n.y, n.w, TAB_BAR_H);
            for key in &n.tabs {
                if !self.visible(key) {
                    continue;
                }
                let (title, closable) =
                    self.windows.get(key).map(|w| (w.title.clone(), w.closable)).unwrap_or_default();
                let tab = bar.add(VisualElement::new()).el();
                tab.add_class("dock-tab");
                tab.enable_class("dock-tab--active", *key == n.active);
                tab.enable_class("dock-tab--focused", *key == n.active && *key == self.focused);
                tab.set_tooltip(&title);
                tab.add(Label::new(&title)).add_class("dock-tab__title");
                self.tab_elems.push((id, key.clone(), tab));
                let (q, k) = (actions.clone(), key.clone());
                tab.register_callback(EventType::PointerDown, move |e| {
                    match e.button {
                        0 if e.click_count >= 2 => q.borrow_mut().push(Action::Maximize(k.clone())),
                        0 => q.borrow_mut().push(Action::TabDown { leaf: id, key: k.clone() }),
                        // Middle click closes.
                        2 => q.borrow_mut().push(Action::Close(k.clone())),
                        _ => {}
                    }
                });
                let (q, k) = (actions.clone(), key.clone());
                tab.register_callback(EventType::ContextClick, move |e| {
                    e.stop_propagation();
                    q.borrow_mut().push(Action::Menu { key: k.clone(), floating: false, at: None });
                });
                if closable {
                    let close = tab.add(VisualElement::new()).el();
                    close.add_class("dock-tab__close");
                    close.set_tooltip("Close");
                    close_glyph(close);
                    let (q, k) = (actions.clone(), key.clone());
                    close.register_callback(EventType::PointerDown, move |e| {
                        e.stop_propagation();
                        if e.button == 0 {
                            q.borrow_mut().push(Action::Close(k.clone()));
                        }
                    });
                }
            }
            // The empty rest of the bar (double-click maximizes, right click opens the menu) and the menu button.
            let active = n.active.clone();
            let fill = bar.add(VisualElement::new()).el();
            fill.add_class("dock-bar__fill");
            let (q, k) = (actions.clone(), active.clone());
            fill.register_callback(EventType::PointerDown, move |e| {
                if e.button == 0 && e.click_count >= 2 {
                    q.borrow_mut().push(Action::Maximize(k.clone()));
                }
            });
            let (q, k) = (actions.clone(), active.clone());
            fill.register_callback(EventType::ContextClick, move |e| {
                e.stop_propagation();
                q.borrow_mut().push(Action::Menu { key: k.clone(), floating: false, at: None });
            });
            let mb = bar.add(VisualElement::new()).el();
            mb.add_class("dock-bar__menu");
            mb.set_tooltip(if maximized {
                "Window options (maximized: Shift+Space restores)"
            } else {
                "Window options"
            });
            menu_glyph(mb);
            let (q, k) = (actions.clone(), active);
            mb.register_callback(EventType::PointerDown, |e| e.stop_propagation());
            mb.register_callback(EventType::Click, move |e| {
                e.stop_propagation();
                let r = mb.world_bound();
                q.borrow_mut().push(Action::Menu {
                    key: k.clone(),
                    floating: false,
                    at: Some(Vec2::new(r.x, r.y + r.h)),
                });
            });
        }
    }

    fn handle_actions(&mut self) {
        let actions = std::mem::take(&mut *self.actions.borrow_mut());
        for a in actions {
            match a {
                Action::TabDown { leaf, key } => {
                    if self.nodes.get(leaf).is_some_and(|n| n.is_some()) {
                        self.node_mut(leaf).active = key.clone();
                    }
                    if let Some(w) = self.windows.get(&key) {
                        gui::set_window_focus(&w.name);
                    }
                    self.tab_press = key;
                    self.press_at = gui::mouse_pos();
                    self.chrome_sig = 0;
                }
                Action::Close(key) => {
                    if self.windows.get(&key).is_some_and(|w| w.closable) {
                        self.close_requests.insert(key);
                    }
                }
                Action::SplitterDown(id) => {
                    if self.nodes.get(id).is_some_and(|n| n.is_some()) {
                        self.split_drag = Some(id);
                    }
                }
                Action::DockBack(key) => {
                    self.move_drag.clear();
                    self.dragging.clear();
                    self.dock_back(&key);
                }
                Action::TitleDown(key) => {
                    let mouse = gui::mouse_pos();
                    let w = self.windows.entry(key.clone()).or_default();
                    gui::set_window_focus(&w.name);
                    self.move_offset = mouse - w.frame_pos;
                    self.move_drag = key;
                    self.press_at = mouse;
                }
                Action::EdgeDown(key, mask) => {
                    let w = self.windows.entry(key.clone()).or_default();
                    gui::set_window_focus(&w.name);
                    self.resize_pos = w.frame_pos;
                    self.resize_size = w.frame_size;
                    self.resize_drag = key;
                    self.resize_edges = mask;
                    self.resize_mouse = gui::mouse_pos();
                }
                Action::FrameDown(key) => {
                    if let Some(w) = self.windows.get(&key) {
                        gui::set_window_focus(&w.name);
                    }
                }
                Action::Menu { key, floating, at } => {
                    if let Some(w) = self.windows.get(&key) {
                        gui::set_window_focus(&w.name);
                    }
                    let pos = at.map_or_else(gui::mouse_pos, |p| p + self.pos);
                    self.tab_press.clear();
                    self.menu_request = Some(MenuRequest { key, floating, pos });
                }
                Action::Maximize(key) => {
                    self.tab_press.clear();
                    self.toggle_maximize(&key);
                }
            }
        }
    }

    /// Lays out and draws the chrome in the given screen rectangle (C++ `BeginFrame`).
    pub fn begin_frame(&mut self, pos: Vec2, size: Vec2) {
        self.frame += 1;
        self.pos = pos;
        self.size = size;
        if self.chrome.is_none() {
            let chrome = UiHost::new("Dock");
            chrome.panel().add_theme_sheet(StyleSheet::parse(DOCK_USS, "builtin:dock.uss"));
            chrome.root().add_class("dock-root");
            let overlay = UiHost::new("Dock Overlay");
            overlay.panel().add_theme_sheet(StyleSheet::parse(DOCK_USS, "builtin:dock.uss"));
            overlay.root().set_inline_style("background-color: rgba(0, 0, 0, 0)");
            self.chrome = Some(chrome);
            self.overlay = Some(overlay);
        }
        self.layout_area(size);
        // The last window that had the focus (clicks on the tab bars, menus and popups keep it).
        if let Some(k) = gui::focused_window().and_then(|w| self.key_for_window(&gui::window_name(w))) {
            self.focused = k;
        }
        let sig = self.signature();
        if sig != self.chrome_sig {
            self.chrome_sig = sig;
            self.build_chrome();
        }
        // The chrome lives in a background window behind the docked windows.
        gui::set_next_window_pos(pos);
        gui::set_next_window_size(size);
        gui::begin("##DockHost", gui::flags::NO_BRING_TO_FRONT_ON_FOCUS);
        if let Some(w) = gui::current_window() {
            gui::bring_window_to_display_back(w);
        }
        self.chrome.as_mut().expect("chrome").draw("dock", Vec2::default());
        gui::end();
        self.handle_actions();
    }

    /// Use instead of gui::begin for dockable windows.
    pub fn begin(&mut self, name: &str, open: Option<&mut bool>, flags: i32) -> bool {
        let key = key_of(name);
        let frame = self.frame;
        let closable = open.is_some();
        if self.close_requests.remove(&key)
            && let Some(o) = open
        {
            *o = false;
            self.closed.retain(|k| *k != key);
            self.closed.push(key.clone());
            if self.closed.len() > CLOSED_HISTORY {
                self.closed.remove(0);
            }
            if self.maximized == key {
                self.maximized.clear();
            }
        }
        let first_seen;
        let placed;
        {
            let info = self.windows.entry(key.clone()).or_default();
            info.name = name.to_string();
            info.title = title_of(name);
            info.closable = closable;
            first_seen = info.last_frame < frame - 1;
            info.last_frame = frame;
            placed = info.placed;
            info.placed = true;
        }
        // Windows that open for the first time next to a known one (e.g. Animation next to Project).
        if !placed
            && self.find_leaf(&key).is_none()
            && let Some(next) = self.default_next_to.get(&key).cloned()
            && self.find_leaf(&next).is_some()
        {
            self.dock(&key, &next, Zone::Center);
        }
        if let Some(leaf) = self.find_leaf(&key) {
            let n = self.node(leaf);
            let shown = n.visible && n.active == key && n.w > 0.0 && !first_seen;
            if !shown {
                // Inactive tab (or just opened: laid out next frame): a hidden window, begin returns false.
                gui::set_next_window_size(Vec2::default());
                return gui::begin(
                    name,
                    flags | gui::flags::HIDDEN | gui::flags::NO_INPUTS | gui::flags::NO_BRING_TO_FRONT_ON_FOCUS,
                );
            }
            let p = Vec2::new(self.pos.x + n.x, self.pos.y + n.y + TAB_BAR_H);
            let s = Vec2::new(n.w, (n.h - TAB_BAR_H).max(1.0));
            gui::set_next_window_pos(p);
            gui::set_next_window_size(s);
            if let Some(info) = self.windows.get_mut(&key) {
                info.last_size = s;
            }
            let r = gui::begin(name, flags | gui::flags::NO_BRING_TO_FRONT_ON_FOCUS);
            // The window background under its panels.
            gui::add_rect_filled(p, Vec2::new(p.x + s.x, p.y + s.y), theme::color("bg-panel"));
            // Docked windows stay right above the dock host (below floating windows and popups).
            if let Some(host) = gui::find_window_by_name("##DockHost") {
                if let Some(cur) = gui::current_window() {
                    gui::bring_window_to_display_back(cur);
                }
                gui::bring_window_to_display_back(host);
            }
            return r;
        }
        // Floating: the toolkit frame in its own window, the content window inside it and drawn right above it.
        let size = self.size;
        let pos = self.pos;
        let raise;
        {
            let info = self.windows.get_mut(&key).expect("info");
            if info.float_request {
                info.has_frame = true;
                info.frame_pos = Vec2::new(info.float_pos.x - 60.0, info.float_pos.y - TITLE_H * 0.5);
                info.frame_size = Vec2::new(
                    (info.last_size.x + BORDER * 2.0).min(size.x * 0.6),
                    (info.last_size.y + TITLE_H + BORDER).min(size.y * 0.7),
                );
                // Fully inside the viewport where possible.
                let vs = gui::viewport_size();
                info.frame_pos.x = info.frame_pos.x.min(vs.x - info.frame_size.x).max(0.0);
                info.frame_pos.y = info.frame_pos.y.min(vs.y - info.frame_size.y).max(0.0);
            } else if !info.has_frame {
                info.has_frame = true;
                // A size the window asked for (set_next_window_size before dock_begin), else the last known one.
                let mut want = gui::peek_next_window_size().unwrap_or(info.last_size);
                want.x = want.x.min(size.x * 0.9);
                want.y = want.y.min(size.y * 0.9);
                info.frame_size = Vec2::new(want.x + BORDER * 2.0, want.y + TITLE_H + BORDER);
                info.frame_pos =
                    Vec2::new(pos.x + (size.x - info.frame_size.x) * 0.5, pos.y + (size.y - info.frame_size.y) * 0.4);
            }
            // A window that just became floating starts above the docked windows.
            raise = info.float_request || first_seen || info.frame.is_none();
            info.float_request = false;
        }
        self.begin_float_frame(&key);
        let frame_win = gui::find_window_by_name(&frame_window_name(&key));
        let info = self.windows.get_mut(&key).expect("info");
        let cp = Vec2::new(info.frame_pos.x + BORDER, info.frame_pos.y + TITLE_H);
        let cs =
            Vec2::new((info.frame_size.x - BORDER * 2.0).max(1.0), (info.frame_size.y - TITLE_H - BORDER).max(1.0));
        gui::set_next_window_pos(cp);
        gui::set_next_window_size(cs);
        let r = gui::begin(name, flags);
        gui::add_rect_filled(cp, Vec2::new(cp.x + cs.x, cp.y + cs.y), theme::color("bg-panel"));
        if let Some(content) = gui::current_window() {
            if raise {
                gui::bring_window_to_display_front(content);
            }
            if let Some(fw) = frame_win
                && fw != content
            {
                gui::bring_window_to_display_behind(fw, content);
                // A click on the frame focuses the frame window: hand the focus to the content.
                if gui::is_window_focused_id(fw) {
                    gui::focus_window(Some(content));
                }
            }
        }
        info.focused = gui::is_window_focused();
        info.last_size = cs;
        r
    }

    fn build_frame(&mut self, key: &str) {
        let actions = self.actions.clone();
        let info = self.windows.get_mut(key).expect("info");
        let root = info.frame.as_ref().expect("frame").root();
        root.clear();
        root.add_class("float-frame");
        root.enable_class("float-frame--focused", info.focused);
        let (w, h) = (info.frame_size.x, info.frame_size.y);
        let k = key.to_string();
        let title = root.add(VisualElement::new()).el();
        title.add_class("float-title");
        place(title, 0.0, 0.0, w - 2.0, TITLE_H - 1.0);
        title.add(Label::new(&info.title)).add_class("float-title__text");
        title.set_tooltip(&info.title);
        {
            let (q, k) = (actions.clone(), k.clone());
            title.register_callback(EventType::PointerDown, move |e| match e.button {
                // Double-click: dock it back where it was.
                0 if e.click_count >= 2 => q.borrow_mut().push(Action::DockBack(k.clone())),
                0 => q.borrow_mut().push(Action::TitleDown(k.clone())),
                _ => {}
            });
        }
        {
            let (q, k) = (actions.clone(), k.clone());
            title.register_callback(EventType::ContextClick, move |e| {
                e.stop_propagation();
                q.borrow_mut().push(Action::Menu { key: k.clone(), floating: true, at: None });
            });
        }
        if info.closable {
            let close = title.add(VisualElement::new()).el();
            close.add_class("dock-tab__close");
            close.set_tooltip("Close");
            close_glyph(close);
            let (q, k) = (actions.clone(), k.clone());
            close.register_callback(EventType::PointerDown, move |e| {
                e.stop_propagation();
                if e.button == 0 {
                    q.borrow_mut().push(Action::Close(k.clone()));
                }
            });
        }
        // Resize edges and corners (on top of the title's upper edge).
        let (b, c) = (BORDER, 10.0);
        let edges: [(i32, f32, f32, f32, f32, &str); 8] = [
            (1, 0.0, c, b, h - 2.0 * c, "float-edge--h"),
            (2, w - b, c, b, h - 2.0 * c, "float-edge--h"),
            (4, c, 0.0, w - 2.0 * c, 3.0, "float-edge--v"),
            (8, c, h - b, w - 2.0 * c, b, "float-edge--v"),
            (5, 0.0, 0.0, c, 3.0, "float-edge--nwse"),
            (10, w - c, h - c, c, c, "float-edge--nwse"),
            (6, w - c, 0.0, c, 3.0, "float-edge--nesw"),
            (9, 0.0, h - c, c, c, "float-edge--nesw"),
        ];
        for (mask, x, y, ew, eh, cls) in edges {
            let e = root.add(VisualElement::new()).el();
            e.add_class("float-edge");
            e.add_class(cls);
            place(e, x, y, ew, eh);
            let (q, k) = (actions.clone(), k.clone());
            e.register_callback(EventType::PointerDown, move |ev| {
                ev.stop_propagation();
                if ev.button == 0 {
                    q.borrow_mut().push(Action::EdgeDown(k.clone(), mask));
                }
            });
        }
        // A click anywhere on the frame brings the window to the front.
        let (q, k) = (actions, k);
        root.register_callback(EventType::PointerDown, move |_| q.borrow_mut().push(Action::FrameDown(k.clone())));
    }

    fn begin_float_frame(&mut self, key: &str) {
        // Keep the title bar reachable inside the main viewport.
        let (vp_pos, vp_size) = (gui::viewport_pos(), gui::viewport_size());
        let sig;
        {
            let info = self.windows.get_mut(key).expect("info");
            info.frame_size.x = info.frame_size.x.max(MIN_W);
            info.frame_size.y = info.frame_size.y.max(MIN_H);
            info.frame_pos.x =
                info.frame_pos.x.max(vp_pos.x - info.frame_size.x + 80.0).min(vp_pos.x + vp_size.x - 80.0);
            info.frame_pos.y = info.frame_pos.y.max(vp_pos.y).min(vp_pos.y + vp_size.y - TITLE_H);
            if info.frame.is_none() {
                let f = UiHost::new("Floating Window Frame");
                f.panel().add_theme_sheet(StyleSheet::parse(DOCK_USS, "builtin:dock.uss"));
                info.frame = Some(f);
            }
            let mut h = std::collections::hash_map::DefaultHasher::new();
            std::hash::Hash::hash(
                &(
                    info.title.as_str(),
                    info.frame_size.x.to_bits(),
                    info.frame_size.y.to_bits(),
                    info.focused,
                    info.closable,
                ),
                &mut h,
            );
            sig = std::hash::Hasher::finish(&h).max(1);
        }
        if self.windows.get(key).is_some_and(|i| i.frame_sig != sig) {
            self.windows.get_mut(key).expect("info").frame_sig = sig;
            self.build_frame(key);
        }
        let info = self.windows.get_mut(key).expect("info");
        gui::set_next_window_pos(info.frame_pos);
        gui::set_next_window_size(info.frame_size);
        gui::begin(&frame_window_name(key), gui::flags::NO_BRING_TO_FRONT_ON_FOCUS | gui::flags::NO_FOCUS_ON_APPEARING);
        let fs = info.frame_size;
        info.frame.as_mut().expect("frame").draw("frame", fs);
        gui::end();
        self.handle_actions();
    }

    // ------------------------------------------------------------------ drag & drop

    /// A window of the drop group other than the dragged one (it identifies the group after the dragged one leaves).
    fn target_in(&self, leaf: NodeId) -> String {
        let n = self.node(leaf);
        n.tabs.iter().find(|t| **t != self.dragging).or(n.tabs.first()).cloned().unwrap_or_default()
    }

    fn compute_drop(&mut self, mouse: Vec2) {
        let (x, y) = (mouse.x - self.pos.x, mouse.y - self.pos.y);
        self.drop_zone = Zone::None;
        self.drop_leaf = None;
        self.drop_before = None;
        self.drop_root = false;
        self.drop_on_bar = false;
        let inside = x >= 0.0 && y >= 0.0 && x < self.size.x && y < self.size.y;
        if !inside {
            self.drop_zone = if self.dragging_floating { Zone::None } else { Zone::Float };
            return;
        }
        if self.root.is_none_or(|r| !self.node(r).visible) {
            // Empty dock area: the window becomes its only group.
            self.drop_zone = Zone::Center;
            self.drop_rect = [0.0, 0.0, self.size.x, self.size.y];
            return;
        }
        // Near the left, right or bottom edge of the area: a side of the whole area (full height or width).
        let (w, h) = (self.size.x, self.size.y);
        let edge = if x < ROOT_EDGE {
            Zone::Left
        } else if x >= w - ROOT_EDGE {
            Zone::Right
        } else if y >= h - ROOT_EDGE {
            Zone::Bottom
        } else {
            Zone::None
        };
        if edge != Zone::None {
            self.drop_zone = edge;
            self.drop_root = true;
            self.drop_rect = match edge {
                Zone::Left => [0.0, 0.0, w * 0.22, h],
                Zone::Right => [w * 0.78, 0.0, w * 0.22, h],
                _ => [0.0, h * 0.78, w, h * 0.22],
            };
            return;
        }
        let Some(leaf) = self.leaf_at(self.root, x, y) else {
            self.drop_zone = if self.dragging_floating { Zone::None } else { Zone::Float };
            return;
        };
        self.drop_leaf = Some(leaf);
        let n = self.node(leaf).clone();
        let own = !self.dragging_floating && n.tabs.contains(&self.dragging);
        let others = n.tabs.iter().any(|t| *t != self.dragging && self.visible(t));
        if y - n.y < TAB_BAR_H {
            // On a tab bar: a tab of that group, inserted where the caret shows (own group: reordered).
            if own && !others {
                self.drop_zone = Zone::None;
                self.drop_leaf = None;
                return;
            }
            self.drop_zone = Zone::Center;
            self.drop_on_bar = true;
            let tabs: Vec<(String, Rect)> = self
                .tab_elems
                .iter()
                .filter(|(l, k, e)| *l == leaf && *k != self.dragging && e.is_alive())
                .map(|(_, k, e)| (k.clone(), e.world_bound()))
                .collect();
            let next = tabs.iter().find(|(_, r)| x < r.x + r.w * 0.5);
            let caret = match next {
                Some((k, r)) => {
                    self.drop_before = Some(k.clone());
                    r.x - 1.0
                }
                None => tabs.last().map_or(n.x + 2.0, |(_, r)| r.x + r.w + 1.0),
            };
            self.drop_rect = [caret - 1.0, n.y + 2.0, 2.0, TAB_BAR_H - 3.0];
            return;
        }
        let (lx, ly) = ((x - n.x) / n.w, (y - n.y) / n.h);
        // A floating window moved over a group docks only on its tab bar or near its sides.
        let band = if self.dragging_floating { 0.12 } else { 0.25 };
        self.drop_zone = if lx < band {
            Zone::Left
        } else if lx > 1.0 - band {
            Zone::Right
        } else if ly < band {
            Zone::Top
        } else if ly > 1.0 - band {
            Zone::Bottom
        } else if self.dragging_floating {
            Zone::None
        } else {
            Zone::Center
        };
        if self.drop_zone == Zone::None {
            self.drop_leaf = None;
            return;
        }
        // A tab dropped on its own group's content undocks the window; near a side it splits the group.
        if own && (self.drop_zone == Zone::Center || !others) {
            self.drop_zone = Zone::Float;
            self.drop_leaf = None;
            return;
        }
        let (mut rx, mut ry, mut rw, mut rh) = (n.x, n.y, n.w, n.h);
        match self.drop_zone {
            Zone::Left => rw *= 0.5,
            Zone::Right => {
                rx += rw * 0.5;
                rw *= 0.5;
            }
            Zone::Top => rh *= 0.5,
            Zone::Bottom => {
                ry += rh * 0.5;
                rh *= 0.5;
            }
            _ => {}
        }
        self.drop_rect = [rx, ry, rw, rh];
    }

    /// Applies the drop computed by [`Self::compute_drop`] to the dragged window.
    fn apply_drop(&mut self) {
        let d = self.dragging.clone();
        let zone = self.drop_zone;
        if self.drop_root {
            self.dock_root(&d, zone);
            return;
        }
        match (zone, self.drop_leaf) {
            (Zone::None, _) => {}
            (Zone::Float, _) => {
                if !self.dragging_floating {
                    self.dock(&d, "", Zone::Float);
                }
            }
            (Zone::Center, Some(leaf)) if self.drop_on_bar => {
                if !self.node(leaf).tabs.contains(&d) {
                    let t = self.target_in(leaf);
                    self.dock(&d, &t, Zone::Center);
                }
                let before = self.drop_before.clone();
                self.move_tab(&d, before.as_deref());
            }
            (z, Some(leaf)) => {
                let t = self.target_in(leaf);
                self.dock(&d, &t, z);
            }
            // The empty dock area.
            (_, None) => self.dock_back(&d),
        }
    }

    /// Stops any drag (Escape); nothing more happens until the mouse button is released.
    pub fn cancel_drag(&mut self) {
        if self.dragging.is_empty() && self.tab_press.is_empty() {
            return;
        }
        self.dragging.clear();
        self.dragging_floating = false;
        self.tab_press.clear();
        self.drag_cancelled = true;
        self.overlay_sig = 0;
        self.overlay_ghost = None;
        if let Some(o) = self.overlay.as_ref() {
            o.root().clear();
        }
    }

    /// Handles drags and drops of the frame and draws the drop overlay (C++ `EndFrame`).
    pub fn end_frame(&mut self) {
        let io = gui::io();
        let m = io.mouse_pos;
        if self.drag_cancelled && !gui::is_mouse_down(0) {
            self.drag_cancelled = false;
        }
        if gui::is_key_pressed(gui::key::ESCAPE, false) {
            self.cancel_drag();
        }
        // Splitters.
        if let Some(n) = self.split_drag {
            if !gui::is_mouse_down(0) || self.nodes.get(n).is_none_or(|x| x.is_none()) {
                self.split_drag = None;
                self.dirty = true;
            } else {
                let node = self.node(n);
                let along = if node.vertical { m.y - self.pos.y - node.y } else { m.x - self.pos.x - node.x };
                let len = if node.vertical { node.h } else { node.w } - SPLITTER;
                if len > 1.0 {
                    self.node_mut(n).ratio = (along / len).clamp(0.05, 0.95);
                }
            }
        }
        // A pressed tab becomes a drag after a few pixels.
        if !self.tab_press.is_empty() {
            if !gui::is_mouse_down(0) {
                self.tab_press.clear();
            } else if (m.x - self.press_at.x).abs() + (m.y - self.press_at.y).abs() > 8.0 {
                self.dragging = std::mem::take(&mut self.tab_press);
                self.dragging_floating = false;
            }
        }
        // Floating frames: moved by the title (a drag over the dock area docks after a few pixels), resized by
        // the edges.
        if !self.move_drag.is_empty() {
            if !gui::is_mouse_down(0) {
                self.move_drag.clear();
                self.dirty = true;
            } else {
                let off = self.move_offset;
                if let Some(w) = self.windows.get_mut(&self.move_drag) {
                    w.frame_pos = m - off;
                }
                if self.dragging.is_empty()
                    && !self.drag_cancelled
                    && (m.x - self.press_at.x).abs() + (m.y - self.press_at.y).abs() > 6.0
                {
                    self.dragging = self.move_drag.clone();
                    self.dragging_floating = true;
                }
            }
        }
        if !self.resize_drag.is_empty() {
            if !gui::is_mouse_down(0) {
                self.resize_drag.clear();
                self.dirty = true;
            } else {
                let (dx, dy) = (m.x - self.resize_mouse.x, m.y - self.resize_mouse.y);
                let (mut p, mut s) = (self.resize_pos, self.resize_size);
                let e = self.resize_edges;
                if e & 1 != 0 {
                    let nw = (s.x - dx).max(MIN_W);
                    p.x += s.x - nw;
                    s.x = nw;
                }
                if e & 2 != 0 {
                    s.x = (s.x + dx).max(MIN_W);
                }
                if e & 4 != 0 {
                    let nh = (s.y - dy).max(MIN_H);
                    p.y += s.y - nh;
                    s.y = nh;
                }
                if e & 8 != 0 {
                    s.y = (s.y + dy).max(MIN_H);
                }
                if let Some(w) = self.windows.get_mut(&self.resize_drag) {
                    w.frame_pos = p;
                    w.frame_size = s;
                }
            }
        }
        if !self.dragging.is_empty() && !self.maximized.is_empty() {
            // Dragging shows the whole layout again.
            self.maximized.clear();
            self.chrome_sig = 0;
        }
        if self.dragging_floating && !self.dragging.is_empty() {
            let moving = !self.move_drag.is_empty();
            if !moving && !gui::is_mouse_down(0) {
                // Released: dock where it was dropped (a floating window needs a zone over a group).
                self.compute_drop(m);
                self.apply_drop();
                self.dragging.clear();
                self.dragging_floating = false;
            } else if !moving {
                self.dragging.clear();
                self.dragging_floating = false;
            }
        }
        if !self.dragging_floating && !self.dragging.is_empty() && !gui::is_mouse_down(0) {
            self.compute_drop(m);
            self.apply_drop();
            self.dragging.clear();
        }

        // Drop overlay above every window while dragging.
        if self.dragging.is_empty() {
            if self.overlay_sig != 0 {
                self.overlay_sig = 0;
                self.overlay_ghost = None;
                if let Some(o) = self.overlay.as_ref() {
                    o.root().clear();
                }
            }
            return;
        }
        self.compute_drop(m);
        let leaf_rect = self.drop_leaf.and_then(|l| self.nodes[l].as_ref()).map(|n| [n.x, n.y, n.w, n.h]);
        let sig = {
            use std::hash::{Hash, Hasher};
            let mut h = std::collections::hash_map::DefaultHasher::new();
            self.dragging.hash(&mut h);
            self.dragging_floating.hash(&mut h);
            (self.drop_zone as u8).hash(&mut h);
            self.drop_leaf.hash(&mut h);
            self.drop_on_bar.hash(&mut h);
            self.drop_root.hash(&mut h);
            self.drop_rect.map(f32::to_bits).hash(&mut h);
            leaf_rect.map(|r| r.map(f32::to_bits)).hash(&mut h);
            h.finish().max(1)
        };
        let ghost_xy = ((m.x - self.pos.x + 12.0).round() as i32, (m.y - self.pos.y + 12.0).round() as i32);
        let Some(overlay) = self.overlay.as_mut() else { return };
        if sig != self.overlay_sig {
            self.overlay_sig = sig;
            let root = overlay.root();
            root.clear();
            let [rx, ry, rw, rh] = self.drop_rect;
            if self.drop_on_bar
                && let Some([nx, ny, nw, nh]) = leaf_rect
            {
                // The group's outline and the insertion caret.
                let t = root.add(VisualElement::new()).el();
                t.add_class("dock-target");
                place(t, nx, ny, nw, nh);
                let c = root.add(VisualElement::new()).el();
                c.add_class("dock-caret");
                place(c, rx, ry, rw, rh);
            } else if self.drop_zone != Zone::None && self.drop_zone != Zone::Float {
                if let Some([nx, ny, nw, nh]) = leaf_rect {
                    let t = root.add(VisualElement::new()).el();
                    t.add_class("dock-target");
                    place(t, nx, ny, nw, nh);
                }
                let d = root.add(VisualElement::new()).el();
                d.add_class("dock-drop");
                d.enable_class("dock-drop--root", self.drop_root);
                place(d, rx, ry, rw, rh);
            }
            let title = self.windows.get(&self.dragging).map(|w| w.title.as_str()).unwrap_or(&self.dragging);
            let hint = match self.drop_zone {
                _ if self.drop_root => "dock to the edge",
                Zone::Float => "float",
                Zone::Center if self.drop_on_bar => "tab",
                Zone::Center => "add as tab",
                Zone::Left | Zone::Right | Zone::Top | Zone::Bottom => "split",
                Zone::None => "",
            };
            let ghost = root.add(VisualElement::new()).el();
            ghost.add_class("dock-ghost");
            ghost.set_style("flex-direction", "row");
            ghost.add(Label::new(title));
            if !hint.is_empty() {
                ghost.add(Label::new(hint)).add_class("dock-ghost__hint");
            }
            ghost.set_style("left", &px(ghost_xy.0 as f32));
            ghost.set_style("top", &px(ghost_xy.1 as f32));
            if self.dragging_floating {
                ghost.set_style("display", "none");
            }
            self.overlay_ghost = Some(ghost);
            self.overlay_ghost_pos = ghost_xy;
        } else if !self.dragging_floating
            && self.overlay_ghost_pos != ghost_xy
            && let Some(ghost) = self.overlay_ghost
            && ghost.is_alive()
        {
            ghost.set_style("left", &px(ghost_xy.0 as f32));
            ghost.set_style("top", &px(ghost_xy.1 as f32));
            self.overlay_ghost_pos = ghost_xy;
        }
        gui::set_next_window_pos(self.pos);
        gui::set_next_window_size(self.size);
        gui::begin("##DockOverlay", gui::flags::NO_INPUTS | gui::flags::TOPMOST);
        overlay.draw("dockoverlay", Vec2::default());
        gui::end();
    }

    /// The window being dragged (tab or floating title), if any.
    pub fn dragging(&self) -> &str {
        &self.dragging
    }
    /// Starts dragging a window as if its tab was pressed and moved (automation, tests).
    pub fn start_tab_drag(&mut self, key: &str) {
        self.dragging = key_of(key);
        self.dragging_floating = false;
    }
    /// Keys of the windows that are floating (have a frame and are not docked).
    pub fn floating(&self) -> Vec<String> {
        self.windows
            .iter()
            .filter(|(k, w)| w.has_frame && self.find_leaf(k).is_none())
            .map(|(k, _)| k.clone())
            .collect()
    }
}
