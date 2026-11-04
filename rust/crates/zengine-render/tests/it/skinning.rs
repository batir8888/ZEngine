//! Skinned meshes: a two-bone quad (served by a stand-in for the model importer) follows its bones.

use std::sync::Arc;

use serde_json::json;
use zengine_assets::{AssetDatabase, Material, Mesh, SkinWeight, SubAssetProvider, Texture, Vertex};
use zengine_math::{Color, DEG2RAD, Mat4, Quat, Vec2, Vec3};
use zengine_render::{Renderer, ViewParams};
use zengine_scene::Scene;
use zengine_scene::components::{Light, MeshRenderer, SkinnedMeshRenderer, register_builtin_components};

const MODEL: &str = "0123456789abcdef0123456789abcdef";

/// A quad 2 units wide: the left half follows bone 0, the right half bone 1 (bind poses: identity).
struct Stub;
impl SubAssetProvider for Stub {
    fn handles(&self, _: &AssetDatabase, guid: &str) -> bool {
        guid == MODEL
    }
    fn mesh(&mut self, _: &mut AssetDatabase, _: &str, _: &str) -> Option<Arc<Mesh>> {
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
}

/// A skinned cutout shades the wall behind it with its solid half only: the holes let the light through.
#[test]
fn a_skinned_cutout_lets_light_through_its_holes() {
    register_builtin_components();
    let mut r = match Renderer::headless() {
        Ok(r) => r,
        Err(e) if std::env::var_os("CI").is_some() => return eprintln!("skipped: {e}"),
        Err(e) => panic!("{e}"),
    };
    let mut db = AssetDatabase::new();
    db.set_provider(Some(Box::new(Stub)));
    let rgba = [255u8, 255, 0, 0].iter().flat_map(|&a| [255, 255, 255, a]).collect();
    let t = Texture { width: 4, height: 1, mipmaps: false, rgba, ..Default::default() };
    db.register_transient_texture("test:half", Some(Arc::new(t)));
    let m = Material { blend_mode: 1, cutoff: 0.5, albedo_map: "test:half".into(), ..Default::default() };
    db.register_transient_material("test:cutout", Some(Arc::new(m)));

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
    // The strip is 2 wide around 0, x < 0 solid; the light moves the shadow by 4.5 * 0.25 = 1.125 to the right.
    let bones: Vec<_> = (0..2)
        .map(|_| {
            let b = scene.create("Bone", None);
            scene.transform_mut(b).local_position = Vec3::new(0.0, 0.0, -1.5);
            b
        })
        .collect();
    let go = scene.create("Strip", None);
    let sm = scene.add_component(go, "SkinnedMeshRenderer").unwrap();
    {
        let s = scene.get_as_mut::<SkinnedMeshRenderer>(sm).unwrap();
        s.mesh = format!("{MODEL}#m0.0");
        s.material = "test:cutout".into();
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
    let at = |px: &[u8], x: f32| px[(32 * 64 + (32.0 + x * 64.0 / 12.0).round() as usize) * 4] as i32;
    r.render_scene(&mut db, &mut scene, &vp, &mut rt);
    let lit = at(&r.readback_rgba(&rt).unwrap(), 1.6);
    assert!(lit > 80, "the wall without shadows: {lit}");
    vp.shadows = true;
    r.render_scene(&mut db, &mut scene, &vp, &mut rt);
    let px = r.readback_rgba(&rt).unwrap();
    assert!(at(&px, 0.6) < lit - 50, "the solid half shades the wall: {}, {lit} lit", at(&px, 0.6));
    assert!(at(&px, 1.6) > lit - 10, "the holes let the light through: {}, {lit} lit", at(&px, 1.6));
}
