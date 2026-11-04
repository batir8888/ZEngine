//! The probes that follow the camera: rooms get dark, light bounces, sky and objects change what they hold.

use std::sync::Arc;

use zengine_assets::{Material, Mesh, Texture, TextureFormat, Vertex};
use zengine_gi::SkyImage;
use zengine_gi::realtime::{COUNTS, RealtimeGi, RtLight, RtObject, SPACINGS};
use zengine_math::{Aabb, Color, Mat4, Quat, Vec2, Vec3};

const UP: Vec3 = Vec3::UP;

/// A unit cube around the origin, faces outwards.
fn cube() -> Arc<Mesh> {
    let mut vertices = Vec::new();
    let mut indices = Vec::new();
    for (n, u, v) in [
        (Vec3::new(1.0, 0.0, 0.0), Vec3::new(0.0, 1.0, 0.0), Vec3::new(0.0, 0.0, 1.0)),
        (Vec3::new(-1.0, 0.0, 0.0), Vec3::new(0.0, 0.0, 1.0), Vec3::new(0.0, 1.0, 0.0)),
        (Vec3::new(0.0, 1.0, 0.0), Vec3::new(0.0, 0.0, 1.0), Vec3::new(1.0, 0.0, 0.0)),
        (Vec3::new(0.0, -1.0, 0.0), Vec3::new(1.0, 0.0, 0.0), Vec3::new(0.0, 0.0, 1.0)),
        (Vec3::new(0.0, 0.0, 1.0), Vec3::new(1.0, 0.0, 0.0), Vec3::new(0.0, 1.0, 0.0)),
        (Vec3::new(0.0, 0.0, -1.0), Vec3::new(0.0, 1.0, 0.0), Vec3::new(1.0, 0.0, 0.0)),
    ] {
        let first = vertices.len() as u32;
        for (a, b) in [(-0.5, -0.5), (0.5, -0.5), (0.5, 0.5), (-0.5, 0.5)] {
            let position = n * 0.5 + u * a + v * b;
            vertices.push(Vertex { position, normal: n, uv: Vec2::new(0.0, 0.0) });
        }
        indices.extend([first, first + 1, first + 2, first, first + 2, first + 3]);
    }
    let bounds = Aabb { min: Vec3::new(-0.5, -0.5, -0.5), max: Vec3::new(0.5, 0.5, 0.5) };
    Arc::new(Mesh { vertices, indices, bounds, ..Default::default() })
}

fn material(color: Color, emission: Color) -> Arc<Material> {
    Arc::new(Material { color, emission, ..Default::default() })
}

fn block(id: u64, mesh: &Arc<Mesh>, material: &Arc<Material>, centre: Vec3, size: Vec3) -> RtObject {
    RtObject {
        id,
        mesh: mesh.clone(),
        material: Some(material.clone()),
        albedo_map: None,
        emission_map: None,
        tint: Color::WHITE,
        world: Mat4::trs(centre, Quat::IDENTITY, size),
    }
}

/// A closed room of inner size 8 x 4 x 8 around (0, 2, 0), with walls `thick`; `hole` leaves out a part of the +x wall.
fn room(mesh: &Arc<Mesh>, m: &Arc<Material>, thick: f32, hole: bool) -> Vec<RtObject> {
    let (w, h, t) = (8.0, 4.0, thick);
    let span = w + 2.0 * t;
    let mut v = vec![
        block(1, mesh, m, Vec3::new(0.0, -t * 0.5, 0.0), Vec3::new(span, t, span)),
        block(2, mesh, m, Vec3::new(0.0, h + t * 0.5, 0.0), Vec3::new(span, t, span)),
        block(3, mesh, m, Vec3::new(-(w + t) * 0.5, h * 0.5, 0.0), Vec3::new(t, h, span)),
        block(4, mesh, m, Vec3::new(0.0, h * 0.5, (w + t) * 0.5), Vec3::new(span, h, t)),
        block(5, mesh, m, Vec3::new(0.0, h * 0.5, -(w + t) * 0.5), Vec3::new(span, h, t)),
    ];
    let wall = Vec3::new((w + t) * 0.5, h * 0.5, 0.0);
    if hole {
        // A wall with a window of 2 x 2 in its middle.
        v.push(block(6, mesh, m, wall + Vec3::new(0.0, 0.0, 3.0), Vec3::new(t, h, 4.0)));
        v.push(block(7, mesh, m, wall + Vec3::new(0.0, 0.0, -3.0), Vec3::new(t, h, 4.0)));
        v.push(block(8, mesh, m, wall + Vec3::new(0.0, 1.5, 0.0), Vec3::new(t, 1.0, 2.0)));
        v.push(block(9, mesh, m, wall + Vec3::new(0.0, -1.5, 0.0), Vec3::new(t, 1.0, 2.0)));
    } else {
        v.push(block(6, mesh, m, wall, Vec3::new(t, h, span)));
    }
    v
}

fn white_sky() -> Arc<SkyImage> {
    Arc::new(SkyImage::atmosphere(Vec3::new(0.3, 0.8, 0.5), [1.0; 3]))
}

fn settle(gi: &mut RealtimeGi) {
    let mut guard = 0;
    while !gi.settled() {
        gi.step(4096);
        guard += 1;
        assert!(guard < 200, "keeps tracing");
    }
    gi.take_changes();
}

/// The value of a half float.
fn half(b: &[u8]) -> f32 {
    let bits = u16::from_le_bytes([b[0], b[1]]);
    let (exp, frac) = ((bits >> 10) & 31, (bits & 1023) as f32 / 1024.0);
    let v = if exp == 0 { frac * 2f32.powi(-14) } else { (1.0 + frac) * 2f32.powi(exp as i32 - 15) };
    if bits >> 15 == 1 { -v } else { v }
}

/// Texel `at` of a grid's bytes, as four numbers.
fn texel(bytes: &[u8], at: usize) -> [f32; 4] {
    [0, 1, 2, 3].map(|c| half(&bytes[(at * 4 + c) * 2..]))
}

/// The texel of grid `k` at a place: the nearest probe's, or the cell that has it for its first probe.
fn texel_at(gi: &RealtimeGi, k: usize, p: Vec3) -> usize {
    let q = (p - gi.cascade(k).origin()) * (1.0 / SPACINGS[k]);
    (q.z.floor() as usize * COUNTS[1] + q.y.floor() as usize) * COUNTS[0] + q.x.floor() as usize
}

fn luma(c: [f32; 3]) -> f32 {
    0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2]
}

#[test]
fn a_closed_room_gets_no_light_from_the_sky() {
    let mesh = cube();
    let grey = material(Color::rgba(0.7, 0.7, 0.7, 1.0), Color::BLACK);
    let inside = Vec3::new(0.0, 1.5, 0.0);
    let sky = white_sky();
    let open = luma(sky.ambient_at(UP));
    let mut gi = RealtimeGi::new(inside, sky);
    gi.set_objects(room(&mesh, &grey, 0.4, false));
    settle(&mut gi);
    let dark = luma(gi.light(inside, UP));
    assert!(dark < open * 0.03, "{dark} of {open}");
    // Outside, the probes of the next grid see the sky.
    let out = gi.light(Vec3::new(14.0, 6.0, 0.0), UP);
    assert!(luma(out) > open * 0.5, "{out:?} of {open}");
}

#[test]
fn a_window_lets_the_sky_in_and_a_lit_floor_bounces_light() {
    let mesh = cube();
    let white = material(Color::rgba(0.8, 0.8, 0.8, 1.0), Color::BLACK);
    let inside = Vec3::new(1.0, 1.5, 0.0);
    let sky = white_sky();
    let open = luma(sky.ambient_at(UP));
    let mut gi = RealtimeGi::new(inside, sky);
    gi.set_objects(room(&mesh, &white, 0.4, true));
    settle(&mut gi);
    let near_window = luma(gi.light(Vec3::new(3.0, 1.5, 0.0), Vec3::new(1.0, 0.0, 0.0)));
    let far_corner = luma(gi.light(Vec3::new(-3.0, 1.5, 3.0), Vec3::new(1.0, 0.0, 0.0)));
    assert!(near_window > open * 0.2, "{near_window} of {open}");
    assert!(far_corner < near_window, "{far_corner} against {near_window}");
    assert!(far_corner > open * 0.01, "{far_corner}");

    // A sun through the window: its spot on the floor lights the ceiling above.
    let before = luma(gi.light(Vec3::new(1.0, 3.0, 0.0), Vec3::new(0.0, -1.0, 0.0)));
    gi.set_lights(vec![RtLight {
        kind: 0,
        position: Vec3::ZERO,
        direction: Vec3::new(-0.8, -0.6, 0.0).normalize(),
        color: [3.0; 3],
        range: 0.0,
        cos_half: 0.0,
        cos_inner: 1.0,
        inverse_square: false,
        shadows: true,
    }]);
    settle(&mut gi);
    let after = luma(gi.light(Vec3::new(1.0, 3.0, 0.0), Vec3::new(0.0, -1.0, 0.0)));
    assert!(after > before * 1.5 && after > 0.05, "{after} against {before}");
}

#[test]
fn colour_bleeds_from_a_wall() {
    let mesh = cube();
    let white = material(Color::rgba(0.8, 0.8, 0.8, 1.0), Color::BLACK);
    let glow = material(Color::rgba(0.0, 0.0, 0.0, 1.0), Color::rgba(1.0, 0.0, 0.0, 1.0));
    let inside = Vec3::new(0.0, 1.5, 0.0);
    let mut objects = room(&mesh, &white, 0.4, false);
    objects.push(block(20, &mesh, &glow, Vec3::new(0.0, 1.5, 2.0), Vec3::new(1.0, 1.0, 1.0)));
    let mut gi = RealtimeGi::new(inside, white_sky());
    gi.set_objects(objects);
    settle(&mut gi);
    let towards = gi.light(Vec3::new(0.0, 1.5, 0.5), Vec3::new(0.0, 0.0, 1.0));
    assert!(towards[0] > 0.1 && towards[0] > towards[1] * 5.0, "{towards:?}");
    let away = gi.light(Vec3::new(0.0, 1.5, 0.5), Vec3::new(0.0, 0.0, -1.0));
    assert!(towards[0] > away[0], "{towards:?} against {away:?}");
}

#[test]
fn probes_inside_a_thick_wall_take_the_light_of_their_neighbours() {
    let mesh = cube();
    let white = material(Color::rgba(0.8, 0.8, 0.8, 1.0), Color::BLACK);
    let sky = white_sky();
    let open = luma(sky.ambient_at(UP));
    let mut gi = RealtimeGi::new(Vec3::new(0.0, 1.5, 0.0), sky);
    // A block in the open, far thicker than the probes' spacing.
    gi.set_objects(vec![
        block(1, &mesh, &white, Vec3::new(0.0, -0.5, 0.0), Vec3::new(60.0, 1.0, 60.0)),
        block(2, &mesh, &white, Vec3::new(0.0, 3.0, 0.0), Vec3::new(6.0, 6.0, 6.0)),
    ]);
    settle(&mut gi);
    let deep = gi.light(Vec3::new(0.0, 3.0, 0.0), UP);
    assert!(luma(deep) < open * 3.0, "{deep:?}");
    let beside = gi.light(Vec3::new(5.0, 1.0, 0.0), UP);
    assert!(luma(beside) > open * 0.3, "{beside:?} of {open}");
}

#[test]
fn moving_an_object_only_renews_what_is_around_it() {
    let mesh = cube();
    let white = material(Color::rgba(0.8, 0.8, 0.8, 1.0), Color::BLACK);
    let floor = block(1, &mesh, &white, Vec3::new(0.0, -0.5, 0.0), Vec3::new(40.0, 1.0, 40.0));
    let boulder = block(2, &mesh, &white, Vec3::new(3.0, 1.0, 0.0), Vec3::new(2.0, 2.0, 2.0));
    let mut gi = RealtimeGi::new(Vec3::new(0.0, 1.5, 0.0), white_sky());
    assert!(gi.set_objects(vec![floor.clone(), boulder.clone()]));
    settle(&mut gi);
    assert!(!gi.set_objects(vec![floor.clone(), boulder.clone()]), "nothing changed");
    assert!(gi.settled());

    let at = Vec3::new(3.0, 0.2, 2.0);
    let shaded = luma(gi.light(at, Vec3::new(0.0, 0.0, -1.0)));
    let mut moved = boulder.clone();
    moved.world = Mat4::trs(Vec3::new(-10.0, 1.0, 0.0), Quat::IDENTITY, Vec3::new(2.0, 2.0, 2.0));
    assert!(gi.set_objects(vec![floor, moved]));
    assert!(!gi.settled());
    let mut steps = 0;
    while !gi.settled() {
        steps += gi.step(1);
    }
    gi.take_changes();
    // Far fewer updates than all the probes.
    assert!(steps < 3 * COUNTS.iter().product::<usize>() / 2, "{steps}");
    let free = luma(gi.light(at, Vec3::new(0.0, 0.0, -1.0)));
    assert!(free > shaded * 1.1, "{free} against {shaded}");
}

/// Until nothing is left to trace, for as long as it may take.
fn converge(gi: &mut RealtimeGi) {
    let mut guard = 0;
    while !gi.converged() {
        gi.step(4096);
        guard += 1;
        assert!(guard < 400, "keeps tracing");
    }
    gi.take_changes();
}

/// A closed room of inner size 14 x 4 x 10 with a door in its +x wall, the light far from it being all that comes through.
fn long_room(mesh: &Arc<Mesh>, m: &Arc<Material>) -> Vec<RtObject> {
    let (t, h) = (0.4, 4.0);
    vec![
        block(1, mesh, m, Vec3::new(0.0, -t * 0.5, 0.0), Vec3::new(14.8, t, 10.8)),
        block(2, mesh, m, Vec3::new(0.0, h + t * 0.5, 0.0), Vec3::new(14.8, t, 10.8)),
        block(3, mesh, m, Vec3::new(-7.2, h * 0.5, 0.0), Vec3::new(t, h, 10.8)),
        block(4, mesh, m, Vec3::new(0.0, h * 0.5, 5.2), Vec3::new(14.8, h, t)),
        block(5, mesh, m, Vec3::new(0.0, h * 0.5, -5.2), Vec3::new(14.8, h, t)),
        block(6, mesh, m, Vec3::new(7.2, h * 0.5, 3.0), Vec3::new(t, h, 4.0)),
        block(7, mesh, m, Vec3::new(7.2, h * 0.5, -3.0), Vec3::new(t, h, 4.0)),
        block(8, mesh, m, Vec3::new(7.2, 3.2, 0.0), Vec3::new(t, 1.6, 2.0)),
    ]
}

/// The door of `long_room`, turned around its hinge at the wall's outer face.
fn door(mesh: &Arc<Mesh>, m: &Arc<Material>, degrees: f32) -> RtObject {
    let turn = Quat::euler(Vec3::new(0.0, degrees, 0.0));
    let hinge = Vec3::new(7.4, 0.0, -1.0);
    let centre = hinge + turn.rotate(Vec3::new(-0.2, 1.2, 1.0));
    RtObject { id: 9, world: Mat4::trs(centre, turn, Vec3::new(0.4, 2.4, 2.0)), ..block(9, mesh, m, centre, Vec3::ONE) }
}

#[test]
fn a_door_that_opens_lights_the_room_behind_it() {
    let mesh = cube();
    let white = material(Color::rgba(0.8, 0.8, 0.8, 1.0), Color::BLACK);
    let camera = Vec3::new(0.0, 1.5, 0.0);
    let far = Vec3::new(-5.0, 1.5, 0.0);
    let toward_door = Vec3::new(1.0, 0.0, 0.0);
    let scene = |degrees: f32| {
        let mut v = long_room(&mesh, &white);
        v.push(door(&mesh, &white, degrees));
        v
    };
    // What the far end holds when the door has always been open.
    let mut open = RealtimeGi::new(camera, white_sky());
    open.set_objects(scene(-100.0));
    converge(&mut open);
    let wanted = luma(open.light(far, toward_door));

    let mut gi = RealtimeGi::new(camera, white_sky());
    gi.set_objects(scene(0.0));
    converge(&mut gi);
    let closed = luma(gi.light(far, toward_door));
    assert!(wanted > closed * 2.0 + 1e-3, "the far end has to depend on the door: {closed} against {wanted}");
    // It swings open bit by bit: at no moment does its box differ much from the one before.
    for degrees in 1..=20 {
        gi.set_objects(scene(degrees as f32 * -5.0));
        gi.step(64);
    }
    converge(&mut gi);
    let now = luma(gi.light(far, toward_door));
    assert!(now > closed + (wanted - closed) * 0.5, "{now}: {closed} closed, {wanted} when always open");
}

#[test]
fn small_things_moving_leave_far_probes_alone() {
    let mesh = cube();
    let white = material(Color::rgba(0.8, 0.8, 0.8, 1.0), Color::BLACK);
    let floor = block(1, &mesh, &white, Vec3::new(0.0, -0.5, 0.0), Vec3::new(40.0, 1.0, 40.0));
    let ball = |x: f32| block(2, &mesh, &white, Vec3::new(x, 0.5, 0.0), Vec3::new(0.1, 0.1, 0.1));
    let mut gi = RealtimeGi::new(Vec3::new(0.0, 1.5, 0.0), white_sky());
    gi.set_objects(vec![floor.clone(), ball(0.0)]);
    converge(&mut gi);
    let far = Vec3::new(10.0, 0.5, 8.0);
    let before = gi.stats().updates;
    let updates = gi.cascade(0).updates_at(far);
    for i in 1..20 {
        gi.set_objects(vec![floor.clone(), ball(i as f32 * 0.1)]);
    }
    assert_eq!(gi.cascade(0).updates_at(far), updates);
    converge(&mut gi);
    // Only what is around it, however often: a sweep alone would look at all of the grids.
    let traced = gi.stats().updates - before;
    assert!(traced < COUNTS.iter().product::<usize>() as u64, "{traced}");
}

fn sun_light() -> RtLight {
    RtLight {
        kind: 0,
        position: Vec3::ZERO,
        direction: Vec3::new(-0.3, -0.8, 0.5).normalize(),
        color: [3.0, 3.0, 3.0],
        range: 10.0,
        cos_half: 0.0,
        cos_inner: 1.0,
        inverse_square: false,
        shadows: true,
    }
}

#[test]
fn a_light_that_only_wavers_or_changes_what_does_not_count_makes_no_work() {
    let mesh = cube();
    let white = material(Color::rgba(0.8, 0.8, 0.8, 1.0), Color::BLACK);
    let mut gi = RealtimeGi::new(Vec3::new(1.0, 1.5, 0.0), white_sky());
    gi.set_objects(room(&mesh, &white, 0.4, true));
    gi.set_lights(vec![sun_light()]);
    converge(&mut gi);
    assert!(gi.converged());
    // A sun has no place, and a tiny difference in its colour is as good as none.
    let mut moved = sun_light();
    moved.position = Vec3::new(50.0, 2.0, 1.0);
    moved.range = 3.0;
    moved.color = [3.0, 3.01, 3.0];
    gi.set_lights(vec![moved]);
    assert!(gi.converged());

    // So is a point light's direction.
    let lamp = RtLight { kind: 1, position: Vec3::new(0.0, 2.0, 0.0), range: 5.0, ..sun_light() };
    gi.set_lights(vec![lamp]);
    converge(&mut gi);
    let mut turned = lamp;
    turned.direction = Vec3::new(1.0, 0.0, 0.0);
    turned.position = Vec3::new(0.001, 2.0, 0.0);
    gi.set_lights(vec![turned]);
    assert!(gi.converged());
}

#[test]
fn a_light_creeping_along_is_noticed_in_the_end() {
    let mesh = cube();
    let white = material(Color::rgba(0.8, 0.8, 0.8, 1.0), Color::BLACK);
    let mut gi = RealtimeGi::new(Vec3::new(1.0, 1.5, 0.0), white_sky());
    gi.set_objects(room(&mesh, &white, 0.4, true));
    gi.set_lights(vec![sun_light()]);
    converge(&mut gi);
    // Every step on its own is nothing.
    let mut noticed = false;
    for i in 1..200 {
        let mut l = sun_light();
        l.color = [3.0 - i as f32 * 0.002; 3];
        gi.set_lights(vec![l]);
        noticed |= !gi.converged();
    }
    assert!(noticed);
}

#[test]
fn a_lamp_only_renews_what_it_reaches() {
    let mesh = cube();
    let white = material(Color::rgba(0.8, 0.8, 0.8, 1.0), Color::BLACK);
    let floor = block(1, &mesh, &white, Vec3::new(0.0, -0.5, 0.0), Vec3::new(40.0, 1.0, 40.0));
    let lamp = RtLight { kind: 1, position: Vec3::new(-6.0, 1.0, 0.0), range: 2.0, ..sun_light() };
    let mut gi = RealtimeGi::new(Vec3::new(0.0, 1.5, 0.0), white_sky());
    gi.set_objects(vec![floor]);
    gi.set_lights(vec![lamp]);
    converge(&mut gi);
    let far = Vec3::new(10.0, 0.5, 8.0);
    let (near, far_updates) = (Vec3::new(-6.0, 0.5, 0.0), gi.cascade(0).updates_at(far));
    let near_updates = gi.cascade(0).updates_at(near);
    let mut brighter = lamp;
    brighter.color = [9.0; 3];
    gi.set_lights(vec![brighter]);
    assert_eq!(gi.cascade(0).updates_at(far), far_updates, "out of its reach");
    assert!(gi.cascade(0).updates_at(near) < near_updates, "within its reach");
}

#[test]
fn a_new_sky_that_gives_the_same_light_changes_nothing() {
    let mesh = cube();
    let white = material(Color::rgba(0.8, 0.8, 0.8, 1.0), Color::BLACK);
    let mut gi = RealtimeGi::new(Vec3::new(1.0, 1.5, 0.0), white_sky());
    gi.set_objects(room(&mesh, &white, 0.4, true));
    converge(&mut gi);
    gi.set_sky(white_sky());
    assert!(gi.converged());
    // Another sun means other light.
    gi.set_sky(Arc::new(SkyImage::atmosphere(Vec3::new(-0.8, 0.1, 0.2), [1.0, 0.5, 0.2])));
    assert!(!gi.converged());
}

#[test]
fn another_light_leaves_empty_air_empty() {
    let mesh = cube();
    let white = material(Color::rgba(0.8, 0.8, 0.8, 1.0), Color::BLACK);
    let mut gi = RealtimeGi::new(Vec3::new(1.0, 1.5, 0.0), white_sky());
    gi.set_objects(room(&mesh, &white, 0.4, true));
    converge(&mut gi);
    let empty = gi.stats().empty;
    assert!(empty > 0);
    gi.set_lights(vec![sun_light()]);
    converge(&mut gi);
    assert_eq!(gi.stats().empty, empty, "they got traced");
}

#[test]
fn what_is_ahead_gets_its_light_first() {
    let mesh = cube();
    let white = material(Color::rgba(0.8, 0.8, 0.8, 1.0), Color::BLACK);
    let camera = Vec3::new(0.0, 1.5, 0.0);
    let mut gi = RealtimeGi::new(camera, white_sky());
    gi.set_forward(Vec3::new(1.0, 0.0, 0.0));
    gi.set_objects(vec![block(1, &mesh, &white, Vec3::new(0.0, -0.5, 0.0), Vec3::new(80.0, 1.0, 80.0))]);
    gi.step(1500);
    let (ahead, behind) = (camera + Vec3::new(6.0, 0.0, 0.0), camera + Vec3::new(-6.0, 0.0, 0.0));
    assert!(gi.cascade(0).updates_at(ahead) > gi.cascade(0).updates_at(behind));
}

fn texture(rgba: [u8; 4]) -> Arc<Texture> {
    Arc::new(Texture { width: 2, height: 2, srgb: true, rgba: rgba.repeat(4), ..Default::default() })
}

fn with_map(id: u64, mesh: &Arc<Mesh>, m: &Arc<Material>, map: &Arc<Texture>, centre: Vec3, size: Vec3) -> RtObject {
    RtObject { albedo_map: Some(map.clone()), ..block(id, mesh, m, centre, size) }
}

#[test]
fn light_comes_through_the_holes_of_a_cutout_ceiling_only() {
    let mesh = cube();
    let white = material(Color::rgba(0.8, 0.8, 0.8, 1.0), Color::BLACK);
    let fence = Arc::new(Material { blend_mode: 1, color: Color::rgba(0.8, 0.8, 0.8, 1.0), ..Default::default() });
    let inside = Vec3::new(0.0, 1.5, 0.0);
    let run = |alpha: u8| {
        let mut objects = room(&mesh, &white, 0.4, false);
        objects.retain(|o| o.id != 2);
        objects.push(with_map(
            2,
            &mesh,
            &fence,
            &texture([200, 200, 200, alpha]),
            Vec3::new(0.0, 4.2, 0.0),
            Vec3::new(8.8, 0.4, 8.8),
        ));
        let mut gi = RealtimeGi::new(inside, white_sky());
        gi.set_objects(objects);
        settle(&mut gi);
        luma(gi.light(inside, UP))
    };
    let (holes, solid) = (run(0), run(255));
    assert!(holes > solid * 4.0 + 1e-3, "{holes} through holes, {solid} through none");
}

#[test]
fn a_cutout_is_no_wall_for_the_cells_it_crosses() {
    let mesh = cube();
    let white = material(Color::rgba(0.8, 0.8, 0.8, 1.0), Color::BLACK);
    let run = |blend_mode: i32| {
        let m = Arc::new(Material { blend_mode, color: Color::rgba(0.8, 0.8, 0.8, 1.0), ..Default::default() });
        let map = texture([200, 200, 200, 255]);
        // Thin and in the middle of the cells along z: the sun is on one side only.
        let fence = with_map(2, &mesh, &m, &map, Vec3::new(0.0, 2.0, 0.5), Vec3::new(30.0, 8.0, 0.1));
        let floor = block(1, &mesh, &white, Vec3::new(0.0, -0.5, 0.0), Vec3::new(40.0, 1.0, 40.0));
        let mut gi = RealtimeGi::new(Vec3::new(0.0, 1.5, 0.0), white_sky());
        gi.set_objects(vec![floor, fence]);
        settle(&mut gi);
        let (mut rows, mut bytes) = (<[Vec<u8>; 3]>::default(), Vec::new());
        gi.texels(0, &mut rows);
        gi.cell_walls(0, &mut bytes);
        let at = texel_at(&gi, 0, Vec3::new(0.0, 2.5, 0.2));
        texel(&bytes, at)[2]
    };
    assert!(run(0) < 1.5, "an opaque one is a wall");
    assert!(run(1) > 1.5, "a cutout one is not");
}

#[test]
fn a_compressed_map_gives_its_colour_to_the_bounce() {
    let mesh = cube();
    let white = material(Color::rgba(0.9, 0.9, 0.9, 1.0), Color::BLACK);
    // One block of BC1, pure red: both end colours 0xF800, all texels the first.
    let red = Arc::new(Texture {
        width: 4,
        height: 4,
        srgb: true,
        format: TextureFormat::Bc1,
        mips: vec![vec![0x00, 0xF8, 0x00, 0xF8, 0, 0, 0, 0]],
        ..Default::default()
    });
    let lamp = RtLight { kind: 1, position: Vec3::new(0.0, 2.0, 0.0), range: 8.0, shadows: false, ..sun_light() };
    let inside = Vec3::new(0.0, 1.5, 0.0);
    let mut objects = room(&mesh, &white, 0.4, false);
    objects.push(with_map(20, &mesh, &white, &red, Vec3::new(0.0, 2.0, 2.0), Vec3::new(3.0, 3.0, 1.0)));
    let mut gi = RealtimeGi::new(inside, white_sky());
    gi.set_objects(objects);
    gi.set_lights(vec![lamp]);
    settle(&mut gi);
    let towards = gi.light(Vec3::new(0.0, 2.0, 0.7), Vec3::new(0.0, 0.0, 1.0));
    assert!(towards[0] > towards[1] * 1.5, "{towards:?}");
}

#[test]
fn threads_find_what_one_finds() {
    let mesh = cube();
    let white = material(Color::rgba(0.8, 0.8, 0.8, 1.0), Color::BLACK);
    let inside = Vec3::new(1.0, 1.5, 0.0);
    let run = |threads: usize| {
        let mut gi = RealtimeGi::new(inside, white_sky());
        gi.set_objects(room(&mesh, &white, 0.4, true));
        gi.set_lights(vec![sun_light()]);
        let mut guard = 0;
        while !gi.settled() {
            gi.step_on_threads(4096, threads, || {});
            guard += 1;
            assert!(guard < 200, "keeps tracing");
        }
        gi.take_changes();
        [Vec3::new(1.0, 1.5, 0.0), Vec3::new(-3.0, 1.0, 3.0), Vec3::new(3.0, 2.0, -2.0)].map(|p| luma(gi.light(p, UP)))
    };
    let (one, three) = (run(1), run(3));
    for (a, b) in one.iter().zip(three) {
        assert!((a - b).abs() < a.max(b) * 0.25 + 1e-3, "{one:?} against {three:?}");
    }
}

#[test]
fn the_grids_follow_the_camera_and_keep_what_stays_inside() {
    let mesh = cube();
    let white = material(Color::rgba(0.8, 0.8, 0.8, 1.0), Color::BLACK);
    let start = Vec3::new(0.0, 1.5, 0.0);
    let mut gi = RealtimeGi::new(start, white_sky());
    gi.set_objects(room(&mesh, &white, 0.4, false));
    settle(&mut gi);
    let dark = luma(gi.light(start, UP));

    assert!(!gi.camera_left(start + Vec3::new(1.0, 0.0, 0.0)), "small moves stay");
    let further = start + Vec3::new(SPACINGS[0] * 3.0, 0.0, 0.0);
    assert!(gi.camera_left(further));
    gi.set_camera(further);
    assert!(!gi.camera_left(further));
    // The first grid moved by whole probes and nothing else; what it held at the point is still there.
    let origin = gi.cascade(0).origin();
    assert_eq!(origin.x, 3.0 - COUNTS[0] as f32 / 2.0);
    assert!((luma(gi.light(start, UP)) - dark).abs() < 1e-4);
    assert!(!gi.converged(), "the new probes wait for their rays");
    settle(&mut gi);
}

#[test]
fn what_moves_leaves_the_light_around_it() {
    let mesh = cube();
    let grey = material(Color::rgba(0.7, 0.7, 0.7, 1.0), Color::BLACK);
    let inside = Vec3::new(0.0, 1.5, 0.0);
    let mut gi = RealtimeGi::new(inside, white_sky());
    // Most of the light here has bounced around: it is what probes around read from each other.
    gi.set_lights(vec![RtLight {
        kind: 0,
        position: Vec3::ZERO,
        direction: Vec3::new(-0.8, -0.5, 0.1).normalize(),
        color: [3.0; 3],
        range: 0.0,
        cos_half: 0.0,
        cos_inner: 1.0,
        inverse_square: false,
        shadows: true,
    }]);
    let mut objects = room(&mesh, &grey, 0.3, true);
    objects.push(block(101, &mesh, &grey, Vec3::new(-2.0, 0.25, -2.0), Vec3::new(0.5, 0.5, 0.5)));
    gi.set_objects(objects.clone());
    settle(&mut gi);
    let at = Vec3::new(-1.5, 1.0, -1.5);
    let before = luma(gi.light(at, UP));
    assert!(before > 0.01, "{before}");
    objects.last_mut().unwrap().world =
        Mat4::trs(Vec3::new(-1.9, 0.25, -2.0), Quat::IDENTITY, Vec3::new(0.5, 0.5, 0.5));
    gi.set_objects(objects);
    // Rays that meet probes around it right now must not find them empty.
    for _ in 0..60 {
        gi.step(256);
        let now = luma(gi.light(at, UP));
        assert!((now - before).abs() < before * 0.25, "{now} against {before}");
    }
}

#[test]
fn walls_count_by_the_light_they_keep_apart() {
    let mesh = cube();
    let grey = material(Color::rgba(0.7, 0.7, 0.7, 1.0), Color::BLACK);
    let inside = Vec3::new(0.0, 1.5, 0.0);
    let mut gi = RealtimeGi::new(inside, white_sky());
    let mut objects = room(&mesh, &grey, 0.3, false);
    // A wall in the room, with the same darkness to both sides.
    objects.push(block(100, &mesh, &grey, Vec3::new(-1.5, 1.5, 0.0), Vec3::new(0.3, 3.0, 8.0)));
    gi.set_objects(objects);
    settle(&mut gi);
    let (mut out, mut walls) = ([Vec::new(), Vec::new(), Vec::new()], Vec::new());
    gi.texels(0, &mut out);
    gi.cell_walls(0, &mut walls);
    let cell = |p: Vec3| texel(&walls, texel_at(&gi, 0, p));
    let outer = cell(Vec3::new(4.1, 1.5, 0.5));
    assert!(outer[0] < 1.5 && outer[3] > 0.9, "the dark room and the sky: {outer:?}");
    let within = cell(Vec3::new(-1.5, 1.5, 0.5));
    assert!(within[0] < 1.5 && within[3] < 0.1, "dark to both sides: {within:?}");
}

#[test]
fn shaders_get_light_smoother_than_the_rays_found_it_and_not_through_walls() {
    let mesh = cube();
    let grey = material(Color::rgba(0.7, 0.7, 0.7, 1.0), Color::BLACK);
    let inside = Vec3::new(0.0, 1.5, 0.0);
    let mut gi = RealtimeGi::new(inside, white_sky());
    gi.set_lights(vec![RtLight {
        kind: 0,
        position: Vec3::ZERO,
        direction: Vec3::new(-0.8, -0.5, 0.1).normalize(),
        color: [3.0; 3],
        range: 0.0,
        cos_half: 0.0,
        cos_inner: 1.0,
        inverse_square: false,
        shadows: true,
    }]);
    gi.set_objects(room(&mesh, &grey, 0.3, true));
    settle(&mut gi);
    let mut out = [Vec::new(), Vec::new(), Vec::new()];
    gi.texels(0, &mut out);
    let (mut rough, mut smooth) = (0.0, 0.0);
    let towards_up = |t: [f32; 4]| t[0] + t[2];
    let row: Vec<Vec3> = (-3..=3).map(|z| Vec3::new(-1.0, 2.0, z as f32)).collect();
    for pair in row.windows(2) {
        let found = |p: Vec3| gi.light(p, UP)[0];
        let given = |p: Vec3| towards_up(texel(&out[0], texel_at(&gi, 0, p)));
        rough += (found(pair[1]) - found(pair[0])).abs();
        smooth += (given(pair[1]) - given(pair[0])).abs();
    }
    assert!(smooth < rough, "{smooth} against {rough}");
    // A corner of the room stays darker than the sunny outside just behind its wall.
    let within = towards_up(texel(&out[1], texel_at(&gi, 0, Vec3::new(3.0, 2.0, -3.0))));
    let without = towards_up(texel(&out[1], texel_at(&gi, 0, Vec3::new(6.0, 2.0, -3.0))));
    assert!(within < without * 0.5, "{within} against {without}");
}

#[test]
fn grids_as_texels() {
    let mut gi = RealtimeGi::new(Vec3::ZERO, white_sky());
    let changes = gi.take_changes();
    assert_eq!(changes, [true; 3]);
    assert_eq!(gi.take_changes(), [false; 3]);
    let mut out = [Vec::new(), Vec::new(), Vec::new()];
    gi.texels(1, &mut out);
    for ch in &out {
        assert_eq!(ch.len(), COUNTS.iter().product::<usize>() * 8);
    }
}
