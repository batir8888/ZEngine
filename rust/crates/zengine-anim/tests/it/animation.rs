//! Animation (port of tests/smoke_animation.cpp): curves, clip sampling, property access, the controller state
//! machine, blend trees, layers and events, and serialization.

use std::sync::Arc;

use zengine_anim::{
    AnimCondition, AnimLayer, AnimParam, AnimState, AnimTransition, AnimationClip, AnimationCurve, AnimationEvent,
    AnimationSystem, AnimatorController, BlendChild, BlendTree, BlendType, CondMode, KeyMode, LayerBlending,
    MotionType, ParamType, animation_path_of, blend_weights, collect_animatable, load_clip, load_controller,
    read_animated, sample, write_animated,
};
use zengine_assets::AssetDatabase;
use zengine_core::files;
use zengine_math::{Vec2, Vec3};
use zengine_scene::Scene;
use zengine_scene::components::{Animator, Light, register_builtin_components};

fn near(a: f32, b: f32, eps: f32) -> bool {
    (a - b).abs() < eps
}
const EPS: f32 = 1e-3;

fn key(c: &mut AnimationCurve, t: f32, v: f32, m: KeyMode) {
    c.set_key(t, v, m, 1e-4);
}

#[test]
fn curves() {
    let mut c = AnimationCurve::default();
    key(&mut c, 0.0, 0.0, KeyMode::Linear);
    key(&mut c, 2.0, 4.0, KeyMode::Linear);
    assert!(near(c.evaluate(-1.0), 0.0, EPS) && near(c.evaluate(1.0), 2.0, EPS) && near(c.evaluate(5.0), 4.0, EPS));

    let mut step = AnimationCurve::default();
    key(&mut step, 0.0, 1.0, KeyMode::Constant);
    key(&mut step, 1.0, 5.0, KeyMode::Constant);
    assert!(near(step.evaluate(0.99), 1.0, EPS) && near(step.evaluate(1.0), 5.0, EPS));

    // Smooth curves must not overshoot their keys and must pass through them.
    let mut s = AnimationCurve::default();
    for (t, v) in [(0.0, 0.0), (1.0, 1.0), (2.0, 1.0), (3.0, 0.0)] {
        key(&mut s, t, v, KeyMode::Smooth);
    }
    assert!(near(s.evaluate(1.0), 1.0, EPS) && near(s.evaluate(2.0), 1.0, EPS));
    let peak = (0..=300).map(|i| s.evaluate(i as f32 * 0.01)).fold(0.0, f32::max);
    assert!(peak <= 1.0001);

    // set_key replaces a key at the same time.
    let mut r = AnimationCurve::default();
    key(&mut r, 1.0, 1.0, KeyMode::Smooth);
    key(&mut r, 1.0, 7.0, KeyMode::Smooth);
    assert!(r.keys.len() == 1 && near(r.keys[0].value, 7.0, EPS));
}

#[test]
fn removing_keys_and_bindings_preserves_order_and_ignores_stale_indices() {
    let mut clip = AnimationClip::default();
    for path in ["A", "B", "C", "D"] {
        clip.get_or_add(path, "Light", "intensity");
        clip.get_or_add_object(path, "SpriteRenderer", "sprite");
    }
    let curve = &mut clip.bindings[0].curve;
    for time in [0.0, 1.0, 2.0, 3.0] {
        key(curve, time, time, KeyMode::Linear);
    }

    curve.remove_key(1);
    clip.remove(1);
    clip.remove_object(1);
    assert_eq!(clip.bindings[0].curve.keys.iter().map(|k| k.time).collect::<Vec<_>>(), [0.0, 2.0, 3.0]);
    assert_eq!(clip.bindings.iter().map(|b| b.path.as_str()).collect::<Vec<_>>(), ["A", "C", "D"]);
    assert_eq!(clip.object_bindings.iter().map(|b| b.path.as_str()).collect::<Vec<_>>(), ["A", "C", "D"]);

    let after = clip.clone();
    for stale in [3, usize::MAX] {
        clip.bindings[0].curve.remove_key(stale);
        clip.remove(stale);
        clip.remove_object(stale);
    }
    assert_eq!(clip, after);
}

#[test]
fn clip_and_sampling() {
    register_builtin_components();
    let mut scene = Scene::new();
    let root = scene.create("Root", None);
    let arm = scene.create("Arm", Some(root));
    let light = scene.add_component(arm, "Light").unwrap();
    scene.get_as_mut::<Light>(light).unwrap().intensity = 1.0;

    let mut clip = AnimationClip { name: "Move".into(), ..Default::default() };
    key(&mut clip.get_or_add("", "Transform", "localPosition.x").curve, 0.0, 0.0, KeyMode::Linear);
    key(&mut clip.get_or_add("", "Transform", "localPosition.x").curve, 2.0, 4.0, KeyMode::Linear);
    key(&mut clip.get_or_add("Arm", "Transform", "localEulerAngles.y").curve, 0.0, 0.0, KeyMode::Linear);
    key(&mut clip.get_or_add("Arm", "Transform", "localEulerAngles.y").curve, 2.0, 90.0, KeyMode::Linear);
    key(&mut clip.get_or_add("Arm", "Light", "intensity").curve, 0.0, 1.0, KeyMode::Linear);
    key(&mut clip.get_or_add("Arm", "Light", "intensity").curve, 2.0, 3.0, KeyMode::Linear);
    key(&mut clip.get_or_add("Arm", "GameObject", "active").curve, 0.0, 1.0, KeyMode::Constant);
    key(&mut clip.get_or_add("Arm", "GameObject", "active").curve, 1.5, 0.0, KeyMode::Constant);
    clip.recalculate_length();
    assert!(near(clip.length, 2.0, EPS));
    let clip = Arc::new(clip);

    sample(&mut scene, root, &clip, 1.0);
    assert!(near(scene.transform(root).local_position.x, 2.0, EPS));
    assert!(near(scene.transform(arm).euler_angles().y, 45.0, 0.05));
    assert!(near(scene.get_as::<Light>(light).unwrap().intensity, 2.0, EPS));
    assert!(scene.get(arm).unwrap().active_self());
    sample(&mut scene, root, &clip, 1.8);
    assert!(!scene.get(arm).unwrap().active_self());

    // Round trip through JSON.
    let back = AnimationClip::from_json(&clip.to_json(), "Move");
    assert_eq!(back.bindings.len(), 4);
    assert!(near(back.length, 2.0, EPS));
    let x = back.find("", "Transform", "localPosition.x").unwrap();
    assert!(near(back.bindings[x].curve.evaluate(1.0), 2.0, EPS));

    // Property enumeration and direct access.
    let props = collect_animatable(&mut scene, arm);
    assert!(props.iter().any(|p| p.component == "Light" && p.property == "intensity"));
    assert!(write_animated(&mut scene, arm, "Light", "color.g", 0.25));
    assert!(near(scene.get_as::<Light>(light).unwrap().color.g, 0.25, EPS));
    assert!(read_animated(&mut scene, arm, "Light", "color.g").is_some_and(|v| near(v, 0.25, EPS)));
    assert!(!write_animated(&mut scene, arm, "Light", "doesNotExist", 1.0));

    assert_eq!(animation_path_of(&scene, root, arm).as_deref(), Some("Arm"));
}

fn project() -> (tempfile::TempDir, AssetDatabase) {
    register_builtin_components();
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("Assets")).unwrap();
    let mut db = AssetDatabase::new();
    db.set_project_root(dir.path());
    zengine_anim::install(&mut db);
    (dir, db)
}

fn save_clip(db: &mut AssetDatabase, c: &mut AnimationClip) -> String {
    c.recalculate_length();
    let rel = format!("Assets/{}.anim", c.name);
    files::write_text_file(db.absolute_path(&rel), &serde_json::to_string_pretty(&c.to_json()).unwrap()).unwrap();
    db.refresh();
    db.ref_from_path(&rel)
}

fn save_controller(db: &mut AssetDatabase, c: &AnimatorController, name: &str) -> String {
    let rel = format!("Assets/{name}.controller");
    files::write_text_file(db.absolute_path(&rel), &serde_json::to_string_pretty(&c.to_json()).unwrap()).unwrap();
    db.refresh();
    db.ref_from_path(&rel)
}

fn state(name: &str, clip: &str) -> AnimState {
    AnimState { name: name.into(), clip: clip.into(), ..Default::default() }
}

fn cond(param: &str, mode: CondMode, threshold: f32) -> AnimCondition {
    AnimCondition { param: param.into(), mode: mode as i32, threshold }
}

#[test]
fn controller() {
    let (_dir, mut db) = project();
    let mut make_clip = |name: &str, y: f32, looping: bool| {
        let mut c = AnimationClip { name: name.into(), looping, ..Default::default() };
        key(&mut c.get_or_add("", "Transform", "localPosition.y").curve, 0.0, y, KeyMode::Constant);
        key(&mut c.get_or_add("", "Transform", "localPosition.y").curve, 1.0, y, KeyMode::Constant);
        save_clip(&mut db, &mut c)
    };
    let idle = make_clip("Idle", 0.0, true);
    let walk = make_clip("Walk", 1.0, true);
    let jump = make_clip("Jump", 5.0, false);
    assert!(!idle.is_empty() && !walk.is_empty() && !jump.is_empty());
    assert!(load_clip(&mut db, &walk).is_some());

    let to_walk = AnimTransition {
        from: "Idle".into(),
        to: "Walk".into(),
        has_exit_time: false,
        duration: 0.1,
        conditions: vec![cond("speed", CondMode::Greater, 0.5)],
        ..Default::default()
    };
    let to_idle = AnimTransition {
        from: "Walk".into(),
        to: "Idle".into(),
        conditions: vec![cond("speed", CondMode::Less, 0.5)],
        ..to_walk.clone()
    };
    let any_jump = AnimTransition {
        to: "Jump".into(),
        has_exit_time: false,
        duration: 0.0,
        conditions: vec![cond("jump", CondMode::If, 0.0)],
        ..Default::default()
    };
    let jump_done = AnimTransition {
        from: "Jump".into(),
        to: "Idle".into(),
        has_exit_time: true,
        exit_time: 1.0,
        duration: 0.0,
        ..Default::default()
    };
    let ctl = AnimatorController {
        name: "Hero".into(),
        default_state: "Idle".into(),
        params: vec![
            AnimParam { name: "speed".into(), ty: ParamType::Float as i32, default_value: 0.0 },
            AnimParam { name: "jump".into(), ty: ParamType::Trigger as i32, default_value: 0.0 },
        ],
        states: vec![state("Idle", &idle), state("Walk", &walk), state("Jump", &jump)],
        transitions: vec![to_walk, to_idle, any_jump, jump_done],
        ..Default::default()
    };

    // Controller JSON round trip + file load.
    let parsed = AnimatorController::from_json(&ctl.to_json(), "Hero");
    assert!(parsed.states.len() == 3 && parsed.transitions.len() == 4 && parsed.params.len() == 2);
    assert_eq!(parsed.transitions[0].conditions[0].mode, CondMode::Greater as i32);
    assert_eq!(*parsed, AnimatorController { name: "Hero".into(), ..ctl.clone() });
    let hero_ref = save_controller(&mut db, &ctl, "Hero");
    assert!(load_controller(&mut db, &hero_ref).is_some());

    let mut scene = Scene::new();
    let go = scene.create("Hero", None);
    let anim = scene.add_component(go, "Animator").unwrap();
    scene.get_as_mut::<Animator>(anim).unwrap().controller = hero_ref;

    let mut sys = AnimationSystem::new();
    sys.begin_play();
    let tick = |sys: &mut AnimationSystem, db: &mut AssetDatabase, scene: &mut Scene, n: usize| {
        for _ in 0..n {
            sys.update(db, scene, 1.0 / 60.0);
        }
    };
    let current = |sys: &AnimationSystem| sys.current_state(anim, 0).map(|(s, _)| s);

    tick(&mut sys, &mut db, &mut scene, 3);
    assert_eq!(current(&sys).as_deref(), Some("Idle"));
    assert!(near(scene.transform(go).local_position.y, 0.0, EPS));

    assert!(sys.set_float(&mut db, &scene, anim, "speed", 1.0));
    tick(&mut sys, &mut db, &mut scene, 1);
    assert!(sys.is_in_transition(anim));
    tick(&mut sys, &mut db, &mut scene, 12);
    assert!(!sys.is_in_transition(anim));
    assert_eq!(current(&sys).as_deref(), Some("Walk"));
    assert!(near(scene.transform(go).local_position.y, 1.0, EPS));

    // Trigger: any-state -> Jump, consumed, then exit-time back to Idle once the clip ends.
    assert!(sys.set_trigger(&mut db, &scene, anim, "jump", true));
    tick(&mut sys, &mut db, &mut scene, 1);
    assert_eq!(current(&sys).as_deref(), Some("Jump"));
    assert_eq!(sys.get_float(&mut db, &scene, anim, "jump"), Some(0.0));
    tick(&mut sys, &mut db, &mut scene, 5);
    assert!(near(scene.transform(go).local_position.y, 5.0, EPS));
    sys.set_float(&mut db, &scene, anim, "speed", 0.0);
    tick(&mut sys, &mut db, &mut scene, 70);
    assert_eq!(current(&sys).as_deref(), Some("Idle"));

    // Direct state selection.
    assert!(sys.play(&mut db, &scene, anim, "Walk", 0.0, 0));
    tick(&mut sys, &mut db, &mut scene, 1);
    assert_eq!(current(&sys).as_deref(), Some("Walk"));
    assert!(!sys.play(&mut db, &scene, anim, "Nope", 0.0, 0));
    sys.end_play();

    // A bare clip plays without a controller.
    let g2 = scene.create("Bare", None);
    let a2 = scene.add_component(g2, "Animator").unwrap();
    scene.get_as_mut::<Animator>(a2).unwrap().clip = walk;
    let mut sys2 = AnimationSystem::new();
    sys2.begin_play();
    sys2.update(&mut db, &mut scene, 0.016);
    assert!(near(scene.transform(g2).local_position.y, 1.0, EPS));
}

#[test]
fn blend_trees_layers_events() {
    let (_dir, mut db) = project();
    let mut constant = |name: &str, path: &str, prop: &str, v: f32| {
        let mut c = AnimationClip { name: name.into(), ..Default::default() };
        key(&mut c.get_or_add(path, "Transform", prop).curve, 0.0, v, KeyMode::Constant);
        key(&mut c.get_or_add(path, "Transform", prop).curve, 1.0, v, KeyMode::Constant);
        save_clip(&mut db, &mut c)
    };
    let x0 = constant("X0", "", "localPosition.x", 0.0);
    let x10 = constant("X10", "", "localPosition.x", 10.0);
    let mut arm = AnimationClip { name: "Arm".into(), ..Default::default() };
    for t in [0.0, 1.0] {
        key(&mut arm.get_or_add("Arm", "Transform", "localPosition.y").curve, t, 4.0, KeyMode::Constant);
        key(&mut arm.get_or_add("", "Transform", "localPosition.y").curve, t, 7.0, KeyMode::Constant); // masked out
    }
    let arm_ref = save_clip(&mut db, &mut arm);
    let mut lean = AnimationClip { name: "Lean".into(), looping: false, ..Default::default() };
    key(&mut lean.get_or_add("", "Transform", "localPosition.z").curve, 0.0, 0.0, KeyMode::Linear);
    key(&mut lean.get_or_add("", "Transform", "localPosition.z").curve, 1.0, 2.0, KeyMode::Linear);
    let lean_ref = save_clip(&mut db, &mut lean);
    let mut ev = AnimationClip { name: "Ev".into(), ..Default::default() };
    key(&mut ev.get_or_add("", "Transform", "localScale.x").curve, 0.0, 1.0, KeyMode::Smooth);
    key(&mut ev.get_or_add("", "Transform", "localScale.x").curve, 1.0, 1.0, KeyMode::Smooth);
    ev.events.push(AnimationEvent { time: 0.5, function: "Hit".into(), int_parameter: 3, ..Default::default() });
    let ev_ref = save_clip(&mut db, &mut ev);
    let loaded = load_clip(&mut db, &ev_ref).unwrap();
    assert!(loaded.events.len() == 1 && loaded.events[0].int_parameter == 3);

    // Blend weights.
    let child = |clip: &str, threshold: f32, x: f32, y: f32| BlendChild {
        clip: clip.into(),
        threshold,
        position: Vec2::new(x, y),
        ..Default::default()
    };
    let t1 = BlendTree {
        param_x: "speed".into(),
        children: vec![child(&x0, 0.0, 0.0, 0.0), child(&x10, 1.0, 0.0, 0.0)],
        ..Default::default()
    };
    let w = blend_weights(&t1, 0.25, 0.0);
    assert!(near(w[0], 0.75, EPS) && near(w[1], 0.25, EPS));
    assert!(near(blend_weights(&t1, -3.0, 0.0)[0], 1.0, EPS) && near(blend_weights(&t1, 9.0, 0.0)[1], 1.0, EPS));
    let t2 = BlendTree {
        ty: BlendType::Freeform2D as i32,
        children: vec![child(&x0, 0.0, 0.0, 0.0), child(&x10, 0.0, 1.0, 0.0), child(&x10, 0.0, 0.0, 1.0)],
        ..Default::default()
    };
    let w2 = blend_weights(&t2, 0.0, 0.0);
    assert!(near(w2[0], 1.0, EPS) && near(w2[1], 0.0, EPS) && near(w2[2], 0.0, EPS));
    let w3 = blend_weights(&t2, 0.5, 0.0);
    assert!(near(w3[0], 0.5, EPS) && near(w3[1], 0.5, EPS) && near(w3[2], 0.0, EPS));
    let w4 = blend_weights(&t2, 0.3, 0.3);
    assert!(near(w4.iter().sum(), 1.0, EPS) && w4[1] > 0.0 && w4[2] > 0.0 && near(w4[1], w4[2], EPS));

    let ctl = AnimatorController {
        default_state: "Move".into(),
        params: vec![AnimParam { name: "speed".into(), ty: ParamType::Float as i32, default_value: 0.25 }],
        states: vec![AnimState {
            name: "Move".into(),
            motion: MotionType::BlendTree as i32,
            tree: t1,
            ..Default::default()
        }],
        layers: vec![
            AnimLayer {
                name: "Arms".into(),
                weight: 0.5,
                mask: vec!["Arm".into()],
                default_state: "Wave".into(),
                states: vec![state("Wave", &arm_ref)],
                ..Default::default()
            },
            AnimLayer {
                name: "Lean".into(),
                blending: LayerBlending::Additive as i32,
                default_state: "Lean".into(),
                states: vec![state("Lean", &lean_ref)],
                ..Default::default()
            },
        ],
        ..Default::default()
    };
    // JSON round trip keeps layers and blend trees.
    let parsed = AnimatorController::from_json(&ctl.to_json(), "Layers");
    assert!(parsed.layers.len() == 2 && parsed.layers[0].mask.len() == 1);
    assert_eq!(parsed.layers[1].blending, LayerBlending::Additive as i32);
    assert!(parsed.states[0].motion == MotionType::BlendTree as i32 && parsed.states[0].tree.children.len() == 2);
    assert!(near(parsed.states[0].tree.children[1].threshold, 1.0, EPS));
    let layers_ref = save_controller(&mut db, &ctl, "Layers");

    let mut scene = Scene::new();
    let hero = scene.create("Hero", None);
    let arm_go = scene.create("Arm", Some(hero));
    let anim = scene.add_component(hero, "Animator").unwrap();
    scene.get_as_mut::<Animator>(anim).unwrap().controller = layers_ref;
    let mut sys = AnimationSystem::new();
    sys.begin_play();
    let tick = |sys: &mut AnimationSystem, db: &mut AssetDatabase, scene: &mut Scene, n: usize| {
        for _ in 0..n {
            sys.update(db, scene, 1.0 / 60.0);
        }
    };
    let pos = |scene: &Scene, go| -> Vec3 { scene.transform(go).local_position };
    tick(&mut sys, &mut db, &mut scene, 2);
    assert!(near(pos(&scene, hero).x, 2.5, EPS)); // 1D blend at speed 0.25
    assert!(near(pos(&scene, arm_go).y, 2.0, EPS)); // override layer at weight 0.5 (rest 0 -> 4)
    assert!(near(pos(&scene, hero).y, 0.0, EPS)); // outside the layer's mask
    sys.set_float(&mut db, &scene, anim, "speed", 1.0);
    tick(&mut sys, &mut db, &mut scene, 90);
    assert!(near(pos(&scene, hero).x, 10.0, EPS));
    let z = pos(&scene, hero).z;
    assert!(near(z, 2.0, 0.05), "additive lean z after 1.5 s: {z}"); // additive, no drift across frames
    assert_eq!(sys.layer_count(anim), 3);
    assert!(sys.set_layer_weight(&mut db, &scene, anim, 1, 1.0));
    tick(&mut sys, &mut db, &mut scene, 1);
    assert!(near(pos(&scene, arm_go).y, 4.0, EPS));
    let (st, nt) = sys.current_state(anim, 2).unwrap();
    assert!(st == "Lean" && near(nt, 1.0, EPS));
    assert!(sys.play(&mut db, &scene, anim, "Lean", 0.0, 2));
    tick(&mut sys, &mut db, &mut scene, 1);
    assert!(pos(&scene, hero).z < 0.1);
    sys.end_play();

    // Events fire once per pass of the clip.
    let ev_ctl =
        AnimatorController { default_state: "Ev".into(), states: vec![state("Ev", &ev_ref)], ..Default::default() };
    let ev_ctl_ref = save_controller(&mut db, &ev_ctl, "Ev");
    let mut s2 = Scene::new();
    let g = s2.create("Evented", None);
    let a = s2.add_component(g, "Animator").unwrap();
    s2.get_as_mut::<Animator>(a).unwrap().controller = ev_ctl_ref;
    let mut sys2 = AnimationSystem::new();
    sys2.begin_play();
    let mut hits = 0;
    for _ in 0..100 {
        // 1.67 s
        sys2.update(&mut db, &mut s2, 1.0 / 60.0);
        hits += sys2
            .take_events()
            .iter()
            .filter(|f| f.event.function == "Hit" && f.event.int_parameter == 3 && f.game_object == g)
            .count();
    }
    assert_eq!(hits, 2, "at 0.5 s and 1.5 s");
}

/// The Animator's cached bindings: two roots share a clip, a clip animating part of a quaternion keeps the other
/// components, and a renamed object is looked up again by path (renames do not change the structure version).
#[test]
fn animator_binding_cache() {
    let (_dir, mut db) = project();
    let mut c = AnimationClip { name: "Pose".into(), looping: true, ..Default::default() };
    for (property, v) in [("localPosition.x", 3.0), ("localRotation.y", 1.0), ("localRotation.w", 1.0)] {
        key(&mut c.get_or_add("Arm", "Transform", property).curve, 0.0, v, KeyMode::Constant);
        key(&mut c.get_or_add("Arm", "Transform", property).curve, 1.0, v, KeyMode::Constant);
    }
    let clip = save_clip(&mut db, &mut c);

    let mut scene = Scene::new();
    let mut rig = |name: &str| {
        let root = scene.create(name, None);
        let arm = scene.create("Arm", Some(root));
        let other = scene.create("Other", Some(root));
        scene.add(root, Animator { clip: clip.clone(), ..Default::default() });
        (arm, other)
    };
    let (a_arm, a_other) = rig("A");
    let (b_arm, _) = rig("B");
    let mut anim = AnimationSystem::new();
    anim.begin_play();
    anim.update(&mut db, &mut scene, 0.1);
    let h = std::f32::consts::FRAC_1_SQRT_2;
    for arm in [a_arm, b_arm] {
        let t = scene.transform(arm);
        assert!(near(t.local_position.x, 3.0, EPS));
        let q = t.local_rotation;
        assert!(near(q.x, 0.0, EPS) && near(q.y, h, EPS) && near(q.z, 0.0, EPS) && near(q.w, h, EPS), "{q:?}");
    }

    scene.get_mut(a_arm).unwrap().name = "Old".into();
    scene.get_mut(a_other).unwrap().name = "Arm".into();
    scene.transform_mut(a_arm).local_position = Vec3::ZERO;
    anim.update(&mut db, &mut scene, 0.1);
    assert!(near(scene.transform(a_arm).local_position.x, 0.0, EPS), "the renamed object is no longer animated");
    assert!(near(scene.transform(a_other).local_position.x, 3.0, EPS), "the object now named Arm is");
    assert!(near(scene.transform(b_arm).local_position.x, 3.0, EPS));
}

#[test]
fn many_animators_pose_and_fire_events_in_parallel() {
    let (_dir, mut db) = project();
    let mut base_clip = AnimationClip { name: "Base".into(), length: 1.0, looping: true, ..Default::default() };
    key(&mut base_clip.get_or_add("Arm", "Transform", "localPosition.x").curve, 0.0, 0.0, KeyMode::Linear);
    key(&mut base_clip.get_or_add("Arm", "Transform", "localPosition.x").curve, 1.0, 10.0, KeyMode::Linear);
    base_clip.events.push(AnimationEvent {
        time: 0.25,
        function: "Step".into(),
        int_parameter: 7,
        ..Default::default()
    });
    let base_ref = save_clip(&mut db, &mut base_clip);

    let mut add_clip = AnimationClip { name: "Add".into(), length: 1.0, looping: true, ..Default::default() };
    key(&mut add_clip.get_or_add("Arm", "Transform", "localPosition.y").curve, 0.0, 1.0, KeyMode::Constant);
    key(&mut add_clip.get_or_add("Arm", "Transform", "localPosition.y").curve, 1.0, 1.0, KeyMode::Constant);
    let add_ref = save_clip(&mut db, &mut add_clip);

    let ctl = AnimatorController {
        layers: vec![
            AnimLayer {
                name: "Base".into(),
                default_state: "Run".into(),
                states: vec![state("Run", &base_ref)],
                ..Default::default()
            },
            AnimLayer {
                name: "Additive".into(),
                default_state: "Lift".into(),
                weight: 0.5,
                blending: LayerBlending::Override as i32,
                states: vec![state("Lift", &add_ref)],
                ..Default::default()
            },
        ],
        ..Default::default()
    };
    let ctl_ref = save_controller(&mut db, &ctl, "ParallelCtl");

    let mut scene = Scene::new();
    let mut arms = Vec::with_capacity(8);
    let mut roots = Vec::with_capacity(8);
    for i in 0..8 {
        let root = scene.create(&format!("Char{i}"), None);
        let arm = scene.create("Arm", Some(root));
        scene.add(root, Animator { controller: ctl_ref.clone(), ..Default::default() });
        roots.push(root);
        arms.push(arm);
    }

    let mut anim = AnimationSystem::new();
    anim.begin_play();
    anim.update(&mut db, &mut scene, 0.5);

    let fired = anim.take_events();
    let event_gos: Vec<_> = fired.iter().filter(|e| e.event.function == "Step").map(|e| e.game_object).collect();
    assert_eq!(event_gos, roots);
    for &arm in &arms {
        let p = scene.transform(arm).local_position;
        assert!(near(p.x, 5.0, EPS), "{p:?}");
        assert!(near(p.y, 0.5, EPS), "{p:?}");
    }
}

#[test]
fn sprite_frame_object_curves() {
    let (_dir, mut db) = project();
    let mut walk = AnimationClip { name: "SpriteWalk".into(), length: 0.6, looping: false, ..Default::default() };
    {
        let ob = walk.get_or_add_object("", "SpriteRenderer", "sprite");
        ob.curve.keys.push(zengine_anim::ObjectKeyframe { time: 0.0, value: "sheet#walk_0".into() });
        ob.curve.keys.push(zengine_anim::ObjectKeyframe { time: 0.2, value: "sheet#walk_1".into() });
        ob.curve.keys.push(zengine_anim::ObjectKeyframe { time: 0.4, value: "sheet#walk_2".into() });
    }
    let walk_ref = save_clip(&mut db, &mut walk);
    let loaded = load_clip(&mut db, &walk_ref).expect("loaded");
    assert_eq!(loaded.object_bindings.len(), 1);
    assert_eq!(loaded.object_bindings[0].curve.keys.len(), 3);
    assert_eq!(loaded.object_bindings[0].curve.evaluate(0.05), Some("sheet#walk_0"));
    assert_eq!(loaded.object_bindings[0].curve.evaluate(0.25), Some("sheet#walk_1"));
    assert_eq!(loaded.object_bindings[0].curve.evaluate(0.55), Some("sheet#walk_2"));

    let mut scene = Scene::new();
    let go = scene.create("Hero", None);
    let sr = scene.add_component(go, "SpriteRenderer").unwrap();
    let anim = scene.add_component(go, "Animator").unwrap();
    scene.get_as_mut::<Animator>(anim).unwrap().clip = walk_ref;

    let mut sys = AnimationSystem::new();
    sys.begin_play();
    sys.update(&mut db, &mut scene, 0.05);
    assert_eq!(scene.get_as::<zengine_scene::components::SpriteRenderer>(sr).unwrap().sprite, "sheet#walk_0");
    sys.update(&mut db, &mut scene, 0.2);
    assert_eq!(scene.get_as::<zengine_scene::components::SpriteRenderer>(sr).unwrap().sprite, "sheet#walk_1");
    sys.update(&mut db, &mut scene, 0.2);
    assert_eq!(scene.get_as::<zengine_scene::components::SpriteRenderer>(sr).unwrap().sprite, "sheet#walk_2");
    sys.end_play();
}
