//! FBX import: an ASCII FBX 7.4 file in centimeters (a triangle node with a material and a translation animation)
//! is imported through the asset database, instantiated and animated.

use zengine_anim::{install, instantiate_model, load_clip, load_model, sample};
use zengine_assets::{AssetDatabase, AssetType};
use zengine_core::{ObjectId, files};
use zengine_scene::Scene;
use zengine_scene::components::{MeshRenderer, register_builtin_components};

const TRIANGLE_FBX: &str = r#"; FBX 7.4.0 project file
FBXHeaderExtension:  {
	FBXHeaderVersion: 1003
	FBXVersion: 7400
}
GlobalSettings:  {
	Version: 1000
	Properties70:  {
		P: "UpAxis", "int", "Integer", "",1
		P: "UpAxisSign", "int", "Integer", "",1
		P: "FrontAxis", "int", "Integer", "",2
		P: "FrontAxisSign", "int", "Integer", "",1
		P: "CoordAxis", "int", "Integer", "",0
		P: "CoordAxisSign", "int", "Integer", "",1
		P: "UnitScaleFactor", "double", "Number", "",1
	}
}
Objects:  {
	Geometry: 1000, "Geometry::Tri", "Mesh" {
		Vertices: *9 {
			a: 0,0,0,100,0,0,0,100,0
		}
		PolygonVertexIndex: *3 {
			a: 0,1,-3
		}
		LayerElementUV: 0 {
			Version: 101
			Name: "UVMap"
			MappingInformationType: "ByPolygonVertex"
			ReferenceInformationType: "Direct"
			UV: *6 {
				a: 0,0,1,0,0,1
			}
		}
		LayerElementMaterial: 0 {
			Version: 101
			Name: ""
			MappingInformationType: "AllSame"
			ReferenceInformationType: "IndexToDirect"
			Materials: *1 {
				a: 0
			}
		}
		Layer: 0 {
			Version: 100
			LayerElement:  {
				Type: "LayerElementUV"
				TypedIndex: 0
			}
			LayerElement:  {
				Type: "LayerElementMaterial"
				TypedIndex: 0
			}
		}
	}
	Model: 2000, "Model::Tri", "Mesh" {
		Version: 232
		Properties70:  {
			P: "Lcl Translation", "Lcl Translation", "", "A",100,0,0
		}
	}
	Material: 3000, "Material::Blue", "" {
		Version: 102
		ShadingModel: "phong"
		Properties70:  {
			P: "DiffuseColor", "Color", "", "A",0,0,1
		}
	}
	AnimationStack: 4000, "AnimStack::Move", "" {
	}
	AnimationLayer: 5000, "AnimLayer::Base", "" {
	}
	AnimationCurveNode: 6000, "AnimCurveNode::T", "" {
		Properties70:  {
			P: "d|X", "Number", "", "A",100
			P: "d|Y", "Number", "", "A",0
			P: "d|Z", "Number", "", "A",0
		}
	}
	AnimationCurve: 7000, "AnimCurve::", "" {
		Default: 0
		KeyVer: 4009
		KeyTime: *2 {
			a: 0,46186158000
		}
		KeyValueFloat: *2 {
			a: 100,300
		}
		KeyAttrFlags: *1 {
			a: 24836
		}
		KeyAttrDataFloat: *4 {
			a: 0,0,255790911,0
		}
		KeyAttrRefCount: *1 {
			a: 2
		}
	}
}
Connections:  {
	C: "OO",2000,0
	C: "OO",1000,2000
	C: "OO",3000,2000
	C: "OO",5000,4000
	C: "OO",6000,5000
	C: "OP",6000,2000, "Lcl Translation"
	C: "OP",7000,6000, "d|X"
}
"#;

fn near(a: f32, b: f32) -> bool {
    (a - b).abs() < 1e-3
}

fn find_named(s: &Scene, name: &str) -> Option<ObjectId> {
    s.objects().iter().copied().find(|&g| s.get(g).unwrap().name == name)
}

#[test]
fn fbx_import() {
    zengine_fbx::register();
    register_builtin_components();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::create_dir_all(root.join("Assets")).unwrap();
    let mut db = AssetDatabase::new();
    db.set_project_root(root);
    install(&mut db);
    files::write_text_file(root.join("Assets/Shapes.fbx"), TRIANGLE_FBX).unwrap();
    db.refresh();
    let rec = db.find_by_path("Assets/Shapes.fbx").cloned().expect("record");
    assert_eq!(rec.asset_type, AssetType::Model);
    let r = rec.guid.to_string();

    let model = load_model(&mut db, &r).expect("model");
    assert_eq!(model.nodes.len(), 1);
    assert_eq!(model.roots, vec![0]);
    let node = &model.nodes[0];
    assert_eq!(node.name, "Tri");
    // Centimeters to meters, +X in the file to -X in the engine.
    assert!(near(node.translation.x, -1.0) && near(node.translation.y, 0.0), "{:?}", node.translation);
    assert_eq!(node.mesh, Some(0));

    let mesh = db.load_mesh(&format!("{r}#m0.0")).expect("mesh");
    assert_eq!((mesh.vertices.len(), mesh.indices.len()), (3, 3));
    assert!(mesh.vertices.iter().any(|v| near(v.position.x, -1.0) && near(v.position.y, 0.0)));
    assert!(mesh.vertices.iter().any(|v| near(v.position.y, 1.0)));
    // FBX UVs start at the bottom left; the engine's at the top left.
    assert!(mesh.vertices.iter().any(|v| near(v.uv.x, 0.0) && near(v.uv.y, 0.0) && near(v.position.y, 1.0)));
    let face = (mesh.vertices[1].position - mesh.vertices[0].position)
        .cross(mesh.vertices[2].position - mesh.vertices[0].position);
    assert!(face.z.abs() > 0.5 && mesh.vertices.iter().all(|v| v.normal.z.abs() > 0.99));

    let mat = db.load_material(&format!("{r}#mat0")).expect("material");
    assert_eq!(mat.name, "Blue");
    assert!(near(mat.color.r, 0.0) && near(mat.color.b, 1.0), "{:?}", mat.color);

    let clip = load_clip(&mut db, &format!("{r}#anim0")).expect("clip");
    assert_eq!(clip.name, "Move");
    assert!(near(clip.length, 1.0), "length {}", clip.length);
    let x = clip.bindings.iter().find(|b| b.property == "localPosition.x").expect("x curve");
    assert_eq!(x.path, "Tri");
    assert!(
        near(x.curve.evaluate(0.0), -1.0) && near(x.curve.evaluate(0.5), -2.0) && near(x.curve.evaluate(1.0), -3.0)
    );

    let mut scene = Scene::new();
    let container = instantiate_model(&mut db, &mut scene, &r, None).expect("instance");
    let tri = find_named(&scene, "Tri").expect("Tri");
    assert!(scene.find_component::<MeshRenderer>(tri).is_some());
    sample(&mut scene, container, &clip, 0.5);
    assert!(near(scene.local_to_world(tri).translation().x, -2.0));
}

/// A texture the FBX does not embed loads from a file found next to it, and is listed among the files the model
/// reads itself (player builds ship those as they are).
#[test]
fn fbx_external_texture() {
    zengine_fbx::register();
    let dir = tempfile::tempdir().unwrap();
    let texture = "\tTexture: 8000, \"Texture::Wall\", \"\" {\n\t\tType: \"TextureVideoClip\"\n\t\t\
                   FileName: \"D:/Elsewhere/Tex/Wall.png\"\n\t\tRelativeFilename: \"Tex/Wall.png\"\n\t}\n";
    let fbx = TRIANGLE_FBX
        .replace("\tAnimationStack: 4000", &format!("{texture}\tAnimationStack: 4000"))
        .replace("\tC: \"OO\",5000,4000", "\tC: \"OP\",8000,3000, \"DiffuseColor\"\n\tC: \"OO\",5000,4000");
    let file = dir.path().join("Shapes.fbx");
    files::write_text_file(&file, &fbx).unwrap();
    std::fs::create_dir_all(dir.path().join("Tex")).unwrap();
    let px: Vec<u8> = (0..8 * 4).flat_map(|i| [i as u8, 0, 0, 255]).collect();
    assert!(zengine_assets::save_png(&dir.path().join("Tex/Wall.png"), 8, 4, &px));

    let model = zengine_anim::load_fbx(&file, "G").expect("fbx");
    assert!(model.textures.iter().flatten().any(|t| (t.width, t.height) == (8, 4)), "the texture from its file");
    let images = zengine_anim::model_external_images(&file);
    assert_eq!(images.len(), 1, "{images:?}");
    assert!(images[0].ends_with("Tex/Wall.png") && images[0].is_file(), "{images:?}");
}

/// glTF images go by `uri` (URL-decoded, against the model's folder); data URIs and buffer views are the model's own.
#[test]
fn gltf_external_images() {
    zengine_fbx::register();
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("Hero.gltf");
    let doc = serde_json::json!({
        "asset": {"version": "2.0"},
        "images": [{"uri": "Tex/Face%20Paint.png"}, {"uri": "data:image/png;base64,AAAA"}, {"bufferView": 0}],
    });
    std::fs::write(&file, doc.to_string()).unwrap();
    assert_eq!(zengine_anim::model_external_images(&file), vec![dir.path().join("Tex/Face Paint.png")]);
    assert!(zengine_anim::model_external_images(&dir.path().join("missing.gltf")).is_empty());
}

#[test]
fn fbx_errors() {
    zengine_fbx::register();
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("bad.fbx");
    std::fs::write(&file, b"not an fbx file at all").unwrap();
    assert!(zengine_anim::load_fbx(&file, "guid").is_err());
    assert!(zengine_anim::load_fbx(&dir.path().join("missing.fbx"), "guid").is_err());
}
