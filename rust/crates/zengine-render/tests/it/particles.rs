//! Port of tests/smoke_particles.cpp: particle emission, lifetime, direction, gravity, wind zones and bursts on the
//! CPU, then additive particle rendering, sprite sorting with sprite-sheet frames, fog and normal maps, post
//! processing (exposure, tone mapping, bloom), and texture import settings with point vs bilinear filtering.

use std::path::Path;
use std::sync::Arc;

use zengine_assets::{AssetDatabase, Material, TextureImportSettings, save_png};
use zengine_core::ObjectId;
use zengine_math::{Color, Mat4, Quat, Vec2, Vec3};
use zengine_render::{RenderTarget, Renderer, ViewParams};
use zengine_scene::Scene;
use zengine_scene::components::{
    EmitterTransform, Light, MeshRenderer, ParticleSystem, SpriteRenderer, WindSource, WindZone,
    register_builtin_components,
};

const DT: f32 = 1.0 / 60.0;
const NO_GRAVITY: Vec3 = Vec3::ZERO;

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

/// An orthographic `w` x `w` view from `eye` towards `target` with a black background and no skybox or shadows.
fn ortho_view(eye: Vec3, target: Vec3, w: f32) -> ViewParams<'static> {
    ViewParams {
        view: Mat4::look_at_lh(eye, target, Vec3::UP),
        proj: Mat4::ortho_lh(w, w, 0.1, 20.0),
        camera_pos: eye,
        clear_color: Color::BLACK,
        use_skybox: false,
        draw_debug_lines: false,
        shadows: false,
        ..Default::default()
    }
}

/// A temporary project with an empty Assets folder.
fn project() -> (tempfile::TempDir, AssetDatabase) {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("Assets")).unwrap();
    let mut db = AssetDatabase::new();
    db.set_project_root(dir.path());
    (dir, db)
}

/// The fountain of the C++ test: an emitter whose +Z axis points up, a narrow cone, constant lifetime and speed.
fn fountain(scene: &mut Scene) -> (ObjectId, ObjectId) {
    let go = scene.create("Fountain", None);
    scene.transform_mut(go).local_rotation = Quat::euler(Vec3::new(-90.0, 0.0, 0.0)); // +Z (emission axis) points up
    let id = scene.add_component(go, "ParticleSystem").unwrap();
    let ps = scene.get_as_mut::<ParticleSystem>(id).unwrap();
    ps.rate = 100.0;
    ps.lifetime_min = 1.0;
    ps.lifetime_max = 1.0;
    ps.speed_min = 4.0;
    ps.speed_max = 4.0;
    ps.angle = 5.0;
    ps.radius = 0.0;
    ps.size_min = 0.5;
    ps.size_max = 0.5;
    ps.start_color = Color::WHITE;
    ps.end_color = Color::WHITE;
    ps.blend = 1;
    let em = EmitterTransform::of(scene, go);
    scene.get_as_mut::<ParticleSystem>(id).unwrap().play(Some(&em));
    (go, id)
}

fn ps(scene: &mut Scene, id: ObjectId) -> &mut ParticleSystem {
    scene.get_as_mut::<ParticleSystem>(id).unwrap()
}

/// `steps` simulation steps of 1/60 s.
fn simulate(scene: &mut Scene, go: ObjectId, id: ObjectId, steps: usize, gravity: Vec3, wind: Option<&[WindSource]>) {
    let em = EmitterTransform::of(scene, go);
    let p = ps(scene, id);
    for _ in 0..steps {
        p.simulate(DT, gravity, wind, Some(&em));
    }
}

fn emit(scene: &mut Scene, go: ObjectId, id: ObjectId, count: i32) {
    let em = EmitterTransform::of(scene, go);
    ps(scene, id).emit(count, Some(&em));
}

#[test]
fn emission_lifetime_and_gravity() {
    register_builtin_components();
    let mut scene = Scene::new();
    let (go, id) = fountain(&mut scene);

    simulate(&mut scene, go, id, 30, NO_GRAVITY, None); // half a second
    let p = ps(&mut scene, id);
    let n = p.particles.len();
    assert!((40..=60).contains(&n), "{n} particles after half a second");
    for q in &p.particles {
        assert!(q.velocity.y > 3.5, "velocity {:?} outside the narrow cone around +Y", q.velocity);
    }
    let avg_up = p.particles.iter().map(|q| q.position.y).sum::<f32>() / n as f32;
    assert!(avg_up > 0.5 && avg_up < 2.0, "average height {avg_up}");

    // Particles die after their lifetime once emission stops.
    ps(&mut scene, id).stop(false);
    simulate(&mut scene, go, id, 90, NO_GRAVITY, None);
    assert!(ps(&mut scene, id).particles.is_empty());

    // Gravity bends the trajectories downwards.
    ps(&mut scene, id).gravity = 1.0;
    emit(&mut scene, go, id, 1);
    assert_eq!(ps(&mut scene, id).particles.len(), 1);
    let vy0 = ps(&mut scene, id).particles[0].velocity.y;
    simulate(&mut scene, go, id, 30, Vec3::new(0.0, -9.81, 0.0), None);
    let vy = ps(&mut scene, id).particles[0].velocity.y;
    assert!(vy < vy0 - 3.0, "vy {vy0} -> {vy}");
}

#[test]
fn wind_zones() {
    // FR-WLD-07: a directional zone pushes along its forward axis; externalForces scales it.
    register_builtin_components();
    let mut scene = Scene::new();
    let (go, id) = fountain(&mut scene);
    ps(&mut scene, id).stop(true);
    let wz = scene.create("Wind", None);
    scene.transform_mut(wz).local_rotation = Quat::euler(Vec3::new(0.0, 90.0, 0.0)); // forward = +X
    let zid = scene.add_component(wz, "WindZone").unwrap();
    {
        let z = scene.get_as_mut::<WindZone>(zid).unwrap();
        z.main = 5.0;
        z.turbulence = 0.0;
        z.pulse_magnitude = 0.0;
    }
    let zones = WindZone::collect(&scene);
    assert_eq!(zones.len(), 1);
    let w = WindZone::wind_at(&zones, Vec3::ZERO, 0.0);
    assert!(w.x > 4.9 && w.y.abs() < 1e-3 && w.z.abs() < 1e-3, "{w:?}");

    emit(&mut scene, go, id, 1);
    let vx0 = ps(&mut scene, id).particles[0].velocity.x;
    simulate(&mut scene, go, id, 30, NO_GRAVITY, Some(&zones));
    let vx = ps(&mut scene, id).particles[0].velocity.x;
    assert!(vx > vx0 + 2.0, "vx {vx0} -> {vx}");
    ps(&mut scene, id).external_forces = 0.0;
    simulate(&mut scene, go, id, 10, NO_GRAVITY, Some(&zones));
    let vx1 = ps(&mut scene, id).particles[0].velocity.x;
    assert!((vx1 - vx).abs() < 1e-4, "externalForces 0 still moved the particle: {vx} -> {vx1}");
    ps(&mut scene, id).external_forces = 1.0;

    // Spherical zones only act inside their radius and blow outwards.
    {
        let z = scene.get_as_mut::<WindZone>(zid).unwrap();
        z.mode = 1;
        z.radius = 4.0;
    }
    scene.transform_mut(wz).local_position = Vec3::new(10.0, 0.0, 0.0);
    // WindZone::collect takes a snapshot (C++ kept pointers to the live components): collect again.
    let zones = WindZone::collect(&scene);
    assert!(WindZone::wind_at(&zones, Vec3::ZERO, 0.0).length() < 1e-4);
    let inside = WindZone::wind_at(&zones, Vec3::new(12.0, 0.0, 0.0), 0.0);
    assert!(inside.x > 0.5, "{inside:?}");
    scene.destroy_immediate(wz);
    assert!(WindZone::collect(&scene).is_empty());
}

#[test]
fn bursts_and_max_particles() {
    register_builtin_components();
    let mut scene = Scene::new();
    let (go, id) = fountain(&mut scene);
    ps(&mut scene, id).particles.clear();
    ps(&mut scene, id).max_particles = 25;
    emit(&mut scene, go, id, 100);
    assert_eq!(ps(&mut scene, id).particles.len(), 25);
}

#[test]
fn additive_particles_render() {
    // Additive white quads over a black background produce bright pixels above the emitter.
    register_builtin_components();
    let Some(mut r) = renderer() else { return };
    let mut db = AssetDatabase::new();
    let mut scene = Scene::new();
    let (go, id) = fountain(&mut scene);
    {
        let p = ps(&mut scene, id);
        p.stop(true);
        p.max_particles = 1000;
        p.gravity = 0.0;
        p.rate = 400.0;
        p.size_min = 0.4;
        p.size_max = 0.4;
        p.lifetime_min = 5.0;
        p.lifetime_max = 5.0;
        p.speed_min = 1.0;
        p.speed_max = 1.0;
    }
    let em = EmitterTransform::of(&scene, go);
    ps(&mut scene, id).play(Some(&em));
    simulate(&mut scene, go, id, 30, NO_GRAVITY, None);

    let mut rt = r.create_render_target(200, 200);
    let vp = ortho_view(Vec3::new(0.0, 1.0, -6.0), Vec3::new(0.0, 1.0, 0.0), 6.0);
    r.render_scene(&mut db, &mut scene, &vp, &mut rt);
    let px = r.readback_rgba(&rt).unwrap();
    let (mut bright, mut far_bright) = (0, 0);
    for y in 0..200 {
        for x in 0..200 {
            if px[(y * 200 + x) * 4] > 100 {
                bright += 1;
                if !(20..=180).contains(&x) {
                    far_bright += 1;
                }
            }
        }
    }
    println!("bright pixels: {bright}");
    assert!(bright > 200, "{bright} bright pixels");
    assert_eq!(far_bright, 0);
}

#[test]
fn sprite_sheet_frames_and_sorting_order() {
    register_builtin_components();
    let (dir, mut db) = project();
    // 2x1 sheet: red | green
    assert!(save_png(&dir.path().join("Assets/sheet.png"), 2, 1, &[255, 0, 0, 255, 0, 255, 0, 255]));
    db.refresh();
    let tex = db.ref_from_path("Assets/sheet.png");
    assert!(!tex.is_empty());

    let mut s = Scene::new();
    let add = |s: &mut Scene, name: &str, frame: i32, order: i32, x: f32| {
        let go = s.create(name, None);
        {
            let mut t = s.transform_mut(go);
            t.local_scale = Vec3::new(3.0, 3.0, 1.0);
            t.local_position = Vec3::new(x, 0.0, 0.0);
        }
        let id = s.add_component(go, "SpriteRenderer").unwrap();
        let sp = s.get_as_mut::<SpriteRenderer>(id).unwrap();
        sp.sprite = tex.clone();
        sp.columns = 2;
        sp.frame = frame;
        sp.pixels_per_unit = 1.0; // 1 px = 1 unit: the frame is 1x1 units
        sp.point_filter = true;
        sp.sorting_order = order;
        id
    };
    let sa = add(&mut s, "A", 0, 0, -0.5); // red
    add(&mut s, "B", 1, 5, 0.5); // green, on top

    let Some(mut r) = renderer() else { return };
    let mut rt = r.create_render_target(200, 200);
    let vp = ortho_view(Vec3::new(0.0, 0.0, -6.0), Vec3::ZERO, 6.0);
    r.render_scene(&mut db, &mut s, &vp, &mut rt);
    let px = r.readback_rgba(&rt).unwrap();
    let at = |px: &[u8], wx: f32, wy: f32| {
        let x = ((wx + 3.0) / 6.0 * 200.0) as usize;
        let y = ((3.0 - wy) / 6.0 * 200.0) as usize;
        let i = (y * 200 + x) * 4;
        [px[i] as i32, px[i + 1] as i32]
    };
    // A covers x in [-2, 1], B covers x in [-1, 2]; B (green) is on top in the overlap.
    let [r0, g0] = at(&px, -1.5, 0.0);
    assert!(r0 > 200 && g0 < 40, "only A must be red: {r0} {g0}");
    let [r0, g0] = at(&px, 1.5, 0.0);
    assert!(g0 > 200 && r0 < 40, "only B must be green: {r0} {g0}");
    let [r0, g0] = at(&px, 0.0, 0.0);
    assert!(g0 > 200 && r0 < 40, "overlap: B must win: {r0} {g0}");
    // Swapping the sorting order flips the overlap.
    s.get_as_mut::<SpriteRenderer>(sa).unwrap().sorting_order = 10;
    r.render_scene(&mut db, &mut s, &vp, &mut rt);
    let px = r.readback_rgba(&rt).unwrap();
    let [r0, g0] = at(&px, 0.0, 0.0);
    assert!(r0 > 200 && g0 < 40, "overlap: A must win after the swap: {r0} {g0}");
}

/// A 4x4 quad with the material `mat` (its normal map set to `normal_map`) lit by one directional light travelling
/// along `light_travel`, without ambient light.
fn lit_scene(db: &mut AssetDatabase, mat_ref: &str, base: &Material, light_travel: Vec3, normal_map: &str) -> Scene {
    db.invalidate_caches();
    let m = Material { normal_map: normal_map.into(), ..base.clone() };
    assert!(db.save_material(mat_ref, &m));
    let mut sc = Scene::new();
    sc.settings.ambient = Color::BLACK;
    let q = sc.create("Quad", None);
    let id = sc.add_component(q, "MeshRenderer").unwrap();
    {
        let mr = sc.get_as_mut::<MeshRenderer>(id).unwrap();
        mr.mesh = "builtin:Quad".into();
        mr.material = mat_ref.into();
    }
    sc.transform_mut(q).local_scale = Vec3::new(4.0, 4.0, 1.0);
    let l = sc.create("Light", None);
    let id = sc.add_component(l, "Light").unwrap();
    {
        let li = sc.get_as_mut::<Light>(id).unwrap();
        li.light_type = 0;
        li.intensity = 1.0;
        li.shadows = false;
    }
    sc.transform_mut(l).local_rotation = Quat::look_rotation(light_travel.normalize(), Vec3::UP);
    sc
}

/// Red channel at the centre of a 64x64 target.
fn centre(r: &Renderer, rt: &RenderTarget, channel: usize) -> i32 {
    let px = r.readback_rgba(rt).unwrap();
    px[(32 * 64 + 32) * 4 + channel] as i32
}

#[test]
fn fog_and_normal_maps() {
    register_builtin_components();
    let (dir, mut db) = project();
    // Flat tangent-space normals tilted towards +X and towards +Y (OpenGL convention: +Y is up).
    let tilt_x = [191, 128, 238, 255].repeat(4);
    let tilt_y = [128, 191, 238, 255].repeat(4);
    assert!(save_png(&dir.path().join("Assets/nx.png"), 2, 2, &tilt_x));
    assert!(save_png(&dir.path().join("Assets/ny.png"), 2, 2, &tilt_y));
    db.refresh();
    let nx = db.ref_from_path("Assets/nx.png");
    let ny = db.ref_from_path("Assets/ny.png");
    assert!(!nx.is_empty() && !ny.is_empty());
    let mat_path = db.create_material_asset("Assets", "Bumpy");
    let mat_ref = db.ref_from_path(&mat_path);
    let mat = Material { color: Color::rgba(0.8, 0.8, 0.8, 1.0), specular: 0.0, ..Default::default() };

    let Some(mut r) = renderer() else { return };
    let mut rt = r.create_render_target(64, 64);
    let vp = ortho_view(Vec3::new(0.0, 0.0, -5.0), Vec3::ZERO, 6.0);
    let mut render = |db: &mut AssetDatabase, sc: &mut Scene| {
        r.render_scene(db, sc, &vp, &mut rt);
        centre(&r, &rt, 0)
    };

    // Light travelling towards -X comes from the +X side; towards -Y comes from above.
    let mut sc = lit_scene(&mut db, &mat_ref, &mat, Vec3::new(-1.0, 0.0, 0.6), &nx);
    let from_right = render(&mut db, &mut sc);
    let mut sc = lit_scene(&mut db, &mat_ref, &mat, Vec3::new(1.0, 0.0, 0.6), &nx);
    let from_left = render(&mut db, &mut sc);
    println!("normal map +X: lit from right {from_right}, from left {from_left}");
    assert!(from_right > from_left + 15, "normal map +X: lit from right {from_right}, from left {from_left}");
    let mut sc = lit_scene(&mut db, &mat_ref, &mat, Vec3::new(0.0, -1.0, 0.6), &ny);
    let from_top = render(&mut db, &mut sc);
    let mut sc = lit_scene(&mut db, &mat_ref, &mat, Vec3::new(0.0, 1.0, 0.6), &ny);
    let from_bottom = render(&mut db, &mut sc);
    println!("normal map +Y: lit from top {from_top}, from bottom {from_bottom}");
    assert!(from_top > from_bottom + 15, "normal map +Y: lit from top {from_top}, from bottom {from_bottom}");
    // The detail normal map tilts the surface the same way, over a flat normal map (none here).
    let detail = Material { detail_normal_map: nx.clone(), detail_tiling: Vec2::new(3.0, 3.0), ..mat.clone() };
    let mut sc = lit_scene(&mut db, &mat_ref, &detail, Vec3::new(-1.0, 0.0, 0.6), "");
    let from_right = render(&mut db, &mut sc);
    let mut sc = lit_scene(&mut db, &mat_ref, &detail, Vec3::new(1.0, 0.0, 0.6), "");
    let from_left = render(&mut db, &mut sc);
    assert!(from_right > from_left + 15, "detail normal +X: lit from right {from_right}, from left {from_left}");

    // Linear fog blends towards the fog colour with distance.
    let mut sc = lit_scene(&mut db, &mat_ref, &mat, Vec3::new(0.0, 0.0, 1.0), "");
    let quad = sc.find_by_name("Quad").unwrap();
    let mr = sc.find_component::<MeshRenderer>(quad).unwrap();
    {
        let mr = sc.get_as_mut::<MeshRenderer>(mr).unwrap();
        mr.material = "builtin:Unlit".into();
        mr.tint = Color::rgba(0.5, 0.5, 0.5, 1.0);
    }
    let clear = render(&mut db, &mut sc);
    sc.settings.fog_mode = 1;
    sc.settings.fog_start = 0.0;
    sc.settings.fog_end = 10.0;
    sc.settings.fog_color = Color::WHITE;
    let fogged = render(&mut db, &mut sc);
    println!("fog: {clear} -> {fogged}");
    assert!(fogged > clear + 40, "fog: {clear} -> {fogged}");
}

#[test]
fn post_processing_exposure_tonemap_bloom() {
    // Exposure scales the HDR image before tone mapping.
    register_builtin_components();
    let Some(mut r) = renderer() else { return };
    let mut db = AssetDatabase::new();
    let mut s = Scene::new();
    let quad = s.create("Quad", None);
    let id = s.add_component(quad, "MeshRenderer").unwrap();
    {
        let mr = s.get_as_mut::<MeshRenderer>(id).unwrap();
        mr.mesh = "builtin:Quad".into();
        mr.material = "builtin:Unlit".into();
        mr.tint = Color::rgba(0.5, 0.5, 0.5, 1.0);
    }
    s.transform_mut(quad).local_scale = Vec3::new(4.0, 4.0, 1.0);

    let mut rt = r.create_render_target(64, 64);
    let mut vp = ortho_view(Vec3::new(0.0, 0.0, -5.0), Vec3::ZERO, 6.0);
    r.render_scene(&mut db, &mut s, &vp, &mut rt);
    let plain = centre(&r, &rt, 0); // sRGB(0.5^2.2) round trip: ~128
    assert!(plain > 120 && plain < 136, "plain {plain}");

    vp.post.enabled = true;
    vp.post.tonemap = 0;
    vp.post.bloom = false;
    vp.post.exposure = 1.0;
    r.render_scene(&mut db, &mut s, &vp, &mut rt);
    let identity = centre(&r, &rt, 0);
    assert!((identity - plain).abs() <= 3, "HDR path with identity settings: {identity}, plain {plain}");

    vp.post.exposure = 2.0;
    r.render_scene(&mut db, &mut s, &vp, &mut rt);
    let bright = centre(&r, &rt, 0); // linear 0.2176 * 2 -> sRGB ~ 0.68
    println!("exposure 2: {bright} (plain {plain})");
    assert!(bright > 165 && bright < 185, "exposure 2: {bright}");

    vp.post.tonemap = 1; // ACES + bloom must run without trouble
    vp.post.bloom = true;
    vp.post.bloom_threshold = 0.1;
    r.render_scene(&mut db, &mut s, &vp, &mut rt);
    let aces = centre(&r, &rt, 0);
    assert!(aces > 60, "ACES + bloom: {aces}");
}

#[test]
fn texture_import_settings_and_filtering() {
    // FR-AST-04
    register_builtin_components();
    let (dir, mut db) = project();
    let root: &Path = dir.path();
    assert!(save_png(&root.join("Assets/big.png"), 64, 32, &vec![255u8; 64 * 32 * 4]));
    assert!(save_png(&root.join("Assets/halves.png"), 2, 1, &[0, 0, 0, 255, 255, 255, 255, 255])); // black | white
    db.refresh();
    let big_ref = db.ref_from_path("Assets/big.png");

    let t0 = db.load_texture(&big_ref).expect("big.png");
    assert!(t0.width == 64 && t0.srgb && t0.mipmaps);
    let mut s = db.texture_import_settings("Assets/big.png");
    assert_eq!(s, TextureImportSettings::default()); // no importer block yet: defaults
    s.texture_type = 1; // NormalMap
    s.max_size = 32;
    s.mipmaps = false;
    s.wrap = 1;
    s.filter = 0;
    assert!(db.set_texture_import_settings("Assets/big.png", &s));
    assert_eq!(db.texture_import_settings("Assets/big.png"), s);
    db.refresh(); // rescans keep the importer block
    assert_eq!(db.texture_import_settings("Assets/big.png"), s);
    let t1 = db.load_texture(&big_ref).expect("reimported big.png");
    assert!(!Arc::ptr_eq(&t0, &t1));
    assert!(t1.width == 32 && t1.height == 16 && t1.source_width == 64, "{}x{}", t1.width, t1.height);
    assert!(!t1.srgb && !t1.mipmaps && t1.wrap_mode == 1 && t1.filter_mode == 0);

    // Point vs bilinear filtering of a 2x1 black|white texture stretched over the view.
    let halves_ref = db.ref_from_path("Assets/halves.png");
    let mat_path = db.create_material_asset("Assets", "Halves");
    let mat_ref = db.ref_from_path(&mat_path);
    let mat = Material { shader: "Unlit".into(), albedo_map: halves_ref, ..Default::default() };
    assert!(db.save_material(&mat_ref, &mat));

    let Some(mut r) = renderer() else { return };
    let mut rt = r.create_render_target(64, 64);
    let vp = ortho_view(Vec3::new(0.0, 0.0, -5.0), Vec3::ZERO, 2.0);
    let mut sc = Scene::new();
    let q = sc.create("Quad", None);
    let id = sc.add_component(q, "MeshRenderer").unwrap();
    {
        let mr = sc.get_as_mut::<MeshRenderer>(id).unwrap();
        mr.mesh = "builtin:Quad".into();
        mr.material = mat_ref;
    }
    sc.transform_mut(q).local_scale = Vec3::new(2.0, 2.0, 1.0);
    let mut sample = |db: &mut AssetDatabase, filter: i32| {
        let hs = TextureImportSettings { filter, mipmaps: false, wrap: 1, ..Default::default() };
        assert!(db.set_texture_import_settings("Assets/halves.png", &hs));
        r.render_scene(db, &mut sc, &vp, &mut rt);
        let px = r.readback_rgba(&rt).unwrap();
        px[(32 * 64 + 24) * 4] as i32 // left half, near the middle
    };
    let point = sample(&mut db, 0);
    let bilinear = sample(&mut db, 1);
    println!("texture filter at u=0.39: point {point}, bilinear {bilinear}");
    assert!(point < 10 && bilinear > 60, "point {point}, bilinear {bilinear}");
}
