//! Mipmap streaming (FR-GFX-14): textures with Streaming Mipmaps hold on the GPU only the levels their objects need
//! on screen, within the memory budget; other textures are uploaded whole.

use std::sync::Arc;

use zengine_assets::{AssetDatabase, Material, Texture};
use zengine_math::{Color, DEG2RAD, Mat4, Vec3};
use zengine_render::{RenderTarget, Renderer, TextureStreaming, ViewParams};
use zengine_scene::Scene;
use zengine_scene::components::{MeshRenderer, register_builtin_components};

const SIZE: u32 = 128;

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

fn view() -> ViewParams<'static> {
    let eye = Vec3::new(0.0, 0.0, -5.0);
    ViewParams {
        camera_pos: eye,
        view: Mat4::look_at_lh(eye, Vec3::new(0.0, 0.0, 100.0), Vec3::UP),
        proj: Mat4::perspective_fov_lh(60.0 * DEG2RAD, 1.0, 0.1, 200.0),
        clear_color: Color::rgba(0.0, 0.0, 0.0, 1.0),
        use_skybox: false,
        draw_debug_lines: false,
        ..Default::default()
    }
}

/// A 256 x 256 orange texture (9 mip levels) and an unlit material showing it.
fn textured(db: &mut AssetDatabase, name: &str, streaming: bool) -> (Arc<Texture>, String) {
    let tex = Arc::new(Texture {
        name: name.into(),
        width: 256,
        height: 256,
        source_width: 256,
        source_height: 256,
        rgba: [255u8, 128, 0, 255].repeat(256 * 256),
        streaming_mipmaps: streaming,
        ..Default::default()
    });
    let tr = format!("test:{name}");
    db.register_transient_texture(&tr, Some(tex.clone()));
    let m = Material { name: name.into(), shader: "Unlit".into(), albedo_map: tr, ..Default::default() };
    let mr = format!("test:{name}_mat");
    db.register_transient_material(&mr, Some(Arc::new(m)));
    (tex, mr)
}

fn cube(scene: &mut Scene, pos: Vec3, material: &str) -> zengine_core::ObjectId {
    let go = scene.create("Cube", None);
    scene.transform_mut(go).local_position = pos;
    let id = scene.add_component(go, "MeshRenderer").unwrap();
    scene.get_as_mut::<MeshRenderer>(id).unwrap().material = material.into();
    go
}

fn centre(r: &Renderer, rt: &RenderTarget) -> [u8; 3] {
    let px = r.readback_rgba(rt).unwrap();
    let i = (((rt.height / 2) * rt.width + rt.width / 2) * 4) as usize;
    [px[i], px[i + 1], px[i + 2]]
}

fn orange(p: [u8; 3]) -> bool {
    p[0] > 200 && (90..170).contains(&p[1]) && p[2] < 40
}

#[test]
fn streamed_textures_load_the_levels_their_objects_need() {
    register_builtin_components();
    let Some(mut r) = renderer() else { return };
    let mut db = AssetDatabase::new();
    let mut scene = Scene::new();
    let (tex, mat) = textured(&mut db, "streamed", true);
    let (whole, whole_mat) = textured(&mut db, "whole", false);
    // A unit cube 50 units away covers a few pixels: a coarse level is enough.
    let go = cube(&mut scene, Vec3::new(0.0, 0.0, 45.0), &mat);
    cube(&mut scene, Vec3::new(8.0, 0.0, 45.0), &whole_mat);
    r.set_texture_streaming(Some(TextureStreaming { budget_mb: 512.0, max_level_reduction: 2, ..Default::default() }));
    let mut rt = r.create_render_target(SIZE, SIZE);
    let vp = view();
    for _ in 0..3 {
        r.render_scene(&mut db, &mut scene, &vp, &mut rt);
    }
    let far = r.loaded_mip_level(&tex).expect("streamed");
    assert!(far >= 4, "a distant cube needs a coarse level, loaded {far}");
    assert!(orange(centre(&r, &rt)), "{:?}", centre(&r, &rt));
    assert_eq!(r.loaded_mip_level(&whole), None, "textures without Streaming Mipmaps are not streamed");
    let s = r.streaming_stats();
    assert_eq!(s.streaming_textures, 1);
    assert_eq!(s.non_streaming_bytes, 349_524, "the whole texture with its mipmaps: {s:?}");
    assert!(s.current_bytes < s.non_streaming_bytes + 2048, "{s:?}");

    // Close to the camera: the full size, uploaded on the next view.
    scene.transform_mut(go).local_position = Vec3::new(0.0, 0.0, -3.0);
    r.render_scene(&mut db, &mut scene, &vp, &mut rt);
    r.render_scene(&mut db, &mut scene, &vp, &mut rt);
    assert_eq!(r.loaded_mip_level(&tex), Some(0));
    assert!(orange(centre(&r, &rt)), "{:?}", centre(&r, &rt));
    assert!(r.streaming_stats().uploads >= 2);

    // Far again: the finer level stays for a few views (other views may still need it), then the coarse one.
    scene.transform_mut(go).local_position = Vec3::new(0.0, 0.0, 45.0);
    r.render_scene(&mut db, &mut scene, &vp, &mut rt);
    assert_eq!(r.loaded_mip_level(&tex), Some(0));
    for _ in 0..40 {
        r.render_scene(&mut db, &mut scene, &vp, &mut rt);
    }
    assert_eq!(r.loaded_mip_level(&tex), Some(far));

    // Streaming off: whole textures again.
    r.set_texture_streaming(None);
    r.render_scene(&mut db, &mut scene, &vp, &mut rt);
    r.render_scene(&mut db, &mut scene, &vp, &mut rt);
    assert_eq!(r.loaded_mip_level(&tex), None);
    assert!(orange(centre(&r, &rt)));
}

#[test]
fn the_budget_drops_levels_up_to_the_max_reduction() {
    register_builtin_components();
    let Some(mut r) = renderer() else { return };
    let mut db = AssetDatabase::new();
    let mut scene = Scene::new();
    let (low, low_mat) = textured(&mut db, "low", true);
    let (high, high_mat) = textured(&mut db, "high", true);
    // A higher priority keeps its detail longer.
    let high = {
        let mut t = (*high).clone();
        t.streaming_priority = 10;
        let t = Arc::new(t);
        db.register_transient_texture("test:high", Some(t.clone()));
        t
    };
    cube(&mut scene, Vec3::new(-0.6, 0.0, -3.0), &low_mat);
    cube(&mut scene, Vec3::new(0.6, 0.0, -3.0), &high_mat);
    let mut rt = r.create_render_target(SIZE, SIZE);
    let vp = view();
    // Both whole: 2 x 350 KB. A budget of 0.5 MB drops a level of the low priority texture only.
    r.set_texture_streaming(Some(TextureStreaming { budget_mb: 0.5, max_level_reduction: 3, ..Default::default() }));
    for _ in 0..3 {
        r.render_scene(&mut db, &mut scene, &vp, &mut rt);
    }
    assert_eq!((r.loaded_mip_level(&low), r.loaded_mip_level(&high)), (Some(1), Some(0)));
    let s = r.streaming_stats();
    assert!(s.target_bytes <= 512 * 1024 && s.desired_bytes > s.target_bytes, "{s:?}");
    assert_eq!(s.pending, 0);
    // No budget at all: both drop as far as the max reduction allows, and no further.
    r.set_texture_streaming(Some(TextureStreaming { budget_mb: 0.0, max_level_reduction: 3, ..Default::default() }));
    for _ in 0..3 {
        r.render_scene(&mut db, &mut scene, &vp, &mut rt);
    }
    assert_eq!((r.loaded_mip_level(&low), r.loaded_mip_level(&high)), (Some(3), Some(3)));
    assert!(r.streaming_stats().target_bytes > 0);
}
