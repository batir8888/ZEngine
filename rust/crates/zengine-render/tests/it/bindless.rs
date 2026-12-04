//! Bindless textures and GPU material table (backlog G-3): image equivalence with the fallback path across
//! forward, occlusion culling, and SSR/SSRTGI modes, plus safe slot reclamation when textures are dropped.

use std::sync::Arc;

use zengine_assets::{AssetDatabase, Material, Texture};
use zengine_math::{Color, DEG2RAD, Mat4, Quat, Vec2, Vec3};
use zengine_render::{Renderer, ViewParams};
use zengine_scene::Scene;
use zengine_scene::components::{Light, MeshRenderer, register_builtin_components};

use crate::common::skip_or_fail;

const W: u32 = 320;
const H: u32 = 180;

fn renderer() -> Option<Renderer> {
    register_builtin_components();
    match Renderer::headless() {
        Ok(r) => Some(r),
        Err(e) if std::env::var_os("CI").is_some() => {
            eprintln!("skipped: {e}");
            None
        }
        Err(e) => panic!("{e}"),
    }
}

fn tex_2x2(srgb: bool, pixels: [[u8; 4]; 4]) -> Arc<Texture> {
    Arc::new(Texture {
        width: 2,
        height: 2,
        srgb,
        mipmaps: false,
        rgba: pixels.into_iter().flatten().collect(),
        ..Default::default()
    })
}

fn tex_1x1(srgb: bool, rgba: [u8; 4]) -> Arc<Texture> {
    Arc::new(Texture { width: 1, height: 1, srgb, mipmaps: false, rgba: rgba.to_vec(), ..Default::default() })
}

fn add_mesh(scene: &mut Scene, name: &str, pos: Vec3, scale: Vec3, mesh: &str, material: &str) {
    let go = scene.create(name, None);
    let mut t = scene.transform_mut(go);
    t.local_position = pos;
    t.local_scale = scale;
    drop(t);
    let id = scene.add_component(go, "MeshRenderer").unwrap();
    let mr = scene.get_as_mut::<MeshRenderer>(id).unwrap();
    mr.mesh = mesh.into();
    mr.material = material.into();
}

fn assert_images_close(a: &[u8], b: &[u8], label: &str) {
    assert_eq!(a.len(), b.len());
    let mut max_diff = 0u8;
    let mut diffs = 0usize;
    for (&x, &y) in a.iter().zip(b.iter()) {
        let d = x.abs_diff(y);
        if d > 1 {
            diffs += 1;
            max_diff = max_diff.max(d);
        }
    }
    assert_eq!(diffs, 0, "{label}: {diffs} channels differ by more than 1 (max diff {max_diff})");
}

#[test]
fn bindless_matches_fallback() {
    let Some(mut r) = renderer() else { return };
    if !r.bindless_supported() {
        skip_or_fail("device does not support bindless textures");
        return;
    }

    let mut db = AssetDatabase::new();
    // Register distinct textures covering all 7 built-in material slots.
    db.register_transient_texture(
        "bl:albedo_a",
        Some(tex_2x2(true, [[220, 60, 40, 255], [40, 200, 70, 255], [60, 80, 230, 255], [230, 220, 50, 255]])),
    );
    db.register_transient_texture(
        "bl:albedo_b",
        Some(Arc::new(Texture {
            filter_mode: 0,
            wrap_mode: 1,
            ..(*tex_2x2(true, [[50, 180, 220, 255], [220, 50, 190, 255], [190, 220, 60, 255], [240, 240, 240, 255]]))
                .clone()
        })),
    );
    db.register_transient_texture(
        "bl:cutout_tex",
        Some(tex_2x2(true, [[255, 220, 40, 255], [255, 220, 40, 0], [40, 220, 255, 0], [40, 220, 255, 255]])),
    );
    db.register_transient_texture(
        "bl:normal",
        Some(tex_2x2(false, [[180, 128, 240, 255], [90, 170, 240, 255], [128, 90, 240, 255], [160, 160, 240, 255]])),
    );
    db.register_transient_texture("bl:mr", Some(tex_1x1(false, [0, 80, 200, 255])));
    db.register_transient_texture("bl:ao", Some(tex_1x1(false, [140, 140, 140, 255])));
    db.register_transient_texture("bl:emission", Some(tex_1x1(true, [40, 210, 255, 255])));
    db.register_transient_texture("bl:detail_albedo", Some(tex_1x1(false, [192, 160, 96, 255])));
    db.register_transient_texture("bl:detail_normal", Some(tex_1x1(false, [140, 110, 250, 255])));
    db.register_transient_texture(
        "bl:detail_mask",
        Some(tex_2x2(false, [[255, 0, 0, 255], [0, 0, 0, 255], [255, 0, 0, 0], [180, 0, 0, 200]])),
    );

    let meshes = ["builtin:Cube", "builtin:Sphere", "builtin:Cylinder", "builtin:Capsule"];
    let mut mats = Vec::new();
    for i in 0..18 {
        let mut m = Material {
            color: Color::rgba(
                0.25 + ((i * 37) % 100) as f32 * 0.007,
                0.25 + ((i * 53) % 100) as f32 * 0.007,
                0.25 + ((i * 71) % 100) as f32 * 0.007,
                1.0,
            ),
            roughness: 0.2 + (i % 5) as f32 * 0.15,
            metallic: if i % 3 == 0 { 0.85 } else { 0.1 },
            tiling: Vec2::new(1.0 + (i % 3) as f32 * 0.5, 1.0),
            ..Default::default()
        };
        match i % 6 {
            0 => {
                m.albedo_map = "bl:albedo_a".into();
                m.normal_map = "bl:normal".into();
                m.normal_scale = 0.8;
            }
            1 => {
                m.albedo_map = "bl:albedo_b".into();
                m.metallic_roughness_map = "bl:mr".into();
                m.occlusion_map = "bl:ao".into();
                m.occlusion_strength = 0.7;
            }
            2 => {
                m.albedo_map = "bl:cutout_tex".into();
                m.blend_mode = 1;
                m.cutoff = 0.5;
                m.double_sided = true;
            }
            3 => {
                m.emission = Color::rgba(0.6, 0.4, 0.2, 1.0);
                m.emission_map = "bl:emission".into();
                m.detail_mask = "bl:detail_mask".into();
                m.detail_albedo_map = "bl:detail_albedo".into();
                m.detail_normal_map = "bl:detail_normal".into();
                m.detail_tiling = Vec2::new(2.0, 2.0);
                m.detail_normal_scale = 0.6;
            }
            4 => {
                m.shader = "Unlit".into();
                m.albedo_map = "bl:albedo_a".into();
            }
            _ => {
                m.double_sided = i % 2 == 1;
            }
        }
        let name = format!("bl:mat{i}");
        db.register_transient_material(&name, Some(Arc::new(m)));
        mats.push(name);
    }

    let mut scene = Scene::new();
    let sun = scene.create("Sun", None);
    scene.transform_mut(sun).local_rotation = Quat::euler(Vec3::new(45.0, -35.0, 0.0));
    scene.add(sun, Light { intensity: 1.5, shadows: false, ..Default::default() });

    // Mix single-instance and multi-instance objects across different materials and pooled meshes.
    for (i, mat) in mats.iter().enumerate() {
        let x = ((i % 6) as f32 - 2.5) * 1.8;
        let z = (i / 6) as f32 * 2.2 - 1.5;
        let mesh = meshes[i % meshes.len()];
        add_mesh(&mut scene, &format!("Single{i}"), Vec3::new(x, 0.6, z), Vec3::ONE, mesh, mat);
        if i % 3 == 0 {
            add_mesh(
                &mut scene,
                &format!("Pair{i}"),
                Vec3::new(x + 0.5, 1.8, z),
                Vec3::new(0.65, 0.65, 0.65),
                mesh,
                mat,
            );
        }
    }
    add_mesh(&mut scene, "Ground", Vec3::new(0.0, 0.0, 1.5), Vec3::new(2.0, 1.0, 2.0), "builtin:Plane", &mats[5]);

    let eye = Vec3::new(0.0, 4.2, -7.5);
    let base_vp = ViewParams {
        camera_pos: eye,
        view: Mat4::look_at_lh(eye, Vec3::new(0.0, 0.5, 1.0), Vec3::UP),
        proj: Mat4::perspective_fov_lh(55.0 * DEG2RAD, W as f32 / H as f32, 0.1, 100.0),
        draw_debug_lines: false,
        shadows: false,
        ..Default::default()
    };

    // 1. Plain forward pass.
    let (mut rt_on, mut rt_off) = (r.create_render_target(W, H), r.create_render_target(W, H));
    r.set_bindless(true);
    r.render_scene(&mut db, &mut scene, &base_vp, &mut rt_on);
    let img_on = r.readback_rgba(&rt_on).unwrap();
    r.set_bindless(false);
    r.render_scene(&mut db, &mut scene, &base_vp, &mut rt_off);
    let img_off = r.readback_rgba(&rt_off).unwrap();
    assert_images_close(&img_on, &img_off, "forward");

    // 2. Occlusion culling (early + late indirect multi-draw).
    r.set_occlusion_min_triangles(0);
    let occ_vp = ViewParams { occlusion_culling: true, history: 42, ..base_vp.clone() };
    let (mut rt_occ_on, mut rt_occ_off) = (r.create_render_target(W, H), r.create_render_target(W, H));
    r.set_bindless(true);
    for _ in 0..3 {
        r.render_scene(&mut db, &mut scene, &occ_vp, &mut rt_occ_on);
    }
    let occ_on = r.readback_rgba(&rt_occ_on).unwrap();
    r.set_bindless(false);
    for _ in 0..3 {
        r.render_scene(&mut db, &mut scene, &occ_vp, &mut rt_occ_off);
    }
    let occ_off = r.readback_rgba(&rt_occ_off).unwrap();
    assert_images_close(&occ_on, &occ_off, "occlusion");

    // 3. Post-processing + SSR (exercises PSMeshG bindless) and SSR + SSRTGI (exercises PSMeshGI bindless).
    // Use fresh Renderer instances so PostPass::time starts at 0.0 identically for both runs.
    let mut ssr_vp = base_vp.clone();
    ssr_vp.post.enabled = true;
    ssr_vp.post.ssr = true;
    ssr_vp.post.ssrtgi = false;
    ssr_vp.post.bloom = false;
    ssr_vp.post.tonemap = 0;

    let mut gi_vp = ssr_vp.clone();
    gi_vp.post.ssrtgi = true;

    for (label, vp, frames) in [("ssr", &ssr_vp, 1), ("ssr+ssrtgi", &gi_vp, 2)] {
        let mut r_on = renderer().unwrap();
        let mut r_off = renderer().unwrap();
        r_on.set_bindless(true);
        r_off.set_bindless(false);
        let (mut rt_on, mut rt_off) = (r_on.create_render_target(W, H), r_off.create_render_target(W, H));
        for _ in 0..frames {
            r_on.render_scene(&mut db, &mut scene, vp, &mut rt_on);
            r_off.render_scene(&mut db, &mut scene, vp, &mut rt_off);
        }
        let img_on = r_on.readback_rgba(&rt_on).unwrap();
        let img_off = r_off.readback_rgba(&rt_off).unwrap();
        assert_images_close(&img_on, &img_off, label);
        let m1 = r_on.debug_messages();
        let m2 = r_off.debug_messages();
        assert!(m1.is_empty(), "{label} (on) debug messages:\n{}", m1.join("\n"));
        assert!(m2.is_empty(), "{label} (off) debug messages:\n{}", m2.join("\n"));
    }

    let msgs = r.debug_messages();
    assert!(msgs.is_empty(), "backend debug messages:\n{}", msgs.join("\n"));
}

#[test]
fn bindless_texture_drop_and_reuse() {
    let Some(mut r) = renderer() else { return };
    if !r.bindless_supported() {
        skip_or_fail("device does not support bindless textures");
        return;
    }
    r.set_bindless(true);

    let mut db = AssetDatabase::new();
    db.register_transient_texture("bl:drop_tex", Some(tex_1x1(true, [240, 20, 20, 255])));
    db.register_transient_material(
        "bl:drop_mat",
        Some(Arc::new(Material {
            shader: "Unlit".into(),
            color: Color::WHITE,
            albedo_map: "bl:drop_tex".into(),
            ..Default::default()
        })),
    );
    let mut scene = Scene::new();
    add_mesh(&mut scene, "Quad", Vec3::ZERO, Vec3::new(6.0, 6.0, 6.0), "builtin:Cube", "bl:drop_mat");

    let eye = Vec3::new(0.0, 0.0, -4.0);
    let vp = ViewParams {
        camera_pos: eye,
        view: Mat4::look_at_lh(eye, Vec3::ZERO, Vec3::UP),
        proj: Mat4::perspective_fov_lh(60.0 * DEG2RAD, 1.0, 0.1, 20.0),
        draw_debug_lines: false,
        shadows: false,
        ..Default::default()
    };
    let mut rt = r.create_render_target(64, 64);
    r.render_scene(&mut db, &mut scene, &vp, &mut rt);
    let px1 = r.readback_rgba(&rt).unwrap();
    let center1 = &px1[(32 * 64 + 32) * 4..(32 * 64 + 32) * 4 + 4];
    assert!(center1[0] > 180 && center1[1] < 40 && center1[2] < 40, "expected red, got {center1:?}");

    // Drop the old texture and material, render an empty frame so GPU retires old references, then upload green.
    db.register_transient_texture("bl:drop_tex", None);
    db.register_transient_material("bl:drop_mat", None);
    let mut empty = Scene::new();
    r.render_scene(&mut db, &mut empty, &vp, &mut rt);
    r.render_scene(&mut db, &mut empty, &vp, &mut rt);

    db.register_transient_texture("bl:new_tex", Some(tex_1x1(true, [20, 240, 30, 255])));
    db.register_transient_material(
        "bl:new_mat",
        Some(Arc::new(Material {
            shader: "Unlit".into(),
            color: Color::WHITE,
            albedo_map: "bl:new_tex".into(),
            ..Default::default()
        })),
    );
    let mut scene2 = Scene::new();
    add_mesh(&mut scene2, "Quad2", Vec3::ZERO, Vec3::new(6.0, 6.0, 6.0), "builtin:Cube", "bl:new_mat");
    r.render_scene(&mut db, &mut scene2, &vp, &mut rt);
    let px2 = r.readback_rgba(&rt).unwrap();
    let center2 = &px2[(32 * 64 + 32) * 4..(32 * 64 + 32) * 4 + 4];
    assert!(center2[1] > 180 && center2[0] < 40 && center2[2] < 40, "expected green, got {center2:?}");

    let msgs = r.debug_messages();
    assert!(msgs.is_empty(), "backend debug messages:\n{}", msgs.join("\n"));
}

#[test]
fn bindless_cutout_shadows_match_fallback() {
    let Some(mut r) = renderer() else { return };
    if !r.bindless_supported() {
        skip_or_fail("device does not support bindless textures");
        return;
    }

    let mut db = AssetDatabase::new();
    db.register_transient_texture(
        "bl:cut_a",
        Some(tex_2x2(true, [[255, 80, 40, 255], [255, 80, 40, 0], [40, 80, 255, 0], [40, 80, 255, 255]])),
    );
    db.register_transient_texture(
        "bl:cut_b",
        Some(Arc::new(Texture {
            filter_mode: 0,
            wrap_mode: 1,
            ..(*tex_2x2(true, [[80, 240, 80, 0], [80, 240, 80, 255], [240, 240, 80, 255], [240, 240, 80, 0]])).clone()
        })),
    );
    db.register_transient_material(
        "bl:ground",
        Some(Arc::new(Material { color: Color::WHITE, roughness: 0.9, ..Default::default() })),
    );
    for (i, (tex, ds, cutoff)) in
        [("bl:cut_a", false, 0.5), ("bl:cut_b", false, 0.4), ("bl:cut_a", true, 0.6), ("bl:cut_b", true, 0.5)]
            .into_iter()
            .enumerate()
    {
        db.register_transient_material(
            &format!("bl:cut_mat{i}"),
            Some(Arc::new(Material {
                color: Color::WHITE,
                albedo_map: tex.into(),
                blend_mode: 1,
                cutoff,
                double_sided: ds,
                ..Default::default()
            })),
        );
    }

    let mut scene = Scene::new();
    let sun = scene.create("Sun", None);
    scene.transform_mut(sun).local_rotation = Quat::euler(Vec3::new(55.0, -30.0, 0.0));
    scene.add(sun, Light { intensity: 2.0, shadows: true, ..Default::default() });
    add_mesh(&mut scene, "Floor", Vec3::ZERO, Vec3::new(2.0, 1.0, 2.0), "builtin:Plane", "bl:ground");
    add_mesh(&mut scene, "C0", Vec3::new(-3.0, 1.2, 0.0), Vec3::ONE, "builtin:Cube", "bl:cut_mat0");
    add_mesh(&mut scene, "C1", Vec3::new(-1.0, 1.2, 0.0), Vec3::ONE, "builtin:Sphere", "bl:cut_mat1");
    add_mesh(&mut scene, "C2", Vec3::new(1.0, 1.2, 0.0), Vec3::ONE, "builtin:Cylinder", "bl:cut_mat2");
    add_mesh(&mut scene, "C3", Vec3::new(3.0, 1.2, 0.0), Vec3::ONE, "builtin:Cube", "bl:cut_mat3");

    let eye = Vec3::new(0.0, 5.5, -7.5);
    let vp = ViewParams {
        camera_pos: eye,
        view: Mat4::look_at_lh(eye, Vec3::new(0.0, 0.5, 0.0), Vec3::UP),
        proj: Mat4::perspective_fov_lh(50.0 * DEG2RAD, W as f32 / H as f32, 0.1, 100.0),
        draw_debug_lines: false,
        shadows: true,
        ..Default::default()
    };
    let (mut rt_on, mut rt_off) = (r.create_render_target(W, H), r.create_render_target(W, H));
    r.set_bindless(true);
    r.render_scene(&mut db, &mut scene, &vp, &mut rt_on);
    let img_on = r.readback_rgba(&rt_on).unwrap();
    r.set_bindless(false);
    r.render_scene(&mut db, &mut scene, &vp, &mut rt_off);
    let img_off = r.readback_rgba(&rt_off).unwrap();
    assert_images_close(&img_on, &img_off, "cutout shadows");
    let msgs = r.debug_messages();
    assert!(msgs.is_empty(), "backend debug messages:\n{}", msgs.join("\n"));
}

#[test]
fn bindless_lightmaps_match_fallback() {
    use zengine_gi::{BakeJob, BakeScene, BakeSettings, lightmap_targets};
    use zengine_scene::static_flags;

    let Some(mut r) = renderer() else { return };
    if !r.bindless_supported() {
        skip_or_fail("device does not support bindless textures");
        return;
    }

    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("Assets")).unwrap();
    let mut db = AssetDatabase::new();
    db.set_project_root(dir.path());
    db.refresh();

    db.register_transient_texture(
        "bl:lm_tex_a",
        Some(tex_2x2(true, [[220, 160, 120, 255], [180, 210, 140, 255], [140, 170, 220, 255], [230, 230, 200, 255]])),
    );
    db.register_transient_texture(
        "bl:lm_tex_b",
        Some(Arc::new(Texture { filter_mode: 0, wrap_mode: 1, ..(*tex_1x1(true, [160, 200, 240, 255])).clone() })),
    );
    db.register_transient_material(
        "bl:lm_floor",
        Some(Arc::new(Material { color: Color::WHITE, albedo_map: "bl:lm_tex_a".into(), ..Default::default() })),
    );
    db.register_transient_material(
        "bl:lm_box_a",
        Some(Arc::new(Material {
            color: Color::rgba(0.9, 0.7, 0.6, 1.0),
            albedo_map: "bl:lm_tex_b".into(),
            ..Default::default()
        })),
    );
    db.register_transient_material(
        "bl:lm_box_b",
        Some(Arc::new(Material { color: Color::rgba(0.6, 0.9, 0.7, 1.0), double_sided: true, ..Default::default() })),
    );

    let mut scene = Scene::new();
    scene.settings.ambient = Color::BLACK;
    scene.settings.sky_top = Color::BLACK;
    scene.settings.sky_horizon = Color::BLACK;
    scene.settings.sky_ground = Color::BLACK;

    for (name, pos, scale, mesh, mat) in [
        ("Floor", Vec3::ZERO, Vec3::new(1.2, 1.0, 1.2), "builtin:Plane", "bl:lm_floor"),
        ("CubeA", Vec3::new(-2.0, 0.5, 0.0), Vec3::ONE, "builtin:Cube", "bl:lm_box_a"),
        ("CubeB", Vec3::new(2.0, 0.5, 0.5), Vec3::new(1.2, 1.0, 1.2), "builtin:Cube", "bl:lm_box_b"),
        ("SphereC", Vec3::new(0.0, 0.6, 2.0), Vec3::ONE, "builtin:Sphere", "bl:lm_box_a"),
    ] {
        let go = scene.create(name, None);
        {
            let mut t = scene.transform_mut(go);
            t.local_position = pos;
            t.local_scale = scale;
        }
        scene.get_mut(go).unwrap().static_flags = static_flags::CONTRIBUTE_GI;
        let id = scene.add_component(go, "MeshRenderer").unwrap();
        let mr = scene.get_as_mut::<MeshRenderer>(id).unwrap();
        mr.mesh = mesh.into();
        mr.material = mat.into();
    }
    let lamp = scene.create("Lamp", None);
    scene.transform_mut(lamp).local_position = Vec3::new(0.0, 3.5, -1.0);
    let lid = scene.add_component(lamp, "Light").unwrap();
    {
        let l = scene.get_as_mut::<Light>(lid).unwrap();
        l.light_type = 1;
        l.range = 14.0;
        l.intensity = 5.0;
        l.color = Color::WHITE;
        l.lightmapping = 2;
    }

    let targets = lightmap_targets(&mut db, &scene);
    assert_eq!(targets.len(), 4);
    let mut job = BakeJob::start(
        BakeScene::from_scene(&mut db, &scene),
        &[],
        &targets,
        BakeSettings { lightmap_samples: 24, passes: 1, texels_per_unit: 4.0, ..Default::default() },
        zengine_gi_gpu::tracer(),
    );
    job.wait();
    let data = job.take_result().unwrap();
    std::fs::write(dir.path().join("Assets/Main.lighting"), data.to_json().to_string()).unwrap();
    db.refresh();
    scene.settings.lighting_data = db.ref_from_path("Assets/Main.lighting");

    let eye = Vec3::new(0.0, 4.5, -6.5);
    let vp = ViewParams {
        camera_pos: eye,
        view: Mat4::look_at_lh(eye, Vec3::new(0.0, 0.4, 0.5), Vec3::UP),
        proj: Mat4::perspective_fov_lh(50.0 * DEG2RAD, W as f32 / H as f32, 0.1, 100.0),
        clear_color: Color::BLACK,
        use_skybox: false,
        draw_debug_lines: false,
        shadows: false,
        ..Default::default()
    };

    let (mut rt_on, mut rt_off) = (r.create_render_target(W, H), r.create_render_target(W, H));
    r.set_bindless(true);
    r.render_scene(&mut db, &mut scene, &vp, &mut rt_on);
    let img_on = r.readback_rgba(&rt_on).unwrap();
    r.set_bindless(false);
    r.render_scene(&mut db, &mut scene, &vp, &mut rt_off);
    let img_off = r.readback_rgba(&rt_off).unwrap();
    assert_images_close(&img_on, &img_off, "lightmaps");
    let lit_pixels = img_on.as_chunks::<4>().0.iter().filter(|p| p[0] > 40 || p[1] > 40 || p[2] > 40).count();
    assert!(lit_pixels > 500, "expected lit lightmapped pixels, got {lit_pixels}");
    let msgs = r.debug_messages();
    assert!(msgs.is_empty(), "backend debug messages:\n{}", msgs.join("\n"));
}

#[test]
fn detail_mask_controls_detail_albedo_classic_and_bindless() {
    let Some(mut r) = renderer() else { return };
    if !r.bindless_supported() {
        skip_or_fail("device does not support bindless textures");
        return;
    }

    let mut db = AssetDatabase::new();
    db.register_transient_texture("dm:detail_albedo", Some(tex_1x1(false, [20, 240, 20, 255])));
    db.register_transient_texture("dm:mask_full", Some(tex_1x1(false, [255, 255, 255, 255])));
    db.register_transient_texture("dm:mask_zero_r", Some(tex_1x1(false, [0, 255, 255, 255])));
    db.register_transient_texture("dm:mask_zero_a", Some(tex_1x1(false, [255, 255, 255, 0])));

    let base_mat = || Material {
        color: Color::rgba(0.9, 0.9, 0.9, 1.0),
        metallic: 0.0,
        roughness: 0.9,
        detail_albedo_map: "dm:detail_albedo".into(),
        ..Default::default()
    };
    db.register_transient_material(
        "dm:full",
        Some(Arc::new(Material { detail_mask: "dm:mask_full".into(), ..base_mat() })),
    );
    db.register_transient_material(
        "dm:zero_r",
        Some(Arc::new(Material { detail_mask: "dm:mask_zero_r".into(), ..base_mat() })),
    );
    db.register_transient_material(
        "dm:zero_a",
        Some(Arc::new(Material { detail_mask: "dm:mask_zero_a".into(), ..base_mat() })),
    );
    db.register_transient_material(
        "dm:unmasked_no_detail",
        Some(Arc::new(Material {
            color: Color::rgba(0.9, 0.9, 0.9, 1.0),
            metallic: 0.0,
            roughness: 0.9,
            ..Default::default()
        })),
    );

    let eye = Vec3::new(0.0, 0.0, -3.0);
    let vp = ViewParams {
        camera_pos: eye,
        view: Mat4::look_at_lh(eye, Vec3::ZERO, Vec3::UP),
        proj: Mat4::perspective_fov_lh(50.0 * DEG2RAD, W as f32 / H as f32, 0.1, 100.0),
        clear_color: Color::BLACK,
        use_skybox: false,
        draw_debug_lines: false,
        shadows: false,
        ..Default::default()
    };

    let render_mat = |r: &mut Renderer, db: &mut AssetDatabase, mat: &str, bindless: bool| {
        let mut scene = Scene::new();
        let sun = scene.create("Sun", None);
        scene.transform_mut(sun).local_rotation = Quat::euler(Vec3::new(20.0, 0.0, 0.0));
        scene.add(sun, Light { intensity: 1.5, shadows: false, ..Default::default() });
        add_mesh(&mut scene, "Quad", Vec3::ZERO, Vec3::new(2.0, 2.0, 2.0), "builtin:Cube", mat);
        let mut rt = r.create_render_target(W, H);
        r.set_bindless(bindless);
        r.render_scene(db, &mut scene, &vp, &mut rt);
        r.readback_rgba(&rt).unwrap()
    };

    for bindless in [false, true] {
        let base = render_mat(&mut r, &mut db, "dm:unmasked_no_detail", bindless);
        let zero_r = render_mat(&mut r, &mut db, "dm:zero_r", bindless);
        let zero_a = render_mat(&mut r, &mut db, "dm:zero_a", bindless);
        let full = render_mat(&mut r, &mut db, "dm:full", bindless);

        assert_images_close(&base, &zero_r, "zero red channel suppresses detail albedo");
        assert_images_close(&base, &zero_a, "zero alpha channel suppresses detail albedo");
        let center = ((H / 2) * W + (W / 2)) as usize * 4;
        assert!(
            full[center] + 30 < base[center],
            "full detail mask should attenuate red via green detail albedo (bindless={bindless}): full={:?} base={:?}",
            &full[center..center + 4],
            &base[center..center + 4]
        );
    }
    let msgs = r.debug_messages();
    assert!(msgs.is_empty(), "backend debug messages:\n{}", msgs.join("\n"));
}
