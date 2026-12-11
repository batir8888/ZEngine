//! Build pipeline state, report types and forwarding hooks (implementation in `zengine-editor-tools`).

use std::path::{Path, PathBuf};

use serde_json::{Map, json};
use zengine_core::Json;

use crate::app::EditorApp;

#[derive(Clone, Debug, Default)]
pub struct BuildReport {
    pub success: bool,
    pub development: bool,
    pub error: String,
    pub output_path: String,
    pub time: String,
    pub profile: String,
    pub platform: String,
    pub scripting_backend: String,
    pub scenes: Vec<String>,
    pub warnings: Vec<String>,
    pub steps: Vec<(String, f64)>,
    pub files: Vec<(String, String, u64)>,
    pub total_size: u64,
    pub total_ms: f64,
    pub copied: i32,
    pub skipped: i32,
    pub removed: i32,
    pub shader_variants: usize,
    pub stripped_variants: usize,
}

impl BuildReport {
    pub fn to_json(&self) -> Json {
        let steps: Vec<Json> = self.steps.iter().map(|(n, ms)| json!({"name": n, "ms": ms})).collect();
        let mut cats = Map::new();
        let mut files = Vec::new();
        for (path, cat, size) in &self.files {
            files.push(json!({"path": path, "category": cat, "size": size}));
            let prev = cats.get(cat).and_then(Json::as_u64).unwrap_or(0);
            cats.insert(cat.clone(), json!(prev + size));
        }
        json!({
            "success": self.success,
            "error": self.error,
            "outputPath": self.output_path,
            "profile": self.profile,
            "platform": self.platform,
            "scriptingBackend": self.scripting_backend,
            "developmentBuild": self.development,
            "result": if self.success { "Succeeded" } else { "Failed" },
            "scenes": self.scenes,
            "steps": steps,
            "files": files,
            "categories": Json::Object(cats),
            "warnings": self.warnings,
            "totalSize": self.total_size,
            "totalMs": self.total_ms,
            "copied": self.copied,
            "skipped": self.skipped,
            "removed": self.removed,
            "time": self.time,
            "shaderVariants": self.shader_variants,
            "strippedVariants": self.stripped_variants,
        })
    }

    pub fn from_json(j: &Json) -> BuildReport {
        let mut r = BuildReport::default();
        if !j.is_object() {
            return r;
        }
        let s = |k: &str, d: &str| j.get(k).and_then(Json::as_str).unwrap_or(d).to_string();
        let strings = |k: &str| -> Vec<String> {
            j.get(k)
                .and_then(Json::as_array)
                .into_iter()
                .flatten()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect()
        };
        r.success = j.get("success").and_then(Json::as_bool).unwrap_or(false);
        r.error = s("error", "");
        r.output_path = s("outputPath", "");
        r.profile = s("profile", "");
        r.platform = s("platform", "WindowsStandalone64");
        r.scripting_backend = s("scriptingBackend", "CoreCLR");
        r.development = j.get("developmentBuild").and_then(Json::as_bool).unwrap_or(false);
        r.total_size = j.get("totalSize").and_then(Json::as_u64).unwrap_or(0);
        r.total_ms = j.get("totalMs").and_then(Json::as_f64).unwrap_or(0.0);
        let int = |k: &str| j.get(k).and_then(Json::as_i64).unwrap_or(0) as i32;
        r.copied = int("copied");
        r.skipped = int("skipped");
        r.removed = int("removed");
        r.shader_variants = int("shaderVariants") as usize;
        r.stripped_variants = int("strippedVariants") as usize;
        r.time = s("time", "");
        r.scenes = strings("scenes");
        r.steps.extend(j.get("steps").and_then(Json::as_array).into_iter().flatten().map(|st| {
            (
                st.get("name").and_then(Json::as_str).unwrap_or("").to_string(),
                st.get("ms").and_then(Json::as_f64).unwrap_or(0.0),
            )
        }));
        r.files.extend(j.get("files").and_then(Json::as_array).into_iter().flatten().map(|f| {
            (
                f.get("path").and_then(Json::as_str).unwrap_or("").to_string(),
                f.get("category").and_then(Json::as_str).unwrap_or("").to_string(),
                f.get("size").and_then(Json::as_u64).unwrap_or(0),
            )
        }));
        r.warnings = strings("warnings");
        r
    }
}

/// The error of a build the user cancelled.
pub const BUILD_CANCELLED: &str = "Build cancelled";

#[derive(Default)]
pub struct State {
    pub last_build: BuildReport,
    pub last_build_loaded: bool,
    pub last_build_exe: PathBuf,
    pub requested: Option<Box<dyn FnOnce(&mut EditorApp)>>,
}

pub fn player_file_name() -> &'static str {
    Target::host().player_file_name()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    Windows,
    Linux,
    Web,
}

impl Target {
    pub fn host() -> Target {
        if cfg!(windows) { Target::Windows } else { Target::Linux }
    }
    pub fn from_index(i: i32) -> Target {
        match i {
            0 => Target::Windows,
            1 => Target::Linux,
            2 => Target::Web,
            _ => Target::host(),
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Target::Windows => "Windows",
            Target::Linux => "Linux",
            Target::Web => "Web",
        }
    }
    pub fn platform(self) -> &'static str {
        match self {
            Target::Windows => "WindowsStandalone64",
            Target::Linux => "LinuxStandalone64",
            Target::Web => "WebGL",
        }
    }
    pub fn rid(self) -> &'static str {
        let arm = self == Target::host() && cfg!(target_arch = "aarch64");
        match (self, arm) {
            (Target::Web, _) => "web",
            (Target::Windows, false) => "win-x64",
            (Target::Windows, true) => "win-arm64",
            (Target::Linux, false) => "linux-x64",
            (Target::Linux, true) => "linux-arm64",
        }
    }
    pub fn dxc_arch(self) -> &'static str {
        if self.rid().ends_with("arm64") { "arm64" } else { "x64" }
    }
    pub fn player_file_name(self) -> &'static str {
        match self {
            Target::Windows => "zengine-player.exe",
            Target::Linux => "zengine-player",
            Target::Web => "zengine-player.js",
        }
    }
}

impl EditorApp {
    pub fn run_build(&mut self, out_dir: &Path, development: bool) -> BuildReport {
        (crate::hooks::get().tools.run_build)(self, out_dir, development)
    }
    pub fn run_last_build(&mut self) -> bool {
        (crate::hooks::get().tools.run_last_build)(self)
    }
    pub fn build_player(&mut self, out_dir: &Path) -> (bool, String) {
        (crate::hooks::get().tools.build_player)(self, out_dir)
    }
    pub fn request_build(&mut self, run: bool) {
        (crate::hooks::get().tools.request_build)(self, run);
    }
    pub fn run_requested_build(&mut self) {
        (crate::hooks::get().tools.run_requested_build)(self);
    }
    pub fn request_build_from_dialog(&mut self) {
        (crate::hooks::get().tools.request_build_from_dialog)(self);
    }
    pub fn build_from_dialog(&mut self) {
        (crate::hooks::get().tools.build_from_dialog)(self);
    }
    pub fn draw_build_window(&mut self) {
        (crate::hooks::get().tools.draw_build_window)(self);
    }
}
