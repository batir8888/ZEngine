use serde_json::json;
use zengine_model::{
    ModelDocument,
    recipe::execute_step,
    render_sheet::{SheetOpts, ViewSpec, render_document_sheet},
    select::connected_face_islands,
};
#[test]
fn editable_head_body_hand_and_creature_bases() {
    for (name, tags, resolution) in [
        ("head", vec!["nose", "lips", "eyelid.L", "eyelid.R", "ear", "jaw"], 72),
        ("hand", vec!["thumb", "index", "middle", "ring", "little"], 72),
        ("body", vec!["chest", "arm.L", "arm.R", "foot", "thigh", "forearm"], 76),
        ("creature", vec!["tail", "horn", "ear", "trunk", "foreleg", "hindleg"], 84),
    ] {
        let mut doc = ModelDocument::new(name);
        let step = serde_json::from_value(json!({"op":"anatomy","template":name,"name":name,"resolution":resolution}))
            .unwrap();
        execute_step(&mut doc, 0, &step).unwrap();
        let m = &doc.parts[0].mesh;
        for tag in tags {
            assert!(!m.vert_tags[tag].is_empty(), "{tag}");
        }
        assert_eq!(m.describe().boundary_edges, 0, "{name}");
        assert_eq!(m.describe().non_manifold_edges, 0, "{name}");
        assert_eq!(connected_face_islands(m).len(), 1, "{name}");
        if let Some(dir) = std::env::var_os("ZENGINE_MODEL_PREVIEWS") {
            let path = std::path::Path::new(&dir);
            let views = if name == "head" { vec!["front", "side", "persp"] } else { vec!["front", "persp"] };
            let opts = SheetOpts {
                views: views.into_iter().map(|n| ViewSpec::Named(n.into())).collect(),
                wireframe: false,
                tile_size: 416,
                ..Default::default()
            };
            render_document_sheet(&doc, &opts, &path.join(format!("{name}.png"))).unwrap();
            doc.save_file(&path.join(format!("{name}.zmodel"))).unwrap();
        }
        if name == "head" {
            let before = m.bounds().max.x;
            let mut reloaded = ModelDocument::from_json_str(&doc.to_json_string().unwrap()).unwrap();
            let step = serde_json::from_value(
                json!({"op":"adjust_anatomy","part":"head","controls":{"width":1.22,"jaw":1.1}}),
            )
            .unwrap();
            execute_step(&mut reloaded, 0, &step).unwrap();
            assert!(reloaded.parts[0].mesh.bounds().max.x > before * 1.1);
            assert!(reloaded.parts[0].mesh.morphs.iter().all(|m| !m.deltas.is_empty()));
        }
    }
}
#[test]
fn custom_anatomy_accepts_an_arbitrary_number_of_limbs_and_subtractions() {
    let mut doc = ModelDocument::default();
    let step=serde_json::from_value(json!({"op":"anatomy","template":"creature","name":"Flier","resolution":48,
        "custom":true,"shapes":[{"shape":"ellipsoid","radii":[0.5,0.3,1],"tag":"core"},
        {"shape":"limb","points":[[0,0,0,0.18],[0.8,0.2,0.4,0.10],[1.3,0.4,0.8,0.04]],"symmetry":"x","tag":"wings","blend":0.08},
        {"shape":"ellipsoid","mode":"subtract","radii":[0.11,0.9,0.1],"tag":"vent"}]})).unwrap();
    execute_step(&mut doc, 0, &step).unwrap();
    for key in ["core", "wings.L", "wings.R", "vent"] {
        assert!(!doc.parts[0].mesh.vert_tags[key].is_empty());
    }
}
