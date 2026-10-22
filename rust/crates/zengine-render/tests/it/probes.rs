//! Reflection probes (FR-GFX-09): a mirror floor reflects a red wall only when a probe captured the wall (the sky
//! is black and screen-space reflections are off); baked probes see only Reflection Probe Static objects.

use std::sync::Arc;

use zengine_assets::{AssetDatabase, Material};
use zengine_math::{Color, DEG2RAD, Mat4, Vec3};
use zengine_render::{Renderer, ViewParams};
use zengine_scene::components::{MeshRenderer, ProbeRefresh, ReflectionProbe, register_builtin_components};
use zengine_scene::{Scene, static_flags};

const W: u32 = 96;
const H: u32 = 64;

fn renderer() -> Option<Renderer> {
    match Renderer::headless() {
        Ok(r) => Some(r),
        Err(e) if std::env::var_os("CI").is_some() => {
            eprintln!("skipped: {e}");
            None
        }
        Err(e) => panic!("{e}"),
    }
}

fn object(scene: &mut Scene, mesh: &str, material: &str, pos: Vec3, scale: Vec3) -> u32 {
    let go = scene.create("Object", None);
    {
        let mut t = scene.transform_mut(go);
        t.local_position = pos;
        t.local_scale = scale;
    }
    let id = scene.add_component(go, "MeshRenderer").unwrap();
    let mr = scene.get_as_mut::<MeshRenderer>(id).unwrap();
    mr.mesh = mesh.into();
    mr.material = material.into();
    go
}

/// Red pixels in the bottom rows (the floor in front of the camera).
fn red_floor(px: &[u8]) -> usize {
    (H as usize * 3 / 4..H as usize)
        .flat_map(|y| (0..W as usize).map(move |x| (y * W as usize + x) * 4))
        .filter(|&i| px[i] as i32 > 50 && px[i] as i32 > 3 * px[i + 1] as i32 + 10)
        .count()
}

#[test]
fn probes_reflect_what_they_captured() {
    register_builtin_components();
    let Some(mut r) = renderer() else { return };
    let mut db = AssetDatabase::new();
    let mirror = Material { color: Color::WHITE, metallic: 1.0, roughness: 0.0, ..Default::default() };
    let glow = Material {
        shader: "Unlit".into(),
        color: Color::BLACK,
        emission: Color::rgba(1.0, 0.0, 0.0, 1.0),
        ..Default::default()
    };
    db.register_transient_material("test:mirror", Some(Arc::new(mirror)));
    db.register_transient_material("test:glow", Some(Arc::new(glow)));
    let mut scene = Scene::new();
    scene.settings.ambient = Color::BLACK;
    scene.settings.sky_top = Color::BLACK;
    scene.settings.sky_horizon = Color::BLACK;
    scene.settings.sky_ground = Color::BLACK;
    object(&mut scene, "builtin:Plane", "test:mirror", Vec3::ZERO, Vec3::new(2.0, 1.0, 2.0));
    // A tall red wall far ahead: the near floor at the bottom of the image would mirror it.
    let wall = object(&mut scene, "builtin:Cube", "test:glow", Vec3::new(8.0, 3.0, 0.0), Vec3::new(0.5, 20.0, 12.0));
    let eye = Vec3::new(-3.0, 1.0, 0.0);
    let vp = ViewParams {
        camera_pos: eye,
        view: Mat4::look_at_lh(eye, Vec3::new(1.0, 0.0, 0.0), Vec3::UP),
        proj: Mat4::perspective_fov_lh(60.0 * DEG2RAD, W as f32 / H as f32, 0.1, 100.0),
        clear_color: Color::BLACK,
        use_skybox: false,
        draw_debug_lines: false,
        shadows: false,
        ..Default::default()
    };
    let mut rt = r.create_render_target(W, H);
    let mut floor = |r: &mut Renderer, db: &mut AssetDatabase, scene: &mut Scene| {
        r.render_scene(db, scene, &vp, &mut rt);
        red_floor(&r.readback_rgba(&rt).unwrap())
    };
    let without = floor(&mut r, &mut db, &mut scene);
    assert_eq!(without, 0, "the sky is black: nothing red on the floor");

    // A realtime probe over the floor captures the wall: the mirror shows it.
    let probe_go = scene.create("Probe", None);
    scene.transform_mut(probe_go).local_position = Vec3::new(0.0, 1.0, 0.0);
    let pid = scene.add_component(probe_go, "ReflectionProbe").unwrap();
    {
        let p = scene.get_as_mut::<ReflectionProbe>(pid).unwrap();
        p.refresh = ProbeRefresh::OnAwake as i32;
        p.size = Vec3::new(30.0, 10.0, 30.0);
        p.resolution = 64;
        p.solid_background = true;
        p.background = Color::BLACK;
    }
    let realtime = floor(&mut r, &mut db, &mut scene);
    assert!(realtime > 50, "red floor pixels with a probe: {realtime}");

    // Baked: only Reflection Probe Static objects; the wall is not one yet.
    scene.get_as_mut::<ReflectionProbe>(pid).unwrap().refresh = ProbeRefresh::Baked as i32;
    assert_eq!(floor(&mut r, &mut db, &mut scene), 0, "the baked probe leaves the dynamic wall out");
    scene.get_mut(wall).unwrap().static_flags = static_flags::REFLECTION_PROBE;
    assert_eq!(floor(&mut r, &mut db, &mut scene), 0, "baked cubemaps stay until they are baked again");
    r.bake_reflection_probes();
    assert!(floor(&mut r, &mut db, &mut scene) > 50, "baked again with the static wall");

    // Outside the probe's box the sky (black) is reflected again.
    scene.get_as_mut::<ReflectionProbe>(pid).unwrap().center = Vec3::new(40.0, 0.0, 0.0);
    assert_eq!(floor(&mut r, &mut db, &mut scene), 0);
}
