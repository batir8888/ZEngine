//! Asset database: TestImportCache from tests/smoke_core.cpp, the asset-database part of
//! tests/smoke_packages.cpp, references, duplication, packages, custom importers, materials,
//! primitives and picking.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Arc, Mutex};

use zengine_assets::*;
use zengine_core::{Json, files};
use zengine_math::{Color, Mat4, Quat, Ray, Vec3};
use zengine_scene::Scene;
use zengine_scene::components::{MeshRenderer, VertexDeformer, register_builtin_components};

fn project() -> (tempfile::TempDir, AssetDatabase) {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("Assets")).unwrap();
    let mut db = AssetDatabase::new();
    db.set_project_root(dir.path());
    (dir, db)
}

fn write(root: &Path, rel: &str, text: &str) {
    files::write_text_file(root.join(rel), text).unwrap();
}

#[test]
fn import_cache_textures_and_meshes() {
    let (dir, mut db) = project();
    let root = dir.path();
    let mut px = vec![0u8; 64 * 64 * 4];
    for i in 0..64 * 64 {
        px[i * 4..i * 4 + 4].copy_from_slice(&[(i % 64 * 4) as u8, (i / 64 * 4) as u8, 90, 255]);
    }
    assert!(save_png(&root.join("Assets/Grad.png"), 64, 64, &px));
    write(root, "Assets/Tri.obj", "v 0 0 0\nv 1 0 0\nv 0 1 0\nvt 0 0\nvt 1 0\nvt 0 1\nf 1/1 2/2 3/3\n");
    db.refresh();
    let (tex, obj) = (db.ref_from_path("Assets/Grad.png"), db.ref_from_path("Assets/Tri.obj"));
    let t0 = db.load_texture(&tex).unwrap();
    assert!(t0.format == TextureFormat::Rgba8 && t0.rgba.len() == 64 * 64 * 4);
    assert_eq!(&t0.rgba[4..8], &[4, 0, 90, 255]);
    let mut s = db.texture_import_settings("Assets/Grad.png");
    s.compression = 1;
    assert!(db.set_texture_import_settings("Assets/Grad.png", &s));
    let t1 = db.load_texture(&tex).unwrap();
    assert!(
        t1.format == TextureFormat::Bc1 && t1.rgba.is_empty() && t1.mips.len() == 7 && t1.mips[0].len() == 16 * 16 * 8
    );
    assert!(db.imported_dir(&tex).join("texture.ptex").exists());
    db.invalidate_caches();
    let t2 = db.load_texture(&tex).unwrap(); // from the cache
    assert!(!Arc::ptr_eq(&t1, &t2) && t2.format == TextureFormat::Bc1 && t2.mips == t1.mips);
    assert_eq!(db.import_textures(std::slice::from_ref(&tex), true), 0, "already loaded: nothing to do");
    assert!(Arc::ptr_eq(&db.load_texture(&tex).unwrap(), &t2));
    let m1 = db.load_mesh(&obj).unwrap();
    assert!(m1.vertices.len() == 3 && db.imported_dir(&obj).join("mesh.pmesh").exists());
    db.invalidate_caches();
    let m2 = db.load_mesh(&obj).unwrap();
    assert!(m2.vertices.len() == 3 && m2.indices == m1.indices && m2.vertices[1].position == m1.vertices[1].position);
    // RH -> LH: X mirrored and the winding reversed.
    assert_eq!(m1.vertices[1].position, Vec3::new(-1.0, 0.0, 0.0));
    assert_eq!(m1.indices, [0, 2, 1]);

    // Alpha picks BC3; max size halves; settings survive a JSON round trip.
    let mut alpha = px.clone();
    alpha[3] = 10;
    assert!(save_png(&root.join("Assets/Alpha.png"), 64, 64, &alpha));
    db.refresh();
    let a = db.ref_from_path("Assets/Alpha.png");
    let s = TextureImportSettings { compression: 1, max_size: 32, mipmaps: false, ..Default::default() };
    assert_eq!(TextureImportSettings::from_json(&s.to_json()), s);
    assert!(db.set_texture_import_settings("Assets/Alpha.png", &s));
    let ta = db.load_texture(&a).unwrap();
    assert!(ta.format == TextureFormat::Bc3 && ta.width == 32 && ta.source_width == 64 && ta.mips.len() == 1);
    assert_eq!(ta.mips[0].len(), 8 * 8 * 16);
    // Prefetch decodes on the workers.
    db.invalidate_caches();
    let _ = std::fs::remove_dir_all(db.imported_dir(&a));
    assert_eq!(db.import_textures(&[a.clone(), tex.clone(), a.clone()], true), 1);
}

#[test]
fn player_builds_load_textures_and_obj_meshes_from_the_cache_alone() {
    let (dir, mut db) = project();
    let root = dir.path();
    let px: Vec<u8> = (0..32 * 32).flat_map(|i| [(i % 32 * 8) as u8, 40, 200, 255]).collect();
    std::fs::create_dir_all(root.join("Assets/Tex")).unwrap();
    assert!(save_png(&root.join("Assets/Tex/Wall.png"), 32, 32, &px));
    write(root, "Assets/Tri.obj", "v 0 0 0\nv 1 0 0\nv 0 1 0\nf 1 2 3\n");
    write(root, "Assets/Bad.png", "not an image");
    db.refresh();
    let (tex, obj, bad) = (
        db.ref_from_path("Assets/Tex/Wall.png"),
        db.ref_from_path("Assets/Tri.obj"),
        db.ref_from_path("Assets/Bad.png"),
    );
    let mut s = db.texture_import_settings("Assets/Tex/Wall.png");
    s.compression = 1;
    assert!(db.set_texture_import_settings("Assets/Tex/Wall.png", &s));
    let record = |db: &AssetDatabase, p: &str| db.find_by_path(p).unwrap().clone();

    // No cache yet: the sources have to go into a build.
    assert!(db.current_import_cache(&record(&db, "Assets/Tex/Wall.png")).is_none());
    assert!(db.current_import_cache(&record(&db, "Assets/Tri.obj")).is_none());
    let t = db.load_texture(&tex).unwrap();
    let m = db.load_mesh(&obj).unwrap();
    assert!(db.load_texture(&bad).is_none());
    assert_eq!(
        db.current_import_cache(&record(&db, "Assets/Tex/Wall.png")),
        Some(db.imported_dir(&tex).join("texture.ptex"))
    );
    assert_eq!(db.current_import_cache(&record(&db, "Assets/Tri.obj")), Some(db.imported_dir(&obj).join("mesh.pmesh")));
    assert!(db.current_import_cache(&record(&db, "Assets/Bad.png")).is_none(), "no cache: the source goes");
    // Other import settings or another source make the cache stale.
    let max_size = s.max_size;
    s.max_size = 16;
    assert!(db.set_texture_import_settings("Assets/Tex/Wall.png", &s));
    assert!(db.current_import_cache(&record(&db, "Assets/Tex/Wall.png")).is_none());
    s.max_size = max_size;
    assert!(db.set_texture_import_settings("Assets/Tex/Wall.png", &s));
    assert!(db.current_import_cache(&record(&db, "Assets/Tex/Wall.png")).is_some());

    // A player build: the sources left out (their .meta files stay), CacheOnlyAssets.json lists them.
    std::fs::remove_file(root.join("Assets/Tex/Wall.png")).unwrap();
    std::fs::remove_file(root.join("Assets/Tri.obj")).unwrap();
    let index = serde_json::json!({"assets": [
        {"guid": tex, "path": "Assets/Tex/Wall.png"},
        {"guid": obj, "path": "Assets/Tri.obj"},
    ]});
    write(root, CACHE_ONLY_ASSETS, &index.to_string());
    let mut player = AssetDatabase::new();
    player.set_project_root(root);
    player.refresh();
    assert_eq!(player.ref_from_path("Assets/Tex/Wall.png"), tex);
    assert_eq!(player.find_by_path("Assets/Tri.obj").unwrap().asset_type, AssetType::Mesh);
    let pt = player.load_texture(&tex).expect("texture from its cache alone");
    assert!(pt.format == TextureFormat::Bc1 && pt.mips == t.mips && pt.width == 32);
    let pm = player.load_mesh(&obj).expect("mesh from its cache alone");
    assert!(pm.indices == m.indices && pm.vertices[1].position == m.vertices[1].position);
    assert!(!player.refresh(), "the listed assets are no change");
    assert_eq!(player.all().iter().filter(|r| r.path == "Assets/Tri.obj").count(), 1);
}

#[test]
fn sprite_border() {
    let (dir, mut db) = project();
    assert!(save_png(&dir.path().join("Assets/Panel.png"), 32, 32, &[255; 32 * 32 * 4]));
    db.refresh();
    let r = db.ref_from_path("Assets/Panel.png");
    assert_eq!(db.load_texture(&r).unwrap().sprite_border, [0; 4]);
    // No border: the settings JSON (and so the import cache key) is what it was before borders existed.
    assert!(TextureImportSettings::default().to_json().get("spriteBorder").is_none());

    let mut s = db.texture_import_settings("Assets/Panel.png");
    s.texture_type = TextureImportSettings::SPRITE;
    s.sprite_border = [4, 6, 8, 10];
    assert!(db.set_texture_import_settings("Assets/Panel.png", &s));
    assert_eq!(db.texture_import_settings("Assets/Panel.png").sprite_border, [4, 6, 8, 10]);
    assert_eq!(db.load_texture(&r).unwrap().sprite_border, [4, 6, 8, 10]);
    db.invalidate_caches();
    assert_eq!(db.load_texture(&r).unwrap().sprite_border, [4, 6, 8, 10], "from the import cache");
    let j = s.to_json();
    assert_eq!(j["spriteBorder"], serde_json::json!([4, 6, 8, 10]));
    assert_eq!(TextureImportSettings::from_json(&j), s);
}

#[test]
fn guids_are_stable_and_moves_are_reported() {
    let (dir, mut db) = project();
    let root = dir.path();
    write(root, "Assets/Mats/Red.mat", &serde_json::to_string(&Material::default().to_json()).unwrap());
    let seen: Arc<Mutex<Vec<String>>> = Arc::default();
    let s2 = seen.clone();
    db.set_import_hooks(ImportHooks {
        import: None,
        changed: Some(Box::new(move |imp, del, mov, from| {
            s2.lock().unwrap().push(format!("{imp:?} {del:?} {mov:?} {from:?}"));
            Vec::new()
        })),
    });
    assert!(db.refresh());
    let r = db.find_by_path("Assets/Mats/Red.mat").unwrap().clone();
    assert!(r.asset_type == AssetType::Material && !r.guid.is_null());
    assert!(db.find_by_path("Assets/Mats").unwrap().is_folder);
    assert!(root.join("Assets/Mats/Red.mat.meta").exists() && root.join("Assets.meta").exists());
    assert!(!db.refresh(), "nothing changed");
    // A move keeps the GUID (the .meta moves along) and is reported to the postprocessors.
    std::fs::rename(root.join("Assets/Mats/Red.mat"), root.join("Assets/Red.mat")).unwrap();
    std::fs::rename(root.join("Assets/Mats/Red.mat.meta"), root.join("Assets/Red.mat.meta")).unwrap();
    assert!(db.refresh());
    assert_eq!(db.find_by_path("Assets/Red.mat").unwrap().guid, r.guid);
    assert_eq!(db.path_from_ref(&r.guid.to_string()), "Assets/Red.mat");
    assert_eq!(seen.lock().unwrap().last().unwrap(), r#"[] [] ["Assets/Red.mat"] ["Assets/Mats/Red.mat"]"#);
    assert!(db.path_from_ref("builtin:Cube").is_empty());
}

#[test]
fn references_duplicates_and_packages() {
    let (dir, mut db) = project();
    let root = dir.path();
    let mut px = vec![255u8; 4 * 4 * 4];
    px[0] = 1;
    save_png(&root.join("Assets/Tex.png"), 4, 4, &px);
    db.refresh();
    let tex = db.ref_from_path("Assets/Tex.png");
    let m = Material { albedo_map: tex.clone(), ..Default::default() };
    write(root, "Assets/A.mat", &serde_json::to_string_pretty(&m.to_json()).unwrap());
    db.refresh();
    let mat = db.ref_from_path("Assets/A.mat");
    write(root, "Assets/S.scene", &format!("{{\"material\": \"{mat}\", \"sub\": \"{tex}#tex0\"}}"));
    db.refresh();
    assert_eq!(db.dependencies("Assets/S.scene", false), ["Assets/A.mat", "Assets/Tex.png"]);
    assert_eq!(db.dependencies("Assets/A.mat", true), ["Assets/Tex.png"]);
    assert_eq!(db.find_references("Assets/Tex.png"), ["Assets/A.mat", "Assets/S.scene"]);

    let dup = db.duplicate_asset("Assets/A.mat").unwrap();
    assert_eq!(dup, "Assets/A 1.mat");
    let d = db.find_by_path(&dup).unwrap();
    assert_ne!(d.guid.to_string(), mat);

    // Packages: export, then import into another project (GUIDs kept, path conflicts renamed).
    let pkg = root.join("out.zenginepackage");
    db.export_package(&["Assets/A.mat".into(), "Assets/Tex.png".into(), "Assets".into()], &pkg).unwrap();
    assert!(db.export_package(&["Assets".into()], &pkg).is_err());
    let (dir2, mut db2) = project();
    write(dir2.path(), "Assets/Tex.png", "a different asset at the same path");
    db2.refresh();
    let items = db2.read_package(&pkg).unwrap();
    assert_eq!(
        items.iter().map(|i| (i.path.as_str(), i.status)).collect::<Vec<_>>(),
        [("Assets/A.mat", 0), ("Assets/Tex.png", 2)]
    );
    assert_eq!(db2.import_package(&items), 2);
    assert_eq!(db2.ref_from_path("Assets/A.mat"), mat);
    assert_eq!(db2.ref_from_path("Assets/Tex 1.png"), tex);
    assert_eq!(db2.load_texture(&tex).unwrap().rgba[0], 1);
    // Importing again replaces the assets where they are now.
    let again = db2.read_package(&pkg).unwrap();
    assert!(again.iter().all(|i| i.status == 1) && again[1].target == "Assets/Tex 1.png");
}

#[test]
fn copies_into_folders_with_fresh_guids() {
    let (dir, mut db) = project();
    let root = dir.path();
    let mat = serde_json::to_string(&Material::default().to_json()).unwrap();
    write(root, "Assets/Mats/Red.mat", &mat);
    write(root, "Assets/Mats/Sub/Blue.mat", &mat);
    db.refresh();
    let red = db.find_by_path("Assets/Mats/Red.mat").unwrap().guid.to_string();

    // A file copies into another folder under its own name, with a fresh GUID and .meta.
    let copy = db.copy_asset_to_folder("Assets/Mats/Red.mat", "Assets").unwrap();
    assert_eq!(copy, "Assets/Red.mat");
    assert_ne!(db.find_by_path(&copy).unwrap().guid.to_string(), red);
    assert!(root.join("Assets/Red.mat.meta").exists());
    // A taken name gets " 1".
    assert_eq!(db.copy_asset_to_folder("Assets/Mats/Red.mat", "Assets").unwrap(), "Assets/Red 1.mat");

    // A folder copies with everything inside; every GUID is fresh, .meta files included.
    let src_guids: Vec<String> =
        db.all().iter().filter(|r| r.path.starts_with("Assets/Mats/")).map(|r| r.guid.to_string()).collect();
    let folder = db.copy_asset_to_folder("Assets/Mats", "Assets").unwrap();
    assert_eq!(folder, "Assets/Mats 1");
    assert!(root.join("Assets/Mats 1/Sub/Blue.mat").exists() && root.join("Assets/Mats 1.meta").exists());
    let dst_guids: Vec<String> =
        db.all().iter().filter(|r| r.path.starts_with("Assets/Mats 1/")).map(|r| r.guid.to_string()).collect();
    assert_eq!(dst_guids.len(), src_guids.len());
    assert!(dst_guids.iter().all(|g| !src_guids.contains(g)));
    let meta = serde_json::from_str::<Json>(&files::read_text_file(root.join("Assets/Mats 1.meta")).unwrap()).unwrap();
    assert_eq!(meta["folderAsset"], serde_json::json!(true));

    // A folder does not copy into itself.
    assert!(db.copy_asset_to_folder("Assets/Mats", "Assets/Mats").is_none());
    assert!(db.copy_asset_to_folder("Assets/Mats", "Assets/Mats/Sub").is_none());
}

#[test]
fn package_mounts_and_samples() {
    let (dir, mut db) = project();
    let root = dir.path();
    write(root, "Packages/com.x.thing/package.json", r#"{"name": "com.x.thing", "version": "1.0.0"}"#);
    write(root, "Packages/com.x.thing/Runtime/Thing.cs", "class Thing {}");
    write(root, "Packages/com.x.thing/Samples~/Demo/Demo.cs", "class Demo {}");
    db.set_project_root(root);
    db.refresh();
    assert!(db.find_by_path("Packages/com.x.thing/Runtime/Thing.cs").is_some());
    assert!(db.find_by_path("Packages/com.x.thing").is_some() && db.find_by_path("Packages").is_some());
    assert!(db.all().iter().all(|r| !r.path.contains("Samples~")));
    assert!(db.absolute_path("Packages/com.x.thing/package.json").exists());
    assert_eq!(db.package_of("Packages/com.x.thing/Runtime/Thing.cs"), "com.x.thing");
    assert_eq!(db.package_of("Assets/x.cs"), "");
    db.set_package_mounts(Vec::new());
    db.refresh();
    assert!(db.find_by_path("Packages/com.x.thing").is_none());
}

#[test]
fn custom_importers_write_artifacts() {
    let (dir, mut db) = project();
    let root = dir.path().to_path_buf();
    write(&root, "Assets/level.lvl", "3");
    let runs = Arc::new(Mutex::new(0));
    let r2 = runs.clone();
    db.set_import_hooks(ImportHooks {
        import: Some(Box::new(move |_path, _guid, out, _err| {
            *r2.lock().unwrap() += 1;
            let mesh = serde_json::json!({"name": "Tri", "positions": [0,0,0, 1,0,0, 0,1,0], "indices": [0,1,2]});
            std::fs::write(out.join("tri.json"), mesh.to_string()).unwrap();
            let manifest =
                serde_json::json!({"main": "tri", "objects": [{"id": "tri", "kind": "mesh", "file": "tri.json"}]});
            std::fs::write(out.join("manifest.json"), manifest.to_string()).unwrap();
            true
        })),
        changed: None,
    });
    db.set_custom_importers(BTreeMap::from([(".lvl".to_owned(), 2)]));
    assert_eq!(*runs.lock().unwrap(), 1);
    let rec = db.find_by_path("Assets/level.lvl").unwrap().clone();
    assert_eq!(rec.asset_type, AssetType::Custom);
    let guid = rec.guid.to_string();
    let m = db.import_manifest(&guid).unwrap();
    assert_eq!(m["version"], Json::from(2));
    let mesh = db.load_mesh(&format!("{guid}#tri")).unwrap();
    assert_eq!((mesh.vertices.len(), mesh.indices.len()), (3, 3));
    assert!(mesh.vertices[0].normal.length() > 0.9, "normals are computed when missing");
    // Up to date: no reimport on refresh; a changed file reimports.
    db.refresh();
    assert_eq!(*runs.lock().unwrap(), 1);
    std::thread::sleep(std::time::Duration::from_millis(30));
    write(&root, "Assets/level.lvl", "4");
    db.refresh();
    assert_eq!(*runs.lock().unwrap(), 2);
}

#[test]
fn materials_and_builtins() {
    let (_dir, mut db) = project();
    let def = db.load_material("builtin:Default").unwrap();
    assert_eq!(def.color, Color::rgba(0.8, 0.8, 0.8, 1.0));
    assert_eq!(db.load_material("builtin:Checker").unwrap().albedo_map, "builtin:Checker");
    let soft = db.load_texture("builtin:Soft").unwrap();
    assert!(soft.rgba[3] == 0 && soft.rgba[(32 * 64 + 32) * 4 + 3] > 240);
    // Legacy materials derive roughness from the Blinn-Phong exponent.
    let legacy = Material::from_json(&serde_json::json!({"shininess": 30.0, "blendMode": "Cutout"}), "Old");
    assert!((legacy.roughness - (2.0f32 / 32.0).sqrt().sqrt()).abs() < 1e-6 && legacy.blend_mode == 1);
    let m = Material { keywords: vec!["_EMISSION".into()], metallic: 0.5, ..Default::default() };
    assert_eq!(Material::from_json(&m.to_json(), ""), m);
    assert!(m.to_json().get("properties").is_none());
    assert!(m.to_json().get("detailAlbedoMap").is_none(), "no detail keys without detail maps");
    // Detail maps on the second UV set.
    let detail = Material {
        detail_mask: "11112222333344445555666677778888".into(),
        detail_albedo_map: "0123456789abcdef0123456789abcdef".into(),
        detail_normal_map: "fedcba9876543210fedcba9876543210".into(),
        detail_normal_scale: 0.5,
        detail_tiling: zengine_math::Vec2::new(4.0, 8.0),
        uv1_maps: Material::UV1_DETAIL | Material::UV1_NORMAL,
        ..Default::default()
    };
    assert_eq!(Material::from_json(&detail.to_json(), ""), detail);
    assert_eq!(detail.to_json()["uv1Maps"], serde_json::json!(["normalMap", "detailMaps"]));

    let path = db.create_material_asset("Assets", "Shiny");
    let r = db.ref_from_path(&path);
    let mut shiny = (*db.load_material(&r).unwrap()).clone();
    shiny.color = Color::rgba(1.0, 0.0, 0.0, 1.0);
    let generation = db.cache_generation();
    assert!(db.save_material(&r, &shiny));
    assert!(db.cache_generation() > generation);
    assert_eq!(db.load_material(&r).unwrap().color, shiny.color);

    // The same material with another shader: its settings as the shader's properties, made again when it changes.
    let toon = "0123456789abcdef0123456789abcdef";
    let variant = format!("{r}?shader={toon}");
    let v = db.load_material(&variant).unwrap();
    assert_eq!((v.shader.as_str(), v.color), (toon, shiny.color));
    assert_eq!(v.shader_properties["_Color"], serde_json::json!([1.0, 0.0, 0.0, 1.0]));
    assert_eq!(v.shader_properties["_Cutoff"], serde_json::json!(0.0));
    assert!(v.shader_properties.get("_MainTex").is_none(), "only the maps the material has");
    shiny.color = Color::rgba(0.0, 1.0, 0.0, 1.0);
    assert!(db.save_material(&r, &shiny));
    assert_eq!(db.load_material(&variant).unwrap().color, shiny.color);
    // Own properties stay on top of those of the settings.
    let own = Material { shader_properties: serde_json::json!({"_Metallic": 0.25}), ..shiny };
    assert_eq!(own.with_shader(toon).shader_properties["_Metallic"], serde_json::json!(0.25));
}

#[test]
fn primitives_are_closed_and_outward() {
    for name in BUILTIN_MESHES {
        let m = create_builtin_mesh(name).unwrap();
        assert!(m.bounds.is_valid() && m.indices.len().is_multiple_of(3), "{name}");
        // Every triangle faces away from the centre (front face clockwise from outside, left-handed).
        for t in m.indices.as_chunks::<3>().0 {
            let (a, b, c) = (
                m.vertices[t[0] as usize].position,
                m.vertices[t[1] as usize].position,
                m.vertices[t[2] as usize].position,
            );
            let n = (b - a).cross(c - a);
            let centre = (a + b + c) / 3.0;
            if n.length() > 1e-9 && name != "Plane" && name != "Quad" {
                assert!(n.dot(centre) >= -1e-6, "{name}");
            }
        }
    }
    assert_eq!(create_builtin_mesh("Cube").unwrap().vertices.len(), 24);
    assert!(create_builtin_mesh("Teapot").is_none());
}

#[test]
fn raycast_hits_the_closest_mesh() {
    register_builtin_components();
    let (_dir, mut db) = project();
    let mut scene = Scene::new();
    let near = scene.create("Near", None);
    let mr = scene.add_component(near, "MeshRenderer").unwrap();
    scene.get_as_mut::<MeshRenderer>(mr).unwrap().mesh = "builtin:Cube".into();
    scene.transform_mut(near).local_position = Vec3::new(0.0, 0.0, 5.0);
    let far = scene.create("Far", None);
    scene.add_component(far, "MeshRenderer");
    {
        let mut t = scene.transform_mut(far);
        t.local_position = Vec3::new(0.0, 0.0, 10.0);
        t.local_scale = Vec3::new(4.0, 4.0, 4.0);
        t.local_rotation = Quat::euler(Vec3::new(0.0, 45.0, 0.0));
    }
    let ray = Ray { origin: Vec3::ZERO, dir: Vec3::FORWARD };
    let hit = raycast(&mut db, &mut scene, &ray, 0.0, None).unwrap();
    assert_eq!(hit.object, near);
    assert!((hit.distance - 4.5).abs() < 1e-4 && (hit.normal - Vec3::new(0.0, 0.0, -1.0)).length() < 1e-4);
    // Ignored and too-far objects.
    let ignore: zengine_core::FastSet<_> = [near].into_iter().collect();
    let h2 = raycast(&mut db, &mut scene, &ray, 0.0, Some(&ignore)).unwrap();
    assert_eq!(h2.object, far);
    assert!(raycast(&mut db, &mut scene, &ray, 4.0, None).is_none());
    // Bounds and screen rays.
    let b = hierarchy_bounds(&mut db, &mut scene, near).unwrap();
    assert!((b.center() - Vec3::new(0.0, 0.0, 5.0)).length() < 1e-5);
    let view = Mat4::look_at_lh(Vec3::ZERO, Vec3::FORWARD, Vec3::UP);
    let proj = Mat4::perspective_fov_lh(1.0, 1.0, 0.1, 100.0);
    let r = screen_ray(&view, &proj, 0.0, 0.0);
    assert!((r.dir - Vec3::FORWARD).length() < 1e-4);
}

#[test]
fn texture_import_settings_web_max_size_and_unix_file_time() {
    use zengine_assets::TextureImportSettings;
    use zengine_assets::import::{file_time, settings_hash};

    let def = TextureImportSettings::default();
    assert_eq!(def.web_max_size, 0);
    assert_eq!(def.effective_web_max_size(), def.max_size);
    assert!(def.to_json().get("webMaxSize").is_none());

    let mut custom = def;
    custom.max_size = 2048;
    custom.web_max_size = 512;
    let json = custom.to_json();
    assert_eq!(json.get("webMaxSize").and_then(|v| v.as_i64()), Some(512));
    let parsed = TextureImportSettings::from_json(&json);
    assert_eq!(parsed.web_max_size, 512);
    assert_eq!(parsed.effective_web_max_size(), 512);
    assert_ne!(settings_hash(&custom), settings_hash(&def));

    let clamped = TextureImportSettings::from_json(&serde_json::json!({ "webMaxSize": 10 }));
    assert_eq!(clamped.web_max_size, 32);

    let f = tempfile::NamedTempFile::new().unwrap();
    let ns = file_time(&f.as_file().metadata().unwrap());
    // Must be UNIX epoch nanoseconds (> year 2020 = ~1.58e18 ns, < year 2100 = ~4.1e18 ns).
    assert!(ns > 1_577_836_800_000_000_000 && ns < 4_102_444_800_000_000_000, "unexpected file_time={ns}");
}

#[test]
fn vertex_deformer_recalculates_normals_when_omitted() {
    let vtx = |x: f32, z: f32| Vertex { position: Vec3::new(x, 0.0, z), normal: Vec3::UP, ..Default::default() };
    let mesh = Mesh {
        name: "two_quads".into(),
        vertices: vec![
            vtx(0.0, 0.0),
            vtx(1.0, 0.0),
            vtx(0.0, 1.0),
            vtx(1.0, 1.0),
            vtx(5.0, 0.0),
            vtx(6.0, 0.0),
            vtx(5.0, 1.0),
            vtx(6.0, 1.0),
        ],
        indices: vec![0, 2, 1, 1, 2, 3, 4, 6, 5, 5, 6, 7],
        ..Default::default()
    };

    // Position-only deformer tilts quad 0 by 90 degrees around X (face normal becomes -Z).
    let mut d = VertexDeformer::new("two_quads", 8, 1, &[2, 3], &[0, 0], &[1.0, 1.0]).unwrap();
    d.set(0, &[0.0, 1.0, -1.0], &[]);
    let mut out = Vec::new();
    mesh.deformed_vertices(&[], [&d], &mut out);
    for (i, v) in out.iter().enumerate().take(4) {
        assert!((v.normal - Vec3::new(0.0, 0.0, -1.0)).length() < 1e-4, "quad 0 v{i} normal: {:?}", v.normal);
    }
    for (i, v) in out.iter().enumerate().skip(4) {
        assert!((v.normal - Vec3::UP).length() < 1e-5, "untouched quad 1 v{i} normal: {:?}", v.normal);
    }

    // Deformer supplying explicit normal offsets keeps those instead of auto-recalculating.
    let mut explicit = VertexDeformer::new("two_quads", 8, 1, &[2, 3], &[0, 0], &[1.0, 1.0]).unwrap();
    explicit.set(0, &[0.0, 1.0, -1.0], &[1.0, -1.0, 0.0]);
    mesh.deformed_vertices(&[], [&explicit], &mut out);
    assert!((out[2].normal - Vec3::RIGHT).length() < 1e-4, "explicit normal overwritten: {:?}", out[2].normal);
    assert!((out[0].normal - Vec3::UP).length() < 1e-5, "unmoved corner normal: {:?}", out[0].normal);
}

#[test]
fn sync_render_mirror_copies_assets_and_respects_invalidation() {
    let (dir, mut db) = project();
    let root = dir.path();
    let mut px = vec![0u8; 4 * 4 * 4];
    px[0] = 42;
    save_png(&root.join("Assets/Mirror.png"), 4, 4, &px);
    db.refresh();
    let tex_ref = db.ref_from_path("Assets/Mirror.png");
    let loaded = db.load_texture(&tex_ref).expect("loaded");

    db.register_transient_material(
        "rt:mat",
        Some(Arc::new(Material { name: "Transient".into(), shader: "Unlit".into(), ..Default::default() })),
    );

    let mut mirror = AssetDatabase::new();
    db.sync_render_mirror(&mut mirror);
    assert_eq!(mirror.path_from_ref(&tex_ref), "Assets/Mirror.png");
    let mirrored_tex = mirror.load_texture(&tex_ref).expect("mirrored tex");
    assert!(Arc::ptr_eq(&loaded, &mirrored_tex));
    assert_eq!(mirror.load_material("rt:mat").unwrap().shader, "Unlit");
    assert_eq!(mirror.resolve_epoch(), db.resolve_epoch());

    // Bumping transient version + replacing material propagates on next sync.
    db.register_transient_material(
        "rt:mat",
        Some(Arc::new(Material { name: "Updated".into(), shader: "Standard".into(), ..Default::default() })),
    );
    db.sync_render_mirror(&mut mirror);
    assert_eq!(mirror.load_material("rt:mat").unwrap().shader, "Standard");
    assert_eq!(mirror.resolve_epoch(), db.resolve_epoch());
}

#[test]
fn runtime_mesh_replacements_keep_bindings_and_update_the_mirror() {
    let mut db = AssetDatabase::new();
    let mut mirror = AssetDatabase::new();
    db.register_transient_mesh("rolling", Some(Arc::new(Mesh::default())));
    db.register_transient_mesh("still", Some(Arc::new(Mesh::default())));
    db.sync_render_mirror(&mut mirror);
    let binding = db.binding_epoch();
    let epoch = db.resolve_epoch();
    let old = mirror.load_mesh("rolling").unwrap();
    let still = mirror.load_mesh("still").unwrap();
    let next = Arc::new(Mesh::default());
    db.register_transient_mesh("rolling", Some(next.clone()));
    assert_eq!(db.binding_epoch(), binding);
    assert_ne!(db.resolve_epoch(), epoch);
    assert!(Arc::ptr_eq(&mirror.load_mesh("rolling").unwrap(), &old));
    db.sync_render_mirror(&mut mirror);
    assert!(Arc::ptr_eq(&mirror.load_mesh("rolling").unwrap(), &next));
    assert!(Arc::ptr_eq(&mirror.load_mesh("still").unwrap(), &still));
    assert_eq!(db.resolve_epoch(), mirror.resolve_epoch());
    db.register_transient_mesh("rolling", None);
    assert_ne!(db.binding_epoch(), binding);
    db.sync_render_mirror(&mut mirror);
    assert!(mirror.transient_mesh_revision("rolling").is_none());
}

#[test]
fn procedural_storage_waits_for_the_last_reader_and_keeps_gpu_ids_distinct() {
    let mut db = AssetDatabase::new();
    let mut mirror = AssetDatabase::new();
    let name = "mesh:runtime";
    let mut mesh = Mesh { vertices: vec![Vertex::default(); 64], indices: vec![3; 96], ..Mesh::default() };
    mesh.uv1.resize(64, Default::default());
    let addr = mesh.vertices.as_ptr();
    db.register_transient_mesh(name, Some(Arc::new(mesh)));
    db.sync_render_mirror(&mut mirror);
    let reader = mirror.load_mesh(name).unwrap();
    let weak = Arc::downgrade(&reader);
    db.register_transient_mesh(name, Some(Arc::new(Mesh::default())));
    assert_eq!(db.runtime_mesh_storage(64, 96).vertices.capacity(), 0);
    db.sync_render_mirror(&mut mirror);
    assert_eq!(db.runtime_mesh_storage(64, 96).vertices.capacity(), 0);
    assert_eq!(reader.vertices.len(), 64);
    drop(reader);
    let spare = db.runtime_mesh_storage(64, 96);
    assert_eq!(spare.vertices.as_ptr(), addr);
    assert!(spare.vertices.is_empty() && spare.indices.is_empty() && spare.uv1.is_empty());
    assert!(weak.upgrade().is_none());
    db.register_transient_mesh(name, Some(Arc::new(spare)));
    db.register_transient_mesh(name, Some(Arc::new(Mesh::default())));
    db.clear_transient_meshes();
    assert_eq!(db.runtime_mesh_storage(64, 96).vertices.capacity(), 0);
}

#[test]
fn transient_texture_replacements_invalidate_sprite_aliases_on_both_threads() {
    let mut db = AssetDatabase::new();
    let mut mirror = AssetDatabase::new();
    for i in [1, 2] {
        let texture = Arc::new(Texture { width: i, ..Default::default() });
        let before = db.binding_epoch();
        db.register_transient_texture("sheet", Some(texture.clone()));
        assert_ne!(db.binding_epoch(), before);
        db.sync_render_mirror(&mut mirror);
        for db in [&mut db, &mut mirror] {
            assert!(Arc::ptr_eq(&db.load_texture("sheet#left").unwrap(), &texture));
        }
    }
    db.clear_transient_textures();
    db.sync_render_mirror(&mut mirror);
    assert!(db.cached_texture("sheet#left").is_none());
    assert!(mirror.cached_texture("sheet#left").is_none());
}

#[test]
fn targeted_refresh_lru_eviction_async_loads_and_sub_ref_cache() {
    let (dir, mut db) = project();
    let root = dir.path();
    let px_a = vec![100u8; 32 * 32 * 4];
    let px_b = vec![200u8; 32 * 32 * 4];
    assert!(save_png(&root.join("Assets/A.png"), 32, 32, &px_a));
    assert!(save_png(&root.join("Assets/B.png"), 32, 32, &px_b));
    write(root, "Assets/Tri.obj", "v 0 0 0\nv 1 0 0\nv 0 1 0\nf 1 2 3\n");
    db.refresh();

    let ref_a = db.ref_from_path("Assets/A.png");
    let ref_b = db.ref_from_path("Assets/B.png");
    let ref_obj = db.ref_from_path("Assets/Tri.obj");

    // Adding an unrelated file keeps A.png's Arc warm (targeted refresh invalidation).
    let tex_a1 = db.load_texture(&ref_a).unwrap();
    write(root, "Assets/Unrelated.txt", "hello");
    assert!(db.refresh());
    let tex_a2 = db.load_texture(&ref_a).unwrap();
    assert!(Arc::ptr_eq(&tex_a1, &tex_a2), "targeted refresh should keep unrelated cached textures");

    // Sprite-sheet sub-ref `guid#sub` shares the base Arc and invalidates when sprite meta changes.
    let sub_ref = format!("{ref_a}#tile0");
    let sub1 = db.load_texture(&sub_ref).unwrap();
    assert!(Arc::ptr_eq(&tex_a1, &sub1));
    let mut sm = db.sprite_meta("Assets/A.png");
    sm.pixels_per_unit = 64.0;
    assert!(db.set_sprite_meta("Assets/A.png", &sm));
    assert!((db.sprite_meta("Assets/A.png").pixels_per_unit - 64.0).abs() < 1e-5);
    let sub2 = db.load_texture(&sub_ref).unwrap();
    assert!(!Arc::ptr_eq(&sub1, &sub2));
    assert!((sub2.sprite_pixels_per_unit - 64.0).abs() < 1e-5);

    // LRU eviction enforces texture RAM budget while keeping most-recently-used texture.
    drop((tex_a1, tex_a2, sub1, sub2));
    db.set_texture_cache_budget(5000); // 32x32 RGBA8 = 4096 bytes -> fits only 1 texture
    let _ = db.load_texture(&ref_a).unwrap();
    let _ = db.load_texture(&ref_b).unwrap();
    assert!(db.texture_cache_bytes() <= 5000, "bytes={}", db.texture_cache_bytes());
    db.set_texture_cache_budget(DEFAULT_TEXTURE_CACHE_BUDGET);

    // Background async loading decodes textures and OBJ meshes on worker threads.
    db.invalidate_caches();
    db.set_async_loading(true);
    let _ = db.load_texture(&ref_b);
    let _ = db.load_mesh(&ref_obj);
    db.wait_background_loads();
    assert!(!db.has_pending_background_loads());
    assert_eq!(db.load_texture(&ref_b).unwrap().rgba[0], 200);
    assert_eq!(db.load_mesh(&ref_obj).unwrap().vertices.len(), 3);
    db.set_async_loading(false);
}

#[test]
fn next_mip_lut_and_bleed_bfs_match_reference() {
    // Verify sRGB next_mip LUT stays within 1 LSB of exact powf(1/2.2).
    let mut src = Vec::with_capacity(256 * 2 * 4);
    for i in 0..256u32 {
        let a = i as u8;
        let b = (255 - i) as u8;
        src.extend_from_slice(&[a, a, 0, 255, b, 0, a, 255]);
    }
    let (mip, nw, nh) = import::next_mip(&src, 512, 1, true);
    assert_eq!((nw, nh), (256, 1));
    for x in 0..256 {
        for c in 0..3 {
            let p0 = src[(x * 2) * 4 + c] as f32 / 255.0;
            let p1 = src[(x * 2 + 1) * 4 + c] as f32 / 255.0;
            let lin = (p0.powf(2.2) + p1.powf(2.2)) * 0.5;
            let exact = ((lin.powf(1.0 / 2.2) * 255.0).round() as i32).clamp(0, 255);
            let got = mip[x * 4 + c] as i32;
            assert!((got - exact).abs() <= 1, "x={x} c={c} got={got} exact={exact}");
        }
    }

    // Verify 8-wave BFS alpha bleed reaches distance 8 and stops before distance 9.
    let mut strip = vec![0u8; 12 * 4];
    strip[0..4].copy_from_slice(&[200, 100, 50, 255]);
    import::bleed_transparent_rgb(&mut strip, 12, 1);
    for x in 1..=8 {
        assert_eq!(&strip[x * 4..x * 4 + 4], &[200, 100, 50, 0], "wave {x}");
    }
    assert_eq!(&strip[9 * 4..9 * 4 + 4], &[0, 0, 0, 0], "beyond 8 waves");
}

#[test]
fn raycast_bvh_mesh_and_terrain_dda() {
    register_builtin_components();
    let (_dir, mut db) = project();
    let mut scene = Scene::new();

    // Sphere has >= 64 triangles so it uses the lazily-cached MeshBvh.
    let sphere = scene.create("Sphere", None);
    let mr = scene.add_component(sphere, "MeshRenderer").unwrap();
    scene.get_as_mut::<MeshRenderer>(mr).unwrap().mesh = "builtin:Sphere".into();
    scene.transform_mut(sphere).local_position = Vec3::new(0.0, 2.0, 6.0);
    let hit = raycast(&mut db, &mut scene, &Ray { origin: Vec3::new(0.0, 2.0, 0.0), dir: Vec3::FORWARD }, 0.0, None)
        .expect("BVH sphere hit");
    assert_eq!(hit.object, sphere);
    assert!((hit.distance - 5.5).abs() < 0.05, "dist={}", hit.distance);

    // Sculpted terrain picked via direct 2D DDA without building a full triangle BVH.
    let terr_go = scene.create("Terrain", None);
    let tid = scene.add_component(terr_go, "Terrain").unwrap();
    {
        let t = scene.get_as_mut::<zengine_scene::components::Terrain>(tid).unwrap();
        t.resolution = 65;
        t.size = Vec3::new(64.0, 20.0, 64.0);
        t.ensure_data();
        t.brush(32.0, 32.0, 12.0, 8.0, 0, 0.0);
    }
    let expected_h = scene.get_as_mut::<zengine_scene::components::Terrain>(tid).unwrap().height_at_local(32.0, 32.0);
    assert!(expected_h > 5.0);
    let down = Ray { origin: Vec3::new(32.0, 30.0, 32.0), dir: Vec3::new(0.0, -1.0, 0.0) };
    let thit = raycast(&mut db, &mut scene, &down, 0.0, None).expect("terrain vertical hit");
    assert_eq!(thit.object, terr_go);
    assert!((thit.point.y - expected_h).abs() < 0.05, "point.y={} expected={expected_h}", thit.point.y);
    assert!(thit.normal.y > 0.8);

    // Oblique ray across the sculpted peak.
    let oblique_dir = (Vec3::new(32.0, expected_h, 32.0) - Vec3::new(2.0, 15.0, 4.0)).normalize();
    let oblique = Ray { origin: Vec3::new(2.0, 15.0, 4.0), dir: oblique_dir };
    let ohit = raycast(&mut db, &mut scene, &oblique, 0.0, None).expect("terrain oblique hit");
    assert_eq!(ohit.object, terr_go);
    let sampled = scene
        .get_as_mut::<zengine_scene::components::Terrain>(tid)
        .unwrap()
        .height_at_local(ohit.point.x, ohit.point.z);
    assert!((ohit.point.y - sampled).abs() < 0.25, "ohit={:?} sampled={sampled}", ohit.point);
}
