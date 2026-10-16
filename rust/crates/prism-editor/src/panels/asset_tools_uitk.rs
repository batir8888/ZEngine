//! Asset tool windows on UI Toolkit (C++ `AssetToolsUITK.cpp`, 551 lines): Build Settings, References, Export
//! Package, Import Package, Memory Profiler.
//!
//! STUB. To port: `BuildBuildSettingsUI`, `BuildReferencesUI`, `BuildExportPackageUI`, `BuildImportPackageUI`,
//! `BuildMemoryProfilerUI`. The data is in `EditorApp::asset_ops` (`asset_ops.rs`).

use crate::app::EditorApp;
use crate::form::Form;

#[derive(Default)]
pub struct State {}

impl EditorApp {
    /// The References window. Stub: the result list as text.
    pub fn build_references_ui(&mut self, f: &mut Form<EditorApp>) {
        f.begin_scroll("");
        f.rebuilding(
            |a| {
                let r = &a.asset_ops.ref_results;
                format!("{}|{}|{}", r.title, r.assets.len(), r.objects.len())
            },
            |b, a| {
                let r = a.asset_ops.ref_results.clone();
                b.header(&r.title);
                for p in &r.assets {
                    b.text(p, "");
                }
                for id in &r.objects {
                    let name = a.scene().get(*id).map(|g| g.name.clone()).unwrap_or_default();
                    b.text(&name, "");
                }
                if r.assets.is_empty() && r.objects.is_empty() {
                    b.note("Nothing found.");
                }
            },
            "",
        );
        f.end();
    }

    pub fn build_export_package_ui(&mut self, f: &mut Form<EditorApp>) {
        f.begin_box("ed-window");
        f.header("Export Package");
        f.note("This window is not ported to Rust yet.");
        f.end();
    }

    pub fn build_import_package_ui(&mut self, f: &mut Form<EditorApp>) {
        f.begin_box("ed-window");
        f.header("Import Package");
        f.note("This window is not ported to Rust yet.");
        f.end();
    }
}
