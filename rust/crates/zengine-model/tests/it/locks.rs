use serde_json::{Value, json};
use zengine_math::Vec3;
use zengine_model::{
    ModelDocument, VertId,
    bmesh_bvh::TriBvh,
    recipe::execute_step,
    render_sheet::{SheetOpts, render_document_sheet},
};

fn op(doc: &mut ModelDocument, v: Value) -> zengine_model::Result<()> {
    execute_step(doc, 0, &serde_json::from_value(v).unwrap()).map(|_| ())
}
fn panel() -> ModelDocument {
    let mut doc = ModelDocument::new("cap");
    op(
        &mut doc,
        json!({"op":"patch","name":"cap","controls":[[[-1,1,0],[1,1,0]],[[-1,-1,0],[1,-1,0]]],"resolution":[10,10]}),
    )
    .unwrap();
    doc
}
#[test]
fn scalp_draw_and_fur_maps() {
    let mut doc = panel();
    op(
        &mut doc,
        json!({"op":"groom","name":"bangs","scalp":"cap","radius":0.05,"drawings":[
        {"frame":{"view":"front","tile_size":256},"points":[[96,59],[125,104],[165,155]],"lift":0.15}]}),
    )
    .unwrap();
    assert_eq!(doc.designs.grooms["bangs"].guides[0].len(), 3);
    assert!(doc.designs.grooms["bangs"].guides[0][2][2].abs() > 0.14);
    op(
        &mut doc,
        json!({"op":"groom","name":"velvet","scalp":"cap","cards":true,"steps":2,"radius":0.006,
        "fur":{"roots":200,"seed":45,"density_map":[[0,0,0,255,255]],"length":0.2,"length_map":[[128]]}}),
    )
    .unwrap();
    let m = &doc.part("velvet").unwrap().mesh;
    let roots = &m.vert_tags["roots"];
    assert!((90..200).contains(&roots.len()));
    let tree = TriBvh::build(&doc.part("cap").unwrap().mesh);
    for &id in roots {
        assert!(tree.closest_point(m.pos(id)).unwrap().uv.x > 0.49);
    }
    assert!(m.bounds().max.z.abs().max(m.bounds().min.z.abs()) < 0.103);
    let before = doc.to_json_string().unwrap();
    assert!(
        op(&mut doc, json!({"op":"edit_groom","part":"bangs","edits":[{"locks":[2],"split":true,"comb":[1,0,0]}]}))
            .is_err()
    );
    assert_eq!(before, doc.to_json_string().unwrap());
}
#[test]
fn tapered_lock_split_comb_lod_preserves_profile_and_silhouette() {
    let mut doc = ModelDocument::new("curl");
    op(&mut doc,json!({"op":"groom","name":"locks","guides":[[[-0.06,0.42,0],[0.06,0.2,0],[0.0,0,0],[-0.02,-0.3,0]]],
        "steps":7,"segments":16,"radius":0.066,"turns":1.5,"curl":0.106,"tolerance":0.0015,
        "profile":[{"at":0,"width":0.65,"flatness":0.38},{"at":0.38,"width":1.4,"flatness":0.5,"twist_deg":115,"exponent":4},
        {"at":0.8,"width":0.88,"flatness":0.34,"twist_deg":180},{"at":1,"width":0.01,"twist_deg":225}]})).unwrap();
    op(
        &mut doc,
        json!({"op":"edit_groom","part":"locks","edits":[{"locks":[0],"split":true,"comb":[0.25,0.016,0.1]},
        {"locks":[1],"comb":[0.04,0.01,-0.08],"start":0.44}]}),
    )
    .unwrap();
    let mut low = ModelDocument::from_json_str(&doc.to_json_string().unwrap()).unwrap();
    op(&mut low, json!({"op":"edit_groom","part":"locks","steps":1,"segments":8})).unwrap();
    let a = &doc.parts[0].mesh;
    let b = &low.parts[0].mesh;
    assert!(b.face_count() < a.face_count());
    assert!(b.face_tags.contains_key("lock_1"));
    let tree = TriBvh::build(b);
    let deviation = a.vert_ids().map(|id| tree.closest_point(a.pos(id)).unwrap().dist_sq.sqrt()).fold(0., f32::max);
    assert!(deviation < 0.012, "{deviation}");
    if let Some(dir) = std::env::var_os("ZENGINE_MODEL_PREVIEWS") {
        for (model, name) in [(&doc, "curl"), (&low, "curl-low")] {
            let opts: SheetOpts =
                serde_json::from_value(json!({"views":["front","persp"],"wireframe":false,"tile_size":384})).unwrap();
            let path = std::path::Path::new(&dir);
            render_document_sheet(model, &opts, &path.join(format!("{name}.png"))).unwrap();
            model.save_file(&path.join(format!("{name}.zmodel"))).unwrap();
        }
    }
}
#[test]
fn elastic_guides_keep_roots_and_separate_intersections() {
    let mut doc = ModelDocument::default();
    op(&mut doc,json!({"op":"groom","name":"fringe","guides":[[[-0.2,0.5,0],[0.2,-0.5,0]],[[0.2,0.5,0],[-0.2,-0.5,0]]],
        "steps":10,"segments":8,"radius":0.05,"tip":1,"flatness":1,"simulation":{"frames":12,"iterations":8,"wind":[1,0,0.9],"stiffness":0.02}})).unwrap();
    let mesh = &doc.parts[0].mesh;
    let ring = |id: u32| (0..8).fold(Vec3::ZERO, |p, k| p + mesh.pos(VertId(id + k))) / 8.;
    let root = ring(0);
    assert!((root - Vec3::new(-0.2, 0.5, 0.)).length() < 1e-5);
    // Each end cap adds a centre vertex.
    let gap = (ring(5 * 8 + 1) - ring(90 + 5 * 8 + 1)).length();
    assert!(gap >= 0.095, "gap {gap}");
}
