//! Port of tests/smoke_lighting.cpp: physically based shading (metallic / roughness) and shadows of directional,
//! spot and point lights (every cube face of a point light).

use serde_json::json;
use std::sync::Arc;

use zengine_assets::{AssetDatabase, Material, Texture};
use zengine_math::{Color, Mat4, Quat, Vec3};
use zengine_render::{RenderTarget, Renderer, ViewParams};
use zengine_scene::components::{Light, MeshRenderer, register_builtin_components};
use zengine_scene::{InstanceBatch, Scene};

const SIZE: usize = 64;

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

/// A camera looking along `fwd` at a wall 3 units away; everything is placed in the camera's frame:
/// x to the right, y up, z along the view (the camera is at z = -8).
#[derive(Clone, Copy)]
struct Rig {
    fwd: Vec3,
    up: Vec3,
    right: Vec3,
}

impl Rig {
    fn new(f: Vec3, u: Vec3) -> Self {
        let (fwd, up) = (f.normalize(), u.normalize());
        Self { fwd, up, right: up.cross(fwd) }
    }
    fn p(&self, x: f32, y: f32, z: f32) -> Vec3 {
        self.right * x + self.up * y + self.fwd * z
    }
    fn rot(&self) -> Quat {
        Quat::look_rotation(self.fwd, self.up)
    }
}

struct Harness {
    r: Renderer,
    rt: RenderTarget,
}

impl Harness {
    fn new() -> Option<Self> {
        let r = renderer()?;
        let rt = r.create_render_target(SIZE as u32, SIZE as u32);
        Some(Self { r, rt })
    }

    /// Renders `sc` from the rig's camera and returns the pixels.
    fn render(&mut self, db: &mut AssetDatabase, sc: &mut Scene, rig: &Rig, shadows: bool) -> Vec<u8> {
        let cam = rig.p(0.0, 0.0, -8.0);
        let vp = ViewParams {
            view: Mat4::look_at_lh(cam, cam + rig.fwd, rig.up),
            proj: Mat4::ortho_lh(12.0, 12.0, 0.1, 30.0),
            camera_pos: cam,
            clear_color: Color::BLACK,
            use_skybox: false,
            draw_debug_lines: false,
            shadows,
            ..Default::default()
        };
        self.r.render_scene(db, sc, &vp, &mut self.rt);
        self.r.readback_rgba(&self.rt).unwrap()
    }
}

/// Red channel of the pixel showing the rig's (x, y) on the wall.
fn at(px: &[u8], x: f32, y: f32) -> i32 {
    let col = (SIZE as f32 * 0.5 + x * SIZE as f32 / 12.0).round().clamp(0.0, SIZE as f32 - 1.0) as usize;
    let row = (SIZE as f32 * 0.5 - y * SIZE as f32 / 12.0).round().clamp(0.0, SIZE as f32 - 1.0) as usize;
    px[(row * SIZE + col) * 4] as i32
}

/// A wall behind a small occluder and one light in front of both; the occluder's shadow falls to the right of it.
fn shadow_scene(rig: &Rig, light_type: i32, shadows: bool, wall_receives: bool, shadow_strength: Option<f32>) -> Scene {
    let mut sc = Scene::new();
    sc.settings.ambient = Color::BLACK;
    sc.settings.light_falloff = 0; // the light stays bright over the distances here
    let wall = sc.create("Wall", None);
    let id = sc.add_component(wall, "MeshRenderer").unwrap();
    {
        let wr = sc.get_as_mut::<MeshRenderer>(id).unwrap();
        wr.mesh = "builtin:Quad".into();
        wr.receive_shadows = wall_receives;
    }
    {
        let mut t = sc.transform_mut(wall);
        t.local_position = rig.p(0.0, 0.0, 3.0);
        t.local_rotation = rig.rot();
        t.local_scale = Vec3::new(12.0, 12.0, 1.0);
    }
    let block = sc.create("Block", None);
    let id = sc.add_component(block, "MeshRenderer").unwrap();
    sc.get_as_mut::<MeshRenderer>(id).unwrap().mesh = "builtin:Cube".into();
    {
        let mut t = sc.transform_mut(block);
        t.local_position = rig.p(0.5, 0.0, -1.5);
        t.local_scale = Vec3::new(0.4, 0.4, 0.4);
    }
    let l = sc.create("Light", None);
    let id = sc.add_component(l, "Light").unwrap();
    {
        let li = sc.get_as_mut::<Light>(id).unwrap();
        li.light_type = light_type;
        li.intensity = 1.0;
        li.range = 30.0;
        li.spot_angle = 80.0;
        li.shadows = shadows;
        if let Some(s) = shadow_strength {
            li.shadow_strength = s;
        }
    }
    // A directional light is tilted so that the block's shadow falls beside it, where the camera sees the wall.
    let mut t = sc.transform_mut(l);
    t.local_rotation =
        if light_type == 0 { Quat::look_rotation(rig.fwd + rig.right * 0.25, rig.up) } else { rig.rot() };
    t.local_position = if light_type == 0 { rig.p(0.0, 0.0, -6.0) } else { rig.p(0.0, 0.0, -3.0) };
    drop(t);
    sc
}

#[test]
fn material_round_trip_and_legacy_conversion() {
    let m = Material {
        metallic: 0.75,
        roughness: 0.2,
        metallic_roughness_map: "mr-ref".into(),
        occlusion_map: "ao-ref".into(),
        occlusion_strength: 0.5,
        emission_map: "em-ref".into(),
        ..Default::default()
    };
    let back = Material::from_json(&m.to_json(), "m");
    assert_eq!(back.emission_map, "em-ref");
    // No emission map: the key is not written (material files stay as they were).
    assert!(Material::default().to_json().get("emissionMap").is_none());
    assert!((back.metallic - 0.75).abs() < 1e-5 && (back.roughness - 0.2).abs() < 1e-5);
    assert_eq!(back.metallic_roughness_map, "mr-ref");
    assert_eq!(back.occlusion_map, "ao-ref");
    assert!((back.occlusion_strength - 0.5).abs() < 1e-5);

    // A material saved before physically based shading.
    let old = Material::from_json(&json!({"shininess": 32.0}), "old");
    assert!(old.metallic == 0.0 && old.roughness > 0.45 && old.roughness < 0.55, "roughness {}", old.roughness);
    let sharp = Material::from_json(&json!({"shininess": 256.0}), "sharp");
    assert!(sharp.roughness < old.roughness - 0.15, "{} vs {}", sharp.roughness, old.roughness);
}

#[test]
fn emission_maps_multiply_the_emission_colour() {
    register_builtin_components();
    let Some(mut h) = Harness::new() else { return };
    let rig = Rig::new(Vec3::FORWARD, Vec3::UP);
    let mut db = AssetDatabase::new();
    for (name, v) in [("white", 255u8), ("black", 0)] {
        let t = Texture { width: 1, height: 1, mipmaps: false, rgba: vec![v, v, v, 255], ..Default::default() };
        db.register_transient_texture(&format!("test:{name}"), Some(Arc::new(t)));
    }
    let mut glow = |db: &mut AssetDatabase, map: &str| {
        let m = Material {
            shader: "Unlit".into(),
            color: Color::BLACK,
            emission: Color::rgba(1.0, 0.0, 0.0, 1.0),
            emission_map: map.into(),
            ..Default::default()
        };
        db.register_transient_material("test:glow", Some(Arc::new(m)));
        let mut sc = Scene::new();
        pbr_quad(&mut sc, "test:glow");
        at(&h.render(db, &mut sc, &rig, false), 0.0, 0.0)
    };
    assert!(glow(&mut db, "") > 200, "the emission colour alone");
    assert!(glow(&mut db, "test:white") > 200);
    assert!(glow(&mut db, "test:black") < 10, "a black emission map turns the emission off");
}

/// A project with one material asset; returns (dir, db, material ref).
fn project() -> (tempfile::TempDir, AssetDatabase, String) {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("Assets")).unwrap();
    let mut db = AssetDatabase::new();
    db.set_project_root(dir.path());
    db.refresh();
    let path = db.create_material_asset("Assets", "Pbr");
    let mat_ref = db.ref_from_path(&path);
    assert!(!mat_ref.is_empty());
    (dir, db, mat_ref)
}

/// A 12x12 quad with the material `mat_ref`.
fn pbr_quad(sc: &mut Scene, mat_ref: &str) {
    let q = sc.create("Quad", None);
    let id = sc.add_component(q, "MeshRenderer").unwrap();
    {
        let mr = sc.get_as_mut::<MeshRenderer>(id).unwrap();
        mr.mesh = "builtin:Quad".into();
        mr.material = mat_ref.into();
    }
    sc.transform_mut(q).local_scale = Vec3::new(12.0, 12.0, 1.0);
}

#[test]
fn pbr_metallic_roughness() {
    // Metals have no diffuse, roughness widens the highlight.
    register_builtin_components();
    let (_dir, mut db, mat_ref) = project();
    let Some(mut h) = Harness::new() else { return };
    let rig = Rig::new(Vec3::FORWARD, Vec3::UP);
    let mut lit = |db: &mut AssetDatabase, metallic: f32, roughness: f32, light_travel: Vec3| {
        let m = Material { color: Color::rgba(0.8, 0.8, 0.8, 1.0), metallic, roughness, ..Default::default() };
        db.invalidate_caches();
        assert!(db.save_material(&mat_ref, &m));
        let mut sc = Scene::new();
        sc.settings.ambient = Color::BLACK;
        sc.settings.sky_top = Color::BLACK;
        sc.settings.sky_horizon = Color::BLACK;
        sc.settings.sky_ground = Color::BLACK;
        pbr_quad(&mut sc, &mat_ref);
        let l = sc.create("Light", None);
        let id = sc.add_component(l, "Light").unwrap();
        {
            let li = sc.get_as_mut::<Light>(id).unwrap();
            li.light_type = 0;
            li.shadows = false;
        }
        sc.transform_mut(l).local_rotation = Quat::look_rotation(light_travel.normalize(), Vec3::UP);
        at(&h.render(db, &mut sc, &rig, false), 0.0, 0.0)
    };
    // Light from the upper right: the half vector is 30 degrees away from the normal.
    let dielectric = lit(&mut db, 0.0, 0.9, Vec3::new(-0.866, 0.0, 0.5));
    let metal = lit(&mut db, 1.0, 0.9, Vec3::new(-0.866, 0.0, 0.5));
    println!("rough surface under a tilted light: dielectric {dielectric}, metal {metal}");
    assert!(dielectric > metal + 30, "dielectric {dielectric}, metal {metal}");

    // Light straight along the view: the highlight is at its strongest; a smooth metal is much brighter than a rough
    // one.
    let smooth = lit(&mut db, 1.0, 0.1, Vec3::FORWARD);
    let rough = lit(&mut db, 1.0, 0.9, Vec3::FORWARD);
    println!("highlight: smooth {smooth}, rough {rough}");
    assert!(smooth > rough + 30, "smooth {smooth}, rough {rough}");

    // A smooth metal reflects the sky even where no light shines: ambient only.
    let mut m = Material { color: Color::WHITE, metallic: 1.0, roughness: 0.3, ..Default::default() };
    db.invalidate_caches();
    assert!(db.save_material(&mat_ref, &m));
    let mut sc = Scene::new();
    sc.settings.ambient = Color::BLACK;
    let grey = Color::rgba(0.8, 0.8, 0.8, 1.0);
    sc.settings.sky_top = grey;
    sc.settings.sky_horizon = grey;
    sc.settings.sky_ground = grey;
    pbr_quad(&mut sc, &mat_ref);
    let reflected = at(&h.render(&mut db, &mut sc, &rig, false), 0.0, 0.0);
    println!("metal under a bright sky, no lights: {reflected}");
    assert!(reflected > 100, "metal under a bright sky: {reflected}");
    m.metallic = 0.0;
    db.invalidate_caches();
    assert!(db.save_material(&mat_ref, &m));
    let plastic = at(&h.render(&mut db, &mut sc, &rig, false), 0.0, 0.0);
    println!("dielectric under the same sky: {plastic}");
    assert!(plastic < reflected - 40, "dielectric {plastic}, metal {reflected}");
}

const SHADOW_X: f32 = 1.6;
const LIT_X: f32 = -2.0;

#[test]
fn shadows_directional_spot_point() {
    register_builtin_components();
    let mut db = AssetDatabase::new();
    let Some(mut h) = Harness::new() else { return };
    let rig = Rig::new(Vec3::FORWARD, Vec3::UP);
    // The block (x 0.3..0.7) shades the wall around x = 1.6 for all three light types.
    for (ty, name) in [(0, "directional"), (1, "point"), (2, "spot")] {
        let off = h.render(&mut db, &mut shadow_scene(&rig, ty, false, true, None), &rig, false);
        let on = h.render(&mut db, &mut shadow_scene(&rig, ty, true, true, None), &rig, true);
        let (lit_off, lit_on) = (at(&off, SHADOW_X, 0.0), at(&on, SHADOW_X, 0.0));
        let (far_off, far_on) = (at(&off, LIT_X, 0.0), at(&on, LIT_X, 0.0));
        println!("{name} shadow at x=1.6: off {lit_off}, on {lit_on}; unshadowed side: off {far_off}, on {far_on}");
        assert!(lit_off > 80, "{name}: wall at x=1.6 without shadows: {lit_off}");
        assert!(lit_on < lit_off - 50, "{name}: the block must shade the wall: off {lit_off}, on {lit_on}");
        assert!((far_on - far_off).abs() <= 3, "{name}: the rest of the wall changed: {far_off} -> {far_on}");
        // A wall that does not receive shadows stays lit; a light with zero strength casts none.
        let no_recv = h.render(&mut db, &mut shadow_scene(&rig, ty, true, false, None), &rig, true);
        let v = at(&no_recv, SHADOW_X, 0.0);
        assert!(v > lit_off - 6, "{name}: wall without receiveShadows: {v}, unshadowed {lit_off}");
        let zero = h.render(&mut db, &mut shadow_scene(&rig, ty, true, true, Some(0.0)), &rig, true);
        let v = at(&zero, SHADOW_X, 0.0);
        assert!(v > lit_off - 6, "{name}: shadowStrength 0: {v}, unshadowed {lit_off}");
    }
}

/// An ECS instance batch casts shadows from each instance's place: the block is instance 2000 of 3000 (a later
/// chunk of the batch), the others are far to the side, out of the shadow maps.
#[test]
fn instance_batches_cast_shadows() {
    register_builtin_components();
    let mut db = AssetDatabase::new();
    let Some(mut h) = Harness::new() else { return };
    let rig = Rig::new(Vec3::FORWARD, Vec3::UP);
    let scene = || {
        let mut sc = shadow_scene(&rig, 0, true, true, None);
        let block = sc.find_by_name("Block").unwrap();
        sc.destroy_immediate(block);
        let size = Vec3::new(0.4, 0.4, 0.4);
        let matrices = (0..3000)
            .map(|i| {
                let p = if i == 2000 {
                    rig.p(0.5, 0.0, -1.5)
                } else {
                    rig.p(100.0 + (i % 55) as f32 * 0.2, (i / 55) as f32 * 0.2, 8.0)
                };
                Mat4::trs(p, Quat::IDENTITY, size)
            })
            .collect();
        sc.set_instances(vec![InstanceBatch {
            mesh: "builtin:Cube".into(),
            material: String::new(),
            matrices,
            layer: 0,
            cast_shadows: true,
            receive_shadows: true,
            ..Default::default()
        }]);
        sc
    };
    let off = h.render(&mut db, &mut scene(), &rig, false);
    let on = h.render(&mut db, &mut scene(), &rig, true);
    let (lit_off, lit_on) = (at(&off, SHADOW_X, 0.0), at(&on, SHADOW_X, 0.0));
    assert!(lit_off > 80, "wall at x=1.6 without shadows: {lit_off}");
    assert!(lit_on < lit_off - 50, "the instance must shade the wall: off {lit_off}, on {lit_on}");
    let (far_off, far_on) = (at(&off, LIT_X, 0.0), at(&on, LIT_X, 0.0));
    assert!((far_on - far_off).abs() <= 3, "the rest of the wall changed: {far_off} -> {far_on}");
}

/// The left half of a quad (or the part of small u) solid, the rest holes.
fn half_holes(db: &mut AssetDatabase, double_sided: bool) {
    let rgba = [255u8, 255, 0, 0].iter().flat_map(|&a| [255, 255, 255, a]).collect();
    let t = Texture { width: 4, height: 1, mipmaps: false, rgba, ..Default::default() };
    db.register_transient_texture("test:half", Some(Arc::new(t)));
    let m = Material { blend_mode: 1, cutoff: 0.5, double_sided, albedo_map: "test:half".into(), ..Default::default() };
    db.register_transient_material("test:cutout", Some(Arc::new(m)));
}

/// Light comes through the holes of a cutout caster, whichever way it is drawn; solid casters next to it stay solid.
#[test]
fn cutout_casters_let_light_through_their_holes() {
    register_builtin_components();
    let Some(mut h) = Harness::new() else { return };
    let rig = Rig::new(Vec3::FORWARD, Vec3::UP);
    let mut db = AssetDatabase::new();
    // A solid cube at x = -3, its shadow at about -1.9. The quad is 2 wide around 0: x < 0 solid, the shadow moves by
    // 1.125, so that the solid half shades 0.125..1.125 (seen through the holes) and the holes 1.125..2.125.
    let quad_at = rig.p(0.0, 0.0, -1.5);
    let quad_size = Vec3::new(2.0, 2.0, 1.0);
    let bare = || {
        let mut sc = shadow_scene(&rig, 0, true, true, None);
        let block = sc.find_by_name("Block").unwrap();
        sc.transform_mut(block).local_position = rig.p(-3.0, 0.0, -1.5);
        sc
    };
    let quad = |sc: &mut Scene, rotation: Quat, tint: Color| {
        let go = sc.create("Quad", None);
        let id = sc.add_component(go, "MeshRenderer").unwrap();
        {
            let m = sc.get_as_mut::<MeshRenderer>(id).unwrap();
            m.mesh = "builtin:Quad".into();
            m.material = "test:cutout".into();
            m.tint = tint;
        }
        let mut t = sc.transform_mut(go);
        t.local_position = quad_at;
        t.local_rotation = rotation;
        t.local_scale = quad_size;
    };
    half_holes(&mut db, false);
    let (solid_x, holes_x, cube_x) = (0.6, 1.6, -1.9);
    let lit = at(&h.render(&mut db, &mut bare(), &rig, false), holes_x, 0.0);
    assert!(lit > 80, "the wall without shadows: {lit}");

    let mut plain = bare();
    quad(&mut plain, rig.rot(), Color::WHITE);
    let on = h.render(&mut db, &mut plain, &rig, true);
    assert!(at(&on, solid_x, 0.0) < lit - 50, "the solid half shades the wall: {}, {lit} lit", at(&on, solid_x, 0.0));
    assert!(at(&on, holes_x, 0.0) > lit - 10, "the holes let the light through: {}, {lit} lit", at(&on, holes_x, 0.0));
    assert!(at(&on, cube_x, 0.0) < lit - 50, "the solid cube still casts: {}", at(&on, cube_x, 0.0));

    // Instance chunks: the quad is instance 2000 of 3000, the others are out of the shadow maps.
    let mut batch = bare();
    let matrices = (0..3000)
        .map(|i| {
            let p = if i == 2000 { quad_at } else { rig.p(100.0 + (i % 55) as f32 * 3.0, (i / 55) as f32 * 3.0, 8.0) };
            Mat4::trs(p, rig.rot(), quad_size)
        })
        .collect();
    batch.set_instances(vec![InstanceBatch {
        mesh: "builtin:Quad".into(),
        material: "test:cutout".into(),
        matrices,
        layer: 0,
        cast_shadows: true,
        receive_shadows: true,
        ..Default::default()
    }]);
    let on = h.render(&mut db, &mut batch, &rig, true);
    assert!(at(&on, solid_x, 0.0) < lit - 50, "instances: solid {}, {lit} lit", at(&on, solid_x, 0.0));
    assert!(at(&on, holes_x, 0.0) > lit - 10, "instances: holes {}, {lit} lit", at(&on, holes_x, 0.0));

    // The tint's alpha counts as in the picture: below the cutoff nothing is left of the quad.
    let mut faded = bare();
    quad(&mut faded, rig.rot(), Color::rgba(1.0, 1.0, 1.0, 0.2));
    let on = h.render(&mut db, &mut faded, &rig, true);
    assert!(at(&on, solid_x, 0.0) > lit - 10, "a quad cut away by its tint: {}, {lit} lit", at(&on, solid_x, 0.0));

    // A double-sided quad seen from behind by the light (and mirrored by that: its solid half is at x > 0) casts too.
    half_holes(&mut db, true);
    let mut behind = bare();
    quad(&mut behind, Quat::look_rotation(rig.fwd * -1.0, rig.up), Color::WHITE);
    let on = h.render(&mut db, &mut behind, &rig, true);
    assert!(at(&on, holes_x, 0.0) < lit - 50, "double-sided, from behind: {}, {lit} lit", at(&on, holes_x, 0.0));
}

/// A solid double-sided caster shades what is behind it whichever side the light sees, a one-sided one only from its
/// front; both kinds may share a mesh.
#[test]
fn double_sided_casters_cast_from_both_sides() {
    register_builtin_components();
    let Some(mut h) = Harness::new() else { return };
    let rig = Rig::new(Vec3::FORWARD, Vec3::UP);
    let mut db = AssetDatabase::new();
    for (name, double_sided) in [("test:one", false), ("test:two", true)] {
        db.register_transient_material(name, Some(Arc::new(Material { double_sided, ..Default::default() })));
    }
    let bare = || {
        let mut sc = shadow_scene(&rig, 0, true, true, None);
        let block = sc.find_by_name("Block").unwrap();
        sc.destroy_immediate(block);
        sc
    };
    let front = rig.rot();
    let behind = Quat::look_rotation(rig.fwd * -1.0, rig.up);
    let size = Vec3::new(2.0, 2.0, 1.0);
    let quad = |sc: &mut Scene, material: &str, y: f32, rotation: Quat| {
        let go = sc.create("Quad", None);
        let id = sc.add_component(go, "MeshRenderer").unwrap();
        {
            let m = sc.get_as_mut::<MeshRenderer>(id).unwrap();
            m.mesh = "builtin:Quad".into();
            m.material = material.into();
        }
        let mut t = sc.transform_mut(go);
        t.local_position = rig.p(0.0, y, -1.5);
        t.local_rotation = rotation;
        t.local_scale = size;
    };
    // The quads are 2 wide around x = 0 and the light moves their shadows by 1.125: x = 1.6 is the shadow, right of them.
    let x = 1.6;
    let lit = at(&h.render(&mut db, &mut bare(), &rig, false), x, 3.0);
    assert!(lit > 80, "the wall without shadows: {lit}");

    let mut sc = bare();
    quad(&mut sc, "test:two", 3.0, behind);
    quad(&mut sc, "test:one", -3.0, behind);
    quad(&mut sc, "test:one", 0.0, front);
    let on = h.render(&mut db, &mut sc, &rig, true);
    assert!(at(&on, x, 3.0) < lit - 50, "double-sided from behind: {}, {lit} lit", at(&on, x, 3.0));
    assert!(at(&on, x, -3.0) > lit - 10, "one-sided from behind: {}, {lit} lit", at(&on, x, -3.0));
    assert!(at(&on, x, 0.0) < lit - 50, "one-sided from the front: {}, {lit} lit", at(&on, x, 0.0));

    // Instance chunks: a quad is instance 2000 of 3000, the others are out of the shadow maps.
    let batch = |y: f32, material: &str| {
        let matrices = (0..3000)
            .map(|i| {
                let p = if i == 2000 {
                    rig.p(0.0, y, -1.5)
                } else {
                    rig.p(100.0 + (i % 55) as f32 * 3.0, (i / 55) as f32 * 3.0, 8.0)
                };
                Mat4::trs(p, behind, size)
            })
            .collect();
        InstanceBatch {
            mesh: "builtin:Quad".into(),
            material: material.into(),
            matrices,
            layer: 0,
            cast_shadows: true,
            receive_shadows: true,
            ..Default::default()
        }
    };
    let mut sc = bare();
    sc.set_instances(vec![batch(3.0, "test:two"), batch(-3.0, "test:one")]);
    let on = h.render(&mut db, &mut sc, &rig, true);
    assert!(at(&on, x, 3.0) < lit - 50, "double-sided instances: {}, {lit} lit", at(&on, x, 3.0));
    assert!(at(&on, x, -3.0) > lit - 10, "one-sided instances: {}, {lit} lit", at(&on, x, -3.0));
}

#[test]
fn point_light_shadow_cube_faces() {
    // The same arrangement seen along every axis must shade the wall.
    register_builtin_components();
    let mut db = AssetDatabase::new();
    let Some(mut h) = Harness::new() else { return };
    let axes = [
        (Vec3::new(0.0, 0.0, 1.0), Vec3::UP, "+Z"),
        (Vec3::new(0.0, 0.0, -1.0), Vec3::UP, "-Z"),
        (Vec3::new(1.0, 0.0, 0.0), Vec3::UP, "+X"),
        (Vec3::new(-1.0, 0.0, 0.0), Vec3::UP, "-X"),
        (Vec3::new(0.0, 1.0, 0.0), Vec3::FORWARD, "+Y"),
        (Vec3::new(0.0, -1.0, 0.0), Vec3::FORWARD, "-Y"),
    ];
    for (f, u, name) in axes {
        let rg = Rig::new(f, u);
        let off = h.render(&mut db, &mut shadow_scene(&rg, 1, false, true, None), &rg, false);
        let on = h.render(&mut db, &mut shadow_scene(&rg, 1, true, true, None), &rg, true);
        let (a, b) = (at(&off, SHADOW_X, 0.0), at(&on, SHADOW_X, 0.0));
        println!("point light towards {name}: off {a}, on {b}");
        assert!(a > 80 && b < a - 50, "point light towards {name}: off {a}, on {b}");
    }
}

#[test]
fn directional_shadows_keep_static_depth_and_follow_view_filters() {
    register_builtin_components();
    let mut db = AssetDatabase::new();
    let Some(mut h) = Harness::new() else { return };
    let rig = Rig::new(Vec3::FORWARD, Vec3::UP);
    let mut sc = shadow_scene(&rig, 0, true, true, None);
    let block = sc.find_by_name("Block").unwrap();
    let hidden = zengine_core::FastSet::from_iter([block]);
    let cam = rig.p(0., 0., -8.);
    let mut vp = ViewParams {
        view: Mat4::look_at_lh(cam, cam + rig.fwd, rig.up),
        proj: Mat4::ortho_lh(12., 12., 0.1, 30.),
        camera_pos: cam,
        use_skybox: false,
        shadows: true,
        shadow_cascades: 4,
        shadow_distance: 30.,
        ..Default::default()
    };
    let mut frame = |h: &mut Harness, sc: &mut Scene, vp: &ViewParams<'_>| {
        h.r.render_scene(&mut db, sc, vp, &mut h.rt);
        let px = h.r.readback_rgba(&h.rt).unwrap();
        (at(&px, SHADOW_X, 0.), h.r.stats().shadow_passes)
    };
    let (dark, passes) = frame(&mut h, &mut sc, &vp);
    assert_eq!(passes, 4);
    // Hiding a caster leaves its transform and draw-list version intact. A different
    // shadow must appear even if all four snapped cascade matrices stayed identical.
    vp.hidden = Some(&hidden);
    let (lit, passes) = frame(&mut h, &mut sc, &vp);
    assert!(lit > dark + 50 && passes > 0, "hidden: {dark} -> {lit}, {passes} passes");
    vp.hidden = None;
    assert_eq!(frame(&mut h, &mut sc, &vp).0, dark);
    for _ in 0..8 {
        assert_eq!(frame(&mut h, &mut sc, &vp), (dark, 0));
    }
    // A one-frame capture writes the same depth array with a different set of casters.
    h.r.set_frame_capture(true, -1);
    vp.hidden = Some(&hidden);
    assert_eq!(frame(&mut h, &mut sc, &vp), (lit, 4));
    h.r.set_frame_capture(false, -1);
    vp.hidden = None;
    assert_eq!(frame(&mut h, &mut sc, &vp), (dark, 4));
    vp.config.shadow_depth_bias += 1;
    assert_eq!(frame(&mut h, &mut sc, &vp).1, 4);
    assert_eq!(frame(&mut h, &mut sc, &vp).1, 0);
    sc.transform_mut(block).local_position = rig.p(-4.5, 4.5, -1.5);
    assert!(frame(&mut h, &mut sc, &vp).0 > dark + 50);
    vp.camera_pos.x += 2.;
    vp.view = Mat4::look_at_lh(vp.camera_pos, vp.camera_pos + rig.fwd, rig.up);
    assert!(frame(&mut h, &mut sc, &vp).1 > 0);
}

#[test]
fn shadow_distance_follows_camera_even_when_light_matrices_do_not_move() {
    register_builtin_components();
    let mut db = AssetDatabase::new();
    let Some(mut h) = Harness::new() else { return };
    let rig = Rig::new(Vec3::FORWARD, Vec3::UP);
    for (light, faces) in [(0, 1), (1, 6), (2, 1)] {
        let mut sc = shadow_scene(&rig, light, true, true, None);
        let block = sc.find_by_name("Block").unwrap();
        sc.set_active(block, false);
        sc.set_instances(vec![InstanceBatch {
            mesh: "builtin:Cube".into(),
            material: "builtin:Default".into(),
            matrices: vec![Mat4::trs(rig.p(0.5, 0., -1.5), Quat::IDENTITY, Vec3::new(0.4, 0.4, 0.4))],
            cast_shadows: true,
            shadow_distance: 9.,
            ..Default::default()
        }]);
        let mut frame = |z| {
            let camera_pos = rig.p(0., 0., z);
            let vp = ViewParams {
                camera_pos,
                view: Mat4::look_at_lh(camera_pos, camera_pos + rig.fwd, rig.up),
                proj: Mat4::ortho_lh(12., 12., 0.1, 30.),
                use_skybox: false,
                shadows: true,
                shadow_cascades: 1,
                ..Default::default()
            };
            h.r.render_scene(&mut db, &mut sc, &vp, &mut h.rt);
            let px = h.r.readback_rgba(&h.rt).unwrap();
            (at(&px, SHADOW_X, 0.), h.r.stats().shadow_passes)
        };
        let (dark, passes) = frame(-8.);
        assert_eq!(passes, faces);
        assert_eq!(frame(-8.), (dark, 0));
        let (lit, passes) = frame(-16.);
        assert!(lit > dark + 50 && passes == faces, "light {light}: {dark} -> {lit}, {passes} passes");
        assert_eq!(frame(-16.), (lit, 0));
        assert_eq!(frame(-8.), (dark, faces));
    }
}

#[test]
fn local_shadows_drawn_again_only_when_something_moves() {
    register_builtin_components();
    let mut db = AssetDatabase::new();
    let Some(mut h) = Harness::new() else { return };
    let rig = Rig::new(Vec3::FORWARD, Vec3::UP);
    for (light_type, faces) in [(1, 6), (2, 1)] {
        let unshadowed = h.render(&mut db, &mut shadow_scene(&rig, light_type, false, true, None), &rig, true);
        let lit = at(&unshadowed, SHADOW_X, 0.0);
        let mut sc = shadow_scene(&rig, light_type, true, true, None);
        let mut frame = |h: &mut Harness, sc: &mut Scene| {
            let px = h.render(&mut db, sc, &rig, true);
            (at(&px, SHADOW_X, 0.0), h.r.stats().shadow_passes)
        };
        let (first, passes) = frame(&mut h, &mut sc);
        assert!(
            first < lit - 50 && passes == faces,
            "light {light_type}: {first} shadowed ({lit} lit), {passes} passes"
        );
        let (kept, passes) = frame(&mut h, &mut sc);
        assert!(kept == first && passes == 0, "light {light_type} unchanged: {kept}, {passes} passes");
        // The block moves out of the light: its shadow goes.
        let block = sc.find_by_name("Block").unwrap();
        sc.transform_mut(block).local_position = rig.p(-4.5, 4.5, -1.5);
        let (gone, passes) = frame(&mut h, &mut sc);
        assert!(
            gone > lit - 10 && passes == faces,
            "light {light_type}, block moved: {gone} ({lit} lit), {passes} passes"
        );
        sc.transform_mut(block).local_position = rig.p(0.5, 0.0, -1.5);
        let (back, _) = frame(&mut h, &mut sc);
        assert_eq!(back, first, "light {light_type}, block back");
        // The light moves: drawn again from there.
        let light = sc.find_by_name("Light").unwrap();
        sc.transform_mut(light).local_position = rig.p(0.1, 0.0, -3.0);
        let (_, passes) = frame(&mut h, &mut sc);
        assert_eq!(passes, faces, "light {light_type} moved");
    }
}

/// The pixels across a shadow edge that are neither lit nor fully shadowed (rows of the image's middle third).
fn penumbra_width(px: &[u8], size: usize) -> usize {
    let mut widest = 0;
    for row in size / 3..size * 2 / 3 {
        let r: Vec<i32> = (0..size).map(|x| px[(row * size + x) * 4] as i32).collect();
        let (lo, hi) = (*r.iter().min().unwrap(), *r.iter().max().unwrap());
        if hi - lo < 40 {
            continue;
        }
        let (a, b) = (lo + (hi - lo) / 10, hi - (hi - lo) / 10);
        widest = widest.max(r.iter().filter(|&&v| v > a && v < b).count());
    }
    widest
}

#[test]
fn light_size_softens_shadows_with_distance() {
    register_builtin_components();
    let Some(mut h) = Harness::new() else { return };
    let rig = Rig::new(Vec3::new(0.0, -1.0, 0.0), Vec3::FORWARD); // looking down at the floor
    let mut db = AssetDatabase::new();
    // (type, light size, position): the shadow's right edge falls beyond the bar, where the camera sees it.
    for (kind, size, at) in [(0, 20.0f32, Vec3::new(0.0, 8.0, 0.0)), (1, 1.0, Vec3::new(-6.0, 8.0, 0.0))] {
        let mut widths = Vec::new();
        for soft in [false, true] {
            let mut sc = Scene::new();
            sc.settings.ambient = Color::BLACK;
            let floor = sc.create("Floor", None);
            sc.add_component(floor, "MeshRenderer").unwrap();
            {
                let mut t = sc.transform_mut(floor);
                t.local_position = Vec3::new(0.0, -0.5, 0.0);
                t.local_scale = Vec3::new(20.0, 1.0, 20.0);
            }
            // A thin bar high above the floor: a long way from caster to receiver.
            let bar = sc.create("Bar", None);
            sc.add_component(bar, "MeshRenderer").unwrap();
            {
                let mut t = sc.transform_mut(bar);
                t.local_position = Vec3::new(-2.0, 3.0, 0.0);
                t.local_scale = Vec3::new(4.0, 0.2, 20.0);
            }
            let l = sc.create("Light", None);
            let id = sc.add_component(l, "Light").unwrap();
            {
                let li = sc.get_as_mut::<Light>(id).unwrap();
                li.light_type = kind;
                li.range = 30.0;
                li.intensity = 2.0;
                if soft {
                    if kind == 0 {
                        li.shadow_angle = size;
                    } else {
                        li.shadow_radius = size;
                    }
                }
            }
            {
                let mut t = sc.transform_mut(l);
                t.local_rotation = Quat::look_rotation(Vec3::new(0.5, -1.0, 0.0).normalize(), Vec3::FORWARD);
                t.local_position = at;
            }
            let px = h.render(&mut db, &mut sc, &rig, true);
            widths.push(penumbra_width(&px, SIZE));
        }
        assert!(widths[1] > widths[0] + 2, "light type {kind}: penumbra {} hard, {} soft", widths[0], widths[1]);
    }
}
