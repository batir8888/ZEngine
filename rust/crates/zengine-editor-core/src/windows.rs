//! The editor's dockable windows by key (their open flags), the dock's window menus (a tab's or floating title's
//! right click, the tab bar's menu button) and the window commands: maximize, close tab, reopen a closed window,
//! switch tabs, dock floating windows back.

use crate::app::EditorApp;
use crate::dock::{MenuRequest, with_dock};
use crate::menu;

/// A dockable window the editor can open by key.
pub struct WindowEntry {
    /// Dock key ("Scene", "###UIBuilder").
    pub key: &'static str,
    pub title: &'static str,
    pub flag: fn(&mut EditorApp) -> &mut bool,
    /// Settings and tool windows: not offered by "Add Tab".
    pub utility: bool,
}

const fn w(key: &'static str, title: &'static str, flag: fn(&mut EditorApp) -> &mut bool) -> WindowEntry {
    WindowEntry { key, title, flag, utility: false }
}
const fn u(key: &'static str, title: &'static str, flag: fn(&mut EditorApp) -> &mut bool) -> WindowEntry {
    WindowEntry { key, title, flag, utility: true }
}

/// The windows in "Add Tab" order.
pub const WINDOWS: &[WindowEntry] = &[
    w("Scene", "Scene", |a| &mut a.show.scene),
    w("Game", "Game", |a| &mut a.show.game),
    w("Multiplayer Play Mode", "Multiplayer Play Mode", |a| &mut a.multiplayer.open),
    w("Hierarchy", "Hierarchy", |a| &mut a.show.hierarchy),
    w("Inspector", "Inspector", |a| &mut a.show.inspector),
    w("Project", "Project", |a| &mut a.show.project),
    w("Console", "Console", |a| &mut a.show.console),
    w("Animation", "Animation", |a| &mut a.show.animation),
    w("Animator", "Animator", |a| &mut a.show.animator),
    w("Timeline", "Timeline", |a| &mut a.show.timeline),
    w("Profiler", "Profiler", |a| &mut a.show.profiler),
    w("Lighting", "Lighting", |a| &mut a.show.lighting),
    w("Navigation", "Navigation", |a| &mut a.show.navigation),
    w("Tile Palette", "Tile Palette", |a| &mut a.show.tile_palette),
    w("Test Runner", "Test Runner", |a| &mut a.show.test_runner),
    w("Frame Debugger", "Frame Debugger", |a| &mut a.show.frame_debugger),
    w("Physics Debugger", "Physics Debugger", |a| &mut a.show.physics_debugger),
    w("Memory Profiler", "Memory Profiler", |a| &mut a.show.memory_profiler),
    w("Version Control", "Version Control", |a| &mut a.show.vcs),
    w("Package Manager", "Package Manager", |a| &mut a.show.packages),
    w("Background Tasks", "Background Tasks", |a| &mut a.show.tasks),
    w("###UIBuilder", "UI Builder", |a| &mut a.show.ui_builder),
    w("UI Toolkit Debugger", "UI Toolkit Debugger", |a| &mut a.show.uitk_debugger),
    w("UI Toolkit Samples", "UI Toolkit Samples", |a| &mut a.show.uitk_samples),
    u("Build Profiles", "Build Profiles", |a| &mut a.show.build),
    u("Project Settings", "Project Settings", |a| &mut a.show.settings),
    u("Preferences", "Preferences", |a| &mut a.show.prefs),
    u("Shortcuts", "Shortcuts", |a| &mut a.show.shortcuts),
];

pub fn window_entry(key: &str) -> Option<&'static WindowEntry> {
    WINDOWS.iter().find(|w| w.key == key)
}

impl EditorApp {
    /// Opens a window by key and focuses it.
    pub fn open_window(&mut self, key: &str) -> bool {
        let Some(e) = window_entry(key) else { return false };
        *(e.flag)(self) = true;
        with_dock(|d| d.forget_closed(key));
        self.pending_focus_window = key.to_string();
        true
    }

    /// Opens a window as a tab of `target`'s group (moved there when it is docked elsewhere).
    pub fn add_tab_next_to(&mut self, key: &str, target: &str) {
        if self.open_window(key) {
            with_dock(|d| d.dock(key, target, crate::dock::Zone::Center));
        }
    }

    /// The window a panel command acts on: the maximized one, else the one under the mouse, else the focused one.
    pub fn command_window(&self) -> Option<String> {
        with_dock(|d| {
            if !d.maximized().is_empty() {
                return Some(d.maximized().to_string());
            }
            d.hovered_key().or_else(|| Some(d.focused_key().to_string()).filter(|k| !k.is_empty()))
        })
    }

    /// Window > Maximize Panel (Shift+Space): the window under the mouse fills the dock area, or the layout comes
    /// back.
    pub fn toggle_maximize_panel(&mut self) {
        if let Some(k) = self.command_window() {
            with_dock(|d| d.toggle_maximize(&k));
        }
    }

    /// Window > Close Tab: closes the focused window (else the one under the mouse).
    pub fn close_focused_tab(&mut self) {
        let k = with_dock(|d| Some(d.focused_key().to_string()).filter(|k| !k.is_empty()).or_else(|| d.hovered_key()));
        if let Some(k) = k {
            with_dock(|d| d.close(&k));
        }
    }

    /// Window > Reopen Closed Window: the most recently closed window that is still closed.
    pub fn reopen_closed_window(&mut self) -> bool {
        let closed = with_dock(|d| d.closed_windows().to_vec());
        for k in closed.iter().rev() {
            let Some(e) = window_entry(k) else {
                with_dock(|d| d.forget_closed(k));
                continue;
            };
            if *(e.flag)(self) {
                with_dock(|d| d.forget_closed(k));
                continue;
            }
            self.open_window(k);
            self.set_status(&format!("Reopened {}", e.title), 0);
            return true;
        }
        false
    }

    /// Window > Next Tab / Previous Tab in the focused window's group.
    pub fn cycle_tab(&mut self, step: i32) {
        let k = with_dock(|d| Some(d.focused_key().to_string()).filter(|k| !k.is_empty()).or_else(|| d.hovered_key()));
        if let Some(k) = k {
            with_dock(|d| d.cycle_tab(&k, step));
        }
    }

    /// Shows the context menu a dock window asked for.
    pub fn open_dock_menu(&mut self, req: MenuRequest) {
        let MenuRequest { key, floating, pos } = req;
        self.open_menu(move |a| a.build_dock_menu(&key, floating), Some(pos));
    }

    /// A window's menu in menu-adapter calls.
    pub fn build_dock_menu(&mut self, key: &str, floating: bool) {
        let (title, closable, maximized, others) = with_dock(|d| {
            let others = d.group_tabs(key).iter().any(|t| t != key && d.closable(t));
            (d.title(key), d.closable(key), d.maximized() == key, others)
        });
        let st = |a: &EditorApp, id: &str| a.shortcut_text(id);
        if floating {
            if menu::menu_item("Dock Back", Some("Double-click title"), false, true) {
                with_dock(|d| d.dock_back(key));
            }
        } else {
            let label = if maximized { "Restore Layout" } else { "Maximize" };
            if menu::menu_item(label, st(self, "Window/Maximize Panel").as_deref(), maximized, true) {
                with_dock(|d| d.toggle_maximize(key));
            }
            if menu::menu_item("Undock", None, false, true) {
                with_dock(|d| d.undock(key));
            }
        }
        menu::separator();
        if menu::menu_item(&format!("Close {title}"), st(self, "Window/Close Tab").as_deref(), false, closable) {
            with_dock(|d| d.close(key));
        }
        if !floating {
            if menu::menu_item("Close Other Tabs", None, false, others) {
                with_dock(|d| d.close_others(key));
            }
            if menu::begin_menu("Add Tab", true) {
                for e in WINDOWS.iter().filter(|e| !e.utility && e.key != key) {
                    let open = *(e.flag)(self);
                    if menu::menu_item(e.title, None, open, true) {
                        self.add_tab_next_to(e.key, key);
                    }
                }
                menu::end_menu();
            }
        }
        menu::separator();
        self.draw_layout_menu(true);
    }

    /// The panel commands of the Window menu.
    pub fn draw_window_panel_items(&mut self) {
        let st = |a: &EditorApp, id: &str| a.shortcut_text(id);
        let (maximized, closed, floating) =
            with_dock(|d| (!d.maximized().is_empty(), !d.closed_windows().is_empty(), !d.floating().is_empty()));
        let label = if maximized { "Restore Layout" } else { "Maximize Panel" };
        if menu::menu_item(label, st(self, "Window/Maximize Panel").as_deref(), maximized, true) {
            self.toggle_maximize_panel();
        }
        if menu::menu_item("Close Tab", st(self, "Window/Close Tab").as_deref(), false, true) {
            self.close_focused_tab();
        }
        if menu::menu_item("Reopen Closed Window", st(self, "Window/Reopen Closed Window").as_deref(), false, closed) {
            self.reopen_closed_window();
        }
        if menu::menu_item("Next Tab", st(self, "Window/Next Tab").as_deref(), false, true) {
            self.cycle_tab(1);
        }
        if menu::menu_item("Previous Tab", st(self, "Window/Previous Tab").as_deref(), false, true) {
            self.cycle_tab(-1);
        }
        if menu::menu_item("Dock All Floating Windows", None, false, floating) {
            with_dock(|d| d.dock_all_floating());
        }
    }
}
