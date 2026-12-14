use serde_json::{Value, json};
use zengine_math::Vec3;
use zengine_model::{
    ModelDocument, ModelPart,
    check::{CheckOpts, check_assembly, check_mesh},
    glb::export_glb_bytes,
    primitives::{build_primitive, plane},
    recipe::{Recipe, execute_recipe, execute_step},
    render_sheet::{SheetMode, SheetOpts, ViewSpec, render_document_sheet},
    sculpt::apply_sculpt,
    uv::check_uvs,
};

fn build(steps: Value) -> ModelDocument {
    let recipe = serde_json::from_value(json!({"steps":steps})).unwrap();
    execute_recipe(&recipe).unwrap().0
}

#[test]
fn sweep_parallel_transport_tags_and_atlas() {
    let doc = build(json!([{"op":"new_part","name":"Handle","primitive":{
        "kind":"sweep","segments":16,"steps":4,"sections":[
            {"center":[0,0,0],"radii":[0.13,0.12],"exponent":5,"tag":"grip"},
            {"center":[0,0.7,0],"radii":[0.13,0.1],"twist_deg":15},
            {"center":[0.5,1.2,0.1],"radii":[0.07,0.06],"twist_deg":40}
        ]
    }}]));
    let m = &doc.parts[0].mesh;
    assert_eq!(m.vert_tags["grip"].len(), 16);
    assert_eq!(m.face_tags["grip"].len(), 64);
    assert_eq!(m.describe().quads, m.face_count());
    let check = check_mesh(m, &CheckOpts::default());
    assert!(check.passed, "{check:?}");
    let uv = check_uvs(m);
    assert_eq!((uv.overlapping_pairs, uv.zero_area_faces, uv.out_of_bounds_faces), (0, 0, 0));
    let recipe = doc.recipe.unwrap();
    let roundtrip: Recipe = serde_json::from_str(&serde_json::to_string(&recipe).unwrap()).unwrap();
    assert_eq!(execute_recipe(&roundtrip).unwrap().0.parts[0].mesh.face_count(), m.face_count());
}

#[test]
fn volume_tags_bilateral_limbs_and_subtraction() {
    let doc = build(json!([{"op":"new_part","name":"Base","primitive":{
        "kind":"volume","resolution":48,"shapes":[
            {"shape":"box","size":[1,1,1],"rounding":0.16,"tag":"shell"},
            {"shape":"limb","points":[[0.4,0,0,0.21],[0.9,0.2,0,0.1]],"symmetry":"x","blend":0.08,"tag":"ears"},
            {"shape":"ellipsoid","center":[0,0,-0.48],"radii":[0.23,0.23,0.23],"mode":"subtract","tag":"socket"}
        ]
    }}]));
    let m = &doc.parts[0].mesh;
    assert!(!m.face_tags["socket"].is_empty());
    for side in [-1.0, 1.0] {
        assert!(m.vert_tags["ears"].iter().any(|&v| m.pos(v).x * side > 0.94));
    }
    let report = check_mesh(m, &CheckOpts::default());
    assert!(report.passed, "{report:?}");
    assert_eq!(report.summary.quads, m.face_count());
}

#[test]
fn reject_invalid_forms_before_allocating() {
    for invalid in [
        json!({"kind":"volume","shapes":[]}),
        json!({"kind":"volume","resolution":99999,"shapes":[{"shape":"box","size":[1,1,1]}]}),
        json!({"kind":"volume","shapes":[{"shape":"box","size":[1,1,1],"rounding":1}]}),
        json!({"kind":"volume","shapes":[{"shape":"limb","points":[[0,0,0,1],[0,0,0,2]]}]}),
        json!({"kind":"sweep","sections":[{"center":[0,0,0],"radii":[1,1]},{"center":[0,0,0],"radii":[1,1]}]}),
    ] {
        let spec = serde_json::from_value(invalid).unwrap();
        assert!(build_primitive(&spec).is_err());
    }
}

#[test]
fn tapered_relief_respects_facing_and_symmetry_without_double_displacement() {
    let mut m = plane(2.0, 2.0, 8, 8, Vec3::ZERO);
    let mut op = json!({"brush":"relief","points":[[0,0,-0.5],[0,0,0.5]],"radius":0.4,
        "radii":[0.2,0.45],"pressure":[0,1],"height":0.1,"symmetry":"x","facing":[0,-1,0]});
    assert_eq!(apply_sculpt(&mut m, &serde_json::from_value(op.clone()).unwrap()).unwrap(), 0);
    op["facing"] = json!([0, 1, 0]);
    assert!(apply_sculpt(&mut m, &serde_json::from_value(op.clone()).unwrap()).unwrap() > 0);
    let height = |x, z| m.vert_ids().map(|id| m.pos(id)).find(|p| p.x == x && p.z == z).unwrap().y;
    assert!((height(0.0, 0.0) - 0.05).abs() < 1e-5);
    assert!(height(0.25, 0.5) > height(0.25, -0.5));
    assert_eq!(height(0.25, 0.5), height(-0.25, 0.5));
    op["pressure"] = json!([1]);
    assert!(apply_sculpt(&mut m, &serde_json::from_value(op).unwrap()).is_err());
}

#[test]
fn picking_uses_scene_depth_parent_and_tile_offsets() {
    let doc = build(json!([
        {"op":"new_part","name":"Rear","position":[2,1,1],"primitive":{"kind":"cube"}},
        {"op":"new_part","name":"Front","parent":"Rear","position":[0,0,-2],"scale":[-1,1,0.5],"primitive":{"kind":"cube"}}
    ]));
    let out = tempfile::tempdir().unwrap();
    let opts = SheetOpts {
        tile_size: 201,
        views: vec![ViewSpec::Named("front".into()), ViewSpec::Named("back".into()), ViewSpec::Named("persp".into())],
        picks: vec![[100, 100], [301, 100], [0, 0], [100, 100], [999, 999], [100, 301]],
        ..Default::default()
    };
    let report = render_document_sheet(&doc, &opts, &out.path().join("sheet.png")).unwrap();
    let front = report.hits[0].as_ref().unwrap();
    assert_eq!(front.part.as_deref(), Some("Front"));
    assert!((front.world[2] + 1.25).abs() < 1e-4);
    assert!((front.local.unwrap()[2] + 0.5).abs() < 1e-4);
    assert!(front.local_normal.unwrap()[2] < -0.99);
    assert_eq!(report.hits[1].as_ref().unwrap().part.as_deref(), Some("Rear"));
    assert!(report.hits[2].is_none() && report.hits[4].is_none());
    assert_eq!(report.hits[3].as_ref().unwrap().world, front.world);
    assert!(!check_assembly(&doc, &CheckOpts::default()).issues.iter().any(|i| i.code == "zfight"));
}

#[test]
fn paint_is_local_preserves_shared_materials_and_survives_glb_export() {
    let mut doc = ModelDocument::new("Tile");
    let m = plane(1.0, 1.0, 1, 1, Vec3::ZERO);
    doc.parts.push(ModelPart::new("A", m.clone()));
    let mut b = ModelPart::new("B", m);
    b.visible = false;
    doc.parts.push(b);
    let mut op = json!({"op":"paint","part":"A","size":64,"base":[100,160,20],"layers":[
        {"blend":"multiply","opacity":0.5,"strokes":[{"color":[255,0,255],"points":[[0,0,-0.25]],"radius":0.12,"hardness":1}]},
        {"blend":"screen","strokes":[{"color":[0,0,255],"points":[[0,0,-0.25]],"radius":0.08,"hardness":1}]}
    ]});
    let step = |v: &Value| serde_json::from_value(v.clone()).unwrap();
    let report = execute_step(&mut doc, 0, &step(&op)).unwrap();
    assert_eq!(report.details["material"], 1);
    assert!(doc.materials[0].albedo_texture.is_none());
    let tex = image::load_from_memory(&doc.textures[0].png_bytes).unwrap().to_rgb8();
    assert_eq!(tex.get_pixel(32, 16).0, [100, 80, 255]);
    assert_eq!(tex.get_pixel(32, 48).0, [100, 160, 20]);
    op["material"] = json!(1);
    op["base"] = Value::Null;
    execute_step(&mut doc, 1, &step(&op)).unwrap();
    assert_eq!(doc.textures.len(), 1);
    let snapshot = doc.to_json_string().unwrap();
    op["layers"][0]["mask_tag"] = json!("missing");
    assert!(execute_step(&mut doc, 2, &step(&op)).is_err());
    assert_eq!(doc.to_json_string().unwrap(), snapshot);
    let restored = ModelDocument::from_json_str(&snapshot).unwrap();
    let glb = export_glb_bytes(&restored).unwrap();
    let png = &restored.textures[0].png_bytes;
    assert!(glb.windows(png.len()).any(|s| s == png));
    let out = tempfile::tempdir().unwrap();
    let opts = SheetOpts {
        mode: SheetMode::Color,
        tile_size: 128,
        wireframe: false,
        views: vec![ViewSpec::Named("top".into())],
        ..Default::default()
    };
    render_document_sheet(&restored, &opts, &out.path().join("paint.png")).unwrap();
}

#[test]
fn warp_respects_pins_and_preserves_base_mesh_for_a_morph() {
    let mut m = plane(2.0, 2.0, 8, 8, Vec3::ZERO);
    let base = m.snapshot();
    let mut op = json!({"brush":"warp","radius":1,"symmetry":"x","morph":"Lift","controls":[
        {"from":[0.5,0,0],"to":[0.6,0.25,0]}, {"from":[0,0,0]}
    ]});
    let apply =
        |m: &mut zengine_model::BMesh, op: &Value| apply_sculpt(m, &serde_json::from_value(op.clone()).unwrap());
    apply(&mut m, &op).unwrap();
    for (id, p) in base.vert_positions {
        assert_eq!(m.pos(id), p);
        let d = m.morphs[0].deltas.get(&id).copied().unwrap_or_default();
        if p.z == 0.0 && p.x.abs() == 0.5 {
            assert!((d - Vec3::new(p.x.signum() * 0.1, 0.25, 0.0)).length() < 1e-6);
        }
        if p == Vec3::ZERO || p.z.abs() >= 1.0 {
            assert_eq!(d, Vec3::ZERO);
        }
    }
    op["controls"][1] = op["controls"][0].clone();
    assert!(apply(&mut m, &op).is_err());
    assert_eq!(m.morphs.len(), 1);
}

#[test]
fn example_recipes_are_executable_and_exportable() {
    for raw in [
        include_str!("../../../../../docs/modeling/camera.json"),
        include_str!("../../../../../docs/modeling/newt.json"),
    ] {
        let (doc, _) = execute_recipe(&serde_json::from_str(raw).unwrap()).unwrap();
        let report = check_assembly(&doc, &CheckOpts::default());
        assert!(report.passed, "{report:?}");
        let glb = export_glb_bytes(&doc).unwrap();
        let len = u32::from_le_bytes(glb[12..16].try_into().unwrap()) as usize;
        let model: Value = serde_json::from_slice(&glb[20..20 + len]).unwrap();
        assert!(!model["images"].as_array().unwrap().is_empty());
        if doc.name == "Orchid newt" {
            assert_eq!(model["meshes"][0]["extras"]["targetNames"], json!(["Grin"]));
            for primitive in model["meshes"][0]["primitives"].as_array().unwrap() {
                assert_eq!(primitive["targets"].as_array().unwrap().len(), 1);
            }
        }
    }
}
