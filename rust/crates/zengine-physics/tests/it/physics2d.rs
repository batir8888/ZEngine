//! 2D physics smoke test (port of tests/smoke_physics2d.cpp): bodies, queries, events, joints, effectors and layers.
//!
//! The C++ test runs on Box2D, this port on Rapier. Where the solvers legitimately settle differently the tolerances
//! are loosened (each such place says so); no check was dropped.

use serde_json::json;
use zengine_core::ObjectId;
use zengine_math::{Vec2, Vec3};
use zengine_physics::{CollisionMatrix, ForceMode, Physics2DWorld, PhysicsEvent, PhysicsEventKind};
use zengine_scene::components::{
    BoxCollider2D, BuoyancyEffector2D, CircleCollider2D, DistanceJoint2D, EdgeCollider2D, HingeJoint2D,
    PolygonCollider2D, Rigidbody2D, SliderJoint2D, SpringJoint2D, SurfaceEffector2D, WheelJoint2D,
    register_builtin_components,
};
use zengine_scene::{Component, Scene};

const ALL: u32 = 0xFFFF_FFFF;

fn all_layers() -> CollisionMatrix {
    [ALL; 32]
}

fn add<T: Component>(s: &mut Scene, go: ObjectId, name: &str) -> ObjectId {
    let id = s.add_component(go, name).expect("registered");
    assert!(s.get_as::<T>(id).is_some());
    id
}

fn get<T: Component>(s: &mut Scene, id: ObjectId) -> &mut T {
    s.get_as_mut::<T>(id).expect("component")
}

fn object(s: &mut Scene, name: &str, p: Vec3) -> ObjectId {
    let g = s.create(name, None);
    s.transform_mut(g).local_position = p;
    g
}

fn ground(s: &mut Scene) -> ObjectId {
    let g = object(s, "Ground", Vec3::new(0.0, -0.5, 0.0));
    let c = add::<BoxCollider2D>(s, g, "BoxCollider2D");
    get::<BoxCollider2D>(s, c).size = Vec2::new(40.0, 1.0);
    g
}

fn boxed(s: &mut Scene, name: &str, p: Vec3, layer: i32) -> ObjectId {
    let g = object(s, name, p);
    s.get_mut(g).expect("alive").layer = layer;
    s.add_component(g, "BoxCollider2D");
    s.add_component(g, "Rigidbody2D");
    g
}

fn run(w: &mut Physics2DWorld, s: &mut Scene, steps: usize, out: Option<&mut Vec<PhysicsEvent>>) {
    let mut all = Vec::new();
    for _ in 0..steps {
        let mut ev = Vec::new();
        w.step(s, 1.0 / 60.0, &mut ev);
        all.extend(ev);
    }
    if let Some(out) = out {
        out.extend(all);
    }
}

fn pos(s: &Scene, go: ObjectId) -> Vec3 {
    s.position(go)
}

#[test]
fn fall_and_events() {
    register_builtin_components();
    let mut s = Scene::new();
    let ground = ground(&mut s);
    let bx = boxed(&mut s, "Box", Vec3::new(0.0, 4.0, 0.0), 0);
    let zone = object(&mut s, "Zone", Vec3::new(0.0, 2.0, 0.0));
    let zc = add::<BoxCollider2D>(&mut s, zone, "BoxCollider2D");
    get::<BoxCollider2D>(&mut s, zc).size = Vec2::new(3.0, 0.5);
    get::<BoxCollider2D>(&mut s, zc).base.is_trigger = true;

    let mut w = Physics2DWorld::new();
    w.begin_play(&s, Vec2::new(0.0, -9.81), &all_layers());
    assert!(w.active());
    let mut ev = Vec::new();
    run(&mut w, &mut s, 180, Some(&mut ev));
    let y = pos(&s, bx).y;
    println!("2D box rests at y {y:.3}");
    assert!((y - 0.5).abs() < 0.05);
    assert!(pos(&s, bx).z.abs() < 1e-4);

    let (mut hit_ground, mut enter_zone, mut exit_zone) = (false, false, false);
    for e in &ev {
        assert!(e.is_2d);
        let box_ground = (e.a == bx && e.b == ground) || (e.a == ground && e.b == bx);
        let box_zone = (e.a == bx && e.b == zone) || (e.a == zone && e.b == bx);
        if e.kind == PhysicsEventKind::CollisionEnter && box_ground {
            hit_ground = true;
            // The normal points towards side A.
            let towards_a = if e.a == bx { 1.0 } else { -1.0 };
            assert!(e.normal.y * towards_a > 0.9, "normal {:?}", e.normal);
            assert!(e.relative_velocity.y.abs() > 1.0, "impact speed {:?}", e.relative_velocity);
        }
        if e.kind == PhysicsEventKind::TriggerEnter && box_zone {
            enter_zone = true;
        }
        if e.kind == PhysicsEventKind::TriggerExit && box_zone {
            exit_zone = true;
        }
    }
    assert!(hit_ground);
    assert!(enter_zone);
    assert!(exit_zone);
    // One enter per collider pair.
    assert_eq!(ev.iter().filter(|e| e.kind == PhysicsEventKind::TriggerEnter).count(), 1);

    // Queries.
    let h = w.raycast(Vec2::new(0.0, 10.0), Vec2::new(0.0, -1.0), 100.0, ALL, false);
    assert!(h.hit && h.game_object == bx);
    assert!((h.point.y - 1.0).abs() < 0.05 && h.normal.y > 0.9);
    assert!((h.distance - 9.0).abs() < 0.05);
    let trig = w.raycast(Vec2::new(0.0, 10.0), Vec2::new(0.0, -1.0), 100.0, ALL, true);
    assert!(trig.hit && trig.game_object == zone);
    assert_eq!(w.raycast_all(Vec2::new(0.0, 10.0), Vec2::new(0.0, -1.0), 100.0, ALL, false).len(), 2); // box + ground
    assert!(!w.raycast(Vec2::new(20.5, 10.0), Vec2::new(0.0, -1.0), 5.0, ALL, false).hit);
    assert_eq!(w.overlap_point(Vec2::new(0.0, 0.5), ALL, false).len(), 1);
    assert_eq!(w.overlap_circle(Vec2::new(0.0, 0.5), 0.2, ALL, false).len(), 1);
    assert_eq!(w.overlap_box(Vec2::new(0.0, 0.0), Vec2::new(4.0, 4.0), 0.0, ALL, false).len(), 2);
    let cc = w.circle_cast(Vec2::new(-5.0, 0.5), 0.25, Vec2::new(1.0, 0.0), 20.0, ALL, false);
    assert!(cc.hit && cc.game_object == bx && (cc.distance - 4.25).abs() < 0.05, "{cc:?}");
    let bc = w.box_cast(Vec2::new(5.0, 0.5), Vec2::new(0.5, 0.5), 0.0, Vec2::new(-1.0, 0.0), 20.0, ALL, false);
    assert!(bc.hit && bc.game_object == bx && (bc.distance - 4.25).abs() < 0.05, "{bc:?}");

    // Velocity / impulse control.
    w.add_force(bx, Vec2::new(0.0, 5.0), ForceMode::Impulse);
    run(&mut w, &mut s, 1, None);
    let (v, _) = w.velocity(bx).expect("body");
    assert!(v.y > 3.0);
    assert!((w.mass(bx) - 1.0).abs() < 1e-3);
    w.shutdown();
    assert!(!w.active());
}

#[test]
fn gravity_scale_and_kinematic() {
    register_builtin_components();
    let mut s = Scene::new();
    ground(&mut s);
    let floater = boxed(&mut s, "Floater", Vec3::new(-5.0, 3.0, 0.0), 0);
    s.get_component_mut::<Rigidbody2D>(floater).expect("rb").gravity_scale = 0.0;
    let pusher = boxed(&mut s, "Pusher", Vec3::new(3.0, 0.5, 0.0), 0);
    s.get_component_mut::<Rigidbody2D>(pusher).expect("rb").body_type = 1; // kinematic
    let crate_ = boxed(&mut s, "Crate", Vec3::new(5.0, 0.5, 0.0), 0);

    let mut w = Physics2DWorld::new();
    w.begin_play(&s, Vec2::new(0.0, -9.81), &all_layers());
    run(&mut w, &mut s, 30, None);
    assert!((pos(&s, floater).y - 3.0).abs() < 1e-3);
    w.set_velocity(floater, Vec2::new(2.0, 0.0));
    run(&mut w, &mut s, 30, None);
    assert!((pos(&s, floater).x - -4.0).abs() < 0.05);

    // The kinematic pusher moves right and shoves the crate.
    for i in 1..=60 {
        w.move_position(pusher, Vec2::new(3.0 + i as f32 * 0.05, 0.5));
        run(&mut w, &mut s, 1, None);
    }
    assert!((pos(&s, pusher).x - 6.0).abs() < 0.05);
    println!("crate pushed to x {:.2}", pos(&s, crate_).x);
    assert!(pos(&s, crate_).x > 6.8);

    // Gravity change affects the whole world.
    w.set_gravity(Vec2::new(0.0, 9.81));
    run(&mut w, &mut s, 30, None);
    assert!(pos(&s, crate_).y > 0.8);

    // A move and a turn in the same step both apply: the kinematic body takes the pose, the dynamic one gets both
    // velocities.
    w.move_position(pusher, Vec2::new(-20.0, 5.0));
    w.move_rotation(pusher, 30.0);
    let at = pos(&s, floater);
    w.move_position(floater, Vec2::new(at.x + 0.1, at.y));
    w.move_rotation(floater, 10.0);
    let (lin, ang) = w.velocity(floater).expect("body");
    assert!((lin.x - 5.0).abs() < 0.01 && (ang - 500.0).abs() < 0.5, "{lin:?} {ang}");
    run(&mut w, &mut s, 1, None);
    assert!((pos(&s, pusher) - Vec3::new(-20.0, 5.0, 0.0)).length() < 1e-3, "{:?}", pos(&s, pusher));
    assert!((s.rotation(pusher).to_euler().z - 30.0).abs() < 0.1);
}

#[test]
fn layers() {
    register_builtin_components();
    let mut s = Scene::new();
    ground(&mut s);
    let a = boxed(&mut s, "A", Vec3::new(0.0, 3.0, 0.0), 1);
    let b = boxed(&mut s, "B", Vec3::new(0.0, 1.0, 0.0), 2);
    let mut m = all_layers();
    m[1] &= !(1 << 2);
    m[2] &= !(1 << 1);
    let mut w = Physics2DWorld::new();
    w.begin_play(&s, Vec2::new(0.0, -9.81), &m);
    run(&mut w, &mut s, 120, None);
    assert!(pos(&s, a).y < 0.6); // passed through B
    assert!(pos(&s, b).y < 0.6);
    // Layer-masked queries.
    assert_eq!(w.raycast(Vec2::new(0.0, 10.0), Vec2::new(0.0, -1.0), 100.0, 1 << 2, false).game_object, b);
    assert_ne!(w.raycast(Vec2::new(0.0, 10.0), Vec2::new(0.0, -1.0), 100.0, 1 << 0, false).game_object, a);
}

#[test]
fn joints_and_shapes() {
    register_builtin_components();
    let mut s = Scene::new();
    // Pendulum: hinge at the world point (0, 5), bob starts to the right.
    let bob = object(&mut s, "Bob", Vec3::new(2.0, 5.0, 0.0));
    let c = add::<CircleCollider2D>(&mut s, bob, "CircleCollider2D");
    get::<CircleCollider2D>(&mut s, c).radius = 0.2;
    s.add_component(bob, "Rigidbody2D");
    let hinge = add::<HingeJoint2D>(&mut s, bob, "HingeJoint2D");
    get::<HingeJoint2D>(&mut s, hinge).base.anchor = Vec2::new(-2.0, 0.0);

    // Two bodies on a distance joint, one fixed to the world with a FixedJoint2D.
    let holder = boxed(&mut s, "Holder", Vec3::new(10.0, 5.0, 0.0), 0);
    s.add_component(holder, "FixedJoint2D");
    let hanging = boxed(&mut s, "Hanging", Vec3::new(10.0, 3.0, 0.0), 0);
    let dj = add::<DistanceJoint2D>(&mut s, hanging, "DistanceJoint2D");
    get::<DistanceJoint2D>(&mut s, dj).base.connected_body = holder;

    // Capsule, polygon (triangle) and edge shapes.
    let edge = object(&mut s, "Edge", Vec3::new(-10.0, 0.0, 0.0));
    let ec = add::<EdgeCollider2D>(&mut s, edge, "EdgeCollider2D");
    get::<EdgeCollider2D>(&mut s, ec).points = json!([[-3, 0], [3, 0]]);
    let cap = object(&mut s, "Cap", Vec3::new(-11.0, 3.0, 0.0));
    s.add_component(cap, "CapsuleCollider2D");
    s.add_component(cap, "Rigidbody2D");
    let tri = object(&mut s, "Tri", Vec3::new(-9.0, 3.0, 0.0));
    let pc = add::<PolygonCollider2D>(&mut s, tri, "PolygonCollider2D");
    get::<PolygonCollider2D>(&mut s, pc).points = json!([[-0.5, 0.0], [0.5, 0.0], [0.0, 0.8]]);
    s.add_component(tri, "Rigidbody2D");

    let mut w = Physics2DWorld::new();
    w.begin_play(&s, Vec2::new(0.0, -9.81), &all_layers());
    let (mut max_dev, mut min_y) = (0.0f32, 5.0f32);
    for _ in 0..120 {
        run(&mut w, &mut s, 1, None);
        let p = pos(&s, bob);
        min_y = min_y.min(p.y);
        max_dev = max_dev.max(((p.x * p.x + (p.y - 5.0) * (p.y - 5.0)).sqrt() - 2.0).abs());
    }
    let bp = pos(&s, bob);
    println!("pendulum at ({:.2}, {:.2}), max radius deviation {max_dev:.3}", bp.x, bp.y);
    assert!(min_y < 3.05); // it swung through the bottom of its arc
    assert!(bp.x < -1.0); // ...and up the other side
    assert!(max_dev < 0.05); // on its circle

    assert!((pos(&s, holder).y - 5.0).abs() < 0.02);
    let hp = pos(&s, hanging);
    assert!((((hp.x - 10.0).powi(2) + (hp.y - 5.0).powi(2)).sqrt() - 2.0).abs() < 0.05);

    println!("capsule y {:.2}, triangle y {:.2}", pos(&s, cap).y, pos(&s, tri).y);
    assert!((pos(&s, cap).y - 0.5).abs() < 0.06); // default capsule 0.5 x 1
    assert!((pos(&s, tri).y - 0.0).abs() < 0.06); // the triangle's base rests on the edge
}

#[test]
fn effectors() {
    register_builtin_components();
    let mut s = Scene::new();
    ground(&mut s);
    let small = Vec3::new(0.5, 0.5, 1.0);
    // Updraft: an area effector pushing up harder than gravity.
    let fan = object(&mut s, "Fan", Vec3::new(0.0, 3.0, 0.0));
    let fc = add::<BoxCollider2D>(&mut s, fan, "BoxCollider2D");
    {
        let fc = get::<BoxCollider2D>(&mut s, fc);
        fc.size = Vec2::new(2.0, 6.0);
        fc.base.is_trigger = true;
        fc.base.used_by_effector = true;
    }
    let area = s.add_component(fan, "AreaEffector2D").expect("registered");
    {
        let area = get::<zengine_scene::components::AreaEffector2D>(&mut s, area);
        area.force_angle = 90.0;
        area.force_magnitude = 30.0;
    }
    let leaf = boxed(&mut s, "Leaf", Vec3::new(0.0, 1.0, 0.0), 0);
    s.transform_mut(leaf).local_scale = small;

    // One-way platform: a body below jumps through, a body above lands on it.
    let plat = object(&mut s, "Platform", Vec3::new(10.0, 2.0, 0.0));
    let pc = add::<BoxCollider2D>(&mut s, plat, "BoxCollider2D");
    {
        let pc = get::<BoxCollider2D>(&mut s, pc);
        pc.size = Vec2::new(4.0, 0.2);
        pc.base.used_by_effector = true;
    }
    s.add_component(plat, "PlatformEffector2D");
    let jumper = boxed(&mut s, "Jumper", Vec3::new(10.0, 0.5, 0.0), 0);
    s.transform_mut(jumper).local_scale = small;
    let lander = boxed(&mut s, "Lander", Vec3::new(11.0, 4.0, 0.0), 0);
    s.transform_mut(lander).local_scale = small;

    // Conveyor: a surface effector carries the crate.
    let belt = object(&mut s, "Belt", Vec3::new(-10.0, 0.25, 0.0));
    let bc = add::<BoxCollider2D>(&mut s, belt, "BoxCollider2D");
    {
        let bc = get::<BoxCollider2D>(&mut s, bc);
        bc.size = Vec2::new(10.0, 0.5);
        bc.base.used_by_effector = true;
    }
    let se = add::<SurfaceEffector2D>(&mut s, belt, "SurfaceEffector2D");
    get::<SurfaceEffector2D>(&mut s, se).speed = 3.0;
    let parcel = boxed(&mut s, "Parcel", Vec3::new(-12.0, 1.0, 0.0), 0);
    s.transform_mut(parcel).local_scale = small;

    // Water: a buoyancy effector keeps a light box afloat.
    let water = object(&mut s, "Water", Vec3::new(20.0, 2.0, 0.0));
    let wc = add::<BoxCollider2D>(&mut s, water, "BoxCollider2D");
    {
        let wc = get::<BoxCollider2D>(&mut s, wc);
        wc.size = Vec2::new(4.0, 4.0);
        wc.base.is_trigger = true;
        wc.base.used_by_effector = true;
    }
    let be = add::<BuoyancyEffector2D>(&mut s, water, "BuoyancyEffector2D");
    get::<BuoyancyEffector2D>(&mut s, be).surface_level = 1.5;
    let buoy = boxed(&mut s, "Buoy", Vec3::new(20.0, 5.0, 0.0), 0);
    s.transform_mut(buoy).local_scale = small;
    s.get_component_mut::<Rigidbody2D>(buoy).expect("rb").mass = 0.25; // density 1, half the water's

    let mut w = Physics2DWorld::new();
    w.begin_play(&s, Vec2::new(0.0, -9.81), &all_layers());
    run(&mut w, &mut s, 5, None);
    w.set_velocity(jumper, Vec2::new(0.0, 9.0));
    run(&mut w, &mut s, 115, None);
    println!(
        "leaf y {:.2}, jumper y {:.2}, lander y {:.2}, parcel x {:.2}, buoy y {:.2}",
        pos(&s, leaf).y,
        pos(&s, jumper).y,
        pos(&s, lander).y,
        pos(&s, parcel).x,
        pos(&s, buoy).y
    );
    assert!(pos(&s, leaf).y > 2.0);
    assert!((pos(&s, lander).y - 2.35).abs() < 0.08); // standing on the platform
    assert!(pos(&s, jumper).y > 2.1); // came up through it and landed on top
    assert!(pos(&s, parcel).x > -10.0);
    run(&mut w, &mut s, 900, None); // let the bobbing die down
    let by = pos(&s, buoy).y;
    println!("buoy settled at y {by:.2}");
    assert!((by - 3.5).abs() < 0.15); // half submerged: density 1 in water of density 2, surface at y 3.5
}

// ---- beyond the C++ smoke test: compound bodies, scene-side changes, the other joints and effectors -----------

#[test]
fn compound_bodies_and_scene_changes() {
    register_builtin_components();
    let mut s = Scene::new();
    let ground_go = ground(&mut s);
    // A body with a child collider (no Rigidbody2D of its own): one compound body.
    let parent = boxed(&mut s, "Parent", Vec3::new(0.0, 3.0, 0.0), 0);
    let child = s.create("Child", Some(parent));
    s.transform_mut(child).local_position = Vec3::new(1.5, 0.0, 0.0);
    s.add_component(child, "CircleCollider2D");
    // A box to teleport, and one above a piece of ground that will shrink.
    let jumper = boxed(&mut s, "Teleported", Vec3::new(-8.0, 0.5, 0.0), 0);
    let faller = boxed(&mut s, "Faller", Vec3::new(8.0, 0.5, 0.0), 0);

    let mut w = Physics2DWorld::new();
    w.begin_play(&s, Vec2::new(0.0, -9.81), &all_layers());
    // Queries work before the first step.
    assert_eq!(w.raycast(Vec2::new(1.5, 10.0), Vec2::new(0.0, -1.0), 100.0, ALL, false).game_object, child);
    run(&mut w, &mut s, 120, None);
    // The child rides on the parent's body; both rest on the ground (circle radius 0.5 and box half 0.5).
    assert!((pos(&s, parent).y - 0.5).abs() < 0.05, "parent at {:?}", pos(&s, parent));
    assert!((pos(&s, child).y - 0.5).abs() < 0.05, "child at {:?}", pos(&s, child));
    assert!((w.mass(parent) - 1.0).abs() < 1e-3); // the Rigidbody2D's mass, spread over both shapes
    assert_eq!(w.mass(child), 0.0); // no body of its own
    assert_eq!(w.raycast(Vec2::new(1.5, 10.0), Vec2::new(0.0, -1.0), 100.0, ALL, false).game_object, child);
    assert_eq!(w.raycast(Vec2::new(0.0, 10.0), Vec2::new(0.0, -1.0), 100.0, ALL, false).game_object, parent);

    // A transform moved by a script teleports the body.
    s.set_position(jumper, Vec3::new(-8.0, 6.0, 0.0));
    run(&mut w, &mut s, 1, None);
    assert!(pos(&s, jumper).y > 5.9);
    run(&mut w, &mut s, 120, None);
    assert!((pos(&s, jumper).y - 0.5).abs() < 0.05);

    // A changed collider is rebuilt: the ground shrinks to the middle and the far box falls.
    let gc = s.find_component::<BoxCollider2D>(ground_go).expect("collider");
    get::<BoxCollider2D>(&mut s, gc).size = Vec2::new(4.0, 1.0);
    run(&mut w, &mut s, 60, None);
    assert!(pos(&s, faller).y < -2.0);
    assert!((pos(&s, parent).y - 0.5).abs() < 0.05);

    // A disabled Rigidbody2D leaves a static body for its colliders.
    let rb = s.find_component::<Rigidbody2D>(parent).expect("rb");
    s.component_mut(rb).expect("rb").enabled = false;
    run(&mut w, &mut s, 1, None);
    assert!(!w.is_awake(parent));
    w.set_gravity(Vec2::new(0.0, 9.81));
    run(&mut w, &mut s, 30, None);
    assert!((pos(&s, parent).y - 0.5).abs() < 0.05, "static now");
}

#[test]
fn other_joints() {
    register_builtin_components();
    let mut s = Scene::new();
    // Slider along +X with a motor and a limit, no gravity.
    let slider = boxed(&mut s, "Slider", Vec3::new(0.0, 0.0, 0.0), 0);
    let sj = s.add_component(slider, "SliderJoint2D").expect("registered");
    {
        let sj = get::<SliderJoint2D>(&mut s, sj);
        sj.use_motor = true;
        sj.motor_speed = 2.0;
        sj.use_limits = true;
        sj.upper_translation = 1.0;
    }
    // A static chassis holding a motorized wheel on a vertical suspension 1 below it.
    let chassis = boxed(&mut s, "Chassis", Vec3::new(10.0, 0.0, 0.0), 0);
    s.get_component_mut::<Rigidbody2D>(chassis).expect("rb").body_type = 2;
    let wheel = object(&mut s, "Wheel", Vec3::new(10.0, -1.0, 0.0));
    s.add_component(wheel, "CircleCollider2D");
    s.add_component(wheel, "Rigidbody2D");
    let wj = s.add_component(chassis, "WheelJoint2D").expect("registered");
    {
        let wj = get::<WheelJoint2D>(&mut s, wj);
        wj.base.connected_body = wheel;
        wj.base.anchor = Vec2::new(0.0, -1.0);
        wj.use_motor = true;
        wj.motor_speed = 180.0;
    }
    // Weight on a spring (rest length 1, 1 Hz) hanging from the world point (20, 0).
    let weight = object(&mut s, "Weight", Vec3::new(20.0, -1.0, 0.0));
    s.add_component(weight, "CircleCollider2D");
    s.add_component(weight, "Rigidbody2D");
    let spj = s.add_component(weight, "SpringJoint2D").expect("registered");
    {
        let spj = get::<SpringJoint2D>(&mut s, spj);
        spj.base.anchor = Vec2::new(0.0, 1.0);
        spj.distance = 1.0;
    }

    let mut w = Physics2DWorld::new();
    w.begin_play(&s, Vec2::new(0.0, 0.0), &all_layers());
    run(&mut w, &mut s, 60, None);
    let p = pos(&s, slider);
    // Like Box2D the translation is the connected body's (here the world's) relative to the owner's, so a positive
    // motor drives the owner along -X until the upper limit (translation 1, i.e. x = -1) stops it.
    assert!((p.x - -1.0).abs() < 0.05 && p.y.abs() < 1e-3, "slider at {p:?}");
    let (_, spin) = w.velocity(wheel).expect("body");
    assert!((spin.abs() - 180.0).abs() < 5.0, "wheel spins at {spin}");

    w.set_gravity(Vec2::new(0.0, -9.81));
    run(&mut w, &mut s, 600, None);
    // The spring stretches by g / omega^2 (mass-normalized, like Box2D's hertz / damping ratio).
    let omega = std::f32::consts::TAU;
    let length = -(pos(&s, weight).y + 1.0); // from the anchor on the weight (1 above its center) to the world point
    assert!((length - (1.0 + 9.81 / (omega * omega))).abs() < 0.05, "spring length {length}");
    // The wheel's suspension (2 Hz) sags by g / omega^2 too, and stays on its axis.
    let sag = -1.0 - pos(&s, wheel).y;
    let omega2 = 2.0 * std::f32::consts::TAU;
    assert!((sag - 9.81 / (omega2 * omega2)).abs() < 0.03, "wheel sag {sag}");
    assert!((pos(&s, wheel).x - 10.0).abs() < 1e-3);
}

#[test]
fn point_effector_and_compound_trigger() {
    register_builtin_components();
    let mut s = Scene::new();
    // An attracting point effector, no gravity.
    let well = object(&mut s, "Well", Vec3::new(0.0, 0.0, 0.0));
    let c = add::<CircleCollider2D>(&mut s, well, "CircleCollider2D");
    {
        let c = get::<CircleCollider2D>(&mut s, c);
        c.radius = 5.0;
        c.base.is_trigger = true;
        c.base.used_by_effector = true;
    }
    s.add_component(well, "PointEffector2D");
    let probe = boxed(&mut s, "Probe", Vec3::new(3.0, 0.0, 0.0), 0);
    // A concave (L-shaped, so several shapes) trigger that a box falls through: one enter, one exit.
    let gate = object(&mut s, "Gate", Vec3::new(20.0, 0.0, 0.0));
    let gc = add::<PolygonCollider2D>(&mut s, gate, "PolygonCollider2D");
    {
        let gc = get::<PolygonCollider2D>(&mut s, gc);
        gc.points = json!([[-2, -1], [2, -1], [2, 0], [0, 0], [0, 1], [-2, 1]]);
        gc.base.is_trigger = true;
    }
    let drop = boxed(&mut s, "Drop", Vec3::new(20.0, 3.0, 0.0), 0);
    s.transform_mut(drop).local_scale = Vec3::new(3.0, 0.5, 1.0);

    let mut w = Physics2DWorld::new();
    w.begin_play(&s, Vec2::new(0.0, 0.0), &all_layers());
    run(&mut w, &mut s, 30, None);
    assert!(pos(&s, probe).x < 2.9, "pulled towards the well: {:?}", pos(&s, probe));
    w.set_gravity(Vec2::new(0.0, -9.81));
    let mut ev = Vec::new();
    run(&mut w, &mut s, 90, Some(&mut ev));
    assert!(pos(&s, drop).y < -3.0);
    let count = |k| ev.iter().filter(|e| e.kind == k && e.a == gate && e.b == drop).count();
    assert_eq!((count(PhysicsEventKind::TriggerEnter), count(PhysicsEventKind::TriggerExit)), (1, 1));
}

#[test]
fn stay_events_casts_bounds_closest_point_ignore_and_constraints() {
    register_builtin_components();
    let mut s = Scene::new();
    let floor = ground(&mut s);

    // Two resting boxes: one dynamic on the floor (produces CollisionStay), one inside a trigger (TriggerStay).
    let box_a = boxed(&mut s, "BoxA", Vec3::new(0.0, 0.6, 0.0), 0);
    let zone = object(&mut s, "Zone", Vec3::new(5.0, 0.5, 0.0));
    let zc = add::<BoxCollider2D>(&mut s, zone, "BoxCollider2D");
    {
        let z = get::<BoxCollider2D>(&mut s, zc);
        z.size = Vec2::new(3.0, 3.0);
        z.base.is_trigger = true;
    }
    let inside = boxed(&mut s, "Inside", Vec3::new(5.0, 0.5, 0.0), 0);
    s.get_component_mut::<Rigidbody2D>(inside).unwrap().gravity_scale = 0.0;

    // Two aligned boxes along +X for CircleCastAll / BoxCastAll / Collider2D.Cast.
    let target1 = object(&mut s, "Target1", Vec3::new(15.0, 5.0, 0.0));
    let tc1 = add::<BoxCollider2D>(&mut s, target1, "BoxCollider2D");
    let target2 = object(&mut s, "Target2", Vec3::new(18.0, 5.0, 0.0));
    let _tc2 = add::<BoxCollider2D>(&mut s, target2, "BoxCollider2D");

    // A body with FreezePositionX + FreezeRotation constraints.
    let frozen = boxed(&mut s, "FrozenX", Vec3::new(-6.0, 3.0, 0.0), 0);
    {
        let rb = s.get_component_mut::<Rigidbody2D>(frozen).unwrap();
        rb.constraints = 1 | 4; // FreezePositionX | FreezeRotation
        rb.interpolation = 1; // Interpolate
    }

    // Two bodies on layers 4 and 5 to test IgnoreLayerCollision & IgnoreCollision.
    let l4 = boxed(&mut s, "Layer4", Vec3::new(-12.0, 3.0, 0.0), 0);
    s.get_mut(l4).unwrap().layer = 4;
    let l5 = object(&mut s, "Layer5Floor", Vec3::new(-12.0, 1.5, 0.0));
    s.get_mut(l5).unwrap().layer = 5;
    let l5c = add::<BoxCollider2D>(&mut s, l5, "BoxCollider2D");
    get::<BoxCollider2D>(&mut s, l5c).size = Vec2::new(4.0, 1.0);

    let mut w = Physics2DWorld::new();
    w.begin_play(&s, Vec2::new(0.0, -9.81), &all_layers());
    assert_eq!(w.get_ignore_layer_collision(4, 5), Some(false));
    w.ignore_layer_collision(4, 5, true);
    assert_eq!(w.get_ignore_layer_collision(4, 5), Some(true));
    assert_eq!(w.get_layer_collision_mask(4).unwrap() & (1 << 5), 0);

    // Multi-hit CircleCastAll & BoxCastAll along +X through Target1 and Target2.
    let c_hits = w.circle_cast_all(Vec2::new(12.0, 5.0), 0.4, Vec2::new(1.0, 0.0), 10.0, ALL, false);
    let hit_gos: Vec<_> = c_hits.iter().map(|h| h.game_object).collect();
    assert!(hit_gos.contains(&target1) && hit_gos.contains(&target2), "CircleCastAll hits: {hit_gos:?}");

    let b_hits = w.box_cast_all(Vec2::new(12.0, 5.0), Vec2::new(0.5, 0.5), 0.0, Vec2::new(1.0, 0.0), 10.0, ALL, false);
    assert!(b_hits.len() >= 2, "BoxCastAll hits: {}", b_hits.len());

    // Collider2D.Cast from Target1 towards Target2.
    let cast_hits = w.collider_cast(tc1, Vec2::new(1.0, 0.0), 10.0, ALL, false, true);
    assert!(cast_hits.iter().any(|h| h.game_object == target2), "Collider2D.Cast hits Target2: {cast_hits:?}");

    // Collider bounds & ClosestPoint.
    let (mn, mx) = w.collider_bounds(&s, tc1).expect("bounds");
    assert!((mn.x - 14.5).abs() < 0.05 && (mx.x - 15.5).abs() < 0.05);
    let cp = w.closest_point(&s, tc1, Vec2::new(17.0, 5.0));
    assert!((cp.x - 15.5).abs() < 0.05 && (cp.y - 5.0).abs() < 0.05, "{cp:?}");

    // Push frozen body sideways; X must remain locked while Y falls under gravity.
    w.set_velocity(frozen, Vec2::new(10.0, 0.0));
    let mut ev = Vec::new();
    run(&mut w, &mut s, 60, Some(&mut ev));

    assert!(
        ev.iter().any(|e| e.kind == PhysicsEventKind::CollisionStay
            && (e.a == box_a || e.b == box_a)
            && (e.a == floor || e.b == floor)),
        "expected CollisionStay between BoxA and floor"
    );
    assert!(
        ev.iter().any(|e| e.kind == PhysicsEventKind::TriggerStay
            && ((e.a == zone && e.b == inside) || (e.b == zone && e.a == inside))),
        "expected TriggerStay between Zone and Inside"
    );
    assert!((pos(&s, frozen).x - (-6.0)).abs() < 0.05, "FreezePositionX violated: {:?}", pos(&s, frozen));
    assert!(pos(&s, frozen).y < 2.5, "Y must still fall: {:?}", pos(&s, frozen));
    assert!(pos(&s, l4).y < 1.0, "Layer4 must fall through ignored Layer5 (top y=2.0): {:?}", pos(&s, l4));

    // Interpolation blends smoothly without NaN.
    w.interpolate(&mut s, 0.5, 1.0 / 60.0);
    assert!(pos(&s, frozen).y.is_finite());
}

#[test]
fn collider_exclude_and_include_layers() {
    register_builtin_components();
    let mut s = Scene::new();

    // Layer 1 = ship hull (dynamic boxes), Layer 2 = walls/floors.
    // Floor A (layer 2) excludes layer 1; Floor B (layer 2) does not.
    let hull_a = boxed(&mut s, "HullA", Vec3::new(0.0, 2.5, 0.0), 0);
    s.get_mut(hull_a).unwrap().layer = 1;
    let floor_a = object(&mut s, "FloorA", Vec3::new(0.0, 0.0, 0.0));
    s.get_mut(floor_a).unwrap().layer = 2;
    let fa_col = add::<BoxCollider2D>(&mut s, floor_a, "BoxCollider2D");
    {
        let c = get::<BoxCollider2D>(&mut s, fa_col);
        c.size = Vec2::new(4.0, 1.0);
        c.base.exclude_layers = 1 << 1;
    }

    let hull_b = boxed(&mut s, "HullB", Vec3::new(10.0, 2.5, 0.0), 0);
    s.get_mut(hull_b).unwrap().layer = 1;
    let floor_b = object(&mut s, "FloorB", Vec3::new(10.0, 0.0, 0.0));
    s.get_mut(floor_b).unwrap().layer = 2;
    let fb_col = add::<BoxCollider2D>(&mut s, floor_b, "BoxCollider2D");
    get::<BoxCollider2D>(&mut s, fb_col).size = Vec2::new(4.0, 1.0);

    // Layers 3 and 4 are ignored in the matrix, but Pair C opts back in via include_layers,
    // while Pair D sets both include_layers and exclude_layers (exclude wins).
    let box_c = boxed(&mut s, "BoxC", Vec3::new(20.0, 2.5, 0.0), 0);
    s.get_mut(box_c).unwrap().layer = 3;
    s.get_component_mut::<BoxCollider2D>(box_c).unwrap().base.include_layers = 1 << 4;
    let floor_c = object(&mut s, "FloorC", Vec3::new(20.0, 0.0, 0.0));
    s.get_mut(floor_c).unwrap().layer = 4;
    let fc_col = add::<BoxCollider2D>(&mut s, floor_c, "BoxCollider2D");
    {
        let c = get::<BoxCollider2D>(&mut s, fc_col);
        c.size = Vec2::new(4.0, 1.0);
        c.base.include_layers = 1 << 3;
    }

    let box_d = boxed(&mut s, "BoxD", Vec3::new(30.0, 2.5, 0.0), 0);
    s.get_mut(box_d).unwrap().layer = 3;
    {
        let b = &mut s.get_component_mut::<BoxCollider2D>(box_d).unwrap().base;
        b.include_layers = 1 << 4;
        b.exclude_layers = 1 << 4; // exclude beats include
    }
    let floor_d = object(&mut s, "FloorD", Vec3::new(30.0, 0.0, 0.0));
    s.get_mut(floor_d).unwrap().layer = 4;
    let fd_col = add::<BoxCollider2D>(&mut s, floor_d, "BoxCollider2D");
    {
        let c = get::<BoxCollider2D>(&mut s, fd_col);
        c.size = Vec2::new(4.0, 1.0);
        c.base.include_layers = 1 << 3;
    }

    let mut matrix = all_layers();
    matrix[3] &= !(1u32 << 4);
    matrix[4] &= !(1u32 << 3);

    let mut w = Physics2DWorld::new();
    w.begin_play(&s, Vec2::new(0.0, -9.81), &matrix);
    // Changing an unrelated layer pair in the matrix must preserve per-collider overrides.
    w.ignore_layer_collision(8, 9, true);

    run(&mut w, &mut s, 60, None);

    assert!(pos(&s, hull_a).y < -0.5, "HullA must fall through excluded FloorA: {:?}", pos(&s, hull_a));
    assert!(pos(&s, hull_b).y > 0.8, "HullB must land on non-excluded FloorB: {:?}", pos(&s, hull_b));
    assert!(pos(&s, box_c).y > 0.8, "BoxC must land on included FloorC: {:?}", pos(&s, box_c));
    assert!(pos(&s, box_d).y < -0.5, "BoxD must fall through when exclude overrides include: {:?}", pos(&s, box_d));

    // Runtime mutation: excluding layer 1 on FloorB lets resting HullB fall through.
    get::<BoxCollider2D>(&mut s, fb_col).base.exclude_layers = 1 << 1;
    run(&mut w, &mut s, 60, None);
    assert!(pos(&s, hull_b).y < -0.5, "HullB must fall after runtime exclude_layers update: {:?}", pos(&s, hull_b));
}

#[test]
fn swept_casts_are_sorted_and_not_limited_by_stack_or_iteration_count() {
    register_builtin_components();
    for count in [32, 33, 100, 300] {
        let mut scene = Scene::new();
        for i in (0..count).rev() {
            let go = object(&mut scene, "Target", Vec3::new(2. + i as f32 * 2., 0., 0.));
            add::<BoxCollider2D>(&mut scene, go, "BoxCollider2D");
        }
        let mut w = Physics2DWorld::new();
        w.begin_play(&scene, Vec2::new(0., 0.), &all_layers());
        let dir = Vec2::new(1., 0.);
        let first = w.circle_cast(Vec2::new(0., 0.), 0.2, dir, 1000., ALL, false);
        let all = w.circle_cast_all(Vec2::new(0., 0.), 0.2, dir, 1000., ALL, false);
        assert_eq!(all.len(), count);
        assert_eq!(first.collider, all[0].collider);
        assert!((first.distance - all[0].distance).abs() < 0.001);
        assert!(all.array_windows().all(|[a, b]| a.distance < b.distance));
        assert!(w.circle_cast_all(Vec2::new(0., 0.), 0.2, dir, 1000., 0, false).is_empty());
    }
}

#[test]
fn stats_follow_sleep_wake_and_removal_even_when_polled_twice() {
    register_builtin_components();
    let mut scene = Scene::new();
    let go = object(&mut scene, "Body", Vec3::ZERO);
    add::<Rigidbody2D>(&mut scene, go, "Rigidbody2D");
    add::<BoxCollider2D>(&mut scene, go, "BoxCollider2D");
    let mut world = Physics2DWorld::new();
    world.begin_play(&scene, Vec2::new(0., 0.), &all_layers());
    for awake in [false, true] {
        world.set_awake(go, awake);
        for _ in 0..2 {
            assert_eq!(world.stats().active_bodies, u32::from(awake));
            assert_eq!(world.stats().sleeping_bodies, u32::from(!awake));
        }
    }
    scene.destroy_immediate(go);
    world.step(&mut scene, 0.02, &mut Vec::new());
    assert_eq!(world.stats().colliders, 0);
}
