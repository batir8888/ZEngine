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
//! WebGL platform, go into `game.pak`. Build And Run serves the folder on 127.0.0.1 ([`super::web_server`]).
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
use std::process::{Output, Stdio};
use std::time::{Instant, SystemTime};

use serde_json::{Map, json};
use zengine_assets::AssetType;
use zengine_core::{Json, log, log_error, log_info, log_warn};
use zengine_math::Vec2;
use zengine_render::precompile::Outputs;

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
    pub profile: String,
    /// "WindowsStandalone64" | "LinuxStandalone64" | "WebGL".
    pub platform: String,
    /// "CoreCLR" | "NativeAOT".
    pub scripting_backend: String,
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

/// The steps of a build in order, with their weights in the progress bar (rough shares of a first build's time).
const BUILD_STEPS: [(&str, f32); 13] = [
    ("Validate and compile editor scripts", 10.0),
    ("Pre-process callbacks", 1.0),
    ("Copy engine", 8.0),
    ("Import textures", 10.0),
    ("Encode web textures", 15.0),
    ("Compile shaders", 20.0),
    ("Copy content", 20.0),
    ("Compile player scripts", 12.0),
    ("NativeAOT compile", 60.0),
    ("Finalize", 3.0),
    ("Pack tar.gz", 6.0),
    ("Pack web", 6.0),
    ("Post-process callbacks", 1.0),
];

#[derive(Default)]
pub struct State {
    pub last_build: BuildReport,
    pub last_build_loaded: bool,
    /// The executable of the last successful build (Build And Run starts it).
    pub last_build_exe: PathBuf,
    /// A build asked for by the UI, run at the start of the next frame (between frames, where its progress window
    /// can be drawn).
    pub requested: Option<Box<dyn FnOnce(&mut EditorApp)>>,
}

/// The player executable's file name on this platform.
pub fn player_file_name() -> &'static str {
    Target::host().player_file_name()
}

/// A platform players are built for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    Windows,
    Linux,
    /// WebGL 2 in the browser (WebAssembly).
    Web,
}

impl Target {
    /// The platform of this machine.
    pub fn host() -> Target {
        if cfg!(windows) { Target::Windows } else { Target::Linux }
    }

    /// The Build Settings index (0 Windows, 1 Linux, 2 Web); any other is this machine's platform.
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

    /// The report's platform (asmdef platform names).
    pub fn platform(self) -> &'static str {
        match self {
            Target::Windows => "WindowsStandalone64",
            Target::Linux => "LinuxStandalone64",
            Target::Web => "WebGL",
        }
    }

    /// The .NET runtime identifier, also the folder below `players/`. Players for another OS are x64; the web
    /// player has a folder of its own (`players/web/`).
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

    /// The architecture folder of DXC's Windows release (`bin/<arch>`).
    fn dxc_arch(self) -> &'static str {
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

/// The files of the web player (`players/web/`, or a cargo target folder).
const WEB_PLAYER_FILES: [&str; 2] = ["zengine-player.js", "zengine_player.wasm"];

/// The name a web player file goes out as: WebAssembly raw-deflated as `<name>.z` (the pages inflate it with
/// `DecompressionStream("deflate-raw")`; it shrinks to about a third), the rest as it is.
fn web_name(rel: &str) -> String {
    if rel.ends_with(".wasm") { format!("{rel}.z") } else { rel.to_owned() }
}

/// Puts the web player file `src` at `dst` (named by [`web_name`]): a `.wasm` deflated, staged in `staged` and
/// deflated again only when `src` is newer.
fn sync_web_file(src: &Path, staged: &Path, dst: &Path, r: &mut BuildReport) -> bool {
    if !src.to_string_lossy().ends_with(".wasm") {
        return sync_file(src, dst, r);
    }
    let modified = |p: &Path| std::fs::metadata(p).and_then(|m| m.modified()).ok();
    let current = matches!((modified(src), modified(staged)), (Some(s), Some(t)) if t >= s);
    if !current {
        use std::io::Write;
        let deflated = std::fs::read(src).and_then(|bytes| {
            let mut z = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::best());
            z.write_all(&bytes)?;
            z.finish()
        });
        let staged_ok = deflated.and_then(|d| {
            std::fs::create_dir_all(staged.parent().unwrap_or(Path::new("")))?;
            std::fs::write(staged, d)
        });
        if let Err(e) = staged_ok {
            r.warnings.push(format!("Cannot compress {}: {e}", src.display()));
            return false;
        }
    }
    sync_file(staged, dst, r)
}

/// The boot config of the .NET web player, the JSON `dotnet.js` carries between `/*json-start*/` and `/*json-end*/`:
/// where it starts and ends in `js`, and the config. None for a `dotnet.js` without one.
fn web_boot_config(js: &str) -> Option<(usize, usize, Json)> {
    const START: &str = "/*json-start*/";
    let start = js.find(START)? + START.len();
    let end = start + js[start..].find("/*json-end*/")?;
    Some((start, end, serde_json::from_str(&js[start..end]).ok()?))
}

/// The assemblies the .NET web player starts from: its main assembly and the core assemblies of its boot config.
fn web_boot_roots(js: &str) -> Option<Vec<String>> {
    let (_, _, config) = web_boot_config(js)?;
    let mut roots = vec![config.get("mainAssemblyName")?.as_str()?.to_owned()];
    let core = config.pointer("/resources/coreAssembly").and_then(Json::as_array).into_iter().flatten();
    roots.extend(core.filter_map(|a| a.get("name")?.as_str()).map(|n| n.trim_end_matches(".wasm").to_owned()));
    Some(roots)
}

/// `dotnet.js` with its boot config no longer listing the assemblies `drop` (file names).
fn web_boot_without(js: &str, drop: &HashSet<String>) -> Option<String> {
    let (start, end, mut config) = web_boot_config(js)?;
    let list = config.pointer_mut("/resources/assembly")?.as_array_mut()?;
    list.retain(|a| a.get("name").and_then(Json::as_str).is_none_or(|n| !drop.contains(n)));
    Some(format!("{}{}{}", &js[..start], serde_json::to_string_pretty(&config).ok()?, &js[end..]))
}

/// The version of a web build the page names its files by (`{{BUILD_VERSION}}`): a hash of the contents of the
/// files `files` of `web_out`. The page keeps what it downloaded under it (Cache API) and asks for `<file>?v=<it>`,
/// so a rebuilt game is never mixed with files of the previous one, whatever caching the hosting does.
fn web_build_version(web_out: &Path, files: &[(String, u64)]) -> String {
    use std::hash::Hasher;
    let mut h = std::hash::DefaultHasher::new();
    let mut names: Vec<&str> = files.iter().map(|f| f.0.as_str()).collect();
    names.sort_unstable();
    for name in names {
        h.write(name.as_bytes());
        h.write(&std::fs::read(web_out.join(name)).unwrap_or_default());
    }
    format!("{:016x}", h.finish())
}

/// The page of a web build: loads `game.pak` and starts the player (`{{PRODUCT_NAME}}` is the title).
const WEB_INDEX_HTML: &str = include_str!("../../../zengine-player/web/index.html");

/// The page of a web build with scripts: starts the .NET runtime of `_framework/`, which starts the engine.
const WEB_DOTNET_INDEX_HTML: &str = include_str!("../../../zengine-player/web/index-dotnet.html");

/// The folder of the web player with .NET below the web player's (`players/web/dotnet/`): `_framework/`, as
/// managed/ZEngine.Web publishes it.
const WEB_DOTNET_DIR: &str = "dotnet";
/// The folder holding the Web AOT SDK (`libzengine_player.a`, `ZEngine.dll`, `Program.cs`, `NativeSignatures.g.cs`).
const WEB_AOT_SDK_DIR: &str = "aot-sdk";

/// Packs the files `rels` of `dir` into `pak` for the web player: `ZENGPAK2`, the length of the index as a
/// little-endian u32, the JSON index `[{path, size, packed}]`, then the files back to back. A file that deflate makes
/// at least a tenth smaller goes raw-deflated, `packed` bytes long (the page inflates it with
/// `DecompressionStream("deflate-raw")`); the others go as they are, without `packed`. Returns the package's size.
fn write_web_pak(dir: &Path, rels: &BTreeSet<String>, pak: &Path) -> Result<u64, String> {
    use std::io::Write;
    use std::sync::atomic::{AtomicUsize, Ordering};
    let rels: Vec<&String> = rels.iter().collect();
    // Each file as it goes in (its bytes, deflated or not) and its size, compressed on all cores.
    let next = AtomicUsize::new(0);
    let pack = |rel: &str| -> Result<(Vec<u8>, u64, bool), String> {
        let bytes = std::fs::read(dir.join(rel)).map_err(|e| format!("{rel}: {e}"))?;
        let size = bytes.len() as u64;
        let ext = rel.rsplit_once('.').map_or("", |(_, e)| e).to_ascii_lowercase();
        let packed_already = matches!(ext.as_str(), "ogg" | "mp3" | "png" | "jpg" | "jpeg" | "webp" | "lighting");
        if bytes.len() >= 1024 && !packed_already {
            let mut z = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
            if let Ok(d) = z.write_all(&bytes).and_then(|_| z.finish())
                && d.len() * 10 <= bytes.len() * 9
            {
                return Ok((d, size, true));
            }
        }
        Ok((bytes, size, false))
    };
    let workers = std::thread::available_parallelism().map_or(4, |n| n.get()).min(rels.len().max(1));
    let mut packed: Vec<(usize, Result<(Vec<u8>, u64, bool), String>)> = std::thread::scope(|s| {
        let handles: Vec<_> = (0..workers)
            .map(|_| {
                s.spawn(|| {
                    let mut done = Vec::new();
                    loop {
                        let i = next.fetch_add(1, Ordering::Relaxed);
                        let Some(rel) = rels.get(i) else { break done };
                        done.push((i, pack(rel)));
                    }
                })
            })
            .collect();
        handles.into_iter().flat_map(|h| h.join().unwrap_or_default()).collect()
    });
    packed.sort_by_key(|(i, _)| *i);
    let files = packed.into_iter().map(|(_, f)| f).collect::<Result<Vec<_>, String>>()?;
    let index: Vec<Json> = rels
        .iter()
        .zip(&files)
        .map(|(rel, (data, size, deflated))| {
            let mut e = json!({"path": rel, "size": size});
            if *deflated {
                e["packed"] = data.len().into();
            }
            e
        })
        .collect();
    let index = serde_json::to_vec(&index).map_err(|e| e.to_string())?;
    let file = std::fs::File::create(pak).map_err(|e| format!("{}: {e}", pak.display()))?;
    let mut out = std::io::BufWriter::new(file);
    let write_err = |e: std::io::Error| format!("{}: {e}", pak.display());
    out.write_all(b"ZENGPAK2").map_err(write_err)?;
    out.write_all(&(index.len() as u32).to_le_bytes()).map_err(write_err)?;
    out.write_all(&index).map_err(write_err)?;
    for (data, _, _) in &files {
        out.write_all(data).map_err(write_err)?;
    }
    out.flush().map_err(write_err)?;
    Ok(12 + index.len() as u64 + files.iter().map(|(data, _, _)| data.len() as u64).sum::<u64>())
}

/// `text` with the HTML special characters escaped.
fn html_escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// What a player build of one platform takes from the editor's installation.
struct PlayerSupport {
    exe: PathBuf,
    /// The folder whose files go to the build's `managed/` (CoreCLR builds).
    managed: PathBuf,
    /// The `dotnet/` files (source, path below `dotnet/`), or why there are none.
    dotnet: Result<Vec<(PathBuf, String)>, String>,
    /// The shader compiler's installation (`bin/<arch>` of the Windows release, `bin` + `lib` on Linux).
    dxc: Option<PathBuf>,
}

/// Packs the build folder `out_dir` (its files `rels`) into `<out_dir>.tar.gz`, below a folder named like it, with
/// the executable bit on `executables`.
fn write_tar_gz(out_dir: &Path, rels: &BTreeSet<String>, executables: &[&str]) -> Result<PathBuf, String> {
    let name = out_dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "Build".into());
    let archive = out_dir.with_file_name(format!("{name}.tar.gz"));
    let file = std::fs::File::create(&archive).map_err(|e| format!("{}: {e}", archive.display()))?;
    let gz = flate2::write::GzEncoder::new(std::io::BufWriter::new(file), flate2::Compression::default());
    let mut tar = tar::Builder::new(gz);
    for rel in rels {
        let src = out_dir.join(rel);
        let mut f = std::fs::File::open(&src).map_err(|e| format!("{}: {e}", src.display()))?;
        let meta = f.metadata().map_err(|e| e.to_string())?;
        let mut h = tar::Header::new_gnu();
        h.set_size(meta.len());
        h.set_mode(if executables.contains(&rel.as_str()) { 0o755 } else { 0o644 });
        let mtime = meta.modified().ok().and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok());
        h.set_mtime(mtime.map_or(0, |d| d.as_secs()));
        tar.append_data(&mut h, format!("{name}/{rel}"), &mut f).map_err(|e| e.to_string())?;
    }
    let gz = tar.into_inner().map_err(|e| e.to_string())?;
    gz.finish().and_then(|mut w| std::io::Write::flush(&mut w)).map_err(|e| e.to_string())?;
    Ok(archive)
}

/// `dotnet` of an installed .NET SDK: in the .NET roots the runtime host searches, else on PATH.
fn dotnet_sdk() -> Option<PathBuf> {
    let name = if cfg!(windows) { "dotnet.exe" } else { "dotnet" };
    let has_sdk = |exe: &Path| exe.is_file() && exe.parent().is_some_and(|d| d.join("sdk").is_dir());
    let path = std::env::var_os("PATH").unwrap_or_default();
    zengine_script::runtime::dotnet_roots()
        .into_iter()
        .chain(std::env::split_paths(&path))
        .map(|d| d.join(name))
        .find(|exe| has_sdk(exe))
}

/// The project NativeAOT compiles: no sources of its own, ZEngine (its NativeAOT flavor, which exports
/// `zengine_initialize`) and the script assemblies, all rooted (scripts are found through reflection), and with
/// `rd_xml` the runtime directives for the generic instantiations their fields use (`rd.xml` next to it).
fn aot_project(rid: &str, zengine: &Path, scripts: &[PathBuf], rd_xml: bool, development: bool) -> String {
    let xml = |p: &Path| {
        p.to_string_lossy().replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
    };
    let mut refs = String::new();
    for dll in std::iter::once(zengine).chain(scripts.iter().map(PathBuf::as_path)) {
        let name = dll.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let name = xml(Path::new(&name));
        refs.push_str(&format!(
            "    <Reference Include=\"{name}\"><HintPath>{}</HintPath></Reference>\n    <TrimmerRootAssembly \
             Include=\"{name}\" />\n",
            xml(dll)
        ));
    }
    format!(
        r#"<Project Sdk="Microsoft.NET.Sdk">
  <!-- Written by the ZEngine editor for NativeAOT player builds (rewritten by every build). -->
  <PropertyGroup>
    <TargetFramework>net11.0</TargetFramework>
    <OutputType>Library</OutputType>
    <AssemblyName>GameAssembly</AssemblyName>
    <EnableDefaultItems>false</EnableDefaultItems>
    <PublishAot>true</PublishAot>
    <NativeLib>Shared</NativeLib>
    <RuntimeIdentifier>{rid}</RuntimeIdentifier>
    <InvariantGlobalization>true</InvariantGlobalization>
    <SatelliteResourceLanguages>en</SatelliteResourceLanguages>
    <JsonSerializerIsReflectionEnabledByDefault>true</JsonSerializerIsReflectionEnabledByDefault>
    <SuppressTrimAnalysisWarnings>true</SuppressTrimAnalysisWarnings>
    <NoWarn>$(NoWarn);IL2104;IL3053</NoWarn>
    <DebugType>{debug}</DebugType>
{isa}  </PropertyGroup>
  <ItemGroup>
{refs}    <UnmanagedEntryPointsAssembly Include="ZEngine" />
{rd}  </ItemGroup>
</Project>
"#,
        debug = if development { "portable" } else { "none" },
        // SSE4.2 and POPCNT (every x64 CPU since 2009): the math's Vector128 floor/round paths are hardware ones.
        isa = if rid.ends_with("x64") { "    <IlcInstructionSet>x86-64-v2</IlcInstructionSet>\n" } else { "" },
        rd = if rd_xml { "    <RdXmlFile Include=\"rd.xml\" />\n" } else { "" },
    )
}

/// Runs `cmd` to the end like `Command::output`, calling `tick` every 30 ms meanwhile (the progress window); None when
/// `tick` returned true (cancel): the process is killed.
fn output_polled(cmd: &mut std::process::Command, tick: &mut dyn FnMut() -> bool) -> std::io::Result<Option<Output>> {
    use std::io::Read;
    let mut child = cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()?;
    let pipe = |p: Option<Box<dyn Read + Send>>| {
        std::thread::spawn(move || {
            let mut v = Vec::new();
            if let Some(mut p) = p {
                let _ = p.read_to_end(&mut v);
            }
            v
        })
    };
    let stdout = pipe(child.stdout.take().map(|p| Box::new(p) as Box<dyn Read + Send>));
    let stderr = pipe(child.stderr.take().map(|p| Box::new(p) as Box<dyn Read + Send>));
    loop {
        if let Some(status) = child.try_wait()? {
            let stdout = stdout.join().unwrap_or_default();
            let stderr = stderr.join().unwrap_or_default();
            return Ok(Some(Output { status, stdout, stderr }));
        }
        if tick() {
            let _ = child.kill();
            let _ = child.wait();
            return Ok(None);
        }
        std::thread::sleep(std::time::Duration::from_millis(30));
    }
}

/// Compiles ZEngine and the script assemblies with NativeAOT (`dotnet publish` in `dir`, with `dir/rd.xml` when it
/// is there): the game library and, in development builds, its symbols, as (file, name in `managed/`).
fn publish_aot(
    target: Target,
    zengine: &Path,
    scripts: &[PathBuf],
    dir: &Path,
    development: bool,
    tick: &mut dyn FnMut() -> bool,
) -> Result<Vec<(PathBuf, String)>, String> {
    let dotnet = dotnet_sdk().ok_or(
        "NativeAOT needs the .NET 11 SDK (https://dot.net), and the platform linker: Visual Studio's \"Desktop \
         development with C++\" on Windows, clang or gcc on Linux",
    )?;
    let project = dir.join("GameAssembly.csproj");
    let publish = dir.join("publish");
    let _ = std::fs::remove_dir_all(&publish);
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let rd_xml = dir.join("rd.xml").is_file();
    zengine_core::files::write_text_file(&project, &aot_project(target.rid(), zengine, scripts, rd_xml, development))
        .map_err(|e| format!("{}: {e}", project.display()))?;
    let mut cmd = std::process::Command::new(&dotnet);
    cmd.arg("publish").arg(&project).args(["-c", "Release", "-nologo", "-v:minimal", "-o"]).arg(&publish);
    cmd.env("DOTNET_CLI_TELEMETRY_OPTOUT", "1").env("DOTNET_NOLOGO", "1").current_dir(dir);
    // The NativeAOT build finds MSVC's linker through vcvarsall.bat, which runs vswhere from PATH.
    if cfg!(windows)
        && let Some(pf) = std::env::var_os("ProgramFiles(x86)")
    {
        let installer = PathBuf::from(pf).join("Microsoft Visual Studio").join("Installer");
        let path = std::env::var_os("PATH").unwrap_or_default();
        let joined = std::env::join_paths(std::iter::once(installer).chain(std::env::split_paths(&path)));
        if let Ok(p) = joined {
            cmd.env("PATH", p);
        }
    }
    log_info!("Build: NativeAOT compile ({} publish {})", dotnet.display(), project.display());
    let out = output_polled(&mut cmd, tick).map_err(|e| format!("Cannot run {}: {e}", dotnet.display()))?;
    let Some(out) = out else { return Err(BUILD_CANCELLED.into()) };
    let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    let lib =
        if target == Target::Windows { zengine_script::AOT_LIBRARY_WINDOWS } else { zengine_script::AOT_LIBRARY_LINUX };
    if !out.status.success() || !publish.join(lib).is_file() {
        let mut errors: Vec<&str> = Vec::new();
        for l in text.lines().map(str::trim).filter(|l| l.contains("error")) {
            if !errors.contains(&l) && errors.len() < 20 {
                errors.push(l);
            }
        }
        let tail: Vec<&str> = text.lines().rev().take(30).collect::<Vec<_>>().into_iter().rev().collect();
        let detail = if errors.is_empty() { tail.join("\n") } else { errors.join("\n") };
        return Err(format!("NativeAOT compilation failed ({}):\n{detail}", project.display()));
    }
    let symbols = if target == Target::Windows { "GameAssembly.pdb" } else { "GameAssembly.so.dbg" };
    let mut files = vec![(publish.join(lib), lib.to_string())];
    if development && publish.join(symbols).is_file() {
        files.push((publish.join(symbols), symbols.to_string()));
    }
    Ok(files)
}

/// Finds a .NET 11 SDK with the `wasm-tools` workload installed (for Web Mono AOT builds): `ZENGINE_WASM_DOTNET`,
/// `rust/.dotnet` next to the workspace/editor, or the system SDK.
fn web_wasm_dotnet_sdk(exe_dir: &Path) -> Option<PathBuf> {
    let name = if cfg!(windows) { "dotnet.exe" } else { "dotnet" };
    let has_wasm_tools = |exe: &Path| {
        exe.is_file()
            && exe
                .parent()
                .map(|r| r.join("packs").join("Microsoft.NET.Runtime.MonoAOTCompiler.Task").is_dir())
                .unwrap_or(false)
    };
    if let Ok(env_root) = std::env::var("ZENGINE_WASM_DOTNET") {
        let p = PathBuf::from(&env_root);
        let exe = if p.is_file() { p } else { p.join(name) };
        if has_wasm_tools(&exe) {
            return Some(exe);
        }
    }
    for anc in exe_dir.ancestors().take(5) {
        for sub in ["rust/.dotnet", ".dotnet", "wasm-dotnet"] {
            let exe = anc.join(sub).join(name);
            if has_wasm_tools(&exe) {
                return Some(exe);
            }
        }
    }
    dotnet_sdk().filter(|exe| has_wasm_tools(exe))
}

/// Generates a `Microsoft.NET.Sdk.WebAssembly` project that AOT-compiles `ZEngine.dll` and all player script
/// assemblies together with `libzengine_player.a` into a native WebAssembly `dotnet.native.wasm`.
fn web_aot_project(sdk_dir: &Path, scripts: &[PathBuf], multithreading: bool) -> String {
    let xml = |p: &Path| {
        p.to_string_lossy().replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
    };
    let mut refs =
        format!("    <Reference Include=\"ZEngine\" HintPath=\"{}\" />\n", xml(&sdk_dir.join("ZEngine.dll")));
    let mut roots = String::from("    <TrimmerRootAssembly Include=\"ZEngine\" />\n");
    for dll in scripts {
        let name = dll.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        refs.push_str(&format!("    <Reference Include=\"{}\" HintPath=\"{}\" />\n", xml(Path::new(&name)), xml(dll)));
        roots.push_str(&format!("    <TrimmerRootAssembly Include=\"{}\" />\n", xml(Path::new(&name))));
    }
    let mt_prop = if multithreading { "    <WasmEnableThreads>true</WasmEnableThreads>\n" } else { "" };
    let mt_ld = if multithreading { " -pthread -sPTHREAD_POOL_SIZE=4" } else { "" };
    format!(
        r#"<Project Sdk="Microsoft.NET.Sdk.WebAssembly">
  <!-- Written by the ZEngine editor for full Web Mono AOT builds (rewritten by every build). -->
  <PropertyGroup>
    <TargetFramework>net11.0</TargetFramework>
    <LangVersion>15.0</LangVersion>
    <OutputType>Exe</OutputType>
    <AssemblyName>ZEngine.Web</AssemblyName>
    <RootNamespace>ZEngine.Web</RootNamespace>
    <EnableDefaultItems>false</EnableDefaultItems>
    <AllowUnsafeBlocks>true</AllowUnsafeBlocks>
    <InvariantGlobalization>true</InvariantGlobalization>
    <SatelliteResourceLanguages>en</SatelliteResourceLanguages>
    <PublishTrimmed>true</PublishTrimmed>
    <TrimMode>partial</TrimMode>
    <CompressionEnabled>false</CompressionEnabled>
    <WasmFingerprintAssets>false</WasmFingerprintAssets>
    <WasmBuildNative>true</WasmBuildNative>
    <RunAOTCompilation>true</RunAOTCompilation>
    <WasmStripILAfterAOT>true</WasmStripILAfterAOT>
    <WasmEnableSIMD>true</WasmEnableSIMD>
{mt_prop}    <WasmNativeDebugSymbols>false</WasmNativeDebugSymbols>
    <WasmNativeStrip>false</WasmNativeStrip>
    <EmccStackSize>8MB</EmccStackSize>
    <EmccInitialHeapSize>268435456</EmccInitialHeapSize>
    <EmccExtraLDFlags>-msimd128 -sMALLOC=mimalloc -sUSE_WEBGL2=1 -sMIN_WEBGL_VERSION=2 -sMAX_WEBGL_VERSION=2 -sFULL_ES3=1 -sGROWABLE_ARRAYBUFFERS=0 -sBINARYEN_EXTRA_PASSES=--translate-to-exnref -lEGL -lGL --use-port=emdawnwebgpu -sERROR_ON_UNDEFINED_SYMBOLS=0 --profiling-funcs{mt_ld}</EmccExtraLDFlags>
  </PropertyGroup>
  <ItemGroup>
    <Compile Include="{program}" />
    <Compile Include="{sigs}" />
{refs}{roots}    <NativeFileReference Include="{native_lib}" />
    <EmccExportedFunction Include="_zengine_audio_render" />
  </ItemGroup>
</Project>
"#,
        program = xml(&sdk_dir.join("Program.cs")),
        sigs = xml(&sdk_dir.join("NativeSignatures.g.cs")),
        native_lib = xml(&sdk_dir.join("libzengine_player.a")),
    )
}

/// Compiles `ZEngine.dll` and all game script assemblies into native WebAssembly with Mono AOT (`dotnet publish`).
/// Returns the published directory containing `_framework/`.
fn publish_web_aot(
    exe_dir: &Path,
    sdk_dir: &Path,
    scripts: &[PathBuf],
    dir: &Path,
    multithreading: bool,
    tick: &mut dyn FnMut() -> bool,
) -> Result<PathBuf, String> {
    let dotnet = web_wasm_dotnet_sdk(exe_dir).ok_or(
        "Web Mono AOT needs the .NET 11 SDK with the wasm-tools workload (run scripts/fetch-dotnet-wasm.ps1 or set \
         ZENGINE_WASM_DOTNET).",
    )?;
    let dotnet_root = dotnet.parent().ok_or("Invalid dotnet path")?;
    let em_cache = dotnet_root.join("emcache");
    if !em_cache.join("sysroot").is_dir() {
        return Err(format!(
            "Emscripten cache {} is not initialized: run scripts/players.ps1 -Rid web once to prepare it.",
            em_cache.display()
        ));
    }
    let project = dir.join("ZEngine.Web.csproj");
    let publish = dir.join("publish");
    let _ = std::fs::remove_dir_all(&publish);
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    zengine_core::files::write_text_file(&project, &web_aot_project(sdk_dir, scripts, multithreading))
        .map_err(|e| format!("{}: {e}", project.display()))?;
    let mut cmd = std::process::Command::new(&dotnet);
    let cache_prop = format!("-p:WasmCachePath={}{}", em_cache.display(), std::path::MAIN_SEPARATOR);
    cmd.arg("publish")
        .arg(&project)
        .args(["-c", "Release", "-nologo", "-v:minimal", "-o"])
        .arg(&publish)
        .arg(&cache_prop);
    cmd.env("DOTNET_ROOT", dotnet_root)
        .env("DOTNET_MULTILEVEL_LOOKUP", "0")
        .env("DOTNET_CLI_TELEMETRY_OPTOUT", "1")
        .env("DOTNET_NOLOGO", "1")
        .current_dir(dir);
    log_info!("Build: Web Mono AOT compile ({} publish {})", dotnet.display(), project.display());
    let out = output_polled(&mut cmd, tick).map_err(|e| format!("Cannot run {}: {e}", dotnet.display()))?;
    let Some(out) = out else { return Err(BUILD_CANCELLED.into()) };
    let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    let fw_root = publish.join("wwwroot");
    if !out.status.success() || !fw_root.join("_framework").join("dotnet.js").is_file() {
        let mut errors: Vec<&str> = Vec::new();
        for l in text.lines().map(str::trim).filter(|l| l.contains("error")) {
            if !errors.contains(&l) && errors.len() < 20 {
                errors.push(l);
            }
        }
        let tail: Vec<&str> = text.lines().rev().take(30).collect::<Vec<_>>().into_iter().rev().collect();
        let detail = if errors.is_empty() { tail.join("\n") } else { errors.join("\n") };
        return Err(format!("Web Mono AOT compilation failed ({}):\n{detail}", project.display()));
    }
    Ok(fw_root)
}

/// The report category of a file of the build (C++ `Category`).
fn category(rel: &str) -> &'static str {
    let p = Path::new(rel);
    let e = p.extension().map(|e| format!(".{}", e.to_string_lossy().to_lowercase())).unwrap_or_default();
    let top = rel.split('/').next().unwrap_or("");
    match e.as_str() {
        ".meta" => return "Metadata",
        _ if rel.starts_with("Library/ShaderCache/") => return "Shaders",
        _ if rel.starts_with("managed/GameAssembly.") => return "Scripts",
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
/// `p` with `.` and `..` resolved lexically (glTF image URIs may climb out of the model's folder).
fn lexical_normal(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                out.pop();
            }
            c => out.push(c),
        }
    }
    out
}

fn rel_path(p: &Path, base: &Path) -> String {
    p.strip_prefix(base).unwrap_or(p).to_string_lossy().replace('\\', "/")
}

/// The extension of a file, or of the asset a .meta file belongs to (lowercase, with the dot).
/// The baked lighting file `src` (asset path `rel`) in the packed form builds ship: BC6H UF16 lightmaps on desktop
/// (`Library/BuildLighting/bc6h/`) or planar half floats for web (`Library/BuildLighting/`), deflated; None for
/// other files and for one that is packed already or unreadable (it goes as it is).
fn packed_lighting(src: &Path, root: &Path, rel: &str, bc6h: bool) -> Option<PathBuf> {
    if !rel.to_ascii_lowercase().ends_with(".lighting") {
        return None;
    }
    let staged = if bc6h {
        root.join("Library").join("BuildLighting").join("bc6h").join(rel)
    } else {
        root.join("Library").join("BuildLighting").join(rel)
    };
    let modified = |p: &Path| std::fs::metadata(p).and_then(|m| m.modified()).ok();
    let is_v3 = |p: &Path| -> bool {
        use std::io::Read;
        let mut magic = [0u8; 8];
        std::fs::File::open(p)
            .is_ok_and(|mut f| f.read_exact(&mut magic).is_ok() && magic == *zengine_gi::data::PACKED_MAGIC_V3)
    };
    if let (Some(s), Some(t)) = (modified(src), modified(&staged))
        && t >= s
        && is_v3(&staged)
    {
        return Some(staged); // packed by an earlier build
    }
    let bytes = std::fs::read(src).ok()?;
    if zengine_gi::data::is_packed_magic(&bytes) {
        return None;
    }
    let Some(data) = zengine_gi::LightingData::from_bytes(&bytes) else {
        log_warn!("Build: {rel} is not lighting data, copied as it is");
        return None;
    };
    let packed = if bc6h {
        data.to_packed_bc6h(|texels, w, h| zengine_basisu_encode::encode_bc6h(texels, w, h, 1))
    } else {
        data.to_packed()
    };
    std::fs::create_dir_all(staged.parent()?).ok()?;
    std::fs::write(&staged, packed).ok()?;
    Some(staged)
}

/// Compiles an editable `.zmodel` source file into a compact GLB binary cached in `Library/BuildModels/`
/// so shipped desktop and web players load it with `zengine-anim`'s GLB reader without linking `zengine-model`.
fn packed_zmodel(src: &Path, root: &Path, rel: &str) -> Option<PathBuf> {
    if !rel.to_ascii_lowercase().ends_with(".zmodel") {
        return None;
    }
    let staged = root.join("Library").join("BuildModels").join(rel);
    let modified = |p: &Path| std::fs::metadata(p).and_then(|m| m.modified()).ok();
    if let (Some(s), Some(t)) = (modified(src), modified(&staged))
        && t >= s
    {
        return Some(staged);
    }
    let doc = match zengine_model::ModelDocument::load_file(src) {
        Ok(d) => d,
        Err(e) => {
            log_warn!("Build: failed to load .zmodel {rel}: {e}");
            return None;
        }
    };
    let glb = match zengine_model::glb::export_glb_bytes(&doc) {
        Ok(b) => b,
        Err(e) => {
            log_warn!("Build: failed to compile .zmodel {rel} to GLB: {e}");
            return None;
        }
    };
    std::fs::create_dir_all(staged.parent()?).ok()?;
    std::fs::write(&staged, glb).ok()?;
    Some(staged)
}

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

    /// The folder holding the Web AOT SDK (`libzengine_player.a`, `ZEngine.dll`, `Program.cs`, `NativeSignatures.g.cs`).
    fn web_aot_sdk_dir(&self, multithreading: bool) -> Result<PathBuf, String> {
        let complete = |d: &Path| {
            d.join("libzengine_player.a").is_file()
                && d.join("ZEngine.dll").is_file()
                && d.join("Program.cs").is_file()
                && d.join("NativeSignatures.g.cs").is_file()
        };
        let rid = if multithreading { "web-mt" } else { Target::Web.rid() };
        let dir = self.players_dir().join(rid).join(WEB_AOT_SDK_DIR);
        if complete(&dir) {
            return Ok(dir);
        }
        let dev_sub = if multithreading { "aot-sdk-mt" } else { WEB_AOT_SDK_DIR };
        let dev = self.exe_dir.parent().map(|t| t.join("wasm32-unknown-emscripten").join(dev_sub));
        dev.filter(|d| complete(d)).ok_or_else(|| {
            format!(
                "The Web AOT SDK was not found: {} is missing. Build it with scripts/players.ps1 -Rid {rid}.",
                dir.join("libzengine_player.a").display()
            )
        })
    }

    /// Builds the player into `out_dir` (C++ `RunBuild`).
    pub fn run_build(&mut self, out_dir: &Path, development: bool) -> BuildReport {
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
            let server = profile.server_build || self.args.server_build;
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
                    "NativeAOT compile" => aot,
                    "Compile player scripts" => true,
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
        let web_scripts = web && e.script_assembly_path().exists() && e.scripts().ready();
        // Scripting backend: --scripting-backend, else the Build Profile choice. On Web with C# scripts, `aot`
        // runs full Mono AOT compilation of ZEngine and all game scripts into `dotnet.native.wasm`.
        let want_aot = match self.args.scripting_backend.as_str() {
            "aot" => true,
            "coreclr" => false,
            "" => profile.scripting_backend == 1,
            other => return fail(r, format!("Unknown scripting backend '{other}' (coreclr, aot)")),
        };
        let aot = want_aot && !web;
        let web_aot = want_aot && web_scripts;
        let web_aot_sdk = if web_aot {
            match self.web_aot_sdk_dir(web_mt) {
                Ok(d) => Some(d),
                Err(err) => return fail(r, err),
            }
        } else {
            None
        };
        let mut web_player = if web && !web_aot {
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
        r.scripting_backend = if web_aot {
            "MonoAOT"
        } else if web_scripts {
            "Mono"
        } else if web {
            "None"
        } else if aot {
            "NativeAOT"
        } else {
            "CoreCLR"
        }
        .into();
        if web && (profile.server_build || self.args.server_build) {
            return fail(r, "Dedicated servers are not built for the web: choose Windows or Linux.".into());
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
        // Web: the game folder is staged in the project, then packed into the output folder's game.pak.
        let web_out = out_dir.to_path_buf();
        let staging = self.project_root.join("Library").join("WebBuild");
        let out_dir: &Path = if web { &staging } else { out_dir };
        if web && let Err(err) = std::fs::create_dir_all(out_dir) {
            return fail(r, format!("Cannot create {}: {err}", out_dir.display()));
        }
        let mut written: BTreeSet<String> = BTreeSet::new(); // relative paths that belong to this build
        let mut copy_ok = true; // false when a directory walk stopped early
        let mut put = |r: &mut BuildReport, src: &Path, rel: &str| {
            if sync_file(src, &out_dir.join(rel), r) {
                written.insert(rel.to_string());
            }
        };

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
                            let meta = crate::panels::exe_resources::ExeMeta {
                                company,
                                product: product_raw,
                                version,
                                file_name: exe_name.clone(),
                                icon_path,
                            };
                            if let Err(err) = crate::panels::exe_resources::stamp_windows_exe(&staged, &meta) {
                                if meta.icon_path.is_some() {
                                    r.warnings
                                        .push(format!("Cannot embed player icon ({err}); stamping metadata only"));
                                    let _ = std::fs::copy(&support.exe, &staged);
                                    let no_icon = crate::panels::exe_resources::ExeMeta { icon_path: None, ..meta };
                                    if let Err(e2) = crate::panels::exe_resources::stamp_windows_exe(&staged, &no_icon)
                                    {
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
                    put(&mut r, &staged, &exe_name);
                } else {
                    put(&mut r, &support.exe, &exe_name);
                }
            } else {
                put(&mut r, &support.exe, &exe_name);
            }
        }
        let server = profile.server_build || self.args.server_build;
        if server {
            // The player starts as a dedicated server; graphics-only and audio content is left out.
            let boot = self.project_root.join("Library").join("ServerBoot.json");
            let _ = std::fs::create_dir_all(boot.parent().unwrap_or(Path::new("")));
            let _ = zengine_core::files::write_text_file(&boot, "{\n  \"server\": true\n}\n");
            put(&mut r, &boot, "boot.json");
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
                            put(&mut r, &f, &format!("dxc/{}", rel_path(&f, dxc)));
                        }
                        if let Some(err) = err {
                            r.warnings.push(format!("Shader compiler copy incomplete: {err}"));
                        }
                    }
                    for f in std::fs::read_dir(dxc).into_iter().flatten().filter_map(|x| x.ok().map(|x| x.path())) {
                        let n = f.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                        if f.is_file() && (n.starts_with("LICENSE") || n.starts_with("LICENCE")) {
                            put(&mut r, &f, &format!("dxc/{n}"));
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
                    put(&mut r, &f, &format!("managed/{n}"));
                }
            }
        }
        // The .NET runtime goes along in dotnet/: the managed layer is framework-dependent, and players should not
        // have to install .NET for the scripts to run.
        match &support.dotnet {
            _ if aot || web => {}
            Ok(files) => {
                for (i, (f, rel)) in files.iter().enumerate() {
                    progress!("Copy engine", 0.3 + 0.7 * i as f32 / files.len() as f32, rel);
                    put(&mut r, f, &format!("dotnet/{rel}"));
                }
            }
            Err(err) => r.warnings.push(format!(
                "The .NET runtime was not bundled ({err}); players will need .NET 11 installed for C# scripts"
            )),
        }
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
                put(&mut r, &f, &rel);
            }
        }
        step(&mut r, "Copy engine", &mut step_start);

        // ---- texture import cache: every texture decoded (and compressed) now, so the player loads ready data ----
        // (web builds: the files that go in place of the BC ones, by the path of the import cache they replace)
        let mut web_textures: BTreeMap<String, PathBuf> = BTreeMap::new();
        if !server {
            progress!("Import textures", 0.0, "");
            let mut db = self.db();
            let textures: Vec<String> =
                db.all().iter().filter(|x| x.asset_type == AssetType::Texture).map(|x| x.guid.to_string()).collect();
            let decoded = db.import_textures(&textures, false);
            drop(db);
            if decoded > 0 {
                log_info!("Build: imported {decoded} texture(s) into the cache");
            }
            step(&mut r, "Import textures", &mut step_start);

            // ---- web textures: the BC import cache of each compressed texture goes as an ETC1S KTX2 file, which
            // the player transcodes to what the GPU samples (BC, ETC2, ASTC, else RGBA8), staged in
            // Library/BuildTextures and kept for the next build while the source and its settings stay ----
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
                        let is_bc = zengine_assets::import::texture_cache_format(&job.cache)
                            .is_some_and(zengine_assets::TextureFormat::is_bc);
                        let web_cap = job.settings.effective_web_max_size();
                        if !is_bc && (job.settings.web_max_size <= 0 || web_cap >= job.settings.max_size) {
                            return;
                        }
                        let file = staging.join(guid).join(format!("texture-{web_cap}.ptex"));
                        let settings = zengine_assets::import::settings_hash(&job.settings);
                        let stamp = zengine_assets::import::source_stamp(&job.file);
                        let current = zengine_assets::import::texture_cache_current(&file, stamp, settings);
                        let made = current
                            || if is_bc {
                                zengine_basisu_encode::basis_texture_cache(job).is_some_and(|bytes| {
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
                        web_textures.insert(format!("Library/Imported/{guid}/texture.ptex"), file);
                    }
                }
                log_info!(
                    "Build: {} texture(s) go as ETC1S ({} encoded now)",
                    web_textures.len(),
                    encoded.into_inner()
                );
                step(&mut r, "Encode web textures", &mut step_start);
            }
            progress!("Compile shaders", 0.0, "Built-in programs, material variants and compute kernels");

            // ---- shaders: the built-in programs, the variants of the shaders the materials use and the compute
            // kernels, compiled into Library/ShaderCache so that the player does not run DXC for them (the variants
            // of shader_feature keywords no material enables are stripped)
            // (web builds: WebGPU's, which are those of the other platforms, and WebGL 2's, without compute kernels
            // and visual effects, which need compute)
            let staging =
                self.project_root.join("Library").join(if web { "ShaderVariantsWeb" } else { "ShaderVariants" });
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
            // The own backends reflect DXC's listing of the DXIL: Vulkan on Linux and WebGPU in browsers too, which
            // runs the WGSL translated here.
            let outputs = if web { Outputs::WEBGPU } else { Outputs::DESKTOP };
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

        // ---- OBJ meshes: parsed into their import cache, which goes in place of the OBJ files (below) ----
        {
            let mut db = self.db();
            let objs: Vec<String> = db
                .all()
                .iter()
                .filter(|x| x.asset_type == AssetType::Mesh && x.path.to_ascii_lowercase().ends_with(".obj"))
                .map(|x| x.guid.to_string())
                .collect();
            for g in &objs {
                db.load_mesh(g);
            }
        }

        // ---- sources left out: textures and OBJ meshes go as their import cache alone when it is up to date (the
        // player reads it without the source; CacheOnlyAssets.json gives its asset database their records), and the
        // import cache goes only for assets the project still has (it keeps the cache of deleted ones) ----
        let (cache_only, live) = {
            let db = self.db();
            let live: HashSet<String> = db.all().iter().map(|x| x.guid.to_string()).collect();
            // Images a model loads as plain files (glTF URIs, FBX textures it does not embed) go as they are.
            let model_images: HashSet<PathBuf> = db
                .all()
                .iter()
                .filter(|x| x.asset_type == AssetType::Model)
                .flat_map(|x| zengine_anim::model_external_images(&db.absolute_path(&x.path)))
                .map(|p| lexical_normal(&p))
                .collect();
            let cache_only: BTreeMap<String, String> = db
                .all()
                .iter()
                .filter(|x| !(server && x.asset_type == AssetType::Texture)) // servers ship no textures
                .filter(|x| !model_images.contains(&lexical_normal(&db.absolute_path(&x.path))))
                .filter(|x| db.current_import_cache(x).is_some())
                .map(|x| (x.path.clone(), x.guid.to_string()))
                .collect();
            (cache_only, live)
        };

        // ---- content (everything under Assets but script sources, assembly definitions and the sources above) ----
        progress!("Copy content", 0.0, "");
        let root = self.project_root.clone();
        let is_script = |p: &Path| matches!(inner_ext(p).as_str(), ".cs" | ".asmdef" | ".asmref");
        let (files, err) = walk_files(&root.join("Assets"));
        let n = files.len().max(1) as f32;
        for (i, f) in files.iter().enumerate() {
            if is_script(f) || server_skips(f) {
                continue;
            }
            let rel = rel_path(f, &root);
            if cache_only.contains_key(&rel) {
                continue;
            }
            progress!("Copy content", 0.6 * i as f32 / n, &rel);
            let packed = packed_lighting(f, &root, &rel, !web)
                .or_else(|| packed_zmodel(f, &root, &rel))
                .unwrap_or_else(|| f.clone());
            put(&mut r, &packed, &rel);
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
            progress!("Copy content", 0.6, &format!("Packages/{name}"));
            let (files, err) = walk_files(&dir);
            for f in files {
                let rel = rel_path(&f, &dir);
                if rel.contains("~/") || rel.starts_with('.') {
                    continue; // Samples~, .git, ...
                }
                let rel = format!("Packages/{name}/{rel}");
                if is_script(&f) || server_skips(&f) || cache_only.contains_key(&rel) {
                    continue;
                }
                put(&mut r, &packed_lighting(&f, &root, &rel, !web).unwrap_or(f), &rel);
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
            let _ = zengine_core::files::write_text_file(&index, &text);
            put(&mut r, &index, zengine_assets::CACHE_ONLY_ASSETS);
            log_info!("Build: {} source file(s) left out, their import cache goes instead", cache_only.len());
        }
        // Artifacts of imported assets (texture cache, ScriptedImporter output): the player loads them as they are.
        let (files, err) = walk_files(&root.join("Library").join("Imported"));
        let n = files.len().max(1) as f32;
        for (i, f) in files.iter().enumerate() {
            if server && f.file_name().is_some_and(|n| n == "texture.ptex") {
                continue; // servers draw nothing
            }
            let rel = rel_path(f, &root);
            if rel.split('/').nth(2).is_none_or(|guid| !live.contains(guid)) {
                continue; // the cache of an asset that was deleted or got another GUID
            }
            progress!("Copy content", 0.8 + 0.2 * i as f32 / n, &rel);
            put(&mut r, web_textures.get(&rel).unwrap_or(f), &rel);
        }
        if let Some(err) = err {
            copy_ok = false;
            r.warnings.push(format!("Imported-asset copy aborted: {err}"));
        }
        if profile.override_scenes {
            let mut ps = e.settings().clone();
            ps.build_scenes = profile.scenes.clone();
            if let Some(first) = r.scenes.first() {
                ps.start_scene = first.clone();
            }
            let text = crate::json_dump(&ps.to_json(), 2);
            let staged = root.join("Library").join("BuildProjectSettings.json");
            let unchanged = zengine_core::files::read_text_file(&staged).is_ok_and(|cur| cur == text);
            if !unchanged {
                let _ = zengine_core::files::write_text_file(&staged, &text);
            }
            put(&mut r, &staged, "ProjectSettings/ProjectSettings.json");
        } else {
            put(
                &mut r,
                &root.join("ProjectSettings").join("ProjectSettings.json"),
                "ProjectSettings/ProjectSettings.json",
            );
        }
        // Every scene of the build list must have been copied (or it would be missing in the player).
        for s in r.scenes.clone() {
            if !written.contains(&s.replace('\\', "/")) {
                return fail(r, format!("Scene was not copied into the build: {s}"));
            }
        }
        step(&mut r, "Copy content", &mut step_start);
        progress!("Compile player scripts", 0.0, "C# (Roslyn), without ZENGINE_EDITOR");

        // ---- scripts for the player (no ZENGINE_EDITOR, editor-only assemblies left out, optimized) ----
        // NativeAOT / Web Mono AOT compile them in Library/[Web]AotBuild; only their manifest goes into the build.
        let aot_dir = root.join("Library").join(if web_aot { "WebAotBuild" } else { "AotBuild" });
        let any_aot = aot || web_aot;
        if aot && !e.scripts().ready() {
            return fail(
                r,
                "NativeAOT needs the scripts compiled, and the .NET runtime of the editor is not running".into(),
            );
        }
        let mut aot_scripts = Vec::new();
        if web && !web_scripts && e.script_assembly_path().exists() {
            r.warnings.push(
                "The editor's .NET runtime is not running: the web build takes the player without .NET and runs \
                 without its C# scripts"
                    .into(),
            );
        }
        if e.script_assembly_path().exists() && e.scripts().ready() {
            let scripts_out = if any_aot {
                aot_dir.join("ScriptAssemblies")
            } else {
                out_dir.join("Library").join("ScriptAssemblies")
            };
            if any_aot {
                let _ = std::fs::remove_dir_all(&scripts_out);
            }
            let _ = std::fs::create_dir_all(&scripts_out);
            let mut defines = e.settings().defines_for_profile(&profile);
            if development && !defines.iter().any(|d| d == "DEVELOPMENT_BUILD") {
                defines.push("DEVELOPMENT_BUILD".into());
            }
            if server && !defines.iter().any(|d| d == "ZENGINE_SERVER") {
                defines.push("ZENGINE_SERVER".into());
            }
            match e.scripts().compile_project(&root, &scripts_out, &r.platform, &defines) {
                Err(diag) => return fail(r, format!("Script compilation for the player failed:\n{diag}")),
                Ok(diag) if !diag.is_empty() => r.warnings.push(diag),
                Ok(_) => {}
            }
            if any_aot {
                aot_scripts = std::fs::read_dir(&scripts_out)
                    .into_iter()
                    .flatten()
                    .filter_map(|x| x.ok().map(|x| x.path()))
                    .filter(|f| f.extension().is_some_and(|x| x == "dll"))
                    .collect();
                aot_scripts.sort();
                let manifest = "Library/ScriptAssemblies/Assemblies.json";
                if sync_file(&scripts_out.join("Assemblies.json"), &out_dir.join(manifest), &mut r) {
                    written.insert(manifest.into());
                }
            } else if let Ok(rd) = std::fs::read_dir(&scripts_out) {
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
        } else if let Some(sdk_dir) = &web_aot_sdk {
            progress!("NativeAOT compile", 0.0, "Mono AOT -> WebAssembly (dotnet publish)");
            let started = Instant::now();
            let exe_dir = self.exe_dir.clone();
            let mut tick = || {
                let t = started.elapsed().as_secs_f32();
                self.report_progress("NativeAOT compile", 0.95 * (1.0 - (-t / 90.0).exp()), "")
            };
            match publish_web_aot(&exe_dir, sdk_dir, &aot_scripts, &aot_dir, web_mt, &mut tick) {
                Ok(fw_root) => web_player = Some(fw_root),
                Err(err) => return fail(r, err),
            }
            step(&mut r, "NativeAOT compile", &mut step_start);
        }

        progress!("Finalize", 0.0, "");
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
        // Web: the page, the player and game.pak in the output folder (the staged game stays for the next build).
        if let Some(player) = &web_player {
            progress!("Pack web", 0.0, "game.pak");
            let mut files = Vec::new();
            match write_web_pak(out_dir, &written, &web_out.join("game.pak")) {
                Ok(size) => files.push(("game.pak".to_string(), size)),
                Err(err) => return fail(r, format!("Cannot pack the game: {err}")),
            }
            // The player of the other kind may be left from an earlier build, and files of earlier versions of this
            // one (uncompressed before 2026-11-22).
            let framework = web_out.join("_framework");
            let deflated_dir = match (web_aot, web_mt) {
                (false, false) => "WebPlayer",
                (true, false) => "WebPlayer-aot",
                (false, true) => "WebPlayer-mt",
                (true, true) => "WebPlayer-aot-mt",
            };
            let deflated = self.project_root.join("Library").join(deflated_dir);
            for name in WEB_PLAYER_FILES {
                if web_scripts || web_name(name) != name {
                    let _ = std::fs::remove_file(web_out.join(name));
                }
                if web_scripts {
                    let _ = std::fs::remove_file(web_out.join(web_name(name)));
                }
            }
            if web_scripts {
                let src = player.join("_framework");
                let (found, err) = walk_files(&src);
                if let Some(err) = err {
                    return fail(r, format!("Cannot read the web player {}: {err}", src.display()));
                }
                let mut rels: BTreeSet<String> = found.iter().map(|f| rel_path(f, &src)).collect();
                // The assemblies of the base library the game cannot reach stay out, and the boot config of
                // dotnet.js no longer lists them (the runtime downloads every assembly it lists).
                // Web Mono AOT builds are already trimmed by ILLink during `dotnet publish`.
                let mut boot = src.join("dotnet.js");
                let js = std::fs::read_to_string(&boot).unwrap_or_default();
                if !web_aot && let Some(roots) = web_boot_roots(&js) {
                    let scripts = out_dir.join("Library").join("ScriptAssemblies");
                    let cmd = json!({"cmd": "webAssemblies", "framework": src.to_string_lossy(),
                        "scripts": scripts.to_string_lossy(), "roots": roots});
                    let reply = self.with_scripts_renderer(|_| e.scripts().call(&cmd));
                    let drop: HashSet<String> = reply
                        .get("drop")
                        .and_then(Json::as_array)
                        .map(|a| a.iter().filter_map(Json::as_str).map(str::to_owned).collect())
                        .unwrap_or_default();
                    let staged = deflated.join("_framework").join("dotnet.js");
                    match web_boot_without(&js, &drop) {
                        Some(trimmed) if !drop.is_empty() => {
                            let current = std::fs::read_to_string(&staged).is_ok_and(|t| t == trimmed);
                            let _ = std::fs::create_dir_all(staged.parent().unwrap_or(Path::new("")));
                            if current || std::fs::write(&staged, &trimmed).is_ok() {
                                let total = reply.get("assemblies").and_then(Json::as_u64).unwrap_or(0);
                                let kept = total.saturating_sub(drop.len() as u64);
                                log_info!("Build: the web player takes {kept} of its {total} assemblies");
                                rels.retain(|rel| !drop.contains(rel));
                                boot = staged;
                            }
                        }
                        _ => {
                            let why = reply.get("error").and_then(Json::as_str).unwrap_or("none to leave out");
                            log_warn!("Build: the web player takes all its assemblies ({why})");
                        }
                    }
                }
                let names: BTreeSet<String> = rels.iter().map(|rel| web_name(rel)).collect();
                for f in walk_files(&framework).0 {
                    if !names.contains(&rel_path(&f, &framework)) {
                        let _ = std::fs::remove_file(f);
                    }
                }
                for rel in &rels {
                    let (name, staged) = (web_name(rel), deflated.join("_framework").join(web_name(rel)));
                    let dst = framework.join(&name);
                    let from = if rel == "dotnet.js" { boot.clone() } else { src.join(rel) };
                    sync_web_file(&from, &staged, &dst, &mut r);
                    files.push((format!("_framework/{name}"), std::fs::metadata(&dst).map(|m| m.len()).unwrap_or(0)));
                }
            } else {
                let _ = std::fs::remove_dir_all(&framework);
                for name in WEB_PLAYER_FILES.map(web_name) {
                    let dst = web_out.join(&name);
                    sync_web_file(&player.join(name.trim_end_matches(".z")), &deflated.join(&name), &dst, &mut r);
                    files.push((name, std::fs::metadata(&dst).map(|m| m.len()).unwrap_or(0)));
                }
            }
            let template = if web_scripts { WEB_DOTNET_INDEX_HTML } else { WEB_INDEX_HTML };
            let page = template
                .replace("{{PRODUCT_NAME}}", &html_escape(&e.settings().product_name))
                .replace("{{BUILD_VERSION}}", &web_build_version(&web_out, &files));
            if let Err(err) = zengine_core::files::write_text_file(web_out.join("index.html"), &page) {
                return fail(r, format!("Cannot write index.html: {err}"));
            }
            files.push(("index.html".to_string(), page.len() as u64));
            // The report lists what the output folder holds.
            r.files = files
                .into_iter()
                .map(|(rel, size)| {
                    let cat = if rel == "game.pak" { "Content" } else { "Engine" };
                    (rel, cat.to_string(), size)
                })
                .collect();
            r.files.sort_by_key(|f| std::cmp::Reverse(f.2));
            r.total_size = r.files.iter().map(|f| f.2).sum();
            r.warnings.push(
                "Web build: open it through a web server (browsers do not load game.pak from a file:// page); \
                 Build And Run serves it from the editor"
                    .into(),
            );
            if web_mt {
                r.warnings.push(
                    "Web multithreading enabled: serve with Cross-Origin-Opener-Policy: same-origin and \
                     Cross-Origin-Embedder-Policy: require-corp headers (Build And Run sends them automatically)"
                        .into(),
                );
            }
            step(&mut r, "Pack web", &mut step_start);
        }
        // "Build And Run" starts the game (a build for another OS does not run here; a web build opens in the
        // browser through the editor's web server).
        self.build_pipeline.last_build_exe = if web {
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
    /// [`super::web_server`]), in the default browser. False when there is none to run on this machine.
    pub fn run_last_build(&mut self) -> bool {
        let exe = self.build_pipeline.last_build_exe.clone();
        if exe.as_os_str().is_empty() {
            return false;
        }
        if exe.extension().is_some_and(|x| x == "html") {
            match super::web_server::serve(exe.parent().unwrap_or(Path::new("."))) {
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
    pub fn build_player(&mut self, out_dir: &Path) -> (bool, String) {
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

    /// Build Profiles' Build / Build And Run: builds into the output folder of the active profile at the next frame.
    pub fn request_build(&mut self, run: bool) {
        self.build_pipeline.requested = Some(Box::new(move |a: &mut EditorApp| {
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
    pub fn run_requested_build(&mut self) {
        if let Some(build) = self.build_pipeline.requested.take() {
            build(self);
        }
    }

    /// The Build Player dialog's Build button: builds at the next frame.
    pub fn request_build_from_dialog(&mut self) {
        self.build_pipeline.requested = Some(Box::new(|a: &mut EditorApp| a.build_from_dialog()));
    }

    /// Builds into `path_buf` and shows the result in the Build Player dialog.
    pub fn build_from_dialog(&mut self) {
        let out = PathBuf::from(&self.path_buf);
        let (ok, msg) = self.build_player(&out);
        self.dialog_text = if ok || msg == BUILD_CANCELLED { msg } else { format!("Build FAILED\n\n{msg}") };
        if ok {
            self.set_status("Build succeeded", 0);
        }
        self.dialog = Dialog::BuildResult;
    }

    pub fn draw_build_window(&mut self) {
        self.dock_window(
            "Build Profiles",
            Vec2::new(900.0, 640.0),
            |a| &mut a.show.build,
            |app| app.toolkit_window("Build Profiles", |f, app| app.build_build_profiles_ui(f), None, 0.0, 0.0),
        );
    }
}
