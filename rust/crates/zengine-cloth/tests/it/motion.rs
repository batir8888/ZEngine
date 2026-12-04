//! Movement of the character, frame rates, springs, wind and script commands.

use zengine_cloth::Environment;
use zengine_math::{Quat, Vec3};
use zengine_scene::components::{CLOTH_SPRING, CLOTH_TELEPORT_KEEP, Cloth, WindSource, WindZone};

use crate::{GRAVITY, Rig, SEGMENT, assert_near, limp, v};

#[test]
fn a_moving_character_drags_the_chain_behind() {
    // Hanging at rest, then moving at 2 m/s: with inertia the tip lags, without it rides along.
    let lag = |inertia: f32| {
        let mut rig = Rig::chain(4, Cloth { inertia, ..limp() });
        rig.run(3.0, 60.0);
        let character = rig.character;
        for i in 1..=20 {
            rig.frame_with(1.0 / 60.0, |s| Rig::move_character(s, character, v(i as f32 * 2.0 / 60.0, 0.0, 0.0)));
        }
        rig.bones(0)[0].x - rig.bones(0)[3].x
    };
    let (full, none) = (lag(1.0), lag(0.0));
    assert!(full > 0.1, "lags {full}");
    assert!(none.abs() < 0.005, "rides along {none}");
}

#[test]
fn fast_movement_is_carried_past_the_speed_limit() {
    let lag = |limit: f32| {
        let mut rig = Rig::chain(4, Cloth { movement_speed_limit: limit, particle_speed_limit: 0.0, ..limp() });
        rig.run(3.0, 60.0);
        let character = rig.character;
        for i in 1..=20 {
            rig.frame_with(1.0 / 60.0, |s| Rig::move_character(s, character, v(i as f32 * 10.0 / 60.0, 0.0, 0.0)));
        }
        rig.bones(0)[0].x - rig.bones(0)[3].x
    };
    let (unlimited, limited) = (lag(0.0), lag(1.0));
    assert!(limited < unlimited * 0.5, "{limited} against {unlimited}");
}

#[test]
fn turning_the_character_swings_the_chain() {
    let swing = |inertia: f32| {
        let mut rig = Rig::new(&[v(0.5, 0.0, 0.0)], 4, v(0.0, -1.0, 0.0), Cloth { inertia, ..limp() });
        rig.run(1.0, 60.0);
        let character = rig.character;
        let mut most = 0.0f32;
        for i in 1..=30 {
            rig.frame_with(1.0 / 60.0, |s| {
                s.transform_mut(character).local_rotation = Quat::angle_axis(i as f32 * 6.0, Vec3::UP)
            });
            most = most.max((rig.bones(0)[3] - v(rig.bones(0)[0].x, rig.bones(0)[3].y, rig.bones(0)[0].z)).length());
        }
        most
    };
    assert!(swing(1.0) > swing(0.0) + 0.03, "{} {}", swing(1.0), swing(0.0));
}

#[test]
fn a_teleport_resets_or_carries_the_cloth() {
    let jump = |mode: i32| {
        let mut rig = Rig::chain(4, Cloth { teleport_mode: mode, ..limp() });
        rig.run(3.0, 60.0);
        let character = rig.character;
        rig.frame_with(1.0 / 60.0, |s| Rig::move_character(s, character, v(100.0, 0.0, 0.0)));
        rig.bones(0)[3] - v(100.0, 0.0, 0.0)
    };
    // Reset: back on the animated pose (horizontal), but for the step of this frame.
    assert_near(jump(0), v(SEGMENT * 3.0, 2.0, 0.0), 0.02, "reset");
    // Keep: still hanging.
    assert_near(jump(CLOTH_TELEPORT_KEEP), v(0.0, 2.0 - SEGMENT * 3.0, 0.0), 0.03, "keep");
}

#[test]
fn frame_rate_barely_changes_the_motion() {
    // The same movement drawn at 30, 60 and 144 frames per second.
    let path = |fps: f32| {
        let mut rig = Rig::chain(4, Cloth { restoration: 0.05, ..Cloth::default() });
        let character = rig.character;
        let mut samples = Vec::new();
        let frames = (2.0 * fps) as usize;
        for i in 1..=frames {
            let t = i as f32 / fps;
            let x = (t * 3.0).sin() * 0.3;
            rig.frame_with(1.0 / fps, |s| Rig::move_character(s, character, v(x, 0.0, 0.0)));
            // Every half second: a whole number of frames at all three rates.
            if i % (fps as usize / 2) == 0 {
                samples.push(rig.bones(0)[3] - v(x, 0.0, 0.0));
            }
        }
        samples
    };
    let (a, b, c) = (path(30.0), path(60.0), path(144.0));
    assert_eq!((a.len(), b.len(), c.len()), (4, 4, 4));
    for i in 0..4 {
        assert_near(a[i], b[i], 0.06, "30 against 60");
        assert_near(c[i], b[i], 0.04, "144 against 60");
    }
}

#[test]
fn motion_between_steps_is_smooth() {
    // At 240 fps most frames take no step: the drawn tip still moves a little every frame, never in jumps.
    let mut rig = Rig::chain(4, limp());
    let mut last = Vec3::ZERO;
    let mut steps = Vec::new();
    for i in 0..120 {
        rig.frame(1.0 / 240.0);
        let tip = rig.bones(0)[3];
        if i > 24 {
            steps.push((tip - last).length());
        }
        last = tip;
    }
    let mean = steps.iter().sum::<f32>() / steps.len() as f32;
    assert!(mean > 1e-4, "moving: {mean}");
    assert!(steps.iter().all(|&s| s < mean * 3.0 && s > mean * 0.2), "even: mean {mean}, {steps:?}");
}

#[test]
fn long_and_broken_frames_stay_finite() {
    let mut rig = Rig::chain(5, limp());
    rig.run(0.5, 60.0);
    for dt in [10.0, 0.0, -1.0, f32::NAN, f32::INFINITY, 1e-7, 0.1] {
        rig.frame(dt);
        assert!(rig.particles().iter().all(|p| p.x.is_finite() && (*p - v(0.0, 2.0, 0.0)).length() < 1.5), "{dt}");
    }
    // A bone pose that is not a number is not simulated from, and the cloth recovers.
    let bone = rig.chains[0][2];
    let good = rig.scene.transform(bone).local_position;
    rig.frame_with(0.016, |s| s.transform_mut(bone).local_position = v(f32::NAN, 0.0, 0.0));
    rig.frame_with(0.016, |s| s.transform_mut(bone).local_position = good);
    rig.run(1.0, 60.0);
    assert!(rig.particles().iter().all(|p| p.x.is_finite() && p.y.is_finite()));
}

#[test]
fn spring_bones_jiggle_around_their_place_and_settle() {
    let settings = Cloth {
        cloth_type: CLOTH_SPRING,
        spring_stiffness: 0.05,
        spring_limit: 0.08,
        restoration: 0.3,
        ..Cloth::default()
    };
    let settings = Cloth { tip_axis: Vec3::FORWARD, ..settings };
    // A lone bone pointing forward, like a soft part on a body.
    let mut rig = Rig::new(&[Vec3::ZERO], 1, Vec3::FORWARD, settings);
    rig.run(1.0, 60.0);
    let rest = v(0.0, 2.0, 0.0);
    assert_near(rig.bones(0)[0], rest, 1e-4, "at rest nothing sags");
    // The body hops up by 5 cm: the bone lags, overshoots and settles.
    let character = rig.character;
    rig.frame_with(1.0 / 60.0, |s| Rig::move_character(s, character, v(0.0, 0.05, 0.0)));
    let (mut lowest, mut highest) = (0.0f32, 0.0f32);
    for _ in 0..60 {
        rig.frame(1.0 / 60.0);
        let offset = rig.bones(0)[0].y - 2.05;
        (lowest, highest) = (lowest.min(offset), highest.max(offset));
    }
    assert!(lowest < -0.01 && highest > 0.005, "{lowest} {highest}");
    rig.run(3.0, 60.0);
    assert_near(rig.bones(0)[0], v(0.0, 2.05, 0.0), 2e-3, "settled");
    // The bone's own position is what moved, and the restore puts it back.
    rig.frame_with(1.0 / 60.0, |s| Rig::move_character(s, character, v(0.0, 0.12, 0.0)));
    let bone = rig.chains[0][0];
    assert!((rig.scene.transform(bone).local_position - v(0.0, 2.0, 0.0)).length() > 0.01);
    rig.system.restore(&mut rig.scene);
    assert_eq!(rig.scene.transform(bone).local_position, v(0.0, 2.0, 0.0));
}

#[test]
fn spring_limit_is_smaller_along_the_axis() {
    let reach = |ratio: f32, step: Vec3| {
        let settings = Cloth {
            cloth_type: CLOTH_SPRING,
            spring_stiffness: 0.01,
            spring_limit: 0.05,
            spring_normal_ratio: ratio,
            spring_axis: Vec3::FORWARD,
            teleport_distance: 0.0,
            movement_speed_limit: 0.0,
            ..Cloth::default()
        };
        let mut rig = Rig::new(&[Vec3::ZERO], 1, Vec3::FORWARD, settings);
        rig.run(0.2, 60.0);
        let character = rig.character;
        rig.frame_with(1.0 / 60.0, |s| Rig::move_character(s, character, step));
        // How far it gets from its place: in all, and along the axis.
        let (mut most, mut axial) = (0.0f32, 0.0f32);
        for _ in 0..10 {
            rig.frame(1.0 / 60.0);
            let offset = rig.bones(0)[0] - (v(0.0, 2.0, 0.0) + step);
            (most, axial) = (most.max(offset.length()), axial.max(offset.z.abs()));
        }
        (most, axial)
    };
    let (across, _) = reach(0.2, v(0.3, 0.0, 0.0));
    let (_, along) = reach(0.2, v(0.0, 0.0, 0.3));
    assert!(across > 0.03 && across <= 0.0505, "across {across}");
    assert!(along > 0.005 && along <= 0.0105, "along {along}");
    let (_, flat) = reach(0.0, v(0.0, 0.0, 0.3));
    assert!(flat < 1e-4, "flat {flat}");
}

#[test]
fn wind_blows_the_chain() {
    let mut rig = Rig::chain(4, limp());
    // Blowing along +Z.
    let zone = WindZone { main: 8.0, turbulence: 0.0, pulse_magnitude: 0.0, ..WindZone::default() };
    let wind = [WindSource { component: 1, position: Vec3::ZERO, rotation: Quat::IDENTITY, zone }];
    for _ in 0..180 {
        rig.system.restore(&mut rig.scene);
        let env = Environment { gravity: GRAVITY, wind: &wind, time: 0.0, camera: None };
        rig.system.update(&mut rig.db, &mut rig.scene, &env, 1.0 / 60.0);
    }
    assert!(rig.bones(0)[3].z > 0.2, "{:?}", rig.bones(0)[3]);
    // Not felt with the cloth's wind off.
    rig.settings().wind = 0.0;
    for _ in 0..240 {
        rig.system.restore(&mut rig.scene);
        let env = Environment { gravity: GRAVITY, wind: &wind, time: 0.0, camera: None };
        rig.system.update(&mut rig.db, &mut rig.scene, &env, 1.0 / 60.0);
    }
    assert!(rig.bones(0)[3].z.abs() < 0.02, "{:?}", rig.bones(0)[3]);
}

#[test]
fn a_paused_cloth_keeps_its_shape_and_goes_with_its_object() {
    let mut rig = Rig::chain(4, Cloth { inertia: 1.0, ..limp() });
    rig.run(0.2, 60.0);
    // Paused in the middle of the fall.
    rig.settings().paused = true;
    rig.frame(1.0 / 60.0);
    let (bones, particles) = (rig.bones(0), rig.particles());
    assert!(bones[3].y < 1.9 && bones[3].x > 0.1, "swinging: {:?}", bones[3]);
    rig.settings().add_velocity(v(0.0, 0.0, 3.0), false);
    rig.run(1.0, 60.0);
    // Nothing moves, to the last bit, and the push waits.
    assert_eq!((rig.bones(0), rig.particles()), (bones.clone(), particles));
    assert!(rig.settings().commands.add_velocity.z > 0.0);
    rig.settings().commands = Default::default();
    // Turned and moved farther than a teleport, in the default Reset mode: the shape rides along.
    let character = rig.character;
    let turn = Quat::angle_axis(120.0, Vec3::UP);
    rig.frame_with(1.0 / 60.0, |s| {
        s.transform_mut(character).local_rotation = turn;
        s.transform_mut(character).local_position = v(10.0, 0.0, 0.0);
    });
    let carried: Vec<Vec3> = bones.iter().map(|&p| v(10.0, 0.0, 0.0) + turn.rotate(p)).collect();
    for (now, expected) in rig.bones(0).into_iter().zip(&carried) {
        assert_near(now, *expected, 1e-4, "carried");
    }
    // Running again it goes on from there, without a jump.
    rig.settings().paused = false;
    rig.frame(1.0 / 60.0);
    for (now, before) in rig.bones(0).into_iter().zip(&carried) {
        assert_near(now, *before, 0.05, "goes on");
    }
    rig.run(3.0, 60.0);
    assert!(rig.bones(0)[3].y < 2.0 - SEGMENT * 2.5, "hangs again: {:?}", rig.bones(0)[3]);
    // A reset shows the pose at once, paused or not.
    rig.settings().paused = true;
    rig.settings().commands.reset = true;
    rig.frame(1.0 / 60.0);
    let pose = v(10.0, 0.0, 0.0) + turn.rotate(v(SEGMENT * 3.0, 2.0, 0.0));
    assert_near(rig.bones(0)[3], pose, 1e-4, "reset");
    rig.run(0.5, 60.0);
    assert_near(rig.bones(0)[3], pose, 1e-4, "stays");
}

#[test]
fn a_cloth_paused_from_the_start_shows_the_pose() {
    let mut rig = Rig::chain(4, Cloth { paused: true, ..limp() });
    rig.run(1.0, 60.0);
    assert_near(rig.bones(0)[3], v(SEGMENT * 3.0, 2.0, 0.0), 1e-5, "pose");
    rig.settings().paused = false;
    rig.run(3.0, 60.0);
    assert!(rig.bones(0)[3].y < 2.0 - SEGMENT * 2.5, "falls: {:?}", rig.bones(0)[3]);
}

#[test]
fn scripts_push_and_reset_the_cloth() {
    let mut rig = Rig::chain(4, limp());
    rig.run(3.0, 60.0);
    rig.settings().add_velocity(v(0.0, 0.0, 3.0), false);
    rig.run(0.1, 60.0);
    assert!(rig.bones(0)[3].z > 0.1, "{:?}", rig.bones(0)[3]);
    assert_eq!(rig.settings().commands, Default::default(), "applied once");
    // A frame too short for a step keeps the velocity for the next one.
    rig.run(3.0, 60.0);
    rig.settings().add_velocity(v(0.0, 0.0, 3.0), true);
    rig.frame(1e-4);
    assert!(rig.settings().commands.set_velocity.is_some());
    rig.run(0.1, 60.0);
    assert!(rig.settings().commands.set_velocity.is_none() && rig.bones(0)[3].z > 0.1);
    rig.settings().commands.reset = true;
    rig.frame(1.0 / 60.0);
    assert_near(rig.bones(0)[3], v(SEGMENT * 3.0, 2.0, 0.0), 0.02, "reset to the pose");
}

#[test]
fn distance_culling_pauses_far_cloth_and_resumes_when_near() {
    let mut rig = Rig::chain(4, Cloth { cull_distance: 5.0, ..limp() });
    // Far from the camera (distance 50 > cull_distance 5): stays rigidly at the initial pose.
    for _ in 0..60 {
        rig.system.restore(&mut rig.scene);
        let env = Environment { gravity: GRAVITY, wind: &[], time: 0.0, camera: Some(v(50.0, 0.0, 0.0)) };
        rig.system.update(&mut rig.db, &mut rig.scene, &env, 1.0 / 60.0);
    }
    assert_near(rig.bones(0)[3], v(SEGMENT * 3.0, 2.0, 0.0), 1e-5, "culled stays at pose");

    // Moving camera within range (distance 1 < 5): cloth resumes falling smoothly under gravity.
    for _ in 0..180 {
        rig.system.restore(&mut rig.scene);
        let env = Environment { gravity: GRAVITY, wind: &[], time: 0.0, camera: Some(v(1.0, 0.0, 0.0)) };
        rig.system.update(&mut rig.db, &mut rig.scene, &env, 1.0 / 60.0);
    }
    assert!(rig.bones(0)[3].y < 2.0 - SEGMENT * 2.5, "resumed cloth should droop: {:?}", rig.bones(0)[3]);
}

#[test]
fn many_independent_cloths_simulate_in_parallel() {
    let mut scene = zengine_scene::Scene::new();
    let mut db = zengine_assets::AssetDatabase::new();
    let mut system = zengine_cloth::ClothSystem::new();
    let mut tip_bones = Vec::new();
    for i in 0..8 {
        let character = scene.create(&format!("Char{i}"), None);
        scene.transform_mut(character).local_position = v(i as f32 * 3.0, 0.0, 0.0);
        let mut parent = character;
        let mut root_bone = 0;
        for b in 0..4 {
            let bone = scene.create(&format!("B{i}_{b}"), Some(parent));
            scene.transform_mut(bone).local_position = if b == 0 { v(0.0, 2.0, 0.0) } else { v(SEGMENT, 0.0, 0.0) };
            if b == 0 {
                root_bone = bone;
            }
            parent = bone;
        }
        tip_bones.push(parent);
        scene.add(character, Cloth { root_bones: vec![root_bone], ..limp() });
    }
    for f in 0..120 {
        system.restore(&mut scene);
        let env = Environment { gravity: GRAVITY, wind: &[], time: f as f32 / 60.0, camera: None };
        system.update(&mut db, &mut scene, &env, 1.0 / 60.0);
    }
    let y0 = scene.position(tip_bones[0]).y;
    assert!(y0 < 2.0 - SEGMENT * 2.0, "parallel cloth should droop under gravity: y={y0}");
    for (i, &tip) in tip_bones.iter().enumerate() {
        assert!((scene.position(tip).y - y0).abs() < 1e-4, "cloth {i} diverged: {} vs {y0}", scene.position(tip).y);
    }
}
