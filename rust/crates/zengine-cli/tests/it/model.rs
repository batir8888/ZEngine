use std::path::Path;
use std::process::Command;

use serde_json::Value;

fn zengine_bin() -> &'static str {
    env!("CARGO_BIN_EXE_zengine")
}

fn run_json(project: &Path, args: &[&str]) -> Value {
    let out =
        Command::new(zengine_bin()).arg("-p").arg(project).arg("--json").args(args).output().expect("spawn zengine");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "zengine {:?} failed:\nstdout: {stdout}\nstderr: {stderr}", args);
    let v: Value =
        serde_json::from_str(&stdout).unwrap_or_else(|e| panic!("invalid JSON from {:?}: {e}\n{stdout}", args));
    assert_eq!(v["ok"], Value::Bool(true), "command {:?} returned ok=false: {v}", args);
    v
}

#[test]
fn model_cli_end_to_end_recipe_uv_lod_sheet_glb_and_scene_instantiate() {
    let tmp = tempfile::tempdir().unwrap();
    let proj = tmp.path().join("ModelDemo");

    // 1. Create empty ZEngine project
    let status = Command::new(zengine_bin())
        .args(["project", "new", proj.to_str().unwrap(), "--empty", "--json"])
        .status()
        .unwrap();
    assert!(status.success());

    // 2. Build a beveled crate from a declarative JSON recipe (with --check, --sheet, --export-glb)
    let recipe_path = tmp.path().join("crate_recipe.json");
    std::fs::write(
        &recipe_path,
        r#"{
            "name": "Crate",
            "materials": [{ "name": "Wood", "base_color": [0.65, 0.45, 0.25, 1.0], "roughness": 0.65 }],
            "steps": [
                { "op": "new_part", "name": "Body", "primitive": { "kind": "cube", "size": [1.0, 1.0, 1.0] } },
                { "op": "inset", "faces": { "facing": "+Y", "expect": 1 }, "thickness": 0.12, "depth": -0.06, "tag_inner": "lid" },
                { "op": "bevel", "edges": { "sharp_deg": 80.0 }, "width": 0.03, "segments": 1 }
            ]
        }"#,
    )
    .unwrap();
    let sheet_png = tmp.path().join("crate_sheet.png");
    let build = run_json(
        &proj,
        &[
            "model",
            "build",
            recipe_path.to_str().unwrap(),
            "Assets/Models/Crate.zmodel",
            "--export-glb",
            "Assets/Models/Crate.glb",
            "--sheet",
            sheet_png.to_str().unwrap(),
            "--check",
        ],
    );
    assert_eq!(build["data"]["check"]["passed"], Value::Bool(true));
    assert!(sheet_png.is_file());
    assert!(proj.join("Assets/Models/Crate.zmodel").is_file());
    assert!(proj.join("Assets/Models/Crate.glb").is_file());

    // 3. UV unwrap (LSCM), LOD generation, describe, check, and highlighted contact sheet
    let uv = run_json(&proj, &["model", "uv", "Assets/Models/Crate.zmodel", "unwrap", "--method", "lscm"]);
    assert_eq!(uv["data"]["out_of_bounds_faces"], 0);
    assert_eq!(uv["data"]["overlapping_pairs"], 0);

    let lods = run_json(&proj, &["model", "lod", "Assets/Models/Crate.zmodel", "--ratio", "0.5"]);
    assert_eq!(lods["data"]["lods"].as_array().unwrap().len(), 1);

    let desc = run_json(&proj, &["model", "describe", "Assets/Models/Crate.zmodel"]);
    assert_eq!(desc["data"]["name"], "Crate");

    let hl_png = tmp.path().join("crate_hl.png");
    run_json(
        &proj,
        &[
            "model",
            "sheet",
            "Assets/Models/Crate.zmodel",
            hl_png.to_str().unwrap(),
            "--highlight",
            "lid",
            "--tile-size",
            "256",
        ],
    );
    assert!(hl_png.is_file());

    // 4. Lossless import of exported .glb back into a second .zmodel
    let reimp = run_json(&proj, &["model", "from-asset", "Assets/Models/Crate.glb", "Assets/Models/CrateCopy.zmodel"]);
    assert_eq!(reimp["data"]["parts"], 1);

    // 5. Instantiate the native .zmodel directly into a new scene and validate the scene!
    run_json(&proj, &["scene", "new", "Assets/Scenes/Test.scene"]);
    run_json(
        &proj,
        &[
            "prefab",
            "instantiate",
            "Assets/Models/Crate.zmodel",
            "--scene",
            "Assets/Scenes/Test.scene",
            "--name",
            "MyCrate",
        ],
    );
    let tree = run_json(&proj, &["scene", "tree", "Assets/Scenes/Test.scene"]);
    let tree_text = tree.to_string();
    assert!(tree_text.contains("MyCrate"), "instantiated .zmodel must appear in scene tree: {tree_text}");
    run_json(&proj, &["scene", "validate", "Assets/Scenes/Test.scene"]);
}

#[test]
fn bake_export_maps_and_profile_default_model_lods() {
    let tmp = tempfile::tempdir().unwrap();
    let proj = tmp.path().join("Textures");
    run_json(tmp.path(), &["project", "new", proj.to_str().unwrap(), "--empty"]);
    let model = "Assets/Panel.zmodel";
    let recipe = serde_json::json!({
        "materials":[{"name":"Target"},{"name":"Source","metallic":0.75,"roughness":0.25,"emissive":[1,0,0]}],
        "steps":[
            {"op":"patch","name":"Panel","controls":[[[-1,1,0],[1,1,0]],[[-1,-1,0],[1,-1,0]]],"resolution":[10,10]},
            {"op":"patch","name":"Source","material":1,"controls":[[[-1,1,-0.01],[1,1,-0.01]],[[-1,-1,-0.01],[1,-1,-0.01]]],"resolution":[10,10]}
        ]
    });
    run_json(&proj, &["model", "build", &recipe.to_string(), model]);
    let bake = run_json(
        &proj,
        &[
            "model",
            "bake",
            model,
            "--low",
            "Panel",
            "--high",
            "Source",
            "--size",
            "32",
            "--embed",
            "--map",
            "metallic",
            "--map",
            "roughness",
            "--map",
            "albedo",
            "--map",
            "emissive",
        ],
    );
    assert_eq!(bake["data"]["report"]["texels_baked"], 1024);
    for channel in ["metallic", "roughness", "albedo", "emissive"] {
        let file = tmp.path().join(format!("{channel}.png"));
        let result = run_json(&proj, &["model", "export", model, file.to_str().unwrap(), "--map", channel]);
        assert_eq!(result["data"]["width"], 32);
        assert!(file.is_file());
    }
    let changes = tmp.path().join("edit.json");
    std::fs::write(&changes, r#"[{"op":"style","material":0,"style":{"kind":"fabric"}}]"#).unwrap();
    run_json(&proj, &["model", "batch", model, &format!("@{}", changes.display())]);
    let lods = run_json(&proj, &["model", "lod", model, "--part", "Panel"]);
    assert_eq!(lods["data"]["lods"].as_array().unwrap().len(), 3);
    let check = run_json(
        &proj,
        &[
            "model",
            "check",
            model,
            "--opts",
            r#"{"closed":false,"expected_islands":null,"check_contacts":false,"profile":{"samples":2}}"#,
        ],
    );
    let levels = check["data"]["profile"]["levels"].as_array().unwrap();
    assert_eq!(levels.len(), 4);
    assert!(levels[3]["indices"].as_u64().unwrap() < levels[0]["indices"].as_u64().unwrap());
}

#[test]
fn bracket_parameter_preview_commit_and_cycle_rejection() {
    let dir = tempfile::tempdir().unwrap();
    let proj = dir.path().join("Assembly");
    let status = Command::new(zengine_bin())
        .args(["project", "new", proj.to_str().unwrap(), "--empty", "--json"])
        .status()
        .unwrap();
    assert!(status.success());
    let recipe = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../docs/modeling/bracket-assembly.json");
    let model = "Assets/Bracket.zmodel";
    let validation = run_json(&proj, &["model", "validate-recipe", recipe.to_str().unwrap()]);
    assert_eq!(validation["data"]["passed"], true, "{validation}");
    run_json(&proj, &["model", "build", recipe.to_str().unwrap(), model, "--history"]);
    let change = r#"{"op":"parameters","values":{"left":"-228 mm"}}"#;
    let before = std::fs::read(proj.join(model)).unwrap();
    let image = proj.join("before-after.png");
    let preview = run_json(
        &proj,
        &[
            "model",
            "preview",
            model,
            change,
            image.to_str().unwrap(),
            "--opts",
            r#"{"views":["front"],"tile_size":192,"mode":"color","wireframe":false}"#,
        ],
    );
    assert_eq!(preview["data"]["check"]["passed"], true, "{preview}");
    assert!(image.is_file());
    assert!(std::fs::read(proj.join(model)).unwrap() == before);
    let response = run_json(&proj, &["model", "op", model, change]);
    assert_eq!(response["data"]["updated_parts"], serde_json::json!(["Plate", "Fastener", "Seat"]));
    let graph = run_json(&proj, &["model", "describe", model]);
    assert_eq!(graph["data"]["assembly"]["parameters"]["left"]["unit"], "m");
    let query = r#"{"kind":"distance","points":[{"mount":"LeftHole"},{"mount":"RightHole"}]}"#;
    let measurements = run_json(&proj, &["model", "measure", model, "--opts", query]);
    assert!((measurements["data"]["measurements"][0]["value"].as_f64().unwrap() - 0.476).abs() < 1e-6);
    let after = std::fs::read(proj.join(model)).unwrap();
    let bad = Command::new(zengine_bin())
        .arg("-p")
        .arg(&proj)
        .args(["--json", "model", "op", model, r#"{"op":"parameters","values":{"left":"right","right":"left"}}"#])
        .output()
        .unwrap();
    assert!(!bad.status.success());
    assert!(String::from_utf8_lossy(&bad.stdout).contains("cyclic parameter"));
    assert!(std::fs::read(proj.join(model)).unwrap() == after);
}

#[test]
fn calibrated_fit_previews_then_records_a_portable_step_with_undo() {
    use serde_json::json;
    let tmp = tempfile::tempdir().unwrap();
    let proj = tmp.path().join("Fit");
    run_json(tmp.path(), &["project", "new", proj.to_str().unwrap(), "--empty"]);
    let model = "Assets/Subject.zmodel";
    let recipe =
        json!({"name":"Subject","steps":[{"op":"new_part","name":"Body","primitive":{"kind":"cube","size":[1,1,1]}}]});
    run_json(&proj, &["model", "build", &recipe.to_string(), model, "--history"]);
    let body = std::fs::read(proj.join(model)).unwrap();
    let calibration = json!({"tile_size":256,"landmarks":[
        {"point":[-1,-1,-1],"pixel":[64,192]}, {"point":[1,-1,-1],"pixel":[192,192]},
        {"point":[-1,1,-1],"pixel":[64,64]}, {"point":[-1,-1,1],"pixel":[64,192]},
        {"point":{"part":"Body"},"pixel":[128,128]}
    ]});
    let calibrated = run_json(&proj, &["model", "calibrate", model, "--opts", &calibration.to_string()]);
    assert_eq!(calibrated["data"]["projection"], "orthographic");
    assert!(calibrated["data"]["rms_px"].as_f64().unwrap() < 1e-4);
    let params = json!({"tile_size":256,"targets":[{"part":"Body","views":[
        {"view":calibrated["data"]["view"],"landmarks":[{"vertex":0,"target":[104,152]}]}
    ]}]});
    let file = tmp.path().join("options.json");
    std::fs::write(&file, params.to_string()).unwrap();
    let file = format!("@{}", file.display());
    let png = tmp.path().join("residual.png");
    let r =
        run_json(&proj, &["model", "fit", model, "--opts", &file, "--out", png.to_str().unwrap(), "--include-step"]);
    assert_eq!(r["data"]["applied"], false);
    assert_eq!(r["data"]["step"]["op"], "apply_fit");
    assert!(r["data"]["moved"].as_u64().unwrap() > 0);
    assert!(png.is_file());
    let dry = tmp.path().join("dry.png");
    run_json(&proj, &["model", "fit", model, "--opts", &file, "--apply", "--dry-run", "--out", dry.to_str().unwrap()]);
    assert!(!dry.exists());
    assert!(body == std::fs::read(proj.join(model)).unwrap());
    let applied = run_json(&proj, &["model", "fit", model, "--opts", &file, "--apply"]);
    assert_eq!(applied["data"]["applied"], true);
    assert_eq!(applied["data"]["targets"], r["data"]["targets"]);
    let export = || {
        run_json(&proj, &["model", "export", model, "Assets/After.glb"]);
        std::fs::read(proj.join("Assets/After.glb")).unwrap()
    };
    let fitted = export();
    run_json(&proj, &["model", "history", model, "undo"]);
    assert!(export() != fitted);
    run_json(&proj, &["model", "history", model, "redo"]);
    assert!(export() == fitted);
}
