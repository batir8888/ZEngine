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

#[test]
fn baked_light_probes_light_what_is_inside_them() {
    use zengine_gi::{LightingData, ProbeGrid};
    use zengine_math::Aabb;
    register_builtin_components();
    let Some(mut r) = renderer() else { return };
    // A project with baked lighting: red ambient light in a box around the origin.
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("Assets")).unwrap();
    let red = [1.0f32, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0];
    let data = LightingData {
        probe_grids: vec![ProbeGrid {
            object: 0,
            bounds: Aabb { min: Vec3::new(-2.0, -2.0, -2.0), max: Vec3::new(2.0, 2.0, 2.0) },
            counts: [2, 2, 2],
            probes: vec![red; 8],
        }],
        ..Default::default()
    };
    std::fs::write(dir.path().join("Assets/Main.lighting"), data.to_json().to_string()).unwrap();
    let mut db = AssetDatabase::new();
    db.set_project_root(dir.path());
    db.refresh();
    let lighting = db.ref_from_path("Assets/Main.lighting");
    assert!(!lighting.is_empty());
    db.register_transient_material(
        "test:white",
        Some(Arc::new(Material { color: Color::WHITE, ..Default::default() })),
    );

    let mut scene = Scene::new();
    scene.settings.ambient = Color::rgba(0.5, 0.5, 0.5, 1.0);
    // Two white cubes: one inside the probes' box, one far outside; no lights, only ambient light.
    object(&mut scene, "builtin:Cube", "test:white", Vec3::new(-0.5, 0.0, 0.0), Vec3::new(0.8, 0.8, 0.8));
    object(&mut scene, "builtin:Cube", "test:white", Vec3::new(8.0, 0.0, 6.0), Vec3::new(3.0, 3.0, 3.0));
    let eye = Vec3::new(0.0, 0.0, -6.0);
    let vp = ViewParams {
        camera_pos: eye,
        view: Mat4::look_at_lh(eye, Vec3::new(1.5, 0.0, 0.0), Vec3::UP),
        proj: Mat4::perspective_fov_lh(70.0 * DEG2RAD, W as f32 / H as f32, 0.1, 100.0),
        clear_color: Color::BLACK,
        use_skybox: false,
        draw_debug_lines: false,
        shadows: false,
        ..Default::default()
    };
    let mut rt = r.create_render_target(W, H);
    let mut shot = |r: &mut Renderer, db: &mut AssetDatabase, scene: &mut Scene| {
        r.render_scene(db, scene, &vp, &mut rt);
        r.readback_rgba(&rt).unwrap()
    };
    let at = |px: &[u8], x: f32, y: f32| {
        let (cx, cy) = ((x * W as f32) as usize, (y * H as f32) as usize);
        let i = (cy * W as usize + cx) * 4;
        [px[i], px[i + 1], px[i + 2]]
    };
    let grey = shot(&mut r, &mut db, &mut scene);
    let (inside, outside) = (at(&grey, 0.33, 0.5), at(&grey, 0.85, 0.5));
    assert!(inside[0] > 40 && (inside[0] as i32 - inside[1] as i32).abs() < 8, "unbaked: grey {inside:?}");
    scene.settings.lighting_data = lighting;
    let baked = shot(&mut r, &mut db, &mut scene);
    let (inside, far) = (at(&baked, 0.33, 0.5), at(&baked, 0.85, 0.5));
    // Red ambient light (the grey sky still shows in the specular reflection).
    assert!(inside[0] > 100 && inside[0] as i32 > 4 * inside[1] as i32, "inside the probes: red {inside:?}");
    assert_eq!(far, outside, "outside the probes' box nothing changes");
}

/// A grid of 2 x 2 x 2 probes giving `rgb` from all directions.
fn solid_grid(min: Vec3, max: Vec3, rgb: [f32; 3]) -> zengine_gi::ProbeGrid {
    let [r, g, b] = rgb;
    zengine_gi::ProbeGrid {
        object: 0,
        bounds: zengine_math::Aabb { min, max },
        counts: [2, 2, 2],
        probes: vec![[r, 0.0, 0.0, 0.0, g, 0.0, 0.0, 0.0, b, 0.0, 0.0, 0.0]; 8],
    }
}

/// A scene without ambient light whose baked lighting is `grids`, in a project of its own.
fn scene_with_grids(grids: Vec<zengine_gi::ProbeGrid>) -> (tempfile::TempDir, AssetDatabase, Scene) {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("Assets")).unwrap();
    let data = zengine_gi::LightingData { probe_grids: grids, ..Default::default() };
    std::fs::write(dir.path().join("Assets/Main.lighting"), data.to_json().to_string()).unwrap();
    let mut db = AssetDatabase::new();
    db.set_project_root(dir.path());
    db.refresh();
    db.register_transient_material(
        "test:white",
        Some(Arc::new(Material { color: Color::WHITE, ..Default::default() })),
    );
    let mut scene = Scene::new();
    scene.settings.ambient = Color::BLACK;
    scene.settings.lighting_data = db.ref_from_path("Assets/Main.lighting");
    (dir, db, scene)
}

fn probe_shot(r: &mut Renderer, db: &mut AssetDatabase, scene: &mut Scene, eye: Vec3, target: Vec3) -> Vec<u8> {
    let vp = ViewParams {
        camera_pos: eye,
        view: Mat4::look_at_lh(eye, target, Vec3::UP),
        proj: Mat4::perspective_fov_lh(70.0 * DEG2RAD, W as f32 / H as f32, 0.1, 100.0),
        clear_color: Color::BLACK,
        use_skybox: false,
        draw_debug_lines: false,
        shadows: false,
        ..Default::default()
    };
    let mut rt = r.create_render_target(W, H);
    r.render_scene(db, scene, &vp, &mut rt);
    r.readback_rgba(&rt).unwrap()
}

fn pixel(px: &[u8], x: f32, y: f32) -> [u8; 3] {
    let i = ((y * H as f32) as usize * W as usize + (x * W as f32) as usize) * 4;
    [px[i], px[i + 1], px[i + 2]]
}

#[test]
fn each_pixel_takes_its_light_from_the_probes_around_it() {
    register_builtin_components();
    let Some(mut r) = renderer() else { return };
    let (_dir, mut db, mut scene) = scene_with_grids(vec![
        solid_grid(Vec3::new(-6.0, -2.0, -2.0), Vec3::new(-2.0, 2.0, 2.0), [1.0, 0.0, 0.0]),
        solid_grid(Vec3::new(2.0, -2.0, -2.0), Vec3::new(6.0, 2.0, 2.0), [0.0, 1.0, 0.0]),
    ]);
    // Each cube fills its box, so that its edges would show the neighbouring grid bleeding in.
    let size = Vec3::new(3.9, 3.9, 3.9);
    object(&mut scene, "builtin:Cube", "test:white", Vec3::new(-4.0, 0.0, 0.0), size);
    object(&mut scene, "builtin:Cube", "test:white", Vec3::new(4.0, 0.0, 0.0), size);
    let px = probe_shot(&mut r, &mut db, &mut scene, Vec3::new(0.0, 0.0, -8.0), Vec3::ZERO);
    let (left, right) = (pixel(&px, 0.25, 0.5), pixel(&px, 0.75, 0.5));
    assert!(left[0] > 100 && left[0] as i32 > 4 * left[1] as i32, "the left box is red: {left:?}");
    assert!(right[1] > 100 && right[1] as i32 > 4 * right[0] as i32, "the right box is green: {right:?}");
    // What the sky adds in reflections has about as much blue: more than that would be the other grid's light.
    for x in 0..W {
        let [red, green, blue] = pixel(&px, x as f32 / W as f32, 0.5);
        if x < W / 2 {
            assert!(green <= blue + 8, "green in the red box at {x}: {red} {green} {blue}");
        } else {
            assert!(red <= blue + 8, "red in the green box at {x}: {red} {green} {blue}");
        }
    }
}

#[test]
fn a_finer_grid_wins_inside_a_coarser_one_wherever_the_camera_is() {
    register_builtin_components();
    let Some(mut r) = renderer() else { return };
    let (_dir, mut db, mut scene) = scene_with_grids(vec![
        solid_grid(Vec3::new(-1.0, -1.0, -1.0), Vec3::new(1.0, 1.0, 1.0), [0.0, 1.0, 0.0]),
        solid_grid(Vec3::new(-20.0, -20.0, -20.0), Vec3::new(20.0, 20.0, 20.0), [1.0, 0.0, 0.0]),
    ]);
    let small = Vec3::new(0.5, 0.5, 0.5);
    object(&mut scene, "builtin:Cube", "test:white", Vec3::ZERO, small);
    object(&mut scene, "builtin:Cube", "test:white", Vec3::new(0.0, 0.0, 9.0), Vec3::new(3.0, 3.0, 3.0));

    // From outside the small grid: the cube in it is green.
    let px = probe_shot(&mut r, &mut db, &mut scene, Vec3::new(0.0, 0.0, -3.0), Vec3::ZERO);
    let inset = pixel(&px, 0.5, 0.5);
    assert!(inset[1] > 100 && inset[1] as i32 > 4 * inset[0] as i32, "in the small grid: {inset:?}");
    // From inside it: the cube far behind is red. (The camera is past the small cube.)
    let px = probe_shot(&mut r, &mut db, &mut scene, Vec3::new(0.0, 0.0, 0.75), Vec3::new(0.0, 0.0, 9.0));
    let far = pixel(&px, 0.5, 0.5);
    assert!(far[0] > 100 && far[0] as i32 > 4 * far[1] as i32, "outside the small grid: {far:?}");
}

#[test]
fn a_finer_grid_blends_into_the_coarser_one_at_its_edge() {
    register_builtin_components();
    let Some(mut r) = renderer() else { return };
    let (_dir, mut db, mut scene) = scene_with_grids(vec![
        solid_grid(Vec3::new(-1.0, -1.0, -1.0), Vec3::new(1.0, 1.0, 1.0), [0.0, 1.0, 0.0]),
        solid_grid(Vec3::new(-20.0, -20.0, -20.0), Vec3::new(20.0, 20.0, 20.0), [1.0, 0.0, 0.0]),
    ]);
    // A wall through the small grid and beyond its sides. Probes of the small grid are 2 apart: it fades over 2.
    object(&mut scene, "builtin:Cube", "test:white", Vec3::ZERO, Vec3::new(30.0, 30.0, 0.1));
    let px = probe_shot(&mut r, &mut db, &mut scene, Vec3::new(0.0, 0.0, -7.0), Vec3::ZERO);
    let row: Vec<[u8; 3]> = (0..W).map(|x| pixel(&px, x as f32 / W as f32, 0.5)).collect();
    let centre = row[W as usize / 2];
    assert!(centre[1] as i32 > 4 * centre[0] as i32, "the small grid in the middle: {centre:?}");
    assert!(row[0][0] as i32 > 4 * row[0][1] as i32, "the large one at the side: {:?}", row[0]);
    // In linear light: the fade takes about 13 pixels.
    let linear = |v: u8| (v as f32 / 255.0).powf(2.2);
    for w in row.windows(2) {
        assert!((linear(w[0][1]) - linear(w[1][1])).abs() < 0.12, "no seam: {:?} next to {:?}", w[0], w[1]);
    }
}

#[test]
fn normal_bias_keeps_light_from_leaking_through_a_wall() {
    use zengine_gi::{BakeJob, BakeScene, BakeSettings, VolumeSpec};
    use zengine_scene::components::ProbeVolume;
    register_builtin_components();
    let Some(mut r) = renderer() else { return };
    let (dir, mut db, mut scene) = scene_with_grids(vec![]);
    let glow = Material { shader: "Unlit".into(), color: Color::rgba(1.0, 0.0, 0.0, 1.0), ..Default::default() };
    db.register_transient_material("test:glow", Some(Arc::new(glow)));
    // A closed room divided by a thin wall at x = 1, with a red lamp in the left part. Thin: probes (1.95 apart) are
    // at x = 0 in the light and x = 1.95 in the dark.
    let walls = [
        (Vec3::new(0.0, -0.1, 0.0), Vec3::new(8.4, 0.2, 8.4)),
        (Vec3::new(0.0, 4.1, 0.0), Vec3::new(8.4, 0.2, 8.4)),
        (Vec3::new(-4.1, 2.0, 0.0), Vec3::new(0.2, 4.0, 8.4)),
        (Vec3::new(4.1, 2.0, 0.0), Vec3::new(0.2, 4.0, 8.4)),
        (Vec3::new(0.0, 2.0, -4.1), Vec3::new(8.4, 4.0, 0.2)),
        (Vec3::new(0.0, 2.0, 4.1), Vec3::new(8.4, 4.0, 0.2)),
        (Vec3::new(1.0, 2.0, 0.0), Vec3::new(0.2, 4.0, 8.0)),
    ];
    let mut statics: Vec<u32> =
        walls.iter().map(|&(pos, size)| object(&mut scene, "builtin:Cube", "test:white", pos, size)).collect();
    statics.push(object(&mut scene, "builtin:Cube", "test:glow", Vec3::new(-2.5, 2.0, 0.0), Vec3::new(2.0, 2.0, 2.0)));
    for go in statics {
        scene.get_mut(go).unwrap().static_flags = static_flags::CONTRIBUTE_GI;
    }
    let holder = scene.create("Probes", None);
    let volume = scene.add_component(holder, "ProbeVolume").unwrap();
    let bounds = zengine_math::Aabb { min: Vec3::new(-3.9, 0.1, -3.9), max: Vec3::new(3.9, 3.9, 3.9) };
    let mut job = BakeJob::start(
        BakeScene::from_scene(&mut db, &scene),
        &[VolumeSpec { object: holder, bounds, spacing: 2.0 }],
        &[],
        BakeSettings { probe_samples: 512, bounces: 2, passes: 1, ..Default::default() },
        zengine_gi_gpu::tracer(),
    );
    job.wait();
    let data = job.take_result().unwrap();
    std::fs::write(dir.path().join("Assets/Main.lighting"), data.to_json().to_string()).unwrap();
    db.refresh();

    // From the dark part, the wall's face.
    let eye = Vec3::new(3.5, 2.0, 0.0);
    let target = Vec3::new(1.0, 2.0, 0.0);
    let red = |r: &mut Renderer, db: &mut AssetDatabase, scene: &mut Scene| {
        let px = probe_shot(r, db, scene, eye, target);
        let [red, _, blue] = pixel(&px, 0.5, 0.5);
        red as i32 - blue as i32
    };
    scene.get_as_mut::<ProbeVolume>(volume).unwrap().normal_bias = 0.0;
    let leaking = red(&mut r, &mut db, &mut scene);
    scene.get_as_mut::<ProbeVolume>(volume).unwrap().normal_bias = ProbeVolume::default().normal_bias;
    let kept = red(&mut r, &mut db, &mut scene);
    assert!(leaking > 30, "without the bias the lamp's light comes through: {leaking} (kept {kept})");
    assert!(kept < 8, "with it the wall stays dark: {kept} (leaking {leaking})");
}

#[test]
fn normal_bias_follows_the_probe_spacing_along_each_axis() {
    register_builtin_components();
    let Some(mut r) = renderer() else { return };
    // Wide and flat, as bake makes large volumes: probes are 40 apart across and 0.5 apart upwards. Going up, the light
    // grows from none on the floor to full.
    let mut grid = solid_grid(Vec3::new(-20.0, 0.0, -20.0), Vec3::new(20.0, 1.0, 20.0), [0.0; 3]);
    grid.counts = [2, 3, 2];
    grid.probes =
        (0..12).map(|i| [((i / 2) / 2) as f32 * 0.5, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]).collect();
    let (_dir, mut db, mut scene) = scene_with_grids(vec![grid]);
    object(&mut scene, "builtin:Cube", "test:white", Vec3::new(0.0, -0.5, 0.0), Vec3::new(30.0, 1.0, 30.0));
    let px = probe_shot(&mut r, &mut db, &mut scene, Vec3::new(0.0, 5.0, -1.0), Vec3::ZERO);
    // Half a probe spacing up, 0.25: a quarter of the light. Half of the wide spacing would reach the top.
    let [red, _, blue] = pixel(&px, 0.5, 0.5);
    let light = (red as f32 / 255.0).powf(2.2) - (blue as f32 / 255.0).powf(2.2);
    assert!(light > 0.1 && light < 0.45, "a quarter of the light, not all of it: {light} ({red} {blue})");
}

/// A floor of material `floor` and a white cube on it, both static, under a Baked point light above the middle of
/// the floor; seen straight down (+X to the right, +Z up the image).
fn lamp_scene(floor: &str) -> (Scene, ViewParams<'static>) {
    use zengine_scene::components::Light;
    let mut scene = Scene::new();
    scene.settings.ambient = Color::BLACK;
    let floor = object(&mut scene, "builtin:Plane", floor, Vec3::ZERO, Vec3::new(1.0, 1.0, 1.0));
    let block = object(&mut scene, "builtin:Cube", "test:white", Vec3::new(2.0, 0.5, 0.0), Vec3::new(1.0, 1.0, 1.0));
    for go in [floor, block] {
        scene.get_mut(go).unwrap().static_flags = static_flags::CONTRIBUTE_GI;
    }
    let lamp = scene.create("Lamp", None);
    scene.transform_mut(lamp).local_position = Vec3::new(0.0, 2.0, 0.0);
    let lid = scene.add_component(lamp, "Light").unwrap();
    {
        let l = scene.get_as_mut::<Light>(lid).unwrap();
        l.light_type = 1;
        l.range = 8.0;
        l.intensity = 4.0;
        l.color = Color::WHITE;
        l.lightmapping = 2;
    }
    let eye = Vec3::new(0.0, 10.0, 0.0);
    let vp = ViewParams {
        camera_pos: eye,
        view: Mat4::look_at_lh(eye, Vec3::ZERO, Vec3::FORWARD),
        proj: Mat4::ortho_lh(12.0, 12.0, 0.1, 50.0),
        clear_color: Color::BLACK,
        use_skybox: false,
        draw_debug_lines: false,
        shadows: false,
        ..Default::default()
    };
    (scene, vp)
}

/// Bakes the lightmaps of the floor and the cube of a [`lamp_scene`] into Assets/Main.lighting of project `dir`,
/// the scene's lighting data.
fn bake_lightmaps(db: &mut AssetDatabase, scene: &mut Scene, dir: &std::path::Path) {
    use zengine_gi::{BakeJob, BakeScene, BakeSettings, lightmap_targets};
    let targets = lightmap_targets(db, scene);
    assert_eq!(targets.len(), 2);
    let mut job = BakeJob::start(
        BakeScene::from_scene(db, scene),
        &[],
        &targets,
        BakeSettings { lightmap_samples: 32, passes: 1, texels_per_unit: 6.0, ..Default::default() },
        zengine_gi_gpu::tracer(),
    );
    job.wait();
    let data = job.take_result().unwrap();
    std::fs::write(dir.join("Assets/Main.lighting"), data.to_json().to_string()).unwrap();
    db.refresh();
    scene.settings.lighting_data = db.ref_from_path("Assets/Main.lighting");
}

/// Red of the pixel at (x, z) of a [`lamp_scene`] view.
fn red_at(px: &[u8], x: f32, z: f32) -> i32 {
    let (cx, cy) = (((x / 12.0 + 0.5) * W as f32) as usize, ((0.5 - z / 12.0) * W as f32) as usize);
    px[(cy * W as usize + cx) * 4] as i32
}

#[test]
fn lightmaps_light_static_objects_with_baked_lights_and_shadows() {
    register_builtin_components();
    let Some(mut r) = renderer() else { return };
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("Assets")).unwrap();
    let mut db = AssetDatabase::new();
    db.set_project_root(dir.path());
    db.refresh();
    db.register_transient_material(
        "test:white",
        Some(Arc::new(Material { color: Color::WHITE, ..Default::default() })),
    );
    let (mut scene, vp) = lamp_scene("test:white");
    let mut rt = r.create_render_target(W, W);
    r.render_scene(&mut db, &mut scene, &vp, &mut rt);
    let dark = r.readback_rgba(&rt).unwrap();
    assert!(red_at(&dark, -1.0, 0.0) < 10, "a Baked light does not light in real time");

    bake_lightmaps(&mut db, &mut scene, dir.path());
    r.render_scene(&mut db, &mut scene, &vp, &mut rt);
    let px = r.readback_rgba(&rt).unwrap();
    let (under, lit, shadow) = (red_at(&px, -0.5, 0.0), red_at(&px, -3.2, 0.0), red_at(&px, 3.2, 0.0));
    assert!(under > 150, "under the lamp: {under}");
    assert!(lit > 60 && lit < under, "farther from the lamp: {lit}");
    assert!(shadow < lit / 2, "behind the cube: {shadow} vs {lit} on the open side");
    assert!(red_at(&px, 2.0, 0.0) > 100, "the cube's top is lit too");

    // The packed form builds ship: the atlases come from the file one at a time, the same light.
    let path = dir.path().join("Assets/Main.lighting");
    let data = zengine_gi::LightingData::from_bytes(&std::fs::read(&path).unwrap()).unwrap();
    std::fs::write(&path, data.to_packed()).unwrap();
    r.render_scene(&mut db, &mut scene, &vp, &mut rt);
    let packed = r.readback_rgba(&rt).unwrap();
    let diff = px.iter().zip(&packed).map(|(a, b)| a.abs_diff(*b)).max().unwrap();
    assert!(diff <= 2, "packed vs JSON: {diff}");
    assert!(red_at(&packed, -0.5, 0.0) > 150);

    // Desktop builds pack lightmaps as BC6H UF16 (4x less VRAM than RGB9E5): same lighting on D3D12 and Vulkan.
    let bc6h_path = dir.path().join("Assets/MainBc6h.lighting");
    let bc6h_bytes = data.to_packed_bc6h(|texels, w, h| zengine_basisu_encode::encode_bc6h(texels, w, h, 0));
    std::fs::write(&bc6h_path, &bc6h_bytes).unwrap();
    db.refresh();
    scene.settings.lighting_data = db.ref_from_path("Assets/MainBc6h.lighting");
    r.render_scene(&mut db, &mut scene, &vp, &mut rt);
    let bc6h = r.readback_rgba(&rt).unwrap();
    assert!(red_at(&bc6h, -0.5, 0.0) > 140, "BC6H under lamp: {}", red_at(&bc6h, -0.5, 0.0));
    assert!(red_at(&bc6h, -3.2, 0.0) > 50, "BC6H lit: {}", red_at(&bc6h, -3.2, 0.0));
    assert!(red_at(&bc6h, 3.2, 0.0) < red_at(&bc6h, -3.2, 0.0) / 2, "BC6H shadow");
}

/// A white surface lit by ZEnginePBR that reads the lightmap of lightmapped objects.
const LIGHTMAPPED: &str = r#"Shader "Test/Lightmapped" {
    SubShader {
        Pass {
            HLSLPROGRAM
            #include "ZEngine.hlsl"
            #pragma vertex vert
            #pragma fragment frag
            struct V2F { float4 pos : SV_POSITION; float3 wpos : TEXCOORD0; float3 nrm : TEXCOORD1; ZENGINE_LIGHTMAP_COORDS(2) };
            V2F vert(ZEngineAttributes v) {
                V2F o;
                o.wpos = ZEngineObjectToWorld(v.positionOS);
                o.pos = ZEngineWorldToClip(o.wpos);
                o.nrm = ZEngineObjectToWorldNormal(v.normalOS);
                ZENGINE_TRANSFER_LIGHTMAP(v, o);
                return o;
            }
            float4 frag(V2F i) : SV_Target {
                ZENGINE_SETUP_LIGHTMAP(i);
                float3 lit = ZEnginePBR(float3(1, 1, 1), 0.0, 1.0, 1.0, 0.25, normalize(i.nrm), i.wpos);
                return float4(ZEngineApplyFog(lit, i.wpos), 1);
            }
            ENDHLSL
        }
    }
}
"#;

#[test]
fn custom_shaders_with_the_lightmap_macros_take_the_baked_light() {
    register_builtin_components();
    let Some(mut r) = renderer() else { return };
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("Assets")).unwrap();
    std::fs::write(dir.path().join("Assets/Lightmapped.shader"), LIGHTMAPPED).unwrap();
    // Without ZENGINE_TRANSFER_LIGHTMAP a pass has no lightmap variant: the probes light it.
    let probed = LIGHTMAPPED.replace("ZENGINE_TRANSFER_LIGHTMAP(v, o);", "").replace("Test/Lightmapped", "Test/Probed");
    std::fs::write(dir.path().join("Assets/Probed.shader"), probed).unwrap();
    // Lit Shader Graphs read lightmaps too.
    let graph = {
        use zengine_render::shadergraph::{ShaderGraph, generate_shader, no_subgraphs};
        let g = ShaderGraph::new_graph(false);
        generate_shader(&g, "Test/Graph", "Assets/Graph.shadergraph", None, 0, &no_subgraphs).shader_text
    };
    std::fs::write(dir.path().join("Assets/Graph.shader"), graph).unwrap();
    let mut db = AssetDatabase::new();
    db.set_project_root(dir.path());
    db.refresh();
    db.register_transient_material(
        "test:white",
        Some(Arc::new(Material { color: Color::WHITE, ..Default::default() })),
    );
    let shaders = ["Assets/Lightmapped.shader", "Assets/Probed.shader", "Assets/Graph.shader"];
    for (name, path) in ["test:lightmapped", "test:probed", "test:graph"].into_iter().zip(shaders) {
        let shader = db.ref_from_path(path);
        db.register_transient_material(name, Some(Arc::new(Material { shader, ..Default::default() })));
    }
    let (mut scene, mut vp) = lamp_scene("test:lightmapped");
    bake_lightmaps(&mut db, &mut scene, dir.path());
    let floor = scene.iter::<MeshRenderer>().map(|(id, _)| id).next().unwrap();
    let mut rt = r.create_render_target(W, W);
    let mut shot = |db: &mut AssetDatabase, scene: &mut Scene, vp: &ViewParams| {
        r.render_scene(db, scene, vp, &mut rt);
        let px = r.readback_rgba(&rt).unwrap();
        (red_at(&px, -0.5, 0.0), red_at(&px, -3.2, 0.0), red_at(&px, 3.2, 0.0))
    };
    let (under, lit, shadow) = shot(&mut db, &mut scene, &vp);
    assert!(under > 150, "under the lamp: {under}");
    assert!(lit > 60 && lit < under, "farther from the lamp: {lit}");
    assert!(shadow < lit / 2, "behind the cube: {shadow} vs {lit} on the open side");

    // The variants with the g-buffer targets (screen-space reflections, then with global illumination) too.
    vp.post.ssr = true;
    let ssr = shot(&mut db, &mut scene, &vp);
    vp.post.ssrtgi = true;
    let gi = shot(&mut db, &mut scene, &vp);
    for (what, (u, l, _)) in [("reflections", ssr), ("global illumination", gi)] {
        assert!((u - under).abs() < under / 8 && (l - lit).abs() < lit / 4, "with {what}: {u} {l} vs {under} {lit}");
    }
    vp.post.ssr = false;
    vp.post.ssrtgi = false;

    scene.get_as_mut::<MeshRenderer>(floor).unwrap().material = "test:probed".into();
    let (dark, _, _) = shot(&mut db, &mut scene, &vp);
    assert!(dark < under / 4, "the floor without the macros takes no baked light: {dark} vs {under}");

    scene.get_as_mut::<MeshRenderer>(floor).unwrap().material = "test:graph".into();
    // (Its default base colour is grey.)
    let (under, lit, shadow) = shot(&mut db, &mut scene, &vp);
    assert!(under > 80 && lit < under && shadow < lit / 2, "a Lit graph: {under} {lit} {shadow}");
    for path in shaders {
        assert_eq!(r.shader_error(path), "", "{path}");
    }
}

#[test]
fn lightmap_atlas_does_not_replace_material_uv1() {
    use zengine_assets::Texture;
    use zengine_gi::{LightingData, Lightmap, LightmapEntry, LightmapUvs};
    use zengine_math::Vec2;

    register_builtin_components();
    let Some(mut r) = renderer() else { return };
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("Assets")).unwrap();
    let mut db = AssetDatabase::new();
    db.set_project_root(dir.path());
    let mut plane = (*db.load_mesh("builtin:Plane").unwrap()).clone();
    for v in &mut plane.vertices {
        v.uv = Vec2::new(0.25, 0.5);
    }
    plane.uv1 = vec![Vec2::new(0.75, 0.5); plane.vertices.len()];
    let mut scene = Scene::new();
    scene.settings.ambient = Color::BLACK;
    let go = object(&mut scene, "mesh:charts", "test:charts", Vec3::ZERO, Vec3::ONE);
    // The left atlas texel is red, the right one green. Albedo reads white only on the right.
    let data = LightingData {
        lightmaps: vec![Lightmap { width: 2, height: 2, texels: [[1.5, 0., 0.], [0., 1.5, 0.]].repeat(2) }],
        renderers: vec![LightmapEntry {
            object: go,
            mesh_ref: "mesh:charts".into(),
            atlas: 0,
            rect: [0, 0, 2, 2],
            scale_offset: [1., 1., 0., 0.],
        }],
        mesh_uvs: vec![LightmapUvs {
            mesh: "mesh:charts".into(),
            remap: (0..plane.vertices.len() as u32).collect(),
            indices: plane.indices.clone(),
            uv2: vec![[0.25, 0.5]; plane.vertices.len()],
        }],
        ..Default::default()
    };
    std::fs::write(dir.path().join("Assets/Charts.lighting"), data.to_packed()).unwrap();
    db.refresh();
    scene.settings.lighting_data = db.ref_from_path("Assets/Charts.lighting");
    db.register_transient_mesh("mesh:charts", Some(Arc::new(plane)));
    db.register_transient_texture(
        "test:stripe",
        Some(Arc::new(Texture {
            width: 2,
            height: 1,
            rgba: vec![0, 0, 0, 255, 255, 255, 255, 255],
            ..Default::default()
        })),
    );
    db.register_transient_material(
        "test:charts",
        Some(Arc::new(Material {
            color: Color::WHITE,
            albedo_map: "test:stripe".into(),
            uv1_maps: Material::UV1_ALBEDO,
            ..Default::default()
        })),
    );
    let eye = Vec3::new(0., 6., -0.01);
    let vp = ViewParams {
        camera_pos: eye,
        view: Mat4::look_at_lh(eye, Vec3::ZERO, Vec3::UP),
        proj: Mat4::perspective_fov_lh(60. * DEG2RAD, 1., 0.1, 200.),
        use_skybox: false,
        draw_debug_lines: false,
        shadows: false,
        ..Default::default()
    };
    let mut rt = r.create_render_target(64, 64);
    r.render_scene(&mut db, &mut scene, &vp, &mut rt);
    let pixels = r.readback_rgba(&rt).unwrap();
    let i = (32 * 64 + 32) * 4;
    assert!(
        pixels[i] > 150 && pixels[i + 1] < 30,
        "expected white albedo times red atlas, got {:?}",
        &pixels[i..i + 4]
    );
}

#[test]
fn lightmap_atlases_stream_by_camera_distance() {
    use zengine_gi::{LightingData, Lightmap, LightmapEntry, LightmapUvs};

    register_builtin_components();
    let Some(mut r) = renderer() else { return };
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("Assets")).unwrap();
    let mut db = AssetDatabase::new();
    db.set_project_root(dir.path());
    db.refresh();
    db.register_transient_material(
        "test:white",
        Some(Arc::new(Material { color: Color::WHITE, ..Default::default() })),
    );
    let plane = db.load_mesh("builtin:Plane").unwrap();

    let mut scene = Scene::new();
    scene.settings.ambient = Color::BLACK;
    let p0 = object(&mut scene, "builtin:Plane", "test:white", Vec3::new(0.0, 0.0, 0.0), Vec3::new(1.0, 1.0, 1.0));
    let p1 = object(&mut scene, "builtin:Plane", "test:white", Vec3::new(120.0, 0.0, 0.0), Vec3::new(1.0, 1.0, 1.0));

    let data = LightingData {
        lightmaps: vec![
            Lightmap { width: 2, height: 2, texels: vec![[1.5, 0.0, 0.0]; 4] },
            Lightmap { width: 2, height: 2, texels: vec![[0.0, 1.5, 0.0]; 4] },
        ],
        renderers: vec![
            LightmapEntry {
                object: p0,
                mesh_ref: "builtin:Plane".into(),
                atlas: 0,
                rect: [0, 0, 2, 2],
                scale_offset: [1.0, 1.0, 0.0, 0.0],
            },
            LightmapEntry {
                object: p1,
                mesh_ref: "builtin:Plane".into(),
                atlas: 1,
                rect: [0, 0, 2, 2],
                scale_offset: [1.0, 1.0, 0.0, 0.0],
            },
        ],
        mesh_uvs: vec![LightmapUvs {
            mesh: "builtin:Plane".into(),
            remap: (0..plane.vertices.len() as u32).collect(),
            indices: plane.indices.clone(),
            uv2: vec![[0.5, 0.5]; plane.vertices.len()],
        }],
        ..Default::default()
    };
    std::fs::write(dir.path().join("Assets/Stream.lighting"), data.to_packed()).unwrap();
    db.refresh();
    scene.settings.lighting_data = db.ref_from_path("Assets/Stream.lighting");

    r.set_lightmap_stream_distance(30.0);
    let mut rt = r.create_render_target(W, H);
    let look_at = |x: f32| {
        let eye = Vec3::new(x, 6.0, -0.01);
        ViewParams {
            camera_pos: eye,
            view: Mat4::look_at_lh(eye, Vec3::new(x, 0.0, 0.0), Vec3::UP),
            proj: Mat4::perspective_fov_lh(60.0 * DEG2RAD, W as f32 / H as f32, 0.1, 200.0),
            clear_color: Color::BLACK,
            use_skybox: false,
            draw_debug_lines: false,
            shadows: false,
            ..Default::default()
        }
    };
    let center = (H as usize / 2 * W as usize + W as usize / 2) * 4;

    r.render_scene(&mut db, &mut scene, &look_at(0.0), &mut rt);
    assert_eq!(r.lightmap_resident_atlases(), 1, "only near atlas 0 should stream in");
    let px0 = r.readback_rgba(&rt).unwrap();
    assert!(px0[center] > 150 && px0[center + 1] < 30, "atlas 0 should be red: {:?}", &px0[center..center + 4]);

    r.render_scene(&mut db, &mut scene, &look_at(120.0), &mut rt);
    assert_eq!(r.lightmap_resident_atlases(), 1, "atlas 0 should evict when atlas 1 streams in");
    let px1 = r.readback_rgba(&rt).unwrap();
    assert!(px1[center + 1] > 150 && px1[center] < 30, "atlas 1 should be green: {:?}", &px1[center..center + 4]);

    r.set_lightmap_stream_distance(0.0);
    r.render_scene(&mut db, &mut scene, &look_at(120.0), &mut rt);
    assert_eq!(r.lightmap_resident_atlases(), 2, "disabling streaming distance loads all atlases");
}
