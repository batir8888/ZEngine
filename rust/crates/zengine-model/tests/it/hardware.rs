use serde_json::{Value, json};
use zengine_model::{
    ModelDocument,
    glb::export_glb_bytes,
    paint::{Channel, map_image},
    recipe::{execute_recipe, execute_step},
    render_sheet::{SheetOpts, render_document_sheet},
    uv::check_uvs,
};
fn op(doc: &mut ModelDocument, v: Value) -> zengine_model::Result<()> {
    execute_step(doc, 0, &serde_json::from_value(v).unwrap()).map(|_| ())
}
fn preview(doc: &ModelDocument, name: &str) {
    if let Some(dir) = std::env::var_os("ZENGINE_MODEL_PREVIEWS") {
        let path = std::path::Path::new(&dir);
        let opts: SheetOpts =
            serde_json::from_value(json!({"views":["front","persp"],"wireframe":false,"tile_size":480,"mode":"color"}))
                .unwrap();
        render_document_sheet(doc, &opts, &path.join(format!("{name}.png"))).unwrap();
        doc.save_file(&path.join(format!("{name}.zmodel"))).unwrap();
        std::fs::write(path.join(format!("{name}.glb")), export_glb_bytes(doc).unwrap()).unwrap();
    }
}
#[test]
fn moved_hole_leaves_a_closed_plate_without_slivers() {
    let recipe = include_str!("../../../../../docs/modeling/bracket.json");
    for x in ["-0.248", "-0.228"] {
        let r = serde_json::from_str(&recipe.replace("-0.248", x)).unwrap();
        let doc = execute_recipe(&r).unwrap().0;
        let mesh = &doc.part("Plate").unwrap().mesh;
        assert_eq!(mesh.describe().non_manifold_edges, 0);
        assert_eq!(mesh.describe().boundary_edges, 0);
        let min = mesh.face_ids().map(|f| mesh.face_area(f)).fold(f32::INFINITY, f32::min);
        assert!(min >= 1e-10, "{x}: {min}");
        assert!(mesh.face_ids().all(|f| mesh.face_normal(f).length() > 0.99), "{x}: {min}");
    }
}

#[test]
fn sketch_drives_non_destructive_stack_across_reload() {
    let r = serde_json::from_str(include_str!("../../../../../docs/modeling/bracket.json")).unwrap();
    let doc = execute_recipe(&r).unwrap().0;
    preview(&doc, "bracket");
    let p = doc.part("Plate").unwrap();
    assert!(p.visible && !doc.part("Blank").unwrap().visible && !doc.part("Punch").unwrap().visible);
    let mesh = &p.mesh;
    assert_eq!(mesh.describe().non_manifold_edges, 0);
    assert_eq!(mesh.describe().boundary_edges, 0);
    let x = doc.designs.sketches["Blank"].points[4];
    assert!(x[0].hypot(x[1]) < 1e-5);
    let before = mesh.face_count();
    let mut doc = ModelDocument::from_json_str(&doc.to_json_string().unwrap()).unwrap();
    op(&mut doc, json!({"op":"adjust_sketch","part":"Blank","dimensions":{"width":1.1,"gauge":0.08}})).unwrap();
    op(&mut doc,json!({"op":"edit_stack","part":"Plate","cutters":[{"part":"Punch","mode":"difference","offset":[-0.21,0.02,0]},{"part":"Punch","mode":"difference","enabled":false}]})).unwrap();
    let mesh = &doc.part("Plate").unwrap().mesh;
    assert!((mesh.bounds().max.x - 0.68).abs() < 2e-5);
    assert!(mesh.face_count() < before);
    assert_eq!(mesh.describe().boundary_edges, 0);
    let original = doc.to_json_string().unwrap();
    assert!(
        op(&mut doc, json!({"op":"edit_stack","part":"Plate","cutters":[{"part":"Plate","mode":"union"}]})).is_err()
    );
    assert!(
        op(
            &mut doc,
            json!({"op":"adjust_sketch","part":"Blank","constraints":[
        {"kind":"fixed","point":1,"at":[0,1]},{"kind":"fixed","point":1,"at":[-1,0]}]})
        )
        .is_err()
    );
    assert_eq!(doc.to_json_string().unwrap(), original);
}

#[test]
fn angle_equal_and_coincident_constraints_and_custom_bevel() {
    let mut doc = ModelDocument::default();
    op(&mut doc,json!({"op":"sketch","name":"Triangle","points":[[0,0],[1,0],[0.6,0.7],[0.4,0],[0.61,0.71]],"depth":0.1,"boundary":[0,1,2],
        "constraints":[{"kind":"fixed","point":0,"at":[0,0]},{"kind":"fixed","point":1,"at":[1,0]},
        {"kind":"equal","a":[0,1],"b":[0,2]},{"kind":"angle","a":[0,1],"b":[0,2],"value":60},
        {"kind":"on_line","point":3,"line":[0,1]},{"kind":"coincident","points":[2,4]}]})).unwrap();
    let x = &doc.designs.sketches["Triangle"].points;
    assert!((x[4][1] - 3f64.sqrt() / 2.).abs() < 1e-5);
    op(&mut doc,json!({"op":"profile_bevel","part":"Triangle","width":0.013,"samples":[[1,0],[0.54,0.08],[0.25,0.25],[0.08,0.54],[0,1]],"tag_faces":"round"})).unwrap();
    let mesh = &doc.parts[0].mesh;
    assert!(mesh.face_tags["round"].len() >= 36);
    assert_eq!(mesh.describe().boundary_edges, 0);
    assert_eq!(mesh.describe().non_manifold_edges, 0);
}
#[test]
fn stock_parts_are_closed_with_real_sockets_threads_and_bores() {
    let mut doc = ModelDocument::default();
    for (i, key) in ["bolt", "screw", "nut", "rivet", "washer", "bushing", "spacer", "pin", "flange", "gear"]
        .into_iter()
        .enumerate()
    {
        op(
            &mut doc,
            json!({"op":"hardware","name":key,"item":key,"radius":0.09,"length":if i<2 || i==3 {0.31}else{0.12},
            "drive":"star","position":[(i%5) as f32 *0.38,1.0-(i/5) as f32 *0.77,0],"rotation_deg":[-36,0,-12]}),
        )
        .unwrap();
        let m = &doc.part(key).unwrap().mesh;
        let s = m.describe();
        assert_eq!((s.boundary_edges, s.non_manifold_edges), (0, 0), "{key}");
        let uv = check_uvs(m);
        assert_eq!((uv.overlapping_pairs, uv.zero_area_faces, uv.out_of_bounds_faces), (0, 0, 0), "{key}");
        if i <= 2 {
            assert!(m.face_tags["thread"].len() >= 48);
        }
    }
    preview(&doc, "hardware");
}

#[test]
fn decal_and_worn_metal_follow_edges_and_do_not_change_topology() {
    let mut doc = ModelDocument::new("Label");
    op(&mut doc, json!({"op":"sketch","name":"Panel","points":[[-1,-1],[1,-1],[1,1],[-1,1]],"depth":0.3})).unwrap();
    let count = doc.parts[0].mesh.vert_count();
    op(&mut doc,json!({"op":"pbr_paint","part":"Panel","size":256,"points":[[0,0,0]],"radius":3,"hardness":1,"albedo":[18,48,90]})).unwrap();
    op(
        &mut doc,
        json!({"op":"decal","part":"Panel","size":256,"frame":{"view":"front","tile_size":256},"rect":[64,72,128,112],
        "pixels":[[[255,137,24,255],[0,0,0,0],[255,137,24,255]],
            [[0,0,0,0],[251,193,65,255],[0,0,0,0]],
            [[255,137,24,255],[0,0,0,0],[255,137,24,255]]]}),
    )
    .unwrap();
    op(&mut doc,json!({"op":"pbr_paint","part":"Panel","size":256,"points":[[0,0,0]],"radius":4,"hardness":1,"wear":{"width":0.16,"grain":0.5,"seed":35},
        "metallic":1,"roughness":0.32,"albedo":[215,219,220]})).unwrap();
    let color = map_image(&doc, 0, Channel::Albedo).unwrap();
    assert!(color.get_pixel(64, 64)[0] > 230);
    let metal = map_image(&doc, 0, Channel::Metallic).unwrap();
    assert!(metal.get_pixel(6, 64)[0] > 45);
    assert_eq!(metal.get_pixel(64, 64)[0], 0);
    assert_eq!(count, doc.parts[0].mesh.vert_count());
    preview(&doc, "label");
}
