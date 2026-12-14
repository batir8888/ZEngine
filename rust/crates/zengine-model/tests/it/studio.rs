use serde_json::{Value, json};
use zengine_math::{Quat, Vec3};
use zengine_model::{
    ModelDocument, VertId,
    glb::export_glb_bytes,
    paint::{Channel, map_image},
    recipe::{execute_recipe, execute_step},
    render_sheet::{SheetOpts, render_document_sheet},
};
fn build(steps: Value) -> ModelDocument {
    let r = serde_json::from_value(json!({"steps":steps})).unwrap();
    execute_recipe(&r).unwrap().0
}
fn op(doc: &mut ModelDocument, data: Value) -> zengine_model::Result<zengine_model::recipe::StepReport> {
    execute_step(doc, 0, &serde_json::from_value(data).unwrap())
}
fn panel(name: &str, z: f32) -> Value {
    json!({"op":"patch","name":name,"controls":[[[-1,1,z],[1,1,z]],[[-1,-1,z],[1,-1,z]]],"resolution":[10,10]})
}
#[test]
fn edit_occlusion_tag_morph_and_screen_paint() {
    let mut doc = build(json!([panel("back", 0.2), panel("front", 0.)]));
    let frame = json!({"view":"front","tile_size":256,"lasso":[[90,90],[165,90],[165,165],[90,165]]});
    let mut edit = json!({"op":"screen_edit","part":"back","frame":frame,"drag":[10,0],"tag":"selected"});
    assert!(op(&mut doc, edit.clone()).is_err());
    edit["part"] = json!("front");
    edit["morph"] = json!("smile");
    op(&mut doc, edit).unwrap();
    let m = &doc.parts[1].mesh;
    assert_eq!(m.vert_tags["selected"].len(), 9);
    assert!((m.morphs[0].deltas[&VertId(60)].x - 23.6 / 256.).abs() < 1e-5);
    assert_eq!(m.pos(VertId(60)), Vec3::ZERO);
    let mut paint = json!({"op":"project_paint","part":"back","frame":frame,"paint":{"size":64,"material":0,"base":[255,255,255],"layers":[{"name":"mark","strokes":[{"color":[255,0,0],"radius":100,"points":[[128,128,0]]}]}]}});
    assert!(op(&mut doc, paint.clone()).is_err());
    assert!(doc.textures.is_empty());
    paint["part"] = json!("front");
    let mat = op(&mut doc, paint).unwrap().details["material"];
    let img = map_image(&doc, mat as u16, Channel::Albedo).unwrap();
    assert!(img.get_pixel(32, 32)[1] < 10);
    assert_eq!(img.get_pixel(12, 32)[1], 255);
    assert!(doc.materials[0].albedo_texture.is_none());
}

#[test]
fn silhouette_crop_scaling_and_mismatch() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mask.png");
    let out = dir.path().join("sheet.png");
    let mut doc = build(json!([panel("plane", 0.)]));
    let mut img = image::RgbImage::from_pixel(100, 80, image::Rgb([255; 3]));
    for y in 10..70 {
        for x in 20..80 {
            img.put_pixel(x, y, image::Rgb([0; 3]))
        }
    }
    img.save(&path).unwrap();
    let opts: SheetOpts = serde_json::from_value(
        json!({"views":["front"],"compare":{"crops":[[10,0,80,80]]},"refs":[path],"tile_size":128}),
    )
    .unwrap();
    let score = render_document_sheet(&doc, &opts, &out).unwrap().comparisons.remove(0);
    assert!(score.iou > 0.99);
    assert_eq!(score.reference_bounds, [10, 10, 70, 70]);
    doc.parts[0].scale.x = 0.5;
    let score = render_document_sheet(&doc, &opts, &out).unwrap().comparisons.remove(0);
    assert!((score.iou - 0.5).abs() < 0.02);
    assert!(score.width_errors_px.iter().all(|x| *x < 0));
    let mut invalid = opts;
    invalid.compare.as_mut().unwrap().crops[0][0] = 200;
    assert!(render_document_sheet(&doc, &invalid, &out).is_err());
}

#[test]
fn projection_transfers_weights_and_morphs_transactionally() {
    let mut doc = build(
        json!([panel("skin",0.),{"op":"bone_chain","bind":"skin","names":["a","b"],"points":[[-1,0,0],[0,0,0],[1,0,0]]},
        {"op":"screen_edit","part":"skin","frame":{"view":"front","tile_size":128},"stroke":{"points":[[64,64,0]],"radius":40},"depth":0.1,"morph":"puff"}]),
    );
    let mut step = json!({"op":"patch","name":"low","controls":[[[-0.8,0.8,0.1],[0.8,0.8,0.1]],[[-0.8,-0.8,0.1],[0.8,-0.8,0.1]]],"resolution":[4,4],"project":"skin","transfer":true,"max_distance":0.02});
    assert!(op(&mut doc, step.clone()).is_err());
    assert!(doc.part("low").is_none());
    step["max_distance"] = json!(0.11);
    op(&mut doc, step).unwrap();
    let m = &doc.parts[1].mesh;
    assert_eq!(m.describe().quads, 16);
    assert!(m.pos(VertId(12)).length() < 1e-5);
    assert!((m.morphs[0].deltas[&VertId(12)].z - 0.1).abs() < 1e-5);
    assert_eq!(m.vert(VertId(12)).unwrap().weights.len(), 2);
    op(&mut doc, json!({"op":"smooth_weights","part":"low","iterations":3,"factor":0.4,"pins":["left"]})).unwrap();
    op(&mut doc, json!({"op":"transfer_skin","source":"low","part":"skin","morphs":true})).unwrap();
    for p in &doc.parts {
        for i in p.mesh.vert_ids() {
            assert!((p.mesh.vert(i).unwrap().weights.iter().map(|w| w.1).sum::<f32>() - 1.).abs() < 1e-5)
        }
    }
    let saved = ModelDocument::from_json_str(&doc.to_json_string().unwrap()).unwrap();
    assert!(export_glb_bytes(&saved).unwrap().len() > 500);
}

#[test]
fn cloth_pins_seams_and_contact_clearance() {
    let mut doc = build(json!([panel("fixed", 0.), panel("outer", 0.05)]));
    let sep = json!({"op":"separate","part":"outer","colliders":["fixed"],"open":true,"gap":0.025});
    let report = op(&mut doc, sep).unwrap();
    assert_eq!(report.details["remaining_collider_vertices"], 0);
    let m = &doc.parts[1].mesh;
    assert!(m.vert_ids().all(|i| (m.pos(i).z + 0.025).abs() < 1e-5));
    let top = m.pos(VertId(0));
    let report=op(&mut doc,json!({"op":"drape","part":"outer","pins":["start"],"frames":16,"fabric":"silk","gravity":[0,-6,5],"floor":-1.0,"self_gap":0.02,"seams":[[110,111]]})).unwrap();
    assert!(report.details["constraints"] > 220);
    let m = &doc.parts[1].mesh;
    assert_eq!(m.pos(VertId(0)), top);
    assert!(m.pos(VertId(120)).z > 0.02);
    assert!(m.vert_ids().all(|i| m.pos(i).y >= -0.9981));
    assert!((m.pos(VertId(110)) - m.pos(VertId(111))).length() < 0.001);
    let before = doc.to_json_string().unwrap();
    assert!(op(&mut doc, json!({"op":"drape","part":"outer","pins":["missing"]})).is_err());
    assert_eq!(doc.to_json_string().unwrap(), before);
}

#[test]
fn cloth_closed_collider_and_transform() {
    let mut doc = build(
        json!([{"op":"new_part","name":"box","primitive":{"kind":"cube"},"position":[1,0,0]},panel("fabric",0.1)]),
    );
    doc.parts[1].position.x = 1.;
    let res = op(&mut doc, json!({"op":"separate","part":"fabric","colliders":["box"],"gap":0.01})).unwrap();
    assert!(res.details["moved"] > 0);
    assert!((doc.parts[1].mesh.pos(VertId(60)).z - 0.51).abs() < 1e-5);
}

#[test]
fn guides_cards_tubes_lathe_array_and_roundtrip() {
    let doc = build(json!([
        {"op":"groom","name":"hair","guides":[[[0,1,0],[0,0,0],[0.2,-1,0]]],"radius":0.08,"count":3,"turns":2,"curl":0.04,"spread":0.1},
        {"op":"groom","name":"cards","guides":[[[0,1,0],[0,0,0],[0.2,-1,0]]],"radius":0.1,"count":2,"cards":true,"comb":[0,0,0.2]},
        {"op":"lathe","name":"rivet","profile":[[0.1,0],[0.1,0.1],[0.08,0.12]],"segments":16,"caps":true,"sharp_deg":30},
        {"op":"path_array","source":"rivet","name":"row","count":5,"path":[[0,0,0],[1,0,0],[1,1,0]],"hide_source":true,"align":true}
    ]));
    assert_eq!(doc.parts[0].mesh.vert_tags["roots"].len(), 24);
    assert_eq!(doc.parts[1].mesh.face_count(), 20);
    assert_eq!(doc.parts[2].mesh.describe().boundary_edges, 0);
    assert_eq!(doc.parts[3].mesh.face_count(), doc.parts[2].mesh.face_count() * 5);
    assert!(!doc.parts[2].visible);
    let json = doc.to_json_string().unwrap();
    let reloaded = ModelDocument::from_json_str(&json).unwrap();
    let rebuilt = execute_recipe(reloaded.recipe.as_ref().unwrap()).unwrap().0;
    assert_eq!(rebuilt.parts[0].mesh.describe().verts, doc.parts[0].mesh.vert_count());
}

#[test]
fn ik_solves_with_rotated_parent_and_clamps_reach() {
    let doc = build(
        json!([panel("panel",0.),{"op":"bone_chain","points":[[0,-1,0],[0,0,0],[1,0,0],[2,0,0]],"names":["root","arm","forearm"],"bind":"panel"}]),
    );
    for x in [0.4_f32, 5.] {
        let opts:SheetOpts=serde_json::from_value(json!({"views":["front"],"pose":{"root":[0,0,90]},"tile_size":128,"ik":[{"upper":"arm","lower":"forearm","target":[x,-1,0],"pole":[0,1,0]}]})).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let pose = render_document_sheet(&doc, &opts, &dir.path().join("p.png")).unwrap().solved_pose;
        let q = |n: &str| {
            let [x, y, z] = pose[n];
            Quat::euler(Vec3::new(x, y, z))
        };
        let upper = q("root") * q("arm");
        let p = Vec3::new(-1., -1., 0.) + upper.rotate(Vec3::RIGHT) + (upper * q("forearm")).rotate(Vec3::RIGHT);
        assert!((p - Vec3::new(x.min(1.), -1., 0.)).length() < 1e-4);
    }
}

#[test]
fn shape_brush_mask_and_boundary_lock() {
    for kind in
        ["elastic", "snake_hook", "pose", "smear", "draw_sharp", "clay_strips", "layer", "boundary", "slide_relax"]
    {
        let mut doc = build(json!([panel("plane", 0.)]));
        doc.parts[0].mesh.vert_mut(VertId(60)).unwrap().pos.x = 0.04;
        let before = doc.parts[0].mesh.pos(VertId(0));
        let report=op(&mut doc,json!({"op":"sculpt","part":"plane","brush":"shape","kind":kind,"points":[[0,0,0]],"direction":[0.1,0,0.3],"radius":2,"strength":0.3,"lock_boundary":kind!="boundary"})).unwrap();
        assert!(report.details.values().any(|&v| v > 0));
        assert_eq!(before == doc.parts[0].mesh.pos(VertId(0)), kind != "boundary");
    }
}

#[test]
fn stencil_controls_projection_strength_and_is_portable() {
    let mut doc = build(json!([panel("flag", 0.)]));
    let frame = json!({"view":"front","tile_size":256,"stencil":{"rect":[28,28,200,200],"alpha":[[0,255],[0,255]]}});
    op(&mut doc,json!({"op":"project_paint","part":"flag","frame":frame,"paint":{"size":64,"material":0,"base":[255,255,255],"layers":[{"strokes":[{"color":[0,0,0],"radius":200,"hardness":1,"points":[[128,128,0]]}]}]}})).unwrap();
    let img = map_image(&doc, 0, Channel::Albedo).unwrap();
    assert!(img.get_pixel(10, 32)[0] > 200);
    assert!(img.get_pixel(53, 32)[0] < 46);
    op(&mut doc, json!({"op":"screen_edit","part":"flag","frame":frame,"depth":0.2})).unwrap();
    assert!((doc.parts[0].mesh.pos(VertId(60)).z - 0.1).abs() < 0.0001);
    let invalid = json!({"op":"screen_edit","part":"flag","frame":{"view":"front","tile_size":256,"stencil":{"rect":[0,0,100,100],"alpha":[[],[1]]}}});
    assert!(op(&mut doc, invalid).is_err());
}
#[test]
fn deterministic_fur_and_uv_caps() {
    let doc =
        build(json!([panel("skin",0.),{"op":"groom","name":"fur","scalp":"skin","radius":0.005,"cards":true,"steps":4,
        "fur":{"roots":100,"seed":21,"mask":"start","length":0.15,"variation":0.3}},
        {"op":"lathe","name":"cap","profile":[[0.1,0],[0.2,0.2],[0.18,0.23]],"segments":24,"caps":true},
        {"op":"lathe","name":"ring","profile":[[0.2,0],[0.2,0.12],[0.1,0.12],[0.1,0]],"segments":24,"closed":true}]));
    let m = &doc.parts[1].mesh;
    assert_eq!(m.vert_tags["roots"].len(), 200);
    assert!(m.vert_tags["roots"].iter().all(|&id| m.pos(id).y >= 0.7999));
    let again = execute_recipe(doc.recipe.as_ref().unwrap()).unwrap().0;
    for id in m.vert_ids() {
        assert_eq!(m.pos(id), again.parts[1].mesh.pos(id))
    }
    for p in &doc.parts[2..] {
        assert_eq!(p.mesh.describe().boundary_edges, 0);
        assert!(p.mesh.face_ids().all(|id| p.mesh.face(id).unwrap().loops.iter().any(|l| l.uv.x > 0.)));
    }
}
#[test]
fn periodic_guides_form_continuous_joint_loops() {
    let doc = build(json!([{"op":"patch","name":"sleeve","periodic":true,"resolution":[16,6],
        "controls":[[[1,1,0],[0,1,1],[-1,1,0],[0,1,-1]],[[1,0,0],[0,0,1],[-1,0,0],[0,0,-1]]]}]));
    let m = &doc.parts[0].mesh;
    assert_eq!(m.describe().quads, 96);
    assert_eq!(m.describe().boundary_edges, 32);
    assert_eq!(m.vert_tags["end"].len(), 16);
    assert_eq!(m.describe().non_manifold_edges, 0);
}

#[test]
fn swept_cloth_cannot_fall_through_thin_box() {
    let mut doc =
        build(json!([{"op":"new_part","name":"box","primitive":{"kind":"cube","size":[4,4,0.01]}},panel("cape",-0.1)]));
    op(&mut doc,json!({"op":"drape","part":"cape","colliders":["box"],"frames":1,"dt":0.1,"gravity":[0,0,40],"friction":0.2,"gap":0.01})).unwrap();
    let m = &doc.parts[1].mesh;
    assert!(m.vert_ids().all(|i| m.pos(i).z <= -0.0149));
}

#[test]
fn pennant_example_exports_painted_skinned_mesh() {
    let recipe = serde_json::from_str(include_str!("../../../../../docs/modeling/pennant.json")).unwrap();
    let (doc, reports) = execute_recipe(&recipe).unwrap();
    assert!(reports.iter().any(|r| r.op == "project_paint" && r.details["painted_texels"] > 500));
    assert_eq!(doc.skeleton.bones.len(), 3);
    let bytes = export_glb_bytes(&doc).unwrap();
    let len = u32::from_le_bytes(bytes[12..16].try_into().unwrap()) as usize;
    let gltf: Value = serde_json::from_slice(&bytes[20..20 + len]).unwrap();
    assert_eq!(gltf["skins"][0]["joints"].as_array().unwrap().len(), 3);
    assert_eq!(gltf["images"].as_array().unwrap().len(), 1);
}
