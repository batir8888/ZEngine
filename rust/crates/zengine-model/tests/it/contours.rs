use serde_json::json;
use zengine_math::Vec3;
use zengine_model::{
    ModelDocument, VertId,
    contour::{Pointer, Session},
    recipe::{execute_recipe, execute_step},
    render_sheet::{SheetOpts, render_document_sheet},
};
fn panel() -> ModelDocument {
    let recipe=serde_json::from_value(json!({"steps":[{"op":"patch","name":"Panel","controls":[[[-1,1,0],[1,1,0]],[[-1,-1,0],[1,-1,0]]],"resolution":[10,10]}]})).unwrap();
    execute_recipe(&recipe).unwrap().0
}
fn square(path: &std::path::Path) {
    let mut image = image::RgbaImage::new(100, 100);
    for y in 10..90 {
        for x in 10..90 {
            image.put_pixel(x, y, image::Rgba([255, 0, 50, 255]));
        }
    }
    image.save(path).unwrap();
}
#[test]
fn drag_is_provisional_snapped_and_replayable() {
    let doc = panel();
    let opts = serde_json::from_value(json!({"views":["front","persp"],"tile_size":256})).unwrap();
    let mut s = Session::new(doc, opts).unwrap();
    let pt = Pointer {
        part: "Panel".into(),
        view: 0,
        at: [232., 124.],
        radius: 48.,
        snap_px: 8.,
        all_edges: false,
        protect: vec![],
        match_px: None,
    };
    let before = s.tiles(0., true).unwrap();
    let snap = s.begin(pt.clone()).unwrap();
    assert!((snap[0] - 236.47).abs() < 0.1);
    let highlighted = s.tiles(0., true).unwrap();
    assert_ne!(before[0], highlighted[0]);
    s.drag([225., 133.]).unwrap();
    let provisional = s.tiles(0., true).unwrap();
    assert_ne!(provisional[1], highlighted[1]);
    s.finish(false);
    assert_eq!(before, s.tiles(0., true).unwrap());
    assert!(!s.undo());
    s.begin(pt).unwrap();
    s.drag([240., 80.]).unwrap();
    s.drag([225., 133.]).unwrap();
    assert_eq!(provisional, s.tiles(0., true).unwrap());
    s.finish(true);
    let committed = s.document().to_json_string().unwrap();
    let rebuilt = execute_recipe(s.document().recipe.as_ref().unwrap()).unwrap().0;
    assert_eq!(committed, rebuilt.to_json_string().unwrap());
    assert!(s.undo());
    assert_eq!(before, s.tiles(0., true).unwrap());
    assert!(s.redo());
    assert_eq!(committed, s.document().to_json_string().unwrap());
}
#[test]
fn registered_reference_locks_correct_edges() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mask.png");
    square(&path);
    let opts =
        serde_json::from_value(json!({"views":["front"],"refs":[path],"compare":{"alpha":true},"tile_size":256}))
            .unwrap();
    let mut s = Session::new(panel(), opts).unwrap();
    let mut pt = Pointer {
        part: "Panel".into(),
        view: 0,
        at: [232., 124.],
        radius: 48.,
        snap_px: 8.,
        all_edges: false,
        protect: vec![],
        match_px: Some(2.),
    };
    assert!(s.begin(pt.clone()).is_err());
    pt.match_px = None;
    s.begin(pt).unwrap();
    s.drag([211., 124.]).unwrap();
    s.finish(true);
    let overlay = s.tiles(1., false).unwrap();
    assert_eq!(overlay[0].get_pixel(231, 124).0, [255, 0, 50]);
}
#[test]
fn simultaneous_fit_uses_all_views_and_freezes_matches() {
    let mut doc = panel();
    let step=serde_json::from_value(json!({"op":"fit_landmarks","part":"Panel","radius":1.0,"lock_radius":0.08,
        "views":[{"frame":{"view":"front","tile_size":256},"landmarks":[{"vertex":60,"target":[139,135]},{"vertex":61,"target":[150,128]}]},
        {"frame":{"view":"side","tile_size":256},"landmarks":[{"vertex":60,"target":[145,135]}]}]})).unwrap();
    execute_step(&mut doc, 0, &step).unwrap();
    let expected = Vec3::new(11., -7., 17.) * (2.36 / 256.);
    assert!((doc.parts[0].mesh.pos(VertId(60)) - expected).length() < 1e-5);
    assert!((doc.parts[0].mesh.pos(VertId(61)) - Vec3::new(0.2, 0., 0.)).length() < 1e-6);
    assert!((doc.parts[0].mesh.pos(VertId(59)) - Vec3::new(-0.2, 0., 0.)).length() > 0.01);
}
#[test]
fn regional_contours_and_vertex_landmarks_track_evaluated_projection() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mask.png");
    square(&path);
    let out = dir.path().join("report.png");
    let mut doc = panel();
    let opts: SheetOpts = serde_json::from_value(json!({"views":["front","back"],"tile_size":256,"refs":[path,path],
        "compare":{"alpha":true,"overlay":0.75,"regions":[{"view":0,"name":"Face","rect":[0,0,256,140],
          "landmarks":[{"name":"lip","part":"Panel","vertex":60,"target":[50,50]}]},
          {"view":1,"name":"Hem","rect":[0,155,255,90]}]}}))
    .unwrap();
    let reports = render_document_sheet(&doc, &opts, &out).unwrap().comparisons;
    assert_eq!(reports[0].regions[0].contour_max_px, Some(0.));
    assert_eq!(reports[0].regions[0].landmarks[0].distance_px, 0.);
    assert_eq!(reports[1].regions[0].name, "Hem");
    assert!(image::open(&out).unwrap().to_rgb8().get_pixel(100, 115)[0] > 180);
    doc.parts[0].scale.x = 0.6;
    doc.parts[0].mesh.vert_mut(VertId(60)).unwrap().pos.y = 0.1;
    let reports = render_document_sheet(&doc, &opts, &out).unwrap().comparisons;
    let r = &reports[0].regions[0];
    assert!(r.contour_mean_px.unwrap() > 12.);
    assert!((r.contour_max_px.unwrap() - 43.).abs() < 1.1);
    assert!((r.landmarks[0].error_px[1] + 10.85).abs() < 0.1);
    assert!((r.iou.unwrap() - 0.6).abs() < 0.02);
}

#[test]
fn picked_landmarks_share_drag_history_and_replay_without_reference_images() {
    let opts = serde_json::from_value(json!({"views":["front","side"],"tile_size":256})).unwrap();
    let mut session = Session::new(panel(), opts).unwrap();
    let home = session.document().to_json_string().unwrap();
    let pick = session.pick("Panel", 0, [127., 129.]).unwrap();
    assert_eq!(pick.vertex, 60);
    assert_eq!(pick.projections, vec![Some([128., 128.]), Some([128., 128.])]);
    assert!((pick.metres_per_pixel - 2.36 / 256.).abs() < 1e-6);
    let request = json!({"part":"Panel","views":[[{"vertex":pick.vertex,"target":[139.,135.]}],
        [{"vertex":pick.vertex,"target":[145.,135.]}]],"radius":0.5});
    assert!(session.fit(serde_json::from_value(request).unwrap()).unwrap() > 0);
    let expected = Vec3::new(11., -7., 17.) * pick.metres_per_pixel;
    assert!((session.document().parts[0].mesh.pos(VertId(60)) - expected).length() < 1e-5);
    let fitted = session.document().to_json_string().unwrap();
    let point = serde_json::from_value(json!({"part":"Panel","view":0,"at":[232.,124.],"radius":48.})).unwrap();
    session.begin(point).unwrap();
    session.drag([225., 133.]).unwrap();
    session.finish(true);
    let edited = session.document().to_json_string().unwrap();
    let rebuilt = execute_recipe(session.document().recipe.as_ref().unwrap()).unwrap().0;
    assert_eq!(edited, rebuilt.to_json_string().unwrap());
    assert!(session.undo());
    assert_eq!(fitted, session.document().to_json_string().unwrap());
    assert!(session.undo());
    assert_eq!(home, session.document().to_json_string().unwrap());
    assert!(session.redo() && session.redo());
    assert_eq!(edited, session.document().to_json_string().unwrap());
}

#[test]
fn shallow_camera_angle_still_recovers_landmark_depth() {
    let mut doc = panel();
    // A one-degree stereo pair leaves the depth poorly conditioned.
    let dx = 0.1_f32;
    let dz = 0.35_f32;
    let px = 256. / 2.36;
    let angle = 1f32.to_radians();
    let u = 128. + dx * px;
    let u2 = 128. + (dx * angle.cos() + dz * angle.sin()) * px;
    let step = serde_json::from_value(json!({"op":"fit_landmarks","part":"Panel","radius":0.4,"tolerance_px":0.01,
        "views":[{"frame":{"view":"front","tile_size":256},"landmarks":[{"vertex":60,"target":[u,128]}]},
        {"frame":{"view":{"label":"Stereo","azimuth_deg":1,"elevation_deg":0},"tile_size":256},
         "landmarks":[{"vertex":60,"target":[u2,128]}]}]}))
    .unwrap();
    execute_step(&mut doc, 0, &step).unwrap();
    let pos = doc.parts[0].mesh.pos(VertId(60));
    assert!((pos - Vec3::new(dx, 0., dz)).length() < 0.0001, "{pos:?}");
}
