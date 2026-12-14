use serde_json::json;
use zengine_anim::{AnimationSystem, install, instantiate_model, resolve_animation_path};
use zengine_assets::AssetDatabase;
use zengine_math::Vec3;
use zengine_model::{
    ModelDocument,
    glb::export_glb_file,
    motion::{self, Pose},
    recipe::{execute_recipe, execute_step},
};
use zengine_scene::{
    Scene,
    components::{Animator, SkinnedMeshRenderer, register_builtin_components},
};

pub(super) fn rig() -> ModelDocument {
    let r=serde_json::from_value(json!({"steps":[
        {"op":"new_part","name":"Sleeve","primitive":{"kind":"cylinder","height":2.0,"radius":0.2,"segments":16,"height_segments":12}},
        {"op":"landmark_rig","landmarks":{"shoulder":[0,-1,0],"elbow":[0,0,0],"wrist":[0,1,0]},
         "bones":[{"name":"Upper","from":"shoulder","to":"elbow"},{"name":"Lower","from":"elbow","to":"wrist"}],"bind":["Sleeve"]},
        {"op":"screen_edit","part":"Sleeve","frame":{"view":"front","tile_size":256,"through":true},
            "stroke":{"points":[[129,128,0]],"radius":50},"depth":0.05,"morph":"Elbow"},
        {"op":"screen_edit","part":"Sleeve","frame":{"view":"front","tile_size":256,"through":true},
            "stroke":{"points":[[128,80,0]],"radius":64},"drag":[8,0],"morph":"Smile"},
        {"op":"rig_controls","limits":[{"bone":"Lower","min":[-70,-90,-110],"max":[70,90,110]}],
            "poses":{"Curl":{"pose":{"Lower":[0,0,130]}}},
            "expressions":{"Happy":{"Smile":0.6}},"visemes":{"AH":{"Smile":0.25}},
            "ik":[{"upper":"Upper","lower":"Lower","control":"Reach","target":[1,0,0],"pole":[0,0,1]}]},
        {"op":"corrective","morph":"Elbow","drivers":[{"bone":"Upper","axis":2,"range":[0,30,60]},{"bone":"Lower","axis":2,"range":[0,60,120]}]},
        {"op":"motion_clip","name":"Walk","keys":[{"time":0},{"time":0.5,"pose":{"Upper":[0,0,30],"Lower":[0,0,60]},"morph_weights":{"Smile":0.1}},{"time":1}]}
    ]})).unwrap();
    execute_recipe(&r).unwrap().0
}

#[test]
fn drivers_limits_poses_expressions_and_visemes_blend() {
    let doc = rig();
    assert_eq!(doc.skeleton.bones[1].parent, Some(0));
    let pose = doc.motion.clips["Walk"].sample(0.5).unwrap();
    let mut state = motion::solve(&doc, pose).unwrap();
    assert!((state.morph_weights["Elbow"] - 1.).abs() < 1e-4);
    state.pose.insert("Upper".into(), [0., 0., 0.]);
    state.morph_weights.clear();
    state.controls.extend([("Happy".into(), 0.5), ("Curl".into(), 1.), ("AH".into(), 1.)]);
    let result = motion::solve(&doc, state).unwrap();
    assert_eq!(result.pose["Lower"][2], 110.);
    assert_eq!(result.morph_weights["Elbow"], 0.);
    assert!((result.morph_weights["Smile"] - 0.55).abs() < 0.0001);
    let restored = ModelDocument::from_json_str(&doc.to_json_string().unwrap()).unwrap();
    assert_eq!(restored.motion.clips["Walk"].duration(), 1.);
}
#[test]
fn twist_distribution_preserves_tube_radii_at_a_half_turn() {
    let mut doc = rig();
    doc.motion.rig.limits.clear();
    execute_step(
        &mut doc,
        0,
        &serde_json::from_value(json!({"op":"twist_weights","bone":"Lower","segments":8,"parts":["Sleeve"]})).unwrap(),
    )
    .unwrap();
    let mut state = Pose::default();
    state.pose.insert("Lower".into(), [0., 175., 0.]);
    let state = motion::solve(&doc, state).unwrap();
    let original = &doc.parts[0].mesh;
    let mut posed = original.clone();
    motion::deform(&mut posed, &doc.skeleton, &state);
    let mut sampled = 0;
    for id in original.vert_ids().filter(|&i| original.pos(i).y > 0.4) {
        let v = original.pos(id);
        let w = posed.pos(id);
        assert!((v.x.hypot(v.z) - w.x.hypot(w.z)).abs() < 0.0001);
        if (w - v).length() > 0.05 {
            sampled += 1;
        }
    }
    assert!(sampled >= 32);
}

pub(super) fn scene(doc: &ModelDocument) -> (tempfile::TempDir, AssetDatabase, Scene, zengine_core::ObjectId) {
    register_builtin_components();
    let dir = tempfile::tempdir().unwrap();
    let mut db = AssetDatabase::new();
    db.set_project_root(dir.path());
    install(&mut db);
    std::fs::create_dir_all(dir.path().join("Assets")).unwrap();
    export_glb_file(doc, &dir.path().join("Assets/Hero.glb")).unwrap();
    db.refresh();
    let guid = db.find_by_path("Assets/Hero.glb").unwrap().guid.to_string();
    let mut scene = Scene::new();
    let root = instantiate_model(&mut db, &mut scene, &guid, None).unwrap();
    (dir, db, scene, root)
}

#[test]
fn runtime_replays_glb_and_switches_ik_without_accumulating_corrections() {
    let (_dir, mut db, mut scene, root) = scene(&rig());
    let upper = resolve_animation_path(&scene, root, "Upper").unwrap();
    let lower = resolve_animation_path(&scene, root, "Upper/Lower").unwrap();
    let sleeve = resolve_animation_path(&scene, root, "Sleeve").unwrap();
    let animator = scene.find_component::<Animator>(root).unwrap();
    let mut system = AnimationSystem::new();
    system.begin_play();
    system.update(&mut db, &mut scene, 0.5);
    let channels =
        |scene: &Scene| scene.get_component::<SkinnedMeshRenderer>(sleeve).unwrap().blend_shape_weights.clone();
    let weights = channels(&scene);
    assert!((weights[0] - 1.).abs() < 1e-4 && (weights[1] - 0.1).abs() < 1e-4, "{weights:?}");
    let fk = scene.transform(upper).local_rotation;
    for (name, value) in [("Reach", 1.), ("AH", 1.), ("Happy", 0.5)] {
        assert!(system.set_float(&mut db, &scene, animator, name, value));
    }
    for _ in 0..3 {
        system.update(&mut db, &mut scene, 0.);
        let at = scene.local_to_world(lower).transform_point(Vec3::UP);
        assert!((at - Vec3::RIGHT).length() < 1e-4, "{at:?}");
        assert!((channels(&scene)[1] - 0.65).abs() < 1e-4);
    }
    system.set_float(&mut db, &scene, animator, "Reach", 0.);
    system.set_float(&mut db, &scene, animator, "Happy", 0.);
    system.set_float(&mut db, &scene, animator, "AH", 0.);
    system.update(&mut db, &mut scene, 0.);
    assert_eq!(scene.transform(upper).local_rotation, fk);
    assert_eq!(weights, channels(&scene));
}

#[test]
fn shoulder_and_elbow_corrections_restore_both_cross_sections_in_one_pose() {
    let r=serde_json::from_value(json!({"steps":[
        {"op":"new_part","name":"Arm","primitive":{"kind":"cylinder","height":2.0,"radius":0.18,"segments":24,"height_segments":12}},
        {"op":"bone_chain","names":["Chest","Shoulder","Elbow"],"points":[[0,-1,0],[0,-0.5,0],[0,0.5,0],[0,1,0]],"bind":"Arm"}
    ]})).unwrap();
    let mut doc = execute_recipe(&r).unwrap().0;
    let m = &mut doc.parts[0].mesh;
    for (name, y, index) in [("Shoulder", -0.5, 0), ("Elbow", 0.5, 1)] {
        let ring = m.vert_ids().filter(|&i| (m.pos(i).y - y).abs() < 1e-4).collect::<Vec<_>>();
        assert_eq!(ring.len(), 24);
        m.tag_verts(name, &ring);
        for id in ring {
            m.vert_mut(id).unwrap().weights = vec![(index, 0.5), (index + 1, 0.5)];
        }
    }
    let raw: Pose = serde_json::from_value(json!({"pose":{"Shoulder":[0,0,50],"Elbow":[0,0,90]}})).unwrap();
    let one = |doc: &ModelDocument| {
        let mut mesh = doc.parts[0].mesh.clone();
        let state = motion::solve(doc, raw.clone()).unwrap();
        motion::deform(&mut mesh, &doc.skeleton, &state);
        ["Shoulder", "Elbow"].map(|name| {
            let ids = &mesh.vert_tags[name];
            let center = ids.iter().fold(Vec3::ZERO, |c, &i| c + mesh.pos(i)) / (ids.len() as f32);
            ids.iter().map(|&id| (mesh.pos(id) - center).length()).fold(f32::MAX, f32::min)
        })
    };
    let before = one(&doc);
    assert!(before[0] < 0.17 && before[1] < 0.14, "{before:?}");
    for name in ["Shoulder", "Elbow"] {
        let step = serde_json::from_value(
            json!({"op":"pose_corrective","part":"Arm","volume":name,"mask":name,"morph":format!("{name}Volume"),
            "drivers":[{"bone":"Shoulder","axis":2,"range":[0,50,100]},{"bone":"Elbow","axis":2,"range":[0,90,145]}]}),
        )
        .unwrap();
        execute_step(&mut doc, 0, &step).unwrap();
    }
    let after = one(&doc);
    assert!(after.iter().all(|&r| (r - 0.18).abs() < 1e-4), "{after:?}");
    let partial: Pose = serde_json::from_value(json!({"pose":{"Shoulder":[0,0,25],"Elbow":[0,0,45]}})).unwrap();
    let blended = motion::solve(&doc, partial).unwrap();
    for weight in blended.morph_weights.values() {
        assert!((*weight - 0.25).abs() < 1e-5);
    }
}
#[test]
fn knee_contact_bakes_back_to_a_cloth_morph_before_skinning() {
    use zengine_model::bmesh_bvh::TriBvh;
    let r=serde_json::from_value(json!({"steps":[
        {"op":"new_part","name":"Knee","primitive":{"kind":"uv_sphere","radius":0.20,"segments":32,"rings":20}},
        {"op":"patch","name":"Cloth","controls":[[[-0.06,0.06,-0.18],[0.06,0.06,-0.18]],[[-0.06,-0.06,-0.18],[0.06,-0.06,-0.18]]],"resolution":[6,6]},
        {"op":"landmark_rig","landmarks":{"a":[0,0,0],"b":[0,-0.4,0]},"bones":[{"name":"KneeJoint","from":"a","to":"b"}],"bind":["Knee","Cloth"]},
        {"op":"pose_corrective","part":"Cloth","morph":"BendGap","clearance":{"collider":"Knee","gap":0.025},
            "drivers":[{"bone":"KneeJoint","axis":0,"range":[0,68,120]}]}
    ]})).unwrap();
    let doc = execute_recipe(&r).unwrap().0;
    let state = motion::solve(&doc, serde_json::from_value(json!({"pose":{"KneeJoint":[68,0,0]}})).unwrap()).unwrap();
    let mut knee = doc.part("Knee").unwrap().mesh.clone();
    let mut cloth = doc.part("Cloth").unwrap().mesh.clone();
    motion::deform(&mut knee, &doc.skeleton, &state);
    motion::deform(&mut cloth, &doc.skeleton, &state);
    let bvh = TriBvh::build(&knee);
    let mut gaps = Vec::new();
    for id in cloth.vert_ids() {
        let hit = bvh.closest_point(cloth.pos(id)).unwrap();
        let gap = (cloth.pos(id) - hit.position).dot(hit.normal);
        gaps.push(gap);
    }
    assert!(gaps.iter().all(|&gap| (gap - 0.025).abs() < 0.001), "gaps {gaps:?}");
}
