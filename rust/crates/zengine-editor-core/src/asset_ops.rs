//! Asset operations (C++ `AssetOps.cpp`, FR-AST-10, FR-AST-12): dependencies and references (project and open
//! scene), reimport, export / import of asset packages. The windows' content is built by `asset_tools_uitk`.

use std::path::{Path, PathBuf};

use zengine_assets::PackageItem;
use zengine_core::ObjectId;
use zengine_math::Vec2;

use crate::app::EditorApp;

/// The results of a references / dependencies query (the References window).
#[derive(Clone, Debug, Default)]
pub struct RefResults {
    pub title: String,
    pub assets: Vec<String>,
    pub objects: Vec<ObjectId>,
}

#[derive(Clone, Debug)]
pub struct ExportItem {
    pub path: String,
    pub selected: bool,
    /// Added as a dependency of a selected item.
    pub dependency: bool,
}

/// State of the References, Export Package and Import Package windows.
#[derive(Default)]
pub struct AssetOpsState {
    pub ref_results: RefResults,
    pub export_items: Vec<ExportItem>,
    pub export_include_deps: bool,
    pub export_path: String,
    pub import_items: Vec<PackageItem>,
    pub import_package_path: PathBuf,
}

impl EditorApp {
    pub fn show_asset_dependencies(&mut self, path: &str) {
        let deps = self.db().dependencies(path, true);
        self.asset_ops.ref_results =
            RefResults { title: format!("Dependencies of {path}"), assets: deps, objects: Vec::new() };
        self.show.references = true;
    }

    /// Assets referencing `path` (`in_scene`: objects of the open scene referencing it).
    pub fn show_asset_references(&mut self, path: &str, in_scene: bool) {
        let mut r = RefResults::default();
        if !in_scene {
            r.title = format!("Assets referencing {path}");
            r.assets = self.db().find_references(path);
        } else {
            r.title = format!("Objects in the scene referencing {path}");
            let guid = self.db().find_by_path(path).map(|rec| rec.guid.to_string());
            if let Some(guid) = guid {
                let doc = self.scene_snapshot();
                for o in doc.get("objects").and_then(|o| o.as_array()).into_iter().flatten() {
                    if o.to_string().contains(&guid) {
                        r.objects.push(o.get("id").and_then(|v| v.as_u64()).unwrap_or(0) as ObjectId);
                    }
                }
            }
        }
        self.asset_ops.ref_results = r;
        self.show.references = true;
    }

    pub fn draw_references_window(&mut self) {
        self.dock_window(
            "References",
            Vec2::new(460.0, 320.0),
            |a| &mut a.show.references,
            |app| {
                app.toolkit_window("References", |f, app| app.build_references_ui(f), None, 0.0, 0.0);
            },
        );
    }

    pub fn reimport_asset(&mut self, path: &str) {
        let guid = self.db().find_by_path(path).map(|r| r.guid.to_string());
        if let Some(g) = guid {
            self.db().invalidate_asset(&g);
            self.set_status(&format!("Reimported {path}"), 0);
        }
    }

    // ------------------------------------------------------------------ packages

    /// The Export Package window for `roots` (files, or every file below folders).
    pub fn open_export_package(&mut self, roots: &[String]) {
        let mut files = Vec::new();
        {
            let db = self.db();
            for r in roots {
                let Some(rec) = db.find_by_path(r) else { continue };
                if rec.is_folder {
                    let prefix = format!("{r}/");
                    files.extend(
                        db.all().iter().filter(|a| !a.is_folder && a.path.starts_with(&prefix)).map(|a| a.path.clone()),
                    );
                } else {
                    files.push(r.clone());
                }
            }
        }
        files.sort();
        files.dedup();
        self.asset_ops.export_items =
            files.into_iter().map(|path| ExportItem { path, selected: true, dependency: false }).collect();
        self.asset_ops.export_include_deps = true;
        self.refresh_export_dependencies();
        let name = roots
            .first()
            .and_then(|r| Path::new(r).file_stem())
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "Package".into());
        self.asset_ops.export_path =
            self.project_root.join(format!("{name}.zenginepackage")).to_string_lossy().into_owned();
        self.show.export_package = true;
    }

    /// Re-adds the dependencies of the selected items (when included).
    pub fn refresh_export_dependencies(&mut self) {
        self.asset_ops.export_items.retain(|e| !e.dependency);
        if !self.asset_ops.export_include_deps {
            return;
        }
        let paths: Vec<String> = self.asset_ops.export_items.iter().map(|e| e.path.clone()).collect();
        let mut deps: Vec<String> = {
            let mut db = self.db();
            paths.iter().flat_map(|p| db.dependencies(p, true)).collect()
        };
        deps.sort();
        deps.dedup();
        for d in deps {
            if !self.asset_ops.export_items.iter().any(|e| e.path == d) {
                self.asset_ops.export_items.push(ExportItem { path: d, selected: true, dependency: true });
            }
        }
    }

    pub fn draw_export_package(&mut self) {
        self.dock_window(
            "Export Package",
            Vec2::new(520.0, 420.0),
            |a| &mut a.show.export_package,
            |app| {
                app.toolkit_window("Export Package", |f, app| app.build_export_package_ui(f), None, 0.0, 0.0);
            },
        );
    }

    pub fn open_import_package(&mut self, file: &Path) {
        let read = self.db().read_package(file);
        match read {
            Ok(items) => {
                self.asset_ops.import_items = items;
                self.asset_ops.import_package_path = file.to_path_buf();
                self.show.import_package = true;
            }
            Err(e) => {
                self.asset_ops.import_items.clear();
                self.set_status(&format!("Cannot import package: {e}"), 2);
            }
        }
    }

    pub fn draw_import_package(&mut self) {
        self.dock_window(
            "Import Package",
            Vec2::new(520.0, 420.0),
            |a| &mut a.show.import_package,
            |app| {
                app.toolkit_window("Import Package", |f, app| app.build_import_package_ui(f), None, 0.0, 0.0);
            },
        );
    }
}
