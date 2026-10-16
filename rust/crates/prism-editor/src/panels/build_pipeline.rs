//! Player builds (C++ `BuildPipeline.cpp`, 363 lines, and `BuildReport` of EditorApp.h): copying the player, the
//! managed assemblies and the project's assets and scenes into an output folder, the build report
//! (Library/LastBuildReport.json), the Build Settings window.
//!
//! STUB. To port: `BuildPlayer`, `RunBuild`, `DrawBuildWindow`, `BuildReport::ToJson` / `FromJson`; C++ members
//! `showBuild_` (`EditorApp::show.build`), `lastBuildLoaded_`, `lastBuild_`, `lastBuildExe_`.

use std::path::{Path, PathBuf};

use prism_math::Vec2;

use crate::app::EditorApp;

/// Result of a player build (also saved to Library/LastBuildReport.json).
#[derive(Clone, Debug, Default)]
pub struct BuildReport {
    pub success: bool,
    pub development: bool,
    pub error: String,
    pub output_path: String,
    pub time: String,
    /// "WindowsStandalone64" | "LinuxStandalone64".
    pub platform: String,
    pub scenes: Vec<String>,
    pub warnings: Vec<String>,
    /// (name, milliseconds).
    pub steps: Vec<(String, f64)>,
    /// (path, category, size), largest first.
    pub files: Vec<(String, String, u64)>,
    pub total_size: u64,
    pub total_ms: f64,
    pub copied: i32,
    pub skipped: i32,
    pub removed: i32,
}

#[derive(Default)]
pub struct State {
    pub last_build: BuildReport,
    pub last_build_loaded: bool,
    /// The executable of the last successful build (Build And Run starts it).
    pub last_build_exe: PathBuf,
}

impl EditorApp {
    /// Builds the player into `out_dir`: (success, message). Stub: not available yet.
    pub fn build_player(&mut self, out_dir: &Path) -> (bool, String) {
        (false, format!("Player builds are not ported to Rust yet (output: {})", out_dir.display()))
    }

    pub fn draw_build_window(&mut self) {
        self.dock_window(
            "Build Settings",
            Vec2::new(560.0, 480.0),
            |a| &mut a.show.build,
            |app| app.placeholder_content("Build Settings"),
        );
    }
}
