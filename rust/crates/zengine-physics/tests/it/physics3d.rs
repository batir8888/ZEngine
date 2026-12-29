//! 3D physics (port of tests/smoke_physics.cpp): layers, queries, character controller, joints, mesh colliders,
//! terrain, events, pending forces and deactivation. Tolerances are those of the C++ test unless noted.

use zengine_assets::AssetDatabase;
use zengine_core::ObjectId;
use zengine_math::{Quat, Vec3};
use zengine_physics::{
    COLLISION_BELOW, COLLISION_SIDES, ForceMode, PhysicsEvent, PhysicsEventKind, PhysicsWorld, QueryShape,
};
use zengine_scene::Scene;
use zengine_scene::components::{
    BoxCollider, FixedJoint, HingeJoint, MeshCollider, MeshRenderer, Rigidbody, SphereCollider, SpringJoint, Terrain,
    register_builtin_components,
};

fn near(a: f32, b: f32, eps: f32) -> bool {
    (a - b).abs() < eps
}

fn setup() -> (Scene, AssetDatabase) {
    register_builtin_components();
    (Scene::new(), AssetDatabase::new())
}

fn ground(s: &mut Scene, y: f32) -> ObjectId {
    let g = s.create("Ground", None);
    s.transform_mut(g).local_position = Vec3::new(0.0, y - 0.5, 0.0);
    let b = s.add_component(g, "BoxCollider").unwrap();
    s.get_as_mut::<BoxCollider>(b).unwrap().size = Vec3::new(40.0, 1.0, 40.0);
    g
}

fn ball(s: &mut Scene, name: &str, p: Vec3, layer: i32) -> ObjectId {
    let g = s.create(name, None);
    s.transform_mut(g).local_position = p;
    s.get_mut(g).unwrap().layer = layer;
    s.add_component(g, "SphereCollider");
    s.add_component(g, "Rigidbody");
    g
}

fn boxed(s: &mut Scene, name: &str, p: Vec3, size: Vec3, trigger: bool) -> ObjectId {
    let g = s.create(name, None);
    s.transform_mut(g).local_position = p;
    let b = s.add_component(g, "BoxCollider").unwrap();
    let bc = s.get_as_mut::<BoxCollider>(b).unwrap();
    bc.size = size;
    bc.base.is_trigger = trigger;
    g
}

fn run(w: &mut PhysicsWorld, db: &mut AssetDatabase, s: &mut Scene, steps: usize) -> Vec<PhysicsEvent> {
    let mut all = Vec::new();
    for _ in 0..steps {
        w.step(db, s, 1.0 / 60.0, &mut all);
    }
    all
}

fn count(all: &[PhysicsEvent], k: PhysicsEventKind, a: ObjectId, b: ObjectId) -> usize {
    all.iter().filter(|e| e.kind == k && ((e.a == a && e.b == b) || (e.a == b && e.b == a))).count()
}

#[test]
fn layers() {
    let (mut s, mut db) = setup();
    ground(&mut s, 0.0);
    let a = ball(&mut s, "A", Vec3::new(0.0, 3.0, 0.0), 1);
    let b = ball(&mut s, "B", Vec3::new(0.0, 1.2, 0.0), 2); // directly below A
    // Layers 1 and 2 ignore each other, both collide with the ground (layer 0).
    let mut w = PhysicsWorld::new();
    let mut m = [u32::MAX; 32];
    m[1] &= !(1 << 2);
    m[2] &= !(1 << 1);
    w.set_collision_matrix(&m);
    w.initialize(&mut db, &mut s);
    run(&mut w, &mut db, &mut s, 120);
    // A fell through B and rests on the ground next to / below it (both near y = 0.5).
    assert!(s.position(a).y < 0.7 && s.position(a).y > 0.3);
    assert!(s.position(b).y < 0.7);

    // With the default matrix, A stays on top of B.
    let mut s2 = Scene::new();
    ground(&mut s2, 0.0);
    let a2 = ball(&mut s2, "A", Vec3::new(0.0, 3.0, 0.0), 1);
    let b2 = ball(&mut s2, "B", Vec3::new(0.0, 1.2, 0.0), 2);
    let mut w2 = PhysicsWorld::new();
    w2.initialize(&mut db, &mut s2);
    run(&mut w2, &mut db, &mut s2, 120);
    assert!(s2.position(a2).y > 0.7 || s2.position(b2).y > 0.7);
}

#[test]
fn queries() {
    let (mut s, mut db) = setup();
    ground(&mut s, 0.0);
    let bx = boxed(&mut s, "Box", Vec3::new(5.0, 1.0, 0.0), Vec3::new(2.0, 2.0, 2.0), false);
    s.get_mut(bx).unwrap().layer = 3;
    let trig = boxed(&mut s, "Trigger", Vec3::new(-5.0, 1.0, 0.0), Vec3::ONE, true);

    let mut w = PhysicsWorld::new();
    w.initialize(&mut db, &mut s);
    run(&mut w, &mut db, &mut s, 1);

    let x = Vec3::new(1.0, 0.0, 0.0);
    assert!(w.raycast(Vec3::new(0.0, 5.0, 0.0), Vec3::new(5.0, -5.0, 0.0), 100.0, -1, false).is_some());
    // Within reach there is only a trigger.
    assert!(w.raycast(Vec3::new(-10.0, 1.0, 0.0), x, 8.0, -1, false).is_none());
    assert_eq!(w.raycast(Vec3::new(-10.0, 1.0, 0.0), x, 8.0, -1, true).map(|h| h.object), Some(trig));
    // Layer masks.
    assert_eq!(w.raycast(Vec3::new(0.0, 1.0, 0.0), x, 100.0, 1 << 3, false).map(|h| h.object), Some(bx));
    assert!(w.raycast(Vec3::new(0.0, 1.0, 0.0), x, 100.0, 1 << 0, false).is_none());
    let h = w.raycast(Vec3::new(0.0, 1.0, 0.0), x, 100.0, -1, false).unwrap();
    assert!(near(h.distance, 4.0, 0.05), "{h:?}");

    // Sphere cast: radius 0.4 along +x hits the box face at x = 4 -> centre stops at 3.6.
    let h = w.sphere_cast(Vec3::new(0.0, 1.0, 0.0), x, 0.4, 100.0, -1, false).unwrap();
    assert!(near(h.distance, 3.6, 0.1) && h.object == bx, "{h:?}");

    assert_eq!(w.overlap_sphere(Vec3::new(5.0, 1.0, 0.0), 0.5, -1, false), vec![bx]);
    assert!(w.overlap_sphere(Vec3::new(-5.0, 1.0, 0.0), 0.5, -1, false).is_empty());
    assert_eq!(w.overlap_sphere(Vec3::new(-5.0, 1.0, 0.0), 0.5, -1, true).len(), 1);
    let half = Vec3::new(3.0, 3.0, 3.0);
    assert!(!w.overlap_box(Vec3::new(5.0, 1.0, 0.0), half, Quat::IDENTITY, -1, false).is_empty());
    // Only the ground (layer 0).
    assert_eq!(w.overlap_box(Vec3::new(5.0, 1.0, 0.0), half, Quat::IDENTITY, 1 << 0, false).len(), 1);
    w.shutdown();

    // Sweeps of boxes/capsules, "all hits" queries and capsule overlaps (FR-PHY-02).
    let bx2 = boxed(&mut s, "Box2", Vec3::new(10.0, 1.0, 0.0), Vec3::new(2.0, 2.0, 2.0), false);
    w.initialize(&mut db, &mut s);
    run(&mut w, &mut db, &mut s, 1);

    let o = Vec3::new(0.0, 1.0, 0.0);
    let hits = w.cast_all(o, &QueryShape::Ray, x, 100.0, -1, false);
    assert_eq!(hits.len(), 2);
    assert!(hits[0].object == bx && near(hits[0].distance, 4.0, 0.05));
    assert!(hits[1].object == bx2 && near(hits[1].distance, 9.0, 0.05));
    assert_eq!(w.cast_all(o, &QueryShape::Ray, x, 6.0, -1, false).len(), 1); // max distance clips the second box
    let hits = w.cast_all(o, &QueryShape::Ray, x, 100.0, 1 << 0, false); // layer 3 box skipped
    assert!(hits.len() == 1 && hits[0].object == bx2);

    let mut cube = QueryShape::Box { half_extents: Vec3::new(0.3, 0.3, 0.3), rotation: Quat::IDENTITY };
    let h = w.cast(o, &cube, x, 100.0, -1, false).unwrap();
    assert!(h.object == bx && near(h.distance, 3.7, 0.1), "{h:?}");
    // Rotated: the corner leads, reaching the face sooner.
    cube = QueryShape::Box { half_extents: Vec3::new(0.3, 0.3, 0.3), rotation: Quat::euler(Vec3::new(0.0, 45.0, 0.0)) };
    let h = w.cast(o, &cube, x, 100.0, -1, false).unwrap();
    assert!(near(h.distance, 4.0 - 0.3 * std::f32::consts::SQRT_2, 0.1), "{h:?}");

    let capsule = QueryShape::Capsule { p1: Vec3::new(0.0, -0.4, 0.0), p2: Vec3::new(0.0, 0.4, 0.0), radius: 0.3 };
    let h = w.cast(o, &capsule, x, 100.0, -1, false).unwrap();
    assert!(h.object == bx && near(h.distance, 3.7, 0.1), "{h:?}");
    assert_eq!(w.cast_all(o, &capsule, x, 100.0, -1, false).len(), 2);
    assert_eq!(w.overlap(Vec3::new(5.0, 1.0, 0.0), &capsule, -1, false), vec![bx]);
    assert!(w.overlap(Vec3::new(7.5, 1.0, 0.0), &capsule, -1, false).is_empty());
}

#[test]
fn character() {
    let (mut s, mut db) = setup();
    ground(&mut s, 0.0);
    // A wall and a small step.
    boxed(&mut s, "Wall", Vec3::new(3.0, 1.0, 0.0), Vec3::new(1.0, 2.0, 4.0), false);
    boxed(&mut s, "Step", Vec3::new(-2.0, 0.1, 0.0), Vec3::new(2.0, 0.2, 4.0), false);
    let hero = s.create("Hero", None);
    s.transform_mut(hero).local_position = Vec3::new(0.0, 1.0, 0.0);
    s.add_component(hero, "CharacterController");

    let mut w = PhysicsWorld::new();
    w.initialize(&mut db, &mut s);
    run(&mut w, &mut db, &mut s, 1);

    // Gravity-only moves bring the character to the ground: capsule is 2 high, so the centre rests at y = 1.
    let mut flags = 0;
    for _ in 0..60 {
        flags = w.move_character(&mut s, hero, Vec3::new(0.0, -0.1, 0.0));
    }
    assert!(w.character_grounded(hero));
    assert!(flags & COLLISION_BELOW != 0);
    assert!(near(s.position(hero).y, 1.0, 0.1), "{:?}", s.position(hero));

    // Walking right into the wall stops at its face (x = 2.5, minus the radius = 2.0).
    for _ in 0..200 {
        flags = w.move_character(&mut s, hero, Vec3::new(0.05, -0.01, 0.0));
    }
    let x = s.position(hero).x;
    assert!(x < 2.1 && x > 1.8, "character x against wall: {x}");
    assert!(flags & COLLISION_SIDES != 0);

    // Walking left over the 0.2 high step (step offset 0.3) lifts the character on top of it.
    for _ in 0..400 {
        w.move_character(&mut s, hero, Vec3::new(-0.05, -0.01, 0.0));
    }
    assert!(s.position(hero).x < -2.5, "{:?}", s.position(hero));
    assert!(w.character_grounded(hero));
    assert!(w.character_velocity(hero).is_some());

    // Teleporting by script is respected.
    s.transform_mut(hero).local_position = Vec3::new(0.0, 3.0, 0.0);
    w.move_character(&mut s, hero, Vec3::ZERO);
    assert!(near(s.position(hero).x, 0.0, 0.1) && s.position(hero).y > 2.5);
}

#[test]
fn character_follows_its_component_state() {
    let (mut s, mut db) = setup();
    ground(&mut s, 0.0);
    let hero = s.create("Hero", None);
    s.transform_mut(hero).local_position = Vec3::new(0.0, 1.0, 0.0);
    let cc = s.add_component(hero, "CharacterController").unwrap();
    let mut w = PhysicsWorld::new();
    w.initialize(&mut db, &mut s);
    run(&mut w, &mut db, &mut s, 1);

    // Disabled: Move does nothing, even before the next step removes the capsule.
    s.component_mut(cc).unwrap().enabled = false;
    assert_eq!(w.move_character(&mut s, hero, Vec3::new(1.0, 0.0, 0.0)), -1);
    assert!(near(s.position(hero).x, 0.0, 1e-4));
    // Enabled again: it moves at once.
    s.component_mut(cc).unwrap().enabled = true;
    assert!(w.move_character(&mut s, hero, Vec3::new(1.0, 0.0, 0.0)) >= 0);
    assert!(near(s.position(hero).x, 1.0, 0.05), "{:?}", s.position(hero));

    // Added this frame, no step yet: it moves too.
    let late = s.create("Late", None);
    s.transform_mut(late).local_position = Vec3::new(5.0, 1.0, 0.0);
    s.add_component(late, "CharacterController");
    assert!(w.move_character(&mut s, late, Vec3::new(0.0, 0.0, 1.0)) >= 0);
    assert!(near(s.position(late).z, 1.0, 0.05), "{:?}", s.position(late));

    // A new centre rebuilds the capsule: lifted by 0.5, the character settles 0.5 lower.
    s.get_as_mut::<zengine_scene::components::CharacterController>(cc).unwrap().center = Vec3::new(0.0, 0.5, 0.0);
    run(&mut w, &mut db, &mut s, 1);
    for _ in 0..60 {
        w.move_character(&mut s, hero, Vec3::new(0.0, -0.1, 0.0));
    }
    assert!(w.character_grounded(hero));
    assert!(near(s.position(hero).y, 0.5, 0.1), "{:?}", s.position(hero));
}

#[test]
fn joints() {
    // A hinge swings a pendulum, a fixed joint carries a second body, a spring holds a ball near its start.
    let (mut s, mut db) = setup();
    ground(&mut s, -20.0);
    let anchor = s.create("Anchor", None);
    s.transform_mut(anchor).local_position = Vec3::new(0.0, 10.0, 0.0);
    s.add_component(anchor, "BoxCollider");
    let rb = s.add_component(anchor, "Rigidbody").unwrap();
    s.get_as_mut::<Rigidbody>(rb).unwrap().is_kinematic = true;

    let pendulum = ball(&mut s, "Pendulum", Vec3::new(2.0, 10.0, 0.0), 0);
    let hj = s.add_component(pendulum, "HingeJoint").unwrap();
    {
        let hj = s.get_as_mut::<HingeJoint>(hj).unwrap();
        hj.base.connected_body = anchor;
        hj.base.anchor = Vec3::new(-2.0, 0.0, 0.0); // pivot at the anchor body
        hj.axis = Vec3::new(0.0, 0.0, 1.0);
    }
    let carried = ball(&mut s, "Carried", Vec3::new(2.0, 8.0, 0.0), 0);
    let fj = s.add_component(carried, "FixedJoint").unwrap();
    s.get_as_mut::<FixedJoint>(fj).unwrap().base.connected_body = pendulum;

    let hanging = ball(&mut s, "Hanging", Vec3::new(8.0, 10.0, 0.0), 0);
    let sj = s.add_component(hanging, "SpringJoint").unwrap();
    {
        let sj = s.get_as_mut::<SpringJoint>(sj).unwrap();
        sj.base.connected_body = 0; // spring to the world point where it started
        sj.frequency = 4.0;
        sj.damping = 0.8;
    }

    let mut w = PhysicsWorld::new();
    w.initialize(&mut db, &mut s);
    run(&mut w, &mut db, &mut s, 180);

    // The pendulum swings down but stays 2 units from the pivot.
    let p = s.position(pendulum);
    let dist = (p - Vec3::new(0.0, 10.0, 0.0)).length();
    assert!(near(dist, 2.0, 0.15), "pendulum distance from pivot: {dist} at {p:?}");
    assert!(p.y < 9.5); // it fell
    // The fixed joint keeps the carried body at a constant offset (0, -2, 0) in the pendulum frame.
    let d2 = (s.position(carried) - p).length();
    assert!(near(d2, 2.0, 0.15), "{d2}");
    // The spring-held ball sags only a little instead of falling away.
    assert!(s.position(hanging).y > 8.0, "{:?}", s.position(hanging));
}

#[test]
fn mesh_collider() {
    let (mut s, mut db) = setup();
    ground(&mut s, 0.0);
    let rock = s.create("Rock", None);
    s.transform_mut(rock).local_position = Vec3::new(0.0, 3.0, 0.0);
    let mr = s.add_component(rock, "MeshRenderer").unwrap();
    s.get_as_mut::<MeshRenderer>(mr).unwrap().mesh = "builtin:Sphere".into();
    let mc = s.add_component(rock, "MeshCollider").unwrap();
    s.get_as_mut::<MeshCollider>(mc).unwrap().convex = true;
    s.add_component(rock, "Rigidbody");

    let mut w = PhysicsWorld::new();
    w.initialize(&mut db, &mut s);
    run(&mut w, &mut db, &mut s, 180);
    let y = s.position(rock).y;
    assert!(y > 0.3 && y < 0.7, "mesh collider rock rests at y={y}");

    // A static, non-convex mesh collider is hit from the outside.
    let m = s.create("StaticMesh", None);
    {
        let mut t = s.transform_mut(m);
        t.local_position = Vec3::new(0.0, 1.0, 20.0);
        t.local_scale = Vec3::new(2.0, 2.0, 2.0);
    }
    let mr = s.add_component(m, "MeshRenderer").unwrap();
    s.get_as_mut::<MeshRenderer>(mr).unwrap().mesh = "builtin:Sphere".into();
    let mc = s.add_component(m, "MeshCollider").unwrap();
    s.get_as_mut::<MeshCollider>(mc).unwrap().convex = false;
    let mut w2 = PhysicsWorld::new();
    w2.initialize(&mut db, &mut s);
    run(&mut w2, &mut db, &mut s, 2);
    let h = w2.raycast(Vec3::new(0.0, 1.0, 10.0), Vec3::new(0.0, 0.0, 1.0), 50.0, -1, false).unwrap();
    assert_eq!(h.object, m);
    assert!(near(h.distance, 9.0, 0.25), "{h:?}");
    assert!(h.normal.z < -0.8, "facing the ray origin: {h:?}");
}

#[test]
fn terrain() {
    // (Brushes and serialization of the heights are covered by zengine-scene.)
    let (mut s, mut db) = setup();
    let tg = s.create("Terrain", None);
    let tid = s.add_component(tg, "Terrain").unwrap();
    let (top, side) = {
        let t = s.get_as_mut::<Terrain>(tid).unwrap();
        t.resolution = 65;
        t.size = Vec3::new(64.0, 10.0, 64.0);
        t.ensure_data();
        t.brush(32.0, 32.0, 10.0, 5.0, 0, 0.0);
        t.brush(32.0, 32.0, 10.0, 1.0, 1, 0.0);
        t.brush(32.0, 32.0, 20.0, 1.0, 2, 2.0);
        (t.height_at_local(32.0, 32.0), t.height_at_local(37.0, 32.0))
    };
    assert!(near(top, 2.0, 0.2));

    // A ball dropped above the hill comes to rest on the terrain surface; ray casts agree.
    s.transform_mut(tg).local_position = Vec3::new(-32.0, 0.0, -32.0);
    let b = s.create("Ball", None);
    s.transform_mut(b).local_position = Vec3::new(0.0, 8.0, 0.0);
    s.add_component(b, "SphereCollider");
    s.add_component(b, "Rigidbody");
    let mut w = PhysicsWorld::new();
    w.initialize(&mut db, &mut s);
    run(&mut w, &mut db, &mut s, 240);
    let y = s.position(b).y;
    assert!(near(y, top + 0.5, 0.35), "ball on terrain: y={y} (surface {top})");
    let down = Vec3::new(0.0, -1.0, 0.0);
    assert!(w.raycast(Vec3::new(0.0, 20.0, 0.3), down, 100.0, -1, false).is_some_and(|h| h.object != 0));
    // Away from the ball the ray lands on the terrain itself, whose surface faces up.
    let h = w.raycast(Vec3::new(5.0, 20.0, 0.0), down, 100.0, -1, false).unwrap();
    assert_eq!(h.object, tg);
    assert!(near(h.point.y, side, 0.3), "{h:?} vs {side}");
    assert!(h.normal.y > 0.7);
}

#[test]
fn queries_before_the_first_step() {
    // Scripts query in Awake/Start, before the first step (Box3D proxies exist as soon as the body does); the
    // early broad-phase entries must not hide the contacts that start with the first step.
    let (mut s, mut db) = setup();
    let g = ground(&mut s, 0.0);
    let b = boxed(&mut s, "Crate", Vec3::new(0.0, 0.5, 3.0), Vec3::ONE, false);
    s.add_component(b, "Rigidbody");
    let mut w = PhysicsWorld::new();
    w.initialize(&mut db, &mut s);
    let down = Vec3::new(0.0, -1.0, 0.0);
    assert_eq!(w.raycast(Vec3::new(0.0, 20.0, 3.0), down, 0.0, -1, false).map(|h| h.object), Some(b));
    assert_eq!(w.raycast(Vec3::new(5.0, 20.0, 0.0), down, 0.0, -1, false).map(|h| h.object), Some(g));
    let all = run(&mut w, &mut db, &mut s, 30);
    assert_eq!(count(&all, PhysicsEventKind::CollisionEnter, b, g), 1, "{all:?}");
    assert!(near(s.position(b).y, 0.5, 0.05));
}

#[test]
fn events_falling_ball() {
    // One CollisionEnter with the impact speed, no trigger events.
    let (mut s, mut db) = setup();
    let g = ground(&mut s, 0.0);
    let b = ball(&mut s, "Ball", Vec3::new(0.0, 3.0, 0.0), 0);
    let mut w = PhysicsWorld::new();
    w.initialize(&mut db, &mut s);
    let all = run(&mut w, &mut db, &mut s, 120);
    assert_eq!(count(&all, PhysicsEventKind::CollisionEnter, b, g), 1, "{all:?}");
    assert!(count(&all, PhysicsEventKind::CollisionStay, b, g) > 1);
    let speed = all.iter().find(|e| e.kind == PhysicsEventKind::CollisionEnter).unwrap().relative_velocity.length();
    assert!(speed > 5.0 && speed < 9.5, "impact speed: {speed}"); // free fall from 2.5 m: ~7 m/s
    assert!(all.iter().all(|e| !matches!(e.kind, PhysicsEventKind::TriggerEnter | PhysicsEventKind::TriggerExit)));
}

#[test]
fn events_trigger_zone() {
    // A ball falling through a trigger box: TriggerEnter, then TriggerExit, and no collision with the trigger.
    let (mut s, mut db) = setup();
    ground(&mut s, 0.0);
    let zone = boxed(&mut s, "Zone", Vec3::new(0.0, 3.0, 0.0), Vec3::new(4.0, 2.0, 4.0), true);
    let b = ball(&mut s, "Ball", Vec3::new(0.0, 8.0, 0.0), 0);
    let mut w = PhysicsWorld::new();
    w.initialize(&mut db, &mut s);
    let all = run(&mut w, &mut db, &mut s, 180);
    assert_eq!(count(&all, PhysicsEventKind::TriggerEnter, b, zone), 1);
    assert_eq!(count(&all, PhysicsEventKind::TriggerExit, b, zone), 1);
    let zone_events: Vec<_> = all.iter().filter(|e| e.a == zone || e.b == zone).map(|e| e.kind).collect();
    assert_eq!(zone_events.first(), Some(&PhysicsEventKind::TriggerEnter));
    assert_eq!(zone_events.last(), Some(&PhysicsEventKind::TriggerExit));
    assert!(
        zone_events.len() > 2
            && zone_events[1..zone_events.len() - 1].iter().all(|k| *k == PhysicsEventKind::TriggerStay)
    );
    assert_eq!(count(&all, PhysicsEventKind::CollisionEnter, b, zone), 0);
}

#[test]
fn events_solid_and_trigger() {
    // Solid + trigger on the same object: it still rests on the ground and also reports the trigger overlap.
    let (mut s, mut db) = setup();
    let g = ground(&mut s, 0.0);
    let b = ball(&mut s, "Ball", Vec3::new(0.0, 2.0, 0.0), 0);
    let aura = s.add_component(b, "SphereCollider").unwrap();
    {
        let a = s.get_as_mut::<SphereCollider>(aura).unwrap();
        a.base.is_trigger = true;
        a.radius = 1.0;
    }
    let mut w = PhysicsWorld::new();
    w.initialize(&mut db, &mut s);
    let all = run(&mut w, &mut db, &mut s, 180);
    assert!(near(s.position(b).y, 0.5, 0.1), "{:?}", s.position(b));
    assert_eq!(count(&all, PhysicsEventKind::CollisionEnter, b, g), 1);
    assert!(count(&all, PhysicsEventKind::TriggerEnter, b, g) >= 1);
}

#[test]
fn events_character_and_trigger() {
    // A character walking into a trigger zone; walls do not raise trigger events.
    let (mut s, mut db) = setup();
    ground(&mut s, 0.0);
    let wall = boxed(&mut s, "Wall", Vec3::new(-4.0, 1.0, 0.0), Vec3::new(1.0, 2.0, 4.0), false);
    let zone = boxed(&mut s, "Zone", Vec3::new(3.0, 1.0, 0.0), Vec3::new(2.0, 2.0, 2.0), true);
    let hero = s.create("Hero", None);
    s.transform_mut(hero).local_position = Vec3::new(0.0, 1.0, 0.0);
    s.add_component(hero, "CharacterController");
    let mut w = PhysicsWorld::new();
    w.initialize(&mut db, &mut s);
    let mut all = run(&mut w, &mut db, &mut s, 2);
    for _ in 0..160 {
        w.move_character(&mut s, hero, Vec3::new(0.05, -0.02, 0.0));
        all.extend(run(&mut w, &mut db, &mut s, 1));
    }
    // Walked through the zone (x 2..4) and out the other side.
    assert_eq!(count(&all, PhysicsEventKind::TriggerEnter, hero, zone), 1, "{all:?}");
    assert_eq!(count(&all, PhysicsEventKind::TriggerExit, hero, zone), 1);
    for _ in 0..240 {
        // and back through it
        w.move_character(&mut s, hero, Vec3::new(-0.05, -0.02, 0.0));
        all.extend(run(&mut w, &mut db, &mut s, 1));
    }
    assert_eq!(count(&all, PhysicsEventKind::TriggerEnter, hero, zone), 2);
    assert_eq!(count(&all, PhysicsEventKind::TriggerExit, hero, zone), 2);
    assert_eq!(count(&all, PhysicsEventKind::TriggerEnter, hero, wall), 0);
}

#[test]
fn spawn_and_push() {
    // A body created and pushed in the same frame (the "Launcher" pattern) must receive the force.
    let (mut s, mut db) = setup();
    ground(&mut s, 0.0);
    let mut w = PhysicsWorld::new();
    w.initialize(&mut db, &mut s);
    run(&mut w, &mut db, &mut s, 2);

    let shot = ball(&mut s, "Shot", Vec3::new(0.0, 5.0, 0.0), 0);
    s.get_component_mut::<Rigidbody>(shot).unwrap().mass = 2.0;
    assert!(w.add_force(shot, Vec3::new(0.0, 0.0, 14.0), ForceMode::Impulse)); // the body does not exist yet
    run(&mut w, &mut db, &mut s, 30);
    let v = w.velocity(shot).unwrap();
    assert!(near(v.z, 7.0, 0.3), "{v:?}"); // impulse 14 / mass 2
    assert!(s.position(shot).z > 2.5);

    // Velocity set on a fresh body, then the body is rebuilt by a mass change: motion survives.
    let fast = ball(&mut s, "Fast", Vec3::new(10.0, 5.0, 0.0), 0);
    assert!(w.set_velocity(fast, Vec3::new(0.0, 0.0, 5.0)));
    run(&mut w, &mut db, &mut s, 5);
    s.get_component_mut::<Rigidbody>(fast).unwrap().mass = 4.0;
    s.bump_structure();
    run(&mut w, &mut db, &mut s, 1);
    assert!(w.velocity(fast).unwrap().z > 4.0);
}

#[test]
fn deactivate() {
    // Deactivating an object takes its body out of the simulation, activating it again brings it back; a body
    // at rest does not touch its transform.
    let (mut s, mut db) = setup();
    ground(&mut s, 0.0);
    let b = ball(&mut s, "Ball", Vec3::new(0.0, 5.0, 0.0), 0);
    let mut w = PhysicsWorld::new();
    w.initialize(&mut db, &mut s);
    run(&mut w, &mut db, &mut s, 10);
    let y = s.position(b).y;
    assert!(y < 5.0);
    s.set_active(b, false);
    run(&mut w, &mut db, &mut s, 30);
    assert!(near(s.position(b).y, y, 1e-4));
    s.set_active(b, true);
    run(&mut w, &mut db, &mut s, 240);
    assert!(s.position(b).y < 0.7);
    let v = s.transform(b).version();
    run(&mut w, &mut db, &mut s, 120); // asleep on the ground
    assert_eq!(s.transform(b).version(), v);
}

#[test]
fn debug_state_lists_bodies_and_contacts() {
    let (mut s, mut db) = setup();
    let g = ground(&mut s, 0.0);
    let b = ball(&mut s, "Ball", Vec3::new(0.0, 0.6, 0.0), 0);
    let mut w = PhysicsWorld::new();
    w.initialize(&mut db, &mut s);
    run(&mut w, &mut db, &mut s, 30);
    let (bodies, contacts) = w.debug_state();
    assert!(bodies.iter().any(|x| x.go == b && x.dynamic));
    assert!(bodies.iter().any(|x| x.go == g && !x.dynamic && !x.kinematic));
    assert!(!contacts.is_empty());
    assert!(contacts.iter().all(|c| c.normal.y.abs() > 0.9));
}

fn hero(s: &mut Scene, name: &str, p: Vec3) -> ObjectId {
    let g = s.create(name, None);
    s.transform_mut(g).local_position = p;
    s.add_component(g, "CharacterController");
    g
}

/// One frame at 60 fps: each character moves once, then one physics step.
fn frame(w: &mut PhysicsWorld, db: &mut AssetDatabase, s: &mut Scene, moves: &[(ObjectId, Vec3)]) {
    for &(go, m) in moves {
        w.move_character(s, go, m);
    }
    run(w, db, s, 1);
}

#[test]
fn characters_are_not_moving_platforms() {
    // Characters block each other, but one is no moving platform for another: Rapier's controller takes over the
    // velocity of a kinematic body it touches, and two capsules in contact would feed each other's speed.
    let (mut s, mut db) = setup();
    ground(&mut s, 0.0);
    let a = hero(&mut s, "A", Vec3::new(0.0, 1.05, 0.0)); // capsule 2 high: just above the ground
    let b = hero(&mut s, "B", Vec3::new(1.02, 1.05, 0.0)); // radius 0.5: touching side by side
    let mut w = PhysicsWorld::new();
    w.initialize(&mut db, &mut s);
    let down = Vec3::new(0.0, -0.05, 0.0);
    for _ in 0..30 {
        frame(&mut w, &mut db, &mut s, &[(a, down), (b, down)]);
    }

    // A walks past B, B stands: B stays where it is.
    let b0 = s.position(b);
    for _ in 0..60 {
        frame(&mut w, &mut db, &mut s, &[(a, Vec3::new(0.0, -0.01, 0.05)), (b, Vec3::new(0.0, -0.01, 0.0))]);
    }
    assert!(s.position(a).z > 2.8, "A walked: {:?}", s.position(a));
    assert!((s.position(b) - b0).length() < 0.02, "B was carried: {:?}", s.position(b) - b0);

    // Side by side at the same speed: neither gets faster than it walks.
    s.transform_mut(b).local_position = Vec3::new(1.02, 1.05, s.position(a).z);
    let (a0, b0) = (s.position(a), s.position(b));
    for _ in 0..40 {
        let m = Vec3::new(0.0, -0.01, -0.05);
        frame(&mut w, &mut db, &mut s, &[(a, m), (b, m)]);
    }
    for (go, p0) in [(a, a0), (b, b0)] {
        let d = s.position(go) - p0;
        assert!(Vec3::new(d.x, 0.0, d.z).length() < 40.0 * 0.05 * 1.02, "sped up: {d:?}");
    }

    // A walks into B: it stops at B's capsule, B is not pushed.
    s.transform_mut(a).local_position = Vec3::new(-2.0, 1.05, 0.0);
    s.transform_mut(b).local_position = Vec3::new(0.0, 1.05, 0.0);
    for _ in 0..3 {
        frame(&mut w, &mut db, &mut s, &[(a, down), (b, down)]);
    }
    for _ in 0..60 {
        frame(&mut w, &mut db, &mut s, &[(a, Vec3::new(0.05, -0.01, 0.0)), (b, Vec3::new(0.0, -0.01, 0.0))]);
    }
    assert!(near(s.position(a).x, -1.0, 0.05), "A against B: {:?}", s.position(a));
    assert!(near(s.position(b).x, 0.0, 0.02), "B pushed: {:?}", s.position(b));
    assert!(near(s.position(b).y, 1.0, 0.05), "B lifted: {:?}", s.position(b));

    // B walks straight away from A, which it touches.
    for _ in 0..20 {
        frame(&mut w, &mut db, &mut s, &[(a, Vec3::new(0.0, -0.01, 0.0)), (b, Vec3::new(0.05, -0.01, 0.0))]);
    }
    assert!(s.position(b).x > 0.9, "B stuck to A: {:?}", s.position(b));
}

#[test]
fn character_rides_kinematic_platform() {
    // A kinematic Rigidbody still carries a character standing on it.
    let (mut s, mut db) = setup();
    ground(&mut s, -5.0);
    let deck = boxed(&mut s, "Deck", Vec3::new(0.0, 0.0, 0.0), Vec3::new(4.0, 0.2, 4.0), false);
    let rb = s.add_component(deck, "Rigidbody").unwrap();
    s.get_as_mut::<Rigidbody>(rb).unwrap().is_kinematic = true;
    let h = hero(&mut s, "Hero", Vec3::new(0.0, 1.15, 0.0));
    let mut w = PhysicsWorld::new();
    w.initialize(&mut db, &mut s);
    for _ in 0..20 {
        frame(&mut w, &mut db, &mut s, &[(h, Vec3::new(0.0, -0.05, 0.0))]);
    }
    let x0 = s.position(h).x;
    for i in 1..=60 {
        s.transform_mut(deck).local_position = Vec3::new(0.02 * i as f32, 0.0, 0.0);
        frame(&mut w, &mut db, &mut s, &[(h, Vec3::new(0.0, -0.01, 0.0))]);
    }
    assert!(s.position(h).x - x0 > 0.8, "not carried: {:?}", s.position(h));
}

/// A scaled down crate resting on the ground (its lossy scale is exact while it is not turned).
fn turned_crate(s: &mut Scene) -> ObjectId {
    let g = s.create("Crate", None);
    let mut t = s.transform_mut(g);
    t.local_position = Vec3::new(0.0, 0.26, 0.0);
    t.local_scale = Vec3::new(0.5, 0.5, 0.5);
    drop(t);
    s.add_component(g, "BoxCollider");
    s.add_component(g, "Rigidbody");
    g
}

#[test]
fn structure_changes_keep_bodies() {
    // Scale noise from a body's rotation does not rebuild it when other objects are created: a rebuild would enter
    // its contacts again (and rebuilding thousands of bodies on every spawn made each spawn a long frame).
    let (mut s, mut db) = setup();
    let g = ground(&mut s, 0.0);
    let c = turned_crate(&mut s);
    let mut w = PhysicsWorld::new();
    w.initialize(&mut db, &mut s);
    let mut all = run(&mut w, &mut db, &mut s, 10);
    // Spun around, it comes to rest turned: its lossy scale, decomposed from the rotated world matrix, is off in the
    // last bits now.
    w.set_angular_velocity(c, Vec3::new(0.0, 3.0, 0.0));
    all.extend(run(&mut w, &mut db, &mut s, 120));
    let ls = s.lossy_scale(c);
    assert!(ls.x != 0.5 || ls.y != 0.5 || ls.z != 0.5, "the setup must give a noisy lossy scale: {ls:?}");
    for i in 0..5 {
        boxed(&mut s, "Spawned", Vec3::new(10.0 + 2.0 * i as f32, 0.5, 10.0), Vec3::new(1.0, 1.0, 1.0), false);
        all.extend(run(&mut w, &mut db, &mut s, 2));
    }
    assert_eq!(count(&all, PhysicsEventKind::CollisionEnter, c, g), 1);
    assert_eq!(count(&all, PhysicsEventKind::CollisionExit, c, g), 0);

    // A real scale change rebuilds the body: the crate grows and rests higher.
    assert!(near(s.position(c).y, 0.25, 0.05), "{:?}", s.position(c));
    s.transform_mut(c).local_scale = Vec3::new(1.0, 1.0, 1.0);
    s.bump_structure();
    run(&mut w, &mut db, &mut s, 60);
    assert!(near(s.position(c).y, 0.5, 0.05), "{:?}", s.position(c));
}

#[test]
fn live_properties_and_scale_rebuild_shapes_without_structure_edits() {
    let (mut s, mut db) = setup();
    let go = boxed(&mut s, "Box", Vec3::ZERO, Vec3::ONE, false);
    let id = s.find_component::<BoxCollider>(go).unwrap();
    let rb = s.add_component(go, "Rigidbody").unwrap();
    let mut w = PhysicsWorld::new();
    w.gravity = Vec3::ZERO;
    w.initialize(&mut db, &mut s);
    let hit = |w: &PhysicsWorld| w.raycast(Vec3::new(-5., 0., 0.), Vec3::new(1., 0., 0.), 10., -1, false);
    assert_eq!(w.stats().colliders, 1);
    s.component_mut(id).unwrap().enabled = false;
    run(&mut w, &mut db, &mut s, 1);
    assert!(hit(&w).is_none());
    assert_eq!(w.stats().colliders, 0);
    s.component_mut(id).unwrap().enabled = true;
    s.get_as_mut::<BoxCollider>(id).unwrap().base.is_trigger = true;
    run(&mut w, &mut db, &mut s, 1);
    assert!(hit(&w).is_none());
    assert_eq!(w.stats().colliders, 1);
    s.get_as_mut::<BoxCollider>(id).unwrap().base.is_trigger = false;
    s.get_as_mut::<BoxCollider>(id).unwrap().size.x = 2.;
    run(&mut w, &mut db, &mut s, 1);
    assert!(near(hit(&w).unwrap().distance, 4., 1e-4));
    s.transform_mut(go).local_scale.x = 2.;
    run(&mut w, &mut db, &mut s, 1);
    assert!(near(hit(&w).unwrap().distance, 3., 1e-4));
    s.get_as_mut::<Rigidbody>(rb).unwrap().mass = 2.;
    run(&mut w, &mut db, &mut s, 1);
    w.add_force(go, Vec3::new(4., 0., 0.), ForceMode::Impulse);
    assert!(near(w.velocity(go).unwrap().x, 2., 0.001));
    s.get_as_mut::<Rigidbody>(rb).unwrap().is_kinematic = true;
    run(&mut w, &mut db, &mut s, 1);
    assert!(!w.set_velocity(go, Vec3::ONE));
}
