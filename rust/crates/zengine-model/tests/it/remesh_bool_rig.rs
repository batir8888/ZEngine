use std::collections::BTreeMap;

use zengine_math::Vec3;
use zengine_model::boolean::{self, BoolOp};
use zengine_model::check::{self, CheckOpts};
use zengine_model::document::{ModelDocument, ModelPart};
use zengine_model::glb::export_glb_file;
use zengine_model::primitives::{self, CapMode};
use zengine_model::remesh::{self, VoxelRemeshOpts};
use zengine_model::render_sheet::{SheetMode, SheetOpts, render_document_sheet};
use zengine_model::rig::{self, AutoSkinOpts, RigTemplate};
use zengine_model::sculpt::{self, SculptOp};

#[test]
fn voxel_remesh_fuses_overlapping_character_limbs_into_watertight_all_quad_base() {
    let torso = primitives::quadsphere(0.35, 2, Vec3::new(0.0, 1.0, 0.0));
    let head = primitives::quadsphere(0.22, 2, Vec3::new(0.0, 1.48, 0.0));
    let fused = remesh::voxel_remesh_many(
        &[&torso, &head],
        &VoxelRemeshOpts {
            voxel_size: 0.06,
            smooth_union_k: 0.08,
            smooth_iterations: 2,
            project_to_source: false,
            max_grid_res: 64,
        },
    )
    .unwrap();

    let sum = fused.describe();
    assert!(sum.faces > 100);
    assert_eq!(sum.tris, 0, "Surface Nets voxel remesh must emit 100% quads");
    assert_eq!(sum.ngons, 0);
    assert_eq!(sum.boundary_edges, 0, "voxel remesh must be watertight");
    assert_eq!(sum.non_manifold_edges, 0, "voxel remesh must be manifold");
    let chk = check::check_mesh(&fused, &CheckOpts { check_contacts: false, ..Default::default() });
    assert!(chk.passed, "remeshed organic blockout must pass check: {:?}", chk.issues);
}

#[test]
fn csg_coincident_and_touching_surfaces_have_a_single_owner() {
    let a = primitives::cube(Vec3::new(1., 1., 1.), Vec3::ZERO, 1);
    for offset in [0., 0.0000003] {
        let b = primitives::cube(Vec3::new(1., 1., 1.), Vec3::new(offset, 0., 0.), 1);
        for mode in [BoolOp::Union, BoolOp::Intersection, BoolOp::Difference] {
            let result = boolean::boolean(&a, &b, mode, false).unwrap();
            if mode == BoolOp::Difference {
                assert_eq!(result.face_count(), 0);
            } else {
                assert_eq!(result.describe().boundary_edges, 0);
                assert_eq!(result.describe().non_manifold_edges, 0);
                assert!((signed_vol(&result) - 1.).abs() < 1e-5);
            }
        }
        let b = primitives::cube(Vec3::new(1., 1., 1.), Vec3::new(1. + offset, 0., 0.), 1);
        let result = boolean::boolean(&a, &b, BoolOp::Union, false).unwrap();
        assert_eq!(result.describe().boundary_edges, 0);
        assert_eq!(result.describe().non_manifold_edges, 0);
        assert!((signed_vol(&result) - 2.).abs() < 1e-5);
        assert_eq!(boolean::boolean(&a, &b, BoolOp::Intersection, false).unwrap().face_count(), 0);
    }
}

#[test]
fn csg_interpolates_both_uv_sets_and_keeps_source_labels() {
    let mut a = primitives::cube(Vec3::new(1., 1., 1.), Vec3::ZERO, 1);
    let b = primitives::cube(Vec3::new(0.6, 0.6, 2.), Vec3::new(0.3, 0.3, 0.), 1);
    let faces = a.face_ids().collect::<Vec<_>>();
    a.tag_faces("stock", &faces);
    a.tag_edges("border", &a.edge_ids().collect::<Vec<_>>());
    a.tag_verts("corners", &a.vert_ids().collect::<Vec<_>>());
    for id in faces {
        let f = a.face_mut(id).unwrap();
        f.material = 2;
        for corner in &mut f.loops {
            corner.uv1 = corner.uv * 0.5 + zengine_math::Vec2::new(0.1, 0.25);
        }
    }
    for id in a.edge_ids().collect::<Vec<_>>() {
        let e = a.edge_mut(id).unwrap();
        e.crease = 0.75;
        e.seam = true;
    }
    let result = boolean::boolean(&a, &b, BoolOp::Difference, false).unwrap();
    assert!(result.edge_ids().any(|e| result.edge(e).unwrap().seam && result.edge(e).unwrap().crease == 0.75));
    assert!(result.face_tags["stock"].len() > 6);
    assert!(result.edge_tags["border"].len() >= 8);
    assert_eq!(result.vert_tags["corners"].len(), 6);
    for id in result.face_ids() {
        let f = result.face(id).unwrap();
        assert_eq!(result.face_tags["stock"].contains(&id), f.material == 2);
        if f.material == 2 {
            for corner in &f.loops {
                let expected = corner.uv * 0.5 + zengine_math::Vec2::new(0.1, 0.25);
                assert!((corner.uv1.x - expected.x).abs() < 1e-5 && (corner.uv1.y - expected.y).abs() < 1e-5);
            }
        }
    }
}

#[test]
fn csg_boolean_difference_and_union_work_on_hard_surface_shapes() {
    let block = primitives::cube(Vec3::new(1.0, 1.0, 1.0), Vec3::ZERO, 1);
    let cutter = primitives::cube(Vec3::new(0.6, 0.6, 2.0), Vec3::new(0.3, 0.3, 0.0), 1);

    let notched = boolean::boolean(&block, &cutter, BoolOp::Difference, true).unwrap();
    assert!(notched.face_count() >= 10);
    let vol_block = signed_vol(&block);
    let vol_notched = signed_vol(&notched);
    assert!(
        vol_notched > 0.5 && vol_notched < vol_block - 0.1,
        "notched cube volume ({vol_notched}) should be strictly smaller than unit cube ({vol_block})"
    );

    let united = boolean::boolean(&block, &cutter, BoolOp::Union, true).unwrap();
    let vol_united = signed_vol(&united);
    assert!(vol_united > vol_block + 0.1, "union volume ({vol_united}) should exceed single block ({vol_block})");
}

#[test]
fn humanoid_rig_auto_skin_morph_split_pose_sheet_and_lossless_glb_reimport() {
    // Build a simple humanoid pillar character (legs + torso + arms + head) via voxel union!
    let torso =
        primitives::cylinder(0.16, 0.18, 0.55, 12, 2, CapMode::Strip, CapMode::Strip, Vec3::new(0.0, 1.18, 0.0))
            .unwrap();
    let head = primitives::quadsphere(0.14, 2, Vec3::new(0.0, 1.62, 0.0));
    let leg_l =
        primitives::cylinder(0.07, 0.08, 0.92, 10, 2, CapMode::Strip, CapMode::Strip, Vec3::new(0.10, 0.46, 0.0))
            .unwrap();
    let leg_r =
        primitives::cylinder(0.07, 0.08, 0.92, 10, 2, CapMode::Strip, CapMode::Strip, Vec3::new(-0.10, 0.46, 0.0))
            .unwrap();
    let arm_l = primitives::cube(Vec3::new(0.65, 0.12, 0.12), Vec3::new(0.48, 1.40, 0.0), 2);
    let arm_r = primitives::cube(Vec3::new(0.65, 0.12, 0.12), Vec3::new(-0.48, 1.40, 0.0), 2);

    let mut body = remesh::voxel_remesh_many(
        &[&torso, &head, &leg_l, &leg_r, &arm_l, &arm_r],
        &VoxelRemeshOpts {
            voxel_size: 0.06,
            smooth_union_k: 0.03,
            smooth_iterations: 2,
            project_to_source: false,
            max_grid_res: 48,
        },
    )
    .unwrap();

    // 1. Build humanoid rig template & auto-skin!
    let skel = rig::build_skeleton_template(&RigTemplate::Humanoid { height: 1.75 });
    assert_eq!(skel.bones.len(), 21);
    let skinned = rig::auto_skin(&mut body, &skel, &AutoSkinOpts::default()).unwrap();
    assert_eq!(skinned, body.vert_count());

    // Verify a vertex near the head is dominated by Head/Neck, not Foot!
    let top_v = body.vert_ids().max_by(|&a, &b| body.pos(a).y.total_cmp(&body.pos(b).y)).unwrap();
    let top_weights = &body.vert(top_v).unwrap().weights;
    assert!(!top_weights.is_empty());
    let head_idx = skel.find_bone("Head").unwrap() as u16;
    assert_eq!(top_weights[0].0, head_idx, "crown vertex should be weighted primarily to Head bone");

    // 2. Create a symmetric morph target by sculpting a copy and splitting L/R!
    let mut smiling = body.clone();
    sculpt::apply_sculpt(
        &mut smiling,
        &SculptOp::Inflate {
            center: [0.0, 1.58, 0.12],
            radius: 0.12,
            amount: 0.03,
            falloff: Default::default(),
            symmetry: None,
            mask_tag: None,
        },
    )
    .unwrap();
    let moved = rig::create_morph_from_diff(&mut body, &smiling, "Smile").unwrap();
    assert!(moved > 0);
    rig::split_morph_lr(&mut body, "Smile", 0.04).unwrap();
    assert_eq!(body.morphs.len(), 3); // Smile, Smile_L, Smile_R

    // 3. Render posed weight-heatmap contact sheet + export GLB + lossless re-import!
    let mut doc = ModelDocument::new("Hero");
    doc.skeleton = skel.clone();
    doc.parts.push(ModelPart::new("Body", body));

    let dir = tempfile::tempdir().unwrap();
    let mut pose = BTreeMap::new();
    pose.insert("UpperArm_L".into(), [0.0, 0.0, -45.0]);
    pose.insert("UpperArm_R".into(), [0.0, 0.0, 45.0]);
    let sheet_path = dir.path().join("hero_posed.png");
    render_document_sheet(
        &doc,
        &SheetOpts { tile_size: 256, mode: SheetMode::Weights, pose, ..Default::default() },
        &sheet_path,
    )
    .unwrap();
    assert!(sheet_path.is_file());

    let glb_path = dir.path().join("Hero.glb");
    export_glb_file(&doc, &glb_path).unwrap();
    let imported = zengine_anim::load_gltf(&glb_path, "hero-guid").unwrap();
    let prim_mesh = imported.meshes[0].primitives[0].mesh.as_ref().unwrap();

    // Lossless re-import back into BMesh preserves skin weights and all 3 morph targets!
    let reimported = rig::bmesh_from_render_meshes(&[(0, prim_mesh)], 1e-5, true);
    assert!(reimported.describe().has_skin_weights);
    assert_eq!(reimported.morphs.len(), 3);
}

fn signed_vol(m: &zengine_model::BMesh) -> f32 {
    let r = m.to_single_mesh("v", 60.0);
    let mut v6 = 0.0f32;
    for t in r.indices.as_chunks::<3>().0 {
        let (a, b, c) = (
            r.vertices[t[0] as usize].position,
            r.vertices[t[1] as usize].position,
            r.vertices[t[2] as usize].position,
        );
        v6 += a.dot((b - a).cross(c - a));
    }
    v6 / 6.0
}
