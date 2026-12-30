use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use zengine_math::{Quat, Vec3};
use zengine_model::{
    BMesh, ModelDocument, ModelPart, MorphTarget,
    calibration::Calibration,
    glb::export_glb_bytes,
    inspect::Inspect,
    primitives::cube,
    recipe::{RecipeStep, execute_step},
    reference_fit::Request,
    render_sheet::{SheetOpts, ViewSpec, render_document_sheet},
};

fn xyz(p: Vec3) -> [f32; 3] {
    [p.x, p.y, p.z]
}

fn model(mesh: BMesh) -> ModelDocument {
    let mut doc = ModelDocument::new("Subject");
    doc.parts.push(ModelPart::new("Body", mesh));
    doc
}

fn calibration_landmarks(ortho: bool, outlier: bool) -> Value {
    let eye = Vec3::new(1.7, -0.5, -4.);
    let target = Vec3::new(0.25, 0.12, 0.1);
    let forward = (target - eye).normalize();
    let right = Vec3::new(0.2, 1., 0.).cross(forward).normalize();
    let up = forward.cross(right);
    let mut landmarks = Vec::new();
    for x in [-0.9, 0., 0.9] {
        for y in [-0.5, 0.5] {
            for z in [-0.85, 0., 0.85] {
                let p = Vec3::new(x, y, z);
                let d = p - eye;
                let half = if ortho { 2.25 } else { d.dot(forward) * (55f32 * 0.5).to_radians().tan() };
                let pixel = [256. * (1. + d.dot(right) / half), 256. * (1. - d.dot(up) / half)];
                landmarks.push(json!({"point":xyz(p),"pixel":pixel}));
            }
        }
    }
    if outlier {
        landmarks[4]["pixel"] = json!([42, 443]);
    }
    json!({"projection":"auto","tile_size":512,"landmarks":landmarks})
}

fn solve(opts: Value) -> zengine_model::Result<Value> {
    let request: Calibration = serde_json::from_value(opts).unwrap();
    request.solve(&ModelDocument::new("Ref"))
}

fn save(dir: &Path, name: &str, bytes: impl AsRef<[u8]>) {
    std::fs::write(dir.join(name), bytes).unwrap();
}

fn gallery() -> Option<PathBuf> {
    std::env::var_os("ZENGINE_MODEL_PREVIEWS").map(PathBuf::from)
}

#[test]
fn calibrates_rolled_translated_views_and_reuses_them_for_sheet_picking() {
    let doc = model(cube(Vec3::ONE * 2., Vec3::ZERO, 1));
    let temp = tempfile::tempdir().unwrap();
    for ortho in [false, true] {
        let input = calibration_landmarks(ortho, false);
        let calibration = solve(input.clone()).unwrap();
        assert_eq!(calibration["projection"], if ortho { "orthographic" } else { "perspective" });
        assert_eq!(calibration["depth_observable"], !ortho);
        assert!(calibration["rms_px"].as_f64().unwrap() < 0.001, "{calibration}");
        let view = &calibration["view"];
        if ortho {
            assert!((view["ortho_height_m"].as_f64().unwrap() - 4.5).abs() < 0.0001);
        } else {
            assert!((view["fov_y_deg"].as_f64().unwrap() - 55.).abs() < 0.001, "{view}");
            assert!((view["eye"][2].as_f64().unwrap() + 4.).abs() < 0.0001);
        }
        let path = temp.path().join("view.png");
        let opts: SheetOpts = serde_json::from_value(json!({"views":[view],"picks":[[256,256]]})).unwrap();
        let report = render_document_sheet(&doc, &opts, &path).unwrap();
        let hit = report.hits.first().unwrap().as_ref().unwrap();
        assert_eq!(hit.part.as_deref(), Some("Body"));
        assert!((hit.world[2] + 1.).abs() < 1e-4);
        if !ortho && let Some(dir) = gallery() {
            save(&dir, "calibration.json", serde_json::to_vec_pretty(&input).unwrap());
            save(&dir, "solved.json", serde_json::to_vec_pretty(&calibration).unwrap());
            std::fs::copy(path, dir.join("calibrated.png")).unwrap();
        }
    }
}

#[test]
fn calibration_ignores_outliers_and_rejects_unsolvable_frames() {
    let robust = solve(calibration_landmarks(false, true)).unwrap();
    assert_eq!(robust["inliers"], 17, "{robust}");
    assert_eq!(robust["observations"][4]["inlier"], false);
    assert!((robust["view"]["fov_y_deg"].as_f64().unwrap() - 55.).abs() < 0.5);
    let mut flat = calibration_landmarks(false, false);
    for l in flat["landmarks"].as_array_mut().unwrap() {
        l["point"][2] = json!(0.);
    }
    assert!(solve(flat).is_err());
    let mut sparse = calibration_landmarks(false, false);
    sparse["projection"] = json!("perspective");
    sparse["landmarks"].as_array_mut().unwrap().truncate(5);
    assert!(solve(sparse).is_err());
    for bad in [
        json!({"fov_y_deg":35,"ortho_height_m":2}),
        json!({"fov_y_deg":0}),
        json!({"ortho_height_m":-1}),
        json!({"up":[0,0,1],"fov_y_deg":42}),
    ] {
        let mut frame = json!({"label":"Bad","eye":[0,0,-1],"target":[0,0,0],"up":[0,1,0]});
        frame.as_object_mut().unwrap().extend(bad.as_object().unwrap().clone());
        assert!(serde_json::from_value::<ViewSpec>(frame).is_err());
    }
}

#[test]
fn calibrates_tilted_planes_and_off_center_distorted_photographs() {
    for ortho in [true, false] {
        let mut opts = calibration_landmarks(ortho, false);
        opts["projection"] = json!(if ortho { "orthographic" } else { "perspective" });
        opts["image_size"] = json!([960, 512]);
        opts["principal_px"] = json!([428, 270]);
        opts["radial"] = json!([0.06, 0.01]);
        let marks = opts["landmarks"].as_array_mut().unwrap();
        for mark in marks.iter_mut() {
            let x = mark["pixel"][0].as_f64().unwrap() - 256.;
            let y = mark["pixel"][1].as_f64().unwrap() - 256.;
            let r2 = (x * x + y * y) / (256. * 256.);
            let scale = 1. + r2 * (0.06 + r2 * 0.01);
            mark["pixel"] = json!([428. + x * scale, 270. + y * scale]);
        }
        let result = solve(opts.clone()).unwrap();
        assert!(result["rms_px"].as_f64().unwrap() < 0.002, "{result}");
        let _: ViewSpec = serde_json::from_value(result["view"].clone()).unwrap();
        opts["landmarks"].as_array_mut().unwrap().retain(|m| m["point"][2].as_f64() == Some(0.));
        opts["planar"] = json!(true);
        let result = solve(opts.clone()).unwrap();
        assert!(result["rms_px"].as_f64().unwrap() < 0.002, "{result}");
        opts["radial"] = json!([-1., 0.]);
        assert!(solve(opts).is_err());
    }
}

fn camera(side: bool) -> Value {
    json!({"label":if side{"Right"}else{"Front"},"eye":if side{[4,0,0]}else{[0,0,-4]},"target":[0,0,0],"up":[0,1,0],"ortho_height_m":4})
}

fn fixtures(root: &Path) -> (ModelDocument, Value) {
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../docs/modeling");
    let recipe = serde_json::from_slice(&std::fs::read(source.join("reference-target.json")).unwrap()).unwrap();
    let doc = zengine_model::recipe::execute_recipe(&recipe).unwrap().0;
    let opts = serde_json::from_slice(&std::fs::read(source.join("reference-fit.json")).unwrap()).unwrap();
    let folder = root.join("References");
    std::fs::create_dir_all(&folder).unwrap();
    for file in ["front.png", "side.png", "occluded.png"] {
        std::fs::copy(source.join("references").join(file), folder.join(file)).unwrap();
    }
    (doc, opts)
}

#[test]
fn fits_separate_color_regions_in_two_views_replays_without_images_and_detects_stale_geometry() {
    let temp = tempfile::tempdir().unwrap();
    let (doc, opts) = fixtures(temp.path());
    let request: Request = serde_json::from_value(opts.clone()).unwrap();
    let output = request.run(&doc, temp.path(), true).unwrap();
    if let Some(dir) = gallery() {
        let folder = dir.join("refs");
        std::fs::create_dir_all(&folder).unwrap();
        save(&folder, "fit.json", serde_json::to_vec_pretty(&opts).unwrap());
        save(&folder, "report.json", serde_json::to_vec_pretty(&output.report).unwrap());
        save(&folder, "Subject.zmodel", doc.to_json_string().unwrap());
        output.save(&folder.join("fit.png")).unwrap();
    }
    assert!(output.save(&temp.path().join("model.zmodel")).is_err());
    assert!(output.save(&temp.path().join("References/front.png")).is_err());
    assert_eq!(output.report["targets"][0]["before"][0]["ignored_pixels"], 51 * 38);
    for target in output.report["targets"].as_array().unwrap() {
        let trace = target["loss_px"].as_array().unwrap();
        assert!(trace.array_windows().all(|[a, b]| b.as_f64() < a.as_f64()));
        let before = target["before"].as_array().unwrap();
        let after = target["after"].as_array().unwrap();
        for (start, end) in before.iter().zip(after) {
            let a = start["silhouette"]["iou"].as_f64().unwrap();
            let b = end["silhouette"]["iou"].as_f64().unwrap();
            assert!(b > a + 0.1 && b > 0.98, "{target}");
        }
    }
    let mut applied = doc.clone();
    let step = RecipeStep::ApplyFit(Box::new(output.step));
    execute_step(&mut applied, 0, &step).unwrap();
    assert_eq!(applied.parts[2].mesh, doc.parts[2].mesh);
    assert_ne!(applied.parts[0].mesh, doc.parts[0].mesh);
    // A close silhouette alone can hide a badly pinched surface at the poles.
    // The sample masks are projections of two ellipsoids of known dimensions.
    for (i, radii, dy) in [(0, Vec3::new(0.75, 0.95, 0.55), 0.), (1, Vec3::new(0.55, 0.46, 0.4), 0.04)] {
        let mesh = &applied.parts[i].mesh;
        let errors = mesh
            .vert_ids()
            .map(|id| {
                let p = mesh.pos(id);
                (Vec3::new(p.x / radii.x, (p.y - dy) / radii.y, p.z / radii.z).length() - 1.).abs()
            })
            .collect::<Vec<_>>();
        let mean = errors.iter().sum::<f32>() / (errors.len() as f32);
        let peak = errors.into_iter().fold(0., f32::max);
        println!("{} radial error mean {mean:.5} max {peak:.5}", applied.parts[i].name);
        assert!(mean < 0.02 && peak < 0.06);
        assert!(output.report["targets"][i]["aligned_steps"].as_u64().unwrap() > 0);
        let check = zengine_model::check::check_mesh(mesh, &Default::default());
        assert!(check.passed, "{check:?}");
    }
    if let Some(dir) = gallery() {
        let opts: SheetOpts = serde_json::from_value(
            json!({"views":["front","persp","top","persp_back"], "tile_size":384,"wireframe":false,"mode":"color"}),
        )
        .unwrap();
        render_document_sheet(&applied, &opts, &dir.join("refs").join("fit-shaded.png")).unwrap();
    }
    let bytes = export_glb_bytes(&applied).unwrap();
    temp.close().unwrap();
    let stored = serde_json::to_string(&step).unwrap();
    assert!(!stored.contains("front.png"));
    let mut replay = ModelDocument::from_json_str(&doc.to_json_string().unwrap()).unwrap();
    execute_step(&mut replay, 0, &serde_json::from_str(&stored).unwrap()).unwrap();
    assert!(bytes == export_glb_bytes(&replay).unwrap());
    assert!(execute_step(&mut replay, 1, &step).is_err());
    assert!(bytes == export_glb_bytes(&replay).unwrap());
    let mut mismatched = doc;
    let first = mismatched.parts[1].mesh.face_ids().next().unwrap();
    mismatched.parts[1].mesh.flip_face(first);
    let saved = mismatched.to_json_string().unwrap();
    assert!(execute_step(&mut mismatched, 0, &step).is_err());
    assert_eq!(saved, mismatched.to_json_string().unwrap());
}

#[test]
fn diagnostics_emit_world_corrections_and_preserve_matching_landmarks_and_pins() {
    let mut doc = model(cube(Vec3::ONE, Vec3::ZERO, 1));
    let ids = doc.parts[0].mesh.vert_ids().collect::<Vec<_>>();
    doc.parts[0].mesh.tag_verts("asymmetric", &ids[2..]);
    let first = doc.parts[0].mesh.pos(ids[0]);
    let second = doc.parts[0].mesh.pos(ids[1]);
    let req = json!({"tile_size":256,"iterations":0,"targets":[{
    "part":"Body","protect":["asymmetric"],"locked":[1],"views":[
        {"view":camera(false),"landmarks":[
            {"vertex":0,"target":[128.+first.x*64.+9.,128.-first.y*64.]},
            {"vertex":1,"target":[128.+second.x*64.,128.-second.y*64.-4.]}
        ]},
        {"view":camera(true),"landmarks":[{"vertex":0,"target":[128.+first.z*64.,128.-first.y*64.]}]}
    ]}]});
    let solve = |data: Value| serde_json::from_value::<Request>(data).unwrap().run(&doc, Path::new("."), false);
    let diagnostics = solve(req.clone()).unwrap();
    let report = &diagnostics.report["targets"][0];
    assert_eq!(report["protected"], 7);
    assert_eq!(report["moved"], 0);
    assert_eq!(report["support"]["unobserved"], 6);
    assert_eq!(report["support"]["corrections"][0]["vertex"], 0);
    assert!(report["support"]["corrections"][0]["world_delta_m"][0].as_f64().unwrap() > 0.);
    let mut active = req;
    active["iterations"] = json!(12);
    let result = solve(active.clone()).unwrap();
    assert_eq!(result.report["moved"], 1);
    let mut after = doc.clone();
    result.step.apply(&mut after).unwrap();
    let delta = after.parts[0].mesh.pos(ids[0]) - first;
    assert!((delta.x - 9. / 64.).abs() < 0.01 && delta.y.abs() < 1e-6 && delta.z.abs() < 1e-6, "{delta:?}");
    assert_eq!(after.parts[0].mesh.pos(ids[1]), second);
    active["targets"][0]["protect"] = json!(["absent"]);
    assert!(solve(active).is_err());
}

#[test]
fn fitting_stops_at_thin_obstacles_even_when_a_step_would_cross_them() {
    let mut doc = model(cube(Vec3::ONE, Vec3::ZERO, 1));
    doc.parts.push(ModelPart::new("Coat", cube(Vec3::new(0.01, 2., 2.), Vec3::RIGHT * 0.55, 1)));
    let landmarks = doc.parts[0]
        .mesh
        .vert_ids()
        .enumerate()
        .map(|(i, id)| {
            let p = doc.parts[0].mesh.pos(id);
            json!({"vertex":i,"target":[128.+p.x*64.+10.,128.-p.y*64.]})
        })
        .collect::<Vec<_>>();
    let mut opts =
        json!({"tile_size":256,"targets":[{"part":"Body","views":[{"view":camera(false),"landmarks":landmarks}]}]});
    let run =
        |input: Value| serde_json::from_value::<Request>(input).unwrap().run(&doc, Path::new("."), false).unwrap();
    let result = run(opts.clone());
    assert!(result.report["targets"][0]["blocked_steps"].as_u64().unwrap() > 0);
    let mut after = doc.clone();
    result.step.apply(&mut after).unwrap();
    assert!(after.parts[0].mesh.bounds().max.x <= 0.545);
    opts["avoid_intersections"] = json!(false);
    let mut after = doc.clone();
    run(opts).step.apply(&mut after).unwrap();
    assert!(after.parts[0].mesh.bounds().max.x > 0.6);
}

fn inspect(mesh: &BMesh, opts: Value) -> Value {
    let request: Inspect = serde_json::from_value(json!({"limit":1,"symmetry":opts})).unwrap();
    request.run(&model(mesh.clone()), Some("Body")).unwrap()["symmetry"].clone()
}

fn step(doc: &mut ModelDocument, op: Value) -> zengine_model::Result<usize> {
    let cmd = serde_json::from_value(op).unwrap();
    let report = execute_step(doc, 0, &cmd)?;
    Ok(report.details["changed"])
}

#[test]
fn infers_rotated_boundary_and_completes_only_the_unprotected_island() {
    let mut mesh = cube(Vec3::new(1., 1.5, 0.8), Vec3::RIGHT * 0.5, 1);
    let cap = mesh.face_ids().find(|&f| mesh.face_normal(f).x < -0.9).unwrap();
    mesh.remove_face(cap);
    mesh.cleanup_loose();
    let rotation = Quat::angle_axis(37., Vec3::new(1., 2., 3.));
    let offset = Vec3::new(0.7, 0.3, -0.4);
    let axis = rotation.rotate(Vec3::RIGHT);
    let corner = mesh.vert_ids().find(|&v| mesh.pos(v).x > 0.5).unwrap();
    mesh.vert_mut(corner).unwrap().weights = vec![(0, 1.)];
    mesh.tag_verts("tip", &[corner]);
    mesh.morphs.push(MorphTarget { name: "Widen".into(), default_weight: 0., deltas: [(corner, axis * 0.05)].into() });
    let face = mesh.face_ids().find(|&f| mesh.face_normal(f).x > 0.9).unwrap();
    mesh.tag_faces("side", &[face]);
    let edge = mesh.face_edges(face)[0];
    mesh.edge_mut(edge).unwrap().seam = true;
    mesh.edge_mut(edge).unwrap().crease = 0.75;
    mesh.tag_edges("crease", &[edge]);
    for id in mesh.vert_ids().collect::<Vec<_>>() {
        mesh.vert_mut(id).unwrap().pos = offset + rotation.rotate(mesh.pos(id));
    }
    let estimate = inspect(&mesh, json!({}));
    assert_eq!(estimate["source"], "boundary");
    assert_eq!(estimate["negative"], 0);
    assert_eq!(estimate["on_plane"], 4);
    assert!((estimate["offset_m"].as_f64().unwrap() - axis.dot(offset) as f64).abs() < 1e-5);
    let badge = cube(Vec3::ONE * 0.15, offset + axis * 1.25, 1);
    let ids = mesh.append(&badge, 0);
    mesh.tag_verts("badge", &ids.values().copied().collect::<Vec<_>>());
    let mut doc = model(mesh);
    let before = doc.clone();
    let op = json!({"op":"symmetrize","part":"Body","plane":{"protect":["badge"]},"mode":"complete"});
    assert_eq!(step(&mut doc, op).unwrap(), 4);
    let mesh = &doc.parts[0].mesh;
    assert_eq!(mesh.vert_count(), 20);
    assert_eq!(mesh.face_count(), 16);
    assert_eq!(mesh.describe().non_manifold_edges, 0);
    assert_eq!(mesh.describe().boundary_edges, 0);
    assert_eq!(mesh.face_tags["side"].len(), 2);
    assert_eq!(mesh.vert_tags["badge"].len(), 8);
    assert_eq!(mesh.edge_tags["crease"].len(), 2);
    assert!(
        mesh.edge_tags["crease"].iter().all(|&id| mesh.edge(id).unwrap().seam && mesh.edge(id).unwrap().crease == 0.75)
    );
    assert_eq!(mesh.vert_tags["tip"].len(), 2);
    assert!(mesh.vert_tags["tip"].iter().all(|&id| mesh.vert(id).unwrap().weights == [(0, 1.)]));
    let sum = mesh.morphs[0].deltas.values().fold(Vec3::ZERO, |a, &b| a + b);
    assert!(sum.length() < 1e-6);
    assert_eq!(mesh.morphs[0].deltas.len(), 2);
    for &f in &mesh.face_tags["side"] {
        assert!(mesh.face_normal(f).dot(mesh.face_center(f) - offset) > 0.99);
    }
    if let Some(dir) = gallery() {
        let opts: SheetOpts =
            serde_json::from_value(json!({"views":["persp","front"],"tile_size":320,"highlight":["side"]})).unwrap();
        zengine_model::review::render_pair(&before, &doc, &opts, &dir.join("mirror.png")).unwrap();
    }
}

#[test]
fn finds_principal_axes_and_balances_noisy_surfaces_without_touching_a_locked_tip() {
    let mut mesh = cube(Vec3::new(2., 1.5, 0.65), Vec3::ZERO, 2);
    let rotation = Quat::angle_axis(49., Vec3::new(0.4, 0.6, 0.2));
    let shift = Vec3::new(1.7, -0.2, 0.5);
    for id in mesh.vert_ids().collect::<Vec<_>>() {
        mesh.vert_mut(id).unwrap().pos = shift + rotation.rotate(mesh.pos(id));
    }
    let inferred = inspect(&mesh, json!({}));
    assert_eq!(inferred["source"], "surface");
    assert!(inferred["reflected_rms_m"].as_f64().unwrap() < 1e-5, "{inferred}");
    let mut mesh = cube(Vec3::new(2., 1.4, 0.7), Vec3::ZERO, 3);
    let plus = mesh.vert_ids().filter(|&id| mesh.pos(id).x > 0.99).collect::<Vec<_>>();
    let protected = plus[0];
    let moving = plus[plus.len() / 2];
    mesh.vert_mut(protected).unwrap().pos.x += 0.19;
    mesh.vert_mut(moving).unwrap().pos.x += 0.08;
    mesh.tag_verts("keep", &[protected]);
    let fixed = mesh.pos(protected);
    let plane = json!({"normal":"+X","offset_m":0.,"protect":["keep"]});
    let mut doc = model(mesh);
    let command = json!({"op":"symmetrize","part":"Body","mode":"balance","plane":plane,"strength":0.7});
    assert!(step(&mut doc, command).unwrap() > 0);
    assert_eq!(doc.parts[0].mesh.pos(protected), fixed);
    assert!(doc.parts[0].mesh.pos(moving).x < 1.07);
    let saved = doc.to_json_string().unwrap();
    let impossible = json!({"op":"symmetrize","part":"Body","mode":"complete","plane":plane});
    assert!(step(&mut doc, impossible).is_err());
    assert_eq!(doc.to_json_string().unwrap(), saved);
}

#[test]
fn completion_preserves_individual_pins_on_the_replaced_side() {
    let mut mesh = cube(Vec3::ONE, Vec3::ZERO, 2);
    let pin = mesh.vert_ids().find(|&v| mesh.pos(v).x < -0.49).unwrap();
    mesh.vert_mut(pin).unwrap().pos.x -= 0.075;
    let pos = mesh.pos(pin);
    mesh.vert_mut(pin).unwrap().weights = vec![(0, 1.)];
    mesh.tag_verts("keep", &[pin]);
    let mut doc = model(mesh);
    step(
        &mut doc,
        json!({"op":"symmetrize","part":"Body","mode":"complete","keep_positive":true,
        "plane":{"normal":"+X","offset_m":0,"pin":["keep"]}}),
    )
    .unwrap();
    let result = &doc.parts[0].mesh;
    assert_eq!(result.vert_tags["keep"].len(), 1);
    let id = *result.vert_tags["keep"].first().unwrap();
    assert_eq!(result.pos(id), pos);
    assert_eq!(result.vert(id).unwrap().weights, [(0, 1.)]);
    assert_eq!(result.describe().boundary_edges, 0);
}

#[test]
fn completion_clips_a_closed_mesh_and_keeps_split_edge_attributes() {
    let mut mesh = cube(Vec3::ONE, Vec3::ZERO, 1);
    let edge = mesh
        .edge_ids()
        .find(|&id| {
            let [a, b] = mesh.edge(id).unwrap().verts;
            (mesh.pos(a).x - mesh.pos(b).x).abs() > 0.9
        })
        .unwrap();
    mesh.edge_mut(edge).unwrap().sharp = true;
    mesh.tag_edges("ridge", &[edge]);
    let mut doc = model(mesh);
    let command = json!({"op":"symmetrize","part":"Body","mode":"complete","keep_positive":true,
        "plane":{"normal":"+X","offset_m":0.1}});
    step(&mut doc, command).unwrap();
    let mesh = &doc.parts[0].mesh;
    let summary = mesh.describe();
    assert_eq!(summary.boundary_edges, 0);
    assert_eq!(summary.non_manifold_edges, 0);
    assert_eq!(summary.quads, 10);
    assert!((summary.dimensions[0] - 0.8).abs() < 1e-5);
    assert_eq!(mesh.edge_tags["ridge"].len(), 2);
    assert!(mesh.edge_tags["ridge"].iter().all(|&e| mesh.edge(e).unwrap().sharp));
}

#[test]
fn alpha_masks_crops_and_ignored_pixels_share_the_sheet_frame() {
    let root = tempfile::tempdir().unwrap();
    let doc = model(cube(Vec3::ONE, Vec3::ZERO, 1));
    let image = image::RgbaImage::from_fn(280, 280, |x, y| {
        let inside = (104..168).contains(&x) && (108..172).contains(&y);
        image::Rgba([0, 0, 0, if inside { 255 } else { 0 }])
    });
    image.save(root.path().join("alpha.png")).unwrap();
    let mask = json!({"source":"alpha.png","crop":[8,12,256,256]});
    let options = json!({"targets":[{"part":"Body","views":[{"view":camera(false),"mask":mask}]}]});
    let run = |request: Value| {
        let parsed: Request = serde_json::from_value(request).unwrap();
        parsed.run(&doc, root.path(), false)
    };
    let report = run(options.clone()).unwrap().report;
    assert_eq!(report["targets"][0]["before"][0]["silhouette"]["iou"], 1.);
    assert_eq!(report["targets"][0]["accepted"], 0);
    assert_eq!(report["moved"], 0);
    for bad in [
        json!({"source":"alpha.png","crop":[45,24,256,256]}),
        json!({"source":"alpha.png","alpha":false}),
        json!({"source":"alpha.png","crop":[8,12,0,256]}),
        json!("absent.png"),
    ] {
        let mut copy = options.clone();
        copy["targets"][0]["views"][0]["mask"] = bad;
        assert!(run(copy).is_err());
    }
    let mut hidden = options.clone();
    hidden["targets"][0]["views"][0]["ignore"] = mask;
    assert!(run(hidden).is_err());
    let mut duplicate = options;
    let item = duplicate["targets"][0].clone();
    duplicate["targets"].as_array_mut().unwrap().push(item);
    assert!(run(duplicate).is_err());
}
