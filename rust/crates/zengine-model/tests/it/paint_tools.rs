use serde_json::{Value, json};
use zengine_model::{
    ModelDocument,
    paint::{Channel, map_image},
    recipe::{execute_recipe, execute_step},
};
fn make() -> ModelDocument {
    let steps =
        json!([{"op":"patch","name":"Panel","controls":[[[-1,1,0],[1,1,0]],[[-1,-1,0],[1,-1,0]]],"resolution":[4,4]}]);
    execute_recipe(&serde_json::from_value(json!({"steps":steps})).unwrap()).unwrap().0
}
fn op(doc: &mut ModelDocument, json: Value) -> zengine_model::Result<zengine_model::recipe::StepReport> {
    execute_step(doc, 0, &serde_json::from_value(json).unwrap())
}
fn paint(doc: &mut ModelDocument, layers: Value) {
    op(
        doc,
        json!({"op":"project_paint","part":"Panel","frame":{"view":"front","tile_size":128},
        "paint":{"size":128,"layers":layers}}),
    )
    .unwrap();
}
#[test]
fn gradients_named_clips_and_isolated_group_opacity() {
    let mut doc = make();
    paint(
        &mut doc,
        json!([
            {"name":"Stripe","strokes":[{"tool":"gradient","points":[[20,64,0],[108,64,0]],"color":[255,0,0],"end_color":[0,0,255],"radius":14,"hardness":1}]},
            {"clip":"Stripe","opacity":0.5,"layers":[
                {"strokes":[{"points":[[64,64,0]],"radius":50,"color":[255,255,255],"hardness":1}]},
                {"strokes":[{"points":[[64,64,0]],"radius":50,"color":[0,255,0],"hardness":1}]}
            ]}
        ]),
    );
    let img = map_image(&doc, 0, Channel::Albedo).unwrap();
    let a = img.get_pixel(28, 64);
    let b = img.get_pixel(99, 64);
    assert!(a[0] > 100 && a[2] < 30 && b[0] < 30 && b[2] > 100);
    assert_eq!(a[1], 128);
    assert_eq!(img.get_pixel(64, 27).0, [255; 3]);
    let saved = doc.to_json_string().unwrap();
    assert!(op(&mut doc,json!({"op":"paint","size":128,"layers":[{"clip":"missing","strokes":[{"points":[[0,0,0]],"radius":2,"color":[0,0,0]}]}]})).is_err());
    assert_eq!(saved, doc.to_json_string().unwrap());
}
#[test]
fn projected_copy_and_wet_stroke_read_prior_pixels_without_feedback() {
    let mut doc = make();
    paint(
        &mut doc,
        json!([{"strokes":[
            {"color":[240,0,0],"points":[[32,64,0]],"hardness":1,"radius":11},
            {"tool":"clone","source":[32,64,0],"points":[[96,64,0]],"hardness":1,"radius":11},
            {"tool":"smudge","points":[[32,64,0],[64,64,0]],"hardness":1,"pickup":1,"radius":6},
            {"tool":"mix","color":[0,0,240],"points":[[96,64,0]],"pickup":0.5,"radius":6,"hardness":1}
        ]}]),
    );
    let img = map_image(&doc, 0, Channel::Albedo).unwrap();
    assert_eq!(img.get_pixel(64, 64).0, [240, 0, 0]);
    assert_eq!(img.get_pixel(101, 64).0, [120, 0, 120]);
    for filter in ["blur", "sharpen", "invert", "desaturate"] {
        let old = map_image(&doc, 0, Channel::Albedo).unwrap();
        paint(&mut doc, json!([{"strokes":[{"tool":filter,"points":[[64,64,0]],"radius":63,"hardness":1}]}]));
        assert_ne!(map_image(&doc, 0, Channel::Albedo).unwrap(), old);
    }
}
#[test]
fn all_pbr_channels_share_one_material_and_fail_atomically() {
    let mut doc = make();
    let mut copy = doc.parts[0].clone();
    copy.name = "Other".into();
    copy.position.z = 0.25;
    doc.parts.push(copy);
    let mut edit = json!({"op":"pbr_paint","part":"Panel","size":64,"frame":{"view":"front","tile_size":128},
        "points":[[64,64,0]],"radius":42,"hardness":1,"metallic":0.8,"roughness":0.2,"albedo":[125,0,245],
        "normal":[0,0,1],"emissive":[11,99,167],"height":0.4,"occlusion":0.7});
    let report = op(&mut doc, edit.clone()).unwrap();
    assert_eq!(doc.materials.len(), 2);
    assert_eq!(report.details["material"], 1);
    assert_eq!(report.details["roughness"], report.details["metallic"]);
    assert_eq!(doc.textures.len(), 6);
    for (channel, expected) in [
        (Channel::Albedo, [125, 0, 245]),
        (Channel::Roughness, [51; 3]),
        (Channel::Metallic, [204; 3]),
        (Channel::Normal, [128, 128, 255]),
        (Channel::Height, [102; 3]),
        (Channel::Occlusion, [179; 3]),
        (Channel::Emissive, [11, 99, 167]),
    ] {
        assert_eq!(map_image(&doc, 1, channel).unwrap().get_pixel(32, 32).0, expected);
    }
    assert!(doc.materials[0].albedo_texture.is_none());
    let saved = doc.to_json_string().unwrap();
    edit["material"] = json!(1);
    edit["emissive"] = json!([255, 0, 0]);
    edit["height"] = json!(-1.);
    assert!(op(&mut doc, edit).is_err());
    assert_eq!(doc.to_json_string().unwrap(), saved);
}

#[test]
fn brush_keeps_unpainted_imported_normals_and_occlusion_at_their_visible_strength() {
    let mut doc = make();
    let mut edit = json!({"op":"pbr_paint","part":"Panel","size":64,"frame":{"view":"front","tile_size":128},
        "points":[[64,64,0]],"radius":128,"hardness":1,"normal":[0.6,0,0.8],"occlusion":0.2});
    op(&mut doc, edit.clone()).unwrap();
    doc.materials[0].normal_scale = 0.5;
    doc.materials[0].occlusion_strength = 0.25;
    let sample = |d: &ModelDocument, c, x| map_image(d, 0, c).unwrap().get_pixel(x, 32).0;
    let normal = sample(&doc, Channel::Normal, 10);
    assert!((171..=174).contains(&normal[0]));
    assert_eq!(sample(&doc, Channel::Occlusion, 10), [204; 3]);
    edit["radius"] = json!(12.);
    op(&mut doc, edit).unwrap();
    assert_eq!((doc.materials[0].normal_scale, doc.materials[0].occlusion_strength), (1., 1.));
    assert_eq!(sample(&doc, Channel::Normal, 10), normal);
    assert_eq!(sample(&doc, Channel::Occlusion, 10), [204; 3]);
    assert_eq!(sample(&doc, Channel::Normal, 32), [204, 128, 230]);
    assert_eq!(sample(&doc, Channel::Occlusion, 32), [51; 3]);
}
