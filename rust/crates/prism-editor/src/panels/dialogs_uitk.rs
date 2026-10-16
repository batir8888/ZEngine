//! Modal dialogs, toasts and the Content Drawer on UI Toolkit (C++ `DialogsUITK.cpp`, 547 lines).
//!
//! PARTIAL STUB. Ported (minimal, so the editor's flows do not dead-end): the dialogs of [`Dialog`] as plain
//! modals, toasts as a text list, the Content Drawer toggle. To port: the C++ look (`BuildDialogUI` with its
//! styles), `BuildScriptProgressUI` (EditorUtility.DisplayProgressBar), `BuildGameStatsUI`, `BuildSliceSheetUI`,
//! `BuildVcsRevertUI`, the sliding `DrawContentDrawer` (Project browser over the dock area) and the animated
//! toasts of `DrawToasts`. (`BeginModal` / `ToolkitModal` are `EditorApp::begin_modal` / `toolkit_modal`; the
//! status bar is in `tasks.rs`.) C++ members `drawerOpen_`, `drawerT_`, `drawerOpenFrame_`, `toastHost_`,
//! `toastSig_`, `modalHeights_` (`EditorApp::modal_heights`).

use prism_math::Vec2;

use crate::app::{Dialog, EditorApp};
use crate::gui;

#[derive(Default)]
pub struct State {
    pub drawer_open: bool,
    /// The toasts shown by the toast panel (rebuilt when they change).
    pub toast_sig: String,
}

impl EditorApp {
    /// The open modal dialog (`EditorApp::dialog`).
    pub fn draw_dialogs(&mut self) {
        let size = Vec2::new(420.0, 0.0);
        match self.dialog {
            Dialog::None => {}
            Dialog::UnsavedChanges => self.toolkit_modal("Unsaved Changes", size, |f, _| {
                f.begin_box("dlg");
                f.text("The scene has unsaved changes. Save them?", "dlg-text");
                f.begin_row("");
                f.btn(
                    "Save",
                    |a| {
                        a.save_current_scene(false);
                        if !a.engine.scene_dirty() {
                            a.proceed_after_unsaved();
                        }
                    },
                    "",
                );
                f.btn(
                    "Don't Save",
                    |a| {
                        a.engine.clear_scene_dirty();
                        a.proceed_after_unsaved();
                    },
                    "",
                );
                f.btn(
                    "Cancel",
                    |a| {
                        a.pending_open_scene.clear();
                        a.pending_exit = false;
                        a.dialog = Dialog::None;
                    },
                    "",
                );
                f.end();
                f.end();
            }),
            Dialog::PrefabUnsaved => self.toolkit_modal("Prefab Has Been Modified", size, |f, _| {
                f.begin_box("dlg");
                f.text("The prefab has unsaved changes. Save them?", "dlg-text");
                f.begin_row("");
                f.btn(
                    "Save",
                    |a| {
                        a.save_prefab_stage();
                        a.dialog = Dialog::None;
                        a.close_prefab_stage(true);
                    },
                    "",
                );
                f.btn(
                    "Discard",
                    |a| {
                        a.dialog = Dialog::None;
                        a.close_prefab_stage(true);
                    },
                    "",
                );
                f.btn("Cancel", |a| a.dialog = Dialog::None, "");
                f.end();
                f.end();
            }),
            Dialog::SafeMode => self.toolkit_modal("Script Compilation Errors", size, |f, _| {
                f.begin_box("dlg");
                f.text(
                    "The project's scripts do not compile. Enter Safe Mode to fix them without running project code?",
                    "dlg-text",
                );
                f.begin_row("");
                f.btn(
                    "Enter Safe Mode",
                    |a| {
                        a.dialog = Dialog::None;
                        a.enter_safe_mode();
                    },
                    "",
                );
                f.btn("Ignore", |a| a.dialog = Dialog::None, "");
                f.end();
                f.end();
            }),
            Dialog::SaveLayout => self.toolkit_modal("Save Layout", size, |f, _| {
                f.begin_box("dlg");
                f.text_at("Name", |a| &mut a.name_buf, false);
                f.begin_row("");
                f.btn(
                    "Save",
                    |a| {
                        let n = a.name_buf.clone();
                        a.save_layout(&n);
                        a.dialog = Dialog::None;
                    },
                    "",
                );
                f.btn("Cancel", |a| a.dialog = Dialog::None, "");
                f.end();
                f.end();
            }),
            Dialog::NewProject => self.toolkit_modal("New Project", Vec2::new(520.0, 0.0), |f, _| {
                f.begin_box("dlg");
                f.text_at("Name", |a| &mut a.name_buf, false);
                f.text_at("Location", |a| &mut a.path_buf, false);
                f.begin_row("");
                f.btn("Create", |a| a.create_project_from_dialog(), "");
                f.btn("Cancel", |a| a.dialog = Dialog::None, "");
                f.end();
                f.end();
            }),
            Dialog::DeleteAsset => self.toolkit_modal("Delete Asset", size, |f, _| {
                f.begin_box("dlg");
                f.dyn_text(|a| format!("Delete {}? It goes to the trash when possible.", a.dialog_text), "dlg-text");
                f.begin_row("");
                f.btn("Delete", |a| a.delete_dialog_asset(), "");
                f.btn("Cancel", |a| a.dialog = Dialog::None, "");
                f.end();
                f.end();
            }),
            Dialog::BuildResult | Dialog::Rename => self.toolkit_modal("Message", size, |f, _| {
                f.begin_box("dlg");
                f.dyn_text(|a| a.dialog_text.clone(), "dlg-text");
                f.btn("Close", |a| a.dialog = Dialog::None, "");
                f.end();
            }),
        }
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
            if !crate::platform::move_to_recycle_bin(&p) {
                // No trash (e.g. network drive): delete.
                if p.is_dir() {
                    let _ = std::fs::remove_dir_all(&p);
                } else {
                    let _ = std::fs::remove_file(&p);
                }
            }
            if meta.exists() && !crate::platform::move_to_recycle_bin(&meta) {
                let _ = std::fs::remove_file(&meta);
            }
            db.refresh();
        }
        if self.selected_asset == rel {
            self.selected_asset.clear();
        }
        self.dialog = Dialog::None;
    }

    pub fn toggle_content_drawer(&mut self) {
        self.dialogs_uitk.drawer_open = !self.dialogs_uitk.drawer_open;
    }

    pub fn content_drawer_open(&self) -> bool {
        self.dialogs_uitk.drawer_open
    }

    /// The Project browser sliding up over the bottom of the dock area. Stub: nothing is drawn.
    pub fn draw_content_drawer(&mut self) {}

    /// Short editor messages in the bottom-right corner (they fade after a few seconds).
    pub fn draw_toasts(&mut self) {
        let now = gui::get_time();
        self.toasts.retain(|t| now - t.t0 < 4.0);
        if self.toasts.is_empty() {
            return;
        }
        let vp = gui::main_viewport();
        let h = 24.0 * self.toasts.len() as f32 + 8.0;
        gui::set_next_window_pos(Vec2::new(
            vp.work_pos.x + vp.work_size.x - 380.0,
            vp.work_pos.y + vp.work_size.y - h - 8.0,
        ));
        gui::set_next_window_size(Vec2::new(372.0, h));
        gui::begin("##toasts", gui::flags::NO_INPUTS | gui::flags::TOPMOST);
        let sig: String = self.toasts.iter().map(|t| format!("{}|{}\n", t.level, t.text)).collect();
        if sig != self.dialogs_uitk.toast_sig {
            // The list changed: rebuild the panel.
            self.uitk_windows.remove("Toasts");
            self.dialogs_uitk.toast_sig = sig;
        }
        self.toolkit_window(
            "Toasts",
            |f, a| {
                for t in &a.toasts {
                    let cls = match t.level {
                        2 => "ed-error",
                        1 => "ed-warn",
                        _ => "",
                    };
                    f.text(&t.text, cls);
                }
            },
            Some(".ed-window { background-color: #2B2B2B; border-radius: 4px; padding: 4px 8px; }"),
            0.0,
            0.0,
        );
        gui::end();
    }
}
