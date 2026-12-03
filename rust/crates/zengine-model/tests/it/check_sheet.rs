use std::collections::BTreeMap;

use zengine_math::Vec3;
use zengine_model::bmesh::MorphTarget;
use zengine_model::check::{self, CheckOpts};
use zengine_model::document::{ModelDocument, ModelPart};
use zengine_model::ops::{self, ExtrudeOpts};
use zengine_model::primitives;
use zengine_model::render_sheet::{SheetMode, SheetOpts, ViewSpec, render_document_sheet};
use zengine_model::select::{self, DirSpec, FaceQuery};

#[test]
fn check_detects_holes_inverted_normals_zfight_floating_and_self_intersect() {
    // 1. Clean cube passes
    let clean = primitives::cube(Vec3::ONE, Vec3::ZERO, 1);
    let rep = check::check_mesh(&clean, &CheckOpts::default());
    assert!(rep.passed, "clean cube must pass: {:?}", rep.issues);
    assert!(rep.issues.is_empty(), "clean cube should have 0 warnings: {:?}", rep.issues);

    // 2. Delete one face -> fails with `holes`
    let mut holed = clean.clone();
    let f0 = holed.face_ids().next().unwrap();
    holed.remove_face(f0);
    let rep = check::check_mesh(&holed, &CheckOpts::default());
    assert!(!rep.passed);
    assert!(rep.issues.iter().any(|i| i.code == "holes" && !i.locations.is_empty()));

    // 3. Flip all faces -> fails with `inverted_normals`
    let mut inv = clean.clone();
    for f in inv.face_ids().collect::<Vec<_>>() {
        inv.flip_face(f);
    }
    let rep = check::check_mesh(&inv, &CheckOpts::default());
    assert!(!rep.passed);
    assert!(rep.issues.iter().any(|i| i.code == "inverted_normals"));

    // 4. Multi-part assembly with floating part + z-fighting overlapping part
    let mut doc = ModelDocument::new("Assembly");
    doc.parts.push(ModelPart::new("Base", primitives::cube(Vec3::ONE, Vec3::ZERO, 1)));
    // Floating cube far away
    doc.parts.push(ModelPart::new("Floater", primitives::cube(Vec3::new(0.2, 0.2, 0.2), Vec3::new(3.0, 0.0, 0.0), 1)));
    // Coplanar overlapping slab on top face (y = +0.5)
    doc.parts.push(ModelPart::new("ZFighter", primitives::plane(0.5, 0.5, 1, 1, Vec3::new(0.0, 0.5, 0.0))));

    let arep = check::check_assembly(&doc, &CheckOpts { closed: false, expected_islands: None, ..Default::default() });
    assert!(arep.issues.iter().any(|i| i.code == "floating"), "expected floating warning: {:?}", arep.issues);
    assert!(arep.issues.iter().any(|i| i.code == "zfight"), "expected zfight warning: {:?}", arep.issues);

    // 5. Self-intersecting mesh: extrude top face straight down through the bottom!
    let mut si = primitives::cube(Vec3::ONE, Vec3::ZERO, 1);
    let top = select::select_faces(&si, &FaceQuery { facing: Some(DirSpec::Axis("+Y".into())), ..Default::default() })
        .unwrap();
    ops::extrude_faces(
        &mut si,
        &top,
        &ExtrudeOpts { offset: Some([0.0, -2.0, 0.0]), scale: Some(0.5), ..Default::default() },
    )
    .unwrap();
    let srep = check::check_mesh(&si, &CheckOpts::default());
    assert!(
        srep.issues.iter().any(|i| i.code == "self_intersect"),
        "expected self_intersect warning: {:?}",
        srep.issues
    );
}

#[test]
fn compare_snapshot_catches_lost_weights_and_morphs() {
    let mut m = primitives::cube(Vec3::ONE, Vec3::ZERO, 1);
    let mut deltas = BTreeMap::new();
    for v in m.vert_ids().collect::<Vec<_>>() {
        m.vert_mut(v).unwrap().weights = vec![(0, 1.0)];
        deltas.insert(v, Vec3::new(0.0, 0.1, 0.0));
    }
    m.morphs.push(MorphTarget { name: "Smile".into(), default_weight: 0.0, deltas });
    let snap = m.snapshot();

    // Valid edit: move a single vertex
    let v0 = m.vert_ids().next().unwrap();
    m.vert_mut(v0).unwrap().pos += Vec3::new(0.05, 0.0, 0.0);
    let ok = check::compare_snapshot(&m, &snap, true);
    assert!(ok.passed, "valid vertex move must pass compare: {:?}", ok.issues);
    assert_eq!(ok.moved_verts, 1);

    // Destructive edit: wipe morphs & weights -> must FAIL
    m.morphs.clear();
    m.vert_mut(v0).unwrap().weights.clear();
    let bad = check::compare_snapshot(&m, &snap, true);
    assert!(!bad.passed);
    assert!(bad.issues.iter().any(|i| i.code == "lost_morph"));
    assert!(bad.issues.iter().any(|i| i.code == "lost_weights"));
}

#[test]
fn cpu_sheet_renderer_generates_multiview_png_with_highlight_and_ref() {
    let mut m = primitives::quadsphere(0.5, 2, Vec3::ZERO);
    let top = select::select_faces(
        &m,
        &FaceQuery { facing: Some(DirSpec::Axis("+Y".into())), tol_deg: 35.0, ..Default::default() },
    )
    .unwrap();
    m.tag_faces("crown", &top);
    let mut doc = ModelDocument::new("Sphere");
    doc.parts.push(ModelPart::new("Body", m));

    let dir = tempfile::tempdir().unwrap();
    // Create a tiny reference PNG to test reference tiling too!
    let ref_png = dir.path().join("ref.png");
    image::RgbImage::from_pixel(64, 64, image::Rgb([120, 180, 210])).save(&ref_png).unwrap();

    let out_png = dir.path().join("sheet.png");
    let report = render_document_sheet(
        &doc,
        &SheetOpts {
            views: vec![
                ViewSpec::Named("front".into()),
                ViewSpec::Named("side".into()),
                ViewSpec::Named("top".into()),
                ViewSpec::Named("persp".into()),
            ],
            tile_size: 256,
            mode: SheetMode::Clay,
            wireframe: true,
            highlight: vec!["crown".into()],
            refs: vec![ref_png],
            ..Default::default()
        },
        &out_png,
    )
    .unwrap();

    assert!(out_png.is_file());
    assert_eq!(report.views.len(), 4);
    assert_eq!(report.refs_loaded, 1);
    let loaded = image::open(&out_png).unwrap().to_rgb8();
    assert_eq!(loaded.width(), report.width);
    assert_eq!(loaded.height(), report.height);
    // Verify red highlight pixels exist in the rendered image!
    let has_highlight = loaded.pixels().any(|p| p[0] > 180 && p[1] < 80 && p[2] < 80);
    assert!(has_highlight, "sheet must render red highlighted faces");
}
