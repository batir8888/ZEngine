use image::{Rgb, RgbImage};
use serde_json::{Value, json};
use zengine_math::{Quat, Vec3};
use zengine_model::{
    EmbeddedTexture, ModelDocument, ModelPart,
    bake::encode_png,
    document::TextureSlot,
    glb::export_glb_bytes,
    multires,
    paint::{Channel, map_image},
    primitives::plane,
    recipe::{execute_recipe, execute_step},
    render_sheet::{SheetMode, SheetOpts, ViewSpec, render_document_sheet},
};

fn apply(doc: &mut ModelDocument, op: Value) -> zengine_model::Result<()> {
    execute_step(doc, 0, &serde_json::from_value(op).unwrap()).map(|_| ())
}

fn panel(n: u32) -> ModelDocument {
    let mut doc = ModelDocument::new("Panel");
    doc.parts.push(ModelPart::new("Sheet", plane(2.0, 2.0, n, n, Vec3::ZERO)));
    doc
}

fn folded() -> ModelDocument {
    let mut doc = panel(20);
    let mesh = &mut doc.parts[0].mesh;
    // The top and bottom have opposite normals but the brush has no normal
    // filter. Only the travel distance around the connected fold separates them.
    for id in mesh.vert_ids().collect::<Vec<_>>() {
        let v = mesh.vert_mut(id).unwrap();
        if v.pos.z > 0.0 {
            v.pos.z = -v.pos.z;
            v.pos.y = -0.04;
        }
    }
    doc
}

#[test]
fn repeated_surface_dabs_respect_folds_and_local_scale() {
    let mut doc = folded();
    doc.parts[0].scale = Vec3::new(1.5, 1., 1.);
    let mut step = json!({"op":"paint","channel":"height","size":128,"base_value":0.0,
        "layers":[{"strokes":[{"points":[[-0.4,0,-0.5],[0.4,0,-0.5]],"distance":"surface",
            "radius":0.11,"hardness":1,"value":1,"stroke":{"mode":"repeat","step_mm":400}}]}]});
    apply(&mut doc, step.clone()).unwrap();
    let img = map_image(&doc, 0, Channel::Height).unwrap();
    for x in [38, 64, 89] {
        assert_eq!(img.get_pixel(x, 32)[0], 255);
        assert_eq!(img.get_pixel(x, 96)[0], 0);
    }
    assert_eq!(img.get_pixel(50, 32)[0], 0);
    step["layers"][0]["strokes"][0]["stroke"] = json!({"mode":"repeat","step_m":0.4});
    apply(&mut doc, step).unwrap();
    assert_eq!(img, map_image(&doc, 0, Channel::Height).unwrap());
}

#[test]
fn distance_around_a_fold_protects_geometry_and_texels() {
    for mode in ["spatial", "surface"] {
        let mut doc = folded();
        let stroke = json!({"points":[[-0.22,0,-0.5],[0.22,0,-0.5]],"distance":mode,"radius":0.21,"hardness":0.7});
        let mut ink = stroke.clone();
        ink["value"] = json!(0.9);
        apply(
            &mut doc,
            json!({"op":"paint","channel":"height","size":128,"base_value":0.0,
            "layers":[{"strokes":[ink]}]}),
        )
        .unwrap();
        let img = map_image(&doc, 0, Channel::Height).unwrap();
        assert!(img.get_pixel(64, 32)[0] > 200);
        assert_eq!(img.get_pixel(64, 96)[0] == 0, mode == "surface");
        let mut sculpt = stroke;
        sculpt["op"] = json!("sculpt");
        sculpt["brush"] = json!("relief");
        sculpt["height"] = json!(0.06);
        apply(&mut doc, sculpt).unwrap();
        let m = &doc.parts[0].mesh;
        let y = |k| m.pos(zengine_model::VertId(k)).y;
        assert!((y(21 * 5 + 10) - 0.06).abs() < 1e-5);
        assert_eq!((y(21 * 15 + 10) + 0.04).abs() < 1e-5, mode == "surface");
    }
}

#[test]
fn tiny_surface_dab_crosses_a_shared_edge_without_reaching_a_disconnected_sheet() {
    let mut doc = panel(2);
    let second = plane(2.0, 2.0, 2, 2, Vec3::new(0.0, -0.01, 0.0));
    doc.parts[0].mesh.append(&second, 1);
    apply(
        &mut doc,
        json!({"op":"paint","size":128,"base":[0,0,0],"layers":[{"strokes":[
            {"points":[[-0.01,0,-0.5]],"radius":0.08,"hardness":1,"color":[255,0,0],"distance":"surface"}
        ]}]}),
    )
    .unwrap();
    let img = map_image(&doc, 0, Channel::Albedo).unwrap();
    for x in [61, 65] {
        assert_eq!(img.get_pixel(x, 32).0, [255, 0, 0]);
    }
    apply(
        &mut doc,
        json!({"op":"sculpt","brush":"relief","points":[[0,0,0]],"radius":0.1,
        "height":0.1,"distance":"surface"}),
    )
    .unwrap();
    let mesh = &doc.parts[0].mesh;
    assert!((mesh.pos(zengine_model::VertId(4)).y - 0.1).abs() < 1e-6);
    assert!((mesh.pos(zengine_model::VertId(13)).y + 0.01).abs() < 1e-6);
}

#[test]
fn material_channels_keep_other_maps_and_packed_bytes() {
    let mut doc = panel(3);
    let source = RgbImage::from_fn(64, 64, |x, y| Rgb([x as u8, 200, y as u8]));
    doc.textures.push(EmbeddedTexture {
        name: "Packed".into(),
        mime: "image/png".into(),
        png_bytes: encode_png(&source).unwrap(),
    });
    doc.materials[0].metallic_roughness_texture = Some(TextureSlot::Embedded(0));
    doc.materials[0].occlusion_texture = Some(TextureSlot::Embedded(0));
    doc.materials[0].metallic = 0.76;
    for (channel, input) in [
        ("roughness", json!({"value":0.2})),
        ("normal", json!({"normal":[3,0,4]})),
        ("height", json!({"value":1})),
        ("albedo", json!({"color":[50,100,150]})),
    ] {
        let mut stroke = input;
        stroke["points"] = json!([[0, 0, 0]]);
        stroke["radius"] = json!(0.64);
        stroke["hardness"] = json!(0.3);
        apply(&mut doc, json!({"op":"paint","size":64,"channel":channel,"layers":[{"strokes":[stroke]}]})).unwrap();
    }
    assert_eq!(doc.textures.len(), 5);
    assert_eq!(doc.materials[0].metallic, 0.76);
    assert_eq!(doc.materials[0].roughness, 1.0);
    std::assert_matches!(doc.materials[0].occlusion_texture, Some(TextureSlot::Embedded(0)));
    let packed = image::load_from_memory(&doc.textures[1].png_bytes).unwrap().to_rgb8();
    for (pixel, before) in packed.pixels().zip(source.pixels()) {
        assert_eq!((pixel[0], pixel[2]), (before[0], before[2]));
    }
    let rough = map_image(&doc, 0, Channel::Roughness).unwrap();
    assert_eq!(rough.get_pixel(32, 32).0, [51; 3]);
    assert_eq!(rough.get_pixel(0, 0).0, [100; 3]);
    let normal = map_image(&doc, 0, Channel::Normal).unwrap();
    for p in normal.pixels() {
        let [x, y, z] = p.0.map(|a| a as f32 / 127.5 - 1.0);
        assert!((Vec3::new(x, y, z).length() - 1.0).abs() < 0.008);
    }
    assert_eq!(normal.get_pixel(32, 32)[0], 204);
    assert_eq!(map_image(&doc, 0, Channel::Albedo).unwrap().get_pixel(32, 32).0, [50, 100, 150]);
    let doc = ModelDocument::from_json_str(&doc.to_json_string().unwrap()).unwrap();
    let glb = export_glb_bytes(&doc).unwrap();
    let len = u32::from_le_bytes(glb[12..16].try_into().unwrap()) as usize;
    let data: Value = serde_json::from_slice(&glb[20..20 + len]).unwrap();
    let mat = &data["materials"][0];
    assert_eq!(mat["normalTexture"]["index"], 2);
    assert_eq!(mat["pbrMetallicRoughness"]["metallicRoughnessTexture"]["index"], 1);
    assert_eq!(mat["extras"]["zengineHeightTexture"]["index"], 3);
    assert_eq!(mat["pbrMetallicRoughness"]["baseColorTexture"]["index"], 4);
}

#[test]
fn multires_preserves_detail_after_rotation_and_serialization() {
    let mut doc = panel(4);
    let high = json!({"op":"multires","levels":2,"level":2,"sculpt":{"brush":"relief","height":0.052,
        "radius":0.18,"points":[[0,0,0]],"distance":"surface"}});
    apply(&mut doc, high).unwrap();
    let base = &doc.parts[0].mesh;
    assert!(base.vert_ids().all(|id| base.pos(id).y == 0.0));
    let before = doc.evaluate_part_mesh(&doc.parts[0]);
    assert!((before.bounds().max.y - 0.052).abs() < 1e-5);
    apply(&mut doc, json!({"op":"rotate","axis":[1,0,0],"pivot":[0,0,0],"angle_deg":75,"verts":{}})).unwrap();
    let mut doc = ModelDocument::from_json_str(&doc.to_json_string().unwrap()).unwrap();
    let after = doc.evaluate_part_mesh(&doc.parts[0]);
    let q = Quat::angle_axis(75.0, Vec3::RIGHT);
    for id in before.vert_ids() {
        assert!((q.rotate(before.pos(id)) - after.pos(id)).length() < 1e-5);
    }
    let detail = multires::stack(&doc.parts[0]).unwrap().layers[1].clone();
    apply(
        &mut doc,
        json!({"op":"multires","level":1,"sculpt":{"brush":"grab","radius":0.8,
        "center":[0,0,0],"offset":[0.05,0.12,0]}}),
    )
    .unwrap();
    assert_eq!(multires::stack(&doc.parts[0]).unwrap().layers[1], detail);
    apply(&mut doc, json!({"op":"multires","level":1,"clear_level":true})).unwrap();
    let restored = doc.evaluate_part_mesh(&doc.parts[0]);
    assert!(restored.vert_ids().all(|id| (restored.pos(id) - after.pos(id)).length() < 1e-6));
    let dir = tempfile::tempdir().unwrap();
    for level in 0..=2 {
        let opts = SheetOpts {
            level: Some(level),
            tile_size: 128,
            views: vec![ViewSpec::Named("front".into())],
            ..Default::default()
        };
        let r = render_document_sheet(&doc, &opts, &dir.path().join("view.png")).unwrap();
        assert_eq!(r.quads, 16 * 4usize.pow(level as u32));
    }
    let snapshot = doc.to_json_string().unwrap();
    for bad in [
        json!({"op":"multires","levels":1}),
        json!({"op":"multires","level":5}),
        json!({"op":"multires","levels":25}),
        json!({"op":"subdivide","faces":{}}),
        json!({"op":"multires","level":2,"sculpt":{"brush":"relief","height":1,"points":[],"radius":1}}),
    ] {
        assert!(apply(&mut doc, bad).is_err());
        assert_eq!(doc.to_json_string().unwrap(), snapshot);
    }
    apply(&mut doc, json!({"op":"apply_modifiers"})).unwrap();
    assert!(doc.parts[0].modifiers.is_empty());
    assert_eq!(doc.parts[0].mesh.face_count(), 256);
}

#[test]
fn height_can_displace_a_detail_layer_and_maps_render() {
    let mut doc = panel(4);
    apply(&mut doc, json!({"op":"multires","levels":2})).unwrap();
    apply(
        &mut doc,
        json!({"op":"paint","channel":"height","size":128,"layers":[{"strokes":[
        {"value":1,"points":[[0,0,0]],"radius":0.5,"hardness":0.3}]}]}),
    )
    .unwrap();
    apply(&mut doc, json!({"op":"displace","strength":0.2})).unwrap();
    let p = &doc.parts[0];
    let stack = multires::stack(p).unwrap();
    assert!(stack.layers[0].is_empty());
    assert!(!stack.layers[1].is_empty());
    assert_eq!(p.mesh.bounds().max.y, 0.0);
    let surface = doc.evaluate_part_mesh(p);
    assert!((surface.bounds().max.y - 0.1).abs() < 0.001);
    assert_eq!(surface.bounds().min.y, 0.0);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("sheet.png");
    for mode in [SheetMode::Height, SheetMode::NormalMap, SheetMode::Roughness] {
        let opts = SheetOpts {
            mode,
            wireframe: false,
            tile_size: 192,
            views: vec![ViewSpec::Named("top".into())],
            ..Default::default()
        };
        render_document_sheet(&doc, &opts, &path).unwrap();
        let pix = image::open(&path).unwrap().to_rgb8().get_pixel(96, 96).0;
        assert_eq!(
            pix,
            match mode {
                SheetMode::Height => [255; 3],
                SheetMode::NormalMap => [128, 128, 255],
                _ => [128; 3],
            }
        );
    }
    let bytes = doc.to_json_string().unwrap();
    for bad in [json!({"channel":"height","value":-0.2}), json!({"channel":"normal","normal":[0,0,0]})] {
        let mut stroke = bad.clone();
        stroke["points"] = json!([[0, 0, 0]]);
        stroke["radius"] = json!(0.2);
        assert!(
            apply(&mut doc, json!({"op":"paint","size":128,"channel":bad["channel"],"layers":[{"strokes":[stroke]}]}))
                .is_err()
        );
    }
    assert_eq!(bytes, doc.to_json_string().unwrap());
}

#[test]
fn demo_rebuild_preserves_all_detail() {
    let recipe = serde_json::from_str(include_str!("../../../../../docs/modeling/medallion.json")).unwrap();
    let (doc, _) = execute_recipe(&recipe).unwrap();
    let restored = ModelDocument::from_json_str(&doc.to_json_string().unwrap()).unwrap();
    let a = doc.evaluate_part_mesh(&doc.parts[0]);
    let b = restored.evaluate_part_mesh(&restored.parts[0]);
    assert!(a.vert_ids().all(|id| (a.pos(id) - b.pos(id)).length() < 1e-5));
    assert!(a.face_count() > doc.parts[0].mesh.face_count());
    assert!(restored.textures.len() >= 3);
}
