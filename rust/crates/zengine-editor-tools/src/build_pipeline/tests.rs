//! Unit tests for `link.xml` parsing, boot-config rewriting, `.deps.json` trimming, and ILLink CLI args.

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
        .pointer("/targets/.NETCoreApp,Version=v11.0~1win-x64/Microsoft.NETCore.App.Runtime.win-x64~111.0.0/runtime")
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
    assert!(features.contains(&("System.Text.Json.JsonSerializer.IsReflectionEnabledByDefault".into(), "true".into())));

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
    assert!(args.array_windows().any(|w| w == &["-a", "ZEngine.Web", "all"]));
    assert!(args.array_windows().any(|w| w == &["-a", "ZEngine", "all"]));
    assert!(args.array_windows().any(|w| w == &["-a", "GameScripts", "all"]));
    assert!(args.array_windows().any(|w| w == &["-a", "System.Xml", "all"]));
    assert!(args.array_windows().any(|w| w == &["--action", "copy", "System.Private.CoreLib"]));
    assert!(args.array_windows().any(|[a, b]| a == "-x" && b.ends_with("link.xml")));
    assert!(args.array_windows().any(|[a, b]| a == "--substitutions" && b.ends_with("WasmIntrinsics.xml")));
    assert!(args.array_windows().any(|w| w == &["--feature", "System.Globalization.Invariant", "true"]));
    assert!(args.array_windows().any(|w| w == &["--trim-mode", "link"]));
}

#[test]
fn smart_gz_writer_round_trips_parallel_compressed_and_stored_blocks() {
    use std::io::{Read, Write};
    let part1: Vec<u8> = (0..(1200 * 1024)).map(|i| ((i * 31 + 7) % 251) as u8).collect();
    let stored: Vec<u8> = (0..(200 * 1024)).map(|i| ((i * 73 + 19) % 256) as u8).collect();
    let part2: Vec<u8> = b"managed/ZEngine.dll header and trailing bytes!".repeat(20_000);

    let mut gz = super::pak::SmartGzWriter::new(Vec::new()).unwrap();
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
