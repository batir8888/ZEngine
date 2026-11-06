//! Probe baking: open probes get the realtime ambient light, roofs occlude it, emissive surfaces and lights bounce,
//! Baked lights add direct light; jobs publish passes, cancel and resume; lighting data round-trips through JSON.

use std::sync::Arc;

use zengine_assets::{AssetDatabase, Material};
use zengine_gi::{
    BakeJob, BakeScene, BakeSettings, LightingData, ProbeSum, RayTracer, Texel, TexelSum, TracePass, TracerFactory,
    VolumeSpec,
};
use zengine_math::{Aabb, Color, Quat, Vec3};
use zengine_scene::components::{Light, MeshRenderer, register_builtin_components};
use zengine_scene::{Scene, static_flags};

fn scene() -> Scene {
    register_builtin_components();
    let mut s = Scene::new();
    s.settings.ambient = Color::rgba(0.5, 0.5, 0.5, 1.0);
    s.settings.ambient_intensity = 1.0;
    s.settings.light_falloff = 0; // what these tests expect of a lamp is in the old curve
    s
}

/// A static (Contribute GI) object.
fn object(s: &mut Scene, mesh: &str, material: &str, pos: Vec3, scale: Vec3) -> u32 {
    let go = s.create("Object", None);
    s.get_mut(go).unwrap().static_flags = static_flags::CONTRIBUTE_GI;
    {
        let mut t = s.transform_mut(go);
        t.local_position = pos;
        t.local_scale = scale;
    }
    let id = s.add_component(go, "MeshRenderer").unwrap();
    let mr = s.get_as_mut::<MeshRenderer>(id).unwrap();
    mr.mesh = mesh.into();
    mr.material = material.into();
    go
}

/// The ambient light of the single probe grid at `p` for normal `n` after a full bake.
fn bake_at(db: &mut AssetDatabase, s: &Scene, p: Vec3, n: Vec3) -> [f32; 3] {
    let bounds = Aabb { min: p - Vec3::new(0.5, 0.5, 0.5), max: p + Vec3::new(0.5, 0.5, 0.5) };
    let mut job = BakeJob::start(
        BakeScene::from_scene(db, s),
        &[VolumeSpec { object: 0, bounds, spacing: 1.0 }],
        &[],
        BakeSettings { probe_samples: 1024, bounces: 2, passes: 2, ..Default::default() },
    );
    job.wait();
    let data = job.take_result().expect("result");
    data.probe_grids[0].sample(p, n)
}

const AMBIENT: f32 = 0.217_637_64; // 0.5^2.2

#[test]
fn an_open_probe_gets_the_realtime_ambient_light() {
    let mut db = AssetDatabase::new();
    let s = scene();
    let up = bake_at(&mut db, &s, Vec3::ZERO, Vec3::UP);
    let down = bake_at(&mut db, &s, Vec3::ZERO, Vec3::new(0.0, -1.0, 0.0));
    // The shaders' ambient term: ambient * (0.8 + 0.2 n.y).
    assert!((up[0] - AMBIENT).abs() < 0.01 * AMBIENT * 10.0, "{up:?}");
    assert!((down[0] - AMBIENT * 0.6).abs() < 0.03, "{down:?}");
}

#[test]
fn geometry_occludes_bounces_and_emits() {
    let mut db = AssetDatabase::new();
    let grey = Material { color: Color::rgba(0.8, 0.8, 0.8, 1.0), ..Default::default() };
    let glow = Material { shader: "Unlit".into(), color: Color::rgba(1.0, 0.0, 0.0, 1.0), ..Default::default() };
    db.register_transient_material("test:grey", Some(Arc::new(grey)));
    db.register_transient_material("test:glow", Some(Arc::new(glow)));

    // A roof: the sky above is gone, the probe under it gets far less light from above.
    let mut s = scene();
    let roof = object(&mut s, "builtin:Plane", "test:grey", Vec3::new(0.0, 1.0, 0.0), Vec3::new(4.0, 1.0, 4.0));
    s.transform_mut(roof).local_rotation = Quat::euler(Vec3::new(180.0, 0.0, 0.0)); // facing down
    let covered = bake_at(&mut db, &s, Vec3::ZERO, Vec3::UP);
    assert!(covered[0] < AMBIENT * 0.6, "under a roof: {covered:?}");

    // A red glowing wall next to the probe colours what faces it.
    let mut s = scene();
    s.settings.ambient = Color::BLACK;
    let wall = object(&mut s, "builtin:Quad", "test:glow", Vec3::new(1.0, 0.0, 0.0), Vec3::new(3.0, 3.0, 1.0));
    s.transform_mut(wall).local_rotation = Quat::euler(Vec3::new(0.0, 90.0, 0.0)); // the quad's -Z face to -X
    let toward = bake_at(&mut db, &s, Vec3::ZERO, Vec3::RIGHT);
    let away = bake_at(&mut db, &s, Vec3::ZERO, Vec3::new(-1.0, 0.0, 0.0));
    assert!(toward[0] > 0.2 && toward[1] < 0.01, "facing the red wall: {toward:?}");
    assert!(away[0] < toward[0] * 0.2, "facing away: {away:?}");
}

#[test]
fn lights_bounce_and_baked_lights_add_direct_light() {
    let mut db = AssetDatabase::new();
    let white = Material { color: Color::WHITE, ..Default::default() };
    db.register_transient_material("test:white", Some(Arc::new(white)));
    let mut s = scene();
    s.settings.ambient = Color::BLACK;
    // A white floor lit from above: its bounced light reaches a probe above it from below.
    object(&mut s, "builtin:Plane", "test:white", Vec3::new(0.0, -1.0, 0.0), Vec3::new(4.0, 1.0, 4.0));
    let sun = s.create("Sun", None);
    s.transform_mut(sun).local_rotation = Quat::euler(Vec3::new(90.0, 0.0, 0.0)); // pointing down
    let lid = s.add_component(sun, "Light").unwrap();
    s.get_as_mut::<Light>(lid).unwrap().lightmapping = 1; // Mixed: bounces baked
    let mixed = bake_at(&mut db, &s, Vec3::ZERO, Vec3::new(0.0, -1.0, 0.0));
    let mixed_up = bake_at(&mut db, &s, Vec3::ZERO, Vec3::UP);
    assert!(mixed[0] > 0.3, "bounced sunlight from the floor: {mixed:?}");
    assert!(mixed_up[0] < 0.05, "Mixed lights add no direct light: {mixed_up:?}");

    s.get_as_mut::<Light>(lid).unwrap().lightmapping = 2; // Baked: direct light too
    let baked_up = bake_at(&mut db, &s, Vec3::ZERO, Vec3::UP);
    assert!(baked_up[0] > 0.8, "a Baked light lights the probe directly: {baked_up:?}");

    s.get_as_mut::<Light>(lid).unwrap().lightmapping = 0; // Realtime: not baked at all
    let realtime = bake_at(&mut db, &s, Vec3::ZERO, Vec3::new(0.0, -1.0, 0.0));
    assert!(realtime[0] < 0.01, "{realtime:?}");
}

#[test]
fn jobs_publish_passes_cancel_and_resume() {
    let mut db = AssetDatabase::new();
    let s = scene();
    let bounds = Aabb { min: Vec3::new(-4.0, 0.0, -4.0), max: Vec3::new(4.0, 2.0, 4.0) };
    let mut job = BakeJob::start(
        BakeScene::from_scene(&mut db, &s),
        &[VolumeSpec { object: 7, bounds, spacing: 1.0 }],
        &[],
        BakeSettings { probe_samples: 64, bounces: 1, passes: 4, ..Default::default() },
    );
    job.cancel();
    job.wait();
    assert!(!job.is_running());
    let (done, all) = job.passes();
    assert_eq!(all, 4);
    if done < 4 {
        job.resume();
        job.wait();
    }
    assert!(job.is_done() && job.passes().0 == 4);
    let data = job.take_result().expect("final result");
    assert!(job.take_result().is_none(), "a result is handed out once");
    let g = &data.probe_grids[0];
    assert_eq!(g.counts, [9, 3, 9]);
    assert_eq!(g.probes.len(), 9 * 3 * 9);
    assert!((job.progress() - 1.0).abs() < 1e-6);

    // Through JSON and back.
    let back = LightingData::from_json(&data.to_json()).expect("parsed");
    assert_eq!(back, *data);
    assert_eq!(g.object, 7);
    // Files baked before grids named their volume.
    let mut old = data.to_json();
    old["probeGrids"][0].as_object_mut().unwrap().remove("object");
    assert_eq!(LightingData::from_json(&old).expect("parsed").probe_grids[0].object, 0);
    assert!(LightingData::from_json(&serde_json::json!({"format": "other"})).is_none());
}

#[test]
fn area_lights_light_one_side_and_soften_baked_shadows() {
    let mut db = AssetDatabase::new();
    let mut s = scene();
    s.settings.ambient = Color::BLACK;
    // A rectangle light 2 units up, facing down (forward = -Y); always baked whatever its mode says.
    let lamp = s.create("Panel", None);
    {
        let mut t = s.transform_mut(lamp);
        t.local_position = Vec3::new(0.0, 2.0, 0.0);
        t.local_rotation = Quat::euler(Vec3::new(90.0, 0.0, 0.0));
    }
    let lid = s.add_component(lamp, "Light").unwrap();
    {
        let l = s.get_as_mut::<Light>(lid).unwrap();
        l.light_type = 3;
        l.area_size = zengine_math::Vec2::new(2.0, 2.0);
        l.range = 10.0;
        l.lightmapping = 0;
    }
    let below = bake_at(&mut db, &s, Vec3::ZERO, Vec3::UP);
    let above = bake_at(&mut db, &s, Vec3::new(0.0, 4.0, 0.0), Vec3::new(0.0, -1.0, 0.0));
    assert!(below[0] > 0.2, "under the panel: {below:?}");
    assert!(above[0] < 0.01, "behind it: {above:?}");

    // A point light with a radius: a small blocker's baked shadow on the floor is partly lit at its rim.
    let scene_with = |radius: f32| {
        let mut s = scene();
        s.settings.ambient = Color::BLACK;
        let lamp = s.create("Lamp", None);
        s.transform_mut(lamp).local_position = Vec3::new(0.0, 4.0, 0.0);
        let lid = s.add_component(lamp, "Light").unwrap();
        let l = s.get_as_mut::<Light>(lid).unwrap();
        (l.light_type, l.range, l.lightmapping, l.shadow_radius) = (1, 10.0, 2, radius);
        object(&mut s, "builtin:Cube", "builtin:Default", Vec3::new(0.0, 2.0, 0.0), Vec3::new(0.5, 0.5, 0.5));
        s
    };
    // Straight below the blocker: fully shadowed by a point light, partly lit by a big round light.
    let hard = bake_at(&mut db, &scene_with(0.0), Vec3::ZERO, Vec3::UP);
    let soft = bake_at(&mut db, &scene_with(2.0), Vec3::ZERO, Vec3::UP);
    assert!(hard[0] < 0.05, "umbra of a point light: {hard:?}");
    assert!(soft[0] > hard[0] + 0.05, "a large light reaches around the blocker: {soft:?}");
}

#[test]
fn a_tiny_bright_lamp_at_a_sign_leaves_no_specks_in_the_probes() {
    let mut db = AssetDatabase::new();
    let white = Material { color: Color::WHITE, ..Default::default() };
    let green = Material { color: Color::rgba(0.0, 1.0, 0.0, 1.0), ..Default::default() };
    db.register_transient_material("test:white", Some(Arc::new(white)));
    db.register_transient_material("test:green", Some(Arc::new(green)));
    let mut s = scene();
    s.settings.ambient = Color::BLACK;
    s.settings.light_falloff = 1;
    // A white floor lit by the sun: the light of the room, the same in all channels.
    object(&mut s, "builtin:Plane", "test:white", Vec3::ZERO, Vec3::new(0.6, 1.0, 0.6));
    let sun = s.create("Sun", None);
    s.transform_mut(sun).local_rotation = Quat::euler(Vec3::new(90.0, 0.0, 0.0));
    let lid = s.add_component(sun, "Light").unwrap();
    s.get_as_mut::<Light>(lid).unwrap().lightmapping = 1;
    // An exit sign (30 x 15 cm, its front to -X) with a strong lamp 16.5 cm in front that lights only the sign.
    let sign = object(&mut s, "builtin:Quad", "test:green", Vec3::new(0.0, 1.5, 0.0), Vec3::new(0.3, 0.15, 1.0));
    s.transform_mut(sign).local_rotation = Quat::euler(Vec3::new(0.0, 90.0, 0.0));
    let lamp = s.create("Lamp", None);
    s.transform_mut(lamp).local_position = Vec3::new(-0.165, 1.5, 0.0);
    let lid = s.add_component(lamp, "Light").unwrap();
    {
        let l = s.get_as_mut::<Light>(lid).unwrap();
        (l.light_type, l.intensity, l.range, l.lightmapping, l.shadows) = (1, 29.3, 0.252, 1, false);
        l.color = Color::rgba(0.45, 1.0, 0.38, 1.0);
    }
    let bake = |db: &mut AssetDatabase, spacing: f32, max_bounced: f32| {
        let bounds = Aabb { min: Vec3::new(-3.0, 0.25, -3.0), max: Vec3::new(3.0, 2.75, 3.0) };
        let settings = BakeSettings { probe_samples: 512, bounces: 2, passes: 1, max_bounced, ..Default::default() };
        let mut job =
            BakeJob::start(BakeScene::from_scene(db, &s), &[VolumeSpec { object: 0, bounds, spacing }], &[], settings);
        job.wait();
        let data = job.take_result().expect("result");
        let probes = &data.probe_grids[0].probes;
        // The most green above red of a probe, and the red (the sunlight off the floor) of all.
        let green = probes.iter().map(|p| p[4] - p[0]).fold(0.0f32, f32::max);
        let red = probes.iter().map(|p| p[0]).sum::<f32>() / probes.len() as f32;
        (green, red)
    };
    // The lamp reaches less than the probe spacing: the grid keeps none of its light, the sunlight stays.
    let (green, _) = bake(&mut db, 0.5, f32::INFINITY);
    // Probes as close as the lamp reaches: the light the sign reflects comes in specks.
    let (green_all, red_all) = bake(&mut db, 0.25, f32::INFINITY);
    // Unless the light a ray brings back is limited.
    let (green_limited, red_limited) = bake(&mut db, 0.25, 10.0);
    println!("most green over red: {green}, at a finer spacing {green_all}, limited {green_limited}");
    assert!(green < 0.02, "no green specks: {green}");
    assert!(green_all > 1.0, "the sign bounces specks of the lamp's light at a finer spacing: {green_all}");
    assert!(green_limited < 0.1 * green_all, "a limit keeps the specks out: {green_limited}");
    let red = (red_all, red_limited);
    assert!((red.0 - red.1).abs() < 0.01 * red.0, "the limit leaves the sunlight off the floor: {red:?}");
}

/// Adds a constant to its probes for a pass, then fails as it is told to.
struct FailingTracer {
    passes_left: u32,
    panics: bool,
}

impl RayTracer for FailingTracer {
    fn trace_probes(&mut self, at: &[Vec3], pass: &TracePass<'_>, sums: &mut [ProbeSum]) -> Result<bool, String> {
        if self.passes_left == 0 {
            assert!(!self.panics, "the device was lost");
            return Err("the device was lost".into());
        }
        self.passes_left -= 1;
        assert_eq!(at.len(), sums.len());
        (pass.advance)(at.len());
        for s in sums.iter_mut() {
            s.sum[0] += 1000.0 * pass.rays as f64;
            s.rays += pass.rays;
        }
        Ok(true)
    }

    fn trace_texels(&mut self, _: &[Texel], _: &TracePass<'_>, _: &mut [TexelSum]) -> Result<bool, String> {
        Err("no texels in this test".into())
    }
}

#[test]
fn a_tracer_failing_halfway_leaves_the_rest_of_the_bake_to_the_cpu() {
    for panics in [false, true] {
        let mut db = AssetDatabase::new();
        let s = scene();
        let bounds = Aabb { min: Vec3::new(-0.5, -0.5, -0.5), max: Vec3::new(0.5, 0.5, 0.5) };
        let tracer: TracerFactory = Box::new(move |_| Ok(Box::new(FailingTracer { passes_left: 1, panics })));
        let mut job = BakeJob::start_on(
            BakeScene::from_scene(&mut db, &s),
            &[VolumeSpec { object: 0, bounds, spacing: 1.0 }],
            &[],
            BakeSettings { probe_samples: 64, bounces: 1, passes: 2, ..Default::default() },
            Some(tracer),
        );
        job.wait();
        assert!(!job.is_running(), "the job's thread ended properly");
        assert!(job.is_done(), "{:?}", job.passes());
        let red = job.take_result().unwrap().probe_grids[0].probes[0][0];
        // Half of the rays from the tracer (1000 each), the other half from the CPU (the ambient light).
        assert!((red - 500.0).abs() < 1.0, "panics {panics}: {red}");
    }
}
