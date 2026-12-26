//! Skinned meshes: a two-bone quad (served by a stand-in for the model importer) follows its bones.

use std::sync::Arc;

use serde_json::json;
use zengine_assets::{AssetDatabase, BlendShape, Material, Mesh, SkinWeight, SubAssetProvider, Texture, Vertex};
use zengine_core::files;
use zengine_math::{Color, DEG2RAD, Mat4, Quat, Vec2, Vec3};
use zengine_render::{Renderer, ViewParams};
use zengine_scene::Scene;
use zengine_scene::components::{
    Light, MeshRenderer, SkinnedMeshRenderer, VertexDeformer, register_builtin_components,
};

const MODEL: &str = "0123456789abcdef0123456789abcdef";

/// A quad 2 units wide: the left half follows bone 0, the right half bone 1 (bind poses: identity).
struct Stub;
impl SubAssetProvider for Stub {
    fn handles(&self, _: &AssetDatabase, guid: &str) -> bool {
        guid == MODEL
    }
    fn mesh(&mut self, _: &mut AssetDatabase, _: &str, sub: &str) -> Option<Arc<Mesh>> {
        let v = |x: f32, y: f32| Vertex {
            position: Vec3::new(x, y, 0.0),
            normal: Vec3::new(0.0, 0.0, -1.0),
            uv: Vec2::new((x + 1.0) * 0.5, 0.0),
        };
        let w = |bone: u8| SkinWeight { joints: [bone, 0, 0, 0], weights: [1.0, 0.0, 0.0, 0.0] };
        let mut m = Mesh {
            name: "strip".into(),
            vertices: vec![
                v(-1.0, -0.5),
                v(-1.0, 0.5),
                v(0.0, 0.5),
                v(0.0, -0.5),
                v(0.0, -0.5),
                v(0.0, 0.5),
                v(1.0, 0.5),
                v(1.0, -0.5),
            ],
            indices: vec![0, 1, 2, 0, 2, 3, 4, 5, 6, 4, 6, 7],
            skin: vec![w(0), w(0), w(0), w(0), w(1), w(1), w(1), w(1)],
            bind_poses: vec![Mat4::IDENTITY, Mat4::IDENTITY],
            ..Default::default()
        };
        if sub == "m0" {
            m.sub_meshes = vec![0..6, 6..12];
        }
        m.recalculate_bounds();
        Some(Arc::new(m))
    }
    fn texture(&mut self, _: &mut AssetDatabase, _: &str, _: &str) -> Option<Arc<Texture>> {
        None
    }
    fn material(&mut self, _: &mut AssetDatabase, _: &str, _: &str) -> Option<Arc<Material>> {
        None
    }
    fn invalidate(&mut self, _: &str) {}
    fn invalidate_all(&mut self) {}
    fn as_any_mut(&mut self) -> &mut dyn std::any::Any {
        self
    }
}

#[test]
fn skinned_slots_reuse_one_pose_and_only_draw_visible_ranges() {
    register_builtin_components();
    let mut r = match Renderer::headless() {
        Ok(r) => r,
        Err(e) if std::env::var_os("CI").is_some() => return eprintln!("skipped: {e}"),
        Err(e) => panic!("{e}"),
    };
    let mut db = AssetDatabase::new();
    db.set_provider(Some(Box::new(Stub)));
    let mut scene = Scene::new();
    let left = scene.create("Left", None);
    let right = scene.create("Right", None);
    let strip = scene.create("Strip", None);
    let id = scene.add_component(strip, "SkinnedMeshRenderer").unwrap();
    let s = scene.get_as_mut::<SkinnedMeshRenderer>(id).unwrap();
    s.mesh = format!("{MODEL}#m0");
    s.bones = json!([{"$ref": left}, {"$ref": right}]);
    s.material = "builtin:Unlit".into();
    s.sub_mesh_mut(0).tint = Color::rgb(1.0, 0.0, 0.0);
    s.sub_mesh_mut(1).material = "builtin:Unlit".into();
    s.sub_mesh_mut(1).tint = Color::rgb(0.0, 1.0, 0.0);
    let mut rt = r.create_render_target(64, 64);
    let eye = Vec3::new(0.0, 0.0, -3.0);
    let vp = ViewParams {
        camera_pos: eye,
        view: Mat4::look_at_lh(eye, Vec3::ZERO, Vec3::UP),
        proj: Mat4::perspective_fov_lh(60.0 * DEG2RAD, 1.0, 0.1, 100.0),
        use_skybox: false,
        clear_color: Color::BLACK,
        ..Default::default()
    };
    let mut check = |scene: &mut Scene, expected| {
        r.render_scene(&mut db, scene, &vp, &mut rt);
        let px = r.readback_rgba(&rt).unwrap();
        let sample = |x: usize, y: usize| {
            let at = (y * 64 + x) * 4;
            [px[at] > 100, px[at + 1] > 100]
        };
        assert_eq!([sample(20, 32), sample(44, 32), sample(44, 14)], expected);
    };
    let (red, green, black) = ([true, false], [false, true], [false, false]);
    check(&mut scene, [red, green, black]);
    scene.get_as_mut::<SkinnedMeshRenderer>(id).unwrap().sub_mesh_mut(0).visible = false;
    scene.transform_mut(right).local_position = Vec3::new(0.0, 1.2, 0.0);
    check(&mut scene, [black, black, green]);
    scene.get_as_mut::<SkinnedMeshRenderer>(id).unwrap().sub_mesh_mut(1).visible = false;
    check(&mut scene, [black, black, black]);
    let s = scene.get_as_mut::<SkinnedMeshRenderer>(id).unwrap();
    s.sub_mesh_mut(0).visible = true;
    s.sub_mesh_mut(1).visible = true;
    check(&mut scene, [red, black, green]);
}

#[test]
fn skinned_mesh_follows_its_bones() {
    register_builtin_components();
    let mut r = match Renderer::headless() {
        Ok(r) => r,
        Err(e) if std::env::var_os("CI").is_some() => return eprintln!("skipped: {e}"),
        Err(e) => panic!("{e}"),
    };
    let mut db = AssetDatabase::new();
    db.set_provider(Some(Box::new(Stub)));
    let mut scene = Scene::new();
    let b0 = scene.create("Bone0", None);
    let b1 = scene.create("Bone1", None);
    let go = scene.create("Strip", None);
    let sm = scene.add_component(go, "SkinnedMeshRenderer").unwrap();
    {
        let s = scene.get_as_mut::<SkinnedMeshRenderer>(sm).unwrap();
        s.mesh = format!("{MODEL}#m0.0");
        s.material = "builtin:Unlit".into();
        s.bones = json!([{"$ref": b0}, {"$ref": b1}]);
    }
    let mut rt = r.create_render_target(64, 64);
    let eye = Vec3::new(0.0, 0.0, -3.0);
    let vp = ViewParams {
        camera_pos: eye,
        view: Mat4::look_at_lh(eye, Vec3::ZERO, Vec3::UP),
        proj: Mat4::perspective_fov_lh(60.0 * DEG2RAD, 1.0, 0.1, 100.0),
        use_skybox: false,
        clear_color: Color::BLACK,
        ..Default::default()
    };
    let lit = |r: &mut Renderer,
               db: &mut AssetDatabase,
               scene: &mut Scene,
               rt: &mut zengine_render::RenderTarget,
               x: usize,
               y: usize| {
        r.render_scene(db, scene, &vp, rt);
        let px = r.readback_rgba(rt).unwrap();
        px[(y * 64 + x) * 4] > 100
    };
    // Rest pose: both halves around the centre line.
    assert!(lit(&mut r, &mut db, &mut scene, &mut rt, 20, 32) && lit(&mut r, &mut db, &mut scene, &mut rt, 44, 32));
    assert_eq!(r.stats().draw_calls, 1);
    // Bone 1 moves up: the right half leaves the centre line, the left half stays.
    scene.transform_mut(b1).local_position = Vec3::new(0.0, 1.2, 0.0);
    assert!(lit(&mut r, &mut db, &mut scene, &mut rt, 20, 32), "left half follows bone 0");
    assert!(!lit(&mut r, &mut db, &mut scene, &mut rt, 44, 32), "right half moved away with bone 1");
    assert!(lit(&mut r, &mut db, &mut scene, &mut rt, 44, 14), "right half is now above");

    // Change the pose of just one bone after the temporal display history has converged.
    let temporal = ViewParams { temporal_upscale: Some((0.67, 0.8)), ..vp };
    for _ in 0..8 {
        r.render_scene(&mut db, &mut scene, &temporal, &mut rt);
    }
    scene.transform_mut(b1).local_position = Vec3::ZERO;
    r.render_scene(&mut db, &mut scene, &temporal, &mut rt);
    let moved = r.readback_rgba(&rt).unwrap();
    assert!(moved[(14 * 64 + 44) * 4] < 30, "the former bone pose leaves no bright trail");
    assert!(moved[(32 * 64 + 44) * 4] > 150, "the returning bone covers its new pixels");
}

/// A wall, the two-bone strip 1.5 in front of it turned by `turn`, and a light that moves its shadow by 1.125 to the
/// right; the strip is 2 wide around x = 0.
fn strip_before_a_wall(material: &str, turn: Quat) -> Scene {
    let mut scene = Scene::new();
    scene.settings.ambient = Color::BLACK;
    let wall = scene.create("Wall", None);
    let id = scene.add_component(wall, "MeshRenderer").unwrap();
    scene.get_as_mut::<MeshRenderer>(id).unwrap().mesh = "builtin:Quad".into();
    {
        let mut t = scene.transform_mut(wall);
        t.local_position = Vec3::new(0.0, 0.0, 3.0);
        t.local_scale = Vec3::new(12.0, 12.0, 1.0);
    }
    let bones: Vec<_> = (0..2)
        .map(|_| {
            let b = scene.create("Bone", None);
            let mut t = scene.transform_mut(b);
            t.local_position = Vec3::new(0.0, 0.0, -1.5);
            t.local_rotation = turn;
            drop(t);
            b
        })
        .collect();
    let go = scene.create("Strip", None);
    let sm = scene.add_component(go, "SkinnedMeshRenderer").unwrap();
    {
        let s = scene.get_as_mut::<SkinnedMeshRenderer>(sm).unwrap();
        s.mesh = format!("{MODEL}#m0.0");
        s.material = material.into();
        s.bones = json!([{"$ref": bones[0]}, {"$ref": bones[1]}]);
    }
    let l = scene.create("Light", None);
    let id = scene.add_component(l, "Light").unwrap();
    {
        let light = scene.get_as_mut::<Light>(id).unwrap();
        light.light_type = 0;
        light.intensity = 1.0;
        light.shadows = true;
    }
    scene.transform_mut(l).local_rotation = Quat::look_rotation(Vec3::new(0.25, 0.0, 1.0), Vec3::UP);
    scene
}

/// The wall of [`strip_before_a_wall`] without shadows at x = 1.6, and the pixels with shadows.
fn shaded_wall(db: &mut AssetDatabase, scene: &mut Scene) -> Option<(i32, Vec<u8>)> {
    let mut r = match Renderer::headless() {
        Ok(r) => r,
        Err(e) if std::env::var_os("CI").is_some() => {
            eprintln!("skipped: {e}");
            return None;
        }
        Err(e) => panic!("{e}"),
    };
    let mut rt = r.create_render_target(64, 64);
    let eye = Vec3::new(0.0, 0.0, -8.0);
    let mut vp = ViewParams {
        camera_pos: eye,
        view: Mat4::look_at_lh(eye, Vec3::ZERO, Vec3::UP),
        proj: Mat4::ortho_lh(12.0, 12.0, 0.1, 30.0),
        use_skybox: false,
        clear_color: Color::BLACK,
        draw_debug_lines: false,
        shadows: false,
        ..Default::default()
    };
    r.render_scene(db, scene, &vp, &mut rt);
    let lit = wall_at(&r.readback_rgba(&rt).unwrap(), 1.6);
    assert!(lit > 80, "the wall without shadows: {lit}");
    vp.shadows = true;
    r.render_scene(db, scene, &vp, &mut rt);
    Some((lit, r.readback_rgba(&rt).unwrap()))
}

fn wall_at(px: &[u8], x: f32) -> i32 {
    px[(32 * 64 + (32.0 + x * 64.0 / 12.0).round() as usize) * 4] as i32
}

/// A skinned cutout shades the wall behind it with its solid half only: the holes let the light through.
#[test]
fn a_skinned_cutout_lets_light_through_its_holes() {
    register_builtin_components();
    let mut db = AssetDatabase::new();
    db.set_provider(Some(Box::new(Stub)));
    let rgba = [255u8, 255, 0, 0].iter().flat_map(|&a| [255, 255, 255, a]).collect();
    let t = Texture { width: 4, height: 1, mipmaps: false, rgba, ..Default::default() };
    db.register_transient_texture("test:half", Some(Arc::new(t)));
    let m = Material { blend_mode: 1, cutoff: 0.5, albedo_map: "test:half".into(), ..Default::default() };
    db.register_transient_material("test:cutout", Some(Arc::new(m)));
    let mut scene = strip_before_a_wall("test:cutout", Quat::IDENTITY);
    let Some((lit, px)) = shaded_wall(&mut db, &mut scene) else { return };
    assert!(wall_at(&px, 0.6) < lit - 50, "the solid half shades the wall: {}, {lit} lit", wall_at(&px, 0.6));
    assert!(wall_at(&px, 1.6) > lit - 10, "the holes let the light through: {}, {lit} lit", wall_at(&px, 1.6));
}

/// A double-sided skinned mesh casts when the light sees its back, a one-sided one does not.
#[test]
fn a_double_sided_skinned_mesh_casts_from_behind() {
    register_builtin_components();
    let mut db = AssetDatabase::new();
    db.set_provider(Some(Box::new(Stub)));
    for (name, double_sided) in [("test:one", false), ("test:two", true)] {
        db.register_transient_material(name, Some(Arc::new(Material { double_sided, ..Default::default() })));
    }
    let behind = Quat::look_rotation(Vec3::new(0.0, 0.0, -1.0), Vec3::UP);
    let mut two = strip_before_a_wall("test:two", behind);
    let Some((lit, px)) = shaded_wall(&mut db, &mut two) else { return };
    assert!(wall_at(&px, 1.6) < lit - 50, "double-sided from behind: {}, {lit} lit", wall_at(&px, 1.6));
    let mut one = strip_before_a_wall("test:one", behind);
    let Some((lit, px)) = shaded_wall(&mut db, &mut one) else { return };
    assert!(wall_at(&px, 1.6) > lit - 10, "one-sided from behind: {}, {lit} lit", wall_at(&px, 1.6));
}

/// One renderer over a scene whose shadow casters change kind and material between frames: the orders the draw
/// list keeps across frames (skinned slots, opaque groups, plain and cutout casters) follow, and a debug build
/// checks each of them against working it out again.
#[test]
fn kept_caster_orders_follow_scene_edits() {
    register_builtin_components();
    let mut db = AssetDatabase::new();
    db.set_provider(Some(Box::new(Stub)));
    let rgba = [255u8, 255, 0, 0].iter().flat_map(|&a| [255, 255, 255, a]).collect();
    let t = Texture { width: 4, height: 1, mipmaps: false, rgba, ..Default::default() };
    db.register_transient_texture("test:half", Some(Arc::new(t)));
    let m = Material { blend_mode: 1, cutoff: 0.5, albedo_map: "test:half".into(), ..Default::default() };
    db.register_transient_material("test:cutout", Some(Arc::new(m)));
    db.register_transient_material("test:glass", Some(Arc::new(Material { blend_mode: 2, ..Default::default() })));
    let mut scene = strip_before_a_wall("builtin:Default", Quat::IDENTITY);
    let mut r = match Renderer::headless() {
        Ok(r) => r,
        Err(e) if std::env::var_os("CI").is_some() => return eprintln!("skipped: {e}"),
        Err(e) => panic!("{e}"),
    };
    let mut rt = r.create_render_target(64, 64);
    let eye = Vec3::new(0.0, 0.0, -8.0);
    let mut vp = ViewParams {
        camera_pos: eye,
        view: Mat4::look_at_lh(eye, Vec3::ZERO, Vec3::UP),
        proj: Mat4::ortho_lh(12.0, 12.0, 0.1, 30.0),
        use_skybox: false,
        clear_color: Color::BLACK,
        draw_debug_lines: false,
        shadows: false,
        ..Default::default()
    };
    r.render_scene(&mut db, &mut scene, &vp, &mut rt);
    let lit = wall_at(&r.readback_rgba(&rt).unwrap(), 1.6);
    assert!(lit > 80, "the wall without shadows: {lit}");
    vp.shadows = true;
    // Whether the wall is shaded at x = 1.6 (by the whole caster; the cutout strip's solid half shades less of it).
    let mut shade = |r: &mut Renderer, db: &mut AssetDatabase, scene: &mut Scene| {
        r.render_scene(db, scene, &vp, &mut rt);
        wall_at(&r.readback_rgba(&rt).unwrap(), 1.6) < lit - 50
    };
    assert!(shade(&mut r, &mut db, &mut scene), "the opaque strip");
    let (strip, sm) = scene.first_of_each::<SkinnedMeshRenderer>()[0];
    scene.get_as_mut::<SkinnedMeshRenderer>(sm).unwrap().material = "test:cutout".into();
    assert!(!shade(&mut r, &mut db, &mut scene), "the strip turned cutout");
    scene.destroy_immediate(strip);
    assert!(!shade(&mut r, &mut db, &mut scene), "the strip gone");
    // A plain quad where the strip was (and one aside: the list grows past the slots it had), then turned glass
    // (which casts no shadow).
    let mut quads = [0; 2];
    for (q, x) in quads.iter_mut().zip([0.0, -4.0]) {
        let quad = scene.create("Quad", None);
        *q = scene.add_component(quad, "MeshRenderer").unwrap();
        scene.get_as_mut::<MeshRenderer>(*q).unwrap().mesh = "builtin:Quad".into();
        let mut t = scene.transform_mut(quad);
        t.local_position = Vec3::new(x, 0.0, -1.5);
        t.local_scale = Vec3::new(2.0, 1.0, 1.0);
    }
    let id = quads[0];
    assert!(shade(&mut r, &mut db, &mut scene), "the opaque quad");
    let mut cutout = (*db.load_mesh("builtin:Quad").unwrap()).clone();
    for v in &mut cutout.vertices {
        v.uv = Vec2::new(0.25, 0.5);
    }
    cutout.uv1 = vec![Vec2::new(0.75, 0.5); cutout.vertices.len()];
    db.register_transient_mesh("mesh:cutout", Some(Arc::new(cutout)));
    db.register_transient_material(
        "test:cutout_uv1",
        Some(Arc::new(Material {
            blend_mode: 1,
            cutoff: 0.5,
            albedo_map: "test:half".into(),
            uv1_maps: Material::UV1_ALBEDO,
            ..Default::default()
        })),
    );
    let mr = scene.get_as_mut::<MeshRenderer>(id).unwrap();
    mr.mesh = "mesh:cutout".into();
    mr.material = "test:cutout".into();
    assert!(shade(&mut r, &mut db, &mut scene), "UV0 reads opaque texels");
    scene.get_as_mut::<MeshRenderer>(id).unwrap().material = "test:cutout_uv1".into();
    assert!(!shade(&mut r, &mut db, &mut scene), "UV1 reads transparent texels in the shadow pass too");
    scene.get_as_mut::<MeshRenderer>(id).unwrap().material = "test:glass".into();
    assert!(!shade(&mut r, &mut db, &mut scene), "the quad turned glass");
}

const MORPHED: &str = "fedcba9876543210fedcba9876543210";

/// The strip of [`Stub`] with a blend shape that lifts its right half by 1.2, a second UV set on the bright texel of a
/// 2x1 texture (the first UVs on the dark one) and materials reading the albedo from the first (`mat0`) or the second
/// set (`mat1`).
struct MorphStub;
impl SubAssetProvider for MorphStub {
    fn handles(&self, _: &AssetDatabase, guid: &str) -> bool {
        guid == MORPHED
    }
    fn mesh(&mut self, db: &mut AssetDatabase, _: &str, sub: &str) -> Option<Arc<Mesh>> {
        let mut m = (*Stub.mesh(db, MODEL, "m0.0")?).clone();
        if sub == "plain" {
            m.skin.clear();
            m.bind_poses.clear();
        }
        for v in &mut m.vertices {
            v.uv = Vec2::new(0.25, 0.5);
        }
        m.uv1 = vec![Vec2::new(0.75, 0.5); m.vertices.len()];
        m.blend_shapes = vec![BlendShape {
            name: "Lift".into(),
            vertices: vec![4, 5, 6, 7],
            positions: vec![Vec3::new(0.0, 1.2, 0.0); 4],
            ..Default::default()
        }];
        Some(Arc::new(m))
    }
    fn texture(&mut self, _: &mut AssetDatabase, _: &str, _: &str) -> Option<Arc<Texture>> {
        let rgba = vec![0, 0, 0, 255, 255, 255, 255, 255];
        Some(Arc::new(Texture { width: 2, height: 1, rgba, ..Default::default() }))
    }
    fn material(&mut self, _: &mut AssetDatabase, _: &str, sub: &str) -> Option<Arc<Material>> {
        // mat2, mat3: no albedo map, the texture as the detail colour on the second or the first UVs.
        let detail = sub == "mat2" || sub == "mat3";
        let tex = format!("{MORPHED}#tex0");
        Some(Arc::new(Material {
            shader: "Unlit".into(),
            albedo_map: if detail { String::new() } else { tex.clone() },
            detail_albedo_map: if detail { tex } else { String::new() },
            uv1_maps: match sub {
                "mat1" => Material::UV1_ALBEDO,
                "mat2" => Material::UV1_DETAIL,
                _ => 0,
            },
            ..Default::default()
        }))
    }
    fn invalidate(&mut self, _: &str) {}
    fn invalidate_all(&mut self) {}
    fn as_any_mut(&mut self) -> &mut dyn std::any::Any {
        self
    }
}

/// Blend shape weights are the renderer's: two strips of one mesh morph apart, a weight back at 0 draws the rest
/// pose again; a material picks the second UV set of a skinned mesh per map, the detail maps included.
#[test]
fn blend_shapes_morph_each_renderer_and_maps_pick_their_uvs() {
    register_builtin_components();
    let mut r = match Renderer::headless() {
        Ok(r) => r,
        Err(e) if std::env::var_os("CI").is_some() => return eprintln!("skipped: {e}"),
        Err(e) => panic!("{e}"),
    };
    let mut db = AssetDatabase::new();
    db.set_provider(Some(Box::new(MorphStub)));
    let mut scene = Scene::new();
    // Strip A around the centre line, strip B 1.2 below it; both read the bright texel through the second UVs.
    let mut strip = |name: &str, y: f32, material: &str| {
        let b0 = scene.create(&format!("{name}0"), None);
        let b1 = scene.create(&format!("{name}1"), None);
        for b in [b0, b1] {
            scene.transform_mut(b).local_position = Vec3::new(0.0, y, 0.0);
        }
        let go = scene.create(name, None);
        let sm = scene.add_component(go, "SkinnedMeshRenderer").unwrap();
        let s = scene.get_as_mut::<SkinnedMeshRenderer>(sm).unwrap();
        s.mesh = format!("{MORPHED}#m0.0");
        s.material = format!("{MORPHED}#{material}");
        s.bones = json!([{"$ref": b0}, {"$ref": b1}]);
        sm
    };
    let a = strip("A", 0.0, "mat1");
    let b = strip("B", -1.2, "mat1");
    let mut rt = r.create_render_target(64, 64);
    let eye = Vec3::new(0.0, 0.0, -3.0);
    let vp = ViewParams {
        camera_pos: eye,
        view: Mat4::look_at_lh(eye, Vec3::ZERO, Vec3::UP),
        proj: Mat4::perspective_fov_lh(60.0 * DEG2RAD, 1.0, 0.1, 100.0),
        use_skybox: false,
        clear_color: Color::BLACK,
        ..Default::default()
    };
    let mut frame = |r: &mut Renderer, scene: &mut Scene| {
        r.render_scene(&mut db, scene, &vp, &mut rt);
        let px = r.readback_rgba(&rt).unwrap();
        move |x: usize, y: usize| px[(y * 64 + x) * 4]
    };
    let rest = frame(&mut r, &mut scene);
    assert!(rest(20, 32) > 150 && rest(44, 32) > 150, "the second UVs read the bright texel");
    assert!(rest(44, 54) > 150, "strip B below");

    scene.get_as_mut::<SkinnedMeshRenderer>(a).unwrap().blend_shape_weights = vec![1.0];
    let lifted = frame(&mut r, &mut scene);
    assert!(lifted(20, 32) > 150, "A's left half stays");
    assert!(lifted(44, 32) < 30, "A's right half is lifted away");
    assert!(lifted(44, 14) > 150, "A's right half is above");
    assert!(lifted(44, 54) > 150, "B keeps its rest pose");

    // Strip B lifted, A back at rest.
    scene.get_as_mut::<SkinnedMeshRenderer>(a).unwrap().blend_shape_weights = vec![0.0];
    scene.get_as_mut::<SkinnedMeshRenderer>(b).unwrap().blend_shape_weights = vec![1.0];
    let swapped = frame(&mut r, &mut scene);
    assert!(swapped(44, 32) > 150, "A's right half is back");
    assert!(swapped(44, 54) < 30, "B's right half is lifted away");
    assert!(swapped(20, 54) > 150, "B's left half stays");

    // The first UVs read the dark texel.
    scene.get_as_mut::<SkinnedMeshRenderer>(a).unwrap().material = format!("{MORPHED}#mat0");
    let first = frame(&mut r, &mut scene);
    assert!(first(20, 32) < 30, "the first UVs read the dark texel");

    // The detail colour (twice its value over the albedo) on its own coordinates.
    scene.get_as_mut::<SkinnedMeshRenderer>(a).unwrap().material = format!("{MORPHED}#mat2");
    let detail = frame(&mut r, &mut scene);
    assert!(detail(20, 32) > 150, "the detail map on the second UVs reads the bright texel");
    scene.get_as_mut::<SkinnedMeshRenderer>(a).unwrap().material = format!("{MORPHED}#mat3");
    let detail = frame(&mut r, &mut scene);
    assert!(detail(20, 32) < 30, "the detail map on the first UVs reads the dark texel");
}

/// A deformer's nodes move the vertices that follow them, on top of the blend shapes and for its renderer only; at
/// rest, removed or left from another mesh it draws the mesh's own pose. The bounds follow it: vertices moved far past
/// the bones are not culled.
#[test]
fn a_deformer_moves_its_renderers_vertices_and_bounds() {
    register_builtin_components();
    let mut r = match Renderer::headless() {
        Ok(r) => r,
        Err(e) if std::env::var_os("CI").is_some() => return eprintln!("skipped: {e}"),
        Err(e) => panic!("{e}"),
    };
    let mut db = AssetDatabase::new();
    db.set_provider(Some(Box::new(MorphStub)));
    let mesh = format!("{MORPHED}#m0.0");
    let mut scene = Scene::new();
    let mut strip = |name: &str, y: f32| {
        let b0 = scene.create(&format!("{name}0"), None);
        let b1 = scene.create(&format!("{name}1"), None);
        for b in [b0, b1] {
            scene.transform_mut(b).local_position = Vec3::new(0.0, y, 0.0);
        }
        let go = scene.create(name, None);
        let sm = scene.add_component(go, "SkinnedMeshRenderer").unwrap();
        let s = scene.get_as_mut::<SkinnedMeshRenderer>(sm).unwrap();
        s.mesh = mesh.clone();
        s.material = format!("{MORPHED}#mat1");
        s.bones = json!([{"$ref": b0}, {"$ref": b1}]);
        sm
    };
    let a = strip("A", 0.0);
    strip("B", -1.2);
    // Node 0 moves the right half whole, node 1 nothing.
    let mut d = VertexDeformer::new(&mesh, 8, 2, &[4, 5, 6, 7], &[0; 4], &[1.0; 4]).unwrap();
    d.set(0, &[0.0, 1.2, 0.0, 9.0, 9.0, 9.0], &[]);
    scene.get_as_mut::<SkinnedMeshRenderer>(a).unwrap().deformer = Some(Box::new(d));
    let mut rt = r.create_render_target(64, 64);
    let look = |eye: Vec3| ViewParams {
        camera_pos: eye,
        view: Mat4::look_at_lh(eye, Vec3::new(eye.x, eye.y, 0.0), Vec3::UP),
        proj: Mat4::perspective_fov_lh(60.0 * DEG2RAD, 1.0, 0.1, 100.0),
        use_skybox: false,
        clear_color: Color::BLACK,
        ..Default::default()
    };
    let mut frame = |r: &mut Renderer, scene: &mut Scene, eye: Vec3| {
        r.render_scene(&mut db, scene, &look(eye), &mut rt);
        let px = r.readback_rgba(&rt).unwrap();
        move |x: usize, y: usize| px[(y * 64 + x) * 4]
    };
    let eye = Vec3::new(0.0, 0.0, -3.0);
    let nodes = |scene: &mut Scene, offset: [f32; 3]| {
        let s = scene.get_as_mut::<SkinnedMeshRenderer>(a).unwrap();
        s.deformer.as_mut().unwrap().set(0, &offset, &[]).unwrap();
    };

    let lifted = frame(&mut r, &mut scene, eye);
    assert!(lifted(20, 32) > 150, "A's left half stays");
    assert!(lifted(44, 32) < 30, "A's right half is lifted away");
    assert!(lifted(44, 14) > 150, "A's right half is above");
    assert!(lifted(44, 54) > 150, "B keeps its rest pose");

    // The blend shape lifts by 1.2 as well: together with the node moved down they cancel out.
    scene.get_as_mut::<SkinnedMeshRenderer>(a).unwrap().blend_shape_weights = vec![1.0];
    nodes(&mut scene, [0.0, -1.2, 0.0]);
    let both = frame(&mut r, &mut scene, eye);
    assert!(both(44, 32) > 150 && both(44, 14) < 30, "the shape and the node add up");

    // At rest only the shape remains; without the weight either, the mesh's own pose.
    nodes(&mut scene, [0.0; 3]);
    let shaped = frame(&mut r, &mut scene, eye);
    assert!(shaped(44, 14) > 150 && shaped(44, 32) < 30, "the shape alone");
    scene.get_as_mut::<SkinnedMeshRenderer>(a).unwrap().blend_shape_weights = vec![0.0];
    assert!(frame(&mut r, &mut scene, eye)(44, 32) > 150, "the rest pose");

    // Far to the right, where only the moved vertices are: past the padding around the bones.
    nodes(&mut scene, [20.0, 0.0, 0.0]);
    let far = frame(&mut r, &mut scene, Vec3::new(20.5, 0.0, -1.0));
    assert!(far(32, 32) > 150, "the moved half is drawn where only it is in view");

    // A deformer bound to another mesh does nothing; neither does a removed one.
    let other = VertexDeformer::new("other", 8, 1, &[4], &[0], &[1.0]).unwrap();
    scene.get_as_mut::<SkinnedMeshRenderer>(a).unwrap().deformer = Some(Box::new(other));
    nodes(&mut scene, [0.0, 1.2, 0.0]);
    assert!(frame(&mut r, &mut scene, eye)(44, 32) > 150, "another mesh's deformer");
    scene.get_as_mut::<SkinnedMeshRenderer>(a).unwrap().deformer = None;
    assert!(frame(&mut r, &mut scene, eye)(44, 32) > 150, "no deformer");
}

/// Green where the second UVs read the bright half of the texture, blue elsewhere; the outline pass draws red around.
const SKINNING: &str = r#"Shader "Test/Skinning" {
    SubShader {
        HLSLINCLUDE
        #include "ZEngine.hlsl"
        struct V2F { float4 pos : SV_POSITION; float2 uv1 : TEXCOORD0; };
        ENDHLSL
        Pass {
            Cull Off
            ZWrite Off
            HLSLPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            V2F vert(ZEngineAttributes v) {
                ZENGINE_SETUP_SKIN(v);
                V2F o;
                o.pos = ZEngineObjectToClip(v.positionOS * float3(1.0, 1.25, 1.0));
                o.uv1 = 0;
                return o;
            }
            float4 frag(V2F i) : SV_Target { return float4(1, 0, 0, 1); }
            ENDHLSL
        }
        Pass {
            Cull Off
            HLSLPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            V2F vert(ZEngineAttributes v) {
                ZENGINE_SETUP_SKIN(v);
                V2F o;
                o.pos = ZEngineObjectToClip(v.positionOS);
                o.uv1 = ZENGINE_SKIN_UV1(v);
                return o;
            }
            float4 frag(V2F i) : SV_Target { return i.uv1.x > 0.5 ? float4(0, 1, 0, 1) : float4(0, 0, 1, 1); }
            ENDHLSL
        }
    }
}
"#;

/// A shader that does not skin: the built-in material draws skinned renderers, as before.
const UNSKINNED: &str = r#"Shader "Test/Unskinned"
HLSLPROGRAM
#pragma vertex vert
#pragma fragment frag
#include "ZEngine.hlsl"
float4 vert(ZEngineAttributes v) : SV_POSITION { return ZEngineObjectToClip(v.positionOS); }
float4 frag() : SV_Target { return float4(0, 0, 1, 1); }
ENDHLSL
"#;

/// A shader whose passes skin draws a skinned renderer itself: bones, blend shapes, the second UV set and every pass.
#[test]
fn own_shaders_draw_skinned_renderers() {
    register_builtin_components();
    let mut r = match Renderer::headless() {
        Ok(r) => r,
        Err(e) if std::env::var_os("CI").is_some() => return eprintln!("skipped: {e}"),
        Err(e) => panic!("{e}"),
    };
    let dir = tempfile::tempdir().unwrap();
    for (rel, text) in [("Assets/Skinning.shader", SKINNING), ("Assets/Unskinned.shader", UNSKINNED)] {
        files::write_text_file(dir.path().join(rel), text).unwrap();
    }
    let mut db = AssetDatabase::new();
    db.set_project_root(dir.path());
    db.refresh();
    let mut material = |name: &str| {
        let shader = db.ref_from_path(&format!("Assets/{name}.shader"));
        let m = Material { shader, ..Default::default() };
        let rel = format!("Assets/{name}.mat");
        files::write_text_file(dir.path().join(&rel), &serde_json::to_string_pretty(&m.to_json()).unwrap()).unwrap();
        db.refresh();
        db.ref_from_path(&rel)
    };
    let (skinning, unskinned) = (material("Skinning"), material("Unskinned"));
    db.set_provider(Some(Box::new(MorphStub)));
    let mut scene = Scene::new();
    let b0 = scene.create("Bone0", None);
    let b1 = scene.create("Bone1", None);
    let go = scene.create("Strip", None);
    let sm = scene.add_component(go, "SkinnedMeshRenderer").unwrap();
    {
        let s = scene.get_as_mut::<SkinnedMeshRenderer>(sm).unwrap();
        s.mesh = format!("{MORPHED}#m0.0");
        s.material = skinning;
        s.bones = json!([{"$ref": b0}, {"$ref": b1}]);
    }
    let mut rt = r.create_render_target(64, 64);
    let eye = Vec3::new(0.0, 0.0, -3.0);
    let vp = ViewParams {
        camera_pos: eye,
        view: Mat4::look_at_lh(eye, Vec3::ZERO, Vec3::UP),
        proj: Mat4::perspective_fov_lh(60.0 * DEG2RAD, 1.0, 0.1, 100.0),
        use_skybox: false,
        clear_color: Color::BLACK,
        ..Default::default()
    };
    let mut frame = |r: &mut Renderer, scene: &mut Scene| {
        r.render_scene(&mut db, scene, &vp, &mut rt);
        let px = r.readback_rgba(&rt).unwrap();
        move |x: usize, y: usize| {
            let i = (y * 64 + x) * 4;
            [px[i] > 150, px[i + 1] > 150, px[i + 2] > 150]
        }
    };
    const RED: [bool; 3] = [true, false, false];
    const GREEN: [bool; 3] = [false, true, false];
    const BLUE: [bool; 3] = [false, false, true];
    const BLACK: [bool; 3] = [false; 3];

    let rest = frame(&mut r, &mut scene);
    assert_eq!(r.shader_error("Assets/Skinning.shader"), "");
    assert_eq!((rest(20, 32), rest(44, 32)), (GREEN, GREEN), "the shader reads the second UVs");
    // The outline pass is a quarter taller than the strip: rows just past its edges.
    assert_eq!(rest(20, 21), RED, "the first pass shows around the second");
    assert_eq!(r.stats().draw_calls, 2);

    // Bone 1 moves up, then the blend shape lifts the right half instead.
    scene.transform_mut(b1).local_position = Vec3::new(0.0, 1.2, 0.0);
    let boned = frame(&mut r, &mut scene);
    assert_eq!((boned(20, 32), boned(44, 32), boned(44, 14)), (GREEN, BLACK, GREEN), "follows its bones");
    scene.transform_mut(b1).local_position = Vec3::ZERO;
    scene.get_as_mut::<SkinnedMeshRenderer>(sm).unwrap().blend_shape_weights = vec![1.0];
    let shaped = frame(&mut r, &mut scene);
    assert_eq!((shaped(20, 32), shaped(44, 32), shaped(44, 14)), (GREEN, BLACK, GREEN), "morphs its own vertices");

    let variant = format!("{unskinned}?shader=Assets/Skinning.shader");
    scene.get_as_mut::<SkinnedMeshRenderer>(sm).unwrap().material = unskinned.clone();
    scene.settings.ambient = Color::WHITE;
    let built_in = frame(&mut r, &mut scene);
    assert_ne!(built_in(44, 14), BLUE, "a shader that does not skin is not used");
    assert_ne!(built_in(44, 14), BLACK, "the built-in material draws it, skinned");
    assert_eq!(r.stats().draw_calls, 1);

    // The same material with the shader that skins, by its project path: bones, shapes and passes as before.
    scene.get_as_mut::<SkinnedMeshRenderer>(sm).unwrap().material = variant;
    let swapped = frame(&mut r, &mut scene);
    assert_eq!((swapped(20, 32), swapped(44, 14)), (GREEN, GREEN), "drawn with the other shader");
}

#[test]
fn own_shader_shadow_caster_draws_skinned_renderers() {
    register_builtin_components();
    let dir = tempfile::tempdir().unwrap();
    let caster_shader = r#"Shader "Test/SkinnedCaster" {
    Properties { _Cast ("Cast", Float) = 1 }
    SubShader {
        HLSLINCLUDE
        #include "ZEngine.hlsl"
        struct V2F { float4 pos : SV_POSITION; };
        ENDHLSL
        Pass {
            HLSLPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            V2F vert(ZEngineAttributes v) {
                ZENGINE_SETUP_SKIN(v);
                V2F o;
                o.pos = ZEngineObjectToClip(v.positionOS);
                return o;
            }
            float4 frag(V2F i) : SV_Target { return float4(0, 0, 1, 1); }
            ENDHLSL
        }
        Pass {
            Tags { "LightMode" = "ShadowCaster" }
            HLSLPROGRAM
            #pragma vertex vert
            #pragma fragment fragShadow
            V2F vert(ZEngineAttributes v) {
                ZENGINE_SETUP_SKIN(v);
                V2F o;
                o.pos = ZEngineObjectToClip(v.positionOS);
                return o;
            }
            float4 fragShadow(V2F i) : SV_Target {
                if (_Cast < 0.5) clip(-1);
                return 0;
            }
            ENDHLSL
        }
    }
}
"#;
    files::write_text_file(dir.path().join("Assets/SkinnedCaster.shader"), caster_shader).unwrap();
    let mut db = AssetDatabase::new();
    db.set_project_root(dir.path());
    db.refresh();
    db.set_provider(Some(Box::new(Stub)));
    let shader = db.ref_from_path("Assets/SkinnedCaster.shader");
    let make_mat = |db: &mut AssetDatabase, name: &str, cast: f32| {
        let m = Material { shader: shader.clone(), shader_properties: json!({ "_Cast": cast }), ..Default::default() };
        let rel = format!("Assets/{name}.mat");
        files::write_text_file(dir.path().join(&rel), &serde_json::to_string_pretty(&m.to_json()).unwrap()).unwrap();
        db.refresh();
        db.ref_from_path(&rel)
    };
    let mat_cast = make_mat(&mut db, "Cast", 1.0);
    let mat_clip = make_mat(&mut db, "Clip", 0.0);

    let mut scene_cast = strip_before_a_wall(&mat_cast, Quat::IDENTITY);
    let Some((lit, px_cast)) = shaded_wall(&mut db, &mut scene_cast) else { return };
    assert!(
        wall_at(&px_cast, 1.6) < lit - 50,
        "custom skinned ShadowCaster should shade wall at x=1.6: {}, {lit} lit",
        wall_at(&px_cast, 1.6),
    );

    let mut scene_clip = strip_before_a_wall(&mat_clip, Quat::IDENTITY);
    let Some((lit_clip, px_clip)) = shaded_wall(&mut db, &mut scene_clip) else { return };
    assert!(
        wall_at(&px_clip, 1.6) > lit_clip - 10,
        "clipped custom skinned ShadowCaster should let light through: {}, {lit_clip} lit",
        wall_at(&px_clip, 1.6),
    );
}

#[test]
fn shader_graph_draws_skinned_renderers() {
    use zengine_render::custom;
    use zengine_render::shader::ShaderAsset;
    use zengine_render::shadergraph::{ShaderGraph, generate_shader, no_subgraphs};

    register_builtin_components();
    let mut r = match Renderer::headless() {
        Ok(r) => r,
        Err(e) if std::env::var_os("CI").is_some() => return eprintln!("skipped: {e}"),
        Err(e) => panic!("{e}"),
    };
    let mut g = ShaderGraph::new_graph(false);
    g.target = "Unlit".into();
    let out = generate_shader(&g, "Test/SGSkinned", "Assets/SGSkinned.shadergraph", None, 0, &no_subgraphs);
    assert!(out.errors.is_empty(), "{:?}", out.errors);
    let parsed = ShaderAsset::parse(&out.shader_text, "Assets/SGSkinned.shadergraph");
    assert!(custom::takes_skinning(&parsed));
    assert!(custom::pass_takes_skinning(&parsed, parsed.shadow_caster().unwrap().1));

    let dir = tempfile::tempdir().unwrap();
    files::write_text_file(
        dir.path().join("Assets/SGSkinned.shadergraph"),
        &serde_json::to_string(&g.to_json()).unwrap(),
    )
    .unwrap();
    let mut db = AssetDatabase::new();
    db.set_project_root(dir.path());
    db.refresh();
    db.set_provider(Some(Box::new(Stub)));
    let m = Material { shader: db.ref_from_path("Assets/SGSkinned.shadergraph"), ..Default::default() };
    files::write_text_file(dir.path().join("Assets/SGSkinned.mat"), &serde_json::to_string(&m.to_json()).unwrap())
        .unwrap();
    db.refresh();

    let mut scene = Scene::new();
    let b0 = scene.create("Bone0", None);
    let b1 = scene.create("Bone1", None);
    scene.transform_mut(b1).local_position = Vec3::new(0.0, 1.2, 0.0);
    let go = scene.create("Strip", None);
    let sm = scene.add_component(go, "SkinnedMeshRenderer").unwrap();
    {
        let s = scene.get_as_mut::<SkinnedMeshRenderer>(sm).unwrap();
        s.mesh = format!("{MODEL}#strip");
        s.material = db.ref_from_path("Assets/SGSkinned.mat");
        s.bones = json!([{"$ref": b0}, {"$ref": b1}]);
    }
    let mut rt = r.create_render_target(64, 64);
    let eye = Vec3::new(0.0, 0.0, -3.0);
    let vp = ViewParams {
        camera_pos: eye,
        view: Mat4::look_at_lh(eye, Vec3::ZERO, Vec3::UP),
        proj: Mat4::perspective_fov_lh(60.0 * DEG2RAD, 1.0, 0.1, 100.0),
        use_skybox: false,
        clear_color: Color::BLACK,
        ..Default::default()
    };
    r.render_scene(&mut db, &mut scene, &vp, &mut rt);
    assert_eq!(r.shader_error("Assets/SGSkinned.shadergraph"), "");
    let px = r.readback_rgba(&rt).unwrap();
    let lit = |x: usize, y: usize| {
        let i = (y * 64 + x) * 4;
        px[i] > 100 || px[i + 1] > 100 || px[i + 2] > 100
    };
    assert!(lit(20, 32) && !lit(44, 32) && lit(44, 14), "Shader Graph mesh did not follow posed bones");
}

#[test]
fn deformer_and_morph_changes_write_motion_vectors_without_ghosting() {
    register_builtin_components();
    let mut r = match Renderer::headless() {
        Ok(r) => r,
        Err(e) if std::env::var_os("CI").is_some() => return eprintln!("skipped: {e}"),
        Err(e) => panic!("{e}"),
    };
    let mut db = AssetDatabase::new();
    db.set_provider(Some(Box::new(MorphStub)));
    let mesh_ref = format!("{MORPHED}#m0.0");
    db.register_transient_material(
        "test:white",
        Some(Arc::new(Material { shader: "Unlit".into(), color: Color::WHITE, ..Default::default() })),
    );

    let mut scene = Scene::new();
    let b0 = scene.create("B0", None);
    let b1 = scene.create("B1", None);
    let go = scene.create("Strip", None);
    let sm = scene.add_component(go, "SkinnedMeshRenderer").unwrap();
    {
        let s = scene.get_as_mut::<SkinnedMeshRenderer>(sm).unwrap();
        s.mesh = format!("{MORPHED}#m0.0");
        s.material = "test:white".into();
        s.bones = json!([{"$ref": b0}, {"$ref": b1}]);
    }

    let mut rt = r.create_render_target(64, 64);
    let eye = Vec3::new(0.0, 0.0, -3.0);
    let vp = ViewParams {
        camera_pos: eye,
        view: Mat4::look_at_lh(eye, Vec3::ZERO, Vec3::UP),
        proj: Mat4::perspective_fov_lh(60.0 * DEG2RAD, 1.0, 0.1, 100.0),
        use_skybox: false,
        clear_color: Color::BLACK,
        draw_debug_lines: false,
        antialiasing: zengine_render::Antialiasing::Taa { sharpness: 0.0 },
        history: 77,
        ..Default::default()
    };

    for _ in 0..6 {
        r.render_scene(&mut db, &mut scene, &vp, &mut rt);
    }

    let mut deformer = VertexDeformer::new(&mesh_ref, 8, 1, &[4, 5, 6, 7], &[0; 4], &[1.0; 4]).unwrap();
    deformer.set(0, &[0.0, 1.2, 0.0], &[]);
    scene.get_as_mut::<SkinnedMeshRenderer>(sm).unwrap().deformer = Some(Box::new(deformer));
    r.render_scene(&mut db, &mut scene, &vp, &mut rt);
    let px_deform = r.readback_rgba(&rt).unwrap();
    let red = |px: &[u8], x: usize, y: usize| px[(y * 64 + x) * 4];
    assert!(red(&px_deform, 44, 32) < 30, "old deformer position should clear cleanly: {}", red(&px_deform, 44, 32));
    assert!(red(&px_deform, 44, 14) > 200, "new deformer position should be bright: {}", red(&px_deform, 44, 14));

    // Switch deformer off and engage blend shape instead, then return to rest so both transitions run under TAA.
    {
        let s = scene.get_as_mut::<SkinnedMeshRenderer>(sm).unwrap();
        s.deformer = None;
        s.blend_shape_weights = vec![1.0];
    }
    r.render_scene(&mut db, &mut scene, &vp, &mut rt);
    let px_morph = r.readback_rgba(&rt).unwrap();
    assert!(red(&px_morph, 44, 14) > 200, "morphed pose bright: {}", red(&px_morph, 44, 14));

    scene.get_as_mut::<SkinnedMeshRenderer>(sm).unwrap().blend_shape_weights = vec![0.0];
    r.render_scene(&mut db, &mut scene, &vp, &mut rt);
    let px_rest = r.readback_rgba(&rt).unwrap();
    assert!(red(&px_rest, 44, 14) < 30, "morphed-to-rest cleared cleanly: {}", red(&px_rest, 44, 14));
    assert!(red(&px_rest, 44, 32) > 200, "rest pose bright: {}", red(&px_rest, 44, 32));
}

#[test]
fn mesh_renderer_cloth_deformer_shifts_rendered_pixels() {
    register_builtin_components();
    let mut r = match Renderer::headless() {
        Ok(r) => r,
        Err(e) if std::env::var_os("CI").is_some() => return eprintln!("skipped: {e}"),
        Err(e) => panic!("{e}"),
    };
    let mut db = AssetDatabase::new();
    db.set_provider(Some(Box::new(MorphStub)));
    db.register_transient_material(
        "test:unlit_white",
        Some(Arc::new(Material { shader: "Unlit".into(), ..Default::default() })),
    );
    let mesh = format!("{MORPHED}#m0.0");
    let mut scene = Scene::new();
    let go = scene.create("ClothMesh", None);
    let mr = scene
        .add(go, MeshRenderer { mesh: mesh.clone(), material: "test:unlit_white".into(), ..MeshRenderer::default() })
        .unwrap();
    let mut d = VertexDeformer::new(&mesh, 8, 1, &[4, 5, 6, 7], &[0; 4], &[1.0; 4]).unwrap();
    d.set(0, &[0.0, 1.2, 0.0], &[]);
    scene.get_as_mut::<MeshRenderer>(mr).unwrap().cloth_deformer = Some(Box::new(d));

    let mut rt = r.create_render_target(64, 64);
    let look = |eye: Vec3| ViewParams {
        camera_pos: eye,
        view: Mat4::look_at_lh(eye, Vec3::new(eye.x, eye.y, 0.0), Vec3::UP),
        proj: Mat4::perspective_fov_lh(60.0 * DEG2RAD, 1.0, 0.1, 100.0),
        use_skybox: false,
        clear_color: Color::BLACK,
        ..Default::default()
    };
    let mut frame = |r: &mut Renderer, scene: &mut Scene, eye: Vec3| {
        r.render_scene(&mut db, scene, &look(eye), &mut rt);
        let px = r.readback_rgba(&rt).unwrap();
        move |x: usize, y: usize| px[(y * 64 + x) * 4]
    };
    let eye = Vec3::new(0.0, 0.0, -3.0);
    let lifted = frame(&mut r, &mut scene, eye);
    assert!(lifted(20, 32) > 150, "left half stays at rest");
    assert!(lifted(44, 32) < 30, "right half lifted away");
    assert!(lifted(44, 14) > 150, "right half drawn at lifted position");

    // Moving deformer far outside original mesh bounds must also extend culling bounds.
    scene.get_as_mut::<MeshRenderer>(mr).unwrap().cloth_deformer.as_mut().unwrap().set(0, &[20.0, 0.0, 0.0], &[]);
    let far = frame(&mut r, &mut scene, Vec3::new(20.5, 0.0, -1.0));
    assert!(far(32, 32) > 150, "deformed MeshRenderer outside rest bounds is drawn");

    // Clearing cloth_deformer restores static rest rendering.
    scene.get_as_mut::<MeshRenderer>(mr).unwrap().cloth_deformer = None;
    let rest = frame(&mut r, &mut scene, eye);
    assert!(rest(44, 32) > 150 && rest(44, 14) < 30, "cleared deformer returns to rest");
}

#[test]
fn mesh_renderer_blend_shapes_morph_and_write_motion_vectors() {
    use zengine_render::Antialiasing;

    register_builtin_components();
    let mut r = match Renderer::headless() {
        Ok(r) => r,
        Err(e) if std::env::var_os("CI").is_some() => return eprintln!("skipped: {e}"),
        Err(e) => panic!("{e}"),
    };
    let mut db = AssetDatabase::new();
    db.set_provider(Some(Box::new(MorphStub)));
    db.register_transient_material(
        "test:unlit_white",
        Some(Arc::new(Material { shader: "Unlit".into(), ..Default::default() })),
    );
    let mut scene = Scene::new();
    let go = scene.create("MorphedMesh", None);
    let mr = scene
        .add(
            go,
            MeshRenderer {
                mesh: format!("{MORPHED}#m0.0"),
                material: "test:unlit_white".into(),
                blend_shape_weights: vec![1.0],
                ..MeshRenderer::default()
            },
        )
        .unwrap();

    let mut rt = r.create_render_target(64, 64);
    let eye = Vec3::new(0.0, 0.0, -3.0);
    let vp = ViewParams {
        camera_pos: eye,
        view: Mat4::look_at_lh(eye, Vec3::ZERO, Vec3::UP),
        proj: Mat4::perspective_fov_lh(60.0 * DEG2RAD, 1.0, 0.1, 100.0),
        use_skybox: false,
        clear_color: Color::BLACK,
        antialiasing: Antialiasing::Taa { sharpness: 0.0 },
        history: 1,
        ..Default::default()
    };
    let red = |px: &[u8], x: usize, y: usize| px[(y * 64 + x) * 4];

    // Render morphed pose (right half lifted to y = 14) for two frames to establish TAA history.
    r.render_scene(&mut db, &mut scene, &vp, &mut rt);
    r.render_scene(&mut db, &mut scene, &vp, &mut rt);
    let px_morph = r.readback_rgba(&rt).unwrap();
    assert!(red(&px_morph, 20, 32) > 150, "left half stays at rest");
    assert!(red(&px_morph, 44, 14) > 150, "morphed MeshRenderer drawn lifted: {}", red(&px_morph, 44, 14));
    assert!(red(&px_morph, 44, 32) < 30, "rest region dark while morphed");

    // Snap back to rest pose: VSDeformedMotion must write motion vectors so TAA does not leave ghosting at (44, 14).
    scene.get_as_mut::<MeshRenderer>(mr).unwrap().blend_shape_weights = vec![0.0];
    r.render_scene(&mut db, &mut scene, &vp, &mut rt);
    let px_rest = r.readback_rgba(&rt).unwrap();
    assert!(red(&px_rest, 44, 14) < 30, "morphed-to-rest cleared cleanly without ghosting: {}", red(&px_rest, 44, 14));
    assert!(red(&px_rest, 44, 32) > 150, "rest pose bright: {}", red(&px_rest, 44, 32));
}

#[test]
fn mesh_renderer_uses_second_uv_set_for_material_maps() {
    register_builtin_components();
    let mut r = match Renderer::headless() {
        Ok(r) => r,
        Err(e) if std::env::var_os("CI").is_some() => return eprintln!("skipped: {e}"),
        Err(e) => panic!("{e}"),
    };
    let mut db = AssetDatabase::new();
    db.set_provider(Some(Box::new(MorphStub)));
    let mut scene = Scene::new();
    let go = scene.create("PlainUv1", None);
    let mr = scene
        .add(
            go,
            MeshRenderer {
                mesh: format!("{MORPHED}#plain"),
                material: format!("{MORPHED}#mat1"),
                ..MeshRenderer::default()
            },
        )
        .unwrap();

    let mut rt = r.create_render_target(64, 64);
    let eye = Vec3::new(0.0, 0.0, -3.0);
    let vp = ViewParams {
        camera_pos: eye,
        view: Mat4::look_at_lh(eye, Vec3::ZERO, Vec3::UP),
        proj: Mat4::perspective_fov_lh(60.0 * DEG2RAD, 1.0, 0.1, 100.0),
        use_skybox: false,
        clear_color: Color::BLACK,
        ..Default::default()
    };
    let red = |px: &[u8], x: usize, y: usize| px[(y * 64 + x) * 4];

    // Material mat1 samples albedo from UV1 (bright texel).
    r.render_scene(&mut db, &mut scene, &vp, &mut rt);
    let px_uv1 = r.readback_rgba(&rt).unwrap();
    assert!(red(&px_uv1, 20, 32) > 150, "non-skinned MeshRenderer reads UV1 bright texel: {}", red(&px_uv1, 20, 32));

    // Material mat0 samples albedo from UV0 (dark texel).
    scene.get_as_mut::<MeshRenderer>(mr).unwrap().material = format!("{MORPHED}#mat0");
    r.render_scene(&mut db, &mut scene, &vp, &mut rt);
    let px_uv0 = r.readback_rgba(&rt).unwrap();
    assert!(red(&px_uv0, 20, 32) < 30, "non-skinned MeshRenderer reads UV0 dark texel: {}", red(&px_uv0, 20, 32));
}
