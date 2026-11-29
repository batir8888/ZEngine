//! Several cameras in one frame (FR-GFX-12): viewport rects, clear flags that stack cameras (Depth Only keeps the
//! colour, Don't Clear also the depth), and cameras drawing into render textures that materials then sample.

use std::sync::Arc;

use zengine_assets::{AssetDatabase, Material, Texture};
use zengine_math::{Color, DEG2RAD, Mat4, Vec3};
use zengine_render::{Antialiasing, RenderTarget, Renderer, ViewParams};
use zengine_scene::Scene;
use zengine_scene::components::{MeshRenderer, register_builtin_components};

const W: u32 = 64;
const H: u32 = 32;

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

/// A view from (0, 0, -5) along +z clearing to `clear` (no sky, no lights needed: unlit materials).
fn view(clear: Color, aspect: f32) -> ViewParams<'static> {
    let eye = Vec3::new(0.0, 0.0, -5.0);
    ViewParams {
        camera_pos: eye,
        view: Mat4::look_at_lh(eye, Vec3::ZERO, Vec3::UP),
        proj: Mat4::perspective_fov_lh(60.0 * DEG2RAD, aspect, 0.1, 100.0),
        clear_color: clear,
        use_skybox: false,
        draw_debug_lines: false,
        ..Default::default()
    }
}

fn unlit(db: &mut AssetDatabase, name: &str, color: Color, texture: &str) -> String {
    let r = format!("test:{name}");
    let m =
        Material { name: name.into(), shader: "Unlit".into(), color, albedo_map: texture.into(), ..Default::default() };
    db.register_transient_material(&r, Some(Arc::new(m)));
    r
}

/// A cube of `size` at `pos` with material `material`, on layer `layer`.
fn cube(scene: &mut Scene, pos: Vec3, size: f32, material: &str, layer: i32) {
    let go = scene.create("Cube", None);
    scene.get_mut(go).unwrap().layer = layer;
    {
        let mut t = scene.transform_mut(go);
        t.local_position = pos;
        t.local_scale = Vec3::new(size, size, size);
    }
    let id = scene.add_component(go, "MeshRenderer").unwrap();
    scene.get_as_mut::<MeshRenderer>(id).unwrap().material = material.into();
}

fn pixel(r: &Renderer, rt: &RenderTarget, x: u32, y: u32) -> [u8; 3] {
    let px = r.readback_rgba(rt).unwrap();
    let i = ((y * rt.width + x) * 4) as usize;
    [px[i], px[i + 1], px[i + 2]]
}

fn red(p: [u8; 3]) -> bool {
    p[0] > 150 && p[1] < 60 && p[2] < 60
}
fn green(p: [u8; 3]) -> bool {
    p[1] > 150 && p[0] < 60 && p[2] < 60
}
fn blue(p: [u8; 3]) -> bool {
    p[2] > 150 && p[0] < 60 && p[1] < 60
}

#[test]
fn viewport_rects_split_the_target() {
    register_builtin_components();
    let Some(mut r) = renderer() else { return };
    let mut db = AssetDatabase::new();
    let mut scene = Scene::new();
    let mut rt = r.create_render_target(W, H);
    let aspect = (W / 2) as f32 / H as f32;
    // Left half red, right half green: each camera clears only its rect.
    let left = ViewParams { viewport: Some([0, 0, W / 2, H]), ..view(Color::rgba(1.0, 0.0, 0.0, 1.0), aspect) };
    let right = ViewParams { viewport: Some([W / 2, 0, W / 2, H]), ..view(Color::rgba(0.0, 1.0, 0.0, 1.0), aspect) };
    r.render_scene(&mut db, &mut scene, &left, &mut rt);
    r.render_scene(&mut db, &mut scene, &right, &mut rt);
    assert!(red(pixel(&r, &rt, 4, H / 2)), "{:?}", pixel(&r, &rt, 4, H / 2));
    assert!(green(pixel(&r, &rt, W - 4, H / 2)), "{:?}", pixel(&r, &rt, W - 4, H / 2));
    // A rect larger than the target is clamped; one of the whole target draws directly.
    let all = ViewParams { viewport: Some([0, 0, W * 2, H * 2]), ..view(Color::rgba(0.0, 0.0, 1.0, 1.0), 2.0) };
    r.render_scene(&mut db, &mut scene, &all, &mut rt);
    assert!(blue(pixel(&r, &rt, 4, 4)) && blue(pixel(&r, &rt, W - 4, H - 4)));
}

#[test]
fn depth_only_cameras_draw_over_the_cameras_before() {
    register_builtin_components();
    let Some(mut r) = renderer() else { return };
    let mut db = AssetDatabase::new();
    let mut scene = Scene::new();
    // A small red cube in front (layer 0) and a large blue cube behind it (layer 1).
    let (red_m, blue_m) = (
        unlit(&mut db, "red", Color::rgba(1.0, 0.0, 0.0, 1.0), ""),
        unlit(&mut db, "blue", Color::rgba(0.0, 0.0, 1.0, 1.0), ""),
    );
    cube(&mut scene, Vec3::new(0.0, 0.0, 0.0), 1.0, &red_m, 0);
    cube(&mut scene, Vec3::new(0.0, 0.0, 3.0), 4.0, &blue_m, 1);
    let aspect = W as f32 / H as f32;
    let mut rt = r.create_render_target(W, H);
    let base = ViewParams { culling_mask: 1, ..view(Color::rgba(0.0, 1.0, 0.0, 1.0), aspect) };
    let overlay = ViewParams { culling_mask: 2, keep_color: true, ..base.clone() };

    // Depth Only: the blue cube is drawn over everything the first camera drew, the red cube too.
    r.render_scene(&mut db, &mut scene, &base, &mut rt);
    assert!(red(pixel(&r, &rt, W / 2, H / 2)));
    r.render_scene(&mut db, &mut scene, &overlay, &mut rt);
    assert!(blue(pixel(&r, &rt, W / 2, H / 2)), "{:?}", pixel(&r, &rt, W / 2, H / 2));
    assert!(green(pixel(&r, &rt, 1, 1)), "the colour outside the blue cube stays: {:?}", pixel(&r, &rt, 1, 1));

    // Don't Clear keeps the depth too: the red cube in front still hides the blue one.
    let keep_all = ViewParams { keep_depth: true, ..overlay.clone() };
    r.render_scene(&mut db, &mut scene, &base, &mut rt);
    r.render_scene(&mut db, &mut scene, &keep_all, &mut rt);
    assert!(red(pixel(&r, &rt, W / 2, H / 2)), "{:?}", pixel(&r, &rt, W / 2, H / 2));
    assert!(blue(pixel(&r, &rt, W / 2 + 8, H / 2)));

    // A Depth Only camera with post-processing starts from the image so far (tonemapped, still green outside).
    let mut post = overlay.clone();
    post.post.enabled = true;
    r.render_scene(&mut db, &mut scene, &base, &mut rt);
    r.render_scene(&mut db, &mut scene, &post, &mut rt);
    let p = pixel(&r, &rt, 1, 1);
    assert!(p[1] > 100 && p[0] < 60 && p[2] < 60, "{p:?}");
}

#[test]
fn cameras_draw_into_render_textures_that_materials_sample() {
    register_builtin_components();
    let Some(mut r) = renderer() else { return };
    let mut db = AssetDatabase::new();
    let mut scene = Scene::new();
    let tex = Arc::new(Texture::render_texture("RT", 16, 16, 1, 1));
    db.register_transient_texture("rt:test", Some(tex.clone()));
    // A screen-filling quad (a flat cube) showing the render texture.
    let screen = unlit(&mut db, "screen", Color::WHITE, "rt:test");
    cube(&mut scene, Vec3::ZERO, 8.0, &screen, 0);

    // The camera into the texture sees its own screen: that draw reads black (no feedback loop), around it red.
    let aspect = W as f32 / H as f32;
    r.render_to_texture(&mut db, &mut scene, &view(Color::rgba(1.0, 0.0, 0.0, 1.0), 1.0), &tex);
    let mut rt = r.create_render_target(W, H);
    r.render_scene(&mut db, &mut scene, &view(Color::rgba(0.0, 0.0, 0.0, 1.0), aspect), &mut rt);
    // The quad fills the view; the texture's centre was black (its own quad), its border red.
    let centre = pixel(&r, &rt, W / 2, H / 2);
    assert!(centre[0] < 40, "{centre:?}");

    // Nothing in front of the texture camera: the whole texture is its clear colour.
    let far = ViewParams { culling_mask: 0, ..view(Color::rgba(0.0, 1.0, 0.0, 1.0), 1.0) };
    r.render_to_texture(&mut db, &mut scene, &far, &tex);
    r.render_scene(&mut db, &mut scene, &view(Color::rgba(0.0, 0.0, 0.0, 1.0), aspect), &mut rt);
    assert!(green(pixel(&r, &rt, W / 2, H / 2)), "{:?}", pixel(&r, &rt, W / 2, H / 2));
    let target = r.render_texture_target(&tex).expect("target");
    assert_eq!((target.width, target.height), (16, 16));
    // Not a render texture: ignored.
    let plain = Arc::new(Texture { width: 1, height: 1, rgba: vec![255; 4], ..Default::default() });
    r.render_to_texture(&mut db, &mut scene, &far, &plain);
}

#[test]
fn fxaa_softens_the_edges_of_the_image() {
    register_builtin_components();
    let Some(mut r) = renderer() else { return };
    let mut db = AssetDatabase::new();
    let mut scene = Scene::new();
    let white = unlit(&mut db, "white", Color::rgba(1.0, 1.0, 1.0, 1.0), "");
    cube(&mut scene, Vec3::ZERO, 2.0, &white, 0);
    let mut rt = r.create_render_target(W, W);
    // A camera rolled by 45 degrees: the cube's edges cross the pixel grid diagonally.
    let eye = Vec3::new(0.0, 0.0, -5.0);
    let rolled = ViewParams {
        view: Mat4::look_at_lh(eye, Vec3::ZERO, Vec3::new(1.0, 1.0, 0.0).normalize()),
        ..view(Color::rgba(0.0, 0.0, 0.0, 1.0), 1.0)
    };
    // Pixels between black and white.
    let mut soft = |antialiasing: Antialiasing| {
        r.render_scene(&mut db, &mut scene, &ViewParams { antialiasing, ..rolled.clone() }, &mut rt);
        r.readback_rgba(&rt).unwrap().chunks(4).filter(|p| p[0] > 20 && p[0] < 235).count()
    };
    let (hard, smooth) = (soft(Antialiasing::Off), soft(Antialiasing::Fxaa));
    assert!(smooth > hard + 20, "edge pixels without FXAA {hard}, with {smooth}");
}
