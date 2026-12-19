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

#[test]
fn local_multires_subdivides_region_without_cracks_or_t_junctions() {
    let mut doc = ModelDocument::new("Head");
    let mut mesh = primitives::cube(Vec3::new(2.0, 2.0, 2.0), Vec3::ZERO, 6);
    // Tag a 2x2 patch of faces on the +Z front face.
    let front_patch: Vec<_> = mesh
        .face_ids()
        .filter(|&f| {
            let n = mesh.face_normal(f);
            let c = mesh.face_center(f);
            n.z > 0.9 && c.x.abs() < 0.35 && c.y.abs() < 0.35
        })
        .collect();
    assert_eq!(front_patch.len(), 4);
    mesh.tag_faces("face", &front_patch);
    let back_vert = mesh.vert_ids().find(|&v| mesh.pos(v).z < -0.99 && mesh.pos(v).x.abs() < 0.1).unwrap();
    let back_pos = mesh.pos(back_vert);
    doc.parts.push(ModelPart::new("Clay", mesh));

    // Subdivide only the tagged "face" region 4 levels deep.
    op(&mut doc, json!({"op": "multires", "levels": 4, "region": {"tag": "face"}})).unwrap();
    let eval = doc.evaluate_part_mesh(&doc.parts[0]);
    let summary = eval.describe();

    // Global 4 levels on 216 faces would be 55,296 faces; local 4 levels on 4 faces is < 1,500.
    assert!(summary.faces > 1000 && summary.faces < 2000, "unexpected face count: {}", summary.faces);
    assert_eq!(summary.boundary_edges, 0, "local multires must be watertight with zero cracks");
    assert_eq!(summary.non_manifold_edges, 0, "local multires must have zero non-manifold edges");
    assert_eq!(eval.pos(back_vert), back_pos, "untouched vertices outside the region must not move");

    // Sculpt on level 4 inside the refined region and verify JSON round-trip.
    let moved = op(
        &mut doc,
        json!({
            "op": "multires",
            "level": 4,
            "sculpt": {"brush": "detail", "points": [[0.0, 0.0, 1.0]], "radius": 0.25, "height": 0.05}
        }),
    )
    .unwrap();
    assert!(moved > 20, "expected dense sculpt verts in local region, moved={moved}");

    let sculpted = doc.evaluate_part_mesh(&doc.parts[0]);
    assert!(sculpted.bounds().max.z > 1.03, "sculpt displacement should protrude +Z");
    assert_eq!(sculpted.describe().boundary_edges, 0);
    assert_eq!(sculpted.describe().non_manifold_edges, 0);

    let saved = doc.to_json_string().unwrap();
    let restored = ModelDocument::from_json_str(&saved).unwrap();
    let re_eval = restored.evaluate_part_mesh(&restored.parts[0]);
    assert_eq!(sculpted.vert_count(), re_eval.vert_count());
    assert_eq!(sculpted.face_count(), re_eval.face_count());
    for v in sculpted.vert_ids() {
        assert!((sculpted.pos(v) - re_eval.pos(v)).length() < 1e-5);
    }
}

#[test]
fn local_multires_allows_dense_sculpt_beyond_global_2m_face_limit() {
    // 16x16 per cube face = 1,536 base faces; global 6 levels = 6,291,456 faces (> 2M limit).
    let mut doc = ModelDocument::new("DenseCage");
    let mut mesh = primitives::cube(Vec3::new(2.0, 2.0, 2.0), Vec3::ZERO, 16);
    let patch: Vec<_> = mesh
        .face_ids()
        .filter(|&f| {
            let n = mesh.face_normal(f);
            let c = mesh.face_center(f);
            n.z > 0.9 && c.x.abs() < 0.14 && c.y.abs() < 0.14
        })
        .collect();
    assert_eq!(patch.len(), 4);
    mesh.tag_faces("eye", &patch);
    doc.parts.push(ModelPart::new("Body", mesh));

    // Global 6 levels must still be rejected by capacity.
    assert!(op(&mut doc, json!({"op": "multires", "levels": 6})).is_err());

    // Local 6 levels on the 4-face "eye" region succeeds with ~18k faces instead of 6.29M.
    op(&mut doc, json!({"op": "multires", "levels": 6, "region": {"tag": "eye"}})).unwrap();
    let eval = doc.evaluate_part_mesh(&doc.parts[0]);
    let summary = eval.describe();
    assert!(summary.faces > 16_000 && summary.faces < 25_000, "faces={}", summary.faces);
    assert_eq!(summary.boundary_edges, 0);
    assert_eq!(summary.non_manifold_edges, 0);
}

#[test]
fn local_multires_preserves_weights_morphs_and_extends_progressively() {
    let mut doc = ModelDocument::new("Layered");
    let mut mesh = primitives::cube(Vec3::new(2.0, 2.0, 2.0), Vec3::ZERO, 4);
    let ids: Vec<_> = mesh.vert_ids().collect();
    mesh.morphs.push(MorphTarget {
        name: "Inflate".into(),
        deltas: ids.iter().map(|&id| (id, Vec3::UP * 0.05)).collect(),
        ..Default::default()
    });
    for &id in &ids {
        mesh.vert_mut(id).unwrap().weights = vec![(0, 1.0)];
    }
    let front: Vec<_> = mesh.face_ids().filter(|&f| mesh.face_normal(f).z > 0.9).collect();
    mesh.tag_faces("front", &front);
    doc.parts.push(ModelPart::new("Clay", mesh));

    // Levels 1..2 on "front", sculpt a named layer at level 2.
    op(&mut doc, json!({"op": "multires", "levels": 2, "region": {"tag": "front"}})).unwrap();
    op(
        &mut doc,
        json!({
            "op": "multires",
            "level": 2,
            "layer": "brow",
            "weight": 1.0,
            "sculpt": {"brush": "detail", "points": [[0.0, 0.0, 1.0]], "radius": 0.4, "height": 0.04}
        }),
    )
    .unwrap();

    // Extend to level 3 on a smaller bounding box inside the front face.
    op(
        &mut doc,
        json!({
            "op": "multires",
            "levels": 3,
            "region": {"bbox": {"min": [-0.35, -0.35, 0.9], "max": [0.35, 0.35, 1.2]}}
        }),
    )
    .unwrap();

    let eval = doc.evaluate_part_mesh(&doc.parts[0]);
    let summary = eval.describe();
    assert_eq!(summary.boundary_edges, 0);
    assert_eq!(summary.non_manifold_edges, 0);
    assert!(eval.bounds().max.z > 1.02, "level 2 sculpt detail must propagate to level 3");
    assert_eq!(eval.vert_count(), eval.morphs[0].deltas.len());
    assert!(eval.vert_ids().all(|v| eval.vert(v).unwrap().weights == [(0, 1.0)]));
}
