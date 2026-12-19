use zengine_math::Vec3;
use zengine_model::bmesh::{BMesh, MorphTarget};
use zengine_model::bmesh_bvh::TriBvh;
use zengine_model::primitives::{self, CapMode};
use zengine_model::quad_remesh::{QuadRemeshGuide, QuadRemeshOpts, quad_remesh, rosy_angle_deg};
use zengine_model::recipe::{Recipe, RecipeStep, execute_recipe, execute_step};
use zengine_model::{ModelDocument, ModelPart, ops};

fn mesh_metrics(src: &BMesh, remeshed: &BMesh) -> (f32, f32, f32) {
    let summary = remeshed.describe();
    let quad_ratio = if summary.faces > 0 { summary.quads as f32 / summary.faces as f32 } else { 0.0 };

    let total_verts = remeshed.vert_count();
    let val4 = remeshed.vert_ids().filter(|&v| remeshed.vert_edges(v).len() == 4).count();
    let valence_4_ratio = if total_verts > 0 { val4 as f32 / total_verts as f32 } else { 0.0 };

    let bvh = TriBvh::build(src);
    let mut max_dev = 0.0f32;
    for v in remeshed.vert_ids() {
        let p = remeshed.pos(v);
        let d = bvh.closest_point(p).map_or(f32::INFINITY, |h| h.dist_sq.sqrt());
        if d > max_dev {
            max_dev = d;
        }
    }
    (quad_ratio, valence_4_ratio, max_dev)
}

#[test]
fn quad_remesh_beveled_cube_metrics() {
    let mut src = primitives::cube(Vec3::new(1.0, 1.0, 1.0), Vec3::ZERO, 1);
    let all_edges: Vec<_> = src.edge_ids().collect();
    ops::bevel_edges(&mut src, &all_edges, 0.1, 2, 0.5).unwrap();

    let target_edge = 0.12;
    let out = quad_remesh(&src, &QuadRemeshOpts { target_edge, ..Default::default() }).unwrap();
    let (quad_ratio, val4_ratio, max_dev) = mesh_metrics(&src, &out);
    let summary = out.describe();

    eprintln!(
        "beveled_cube: faces={} quad_ratio={:.3} val4_ratio={:.3} max_dev={:.5} (limit={:.5})",
        summary.faces,
        quad_ratio,
        val4_ratio,
        max_dev,
        0.5 * target_edge
    );

    assert!(quad_ratio >= 0.95, "quad_ratio={quad_ratio:.3} < 0.95");
    assert!(val4_ratio >= 0.80, "val4_ratio={val4_ratio:.3} < 0.80");
    assert!(max_dev <= 0.5 * target_edge, "max_dev={max_dev:.5} > {}", 0.5 * target_edge);
    assert_eq!(summary.boundary_edges, 0);
    assert_eq!(summary.non_manifold_edges, 0);
}

#[test]
fn quad_remesh_cylinder_metrics_and_alignment() {
    let src = primitives::cylinder(0.5, 0.5, 2.0, 24, 4, CapMode::Ngon, CapMode::Ngon, Vec3::ZERO).unwrap();

    let target_edge = 0.12;
    let out = quad_remesh(&src, &QuadRemeshOpts { target_edge, ..Default::default() }).unwrap();
    let (quad_ratio, val4_ratio, max_dev) = mesh_metrics(&src, &out);

    // Measure mean angle of barrel edges relative to cylinder axis (Y) / circumference.
    let mut angle_sum = 0.0f32;
    let mut angle_cnt = 0u32;
    for e in out.edge_ids() {
        let ed = out.edge(e).unwrap();
        let p0 = out.pos(ed.verts[0]);
        let p1 = out.pos(ed.verts[1]);
        let mid = (p0 + p1) * 0.5;
        if mid.y.abs() < 0.75 {
            let radial = Vec3::new(mid.x, 0.0, mid.z).normalize();
            if radial.length() > 1e-4 {
                angle_sum += rosy_angle_deg(p1 - p0, Vec3::UP, radial);
                angle_cnt += 1;
            }
        }
    }
    let mean_angle = if angle_cnt > 0 { angle_sum / angle_cnt as f32 } else { 90.0 };

    eprintln!(
        "cylinder: faces={} quad_ratio={:.3} val4_ratio={:.3} max_dev={:.5} barrel_mean_angle={:.2}deg (edges={})",
        out.face_count(),
        quad_ratio,
        val4_ratio,
        max_dev,
        mean_angle,
        angle_cnt
    );

    assert!(quad_ratio >= 0.95, "quad_ratio={quad_ratio:.3} < 0.95");
    assert!(val4_ratio >= 0.80, "val4_ratio={val4_ratio:.3} < 0.80");
    assert!(max_dev <= 0.5 * target_edge, "max_dev={max_dev:.5} > {}", 0.5 * target_edge);
    assert!(angle_cnt > 20, "expected barrel edges");
    assert!(mean_angle < 15.0, "cylinder barrel mean alignment angle {mean_angle:.2}deg >= 15deg");
}

#[test]
fn quad_remesh_sharp_cube_preserves_edges_and_corners() {
    let size = 1.0f32;
    let half = size * 0.5;
    let src = primitives::cube(Vec3::new(size, size, size), Vec3::ZERO, 1);
    let target_edge = 0.16;
    let out = quad_remesh(&src, &QuadRemeshOpts { target_edge, sharp_angle_deg: 30.0, ..Default::default() }).unwrap();

    // All 8 cube corners must be matched within 1e-3 * size.
    let tol = 1e-3 * size;
    for sx in [-half, half] {
        for sy in [-half, half] {
            for sz in [-half, half] {
                let c = Vec3::new(sx, sy, sz);
                let min_d = out.vert_ids().map(|v| (out.pos(v) - c).length()).fold(f32::INFINITY, f32::min);
                assert!(min_d <= tol, "corner {c:?} missing: closest vertex at {min_d:.6} > {tol}");
            }
        }
    }

    // Distance from a point to the nearest of the 12 cube edges.
    let dist_to_cube_edges = |p: Vec3| -> f32 {
        let dx = (p.x.abs() - half).abs();
        let dy = (p.y.abs() - half).abs();
        let dz = (p.z.abs() - half).abs();
        let d_xy = (dx * dx + dy * dy).sqrt();
        let d_xz = (dx * dx + dz * dz).sqrt();
        let d_yz = (dy * dy + dz * dz).sqrt();
        d_xy.min(d_xz).min(d_yz)
    };

    // Every vertex near a sharp edge (within 0.25 * target_edge) must lie on it within 1e-3 * size.
    let mut near_count = 0usize;
    let mut max_edge_err = 0.0f32;
    for v in out.vert_ids() {
        let p = out.pos(v);
        let d = dist_to_cube_edges(p);
        if d < 0.25 * target_edge {
            near_count += 1;
            max_edge_err = max_edge_err.max(d);
            assert!(d <= tol, "vertex {p:?} near sharp edge deviated by {d:.6} > {tol}");
        }
    }
    eprintln!("sharp_cube: near_edge_verts={near_count} max_edge_err={max_edge_err:.6}");
    assert!(near_count >= 24, "expected vertices snapped along cube sharp edges, got {near_count}");
}

#[test]
fn quad_remesh_guide_polyline_and_curve_alignment() {
    // Box with a diagonal M-53 curve guide running across the top face (y = 0.5) at ~26.6 deg.
    let recipe: Recipe = serde_json::from_value(serde_json::json!({
        "name": "guided",
        "steps": [
            { "op": "new_part", "name": "body", "primitive": { "kind": "cube", "size": [2.0, 1.0, 2.0] } },
            { "op": "curve", "name": "diag_guide", "splines": [{ "points": [{ "co": [-0.8, 0.5, -0.4] }, { "co": [0.8, 0.5, 0.4] }], "closed": false }] },
            { "op": "quad_remesh", "part": "body", "target_edge": 0.16, "guides": ["diag_guide"], "iterations": 15, "smooth": 0.25 }
        ]
    }))
    .unwrap();
    let (doc, _) = execute_recipe(&recipe).unwrap();

    let out = &doc.part("body").unwrap().mesh;
    let guide_a = Vec3::new(-0.8, 0.5, -0.4);
    let guide_b = Vec3::new(0.8, 0.5, 0.4);
    let guide_dir = (guide_b - guide_a).normalize();

    let dist_to_guide = |p: Vec3| -> f32 {
        let ab = guide_b - guide_a;
        let t = ((p - guide_a).dot(ab) / ab.dot(ab)).clamp(0.0, 1.0);
        (p - (guide_a + ab * t)).length()
    };

    let mut angle_sum = 0.0f32;
    let mut angle_cnt = 0u32;
    for e in out.edge_ids() {
        let ed = out.edge(e).unwrap();
        let p0 = out.pos(ed.verts[0]);
        let p1 = out.pos(ed.verts[1]);
        if (p0.y - 0.5).abs() < 0.05 && (p1.y - 0.5).abs() < 0.05 {
            let mid = (p0 + p1) * 0.5;
            if dist_to_guide(mid) < 0.20 {
                angle_sum += rosy_angle_deg(p1 - p0, guide_dir, Vec3::UP);
                angle_cnt += 1;
            }
        }
    }
    let mean_angle = if angle_cnt > 0 { angle_sum / angle_cnt as f32 } else { 90.0 };
    eprintln!("guide_curve: near_guide_edges={angle_cnt} mean_angle={mean_angle:.2}deg");
    assert!(angle_cnt >= 6, "expected edges along guide, got {angle_cnt}");
    assert!(mean_angle < 15.0, "guide mean alignment angle {mean_angle:.2}deg >= 15deg");

    // Also verify inline polyline guide works directly via quad_remesh().
    let src = primitives::cube(Vec3::new(2.0, 1.0, 2.0), Vec3::ZERO, 1);
    let out_poly = quad_remesh(
        &src,
        &QuadRemeshOpts {
            target_edge: 0.16,
            guides: vec![QuadRemeshGuide::Polyline(vec![[-0.8, 0.5, -0.4], [0.8, 0.5, 0.4]])],
            iterations: 15,
            smooth: 0.25,
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(out.vert_count(), out_poly.vert_count());
    assert_eq!(out.face_count(), out_poly.face_count());
}

#[test]
fn quad_remesh_deterministic() {
    let src = primitives::cylinder(0.5, 0.5, 1.5, 16, 2, CapMode::Ngon, CapMode::Ngon, Vec3::ZERO).unwrap();
    let opts = QuadRemeshOpts { target_edge: 0.18, iterations: 8, ..Default::default() };
    let a = quad_remesh(&src, &opts).unwrap();
    let b = quad_remesh(&src, &opts).unwrap();
    assert_eq!(a.vert_count(), b.vert_count());
    assert_eq!(a.face_count(), b.face_count());
    for (va, vb) in a.vert_ids().zip(b.vert_ids()) {
        assert_eq!(a.pos(va), b.pos(vb));
    }
}

#[test]
fn quad_remesh_rejects_open_mesh_and_rig_morph_multires() {
    // Open mesh (plane) must fail with "closed mesh required".
    let plane = primitives::plane(1.0, 1.0, 2, 2, Vec3::ZERO);
    let err = quad_remesh(&plane, &QuadRemeshOpts::default()).unwrap_err();
    assert!(err.to_string().contains("closed mesh required"), "unexpected error: {err}");

    // Morph target rejection in recipe.
    let mut doc = ModelDocument::new("morph_test");
    let mut part = ModelPart::new("body", primitives::cube(Vec3::ONE, Vec3::ZERO, 1));
    part.mesh.morphs.push(MorphTarget { name: "smile".into(), ..Default::default() });
    doc.parts.push(part);
    let step = RecipeStep::QuadRemesh { part: Some("body".into()), opts: QuadRemeshOpts::default() };
    let err = execute_step(&mut doc, 0, &step).unwrap_err();
    assert!(err.to_string().contains("morph"), "unexpected error: {err}");

    // Skin weights rejection in recipe.
    let mut doc_w = ModelDocument::new("weight_test");
    let mut part_w = ModelPart::new("body", primitives::cube(Vec3::ONE, Vec3::ZERO, 1));
    let first_v = part_w.mesh.vert_ids().next().unwrap();
    part_w.mesh.vert_mut(first_v).unwrap().weights.push((0, 1.0));
    doc_w.parts.push(part_w);
    let err = execute_step(&mut doc_w, 0, &step).unwrap_err();
    assert!(err.to_string().contains("skin weights"), "unexpected error: {err}");

    // Multires modifier rejection in recipe.
    let recipe_m: Recipe = serde_json::from_value(serde_json::json!({
        "name": "multires_test",
        "steps": [
            { "op": "new_part", "name": "body", "primitive": { "kind": "cube", "size": [1.0, 1.0, 1.0] } },
            { "op": "multires", "part": "body", "action": "subdivide", "levels": 1 },
            { "op": "quad_remesh", "part": "body", "target_edge": 0.2 }
        ]
    }))
    .unwrap();
    let err = execute_recipe(&recipe_m).unwrap_err();
    assert!(err.to_string().contains("multires"), "unexpected error: {err}");
}
