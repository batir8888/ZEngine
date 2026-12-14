use serde_json::{Value, json};
use zengine_math::Vec3;
use zengine_model::{ModelDocument, ModelPart, MorphTarget, VertId, multires, primitives, recipe::execute_step};

fn panel(n: u32) -> ModelDocument {
    let mut doc = ModelDocument::new("Patch");
    doc.parts.push(ModelPart::new("Clay", primitives::plane(2., 2., n, n, Vec3::ZERO)));
    doc
}
fn op(doc: &mut ModelDocument, json: Value) -> zengine_model::Result<usize> {
    let rep = execute_step(doc, 0, &serde_json::from_value(json).unwrap())?;
    Ok(rep.details.get("moved").copied().unwrap_or_default())
}
#[test]
fn local_refinement_interpolates_deformation_and_preserves_cut_edges() {
    let mut doc = panel(8);
    let m = &mut doc.parts[0].mesh;
    let ids = m.vert_ids().collect::<Vec<_>>();
    m.morphs.push(MorphTarget {
        name: "Lift".to_string(),
        deltas: ids.iter().map(|&id| (id, Vec3::UP * 0.1)).collect(),
        ..Default::default()
    });
    for &id in &ids {
        m.vert_mut(id).unwrap().weights = vec![(0, 1.)];
    }
    let edge = m.edge_between(VertId(40), VertId(41)).unwrap();
    m.edge_mut(edge).unwrap().seam = true;
    m.edge_mut(edge).unwrap().crease = 0.8;
    m.tag_edges("crease", &[edge]);
    let far = m.pos(VertId(0));
    let before = m.face_count();
    assert!(
        op(
            &mut doc,
            json!({"op":"sculpt","brush":"detail","points":[[0,0,0]],"radius":0.24,
        "max_edge":0.048,"alpha":"ring","height":0.02})
        )
        .unwrap()
            > 5
    );
    let m = &doc.parts[0].mesh;
    assert!(m.face_count() > before && m.face_count() < before * 64);
    assert_eq!(m.pos(VertId(0)), far);
    assert_eq!(m.vert_faces(VertId(0)).len(), 1);
    assert_eq!(m.describe().non_manifold_edges, 0);
    assert_eq!(m.vert_count(), m.morphs[0].deltas.len());
    assert!(m.vert_ids().all(|i| m.vert(i).unwrap().weights == [(0, 1.)]));
    assert!(m.edge_tags["crease"].len() >= 4);
    for &e in &m.edge_tags["crease"] {
        assert!(m.edge(e).unwrap().seam);
        assert_eq!(m.edge(e).unwrap().crease, 0.8);
    }
    assert!(m.face_ids().all(|f| m.face(f).unwrap().loops.iter().any(|l| l.uv.x != 0.)));
}

#[test]
fn named_layers_share_one_frame_and_restore_independently() {
    let mut doc = panel(4);
    let dab = |name: &str, height: f32| {
        json!({"op":"multires","levels":2,"level":1,"layer":name,
        "sculpt":{"brush":"detail","points":[[0,0,0]],"radius":0.38,"height":height,
        "alpha":[[0,0,0],[0,255,0],[0,0,0]]}})
    };
    op(&mut doc, dab("A", 0.15)).unwrap();
    op(&mut doc, dab("B", -0.08)).unwrap();
    let height = |d: &ModelDocument| {
        let p = &d.parts[0];
        let m = multires::stack(p).unwrap().evaluate(&p.mesh, 1).unwrap();
        m.pos(VertId(12)).y
    };
    assert!((height(&doc) - 0.07).abs() < 1e-5);
    let mut restored = ModelDocument::from_json_str(&doc.to_json_string().unwrap()).unwrap();
    op(&mut restored, json!({"op":"multires","level":1,"layer":"B","weight":0.25})).unwrap();
    assert!((height(&restored) - 0.13).abs() < 1e-5);
    op(&mut restored, json!({"op":"multires","level":1,"layer":"A","clear_level":true})).unwrap();
    assert!((height(&restored) + 0.02).abs() < 1e-5);
    let saved = restored.to_json_string().unwrap();
    assert!(
        op(&mut restored, json!({"op":"sculpt","brush":"detail","radius":0.2,"points":[[0,0,0]],"max_edge":0.02}))
            .is_err()
    );
    assert_eq!(saved, restored.to_json_string().unwrap());
}
#[test]
fn curvature_and_clip_planes_produce_hard_facets() {
    let mut doc = ModelDocument::default();
    doc.parts.push(ModelPart::new("Rock", primitives::cube(Vec3::ONE, Vec3::ZERO, 6)));
    op(&mut doc, json!({"op":"curvature_mask","part":"Rock","tag":"ridge","range":[0.05,1]})).unwrap();
    let m = &doc.parts[0].mesh;
    let n = m.vert_tags["ridge"].len();
    assert!(n > 0 && n < m.vert_count());
    op(
        &mut doc,
        json!({"op":"sculpt","brush":"detail","radius":2.,"points":[[0,0,0]],"hardness":1,
        "planes":[{"point":[0.4,0,0],"normal":[1,0,0]},{"point":[0,0.35,0],"normal":[0,1,0]}]}),
    )
    .unwrap();
    let b = doc.parts[0].mesh.bounds();
    assert!((b.max.x - 0.4).abs() < 1e-5 && (b.max.y - 0.35).abs() < 1e-5);
}
#[test]
fn alpha_library_and_stabilizer_are_deterministic() {
    for name in ["pores", "weave", "flutes", "scales", "star", "ring"] {
        let mut doc = panel(40);
        let mut args = json!({"op":"sculpt","brush":"detail","points":[[-0.5,0,0],[0,0,0.6],[0.5,0,0]],
            "radius":0.28,"height":0.03,"alpha":name,"angle_deg":13,"spacing":0.16,"stabilize":1});
        let mut raw = doc.clone();
        let count = op(&mut doc, args.clone()).unwrap();
        assert!(count > 2);
        args["stabilize"] = json!(0);
        op(&mut raw, args).unwrap();
        assert_ne!(doc.to_json_string().unwrap(), raw.to_json_string().unwrap());
    }
}
