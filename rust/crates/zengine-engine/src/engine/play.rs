//! Play mode lifecycle, fixed/variable simulation tick loop, UI layout/input, physics, cloth, and screenshots.

use std::path::{Path, PathBuf};

use serde_json::json;
use zengine_core::{ObjectId, log_error, log_warn};
use zengine_math::Vec2;
use zengine_physics::{PhysicsEvent, PhysicsEventKind};
use zengine_platform::{Key, input, profile};
use zengine_render::UiDrawData;
use zengine_scene::components::{Cloth, EmitterTransform, ParticleSystem, UIButton, WindZone};
use zengine_script::{AnimationEventArgs, CollisionEvent, PhysicsMessage};
use zengine_ui::{UiEventKind, UiInput};

use super::{Engine, PlayState};

fn collision_event(e: &PhysicsEvent) -> CollisionEvent {
    let kind = match e.kind {
        PhysicsEventKind::CollisionEnter => PhysicsMessage::CollisionEnter,
        PhysicsEventKind::CollisionExit => PhysicsMessage::CollisionExit,
        PhysicsEventKind::TriggerEnter => PhysicsMessage::TriggerEnter,
        PhysicsEventKind::TriggerExit => PhysicsMessage::TriggerExit,
        PhysicsEventKind::CollisionStay => PhysicsMessage::CollisionStay,
        PhysicsEventKind::TriggerStay => PhysicsMessage::TriggerStay,
    };
    CollisionEvent {
        kind,
        is_2d: e.is_2d,
        a: e.a,
        b: e.b,
        collider_a: e.collider_a,
        collider_b: e.collider_b,
        normal: e.normal,
        point: e.point,
        relative_velocity: e.relative_velocity,
    }
}

impl Engine {
    pub fn state(&self) -> PlayState {
        self.state.get()
    }

    /// Pushes current `Time` and `Screen` state to managed static caches so script reads avoid FFI.
    pub(crate) fn sync_managed_frame_state(&self, active: bool) {
        if !self.scripts.ready() {
            return;
        }
        let floats = [
            self.time.get() as f32,
            self.delta_time.get(),
            self.fixed_delta_time.get(),
            self.last_real_delta.get(),
            self.unscaled_time.get() as f32,
            self.fixed_time.get() as f32,
            self.time_scale.get(),
            self.capture_delta_time.get(),
        ];
        let ints = [self.frame_count.get(), self.screen_width.get(), self.screen_height.get(), i32::from(active)];
        self.scripts.sync_frame_state(&floats, &ints);
    }

    /// Edit mode frame: runs \[ExecuteAlways\] scripts. Called by the editor every frame while not playing.
    pub fn editor_update(&self, real_dt: f32) {
        if self.state.get() != PlayState::Edit || !self.scripts.ready() {
            return;
        }
        self.delta_time.set(real_dt.min(0.1));
        self.time.set(self.time.get() + self.delta_time.get() as f64);
        self.sync_managed_frame_state(true);
        self.scripts.set_execution_order(&self.settings.borrow().execution_order);
        self.scripts.edit_update(&self.scene);
        self.sync_managed_frame_state(false);
        self.scene.borrow_mut().flush_destroyed();
    }

    pub(super) fn start_particles(&self, handle: Option<i32>) {
        let mut scene = self.scene.borrow_mut();
        let ids = scene.view::<ParticleSystem>().to_vec();
        for id in ids {
            let Some(e) = scene.component(id) else { continue };
            if !e.enabled
                || !scene.active_in_hierarchy(e.owner)
                || handle.is_some_and(|h| !scene.get(e.owner).is_some_and(|g| g.scene_handle == h))
            {
                continue;
            }
            let emitter = EmitterTransform::of(&scene, e.owner);
            if let Some(ps) = scene.get_as_mut::<ParticleSystem>(id) {
                ps.particles.clear();
                ps.playing = false;
                if ps.play_on_awake {
                    ps.play(Some(&emitter));
                }
            }
        }
    }

    pub fn enter_play(&self) -> bool {
        if self.state.get() != PlayState::Edit {
            return false;
        }
        self.wait_script_rebuild();
        let ready = self.scripts.ready();
        if self.is_editor() && self.scripts_ok.get() {
            self.scripts.lifecycle("exitingEditMode");
        }
        if ready {
            self.scripts.stop_edit_mode(&self.scene); // [ExecuteAlways] edit instances end before the snapshot
            self.scripts.call(&json!({"cmd": "scriptableReset"})); // ScriptableObject assets load afresh for play
        }
        self.scripts.set_execution_order(&self.settings.borrow().execution_order);
        if ready && self.script_sources_changed() {
            self.rebuild_scripts();
        } else if ready
            && self.is_editor()
            && self.scripts_ok.get()
            && self.settings.borrow().reload_scripts_on_play
            && self.script_assembly_path().exists()
        {
            self.scripts.load_assembly(&self.script_assembly_path(), true); // fresh static state every session
        }
        if !self.scripts_ok.get() {
            log_error!("All compiler errors have to be fixed before you can enter Play Mode.");
            return false;
        }
        if self.is_editor() {
            let mut s = self.scene.borrow_mut();
            s.begin_recording();
            self.snapshot_scene_dirty.set(self.scene_dirty());
            *self.snapshot_scene_path.borrow_mut() = s.path.clone();
            self.play_recording.set(true);
        }
        self.time.set(0.0);
        self.unscaled_time.set(0.0);
        self.fixed_time.set(0.0);
        self.delta_time.set(0.0);
        self.frame_count.set(0);
        self.fixed_accumulator.set(0.0);
        self.state.set(PlayState::Playing);
        let settings = self.settings.borrow().clone();
        self.fixed_delta_time.set(settings.fixed_timestep);
        // Apply Play Mode cursor defaults before scripts run so Awake/Start can override them.
        self.cursor_visible.set(i32::from(settings.default_cursor_visible));
        self.cursor_lock.set(i32::from(settings.default_cursor_locked));
        {
            let mut p = self.physics.borrow_mut();
            p.gravity = settings.gravity;
            p.set_tuning(settings.physics_tuning);
            p.set_collision_matrix(&settings.collision_matrix);
            p.initialize(&mut self.db.borrow_mut(), &mut self.scene.borrow_mut());
        }
        self.animation.borrow_mut().begin_play(); // before scripts: Awake/Start may already drive animators
        self.cloth.borrow_mut().clear(); // simulations start from the pose of the first frame
        self.ui.borrow_mut().reset();
        self.start_particles(None);
        self.navigation.borrow_mut().attach(&mut self.db.borrow_mut(), &mut self.scene.borrow_mut());
        {
            let mut p2 = self.physics_2d.borrow_mut();
            p2.set_tuning(settings.physics_tuning);
            p2.begin_play(&self.scene.borrow(), settings.gravity_2d, &settings.collision_matrix);
        }
        if self.config.borrow().audio {
            let db = self.db.borrow();
            let mut audio = self.audio.borrow_mut();
            audio.set_config(settings.audio_config);
            audio.set_max_real_voices(settings.max_real_voices.max(1) as usize);
            audio.set_mixer(&zengine_audio::load_mixer(&db, &settings.audio_mixer));
            let scene = self.scene.borrow();
            // Move device startup out of the first Update for scenes with script-driven audio.
            if scene.iter::<zengine_scene::components::AudioSource>().any(|(id, source)| {
                !source.clip.is_empty()
                    && scene.component(id).is_some_and(|c| c.enabled && scene.active_in_hierarchy(c.owner))
            }) {
                audio.ensure_started();
            }
            audio.begin_play(&scene, &db);
        }
        if self.scripts.ready() {
            self.sync_managed_frame_state(true);
            if self.is_editor() {
                self.scripts.lifecycle("enteringPlayMode");
            }
            self.scripts.begin_play(&self.scene);
        }
        zengine_tilemap::library::set_play_mode(true);
        true
    }

    pub fn exit_play(&self) {
        if self.state.get() == PlayState::Edit {
            return;
        }
        self.navigation.borrow_mut().clear();
        self.physics_2d.borrow_mut().shutdown();
        self.capture_delta_time.set(0.0);
        self.screenshot_requests.borrow_mut().clear();
        self.camera_render_requests.borrow_mut().clear();
        self.camera_command_buffers.borrow_mut().clear();
        self.pipeline_features.borrow_mut().clear();
        *self.runtime_pipeline_override.borrow_mut() = None;
        self.runtime_quality_level.set(None);
        self.invalidate_pipeline_cache();
        self.db.borrow_mut().clear_transient_textures(); // render textures scripts made
        self.db.borrow_mut().clear_transient_meshes(); // runtime procedural meshes scripts made
        zengine_tilemap::library::set_play_mode(false);
        zengine_tilemap::library::clear_transient(); // tiles created by scripts during play
        self.run_reset_hooks(); // UI Toolkit elements scripts created and never attached
        let ready = self.scripts.ready();
        if ready && self.is_editor() {
            self.scripts.lifecycle("exitingPlayMode");
        }
        if ready {
            self.scripts.end_play(&self.scene);
            self.sync_managed_frame_state(false);
            self.scripts.call(&json!({"cmd": "scriptableReset"})); // values changed while playing are dropped
            self.scripts.call(&json!({"cmd": "inputReset"}));
            self.scripts.call(&json!({"cmd": "playablesReset"}));
        }
        self.audio.borrow_mut().end_play();
        self.animation.borrow_mut().end_play();
        self.physics.borrow_mut().shutdown();
        self.cloth.borrow_mut().clear();
        self.ecs.borrow_mut().clear();
        self.state.set(PlayState::Edit);
        self.step_requested.set(false);
        self.end_of_frame_requested.set(false);
        self.pending_scene_ops.borrow_mut().clear();
        self.async_chunk_loads.borrow_mut().clear();
        self.scene.borrow_mut().set_instances(Vec::new()); // entities drawn during play
        if self.play_recording.replace(false) {
            let mut s = self.scene.borrow_mut();
            s.end_recording_and_restore(true);
            self.scene_dirty.set(self.snapshot_scene_dirty.get());
            s.path = self.snapshot_scene_path.borrow().clone();
            let h = self.alloc_scene_handle();
            let roots = s.roots().to_vec();
            for r in roots {
                s.set_scene_handle_recursive(r, h);
            }
            s.active_scene_handle = h;
            let name = super::scene_io::scene_display_name(&s.path, &s.name);
            *self.loaded_scenes.borrow_mut() = vec![super::LoadedScene { handle: h, name, path: s.path.clone() }];
            self.active_scene_handle.set(h);
        }
        self.time_scale.set(1.0);
        self.debug_lines.borrow_mut().clear();
        if self.prefs_loaded.get() && self.prefs_dirty.get() {
            self.save_prefs();
        }
        self.cursor_visible.set(1);
        self.cursor_lock.set(0);
        *self.custom_cursor.borrow_mut() = None;
        self.custom_cursor_version.set(self.custom_cursor_version.get().wrapping_add(1));
        self.ui_prev_stick.set((0, 0));
        if ready && self.is_editor() {
            self.scripts.lifecycle("enteringEditMode");
        }
    }

    pub fn set_paused(&self, paused: bool) {
        if self.state.get() == PlayState::Edit {
            return;
        }
        self.state.set(if paused { PlayState::Paused } else { PlayState::Playing });
    }

    /// While paused: the next [`Self::tick`] advances one fixed step.
    pub fn request_step(&self) {
        self.step_requested.set(true);
    }

    /// Whether a single-frame step is queued while paused.
    pub fn step_requested(&self) -> bool {
        self.step_requested.get()
    }

    /// Lays out the canvases and the UI Toolkit documents of the scene for a `width` x `height` target into `out`
    /// (what the player and the editor's game view draw). Document callbacks run without engine borrows held.
    pub fn build_ui(&self, width: i32, height: i32, out: &mut UiDrawData) {
        let mut docs = {
            let mut ui = self.ui.borrow_mut();
            if !ui.build_canvases(&self.scene.borrow(), &mut self.db.borrow_mut(), width, height, out) {
                return;
            }
            std::mem::take(ui.documents_mut())
        };
        docs.sync(&self.scene.borrow(), &self.db.borrow(), width, height);
        docs.update_panels();
        docs.paint(&mut self.db.borrow_mut(), out);
        *self.ui.borrow_mut().documents_mut() = docs;
    }

    /// Writes the queued screenshots from a rendered game frame (`rgba`: `width` x `height`, top row first).
    pub fn save_screenshots(paths: &[PathBuf], width: u32, height: u32, rgba: &[u8]) {
        for p in paths {
            if let Some(dir) = p.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            if !zengine_assets::save_png(p, width, height, rgba) {
                log_error!("ScreenCapture: could not write {}", p.display());
            }
        }
    }

    /// Queues a ScreenCapture.CaptureScreenshot of the next game frame. A relative path is taken from the project
    /// folder in the editor and from the working directory in a player, as in Unity.
    pub fn request_screenshot(&self, path: &str, super_size: i32) {
        if super_size > 1 {
            log_warn!("ScreenCapture.CaptureScreenshot: superSize {super_size} is not supported; capturing at 1x");
        }
        let p = Path::new(path);
        let full = if p.is_absolute() {
            p.to_path_buf()
        } else if self.is_editor() {
            self.project_root().join(p)
        } else {
            std::env::current_dir().map_or_else(|_| p.to_path_buf(), |d| d.join(p))
        };
        self.screenshot_requests.borrow_mut().push(full);
    }

    /// The screenshot files queued since the last call (the host renders the game frame, then writes them).
    pub fn take_screenshot_requests(&self) -> Vec<PathBuf> {
        std::mem::take(&mut *self.screenshot_requests.borrow_mut())
    }

    /// Advances the simulation (no-op unless playing). `real_dt` in seconds.
    pub fn tick(&self, real_dt: f32) {
        self.tick_before_render(real_dt);
        self.finish_frame();
    }

    pub(crate) fn request_end_of_frame(&self) {
        self.end_of_frame_requested.set(true);
    }

    pub fn needs_end_of_frame(&self) -> bool {
        self.simulation_advanced.get() && self.end_of_frame_requested.get()
    }

    /// Rendering hosts call this after the current view has been drawn. Headless ticks use the same ordering.
    pub fn finish_frame(&self) {
        if self.simulation_advanced.replace(false) && self.end_of_frame_requested.replace(false) && self.scripts.ready()
        {
            self.scripts.frame_update(6, self.delta_time.get());
        }
    }

    pub fn tick_before_render(&self, real_dt: f32) {
        self.simulation_advanced.set(false);
        self.db.borrow_mut().poll_background_loads();
        let capture = self.capture_delta_time.get();
        let stepping = self.state.get() == PlayState::Paused && self.step_requested.replace(false);
        let real_dt = if stepping {
            self.fixed_delta_time.get()
        } else if capture > 0.0 {
            capture
        } else {
            real_dt
        };
        self.last_real_delta.set(real_dt);
        if !stepping && self.state.get() != PlayState::Playing {
            return;
        }
        self.simulation_advanced.set(true);
        self.unscaled_time.set(self.unscaled_time.get() + real_dt as f64);
        let dt = if stepping { real_dt } else { real_dt.min(0.1) * self.time_scale.get() };
        self.delta_time.set(dt);
        self.time.set(self.time.get() + dt as f64);

        // Debug lines live for their requested duration (zero = one frame).
        self.debug_lines.borrow_mut().retain_mut(|l| {
            l.remaining -= real_dt;
            l.remaining > 0.0
        });

        // Cloth gives its bones back their own pose, so that scripts and animation work from it.
        self.cloth.borrow_mut().restore(&mut self.scene.borrow_mut());

        let ready = self.scripts.ready();
        if ready {
            self.sync_managed_frame_state(true);
            self.scripts.flush_pending(&self.scene);
            self.scripts.prepare(&self.scene);
        }
        self.update_ui_input(ready);
        self.run_fixed_steps(dt, ready, stepping);
        if ready {
            let _p = profile!("Scripts.Update");
            self.scripts.frame_update(0, dt); // input actions: events fire before Update
            self.scripts.update(&self.scene);
        }
        {
            let mut ecs = self.ecs.borrow_mut();
            if let Some(w) = ecs.default_world_mut() {
                w.sync_companions_from_scene(&self.scene.borrow());
            }
        }
        if ready {
            let _p = profile!("Entities");
            self.scripts.frame_update(3, dt); // ECS SimulationSystemGroup
        }
        if let Some(w) = self.ecs.borrow_mut().default_world_mut().filter(|w| w.has_companions()) {
            w.update_transforms_incremental();
            w.sync_companions_to_scene(&mut self.scene.borrow_mut());
        }
        // Both Playables and animation events can call back into ecs_op. Keep the mutable world
        // borrow and any concurrent transform writes strictly between these script callbacks.
        if ready {
            let _p = profile!("Playables");
            self.scripts.frame_update(1, dt);
        }
        if let Some(w) =
            self.ecs.borrow_mut().default_world_mut().filter(|w| !w.has_companions() && w.entity_count() > 0)
        {
            w.update_transforms_overlapping(|| self.update_navigation_and_animation(dt));
        } else {
            self.update_navigation_and_animation(dt);
        }
        self.deliver_animation_events_and_update_particles(dt, ready);
        if ready {
            let _p = profile!("Scripts.LateUpdate");
            self.scripts.frame_update(4, dt); // ECS PresentationSystemGroup
            self.scripts.late_update(&self.scene);
            self.scripts.flush_pending(&self.scene);
        }
        {
            let mut ecs = self.ecs.borrow_mut();
            if let Some(w) = ecs.default_world_mut() {
                w.sync_render_batches(&mut self.scene.borrow_mut());
                w.events.step_frame();
            }
        }
        // After LateUpdate: the cloth follows the pose that animation, IK and scripts settled on.
        self.update_cloth(dt);
        self.scene.borrow_mut().flush_destroyed();
        if self.config.borrow().audio {
            let _p = profile!("Audio");
            self.audio.borrow_mut().update(&self.scene.borrow());
        }
        self.frame_count.set(self.frame_count.get() + 1);
        if ready {
            self.sync_managed_frame_state(true);
        }
        if !self.scene.borrow().view::<zengine_scene::components::WorldStreamer>().is_empty() {
            let anchor = {
                let scene = self.scene.borrow();
                super::find_main_camera(&scene).map_or(zengine_math::Vec3::ZERO, |go| scene.position(go))
            };
            self.update_world_streaming(anchor);
        }
        self.process_pending_scene_load();
        self.publish_subsystem_counters();
    }

    /// Publishes per-frame Physics (3D/2D), Audio, ECS, and throttled process memory counters into `Profiler`.
    pub fn publish_subsystem_counters(&self) {
        let p3 = self.physics.borrow().stats();
        let p2 = self.physics_2d.borrow().stats();
        let audio = self.audio.borrow().stats();
        let ecs = self.ecs.borrow().default_world().map(|w| w.stats()).unwrap_or_default();
        let frame = self.frame_count.get();
        let (last_frame, cached_mb) = self.last_mem_sample.get();
        let mut p = zengine_platform::Profiler::get();
        let proc_mb = if p.is_recording() || frame.wrapping_sub(last_frame) >= 32 || cached_mb <= 0.0 {
            let mb = zengine_platform::profiler::process_memory_mb();
            self.last_mem_sample.set((frame, mb));
            mb
        } else {
            cached_mb
        };
        let c = p.counters_mut();
        c.process_memory_mb = proc_mb;
        c.audio_voices = audio.active_voices;
        c.audio_dsp_pct = audio.dsp_load_pct;
        c.audio_underruns = audio.underruns;
        c.audio_stream_kb = audio.file_bytes as f32 / 1024.0;
        c.physics3d_active = p3.active_bodies;
        c.physics3d_sleeping = p3.sleeping_bodies;
        c.physics3d_colliders = p3.colliders;
        c.physics3d_contacts = p3.contacts;
        c.physics3d_step_ms = p3.last_step_ms;
        c.physics2d_active = p2.active_bodies;
        c.physics2d_sleeping = p2.sleeping_bodies;
        c.physics2d_contacts = p2.contacts;
        c.physics2d_step_ms = p2.last_step_ms;
        c.ecs_entities = ecs.entities;
        c.ecs_archetypes = ecs.archetypes;
        c.ecs_chunks = ecs.chunks;
        c.ecs_chunk_bytes = ecs.chunk_bytes;
    }

    /// UI input: layout for the current screen size, then pointer interaction and event dispatch.
    fn update_ui_input(&self, ready: bool) {
        let _p = profile!("UI.Input");
        let (w, h) = (self.screen_width.get(), self.screen_height.get());
        // The views drawn since the last tick already laid the UI out at this size (and nothing ran in
        // between): input uses that layout instead of building it again.
        let rebuild = {
            let ui = self.ui.borrow();
            ui.build_count() == self.ui_builds_at_tick.get() || !ui.last_build_matches(&self.scene.borrow(), w, h)
        };
        if rebuild {
            let _input_layout = profile!("UI.Input.Layout");
            let mut scratch = std::mem::take(&mut *self.ui_scratch.borrow_mut());
            self.build_ui(w, h, &mut scratch);
            *self.ui_scratch.borrow_mut() = scratch;
        }
        self.ui_builds_at_tick.set(self.ui.borrow().build_count());
        let enabled = self.input_enabled.get();
        let (m, down, wheel, nav_x, nav_y, tab_next, tab_prev, submit, cancel) = {
            let i = input::input();
            let shift = i.is_key_down(Key::Shift);
            let mut nx = 0i32;
            let mut ny = 0i32;
            if i.is_key_pressed(Key::Left) || i.gamepad_button_pressed(12) {
                nx -= 1;
            }
            if i.is_key_pressed(Key::Right) || i.gamepad_button_pressed(13) {
                nx += 1;
            }
            if i.is_key_pressed(Key::Up) || i.gamepad_button_pressed(10) {
                ny += 1;
            }
            if i.is_key_pressed(Key::Down) || i.gamepad_button_pressed(11) {
                ny -= 1;
            }
            // Quantized gamepad left-stick edge detection for discrete UI focus moves.
            let sx = {
                let v = i.gamepad_axis(0);
                if v > 0.55 {
                    1
                } else if v < -0.55 {
                    -1
                } else {
                    0
                }
            };
            let sy = {
                let v = i.gamepad_axis(1);
                if v > 0.55 {
                    1
                } else if v < -0.55 {
                    -1
                } else {
                    0
                }
            };
            let (psx, psy) = self.ui_prev_stick.get();
            self.ui_prev_stick.set((sx, sy));
            if sx != 0 && sx != psx {
                nx = sx;
            }
            if sy != 0 && sy != psy {
                ny = sy;
            }
            let tab = i.is_key_pressed(Key::Tab);
            let sub = i.is_key_pressed(Key::Enter) || i.is_key_pressed(Key::Space) || i.gamepad_button_pressed(0);
            let can = i.is_key_pressed(Key::Escape) || i.gamepad_button_pressed(1);
            (i.mouse_position(), i.mouse_down(0), i.wheel(), nx, ny, tab && !shift, tab && shift, sub, can)
        };
        let origin = self.input_origin.get();
        let is = self.input_scale.get().max(1e-3);
        let mouse = Vec2::new((m.x - origin.x) / is, (m.y - origin.y) / is);
        // Document callbacks (C# UI Toolkit handlers) run with no engine borrow held.
        let mut docs = std::mem::take(self.ui.borrow_mut().documents_mut());
        let over = docs.update(mouse, enabled);
        *self.ui.borrow_mut().documents_mut() = docs;
        let ui_inp =
            UiInput { mouse, mouse_down: down, wheel, nav_x, nav_y, tab_next, tab_prev, submit, cancel, enabled };
        let (events, pointer_events, serialized_clicks) = {
            let mut ui = self.ui.borrow_mut();
            let mut scene = self.scene.borrow_mut();
            ui.update_canvases_with_input(&mut scene, &ui_inp, over);
            let ev = ui.take_events();
            let pev = ui.take_pointer_events();
            let mut clicks: Vec<(ObjectId, String, Option<zengine_core::Json>, Option<String>)> = Vec::new();
            for e in &ev {
                if e.kind == UiEventKind::Click
                    && let Some(btn) = scene.get_as::<UIButton>(e.component)
                    && let Some(arr) = btn.on_click.as_array()
                {
                    for entry in arr {
                        let Some(obj) = entry.as_object() else { continue };
                        let Some(method) = obj.get("method").and_then(|v| v.as_str()).filter(|s| !s.is_empty()) else {
                            continue;
                        };
                        let target = obj
                            .get("target")
                            .and_then(|t| {
                                t.as_u64()
                                    .or_else(|| t.as_object().and_then(|m| m.get("$ref")).and_then(|r| r.as_u64()))
                            })
                            .map(|id| id as ObjectId)
                            .unwrap_or(0);
                        if target != 0 {
                            let arg = obj.get("arg").filter(|v| !v.is_null()).cloned();
                            let arg_type = obj.get("argType").and_then(|v| v.as_str()).map(str::to_owned);
                            clicks.push((target, method.to_owned(), arg, arg_type));
                        }
                    }
                }
            }
            (ev, pev, clicks)
        };
        if ready && (!events.is_empty() || !pointer_events.is_empty() || !serialized_clicks.is_empty()) {
            let _dispatch = profile!("Scripts.UI");
            if !events.is_empty() || !pointer_events.is_empty() {
                let mut ev: Vec<zengine_script::UiEvent> = Vec::with_capacity(events.len() + pointer_events.len());
                for e in &pointer_events {
                    ev.push(zengine_script::UiEvent { component: e.component, kind: e.kind as i32, value: e.value });
                }
                for e in &events {
                    ev.push(zengine_script::UiEvent { component: e.component, kind: e.kind as i32, value: e.value });
                }
                self.scripts.dispatch_ui_events(&ev);
            }
            for (target, method, arg, arg_type) in serialized_clicks {
                let mut req = json!({"cmd": "invokeMethod", "go": target, "method": method});
                if let Some(a) = arg {
                    req["arg"] = a;
                }
                if let Some(t) = arg_type {
                    req["argType"] = zengine_core::Json::String(t);
                }
                let _ = self.scripts.call(&req);
            }
        }
    }

    fn run_fixed_steps(&self, dt: f32, ready: bool, stepping: bool) {
        let fixed = self.fixed_delta_time.get();
        if !stepping {
            self.fixed_accumulator.set(self.fixed_accumulator.get() + dt as f64);
        }
        let mut steps = 0;
        let step_limit = if stepping { 1 } else { 8 };
        while steps < step_limit && (stepping || self.fixed_accumulator.get() >= fixed as f64) {
            if ready {
                let _p = profile!("Scripts.FixedUpdate");
                self.scripts.fixed_update(&self.scene);
                self.scripts.frame_update(2, fixed); // ECS FixedStepSimulationSystemGroup
            }
            self.physics_step(fixed);
            if ready {
                self.scripts.frame_update(5, fixed);
            }
            if !stepping {
                self.fixed_accumulator.set(self.fixed_accumulator.get() - fixed as f64);
            }
            self.fixed_time.set(self.fixed_time.get() + fixed as f64);
            if ready {
                self.sync_managed_frame_state(true);
            }
            steps += 1;
        }
        if steps == 8 {
            self.fixed_accumulator.set(0.0);
        }
        let alpha = if fixed > 1e-6 { (self.fixed_accumulator.get() as f32 / fixed).clamp(0.0, 1.0) } else { 0.0 };
        self.physics_2d.borrow_mut().interpolate(&mut self.scene.borrow_mut(), alpha, fixed);
    }

    /// Navigation, animation (plus animation events) and CPU particles for the current frame.
    fn update_navigation_and_animation(&self, dt: f32) {
        {
            let _p = profile!("Navigation");
            let settings = self.settings.borrow();
            self.navigation.borrow_mut().update(&mut self.scene.borrow_mut(), dt, &settings.nav_areas);
        }
        {
            let _p = profile!("Animation");
            self.animation.borrow_mut().update(&mut self.db.borrow_mut(), &mut self.scene.borrow_mut(), dt);
        }
    }

    fn deliver_animation_events_and_update_particles(&self, dt: f32, ready: bool) {
        {
            let events = self.animation.borrow_mut().take_events();
            if ready {
                for f in &events {
                    let e = &f.event;
                    self.scripts.send_animation_event(
                        f.game_object,
                        &AnimationEventArgs {
                            time: e.time,
                            function: &e.function,
                            string_parameter: &e.string_parameter,
                            float_parameter: e.float_parameter,
                            int_parameter: e.int_parameter,
                        },
                    );
                }
            }
        }
        {
            let mut scene = self.scene.borrow_mut();
            if !scene.entries::<ParticleSystem>().is_empty() {
                let _p = profile!("Particles");
                let wind = WindZone::collect(&scene);
                let gravity = self.physics.borrow().gravity;
                let mut emitters = self.particle_emitters.borrow_mut();
                emitters.clear();
                emitters.extend(
                    scene
                        .entries::<ParticleSystem>()
                        .iter()
                        .enumerate()
                        .filter(|(_, e)| e.enabled && scene.active_in_hierarchy(e.owner))
                        .map(|(idx, e)| (idx, EmitterTransform::of(&scene, e.owner))),
                );
                let active = emitters.as_slice();
                if active.len() >= 2 && !cfg!(target_os = "emscripten") {
                    let entries = scene.entries_mut::<ParticleSystem>();
                    // SAFETY: every index in `active` is distinct (produced by `enumerate()`), so parallel workers
                    // access strictly disjoint elements of `entries`.
                    let base = entries.as_mut_ptr() as usize;
                    zengine_platform::JobSystem::get().parallel_for(active.len(), |i| {
                        let (idx, emitter) = active[i];
                        let entry =
                            unsafe { &mut *(base as *mut zengine_scene::ComponentEntry<ParticleSystem>).add(idx) };
                        entry.data.simulate(dt, gravity, Some(&wind), Some(&emitter));
                    });
                } else if !active.is_empty() {
                    let entries = scene.entries_mut::<ParticleSystem>();
                    for &(idx, emitter) in active {
                        entries[idx].data.simulate(dt, gravity, Some(&wind), Some(&emitter));
                    }
                }
            }
        }
    }

    fn update_cloth(&self, dt: f32) {
        let mut scene = self.scene.borrow_mut();
        let mut cloth = self.cloth.borrow_mut();
        if scene.view::<Cloth>().is_empty() && cloth.is_empty() {
            return;
        }
        let _p = profile!("Cloth");
        let wind = WindZone::collect(&scene);
        let camera = scene
            .first_of_each::<zengine_scene::components::Camera>()
            .into_iter()
            .find(|&(go, cid)| scene.component(cid).is_some_and(|c| c.enabled) && scene.active_in_hierarchy(go))
            .map(|(go, _)| scene.position(go));
        let env = zengine_cloth::Environment {
            gravity: self.physics.borrow().gravity,
            wind: &wind,
            time: self.time.get() as f32,
            camera,
        };
        cloth.update(&mut self.db.borrow_mut(), &mut scene, &env, dt);
    }

    /// One fixed step of 3D and 2D physics, then the contact events to the scripts.
    fn physics_step(&self, fixed: f32) {
        let (a3, a2) = (self.physics.borrow().active(), self.physics_2d.borrow().active());
        if !a3 && !a2 {
            return;
        }
        let _p = profile!("Physics");
        let mut events = std::mem::take(&mut *self.physics_events.borrow_mut());
        events.clear();
        {
            let mut db = self.db.borrow_mut();
            let mut scene = self.scene.borrow_mut();
            if a3 {
                self.physics.borrow_mut().step_for_scripts(&mut db, &mut scene, fixed, &mut events);
            }
            if a2 {
                zengine_tilemap::update_tilemap_colliders(&db, &mut scene);
                self.physics_2d.borrow_mut().step_for_scripts(&mut scene, fixed, &mut events);
            }
        }
        if self.scripts.ready() && !events.is_empty() {
            let ev: Vec<CollisionEvent> = events.iter().map(collision_event).collect();
            self.scripts.dispatch_physics_events(&self.scene, &ev);
        }
        *self.physics_events.borrow_mut() = events;
    }
}
