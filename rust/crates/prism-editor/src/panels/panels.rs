//! Hierarchy, Inspector, Project and Console windows and their shared helpers (C++ `Panels.cpp`, 1492 lines).
//!
//! STUB. To port: `DrawHierarchy`, `DrawInspector`, `DrawProject`, `DrawConsole` (the dock windows; their content
//! is in `hierarchy_uitk`, `inspector_uitk`, `project_uitk`, `console_uitk`), `DrawHierarchyContextItems`,
//! `DrawHierarchyCreateItems`, `DropOnHierarchyObject`, `DrawProjectCreateItems`, `DrawAssetContextItems`,
//! `DrawProjectBackgroundItems`, `OpenAsset`, `RenameAsset`, `MoveAssetToFolder`, `ImportExternalFiles`,
//! `ScriptLocationIn`, `DrawScriptInspector`, `DrawAssemblyDefinitionInspector`, `DrawScriptTemplateMenu`,
//! `DrawAssetInspector`, `DrawModelImportInspector`, `DrawLODGroupInspector`, `DrawComponentMenuItems`,
//! `HasComponentExtras`, `DrawComponentExtras`, `AssetPicker`, `AssetPickerEntries`, `AssetDisplayName`,
//! `AssetTypeForPicker`, `LayerMaskPicker`, `AddComponentByName`, `PingAsset`, `PingObject`.
//! C++ members: `asmdefPath_`, `asmdefDoc_`, `texSettings*`, `modelSettings*`, `hierarchyFilter_`,
//! `projectFilter_`, `tileSize_`, `logCache_`, `showInfo_` ... (console filters), `inspectorOverrides_`.

use std::path::PathBuf;

use prism_math::Vec2;

use crate::app::EditorApp;
use crate::menu;

#[derive(Default)]
pub struct State {}

impl EditorApp {
    pub fn draw_hierarchy(&mut self) {
        self.dock_window("Hierarchy", Vec2::default(), |a| &mut a.show.hierarchy, |app| app.draw_uitk_hierarchy());
    }

    pub fn draw_inspector(&mut self) {
        self.dock_window("Inspector", Vec2::default(), |a| &mut a.show.inspector, |app| app.draw_uitk_inspector());
    }

    pub fn draw_project(&mut self) {
        self.dock_window("Project", Vec2::default(), |a| &mut a.show.project, |app| app.draw_uitk_project());
    }

    pub fn draw_console(&mut self) {
        self.dock_window("Console", Vec2::default(), |a| &mut a.show.console, |app| app.draw_uitk_console());
    }

    /// Files dropped on the window: copied into the folder open in the Project window.
    pub fn import_external_files(&mut self, files: &[PathBuf]) {
        let dest = self.db().absolute_path(&self.current_folder);
        for f in files {
            if let Some(name) = f.file_name() {
                let _ = std::fs::copy(f, dest.join(name));
            }
        }
        self.db().refresh();
    }

    /// The Project window's "+ Create" menu (menu adapter calls).
    pub fn draw_project_create_items(&mut self) {
        let folder = self.current_folder.clone();
        if menu::menu_item("Folder", None, false, true) {
            let mut db = self.db();
            let p = db.unique_path(&folder, "New Folder", "");
            let _ = std::fs::create_dir_all(db.absolute_path(&p));
            db.refresh();
        }
        if menu::menu_item("Material", None, false, true) {
            self.db().create_material_asset(&folder, "New Material");
        }
        if menu::menu_item("C# Script", None, false, true) {
            prism_script::templates::create_script_asset(&mut self.db(), &folder, "NewBehaviour");
        }
    }

    /// Opens an asset (scene, script, prefab ...) as a double click in the Project window does.
    pub fn open_asset(&mut self, path: &str) {
        let ty = self.db().find_by_path(path).map(|r| r.asset_type);
        match ty {
            Some(prism_assets::AssetType::Scene) => self.request_open_scene(path),
            Some(prism_assets::AssetType::Prefab) => self.open_prefab_stage(path),
            Some(prism_assets::AssetType::Script) => {
                let abs = self.db().absolute_path(path);
                self.open_script(&abs, 0);
            }
            _ => self.selected_asset = path.to_string(),
        }
    }

    /// Shows an asset in the Project window (selects it).
    pub fn ping_asset(&mut self, path: &str) {
        if let Some(i) = path.rfind('/') {
            self.current_folder = path[..i].to_string();
        }
        self.selected_asset = path.to_string();
    }

    /// Shows an object in the Hierarchy (selects it).
    pub fn ping_object(&mut self, id: prism_core::ObjectId) {
        self.select(id);
    }
}
