use serde_json::{Value, json};
use std::path::Path;
use zengine_math::{Vec2, Vec3};
use zengine_model::{
    BMesh, ModelDocument, ModelMaterial, ModelPart, MorphTarget,
    check::{CheckOpts, check_mesh},
    primitives::{self, cube},
    recipe::{StepReport, execute_step},
    render_sheet::SheetOpts,
};

fn specimen(mesh: BMesh) -> ModelDocument {
    let mut doc = ModelDocument::new("Subject");
    doc.parts.push(ModelPart::new("Body", mesh));
    doc.materials = vec![
        ModelMaterial { name: "Enamel".into(), base_color: [0.04, 0.17, 0.25, 1.], ..Default::default() },
        ModelMaterial { name: "Insert".into(), base_color: [0.96, 0.48, 0.08, 1.], ..Default::default() },
    ];
    doc
}
fn op(doc: &mut ModelDocument, step: Value) -> zengine_model::Result<StepReport> {
    execute_step(doc, 0, &serde_json::from_value(step).unwrap())
}
fn rejected(doc: &mut ModelDocument, step: Value) {
    let before = doc.to_json_string().unwrap();
    assert!(op(doc, step.clone()).is_err(), "unexpected success: {step}");
    assert_eq!(doc.to_json_string().unwrap(), before);
}
fn closed(m: &BMesh) {
    let check = check_mesh(m, &CheckOpts::default());
    assert!(check.passed, "{check:?}");
    assert_eq!(check.summary.boundary_edges, 0);
    assert_eq!(check.summary.non_manifold_edges, 0);
    assert!(m.edge_ids().all(|e| m.edge_faces(e).len() == 2));
}
fn pair(before: &ModelDocument, after: &ModelDocument, name: &str, views: Value) {
    if let Some(dir) = std::env::var_os("ZENGINE_MODEL_PREVIEWS") {
        let opts: SheetOpts = serde_json::from_value(json!({"views":views,"tile_size":320,"mode":"color"})).unwrap();
        zengine_model::review::render_pair(before, after, &opts, &Path::new(&dir).join(format!("{name}.png"))).unwrap();
    }
}

fn open_box(n: u32) -> BMesh {
    let mut mesh = cube(Vec3::ONE * 2., Vec3::ZERO, n);
    for f in mesh.face_ids().collect::<Vec<_>>() {
        if mesh.face_normal(f).y > 0.95 {
            mesh.remove_face(f);
        }
    }
    mesh.cleanup_loose();
    mesh
}

#[test]
fn grid_fill_finds_four_corners_and_reuses_all_existing_border_vertices() {
    let mut m = open_box(6);
    let rim = zengine_model::select::boundary_loops(&m).remove(0);
    assert_eq!(rim.len(), 24);
    for &id in &rim {
        m.vert_mut(id).unwrap().weights = vec![(0, 1.)];
    }
    m.morphs.push(MorphTarget {
        name: "Lift".into(),
        default_weight: 0.,
        deltas: rim.iter().map(|&v| (v, Vec3::UP * 0.1)).collect(),
    });
    let mut doc = specimen(m);
    let before = doc.clone();
    let result = op(
        &mut doc,
        json!({"op":"grid_fill","near":[0,1,0],"radius":1.5,"material":1,"tag_faces":"lid",
        "tag_verts":"net","bulge_m":0.18,"relax":2}),
    )
    .unwrap();
    let m = &doc.parts[0].mesh;
    assert_eq!(result.details["quads"], 36);
    assert_eq!(m.vert_tags["net"].len(), 25);
    for &v in &m.vert_tags["net"] {
        assert_eq!(m.vert(v).unwrap().weights[0].0, 0);
        assert!((m.morphs[0].deltas[&v].y - 0.1).abs() < 1e-6);
    }
    assert_eq!(m.face_tags["lid"].len(), 36);
    assert!(m.face_tags["lid"].iter().all(|&id| m.face(id).unwrap().material == 1 && m.face_normal(id).y > 0.85));
    assert!(rim.iter().all(|&id| m.pos(id) == before.parts[0].mesh.pos(id)));
    assert_eq!(m.describe().quads, 216);
    assert!((m.bounds().max.y - 1.18).abs() < 1e-5);
    closed(m);
    pair(&before, &doc, "grid-fill", json!(["persp", "top"]));
}

#[test]
fn grid_fill_controls_span_and_offset_and_rejects_bad_boundaries_atomically() {
    let mut m = primitives::uv_sphere(1., 16, 8, Vec3::ZERO).unwrap();
    for f in m.face_ids().collect::<Vec<_>>() {
        if m.face_center(f).y > 0. {
            m.remove_face(f);
        }
    }
    m.cleanup_loose();
    let mut doc = specimen(m);
    rejected(&mut doc, json!({"op":"grid_fill","near":[0,0,0],"span":8}));
    rejected(&mut doc, json!({"op":"grid_fill","near":[0,0,0],"radius":0.1}));
    let mut rotated = doc.clone();
    let step = json!({"op":"grid_fill","near":[0,0,0],"span":3,"offset":0,"tag_faces":"top"});
    let mut next = step.clone();
    next["offset"] = json!(-2);
    assert_eq!(op(&mut doc, step).unwrap().details["quads"], 15);
    op(&mut rotated, next).unwrap();
    assert_ne!(doc.parts[0].mesh, rotated.parts[0].mesh);
    closed(&doc.parts[0].mesh);
    closed(&rotated.parts[0].mesh);
    let mut odd = specimen(cube(Vec3::ONE, Vec3::ZERO, 1));
    let m = &mut odd.parts[0].mesh;
    let f = m.face_ids().next().unwrap();
    let vs = m.face(f).unwrap().verts.clone();
    m.remove_face(f);
    m.add_face(&vs[..3], None, 0, false).unwrap();
    rejected(&mut odd, json!({"op":"grid_fill","near":[0,0,0]}));
}

#[test]
fn slide_uses_a_continuous_side_preserving_shape_uv_and_rigging() {
    let mut doc = specimen(cube(Vec3::ONE * 2., Vec3::ZERO, 4));
    let m = &mut doc.parts[0].mesh;
    let moving = m.vert_ids().filter(|&v| m.pos(v).y.abs() < 1e-5).collect::<Vec<_>>();
    let mut shape = MorphTarget { name: "Lift".into(), ..Default::default() };
    for v in m.vert_ids().collect::<Vec<_>>() {
        let pos = m.pos(v);
        let b = u16::from(pos.y > 0.);
        m.vert_mut(v).unwrap().weights = vec![(b, 1.)];
        if b == 1 {
            shape.deltas.insert(v, Vec3::UP * 0.1);
        }
    }
    m.morphs.push(shape);
    let before = doc.clone();
    let result = op(&mut doc, json!({"op":"slide","edges":{"y":0,"expect":16},"toward":"+Y","factor":0.5})).unwrap();
    assert_eq!(result.details["moved"], 16);
    let m = &doc.parts[0].mesh;
    closed(m);
    for v in moving {
        assert!((m.pos(v).y - 0.25).abs() < 1e-6);
        for &face in m.vert_faces(v) {
            let face = m.face(face).unwrap();
            let i = face.verts.iter().position(|&id| id == v).unwrap();
            assert!((face.loops[i].uv.y - 0.625).abs() < 1e-5);
        }
        assert_eq!(m.vert(v).unwrap().weights, [(0, 0.5), (1, 0.5)]);
        assert!((m.morphs[0].deltas[&v].y - 0.05).abs() < 1e-6);
    }
    pair(&before, &doc, "slide", json!(["front", "persp"]));
    let mut equivalent = before;
    op(&mut equivalent, json!({"op":"slide","edges":{"y":0},"side":{"y":[0.2,0.3]},"distance_m":0.25})).unwrap();
    assert_eq!(equivalent.parts[0].mesh, doc.parts[0].mesh);
}

#[test]
fn vertex_slide_can_follow_an_explicit_neighbor_and_rejects_overruns_and_branches() {
    let mut doc = specimen(cube(Vec3::ONE, Vec3::ZERO, 2));
    let m = &doc.parts[0].mesh;
    let id = m.vert_ids().find(|&v| m.pos(v) == Vec3::FORWARD * 0.5).unwrap();
    let neighbor = m.vert_neighbors(id)[0];
    let expected = m.pos(id).lerp(m.pos(neighbor), 0.25);
    let query = json!({"ids":[id]});
    rejected(&mut doc, json!({"op":"slide","verts":query,"toward":[1,1,0],"factor":0.25}));
    rejected(&mut doc, json!({"op":"slide","verts":query,"toward":"+X","distance_m":0.8}));
    rejected(&mut doc, json!({"op":"slide","edges":{},"factor":0.25}));
    rejected(&mut doc, json!({"op":"slide","edges":{"y":0},"factor":0.5}));
    op(&mut doc, json!({"op":"slide","verts":query,"to":{"ids":[neighbor]},"factor":0.25})).unwrap();
    assert_eq!(doc.parts[0].mesh.pos(id), expected);
    closed(&doc.parts[0].mesh);
}

fn frame(through: bool) -> Value {
    json!({"tile_size":256,"through":through,"view":{"label":"Front","eye":[0,0,-4],
        "target":[0,0,0],"up":[0,1,0],"ortho_height_m":4}})
}

#[test]
fn knife_embeds_a_concave_contour_in_a_single_quad_and_interpolates_both_uv_sets() {
    let mut m = cube(Vec3::ONE * 2., Vec3::ZERO, 1);
    let front = m.face_ids().find(|&f| m.face_normal(f).z < -0.9).unwrap();
    m.tag_faces("front", &[front]);
    let selected = m.face(front).unwrap().verts.to_vec();
    m.tag_verts("editable", &selected);
    for corner in &mut m.face_mut(front).unwrap().loops {
        corner.uv1 = corner.uv * 0.5 + Vec2::new(0.1, 0.2);
    }
    let mut doc = specimen(m);
    let before = doc.clone();
    let contour = [[86, 91], [143, 81], [169, 119], [140, 145], [152, 170], [91, 159]];
    let info = op(
        &mut doc,
        json!({"op":"knife_project","part":"Body","frame":frame(false),
        "contour":contour,"tag_edges":"cut","tag_inside":"insert","material_inside":1,"seam":true}),
    )
    .unwrap();
    let m = &doc.parts[0].mesh;
    assert!(info.details["cut_edges"] >= 6 && info.details["inside_faces"] >= 4);
    closed(m);
    let mut ring = std::collections::BTreeMap::new();
    for &edge in &m.edge_tags["cut"] {
        assert!(m.edge(edge).unwrap().seam);
        for id in m.edge(edge).unwrap().verts {
            *ring.entry(id).or_insert(0) += 1;
            assert!(m.vert_tags["editable"].contains(&id));
            assert!((m.pos(id).z + 1.).abs() < 1e-5);
        }
    }
    assert!(ring.values().all(|&count| count == 2));
    let expected = (0..contour.len())
        .map(|i| {
            let [a, b] = contour[i];
            let [x, y] = contour[(i + 1) % contour.len()];
            a * y - b * x
        })
        .sum::<i32>()
        .unsigned_abs() as f32
        / (2. * 64. * 64.);
    let area = m.face_tags["insert"].iter().map(|&f| m.face_area(f)).sum::<f32>();
    assert!((area - expected).abs() < 2e-5, "{area} vs {expected}");
    for &id in &m.face_tags["front"] {
        let face = m.face(id).unwrap();
        assert_eq!(face.material, u16::from(m.face_tags["insert"].contains(&id)));
        for (&v, c) in face.verts.iter().zip(&face.loops) {
            let p = m.pos(v);
            assert!((c.uv.x - (p.x + 1.) * 0.5).abs() < 1e-6);
            assert!((c.uv.y - (p.y + 1.) * 0.5).abs() < 1e-6);
            assert!((c.uv1.x - c.uv.x * 0.5 - 0.1).abs() < 1e-6);
            assert!((c.uv1.y - c.uv.y * 0.5 - 0.2).abs() < 1e-6);
        }
    }
    pair(&before, &doc, "knife", json!(["front", "persp"]));
}

#[test]
fn knife_respects_partial_occlusion_and_splits_incident_edge_on_faces() {
    let mut m = cube(Vec3::ONE * 2., Vec3::ZERO, 1);
    let edge = m
        .edge_ids()
        .find(|&e| {
            let p = m.edge_center(e);
            (p.x + 1.).abs() < 1e-6 && (p.z + 1.).abs() < 1e-6
        })
        .unwrap();
    m.edge_mut(edge).unwrap().sharp = true;
    m.edge_mut(edge).unwrap().crease = 0.8;
    m.tag_edges("left", &[edge]);
    let mut doc = specimen(m);
    let shield = cube(Vec3::new(0.4, 1.8, 0.1), Vec3::new(0., 0., -1.6), 1);
    doc.parts.push(ModelPart::new("Shield", shield.clone()));
    let mut both = doc.clone();
    let cmd = |through| {
        json!({"op":"knife_project","part":"Body","frame":frame(through),"closed":false,
        "contour":[[48,133],[208,133]],"tag_edges":"cut"})
    };
    op(&mut doc, cmd(false)).unwrap();
    let m = &doc.parts[0].mesh;
    closed(m);
    assert_eq!(doc.parts[1].mesh, shield);
    assert_eq!(m.edge_tags["left"].len(), 2);
    assert!(m.edge_tags["left"].iter().all(|&e| m.edge(e).unwrap().sharp && m.edge(e).unwrap().crease == 0.8));
    let mut total = 0.;
    for &e in &m.edge_tags["cut"] {
        let p = m.edge_center(e);
        assert!(p.x.abs() >= 0.2 && (p.z + 1.).abs() < 1e-5);
        total += m.edge_length(e);
    }
    assert!((total - 1.6).abs() < 1e-4, "length {total}");
    op(&mut both, cmd(true)).unwrap();
    let m = &both.parts[0].mesh;
    closed(m);
    let length = m.edge_tags["cut"].iter().map(|&e| m.edge_length(e)).sum::<f32>();
    assert!((length - 4.).abs() < 1e-5, "length {length}");
}

#[test]
fn knife_splits_crossings_and_projects_in_perspective_without_mutating_missed_targets() {
    let mut doc = specimen(cube(Vec3::ONE * 2., Vec3::ZERO, 3));
    rejected(&mut doc, json!({"op":"knife_project","part":"Body","frame":frame(false),"contour":[[1,2],[8,3],[2,6]]}));
    rejected(
        &mut doc,
        json!({"op":"knife_project","part":"Body","frame":frame(true),"closed":false,
        "tag_inside":"wrong","contour":[[90,140],[140,120]]}),
    );
    let view = json!({"label":"Perspective","eye":[0,0,-4],"target":[0,0,0],"up":[0,1,0],"fov_y_deg":45});
    let path = [[83, 85], [162, 178], [165, 89], [93, 174]];
    op(
        &mut doc,
        json!({"op":"knife_project","part":"Body","frame":{"view":view,"tile_size":256,"lasso":path},
        "faces":{"facing":"-Z"},"tag_edges":"outline","sharp":true}),
    )
    .unwrap();
    let mesh = &doc.parts[0].mesh;
    closed(mesh);
    let mut degrees = std::collections::BTreeMap::new();
    for &edge in &mesh.edge_tags["outline"] {
        for v in mesh.edge(edge).unwrap().verts {
            *degrees.entry(v).or_insert(0) += 1;
        }
    }
    assert_eq!(degrees.values().filter(|&&d| d == 4).count(), 1);
    let focal = 128. / 22.5f32.to_radians().tan();
    for [x, y] in path {
        assert!(degrees.keys().any(|&v| {
            let p = mesh.pos(v);
            ((128. + focal * p.x / (4. + p.z)) - x as f32).hypot(128. - focal * p.y / (4. + p.z) - y as f32) < 0.001
        }));
    }
}

#[test]
fn lattice_reproduces_affine_motion_and_keeps_morph_edits_off_the_base_cage() {
    let mut doc = specimen(cube(Vec3::ONE * 2., Vec3::ZERO, 6));
    let before = doc.clone();
    let mut controls = Vec::new();
    for x in 0..=1 {
        for y in 0..=1 {
            for z in 0..=1 {
                controls.push(json!({"index":[x,y,z],"offset":[y as f32*0.45,x as f32*0.1,0]}));
            }
        }
    }
    let step = json!({"op":"lattice","part":"Body","controls":controls});
    op(&mut doc, step.clone()).unwrap();
    let m = &doc.parts[0].mesh;
    assert_eq!(m.describe().quads, before.parts[0].mesh.describe().quads);
    for id in m.vert_ids() {
        let p = before.parts[0].mesh.pos(id);
        let q = p + Vec3::new((p.y + 1.) * 0.225, (p.x + 1.) * 0.05, 0.);
        assert!((m.pos(id) - q).length() < 1e-5);
    }
    closed(m);
    let mut raised = before.clone();
    let control = json!({"index":[1,2,1],"offset":[0,1.3,0]});
    let mut cmd = json!({"op":"lattice","part":"Body","resolution":[3,3,3],
        "controls":[control],"verts":{"y":[0.99,1.01]},"morph":"Raise"});
    op(&mut raised, cmd.clone()).unwrap();
    let m = &raised.parts[0].mesh;
    assert_eq!(m.morphs[0].name, "Raise");
    assert_eq!(m.morphs[0].deltas.len(), 25);
    for id in m.vert_ids() {
        assert_eq!(m.pos(id), before.parts[0].mesh.pos(id));
        if let Some(delta) = m.morphs[0].deltas.get(&id) {
            assert!((m.pos(id).y - 1.).abs() < 1e-6 && delta.y > 0.);
        }
    }
    cmd["controls"] = json!([control, control]);
    rejected(&mut raised, cmd.clone());
    cmd["controls"] = json!([{"index":[3,0,0],"offset":[1,0,0]}]);
    rejected(&mut raised, cmd);
    pair(&before, &doc, "lattice", json!(["front", "persp"]));
}

#[test]
fn mesh_deform_reproduces_an_affine_cage_in_assembly_space_and_rejects_bad_binding() {
    let mut doc = specimen(primitives::quadsphere(0.7, 3, Vec3::ZERO));
    doc.parts[0].position = Vec3::new(0.08, -0.05, 0.12);
    doc.parts[0].scale = Vec3::new(1.1, 0.75, 1.);
    let mut cage = ModelPart::new("Cage", cube(Vec3::ONE * 2., Vec3::ZERO, 2));
    cage.role = zengine_model::PartRole::Cage;
    let mut moved = cage.clone();
    moved.name = "Shaped".into();
    moved.position = Vec3::new(0.1, 0.14, 0.);
    moved.scale = Vec3::new(0.85, 1.25, 1.);
    doc.parts.extend([cage, moved]);
    let before = doc.clone();
    let cmd = json!({"op":"mesh_deform","part":"Body","cage":"Cage","deformed":"Shaped","samples":12});
    op(&mut doc, cmd.clone()).unwrap();
    let m = &doc.parts[0].mesh;
    for id in m.vert_ids() {
        let p = before.parts[0].mesh.pos(id);
        let expected = Vec3::new(
            ((p.x * 1.1 + 0.08) * 0.85 + 0.1 - 0.08) / 1.1,
            ((p.y * 0.75 - 0.05) * 1.25 + 0.14 + 0.05) / 0.75,
            p.z,
        );
        assert!((m.pos(id) - expected).length() < 1e-5, "{:?} != {expected:?}", m.pos(id));
    }
    closed(m);
    assert_eq!(doc.parts[1].mesh, before.parts[1].mesh);
    pair(&before, &doc, "mesh-deform", json!(["front", "persp"]));
    let mut outside = before.clone();
    outside.parts[0].position.x = 2.;
    rejected(&mut outside, cmd.clone());
    let mut wrong = before;
    wrong.parts[2].mesh = cube(Vec3::ONE, Vec3::ZERO, 1);
    rejected(&mut wrong, cmd);
}

#[test]
fn cage_binding_includes_surface_samples_and_can_keep_outside_vertices() {
    let mut doc = specimen(cube(Vec3::ONE * 2., Vec3::ZERO, 2));
    let cage = ModelPart::new("Cage", cube(Vec3::ONE * 2., Vec3::ZERO, 1));
    let mut shaped = cage.clone();
    shaped.name = "Pose".into();
    shaped.position = Vec3::new(0., 0.07, 0.);
    doc.parts.extend([cage, shaped]);
    doc.parts[0].position.x = 0.1;
    let old = doc.parts[0].mesh.clone();
    op(&mut doc, json!({"op":"mesh_deform","part":"Body","cage":"Cage","deformed":"Pose","keep_outside":true}))
        .unwrap();
    for id in old.vert_ids() {
        let p = old.pos(id);
        let expected = if p.x > 0.9 { p } else { p + Vec3::UP * 0.07 };
        assert!((doc.parts[0].mesh.pos(id) - expected).length() < 1e-5);
    }
}

#[test]
fn loft_builds_closed_capped_surface_across_unlike_profiles_with_anchors_and_uvs() {
    let mut doc = ModelDocument::new("LoftSubject");
    doc.materials = vec![
        ModelMaterial { name: "Shell".into(), base_color: [0.2, 0.45, 0.65, 1.], ..Default::default() },
        ModelMaterial { name: "Band".into(), base_color: [0.9, 0.55, 0.15, 1.], ..Default::default() },
    ];
    let bottom = [[-1., 0., -1.], [1., 0., -1.], [1., 0., 1.], [-1., 0., 1.]];
    let top = [[-0.8, 2., -0.8], [0., 2., -1.0], [0.8, 2., -0.8], [0.8, 2., 0.8], [0., 2., 1.0], [-0.8, 2., 0.8]];
    let step = json!({
        "op": "loft",
        "name": "Body",
        "caps": true,
        "steps": 2,
        "interpolation": "catmull_rom",
        "sections": [
            {"points": bottom, "anchors": [0, 1, 2, 3], "tag": "base", "material": 0},
            {"points": top, "anchors": [0, 2, 3, 5], "tag": "crown", "material": 1}
        ]
    });
    let report = op(&mut doc, step).unwrap();
    let m = &doc.parts[0].mesh;
    // 6 segments (2 on front/back arcs + 1 on side arcs) * 2 bands = 12 quads + 2 caps = 14 faces.
    assert_eq!(report.details["faces"], 14);
    assert_eq!(m.face_tags["cap_start"].len(), 1);
    assert_eq!(m.face_tags["cap_end"].len(), 1);
    assert_eq!(m.face_tags["side"].len(), 12);
    assert_eq!(m.face_tags["base"].len(), 12);
    assert_eq!(m.edge_tags["seam"].len(), 2);
    assert!(m.edge_tags["seam"].iter().all(|&e| m.edge(e).unwrap().seam));
    assert!(m.vert_tags["base"].iter().all(|&v| (m.pos(v).y).abs() < 1e-5));
    assert!(m.vert_tags["crown"].iter().all(|&v| (m.pos(v).y - 2.).abs() < 1e-5));
    // All UVs stay inside [0, 1]^2 and side faces map into the lower UV region reserved for caps.
    for &f in &m.face_tags["side"] {
        for l in &m.face(f).unwrap().loops {
            assert!((0.0..=1.0).contains(&l.uv.x) && (0.0..=0.73).contains(&l.uv.y), "uv={:?}", l.uv);
        }
    }
    for &f in m.face_tags["cap_start"].iter().chain(&m.face_tags["cap_end"]) {
        for l in &m.face(f).unwrap().loops {
            assert!((0.0..=1.0).contains(&l.uv.x) && (0.7..=1.0).contains(&l.uv.y), "cap uv={:?}", l.uv);
        }
    }
    closed(m);
    // Reject invalid combinations atomically.
    rejected(
        &mut doc,
        json!({"op":"loft","name":"Bad","closed":false,"caps":true,"sections":[{"points":[[0,0,0],[1,0,0]]},{"points":[[0,1,0],[1,1,0]]}]}),
    );
    rejected(&mut doc, json!({"op":"loft","name":"Bad","segments":3,"sections":[{"points":bottom},{"points":top}]}));
    rejected(
        &mut doc,
        json!({"op":"loft","name":"Bad","sections":[{"points":bottom,"anchors":[0,1]},{"points":top,"anchors":[0,1,2]}]}),
    );
}

#[test]
fn loft_avoids_twisting_closed_sections_and_supports_open_profiles() {
    let mut doc = ModelDocument::new("LoftTwist");
    doc.materials = vec![ModelMaterial { name: "Default".into(), ..Default::default() }];
    let ring_a = [[1., 0., 0.], [0., 0., 1.], [-1., 0., 0.], [0., 0., -1.]];
    // Shifted and reversed order; automatic alignment must keep vertical edges untwisted.
    let ring_b = [[0., 1., 1.], [1., 1., 0.], [0., 1., -1.], [-1., 1., 0.]];
    op(&mut doc, json!({"op":"loft","name":"Untwisted","caps":true,"sections":[{"points":ring_a},{"points":ring_b}]}))
        .unwrap();
    let m = &doc.parts[0].mesh;
    closed(m);
    // Every side face normal should point outward horizontally.
    for &f in &m.face_tags["side"] {
        let n = m.face_normal(f);
        let c = m.face_center(f);
        assert!(n.x * c.x + n.z * c.z > 0.5, "twisted normal {n:?} at {c:?}");
    }

    // Open profile with different point counts and no caps.
    let open_a = [[-1., 0., 0.], [1., 0., 0.]];
    let open_b = [[-1., 1., 0.2], [0., 1., 0.5], [1., 1., 0.2]];
    op(
        &mut doc,
        json!({"op":"loft","name":"Ribbon","closed":false,"steps":2,"sections":[{"points":open_a},{"points":open_b}]}),
    )
    .unwrap();
    let ribbon = doc.part("Ribbon").unwrap();
    assert_eq!(ribbon.mesh.face_count(), 4);
    assert_eq!(ribbon.mesh.describe().quads, 4);
    assert!(!ribbon.mesh.face_tags.contains_key("cap_start"));
    assert!(ribbon.mesh.face_ids().all(|f| {
        ribbon
            .mesh
            .face(f)
            .unwrap()
            .loops
            .iter()
            .all(|l| (0.0..=1.0).contains(&l.uv.x) && (0.0..=1.0).contains(&l.uv.y))
    }));
}

#[test]
fn loft_works_as_a_parametric_assembly_generator_and_passes_schema() {
    let recipe = json!({
        "schema_version": 1,
        "name": "LoftAssembly",
        "materials": [{"name": "Metal"}],
        "steps": [
            {"op": "parameters", "values": {"w": 0.5, "h": 1.2}},
            {"op": "define", "name": "Duct", "generator": {
                "op": "loft",
                "caps": true,
                "sections": [
                    {"points": [["=-w", 0, "=-w"], ["=w", 0, "=-w"], ["=w", 0, "=w"], ["=-w", 0, "=w"]]},
                    {"points": [["=-w*0.5", "=h", "=-w*0.5"], ["=w*0.5", "=h", "=-w*0.5"], ["=w*0.5", "=h", "=w*0.5"], ["=-w*0.5", "=h", "=w*0.5"]]}
                ]
            }},
            {"op": "instance", "name": "SmallDuct", "source": "Duct", "parameters": {"h": 0.6}}
        ]
    });
    let report = zengine_model::schema::validate(&recipe);
    assert_eq!(report["passed"], true, "{report}");
    let parsed = serde_json::from_value(recipe).unwrap();
    let (doc, _) = zengine_model::recipe::execute_recipe(&parsed).unwrap();
    let duct = doc.part("Duct").unwrap();
    let small = doc.part("SmallDuct").unwrap();
    closed(&duct.mesh);
    closed(&small.mesh);
    assert!((duct.mesh.bounds().max.y - 1.2).abs() < 1e-5);
    assert!((small.mesh.bounds().max.y - 0.6).abs() < 1e-5);
}
