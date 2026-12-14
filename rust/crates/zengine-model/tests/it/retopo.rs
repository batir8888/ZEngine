use serde_json::{Value, json};
use zengine_math::Vec3;
use zengine_model::{
    ModelDocument, VertId,
    recipe::{execute_recipe, execute_step},
    select::connected_face_islands,
};
fn step(doc: &mut ModelDocument, json: Value) -> zengine_model::Result<usize> {
    let s = execute_step(doc, 0, &serde_json::from_value(json).unwrap())?;
    Ok(*s.details.get("faces").or_else(|| s.details.get("welded")).unwrap_or(&0))
}
fn plane() -> ModelDocument {
    let steps = json!([{"op":"patch","name":"Face","resolution":[16,16],"controls":[[[-1,1,0],[1,1,0]],[[-1,-1,0],[1,-1,0]]]},
        {"op":"bone_chain","names":["Head"],"points":[[0,0,0],[0,1,0]],"bind":"Face"},
        {"op":"screen_edit","part":"Face","frame":{"view":"front","tile_size":256},"stroke":{"points":[[128,125,0]],"radius":100},"depth":0.1,"morph":"Open"}]);
    execute_recipe(&serde_json::from_value(json!({"steps":steps})).unwrap()).unwrap().0
}
#[test]
fn locks_and_density_control_patch_sampling_and_stitch_preserves_uv_and_morphs() {
    let mut doc = plane();
    for (name, x) in [("A", -0.8), ("B", 0.)] {
        let controls = json!([[[x, 0.8, 0.02], [x + 0.8, 0.8, 0.02]], [[x, -0.8, 0.02], [x + 0.8, -0.8, 0.02]]]);
        step(
            &mut doc,
            json!({"op":"patch","name":name,"resolution":[8,8],"project":"Face","transfer":true,
            "controls":controls,"guides":{"pins":["start"],"density":[[3.,1.],[3.,1.]],"copy_uv":true}}),
        )
        .unwrap();
    }
    let a = &doc.parts[1].mesh;
    assert_eq!(a.vert_tags["pinned"].len(), 9);
    assert!((a.pos(VertId(0)).z - 0.02).abs() < 1e-6);
    assert!(a.pos(VertId(40)).z.abs() < 1e-6);
    assert!(a.pos(VertId(40)).x < -0.5);
    let joined=step(&mut doc,json!({"op":"stitch","name":"Low","a":["A","right"],"b":["B","left"],"max_distance":0.0001,"hide_sources":true})).unwrap();
    assert_eq!(joined, 9);
    let m = &doc.part("Low").unwrap().mesh;
    assert_eq!(m.vert_count(), 153);
    assert_eq!(connected_face_islands(m).len(), 1);
    assert!(m.vert_ids().all(|i| m.vert(i).unwrap().weights == [(0, 1.)]));
    assert_eq!(m.edge_tags["stitch"].len(), 8);
    assert!(m.edge_tags["stitch"].iter().all(|&id| m.edge_faces(id).len() == 2 && m.edge(id).unwrap().seam));
    assert!(m.morphs[0].deltas.len() > 40);
    for f in m.face_ids() {
        let f = m.face(f).unwrap();
        for (i, l) in f.verts.iter().zip(&f.loops) {
            let p = m.pos(*i);
            assert!(
                (p.x * 0.5 + 0.5 - l.uv.x).abs() < 0.0001 && (0.5 - p.y * 0.5 - l.uv.y).abs() < 0.0001,
                "{p:?} {l:?}"
            );
        }
    }
}
#[test]
fn symmetric_eyelids_lips_webs_and_joint_rings() {
    let mut doc = plane();
    for (kind, center) in [("eyelid", [0.45, 0.35, 0.]), ("lips", [0., -0.42, 0.]), ("web", [0.52, -0.35, 0.])] {
        let mirror = if kind == "eyelid" { Some("x") } else { None };
        step(
            &mut doc,
            json!({"op":"feature_loops","name":kind,"feature":kind,"center":center,
            "source":"Face","guides":{"mirror":mirror,"copy_uv":true}}),
        )
        .unwrap();
        let m = &doc.part(kind).unwrap().mesh;
        assert_eq!(m.describe().non_manifold_edges, 0);
        assert!(m.describe().quads > 0);
        if kind == "eyelid" {
            assert_eq!(connected_face_islands(m).len(), 2);
            for (&a, &b) in m.vert_tags["original"].iter().zip(&m.vert_tags["mirrored"]) {
                let p = m.pos(a);
                assert!((Vec3::new(-p.x, p.y, p.z) - m.pos(b)).length() < 1e-5);
            }
        }
    }
    step(
        &mut doc,
        json!({"op":"new_part","name":"Leg","primitive":{"kind":"cylinder","height":2.,"radius":0.24,"segments":32}}),
    )
    .unwrap();
    for kind in ["joint", "hem", "cord"] {
        step(
            &mut doc,
            json!({"op":"feature_loops","name":kind,"source":"Leg","feature":kind,"bone":"Head","width":0.2}),
        )
        .unwrap();
        let mesh = &doc.part(kind).unwrap().mesh;
        assert!(mesh.vert_tags["loop_0"].len() >= 8);
        assert!(mesh.vert_ids().all(|i| {
            let p = mesh.pos(i);
            (p.x.hypot(p.z) - 0.24).abs() < 0.002
        }));
    }
}
#[test]
fn rational_nonuniform_knots_reach_endpoints_and_shape_internal_spans() {
    let mut doc = ModelDocument::default();
    let mut op = json!({"op":"patch","name":"Nurbs","controls":[[[0,0,0],[1,1,0],[2,0,0]],[[0,0,1],[1,1,1],[2,0,1]]],
        "knots_u":[0,0,0.25,1,1],"knots_v":[0,0,1,1],"resolution":[4,2],"weights":[[1,2,1],[1,2,1]]});
    step(&mut doc, op.clone()).unwrap();
    let mesh = &doc.parts[0].mesh;
    assert_eq!(mesh.pos(VertId(1)), Vec3::new(1., 1., 0.));
    assert_eq!(mesh.pos(VertId(4)), Vec3::new(2., 0., 0.));
    assert!((mesh.pos(VertId(2)).y - 0.8).abs() < 1e-5);
    op["name"] = json!("Invalid");
    op["knots_u"] = json!([0, 0, 1, 0.5, 1]);
    assert!(step(&mut doc, op).is_err());
    assert_eq!(doc.parts.len(), 1);
}
