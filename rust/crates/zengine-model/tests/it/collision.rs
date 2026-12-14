use serde_json::{Value, json};
use zengine_model::{
    ModelDocument, VertId,
    check::check_assembly,
    collision::Audit,
    recipe::{execute_recipe, execute_step},
};
fn model(steps: Value) -> ModelDocument {
    execute_recipe(&serde_json::from_value(json!({"steps":steps})).unwrap()).unwrap().0
}
fn plane(name: &str, x: f32, y: f32, z: f32) -> Value {
    json!({"op":"patch","name":name,"controls":[[[-x,y,z],[x,y,z]],[[-x,-y,z],[x,-y,z]]],"resolution":[1,1]})
}
#[test]
fn walk_reports_midstep_edge_crossing_and_respects_masks_and_exceptions() {
    // All eight endpoints miss the other surface. At rest AND at t=1 the
    // projections cross but the surfaces are a metre apart.
    let mut doc = model(json!([plane("Thigh",2.,0.07,-1.),plane("Skirt",0.07,2.,0.),
        {"op":"bone_chain","names":["Leg"],"points":[[0,0,0],[0,1,0]],"bind":"Thigh"},
        {"op":"motion_clip","name":"Walk","keys":[{"time":0},{"time":1,"translations":{"Leg":[0,0,2]}}]}]));
    for part in &mut doc.parts {
        let faces = part.mesh.face_ids().collect::<Vec<_>>();
        part.mesh.tag_faces("seam", &faces);
    }
    let mut options = json!({"clip":"Walk","fps":1,"layers":[{"part":"Thigh","layer":2,"mask":4},{"part":"Skirt","layer":4,"mask":2}]});
    let audit = |o: Value| serde_json::from_value::<Audit>(o).unwrap().run(&doc).unwrap();
    let result = audit(options.clone());
    assert_eq!(result.samples, 2);
    assert_eq!(result.total_events, 1);
    let e = &result.events[0];
    assert_eq!(e.name, "Walk");
    assert_eq!(e.parts, ["Thigh", "Skirt"]);
    assert!((e.time - 0.5).abs() < 0.00001, "{e:?}");
    assert!(e.location[0].abs() < 0.08 && e.location[1].abs() < 0.08 && e.depth > 0.99, "{e:?}");
    let report = check_assembly(&doc, &serde_json::from_value(json!({"closed":false,"motion":options})).unwrap());
    assert!(!report.passed);
    assert_eq!(report.contacts.unwrap().total_events, 1);
    options["layers"][1]["mask"] = json!(4);
    assert_eq!(audit(options.clone()).total_events, 0);
    options["layers"][1]["mask"] = json!(2);
    options["allow"] = json!([{"parts":["Skirt","Thigh"],"tags":["seam","seam"]}]);
    assert_eq!(audit(options).total_events, 0);
}

#[test]
fn cloth_keeps_long_edges_out_of_thin_sheet() {
    let mut doc = model(json!([plane("Outer", 2., 0.07, -0.1), plane("Lining", 0.07, 2., 0.)]));
    let op = serde_json::from_value(json!({"op":"drape","part":"Outer","colliders":["Lining"],"open":true,"gap":0.01,
        "gravity":[0,0,20],"frames":1,"dt":0.1,"iterations":8}))
    .unwrap();
    let r = execute_step(&mut doc, 0, &op).unwrap();
    assert!(r.details["surface_corrections"] > 0);
    let m = &doc.parts[0].mesh;
    let mid = m.vert_ids().map(|i| m.pos(i).z).sum::<f32>() / 4.;
    assert!(mid < -0.009, "{mid}");
}

#[test]
fn self_collision_separates_crossed_triangles_with_no_close_vertices() {
    let mut doc = model(json!([plane("Bow", 2., 0.07, 0.), plane("Inner", 0.07, 2., 0.001)]));
    let inner = doc.parts.pop().unwrap();
    doc.parts[0].mesh.append(&inner.mesh, 0);
    let r = execute_step(
        &mut doc,
        0,
        &serde_json::from_value(json!({"op":"separate","part":"Bow","self_gap":0.035,"iterations":8})).unwrap(),
    )
    .unwrap();
    assert!(r.details["surface_corrections"] > 0);
    let m = &doc.parts[0].mesh;
    let first = (0..4).map(|i| m.pos(VertId(i)).z).sum::<f32>() / 4.;
    let second = (4..8).map(|i| m.pos(VertId(i)).z).sum::<f32>() / 4.;
    assert!(second - first > 0.034, "{first}, {second}");
}

#[test]
fn permitted_contacts_and_silhouette_protection() {
    let mut doc = model(json!([plane("Cape", 1., 1., 0.05), plane("Torso", 2., 2., 0.)]));
    let r = execute_step(
        &mut doc,
        0,
        &serde_json::from_value(json!({"op":"separate","part":"Cape","colliders":["Torso"],"open":true,
        "allow":[{"collider":"Torso","tags":["*","*"]}]}))
        .unwrap(),
    )
    .unwrap();
    assert_eq!(r.details["moved"], 0);
    let before = doc.parts[0].mesh.pos(VertId(0));
    execute_step(
        &mut doc,
        0,
        &serde_json::from_value(json!({"op":"drape","part":"Cape","colliders":["Torso"],"open":true,
        "preserve":["front"],"gravity":[5,-9.8,0],"frames":4}))
        .unwrap(),
    )
    .unwrap();
    let after = doc.parts[0].mesh.pos(VertId(0));
    assert_eq!(before.x, after.x);
    assert_eq!(before.y, after.y);
    assert!(after.z < 0.);
}

#[test]
fn detects_full_containment_and_reports_independent_pose_names() {
    let doc = model(json!([{"op":"new_part","name":"Body","primitive":{"kind":"cube"}},plane("lining",0.1,0.1,0.)]));
    let audit: Audit = serde_json::from_value(
        json!({"poses":{"Bend":{},"Straight":{}},"layers":[{"part":"Body","solid":true},{"part":"lining"}]}),
    )
    .unwrap();
    let r = audit.run(&doc).unwrap();
    assert_eq!(r.total_events, 2);
    assert_eq!(r.events[1].name, "Straight");
    assert!((r.deepest - 0.4).abs() < 0.0001);
}
