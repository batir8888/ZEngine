use std::collections::BTreeMap;

use zengine_math::Vec3;
use zengine_model::bmesh::MorphTarget;
use zengine_model::bmesh_bvh::TriBvh;
use zengine_model::document::Modifier;
use zengine_model::modifiers::{self, evaluate_modifiers};
use zengine_model::ops::{self, Axis, Falloff};
use zengine_model::primitives;
use zengine_model::sculpt::{self, SculptOp, ShrinkwrapMode, ShrinkwrapOpts, StrokeBrushKind};

#[test]
fn mirror_plus_catmull_clark_subdivision_with_creases_and_morphs() {
    let mut half = primitives::cube(Vec3::ONE, Vec3::ZERO, 1);
    // Attach skin weights + morph target to verify propagation through Mirror + Subdivision!
    let mut deltas = BTreeMap::new();
    for vid in half.vert_ids().collect::<Vec<_>>() {
        half.vert_mut(vid).unwrap().weights = vec![(0, 1.0)];
        if half.pos(vid).y > 0.0 {
            deltas.insert(vid, Vec3::new(0.0, 0.2, 0.0));
        }
    }
    half.morphs.push(MorphTarget { name: "Tall".into(), default_weight: 0.0, deltas });

    ops::halve(&mut half, Axis::X, true).unwrap();
    // Crease top edges to 1.0 so top rim stays sharp after Catmull-Clark!
    for eid in half.edge_ids().collect::<Vec<_>>() {
        let c = half.edge_center(eid);
        if (c.y - 0.5).abs() < 1e-3 {
            half.edge_mut(eid).unwrap().crease = 1.0;
        }
    }

    let evaluated = evaluate_modifiers(
        &half,
        &[
            Modifier::Mirror { axis: Axis::X, clip: true, merge_dist: 1e-4 },
            Modifier::Subdivision { levels: 2, use_creases: true },
        ],
    )
    .unwrap();

    let sum = evaluated.describe();
    assert_eq!(sum.boundary_edges, 0, "mirrored + subdivided cube must be closed");
    assert_eq!(sum.non_manifold_edges, 0, "must be manifold");
    assert_eq!(sum.tris, 0, "Catmull-Clark output must be 100% quads");
    assert_eq!(sum.ngons, 0);
    assert!(sum.has_skin_weights, "skin weights must propagate through subdivision");
    assert_eq!(evaluated.morphs.len(), 1);
    assert!(!evaluated.morphs[0].deltas.is_empty(), "morph deltas must propagate through subdivision");

    // Because top edges had crease = 1.0, top Y stays right at 0.5 while uncreased bottom shrinks slightly inward!
    let bb = evaluated.bounds();
    assert!((bb.max.y - 0.5).abs() < 1e-3, "creased top should stay at y=0.5, got {}", bb.max.y);
    assert!(bb.min.y > -0.49, "uncreased bottom should contract inward from -0.5, got {}", bb.min.y);
}

#[test]
fn solidify_and_array_modifiers_produce_watertight_meshes() {
    // Solidify an open plane -> closed box slab!
    let plane = primitives::plane(2.0, 2.0, 2, 2, Vec3::ZERO);
    let slab = modifiers::apply_solidify(&plane, 0.2, 0.0, true).unwrap();
    let sum = slab.describe();
    assert_eq!(sum.boundary_edges, 0, "solidified plane with fill_rim must be watertight");
    assert_eq!(sum.non_manifold_edges, 0);
    let bb = slab.bounds();
    assert!((bb.max.y - bb.min.y - 0.2).abs() < 1e-3);

    // Radial array of 4 cubes around Y axis
    let c = primitives::cube(Vec3::new(0.2, 0.2, 0.2), Vec3::new(1.0, 0.0, 0.0), 1);
    let arr = evaluate_modifiers(
        &c,
        &[Modifier::Array {
            count: 4,
            offset: [0.0, 0.0, 0.0],
            rotate_deg: [0.0, 90.0, 0.0],
            pivot: [0.0, 0.0, 0.0],
            merge_dist: 0.0,
        }],
    )
    .unwrap();
    assert_eq!(arr.face_count(), 24);
    let abb = arr.bounds();
    assert!(abb.min.x < -0.9 && abb.max.x > 0.9 && abb.min.z < -0.9 && abb.max.z > 0.9);
}

#[test]
fn sculpt_brushes_symmetry_taubin_smooth_and_shrinkwrap() {
    let mut head = primitives::quadsphere(0.5, 3, Vec3::ZERO);

    // Symmetric inflate cheekbones on +X and -X
    let moved = sculpt::apply_sculpt(
        &mut head,
        &SculptOp::Inflate {
            center: [0.35, 0.05, 0.35],
            radius: 0.25,
            amount: 0.08,
            falloff: Falloff::Smooth,
            symmetry: Some(Axis::X),
            mask_tag: None,
        },
    )
    .unwrap();
    assert!(moved > 0);
    let bb = head.bounds();
    assert!((bb.max.x + bb.min.x).abs() < 1e-3, "symmetric sculpt must preserve X symmetry");

    // Stroke crease across brow
    let stroke_moved = sculpt::apply_sculpt(
        &mut head,
        &SculptOp::Stroke {
            kind: StrokeBrushKind::Crease,
            points: vec![[-0.2, 0.2, 0.45], [0.0, 0.22, 0.48], [0.2, 0.2, 0.45]],
            radius: 0.12,
            amount: 0.04,
            spacing: 0.3,
            falloff: Falloff::Smooth,
            symmetry: None,
            mask_tag: None,
        },
    )
    .unwrap();
    assert!(stroke_moved > 0);

    // Taubin smooth preserves approximate volume while smoothing
    let vol_before = signed_volume(&head);
    sculpt::apply_sculpt(
        &mut head,
        &SculptOp::Smooth {
            center: [0.0, 0.0, 0.0],
            radius: 0.0, // entire mesh
            strength: 0.6,
            iterations: 5,
            preserve_volume: true,
            falloff: Falloff::Smooth,
            symmetry: None,
            mask_tag: None,
        },
    )
    .unwrap();
    let vol_after = signed_volume(&head);
    let rel_drift = ((vol_after - vol_before) / vol_before).abs();
    assert!(rel_drift < 0.05, "Taubin smooth should preserve volume within 5%, got {:.2}%", rel_drift * 100.0);

    // Shrinkwrap a coarse cage onto the sculpted highpoly head with 0.02m armor offset
    let target_bvh = TriBvh::build(&head);
    let mut armor = primitives::quadsphere(0.8, 2, Vec3::ZERO);
    let sw_moved = sculpt::shrinkwrap(
        &mut armor,
        &target_bvh,
        &ShrinkwrapOpts { mode: ShrinkwrapMode::NearestSurface, offset: 0.02, blend: 1.0, mask_tag: None },
    );
    assert_eq!(sw_moved, armor.vert_count());
    for vid in armor.vert_ids() {
        let p = armor.pos(vid);
        let hit = target_bvh.closest_point(p).unwrap();
        let d = hit.dist_sq.sqrt();
        assert!((d - 0.02).abs() < 0.01, "shrinkwrapped vert should sit ~0.02m off surface, got {d}");
    }
}

fn signed_volume(m: &zengine_model::BMesh) -> f32 {
    let r = m.to_single_mesh("v", 60.0);
    let mut vol6 = 0.0f32;
    for tri in r.indices.as_chunks::<3>().0 {
        let a = r.vertices[tri[0] as usize].position;
        let b = r.vertices[tri[1] as usize].position;
        let c = r.vertices[tri[2] as usize].position;
        vol6 += a.dot((b - a).cross(c - a));
    }
    vol6 / 6.0
}
