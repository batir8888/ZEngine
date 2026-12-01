//! `zengine lighting bake`: Lighting > Generate Lighting without the editor. The scene's probe volumes and the
//! lightmaps of its static objects are baked on the GPU ([`zengine_gi::BakeJob`]) into
//! `<scene folder>/<scene name>/LightingData.lighting`, and the scene is pointed at it, as the editor does.

use std::time::{Duration, Instant};

use serde_json::json;
use zengine_core::Json;
use zengine_gi::{BakeJob, BakeScene, BakeSettings, VolumeSpec};

use crate::cli::{Global, LightingCmd};
use crate::exit::{CliError, CliResult, Kind, err};
use crate::output::{Out, Report};
use crate::workspace::{Access, Workspace};

pub fn run(g: &Global, cmd: &LightingCmd, out: &Out) -> CliResult<Report> {
    match cmd {
        LightingCmd::Bake { scene, samples, lightmap_samples, bounces, max_bounced } => {
            let mut settings = BakeSettings::default();
            if let Some(n) = samples {
                settings.probe_samples = (*n).clamp(16, 65536);
            }
            if let Some(n) = lightmap_samples {
                settings.lightmap_samples = (*n).clamp(16, 65536);
            }
            if let Some(n) = bounces {
                settings.bounces = (*n).min(8);
            }
            if let Some(m) = max_bounced {
                settings.max_bounced = if *m > 0.0 { *m } else { f32::INFINITY };
            }
            bake(g, scene.as_deref(), settings, out)
        }
    }
}

fn bake(g: &Global, scene: Option<&str>, settings: BakeSettings, out: &Out) -> CliResult<Report> {
    let root = crate::project::find(g.project.as_deref())?;
    let mut ws = Workspace::open(&root, Access::Write)?;
    let path = ws.scene_path(scene)?;
    let file = ws.load_scene(&path)?;
    let volumes = VolumeSpec::of_scene(&file.scene);
    let bake_scene = BakeScene::from_scene(&mut ws.db, &file.scene);
    let lightmapped = zengine_gi::lightmap_targets(&mut ws.db, &file.scene);
    if volumes.is_empty() && lightmapped.is_empty() {
        return err(
            Kind::NotFound,
            format!(
                "Nothing to bake in {path}: mark static objects Contribute GI (lightmaps) or add a ProbeVolume (light \
                 probes)"
            ),
        );
    }
    let (dir, stem) = match path.rsplit_once('/') {
        Some((d, f)) => (d.to_string(), f.trim_end_matches(".scene").to_string()),
        None => (String::new(), path.trim_end_matches(".scene").to_string()),
    };
    let target = format!("{dir}/{stem}/LightingData.lighting");
    out.progress(&format!(
        "Baking {path}: {} probe volume(s), {} lightmapped renderer(s), {} rays per probe, on the GPU",
        volumes.len(),
        lightmapped.len(),
        settings.probe_samples,
    ));
    let start = Instant::now();
    let mut job = BakeJob::start(bake_scene, &volumes, &lightmapped, settings, zengine_gi_gpu::tracer());
    let mut shown = -1i32;
    while job.is_running() {
        std::thread::sleep(Duration::from_millis(250));
        let percent = (job.progress() * 10.0) as i32 * 10;
        if percent != shown {
            shown = percent;
            let (pass, passes) = job.passes();
            out.progress(&format!("{percent}% (pass {} of {passes})", (pass + 1).min(passes)));
        }
    }
    job.wait();
    let seconds = start.elapsed().as_secs_f64();
    let Some(data) = job.take_result().filter(|_| job.is_done()) else {
        let msg = job
            .error()
            .map(|e| format!("GPU lighting bake failed: {e}"))
            .unwrap_or_else(|| "The bake stopped before its last pass (see the log)".into());
        return err(Kind::Internal, msg);
    };
    ws.write_text(&target, &(serde_json::to_string_pretty(&data.to_json()).unwrap_or_default() + "\n"))?;
    ws.db.refresh();
    let reference = ws.db.ref_from_path(&target);
    // Only the scene's reference to the file changes: the rest of the scene file stays as it was written.
    let text = zengine_core::files::read_text_file(ws.absolute(&path))
        .map_err(|e| CliError::new(Kind::NotFound, format!("Cannot read {path}: {e}")))?;
    let mut doc: Json = serde_json::from_str(&text)
        .map_err(|e| CliError::new(Kind::ProjectInvalid, format!("{path} is not valid JSON: {e}")))?;
    let pointed = doc.pointer("/settings/lightingData").and_then(Json::as_str) == Some(reference.as_str());
    if !pointed {
        let Some(settings) = doc.get_mut("settings").and_then(Json::as_object_mut) else {
            return err(Kind::ProjectInvalid, format!("{path} has no settings"));
        };
        settings.insert("lightingData".into(), json!(reference));
        ws.write_text(&path, &zengine_remote::ops::project::dump(&doc))?;
    }
    let probes: usize = data.probe_grids.iter().map(|g| g.probes.len()).sum();
    let human = format!(
        "Baked {path} in {seconds:.1} s: {probes} probes in {} grid(s), {} lightmap(s) -> {target}{}",
        data.probe_grids.len(),
        data.lightmaps.len(),
        if pointed { "" } else { " (the scene now uses it)" }
    );
    Ok(Report::new(json!({
        "scene": path,
        "lightingData": target,
        "guid": reference,
        "sceneChanged": !pointed,
        "seconds": seconds,
        "probeGrids": data.probe_grids.len(),
        "probes": probes,
        "lightmaps": data.lightmaps.len(),
        "settings": {
            "probeSamples": settings.probe_samples,
            "lightmapSamples": settings.lightmap_samples,
            "bounces": settings.bounces,
            "maxBounced": if settings.max_bounced.is_finite() { json!(settings.max_bounced) } else { json!(0) },
        },
    }))
    .human(human)
    .warnings(ws.warnings()))
}
