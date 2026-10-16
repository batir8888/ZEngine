//! C# editor extensions (C++ `EditorScripting.cpp`, 1342 lines): the editor API of managed code (EditorService
//! calls from C#), `[MenuItem]` menus and shortcuts, EditorWindow script windows (UI Toolkit roots with IMGUI
//! containers running OnGUI through `imtk::call`), custom inspectors, scene GUI and handles, gizmos, `[EditorTool]`
//! classes, `[SettingsProvider]` pages, `[Shortcut]` commands, script window persistence, `--execute-method` batch.
//!
//! STUB. To port: `InstallEditorHooks`, `EditorService`, `RefreshScriptMenus` (fills `EditorApp::script_menus`),
//! `DrawScriptMenuItems`, `DrawScriptTopMenus`, `HandleScriptShortcuts`, `InvokeScriptMenu`,
//! `RunPendingScriptMenus` (runs `EditorApp::pending_menu`), `UpdateScriptWindows`, `ScriptWindowRoot`,
//! `RunToolkitGui`, `HasManagedInspector`, `DrawManagedInspector`, `ApplyScriptChanges`, `UpdateScriptGizmos`,
//! `DrawSceneHandles`, `BeginScriptGuiPass`, `EndScriptGuiPass`, `DrawGizmoMenu`, `LoadGizmoSettings`,
//! `SaveGizmoSettings`, `DrawScriptWindowMenu`, `SaveScriptWindows`, `RestoreScriptWindows`, `RefreshScriptExtras`,
//! `RefreshCustomTools`, `CustomToolAvailable`, `SetCustomTool`, `RunExecuteMethodBatch`; C++ members
//! `scriptMenus_` (`EditorApp::script_menus`), `scriptMenusGen_`, `pendingMenu_` (`EditorApp::pending_menu`),
//! `scriptWindows_`, `scriptWindowPanels_`, `scriptWindowCmd_`, `gizmoCats_`, `gizmoTypes_`, `sceneGui*`,
//! `managedInspector_`, `customTools_`, `scriptSettings_`, `scriptExtrasGen_`, `pendingPlay_`, `progress_`,
//! `progressText_`.

use prism_core::log_error;

use crate::app::EditorApp;
use crate::menu;
use prism_core::{Json, ObjectId};

/// A custom tool (`[EditorTool]` class).
#[derive(Clone, Debug, Default)]
pub struct CustomTool {
    pub type_name: String,
    pub name: String,
    pub target: String,
}

#[derive(Default)]
pub struct State {
    pub custom_tools: Vec<CustomTool>,
}

impl EditorApp {
    /// Installs the editor API for managed code (before scripts load: `[InitializeOnLoad]` code may use it).
    pub fn install_editor_hooks(&mut self) {}

    /// Refreshes `script_menus` from the scripts when their code changed.
    pub fn refresh_script_menus(&mut self) {}

    /// `[SettingsProvider]` pages and `[Shortcut]` commands from scripts.
    pub fn refresh_script_extras(&mut self) {}

    /// `[MenuItem]` entries below `prefix` ("Tools/", "CONTEXT/Rigidbody/") as menu adapter items. True when any
    /// was drawn.
    pub fn draw_script_menu_items(&mut self, prefix: &str, _context_component: u32, separator_first: bool) -> bool {
        let items: Vec<(String, String)> = self
            .script_menus
            .iter()
            .filter_map(|m| m.path.strip_prefix(prefix).map(|rest| (rest.to_string(), m.path.clone())))
            .collect();
        if items.is_empty() {
            return false;
        }
        if separator_first {
            menu::separator();
        }
        for (label, path) in items {
            if menu::menu_item(&label, None, false, true) {
                self.pending_menu.push((path, 0));
            }
        }
        true
    }

    /// Top-level menus added by scripts ("Tools", ...).
    pub fn draw_script_top_menus(&mut self) {}

    /// Window > (script windows).
    pub fn draw_script_window_menu(&mut self) {}

    /// Script windows (EditorWindow) and the pending `[MenuItem]` invocations.
    pub fn update_script_windows(&mut self) {
        self.pending_menu.clear();
    }

    pub fn update_script_gizmos(&mut self) {}
    pub fn save_script_windows(&mut self) {}
    pub fn restore_script_windows(&mut self) {}
    pub fn load_gizmo_settings(&mut self) {}

    pub fn refresh_custom_tools(&mut self) {}

    pub fn custom_tool_available(&self, type_name: &str) -> bool {
        self.editor_scripting.custom_tools.iter().any(|t| t.type_name == type_name)
    }

    /// Activates an `[EditorTool]` class (Tool::Custom).
    pub fn set_custom_tool(&mut self, type_name: &str) {
        if self.tool != crate::app::Tool::Custom {
            self.previous_tool = self.tool;
        }
        self.custom_tool = type_name.to_string();
        self.tool = crate::app::Tool::Custom;
    }

    /// `--execute-method Namespace.Class.Method`: runs a static method of the project's editor code and exits
    /// with EditorApplication.Exit's code.
    pub fn run_execute_method_batch(&mut self, _project: &std::path::Path) -> i32 {
        log_error!("--execute-method is not ported to Rust yet");
        3
    }
}

/// Entry points other modules call (Inspector, Scene view, UI Builder).
impl EditorApp {
    /// A `[CustomEditor]` exists for the script class.
    pub fn has_managed_inspector(&mut self, _script_type: &str) -> bool {
        false
    }

    /// The managed inspector of a ScriptComponent (immediate-mode items of an Inspector pass).
    pub fn draw_managed_inspector(&mut self, _script: ObjectId) {}

    /// Field changes made by managed code (SerializedObject.ApplyModifiedProperties).
    pub fn apply_script_changes(&mut self, _changes: &Json) {}

    /// Starts / ends the script GUI pass of a frame (OnSceneGUI, Handles).
    pub fn begin_script_gui_pass(&mut self) {}
    pub fn end_script_gui_pass(&mut self) {}

    /// Invokes a `[MenuItem]` by path (context: the component of a CONTEXT/ menu): true when it ran.
    pub fn invoke_script_menu(&mut self, _path: &str, _context_component: u32) -> bool {
        false
    }
}
