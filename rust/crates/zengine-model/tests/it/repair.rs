use serde_json::{Value, json};
use zengine_math::Vec3;
use zengine_model::{
    FaceId, ModelDocument, VertId,
    check::check_mesh,
    explain::Explain,
    inspect::Inspect,
    ops, primitives,
    recipe::{execute_recipe, execute_step},
    select::{select_edges, select_faces, select_verts},
};

fn block() -> ModelDocument {
    let recipe = serde_json::from_value(
        json!({"steps":[{"op":"new_part","name":"Block","primitive":{"kind":"cube","size":[1,1,1]}}]}),
    )
    .unwrap();
    execute_recipe(&recipe).unwrap().0
}

fn step(doc: &mut ModelDocument, v: Value) -> zengine_model::Result<()> {
    let op = serde_json::from_value(v).unwrap();
    let r = execute_step(doc, 0, &op)?;
    doc.recipe.as_mut().unwrap().steps.push(op);
    assert!(!r.op.is_empty());
    Ok(())
}

#[test]
fn local_repairs_recheck_winding_and_close_only_one_bounded_hole() {
    let mut doc = block();
    doc.parts[0].mesh.flip_face(FaceId(0));
    let before = doc.to_json_string().unwrap();
    assert!(step(&mut doc, json!({"op":"repair","fix":"winding","part":"Block","faces":{"ids":[1]}})).is_err());
    assert_eq!(doc.to_json_string().unwrap(), before);
    step(&mut doc, json!({"op":"repair","fix":"winding","part":"Block","faces":{"ids":[0]}})).unwrap();
    assert!(check_mesh(&doc.parts[0].mesh, &Default::default()).passed);
    let mut doc = block();
    step(&mut doc, json!({"op":"delete_faces","part":"Block","faces":{"facing":"+Y"}})).unwrap();
    let before = doc.to_json_string().unwrap();
    for r in [0., 0.1] {
        assert!(
            step(&mut doc, json!({"op":"repair","fix":"hole","part":"Block","near":[0,0.5,0],"radius":r})).is_err()
        );
        assert_eq!(doc.to_json_string().unwrap(), before);
    }
    let mut two = doc.clone();
    step(&mut two, json!({"op":"delete_faces","part":"Block","faces":{"facing":"-Y"}})).unwrap();
    assert!(step(&mut two, json!({"op":"repair","fix":"hole","part":"Block","near":[0,0,0],"radius":2})).is_err());
    step(&mut two, json!({"op":"repair","fix":"hole","part":"Block","near":[0,0.5,0],"radius":0.8})).unwrap();
    assert_eq!(two.parts[0].mesh.describe().boundary_edges, 4);
    step(&mut doc, json!({"op":"repair","fix":"hole","part":"Block","near":[0,0.5,0],"radius":0.8})).unwrap();
    let m = &doc.parts[0].mesh;
    assert_eq!(m.face_tags["repair_cap"].len(), 1);
    assert!(check_mesh(m, &Default::default()).passed);
    let explain: Explain = serde_json::from_value(json!({"part":"Block","issue":"holes"})).unwrap();
    let trace = explain.run(&doc).unwrap();
    assert_eq!(trace["changes"][0]["op"], "delete_faces");
    assert_eq!(trace["changes"][1]["op"], "repair");
    assert_eq!(trace["matches_recipe"], true);
}

#[test]
fn replay_traces_geometry_and_identifies_unrecorded_changes() {
    let mut doc = block();
    step(&mut doc, json!({"op":"set_smooth","part":"Block","faces":{"ids":[0]},"smooth":true})).unwrap();
    let mut doc = ModelDocument::from_json_str(&doc.to_json_string().unwrap()).unwrap();
    let opts: Explain = serde_json::from_value(json!({"part":"Block","face":0})).unwrap();
    let trace = opts.run(&doc).unwrap();
    assert_eq!(trace["changes"][0]["op"], "new_part");
    assert_eq!(trace["changes"][1]["op"], "set_smooth");
    assert_eq!(trace["matches_recipe"], true);
    let opts: Explain = serde_json::from_value(json!({"part":"Block"})).unwrap();
    assert_eq!(opts.run(&doc).unwrap()["matches_recipe"], true);
    doc.parts[0].position.x += 0.1;
    assert_eq!(opts.run(&doc).unwrap()["matches_recipe"], false);
    doc.recipe = None;
    assert!(opts.run(&doc).is_err());
}

#[test]
fn references_survive_subdivision_and_reload_and_reject_ambiguous_or_lost_matches() {
    let mut doc = block();
    let info = Inspect::default().run(&doc, Some("Block")).unwrap();
    let query = |key: &str| json!({"reference":info[key][0]["reference"]});
    let face = serde_json::from_value(query("faces")).unwrap();
    let edge = serde_json::from_value(query("edges")).unwrap();
    let vertex = serde_json::from_value(query("vertices")).unwrap();
    let m = &mut doc.parts[0].mesh;
    assert_eq!(select_faces(m, &face).unwrap(), vec![FaceId(0)]);
    let pos = m.pos(select_verts(m, &vertex).unwrap()[0]);
    let edges = select_edges(m, &edge).unwrap();
    assert_eq!(edges.len(), 1);
    let before = m.edge_length(edges[0]);
    let ids = m.face_ids().collect::<Vec<_>>();
    ops::subdivide_faces(m, &ids, 1).unwrap();
    let mut doc = ModelDocument::from_json_str(&doc.to_json_string().unwrap()).unwrap();
    let m = &mut doc.parts[0].mesh;
    assert_eq!(select_faces(m, &face).unwrap().len(), 1);
    assert_eq!(select_edges(m, &edge).unwrap().len(), 1);
    assert!((m.edge_length(select_edges(m, &edge).unwrap()[0]) - before * 0.5).abs() < 1e-6);
    let vert = select_verts(m, &vertex).unwrap()[0];
    assert_eq!(m.pos(vert), pos);
    let second = m.add_vert(pos);
    assert!(select_verts(m, &vertex).unwrap_err().message.contains("ambiguous"));
    m.remove_vert(second);
    m.vert_mut(vert).unwrap().pos.x += 0.1;
    assert!(select_verts(m, &vertex).unwrap_err().message.contains("lost"));
    m.vert_mut(vert).unwrap().pos = pos;
    m.append(&primitives::cube(Vec3::ONE, Vec3::ZERO, 1), 0);
    assert!(select_faces(m, &face).unwrap_err().message.contains("ambiguous"));
    assert!(select_edges(m, &edge).unwrap_err().message.contains("ambiguous"));
}

#[test]
fn unique_vertex_tag_follows_a_move() {
    let mut doc = block();
    doc.parts[0].mesh.tag_verts("pivot", &[VertId(0)]);
    let info = Inspect::default().run(&doc, Some("Block")).unwrap();
    let reference = &info["vertices"][0]["reference"];
    assert_eq!(reference["tag"], "pivot");
    let query = serde_json::from_value(json!({"reference":reference})).unwrap();
    doc.parts[0].mesh.vert_mut(VertId(0)).unwrap().pos.x += 5.;
    assert_eq!(select_verts(&doc.parts[0].mesh, &query).unwrap(), vec![VertId(0)]);
}
