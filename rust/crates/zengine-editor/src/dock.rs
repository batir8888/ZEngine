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

const TAB_BAR_H: f32 = 22.0;
const SPLITTER: f32 = 3.0;
const TITLE_H: f32 = 24.0;
const BORDER: f32 = 4.0;
const MIN_W: f32 = 160.0;
const MIN_H: f32 = 90.0;
/// #383838, Unity's window background.
const WINDOW_BG: gui::Col32 = gui::rgb(56, 56, 56);

const DOCK_USS: &str = r#"
.dock-root { background-color: #191919; }
.dock-bar { position: absolute; flex-direction: row; align-items: flex-end; background-color: #282828; overflow: hidden; }
.dock-tab {
    flex-direction: row; align-items: center; height: 21px; padding: 0 3px 0 10px; margin: 0 1px 0 0; flex-shrink: 1;
    background-color: #353535; border-radius: 2px 2px 0 0; min-width: 50px; max-width: 180px;
}
.dock-tab:hover { background-color: #303030; }
.dock-tab--active, .dock-tab--active:hover { background-color: #3C3C3C; }
.dock-tab__title { padding: 0 4px 0 0; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; flex-shrink: 1; color: #A0A0A0; }
.dock-tab--active .dock-tab__title { color: #D2D2D2; }
.dock-tab__close { width: 16px; height: 16px; border-radius: 2px; flex-shrink: 0; color: #7A7A7A; opacity: 0; }
.dock-tab:hover .dock-tab__close, .dock-tab--active .dock-tab__close { opacity: 1; }
.dock-tab__close:hover { background-color: #555555; color: #EEEEEE; }
.dock-splitter { position: absolute; }
.dock-splitter:hover { background-color: #2C5D87; }
.dock-splitter--h { cursor: resize-horizontal; }
.dock-splitter--v { cursor: resize-vertical; }
.dock-drop { position: absolute; background-color: rgba(76, 139, 245, 0.28); border-width: 2px; border-color: #3A79BB; border-radius: 3px; }
.dock-ghost { position: absolute; background-color: #2C5D87; border-radius: 3px; padding: 2px 8px; color: #F0F0F2; }
.float-frame { background-color: #282828; border-width: 1px; border-color: #191919; }
.float-frame--focused { border-color: #3A79BB; }
.float-title {
    position: absolute; flex-direction: row; align-items: center; padding: 0 4px 0 10px; background-color: #3C3C3C;
}
.float-frame--focused .float-title { background-color: #3C3C3C; }
.float-title__text { flex-grow: 1; flex-shrink: 1; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; color: #A8A8A8; }
.float-frame--focused .float-title__text { color: #E4E4E4; }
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
    frame_sig: String,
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
            frame_sig: String::new(),
        }
    }
}

/// What the chrome's toolkit callbacks ask for (handled after the chrome is drawn).
enum Action {
    TabDown { leaf: NodeId, key: String },
    Close(String),
    SplitterDown(NodeId),
    TitleDown(String),
    EdgeDown(String, i32),
    FrameDown(String),
}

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
    chrome_sig: String,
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
            chrome_sig: String::new(),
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
        self.chrome_sig.clear();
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
        if zone == Zone::Float {
            self.remove(&key);
            let w = self.windows.entry(key).or_default();
            w.float_request = true;
            w.float_pos = gui::mouse_pos();
            self.dirty = true;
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
        if let Some(r) = self.root {
            self.layout(r, 0.0, 0.0, size.x, size.y);
        }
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

    fn signature(&self) -> String {
        let mut s = String::new();
        fn walk(d: &DockManager, id: Option<NodeId>, s: &mut String) {
            let Some(id) = id else { return };
            let n = d.node(id);
            if !n.visible {
                return;
            }
            s.push_str(&format!("{} {} {} {} {}|", n.split as i32, n.x, n.y, n.w, n.h));
            if n.split {
                walk(d, n.a, s);
                walk(d, n.b, s);
                return;
            }
            s.push_str(&n.active);
            s.push(':');
            for t in &n.tabs {
                if d.visible(t) {
                    let w = d.windows.get(t);
                    s.push_str(w.map_or(t.as_str(), |w| w.title.as_str()));
                    if w.is_some_and(|w| w.closable) {
                        s.push('x');
                    }
                    s.push(',');
                }
            }
        }
        walk(self, self.root, &mut s);
        s
    }

    fn build_chrome(&mut self) {
        let root = self.chrome.as_ref().expect("chrome").root();
        root.clear();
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
                tab.set_tooltip(&title);
                tab.add(Label::new(&title)).add_class("dock-tab__title");
                let (q, k) = (actions.clone(), key.clone());
                tab.register_callback(EventType::PointerDown, move |e| {
                    if e.button == 0 {
                        q.borrow_mut().push(Action::TabDown { leaf: id, key: k.clone() });
                    } else if e.button == 2 {
                        // Middle click closes.
                        q.borrow_mut().push(Action::Close(k.clone()));
                    }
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
                    self.chrome_sig.clear();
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
        if let Some(r) = self.root {
            self.layout(r, 0.0, 0.0, size.x, size.y);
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
            gui::add_rect_filled(p, Vec2::new(p.x + s.x, p.y + s.y), WINDOW_BG);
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
        gui::add_rect_filled(cp, Vec2::new(cp.x + cs.x, cp.y + cs.y), WINDOW_BG);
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
            title.register_callback(EventType::PointerDown, move |e| {
                if e.button == 0 {
                    q.borrow_mut().push(Action::TitleDown(k.clone()));
                }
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
            sig = format!(
                "{}|{} {}|{}{}",
                info.title, info.frame_size.x, info.frame_size.y, info.focused as i32, info.closable as i32
            );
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
        let Some(leaf) = self.leaf_at(self.root, x, y) else {
            self.drop_zone = if self.dragging_floating { Zone::None } else { Zone::Float };
            return;
        };
        self.drop_leaf = Some(leaf);
        let n = self.node(leaf).clone();
        let (lx, ly) = ((x - n.x) / n.w, (y - n.y) / n.h);
        // A floating window moved over a group docks only on its tab bar or near its sides.
        let band = if self.dragging_floating { 0.12 } else { 0.25 };
        self.drop_zone = if y - n.y < TAB_BAR_H {
            Zone::Center
        } else if lx < band {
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
        // A tab dropped on its own group's content undocks the window (on its tab bar: nothing changes).
        if !self.dragging_floating && n.tabs.contains(&self.dragging) {
            let on_bar = y - n.y < TAB_BAR_H;
            self.drop_zone = if on_bar { Zone::None } else { Zone::Float };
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

    /// Handles drags and drops of the frame and draws the drop overlay (C++ `EndFrame`).
    pub fn end_frame(&mut self) {
        let io = gui::io();
        let m = io.mouse_pos;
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
                if self.dragging.is_empty() && (m.x - self.press_at.x).abs() + (m.y - self.press_at.y).abs() > 6.0 {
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
        if self.dragging_floating && !self.dragging.is_empty() {
            let moving = !self.move_drag.is_empty();
            if !moving && !gui::is_mouse_down(0) {
                // Released: dock where it was dropped (a floating window needs a zone over a group).
                self.compute_drop(m);
                if self.drop_zone != Zone::None && self.drop_zone != Zone::Float {
                    let d = self.dragging.clone();
                    match self.drop_leaf {
                        Some(leaf) => {
                            let t = self.target_in(leaf);
                            self.dock(&d, &t, self.drop_zone);
                        }
                        None => self.dock(&d, &d, Zone::Center),
                    }
                }
                self.dragging.clear();
                self.dragging_floating = false;
            } else if !moving {
                self.dragging.clear();
                self.dragging_floating = false;
            }
        }
        if !self.dragging_floating && !self.dragging.is_empty() && !gui::is_mouse_down(0) {
            self.compute_drop(m);
            let d = self.dragging.clone();
            if self.drop_zone == Zone::Float {
                self.dock(&d, "", Zone::Float);
            } else if self.drop_zone != Zone::None
                && let Some(leaf) = self.drop_leaf
            {
                let t = self.target_in(leaf);
                self.dock(&d, &t, self.drop_zone);
            }
            self.dragging.clear();
        }

        // Drop overlay above every window while dragging.
        if self.dragging.is_empty() {
            return;
        }
        self.compute_drop(m);
        let Some(overlay) = self.overlay.as_mut() else { return };
        let root = overlay.root();
        root.clear();
        if self.drop_zone != Zone::None && self.drop_zone != Zone::Float {
            let d = root.add(VisualElement::new()).el();
            d.add_class("dock-drop");
            place(d, self.drop_rect[0], self.drop_rect[1], self.drop_rect[2], self.drop_rect[3]);
        }
        let title = self.windows.get(&self.dragging).map(|w| w.title.clone()).unwrap_or_else(|| self.dragging.clone());
        let ghost = root.add(Label::new(&title));
        ghost.add_class("dock-ghost");
        ghost.set_style("left", &px(m.x - self.pos.x + 12.0));
        ghost.set_style("top", &px(m.y - self.pos.y + 12.0));
        if self.dragging_floating {
            ghost.set_style("display", "none");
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
