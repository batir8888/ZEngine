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
