//! Window layouts (C++ `Layouts.cpp`, FR-UI-03): built-in presets and named user layouts (dock tree + open panels)
//! that can be saved, switched, deleted and reset. User layouts live in `user_data_dir()/Layouts`; the dock tree of
//! the session in `user_data_dir()/dock_layout.json`. Files are byte-compatible with the C++ editor's.

use std::path::PathBuf;

use zengine_core::Json;

use crate::app::{Dialog, EditorApp};
use crate::dock::with_dock;
use crate::menu;
use crate::platform;

/// The built-in layouts.
pub const PRESETS: [&str; 5] = ["Default", "2 by 3", "4 Split", "Tall", "Wide"];

fn tabs(t: &[&str]) -> Json {
    serde_json::json!({"tabs": t, "active": t[0]})
}
fn split(dir: &str, ratio: f32, a: Json, b: Json) -> Json {
    serde_json::json!({"split": dir, "ratio": ratio as f64, "a": a, "b": b})
}

/// The dock tree of a preset (DockManager::load format); unknown names give the Default layout.
pub fn preset_tree(preset: &str) -> Json {
    let views = tabs(&["Scene", "Game"]);
    match preset {
        "2 by 3" => split(
            "h",
            0.55,
            split("v", 0.5, tabs(&["Scene"]), tabs(&["Game"])),
            split(
                "h",
                0.58,
                split("h", 0.5, tabs(&["Hierarchy"]), tabs(&["Project", "Console"])),
                tabs(&["Inspector"]),
            ),
        ),
        "4 Split" => split(
            "h",
            0.5,
            split("v", 0.5, tabs(&["Scene"]), tabs(&["Hierarchy", "Project"])),
            split("v", 0.5, tabs(&["Game"]), tabs(&["Inspector", "Console"])),
        ),
        "Tall" => split(
            "h",
            0.76,
            split("h", 0.72, views, split("v", 0.5, tabs(&["Hierarchy"]), tabs(&["Project", "Console"]))),
            tabs(&["Inspector"]),
        ),
        "Wide" => split(
            "h",
            0.78,
            split("v", 0.62, views, split("h", 0.3, tabs(&["Hierarchy"]), tabs(&["Project", "Console"]))),
            tabs(&["Inspector"]),
        ),
        // Default: Hierarchy | (Scene/Game over Project/Console/Animation/Animator) | Inspector.
        _ => split(
            "h",
            0.17,
            tabs(&["Hierarchy"]),
            split(
                "h",
                0.78,
                split("v", 0.7, views, tabs(&["Project", "Console", "Animation", "Animator"])),
                tabs(&["Inspector"]),
            ),
        ),
    }
}

impl EditorApp {
    /// The dock tree: a pending layout switch, else the saved session tree, else the current preset.
    pub fn ensure_dock_tree(&mut self) {
        let pending = std::mem::take(&mut self.pending_dock_tree);
        let empty = with_dock(|d| {
            if d.default_next_to.is_empty() {
                d.default_next_to = [
                    ("Animation", "Project"),
                    ("Animator", "Project"),
                    ("Timeline", "Project"),
                    ("Profiler", "Project"),
                ]
                .into_iter()
                .map(|(a, b)| (a.to_string(), b.to_string()))
                .collect();
            }
            d.is_empty()
        });
        if pending.is_null() && !empty {
            return;
        }
        let current = self.current_layout.clone();
        let saved = if self.ephemeral || !pending.is_null() {
            None
        } else {
            zengine_core::files::read_text_file(platform::user_data_dir().join("dock_layout.json"))
                .ok()
                .and_then(|t| serde_json::from_str::<Json>(&t).ok())
                .filter(|j| j.is_object())
        };
        with_dock(|d| {
            if !pending.is_null() {
                d.load(&pending);
                return;
            }
            if !d.is_empty() {
                return;
            }
            if let Some(j) = saved {
                d.load(&j);
                if !d.is_empty() {
                    return;
                }
            }
            d.load(&preset_tree(if current.is_empty() { "Default" } else { &current }));
            if d.is_empty() {
                d.load(&preset_tree("Default"));
            }
        });
    }

    pub fn save_dock_tree(&self) {
        if self.ephemeral {
            return;
        }
        let Some(j) = with_dock(|d| (!d.is_empty()).then(|| d.save())) else { return };
        let _ = zengine_core::files::write_text_file(
            platform::user_data_dir().join("dock_layout.json"),
            &crate::json_dump(&j, 1),
        );
    }

    /// Scripted/batch runs keep their layouts in a temporary folder so they never touch the user's.
    pub fn layout_dir(&self) -> PathBuf {
        if self.ephemeral {
            return std::env::temp_dir().join("ZEngine").join("Layouts");
        }
        platform::user_data_dir().join("Layouts")
    }

    /// Names of the saved user layouts, sorted.
    pub fn user_layouts(&self) -> Vec<String> {
        let mut out: Vec<String> = std::fs::read_dir(self.layout_dir())
            .map(|rd| {
                rd.flatten()
                    .map(|e| e.path())
                    .filter(|p| p.extension().is_some_and(|e| e == "json"))
                    .filter_map(|p| p.file_stem().map(|s| s.to_string_lossy().into_owned()))
                    .collect()
            })
            .unwrap_or_default();
        out.sort();
        out
    }

    /// The open-window flags a layout saves ("panels").
    pub fn panel_state(&self) -> Json {
        let s = &self.show;
        serde_json::json!({
            "hierarchy": s.hierarchy, "inspector": s.inspector, "project": s.project, "console": s.console,
            "scene": s.scene, "game": s.game, "animation": s.animation, "animator": s.animator,
            "profiler": s.profiler, "testRunner": s.test_runner, "lighting": s.lighting,
        })
    }

    pub fn apply_panel_state(&mut self, p: &Json) {
        if !p.is_object() {
            return;
        }
        let b = |k: &str, d: bool| p.get(k).and_then(|v| v.as_bool()).unwrap_or(d);
        let s = &mut self.show;
        s.hierarchy = b("hierarchy", true);
        s.inspector = b("inspector", true);
        s.project = b("project", true);
        s.console = b("console", true);
        s.scene = b("scene", true);
        s.game = b("game", true);
        s.animation = b("animation", false);
        s.animator = b("animator", false);
        s.profiler = b("profiler", false);
        s.test_runner = b("testRunner", false);
        s.lighting = b("lighting", false);
    }

    /// Switches to a preset or a saved layout (applied at the next frame).
    pub fn apply_layout(&mut self, name: &str) {
        if PRESETS.contains(&name) {
            self.layout_preset = name.to_string();
            self.pending_dock_tree = preset_tree(name);
            self.apply_panel_state(&serde_json::json!({}));
            self.current_layout = name.to_string();
            self.save_preferences();
            return;
        }
        let Ok(text) = zengine_core::files::read_text_file(self.layout_dir().join(format!("{name}.json"))) else {
            self.set_status(&format!("Layout '{name}' not found"), 0);
            return;
        };
        let Ok(j) = serde_json::from_str::<Json>(&text) else { return };
        if !j.is_object() {
            return;
        }
        self.apply_panel_state(j.get("panels").unwrap_or(&serde_json::json!({})));
        if let Some(d) = j.get("dock") {
            self.pending_dock_tree = d.clone();
        }
        self.current_layout = name.to_string();
        self.save_preferences();
    }

    /// The content of a saved layout: {"panels": {...}, "dock": {...}}.
    pub fn layout_json(&self) -> Json {
        let mut j = serde_json::json!({"panels": self.panel_state()});
        if let Some(d) = with_dock(|d| (!d.is_empty()).then(|| d.save())) {
            j["dock"] = d;
        }
        j
    }

    pub fn save_layout(&mut self, name: &str) {
        if name.is_empty() {
            return;
        }
        if PRESETS.contains(&name) {
            self.set_status(&format!("'{name}' is a built-in layout; choose another name"), 0);
            return;
        }
        let j = self.layout_json();
        let _ = zengine_core::files::write_text_file(
            self.layout_dir().join(format!("{name}.json")),
            &crate::json_dump(&j, 1),
        );
        self.current_layout = name.to_string();
        self.save_preferences();
        self.set_status(&format!("Layout '{name}' saved"), 0);
    }

    pub fn delete_layout(&mut self, name: &str) {
        let _ = std::fs::remove_file(self.layout_dir().join(format!("{name}.json")));
        if self.current_layout == name {
            self.current_layout = "Default".into();
        }
        self.save_preferences();
    }

    /// Window > Layouts (`submenu`), or its items alone (the toolbar's Layout dropdown).
    pub fn draw_layout_menu(&mut self, submenu: bool) {
        if submenu && !menu::begin_menu("Layouts", true) {
            return;
        }
        for p in PRESETS {
            if menu::menu_item(p, None, self.current_layout == p, true) {
                self.apply_layout(p);
            }
        }
        let user = self.user_layouts();
        if !user.is_empty() {
            menu::separator();
        }
        for n in &user {
            if menu::menu_item(n, None, self.current_layout == *n, true) {
                self.apply_layout(n);
            }
        }
        menu::separator();
        if menu::menu_item("Save Layout...", None, false, true) {
            self.dialog = Dialog::SaveLayout;
            self.name_buf = if self.current_layout.is_empty() || self.current_layout == "Default" {
                "My Layout".into()
            } else {
                self.current_layout.clone()
            };
        }
        if menu::begin_menu("Delete Layout", !user.is_empty()) {
            for n in &user {
                if menu::menu_item(n, None, false, true) {
                    self.delete_layout(n);
                }
            }
            menu::end_menu();
        }
        if menu::menu_item("Revert Factory Settings", None, false, true) {
            self.apply_layout("Default");
        }
        if submenu {
            menu::end_menu();
        }
    }
}
