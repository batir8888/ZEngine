//! Scene and Game view render scheduling, overlay building, and dirty signatures.

use super::*;

// ------------------------------------------------------------------ rendering

impl EditorApp {
    /// World lines of the Scene view (C++ `BuildSceneOverlays`): debug lines, nav mesh, ground grid, script
    /// gizmos, camera frustums, light directions and ranges, the selection's colliders, audio ranges and local
    /// volumes, the physics debugger, selection bounds.
    pub fn build_scene_overlays(&mut self) {
        self.draw_nav_mesh_overlay();
        let Some(mut r) = self.renderer.take() else { return };
        self.build_scene_overlays_with(&mut r);
        self.renderer = Some(r);
    }

    pub(super) fn build_scene_overlays_with(&mut self, r: &mut Renderer) {
        let e = self.engine.clone();
        let cam_pos = self.cam.position;
        for l in e.debug_lines().iter() {
            r.draw_line(l.a, l.b, l.color, true);
        }
        // Ground grid (fades with distance).
        if self.show_grid && self.grid_opacity > 0.0 {
            let k = self.grid_opacity.clamp(0.0, 1.0);
            let dist = cam_pos.y.abs() + 5.0;
            let step = if dist > 40.0 {
                10.0
            } else if dist > 14.0 {
                5.0
            } else {
                1.0
            };
            let n = 40;
            let (cx, cz) = ((cam_pos.x / step).round() * step, (cam_pos.z / step).round() * step);
            let extent = n as f32 * step;
            for i in -n..=n {
                let (x, z) = (cx + i as f32 * step, cz + i as f32 * step);
                let fade = (1.0 - (i as f32).abs() / n as f32) * k;
                let mut c_x = Color::rgba(0.5, 0.5, 0.52, 0.28 * fade);
                let mut c_z = c_x;
                if ((x / step).round() as i64) % 10 == 0 {
                    c_x.a = 0.45 * fade;
                }
                if ((z / step).round() as i64) % 10 == 0 {
                    c_z.a = 0.45 * fade;
                }
                if x.abs() < 1e-3 {
                    c_x = Color::rgba(0.3, 0.5, 0.95, 0.8 * fade); // Z axis (blue)
                }
                if z.abs() < 1e-3 {
                    c_z = Color::rgba(0.92, 0.3, 0.28, 0.8 * fade); // X axis (red)
                }
                r.draw_line(Vec3::new(x, 0.0, cz - extent), Vec3::new(x, 0.0, cz + extent), c_x, true);
                r.draw_line(Vec3::new(cx - extent, 0.0, z), Vec3::new(cx + extent, 0.0, z), c_z, true);
            }
        }
        if !self.show_gizmos {
            return;
        }
        for l in e.gizmo_lines().iter() {
            r.draw_line(l.a, l.b, l.color, true); // OnDrawGizmos...
        }
        let cats = self.workspace.editor_scripting.gizmo_cats.clone();
        // Cameras and lights (dense component columns instead of scanning every object in the scene).
        {
            let scene = self.scene();
            if cats.cameras {
                for entry in scene.entries::<Camera>() {
                    let go = entry.owner;
                    if !scene.active_in_hierarchy(go) || !self.is_scene_visible(&scene, go) {
                        continue;
                    }
                    let selected = self.is_selected(go);
                    let p = scene.position(go);
                    let rot = scene.rotation(go);
                    let cam = &entry.data;
                    let c = if selected { Color::rgba(1.0, 0.85, 0.3, 1.0) } else { Color::rgba(0.65, 0.75, 0.9, 0.9) };
                    let len = if selected { 2.0 } else { 1.2 };
                    let hh = (cam.field_of_view * 0.5 * DEG2RAD).tan() * len;
                    let hw = hh * (16.0 / 9.0);
                    let f = p + rot.rotate(Vec3::new(0.0, 0.0, len));
                    let (rt, up) = (rot.rotate(Vec3::new(1.0, 0.0, 0.0)), rot.rotate(Vec3::new(0.0, 1.0, 0.0)));
                    let cs =
                        [f + rt * hw + up * hh, f - rt * hw + up * hh, f - rt * hw - up * hh, f + rt * hw - up * hh];
                    for q in cs {
                        r.draw_line(p, q, c, true);
                    }
                    for k in 0..4 {
                        r.draw_line(cs[k], cs[(k + 1) % 4], c, true);
                    }
                }
            }
            if cats.lights {
                for entry in scene.entries::<Light>() {
                    let go = entry.owner;
                    if !scene.active_in_hierarchy(go) || !self.is_scene_visible(&scene, go) {
                        continue;
                    }
                    let selected = self.is_selected(go);
                    let p = scene.position(go);
                    let s = self.gizmo_size(p) * 0.12;
                    let rot = scene.rotation(go);
                    let l = &entry.data;
                    let c = if selected { Color::rgba(1.0, 0.9, 0.3, 1.0) } else { Color::rgba(0.95, 0.85, 0.45, 0.9) };
                    // (the sun / bulb icon is drawn on the Scene view canvas, draw_scene_icons)
                    if l.light_type != LightType::Point as i32 {
                        let dir = rot.rotate(Vec3::new(0.0, 0.0, 1.0));
                        r.draw_line(p, p + dir * (s * 8.0), c, false);
                        r.draw_arrow_head(p + dir * (s * 8.0), dir, s * 2.0, s * 0.7, c, false);
                    }
                    if l.light_type == LightType::Rectangle as i32 || l.light_type == LightType::Disc as i32 {
                        // The light's shape (it lights along its forward axis).
                        let (rt, up) = (rot.rotate(Vec3::new(1.0, 0.0, 0.0)), rot.rotate(Vec3::new(0.0, 1.0, 0.0)));
                        if l.light_type == LightType::Rectangle as i32 {
                            let (hw, hh) = (l.area_size.x * 0.5, l.area_size.y * 0.5);
                            let cs = [
                                p + rt * hw + up * hh,
                                p - rt * hw + up * hh,
                                p - rt * hw - up * hh,
                                p + rt * hw - up * hh,
                            ];
                            for k in 0..4 {
                                r.draw_line(cs[k], cs[(k + 1) % 4], c, true);
                            }
                        } else {
                            r.draw_circle(p, rt, up, l.area_size.x, c, true, 48);
                        }
                    }
                    if selected && l.light_type != LightType::Directional as i32 {
                        draw_sphere(r, p, l.range, Color::rgba(c.r, c.g, c.b, 0.55), 48);
                    }
                }
            }
        }
        // Colliders, audio ranges and local volumes of the selected object.
        if let Some(sel) = self.selected_object() {
            let skip_colliders = !cats.colliders || self.views.scene_view.phys_debug.colliders; // the debugger draws them
            let comps: Vec<ObjectId> = self.scene().get(sel).map(|g| g.components().to_vec()).unwrap_or_default();
            let gc = Color::rgba(0.35, 0.95, 0.45, 1.0);
            for cid in comps {
                let is_mesh =
                    self.scene().component(cid).is_some_and(|e| e.data.downcast_ref::<MeshCollider>().is_some());
                if is_mesh {
                    continue; // (the C++ Scene view drew no gizmo for mesh colliders of the selection)
                }
                let scene = self.scene();
                let (world, pos, ls) = (scene.local_to_world(sel), scene.position(sel), scene.lossy_scale(sel));
                let Some(e) = scene.component(cid) else { continue };
                let c = &e.data;
                if cats.audio {
                    if let Some(a) = c.downcast_ref::<AudioSource>().filter(|a| a.spatial_blend > 0.0) {
                        draw_sphere(r, pos, a.min_distance, Color::rgba(0.45, 0.7, 1.0, 0.8), 48);
                        draw_sphere(r, pos, a.max_distance, Color::rgba(0.45, 0.7, 1.0, 0.4), 48);
                    } else if let Some(rz) = c.downcast_ref::<AudioReverbZone>() {
                        draw_sphere(r, pos, rz.min_distance, Color::rgba(0.8, 0.55, 1.0, 0.8), 48);
                        draw_sphere(r, pos, rz.max_distance, Color::rgba(0.8, 0.55, 1.0, 0.4), 48);
                    }
                }
                if let Some(l) = c.downcast_ref::<Light2D>().filter(|l| l.light_type == 1) {
                    // 2D freeform light: its polygon in the sprites' plane.
                    let pts: Vec<Vec3> =
                        l.points().iter().map(|p| world.transform_point(Vec3::new(p[0], p[1], 0.0))).collect();
                    let lc = Color::rgba(1.0, 0.92, 0.45, 0.9);
                    for (i, a) in pts.iter().enumerate() {
                        r.draw_line(*a, pts[(i + 1) % pts.len()], lc, false);
                    }
                }
                if let Some(l) = c.downcast_ref::<Light2D>().filter(|l| l.light_type == 3) {
                    // 2D point light: inner and outer radius in the sprites' plane, and the cone's edges.
                    let lc = Color::rgba(1.0, 0.92, 0.45, 0.9);
                    r.draw_circle(pos, Vec3::RIGHT, Vec3::UP, l.outer_radius, lc, false, 48);
                    if l.inner_radius > 0.0 {
                        r.draw_circle(
                            pos,
                            Vec3::RIGHT,
                            Vec3::UP,
                            l.inner_radius,
                            Color::rgba(1.0, 0.92, 0.45, 0.45),
                            false,
                            48,
                        );
                    }
                    if l.outer_angle < 359.9 {
                        let up = world.transform_point(Vec3::UP) - world.transform_point(Vec3::ZERO);
                        let base = up.y.atan2(up.x);
                        for a in [-0.5, 0.5] {
                            let t = base + (l.outer_angle * a).to_radians();
                            let edge = Vec3::new(t.cos(), t.sin(), 0.0) * l.outer_radius;
                            r.draw_line(pos, pos + edge, lc, false);
                        }
                    }
                }
                if let Some(rp) = c.downcast_ref::<ReflectionProbe>() {
                    // Reflection probe box (world axes) and its blend distance.
                    let (center, half) = (pos + rp.center, rp.size * 0.5);
                    let pc = Color::rgba(1.0, 0.85, 0.35, 0.9);
                    r.draw_box(&Aabb { min: center - half, max: center + half }, pc, true);
                    if rp.blend_distance > 0.0 {
                        let inner =
                            (half - Vec3::new(rp.blend_distance, rp.blend_distance, rp.blend_distance)).max(Vec3::ZERO);
                        r.draw_box(
                            &Aabb { min: center - inner, max: center + inner },
                            Color::rgba(1.0, 0.85, 0.35, 0.35),
                            true,
                        );
                    }
                    draw_sphere(r, pos, 0.25, pc, 24);
                }
                if let Some(vol) = c.downcast_ref::<Volume>().filter(|v| !v.is_global) {
                    // Local post-processing volume.
                    r.draw_oriented_box(&world, Vec3::ZERO, vol.size * 0.5, Color::rgba(0.4, 0.85, 1.0, 0.9), true);
                    if vol.blend_distance > 0.0 {
                        let bd = vol.blend_distance;
                        let pad =
                            Vec3::new(bd / ls.x.abs().max(1e-4), bd / ls.y.abs().max(1e-4), bd / ls.z.abs().max(1e-4));
                        r.draw_oriented_box(
                            &world,
                            Vec3::ZERO,
                            vol.size * 0.5 + pad,
                            Color::rgba(0.4, 0.85, 1.0, 0.35),
                            true,
                        );
                    }
                }
                if skip_colliders || draw_collider_2d(r, &world, ls, c, gc) {
                    continue;
                }
                if let Some(b) = c.downcast_ref::<BoxCollider>() {
                    r.draw_oriented_box(&world, b.base.center, b.size * 0.5, gc, true);
                } else if let Some(s) = c.downcast_ref::<SphereCollider>() {
                    let center = world.transform_point(s.base.center);
                    draw_sphere(r, center, s.radius * ls.x.abs().max(ls.y.abs()).max(ls.z.abs()), gc, 32);
                } else if let Some(cp) = c.downcast_ref::<CapsuleCollider>() {
                    let rad = cp.radius * ls.x.abs().max(ls.z.abs());
                    let half = (cp.height * ls.y.abs() * 0.5 - rad).max(0.0);
                    draw_capsule(r, world.transform_point(cp.base.center), rad, half, gc);
                }
            }
        }
        if let Some(sel) = self.selected_object() {
            self.draw_cloth_gizmos(r, sel, cats.colliders);
        }
        let pd = self.views.scene_view.phys_debug;
        if pd.colliders || pd.contacts {
            self.draw_physics_debug(r);
        }
        // Selection bounds.
        if let Some(sel) = self.selected_object() {
            if let Some(b) = self.hierarchy_bounds(sel) {
                r.draw_box(&b, Color::rgba(1.0, 0.62, 0.15, 1.0), false);
            }
            for id in self.extra_selection.clone() {
                if self.scene().is_alive(id)
                    && let Some(b) = self.hierarchy_bounds(id)
                {
                    r.draw_box(&b, Color::rgba(1.0, 0.78, 0.45, 1.0), false);
                }
            }
        }
    }

    /// Common visual state signature shared by Scene and Game views in Edit Mode (scene + assets + lighting + settings).
    pub(super) fn edit_view_common_hash(&self, h: &mut std::collections::hash_map::DefaultHasher) {
        let scene = self.scene();
        let db = self.db();
        scene.uid().hash(h);
        scene.content_version().hash(h);
        scene.structure_version().hash(h);
        scene.active_version().hash(h);
        scene.meta_version().hash(h);
        scene.instances_version().hash(h);
        let env = &scene.settings;
        env.ambient_intensity.to_bits().hash(h);
        env.environment.hash(h);
        env.light_falloff.hash(h);
        for c in [
            env.ambient.r,
            env.ambient.g,
            env.ambient.b,
            env.sky_top.r,
            env.sky_top.g,
            env.sky_top.b,
            env.sky_horizon.r,
            env.sky_horizon.g,
            env.sky_horizon.b,
            env.sky_ground.r,
            env.sky_ground.g,
            env.sky_ground.b,
            env.fog_density,
            env.fog_start,
            env.fog_end,
            env.fog_height_falloff,
            env.fog_base_height,
            env.fog_scatter_intensity,
            env.fog_scatter_exponent,
            env.fog_color.r,
            env.fog_color.g,
            env.fog_color.b,
            env.sky_exposure,
        ] {
            c.to_bits().hash(h);
        }
        env.fog_mode.hash(h);
        env.sky_texture.hash(h);
        env.lighting_data.hash(h);
        db.version().hash(h);
        db.resolve_epoch().hash(h);
        db.cache_generation().hash(h);
        zengine_ui::font::FontLibrary::generation().hash(h);
        let s = self.engine.settings();
        s.shadow_cascades.hash(h);
        s.shadow_distance.to_bits().hash(h);
        s.auto_lighting.hash(h);
        if let Some((a, b)) = s.temporal_upscale() {
            [a.to_bits(), b.to_bits()].hash(h);
        } else {
            0u8.hash(h);
        }
        s.transparency_sort_mode.hash(h);
        for a in [s.transparency_sort_axis.x, s.transparency_sort_axis.y, s.transparency_sort_axis.z] {
            a.to_bits().hash(h);
        }
        self.engine.debug_lines().len().hash(h);
        self.engine.gizmo_lines().len().hash(h);
    }

    /// True when Edit-mode viewports cannot safely reuse the previous render target image.
    pub(super) fn edit_view_must_render(&self) -> bool {
        !self.editing()
            || !self.args.bench.as_os_str().is_empty()
            || self.auto.active
            || self.tools.frame_debugger.enabled
            || !self.args.screenshot.as_os_str().is_empty()
            || !self.auto.pending_shot.as_os_str().is_empty()
            || !self.engine.screenshot_requests.borrow().is_empty()
            || !self.engine.camera_render_requests.borrow().is_empty()
            || self.particle_preview_live
            || self.graphs.animation_editor.preview
            || self.graphs.timeline_window.preview
            || self.views.scene_view.phys_debug.colliders
            || self.views.scene_view.phys_debug.contacts
            || self.db().has_pending_background_loads()
            || !self.engine.debug_lines().is_empty()
            || !self.engine.gizmo_lines().is_empty()
    }

    // Scene view keeps its own visualization settings, but shares geometry with game cameras.
    pub(super) fn view_geometry_mode(&self) -> zengine_render::GeometryMode {
        let asset = self.engine.active_pipeline_asset();
        self.engine.settings().effective_render_config(asset.as_deref()).geometry_mode
    }

    pub(super) fn game_view_signature(&self, rt: &RenderTarget) -> u64 {
        let mut h = std::collections::hash_map::DefaultHasher::new();
        self.edit_view_common_hash(&mut h);
        self.view_geometry_mode().hash(&mut h);
        rt.width.hash(&mut h);
        rt.height.hash(&mut h);
        rt.unorm_view.id.hash(&mut h);
        self.views.scene_view.game_display.hash(&mut h);
        self.views.scene_view.game_gizmos.hash(&mut h);
        let ui = self.engine.ui().borrow();
        (ui.hovered(), ui.pressed(), ui.selected()).hash(&mut h);
        h.finish()
    }

    pub(super) fn scene_view_signature(&self, rt: &RenderTarget, queued_lines: usize) -> u64 {
        let mut h = std::collections::hash_map::DefaultHasher::new();
        self.edit_view_common_hash(&mut h);
        self.view_geometry_mode().hash(&mut h);
        rt.width.hash(&mut h);
        rt.height.hash(&mut h);
        rt.unorm_view.id.hash(&mut h);
        for v in [
            self.cam.position.x,
            self.cam.position.y,
            self.cam.position.z,
            self.cam.yaw,
            self.cam.pitch,
            self.cam.fov,
            self.cam.pivot_distance,
            self.grid_opacity,
        ] {
            v.to_bits().hash(&mut h);
        }
        (
            self.cam.ortho,
            self.cam.mode_2d,
            self.draw_mode,
            self.scene_fx.skybox,
            self.scene_fx.lighting,
            self.scene_fx.fog,
            self.scene_fx.particles,
            self.scene_fx.antialiasing,
            self.scene_fx.post,
            self.show_grid,
            self.show_gizmos,
        )
            .hash(&mut h);
        (
            self.layer_hidden,
            self.scene_hidden.len(),
            self.selected,
            self.extra_selection.len(),
            self.tool,
            self.views.scene_view.gizmo.hover_axis,
            self.views.scene_view.gizmo.hover_kind,
            self.views.scene_view.gizmo.active_axis,
            self.views.scene_view.gizmo.active_kind,
            self.views.scene_view.gizmo.dragging,
            self.views.scene_view.gizmo.vertex_marker,
        )
            .hash(&mut h);
        (
            self.views.scene_view.terrain_sculpt,
            self.views.scene_view.cloth_paint,
            self.workspace.editor_scripting.gizmo_cats.cameras,
            self.workspace.editor_scripting.gizmo_cats.lights,
            self.workspace.editor_scripting.gizmo_cats.colliders,
            self.workspace.editor_scripting.gizmo_cats.audio,
            self.workspace.editor_scripting.gizmo_cats.scripts,
            self.views.navigation_window.show_nav_mesh,
            self.views.navigation_window.show_nav_paths,
            queued_lines,
        )
            .hash(&mut h);
        for &id in &self.extra_selection {
            id.hash(&mut h);
        }
        let mut hidden_xor = 0u64;
        for &id in &self.scene_hidden {
            hidden_xor ^= (id as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15);
        }
        hidden_xor.hash(&mut h);
        if let Some((go, _, _, _, pt)) = self.views.scene_view.terrain_hover_cache {
            go.hash(&mut h);
            if let Some(p) = pt {
                [p.x.to_bits(), p.y.to_bits(), p.z.to_bits()].hash(&mut h);
            }
        }
        h.finish()
    }

    /// Renders the Scene and Game views that were shown this frame into their targets (the Game view first: its
    /// debug lines and, with its Gizmos toggle, script gizmos; lines the Scene view's tools queued during the UI
    /// pass are kept aside for the Scene view). A view whose tab is behind another one is not rendered.
    pub fn render_views(&mut self) {
        self.db().poll_background_loads();
        let must_render = self.edit_view_must_render();
        let Some(mut r) = self.renderer.take() else { return };
        let e = self.engine.clone();
        if (self.show.game || self.game_maximized())
            && self.game_shown
            && self.views.scene_view.game_render
            && let Some(mut rt) = self.views.scene_view.game_rt.take()
        {
            let sig = self.game_view_signature(&rt);
            if must_render || self.views.scene_view.game_render_sig != Some(sig) {
                r.stash_lines();
                for l in e.debug_lines().iter() {
                    r.draw_line(l.a, l.b, l.color, true);
                }
                if self.views.scene_view.game_gizmos {
                    for l in e.gizmo_lines().iter() {
                        r.draw_line(l.a, l.b, l.color, true);
                    }
                }
                let mut base = self.view_params_base();
                base.draw_debug_lines = true;
                base.temporal_upscale = e.settings().temporal_upscale();
                // The scene's cameras: render texture cameras, then those of the shown display by depth.
                let passes =
                    zengine_engine::camera_passes(&e, rt.width, rt.height, self.views.scene_view.game_display, &base);
                // The Frame Debugger records the Game view (all of its cameras).
                r.set_frame_capture(self.tools.frame_debugger.enabled, self.tools.frame_debugger.selected);
                if !zengine_engine::draw_camera_passes(&mut r, &e, &passes, &mut rt) {
                    let aspect = rt.width as f32 / rt.height.max(1) as f32;
                    let vp = ViewParams {
                        view: Mat4::look_at_lh(Vec3::new(0.0, 2.0, -6.0), Vec3::ZERO, Vec3::new(0.0, 1.0, 0.0)),
                        proj: Mat4::perspective_fov_lh(60.0 * DEG2RAD, aspect, 0.1, 500.0),
                        camera_pos: Vec3::new(0.0, 2.0, -6.0),
                        clear_color: Color::rgba(0.1, 0.1, 0.1, 1.0),
                        use_skybox: false,
                        ..base
                    };
                    r.render_scene(&mut e.db().borrow_mut(), &mut e.scene().borrow_mut(), &vp, &mut rt);
                }
                let mut ui = UiDrawData::default();
                e.build_ui(rt.width as i32, rt.height as i32, &mut ui);
                r.draw_ui(&ui, &rt);
                r.set_frame_capture(false, -1);
                r.restore_lines();
                // ScreenCapture.CaptureScreenshot: the Game view frame (requests wait while the Game view is hidden).
                let shots = e.take_screenshot_requests();
                if !shots.is_empty()
                    && let Some(px) = r.readback_rgba(&rt)
                {
                    zengine_engine::Engine::save_screenshots(&shots, rt.width, rt.height, &px);
                }
                self.views.scene_view.game_render_sig = (!must_render).then_some(sig);
                self.views.scene_view.game_render_count += 1;
            }
            self.views.scene_view.game_rt = Some(rt);
        }

        if self.show.scene && self.scene_shown && !self.game_maximized() && !self.safe_mode {
            let queued_lines = r.queued_line_count();
            let scene_must = must_render
                || self.views.scene_view.view_anim
                || self.camera_drag != 0
                || self.views.scene_view.gizmo.dragging;
            let skip_scene = !scene_must
                && self.views.scene_view.scene_rt.as_ref().is_some_and(|rt| {
                    let sig = self.scene_view_signature(rt, queued_lines);
                    self.views.scene_view.scene_render_sig == Some(sig)
                });
            if skip_scene {
                // Drop lines queued by Scene view tools during the skipped frame so they do not accumulate.
                r.clear_lines();
            } else {
                let sig = self.views.scene_view.scene_rt.as_ref().map(|rt| self.scene_view_signature(rt, queued_lines));
                self.renderer = Some(r);
                self.build_scene_overlays();
                let Some(rr) = self.renderer.take() else { return };
                r = rr;
                if let Some(mut rt) = self.views.scene_view.scene_rt.take() {
                    let aspect = rt.width as f32 / rt.height.max(1) as f32;
                    let hidden = std::mem::take(&mut self.scene_hidden);
                    {
                        let mut vp = self.view_params_base();
                        vp.view = self.cam.view();
                        vp.proj = self.cam.projection(aspect);
                        vp.camera_pos = self.cam.position;
                        vp.occlusion_culling = false; // the Scene view shows everything
                        vp.clear_color = Color::rgba(0.18, 0.2, 0.24, 1.0);
                        vp.draw_mode = draw_mode_of(self.draw_mode);
                        let overdraw = self.draw_mode == DrawMode::Overdraw as i32;
                        vp.use_skybox = self.scene_fx.skybox && !overdraw;
                        if overdraw {
                            vp.clear_color = Color::rgba(0.0, 0.0, 0.0, 1.0);
                        }
                        vp.hidden = if hidden.is_empty() { None } else { Some(&hidden) };
                        vp.culling_mask = !self.layer_hidden as i32;
                        // Toolbar switches: scene lights or a light from behind the camera, fog, particles,
                        // post-processing.
                        vp.scene_lighting = self.scene_fx.lighting;
                        vp.default_light_dir =
                            (self.cam.forward() + Vec3::new(0.0, -0.6, 0.0) + self.cam.right() * 0.3).normalize();
                        vp.fog = self.scene_fx.fog;
                        vp.particles = self.scene_fx.particles;
                        vp.antialiasing =
                            if self.scene_fx.antialiasing { Antialiasing::Fxaa } else { Antialiasing::Off };
                        if self.scene_fx.post && self.draw_mode == DrawMode::Shaded as i32 {
                            let scene = e.scene().borrow();
                            let mut main: Option<(ObjectId, i32, bool)> = None;
                            for &c in scene.view::<Camera>().iter() {
                                let Some(go) = scene.component_owner(c) else { continue };
                                let Some(ce) = scene.component(c) else { continue };
                                let Some(cam) = ce.data.downcast_ref::<Camera>() else { continue };
                                if ce.enabled && scene.active_in_hierarchy(go) && main.is_none_or(|m| cam.depth < m.1) {
                                    main = Some((go, cam.depth, cam.orthographic));
                                }
                            }
                            // A 2D scene looks here as its camera shows it.
                            vp.auto_lighting &= !main.is_some_and(|m| m.2);
                            vp.gi_view = u64::MAX;
                            vp.post = resolve_camera_post(&scene, main.map(|m| m.0), vp.camera_pos, vp.auto_lighting);
                        } else {
                            vp.auto_lighting = false;
                        }
                        r.render_scene(&mut e.db().borrow_mut(), &mut e.scene().borrow_mut(), &vp, &mut rt);
                    }
                    self.scene_hidden = hidden;
                    self.views.scene_view.scene_rt = Some(rt);
                    self.views.scene_view.scene_render_sig = (!scene_must).then_some(sig).flatten();
                    self.views.scene_view.scene_render_count += 1;
                }
            }
        }
        self.renderer = Some(r);
    }

    /// View parameters from the project settings (shadows, sorting layers, `_Time`).
    pub(super) fn view_params_base(&self) -> ViewParams<'static> {
        let geometry_mode = self.view_geometry_mode();
        let settings = self.engine.settings();
        ViewParams {
            config: zengine_render::RenderConfig { geometry_mode, ..Default::default() },
            time: if self.editing() { gui::get_time() as f32 } else { self.engine.time.get() as f32 },
            shadow_cascades: settings.shadow_cascades,
            shadow_distance: settings.shadow_distance,
            auto_lighting: settings.auto_lighting,
            sorting_layers: self.engine.sorting_layers_arc(),
            transparency_sort_mode: settings.transparency_sort_mode,
            transparency_sort_axis: settings.transparency_sort_axis,
            ..Default::default()
        }
    }

    /// GameObject > 3D Object > Terrain turns sculpting on.
    pub fn terrain_sculpt_requested(&mut self) {
        self.views.scene_view.terrain_sculpt = true;
    }

    /// Automation: "physics-debug" (debugger with colliders and contacts), "align-view:x y z" (orientation gizmo),
    /// "box-select:x0 y0 x1 y1" (Scene view image pixels), "toggle-visibility", "game-view-size:`<index>`".
    pub fn scene_view_test_command(&mut self, c: &str) -> bool {
        if c == "physics-debug" {
            self.show.physics_debugger = true;
            self.views.scene_view.phys_debug.colliders = true;
            self.views.scene_view.phys_debug.contacts = true;
            return true;
        }
        if c == "toggle-visibility" {
            self.toggle_selection_visibility();
            return true;
        }
        let nums = |s: &str| -> Vec<f32> { s.split_whitespace().filter_map(|x| x.parse().ok()).collect() };
        if let Some(v) = c.strip_prefix("align-view:") {
            let v = nums(v);
            if v.len() == 3 {
                self.align_scene_view(Vec3::new(v[0], v[1], v[2]));
            }
            return true;
        }
        if let Some(v) = c.strip_prefix("box-select:") {
            let v = nums(v);
            if v.len() == 4 {
                let (o, s) = (self.views.scene_view.image_min, self.views.scene_view.image_size);
                self.box_select(Vec2::new(o.x + v[0], o.y + v[1]), Vec2::new(o.x + v[2], o.y + v[3]), o, s, false);
            }
            return true;
        }
        false
    }
}

pub(super) fn draw_mode_of(m: i32) -> DrawMode {
    match m {
        1 => DrawMode::Wireframe,
        2 => DrawMode::ShadedWireframe,
        3 => DrawMode::Unlit,
        4 => DrawMode::LightingOnly,
        5 => DrawMode::Normals,
        6 => DrawMode::UvChecker,
        7 => DrawMode::Overdraw,
        8 => DrawMode::Mipmaps,
        _ => DrawMode::Shaded,
    }
}
