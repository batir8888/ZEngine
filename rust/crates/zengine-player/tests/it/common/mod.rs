//! Shared helpers of the player tests: temporary projects and the managed runtime.
#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

use zengine_math::{Color, Vec3};
use zengine_scene::components::{Camera, CameraClear, MeshRenderer, register_builtin_components};
use zengine_scene::{Scene, SceneSerializer};

pub fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

/// A project with `Assets/Scenes/Main.scene` (= `scene`) as its start scene.
pub fn write_project(root: &Path, scene: &mut Scene) {
    write(
        &root.join("ProjectSettings").join("ProjectSettings.json"),
        r#"{"startScene": "Assets/Scenes/Main.scene", "productName": "Player Test"}"#,
    );
    let json = SceneSerializer::save(scene);
    write(&root.join("Assets").join("Scenes").join("Main.scene"), &serde_json::to_string_pretty(&json).unwrap());
}

/// A camera with a solid `background` (no skybox) looking at a cube.
pub fn camera_scene(background: Color) -> Scene {
    register_builtin_components();
    let mut scene = Scene::new();
    scene.name = "Main".into();
    let cam = scene.create("Main Camera", None);
    scene.get_mut(cam).unwrap().tag = "MainCamera".into();
    scene.transform_mut(cam).local_position = Vec3::new(0.0, 0.0, -5.0);
    let id = scene.add_component(cam, "Camera").unwrap();
    let c = scene.get_as_mut::<Camera>(id).unwrap();
    c.background = background;
    c.clear_flags = CameraClear::SolidColor as i32;
    let cube = scene.create("Cube", None);
    let id = scene.add_component(cube, "MeshRenderer").unwrap();
    scene.get_as_mut::<MeshRenderer>(id).unwrap().material = "builtin:Red".into();
    scene
}

/// A scene with one object (`components`: extra component JSON objects after the Transform).
pub fn scene_json(components: &str) -> String {
    format!(
        r#"{{
  "format": "zengine.scene", "version": 1, "name": "Main",
  "objects": [
    {{"id": 1, "name": "Probe", "active": true, "parent": 0,
     "components": [{{"type": "Transform", "props": {{}}}}{components}]}}
  ]
}}"#
    )
}

/// The folder with ZEngine.dll: `ZENGINE_MANAGED_DIR`, or built once with `dotnet build`. None (test skipped)
/// without .NET.
pub fn managed_dir() -> Option<PathBuf> {
    static DIR: OnceLock<Option<PathBuf>> = OnceLock::new();
    DIR.get_or_init(|| {
        if let Some(dir) = std::env::var_os("ZENGINE_MANAGED_DIR").map(PathBuf::from) {
            return dir.join("ZEngine.dll").exists().then_some(dir);
        }
        let csproj = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../managed/ZEngine/ZEngine.csproj");
        if !csproj.exists() {
            eprintln!("skipped: {} not found", csproj.display());
            return None;
        }
        let out = Path::new(env!("CARGO_TARGET_TMPDIR")).join("zengine-managed-player");
        let status = Command::new("dotnet")
            .arg("build")
            .arg(&csproj)
            .args(["-c", "Release", "-o"])
            .arg(&out)
            .args(["--nologo", "-v:minimal"])
            .env("DOTNET_CLI_TELEMETRY_OPTOUT", "1")
            .env("DOTNET_NOLOGO", "1")
            .status();
        match status {
            Ok(s) if s.success() => Some(out),
            Ok(s) => {
                eprintln!("skipped: dotnet build of ZEngine failed ({s})");
                None
            }
            Err(e) => {
                eprintln!("skipped: dotnet is not available ({e})");
                None
            }
        }
    })
    .clone()
}
