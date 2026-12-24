//! Keep the copyable operations and options in the modeling skill guides in sync with the JSON API.
use serde_json::Value;
use zengine_model::{check::CheckOpts, recipe::RecipeStep, render_sheet::SheetOpts};

#[test]
fn fenced_json_examples_match_the_model_commands() {
    for (name, guide) in [
        ("shape", include_str!("../../../../../tools/skills/zengine-modeling/references/shape.md")),
        ("character", include_str!("../../../../../tools/skills/zengine-modeling/references/character.md")),
        ("assemblies", include_str!("../../../../../tools/skills/zengine-modeling/references/assemblies.md")),
        ("operations", include_str!("../../../../../tools/skills/zengine-modeling/references/operations.md")),
    ] {
        let mut count = 0;
        for block in guide.split("```json").skip(1) {
            let code = block.split_once("```").unwrap().0;
            let data = serde_json::from_str::<Value>(code).unwrap_or_else(|e| panic!("{name} {code}: {e}"));
            let items = data.as_array().map_or_else(|| std::slice::from_ref(&data), Vec::as_slice);
            for item in items {
                let result = if item.get("op").is_some() {
                    serde_json::from_value::<RecipeStep>(item.clone()).map(drop)
                } else if item.get("views").is_some() {
                    serde_json::from_value::<SheetOpts>(item.clone()).map(drop)
                } else if item.get("closed").is_some() {
                    serde_json::from_value::<CheckOpts>(item.clone()).map(drop)
                } else {
                    panic!("{name}: unrecognised example {item}");
                };
                result.unwrap_or_else(|e| panic!("{name} {item}: {e}"));
                count += 1;
            }
        }
        assert!(count > 0);
    }
}
