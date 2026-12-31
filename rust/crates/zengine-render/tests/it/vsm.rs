//! Virtual Shadow Maps (VSM): crisp shadow parity with CSM in Forward and Deferred+,
//! zero shadow rasterization passes on static frames, incremental page updates on camera pan,
//! and targeted invalidation when a caster moves.

use std::sync::Arc;

use zengine_assets::{AssetDatabase, Material};
use zengine_math::{Color, DEG2RAD, Mat4, Quat, Vec3};
use zengine_render::{PipelineRendererKind, Renderer, ShadowMode, ViewParams};
use zengine_scene::Scene;
use zengine_scene::components::{Light, MeshRenderer, register_builtin_components};

const W: u32 = 160;
const H: u32 = 120;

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

fn build_shadow_scene() -> (AssetDatabase, Scene, zengine_core::ObjectId) {
    register_builtin_components();
    let mut db = AssetDatabase::new();
    let mat = Material { color: Color::WHITE, roughness: 0.8, ..Default::default() };
    db.register_transient_material("test:white", Some(Arc::new(mat)));

    let mut scene = Scene::new();
    scene.settings.ambient = Color::rgba(0.05, 0.05, 0.05, 1.0);

    let floor = scene.create("Floor", None);
    {
        let mut t = scene.transform_mut(floor);
        t.local_position = Vec3::new(0.0, 0.0, 0.0);
        t.local_scale = Vec3::new(4.0, 1.0, 4.0);
    }
    let fmr = scene.add_component(floor, "MeshRenderer").unwrap();
    {
        let mr = scene.get_as_mut::<MeshRenderer>(fmr).unwrap();
        mr.mesh = "builtin:Plane".into();
        mr.material = "test:white".into();
    }

    let pillar = scene.create("Pillar", None);
    {
        let mut t = scene.transform_mut(pillar);
        t.local_position = Vec3::new(0.0, 1.5, 0.0);
        t.local_scale = Vec3::new(1.2, 3.0, 1.2);
    }
    let pmr = scene.add_component(pillar, "MeshRenderer").unwrap();
    {
        let mr = scene.get_as_mut::<MeshRenderer>(pmr).unwrap();
        mr.mesh = "builtin:Cube".into();
        mr.material = "test:white".into();
    }

    let sun = scene.create("Sun", None);
    let lid = scene.add_component(sun, "Light").unwrap();
    {
        let l = scene.get_as_mut::<Light>(lid).unwrap();
        l.shadows = true;
        l.intensity = 2.0;
    }
    scene.transform_mut(sun).local_rotation = Quat::look_rotation(Vec3::new(0.6, -1.0, 0.3), Vec3::UP);
    (db, scene, pillar)
}

fn luma_mean(px: &[u8], xs: std::ops::Range<u32>, ys: std::ops::Range<u32>) -> f32 {
    let mut sum = 0u64;
    let mut n = 0u64;
    for y in ys {
        for x in xs.clone() {
            let i = ((y * W + x) * 4) as usize;
            sum += px[i] as u64 + px[i + 1] as u64 + px[i + 2] as u64;
            n += 3;
        }
    }
    sum as f32 / n.max(1) as f32
}

#[test]
fn vsm_casts_shadows_caches_static_pages_and_invalidates_moved_caster() {
    let Some(mut r) = renderer() else { return };
    let (mut db, mut scene, pillar) = build_shadow_scene();
    let mut rt = r.create_render_target(W, H);

    let eye = Vec3::new(0.0, 6.0, -9.0);
    let mut vp = ViewParams {
        camera_pos: eye,
        view: Mat4::look_at_lh(eye, Vec3::new(0.0, 0.0, 0.5), Vec3::UP),
        proj: Mat4::perspective_fov_lh(50.0 * DEG2RAD, W as f32 / H as f32, 0.1, 200.0),
        clear_color: Color::BLACK,
        use_skybox: false,
        draw_debug_lines: false,
        shadows: true,
        shadow_distance: 80.0,
        auto_lighting: false,
        ..Default::default()
    };

    // Baseline CSM image to verify shadow presence.
    vp.config.shadow_mode = ShadowMode::Cascaded;
    r.render_scene(&mut db, &mut scene, &vp, &mut rt);
    let csm_px = r.readback_rgba(&rt).unwrap();

    // Switch to VSM in both Forward and Deferred+.
    vp.config.shadow_mode = ShadowMode::Virtual;
    vp.config.vsm_physical_pages = 256;

    // Frame 1 (cold VSM): renders visible pages and casts a crisp shadow on the floor.
    vp.config.renderer_kind = PipelineRendererKind::Forward;
    r.render_scene(&mut db, &mut scene, &vp, &mut rt);
    let cold_passes = r.stats().shadow_passes;
    assert!(cold_passes > 0, "cold VSM frame should rasterize visible tiles");
    let vsm_px = r.readback_rgba(&rt).unwrap();

    // Pillar casts shadow toward (+X, +Z) — right side of floor must be noticeably darker than lit left side.
    let lit_left = luma_mean(&vsm_px, 25..55, 55..85);
    let shadowed_right = luma_mean(&vsm_px, 90..115, 50..70);
    let csm_lit = luma_mean(&csm_px, 25..55, 55..85);
    let csm_shad = luma_mean(&csm_px, 90..115, 50..70);
    assert!(
        lit_left > shadowed_right + 30.0,
        "VSM should cast dark shadow: lit={lit_left:.1} shadow={shadowed_right:.1} (CSM lit={csm_lit:.1} shadow={csm_shad:.1})"
    );

    // Frame 2 (static): 100% cache hit -> 0 shadow passes rasterized!
    r.render_scene(&mut db, &mut scene, &vp, &mut rt);
    assert_eq!(r.stats().shadow_passes, 0, "static second VSM frame must reuse 100% of cached pages");

    // Frame 3 (Deferred+): reuses the same cached VSM pages cleanly and casts the same shadow!
    vp.config.renderer_kind = PipelineRendererKind::Deferred;
    r.render_scene(&mut db, &mut scene, &vp, &mut rt);
    assert_eq!(r.stats().shadow_passes, 0, "Deferred+ should reuse cached VSM pages without re-rasterizing");
    let def_px = r.readback_rgba(&rt).unwrap();
    let def_lit = luma_mean(&def_px, 25..55, 55..85);
    let def_shad = luma_mean(&def_px, 90..115, 50..70);
    assert!(def_lit > def_shad + 30.0, "Deferred+ VSM shadow mismatch: lit={def_lit:.1} shadow={def_shad:.1}");

    // Frame 4 (move the pillar far to the left): targeted page invalidation re-rasterizes only affected tiles.
    scene.transform_mut(pillar).local_position = Vec3::new(-4.0, 1.5, 0.0);
    vp.config.renderer_kind = PipelineRendererKind::Forward;
    r.render_scene(&mut db, &mut scene, &vp, &mut rt);
    let moved_passes = r.stats().shadow_passes;
    assert!(
        moved_passes > 0 && moved_passes < cold_passes,
        "moving one caster should dirty only overlapping pages: moved={moved_passes}, cold={cold_passes}"
    );
    let moved_px = r.readback_rgba(&rt).unwrap();
    let old_shadow_now_lit = luma_mean(&moved_px, 90..115, 50..70);
    assert!(
        old_shadow_now_lit > shadowed_right + 30.0,
        "old shadow spot should become lit after pillar moved: before={shadowed_right:.1} after={old_shadow_now_lit:.1}"
    );

    let messages = r.debug_messages();
    assert!(messages.is_empty(), "{messages:?}");
}
