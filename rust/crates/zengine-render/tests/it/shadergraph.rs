//! Shader graphs (FR-GFX-06): the graph model, JSON, connection rules, and generated .shader code that goes
//! through ShaderAsset::parse, DXC (HLSL -> SPIR-V) and naga validation.
//!
//! Set `ZENGINE_SG_DUMP=<dir>` to write every generated case (graph JSON, sub graphs, generated text) for a
//! byte-for-byte comparison with the C++ generator.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use serde_json::{Value as Json, json};
use zengine_assets::AssetDatabase;
use zengine_render::dxc::{self, Stage};
use zengine_render::shader::{self, PropertyType, ShaderAsset};
use zengine_render::shadergraph::{
    SGKeyword, SGProperty, ShaderGraph, database_loader, generate_shader, hlsl_float, no_subgraphs,
    shader_graph_node_types,
};

fn prop(name: &str, display: &str, prop_type: PropertyType, value: [f32; 4]) -> SGProperty {
    SGProperty { name: name.into(), display: display.into(), prop_type, value, ..Default::default() }
}

fn set_params(g: &mut ShaderGraph, id: i32, params: Json) {
    g.find_mut(id).unwrap().params = params;
}

/// Writes a case for the C++ comparison harness (see the module docs).
#[allow(clippy::too_many_arguments)]
fn dump(
    case: &str,
    g: &ShaderGraph,
    name: &str,
    path: &str,
    preview: Option<i32>,
    port: i32,
    text: &str,
    subs: &[(&str, &str)],
) {
    let Ok(dir) = std::env::var("ZENGINE_SG_DUMP") else {
        return;
    };
    let dir = Path::new(&dir);
    std::fs::create_dir_all(dir).unwrap();
    std::fs::write(dir.join(format!("{case}.graph.json")), serde_json::to_string_pretty(&g.to_json()).unwrap())
        .unwrap();
    std::fs::write(dir.join(format!("{case}.rust.shader")), text).unwrap();
    std::fs::write(
        dir.join(format!("{case}.case")),
        format!("{case}.graph.json\n{name}\n{path}\n{}\n{port}\n", preview.unwrap_or(-1)),
    )
    .unwrap();
    for (r, t) in subs {
        std::fs::write(dir.join(format!("sub_{r}.json")), t).unwrap();
    }
}

#[test]
fn generated_header_passes_naga() {
    // Scalar properties are padded with float + float2 (a float3 at offset 4 breaks naga's uniform layout).
    let text = "Shader \"T\"\nProperties {\n    _F (\"F\", Float) = 1\n    _C (\"C\", Color) = (1, 1, 1, 1)\n}\n\
                HLSLPROGRAM\n#pragma vertex vert\n#pragma fragment frag\n#include \"ZEngine.hlsl\"\n\
                float4 vert(ZEngineAttributes v) : SV_POSITION { return ZEngineObjectToClip(v.positionOS); }\n\
                float4 frag() : SV_Target { return _C * _F; }\nENDHLSL\n";
    let asset = ShaderAsset::parse(text, "Assets/T.shader");
    assert!(asset.errors.is_empty(), "{:?}", asset.errors);
    let compile = |header: String| {
        let src = format!("{header}#line {} \"T\"\n{}", asset.program_line, asset.program);
        let mut resolve = |_: &str, _: &str| Some((shader::ZENGINE_LIBRARY.to_owned(), "ZEngine.hlsl".to_owned()));
        let expanded = shader::expand_includes(&src, "T", 1, &mut resolve).unwrap();
        let words = dxc::compile(&expanded, "frag", Stage::Fragment, &[]).unwrap();
        let bytes: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
        let module = naga::front::spv::parse_u8_slice(&bytes, &naga::front::spv::Options::default()).unwrap();
        naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::all())
            .validate(&module)
            .is_ok()
    };
    assert!(compile(asset.generated_header()));
}

/// Parses a generated .shader like the asset database, expands includes and compiles both entries with DXC,
/// then validates the SPIR-V with naga.
fn compile_shader(
    text: &str,
    path: &str,
    defines: &[String],
    includes: &BTreeMap<String, String>,
) -> Result<(), String> {
    let asset = ShaderAsset::parse(text, path);
    if !asset.errors.is_empty() {
        return Err(format!("parse: {:?}", asset.errors));
    }
    let mut resolve = |name: &str, _from: &str| {
        if name == "ZEngine.hlsl" {
            return Some((shader::ZENGINE_LIBRARY.to_owned(), "ZEngine.hlsl".to_owned()));
        }
        includes.get(name).map(|t| (t.clone(), name.to_owned()))
    };
    // Every pass (the forward pass and the ShadowCaster pass of a graph).
    for pass in &asset.passes {
        let expanded = shader::expand_includes(&asset.pass_source(pass), path, 1, &mut resolve)?;
        for (entry, stage) in [(&pass.vertex_entry, Stage::Vertex), (&pass.fragment_entry, Stage::Fragment)] {
            let words =
                dxc::compile(&expanded, entry, stage, defines).map_err(|e| format!("{entry} {defines:?}: dxc: {e}"))?;
            let bytes: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
            let module = naga::front::spv::parse_u8_slice(&bytes, &naga::front::spv::Options::default())
                .map_err(|e| format!("{entry} {defines:?}: naga parse: {e:?}"))?;
            let mut v =
                naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::all());
            v.validate(&module).map_err(|e| format!("{entry} {defines:?}: naga validate: {:?}", e.into_inner()))?;
        }
    }
    Ok(())
}

/// Compiles shaders on a few threads; returns every failure.
fn compile_all(jobs: &[(String, String, Vec<String>)], includes: &BTreeMap<String, String>) -> Vec<String> {
    let chunks: Vec<&[(String, String, Vec<String>)]> = jobs.chunks(jobs.len().div_ceil(8).max(1)).collect();
    std::thread::scope(|s| {
        let handles: Vec<_> = chunks
            .iter()
            .map(|chunk| {
                s.spawn(move || {
                    chunk
                        .iter()
                        .filter_map(|(label, text, defines)| {
                            compile_shader(text, "Assets/Shaders/Gen.shadergraph", defines, includes)
                                .err()
                                .map(|e| format!("{label}: {e}\n{text}"))
                        })
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        handles.into_iter().flat_map(|h| h.join().unwrap()).collect()
    })
}

// ---------------------------------------------------------------- port of tests/smoke_shaders.cpp (shader graphs)

#[test]
fn smoke_shader_graphs() {
    let tmp = tempfile::tempdir().unwrap();
    let project = tmp.path();
    std::fs::create_dir_all(project.join("Assets").join("Shaders")).unwrap();
    let mut db = AssetDatabase::new();
    db.set_project_root(project);
    db.refresh();

    // Sub graph: Out = Amount * noise (noise is 0..1; Amount defaults to 0.5).
    let mut sub = ShaderGraph::new_graph(true);
    sub.properties.push(prop("Amount", "Amount", PropertyType::Float, [0.5, 0.0, 0.0, 0.0]));
    let out_n = sub.nodes[0].id;
    sub.find_mut(out_n).unwrap().params["outputs"] = json!([{"name": "Out", "dims": 1}]);
    let amt = sub.add_node("Property", 0.0, 0.0);
    sub.find_mut(amt).unwrap().params["property"] = json!("Amount");
    let noise = sub.add_node("Simple Noise", 0.0, 100.0);
    let smul = sub.add_node("Multiply", 200.0, 0.0);
    assert!(
        sub.connect(amt, 0, smul, 0, &no_subgraphs)
            && sub.connect(noise, 0, smul, 1, &no_subgraphs)
            && sub.connect(smul, 0, out_n, 0, &no_subgraphs)
    );
    let sub_text = serde_json::to_string_pretty(&sub.to_json()).unwrap();
    std::fs::write(project.join("Assets/Shaders/Grain.shadersubgraph"), &sub_text).unwrap();
    db.refresh();
    let sub_ref = db.ref_from_path("Assets/Shaders/Grain.shadersubgraph");
    assert!(!sub_ref.is_empty());
    let loader = database_loader(&db);

    let mut g = ShaderGraph::new_graph(false);
    g.target = "Unlit".into();
    g.properties.push(prop("_Tint", "Tint", PropertyType::Color, [0.1, 0.1, 0.7, 1.0]));
    g.keywords.push(SGKeyword { name: "BOOST_ON".into(), shader_feature: false });
    let master = g.nodes[0].id;
    let tint = g.add_node("Property", 0.0, 0.0);
    g.find_mut(tint).unwrap().params["property"] = json!("_Tint");
    let cf = g.add_node("Custom Function", 100.0, 0.0);
    set_params(
        &mut g,
        cf,
        json!({"function": "PassThrough", "body": "Out = In.xyz;",
               "inputs": [{"name": "In", "dims": 4}], "outputs": [{"name": "Out", "dims": 3}]}),
    );
    let kw = g.add_node("Keyword", 100.0, 100.0);
    set_params(&mut g, kw, json!({"keyword": "BOOST_ON", "in.On": [2.0], "in.Off": [1.0]}));
    let mul = g.add_node("Multiply", 200.0, 0.0);
    let sg = g.add_node("SubGraph", 200.0, 100.0);
    set_params(&mut g, sg, json!({"asset": sub_ref, "in.Amount": [0.0]}));
    let add = g.add_node("Add", 300.0, 0.0);
    assert!(g.connect(tint, 0, cf, 0, &loader));
    assert!(g.connect(cf, 0, mul, 0, &loader) && g.connect(kw, 0, mul, 1, &loader));
    assert!(g.connect(mul, 0, add, 0, &loader) && g.connect(sg, 0, add, 1, &loader));
    assert!(g.connect(add, 0, master, 0, &loader));
    assert!(!g.connect(master, 0, tint, 0, &loader)); // master has no outputs
    assert!(!g.connect(add, 0, mul, 0, &loader)); // would make a cycle
    let tex_prop = g.add_node("Sample Texture 2D", 0.0, 300.0);
    assert!(!g.connect(tint, 0, tex_prop, 0, &loader)); // a color is not a texture
    g.remove_node(tex_prop);
    assert!(g.inputs(g.find(sg).unwrap(), &loader).len() == 1 && g.outputs(g.find(sg).unwrap(), &loader).len() == 1);

    let gen_ = generate_shader(&g, "Test/Graph", "Assets/Shaders/Graph.shadergraph", None, 0, &loader);
    assert!(gen_.errors.is_empty(), "{:?}", gen_.errors);
    assert!(gen_.shader_text.contains("multi_compile _ BOOST_ON"));
    let subs = [(sub_ref.as_str(), sub_text.as_str())];
    dump("smoke_graph", &g, "Test/Graph", "Assets/Shaders/Graph.shadergraph", None, 0, &gen_.shader_text, &subs);
    let gs = ShaderAsset::parse(&gen_.shader_text, "Assets/Shaders/Graph.shadergraph");
    assert!(gs.errors.is_empty() && gs.properties.len() == 1 && gs.keywords().contains("BOOST_ON"), "{:?}", gs.errors);
    let back = ShaderGraph::from_json(&g.to_json()).unwrap();
    assert!(back.nodes.len() == g.nodes.len() && back.edges.len() == g.edges.len());
    assert!(back.nodes == g.nodes && back.edges == g.edges && back.properties == g.properties);
    assert_eq!(back.next_id, 8); // from the ids in the file (the removed node 8 is forgotten, as in C++)

    let includes = BTreeMap::new();
    let mut jobs = vec![
        ("graph".to_owned(), gen_.shader_text.clone(), vec![]),
        ("graph BOOST_ON".to_owned(), gen_.shader_text.clone(), vec!["BOOST_ON".to_owned()]),
    ];

    // The sub graph's own amount (0.5 x noise) when the node no longer overrides it.
    g.find_mut(sg).unwrap().params.as_object_mut().unwrap().remove("in.Amount");
    let noisy = generate_shader(&g, "Test/Graph", "Assets/Shaders/Graph.shadergraph", None, 0, &loader);
    assert!(noisy.errors.is_empty(), "{:?}", noisy.errors);
    assert!(noisy.shader_text.contains("(inp, 0.5, ") && gen_.shader_text.contains("(inp, 0.0, "));
    dump("smoke_noisy", &g, "Test/Graph", "Assets/Shaders/Graph.shadergraph", None, 0, &noisy.shader_text, &subs);
    jobs.push(("noisy".into(), noisy.shader_text, vec![]));

    // Lit target and node previews compile too.
    g.target = "Lit".into();
    set_params(&mut g, master, json!({}));
    let lit = generate_shader(&g, "Test/Lit", "Assets/Shaders/Lit.shadergraph", None, 0, &loader);
    assert!(lit.errors.is_empty(), "{:?}", lit.errors);
    dump("smoke_lit", &g, "Test/Lit", "Assets/Shaders/Lit.shadergraph", None, 0, &lit.shader_text, &subs);
    let prev = generate_shader(&g, "Test/Preview", "Assets/Shaders/Graph.shadergraph", Some(mul), 0, &loader);
    assert!(prev.errors.is_empty(), "{:?}", prev.errors);
    dump(
        "smoke_preview",
        &g,
        "Test/Preview",
        "Assets/Shaders/Graph.shadergraph",
        Some(mul),
        0,
        &prev.shader_text,
        &subs,
    );
    jobs.push(("lit".into(), lit.shader_text, vec![]));
    jobs.push(("preview".into(), prev.shader_text, vec![]));
    // The sub graph previews itself.
    let sub_prev = generate_shader(&sub, "Test/Grain", "Assets/Shaders/Grain.shadersubgraph", None, 0, &loader);
    assert!(sub_prev.errors.is_empty(), "{:?}", sub_prev.errors);
    assert!(sub_prev.shader_text.contains("    float pAmount = 0.5;\n"));
    dump(
        "smoke_subgraph",
        &sub,
        "Test/Grain",
        "Assets/Shaders/Grain.shadersubgraph",
        None,
        0,
        &sub_prev.shader_text,
        &subs,
    );
    jobs.push(("sub graph".into(), sub_prev.shader_text, vec![]));

    let failures = compile_all(&jobs, &includes);
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
    assert!(shader_graph_node_types().len() > 50);
}

// ---------------------------------------------------------------- model

#[test]
fn json_round_trip() {
    let mut g = ShaderGraph::new_graph(false);
    g.cull = 0;
    g.transparent = true;
    g.alpha_clip = true;
    g.properties = vec![
        prop("_F", "", PropertyType::Float, [0.25, 0.0, 0.0, 0.0]),
        SGProperty { min: -2.0, max: 5.5, ..prop("_R", "Range", PropertyType::Range, [1.5, 0.0, 0.0, 0.0]) },
        prop("_I", "Int", PropertyType::Int, [3.0, 0.0, 0.0, 0.0]),
        prop("_C", "Color", PropertyType::Color, [0.1, 0.2, 0.3, 1.0]),
        prop("_V", "Vector", PropertyType::Vector, [-1.0, 2.0, 1e-7, 123456.79]),
        SGProperty { texture: "bump".into(), ..prop("_T", "Tex", PropertyType::Texture, [1.0, 1.0, 0.0, 0.0]) },
    ];
    g.keywords = vec![
        SGKeyword { name: "A_ON".into(), shader_feature: true },
        SGKeyword { name: "B_ON".into(), shader_feature: false },
    ];
    let f = g.add_node("Float", -10.5, 3.25);
    set_params(&mut g, f, json!({"value": 0.75}));
    let cf = g.add_node("Custom Function", 7.0, 8.0);
    set_params(
        &mut g,
        cf,
        json!({"function": "F", "inputs": [{"name": "X", "dims": 2}], "outputs": [{"name": "Y", "dims": 4}], "body": "Y = X.xyxy;"}),
    );
    let master = g.nodes[0].id;
    assert!(g.connect(f, 0, cf, 0, &no_subgraphs));
    assert!(g.connect(cf, 0, master, 0, &no_subgraphs));

    let j = g.to_json();
    let back = ShaderGraph::from_json(&j).expect("valid graph");
    assert_eq!(back, g);
    assert_eq!(back.next_id, 4);
    assert_eq!(back.to_json(), j);

    // Keys and their order are the C++ engine's.
    let keys: Vec<&str> = j.as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(
        keys,
        ["format", "version", "target", "cull", "transparent", "alphaClip", "properties", "keywords", "nodes", "edges"]
    );
    let pkeys: Vec<&str> = j["properties"][0].as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(pkeys, ["name", "display", "type", "value", "min", "max", "texture"]);
    let nkeys: Vec<&str> = j["nodes"][1].as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(nkeys, ["id", "type", "x", "y", "params"]);
    assert_eq!(j["keywords"][0], json!({"name": "A_ON", "shaderFeature": true}));
    assert_eq!(j["edges"], json!([[2, 0, 3, 0], [3, 0, 1, 0]]));
    assert_eq!(j["properties"][1]["type"], "Range");
    assert_eq!(j["format"], "zengine.shadergraph");

    // The same text as nlohmann's dump(2) of the C++ graph.
    let mut small = ShaderGraph::new_graph(true);
    small.properties.push(prop("Amount", "Amount", PropertyType::Float, [0.5, 0.0, 0.0, 0.0]));
    small.keywords.push(SGKeyword { name: "K".into(), shader_feature: false });
    let expected = r#"{
  "format": "zengine.shadersubgraph",
  "version": 1,
  "target": "Lit",
  "cull": 2,
  "transparent": false,
  "alphaClip": false,
  "properties": [
    {
      "name": "Amount",
      "display": "Amount",
      "type": "Float",
      "value": [
        0.5,
        0.0,
        0.0,
        0.0
      ],
      "min": 0.0,
      "max": 1.0,
      "texture": "white"
    }
  ],
  "keywords": [
    {
      "name": "K",
      "shaderFeature": false
    }
  ],
  "nodes": [
    {
      "id": 1,
      "type": "SubgraphOutput",
      "x": 420.0,
      "y": 120.0,
      "params": {
        "outputs": [
          {
            "name": "Out",
            "dims": 3
          }
        ]
      }
    }
  ],
  "edges": []
}"#;
    assert_eq!(serde_json::to_string_pretty(&small.to_json()).unwrap(), expected);

    // Defaults and rejection.
    assert!(ShaderGraph::from_json(&json!([])).is_none());
    assert!(ShaderGraph::from_json(&json!({"format": "zengine.material"})).is_none());
    let min = ShaderGraph::from_json(&json!({"format": "zengine.shadersubgraph", "nodes": [{"id": 7, "type": "Add"}], "edges": [[1, 2, 3], [7, 0, 9, 1]]})).unwrap();
    assert!(min.subgraph && min.target == "Lit" && min.cull == 2 && min.next_id == 8);
    assert_eq!(min.edges.len(), 1);
    assert!(min.nodes[0].params.as_object().is_some_and(|m| m.is_empty()));
    let p = ShaderGraph::from_json(
        &json!({"format": "zengine.shadergraph", "properties": [{"name": "x", "type": "Nope", "value": [2]}]}),
    )
    .unwrap();
    assert!(p.properties[0].prop_type == PropertyType::Float && p.properties[0].value == [2.0, 0.0, 0.0, 0.0]);
    assert!(p.properties[0].max == 1.0 && p.properties[0].texture == "white");
}

#[test]
fn connect_rules() {
    let n = &no_subgraphs;
    let mut g = ShaderGraph::new_graph(false);
    let master = g.nodes[0].id;
    let a = g.add_node("Float", 0.0, 0.0);
    let b = g.add_node("Add", 0.0, 0.0);
    let c = g.add_node("Multiply", 0.0, 0.0);
    let d = g.add_node("Sine", 0.0, 0.0);
    assert!(g.connect(a, 0, b, 0, n));
    assert!(g.connect(b, 0, c, 0, n));
    assert!(g.connect(c, 0, d, 0, n));
    // Cycles: direct and through several nodes.
    assert!(!g.connect(c, 0, b, 1, n));
    assert!(!g.connect(d, 0, b, 1, n));
    assert!(!g.connect(d, 0, a, 0, n)); // Float has no inputs
    assert!(!g.connect(b, 0, b, 1, n)); // self
    // Ports out of range and unknown nodes.
    assert!(!g.connect(a, 1, c, 1, n));
    assert!(!g.connect(a, -1, c, 1, n));
    assert!(!g.connect(a, 0, c, 2, n));
    assert!(!g.connect(a, 0, 99, 0, n));
    // Replacing what feeds an input.
    assert!(g.connect(a, 0, c, 1, n));
    assert!(g.connect(d, 0, master, 0, n));
    let e = g.add_node("Cosine", 0.0, 0.0);
    assert!(g.connect(e, 0, master, 0, n));
    assert_eq!(g.edges.iter().filter(|x| x.to_node == master && x.to_port == 0).count(), 1);
    assert_eq!(g.input_edge(master, 0).unwrap().from_node, e);
    assert!(g.input_edge(master, 1).is_none());
    // Textures only into texture inputs, and values not into textures.
    g.properties.push(prop("_Tex", "Tex", PropertyType::Texture, [1.0, 1.0, 0.0, 0.0]));
    let t = g.add_node("Property", 0.0, 0.0);
    g.find_mut(t).unwrap().params["property"] = json!("_Tex");
    let s = g.add_node("Sample Texture 2D", 0.0, 0.0);
    assert!(!g.connect(t, 0, b, 1, n));
    assert!(!g.connect(a, 0, s, 0, n));
    assert!(g.connect(t, 0, s, 0, n));
    assert!(g.connect(s, 0, b, 1, n));
    // Removing a node removes its edges.
    let before = g.edges.len();
    g.remove_node(b);
    assert!(g.find(b).is_none());
    assert_eq!(g.edges.len(), before - 3);
    assert!(g.edges.iter().all(|x| x.from_node != b && x.to_node != b));
    // A cycle in a hand-edited file is reported by the generator.
    let mut cyc = ShaderGraph::new_graph(false);
    let x = cyc.add_node("Sine", 0.0, 0.0);
    let y = cyc.add_node("Cosine", 0.0, 0.0);
    cyc.edges.push(zengine_render::shadergraph::SGEdge { from_node: x, from_port: 0, to_node: y, to_port: 0 });
    cyc.edges.push(zengine_render::shadergraph::SGEdge { from_node: y, from_port: 0, to_node: x, to_port: 0 });
    assert!(cyc.connect(y, 0, 1, 0, n));
    let out = generate_shader(&cyc, "T", "p", None, 0, n);
    assert!(out.errors.iter().any(|e| e.starts_with("The graph has a cycle at node")), "{:?}", out.errors);
}

#[test]
fn ports_and_node_types() {
    let n = &no_subgraphs;
    let types = shader_graph_node_types();
    assert_eq!(types.len(), 61);
    assert!(types.iter().all(|t| t.node_type != "Master" && t.node_type != "SubgraphOutput"));
    assert_eq!(types[0].node_type, "Float");
    let kw = types.iter().find(|t| t.node_type == "Keyword").unwrap();
    assert_eq!(kw.description, "Chooses between two values by a keyword (shader variant)");
    assert_eq!(kw.category, "Utility");

    let mut g = ShaderGraph::new_graph(false);
    let master = g.find(1).unwrap().clone();
    let names: Vec<String> = g.inputs(&master, n).into_iter().map(|p| p.name).collect();
    assert_eq!(
        names,
        [
            "Base Color",
            "Normal (World)",
            "Emission",
            "Specular",
            "Shininess",
            "Alpha",
            "Alpha Clip Threshold",
            "Vertex Offset"
        ]
    );
    g.target = "Unlit".into();
    assert_eq!(g.inputs(&master, n).len(), 4);
    let sw = g.add_node("Swizzle", 0.0, 0.0);
    g.find_mut(sw).unwrap().params["mask"] = json!("xy");
    assert_eq!(g.outputs(g.find(sw).unwrap(), n)[0].dims, 2);
    let cf = g.add_node("Custom Function", 0.0, 0.0);
    set_params(&mut g, cf, json!({"inputs": [{"dims": 9}, {"name": "B", "dims": 0}], "outputs": [{}]}));
    let ins = g.inputs(g.find(cf).unwrap(), n);
    assert!(ins[0].name == "In" && ins[0].dims == 4 && ins[1].dims == 1);
    let outs = g.outputs(g.find(cf).unwrap(), n);
    assert!(outs.len() == 1 && outs[0].name == "Out" && outs[0].dims == 1);
    // Unknown properties and sub graphs.
    let p = g.add_node("Property", 0.0, 0.0);
    assert_eq!(g.outputs(g.find(p).unwrap(), n)[0].dims, 1);
    let sg = g.add_node("SubGraph", 0.0, 0.0);
    assert!(g.inputs(g.find(sg).unwrap(), n).is_empty() && g.outputs(g.find(sg).unwrap(), n).is_empty());

    // Float literals: %.6g with ".0" for whole numbers.
    for (v, s) in [
        (0.0, "0.0"),
        (-0.0, "-0.0"),
        (1.0, "1.0"),
        (0.5, "0.5"),
        (0.1, "0.1"),
        (32.0, "32.0"),
        (-2.25, "-2.25"),
        (123456.0, "123456.0"),
        (1234567.0, "1.23457e+06"),
        (1e-4, "0.0001"),
        (1e-5, "1e-05"),
        (3.0e38, "3e+38"),
        (0.3, "0.3"),
        (1.0 / 3.0, "0.333333"),
        (f32::INFINITY, "inf"),
    ] {
        assert_eq!(hlsl_float(v), s, "{v}");
    }
    // The same values (and a few more) through property lines and edited defaults, for the C++ comparison.
    let odd = [
        0.0,
        -0.0,
        0.1,
        0.2,
        0.3,
        0.7,
        1e-4,
        1e-5,
        1.5e-7,
        32.0,
        123456.0,
        1234567.0,
        999999.5,
        9999995.0,
        1234565.0,
        3.0e38,
        -1e-38,
        1.0 / 3.0,
        2.0 / 3.0,
        0.000_123_456_7,
        100000.0,
        1e6,
        0.5e-4,
        65504.0,
    ];
    let mut fg = ShaderGraph::new_graph(false);
    for (i, c) in odd.chunks(4).enumerate() {
        let mut v = [0.0; 4];
        v[..c.len()].copy_from_slice(c);
        let mut p = prop(&format!("_V{i}"), "", PropertyType::Vector, v);
        p.min = c[0];
        p.max = c[c.len() - 1];
        fg.properties.push(p.clone());
        fg.properties.push(SGProperty { name: format!("_R{i}"), prop_type: PropertyType::Range, ..p });
    }
    let master = fg.nodes[0].id;
    let add = fg.add_node("Add", 0.0, 0.0);
    fg.find_mut(add).unwrap().params["in.A"] = json!(odd[..3]);
    fg.find_mut(add).unwrap().params["in.B"] = json!(odd[3..5]);
    assert!(fg.connect(add, 0, master, 0, n));
    let out = generate_shader(&fg, "Test/Floats", "Assets/Floats.shadergraph", None, 0, n);
    // Checked against the MSVC build of the C++ generator (1234565 is an exact tie: rounded half to even).
    assert!(out.shader_text.contains("    _V3 (\"_V3\", Vector) = (1e+06, 1e+07, 1.23456e+06, 3e+38)\n"));
    assert!(out.shader_text.contains("    _R4 (\"_R4\", Range(-1e-38, 0.000123457)) = -1e-38\n"));
    dump("floats", &fg, "Test/Floats", "Assets/Floats.shadergraph", None, 0, &out.shader_text, &[]);
}

#[test]
fn generator_errors() {
    let n = &no_subgraphs;
    let empty = ShaderGraph::default();
    assert_eq!(generate_shader(&empty, "X", "p", None, 0, n).errors, ["The graph has no output node"]);
    let mut g = ShaderGraph::new_graph(false);
    assert_eq!(generate_shader(&g, "X", "p", Some(42), 0, n).errors, ["Nothing to preview"]);
    let master = g.nodes[0].id;
    // The output node has no output ports to preview.
    assert_eq!(generate_shader(&g, "X", "p", Some(master), 0, n).errors, ["Nothing to preview"]);
    // Negative preview ids mean "no preview" (C++: previewNode = -1).
    assert_eq!(
        generate_shader(&g, "X", "p", Some(-1), 0, n).shader_text,
        generate_shader(&g, "X", "p", None, 0, n).shader_text
    );
    let s = g.add_node("Sample Texture 2D", 0.0, 0.0);
    let u = g.add_node("Bogus", 0.0, 0.0);
    let sw = g.add_node("Swizzle", 0.0, 0.0);
    g.find_mut(sw).unwrap().params["mask"] = json!("xq");
    let kw = g.add_node("Keyword", 0.0, 0.0);
    let p = g.add_node("Property", 0.0, 0.0);
    g.find_mut(p).unwrap().params["property"] = json!("_Missing");
    let sg = g.add_node("SubGraph", 0.0, 0.0);
    let cf = g.add_node("Custom Function", 0.0, 0.0);
    set_params(&mut g, cf, json!({"mode": "File", "function": "Fn"}));
    g.edges.push(zengine_render::shadergraph::SGEdge { from_node: s, from_port: 0, to_node: master, to_port: 0 });
    g.edges.push(zengine_render::shadergraph::SGEdge { from_node: u, from_port: 0, to_node: master, to_port: 2 });
    g.edges.push(zengine_render::shadergraph::SGEdge { from_node: sw, from_port: 0, to_node: master, to_port: 4 });
    g.edges.push(zengine_render::shadergraph::SGEdge { from_node: kw, from_port: 0, to_node: master, to_port: 3 });
    g.edges.push(zengine_render::shadergraph::SGEdge { from_node: p, from_port: 0, to_node: master, to_port: 5 });
    g.edges.push(zengine_render::shadergraph::SGEdge { from_node: sg, from_port: 0, to_node: master, to_port: 7 });
    g.edges.push(zengine_render::shadergraph::SGEdge { from_node: cf, from_port: 0, to_node: master, to_port: 6 });
    g.alpha_clip = true;
    let out = generate_shader(&g, "X", "Assets/X.shadergraph", None, 0, n);
    // In the order of the C++ generator (vertex offset first, then alpha, clip threshold, base color ...).
    let expected = [
        "Sub Graph node 7: the sub graph asset is missing or invalid",
        "Property node uses an unknown property '_Missing'",
        "Custom Function Fn: choose an HLSL file",
        "Sample Texture 2D (node 2): connect a texture property to 'Texture'",
        "Unknown node type 'Bogus'",
        "Keyword node 5: choose a keyword",
        "Swizzle: the mask must be 1-4 of xyzw / rgba",
    ];
    assert_eq!(out.errors, expected);
    dump("errors", &g, "X", "Assets/X.shadergraph", None, 0, &out.shader_text, &[]);
}

// ---------------------------------------------------------------- large graphs through DXC and naga

struct Builder {
    g: ShaderGraph,
}

impl Builder {
    fn node(&mut self, t: &str, params: Json) -> i32 {
        let id = self.g.add_node(t, 0.0, 0.0);
        if !params.is_null() {
            self.g.find_mut(id).unwrap().params = params;
        }
        id
    }
    fn link(&mut self, a: i32, ap: i32, b: i32, bp: i32) {
        assert!(self.g.connect(a, ap, b, bp, &no_subgraphs), "connect {a}.{ap} -> {b}.{bp}");
    }
    /// Node `t` fed by (node, port) per input.
    fn op(&mut self, t: &str, inputs: &[(i32, i32)]) -> i32 {
        let id = self.node(t, Json::Null);
        for (i, (n, p)) in inputs.iter().enumerate() {
            self.link(*n, *p, id, i as i32);
        }
        id
    }
}

fn lit_graph() -> ShaderGraph {
    let mut g = ShaderGraph::new_graph(false);
    g.alpha_clip = true;
    g.properties = vec![
        prop("_MainTex", "Albedo", PropertyType::Texture, [1.0, 1.0, 0.0, 0.0]),
        prop("_Color", "Tint", PropertyType::Color, [1.0, 0.9, 0.8, 1.0]),
        SGProperty { min: 0.0, max: 4.0, ..prop("_Strength", "Strength", PropertyType::Range, [2.0, 0.0, 0.0, 0.0]) },
        prop("_Count", "Count", PropertyType::Int, [3.0, 0.0, 0.0, 0.0]),
        prop("_Offset", "Offset", PropertyType::Vector, [0.25, 0.5, 0.0, 1.0]),
    ];
    g.keywords = vec![SGKeyword { name: "DETAIL_ON".into(), shader_feature: true }];
    let master = g.nodes[0].id;
    let mut b = Builder { g };
    let ptex = b.node("Property", json!({"property": "_MainTex"}));
    let pcol = b.node("Property", json!({"property": "_Color"}));
    let pstr = b.node("Property", json!({"property": "_Strength"}));
    let pcnt = b.node("Property", json!({"property": "_Count"}));
    let poff = b.node("Property", json!({"property": "_Offset"}));
    let uv = b.node("UV", Json::Null);
    let tile = b.node("Tiling And Offset", json!({"in.Tiling": [2.0, 3.0]}));
    b.link(uv, 0, tile, 0);
    let samp = b.op("Sample Texture 2D", &[(ptex, 0), (tile, 0)]);
    let mul = b.op("Multiply", &[(samp, 0), (pcol, 0)]);
    let sw = b.node("Swizzle", json!({"mask": "zyx"}));
    b.link(mul, 0, sw, 0);
    let noise = b.node("Simple Noise", Json::Null);
    let gnoise = b.node("Gradient Noise", json!({"in.Scale": [5.0]}));
    let checker = b.node("Checkerboard", json!({"in.Color A": [0.1, 0.2, 0.3]}));
    let lerp = b.op("Lerp", &[(sw, 0), (checker, 0), (noise, 0)]);
    let kw = b.node("Keyword", json!({"keyword": "DETAIL_ON"}));
    b.link(lerp, 0, kw, 0);
    b.link(sw, 0, kw, 1);
    let cf = b.node(
        "Custom Function",
        json!({"function": "Scale", "body": "Out = In * Amount;",
               "inputs": [{"name": "In", "dims": 3}, {"name": "Amount", "dims": 1}],
               "outputs": [{"name": "Out", "dims": 3}]}),
    );
    b.link(kw, 0, cf, 0);
    b.link(gnoise, 0, cf, 1);
    b.link(cf, 0, master, 0);
    // Normal.
    let nrm = b.node("Normal", Json::Null);
    let view = b.node("View Direction", Json::Null);
    let refl = b.op("Reflect", &[(view, 0), (nrm, 0)]);
    let blend = b.node("Lerp", json!({"in.T": [0.1]}));
    b.link(nrm, 0, blend, 0);
    b.link(refl, 0, blend, 1);
    let nn = b.op("Normalize", &[(blend, 0)]);
    b.link(nn, 0, master, 1);
    // Emission.
    let fres = b.op("Fresnel", &[(nrm, 0), (view, 0), (pstr, 0)]);
    let col = b.node("Color", json!({"value": [0.2, 0.6, 1.0, 1.0]}));
    let em = b.op("Multiply", &[(fres, 0), (col, 0)]);
    b.link(em, 0, master, 2);
    // Specular.
    let split = b.op("Split", &[(poff, 0)]);
    let spec = b.op("Saturate", &[(split, 1)]);
    b.link(spec, 0, master, 3);
    // Shininess.
    let time = b.node("Time", Json::Null);
    let remap = b.op("Remap", &[(time, 1)]);
    let post = b.op("Posterize", &[(remap, 0)]);
    let maxn = b.node("Maximum", json!({"in.B": [8.0]}));
    b.link(post, 0, maxn, 0);
    let shin = b.op("Multiply", &[(maxn, 0), (pcnt, 0)]);
    b.link(shin, 0, master, 4);
    // Alpha.
    let pos = b.node("Position", Json::Null);
    let cam = b.node("Camera Position", Json::Null);
    let cross = b.op("Cross Product", &[(pos, 0), (cam, 0)]);
    let dot = b.op("Dot Product", &[(cross, 0), (view, 0)]);
    let one = b.node("Float", json!({"value": 1.0}));
    let scr = b.node("Screen Position", Json::Null);
    let ssplit = b.op("Split", &[(scr, 0)]);
    let br = b.op("Branch", &[(dot, 0), (one, 0), (ssplit, 0)]);
    b.link(br, 0, master, 5);
    let thr = b.node("Float", json!({"value": 0.25}));
    b.link(thr, 0, master, 6);
    // Vertex offset: a texture read in the vertex stage, object-space inputs, Combine, Distance, Length.
    let opos = b.node("Position", json!({"space": "Object"}));
    let onrm = b.node("Normal", json!({"space": "Object"}));
    let v3 = b.node("Vector 3", json!({"value": [0.0, 1.0, 0.0]}));
    let dist = b.op("Distance", &[(opos, 0), (v3, 0)]);
    let v2 = b.node("Vector 2", json!({"value": [3.0, 4.0]}));
    let len = b.op("Length", &[(v2, 0)]);
    let comb = b.op("Combine", &[(time, 0), (time, 2), (len, 0), (samp, 4)]);
    let small = b.node("Float", json!({"value": 0.01}));
    let scaled = b.op("Multiply", &[(comb, 1), (small, 0)]);
    let push = b.op("Multiply", &[(onrm, 0), (dist, 0)]);
    let push2 = b.op("Multiply", &[(push, 0), (small, 0)]);
    let off = b.op("Add", &[(scaled, 0), (push2, 0)]);
    b.link(off, 0, master, 7);
    b.g
}

fn unlit_graph() -> ShaderGraph {
    let mut g = ShaderGraph::new_graph(false);
    g.target = "Unlit".into();
    g.transparent = true;
    g.cull = 0;
    g.properties = vec![prop("_Base", "Base", PropertyType::Color, [0.5, 0.25, 0.125, 0.75])];
    g.keywords = vec![SGKeyword { name: "FLIP_ON".into(), shader_feature: false }];
    let master = g.nodes[0].id;
    let mut b = Builder { g };
    let v3 = b.node("Vector 3", json!({"value": [0.3, -0.6, 0.9]}));
    let mut cur = v3;
    for t in [
        "Absolute",
        "Negate",
        "One Minus",
        "Saturate",
        "Sine",
        "Cosine",
        "Fraction",
        "Floor",
        "Ceiling",
        "Round",
        "Square Root",
        "Exponential",
        "Log",
        "Sign",
        "Reciprocal",
        "Normalize",
    ] {
        cur = b.op(t, &[(cur, 0)]);
    }
    let v4 = b.node("Vector 4", json!({"value": [0.1, 0.2, 0.3, 0.4]}));
    let addn = b.op("Add", &[(cur, 0), (v4, 0)]); // float4
    let base = b.node("Property", json!({"property": "_Base"}));
    let sub = b.op("Subtract", &[(addn, 0), (base, 0)]);
    let div = b.node("Divide", json!({"in.B": [2.0, 2.0]}));
    b.link(sub, 0, div, 0);
    let pow = b.op("Power", &[(div, 0)]);
    let minn = b.node("Minimum", json!({"in.B": [0.9]}));
    b.link(pow, 0, minn, 0);
    let modn = b.node("Modulo", json!({"in.B": [0.75]}));
    b.link(minn, 0, modn, 0);
    let step = b.node("Step", json!({"in.Edge": [0.1]}));
    b.link(modn, 0, step, 1);
    let clamp = b.node("Clamp", json!({"in.Min": [0.05, 0.05, 0.05], "in.Max": [0.95]}));
    b.link(modn, 0, clamp, 0);
    let smooth = b.node("Smoothstep", Json::Null);
    b.link(clamp, 0, smooth, 2);
    let mixed = b.op("Lerp", &[(smooth, 0), (step, 0)]);
    let colr = b.node("Color", Json::Null);
    let tinted = b.op("Multiply", &[(mixed, 0), (colr, 0)]);
    let sw = b.node("Swizzle", json!({"mask": "rgb"}));
    b.link(tinted, 0, sw, 0);
    let flip = b.op("One Minus", &[(sw, 0)]);
    let kw = b.node("Keyword", json!({"keyword": "FLIP_ON"}));
    b.link(flip, 0, kw, 0);
    b.link(sw, 0, kw, 1);
    // A Custom Function from a file with two outputs.
    let cf = b.node(
        "Custom Function",
        json!({"mode": "File", "file": "Assets/Shaders/Extra.hlsl", "function": "ExtraShade",
               "inputs": [{"name": "C", "dims": 3}], "outputs": [{"name": "Out", "dims": 3}, {"name": "Lum", "dims": 1}]}),
    );
    b.link(kw, 0, cf, 0);
    b.link(cf, 0, master, 0);
    let f = b.node("Float", json!({"value": 0.5}));
    let alpha = b.op("Add", &[(cf, 1), (f, 0)]);
    b.link(alpha, 0, master, 1);
    b.g
}

const EXTRA_HLSL: &str = "void ExtraShade(float3 C, out float3 Out, out float Lum) { Out = C * 0.9; Lum = dot(C, float3(0.3, 0.6, 0.1)); }\n";

#[test]
fn lit_and_unlit_graphs_compile_through_naga() {
    let includes: BTreeMap<String, String> = [("Assets/Shaders/Extra.hlsl".to_owned(), EXTRA_HLSL.to_owned())].into();
    let mut jobs = Vec::new();
    let mut covered = BTreeSet::new();
    for (label, g, kw) in [("lit", lit_graph(), "DETAIL_ON"), ("unlit", unlit_graph(), "FLIP_ON")] {
        let out =
            generate_shader(&g, &format!("Test/{label}"), "Assets/Shaders/Gen.shadergraph", None, 0, &no_subgraphs);
        assert!(out.errors.is_empty(), "{label}: {:?}", out.errors);
        dump(label, &g, &format!("Test/{label}"), "Assets/Shaders/Gen.shadergraph", None, 0, &out.shader_text, &[]);
        let asset = ShaderAsset::parse(&out.shader_text, "Assets/Shaders/Gen.shadergraph");
        assert!(asset.errors.is_empty(), "{:?}", asset.errors);
        assert_eq!(asset.properties.len(), g.properties.len());
        assert!(asset.keywords().contains(kw));
        jobs.push((label.to_owned(), out.shader_text.clone(), vec![]));
        jobs.push((format!("{label} {kw}"), out.shader_text, vec![kw.to_owned()]));
        // Every output port of every node as a preview.
        for n in &g.nodes {
            covered.insert(n.node_type.clone());
            for port in 0..g.outputs(n, &no_subgraphs).len() as i32 {
                let p = generate_shader(
                    &g,
                    "Test/Preview",
                    "Assets/Shaders/Gen.shadergraph",
                    Some(n.id),
                    port,
                    &no_subgraphs,
                );
                assert!(p.errors.is_empty(), "{label} preview {} {}.{port}: {:?}", n.node_type, n.id, p.errors);
                let case = format!("{label}_preview_{}_{port}", n.id);
                dump(
                    &case,
                    &g,
                    "Test/Preview",
                    "Assets/Shaders/Gen.shadergraph",
                    Some(n.id),
                    port,
                    &p.shader_text,
                    &[],
                );
                jobs.push((
                    format!("{label} preview {} (node {}) port {port}", n.node_type, n.id),
                    p.shader_text,
                    vec![],
                ));
            }
        }
    }
    // Everything but SubGraph (covered by smoke_shader_graphs).
    let missing: Vec<&str> = shader_graph_node_types()
        .iter()
        .map(|t| t.node_type.as_str())
        .filter(|t| *t != "SubGraph" && !covered.contains(*t))
        .collect();
    assert!(missing.is_empty(), "node types not covered: {missing:?}");
    let failures = compile_all(&jobs, &includes);
    assert!(failures.is_empty(), "{} of {} failed:\n{}", failures.len(), jobs.len(), failures.join("\n\n"));
}

#[test]
fn groups_round_trip_and_follow_their_nodes() {
    let mut g = ShaderGraph::new_graph(false);
    let a = g.add_node("Multiply", 0.0, 0.0);
    let b = g.add_node("Add", 0.0, 100.0);
    assert!(g.to_json().get("groups").is_none(), "graphs without groups keep the C++ layout");
    let gid = g.add_group("Lighting", &[a, b]);
    assert!(gid > b);
    let j = g.to_json();
    assert_eq!(j["groups"], json!([{"id": gid, "title": "Lighting", "nodes": [a, b]}]));
    let back = ShaderGraph::from_json(&j).unwrap();
    assert_eq!(back.groups, g.groups);
    assert!(back.next_id > gid);
    // A node grouped again leaves its old group; removed nodes leave theirs; empty groups go.
    let other = g.add_group("Other", &[b]);
    assert_eq!(g.group(gid).unwrap().nodes, [a]);
    assert_eq!(g.group_of(b).map(|x| x.id), Some(other));
    g.remove_node(b);
    assert!(g.group(other).is_none() && g.group_of(b).is_none());
    g.ungroup_nodes(&[a]);
    assert!(g.groups.is_empty());
}
