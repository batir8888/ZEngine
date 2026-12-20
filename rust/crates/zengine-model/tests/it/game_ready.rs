use zengine_math::Vec3;
use zengine_model::bake::{self, BakeMapKind, BakeOpts};
use zengine_model::check::{self, CheckOpts};
use zengine_model::document::{ModelDocument, ModelPart, Modifier};
use zengine_model::lod::{self, DecimateOpts};
use zengine_model::modifiers;
use zengine_model::primitives;
use zengine_model::uv::{self, UnwrapMethod};

#[test]
fn lscm_unwrap_and_pack_produce_clean_non_overlapping_atlas() {
    // Organic closed quadsphere -> auto equator seam -> 2 low-distortion LSCM hemispheres packed in [0,1]^2!
    let mut sphere = primitives::quadsphere(0.5, 2, Vec3::ZERO);
    let rep = uv::unwrap(&mut sphere, UnwrapMethod::Lscm, 4, 512).unwrap();
    assert!(rep.islands >= 2, "closed sphere should split into >= 2 UV islands, got {}", rep.islands);
    assert_eq!(rep.out_of_bounds_faces, 0, "all UVs must fit in [0, 1]^2");
    assert_eq!(rep.zero_area_faces, 0, "no degenerate UV faces");
    assert_eq!(rep.overlapping_pairs, 0, "packed LSCM islands must not overlap");
    assert!(rep.coverage > 0.2, "UV coverage should be substantial, got {}", rep.coverage);

    // Box unwrap on a cube
    let mut cube = primitives::cube(Vec3::ONE, Vec3::ZERO, 1);
    let brep = uv::unwrap(&mut cube, UnwrapMethod::Box, 4, 512).unwrap();
    assert_eq!(brep.out_of_bounds_faces, 0);
    assert_eq!(brep.overlapping_pairs, 0);
}

#[test]
fn qem_decimate_and_lod_chain_preserve_shape_and_bounds() {
    let hi = primitives::quadsphere(0.5, 3, Vec3::ZERO);
    let hi_tris = hi.describe().estimated_tris;
    assert!(hi_tris >= 700);

    let lo = lod::decimate(&hi, &DecimateOpts { ratio: 0.25, ..Default::default() });
    let lo_tris = lo.describe().estimated_tris;
    assert!(lo_tris < hi_tris / 2, "decimated tris ({lo_tris}) should be well below half of {hi_tris}");
    assert!(lo_tris >= 16);

    // Check mesh stays closed & manifold and preserves approximate bounding box!
    let chk = check::check_mesh(&lo, &CheckOpts { check_contacts: false, ..Default::default() });
    assert!(chk.passed, "decimated mesh must stay valid: {:?}", chk.issues);
    let bb = lo.bounds();
    assert!((bb.max.x - 0.5).abs() < 0.08 && (bb.min.x + 0.5).abs() < 0.08);

    // Multi-level LOD generation in document
    let mut doc = ModelDocument::new("Rock");
    doc.parts.push(ModelPart::new("Body", hi));
    let lods = lod::generate_lods(&mut doc, Some("Body"), &[0.5, 0.25, 0.1]).unwrap();
    assert_eq!(lods.len(), 3);
    assert!(lods[0].1 > lods[1].1 && lods[1].1 >= lods[2].1);
}

#[test]
fn bake_highpoly_subdiv_to_lowpoly_cube_produces_valid_normal_ao_curvature_maps() {
    let mut low = primitives::cube(Vec3::ONE, Vec3::ZERO, 1);
    uv::unwrap(&mut low, UnwrapMethod::Box, 4, 256).unwrap();

    // Highpoly: beveled + subdivided cube!
    let high = modifiers::evaluate_modifiers(
        &primitives::cube(Vec3::ONE, Vec3::ZERO, 1),
        &[
            Modifier::Bevel { width: 0.08, segments: 2, profile: 0.5, angle_deg: 60.0, edge_tag: None },
            Modifier::Subdivision { levels: 1, use_creases: false },
        ],
    )
    .unwrap();

    let maps = [BakeMapKind::Normal, BakeMapKind::AmbientOcclusion, BakeMapKind::Curvature, BakeMapKind::Height];
    let opts = BakeOpts {
        width: 128,
        height: 128,
        cage_offset: 0.1,
        max_ray_dist: 0.4,
        padding_px: 4,
        ao_samples: 12,
        ao_radius: 0.5,
    };
    let (baked, rep) = bake::bake_maps(&low, &high, &maps, &opts).unwrap();
    assert_eq!(baked.len(), 4);
    assert!(rep.texels_baked > 2000, "expected >2000 baked texels, got {}", rep.texels_baked);
    assert!(rep.ray_hits > rep.fallback_hits, "most texels should hit via cage ray");

    // Verify Normal map actually captured non-flat beveled edge gradients (not all [128,128,255]).
    let normal_img = &baked[0].1;
    let non_flat =
        normal_img.pixels().filter(|p| (p[0] as i32 - 128).abs() > 12 || (p[1] as i32 - 128).abs() > 12).count();
    assert!(non_flat > 100, "baked normal map must capture highpoly bevel curvature, got {non_flat} non-flat pixels");

    // Save with ZEngine .meta files and verify both PNG and .meta exist!
    let dir = tempfile::tempdir().unwrap();
    let paths = bake::save_baked_maps(&baked, dir.path(), "crate", true).unwrap();
    assert_eq!(paths.len(), 4);
    assert!(dir.path().join("crate_normal.png.meta").is_file());
    let meta_text = std::fs::read_to_string(dir.path().join("crate_normal.png.meta")).unwrap();
    assert!(meta_text.contains("\"NormalMap\""));
    assert!(meta_text.contains("\"sRGB\": false"));
}

#[test]
fn model_pack_merges_multipart_prop_within_draw_call_budget_with_ao_and_lods() {
    use zengine_model::{ModelDocument, ModelMaterial, ModelPart, pack};

    let mut doc = ModelDocument::new("PropAsset");
    doc.materials = vec![
        ModelMaterial {
            name: "Wood".into(),
            base_color: [0.55, 0.35, 0.18, 1.0],
            roughness: 0.75,
            ..Default::default()
        },
        ModelMaterial {
            name: "Steel".into(),
            base_color: [0.7, 0.72, 0.75, 1.0],
            metallic: 0.9,
            roughness: 0.25,
            ..Default::default()
        },
        ModelMaterial { name: "Glass".into(), base_color: [0.8, 0.9, 1.0, 0.4], roughness: 0.05, ..Default::default() },
    ];

    let mut body = primitives::cube(Vec3::new(1.0, 0.8, 0.6), Vec3::ZERO, 2);
    for f in body.face_ids().collect::<Vec<_>>() {
        body.face_mut(f).unwrap().material = 0;
    }
    let mut trim = primitives::cube(Vec3::new(1.04, 0.12, 0.64), Vec3::new(0.0, 0.35, 0.0), 2);
    for f in trim.face_ids().collect::<Vec<_>>() {
        trim.face_mut(f).unwrap().material = 1;
    }
    let mut lens = primitives::cube(Vec3::new(0.25, 0.25, 0.1), Vec3::new(0.0, 0.0, 0.35), 1);
    for f in lens.face_ids().collect::<Vec<_>>() {
        lens.face_mut(f).unwrap().material = 2;
    }

    doc.parts.push(ModelPart::new("Body", body));
    doc.parts.push(ModelPart::new("Trim", trim));
    doc.parts.push(ModelPart::new("Lens", lens));

    // Keeping Glass separate (2 draw calls) must fail if max_draw_calls = 1.
    let too_tight = pack::PackOpts {
        name: "PropPacked".into(),
        keep_materials: vec![2],
        max_draw_calls: 1,
        max_atlases: 2,
        atlas_size: 256,
        ..Default::default()
    };
    assert!(pack::pack_asset(&mut doc.clone(), &too_tight).is_err());

    // Pack all 3 parts into 1 draw call + 1 atlas with AO bake and 2 LODs.
    let rep = pack::pack_asset(
        &mut doc,
        &pack::PackOpts {
            name: "PropPacked".into(),
            max_draw_calls: 1,
            max_atlases: 1,
            atlas_size: 256,
            lod_ratios: vec![0.5, 0.25],
            bake_ao: true,
            ..Default::default()
        },
    )
    .unwrap();
    assert!(rep.within_budget);
    assert_eq!(rep.source_parts, 3);
    assert_eq!(rep.draw_calls, 1);
    assert_eq!(rep.atlases, 1);
    assert_eq!(rep.lods, 2);
    assert!(rep.texels_per_meter > 10.0);
    assert!(doc.part("PropPacked").is_some());
    assert!(doc.materials[0].albedo_texture.is_some());
    assert!(doc.materials[0].occlusion_texture.is_some());
}
