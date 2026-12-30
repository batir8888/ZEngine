//! The UI test driver (C++ `LoadAutomation` / `RunAutomation`): `--test-script file.json` replays scripted input
//! through the window layer (no real mouse involved) and runs editor commands on given frames.
//!
//! Script format: `{"steps": [{"wait": 2, "click": [x, y]}, {"key": "Ctrl+S"}, {"command": "play"}, ...]}`; each
//! step waits `wait` frames (default 2) after the previous one. Step keys: mouse, click (+button), drag [x0, y0,
//! x1, y1] (+steps, button), key, wheel, down, up, type, select, command, screenshot, quit.
//!
//! Commands that only touch shared editor state are handled here; panel-specific ones go to the panel modules'
//! `*_test_command` hooks (see [`EditorApp::panel_test_command`]).

use std::path::{Path, PathBuf};

use zengine_core::{Json, log_error, log_info};

use crate::app::{AutoStep, EditorApp, Tool};
use crate::gui;
use crate::shortcuts::KeyCombo;

impl EditorApp {
    /// Reads a test script; automation runs from the next frame on.
    pub fn load_automation(&mut self, file: &Path) {
        let Ok(text) = zengine_core::files::read_text_file(file) else {
            log_error!("Cannot read test script");
            return;
        };
        let Some(j) = parse_json_with_comments(&text) else {
            log_error!("Invalid test script");
            return;
        };
        let Some(steps) = j.get("steps").and_then(|s| s.as_array()) else {
            log_error!("Invalid test script");
            return;
        };
        self.auto.steps = build_steps(steps);
        self.auto.active = true;
        gui::add_focus_event(true);
    }

    /// Feeds the steps of `frame`.
    pub fn run_automation(&mut self, frame: i32) {
        let steps: Vec<AutoStep> = self.auto.steps.iter().filter(|s| s.frame == frame).cloned().collect();
        for s in steps {
            let num = |j: &Json, i: usize| j.get(i).and_then(|v| v.as_f64()).unwrap_or(0.0) as f32;
            match s.op.as_str() {
                "mouse" => gui::add_mouse_pos_event(num(&s.arg, 0), num(&s.arg, 1)),
                "down" => gui::add_mouse_button_event(s.arg.as_i64().unwrap_or(0) as i32, true),
                "up" => gui::add_mouse_button_event(s.arg.as_i64().unwrap_or(0) as i32, false),
                "wheel" => gui::add_mouse_wheel_event(0.0, s.arg.as_f64().unwrap_or(0.0) as f32),
                "type" => {
                    for ch in s.arg.as_str().unwrap_or("").chars() {
                        gui::add_input_character(ch as u32);
                    }
                }
                "keydown" | "keyup" => {
                    let down = s.op == "keydown";
                    let name = s.arg.as_str().unwrap_or("");
                    if let Some(k) = named_key(name) {
                        gui::add_key_event(k, down);
                    } else {
                        let k = KeyCombo::parse(name);
                        if !k.is_empty() {
                            if down {
                                if k.ctrl {
                                    gui::add_key_event(gui::Key::Control, true);
                                }
                                if k.shift {
                                    gui::add_key_event(gui::Key::Shift, true);
                                }
                                if k.alt {
                                    gui::add_key_event(gui::Key::Alt, true);
                                }
                                gui::add_key_event(k.key, true);
                            } else {
                                gui::add_key_event(k.key, false);
                                gui::add_key_event(gui::Key::Control, false);
                                gui::add_key_event(gui::Key::Shift, false);
                                gui::add_key_event(gui::Key::Alt, false);
                            }
                        }
                    }
                }
                "select" => {
                    let id = self.scene().find_by_name(s.arg.as_str().unwrap_or(""));
                    if let Some(id) = id {
                        self.select(id);
                    }
                }
                "command" => {
                    let c = s.arg.as_str().unwrap_or("").to_string();
                    self.run_test_command(&c);
                }
                "screenshot" => self.auto.pending_shot = PathBuf::from(s.arg.as_str().unwrap_or("")),
                "quit" => {
                    self.exit_requested = true;
                    self.auto.frames = self.frame_counter + 1;
                }
                _ => {}
            }
        }
    }

    /// One automation command (also usable from tests). Returns false for unknown commands.
    pub fn run_test_command(&mut self, c: &str) -> bool {
        match c {
            "play" => self.enter_play(),
            "window:Multiplayer Play Mode" => return self.open_window("Multiplayer Play Mode"),
            "stop" => self.exit_play(),
            "undo" => self.do_undo(),
            "redo" => self.do_redo(),
            "save" => self.save_current_scene(false),
            "backup" => self.backup_scene(),
            "tool-move" => self.tool = Tool::Move,
            "tool-rotate" => self.tool = Tool::Rotate,
            "tool-scale" => self.tool = Tool::Scale,
            "tool-rect" => self.tool = Tool::Rect,
            "tool-transform" => self.tool = Tool::Transform,
            "save-prefab" => self.save_prefab_stage(),
            "close-prefab" => {
                self.close_prefab_stage(true);
            }
            "back-prefab" => {
                self.close_prefab_stage(false);
            }
            "uitk-samples" => self.show.uitk_samples = true,
            "uitk-debugger" => self.show.uitk_debugger = true,
            "uitk-pick" => crate::host::set_pick_mode(true),
            "timeline" => self.show.timeline = true,
            "test-runner" => self.show.test_runner = true,
            "shortcuts" => self.show.shortcuts = true,
            "prefs" => self.show.prefs = true,
            "settings" => self.show.settings = true,
            "safe-mode" => {
                self.dialog = crate::app::Dialog::None;
                self.enter_safe_mode();
            }
            "maximize-on-play" => self.maximize_on_play = true,
            "make-prefab" => {
                // Saves the selection as a prefab in the current Project folder.
                if let Some(go) = self.selected_object() {
                    let folder = self.current_folder.clone();
                    let made = {
                        let mut db = self.engine.db().borrow_mut();
                        let mut scene = self.engine.scene().borrow_mut();
                        zengine_assets::prefab::create_asset(&mut db, &mut scene, go, &folder, false)
                    };
                    if made.is_some() {
                        self.mark_changed("Create Prefab");
                    }
                }
            }
            "crash-for-test" => panic!("crash-for-test: exercising the crash handler"),
            "dump-camera" => {
                log_info!(
                    "[camera] yaw={:.1} pitch={:.1} ortho={} 2d={} pos=({:.2}, {:.2}, {:.2}) dist={:.2}",
                    self.cam.yaw,
                    self.cam.pitch,
                    self.cam.ortho,
                    self.cam.mode_2d,
                    self.cam.position.x,
                    self.cam.position.y,
                    self.cam.position.z,
                    self.cam.pivot_distance
                );
            }
            "dump" => self.dump_scene(),
            _ if let Some(name) = c.strip_prefix("select-add:") => {
                // Adds an object to the selection (Ctrl+click).
                let id = self.scene().find_by_name(name);
                if let Some(id) = id {
                    self.toggle_select(id);
                }
            }
            _ if let Some(t) = c.strip_prefix("tool:") => self.set_custom_tool(t),
            _ if let Some(t) = c.strip_prefix("theme:") => {
                // Switches the editor's theme (Original, Dark, Light) as Preferences does.
                let Some(i) = crate::theme::THEMES.iter().position(|n| n.eq_ignore_ascii_case(t)) else {
                    return false;
                };
                self.prefs.theme = i as i32;
                self.apply_look();
                self.save_preferences();
            }
            _ if let Some(p) = c.strip_prefix("open-scene:") => self.request_open_scene(p),
            _ if let Some(p) = c.strip_prefix("open-prefab:") => self.open_prefab_stage(p),
            _ if let Some(p) = c.strip_prefix("open-graph:") => self.open_shader_graph(p),
            _ if let Some(p) = c.strip_prefix("open-vfx:") => self.open_vfx_graph(p),
            _ if let Some(a) = c.strip_prefix("material-shader:") => {
                // material-shader:<material path>|<shader path>
                let (m, sh) = a.split_once('|').unwrap_or((a, ""));
                let mut db = self.db();
                let (mref, sref) = (db.ref_from_path(m), db.ref_from_path(sh));
                if let Some(mat) = db.load_material(&mref) {
                    let mut mat = (*mat).clone();
                    mat.shader = sref;
                    db.save_material(&mref, &mat);
                }
            }
            _ if let Some(p) = c.strip_prefix("make-variant:") => {
                let mut db = self.db();
                let r = db.ref_from_path(p);
                zengine_assets::prefab::create_variant(&mut db, &r);
            }
            _ if let Some(p) = c.strip_prefix("find-refs:") => self.show_asset_references(p, false),
            _ if let Some(p) = c.strip_prefix("find-scene-refs:") => self.show_asset_references(p, true),
            _ if let Some(p) = c.strip_prefix("deps:") => self.show_asset_dependencies(p),
            _ if let Some(p) = c.strip_prefix("export-package:") => self.open_export_package(&[p.to_owned()]),
            _ if let Some(w) = c.strip_prefix("focus:") => self.pending_focus_window = w.to_owned(),
            _ if let Some(rest) = c.strip_prefix("component:") => self.automation_component(rest),
            _ if let Some(m) = c.strip_prefix("draw-mode:") => self.draw_mode = m.trim().parse().unwrap_or(0),
            _ if let Some(p) = c.strip_prefix("select-asset:") => {
                self.selected_asset = p.to_owned();
                self.selected = 0;
                self.extra_selection.clear();
            }
            _ if let Some(p) = c.strip_prefix("menu:") => {
                // A [MenuItem] by path.
                self.pending_menu.push((p.to_owned(), 0));
            }
            _ if let Some(p) = c.strip_prefix("project-create:") => {
                // An item of the Project "+ Create" menu, e.g. "2D/Rule Tile".
                self.choose_menu_item(&mut |app: &mut EditorApp| app.draw_project_create_items(), p);
            }
            _ if let Some(l) = c.strip_prefix("layout:") => self.apply_layout(l),
            _ if let Some(l) = c.strip_prefix("save-layout:") => self.save_layout(l),
            _ if let Some(rest) = c.strip_prefix("append-file:") => {
                // append-file:<project-relative path>|<text> (edits a script)
                if let Some((path, text)) = rest.split_once('|') {
                    let f = self.project_root.join(path);
                    let old = zengine_core::files::read_text_file(&f).unwrap_or_default();
                    let _ = zengine_core::files::write_text_file(&f, &(old + text));
                }
            }
            _ if let Some(q) = c.strip_prefix("search:") => {
                self.open_search();
                self.search.text = q.to_owned();
            }
            _ if let Some(rest) = c.strip_prefix("bind:") => {
                // bind:<command id>=<keys>
                if let Some((id, keys)) = rest.rsplit_once('=') {
                    self.set_binding(id, KeyCombo::parse(keys));
                }
            }
            _ if let Some(p) = c.strip_prefix("shortcut-profile:") => self.load_shortcut_profile(p),
            _ => return self.panel_test_command(c),
        }
        true
    }

    /// Commands of the panel modules (each module's `*_test_command` hook; C++ handled them inline).
    pub fn panel_test_command(&mut self, c: &str) -> bool {
        self.tile_test_command(c)
            || self.ui_builder_test_command(c)
            || self.animation_automation(c)
            || self.timeline_test_command(c)
            || self.shader_graph_test_command(c)
            || self.vfx_graph_test_command(c)
            || self.shader_test_command(c)
            || self.vcs_test_command(c)
            || self.packages_test_command(c)
            || self.navigation_test_command(c)
            || self.overlay_test_command(c)
            || self.memory_profiler_test_command(c)
            || self.frame_debugger_test_command(c)
            || self.scene_view_test_command(c)
            || self.views_test_command(c)
            || self.test_runner_test_command(c)
    }

    /// component:<object>|<Type>|<json properties>: adds (or finds) a component and sets properties; asset
    /// references may be given as project paths.
    fn automation_component(&mut self, rest: &str) {
        let mut parts = rest.splitn(3, '|');
        let (Some(name), Some(ty), Some(props)) = (parts.next(), parts.next(), parts.next()) else { return };
        let Some(go) = self.scene().find_by_name(name) else { return };
        let Ok(mut props) = serde_json::from_str::<Json>(props) else { return };
        if let Some(o) = props.as_object_mut() {
            let db = self.db();
            for v in o.values_mut() {
                if let Some(s) = v.as_str()
                    && s.starts_with("Assets/")
                {
                    let r = db.ref_from_path(s);
                    if !r.is_empty() {
                        *v = Json::from(r);
                    }
                }
            }
        }
        if !props.is_object() {
            return;
        }
        let ok = {
            let mut scene = self.scene_mut();
            let comp = scene.find_component_by_name(go, ty).or_else(|| scene.add_component(go, ty));
            match comp.and_then(|c| scene.component_mut(c)) {
                Some(entry) => {
                    let mut r = zengine_scene::JsonReader::new(&props);
                    entry.data.describe(&mut r);
                    true
                }
                None => false,
            }
        };
        if ok {
            self.mark_changed("Automation");
        }
    }

    fn dump_scene(&self) {
        let scene = self.scene();
        for &id in scene.objects() {
            let Some(go) = scene.get(id) else { continue };
            let t = scene.transform(id);
            let (p, e, s) = (t.local_position, t.local_rotation.to_euler(), t.local_scale);
            log_info!(
                "[dump] {} pos({:.2},{:.2},{:.2}) rot({:.1},{:.1},{:.1}) scale({:.2},{:.2},{:.2})",
                go.name,
                p.x,
                p.y,
                p.z,
                e.x,
                e.y,
                e.z,
                s.x,
                s.y,
                s.z
            );
        }
        log_info!(
            "[dump] selected={} extra={} hidden={} dirty={} objects={}",
            self.selected,
            self.extra_selection.len(),
            self.scene_hidden.len(),
            self.engine.scene_dirty(),
            scene.objects().len()
        );
    }

    /// Chooses an item of a menu built by `build` by its label path ("2D/Rule Tile"), as a click on it would.
    pub fn choose_menu_item(&mut self, build: &mut dyn FnMut(&mut EditorApp), label_path: &str) {
        let chosen = std::rc::Rc::new(std::cell::RefCell::new(None::<Vec<i32>>));
        let items = {
            let ch = chosen.clone();
            crate::menu::record(
                &mut || build(self),
                std::rc::Rc::new(move |p: &[i32]| *ch.borrow_mut() = Some(p.to_vec())),
            )
        };
        if let Some(it) = crate::menu::find_item(&items, label_path)
            && let Some(a) = &it.action
        {
            a();
        }
        let path = chosen.borrow_mut().take();
        if let Some(path) = path {
            crate::menu::activate(&mut || build(self), &path);
        }
    }
}

/// The keys test scripts name directly.
fn named_key(name: &str) -> Option<gui::Key> {
    Some(match name {
        "Delete" => gui::Key::Delete,
        "F2" => gui::function(2),
        "F" | "W" | "E" | "R" | "Q" => gui::letter(name.chars().next()?),
        "Enter" => gui::Key::Enter,
        "Escape" => gui::Key::Escape,
        _ => return None,
    })
}

/// The frames of a script's steps (the first step at frame 5 + its wait).
pub fn build_steps(steps: &[Json]) -> Vec<AutoStep> {
    let mut out = Vec::new();
    let mut frame = 5;
    let mut add = |f: i32, op: &str, arg: Json| out.push(AutoStep { frame: f, op: op.to_string(), arg });
    for s in steps {
        frame += s.get("wait").and_then(|v| v.as_i64()).unwrap_or(2) as i32;
        let button = s.get("button").and_then(|v| v.as_i64()).unwrap_or(0);
        if let Some(m) = s.get("mouse") {
            add(frame, "mouse", m.clone());
        }
        if let Some(c) = s.get("click") {
            add(frame, "mouse", c.clone());
            add(frame + 1, "down", Json::from(button));
            add(frame + 2, "up", Json::from(button));
            frame += 2;
        }
        if let Some(d) = s.get("drag") {
            let f = |i: usize| d.get(i).and_then(|v| v.as_f64()).unwrap_or(0.0);
            let n = s.get("steps").and_then(|v| v.as_i64()).unwrap_or(12) as i32;
            add(frame, "mouse", serde_json::json!([f(0), f(1)]));
            add(frame + 1, "down", Json::from(button));
            for i in 1..=n {
                let t = i as f64 / n as f64;
                add(frame + 1 + i, "mouse", serde_json::json!([f(0) + (f(2) - f(0)) * t, f(1) + (f(3) - f(1)) * t]));
            }
            add(frame + 2 + n, "up", Json::from(button));
            frame += 2 + n;
        }
        if let Some(k) = s.get("key") {
            add(frame, "keydown", k.clone());
            add(frame + 1, "keyup", k.clone());
            frame += 1;
        }
        for op in ["wheel", "down", "up", "type", "select", "command", "screenshot"] {
            if let Some(v) = s.get(op) {
                add(frame, op, v.clone());
            }
        }
        if s.get("quit").is_some() {
            add(frame, "quit", Json::Null);
        }
    }
    out
}

/// JSON with // and /* */ comments (nlohmann's `ignore_comments`).
pub fn parse_json_with_comments(text: &str) -> Option<Json> {
    serde_json::from_str(&strip_comments(text)).ok()
}

fn strip_comments(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    let mut in_str = false;
    while let Some(c) = chars.next() {
        if in_str {
            out.push(c);
            if c == '\\' {
                if let Some(n) = chars.next() {
                    out.push(n);
                }
            } else if c == '"' {
                in_str = false;
            }
            continue;
        }
        match (c, chars.peek()) {
            ('"', _) => {
                in_str = true;
                out.push(c);
            }
            ('/', Some('/')) => {
                for n in chars.by_ref() {
                    if n == '\n' {
                        out.push('\n');
                        break;
                    }
                }
            }
            ('/', Some('*')) => {
                chars.next();
                let mut prev = ' ';
                for n in chars.by_ref() {
                    if prev == '*' && n == '/' {
                        break;
                    }
                    prev = n;
                }
            }
            _ => out.push(c),
        }
    }
    out
}
