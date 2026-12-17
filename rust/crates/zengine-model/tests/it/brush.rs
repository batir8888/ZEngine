use image::{RgbImage, Rgba, RgbaImage};
use serde_json::{Value, json};
use std::{fs, path::Path};
use zengine_math::Vec3;
use zengine_model::{
    ModelDocument, ModelPart,
    brush::{Resolver, command},
    glb::export_glb_bytes,
    paint::{Channel, map_image},
    primitives,
    recipe::{execute_step, execute_with_history},
    schema::validate_in,
};

fn panel() -> Value {
    json!({"op":"patch","name":"Panel","controls":[[[-0.05,0.05,0],[0.05,0.05,0]],
        [[-0.05,-0.05,0],[0.05,-0.05,0]]],"resolution":[4,4]})
}
fn sample() -> Value {
    json!({"op":"pbr_paint","part":"Panel","size":128,"radius":0.007,
        "points":[[-0.036,0,0],[0.036,0,0]],"stroke":{"seed":32},
        "brush":{"source":"Assets/Thread.zbrush.json","variant":"dark"}})
}
fn project(root: &Path) {
    fs::create_dir_all(root.join("Assets")).unwrap();
    RgbaImage::from_fn(11, 7, |x, y| {
        let c = if (1..=9).contains(&x) && (2..=4).contains(&y) { 255 } else { 0 };
        Rgba([x as u8 * 20, y as u8 * 40, 90, c])
    })
    .save(root.join("Assets/Tip.png"))
    .unwrap();
    let config = json!({"name":"Linen stitch","version":1,"tags":["cloth","seam"],
        "tip":{"source":"Assets/Tip.png","channel":"alpha","trim":true},
        "stroke":{"mode":"repeat","step_mm":12,"orientation":"tangent","seed":44},
        "channels":{"albedo":[251,202,98],"roughness":0.31,"height":0.73},
        "variants":{"dark":{"channels":{"albedo":[91,22,17]},"stroke":{"step_m":0.016}},
            "blue":{"tip":{"source":"Assets/Tip.png","channel":"blue"},"channels":{"albedo":[0,0,225]}}}});
    command(root, "create", None, config, Some(&root.join("Assets/Thread.zbrush.json")), false).unwrap();
}

fn build(root: &Path, mut steps: Value) -> ModelDocument {
    Resolver::new(root).steps(&mut steps).unwrap();
    let recipe = serde_json::from_value(json!({"steps":steps})).unwrap();
    execute_with_history(&recipe, true).unwrap().0
}

#[test]
fn png_matrix_capture_and_processing_validate_before_writing() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    project(root);
    let dst = root.join("Assets/Local.zbrush.json");
    let input = "Assets/Tip.png";
    let import = |opts| command(root, "import", Some(input), opts, Some(&dst), false);
    let mask = || serde_json::from_slice::<Value>(&fs::read(&dst).unwrap()).unwrap()["tip"].clone();
    import(json!({"channel":"alpha","trim":true})).unwrap();
    assert_eq!(mask(), json!(vec![vec![255; 9]; 3]));
    import(json!({"channel":"red","rect":[4,0,4,1],"levels":[80,120],"invert":true})).unwrap();
    assert_eq!(mask(), json!([[255, 127, 0, 0]]));
    import(json!({"channel":"green","rect":[1,2,1,3],"threshold":120})).unwrap();
    assert_eq!(mask(), json!([[0], [255], [255]]));
    import(json!({"channel":"luminance","rect":[0,0,1,1]})).unwrap();
    assert_eq!(mask(), json!([[7]]));
    import(json!({"channel":"alpha","rect":[0,2,5,1],"center":[1.0,0.5]})).unwrap();
    assert_eq!(mask(), json!([[255, 255, 255, 0, 0]]));
    let before = fs::read(&dst).unwrap();
    for invalid in [
        json!({"trim":true,"typo":1}),
        json!({"levels":[25,0]}),
        json!({"channel":"pink"}),
        json!({"center":[-0.1,0.3]}),
        json!({"rect":[11,0,1,1]}),
        json!({"rect":[0,0,1,1]}),
        json!({"channels":{"roughness":1.1}}),
        json!({"stroke":{"mode":"repeat"}}),
    ] {
        assert!(import(invalid.clone()).is_err(), "accepted {invalid}");
        assert_eq!(fs::read(&dst).unwrap(), before);
    }
    fs::write(root.join("input.json"), "[[0,11],[43,255]]").unwrap();
    command(root, "import", Some("input.json"), json!({"name":"Byte grid"}), Some(&dst), false).unwrap();
    assert_eq!(mask(), json!([[0, 11], [43, 255]]));
    fs::write(root.join("input.json"), "[[0,11],[43]]").unwrap();
    assert!(command(root, "import", Some("input.json"), json!({}), Some(&dst), false).is_err());
    let doc = build(root, json!([panel(), sample()]));
    doc.save_file(&root.join("Panel.zmodel")).unwrap();
    command(
        root,
        "capture",
        Some("Panel.zmodel"),
        json!({"map":"albedo","channel":"green","rect":[0,0,4,4]}),
        Some(&dst),
        false,
    )
    .unwrap();
    assert_eq!(mask(), json!(vec![vec![255; 4]; 4]));
    command(
        root,
        "capture",
        Some("Panel.zmodel"),
        json!({"part":"Panel","size":128,"view":"front","rect":[43,50,24,28]}),
        Some(&dst),
        false,
    )
    .unwrap();
    assert_eq!(mask().as_array().unwrap().len(), 28);
    assert_eq!(mask()[0].as_array().unwrap().len(), 24);
    let dry = root.join("New/Test.zbrush.json");
    command(root, "import", Some(input), json!({"channel":"blue"}), Some(&dry), true).unwrap();
    assert!(!dry.parent().unwrap().exists());
}

#[test]
fn variants_and_png_are_frozen_once_and_survive_asset_removal_and_history() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    project(root);
    let mut second = sample();
    second["points"] = json!([[-0.036, 0.023, 0], [0.036, 0.023, 0]]);
    second["albedo"] = json!([13, 68, 31]);
    second["stroke"] = json!({"step_mm":12,"seed":107});
    let steps = json!([panel(), sample(), second]);
    let preflight = validate_in(root, &json!({"steps":steps}));
    assert_eq!(preflight["passed"], true, "{preflight}");
    let doc = build(root, steps);
    let text = doc.to_json_string().unwrap();
    let mut wire: Value = serde_json::from_str(&text).unwrap();
    let op = &wire["recipe"]["steps"][1];
    assert_eq!(op["brush"]["dependencies"].as_object().unwrap().len(), 2);
    assert_eq!(op["brush"]["version"], 1);
    assert_eq!(op["brush"]["seed"], 32);
    assert_eq!(op["brush"]["variant"], "dark");
    assert_eq!(op["albedo"], json!([91, 22, 17]));
    assert_eq!(op["stroke"]["step_m"], 0.016);
    assert!(op["stroke"]["step_mm"].is_null());
    let op = &wire["recipe"]["steps"][2];
    assert_eq!(op["stroke"]["step_mm"], 12.);
    assert_eq!(op["brush"]["seed"], 107);
    assert_eq!(op["albedo"], json!([13, 68, 31]));
    assert_eq!(wire["brush_masks"].as_array().unwrap().len(), 1);
    assert_eq!(text.matches("\"mask_id\"").count(), 4);
    let glb = export_glb_bytes(&doc).unwrap();
    assert_eq!(&glb[..4], b"glTF");
    let encoded = String::from_utf8_lossy(&glb);
    for marker in ["crc32:", ".zbrush.json", "brush_masks", "revisions", "Tip.png"] {
        assert!(!encoded.contains(marker), "{marker} in GLB");
    }
    assert!(encoded.contains("image/png"));
    let expected = map_image(&doc, 0, Channel::Albedo).unwrap();
    for file in ["Assets/Thread.zbrush.json", "Assets/Tip.png"] {
        fs::remove_file(root.join(file)).unwrap();
    }
    let mut restored = ModelDocument::from_json_str(&text).unwrap();
    assert_eq!(restored.to_json_string().unwrap(), text);
    restored.navigate("undo", None, None).unwrap();
    assert!(map_image(&restored, 0, Channel::Albedo).unwrap() != expected);
    restored.navigate("redo", None, None).unwrap();
    assert!(map_image(&restored, 0, Channel::Albedo).unwrap() == expected);
    assert_eq!(export_glb_bytes(&restored).unwrap(), glb);
    let frozen = restored.history.show(None).unwrap()["paint"][0].clone();
    assert_eq!(frozen["alpha"][0].as_array().unwrap().len(), 9);
    assert!(validate_in(root, &json!({"steps":[panel(),frozen]}))["passed"] == true);
    wire["brush_masks"] = json!([]);
    assert!(ModelDocument::from_json_str(&wire.to_string()).is_err());
    let missing = validate_in(root, &json!({"steps":[panel(),sample()]}));
    assert_eq!(missing["passed"], false);
    assert!(missing["issues"][0]["message"].as_str().unwrap().contains("Thread.zbrush.json"));
}

#[test]
fn portable_export_keeps_variants_and_rebuilds_in_an_empty_project() {
    let dir = tempfile::tempdir().unwrap();
    let dst = tempfile::tempdir().unwrap();
    project(dir.path());
    let key = "Assets/Thread.zbrush.json";
    let search =
        command(dir.path(), "list", None, json!({"query":"linen","tag":"seam","channel":"height"}), None, false)
            .unwrap();
    assert_eq!(search["brushes"].as_array().unwrap().len(), 1);
    let output = dst.path().join(key);
    command(dir.path(), "export", Some(key), json!({}), Some(&output), false).unwrap();
    assert!(!fs::read_to_string(&output).unwrap().contains(".png"));
    for variant in ["dark", "blue"] {
        let mut op = sample();
        op["brush"]["variant"] = json!(variant);
        let steps = json!([panel(), op]);
        let a = build(dir.path(), steps.clone());
        let b = build(dst.path(), steps);
        for slot in [Channel::Albedo, Channel::Height, Channel::Roughness] {
            assert!(map_image(&a, 0, slot).unwrap() == map_image(&b, 0, slot).unwrap());
        }
        assert_eq!(export_glb_bytes(&a).unwrap(), export_glb_bytes(&b).unwrap());
    }
    fs::remove_file(dir.path().join("Assets/Tip.png")).unwrap();
    let error = command(dir.path(), "inspect", Some(key), json!({}), None, false).unwrap_err();
    assert!(error.message.contains("Thread.zbrush.json") && error.message.contains("Tip.png"), "{error}");
}

#[test]
fn nested_paint_and_projected_strokes_support_named_and_custom_brushes() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    project(root);
    let steps = json!([panel(),
        {"op":"paint","part":"Panel","size":128,"channel":"roughness","layers":[{"layers":[{"strokes":[
            {"brush":"Assets/Thread.zbrush.json","points":[[-0.04,0,0],[0.04,0,0]],"radius":0.005}]}]}]},
        {"op":"project_paint","part":"Panel","frame":{"view":"front","tile_size":128},"paint":{"size":128,
            "layers":[{"strokes":[{"brush":"builtin:stitch","stroke":{"step_px":18,"seed":51},
                "color":[16,80,40],"points":[[12,64,0],[116,64,0]],"radius":8}]}]}}]);
    let preflight = validate_in(root, &json!({"steps":steps}));
    assert_eq!(preflight["passed"], true, "{preflight}");
    let doc = build(root, steps);
    assert!(map_image(&doc, 0, Channel::Roughness).unwrap().pixels().any(|p| p[0] == 79));
    assert!(map_image(&doc, 0, Channel::Albedo).unwrap().pixels().any(|p| p[0] < 100));
    let text = doc.to_json_string().unwrap();
    let wire: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(wire["brush_masks"].as_array().unwrap().len(), 2);
    let mut next = ModelDocument::from_json_str(&text).unwrap();
    next.navigate("undo", None, None).unwrap();
    next.navigate("redo", None, None).unwrap();
    assert_eq!(next.to_json_string().unwrap(), text);
}

#[test]
fn library_and_swatch_outputs_use_real_paint_without_touching_target() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let gallery = root.join("gallery.png");
    let list = command(root, "list", None, json!({}), Some(&gallery), false).unwrap();
    assert_eq!(list["brushes"].as_array().unwrap().len(), 12);
    let image = image::open(&gallery).unwrap().to_rgb8();
    assert_eq!(image.dimensions(), (976, 804));
    for (i, preset) in list["brushes"].as_array().unwrap().iter().enumerate() {
        assert_eq!(preset["seed"], 1701);
        assert!(preset["channels"].as_array().unwrap().iter().any(|c| c == "albedo"));
        let x = 24 + (i % 3) as u32 * 316;
        let y = 68 + (i / 3) as u32 * 184;
        let tile = image::imageops::crop_imm(&image, x, y, 296, 128).to_image();
        assert!(tile.pixels().filter(|p| p[0] > 35).count() > 60, "empty preset {preset}");
    }
    project(root);
    let model = root.join("Panel.zmodel");
    build(root, json!([panel(), sample()])).save_file(&model).unwrap();
    let before = fs::read(&model).unwrap();
    for opts in [
        json!({"surface":"sphere","size":192,"map_size":256,"path":"curve"}),
        json!({"surface":"plane","path":"dot","size":192,"map_size":256}),
        json!({"model":"Panel.zmodel","part":"Panel","size":192,"path":"line"}),
    ] {
        let output = root.join("preview.png");
        let preview =
            || command(root, "preview", Some("Assets/Thread.zbrush.json"), opts.clone(), Some(&output), false).unwrap();
        let data = preview();
        assert!(data["report"]["painted_texels"].as_u64().unwrap() > 0);
        let bytes = fs::read(&output).unwrap();
        assert_eq!(image::image_dimensions(&output).unwrap(), (192, 192));
        preview();
        assert_eq!(fs::read(&output).unwrap(), bytes);
        assert_eq!(fs::read(&model).unwrap(), before);
    }
}

fn belt(split: bool, color: [u8; 3]) -> RgbImage {
    let mut mesh = primitives::plane(0.125, 0.0625, 16, 2, Vec3::ZERO);
    let bend = |x: f32| 0.006 * (x * 47.).cos();
    for id in mesh.vert_ids().collect::<Vec<_>>() {
        let p = mesh.pos(id);
        mesh.vert_mut(id).unwrap().pos = Vec3::new(p.x, bend(p.x), p.z);
    }
    // Move the two halves of the atlas to opposite sides of its boundary.
    // The sample positions in local space remain identical, including the seam.
    if split {
        for id in mesh.face_ids().collect::<Vec<_>>() {
            let face = mesh.face_mut(id).unwrap();
            let shift = if face.loops[0].uv.x < 0.5 { 0.5 } else { -0.5 };
            for corner in &mut face.loops {
                corner.uv.x += shift;
            }
        }
    }
    let mut doc = ModelDocument::new("Belt");
    doc.parts.push(ModelPart::new("Strap", mesh));
    let points: Vec<_> = (-7..=7)
        .map(|i| {
            let x = i as f32 / 128.;
            [x, bend(x), 0.]
        })
        .collect();
    let mut step = json!({"op":"pbr_paint","part":"Strap","points":points,"brush":"builtin:stitch","radius":0.0045,
        "size":256,"distance":"surface","stroke":{"step_mm":9.2},"albedo":color});
    Resolver::new(Path::new(".")).step(&mut step).unwrap();
    execute_step(&mut doc, 0, &serde_json::from_value(step).unwrap()).unwrap();
    let img = map_image(&doc, 0, Channel::Albedo).unwrap();
    if split { RgbImage::from_fn(256, 256, |x, y| *img.get_pixel((x + 128) % 256, y)) } else { img }
}

#[test]
fn stitch_phase_survives_a_real_uv_seam_and_thread_color_changes() {
    let intact = belt(false, [0, 80, 120]);
    let split = belt(true, [0, 80, 120]);
    let recolored = belt(true, [0, 235, 65]);
    assert!(intact == split);
    assert!(split.pixels().zip(recolored.pixels()).all(|(p, q)| p[0] == q[0]));
    assert!(split != recolored);
    for x in [127, 128] {
        assert!(split.get_pixel(x, 128)[0] < 140, "seam gap at {x}");
    }
    let count = (1..256).filter(|&x| split.get_pixel(x - 1, 128)[0] >= 225 && split.get_pixel(x, 128)[0] < 225).count();
    assert_eq!(count, 13);
}

#[test]
fn explicit_update_preserves_overrides_rejects_lost_edits_and_is_undoable() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    project(root);
    let key = "Assets/Thread.zbrush.json";
    let name = "Assets/Live.zmodel";
    let target = root.join(name);
    let mut second = sample();
    second["points"] = json!([[-0.036, 0.023, 0], [0.036, 0.023, 0]]);
    second["albedo"] = json!([13, 68, 31]);
    second["stroke"] = json!({"step_mm":12,"seed":107});
    let steps = json!([panel(), sample(), second]);
    let original = build(root, steps.clone());
    original.save_file(&target).unwrap();
    let users = || command(root, "users", Some(key), json!({}), None, false).unwrap();
    assert_eq!(users()["models"][0]["uses"][0]["stale"], false);
    let old = fs::read(&target).unwrap();
    let preview = root.join("update.png");
    let update = |apply, dry| {
        command(
            root,
            "update",
            Some(key),
            json!({"model":name,"apply":apply,
        "sheet":{"views":["front"],"mode":"color","tile_size":128,"wireframe":false}}),
            Some(&preview),
            dry,
        )
    };
    let path = root.join(key);
    let mut brush: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    brush["variants"]["dark"]["channels"]["albedo"] = json!([17, 132, 215]);
    brush["variants"]["dark"]["stroke"]["step_m"] = json!(0.009);
    fs::write(&path, brush.to_string()).unwrap();
    let data = users();
    let uses = &data["models"][0]["uses"];
    assert_eq!(uses.as_array().unwrap().len(), 2);
    assert_eq!(uses[0]["stale"], true);
    let dry = update(true, true).unwrap();
    assert_eq!(dry["applied"], false);
    assert!(!preview.exists());
    let report = update(false, false).unwrap();
    assert!(preview.exists());
    assert_eq!(report["updates"].as_array().unwrap().len(), 2);
    assert_eq!(report["updates"][1]["seed"], 107);
    assert_eq!(fs::read(&target).unwrap(), old);
    assert_eq!(update(true, false).unwrap()["applied"], true);
    let mut result = ModelDocument::load_file(&target).unwrap();
    let fresh = build(root, steps);
    assert_eq!(export_glb_bytes(&result).unwrap(), export_glb_bytes(&fresh).unwrap());
    assert_eq!(users()["models"][0]["uses"][0]["stale"], false);
    assert_eq!(update(true, false).unwrap()["applied"], false);
    result.navigate("undo", None, None).unwrap();
    assert_eq!(export_glb_bytes(&result).unwrap(), export_glb_bytes(&original).unwrap());
    result.parts[0].position.x += 0.1;
    result.save_file(&target).unwrap();
    let before = fs::read(&target).unwrap();
    assert!(update(true, false).unwrap_err().message.contains("direct edits"));
    assert_eq!(fs::read(&target).unwrap(), before);
}

#[test]
fn missing_variants_versions_malformed_tips_and_overrides_are_reported() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    project(root);
    for brush in [
        json!("builtin:unknown"),
        json!({"source":"Assets/Thread.zbrush.json","variant":"unavailable"}),
        json!({"source":"builtin:stitch","version":2}),
        json!({"source":"builtin:stitch","varaint":"a"}),
    ] {
        let mut op = sample();
        op["brush"] = brush;
        assert!(Resolver::new(root).step(&mut op).is_err());
    }
    let mut op = sample();
    op["stroke"] = json!({"stpe_mm":44});
    assert!(Resolver::new(root).step(&mut op).is_err());
    let path = root.join("Assets/Invalid.zbrush.json");
    for tip in [json!({"source":"Assets/Tip.png","chanell":"red"}), json!([[0, 0], [0, 0]]), json!([[255], [255, 46]])]
    {
        let brush = json!({"name":"Invalid","version":1,"tip":tip,"stroke":{"mode":"single"}});
        assert!(command(root, "create", None, brush, Some(&path), false).is_err());
        assert!(!path.exists());
    }
}
