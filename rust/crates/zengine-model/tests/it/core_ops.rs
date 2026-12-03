use std::collections::BTreeMap;

use zengine_math::Vec3;
use zengine_model::bmesh::{BMesh, MorphTarget};
use zengine_model::document::{ModelDocument, ModelMaterial, ModelPart, Skeleton, SkeletonBone};
use zengine_model::glb::export_glb_file;
use zengine_model::ops::{self, Axis, ExtrudeAlongOpts, ExtrudeOpts, TransformOpts};
use zengine_model::primitives::{self, CapMode};
use zengine_model::recipe::{Recipe, execute_recipe};
use zengine_model::select::{self, CoordRange, DirSpec, EdgeQuery, ExpectCount, FaceQuery, VertQuery};

fn assert_watertight_outward(m: &BMesh, label: &str) {
    let summary = m.describe();
    assert_eq!(summary.boundary_edges, 0, "{label}: expected 0 boundary edges, got {}", summary.boundary_edges);
    assert_eq!(
        summary.non_manifold_edges, 0,
        "{label}: expected 0 non-manifold edges, got {}",
        summary.non_manifold_edges
    );
    // Positive signed volume proves outward LH CW winding.
    let render = m.to_single_mesh(label, 60.0);
    let mut vol6 = 0.0f32;
    for tri in render.indices.as_chunks::<3>().0 {
        let a = render.vertices[tri[0] as usize].position;
        let b = render.vertices[tri[1] as usize].position;
        let c = render.vertices[tri[2] as usize].position;
        vol6 += a.dot((b - a).cross(c - a));
    }
    assert!(vol6 > 1e-4, "{label}: expected positive outward volume, got {vol6}");
}

#[test]
fn primitives_are_watertight_and_outward() {
    let c = primitives::cube(Vec3::new(1.0, 2.0, 3.0), Vec3::ZERO, 1);
    assert_eq!(c.face_count(), 6);
    assert_eq!(c.vert_count(), 8);
    assert_watertight_outward(&c, "cube");

    let qs = primitives::quadsphere(0.5, 2, Vec3::ZERO);
    let qsum = qs.describe();
    assert_eq!(qsum.tris, 0);
    assert_eq!(qsum.ngons, 0);
    assert!(qsum.quads > 0);
    assert_watertight_outward(&qs, "quadsphere");

    let cyl = primitives::cylinder(0.5, 0.4, 1.2, 16, 2, CapMode::Strip, CapMode::Strip, Vec3::ZERO).unwrap();
    let csum = cyl.describe();
    assert_eq!(csum.tris, 0, "even-segment strip-capped cylinder should be 100% quads");
    assert_watertight_outward(&cyl, "cylinder");

    let cone = primitives::cone(0.5, 1.0, 12, CapMode::Strip, Vec3::ZERO).unwrap();
    assert_watertight_outward(&cone, "cone");

    let torus = primitives::torus(1.0, 0.25, 16, 8, Vec3::ZERO).unwrap();
    assert_watertight_outward(&torus, "torus");

    let uvs = primitives::uv_sphere(0.75, 16, 8, Vec3::ZERO).unwrap();
    assert_watertight_outward(&uvs, "uv_sphere");
}

#[test]
fn mug_with_cavity_outer_selection_and_bridged_handle() {
    // 1. Cylinder body (16 segments, 3 height segments)
    let mut m =
        primitives::cylinder(0.045, 0.045, 0.10, 16, 3, CapMode::Strip, CapMode::Ngon, Vec3::new(0.0, 0.05, 0.0))
            .unwrap();

    // 2. Select top cap, inset rim, extrude downward to create cavity
    let top = select::select_faces(
        &m,
        &FaceQuery {
            facing: Some(DirSpec::Axis("+Y".into())),
            tol_deg: 15.0,
            expect: Some(ExpectCount::Exact(1)),
            ..Default::default()
        },
    )
    .unwrap();
    let ins = ops::inset_faces(&mut m, &top, 0.005, 0.0, false).unwrap();
    let _cav =
        ops::extrude_faces(&mut m, &ins.inner, &ExtrudeOpts { offset: Some([0.0, -0.085, 0.0]), ..Default::default() })
            .unwrap();
    assert_watertight_outward(&m, "mug_cavity");

    // 3. Select upper and lower outer faces on +X (using `outer: true` to ignore inner cavity wall!)
    let upper_mount = select::select_faces(
        &m,
        &FaceQuery {
            facing: Some(DirSpec::Axis("+X".into())),
            tol_deg: 20.0,
            outer: true,
            y: Some(CoordRange::Range([Some(0.065), Some(0.095)])),
            expect: Some(ExpectCount::Range { min: Some(1), max: Some(2) }),
            ..Default::default()
        },
    )
    .unwrap();
    let lower_mount = select::select_faces(
        &m,
        &FaceQuery {
            facing: Some(DirSpec::Axis("+X".into())),
            tol_deg: 20.0,
            outer: true,
            y: Some(CoordRange::Range([Some(0.005), Some(0.035)])),
            expect: Some(ExpectCount::Exact(upper_mount.len())),
            ..Default::default()
        },
    )
    .unwrap();

    // Extrude handle mounts outward along +X, then bridge them!
    let ext_u = ops::extrude_faces(
        &mut m,
        &upper_mount,
        &ExtrudeOpts { offset: Some([0.035, 0.0, 0.0]), scale: Some(0.65), ..Default::default() },
    )
    .unwrap();
    let ext_l = ops::extrude_faces(
        &mut m,
        &lower_mount,
        &ExtrudeOpts { offset: Some([0.035, 0.0, 0.0]), scale: Some(0.65), ..Default::default() },
    )
    .unwrap();

    let bridged = ops::bridge_faces(&mut m, &ext_u.top, &ext_l.top, 4).unwrap();
    assert!(!bridged.is_empty());
    assert_eq!(select::connected_face_islands(&m).len(), 1, "mug must remain a single connected island");
    assert_watertight_outward(&m, "mug_complete");
}

#[test]
fn teapot_lathe_and_extrude_along_spout() {
    let profile_pts = [
        Vec3::new(0.0, 0.0, 0.0),
        Vec3::new(0.07, 0.0, 0.0),
        Vec3::new(0.10, 0.05, 0.0),
        Vec3::new(0.095, 0.11, 0.0),
        Vec3::new(0.06, 0.14, 0.0),
        Vec3::new(0.0, 0.14, 0.0),
    ];
    let mut m = primitives::profile(&profile_pts, false).unwrap();
    ops::spin(&mut m, Axis::Y, Vec3::ZERO, 360.0, 16, 1e-4).unwrap();
    assert_watertight_outward(&m, "teapot_body");

    let spout_base = select::select_faces(
        &m,
        &FaceQuery {
            facing: Some(DirSpec::Axis("+X".into())),
            tol_deg: 35.0,
            y: Some(CoordRange::Range([Some(0.04), Some(0.11)])),
            z: Some(CoordRange::Range([Some(-0.04), Some(0.04)])),
            expect: Some(ExpectCount::Range { min: Some(1), max: Some(4) }),
            ..Default::default()
        },
    )
    .unwrap();
    let res = ops::extrude_along(
        &mut m,
        &spout_base,
        &[Vec3::new(0.14, 0.08, 0.0), Vec3::new(0.18, 0.12, 0.0), Vec3::new(0.21, 0.15, 0.0)],
        &ExtrudeAlongOpts { scale: vec![0.8, 0.6, 0.45], circle: true, smooth_substeps: 1, ..Default::default() },
    )
    .unwrap();
    assert!(!res.top.is_empty());
    assert!(!res.sides.is_empty());
    assert_watertight_outward(&m, "teapot_with_spout");
    let bb = m.bounds();
    assert!(bb.max.x > 0.19, "spout tip should extend beyond x=0.19, got {}", bb.max.x);
}

#[test]
fn bevel_loop_cut_slice_halve_and_attributes_preservation() {
    // 1. Bevel all edges of a cube (2 segments -> rounded corners)
    let mut m = primitives::cube(Vec3::ONE, Vec3::ZERO, 1);
    let all_edges: Vec<_> = m.edge_ids().collect();
    let bev = ops::bevel_edges(&mut m, &all_edges, 0.12, 2, 0.5).unwrap();
    assert!(!bev.bevel_faces.is_empty());
    assert_watertight_outward(&m, "beveled_cube");

    // 2. Loop cut + skin weights & morph delta interpolation
    let mut c = primitives::cube(Vec3::ONE, Vec3::ZERO, 1);
    for vid in c.vert_ids().collect::<Vec<_>>() {
        let p = c.pos(vid);
        c.vert_mut(vid).unwrap().weights = if p.y > 0.0 { vec![(1, 1.0)] } else { vec![(0, 1.0)] };
    }
    let mut deltas = BTreeMap::new();
    for vid in c.vert_ids() {
        if c.pos(vid).y > 0.0 {
            deltas.insert(vid, Vec3::new(0.0, 0.25, 0.0));
        }
    }
    c.morphs.push(MorphTarget { name: "Stretch".into(), default_weight: 0.0, deltas });

    let vert_edges = select::select_edges(
        &c,
        &EdgeQuery {
            along: Some(DirSpec::Axis("Y".into())),
            tol_deg: 10.0,
            expect: Some(ExpectCount::Exact(4)),
            ..Default::default()
        },
    )
    .unwrap();
    let loops = ops::loop_cut(&mut c, vert_edges[0], 1, 0.5).unwrap();
    assert_eq!(loops.len(), 1);
    assert_eq!(loops[0].len(), 4);
    assert_watertight_outward(&c, "loop_cut_cube");

    // Verify new equator vertices interpolated both weights (0.5 bone0 + 0.5 bone1) and morph delta (0.125 Y)!
    let mid_verts = select::select_verts(
        &c,
        &VertQuery {
            y: Some(CoordRange::Exact(0.0)),
            eps: 1e-3,
            expect: Some(ExpectCount::Exact(4)),
            ..Default::default()
        },
    )
    .unwrap();
    for v in mid_verts {
        let w = &c.vert(v).unwrap().weights;
        assert_eq!(w.len(), 2, "expected interpolated weights on equator vert");
        assert!((w[0].1 - 0.5).abs() < 1e-4 && (w[1].1 - 0.5).abs() < 1e-4);
        let d = c.morphs[0].deltas.get(&v).copied().unwrap_or(Vec3::ZERO);
        assert!((d.y - 0.125).abs() < 1e-4, "expected interpolated morph delta 0.125, got {}", d.y);
    }

    // 3. Halve along X -> open seam at x=0
    let mut h = primitives::cube(Vec3::ONE, Vec3::ZERO, 1);
    let hres = ops::halve(&mut h, Axis::X, true).unwrap();
    assert_eq!(hres.cut_verts.len(), 4);
    for v in h.vert_ids() {
        assert!(h.pos(v).x >= -1e-4);
    }

    // 4. Selection mismatch fails loudly
    let err = select::select_faces(
        &c,
        &FaceQuery {
            facing: Some(DirSpec::Axis("+Y".into())),
            expect: Some(ExpectCount::Exact(99)),
            ..Default::default()
        },
    );
    assert!(err.is_err());
    assert_eq!(err.unwrap_err().code, "SELECTION_MISMATCH");
}

#[test]
fn recipe_zmodel_and_glb_roundtrip_via_zengine_anim() {
    let recipe_json = r#"{
        "name": "Crate",
        "materials": [
            { "name": "Wood", "base_color": [0.6, 0.4, 0.2, 1.0], "roughness": 0.7 }
        ],
        "steps": [
            { "op": "new_part", "name": "Body", "primitive": { "kind": "cube", "size": [1.0, 1.0, 1.0] } },
            { "op": "inset", "faces": { "facing": "+Y", "expect": 1 }, "thickness": 0.1, "depth": -0.05, "tag_inner": "lid" },
            { "op": "bevel", "edges": { "sharp_deg": 80.0 }, "width": 0.03, "segments": 1 }
        ]
    }"#;
    let recipe: Recipe = serde_json::from_str(recipe_json).unwrap();
    let (mut doc, reports) = execute_recipe(&recipe).unwrap();
    assert_eq!(reports.len(), 3);

    // Add a skeleton + skin weights + morph target to verify full GLB round-trip through zengine-anim!
    doc.skeleton = Skeleton {
        bones: vec![
            SkeletonBone {
                name: "Root".into(),
                parent: None,
                head: [0.0, 0.0, 0.0],
                tail: [0.0, 0.5, 0.0],
                ..Default::default()
            },
            SkeletonBone {
                name: "Top".into(),
                parent: Some(0),
                head: [0.0, 0.5, 0.0],
                tail: [0.0, 1.0, 0.0],
                ..Default::default()
            },
        ],
    };
    {
        let mesh = &mut doc.parts[0].mesh;
        let mut deltas = BTreeMap::new();
        for vid in mesh.vert_ids().collect::<Vec<_>>() {
            let y = mesh.pos(vid).y;
            mesh.vert_mut(vid).unwrap().weights = if y > 0.0 { vec![(1, 0.8), (0, 0.2)] } else { vec![(0, 1.0)] };
            if y > 0.0 {
                deltas.insert(vid, Vec3::new(0.0, 0.1, 0.0));
            }
        }
        mesh.morphs.push(MorphTarget { name: "OpenLid".into(), default_weight: 0.25, deltas });
    }

    // Round-trip .zmodel save & load
    let dir = tempfile::tempdir().unwrap();
    let zmodel_path = dir.path().join("Crate.zmodel");
    doc.save_file(&zmodel_path).unwrap();
    let loaded = ModelDocument::load_file(&zmodel_path).unwrap();
    assert_eq!(loaded.name, "Crate");
    assert_eq!(loaded.parts.len(), 1);
    assert_eq!(loaded.parts[0].mesh.face_count(), doc.parts[0].mesh.face_count());
    assert_eq!(loaded.skeleton.bones.len(), 2);
    assert_eq!(loaded.parts[0].mesh.morphs.len(), 1);

    // Export .glb and load back with zengine_anim::load_gltf!
    let glb_path = dir.path().join("Crate.glb");
    export_glb_file(&loaded, &glb_path).unwrap();
    let model_data = zengine_anim::load_gltf(&glb_path, "test-guid").expect("zengine_anim must load exported GLB");
    assert_eq!(model_data.meshes.len(), 1);
    assert_eq!(model_data.skins.len(), 1);
    assert_eq!(model_data.skins[0].joints.len(), 2);
    let prim_mesh = model_data.meshes[0].primitives[0].mesh.as_ref().unwrap();
    assert!(prim_mesh.is_skinned());
    assert_eq!(prim_mesh.blend_shapes.len(), 1);
    assert_eq!(prim_mesh.blend_shapes[0].name, "OpenLid");
    assert!((prim_mesh.blend_shapes[0].default_weight - 0.25).abs() < 1e-4);

    // Verify bounding box matches original after GLB LH->RH->LH roundtrip!
    let orig_bb = loaded.parts[0].mesh.bounds();
    assert!((prim_mesh.bounds.min.x - orig_bb.min.x).abs() < 1e-3);
    assert!((prim_mesh.bounds.max.x - orig_bb.max.x).abs() < 1e-3);
    assert!((prim_mesh.bounds.min.y - orig_bb.min.y).abs() < 1e-3);
    assert!((prim_mesh.bounds.max.y - orig_bb.max.y).abs() < 1e-3);
    assert!((prim_mesh.bounds.min.z - orig_bb.min.z).abs() < 1e-3);
    assert!((prim_mesh.bounds.max.z - orig_bb.max.z).abs() < 1e-3);

    // Also verify proportional transform & symmetry don't panic
    let mut sym_mesh = primitives::cube(Vec3::ONE, Vec3::ZERO, 2);
    let right_v = select::select_verts(
        &sym_mesh,
        &VertQuery {
            x: Some(CoordRange::Exact(0.5)),
            y: Some(CoordRange::Exact(0.5)),
            z: Some(CoordRange::Exact(0.5)),
            eps: 1e-2,
            ..Default::default()
        },
    )
    .unwrap();
    ops::move_verts(
        &mut sym_mesh,
        &right_v,
        Vec3::new(0.2, 0.0, 0.0),
        &TransformOpts { falloff_radius: 0.3, symmetry: Some(Axis::X), ..Default::default() },
    );
    let bb = sym_mesh.bounds();
    assert!((bb.max.x - 0.7).abs() < 1e-3);
    assert!((bb.min.x + 0.7).abs() < 1e-3);
    let _ = ModelPart::new("dummy", BMesh::new());
    let _ = ModelMaterial::default();
}
