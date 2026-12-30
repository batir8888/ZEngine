//! Web player staging, `.wasm` deflation, `link.xml` parsing, boot-config rewriting, and ILLink trimming helpers.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};

use serde_json::json;
use zengine_core::Json;

use super::BuildReport;
use super::assets::sync_file;

/// The files of the web player (`players/web/`, or a cargo target folder).
pub(super) const WEB_PLAYER_FILES: [&str; 2] = ["zengine-player.js", "zengine_player.wasm"];

/// The name a web player file goes out as: WebAssembly raw-deflated as `<name>.z` (the pages inflate it with
/// `DecompressionStream("deflate-raw")`; it shrinks to about a third), the rest as it is.
pub(super) fn web_name(rel: &str) -> String {
    if rel.ends_with(".wasm") { format!("{rel}.z") } else { rel.to_owned() }
}

/// Stages a compressed `.wasm` file at `staged` if missing or older than `src` (level 6 default compression,
/// much faster than level 9 with negligible size difference). Safe to call in parallel across files.
pub(super) fn stage_web_wasm(src: &Path, staged: &Path) -> Result<(), String> {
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
pub(super) fn sync_web_file(src: &Path, staged: &Path, dst: &Path, r: &mut BuildReport) -> bool {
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
pub(super) fn web_boot_config(js: &str) -> Option<(usize, usize, Json)> {
    const START: &str = "/*json-start*/";
    let start = js.find(START)? + START.len();
    let end = start + js[start..].find("/*json-end*/")?;
    Some((start, end, serde_json::from_str(&js[start..end]).ok()?))
}

/// The assemblies the .NET web player starts from: its main assembly and the core assemblies of its boot config.
pub(super) fn web_boot_roots(js: &str) -> Option<Vec<String>> {
    let (_, _, config) = web_boot_config(js)?;
    let mut roots = vec![config.get("mainAssemblyName")?.as_str()?.to_owned()];
    let core = config.pointer("/resources/coreAssembly").and_then(Json::as_array).into_iter().flatten();
    roots.extend(core.filter_map(|a| a.get("name")?.as_str()).map(|n| n.trim_end_matches(".wasm").to_owned()));
    Some(roots)
}

/// Parses an optional `Assets/link.xml` (`<linker><assembly fullname="System.Xml" .../></linker>`) to preserve
/// assemblies loaded dynamically via reflection in trimmed web builds.
pub(super) fn parse_link_xml(xml: &str) -> Vec<String> {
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
pub(super) fn dotnet_deps_without(json_text: &str, drop: &HashSet<String>) -> Option<String> {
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
pub(super) fn web_boot_without(js: &str, drop: &HashSet<String>) -> Option<String> {
    let (start, end, mut config) = web_boot_config(js)?;
    let list = config.pointer_mut("/resources/assembly")?.as_array_mut()?;
    list.retain(|a| a.get("name").and_then(Json::as_str).is_none_or(|n| !drop.contains(n)));
    Some(format!("{}{}{}", &js[..start], serde_json::to_string_pretty(&config).ok()?, &js[end..]))
}

/// FIPS 180-4 SHA-256 digest (used to recompute `resources.hash` in `dotnet.js` boot config).
pub(super) fn sha256(data: &[u8]) -> [u8; 32] {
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

pub(super) fn sha256_integrity(data: &[u8]) -> String {
    format!("sha256-{}", zengine_core::base64::encode(&sha256(data)))
}

/// Reads ILLink `--feature` switches from the web player's `dotnet.js` `runtimeConfig.runtimeOptions.configProperties`,
/// supplemented with standard browser-wasm SDK trimmer defaults, while forcing
/// `System.Text.Json.JsonSerializer.IsReflectionEnabledByDefault=true` for game scripts.
pub(super) fn web_boot_feature_switches(js: &str) -> Vec<(String, String)> {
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
pub(super) fn web_boot_with_trimmed(js: &str, kept: &HashMap<String, (u64, String)>) -> Option<String> {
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

pub(super) struct WebIlTrimTools {
    pub(super) dotnet: PathBuf,
    pub(super) illink: PathBuf,
    pub(super) webcil: PathBuf,
    pub(super) il_dirs: Vec<PathBuf>,
    pub(super) substitutions: Option<PathBuf>,
}

pub(super) fn latest_subdir(dir: &Path) -> Option<PathBuf> {
    let mut dirs: Vec<PathBuf> =
        std::fs::read_dir(dir).ok()?.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
    dirs.sort();
    dirs.pop()
}

pub(super) fn nuget_packages_dir() -> Option<PathBuf> {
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

pub(super) fn find_nuget_tool(nuget: &Path, pkg: &str, preferred_ver: Option<&str>, rel: &str) -> Option<PathBuf> {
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
pub(super) fn find_web_il_trim_tools(player: &Path, exe_dir: &Path, web_mt: bool) -> Result<WebIlTrimTools, String> {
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
pub(super) fn web_boot_core_assemblies(js: &str) -> Vec<String> {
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
pub(super) fn build_illink_args(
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
        let stem = asm.trim_suffix(".dll");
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
pub(super) fn web_build_version(web_out: &Path, files: &[(String, u64)]) -> String {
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
