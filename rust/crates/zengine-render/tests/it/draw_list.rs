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
fn runtime_mesh_replacements_resolve_empty_and_shared_geometry_without_scene_edits() {
    let Some(mut r) = renderer() else { return };
    let mut db = AssetDatabase::new();
    let mut rt = r.create_render_target(SIZE, SIZE);
    let mut s = scene();
    let (go, mr) = cube(&mut s, 0.0, "builtin:Red");
    s.get_as_mut::<MeshRenderer>(mr).unwrap().mesh = "mesh:animated".into();
    let vp = view(None, -1);
    let mesh = db.load_mesh("builtin:Cube").unwrap();
    let empty = std::sync::Arc::new(zengine_assets::Mesh::default());
    let mut replace = |s: &mut Scene, geometry, expected| {
        db.register_transient_mesh("mesh:animated", geometry);
        assert_eq!(center(&mut r, &mut db, s, &vp, &mut rt), expected);
    };
    replace(&mut s, Some(empty.clone()), Seen::Nothing);
    replace(&mut s, Some(mesh.clone()), Seen::Red);
    replace(&mut s, Some(empty.clone()), Seen::Nothing);
    s.set_position(go, Vec3::new(8., 0., 0.));
    let (_, mr2) = cube(&mut s, 0.0, "builtin:Green");
    s.get_as_mut::<MeshRenderer>(mr2).unwrap().mesh = "mesh:animated".into();
    replace(&mut s, Some(mesh.clone()), Seen::Green);
    replace(&mut s, Some(empty.clone()), Seen::Nothing);
    replace(&mut s, Some(mesh.clone()), Seen::Green);
    s.set_position(go, Vec3::ZERO);
    s.get_as_mut::<MeshRenderer>(mr2).unwrap().mesh.clear();
    replace(&mut s, Some(empty), Seen::Nothing);
    replace(&mut s, Some(mesh), Seen::Red);
    replace(&mut s, None, Seen::Nothing);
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
        ..Default::default()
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

#[test]
fn instance_batches_draw_their_visible_chunks() {
    let Some(mut r) = renderer() else { return };
    let mut db = AssetDatabase::new();
    let mut s = scene();
    let mut rt = r.create_render_target(SIZE, SIZE);
    // Instances far off to the side, except `seen` at the centre of the view at depth `z`.
    let batch = |material: &str, n: usize, seen: usize, z: f32| InstanceBatch {
        mesh: "builtin:Cube".into(),
        material: material.into(),
        matrices: (0..n)
            .map(|i| {
                let p = if i == seen { Vec3::new(0.0, 0.0, z) } else { Vec3::new(50.0 + i as f32 * 2.0, 0.0, z) };
                Mat4::from_translation(p)
            })
            .collect(),
        layer: 0,
        cast_shadows: true,
        receive_shadows: true,
        ..Default::default()
    };
    let shadowed = ViewParams { shadows: true, ..view(None, -1) };
    // The visible instance is in a later chunk of its batch: drawn from its place in the batch's instances.
    s.set_instances(vec![batch("builtin:Red", 3000, 2000, 1.0)]);
    assert_eq!(center(&mut r, &mut db, &mut s, &view(None, -1), &mut rt), Seen::Red);
    assert!(r.stats().objects < 3000, "chunks out of view are culled: {}", r.stats().objects);
    assert_eq!(center(&mut r, &mut db, &mut s, &shadowed, &mut rt), Seen::Red);

    // Two batches, the second one's instance in front.
    s.set_instances(vec![batch("builtin:Red", 3000, 2000, 1.0), batch("builtin:Green", 700, 600, 0.0)]);
    assert_eq!(center(&mut r, &mut db, &mut s, &shadowed, &mut rt), Seen::Green);
    s.set_instances(vec![batch("builtin:Red", 3000, 2000, 1.0), batch("builtin:Green", 700, 10, 3.0)]);
    assert_eq!(center(&mut r, &mut db, &mut s, &shadowed, &mut rt), Seen::Red);
}

/// Instances moved in their batches (the same batches with other matrices, as the ECS hands them over each frame):
/// only the moved chunks are made again, and they draw, cull and shadow where they are now.
#[test]
fn moved_instances_draw_where_they_moved() {
    let Some(mut r) = renderer() else { return };
    let mut db = AssetDatabase::new();
    let mut s = scene();
    let mut rt = r.create_render_target(SIZE, SIZE);
    // Instances off to the side; `seen` at the centre of the view at depth `z` (None: none).
    let matrices = |n: usize, seen: Option<usize>, z: f32| -> Vec<Mat4> {
        (0..n)
            .map(|i| {
                let p = if Some(i) == seen { Vec3::new(0.0, 0.0, z) } else { Vec3::new(50.0 + i as f32 * 2.0, 0.0, z) };
                Mat4::from_translation(p)
            })
            .collect()
    };
    let batch = |material: &str, matrices: Vec<Mat4>| InstanceBatch {
        mesh: "builtin:Cube".into(),
        material: material.into(),
        matrices,
        layer: 0,
        cast_shadows: true,
        receive_shadows: true,
        ..Default::default()
    };
    let shadowed = ViewParams { shadows: true, ..view(None, -1) };
    let (red, green) = (matrices(3000, Some(2000), 1.0), matrices(700, None, 0.0));
    s.set_instances(vec![batch("builtin:Red", red), batch("builtin:Green", green)]);
    assert_eq!(center(&mut r, &mut db, &mut s, &shadowed, &mut rt), Seen::Red);
    let version = s.instances_version();

    // A green instance of a later chunk comes to the front, then goes away again.
    assert!(s.move_instances(1, 0, &matrices(700, Some(600), 0.0)));
    assert!(!s.move_instances(1, 0, &matrices(700, Some(600), 0.0)), "nothing moved");
    assert_eq!(s.instances_version(), version, "the batches are the same");
    assert_eq!(center(&mut r, &mut db, &mut s, &shadowed, &mut rt), Seen::Green);
    assert_eq!(center(&mut r, &mut db, &mut s, &view(None, -1), &mut rt), Seen::Green);
    // A range across a chunk border, from its own first instance.
    assert!(s.move_instances(1, 500, &matrices(700, None, 0.0)[500..650]));
    assert_eq!(center(&mut r, &mut db, &mut s, &shadowed, &mut rt), Seen::Red);

    // The red one moves behind the camera: nothing.
    assert!(s.move_instances(0, 0, &matrices(3000, Some(2000), -50.0)));
    assert_eq!(center(&mut r, &mut db, &mut s, &shadowed, &mut rt), Seen::Nothing);
    assert!(!s.move_instances(0, 2995, &matrices(10, None, 0.0)), "nothing past the batch's instances");
}

/// Frame times of 100k instanced cubes (a 316 x 316 grid seen from above at an angle, shadows on), static and moved
/// every frame, at 256 x 256: `cargo test --release -p zengine-render --test it instance_frame_times -- --ignored
/// --nocapture`.
#[test]
#[ignore]
fn instance_frame_times() {
    let Some(mut r) = renderer() else { return };
    let mut db = AssetDatabase::new();
    let mut s = scene();
    let mut rt = r.create_render_target(256, 256);
    let eye = Vec3::new(0.0, 120.0, -260.0);
    let vp = ViewParams {
        camera_pos: eye,
        view: Mat4::look_at_lh(eye, Vec3::new(0.0, 0.0, -40.0), Vec3::UP),
        proj: Mat4::perspective_fov_lh(60.0 * DEG2RAD, 1.0, 0.3, 1000.0),
        use_skybox: false,
        shadows: true,
        ..Default::default()
    };
    let grid = |t: f32| InstanceBatch {
        mesh: "builtin:Cube".into(),
        material: "builtin:Red".into(),
        matrices: (0..100_000)
            .map(|i| {
                let (x, z) = ((i % 316) as f32 * 1.5 - 237.0, (i / 316) as f32 * 1.5 - 237.0);
                Mat4::from_translation(Vec3::new(x, (x * 0.05 + t).sin(), z))
            })
            .collect(),
        layer: 0,
        cast_shadows: true,
        receive_shadows: true,
        ..Default::default()
    };
    let mut frame = |r: &mut Renderer, s: &mut Scene| {
        let t = std::time::Instant::now();
        r.render_scene(&mut db, s, &vp, &mut rt);
        r.readback_rgba(&rt).unwrap();
        t.elapsed().as_secs_f64() * 1000.0
    };
    let median = |mut v: Vec<f64>| {
        v.sort_by(f64::total_cmp);
        v[v.len() / 2]
    };
    const FRAMES: usize = 40;
    let empty = median((0..FRAMES).map(|_| frame(&mut r, &mut s)).collect());
    s.set_instances(vec![grid(0.0)]);
    let still = median((0..FRAMES).map(|_| frame(&mut r, &mut s)).collect());
    let draws = r.stats().draw_calls;
    // Alternate identical input poses to compare one changed chunk with the entire moved batch.
    let poses = [grid(1.), grid(2.)];
    let mut moved = |count: usize| {
        use zengine_platform::profiler::Profiler;
        let mut times = Vec::new();
        let mut tails = Vec::new();
        for k in 0..FRAMES {
            s.move_instances(0, 0, &poses[k % 2].matrices[..count]);
            Profiler::get().next_frame();
            times.push(frame(&mut r, &mut s));
            tails.push(Profiler::get().track("CPU.Items.Tail").unwrap().accum);
        }
        println!("move_instances: {count} matrices, CPU.Items.Tail {:.4} ms", median(tails));
        median(times)
    };
    let chunk = moved(256);
    let all = moved(100_000);
    println!("move_instances: one chunk {chunk:.2} ms, all {all:.2} ms");
    let moving = median(
        (0..FRAMES)
            .map(|k| {
                s.set_instances(vec![grid(k as f32 * 0.1)]);
                frame(&mut r, &mut s)
            })
            .collect(),
    );
    println!("instances: empty {empty:.2} ms, static {still:.2} ms, moving {moving:.2} ms, {draws} draw calls");
}

fn pixel_at(rgba: &[u8], x: u32, y: u32) -> [u8; 4] {
    let i = ((y * SIZE + x) * 4) as usize;
    [rgba[i], rgba[i + 1], rgba[i + 2], rgba[i + 3]]
}

#[test]
fn instance_data_tint_packing() {
    use zengine_render::cb::{InstanceData, mat_with_tint, pack_tint_pair, tint_packable};
    assert_eq!(std::mem::size_of::<InstanceData>(), 112);
    assert!(tint_packable(Color::WHITE));
    assert!(tint_packable(Color::rgba(0.25, 0.5, 0.75, 1.0)));
    assert!(!tint_packable(Color::rgba(2.0, 1.0, 1.0, 1.0)));
    assert!(!tint_packable(Color::rgba(-0.1, 0.5, 0.5, 1.0)));
    assert!(!tint_packable(Color::rgba(f32::NAN, 0.0, 0.0, 1.0)));

    let white = InstanceData::new(&Mat4::IDENTITY, Some(&Mat4::IDENTITY));
    assert_eq!((white.normal[7], white.normal[11]), (65535.0, 65535.0));

    let red = Color::rgba(1.0, 0.0, 0.0, 1.0);
    let (rg, ba) = pack_tint_pair(red);
    assert_eq!((rg, ba), (65280.0, 255.0));
    let inst = InstanceData::with_tint(&Mat4::IDENTITY, Some(&Mat4::IDENTITY), red);
    assert_eq!((inst.normal[7], inst.normal[11]), (65280.0, 255.0));
    let wm = mat_with_tint(&Mat4::IDENTITY, red);
    assert_eq!((wm[3], wm[7], wm[11]), (1.0, 65280.0, 255.0));
    let wm_white = mat_with_tint(&Mat4::IDENTITY, Color::WHITE);
    assert_eq!((wm_white[3], wm_white[7], wm_white[11]), (0.0, 0.0, 0.0));
}

#[test]
fn instance_batch_per_instance_tints_render_distinct_colors() {
    let Some(mut r) = renderer() else { return };
    let mut db = AssetDatabase::new();
    let mut s = scene();
    let mut rt = r.create_render_target(SIZE, SIZE);
    let all = view(None, -1);
    r.render_scene(&mut db, &mut s, &all, &mut rt);
    let empty = r.stats().draw_calls;

    s.set_instances(vec![InstanceBatch {
        mesh: "builtin:Cube".into(),
        material: "builtin:Default".into(),
        matrices: vec![
            Mat4::from_translation(Vec3::new(-1.5, 0.0, 0.0)),
            Mat4::from_translation(Vec3::new(1.5, 0.0, 0.0)),
        ],
        tints: vec![Color::rgba(1.0, 0.0, 0.0, 1.0), Color::rgba(0.0, 0.0, 1.0, 1.0)],
        layer: 0,
        cast_shadows: false,
        receive_shadows: false,
        ..Default::default()
    }]);
    r.render_scene(&mut db, &mut s, &all, &mut rt);
    let draws = r.stats().draw_calls;
    let img = r.readback_rgba(&rt).unwrap();
    let left = pixel_at(&img, SIZE / 4, SIZE / 2);
    let right = pixel_at(&img, SIZE * 3 / 4, SIZE / 2);
    assert_eq!(draws, empty + 1, "tinted instances must stay in one draw call");
    assert!(left[0] > 100 && left[0] > left[2] + 60, "expected red left instance, got {left:?}");
    assert!(right[2] > 100 && right[2] > right[0] + 60, "expected blue right instance, got {right:?}");
}

#[test]
fn dense_instances_write_depth_across_parallel_and_partial_moves() {
    use zengine_render::PipelineRendererKind::{Deferred, Forward};
    let Some(mut r) = renderer() else { return };
    let mut db = AssetDatabase::new();
    let mut rt = r.create_render_target(SIZE, SIZE);
    let mut s = scene();
    cube(&mut s, 0., "builtin:Red");
    let mut vp = view(None, -1);
    vp.config.geometry_mode = zengine_render::GeometryMode::Standard;
    vp.config.occlusion_min_triangles = 0;
    // Large enough to skip the second geometry pass. Alternate a bulk update
    // and a one-instance edit in the last, partial chunk of the same buffer.
    const N: usize = 8193;
    let at = |z| Mat4::from_translation(Vec3::new(0., 0., z));
    let mut matrices = vec![Mat4::from_translation(Vec3::new(60., 0., 0.)); N];
    for kind in [Forward, Deferred] {
        vp.config.renderer_kind = kind;
        for split in [true, false] {
            vp.history += 1;
            vp.occlusion_culling = split;
            matrices.fill(Mat4::from_translation(Vec3::new(60., 0., 0.)));
            matrices[N - 1] = at(2.);
            s.set_instances(vec![InstanceBatch {
                mesh: "builtin:Sphere".into(),
                material: "builtin:Green".into(),
                matrices: matrices.clone(),
                ..Default::default()
            }]);
            assert_eq!(center(&mut r, &mut db, &mut s, &vp, &mut rt), Seen::Red);
            matrices.fill(Mat4::from_translation(Vec3::new(-60., 0., 0.)));
            matrices[N - 1] = at(-2.);
            assert!(s.move_instances(0, 0, &matrices));
            assert_eq!(center(&mut r, &mut db, &mut s, &vp, &mut rt), Seen::Green);
            assert!(s.move_instances(0, N - 1, &[at(2.)]));
            assert_eq!(center(&mut r, &mut db, &mut s, &vp, &mut rt), Seen::Red);
            assert_eq!(center(&mut r, &mut db, &mut s, &vp, &mut rt), Seen::Red);
        }
    }
    // A manually selected cluster path still owns the depth pass on dense geometry.
    vp.config.renderer_kind = Forward;
    vp.config.geometry_mode = zengine_render::GeometryMode::Compute;
    vp.occlusion_culling = false;
    r.render_scene(&mut db, &mut s, &vp, &mut rt);
    let tracks = r.collect_gpu_timings(true);
    if r.gpu_timing_available() && r.compute_shaders() {
        assert!(tracks.iter().any(|&(name, _)| name == "GPU.Meshlets.Compute"), "{tracks:?}");
    }
    assert_eq!(center(&mut r, &mut db, &mut s, &vp, &mut rt), Seen::Red);
}

#[test]
fn instance_batch_big_gpu_culled_preserves_tint() {
    let Some(mut r) = renderer() else { return };
    let mut db = AssetDatabase::new();
    let mut s = scene();
    let mut rt = r.create_render_target(SIZE, SIZE);
    let all = view(None, -1);
    const N: usize = 4096;
    let mut matrices = Vec::with_capacity(N);
    let mut tints = Vec::with_capacity(N);
    for i in 0..N {
        let p = if i == 0 { Vec3::ZERO } else { Vec3::new(200.0 + i as f32 * 2.0, 0.0, 0.0) };
        matrices.push(Mat4::from_translation(p));
        tints.push(if i == 0 { Color::rgba(1.0, 0.0, 0.0, 1.0) } else { Color::rgba(0.0, 1.0, 0.0, 1.0) });
    }
    s.set_instances(vec![InstanceBatch {
        mesh: "builtin:Cube".into(),
        material: "builtin:Default".into(),
        matrices,
        tints,
        layer: 0,
        cast_shadows: false,
        receive_shadows: false,
        ..Default::default()
    }]);
    r.render_scene(&mut db, &mut s, &all, &mut rt);
    let img = r.readback_rgba(&rt).unwrap();
    let mid = pixel_at(&img, SIZE / 2, SIZE / 2);
    assert!(
        mid[0] > 100 && mid[0] > mid[1] + 60 && mid[0] > mid[2] + 60,
        "expected red GPU-culled instance, got {mid:?}"
    );
}

#[test]
fn foliage_instancer_renders_in_edit_mode_with_tints() {
    use zengine_math::Quat;
    use zengine_scene::components::FoliageInstancer;
    let Some(mut r) = renderer() else { return };
    let mut db = AssetDatabase::new();
    let mut s = scene();
    let mut rt = r.create_render_target(SIZE, SIZE);
    let all = view(None, -1);
    r.render_scene(&mut db, &mut s, &all, &mut rt);
    let empty = r.stats().draw_calls;

    // No Scene::set_instances and no child MeshRenderers: pure Edit Mode FoliageInstancer component.
    let go = s.create("Foliage", None);
    let cid = s.add_component(go, "FoliageInstancer").unwrap();
    {
        let f = s.get_as_mut::<FoliageInstancer>(cid).unwrap();
        f.mesh = "builtin:Cube".into();
        f.material = "builtin:Default".into();
        f.add_instance(Vec3::new(-1.5, 0.0, 0.0), Quat::IDENTITY, Vec3::ONE, Color::rgba(1.0, 0.0, 0.0, 1.0));
        f.add_instance(Vec3::new(1.5, 0.0, 0.0), Quat::IDENTITY, Vec3::ONE, Color::rgba(0.0, 1.0, 0.0, 1.0));
    }
    r.render_scene(&mut db, &mut s, &all, &mut rt);
    let draws = r.stats().draw_calls;
    let img = r.readback_rgba(&rt).unwrap();
    let left = pixel_at(&img, SIZE / 4, SIZE / 2);
    let right = pixel_at(&img, SIZE * 3 / 4, SIZE / 2);
    assert_eq!(draws, empty + 1, "foliage batch must render in one instanced draw");
    assert!(left[0] > 100 && left[0] > left[1] + 60, "expected red left foliage, got {left:?}");
    assert!(right[1] > 100 && right[1] > right[0] + 60, "expected green right foliage, got {right:?}");

    // Clearing the component immediately removes its instances in Edit Mode.
    s.get_as_mut::<FoliageInstancer>(cid).unwrap().clear();
    assert_eq!(center(&mut r, &mut db, &mut s, &all, &mut rt), Seen::Nothing);
    assert_eq!(pixel_at(&r.readback_rgba(&rt).unwrap(), SIZE / 4, SIZE / 2)[0], 0);
}

#[test]
fn static_mesh_renderers_auto_batch_across_distinct_tints() {
    let Some(mut r) = renderer() else { return };
    let mut db = AssetDatabase::new();
    let mut s = scene();
    let mut rt = r.create_render_target(SIZE, SIZE);
    let all = view(None, -1);
    r.render_scene(&mut db, &mut s, &all, &mut rt);
    let empty = r.stats().draw_calls;

    let tints = [
        Color::rgba(1.0, 0.0, 0.0, 1.0),
        Color::rgba(0.0, 1.0, 0.0, 1.0),
        Color::rgba(0.0, 0.0, 1.0, 1.0),
        Color::rgba(1.0, 1.0, 0.0, 1.0),
        Color::rgba(1.0, 0.0, 1.0, 1.0),
        Color::rgba(0.0, 1.0, 1.0, 1.0),
    ];
    for (i, &tint) in tints.iter().enumerate() {
        let x = if i == 0 {
            -1.5
        } else if i == 1 {
            1.5
        } else {
            -3.0 + i as f32 * 0.4
        };
        let y = if i < 2 { 0.0 } else { 1.8 };
        let (go, cid) = cube(&mut s, x, "builtin:Default");
        s.transform_mut(go).local_position = Vec3::new(x, y, 0.0);
        s.get_as_mut::<MeshRenderer>(cid).unwrap().tint = tint;
    }
    r.render_scene(&mut db, &mut s, &all, &mut rt);
    let draws = r.stats().draw_calls;
    let img = r.readback_rgba(&rt).unwrap();
    let left = pixel_at(&img, SIZE / 4, SIZE / 2);
    let right = pixel_at(&img, SIZE * 3 / 4, SIZE / 2);
    assert_eq!(draws, empty + 1, "6 static MeshRenderers with distinct tints must share 1 draw call");
    assert!(left[0] > 100 && left[0] > left[1] + 60, "expected red left cube, got {left:?}");
    assert!(right[1] > 100 && right[1] > right[0] + 60, "expected green right cube, got {right:?}");
}

#[test]
fn instance_batch_multi_lod_gpu_culling_routes_and_preserves_tint() {
    use zengine_scene::{InstanceImpostorMode, InstanceLod};
    let Some(mut r) = renderer() else { return };
    let mut db = AssetDatabase::new();
    let mut s = scene();
    let mut rt = r.create_render_target(SIZE, SIZE);
    let eye = Vec3::new(0.0, 0.0, -5.0);
    let vp = ViewParams {
        camera_pos: eye,
        view: Mat4::look_at_lh(eye, Vec3::ZERO, Vec3::UP),
        proj: Mat4::perspective_fov_lh(60.0 * DEG2RAD, 1.0, 0.1, 200.0),
        use_skybox: false,
        clear_color: Color::BLACK,
        shadows: false,
        ..Default::default()
    };

    const N: usize = 4096;
    let mut matrices = Vec::with_capacity(N);
    let mut tints = Vec::with_capacity(N);
    // Instance 0: near (dist 5 -> LOD0, Default mat * red tint = red) at left quarter.
    matrices.push(Mat4::from_translation(Vec3::new(-1.45, 0.0, 0.0)));
    tints.push(Color::rgba(1.0, 0.0, 0.0, 1.0));
    // Instance 1: mid (dist 15 -> LOD1, Green mat * white tint = green) at center.
    matrices.push(Mat4::trs(Vec3::new(0.0, 0.0, 10.0), zengine_math::Quat::IDENTITY, Vec3::new(2.0, 2.0, 2.0)));
    tints.push(Color::WHITE);
    // Instance 2: far impostor (dist 30 -> LOD2, Blue mat * white tint = blue) at right quarter (x = 30 * tan(30) * 0.5).
    matrices.push(Mat4::trs(Vec3::new(8.66, 0.0, 25.0), zengine_math::Quat::IDENTITY, Vec3::new(3.0, 3.0, 3.0)));
    tints.push(Color::WHITE);
    // Instance 3: beyond max_distance (dist 60 -> culled even though in frustum, top center stays black).
    matrices.push(Mat4::trs(Vec3::new(0.0, 17.3, 55.0), zengine_math::Quat::IDENTITY, Vec3::new(6.0, 6.0, 6.0)));
    tints.push(Color::rgba(1.0, 1.0, 0.0, 1.0));
    // Remaining instances off-screen.
    for i in 4..N {
        matrices.push(Mat4::from_translation(Vec3::new(500.0 + i as f32 * 2.0, 0.0, 0.0)));
        tints.push(Color::WHITE);
    }

    s.set_instances(vec![InstanceBatch {
        mesh: "builtin:Cube".into(),
        material: "builtin:Default".into(),
        matrices,
        tints,
        lods: vec![
            InstanceLod {
                mesh: "builtin:Cube".into(),
                material: "builtin:Default".into(),
                max_distance: 10.0,
                impostor: InstanceImpostorMode::None,
                ..Default::default()
            },
            InstanceLod {
                mesh: "builtin:Cube".into(),
                material: "builtin:Green".into(),
                max_distance: 22.0,
                impostor: InstanceImpostorMode::CrossCard,
                ..Default::default()
            },
            InstanceLod {
                mesh: "builtin:Cube".into(),
                material: "builtin:Blue".into(),
                max_distance: 45.0,
                impostor: InstanceImpostorMode::Octahedral,
                ..Default::default()
            },
        ],
        cast_shadows: false,
        receive_shadows: false,
        ..Default::default()
    }]);

    r.render_scene(&mut db, &mut s, &vp, &mut rt);
    let img = r.readback_rgba(&rt).unwrap();
    let near_px = pixel_at(&img, SIZE / 4, SIZE / 2);
    let mid_px = pixel_at(&img, SIZE / 2, SIZE / 2);
    let far_px = pixel_at(&img, SIZE * 3 / 4, SIZE / 2);
    let culled_px = pixel_at(&img, SIZE / 2, SIZE / 4);
    assert!(near_px[0] > 100 && near_px[0] > near_px[1] + 50, "expected LOD0 red tinted, got {near_px:?}");
    assert!(mid_px[1] > 50 && mid_px[1] > mid_px[0] + 30, "expected LOD1 green, got {mid_px:?}");
    assert!(far_px[2] > 50 && far_px[2] > far_px[0] + 30, "expected LOD2 impostor blue, got {far_px:?}");
    assert!(
        culled_px[0] < 12 && culled_px[1] < 12 && culled_px[2] < 12,
        "expected distant instance culled, got {culled_px:?}"
    );
}

#[test]
fn instance_batch_multi_lod_cpu_fallback_routes_and_culls() {
    use zengine_scene::{InstanceImpostorMode, InstanceLod};
    let Some(mut r) = renderer() else { return };
    let mut db = AssetDatabase::new();
    let mut s = scene();
    let mut rt = r.create_render_target(SIZE, SIZE);
    let eye = Vec3::new(0.0, 0.0, -5.0);
    let vp = ViewParams {
        camera_pos: eye,
        view: Mat4::look_at_lh(eye, Vec3::ZERO, Vec3::UP),
        proj: Mat4::perspective_fov_lh(60.0 * DEG2RAD, 1.0, 0.1, 200.0),
        use_skybox: false,
        clear_color: Color::BLACK,
        shadows: false,
        ..Default::default()
    };

    // Small batch (< MIN_INSTANCES) exercises the CPU fallback LOD path.
    s.set_instances(vec![InstanceBatch {
        mesh: "builtin:Cube".into(),
        material: "builtin:Default".into(),
        matrices: vec![
            Mat4::from_translation(Vec3::new(-1.5, 0.0, 0.0)), // dist 5 -> LOD0 (red tint)
            Mat4::from_translation(Vec3::new(0.0, 0.0, 10.0)), // dist 15 -> LOD1 (green)
            Mat4::from_translation(Vec3::new(0.0, 0.0, 55.0)), // dist 60 -> culled
        ],
        tints: vec![Color::rgba(1.0, 0.0, 0.0, 1.0), Color::WHITE, Color::rgba(1.0, 1.0, 0.0, 1.0)],
        lods: vec![
            InstanceLod {
                mesh: "builtin:Cube".into(),
                material: "builtin:Default".into(),
                max_distance: 10.0,
                impostor: InstanceImpostorMode::None,
                ..Default::default()
            },
            InstanceLod {
                mesh: "builtin:Cube".into(),
                material: "builtin:Green".into(),
                max_distance: 25.0,
                impostor: InstanceImpostorMode::CrossCard,
                ..Default::default()
            },
        ],
        cast_shadows: false,
        receive_shadows: false,
        ..Default::default()
    }]);

    r.render_scene(&mut db, &mut s, &vp, &mut rt);
    let img = r.readback_rgba(&rt).unwrap();
    let near_px = pixel_at(&img, SIZE / 4, SIZE / 2);
    let mid_px = pixel_at(&img, SIZE / 2, SIZE / 2);
    assert!(near_px[0] > 100 && near_px[0] > near_px[1] + 50, "expected CPU LOD0 red tint, got {near_px:?}");
    assert!(mid_px[1] > 50 && mid_px[1] > mid_px[0] + 30, "expected CPU LOD1 green, got {mid_px:?}");
}

#[test]
fn terrain_geomipmap_lod_switches_with_camera_distance() {
    use zengine_scene::components::Terrain;
    let Some(mut r) = renderer() else { return };
    let mut db = AssetDatabase::new();
    let mut s = scene();
    let mut rt = r.create_render_target(SIZE, SIZE);
    let go = s.create("Tile", None);
    let tid = s.add_component(go, "Terrain").unwrap();
    {
        let t = s.get_as_mut::<Terrain>(tid).unwrap();
        t.resolution = 17;
        t.size = Vec3::new(16.0, 4.0, 16.0);
        t.lod_distance = 10.0;
        t.material = "builtin:Green".into();
        t.ensure_data();
    }
    let vp_near = ViewParams {
        camera_pos: Vec3::new(8.0, 4.0, 0.0),
        view: Mat4::look_at_lh(Vec3::new(8.0, 4.0, 0.0), Vec3::new(8.0, 0.0, 8.0), Vec3::UP),
        proj: Mat4::perspective_fov_lh(60.0 * DEG2RAD, 1.0, 0.1, 300.0),
        use_skybox: false,
        shadows: false,
        ..Default::default()
    };
    r.render_scene(&mut db, &mut s, &vp_near, &mut rt);
    let tris_near = r.stats().triangles;

    let vp_far = ViewParams {
        camera_pos: Vec3::new(8.0, 20.0, -50.0),
        view: Mat4::look_at_lh(Vec3::new(8.0, 20.0, -50.0), Vec3::new(8.0, 0.0, 8.0), Vec3::UP),
        proj: Mat4::perspective_fov_lh(60.0 * DEG2RAD, 1.0, 0.1, 300.0),
        use_skybox: false,
        shadows: false,
        ..Default::default()
    };
    r.render_scene(&mut db, &mut s, &vp_far, &mut rt);
    let tris_far = r.stats().triangles;
    assert!(
        tris_near > 0 && tris_far > 0 && tris_far < tris_near,
        "expected coarser LOD far away: {tris_near} -> {tris_far}"
    );
}

#[test]
fn cutout_shadow_distance_and_opaque_proxy_in_shadow_pass() {
    use zengine_assets::Material;
    use zengine_scene::components::Light;

    let Some(mut r) = renderer() else { return };
    let mut db = AssetDatabase::new();
    register_builtin_components();
    let mut s = Scene::new();

    // Directional sun shining from (+1, +1, 0) down-left onto a white ground plane at y = 0.
    let sun = s.create("Sun", None);
    s.transform_mut(sun).local_rotation =
        zengine_math::Quat::look_rotation(Vec3::new(-1.0, -1.0, 0.0).normalize(), Vec3::UP);
    s.settings.ambient_intensity = 0.1;
    let lid = s.add_component(sun, "Light").unwrap();
    {
        let l = s.get_as_mut::<Light>(lid).unwrap();
        l.light_type = 0;
        l.intensity = 1.5;
        l.shadows = true;
        l.shadow_strength = 1.0;
    }

    let ground = s.create("Ground", None);
    s.transform_mut(ground).local_position = Vec3::new(0.0, -0.5, 0.0);
    s.transform_mut(ground).local_scale = Vec3::new(40.0, 1.0, 40.0);
    let gmr = s.add_component(ground, "MeshRenderer").unwrap();
    {
        let m = s.get_as_mut::<MeshRenderer>(gmr).unwrap();
        m.mesh = "builtin:Cube".into();
        m.material = "builtin:Default".into();
        m.cast_shadows = false;
        m.receive_shadows = true;
    }

    // Cutout material whose alpha is below cutoff: without an opaque shadow proxy, its cutout shadow is discarded.
    db.register_transient_material(
        "test:invisible_cutout",
        Some(std::sync::Arc::new(Material {
            name: "InvisibleCutout".into(),
            color: Color::rgba(0.2, 0.8, 0.2, 0.0),
            blend_mode: 1,
            cutoff: 0.5,
            double_sided: true,
            ..Default::default()
        })),
    );

    let eye = Vec3::new(0.0, 6.0, -10.0);
    let vp = ViewParams {
        camera_pos: eye,
        view: Mat4::look_at_lh(eye, Vec3::ZERO, Vec3::UP),
        proj: Mat4::perspective_fov_lh(60.0 * DEG2RAD, 1.0, 0.1, 200.0),
        use_skybox: false,
        clear_color: Color::BLACK,
        shadows: true,
        shadow_cascades: 2,
        shadow_distance: 80.0,
        ..Default::default()
    };
    let mut rt = r.create_render_target(64, 64);

    // 1. Baseline: no casters, ground center is brightly lit.
    r.render_scene(&mut db, &mut s, &vp, &mut rt);
    let base_img = r.readback_rgba(&rt).unwrap();
    let base_px = pixel_at(&base_img, 32, 32);
    assert!(base_px[0] > 100, "expected lit ground baseline, got {base_px:?}");

    // 2. Opaque caster at (4, 4, 0) casts its shadow onto (0, 0, 0) without blocking the camera sightline.
    // Distance from camera (0, 6, -10) is ~11 m, so shadow_distance=5.0 culls it.
    let caster_mat = Mat4::trs(Vec3::new(4.0, 4.0, 0.0), zengine_math::Quat::IDENTITY, Vec3::new(3.0, 3.0, 3.0));
    s.set_instances(vec![InstanceBatch {
        mesh: "builtin:Cube".into(),
        material: "builtin:Default".into(),
        matrices: vec![caster_mat],
        cast_shadows: true,
        receive_shadows: false,
        shadow_distance: 5.0,
        ..Default::default()
    }]);
    r.render_scene(&mut db, &mut s, &vp, &mut rt);
    let culled_img = r.readback_rgba(&rt).unwrap();
    let culled_px = pixel_at(&culled_img, 32, 32);
    assert!(
        culled_px[0] as i32 + 20 >= base_px[0] as i32,
        "expected shadow culled beyond shadow_distance=5 (base={base_px:?}, got={culled_px:?})"
    );

    // 3. Same caster with shadow_distance covering camera distance: casts shadow onto the ground.
    s.set_instances(vec![InstanceBatch {
        mesh: "builtin:Cube".into(),
        material: "builtin:Default".into(),
        matrices: vec![caster_mat],
        cast_shadows: true,
        receive_shadows: false,
        shadow_distance: 40.0,
        ..Default::default()
    }]);
    r.render_scene(&mut db, &mut s, &vp, &mut rt);
    let shadowed_img = r.readback_rgba(&rt).unwrap();
    let mut max_shadow_diff = 0i32;
    let mut shadow_xy = (32u32, 32u32);
    for y in 0..64u32 {
        for x in 0..64u32 {
            let d = pixel_at(&culled_img, x, y)[0] as i32 - pixel_at(&shadowed_img, x, y)[0] as i32;
            if d > max_shadow_diff {
                max_shadow_diff = d;
                shadow_xy = (x, y);
            }
        }
    }
    let (sx, sy) = shadow_xy;
    let base_s = pixel_at(&base_img, sx, sy);
    let culled_s = pixel_at(&culled_img, sx, sy);
    let shadowed_s = pixel_at(&shadowed_img, sx, sy);
    assert!(
        max_shadow_diff > 100 && culled_s[0] as i32 + 20 >= base_s[0] as i32,
        "expected shadow within shadow_distance=40 and culled at 5 (at {shadow_xy:?}: base={base_s:?}, culled={culled_s:?}, shadowed={shadowed_s:?})"
    );

    // 4. Cutout caster whose alpha is discarded casts NO shadow when shadow_proxy_mesh is empty.
    s.set_instances(vec![InstanceBatch {
        mesh: "builtin:Cube".into(),
        material: "test:invisible_cutout".into(),
        matrices: vec![caster_mat],
        cast_shadows: true,
        receive_shadows: false,
        shadow_distance: 40.0,
        ..Default::default()
    }]);
    r.render_scene(&mut db, &mut s, &vp, &mut rt);
    let no_proxy_img = r.readback_rgba(&rt).unwrap();
    let no_proxy_px = pixel_at(&no_proxy_img, sx, sy);
    assert!(
        no_proxy_px[0] as i32 + 20 >= base_s[0] as i32,
        "expected fully-discarded cutout to cast no shadow without proxy (base={base_s:?}, got={no_proxy_px:?})"
    );

    // 5. Same cutout caster WITH opaque shadow_proxy_mesh = "builtin:Cube" casts a solid shadow via opaque path.
    s.set_instances(vec![InstanceBatch {
        mesh: "builtin:Cube".into(),
        material: "test:invisible_cutout".into(),
        matrices: vec![caster_mat],
        cast_shadows: true,
        receive_shadows: false,
        shadow_distance: 40.0,
        shadow_proxy_mesh: "builtin:Cube".into(),
        ..Default::default()
    }]);
    r.render_scene(&mut db, &mut s, &vp, &mut rt);
    let proxy_img = r.readback_rgba(&rt).unwrap();
    let proxy_px = pixel_at(&proxy_img, sx, sy);
    assert!(
        proxy_px[0] as i32 + 100 < base_s[0] as i32,
        "expected opaque shadow_proxy_mesh to cast solid shadow (base={base_s:?}, got={proxy_px:?})"
    );
}

#[test]
fn gpu_instance_cull_shadow_distance_and_lod_bias() {
    use zengine_scene::components::Light;
    use zengine_scene::{InstanceImpostorMode, InstanceLod};

    let Some(mut r) = renderer() else { return };
    let mut db = AssetDatabase::new();
    register_builtin_components();
    let mut s = Scene::new();

    let sun = s.create("Sun", None);
    s.transform_mut(sun).local_rotation =
        zengine_math::Quat::look_rotation(Vec3::new(-1.0, -1.0, 0.0).normalize(), Vec3::UP);
    s.settings.ambient_intensity = 0.1;
    let lid = s.add_component(sun, "Light").unwrap();
    {
        let l = s.get_as_mut::<Light>(lid).unwrap();
        l.light_type = 0;
        l.intensity = 1.5;
        l.shadows = true;
        l.shadow_strength = 1.0;
    }

    let ground = s.create("Ground", None);
    s.transform_mut(ground).local_position = Vec3::new(0.0, -0.5, 0.0);
    s.transform_mut(ground).local_scale = Vec3::new(40.0, 1.0, 40.0);
    let gmr = s.add_component(ground, "MeshRenderer").unwrap();
    {
        let m = s.get_as_mut::<MeshRenderer>(gmr).unwrap();
        m.mesh = "builtin:Cube".into();
        m.material = "builtin:Default".into();
        m.cast_shadows = false;
        m.receive_shadows = true;
    }

    const N: usize = 4096;
    let mut matrices = Vec::with_capacity(N);
    matrices.push(Mat4::trs(Vec3::new(4.0, 4.0, 0.0), zengine_math::Quat::IDENTITY, Vec3::new(3.0, 3.0, 3.0)));
    for i in 1..N {
        matrices.push(Mat4::from_translation(Vec3::new(500.0 + i as f32 * 2.0, 4.0, 0.0)));
    }

    let eye = Vec3::new(0.0, 6.0, -10.0);
    let vp = ViewParams {
        camera_pos: eye,
        view: Mat4::look_at_lh(eye, Vec3::ZERO, Vec3::UP),
        proj: Mat4::perspective_fov_lh(60.0 * DEG2RAD, 1.0, 0.1, 200.0),
        use_skybox: false,
        clear_color: Color::BLACK,
        shadows: true,
        shadow_cascades: 2,
        shadow_distance: 80.0,
        ..Default::default()
    };
    let mut rt = r.create_render_target(64, 64);

    // Multi-LOD GPU batch with shadow_distance=5.0 culls instance 0 (~13.5 m away) from the shadow map.
    let lods = vec![
        InstanceLod {
            mesh: "builtin:Cube".into(),
            material: "builtin:Default".into(),
            max_distance: 30.0,
            impostor: InstanceImpostorMode::None,
            ..Default::default()
        },
        InstanceLod {
            mesh: "builtin:Cube".into(),
            material: "builtin:Green".into(),
            max_distance: 100.0,
            impostor: InstanceImpostorMode::CrossCard,
            ..Default::default()
        },
    ];
    s.set_instances(vec![InstanceBatch {
        mesh: "builtin:Cube".into(),
        material: "builtin:Default".into(),
        matrices: matrices.clone(),
        lods: lods.clone(),
        cast_shadows: true,
        receive_shadows: false,
        shadow_distance: 5.0,
        shadow_lod_bias: 1,
        ..Default::default()
    }]);
    r.render_scene(&mut db, &mut s, &vp, &mut rt);
    let culled_img = r.readback_rgba(&rt).unwrap();

    // Raising shadow_distance to 40.0 keeps instance 0 in the shadow map (biased to LOD 1).
    s.set_instances(vec![InstanceBatch {
        mesh: "builtin:Cube".into(),
        material: "builtin:Default".into(),
        matrices,
        lods,
        cast_shadows: true,
        receive_shadows: false,
        shadow_distance: 40.0,
        shadow_lod_bias: 1,
        ..Default::default()
    }]);
    r.render_scene(&mut db, &mut s, &vp, &mut rt);
    let shadowed_img = r.readback_rgba(&rt).unwrap();

    let mut max_shadow_diff = 0i32;
    let mut shadow_xy = (0u32, 0u32);
    for y in 0..64u32 {
        for x in 0..64u32 {
            let d = pixel_at(&culled_img, x, y)[0] as i32 - pixel_at(&shadowed_img, x, y)[0] as i32;
            if d > max_shadow_diff {
                max_shadow_diff = d;
                shadow_xy = (x, y);
            }
        }
    }
    assert!(max_shadow_diff > 100, "expected GPU shadow_distance cull (max_diff={max_shadow_diff}@{shadow_xy:?})");
}

fn cluster_grid() -> zengine_assets::Mesh {
    use zengine_assets::{Mesh, Vertex};
    // A continuous surface with most of its triangles outside the frustum. The winding faces the camera.
    let mut mesh = Mesh::default();
    let side = 256;
    for y in 0..=side {
        for x in 0..=side {
            let p = Vec3::new(x as f32 / 8.0 - 16., y as f32 / 8.0 - 16., 0.);
            mesh.vertices.push(Vertex { position: p, normal: -Vec3::FORWARD, ..Default::default() });
            if x < side && y < side {
                let i = y * (side + 1) + x;
                let j = i + side + 1;
                mesh.indices.extend([i, j, j + 1, i, j + 1, i + 1]);
            }
        }
    }
    mesh.recalculate_bounds();
    mesh
}

#[test]
fn pipeline_geometry_switches_on_a_cached_mesh() {
    use zengine_render::GeometryMode::{Auto, Compute, MeshShader, Standard, VulkanDgc, WorkGraph};
    if !crate::common::alone_with(
        "draw_list::pipeline_geometry_switches_on_a_cached_mesh",
        &[("ZENGINE_MESHLETS", "auto".as_ref()), ("ZENGINE_DGC", "0".as_ref())],
    ) {
        return;
    }
    let Some(mut r) = renderer() else { return };
    let mut db = AssetDatabase::new();
    let mut s = scene();
    db.register_transient_mesh("test:grid", Some(std::sync::Arc::new(cluster_grid())));
    let (_, id) = cube(&mut s, 0.0, "builtin:Default");
    s.get_as_mut::<MeshRenderer>(id).unwrap().mesh = "test:grid".into();
    let mut vp = view(None, -1);
    vp.occlusion_culling = false;
    let mut rt = r.create_render_target(128, 128);
    let mut baseline = None;
    // Compute first exercises the lazy mesh shader remap. Revisit Standard after the graph and DGC.
    for mode in [Standard, Compute, MeshShader, WorkGraph, VulkanDgc, Standard, Auto] {
        vp.config.geometry_mode = mode;
        r.render_scene(&mut db, &mut s, &vp, &mut rt);
        let stamps = r.collect_gpu_timings(true);
        let tracks: Vec<_> = stamps.iter().filter(|(name, _)| name.starts_with("GPU.Meshlets.")).map(|x| x.0).collect();
        eprintln!("NOTE: {mode:?} -> {tracks:?}");
        if r.gpu_timing_available() && r.compute_shaders() {
            match mode {
                Standard => assert!(tracks.is_empty()),
                Auto => assert!(tracks.iter().all(|t| *t == "GPU.Meshlets.Compute" || *t == "GPU.Meshlets.MeshShader")),
                Compute | VulkanDgc => assert_eq!(tracks, ["GPU.Meshlets.Compute"]),
                _ => assert_eq!(tracks.len(), 1),
            }
        }
        let pixels = r.readback_rgba(&rt).unwrap();
        let reference = baseline.get_or_insert_with(|| pixels.clone());
        assert_eq!(pixels.iter().zip(reference.iter()).filter(|(a, b)| a != b).count(), 0, "{mode:?} changed pixels");
    }
    vp.camera_pos = Vec3::new(0., 0., -50.);
    vp.view = Mat4::look_at_lh(vp.camera_pos, Vec3::ZERO, Vec3::UP);
    r.render_scene(&mut db, &mut s, &vp, &mut rt);
    assert!(!r.collect_gpu_timings(true).iter().any(|(t, _)| t.starts_with("GPU.Meshlets.")), "fully visible in Auto");
    let messages = r.debug_messages();
    assert!(messages.is_empty(), "{messages:?}");
}

#[test]
fn partially_visible_meshlets_match_the_indexed_depth_pass() {
    use crate::common::{ALONE, alone_with};
    if std::env::var_os(ALONE).is_none() {
        let name = "draw_list::partially_visible_meshlets_match_the_indexed_depth_pass";
        for mode in ["compute", "mesh", "graph"] {
            alone_with(name, &[("ZENGINE_MESHLETS", mode.as_ref()), ("ZENGINE_DGC", "1".as_ref())]);
        }
        return;
    }
    let Some(mut r) = renderer() else { return };
    let mut db = AssetDatabase::new();
    let mut scene = scene();
    let mesh = cluster_grid();
    db.register_transient_mesh("test:grid", Some(std::sync::Arc::new(mesh)));
    let (_, id) = cube(&mut scene, 0.0, "builtin:Default");
    scene.get_as_mut::<MeshRenderer>(id).unwrap().mesh = "test:grid".into();
    let mut vp = view(None, -1);
    vp.occlusion_culling = false;
    let mut rt = r.create_render_target(256, 256);
    r.set_frame_capture(true, -1);
    r.render_scene(&mut db, &mut scene, &vp, &mut rt);
    let expected = r.readback_rgba(&rt).unwrap();
    r.set_frame_capture(false, -1);
    assert!(expected.as_chunks::<4>().0.iter().filter(|p| p[0] > 10).count() > 60000);
    let mut samples = Vec::new();
    let mut main = Vec::new();
    let mut paths = Vec::new();
    for i in 0..72 {
        r.render_scene(&mut db, &mut scene, &vp, &mut rt);
        let times = r.collect_gpu_timings(true);
        if i >= 8 {
            for (name, ms) in times {
                if name == "GPU.ZPrepass" {
                    samples.push(ms);
                }
                if name == "GPU.Main" {
                    main.push(ms);
                }
                if name.starts_with("GPU.Meshlets") && !paths.contains(&name) {
                    paths.push(name);
                }
            }
        }
    }
    let got = r.readback_rgba(&rt).unwrap();
    assert_eq!(got.iter().zip(&expected).filter(|(a, b)| a != b).count(), 0, "lost or shifted triangles");
    if r.gpu_timing_available() {
        samples.sort_by(f64::total_cmp);
        main.sort_by(f64::total_cmp);
        assert!(!samples.is_empty() && !main.is_empty());
        eprintln!("NOTE: {paths:?}, ZPrepass {} ms, GPU.Main {} ms", samples[samples.len() / 2], main[main.len() / 2]);
        if std::env::var("ZENGINE_MESHLETS").is_ok_and(|v| v != "off") {
            assert!(!paths.is_empty(), "meshlet path was not exercised");
        }
    }
    let messages = r.debug_messages();
    assert!(messages.is_empty(), "{messages:?}");
}

#[test]
fn octahedral_impostor_faces_each_view_and_uses_the_baked_tile() {
    use std::sync::Arc;
    use zengine_assets::{Material, Mesh, Texture, Vertex};
    use zengine_math::Vec2;
    use zengine_scene::{InstanceImpostorMode, InstanceLod};

    let Some(mut r) = renderer() else { return };
    let mut db = AssetDatabase::new();
    let mut s = scene();
    let mut rt = r.create_render_target(SIZE, SIZE);
    // The baker emits the +Z tile with a half-texel inset, here in a rectangular 3x2 atlas.
    let mut mesh = Mesh {
        indices: vec![0, 1, 2, 0, 2, 3],
        vertices: [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)]
            .into_iter()
            .map(|(x, y)| Vertex {
                position: Vec3::new(x, y, 0.0),
                normal: Vec3::FORWARD,
                uv: Vec2::new((40.0 + 7.5 * x) / 48.0, (8.0 - 7.5 * y) / 32.0),
            })
            .collect(),
        ..Default::default()
    };
    mesh.recalculate_bounds();
    db.register_transient_mesh("test:quad", Some(Arc::new(mesh)));
    let rgba = (0..48 * 32)
        .flat_map(|i| match (i % 48 / 16, i / (48 * 16)) {
            (2, 0) => [255, 0, 0, 255],
            (0, 1) => [0, 255, 0, 255],
            (2, 1) => [0, 0, 255, 255],
            _ => [0; 4],
        })
        .collect();
    db.register_transient_texture(
        "test:atlas",
        Some(Arc::new(Texture { width: 48, height: 32, rgba, mipmaps: false, ..Default::default() })),
    );
    db.register_transient_material(
        "test:leaf",
        Some(Arc::new(Material {
            shader: "Unlit".into(),
            color: Color::WHITE,
            albedo_map: "test:atlas".into(),
            double_sided: true,
            blend_mode: 1,
            ..Default::default()
        })),
    );
    for count in [1, 1024] {
        let mut matrices = vec![Mat4::from_translation(Vec3::new(0.0, 200.0, 0.0)); count];
        matrices[0] = Mat4::IDENTITY;
        s.set_instances(vec![InstanceBatch {
            mesh: "builtin:Cube".into(),
            material: "builtin:Default".into(),
            matrices,
            lods: vec![
                InstanceLod { max_distance: 2.0, ..Default::default() },
                InstanceLod {
                    mesh: "test:quad".into(),
                    material: "test:leaf".into(),
                    impostor: InstanceImpostorMode::Octahedral,
                    ..Default::default()
                },
            ],
            ..Default::default()
        }]);
        for (channel, eye) in
            [Vec3::new(0.0, 0.0, 5.0), Vec3::new(0.0, 0.0, -5.0), Vec3::new(5.0, 0.0, 0.0)].into_iter().enumerate()
        {
            let vp =
                ViewParams { camera_pos: eye, view: Mat4::look_at_lh(eye, Vec3::ZERO, Vec3::UP), ..view(None, -1) };
            r.render_scene(&mut db, &mut s, &vp, &mut rt);
            let px = pixel_at(&r.readback_rgba(&rt).unwrap(), SIZE / 2, SIZE / 2);
            assert!(
                px[channel] > 100 && px[(channel + 1) % 3] < 30 && px[(channel + 2) % 3] < 30,
                "count={count} eye={eye:?} expected channel {channel}, got {px:?}"
            );
        }
    }
}

#[test]
fn instanced_meshlets_preserve_lod_and_occlusion() {
    use zengine_render::GeometryMode::{Auto, Compute, MeshShader, Standard, VulkanDgc};
    use zengine_render::PipelineRendererKind::{Deferred, Forward};
    use zengine_scene::InstanceLod;
    if !crate::common::alone_with(
        "draw_list::instanced_meshlets_preserve_lod_and_occlusion",
        &[("ZENGINE_MESHLETS", "auto".as_ref()), ("ZENGINE_DGC", "0".as_ref())],
    ) {
        return;
    }
    let Some(mut r) = renderer() else { return };
    let mut db = AssetDatabase::new();
    let mut s = scene();
    let mut vp = view(None, -1);
    let mut rt = r.create_render_target(192, 192);
    // Two nonempty LODs, a partial amplification group and many rejected instances.
    let mut matrices = vec![Mat4::from_translation(Vec3::new(0., 500., 0.)); 1025];
    for (i, world) in matrices.iter_mut().take(177).enumerate() {
        let d = if i % 2 == 0 { 5. } else { 14. };
        let pos = Vec3::new((i % 15) as f32 - 7., (i / 15) as f32 - 5.5, 0.) * (d / 12.);
        *world = Mat4::trs(pos + Vec3::new(0., 0., d - 5.), zengine_math::Quat::IDENTITY, Vec3::ONE * (d / 16.));
    }
    s.set_instances(vec![InstanceBatch {
        mesh: "builtin:Cube".into(),
        material: "builtin:Default".into(),
        matrices,
        lods: vec![
            InstanceLod {
                mesh: "builtin:Cube".into(),
                material: "builtin:Red".into(),
                max_distance: 10.,
                ..Default::default()
            },
            InstanceLod {
                mesh: "builtin:Sphere".into(),
                material: "builtin:Green".into(),
                max_distance: 24.,
                ..Default::default()
            },
        ],
        cast_shadows: false,
        receive_shadows: false,
        ..Default::default()
    }]);
    let (wall, _) = cube(&mut s, -1., "builtin:Blue");
    s.transform_mut(wall).local_position.z = -2.;
    s.transform_mut(wall).local_scale = Vec3::new(1.95, 4., 0.15);
    vp.config.occlusion_min_triangles = 0;
    for (kind, split) in [(Forward, false), (Deferred, true)] {
        vp.config.renderer_kind = kind;
        vp.occlusion_culling = split;
        let mut baseline = None;
        for mode in [Standard, Compute, MeshShader, VulkanDgc, Auto] {
            vp.history += 1;
            vp.config.geometry_mode = mode;
            let mut snapshots = Vec::new();
            let mut tracks = FastSet::default();
            let mut gbuffer = false;
            for x in [-1., -1., -20.] {
                s.transform_mut(wall).local_position.x = x;
                r.render_scene(&mut db, &mut s, &vp, &mut rt);
                for (name, _) in r.collect_gpu_timings(true) {
                    gbuffer |= name == "GPU.GBuffer";
                    if name.starts_with("GPU.Meshlets.") {
                        tracks.insert(name);
                    }
                }
                snapshots.push(r.readback_rgba(&rt).unwrap());
            }
            eprintln!("{kind:?} {mode:?} -> {tracks:?}");
            if r.gpu_timing_available() && r.compute_shaders() {
                assert_eq!(gbuffer, kind == Deferred);
                match mode {
                    Standard | Auto => assert!(tracks.is_empty()),
                    Compute | VulkanDgc => assert!(tracks.contains("GPU.Meshlets.Compute")),
                    MeshShader => {
                        assert!(tracks.contains("GPU.Meshlets.MeshShader") || tracks.contains("GPU.Meshlets.Compute"))
                    }
                    _ => unreachable!(),
                }
            }
            for channel in [0, 1] {
                assert!(
                    snapshots[2]
                        .as_chunks::<4>()
                        .0
                        .iter()
                        .filter(|p| p[channel] > 80 && p[channel] > p[1 - channel].saturating_add(32))
                        .count()
                        > 200
                );
            }
            let reference = baseline.get_or_insert_with(|| snapshots.clone());
            for (frame, (image, expected)) in snapshots.iter().zip(reference.iter()).enumerate() {
                // Forward writes directly to sRGB. Deferred resolves through the HDR post pass,
                // which varies by up to two output levels between frames even with Auto.
                let tolerance = if kind == Deferred { 2 } else { 0 };
                let max_err = image.iter().zip(expected).map(|(a, b)| a.abs_diff(*b)).max().unwrap();
                assert!(max_err <= tolerance, "{kind:?} {mode:?} frame {frame}: max error {max_err}");
            }
        }
    }
    let messages = r.debug_messages();
    assert!(messages.is_empty(), "{messages:?}");
}

#[test]
fn work_graph_lod_materials_and_current_depth() {
    use zengine_scene::InstanceLod;
    if !crate::common::alone_with(
        "draw_list::work_graph_lod_materials_and_current_depth",
        &[("ZENGINE_MESHLETS", "graph".as_ref())],
    ) {
        return;
    }
    let Some(mut r) = renderer() else { return };
    let mut db = AssetDatabase::new();
    let mut scene = scene();
    let mut vp = view(None, -1);
    vp.history = 91;
    vp.occlusion_culling = true;
    vp.config.occlusion_min_triangles = 0;
    let mut rt = r.create_render_target(256, 256);
    // Two alternating LODs, 32 x 24 visible objects, the rest outside the frustum or past the last cutoff.
    let mut matrices = Vec::new();
    for y in 0..32 {
        for x in 0..32 {
            let d = if y >= 28 {
                36.0
            } else if (x + y) % 2 == 0 {
                5.0
            } else {
                15.0
            };
            let px = if (24..28).contains(&y) { 5.0 } else { (x as f32 - 15.5) / 30.0 };
            let pos = Vec3::new(px * d, (y as f32 - 11.5) * d / 30.0, d - 5.);
            matrices.push(Mat4::trs(pos, zengine_math::Quat::IDENTITY, Vec3::ONE * (d / 38.0)));
        }
    }
    scene.set_instances(vec![InstanceBatch {
        mesh: "builtin:Cube".into(),
        material: "builtin:Default".into(),
        matrices,
        lods: vec![
            InstanceLod {
                mesh: "builtin:Cube".into(),
                material: "builtin:Red".into(),
                max_distance: 10.,
                ..Default::default()
            },
            InstanceLod {
                mesh: "builtin:Cube".into(),
                material: "builtin:Green".into(),
                max_distance: 24.,
                ..Default::default()
            },
        ],
        cast_shadows: false,
        receive_shadows: false,
        ..Default::default()
    }]);
    // This small independent occluder follows the stock early path and covers half the field.
    let (wall, _) = cube(&mut scene, -1.0, "builtin:Blue");
    scene.transform_mut(wall).local_position.z = -2.;
    scene.transform_mut(wall).local_scale = Vec3::new(1.95, 4., 0.15);
    let mut render = |s: &mut Scene, vp: &ViewParams, frames: usize| {
        let mut paths = Vec::new();
        let mut samples = Vec::new();
        let mut z = Vec::new();
        for i in 0..frames {
            r.render_scene(&mut db, s, vp, &mut rt);
            for (name, ms) in r.collect_gpu_timings(true) {
                if i < 8 {
                    continue;
                }
                if name.starts_with("GPU.Meshlets.") && !paths.contains(&name) {
                    paths.push(name);
                }
                if name == "GPU.Main" {
                    samples.push(ms);
                }
                if name == "GPU.ZPrepass" {
                    z.push(ms);
                }
            }
        }
        if !samples.is_empty() && !z.is_empty() {
            samples.sort_by(f64::total_cmp);
            z.sort_by(f64::total_cmp);
            eprintln!("NOTE: {paths:?}, ZPrepass {} ms, GPU.Main {} ms", z[z.len() / 2], samples[samples.len() / 2]);
        }
        r.readback_rgba(&rt).unwrap()
    };
    let covered = render(&mut scene, &vp, 72);
    scene.transform_mut(wall).local_position.x = -20.;
    let clear = render(&mut scene, &vp, 1);
    let stable = render(&mut scene, &vp, 2);
    assert_eq!(clear.iter().zip(&stable).filter(|(a, b)| a != b).count(), 0, "stale Hi-Z after moving the wall");
    let coloured = |pixels: &[u8], ch: usize| {
        pixels.as_chunks::<4>().0.iter().filter(|p| p[ch] > 80 && p[ch] > p[(ch + 1) % 3].saturating_add(32)).count()
    };
    for channel in [0, 1] {
        assert!(
            coloured(&covered, channel) > 3000 && coloured(&clear, channel) > coloured(&covered, channel) * 3 / 2,
            "LOD bucket {channel}"
        );
    }
    assert!(coloured(&covered, 2) > 20000 && coloured(&clear, 2) < 100);
    let messages = r.debug_messages();
    assert!(messages.is_empty(), "{messages:?}");
}
