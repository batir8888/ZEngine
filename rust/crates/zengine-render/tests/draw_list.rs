//! The renderer keeps each scene's mesh renderers across frames: edits between frames (transforms, parents,
//! renderer properties, enabling, layers, activation, new and destroyed objects, editor visibility) must show in
//! the next frame, and one renderer can alternate between scenes.

use std::collections::HashSet;

use zengine_assets::AssetDatabase;
use zengine_core::ObjectId;
use zengine_math::{Color, DEG2RAD, Mat4, Vec3};
use zengine_render::{RenderTarget, Renderer, ViewParams};
use zengine_scene::Scene;
use zengine_scene::components::{Light, MeshRenderer, register_builtin_components};

const SIZE: u32 = 32;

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

fn scene() -> Scene {
    register_builtin_components();
    let mut s = Scene::new();
    let sun = s.create("Sun", None);
    s.set_euler_angles(sun, Vec3::new(30.0, 20.0, 0.0));
    let l = s.add_component(sun, "Light").unwrap();
    s.get_as_mut::<Light>(l).unwrap().light_type = 0;
    s
}

fn cube(s: &mut Scene, x: f32, material: &str) -> (ObjectId, ObjectId) {
    let go = s.create("Cube", None);
    s.transform_mut(go).local_position = Vec3::new(x, 0.0, 0.0);
    let mr = s.add_component(go, "MeshRenderer").unwrap();
    let m = s.get_as_mut::<MeshRenderer>(mr).unwrap();
    m.mesh = "builtin:Cube".into();
    m.material = material.into();
    (go, mr)
}

fn view(hidden: Option<&HashSet<ObjectId>>, culling_mask: i32) -> ViewParams<'_> {
    let eye = Vec3::new(0.0, 0.0, -5.0);
    ViewParams {
        camera_pos: eye,
        view: Mat4::look_at_lh(eye, Vec3::ZERO, Vec3::UP),
        proj: Mat4::perspective_fov_lh(60.0 * DEG2RAD, 1.0, 0.1, 100.0),
        use_skybox: false,
        clear_color: Color::BLACK,
        shadows: false,
        hidden,
        culling_mask,
        ..Default::default()
    }
}

#[derive(Debug, PartialEq)]
enum Seen {
    Nothing,
    Red,
    Green,
}

/// What the centre of the frame shows.
fn center(r: &mut Renderer, db: &mut AssetDatabase, s: &mut Scene, vp: &ViewParams<'_>, rt: &mut RenderTarget) -> Seen {
    r.render_scene(db, s, vp, rt);
    let px = r.readback_rgba(rt).unwrap();
    let i = (((SIZE / 2) * SIZE + SIZE / 2) * 4) as usize;
    let (red, green) = (px[i] as i32, px[i + 1] as i32);
    if red.max(green) < 12 {
        Seen::Nothing
    } else if red > green {
        Seen::Red
    } else {
        Seen::Green
    }
}

#[test]
fn edits_between_frames_show_in_the_next_frame() {
    let Some(mut r) = renderer() else { return };
    let mut db = AssetDatabase::new();
    let mut rt = r.create_render_target(SIZE, SIZE);
    let mut s = scene();
    let (go, mr) = cube(&mut s, 0.0, "builtin:Red");
    let vp = view(None, -1);
    let mut look = |s: &mut Scene| center(&mut r, &mut db, s, &vp, &mut rt);
    assert_eq!(look(&mut s), Seen::Red);
    assert_eq!(look(&mut s), Seen::Red); // nothing changed: the kept list

    // Transform
    s.transform_mut(go).local_position = Vec3::new(10.0, 0.0, 0.0);
    assert_eq!(look(&mut s), Seen::Nothing);
    s.set_position(go, Vec3::ZERO);
    assert_eq!(look(&mut s), Seen::Red);

    // Renderer properties, through the typed and the generic accessor
    s.get_as_mut::<MeshRenderer>(mr).unwrap().material = "builtin:Green".into();
    assert_eq!(look(&mut s), Seen::Green);
    s.component_mut(mr).unwrap().data.downcast_mut::<MeshRenderer>().unwrap().material = "builtin:Red".into();
    assert_eq!(look(&mut s), Seen::Red);
    s.get_as_mut::<MeshRenderer>(mr).unwrap().mesh = String::new();
    assert_eq!(look(&mut s), Seen::Nothing);
    s.get_as_mut::<MeshRenderer>(mr).unwrap().mesh = "builtin:Cube".into();
    assert_eq!(look(&mut s), Seen::Red);

    // Enabled flag
    s.component_mut(mr).unwrap().enabled = false;
    assert_eq!(look(&mut s), Seen::Nothing);
    s.component_mut(mr).unwrap().enabled = true;
    assert_eq!(look(&mut s), Seen::Red);

    // Activation
    s.set_active(go, false);
    assert_eq!(look(&mut s), Seen::Nothing);
    s.set_active(go, true);
    assert_eq!(look(&mut s), Seen::Red);

    // Parent moves: the child follows
    let parent = s.create("Parent", None);
    s.set_parent(go, Some(parent), true, None);
    assert_eq!(look(&mut s), Seen::Red);
    s.transform_mut(parent).local_position = Vec3::new(0.0, 10.0, 0.0);
    assert_eq!(look(&mut s), Seen::Nothing);
    s.transform_mut(parent).local_position = Vec3::ZERO;
    assert_eq!(look(&mut s), Seen::Red);
    // ...also when the parent moves twice before a frame (it is dirty already the second time)
    s.transform_mut(parent).local_position = Vec3::new(0.0, 5.0, 0.0);
    s.transform_mut(parent).local_position = Vec3::new(0.0, 10.0, 0.0);
    assert_eq!(look(&mut s), Seen::Nothing);
    s.transform_mut(parent).local_position = Vec3::new(0.0, 5.0, 0.0);
    s.transform_mut(parent).local_position = Vec3::ZERO;
    assert_eq!(look(&mut s), Seen::Red);

    // Objects created in front and destroyed
    let (front, _) = cube(&mut s, 0.0, "builtin:Green");
    s.transform_mut(front).local_position = Vec3::new(0.0, 0.0, -2.0);
    assert_eq!(look(&mut s), Seen::Green);
    s.destroy(front);
    s.flush_destroyed();
    assert_eq!(look(&mut s), Seen::Red);
    s.destroy(parent);
    s.flush_destroyed();
    assert_eq!(look(&mut s), Seen::Nothing);
}

#[test]
fn layers_hidden_objects_and_several_scenes() {
    let Some(mut r) = renderer() else { return };
    let mut db = AssetDatabase::new();
    let mut rt = r.create_render_target(SIZE, SIZE);
    let mut a = scene();
    let (go, _) = cube(&mut a, 0.0, "builtin:Red");
    let mut b = scene();
    cube(&mut b, 0.0, "builtin:Green");

    // Culling mask and layer edits
    let all = view(None, -1);
    let not_layer3 = view(None, !(1 << 3));
    assert_eq!(center(&mut r, &mut db, &mut a, &not_layer3, &mut rt), Seen::Red);
    a.get_mut(go).unwrap().layer = 3;
    assert_eq!(center(&mut r, &mut db, &mut a, &not_layer3, &mut rt), Seen::Nothing);
    assert_eq!(center(&mut r, &mut db, &mut a, &all, &mut rt), Seen::Red); // a second view of the same frame
    a.get_mut(go).unwrap().layer = 0;
    assert_eq!(center(&mut r, &mut db, &mut a, &not_layer3, &mut rt), Seen::Red);

    // Editor visibility
    let hidden: HashSet<ObjectId> = [go].into_iter().collect();
    let without = view(Some(&hidden), -1);
    assert_eq!(center(&mut r, &mut db, &mut a, &without, &mut rt), Seen::Nothing);
    assert_eq!(center(&mut r, &mut db, &mut a, &all, &mut rt), Seen::Red);

    // Two scenes drawn alternately, edited while the other one is drawn
    for _ in 0..2 {
        assert_eq!(center(&mut r, &mut db, &mut a, &all, &mut rt), Seen::Red);
        assert_eq!(center(&mut r, &mut db, &mut b, &all, &mut rt), Seen::Green);
    }
    a.transform_mut(go).local_position = Vec3::new(10.0, 0.0, 0.0);
    assert_eq!(center(&mut r, &mut db, &mut b, &all, &mut rt), Seen::Green);
    assert_eq!(center(&mut r, &mut db, &mut a, &all, &mut rt), Seen::Nothing);
}
