use super::motion::scene;
use serde_json::json;
use zengine_assets::{ArtStyle, Material, Shading};
use zengine_math::{Color, Mat4, Vec3};
use zengine_model::{
    ModelDocument, ModelMaterial, ModelPart, primitives,
    recipe::{execute_recipe, execute_step},
};
use zengine_render::{Renderer, ViewParams};

fn render(doc: &ModelDocument, name: &str, width: u32, height: u32, span: f32, light: Vec3) -> image::RgbaImage {
    let (_dir, mut db, mut scene, _root) = scene(doc);
    let mut renderer = Renderer::headless().unwrap();
    let mut target = renderer.create_render_target(width, height);
    let eye = Vec3::new(0., 0., -50.);
    let view = ViewParams {
        camera_pos: eye,
        view: Mat4::look_at_lh(eye, Vec3::ZERO, Vec3::UP),
        proj: Mat4::ortho_lh(span * width as f32 / height as f32, span, 0.1, 100.),
        clear_color: Color::rgba(0.06, 0.08, 0.125, 1.),
        shadows: false,
        use_skybox: false,
        draw_debug_lines: false,
        scene_lighting: false,
        default_light_dir: light,
        ..Default::default()
    };
    renderer.render_scene(&mut db, &mut scene, &view, &mut target);
    let image = image::RgbaImage::from_raw(width, height, renderer.readback_rgba(&target).unwrap()).unwrap();
    if let Some(dir) = std::env::var_os("ZENGINE_MODEL_PREVIEWS") {
        image.save(std::path::Path::new(&dir).join(format!("{name}.png"))).unwrap();
    }
    image
}
fn sphere(doc: &mut ModelDocument, center: f32, style: ArtStyle, color: [f32; 4]) {
    let slot = doc.materials.len();
    let name = format!("sample{slot}");
    let m = ModelMaterial {
        name: name.clone(),
        style: Some(style),
        base_color: color,
        roughness: 0.34,
        ..Default::default()
    };
    doc.materials.push(m);
    let mut mesh = primitives::uv_sphere(0.89, 64, 40, Vec3::new(center, 0., 0.)).unwrap();
    for face in mesh.face_ids().collect::<Vec<_>>() {
        mesh.face_mut(face).unwrap().material = slot as u16;
    }
    doc.parts.push(ModelPart::new(name, mesh));
}
#[test]
fn material_roundtrip_and_runtime_response_of_all_five_styles() {
    let mut doc = ModelDocument::new("Studio");
    let kinds = [Shading::Toon, Shading::Skin, Shading::Eye, Shading::Hair, Shading::Fabric];
    for (i, &kind) in kinds.iter().enumerate() {
        let style = ArtStyle {
            kind,
            contour: if i < 2 { 2.8 } else { 0. },
            highlight: 0.72,
            bands: if i == 0 { 3 } else { 0 },
            ..Default::default()
        };
        let m = Material { style: Some(style), ..Default::default() };
        assert_eq!(Material::from_json(&m.to_json(), "asset").style, m.style);
        sphere(
            &mut doc,
            (i as f32 - 2.) * 2.,
            style,
            [
                [0.45, 0.68, 0.97, 1.],
                [0.92, 0.61, 0.45, 1.],
                [0.13, 0.57, 0.55, 1.],
                [0.49, 0.18, 0.105, 1.],
                [0.49, 0.16, 0.42, 1.],
            ][i],
        );
    }
    let img = render(&doc, "styles", 1050, 210, 2., Vec3::new(0.45, -0.75, 1.));
    for i in 0..5 {
        let center = img.get_pixel(105 + i * 210, 105);
        assert_ne!(center, img.get_pixel(0, 0));
    }
    let contour = img.get_pixel(105, 13);
    assert!(contour[2] < img.get_pixel(105, 20)[2], "ink on the lit rim: {contour:?}");
    let steps = (43..144).map(|y| img.get_pixel(105, y)[2]).collect::<std::collections::BTreeSet<_>>();
    assert!(steps.len() < 32, "{steps:?}");
}
#[test]
fn rotating_fibers_rotates_the_rendered_highlight_even_on_a_split_chart() {
    let mut doc = ModelDocument::new("Grain");
    for i in 0..2 {
        sphere(
            &mut doc,
            2. * i as f32 - 1.,
            ArtStyle { kind: Shading::Fabric, highlight: 0.85, anisotropy: 1., ..Default::default() },
            [0.13, 0.14, 0.155, 1.],
        );
        let part = doc.parts.last_mut().unwrap();
        let name = part.name.clone();
        // A discontinuity in the base texture running through the highlight.
        let step = serde_json::from_value(json!({"op":"fiber","part":name,"panels":[{"angle_deg":90*i}]})).unwrap();
        execute_step(&mut doc, 0, &step).unwrap();
        let mesh = &mut doc.parts.last_mut().unwrap().mesh;
        for id in mesh.face_ids().collect::<Vec<_>>() {
            let f = mesh.face_mut(id).unwrap();
            if f.loops[0].uv.x > 0.5 {
                for l in &mut f.loops {
                    l.uv.x = 1. - l.uv.x;
                }
            }
        }
    }
    let img = render(&doc, "weave", 400, 200, 2., Vec3::new(0., 0., 1.));
    let moment = |cx: u32| {
        let mut v = [0f32; 2];
        for y in 35..165 {
            for x in cx - 65..cx + 65 {
                let w = (img.get_pixel(x, y)[0] as f32 - 95.).max(0.);
                v[0] += w * (x as f32 - cx as f32).powi(2);
                v[1] += w * (y as f32 - 100.).powi(2);
            }
        }
        v
    };
    let a = moment(100);
    let b = moment(300);
    assert!(a[0] > a[1] * 3. && b[1] > b[0] * 3., "{a:?} {b:?}");
}
#[test]
fn flat_pattern_frame_predicts_fold_directions_before_and_after_regeneration() {
    let recipe=serde_json::from_value(json!({"materials":[{"name":"silk","style":{"kind":"fabric","flow_uv1":true},"base_color":[0.31,0.22,0.45,1],"double_sided":true}],
        "steps":[{"op":"pattern","name":"Stock","subdivisions":32,"panels":[
            {"name":"warp","position":[-0.51,0,0],"fiber_deg":0,"outline":[[-0.48,-0.48],[0.48,-0.48],[0.48,0.48],[-0.48,0.48]],"pleats":{"pitch":0.32,"amplitude":0.06}},
            {"name":"weft","position":[0.51,0,0],"fiber_deg":90,"outline":[[-0.48,-0.48],[0.48,-0.48],[0.48,0.48],[-0.48,0.48]],"pleats":{"pitch":0.32,"amplitude":0.06}}]}]})).unwrap();
    let mut doc = execute_recipe(&recipe).unwrap().0;
    for _ in 0..2 {
        let mesh = &doc.parts[0].mesh;
        for (tag, vertical) in [("warp", false), ("weft", true)] {
            for &id in &mesh.face_tags[tag] {
                let face = mesh.face(id).unwrap();
                for i in 1..face.verts.len() {
                    let delta = mesh.pos(face.verts[i]) - mesh.pos(face.verts[0]);
                    let uv = face.loops[i].uv1 - face.loops[0].uv1;
                    assert!(
                        (uv.x * if vertical { delta.x } else { delta.y }
                            - uv.y * if vertical { -delta.y } else { delta.x })
                        .abs()
                            < 1e-5
                    );
                }
            }
        }
        let edit = serde_json::from_value(
            json!({"op":"alter_pattern","part":"Stock","panel":"warp","points":{"0":[-0.48,-0.51]}}),
        )
        .unwrap();
        execute_step(&mut doc, 0, &edit).unwrap();
    }
    let img = render(&doc, "silk", 640, 320, 1.05, Vec3::new(0.12, -0.29, 1.));
    let mean =
        (50..260).map(|x| img.get_pixel(x, 160)[0].abs_diff(img.get_pixel(x + 311, 160)[0]) as usize).sum::<usize>()
            / 210;
    assert!(mean > 4, "folds should respond to the grain: {mean}");
}

#[cfg(feature = "gpu-profile")]
#[test]
fn studio_uses_actual_skinned_bounds_and_pose_controls_and_runs_cloth() {
    use zengine_model_gpu::runtime_sheet::{Options, render};
    let mut renderer = Renderer::headless().unwrap();
    let mut recipe: serde_json::Value =
        serde_json::from_str(include_str!("../../../../../docs/modeling/portrait.json")).unwrap();
    if std::env::var_os("ZENGINE_MODEL_PREVIEWS").is_none() {
        recipe["steps"][0]["resolution"] = json!(32);
        recipe["steps"][1]["paint"]["size"] = json!(256);
    }
    let doc = execute_recipe(&serde_json::from_value(recipe).unwrap()).unwrap().0;
    let (_temp, mut db, _, _) = scene(&doc);
    let guid = db.find_by_path("Assets/Hero.glb").unwrap().guid.to_string();
    let mut opts: Options =
        serde_json::from_value(json!({"views":["front","persp"],"tile_size":384,"clip":"Smile","time":0})).unwrap();
    let total = *renderer.stats();
    let base = render(&mut renderer, &mut db, &guid, &opts).unwrap();
    assert_eq!(renderer.stats(), &total);
    assert_eq!(base.dimensions(), (768, 384));
    let bg = *base.get_pixel(0, 0);
    // Allow ±1 LSB from final-pass triangular IGN output dithering on the mid-dark slate studio background.
    let is_bg = |p: &image::Rgba<u8>| (0..4).all(|c| p[c].abs_diff(bg[c]) <= 1);
    assert!(
        (0..768).all(|x| is_bg(base.get_pixel(x, 1)) && is_bg(base.get_pixel(x, 382))),
        "background margin changed beyond dithering tolerance (bg={bg:?})"
    );
    opts.sheet.time = 0.25;
    let blink = render(&mut renderer, &mut db, &guid, &opts).unwrap();
    assert_ne!(base, blink);
    let original = zengine_anim::load_gltf(&_temp.path().join("Assets/Hero.glb"), "juniper").unwrap();
    let editable = zengine_model::import::from_asset(&original, true).unwrap();
    let loaded = ModelDocument::from_json_str(&editable.to_json_string().unwrap()).unwrap();
    let (_roundtrip, mut imported_db, _, _) = scene(&loaded);
    let imported_guid = imported_db.find_by_path("Assets/Hero.glb").unwrap().guid.to_string();
    let replay = render(&mut renderer, &mut imported_db, &imported_guid, &opts).unwrap();
    let differences = blink.as_raw().iter().zip(replay.as_raw()).map(|(&a, &b)| a.abs_diff(b));
    let max = differences.clone().max().unwrap();
    let mean = differences.map(f64::from).sum::<f64>() / blink.as_raw().len() as f64;
    eprintln!("Juniper GLB roundtrip at 0.25 s: mean {mean:.6}, max {max}");
    assert!(mean < 0.05, "Juniper changed after GLB round trip: mean {mean}, max {max}");
    opts.sheet.time = 0.;
    opts.sheet.controls.insert("Happy".into(), 1.);
    let smile = render(&mut renderer, &mut db, &guid, &opts).unwrap();
    assert_ne!(smile, base);
    opts.sheet.clip = Some("unknown".into());
    assert!(render(&mut renderer, &mut db, &guid, &opts).is_err());
    let doc = super::dynamics::example();
    let (_temp, mut db, _, _) = scene(&doc);
    let guid = db.find_by_path("Assets/Hero.glb").unwrap().guid.to_string();
    let mut opts: Options =
        serde_json::from_value(json!({"views":["back"],"tile_size":384,"clip":"Walk","time":0.5})).unwrap();
    let still = render(&mut renderer, &mut db, &guid, &opts).unwrap();
    opts.simulate = true;
    let draped = render(&mut renderer, &mut db, &guid, &opts).unwrap();
    assert_ne!(still, draped);
    if let Some(dir) = std::env::var_os("ZENGINE_MODEL_PREVIEWS") {
        for (i, p) in [base, blink, smile, still, draped].into_iter().enumerate() {
            p.save(std::path::Path::new(&dir).join(format!("studio-{i}.png"))).unwrap();
        }
    }
}

#[test]
fn material_factors_and_packed_maps_match_in_the_player() {
    // Exercise the runtime GLB loader and shader, including an emissive
    // material. A double conversion of a 0.14 linear tint is very visible.
    let recipe=serde_json::from_value(json!({"materials":[
        {"name":"Warm","base_color":[0.14,0.054,0.038,1],"roughness":0.65},
        {"name":"Cool","base_color":[0.03,0.17,0.35,1],"roughness":0.45,"emissive":[0.05,0.14,0.18]}],
        "steps":[
        {"op":"patch","name":"Left","material":0,"controls":[[[-1,0.5,0],[0,0.5,0]],[[-1,-0.5,0],[0,-0.5,0]]],"resolution":[4,4]},
        {"op":"patch","name":"Right","material":1,"controls":[[[0,0.5,0],[1,0.5,0]],[[0,-0.5,0],[1,-0.5,0]]],"resolution":[4,4]}]})).unwrap();
    let mut doc = execute_recipe(&recipe).unwrap().0;
    let light = Vec3::new(0.45, -0.75, 1.);
    let before = render(&doc, "unpacked", 320, 160, 1.3, light);
    let step =
        serde_json::from_value(json!({"op":"character_atlas","name":"Packed","parts":["Left","Right"],"size":256}))
            .unwrap();
    execute_step(&mut doc, 0, &step).unwrap();
    let after = render(&doc, "packed", 320, 160, 1.3, light);
    let bg = before.get_pixel(0, 0);
    for x in [65, 110, 210, 255] {
        let a = before.get_pixel(x, 80);
        let b = after.get_pixel(x, 80);
        assert_ne!(a, bg);
        assert!(a.0.into_iter().zip(b.0).all(|(i, j)| i.abs_diff(j) <= 3), "at {x}: {a:?} -> {b:?}");
    }
}
