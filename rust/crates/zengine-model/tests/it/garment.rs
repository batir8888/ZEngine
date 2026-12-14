use serde_json::{Value, json};
use zengine_model::{
    ModelDocument,
    recipe::{execute_recipe, execute_step},
    render_sheet::{SheetMode, SheetOpts, ViewSpec, render_document_sheet},
    select::{boundary_loops, connected_face_islands},
};
fn step(doc: &mut ModelDocument, json: Value) -> zengine_model::Result<zengine_model::recipe::StepReport> {
    execute_step(doc, 0, &serde_json::from_value(json).unwrap())
}
fn atelier() -> ModelDocument {
    let r = serde_json::from_str(include_str!("../../../../../docs/modeling/atelier.json")).unwrap();
    execute_recipe(&r).unwrap().0
}
#[test]
fn editable_panels_regenerate_attachment_and_nested_trims() {
    let mut doc = atelier();
    let m = &doc.parts[0].mesh;
    assert_eq!(connected_face_islands(m).len(), 2);
    assert_eq!(m.face_tags["allowance"].len(), 64);
    assert_eq!(m.describe().non_manifold_edges, 0);
    let frill = doc.part("Frill").unwrap().mesh.face_count();
    let n = doc.part("Embroidery").unwrap().mesh.face_count();
    let eyes = boundary_loops(&doc.part("Lace").unwrap().mesh).len();
    assert!(eyes > 8);
    if let Some(dir) = std::env::var_os("ZENGINE_MODEL_PREVIEWS") {
        let path = std::path::Path::new(&dir);
        let opts = SheetOpts {
            views: vec![ViewSpec::Named("front".into()), ViewSpec::Named("persp".into())],
            tile_size: 640,
            mode: SheetMode::Color,
            wireframe: false,
            ..Default::default()
        };
        render_document_sheet(&doc, &opts, &path.join("atelier.png")).unwrap();
        zengine_model::glb::export_glb_file(&doc, &path.join("atelier.glb")).unwrap();
        doc.save_file(&path.join("atelier.zmodel")).unwrap();
    }
    doc = ModelDocument::from_json_str(&doc.to_json_string().unwrap()).unwrap();
    let rep =
        step(&mut doc, json!({"op":"alter_pattern","part":"Skirt","panel":"Front","lengths":[[0,1.48]]})).unwrap();
    assert_eq!(rep.details["rebuilt"], 5);
    assert!(doc.part("Frill").unwrap().mesh.face_count() > frill);
    assert!(doc.part("Embroidery").unwrap().mesh.face_count() > n);
    assert!(boundary_loops(&doc.part("Lace").unwrap().mesh).len() > eyes);
    let m = &doc.parts[0].mesh;
    let length = |tag: &str| m.edge_tags[tag].iter().map(|&id| m.edge_length(id)).sum::<f32>();
    assert!((length("Front.0") - 1.48).abs() < 0.0001);
    assert!((length("Front.2") - length("Band.0")).abs() < 0.0001);
    let m = &doc.part("Frill").unwrap().mesh;
    assert!(m.vert_tags["attachment"].iter().all(|&id| (m.pos(id).y + 0.23).abs() < 1e-5));
}
#[test]
fn gather_consumes_cut_length_and_stitches_respond_to_tension() {
    let mut doc = ModelDocument::default();
    let pattern = json!({"op":"pattern","name":"Panel","subdivisions":8,
        "panels":[{"name":"A","outline":[[0,0],[1,0],[1,0.3],[0,0.3]]},
                  {"name":"B","outline":[[0,0],[1,0],[1,0.1],[0.7,0.1],[0.7,0.25],[0,0.25]],"position":[0,0,0.2]}],
        "seams":[{"a":["A",0],"b":["B",0],"gather":1.4,"reverse":false,"pitch":0.5,"tension":0.85}]});
    step(&mut doc, pattern).unwrap();
    let panel = &doc.parts[0].mesh;
    let len = panel.edge_tags["B.0"].iter().map(|&id| panel.edge_length(id)).sum::<f32>();
    assert!((len - 1.4).abs() < 0.0001, "{len}");
    let report = step(
        &mut doc,
        json!({"op":"drape","part":"Panel","gravity":[0,0,0],"pins":["A"],"frames":2,
        "tension":[{"points":[[0.45,0.25,0.2]],"radius":0.35,"length":0.82}]}),
    )
    .unwrap();
    assert!(report.details["constraints"] > 800);
    let m = &doc.parts[0].mesh;
    assert!(m.vert_tags["B.0"].iter().all(|&id| m.pos(id).z.abs() < 0.08));
    assert!(m.vert_tags["A"].iter().all(|&id| m.pos(id).z == 0.));
}
#[test]
fn repeated_openwork_survives_two_tessellations_and_closed_braid_has_no_crack() {
    let mut doc = ModelDocument::default();
    let ring = (0..48)
        .map(|i| {
            let a = std::f32::consts::TAU * i as f32 / 48.;
            [a.cos(), a.sin(), 0.]
        })
        .collect::<Vec<_>>();
    for (name, pattern) in [
        ("low", vec!["####", "#..#", "####"]),
        ("high", vec!["########", "##....##", "#......#", "##....##", "########"]),
    ] {
        let r=step(&mut doc,json!({"op":"trim","name":name,"kind":"lace","path":ring,"closed":true,"width":0.1,"pitch":0.52,"pattern":pattern})).unwrap();
        assert_eq!(r.details["repeats"], 12);
        assert_eq!(boundary_loops(&doc.part(name).unwrap().mesh).len(), 14);
    }
    let r = step(
        &mut doc,
        json!({"op":"trim","name":"Lacing","kind":"braid","path":ring,"closed":true,
        "width":0.07,"pitch":0.52,"radius":0.008,"segments":6,"order":[0,2,1,0,2,1]}),
    );
    r.unwrap();
    let m = &doc.part("Lacing").unwrap().mesh;
    assert_eq!(connected_face_islands(m).len(), 3);
    assert_eq!(m.describe().boundary_edges, 0);
    assert_eq!(m.describe().non_manifold_edges, 0);
}
#[test]
fn surface_cord_preserves_clearance_and_invalid_edits_are_atomic() {
    let mut doc = ModelDocument::default();
    step(
        &mut doc,
        json!({"op":"pattern","name":"Back","panels":[{"name":"Panel","outline":[[-1,-1],[1,-1],[1,1],[-1,1]]}]}),
    )
    .unwrap();
    step(
        &mut doc,
        json!({"op":"trim","name":"Piping","kind":"cord","surface":"Back","gap":0.005,
        "path":[[-0.7,0.7,-0.2],[0.5,-0.4,-0.5],[0.7,0.7,-0.25]],"radius":0.01}),
    )
    .unwrap();
    let m = &doc.parts[1].mesh;
    assert!((m.bounds().max.z + 0.005).abs() < 1e-5);
    assert!((m.bounds().min.z + 0.025).abs() < 1e-5);
    let before = doc.to_json_string().unwrap();
    assert!(step(&mut doc, json!({"op":"alter_pattern","part":"Back","panel":"Panel","points":{"1":[0,2]}})).is_err());
    assert_eq!(doc.to_json_string().unwrap(), before);
}

#[test]
fn cross_lacing_on_the_back_clearance_survives_pattern_edits() {
    use zengine_model::bmesh_bvh::TriBvh;
    let r=serde_json::from_value(json!({"materials":[{"name":"Back","base_color":[0.05,0.12,0.23,1]}, {"name":"Gold","base_color":[1,0.62,0.08,1]},
        {"name":"Red","base_color":[0.83,0.055,0.08,1]}],"steps":[
        {"op":"pattern","name":"Panel","panels":[{"name":"Back","outline":[[-0.3,-0.25],[0.3,-0.25],[0.3,0.25],[-0.3,0.25]]}]},
        {"op":"trim","name":"Under","kind":"cord","radius":0.012,"surface":"Panel","material":1,"gap":0.004,
         "path":[[-0.225,0.20,-0.1],[0.225,-0.20,-0.1]]},
        {"op":"trim","name":"Above","kind":"cord","radius":0.012,"surface":"Panel","material":2,"gap":0.004,
        "over":["Under"],"path":[[0.225,0.20,-0.1],[-0.225,-0.20,-0.1]]}
    ]})).unwrap();
    let mut doc = execute_recipe(&r).unwrap().0;
    for _ in 0..2 {
        let first = TriBvh::build(&doc.part("Under").unwrap().mesh);
        let m = &doc.part("Above").unwrap().mesh;
        let clearance =
            m.vert_ids().map(|id| first.closest_point(m.pos(id)).unwrap().dist_sq.sqrt()).fold(f32::MAX, f32::min);
        assert!(clearance > 0.003, "crossing gap {clearance}");
        assert!(m.bounds().min.z < -0.05 && (m.bounds().max.z + 0.004).abs() < 0.0001);
        let report =
            step(&mut doc, json!({"op":"alter_pattern","part":"Panel","panel":"Back","lengths":[[2,0.67]]})).unwrap();
        assert_eq!(report.details["rebuilt"], 3);
    }
    if let Some(dir) = std::env::var_os("ZENGINE_MODEL_PREVIEWS") {
        let opts: SheetOpts =
            serde_json::from_value(json!({"views":["front","persp"],"wireframe":false,"tile_size":320,"mode":"color"}))
                .unwrap();
        render_document_sheet(&doc, &opts, &std::path::Path::new(&dir).join("crossing.png")).unwrap();
    }
}

#[test]
fn lace_eyes_are_open_on_both_exported_levels() {
    let mut doc = ModelDocument::new("Eyelet");
    step(
        &mut doc,
        json!({"op":"trim","name":"Lace","kind":"lace","width":0.1,"pitch":0.1,"path":[[-0.5,0,0],[0.5,0,0]],
        "pattern":["########","########","##....##","##....##","##....##","########","########"]}),
    )
    .unwrap();
    step(&mut doc, json!({"op":"pose_lods","part":"Lace","ratios":[0.65],"lock_boundary":true,"pins":["eyelets"]}))
        .unwrap();
    let original = &doc.part("Lace").unwrap().mesh;
    let low = &doc.part("Lace_LOD1").unwrap().mesh;
    assert!(low.describe().estimated_tris < original.describe().estimated_tris);
    for mesh in [original, low] {
        assert_eq!(boundary_loops(mesh).len(), 11);
        let tree = zengine_model::bmesh_bvh::TriBvh::build(mesh);
        let center = (mesh.bounds().min + mesh.bounds().max) * 0.5;
        let hit = |x| {
            tree.raycast(zengine_math::Vec3::new(x, center.y, -1.), zengine_math::Vec3::FORWARD, 0., 2., None).is_some()
        };
        for i in 0..10 {
            assert!(!hit(-0.45 + i as f32 * 0.1));
            assert!(hit(-0.49 + i as f32 * 0.1));
        }
    }
}
