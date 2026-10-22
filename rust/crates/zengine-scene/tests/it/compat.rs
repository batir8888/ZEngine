//! Scenes written by the C++ editor load and save back byte for byte.

use zengine_scene::{Json, Scene, SceneSerializer, components};

fn round_trip(name: &str) {
    components::register_builtin_components();
    let path = format!("{}/tests/data/{name}", env!("CARGO_MANIFEST_DIR"));
    let text = std::fs::read_to_string(&path).unwrap();
    let doc: Json = serde_json::from_str(&text).unwrap();
    let mut scene = Scene::new();
    assert!(SceneSerializer::load(&mut scene, &doc));
    let saved = serde_json::to_string_pretty(&SceneSerializer::save(&mut scene)).unwrap();
    let expected = text.trim_end_matches(['\r', '\n']).replace("\r\n", "\n");
    if saved != expected {
        let line = saved.lines().zip(expected.lines()).position(|(a, b)| a != b).unwrap_or(0);
        panic!(
            "{name} differs at line {}:\n  rust: {:?}\n  c++:  {:?}",
            line + 1,
            saved.lines().nth(line),
            expected.lines().nth(line)
        );
    }
}

#[test]
fn main_scene_round_trips() {
    round_trip("Main.scene");
}

#[test]
fn physics_scene_round_trips() {
    round_trip("Physics.scene");
}
