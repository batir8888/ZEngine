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
