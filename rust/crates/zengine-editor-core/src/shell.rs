//! The editor shell on UI Toolkit (C++ `ShellUITK.cpp`): the title bar (main menus, project and scene, play
//! controls, selection history, undo history, search, layout), the Safe Mode bar, the Start screen and the Search
//! popup.
//!
//! On Windows the title bar is the window caption ([`crate::frame`]): its empty parts move the window and it ends
//! with the minimize / maximize / close buttons. Elsewhere the window manager keeps its frame, as in the C++ Linux
//! build.

use std::cell::Cell;
use std::rc::Rc;

use zengine_math::{Color, Vec2};
use zengine_ui::uitk::{Button, Element, EventType, Handle, Painter, PickingMode, Rect, StyleSheet, VisualElement};

use crate::app::{Dialog, EditorApp, MENU_BAR_HEIGHT, Tool};
use crate::form::Form;
use crate::frame;
use crate::gui;
use crate::icons;
use crate::menu;
use crate::platform;
use crate::progress;

const SHELL_USS: &str = r#"
.tb-root { background-color: var(--bg-app); }
.tb { flex-direction: row; align-items: center; flex-grow: 1; height: 100%; }
.tb-side { flex-grow: 1; flex-basis: 0; flex-shrink: 1; min-width: 0; flex-direction: row; align-items: center; height: 100%; overflow: hidden; }
.tb-side--right { justify-content: flex-end; }
.tb-center { flex-direction: row; align-items: center; flex-shrink: 0; margin: 0 10px; height: 100%; }
.tb-logo { width: 18px; height: 18px; margin: 0 6px 0 10px; flex-shrink: 0; }
.tb-burger { display: none; }
.tb--narrow .tb-burger { display: flex; }
.tb--narrow .tb-menus, .tb--narrow .tb-title { display: none; }
.tb--narrow .tb-side { flex-basis: auto; }
.tb-title { color: var(--text-dim); padding: 0 10px 0 8px; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; flex-shrink: 1; min-width: 0; }
.tb .unity-button {
    min-height: 0; height: 26px; margin: 0 1px; padding: 0 10px; border-width: 0; border-radius: var(--radius);
    background-color: rgba(0, 0, 0, 0); color: var(--text-label); flex-shrink: 0;
}
.tb .unity-button:hover { background-color: var(--bg-hover); color: var(--text-strong); }
.tb .unity-button:active { background-color: var(--bg-pressed); }
.tb .tb-icon { width: 30px; padding: 0; }
.tb .tb-nav { width: 28px; }
.tb .tb-nav:disabled { opacity: 0.35; }
.tb-group { flex-direction: row; align-items: center; flex-shrink: 0; height: 100%; }
.tb-sep { width: 1px; height: 40%; margin: 0 6px; background-color: var(--line); flex-shrink: 0; }
.tb-center > .tb-group {
    height: 28px; padding: 2px; background-color: var(--bg-header); border-width: 1px; border-color: var(--line); border-radius: var(--radius-panel);
}
.tb .tb-play { width: 36px; height: 22px; padding: 0; margin: 0 1px; border-radius: var(--radius); color: var(--text); }
.tb .tb-play--first { margin-left: 0; }
.tb .tb-play--last { margin-right: 0; }
.tb .tb-play--on, .tb .tb-play--on:hover { background-color: var(--accent); color: var(--on-accent); }
.tb .tb-pause--on, .tb .tb-pause--on:hover { background-color: var(--button-pressed); color: var(--text-strong); }
.tb .tb-drop { flex-direction: row; align-items: center; padding: 0 8px 0 10px; }
.tb-arrow { width: 12px; height: 12px; margin-left: 4px; }
.tb .tb-cap { width: 46px; height: 100%; margin: 0; padding: 0; border-radius: 0; background-color: rgba(0, 0, 0, 0); color: var(--text-label); }
.tb .tb-cap:hover { background-color: var(--bg-hover); color: var(--text-strong); }
.tb .tb-cap:active { background-color: var(--bg-pressed); }
.tb .tb-cap--close:hover { background-color: var(--danger); color: var(--on-accent); }
.tb .tb-cap--close:active { background-color: var(--danger-pressed); }
.tb .tb-more { width: 28px; padding: 0; }
.tb .mb { flex-direction: row; align-items: center; height: 100%; flex-shrink: 0; }
.tb .mb .mb-title { height: 26px; padding: 0 9px; margin: 0; border-radius: var(--radius); background-color: rgba(0, 0, 0, 0); color: var(--text); }
.tb .mb .mb-title:hover { background-color: var(--bg-hover); }
.tb .mb .mb-title--open { background-color: var(--bg-pressed); color: var(--text-strong); }
.tb .mb .mb-title:disabled { opacity: 0.45; }
.safe { flex-direction: row; align-items: center; flex-grow: 1; padding: 0 10px; background-color: var(--error-tint); }
.safe .unity-button { min-height: 22px; margin: 0 3px; flex-shrink: 0; }
.safe-title { -unity-font-style: bold; padding-right: 10px; color: var(--error); }
.start { align-items: center; padding-top: 72px; flex-grow: 1; background-color: var(--bg-app); }
.start-col { width: 680px; max-width: 95%; flex-grow: 1; }
.start-hero { flex-direction: row; align-items: center; margin-bottom: 28px; }
.start-logo { width: 64px; height: 64px; margin-right: 18px; flex-shrink: 0; }
.start-title { font-size: 30px; padding: 0; color: var(--text-strong); }
.start-sub { color: var(--text-muted); padding: 4px 0 0 0; }
.start-buttons { flex-direction: row; margin-bottom: 26px; }
.start-buttons .unity-button { width: 160px; min-height: 36px; margin: 0 10px 0 0; border-radius: var(--radius-panel); }
.start-buttons .start-primary { background-color: var(--accent); border-color: var(--accent); color: var(--on-accent); }
.start-buttons .start-primary:hover { background-color: var(--accent-hover); border-color: var(--accent-hover); }
.start-section { color: var(--text-muted); padding: 0 2px 8px 2px; font-size: 90%; }
.start-recent {
    height: 320px; flex-grow: 0; border-width: 1px; border-color: var(--line); background-color: var(--bg-panel); border-radius: var(--radius-large);
    padding: 4px;
}
.start-recent .unity-collection-view__item { border-radius: var(--radius); }
.start-row { flex-direction: column; justify-content: center; padding: 0 10px; flex-grow: 1; }
.start-row__name { padding: 0; color: var(--text-strong); }
.start-row__path { padding: 0; color: var(--text-muted); font-size: 90%; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
.start-status { color: var(--warn); padding: 8px 0; }
.search {
    padding: 4px; flex-grow: 1; background-color: var(--bg-popup); border-width: 1px; border-color: var(--line-strong); border-radius: var(--radius-large);
}
.search .unity-text-field { margin: 0; min-height: 22px; }
.search .ed-list { margin-top: 4px; background-color: rgba(0, 0, 0, 0); border-radius: var(--radius); }
.search .unity-collection-view__item { border-radius: var(--radius); }
.search-row { flex-direction: row; align-items: center; flex-grow: 1; }
.search-kind { width: 76px; flex-shrink: 0; padding: 0 4px; font-size: 90%; }
.search-kind--0 { color: var(--accent-strong); }
.search-kind--1 { color: var(--ok); }
.search-kind--2 { color: var(--warn); }
.search-kind--3 { color: var(--brand-violet); }
.search-label { padding: 0 6px 0 0; white-space: nowrap; flex-shrink: 0; }
.search-detail { color: var(--text-muted); flex-shrink: 1; flex-grow: 1; padding: 0; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
"#;

thread_local! {
    static SHELL_SHEET: Rc<StyleSheet> = StyleSheet::parse(SHELL_USS, "builtin:shell.uss");
}

/// The shell's style sheet on a form's root (dialogs and toolbars elsewhere use it too).
pub fn use_styles<C>(f: &mut Form<C>) {
    f.root().add_style_sheet(SHELL_SHEET.with(|s| s.clone()));
}

/// A toolbar button drawing a vector icon in the button's text colour.
pub fn icon_button<C: 'static>(
    f: &mut Form<C>,
    icon: impl Fn(&mut Painter, Rect, Color) + 'static,
    click: impl Fn(&mut C) + 'static,
    cls: &str,
) -> Handle<Button> {
    let b = f.btn("", click, cls);
    b.set_generate_visual_content(move |p: &mut Painter, r: Rect| icon(p, r, b.style().color));
    b
}

fn glyph(id: icons::Id) -> impl Fn(&mut Painter, Rect, Color) {
    move |p, r, c| icons::draw(p, Rect::new(r.w * 0.5 - 7.0, r.h * 0.5 - 7.0, 14.0, 14.0), id, c)
}

/// A small down arrow after a dropdown's text.
fn drop_arrow<C: 'static>(f: &mut Form<C>) {
    let a = f.add(VisualElement::new()).el();
    a.add_class("tb-arrow");
    a.set_picking_mode(PickingMode::Ignore);
    a.set_generate_visual_content(move |p: &mut Painter, r: Rect| {
        let (cx, cy) = (r.w * 0.5, r.h * 0.5 + 1.0);
        p.triangles(
            &[Vec2::new(cx - 3.5, cy - 2.0), Vec2::new(cx + 3.5, cy - 2.0), Vec2::new(cx, cy + 2.0)],
            &[0, 1, 2],
            a.style().color,
        );
    });
}

/// A button that opens a menu built by `build` under itself.
fn menu_button(f: &mut Form<EditorApp>, b: Handle<Button>, build: fn(&mut EditorApp)) {
    let q = f.queue();
    b.set_clicked(move || {
        q.push(move |a: &mut EditorApp| {
            let wb = b.world_bound();
            let at = a.to_screen(b.el(), Vec2::new(wb.x, wb.bottom() + 2.0));
            a.open_menu(build, Some(at));
        })
    });
}

impl EditorApp {
    // ------------------------------------------------------------------ title bar

    pub fn build_title_bar_ui(&mut self, f: &mut Form<EditorApp>) {
        use_styles(f);
        f.root().add_class("tb-root");
        f.on_sync(|a| {
            if !a.has_project {
                return;
            }
            a.refresh_custom_tools();
            // A component tool whose target left the selection falls back.
            if a.tool == Tool::Custom && !a.custom_tool_available(&a.custom_tool) {
                a.tool = a.previous_tool;
            }
        });
        f.begin_box("tb");

        // Left: main menus, project and scene.
        f.begin_box("tb-side");
        let logo = f.add(VisualElement::new()).el();
        logo.add_class("tb-logo");
        logo.set_picking_mode(PickingMode::Ignore);
        logo.set_generate_visual_content(progress::paint_logo);
        let burger = icon_button(f, glyph(icons::Id::Menu), |_| {}, "tb-icon tb-burger");
        burger.set_tooltip("Menu");
        menu_button(f, burger, |a| a.build_main_menus());
        let menus = f.begin_box("tb-menus");
        menus.set_style("flex-direction", "row");
        menus.set_style("align-items", "center");
        menus.set_style("flex-shrink", "0");
        menus.set_style("height", "100%");
        if self.has_project {
            self.build_menu_bar_ui(f);
        }
        f.end();
        let title = f.text("", "tb-title");
        let root = f.root();
        f.on_sync(move |a| {
            let w = root.layout().w;
            // Below this the menus and the right-hand tools collide.
            let narrow = a.has_project && w > 0.0 && w < 960.0;
            if root.has_class("tb--narrow") != narrow {
                root.enable_class("tb--narrow", narrow);
            }
        });
        let title_state = std::cell::RefCell::new((false, std::path::PathBuf::new(), String::new(), false, false));
        f.on_sync(move |a| {
            let dirty = a.engine.scene_dirty();
            let scene = a.scene();
            let scene_name = scene.name.as_str();
            let mut st = title_state.borrow_mut();
            if st.4
                && st.0 == a.has_project
                && st.3 == dirty
                && (!a.has_project || (st.1 == a.project_root && st.2 == scene_name))
            {
                return;
            }
            st.0 = a.has_project;
            if a.has_project {
                if st.1 != a.project_root {
                    st.1 = a.project_root.clone();
                }
                st.2.clear();
                st.2.push_str(scene_name);
            } else {
                st.1.clear();
                st.2.clear();
            }
            st.3 = dirty;
            st.4 = true;
            drop(scene);
            let t = if a.has_project {
                let project = a.project_root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                format!("{project}  \u{b7}  {}{}", st.2, if dirty { "*" } else { "" })
            } else {
                "ZEngine Editor".into()
            };
            if title.text() != t {
                title.set_text(&t);
            }
        });
        f.end();

        // Centre: play controls.
        let center = f.begin_box("tb-center");
        f.show_if(center, |a| a.has_project);
        f.begin_box("tb-group");
        let playing = Rc::new(Cell::new(false));
        let p2 = playing.clone();
        let play = icon_button(
            f,
            move |p, r, c| {
                let (cx, cy) = (r.w * 0.5, r.h * 0.5);
                if p2.get() {
                    p.fill_rect(Rect::new(cx - 5.0, cy - 5.0, 10.0, 10.0), c, None);
                } else {
                    p.triangles(
                        &[Vec2::new(cx - 4.0, cy - 6.0), Vec2::new(cx - 4.0, cy + 6.0), Vec2::new(cx + 6.0, cy)],
                        &[0, 1, 2],
                        c,
                    );
                }
            },
            |a| a.toggle_play(),
            "tb-play tb-play--first",
        );
        let pause = icon_button(
            f,
            |p, r, c| {
                let (cx, cy) = (r.w * 0.5, r.h * 0.5);
                p.fill_rect(Rect::new(cx - 5.0, cy - 5.0, 3.5, 10.0), c, None);
                p.fill_rect(Rect::new(cx + 1.5, cy - 5.0, 3.5, 10.0), c, None);
            },
            |a| a.toggle_pause(),
            "tb-play",
        );
        pause.set_tooltip("Pause (Ctrl+Shift+P)");
        let step = icon_button(
            f,
            |p, r, c| {
                let (cx, cy) = (r.w * 0.5, r.h * 0.5);
                p.triangles(
                    &[Vec2::new(cx - 5.0, cy - 5.0), Vec2::new(cx - 5.0, cy + 5.0), Vec2::new(cx + 2.0, cy)],
                    &[0, 1, 2],
                    c,
                );
                p.fill_rect(Rect::new(cx + 3.0, cy - 5.0, 2.5, 10.0), c, None);
            },
            |a| a.step_frame(),
            "tb-play tb-play--last",
        );
        step.set_tooltip("Step (Ctrl+Alt+P)");
        f.enable_if(play, |a| !a.safe_mode);
        f.enable_if(pause, |a| a.has_project && !a.editing());
        f.enable_if(step, |a| a.has_project && !a.editing());
        let shown = Cell::new(-1);
        f.on_sync(move |a| {
            let is_playing = a.has_project && !a.editing();
            let is_paused = a.has_project && a.engine.state() == zengine_engine::PlayState::Paused;
            play.enable_class("tb-play--on", is_playing);
            pause.enable_class("tb-pause--on", is_paused);
            // The glyph changes with the state only.
            if shown.get() == is_playing as i32 {
                return;
            }
            shown.set(is_playing as i32);
            playing.set(is_playing);
            play.set_tooltip(if is_playing { "Stop (Ctrl+P)" } else { "Play (Ctrl+P)" });
            play.mark_dirty_repaint();
        });
        f.end();
        f.end();

        // Right: selection history, undo history, search, layout, more.
        f.begin_box("tb-side tb-side--right");
        let tools = f.begin_box("tb-group");
        f.show_if(tools, |a| a.has_project);
        let back = icon_button(f, glyph(icons::Id::Back), |a| a.selection_step(true), "tb-icon tb-nav");
        back.set_tooltip("Previous selection");
        let forward = icon_button(f, glyph(icons::Id::Forward), |a| a.selection_step(false), "tb-icon tb-nav");
        forward.set_tooltip("Next selection");
        f.enable_if(back, |a| !a.selection_back.is_empty());
        f.enable_if(forward, |a| !a.selection_forward.is_empty());
        f.add(VisualElement::new()).add_class("tb-sep");
        let history = icon_button(f, glyph(icons::Id::History), |_| {}, "tb-icon");
        history.set_tooltip("Undo History");
        menu_button(f, history, |a| a.draw_undo_history_menu());
        let search = icon_button(f, glyph(icons::Id::Search), |a| a.open_search(), "tb-icon");
        search.set_tooltip("Search (Ctrl+K)");
        f.add(VisualElement::new()).add_class("tb-sep");
        let layout = f.btn_plain("", "tb-drop");
        layout.set_tooltip("Layout");
        f.push(layout.el());
        f.text("Layout", "").set_picking_mode(PickingMode::Ignore);
        drop_arrow(f);
        f.end();
        menu_button(f, layout, |a| a.draw_layout_menu(false));
        f.add(VisualElement::new()).add_class("tb-sep");
        let more = icon_button(
            f,
            |p, r, c| {
                let (cx, cy) = (r.w * 0.5, r.h * 0.5);
                for i in -1..=1 {
                    p.fill_rect(Rect::new(cx - 1.2, cy - 1.2 + i as f32 * 5.0, 2.4, 2.4), c, Some(&[1.2; 4]));
                }
            },
            |_| {},
            "tb-more",
        );
        more.set_tooltip("More");
        menu_button(f, more, |a| {
            if menu::menu_item("Project Settings...", None, false, true) {
                a.show.settings = true;
            }
            if menu::menu_item("Preferences...", None, false, true) {
                a.show.prefs = true;
            }
            if menu::menu_item("Shortcuts...", None, false, true) {
                a.show.shortcuts = true;
            }
            menu::separator();
            if menu::menu_item("Background Tasks", None, false, true) {
                a.show.tasks = true;
            }
        });
        f.end();

        // Window buttons (the caption is ours, see crate::frame).
        if frame::draws_window_buttons() {
            icon_button(
                f,
                |p, r, c| {
                    let (cx, cy) = ((r.w * 0.5).floor(), (r.h * 0.5).floor() + 0.5);
                    icons::line(p, Vec2::new(cx - 5.0, cy), Vec2::new(cx + 5.0, cy), c, 1.0);
                },
                |_| frame::command(frame::Command::Minimize),
                "tb-cap",
            )
            .set_tooltip("Minimize");
            let max = icon_button(
                f,
                |p, r, c| {
                    let (cx, cy) = ((r.w * 0.5).floor() + 0.5, (r.h * 0.5).floor() + 0.5);
                    let line = |p: &mut Painter, a: (f32, f32), b: (f32, f32)| {
                        icons::line(p, Vec2::new(cx + a.0, cy + a.1), Vec2::new(cx + b.0, cy + b.1), c, 1.0)
                    };
                    let square = |p: &mut Painter, x: f32, y: f32, s: f32| {
                        line(p, (x, y), (x + s, y));
                        line(p, (x + s, y), (x + s, y + s));
                        line(p, (x + s, y + s), (x, y + s));
                        line(p, (x, y + s), (x, y));
                    };
                    if frame::is_maximized() {
                        square(p, -5.0, -3.0, 8.0);
                        line(p, (-3.0, -3.0), (-3.0, -5.0));
                        line(p, (-3.0, -5.0), (5.0, -5.0));
                        line(p, (5.0, -5.0), (5.0, 3.0));
                        line(p, (5.0, 3.0), (3.0, 3.0));
                    } else {
                        square(p, -5.0, -5.0, 10.0);
                    }
                },
                |_| frame::command(frame::Command::ToggleMaximize),
                "tb-cap",
            );
            let shown = Cell::new(None);
            f.on_sync(move |_| {
                let z = frame::is_maximized();
                if shown.get() == Some(z) {
                    return;
                }
                shown.set(Some(z));
                max.set_tooltip(if z { "Restore Down" } else { "Maximize" });
                max.mark_dirty_repaint();
            });
            icon_button(
                f,
                |p, r, c| {
                    let (cx, cy) = ((r.w * 0.5).floor() + 0.5, (r.h * 0.5).floor() + 0.5);
                    icons::line(p, Vec2::new(cx - 5.0, cy - 5.0), Vec2::new(cx + 5.0, cy + 5.0), c, 1.1);
                    icons::line(p, Vec2::new(cx + 5.0, cy - 5.0), Vec2::new(cx - 5.0, cy + 5.0), c, 1.1);
                },
                |_| frame::command(frame::Command::Close),
                "tb-cap tb-cap--close",
            )
            .set_tooltip("Close");
        }
        f.end();
        f.end();
    }

    /// Publishes the title bar to the window frame's hit test (C++ `TitleBarHitTest`): buttons and open menus keep
    /// the mouse, everything else moves the window.
    pub fn publish_title_bar_hit_test(&self) {
        thread_local! {
            static LAST_KEY: Cell<(u32, u32, u32, u32, u32, i32, u64, usize)> = const { Cell::new((0, 0, 0, 0, 0, -1, 0, usize::MAX)) };
        }
        let Some(host) = self.toolkit_host("Title Bar") else { return };
        let panel = host.panel();
        let (origin, scale, ratio) = (host.origin(), panel.scale.get(), gui::pixel_ratio());
        let key = (
            origin.x.to_bits(),
            origin.y.to_bits(),
            scale.to_bits(),
            ratio.x.to_bits(),
            ratio.y.to_bits(),
            panel.layout_passes(),
            panel.structure_version(),
            panel.overlay().child_count(),
        );
        if LAST_KEY.with(|k| k.get() == key) {
            return;
        }
        LAST_KEY.with(|k| k.set(key));
        let mut rects = Vec::new();
        let mut stack = vec![host.root()];
        while let Some(e) = stack.pop() {
            if e.is::<Button>() || e.has_class("unity-menu-layer") {
                let b = e.world_bound();
                rects.push(frame::PixelRect {
                    x: (origin.x + b.x * scale) * ratio.x,
                    y: (origin.y + b.y * scale) * ratio.y,
                    w: b.w * scale * ratio.x,
                    h: b.h * scale * ratio.y,
                });
                continue;
            }
            stack.extend(e.children());
        }
        frame::set_title_bar(MENU_BAR_HEIGHT * ratio.y, rects);
    }

    // ------------------------------------------------------------------ Safe Mode bar

    pub fn build_safe_mode_ui(&mut self, f: &mut Form<EditorApp>) {
        use_styles(f);
        f.root().add_class("tb-root");
        f.begin_box("safe");
        f.text("SAFE MODE", "safe-title");
        f.text("Fix the script compilation errors (see Console). Project code does not run.", "ed-cell ed-cell--grow");
        f.btn("Open C# Project", |a| a.open_csharp_project(), "");
        let recompile = f.btn(
            "Recompile",
            |a| {
                a.engine.begin_rebuild_scripts_async();
            },
            "",
        );
        f.enable_if(recompile, |a| !a.engine.script_rebuild_running());
        f.on_sync(move |a| {
            let t = if a.engine.script_rebuild_running() { "Compiling..." } else { "Recompile" };
            if recompile.text() != t {
                recompile.set_text(t);
            }
        });
        f.btn("Exit Safe Mode", |a| a.exit_safe_mode("closed by the user"), "");
        f.end();
    }

    // ------------------------------------------------------------------ Start screen

    pub fn build_start_ui(&mut self, f: &mut Form<EditorApp>) {
        use_styles(f);
        f.begin_box("start");
        f.begin_box("start-col");
        f.begin_box("start-hero");
        let logo = f.add(VisualElement::new()).el();
        logo.add_class("start-logo");
        logo.set_generate_visual_content(progress::paint_logo);
        f.begin_box("");
        f.text("ZEngine Editor", "start-title");
        f.text("Rust engine core  \u{2022}  .NET 11 / C# 15 scripting on CoreCLR", "start-sub");
        f.end();
        f.end();
        f.begin_box("start-buttons");
        f.btn("New Project", |a| a.open_new_project_dialog(), "start-primary");
        f.btn("Open Project...", |a| a.open_project_dialog(), "");
        f.end();
        f.text("RECENT PROJECTS", "start-section");
        let recent = f.list(
            |a| a.recent_projects.len() as i32,
            || {
                let row = VisualElement::new();
                row.add_class("start-row");
                row.add(zengine_ui::uitk::Label::new("")).add_class("start-row__name");
                row.add(zengine_ui::uitk::Label::new("")).add_class("start-row__path");
                row.upcast()
            },
            |a, row: Element, i| {
                if let Some(p) = a.recent_projects.get(i as usize) {
                    row.child_at(0)
                        .set_text(&p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default());
                    row.child_at(1).set_text(&p.to_string_lossy());
                }
            },
            "start-recent",
        );
        recent.set_fixed_item_height(40.0);
        let q = f.queue();
        recent.set_on_items_chosen(move |sel: &[i32]| {
            if let Some(&i) = sel.first() {
                q.push(move |a: &mut EditorApp| {
                    if let Some(p) = a.recent_projects.get(i as usize).cloned() {
                        a.relaunch_with_project(&p);
                    }
                });
            }
        });
        let none = f.note("No recent projects yet.");
        f.show_if(none, |a| a.recent_projects.is_empty());
        let status = f.dyn_text(|a| a.status.clone(), "start-status");
        f.show_if(status, |a| gui::get_time() < a.status_until);
        f.end();
        f.end();
    }

    // ------------------------------------------------------------------ Search

    /// The Search popup (Ctrl+K): a text box and the ranked hits.
    pub fn draw_search_uitk(&mut self) {
        let vp = gui::main_viewport();
        self.search.hits = self.search_hits();
        let n = self.search.hits.len();
        let list_h = if n == 0 {
            if self.search.text.is_empty() { 0.0 } else { 24.0 }
        } else {
            (n as f32 * 20.0 + 8.0).min(vp.work_size.y * 0.55)
        };
        let list_h = if list_h > 0.0 { list_h + 3.0 } else { 0.0 };
        // In the tab bar of the Scene / Game views (right of their tabs), else centred under the title bar.
        let bar = crate::dock::with_dock(|d| d.tab_bar_rect("Scene").or_else(|| d.tab_bar_rect("Game")))
            .filter(|(_, size)| size.x >= 360.0);
        let (at, w) = match bar {
            Some((p, size)) => {
                let w = 560.0f32.min(size.x - 180.0);
                (Vec2::new(p.x + size.x - w - 2.0, p.y), w)
            }
            None => {
                let w = 640.0f32.min(vp.work_size.x - 40.0);
                (Vec2::new(vp.work_pos.x + (vp.work_size.x - w) * 0.5, vp.work_pos.y + 2.0), w)
            }
        };
        gui::set_next_window_pos(at);
        gui::set_next_window_size(Vec2::new(w, 24.0 + list_h));
        gui::set_next_window_focus();
        gui::begin("##search", gui::flags::TOPMOST);
        let appearing = !self.search.shown;
        self.search.shown = true;

        // Keyboard: arrows move the selection, Enter opens it, Escape closes.
        let mut activate: Option<usize> = None;
        if n > 0 {
            if gui::is_key_pressed(gui::key::DOWN, true) {
                self.search.selected = (self.search.selected + 1).min(n as i32 - 1);
            }
            if gui::is_key_pressed(gui::key::UP, true) {
                self.search.selected = (self.search.selected - 1).max(0);
            }
        }
        self.search.selected = self.search.selected.clamp(0, (n as i32 - 1).max(0));
        if gui::is_key_pressed(gui::key::ENTER, false) {
            activate = Some(self.search.selected as usize);
        }
        if gui::is_key_pressed(gui::key::ESCAPE, false) {
            self.show.search = false;
        }
        self.toolkit_window(
            "Search",
            |f, _| {
                use_styles(f);
                f.begin_box("search");
                let bx = f.text_at_with("", |a| &mut a.search.text, false, |a| a.search.selected = 0);
                bx.set_name("box");
                bx.input().set_placeholder(
                    "Search everything   (> commands, h: scene, p: assets, s: settings, t:Type, tag:Name)",
                );
                f.on_sync(move |a| {
                    if std::mem::take(&mut a.search.focus) {
                        bx.input().focus();
                    }
                });
                let list = f.list(
                    |a| a.search.hits.len() as i32,
                    || {
                        let row = VisualElement::new();
                        row.add_class("search-row");
                        row.add(zengine_ui::uitk::Label::new("")).add_class("search-kind");
                        row.add(zengine_ui::uitk::Label::new("")).add_class("search-label");
                        row.add(zengine_ui::uitk::Label::new("")).add_class("search-detail");
                        row.upcast()
                    },
                    |a, row: Element, i| {
                        let Some(hit) = a.search.hits.get(i as usize) else { return };
                        const KINDS: [&str; 4] = ["Command", "Scene", "Asset", "Settings"];
                        let kind = row.child_at(0);
                        kind.set_text(KINDS.get(hit.kind as usize).copied().unwrap_or(""));
                        for k in 0..4 {
                            kind.enable_class(&format!("search-kind--{k}"), k == hit.kind);
                        }
                        row.child_at(1).set_text(&hit.label);
                        row.child_at(2).set_text(&hit.detail);
                    },
                    "ed-list",
                );
                list.set_name("hits");
                f.on_sync(move |a| {
                    let s = a.search.selected;
                    if list.selected_index() != s && s < list.item_count() {
                        list.set_selection(&[s], false);
                        list.scroll_to_item(s);
                    }
                });
                let q = f.queue();
                list.set_on_selection_changed(move |sel: &[i32]| {
                    if let Some(&i) = sel.first() {
                        q.push(move |a: &mut EditorApp| a.search.selected = i);
                    }
                });
                list.register_callback(
                    EventType::Click,
                    f.callback(move |a, _| {
                        let i = list.selected_index();
                        if i >= 0 && (i as usize) < a.search.hits.len() {
                            a.search.activate = i;
                        }
                    }),
                );
                let none = f.note("No results");
                f.show_if(none, |a| a.search.hits.is_empty() && !a.search.text.is_empty());
                f.end();
            },
            Some(SHELL_USS),
            0.0,
            0.0,
        );
        if self.search.activate >= 0 {
            activate = Some(self.search.activate as usize);
            self.search.activate = -1;
        }
        if !appearing && !gui::is_window_hovered() && gui::is_mouse_clicked(0) {
            self.show.search = false;
        }
        if !self.show.search {
            self.search.shown = false;
        }
        gui::end();
        if let Some(i) = activate
            && let Some(hit) = self.search.hits.get(i).cloned()
        {
            self.activate_search_hit(&hit);
        }
    }

    /// The New Project dialog's action: creates the project and opens it in a new editor process.
    pub fn create_project_from_dialog(&mut self) {
        let dir = std::path::PathBuf::from(&self.path_buf).join(&self.name_buf);
        if zengine_engine::is_project_directory(&dir) {
            self.set_status(&format!("'{}' already contains a project", dir.display()), 2);
            return;
        }
        if !zengine_engine::create_project_on_disk(&dir, &self.name_buf) {
            self.set_status("Failed to create the project", 2);
            return;
        }
        self.dialog = Dialog::None;
        self.relaunch_with_project(&dir);
        let _ = platform::user_data_dir();
    }
}
