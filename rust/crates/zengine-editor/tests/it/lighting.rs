//! Lighting > Generate Lighting: the scene's probe volumes and the lightmaps of its static objects are baked on
//! background threads, each pass is written next to the scene and the scene points at it; Clear Baked Data unhooks
//! it.

use zengine_editor::app::{Args, EditorApp};
use zengine_editor::gui;
use zengine_math::{Vec2, Vec3};
use zengine_render::Renderer;
use zengine_scene::components::ProbeVolume;
use zengine_scene::static_flags;

const SIZE: Vec2 = Vec2 { x: 1280.0, y: 800.0 };

fn open_app(dir: &std::path::Path) -> Option<EditorApp> {
    let renderer = match Renderer::headless() {
        Ok(r) => r,
        Err(e) if std::env::var_os("CI").is_some() => {
            eprintln!("skipped: {e}");
            return None;
        }
        Err(e) => panic!("{e}"),
    };
    zengine_editor::platform::set_thread_user_data_dir(Some(dir.join("user")));
    gui::reset();
    gui::use_local_clipboard(true);
    let root = dir.join("Proj");
    assert!(zengine_engine::create_project_on_disk(&root, "Proj"));
    let mut app = zengine_editor::new_app(Args::default());
    app.ephemeral = true;
    app.shortcuts.dir = Some(dir.join("Shortcuts"));
    app.register_commands();
    assert!(app.open_project(&root));
    app.renderer = Some(renderer);
    Some(app)
}

fn frames(app: &mut EditorApp, n: usize) {
    for _ in 0..n {
        app.frame(1.0 / 60.0, SIZE);
        app.render_views();
        app.frame_counter += 1;
    }
}

#[test]
fn generate_lighting_bakes_probe_volumes_next_to_the_scene() {
    let dir = tempfile::tempdir().unwrap();
    let Some(mut app) = open_app(dir.path()) else { return };
    frames(&mut app, 2);
    assert_eq!(app.scene().path, "Assets/Scenes/Main.scene");
    // Without static objects or a probe volume nothing is baked.
    app.generate_lighting();
    assert!(app.views.lighting_window.job.is_none());

    let volume = {
        let mut s = app.scene_mut();
        for go in s.objects().to_vec() {
            s.get_mut(go).unwrap().static_flags |= static_flags::CONTRIBUTE_GI;
        }
        let v = s.create("Probes", None);
        let id = s.add_component(v, "ProbeVolume").unwrap();
        let pv = s.get_as_mut::<ProbeVolume>(id).unwrap();
        pv.size = Vec3::new(6.0, 3.0, 6.0);
        pv.spacing = 2.0;
        v
    };
    app.views.lighting_window.settings.probe_samples = 64;
    app.views.lighting_window.settings.lightmap_samples = 16;
    app.views.lighting_window.settings.texels_per_unit = 2.0;
    app.generate_lighting();
    assert!(app.views.lighting_window.job.is_some());
    app.views.lighting_window.job.as_mut().unwrap().wait();
    app.poll_lighting_bake();
    let r = app.scene().settings.lighting_data.clone();
    assert!(!r.is_empty(), "the scene points at its baked lighting");
    let file = app.project_root.join("Assets/Scenes/Main/LightingData.lighting");
    let text = std::fs::read_to_string(&file).expect("written next to the scene");
    let data = zengine_gi::LightingData::from_json(&serde_json::from_str(&text).unwrap()).unwrap();
    assert_eq!(data.probe_grids[0].counts, [4, 3, 4]);
    assert_eq!(data.probe_grids[0].object, volume, "the grid names its volume (normalBias stays live)");
    // The template's static meshes got lightmaps.
    assert!(!data.lightmaps.is_empty() && !data.renderers.is_empty());
    assert_eq!(app.lighting_bake_status(), "Done");
    frames(&mut app, 2); // the views draw with the baked probes

    app.clear_baked_lighting();
    assert!(app.scene().settings.lighting_data.is_empty());
    app.shutdown();
}
