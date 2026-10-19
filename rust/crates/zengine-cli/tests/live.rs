//! `zengine` driving a running editor through its control server, on throwaway projects: `editor start --headless`,
//! live scene commands, undo, compile errors, `editor stop`.
//!
//! Needs `zengine-editor` built next to `zengine` (`cargo build -p zengine-editor`) and the managed runtime in
//! `ZENGINE_MANAGED_DIR` (`dotnet publish managed/ZEngine/ZEngine.csproj ...`); without them the tests print SKIP.
//! The editors run one at a time and are killed if a test fails.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;

use serde_json::Value as Json;

/// One headless editor at a time.
static EDITOR: Mutex<()> = Mutex::new(());

fn editor_exe() -> PathBuf {
    let cli = PathBuf::from(env!("CARGO_BIN_EXE_zengine"));
    cli.with_file_name(format!("zengine-editor{}", std::env::consts::EXE_SUFFIX))
}

/// Whether the live tests can run here (else they print why and pass).
fn available(test: &str) -> bool {
    if !editor_exe().is_file() {
        eprintln!("SKIP {test}: {} is not built (cargo build -p zengine-editor)", editor_exe().display());
        return false;
    }
    let managed = std::env::var_os("ZENGINE_MANAGED_DIR").map(PathBuf::from);
    if !managed.is_some_and(|m| m.join("ZEngine.dll").is_file()) {
        eprintln!("SKIP {test}: ZENGINE_MANAGED_DIR does not hold ZEngine.dll (dotnet publish managed/ZEngine)");
        return false;
    }
    true
}

/// Runs `zengine --json <args>` on the project: (exit code, envelope).
fn zengine(root: &Path, args: &[&str]) -> (i32, Json) {
    let out = Command::new(env!("CARGO_BIN_EXE_zengine"))
        .arg("--json")
        .arg("-p")
        .arg(root)
        .args(args)
        .env("ZENGINE_EDITOR", editor_exe())
        .env_remove("ZENGINE_PROJECT")
        .env_remove("ZENGINE_FORMAT")
        .output()
        .expect("run zengine");
    let text = String::from_utf8_lossy(&out.stdout);
    let env: Json = serde_json::from_str(&text).unwrap_or_else(|e| panic!("not an envelope ({e}): {text}"));
    (out.status.code().unwrap_or(-1), env)
}

fn new_project(dir: &Path, empty: bool) -> PathBuf {
    let root = dir.join("Game");
    let mut args = vec!["project", "new", root.to_str().unwrap()];
    if empty {
        args.push("--empty");
    }
    let (code, env) = zengine(dir, &args);
    assert_eq!(code, 0, "{env}");
    root
}

/// Kills the project's editor if a test ends without stopping it, and shows its log.
struct Guard(PathBuf);

impl Drop for Guard {
    fn drop(&mut self) {
        let Ok(text) = std::fs::read_to_string(self.0.join("Temp").join("ZEngineRemote.json")) else { return };
        let pid = serde_json::from_str::<Json>(&text).ok().and_then(|d| d["pid"].as_u64()).unwrap_or(0);
        if pid != 0 {
            if cfg!(windows) {
                let _ = Command::new("taskkill").args(["/PID", &pid.to_string(), "/F"]).output();
            } else {
                let _ = Command::new("kill").args(["-9", &pid.to_string()]).output();
            }
            let log = std::fs::read_to_string(self.0.join("Logs").join("editor.log")).unwrap_or_default();
            let tail: Vec<&str> = log.lines().rev().take(40).collect();
            eprintln!("editor log (end):\n{}", tail.into_iter().rev().collect::<Vec<_>>().join("\n"));
        }
    }
}

fn camera_fov(root: &Path, live: bool) -> f64 {
    let mut args = vec!["scene", "get", "Main Camera", "--component", "Camera"];
    if live {
        args.push("--live");
    }
    let (code, env) = zengine(root, &args);
    assert_eq!(code, 0, "{env}");
    env["data"]["component"]["props"]["fieldOfView"].as_f64().unwrap_or_else(|| panic!("no fieldOfView: {env}"))
}

#[test]
fn live_editor_session() {
    if !available("live_editor_session") {
        return;
    }
    let _one = EDITOR.lock().unwrap_or_else(|e| e.into_inner());
    let tmp = tempfile::tempdir().unwrap();
    let root = new_project(tmp.path(), true);
    let _guard = Guard(root.clone());

    let (code, env) = zengine(&root, &["editor", "status"]);
    assert_eq!(code, 0, "{env}");
    assert_eq!(env["data"]["running"], false);
    let (code, env) = zengine(&root, &["scene", "tree", "--live"]);
    assert_eq!(code, 8, "{env}");
    assert_eq!(env["errors"][0]["code"], "UNREACHABLE");

    let (code, env) = zengine(&root, &["editor", "start", "--headless", "--wait", "--timeout", "300"]);
    assert_eq!(code, 0, "{env}");
    assert_eq!(env["data"]["ready"], true);
    assert_eq!(env["data"]["compileState"], "ok");
    assert_eq!(env["data"]["alreadyRunning"], false);
    let discovery = root.join("Temp").join("ZEngineRemote.json");
    let d: Json = serde_json::from_str(&std::fs::read_to_string(&discovery).unwrap()).unwrap();
    assert_eq!(d["kind"], "editor");
    assert_eq!(d["pid"], env["data"]["pid"]);
    assert_eq!(d["token"].as_str().unwrap().len(), 64);

    let (code, env) = zengine(&root, &["editor", "start", "--headless"]);
    assert_eq!(code, 0, "{env}");
    assert_eq!(env["data"]["alreadyRunning"], true);
    let (code, env) = zengine(&root, &["editor", "status"]);
    assert_eq!(code, 0, "{env}");
    assert_eq!(env["data"]["running"], true);
    assert_eq!(env["data"]["openScene"], "Assets/Scenes/Main.scene");
    assert_eq!(env["data"]["blockedByDialog"], false);
    assert_eq!(env["data"]["customCommandsLoaded"], false);

    // The hierarchy through the editor.
    let (code, env) = zengine(&root, &["scene", "tree", "--live"]);
    assert_eq!(code, 0, "{env}");
    assert_eq!(env["data"]["live"], true);
    let names: Vec<&str> =
        env["data"]["objects"].as_array().unwrap().iter().map(|o| o["name"].as_str().unwrap()).collect();
    assert!(names.contains(&"Main Camera"), "{names:?}");

    // A write while the editor has the project open goes through it: one undo step, the file untouched.
    assert_eq!(camera_fov(&root, false), 60.0);
    let (code, env) = zengine(&root, &["scene", "component", "set", "Main Camera", "Camera", "fieldOfView", "42"]);
    assert_eq!(code, 0, "{env}");
    assert_eq!(env["data"]["live"], true);
    assert_eq!(env["data"]["saved"], false);
    assert!(env["warnings"].to_string().contains("open in the editor"), "{env}");
    assert_eq!(camera_fov(&root, true), 42.0);
    assert_eq!(camera_fov(&root, false), 60.0, "the scene file is not saved yet");
    let (_, env) = zengine(&root, &["editor", "status"]);
    assert_eq!(env["data"]["dirty"], true);
    assert_eq!(env["data"]["undo"]["label"], "Agent: component.set");

    let (code, env) = zengine(&root, &["editor", "undo"]);
    assert_eq!(code, 0, "{env}");
    assert_eq!(env["data"]["step"], "Agent: component.set");
    assert_eq!(camera_fov(&root, true), 60.0);
    let (code, env) = zengine(&root, &["editor", "redo"]);
    assert_eq!(code, 0, "{env}");
    assert_eq!(camera_fov(&root, true), 42.0);

    // A dry run changes nothing; a failing change leaves the scene as it was.
    let (code, env) = zengine(&root, &["scene", "rename", "Main Camera", "Eye", "--dry-run", "--live"]);
    assert_eq!(code, 0, "{env}");
    let (code, env) = zengine(&root, &["scene", "component", "set", "Main Camera", "Camera", "noSuchProp", "1"]);
    assert_eq!(code, 11, "{env}");
    let (_, env) = zengine(&root, &["scene", "find", "--name", "Eye", "--live"]);
    assert_eq!(env["data"]["objects"].as_array().unwrap().len(), 0, "{env}");

    // Create through the editor, select it, read the log and the settings.
    let (code, env) = zengine(&root, &["scene", "create", "Probe", "--primitive", "cube", "--pos", "1,2,3"]);
    assert_eq!(code, 0, "{env}");
    let probe = env["data"]["id"].as_u64().unwrap();
    let (code, env) = zengine(&root, &["editor", "select", "Probe"]);
    assert_eq!(code, 0, "{env}");
    assert_eq!(env["data"]["selection"][0].as_u64(), Some(probe));
    let (code, env) = zengine(&root, &["editor", "logs", "--limit", "5"]);
    assert_eq!(code, 0, "{env}");
    assert_eq!(env["data"]["source"], "editor");
    assert!(env["data"]["last"].as_u64().unwrap() > 0);
    let (code, env) = zengine(&root, &["project", "settings", "set", "productName", "Live Game"]);
    assert_eq!(code, 0, "{env}");
    assert_eq!(env["data"]["live"], true);
    let (code, env) = zengine(&root, &["editor", "command", "no-such-command"]);
    assert_eq!(code, 11, "{env}");
    let (code, env) = zengine(&root, &["play", "status"]);
    assert_eq!(code, 0, "{env}");
    assert_eq!(env["data"]["playMode"], "edit");

    // Unsaved changes: stop refuses, then saves.
    let (code, env) = zengine(&root, &["editor", "stop"]);
    assert_eq!(code, 1, "{env}");
    assert_eq!(env["errors"][0]["code"], "UNSAVED_CHANGES");
    let (code, env) = zengine(&root, &["editor", "stop", "--save"]);
    assert_eq!(code, 0, "{env}");
    assert_eq!(env["data"]["stopped"], true);
    assert_eq!(env["data"]["saved"], true);
    assert!(!discovery.exists(), "the discovery file is removed");
    assert!(!root.join("Temp").join("EditorLock").exists(), "the project lock is released");
    assert_eq!(camera_fov(&root, false), 42.0, "saved by editor stop --save");
    let (code, env) = zengine(&root, &["scene", "find", "--name", "Probe"]);
    assert_eq!(code, 0, "{env}");
    assert_eq!(env["data"]["objects"].as_array().unwrap().len(), 1);
    let (_, env) = zengine(&root, &["project", "settings", "get", "productName"]);
    assert_eq!(env["data"]["value"], "Live Game");

    let (code, env) = zengine(&root, &["editor", "status"]);
    assert_eq!(code, 0, "{env}");
    assert_eq!(env["data"]["running"], false);
    // Without an editor, logs come from Logs/editor.log.
    let (code, env) = zengine(&root, &["editor", "logs"]);
    assert_eq!(code, 0, "{env}");
    assert_eq!(env["data"]["source"], "file");
}

#[test]
fn broken_script_keeps_the_server_answering() {
    if !available("broken_script_keeps_the_server_answering") {
        return;
    }
    let _one = EDITOR.lock().unwrap_or_else(|e| e.into_inner());
    let tmp = tempfile::tempdir().unwrap();
    let root = new_project(tmp.path(), true);
    let _guard = Guard(root.clone());
    let scripts = root.join("Assets").join("Scripts");
    std::fs::create_dir_all(&scripts).unwrap();
    std::fs::write(
        scripts.join("Broken.cs"),
        "using ZEngine;\npublic class Broken : MonoBehaviour {\n    void Update() { int x = ; }\n}\n",
    )
    .unwrap();

    let (code, env) = zengine(&root, &["editor", "start", "--headless", "--wait", "--timeout", "300"]);
    assert_eq!(code, 0, "{env}");
    let (code, env) = zengine(&root, &["editor", "status"]);
    assert_eq!(code, 0, "{env}");
    assert_eq!(env["data"]["compileState"], "errors", "{env}");
    let diags = env["data"]["diagnostics"].as_array().unwrap();
    assert!(diags.iter().any(|d| d["file"].as_str().unwrap_or("").ends_with("Broken.cs")), "{env}");

    // The server lives in the Rust core: scene commands still work.
    let (code, env) = zengine(&root, &["scene", "tree", "--live"]);
    assert_eq!(code, 0, "{env}");
    assert!(env["data"]["count"].as_u64().unwrap() > 0);
    let (code, env) = zengine(&root, &["play", "start"]);
    assert_eq!(code, 5, "{env}");
    assert_eq!(env["errors"][0]["code"], "COMPILE_ERRORS");

    let (code, env) = zengine(&root, &["editor", "stop", "--force"]);
    assert_eq!(code, 0, "{env}");
    assert!(!root.join("Temp").join("ZEngineRemote.json").exists());
}
