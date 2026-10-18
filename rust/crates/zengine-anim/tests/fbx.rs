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

#[test]
fn fbx_errors() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("bad.fbx");
    std::fs::write(&file, b"not an fbx file at all").unwrap();
    assert!(zengine_anim::load_fbx(&file, "guid").is_err());
    assert!(zengine_anim::load_fbx(&dir.path().join("missing.fbx"), "guid").is_err());
}
