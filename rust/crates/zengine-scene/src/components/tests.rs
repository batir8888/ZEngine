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
    "FoliageInstancer",
    "SkinnedMeshRenderer",
    "Rigidbody",
    "BoxCollider",
    "SphereCollider",
    "CapsuleCollider",
    "Terrain",
    "WorldStreamer",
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

fn write(c: &dyn Component) -> Json {
    let mut m = Map::new();
    c.describe_read(&mut JsonWriter::new(&mut m));
    Json::Object(m)
}

fn read(c: &mut dyn Component, j: &Json) {
    c.describe(&mut JsonReader::new(j));
}

#[test]
fn every_type_registered_and_round_trips() {
    register_builtin_components();
    for &name in ALL {
        let a = ComponentRegistry::create(name).unwrap_or_else(|| panic!("{name} not registered"));
        assert_eq!(a.type_name(), name);
        let first = write(a.as_ref());
        let mut b = ComponentRegistry::create(name).expect("registered");
        read(b.as_mut(), &first);
        let second = write(b.as_ref());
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
    let j = write(&Rigidbody::default());
    assert_eq!(
        j.to_string(),
        r#"{"mass":1.0,"drag":0.05000000074505806,"angularDrag":0.05000000074505806,"useGravity":true,"isKinematic":false,"freezeRotation":false,"continuous":false,"freezePosX":false,"freezePosY":false,"freezePosZ":false,"freezeRotX":false,"freezeRotY":false,"freezeRotZ":false}"#
    );
    let j = write(&SphereCollider::default());
    assert_eq!(
        j.to_string(),
        r#"{"isTrigger":false,"center":[0.0,0.0,0.0],"friction":0.5,"bounciness":0.0,"radius":0.5}"#
    );
    let j = write(&FixedJoint::default());
    assert_eq!(j.to_string(), r#"{"connectedBody":{"$ref":0},"anchor":[0.0,0.0,0.0],"enableCollision":false}"#);
    let j = write(&LodGroup::default());
    assert_eq!(
        j.to_string(),
        r#"{"lods":[{"height":0.6000000238418579,"renderers":[]},{"height":0.30000001192092896,"renderers":[]},{"height":0.10000000149011612,"renderers":[]}],"crossFade":true,"fadeWidth":0.15000000596046448,"size":0.0}"#
    );
    let j = write(&AudioSource::default());
    assert_eq!(j["customRolloff"].to_string(), "[[0.0,1.0],[1.0,0.0]]");
    assert_eq!(j["rolloffMode"], "Logarithmic");
    // Volume: override flags precede their groups.
    let j = write(&Volume::default());
    let keys: Vec<&str> = j.as_object().expect("object").keys().map(String::as_str).collect();
    assert_eq!(
        &keys[..8],
        &["isGlobal", "priority", "weight", "blendDistance", "size", "overrideExposure", "exposure", "autoExposure"]
    );
    // 5 volume fields, 10 override flags (screen-space reflections and global illumination added to the C++ 8),
    // 45 effect parameters (including 3 contact shadow fields).
    assert_eq!(keys.len(), 5 + 10 + 45);
    // PostProcess has no override flags.
    assert_eq!(write(&PostProcess::default()).as_object().expect("object").len(), 45);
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
    let j = write(&c);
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
    let spring = Cloth { cloth_type: CLOTH_SPRING, pin_height: 0.5, ..Cloth::default() };
    assert_eq!(write(&spring)["pinHeight"], json!(0.5));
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
    assert!(!s.enabled && s.bloom && s.tonemap == 3 && s.ssao_radius == 0.6);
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
    let j = write(&t);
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

    // Legacy JSON without anti-tiling / slope / height fields keeps backward-compatible disabled defaults.
    let mut legacy = Terrain::default();
    read(&mut legacy, &json!({"resolution": 33, "uvRepeat": 16.0}));
    assert_eq!(legacy.anti_tiling, 0.0);
    assert_eq!(legacy.macro_scale, 0.15);
    assert_eq!(legacy.macro_strength, 0.0);
    assert_eq!(legacy.slope_blend, 0.0);
    assert_eq!(legacy.slope_layer, 2);
    assert_eq!(legacy.height_blend, 0.0);
    assert_eq!(legacy.height_layer, 3);

    // New anti-tiling, slope, and height blend fields round-trip and clamp out-of-range values on read.
    let adv = Terrain {
        anti_tiling: 0.75,
        macro_scale: 0.2,
        macro_strength: 0.4,
        slope_blend: 0.9,
        slope_start: 0.25,
        slope_end: 0.7,
        slope_layer: 1,
        height_blend: 0.85,
        height_start: 0.5,
        height_end: 0.9,
        height_layer: 0,
        ..Default::default()
    };
    let aj = write(&adv);
    let mut adv_back = Terrain::default();
    read(&mut adv_back, &aj);
    assert_eq!(adv_back.anti_tiling, 0.75);
    assert_eq!(adv_back.macro_scale, 0.2);
    assert_eq!(adv_back.macro_strength, 0.4);
    assert_eq!(adv_back.slope_blend, 0.9);
    assert_eq!(adv_back.slope_start, 0.25);
    assert_eq!(adv_back.slope_end, 0.7);
    assert_eq!(adv_back.slope_layer, 1);
    assert_eq!(adv_back.height_blend, 0.85);
    assert_eq!(adv_back.height_start, 0.5);
    assert_eq!(adv_back.height_end, 0.9);
    assert_eq!(adv_back.height_layer, 0);

    let mut clamped = Terrain::default();
    read(
        &mut clamped,
        &json!({
            "antiTiling": 2.5,
            "macroScale": 0.0,
            "macroStrength": -1.0,
            "slopeBlend": 1.5,
            "slopeLayer": 9,
            "heightBlend": -0.5,
            "heightLayer": -3
        }),
    );
    assert_eq!(clamped.anti_tiling, 1.0);
    assert!((clamped.macro_scale - 1e-3).abs() < 1e-6);
    assert_eq!(clamped.macro_strength, 0.0);
    assert_eq!(clamped.slope_blend, 1.0);
    assert_eq!(clamped.slope_layer, 3);
    assert_eq!(clamped.height_blend, 0.0);
    assert_eq!(clamped.height_layer, 0);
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
    let doc = crate::SceneSerializer::save(&src);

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
    assert_eq!(s.tonemap, 3); // weight 0.5 does not dominate
}

#[test]
fn out_of_the_box_effects_of_a_camera() {
    let mut scene = Scene::new();
    let cam = scene.create("Camera", None);
    let s = resolve_camera_post(&scene, Some(cam), Vec3::ZERO, true);
    assert!(s.enabled && s.auto_exposure && s.ssao && s.ssr && s.contact_shadows && !s.ssrtgi && s.bloom);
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
    let j = write(&Rigidbody2D::default());
    assert_eq!(
        j.to_string(),
        r#"{"bodyType":"Dynamic","mass":1.0,"linearDrag":0.0,"angularDrag":0.05000000074505806,"gravityScale":1.0,"freezeRotation":false,"constraints":0,"interpolation":"None","continuous":false,"simulated":true}"#
    );
    let j = write(&BoxCollider2D::default());
    assert_eq!(
        j.to_string(),
        r#"{"offset":[0.0,0.0,0.0],"isTrigger":false,"usedByEffector":false,"usedByComposite":false,"friction":0.4000000059604645,"bounciness":0.0,"includeLayers":0,"excludeLayers":0,"size":[1.0,1.0,0.0],"edgeRadius":0.0}"#
    );
    let j = write(&PolygonCollider2D::default());
    assert_eq!(j["points"].to_string(), "[[-0.5,-0.5],[0.5,-0.5],[0.5,0.5],[-0.5,0.5]]");
    let j = write(&EdgeCollider2D::default());
    let keys: Vec<&str> = j.as_object().expect("object").keys().map(String::as_str).collect();
    assert_eq!(&keys[6..], &["includeLayers", "excludeLayers", "points", "edgeRadius"]);
    assert_eq!(j["points"].to_string(), "[[-1.0,0.0],[1.0,0.0]]");
    let j = write(&HingeJoint2D::default());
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
    assert_eq!(write(&PointEffector2D::default())["forceMode"], "Inverse Linear");
    assert_eq!(write(&CompositeCollider2D).as_object().expect("object").len(), 0);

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

#[test]
fn foliage_instancer_scatter_edit_and_round_trip() {
    use zengine_math::{Mat4, Quat};
    register_builtin_components();
    let mut f = FoliageInstancer {
        mesh: "builtin:Cube".into(),
        material: "builtin:Default".into(),
        seed: 42,
        radius: 8.0,
        count: 25,
        scale_min: 0.5,
        scale_max: 1.5,
        color_min: Color::rgba(0.2, 0.5, 0.1, 1.0),
        color_max: Color::rgba(0.8, 1.0, 0.4, 1.0),
        ..Default::default()
    };
    f.scatter();
    assert_eq!(f.instance_count(), 25);
    for inst in &f.instances {
        let horiz = (inst.position.x * inst.position.x + inst.position.z * inst.position.z).sqrt();
        assert!(horiz <= 8.001, "instance outside scatter radius: {horiz}");
        assert!(inst.scale.x >= 0.499 && inst.scale.x <= 1.501);
        assert!(inst.tint.r >= 0.199 && inst.tint.r <= 0.801);
    }
    let mut f2 = f.clone();
    f2.scatter();
    assert_eq!(f.instances, f2.instances, "scatter must be deterministic for a seed");

    // Round-trip via JSON archive.
    let saved = write(&f);
    let mut loaded = FoliageInstancer::default();
    read(&mut loaded, &saved);
    assert_eq!(loaded.seed, 42);
    assert_eq!(loaded.instance_count(), 25);
    for (a, b) in f.instances.iter().zip(&loaded.instances) {
        assert!((a.position - b.position).length() < 1e-5);
        assert!((a.scale - b.scale).length() < 1e-5);
        assert!((a.tint.r - b.tint.r).abs() < 1e-5);
        assert!((a.tint.g - b.tint.g).abs() < 1e-5);
        assert!((a.tint.b - b.tint.b).abs() < 1e-5);
    }

    // Add / remove in radius / build_batch / clear.
    let owner_world = Mat4::from_translation(Vec3::new(10.0, 2.0, -3.0));
    loaded.clear();
    assert_eq!(loaded.instance_count(), 0);
    loaded.add_instance(Vec3::new(1.0, 0.0, 0.0), Quat::IDENTITY, Vec3::ONE, Color::WHITE);
    let white_batch = loaded.build_batch(&owner_world, 3);
    assert_eq!(white_batch.layer, 3);
    assert!(white_batch.tints.is_empty(), "all-white batch omits tints");
    assert_eq!(white_batch.matrices[0].translation(), Vec3::new(11.0, 2.0, -3.0));

    loaded.add_instance(Vec3::new(1.5, 0.0, 0.0), Quat::IDENTITY, Vec3::ONE, Color::rgba(1.0, 0.0, 0.0, 1.0));
    let tinted_batch = loaded.build_batch(&owner_world, 0);
    assert_eq!(tinted_batch.tints.len(), 2);
    assert_eq!(tinted_batch.tint_at(1), Color::rgba(1.0, 0.0, 0.0, 1.0));
    assert_eq!(loaded.remove_in_radius(Vec3::new(1.0, 0.0, 0.0), 0.75), 2);
    assert_eq!(loaded.instance_count(), 0);
}

#[test]
fn tiled_terrain_border_stitching_and_geomipmap_no_tjunctions() {
    use std::collections::HashSet;
    let mut left = Terrain {
        resolution: 17,
        size: Vec3::new(16.0, 10.0, 16.0),
        tile_x: 0,
        tile_z: 0,
        tile_group: "world".into(),
        lod_distance: 50.0,
        ..Default::default()
    };
    let mut right = Terrain {
        resolution: 17,
        size: Vec3::new(16.0, 10.0, 16.0),
        tile_x: 1,
        tile_z: 0,
        tile_group: "world".into(),
        lod_distance: 50.0,
        ..Default::default()
    };
    left.ensure_data();
    right.ensure_data();
    // Create a deliberate mismatch along the shared x = 16 / x = 0 seam.
    for j in 0..17usize {
        left.data[j * 17 + 16] = 10_000 + (j as u16) * 500;
        right.data[j * 17] = 20_000 + (j as u16) * 500;
        // Sloped interior so seamless normals differ from clamped edge normals.
        left.data[j * 17 + 15] = 12_000 + (j as u16) * 500;
        right.data[j * 17 + 1] = 18_000 + (j as u16) * 500;
    }
    Terrain::stitch_tile_group(&mut [&mut left, &mut right]);
    for j in 0..17usize {
        assert_eq!(left.data[j * 17 + 16], right.data[j * 17], "shared edge row {j} must match after stitching");
    }
    let left_n = left.compute_seamless_normals(TerrainNeighbors { pos_x: Some(&right), ..Default::default() });
    let right_n = right.compute_seamless_normals(TerrainNeighbors { neg_x: Some(&left), ..Default::default() });
    for j in 0..17usize {
        let nl = left_n[j * 17 + 16];
        let nr = right_n[j * 17];
        assert!((nl - nr).length() < 1e-4, "edge normal mismatch at row {j}: {nl:?} vs {nr:?}");
    }

    // Distance-based LOD selection.
    assert_eq!(left.choose_lod(0.0), 0);
    assert_eq!(left.choose_lod(49.0), 0);
    assert_eq!(left.choose_lod(51.0), 1);
    assert_eq!(left.choose_lod(101.0), 2);
    assert_eq!(left.choose_lod(10_000.0), left.max_lod());

    // Geomipmap LOD geometry with coarser neighbors on all 4 edges: no T-junctions on boundary edges, all normals +Y.
    let g = left.build_lod_geometry(0, [2, 1, 1, 2]);
    let grid_n = 17u32;
    let last = 16u32;
    let check_edge = |name: &str, step_along: u32, is_boundary: &dyn Fn(u32, u32) -> (bool, u32)| {
        for tri in g.indices.as_chunks::<3>().0 {
            for &idx in tri {
                let gi = idx % grid_n;
                let gj = idx / grid_n;
                let (on_edge, coord) = is_boundary(gi, gj);
                if on_edge {
                    assert_eq!(
                        coord % step_along,
                        0,
                        "T-junction vertex ({gi}, {gj}) on {name} edge (expected multiple of {step_along})"
                    );
                }
            }
        }
    };
    check_edge("-X", 4, &|gi, gj| (gi == 0, gj));
    check_edge("+X", 2, &|gi, gj| (gi == last, gj));
    check_edge("-Z", 2, &|gi, gj| (gj == 0, gi));
    check_edge("+Z", 4, &|gi, gj| (gj == last, gi));

    // Every emitted triangle must be non-degenerate and face +Y (LH clockwise from above).
    let mut seen_tris = HashSet::new();
    for tri in g.indices.as_chunks::<3>().0 {
        let p0 = g.positions[tri[0] as usize];
        let p1 = g.positions[tri[1] as usize];
        let p2 = g.positions[tri[2] as usize];
        let area_n = (p1 - p0).cross(p2 - p0);
        assert!(area_n.y > 0.0, "triangle {tri:?} has non-+Y winding: {area_n:?}");
        let mut key = [tri[0], tri[1], tri[2]];
        key.sort_unstable();
        assert!(seen_tris.insert(key), "duplicate triangle {tri:?}");
    }
    // Coarser LOD reduces vertex and index count significantly.
    let g0 = left.build_geometry();
    let g1 = left.build_lod_geometry(1, [1; 4]);
    assert!(g1.positions.len() < g0.positions.len() / 3);
    assert_eq!(g1.indices.len(), g0.indices.len() / 4);
}

#[test]
fn world_streamer_hysteresis_budget_and_round_trip() {
    register_builtin_components();
    let mut ws = WorldStreamer::default();
    ws.max_loads_per_tick = 1;
    ws.max_unloads_per_tick = 1;
    ws.default_load_distance = 50.0;
    ws.default_unload_distance = 80.0;
    ws.add_chunk(StreamingChunk {
        name: "Near".into(),
        scene_path: "Assets/Scenes/Near.scene".into(),
        center: Vec3::new(10.0, 0.0, 0.0),
        extents: Vec3::new(5.0, 5.0, 5.0),
        load_distance: 50.0,
        unload_distance: 80.0,
        ..Default::default()
    });
    ws.add_chunk(StreamingChunk {
        name: "Mid".into(),
        scene_path: "Assets/Scenes/Mid.scene".into(),
        center: Vec3::new(40.0, 0.0, 0.0),
        extents: Vec3::new(5.0, 5.0, 5.0),
        load_distance: 50.0,
        unload_distance: 80.0,
        ..Default::default()
    });

    // Budget = 1: loads closest chunk first ("Near"), then "Mid" on the next tick.
    assert_eq!(ws.step(Vec3::ZERO), vec![ChunkOp::Load(0)]);
    assert_eq!(ws.step(Vec3::ZERO), vec![ChunkOp::Load(1)]);
    assert_eq!(ws.loaded_count(), 2);

    // Hysteresis zone (between load=50 and unload=80): neither unloads.
    // Chunk 0 bounds reach x=15, so anchor x=75 is 60 units away (50 < 60 <= 80).
    assert!(ws.step(Vec3::new(75.0, 0.0, 0.0)).is_empty());
    // Anchor x=105: chunk 0 is 90 units away (> 80 -> unload), chunk 1 is 60 units away (keep).
    assert_eq!(ws.step(Vec3::new(105.0, 0.0, 0.0)), vec![ChunkOp::Unload(0)]);
    assert!(!ws.is_loaded(0) && ws.is_loaded(1));

    // Round-trip via JSON archive.
    let saved = write(&ws);
    let mut loaded = WorldStreamer::default();
    read(&mut loaded, &saved);
    assert_eq!(loaded.chunks.len(), 2);
    assert_eq!(loaded.chunks[0].scene_path, "Assets/Scenes/Near.scene");
    assert_eq!(loaded.chunks[1].unload_distance, 80.0);
    assert_eq!(loaded.loaded_count(), 0);
}

#[test]
fn world_streamer_partition_bounds_hlod_swap_and_floating_origin() {
    register_builtin_components();
    let mut ws = WorldStreamer::default();
    ws.origin_shift_threshold = 2000.0;
    ws.async_loading = true;
    let added = ws.partition_bounds(
        zengine_math::Aabb { min: Vec3::new(0.0, -10.0, 0.0), max: Vec3::new(200.0, 30.0, 200.0) },
        100.0,
        60.0,
        80.0,
        250.0,
        "Assets/World",
    );
    assert_eq!(added, 4, "200x200 partitioned by 100m cell should yield 2x2=4 chunks");
    assert_eq!(ws.chunks[0].name, "chunk_0_0");
    assert_eq!(ws.chunks[0].scene_path, "Assets/World/chunk_0_0.scene");
    assert_eq!(ws.chunks[0].hlod_scene_path, "Assets/World/chunk_0_0_hlod.scene");
    assert_eq!(ws.chunks[0].center, Vec3::new(50.0, 10.0, 50.0));
    assert_eq!(ws.chunks[0].extents, Vec3::new(50.0, 20.0, 50.0));

    // Round-trip serialization preserves HLOD, async_loading, and origin_shift_threshold.
    let saved = write(&ws);
    let mut restored = WorldStreamer::default();
    read(&mut restored, &saved);
    assert_eq!(restored.origin_shift_threshold, 2000.0);
    assert!(restored.async_loading);
    assert_eq!(restored.chunks.len(), 4);
    assert_eq!(restored.chunks[0].hlod_scene_path, "Assets/World/chunk_0_0_hlod.scene");

    // Verify synchronous HLOD state machine: far -> HLOD -> detail (HLOD unloads) -> HLOD -> far.
    let mut sw = WorldStreamer::default();
    sw.max_loads_per_tick = 4;
    sw.max_unloads_per_tick = 4;
    sw.add_chunk(StreamingChunk {
        name: "Tile".into(),
        scene_path: "Assets/World/tile.scene".into(),
        center: Vec3::ZERO,
        extents: Vec3::new(10.0, 10.0, 10.0),
        load_distance: 50.0,
        unload_distance: 80.0,
        hlod_scene_path: "Assets/World/tile_hlod.scene".into(),
        hlod_load_distance: 200.0,
        hlod_unload_distance: 240.0,
    });

    // Beyond HLOD range (dist=300): nothing loads.
    assert!(sw.step(Vec3::new(310.0, 0.0, 0.0)).is_empty());
    // Inside HLOD range (dist=150): HLOD proxy loads, detail stays unloaded.
    assert_eq!(sw.step(Vec3::new(160.0, 0.0, 0.0)), vec![ChunkOp::LoadHlod(0)]);
    assert!(!sw.is_loaded(0) && sw.is_hlod_loaded(0));
    // Approaching detail range (dist=30): detail loads and HLOD proxy unloads in the same step (zero duplicates).
    let enter_ops = sw.step(Vec3::new(40.0, 0.0, 0.0));
    assert!(enter_ops.contains(&ChunkOp::Load(0)) && enter_ops.contains(&ChunkOp::UnloadHlod(0)));
    assert!(sw.is_loaded(0) && !sw.is_hlod_loaded(0));
    // Leaving detail range into HLOD ring (dist=120): detail unloads and HLOD swaps back in.
    let exit_ops = sw.step(Vec3::new(130.0, 0.0, 0.0));
    assert!(exit_ops.contains(&ChunkOp::Unload(0)) && exit_ops.contains(&ChunkOp::LoadHlod(0)));
    assert!(!sw.is_loaded(0) && sw.is_hlod_loaded(0));
    // Leaving HLOD range (dist=260): HLOD unloads.
    assert_eq!(sw.step(Vec3::new(270.0, 0.0, 0.0)), vec![ChunkOp::UnloadHlod(0)]);
    assert!(!sw.is_loaded(0) && !sw.is_hlod_loaded(0));

    // Scene floating origin: rebase 50 times across 100 km and verify double-precision round-trip.
    let mut scene = crate::Scene::new();
    let obj = scene.create("Landmark", None);
    scene.transform_mut(obj).local_position = Vec3::new(100_000.25, 12.5, -50_000.75);
    let st_go = scene.create("Streamer", None);
    scene.add(st_go, sw);
    for _ in 0..50 {
        scene.rebase_origin(Vec3::new(2000.0, 0.0, -1000.0));
    }
    assert_eq!(scene.world_origin(), [100_000.0, 0.0, -50_000.0]);
    let local = scene.transform(obj).local_position;
    assert!((local.x - 0.25).abs() < 1e-4 && (local.y - 12.5).abs() < 1e-4 && (local.z + 0.75).abs() < 1e-4);
    let world = scene.local_to_world_f64(local);
    assert!((world[0] - 100_000.25).abs() < 1e-4 && (world[2] + 50_000.75).abs() < 1e-4);
}

#[test]
fn instance_batch_lod_descriptors_backward_compatible() {
    use crate::{InstanceBatch, InstanceImpostorMode, InstanceLod};
    let plain = InstanceBatch::default();
    assert!(plain.lods.is_empty());
    assert_eq!(plain.select_lod(500.0, Some(0.01)), Some(0));

    let lodded = InstanceBatch {
        mesh: "builtin:Cube".into(),
        lods: vec![
            InstanceLod {
                mesh: "builtin:Cube".into(),
                max_distance: 20.0,
                impostor: InstanceImpostorMode::None,
                ..Default::default()
            },
            InstanceLod {
                mesh: "builtin:Sphere".into(),
                max_distance: 60.0,
                impostor: InstanceImpostorMode::CrossCard,
                ..Default::default()
            },
            InstanceLod {
                mesh: "builtin:Quad".into(),
                max_distance: 150.0,
                impostor: InstanceImpostorMode::Octahedral,
                ..Default::default()
            },
        ],
        ..Default::default()
    };
    assert_eq!(lodded.select_lod(10.0, None), Some(0));
    assert_eq!(lodded.select_lod(40.0, None), Some(1));
    assert_eq!(lodded.select_lod(100.0, None), Some(2));
    assert_eq!(lodded.select_lod(200.0, None), None);
}

#[test]
fn instance_batch_and_foliage_shadow_fields_round_trip() {
    use crate::InstanceBatch;
    use crate::components::foliage::FoliageInstancer;

    let plain = InstanceBatch::default();
    assert_eq!(plain.shadow_distance, 0.0);
    assert_eq!(plain.shadow_lod_bias, 0);
    assert!(plain.shadow_proxy_mesh.is_empty());

    let mut foliage = FoliageInstancer::default();
    assert_eq!(foliage.shadow_distance, 0.0);
    assert_eq!(foliage.shadow_lod_bias, 0);
    assert!(foliage.shadow_proxy_mesh.is_empty());

    // Old serialized JSON without the new shadow keys keeps defaults.
    let legacy = write(&foliage);
    let mut loaded_legacy = FoliageInstancer::default();
    read(&mut loaded_legacy, &legacy);
    assert_eq!(loaded_legacy.shadow_distance, 0.0);
    assert_eq!(loaded_legacy.shadow_lod_bias, 0);
    assert!(loaded_legacy.shadow_proxy_mesh.is_empty());

    foliage.shadow_distance = 120.0;
    foliage.shadow_lod_bias = 1;
    foliage.shadow_proxy_mesh = "builtin:Sphere".into();
    foliage.add_instance(Vec3::new(1.0, 2.0, 3.0), zengine_math::Quat::IDENTITY, Vec3::ONE, Color::WHITE);

    let batch = foliage.build_batch(&zengine_math::Mat4::IDENTITY, 3);
    assert_eq!(batch.shadow_distance, 120.0);
    assert_eq!(batch.shadow_lod_bias, 1);
    assert_eq!(batch.shadow_proxy_mesh, "builtin:Sphere");
    assert_eq!(batch.layer, 3);
    assert_eq!(batch.matrices.len(), 1);

    let saved = write(&foliage);
    let mut loaded = FoliageInstancer::default();
    read(&mut loaded, &saved);
    assert_eq!(loaded.shadow_distance, 120.0);
    assert_eq!(loaded.shadow_lod_bias, 1);
    assert_eq!(loaded.shadow_proxy_mesh, "builtin:Sphere");
}
