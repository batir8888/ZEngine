//! Integration tests for GPU-simulated ParticleSystem: compute spawn, curl turbulence, Texture3D vector field,
//! alive compaction, indirect billboard rendering, lifecycle (Emit/Clear/Stop), and large particle counts.

use zengine_assets::AssetDatabase;
use zengine_math::{Color, Mat4, Vec3};
use zengine_render::{Renderer, ViewParams};
use zengine_scene::Scene;
use zengine_scene::components::{EmitterTransform, ParticleSystem, register_builtin_components};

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

#[test]
fn gpu_particles_spawn_simulate_render_and_clear() {
    register_builtin_components();
    let Some(mut r) = renderer() else { return };
    if !r.compute_shaders() {
        return;
    }
    let mut db = AssetDatabase::new();
    let mut scene = Scene::new();

    let go = scene.create("GpuEmitter", None);
    let cid = scene.add_component(go, "ParticleSystem").unwrap();
    {
        let ps = scene.get_as_mut::<ParticleSystem>(cid).unwrap();
        ps.gpu_simulation = true;
        ps.max_particles = 4096;
        ps.rate = 0.0;
        ps.lifetime_min = 0.5;
        ps.lifetime_max = 0.5;
        ps.speed_min = 0.0;
        ps.speed_max = 0.0;
        ps.radius = 0.0;
        ps.size_min = 1.2;
        ps.size_max = 1.2;
        ps.start_color = Color::rgba(1.0, 0.4, 0.1, 1.0);
        ps.end_color = Color::rgba(1.0, 0.4, 0.1, 1.0);
        ps.blend = 1; // Additive
        ps.noise_strength = 0.5;
        ps.noise_frequency = 1.0;
        ps.vector_field = "builtin:Curl3D".into();
        ps.vector_field_intensity = 0.25;
        ps.stretch_billboard = 0.0;
    }
    let em = EmitterTransform::of(&scene, go);
    scene.get_as_mut::<ParticleSystem>(cid).unwrap().emit(256, Some(&em));
    // CPU particle vec stays empty in GPU mode.
    assert!(scene.get_as::<ParticleSystem>(cid).unwrap().particles.is_empty());

    let mut rt = r.create_render_target(64, 64);
    let vp = ortho_view(Vec3::new(0.0, 0.0, -5.0), Vec3::ZERO, 4.0);

    r.update_effects(&mut db, &scene, 0.0);
    r.render_scene(&mut db, &mut scene, &vp, &mut rt);
    assert_eq!(r.gpu_particle_alive_count(cid), Some(256), "all 256 spawned GPU particles should be alive");

    let px = r.readback_rgba(&rt).expect("readback");
    let center = &px[(32 * 64 + 32) * 4..(32 * 64 + 32) * 4 + 4];
    assert!(center[0] > 180, "GPU particles should illuminate center pixel, got {center:?}");

    // Advance past lifetime (0.5s -> 0.6s in steps <= 0.1s) so particles die on GPU.
    for step in 1..=7 {
        r.update_effects(&mut db, &scene, step as f32 * 0.09);
    }
    assert_eq!(r.gpu_particle_alive_count(cid), Some(0), "GPU particles should expire after lifetime");

    // Emit again and immediately test Clear().
    scene.get_as_mut::<ParticleSystem>(cid).unwrap().emit(100, Some(&em));
    r.update_effects(&mut db, &scene, 0.70);
    assert_eq!(r.gpu_particle_alive_count(cid), Some(100));

    scene.get_as_mut::<ParticleSystem>(cid).unwrap().clear();
    r.update_effects(&mut db, &scene, 0.71);
    assert_eq!(r.gpu_particle_alive_count(cid), Some(0), "Clear() must reset GPU particle slots");
}

#[test]
fn gpu_particles_handles_50k_particles_and_soft_stretched_mode() {
    register_builtin_components();
    let Some(mut r) = renderer() else { return };
    if !r.compute_shaders() {
        return;
    }
    let mut db = AssetDatabase::new();
    let mut scene = Scene::new();

    let go = scene.create("LargeGpuEmitter", None);
    let cid = scene.add_component(go, "ParticleSystem").unwrap();
    {
        let ps = scene.get_as_mut::<ParticleSystem>(cid).unwrap();
        ps.gpu_simulation = true;
        ps.max_particles = 50_000;
        ps.rate = 0.0;
        ps.lifetime_min = 2.0;
        ps.lifetime_max = 2.0;
        ps.speed_min = 2.0;
        ps.speed_max = 5.0;
        ps.stretch_billboard = 0.35;
        ps.soft_particles = 0.5;
        ps.depth_collision = true;
        ps.collision_bounce = 0.5;
        ps.drag = 0.4;
        ps.blend = 0; // Alpha
    }
    let em = EmitterTransform::of(&scene, go);
    scene.get_as_mut::<ParticleSystem>(cid).unwrap().emit(50_000, Some(&em));

    let mut rt = r.create_render_target(64, 64);
    let vp = ortho_view(Vec3::new(0.0, 0.0, -5.0), Vec3::ZERO, 6.0);
    r.update_effects(&mut db, &scene, 0.0);
    r.update_effects(&mut db, &scene, 0.016);
    r.render_scene(&mut db, &mut scene, &vp, &mut rt);
    assert_eq!(r.gpu_particle_alive_count(cid), Some(50_000), "50k GPU particles should simulate and compact cleanly");
}
