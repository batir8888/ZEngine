//! Self collision and collisions between cloths.

use zengine_core::ObjectId;
use zengine_math::Vec3;
use zengine_scene::components::{
    CLOTH_COLLIDE_NONE, CLOTH_LOOP, CLOTH_SEQUENCE, Cloth, ClothPlaneCollider, ClothSphereCollider,
};

use crate::mesh::{self, Sheet};
use crate::{Rig, SEGMENT, limp, v};

/// The distance between the segments `a` and `b`, measured finely enough for a test.
fn segment_distance(a: [Vec3; 2], b: [Vec3; 2]) -> f32 {
    let to_b = |p: Vec3| {
        let ab = b[1] - b[0];
        let t = ((p - b[0]).dot(ab) / ab.dot(ab).max(1e-12)).clamp(0.0, 1.0);
        (p - b[0].lerp(b[1], t)).length()
    };
    (0..=200).map(|i| to_b(a[0].lerp(a[1], i as f32 / 200.0))).fold(f32::MAX, f32::min)
}

/// How many times a particle went through a triangle it is not tied to between two sets of positions.
fn crossings(before: &[Vec3], now: &[Vec3], triangles: &[[u32; 3]], links: &[[u32; 2]]) -> usize {
    let mut count = 0;
    for p in 0..now.len() {
        let tied = |q: u32| q as usize == p || links.iter().any(|l| l.contains(&q) && l.contains(&(p as u32)));
        for t in triangles {
            if t.iter().any(|&q| tied(q)) {
                continue;
            }
            let height = |at: &[Vec3], point: Vec3| {
                let [a, b, c] = t.map(|i| at[i as usize]);
                (point - a).dot((b - a).cross(c - a).normalize())
            };
            let (h0, h1) = (height(before, before[p]), height(now, now[p]));
            if h0 * h1 >= 0.0 {
                continue;
            }
            let s = h0 / (h0 - h1);
            let point = before[p].lerp(now[p], s);
            let [a, b, c] = t.map(|i| before[i as usize].lerp(now[i as usize], s));
            let n = (b - a).cross(c - a);
            let inside = |u: Vec3, w: Vec3| (w - u).cross(point - u).dot(n) > 0.0;
            if inside(a, b) && inside(b, c) && inside(c, a) {
                count += 1;
            }
        }
    }
    count
}

/// Two chains hanging side by side, and a ball that sweeps the first into the second: how close segments of one come
/// to segments of the other.
fn closest_strands(self_collision: bool, thickness: f32) -> f32 {
    let roots = [v(0.0, 0.0, 0.0), v(0.15, 0.0, 0.001)];
    let settings = Cloth { self_collision, thickness, radius: 0.01, damping: 0.3, ..limp() };
    let mut rig = Rig::new(&roots, 4, v(0.0, -1.0, 0.0), settings);
    rig.run(0.2, 60.0);
    let ball = rig.scene.create("Ball", None);
    rig.scene.transform_mut(ball).local_position = v(-0.3, 1.5, 0.0);
    rig.scene.add(ball, ClothSphereCollider { center: Vec3::ZERO, radius: 0.12 });
    rig.settings().colliders = vec![ball];
    let mut closest = f32::MAX;
    for i in 0..90 {
        let x = -0.3 + i as f32 * 0.005;
        rig.frame_with(1.0 / 60.0, |s| s.transform_mut(ball).local_position.x = x);
        let p = rig.particles();
        // Five particles a chain; the pinned top segments stay apart by themselves.
        for a in 1..4 {
            for b in 6..9 {
                closest = closest.min(segment_distance([p[a], p[a + 1]], [p[b], p[b + 1]]));
            }
        }
    }
    closest
}

#[test]
fn strands_do_not_pass_through_each_other() {
    let (off, on) = (closest_strands(false, 0.03), closest_strands(true, 0.03));
    assert!(off < 0.01, "without self collision the strands meet: {off}");
    assert!(on > 0.03 * 0.85, "with it they keep apart: {on}");
}

#[test]
fn a_resting_cloth_is_not_disturbed() {
    // A hanging ring of chains, and a hanging sheet: nothing is closer than the thickness but what the pose has so.
    let roots: Vec<Vec3> = (0..8)
        .map(|k| {
            let a = k as f32 / 8.0 * std::f32::consts::TAU;
            v(a.cos() * 0.25, 0.0, a.sin() * 0.25)
        })
        .collect();
    // Up to more than the spacing of the particles.
    for thickness in [0.02, 0.15] {
        let skirt = |self_collision: bool| {
            let settings = Cloth { connection: CLOTH_LOOP, self_collision, thickness, ..limp() };
            let mut rig = Rig::new(&roots, 4, v(0.0, -1.0, 0.0), settings);
            rig.run(3.0, 60.0);
            rig.particles()
        };
        for (a, b) in skirt(false).into_iter().zip(skirt(true)) {
            assert!((a - b).length() < 1e-4, "skirt, {thickness}: {a:?} {b:?}");
        }
        let sheet = |self_collision: bool| {
            let mut s = Sheet::new(Cloth { self_collision, thickness, ..mesh::settings() });
            s.run(3.0);
            s.particles().expect("running")
        };
        for (a, b) in sheet(false).into_iter().zip(sheet(true)) {
            assert!((a - b).length() < 1e-4, "sheet, {thickness}: {a:?} {b:?}");
        }
    }
}

#[test]
fn a_thrown_sheet_does_not_pass_through_itself() {
    // The sheet drops from its pinned edge to a floor below and is thrown about twice, folding over itself.
    let run = |self_collision: bool, floor_height: f32, throws: [Vec3; 2]| {
        let settings = Cloth {
            self_collision,
            thickness: 0.02,
            radius: 0.01,
            damping: 0.2,
            tether_compression: 1.0,
            bend_stiffness: 0.0,
            ..mesh::settings()
        };
        let mut s = Sheet::new(settings);
        let floor = s.scene.create("Floor", None);
        s.scene.transform_mut(floor).local_position = v(0.0, floor_height, 0.0);
        s.scene.add(floor, ClothPlaneCollider::default());
        s.settings().colliders = vec![floor];
        s.run(1.0 / 60.0);
        let mut count = 0;
        let mut before = s.particles().expect("running");
        let (triangles, links) = s.surface();
        for frame in 0..200 {
            if frame == 40 || frame == 90 {
                s.settings().add_velocity(throws[usize::from(frame == 90)], false);
            }
            s.run(1.0 / 60.0);
            let now = s.particles().expect("running");
            count += crossings(&before, &now, &triangles, &links);
            let held = now.iter().all(|p| p.x.is_finite() && p.y > floor_height - 0.005 && p.length() < 5.0);
            assert!(held, "{self_collision} frame {frame}");
            before = now;
        }
        // Left alone, the pile comes to rest.
        s.run(8.0);
        let before = s.particles().expect("running");
        s.run(1.0 / 60.0);
        let now = s.particles().expect("running");
        let moving = now.iter().zip(&before).map(|(a, b)| (*a - *b).length()).fold(0.0, f32::max);
        assert!(moving < 3e-4, "{self_collision}: still moving {moving} a frame");
        count
    };
    for (floor, throws) in
        [(1.45, [v(-3.0, 4.0, 0.0), v(-2.0, 0.0, 2.0)]), (1.75, [v(-6.0, 1.0, 3.0), v(-6.0, 3.0, -3.0)])]
    {
        let (off, on) = (run(false, floor, throws), run(true, floor, throws));
        println!("floor {floor}: crossings without self collision {off}, with it {on}");
        assert!(off > 20, "the throws fold the sheet through itself without self collision: {off}");
        assert!(on * 10 < off, "with it: {on} against {off}");
    }
}

/// A rigid table of four tied chains along X at height 2, and over it a cloth of one limp chain. Returns the
/// particles of the table and of the chain after the chain has dropped.
fn drop_on_table(listed: bool, table_first: bool) -> (Vec<Vec3>, Vec<Vec3>) {
    let table_roots: Vec<Vec3> = (0..4).map(|k| v(0.0, 0.0, k as f32 * SEGMENT)).collect();
    let table = Cloth { connection: CLOTH_SEQUENCE, restoration: 1.0, restoration_tip: 1.0, ..Cloth::default() };
    let mut rig = Rig::new(&table_roots, 4, v(1.0, 0.0, 0.0), table);
    // The chain starts above, along X over the middle of the table.
    let holder = rig.scene.create("Holder", None);
    let mut parent = holder;
    let mut bones = Vec::new();
    for i in 0..4 {
        parent = rig.scene.create(&format!("Drop{i}"), Some(parent));
        rig.scene.transform_mut(parent).local_position = if i == 0 { v(0.1, 2.25, 0.3) } else { v(0.15, 0.0, 0.0) };
        bones.push(parent);
    }
    let colliders: Vec<ObjectId> = if listed { vec![rig.character] } else { Vec::new() };
    let chain = Cloth { root_bones: vec![bones[0]], colliders, thickness: 0.03, radius: 0.01, ..limp() };
    let dropped = rig.scene.add(holder, chain).expect("cloth");
    if !table_first {
        // A deeper owner would otherwise run after the table by its height alone.
        let other = rig.scene.create("Deep", Some(rig.chains[0][3]));
        rig.scene.set_parent(rig.character, Some(other), false, None);
        rig.scene.set_parent(rig.character, None, false, None);
    }
    let mut lowest = f32::MAX;
    for _ in 0..120 {
        rig.frame(1.0 / 60.0);
        let p = rig.system.debug(&rig.scene, dropped).expect("running").particles;
        for q in p.iter().map(|p| p.position) {
            if (0.0..0.78).contains(&q.x) && (0.0..0.6).contains(&q.z) {
                lowest = lowest.min(q.y);
            }
        }
    }
    let chain = rig.system.debug(&rig.scene, dropped).expect("running").particles.iter().map(|p| p.position).collect();
    println!("listed {listed}: lowest over the table {lowest}");
    if listed {
        assert!(lowest > 2.0, "never through the table: {lowest}");
    }
    (rig.particles(), chain)
}

#[test]
fn a_cloth_rests_on_the_cloth_it_lists() {
    let (table_alone, through) = drop_on_table(false, true);
    let (table, resting) = drop_on_table(true, true);
    assert!(through[4].y < 1.9, "falls through when not listed: {through:?}");
    assert!(resting[1..].iter().all(|p| p.y > 2.0), "rests on the table: {resting:?}");
    assert!(resting[4].y < 2.1, "close above it: {resting:?}");
    // The listed cloth does not yield.
    for (a, b) in table.iter().zip(&table_alone) {
        assert!((*a - *b).length() < 1e-6, "{a:?} {b:?}");
    }
}

#[test]
fn cloths_that_list_each_other_and_themselves_stay_finite() {
    let roots = [v(0.0, 0.0, 0.0), v(0.03, 0.0, 0.0)];
    let settings = Cloth { self_collision: true, thickness: 0.05, ..limp() };
    let mut rig = Rig::new(&roots, 3, v(0.0, -1.0, 0.0), settings);
    let other = rig.scene.create("Other", None);
    let bone = rig.scene.create("Loose", Some(other));
    rig.scene.transform_mut(bone).local_position = v(0.0, 2.0, 0.02);
    let second = Cloth { root_bones: vec![bone], colliders: vec![rig.character], self_collision: true, ..limp() };
    rig.scene.add(other, second);
    rig.settings().colliders = vec![other, rig.character];
    for dt in [0.016, 10.0, 0.0, -1.0, f32::NAN, 0.016, 0.1] {
        rig.frame(dt);
        assert!(rig.particles().iter().all(|p| p.x.is_finite() && p.length() < 5.0), "{dt}");
    }
    let character = rig.character;
    for i in 0..60 {
        let jump = if i % 20 == 0 { 3.0 } else { 0.0 };
        rig.frame_with(0.016, |s| Rig::move_character(s, character, v(i as f32 * 0.02 + jump, 0.0, 0.0)));
        assert!(rig.particles().iter().all(|p| p.x.is_finite() && p.y.is_finite()));
    }
    // With collisions off, listed cloths are not collided with either.
    rig.settings().collision_mode = CLOTH_COLLIDE_NONE;
    rig.settings().self_collision = false;
    rig.run(0.5, 60.0);
    assert!(rig.particles().iter().all(|p| p.x.is_finite()));
}

#[test]
fn crossed_mesh_edges_do_not_pass_through_each_other() {
    let run_cross = |listed: bool| -> Vec<Vec3> {
        // Rigid lower triangle strip along X: x in [0.0, 0.4], z in [0.15, 0.25], y = 2.0.
        let lower_roots = [v(0.0, 0.0, 0.15), v(0.0, 0.0, 0.25)];
        let lower_cfg =
            Cloth { connection: CLOTH_SEQUENCE, restoration: 1.0, restoration_tip: 1.0, ..Cloth::default() };
        let mut rig = Rig::new(&lower_roots, 2, v(2.0, 0.0, 0.0), lower_cfg);

        // Limp upper triangle strip along Z: x in [0.15, 0.25], z in [0.0, 0.4], starting at y = 2.15.
        // Its vertices lie at z = 0.0 and z = 0.4 (outside the lower strip's z band), while the lower strip's
        // vertices lie at x = 0.0 and x = 0.4 (outside the upper strip's x band), so only interior edges cross.
        let holder = rig.scene.create("Holder", None);
        let mut roots = Vec::new();
        for x in [0.15f32, 0.25] {
            let r = rig.scene.create("Root", Some(holder));
            rig.scene.transform_mut(r).local_position = v(x, 2.15, 0.0);
            let tip = rig.scene.create("Tip", Some(r));
            rig.scene.transform_mut(tip).local_position = v(0.0, 0.0, 0.4);
            roots.push(r);
        }
        let colliders = if listed { vec![rig.character] } else { Vec::new() };
        let upper_cfg =
            Cloth { root_bones: roots, connection: CLOTH_SEQUENCE, colliders, thickness: 0.03, radius: 0.01, ..limp() };
        let upper = rig.scene.add(holder, upper_cfg).expect("cloth");
        for _ in 0..90 {
            rig.frame(1.0 / 60.0);
        }
        rig.system.debug(&rig.scene, upper).expect("running").particles.iter().map(|p| p.position).collect()
    };

    let without = run_cross(false);
    let with_contact = run_cross(true);
    assert!(without[1].y < 1.85 && without[4].y < 1.85, "falls through without collider: {without:?}");
    for (root, mid) in [(with_contact[0], with_contact[1]), (with_contact[3], with_contact[4])] {
        assert!(mid.z > 0.3, "edge did not stay across lower strip: {root:?} -> {mid:?}");
        let t = (0.25 - root.z) / (mid.z - root.z);
        let cross_y = root.y + (mid.y - root.y) * t;
        assert!(cross_y > 2.0, "crossed edge passed below lower strip at z=0.25: y={cross_y}");
    }
}
