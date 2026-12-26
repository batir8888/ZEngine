use serde_json::{Value, json};
use zengine_math::Vec3;
use zengine_model::{
    ModelDocument,
    assembly::{self, BeforeEdit},
    check::{CheckOpts, check_assembly},
    glb::export_glb_bytes,
    measure::Measurement,
    recipe::{Recipe, StepReport, execute_recipe, execute_step, execute_with_history},
    schema::validate,
};

fn op(doc: &mut ModelDocument, raw: Value) -> zengine_model::Result<StepReport> {
    execute_step(doc, 0, &serde_json::from_value(raw).unwrap())
}
fn make(steps: Value) -> ModelDocument {
    execute_recipe(&serde_json::from_value(json!({"steps":steps})).unwrap()).unwrap().0
}

fn measure(doc: &ModelDocument, request: Value) -> f64 {
    let test: Measurement = serde_json::from_value(request).unwrap();
    test.run(doc, true).unwrap().value
}

fn bracket() -> Recipe {
    serde_json::from_str(include_str!("../../../../../docs/modeling/bracket-assembly.json")).unwrap()
}

fn aligned(doc: &ModelDocument, x: f32) {
    let plate = &doc.part("Plate").unwrap().mesh;
    assert_eq!(plate.describe().boundary_edges, 0);
    assert_eq!(plate.describe().non_manifold_edges, 0);
    for (i, screw, seat, expected) in [(0, "Fastener", "Seat", x), (1, "LongFastener", "SecondSeat", 0.248)] {
        for name in [screw, seat] {
            let error =
                measure(doc, json!({"kind":"coaxial","a":{"part":name},"b":{"part":"Plate","cutter":i},"span_m":0.2}));
            assert!(error < 1e-6, "{name} offset {error}");
            let part = doc.part(name).unwrap();
            assert!((part.position.x - expected).abs() < 1e-6 && (part.position.y - 0.017).abs() < 1e-6);
            assert!((part.rotation_quat().rotate(Vec3::UP) + Vec3::FORWARD).length() < 1e-5);
        }
    }
    let report = check_assembly(doc, &CheckOpts::default());
    assert!(report.passed, "{:?}", report.issues);
}

#[test]
fn bracket_edit_after_reload_moves_only_the_affected_stack_and_mates() {
    let mut recipe = bracket();
    let base = execute_recipe(&recipe).unwrap().0;
    aligned(&base, -0.248);
    let mut doc = ModelDocument::from_json_str(&base.to_json_string().unwrap()).unwrap();
    let change = json!({"op":"parameters","values":{"left":"-228 mm"}});
    let report = op(&mut doc, change.clone()).unwrap();
    assert_eq!(report.updated_parts, ["Plate", "Fastener", "Seat"]);
    aligned(&doc, -0.228);
    assert!(
        (doc.part("LongFastener").unwrap().position.z - doc.part("Fastener").unwrap().position.z - 0.01).abs() < 1e-6
    );
    let mesh = &doc.part("LongFastener").unwrap().mesh;
    assert!(mesh.face_ids().all(|id| mesh.face(id).unwrap().material == 2));
    recipe.steps.push(serde_json::from_value(change.clone()).unwrap());
    assert!(export_glb_bytes(&doc).unwrap() == export_glb_bytes(&execute_recipe(&recipe).unwrap().0).unwrap());
    assert!(op(&mut doc, change).unwrap().updated_parts.is_empty());
    let info = assembly::describe(&doc).unwrap();
    assert_eq!(info["dependencies"]["Plate"], json!(["Blank", "Punch"]));
    assert_eq!(info["parameters"]["hole"]["unit"], "m");
    assert_eq!(info["parameters"]["left"]["value"], -0.228);
    let axes = measure(&doc, json!({"kind":"coaxial","a":{"mount":"LeftHole"},"b":{"mount":"ShaftA"}}));
    assert!(axes < 1e-6);
    let distance = measure(&doc, json!({"kind":"distance","points":[{"mount":"LeftHole"},{"mount":"RightHole"}]}));
    assert!((distance - 0.476).abs() < 1e-6);
    let report = op(&mut doc, json!({"op":"parameters","values":{"gauge":"72 mm"}})).unwrap();
    assert!(report.updated_parts.iter().any(|name| name == "Blank"));
    aligned(&doc, -0.228);
    assert!((doc.part("Seat").unwrap().position.z + 0.0365).abs() < 1e-6);
}

#[test]
fn assembly_replays_after_undo_and_bad_constraints_leave_no_partial_state() {
    let mut recipe = bracket();
    recipe.steps.push(serde_json::from_value(json!({"op":"parameters","values":{"left":"-228 mm"}})).unwrap());
    let doc = execute_with_history(&recipe, true).unwrap().0;
    let mut doc = ModelDocument::from_json_str(&doc.to_json_string().unwrap()).unwrap();
    doc.navigate("undo", None, None).unwrap();
    aligned(&doc, -0.248);
    doc.navigate("redo", None, None).unwrap();
    aligned(&doc, -0.228);
    let before = doc.to_json_string().unwrap();
    for invalid in [
        json!({"op":"parameters","values":{"shaft":"-120 mm"}}),
        json!({"op":"parameters","values":{"length":"gauge","gauge":"length"}}),
        json!({"op":"parameters","values":{"left":"17 deg"}}),
        json!({"op":"parameters","values":{"left":"rise/0"}}),
        json!({"op":"parameters","values":{"left":"unknown * 3"}}),
        json!({"op":"parameters","values":{"left":"45 mm + 1 rad"}}),
        json!({"op":"parameters","values":{"left":"1.5 furlong"}}),
        json!({"op":"define","name":"Other","generator":{"op":"new_part","primitive":{"kind":"cube","szie":[1,1,1]}}}),
        json!({"op":"instance","name":"LongFastener","source":"LongFastener"}),
        json!({"op":"mate","name":"loop","moving":"LeftHole","target":"ShaftA","kind":"point"}),
        json!({"op":"mate","name":"impossible","moving":"ShaftA","target":"RightHole","kind":"coaxial","flip":true}),
        json!({"op":"mount","name":"bad","part":"Plate","at":{"kind":"face","faces":{}}}),
        json!({"op":"mount","name":"bad","part":"Plate","at":{"kind":"cutter","cutter":8}}),
    ] {
        assert!(op(&mut doc, invalid.clone()).is_err(), "unexpected success {invalid}");
        assert!(doc.to_json_string().unwrap() == before, "partial change from {invalid}");
    }
}

#[test]
fn formula_order_local_overrides_and_master_edits_are_independent() {
    let raw = json!({"steps":[
        {"op":"parameters","values":{"width":"min(2 * radius, 4 in)","height":"sqrt(25 mm * 100 mm)","count":"1+2*3",
            "ratio":"abs(cos(180 deg))","radius":"40 mm","angle":"1.5707963267948966 rad"}},
        {"op":"define","name":"Master","generator":{"op":"new_part","primitive":{"kind":"cube","size":["=width","=height","=1 ft * ratio"],
            "subdivisions":"=count"},"rotation_deg":[0,"=angle",0]}},
        {"op":"instance","name":"Narrow","source":"Master","parameters":{"radius":"radius / 2"},"position":[1,0,0]},
        {"op":"instance","name":"Twin","source":"Master","position":[2,0,0]}
    ]});
    let preflight = validate(&raw);
    assert_eq!(preflight["passed"], true, "{preflight}");
    let mut doc = make(raw["steps"].clone());
    let dim = |doc: &ModelDocument, name: &str| doc.part(name).unwrap().mesh.describe().dimensions;
    let [x, y, z] = dim(&doc, "Master");
    assert!((x - 0.08).abs() < 1e-6 && (y - 0.05).abs() < 1e-6 && (z - 0.3048).abs() < 1e-6);
    assert_eq!(doc.part("Master").unwrap().rotation_deg.y, 90.);
    assert_eq!(doc.part("Master").unwrap().mesh.face_count(), 6 * 7 * 7);
    assert!((dim(&doc, "Narrow")[0] - 0.04).abs() < 1e-6);
    op(&mut doc, json!({"op":"parameters","values":{"radius":"100 mm"}})).unwrap();
    assert!((dim(&doc, "Master")[0] - 0.1016).abs() < 1e-6);
    assert!((dim(&doc, "Narrow")[0] - 0.1).abs() < 1e-6);
    assert_eq!(dim(&doc, "Twin"), dim(&doc, "Master"));
    op(&mut doc, json!({"op":"detach","part":"Narrow"})).unwrap();
    op(&mut doc, json!({"op":"parameters","values":{"radius":"10 mm"}})).unwrap();
    assert!((dim(&doc, "Narrow")[0] - 0.1).abs() < 1e-6);
    assert_eq!(dim(&doc, "Twin"), dim(&doc, "Master"));
    let old = BeforeEdit::capture(&doc);
    let mesh = &mut doc.part_mut("Master").unwrap().mesh;
    mesh.vert_mut(zengine_model::VertId(0)).unwrap().pos.x -= 0.12;
    old.propagate(&mut doc).unwrap();
    assert_eq!(dim(&doc, "Twin"), dim(&doc, "Master"));
    assert!(
        op(&mut doc, json!({"op":"parameters","values":{"radius":"11 mm"}}))
            .unwrap_err()
            .message
            .contains("direct edits")
    );
}

#[test]
fn semantic_edits_replay_once_on_new_topology_and_propagate_to_instances() {
    let doc = make(json!([
        {"op":"parameters","values":{"cuts":"1"}},
        {"op":"define","name":"Panel","generator":{"op":"new_part","primitive":{"kind":"cube","size":[1,1,1],"subdivisions":"=cuts"}}},
        {"op":"instance","name":"Twin","source":"Panel"},
        {"op":"tag_verts","part":"Panel","tag":"top","query":{"extreme":"+Y"}},
        {"op":"move","part":"Panel","verts":{"tag":"top"},"offset":[0,0.2,0]}
    ]));
    let mut doc = ModelDocument::from_json_str(&doc.to_json_string().unwrap()).unwrap();
    for count in [2, 3] {
        op(&mut doc, json!({"op":"parameters","values":{"cuts":count.to_string()}})).unwrap();
        for name in ["Panel", "Twin"] {
            let mesh = &doc.part(name).unwrap().mesh;
            assert_eq!(mesh.vert_tags["top"].len(), (count + 1) * (count + 1));
            assert!((mesh.describe().dimensions[1] - 1.2).abs() < 1e-5);
        }
    }
    op(&mut doc, json!({"op":"detach","part":"Panel"})).unwrap();
    assert!(assembly::describe(&doc).unwrap()["edits"].get("Panel").is_none());
}

#[test]
fn failed_replay_is_atomic_and_index_based_edits_are_protected() {
    let mut doc = make(json!([
        {"op":"parameters","values":{"cuts":"1"}},
        {"op":"define","name":"Panel","generator":{"op":"new_part","primitive":{"kind":"cube","size":[1,1,1],"subdivisions":"=cuts"}}},
        {"op":"move","part":"Panel","verts":{"extreme":"+Y","expect":4},"offset":[0,0.2,0]}
    ]));
    let before = doc.to_json_string().unwrap();
    let rebuild = json!({"op":"parameters","values":{"cuts":"2"}});
    assert!(op(&mut doc, rebuild.clone()).unwrap_err().message.contains("replaying"));
    assert_eq!(doc.to_json_string().unwrap(), before);
    op(&mut doc, json!({"op":"move","part":"Panel","verts":{"ids":[0]},"offset":[0,0.1,0]})).unwrap();
    assert!(op(&mut doc, rebuild).unwrap_err().message.contains("direct edits"));
}

fn point(doc: &ModelDocument, id: &str, label: &str) -> Vec3 {
    let data = assembly::describe(doc).unwrap();
    let value = &data["mounts"][id][label];
    Vec3::new(value[0].as_f64().unwrap() as f32, value[1].as_f64().unwrap() as f32, value[2].as_f64().unwrap() as f32)
}

fn blocks() -> ModelDocument {
    make(json!([
        {"op":"new_part","name":"Base","primitive":{"kind":"cube","size":[4,1,4]}},
        {"op":"new_part","name":"Follower","primitive":{"kind":"cube","size":[0.5,0.5,0.5]},
            "rotation_deg":[14,28,12],"position":[0.1,2.4,-0.1]},
        {"op":"mount","name":"Top","part":"Base","at":{"kind":"face","faces":{"facing":"+Y","expect":1}},"up":"+Z"},
        {"op":"mount","name":"Bottom","part":"Follower","at":{"kind":"face","faces":{"facing":"-Y","expect":1}},"up":"+Z"},
        {"op":"mount","name":"Pin","part":"Follower","at":{"kind":"vertex","verts":{"ids":[0]},"axis":"-X"}},
        {"op":"mount","name":"Edge","part":"Base","at":{"kind":"edge","edges":{"ids":[0]}}}
    ]))
}

#[test]
fn frame_mates_match_axes_and_face_centers_and_keep_a_signed_gap() {
    let mut doc = blocks();
    let rotated =
        json!({"op":"mate","name":"Plane","target":"Top","moving":"Bottom","kind":"frame","flip":true,"gap":"3 mm"});
    op(&mut doc, rotated).unwrap();
    assert!((point(&doc, "Bottom", "origin") - Vec3::new(0., 0.503, 0.)).length() < 1e-6);
    assert!((point(&doc, "Bottom", "y") - point(&doc, "Top", "y")).length() < 1e-5);
    assert!((point(&doc, "Bottom", "z") + Vec3::UP).length() < 1e-5);
    assert!((measure(&doc, json!({"kind":"gap","part":"Base","other":"Follower"})) - 0.003).abs() < 2e-6);
    op(&mut doc, json!({"op":"unmate","name":"Plane"})).unwrap();
    op(&mut doc, json!({"op":"mate","name":"Snap","target":"Edge","moving":"Pin","kind":"point"})).unwrap();
    assert!((point(&doc, "Pin", "origin") - point(&doc, "Edge", "origin")).length() < 1e-6);
}

#[test]
fn plane_parallel_and_tangent_leave_free_directions_unconstrained() {
    let mut doc = blocks();
    let initial = point(&doc, "Bottom", "origin");
    op(&mut doc, json!({"op":"mate","name":"Align","target":"Top","moving":"Bottom","kind":"parallel","flip":true}))
        .unwrap();
    assert!((initial - point(&doc, "Bottom", "origin")).length() < 1e-6);
    op(&mut doc, json!({"op":"mate","name":"Seat","target":"Top","moving":"Bottom","kind":"gap","gap":"1 cm"}))
        .unwrap();
    let current = point(&doc, "Bottom", "origin");
    assert!(
        (initial.x - current.x).abs() < 1e-6 && (initial.z - current.z).abs() < 1e-6 && (current.y - 0.51).abs() < 1e-6
    );
    let mut doc = blocks();
    op(&mut doc, json!({"op":"mate","name":"Seat","target":"Top","moving":"Bottom","kind":"plane","flip":true}))
        .unwrap();
    assert!((point(&doc, "Bottom", "origin").y - 0.5).abs() < 1e-6);
    let mut doc = blocks();
    let rot = doc.part("Follower").unwrap().rotation_deg;
    op(&mut doc, json!({"op":"mate","name":"Rest","target":"Top","moving":"Bottom","kind":"tangent"})).unwrap();
    assert_eq!(doc.part("Follower").unwrap().rotation_deg, rot);
    let part = doc.part("Follower").unwrap();
    let min = part
        .mesh
        .vert_ids()
        .map(|i| (part.rotation_quat().rotate(part.mesh.pos(i)) + part.position).y)
        .reduce(f32::min)
        .unwrap();
    assert!((min - 0.5).abs() < 1e-6);
}

#[test]
fn surface_tangent_uses_the_evaluated_mesh_and_rejects_missed_targets() {
    let mut doc = blocks();
    op(&mut doc, json!({"op":"mount","name":"Axis","part":"Base","at":{"kind":"local","axis":"+Y"}})).unwrap();
    let seat =
        json!({"op":"mate","name":"Contact","target":"Axis","moving":"Bottom","kind":"surface_tangent","gap":"2 mm"});
    op(&mut doc, seat.clone()).unwrap();
    assert!((measure(&doc, json!({"kind":"gap","part":"Base","other":"Follower"})) - 0.002).abs() < 4e-6);
    op(&mut doc, json!({"op":"unmate","name":"Contact"})).unwrap();
    doc.part_mut("Follower").unwrap().position.x += 8.;
    assert!(op(&mut doc, seat).unwrap_err().message.contains("misses"));
}

#[test]
fn nested_parent_placement_and_ordinary_stack_edits_propagate() {
    let doc = make(json!([
        {"op":"new_part","name":"Parent","primitive":{"kind":"cube"},"position":[0.25,0.5,1],"rotation_deg":[15,-44,5],"scale":[2,2,2]},
        {"op":"new_part","name":"Base","primitive":{"kind":"cube"},"position":[0,0.1,0],"rotation_deg":[-18,24,7]},
        {"op":"new_part","name":"Child","primitive":{"kind":"cube"},"parent":"Parent","position":[0.02,0.03,0.04]},
        {"op":"mount","name":"Slot","part":"Base","at":{"kind":"local","origin":[0.1,0.2,0.3],"axis":"+Z"}},
        {"op":"mount","name":"Tenon","part":"Child","at":{"kind":"local","origin":[0.01,0.02,0.03],"axis":"+X"}},
        {"op":"mate","kind":"frame","name":"Match","target":"Slot","moving":"Tenon"}
    ]));
    for field in ["origin", "x", "y", "z"] {
        assert!((point(&doc, "Slot", field) - point(&doc, "Tenon", field)).length() < 1e-5);
    }
    let raw: Recipe = serde_json::from_str(include_str!("../../../../../docs/modeling/bracket.json")).unwrap();
    let mut doc = execute_recipe(&raw).unwrap().0;
    let report = op(&mut doc, json!({"op":"adjust_sketch","part":"Blank","dimensions":{"gauge":0.072}})).unwrap();
    assert_eq!(report.updated_parts, ["Plate"]);
    let z = doc.part("Plate").unwrap().mesh.describe().dimensions[2];
    assert!((z - 0.072).abs() < 1e-5);
}

#[test]
fn distance_colors_stop_at_the_hole_even_across_long_csg_triangles() {
    let original = execute_recipe(&bracket()).unwrap().0;
    let mut edited = original.clone();
    op(&mut edited, json!({"op":"parameters","values":{"left":"-228 mm"}})).unwrap();
    let options = serde_json::from_value(json!({"views":["front"],"tile_size":480,"wireframe":false})).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("assembly.png");
    zengine_model::review::diff(&original, &edited, &options, Some(&path), Some(0.02)).unwrap();
    let picture = image::open(path).unwrap().to_rgb8();
    // In this framing both footprints are hidden by the left washer.
    for (offset, center) in [(0, 120.), (480, 130.)] {
        let mut moved = 0;
        for x in 44..436 {
            for y in 175..369 {
                let p = picture.get_pixel(offset + x, y);
                if p[0] > 80 || p[1] > 75 {
                    assert!((x as f32 - center).hypot(y as f32 - 264.) < 54., "false displacement at {x},{y}");
                    moved += 1;
                }
            }
        }
        assert!(moved > 6000, "missing displacement");
    }
}
