//! Shortcut manager (C++ `Shortcuts.cpp`, FR-UI-07): every editor command has an id, a context and a default key;
//! profiles override keys, conflicts are detected per context and the Shortcuts window rebinds keys interactively.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::rc::Rc;

use zengine_core::Json;

use crate::app::{EditorApp, Tool};
use crate::gui;
use crate::platform;

const NAMED_KEYS: &[(&str, gui::Key)] = &[
    ("Delete", gui::Key::Delete),
    ("Backspace", gui::Key::Backspace),
    ("Enter", gui::Key::Enter),
    ("Escape", gui::Key::Escape),
    ("Space", gui::Key::Space),
    ("Tab", gui::Key::Tab),
    ("Insert", gui::Key::Insert),
    ("Home", gui::Key::Home),
    ("End", gui::Key::End),
    ("PageUp", gui::Key::PageUp),
    ("PageDown", gui::Key::PageDown),
    ("Left", gui::Key::Left),
    ("Right", gui::Key::Right),
    ("Up", gui::Key::Up),
    ("Down", gui::Key::Down),
    ("Minus", gui::Key::Minus),
    ("Equal", gui::Key::Equal),
    ("Comma", gui::Key::Comma),
    ("Period", gui::Key::Period),
    ("Slash", gui::Key::Slash),
    ("Backquote", gui::Key::Grave),
    ("LeftBracket", gui::Key::LeftBracket),
    ("RightBracket", gui::Key::RightBracket),
    ("Semicolon", gui::Key::Semicolon),
];

/// The name of a key in shortcut text ("A", "5", "F3", "Delete"); empty for keys shortcuts cannot use.
pub fn key_name(key: gui::Key) -> String {
    match key {
        gui::Key::A
        | gui::Key::B
        | gui::Key::C
        | gui::Key::D
        | gui::Key::E
        | gui::Key::F
        | gui::Key::G
        | gui::Key::H
        | gui::Key::I
        | gui::Key::J
        | gui::Key::K
        | gui::Key::L
        | gui::Key::M
        | gui::Key::N
        | gui::Key::O
        | gui::Key::P
        | gui::Key::Q
        | gui::Key::R
        | gui::Key::S
        | gui::Key::T
        | gui::Key::U
        | gui::Key::V
        | gui::Key::W
        | gui::Key::X
        | gui::Key::Y
        | gui::Key::Z
        | gui::Key::Digit0
        | gui::Key::Digit1
        | gui::Key::Digit2
        | gui::Key::Digit3
        | gui::Key::Digit4
        | gui::Key::Digit5
        | gui::Key::Digit6
        | gui::Key::Digit7
        | gui::Key::Digit8
        | gui::Key::Digit9
        | gui::Key::F1
        | gui::Key::F2
        | gui::Key::F3
        | gui::Key::F4
        | gui::Key::F5
        | gui::Key::F6
        | gui::Key::F7
        | gui::Key::F8
        | gui::Key::F9
        | gui::Key::F10
        | gui::Key::F11
        | gui::Key::F12 => gui::key_name(key),
        _ => NAMED_KEYS.iter().find(|(_, k)| *k == key).map(|(n, _)| (*n).to_string()).unwrap_or_default(),
    }
}

/// Ctrl, Shift, Alt (generic, left and right) and the Super/Windows keys.
pub fn is_modifier_key(k: gui::Key) -> bool {
    k.is_modifier()
}

/// A key with modifiers ("Ctrl+Shift+S").
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct KeyCombo {
    /// Platform-neutral key (`Key::None` = unbound).
    pub key: gui::Key,
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
}

impl KeyCombo {
    pub fn new(key: gui::Key, ctrl: bool, shift: bool, alt: bool) -> Self {
        Self { key, ctrl, shift, alt }
    }
    pub fn is_empty(&self) -> bool {
        self.key == gui::Key::None
    }
    /// The combination is pressed this frame (exact modifiers).
    pub fn pressed(&self) -> bool {
        if self.key == gui::Key::None {
            return false;
        }
        let io = gui::io();
        io.key_ctrl == self.ctrl
            && io.key_shift == self.shift
            && io.key_alt == self.alt
            && gui::is_key_pressed(self.key, false)
    }
    pub fn to_text(&self) -> String {
        if self.key == gui::Key::None {
            return String::new();
        }
        let mut s = String::new();
        if self.ctrl {
            s += "Ctrl+";
        }
        if self.shift {
            s += "Shift+";
        }
        if self.alt {
            s += "Alt+";
        }
        s + &key_name(self.key)
    }
    /// "Ctrl+Shift+S", "%#s" (Unity menu syntax: % Ctrl, # Shift, & Alt), "F5", "Del".
    pub fn parse(text: &str) -> KeyCombo {
        let mut c = KeyCombo::default();
        for part in text.split('+') {
            let low = part.to_ascii_lowercase();
            match low.as_str() {
                "ctrl" | "control" | "%" => c.ctrl = true,
                "shift" | "#" => c.shift = true,
                "alt" | "&" => c.alt = true,
                "" => {}
                _ => {
                    let up = part.to_ascii_uppercase();
                    let b = up.as_bytes();
                    if b.len() == 1 && b[0].is_ascii_uppercase() {
                        c.key = gui::letter(b[0] as char);
                    } else if b.len() == 1 && b[0].is_ascii_digit() {
                        c.key = gui::digit((b[0] - b'0') as i32);
                    } else if b.len() >= 2 && b[0] == b'F' && b[1].is_ascii_digit() {
                        let n: i32 = up[1..]
                            .chars()
                            .take_while(|ch| ch.is_ascii_digit())
                            .collect::<String>()
                            .parse()
                            .unwrap_or(0);
                        if (1..=12).contains(&n) {
                            c.key = gui::function(n);
                        }
                    } else {
                        for &(n, k) in NAMED_KEYS {
                            if n.to_ascii_uppercase() == up
                                || (up == "DEL" && k == gui::Key::Delete)
                                || (up == "ESC" && k == gui::Key::Escape)
                            {
                                c.key = k;
                            }
                        }
                    }
                }
            }
        }
        c
    }
}

impl std::fmt::Display for KeyCombo {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.to_text())
    }
}

pub type CommandFn = Rc<dyn Fn(&mut EditorApp)>;

/// An editor command.
#[derive(Clone)]
pub struct Command {
    pub id: String,
    /// "Global" or "Scene View".
    pub context: String,
    pub default_key: KeyCombo,
    pub run: CommandFn,
}

/// A `[MenuItem]` of scripts (filled by the scripting bridge; shown in menus, shortcuts and search).
#[derive(Clone, Debug, Default)]
pub struct ScriptMenuItem {
    pub path: String,
    /// Display text ("Ctrl+Shift+T").
    pub shortcut: String,
    pub priority: i32,
    pub validate: bool,
    pub key: KeyCombo,
}

/// The command registry, the active profile and the Shortcuts window's state.
pub struct ShortcutState {
    pub commands: Vec<Command>,
    /// Keys of the active profile that differ from the defaults (by command id).
    pub overrides: BTreeMap<String, KeyCombo>,
    pub profile: String,
    pub capturing: bool,
    pub capture_id: String,
    pub filter: String,
    pub conflicts_only: bool,
    /// Where profiles live (default: `user_data_dir()/Shortcuts`).
    pub dir: Option<PathBuf>,
}

impl Default for ShortcutState {
    fn default() -> Self {
        Self {
            commands: Vec::new(),
            overrides: BTreeMap::new(),
            profile: "Default".into(),
            capturing: false,
            capture_id: String::new(),
            filter: String::new(),
            conflicts_only: false,
            dir: None,
        }
    }
}

impl ShortcutState {
    pub fn dir(&self) -> PathBuf {
        self.dir.clone().unwrap_or_else(|| platform::user_data_dir().join("Shortcuts"))
    }
    pub fn find(&self, id: &str) -> Option<&Command> {
        self.commands.iter().find(|c| c.id == id)
    }
}

impl EditorApp {
    pub fn add_command(&mut self, id: &str, context: &str, key: &str, run: impl Fn(&mut EditorApp) + 'static) {
        self.shortcuts.commands.push(Command {
            id: id.into(),
            context: context.into(),
            default_key: KeyCombo::parse(key),
            run: Rc::new(run),
        });
    }

    /// The editor's commands and their default keys.
    pub fn register_commands(&mut self) {
        self.shortcuts.commands.clear();
        fn panel(flag: fn(&mut EditorApp) -> &mut bool, window: &'static str) -> impl Fn(&mut EditorApp) {
            move |app: &mut EditorApp| {
                *flag(app) = true;
                app.pending_focus_window = window.into();
            }
        }
        self.add_command("File/New Scene", "Global", "Ctrl+N", |a| a.new_scene_command());
        self.add_command("File/Save", "Global", "Ctrl+S", |a| {
            if a.editing() {
                a.save_current_scene(false)
            }
        });
        self.add_command("File/Save As...", "Global", "Ctrl+Shift+S", |a| {
            if a.editing() {
                a.save_current_scene(true)
            }
        });
        self.add_command("File/Build Profiles...", "Global", "Ctrl+Shift+B", |a| a.show.build = true);
        self.add_command("File/Build And Run", "Global", "Ctrl+B", |a| {
            if a.editing() {
                a.request_build_and_run()
            }
        });
        self.add_command("Edit/Undo", "Global", "Ctrl+Z", |a| a.do_undo());
        self.add_command("Edit/Redo", "Global", "Ctrl+Y", |a| a.do_redo());
        self.add_command("Edit/Redo (Alternate)", "Global", "Ctrl+Shift+Z", |a| a.do_redo());
        self.add_command("Edit/Duplicate", "Global", "Ctrl+D", |a| {
            if a.selected_object().is_some() {
                a.duplicate_selection()
            }
        });
        self.add_command("Edit/Delete", "Global", "Delete", |a| {
            // Objects selected in the Scene view or the Hierarchy; assets are deleted by the Project browser.
            if a.selected_object().is_some() && a.objects_context() {
                a.delete_selected();
            }
        });
        self.add_command("Edit/Copy", "Global", "Ctrl+C", |a| a.copy_command());
        self.add_command("Edit/Cut", "Global", "Ctrl+X", |a| a.cut_command());
        self.add_command("Edit/Paste", "Global", "Ctrl+V", |a| a.paste_command());
        self.add_command("Edit/Select All", "Global", "Ctrl+A", |a| {
            if a.objects_context() {
                a.select_all_objects();
            }
        });
        self.add_command("Edit/Deselect All", "Global", "Shift+D", |a| a.deselect_all());
        self.add_command("Edit/Selection Back", "Global", "Alt+Left", |a| a.selection_step(true));
        self.add_command("Edit/Selection Forward", "Global", "Alt+Right", |a| a.selection_step(false));
        self.add_command("Edit/Play", "Global", "Ctrl+P", |a| a.toggle_play());
        self.add_command("Edit/Pause", "Global", "Ctrl+Shift+P", |a| a.toggle_pause());
        self.add_command("Edit/Step", "Global", "Ctrl+Alt+P", |a| a.step_frame());
        self.add_command("Edit/Search...", "Global", "Ctrl+K", |a| a.open_search());
        self.add_command("Edit/Project Settings...", "Global", "", |a| a.show.settings = true);
        self.add_command("Edit/Preferences...", "Global", "", |a| a.show.prefs = true);
        self.add_command("Edit/Shortcuts...", "Global", "", |a| a.show.shortcuts = true);
        self.add_command("GameObject/Create Empty", "Global", "Ctrl+Shift+N", |a| {
            if a.editing() {
                a.create_object("GameObject", None);
            }
        });
        self.add_command("GameObject/Group Selection", "Global", "Ctrl+G", |a| {
            if a.editing() {
                a.group_selection()
            }
        });
        self.add_command("Window/Scene", "Global", "Ctrl+1", panel(|a| &mut a.show.scene, "Scene"));
        self.add_command("Window/Game", "Global", "Ctrl+2", panel(|a| &mut a.show.game, "Game"));
        self.add_command("Window/Inspector", "Global", "Ctrl+3", panel(|a| &mut a.show.inspector, "Inspector"));
        self.add_command("Window/Hierarchy", "Global", "Ctrl+4", panel(|a| &mut a.show.hierarchy, "Hierarchy"));
        self.add_command("Window/Project", "Global", "Ctrl+5", panel(|a| &mut a.show.project, "Project"));
        self.add_command("Window/Content Drawer", "Global", "Ctrl+Space", |a| a.toggle_content_drawer());
        self.add_command("Window/Animation", "Global", "Ctrl+6", panel(|a| &mut a.show.animation, "Animation"));
        self.add_command("Window/Profiler", "Global", "Ctrl+7", panel(|a| &mut a.show.profiler, "Profiler"));
        self.add_command("Window/Console", "Global", "Ctrl+Shift+C", panel(|a| &mut a.show.console, "Console"));
        self.add_command("Window/Background Tasks", "Global", "", |a| a.show.tasks = true);
        self.add_command("Window/Maximize Panel", "Global", "Shift+Space", |a| a.toggle_maximize_panel());
        self.add_command("Window/Close Tab", "Global", "Ctrl+W", |a| a.close_focused_tab());
        self.add_command("Window/Reopen Closed Window", "Global", "Ctrl+Shift+T", |a| {
            a.reopen_closed_window();
        });
        self.add_command("Window/Next Tab", "Global", "Ctrl+PageDown", |a| a.cycle_tab(1));
        self.add_command("Window/Previous Tab", "Global", "Ctrl+PageUp", |a| a.cycle_tab(-1));
        self.add_command("Window/Dock All Floating Windows", "Global", "", |_| {
            crate::dock::with_dock(|d| d.dock_all_floating())
        });
        self.add_command("Tools/Hand", "Scene View", "Q", |a| a.tool = Tool::Hand);
        self.add_command("Tools/Move", "Scene View", "W", |a| a.tool = Tool::Move);
        self.add_command("Tools/Rotate", "Scene View", "E", |a| a.tool = Tool::Rotate);
        self.add_command("Tools/Scale", "Scene View", "R", |a| a.tool = Tool::Scale);
        self.add_command("Tools/Rect", "Scene View", "T", |a| a.tool = Tool::Rect);
        self.add_command("Tools/Transform", "Scene View", "Y", |a| a.tool = Tool::Transform);
        self.add_command("Tools/Toggle Pivot Space", "Scene View", "X", |a| a.local_space = !a.local_space);
        self.add_command("Scene View/Frame Selected", "Scene View", "F", |a| a.focus_selection());
        self.add_command("Scene View/Toggle Visibility", "Scene View", "H", |a| a.toggle_selection_visibility());
        self.add_command("Scene View/Overlay Menu", "Scene View", "Backquote", |a| {
            a.open_menu(|a| a.draw_overlay_menu(), None)
        });
    }

    /// The key of a command: the profile's override, else the default; `"Menu/<path>"` ids are `[MenuItem]`s.
    pub fn shortcut_binding(&self, id: &str) -> KeyCombo {
        if let Some(k) = self.shortcuts.overrides.get(id) {
            return *k;
        }
        if let Some(c) = self.shortcuts.find(id) {
            return c.default_key;
        }
        if let Some(path) = id.strip_prefix("Menu/")
            && let Some(m) = self.script_menus.iter().find(|m| m.path == path)
        {
            return m.key;
        }
        KeyCombo::default()
    }

    /// The shortcut text shown next to a menu item (None: no key).
    pub fn shortcut_text(&self, id: &str) -> Option<String> {
        let s = self.shortcut_binding(id).to_text();
        (!s.is_empty()).then_some(s)
    }

    pub fn run_command(&mut self, id: &str) -> bool {
        if let Some(c) = self.shortcuts.find(id) {
            let run = c.run.clone();
            run(self);
            return true;
        }
        if let Some(path) = id.strip_prefix("Menu/") {
            self.pending_menu.push((path.to_string(), 0));
            return true;
        }
        false
    }

    /// The command bound to a key pressed this frame, if any: commands of an active narrower context win over
    /// global ones; `[MenuItem]` shortcuts come after the editor's commands. `scene_active`: the Scene view has the
    /// mouse or the focus; `canvas_keys`: a focused canvas (dope sheet, graph, timeline) uses plain keys.
    pub fn pressed_command(&self, scene_active: bool, canvas_keys: bool) -> Option<String> {
        let mut best: Option<&Command> = None;
        for c in &self.shortcuts.commands {
            if c.context == "Scene View" && !scene_active {
                continue;
            }
            let k = self.shortcut_binding(&c.id);
            if !k.pressed() {
                continue;
            }
            if canvas_keys && !k.ctrl && !k.alt {
                continue;
            }
            if best.is_none_or(|b| b.context == "Global" && c.context != "Global") {
                best = Some(c);
            }
        }
        if let Some(b) = best {
            return Some(b.id.clone());
        }
        for m in &self.script_menus {
            if m.path.starts_with("CONTEXT/") {
                continue;
            }
            let id = format!("Menu/{}", m.path);
            if self.shortcut_binding(&id).pressed() {
                return Some(id);
            }
        }
        None
    }

    /// Runs the command bound to a pressed key (C++ `DispatchShortcuts`).
    pub fn dispatch_shortcuts(&mut self) {
        self.refresh_script_extras();
        if gui::want_text_input() || self.shortcuts.capturing || !self.has_project || self.safe_mode {
            return;
        }
        let scene_active = (self.scene_hovered || self.scene_focused) && self.camera_drag == 0;
        let canvas_keys = crate::panels::canvas_uitk::any_has_keyboard() && !scene_active;
        self.refresh_script_menus();
        if let Some(id) = self.pressed_command(scene_active, canvas_keys) {
            self.run_command(&id);
        }
    }

    /// Commands sharing a key in the same context (and `[MenuItem]`s, which are global).
    pub fn shortcut_conflicts(&self, id: &str) -> Vec<String> {
        let mut out = Vec::new();
        let k = self.shortcut_binding(id);
        if k.is_empty() {
            return out;
        }
        let ctx = self.shortcuts.find(id).map_or("Global".to_string(), |c| c.context.clone());
        for c in &self.shortcuts.commands {
            if c.id != id && self.shortcut_binding(&c.id) == k && c.context == ctx {
                out.push(c.id.clone());
            }
        }
        for m in &self.script_menus {
            let mid = format!("Menu/{}", m.path);
            if mid != id && ctx == "Global" && self.shortcut_binding(&mid) == k && !m.path.starts_with("CONTEXT/") {
                out.push(mid);
            }
        }
        out
    }

    // ------------------------------------------------------------------ profiles

    /// "Default" and the saved profiles.
    pub fn shortcut_profiles(&self) -> Vec<String> {
        let mut out = vec!["Default".to_string()];
        if let Ok(rd) = std::fs::read_dir(self.shortcuts.dir()) {
            let mut names: Vec<String> = rd
                .flatten()
                .map(|e| e.path())
                .filter(|p| p.extension().is_some_and(|e| e == "json"))
                .filter_map(|p| p.file_stem().map(|s| s.to_string_lossy().into_owned()))
                .collect();
            names.sort();
            out.extend(names);
        }
        out
    }

    pub fn load_shortcut_profile(&mut self, name: &str) {
        self.shortcuts.overrides.clear();
        self.shortcuts.profile = if name.is_empty() { "Default".into() } else { name.into() };
        if self.shortcuts.profile == "Default" {
            return;
        }
        let file = self.shortcuts.dir().join(format!("{}.json", self.shortcuts.profile));
        let Ok(text) = zengine_core::files::read_text_file(file) else {
            self.shortcuts.profile = "Default".into();
            return;
        };
        let Ok(j) = serde_json::from_str::<Json>(&text) else { return };
        if let Some(b) = j.get("bindings").and_then(|b| b.as_object()) {
            for (id, v) in b {
                if let Some(s) = v.as_str() {
                    self.shortcuts.overrides.insert(id.clone(), KeyCombo::parse(s));
                }
            }
        }
    }

    /// The profile file content: {"bindings": {id: "keys"}} with ids sorted (C++ std::map order).
    pub fn shortcut_profile_json(&self) -> Json {
        let mut b = serde_json::Map::new();
        for (id, k) in &self.shortcuts.overrides {
            b.insert(id.clone(), Json::from(k.to_text()));
        }
        serde_json::json!({"bindings": Json::Object(b)})
    }

    pub fn save_shortcut_profile(&self) {
        if self.shortcuts.profile == "Default" || (self.ephemeral && self.shortcuts.dir.is_none()) {
            return;
        }
        let file = self.shortcuts.dir().join(format!("{}.json", self.shortcuts.profile));
        let _ = zengine_core::files::write_text_file(file, &crate::json_dump(&self.shortcut_profile_json(), 2));
    }

    /// Rebinds a command. The Default profile is read-only: the first edit makes a "Custom" copy.
    pub fn set_binding(&mut self, id: &str, k: KeyCombo) {
        if self.shortcuts.profile == "Default" {
            let profiles = self.shortcut_profiles();
            let mut name = "Custom".to_string();
            let mut n = 2;
            while profiles.contains(&name) {
                name = format!("Custom {n}");
                n += 1;
            }
            self.shortcuts.profile = name.clone();
            self.set_status(&format!("Shortcut profile '{name}' created (Default is read-only)"), 0);
        }
        self.shortcuts.overrides.insert(id.to_string(), k);
        self.save_shortcut_profile();
        self.save_preferences();
    }

    /// Key capture for the binding being edited (Esc cancels, Backspace clears).
    pub fn shortcut_capture_tick(&mut self) {
        if !self.shortcuts.capturing {
            return;
        }
        let io = gui::io();
        let id = self.shortcuts.capture_id.clone();
        if gui::is_key_pressed(gui::Key::Escape, false) {
            self.shortcuts.capturing = false;
        } else if gui::is_key_pressed(gui::Key::Backspace, false) && !io.key_ctrl && !io.key_shift && !io.key_alt {
            self.set_binding(&id, KeyCombo::default());
            self.shortcuts.capturing = false;
        } else {
            for &k in gui::Key::ALL {
                if is_modifier_key(k) || !gui::is_key_pressed(k, false) || key_name(k).is_empty() {
                    continue;
                }
                self.set_binding(&id, KeyCombo::new(k, io.key_ctrl, io.key_shift, io.key_alt));
                self.shortcuts.capturing = false;
                break;
            }
        }
    }

    pub fn delete_shortcut_profile(&mut self) {
        let _ = std::fs::remove_file(self.shortcuts.dir().join(format!("{}.json", self.shortcuts.profile)));
        self.load_shortcut_profile("Default");
        self.save_preferences();
    }

    pub fn draw_shortcuts_window(&mut self) {
        self.dock_window(
            "Shortcuts",
            zengine_math::Vec2::new(720.0, 520.0),
            |a| &mut a.show.shortcuts,
            |app| {
                app.toolkit_window("Shortcuts", |f, app| app.build_shortcuts_ui(f), None, 0.0, 0.0);
            },
        );
        if !self.show.shortcuts {
            self.shortcuts.capturing = false;
        }
    }
}
