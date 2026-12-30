use super::motion::{rig, scene};
use serde_json::{Value, json};
use zengine_anim::{AnimationSystem, resolve_animation_path};
use zengine_math::{Mat4, Vec3};
use zengine_model::{
    EmbeddedTexture, bake::encode_png, check::check_assembly, document::TextureSlot, glb::export_glb_bytes,
    lod::Family, recipe::execute_step,
};
use zengine_scene::components::{Animator, LodGroup, SkinnedMeshRenderer};

pub(super) fn options() -> Family {
    serde_json::from_value(json!({"part":"Sleeve","ratios":[0.65,0.35],"heights":[0.55,0.25,0],
   "poses":{"Blink":{"morph_weights":{"Elbow":1}},"Smile":{"controls":{"Happy":1}},"Bend":{"pose":{"Lower":[0,0,85]}}},
   "samples":{"Walk":[0.25,0.5]}}))
    .unwrap()
}

#[test]
fn pose_error_morph_and_topology_survive_lod_generation() {
    let mut doc = rig();
    let mut family = options();
    let base = doc.to_json_string().unwrap();
    family.max_error = Some(0.);
    assert!(family.generate(&mut doc).is_err());
    assert_eq!(doc.to_json_string().unwrap(), base);
    family.max_error = None;
    let levels = family.generate(&mut doc).unwrap();
    assert!(levels[0].triangles > levels[1].triangles);
    for level in levels {
        let p = doc.part(&level.part).unwrap();
        assert_eq!(p.mesh.describe().non_manifold_edges, 0);
        assert!(p.mesh.morphs.iter().all(|m| !m.deltas.is_empty()));
        for name in ["Rest", "Blink", "Smile", "Bend", "Walk@0.25", "Walk@0.5"] {
            let d = &level.poses[name];
            assert!(d.samples > 100 && d.maximum.is_finite() && d.maximum < 0.25, "{name}: {d:?}");
        }
        assert!(
            p.mesh
                .vert_ids()
                .all(|i| (p.mesh.vert(i).unwrap().weights.iter().map(|w| w.1).sum::<f32>() - 1.).abs() < 1e-5)
        );
    }
    let opts = serde_json::from_value(json!({"closed":false,"check_contacts":false,
       "deviation":{"source":"Sleeve","target":"Sleeve_LOD2","poses":family.poses,"max_error":0.0}}))
    .unwrap();
    let r = check_assembly(&doc, &opts);
    assert!(r.issues.iter().any(|issue| issue.code == "lod_error"));
    assert!(r.deviation.unwrap()["Bend"].maximum > 0.);
}

#[test]
fn glb_shares_clocks_skeleton_textures_and_tangent_frames() {
    let mut doc = rig();
    execute_step(&mut doc,0,&serde_json::from_value(json!({"op":"pbr_paint","part":"Sleeve","size":64,"points":[[0,0,-0.2]],"radius":0.25,"albedo":[251,123,54]})).unwrap()).unwrap();
    options().generate(&mut doc).unwrap();
    let glb = export_glb_bytes(&doc).unwrap();
    let n = u32::from_le_bytes(glb[12..16].try_into().unwrap()) as usize;
    let data: Value = serde_json::from_slice(&glb[20..20 + n]).unwrap();
    assert_eq!(data["images"].as_array().unwrap().len(), 1);
    assert_eq!(data["meshes"].as_array().unwrap().len(), 3);
    assert_eq!(data["skins"].as_array().unwrap().len(), 1);
    for mesh in data["meshes"].as_array().unwrap() {
        let a = &mesh["primitives"][0]["attributes"];
        let tangent = &data["accessors"][a["TANGENT"].as_u64().unwrap() as usize];
        assert_eq!(tangent["type"], "VEC4");
        assert_eq!(tangent["count"], data["accessors"][a["POSITION"].as_u64().unwrap() as usize]["count"]);
        assert_eq!(mesh["extras"]["targetNames"], json!(["Elbow", "Smile"]));
    }
    let anim = &data["animations"][0];
    assert_eq!(anim["channels"].as_array().unwrap().iter().filter(|c| c["target"]["path"] == "weights").count(), 3);
    assert!(anim["samplers"].as_array().unwrap().iter().all(|s| s["input"] == anim["samplers"][0]["input"]));
}

#[test]
fn runtime_switches_rendered_level_during_walk_with_one_animator() {
    use zengine_render::{Renderer, ViewParams};
    let mut doc = rig();
    options().generate(&mut doc).unwrap();
    let (_dir, mut db, mut scene, root) = scene(&doc);
    let mut animation = AnimationSystem::new();
    animation.begin_play();
    let animator = scene.find_component::<Animator>(root).unwrap();
    let group = scene.get_component_mut::<LodGroup>(root).unwrap();
    assert_eq!(group.lods.as_array().unwrap().len(), 3);
    group.cross_fade = false;
    group.size = 2.;
    let mut renderer = Renderer::headless().unwrap();
    let mut target = renderer.create_render_target(224, 224);
    let mut draws = Vec::new();
    for (i, size) in [3., 5., 12.].into_iter().enumerate() {
        animation.update(&mut db, &mut scene, 0.1);
        let eye = Vec3::new(0., 0., -5.);
        let view = ViewParams {
            camera_pos: eye,
            view: Mat4::look_at_lh(eye, Vec3::ZERO, Vec3::UP),
            proj: Mat4::ortho_lh(size, size, 0.1, 20.),
            shadows: false,
            use_skybox: false,
            draw_debug_lines: false,
            ..Default::default()
        };
        renderer.render_scene(&mut db, &mut scene, &view, &mut target);
        assert_eq!(scene.get_component::<LodGroup>(root).unwrap().last_level, i as i32);
        assert_eq!(renderer.stats().draw_calls, 1);
        draws.push(renderer.stats().triangles);
        let time = animation.current_state(animator, 0).unwrap().1;
        assert!((time - (i + 1) as f32 * 0.1).abs() < 0.001);
        let weights = ["Sleeve", "Sleeve_LOD1", "Sleeve_LOD2"].map(|name| {
            let go = resolve_animation_path(&scene, root, name).unwrap();
            let skin = scene.get_component::<SkinnedMeshRenderer>(go).unwrap();
            assert_eq!(skin.bone_objects(&scene).len(), 2);
            skin.blend_shape_weights.clone()
        });
        assert_eq!(weights[0], weights[1]);
        assert_eq!(weights[0], weights[2]);
        assert!(weights[0][1] > 0.);
        if let Some(dir) = std::env::var_os("ZENGINE_MODEL_PREVIEWS") {
            let rgba = renderer.readback_rgba(&target).unwrap();
            image::RgbaImage::from_raw(224, 224, rgba)
                .unwrap()
                .save(std::path::Path::new(&dir).join(format!("lod{i}.png")))
                .unwrap();
        }
    }
    assert!(draws[0] > draws[1] && draws[1] > draws[2], "{draws:?}");
}

#[test]
fn profile_measures_emitted_vertices_per_pass_and_duplicate_storage() {
    let mut doc = rig();
    options().generate(&mut doc).unwrap();
    let rgba = image::RgbImage::from_pixel(16, 16, image::Rgb([128, 192, 255]));
    let t = EmbeddedTexture { name: "A".into(), mime: "image/png".into(), png_bytes: encode_png(&rgba).unwrap() };
    doc.textures = vec![t.clone(), t];
    doc.materials[0].albedo_texture = Some(TextureSlot::Embedded(0));
    doc.materials[0].emissive_texture = Some(TextureSlot::Embedded(1));
    let opts = serde_json::from_value(
        json!({"check_contacts":false,"profile":{"samples":3,"shadow_views":4,"motion_vectors":true}}),
    )
    .unwrap();
    let r = check_assembly(&doc, &opts).profile.unwrap();
    assert_eq!(r.levels.len(), 3);
    assert_eq!(r.duplicate_textures[0].slots, [0, 1]);
    assert_eq!(r.shared_texture_bytes, 2 * 4 * (256 + 64 + 16 + 4 + 1));
    for level in r.levels {
        let m = &doc.part(&level.parts[0]).unwrap().mesh;
        let split = m.to_render_meshes("render", 60., &doc.skeleton.bind_poses());
        assert_eq!(level.vertices, split[0].1.vertices.len());
        assert_eq!(level.skinned_vertices, level.vertices);
        assert_eq!(level.indices, split[0].1.indices.len());
        assert_eq!(level.draws["shadow"], 4);
        assert!(level.cpu_skin_ns > 0 && level.morph_bytes > 0 && level.resident_bytes > level.geometry_bytes);
    }
}

#[cfg(feature = "gpu-profile")]
#[test]
fn frame_debugger_profiles_each_level_with_measured_passes() {
    zengine_model_gpu::install();
    let mut doc = rig();
    options().generate(&mut doc).unwrap();
    let img = image::RgbImage::from_pixel(32, 32, image::Rgb([120, 140, 160]));
    let t = EmbeddedTexture { name: "Shared".into(), mime: "image/png".into(), png_bytes: encode_png(&img).unwrap() };
    doc.textures = vec![t.clone(), t];
    doc.materials[0].albedo_texture = Some(TextureSlot::Embedded(0));
    doc.materials[0].emissive = [0.1; 3];
    doc.materials[0].emissive_texture = Some(TextureSlot::Embedded(1));
    let opts: zengine_model::profile::Profile = serde_json::from_value(json!({"gpu":true,"samples":3})).unwrap();
    let report = opts.measure(&doc).unwrap();
    let mut triangles = Vec::new();
    for level in &report.levels {
        let c = level.capture.as_ref().unwrap();
        assert_eq!(c.passes.get("Opaque"), Some(&1), "{c:?}");
        assert_eq!(c.passes.get("Shadows"), Some(&1), "{c:?}");
        assert_eq!(c.duplicate_uploads, vec![vec![0, 1]], "{c:?}");
        triangles.push(c.pass_triangles["Opaque"]);
        assert_eq!(level.indices / 3, c.pass_triangles["Opaque"]);
    }
    assert!(triangles.array_windows().all(|&[a, b]| a > b));
    if let Some(dir) = std::env::var_os("ZENGINE_MODEL_PREVIEWS") {
        std::fs::write(std::path::Path::new(&dir).join("profile.json"), serde_json::to_string_pretty(&report).unwrap())
            .unwrap();
    }
}

#[test]
fn portrait_retains_eyelids_lips_visemes_and_facial_lod_pose_errors() {
    let mut r: Value = serde_json::from_str(include_str!("../../../../../docs/modeling/portrait.json")).unwrap();
    // Keep the full set of operations and lower raster resolution for CI.
    r["steps"][0]["resolution"] = json!(32);
    r["steps"][1]["paint"]["size"] = json!(256);
    let (doc, reports) = zengine_model::recipe::execute_recipe(&serde_json::from_value(r).unwrap()).unwrap();
    let metrics = &reports.last().unwrap().details;
    let levels = ["Face", "Face_LOD1", "Face_LOD2"];
    for n in levels {
        let m = &doc.part(n).unwrap().mesh;
        assert!(m.morphs.iter().map(|m| &m.name).any(|s| s == "Blink"));
        assert!(m.morphs.iter().map(|m| &m.name).any(|s| s == "Smile"));
        assert_eq!(m.describe().non_manifold_edges, 0);
        assert_eq!(m.describe().boundary_edges, 0);
    }
    for n in &levels[1..] {
        for pose in ["Blink", "Smile", "Speak"] {
            let max = metrics[&format!("{n}_{pose}_max_um")];
            let mean = metrics[&format!("{n}_{pose}_mean_um")];
            assert!(mean > 0 && mean < max && max < 11000, "{n} {pose} {mean} {max}");
        }
    }
    assert!(metrics["Face_LOD2_triangles"] < metrics["Face_LOD1_triangles"]);
    let glb = export_glb_bytes(&doc).unwrap();
    let model = zengine_anim::load_gltf_bytes(&glb, "Portrait", std::path::Path::new("."), "avatar").unwrap();
    assert_eq!(model.lod_groups.len(), 1);
    assert_eq!(model.clips.get(0).unwrap().name, "Smile");
    assert_eq!(model.character.as_ref().unwrap().rig.visemes["AH"]["JawOpen"], 0.54);
}
