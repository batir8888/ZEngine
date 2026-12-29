//! Independent, isolated renderer per LOD. Record timings with normal batching,
//! and a separate frame-debugger pass for the draw list (without instancing).
use std::collections::BTreeMap;
use zengine_anim::{AnimationSystem, install, instantiate_model, load_model};
use zengine_assets::AssetDatabase;
use zengine_math::{Aabb, Mat4, Vec3};
use zengine_model::profile::{Duplicate, GpuCapture, Level, Profile};
use zengine_model::{ModelDocument, ModelError, PartRole, Result, glb};
use zengine_render::{Renderer, ViewParams};
use zengine_scene::{
    Scene,
    components::{Light, register_builtin_components},
};

pub(super) fn run(doc: &ModelDocument, opts: &Profile, level: &Level, duplicates: &[Duplicate]) -> Result<GpuCapture> {
    let mut snapshot = doc.clone();
    snapshot.parts.retain(|p| p.visible && matches!(p.role, PartRole::Main | PartRole::Lowpoly));
    if snapshot.parts.is_empty() {
        return Err(ModelError::invalid("nothing to profile"));
    }
    for (p, name) in snapshot.parts.iter_mut().zip(&level.parts) {
        if p.name != *name {
            let target = doc.part_or_default(Some(name))?;
            p.mesh = doc.evaluate_part_mesh(target);
            p.modifiers.clear();
        }
    }
    // Preserve texture slot numbers for resident/duplicate tracking. The
    // renderer only uploads maps referenced by the meshes of this level.
    snapshot.designs = Default::default();
    let mut bounds = Aabb::default();
    for p in &snapshot.parts {
        let mesh = snapshot.world_mesh(p, true);
        for id in mesh.vert_ids() {
            bounds.encapsulate_point(mesh.pos(id));
        }
    }
    let span = (bounds.max - bounds.min).length();
    if span <= 0. || !span.is_finite() {
        return Err(ModelError::invalid("empty profile bounds"));
    }
    let center = (bounds.max + bounds.min) * 0.5;
    let eye = center + Vec3::new(0.35, 0.12, -2.) * span;
    let dir = tempfile::tempdir().map_err(|e| ModelError::io(e.to_string()))?;
    let path = dir.path().join("Assets/Character.glb");
    std::fs::create_dir_all(path.parent().unwrap()).map_err(|e| ModelError::io(e.to_string()))?;
    glb::export_glb_file(&snapshot, &path)?;
    register_builtin_components();
    let mut db = AssetDatabase::new();
    db.set_project_root(dir.path());
    install(&mut db);
    db.refresh();
    let guid = db
        .find_by_path("Assets/Character.glb")
        .ok_or_else(|| ModelError::io("could not load profile model"))?
        .guid
        .to_string();
    let mut scene = Scene::new();
    let sun = scene.create("Key", None);
    scene.set_euler_angles(sun, Vec3::new(43., -25., 0.));
    scene.add(sun, Light { light_type: 0, shadows: opts.shadow_views > 0, ..Default::default() });
    let view = ViewParams {
        camera_pos: eye,
        view: Mat4::look_at_lh(eye, center, Vec3::UP),
        proj: Mat4::ortho_lh(span * 1.1, span * 1.1, span * 0.01, span * 5.),
        shadows: opts.shadow_views > 0,
        shadow_cascades: opts.shadow_views.clamp(1, 4) as i32,
        shadow_distance: span * 4.,
        use_skybox: false,
        draw_debug_lines: false,
        auto_lighting: false,
        ..Default::default()
    };
    let mut renderer = Renderer::headless().map_err(ModelError::io)?;
    let mut target = renderer.create_render_target(512, 512);
    renderer.render_scene(&mut db, &mut scene, &view, &mut target);
    let mut out = GpuCapture { device: renderer.description(), ..Default::default() };
    renderer.readback_rgba(&target).ok_or_else(|| ModelError::io("no GPU profile readback"))?;
    renderer.collect_gpu_timings(true);
    let memory = |r: &Renderer| {
        let total = r.gpu_memory_mb();
        (total > 0.).then_some(total)
    };
    out.local_mb_before = memory(&renderer);
    instantiate_model(&mut db, &mut scene, &guid, None)
        .ok_or_else(|| ModelError::io("could not instantiate profile model"))?;
    let mut animation = AnimationSystem::new();
    animation.begin_play();
    let mut times = BTreeMap::<String, Vec<f64>>::new();
    for i in 0..=opts.samples {
        animation.update(&mut db, &mut scene, 1. / 60.);
        renderer.render_scene(&mut db, &mut scene, &view, &mut target);
        let sample = renderer.collect_gpu_timings(true);
        if i > 0 {
            for (name, ms) in sample {
                if ms.is_finite() && ms >= 0. {
                    times.entry(name.into()).or_default().push(ms);
                }
            }
        }
    }
    out.batched_draw_calls = renderer.stats().draw_calls;
    for (pass, mut samples) in times {
        samples.sort_by(f64::total_cmp);
        out.median_pass_ms.insert(pass, samples[samples.len() / 2]);
    }
    renderer.set_frame_capture(true, -1);
    renderer.render_scene(&mut db, &mut scene, &view, &mut target);
    renderer.readback_rgba(&target).ok_or_else(|| ModelError::io("failed to capture GPU profile"))?;
    out.local_mb_after = memory(&renderer);
    for draw in renderer.frame_events() {
        if draw.triangles <= 0 || draw.mesh.is_empty() {
            continue;
        }
        *out.passes.entry(draw.pass.clone()).or_default() += 1;
        *out.pass_triangles.entry(draw.pass.clone()).or_default() += draw.triangles as usize;
    }
    if let Some(model) = load_model(&mut db, &guid) {
        for (i, t) in model.textures.iter().enumerate() {
            if t.as_ref().is_some_and(|texture| renderer.has_gpu_texture(texture)) {
                out.uploaded_texture_slots.push(i);
            }
        }
    }
    for d in duplicates {
        let loaded = d.slots.iter().filter(|i| out.uploaded_texture_slots.contains(i)).copied().collect::<Vec<_>>();
        if loaded.len() > 1 {
            out.duplicate_uploads.push(loaded);
        }
    }
    Ok(out)
}
