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

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::{Output, Stdio};
use std::time::{Instant, SystemTime};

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

/// The files of the web player (`players/web/`, or a cargo target folder).
const WEB_PLAYER_FILES: [&str; 2] = ["zengine-player.js", "zengine_player.wasm"];

/// The name a web player file goes out as: WebAssembly raw-deflated as `<name>.z` (the pages inflate it with
/// `DecompressionStream("deflate-raw")`; it shrinks to about a third), the rest as it is.
fn web_name(rel: &str) -> String {
    if rel.ends_with(".wasm") { format!("{rel}.z") } else { rel.to_owned() }
}

/// Stages a compressed `.wasm` file at `staged` if missing or older than `src` (level 6 default compression,
/// much faster than level 9 with negligible size difference). Safe to call in parallel across files.
fn stage_web_wasm(src: &Path, staged: &Path) -> Result<(), String> {
    let modified = |p: &Path| std::fs::metadata(p).and_then(|m| m.modified()).ok();
    let current = matches!((modified(src), modified(staged)), (Some(s), Some(t)) if t >= s);
    if current {
        return Ok(());
    }
    use std::io::Write;
    let bytes = std::fs::read(src).map_err(|e| format!("Cannot compress {}: {e}", src.display()))?;
    let mut z = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
    z.write_all(&bytes)
        .and_then(|_| z.finish())
        .and_then(|d| {
            std::fs::create_dir_all(staged.parent().unwrap_or(Path::new("")))?;
            std::fs::write(staged, d)
        })
        .map_err(|e| format!("Cannot compress {}: {e}", src.display()))
}

/// Puts the web player file `src` at `dst` (named by [`web_name`]): a `.wasm` deflated, staged in `staged` and
/// deflated again only when `src` is newer.
fn sync_web_file(src: &Path, staged: &Path, dst: &Path, r: &mut BuildReport) -> bool {
    if !src.to_string_lossy().ends_with(".wasm") {
        return sync_file(src, dst, r);
    }
    if let Err(e) = stage_web_wasm(src, staged) {
        r.warnings.push(e);
        return false;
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

/// Parses an optional `Assets/link.xml` (`<linker><assembly fullname="System.Xml" .../></linker>`) to preserve
/// assemblies loaded dynamically via reflection in trimmed web builds.
fn parse_link_xml(xml: &str) -> Vec<String> {
    // Strip XML comments before scanning `<assembly ...>` tags.
    let mut clean = String::with_capacity(xml.len());
    let mut rest = xml;
    while let Some(c0) = rest.find("<!--") {
        clean.push_str(&rest[..c0]);
        match rest[c0 + 4..].find("-->") {
            Some(c1) => rest = &rest[c0 + 4 + c1 + 3..],
            None => {
                rest = "";
                break;
            }
        }
    }
    clean.push_str(rest);

    let mut out = Vec::new();
    let mut s = clean.as_str();
    while let Some(lt) = s.find('<') {
        s = &s[lt + 1..];
        let Some(gt) = s.find('>') else { break };
        let tag = s[..gt].trim();
        s = &s[gt + 1..];
        if !tag.starts_with("assembly")
            || tag.as_bytes().get(8).is_some_and(|b| !b.is_ascii_whitespace() && *b != b'/' && *b != b'>')
        {
            continue;
        }
        let attrs = &tag[8..];
        for key in ["fullname", "name"] {
            if let Some(pos) = attrs.find(key) {
                let after = attrs[pos + key.len()..].trim_start();
                let Some(after) = after.strip_prefix('=') else { continue };
                let after = after.trim_start();
                let (quote, after) = match after.as_bytes().first().copied() {
                    Some(b'"') => ('"', &after[1..]),
                    Some(b'\'') => ('\'', &after[1..]),
                    _ => continue,
                };
                let Some(end) = after.find(quote) else { continue };
                let raw = &after[..end];
                let simple = raw.split(',').next().unwrap_or("").trim();
                let simple =
                    simple.strip_suffix(".dll").or_else(|| simple.strip_suffix(".wasm")).unwrap_or(simple).trim();
                if !simple.is_empty() && !out.iter().any(|x: &String| x.eq_ignore_ascii_case(simple)) {
                    out.push(simple.to_owned());
                }
                break;
            }
        }
    }
    out
}

/// `Microsoft.NETCore.App.deps.json` with the dropped framework assemblies removed from every target's `runtime` map.
fn dotnet_deps_without(json_text: &str, drop: &HashSet<String>) -> Option<String> {
    let mut doc: Json = serde_json::from_str(json_text).ok()?;
    let targets = doc.get_mut("targets")?.as_object_mut()?;
    let mut removed = false;
    for (_, pkgs) in targets.iter_mut() {
        let Some(pkgs) = pkgs.as_object_mut() else { continue };
        for (_, pkg) in pkgs.iter_mut() {
            if let Some(runtime) = pkg.get_mut("runtime").and_then(Json::as_object_mut) {
                let before = runtime.len();
                runtime.retain(|k, _| !drop.contains(k));
                if runtime.len() != before {
                    removed = true;
                }
            }
        }
    }
    if !removed {
        return None;
    }
    serde_json::to_string_pretty(&doc).ok()
}

/// `dotnet.js` with its boot config no longer listing the assemblies `drop` (file names).
fn web_boot_without(js: &str, drop: &HashSet<String>) -> Option<String> {
    let (start, end, mut config) = web_boot_config(js)?;
    let list = config.pointer_mut("/resources/assembly")?.as_array_mut()?;
    list.retain(|a| a.get("name").and_then(Json::as_str).is_none_or(|n| !drop.contains(n)));
    Some(format!("{}{}{}", &js[..start], serde_json::to_string_pretty(&config).ok()?, &js[end..]))
}

/// FIPS 180-4 SHA-256 digest (used to recompute `resources.hash` in `dotnet.js` boot config).
fn sha256(data: &[u8]) -> [u8; 32] {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5, 0xd807aa98,
        0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786,
        0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8,
        0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13,
        0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819,
        0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a,
        0x5b9cca4f, 0x682e6ff3, 0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut h: [u32; 8] =
        [0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19];
    let mut msg = Vec::with_capacity((data.len() + 9).next_multiple_of(64));
    msg.extend_from_slice(data);
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&((data.len() as u64) * 8).to_be_bytes());
    for chunk in msg.as_chunks::<64>().0 {
        let mut w = [0u32; 64];
        for (i, b) in chunk.as_chunks::<4>().0.iter().enumerate() {
            w[i] = u32::from_be_bytes(*b);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16].wrapping_add(s0).wrapping_add(w[i - 7]).wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let t1 = hh.wrapping_add(s1).wrapping_add(ch).wrapping_add(K[i]).wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        for (dst, add) in h.iter_mut().zip([a, b, c, d, e, f, g, hh]) {
            *dst = dst.wrapping_add(add);
        }
    }
    let mut out = [0u8; 32];
    for (i, word) in h.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
    }
    out
}

fn sha256_integrity(data: &[u8]) -> String {
    format!("sha256-{}", zengine_core::base64::encode(&sha256(data)))
}

/// Reads ILLink `--feature` switches from the web player's `dotnet.js` `runtimeConfig.runtimeOptions.configProperties`,
/// supplemented with standard browser-wasm SDK trimmer defaults, while forcing
/// `System.Text.Json.JsonSerializer.IsReflectionEnabledByDefault=true` for game scripts.
fn web_boot_feature_switches(js: &str) -> Vec<(String, String)> {
    let mut map: BTreeMap<String, String> = BTreeMap::new();
    for (k, v) in [
        ("Microsoft.Extensions.DependencyInjection.VerifyOpenGenericServiceTrimmability", "true"),
        ("System.ComponentModel.DefaultValueAttribute.IsSupported", "false"),
        ("System.ComponentModel.Design.IDesignerHost.IsSupported", "false"),
        (
            "System.ComponentModel.TypeConverter.EnableUnsafeBinaryFormatterInDesigntimeLicenseContextSerialization",
            "false",
        ),
        ("System.ComponentModel.TypeDescriptor.IsComObjectDescriptorSupported", "false"),
        ("System.Data.DataSet.XmlSerializationIsSupported", "false"),
        ("System.Resources.ResourceManager.AllowCustomResourceTypes", "false"),
        ("System.Runtime.CompilerServices.RuntimeFeature.IsDynamicCodeSupported", "true"),
        ("System.Runtime.InteropServices.BuiltInComInterop.IsSupported", "false"),
        ("System.Runtime.InteropServices.EnableConsumingManagedCodeFromNativeHosting", "false"),
        ("System.Runtime.InteropServices.EnableCppCLIHostActivation", "false"),
        ("System.Runtime.InteropServices.Marshalling.EnableGeneratedComInterfaceComImportInterop", "false"),
        ("System.StartupHookProvider.IsSupported", "false"),
        ("System.Threading.Thread.EnableAutoreleasePool", "false"),
    ] {
        map.insert(k.into(), v.into());
    }
    if let Some((_, _, config)) = web_boot_config(js)
        && let Some(props) = config.pointer("/runtimeConfig/runtimeOptions/configProperties").and_then(Json::as_object)
    {
        for (k, v) in props {
            if let Some(b) = v.as_bool() {
                map.insert(k.clone(), b.to_string());
            } else if let Some(s) = v.as_str() {
                map.insert(k.clone(), s.to_owned());
            }
        }
    }
    map.insert("System.Text.Json.JsonSerializer.IsReflectionEnabledByDefault".into(), "true".into());
    map.into_iter().collect()
}

/// Rewrites `dotnet.js` boot config for ILLink-trimmed assemblies: keeps only entries present in `kept`
/// (`name -> (payload_size, sha256_hash)`), updates `payloadSize` and `hash`, and recomputes `resources.hash`.
/// Returns `None` if any `coreAssembly` entry is missing from `kept`.
fn web_boot_with_trimmed(js: &str, kept: &HashMap<String, (u64, String)>) -> Option<String> {
    let (start, end, mut config) = web_boot_config(js)?;
    if let Some(core) = config.pointer_mut("/resources/coreAssembly").and_then(Json::as_array_mut) {
        for entry in core.iter_mut() {
            let name = entry.get("name").and_then(Json::as_str)?.to_owned();
            let (size, hash) = kept.get(&name)?;
            if let Some(obj) = entry.as_object_mut() {
                obj.insert("payloadSize".into(), json!(*size));
                obj.insert("hash".into(), json!(hash));
            }
        }
    }
    if let Some(list) = config.pointer_mut("/resources/assembly").and_then(Json::as_array_mut) {
        list.retain_mut(|entry| {
            let Some(name) = entry.get("name").and_then(Json::as_str).map(str::to_owned) else {
                return false;
            };
            let Some((size, hash)) = kept.get(&name) else {
                return false;
            };
            if let Some(obj) = entry.as_object_mut() {
                obj.insert("payloadSize".into(), json!(*size));
                obj.insert("hash".into(), json!(hash));
            }
            true
        });
    }
    if let Some(res) = config.get_mut("resources").and_then(Json::as_object_mut) {
        let mut concat = String::new();
        for (key, val) in res.iter() {
            if key == "hash" {
                continue;
            }
            if let Some(arr) = val.as_array() {
                for item in arr {
                    if let Some(h) = item.get("hash").and_then(Json::as_str) {
                        concat.push_str(h);
                    }
                }
            }
        }
        if !concat.is_empty() {
            res.insert("hash".into(), json!(sha256_integrity(concat.as_bytes())));
        }
    }
    Some(format!("{}{}{}", &js[..start], serde_json::to_string_pretty(&config).ok()?, &js[end..]))
}

struct WebIlTrimTools {
    dotnet: PathBuf,
    illink: PathBuf,
    webcil: PathBuf,
    il_dirs: Vec<PathBuf>,
    substitutions: Option<PathBuf>,
}

fn latest_subdir(dir: &Path) -> Option<PathBuf> {
    let mut dirs: Vec<PathBuf> =
        std::fs::read_dir(dir).ok()?.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
    dirs.sort();
    dirs.pop()
}

fn nuget_packages_dir() -> Option<PathBuf> {
    if let Ok(p) = std::env::var("NUGET_PACKAGES")
        && !p.trim().is_empty()
    {
        let pb = PathBuf::from(p);
        if pb.is_dir() {
            return Some(pb);
        }
    }
    let home = std::env::var("USERPROFILE").or_else(|_| std::env::var("HOME")).ok()?;
    let pb = PathBuf::from(home).join(".nuget").join("packages");
    pb.is_dir().then_some(pb)
}

fn find_nuget_tool(nuget: &Path, pkg: &str, preferred_ver: Option<&str>, rel: &str) -> Option<PathBuf> {
    let root = nuget.join(pkg);
    if !root.is_dir() {
        return None;
    }
    if let Some(ver) = preferred_ver {
        let cand = root.join(ver).join(rel);
        if cand.is_file() {
            return Some(cand);
        }
    }
    let mut dirs: Vec<PathBuf> =
        std::fs::read_dir(&root).ok()?.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
    dirs.sort();
    dirs.into_iter().rev().map(|d| d.join(rel)).find(|p| p.is_file())
}

/// Discovers local ILLink, Webcil converter, and IL input directories for member-level web trimming.
fn find_web_il_trim_tools(player: &Path, exe_dir: &Path, web_mt: bool) -> Result<WebIlTrimTools, String> {
    let player_il = player.join("il");
    if !player_il.join("ZEngine.Web.dll").is_file() || !player_il.join("ZEngine.dll").is_file() {
        return Err(format!("ZEngine.Web.dll / ZEngine.dll not found in {}", player_il.display()));
    }
    let mut il_dirs = vec![player_il.clone()];
    let mut pack_version: Option<String> = None;
    let mut dotnet_root: Option<PathBuf> = None;

    for anc in exe_dir.ancestors().take(6) {
        let cand = anc.join("rust").join(".dotnet");
        if cand.is_dir() {
            dotnet_root = Some(cand);
            break;
        }
        let cand2 = anc.join(".dotnet");
        if cand2.is_dir() {
            dotnet_root = Some(cand2);
            break;
        }
    }

    if !player_il.join("System.Private.CoreLib.dll").is_file() {
        let pack_name = if web_mt {
            "Microsoft.NETCore.App.Runtime.Mono.multithread.browser-wasm"
        } else {
            "Microsoft.NETCore.App.Runtime.Mono.browser-wasm"
        };
        let pack_ver_dir = dotnet_root
            .as_ref()
            .and_then(|r| latest_subdir(&r.join("packs").join(pack_name)))
            .ok_or_else(|| format!("framework IL not in {} and {pack_name} pack not found", player_il.display()))?;
        pack_version = pack_ver_dir.file_name().map(|n| n.to_string_lossy().into_owned());
        let bw = pack_ver_dir.join("runtimes").join("browser-wasm");
        let lib = latest_subdir(&bw.join("lib")).ok_or("browser-wasm lib/ directory not found")?;
        let native = bw.join("native");
        if !native.join("System.Private.CoreLib.dll").is_file() {
            return Err(format!("System.Private.CoreLib.dll not found in {}", native.display()));
        }
        il_dirs.push(lib);
        il_dirs.push(native);
    }

    let tools_dir = player_il.join("tools");
    let nuget = nuget_packages_dir();
    let illink = if tools_dir.join("illink.dll").is_file() {
        tools_dir.join("illink.dll")
    } else if let Some(p) = nuget
        .as_deref()
        .and_then(|n| find_nuget_tool(n, "microsoft.net.illink.tasks", pack_version.as_deref(), "tools/net/illink.dll"))
    {
        p
    } else {
        return Err("illink.dll not found in player/il/tools or NuGet cache".into());
    };

    let webcil = if tools_dir.join("Microsoft.NET.WebAssembly.Webcil.dll").is_file() {
        tools_dir.join("Microsoft.NET.WebAssembly.Webcil.dll")
    } else if let Some(p) = nuget.as_deref().and_then(|n| {
        find_nuget_tool(
            n,
            "microsoft.net.sdk.webassembly.pack",
            pack_version.as_deref(),
            "tools/net/Microsoft.NET.WebAssembly.Webcil.dll",
        )
    }) {
        p
    } else {
        return Err("Microsoft.NET.WebAssembly.Webcil.dll not found in player/il/tools or NuGet cache".into());
    };

    let dotnet_exe = if cfg!(windows) { "dotnet.exe" } else { "dotnet" };
    let dotnet = dotnet_root
        .as_ref()
        .map(|r| r.join(dotnet_exe))
        .filter(|p| p.is_file())
        .unwrap_or_else(|| PathBuf::from("dotnet"));

    let subs_name = "ILLink.Substitutions.WasmIntrinsics.xml";
    let substitutions = if tools_dir.join(subs_name).is_file() {
        Some(tools_dir.join(subs_name))
    } else {
        dotnet_root.as_ref().and_then(|r| {
            let sdk_root = r.join("packs").join("Microsoft.NET.Runtime.WebAssembly.Sdk");
            let ver_dir = pack_version
                .as_deref()
                .map(|v| sdk_root.join(v))
                .filter(|p| p.is_dir())
                .or_else(|| latest_subdir(&sdk_root))?;
            let cand = ver_dir.join("Sdk").join(subs_name);
            cand.is_file().then_some(cand)
        })
    };

    Ok(WebIlTrimTools { dotnet, illink, webcil, il_dirs, substitutions })
}

/// The assemblies listed in `resources.coreAssembly` of `dotnet.js` (without `.wasm`).
fn web_boot_core_assemblies(js: &str) -> Vec<String> {
    let Some((_, _, config)) = web_boot_config(js) else { return Vec::new() };
    config
        .pointer("/resources/coreAssembly")
        .and_then(Json::as_array)
        .into_iter()
        .flatten()
        .filter_map(|a| a.get("name")?.as_str())
        .map(|n| n.trim_end_matches(".wasm").to_owned())
        .collect()
}

/// Builds the CLI argument vector for `dotnet illink.dll`.
#[allow(clippy::too_many_arguments)]
fn build_illink_args(
    il_dirs: &[PathBuf],
    scripts_dir: &Path,
    script_assemblies: &[String],
    reflection_preserved: &[String],
    core_assemblies: &[String],
    link_xml: Option<&Path>,
    substitutions: Option<&Path>,
    features: &[(String, String)],
    out_dir: &Path,
) -> Vec<String> {
    let mut args = Vec::new();
    for dir in il_dirs {
        args.push("-d".into());
        args.push(dir.to_string_lossy().into_owned());
    }
    if scripts_dir.is_dir() {
        args.push("-d".into());
        args.push(scripts_dir.to_string_lossy().into_owned());
    }
    let mut rooted = BTreeSet::new();
    for base in ["ZEngine.Web", "ZEngine"] {
        rooted.insert(base.to_owned());
        args.extend(["-a".into(), base.into(), "all".into()]);
    }
    for asm in script_assemblies {
        let stem = asm.strip_suffix(".dll").unwrap_or(asm);
        if rooted.insert(stem.to_owned()) {
            args.extend(["-a".into(), stem.to_owned(), "all".into()]);
        }
    }
    for asm in reflection_preserved {
        let stem = asm.strip_suffix(".dll").or_else(|| asm.strip_suffix(".wasm")).unwrap_or(asm);
        if rooted.insert(stem.to_owned()) {
            args.extend(["-a".into(), stem.to_owned(), "all".into()]);
        }
    }
    if let Some(xml) = link_xml
        && xml.is_file()
    {
        args.push("-x".into());
        args.push(xml.to_string_lossy().into_owned());
    }
    args.extend([
        "--trim-mode".into(),
        "link".into(),
        "--action".into(),
        "copyused".into(),
        "--skip-unresolved".into(),
        "true".into(),
    ]);
    // Keep coreAssembly (including System.Private.CoreLib) untouched so metadata tokens match the prelinked
    // dotnet.native.wasm icall table (-DLINK_ICALLS=1).
    for core in core_assemblies {
        let stem = core.strip_suffix(".dll").or_else(|| core.strip_suffix(".wasm")).unwrap_or(core);
        if !stem.is_empty() {
            args.extend(["--action".into(), "copy".into(), stem.to_owned()]);
        }
    }
    for (k, v) in features {
        args.extend(["--feature".into(), k.clone(), v.clone()]);
    }
    if let Some(subs) = substitutions
        && subs.is_file()
    {
        args.push("--substitutions".into());
        args.push(subs.to_string_lossy().into_owned());
    }
    args.push("-out".into());
    args.push(out_dir.to_string_lossy().into_owned());
    args
}

/// The version of a web build the page names its files by (`{{BUILD_VERSION}}`): a hash of the contents of the
/// files `files` of `web_out`. The page keeps what it downloaded under it (Cache API) and asks for `<file>?v=<it>`,
/// so a rebuilt game is never mixed with files of the previous one, whatever caching the hosting does.
fn web_build_version(web_out: &Path, files: &[(String, u64)]) -> String {
    use std::hash::Hasher;
    use std::io::Read;
    let mut h = std::hash::DefaultHasher::new();
    let mut names: Vec<&str> = files.iter().map(|f| f.0.as_str()).collect();
    names.sort_unstable();
    let mut buf = vec![0u8; 64 * 1024];
    for name in names {
        h.write(name.as_bytes());
        if let Ok(mut f) = std::fs::File::open(web_out.join(name)) {
            loop {
                match f.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => h.write(&buf[..n]),
                }
            }
        }
    }
    format!("{:016x}", h.finish())
}

/// The page of a web build: loads `game.pak` and starts the player (`{{PRODUCT_NAME}}` is the title).
const WEB_INDEX_HTML: &str = include_str!("../../zengine-player/web/index.html");

/// The page of a web build with scripts: starts the .NET runtime of `_framework/`, which starts the engine.
const WEB_DOTNET_INDEX_HTML: &str = include_str!("../../zengine-player/web/index-dotnet.html");

/// The folder of the web player with .NET below the web player's (`players/web/dotnet/`): `_framework/`, as
/// managed/ZEngine.Web publishes it.
const WEB_DOTNET_DIR: &str = "dotnet";

/// Whether a file's extension or magic bytes indicate it is already compressed (skipping deflate in `ZENGPAK2`).
fn is_already_compressed(rel: &str, bytes: &[u8]) -> bool {
    let ext = rel.rsplit_once('.').map_or("", |(_, e)| e).to_ascii_lowercase();
    if matches!(ext.as_str(), "ogg" | "mp3" | "png" | "jpg" | "jpeg" | "webp" | "lighting") {
        return true;
    }
    bytes.len() >= 4
        && (matches!(&bytes[..4], b"PTXZ" | b"PMSZ" | b"ZFLZ" | b"PMDZ")
            || bytes.starts_with(zengine_gi::data::PACKED_MAGIC_V3))
}

struct PakBuildResult {
    pak_size: u64,
    stored_sizes: BTreeMap<String, u64>,
    copied: usize,
    skipped: usize,
}

/// Packs `entries` (`rel_path -> src_path`) into a `ZENGPAK2` archive at `pak`.
/// When `stamp_path` is provided and an existing `pak` is present, unchanged files (matching source size and mtime)
/// reuse their already-compressed bytes verbatim from the previous `pak`, skipping both recompression and disk writes
/// altogether if every entry matches. New/changed entries are compressed in bounded parallel chunks and streamed to
/// a temporary payload file so peak RAM stays bounded regardless of total game size.
fn write_pak_incremental(
    entries: &BTreeMap<String, PathBuf>,
    pak: &Path,
    stamp_path: Option<&Path>,
) -> Result<PakBuildResult, String> {
    use std::io::{Read, Seek, SeekFrom, Write};
    use std::sync::atomic::{AtomicUsize, Ordering};

    let meta_sig = |p: &Path| -> Option<(u64, u64)> {
        let m = std::fs::metadata(p).ok()?;
        let t = m
            .modified()
            .ok()
            .and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_nanos() as u64);
        Some((m.len(), t))
    };

    let items: Vec<(&String, &PathBuf, Option<(u64, u64)>)> =
        entries.iter().map(|(rel, src)| (rel, src, meta_sig(src))).collect();

    let prev_stamps: BTreeMap<String, (u64, u64)> = stamp_path
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default();
    let prev_pak =
        if stamp_path.is_some() && pak.is_file() { zengine_core::pak::PakArchive::open(pak).ok() } else { None };

    enum Plan {
        Reuse { offset: u64, size: u64, packed: Option<u64> },
        Compress,
    }

    let mut plans = Vec::with_capacity(items.len());
    let mut reused = 0usize;
    let mut need_compress = Vec::new();
    for (i, (rel, _, sig)) in items.iter().enumerate() {
        if let (Some(arc), Some(cur_sig)) = (&prev_pak, *sig)
            && prev_stamps.get(*rel).copied() == Some(cur_sig)
            && let Some(entry) = arc.entry(rel)
        {
            plans.push(Plan::Reuse { offset: entry.offset, size: entry.size, packed: entry.packed });
            reused += 1;
        } else {
            plans.push(Plan::Compress);
            need_compress.push(i);
        }
    }

    // Fast path: every single entry matches the existing game.pak.
    if need_compress.is_empty()
        && let Some(arc) = &prev_pak
        && arc.entries().len() == items.len()
        && let Ok(pak_meta) = std::fs::metadata(pak)
    {
        let stored_sizes =
            items.iter().filter_map(|(rel, _, _)| Some(((*rel).clone(), arc.entry(rel)?.stored_len()))).collect();
        return Ok(PakBuildResult { pak_size: pak_meta.len(), stored_sizes, copied: 0, skipped: reused });
    }

    if let Some(dir) = pak.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let write_err = |e: std::io::Error| format!("{}: {e}", pak.display());

    // Stream compressed entries in bounded parallel batches to a temporary payload file so we never retain the
    // entire compressed game archive in RAM.
    let mut payload_tmp_path = pak.as_os_str().to_owned();
    payload_tmp_path.push(".payload.tmp");
    let payload_tmp_path = PathBuf::from(payload_tmp_path);

    struct PayloadEntry {
        offset: u64,
        stored: u64,
        size: u64,
        deflated: bool,
    }
    let mut new_meta: Vec<Option<PayloadEntry>> = (0..items.len()).map(|_| None).collect();

    let pack = |rel: &str, src: &Path| -> Result<(Vec<u8>, u64, bool), String> {
        let bytes = std::fs::read(src).map_err(|e| format!("{rel}: {e}"))?;
        let size = bytes.len() as u64;
        if bytes.len() >= 1024 && !is_already_compressed(rel, &bytes) {
            let mut z = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
            if let Ok(d) = z.write_all(&bytes).and_then(|_| z.finish())
                && d.len() * 10 <= bytes.len() * 9
            {
                return Ok((d, size, true));
            }
        }
        Ok((bytes, size, false))
    };

    if !need_compress.is_empty() {
        let payload_file = std::fs::File::create(&payload_tmp_path).map_err(write_err)?;
        let mut payload_writer = std::io::BufWriter::new(payload_file);
        let mut payload_cursor = 0u64;
        let workers = std::thread::available_parallelism().map_or(4, |n| n.get());
        let batch_len = (workers * 2).max(4);
        let write_res: Result<(), String> = (|| {
            for batch in need_compress.chunks(batch_len) {
                let next = AtomicUsize::new(0);
                let w = workers.min(batch.len().max(1));
                let mut done: Vec<(usize, Result<(Vec<u8>, u64, bool), String>)> = std::thread::scope(|s| {
                    let handles: Vec<_> = (0..w)
                        .map(|_| {
                            s.spawn(|| {
                                let mut out = Vec::new();
                                loop {
                                    let k = next.fetch_add(1, Ordering::Relaxed);
                                    let Some(&idx) = batch.get(k) else { break out };
                                    let (rel, src, _) = items[idx];
                                    out.push((idx, pack(rel, src)));
                                }
                            })
                        })
                        .collect();
                    handles.into_iter().flat_map(|h| h.join().unwrap_or_default()).collect()
                });
                done.sort_by_key(|(idx, _)| *idx);
                for (idx, res) in done {
                    let (data, size, deflated) = res?;
                    let stored = data.len() as u64;
                    payload_writer.write_all(&data).map_err(write_err)?;
                    new_meta[idx] = Some(PayloadEntry { offset: payload_cursor, stored, size, deflated });
                    payload_cursor += stored;
                }
            }
            payload_writer.flush().map_err(write_err)?;
            Ok(())
        })();
        drop(payload_writer);
        if let Err(e) = write_res {
            let _ = std::fs::remove_file(&payload_tmp_path);
            return Err(e);
        }
    }

    let mut index: Vec<Json> = Vec::with_capacity(items.len());
    let mut stored_sizes: BTreeMap<String, u64> = BTreeMap::new();
    let mut payload_total = 0u64;
    for (i, (rel, _, _)) in items.iter().enumerate() {
        match &plans[i] {
            Plan::Reuse { size, packed, .. } => {
                let mut e = json!({"path": rel, "size": size});
                let stored = packed.unwrap_or(*size);
                if let Some(p) = packed {
                    e["packed"] = (*p).into();
                }
                index.push(e);
                stored_sizes.insert((*rel).clone(), stored);
                payload_total += stored;
            }
            Plan::Compress => {
                let m = new_meta[i].as_ref().expect("packed entry metadata");
                let mut e = json!({"path": rel, "size": m.size});
                if m.deflated {
                    e["packed"] = m.stored.into();
                }
                index.push(e);
                stored_sizes.insert((*rel).clone(), m.stored);
                payload_total += m.stored;
            }
        }
    }
    let index_bytes = match serde_json::to_vec(&index) {
        Ok(b) => b,
        Err(e) => {
            let _ = std::fs::remove_file(&payload_tmp_path);
            return Err(e.to_string());
        }
    };

    // Drop the cached archive handle before writing/renaming; open fresh readers for streaming copies.
    drop(prev_pak);
    let mut old_file =
        if reused > 0 { Some(std::fs::File::open(pak).map_err(|e| format!("{}: {e}", pak.display()))?) } else { None };
    let mut new_file =
        if !need_compress.is_empty() { Some(std::fs::File::open(&payload_tmp_path).map_err(write_err)?) } else { None };

    let mut tmp = pak.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    let finalize_res: Result<(), String> = (|| {
        let file = std::fs::File::create(&tmp).map_err(write_err)?;
        let mut out = std::io::BufWriter::new(file);
        out.write_all(zengine_core::pak::PAK_MAGIC).map_err(write_err)?;
        out.write_all(&(index_bytes.len() as u32).to_le_bytes()).map_err(write_err)?;
        out.write_all(&index_bytes).map_err(write_err)?;
        let mut copy_buf = vec![0u8; 64 * 1024];
        let mut new_pos = 0u64;
        for (i, plan) in plans.iter().enumerate() {
            match plan {
                Plan::Reuse { offset, size, packed } => {
                    let src = old_file.as_mut().expect("old pak open");
                    src.seek(SeekFrom::Start(*offset)).map_err(write_err)?;
                    let mut left = packed.unwrap_or(*size);
                    while left > 0 {
                        let chunk = (left as usize).min(copy_buf.len());
                        src.read_exact(&mut copy_buf[..chunk]).map_err(write_err)?;
                        out.write_all(&copy_buf[..chunk]).map_err(write_err)?;
                        left -= chunk as u64;
                    }
                }
                Plan::Compress => {
                    let m = new_meta[i].as_ref().expect("packed entry metadata");
                    let src = new_file.as_mut().expect("payload tmp open");
                    if new_pos != m.offset {
                        src.seek(SeekFrom::Start(m.offset)).map_err(write_err)?;
                        new_pos = m.offset;
                    }
                    let mut left = m.stored;
                    while left > 0 {
                        let chunk = (left as usize).min(copy_buf.len());
                        src.read_exact(&mut copy_buf[..chunk]).map_err(write_err)?;
                        out.write_all(&copy_buf[..chunk]).map_err(write_err)?;
                        left -= chunk as u64;
                        new_pos += chunk as u64;
                    }
                }
            }
        }
        out.flush().map_err(write_err)?;
        Ok(())
    })();
    drop(old_file);
    drop(new_file);
    let _ = std::fs::remove_file(&payload_tmp_path);
    if let Err(e) = finalize_res {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    if std::fs::rename(&tmp, pak).is_err() {
        std::fs::copy(&tmp, pak).map_err(write_err)?;
        let _ = std::fs::remove_file(&tmp);
    }

    if let Some(sp) = stamp_path {
        let new_stamps: BTreeMap<&str, (u64, u64)> =
            items.iter().filter_map(|(rel, _, sig)| sig.map(|s| (rel.as_str(), s))).collect();
        if let Some(dir) = sp.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Ok(text) = serde_json::to_string(&new_stamps) {
            let _ = std::fs::write(sp, text);
        }
    }

    Ok(PakBuildResult {
        pak_size: 12 + index_bytes.len() as u64 + payload_total,
        stored_sizes,
        copied: need_compress.len(),
        skipped: reused,
    })
}

/// `text` with the HTML special characters escaped.
fn html_escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// What a player build of one platform takes from the editor's installation.
pub(crate) struct PlayerSupport {
    exe: PathBuf,
    /// The folder whose files go to the build's `managed/` (CoreCLR builds).
    managed: PathBuf,
    /// The `dotnet/` files (source, path below `dotnet/`), or why there are none.
    dotnet: Result<Vec<(PathBuf, String)>, String>,
    /// The shader compiler's installation (`bin/<arch>` of the Windows release, `bin` + `lib` on Linux).
    dxc: Option<PathBuf>,
}

/// Combines two IEEE 802.3 CRC-32 values (`crc1` of first segment, `crc2` of second segment of length `len2`).
fn crc32_combine(mut crc1: u32, crc2: u32, mut len2: u64) -> u32 {
    if len2 == 0 {
        return crc1;
    }
    fn gf2_matrix_times(mat: &[u32; 32], mut vec: u32) -> u32 {
        let mut sum = 0u32;
        let mut i = 0;
        while vec != 0 {
            if (vec & 1) != 0 {
                sum ^= mat[i];
            }
            vec >>= 1;
            i += 1;
        }
        sum
    }
    fn gf2_matrix_square(square: &mut [u32; 32], mat: &[u32; 32]) {
        for n in 0..32 {
            square[n] = gf2_matrix_times(mat, mat[n]);
        }
    }
    let mut even = [0u32; 32];
    let mut odd = [0u32; 32];
    odd[0] = 0xedb8_8320;
    let mut row = 1u32;
    for slot in &mut odd[1..] {
        *slot = row;
        row <<= 1;
    }
    gf2_matrix_square(&mut even, &odd);
    gf2_matrix_square(&mut odd, &even);
    loop {
        gf2_matrix_square(&mut even, &odd);
        if (len2 & 1) != 0 {
            crc1 = gf2_matrix_times(&even, crc1);
        }
        len2 >>= 1;
        if len2 == 0 {
            break;
        }
        gf2_matrix_square(&mut odd, &even);
        if (len2 & 1) != 0 {
            crc1 = gf2_matrix_times(&odd, crc1);
        }
        len2 >>= 1;
        if len2 == 0 {
            break;
        }
    }
    crc1 ^ crc2
}

/// Compresses one independent uncompressed chunk into a byte-aligned non-final raw deflate block (`FlushCompress::Sync`)
/// and computes its IEEE CRC-32. Because each chunk starts with an empty LZ77 dictionary, chunks can be compressed in
/// parallel and freely interleaved with raw stored blocks inside one single-member gzip stream.
fn compress_sync_chunk(data: &[u8]) -> std::io::Result<(Vec<u8>, u32)> {
    let mut crc = flate2::Crc::new();
    crc.update(data);
    let mut compress = flate2::Compress::new(flate2::Compression::fast(), false);
    let mut out = Vec::with_capacity(data.len() / 2 + 64);
    let mut buf = [0u8; 32 * 1024];
    let mut input = data;
    while !input.is_empty() {
        let in_before = compress.total_in();
        let out_before = compress.total_out();
        compress.compress(input, &mut buf, flate2::FlushCompress::None).map_err(std::io::Error::other)?;
        let consumed = (compress.total_in() - in_before) as usize;
        let produced = (compress.total_out() - out_before) as usize;
        if produced > 0 {
            out.extend_from_slice(&buf[..produced]);
        }
        input = &input[consumed..];
    }
    loop {
        let before = compress.total_out();
        let status = compress.compress(&[], &mut buf, flate2::FlushCompress::Sync).map_err(std::io::Error::other)?;
        let wrote = (compress.total_out() - before) as usize;
        if wrote > 0 {
            out.extend_from_slice(&buf[..wrote]);
        }
        match status {
            flate2::Status::StreamEnd => break,
            flate2::Status::Ok | flate2::Status::BufError if wrote == 0 => break,
            _ => {}
        }
    }
    Ok((out, crc.sum()))
}

/// Single-member RFC 1952 gzip writer that compresses normal files across parallel `Sync`-flushed deflate chunks and
/// streams already-compressed payloads (such as `game.pak`) as raw RFC 1951 stored blocks with zero re-compression.
struct SmartGzWriter<W: std::io::Write> {
    inner: W,
    pending: Vec<Vec<u8>>,
    current: Vec<u8>,
    batch_limit: usize,
    crc: u32,
    total_in: u32,
}

impl<W: std::io::Write> SmartGzWriter<W> {
    const CHUNK_SIZE: usize = 512 * 1024;

    fn new(mut inner: W) -> std::io::Result<Self> {
        // Minimal 10-byte RFC 1952 gzip header (DEFLATE, no flags, mtime=0, xfl=0, OS=unknown).
        inner.write_all(&[0x1f, 0x8b, 0x08, 0x00, 0, 0, 0, 0, 0x00, 0xff])?;
        let batch_limit = zengine_platform::JobSystem::get().worker_count().clamp(1, 16);
        Ok(Self { inner, pending: Vec::new(), current: Vec::new(), batch_limit, crc: 0, total_in: 0 })
    }

    fn flush_pending(&mut self) -> std::io::Result<()> {
        if !self.current.is_empty() {
            self.pending.push(std::mem::take(&mut self.current));
        }
        if self.pending.is_empty() {
            return Ok(());
        }
        let chunks = std::mem::take(&mut self.pending);
        let results: Vec<std::io::Result<(Vec<u8>, u32, usize)>> = if chunks.len() == 1 {
            let len = chunks[0].len();
            vec![compress_sync_chunk(&chunks[0]).map(|(out, c)| (out, c, len))]
        } else {
            let slots: Vec<std::sync::Mutex<Option<std::io::Result<(Vec<u8>, u32, usize)>>>> =
                (0..chunks.len()).map(|_| std::sync::Mutex::new(None)).collect();
            zengine_platform::JobSystem::get().parallel_for(chunks.len(), |i| {
                let len = chunks[i].len();
                let res = compress_sync_chunk(&chunks[i]).map(|(out, c)| (out, c, len));
                *slots[i].lock().unwrap_or_else(|e| e.into_inner()) = Some(res);
            });
            slots
                .into_iter()
                .map(|m| m.into_inner().unwrap_or_else(|e| e.into_inner()).expect("chunk result"))
                .collect()
        };
        for res in results {
            let (compressed, chunk_crc, len) = res?;
            self.inner.write_all(&compressed)?;
            self.crc = crc32_combine(self.crc, chunk_crc, len as u64);
            self.total_in = self.total_in.wrapping_add(len as u32);
        }
        Ok(())
    }

    /// Streams `len` raw bytes from `reader` directly into the deflate stream as uncompressed RFC 1951 stored blocks
    /// (bypassing deflate compression for already-compressed files like `game.pak`).
    fn write_stored_reader(&mut self, reader: &mut impl std::io::Read, mut len: u64) -> std::io::Result<()> {
        // Emit all pending compressed chunks first so the deflate stream is byte-aligned.
        self.flush_pending()?;
        let mut buf = vec![0u8; 65535];
        let mut local_crc = flate2::Crc::new();
        let total = len;
        while len > 0 {
            let chunk = (len as usize).min(65535);
            reader.read_exact(&mut buf[..chunk])?;
            local_crc.update(&buf[..chunk]);
            let l = chunk as u16;
            let nl = !l;
            let hdr = [0x00u8, (l & 0xff) as u8, (l >> 8) as u8, (nl & 0xff) as u8, (nl >> 8) as u8];
            self.inner.write_all(&hdr)?;
            self.inner.write_all(&buf[..chunk])?;
            len -= chunk as u64;
        }
        self.crc = crc32_combine(self.crc, local_crc.sum(), total);
        self.total_in = self.total_in.wrapping_add(total as u32);
        Ok(())
    }

    fn finish(mut self) -> std::io::Result<W> {
        self.flush_pending()?;
        // Emit a minimal final (BFINAL=1) empty deflate block to close the stream cleanly.
        let mut final_c = flate2::Compress::new(flate2::Compression::fast(), false);
        let mut tail = [0u8; 64];
        loop {
            let before = final_c.total_out();
            let status =
                final_c.compress(&[], &mut tail, flate2::FlushCompress::Finish).map_err(std::io::Error::other)?;
            let wrote = (final_c.total_out() - before) as usize;
            if wrote > 0 {
                self.inner.write_all(&tail[..wrote])?;
            }
            if matches!(status, flate2::Status::StreamEnd) || wrote == 0 {
                break;
            }
        }
        self.inner.write_all(&self.crc.to_le_bytes())?;
        self.inner.write_all(&self.total_in.to_le_bytes())?;
        self.inner.flush()?;
        Ok(self.inner)
    }
}

impl<W: std::io::Write> std::io::Write for SmartGzWriter<W> {
    fn write(&mut self, mut input: &[u8]) -> std::io::Result<usize> {
        let total = input.len();
        while !input.is_empty() {
            let space = Self::CHUNK_SIZE.saturating_sub(self.current.len());
            let take = space.min(input.len());
            self.current.extend_from_slice(&input[..take]);
            input = &input[take..];
            if self.current.len() >= Self::CHUNK_SIZE {
                self.pending.push(std::mem::take(&mut self.current));
                if self.pending.len() >= self.batch_limit {
                    self.flush_pending()?;
                }
            }
        }
        Ok(total)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.flush_pending()?;
        self.inner.flush()
    }
}

/// Packs the build folder `out_dir` (its files `rels`) into `<out_dir>.tar.gz`, below a folder named like it, with
/// the executable bit on `executables`. Already-compressed `game.pak` is streamed via raw deflate stored blocks.
fn write_tar_gz(out_dir: &Path, rels: &BTreeSet<String>, executables: &[&str]) -> Result<PathBuf, String> {
    use std::io::Write;
    let name = out_dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "Build".into());
    let archive = out_dir.with_file_name(format!("{name}.tar.gz"));
    let file = std::fs::File::create(&archive).map_err(|e| format!("{}: {e}", archive.display()))?;
    let gz = SmartGzWriter::new(std::io::BufWriter::new(file)).map_err(|e| e.to_string())?;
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
        let tar_path = format!("{name}/{rel}");
        if rel == "game.pak" && tar_path.len() <= 99 {
            h.set_path(&tar_path).map_err(|e| e.to_string())?;
            h.set_cksum();
            let w = tar.get_mut();
            w.write_all(h.as_bytes()).map_err(|e| e.to_string())?;
            w.write_stored_reader(&mut f, meta.len()).map_err(|e| e.to_string())?;
            let rem = (meta.len() % 512) as usize;
            if rem != 0 {
                w.write_all(&[0u8; 512][..512 - rem]).map_err(|e| e.to_string())?;
            }
        } else {
            tar.append_data(&mut h, &tar_path, &mut f).map_err(|e| e.to_string())?;
        }
    }
    let gz = tar.into_inner().map_err(|e| e.to_string())?;
    gz.finish().map_err(|e| e.to_string())?;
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

/// The report category of a file of the build (C++ `Category`).
fn category(rel: &str) -> &'static str {
    let p = Path::new(rel);
    let e = p.extension().map(|e| format!(".{}", e.to_string_lossy().to_lowercase())).unwrap_or_default();
    let top = rel.split('/').next().unwrap_or("");
    match e.as_str() {
        ".meta" => return "Metadata",
        _ if rel.starts_with("Library/ShaderCache/") => return "Shaders",
        _ if rel.starts_with("managed/GameAssembly.") => return "Scripts",
        _ if rel.ends_with("/texture.ptex") => return "Textures",
        _ if rel.ends_with("/mesh.pmesh") || rel.ends_with("/model.pmdl") => return "Models",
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

/// Removes empty directories below `dir` (skipping `Logs/`), bottom-up.
fn remove_empty_dirs(dir: &Path) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        if !p.is_dir() {
            continue;
        }
        if p.file_name().is_some_and(|n| n == "Logs") {
            continue;
        }
        remove_empty_dirs(&p);
        let _ = std::fs::remove_dir(&p);
    }
}

/// Scans `text` for 32-hex GUIDs and `Assets/...` / `Packages/...` asset paths that exist in `db`.
fn collect_text_asset_refs(text: &str, db: &zengine_assets::AssetDatabase, out: &mut Vec<String>) {
    let b = text.as_bytes();
    // 32-hex GUIDs (not preceded/followed by another hex digit).
    let mut i = 0;
    while i + 32 <= b.len() {
        if b[i].is_ascii_hexdigit() && (i == 0 || !b[i - 1].is_ascii_hexdigit()) {
            let mut j = i;
            while j < b.len() && b[j].is_ascii_hexdigit() {
                j += 1;
            }
            if j - i == 32
                && let Some(rec) = db.find_by_guid(zengine_core::Guid::parse(&text[i..j]))
            {
                out.push(rec.path.clone());
            }
            i = j;
        } else {
            i += 1;
        }
    }
    // Project-relative paths ("Assets/..." or "Packages/...").
    for prefix in ["Assets/", "Packages/"] {
        let mut rest = text;
        while let Some(pos) = rest.find(prefix) {
            let tail = &rest[pos..];
            let end = tail.find(['"', '\'', '\n', '\r', '\t', ')', ']', '>', ',', ';']).unwrap_or(tail.len());
            let cand = tail[..end].trim_end().replace('\\', "/");
            if db.find_by_path(&cand).is_some() {
                out.push(cand);
            }
            rest = &tail[prefix.len()..];
        }
    }
}

/// Assets reachable from build scenes, ProjectSettings, Resources/, StreamingAssets/ and shaders.
struct BuildAssetSet {
    /// Reachable asset paths (whose GUID records and `Library/Imported/<guid>/` caches are needed).
    paths: HashSet<String>,
    /// GUIDs of `paths`.
    guids: HashSet<String>,
    /// External files loaded from disk by each reachable model (`model_path -> [rel paths of images/buffers]`).
    /// Only needed for models that did not produce an up-to-date `model.pmdl` cache.
    model_externals: BTreeMap<String, Vec<String>>,
}

impl BuildAssetSet {
    /// Builds the exact allowed relative file paths under `Assets/` and `Packages/` plus the set of external
    /// model files still required by models that are not shipped as `cache_only` (`model.pmdl`).
    fn allowed_files(&self, cached_models: &HashSet<String>) -> (HashSet<String>, HashSet<String>) {
        let mut model_external_paths: HashSet<String> = HashSet::new();
        for (model_path, exts) in &self.model_externals {
            if !cached_models.contains(model_path) {
                model_external_paths.extend(exts.iter().cloned());
            }
        }
        let mut allowed_files: HashSet<String> = HashSet::new();
        let mut used_packages: HashSet<String> = HashSet::new();
        for p in self.paths.iter().chain(&model_external_paths) {
            allowed_files.insert(p.clone());
            allowed_files.insert(format!("{p}.meta"));
            let mut cur = p.as_str();
            while let Some((parent, _)) = cur.rsplit_once('/') {
                allowed_files.insert(format!("{parent}.meta"));
                cur = parent;
            }
            if let Some(rest) = p.strip_prefix("Packages/")
                && let Some((pkg, _)) = rest.split_once('/')
            {
                used_packages.insert(pkg.to_owned());
            }
        }
        for pkg in used_packages {
            allowed_files.insert(format!("Packages/{pkg}/package.json"));
            allowed_files.insert(format!("Packages/{pkg}/package.json.meta"));
        }
        (allowed_files, model_external_paths)
    }
}

fn is_always_included_asset(rel: &str) -> bool {
    if rel == "Assets/link.xml"
        || rel.starts_with("Assets/Resources/")
        || rel.contains("/Resources/")
        || rel.starts_with("Assets/StreamingAssets/")
    {
        return true;
    }
    let lower = rel.to_ascii_lowercase();
    matches!(
        Path::new(&lower).extension().and_then(|e| e.to_str()),
        Some("shader" | "hlsl" | "cginc" | "shadergraph" | "compute" | "vfx")
    )
}

fn collect_build_assets(
    db: &mut zengine_assets::AssetDatabase,
    root: &Path,
    scenes: &[String],
    settings_json: &str,
) -> BuildAssetSet {
    let mut queue: Vec<String> = Vec::new();
    for s in scenes {
        queue.push(s.replace('\\', "/"));
    }
    collect_text_asset_refs(settings_json, db, &mut queue);
    let always: Vec<String> =
        db.all().iter().filter(|r| !r.is_folder && is_always_included_asset(&r.path)).map(|r| r.path.clone()).collect();
    queue.extend(always);

    let mut paths: HashSet<String> = HashSet::new();
    let mut guids: HashSet<String> = HashSet::new();
    let mut model_externals: BTreeMap<String, Vec<String>> = BTreeMap::new();

    while let Some(path) = queue.pop() {
        if !paths.insert(path.clone()) {
            continue;
        }
        let Some(rec) = db.find_by_path(&path).cloned() else { continue };
        guids.insert(rec.guid.to_string());
        let abs = db.absolute_path(&path);
        let ext = abs.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
        let is_text = rec.asset_type.is_textual()
            || matches!(ext.as_str(), "shader" | "hlsl" | "cginc" | "shadergraph" | "compute" | "vfx" | "uxml" | "uss");
        // Read textual assets at most once and feed the text to both GUID reference discovery and path/ref scanning.
        let text = if is_text { zengine_core::files::read_text_file(&abs).ok() } else { None };
        for g in db.referenced_guids_with_text(&path, text.as_deref()) {
            if let Some(dep) = db.find_by_guid(zengine_core::Guid::parse(&g)).map(|r| r.path.clone())
                && !paths.contains(&dep)
            {
                queue.push(dep);
            }
        }
        if let Some(text) = &text {
            let mut extra = Vec::new();
            collect_text_asset_refs(text, db, &mut extra);
            for dep in extra {
                if !paths.contains(&dep) {
                    queue.push(dep);
                }
            }
        }
        if rec.asset_type == AssetType::Model {
            let mut exts = Vec::new();
            for ext_path in zengine_anim::model_externals(&abs) {
                let norm = lexical_normal(&ext_path);
                if let Ok(rel) = norm.strip_prefix(root) {
                    exts.push(rel.to_string_lossy().replace('\\', "/"));
                }
            }
            if !exts.is_empty() {
                model_externals.insert(path.clone(), exts);
            }
        }
    }

    BuildAssetSet { paths, guids, model_externals }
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
        let web_scripts = web && e.script_assembly_path().exists() && e.scripts().ready();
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
        if web && (profile.server_build || self.args.server_build) {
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
        let server = profile.server_build || self.args.server_build;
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
        let desktop_scripts_dir = root.join("Library").join("BuildScripts").join(target.rid());
        let web_scripts_dir = root.join("Library").join("BuildScripts").join("web");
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
            if server && !defines.iter().any(|d| d == "ZENGINE_SERVER") {
                defines.push("ZENGINE_SERVER".into());
            }
            match e.scripts().compile_project(&root, &scripts_out, &r.platform, &defines) {
                Err(diag) => return fail(r, format!("Script compilation for the player failed:\n{diag}")),
                Ok(diag) if !diag.is_empty() => r.warnings.push(diag),
                Ok(_) => {}
            }
            if aot {
                aot_scripts = std::fs::read_dir(&scripts_out)
                    .into_iter()
                    .flatten()
                    .filter_map(|x| x.ok().map(|x| x.path()))
                    .filter(|f| f.extension().is_some_and(|x| x == "dll"))
                    .collect();
                aot_scripts.sort();
                let manifest = "Library/ScriptAssemblies/Assemblies.json";
                let manifest_src = scripts_out.join("Assemblies.json");
                if manifest_src.is_file() {
                    put_content!(&mut r, &manifest_src, manifest);
                }
            } else if let Ok(rd) = std::fs::read_dir(&scripts_out) {
                for f in rd.filter_map(|x| x.ok().map(|x| x.path())) {
                    if !development && f.extension().is_some_and(|x| x == "pdb") {
                        let _ = std::fs::remove_file(&f);
                        continue;
                    }
                    let n = f.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                    let rel = format!("Library/ScriptAssemblies/{n}");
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
            progress!("Pack web", 0.0, "game.pak");
            let mut files = Vec::new();
            let web_hash = {
                use std::hash::Hasher;
                let mut h = std::hash::DefaultHasher::new();
                h.write(web_out.to_string_lossy().as_bytes());
                h.finish()
            };
            let web_stamp = root.join("Library").join("BuildPak").join(format!("web-{web_hash:016x}.json"));
            match write_pak_incremental(&pak_entries, &web_out.join("game.pak"), Some(&web_stamp)) {
                Ok(res) => {
                    r.copied += res.copied as i32;
                    r.skipped += res.skipped as i32;
                    files.push(("game.pak".to_string(), res.pak_size));
                }
                Err(err) => return fail(r, format!("Cannot pack the game: {err}")),
            }
            // The player of the other kind may be left from an earlier build, and files of earlier versions of this
            // one (uncompressed before 2026-11-22).
            let framework = web_out.join("_framework");
            let deflated_dir = if web_mt { "WebPlayer-mt" } else { "WebPlayer" };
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
                let mut boot = src.join("dotnet.js");
                let mut trimmed_wasm_dir: Option<PathBuf> = None;
                let mut trimmed_files: HashSet<String> = HashSet::new();
                let js = std::fs::read_to_string(&boot).unwrap_or_default();
                if let Some(mut roots) = web_boot_roots(&js) {
                    let link_xml = self.project_root.join("Assets").join("link.xml");
                    if let Ok(xml) = std::fs::read_to_string(&link_xml) {
                        let extra = parse_link_xml(&xml);
                        if !extra.is_empty() {
                            log_info!("Build: preserving {} assembly(ies) from Assets/link.xml", extra.len());
                            roots.extend(extra);
                        }
                    }
                    let scripts = web_scripts_dir.clone();
                    let cmd = json!({"cmd": "webAssemblies", "framework": src.to_string_lossy(),
                        "scripts": scripts.to_string_lossy(), "roots": roots});
                    let reply = self.with_scripts_renderer(|_| e.scripts().call(&cmd));
                    let reflection_preserved: Vec<String> = reply
                        .get("reflectionPreserved")
                        .and_then(Json::as_array)
                        .map(|a| a.iter().filter_map(Json::as_str).map(str::to_owned).collect())
                        .unwrap_or_default();
                    if !reflection_preserved.is_empty() {
                        log_info!(
                            "Build: preserved reflection-referenced assemblies: {}",
                            reflection_preserved.join(", ")
                        );
                    }
                    if let Some(warns) = reply.get("warnings").and_then(Json::as_array) {
                        for w in warns.iter().filter_map(Json::as_str) {
                            log_warn!("Build: {w}");
                            r.warnings.push(w.to_owned());
                        }
                    }
                    let drop: HashSet<String> = reply
                        .get("drop")
                        .and_then(Json::as_array)
                        .map(|a| a.iter().filter_map(Json::as_str).map(str::to_owned).collect())
                        .unwrap_or_default();
                    let staged = deflated.join("_framework").join("dotnet.js");

                    let mut il_trimmed = false;
                    let il_trim_disabled = std::env::var("ZENGINE_WEB_IL_TRIM").ok().as_deref() == Some("0");
                    if !il_trim_disabled {
                        match find_web_il_trim_tools(player, &self.exe_dir, web_mt) {
                            Ok(tools) => {
                                let trim_root = self.project_root.join("Library").join("WebIlTrim").join(if web_mt {
                                    "mt"
                                } else {
                                    "st"
                                });
                                let dll_out = trim_root.join("dll");
                                let wasm_out = trim_root.join("wasm");
                                let stamp_file = trim_root.join("stamp.json");
                                let mut script_dlls: Vec<String> = std::fs::read_dir(&scripts)
                                    .ok()
                                    .into_iter()
                                    .flatten()
                                    .flatten()
                                    .filter_map(|ent| {
                                        let name = ent.file_name().to_string_lossy().into_owned();
                                        name.ends_with(".dll").then_some(name)
                                    })
                                    .collect();
                                script_dlls.sort();
                                let features = web_boot_feature_switches(&js);
                                let core_assemblies = web_boot_core_assemblies(&js);
                                // Cache key across script DLLs, link.xml, boot js, reflection list, and trimmer tools.
                                let il_stamp = {
                                    use std::hash::Hasher;
                                    let mut h = std::hash::DefaultHasher::new();
                                    let hash_file = |p: &Path, h: &mut std::hash::DefaultHasher| {
                                        h.write(p.to_string_lossy().as_bytes());
                                        if let Ok(m) = std::fs::metadata(p) {
                                            h.write_u64(m.len());
                                            if let Ok(t) = m.modified()
                                                && let Ok(d) = t.duration_since(SystemTime::UNIX_EPOCH)
                                            {
                                                h.write_u128(d.as_nanos());
                                            }
                                        }
                                    };
                                    h.write(js.as_bytes());
                                    for d in &script_dlls {
                                        hash_file(&scripts.join(d), &mut h);
                                    }
                                    hash_file(&tools.illink, &mut h);
                                    hash_file(&tools.webcil, &mut h);
                                    if let Some(sub) = &tools.substitutions {
                                        hash_file(sub, &mut h);
                                    }
                                    if link_xml.is_file() {
                                        hash_file(&link_xml, &mut h);
                                    }
                                    for s in &reflection_preserved {
                                        h.write(s.as_bytes());
                                        h.write_u8(0);
                                    }
                                    for s in &core_assemblies {
                                        h.write(s.as_bytes());
                                        h.write_u8(0);
                                    }
                                    format!("{:016x}", h.finish())
                                };
                                let all_src_asms: HashSet<String> = web_boot_config(&js)
                                    .map(|(_, _, cfg)| {
                                        let mut s = HashSet::new();
                                        for ptr in ["/resources/coreAssembly", "/resources/assembly"] {
                                            if let Some(arr) = cfg.pointer(ptr).and_then(Json::as_array) {
                                                for item in arr {
                                                    if let Some(n) = item.get("name").and_then(Json::as_str) {
                                                        s.insert(n.to_owned());
                                                    }
                                                }
                                            }
                                        }
                                        s
                                    })
                                    .unwrap_or_default();

                                // Reuse cached ILLink + webcil outputs when all inputs match the stamp.
                                if let Ok(cached_text) = std::fs::read_to_string(&stamp_file)
                                    && let Ok(cached_json) = serde_json::from_str::<Json>(&cached_text)
                                    && cached_json.get("stamp").and_then(Json::as_str) == Some(il_stamp.as_str())
                                    && let Some(kept_arr) = cached_json.get("kept").and_then(Json::as_array)
                                    && staged.is_file()
                                {
                                    let kept_names: Vec<String> =
                                        kept_arr.iter().filter_map(Json::as_str).map(str::to_owned).collect();
                                    if !kept_names.is_empty() && kept_names.iter().all(|n| wasm_out.join(n).is_file()) {
                                        let kept_set: HashSet<String> = kept_names.iter().cloned().collect();
                                        rels.retain(|rel| !all_src_asms.contains(rel) || kept_set.contains(rel));
                                        for name in kept_names {
                                            rels.insert(name.clone());
                                            trimmed_files.insert(name);
                                        }
                                        trimmed_wasm_dir = Some(wasm_out.clone());
                                        boot = staged.clone();
                                        il_trimmed = true;
                                        log_info!(
                                            "Build: reused cached ILLink output ({} trimmed assemblies)",
                                            trimmed_files.len()
                                        );
                                    }
                                }

                                if !il_trimmed {
                                    let _ = std::fs::remove_dir_all(&trim_root);
                                    let _ = std::fs::create_dir_all(&dll_out);
                                    let _ = std::fs::create_dir_all(&wasm_out);
                                    let illink_args = build_illink_args(
                                        &tools.il_dirs,
                                        &scripts,
                                        &script_dlls,
                                        &reflection_preserved,
                                        &core_assemblies,
                                        link_xml.is_file().then_some(link_xml.as_path()),
                                        tools.substitutions.as_deref(),
                                        &features,
                                        &dll_out,
                                    );
                                    // Non-blocking spawn with pipe drain threads so editor progress stays responsive.
                                    let spawn_res = std::process::Command::new(&tools.dotnet)
                                        .arg(&tools.illink)
                                        .args(&illink_args)
                                        .stdout(std::process::Stdio::piped())
                                        .stderr(std::process::Stdio::piped())
                                        .spawn();
                                    let out = match spawn_res {
                                        Ok(mut child) => {
                                            use std::io::Read;
                                            let stdout_t = child.stdout.take().map(|mut s| {
                                                std::thread::spawn(move || {
                                                    let mut b = Vec::new();
                                                    let _ = s.read_to_end(&mut b);
                                                    b
                                                })
                                            });
                                            let stderr_t = child.stderr.take().map(|mut s| {
                                                std::thread::spawn(move || {
                                                    let mut b = Vec::new();
                                                    let _ = s.read_to_end(&mut b);
                                                    b
                                                })
                                            });
                                            let started = Instant::now();
                                            let status = loop {
                                                match child.try_wait() {
                                                    Ok(Some(st)) => break Ok(st),
                                                    Ok(None) => {
                                                        let t = started.elapsed().as_secs_f32();
                                                        if self.report_progress(
                                                            "Pack web",
                                                            0.5 * (1.0 - (-t / 15.0).exp()),
                                                            "Trimming .NET assemblies (ILLink)",
                                                        ) {
                                                            let _ = child.kill();
                                                            let _ = child.wait();
                                                            return fail(r, BUILD_CANCELLED.into());
                                                        }
                                                        std::thread::sleep(std::time::Duration::from_millis(25));
                                                    }
                                                    Err(err) => break Err(err),
                                                }
                                            };
                                            let stdout = stdout_t.and_then(|t| t.join().ok()).unwrap_or_default();
                                            let stderr = stderr_t.and_then(|t| t.join().ok()).unwrap_or_default();
                                            status.map(|status| std::process::Output { status, stdout, stderr })
                                        }
                                        Err(e) => Err(e),
                                    };
                                    match out {
                                        Ok(res) if res.status.success() => {
                                            let combined = format!(
                                                "{}\n{}",
                                                String::from_utf8_lossy(&res.stdout),
                                                String::from_utf8_lossy(&res.stderr)
                                            );
                                            let il_warns =
                                                combined.lines().filter(|l| l.contains("warning IL2")).count();
                                            if il_warns > 0 {
                                                log_info!(
                                                    "Build: ILLink completed with {il_warns} IL2xxx analysis warning(s)"
                                                );
                                            }
                                            let conv_cmd = json!({
                                                "cmd": "webcilConvert",
                                                "converter": tools.webcil.to_string_lossy(),
                                                "inputDir": dll_out.to_string_lossy(),
                                                "outputDir": wasm_out.to_string_lossy(),
                                                "skip": script_dlls,
                                            });
                                            let conv_reply =
                                                self.with_scripts_renderer(|_| e.scripts().call(&conv_cmd));
                                            if let Some(err) = conv_reply.get("error").and_then(Json::as_str) {
                                                let msg = format!(
                                                    "Webcil conversion after ILLink failed ({err}); falling back to assembly-level trimming"
                                                );
                                                log_warn!("Build: {msg}");
                                                r.warnings.push(msg);
                                            } else {
                                                let mut kept: HashMap<String, (u64, String)> = HashMap::new();
                                                if let (Some(sizes), Some(hashes)) = (
                                                    conv_reply.get("sizes").and_then(Json::as_object),
                                                    conv_reply.get("hashes").and_then(Json::as_object),
                                                ) {
                                                    for (name, sz) in sizes {
                                                        if let (Some(s), Some(h)) =
                                                            (sz.as_u64(), hashes.get(name).and_then(Json::as_str))
                                                        {
                                                            kept.insert(name.clone(), (s, h.to_owned()));
                                                        }
                                                    }
                                                }
                                                if let Some(trimmed_js) = web_boot_with_trimmed(&js, &kept) {
                                                    let current =
                                                        std::fs::read_to_string(&staged).is_ok_and(|t| t == trimmed_js);
                                                    let _ = std::fs::create_dir_all(
                                                        staged.parent().unwrap_or(Path::new("")),
                                                    );
                                                    if current || std::fs::write(&staged, &trimmed_js).is_ok() {
                                                        let total_bytes: u64 = kept.values().map(|(s, _)| *s).sum();
                                                        log_info!(
                                                            "Build: ILLink trimmed _framework to {} assemblies ({:.2} MiB uncompressed webcil)",
                                                            kept.len(),
                                                            total_bytes as f64 / (1024.0 * 1024.0)
                                                        );
                                                        let mut kept_list: Vec<&str> =
                                                            kept.keys().map(String::as_str).collect();
                                                        kept_list.sort_unstable();
                                                        let _ = std::fs::write(
                                                            &stamp_file,
                                                            serde_json::to_string(&json!({
                                                                "stamp": il_stamp,
                                                                "kept": kept_list,
                                                            }))
                                                            .unwrap_or_default(),
                                                        );
                                                        rels.retain(|rel| {
                                                            !all_src_asms.contains(rel) || kept.contains_key(rel)
                                                        });
                                                        for name in kept.keys() {
                                                            rels.insert(name.clone());
                                                            trimmed_files.insert(name.clone());
                                                        }
                                                        trimmed_wasm_dir = Some(wasm_out);
                                                        boot = staged.clone();
                                                        il_trimmed = true;
                                                    }
                                                } else {
                                                    let msg = "ILLink output is missing a required coreAssembly; falling back to assembly-level trimming".to_owned();
                                                    log_warn!("Build: {msg}");
                                                    r.warnings.push(msg);
                                                }
                                            }
                                        }
                                        Ok(res) => {
                                            let stderr = String::from_utf8_lossy(&res.stderr);
                                            let stdout = String::from_utf8_lossy(&res.stdout);
                                            log_warn!("Build: ILLink exited with {}: {stdout}{stderr}", res.status);
                                            r.warnings.push(format!(
                                                "ILLink exited with {}; falling back to assembly-level trimming",
                                                res.status
                                            ));
                                        }
                                        Err(err) => {
                                            let msg = format!(
                                                "Cannot run ILLink ({err}); falling back to assembly-level trimming"
                                            );
                                            log_warn!("Build: {msg}");
                                            r.warnings.push(msg);
                                        }
                                    }
                                }
                            }
                            Err(reason) => {
                                let msg = format!(
                                    "Member-level ILLink trimming skipped ({reason}); using assembly-level trimming"
                                );
                                log_warn!("Build: {msg}");
                                r.warnings.push(msg);
                            }
                        }
                    }

                    if !il_trimmed {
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
                }
                let names: BTreeSet<String> = rels.iter().map(|rel| web_name(rel)).collect();
                for f in walk_files(&framework).0 {
                    if !names.contains(&rel_path(&f, &framework)) {
                        let _ = std::fs::remove_file(f);
                    }
                }
                let staged_root = if trimmed_wasm_dir.is_some() {
                    self.project_root.join("Library").join(format!("{deflated_dir}-il"))
                } else {
                    deflated.clone()
                };
                // Deflate missing/stale `_framework/*.wasm` files in parallel across all cores before syncing.
                let fw_jobs: Vec<(String, PathBuf, PathBuf, PathBuf)> = rels
                    .iter()
                    .map(|rel| {
                        let name = web_name(rel);
                        let staged = staged_root.join("_framework").join(&name);
                        let dst = framework.join(&name);
                        let from = if rel == "dotnet.js" {
                            boot.clone()
                        } else if let Some(ref wdir) = trimmed_wasm_dir
                            && trimmed_files.contains(rel)
                        {
                            wdir.join(rel)
                        } else {
                            src.join(rel)
                        };
                        (name, from, staged, dst)
                    })
                    .collect();
                let wasm_jobs: Vec<usize> = fw_jobs
                    .iter()
                    .enumerate()
                    .filter(|(_, (_, from, _, _))| from.to_string_lossy().ends_with(".wasm"))
                    .map(|(i, _)| i)
                    .collect();
                let wasm_errs: Vec<std::sync::Mutex<Option<String>>> =
                    wasm_jobs.iter().map(|_| std::sync::Mutex::new(None)).collect();
                zengine_platform::JobSystem::get().parallel_for(wasm_jobs.len(), |k| {
                    let (_, ref from, ref staged, _) = fw_jobs[wasm_jobs[k]];
                    if let Err(err) = stage_web_wasm(from, staged) {
                        *wasm_errs[k].lock().unwrap_or_else(|e| e.into_inner()) = Some(err);
                    }
                });
                for err in wasm_errs {
                    if let Some(msg) = err.into_inner().unwrap_or_else(|e| e.into_inner()) {
                        r.warnings.push(msg);
                    }
                }
                for (name, from, staged, dst) in &fw_jobs {
                    if from.to_string_lossy().ends_with(".wasm") {
                        sync_file(staged, dst, &mut r);
                    } else {
                        sync_file(from, dst, &mut r);
                    }
                    files.push((format!("_framework/{name}"), std::fs::metadata(dst).map(|m| m.len()).unwrap_or(0)));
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
    /// [`crate::web_server`]), in the default browser. False when there is none to run on this machine.
    fn run_last_build(&mut self) -> bool {
        let exe = self.build_pipeline.last_build_exe.clone();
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
    fn request_build(&mut self, run: bool) {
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
    fn run_requested_build(&mut self) {
        if let Some(build) = self.build_pipeline.requested.take() {
            build(self);
        }
    }

    /// The Build Player dialog's Build button: builds at the next frame.
    fn request_build_from_dialog(&mut self) {
        self.build_pipeline.requested = Some(Box::new(|a: &mut EditorApp| a.build_from_dialog()));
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

/// Rebuilds `<managed>/aot/ZEngine.dll` automatically when missing or older than `<managed>/ZEngine.dll`
/// (in a source checkout where `managed/ZEngine/ZEngine.csproj` is reachable), preventing stale NativeAOT
/// `TypeLoadException` mismatches after engine API updates.
fn ensure_fresh_aot_zengine(managed: &Path, aot_zengine: &Path) -> Result<(), String> {
    let main_dll = managed.join("ZEngine.dll");
    let main_mtime = std::fs::metadata(&main_dll).and_then(|m| m.modified()).ok();
    let aot_mtime = std::fs::metadata(aot_zengine).and_then(|m| m.modified()).ok();
    let stale = match (main_mtime, aot_mtime) {
        (_, None) => true,
        (Some(m), Some(a)) => m > a + std::time::Duration::from_secs(2),
        (None, Some(_)) => false,
    };
    if !stale {
        return Ok(());
    }
    let csproj = managed
        .ancestors()
        .take(4)
        .map(|a| a.join("managed").join("ZEngine").join("ZEngine.csproj"))
        .find(|p| p.is_file());
    let Some(csproj) = csproj else {
        if aot_zengine.is_file() {
            return Err(format!(
                "NativeAOT: {} is older than {}; rebuild the AOT ZEngine.dll if scripts reference newly added APIs",
                aot_zengine.display(),
                main_dll.display()
            ));
        }
        return Ok(());
    };
    let aot_out = managed.join("aot");
    let _ = std::fs::create_dir_all(&aot_out);
    log_info!("Build: refreshing NativeAOT ZEngine.dll ({})", aot_zengine.display());
    let out = std::process::Command::new("dotnet")
        .arg("build")
        .arg(&csproj)
        .args(["-c", "Release", "-p:ZEngineAot=true", "-p:BaseIntermediateOutputPath=obj/aot/", "-o"])
        .arg(&aot_out)
        .args(["--nologo", "-v:minimal"])
        .output()
        .map_err(|e| format!("NativeAOT: failed to run `dotnet build` for AOT ZEngine.dll: {e}"))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        let stdout = String::from_utf8_lossy(&out.stdout);
        return Err(format!("NativeAOT: automatic rebuild of aot/ZEngine.dll failed:\n{stdout}{stderr}"));
    }
    Ok(())
}

#[cfg(test)]
mod link_xml_tests {
    use std::collections::{HashMap, HashSet};

    use super::{
        build_illink_args, dotnet_deps_without, find_web_il_trim_tools, parse_link_xml, sha256, web_boot_config,
        web_boot_feature_switches, web_boot_with_trimmed,
    };

    #[test]
    fn parse_link_xml_extracts_assemblies_and_skips_comments() {
        let xml = r#"
<linker>
  <!-- <assembly fullname="Ignored.Commented" /> -->
  <assembly fullname="System.Xml" preserve="all" />
  <assembly fullname="System.Net.Http.dll, Version=11.0.0.0, Culture=neutral" />
  <assembly name='System.Text.RegularExpressions.wasm'/>
  <assembly fullname="system.xml" />
</linker>"#;
        assert_eq!(parse_link_xml(xml), vec!["System.Xml", "System.Net.Http", "System.Text.RegularExpressions"]);
    }

    #[test]
    fn dotnet_deps_without_removes_dropped_runtime_dlls_only() {
        let deps = r#"{
  "targets": {
    ".NETCoreApp,Version=v11.0/win-x64": {
      "Microsoft.NETCore.App.Runtime.win-x64/11.0.0": {
        "runtime": {
          "System.Private.CoreLib.dll": { "assemblyVersion": "11.0.0.0" },
          "Microsoft.VisualBasic.dll": { "assemblyVersion": "10.0.0.0" },
          "System.Xml.dll": { "assemblyVersion": "4.0.0.0" }
        },
        "native": {
          "coreclr.dll": { "fileVersion": "11.0.0.0" }
        }
      }
    }
  }
}"#;
        let drop: HashSet<String> = ["Microsoft.VisualBasic.dll".into(), "System.Xml.dll".into()].into();
        let trimmed = dotnet_deps_without(deps, &drop).expect("should trim");
        let parsed: serde_json::Value = serde_json::from_str(&trimmed).unwrap();
        let rt = parsed
            .pointer(
                "/targets/.NETCoreApp,Version=v11.0~1win-x64/Microsoft.NETCore.App.Runtime.win-x64~111.0.0/runtime",
            )
            .unwrap()
            .as_object()
            .unwrap();
        assert_eq!(rt.len(), 1);
        assert!(rt.contains_key("System.Private.CoreLib.dll"));
        let nat = parsed
            .pointer("/targets/.NETCoreApp,Version=v11.0~1win-x64/Microsoft.NETCore.App.Runtime.win-x64~111.0.0/native")
            .unwrap()
            .as_object()
            .unwrap();
        assert!(nat.contains_key("coreclr.dll"));
    }

    #[test]
    fn sha256_matches_nist_abc_vector() {
        let digest = sha256(b"abc");
        let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(hex, "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    }

    #[test]
    fn web_boot_with_trimmed_updates_sizes_hashes_and_drops_unused() {
        let js = r#"var cfg = /*json-start*/{
  "mainAssemblyName": "ZEngine.Web",
  "resources": {
    "hash": "sha256-old",
    "wasmNative": [{"name": "dotnet.native.wasm", "hash": "sha256-nat"}],
    "coreAssembly": [
      {"name": "System.Private.CoreLib.wasm", "payloadSize": 1000, "hash": "sha256-oldcore"}
    ],
    "assembly": [
      {"name": "ZEngine.wasm", "payloadSize": 500, "hash": "sha256-oldz"},
      {"name": "Unused.wasm", "payloadSize": 999, "hash": "sha256-unused"}
    ]
  },
  "runtimeConfig": {
    "runtimeOptions": {
      "configProperties": {
        "System.Globalization.Invariant": true,
        "System.Diagnostics.Debugger.IsSupported": false
      }
    }
  }
}/*json-end*/;"#;
        let features = web_boot_feature_switches(js);
        assert!(features.contains(&("System.Globalization.Invariant".into(), "true".into())));
        assert!(features.contains(&("System.Diagnostics.Debugger.IsSupported".into(), "false".into())));
        assert!(
            features.contains(&("System.Text.Json.JsonSerializer.IsReflectionEnabledByDefault".into(), "true".into()))
        );

        let mut kept = HashMap::new();
        kept.insert("System.Private.CoreLib.wasm".into(), (222u64, "sha256-newcore".into()));
        kept.insert("ZEngine.wasm".into(), (111u64, "sha256-newz".into()));

        let updated = web_boot_with_trimmed(js, &kept).expect("should rewrite boot config");
        let (_, _, cfg) = web_boot_config(&updated).expect("valid boot json");
        let core = cfg.pointer("/resources/coreAssembly").unwrap().as_array().unwrap();
        assert_eq!(core.len(), 1);
        assert_eq!(core[0]["payloadSize"], 222);
        assert_eq!(core[0]["hash"], "sha256-newcore");

        let asms = cfg.pointer("/resources/assembly").unwrap().as_array().unwrap();
        assert_eq!(asms.len(), 1);
        assert_eq!(asms[0]["name"], "ZEngine.wasm");
        assert_eq!(asms[0]["payloadSize"], 111);
        assert_eq!(asms[0]["hash"], "sha256-newz");

        let res_hash = cfg.pointer("/resources/hash").unwrap().as_str().unwrap();
        assert!(res_hash.starts_with("sha256-"));
        assert_ne!(res_hash, "sha256-old");

        // Missing coreAssembly must fail so the caller falls back.
        kept.remove("System.Private.CoreLib.wasm");
        assert!(web_boot_with_trimmed(js, &kept).is_none());
    }

    #[test]
    fn find_web_il_trim_tools_discovers_or_reports_missing() {
        let tmp = tempfile::tempdir().unwrap();
        let player = tmp.path().join("dotnet");
        let exe_dir = tmp.path().join("bin");
        std::fs::create_dir_all(&exe_dir).unwrap();
        assert!(find_web_il_trim_tools(&player, &exe_dir, false).is_err());

        let il = player.join("il");
        let tools = il.join("tools");
        std::fs::create_dir_all(&tools).unwrap();
        for f in ["ZEngine.Web.dll", "ZEngine.dll", "System.Private.CoreLib.dll"] {
            std::fs::write(il.join(f), b"stub").unwrap();
        }
        std::fs::write(tools.join("illink.dll"), b"stub").unwrap();
        std::fs::write(tools.join("Microsoft.NET.WebAssembly.Webcil.dll"), b"stub").unwrap();

        let found = find_web_il_trim_tools(&player, &exe_dir, false).expect("tools should be found");
        assert_eq!(found.illink, tools.join("illink.dll"));
        assert_eq!(found.webcil, tools.join("Microsoft.NET.WebAssembly.Webcil.dll"));
        assert_eq!(found.il_dirs, vec![il]);
    }

    #[test]
    fn build_illink_args_includes_roots_scripts_link_xml_and_features() {
        let tmp = tempfile::tempdir().unwrap();
        let il_dir = tmp.path().join("il");
        let scripts_dir = tmp.path().join("scripts");
        let out_dir = tmp.path().join("out");
        std::fs::create_dir_all(&il_dir).unwrap();
        std::fs::create_dir_all(&scripts_dir).unwrap();
        let link_xml = tmp.path().join("link.xml");
        std::fs::write(&link_xml, "<linker/>").unwrap();

        let subs_xml = tmp.path().join("ILLink.Substitutions.WasmIntrinsics.xml");
        std::fs::write(&subs_xml, "<linker/>").unwrap();

        let args = build_illink_args(
            &[il_dir],
            &scripts_dir,
            &["GameScripts.dll".into()],
            &["System.Xml".into()],
            &["System.Private.CoreLib".into()],
            Some(&link_xml),
            Some(&subs_xml),
            &[("System.Globalization.Invariant".into(), "true".into())],
            &out_dir,
        );
        assert!(args.windows(3).any(|w| w == ["-a", "ZEngine.Web", "all"]));
        assert!(args.windows(3).any(|w| w == ["-a", "ZEngine", "all"]));
        assert!(args.windows(3).any(|w| w == ["-a", "GameScripts", "all"]));
        assert!(args.windows(3).any(|w| w == ["-a", "System.Xml", "all"]));
        assert!(args.windows(3).any(|w| w == ["--action", "copy", "System.Private.CoreLib"]));
        assert!(args.windows(2).any(|w| w[0] == "-x" && w[1].ends_with("link.xml")));
        assert!(args.windows(2).any(|w| w[0] == "--substitutions" && w[1].ends_with("WasmIntrinsics.xml")));
        assert!(args.windows(3).any(|w| w == ["--feature", "System.Globalization.Invariant", "true"]));
        assert!(args.windows(2).any(|w| w == ["--trim-mode", "link"]));
    }

    #[test]
    fn smart_gz_writer_round_trips_parallel_compressed_and_stored_blocks() {
        use std::io::{Read, Write};
        let part1: Vec<u8> = (0..(1200 * 1024)).map(|i| ((i * 31 + 7) % 251) as u8).collect();
        let stored: Vec<u8> = (0..(200 * 1024)).map(|i| ((i * 73 + 19) % 256) as u8).collect();
        let part2: Vec<u8> = b"managed/ZEngine.dll header and trailing bytes!".repeat(20_000);

        let mut gz = super::SmartGzWriter::new(Vec::new()).unwrap();
        gz.write_all(&part1).unwrap();
        gz.write_stored_reader(&mut std::io::Cursor::new(&stored), stored.len() as u64).unwrap();
        gz.write_all(&part2).unwrap();
        let encoded = gz.finish().unwrap();

        let mut decoded = Vec::new();
        flate2::read::GzDecoder::new(encoded.as_slice()).read_to_end(&mut decoded).unwrap();
        let mut expected = Vec::with_capacity(part1.len() + stored.len() + part2.len());
        expected.extend_from_slice(&part1);
        expected.extend_from_slice(&stored);
        expected.extend_from_slice(&part2);
        assert_eq!(decoded, expected);
    }
}
