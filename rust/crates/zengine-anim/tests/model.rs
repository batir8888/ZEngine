//! Model import (port of tests/smoke_model.cpp): a procedurally generated skinned glTF (embedded buffers) is
//! imported, instantiated and animated; import settings, extracted materials, references and packages.
//!
//! Skinning is also checked on the CPU here (bone matrices x bind poses); the C++ checks from the rendered image,
//! LOD groups and frustum culling are in `model_render.rs`.

use std::path::Path;
use std::sync::Arc;

use serde_json::json;
use zengine_anim::{
    ModelImportClip, ModelImportSettings, extract_model_materials, install, instantiate_model, load_clip, load_model,
    model_import_settings, resolve_animation_path, sample, set_model_import_settings,
};
use zengine_assets::{AssetDatabase, AssetType};
use zengine_core::{ObjectId, files};
use zengine_math::Vec3;
use zengine_scene::components::{
    Animator, MeshCollider, MeshRenderer, SkinnedMeshRenderer, register_builtin_components,
};
use zengine_scene::{Component, Scene};

mod common;
use common::build_gltf;

fn near(a: f32, b: f32, eps: f32) -> bool {
    (a - b).abs() < eps
}

fn find_named(s: &Scene, name: &str) -> Option<ObjectId> {
    s.objects().iter().copied().find(|&g| s.get(g).unwrap().name == name)
}

fn has<T: Component>(s: &Scene, go: ObjectId) -> bool {
    s.find_component::<T>(go).is_some()
}

/// CPU skinning of a mesh vertex with the bone objects' current world matrices.
fn skinned_position(scene: &Scene, smr: &SkinnedMeshRenderer, mesh: &zengine_assets::Mesh, v: usize) -> Vec3 {
    let bones = smr.bone_objects(scene);
    let (p, sw) = (mesh.vertices[v].position, mesh.skin[v]);
    let mut out = Vec3::ZERO;
    for k in 0..4 {
        let (j, w) = (sw.joints[k] as usize, sw.weights[k]);
        if w == 0.0 {
            continue;
        }
        let m = mesh.bind_poses[j] * scene.local_to_world(bones[j].unwrap());
        out += m.transform_point(p) * w;
    }
    out
}

#[test]
fn model_import() {
    register_builtin_components();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::create_dir_all(root.join("Assets")).unwrap();
    let mut db = AssetDatabase::new();
    db.set_project_root(root);
    install(&mut db);
    files::write_text_file(root.join("Assets/strip.gltf"), &build_gltf()).unwrap();
    db.refresh();
    let rec = db.find_by_path("Assets/strip.gltf").cloned();
    assert!(rec.as_ref().is_some_and(|r| r.asset_type == AssetType::Model));
    let r = rec.unwrap().guid.to_string();

    let model = load_model(&mut db, &r).expect("model");
    assert!(model.nodes.len() == 4 && model.roots.len() == 1);
    assert!(model.meshes.len() == 1 && model.meshes[0].primitives.len() == 1);
    assert!(model.skins.len() == 1 && model.skins[0].joints.len() == 2);
    assert!(model.materials.len() == 1 && model.clips.len() == 1);
    let mesh = db.load_mesh(&format!("{r}#m0.0")).expect("mesh");
    assert!(mesh.is_skinned() && mesh.vertices.len() == 4 && mesh.indices.len() == 6 && mesh.bind_poses.len() == 2);
    // Handedness: +X in the file becomes -X in the engine.
    assert!((mesh.vertices[1].position.x + 0.5).abs() < 1e-4);
    assert!(db.load_material(&format!("{r}#mat0")).is_some_and(|m| m.double_sided));
    let clip = load_clip(&mut db, &format!("{r}#anim0")).expect("clip");
    assert!(near(clip.length, 1.0, 1e-3) && clip.bindings.len() == 4);
    assert_eq!(clip.bindings[0].path, "Armature/Bone0/Bone1");

    // ---- instantiate and animate
    let mut scene = Scene::new();
    let container = instantiate_model(&mut db, &mut scene, &r, None).expect("instance");
    assert!(has::<Animator>(&scene, container));
    let body = find_named(&scene, "Body").expect("Body");
    let smr = scene.get_component::<SkinnedMeshRenderer>(body).expect("SkinnedMeshRenderer").clone();
    assert!(smr.bones.as_array().is_some_and(|b| b.len() == 2));
    assert!(resolve_animation_path(&scene, container, "Armature/Bone0/Bone1").is_some());

    // Bind pose: a vertical bar.
    sample(&mut scene, container, &clip, 0.0);
    for v in 0..4 {
        let p = skinned_position(&scene, &smr, &mesh, v);
        assert!((p - mesh.vertices[v].position).length() < 1e-3, "vertex {v} moved in the bind pose: {p:?}");
    }
    // Bent by 90 degrees at the elbow (y = 1): the upper half lies sideways, the lower half is unchanged.
    sample(&mut scene, container, &clip, 0.999); // looping clip: exactly 1.0 would wrap to 0
    for v in 0..2 {
        assert!((skinned_position(&scene, &smr, &mesh, v) - mesh.vertices[v].position).length() < 1e-3);
    }
    for v in 2..4 {
        let p = skinned_position(&scene, &smr, &mesh, v);
        assert!(p.x.abs() > 0.7 && (p.y - 1.0).abs() < 0.6, "upper vertex {v} not bent sideways: {p:?}");
    }

    // ---- import settings (FR-AST-05)
    let path = "Assets/strip.gltf";
    let b1 = db.load_mesh(&format!("{r}#m0.0")).unwrap().bounds;
    let node_t = load_model(&mut db, &r).unwrap().nodes[1].translation;
    let mut s = ModelImportSettings { scale: 2.0, normals: 1, smoothing_angle: 30.0, ..Default::default() };
    s.clips.push(ModelImportClip {
        name: load_clip(&mut db, &format!("{r}#anim0")).unwrap().name.clone(),
        rename: "Bend".into(),
        import: true,
        looping: false,
    });
    assert!(set_model_import_settings(&mut db, path, &s));
    assert_eq!(model_import_settings(&db, path), s); // round trip through the .meta
    let m2 = db.load_mesh(&format!("{r}#m0.0")).expect("mesh");
    assert!(
        near(m2.bounds.max.y, b1.max.y * 2.0, 1e-3) && near(m2.bounds.min.x, b1.min.x * 2.0, 1e-3) && m2.is_skinned()
    );
    assert!(near(load_model(&mut db, &r).unwrap().nodes[1].translation.length(), node_t.length() * 2.0, 1e-3));
    assert!(m2.vertices.iter().all(|v| near(v.normal.length(), 1.0, 1e-3)));
    let c2 = load_clip(&mut db, &format!("{r}#anim0")).expect("clip");
    assert!(c2.name == "Bend" && !c2.looping);

    // No rig, no animation, no materials, colliders.
    let s = ModelImportSettings {
        rig: 0,
        import_animation: false,
        materials: 1,
        generate_colliders: true,
        ..Default::default()
    };
    assert!(set_model_import_settings(&mut db, path, &s));
    assert!(!db.load_mesh(&format!("{r}#m0.0")).unwrap().is_skinned());
    assert!(load_clip(&mut db, &format!("{r}#anim0")).is_none());
    assert!(db.load_material(&format!("{r}#mat0")).is_some_and(|m| m.name == "Default"));
    let mut s2 = Scene::new();
    let r2 = instantiate_model(&mut db, &mut s2, &r, None).expect("instance");
    let body2 = find_named(&s2, "Body").expect("Body");
    assert!(!has::<Animator>(&s2, r2));
    assert!(has::<MeshRenderer>(&s2, body2) && has::<MeshCollider>(&s2, body2));
    assert!(!has::<SkinnedMeshRenderer>(&s2, body2));

    // Extracted materials: .mat files next to the model, remapped.
    assert!(set_model_import_settings(&mut db, path, &ModelImportSettings::default()));
    assert_eq!(extract_model_materials(&mut db, path), 1);
    let ex = model_import_settings(&db, path);
    assert_eq!(ex.remap.len(), 1);
    let ext_ref = ex.remap.values().next().unwrap().clone();
    let ext_path = db.path_from_ref(&ext_ref);
    assert!(ext_path.starts_with("Assets/strip Materials/") && db.absolute_path(&ext_path).exists());
    let ext_mat = db.load_material(&format!("{r}#mat0")).expect("material");
    assert!(Arc::ptr_eq(&ext_mat, &db.load_material(&ext_ref).unwrap()) && ext_mat.double_sided);

    // ---- references, dependencies, duplicate, packages (FR-AST-10/12)
    files::write_text_file(root.join("Assets/Holder.prefab"), &format!("{{\"objects\":[{{\"mesh\":\"{r}#m0.0\"}}]}}"))
        .unwrap();
    db.refresh();
    assert_eq!(db.find_references(path), vec!["Assets/Holder.prefab".to_owned()]);
    let deps = db.dependencies("Assets/Holder.prefab", true); // the model, and through its remap the material
    assert!(deps.len() == 2 && deps.iter().any(|d| d == path) && deps.contains(&ext_path));
    assert_eq!(db.dependencies("Assets/Holder.prefab", false).len(), 1);
    let copy = db.duplicate_asset("Assets/Holder.prefab").expect("copy");
    assert!(copy != "Assets/Holder.prefab");
    assert!(db.find_by_path(&copy).unwrap().guid != db.find_by_path("Assets/Holder.prefab").unwrap().guid);
    assert_eq!(db.find_references(path).len(), 2);

    let holder_guid = db.find_by_path("Assets/Holder.prefab").unwrap().guid.to_string();
    let mut pack = vec!["Assets/Holder.prefab".to_owned()];
    pack.extend(deps.iter().cloned());
    let pkg = root.join("test.zenginepackage");
    db.export_package(&pack, &pkg).unwrap();
    std::fs::remove_file(db.absolute_path("Assets/Holder.prefab")).unwrap();
    std::fs::remove_file(db.absolute_path("Assets/Holder.prefab.meta")).unwrap();
    db.refresh();
    assert!(db.find_by_path("Assets/Holder.prefab").is_none());
    let items = db.read_package(Path::new(&pkg)).unwrap();
    assert_eq!(items.len(), 3);
    let fresh = items.iter().filter(|i| i.status == 0).count();
    let replace = items.iter().filter(|i| i.status == 1).count();
    assert!(fresh == 1 && replace == 2);
    assert_eq!(db.import_package(&items), 3);
    let back = db.find_by_path("Assets/Holder.prefab").map(|r| r.guid.to_string());
    assert_eq!(back.as_deref(), Some(holder_guid.as_str())); // GUIDs survive the round trip
    assert!(load_model(&mut db, &r).is_some());
}

/// Not in the C++ smoke test: a GLB with its BIN chunk, an embedded PNG texture, a triangle fan without
/// indices and a node matrix.
#[test]
fn glb_with_texture() {
    let dir = tempfile::tempdir().unwrap();
    let png_file = dir.path().join("px.png");
    assert!(zengine_assets::save_png(&png_file, 2, 1, &[255, 0, 0, 255, 0, 255, 0, 255]));
    let png = std::fs::read(&png_file).unwrap();

    let mut bin: Vec<u8> = Vec::new();
    for p in [[0.0f32, 0.0, 0.0], [1.0, 0.0, 0.0], [1.0, 1.0, 0.0], [0.0, 1.0, 0.0]] {
        p.iter().for_each(|c| bin.extend(c.to_le_bytes()));
    }
    let png_off = bin.len();
    bin.extend(&png);
    while !bin.len().is_multiple_of(4) {
        bin.push(0);
    }
    let doc = json!({
        "asset": {"version": "2.0"},
        "buffers": [{"byteLength": bin.len()}],
        "bufferViews": [{"buffer": 0, "byteOffset": 0, "byteLength": 48},
                        {"buffer": 0, "byteOffset": png_off, "byteLength": png.len()}],
        "accessors": [{"bufferView": 0, "componentType": 5126, "count": 4, "type": "VEC3"}],
        "images": [{"name": "Px", "bufferView": 1, "mimeType": "image/png"}],
        "textures": [{"source": 0}],
        "materials": [{"pbrMetallicRoughness": {"baseColorTexture": {"index": 0}}, "alphaMode": "MASK"}],
        "meshes": [{"primitives": [{"attributes": {"POSITION": 0}, "mode": 6, "material": 0}]}],
        "nodes": [{"mesh": 0, "matrix": [1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 2, 3, 4, 1]}],
    });
    let mut json = doc.to_string().into_bytes();
    while !json.len().is_multiple_of(4) {
        json.push(b' ');
    }
    let mut glb = Vec::new();
    glb.extend(b"glTF");
    glb.extend(2u32.to_le_bytes());
    glb.extend(((12 + 8 + json.len() + 8 + bin.len()) as u32).to_le_bytes());
    glb.extend((json.len() as u32).to_le_bytes());
    glb.extend(0x4E4F534Au32.to_le_bytes());
    glb.extend(&json);
    glb.extend((bin.len() as u32).to_le_bytes());
    glb.extend(0x004E4942u32.to_le_bytes());
    glb.extend(&bin);
    let file = dir.path().join("quad.glb");
    std::fs::write(&file, &glb).unwrap();

    let m = zengine_anim::load_gltf(&file, "G").expect("glb");
    assert_eq!(m.name, "quad");
    let tex = m.textures[0].as_ref().expect("texture");
    assert!(tex.name == "Px" && tex.width == 2 && tex.height == 1 && tex.rgba[..4] == [255, 0, 0, 255]);
    let mat = m.materials[0].as_ref().unwrap();
    assert!(mat.name == "Material" && mat.albedo_map == "G#tex0" && mat.blend_mode == 1 && near(mat.cutoff, 0.5, 1e-6));
    let mesh = m.meshes[0].primitives[0].mesh.as_ref().unwrap();
    assert_eq!(m.meshes[0].name, "Mesh0");
    // Fan (0 1 2) (0 2 3), winding reversed for the mirrored X; normals calculated (no NORMAL attribute).
    assert_eq!(mesh.indices, vec![0, 2, 1, 0, 3, 2]);
    assert!(mesh.vertices.iter().all(|v| near(v.normal.length(), 1.0, 1e-4)));
    let n = &m.nodes[0];
    assert!(n.name == "Node0" && m.roots == vec![0]);
    assert!(near(n.translation.x, -2.0, 1e-5) && near(n.translation.y, 3.0, 1e-5) && near(n.translation.z, 4.0, 1e-5));
    assert!(near(n.scale.x, 1.0, 1e-5) && near(n.rotation.w.abs(), 1.0, 1e-5));
}

/// 32-bit and 16-bit index accessors are read as integers.
#[test]
fn glb_integer_indices() {
    let dir = tempfile::tempdir().unwrap();
    let mut bin: Vec<u8> = Vec::new();
    for p in [[0.0f32, 0.0, 0.0], [1.0, 0.0, 0.0], [1.0, 1.0, 0.0], [0.0, 1.0, 0.0]] {
        p.iter().for_each(|c| bin.extend(c.to_le_bytes()));
    }
    [0u32, 1, 2, 0, 2, 3].iter().for_each(|i| bin.extend(i.to_le_bytes()));
    [0u16, 1, 2, 0, 2, 3].iter().for_each(|i| bin.extend(i.to_le_bytes()));
    let doc = json!({
        "asset": {"version": "2.0"},
        "buffers": [{"byteLength": bin.len()}],
        "bufferViews": [{"buffer": 0, "byteOffset": 0, "byteLength": 48},
                        {"buffer": 0, "byteOffset": 48, "byteLength": 24},
                        {"buffer": 0, "byteOffset": 72, "byteLength": 12}],
        "accessors": [{"bufferView": 0, "componentType": 5126, "count": 4, "type": "VEC3"},
                      {"bufferView": 1, "componentType": 5125, "count": 6, "type": "SCALAR"},
                      {"bufferView": 2, "componentType": 5123, "count": 6, "type": "SCALAR"}],
        "meshes": [{"primitives": [{"attributes": {"POSITION": 0}, "indices": 1},
                                   {"attributes": {"POSITION": 0}, "indices": 2}]}],
        "nodes": [{"mesh": 0}],
    });
    let mut json = doc.to_string().into_bytes();
    while !json.len().is_multiple_of(4) {
        json.push(b' ');
    }
    let mut glb = Vec::new();
    glb.extend(b"glTF");
    glb.extend(2u32.to_le_bytes());
    glb.extend(((12 + 8 + json.len() + 8 + bin.len()) as u32).to_le_bytes());
    glb.extend((json.len() as u32).to_le_bytes());
    glb.extend(0x4E4F534Au32.to_le_bytes());
    glb.extend(&json);
    glb.extend((bin.len() as u32).to_le_bytes());
    glb.extend(0x004E4942u32.to_le_bytes());
    glb.extend(&bin);
    let file = dir.path().join("quad.glb");
    std::fs::write(&file, &glb).unwrap();

    let m = zengine_anim::load_gltf(&file, "G").expect("glb");
    for p in &m.meshes[0].primitives {
        // Winding reversed for the mirrored X.
        assert_eq!(p.mesh.as_ref().unwrap().indices, vec![0, 2, 1, 0, 3, 2]);
    }
}
