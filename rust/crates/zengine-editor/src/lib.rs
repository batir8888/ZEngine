//! ZEngine editor (port of `editor/src`).
//!
//! The editor draws everything as UI Toolkit panels ([`zengine_ui::uitk`]) in the windows of a small window layer
//! ([`gui`]), renders the Scene and Game views with [`zengine_render`] and drives the [`zengine_engine::Engine`] in edit
//! and play mode. `cargo run -p zengine-editor -- <project>` opens a project (`--help`-style options are those of the
//! C++ editor: `--project`, `--headless`, `--frames N`, `--screenshot f.png`, `--test-script s.json`, `--bench`,
//! `--play`, `--build`, `--create-project`, `--run-tests`, `--execute-method`, `--select`, `--focus`, `--tool`).
//!
//! # Module map
//!
//! Foundation (ported):
//!
//! | Module | C++ source | Contents |
//! |---|---|---|
//! | [`app`] | EditorApp.h/.cpp, main.cpp | `EditorApp` state, command line, batch modes, project open, main loop, preferences, toolkit window helpers |
//! | [`edit`] | EditorApp.cpp | selection (+ history), undo commits, create / duplicate / delete / group, scenes, play mode, crash backups |
//! | [`automation`] | EditorApp.cpp | `--test-script` UI test driver and automation commands |
//! | [`remote`] | (new) | control server for agents: `--remote`, JSON-RPC calls run once per frame (FR-CLI-04) |
//! | [`gui`] | Gui.h/.cpp | window layer: windows in z-order, input routing, focus, items, drag & drop, one UI draw |
//! | [`host`] | UIToolkitHost.h/.cpp | `UiHost` (a toolkit panel in a window), `ImmediateGui`, tooltips, debugger pick |
//! | [`form`] | UITKForm.h/.cpp | `Form<C>` (bound fields, rows, sections, lists, rebuilt blocks), `ObjectField`, search popup, `FormWindow` |
//! | [`imtk`] | ImTk.h/.cpp | immediate-mode GUI on UI Toolkit: GuiOp backend (`imtk::call`) and `imtk::ui` calls |
//! | [`menu`] | MenuAdapter.h/.cpp | immediate menu code recorded as toolkit menus / replayed to run the choice |
//! | [`menus`] | MenusUITK.cpp, `BuildMainMenus` | main menus, menu bar, context menus, popup forms, search lists |
//! | [`dock`] | DockUITK.h/.cpp | docking: tree, tab bars, splitters, floating frames, drag & drop of windows |
//! | [`shell`] | ShellUITK.cpp | title bar, Safe Mode bar, Start screen, Search popup |
//! | [`layouts`] | Layouts.cpp | layout presets, user layouts, dock tree persistence |
//! | [`shortcuts`] | Shortcuts.cpp | `KeyCombo`, commands, profiles, conflicts, dispatch |
//! | [`search`] | Search.cpp | unified search (commands, objects, assets, settings) |
//! | [`tasks`] | Tasks.cpp (+ status bar of DialogsUITK.cpp) | background tasks, status bar |
//! | [`asset_ops`] | AssetOps.cpp | references, dependencies, reimport, package export / import state |
//! | [`component_ops`] | ComponentOps.cpp | component reset / copy / paste, requirements, static flags |
//! | [`stages`] | Stages.cpp | Prefab Mode, asset preview stage |
//! | [`icons`] | EditorIcons.h/.cpp | vector icons |
//! | [`platform`] | EditorPlatform.h, EditorUtil.h/.cpp | user folders, shell, trash, relaunch, dialogs |
//! | [`undo`] | `UndoStack` of EditorApp.h | snapshot undo / redo |
//!
//! Panels ([`panels`], one module per C++ file; stubs until ported, see each module's docs for the C++ functions
//! and members to port): `panels` (Panels.cpp), `scene_view`, `inspector_uitk`, `hierarchy_uitk`, `project_uitk`,
//! `console_uitk`, `animation_editor`, `timeline_window`, `timeline_uitk`, `shader_graph_window`,
//! `shader_editor`, `tile_palette_window`, `ui_builder_window`, `ui_debugger_window`, `dev_tools_uitk`,
//! `diagnostics_uitk`, `settings_uitk`, `dialogs_uitk`, `asset_tools_uitk`, `overlays_uitk`, `views_uitk`,
//! `canvas_uitk`, `build_pipeline`, `script_ide`, `editor_scripting`, `input_actions_editor`, `audio_editor`,
//! `navigation_window`, `version_control`, `package_manager_window`, `test_runner_window`, `profiler_window`,
//! `memory_profiler`, `frame_debugger`, `lighting_window`, `ui_editor`, `ui_toolkit_windows`, `overlays`.
//!
//! # The panel API
//!
//! - **State.** [`EditorApp`] is the C++ `EditorApp`: one struct whose methods live in many modules (`impl
//!   EditorApp` blocks). Shared state is in public fields with the C++ names in snake case (`selected`,
//!   `extra_selection`, `selected_asset`, `current_folder`, `undo`, `cam`, `tool`, `show.<window>`, `prefs`,
//!   `dialog`, `stage` ...). State that belongs to one panel module is that module's `State` struct, in the field
//!   named after the module (`app.timeline_window`, `app.version_control` ...): a panel port adds fields there and
//!   methods in its own file, without touching `app.rs`.
//! - **Engine.** `app.engine` (`Rc<Engine>`); `app.scene()` / `app.scene_mut()` / `app.db()` borrow the scene and
//!   the asset database. Never hold a borrow across a call into scripts or across another `app` method that
//!   borrows them.
//! - **Editing.** Change the scene, then `app.mark_changed("Label")`: one undo step is committed when the edit
//!   ends (mouse released). Selection: `select`, `toggle_select`, `range_select`, `selected_object`,
//!   `selected_objects`. Play mode: `enter_play`, `exit_play`, `toggle_play`.
//! - **Windows.** A dockable window is `app.dock_window(name, default_size, |a| &mut a.show.flag, |app| ...)` (C++
//!   `DockBegin` + `gui::End`); its content is usually a toolkit window: `app.toolkit_window(name, |form, app|
//!   build, uss, height, width)` builds a [`form::Form`] once and syncs and draws it every frame. Modals:
//!   `app.toolkit_modal(title, size, build)`. Popups: `app.open_menu(|app| menu code, pos)`,
//!   `app.open_popup_form(build, pos, width)`, `app.open_search_list(items, pick, pos, width)`.
//! - **Forms.** `Form<EditorApp>` getters and per-frame code receive `&mut EditorApp` in `sync`; clicks and edits
//!   are queued and run with `&mut EditorApp` after the panel is drawn (`form.btn("Play", |app| app.enter_play(),
//!   "")`, `form.bool_at("Grid", |app| &mut app.show_grid)`). Raw toolkit callbacks queue work with
//!   `form.callback(...)`, `form.queue()` or [`app::defer`].
//! - **Immediate mode.** Inspector-style code uses [`imtk::ui`] inside a pass (`form.imgui(|app| ...)`,
//!   `imtk::ui::pass`), with Dear ImGui-shaped calls (`ui::checkbox("Static", &mut v)`).
//! - **Menus.** Menu code uses [`menu`] (`begin_menu`, `menu_item`, `menu_item_toggle`, `separator`); it is
//!   recorded and replayed by `app.open_menu` and the main menu bar.
//! - **Commands.** `app.add_command(id, context, "Ctrl+K", |app| ...)`, `app.run_command(id)`,
//!   `app.shortcut_text(id)`.
//! - **Automation.** Panel-specific `--test-script` commands go to the module's `*_test_command(&mut self, c)`
//!   hook (called by `EditorApp::panel_test_command`).
//! - **Between panel modules.** Functions one panel module calls in another (the Inspector calling
//!   `draw_tilemap_inspector`, the Project window calling `create_shader_graph_asset`, the Scene view calling
//!   `tilemap_scene_tool` ...) already exist as stubs with their final signatures in the owning module ("Entry
//!   points other modules call"), so modules can be ported independently. Shared form helpers:
//!   `app.asset_field(form, ...)`, `app.scene_object_field(form, ...)` (`panels::settings_uitk`).
//!
//! # Deviations from the C++ editor
//!
//! - Native file / folder dialogs and message boxes go through `rfd` ([`platform`]); a headless editor shows none
//!   (pickers return None, message boxes log and answer their default, No / Cancel).
//! - Forms bind through lenses and a deferred queue (see above); `Form::rebuilding` blocks are built at the next
//!   sync instead of immediately; list rows are bound in `sync` / `apply` (a newly scrolled-in row shows its data
//!   one frame later).
//! - The window layer, dock manager, menu adapter, immediate-mode GUI and tooltip layer keep their state per
//!   thread (C++ process-wide statics).

// Callbacks over the editor (`Rc<dyn Fn(&mut EditorApp, ...)>`) are spelled out where they are stored.
#![allow(clippy::type_complexity)]

pub mod app;
pub mod asset_ops;
pub mod automation;
pub mod component_ops;
pub mod dock;
pub mod edit;
pub mod form;
pub mod frame;
pub mod gui;
pub mod host;
pub mod icons;
pub mod imtk;
pub mod layouts;
pub mod menu;
pub mod menus;
pub mod panels;
pub mod platform;
pub mod progress;
pub mod remote;
pub mod search;
pub mod shell;
pub mod shortcuts;
pub mod stages;
pub mod tasks;
pub mod theme;
pub mod undo;
pub mod windows;

pub use app::{Args, EditorApp, main_with_args};

/// JSON as `nlohmann::json::dump(indent)` writes it (`indent` spaces per level, ": " after keys; no trailing
/// newline). Floats use the shortest representation that round-trips, as nlohmann does.
pub fn json_dump(j: &zengine_core::Json, indent: usize) -> String {
    fn write(out: &mut String, j: &zengine_core::Json, indent: usize, depth: usize) {
        use zengine_core::Json;
        let pad = |out: &mut String, d: usize| out.extend(std::iter::repeat_n(' ', indent * d));
        match j {
            Json::Array(a) if !a.is_empty() => {
                out.push_str("[\n");
                for (i, v) in a.iter().enumerate() {
                    pad(out, depth + 1);
                    write(out, v, indent, depth + 1);
                    out.push_str(if i + 1 < a.len() { ",\n" } else { "\n" });
                }
                pad(out, depth);
                out.push(']');
            }
            Json::Object(o) if !o.is_empty() => {
                out.push_str("{\n");
                for (i, (k, v)) in o.iter().enumerate() {
                    pad(out, depth + 1);
                    out.push_str(&serde_json::to_string(k).unwrap_or_default());
                    out.push_str(": ");
                    write(out, v, indent, depth + 1);
                    out.push_str(if i + 1 < o.len() { ",\n" } else { "\n" });
                }
                pad(out, depth);
                out.push('}');
            }
            other => out.push_str(&serde_json::to_string(other).unwrap_or_else(|_| "null".into())),
        }
    }
    let mut out = String::new();
    write(&mut out, j, indent, 0);
    out
}
