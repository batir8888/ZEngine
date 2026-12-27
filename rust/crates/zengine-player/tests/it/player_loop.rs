//! The player's frame loop run headless over a temporary project: engine ticks, the main camera's view, UI,
//! the screenshot of the last frame and a benchmark run. Needs a GPU and DXC (skipped on CI without them).

use serde_json::Value as Json;
use zengine_math::Color;
use zengine_player::{Args, EXIT_OK, run_player};
use zengine_render::Renderer;

use crate::common::{camera_scene, write, write_project};

#[test]
fn source_runs_do_not_share_script_caches() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let args = Args::parse(["game"], root);
    let config = |server: bool| zengine_player::engine_config(&args, root, !server);
    write(&root.join("Library/ScriptAssemblies/Assembly-CSharp.dll"), "editor");
    let client = zengine_script::player_script_dir(root, false);
    let server = zengine_script::player_script_dir(root, true);
    let manifest = |role: &str, ok: bool| {
        serde_json::json!({"ok": ok, "role": role, "platform": zengine_script::HOST_SCRIPT_PLATFORM,
            "assemblies":[{"dll":"Assembly-CSharp.dll", "role":"shared", "compiled":true}]})
        .to_string()
    };
    assert!(config(true).compile_scripts && config(false).compile_scripts);
    write(&client.join("Assembly-CSharp.dll"), "client");
    write(&client.join("Assemblies.json"), &manifest("client", true));
    assert!(!config(false).compile_scripts && config(true).compile_scripts);
    write(&server.join("Assembly-CSharp.dll"), "server");
    write(&server.join("Assemblies.json"), &manifest("client", true));
    assert!(config(true).compile_scripts);
    write(&server.join("Assemblies.json"), &manifest("server", false));
    assert!(config(true).compile_scripts);
    write(&server.join("Assemblies.json"), &manifest("server", true));
    assert!(!config(true).compile_scripts);
    assert_eq!(config(true).prebuilt_assembly, server.join("Assembly-CSharp.dll"));
    assert_eq!(config(false).prebuilt_assembly, client.join("Assembly-CSharp.dll"));
}

fn gpu_available() -> bool {
    match Renderer::headless() {
        Ok(_) => true,
        Err(e) if std::env::var_os("CI").is_some() => {
            eprintln!("skipped: {e}");
            false
        }
        Err(e) => panic!("{e}"),
    }
}

#[test]
fn headless_player_runs_frames() {
    if !gpu_available() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().join("game");
    write_project(&project, &mut camera_scene(Color::rgba(0.0, 1.0, 0.0, 1.0)));

    // A few frames, then a screenshot of the last one.
    let shot = dir.path().join("shot.png");
    let mut args = Args::parse(["x", "--headless", "--frames", "3", "--width", "64", "--height", "48"], dir.path());
    args.project = project.clone();
    args.screenshot = shot.clone();
    assert_eq!(run_player(&args, dir.path()), EXIT_OK);
    let bytes = std::fs::read(&shot).expect("screenshot written");
    let (w, h, px) = zengine_assets::import::decode_image_bytes(&bytes).unwrap();
    assert_eq!((w, h), (64, 48));
    let pixel = |x: usize, y: usize| -> [u8; 4] { px[(y * 64 + x) * 4..][..4].try_into().unwrap() };
    // Corners show the camera's green background (tone mapped and exposed, as everything under Automatic lighting);
    // the centre the red cube in front of it.
    let corner = pixel(1, 1);
    assert!(corner[1] > 150 && corner[0] < 40 && corner[2] < 40, "corner {corner:?}");
    let centre = pixel(32, 24);
    assert!(centre[0] > centre[1] && centre[0] > centre[2], "centre {centre:?}");

    // Without --frames a headless run stops after one frame; a missing start scene shows an empty scene.
    let mut once = args.clone();
    once.frames = -1;
    once.screenshot = Default::default();
    once.scene = "Assets/Scenes/Missing.scene".into();
    assert_eq!(run_player(&once, dir.path()), EXIT_OK);

    // Benchmark: warm-up, measured frames, then the result file.
    let out = dir.path().join("bench").join("result.json");
    let mut bench = args.clone();
    bench.screenshot = Default::default();
    bench.bench = out.clone();
    bench.warmup = 2;
    bench.frames = 4;
    assert_eq!(run_player(&bench, dir.path()), EXIT_OK);
    let r: Json = serde_json::from_str(&std::fs::read_to_string(&out).expect("bench result")).unwrap();
    assert_eq!(r["app"], "player");
    assert_eq!(r["name"], "Main");
    assert_eq!(r["headless"], true);
    assert_eq!(r["frames"], 4);
    assert_eq!(r["resolution"], serde_json::json!([64, 48]));
    assert_eq!(r["objects"], 2);
    for k in ["sceneLoadMs", "startupMs", "firstFrameMs", "memoryMB", "gpuMemoryMB"] {
        assert!(r[k].is_number(), "{k} in {r}");
    }
    assert!(r["renderer"]["drawCalls"].as_i64().unwrap() >= 1, "{r}");

    // --record: one numbered PNG per frame, written by the time the player returns.
    let frames = dir.path().join("frames");
    let mut rec = args.clone();
    rec.screenshot = Default::default();
    rec.frames = 4;
    rec.record = frames.clone();
    rec.record_fps = 25;
    assert_eq!(run_player(&rec, dir.path()), EXIT_OK);
    for i in 1..=4 {
        let f = frames.join(format!("frame_{i:06}.png"));
        let (w, h, _) = zengine_assets::import::decode_image_bytes(&std::fs::read(&f).expect("frame written")).unwrap();
        assert_eq!((w, h), (64, 48), "{}", f.display());
    }
    assert!(!frames.join("frame_000005.png").exists());
}

#[test]
fn headless_player_runs_from_game_pak() {
    if !gpu_available() {
        return;
    }
    use std::io::Write;

    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("src_project");
    write_project(&src, &mut camera_scene(Color::rgba(0.0, 1.0, 0.0, 1.0)));

    // Pack the project's Assets/ and ProjectSettings/ into a deflated ZENGPAK2 game.pak in a clean build folder.
    let mut files = Vec::new();
    let mut stack = vec![src.clone()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else if p.is_file() {
                let rel = p.strip_prefix(&src).unwrap().to_string_lossy().replace('\\', "/");
                files.push((rel, std::fs::read(&p).unwrap()));
            }
        }
    }
    files.sort_by(|a, b| a.0.cmp(&b.0));

    let packed_dir = dir.path().join("packed_game");
    std::fs::create_dir_all(&packed_dir).unwrap();
    let mut index = Vec::new();
    let mut blobs = Vec::new();
    for (rel, data) in &files {
        let mut z = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
        z.write_all(data).unwrap();
        let comp = z.finish().unwrap();
        index.push(serde_json::json!({"path": rel, "size": data.len(), "packed": comp.len()}));
        blobs.push(comp);
    }
    let idx = serde_json::to_vec(&index).unwrap();
    let mut pak = std::fs::File::create(packed_dir.join("game.pak")).unwrap();
    pak.write_all(zengine_core::pak::PAK_MAGIC).unwrap();
    pak.write_all(&(idx.len() as u32).to_le_bytes()).unwrap();
    pak.write_all(&idx).unwrap();
    for b in blobs {
        pak.write_all(&b).unwrap();
    }
    drop(pak);

    assert!(!packed_dir.join("Assets").exists());
    assert!(!packed_dir.join("ProjectSettings").exists());

    let shot = dir.path().join("pak_shot.png");
    let mut args = Args::parse(["x", "--headless", "--frames", "2", "--width", "64", "--height", "48"], &packed_dir);
    args.screenshot = shot.clone();
    assert_eq!(zengine_player::run(args, &packed_dir), EXIT_OK);
    assert!(!packed_dir.join("Assets").exists(), "packed run must not create an empty Assets/ folder");

    let bytes = std::fs::read(&shot).expect("screenshot written from game.pak run");
    let (w, h, px) = zengine_assets::import::decode_image_bytes(&bytes).unwrap();
    assert_eq!((w, h), (64, 48));
    let pixel = |x: usize, y: usize| -> [u8; 4] { px[(y * 64 + x) * 4..][..4].try_into().unwrap() };
    let corner = pixel(1, 1);
    assert!(corner[1] > 150 && corner[0] < 40 && corner[2] < 40, "corner {corner:?}");
    let centre = pixel(32, 24);
    assert!(centre[0] > centre[1] && centre[0] > centre[2], "centre {centre:?}");
}
