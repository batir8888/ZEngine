//! Window contents on UI Toolkit for developer tools (C++ `DevToolsUITK.cpp`, 867 lines): Package Manager, Test
//! Runner, Version Control, Shortcuts.
//!
//! STUB. To port: `BuildPackageManagerUI`, `BuildTestRunnerUI`, `BuildVersionControlUI`, `BuildShortcutsUI` (the
//! Shortcuts window uses `EditorApp::shortcuts`, `shortcut_conflicts`, `set_binding`, `shortcut_capture_tick`,
//! `shortcut_profiles`, `load_shortcut_profile`, `delete_shortcut_profile`).

use crate::app::EditorApp;
use crate::form::Form;

#[derive(Default)]
pub struct State {}

impl EditorApp {
    /// The Shortcuts window's content. Stub: the commands and their keys (read only).
    pub fn build_shortcuts_ui(&mut self, f: &mut Form<EditorApp>) {
        f.begin_scroll("");
        f.rebuilding(
            |a| a.shortcuts.profile.clone() + &a.shortcuts.overrides.len().to_string(),
            |b, a| {
                b.header(&format!("Profile: {}", a.shortcuts.profile));
                let rows: Vec<(String, String)> =
                    a.shortcuts.commands.iter().map(|c| (c.id.clone(), a.shortcut_binding(&c.id).to_text())).collect();
                for (id, key) in rows {
                    b.info(&id, move |_| key.clone());
                }
            },
            "",
        );
        f.end();
    }
}
