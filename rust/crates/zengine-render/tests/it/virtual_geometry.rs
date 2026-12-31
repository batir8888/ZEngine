//! Virtualized geometry (hierarchical cluster LOD DAG): watertight rendering at near and far distances
//! in both Forward and Deferred+ pipelines without cracks or Equal-Z mismatches.

use std::sync::Arc;

use zengine_assets::{AssetDatabase, Material, Mesh, Vertex};
use zengine_math::{Aabb, Color, DEG2RAD, Mat4, Vec2, Vec3};
use zengine_render::{PipelineRendererKind, Renderer, ViewParams};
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

fn dense_wavy_grid(n: u32) -> Mesh {
    let mut mesh = Mesh::default();
    for y in 0..=n {
        for x in 0..=n {
            let u = x as f32 / n as f32;
            let v = y as f32 / n as f32;
            let fx = (u - 0.5) * 16.0;
            let fy = (v - 0.5) * 16.0;
            let fz = ((fx * 0.6).sin() * (fy * 0.6).cos()) * 0.35;
            let dx = 0.6 * (fx * 0.6).cos() * (fy * 0.6).cos() * 0.35;
            let dy = -0.6 * (fx * 0.6).sin() * (fy * 0.6).sin() * 0.35;
            let normal = Vec3::new(-dx, -dy, -1.0).normalize();
            mesh.vertices.push(Vertex { position: Vec3::new(fx, fy, fz), normal, uv: Vec2::new(u, v) });
            if x < n && y < n {
                let i = y * (n + 1) + x;
                // Front face pointing towards -Z (camera at -Z looking towards +Z in LH coords).
                mesh.indices.extend([i, i + n + 1, i + n + 2, i, i + n + 2, i + 1]);
            }
        }
    }
    mesh.bounds = Aabb::from_points(mesh.vertices.iter().map(|v| v.position));
    mesh
}

fn coverage(px: &[u8]) -> usize {
    px.as_chunks::<4>().0.iter().filter(|c| c[0] > 10 || c[1] > 10 || c[2] > 10).count()
}

#[test]
fn virtual_geometry_renders_watertight_across_distances_and_pipelines() {
    let Some(mut r) = renderer() else { return };
    register_builtin_components();
    let mut db = AssetDatabase::new();
    let mat = Material { color: Color::rgba(0.85, 0.55, 0.25, 1.0), roughness: 0.5, ..Default::default() };
    db.register_transient_material("test:clay", Some(Arc::new(mat)));
    db.register_transient_mesh("test:wavy", Some(Arc::new(dense_wavy_grid(96)))); // 18,432 tris

    let mut scene = Scene::new();
    scene.settings.ambient = Color::rgba(0.3, 0.3, 0.3, 1.0);
    let go = scene.create("Surface", None);
    let mr = scene.add_component(go, "MeshRenderer").unwrap();
    {
        let mr = scene.get_as_mut::<MeshRenderer>(mr).unwrap();
        mr.mesh = "test:wavy".into();
        mr.material = "test:clay".into();
    }
    let light = scene.create("Sun", None);
    let lid = scene.add_component(light, "Light").unwrap();
    scene.get_as_mut::<Light>(lid).unwrap().shadows = false;

    let mut rt = r.create_render_target(W, H);
    for kind in [PipelineRendererKind::Forward, PipelineRendererKind::Deferred] {
        for dist in [14.0f32, 65.0] {
            let eye = Vec3::new(0.0, 0.0, -dist);
            let mut vp = ViewParams {
                camera_pos: eye,
                view: Mat4::look_at_lh(eye, Vec3::ZERO, Vec3::UP),
                proj: Mat4::perspective_fov_lh(50.0 * DEG2RAD, W as f32 / H as f32, 0.1, 300.0),
                clear_color: Color::BLACK,
                use_skybox: false,
                draw_debug_lines: false,
                shadows: false,
                auto_lighting: false,
                ..Default::default()
            };
            vp.config.renderer_kind = kind;
            vp.config.virtual_geometry = false;
            r.render_scene(&mut db, &mut scene, &vp, &mut rt);
            let std_px = r.readback_rgba(&rt).unwrap();
            let std_cov = coverage(&std_px);

            vp.config.virtual_geometry = true;
            vp.config.cluster_lod_error_px = 1.5;
            r.render_scene(&mut db, &mut scene, &vp, &mut rt);
            let vg_px = r.readback_rgba(&rt).unwrap();
            let vg_cov = coverage(&vg_px);

            if r.gpu_timing_available() {
                let timings = r.collect_gpu_timings(true);
                assert!(
                    timings.iter().any(|(t, _)| *t == "GPU.Meshlets.ClusterLod"),
                    "expected GPU.Meshlets.ClusterLod timer for {kind:?} at dist={dist}: {timings:?}"
                );
            }
            let diff_ratio = (vg_cov as f32 - std_cov as f32).abs() / (std_cov.max(1) as f32);
            assert!(
                std_cov > 200 && diff_ratio < 0.08,
                "watertightness check failed ({kind:?}, dist={dist}): std_cov={std_cov}, vg_cov={vg_cov}"
            );
        }
    }
    let messages = r.debug_messages();
    assert!(messages.is_empty(), "{messages:?}");
}
