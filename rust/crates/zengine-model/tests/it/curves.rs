use serde_json::json;
use zengine_math::{PI, Vec3};
use zengine_model::check::{CheckOpts, check_mesh};
use zengine_model::curve::{BezierPoint, HandleType, Spline};
use zengine_model::recipe::{Recipe, execute_step};
use zengine_model::{ModelDocument, bmesh::BMesh};

fn apply(doc: &mut ModelDocument, val: serde_json::Value) {
    let recipe: Recipe = serde_json::from_value(val).unwrap();
    for (i, step) in recipe.steps.iter().enumerate() {
        execute_step(doc, i, step).unwrap();
    }
}

fn validate_full_recipe(val: &serde_json::Value) {
    let report = zengine_model::schema::validate(val);
    assert!(report["passed"].as_bool().unwrap_or(false), "recipe schema failed: {report}");
}

fn quarter_circle(r: f32) -> Spline {
    let k = 0.5523 * r;
    Spline {
        points: vec![
            BezierPoint::new([r, 0.0, 0.0], [r, -k, 0.0], [r, k, 0.0], HandleType::Free),
            BezierPoint::new([0.0, r, 0.0], [k, r, 0.0], [-k, r, 0.0], HandleType::Free),
        ],
        closed: false,
    }
}

fn full_circle(r: f32) -> Spline {
    let k = 0.552_284_8 * r;
    Spline {
        points: vec![
            BezierPoint::new([r, 0.0, 0.0], [r, -k, 0.0], [r, k, 0.0], HandleType::Free),
            BezierPoint::new([0.0, r, 0.0], [k, r, 0.0], [-k, r, 0.0], HandleType::Free),
            BezierPoint::new([-r, 0.0, 0.0], [-r, k, 0.0], [-r, -k, 0.0], HandleType::Free),
            BezierPoint::new([0.0, -r, 0.0], [-k, -r, 0.0], [k, -r, 0.0], HandleType::Free),
        ],
        closed: true,
    }
}

#[test]
fn split_preserves_shape_and_quarter_circle_length() {
    let r = 2.0f32;
    let orig = quarter_circle(r);
    let len = orig.length(1e-4).unwrap();
    let expected = 0.5 * PI * r;
    let rel_err = (len - expected).abs() / expected;
    assert!(rel_err < 1e-3, "quarter circle length {len} vs expected {expected} (err {rel_err})");

    let mut split = orig.clone();
    let t_split = 0.37;
    let inserted = split.split(0, t_split).unwrap();
    assert_eq!(inserted, 1);
    assert_eq!(split.segment_count(), 2);

    for i in 0..=40 {
        let t = i as f32 / 40.0;
        let p_orig = orig.eval(0, t).unwrap();
        let p_split = if t <= t_split {
            split.eval(0, t / t_split).unwrap()
        } else {
            split.eval(1, (t - t_split) / (1.0 - t_split)).unwrap()
        };
        let err = (p_orig - p_split).length();
        assert!(err < 1e-4, "split diverged at t={t}: {err}");
    }
}

#[test]
fn auto_handles_are_c1_continuous_at_interior_points() {
    let mut s = Spline {
        points: vec![
            BezierPoint::auto([0.0, 0.0, 0.0]),
            BezierPoint::auto([1.0, 1.5, 0.2]),
            BezierPoint::auto([2.4, 0.3, -0.5]),
            BezierPoint::auto([3.5, 1.2, 0.4]),
        ],
        closed: false,
    };
    s.recalc_handles();
    for i in 1..s.points.len() - 1 {
        let t_left = s.tangent(i - 1, 1.0).unwrap();
        let t_right = s.tangent(i, 0.0).unwrap();
        let dot = t_left.dot(t_right);
        assert!(dot > 0.9999, "interior point {i} not C1 continuous: dot={dot}");
    }
}

#[test]
fn join_then_split_round_trips_splines() {
    let mut doc = ModelDocument::default();
    let full = json!({
        "steps": [
            {
                "op": "curve",
                "name": "Paths",
                "splines": [
                    {
                        "points": [
                            {"co": [0, 0, 0], "handle_in": [-0.3, 0, 0], "handle_out": [0.3, 0, 0], "handle_type": "free"},
                            {"co": [1, 0, 0], "handle_in": [0.7, 0, 0], "handle_out": [1.3, 0, 0], "handle_type": "free"}
                        ]
                    },
                    {
                        "points": [
                            {"co": [2, 1, 0], "handle_in": [1.7, 1, 0], "handle_out": [2.3, 1, 0], "handle_type": "free"},
                            {"co": [3, 1, 0], "handle_in": [2.7, 1, 0], "handle_out": [3.3, 1, 0], "handle_type": "free"}
                        ]
                    }
                ]
            }
        ]
    });
    validate_full_recipe(&full);
    apply(&mut doc, full);
    let original = doc.curves[0].splines.clone();

    apply(
        &mut doc,
        json!({
            "steps": [
                {"op": "curve_edit", "curve": "Paths", "action": "join", "first": 0, "second": 1},
                {"op": "curve_edit", "curve": "Paths", "action": "split", "spline": 0, "point": 2}
            ]
        }),
    );
    assert_eq!(doc.curves[0].splines, original);
}

#[test]
fn planar_offset_of_circle_and_nonplanar_error() {
    let r = 1.5f32;
    let d = 0.4f32;
    let circle = full_circle(r);
    let offset = circle.offset_planar(d, Some([0.0, 0.0, 1.0]), 1e-3).unwrap();
    assert!(offset.closed);
    let pts = offset.flatten(1e-3).unwrap();
    assert!(pts.len() >= 16);
    let target_r = r + d;
    for p in pts {
        let rad = Vec3::new(p.x, p.y, 0.0).length();
        let rel = (rad - target_r).abs() / target_r;
        assert!(rel < 0.01, "offset circle radius {rad} vs expected {target_r} (rel {rel})");
        assert!(p.z.abs() < 1e-4, "offset drifted out of plane: z={}", p.z);
    }

    // Non-planar spline must return an error.
    let mut non_planar = Spline {
        points: vec![
            BezierPoint::auto([0.0, 0.0, 0.0]),
            BezierPoint::auto([1.0, 0.0, 0.0]),
            BezierPoint::auto([1.0, 1.0, 0.0]),
            BezierPoint::auto([0.0, 1.0, 1.0]),
        ],
        closed: false,
    };
    non_planar.recalc_handles();
    let err = non_planar.offset_planar(0.2, None, 1e-3).unwrap_err();
    assert!(err.to_string().contains("planar"), "unexpected error: {err}");
}

#[test]
fn closest_param_finds_known_point() {
    let s = quarter_circle(2.0);
    let expected = s.eval(0, 0.62).unwrap();
    let query = expected + Vec3::new(0.0, 0.0, 0.5);
    let (seg, t, pos, dist) = s.closest_param(query).unwrap();
    assert_eq!(seg, 0);
    assert!((t - 0.62).abs() < 1e-3, "t={t}");
    assert!((pos - expected).length() < 1e-3);
    assert!((dist - 0.5).abs() < 1e-3);
}

#[test]
fn curve_to_mesh_closed_and_open_tubes_are_manifold() {
    let mut doc = ModelDocument::default();
    let ring = full_circle(1.0);
    let recipe_val = json!({
        "steps": [
            {"op": "curve", "name": "Ring", "splines": [ring]},
            {"op": "curve_to_mesh", "curve": "Ring", "part": "Torus", "radius": 0.15, "segments": 16, "tolerance": 0.005},
            {
                "op": "curve",
                "name": "Rail",
                "splines": [{
                    "points": [
                        {"co": [0, 0, 0], "handle_type": "auto"},
                        {"co": [0.5, 0.4, 0], "handle_type": "auto"},
                        {"co": [1.0, 0.0, 0.3], "handle_type": "auto"}
                    ]
                }]
            },
            {"op": "curve_to_mesh", "curve": "Rail", "part": "Bar", "profile": {"w": 0.1, "h": 0.05}, "caps": true}
        ]
    });
    validate_full_recipe(&recipe_val);
    apply(&mut doc, recipe_val);

    for part_name in ["Torus", "Bar"] {
        let part = doc.parts.iter().find(|p| p.name == part_name).expect("part created");
        let report = check_mesh(&part.mesh, &CheckOpts::default());
        assert!(report.passed, "{part_name} failed check: {:?}", report.issues);
        assert_eq!(
            zengine_model::select::connected_face_islands(&part.mesh).len(),
            1,
            "{part_name} should be a single connected component"
        );
        assert_eq!(report.summary.boundary_edges, 0, "{part_name} should have no holes");
    }
}

#[test]
fn document_curves_serde_round_trip_and_legacy_compat() {
    let mut doc = ModelDocument::default();
    doc.curves.push(zengine_model::curve::Curve { name: "Loop".into(), splines: vec![full_circle(0.5)] });
    let json = doc.to_json_string().unwrap();
    let loaded = ModelDocument::from_json_str(&json).unwrap();
    assert_eq!(loaded.curves, doc.curves);

    // Legacy document without "curves" key still loads cleanly.
    let mut legacy_doc = ModelDocument::default();
    legacy_doc.parts.push(zengine_model::ModelPart::new("Empty", BMesh::new()));
    let legacy_json = legacy_doc.to_json_string().unwrap();
    assert!(!legacy_json.contains("\"curves\""));
    let parsed = ModelDocument::from_json_str(&legacy_json).unwrap();
    assert!(parsed.curves.is_empty());
}
