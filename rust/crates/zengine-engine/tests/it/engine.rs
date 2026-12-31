//! Engine scenarios without the C# bridge: project scaffolding, open/save scene, play mode restoring the edited
//! scene, fixed-step physics through `tick`, pause/step and time scale, pending scene loads, PlayerPrefs, project
//! settings, EditorOnly stripping in players, particles, UI documents and debug lines.

use std::path::{Path, PathBuf};
use std::rc::Rc;

use zengine_core::Json;
use zengine_engine::{
    Engine, EngineConfig, PlayState, ProjectSettings, create_project_on_disk, find_main_camera, is_project_directory,
    minimal_native_api,
};
use zengine_math::{Color, Vec2, Vec3};
use zengine_render::UiDrawData;
use zengine_scene::components::{BoxCollider2D, Cloth, ParticleSystem, Rigidbody2D, ScriptComponent, UIDocument};
use zengine_scene::{Scene, SceneSerializer};
use zengine_script::NativeApi;

fn project(tmp: &Path, name: &str) -> PathBuf {
    let root = tmp.join(name);
    assert!(create_project_on_disk(&root, name));
    assert!(is_project_directory(&root));
    root
}

fn engine(root: &Path) -> Rc<Engine> {
    let e = Engine::new();
    let cfg = EngineConfig { project_root: root.to_path_buf(), audio: false, graphics: false, ..Default::default() };
    assert!(e.initialize(cfg));
    e
}

fn y_of(e: &Engine, name: &str) -> f32 {
    let s = e.scene().borrow();
    s.position(s.find_by_name(name).unwrap_or_else(|| panic!("{name}"))).y
}

#[test]
fn new_project_open_and_save_scene() {
    let tmp = tempfile::tempdir().unwrap();
    let root = project(tmp.path(), "EngineScenes");
    for f in ["Spinner.cs", "Bobbing.cs", "FlyCamera.cs", "Launcher.cs"] {
        assert!(root.join("Assets/Scripts").join(f).exists(), "{f}");
    }
    assert!(root.join("Packages/manifest.json").exists() && root.join(".gitignore").exists());
    let e = engine(&root);
    assert!(Rc::ptr_eq(&Engine::current().unwrap(), &e));
    assert_eq!(e.settings().product_name, "EngineScenes");

    assert!(e.open_scene("Assets/Scenes/Main.scene"));
    {
        let s = e.scene().borrow();
        assert_eq!(s.path, "Assets/Scenes/Main.scene");
        assert_eq!(s.objects().len(), 6);
        let cam = find_main_camera(&s).unwrap();
        assert_eq!(s.get(cam).unwrap().name, "Main Camera");
        let scripts: Vec<String> = s.iter::<ScriptComponent>().map(|(_, c)| c.script_type.clone()).collect();
        assert_eq!(scripts, ["FlyCamera", "Spinner", "Bobbing"]);
    }
    assert!(!e.scene_dirty());

    // Saving unchanged writes the same bytes.
    let main = root.join("Assets/Scenes/Main.scene");
    let before = std::fs::read_to_string(&main).unwrap();
    assert!(e.save_scene(""));
    assert_eq!(std::fs::read_to_string(&main).unwrap(), before);

    // Save as: the new path, the name from the file, known to the asset database.
    let go = e.scene().borrow_mut().create("Added", None);
    e.mark_scene_dirty();
    assert!(e.save_scene("Assets/Scenes/Copy.scene"));
    assert!(!e.scene_dirty());
    assert_eq!(e.scene().borrow().name, "Copy");
    let file: Json = serde_json::from_slice(&std::fs::read(root.join("Assets/Scenes/Copy.scene")).unwrap()).unwrap();
    assert_eq!(file["name"], "Copy");
    let active = e.loaded_scenes().into_iter().find(|s| s.handle == e.active_scene_handle()).unwrap();
    assert_eq!((active.name.as_str(), active.path.as_str()), ("Copy", "Assets/Scenes/Copy.scene"));
    assert!(!e.db().borrow().ref_from_path("Assets/Scenes/Copy.scene").is_empty());
    e.new_scene("Empty");
    assert!(e.scene().borrow().objects().is_empty() && e.scene().borrow().path.is_empty());
    assert!(e.open_scene("Assets/Scenes/Copy.scene"));
    assert_eq!(e.scene().borrow().get(go).map(|g| g.name.clone()).as_deref(), Some("Added"));
    assert!(!e.open_scene("Assets/Scenes/Missing.scene"));
    assert_eq!(e.scene().borrow().path, "Assets/Scenes/Copy.scene", "a failed open keeps the scene");

    e.build_default_scene();
    assert_eq!(e.scene().borrow().objects().len(), 6);
    assert_eq!(e.scene().borrow().iter::<ScriptComponent>().count(), 0);
    e.shutdown();
    assert!(!e.initialized());
}

#[test]
fn play_mode_physics_and_restore() {
    let tmp = tempfile::tempdir().unwrap();
    let root = project(tmp.path(), "EnginePlay");
    let e = engine(&root);
    assert!(e.open_scene("Assets/Scenes/Physics.scene"));
    let start = y_of(&e, "Ball 1");
    let saved = SceneSerializer::save(&e.scene().borrow_mut());

    assert!(e.enter_play());
    assert_eq!(e.state(), PlayState::Playing);
    assert!(!e.enter_play());
    assert!(e.physics().borrow().active() && e.physics_2d().borrow().active());
    assert_eq!(e.fixed_delta_time.get(), 0.02);
    for _ in 0..60 {
        e.tick(1.0 / 60.0);
    }
    assert_eq!(e.frame_count.get(), 60);
    assert!((e.time.get() - 1.0).abs() < 1e-3);
    assert!((e.fixed_time.get() - 1.0).abs() < 0.021, "{}", e.fixed_time.get());
    let fallen = y_of(&e, "Ball 1");
    assert!(fallen < start - 2.0, "the ball falls: {start} -> {fallen}");

    // Pause: ticks do nothing until a step is requested, which runs one fixed step.
    e.set_paused(true);
    assert_eq!(e.state(), PlayState::Paused);
    let (t, ft) = (e.time.get(), e.fixed_time.get());
    e.tick(1.0 / 60.0);
    assert_eq!((e.time.get(), e.fixed_time.get()), (t, ft));
    e.request_step();
    e.tick(1.0 / 60.0);
    assert!((e.fixed_time.get() - ft - 0.02).abs() < 1e-6);
    for scale in [0., 0.5, 1., 2.] {
        let before = e.fixed_time.get();
        e.time_scale.set(scale);
        e.request_step();
        e.tick(0.004);
        assert_eq!(e.fixed_time.get() - before, e.fixed_delta_time.get() as f64);
        assert_eq!(e.last_real_delta.get(), e.fixed_delta_time.get());
        assert_eq!(e.delta_time.get(), e.fixed_delta_time.get());
    }
    e.set_paused(false);

    // Time scale and the 0.1 s frame clamp.
    e.time_scale.set(0.5);
    e.tick(1.0);
    assert!((e.delta_time.get() - 0.05).abs() < 1e-6);
    assert!((e.last_real_delta.get() - 1.0).abs() < 1e-6);

    // Time.captureDeltaTime: every frame advances by exactly that much, whatever real time passed.
    e.time_scale.set(1.0);
    e.capture_delta_time.set(0.04);
    let t = e.time.get();
    e.tick(0.5);
    assert!((e.delta_time.get() - 0.04).abs() < 1e-6 && (e.time.get() - t - 0.04).abs() < 1e-6);
    // ScreenCapture: a relative path is the project's in the editor, the working directory's in a player.
    let abs = tmp.path().join("shot.png");
    e.request_screenshot("shots/a.png", 1);
    e.request_screenshot(&abs.to_string_lossy(), 1);
    let base = if e.is_editor() { root.clone() } else { std::env::current_dir().unwrap() };
    assert_eq!(e.take_screenshot_requests(), vec![base.join("shots/a.png"), abs]);
    assert!(e.take_screenshot_requests().is_empty());
    e.request_screenshot("left-over.png", 1);

    e.exit_play();
    assert_eq!(e.capture_delta_time.get(), 0.0, "recording settings end with play mode");
    assert!(e.take_screenshot_requests().is_empty());
    assert_eq!(e.state(), PlayState::Edit);
    assert!(!e.physics().borrow().active() && !e.physics_2d().borrow().active());
    assert_eq!(e.time_scale.get(), 1.0);
    assert_eq!(y_of(&e, "Ball 1"), start, "the edited scene comes back");
    assert_eq!(SceneSerializer::save(&e.scene().borrow_mut()), saved);
    assert_eq!(e.scene().borrow().path, "Assets/Scenes/Physics.scene");
    // Ticks in edit mode do nothing.
    e.tick(1.0 / 60.0);
    assert_eq!(y_of(&e, "Ball 1"), start);
}

#[test]
fn cloth_moves_bones_while_playing_and_stop_restores_them() {
    let tmp = tempfile::tempdir().unwrap();
    let root = project(tmp.path(), "EngineCloth");
    let e = engine(&root);
    e.new_scene("Hair");
    {
        let mut s = e.scene().borrow_mut();
        let mut parent = s.create("Head", None);
        let head = parent;
        let mut bones = Vec::new();
        for i in 0..4 {
            parent = s.create(&format!("Hair {i}"), Some(parent));
            s.transform_mut(parent).local_position =
                if i == 0 { Vec3::new(0.0, 3.0, 0.0) } else { Vec3::new(0.25, 0.0, 0.0) };
            bones.push(parent);
        }
        s.add(head, Cloth { root_bones: vec![bones[0]], restoration: 0.0, damping: 0.3, ..Cloth::default() });
    }
    assert!(e.save_scene("Assets/Scenes/Hair.scene"));
    let saved = SceneSerializer::save(&e.scene().borrow_mut());

    assert!(e.enter_play());
    for _ in 0..180 {
        e.tick(1.0 / 60.0);
    }
    assert!(y_of(&e, "Hair 3") < 2.35, "the hair hangs: {}", y_of(&e, "Hair 3"));
    // Paused: the simulated pose stays.
    e.set_paused(true);
    e.tick(1.0 / 60.0);
    assert!(y_of(&e, "Hair 3") < 2.35);
    e.set_paused(false);
    // Another scene load starts over from its pose.
    e.request_scene_load("Assets/Scenes/Hair.scene");
    e.tick(1.0 / 60.0);
    assert!(y_of(&e, "Hair 3") > 2.95, "{}", y_of(&e, "Hair 3"));
    for _ in 0..180 {
        e.tick(1.0 / 60.0);
    }
    assert!(y_of(&e, "Hair 3") < 2.35);
    e.exit_play();
    assert!(e.cloth().borrow().is_empty());
    assert_eq!(y_of(&e, "Hair 3"), 3.0);
    assert_eq!(SceneSerializer::save(&e.scene().borrow_mut()), saved);
}

#[test]
fn physics_2d_runs_in_fixed_steps() {
    let tmp = tempfile::tempdir().unwrap();
    let root = project(tmp.path(), "Engine2D");
    let e = engine(&root);
    e.new_scene("TwoD");
    {
        let mut s = e.scene().borrow_mut();
        let box2d = s.create("Box", None);
        s.transform_mut(box2d).local_position = Vec3::new(0.0, 5.0, 0.0);
        s.add(box2d, Rigidbody2D::default());
        s.add(box2d, BoxCollider2D::default());
    }
    e.settings_mut().gravity_2d = Vec2::new(0.0, -20.0);
    assert!(e.enter_play());
    for _ in 0..30 {
        e.tick(1.0 / 60.0);
    }
    let y = y_of(&e, "Box");
    // 0.5 s at 20 m/s^2: about 2.5 m.
    assert!(y < 3.2 && y > 1.8, "{y}");
    e.exit_play();
    assert_eq!(y_of(&e, "Box"), 5.0);
}

#[test]
fn pending_scene_loads() {
    let tmp = tempfile::tempdir().unwrap();
    let root = project(tmp.path(), "EngineLoad");
    let e = engine(&root);
    assert!(e.open_scene("Assets/Scenes/Physics.scene"));
    e.mark_scene_dirty();

    assert!(e.enter_play());
    e.tick(1.0 / 60.0);

    // A missing scene leaves the running one untouched.
    e.request_scene_load("Assets/Scenes/Nope.scene");
    e.tick(1.0 / 60.0);
    assert_eq!(e.scene().borrow().path, "Assets/Scenes/Physics.scene");
    assert!(e.scene().borrow().find_by_name("Crate 1").is_some());

    // Loaded at the end of the tick, with backslashes accepted; the systems restart on the new scene.
    e.request_scene_load("Assets\\Scenes\\Main.scene");
    e.tick(1.0 / 60.0);
    assert_eq!(e.scene().borrow().path, "Assets/Scenes/Main.scene");
    assert!(e.scene().borrow().find_by_name("Crate 1").is_none());
    assert_eq!(e.state(), PlayState::Playing);
    assert!(e.physics().borrow().active() && e.physics_2d().borrow().active());
    e.tick(1.0 / 60.0);

    // Stop returns to the scene that was edited.
    assert!(e.edit_scene_dirty());
    e.set_paused(true);
    assert!(e.edit_scene_dirty());
    e.exit_play();
    assert!(e.scene_dirty());
    assert_eq!(e.scene().borrow().path, "Assets/Scenes/Physics.scene");
    assert!(e.scene().borrow().find_by_name("Crate 1").is_some());

    // Edit mode: ticks do not run, so nothing is loaded (as in C++, the request waits for the next play session).
    e.request_scene_load("Assets/Scenes/Main.scene");
    e.tick(1.0 / 60.0);
    assert_eq!(e.scene().borrow().path, "Assets/Scenes/Physics.scene");
}

#[test]
fn player_prefs_and_project_settings() {
    let tmp = tempfile::tempdir().unwrap();
    let root = project(tmp.path(), "EnginePrefs");
    let unique = format!("ZEngineTest{}", std::process::id());
    {
        let e = engine(&root);
        e.settings_mut().company_name = "ZEngine/Tests".into(); // path characters are replaced
        e.settings_mut().product_name = unique.clone();
        e.settings_mut().fixed_timestep = 0.01;
        assert!(e.save_project_settings());
        let dir = e.persistent_data_path();
        assert!(dir.ends_with(Path::new("ZEngine_Tests").join(&unique)), "{}", dir.display());
        let _ = std::fs::remove_dir_all(&dir);
        e.prefs()["score"] = Json::from(42);
        e.prefs()["name"] = Json::from("Ada");
        assert!(e.save_prefs());
        assert!(dir.join("prefs.json").exists());
        // Dirty prefs are saved when play mode ends.
        assert!(e.enter_play());
        e.prefs()["score"] = Json::from(43);
        e.exit_play();
        e.shutdown();
    }
    let e = engine(&root);
    assert_eq!(e.settings().product_name, unique);
    assert_eq!(e.settings().fixed_timestep, 0.01);
    assert!(e.enter_play());
    assert_eq!(e.fixed_delta_time.get(), 0.01);
    e.exit_play();
    assert_eq!(e.prefs()["score"], 43);
    assert_eq!(e.prefs()["name"], "Ada");
    let dir = e.persistent_data_path();
    e.shutdown();
    let _ = std::fs::remove_dir_all(dir);
    let on_disk: ProjectSettings = ProjectSettings::from_json(
        &serde_json::from_str(&std::fs::read_to_string(root.join("ProjectSettings/ProjectSettings.json")).unwrap())
            .unwrap(),
    );
    assert_eq!(on_disk.company_name, "ZEngine/Tests");
}

#[test]
fn players_strip_editor_only_objects() {
    let tmp = tempfile::tempdir().unwrap();
    let root = project(tmp.path(), "EnginePlayer");
    {
        let mut s = Scene::new();
        let a = s.create("Tool", None);
        s.get_mut(a).unwrap().tag = "EditorOnly".into();
        s.create("Child", Some(a));
        s.create("Game", None);
        let text = serde_json::to_string_pretty(&SceneSerializer::save(&s)).unwrap();
        std::fs::write(root.join("Assets/Scenes/Tools.scene"), text).unwrap();
    }
    let editor = engine(&root);
    editor.db().borrow_mut().refresh();
    assert!(editor.open_scene("Assets/Scenes/Tools.scene"));
    assert_eq!(editor.scene().borrow().objects().len(), 3);
    drop(editor);

    let player = Engine::new();
    let cfg = EngineConfig {
        project_root: root.clone(),
        compile_scripts: false,
        audio: false,
        graphics: false,
        ..Default::default()
    };
    assert!(player.initialize(cfg));
    assert!(!player.is_editor());
    assert!(player.open_scene("Assets/Scenes/Tools.scene"));
    let s = player.scene().borrow();
    assert_eq!(s.objects().len(), 1);
    assert!(s.find_by_name("Game").is_some());
}

#[test]
fn particles_ui_documents_and_debug_lines() {
    let tmp = tempfile::tempdir().unwrap();
    let root = project(tmp.path(), "EngineFrame");
    std::fs::write(
        root.join("Assets/Hud.uxml"),
        r#"<ui:UXML xmlns:ui="UnityEngine.UIElements"><ui:VisualElement style="width: 100px; height: 50px; background-color: rgb(0, 255, 0);" /></ui:UXML>"#,
    )
    .unwrap();
    let e = engine(&root);
    let hud = e.db().borrow().ref_from_path("Assets/Hud.uxml");
    assert!(!hud.is_empty());
    e.new_scene("Frame");
    let doc = {
        let mut s = e.scene().borrow_mut();
        let fx = s.create("Fx", None);
        s.add(fx, ParticleSystem { rate: 100.0, ..Default::default() });
        let ui = s.create("Hud", None);
        s.add(ui, UIDocument { source_asset: hud, ..Default::default() }).unwrap()
    };
    e.screen_width.set(800);
    e.screen_height.set(600);
    assert!(e.enter_play());
    let builds = e.ui().borrow().build_count();
    for _ in 0..30 {
        e.tick(1.0 / 60.0);
    }
    {
        let s = e.scene().borrow();
        let (_, ps) = s.iter::<ParticleSystem>().next().unwrap();
        assert!(ps.playing && ps.particles.len() > 30, "{}", ps.particles.len());
    }
    // The tick lays the UI out for input when no view did.
    assert!(e.ui().borrow().build_count() > builds);
    assert!(e.ui().borrow().documents().panel_for(doc).is_some());
    let mut out = UiDrawData::default();
    e.build_ui(800, 600, &mut out);
    assert_eq!((out.width, out.height), (800, 600));
    assert!(out.vertices.iter().any(|v| v.color[1] > 0.99 && v.color[0] < 0.01));
    // A view built at the screen size since the last tick: the tick reuses it.
    let count = e.ui().borrow().build_count();
    e.tick(1.0 / 60.0);
    assert_eq!(e.ui().borrow().build_count(), count);

    // Debug lines live for their duration (zero: one frame).
    e.add_debug_line(Vec3::ZERO, Vec3::new(1.0, 0.0, 0.0), Color::rgba(1.0, 0.0, 0.0, 1.0), 0.05);
    e.add_debug_line(Vec3::ZERO, Vec3::new(0.0, 1.0, 0.0), Color::rgba(0.0, 1.0, 0.0, 1.0), 0.0);
    assert_eq!(e.debug_lines().len(), 2);
    e.tick(1.0 / 60.0);
    assert_eq!(e.debug_lines().len(), 1);
    for _ in 0..3 {
        e.tick(1.0 / 60.0);
    }
    assert!(e.debug_lines().is_empty());
    e.exit_play();
    // Particles come back as edited (the snapshot has no runtime particles).
    let s = e.scene().borrow();
    assert!(s.iter::<ParticleSystem>().next().unwrap().1.particles.is_empty());
}

#[test]
fn minimal_native_api_is_complete() {
    let api = minimal_native_api();
    assert_eq!(api.size as usize, size_of::<NativeApi>());
    let words = size_of::<NativeApi>() / size_of::<usize>();
    let p = (&raw const api).cast::<usize>();
    for i in 1..words {
        // SAFETY: the table is `words` pointer-sized slots.
        assert_ne!(unsafe { *p.add(i) }, 0, "slot {i}");
    }
    // Time functions read the current engine.
    let tmp = tempfile::tempdir().unwrap();
    let root = project(tmp.path(), "EngineNative");
    let e = engine(&root);
    e.time_scale.set(0.25);
    // SAFETY: plain functions of the table.
    unsafe {
        assert_eq!(api.time_get_scale.unwrap()(), 0.25);
        api.time_set_scale.unwrap()(2.0);
        api.quit.unwrap()();
        let mut wh = [0i32; 2];
        api.screen_size.unwrap()(wh.as_mut_ptr());
        assert_eq!(wh, [1280, 720]);
    }
    assert_eq!(e.time_scale.get(), 2.0);
    assert!(e.quit_requested.get());
}

#[test]
fn many_particle_systems_simulate_in_parallel() {
    let tmp = tempfile::tempdir().unwrap();
    let root = project(tmp.path(), "EngineParticles");
    let e = engine(&root);
    e.new_scene("Particles");
    let mut ids = Vec::new();
    {
        let mut s = e.scene().borrow_mut();
        for i in 0..16 {
            let go = s.create(&format!("PS{i}"), None);
            s.transform_mut(go).local_position = Vec3::new(i as f32 * 2.0, 0.0, 0.0);
            let ps = ParticleSystem {
                play_on_awake: true,
                rate: 60.0,
                lifetime_min: 2.0,
                lifetime_max: 2.0,
                speed_min: 1.0,
                speed_max: 1.0,
                ..Default::default()
            };
            ids.push(s.add(go, ps).unwrap());
        }
    }
    assert!(e.enter_play());
    for _ in 0..15 {
        e.tick(1.0 / 60.0);
    }
    {
        let s = e.scene().borrow();
        for (i, &id) in ids.iter().enumerate() {
            let ps = s.get_as::<ParticleSystem>(id).unwrap();
            assert!(!ps.particles.is_empty(), "system {i} did not emit");
            assert!(ps.particles.iter().any(|p| p.position.y > 0.05), "system {i} did not simulate");
        }
    }
    e.exit_play();
}

#[test]
fn multi_scene_additive_unload_and_dont_destroy_on_load() {
    let tmp = tempfile::tempdir().unwrap();
    let root = project(tmp.path(), "EngineMultiScene");
    let e = engine(&root);

    e.new_scene("Main");
    {
        let mut s = e.scene().borrow_mut();
        s.create("MainObj", None);
    }
    assert!(e.save_scene("Assets/Scenes/Main.scene"));

    e.new_scene("Sub");
    {
        let mut s = e.scene().borrow_mut();
        s.create("SubObj", None);
    }
    assert!(e.save_scene("Assets/Scenes/Sub.scene"));

    e.new_scene("Next");
    {
        let mut s = e.scene().borrow_mut();
        s.create("NextObj", None);
    }
    assert!(e.save_scene("Assets/Scenes/Next.scene"));

    assert!(e.open_scene("Assets/Scenes/Main.scene"));
    assert!(e.enter_play());

    let main_handle = e.active_scene_handle();
    assert_eq!(e.loaded_scenes().len(), 1);

    e.request_scene_load_additive("Assets/Scenes/Sub.scene");
    e.tick(1.0 / 60.0);
    let scenes = e.loaded_scenes();
    assert_eq!(scenes.len(), 2);
    assert_eq!(e.active_scene_handle(), main_handle);
    {
        let s = e.scene().borrow();
        assert!(s.find_by_name("MainObj").is_some());
        assert!(s.find_by_name("SubObj").is_some());
    }

    let sub_handle = scenes[1].handle;
    assert!(e.set_active_scene(sub_handle));
    assert_eq!(e.active_scene_handle(), sub_handle);
    assert_eq!(e.scene().borrow().path, "Assets/Scenes/Sub.scene");

    e.request_scene_unload("Assets/Scenes/Sub.scene");
    e.tick(1.0 / 60.0);
    assert_eq!(e.loaded_scenes().len(), 1);
    assert_eq!(e.active_scene_handle(), main_handle);
    {
        let s = e.scene().borrow();
        assert!(s.find_by_name("MainObj").is_some());
        assert!(s.find_by_name("SubObj").is_none());
    }

    // Mark MainObj (and a child) DontDestroyOnLoad and load Next in Single mode.
    {
        let mut s = e.scene().borrow_mut();
        let main_obj = s.find_by_name("MainObj").unwrap();
        let child = s.create("MainChild", Some(main_obj));
        s.set_dont_destroy_on_load(child);
    }
    e.request_scene_load("Assets/Scenes/Next.scene");
    e.tick(1.0 / 60.0);
    assert_eq!(e.loaded_scenes().len(), 1);
    assert_eq!(e.scene().borrow().path, "Assets/Scenes/Next.scene");
    {
        let s = e.scene().borrow();
        assert!(s.find_by_name("MainObj").is_some());
        assert!(s.find_by_name("MainChild").is_some());
        assert!(s.find_by_name("NextObj").is_some());
    }

    e.exit_play();
    assert_eq!(e.loaded_scenes().len(), 1);
    assert_eq!(e.scene().borrow().path, "Assets/Scenes/Main.scene");
}

#[test]
fn world_streamer_loads_and_unloads_chunk_scenes_by_distance() {
    use zengine_scene::components::{Camera, StreamingChunk, WorldStreamer};
    let tmp = tempfile::tempdir().unwrap();
    let root = project(tmp.path(), "EngineStreaming");
    let e = engine(&root);

    // Save two additive chunk scenes on disk.
    e.new_scene("ChunkA");
    e.scene().borrow_mut().create("ChunkAObj", None);
    assert!(e.save_scene("Assets/Scenes/ChunkA.scene"));

    e.new_scene("ChunkB");
    e.scene().borrow_mut().create("ChunkBObj", None);
    assert!(e.save_scene("Assets/Scenes/ChunkB.scene"));

    // Build main scene with a camera and WorldStreamer.
    e.new_scene("World");
    let cam_go = {
        let mut s = e.scene().borrow_mut();
        let disabled = s.create("Disabled Camera", None);
        let id = s.add_component(disabled, "Camera").unwrap();
        s.component_mut(id).unwrap().enabled = false;
        s.set_position(disabled, Vec3::new(200., 0., 0.));
        let cam = s.create("Main Camera", None);
        s.add(cam, Camera::default());
        let st_go = s.create("Streamer", None);
        let mut ws = WorldStreamer::default();
        ws.max_loads_per_tick = 1;
        ws.max_unloads_per_tick = 1;
        ws.default_load_distance = 30.0;
        ws.default_unload_distance = 50.0;
        ws.add_chunk(StreamingChunk {
            name: "A".into(),
            scene_path: "Assets/Scenes/ChunkA.scene".into(),
            center: Vec3::new(0.0, 0.0, 0.0),
            extents: Vec3::new(5.0, 5.0, 5.0),
            load_distance: 30.0,
            unload_distance: 50.0,
            ..Default::default()
        });
        ws.add_chunk(StreamingChunk {
            name: "B".into(),
            scene_path: "Assets/Scenes/ChunkB.scene".into(),
            center: Vec3::new(200.0, 0.0, 0.0),
            extents: Vec3::new(5.0, 5.0, 5.0),
            load_distance: 30.0,
            unload_distance: 50.0,
            ..Default::default()
        });
        s.add(st_go, ws);
        cam
    };
    assert!(e.save_scene("Assets/Scenes/World.scene"));

    assert!(e.enter_play());
    // A failed attempt must be retried without moving the camera.
    let path = root.join("Assets/Scenes/ChunkA.scene");
    let temp = root.join("Temp/ChunkA.scene");
    std::fs::create_dir_all(temp.parent().unwrap()).unwrap();
    std::fs::rename(&path, &temp).unwrap();
    e.tick(1.0 / 60.0);
    assert_eq!(e.loaded_scenes().len(), 1);
    std::fs::rename(&temp, &path).unwrap();
    // Camera at origin: ChunkA loads, ChunkB stays unloaded.
    e.tick(1.0 / 60.0);
    {
        let s = e.scene().borrow();
        assert!(s.find_by_name("ChunkAObj").is_some(), "ChunkA should load near origin");
        assert!(s.find_by_name("ChunkBObj").is_none(), "ChunkB should stay unloaded");
    }

    // Move camera into ChunkA's hysteresis zone (dist = 40, between load=30 and unload=50): stays loaded.
    e.scene().borrow_mut().set_position(cam_go, Vec3::new(45.0, 0.0, 0.0));
    e.scene().borrow_mut().update_world_matrices();
    e.tick(1.0 / 60.0);
    assert!(e.scene().borrow().find_by_name("ChunkAObj").is_some(), "ChunkA should remain loaded in hysteresis zone");

    // Move camera to ChunkB: ChunkA unloads and ChunkB loads.
    e.scene().borrow_mut().set_position(cam_go, Vec3::new(200.0, 0.0, 0.0));
    e.scene().borrow_mut().update_world_matrices();
    e.tick(1.0 / 60.0);
    {
        let s = e.scene().borrow();
        assert!(s.find_by_name("ChunkAObj").is_none(), "ChunkA should unload when far");
        assert!(s.find_by_name("ChunkBObj").is_some(), "ChunkB should load when near");
    }

    e.exit_play();
}

#[test]
fn world_streamer_hlod_swap_and_async_chunk_streaming() {
    use zengine_scene::components::{Camera, StreamingChunk, WorldStreamer};
    let tmp = tempfile::tempdir().unwrap();
    let root = project(tmp.path(), "EngineHlodAsync");
    let e = engine(&root);

    e.new_scene("Detail");
    e.scene().borrow_mut().create("DetailBuilding", None);
    assert!(e.save_scene("Assets/Scenes/TileDetail.scene"));

    e.new_scene("Hlod");
    e.scene().borrow_mut().create("HlodProxy", None);
    assert!(e.save_scene("Assets/Scenes/TileHlod.scene"));

    e.new_scene("Main");
    let cam_go = {
        let mut s = e.scene().borrow_mut();
        let cam = s.create("Main Camera", None);
        s.add(cam, Camera::default());
        s.set_position(cam, Vec3::new(150.0, 0.0, 0.0));
        let st_go = s.create("Streamer", None);
        let mut ws = WorldStreamer::default();
        ws.max_loads_per_tick = 2;
        ws.max_unloads_per_tick = 2;
        ws.async_loading = true;
        ws.add_chunk(StreamingChunk {
            name: "Tile0".into(),
            scene_path: "Assets/Scenes/TileDetail.scene".into(),
            center: Vec3::ZERO,
            extents: Vec3::new(10.0, 10.0, 10.0),
            load_distance: 40.0,
            unload_distance: 60.0,
            hlod_scene_path: "Assets/Scenes/TileHlod.scene".into(),
            hlod_load_distance: 200.0,
            hlod_unload_distance: 240.0,
        });
        s.add(st_go, ws);
        cam
    };
    assert!(e.save_scene("Assets/Scenes/Main.scene"));
    assert!(e.enter_play());

    let poll_until_idle = |eng: &Engine| {
        for _ in 0..200 {
            eng.tick(1.0 / 60.0);
            if eng.pending_async_chunk_count() == 0 {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        assert_eq!(eng.pending_async_chunk_count(), 0, "async chunk load timed out");
    };

    // At x=150 (dist=140): HLOD proxy streams in asynchronously, detail stays unloaded.
    poll_until_idle(&e);
    {
        let s = e.scene().borrow();
        assert!(s.find_by_name("HlodProxy").is_some(), "HLOD proxy should load at mid distance");
        assert!(s.find_by_name("DetailBuilding").is_none(), "detail chunk should stay unloaded at mid distance");
    }

    // Move close (x=20, dist=10): detail streams in asynchronously and swaps out HLOD on commit (never duplicates).
    e.scene().borrow_mut().set_position(cam_go, Vec3::new(20.0, 0.0, 0.0));
    e.scene().borrow_mut().update_world_matrices();
    poll_until_idle(&e);
    {
        let s = e.scene().borrow();
        assert!(s.find_by_name("DetailBuilding").is_some(), "detail chunk should load up close");
        assert!(s.find_by_name("HlodProxy").is_none(), "HLOD proxy must unload once detail commits");
    }

    // Move back to mid distance (x=150): detail unloads and HLOD swaps back in.
    e.scene().borrow_mut().set_position(cam_go, Vec3::new(150.0, 0.0, 0.0));
    e.scene().borrow_mut().update_world_matrices();
    poll_until_idle(&e);
    {
        let s = e.scene().borrow();
        assert!(s.find_by_name("DetailBuilding").is_none(), "detail chunk should unload at mid distance");
        assert!(s.find_by_name("HlodProxy").is_some(), "HLOD proxy should swap back in at mid distance");
    }

    // Move beyond HLOD range (x=300): both unloaded.
    e.scene().borrow_mut().set_position(cam_go, Vec3::new(300.0, 0.0, 0.0));
    e.scene().borrow_mut().update_world_matrices();
    poll_until_idle(&e);
    {
        let s = e.scene().borrow();
        assert!(s.find_by_name("DetailBuilding").is_none());
        assert!(s.find_by_name("HlodProxy").is_none());
    }
    e.exit_play();
}

#[test]
fn floating_origin_rebases_at_100km_preserving_precision_and_physics_velocity() {
    use zengine_scene::components::{BoxCollider, Camera, Rigidbody, StreamingChunk, WorldStreamer};
    let tmp = tempfile::tempdir().unwrap();
    let root = project(tmp.path(), "EngineFloatingOrigin");
    let e = engine(&root);

    // Save a distant chunk authored at world x = 100_000.0.
    e.new_scene("FarChunk");
    {
        let mut s = e.scene().borrow_mut();
        let beacon = s.create("FarBeacon", None);
        s.transform_mut(beacon).local_position = Vec3::new(100_000.25, 2.0, 0.0);
    }
    assert!(e.save_scene("Assets/Scenes/FarChunk.scene"));

    e.new_scene("World");
    let (cam_go, body_go) = {
        let mut s = e.scene().borrow_mut();
        let cam = s.create("Main Camera", None);
        s.add(cam, Camera::default());
        let body = s.create("Ship", None);
        s.transform_mut(body).local_position = Vec3::new(10.0, 5.0, 0.0);
        s.add(body, Rigidbody { use_gravity: false, ..Default::default() });
        s.add(body, BoxCollider::default());
        let st_go = s.create("Streamer", None);
        let mut ws = WorldStreamer::default();
        ws.origin_shift_threshold = 2000.0;
        ws.add_chunk(StreamingChunk {
            name: "Far".into(),
            scene_path: "Assets/Scenes/FarChunk.scene".into(),
            center: Vec3::new(100_000.0, 0.0, 0.0),
            extents: Vec3::new(50.0, 50.0, 50.0),
            load_distance: 200.0,
            unload_distance: 300.0,
            ..Default::default()
        });
        s.add(st_go, ws);
        (cam, body)
    };
    assert!(e.save_scene("Assets/Scenes/World.scene"));
    assert!(e.enter_play());

    // Give the dynamic rigidbody forward velocity before rebasing.
    e.physics().borrow_mut().set_velocity(body_go, Vec3::new(25.0, 0.0, 0.0));
    e.tick(1.0 / 60.0);

    // Traverse 100 km in 40 hops of 2500 m (> 2000 m origin_shift_threshold).
    for _ in 0..40 {
        {
            let mut s = e.scene().borrow_mut();
            let cur = s.transform(cam_go).local_position;
            s.transform_mut(cam_go).local_position = cur + Vec3::new(2500.0, 0.0, 0.0);
            s.update_world_matrices();
        }
        e.tick(1.0 / 60.0);
    }

    let (origin, cam_local, beacon_local, vel) = {
        let s = e.scene().borrow();
        let origin = s.world_origin();
        let cam_local = s.transform(cam_go).local_position;
        let beacon_go = s.find_by_name("FarBeacon").expect("FarChunk should stream in at 100 km");
        let beacon_local = s.transform(beacon_go).local_position;
        let vel = e.physics().borrow().velocity(body_go).unwrap_or(Vec3::ZERO);
        (origin, cam_local, beacon_local, vel)
    };
    assert!((origin[0] - 100_000.0).abs() < 1e-3, "world_origin.x should reach 100_000, got {origin:?}");
    assert!(cam_local.length() < 1e-3, "rebased camera should stay near local zero, got {cam_local:?}");
    assert!(
        (beacon_local.x - 0.25).abs() < 1e-3 && (beacon_local.y - 2.0).abs() < 1e-3,
        "streamed chunk at 100 km must be shifted into local space with sub-mm precision, got {beacon_local:?}"
    );
    assert!(
        (vel.x - 25.0).abs() < 1.0,
        "dynamic rigidbody velocity must be preserved across 40 floating-origin rebases, got {vel:?}"
    );
    e.exit_play();
}

#[test]
fn play_on_awake_only_starts_new_particle_systems() {
    let tmp = tempfile::tempdir().unwrap();
    let root = project(tmp.path(), "RuntimeEffects");
    let e = engine(&root);
    for name in ["Old", "New"] {
        e.new_scene(name);
        let mut scene = e.scene().borrow_mut();
        let host = scene.create(name, None);
        scene.add(host, ParticleSystem { play_on_awake: true, rate: 100., ..Default::default() });
        drop(scene);
        assert!(e.save_scene(&format!("Assets/Scenes/{name}.scene")));
    }
    assert!(e.open_scene("Assets/Scenes/Old.scene"));
    assert!(e.enter_play());
    e.tick(0.1);
    let old = e.scene().borrow().iter::<ParticleSystem>().next().unwrap().0;
    let before = e.scene().borrow().get_as::<ParticleSystem>(old).unwrap().particles.len();
    assert!(before > 0);
    e.request_scene_load_additive("Assets/Scenes/New.scene");
    e.tick(0.01);
    {
        let scene = e.scene().borrow();
        assert_eq!(scene.iter::<ParticleSystem>().filter(|(_, ps)| ps.playing).count(), 2);
        assert!(scene.get_as::<ParticleSystem>(old).unwrap().particles.len() >= before);
    }
    e.request_scene_load("Assets/Scenes/New.scene");
    e.tick(0.01);
    assert_eq!(e.scene().borrow().iter::<ParticleSystem>().filter(|(_, ps)| ps.playing).count(), 1);
    e.exit_play();
}

/// Compare steady-state ECS dispatch choices on the same thread, world and input.
#[test]
#[ignore = "timing probe, run without other builds"]
fn ecs_transform_dispatch_times() {
    use zengine_ecs::{EcsWorld, LocalTransform};
    for n in [64, 1024, 10_000] {
        let mut world = EcsWorld::new("Dispatch");
        let b = world.builtin();
        let entities: Vec<_> = (0..n).map(|_| world.create_entity(&[b.local_transform, b.local_to_world])).collect();
        world.update_transforms_incremental();
        for moving in [false, true] {
            let mut timings: [Vec<u128>; 3] = std::array::from_fn(|_| Vec::new());
            for i in 0..330 {
                for j in 0..3 {
                    let k = (i + j) % 3;
                    if moving {
                        for &e in &entities {
                            world.set_component(
                                e,
                                b.local_transform,
                                LocalTransform::from_position(Vec3::new(i as f32, j as f32, 0.)),
                            );
                        }
                    }
                    let start = std::time::Instant::now();
                    match k {
                        0 => world.update_transforms_incremental(),
                        1 => std::thread::scope(|s| {
                            s.spawn(|| world.update_transforms_incremental());
                        }),
                        _ => world.update_transforms_overlapping(|| {}),
                    }
                    if i >= 30 {
                        timings[k].push(start.elapsed().as_nanos());
                    }
                }
            }
            for (method, mut samples) in ["inline", "spawn", "auto"].into_iter().zip(timings) {
                samples.sort_unstable();
                println!("ecs n={n}, moving={moving}, {method} ns median={} p99={}", samples[150], samples[296]);
            }
        }
    }
}

#[test]
#[ignore = "timing probe, run without other builds"]
fn nav_agent_path_length_times() {
    use zengine_scene::components::NavMeshAgent;
    let mut agents = vec![NavMeshAgent { has_destination: true, corner: 1, ..Default::default() }; 10_000];
    for a in &mut agents {
        a.replace_corners((0..64).map(|i| Vec3::new(i as f32, (i % 3) as f32, 0.)).collect());
    }
    for cached in [false, true] {
        let mut samples = Vec::new();
        for _ in 0..101 {
            let start = std::time::Instant::now();
            let total: f32 = std::hint::black_box(&agents)
                .iter()
                .map(|a| {
                    if cached {
                        a.remaining_distance()
                    } else {
                        let c = &a.corners[a.corner as usize..];
                        c.array_windows().fold((c[0] - a.next_position).length(), |s, &[p, q]| s + (q - p).length())
                    }
                })
                .sum();
            std::hint::black_box(total);
            samples.push(start.elapsed().as_nanos());
        }
        samples.sort_unstable();
        println!("nav 10000 x 64 cached={cached} ns median={} p99={}", samples[50], samples[99]);
    }
}

#[test]
fn no_audio_cannot_start_output_via_script_playback() {
    let tmp = tempfile::tempdir().unwrap();
    let e = engine(&project(tmp.path(), "NoAudio"));
    e.new_scene("Silent");
    let id = {
        let mut s = e.scene().borrow_mut();
        let go = s.create("Speaker", None);
        let id = s.add_component(go, "AudioSource").unwrap();
        s.get_as_mut::<zengine_scene::components::AudioSource>(id).unwrap().clip = "Assets/tone.wav".into();
        id
    };
    // A headless output is always available, even on CI without a sound card.
    e.audio().borrow_mut().set_headless(true);
    assert!(e.enter_play());
    {
        let mut audio = e.audio().borrow_mut();
        assert!(!audio.play(&e.scene().borrow(), &e.db().borrow(), id));
        assert!(!audio.ensure_started());
        assert_eq!(audio.sample_rate(), 0);
    }
    e.exit_play();
}
