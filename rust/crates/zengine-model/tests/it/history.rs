use serde_json::{Value, json};
use zengine_model::{
    ModelDocument,
    recipe::{execute_recipe, execute_step, execute_with_history},
};

#[test]
fn history_is_opt_in_and_embedded_paint_replays_across_branches() {
    let recipe = serde_json::from_str(include_str!("../../../../../docs/modeling/brush-tip.json")).unwrap();
    let plain = execute_recipe(&recipe).unwrap().0;
    assert!(!plain.to_json_string().unwrap().contains("\"history\""));
    let mut doc = execute_with_history(&recipe, true).unwrap().0;
    assert_eq!(doc.history.list()["head"], 2);
    assert_eq!(doc.history.show(None).unwrap()["paint"][0]["op"], "project_paint");
    let bytes = plain.textures[0].png_bytes.clone();
    assert!(doc.textures[0].png_bytes == bytes);
    doc.checkpoint("gold").unwrap();
    assert!(doc.checkpoint("gold").is_err());
    let mut doc = ModelDocument::from_json_str(&doc.to_json_string().unwrap()).unwrap();
    doc.navigate("undo", None, None).unwrap();
    assert!(doc.textures.is_empty());
    assert_eq!(doc.recipe.as_ref().unwrap().steps.len(), 1);
    let step = serde_json::from_value(json!({"op":"pbr_paint","part":"Panel","size":128,
        "points":[[-0.4,0,0],[0.4,0,0]],"radius":0.2,"hardness":1,"albedo":[11,98,255],"metallic":0.8,"roughness":0.2,
        "stroke":{"mode":"spray","seed":25}}))
    .unwrap();
    execute_step(&mut doc, 1, &step).unwrap();
    doc.recipe.as_mut().unwrap().steps.push(step.clone());
    doc.record_edit("pbr_paint", &[step]).unwrap();
    doc.checkpoint("blue").unwrap();
    let blue = doc.textures.clone();
    assert_eq!(blue.len(), 2);
    let mut doc = ModelDocument::from_json_str(&doc.to_json_string().unwrap()).unwrap();
    doc.navigate("undo", None, None).unwrap();
    assert!(doc.textures.is_empty());
    let saved = doc.to_json_string().unwrap();
    assert!(doc.navigate("redo", None, None).is_err());
    assert!(doc.navigate("switch", Some(500), None).is_err());
    assert_eq!(doc.to_json_string().unwrap(), saved);
    doc.navigate("redo", Some(2), None).unwrap();
    assert!(doc.textures[0].png_bytes == bytes);
    doc.navigate("switch", None, Some("blue")).unwrap();
    assert_eq!(doc.textures.len(), 2);
    for (a, b) in doc.textures.iter().zip(&blue) {
        assert!(a.png_bytes == b.png_bytes);
    }
    doc.navigate("switch", None, Some("start")).unwrap();
    assert!(doc.parts.is_empty());
    assert!(doc.navigate("undo", None, None).is_err());
    doc.navigate("switch", None, Some("gold")).unwrap();
    assert!(doc.textures[0].png_bytes == bytes);
}

#[test]
fn direct_edits_restore_source_maps_and_reject_corrupt_history() {
    let recipe = serde_json::from_str(include_str!("../../../../../docs/modeling/brush-tip.json")).unwrap();
    let mut doc = execute_recipe(&recipe).unwrap().0;
    doc.checkpoint("base").unwrap();
    let map = doc.textures[0].png_bytes.clone();
    doc.parts[0].position.y = 2.;
    doc.record_edit("move", &[]).unwrap();
    let encoded = doc.to_json_string().unwrap();
    let mut doc = ModelDocument::from_json_str(&encoded).unwrap();
    doc.navigate("undo", None, None).unwrap();
    assert!(doc.textures[0].png_bytes == map);
    assert_eq!(doc.parts[0].position.y, 0.);
    doc.navigate("redo", None, None).unwrap();
    assert_eq!(doc.parts[0].position.y, 2.);
    let mut bad: Value = serde_json::from_str(&encoded).unwrap();
    bad["history"]["revisions"][1]["parent"] = json!(1);
    assert!(ModelDocument::from_json_str(&bad.to_string()).is_err());
    bad["history"]["revisions"][1]["parent"] = json!(0);
    bad["history"]["revisions"][0]["state"]["deflate_base64"] = json!("AAAA");
    let mut damaged = ModelDocument::from_json_str(&bad.to_string()).unwrap();
    let saved = damaged.to_json_string().unwrap();
    assert!(damaged.navigate("undo", None, None).is_err());
    assert_eq!(saved, damaged.to_json_string().unwrap());
}

#[test]
fn edit_first_stroke_matches_clean_rebuild_and_reports_dirty_rect() {
    use zengine_model::{ModelPart, primitives, recipe::RecipeStep};

    let make_base = || {
        let mut doc = ModelDocument::new("DirtyTest");
        doc.parts.push(ModelPart::new("Panel", primitives::plane(2.0, 2.0, 4, 4, zengine_math::Vec3::ZERO)));
        doc
    };

    let s1: RecipeStep = serde_json::from_value(json!({
        "op": "pbr_paint", "part": "Panel", "size": 256,
        "points": [[-0.5, 0.0, -0.5], [-0.2, 0.0, -0.5]],
        "radius": 0.15, "hardness": 0.8,
        "albedo": [220, 60, 40], "roughness": 0.3, "metallic": 0.1
    }))
    .unwrap();
    let s1_edited: RecipeStep = serde_json::from_value(json!({
        "op": "pbr_paint", "part": "Panel", "size": 256,
        "points": [[-0.5, 0.0, -0.5], [-0.2, 0.0, -0.5]],
        "radius": 0.15, "hardness": 0.8,
        "albedo": [40, 180, 220], "roughness": 0.7, "metallic": 0.6
    }))
    .unwrap();
    let s2: RecipeStep = serde_json::from_value(json!({
        "op": "pbr_paint", "part": "Panel", "size": 256,
        "points": [[0.3, 0.0, 0.3], [0.5, 0.0, 0.5]],
        "radius": 0.12, "hardness": 0.9,
        "albedo": [250, 210, 50], "roughness": 0.2
    }))
    .unwrap();
    let s3: RecipeStep = serde_json::from_value(json!({
        "op": "pbr_paint", "part": "Panel", "size": 256,
        "points": [[-0.3, 0.0, 0.4], [0.1, 0.0, 0.4]],
        "radius": 0.10, "hardness": 0.8,
        "albedo": [90, 220, 110], "height": 0.8
    }))
    .unwrap();

    // Build with history and verify dirty_rect is strictly smaller than full atlas.
    let mut doc = make_base();
    doc.checkpoint("start").unwrap();
    for (idx, step) in [&s1, &s2, &s3].iter().enumerate() {
        let rep = execute_step(&mut doc, idx, step).unwrap();
        assert!(rep.details["dirty_w"] > 0 && rep.details["dirty_w"] < 128, "details={:?}", rep.details);
        assert!(rep.details["dirty_h"] > 0 && rep.details["dirty_h"] < 128, "details={:?}", rep.details);
        doc.record_edit("stroke", &[(*step).clone()]).unwrap();
    }

    // Edit the first stroke revision (rev 1) and replay via PaintBatch.
    let batch_rep = doc.edit_paint_revision(1, vec![s1_edited.clone()]).unwrap();
    assert_eq!(batch_rep.steps_applied, 3);
    assert!(!batch_rep.dirty_rects.is_empty());

    // Compare bit-for-bit against a clean rebuild from scratch.
    let mut clean = make_base();
    for (idx, step) in [&s1_edited, &s2, &s3].iter().enumerate() {
        execute_step(&mut clean, idx, step).unwrap();
    }
    assert_eq!(doc.textures.len(), clean.textures.len());
    for (a, b) in doc.textures.iter().zip(&clean.textures) {
        assert_eq!(a.png_bytes, b.png_bytes, "edited history replay must match clean rebuild bit-for-bit");
    }

    // Verify fast-forward redo matches exact state.
    doc.navigate("undo", None, None).unwrap();
    doc.navigate("undo", None, None).unwrap();
    doc.navigate("redo", None, None).unwrap();
    doc.navigate("redo", None, None).unwrap();
    for (a, b) in doc.textures.iter().zip(&clean.textures) {
        assert_eq!(a.png_bytes, b.png_bytes, "fast-forward redo must match clean rebuild bit-for-bit");
    }
}

#[test]
fn pbr_paint_and_batch_roll_back_atomically_on_channel_error() {
    use zengine_model::{ModelPart, paint, primitives, recipe::RecipeStep};

    let mut doc = ModelDocument::new("AtomicTest");
    doc.parts.push(ModelPart::new("Panel", primitives::plane(2.0, 2.0, 4, 4, zengine_math::Vec3::ZERO)));
    let ok_step: RecipeStep = serde_json::from_value(json!({
        "op": "pbr_paint", "part": "Panel", "size": 128,
        "points": [[0.0, 0.0, 0.0]], "radius": 0.2,
        "albedo": [200, 100, 50], "roughness": 0.4
    }))
    .unwrap();
    execute_step(&mut doc, 0, &ok_step).unwrap();
    let before_json = doc.to_json_string().unwrap();

    // Invalid second channel (out-of-range roughness = 2.5) must fail and leave albedo untouched.
    let bad_pbr: RecipeStep = serde_json::from_value(json!({
        "op": "pbr_paint", "part": "Panel", "size": 128,
        "points": [[0.0, 0.0, 0.0]], "radius": 0.2,
        "albedo": [10, 250, 10], "roughness": 2.5
    }))
    .unwrap();
    assert!(execute_step(&mut doc, 1, &bad_pbr).is_err());
    assert_eq!(doc.to_json_string().unwrap(), before_json);

    // Atomic batch rollback: valid step 1 followed by invalid step 2 rolls back step 1 as well.
    let valid_step: RecipeStep = serde_json::from_value(json!({
        "op": "pbr_paint", "part": "Panel", "size": 128,
        "points": [[0.2, 0.0, 0.2]], "radius": 0.15,
        "albedo": [10, 10, 250]
    }))
    .unwrap();
    assert!(paint::execute_paint_batch(&mut doc, &[valid_step, bad_pbr]).is_err());
    assert_eq!(doc.to_json_string().unwrap(), before_json);
}

#[test]
fn paint_dirty_region_perf_1k_2k_4k() {
    use std::time::Instant;
    use zengine_model::{ModelPart, paint, primitives, recipe::RecipeStep};

    for size in [1024u32, 2048, 4096] {
        let mut doc = ModelDocument::new("Bench");
        doc.parts.push(ModelPart::new("Panel", primitives::plane(2.0, 2.0, 8, 8, zengine_math::Vec3::ZERO)));
        let steps: Vec<RecipeStep> = [
            ([-0.4, 0.0, -0.4], [-0.2, 0.0, -0.4], [220, 80, 50]),
            ([0.2, 0.0, 0.2], [0.4, 0.0, 0.2], [50, 180, 220]),
            ([-0.1, 0.0, 0.3], [0.1, 0.0, 0.3], [120, 220, 90]),
        ]
        .into_iter()
        .map(|(a, b, col)| {
            serde_json::from_value(json!({
                "op": "pbr_paint", "part": "Panel", "size": size,
                "points": [a, b], "radius": 0.08, "hardness": 0.85,
                "albedo": col, "roughness": 0.4, "metallic": 0.2, "height": 0.6
            }))
            .unwrap()
        })
        .collect();

        let t0 = Instant::now();
        let rep = execute_step(&mut doc, 0, &steps[0]).unwrap();
        let single_ms = t0.elapsed().as_secs_f64() * 1000.0;
        assert!(rep.details["dirty_w"] > 0 && rep.details["dirty_w"] < (size / 2) as usize);
        assert!(rep.details["dirty_h"] > 0 && rep.details["dirty_h"] < (size / 2) as usize);

        let t1 = Instant::now();
        let batch_rep = paint::execute_paint_batch(&mut doc, &steps[1..]).unwrap();
        let batch_ms = t1.elapsed().as_secs_f64() * 1000.0;
        assert_eq!(batch_rep.steps_applied, 2);

        eprintln!(
            "M-108 {size}x{size}: single_4ch_pbr={single_ms:.1}ms (dirty={}x{}, texels={}) batch_2x4ch={batch_ms:.1}ms",
            rep.details["dirty_w"], rep.details["dirty_h"], rep.details["painted_texels"]
        );
    }
}
