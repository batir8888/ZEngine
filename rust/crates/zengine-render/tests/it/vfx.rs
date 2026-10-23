//! Visual effect graphs (FR-GFX-07): generated kernels and drawing, bursts, rates, capacity, lifetime, forces,
//! property overrides, events, once-per-frame simulation and a million particles.

use std::path::Path;

use zengine_assets::AssetDatabase;
use zengine_core::{ObjectId, files};
use zengine_math::{Color, Mat4, Vec3};
use zengine_render::vfx::{VFX_BLOCKS, VfxAsset, VfxBlock, VfxBurst, VfxContext, VfxProperty, VfxValue, VfxValueType};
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
