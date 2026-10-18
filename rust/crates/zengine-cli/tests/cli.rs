//! The `zengine` binary on throwaway projects: envelope, exit codes, offline project commands.

use std::path::Path;
use std::process::Command;

use serde_json::Value as Json;

/// Runs `zengine --json <args>`: (exit code, envelope).
fn zengine(args: &[&str]) -> (i32, Json) {
    let out = Command::new(env!("CARGO_BIN_EXE_zengine"))
        .arg("--json")
        .args(args)
        .env_remove("ZENGINE_PROJECT")
        .env_remove("ZENGINE_FORMAT")
        .output()
        .expect("run zengine");
    let text = String::from_utf8_lossy(&out.stdout);
    let env: Json = serde_json::from_str(&text).unwrap_or_else(|e| panic!("not an envelope ({e}): {text}"));
    (out.status.code().unwrap_or(-1), env)
}

fn p(dir: &Path) -> String {
    dir.to_string_lossy().into_owned()
}

#[test]
fn envelope_and_usage_errors() {
    let (code, env) = zengine(&["version"]);
    assert_eq!(code, 0);
    assert_eq!(env["ok"], true);
    assert_eq!(env["command"], "version");
    assert!(env["data"]["projectFormat"].is_number());

    let (code, env) = zengine(&["project", "--no-such-flag"]);
    assert_eq!(code, 2);
    assert_eq!(env["ok"], false);
    assert_eq!(env["errors"][0]["code"], "USAGE");
}

#[test]
fn manifest_lists_commands_and_exit_codes() {
    let (code, env) = zengine(&["commands"]);
    assert_eq!(code, 0);
    let cmds = env["data"]["commands"].as_array().unwrap();
    let names: Vec<&str> = cmds.iter().map(|c| c["name"].as_str().unwrap()).collect();
    for n in ["project new", "project settings set", "build", "test run", "run", "editor script"] {
        assert!(names.contains(&n), "{n} missing from {names:?}");
    }
    let build = cmds.iter().find(|c| c["name"] == "build").unwrap();
    assert_eq!(build["mode"], "batch");
    assert!(build["args"].as_array().unwrap().iter().any(|a| a["long"] == "--out"));
    let codes = env["data"]["exitCodes"].as_array().unwrap();
    assert!(codes.iter().any(|c| c["token"] == "TESTS_FAILED" && c["code"] == 6));
    assert!(codes.iter().any(|c| c["token"] == "TIMEOUT" && c["retryable"] == true));
}

#[test]
fn project_lifecycle() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("Game");
    let (code, env) = zengine(&["project", "new", &p(&root), "--name", "Test Game"]);
    assert_eq!(code, 0, "{env}");
    assert!(root.join("Assets/Scenes/Main.scene").is_file());
    assert!(root.join("Assets/Scripts/Spinner.cs").is_file());

    let (code, env) = zengine(&["project", "new", &p(&root)]);
    assert_eq!(code, 1);
    assert_eq!(env["errors"][0]["code"], "ALREADY_EXISTS");

    let (code, env) = zengine(&["-p", &p(&root), "project", "info"]);
    assert_eq!(code, 0);
    assert_eq!(env["data"]["productName"], "Test Game");
    assert_eq!(env["data"]["openInEditor"], false);
    assert_eq!(env["data"]["scenes"].as_array().unwrap().len(), 2);
    assert!(!root.join("Temp").exists(), "the lock probe must not leave Temp/ behind");

    // Settings: set, read back, typos and type errors.
    let (code, _) = zengine(&["-p", &p(&root), "project", "settings", "set", "gravity.1", "-20"]);
    assert_eq!(code, 0);
    let (_, env) = zengine(&["-p", &p(&root), "project", "settings", "get", "gravity"]);
    assert_eq!(env["data"]["value"][1], -20.0);
    let (code, env) = zengine(&["-p", &p(&root), "project", "settings", "set", "gravty", "1"]);
    assert_eq!(code, 11);
    assert_eq!(env["errors"][0]["code"], "NOT_FOUND");
    let (code, _) = zengine(&["-p", &p(&root), "project", "settings", "set", "fixedTimestep", "\"fast\""]);
    assert_eq!(code, 10);
    let (code, env) = zengine(&["-p", &p(&root), "project", "settings", "set", "productName", "Renamed", "--dry-run"]);
    assert_eq!(code, 0);
    assert_eq!(env["data"]["dryRun"], true);
    let (_, env) = zengine(&["-p", &p(&root), "project", "settings", "get", "productName"]);
    assert_eq!(env["data"]["value"], "Test Game");

    // Validation: clean, then a broken asset reference (exit 10).
    let (code, env) = zengine(&["-p", &p(&root), "project", "validate"]);
    assert_eq!(code, 0, "{env}");
    let mat = root.join("Assets/Materials/Broken.mat");
    std::fs::write(&mat, r#"{"shader":"builtin:Standard","mainTex":"fedcba9876543210fedcba9876543210"}"#).unwrap();
    std::fs::write(
        root.join("Assets/Materials/Broken.mat.meta"),
        r#"{"fileFormatVersion":1,"guid":"0123456789abcdef0123456789abcdef"}"#,
    )
    .unwrap();
    let (code, env) = zengine(&["-p", &p(&root), "project", "validate"]);
    assert_eq!(code, 10, "{env}");
    assert_eq!(env["data"]["errors"][0]["type"], "asset-ref");

    // Clean.
    std::fs::create_dir_all(root.join("Library/Imported")).unwrap();
    std::fs::write(root.join("Library/Imported/x"), "x").unwrap();
    let (code, env) = zengine(&["-p", &p(&root), "project", "clean", "--library", "--dry-run"]);
    assert_eq!(code, 0);
    assert_eq!(env["data"]["removed"][0]["files"], 1);
    assert!(root.join("Library").exists());
    let (code, _) = zengine(&["-p", &p(&root), "project", "clean", "--library"]);
    assert_eq!(code, 0);
    assert!(!root.join("Library").exists());

    let (code, env) = zengine(&["-p", &p(&root), "project", "upgrade"]);
    assert_eq!(code, 0);
    assert_eq!(env["data"]["upgraded"], false);
}

#[test]
fn empty_template_and_missing_project() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("Empty");
    let (code, _) = zengine(&["project", "new", &p(&root), "--empty"]);
    assert_eq!(code, 0);
    assert!(!root.join("Assets/Scenes/Physics.scene").exists());
    assert_eq!(std::fs::read_dir(root.join("Assets/Scripts")).unwrap().count(), 0);

    let (code, env) = zengine(&["-p", &p(&tmp.path().join("nothing")), "project", "info"]);
    assert_eq!(code, 3);
    assert_eq!(env["errors"][0]["code"], "PROJECT_NOT_FOUND");
}
