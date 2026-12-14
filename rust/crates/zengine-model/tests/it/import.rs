use super::{dynamics::example, families::options, motion::rig};
use serde_json::json;
use std::path::Path;
use zengine_anim::load_gltf_bytes;
use zengine_model::{
    ModelDocument,
    document::AlphaMode,
    glb::export_glb_bytes,
    import::from_asset,
    paint::{Channel, map_image},
    recipe::{execute_recipe, execute_step},
};

fn roundtrip(doc: &ModelDocument) -> ModelDocument {
    let bytes = export_glb_bytes(doc).unwrap();
    let asset = load_gltf_bytes(&bytes, "Hero.glb", Path::new("."), "import").unwrap();
    let editable = from_asset(&asset, true).unwrap();
    let editable = ModelDocument::from_json_str(&editable.to_json_string().unwrap()).unwrap();
    let bytes = export_glb_bytes(&editable).unwrap();
    load_gltf_bytes(&bytes, "Output.glb", Path::new("."), "verify").unwrap();
    editable
}
#[test]
fn editable_glb_keeps_skin_lods_clips_drivers_and_all_channel_maps() {
    let mut doc = rig();
    let paint=serde_json::from_value(json!({"op":"pbr_paint","part":"Sleeve","size":64,"points":[[0,0,-0.2]],"radius":0.4,
        "albedo":[205,144,36],"normal":[0.12,0.5,1],"roughness":0.77,"metallic":0.43,"emissive":[200,113,80],"occlusion":0.84,"height":0.3})).unwrap();
    execute_step(&mut doc, 0, &paint).unwrap();
    doc.materials[0].alpha_mode = AlphaMode::Mask;
    doc.materials[0].alpha_cutoff = 0.28;
    options().generate(&mut doc).unwrap();
    let loaded = roundtrip(&doc);
    assert_eq!(doc.designs.lod_heights, loaded.designs.lod_heights);
    assert_eq!(doc.skeleton.bones.len(), loaded.skeleton.bones.len());
    assert_eq!(doc.motion.rig.corrections.len(), loaded.motion.rig.corrections.len());
    let pose = loaded.motion.clips["Walk"].sample(0.5).unwrap();
    assert!((pose.pose["Lower"][2] - 60.).abs() < 1e-3);
    assert!((pose.morph_weights["Smile"] - 0.1).abs() < 1e-5);
    assert_eq!(loaded.materials[0].alpha_mode, AlphaMode::Mask);
    for channel in [
        Channel::Albedo,
        Channel::Normal,
        Channel::Roughness,
        Channel::Metallic,
        Channel::Height,
        Channel::Emissive,
        Channel::Occlusion,
    ] {
        assert_eq!(map_image(&doc, 0, channel).unwrap().as_raw(), map_image(&loaded, 0, channel).unwrap().as_raw());
    }
    let mut repainted = loaded;
    let before = repainted.textures.len();
    execute_step(&mut repainted, 0, &paint).unwrap();
    assert!(repainted.textures.len() >= before);
}
#[test]
fn player_attachments_and_style_survive_reimport() {
    let doc = example();
    let loaded = roundtrip(&doc);
    assert_eq!(loaded.designs.dynamics.layers.len(), 5);
    assert!(loaded.designs.dynamics.layers.iter().all(|l| !l.points.is_empty()));
    assert_eq!(loaded.materials[3].style, doc.materials[3].style);
    let at = loaded.motion.clips["Walk"].sample(0.25).unwrap();
    assert!((at.translations["Hips"][1] - 0.023).abs() < 1e-5);
    assert!((at.pose["Left"][0] - 15.).abs() < 1e-4);
}

#[test]
fn skinned_node_offset_and_scale_bake_once_into_the_shared_bind_space() {
    use zengine_math::Vec3;
    let r=serde_json::from_value(json!({"steps":[
        {"op":"new_part","name":"Hair","primitive":{"kind":"cube","size":[0.2,0.6,0.3]},"position":[1.25,2,0.4],"scale":[2,1.5,1]},
        {"op":"bone_chain","names":["Head"],"points":[[1.25,2,0.4],[1.25,2.4,0.4]],"bind":"Hair"},
        {"op":"dynamics","layers":[{"part":"Hair","points":[[-0.1,0.3,0.15]]}]}
    ]})).unwrap();
    let mut doc = execute_recipe(&r).unwrap().0;
    for _ in 0..2 {
        doc = roundtrip(&doc);
        let b = doc.parts[0].mesh.bounds();
        assert!((b.center() - Vec3::new(1.25, 2., 0.4)).length() < 1e-5);
        assert!((b.extents() - Vec3::new(0.2, 0.45, 0.15)).length() < 1e-5);
        let [x, y, z] = doc.designs.dynamics.layers[0].points[0];
        assert!((Vec3::new(x, y, z) - Vec3::new(1.05, 2.45, 0.55)).length() < 1e-5);
    }
}

#[test]
fn linear_factors_survive_repeated_import_including_hdr_and_alpha() {
    let mut doc = rig();
    let color = [0.14, 0.002, 0.63, 0.42];
    let glow = [1.6, 0.2, 0.045];
    doc.materials[0].base_color = color;
    doc.materials[0].alpha_mode = AlphaMode::Blend;
    doc.materials[0].emissive = glow;
    for _ in 0..2 {
        doc = roundtrip(&doc);
        let m = &doc.materials[0];
        for (x, y) in m.base_color.into_iter().chain(m.emissive).zip(color.into_iter().chain(glow)) {
            assert!((x - y).abs() < 2e-6, "{x} vs {y}");
        }
    }
}
