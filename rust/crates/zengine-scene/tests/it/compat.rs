//! Old scenes (written by the C++ editor) load and save with all their data: every key and value of the old file is
//! in the saved scene (fields added since, like a camera's clear flags, come on top), and saving that again is byte
//! for byte the same. Matching the C++ editor's output is not a goal any more: a format change that renames or
//! drops a key comes with a project migration step and updates these expectations.

use zengine_scene::{Json, Scene, SceneSerializer, components};

/// Where `sub` is not part of `sup` (objects: every key of `sub` with an equal value; arrays: element by element).
fn missing(sub: &Json, sup: &Json, at: &str) -> Option<String> {
    match (sub, sup) {
        (Json::Object(a), Json::Object(b)) => a.iter().find_map(|(k, v)| match b.get(k) {
            Some(w) => missing(v, w, &format!("{at}.{k}")),
            None => Some(format!("{at}.{k} is gone")),
        }),
        (Json::Array(a), Json::Array(b)) if a.len() == b.len() => {
            a.iter().zip(b).enumerate().find_map(|(i, (v, w))| missing(v, w, &format!("{at}[{i}]")))
        }
        // Numbers as the f32 they are stored in (the text of a parsed f64 and of the f32 written back may differ).
        (Json::Number(a), Json::Number(b)) if a.as_f64().map(|x| x as f32) == b.as_f64().map(|x| x as f32) => None,
        _ if sub == sup => None,
        _ => Some(format!("{at}: {sub} became {sup}")),
    }
}

fn round_trip(name: &str) {
    components::register_builtin_components();
    let path = format!("{}/tests/data/{name}", env!("CARGO_MANIFEST_DIR"));
    let text = std::fs::read_to_string(&path).unwrap();
    let doc: Json = serde_json::from_str(&text).unwrap();
    let mut scene = Scene::new();
    assert!(SceneSerializer::load(&mut scene, &doc));
    let saved = SceneSerializer::save(&mut scene);
    if let Some(m) = missing(&doc, &saved, name) {
        panic!("{m}");
    }
    let mut again = Scene::new();
    assert!(SceneSerializer::load(&mut again, &saved));
    let first = serde_json::to_string_pretty(&saved).unwrap();
    let second = serde_json::to_string_pretty(&SceneSerializer::save(&mut again)).unwrap();
    assert_eq!(first, second, "{name}: saving the saved scene changes it");
}

#[test]
fn main_scene_round_trips() {
    round_trip("Main.scene");
}

#[test]
fn physics_scene_round_trips() {
    round_trip("Physics.scene");
}

/// Scenes from before the out-of-the-box sky: colours somebody chose stay, stock ones give way to the atmosphere.
#[test]
fn environment_of_older_scenes() {
    let load = |settings: Json| {
        let mut scene = Scene::new();
        let doc = serde_json::json!({"format": "zengine.scene", "settings": settings, "objects": []});
        assert!(SceneSerializer::load(&mut scene, &doc));
        scene.settings.environment
    };
    assert_eq!(load(serde_json::json!({})), 0);
    assert_eq!(load(serde_json::json!({"ambientIntensity": 1.0})), 0);
    assert_eq!(load(serde_json::json!({"ambient": [0.5, 0.1, 0.1, 1.0]})), 1);
    assert_eq!(load(serde_json::json!({"skyTop": [0.0, 0.0, 0.0, 1.0]})), 1);
    assert_eq!(load(serde_json::json!({"ambient": [0.5, 0.1, 0.1, 1.0], "environment": 0})), 0);
}
