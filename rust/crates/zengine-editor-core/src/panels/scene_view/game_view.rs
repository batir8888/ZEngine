//! Game view panel, resolution presets, scale, and settings persistence.

use super::*;

// ------------------------------------------------------------------ Game view

impl EditorApp {
    pub(super) fn game_view_file(&self) -> std::path::PathBuf {
        self.project_root.join("Library").join("GameView.json")
    }

    /// The built-in Game view sizes, then the custom ones and the view settings of `Library/GameView.json`.
    pub fn load_game_view_settings(&mut self) {
        let size = |name: &str, w, h, aspect| GameViewSize { name: name.into(), w, h, aspect };
        let sv = &mut self.views.scene_view;
        sv.game_sizes = vec![
            size("Free Aspect", 0, 0, 0.0),
            size("16:9", 0, 0, 16.0 / 9.0),
            size("16:10", 0, 0, 16.0 / 10.0),
            size("4:3", 0, 0, 4.0 / 3.0),
            size("5:4", 0, 0, 5.0 / 4.0),
            size("1:1", 0, 0, 1.0),
            size("21:9", 0, 0, 21.0 / 9.0),
            size("Full HD (1920x1080)", 1920, 1080, 0.0),
            size("HD (1280x720)", 1280, 720, 0.0),
            size("QHD (2560x1440)", 2560, 1440, 0.0),
            size("Portrait (1080x1920)", 1080, 1920, 0.0),
        ];
        sv.builtin_game_sizes = sv.game_sizes.len() as i32;
        let Ok(text) = zengine_core::files::read_text_file(self.game_view_file()) else { return };
        let Ok(j) = serde_json::from_str::<Json>(&text) else { return };
        if !j.is_object() {
            return;
        }
        let sv = &mut self.views.scene_view;
        if let Some(a) = j.get("custom").and_then(|c| c.as_array()) {
            for c in a.iter().filter(|c| c.is_object()) {
                let int = |k: &str| c.get(k).and_then(|v| v.as_i64()).unwrap_or(0) as i32;
                let name = c.get("name").and_then(|v| v.as_str()).unwrap_or("Custom");
                sv.game_sizes.push(size(name, int("w"), int("h"), 0.0));
            }
        }
        let boolean = |k: &str, d: bool| j.get(k).and_then(|v| v.as_bool()).unwrap_or(d);
        sv.game_size_index =
            (j.get("size").and_then(|v| v.as_i64()).unwrap_or(0) as i32).clamp(0, sv.game_sizes.len() as i32 - 1);
        sv.game_scale = (j.get("scale").and_then(|v| v.as_f64()).unwrap_or(0.0) as f32).clamp(0.0, 100.0);
        sv.show_stats = boolean("stats", sv.show_stats);
        sv.game_gizmos = boolean("gizmos", false);
        sv.game_render = boolean("render", true);
        sv.game_display = (j.get("display").and_then(|v| v.as_i64()).unwrap_or(0) as i32).clamp(0, 7);
        self.maximize_on_play = boolean("maximizeOnPlay", false);
        self.views.scene_view.mute_audio = boolean("muteAudio", false);
    }

    /// The Game view settings as `Library/GameView.json` holds them (C++ key order; "display" only when it is not
    /// Display 1).
    pub fn game_view_settings_json(&self) -> Json {
        let sv = &self.views.scene_view;
        let custom: Vec<Json> = sv
            .game_sizes
            .iter()
            .skip(sv.builtin_game_sizes.max(0) as usize)
            .map(|s| serde_json::json!({"name": s.name, "w": s.w, "h": s.h}))
            .collect();
        let mut j = serde_json::json!({
            "size": sv.game_size_index,
            "scale": sv.game_scale as f64,
            "stats": sv.show_stats,
            "gizmos": sv.game_gizmos,
            "render": sv.game_render,
            "maximizeOnPlay": self.maximize_on_play,
            "muteAudio": sv.mute_audio,
            "custom": custom,
        });
        if sv.game_display != 0 {
            j["display"] = sv.game_display.into();
        }
        j
    }

    /// The Game view's scale: the chosen one within the slider's range, else the one that fits the window.
    pub fn game_view_scale(&self) -> f32 {
        let sv = &self.views.scene_view;
        if sv.game_scale > 0.0 { sv.game_scale.clamp(sv.game_fit_scale, sv.game_max_scale) } else { sv.game_fit_scale }
    }

    pub fn save_game_view_settings(&mut self) {
        if self.ephemeral || !self.has_project {
            return;
        }
        let j = self.game_view_settings_json();
        let _ = zengine_core::files::write_text_file(self.game_view_file(), &crate::json_dump(&j, 2));
    }

    pub fn draw_game_view(&mut self) {
        let maximized = self.game_maximized();
        let open = if maximized {
            // Covers the whole dock area while playing; the docked windows keep their places.
            let vp = gui::main_viewport();
            gui::set_next_window_pos(vp.work_pos);
            gui::set_next_window_size(vp.work_size);
            let open = gui::begin("##GameMax", gui::flags::NO_BRING_TO_FRONT_ON_FOCUS);
            if let Some(w) = gui::current_window() {
                gui::bring_window_to_display_front(w);
            }
            self.toolkit_window(
                "Game Maximized Title",
                |f, _| {
                    f.root().set_inline_style(
                        "background-color: var(--bg-chrome); flex-direction: row; align-items: flex-end; padding-left: 2px",
                    );
                    let tab = f.text("Game (Maximized)", "");
                    // As a focused dock tab (dock.rs).
                    tab.set_inline_style(
                        "height: 24px; padding: 0 12px; background-color: var(--bg-panel); border-radius: var(--radius-tab) var(--radius-tab) 0 0; \
                         border-top-width: 2px; border-color: var(--accent); color: var(--text-strong); \
                         -unity-text-align: middle-left",
                    );
                },
                None,
                26.0,
                0.0,
            );
            open
        } else {
            let mut o = self.show.game;
            let shown = crate::dock::dock_begin("Game", Some(&mut o), 0);
            self.show.game = o;
            shown
        };
        if !open {
            gui::end();
            self.game_hovered = false;
            self.game_focused = false;
            return;
        }
        if self.views.scene_view.game_sizes.is_empty() {
            self.load_game_view_settings();
        }
        self.game_shown = true; // its tab is in front (the target is rendered even when too small to show)

        // ---- toolbar (UI Toolkit)
        let clamp_index = |a: &mut EditorApp| {
            let n = a.views.scene_view.game_sizes.len() as i32;
            a.views.scene_view.game_size_index = a.views.scene_view.game_size_index.clamp(0, (n - 1).max(0));
        };
        clamp_index(self);
        let toolbar_h = if self.views.views_uitk.game_custom_row { 44.0 } else { 22.0 };
        self.toolkit_window("Game Toolbar", |f, app| app.build_game_toolbar_ui(f), None, toolbar_h, 0.0);
        clamp_index(self);
        let size = self.views.scene_view.game_sizes[self.views.scene_view.game_size_index as usize].clone();
        self.engine.audio().borrow_mut().set_muted(self.views.scene_view.mute_audio);
        self.workspace.editor_scripting.game_gizmos = self.views.scene_view.game_gizmos; // script gizmos are collected for it too

        // ---- size of the render target and of its display
        let avail = gui::content_region_avail();
        if avail.x < 8.0 || avail.y < 8.0 {
            gui::end();
            return;
        }
        let (mut rw, mut rh) = (avail.x, avail.y);
        if size.w > 0 && size.h > 0 {
            rw = size.w as f32;
            rh = size.h as f32;
        } else if size.aspect > 0.0 {
            if rw / rh > size.aspect {
                rw = rh * size.aspect;
            } else {
                rh = rw / size.aspect;
            }
        }
        // As in Unity: the smallest scale shows the whole picture (it fills the window's height or width), larger
        // ones magnify it around the centre of the view.
        let mut fit = (avail.x / rw).min(avail.y / rh);
        if size.w == 0 {
            fit = fit.min(1.0);
        }
        let max_scale = fit.max(1.0) * 5.0;
        self.views.scene_view.game_fit_scale = fit;
        self.views.scene_view.game_max_scale = max_scale;
        let mut scale = self.game_view_scale();
        // Aspect / free sizes render at the fitted size (sharp, at device resolution) and zooming magnifies those
        // pixels; fixed resolutions render at their own size.
        if size.w == 0 {
            let ratio = gui::pixel_ratio();
            rw *= ratio.x;
            rh *= ratio.y;
            scale /= ratio.x;
        }
        let (iw, ih) = ((rw as i32).max(1), (rh as i32).max(1));
        if let Some(r) = self.renderer.as_ref() {
            match self.views.scene_view.game_rt.as_mut() {
                Some(rt) => r.resize_render_target(rt, iw as u32, ih as u32),
                None => self.views.scene_view.game_rt = Some(r.create_render_target(iw as u32, ih as u32)),
            }
        }
        self.views.scene_view.game_size = Vec2::new(iw as f32, ih as f32);
        let (dw, dh) = (iw as f32 * scale, ih as f32 * scale);

        // The picture is centred in the view; when it is larger, only its middle part is visible.
        let start = gui::cursor_screen_pos();
        let img_min = Vec2::new(start.x + (avail.x - dw) * 0.5, start.y + (avail.y - dh) * 0.5);
        let vis_min = Vec2::new(img_min.x.max(start.x), img_min.y.max(start.y));
        let vis_max = Vec2::new((img_min.x + dw).min(start.x + avail.x), (img_min.y + dh).min(start.y + avail.y));
        let (vw, vh) = (vis_max.x - vis_min.x, vis_max.y - vis_min.y);
        let uv0 = Vec2::new((vis_min.x - img_min.x) / dw, (vis_min.y - img_min.y) / dh);
        let uv1 = Vec2::new((vis_max.x - img_min.x) / dw, (vis_max.y - img_min.y) / dh);
        gui::set_cursor_screen_pos(vis_min);
        // The view is a canvas (the rendered image and its labels); UI editing draws over it afterwards.
        let mut view = std::mem::take(&mut self.views.scene_view.game_canvas);
        view.draw("##gameview", Vec2::new(vw, vh), |dl| {
            self.game_hovered = dl.hovered;
            let (img_min, img_max, dw, dh) = (vis_min, vis_max, vw, vh);
            let state = self.engine.state();
            if self.views.scene_view.game_render {
                if let Some(rt) = &self.views.scene_view.game_rt {
                    dl.add_view_image(&rt.unorm_view, img_min, img_max, uv0, uv1, gui::WHITE);
                }
            } else {
                dl.add_rect_filled(img_min, img_max, gui::rgba(24, 25, 29, 255), 0.0);
                let msg = "Rendering disabled";
                let ts = dl.calc_text_size(msg);
                dl.add_text(
                    Vec2::new(img_min.x + (dw - ts.x) * 0.5, img_min.y + dh * 0.5),
                    gui::rgba(170, 170, 180, 255),
                    msg,
                );
            }
            if state != PlayState::Edit {
                let c = if state == PlayState::Paused {
                    gui::rgba(230, 160, 40, 255)
                } else {
                    gui::rgba(60, 130, 230, 255)
                };
                dl.add_rect(img_min, img_max, c, 0.0, 2.0);
            }
            let display = self.views.scene_view.game_display;
            if self.views.scene_view.game_render && !zengine_engine::display_has_camera(&self.scene(), display) {
                let msg = format!("Display {} No cameras rendering", display + 1);
                let msg = msg.as_str();
                let ts = dl.calc_text_size(msg);
                dl.add_text(
                    Vec2::new(img_min.x + (dw - ts.x) * 0.5, img_min.y + dh * 0.5),
                    gui::rgba(240, 200, 120, 255),
                    msg,
                );
            }
        });
        self.views.scene_view.game_canvas = view;
        self.game_focused = gui::is_window_focused();

        // Input mapping for scripts (pixels of the render target).
        let ratio = gui::pixel_ratio(); // window client pixels per UI unit
        self.engine.input_origin.set(Vec2::new(img_min.x * ratio.x, img_min.y * ratio.y));
        self.engine.input_scale.set(scale * ratio.x);
        self.engine.screen_width.set(iw);
        self.engine.screen_height.set(ih);

        self.update_ui_editing(img_min, iw, ih, scale);

        if self.views.scene_view.show_stats {
            // Statistics panel (top-right of the view), above the Game window.
            let (wp, ws) = (gui::window_pos(), gui::window_size());
            self.views.scene_view.game_stats_screen = (iw, ih);
            self.views.scene_view.game_stats_scale = scale;
            gui::set_next_window_pos(Vec2::new(wp.x + ws.x - 10.0 - 220.0, wp.y + 66.0));
            gui::set_next_window_size(Vec2::new(220.0, 162.0));
            gui::begin("##gamestats", gui::flags::NO_FOCUS_ON_APPEARING);
            if let Some(w) = gui::current_window() {
                gui::bring_window_to_display_front(w);
            }
            self.toolkit_window("Game Statistics", |f, app| app.build_game_stats_ui(f), None, 0.0, 0.0);
            gui::end();
        }
        gui::end();
    }
}
