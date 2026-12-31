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
//! Other platforms: a build for another OS than the editor's takes that OS's prebuilt player, managed runtime, .NET
//! runtime and shader compiler from `players/<rid>/` next to the editor (`zengine-player[.exe]`, `managed/`,
//! `dotnet/`, `dxc/`; the dist scripts lay it out, `ZENGINE_PLAYERS_DIR` names another folder), as the C++ editor
//! took them from `Players/<platform>/`. The editor's own `managed/` never goes there: its ZEngine.dll is
//! ReadyToRun code of the editor's OS, which the .NET runtime of another one refuses to load (0x8007000B). A Linux
//! build made on Windows is also packed into `<output>.tar.gz`, which keeps the executable bits that a Windows file
//! system does not store.
//!
//! Web (WebGL 2 in the browser): the player compiled to WebAssembly (`zengine-player.js` and
//! `zengine_player.wasm` from `players/web/`, or the editor's cargo target folder in development), the page
//! `index.html`, and `game.pak` with what a desktop build has besides its executable, `managed/`, `dotnet/` and
//! `dxc/` (the content is staged in `Library/WebBuild/`, then packed; the format is in [`write_web_pak`]). A game
//! with C# scripts takes the player with the .NET runtime instead (`players/web/dotnet/_framework/`: Mono for
//! browser-wasm with the engine linked in, see managed/ZEngine.Web), and its script assemblies, compiled for the
//! WebGL platform, go into `game.pak`. Build And Run serves the folder on 127.0.0.1 ([`crate::web_server`]).
//!
//! Scripting backends: CoreCLR (the layout above) or NativeAOT, for this machine's OS only: ZEngine (the editor's
//! `managed/aot/ZEngine.dll`, built without Roslyn) and the player script assemblies are compiled by `dotnet publish`
//! of `Library/AotBuild/GameAssembly.csproj` into `managed/GameAssembly.dll|.so`, with `rd.xml` directives for the
//! generic instantiations the scripts' fields use; the build has no `dotnet/`, and `Library/ScriptAssemblies/` holds
//! only the manifest.
//!
//! Progress: builds the UI asks for run before the next frame ([`EditorApp::request_build`]), so that the build
//! window of `progress.rs` can draw frames of its own: the steps with their times, the file being copied, and Cancel,
//! checked between files and steps (it kills a running `dotnet publish`).

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::time::Instant;

use serde_json::json;
use zengine_assets::AssetType;
use zengine_core::{Json, log, log_error, log_info, log_warn};
use zengine_math::Vec2;
use zengine_render::precompile::Outputs;

use zengine_editor_core::app::{Dialog, EditorApp};
use zengine_editor_core::platform;

/// Result of a player build (also saved to Library/LastBuildReport.json).
pub use zengine_editor_core::panels::build_pipeline::{BUILD_CANCELLED, BuildReport, State, Target, player_file_name};

/// The steps of a build in order, with their weights in the progress bar (rough shares of a first build's time).
const BUILD_STEPS: [(&str, f32); 15] = [
    ("Validate and compile editor scripts", 10.0),
    ("Pre-process callbacks", 1.0),
    ("Copy engine", 8.0),
    ("Import textures", 10.0),
    ("Encode web textures", 15.0),
    ("Import models", 10.0),
    ("Compile shaders", 20.0),
    ("Copy content", 20.0),
    ("Compile player scripts", 12.0),
    ("NativeAOT compile", 60.0),
    ("Pack game.pak", 8.0),
    ("Finalize", 3.0),
    ("Pack tar.gz", 6.0),
    ("Pack web", 6.0),
    ("Post-process callbacks", 1.0),
];

mod aot;
mod assets;
mod pak;
#[cfg(test)]
mod tests;
mod web_pack;
mod web_trim;

use self::aot::{ensure_fresh_aot_zengine, publish_aot};
use self::assets::{
    category, collect_build_assets, inner_ext, now_text, packed_lighting, packed_zmodel, rel_path, remove_empty_dirs,
    sync_file, walk_files,
};
pub use self::pak::pack_content_bundles;
use self::pak::{PlayerSupport, write_pak_incremental, write_tar_gz};
use self::web_pack::{WebPackInput, pack_web_build};
use self::web_trim::{WEB_PLAYER_FILES, dotnet_deps_without, parse_link_xml};
#[cfg(test)]
use self::web_trim::{
    build_illink_args, find_web_il_trim_tools, sha256, web_boot_config, web_boot_feature_switches,
    web_boot_with_trimmed,
};

/// The page of a web build: loads `game.pak` and starts the player (`{{PRODUCT_NAME}}` is the title).
const WEB_INDEX_HTML: &str = include_str!("../../zengine-player/web/index.html");

/// The page of a web build with scripts: starts the .NET runtime of `_framework/`, which starts the engine.
const WEB_DOTNET_INDEX_HTML: &str = include_str!("../../zengine-player/web/index-dotnet.html");

/// The folder of the web player with .NET below the web player's (`players/web/dotnet/`): `_framework/`, as
/// managed/ZEngine.Web publishes it.
const WEB_DOTNET_DIR: &str = "dotnet";

pub(crate) trait BuildPipelineExt {
    fn build_managed_dir(&self) -> PathBuf;
    fn build_dxc_dir(&self) -> Option<PathBuf>;
    fn build_fonts(&self) -> Vec<(PathBuf, String)>;
    fn players_dir(&self) -> PathBuf;
    fn player_support(&self, target: Target, managed: &Path) -> Result<PlayerSupport, String>;
    fn web_player_dir(&self, multithreading: bool) -> Result<PathBuf, String>;
    fn web_dotnet_dir(&self, multithreading: bool) -> Result<PathBuf, String>;
    fn run_build(&mut self, out_dir: &Path, development: bool) -> BuildReport;
    fn run_last_build(&mut self) -> bool;
    fn build_player(&mut self, out_dir: &Path) -> (bool, String);
    fn request_build(&mut self, run: bool);
    fn run_requested_build(&mut self);
    fn request_build_from_dialog(&mut self);
    fn build_from_dialog(&mut self);
    fn draw_build_window(&mut self);
}

impl BuildPipelineExt for EditorApp {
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

    /// The fonts a build ships in `fonts/`, as (source, path in the build): `fonts/` next to the editor (dist
    /// layout), else the repository's `assets/fonts` laid out as `scripts/dist.ps1` does (an editor run from
    /// `rust/target`). Web players have no system fonts to fall back to: without `DefaultFont.ttf` they draw no text.
    fn build_fonts(&self) -> Vec<(PathBuf, String)> {
        if let Ok(rd) = std::fs::read_dir(self.exe_dir.join("fonts")) {
            let mut fonts: Vec<(PathBuf, String)> = rd
                .filter_map(|x| x.ok().map(|x| x.path()))
                .filter(|p| p.is_file())
                .map(|f| {
                    let n = f.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                    (f, format!("fonts/{n}"))
                })
                .collect();
            fonts.sort();
            if fonts.iter().any(|(_, rel)| rel == "fonts/DefaultFont.ttf") {
                return fonts;
            }
        }
        let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../assets/fonts");
        [
            ("Roboto-Medium.ttf", "DefaultFont.ttf"),
            ("Inter-Regular.ttf", "Inter-Regular.ttf"),
            ("Inter-SemiBold.ttf", "Inter-SemiBold.ttf"),
            ("Inter-OFL.txt", "Inter-OFL.txt"),
        ]
        .into_iter()
        .map(|(src, dst)| (repo.join(src), format!("fonts/{dst}")))
        .filter(|(f, _)| f.is_file())
        .collect()
    }

    /// The prebuilt players of every platform: `players/` next to the editor, else `ZENGINE_PLAYERS_DIR`.
    fn players_dir(&self) -> PathBuf {
        let local = self.exe_dir.join("players");
        let env = zengine_platform::os::get_env("ZENGINE_PLAYERS_DIR");
        if local.is_dir() || env.is_empty() { local } else { PathBuf::from(env) }
    }

    /// The player, managed and .NET runtimes and shader compiler of `target`: this machine's from the editor's
    /// folder (`managed`) and the installed .NET, another OS's from `players/<rid>/`.
    fn player_support(&self, target: Target, managed: &Path) -> Result<PlayerSupport, String> {
        let name = target.player_file_name();
        let dir = self.players_dir().join(target.rid());
        if target == Target::host() {
            let local = self.exe_dir.join(name);
            let exe = if local.is_file() || !dir.join(name).is_file() { local } else { dir.join(name) };
            if !exe.is_file() {
                return Err(format!(
                    "{name} was not found next to the editor ({}). Build it with `cargo build -p zengine-player`.",
                    self.exe_dir.display()
                ));
            }
            let dotnet = zengine_script::runtime_bundle_files(managed);
            return Ok(PlayerSupport { exe, managed: managed.to_path_buf(), dotnet, dxc: self.build_dxc_dir() });
        }
        let exe = dir.join(name);
        if !exe.is_file() {
            return Err(format!(
                "The {} player was not found: {} is missing. Editor distributions carry the players of every \
                 platform in players/<rid>/ (scripts/dist.ps1 -Players, scripts/build-linux.sh --players); \
                 ZENGINE_PLAYERS_DIR names another folder with {}/.",
                target.name(),
                exe.display(),
                target.rid()
            ));
        }
        let dotnet =
            zengine_script::target_runtime_bundle_files(&dir.join("dotnet"), managed, target == Target::Windows);
        let dxc = Some(dir.join("dxc")).filter(|d| d.is_dir());
        Ok(PlayerSupport { exe, managed: dir.join("managed"), dotnet, dxc })
    }

    /// The folder with the web player: `players/web/` (or `players/web-mt/` when multithreading is enabled), else,
    /// for an editor run from a cargo target folder, the newest `wasm32-unknown-emscripten/<profile>/` next to it.
    fn web_player_dir(&self, multithreading: bool) -> Result<PathBuf, String> {
        let complete = |d: &Path| WEB_PLAYER_FILES.iter().all(|f| d.join(f).is_file());
        let rid = if multithreading { "web-mt" } else { Target::Web.rid() };
        let dir = self.players_dir().join(rid);
        if complete(&dir) {
            return Ok(dir);
        }
        if !multithreading {
            let built = |d: &PathBuf| std::fs::metadata(d.join(WEB_PLAYER_FILES[1])).and_then(|m| m.modified()).ok();
            let dev = self.exe_dir.parent().map(|t| t.join("wasm32-unknown-emscripten")).and_then(|t| {
                ["dist", "release", "debug"].iter().map(|p| t.join(p)).filter(|d| complete(d)).max_by_key(built)
            });
            if let Some(d) = dev {
                return Ok(d);
            }
        }
        Err(format!(
            "The web player was not found: {} is missing. Build it with scripts/players.ps1 -Rid {rid}.",
            dir.join(WEB_PLAYER_FILES[1]).display()
        ))
    }

    /// The folder with the web player with .NET (`_framework/`): `players/web[-mt]/dotnet/`, else in development
    /// `wasm32-unknown-emscripten/dotnet[-mt]/` next to it.
    fn web_dotnet_dir(&self, multithreading: bool) -> Result<PathBuf, String> {
        let complete = |d: &Path| d.join("_framework").join("dotnet.js").is_file();
        let rid = if multithreading { "web-mt" } else { Target::Web.rid() };
        let dir = self.players_dir().join(rid).join(WEB_DOTNET_DIR);
        if complete(&dir) {
            return Ok(dir);
        }
        let dev_sub = if multithreading { "dotnet-mt" } else { WEB_DOTNET_DIR };
        let dev = self.exe_dir.parent().map(|t| t.join("wasm32-unknown-emscripten").join(dev_sub));
        dev.filter(|d| complete(d)).ok_or_else(|| {
            format!(
                "The web player with .NET (for C# scripts) was not found: {} is missing. Build it with \
                 scripts/players.ps1 -Rid {rid}.",
                dir.join("_framework").join("dotnet.js").display()
            )
        })
    }

    /// Builds the player into `out_dir` (C++ `RunBuild`).
    fn run_build(&mut self, out_dir: &Path, development: bool) -> BuildReport {
        let e = self.engine.clone();
        let mut r = BuildReport {
            output_path: out_dir.to_string_lossy().into_owned(),
            development,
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
            if r.error == BUILD_CANCELLED {
                log_warn!("{BUILD_CANCELLED}");
            } else {
                log_error!("Build failed: {}", r.error);
            }
            r
        };
        if self.prefs.console_clear_on_build {
            log::clear();
        }
        let profile_override = (!self.args.build_profile.is_empty()).then_some(self.args.build_profile.as_str());
        let profile = match e.settings().effective_build_profile(profile_override) {
            Ok(p) => p,
            Err(err) => return fail(r, err),
        };
        let development = development || profile.development_build || self.args.development_build;
        let server = profile.server_build || self.args.server_build;
        r.development = development;
        r.profile = profile.name.clone();
        r.scenes = e.settings().scenes_for_profile(&profile);
        // The steps for the progress window (the same choices as below; a bad choice fails at once anyway).
        {
            let target = match self.args.build_target.as_str() {
                "linux" => Target::Linux,
                "windows" => Target::Windows,
                "web" => Target::Web,
                _ => Target::from_index(profile.target),
            };
            let aot = match self.args.scripting_backend.as_str() {
                "aot" => true,
                "coreclr" => false,
                _ => profile.scripting_backend == 1,
            };
            let title = if !profile.name.is_empty() {
                format!("Building {} ({})", profile.name, target.name())
            } else {
                format!("Building the {} player", target.name())
            };
            self.set_progress_title(&title);
            let plan: Vec<(&str, f32)> = BUILD_STEPS
                .iter()
                .copied()
                .filter(|(name, _)| match *name {
                    "Import textures" | "Compile shaders" => !server,
                    "Encode web textures" => target == Target::Web && !server,
                    "Import models" => true,
                    "NativeAOT compile" => aot && target != Target::Web,
                    "Compile player scripts" => true,
                    "Pack game.pak" => target != Target::Web,
                    "Pack tar.gz" => target == Target::Linux && !cfg!(unix),
                    "Pack web" => target == Target::Web,
                    _ => true,
                })
                .collect();
            self.set_progress_steps(&plan);
        }
        // Reports the step to the progress window; a cancel there ends the build.
        macro_rules! progress {
            ($step:expr, $fraction:expr, $detail:expr) => {
                if self.report_progress($step, $fraction, $detail) {
                    return fail(r, BUILD_CANCELLED.into());
                }
            };
        }
        progress!("Validate and compile editor scripts", 0.0, "");

        // ---- validate ----
        // The player reads the copied ProjectSettings.json, so Build Settings edits must be on disk first.
        if !e.save_project_settings() {
            r.warnings.push("Could not save ProjectSettings.json; the build may use an outdated scene list".into());
        }
        if r.scenes.is_empty() {
            return fail(r, "No scenes in the build. Add scenes in File > Build Profiles.".into());
        }
        for s in r.scenes.clone() {
            let abs = self.db().absolute_path(&s);
            if abs.as_os_str().is_empty() || !abs.exists() {
                return fail(r, format!("Scene in Build Profiles does not exist: {s}"));
            }
        }
        // Target platform: --build-target, else the active/selected Build Profile, else this machine's.
        let target = match self.args.build_target.as_str() {
            "windows" => Target::Windows,
            "linux" => Target::Linux,
            "web" => Target::Web,
            "" => Target::from_index(profile.target),
            other => return fail(r, format!("Unknown build target '{other}' (windows, linux, web)")),
        };
        r.platform = target.platform().into();
        let managed = self.build_managed_dir();
        // The web player is a page: no executable, .NET runtime or shader compiler goes along.
        let web = target == Target::Web;
        let web_mt = web && profile.web_multithreading;
        // Web builds with C# scripts run them on the player with the .NET runtime; others take the lighter player.
        let has_scripts = zengine_engine::hash_script_sources(&self.db()).1;
        let web_scripts = web && has_scripts && e.scripts().ready();
        let web_player = if web {
            match if web_scripts { self.web_dotnet_dir(web_mt) } else { self.web_player_dir(web_mt) } {
                Ok(d) => Some(d),
                Err(err) => return fail(r, err),
            }
        } else {
            None
        };
        let support = if web {
            PlayerSupport {
                exe: PathBuf::new(),
                managed: PathBuf::new(),
                dotnet: Err("web builds have no .NET runtime".into()),
                dxc: None,
            }
        } else {
            match self.player_support(target, &managed) {
                Ok(s) => s,
                Err(err) => return fail(r, err),
            }
        };
        // Scripting backend: --scripting-backend, else the Build Profile choice. The web player's scripts always run
        // on Mono's interpreter, whatever the choice (with NativeAOT they went to Library/AotBuild, not to game.pak).
        let aot = match self.args.scripting_backend.as_str() {
            "aot" => true,
            "coreclr" => false,
            "" => profile.scripting_backend == 1,
            other => return fail(r, format!("Unknown scripting backend '{other}' (coreclr, aot)")),
        } && !web;
        r.scripting_backend = if web_scripts {
            "Mono"
        } else if web {
            "None"
        } else if aot {
            "NativeAOT"
        } else {
            "CoreCLR"
        }
        .into();
        if web && server {
            return fail(r, "Dedicated servers are not built for the web: choose Windows or Linux.".into());
        }
        // Sync any build scene whose sharded `<scene>.d/` directory is newer than the flat `.scene` file.
        for rel in r.scenes.clone() {
            let abs = self.db().absolute_path(&rel);
            if zengine_scene::sharded::sharded_is_newer(&abs) {
                let dir = zengine_scene::sharded::shard_dir(&abs);
                match zengine_scene::sharded::merge_sharded(&dir) {
                    Ok((doc, stats)) => {
                        if let Ok(text) = serde_json::to_string_pretty(&doc) {
                            let _ = zengine_core::files::write_text_file(&abs, &(text + "\n"));
                            log_info!(
                                "Build: merged {} shard(s) ({} objects) into {}",
                                stats.shard_count,
                                stats.object_count,
                                rel
                            );
                        }
                    }
                    Err(err) => return fail(r, format!("Cannot merge sharded scene '{rel}': {err}")),
                }
            }
        }
        let aot_zengine = managed.join("aot").join("ZEngine.dll");
        if aot && target != Target::host() && !web {
            return fail(
                r,
                format!(
                    "NativeAOT compiles for the OS it runs on only: build the {} player with CoreCLR, or with NativeAOT \
                     in the editor on {}.",
                    target.name(),
                    target.name()
                ),
            );
        }
        if aot
            && !web
            && let Err(err) = ensure_fresh_aot_zengine(&managed, &aot_zengine)
        {
            r.warnings.push(err);
        }
        if aot && !web && !aot_zengine.is_file() {
            return fail(
                r,
                format!(
                    "{} (ZEngine without the C# compiler, for NativeAOT) is missing. Editor distributions carry it; \
                     otherwise build it with `dotnet build managed/ZEngine -c Release -p:ZEngineAot=true \
                     -p:BaseIntermediateOutputPath=obj/aot/ -o <managed>/aot`.",
                    aot_zengine.display()
                ),
            );
        }
        if !aot && !web && target != Target::host() && !support.managed.join("ZEngine.dll").is_file() {
            return fail(
                r,
                format!(
                    "The managed runtime of the {} player was not found: {} is missing. Lay out players/{}/ again \
                     (scripts/players.ps1, scripts/build-linux.sh --players).",
                    target.name(),
                    support.managed.join("ZEngine.dll").display(),
                    target.rid()
                ),
            );
        }
        let _scripts = e.build_script_scope(server);
        if !e.rebuild_scripts() && !e.scripts_ok() {
            let diag = e.script_diagnostics();
            return fail(r, format!("Script compilation failed:\n{diag}"));
        }
        step(&mut r, "Validate and compile editor scripts", &mut step_start);
        progress!("Pre-process callbacks", 0.0, "");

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
        progress!("Copy engine", 0.0, "");

        if let Err(err) = std::fs::create_dir_all(out_dir) {
            return fail(r, format!("Cannot create output folder: {err}"));
        }
        // Web builds pack content straight from source/cache paths into game.pak (no Library/WebBuild copy).
        let web_out = out_dir.to_path_buf();
        let mut written: BTreeSet<String> = BTreeSet::new(); // relative paths on disk in out_dir
        let mut pak_entries: BTreeMap<String, PathBuf> = BTreeMap::new(); // content packed directly into game.pak
        let mut copy_ok = true; // false when a directory walk stopped early
        macro_rules! put {
            ($r:expr, $src:expr, $rel:expr) => {{
                let rel_s: &str = $rel;
                if sync_file($src, &out_dir.join(rel_s), $r) {
                    written.insert(rel_s.to_string());
                }
            }};
        }
        macro_rules! put_content {
            ($r:expr, $src:expr, $rel:expr) => {{
                let rel_s: &str = $rel;
                if !web && rel_s.starts_with("Assets/StreamingAssets/") {
                    if sync_file($src, &out_dir.join(rel_s), $r) {
                        written.insert(rel_s.to_string());
                    }
                } else {
                    pak_entries.insert(rel_s.to_string(), ($src).to_path_buf());
                }
            }};
        }

        // ---- engine ----
        let (product_raw, company, version, icon_ref) = {
            let s = e.settings();
            (s.product_name.clone(), s.company_name.clone(), s.version.clone(), s.icon.clone())
        };
        let product: String = product_raw.chars().map(|c| if "\\/:*?\"<>|".contains(c) { '_' } else { c }).collect();
        let exe_name = if target == Target::Linux { product.clone() } else { format!("{product}.exe") };
        if !web {
            if target == Target::Windows && cfg!(windows) {
                let icon_path = if icon_ref.is_empty() {
                    None
                } else {
                    let rel = self.db().path_from_ref(&icon_ref);
                    let candidate =
                        if !rel.is_empty() { self.db().absolute_path(&rel) } else { self.project_root.join(&icon_ref) };
                    if candidate.is_file() {
                        Some(candidate)
                    } else {
                        r.warnings
                            .push(format!("Player icon '{icon_ref}' was not found; building without custom icon"));
                        None
                    }
                };
                let staged = self.project_root.join("Library").join("BuildExe").join(&exe_name);
                let stamp_file = staged.with_extension("exe.stamp");
                let stamp = {
                    use std::hash::Hasher;
                    let mut h = std::hash::DefaultHasher::new();
                    let file_sig = |p: &Path, h: &mut std::hash::DefaultHasher| {
                        if let Ok(m) = std::fs::metadata(p) {
                            h.write_u64(m.len());
                            if let Ok(t) = m.modified()
                                && let Ok(d) = t.duration_since(std::time::UNIX_EPOCH)
                            {
                                h.write_u128(d.as_nanos());
                            }
                        }
                    };
                    file_sig(&support.exe, &mut h);
                    for s in [&company, &product_raw, &version, &exe_name] {
                        h.write(s.as_bytes());
                        h.write_u8(0);
                    }
                    if let Some(ip) = &icon_path {
                        h.write(ip.to_string_lossy().as_bytes());
                        file_sig(ip, &mut h);
                    }
                    format!("{:016x}", h.finish())
                };
                let up_to_date =
                    staged.is_file() && std::fs::read_to_string(&stamp_file).ok().as_deref() == Some(stamp.as_str());
                if !up_to_date {
                    if let Some(dir) = staged.parent() {
                        let _ = std::fs::create_dir_all(dir);
                    }
                    match std::fs::copy(&support.exe, &staged) {
                        Ok(_) => {
                            let meta = crate::exe_resources::ExeMeta {
                                company,
                                product: product_raw,
                                version,
                                file_name: exe_name.clone(),
                                icon_path,
                            };
                            if let Err(err) = crate::exe_resources::stamp_windows_exe(&staged, &meta) {
                                if meta.icon_path.is_some() {
                                    r.warnings
                                        .push(format!("Cannot embed player icon ({err}); stamping metadata only"));
                                    let _ = std::fs::copy(&support.exe, &staged);
                                    let no_icon = crate::exe_resources::ExeMeta { icon_path: None, ..meta };
                                    if let Err(e2) = crate::exe_resources::stamp_windows_exe(&staged, &no_icon) {
                                        r.warnings.push(format!("Cannot stamp player exe metadata: {e2}"));
                                    }
                                } else {
                                    r.warnings.push(format!("Cannot stamp player exe metadata: {err}"));
                                }
                            }
                            let _ = std::fs::write(&stamp_file, &stamp);
                        }
                        Err(err) => r.warnings.push(format!("Cannot stage player exe {}: {err}", staged.display())),
                    }
                }
                if staged.is_file() {
                    put!(&mut r, &staged, &exe_name);
                } else {
                    put!(&mut r, &support.exe, &exe_name);
                }
            } else {
                put!(&mut r, &support.exe, &exe_name);
            }
        }
        if server {
            // The player starts as a dedicated server; graphics-only and audio content is left out.
            let boot = self.project_root.join("Library").join("ServerBoot.json");
            let _ = std::fs::create_dir_all(boot.parent().unwrap_or(Path::new("")));
            let _ = zengine_core::files::write_text_file(&boot, "{\n  \"server\": true\n}\n");
            put!(&mut r, &boot, "boot.json");
            r.warnings.push("Dedicated server build: textures, audio clips and fonts are not included".into());
        } else if development && !web {
            // Development builds carry the DirectX Shader Compiler for shaders the build did not precompile (a
            // release player draws with its precompiled variants only).
            match &support.dxc {
                Some(dxc) => {
                    // The executable and its libraries: bin/<arch> of the Windows release, bin + lib on Linux
                    // (headers and import libraries stay behind), and the license files.
                    let arch = target.dxc_arch();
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
                            put!(&mut r, &f, &format!("dxc/{}", rel_path(&f, dxc)));
                        }
                        if let Some(err) = err {
                            r.warnings.push(format!("Shader compiler copy incomplete: {err}"));
                        }
                    }
                    for f in std::fs::read_dir(dxc).into_iter().flatten().filter_map(|x| x.ok().map(|x| x.path())) {
                        let n = f.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                        if f.is_file() && (n.starts_with("LICENSE") || n.starts_with("LICENCE")) {
                            put!(&mut r, &f, &format!("dxc/{n}"));
                        }
                    }
                }
                None if target == Target::host() => r.warnings.push(
                    "The dxc folder (shader compiler) was not found next to the editor; the game will need DXC \
                     installed (ZENGINE_DXC or PATH)"
                        .into(),
                ),
                None => r.warnings.push(format!(
                    "players/{}/dxc (the {} shader compiler) was not found; the game will need DXC installed \
                     (ZENGINE_DXC or PATH)",
                    target.rid(),
                    target.name()
                )),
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
        // NativeAOT: the managed layer is compiled into the game library with the scripts (below), and there is no
        // .NET runtime to bundle.
        if !aot
            && !web
            && let Ok(rd) = std::fs::read_dir(&support.managed)
        {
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
                    put!(&mut r, &f, &format!("managed/{n}"));
                }
            }
        }
        // The .NET runtime is copied after player scripts compile (so CoreCLR builds can trim unused framework
        // assemblies against both ZEngine.dll and the compiled player script assemblies).
        if !server {
            let fonts = self.build_fonts();
            if !fonts.iter().any(|(_, rel)| rel == "fonts/DefaultFont.ttf") {
                r.warnings.push(format!(
                    "fonts/DefaultFont.ttf was not found next to the editor ({}); {}",
                    self.exe_dir.display(),
                    if web { "UI text will not show in the browser" } else { "players fall back to system fonts" }
                ));
            }
            for (f, rel) in fonts {
                put_content!(&mut r, &f, &rel);
            }
        }
        step(&mut r, "Copy engine", &mut step_start);

        // ---- build asset dependency graph (scenes, ProjectSettings, Resources/, StreamingAssets/, shaders) ----
        let settings_text = if profile.override_scenes {
            let mut ps = e.settings().clone();
            ps.build_scenes = profile.scenes.clone();
            if let Some(first) = r.scenes.first() {
                ps.start_scene = first.clone();
            }
            zengine_editor_core::json_dump(&ps.to_json(), 2)
        } else {
            zengine_core::files::read_text_file(self.project_root.join("ProjectSettings").join("ProjectSettings.json"))
                .unwrap_or_default()
        };
        let reachable = {
            let mut db = self.db();
            collect_build_assets(&mut db, &self.project_root, &r.scenes, &settings_text)
        };
        log_info!(
            "Build: {} reachable asset(s) ({} model(s) with externals) from {} scene(s)",
            reachable.paths.len(),
            reachable.model_externals.len(),
            r.scenes.len()
        );

        // ---- texture import cache: reachable textures decoded (and compressed) now, so the player loads ready data ----
        // Web builds encode compressed textures straight to ETC1S/UASTC KTX2 in Library/BuildTextures without running
        // unused desktop BC compression first, and only import remaining (uncompressed / non-4x4) textures into Library/Imported.
        let mut web_textures: BTreeMap<String, PathBuf> = BTreeMap::new();
        let mut web_texture_guids: HashSet<String> = HashSet::new();
        if !server {
            let textures: Vec<String> = {
                let db = self.db();
                db.all()
                    .iter()
                    .filter(|x| x.asset_type == AssetType::Texture && reachable.guids.contains(&x.guid.to_string()))
                    .map(|x| x.guid.to_string())
                    .collect()
            };

            if web {
                progress!("Encode web textures", 0.0, "");
                let db = self.db();
                let staging =
                    self.project_root.join("Library").join("BuildTextures").join(zengine_basisu_encode::BASIS_PARAMS);
                let jobs: Vec<(String, zengine_assets::import::TextureJob)> =
                    textures.iter().filter_map(|g| Some((g.clone(), db.make_texture_job(g)?))).collect();
                drop(db);
                let encoded = std::sync::atomic::AtomicUsize::new(0);
                let staged: Vec<std::sync::Mutex<Option<PathBuf>>> =
                    jobs.iter().map(|_| std::sync::Mutex::new(None)).collect();
                // In batches of a few per worker, so that the progress window moves and can cancel.
                let batch = zengine_platform::JobSystem::get().worker_count().max(1) * 2;
                for start in (0..jobs.len()).step_by(batch) {
                    let end = (start + batch).min(jobs.len());
                    progress!("Encode web textures", start as f32 / jobs.len() as f32, &jobs[start].1.name);
                    zengine_platform::JobSystem::get().parallel_for(end - start, |i| {
                        let (guid, job) = &jobs[start + i];
                        let want_basis = job.settings.compression
                            != zengine_assets::TextureImportSettings::COMPRESSION_NONE
                            && zengine_assets::import::texture_cache_format(&job.cache)
                                .is_none_or(zengine_assets::TextureFormat::is_bc);
                        let web_cap = job.settings.effective_web_max_size();
                        if !want_basis && (job.settings.web_max_size <= 0 || web_cap >= job.settings.max_size) {
                            return;
                        }
                        let file = staging.join(guid).join(format!("texture-{web_cap}.ptex"));
                        let settings = zengine_assets::import::settings_hash(&job.settings);
                        let stamp = zengine_assets::import::source_stamp(&job.file);
                        let current = zengine_assets::import::texture_cache_current(&file, stamp, settings);
                        let made = current
                            || if want_basis {
                                zengine_basisu_encode::basis_texture_cache_from_source(job).is_some_and(|bytes| {
                                    encoded.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                                    file.parent().is_some_and(|d| std::fs::create_dir_all(d).is_ok())
                                        && std::fs::write(&file, bytes).is_ok()
                                })
                            } else if stamp != 0 {
                                let mut plain = zengine_assets::import::TextureJob {
                                    cache: std::path::PathBuf::new(),
                                    tex: None,
                                    ..job.clone()
                                };
                                plain.settings.max_size = web_cap;
                                plain.settings.compression = zengine_assets::TextureImportSettings::COMPRESSION_NONE;
                                zengine_assets::import::decode_texture_file(&mut plain)
                                    && plain.tex.as_ref().is_some_and(|tex| {
                                        let bytes = zengine_assets::import::texture_cache_bytes(tex, stamp, settings);
                                        file.parent().is_some_and(|d| std::fs::create_dir_all(d).is_ok())
                                            && std::fs::write(&file, bytes).is_ok()
                                    })
                            } else {
                                false
                            };
                        if made {
                            *staged[start + i].lock().unwrap_or_else(|e| e.into_inner()) = Some(file);
                        }
                    });
                }
                for ((guid, _), file) in jobs.iter().zip(staged) {
                    if let Some(file) = file.into_inner().unwrap_or_else(|e| e.into_inner()) {
                        web_texture_guids.insert(guid.clone());
                        web_textures.insert(format!("Library/Imported/{guid}/texture.ptex"), file);
                    }
                }
                log_info!(
                    "Build: {} texture(s) go as ETC1S ({} encoded now)",
                    web_textures.len(),
                    encoded.into_inner()
                );
                step(&mut r, "Encode web textures", &mut step_start);

                // Only import textures that did not get a dedicated web texture cache (uncompressed or non-4x4).
                let remaining: Vec<String> = textures.into_iter().filter(|g| !web_texture_guids.contains(g)).collect();
                if !remaining.is_empty() {
                    progress!("Import textures", 0.0, "");
                    let decoded = self.db().import_textures(&remaining, false);
                    if decoded > 0 {
                        log_info!("Build: imported {decoded} texture(s) into the cache");
                    }
                    step(&mut r, "Import textures", &mut step_start);
                }
            } else {
                progress!("Import textures", 0.0, "");
                let decoded = self.db().import_textures(&textures, false);
                if decoded > 0 {
                    log_info!("Build: imported {decoded} texture(s) into the cache");
                }
                step(&mut r, "Import textures", &mut step_start);
            }
        }

        // ---- model import cache: reachable glTF / GLB / FBX / zmodel imported into compact model.pmdl ----
        {
            progress!("Import models", 0.0, "");
            let db = self.db();
            let models: Vec<String> = db
                .all()
                .iter()
                .filter(|x| x.asset_type == AssetType::Model && reachable.guids.contains(&x.guid.to_string()))
                .map(|x| x.guid.to_string())
                .collect();
            let imported = zengine_anim::import_models(&db, &models);
            drop(db);
            if imported > 0 {
                log_info!("Build: imported {imported} model(s) into the cache");
            }
            step(&mut r, "Import models", &mut step_start);
        }

        if !server {
            progress!("Compile shaders", 0.0, "Built-in programs, material variants and compute kernels");

            // ---- shaders: the built-in programs, the variants of the shaders the materials use and the compute
            // kernels, compiled into Library/ShaderCache so that the player does not run DXC for them (the variants
            // of shader_feature keywords no material enables are stripped)
            // (web builds: WebGPU's, which are those of the other platforms, and WebGL 2's, without compute kernels
            // and visual effects, which need compute)
            let staging = self.project_root.join("Library").join(if web {
                "ShaderVariantsWeb"
            } else if target == Target::Linux {
                "ShaderVariantsLinux"
            } else {
                "ShaderVariants"
            });
            let mut db = self.db();
            let assets: Vec<(String, AssetType)> = db
                .all()
                .iter()
                .filter(|x| reachable.guids.contains(&x.guid.to_string()))
                .map(|x| (x.guid.to_string(), x.asset_type))
                .collect();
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
            // Windows ships SPIR-V + DXIL (D3D12 + Vulkan); Linux ships SPIR-V + compact `.refl` (Vulkan only, no DXIL);
            // Web ships WGSL + GLSL + `.refl`.
            let outputs = if web {
                Outputs::WEBGPU
            } else if target == Target::Linux {
                Outputs::LINUX
            } else {
                Outputs::DESKTOP
            };
            let mut shaders = zengine_shader_web::precompile_with(
                &mut db,
                &staging,
                &materials,
                &shader_refs,
                &compute,
                &effects,
                &[],
                outputs,
            );
            if web {
                // WebGL 2, where the browser has no WebGPU: GLSL stages of their own, without compute.
                let gl = zengine_shader_web::precompile_with(
                    &mut db,
                    &staging,
                    &materials,
                    &shader_refs,
                    &[],
                    &[],
                    &[],
                    Outputs::WEBGL,
                );
                shaders.files.extend(gl.files);
                shaders.files.sort();
                shaders.files.dedup();
                shaders.errors.extend(gl.errors);
            }
            drop(db);
            // Stages of earlier builds that this one does not use leave the staging folder.
            for f in std::fs::read_dir(&staging).into_iter().flatten().filter_map(|x| x.ok().map(|x| x.path())) {
                if shaders.files.binary_search(&f).is_err() {
                    let _ = std::fs::remove_file(f);
                }
            }
            // Both desktop and web builds pack shaders into deflated game.pak (ZENGPAK2), so per-file ZFLZ
            // compression is skipped to avoid double-deflating.
            for orig in &shaders.files {
                let name = orig.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                put_content!(&mut r, orig, &format!("Library/ShaderCache/{name}"));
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

        // ---- OBJ meshes: parsed in parallel into their import cache, which goes in place of the OBJ files ----
        {
            let db = self.db();
            let objs: Vec<String> = db
                .all()
                .iter()
                .filter(|x| {
                    x.asset_type == AssetType::Mesh
                        && x.path.to_ascii_lowercase().ends_with(".obj")
                        && reachable.guids.contains(&x.guid.to_string())
                })
                .map(|x| x.guid.to_string())
                .collect();
            db.import_obj_meshes(&objs);
        }

        // ---- sources left out: reachable textures, OBJ meshes and models go as their import cache alone when up to
        // date (CacheOnlyAssets.json gives the player's asset database their records). External images/buffers of
        // models that were NOT cached stay as raw files and skip `Library/Imported/<guid>/` unless also referenced. ----
        let cached_models: HashSet<String> = {
            let db = self.db();
            db.all()
                .iter()
                .filter(|x| x.asset_type == AssetType::Model && reachable.guids.contains(&x.guid.to_string()))
                .filter(|x| db.current_import_cache(x).is_some())
                .map(|x| x.path.clone())
                .collect()
        };
        let (allowed_files, uncached_model_externals) = reachable.allowed_files(&cached_models);
        let cache_only: BTreeMap<String, String> = {
            let db = self.db();
            db.all()
                .iter()
                .filter(|x| reachable.guids.contains(&x.guid.to_string()))
                .filter(|x| !(server && x.asset_type == AssetType::Texture)) // servers ship no textures
                .filter(|x| !uncached_model_externals.contains(&x.path))
                .filter(|x| web_texture_guids.contains(&x.guid.to_string()) || db.current_import_cache(x).is_some())
                .map(|x| (x.path.clone(), x.guid.to_string()))
                .collect()
        };

        // ---- content (reachable files under Assets, excluding script sources and cache_only sources) ----
        // Encode `.lighting` (BC6H / planar half-float) and `.zmodel` -> GLB in parallel across cores.
        progress!("Copy content", 0.0, "");
        let root = self.project_root.clone();
        let is_script = |p: &Path| matches!(inner_ext(p).as_str(), ".cs" | ".asmdef" | ".asmref");
        let (files, err) = walk_files(&root.join("Assets"));
        let asset_candidates: Vec<(PathBuf, String)> = files
            .into_iter()
            .filter_map(|f| {
                if is_script(&f) || server_skips(&f) {
                    return None;
                }
                let rel = rel_path(&f, &root);
                if !allowed_files.contains(&rel) || cache_only.contains_key(&rel) {
                    return None;
                }
                Some((f, rel))
            })
            .collect();
        let packed_assets: Vec<std::sync::Mutex<Option<PathBuf>>> =
            asset_candidates.iter().map(|_| std::sync::Mutex::new(None)).collect();
        let use_bc6h = !web;
        zengine_platform::JobSystem::get().parallel_for(asset_candidates.len(), |i| {
            let (ref f, ref rel) = asset_candidates[i];
            let packed = packed_lighting(f, &root, rel, use_bc6h).or_else(|| packed_zmodel(f, &root, rel));
            if packed.is_some() {
                *packed_assets[i].lock().unwrap_or_else(|e| e.into_inner()) = packed;
            }
        });
        let n = asset_candidates.len().max(1) as f32;
        for (i, ((f, rel), packed)) in asset_candidates.iter().zip(packed_assets).enumerate() {
            progress!("Copy content", 0.6 * i as f32 / n, rel);
            let src = packed.into_inner().unwrap_or_else(|e| e.into_inner()).unwrap_or_else(|| f.clone());
            put_content!(&mut r, &src, rel);
        }
        if let Some(err) = err {
            copy_ok = false;
            r.warnings.push(format!("Content copy aborted: {err}"));
        }
        if root.join("Assets.meta").is_file() {
            put_content!(&mut r, &root.join("Assets.meta"), "Assets.meta");
        }
        // Package contents go to Packages/<name>/ (only reachable files and their package.json).
        for (name, dir) in zengine_project::PackageManager::read_mounts(&root) {
            progress!("Copy content", 0.6, &format!("Packages/{name}"));
            let (files, err) = walk_files(&dir);
            let pkg_candidates: Vec<(PathBuf, String)> = files
                .into_iter()
                .filter_map(|f| {
                    let rel = rel_path(&f, &dir);
                    if rel.contains("~/") || rel.starts_with('.') {
                        return None; // Samples~, .git, ...
                    }
                    let rel = format!("Packages/{name}/{rel}");
                    if is_script(&f)
                        || server_skips(&f)
                        || !allowed_files.contains(&rel)
                        || cache_only.contains_key(&rel)
                    {
                        return None;
                    }
                    Some((f, rel))
                })
                .collect();
            let packed_pkg: Vec<std::sync::Mutex<Option<PathBuf>>> =
                pkg_candidates.iter().map(|_| std::sync::Mutex::new(None)).collect();
            zengine_platform::JobSystem::get().parallel_for(pkg_candidates.len(), |i| {
                let (ref f, ref rel) = pkg_candidates[i];
                let packed = packed_lighting(f, &root, rel, use_bc6h);
                if packed.is_some() {
                    *packed_pkg[i].lock().unwrap_or_else(|e| e.into_inner()) = packed;
                }
            });
            for ((f, rel), packed) in pkg_candidates.into_iter().zip(packed_pkg) {
                let src = packed.into_inner().unwrap_or_else(|e| e.into_inner()).unwrap_or(f);
                put_content!(&mut r, &src, &rel);
            }
            if let Some(err) = err {
                copy_ok = false;
                r.warnings.push(format!("Package copy aborted: {err}"));
            }
        }
        if !cache_only.is_empty() {
            let index = root.join("Library").join("BuildCacheOnlyAssets.json");
            let assets: Vec<Json> = cache_only.iter().map(|(path, guid)| json!({"guid": guid, "path": path})).collect();
            let text = serde_json::to_string_pretty(&json!({"assets": assets})).unwrap_or_default();
            let unchanged = zengine_core::files::read_text_file(&index).is_ok_and(|cur| cur == text);
            if !unchanged {
                let _ = zengine_core::files::write_text_file(&index, &text);
            }
            put_content!(&mut r, &index, zengine_assets::CACHE_ONLY_ASSETS);
            log_info!("Build: {} source file(s) left out, their import cache goes instead", cache_only.len());
        }
        // Artifacts of reachable imported assets (texture/mesh/model cache, ScriptedImporter output).
        // Both desktop and web pack these into deflated game.pak (ZENGPAK2).
        let (files, err) = walk_files(&root.join("Library").join("Imported"));
        let mut imported_map: BTreeMap<String, PathBuf> = BTreeMap::new();
        for f in files {
            if server && f.file_name().is_some_and(|n| n == "texture.ptex") {
                continue;
            }
            let rel = rel_path(&f, &root);
            let Some(guid) = rel.split('/').nth(2) else { continue };
            if reachable.guids.contains(guid) {
                imported_map.insert(rel, f);
            }
        }
        if web {
            // Web-encoded ETC1S/UASTC textures override or stand in for Library/Imported/<guid>/texture.ptex directly.
            for (rel, src) in &web_textures {
                imported_map.insert(rel.clone(), src.clone());
            }
        }
        let n = imported_map.len().max(1) as f32;
        for (i, (rel, src)) in imported_map.iter().enumerate() {
            progress!("Copy content", 0.8 + 0.2 * i as f32 / n, rel);
            put_content!(&mut r, src, rel);
        }
        if let Some(err) = err {
            copy_ok = false;
            r.warnings.push(format!("Imported-asset copy aborted: {err}"));
        }
        if profile.override_scenes {
            let staged = root.join("Library").join("BuildProjectSettings.json");
            let unchanged = zengine_core::files::read_text_file(&staged).is_ok_and(|cur| cur == settings_text);
            if !unchanged {
                let _ = zengine_core::files::write_text_file(&staged, &settings_text);
            }
            put_content!(&mut r, &staged, "ProjectSettings/ProjectSettings.json");
        } else {
            put_content!(
                &mut r,
                &root.join("ProjectSettings").join("ProjectSettings.json"),
                "ProjectSettings/ProjectSettings.json"
            );
        }
        // Every scene of the build list must have been copied (or it would be missing in the player).
        for s in r.scenes.clone() {
            let key = s.replace('\\', "/");
            if !written.contains(&key) && !pak_entries.contains_key(&key) {
                return fail(r, format!("Scene was not copied into the build: {s}"));
            }
        }
        step(&mut r, "Copy content", &mut step_start);
        progress!("Compile player scripts", 0.0, "C# (Roslyn), without ZENGINE_EDITOR");

        // ---- scripts for the player (no ZENGINE_EDITOR, editor-only assemblies left out, optimized) ----
        // NativeAOT compiles them in Library/AotBuild; CoreCLR (desktop & web) compiles into Library/BuildScripts/<rid>
        // and packs straight into game.pak.
        let aot_dir = root.join("Library").join("AotBuild");
        let desktop_scripts_dir =
            root.join("Library").join("BuildScripts").join(target.rid()).join(if server { "server" } else { "client" });
        let web_scripts_dir = root.join("Library").join("BuildScripts").join("web");
        if aot && !e.scripts().ready() {
            return fail(
                r,
                "NativeAOT needs the scripts compiled, and the .NET runtime of the editor is not running".into(),
            );
        }
        let mut aot_scripts = Vec::new();
        if web && !web_scripts && has_scripts {
            r.warnings.push(
                "The editor's .NET runtime is not running: the web build takes the player without .NET and runs \
                 without its C# scripts"
                    .into(),
            );
        }
        if has_scripts && e.scripts().ready() {
            let scripts_out = if aot {
                aot_dir.join("ScriptAssemblies")
            } else if !web {
                desktop_scripts_dir.clone()
            } else {
                web_scripts_dir.clone()
            };
            if aot {
                let _ = std::fs::remove_dir_all(&scripts_out);
            }
            let _ = std::fs::create_dir_all(&scripts_out);
            let mut defines = e.settings().defines_for_profile(&profile);
            if development && !defines.iter().any(|d| d == "DEVELOPMENT_BUILD") {
                defines.push("DEVELOPMENT_BUILD".into());
            }
            zengine_script::set_script_role(&mut defines, server);
            match e.scripts().compile_project(&root, &scripts_out, &r.platform, &defines) {
                Err(diag) => return fail(r, format!("Script compilation for the player failed:\n{diag}")),
                Ok(diag) if !diag.is_empty() => r.warnings.push(diag),
                Ok(_) => {}
            }
            let files = match zengine_script::player_script_files(&scripts_out, &r.platform, server) {
                Ok(files) => files,
                Err(msg) => return fail(r, msg),
            };
            let manifest = "Library/ScriptAssemblies/Assemblies.json";
            put_content!(&mut r, &scripts_out.join("Assemblies.json"), manifest);
            if aot {
                aot_scripts = files;
                aot_scripts.sort();
            } else {
                for f in files {
                    let n = f.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                    let rel = format!("Library/ScriptAssemblies/{n}");
                    let pdb = f.with_extension("pdb");
                    if development && pdb.is_file() {
                        pak_entries.insert(format!("{}.pdb", rel.trim_end_matches(".dll")), pdb);
                    }
                    pak_entries.insert(rel, f);
                }
            }
        }
        step(&mut r, "Compile player scripts", &mut step_start);

        // ---- .NET runtime (CoreCLR desktop builds): trim unused framework assemblies via `webAssemblies` ----
        match &support.dotnet {
            _ if aot || web => {}
            Ok(files) => {
                let fw_dir = files
                    .iter()
                    .find(|(_, rel)| rel.starts_with("shared/") && rel.ends_with("/System.Private.CoreLib.dll"))
                    .and_then(|(f, _)| f.parent().map(Path::to_path_buf));
                let mut drop_dlls: HashSet<String> = HashSet::new();
                if let Some(fw_dir) = &fw_dir
                    && e.scripts().ready()
                {
                    let mut roots = vec!["System.Private.CoreLib".to_owned()];
                    let link_xml = self.project_root.join("Assets").join("link.xml");
                    if let Ok(xml) = std::fs::read_to_string(&link_xml) {
                        let extra = parse_link_xml(&xml);
                        if !extra.is_empty() {
                            log_info!("Build: preserving {} assembly(ies) from Assets/link.xml", extra.len());
                            roots.extend(extra);
                        }
                    }
                    let scripts_dir = desktop_scripts_dir.clone();
                    let cmd = json!({
                        "cmd": "webAssemblies",
                        "format": "dll",
                        "framework": fw_dir.to_string_lossy(),
                        "managed": support.managed.to_string_lossy(),
                        "scripts": scripts_dir.to_string_lossy(),
                        "roots": roots
                    });
                    let reply = self.with_scripts_renderer(|_| e.scripts().call(&cmd));
                    if let Some(preserved) = reply.get("reflectionPreserved").and_then(Json::as_array)
                        && !preserved.is_empty()
                    {
                        let list: Vec<&str> = preserved.iter().filter_map(Json::as_str).collect();
                        log_info!("Build: preserved reflection-referenced assemblies: {}", list.join(", "));
                    }
                    if let Some(warns) = reply.get("warnings").and_then(Json::as_array) {
                        for w in warns.iter().filter_map(Json::as_str) {
                            log_warn!("Build: {w}");
                            r.warnings.push(w.to_owned());
                        }
                    }
                    if let Some(arr) = reply.get("drop").and_then(Json::as_array) {
                        drop_dlls = arr.iter().filter_map(Json::as_str).map(str::to_owned).collect();
                        if !drop_dlls.is_empty() {
                            let total = reply.get("assemblies").and_then(Json::as_u64).unwrap_or(0);
                            let kept = total.saturating_sub(drop_dlls.len() as u64);
                            log_info!("Build: desktop CoreCLR runtime takes {kept} of its {total} managed assemblies");
                        }
                    }
                }
                let deps_stage_dir = root.join("Library").join("BuildDotnet").join(target.rid());
                for (f, rel) in files {
                    let file_name = f.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                    if rel.starts_with("shared/") && drop_dlls.contains(&file_name) {
                        continue;
                    }
                    if !drop_dlls.is_empty()
                        && rel.starts_with("shared/")
                        && file_name.ends_with(".deps.json")
                        && let Ok(text) = std::fs::read_to_string(f)
                        && let Some(trimmed) = dotnet_deps_without(&text, &drop_dlls)
                    {
                        let staged = deps_stage_dir.join(&file_name);
                        let current = std::fs::read_to_string(&staged).is_ok_and(|t| t == trimmed);
                        if current
                            || (std::fs::create_dir_all(&deps_stage_dir).is_ok()
                                && std::fs::write(&staged, &trimmed).is_ok())
                        {
                            let dst_rel = format!("dotnet/{rel}");
                            if sync_file(&staged, &out_dir.join(&dst_rel), &mut r) {
                                written.insert(dst_rel);
                            }
                            continue;
                        }
                    }
                    let dst_rel = format!("dotnet/{rel}");
                    if sync_file(f, &out_dir.join(&dst_rel), &mut r) {
                        written.insert(dst_rel);
                    }
                }
            }
            Err(err) => r.warnings.push(format!(
                "The .NET runtime was not bundled ({err}); players will need .NET 11 installed for C# scripts"
            )),
        }

        // ---- NativeAOT: ZEngine and the script assemblies compiled into managed/GameAssembly.dll|.so ----
        if aot && !web {
            progress!("NativeAOT compile", 0.0, "dotnet publish (this can take a few minutes)");
            // Runtime directives: reflection there sees only the generic instantiations named ahead of time.
            let rd = aot_dir.join("rd.xml");
            let _ = std::fs::remove_file(&rd);
            if !aot_scripts.is_empty() {
                let cmd = json!({"cmd": "aotDirectives", "dir": aot_dir.join("ScriptAssemblies").to_string_lossy(),
                    "out": rd.to_string_lossy()});
                let reply = self.with_scripts_renderer(|_| e.scripts().call(&cmd));
                if let Some(err) = reply.get("error").and_then(Json::as_str) {
                    r.warnings.push(format!("NativeAOT: no runtime directives for the scripts' generic types ({err})"));
                }
            }
            // dotnet publish reports no progress: the bar moves towards the end of the step as time passes.
            let started = Instant::now();
            let mut tick = || {
                let t = started.elapsed().as_secs_f32();
                self.report_progress("NativeAOT compile", 0.95 * (1.0 - (-t / 60.0).exp()), "")
            };
            match publish_aot(target, &aot_zengine, &aot_scripts, &aot_dir, development, &mut tick) {
                Ok(files) => {
                    for (src, name) in files {
                        let rel = format!("managed/{name}");
                        if sync_file(&src, &out_dir.join(&rel), &mut r) {
                            written.insert(rel);
                        }
                    }
                }
                Err(err) => return fail(r, err),
            }
            step(&mut r, "NativeAOT compile", &mut step_start);
        }

        // ---- Desktop: pack game content into compressed game.pak (ZENGPAK2, incrementally reusing unchanged entries) ----
        let desktop_pak = if !web {
            progress!("Pack game.pak", 0.0, "game.pak");
            let out_hash = {
                use std::hash::Hasher;
                let mut h = std::hash::DefaultHasher::new();
                h.write(out_dir.to_string_lossy().as_bytes());
                h.finish()
            };
            let stamp_path = root.join("Library").join("BuildPak").join(format!("{out_hash:016x}.json"));
            let res = match write_pak_incremental(&pak_entries, &out_dir.join("game.pak"), Some(&stamp_path)) {
                Ok(res) => res,
                Err(err) => return fail(r, format!("Cannot pack game.pak: {err}")),
            };
            r.copied += res.copied as i32;
            r.skipped += res.skipped as i32;
            written.insert("game.pak".to_string());
            step(&mut r, "Pack game.pak", &mut step_start);
            Some(res)
        } else {
            None
        };

        progress!("Finalize", 0.0, "");
        // ---- incremental: files of earlier builds that are not part of this one are removed (Logs stay) ----
        // Skipped for web (web output folder is cleaned/populated below) and when a copy walk stopped early.
        if !web && copy_ok {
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
            remove_empty_dirs(out_dir);
        }
        // File list for the report: external files by their disk size, packed desktop files by their stored size in game.pak.
        for rel in &written {
            if rel == "game.pak" && desktop_pak.is_some() {
                continue;
            }
            let Ok(m) = std::fs::metadata(out_dir.join(rel)) else { continue };
            r.files.push((rel.clone(), category(rel).to_string(), m.len()));
            r.total_size += m.len();
        }
        if let Some(pak_res) = &desktop_pak {
            for (rel, &size) in &pak_res.stored_sizes {
                r.files.push((rel.clone(), category(rel).to_string(), size));
            }
            r.total_size += pak_res.pak_size;
        }
        r.files.sort_by_key(|f| std::cmp::Reverse(f.2));
        step(&mut r, "Finalize", &mut step_start);

        r.success = true;
        let executables = [exe_name.as_str(), "dxc/bin/dxc"];
        #[cfg(unix)]
        if target == Target::Linux {
            use std::os::unix::fs::PermissionsExt;
            for p in executables.map(|x| out_dir.join(x)) {
                if let Ok(m) = std::fs::metadata(&p) {
                    let mut perm = m.permissions();
                    perm.set_mode(perm.mode() | 0o111);
                    let _ = std::fs::set_permissions(&p, perm);
                }
            }
        }
        // Windows file systems do not keep the executable bit: a Linux build goes to Linux as a tar.gz with it.
        if target == Target::Linux && !cfg!(unix) {
            progress!("Pack tar.gz", 0.0, "");
            match write_tar_gz(out_dir, &written, &executables) {
                Ok(archive) => {
                    log_info!("Build: packed into {}", archive.display());
                    r.warnings.push(format!(
                        "Linux build made on Windows: copy {} to the Linux machine and unpack it there (tar xzf); \
                         the folder alone loses the executable bit of {exe_name}",
                        archive.display()
                    ));
                }
                Err(err) => r.warnings.push(format!("Cannot pack the build into a tar.gz: {err}")),
            }
            step(&mut r, "Pack tar.gz", &mut step_start);
        }
        // Web: the page, the player and incremental game.pak directly in the output folder (no Library/WebBuild copy).
        if let Some(player) = &web_player {
            if let Err(err) = pack_web_build(
                self,
                WebPackInput {
                    root: &root,
                    web_out: &web_out,
                    player,
                    web_scripts,
                    web_scripts_dir: &web_scripts_dir,
                    web_mt,
                    pak_entries: &pak_entries,
                },
                &mut r,
            ) {
                return fail(r, err);
            }
            step(&mut r, "Pack web", &mut step_start);
        }
        // "Build And Run" starts the game (a build for another OS does not run here; a web build opens in the
        // browser through the editor's web server).
        self.tools.build_pipeline.last_build_exe = if web {
            web_out.join("index.html")
        } else if target == Target::host() {
            out_dir.join(&exe_name)
        } else {
            PathBuf::new()
        };

        // ---- post-process callbacks ([IPostprocessBuildWithReport]) ----
        progress!("Post-process callbacks", 0.0, "");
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
        self.report_progress("Done", 1.0, "");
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

    /// Starts the last build: its executable, or a web build's page, served by the editor (see
    /// [`crate::web_server`]), in the default browser. False when there is none to run on this machine.
    fn run_last_build(&mut self) -> bool {
        let exe = self.tools.build_pipeline.last_build_exe.clone();
        if exe.as_os_str().is_empty() {
            return false;
        }
        if exe.extension().is_some_and(|x| x == "html") {
            match crate::web_server::serve(exe.parent().unwrap_or(Path::new("."))) {
                Ok(url) => {
                    zengine_platform::os::open_with_default_app(&url);
                }
                Err(err) => {
                    log_error!("{err}");
                    self.set_status(&err, 2);
                }
            }
        } else if !zengine_platform::os::spawn_detached(&exe, &[]) {
            platform::open_with_shell(&exe);
        }
        true
    }

    /// Builds the player into `out_dir`: (success, message). The report is kept and saved to
    /// Library/LastBuildReport.json.
    fn build_player(&mut self, out_dir: &Path) -> (bool, String) {
        let profile_override = (!self.args.build_profile.is_empty()).then_some(self.args.build_profile.as_str());
        let profile_dev =
            self.engine.settings().effective_build_profile(profile_override).is_ok_and(|p| p.development_build);
        let development = profile_dev || self.args.development_build;
        self.begin_progress("Building the player", &out_dir.to_string_lossy(), false, true);
        let report = self.run_build(out_dir, development);
        self.end_progress();
        let lib = self.project_root.join("Library");
        let _ = std::fs::create_dir_all(&lib);
        let _ = zengine_core::files::write_text_file(
            lib.join("LastBuildReport.json"),
            &zengine_editor_core::json_dump(&report.to_json(), 2),
        );
        self.tools.build_pipeline.last_build = report;
        self.tools.build_pipeline.last_build_loaded = true;
        let r = &self.tools.build_pipeline.last_build;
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

    /// Build Profiles' Build / Build And Run: builds into the output folder of the active profile at the next frame.
    fn request_build(&mut self, run: bool) {
        self.tools.build_pipeline.requested = Some(Box::new(move |a: &mut EditorApp| {
            let out = {
                let s = a.engine.settings();
                let profile = s.effective_build_profile(None).expect("default profile");
                s.default_profile_output(&profile, &a.project_root)
            };
            let (ok, err) = a.build_player(&out);
            match (ok, err == BUILD_CANCELLED) {
                (true, _) => a.set_status("Build succeeded", 0),
                (false, true) => a.set_status(BUILD_CANCELLED, 1),
                (false, false) => a.set_status("Build failed — see the report", 2),
            }
            if ok && run {
                a.run_last_build();
            }
        }));
    }

    /// Runs the build [`EditorApp::request_build`] asked for (called before a frame starts).
    fn run_requested_build(&mut self) {
        if let Some(build) = self.tools.build_pipeline.requested.take() {
            build(self);
        }
    }

    /// The Build Player dialog's Build button: builds at the next frame.
    fn request_build_from_dialog(&mut self) {
        self.tools.build_pipeline.requested = Some(Box::new(|a: &mut EditorApp| a.build_from_dialog()));
    }

    /// Builds into `path_buf` and shows the result in the Build Player dialog.
    fn build_from_dialog(&mut self) {
        let out = PathBuf::from(&self.path_buf);
        let (ok, msg) = self.build_player(&out);
        self.dialog_text = if ok || msg == BUILD_CANCELLED { msg } else { format!("Build FAILED\n\n{msg}") };
        if ok {
            self.set_status("Build succeeded", 0);
        }
        self.dialog = Dialog::BuildResult;
    }

    fn draw_build_window(&mut self) {
        self.dock_window(
            "Build Profiles",
            Vec2::new(900.0, 640.0),
            |a| &mut a.show.build,
            |app| app.toolkit_window("Build Profiles", |f, app| app.build_build_profiles_ui(f), None, 0.0, 0.0),
        );
    }
}

pub fn run_build(app: &mut EditorApp, out_dir: &Path, development: bool) -> BuildReport {
    <EditorApp as BuildPipelineExt>::run_build(app, out_dir, development)
}
pub fn run_last_build(app: &mut EditorApp) -> bool {
    <EditorApp as BuildPipelineExt>::run_last_build(app)
}
pub fn build_player(app: &mut EditorApp, out_dir: &Path) -> (bool, String) {
    <EditorApp as BuildPipelineExt>::build_player(app, out_dir)
}
pub fn request_build(app: &mut EditorApp, run: bool) {
    <EditorApp as BuildPipelineExt>::request_build(app, run);
}
pub fn run_requested_build(app: &mut EditorApp) {
    <EditorApp as BuildPipelineExt>::run_requested_build(app);
}
pub fn request_build_from_dialog(app: &mut EditorApp) {
    <EditorApp as BuildPipelineExt>::request_build_from_dialog(app);
}
pub fn build_from_dialog(app: &mut EditorApp) {
    <EditorApp as BuildPipelineExt>::build_from_dialog(app);
}
pub fn draw_build_window(app: &mut EditorApp) {
    <EditorApp as BuildPipelineExt>::draw_build_window(app);
}
