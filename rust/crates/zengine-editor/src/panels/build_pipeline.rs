//! Player builds (C++ `BuildPipeline.cpp`, 363 lines, and `BuildReport` of EditorApp.h; FR-BLD-01, 07, 09, 10,
//! 11): the Rust player (`zengine-player`, from the editor's folder), the managed runtime, the shader compiler, the
//! project's content and the player script assemblies copied into an output folder, incrementally; the build report
//! (Library/LastBuildReport.json); the Build Settings window (its content is `build_build_settings_ui` in
//! `asset_tools_uitk`).
//!
//! Layout of a build: `<Product>[.exe]` (the player), `managed/`, `dotnet/` (the .NET runtime, so players need no
//! .NET install), `dxc/` (development builds only: the shader compiler, for shaders the build did not precompile),
//! `fonts/` (when the editor has one), `Assets/`, `Packages/<name>/`, `Library/Imported/`,
//! `Library/ShaderCache/` (the precompiled shaders: built-in programs, the variants the materials use, compute
//! kernels), `Library/ScriptAssemblies/`, `ProjectSettings/ProjectSettings.json`, and `boot.json`
//! (`{"server": true}`) for a dedicated server build. The player runs the build folder as its project.
//!
//! Deviations: building for another OS than the host is not supported (the C++ editor took a prebuilt player from
//! `Players/<platform>/`).

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::{Instant, SystemTime};

use serde_json::{Map, json};
use zengine_assets::AssetType;
use zengine_core::{Json, log, log_error, log_info};
use zengine_math::Vec2;

use crate::app::{Dialog, EditorApp};
use crate::platform;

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
    /// Shader variants precompiled, and those left out (shader_feature keywords no material enables).
    pub shader_variants: usize,
    pub stripped_variants: usize,
}

impl BuildReport {
    /// The report file's content (C++ `BuildReport::ToJson`, same keys and order).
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
            "platform": self.platform,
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
        r.platform = s("platform", "WindowsStandalone64");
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

#[derive(Default)]
pub struct State {
    pub last_build: BuildReport,
    pub last_build_loaded: bool,
    /// The executable of the last successful build (Build And Run starts it).
    pub last_build_exe: PathBuf,
}

/// The player executable's file name on this platform.
pub fn player_file_name() -> &'static str {
    if cfg!(windows) { "zengine-player.exe" } else { "zengine-player" }
}

/// The report category of a file of the build (C++ `Category`).
fn category(rel: &str) -> &'static str {
    let p = Path::new(rel);
    let e = p.extension().map(|e| format!(".{}", e.to_string_lossy().to_lowercase())).unwrap_or_default();
    let top = rel.split('/').next().unwrap_or("");
    match e.as_str() {
        ".meta" => return "Metadata",
        _ if rel.starts_with("Library/ShaderCache/") => return "Shaders",
        _ if top == "Library" => return "Scripts",
        _ if matches!(top, "managed" | "dotnet" | "fonts" | "dxc") || e == ".exe" => return "Engine",
        _ if top == "ProjectSettings" => return "Settings",
        _ => {}
    }
    match e.as_str() {
        ".scene" => "Scenes",
        ".prefab" => "Prefabs",
        ".png" | ".jpg" | ".jpeg" | ".tga" | ".bmp" | ".hdr" => "Textures",
        ".gltf" | ".glb" | ".fbx" | ".obj" | ".bin" => "Models",
        ".wav" | ".mp3" | ".flac" | ".ogg" => "Audio",
        ".mat" => "Materials",
        ".anim" | ".controller" => "Animation",
        ".ttf" | ".otf" => "Fonts",
        _ => "Other",
    }
}

/// Copies when the destination is missing or differs (size or time); keeps the source's time so later builds can
/// skip it (C++ `SyncFile`).
fn sync_file(src: &Path, dst: &Path, r: &mut BuildReport) -> bool {
    let src_meta = std::fs::metadata(src).ok();
    let src_time = src_meta.as_ref().and_then(|m| m.modified().ok());
    let src_size = src_meta.as_ref().map_or(0, |m| m.len());
    if let Ok(d) = std::fs::metadata(dst)
        && d.len() == src_size
        && d.modified().ok() == src_time
        && src_time.is_some()
    {
        r.skipped += 1;
        return true;
    }
    if let Some(dir) = dst.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Err(e) = std::fs::copy(src, dst) {
        r.warnings.push(format!("Cannot copy {}: {e}", src.display()));
        return false;
    }
    if let Some(t) = src_time
        && let Ok(f) = std::fs::OpenOptions::new().write(true).open(dst)
    {
        let _ = f.set_modified(t);
    }
    r.copied += 1;
    true
}

/// Every file below `dir` (recursively); the error that stopped the walk, if any.
fn walk_files(dir: &Path) -> (Vec<PathBuf>, Option<String>) {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let rd = match std::fs::read_dir(&d) {
            Ok(rd) => rd,
            Err(e) if d == dir && e.kind() == std::io::ErrorKind::NotFound => return (out, None),
            Err(e) => return (out, Some(e.to_string())),
        };
        let mut entries: Vec<PathBuf> = rd.filter_map(|e| e.ok().map(|e| e.path())).collect();
        entries.sort();
        for p in entries.into_iter().rev() {
            if p.is_dir() {
                stack.push(p);
            } else if p.is_file() {
                out.push(p);
            }
        }
    }
    out.sort();
    (out, None)
}

/// `p` relative to `base` with '/' separators.
fn rel_path(p: &Path, base: &Path) -> String {
    p.strip_prefix(base).unwrap_or(p).to_string_lossy().replace('\\', "/")
}

/// The extension of a file, or of the asset a .meta file belongs to (lowercase, with the dot).
fn inner_ext(p: &Path) -> String {
    let ext = |p: &Path| p.extension().map(|e| format!(".{}", e.to_string_lossy().to_lowercase())).unwrap_or_default();
    let e = ext(p);
    if e == ".meta" { p.file_stem().map(|s| ext(Path::new(s))).unwrap_or_default() } else { e }
}

/// "YYYY-MM-DD HH:MM:SS" (local time).
fn now_text() -> String {
    let secs = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
    platform::local_time_text(secs, "%Y-%m-%d %H:%M:%S")
}

impl EditorApp {
    /// The managed runtime the player gets: `managed/` next to the editor, else `ZENGINE_MANAGED_DIR`.
    fn build_managed_dir(&self) -> PathBuf {
        let local = self.exe_dir.join("managed");
        if local.join("ZEngine.dll").exists() {
            return local;
        }
        let env = zengine_platform::os::get_env("ZENGINE_MANAGED_DIR");
        if !env.is_empty() && Path::new(&env).join("ZEngine.dll").exists() { PathBuf::from(env) } else { local }
    }

    /// The DXC folder copied next to the player: `dxc/` next to the editor, else the installation the renderer
    /// uses (the folder above its `bin`).
    fn build_dxc_dir(&self) -> Option<PathBuf> {
        let local = self.exe_dir.join("dxc");
        if local.is_dir() {
            return Some(local);
        }
        let exe = zengine_render::dxc::dxc_path();
        exe.ancestors()
            .find(|a| a.file_name().is_some_and(|n| n == "bin"))
            .and_then(Path::parent)
            .map(Path::to_path_buf)
    }

    /// Builds the player into `out_dir` (C++ `RunBuild`).
    pub fn run_build(&mut self, out_dir: &Path, development: bool) -> BuildReport {
        let e = self.engine.clone();
        let mut r = BuildReport {
            output_path: out_dir.to_string_lossy().into_owned(),
            development,
            scenes: e.settings().scenes_in_build(),
            time: now_text(),
            ..Default::default()
        };
        let t0 = Instant::now();
        let mut step_start = t0;
        let step = |r: &mut BuildReport, name: &str, start: &mut Instant| {
            let now = Instant::now();
            r.steps.push((name.to_string(), now.duration_since(*start).as_secs_f64() * 1000.0));
            *start = now;
        };
        let fail = |mut r: BuildReport, msg: String| {
            r.success = false;
            r.error = msg;
            r.total_ms = t0.elapsed().as_secs_f64() * 1000.0;
            log_error!("Build failed: {}", r.error);
            r
        };
        if self.prefs.console_clear_on_build {
            log::clear();
        }

        // ---- validate ----
        // The player reads the copied ProjectSettings.json, so Build Settings edits must be on disk first.
        if !e.save_project_settings() {
            r.warnings.push("Could not save ProjectSettings.json; the build may use an outdated scene list".into());
        }
        if r.scenes.is_empty() {
            return fail(r, "No scenes in the build. Add scenes in File > Build Settings.".into());
        }
        for s in r.scenes.clone() {
            let abs = self.db().absolute_path(&s);
            if abs.as_os_str().is_empty() || !abs.exists() {
                return fail(r, format!("Scene in Build Settings does not exist: {s}"));
            }
        }
        // Target platform: --build-target, else the Build Settings choice, else this machine's.
        let host_target = if cfg!(windows) { 0 } else { 1 };
        let mut target = match self.args.build_target.as_str() {
            "windows" => 0,
            "linux" => 1,
            "" => e.settings().build_target,
            other => return fail(r, format!("Unknown build target '{other}' (windows, linux)")),
        };
        if target != 0 && target != 1 {
            target = host_target;
        }
        let linux_target = target == 1;
        r.platform = if linux_target { "LinuxStandalone64" } else { "WindowsStandalone64" }.into();
        if target != host_target {
            return fail(
                r,
                format!(
                    "Building a {} player from {} is not supported. Open the project in the editor on {} and build there.",
                    if linux_target { "Linux" } else { "Windows" },
                    if cfg!(windows) { "Windows" } else { "this platform" },
                    if linux_target { "Linux" } else { "Windows" }
                ),
            );
        }
        let player_exe = self.exe_dir.join(player_file_name());
        if !player_exe.is_file() {
            return fail(
                r,
                format!(
                    "{} was not found next to the editor ({}). Build it with `cargo build -p zengine-player`.",
                    player_file_name(),
                    self.exe_dir.display()
                ),
            );
        }
        if !e.rebuild_scripts() && !e.scripts_ok() {
            let diag = e.script_diagnostics();
            return fail(r, format!("Script compilation failed:\n{diag}"));
        }
        step(&mut r, "Validate and compile editor scripts", &mut step_start);

        // ---- pre-process callbacks ([IPreprocessBuildWithReport]) ----
        let pre = json!({"cmd": "buildCallback", "phase": "pre", "report": r.to_json()});
        let hook = self.with_scripts_renderer(|_| e.scripts().call(&pre));
        if hook.is_object() {
            r.warnings.extend(
                hook.get("messages")
                    .and_then(Json::as_array)
                    .into_iter()
                    .flatten()
                    .map(|m| m.as_str().unwrap_or("").to_string()),
            );
            if !hook.get("ok").and_then(Json::as_bool).unwrap_or(true) {
                let err = hook.get("error").and_then(Json::as_str).unwrap_or("").to_string();
                return fail(r, format!("Build cancelled by a pre-process callback: {err}"));
            }
        }
        step(&mut r, "Pre-process callbacks", &mut step_start);

        if let Err(err) = std::fs::create_dir_all(out_dir) {
            return fail(r, format!("Cannot create output folder: {err}"));
        }
        let mut written: BTreeSet<String> = BTreeSet::new(); // relative paths that belong to this build
        let mut copy_ok = true; // false when a directory walk stopped early
        let mut put = |r: &mut BuildReport, src: &Path, rel: &str| {
            if sync_file(src, &out_dir.join(rel), r) {
                written.insert(rel.to_string());
            }
        };

        // ---- engine ----
        let product: String =
            e.settings().product_name.chars().map(|c| if "\\/:*?\"<>|".contains(c) { '_' } else { c }).collect();
        let exe_name = if linux_target { product.clone() } else { format!("{product}.exe") };
        put(&mut r, &player_exe, &exe_name);
        let server = e.settings().server_build || self.args.server_build;
        if server {
            // The player starts as a dedicated server; graphics-only and audio content is left out.
            let boot = self.project_root.join("Library").join("ServerBoot.json");
            let _ = std::fs::create_dir_all(boot.parent().unwrap_or(Path::new("")));
            let _ = zengine_core::files::write_text_file(&boot, "{\n  \"server\": true\n}\n");
            put(&mut r, &boot, "boot.json");
            r.warnings.push("Dedicated server build: textures, audio clips and fonts are not included".into());
        } else if development {
            // Development builds carry the DirectX Shader Compiler for shaders the build did not precompile (a
            // release player draws with its precompiled variants only).
            match self.build_dxc_dir() {
                Some(dxc) => {
                    // The executable and its libraries: bin/<arch> of the Windows release, bin + lib on Linux
                    // (headers and import libraries stay behind), and the license files.
                    let arch = if cfg!(target_arch = "aarch64") { "arm64" } else { "x64" };
                    let parts: Vec<String> = if dxc.join("bin").join(arch).is_dir() {
                        vec![format!("bin/{arch}")]
                    } else if dxc.join("bin").is_dir() {
                        vec!["bin".into(), "lib".into()]
                    } else {
                        vec![String::new()]
                    };
                    for part in parts {
                        let (files, err) = walk_files(&dxc.join(&part));
                        for f in files {
                            put(&mut r, &f, &format!("dxc/{}", rel_path(&f, &dxc)));
                        }
                        if let Some(err) = err {
                            r.warnings.push(format!("Shader compiler copy incomplete: {err}"));
                        }
                    }
                    for f in std::fs::read_dir(&dxc).into_iter().flatten().filter_map(|x| x.ok().map(|x| x.path())) {
                        let n = f.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                        if f.is_file() && (n.starts_with("LICENSE") || n.starts_with("LICENCE")) {
                            put(&mut r, &f, &format!("dxc/{n}"));
                        }
                    }
                }
                None => r.warnings.push(
                    "The dxc folder (shader compiler) was not found next to the editor; the game will need DXC \
                     installed (ZENGINE_DXC or PATH)"
                        .into(),
                ),
            }
        } else if e.settings().ray_tracing && !linux_target {
            // Ray tracing on DX12: wgpu compiles shaders with DXC's library (ray queries need shader model 6.5).
            let arch = if cfg!(target_arch = "aarch64") { "arm64" } else { "x64" };
            let dxc = self.build_dxc_dir();
            match dxc.as_ref().map(|d| d.join("bin").join(arch)).filter(|b| b.join("dxcompiler.dll").is_file()) {
                Some(bin) => {
                    for n in ["dxcompiler.dll", "dxil.dll"] {
                        if bin.join(n).is_file() {
                            put(&mut r, &bin.join(n), &format!("dxc/bin/{arch}/{n}"));
                        }
                    }
                    let dxc = dxc.expect("found");
                    for f in std::fs::read_dir(&dxc).into_iter().flatten().filter_map(|x| x.ok().map(|x| x.path())) {
                        let n = f.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                        if f.is_file() && (n.starts_with("LICENSE") || n.starts_with("LICENCE")) {
                            put(&mut r, &f, &format!("dxc/{n}"));
                        }
                    }
                }
                None => r.warnings.push(
                    "Ray tracing: DXC's dxcompiler.dll was not found; on DX12 the game runs without ray tracing".into(),
                ),
            }
        }
        let server_skips = |p: &Path| {
            server
                && matches!(
                    inner_ext(p).as_str(),
                    ".png"
                        | ".jpg"
                        | ".jpeg"
                        | ".tga"
                        | ".bmp"
                        | ".hdr"
                        | ".dds"
                        | ".psd"
                        | ".exr"
                        | ".wav"
                        | ".ogg"
                        | ".mp3"
                        | ".flac"
                        | ".ttf"
                        | ".otf"
                )
        };
        let managed = self.build_managed_dir();
        if let Ok(rd) = std::fs::read_dir(&managed) {
            let mut entries: Vec<PathBuf> = rd.filter_map(|x| x.ok().map(|x| x.path())).collect();
            entries.sort();
            for f in entries {
                let n = f.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                if n.starts_with("Microsoft.CodeAnalysis") {
                    continue; // Roslyn is editor-only
                }
                if !development && f.extension().is_some_and(|x| x == "pdb") {
                    continue;
                }
                if f.is_file() {
                    put(&mut r, &f, &format!("managed/{n}"));
                }
            }
        }
        // The .NET runtime goes along in dotnet/: the managed layer is framework-dependent, and players should not
        // have to install .NET for the scripts to run.
        match zengine_script::runtime_bundle_files(&managed) {
            Ok(files) => {
                for (f, rel) in files {
                    put(&mut r, &f, &format!("dotnet/{rel}"));
                }
            }
            Err(err) => r.warnings.push(format!(
                "The .NET runtime was not bundled ({err}); players will need .NET 10 installed for C# scripts"
            )),
        }
        if !server && let Ok(rd) = std::fs::read_dir(self.exe_dir.join("fonts")) {
            for f in rd.filter_map(|x| x.ok().map(|x| x.path())).filter(|p| p.is_file()) {
                let n = f.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                put(&mut r, &f, &format!("fonts/{n}"));
            }
        }
        step(&mut r, "Copy engine", &mut step_start);

        // ---- texture import cache: every texture decoded (and compressed) now, so the player loads ready data ----
        if !server {
            let mut db = self.db();
            let textures: Vec<String> =
                db.all().iter().filter(|x| x.asset_type == AssetType::Texture).map(|x| x.guid.to_string()).collect();
            let decoded = db.import_textures(&textures, false);
            drop(db);
            if decoded > 0 {
                log_info!("Build: imported {decoded} texture(s) into the cache");
            }
            step(&mut r, "Import textures", &mut step_start);

            // ---- shaders: the built-in programs, the variants of the shaders the materials use and the compute
            // kernels, compiled into Library/ShaderCache so that the player does not run DXC for them (the variants
            // of shader_feature keywords no material enables are stripped)
            let staging = self.project_root.join("Library").join("ShaderVariants");
            let mut db = self.db();
            let assets: Vec<(String, AssetType)> =
                db.all().iter().map(|x| (x.guid.to_string(), x.asset_type)).collect();
            let (mut materials, mut shader_refs) = (Vec::new(), Vec::new());
            let (mut compute, mut effects) = (Vec::new(), Vec::new());
            for (guid, ty) in assets {
                match ty {
                    AssetType::Material => materials.extend(db.load_material(&guid)),
                    AssetType::Shader => {
                        let path = db.path_from_ref(&guid);
                        if path.ends_with(".shader") || path.ends_with(".shadergraph") {
                            shader_refs.push(guid);
                        }
                    }
                    AssetType::ComputeShader => compute.push(guid),
                    AssetType::VisualEffect => effects.push(guid),
                    _ => {}
                }
            }
            let shaders =
                zengine_render::precompile::precompile(&mut db, &staging, &materials, &shader_refs, &compute, &effects);
            drop(db);
            // Stages of earlier builds that this one does not use leave the staging folder.
            for f in std::fs::read_dir(&staging).into_iter().flatten().filter_map(|x| x.ok().map(|x| x.path())) {
                if shaders.files.binary_search(&f).is_err() {
                    let _ = std::fs::remove_file(f);
                }
            }
            for f in &shaders.files {
                let name = f.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                put(&mut r, f, &format!("Library/ShaderCache/{name}"));
            }
            let note = if development { "" } else { " (a release build has no shader compiler: not drawn)" };
            r.warnings.extend(shaders.errors.iter().map(|e| format!("Shader{note}: {e}")));
            (r.shader_variants, r.stripped_variants) = (shaders.variants, shaders.stripped);
            log_info!(
                "Build: {} shader stages precompiled ({} variants, {} stripped)",
                shaders.files.len(),
                shaders.variants,
                shaders.stripped
            );
            step(&mut r, "Compile shaders", &mut step_start);
        }

        // ---- content (everything under Assets but script sources and assembly definitions) ----
        let root = self.project_root.clone();
        let is_script = |p: &Path| matches!(inner_ext(p).as_str(), ".cs" | ".asmdef" | ".asmref");
        let (files, err) = walk_files(&root.join("Assets"));
        for f in files {
            if is_script(&f) || server_skips(&f) {
                continue;
            }
            put(&mut r, &f, &rel_path(&f, &root));
        }
        if let Some(err) = err {
            copy_ok = false;
            r.warnings.push(format!("Content copy aborted: {err}"));
        }
        if root.join("Assets.meta").is_file() {
            put(&mut r, &root.join("Assets.meta"), "Assets.meta");
        }
        // Package contents go to Packages/<name>/ (the player finds them there through their package.json).
        for (name, dir) in zengine_project::PackageManager::read_mounts(&root) {
            let (files, err) = walk_files(&dir);
            for f in files {
                let rel = rel_path(&f, &dir);
                if rel.contains("~/") || rel.starts_with('.') {
                    continue; // Samples~, .git, ...
                }
                if is_script(&f) || server_skips(&f) {
                    continue;
                }
                put(&mut r, &f, &format!("Packages/{name}/{rel}"));
            }
            if let Some(err) = err {
                copy_ok = false;
                r.warnings.push(format!("Package copy aborted: {err}"));
            }
        }
        // Artifacts of imported assets (texture cache, ScriptedImporter output): the player loads them as they are.
        let (files, err) = walk_files(&root.join("Library").join("Imported"));
        for f in files {
            if server && f.file_name().is_some_and(|n| n == "texture.ptex") {
                continue; // servers draw nothing
            }
            put(&mut r, &f, &rel_path(&f, &root));
        }
        if let Some(err) = err {
            copy_ok = false;
            r.warnings.push(format!("Imported-asset copy aborted: {err}"));
        }
        put(&mut r, &root.join("ProjectSettings").join("ProjectSettings.json"), "ProjectSettings/ProjectSettings.json");
        // Every scene of the build list must have been copied (or it would be missing in the player).
        for s in r.scenes.clone() {
            if !written.contains(&s.replace('\\', "/")) {
                return fail(r, format!("Scene was not copied into the build: {s}"));
            }
        }
        step(&mut r, "Copy content", &mut step_start);

        // ---- scripts for the player (no ZENGINE_EDITOR, editor-only assemblies left out, optimized) ----
        if e.script_assembly_path().exists() && e.scripts().ready() {
            let scripts_out = out_dir.join("Library").join("ScriptAssemblies");
            let _ = std::fs::create_dir_all(&scripts_out);
            let mut defines = e.settings().scripting_define_list();
            if development {
                defines.push("DEVELOPMENT_BUILD".into());
            }
            if server {
                defines.push("ZENGINE_SERVER".into());
            }
            match e.scripts().compile_project(&root, &scripts_out, &r.platform, &defines) {
                Err(diag) => return fail(r, format!("Script compilation for the player failed:\n{diag}")),
                Ok(diag) if !diag.is_empty() => r.warnings.push(diag),
                Ok(_) => {}
            }
            if let Ok(rd) = std::fs::read_dir(&scripts_out) {
                for f in rd.filter_map(|x| x.ok().map(|x| x.path())) {
                    if !development && f.extension().is_some_and(|x| x == "pdb") {
                        let _ = std::fs::remove_file(&f);
                        continue;
                    }
                    let n = f.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                    written.insert(format!("Library/ScriptAssemblies/{n}"));
                }
            }
        }
        step(&mut r, "Compile player scripts", &mut step_start);

        // ---- incremental: files of earlier builds that are not part of this one are removed (Logs stay) ----
        // Skipped when a copy walk stopped early: files of the previous build may still be valid.
        if copy_ok {
            let (files, _) = walk_files(out_dir);
            for f in files {
                let key = rel_path(&f, out_dir);
                if key.starts_with("Logs/") || written.contains(&key) {
                    continue;
                }
                if std::fs::remove_file(&f).is_ok() {
                    r.removed += 1;
                }
            }
        }
        // File list for the report.
        for rel in &written {
            let Ok(m) = std::fs::metadata(out_dir.join(rel)) else { continue };
            r.files.push((rel.clone(), category(rel).to_string(), m.len()));
            r.total_size += m.len();
        }
        r.files.sort_by_key(|f| std::cmp::Reverse(f.2));
        step(&mut r, "Finalize", &mut step_start);

        r.success = true;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            for p in [out_dir.join(&exe_name), out_dir.join("dxc").join("bin").join("dxc")] {
                if let Ok(m) = std::fs::metadata(&p) {
                    let mut perm = m.permissions();
                    perm.set_mode(perm.mode() | 0o111);
                    let _ = std::fs::set_permissions(&p, perm);
                }
            }
        }
        // "Build And Run" starts the game.
        self.build_pipeline.last_build_exe = out_dir.join(&exe_name);

        // ---- post-process callbacks ([IPostprocessBuildWithReport]) ----
        let post = json!({"cmd": "buildCallback", "phase": "post", "report": r.to_json()});
        let hook = self.with_scripts_renderer(|_| e.scripts().call(&post));
        if hook.is_object() {
            r.warnings.extend(
                hook.get("messages")
                    .and_then(Json::as_array)
                    .into_iter()
                    .flatten()
                    .map(|m| m.as_str().unwrap_or("").to_string()),
            );
        }
        step(&mut r, "Post-process callbacks", &mut step_start);
        r.total_ms = t0.elapsed().as_secs_f64() * 1000.0;
        log_info!(
            "Build succeeded: {} files ({} copied, {} up to date, {} removed), {:.1} MB in {:.0} ms",
            r.files.len(),
            r.copied,
            r.skipped,
            r.removed,
            r.total_size as f64 / (1024.0 * 1024.0),
            r.total_ms
        );
        r
    }

    /// Builds the player into `out_dir`: (success, message). The report is kept and saved to
    /// Library/LastBuildReport.json.
    pub fn build_player(&mut self, out_dir: &Path) -> (bool, String) {
        let development = self.engine.settings().development_build || self.args.development_build;
        let report = self.run_build(out_dir, development);
        let lib = self.project_root.join("Library");
        let _ = std::fs::create_dir_all(&lib);
        let _ = zengine_core::files::write_text_file(
            lib.join("LastBuildReport.json"),
            &crate::json_dump(&report.to_json(), 2),
        );
        self.build_pipeline.last_build = report;
        self.build_pipeline.last_build_loaded = true;
        let r = &self.build_pipeline.last_build;
        if !r.success {
            return (false, r.error.clone());
        }
        let msg = format!(
            "Build succeeded:\n{}\n\n{} files, {:.1} MB, {} scene(s) in the build\n{} copied, {} up to date, {} removed",
            out_dir.display(),
            r.files.len(),
            r.total_size as f64 / (1024.0 * 1024.0),
            r.scenes.len(),
            r.copied,
            r.skipped,
            r.removed
        );
        (true, msg)
    }

    /// The Build Player dialog's Build button: builds into `path_buf` and shows the result in the dialog.
    pub fn build_from_dialog(&mut self) {
        let out = PathBuf::from(&self.path_buf);
        let (ok, msg) = self.build_player(&out);
        self.dialog_text = if ok { msg } else { format!("Build FAILED\n\n{msg}") };
        if ok {
            self.set_status("Build succeeded", 0);
        }
        self.dialog = Dialog::BuildResult;
    }

    pub fn draw_build_window(&mut self) {
        self.dock_window(
            "Build Settings",
            Vec2::new(620.0, 560.0),
            |a| &mut a.show.build,
            |app| app.toolkit_window("Build Settings", |f, app| app.build_build_settings_ui(f), None, 0.0, 0.0),
        );
    }
}
