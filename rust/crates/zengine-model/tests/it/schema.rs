use serde_json::{Value, json};
use zengine_model::schema::{recipe_schema, validate};

#[test]
fn schema_is_versioned_and_describes_the_actual_recipe_variants() {
    let schema = recipe_schema();
    if let Some(dir) = std::env::var_os("ZENGINE_MODEL_PREVIEWS") {
        std::fs::write(
            std::path::Path::new(&dir).join("recipe.schema.json"),
            serde_json::to_vec_pretty(schema).unwrap(),
        )
        .unwrap();
    }
    assert_eq!(schema["properties"]["schema_version"]["const"], 1);
    let steps = schema["$defs"]["RecipeStep"]["oneOf"].as_array().unwrap();
    let ops = steps
        .iter()
        .map(|s| s["properties"]["op"]["const"].as_str().unwrap())
        .collect::<std::collections::BTreeSet<_>>();
    assert_eq!(ops.len(), steps.len());
    for name in ["new_part", "extrude", "project_paint", "paint", "pbr_paint", "hardware", "repair"] {
        assert!(ops.contains(name), "{name}");
    }
}

fn base() -> Value {
    json!({"schema_version":1,"steps":[{"op":"new_part","name":"Panel","primitive":{"kind":"cube","size":[1,1,1]}},
    {"op":"move","part":"Panel","verts":{"ids":[0]},"offset":[0.05,0,0]}]})
}

#[test]
fn preflight_catches_unknown_fields_even_below_tagged_and_flattened_objects() {
    assert_eq!(validate(&base())["passed"], true);
    for (pointer, key, correction) in [
        ("", "materilas", "materials"),
        ("/steps/0", "postion", "position"),
        ("/steps/0/primitive", "siez", "size"),
        ("/steps/1/verts", "neer", "near"),
        ("/steps/1", "offest", "offset"),
    ] {
        let mut recipe = base();
        recipe.pointer_mut(pointer).unwrap()[key] = json!(1);
        let report = validate(&recipe);
        assert_eq!(report["passed"], false, "{key}: {report}");
        let issue = &report["issues"][0];
        assert_eq!(issue["code"], "unknown_field", "{report}");
        assert_eq!(issue["suggestion"], correction, "{report}");
        assert!(issue["path"].as_str().unwrap().ends_with(key));
    }
    let mut recipe = base();
    recipe["steps"][0]["op"] = json!("new_pert");
    let report = validate(&recipe);
    assert!(report["issues"].as_array().unwrap().iter().any(|i| i["suggestion"] == "new_part"), "{report}");
}

#[test]
fn preflight_checks_units_versions_dependencies_and_selection_before_saving() {
    for step in [
        json!({"op":"move","part":"Missing","verts":{},"offset":[0.1,0,0]}),
        json!({"op":"move","part":"Panel","verts":{"ids":[2,999]},"offset":[0.1,0,0]}),
        json!({"op":"move","part":"Panel","verts":{"tag":"typo"},"offset":[0.1,0,0]}),
        json!({"op":"set_smooth","part":"Panel","faces":{"facing":"+Y","expect":2},"smooth":true}),
        json!({"op":"project_paint","part":"Panel","frame":{"view":"front","tile_size":128},"paint":{"size":32,"layers":[
            {"strokes":[{"points":[[12,12,0]],"color":[1,2,3],"radius":10,"stroke":{"mode":"repeat","step_mm":2}}]}
        ]}}),
    ] {
        let mut recipe = base();
        recipe["steps"][1] = step;
        let report = validate(&recipe);
        assert_eq!(report["passed"], false, "{recipe}: {report}");
        assert_eq!(report["issues"][0]["path"], "$.steps[1]", "{report}");
    }
    for bad in [
        json!({"schema_version":2,"steps":[]}),
        json!({"auto_smooth_deg":720,"steps":[]}),
        json!({"steps":[{"op":"move"}]}),
    ] {
        assert_eq!(validate(&bad)["passed"], false);
    }
}

#[test]
fn documented_recipes_pass_preflight() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../docs/modeling");
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_none_or(|e| e != "json") {
            continue;
        }
        let recipe: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        if recipe.get("steps").is_none() {
            continue;
        }
        let report = validate(&recipe);
        assert_eq!(report["passed"], true, "{}: {report}", path.display());
        assert_eq!(report["checked_steps"], recipe["steps"].as_array().unwrap().len());
    }
}
