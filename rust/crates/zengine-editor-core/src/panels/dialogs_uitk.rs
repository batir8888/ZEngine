//! Modal dialogs, toasts and the Content Drawer on UI Toolkit (C++ `DialogsUITK.cpp`, 547 lines): the dialogs of
//! [`Dialog`] (unsaved changes, delete asset, new project, build, save layout, Safe Mode, unsaved prefab, restart
//! required), the script progress bar (EditorUtility.DisplayProgressBar), the Game view statistics, the Slice Sprite
//! Sheet dialog, the version control revert confirmation, the sliding Content Drawer and the toasts. (`BeginModal` /
//! `ToolkitModal` are `EditorApp::begin_modal` / `toolkit_modal` in `app.rs`; the status bar is in `tasks.rs`.)
//!
//! Data owned by other modules reaches the dialogs that show it through the arguments of their builders
//! ([`SliceSheetDialog`], the progress getter of `build_script_progress_ui`).

use std::rc::Rc;

use zengine_math::Vec2;
use zengine_ui::uitk::{EventType, Painter, Rect, StyleSheet, VisualElement};

use crate::app::{Dialog, EditorApp};
use crate::form::Form;
use crate::host::UiHost;
use crate::{gui, icons, platform};

const DIALOG_USS: &str = r#"
.dlg { padding: 10px 12px; flex-grow: 1; background-color: var(--window); }
.dlg-text { white-space: normal; padding: 0 0 4px 0; }
.dlg-warn { color: var(--warn); padding: 2px 0; }
.dlg-mono { white-space: pre; padding: 0; }
.dlg-buttons { flex-direction: row; justify-content: flex-end; margin-top: 10px; flex-shrink: 0; }
.dlg-buttons .unity-button { min-width: 100px; min-height: 24px; margin: 0 0 0 6px; }
.dlg .unity-base-field__label { width: 110px; min-width: 60px; }
.dlg-path { flex-direction: row; align-items: center; flex-shrink: 0; }
.dlg-path > .unity-base-field { flex-grow: 1; flex-shrink: 1; }
.dlg-path .unity-button { min-height: 20px; margin: 0 0 0 4px; }
.dlg-scroll { flex-grow: 1; }
.stats { padding: 6px 10px; flex-grow: 1; background-color: rgba(22, 24, 29, 0.88); }
.stats .unity-label { padding: 0; white-space: nowrap; }
.stats-row { margin: 0; }
.stats-label { width: 84px; color: var(--text-label); }
.stats-title { -unity-font-style: bold; border-bottom-width: 1px; border-color: var(--line-strong); margin-bottom: 3px; }
.progress { padding: 8px 10px; flex-grow: 1; }
.sb { flex-direction: row; align-items: center; flex-grow: 1; background-color: var(--bg-app); padding: 0 4px; }
.sb-log { flex-grow: 1; flex-shrink: 1; padding: 0 4px; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; color: var(--text-label); border-radius: var(--radius); }
.sb-log:hover { background-color: var(--bg-hover); }
.sb-log--icon { padding-left: 21px; }
.sb-log--warn { color: var(--warn); }
.sb-log--error { color: var(--error); }
.sb-right { flex-shrink: 0; padding: 0 6px; white-space: nowrap; color: var(--text-muted); }
.sb-btn {
    flex-direction: row; align-items: center; flex-shrink: 0; min-height: 0; height: 18px; margin: 0 2px 0 0; padding: 0 8px;
    border-width: 0; border-radius: var(--radius); background-color: rgba(0, 0, 0, 0); color: var(--text-label);
}
.sb-btn:hover { background-color: var(--bg-hover); color: var(--text-strong); }
.sb-btn--on { background-color: var(--bg-pressed); color: var(--text-strong); }
.sb-btn--icon { padding-left: 25px; }
.sb-count { padding: 0 0 0 17px; margin-left: 6px; }
.sb-sep { width: 1px; height: 12px; margin: 0 6px 0 4px; background-color: var(--line); flex-shrink: 0; }
.toast-root { flex-direction: column; align-items: flex-end; justify-content: flex-end; background-color: rgba(0, 0, 0, 0); }
.toast {
    flex-direction: row; align-items: center; min-width: 240px; max-width: 420px; height: 32px; margin-top: 6px; padding: 0 12px 0 34px;
    background-color: var(--bg-popup); border-width: 1px; border-color: var(--line-strong); border-radius: var(--radius-panel);
    box-shadow: 0 4px 12px var(--shadow);
}
.toast:hover { background-color: var(--bg-raised); }
.toast__text { padding: 0; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; color: var(--text); flex-shrink: 1; }
.sb-right--error { color: var(--error); }
.sb-task { flex-direction: row; align-items: center; flex-shrink: 0; padding: 0 6px; border-radius: var(--radius); }
.sb-task:hover { background-color: var(--bg-hover); }
.sb-task__icon { width: 14px; height: 14px; margin-right: 6px; }
.sb-task__name { width: 160px; padding: 0; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
.sb-task__bar { width: 100px; height: 6px; border-radius: 3px; background-color: var(--bg-raised); }
.dlg-list { padding: 2px 0 2px 10px; }
.ed-modal > .dlg { flex-grow: 0; }
.dlg-list .unity-label { padding: 0; }
.progress .unity-progress-bar { margin: 6px 0 0 0; }
.dlg-title { flex-grow: 1; padding: 0 10px; -unity-text-align: middle-left; -unity-font-style: bold; background-color: var(--bg-popup);
             border-bottom-width: 1px; border-color: var(--line); white-space: nowrap; }
"#;

thread_local! {
    static DIALOG_SHEET: Rc<StyleSheet> = StyleSheet::parse(DIALOG_USS, "builtin:dialogs.uss");
}

/// Adds the dialog styles to a form's root (C++ `UseStyles`).
pub fn use_dialog_styles(f: &Form<EditorApp>) {
    let sheet = DIALOG_SHEET.with(|s| s.clone());
    if !f.root().style_sheets().iter().any(|s| Rc::ptr_eq(s, &sheet)) {
        f.root().add_style_sheet(sheet);
    }
}

/// The Slice Sprite Sheet dialog's data (C++ `tiles_.slicePath`, `sliceCols`, `sliceRows`, `sliceOpen`, `palette`),
/// held by the Tile Palette module.
#[derive(Clone, Debug, Default)]
pub struct SliceSheetDialog {
    pub open: bool,
    /// The palette the tiles are added to (asset reference).
    pub palette: String,
    /// The sprite sheet (project path).
    pub path: String,
    pub columns: i32,
    pub rows: i32,
}

#[derive(Default)]
pub struct State {
    pub drawer_open: bool,
    /// Slide position of the drawer (0 closed .. 1 open).
    pub drawer_t: f32,
    pub drawer_open_frame: i32,
    /// The status bar's Content Drawer button: a click on it toggles the drawer, it is not a click "outside".
    pub drawer_button: Option<zengine_ui::uitk::Element>,
    /// The toast panel and the toasts it shows (rebuilt when they change).
    pub toast_host: Option<UiHost>,
    pub toast_sig: String,
}

impl EditorApp {
    /// The open modal dialog (`EditorApp::dialog`; C++ `DrawDialogsUITK`). The modal windows are named by their
    /// titles (C++ added a "##dlg" id suffix).
    pub fn draw_dialogs(&mut self) {
        let (name, size) = match self.dialog {
            Dialog::None => return,
            Dialog::UnsavedChanges => ("Unsaved Changes", Vec2::new(440.0, 84.0)),
            Dialog::DeleteAsset => ("Delete Asset", Vec2::new(460.0, 106.0)),
            Dialog::NewProject => ("New Project", Vec2::new(560.0, 136.0)),
            Dialog::BuildResult => (
                "Build Player",
                if self.dialog_text.is_empty() { Vec2::new(560.0, 140.0) } else { Vec2::new(600.0, 300.0) },
            ),
            Dialog::Rename => ("Rename", Vec2::new(460.0, 150.0)),
            Dialog::SaveLayout => ("Save Layout", Vec2::new(440.0, 112.0)),
            Dialog::SafeMode => ("Script Compilation Errors", Vec2::new(600.0, 140.0)),
            Dialog::PrefabUnsaved => ("Unsaved Prefab", Vec2::new(460.0, 84.0)),
            Dialog::RestartRequired => ("Restart Required", Vec2::new(460.0, 106.0)),
        };
        self.begin_modal(name, size);
        self.toolkit_window("Dialog", |f, app| app.build_dialog_ui(f), None, 0.0, 0.0);
        gui::end();
    }

    /// The content of the open dialog (rebuilt when the dialog changes, and for Build when the build has run).
    pub fn build_dialog_ui(&mut self, f: &mut Form<EditorApp>) {
        use_dialog_styles(f);
        f.rebuilding(
            |a| format!("{}|{}", a.dialog as i32, a.dialog_text.is_empty() as i32),
            |b, a| {
                let close = |a: &mut EditorApp| a.dialog = Dialog::None;
                b.begin_box("dlg");
                match a.dialog {
                    Dialog::UnsavedChanges => {
                        b.text("The scene has unsaved changes. Save them?", "dlg-text");
                        b.begin_box("dlg-buttons");
                        b.btn(
                            "Save",
                            |a| {
                                a.exit_play();
                                a.save_current_scene(false);
                                if !a.engine.scene_dirty() {
                                    a.proceed_after_unsaved();
                                }
                            },
                            "",
                        );
                        b.btn(
                            "Don't Save",
                            |a| {
                                a.clear_scene_backup();
                                a.engine.clear_scene_dirty();
                                a.proceed_after_unsaved();
                            },
                            "",
                        );
                        b.btn(
                            "Cancel",
                            |a| {
                                a.pending_open_scene.clear();
                                a.pending_exit = false;
                                a.restart_requested = false;
                                a.dialog = Dialog::None;
                            },
                            "",
                        );
                        b.end();
                    }
                    Dialog::PrefabUnsaved => {
                        b.dyn_text(|a| format!("The prefab '{}' has unsaved changes.", a.stage.path), "dlg-text");
                        b.begin_box("dlg-buttons");
                        b.btn(
                            "Save",
                            |a| {
                                a.save_prefab_stage();
                                a.dialog = Dialog::None;
                                a.close_prefab_stage(true);
                            },
                            "",
                        );
                        b.btn(
                            "Discard",
                            |a| {
                                a.dialog = Dialog::None;
                                a.close_prefab_stage(true);
                            },
                            "",
                        );
                        b.btn("Cancel", close, "");
                        b.end();
                    }
                    Dialog::SafeMode => {
                        b.text("This project's scripts have compilation errors.", "dlg-text");
                        b.text(
                            "Safe Mode opens only the Console, Project and Inspector and runs no project code, so you can \
                             fix the errors. It ends by itself once the scripts compile.",
                            "dlg-text",
                        );
                        b.begin_box("dlg-buttons");
                        b.btn(
                            "Enter Safe Mode",
                            |a| {
                                a.enter_safe_mode();
                                a.dialog = Dialog::None;
                            },
                            "",
                        );
                        b.btn("Ignore", close, "");
                        b.btn(
                            "Quit",
                            |a| {
                                a.dialog = Dialog::None;
                                match a.window.as_mut() {
                                    Some(w) => w.request_close(),
                                    None => a.exit_requested = true,
                                }
                            },
                            "",
                        );
                        b.end();
                    }
                    Dialog::RestartRequired => {
                        // `dialog_text`: what changed (empty: the graphics API list).
                        let what =
                            if a.dialog_text.is_empty() { "The graphics API list has changed." } else { &a.dialog_text };
                        b.text(what, "dlg-text");
                        b.text("Restart the editor to apply it.", "dlg-text");
                        b.begin_box("dlg-buttons");
                        b.btn(
                            "Restart Now",
                            |a| {
                                if !a.dialog_text.is_empty() {
                                    a.engine.save_project_settings(); // the restart reads the project's settings
                                }
                                a.restart_editor()
                            },
                            "",
                        );
                        b.btn("Later", close, "");
                        b.end();
                    }
                    Dialog::SaveLayout => {
                        let name = b.text_in("Name", |a| a.name_buf.clone(), |a, v| a.name_buf = v, false);
                        let q = b.queue();
                        name.input().set_on_commit(move || {
                            q.push(|a: &mut EditorApp| {
                                if a.dialog == Dialog::SaveLayout && !a.name_buf.is_empty() {
                                    let n = a.name_buf.clone();
                                    a.save_layout(&n);
                                    a.dialog = Dialog::None;
                                }
                            })
                        });
                        let mut focused = false;
                        b.on_sync(move |_| {
                            if !focused {
                                name.input().focus();
                                name.input().select_all();
                                focused = true;
                            }
                        });
                        let warn = b.text("A layout with this name is replaced.", "dlg-warn");
                        b.show_if(warn, |a| a.user_layouts().contains(&a.name_buf));
                        b.begin_box("dlg-buttons");
                        let save = b.btn(
                            "Save",
                            |a| {
                                let n = a.name_buf.clone();
                                a.save_layout(&n);
                                a.dialog = Dialog::None;
                            },
                            "",
                        );
                        b.enable_if(save, |a| !a.name_buf.is_empty());
                        b.btn("Cancel", close, "");
                        b.end();
                    }
                    Dialog::DeleteAsset => {
                        b.text(&format!("Delete '{}'?", a.dialog_text), "dlg-text");
                        b.text("It is moved to the Recycle Bin.", "dlg-text");
                        b.begin_box("dlg-buttons");
                        b.btn("Delete", |a| a.delete_dialog_asset(), "");
                        b.btn("Cancel", close, "");
                        b.end();
                    }
                    Dialog::NewProject => {
                        b.text_in("Name", |a| a.name_buf.clone(), |a, v| a.name_buf = v, false);
                        b.begin_box("dlg-path");
                        b.text_in("Location", |a| a.path_buf.clone(), |a, v| a.path_buf = v, false);
                        b.btn(
                            "...",
                            |a| {
                                if let Some(p) = platform::pick_folder("Select the parent folder") {
                                    a.path_buf = p.to_string_lossy().into_owned();
                                }
                            },
                            "",
                        );
                        b.end();
                        let target = |a: &EditorApp| std::path::PathBuf::from(&a.path_buf).join(&a.name_buf);
                        b.dyn_text(move |a| target(a).to_string_lossy().into_owned(), "ed-note");
                        b.begin_box("dlg-buttons");
                        let create = b.btn("Create", |a| a.create_project_from_dialog(), "");
                        b.enable_if(create, move |a| {
                            !a.name_buf.is_empty() && !a.path_buf.is_empty() && !target(a).exists()
                        });
                        b.btn("Cancel", close, "");
                        b.end();
                    }
                    Dialog::BuildResult => {
                        if a.dialog_text.is_empty() {
                            b.begin_box("dlg-path");
                            b.text_in("Output folder", |a| a.path_buf.clone(), |a, v| a.path_buf = v, false);
                            b.btn(
                                "...",
                                |a| {
                                    if let Some(p) = platform::pick_folder("Select the output folder") {
                                        a.path_buf = p.to_string_lossy().into_owned();
                                    }
                                },
                                "",
                            );
                            b.end();
                            b.note("The folder is replaced. Scripts are compiled into the player assembly.");
                            b.begin_box("dlg-buttons");
                            b.btn("Build", |a| a.request_build_from_dialog(), "");
                            b.btn("Cancel", close, "");
                            b.end();
                        } else {
                            b.begin_scroll("dlg-scroll");
                            b.text(&a.dialog_text, "dlg-mono");
                            b.end();
                            b.begin_box("dlg-buttons");
                            b.btn(
                                "Run",
                                |a| {
                                    a.run_last_build();
                                },
                                "",
                            );
                            b.btn("Open Folder", |a| platform::open_with_shell(std::path::Path::new(&a.path_buf)), "");
                            b.btn(
                                "Close",
                                |a| {
                                    a.dialog = Dialog::None;
                                    a.dialog_text.clear();
                                },
                                "",
                            );
                            b.end();
                        }
                    }
                    Dialog::Rename | Dialog::None => {
                        b.begin_box("dlg-buttons");
                        b.btn("Close", close, "");
                        b.end();
                    }
                }
                b.end();
            },
            "",
        );
    }

    /// Deletes the asset named by the Delete dialog (and its .meta).
    pub fn delete_dialog_asset(&mut self) {
        let rel = self.dialog_text.clone();
        {
            let mut db = self.db();
            let p = db.absolute_path(&rel);
            let mut meta = p.clone().into_os_string();
            meta.push(".meta");
            let meta = std::path::PathBuf::from(meta);
            if !platform::move_to_recycle_bin(&p) {
                // No trash (e.g. network drive): delete.
                if p.is_dir() {
                    let _ = std::fs::remove_dir_all(&p);
                } else {
                    let _ = std::fs::remove_file(&p);
                }
            }
            if meta.exists() && !platform::move_to_recycle_bin(&meta) {
                let _ = std::fs::remove_file(&meta);
            }
            db.refresh();
        }
        if self.selected_asset == rel {
            self.selected_asset.clear();
        }
        self.dialog = Dialog::None;
    }

    // ------------------------------------------------------------------ small dialogs of other modules

    /// The version control revert confirmation (C++ `BuildVcsRevertUI`).
    pub fn build_vcs_revert_ui(&mut self, f: &mut Form<EditorApp>) {
        use_dialog_styles(f);
        f.rebuilding(
            |a| a.tools.version_control.confirm_revert.iter().map(|p| format!("{p}\n")).collect(),
            |b, a| {
                let files = a.tools.version_control.confirm_revert.clone();
                b.begin_box("dlg");
                b.text(
                    &format!("Discard local changes to {} file(s)? This cannot be undone.", files.len()),
                    "dlg-text",
                );
                b.begin_box("dlg-list");
                for p in files.iter().take(8) {
                    b.text(&format!("• {p}"), "");
                }
                if files.len() > 8 {
                    b.note("...");
                }
                b.end();
                b.begin_box("dlg-buttons");
                b.btn("Revert", |a| a.vcs_confirm_revert(), "");
                b.btn("Cancel", |a| a.tools.version_control.confirm_revert.clear(), "");
                b.end();
                b.end();
            },
            "",
        );
    }

    /// The Slice Sprite Sheet dialog (C++ `BuildSliceSheetUI`; `dialog`: where the Tile Palette keeps its data).
    pub fn build_slice_sheet_ui(
        &mut self,
        f: &mut Form<EditorApp>,
        dialog: fn(&mut EditorApp) -> &mut SliceSheetDialog,
    ) {
        use_dialog_styles(f);
        f.begin_box("dlg");
        f.dyn_text(move |a| dialog(a).path.clone(), "dlg-text");
        f.int_at("Columns", move |a| &mut dialog(a).columns, 1, 64);
        f.int_at("Rows", move |a| &mut dialog(a).rows, 1, 64);
        f.begin_box("dlg-buttons");
        f.btn(
            "Create Tiles",
            move |a| {
                let d = dialog(a).clone();
                let n = a.slice_sheet_into_palette(&d.palette, &d.path, d.columns, d.rows);
                a.set_status(&format!("Created {n} tiles from {}", d.path), 0);
                dialog(a).open = false;
            },
            "",
        );
        f.btn("Cancel", move |a| dialog(a).open = false, "");
        f.end();
        f.end();
    }

    /// EditorUtility.DisplayProgressBar (C++ `BuildScriptProgressUI`; `progress`: value 0..1 and text, kept by the
    /// scripting module).
    pub fn build_script_progress_ui(&mut self, f: &mut Form<EditorApp>, progress: fn(&EditorApp) -> (f32, String)) {
        use_dialog_styles(f);
        f.begin_box("progress");
        f.dyn_text(move |a| progress(a).1, "");
        f.progress(
            move |a| progress(a).0.clamp(0.0, 1.0),
            Some(Box::new(move |a: &mut EditorApp| format!("{:.0}%", progress(a).0.clamp(0.0, 1.0) * 100.0))),
        );
        f.end();
    }

    /// The Game view's statistics overlay (C++ `BuildGameStatsUI`; the screen size, scale and mute switch are the
    /// Game view's, in `scene_view`).
    pub fn build_game_stats_ui(&mut self, f: &mut Form<EditorApp>) {
        use_dialog_styles(f);
        f.begin_box("stats");
        f.text("Statistics", "stats-title");
        let row = |f: &mut Form<EditorApp>, label: &str, value: Box<dyn FnMut(&mut EditorApp) -> String>| {
            f.begin_row("stats-row");
            f.text(label, "stats-label");
            f.dyn_text(value, "");
            f.end();
        };
        let rs = |a: &EditorApp| a.renderer.as_ref().map(|r| *r.stats()).unwrap_or_default();
        row(f, "FPS", Box::new(|a| format!("{:.0} ({:.1} ms)", a.fps_smooth, 1000.0 / a.fps_smooth.max(1.0))));
        row(f, "Draw calls", Box::new(move |a| rs(a).draw_calls.to_string()));
        row(f, "Triangles", Box::new(move |a| rs(a).triangles.to_string()));
        row(f, "Lights", Box::new(move |a| rs(a).lights.to_string()));
        row(
            f,
            "Screen",
            Box::new(|a| {
                let (w, h) = a.views.scene_view.game_stats_screen;
                format!("{w}x{h} (x{:.2})", a.views.scene_view.game_stats_scale)
            }),
        );
        row(f, "Objects", Box::new(|a| a.scene().objects().len().to_string()));
        row(f, "Audio", Box::new(|a| if a.views.scene_view.mute_audio { "muted" } else { "on" }.to_string()));
        f.end();
    }

    // ------------------------------------------------------------------ Content Drawer

    pub fn toggle_content_drawer(&mut self) {
        self.workspace.dialogs_uitk.drawer_open.toggle();
        if self.workspace.dialogs_uitk.drawer_open {
            self.workspace.dialogs_uitk.drawer_open_frame = gui::frame_count();
        }
    }

    pub fn content_drawer_open(&self) -> bool {
        self.workspace.dialogs_uitk.drawer_open
    }

    /// The Project browser sliding up over the bottom of the dock area; Escape or a click outside closes it.
    pub fn draw_content_drawer(&mut self) {
        let st = &mut self.workspace.dialogs_uitk;
        let target = if st.drawer_open { 1.0 } else { 0.0 };
        let step = gui::delta_time() * 7.0;
        st.drawer_t =
            if st.drawer_t < target { (st.drawer_t + step).min(target) } else { (st.drawer_t - step).max(target) };
        if st.drawer_t <= 0.0 {
            return;
        }
        let vp = gui::main_viewport();
        let h = (vp.work_size.y * 0.42).round().max(180.0);
        let ease = 1.0 - (1.0 - st.drawer_t) * (1.0 - st.drawer_t);
        let pos = Vec2::new(vp.work_pos.x, vp.work_pos.y + vp.work_size.y - h * ease);
        gui::set_next_window_pos(pos);
        gui::set_next_window_size(Vec2::new(vp.work_size.x, h));
        gui::begin("##ContentDrawer", gui::flags::NO_BRING_TO_FRONT_ON_FOCUS);
        if let Some(w) = gui::current_window() {
            gui::bring_window_to_display_front(w);
        }
        gui::add_rect_filled(pos, Vec2::new(pos.x + vp.work_size.x, pos.y + h), gui::rgb(56, 56, 56));
        self.toolkit_window(
            "Content Drawer Header",
            |f, _| {
                f.begin_box("drawer-head").set_inline_style(
                    "flex-direction: row; align-items: center; flex-grow: 1; background-color: var(--bg-chrome); \
                     border-top-width: 1px; border-color: var(--line); padding: 0 4px",
                );
                f.text("Content Drawer", "").set_inline_style("-unity-font-style: bold; padding: 0 6px");
                f.flex();
                f.btn(
                    "Dock in Layout",
                    |a| {
                        a.workspace.dialogs_uitk.drawer_open = false;
                        a.workspace.dialogs_uitk.drawer_t = 0.0;
                        a.show.project = true;
                        a.pending_focus_window = "Project".into();
                    },
                    "",
                )
                .set_tooltip("Show the Project window in the layout");
                f.btn("Close", |a| a.workspace.dialogs_uitk.drawer_open = false, "").set_tooltip("Close (Escape)");
                f.end();
            },
            None,
            24.0,
            0.0,
        );
        self.draw_uitk_project();
        gui::end();
        if !self.workspace.dialogs_uitk.drawer_open
            || gui::frame_count() == self.workspace.dialogs_uitk.drawer_open_frame
        {
            return;
        }
        // Close on Escape or a click outside, unless a menu, popup or rename field of the browser is open.
        let overlay_open = |h: Option<&UiHost>| h.is_some_and(|h| h.panel().overlay().child_count() > 0);
        if overlay_open(self.menus.popups.as_ref())
            || overlay_open(self.toolkit_host("Project"))
            || gui::want_text_input()
        {
            return;
        }
        if self.dialog != Dialog::None {
            return; // a dialog opened from the drawer (Delete, ...) keeps it open
        }
        let m = gui::mouse_pos();
        let on_button = self.workspace.dialogs_uitk.drawer_button.filter(|b| b.is_alive()).is_some_and(|b| {
            let r = b.world_bound();
            let (b0, b1) =
                (self.to_screen(b, Vec2::new(r.x, r.y)), self.to_screen(b, Vec2::new(r.right(), r.bottom())));
            m.x >= b0.x && m.y >= b0.y && m.x < b1.x && m.y < b1.y
        });
        let inside = (m.x >= pos.x && m.y >= pos.y && m.y < pos.y + h) || on_button;
        if gui::is_key_pressed(gui::Key::Escape, false)
            || ((gui::is_mouse_clicked(0) || gui::is_mouse_clicked(1)) && !inside && gui::drag_payload().is_none())
        {
            self.workspace.dialogs_uitk.drawer_open = false;
        }
    }

    // ------------------------------------------------------------------ toasts

    /// Short editor messages stacked above the status bar's right end; they fade out after a few seconds and a
    /// click opens the Console.
    pub fn draw_toasts(&mut self) {
        const LIFE: f64 = 4.5;
        let now = gui::get_time();
        self.toasts.retain(|t| now - t.t0 <= LIFE);
        if self.toasts.is_empty() {
            return;
        }
        let st = &mut self.workspace.dialogs_uitk;
        let host = st.toast_host.get_or_insert_with(|| {
            let h = UiHost::new("Toasts");
            h.root().add_style_sheet(DIALOG_SHEET.with(|s| s.clone()));
            h.root().add_class("toast-root");
            h
        });
        let root = host.root();
        let sig: String = self.toasts.iter().map(|t| format!("{}{}\n", t.level, t.text)).collect();
        if sig != st.toast_sig {
            st.toast_sig = sig;
            root.clear();
            for t in &self.toasts {
                let bx = root.add(VisualElement::new());
                bx.add_class("toast");
                let id = match t.level {
                    l if l >= 2 => icons::Id::Error,
                    1 => icons::Id::Warning,
                    _ => icons::Id::Info,
                };
                bx.set_generate_visual_content(move |p: &mut Painter, r: Rect| {
                    icons::draw(p, Rect::new(11.0, (r.h - 16.0) * 0.5, 16.0, 16.0), id, icons::default_tint())
                });
                bx.register_callback(EventType::Click, |_| {
                    crate::app::defer(|a| {
                        a.show.console = true;
                        a.pending_focus_window = "Console".into();
                    })
                });
                bx.add(zengine_ui::uitk::Label::new(&t.text)).add_class("toast__text");
            }
        }
        // Fade in quickly, out over the last second.
        for (i, t) in self.toasts.iter().enumerate().take(root.child_count()) {
            let age = now - t.t0;
            let a = (age / 0.15).min((LIFE - age) / 1.0).clamp(0.0, 1.0);
            root.child_at(i).set_style("opacity", &format!("{a:.2}"));
        }
        let vp = gui::main_viewport();
        let (w, h) = (440.0, self.toasts.len() as f32 * 38.0 + 4.0);
        gui::set_next_window_pos(Vec2::new(
            vp.pos.x + vp.size.x - w - 10.0,
            vp.pos.y + vp.size.y - crate::app::STATUS_BAR_HEIGHT - h - 8.0,
        ));
        gui::set_next_window_size(Vec2::new(w, h));
        gui::begin(
            "##Toasts",
            gui::flags::TOPMOST | gui::flags::NO_FOCUS_ON_APPEARING | gui::flags::NO_BRING_TO_FRONT_ON_FOCUS,
        );
        if let Some(host) = self.workspace.dialogs_uitk.toast_host.as_mut() {
            host.draw("toasts", Vec2::new(w, h));
        }
        gui::end();
    }
}
