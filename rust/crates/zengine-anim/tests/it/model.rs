//! Model import (port of tests/smoke_model.cpp): a procedurally generated skinned glTF (embedded buffers) is
//! imported, instantiated and animated; import settings, extracted materials, references and packages.
//!
//! Skinning is also checked on the CPU here (bone matrices x bind poses); the C++ checks from the rendered image,
//! LOD groups and frustum culling are in `model_render.rs`.

use std::path::Path;
use std::sync::Arc;

use serde_json::json;
use zengine_anim::{
    AnimationSystem, ModelImportClip, ModelImportSettings, collect_animatable, extract_model_materials, install,
    instantiate_model, load_clip, load_model, model_import_settings, read_animated, resolve_animation_path, sample,
    set_model_import_settings,
};
use zengine_assets::{AssetDatabase, AssetType};
use zengine_core::{Json, ObjectId, files};
use zengine_math::Vec3;
use zengine_scene::components::{
    Animator, MeshCollider, MeshRenderer, SkinnedMeshRenderer, register_builtin_components,
};
use zengine_scene::{Component, Scene};

use crate::common::{base64, build_gltf};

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

/// The strip of [`build_gltf`] with first and second UVs, a dense morph target "Lift" (the upper vertices 0.25 along
/// +X of the file), a sparse one "Push" (vertex 3 by 0.5 along Z, with a normal delta), the mesh's weights and the
/// node's, and a normal map on the second UV set.
fn morph_gltf() -> String {
    let mut j: Json = serde_json::from_str(&build_gltf()).unwrap();
    let mut buf: Vec<u8> = Vec::new();
    let mut put = |fs: &[f32]| {
        let o = buf.len();
        fs.iter().for_each(|f| buf.extend(f.to_le_bytes()));
        (o, buf.len() - o)
    };
    let uv0 = put(&[0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 1.0, 1.0]);
    let uv1 = put(&[0.5, 0.5, 0.75, 0.5, 0.5, 0.75, 0.75, 0.75]);
    let lift = put(&[0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.25, 0.0, 0.0, 0.25, 0.0, 0.0]);
    let push = put(&[0.0, 0.0, 0.5]);
    let push_n = put(&[0.0, 1.0, 0.0]);
    let index = {
        let o = buf.len();
        buf.extend(3u16.to_le_bytes());
        buf.extend([0, 0]);
        (o, 2)
    };
    let views = j["bufferViews"].as_array_mut().unwrap();
    let first = views.len();
    for (o, len) in [uv0, uv1, lift, push, push_n, index] {
        views.push(json!({"buffer": 1, "byteOffset": o, "byteLength": len}));
    }
    j["buffers"].as_array_mut().unwrap().push(
        json!({"byteLength": buf.len(), "uri": format!("data:application/octet-stream;base64,{}", base64(&buf))}),
    );
    let accessors = j["accessors"].as_array_mut().unwrap();
    let a = accessors.len();
    let sparse = |values: usize| {
        json!({"componentType": 5126, "count": 4, "type": "VEC3", "sparse": {"count": 1,
            "indices": {"bufferView": first + 5, "componentType": 5123}, "values": {"bufferView": values}}})
    };
    accessors.extend([
        json!({"bufferView": first, "componentType": 5126, "count": 4, "type": "VEC2"}),
        json!({"bufferView": first + 1, "componentType": 5126, "count": 4, "type": "VEC2"}),
        json!({"bufferView": first + 2, "componentType": 5126, "count": 4, "type": "VEC3"}),
        sparse(first + 3),
        sparse(first + 4),
    ]);
    let mesh = &mut j["meshes"][0];
    mesh["weights"] = json!([0.5, 0.0]);
    mesh["extras"] = json!({"targetNames": ["Lift", "Push"]});
    let prim = &mut mesh["primitives"][0];
    prim["attributes"]["TEXCOORD_0"] = json!(a);
    prim["attributes"]["TEXCOORD_1"] = json!(a + 1);
    prim["targets"] = json!([{"POSITION": a + 2}, {"POSITION": a + 3, "NORMAL": a + 4}]);
    j["materials"][0]["normalTexture"] = json!({"index": 0, "texCoord": 1});
    j["nodes"][3]["weights"] = json!([0.25, -1.0]);
    j.to_string()
}

#[test]
fn import_sparse_higher_uv_sets_and_select_material_chart() {
    let mut source: Json = serde_json::from_str(&morph_gltf()).unwrap();
    let attrs = &mut source["meshes"][0]["primitives"][0]["attributes"];
    attrs["TEXCOORD_2"] = attrs["TEXCOORD_1"].clone();
    attrs["TEXCOORD_7"] = attrs["TEXCOORD_0"].clone();
    attrs["TEXCOORD_12"] = attrs["POSITION"].clone(); // wrong accessor shape
    source["materials"][0]["normalTexture"]["texCoord"] = json!(7);
    let model = zengine_anim::load_gltf_bytes(source.to_string().as_bytes(), "uv.gltf", Path::new("."), "uv").unwrap();
    let mut mesh = model.meshes[0].primitives[0].mesh.as_deref().unwrap().clone();
    assert_eq!(model.materials[0].as_ref().unwrap().uv1_maps, zengine_assets::Material::UV1_NORMAL);
    assert_eq!(mesh.extra_uvs.len(), 2);
    assert_eq!(mesh.material_uv_set, Some(7));
    mesh.reorder_vertices(&[3, 0, 3, 2]);
    assert_eq!(mesh.extra_uvs[&2], mesh.uv1);
    assert_eq!(mesh.material_uvs(), mesh.vertices.iter().map(|v| v.uv).collect::<Vec<_>>());
    assert_ne!(mesh.material_uvs(), mesh.uv1);
}

/// glTF morph targets (dense and sparse, names, weights of the mesh and the node), the second UV set and a map on it;
/// the targets follow the vertices through the import settings' normals and scale.
#[test]
fn model_blend_shapes_and_second_uvs() {
    register_builtin_components();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::create_dir_all(root.join("Assets")).unwrap();
    let mut db = AssetDatabase::new();
    db.set_project_root(root);
    install(&mut db);
    files::write_text_file(root.join("Assets/morph.gltf"), &morph_gltf()).unwrap();
    db.refresh();
    let r = db.find_by_path("Assets/morph.gltf").unwrap().guid.to_string();

    let mesh = db.load_mesh(&format!("{r}#m0.0")).expect("mesh");
    assert_eq!(mesh.uv1.len(), mesh.vertices.len());
    let names: Vec<&str> = mesh.blend_shapes.iter().map(|b| b.name.as_str()).collect();
    assert_eq!(names, ["Lift", "Push"]);
    assert_eq!(mesh.blend_shapes.iter().map(|b| b.default_weight).collect::<Vec<_>>(), [0.5, 0.0]);
    let check = |mesh: &zengine_assets::Mesh, scale: f32| {
        let (lift, push) = (&mesh.blend_shapes[0], &mesh.blend_shapes[1]);
        assert!(!lift.vertices.is_empty() && lift.normals.is_empty());
        for (k, &v) in lift.vertices.iter().enumerate() {
            assert!(near(mesh.vertices[v as usize].position.y, 2.0 * scale, 1e-4), "Lift moves the upper vertices");
            assert!((lift.positions[k] - Vec3::new(-0.25 * scale, 0.0, 0.0)).length() < 1e-5, "mirrored X");
        }
        assert!(!push.vertices.is_empty() && push.normals.len() == push.vertices.len());
        for (k, &v) in push.vertices.iter().enumerate() {
            let p = mesh.vertices[v as usize].position;
            assert!(near(p.x, -0.5 * scale, 1e-4) && near(p.y, 2.0 * scale, 1e-4), "file vertex 3: {p:?}");
            assert!((push.positions[k] - Vec3::new(0.0, 0.0, 0.5 * scale)).length() < 1e-5);
            assert!((push.normals[k] - Vec3::new(0.0, 1.0, 0.0)).length() < 1e-5);
        }
        // The second UVs stay with their vertices: (0.75, 0.75) at file vertex 3.
        for (v, uv) in mesh.vertices.iter().zip(&mesh.uv1) {
            assert!(near(uv.x, if v.position.x < 0.0 { 0.75 } else { 0.5 }, 1e-5), "{v:?} {uv:?}");
            assert!(near(uv.y, if v.position.y > 1.0 * scale { 0.75 } else { 0.5 }, 1e-5), "{v:?} {uv:?}");
        }
        let mut morphed = Vec::new();
        mesh.deformed_vertices(&[1.0, -1.0], None, &mut morphed);
        for (v, m) in mesh.vertices.iter().zip(&morphed) {
            let upper = v.position.y > 1.0 * scale;
            let corner = upper && v.position.x < 0.0;
            let want = v.position
                + if upper { Vec3::new(-0.25 * scale, 0.0, 0.0) } else { Vec3::ZERO }
                + if corner { Vec3::new(0.0, 0.0, -0.5 * scale) } else { Vec3::ZERO };
            assert!((m.position - want).length() < 1e-4, "{m:?} != {want:?}");
            assert!(near(m.normal.length(), 1.0, 1e-4));
        }
    };
    check(&mesh, 1.0);
    let mat = db.load_material(&format!("{r}#mat0")).unwrap();
    assert_eq!(mat.uv1_maps, zengine_assets::Material::UV1_NORMAL);
    let back = zengine_assets::Material::from_json(&mat.to_json(), "m");
    assert_eq!(back.uv1_maps, mat.uv1_maps, "uv1Maps round trip");

    // The node's weights win over the mesh's.
    let mut scene = Scene::new();
    instantiate_model(&mut db, &mut scene, &r, None).expect("instance");
    let body = find_named(&scene, "Body").expect("Body");
    let smr = scene.get_component::<SkinnedMeshRenderer>(body).unwrap();
    assert_eq!(smr.blend_shape_weights, [0.25, -1.0]);

    // Recalculated normals split and weld the vertices again, the scale scales the deltas.
    let s = ModelImportSettings { scale: 2.0, normals: 1, ..Default::default() };
    assert!(set_model_import_settings(&mut db, "Assets/morph.gltf", &s));
    let scaled = db.load_mesh(&format!("{r}#m0.0")).expect("mesh");
    check(&scaled, 2.0);
}

/// Quaternion keys exported on either side of the sphere (`q` next to `-q'`) play as the short turn between them:
/// the strip's clip turns the upper bone by 45 degrees at 0.5 s with that key negated, and the node's rest rotation
/// is the identity written as `-1`.
#[test]
fn rotation_keys_on_opposite_hemispheres_turn_the_short_way() {
    register_builtin_components();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::create_dir_all(root.join("Assets")).unwrap();
    let mut db = AssetDatabase::new();
    db.set_project_root(root);
    install(&mut db);
    let mut j: Json = serde_json::from_str(&build_gltf()).unwrap();
    let (s45, c45) = (22.5f32.to_radians().sin(), 22.5f32.to_radians().cos());
    let s = std::f32::consts::FRAC_1_SQRT_2;
    let mut buf: Vec<u8> = Vec::new();
    for f in [0.0f32, 0.5, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, -s45, -c45, 0.0, 0.0, s, s] {
        buf.extend(f.to_le_bytes());
    }
    j["buffers"].as_array_mut().unwrap().push(
        json!({"byteLength": buf.len(), "uri": format!("data:application/octet-stream;base64,{}", base64(&buf))}),
    );
    let views = j["bufferViews"].as_array_mut().unwrap();
    let v = views.len();
    views.push(json!({"buffer": 1, "byteOffset": 0, "byteLength": 12}));
    views.push(json!({"buffer": 1, "byteOffset": 12, "byteLength": 48}));
    let accessors = j["accessors"].as_array_mut().unwrap();
    let a = accessors.len();
    accessors.push(json!({"bufferView": v, "componentType": 5126, "count": 3, "type": "SCALAR"}));
    accessors.push(json!({"bufferView": v + 1, "componentType": 5126, "count": 3, "type": "VEC4"}));
    j["animations"][0]["samplers"][0] = json!({"input": a, "output": a + 1, "interpolation": "LINEAR"});
    j["nodes"][2]["rotation"] = json!([0, 0, 0, -1]);
    files::write_text_file(root.join("Assets/flip.gltf"), &j.to_string()).unwrap();
    db.refresh();
    let r = db.find_by_path("Assets/flip.gltf").unwrap().guid.to_string();

    let clip = load_clip(&mut db, &format!("{r}#anim0")).expect("clip");
    let curve = |p: &str| clip.bindings[clip.find("Armature/Bone0/Bone1", "Transform", p).unwrap()].curve.keys.clone();
    let [x, y, z, w] = ["x", "y", "z", "w"].map(|c| curve(&format!("localRotation.{c}")));
    let key = |k: usize| [x[k].value, y[k].value, z[k].value, w[k].value];
    let dot = |a: [f32; 4], b: [f32; 4]| a.iter().zip(&b).map(|(a, b)| a * b).sum::<f32>();
    assert!(dot(key(0), [0.0, 0.0, 0.0, -1.0]) > 0.99, "the first key on the rest rotation's side: {:?}", key(0));
    assert!(dot(key(0), key(1)) > 0.9 && dot(key(1), key(2)) > 0.9, "{:?} {:?} {:?}", key(0), key(1), key(2));

    let mut scene = Scene::new();
    let container = instantiate_model(&mut db, &mut scene, &r, None).expect("instance");
    let bone = find_named(&scene, "Bone1").unwrap();
    for (t, degrees) in [(0.1, 9.0), (0.25, 22.5), (0.4, 36.0), (0.75, 67.5)] {
        sample(&mut scene, container, &clip, t);
        let q = scene.transform(bone).local_rotation;
        let angle = 2.0 * q.w.abs().min(1.0).acos().to_degrees();
        assert!(near(angle, degrees, 1.0) && q.x.abs() < 1e-4 && q.y.abs() < 1e-4, "{t} s: {angle} degrees, {q:?}");
    }
}

#[test]
fn gltf_morph_weight_animations_import_and_play() {
    register_builtin_components();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::create_dir_all(root.join("Assets")).unwrap();
    let mut db = AssetDatabase::new();
    db.set_project_root(root);
    install(&mut db);

    let mut j: Json = serde_json::from_str(&morph_gltf()).unwrap();
    let mut anim_buf: Vec<u8> = Vec::new();
    let mut put = |fs: &[f32]| {
        let o = anim_buf.len();
        fs.iter().for_each(|f| anim_buf.extend(f.to_le_bytes()));
        (o, anim_buf.len() - o)
    };
    // Times: [0.0, 1.0] (2 floats), LINEAR weights for 2 targets: [0.0, 1.0, 1.0, 0.25] (4 scalars).
    // CUBICSPLINE weights for 2 targets: [in0, in1, val0, val1, out0, out1] per keyframe.
    let times_v = put(&[0.0, 1.0]);
    let linear_v = put(&[0.0, 1.0, 1.0, 0.25]);
    let cubic_v = put(&[0.0, 0.0, 0.2, 0.8, 0.0, 0.0, 0.0, 0.0, 0.9, 0.1, 0.0, 0.0]);
    let buf_idx = j["buffers"].as_array().unwrap().len();
    j["buffers"].as_array_mut().unwrap().push(
        json!({"byteLength": anim_buf.len(), "uri": format!("data:application/octet-stream;base64,{}", base64(&anim_buf))}),
    );
    let views = j["bufferViews"].as_array_mut().unwrap();
    let v0 = views.len();
    for (o, len) in [times_v, linear_v, cubic_v] {
        views.push(json!({"buffer": buf_idx, "byteOffset": o, "byteLength": len}));
    }
    let accessors = j["accessors"].as_array_mut().unwrap();
    let a0 = accessors.len();
    accessors.push(json!({"bufferView": v0, "componentType": 5126, "count": 2, "type": "SCALAR"}));
    accessors.push(json!({"bufferView": v0 + 1, "componentType": 5126, "count": 4, "type": "SCALAR"}));
    accessors.push(json!({"bufferView": v0 + 2, "componentType": 5126, "count": 12, "type": "SCALAR"}));
    j["animations"] = json!([
        {
            "name": "MorphLinear",
            "samplers": [{"input": a0, "output": a0 + 1, "interpolation": "LINEAR"}],
            "channels": [{"sampler": 0, "target": {"node": 3, "path": "weights"}}]
        },
        {
            "name": "MorphCubic",
            "samplers": [{"input": a0, "output": a0 + 2, "interpolation": "CUBICSPLINE"}],
            "channels": [{"sampler": 0, "target": {"node": 3, "path": "weights"}}]
        }
    ]);
    // A second primitive shares the same targets but uses the primary UVs and another material.
    let mut second = j["meshes"][0]["primitives"][0].clone();
    second["attributes"].as_object_mut().unwrap().remove("TEXCOORD_1");
    second["material"] = json!(1);
    j["materials"].as_array_mut().unwrap().push(json!({"name":"Trim"}));
    j["meshes"][0]["primitives"].as_array_mut().unwrap().push(second);
    files::write_text_file(root.join("Assets/morph_anim.gltf"), &j.to_string()).unwrap();
    db.refresh();
    let r = db.find_by_path("Assets/morph_anim.gltf").unwrap().guid.to_string();

    let cubic = load_clip(&mut db, &format!("{r}#anim1")).expect("cubic clip");
    let c0 =
        &cubic.bindings[cubic.find("Armature/Body", "SkinnedMeshRenderer", "blendShape.0").expect("bs0")].curve.keys;
    let c1 =
        &cubic.bindings[cubic.find("Armature/Body", "SkinnedMeshRenderer", "blendShape.1").expect("bs1")].curve.keys;
    assert!(near(c0[0].value, 0.2, 1e-5) && near(c0[1].value, 0.9, 1e-5), "{c0:?}");
    assert!(near(c1[0].value, 0.8, 1e-5) && near(c1[1].value, 0.1, 1e-5), "{c1:?}");

    let mut scene = Scene::new();
    let container = instantiate_model(&mut db, &mut scene, &r, None).expect("instance");
    let body = find_named(&scene, "Body").expect("Body");
    assert_eq!(scene.first_of_each::<SkinnedMeshRenderer>().len(), 1);
    assert_eq!(scene.objects().len(), 5, "container and four original nodes");
    let renderer = scene.get_component::<SkinnedMeshRenderer>(body).unwrap();
    assert_eq!(renderer.mesh, format!("{r}#m0"));
    assert_eq!(renderer.sub_mesh_material(0), format!("{r}#mat0"));
    assert_eq!(renderer.sub_mesh_material(1), format!("{r}#mat1"));
    let mesh = db.load_mesh(&renderer.mesh).unwrap();
    let part = db.load_mesh(&format!("{r}#m0.1")).expect("old primitive references still work");
    assert_eq!(mesh.sub_meshes, [0..6, 6..12]);
    assert_eq!(mesh.vertices.len(), part.vertices.len() * 2);
    assert_eq!(mesh.skin.len(), mesh.vertices.len());
    assert_eq!(mesh.uv1.len(), mesh.vertices.len());
    for (i, v) in part.vertices.iter().enumerate() {
        assert_eq!(mesh.uv1[part.vertices.len() + i], v.uv);
    }
    for (i, shape) in part.blend_shapes.iter().enumerate() {
        let combined = &mesh.blend_shapes[i];
        assert_eq!(combined.vertices.len(), 2 * shape.vertices.len());
        assert_eq!(combined.positions, shape.positions.repeat(2));
        assert_eq!(combined.normals, shape.normals.repeat(2));
        for (&a, &b) in combined.vertices[shape.vertices.len()..].iter().zip(&shape.vertices) {
            assert_eq!(a, b + part.vertices.len() as u32);
        }
    }
    assert_eq!(cubic.bindings.len(), 2, "one animation track per target");
    let props = collect_animatable(&mut scene, body);
    assert!(
        props.iter().any(|p| p.component == "SkinnedMeshRenderer" && p.property == "blendShape.0")
            && props.iter().any(|p| p.component == "SkinnedMeshRenderer" && p.property == "blendShape.1"),
        "{props:?}"
    );
    assert!(near(read_animated(&mut scene, body, "SkinnedMeshRenderer", "blendShape.0").unwrap(), 0.25, 1e-5));

    let mut sys = AnimationSystem::new();
    sys.update(&mut db, &mut scene, 0.0);
    sys.update(&mut db, &mut scene, 0.5);
    let smr = scene.get_component::<SkinnedMeshRenderer>(body).unwrap();
    assert!(
        near(smr.blend_shape_weights[0], 0.5, 1e-4) && near(smr.blend_shape_weights[1], 0.625, 1e-4),
        "weights at t=0.5: {:?}",
        smr.blend_shape_weights
    );
    let smr = scene.get_component_mut::<SkinnedMeshRenderer>(body).unwrap();
    smr.sub_mesh_mut(0).visible = false;
    smr.sub_mesh_mut(1).tint = zengine_math::Color::rgb(0.9, 0.3, 0.2);
    let slots = smr.sub_meshes.clone();
    let doc = zengine_scene::SceneSerializer::save(&mut scene);
    let mut loaded = Scene::new();
    assert!(zengine_scene::SceneSerializer::load(&mut loaded, &doc));
    let restored = loaded.get_component::<SkinnedMeshRenderer>(find_named(&loaded, "Body").unwrap()).unwrap();
    assert_eq!(restored.sub_meshes, slots);

    // Reimported clips also drive instances saved with the old primitive children.
    scene.remove_component(scene.find_component::<SkinnedMeshRenderer>(body).unwrap());
    for i in 0..2 {
        let part = scene.create(&format!("Strip_{i}"), Some(body));
        scene.add(part, SkinnedMeshRenderer { mesh: format!("{r}#m0.{i}"), ..Default::default() });
    }
    sample(&mut scene, container, &cubic, 0.0);
    for (_, skin) in scene.iter::<SkinnedMeshRenderer>() {
        assert_eq!(skin.blend_shape_weights, [0.2, 0.8]);
    }
}

/// Detail maps import from glTF material `extensions.KHR_materials_detail` (with `KHR_texture_transform` tiling
/// and `texCoord: 1`) as well as `extras` (`detailMask`, `detailAlbedoMap`, `detailNormalMap`, `detailNormalScale`,
/// `detailTiling`).
#[test]
fn gltf_detail_maps_import_from_extensions_and_extras() {
    register_builtin_components();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::create_dir_all(root.join("Assets")).unwrap();
    let mut db = AssetDatabase::new();
    db.set_project_root(root);
    install(&mut db);

    let mut j: Json = serde_json::from_str(&morph_gltf()).unwrap();
    let png_path = root.join("Assets/detail_px.png");
    assert!(zengine_assets::save_png(&png_path, 1, 1, &[128, 128, 255, 255]));
    let png = std::fs::read(&png_path).unwrap();
    j["images"] = json!([{"mimeType": "image/png", "uri": format!("data:image/png;base64,{}", base64(&png))}]);
    j["textures"] = json!([{"source": 0}]);
    // Material 0 uses KHR_materials_detail with UV1 and KHR_texture_transform scale.
    j["materials"][0]["extensions"] = json!({
        "KHR_materials_detail": {
            "detailMaskTexture": { "index": 0 },
            "detailAlbedoTexture": {
                "index": 0,
                "texCoord": 1,
                "extensions": { "KHR_texture_transform": { "scale": [4.0, 6.0] } }
            },
            "detailNormalTexture": { "index": 0, "texCoord": 1, "scale": 0.65 }
        }
    });
    // Material 1 uses extras convention.
    j["materials"].as_array_mut().unwrap().push(json!({
        "name": "ExtrasDetail",
        "extras": {
            "detailMask": { "index": 0 },
            "detailAlbedoMap": { "index": 0 },
            "detailNormalMap": { "index": 0 },
            "detailNormalScale": 0.35,
            "detailTiling": [3.0, 5.0],
            "detailUv": 1
        }
    }));
    files::write_text_file(root.join("Assets/detail.gltf"), &j.to_string()).unwrap();
    db.refresh();
    let r = db.find_by_path("Assets/detail.gltf").unwrap().guid.to_string();

    let m0 = db.load_material(&format!("{r}#mat0")).expect("mat0");
    assert_eq!(m0.detail_mask, format!("{r}#tex0"));
    assert_eq!(m0.detail_albedo_map, format!("{r}#tex0"));
    assert_eq!(m0.detail_normal_map, format!("{r}#tex0"));
    assert!(near(m0.detail_normal_scale, 0.65, 1e-5));
    assert!(near(m0.detail_tiling.x, 4.0, 1e-5) && near(m0.detail_tiling.y, 6.0, 1e-5));
    assert_ne!(m0.uv1_maps & zengine_assets::Material::UV1_DETAIL, 0);

    let m1 = db.load_material(&format!("{r}#mat1")).expect("mat1");
    assert_eq!(m1.detail_mask, format!("{r}#tex0"));
    assert_eq!(m1.detail_albedo_map, format!("{r}#tex0"));
    assert_eq!(m1.detail_normal_map, format!("{r}#tex0"));
    assert!(near(m1.detail_normal_scale, 0.35, 1e-5));
    assert!(near(m1.detail_tiling.x, 3.0, 1e-5) && near(m1.detail_tiling.y, 5.0, 1e-5));
    assert_ne!(m1.uv1_maps & zengine_assets::Material::UV1_DETAIL, 0);
}

#[test]
fn bare_model_mesh_and_material_load() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::create_dir_all(root.join("Assets")).unwrap();
    let mut db = AssetDatabase::new();
    db.set_project_root(root);
    install(&mut db);
    files::write_text_file(root.join("Assets/strip.gltf"), &build_gltf()).unwrap();
    db.refresh();
    let guid = db.find_by_path("Assets/strip.gltf").unwrap().guid.to_string();

    let bare_mesh = db.load_mesh(&guid).expect("bare model GUID should load combined mesh");
    let sub_mesh = db.load_mesh(&format!("{guid}#m0.0")).expect("sub-mesh");
    assert_eq!(bare_mesh.vertices.len(), sub_mesh.vertices.len());
    assert_eq!(bare_mesh.indices.len(), sub_mesh.indices.len());

    let path_mesh = db.load_mesh("Assets/strip.gltf").expect("bare model path should load combined mesh");
    assert_eq!(path_mesh.vertices.len(), sub_mesh.vertices.len());

    let bare_mat = db.load_material(&guid).expect("bare model GUID should load first embedded material");
    assert!(bare_mat.double_sided);
}
