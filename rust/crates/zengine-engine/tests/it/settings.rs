//! ProjectSettings: byte compatibility with files written by the C++ editor, defaults, clamping and helpers.

use serde_json::json;
use zengine_core::Json;
use zengine_engine::{BuildProfile, BuildScene, ProjectSettings};
use zengine_math::{Vec2, Vec3};
use zengine_nav::NavArea;

fn dump(j: &Json) -> String {
    serde_json::to_string_pretty(j).unwrap() + "\n"
}

#[test]
fn cpp_file_round_trips_byte_for_byte() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/ProjectSettings.json");
    let text = std::fs::read_to_string(path).unwrap().replace("\r\n", "\n");
    let s = ProjectSettings::from_json(&serde_json::from_str(&text).unwrap());
    assert_eq!(s.product_name, "ZEngineBench");
    assert_eq!(s.sorting_layers, ["Background", "Characters", "FX"]);
    assert_eq!(s.build_scenes.len(), 10);
    assert_eq!(s.fixed_timestep, 0.02);
    assert_eq!(s.gravity, Vec3::new(0.0, -9.81, 0.0));
    let saved = dump(&s.to_json());
    let expected = if text.ends_with('\n') { text.clone() } else { text.clone() + "\n" };
    assert_eq!(saved, expected);
}

#[test]
fn defaults_match_a_new_cpp_project() {
    // What C++ CreateProjectOnDisk writes for a new project (smoke_project).
    let s = ProjectSettings { product_name: "SmokeProject".into(), ..Default::default() };
    let text = dump(&s.to_json());
    assert!(text.starts_with("{\n  \"productName\": \"SmokeProject\",\n  \"companyName\": \"DefaultCompany\",\n"));
    assert!(text.contains("  \"reloadScriptsOnPlay\": true,\n  \"navAreas\": [\n    {\n      \"name\": \"Walkable\",\n      \"cost\": 1.0\n"));
    assert!(
        text.contains("  \"maxRealVoices\": 32,\n  \"gravity\": [\n    0.0,\n    -9.8100004196167,\n    0.0\n  ],")
    );
    assert!(text.contains("  \"fixedTimestep\": 0.019999999552965164,\n  \"layers\": {\n    \"0\": \"Default\",\n"));
    assert!(text.contains("    \"5\": \"UI\"\n  },\n  \"collisionMatrix\": [\n    4294967295,"));
    assert!(!text.contains("shadowCascades") && !text.contains("tags") && !text.contains("buildTarget"));
    assert_eq!(ProjectSettings::from_json(&s.to_json()), s);
}

#[test]
fn desktop_games_default_to_borderless_and_preserve_explicit_window_modes() {
    use zengine_platform::FullScreenMode;

    let defaults = ProjectSettings::default();
    assert_eq!(defaults.default_fullscreen_mode, FullScreenMode::FullScreenWindow as i32);
    assert_eq!(defaults.to_json_full()["defaultFullScreenMode"], "FullScreenWindow");
    assert!(defaults.to_json().get("defaultFullScreenMode").is_none());
    for j in [json!({}), json!({"defaultFullScreenMode": "unknown"})] {
        assert_eq!(ProjectSettings::from_json(&j).default_fullscreen_mode, defaults.default_fullscreen_mode);
    }

    for (mode, name) in zengine_engine::FULLSCREEN_MODE_NAMES.iter().enumerate() {
        let settings = ProjectSettings::from_json(&json!({"defaultFullScreenMode": mode}));
        let saved = settings.to_json();
        if mode != FullScreenMode::FullScreenWindow as usize {
            assert_eq!(saved["defaultFullScreenMode"], *name);
        }
        assert_eq!(ProjectSettings::from_json(&saved).default_fullscreen_mode, mode as i32);
    }
}

#[test]
fn optional_keys_round_trip() {
    let mut s = ProjectSettings { tags: vec!["Enemy".into()], ..Default::default() };
    s.execution_order.insert("Zeta".into(), 5);
    s.execution_order.insert("Alpha".into(), -10);
    s.transparency_sort_mode = 3;
    s.transparency_sort_axis = Vec3::new(0.0, 0.0, 1.0);
    s.audio_mixer = "abc".into();
    s.build_scenes = vec![
        BuildScene { path: "Assets/A.scene".into(), enabled: true },
        BuildScene { path: "Assets/B.scene".into(), enabled: false },
    ];
    s.development_build = true;
    s.server_build = true;
    s.build_target = 1;
    s.scripting_backend = 1;
    s.build_output = "Build".into();
    s.shadow_cascades = 2;
    s.shadow_distance = 80.0;
    s.auto_lighting = false;
    s.gravity_2d = Vec2::new(1.0, -3.0);
    s.layer_names[12] = "Enemies".into();
    s.collision_matrix[3] = 0x0F;
    s.nav_areas.push(NavArea::new("Water", 3.0));
    s.scripting_defines = " A ; B,,C ".into();
    let j = s.to_json();
    let keys: Vec<&str> = j.as_object().unwrap().keys().map(String::as_str).collect();
    // C++ key order.
    assert_eq!(
        keys,
        [
            "productName",
            "companyName",
            "version",
            "startScene",
            "scriptSolution",
            "scriptingDefines",
            "reloadScriptsOnPlay",
            "executionOrder",
            "tags",
            "navAreas",
            "transparencySortMode",
            "transparencySortAxis",
            "audioMixer",
            "buildScenes",
            "developmentBuild",
            "serverBuild",
            "buildTarget",
            "scriptingBackend",
            "buildOutput",
            "maxRealVoices",
            "gravity",
            "gravity2D",
            "fixedTimestep",
            "shadowCascades",
            "shadowDistance",
            "autoLighting",
            "layers",
            "collisionMatrix"
        ]
    );
    // std::map order of the execution order and numeric order of the layers.
    assert_eq!(j["executionOrder"].as_object().unwrap().keys().collect::<Vec<_>>(), ["Alpha", "Zeta"]);
    assert_eq!(j["layers"].as_object().unwrap().keys().next_back().unwrap(), "12");
    let back = ProjectSettings::from_json(&j);
    assert_eq!(back, s);
    assert_eq!(dump(&back.to_json()), dump(&j));

    assert_eq!(s.scripting_define_list(), ["A", "B", "C"]);
    assert_eq!(s.scenes_in_build(), ["Assets/A.scene"]);
    assert_eq!(s.nav_area_from_name("Water"), 3);
    assert_eq!(s.nav_area_from_name("Lava"), -1);
    let tags = s.all_tags();
    assert_eq!(tags.len(), 8);
    assert_eq!(tags.last().unwrap(), "Enemy");
}

#[test]
fn reading_clamps_and_ignores_bad_values() {
    let j = json!({
        "scriptSolution": "vs2003",
        "maxRealVoices": 1000,
        "fixedTimestep": 5.0,
        "shadowCascades": 9,
        "shadowDistance": 0.0,
        "transparencySortMode": 7,
        "sortingLayers": ["Default", "", "Top", 3],
        "tags": ["", "A"],
        "navAreas": [{"name": "OnlyOne"}],
        "gravity2D": [1.0, 2.0, 3.0],
        "layers": {"3": "Three", "40": "Out", "x": "Zero"},
        "collisionMatrix": [1, 2],
        "buildScenes": [{"path": ""}, {"path": "S.scene"}, 5]
    });
    let s = ProjectSettings::from_json(&j);
    assert_eq!(s.script_solution, "auto");
    assert_eq!(s.max_real_voices, 255);
    assert_eq!(s.fixed_timestep, 0.1);
    assert_eq!(s.shadow_cascades, 4);
    assert_eq!(s.shadow_distance, 1.0);
    assert_eq!(s.transparency_sort_mode, 3);
    assert_eq!(s.sorting_layers, ["Top"]);
    assert_eq!(s.sorting_layer_index("Top"), 1);
    assert_eq!(s.sorting_layer_index("Nope"), 0);
    assert_eq!(s.all_sorting_layers(), ["Default", "Top"]);
    assert_eq!(s.tags, ["A"]);
    assert_eq!(s.nav_areas.len(), 3, "fewer than three areas keep the defaults");
    assert_eq!(s.gravity_2d, Vec2::new(0.0, -9.81));
    assert_eq!(s.layer_names[3], "Three");
    assert_eq!(s.layer_names[0], "Zero", "atoi(\"x\") is 0");
    assert_eq!(s.layer_names[1], "", "a layers object replaces every name");
    assert_eq!(s.collision_matrix, [u32::MAX; 32]);
    assert_eq!(s.build_scenes, [BuildScene { path: "S.scene".into(), enabled: true }]);
    assert_eq!(ProjectSettings::from_json(&json!(42)), ProjectSettings::default());
}

#[test]
fn build_profiles_round_trip_and_migration() {
    let mut s = ProjectSettings {
        product_name: "My:Game".into(),
        scripting_defines: "BASE;SHARED".into(),
        build_scenes: vec![BuildScene { path: "Assets/A.scene".into(), enabled: true }],
        build_target: 1,
        development_build: true,
        server_build: true,
        scripting_backend: 1,
        build_output: "Build/CustomLinux".into(),
        ..Default::default()
    };
    s.ensure_default_build_profiles();
    assert_eq!(s.build_profiles.len(), 3);
    assert_eq!(s.active_build_profile, "Linux");
    let linux = s.active_profile().unwrap();
    assert_eq!(linux.target, 1);
    assert!(linux.development_build);
    assert!(linux.server_build);
    assert_eq!(linux.scripting_backend, 1);
    assert_eq!(linux.output, "Build/CustomLinux");
    assert_eq!(s.unique_build_profile_name("linux", None), "linux 2");

    // Custom profile with scene override and extra defines round-trips cleanly.
    let mut demo = BuildProfile::default_for_target("Web Demo", 2);
    demo.development_build = true;
    demo.server_build = true; // Web ignores server_build
    demo.scripting_defines = "DEMO; SHARED;WEB_ONLY".into();
    demo.override_scenes = true;
    demo.scenes = vec![
        BuildScene { path: "Assets/Demo.scene".into(), enabled: true },
        BuildScene { path: "Assets/Off.scene".into(), enabled: false },
    ];
    s.build_profiles.push(demo);
    s.active_build_profile = "Web Demo".into();

    let saved = s.to_json();
    assert!(saved.get("buildTarget").is_none());
    let loaded = ProjectSettings::from_json(&saved);
    assert_eq!(loaded.active_build_profile, "Web Demo");
    assert_eq!(loaded.build_profiles.len(), 4);
    let active = loaded.active_profile().unwrap();
    assert!(!active.server_build);
    assert_eq!(loaded.scenes_for_profile(active), ["Assets/Demo.scene"]);
    assert_eq!(loaded.defines_for_profile(active), ["BASE", "SHARED", "DEMO", "WEB_ONLY"]);
    assert_eq!(
        loaded.default_profile_output(active, std::path::Path::new("Proj")),
        std::path::PathBuf::from("Proj").join("Build").join("My_Game-Web Demo")
    );
    assert!(loaded.effective_build_profile(Some("Missing")).is_err());

    let full = loaded.to_json_full();
    let prof3 = &full["buildProfiles"][3];
    assert_eq!(prof3["scriptingBackend"], "coreclr");
    assert_eq!(prof3["serverBuild"], false);
    assert_eq!(prof3["overrideScenes"], true);
}
