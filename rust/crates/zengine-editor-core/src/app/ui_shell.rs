//! Editor preferences persistence, UI Toolkit window/modal helpers, dockspace, title bar, Safe Mode,
//! Start screen, and top-level Build And Run entry points.

use std::path::Path;
use std::rc::Rc;

use zengine_core::{Json, log_info, log_warn};
use zengine_engine::PlayState;
use zengine_math::Vec2;
use zengine_render::GraphicsApi;

use super::types::{DeferredScope, gui_color};
use super::{EditorApp, MENU_BAR_HEIGHT, SAFE_MODE_BAR_HEIGHT};
use crate::form::{Form, FormWindow};
use crate::gui;
use crate::host;
use crate::panels;
use crate::platform;

impl EditorApp {
    // ------------------------------------------------------------------ preferences

    /// Switches the scripts' code optimization (Preferences, status bar) and recompiles them: right away in edit mode,
    /// in Play as Preferences > Script changes while playing says.
    pub fn set_code_optimization(&mut self, release: bool) {
        self.prefs.code_optimization = release as i32;
        self.save_preferences();
        if self.engine.scripts().release_code() == release {
            return;
        }
        self.engine.scripts().set_release_code(release);
        self.pending_script_changes = true;
        if self.engine.state() == PlayState::Edit {
            self.engine.begin_rebuild_scripts_async();
        }
        let mode = if release { "Release" } else { "Debug" };
        self.set_status(&format!("Code optimization: {mode} (recompiling)"), 0);
    }

    pub fn load_preferences(&mut self) {
        let Ok(text) = zengine_core::files::read_text_file(platform::user_data_dir().join("preferences.json")) else {
            return;
        };
        let Ok(j) = serde_json::from_str::<Json>(&text) else { return };
        if !j.is_object() {
            return;
        }
        let p = &mut self.prefs;
        let int = |k: &str, d: i32| j.get(k).and_then(|v| v.as_i64()).map_or(d, |v| v as i32);
        let boolean = |k: &str, d: bool| j.get(k).and_then(|v| v.as_bool()).unwrap_or(d);
        let string = |k: &str, d: &str| j.get(k).and_then(|v| v.as_str()).unwrap_or(d).to_string();
        p.script_changes_while_playing = int("scriptChangesWhilePlaying", p.script_changes_while_playing).clamp(0, 2);
        p.auto_refresh = boolean("autoRefresh", p.auto_refresh);
        // The theme by name ("theme" was an unused Dark/Light index).
        let theme_name = string("editorTheme", crate::theme::THEMES[0]);
        p.theme = crate::theme::THEMES.iter().position(|t| *t == theme_name).unwrap_or(0) as i32;
        for (t, name) in crate::theme::THEMES.iter().enumerate() {
            p.reset_theme_colors(t);
            let Some(changed) = j.get("editorColors").and_then(|c| c.get(*name)).and_then(Json::as_object) else {
                continue;
            };
            for (token, value) in changed {
                if let (Some(i), Some(c)) =
                    (crate::theme::token_index(token), value.as_str().and_then(crate::theme::parse_color))
                {
                    p.theme_colors[t][i] = gui_color(c);
                }
            }
        }
        if let Some(sh) = j.get("editorShape") {
            let num = |k: &str, d: f32| sh.get(k).and_then(Json::as_f64).map_or(d, |v| v as f32);
            let d = crate::theme::Shape::default();
            p.theme_shape = crate::theme::Shape {
                radius: num("radius", d.radius),
                tab_radius: num("tabRadius", d.tab_radius),
                panel_radius: num("panelRadius", d.panel_radius),
                control_height: num("controlHeight", d.control_height),
                row_height: num("rowHeight", d.row_height),
                spacing: num("spacing", d.spacing),
                scrollbar: num("scrollbar", d.scrollbar),
            }
            .clamped();
        }
        p.ui_scale = (j.get("uiScale").and_then(|v| v.as_f64()).unwrap_or(p.ui_scale as f64) as f32).clamp(0.75, 2.0);
        p.console_collapse = boolean("consoleCollapse", p.console_collapse);
        p.console_clear_on_play = boolean("consoleClearOnPlay", p.console_clear_on_play);
        p.console_clear_on_build = boolean("consoleClearOnBuild", p.console_clear_on_build);
        p.console_error_pause = boolean("consoleErrorPause", p.console_error_pause);
        p.shortcut_profile = string("shortcutProfile", &p.shortcut_profile);
        p.layout = string("layout", &p.layout);
        p.allow_local_agents = boolean("allowLocalAgents", p.allow_local_agents);
        p.code_optimization = int("codeOptimization", p.code_optimization).clamp(0, 1);
        if let Some(list) = j.get("graphicsApis").and_then(|v| v.as_array()) {
            let supported = GraphicsApi::supported();
            let mut apis = Vec::new();
            for g in list.iter().filter_map(|v| v.as_str().and_then(GraphicsApi::from_key)) {
                if supported.contains(&g) && !apis.contains(&g) {
                    apis.push(g);
                }
            }
            if !apis.is_empty() {
                p.graphics_apis = apis;
            }
        }
        self.graphics_api_draft = self.prefs.graphics_api_rows();
    }

    /// The preferences file content (key order of the C++ editor).
    pub fn preferences_json(&self) -> Json {
        let p = &self.prefs;
        serde_json::json!({
            "scriptChangesWhilePlaying": p.script_changes_while_playing,
            "autoRefresh": p.auto_refresh,
            "editorTheme": crate::theme::THEMES[p.theme.clamp(0, crate::theme::THEMES.len() as i32 - 1) as usize],
            "editorColors": self.changed_theme_colors(),
            "editorShape": {
                "radius": p.theme_shape.radius as f64,
                "tabRadius": p.theme_shape.tab_radius as f64,
                "panelRadius": p.theme_shape.panel_radius as f64,
                "controlHeight": p.theme_shape.control_height as f64,
                "rowHeight": p.theme_shape.row_height as f64,
                "spacing": p.theme_shape.spacing as f64,
                "scrollbar": p.theme_shape.scrollbar as f64,
            },
            "uiScale": p.ui_scale as f64,
            "consoleCollapse": p.console_collapse,
            "consoleClearOnPlay": p.console_clear_on_play,
            "consoleClearOnBuild": p.console_clear_on_build,
            "consoleErrorPause": p.console_error_pause,
            "shortcutProfile": self.shortcuts.profile,
            "layout": self.current_layout,
            "graphicsApis": p.graphics_apis.iter().map(|g| g.key()).collect::<Vec<_>>(),
            "allowLocalAgents": p.allow_local_agents,
            "codeOptimization": p.code_optimization,
        })
    }

    /// The colours the user changed, by theme and token (`{"Dark": {"accent": "#3A79BB"}}`).
    fn changed_theme_colors(&self) -> Json {
        let mut out = serde_json::Map::new();
        for (t, name) in crate::theme::THEMES.iter().enumerate() {
            let preset = crate::theme::preset_colors(t);
            let mut changed = serde_json::Map::new();
            for (i, c) in self.prefs.theme_colors[t].iter().enumerate() {
                let c = gui::from_color(zengine_math::Color::rgba(c[0], c[1], c[2], c[3]));
                if c != preset[i] {
                    changed.insert(crate::theme::TOKENS[i].name.into(), crate::theme::hex_color(c).into());
                }
            }
            if !changed.is_empty() {
                out.insert((*name).into(), changed.into());
            }
        }
        out.into()
    }

    /// Device pixels per UI unit: the UI scale preference on top of the system display scale. Scripted runs keep
    /// 1.0 for the system part so their click coordinates do not depend on the machine.
    pub fn ui_scale(&self) -> f32 {
        let system = match &self.window {
            Some(w) if !self.ephemeral => w.scale_factor(),
            _ => 1.0,
        };
        self.prefs.ui_scale * system
    }

    /// Makes the preferences' look the editor's (panels restyle on their next frame).
    pub fn apply_look(&self) {
        crate::theme::set(self.prefs.look());
    }

    pub fn save_preferences(&self) {
        if self.ephemeral {
            return;
        }
        let _ = zengine_core::files::write_text_file(
            platform::user_data_dir().join("preferences.json"),
            &crate::json_dump(&self.preferences_json(), 2),
        );
    }

    // ------------------------------------------------------------------ toolkit windows

    /// Draws the current window's content with the toolkit window `name`, built by `build` on first use (C++
    /// `ToolkitWindow`). `height > 0`: a strip of that height; `width > 0`: that width.
    pub fn toolkit_window(
        &mut self,
        name: &str,
        build: impl FnOnce(&mut Form<EditorApp>, &mut EditorApp),
        uss: Option<&str>,
        height: f32,
        width: f32,
    ) {
        let _scope = DeferredScope::enter(&self.deferred);
        if !self.uitk_windows.contains_key(name) {
            self.uitk_windows.insert(name.to_string(), FormWindow::default());
        }
        let mut w = std::mem::take(self.uitk_windows.get_mut(name).expect("toolkit window slot"));
        w.draw(self, name, build, uss, height, width);
        if let Some(slot) = self.uitk_windows.get_mut(name) {
            *slot = w;
        } else {
            self.uitk_windows.insert(name.to_string(), w);
        }
    }

    /// Like [`EditorApp::toolkit_window`], for a panel inside a window that has other parts (C++ `ToolkitPanel`).
    pub fn toolkit_panel(
        &mut self,
        name: &str,
        build: impl FnOnce(&mut Form<EditorApp>, &mut EditorApp),
        uss: Option<&str>,
        height: f32,
        width: f32,
    ) {
        self.toolkit_window(name, build, uss, height, width);
    }

    /// The host of a toolkit window drawn before (title bar hit tests, screen positions).
    pub fn toolkit_host(&self, name: &str) -> Option<&host::UiHost> {
        self.uitk_windows.get(name).and_then(|w| w.host())
    }

    /// Screen position of a panel-space point of an element of one of the toolkit windows (C++ `ToScreen`); the
    /// mouse when the element's panel is not one of them.
    pub fn to_screen(&self, e: zengine_ui::uitk::Element, p: Vec2) -> Vec2 {
        if let Some(panel) = e.panel() {
            for w in self.uitk_windows.values() {
                if let Some(h) = w.host()
                    && Rc::ptr_eq(h.panel(), &panel)
                {
                    return host::to_screen(h, p);
                }
            }
        }
        gui::mouse_pos()
    }

    /// A dockable window: `open` is its visibility flag (cleared by the tab's close button); `body` draws the
    /// content when the window is shown (not an inactive tab). `size`: the size of a new floating window.
    pub fn dock_window(
        &mut self,
        name: &str,
        size: Vec2,
        open: fn(&mut EditorApp) -> &mut bool,
        body: impl FnOnce(&mut EditorApp),
    ) {
        if size.x > 0.0 && size.y > 0.0 {
            gui::set_next_window_size(size);
        }
        let mut o = *open(self);
        let shown = crate::dock::dock_begin(name, Some(&mut o), 0);
        *open(self) = o;
        if shown {
            body(self);
        }
        gui::end();
    }

    /// A modal window with UI Toolkit content: blocks the editor, centred; the content sizes it (height 0: measured
    /// from the content) (C++ `ToolkitModal`). Call it every frame while the modal is open.
    pub fn toolkit_modal(&mut self, title: &str, size: Vec2, build: impl FnOnce(&mut Form<EditorApp>, &mut EditorApp)) {
        let h = if size.y > 0.0 { size.y } else { self.modal_heights.get(title).copied().unwrap_or(120.0) };
        self.begin_modal(title, Vec2::new(size.x, h));
        let key = format!("Modal {title}");
        self.toolkit_window(&key, build, None, 0.0, 0.0);
        if size.y <= 0.0
            && let Some(w) = self.uitk_windows.get(&key).and_then(|w| w.host())
            && w.root().child_count() > 0
        {
            // Measured: the content box's natural height (the root fills the window).
            w.root().add_class("ed-modal");
            let content = w.root().child_at(0);
            let want = (content.layout().h * w.panel().scale.get()).ceil();
            if want > 0.0 {
                self.modal_heights.insert(title.to_string(), want);
            }
        }
        gui::end();
    }

    /// The dimmed background and the modal window with its title strip (C++ `BeginModal`; ended by `gui::end`).
    pub fn begin_modal(&mut self, title: &str, content_size: Vec2) {
        const TITLE_H: f32 = 26.0;
        let vp = gui::main_viewport();
        gui::set_next_window_pos(vp.pos);
        gui::set_next_window_size(vp.size);
        gui::begin("##modaldim", gui::flags::NO_INPUTS | gui::flags::TOPMOST);
        if let Some(w) = gui::current_window() {
            gui::bring_window_to_display_front(w);
        }
        gui::add_rect_filled(vp.pos, vp.pos + vp.size, gui::rgba(0, 0, 0, 100));
        gui::end();
        let size = Vec2::new(content_size.x, content_size.y + TITLE_H);
        let c = vp.center();
        gui::set_next_window_pos(Vec2::new((c.x - size.x * 0.5).floor(), (c.y - size.y * 0.5).floor()));
        gui::set_next_window_size(size);
        gui::begin(title, gui::flags::MODAL | gui::flags::TOPMOST);
        if let Some(w) = gui::current_window() {
            gui::bring_window_to_display_front(w);
        }
        let text = crate::menu::display_text(title);
        self.toolkit_window(
            &format!("Modal Title {text}"),
            move |f, _| {
                f.text(&text, "dlg-title");
            },
            Some(".dlg-title { -unity-font-style: bold; padding: 4px 8px; background-color: var(--bg-header); }"),
            TITLE_H,
            0.0,
        );
    }

    // ------------------------------------------------------------------ title bar, docking

    /// The dock tree: the user's saved layout or the current preset (C++ `BeginDockspace`).
    pub fn begin_dockspace(&mut self) {
        self.ensure_dock_tree();
        let vp = gui::main_viewport();
        crate::dock::with_dock(|d| d.begin_frame(vp.work_pos, vp.work_size));
        if let Some(req) = crate::dock::with_dock(|d| d.take_menu_request()) {
            self.open_dock_menu(req);
        }
    }

    pub fn focus_window(&mut self, name: &str) {
        crate::dock::with_dock(|d| d.focus(name));
    }

    /// The title bar: window caption, main menus and main toolbar in one row (C++ `DrawMenuBar`).
    pub fn draw_menu_bar(&mut self) {
        if self.has_project {
            self.dispatch_shortcuts();
        }
        let vp = gui::main_viewport();
        gui::set_next_window_pos(vp.pos);
        gui::set_next_window_size(Vec2::new(vp.size.x, MENU_BAR_HEIGHT));
        gui::begin("##MainMenuBar", gui::flags::NO_BRING_TO_FRONT_ON_FOCUS);
        self.menus.bar_origin = vp.pos;
        self.toolkit_window("Title Bar", |f, app| app.build_title_bar_ui(f), None, MENU_BAR_HEIGHT, vp.size.x);
        self.publish_title_bar_hit_test();
        gui::end();
    }

    pub fn draw_safe_mode_bar(&mut self) {
        let vp = gui::main_viewport();
        gui::set_next_window_pos(Vec2::new(vp.pos.x, vp.pos.y + MENU_BAR_HEIGHT));
        gui::set_next_window_size(Vec2::new(vp.size.x, SAFE_MODE_BAR_HEIGHT));
        gui::begin("##safemode", gui::flags::NO_BRING_TO_FRONT_ON_FOCUS);
        self.toolkit_window("Safe Mode", |f, app| app.build_safe_mode_ui(f), None, 0.0, 0.0);
        gui::end();
    }

    pub fn enter_safe_mode(&mut self) {
        self.safe_mode = true;
        self.show.console = true;
        self.show.project = true;
        self.show.inspector = true;
        self.pending_focus_window = "Console".into();
        log_warn!("Safe Mode: fix the script compilation errors; project code does not run until they compile");
    }

    pub fn exit_safe_mode(&mut self, why: &str) {
        if !self.safe_mode {
            return;
        }
        self.safe_mode = false;
        self.set_status(&format!("Left Safe Mode: {why}"), 0);
        log_info!("Left Safe Mode: {why}");
    }

    /// The start screen (no project open).
    pub fn draw_start_screen(&mut self) {
        self.draw_menu_bar();
        let vp = gui::main_viewport();
        gui::set_next_window_pos(vp.work_pos);
        gui::set_next_window_size(vp.work_size);
        gui::begin("##Start", gui::flags::NO_BRING_TO_FRONT_ON_FOCUS);
        self.toolkit_window("Start", |f, app| app.build_start_ui(f), None, 0.0, 0.0);
        gui::end();
        // "New Project"
        self.draw_dialogs();
        self.draw_menu_popups();
        host::draw_tooltip_layer();
    }

    pub fn draw_preferences(&mut self) {
        self.dock_window(
            "Preferences",
            Vec2::new(780.0, 520.0),
            |a| &mut a.show.prefs,
            |app| {
                app.toolkit_window("Preferences", |f, app| app.build_preferences_ui(f), None, 0.0, 0.0);
            },
        );
    }

    pub fn draw_project_settings(&mut self) {
        self.dock_window(
            "Project Settings",
            Vec2::new(860.0, 600.0),
            |a| &mut a.show.settings,
            |app| {
                app.toolkit_window("Project Settings", |f, app| app.build_project_settings_ui(f), None, 0.0, 0.0);
            },
        );
    }

    /// Opens a script (absolute path) in the IDE through the generated solution; `line` is 1-based, 0 = none.
    pub fn open_script(&mut self, absolute: &Path, line: i32) {
        self.open_in_ide(Some(absolute), line);
    }
    /// Opens only the solution.
    pub fn open_csharp_project(&mut self) {
        self.open_in_ide(None, 0);
        self.set_status("Opening the C# project...", 0);
    }

    /// File > Build And Run: builds at the next frame (see [`EditorApp::request_build`]).
    pub fn request_build_and_run(&mut self) {
        self.tools.build_pipeline.requested = Some(Box::new(|a: &mut EditorApp| a.build_and_run()));
    }

    pub fn build_and_run(&mut self) {
        let out = {
            let ps = self.engine.settings();
            let profile = ps.effective_build_profile(None).expect("default profile");
            ps.default_profile_output(&profile, &self.project_root)
        };
        let (ok, msg) = self.build_player(&out);
        if !ok && msg == panels::build_pipeline::BUILD_CANCELLED {
            self.set_status(&msg, 1);
        } else if ok {
            if !self.run_last_build() {
                self.set_status("Built for another platform: run the game there", 1);
            }
        } else {
            self.show.build = true;
            self.set_status("Build failed — see Build Profiles", 2);
        }
    }
}
