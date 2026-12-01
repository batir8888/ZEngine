//! BakeJob orchestration: jobs publish passes, cancel and resume, report tracer failures, and lighting data
//! round-trips through JSON.

use std::sync::atomic::Ordering;

use zengine_assets::AssetDatabase;
use zengine_gi::{
    BakeJob, BakeScene, BakeSettings, LightingData, ProbeSum, RayTracer, Texel, TexelSum, TracePass, TracerFactory,
    VolumeSpec,
};
use zengine_math::{Aabb, Color, Vec3};
use zengine_scene::Scene;
use zengine_scene::components::register_builtin_components;

fn scene() -> Scene {
    register_builtin_components();
    let mut s = Scene::new();
    s.settings.ambient = Color::rgba(0.5, 0.5, 0.5, 1.0);
    s.settings.ambient_intensity = 1.0;
    s
}

/// A deterministic test tracer that respects cancellation.
struct ConstantTracer {
    value: f64,
}

impl RayTracer for ConstantTracer {
    fn trace_probes(&mut self, at: &[Vec3], pass: &TracePass<'_>, sums: &mut [ProbeSum]) -> Result<bool, String> {
        assert_eq!(at.len(), sums.len());
        for s in sums.iter_mut() {
            if pass.cancel.load(Ordering::Relaxed) {
                return Ok(false);
            }
            s.sum[0] += self.value * pass.rays as f64;
            s.rays += pass.rays;
            (pass.advance)(1);
        }
        Ok(true)
    }

    fn trace_texels(&mut self, at: &[Texel], pass: &TracePass<'_>, sums: &mut [TexelSum]) -> Result<bool, String> {
        assert_eq!(at.len(), sums.len());
        (pass.advance)(at.len());
        for s in sums.iter_mut() {
            s.sum[0] += self.value * pass.rays as f64;
            s.rays += pass.rays;
        }
        Ok(true)
    }
}

#[test]
fn jobs_publish_passes_cancel_and_resume() {
    let mut db = AssetDatabase::new();
    let s = scene();
    let bounds = Aabb { min: Vec3::new(-4.0, 0.0, -4.0), max: Vec3::new(4.0, 2.0, 4.0) };
    let tracer: TracerFactory = Box::new(|_| Ok(Box::new(ConstantTracer { value: 0.25 })));
    let mut job = BakeJob::start(
        BakeScene::from_scene(&mut db, &s),
        &[VolumeSpec { object: 7, bounds, spacing: 1.0 }],
        &[],
        BakeSettings { probe_samples: 64, bounces: 1, passes: 4, ..Default::default() },
        tracer,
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
    assert!(job.error().is_none());
    let data = job.take_result().expect("final result");
    assert!(job.take_result().is_none(), "a result is handed out once");
    let g = &data.probe_grids[0];
    assert_eq!(g.counts, [9, 3, 9]);
    assert_eq!(g.probes.len(), 9 * 3 * 9);
    assert!((g.probes[0][0] - 0.25).abs() < 1e-4, "{:?}", g.probes[0]);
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
fn a_tracer_failing_halfway_stops_the_job_with_error() {
    for panics in [false, true] {
        let mut db = AssetDatabase::new();
        let s = scene();
        let bounds = Aabb { min: Vec3::new(-0.5, -0.5, -0.5), max: Vec3::new(0.5, 0.5, 0.5) };
        let tracer: TracerFactory = Box::new(move |_| Ok(Box::new(FailingTracer { passes_left: 1, panics })));
        let mut job = BakeJob::start(
            BakeScene::from_scene(&mut db, &s),
            &[VolumeSpec { object: 0, bounds, spacing: 1.0 }],
            &[],
            BakeSettings { probe_samples: 64, bounces: 1, passes: 2, ..Default::default() },
            tracer,
        );
        job.wait();
        assert!(!job.is_running(), "the job's thread ended properly");
        assert!(!job.is_done(), "{:?}", job.passes());
        assert_eq!(job.passes(), (1, 2));
        let err = job.error().expect("error recorded");
        assert!(err.contains("the device was lost"), "panics {panics}: {err}");
    }
}
