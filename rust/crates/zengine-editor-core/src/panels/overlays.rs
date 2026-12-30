//! Scene view overlays (C++ `Overlays.cpp`): small panels inside the view that dock to its corners or float,
//! collapse, hide and keep their layout (`Library/Overlays.json`); scripts add their own with `[Overlay]`. This
//! module keeps their list, persistence and menus; the elements are in `overlays_uitk`. Automation:
//! `"overlay:<id>|<dock 0-4>"` (shows an overlay, optionally docking it).

use serde_json::json;
use zengine_core::Json;
use zengine_math::Vec2;

use crate::app::EditorApp;
use crate::menu;

/// Dock places: 0 floating, 1 top left, 2 top right, 3 bottom left, 4 bottom right.
pub const DOCK_NAMES: [&str; 5] = ["Floating", "Top Left", "Top Right", "Bottom Left", "Bottom Right"];

/// One overlay of the Scene view (C++ `OverlayState`).
#[derive(Clone, Debug, PartialEq)]
pub struct OverlayState {
    pub id: String,
    pub title: String,
    pub visible: bool,
    pub collapsed: bool,
    /// 0 floating, 1 top left, 2 top right, 3 bottom left, 4 bottom right.
    pub dock: i32,
    /// Floating position relative to the view.
    pub pos: Vec2,
    /// An `[Overlay]` from scripts ("script:`<id>`").
    pub custom: bool,
    /// The script overlay's class.
    pub type_name: String,
    pub available: bool,
    pub last_size: Vec2,
}

impl Default for OverlayState {
    fn default() -> Self {
        Self {
            id: String::new(),
            title: String::new(),
            visible: true,
            collapsed: false,
            dock: 1,
            pos: Vec2::new(20.0, 60.0),
            custom: false,
            type_name: String::new(),
            available: true,
            last_size: Vec2::new(120.0, 60.0),
        }
    }
}

pub struct State {
    pub overlays: Vec<OverlayState>,
    /// Script code generation the script overlays were listed for (-1: not yet).
    pub overlays_gen: i32,
    /// An overlay is being dragged by its header.
    pub overlay_dragging: bool,
    /// Scene camera fly speed (units per second; the Camera overlay and the camera popup).
    pub cam_speed: f32,
}

impl Default for State {
    fn default() -> Self {
        Self { overlays: Vec::new(), overlays_gen: -1, overlay_dragging: false, cam_speed: 6.0 }
    }
}

impl EditorApp {
    /// The built-in overlays, and the script overlays of the current code (listed once per code load).
    pub fn ensure_overlays(&mut self) {
        let list = &mut self.views.overlays.overlays;
        // The transform tools live in the Scene view toolbar (they were a floating "Tools" overlay).
        list.retain(|o| o.id != "tools");
        let mut add = |id: &str, title: &str, visible: bool, dock: i32| {
            if !list.iter().any(|o| o.id == id) {
                list.push(OverlayState { id: id.into(), title: title.into(), visible, dock, ..Default::default() });
            }
        };
        add("view", "View Options", false, 2);
        add("snapping", "Snapping", false, 2);
        add("camera", "Camera", false, 4);
        add("stats", "Statistics", false, 3);
        // Script overlays ([Overlay]).
        let e = self.engine.clone();
        let generation = e.scripts().code_generation();
        if generation == self.views.overlays.overlays_gen {
            return;
        }
        self.views.overlays.overlays_gen = generation;
        let reply = if e.scripts().ready() { e.scripts().call(&json!({"cmd": "overlays"})) } else { Json::Null };
        let list = &mut self.views.overlays.overlays;
        for o in list.iter_mut().filter(|o| o.custom) {
            o.available = false;
        }
        for j in reply.as_array().map(Vec::as_slice).unwrap_or(&[]) {
            let s = |k: &str, d: &str| j.get(k).and_then(|v| v.as_str()).unwrap_or(d).to_string();
            let id = format!("script:{}", s("id", ""));
            let mut found = false;
            for o in list.iter_mut().filter(|o| o.id == id) {
                o.available = true;
                o.type_name = s("type", "");
                o.title = s("name", &o.title);
                found = true;
            }
            if !found {
                list.push(OverlayState {
                    id,
                    title: s("name", "Overlay"),
                    visible: j.get("display").and_then(|v| v.as_bool()).unwrap_or(true),
                    dock: 2,
                    custom: true,
                    type_name: s("type", ""),
                    available: true,
                    ..Default::default()
                });
            }
        }
    }

    /// Reads `Library/Overlays.json` (then adds the missing built-in and script overlays).
    pub fn load_overlays(&mut self) {
        self.views.overlays.overlays.clear();
        self.views.overlays.overlays_gen = -1;
        let file = self.project_root.join("Library").join("Overlays.json");
        if let Ok(text) = zengine_core::files::read_text_file(&file)
            && let Ok(Json::Array(a)) = serde_json::from_str::<Json>(&text)
        {
            for o in &a {
                let id = o.get("id").and_then(|v| v.as_str()).unwrap_or("").to_string();
                let b = |k: &str, d: bool| o.get(k).and_then(|v| v.as_bool()).unwrap_or(d);
                let f = |k: &str, d: f32| o.get(k).and_then(|v| v.as_f64()).map_or(d, |v| v as f32);
                let custom = id.starts_with("script:");
                let s = OverlayState {
                    title: o.get("title").and_then(|v| v.as_str()).unwrap_or(&id).to_string(),
                    visible: b("visible", true),
                    collapsed: b("collapsed", false),
                    dock: (o.get("dock").and_then(|v| v.as_i64()).unwrap_or(1) as i32).clamp(0, 4),
                    pos: Vec2::new(f("x", 20.0), f("y", 60.0)),
                    custom,
                    available: !custom,
                    id,
                    ..Default::default()
                };
                if !s.id.is_empty() {
                    self.views.overlays.overlays.push(s);
                }
            }
        }
        self.ensure_overlays();
    }

    /// The overlays file content (C++ key order).
    pub fn overlays_json(&self) -> Json {
        Json::Array(
            self.views
                .overlays
                .overlays
                .iter()
                .map(|o| {
                    json!({"id": o.id, "title": o.title, "visible": o.visible, "collapsed": o.collapsed, "dock": o.dock,
                           "x": o.pos.x as f64, "y": o.pos.y as f64})
                })
                .collect(),
        )
    }

    pub fn save_overlays(&mut self) {
        if self.ephemeral || !self.has_project {
            return;
        }
        let file = self.project_root.join("Library").join("Overlays.json");
        let _ = zengine_core::files::write_text_file(&file, &crate::json_dump(&self.overlays_json(), 1));
    }

    /// The overlay menu (Scene toolbar "⋮", `` ` ``): each overlay's visibility, and Reset positions.
    pub fn draw_overlay_menu(&mut self) {
        self.ensure_overlays();
        let mut changed = false;
        for o in &mut self.views.overlays.overlays {
            if o.custom && !o.available {
                continue;
            }
            changed |= menu::checkbox(&o.title, &mut o.visible);
        }
        menu::separator();
        if menu::menu_item("Reset positions", None, false, true) {
            for o in &mut self.views.overlays.overlays {
                o.dock = match o.id.as_str() {
                    "tools" => 1,
                    "camera" => 4,
                    "stats" => 3,
                    _ => 2,
                };
                o.collapsed = false;
            }
            changed = true;
        }
        if changed {
            self.save_overlays();
        }
    }

    /// The overlay header's context menu (dock place, collapse, hide) for overlay `id`: true when it changed.
    pub fn overlay_context_items(&mut self, id: &str) -> bool {
        let Some(o) = self.views.overlays.overlays.iter_mut().find(|o| o.id == id) else { return false };
        let mut changed = false;
        for (d, name) in DOCK_NAMES.iter().enumerate() {
            if menu::menu_item(name, None, o.dock == d as i32, true) {
                o.dock = d as i32;
                changed = true;
            }
        }
        menu::separator();
        if menu::menu_item("Collapse", None, o.collapsed, true) {
            o.collapsed.toggle();
            changed = true;
        }
        if menu::menu_item("Hide", None, false, true) {
            o.visible = false;
            changed = true;
        }
        changed
    }

    /// Automation: `"overlay:<id>|<dock 0-4>"`.
    pub fn overlay_test_command(&mut self, c: &str) -> bool {
        let Some(rest) = c.strip_prefix("overlay:") else { return false };
        let (id, dock) = match rest.split_once('|') {
            Some((id, d)) => (id, Some(d.trim().parse::<i32>().unwrap_or(0))),
            None => (rest, None),
        };
        self.ensure_overlays();
        for o in self.views.overlays.overlays.iter_mut().filter(|o| o.id == id) {
            o.visible = true;
            if let Some(d) = dock {
                o.dock = d;
            }
        }
        true
    }
}
