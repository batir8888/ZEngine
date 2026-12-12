use serde_json::{Map, json};
use zengine_core::{Json, ObjectId};
use zengine_math::{Color, Vec2, Vec3};

use super::*;
use crate::{Component, ComponentRegistry, JsonReader, JsonWriter, Scene};

const ALL: &[&str] = &[
    "NavMeshSurface",
    "NavMeshModifier",
    "NavMeshModifierVolume",
    "OffMeshLink",
    "NavMeshObstacle",
    "NavMeshAgent",
    "Rigidbody2D",
    "BoxCollider2D",
    "CircleCollider2D",
    "CapsuleCollider2D",
    "PolygonCollider2D",
    "EdgeCollider2D",
    "CompositeCollider2D",
    "HingeJoint2D",
    "DistanceJoint2D",
    "SpringJoint2D",
    "SliderJoint2D",
    "WheelJoint2D",
    "FixedJoint2D",
    "AreaEffector2D",
    "PointEffector2D",
    "SurfaceEffector2D",
    "PlatformEffector2D",
    "BuoyancyEffector2D",
    "Grid",
    "Tilemap",
    "TilemapRenderer",
    "TilemapCollider2D",
    "UIDocument",
    "Camera",
    "Light",
    "PostProcess",
    "Volume",
    "LODGroup",
    "MeshRenderer",
    "SkinnedMeshRenderer",
    "Rigidbody",
    "BoxCollider",
    "SphereCollider",
    "CapsuleCollider",
    "Terrain",
    "SpriteRenderer",
    "SortingGroup",
    "WindZone",
    "PlayableDirector",
    "ParticleSystem",
    "MeshCollider",
    "CharacterController",
    "FixedJoint",
    "HingeJoint",
    "SpringJoint",
    "AudioSource",
    "AudioListener",
    "AudioReverbZone",
    "Animator",
    "Canvas",
    "RectTransform",
    "UIImage",
    "UIText",
    "UIButton",
    "UIToggle",
    "UISlider",
    "CanvasGroup",
    "VerticalLayoutGroup",
    "HorizontalLayoutGroup",
    "ContentSizeFitter",
    "LayoutElement",
    "RectMask2D",
    "Mask",
    "ScrollRect",
    "UIOutline",
    "UIShadow",
    "Script",
    "Light2D",
    "ShadowCaster2D",
    "VisualEffect",
    "Cloth",
    "ClothSphereCollider",
    "ClothCapsuleCollider",
    "ClothPlaneCollider",
];

fn write(c: &mut dyn Component) -> Json {
    let mut m = Map::new();
    c.describe(&mut JsonWriter::new(&mut m));
    Json::Object(m)
}

fn read(c: &mut dyn Component, j: &Json) {
    c.describe(&mut JsonReader::new(j));
}

#[test]
fn every_type_registered_and_round_trips() {
    register_builtin_components();
    for &name in ALL {
        let mut a = ComponentRegistry::create(name).unwrap_or_else(|| panic!("{name} not registered"));
        assert_eq!(a.type_name(), name);
        let first = write(a.as_mut());
        let mut b = ComponentRegistry::create(name).expect("registered");
        read(b.as_mut(), &first);
        let second = write(b.as_mut());
        assert_eq!(first, second, "{name}");
        assert_eq!(first.to_string(), second.to_string(), "{name}");
    }
    let addable = ComponentRegistry::addable_names();
    assert!(!addable.iter().any(|n| n == "SkinnedMeshRenderer" || n == "Script"));
    let pos = |n: &str| addable.iter().position(|x| x == n).expect("addable");
    assert!(pos("Camera") < pos("Light") && pos("BoxCollider") < pos("Terrain") && pos("Terrain") < pos("AudioSource"));
    // C++ registers the navigation components first, then the 2D physics components, then Camera.
    assert!(pos("NavMeshSurface") < pos("NavMeshAgent") && pos("NavMeshAgent") < pos("Rigidbody2D"));
    assert!(pos("Rigidbody2D") < pos("BuoyancyEffector2D") && pos("BuoyancyEffector2D") < pos("Camera"));
}

#[test]
fn non_default_values_round_trip() {
    register_builtin_components();
    let src = json!({
        "type": "Spot", "color": [0.5, 0.25, 1.0, 1.0], "intensity": 3.0,
        "isTrigger": true, "center": [1.0, 2.0, 3.0], "size": [2.0, 3.0, 4.0],
        "connectedBody": {"$ref": 42}, "anchor": [0.0, 1.0, 0.0],
        "mode": "Spherical", "shape": "Box", "blend": "Additive", "rolloffMode": "Custom",
        "wrapMode": "Loop", "updateMode": "Manual", "bindings": {"t1": {"$ref": 7}},
        "isGlobal": false, "overrideBloom": true, "overrideLens": true, "bloom": false,
        "tonemap": "Reinhard", "sortingLayer": "Front", "freezePosY": true,
    });
    for &name in ALL {
        let mut a = ComponentRegistry::create(name).expect("registered");
        read(a.as_mut(), &src);
        let first = write(a.as_mut());
        let mut b = ComponentRegistry::create(name).expect("registered");
        read(b.as_mut(), &first);
        assert_eq!(first.to_string(), write(b.as_mut()).to_string(), "{name}");
    }
    let mut v = Volume::default();
    read(&mut v, &src);
    assert_eq!(v.overrides, PostSettings::BLOOM | PostSettings::LENS);
    assert!(!v.is_global && !v.profile.bloom && v.profile.tonemap == 2);
    let mut h = HingeJoint::default();
    read(&mut h, &src);
    assert_eq!(h.base.connected_body, 42);
}

#[test]
fn json_matches_cpp_layout() {
    let j = write(&mut Rigidbody::default());
    assert_eq!(
        j.to_string(),
        r#"{"mass":1.0,"drag":0.05000000074505806,"angularDrag":0.05000000074505806,"useGravity":true,"isKinematic":false,"freezeRotation":false,"continuous":false,"freezePosX":false,"freezePosY":false,"freezePosZ":false,"freezeRotX":false,"freezeRotY":false,"freezeRotZ":false}"#
    );
    let j = write(&mut SphereCollider::default());
    assert_eq!(
        j.to_string(),
        r#"{"isTrigger":false,"center":[0.0,0.0,0.0],"friction":0.5,"bounciness":0.0,"radius":0.5}"#
    );
    let j = write(&mut FixedJoint::default());
    assert_eq!(j.to_string(), r#"{"connectedBody":{"$ref":0},"anchor":[0.0,0.0,0.0],"enableCollision":false}"#);
    let j = write(&mut LodGroup::default());
    assert_eq!(
        j.to_string(),
        r#"{"lods":[{"height":0.6000000238418579,"renderers":[]},{"height":0.30000001192092896,"renderers":[]},{"height":0.10000000149011612,"renderers":[]}],"crossFade":true,"fadeWidth":0.15000000596046448,"size":0.0}"#
    );
    let j = write(&mut AudioSource::default());
    assert_eq!(j["customRolloff"].to_string(), "[[0.0,1.0],[1.0,0.0]]");
    assert_eq!(j["rolloffMode"], "Logarithmic");
    // Volume: override flags precede their groups.
    let j = write(&mut Volume::default());
    let keys: Vec<&str> = j.as_object().expect("object").keys().map(String::as_str).collect();
    assert_eq!(
        &keys[..8],
        &["isGlobal", "priority", "weight", "blendDistance", "size", "overrideExposure", "exposure", "autoExposure"]
    );
    // 5 volume fields, 10 override flags (screen-space reflections and global illumination added to the C++ 8),
    // 42 effect parameters.
    assert_eq!(keys.len(), 5 + 10 + 42);
    // PostProcess has no override flags.
    assert_eq!(write(&mut PostProcess::default()).as_object().expect("object").len(), 42);
}

#[test]
fn cloth_keeps_its_object_lists_and_remaps_them() {
    let mut c = Cloth {
        root_bones: vec![3, 4],
        colliders: vec![5],
        fixed_bones: vec![6],
        renderer: 7,
        additional_renderers: vec![8, 9],
        ..Cloth::default()
    };
    let j = write(&mut c);
    assert_eq!(j["rootBones"].to_string(), r#"[{"$ref":3},{"$ref":4}]"#);
    let mut back = Cloth::default();
    read(&mut back, &j);
    assert_eq!(back, c);
    back.remap_object_refs(&|id| id + 100);
    assert_eq!(
        (back.root_bones, back.colliders, back.fixed_bones, back.renderer, back.additional_renderers),
        (vec![103, 104], vec![105], vec![106], 107, vec![108, 109])
    );
    // Plain ids read as references too (scripts and the command line); anything else names no object.
    read(&mut c, &json!({"rootBones": [9, {"$ref": 8}, "x"]}));
    assert_eq!(c.root_bones, [9, 8, 0]);
    // Settings of other cloth types are stored, only not drawn in the Inspector.
    let mut spring = Cloth { cloth_type: CLOTH_SPRING, pin_height: 0.5, ..Cloth::default() };
    assert_eq!(write(&mut spring)["pinHeight"], json!(0.5));
}

#[test]
fn cloth_presets_set_motion_and_keep_the_setup() {
    let mut c = Cloth { root_bones: vec![1], cloth_type: CLOTH_SPRING, gravity: 3.0, ..Cloth::default() };
    for &name in CLOTH_PRESET_NAMES {
        assert!(c.apply_preset(name), "{name}");
    }
    assert!(!c.apply_preset("Nothing"));
    assert_eq!((c.root_bones.as_slice(), c.cloth_type, c.gravity), (&[1u32][..], CLOTH_SPRING, 1.0));
    c.add_velocity(Vec3::new(1.0, 0.0, 0.0), false);
    c.add_velocity(Vec3::new(1.0, 0.0, 0.0), false);
    assert_eq!(c.commands.add_velocity, Vec3::new(2.0, 0.0, 0.0));
    c.add_velocity(Vec3::new(0.0, 1.0, 0.0), true);
    assert_eq!((c.commands.add_velocity, c.commands.set_velocity), (Vec3::ZERO, Some(Vec3::new(0.0, 1.0, 0.0))));
}

#[test]
fn defaults_match_cpp() {
    let c = Camera::default();
    assert_eq!((c.field_of_view, c.near_clip, c.far_clip, c.ortho_size), (60.0, 0.1, 1000.0, 5.0));
    assert_eq!(c.background, Color::rgba(0.19, 0.30, 0.47, 1.0));
    assert_eq!(c.culling_mask, -1);
    let l = Light::default();
    assert_eq!(l.light_type, LightType::Directional as i32);
    assert_eq!(l.color, Color::rgba(1.0, 0.96, 0.9, 1.0));
    let m = MeshRenderer::default();
    assert_eq!((m.mesh.as_str(), m.material.as_str()), ("builtin:Cube", "builtin:Default"));
    let t = Terrain::default();
    assert_eq!((t.resolution, t.size, t.material.as_str()), (129, Vec3::new(100.0, 30.0, 100.0), "builtin:Green"));
    let ps = ParticleSystem::default();
    assert_eq!(ps.rng_state, 0x9E37_79B9);
    assert_eq!(ps.end_color, Color::rgba(1.0, 1.0, 1.0, 0.0));
    let a = AudioSource::default();
    assert_eq!((a.priority, a.max_distance), (128, 50.0));
    let s = PostSettings::default();
    assert!(!s.enabled && s.bloom && s.tonemap == 1 && s.ssao_radius == 0.6);
}

#[test]
fn particles_emit_simulate_and_expire() {
    let pose = EmitterTransform {
        position: Vec3::new(1.0, 2.0, 3.0),
        rotation: zengine_math::Quat::IDENTITY,
        lossy_scale: Vec3::ONE,
        local_to_world: zengine_math::Mat4::IDENTITY,
    };
    let mut ps = ParticleSystem { burst: 5, rate: 10.0, ..Default::default() };
    ps.play(Some(&pose));
    assert!(ps.playing);
    assert_eq!(ps.particles.len(), 5);
    for p in &ps.particles {
        assert!(p.lifetime >= 1.0 && p.lifetime <= 2.0);
        assert!(p.size >= 0.1 && p.size <= 0.2);
        assert!((p.position - pose.position).length() <= 0.1 + 1e-5);
        assert!(p.velocity.z > 0.0); // the cone opens along +Z
    }
    // Deterministic: the same seed gives the same particles.
    let mut other = ParticleSystem { burst: 5, rate: 10.0, ..Default::default() };
    other.play(Some(&pose));
    assert_eq!(ps.particles, other.particles);

    ps.simulate(0.25, Vec3::new(0.0, -9.81, 0.0), None, Some(&pose));
    assert_eq!(ps.particles.len(), 7); // 10/s * 0.25 s = 2.5 -> 2 emitted
    assert!((ps.emit_accumulator - 0.5).abs() < 1e-6);
    ps.stop(false);
    for _ in 0..30 {
        ps.simulate(0.1, Vec3::ZERO, None, Some(&pose));
    }
    assert!(ps.particles.is_empty(), "every particle expires within its lifetime");

    // No object: nothing is emitted; max_particles caps the count.
    let mut lone = ParticleSystem { burst: 3, ..Default::default() };
    lone.play(None);
    assert!(lone.particles.is_empty());
    let mut capped = ParticleSystem { burst: 50, max_particles: 8, shape: 1, ..Default::default() };
    capped.play(Some(&pose));
    assert_eq!(capped.particles.len(), 8);

    // Gravity scales with the multiplier.
    let mut g = ParticleSystem { burst: 1, gravity: 1.0, rate: 0.0, shape: 2, ..Default::default() };
    g.play(Some(&pose));
    let v0 = g.particles[0].velocity;
    g.simulate(0.1, Vec3::new(0.0, -10.0, 0.0), None, Some(&pose));
    assert!((g.particles[0].velocity.y - (v0.y - 1.0)).abs() < 1e-5);
}

#[test]
fn wind_zones() {
    let mut scene = Scene::new();
    let go = scene.create("Wind", None);
    scene.add(go, WindZone { pulse_magnitude: 0.0, turbulence: 0.0, main: 2.0, ..Default::default() });
    let off = scene.create("Off", None);
    scene.add(off, WindZone::default());
    scene.set_active(off, false);
    let zones = WindZone::collect(&scene);
    assert_eq!(zones.len(), 1);
    let w = WindZone::wind_at(&zones, Vec3::new(5.0, 0.0, 0.0), 0.0);
    assert!((w - Vec3::new(0.0, 0.0, 2.0)).length() < 1e-5);
}

#[test]
fn terrain_brush_and_sampling() {
    let mut t = Terrain { resolution: 5, size: Vec3::new(4.0, 10.0, 4.0), ..Default::default() };
    assert_eq!(t.height_at_local(2.0, 2.0), 0.0);
    assert_eq!(t.data.len(), 25);
    let rev = t.revision;
    t.brush(2.0, 2.0, 1.5, 5.0, 0, 0.0);
    assert_eq!(t.revision, rev + 1);
    assert!(t.mesh_dirty);
    assert_eq!(t.data[2 * 5 + 2], 32768); // 5 / 10 * 65535 = 32767.5, rounded half away from zero
    assert!((t.height_at_local(2.0, 2.0) - 5.0).abs() < 1e-3);
    let ring = t.data[2 * 5 + 3];
    assert!(ring > 0 && ring < 32768, "falloff towards the edge");
    assert_eq!(t.data[0], 0, "outside the radius");
    assert!((t.height_at_local(2.5, 2.0) - (5.0 + ring as f32 / 65535.0 * 10.0) / 2.0).abs() < 1e-3);
    // Raising beyond the top clamps to size.y.
    t.brush(2.0, 2.0, 1.5, 100.0, 0, 0.0);
    assert_eq!(t.data[12], 65535);
    // Flatten fully at the center.
    t.brush(2.0, 2.0, 1.5, 1.0, 2, 2.0);
    assert!((t.height_at_local(2.0, 2.0) - 2.0).abs() < 1e-3);
    // Smoothing at full strength replaces the center by its 3x3 average.
    let avg = [6, 7, 8, 11, 12, 13, 16, 17, 18].iter().map(|&i| t.data[i] as f32 / 65535.0 * 10.0).sum::<f32>() / 9.0;
    t.brush(2.0, 2.0, 1.5, 1.0, 1, 0.0);
    assert!((t.height_at_local(2.0, 2.0) - avg).abs() < 1e-3);

    // Serialized heights round-trip and decode into the same samples.
    let j = write(&mut t);
    assert!(!j["heights"].as_str().expect("heights").is_empty());
    let mut u = Terrain::default();
    read(&mut u, &j);
    assert_eq!(u.resolution, 5);
    u.ensure_data();
    assert_eq!(u.data, t.data);

    let geo = t.build_geometry();
    assert_eq!(geo.positions.len(), 25);
    assert_eq!(geo.indices.len(), 4 * 4 * 6);
    assert!(!t.mesh_dirty);
    assert!(geo.normals.iter().all(|n| n.y > 0.0));

    // Resolution is clamped on read.
    let mut r = Terrain::default();
    read(&mut r, &json!({"resolution": 1000}));
    assert_eq!(r.resolution, 513);
}

#[test]
fn collider_family_view_in_object_order() {
    register_builtin_components();
    let mut scene = Scene::new();
    let a = scene.create("A", None);
    let b = scene.create("B", None);
    let c = scene.create("C", None);
    let cb = scene.add_component(c, "MeshCollider").expect("added");
    let ab = scene.add_component(a, "SphereCollider").expect("added");
    scene.add_component(b, "Rigidbody");
    let bb = scene.add_component(b, "BoxCollider").expect("added");
    let ac = scene.add_component(a, "CapsuleCollider").expect("added");
    let joint = scene.add_component(b, "HingeJoint").expect("added");
    let colliders: Vec<ObjectId> = scene.view_family(COLLIDER_FAMILY).to_vec();
    assert_eq!(colliders, vec![ab, ac, bb, cb]);
    assert_eq!(scene.view_family(JOINT_FAMILY).to_vec(), vec![joint]);
}

#[test]
fn primitive_colliders() {
    register_builtin_components();
    let mut scene = Scene::new();
    let plane = scene.create("Plane", None);
    add_primitive_collider(&mut scene, plane, "Plane");
    assert_eq!(scene.get_component::<BoxCollider>(plane).expect("box").size, Vec3::new(10.0, 0.02, 10.0));
    let cyl = scene.create("Cylinder", None);
    add_primitive_collider(&mut scene, cyl, "Cylinder");
    assert!(scene.get_component::<CapsuleCollider>(cyl).is_some());
    let other = scene.create("Other", None);
    add_primitive_collider(&mut scene, other, "Teapot");
    assert!(scene.get(other).expect("alive").components().is_empty());
}

#[test]
fn remap_object_refs() {
    let map = |id: ObjectId| id + 100;
    let mut j = SpringJoint::default();
    j.base.connected_body = 5;
    j.remap_object_refs(&map);
    assert_eq!(j.base.connected_body, 105);
    let mut d = PlayableDirector { bindings: json!({"a": {"$ref": 3}, "b": "x"}), ..Default::default() };
    d.remap_object_refs(&map);
    assert_eq!(d.bindings, json!({"a": {"$ref": 103}, "b": "x"}));
    let mut s = SkinnedMeshRenderer { bones: json!([{"$ref": 1}, null]), ..Default::default() };
    s.remap_object_refs(&map);
    assert_eq!(s.bones, json!([{"$ref": 101}, null]));

    let mut scene = Scene::new();
    let bone = scene.create("Bone", None);
    let s = SkinnedMeshRenderer { bones: json!([{"$ref": bone}, {"$ref": 9999}, 3]), ..Default::default() };
    assert_eq!(s.bone_objects(&scene), vec![Some(bone), None, None]);

    let mut btn = UIButton {
        select_on_up: 1,
        select_on_down: 2,
        select_on_left: 3,
        select_on_right: 4,
        on_click: json!([
            {"target": {"$ref": 7}, "method": "OnPlay"},
            {"target": 9, "method": "OnQuit"},
            {"target": null, "method": "Ignored"},
        ]),
        ..Default::default()
    };
    btn.remap_object_refs(&map);
    assert_eq!((btn.select_on_up, btn.select_on_down, btn.select_on_left, btn.select_on_right), (101, 102, 103, 104));
    assert_eq!(
        btn.on_click,
        json!([
            {"target": {"$ref": 107}, "method": "OnPlay"},
            {"target": 109, "method": "OnQuit"},
            {"target": null, "method": "Ignored"},
        ])
    );

    let mut canvas = Canvas { world_camera: 11, ..Default::default() };
    canvas.remap_object_refs(&map);
    assert_eq!(canvas.world_camera, 111);

    let mut sr = ScrollRect { content: 12, viewport: 13, ..Default::default() };
    sr.remap_object_refs(&map);
    assert_eq!((sr.content, sr.viewport), (112, 113));
}

#[test]
fn ui_button_on_click_target_remaps_on_scene_load_and_clone() {
    register_builtin_components();
    let mut src = Scene::new();
    let controller = src.create("HubController", None);
    let btn_go = src.create("StartButton", None);
    let btn_id = src.add(
        btn_go,
        UIButton {
            select_on_down: controller,
            on_click: json!([{"target": {"$ref": controller}, "method": "LoadHub"}]),
            ..Default::default()
        },
    );
    assert!(btn_id.is_some());
    let doc = crate::SceneSerializer::save(&mut src);

    // Load additively into a scene whose ObjectId counter has already advanced (simulating Main Menu -> Hub with
    // persistent objects, or SceneManager.LoadScene with offset IDs).
    let mut dst = Scene::new();
    for i in 0..10 {
        dst.create(&format!("Old{i}"), None);
    }
    assert!(crate::SceneSerializer::load_additive(&mut dst, &doc, 1).is_some());
    let new_ctrl = dst.find_by_name("HubController").expect("controller");
    let new_btn_go = dst.find_by_name("StartButton").expect("button");
    assert_ne!(new_ctrl, controller, "loaded scene should allocate fresh offset ids");
    let new_btn = dst.find_component::<UIButton>(new_btn_go).and_then(|c| dst.get_as::<UIButton>(c)).unwrap();
    assert_eq!(new_btn.select_on_down, new_ctrl);
    assert_eq!(new_btn.on_click[0]["target"]["$ref"].as_u64(), Some(new_ctrl as u64));

    // Cloning a parent subtree should also remap internal UIButton targets.
    let root = dst.create("MenuRoot", None);
    dst.set_parent(new_ctrl, Some(root), false, None);
    dst.set_parent(new_btn_go, Some(root), false, None);
    let cloned_root = crate::SceneSerializer::clone_subtree(&mut dst, root, None, false).unwrap();
    let children = dst.transform(cloned_root).children().to_vec();
    let cloned_ctrl = children.iter().copied().find(|&id| dst.get(id).unwrap().name == "HubController").unwrap();
    let cloned_btn_go = children.iter().copied().find(|&id| dst.get(id).unwrap().name == "StartButton").unwrap();
    assert_ne!(cloned_ctrl, new_ctrl);
    let cloned_btn = dst.find_component::<UIButton>(cloned_btn_go).and_then(|c| dst.get_as::<UIButton>(c)).unwrap();
    assert_eq!(cloned_btn.select_on_down, cloned_ctrl);
    assert_eq!(cloned_btn.on_click[0]["target"]["$ref"].as_u64(), Some(cloned_ctrl as u64));
}

#[test]
fn post_settings_resolve() {
    let mut scene = Scene::new();
    let cam = scene.create("Camera", None);
    assert!(!resolve_post_settings(&scene, Some(cam), Vec3::ZERO).enabled);
    let mut pp = PostProcess::default();
    pp.settings.exposure = 2.0;
    scene.add(cam, pp);
    let vol = scene.create("Volume", None);
    let mut v = Volume { overrides: PostSettings::EXPOSURE, weight: 0.5, ..Default::default() };
    v.profile.exposure = 4.0;
    scene.add(vol, v);
    let s = resolve_post_settings(&scene, Some(cam), Vec3::ZERO);
    assert!(s.enabled);
    assert_eq!(s.exposure, 3.0);
    assert_eq!(s.tonemap, 1); // weight 0.5 does not dominate
}

#[test]
fn out_of_the_box_effects_of_a_camera() {
    let mut scene = Scene::new();
    let cam = scene.create("Camera", None);
    let s = resolve_camera_post(&scene, Some(cam), Vec3::ZERO, true);
    assert!(s.enabled && s.auto_exposure && s.ssrtgi && s.bloom);
    assert!(!resolve_camera_post(&scene, Some(cam), Vec3::ZERO, false).enabled);
    // A camera with its own component keeps exactly that, a disabled one has no effects at all.
    let id = scene.add(cam, PostProcess::default()).unwrap();
    let s = resolve_camera_post(&scene, Some(cam), Vec3::ZERO, true);
    assert!(s.enabled && !s.auto_exposure && !s.ssrtgi);
    scene.component_mut(id).unwrap().enabled = false;
    assert!(!resolve_camera_post(&scene, Some(cam), Vec3::ZERO, true).enabled);
}

#[test]
fn global_illumination_presets_and_volume_override() {
    let mut s = PostSettings::default();
    assert!(!s.ssrtgi);
    assert_eq!(s.ssrtgi_quality(), (2, 2, 12));
    s.ssrtgi_preset = 4;
    assert_eq!(s.ssrtgi_quality(), (1, 8, 32));
    // Custom takes the three settings, within limits.
    s.ssrtgi_preset = 5;
    (s.ssrtgi_resolution, s.ssrtgi_rays, s.ssrtgi_steps) = (0, 1000, 0);
    assert_eq!(s.ssrtgi_quality(), (4, 64, 1));

    let mut scene = Scene::new();
    let vol = scene.create("Volume", None);
    let mut v = Volume { overrides: PostSettings::SSRTGI, ..Default::default() };
    v.profile.ssrtgi = true;
    v.profile.ssrtgi_preset = 3;
    v.profile.ssrtgi_radius = 20.0;
    scene.add(vol, v);
    let s = resolve_post_settings(&scene, None, Vec3::ZERO);
    assert!(s.ssrtgi);
    assert_eq!(s.ssrtgi_preset, 3);
    assert_eq!(s.ssrtgi_radius, 20.0);
}

#[test]
fn physics2d_json_matches_cpp_layout() {
    let j = write(&mut Rigidbody2D::default());
    assert_eq!(
        j.to_string(),
        r#"{"bodyType":"Dynamic","mass":1.0,"linearDrag":0.0,"angularDrag":0.05000000074505806,"gravityScale":1.0,"freezeRotation":false,"constraints":0,"interpolation":"None","continuous":false,"simulated":true}"#
    );
    let j = write(&mut BoxCollider2D::default());
    assert_eq!(
        j.to_string(),
        r#"{"offset":[0.0,0.0,0.0],"isTrigger":false,"usedByEffector":false,"usedByComposite":false,"friction":0.4000000059604645,"bounciness":0.0,"includeLayers":0,"excludeLayers":0,"size":[1.0,1.0,0.0],"edgeRadius":0.0}"#
    );
    let j = write(&mut PolygonCollider2D::default());
    assert_eq!(j["points"].to_string(), "[[-0.5,-0.5],[0.5,-0.5],[0.5,0.5],[-0.5,0.5]]");
    let j = write(&mut EdgeCollider2D::default());
    let keys: Vec<&str> = j.as_object().expect("object").keys().map(String::as_str).collect();
    assert_eq!(&keys[6..], &["includeLayers", "excludeLayers", "points", "edgeRadius"]);
    assert_eq!(j["points"].to_string(), "[[-1.0,0.0],[1.0,0.0]]");
    let j = write(&mut HingeJoint2D::default());
    let keys: Vec<&str> = j.as_object().expect("object").keys().map(String::as_str).collect();
    assert_eq!(
        keys,
        [
            "connectedBody",
            "anchor",
            "connectedAnchor",
            "autoConfigureConnectedAnchor",
            "enableCollision",
            "useMotor",
            "motorSpeed",
            "maxMotorTorque",
            "useLimits",
            "lowerAngle",
            "upperAngle"
        ]
    );
    assert_eq!(write(&mut PointEffector2D::default())["forceMode"], "Inverse Linear");
    assert_eq!(write(&mut CompositeCollider2D).as_object().expect("object").len(), 0);

    // Reading: choices by name, malformed point lists become empty arrays, 2D vectors drop z.
    let mut c = CapsuleCollider2D::default();
    read(&mut c, &json!({"direction": "Horizontal", "size": [2.0, 3.0, 9.0], "offset": [1.0, 2.0, 0.0]}));
    assert_eq!((c.direction, c.size, c.base.offset), (1, Vec2::new(2.0, 3.0), Vec2::new(1.0, 2.0)));
    let mut poly = PolygonCollider2D::default();
    read(&mut poly, &json!({"points": 5}));
    assert_eq!(poly.points, json!([]));
    assert_eq!(points2d(&json!([[1.0, 2.0], [3.0], "x", [4, 5]])), vec![Vec2::new(1.0, 2.0), Vec2::new(4.0, 5.0)]);
}

#[test]
fn physics2d_families_and_refs() {
    register_builtin_components();
    let mut scene = Scene::new();
    let a = scene.create("A", None);
    let b = scene.create("B", None);
    let edge = scene.add_component(b, "EdgeCollider2D").expect("added");
    let circle = scene.add_component(a, "CircleCollider2D").expect("added");
    scene.add_component(a, "Rigidbody2D");
    scene.add_component(a, "BoxCollider");
    let hinge = scene.add_component(a, "HingeJoint2D").expect("added");
    let wheel = scene.add_component(b, "WheelJoint2D").expect("added");
    assert_eq!(scene.view_family(COLLIDER2D_FAMILY).to_vec(), vec![circle, edge]);
    assert_eq!(scene.view_family(JOINT2D_FAMILY).to_vec(), vec![hinge, wheel]);
    let c = scene.component(circle).expect("alive");
    assert!(matches!(Collider2DRef::of(&c.data), Some(Collider2DRef::Circle(_))));
    assert_eq!(Collider2DRef::of(&c.data).expect("collider").base().friction, 0.4);
    let w = scene.component(wheel).expect("alive");
    assert!(matches!(Joint2DRef::of(&w.data), Some(Joint2DRef::Wheel(_))));
    assert!(Joint2DRef::of(&c.data).is_none());

    let mut j = DistanceJoint2D::default();
    j.base.connected_body = 7;
    j.remap_object_refs(&|id| id + 100);
    assert_eq!(j.base.connected_body, 107);
}

#[test]
fn particle_emit_with_params_overrides_individual_fields() {
    let pose = EmitterTransform {
        position: Vec3::new(0.0, 0.0, 0.0),
        rotation: zengine_math::Quat::IDENTITY,
        lossy_scale: Vec3::ONE,
        local_to_world: zengine_math::Mat4::IDENTITY,
    };
    let mut ps = ParticleSystem::default();
    let params = ParticleEmitParams {
        position: Some(Vec3::new(3.0, 4.0, 5.0)),
        velocity: Some(Vec3::new(1.0, 2.0, -1.0)),
        start_lifetime: Some(4.5),
        start_size: Some(0.75),
        start_color: Some(Color::rgba(1.0, 0.25, 0.5, 1.0)),
        rotation: Some(90.0),
        angular_velocity: Some(15.0),
        apply_shape_to_position: false,
    };
    ps.emit_with_params(2, Some(&pose), &params);
    assert_eq!(ps.particles.len(), 2);
    for p in &ps.particles {
        assert_eq!(p.position, Vec3::new(3.0, 4.0, 5.0));
        assert_eq!(p.velocity, Vec3::new(1.0, 2.0, -1.0));
        assert!((p.lifetime - 4.5).abs() < 1e-5);
        assert!((p.size - 0.75).abs() < 1e-5);
        assert_eq!(p.color0, Color::rgba(1.0, 0.25, 0.5, 1.0));
        assert!((p.rotation - 90.0).abs() < 1e-5);
        assert!((p.angular_velocity - 15.0).abs() < 1e-5);
    }
}

#[test]
fn post_settings_lens_distortion_serializes_and_blends() {
    register_builtin_components();
    let mut scene = Scene::new();
    let v_go = scene.create("Vol", None);
    let mut vol = Volume { overrides: PostSettings::LENS, weight: 0.5, ..Default::default() };
    vol.profile.lens_distortion = 0.8;
    vol.profile.lens_distortion_scale = 1.4;
    vol.profile.lens_distortion_center = Vec2::new(0.3, 0.7);
    scene.add(v_go, vol);

    let blended = resolve_post_settings(&scene, None, Vec3::ZERO);
    assert!(blended.enabled);
    assert!((blended.lens_distortion - 0.4).abs() < 1e-5);
    assert!((blended.lens_distortion_scale - 1.2).abs() < 1e-5);
    assert!((blended.lens_distortion_center.x - 0.4).abs() < 1e-5);
    assert!((blended.lens_distortion_center.y - 0.6).abs() < 1e-5);
}
