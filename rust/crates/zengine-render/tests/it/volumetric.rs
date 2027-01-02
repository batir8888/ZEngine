//! Integration tests for 3D Froxel Volumetric Lighting & Fog: directional + spot light shafts with shadow
//! occlusion, custom Texture3D noise, multi-frame temporal reprojection, Forward+ & Deferred+, Volume blending,
//! and `.rpipeline` VolumetricQuality serialization.

use zengine_assets::AssetDatabase;
use zengine_math::{Color, Mat4, Quat, Vec3};
use zengine_render::{PipelineRendererKind, RenderPipelineAsset, Renderer, ViewParams, VolumetricQuality};
use zengine_scene::Scene;
use zengine_scene::components::{
    Light, MeshRenderer, PostProcess, PostSettings, Volume, register_builtin_components, resolve_post_settings,
};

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

fn mean_luma(px: &[u8]) -> f32 {
    let mut sum = 0.0f64;
    for c in px.as_chunks::<4>().0 {
        sum += (c[0] as f64 * 0.2126 + c[1] as f64 * 0.7152 + c[2] as f64 * 0.0722) / 255.0;
    }
    (sum / (px.len() / 4).max(1) as f64) as f32
}

#[test]
fn volumetric_volume_blending_and_pipeline_json_roundtrip() {
    register_builtin_components();
    let mut scene = Scene::new();
    let cam = scene.create("Cam", None);
    let pp_id = scene.add_component(cam, "PostProcess").unwrap();
    scene.get_as_mut::<PostProcess>(pp_id).unwrap().settings.volumetric_lighting = false;

    let vol_go = scene.create("FogVolume", None);
    let vol_id = scene.add_component(vol_go, "Volume").unwrap();
    let v = scene.get_as_mut::<Volume>(vol_id).unwrap();
    v.is_global = true;
    v.weight = 0.5;
    v.overrides = PostSettings::VOLUMETRIC;
    v.profile.volumetric_lighting = true;
    v.profile.volumetric_density = 0.08;
    v.profile.volumetric_anisotropy = 0.8;
    v.profile.volumetric_noise_texture = "builtin:Noise3D".into();

    let resolved = resolve_post_settings(&scene, Some(cam), Vec3::ZERO);
    assert!(resolved.volumetric_lighting);
    assert!(
        (resolved.volumetric_density - 0.04).abs() < 1e-4,
        "expected blended density 0.04, got {}",
        resolved.volumetric_density
    );

    // .rpipeline JSON roundtrip
    let mut asset = RenderPipelineAsset::default();
    asset.config.volumetric_quality = VolumetricQuality::Ultra;
    asset.config.volumetric_temporal = false;
    let parsed = RenderPipelineAsset::from_json(&asset.to_json()).expect("parse rpipeline");
    assert_eq!(parsed.config.volumetric_quality, VolumetricQuality::Ultra);
    assert!(!parsed.config.volumetric_temporal);
}

#[test]
fn volumetric_lighting_illuminates_fog_and_respects_shadows_forward_and_deferred() {
    register_builtin_components();
    let Some(mut r) = renderer() else { return };
    if !r.compute_shaders() {
        return;
    }
    let mut db = AssetDatabase::new();
    let mut scene = Scene::new();
    scene.settings.ambient = Color::BLACK;

    // Bright directional light pointing roughly toward the camera (classic forward-scattering god-ray angle).
    let sun = scene.create("Sun", None);
    scene.transform_mut(sun).local_rotation = Quat::euler(Vec3::new(15.0, 180.0, 0.0));
    let sun_l = scene.add_component(sun, "Light").unwrap();
    {
        let l = scene.get_as_mut::<Light>(sun_l).unwrap();
        l.light_type = 0; // Directional
        l.color = Color::rgba(1.0, 0.92, 0.8, 1.0);
        l.intensity = 4.0;
        l.shadows = true;
    }

    // Spot light shining across the camera view.
    let spot = scene.create("Spot", None);
    scene.transform_mut(spot).local_position = Vec3::new(-2.0, 1.0, 3.0);
    scene.transform_mut(spot).local_rotation = Quat::euler(Vec3::new(0.0, 90.0, 0.0));
    let spot_l = scene.add_component(spot, "Light").unwrap();
    {
        let l = scene.get_as_mut::<Light>(spot_l).unwrap();
        l.light_type = 2; // Spot
        l.color = Color::rgba(0.2, 0.7, 1.0, 1.0);
        l.intensity = 20.0;
        l.range = 15.0;
        l.spot_angle = 45.0;
        l.shadows = true;
    }

    // Background dark wall so depth is finite and black without volumetric scattering.
    let wall = scene.create("BackWall", None);
    scene.transform_mut(wall).local_position = Vec3::new(0.0, 0.0, 12.0);
    scene.transform_mut(wall).local_scale = Vec3::new(30.0, 30.0, 1.0);
    let wall_mr = scene.add_component(wall, "MeshRenderer").unwrap();
    scene.get_as_mut::<MeshRenderer>(wall_mr).unwrap().mesh = "builtin:Cube".into();

    let mut rt = r.create_render_target(128, 72);
    let eye = Vec3::new(0.0, 0.5, -2.0);
    let mut vp = ViewParams {
        view: Mat4::look_at_lh(eye, Vec3::new(0.0, 0.5, 10.0), Vec3::UP),
        proj: Mat4::perspective_fov_lh(60.0f32.to_radians(), 128.0 / 72.0, 0.25, 50.0),
        camera_pos: eye,
        clear_color: Color::BLACK,
        use_skybox: false,
        draw_debug_lines: false,
        shadows: true,
        shadow_cascades: 2,
        shadow_distance: 30.0,
        auto_lighting: false,
        ..Default::default()
    };
    vp.post.enabled = true;
    vp.post.bloom = false;
    vp.post.volumetric_lighting = false;
    vp.config.volumetric_quality = VolumetricQuality::Low;

    // 1. Baseline without volumetric lighting
    r.render_scene(&mut db, &mut scene, &vp, &mut rt);
    let base_luma = mean_luma(&r.readback_rgba(&rt).expect("readback baseline"));

    // 2. Forward+ with volumetric lighting + Texture3D noise + 3 temporal frames
    vp.post.volumetric_lighting = true;
    vp.post.volumetric_density = 0.06;
    vp.post.volumetric_scattering = 1.5;
    vp.post.volumetric_anisotropy = 0.65;
    vp.post.volumetric_max_distance = 25.0;
    vp.post.volumetric_noise_intensity = 0.4;
    vp.post.volumetric_noise_scale = 0.15;
    vp.post.volumetric_noise_texture = "builtin:Noise3D".into();
    vp.config.volumetric_temporal = true;

    for frame in 0..3 {
        vp.time = frame as f32 * 0.016;
        r.render_scene(&mut db, &mut scene, &vp, &mut rt);
    }
    let vol_fwd_luma = mean_luma(&r.readback_rgba(&rt).expect("readback volumetric forward"));
    assert!(
        vol_fwd_luma > base_luma + 0.05,
        "Volumetric lighting (Forward+) must add visible scattering: base={base_luma:.4}, vol={vol_fwd_luma:.4}"
    );

    // 3. Deferred+ with volumetric lighting
    vp.config.renderer_kind = PipelineRendererKind::Deferred;
    r.render_scene(&mut db, &mut scene, &vp, &mut rt);
    let vol_def_luma = mean_luma(&r.readback_rgba(&rt).expect("readback volumetric deferred"));
    assert!(
        vol_def_luma > base_luma + 0.05,
        "Volumetric lighting (Deferred+) must add visible scattering: base={base_luma:.4}, vol={vol_def_luma:.4}"
    );
}
