//! Status bar and background tasks (C++ `Tasks.cpp` and the status bar of `DialogsUITK.cpp`, FR-UI-11): the last
//! console message, the console counts, running tasks (background script compilation and ZEngineEditor.Progress
//! tasks from scripts) with progress.

use std::cell::Cell;
use std::rc::Rc;

use zengine_core::{Json, log};
use zengine_math::{Color, Vec2};
use zengine_ui::uitk::{EventType, Painter, PickingMode, Rect};

use crate::app::{BackgroundTask, EditorApp, STATUS_BAR_HEIGHT};
use crate::form::Form;
use crate::gui;
use crate::icons;

const STATUS_USS: &str = r#"
.sb { flex-direction: row; align-items: center; flex-grow: 1; background-color: var(--bg-app); padding: 0 4px; }
.sb-log { flex-grow: 1; flex-shrink: 1; padding: 0 4px; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; color: var(--text-label); border-radius: var(--radius); }
.sb-log:hover { background-color: var(--bg-hover); }
.sb-log--icon { padding-left: 21px; }
.sb-log--warn { color: var(--warn); }
.sb-log--error { color: var(--error); }
.sb-btn { flex-direction: row; align-items: center; min-height: 0; height: 18px; margin: 0 2px; padding: 0 8px; border-width: 0; border-radius: var(--radius); background-color: rgba(0, 0, 0, 0); color: var(--text-label); flex-shrink: 0; }
.sb-btn:hover { background-color: var(--bg-hover); color: var(--text-strong); }
.sb-btn--on { background-color: var(--bg-pressed); color: var(--text-strong); }
.sb-btn--icon { padding-left: 25px; }
.sb-count { padding: 0 0 0 17px; margin-left: 6px; }
.sb-sep { width: 1px; height: 12px; margin: 0 6px 0 4px; background-color: var(--line); flex-shrink: 0; }
.sb-task { flex-direction: row; align-items: center; flex-shrink: 0; padding: 0 6px; border-radius: var(--radius); }
.sb-task:hover { background-color: var(--bg-hover); }
.sb-task__icon { width: 14px; height: 14px; margin-right: 6px; }
.sb-task__name { width: 160px; padding: 0; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
.sb-sel { flex-shrink: 0; max-width: 320px; padding: 0 6px; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; color: var(--text-muted); }
.sb-max { background-color: var(--accent-tint); color: var(--accent-strong); }
.sb-max:hover { background-color: var(--selection); color: var(--text-strong); }
"#;

impl EditorApp {
    /// The running background tasks: script compilation and the Progress tasks of scripts.
    pub fn update_background_tasks(&mut self) {
        let e = self.engine.clone();
        self.poll_lighting_bake();
        self.tasks.clear();
        if let Some(job) = self.views.lighting_window.job.as_ref().filter(|j| j.is_running()) {
            let (pass, passes) = job.passes();
            self.tasks.push(BackgroundTask {
                id: -2,
                name: "Generating lighting".into(),
                description: format!("Light probes, pass {} of {passes}", (pass + 1).min(passes)),
                progress: job.progress(),
                ..Default::default()
            });
        }
        if e.script_rebuild_running() {
            self.tasks.push(BackgroundTask {
                id: -1,
                name: "Compiling scripts".into(),
                description: "C# (Roslyn), background".into(),
                progress: -1.0,
                elapsed: e.script_rebuild_seconds(),
                ..Default::default()
            });
        }
        let poll_progress = match self.workspace.editor_scripting.script_progress_active {
            Some(false) => false,
            Some(true) => true,
            None => {
                !self.headless_daemon()
                    || self.last_script_progress_active
                    || gui::get_time() - self.last_progress_poll >= 0.25
            }
        };
        if poll_progress && e.scripts().ready() {
            self.last_progress_poll = gui::get_time();
            if let Json::Array(list) = e.scripts().call(&serde_json::json!({"cmd": "progressList"})) {
                self.last_script_progress_active = !list.is_empty();
                for j in list {
                    let s = |k: &str| j.get(k).and_then(|v| v.as_str()).unwrap_or("").to_string();
                    self.tasks.push(BackgroundTask {
                        id: j.get("id").and_then(|v| v.as_i64()).unwrap_or(0) as i32,
                        name: s("name"),
                        description: s("description"),
                        progress: j.get("progress").and_then(|v| v.as_f64()).unwrap_or(0.0) as f32,
                        status: j.get("status").and_then(|v| v.as_i64()).unwrap_or(0) as i32,
                        elapsed: j.get("elapsed").and_then(|v| v.as_f64()).unwrap_or(0.0),
                        cancellable: j.get("cancellable").and_then(|v| v.as_bool()).unwrap_or(false),
                    });
                }
            }
        } else if self.workspace.editor_scripting.script_progress_active == Some(false) {
            self.last_script_progress_active = false;
        }
    }

    /// The last console message shown in the status bar (first line) and the console counts.
    pub fn update_last_log(&mut self) {
        let v = log::version();
        if v == self.status_log_version {
            return;
        }
        self.status_log_version = v;
        let counts = log::count_by_level();
        self.log_warnings = counts.warnings as i32;
        self.log_errors = counts.errors as i32;
        match log::last() {
            Some(last) => {
                self.last_log = last.message.lines().next().unwrap_or("").to_string();
                self.last_log_level = last.level as i32;
            }
            None => self.last_log.clear(),
        }
    }

    /// A UI Toolkit strip along the bottom of the main window (the work area ends above it).
    pub fn draw_status_bar(&mut self) {
        let vp = gui::main_viewport();
        self.update_last_log();
        gui::set_next_window_pos(Vec2::new(vp.pos.x, vp.pos.y + vp.size.y - STATUS_BAR_HEIGHT));
        gui::set_next_window_size(Vec2::new(vp.size.x, STATUS_BAR_HEIGHT));
        gui::begin("##StatusBar", gui::flags::NO_BRING_TO_FRONT_ON_FOCUS);
        self.toolkit_window("Status Bar", |f, app| app.build_status_bar_ui(f), Some(STATUS_USS), 0.0, 0.0);
        gui::end();
    }

    pub fn draw_background_tasks(&mut self) {
        self.dock_window(
            "Background Tasks",
            Vec2::new(520.0, 260.0),
            |a| &mut a.show.tasks,
            |app| {
                app.toolkit_window("Background Tasks", |f, app| app.build_background_tasks_ui(f), None, 0.0, 0.0);
            },
        );
    }

    pub fn build_status_bar_ui(&mut self, f: &mut Form<EditorApp>) {
        f.begin_box("sb");
        // Content Drawer button.
        let drawer = f.btn("", |a| a.toggle_content_drawer(), "sb-btn sb-btn--icon");
        drawer.set_tooltip("Content Drawer (Ctrl+Space)");
        f.push(drawer.el());
        f.text("Content Drawer", "").set_picking_mode(PickingMode::Ignore);
        f.end();
        drawer.set_generate_visual_content(|p: &mut Painter, r: Rect| {
            icons::draw(
                p,
                Rect::new(6.0, (r.h - 14.0) * 0.5, 14.0, 14.0),
                icons::Id::Folder,
                Color::rgba(0.84, 0.68, 0.36, 1.0),
            )
        });
        self.workspace.dialogs_uitk.drawer_button = Some(drawer.el());
        f.on_sync(move |a| drawer.enable_class("sb-btn--on", a.content_drawer_open()));
        // Console button with the warning and error counts.
        let console = f.btn(
            "",
            |a| {
                a.show.console = true;
                a.pending_focus_window = "Console".into();
            },
            "sb-btn",
        );
        console.set_tooltip("Console");
        f.push(console.el());
        f.text("Console", "").set_picking_mode(PickingMode::Ignore);
        let warns = f.text("0", "sb-count");
        let errs = f.text("0", "sb-count");
        warns.set_picking_mode(PickingMode::Ignore);
        errs.set_picking_mode(PickingMode::Ignore);
        warns.set_generate_visual_content(|p: &mut Painter, r: Rect| {
            icons::draw(p, Rect::new(1.0, (r.h - 13.0) * 0.5, 13.0, 13.0), icons::Id::Warning, icons::default_tint())
        });
        errs.set_generate_visual_content(|p: &mut Painter, r: Rect| {
            icons::draw(p, Rect::new(1.0, (r.h - 13.0) * 0.5, 13.0, 13.0), icons::Id::Error, icons::default_tint())
        });
        f.end();
        f.on_sync(move |a| {
            let (w, e) = (a.log_warnings.to_string(), a.log_errors.to_string());
            if warns.text() != w {
                warns.set_text(&w);
            }
            if errs.text() != e {
                errs.set_text(&e);
            }
        });
        f.add(zengine_ui::uitk::VisualElement::new()).add_class("sb-sep");
        // Last console message (click: open the Console).
        let log_label = f.dyn_text(|a| a.last_log.clone(), "sb-log");
        log_label.register_callback(
            EventType::Click,
            f.callback(|a, _| {
                a.show.console = true;
                a.pending_focus_window = "Console".into();
            }),
        );
        let level = Rc::new(Cell::new(-1));
        {
            let level = level.clone();
            log_label.set_generate_visual_content(move |p: &mut Painter, r: Rect| {
                let id = match level.get() {
                    -1 => return,
                    l if l >= 2 => icons::Id::Error,
                    1 => icons::Id::Warning,
                    _ => icons::Id::Info,
                };
                icons::draw(p, Rect::new(4.0, (r.h - 14.0) * 0.5, 14.0, 14.0), id, icons::default_tint());
            });
        }
        f.on_sync(move |a| {
            log_label.enable_class("sb-log--warn", a.last_log_level == 1);
            log_label.enable_class("sb-log--error", a.last_log_level >= 2);
            log_label.enable_class("sb-log--icon", !a.last_log.is_empty());
            let state = if a.last_log.is_empty() { -1 } else { a.last_log_level };
            if state != level.get() {
                level.set(state);
                log_label.mark_dirty_repaint();
            }
        });
        // Tasks summary (click: Background Tasks window).
        let task = f.begin_box("sb-task");
        f.show_if(task, |a| !a.tasks.is_empty());
        task.register_callback(EventType::Click, f.callback(|a, _| a.show.tasks = true));
        let running = Rc::new(Cell::new(0));
        let icon = f.add(zengine_ui::uitk::VisualElement::new());
        icon.add_class("sb-task__icon");
        icon.set_live_content(true);
        {
            let running = running.clone();
            icon.set_generate_visual_content(move |p: &mut Painter, r: Rect| {
                let (cx, cy) = (r.w * 0.5, r.h * 0.5);
                if running.get() > 0 {
                    // Spinner.
                    let a0 = (gui::get_time() * 360.0) as f32;
                    p.begin_path();
                    p.arc_to(Vec2::new(cx, cy), 5.0, a0, a0 + 270.0);
                    p.stroke(Color::rgba(0.55, 0.75, 1.0, 1.0), 1.6);
                } else {
                    icons::draw(p, Rect::new(0.0, 0.0, r.w, r.h), icons::Id::Info, icons::default_tint());
                }
            });
        }
        let name = f.text("", "sb-task__name");
        f.on_sync(move |a| {
            running.set(a.tasks.iter().filter(|t| t.status == 0).count() as i32);
            let main = a.tasks.iter().find(|t| t.status == 0).or(a.tasks.first());
            let t = match main {
                Some(t) if a.tasks.len() > 1 => format!("{} (+{})", t.name, a.tasks.len() - 1),
                Some(t) => t.name.clone(),
                None => String::new(),
            };
            if name.text() != t {
                name.set_text(&t);
            }
        });
        f.end();
        // A maximized panel (click: the layout comes back).
        let max = f.btn("", |a| a.toggle_maximize_panel(), "sb-btn sb-max");
        max.set_tooltip("Restore the layout (Shift+Space)");
        max.set_style("display", "none");
        f.on_sync(move |a| {
            let t = a.maximized_panel_text();
            if max.text() != t {
                max.set_text(&t);
                max.set_style("display", if t.is_empty() { "none" } else { "flex" });
            }
        });
        // What is selected.
        let sel = f.dyn_text(|a| a.selection_summary(), "sb-sel");
        sel.set_picking_mode(PickingMode::Ignore);
        // Code optimization of the scripts (click: switch and recompile).
        let opt = f.btn("", |a| a.set_code_optimization(a.prefs.code_optimization == 0), "sb-btn");
        f.on_sync(move |a| {
            let release = a.prefs.code_optimization == 1;
            let t = if release { "Release" } else { "Debug" };
            if opt.text() != t {
                opt.set_text(t);
                opt.set_tooltip(if release {
                    "Code optimization: Release (scripts are optimized, debugging is limited). Click: Debug"
                } else {
                    "Code optimization: Debug (scripts can be debugged and run slower). Click: Release"
                });
            }
        });
        f.end();
    }

    /// "Scene maximized" while a panel fills the dock area, else empty.
    pub fn maximized_panel_text(&self) -> String {
        crate::dock::with_dock(|d| {
            let k = d.maximized();
            if k.is_empty() { String::new() } else { format!("{} maximized", d.title(k)) }
        })
    }

    /// The status bar's selection text: the object's or asset's name, or how many objects are selected.
    pub fn selection_summary(&self) -> String {
        if !self.selected_asset.is_empty() {
            return self.selected_asset.rsplit('/').next().unwrap_or("").to_string();
        }
        let scene = self.scene();
        let n = usize::from(self.selected != 0 && scene.is_alive(self.selected))
            + self.extra_selection.iter().filter(|&&id| scene.is_alive(id)).count();
        match n {
            0 => String::new(),
            1 => {
                let id = if scene.is_alive(self.selected) { self.selected } else { self.extra_selection[0] };
                scene.get(id).map(|g| g.name.clone()).unwrap_or_default()
            }
            n => format!("{n} objects selected"),
        }
    }

    /// The Background Tasks window's content.
    pub fn build_background_tasks_ui(&mut self, f: &mut Form<EditorApp>) {
        f.begin_scroll("");
        f.rebuilding(
            |a| a.tasks.iter().map(|t| format!("{}|{}|", t.id, t.status)).collect(),
            |b, a| {
                if a.tasks.is_empty() {
                    b.note("No background tasks are running.");
                    return;
                }
                for (i, t) in a.tasks.iter().enumerate() {
                    b.header(&t.name);
                    if !t.description.is_empty() {
                        b.note(&t.description);
                    }
                    b.progress(
                        move |a| a.tasks.get(i).map_or(0.0, |t| if t.progress < 0.0 { 0.0 } else { t.progress }),
                        Some(Box::new(move |a: &mut EditorApp| {
                            a.tasks.get(i).map_or(String::new(), |t| {
                                let state = ["Running", "Succeeded", "Failed", "Canceled"]
                                    .get(t.status as usize)
                                    .copied()
                                    .unwrap_or("");
                                format!("{state}  {:.1} s", t.elapsed)
                            })
                        })),
                    );
                }
            },
            "",
        );
        f.end();
    }
}
