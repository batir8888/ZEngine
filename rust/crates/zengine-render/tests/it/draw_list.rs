//! The renderer keeps each scene's mesh renderers across frames: edits between frames (transforms, parents,
//! renderer properties, enabling, layers, activation, new and destroyed objects, editor visibility) must show in
//! the next frame, and one renderer can alternate between scenes. Structural edits patch the kept list: the draws
//! must stay those of the scene, in its object order.

use zengine_assets::AssetDatabase;
use zengine_core::{FastSet, ObjectId};
use zengine_math::{Color, DEG2RAD, Mat4, Vec3};
use zengine_render::{RenderTarget, Renderer, ViewParams};
use zengine_scene::components::{Light, MeshRenderer, register_builtin_components};
use zengine_scene::{InstanceBatch, Scene};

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

fn view(hidden: Option<&FastSet<ObjectId>>, culling_mask: i32) -> ViewParams<'_> {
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
    let hidden: FastSet<ObjectId> = [go].into_iter().collect();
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

/// The captured draws of a frame (pass, object): shadow casters are recorded in list order.
fn events(r: &mut Renderer, db: &mut AssetDatabase, s: &mut Scene, rt: &mut RenderTarget) -> Vec<(String, String)> {
    let vp = ViewParams { shadows: true, shadow_cascades: 1, ..view(None, -1) };
    r.set_frame_capture(true, -1);
    r.render_scene(db, s, &vp, rt);
    r.frame_events().iter().map(|e| (e.pass.clone(), e.name.clone())).collect()
}

/// Names of the objects that draw, in object order: active, first MeshRenderer enabled and with a mesh.
fn drawn(s: &Scene) -> Vec<String> {
    let draws = |go: ObjectId| {
        let Some(c) = s.find_component::<MeshRenderer>(go) else { return false };
        s.active_in_hierarchy(go)
            && s.component(c).unwrap().enabled
            && !s.get_as::<MeshRenderer>(c).unwrap().mesh.is_empty()
    };
    s.objects().iter().filter(|&&go| draws(go)).map(|&go| s.get(go).unwrap().name.clone()).collect()
}

#[test]
fn structural_edits_keep_the_draws_in_object_order() {
    let Some(mut r) = renderer() else { return };
    let mut db = AssetDatabase::new();
    let mut rt = r.create_render_target(SIZE, SIZE);
    let mut s = scene();
    s.get_as_mut::<Light>(s.find_component_by_name(s.objects()[0], "Light").unwrap()).unwrap().shadows = true;
    let spawn = |s: &mut Scene, i: usize| {
        let (go, _) = cube(s, (i % 5) as f32 - 2.0, if i.is_multiple_of(2) { "builtin:Red" } else { "builtin:Green" });
        s.get_mut(go).unwrap().name = format!("C{i}");
        s.transform_mut(go).local_position.y = (i / 5) as f32 * 0.5 - 1.0;
        go
    };
    let mut objs: Vec<ObjectId> = (0..10).map(|i| spawn(&mut s, i)).collect();
    let mut check = |step: &str, s: &mut Scene| {
        let ev = events(&mut r, &mut db, s, &mut rt);
        let pass =
            |name: &str| -> Vec<String> { ev.iter().filter(|(p, _)| p == name).map(|(_, n)| n.clone()).collect() };
        let expected = drawn(s);
        // Shadow casters keep the list order (one mesh); opaque draws are sorted, so compare them as a set.
        assert_eq!(pass("Shadows"), expected, "{step}: shadow casters");
        let (mut opaque, mut want) = (pass("Opaque"), expected.clone());
        opaque.sort();
        want.sort();
        assert_eq!(opaque, want, "{step}: opaque draws");
    };
    check("start", &mut s);

    // Spawned objects (several per frame), and destroyed ones in the middle
    for frame in 0..3 {
        objs.extend((0..3).map(|k| spawn(&mut s, 10 + frame * 3 + k)));
        s.destroy(objs[1 + frame * 2]);
        s.flush_destroyed();
        check(&format!("spawn/destroy {frame}"), &mut s);
    }
    // An old object deactivated and reactivated: back in its place, not last
    s.set_active(objs[0], false);
    check("deactivated", &mut s);
    s.set_active(objs[0], true);
    check("reactivated", &mut s);
    // A parent without a renderer: deactivating it hides its children; reparenting under it hides more
    let group = s.create("Group", None);
    s.set_parent(objs[2], Some(group), true, None);
    s.set_parent(objs[4], Some(group), true, None);
    s.set_active(group, false);
    check("parent deactivated", &mut s);
    s.set_parent(objs[6], Some(group), true, None);
    check("reparented under an inactive parent", &mut s);
    s.set_parent(objs[2], None, true, None);
    s.set_active(group, true);
    check("parent reactivated", &mut s);
    // Components removed, added and reordered
    let mr = s.find_component::<MeshRenderer>(objs[8]).unwrap();
    s.remove_component(mr);
    check("renderer removed", &mut s);
    let c = s.add_component(objs[8], "MeshRenderer").unwrap();
    let m = s.get_as_mut::<MeshRenderer>(c).unwrap();
    m.mesh = "builtin:Cube".into();
    m.material = "builtin:Green".into();
    check("renderer added again", &mut s);
    let second = s.add_component(objs[9], "MeshRenderer").unwrap();
    s.get_as_mut::<MeshRenderer>(second).unwrap().mesh = String::new();
    s.move_component(second, -1); // the empty renderer is first now: the object no longer draws
    check("renderers reordered", &mut s);
    // Many objects gone at once (the list packs itself)
    for &o in &objs[10..] {
        s.destroy(o);
    }
    s.flush_destroyed();
    check("batch destroy", &mut s);
}

/// Instance batches (ECS entities) draw without game objects: one instanced draw per batch, culled by layer, kept
/// when renderers are added after them, gone when the batches are cleared.
#[test]
fn instance_batches_draw_as_one_instanced_run() {
    let Some(mut r) = renderer() else { return };
    let mut db = AssetDatabase::new();
    let mut s = scene();
    let mut rt = r.create_render_target(SIZE, SIZE);
    let all = view(None, -1);
    assert_eq!(center(&mut r, &mut db, &mut s, &all, &mut rt), Seen::Nothing);
    let empty = r.stats().draw_calls;

    let batch = |layer: i32| InstanceBatch {
        mesh: "builtin:Cube".into(),
        material: "builtin:Red".into(),
        matrices: (0..50)
            .map(|i| Mat4::from_translation(Vec3::new((i % 10) as f32 * 0.4 - 1.8, (i / 10) as f32 * 0.4 - 0.8, 1.0)))
            .collect(),
        layer,
        cast_shadows: true,
        receive_shadows: true,
    };
    s.set_instances(vec![batch(0)]);
    assert_eq!(center(&mut r, &mut db, &mut s, &all, &mut rt), Seen::Red);
    assert_eq!(r.stats().draw_calls, empty + 1, "50 instances of one mesh and material: one draw");

    // A renderer created later (the list grows past the instance records): both draw, the green cube off-centre.
    cube(&mut s, -6.0, "builtin:Green");
    assert_eq!(center(&mut r, &mut db, &mut s, &all, &mut rt), Seen::Red);
    let front = cube(&mut s, 0.0, "builtin:Green").0;
    s.transform_mut(front).local_position = Vec3::new(0.0, 0.0, -2.0);
    assert_eq!(center(&mut r, &mut db, &mut s, &all, &mut rt), Seen::Green);
    s.destroy_immediate(front);
    assert_eq!(center(&mut r, &mut db, &mut s, &all, &mut rt), Seen::Red);

    // Layers: a camera that does not see layer 5 does not draw the batch.
    s.set_instances(vec![batch(5)]);
    assert_eq!(center(&mut r, &mut db, &mut s, &view(None, !(1 << 5)), &mut rt), Seen::Nothing);
    assert_eq!(center(&mut r, &mut db, &mut s, &all, &mut rt), Seen::Red);

    s.set_instances(Vec::new());
    assert_eq!(center(&mut r, &mut db, &mut s, &all, &mut rt), Seen::Nothing);
}
