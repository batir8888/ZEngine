//! The `zengine` binary on throwaway projects: envelope, exit codes, offline project, scene, prefab, asset, schema,
//! package and shader commands.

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
    assert_eq!(env["data"]["cli"], env!("CARGO_PKG_VERSION"));
    assert_eq!(env["data"]["build"], zengine_build::id());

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
    for c in cmds {
        let name = c["name"].as_str().unwrap();
        let group = name.split(' ').next().unwrap();
        // Live commands (scene save) act on the running editor: nothing to dry-run.
        if c["writes"] == true
            && c["mode"] != "live"
            && ["scene", "prefab", "asset", "package", "shader"].contains(&group)
        {
            let dry = c["args"].as_array().unwrap().iter().any(|a| a["long"] == "--dry-run");
            assert!(dry, "`{name}` writes but has no --dry-run");
        }
    }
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

    // Keys the file leaves out read as defaults, and nested paths into them can be set.
    let (code, env) = zengine(&["-p", &p(&root), "project", "settings", "get", "buildScenes"]);
    assert_eq!(code, 0, "{env}");
    assert_eq!(env["data"]["value"], serde_json::json!([]));
    let (code, env) = zengine(&["-p", &p(&root), "project", "settings", "get", "activeQualityLevel"]);
    assert_eq!(code, 0, "{env}");
    assert_eq!(env["data"]["value"], 0);
    let (code, env) = zengine(&["-p", &p(&root), "project", "settings", "get", "renderPipeline"]);
    assert_eq!(code, 0, "{env}");
    assert_eq!(env["data"]["value"], "Assets/Settings/DefaultPipeline.rpipeline");
    let (code, env) =
        zengine(&["-p", &p(&root), "project", "settings", "set", "buildScenes.0", "Assets/Scenes/Main.scene"]);
    assert_eq!(code, 10, "a bare path is not a build scene the engine reads: {env}");
    let scene = r#"{"path":"Assets/Scenes/Main.scene","enabled":true}"#;
    let (code, env) = zengine(&["-p", &p(&root), "project", "settings", "set", "buildScenes.0", scene]);
    assert_eq!(code, 0, "{env}");
    let (_, env) = zengine(&["-p", &p(&root), "project", "settings", "get", "buildScenes.0.path"]);
    assert_eq!(env["data"]["value"], "Assets/Scenes/Main.scene");

    // Build profiles: empty at creation, configurable via settings, listed by `build profiles`.
    let (code, env) = zengine(&["-p", &p(&root), "build", "profiles"]);
    assert_eq!(code, 0, "{env}");
    assert_eq!(env["data"]["profiles"], serde_json::json!([]));
    let bad_profile = r#"{"target":"windows"}"#;
    let (code, env) = zengine(&["-p", &p(&root), "project", "settings", "set", "buildProfiles.0", bad_profile]);
    assert_eq!(code, 10, "a profile without name is rejected: {env}");
    let profile = r#"{"name":"Release Win","target":"windows","scriptingBackend":"coreclr","developmentBuild":false,"serverBuild":false,"webMultithreading":false,"scriptingDefines":"","output":"","overrideScenes":false,"scenes":[]}"#;
    let (code, env) = zengine(&["-p", &p(&root), "project", "settings", "set", "buildProfiles.0", profile]);
    assert_eq!(code, 0, "{env}");
    let (code, env) =
        zengine(&["-p", &p(&root), "project", "settings", "set", "buildProfiles.0.developmentBuild", "true"]);
    assert_eq!(code, 0, "{env}");
    let (code, env) = zengine(&["-p", &p(&root), "project", "settings", "set", "activeBuildProfile", "Release Win"]);
    assert_eq!(code, 0, "{env}");
    let (code, env) = zengine(&["-p", &p(&root), "build", "profiles"]);
    assert_eq!(code, 0, "{env}");
    assert_eq!(env["data"]["active"], "Release Win");
    assert_eq!(env["data"]["profiles"][0]["name"], "Release Win");
    assert_eq!(env["data"]["profiles"][0]["developmentBuild"], true);
    let (code, env) = zengine(&["-p", &p(&root), "build", "--profile", "NoSuchProfile"]);
    assert_eq!(code, 11, "{env}");
    assert_eq!(env["errors"][0]["code"], "NOT_FOUND");

    // Numeric segments name string keys in objects ("layers": {"0": "Default", ...}).
    let (code, env) = zengine(&["-p", &p(&root), "project", "settings", "get", "layers.0"]);
    assert_eq!(code, 0, "{env}");
    assert_eq!(env["data"]["value"], "Default");
    let (code, env) = zengine(&["-p", &p(&root), "project", "settings", "set", "layers.8", "Enemies"]);
    assert_eq!(code, 0, "{env}");
    let (_, env) = zengine(&["-p", &p(&root), "project", "settings", "get", "layers.8"]);
    assert_eq!(env["data"]["value"], "Enemies");
    let (code, env) = zengine(&["-p", &p(&root), "project", "settings", "set", "layers.40", "Nope"]);
    assert_eq!(code, 10, "layer 40 is out of range: {env}");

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

// ------------------------------------------------------------------------------------------------ phase 2: offline data

/// A fresh demo project in a temp folder (never one of the samples).
fn new_project(tmp: &Path) -> std::path::PathBuf {
    let root = tmp.join("Game");
    let (code, env) = zengine(&["project", "new", &p(&root)]);
    assert_eq!(code, 0, "{env}");
    root
}

/// Every file of the project with its content.
fn snapshot(dir: &Path) -> Vec<(String, Vec<u8>)> {
    fn go(d: &Path, out: &mut Vec<(String, Vec<u8>)>) {
        let mut entries: Vec<_> = std::fs::read_dir(d).unwrap().flatten().map(|e| e.path()).collect();
        entries.sort();
        for e in entries {
            if e.is_dir() {
                out.push((e.display().to_string(), Vec::new()));
                go(&e, out);
            } else {
                out.push((e.display().to_string(), std::fs::read(&e).unwrap()));
            }
        }
    }
    let mut v = Vec::new();
    go(dir, &mut v);
    v
}

#[test]
fn scene_round_trip() {
    let tmp = tempfile::tempdir().unwrap();
    let root = new_project(tmp.path());
    let r = p(&root);

    let (code, env) = zengine(&["-p", &r, "scene", "create", "Probe", "--pos", "1,2,-3"]);
    assert_eq!(code, 0, "{env}");
    let id = env["data"]["id"].as_u64().unwrap();
    assert_eq!(env["data"]["path"], "Probe");
    let (code, env) = zengine(&["-p", &r, "scene", "component", "add", "Probe", "Light"]);
    assert_eq!(code, 0, "{env}");
    let (code, env) = zengine(&["-p", &r, "scene", "component", "set", "Probe", "Light", "intensity", "2.5"]);
    assert_eq!(code, 0, "{env}");
    assert_eq!(env["data"]["changes"][0]["value"], 2.5);
    let (code, env) = zengine(&[
        "-p",
        &r,
        "scene",
        "component",
        "set",
        &id.to_string(),
        "Light",
        "--props",
        r#"{"type":"Point","color":[1,0,0]}"#,
    ]);
    assert_eq!(code, 0, "{env}");

    let (code, tree) = zengine(&["-p", &r, "scene", "tree", "--components"]);
    assert_eq!(code, 0, "{tree}");
    let node = tree["data"]["objects"].as_array().unwrap().iter().find(|o| o["name"] == "Probe").unwrap().clone();
    assert_eq!(node["id"].as_u64(), Some(id));
    let light = node["components"].as_array().unwrap().iter().find(|c| c["type"] == "Light").unwrap();
    assert_eq!(light["props"]["intensity"], 2.5);
    assert_eq!(light["props"]["type"], "Point");

    // The file reloads through the engine's serializer with the same objects and values.
    zengine_scene::components::register_builtin_components();
    let text = std::fs::read_to_string(root.join("Assets/Scenes/Main.scene")).unwrap();
    let doc: Json = serde_json::from_str(&text).unwrap();
    let mut scene = zengine_scene::Scene::new();
    assert!(zengine_scene::SceneSerializer::load(&mut scene, &doc));
    let go = id as zengine_scene::ObjectId;
    assert_eq!(scene.get(go).unwrap().name, "Probe");
    let pos = scene.transform(go).local_position;
    assert_eq!((pos.x, pos.y, pos.z), (1.0, 2.0, -3.0));
    let cid = scene.find_component_by_name(go, "Light").unwrap();
    let props = zengine_scene::serializer::describe_to_json(&scene.component(cid).unwrap().data);
    assert_eq!(Json::Object(props), light["props"]);
    assert_eq!(tree["data"]["count"].as_u64().unwrap() as usize, scene.objects().len());
    // Saving the reloaded scene gives the same file (deterministic JSON).
    let again = serde_json::to_string_pretty(&zengine_scene::SceneSerializer::save(&scene)).unwrap() + "\n";
    assert_eq!(again.replace("\r\n", "\n"), text.replace("\r\n", "\n"));

    // Children, paths with duplicates, reparent, delete.
    let (code, _) = zengine(&["-p", &r, "scene", "create", "Child", "--parent", "Probe", "--primitive", "sphere"]);
    assert_eq!(code, 0);
    let (code, env) = zengine(&["-p", &r, "scene", "duplicate", "Probe/Child"]);
    assert_eq!(code, 0, "{env}");
    assert_eq!(env["data"]["path"], "Probe/Child#2");
    let (_, env) = zengine(&["-p", &r, "scene", "get", "Probe/Child#2"]);
    let types: Vec<&str> =
        env["data"]["components"].as_array().unwrap().iter().map(|c| c["type"].as_str().unwrap()).collect();
    assert_eq!(types, ["Transform", "MeshRenderer", "SphereCollider"]);
    let (code, env) = zengine(&["-p", &r, "scene", "reparent", "Probe/Child#2", "/"]);
    assert_eq!(code, 0, "{env}");
    assert_eq!(env["data"]["path"], "Child");
    let (_, env) = zengine(&["-p", &r, "scene", "find", "--name", "Ch*"]);
    assert_eq!(env["data"]["objects"].as_array().unwrap().len(), 2);
    let (code, _) = zengine(&["-p", &r, "scene", "delete", "Child"]);
    assert_eq!(code, 0);
    let (code, env) = zengine(&["-p", &r, "scene", "get", "Child"]);
    assert_eq!(code, 11, "{env}");

    // A C# script of the project as a component; its fields are set unchecked, with a warning.
    let (code, env) = zengine(&["-p", &r, "scene", "component", "add", "Probe", "Spinner"]);
    assert_eq!(code, 0, "{env}");
    let (code, env) = zengine(&["-p", &r, "scene", "component", "set", "Probe", "Spinner", "speed", "90"]);
    assert_eq!(code, 0, "{env}");
    assert!(env["warnings"].as_array().unwrap().iter().any(|w| w.as_str().unwrap().contains("not checked offline")));
    let (code, _) = zengine(&["-p", &r, "scene", "validate"]);
    assert_eq!(code, 0);
}

#[test]
fn component_errors() {
    let tmp = tempfile::tempdir().unwrap();
    let root = new_project(tmp.path());
    let r = p(&root);
    let before = snapshot(&root);
    let cases: [(&[&str], i32, &str); 6] = [
        (&["scene", "component", "set", "Cube", "MeshRenderer", "materal", "builtin:Red"], 11, "NOT_FOUND"),
        (&["scene", "component", "set", "Cube", "Transform", "position", "\"up\""], 10, "VALIDATION_FAILED"),
        (&["scene", "component", "set", "Cube", "MeshRenderer", "material", "Assets/Missing.mat"], 11, "NOT_FOUND"),
        (&["scene", "component", "add", "Cube", "NoSuchType"], 11, "NOT_FOUND"),
        (&["scene", "component", "remove", "Cube", "Transform"], 2, "USAGE"),
        (&["scene", "get", "Nobody"], 11, "NOT_FOUND"),
    ];
    for (args, want, token) in cases {
        let mut a = vec!["-p", &r];
        a.extend_from_slice(args);
        let (code, env) = zengine(&a);
        assert_eq!(code, want, "{args:?}: {env}");
        assert_eq!(env["errors"][0]["code"], token, "{args:?}");
    }
    assert!(snapshot(&root) == before, "failed edits must not write (not even .meta files)");

    // Euler angles for rotations, asset paths for asset fields.
    let (code, env) = zengine(&["-p", &r, "scene", "component", "set", "Cube", "Transform", "rotation", "[0,90,0]"]);
    assert_eq!(code, 0, "{env}");
    let (code, env) = zengine(&["-p", &r, "asset", "create", "material", "Assets/Materials/Hero"]);
    assert_eq!(code, 0, "{env}");
    let guid = env["data"]["guid"].as_str().unwrap().to_owned();
    let (code, env) = zengine(&[
        "-p",
        &r,
        "scene",
        "component",
        "set",
        "Cube",
        "MeshRenderer",
        "material",
        "Assets/Materials/Hero.mat",
    ]);
    assert_eq!(code, 0, "{env}");
    assert_eq!(env["data"]["changes"][0]["value"], guid.as_str());
}

#[test]
fn reads_and_dry_runs_leave_the_project_alone() {
    let tmp = tempfile::tempdir().unwrap();
    let root = new_project(tmp.path());
    let r = p(&root);
    let before = snapshot(&root);
    // A fresh project has no .meta files: reads must not leave the ones the scan writes.
    for args in [
        vec!["scene", "tree"],
        vec!["scene", "list"],
        vec!["asset", "list"],
        vec!["asset", "info", "Assets/Scenes/Main.scene"],
        vec!["scene", "validate"],
        vec!["scene", "create", "Ghost", "--dry-run"],
        vec!["scene", "component", "set", "Cube", "Transform", "position", "[0,5,0]", "--dry-run"],
        vec!["asset", "create", "material", "Assets/Materials/Ghost.mat", "--dry-run"],
        vec!["asset", "refresh", "--dry-run"],
    ] {
        let mut a = vec!["-p", r.as_str()];
        a.extend(args.iter().copied());
        let (code, env) = zengine(&a);
        assert_eq!(code, 0, "{args:?}: {env}");
    }
    let (_, env) = zengine(&["-p", &r, "asset", "list", "--type", "scene"]);
    assert!(env["data"]["assets"][0]["guid"].is_null(), "GUIDs of assets without .meta are not known yet");
    assert!(snapshot(&root) == before, "the project changed");

    let (code, env) = zengine(&["-p", &r, "asset", "refresh"]);
    assert_eq!(code, 0);
    assert!(env["data"]["createdMetas"].as_array().unwrap().len() >= 8);
    let (_, env) = zengine(&["-p", &r, "asset", "list", "--type", "scene"]);
    assert_eq!(env["data"]["assets"][0]["guid"].as_str().unwrap().len(), 32);
}

#[test]
fn locked_project_refuses_writes() {
    let tmp = tempfile::tempdir().unwrap();
    let root = new_project(tmp.path());
    let r = p(&root);
    let mut lock = zengine_project::ProjectLock::new();
    assert!(lock.acquire(&root).is_ok());
    let (code, env) = zengine(&["-p", &r, "scene", "create", "X"]);
    assert_eq!(code, 4, "{env}");
    assert_eq!(env["errors"][0]["code"], "PROJECT_LOCKED");
    let (code, _) = zengine(&["-p", &r, "asset", "create", "folder", "Assets/F"]);
    assert_eq!(code, 4);
    // Reads still work.
    let (code, _) = zengine(&["-p", &r, "scene", "tree"]);
    assert_eq!(code, 0);
    lock.release();
}

#[test]
fn assets_keep_guids() {
    let tmp = tempfile::tempdir().unwrap();
    let root = new_project(tmp.path());
    let r = p(&root);
    let (code, env) = zengine(&[
        "-p",
        &r,
        "asset",
        "create",
        "material",
        "Assets/Materials/Hero",
        "--props",
        r#"{"color":[0,1,0],"metallic":0.5}"#,
    ]);
    assert_eq!(code, 0, "{env}");
    let guid = env["data"]["guid"].as_str().unwrap().to_owned();
    assert_eq!(guid.len(), 32);
    let meta: Json =
        serde_json::from_str(&std::fs::read_to_string(root.join("Assets/Materials/Hero.mat.meta")).unwrap()).unwrap();
    assert_eq!(meta["guid"], guid.as_str());

    let (code, env) = zengine(&["-p", &r, "asset", "material", "set", "Assets/Materials/Hero.mat", "roughness", "3"]);
    assert_eq!(code, 10, "clamped value: {env}");
    let (code, _) =
        zengine(&["-p", &r, "asset", "material", "set", "Assets/Materials/Hero.mat", "blendMode", "Cutout"]);
    assert_eq!(code, 0);

    let (code, _) = zengine(&[
        "-p",
        &r,
        "scene",
        "component",
        "set",
        "Cube",
        "MeshRenderer",
        "material",
        "Assets/Materials/Hero.mat",
    ]);
    assert_eq!(code, 0);
    let (code, env) = zengine(&["-p", &r, "asset", "move", "Assets/Materials/Hero.mat", "Assets/Art/Hero.mat"]);
    assert_eq!(code, 0, "{env}");
    assert!(!root.join("Assets/Materials/Hero.mat").exists());
    let (_, env) = zengine(&["-p", &r, "asset", "info", "Assets/Art/Hero.mat"]);
    assert_eq!(env["data"]["guid"], guid.as_str());
    let (_, env) = zengine(&["-p", &r, "asset", "refs", &guid]);
    assert_eq!(env["data"]["references"][0], "Assets/Scenes/Main.scene");

    // A scene that moves stays the start scene.
    let (code, _) = zengine(&["-p", &r, "asset", "move", "Assets/Scenes/Main.scene", "Assets/Levels/Main.scene"]);
    assert_eq!(code, 0);
    let (_, env) = zengine(&["-p", &r, "project", "settings", "get", "startScene"]);
    assert_eq!(env["data"]["value"], "Assets/Levels/Main.scene");

    // Deleting a referenced asset needs --force; the broken reference is then caught by validation.
    let (code, env) = zengine(&["-p", &r, "asset", "delete", "Assets/Art/Hero.mat"]);
    assert_eq!(code, 10, "{env}");
    assert!(root.join("Assets/Art/Hero.mat").exists());
    let (code, _) = zengine(&["-p", &r, "asset", "delete", "Assets/Art/Hero.mat", "--force"]);
    assert_eq!(code, 0);
    assert!(!root.join("Assets/Art/Hero.mat.meta").exists());
    let (code, env) = zengine(&["-p", &r, "scene", "validate"]);
    assert_eq!(code, 10, "{env}");
    let (code, _) = zengine(&["-p", &r, "project", "validate"]);
    assert_eq!(code, 10);

    // Every kind of asset can be created.
    for kind in
        ["folder", "scene", "prefab", "script", "shader", "shadergraph", "compute", "controller", "animation", "text"]
    {
        let (code, env) = zengine(&["-p", &r, "asset", "create", kind, &format!("Assets/New/New{kind}")]);
        assert_eq!(code, 0, "{kind}: {env}");
        assert_eq!(env["data"]["guid"].as_str().map(str::len), Some(32), "{kind}");
    }
    let (code, env) = zengine(&["-p", &r, "asset", "create", "text", "Assets/New/Newtext.txt"]);
    assert_eq!(code, 1, "{env}");
    assert_eq!(env["errors"][0]["code"], "ALREADY_EXISTS");

    // Import settings: set merges keys, get reads them back (both with --json before and after).
    let (code, env) =
        zengine(&["-p", &r, "asset", "import-settings", "set", "Assets/New/Newtext.txt", r#"{"maxSize":256}"#]);
    assert_eq!(code, 0, "{env}");
    let (code, env) = zengine(&["-p", &r, "asset", "import-settings", "get", "Assets/New/Newtext.txt"]);
    assert_eq!(code, 0, "{env}");
    assert_eq!(env["data"]["importer"]["maxSize"], 256);

    // Packages of assets.
    let pkg = tmp.path().join("new.zenginepackage");
    let (code, env) = zengine(&["-p", &r, "asset", "export-package", &p(&pkg), "Assets/New"]);
    assert_eq!(code, 0, "{env}");
    assert!(pkg.is_file());
    let (code, env) = zengine(&["-p", &r, "asset", "import-package", &p(&pkg), "--dry-run"]);
    assert_eq!(code, 0, "{env}");
    assert_eq!(env["data"]["assets"][0]["status"], "replace");
}

#[test]
fn scriptable_object_assets() {
    let tmp = tempfile::tempdir().unwrap();
    let root = new_project(tmp.path());
    let r = p(&root);
    let read = |rel: &str| -> Json { serde_json::from_str(&std::fs::read_to_string(root.join(rel)).unwrap()).unwrap() };

    let (code, env) = zengine(&[
        "-p",
        &r,
        "asset",
        "create",
        "scriptable-object",
        "Assets/Configs/Goblin",
        "--class",
        "EnemyDef",
        "--props",
        r#"{"hp":12}"#,
    ]);
    assert_eq!(code, 0, "{env}");
    let goblin = env["data"]["guid"].as_str().unwrap().to_owned();
    assert_eq!(
        read("Assets/Configs/Goblin.asset"),
        serde_json::json!({"scriptType": "EnemyDef", "fields": {"hp": 12}})
    );
    assert!(env["warnings"].as_array().unwrap().iter().any(|w| w.as_str().unwrap().contains("not checked offline")));

    // Asset paths in the fields become {"$asset": guid}; "config" is an alias of the kind.
    let (code, env) = zengine(&[
        "-p",
        &r,
        "asset",
        "create",
        "config",
        "Assets/Configs/Balance",
        "--class",
        "Balance",
        "--props",
        r#"{"enemy":"Assets/Configs/Goblin.asset","coins":3}"#,
    ]);
    assert_eq!(code, 0, "{env}");
    let balance = read("Assets/Configs/Balance.asset");
    assert_eq!(balance["fields"]["enemy"], serde_json::json!({"$asset": goblin}));
    assert_eq!(balance["fields"]["coins"], 3);

    let (code, env) = zengine(&["-p", &r, "asset", "create", "scriptable-object", "Assets/Configs/NoClass"]);
    assert_eq!(code, 2, "{env}");
    assert_eq!(env["errors"][0]["code"], "USAGE");

    let (code, env) = zengine(&["-p", &r, "asset", "list", "--type", "config"]);
    assert_eq!(code, 0, "{env}");
    assert_eq!(env["data"]["assets"].as_array().unwrap().len(), 2);
    let (_, env) = zengine(&["-p", &r, "asset", "info", "Assets/Configs/Balance.asset"]);
    assert_eq!(env["data"]["type"], "ScriptableObject");

    // A script field set to an asset path stores the reference form the scripts read.
    std::fs::write(
        root.join("Assets/Scripts/ConfigUser.cs"),
        "using ZEngine;\npublic class ConfigUser : MonoBehaviour { public ScriptableObject config; }\n",
    )
    .unwrap();
    let (code, env) = zengine(&["-p", &r, "scene", "create", "Game"]);
    assert_eq!(code, 0, "{env}");
    let (code, env) = zengine(&[
        "-p",
        &r,
        "scene",
        "component",
        "add",
        "Game",
        "ConfigUser",
        "--props",
        r#"{"config":"Assets/Configs/Balance.asset"}"#,
    ]);
    assert_eq!(code, 0, "{env}");
    let guid = std::fs::read_to_string(root.join("Assets/Configs/Balance.asset.meta")).unwrap();
    let scene = std::fs::read_to_string(root.join("Assets/Scenes/Main.scene")).unwrap();
    let guid = serde_json::from_str::<Json>(&guid).unwrap()["guid"].as_str().unwrap().to_owned();
    assert!(scene.contains(&format!("\"$asset\": \"{guid}\"")), "{scene}");

    let (code, env) = zengine(&["-p", &r, "project", "validate"]);
    assert_eq!(code, 0, "{env}");
}

#[test]
fn prefabs() {
    let tmp = tempfile::tempdir().unwrap();
    let root = new_project(tmp.path());
    let r = p(&root);
    let (code, env) = zengine(&["-p", &r, "prefab", "create", "Cube", "Assets/Prefabs/Box.prefab"]);
    assert_eq!(code, 0, "{env}");
    assert!(root.join("Assets/Prefabs/Box.prefab").is_file());
    let (code, env) =
        zengine(&["-p", &r, "prefab", "instantiate", "Assets/Prefabs/Box.prefab", "--pos", "4,0,0", "--name", "Box2"]);
    assert_eq!(code, 0, "{env}");
    let (code, _) =
        zengine(&["-p", &r, "scene", "component", "set", "Box2", "MeshRenderer", "material", "builtin:Blue"]);
    assert_eq!(code, 0);
    let (code, env) = zengine(&["-p", &r, "prefab", "apply", "Box2"]);
    assert_eq!(code, 0, "{env}");
    let text = std::fs::read_to_string(root.join("Assets/Prefabs/Box.prefab")).unwrap();
    assert!(text.contains("builtin:Blue"), "{text}");
    let (code, env) =
        zengine(&["-p", &r, "prefab", "variant", "Assets/Prefabs/Box.prefab", "Assets/Prefabs/BoxVariant.prefab"]);
    assert_eq!(code, 0, "{env}");
    let (_, env) = zengine(&["-p", &r, "asset", "info", "Assets/Prefabs/BoxVariant.prefab"]);
    assert_eq!(env["data"]["variantOf"], "Assets/Prefabs/Box.prefab");
    let (code, _) = zengine(&["-p", &r, "prefab", "unpack", "Box2"]);
    assert_eq!(code, 0);
    let (code, env) = zengine(&["-p", &r, "prefab", "apply", "Box2"]);
    assert_eq!(code, 11, "{env}");
}

#[test]
fn schemas() {
    let (code, env) = zengine(&["schema", "components"]);
    assert_eq!(code, 0);
    let names: Vec<&str> =
        env["data"]["components"].as_array().unwrap().iter().map(|c| c["name"].as_str().unwrap()).collect();
    for n in ["Transform", "MeshRenderer", "Light", "Rigidbody", "Script"] {
        assert!(names.contains(&n), "{n}");
    }
    let (code, env) = zengine(&["schema", "component", "Light"]);
    assert_eq!(code, 0);
    let props = &env["data"]["schema"]["properties"];
    assert_eq!(props["intensity"]["type"], "number");
    assert!(props["type"]["enum"].as_array().unwrap().iter().any(|v| v == "Point"));
    let (_, env) = zengine(&["schema", "component", "MeshRenderer"]);
    assert_eq!(env["data"]["schema"]["properties"]["material"]["x-zengine-assetType"], "Material");
    let (code, _) = zengine(&["schema", "component", "Nope"]);
    assert_eq!(code, 11);
    let (code, env) = zengine(&["schema", "scene"]);
    assert_eq!(code, 0);
    assert!(env["data"]["$defs"]["object"].is_object());
}

#[test]
fn packages() {
    let tmp = tempfile::tempdir().unwrap();
    let root = new_project(tmp.path());
    let r = p(&root);
    let pkg = tmp.path().join("LocalPkg");
    std::fs::create_dir_all(pkg.join("Runtime")).unwrap();
    std::fs::write(pkg.join("package.json"), r#"{"name":"com.test.local","version":"1.2.0"}"#).unwrap();
    let spec = format!("com.test.local@file:{}", pkg.display().to_string().replace('\\', "/"));
    let (code, env) = zengine(&["-p", &r, "package", "add", &spec]);
    assert_eq!(code, 0, "{env}");
    assert_eq!(env["data"]["resolved"][0]["version"], "1.2.0");
    let (_, env) = zengine(&["-p", &r, "package", "list"]);
    assert_eq!(env["data"]["dependencies"][0]["name"], "com.test.local");
    let (code, env) = zengine(&["-p", &r, "package", "add", "com.test.bad@file:../Nowhere"]);
    assert_eq!(code, 1, "{env}");
    assert_eq!(env["errors"][0]["code"], "RESOLVE_FAILED");
    let manifest = std::fs::read_to_string(root.join("Packages/manifest.json")).unwrap();
    assert!(!manifest.contains("com.test.bad"), "the manifest is restored: {manifest}");
    let (code, _) = zengine(&["-p", &r, "package", "remove", "com.test.local"]);
    assert_eq!(code, 0);
    let (code, _) = zengine(&["-p", &r, "package", "remove", "com.test.local"]);
    assert_eq!(code, 11);
}

#[test]
fn shaders() {
    let tmp = tempfile::tempdir().unwrap();
    let bad = tmp.path().join("bad.hlsl");
    std::fs::write(&bad, "float4 main(float4 p : POSITION) : SV_Position { return p * missing_thing; }\n").unwrap();
    let (code, env) = zengine(&["shader", "compile", &p(&bad), "--stage", "vs"]);
    if env["errors"][0]["code"] == "TOOL_MISSING" {
        eprintln!("DXC not found (set ZENGINE_DXC): shader compilation not tested");
        return;
    }
    assert_eq!(code, 5, "{env}");
    assert_eq!(env["errors"][1]["line"], 1);
    assert!(env["errors"][1]["message"].as_str().unwrap().contains("missing_thing"));

    let root = new_project(tmp.path());
    let r = p(&root);
    for kind in ["shader", "shadergraph", "compute"] {
        let (code, env) = zengine(&["-p", &r, "asset", "create", kind, &format!("Assets/Shaders/New{kind}")]);
        assert_eq!(code, 0, "{env}");
    }
    let (code, env) = zengine(&["-p", &r, "shader", "check"]);
    assert_eq!(code, 0, "{env}");
    assert_eq!(env["data"]["shaders"].as_array().unwrap().len(), 3);

    // Every pass of a ShaderLab shader compiles with its own source (the include block before each program).
    let two_pass = "Shader \"Test/TwoPass\" {\n SubShader {\n  HLSLINCLUDE\n  #include \"ZEngine.hlsl\"\n  ENDHLSL\n  \
         Pass {\n   Cull Front\n   HLSLPROGRAM\n   #pragma vertex vert\n   #pragma fragment frag\n   \
         float4 vert(ZEngineAttributes v) : SV_POSITION { return ZEngineObjectToClip(v.positionOS * 1.1); }\n   \
         float4 frag() : SV_Target { return 1; }\n   ENDHLSL\n  }\n  Pass {\n   HLSLPROGRAM\n   #pragma vertex vs\n   \
         #pragma fragment ps\n   float4 vs(ZEngineAttributes v) : SV_POSITION { return ZEngineObjectToClip(v.positionOS); }\n   \
         float4 ps() : SV_Target { return 0.5; }\n   ENDHLSL\n  }\n }\n}\n";
    std::fs::write(root.join("Assets/Shaders/TwoPass.shader"), two_pass).unwrap();
    let (code, env) = zengine(&["-p", &r, "shader", "compile", "Assets/Shaders/TwoPass.shader"]);
    assert_eq!(code, 0, "{env}");
    let entries: Vec<&str> =
        env["data"]["entries"].as_array().unwrap().iter().map(|e| e["entry"].as_str().unwrap()).collect();
    assert_eq!(entries, ["vert", "frag", "vs", "ps"]);
}

#[test]
fn agent_guide_and_reference() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = p(tmp.path());
    let (code, env) = zengine(&["skill", "show"]);
    assert_eq!(code, 0);
    assert!(env["data"]["text"].as_str().unwrap().contains("zengine scripts compile"));

    let (code, env) = zengine(&["skill", "install", "--dir", &dir]);
    assert_eq!(code, 0, "{env}");
    assert_eq!(env["data"]["state"], "created");
    let skill = tmp.path().join(".claude/skills/zengine/SKILL.md");
    let text = std::fs::read_to_string(&skill).unwrap();
    assert!(text.starts_with("---\nname: zengine\ndescription: \""), "{text}");
    let (_, env) = zengine(&["skill", "install", "--dir", &dir]);
    assert_eq!(env["data"]["state"], "unchanged");
    std::fs::write(&skill, "hand-edited").unwrap();
    let (code, env) = zengine(&["skill", "install", "--dir", &dir]);
    assert_eq!(code, 1, "{env}");
    assert_eq!(env["errors"][0]["code"], "ALREADY_EXISTS");

    // AGENTS.md: the section goes after what is there, and is replaced in place next time.
    std::fs::write(tmp.path().join("AGENTS.md"), "# Ours\n\nKeep this.\n").unwrap();
    for state in ["updated", "unchanged"] {
        let (code, env) = zengine(&["skill", "install", "--target", "agents-md", "--dir", &dir]);
        assert_eq!(code, 0, "{env}");
        assert_eq!(env["data"]["state"], state);
    }
    let agents = std::fs::read_to_string(tmp.path().join("AGENTS.md")).unwrap();
    assert!(agents.starts_with("# Ours\n\nKeep this.\n"));
    assert_eq!(agents.matches("zengine-cli:begin").count(), 1);

    let (code, env) = zengine(&["commands", "--markdown"]);
    assert_eq!(code, 0);
    let md = env["data"]["markdown"].as_str().unwrap();
    assert!(md.contains("### `zengine skill install`") && md.contains("| 5 | `COMPILE_ERRORS` |"), "{md}");
}

#[test]
fn lighting_bake_writes_next_to_the_scene() {
    let tmp = tempfile::tempdir().unwrap();
    let root = new_project(tmp.path());
    let r = p(&root);
    // The template has no probe volume and no lightmapped objects: nothing to bake.
    let (code, env) = zengine(&["-p", &r, "lighting", "bake"]);
    assert_eq!(code, 11, "{env}");

    let (code, env) = zengine(&["-p", &r, "scene", "create", "Probes"]);
    assert_eq!(code, 0, "{env}");
    let props = r#"{"size":[6,3,6],"spacing":2}"#;
    let (code, env) = zengine(&["-p", &r, "scene", "component", "add", "Probes", "ProbeVolume", "--props", props]);
    assert_eq!(code, 0, "{env}");
    let bake = || zengine(&["-p", &r, "lighting", "bake", "Assets/Scenes/Main.scene", "--samples", "64"]);
    let (code, env) = bake();
    assert_eq!(code, 0, "{env}");
    let data = &env["data"];
    assert_eq!(data["lightingData"], "Assets/Scenes/Main/LightingData.lighting");
    assert_eq!(data["probes"], 4 * 3 * 4);
    assert_eq!(data["sceneChanged"], true);
    let text = std::fs::read_to_string(root.join("Assets/Scenes/Main/LightingData.lighting")).unwrap();
    let baked = zengine_gi::LightingData::from_json(&serde_json::from_str(&text).unwrap()).expect("lighting data");
    assert_eq!(baked.probe_grids[0].counts, [4, 3, 4]);
    // The scene points at the file; baking again leaves the scene alone.
    let scene: Json =
        serde_json::from_str(&std::fs::read_to_string(root.join("Assets/Scenes/Main.scene")).unwrap()).unwrap();
    assert_eq!(scene["settings"]["lightingData"], data["guid"]);
    let (code, env) = bake();
    assert_eq!(code, 0, "{env}");
    assert_eq!(env["data"]["sceneChanged"], false);
}

#[test]
fn bench_compare() {
    let tmp = tempfile::tempdir().unwrap();
    let run = |dir: &str, avg: f64, fps: f64| {
        let d = tmp.path().join(dir);
        std::fs::create_dir_all(&d).unwrap();
        let doc = serde_json::json!({"app": "player", "frame": {"avg": avg, "p95": avg * 2.0, "fps": fps},
            "startupMs": 900.0, "renderer": {"drawCalls": 10}});
        std::fs::write(d.join("Main.json"), doc.to_string()).unwrap();
        p(&d)
    };
    let (base, new) = (run("base", 4.0, 250.0), run("new", 5.0, 200.0));
    let (code, env) = zengine(&["bench", "compare", &base, &new]);
    assert_eq!(code, 0, "{env}");
    let metrics = env["data"]["benchmarks"][0]["metrics"].as_array().unwrap();
    let avg = metrics.iter().find(|m| m["metric"] == "frame.avg ms").unwrap();
    assert_eq!(avg["changePct"], 25.0);
    assert_eq!(avg["verdict"], "worse");
    let fps = metrics.iter().find(|m| m["metric"] == "fps").unwrap();
    assert_eq!(fps["verdict"], "worse");
    assert_eq!(metrics.iter().find(|m| m["metric"] == "startupMs").unwrap()["verdict"], "same");
    let (code, env) = zengine(&["bench", "compare", &base, &new, "--fail-on-worse"]);
    assert_eq!(code, 1, "{env}");
    assert_eq!(env["errors"][0]["code"], "CHECKS_FAILED");
    let (code, _) = zengine(&["bench", "compare", &base, &base, "--fail-on-worse"]);
    assert_eq!(code, 0);
    let (code, env) = zengine(&["bench", "compare", &base, &p(&tmp.path().join("missing"))]);
    assert_eq!(code, 11, "{env}");
}
