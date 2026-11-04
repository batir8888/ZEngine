//! Many lights in a view: every one lights its surroundings wherever it is in the scene, shadows go by significance,
//! real-time light probes see all lights; how point and spot lights fade.

use zengine_assets::AssetDatabase;
use zengine_math::{Color, DEG2RAD, Mat4, Quat, Vec3};
use zengine_render::{Renderer, ViewParams};
use zengine_scene::Scene;
use zengine_scene::components::{Light, MeshRenderer, register_builtin_components};

const WIDTH: usize = 320;
const HEIGHT: usize = 180;

fn renderer() -> Option<Renderer> {
    match Renderer::headless() {
        Ok(r) => Some(r),
        Err(e) if std::env::var_os("CI").is_some() => {
            eprintln!("skipped: {e}");
            None
        }
        Err(e) => panic!("{e}"),
    }
}

fn box_at(sc: &mut Scene, pos: Vec3, scale: Vec3) {
    let g = sc.create("Box", None);
    let id = sc.add_component(g, "MeshRenderer").unwrap();
    sc.get_as_mut::<MeshRenderer>(id).unwrap().mesh = "builtin:Cube".into();
    let mut t = sc.transform_mut(g);
    t.local_position = pos;
    t.local_scale = scale;
}

fn lamp(sc: &mut Scene, ty: i32, pos: Vec3, rot: Quat, set: impl FnOnce(&mut Light)) {
    let g = sc.create("Lamp", None);
    let id = sc.add_component(g, "Light").unwrap();
    {
        let l = sc.get_as_mut::<Light>(id).unwrap();
        l.light_type = ty;
        l.shadows = false;
        l.lightmapping = 0;
        set(l);
    }
    let mut t = sc.transform_mut(g);
    t.local_position = pos;
    t.local_rotation = rot;
}

/// A dark scene: only what the lamps give.
fn dark() -> Scene {
    let mut sc = Scene::new();
    sc.settings.ambient = Color::BLACK;
    sc.settings.ambient_intensity = 0.0;
    sc.settings.environment = 1;
    sc.settings.sky_top = Color::BLACK;
    sc.settings.sky_horizon = Color::BLACK;
    sc.settings.sky_ground = Color::BLACK;
    sc
}

struct Shot {
    pixels: Vec<u8>,
    view_proj: Mat4,
}

impl Shot {
    /// Red, green and blue where a world point appears.
    fn at(&self, p: Vec3) -> [u8; 3] {
        let m = &self.view_proj.m;
        let c: [f32; 4] = std::array::from_fn(|i| p.x * m[0][i] + p.y * m[1][i] + p.z * m[2][i] + m[3][i]);
        let x = ((c[0] / c[3] * 0.5 + 0.5) * WIDTH as f32) as usize;
        let y = ((0.5 - c[1] / c[3] * 0.5) * HEIGHT as f32) as usize;
        assert!(c[0].abs() < c[3] && c[1].abs() < c[3], "{p:?} is off the picture");
        let i = (x + y * WIDTH) * 4;
        [self.pixels[i], self.pixels[i + 1], self.pixels[i + 2]]
    }
}

fn shot(r: &mut Renderer, db: &mut AssetDatabase, sc: &mut Scene, eye: Vec3, target: Vec3) -> Shot {
    let mut rt = r.create_render_target(WIDTH as u32, HEIGHT as u32);
    let view = Mat4::look_at_lh(eye, target, Vec3::UP);
    let proj = Mat4::perspective_fov_lh(60.0 * DEG2RAD, WIDTH as f32 / HEIGHT as f32, 0.1, 500.0);
    let vp = ViewParams { view, proj, camera_pos: eye, clear_color: Color::BLACK, ..Default::default() };
    r.render_scene(db, sc, &vp, &mut rt);
    Shot { pixels: r.readback_rgba(&rt).expect("pixels"), view_proj: view * proj }
}

/// 40 lamps along a corridor's floor, in scene order from the far end: the old limit took the first 8 of them.
#[test]
fn every_lamp_of_many_lights_up_its_surroundings() {
    register_builtin_components();
    let Some(mut r) = renderer() else { return };
    let mut db = AssetDatabase::new();
    let mut sc = dark();
    box_at(&mut sc, Vec3::new(0.0, -0.5, 40.0), Vec3::new(400.0, 1.0, 200.0));
    let spot = |i: usize| Vec3::new(i as f32 * 4.0 - 78.0, 0.0, 60.0);
    for i in (0..40).rev() {
        lamp(&mut sc, 1, spot(i) + Vec3::new(0.0, 1.0, 0.0), Quat::IDENTITY, |l| {
            l.range = 1.8;
            l.intensity = 2.0;
            l.color = Color::rgba(1.0, 1.0, 1.0, 1.0);
        });
    }
    let s = shot(&mut r, &mut db, &mut sc, Vec3::new(0.0, 75.0, 15.0), Vec3::new(0.0, 0.0, 60.0));
    assert_eq!(r.stats().lights, 40);
    for i in 0..40 {
        let lit = s.at(spot(i));
        let between = s.at(spot(i) + Vec3::new(2.0, 0.0, 0.0));
        assert!(lit[1] > 20, "lamp {i}: {lit:?}");
        assert!(between[1] < lit[1] / 2, "lamp {i}: {lit:?} and between lamps {between:?}");
    }
}

/// Lamps behind the camera do not count for the view.
#[test]
fn lamps_out_of_view_are_left_out() {
    register_builtin_components();
    let Some(mut r) = renderer() else { return };
    let mut db = AssetDatabase::new();
    let mut sc = dark();
    box_at(&mut sc, Vec3::new(0.0, -0.5, 0.0), Vec3::new(100.0, 1.0, 100.0));
    for i in 0..10 {
        lamp(&mut sc, 1, Vec3::new(i as f32, 1.0, -30.0), Quat::IDENTITY, |l| l.range = 2.0);
    }
    lamp(&mut sc, 1, Vec3::new(0.0, 1.0, 10.0), Quat::IDENTITY, |l| l.range = 3.0);
    shot(&mut r, &mut db, &mut sc, Vec3::new(0.0, 5.0, 0.0), Vec3::new(0.0, 0.0, 10.0));
    assert_eq!(r.stats().lights, 1);
}

/// Shadows of more point lights than the old 16 slices allowed: each lamp's box darkens the floor behind it.
#[test]
fn shadows_reach_beyond_two_point_lights() {
    register_builtin_components();
    let Some(mut r) = renderer() else { return };
    let mut db = AssetDatabase::new();
    let mut sc = dark();
    box_at(&mut sc, Vec3::new(0.0, -0.5, 20.0), Vec3::new(200.0, 1.0, 100.0));
    const N: usize = 8;
    let x = |i: usize| i as f32 * 8.0 - 28.0;
    for i in 0..N {
        box_at(&mut sc, Vec3::new(x(i), 0.75, 20.0), Vec3::new(0.6, 1.5, 0.6));
        lamp(&mut sc, 1, Vec3::new(x(i), 1.0, 18.0), Quat::IDENTITY, |l| {
            l.range = 3.8;
            l.intensity = 4.0;
            l.shadows = true;
        });
    }
    let s = shot(&mut r, &mut db, &mut sc, Vec3::new(0.0, 32.0, 14.0), Vec3::new(0.0, 0.0, 20.0));
    for i in 0..N {
        let shadowed = s.at(Vec3::new(x(i), 0.0, 21.0));
        let open = s.at(Vec3::new(x(i) + 1.0, 0.0, 19.5));
        assert!(open[1] > 15, "lamp {i}: open floor {open:?}");
        assert!(shadowed[1] < open[1] / 2, "lamp {i}: {shadowed:?} behind its box, {open:?} beside it");
    }
}

/// A pixel in linear terms: frames without post-processing are in sRGB.
fn linear(v: u8) -> f32 {
    let c = v as f32 / 255.0;
    if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
}

#[test]
fn falloff_setting_chooses_the_curve() {
    register_builtin_components();
    let Some(mut r) = renderer() else { return };
    let mut db = AssetDatabase::new();
    let mut ratio = |falloff: i32| {
        let mut sc = dark();
        sc.settings.light_falloff = falloff;
        box_at(&mut sc, Vec3::new(0.0, 0.0, 10.5), Vec3::new(100.0, 100.0, 1.0));
        // Each point of the wall is lit straight on, by a lamp 1 m and one 2 m away.
        lamp(&mut sc, 1, Vec3::new(-6.0, 0.0, 9.0), Quat::IDENTITY, |l| {
            l.range = 100.0;
            l.intensity = 0.4;
        });
        lamp(&mut sc, 1, Vec3::new(6.0, 0.0, 8.0), Quat::IDENTITY, |l| {
            l.range = 100.0;
            l.intensity = 0.4;
        });
        let s = shot(&mut r, &mut db, &mut sc, Vec3::new(0.0, 0.0, -8.0), Vec3::new(0.0, 0.0, 10.0));
        linear(s.at(Vec3::new(-6.0, 0.0, 10.0))[1]) / linear(s.at(Vec3::new(6.0, 0.0, 10.0))[1])
    };
    let square = ratio(1);
    assert!((square - 4.0).abs() < 0.6, "1 m against 2 m: {square}");
    let old = ratio(0);
    assert!(old < 1.2, "the old curve at a range of 100 hardly falls: {old}");
}

#[test]
fn spot_cone_fades_from_inner_to_outer_angle() {
    register_builtin_components();
    let Some(mut r) = renderer() else { return };
    let mut db = AssetDatabase::new();
    let mut sc = dark();
    sc.settings.light_falloff = 0;
    box_at(&mut sc, Vec3::new(0.0, 0.0, 10.5), Vec3::new(100.0, 100.0, 1.0));
    lamp(&mut sc, 2, Vec3::new(0.0, 0.0, 0.0), Quat::look_rotation(Vec3::FORWARD, Vec3::UP), |l| {
        l.range = 1000.0;
        l.intensity = 0.5;
        l.spot_angle = 60.0;
        l.inner_spot_angle = 20.0;
    });
    let s = shot(&mut r, &mut db, &mut sc, Vec3::new(0.0, 0.0, -2.0), Vec3::new(0.0, 0.0, 10.0));
    // The wall is 10 away. The sample's angle off the axis, as a brightness along x.
    let at = |deg: f32| linear(s.at(Vec3::new((deg * DEG2RAD).tan() * 10.0, 0.0, 10.0))[1]);
    let centre = at(0.0);
    assert!(centre > 0.05, "{centre}");
    // Full strength (but for the cosine of the slanted wall) in the inner cone.
    assert!(at(8.0) > centre * 0.9, "{} against {centre}", at(8.0));
    // The edge is a slope: nothing jumps.
    let (a, b, c) = (at(15.0), at(22.0), at(27.0));
    assert!(a > b && b > c && c > 0.0, "{a} {b} {c}");
    assert!(b < a * 0.85 && c < b * 0.85, "{a} {b} {c}");
    assert_eq!(at(33.0), 0.0);
}
