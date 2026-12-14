use serde_json::{Value, json};
use zengine_model::{
    ModelDocument,
    glb::export_glb_bytes,
    paint::{Channel, map_image},
    recipe::{execute_recipe, execute_step},
};
fn panel(name: &str, index: u16, z: f32) -> Value {
    json!({"op":"patch","name":name,"material":index,"controls":[[[-1,1,z],[1,1,z]],[[-1,-1,z],[1,-1,z]]],"resolution":[4,4]})
}
fn make(steps: Value) -> ModelDocument {
    let r = serde_json::from_value(json!({"materials":[{"name":"Face","base_color":[1,1,1,1]},
        {"name":"Inner","base_color":[0.5,1,1,1],"roughness":0.3,"metallic":0.8,"emissive":[0.5,0,0]},
        {"name":"Outer","base_color":[0,0,1,1],"roughness":0.9,"metallic":0.2,"emissive":[0,1,0]}],
        "steps":steps}))
    .unwrap();
    execute_recipe(&r).unwrap().0
}
fn op(doc: &mut ModelDocument, v: Value) -> zengine_model::Result<zengine_model::recipe::StepReport> {
    execute_step(doc, 0, &serde_json::from_value(v).unwrap())
}
fn gltf(doc: &ModelDocument) -> Value {
    let glb = export_glb_bytes(doc).unwrap();
    let len = u32::from_le_bytes(glb[12..16].try_into().unwrap()) as usize;
    serde_json::from_slice(&glb[20..20 + len]).unwrap()
}
#[test]
fn separate_shells_transfer_linear_pbr_and_srgb_without_picking_neighbour() {
    let mut doc = make(json!([panel("Low",0,0.),panel("Inner",1,-0.01),panel("Outer",2,-0.02),panel("Shell",0,-0.05),
        {"op":"pbr_paint","part":"Inner","material":1,"size":64,"points":[[0,0,-0.01]],"radius":3,"hardness":1,
         "albedo":[128,40,0],"normal":[0.6,0,0.8]}]));
    let m = &mut doc.parts[0].mesh;
    for id in m.face_ids().collect::<Vec<_>>() {
        m.tag_faces(if m.face_center(id).x < 0. { "left" } else { "right" }, &[id]);
    }
    let mut bake = json!({"op":"bake_material","part":"Low","material":0,"options":{"width":64,"height":64,"padding_px":0},
        "cages":[{"source":"Inner","target_faces":"left","shell":"Shell","distance":0.06},
                  {"source":"Outer","target_faces":"right","offset":0.03,"distance":0.05}]});
    doc.materials[0].normal_scale = 0.25;
    let rep = op(&mut doc, bake.clone()).unwrap();
    assert_eq!(rep.details["texels"], 4096);
    assert_eq!(rep.details["missed"], 0);
    let slot = rep.details["material"] as u16;
    assert_eq!(doc.materials[slot as usize].normal_scale, 1.);
    assert_eq!(doc.materials[0].normal_scale, 0.25);
    for (channel, left, right) in [
        (Channel::Albedo, [92, 40, 0], [0, 0, 255]),
        (Channel::Roughness, [77; 3], [230; 3]),
        (Channel::Metallic, [204; 3], [51; 3]),
        (Channel::Normal, [204, 128, 230], [128, 128, 255]),
        (Channel::Emissive, [188, 0, 0], [0, 255, 0]),
    ] {
        let img = map_image(&doc, slot, channel).unwrap();
        for (x, rgb) in [(16, left), (48, right)] {
            let p = img.get_pixel(x, 32).0;
            assert!(p.into_iter().zip(rgb).all(|(a, b)| a.abs_diff(b) <= 1), "{channel:?} expected {rgb:?} got {p:?}");
        }
    }
    let file = gltf(&doc);
    assert!(file["materials"][slot as usize]["emissiveTexture"]["index"].is_number());
    bake["material"] = json!(slot);
    bake["cages"][0]["distance"] = json!(0.001);
    let before = doc.to_json_string().unwrap();
    assert!(op(&mut doc, bake).is_err());
    assert_eq!(doc.to_json_string().unwrap(), before);
}
#[test]
fn common_atlas_keeps_face_morph_skin_density_and_mip_gutters() {
    let mut doc = make(json!([panel("Face",0,-1.),panel("Body",1,0.),panel("Suit",2,1.),
        {"op":"bone_chain","names":["Hips","Head"],"points":[[0,-1,0],[0,0,0],[0,1,0]],"bind":"Body"},
        {"op":"transfer_skin","part":"Face","source":"Body"},{"op":"transfer_skin","part":"Suit","source":"Body"},
        {"op":"screen_edit","part":"Face","frame":{"view":"front","tile_size":128},"stroke":{"points":[[64,64,0]],"radius":30},"depth":0.1,"morph":"Blink"}
    ]));
    let before = doc.to_json_string().unwrap();
    let mut args = json!({"op":"character_atlas","name":"Character","parts":["Face","Body","Suit"],"keep":[0],
        "size":256,"mip_levels":4,"texels_per_meter":1000});
    assert!(op(&mut doc, args.clone()).is_err());
    assert_eq!(before, doc.to_json_string().unwrap());
    args["texels_per_meter"] = json!(48);
    let report = op(&mut doc, args).unwrap().details;
    assert_eq!(report["vertices_before"], report["vertices_after"]);
    assert_eq!((report["primitives_before"], report["primitives_after"]), (3, 2));
    assert_eq!(report["padding_px"], 8);
    let m = &doc.part("Character").unwrap().mesh;
    assert_eq!(m.morphs[0].name, "Blink");
    assert!(m.vert_ids().all(|i| !m.vert(i).unwrap().weights.is_empty()));
    let mat = m.face(*m.face_tags["Body"].first().unwrap()).unwrap().material;
    let img = map_image(&doc, mat, Channel::Metallic).unwrap();
    for (name, expected) in [("Body", 204), ("Suit", 51)] {
        let points =
            m.face_tags[name].iter().flat_map(|&f| m.face(f).unwrap().loops.iter().map(|l| l.uv)).collect::<Vec<_>>();
        let x = points.iter().map(|p| p.x).fold(1., f32::min) * 256.;
        let xmax = points.iter().map(|p| p.x).fold(0., f32::max) * 256.;
        let y = points.iter().map(|p| p.y).fold(1., f32::min) * 256.;
        assert!((xmax - x - 96.).abs() < 1e-4);
        assert_eq!(img.get_pixel(x as u32 - 7, y as u32 - 7)[0], expected);
        assert_eq!(img.get_pixel(xmax as u32 + 7, y as u32)[0], expected);
    }
    let file = gltf(&ModelDocument::from_json_str(&doc.to_json_string().unwrap()).unwrap());
    assert_eq!(file["meshes"].as_array().unwrap().len(), 1);
    assert_eq!(file["materials"].as_array().unwrap().len(), 2);
    assert_eq!(file["meshes"][0]["primitives"].as_array().unwrap().len(), 2);
    assert_eq!(file["skins"][0]["joints"].as_array().unwrap().len(), 2);
}

#[test]
fn tiny_faces_keep_barycentric_weights_for_projection_and_proximity() {
    use zengine_math::Vec3;
    use zengine_model::bmesh_bvh::{barycentric, closest_point_on_tri};
    for size in [1., 0.01, 0.00025] {
        let a = Vec3::ZERO;
        let b = Vec3::RIGHT * size;
        let c = Vec3::UP * size;
        let point = b * 0.25 + c * 0.5;
        let (hit, near) = closest_point_on_tri(point + Vec3::FORWARD * 0.02, a, b, c);
        assert!((hit - point).length() < size * 1e-5);
        for weights in [near, barycentric(point, a, b, c)] {
            for (w, expected) in weights.into_iter().zip([0.25, 0.25, 0.5]) {
                assert!((w - expected).abs() < 1e-5, "{weights:?}");
            }
        }
        // Posed triangles can momentarily collapse to an edge.
        for points in [[a, a, c], [a, c, a], [a, c, c]] {
            let (q, w) = closest_point_on_tri(point, points[0], points[1], points[2]);
            assert!((q - c * 0.5).length() < size * 1e-5);
            assert!(w.iter().all(|v| v.is_finite()));
        }
    }
}

#[test]
fn subpixel_tips_get_isolated_texel_centers_without_rescaling_the_chart() {
    let mut doc = make(json!([panel("Coat", 1, 0.), panel("Tip", 2, 1.)]));
    doc.part_mut("Tip").unwrap().scale = zengine_math::Vec3::ONE * 0.0005;
    let report = op(
        &mut doc,
        json!({"op":"character_atlas","name":"Packed","parts":["Coat","Tip"],"size":256,
        "mip_levels":4,"texels_per_meter":48}),
    )
    .unwrap()
    .details;
    assert_eq!(report["subpixel_charts"], 1);
    let mesh = &doc.part("Packed").unwrap().mesh;
    let faces = &mesh.face_tags["Tip"];
    let slot = mesh.face(*faces.first().unwrap()).unwrap().material;
    let pixels = map_image(&doc, slot, Channel::Albedo).unwrap();
    let mut lo = f32::MAX;
    let mut hi = f32::MIN;
    for &id in faces {
        for p in &mesh.face(id).unwrap().loops {
            let uv = p.uv * 256.;
            lo = lo.min(uv.x);
            hi = hi.max(uv.x);
            assert!((uv.x.fract() - 0.5).abs() < 0.025 && (uv.y.fract() - 0.5).abs() < 0.025);
            for dx in [-8, 0, 8] {
                for dy in [-8, 0, 8] {
                    assert_eq!(pixels.get_pixel((uv.x as i32 + dx) as u32, (uv.y as i32 + dy) as u32).0, [0, 0, 255]);
                }
            }
        }
    }
    assert!((hi - lo - 0.048).abs() < 0.0001);
}
