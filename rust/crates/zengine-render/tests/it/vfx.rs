//! Visual effect graphs (FR-GFX-07): generated kernels and drawing, bursts, rates, capacity, lifetime, forces,
//! property overrides, events, once-per-frame simulation and a million particles.

use std::path::Path;

use zengine_assets::AssetDatabase;
use zengine_core::{ObjectId, files};
use zengine_math::{Color, Mat4, Vec3};
use zengine_render::vfx::{
    VFX_BLOCKS, VfxAsset, VfxBlock, VfxBurst, VfxContext, VfxOperator, VfxProperty, VfxValue, VfxValueType,
};
use zengine_render::{Renderer, ViewParams};
use zengine_scene::Scene;
use zengine_scene::components::{VisualEffect, register_builtin_components};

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

/// A graph with `capacity` slots, no rate and the given blocks; particles start at the origin at rest.
fn graph(capacity: u32, initialize: &[&str], update: &[&str]) -> VfxAsset {
    VfxAsset {
        capacity,
        rate: VfxValue::Literal([0.0; 4]),
        initialize: initialize.iter().map(|b| VfxBlock::new(b)).collect(),
        update: update.iter().map(|b| VfxBlock::new(b)).collect(),
        output: Vec::new(),
        ..Default::default()
    }
}

fn set(b: &mut VfxBlock, name: &str, v: [f32; 4]) {
    b.settings.insert(name.to_owned(), VfxValue::Literal(v));
}

/// Writes `a` as Assets/<name>.vfx and returns its reference.
fn write(db: &mut AssetDatabase, root: &Path, name: &str, a: &VfxAsset) -> String {
    let rel = format!("Assets/{name}.vfx");
    files::write_text_file(root.join(&rel), &serde_json::to_string_pretty(&a.to_json()).unwrap()).unwrap();
    db.refresh();
    db.ref_from_path(&rel)
}

fn effect(s: &mut Scene, asset: &str) -> ObjectId {
    let go = s.create("Effect", None);
    let id = s.add_component(go, "VisualEffect").unwrap();
    s.get_as_mut::<VisualEffect>(id).unwrap().visual_effect_asset = asset.into();
    id
}

fn alive(particles: &[[f32; 16]]) -> Vec<&[f32; 16]> {
    particles.iter().filter(|p| p[15] > 0.5).collect()
}

fn view() -> ViewParams<'static> {
    let eye = Vec3::new(0.0, 0.0, -10.0);
    ViewParams {
        camera_pos: eye,
        view: Mat4::look_at_lh(eye, Vec3::ZERO, Vec3::UP),
        proj: Mat4::ortho_lh(10.0, 10.0, 0.1, 100.0),
        use_skybox: false,
        clear_color: Color::BLACK,
        draw_debug_lines: false,
        ..Default::default()
    }
}

#[test]
fn graph_json_and_every_block_compiles() {
    register_builtin_components();
    let Some(mut r) = renderer() else { return };
    let dir = tempfile::tempdir().unwrap();
    let mut db = AssetDatabase::new();
    db.set_project_root(dir.path());
    // Every block, one property bound to a setting.
    let mut a = VfxAsset::default();
    let of = |c: VfxContext| VFX_BLOCKS.iter().filter(move |b| b.context == c).map(|b| VfxBlock::new(b.name));
    a.initialize = of(VfxContext::Initialize).collect();
    a.update = of(VfxContext::Update).collect();
    a.output = of(VfxContext::Output).collect();
    a.properties.push(VfxProperty {
        name: "Tint".into(),
        value_type: VfxValueType::Color,
        value: [1.0, 0.5, 0.0, 1.0],
    });
    a.initialize
        .iter_mut()
        .find(|b| b.block_type == "Set Color")
        .unwrap()
        .settings
        .insert("color".into(), VfxValue::Property("Tint".into()));
    a.bursts.push(VfxBurst { time: 0.5, count: 10.0, event: String::new() });
    a.bursts.push(VfxBurst { time: 0.0, count: 5.0, event: "Boom".into() });
    let back = VfxAsset::from_json(&a.to_json()).unwrap();
    assert_eq!(back, a, "JSON round trip");
    let r_all = write(&mut db, dir.path(), "All", &a);
    let mut s = Scene::new();
    effect(&mut s, &r_all);
    r.update_effects(&mut db, &s, 0.0);
    r.update_effects(&mut db, &s, 0.1);
    assert_eq!(r.shader_error("Assets/All.vfx"), "");
    // A property that does not exist is reported.
    a.initialize[0].settings.insert("min".into(), VfxValue::Property("Nope".into()));
    let bad = write(&mut db, dir.path(), "Bad", &a);
    let mut s = Scene::new();
    effect(&mut s, &bad);
    r.update_effects(&mut db, &s, 0.0);
    assert!(r.shader_error("Assets/Bad.vfx").contains("no property 'Nope'"), "{}", r.shader_error("Assets/Bad.vfx"));
}

#[test]
fn bursts_rates_lifetime_forces_events_and_drawing() {
    register_builtin_components();
    let Some(mut r) = renderer() else { return };
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let mut db = AssetDatabase::new();
    db.set_project_root(root);

    // ---- a burst of 500 at play; dead after their lifetime
    let mut a = graph(1000, &["Set Lifetime"], &[]);
    set(&mut a.initialize[0], "min", [0.5; 4]);
    set(&mut a.initialize[0], "max", [0.5; 4]);
    a.bursts.push(VfxBurst { time: 0.0, count: 500.0, event: String::new() });
    let burst = write(&mut db, root, "Burst", &a);
    let mut s = Scene::new();
    let id = effect(&mut s, &burst);
    r.update_effects(&mut db, &s, 0.0);
    assert_eq!(r.effect_alive_count(id), Some(500));
    // Two views at the same time do not advance it; nor does a second update at the same time.
    r.update_effects(&mut db, &s, 0.0);
    let mut rt = r.create_render_target(64, 64);
    r.render_scene(&mut db, &mut s, &view(), &mut rt);
    r.render_scene(&mut db, &mut s, &view(), &mut rt);
    let ages: Vec<f32> = alive(&r.effect_particles(id).unwrap()).iter().map(|p| p[3]).collect();
    assert!(ages.iter().all(|&a| a == 0.0), "no time passed");
    for t in [0.2, 0.4, 0.6] {
        r.update_effects(&mut db, &s, t);
    }
    assert_eq!(r.effect_alive_count(id), Some(0), "lifetime 0.5 passed");

    // ---- a rate: about rate x time, capped by the capacity
    let mut a = graph(1000, &["Set Lifetime"], &[]);
    set(&mut a.initialize[0], "min", [100.0; 4]);
    set(&mut a.initialize[0], "max", [100.0; 4]);
    a.rate = VfxValue::Literal([200.0, 0.0, 0.0, 0.0]);
    let rate = write(&mut db, root, "Rate", &a);
    let mut s = Scene::new();
    let id = effect(&mut s, &rate);
    for k in 0..=10 {
        r.update_effects(&mut db, &s, k as f32 * 0.1);
    }
    let n = r.effect_alive_count(id).unwrap();
    assert!((198..=200).contains(&n), "200 per second for 1 s: {n}");
    a.capacity = 50;
    let capped = write(&mut db, root, "Capped", &a);
    let mut s = Scene::new();
    let id = effect(&mut s, &capped);
    for k in 0..=10 {
        r.update_effects(&mut db, &s, k as f32 * 0.1);
    }
    assert_eq!(r.effect_alive_count(id), Some(50), "capacity");

    // ---- gravity: y = -g dt^2 n (n + 1) / 2 after n steps (velocity first, then position)
    let mut a = graph(100, &["Set Lifetime"], &["Gravity"]);
    set(&mut a.initialize[0], "min", [100.0; 4]);
    set(&mut a.initialize[0], "max", [100.0; 4]);
    set(&mut a.update[0], "force", [0.0, -10.0, 0.0, 0.0]);
    a.bursts.push(VfxBurst { time: 0.0, count: 100.0, event: String::new() });
    let fall = write(&mut db, root, "Fall", &a);
    let mut s = Scene::new();
    let id = effect(&mut s, &fall);
    for k in 0..=10 {
        r.update_effects(&mut db, &s, k as f32 * 0.1);
    }
    let p = r.effect_particles(id).unwrap();
    let ys: Vec<f32> = alive(&p).iter().map(|p| p[1]).collect();
    let mean = ys.iter().sum::<f32>() / ys.len() as f32;
    assert!(ys.len() == 100 && (mean + 5.5).abs() < 0.05, "{} particles, mean y {mean}", ys.len());

    // ---- events: the stop event stops spawning, a custom event fires its burst
    let mut a = graph(1000, &["Set Lifetime"], &[]);
    set(&mut a.initialize[0], "min", [100.0; 4]);
    set(&mut a.initialize[0], "max", [100.0; 4]);
    a.rate = VfxValue::Literal([100.0, 0.0, 0.0, 0.0]);
    a.bursts.push(VfxBurst { time: 0.0, count: 7.0, event: "Boom".into() });
    let events = write(&mut db, root, "Events", &a);
    let mut s = Scene::new();
    let id = effect(&mut s, &events);
    r.update_effects(&mut db, &s, 0.0);
    r.update_effects(&mut db, &s, 0.1);
    assert_eq!(r.effect_alive_count(id), Some(10));
    s.get_as_mut::<VisualEffect>(id).unwrap().send_event("OnStop");
    r.update_effects(&mut db, &s, 0.2);
    r.update_effects(&mut db, &s, 0.3);
    assert_eq!(r.effect_alive_count(id), Some(10), "stopped");
    s.get_as_mut::<VisualEffect>(id).unwrap().send_event("Boom");
    r.update_effects(&mut db, &s, 0.4);
    assert_eq!(r.effect_alive_count(id), Some(17), "the burst of the Boom event");
    s.get_as_mut::<VisualEffect>(id).unwrap().reinits += 1;
    r.update_effects(&mut db, &s, 0.5);
    // Reinit empties the buffer and plays again: only this frame's particles (100 per second for 0.1 s).
    let n = r.effect_alive_count(id).unwrap();
    assert!((9..=10).contains(&n), "after Reinit: {n}");

    // ---- drawing: additive particles at the origin, their colour from a property overridden per component
    let mut a = graph(10, &["Set Lifetime", "Set Size", "Set Color"], &[]);
    set(&mut a.initialize[0], "min", [100.0; 4]);
    set(&mut a.initialize[0], "max", [100.0; 4]);
    set(&mut a.initialize[1], "min", [2.0; 4]);
    set(&mut a.initialize[1], "max", [2.0; 4]);
    a.properties.push(VfxProperty {
        name: "Tint".into(),
        value_type: VfxValueType::Color,
        value: [0.0, 1.0, 0.0, 1.0],
    });
    a.initialize[2].settings.insert("color".into(), VfxValue::Property("Tint".into()));
    a.bursts.push(VfxBurst { time: 0.0, count: 1.0, event: String::new() });
    let lit = write(&mut db, root, "Glow", &a);
    let mut s = Scene::new();
    let id = effect(&mut s, &lit);
    r.update_effects(&mut db, &s, 0.0);
    r.render_scene(&mut db, &mut s, &view(), &mut rt);
    let px = r.readback_rgba(&rt).unwrap();
    let center = |px: &[u8]| {
        let i = (32 * 64 + 32) * 4;
        [px[i] as i32, px[i + 1] as i32, px[i + 2] as i32]
    };
    let (c, corner) = (center(&px), [px[0] as i32, px[1] as i32, px[2] as i32]);
    println!("vfx: center {c:?}, corner {corner:?}");
    assert!(c[1] > 150 && c[0] < 30 && corner == [0, 0, 0], "{c:?} {corner:?}");
    s.get_as_mut::<VisualEffect>(id).unwrap().property_overrides = serde_json::json!({"Tint": [1.0, 0.0, 0.0, 1.0]});
    s.get_as_mut::<VisualEffect>(id).unwrap().reinits += 1;
    r.update_effects(&mut db, &s, 0.1);
    r.render_scene(&mut db, &mut s, &view(), &mut rt);
    let c = center(&r.readback_rgba(&rt).unwrap());
    assert!(c[0] > 150 && c[1] < 30, "overridden tint: {c:?}");
}

#[test]
fn a_million_particles() {
    register_builtin_components();
    let Some(mut r) = renderer() else { return };
    let dir = tempfile::tempdir().unwrap();
    let mut db = AssetDatabase::new();
    db.set_project_root(dir.path());
    let mut a = graph(1_000_000, &["Set Lifetime", "Set Position (Box)", "Set Velocity Random"], &["Turbulence"]);
    set(&mut a.initialize[0], "min", [100.0; 4]);
    set(&mut a.initialize[0], "max", [100.0; 4]);
    set(&mut a.initialize[1], "size", [8.0, 8.0, 1.0, 0.0]);
    a.bursts.push(VfxBurst { time: 0.0, count: 1_000_000.0, event: String::new() });
    let million = write(&mut db, dir.path(), "Million", &a);
    let mut s = Scene::new();
    let id = effect(&mut s, &million);
    let start = std::time::Instant::now();
    for k in 0..10 {
        r.update_effects(&mut db, &s, k as f32 / 60.0);
    }
    let mut rt = r.create_render_target(64, 64);
    r.render_scene(&mut db, &mut s, &view(), &mut rt);
    let px = r.readback_rgba(&rt).unwrap();
    println!("a million particles: 10 updates and a frame in {:?}", start.elapsed());
    assert_eq!(r.effect_alive_count(id), Some(1_000_000));
    assert!(px[(32 * 64 + 32) * 4] > 100, "drawn");
}

fn op(a: &mut VfxAsset, name: &str, inputs: &[(&str, VfxValue)]) -> VfxValue {
    let mut o = VfxOperator::new(name);
    for (k, v) in inputs {
        o.inputs.insert((*k).to_owned(), v.clone());
    }
    a.operators.push(o);
    VfxValue::Operator(a.operators.len() - 1)
}

/// Operators: computations between properties, literals, the particle's index and other operators; the spawn rate
/// through an operator on the CPU; a cycle is an error.
#[test]
fn operators_compute_settings() {
    register_builtin_components();
    let Some(mut r) = renderer() else { return };
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let mut db = AssetDatabase::new();
    db.set_project_root(root);

    let mut a = graph(100, &["Set Lifetime", "Set Velocity Random", "Set Position (Box)"], &[]);
    set(&mut a.initialize[0], "min", [10.0; 4]);
    set(&mut a.initialize[0], "max", [10.0; 4]);
    a.properties.push(VfxProperty {
        name: "Speed".into(),
        value_type: VfxValueType::Vector3,
        value: [1.0, 2.0, 3.0, 0.0],
    });
    // velocity = Speed * 2; position.x = the particle's slot.
    let speed =
        op(&mut a, "Multiply", &[("a", VfxValue::Property("Speed".into())), ("b", VfxValue::Literal([2.0; 4]))]);
    a.initialize[1].settings.insert("min".into(), speed.clone());
    a.initialize[1].settings.insert("max".into(), speed);
    let index = op(&mut a, "Particle Index", &[]);
    let x =
        op(&mut a, "Combine", &[("x", index), ("y", VfxValue::Literal([0.0; 4])), ("z", VfxValue::Literal([0.0; 4]))]);
    a.initialize[2].settings.insert("center".into(), x);
    set(&mut a.initialize[2], "size", [0.0; 4]);
    a.bursts.push(VfxBurst { time: 0.0, count: 10.0, event: String::new() });
    assert_eq!(VfxAsset::from_json(&a.to_json()).as_ref(), Some(&a), "JSON round trip with operators");
    let asset = write(&mut db, root, "Ops", &a);
    let mut s = Scene::new();
    let id = effect(&mut s, &asset);
    r.update_effects(&mut db, &s, 0.0);
    assert_eq!(r.shader_error("Assets/Ops.vfx"), "");
    let ps = r.effect_particles(id).unwrap();
    assert_eq!(alive(&ps).len(), 10);
    for (slot, p) in ps.iter().enumerate().filter(|(_, p)| p[15] > 0.5) {
        assert_eq!(&p[4..7], &[2.0, 4.0, 6.0], "velocity = Speed * 2");
        assert_eq!(p[0], slot as f32, "position.x = the slot");
    }

    // The rate through operators (Add 30 + 20) on the CPU: 50 per second.
    let mut b = graph(1000, &["Set Lifetime"], &[]);
    set(&mut b.initialize[0], "min", [10.0; 4]);
    set(&mut b.initialize[0], "max", [10.0; 4]);
    b.rate = op(&mut b, "Add", &[("a", VfxValue::Literal([30.0; 4])), ("b", VfxValue::Literal([20.0; 4]))]);
    let rated = write(&mut db, root, "Rated", &b);
    let mut s = Scene::new();
    let id = effect(&mut s, &rated);
    s.get_as_mut::<VisualEffect>(id).unwrap().initial_event_name = "OnPlay".into();
    let mut t = 0.0;
    while t < 1.0 {
        r.update_effects(&mut db, &s, t);
        t += 0.05;
    }
    let n = r.effect_alive_count(id).unwrap();
    assert!((45..=50).contains(&n), "{n} particles in a second at 50 per second");

    // A cycle is reported.
    let mut c = graph(10, &["Set Size"], &[]);
    let cyc = op(&mut c, "Add", &[]);
    c.operators[0].inputs.insert("a".into(), cyc.clone());
    c.initialize[0].settings.insert("min".into(), cyc);
    let bad = write(&mut db, root, "Cycle", &c);
    let mut s = Scene::new();
    effect(&mut s, &bad);
    r.update_effects(&mut db, &s, 0.0);
    assert!(r.shader_error("Assets/Cycle.vfx").contains("cycle"), "{}", r.shader_error("Assets/Cycle.vfx"));
}

/// Mesh output (a cube per particle), sorting back to front, and collisions with what a view saw.
#[test]
fn mesh_output_sorting_and_depth_collision() {
    register_builtin_components();
    let Some(mut r) = renderer() else { return };
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let mut db = AssetDatabase::new();
    db.set_project_root(root);
    let mut rt = r.create_render_target(64, 64);
    let px = |r: &mut Renderer, rt: &zengine_render::RenderTarget, x: f32, y: f32| {
        let img = r.readback_rgba(rt).unwrap();
        let (sx, sy) = (((x + 5.0) / 10.0 * 64.0) as usize, ((5.0 - y) / 10.0 * 64.0) as usize);
        let i = (sy.min(63) * 64 + sx.min(63)) * 4;
        [img[i] as i32, img[i + 1] as i32, img[i + 2] as i32]
    };

    // ---- one opaque red cube of 2 units
    let mut a = graph(4, &["Set Lifetime", "Set Size", "Set Color"], &[]);
    set(&mut a.initialize[0], "min", [10.0; 4]);
    set(&mut a.initialize[0], "max", [10.0; 4]);
    set(&mut a.initialize[1], "min", [2.0; 4]);
    set(&mut a.initialize[1], "max", [2.0; 4]);
    set(&mut a.initialize[2], "color", [1.0, 0.0, 0.0, 1.0]);
    a.bursts.push(VfxBurst { time: 0.0, count: 1.0, event: String::new() });
    a.mesh = "builtin:Cube".into();
    a.blend = 2;
    let cube = write(&mut db, root, "Cube", &a);
    let mut s = Scene::new();
    effect(&mut s, &cube);
    r.update_effects(&mut db, &s, 0.0);
    r.render_scene(&mut db, &mut s, &view(), &mut rt);
    assert_eq!(r.shader_error("Assets/Cube.vfx"), "");
    let (center, corner, out) = (px(&mut r, &rt, 0.0, 0.0), px(&mut r, &rt, 0.85, 0.85), px(&mut r, &rt, 1.5, 0.0));
    println!("mesh: center {center:?} corner {corner:?} outside {out:?}");
    assert!(center[0] > 100 && center[1] < 20 && corner[0] > 100, "a square cube, not a round quad: {corner:?}");
    assert!(out[0] < 10);

    // ---- two half-transparent quads, red near (slot 0) and green far (slot 1): unsorted, green is drawn last
    let mut b = graph(2, &["Set Lifetime", "Set Size", "Set Position (Box)", "Set Color"], &[]);
    set(&mut b.initialize[0], "min", [10.0; 4]);
    set(&mut b.initialize[0], "max", [10.0; 4]);
    set(&mut b.initialize[1], "min", [4.0; 4]);
    set(&mut b.initialize[1], "max", [4.0; 4]);
    set(&mut b.initialize[2], "size", [0.0; 4]);
    let index = op(&mut b, "Particle Index", &[]);
    let z = op(&mut b, "Multiply", &[("a", index.clone()), ("b", VfxValue::Literal([2.0; 4]))]);
    let center =
        op(&mut b, "Combine", &[("x", VfxValue::Literal([0.0; 4])), ("y", VfxValue::Literal([0.0; 4])), ("z", z)]);
    b.initialize[2].settings.insert("center".into(), center);
    let color = op(
        &mut b,
        "Lerp",
        &[("a", VfxValue::Literal([1.0, 0.0, 0.0, 0.6])), ("b", VfxValue::Literal([0.0, 1.0, 0.0, 0.6])), ("t", index)],
    );
    b.initialize[3].settings.insert("color".into(), color);
    b.bursts.push(VfxBurst { time: 0.0, count: 2.0, event: String::new() });
    b.blend = 0;
    for sort in [false, true] {
        b.sort = sort;
        let quads = write(&mut db, root, if sort { "Sorted" } else { "Unsorted" }, &b);
        let mut s = Scene::new();
        effect(&mut s, &quads);
        r.update_effects(&mut db, &s, 0.0);
        r.render_scene(&mut db, &mut s, &view(), &mut rt);
        let c = px(&mut r, &rt, 0.0, 0.0);
        println!("sort {sort}: {c:?}");
        if sort {
            assert!(c[0] > c[1] + 30, "the near red quad over the far green one: {c:?}");
        } else {
            assert!(c[1] > c[0] + 30, "slot order: the far green quad last: {c:?}");
        }
    }

    // ---- particles falling onto a floor seen from above
    let mut d =
        graph(64, &["Set Lifetime", "Set Position (Box)", "Set Size"], &["Gravity", "Collide with Depth Buffer"]);
    set(&mut d.initialize[0], "min", [10.0; 4]);
    set(&mut d.initialize[0], "max", [10.0; 4]);
    set(&mut d.initialize[1], "center", [0.0, 2.0, 0.0, 0.0]);
    set(&mut d.initialize[1], "size", [3.0, 0.0, 3.0, 0.0]);
    set(&mut d.update[1], "bounce", [0.0; 4]);
    d.bursts.push(VfxBurst { time: 0.0, count: 64.0, event: String::new() });
    let mut plain = d.clone();
    plain.update.truncate(1);
    let top = ViewParams {
        camera_pos: Vec3::new(0.0, 10.0, 0.0),
        view: Mat4::look_at_lh(Vec3::new(0.0, 10.0, 0.0), Vec3::ZERO, Vec3::new(0.0, 0.0, 1.0)),
        proj: Mat4::ortho_lh(10.0, 10.0, 0.1, 100.0),
        ..view()
    };
    for (name, g, collide) in [("Falling", &plain, false), ("Colliding", &d, true)] {
        let fx = write(&mut db, root, name, g);
        let mut s = Scene::new();
        let floor = s.create("Floor", None);
        let mr = s.add_component(floor, "MeshRenderer").unwrap();
        s.get_as_mut::<zengine_scene::components::MeshRenderer>(mr).unwrap().mesh = "builtin:Cube".into();
        {
            let mut t = s.transform_mut(floor);
            t.local_position = Vec3::new(0.0, -1.0, 0.0);
            t.local_scale = Vec3::new(20.0, 1.0, 20.0);
        }
        let id = effect(&mut s, &fx);
        let mut t = 0.0;
        for _ in 0..60 {
            r.update_effects(&mut db, &s, t);
            r.render_scene(&mut db, &mut s, &top, &mut rt);
            t += 1.0 / 30.0;
        }
        assert_eq!(r.shader_error(&format!("Assets/{name}.vfx")), "");
        let ys: Vec<f32> = alive(&r.effect_particles(id).unwrap()).iter().map(|p| p[1]).collect();
        let lowest = ys.iter().copied().fold(f32::MAX, f32::min);
        println!("{name}: {} alive, lowest y {lowest}", ys.len());
        if collide {
            assert!(lowest > -0.6, "resting on the floor's top (-0.5): {lowest}");
        } else {
            assert!(lowest < -2.0, "falling through: {lowest}");
        }
    }
}
