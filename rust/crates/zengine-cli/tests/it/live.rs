//! `zengine` driving a running editor through its control server, on throwaway projects: `editor start --headless`,
//! live scene commands, undo, compile errors, `editor stop`; and the commands on the project's C# code (`scripts
//! compile/eval`, `cmd list/run`, `schema script`, `test list`) in a hidden batch editor and in a running one; a game
//! started with `zengine run --remote` (`player ...`, `--game`).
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

/// Whether the live tests can run here (else they print why and pass, or fail when `ZENGINE_STRICT_TESTS=1`).
fn skip_or_fail(msg: &str) -> bool {
    assert!(
        !std::env::var_os("ZENGINE_STRICT_TESTS").is_some_and(|v| v == "1"),
        "SKIP forbidden (ZENGINE_STRICT_TESTS=1): {msg}"
    );
    eprintln!("SKIP {msg}");
    false
}

fn available(test: &str) -> bool {
    if !editor_exe().is_file() {
        return skip_or_fail(&format!(
            "{test}: {} is not built (cargo build -p zengine-editor)",
            editor_exe().display()
        ));
    }
    let managed = std::env::var_os("ZENGINE_MANAGED_DIR").map(PathBuf::from);
    if !managed.is_some_and(|m| m.join("ZEngine.dll").is_file()) {
        return skip_or_fail(&format!(
            "{test}: ZENGINE_MANAGED_DIR does not hold ZEngine.dll (dotnet publish managed/ZEngine)"
        ));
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

#[test]
fn packaged_player_accepts_live_profiling_without_an_editable_project() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::write(root.join("game.pak"), []).unwrap();
    let (code, response) = zengine(root, &["player", "status"]);
    assert_eq!(code, 0, "{response}");
    assert_eq!(response["data"]["running"], false);
    for args in [["profile", "capture"], ["scene", "tree"]] {
        let (code, response) = zengine(root, &[args[0], args[1], "--game"]);
        assert_eq!(code, 8, "expected an unreachable player: {response}");
        let (_, response) = zengine(root, &args);
        assert_eq!(response["errors"][0]["code"], "PROJECT_NOT_FOUND", "{response}");
    }
}

#[test]
fn compile_multiplayer_sample_without_opening_an_editor() {
    if std::env::var_os("ZENGINE_MANAGED_DIR").is_none() {
        skip_or_fail("ZENGINE_MANAGED_DIR is required for multiplayer compilation");
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("Arena");
    let (code, response) = zengine(tmp.path(), &["project", "new", root.to_str().unwrap(), "--multiplayer"]);
    assert_eq!(code, 0, "{response}");
    assert_eq!(response["data"]["template"], "multiplayer");
    for (flag, included, excluded) in [("--server", "Server", "Client"), ("--client", "Client", "Server")] {
        let broken = root.join("Assets").join(excluded).join("Broken.cs");
        std::fs::write(&broken, "#error wrong side").unwrap();
        let (code, response) = zengine(&root, &["scripts", "compile", flag, "--strict"]);
        assert_eq!(code, 0, "{response}");
        let out = root.join(format!("Library/{included}ScriptAssemblies"));
        assert_eq!(response["data"]["role"], included.to_ascii_lowercase());
        assert!(out.join("Arena.Shared.dll").is_file());
        assert!(out.join(format!("Arena.{included}.dll")).is_file());
        assert!(!out.join(format!("Arena.{excluded}.dll")).exists());
        assert!(!root.join("Library/ScriptAssemblies").exists());
        std::fs::remove_file(broken).unwrap();
    }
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
    assert_eq!(env["data"]["customCommandsLoaded"], true, "the scripts compiled (there are none)");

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

// ------------------------------------------------------------------------------------------------ C# code

const SPINNER: &str = "using ZEngine;\n\npublic enum SpinAxis { X, Y, Z }\n\npublic class Spinner : MonoBehaviour\n{\n    \
    [Range(0f, 720f)] public float speed = 90f;\n    public SpinAxis axis = SpinAxis.Y;\n    public GameObject target;\n}\n";

const TOOLS: &str = "using System.Collections.Generic;\nusing ZEngine;\nusing ZEngineEditor;\n\npublic static class LevelTools\n{\n    \
    [CliCommand(\"level.spawn\", \"Creates spinning cubes\")]\n    \
    static List<string> Spawn([CliArg(\"How many\")] int count, float speed = 45f, float3 start = default)\n    {\n        \
    var names = new List<string>();\n        for (int i = 0; i < count; i++)\n        {\n            \
    var go = GameObject.CreatePrimitive(PrimitiveType.Cube);\n            go.name = \"Cube\" + i;\n            \
    go.transform.position = start + new float3(i * 2, 0, 0);\n            go.AddComponent<Spinner>().speed = speed;\n            \
    names.Add(go.name);\n        }\n        return names;\n    }\n\n    \
    [CliCommand(\"level.stats\")]\n    static int Stats() => Object.FindObjectsByType<Spinner>(FindObjectsSortMode.None).Length;\n}\n";

/// A project with a MonoBehaviour and editor code with `[CliCommand]` methods.
fn script_project(dir: &Path) -> PathBuf {
    let root = new_project(dir, true);
    let assets = root.join("Assets");
    std::fs::create_dir_all(assets.join("Scripts")).unwrap();
    std::fs::create_dir_all(assets.join("Editor")).unwrap();
    std::fs::write(assets.join("Scripts").join("Spinner.cs"), SPINNER).unwrap();
    std::fs::write(assets.join("Editor").join("LevelTools.cs"), TOOLS).unwrap();
    root
}

/// `count` unused-variable warnings, and with `error` a type error on the last line.
fn noisy(root: &Path, count: usize, error: bool) -> usize {
    let mut text = String::from("public class Noisy\n{\n    void M()\n    {\n");
    text.extend((0..count).map(|i| format!("        int unused{i};\n")));
    if error {
        text += "        int broken = \"text\";\n";
    }
    text += "    }\n}\n";
    std::fs::write(root.join("Assets").join("Scripts").join("Noisy.cs"), &text).unwrap();
    text.lines().count() - 2
}

#[test]
fn script_commands_in_a_hidden_editor() {
    if !available("script_commands_in_a_hidden_editor") {
        return;
    }
    let _one = EDITOR.lock().unwrap_or_else(|e| e.into_inner());
    let tmp = tempfile::tempdir().unwrap();
    let root = script_project(tmp.path());
    let _guard = Guard(root.clone());

    let (code, env) = zengine(&root, &["scripts", "compile"]);
    assert_eq!(code, 0, "{env}");
    assert_eq!(env["data"]["errors"], 0);

    // The error is listed even behind more warnings than the text output holds (100).
    let error_line = noisy(&root, 101, true);
    let (code, env) = zengine(&root, &["scripts", "compile"]);
    assert_eq!(code, 5, "{env}");
    assert_eq!(env["data"]["warnings"], 101, "{env}");
    let e = env["errors"].as_array().unwrap().iter().find(|e| e["id"] == "CS0029").unwrap_or_else(|| panic!("{env}"));
    assert_eq!(e["file"], "Assets/Scripts/Noisy.cs");
    assert_eq!(e["line"].as_u64(), Some(error_line as u64));
    // An assembly that depends on a failed one says so.
    assert!(env["data"]["diagnostics"].to_string().contains("ZENGINE0008"), "{env}");

    // Warnings of an assembly reused unchanged are still reported: --strict fails on the second run too.
    noisy(&root, 3, false);
    for _ in 0..2 {
        let (code, env) = zengine(&root, &["scripts", "compile", "--strict"]);
        assert_eq!(code, 5, "{env}");
        assert_eq!(env["data"]["warnings"], 3, "{env}");
    }
    let (code, env) = zengine(&root, &["scripts", "compile", "--platform", "windows"]);
    assert_eq!(code, 0, "{env}");
    assert!(root.join("Temp/ScriptCheck/WindowsStandalone64/Assembly-CSharp.dll").is_file());
    std::fs::remove_file(root.join("Assets/Scripts/Noisy.cs")).unwrap();

    // Snippets: values, the project's own types (the ones the editor loaded), compile and run errors.
    let (code, env) = zengine(&root, &["scripts", "eval", "1 + 2"]);
    assert_eq!(code, 0, "{env}");
    assert_eq!(env["data"]["result"], 3);
    let snippet = "var s = new GameObject(\"Probe\").AddComponent<Spinner>();\n\
                   Object.FindObjectsByType<Spinner>(FindObjectsSortMode.None).Length * 100 + (int)s.speed";
    let (code, env) = zengine(&root, &["scripts", "eval", snippet]);
    assert_eq!(code, 0, "{env}");
    assert_eq!(env["data"]["result"], 190);
    assert!(env["warnings"].to_string().contains("not saved"), "a batch editor does not save: {env}");
    let (code, env) = zengine(&root, &["scripts", "eval", "int a = 1;\nnoSuchName + a"]);
    assert_eq!(code, 5, "{env}");
    assert_eq!(env["errors"][1]["file"], "eval");
    assert_eq!(env["errors"][1]["line"], 2);
    let (code, env) = zengine(&root, &["scripts", "eval", "throw new System.InvalidOperationException(\"boom\")"]);
    assert_eq!(code, 1, "{env}");
    assert_eq!(env["errors"][0]["code"], "RUN_FAILED");
    assert_eq!(env["data"]["exception"]["type"], "System.InvalidOperationException");

    // [CliCommand] methods.
    let (code, env) = zengine(&root, &["cmd", "list"]);
    assert_eq!(code, 0, "{env}");
    let spawn =
        env["data"]["commands"].as_array().unwrap().iter().find(|c| c["name"] == "level.spawn").unwrap().clone();
    assert_eq!(spawn["args"][0]["name"], "count");
    assert_eq!(spawn["args"][0]["required"], true);
    assert_eq!(spawn["args"][0]["schema"]["type"], "integer");
    assert_eq!(spawn["args"][2]["schema"]["csharpType"], "float3");
    let (code, env) = zengine(&root, &["cmd", "run", "level.spawn", "--arg", "count=2", "--arg", "start=1,0,0"]);
    assert_eq!(code, 0, "{env}");
    assert_eq!(env["data"]["result"], serde_json::json!(["Cube0", "Cube1"]));
    let (code, env) = zengine(&root, &["cmd", "run", "level.spawn", "--arg", "count=two"]);
    assert_eq!(code, 2, "{env}");
    assert!(env["errors"][0]["message"].as_str().unwrap().contains("count"), "{env}");
    let (code, env) = zengine(&root, &["cmd", "run", "level.spawn"]);
    assert_eq!(code, 2, "{env}");
    let (code, env) = zengine(&root, &["cmd", "run", "level.nope"]);
    assert_eq!(code, 11, "{env}");

    // Tests of the editor code.
    let test = "using ZEngine.Testing;\npublic class SmokeTests\n{\n    [Test] public void Adds() { Assert.AreEqual(2, 1 + 1); }\n}\n";
    std::fs::write(root.join("Assets/Editor/SmokeTests.cs"), test).unwrap();
    let (code, env) = zengine(&root, &["test", "list", "--filter", "smoke"]);
    assert_eq!(code, 0, "{env}");
    assert_eq!(env["data"]["count"], 1, "{env}");
    assert_eq!(env["data"]["tests"][0]["fullName"], "SmokeTests.Adds");
    assert_eq!(env["data"]["tests"][0]["mode"], "edit");

    let (code, env) = zengine(&root, &["schema", "script", "Spinner"]);
    assert_eq!(code, 0, "{env}");
    let props = &env["data"]["schema"]["properties"];
    assert_eq!(props["speed"]["maximum"], 720.0);
    assert_eq!(props["axis"]["enum"], serde_json::json!(["X", "Y", "Z"]));
    assert_eq!(props["target"]["x-refType"], "GameObject");
    let (code, env) = zengine(&root, &["schema", "api", "--filter", "ZEngine.float3"]);
    assert_eq!(code, 0, "{env}");
    assert!(env["data"]["types"].as_array().unwrap().iter().any(|t| t["fullName"] == "ZEngine.float3"), "{env}");

    // Files: a script from a template, the IDE projects.
    let (code, env) = zengine(&root, &["scripts", "new", "EnemyAI"]);
    assert_eq!(code, 0, "{env}");
    assert_eq!(env["data"]["path"], "Assets/Scripts/EnemyAI.cs");
    assert_eq!(env["data"]["guid"].as_str().unwrap().len(), 32);
    let text = std::fs::read_to_string(root.join("Assets/Scripts/EnemyAI.cs")).unwrap();
    assert!(text.contains("public class EnemyAI : MonoBehaviour"), "{text}");
    let (code, env) = zengine(&root, &["scripts", "new", "EnemyAI"]);
    assert_eq!(code, 1, "{env}");
    assert_eq!(env["errors"][0]["code"], "ALREADY_EXISTS");
    let (code, env) = zengine(&root, &["scripts", "solution"]);
    assert_eq!(code, 0, "{env}");
    assert!(root.join("Assembly-CSharp-Editor.csproj").is_file(), "{env}");
}

#[test]
fn script_commands_in_a_running_editor() {
    if !available("script_commands_in_a_running_editor") {
        return;
    }
    let _one = EDITOR.lock().unwrap_or_else(|e| e.into_inner());
    let tmp = tempfile::tempdir().unwrap();
    let root = script_project(tmp.path());
    let _guard = Guard(root.clone());
    let (code, env) = zengine(&root, &["editor", "start", "--headless", "--wait", "--timeout", "300"]);
    assert_eq!(code, 0, "{env}");

    // An open editor runs them (no second editor on the project).
    let (code, env) = zengine(&root, &["cmd", "run", "level.spawn", "--arg", "count=3"]);
    assert_eq!(code, 0, "{env}");
    assert_eq!(env["data"]["live"], true);
    let (_, env) = zengine(&root, &["cmd", "run", "level.stats"]);
    assert_eq!(env["data"]["result"], 3, "{env}");
    let (code, env) = zengine(&root, &["editor", "undo"]);
    assert_eq!(code, 0, "{env}");
    assert_eq!(env["data"]["step"], "Agent: cmd.run");
    let (_, env) =
        zengine(&root, &["scripts", "eval", "Object.FindObjectsByType<Spinner>(FindObjectsSortMode.None).Length"]);
    assert_eq!(env["data"]["result"], 0, "undone: {env}");

    // A script that stops compiling: the compile answers with the error, the commands are not loaded.
    std::fs::write(root.join("Assets/Scripts/Broken.cs"), "public class Broken { int x = \"s\"; }\n").unwrap();
    let (code, env) = zengine(&root, &["scripts", "compile"]);
    assert_eq!(code, 5, "{env}");
    assert_eq!(env["errors"][1]["file"], "Assets/Scripts/Broken.cs", "{env}");
    let (_, env) = zengine(&root, &["editor", "status"]);
    assert_eq!(env["data"]["compileState"], "errors");
    assert_eq!(env["data"]["customCommandsLoaded"], false);
    let (code, env) = zengine(&root, &["cmd", "list"]);
    assert_eq!(code, 5, "{env}");
    std::fs::remove_file(root.join("Assets/Scripts/Broken.cs")).unwrap();
    let (code, env) = zengine(&root, &["scripts", "compile"]);
    assert_eq!(code, 0, "{env}");
    let (code, env) = zengine(&root, &["cmd", "list"]);
    assert_eq!(code, 0, "{env}");

    let (code, env) = zengine(&root, &["editor", "stop", "--force"]);
    assert_eq!(code, 0, "{env}");
}

// ------------------------------------------------------------------------------------------------ a running game

#[test]
fn multiplayer_group_owns_only_its_virtual_players() {
    if !available("multiplayer_group") {
        return;
    }
    if !editor_exe().with_file_name(format!("zengine-player{}", std::env::consts::EXE_SUFFIX)).is_file() {
        skip_or_fail("multiplayer_group: build zengine-player first");
        return;
    }
    let _one = EDITOR.lock().unwrap_or_else(|e| e.into_inner());
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("Arena");
    let (code, env) = zengine(tmp.path(), &["project", "new", root.to_str().unwrap(), "--multiplayer"]);
    assert_eq!(code, 0, "{env}");
    let _guard = Guard(root.clone());
    let run = |args: &[&str]| {
        let (code, env) = zengine(&root, args);
        assert_eq!(code, 0, "{args:?} {env}");
        env["data"].clone()
    };
    run(&["editor", "start", "--headless", "--wait", "--timeout", "300"]);
    struct Group<'a>(&'a Path);
    impl Drop for Group<'_> {
        fn drop(&mut self) {
            let _ = zengine(self.0, &["multiplayer", "stop"]);
        }
    }
    let guard = Group(&root);
    run(&["editor", "command", "window:Multiplayer Play Mode"]);
    assert_eq!(run(&["multiplayer", "status"])["running"], false);
    let data =
        run(&["multiplayer", "start", "--players", "2", "--headless", "--peer-hosted", "--wait", "--timeout", "300"]);
    let group = data["instances"].as_array().unwrap();
    assert_eq!(group.len(), 3);
    assert_eq!(group[0]["role"], "coordinator");
    assert_ne!(group[1]["session"], group[2]["session"]);
    assert!(data["port"].as_u64().unwrap() > 0);
    assert!(group.iter().all(|i| i["running"] == true));
    assert_ne!(zengine(&root, &["multiplayer", "start"]).0, 0);
    // The player that connected first is the host, irrespective of process launch order.
    let log = |i: usize| std::fs::read_to_string(group[i]["log"].as_str().unwrap()).unwrap_or_default();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(90);
    let host = loop {
        let both = [log(1), log(2)];
        if both.iter().all(|l| l.contains("Arena local peer=") && l.contains("Arena remote peer="))
            && let Some(i) = both.iter().position(|l| l.contains("Arena host peer="))
        {
            break i + 1;
        }
        assert!(std::time::Instant::now() < deadline, "No shared world: {both:?}");
        std::thread::sleep(std::time::Duration::from_millis(100));
    };
    let survivor = 3 - host;
    let data = run(&["multiplayer", "stop", "--index", &host.to_string()]);
    assert_eq!(data["instances"][host]["running"], false);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(90);
    loop {
        let text = log(survivor);
        if text.contains("Arena restored peer=")
            && text.contains("Arena host peer=")
            && text.matches("Arena local peer=").count() >= 2
        {
            break;
        }
        assert!(std::time::Instant::now() < deadline, "No host migration: {text}");
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    for i in [0, survivor] {
        let status = run(&["--session", group[i]["session"].as_str().unwrap(), "player", "status"]);
        assert_eq!(status["pid"], group[i]["pid"]);
    }
    assert_eq!(run(&["multiplayer", "stop"])["running"], false);
    drop(guard);
    run(&["editor", "stop"]);
}

#[test]
fn game_control_server() {
    if !available("game_control_server") {
        return;
    }
    let player = editor_exe().with_file_name(format!("zengine-player{}", std::env::consts::EXE_SUFFIX));
    if !player.is_file() {
        skip_or_fail(&format!(
            "game_control_server: {} is not built (cargo build -p zengine-player)",
            player.display()
        ));
        return;
    }
    let _one = EDITOR.lock().unwrap_or_else(|e| e.into_inner());
    let tmp = tempfile::tempdir().unwrap();
    let root = new_project(tmp.path(), true);
    let discovery = root.join("Temp").join("ZEngineRemote.player.json");
    let _guard = GameGuard(discovery.clone());

    let (code, env) = zengine(&root, &["player", "status"]);
    assert_eq!(code, 0, "{env}");
    assert_eq!(env["data"]["running"], false);
    let (code, env) = zengine(&root, &["scene", "tree", "--game"]);
    assert_eq!(code, 8, "{env}");

    let (code, env) = zengine(&root, &["run", "--remote", "--headless", "--no-compile"]);
    assert_eq!(code, 0, "{env}");
    assert_eq!(env["data"]["kind"], "player");
    assert_eq!(env["data"]["ready"], true);
    assert!(discovery.is_file());
    assert!(!root.join("Temp").join("ZEngineRemote.json").exists(), "the editor's file is not the game's");

    let (code, env) = zengine(&root, &["scene", "tree", "--game"]);
    assert_eq!(code, 0, "{env}");
    assert_eq!(env["data"]["game"], true);
    let (code, env) =
        zengine(&root, &["scene", "component", "set", "Main Camera", "Camera", "fieldOfView", "42", "--game"]);
    assert_eq!(code, 0, "{env}");
    let (_, env) = zengine(&root, &["scene", "get", "Main Camera", "--component", "Camera", "--game"]);
    assert_eq!(env["data"]["component"]["props"]["fieldOfView"], 42.0, "{env}");
    assert_eq!(camera_fov(&root, false), 60.0, "the scene file is untouched");
    let (code, env) = zengine(&root, &["scene", "list", "--game"]);
    assert_eq!(code, 2, "{env}");

    let (code, env) = zengine(&root, &["player", "step", "3"]);
    assert_eq!(code, 0, "{env}");
    assert_eq!(env["data"]["steps"], 3);
    let (_, st) = zengine(&root, &["player", "status"]);
    assert_eq!(st["data"]["playMode"], "paused");
    let shot = tmp.path().join("game.png");
    let (code, env) = zengine(&root, &["player", "screenshot", shot.to_str().unwrap()]);
    assert_eq!(code, 0, "{env}");
    assert!(shot.is_file());
    let (code, env) = zengine(&root, &["player", "logs", "--limit", "5"]);
    assert_eq!(code, 0, "{env}");
    assert_eq!(env["data"]["source"], "game");

    let (code, env) = zengine(&root, &["player", "stop"]);
    assert_eq!(code, 0, "{env}");
    assert!(!discovery.exists(), "the game's discovery file is removed");
}

/// Kills a game left running by a failed test.
struct GameGuard(PathBuf);

impl Drop for GameGuard {
    fn drop(&mut self) {
        let Ok(text) = std::fs::read_to_string(&self.0) else { return };
        let pid = serde_json::from_str::<Json>(&text).ok().and_then(|d| d["pid"].as_u64()).unwrap_or(0);
        if pid != 0 {
            if cfg!(windows) {
                let _ = Command::new("taskkill").args(["/PID", &pid.to_string(), "/F"]).output();
            } else {
                let _ = Command::new("kill").args(["-9", &pid.to_string()]).output();
            }
        }
    }
}

#[test]
fn live_model_sheet_previews_cloth_at_clip_time_without_changing_scene() {
    if !available("live_model_sheet") {
        return;
    }
    let _one = EDITOR.lock().unwrap_or_else(|e| e.into_inner());
    let tmp = tempfile::tempdir().unwrap();
    let root = new_project(tmp.path(), true);
    let _guard = Guard(root.clone());
    let model = "Assets/Turn.zmodel";
    let recipe = concat!(env!("CARGO_MANIFEST_DIR"), "/../../../docs/modeling/dynamics.json");
    let (code, env) = zengine(&root, &["model", "build", recipe, model]);
    assert_eq!(code, 0, "{env}");
    let (code, env) = zengine(&root, &["editor", "start", "--headless", "--wait", "--timeout", "300"]);
    assert_eq!(code, 0, "{env}");
    let preview = |simulate: bool| {
        let path = tmp.path().join(format!("sheet-{simulate}.png"));
        let opts = serde_json::json!({"mode":"pbr","clip":"Walk","time":0.5,"simulate":simulate});
        let (code, env) = zengine(
            &root,
            &[
                "model",
                "sheet",
                model,
                path.to_str().unwrap(),
                "--tile-size",
                "192",
                "--view",
                "back",
                "--opts",
                &opts.to_string(),
            ],
        );
        assert_eq!(code, 0, "{env}");
        let d = &env["data"];
        assert_eq!(d["views"], serde_json::json!(["back"]));
        assert_eq!((d["width"].as_u64(), d["height"].as_u64()), (Some(192), Some(192)));
        assert_eq!(d["time"], 0.5);
        assert_eq!(d["clip"], "Walk");
        let bytes = std::fs::read(path).unwrap();
        assert_eq!(&bytes[..8], b"\x89PNG\r\n\x1a\n");
        bytes
    };
    assert!(preview(false) != preview(true), "cloth should move");
    let (code, env) = zengine(&root, &["editor", "status"]);
    assert_eq!(code, 0, "{env}");
    assert_eq!(env["data"]["dirty"], false);
    assert_eq!(env["data"]["undo"]["canUndo"], false);
    let (code, env) = zengine(&root, &["editor", "stop"]);
    assert_eq!(code, 0, "{env}");
}

#[test]
fn generated_brush_matches_cli_and_keeps_csharp_edits_in_history() {
    if !available("generated_brush_matches_cli_and_keeps_csharp_edits_in_history") {
        return;
    }
    let _one = EDITOR.lock().unwrap_or_else(|e| e.into_inner());
    let tmp = tempfile::tempdir().unwrap();
    let root = new_project(tmp.path(), true);
    let _guard = Guard(root.clone());
    let run = |args: &[&str]| {
        let (code, env) = zengine(&root, args);
        assert_eq!(code, 0, "{env}");
        env["data"].clone()
    };
    let snippet = r#"
var mask = new byte[][] {
 new byte[]{0,0,50,60,60,60,50,0,0},
 new byte[]{0,230,255,255,255,255,255,230,0},
 new byte[]{0,0,50,60,60,60,50,0,0}};
var file = "Assets/Brushes/Custom.zbrush.json";
using var brush = ZEngine.Modeling.ModelTools.CreateBrush(file, "Thread", mask,
 new { mode = "repeat", step_mm = 8f, orientation = "tangent", seed = 814, aspect = 0.4f },
 new { albedo = new[]{224, 142, 64}, height = 0.77f, roughness = 0.54f },new[]{"seam"});
using var session=ZEngine.Modeling.ModelSession.Create("Strap",new {kind="plane",width=0.1f,depth=0.04f,segs_x=16,segs_z=4});
session.Step(new { op="pbr_paint",part="Body", brush=file, size=256, radius=0.0044f,
 points = new float[][]{new float[]{-0.04f,0f,0f},new float[]{0.04f,0f,0f}} });
session.Save("Assets/CSharpStrap.zmodel");
session.ExportGlb("Assets/CSharpStrap.glb");
using var check = session.Check(new {closed=false});
check.RootElement.GetProperty("data").GetProperty("passed").GetBoolean()
"#;
    assert_eq!(run(&["scripts", "eval", snippet])["result"], true);
    let recipe = r#"{"name":"Strap","steps":[{"op":"new_part","name":"Body","primitive":{"kind":"plane","width":0.1,"depth":0.04,"segs_x":16,"segs_z":4}},{"op":"pbr_paint","part":"Body","brush":"Assets/Brushes/Custom.zbrush.json","size":256,"radius":0.0044,"points":[[-0.04,0,0],[0.04,0,0]]}]}"#;
    assert_eq!(run(&["model", "validate-recipe", recipe])["passed"], true);
    let file = "Assets/Recipe.zmodel";
    run(&["model", "build", recipe, file, "--history", "--export-glb", "Assets/Recipe.glb"]);
    let original = std::fs::read(root.join("Assets/CSharpStrap.glb")).unwrap();
    assert!(std::fs::read(root.join("Assets/Recipe.glb")).unwrap() == original);
    let catalog = run(&["model", "brush", "list", "--opts", r#"{"tag":"seam"}"#]);
    assert_eq!(catalog["brushes"][0]["source"], "Assets/Brushes/Custom.zbrush.json");
    let edit = r#"
using var session=ZEngine.Modeling.ModelSession.Open("Assets/Recipe.zmodel");
session.Step(new { op="pbr_paint",part="Body", brush="Assets/Brushes/Custom.zbrush.json", size=256,
    radius=0.0044f, points=new float[][]{new float[]{-0.04f,0f,0.01f},new float[]{0.04f,0f,0.01f}} });
session.Save("Assets/Recipe.zmodel");
using var history=ZEngine.Modeling.ModelTools.History("Assets/Recipe.zmodel");
history.RootElement.GetProperty("data").GetProperty("head").GetInt32()
"#;
    assert_eq!(run(&["scripts", "eval", edit])["result"], 3);
    std::fs::remove_file(root.join("Assets/Brushes/Custom.zbrush.json")).unwrap();
    assert_eq!(run(&["model", "history", file, "undo"])["head"], 2);
    run(&["model", "export", file, "Assets/After.glb"]);
    assert!(std::fs::read(root.join("Assets/After.glb")).unwrap() == original);
    assert_eq!(run(&["model", "history", file, "redo"])["head"], 3);
    run(&["model", "export", file, "Assets/After.glb"]);
    assert!(std::fs::read(root.join("Assets/After.glb")).unwrap() != original);
}

#[test]
fn oversized_csharp_model_responses_do_not_repeat_edits() {
    if !available("oversized_csharp_model_responses_do_not_repeat_edits") {
        return;
    }
    let _one = EDITOR.lock().unwrap_or_else(|e| e.into_inner());
    let tmp = tempfile::tempdir().unwrap();
    let root = new_project(tmp.path(), true);
    let _guard = Guard(root.clone());
    let demo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../docs/modeling");
    std::fs::create_dir(root.join("References")).unwrap();
    for file in ["front.png", "side.png", "occluded.png"] {
        std::fs::copy(demo.join("references").join(file), root.join("References").join(file)).unwrap();
    }
    let run = |args: &[&str]| {
        let (code, env) = zengine(&root, args);
        assert_eq!(code, 0, "{env}");
        env["data"].clone()
    };
    let model = "Assets/Fit.zmodel";
    run(&["model", "build", demo.join("reference-target.json").to_str().unwrap(), model, "--history"]);
    let head = run(&["model", "history", model])["head"].as_u64().unwrap();
    let mut opts: Json = serde_json::from_slice(&std::fs::read(demo.join("reference-fit.json")).unwrap()).unwrap();
    // A second execution would make a second revision and different geometry.
    opts["iterations"] = serde_json::json!(1);
    opts["targets"][0]["views"][0]["view"]["label"] = serde_json::json!("Проверка");
    let script=r#"
var path="Assets/Fit.zmodel";
using var options=System.Text.Json.JsonDocument.Parse(OPTS);
using var edit=ZEngine.Modeling.ModelTools.Fit(path,options.RootElement,apply:true,includeStep:true);
var result=edit.RootElement.GetProperty("data");
using var schema=ZEngine.Modeling.ModelTools.RecipeSchema();
using var detail=ZEngine.Modeling.ModelTools.Inspect(path,"Body",new {limit=128});
result.GetProperty("step").GetProperty("parts")[0].GetProperty("positions").GetArrayLength()>100
 && result.GetProperty("targets")[0].GetProperty("before")[0].GetProperty("view").GetProperty("label").GetString()=="ПРОВЕРКА"
 && schema.RootElement.GetProperty("data").TryGetProperty("$defs",out var _defs)
 && detail.RootElement.GetProperty("data").GetProperty("faces").GetArrayLength()==128
"#.replace("OPTS",&serde_json::to_string(&opts.to_string()).unwrap());
    assert_eq!(run(&["scripts", "eval", &script])["result"], true);
    assert_eq!(run(&["model", "history", model])["head"], head + 1);
    run(&["model", "history", model, "undo"]);
    assert_eq!(run(&["model", "history", model])["head"], head);
}
