//! The Lighting window (C++ `LightingWindow.cpp`): ambient light, sky and fog of the open scene
//! (`Scene::settings`), reflection probes, and baked global illumination (FR-GFX-09). Its content is
//! `build_lighting_ui` in `settings_uitk`.
//!
//! Generate Lighting traces the scene's probe volumes and the lightmaps of its static objects on the GPU or on
//! background threads ([`zengine_gi::BakeJob`]); every pass
//! writes `<scene folder>/<scene name>/LightingData.lighting` and points the scene at it, so the views show the
//! lighting getting better while it bakes. A cancelled bake resumes where it stopped.

use zengine_gi::{BakeJob, BakeScene, BakeSettings, OcclusionJob, OcclusionScene, VolumeSpec};
use zengine_math::{Aabb, Vec2};
use zengine_scene::components::ProbeVolume;

use crate::app::EditorApp;

pub struct State {
    pub job: Option<BakeJob>,
    pub settings: BakeSettings,
    /// Lightmapper: trace on the GPU (the CPU when that cannot be done).
    pub on_gpu: bool,
    /// The `.lighting` file the running job writes (project path).
    pub target: String,
    /// Occlusion culling bake: the job, its cell size and rays' start points per cell, the `.occlusion` file.
    pub occlusion_job: Option<OcclusionJob>,
    pub cell_size: f32,
    pub occlusion_samples: u32,
    pub occlusion_target: String,
}

impl Default for State {
    fn default() -> Self {
        State {
            job: None,
            settings: BakeSettings::default(),
            on_gpu: true,
            target: String::new(),
            occlusion_job: None,
            cell_size: 4.0,
            occlusion_samples: 16,
            occlusion_target: String::new(),
        }
    }
}

impl EditorApp {
    pub fn draw_lighting(&mut self) {
        self.dock_window(
            "Lighting",
            Vec2::new(380.0, 460.0),
            |a| &mut a.show.lighting,
            |app| app.toolkit_window("Lighting", |f, app| app.build_lighting_ui(f), None, 0.0, 0.0),
        );
    }

    /// The probe volumes of the open scene (enabled, on active objects).
    pub fn probe_volume_specs(&self) -> Vec<VolumeSpec> {
        let scene = self.scene();
        let mut out = Vec::new();
        for &cid in scene.view::<ProbeVolume>().iter() {
            let Some(go) = scene.component_owner(cid) else { continue };
            let Some(e) = scene.component(cid) else { continue };
            let Some(v) = e.data.downcast_ref::<ProbeVolume>() else { continue };
            if !e.enabled || !scene.active_in_hierarchy(go) {
                continue;
            }
            let c = scene.position(go) + v.center;
            let half = zengine_math::Vec3::new(v.size.x.abs(), v.size.y.abs(), v.size.z.abs()) * 0.5;
            out.push(VolumeSpec { object: go, bounds: Aabb { min: c - half, max: c + half }, spacing: v.spacing });
        }
        out
    }

    /// Lighting > Generate Lighting: starts baking the scene's probe volumes.
    pub fn generate_lighting(&mut self) {
        let scene_path = self.scene().path.clone();
        if scene_path.is_empty() {
            self.set_status("Save the scene first: its baked lighting is stored next to it", 2);
            return;
        }
        let volumes = self.probe_volume_specs();
        let (bake_scene, lightmapped) = {
            let e = self.engine.clone();
            let scene = e.scene().borrow();
            let mut db = e.db().borrow_mut();
            (BakeScene::from_scene(&mut db, &scene), zengine_gi::lightmap_targets(&mut db, &scene))
        };
        if volumes.is_empty() && lightmapped.is_empty() {
            self.set_status(
                "Nothing to bake: mark static objects Contribute GI (lightmaps) or add a ProbeVolume (light probes)",
                2,
            );
            return;
        }
        let (dir, stem) = match scene_path.rsplit_once('/') {
            Some((d, f)) => (d.to_string(), f.trim_end_matches(".scene").to_string()),
            None => (String::new(), scene_path.trim_end_matches(".scene").to_string()),
        };
        self.lighting_window.target = format!("{dir}/{stem}/LightingData.lighting");
        let tracer = self.lighting_window.on_gpu.then(zengine_render::gpu_bake::tracer);
        self.lighting_window.job =
            Some(BakeJob::start_on(bake_scene, &volumes, &lightmapped, self.lighting_window.settings, tracer));
        zengine_core::log_info!(
            "Generating lighting: {} probe volume(s), {} lightmapped renderer(s)",
            volumes.len(),
            lightmapped.len()
        );
    }

    /// Writes the latest pass of the running bake and points the scene at it (called every frame).
    pub fn poll_lighting_bake(&mut self) {
        let Some(job) = self.lighting_window.job.as_mut() else { return };
        let Some(data) = job.take_result() else { return };
        let (pass, passes) = job.passes();
        let target = self.lighting_window.target.clone();
        let r = {
            let e = self.engine.clone();
            let mut db = e.db().borrow_mut();
            let abs = db.absolute_path(&target);
            if let Some(parent) = abs.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            let text = serde_json::to_string_pretty(&data.to_json()).unwrap_or_default();
            if let Err(err) = std::fs::write(&abs, text + "\n") {
                zengine_core::log_error!("Cannot write {target}: {err}");
                return;
            }
            db.refresh();
            db.ref_from_path(&target)
        };
        if self.scene().settings.lighting_data != r {
            self.scene_mut().settings.lighting_data = r;
            self.mark_changed("Generate Lighting");
        }
        if pass == passes {
            zengine_core::log_info!("Lighting generated: {target}");
        }
    }

    /// The folder of the open scene's baked data (`<scene folder>/<scene name>`), None for an unsaved scene.
    fn baked_data_folder(&mut self) -> Option<String> {
        let scene_path = self.scene().path.clone();
        if scene_path.is_empty() {
            self.set_status("Save the scene first: its baked data is stored next to it", 2);
            return None;
        }
        Some(match scene_path.rsplit_once('/') {
            Some((d, f)) => format!("{d}/{}", f.trim_end_matches(".scene")),
            None => scene_path.trim_end_matches(".scene").to_string(),
        })
    }

    /// Lighting > Occlusion Culling > Bake: which static renderers (Occludee Static) can be seen from each cell
    /// past the Occluder Static geometry.
    pub fn bake_occlusion(&mut self) {
        let Some(folder) = self.baked_data_folder() else { return };
        let scene = {
            let e = self.engine.clone();
            let scene = e.scene().borrow();
            OcclusionScene::from_scene(&mut e.db().borrow_mut(), &scene)
        };
        if scene.occludees.is_empty() {
            self.set_status("Nothing to cull: mark static renderers Occludee Static (and walls Occluder Static)", 2);
            return;
        }
        self.lighting_window.occlusion_target = format!("{folder}/OcclusionData.occlusion");
        let (size, samples) = (self.lighting_window.cell_size, self.lighting_window.occlusion_samples);
        self.lighting_window.occlusion_job = Some(OcclusionJob::start(scene, size, samples));
    }

    /// Writes a finished occlusion bake and points the scene at it (called every frame).
    pub fn poll_occlusion_bake(&mut self) {
        let Some(job) = self.lighting_window.occlusion_job.as_mut() else { return };
        let Some(data) = job.take_result() else { return };
        let target = self.lighting_window.occlusion_target.clone();
        let r = {
            let e = self.engine.clone();
            let mut db = e.db().borrow_mut();
            let abs = db.absolute_path(&target);
            if let Some(parent) = abs.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            if let Err(err) = std::fs::write(&abs, data.to_json().to_string() + "\n") {
                zengine_core::log_error!("Cannot write {target}: {err}");
                return;
            }
            db.refresh();
            db.ref_from_path(&target)
        };
        zengine_core::log_info!(
            "Occlusion culling baked: {} cells, {} occludees ({target})",
            data.visible.len(),
            data.occludees.len()
        );
        if self.scene().settings.occlusion_data != r {
            self.scene_mut().settings.occlusion_data = r;
            self.mark_changed("Bake Occlusion Culling");
        }
    }

    /// Lighting > Occlusion Culling > Clear: the scene stops using its occlusion data (the file stays).
    pub fn clear_occlusion(&mut self) {
        if let Some(job) = self.lighting_window.occlusion_job.take() {
            job.cancel();
        }
        if !self.scene().settings.occlusion_data.is_empty() {
            self.scene_mut().settings.occlusion_data.clear();
            self.mark_changed("Clear Occlusion Culling");
        }
    }

    /// Lighting > Clear Baked Data: the scene stops using its baked lighting (the file stays).
    pub fn clear_baked_lighting(&mut self) {
        if let Some(job) = self.lighting_window.job.take() {
            job.cancel();
        }
        if !self.scene().settings.lighting_data.is_empty() {
            self.scene_mut().settings.lighting_data.clear();
            self.mark_changed("Clear Baked Lighting");
        }
    }

    /// "Baking 45% (pass 2 of 4)", "Cancelled at pass 1 of 4", "Done", or "" without a bake.
    pub fn lighting_bake_status(&self) -> String {
        let Some(job) = self.lighting_window.job.as_ref() else { return String::new() };
        let (pass, passes) = job.passes();
        if job.is_running() {
            format!("Baking {:.0}% (pass {} of {passes})", job.progress() * 100.0, (pass + 1).min(passes))
        } else if job.is_done() {
            "Done".into()
        } else {
            format!("Cancelled after pass {pass} of {passes}")
        }
    }
}
