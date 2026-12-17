use serde_json::{Value, json};
use zengine_math::Vec3;
use zengine_model::{
    ModelDocument, ModelPart,
    check::{Severity, check_assembly},
    inspect::Inspect,
    measure::Measurement,
    primitives,
    recipe::execute_recipe,
};

fn blocks() -> ModelDocument {
    let mut doc = ModelDocument::new("Blocks");
    for name in ["Left", "Right"] {
        doc.parts.push(ModelPart::new(name, primitives::cube(Vec3::new(1., 1., 1.), Vec3::ZERO, 1)));
    }
    doc.parts[1].position.x = 2.;
    doc.parts[1].scale.z = 2.;
    doc
}

fn measure(doc: &ModelDocument, query: Value) -> f64 {
    let request: Measurement = serde_json::from_value(query).unwrap();
    request.run(doc, true).unwrap().value
}

#[test]
fn inspect_returns_recipe_ids_and_bounded_topology() {
    let doc = blocks();
    let opts: Inspect = serde_json::from_value(json!({"faces":{"ids":[0]},"limit":1})).unwrap();
    let report = opts.run(&doc, Some("Left")).unwrap();
    assert_eq!(report["faces"][0]["id"], 0);
    for list in [&report["faces"][0]["neighbors"], &report["vertices"], &report["edges"]] {
        assert_eq!(list.as_array().unwrap().len(), 4);
    }
    assert!(report["focus"]["operations"].as_array().unwrap().contains(&json!("loop_cut")));
    assert_eq!(report["focus"]["ring"].as_array().unwrap().len(), 4);
    let opts: Inspect = serde_json::from_value(json!({"offset":2,"limit":2})).unwrap();
    let page = opts.run(&doc, Some("Right")).unwrap();
    assert_eq!(page["matched"], 6);
    assert_eq!(page["next_offset"], 4);
    assert_eq!(page["faces"][0]["id"], 2);
    for bad in [json!({"edge":9999}), json!({"limit":0}), json!({"faces":{"ids":[999]}})] {
        assert!(serde_json::from_value::<Inspect>(bad).unwrap().run(&doc, Some("Left")).is_err());
    }
}

#[test]
fn readings_use_transforms_and_reject_undefined_geometry() {
    let mut doc = blocks();
    for (q, expected) in [
        (json!({"kind":"area","part":"Right"}), 10.),
        (json!({"kind":"area","part":"Right","faces":{"facing":"+X"}}), 2.),
        (json!({"kind":"thickness","part":"Right","faces":{"facing":"+Z"}}), 2.),
        (json!({"kind":"gap","part":"Left","other":"Right"}), 1.),
        (json!({"kind":"distance","points":[{"part":"Left"},{"part":"Right"}]}), 2.),
        (json!({"kind":"angle","points":[[1,0,0],[0,0,0],[0,1,0]]}), 90.),
        (json!({"kind":"radius","points":[[-1,0,0],[0,1,0],[1,0,0]]}), 1.),
        (json!({"kind":"volume","part":"Right"}), 2.),
        (json!({"kind":"symmetry","part":"Right","axis":"x","offset":2}), 0.),
        (json!({"kind":"symmetry","part":"Right","axis":"x","offset":2.1}), 0.2),
        (json!({"kind":"proportion","part":"Right","axes":["z","x"]}), 2.),
        (json!({"kind":"triangles","part":"Left"}), 12.),
    ] {
        let value = measure(&doc, q.clone());
        assert!((value - expected).abs() < 1e-5, "{q}: {value}");
    }
    doc.parts[1].position.x = 0.8;
    assert!(measure(&doc, json!({"kind":"gap","part":"Left","other":"Right"})) < 1e-6);
    doc.parts[0].mesh.remove_face(zengine_model::FaceId(0));
    for q in [
        json!({"kind":"radius","points":[[-1,0,0],[0,0,0],[1,0,0]]}),
        json!({"kind":"volume","part":"Left"}),
        json!({"kind":"distance","points":[{"part":"Left","vertex":999},[0,0,0]]}),
    ] {
        assert!(serde_json::from_value::<Measurement>(q).unwrap().run(&doc, true).is_err());
    }
}

#[test]
fn diff_and_preview_preserve_the_source_and_align_the_two_views() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("preview.png");
    let doc = blocks();
    let saved = doc.to_json_string().unwrap();
    let steps =
        serde_json::from_value::<Vec<_>>(json!([{"op":"move","part":"Left","verts":{},"offset":[0.25,0,0]}])).unwrap();
    let opts = serde_json::from_value(json!({"views":["front"],"wireframe":false,"tile_size":256})).unwrap();
    let preview = zengine_model::review::preview(&doc, &steps, &opts, &Default::default(), &path).unwrap();
    assert_eq!(preview["diff"]["parts"][0]["vertices"]["moved"], 8);
    assert_eq!(preview["diff"]["maximum"], 0.25);
    assert_eq!(preview["check"]["passed"], true);
    let image = image::open(&path).unwrap().to_rgb8();
    assert_eq!(image.dimensions(), (512, 320));
    let changed = (0..128).filter(|x| image.get_pixel(*x, 150) != image.get_pixel(*x + 256, 150)).count();
    assert!(changed > 15, "translation must be visible in a shared frame");
    let mut other = doc.clone();
    other.parts[0].position.x += 0.25;
    let report = zengine_model::review::diff(&doc, &other, &opts, Some(&path), None).unwrap();
    assert_eq!(report["maximum"], 0.25);
    assert_eq!(report["parts"][1]["status"], "unchanged_geometry");
    let heat = image::open(&path).unwrap().to_rgb8();
    assert!(heat.pixels().any(|p| p[0] > 140 && p[2] < 80));
    assert!(heat.pixels().any(|p| p[2] > 140 && p[0] < 80));
    other.parts[0].mesh = primitives::quadsphere(0.5, 2, Vec3::ZERO);
    other.parts.pop();
    let report = zengine_model::review::diff(&doc, &other, &opts, Some(&path), None).unwrap();
    assert_eq!(report["parts"][0]["same_topology"], false);
    assert_eq!(report["parts"][1]["status"], "removed");
    assert!(report["maximum"].as_f64().unwrap() > 0.1);
    assert!(
        zengine_model::review::preview(&doc, &steps, &opts, &Default::default(), &dir.path().join("source.zmodel"))
            .is_err()
    );
    assert_eq!(saved, doc.to_json_string().unwrap());
}

#[test]
fn bracket_alignment_is_independent_of_contact_warnings() {
    let recipe = serde_json::from_str(include_str!("../../../../../docs/modeling/bracket.json")).unwrap();
    let mut doc = execute_recipe(&recipe).unwrap().0;
    let query = json!({"kind":"coaxial","a":{"part":"Fastener"},"b":{"part":"Plate","cutter":0},"span_m":0.14});
    let opts =
        serde_json::from_value(json!({"conditions":[{"name":"screw seating","measure":query,"max":0.001}]})).unwrap();
    let report = check_assembly(&doc, &opts);
    assert!(report.passed, "{:?}", report.issues);
    assert!(report.issues.iter().any(|i| i.severity == Severity::Warn));
    doc.part_mut("Fastener").unwrap().position.x += 0.02;
    let mut doc = ModelDocument::from_json_str(&doc.to_json_string().unwrap()).unwrap();
    assert!((measure(&doc, query.clone()) - 0.02).abs() < 1e-6);
    let report = check_assembly(&doc, &opts);
    assert!(!report.passed);
    let issue = report.issues.iter().find(|i| i.code == "condition_coaxial").unwrap();
    assert_eq!(issue.locations.len(), 2);
    assert_eq!(issue.severity, Severity::Fail);
    doc.part_mut("Fastener").unwrap().position.x -= 0.02;
    let mesh = &mut doc.part_mut("Fastener").unwrap().mesh;
    for id in mesh.vert_ids().collect::<Vec<_>>() {
        mesh.vert_mut(id).unwrap().pos.x += 0.04;
    }
    assert!((measure(&doc, query.clone()) - 0.04).abs() < 1e-6);
    let mesh = &mut doc.part_mut("Fastener").unwrap().mesh;
    for id in mesh.vert_ids().collect::<Vec<_>>() {
        mesh.vert_mut(id).unwrap().pos.x -= 0.04;
    }
    doc.part_mut("Fastener").unwrap().rotation_deg.x += 5.;
    assert!(measure(&doc, query) > 0.005);
}
