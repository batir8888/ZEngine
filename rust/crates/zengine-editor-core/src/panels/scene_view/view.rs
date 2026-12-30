//! Scene view panel layout, camera navigation, terrain sculpting, icons, and orientation gizmo.

use super::*;

// ------------------------------------------------------------------ Scene view

impl EditorApp {
    pub fn draw_scene_view(&mut self) {
        let mut open = self.show.scene;
        let shown = crate::dock::dock_begin("Scene", Some(&mut open), 0);
        self.show.scene = open;
        if !shown {
            gui::end();
            self.scene_hovered = false;
            self.scene_focused = false;
            return;
        }
        self.sync_scene_visibility();
        if self.stage.active {
            self.toolkit_panel(
                "Prefab Stage Bar",
                |f, _| {
                    f.root().set_inline_style("background-color: var(--accent-tint); padding: 3px 6px");
                    f.imgui(|app: &mut EditorApp| app.draw_stage_bar(false));
                },
                None,
                30.0,
                0.0,
            );
        }
        // Options row: a UI Toolkit strip; its menus are toolkit popups.
        self.toolkit_window("Scene Toolbar", |f, app| app.build_scene_toolbar_ui(f), None, 26.0, 0.0);
        if self.views.views_uitk.snap_menu_request {
            self.open_snap_popup(gui::mouse_pos());
            self.views.views_uitk.snap_menu_request = false;
        }
        let pos = gui::cursor_screen_pos();
        let avail = gui::content_region_avail();
        if avail.x < 8.0 || avail.y < 8.0 {
            gui::end();
            return;
        }
        self.scene_shown = true;
        let (w, h) = (avail.x.floor(), avail.y.floor());
        // The target has device resolution: the UI is drawn stretched by the UI scale, the image stays sharp.
        let ratio = gui::pixel_ratio();
        let (rtw, rth) = ((avail.x * ratio.x).round().max(1.0) as u32, (avail.y * ratio.y).round().max(1.0) as u32);
        if let Some(r) = self.renderer.as_ref() {
            match self.views.scene_view.scene_rt.as_mut() {
                Some(rt) => r.resize_render_target(rt, rtw, rth),
                None => self.views.scene_view.scene_rt = Some(r.create_render_target(rtw, rth)),
            }
        }
        self.views.scene_view.scene_size = Vec2::new(w, h);
        self.views.scene_view.image_size = Vec2::new(w, h);
        self.views.scene_view.image_min = pos;
        self.scene_focused = gui::is_window_focused();
        // The view is a canvas: the rendered image, camera navigation, picking and box selection, the transform
        // handles, script Handles, orientation gizmo and labels. The overlays are elements above it.
        let mut view = std::mem::take(&mut self.views.scene_view.scene_canvas);
        view.draw("##sceneview", Vec2::new(w, h), |dl| self.scene_view_frame(dl, pos, w, h));
        self.views.scene_view.scene_canvas = view;
        gui::end();
    }

    /// The Scene view canvas' content for one frame.
    pub(super) fn scene_view_frame(&mut self, dl: &mut Canvas, pos: Vec2, w: f32, h: f32) {
        let dt = gui::io().delta_time;
        let aspect = w / h;
        let full = Vec2::new(pos.x + w, pos.y + h);
        if let Some(rt) = &self.views.scene_view.scene_rt {
            dl.add_view_image(&rt.unorm_view, pos, full, Vec2::new(0.0, 0.0), Vec2::new(1.0, 1.0), gui::WHITE);
        }
        self.update_scene_overlays_uitk(dl); // overlay panels: elements over the view
        self.scene_hovered = dl.hovered;

        // Asset drop onto the viewport. Prefabs, models and meshes are placed under the cursor (on the surface it
        // hits, else on the ground plane); other assets apply to the object under the cursor, like a Hierarchy drop.
        let drop = dl.dropped().clone();
        if drop.get("type").and_then(|t| t.as_str()) == Some("asset") {
            let path = drop.get("path").and_then(|p| p.as_str()).unwrap_or("").to_string();
            self.scene_view_asset_drop(&path, dl.mouse, pos, w, h);
        }

        // ---- camera control
        if self.scene_hovered && self.camera_drag == 0 && !self.views.scene_view.gizmo.dragging {
            if dl.clicked(1) {
                self.camera_drag = 1;
            } else if dl.clicked(2) {
                self.camera_drag = 2;
            } else if dl.clicked(0) && dl.alt {
                self.camera_drag = 3;
            }
        }
        if self.camera_drag != 0 {
            self.views.scene_view.view_anim = false; // manual navigation cancels a view alignment
            let btn = match self.camera_drag {
                1 => 1,
                2 => 2,
                _ => 0,
            };
            if !dl.down(btn) {
                self.camera_drag = 0;
                self.views.scene_view.warp_skip = 0;
            } else {
                let mut d = dl.mouse_delta;
                if self.views.scene_view.warp_skip > 0 {
                    self.views.scene_view.warp_skip -= 1;
                    d = Vec2::default(); // the jump of a cursor wrap
                }
                // Endless navigation: the cursor wraps around the view's edges while the camera is dragged.
                if !self.auto.active {
                    const EDGE: f32 = 3.0;
                    let (x0, y0, x1, y1) = (pos.x + EDGE, pos.y + EDGE, pos.x + w - EDGE, pos.y + h - EDGE);
                    let m = dl.mouse;
                    let mut t = m;
                    if m.x <= x0 {
                        t.x = x1 - 1.0;
                    } else if m.x >= x1 {
                        t.x = x0 + 1.0;
                    }
                    if m.y <= y0 {
                        t.y = y1 - 1.0;
                    } else if m.y >= y1 {
                        t.y = y0 + 1.0;
                    }
                    if (t.x != m.x || t.y != m.y) && x1 > x0 + 8.0 && y1 > y0 + 8.0 {
                        gui::warp_mouse(t);
                        self.views.scene_view.warp_skip = 2;
                    }
                }
                match self.camera_drag {
                    1 => {
                        self.cam.yaw += d.x * 0.15;
                        self.cam.pitch = (self.cam.pitch + d.y * 0.15).clamp(-89.0, 89.0);
                        let speed = self.views.overlays.cam_speed * if dl.shift { 3.0 } else { 1.0 } * dt;
                        let mut mv = Vec3::ZERO;
                        if dl.key_held(Key::W) {
                            mv += self.cam.forward();
                        }
                        if dl.key_held(Key::S) {
                            mv -= self.cam.forward();
                        }
                        if dl.key_held(Key::D) {
                            mv += self.cam.right();
                        }
                        if dl.key_held(Key::A) {
                            mv -= self.cam.right();
                        }
                        if dl.key_held(Key::E) {
                            mv += Vec3::new(0.0, 1.0, 0.0);
                        }
                        if dl.key_held(Key::Q) {
                            mv -= Vec3::new(0.0, 1.0, 0.0);
                        }
                        self.cam.position += mv * speed;
                    }
                    2 => {
                        let k = self.cam.pivot_distance.max(0.5) * 0.0016;
                        self.cam.position += self.cam.right() * (-d.x * k) + self.cam.up() * (d.y * k);
                    }
                    _ => {
                        let pivot = self.cam.pivot();
                        self.cam.yaw += d.x * 0.25;
                        self.cam.pitch = (self.cam.pitch + d.y * 0.25).clamp(-89.0, 89.0);
                        self.cam.position = pivot - self.cam.forward() * self.cam.pivot_distance;
                    }
                }
            }
        }
        if self.scene_hovered && dl.wheel != 0.0 && self.camera_drag == 0 {
            let step = dl.wheel * self.cam.pivot_distance * 0.12;
            self.cam.position += self.cam.forward() * step;
            self.cam.pivot_distance = (self.cam.pivot_distance - step).max(0.3);
        }
        // Tool and view keys (Q W E R X F H) are "Scene View" commands of the shortcut manager.

        // ---- matrices, picking, gizmo
        if self.views.scene_view.view_anim {
            let pivot = self.cam.pivot();
            let sv = &mut self.views.scene_view;
            sv.view_anim_t = (sv.view_anim_t + dt / 0.25).min(1.0);
            let t = sv.view_anim_t * sv.view_anim_t * (3.0 - 2.0 * sv.view_anim_t);
            self.cam.yaw = sv.view_from_yaw + (sv.view_to_yaw - sv.view_from_yaw) * t;
            self.cam.pitch = sv.view_from_pitch + (sv.view_to_pitch - sv.view_from_pitch) * t;
            self.cam.position = pivot - self.cam.forward() * self.cam.pivot_distance;
            if sv.view_anim_t >= 1.0 {
                sv.view_anim = false;
            }
        }
        if self.cam.mode_2d {
            // 2D mode looks straight along +Z; panning moves in the XY plane.
            self.cam.yaw = 0.0;
            self.cam.pitch = 0.0;
            self.cam.position.z = -50.0;
        }
        self.views.scene_view.view_matrix = self.cam.view();
        self.views.scene_view.proj_matrix = self.cam.projection(aspect);
        let mouse = Vec2::new(dl.mouse.x - pos.x, dl.mouse.y - pos.y);
        let (nx, ny) = (mouse.x / w * 2.0 - 1.0, 1.0 - mouse.y / h * 2.0);
        let ray =
            zengine_assets::screen_ray(&self.views.scene_view.view_matrix, &self.views.scene_view.proj_matrix, nx, ny);

        let sel = self.selected_object();
        let mut gizmo_hot = false;
        let mut sculpting = self.terrain_sculpt_frame(dl, sel, &ray);
        if !dl.down(0) {
            self.views.scene_view.terrain_stroke = false;
        }
        if !sculpting && self.tilemap_scene_tool(&ray) {
            sculpting = true; // tile painting owns the mouse
        }
        if !sculpting && self.cloth_paint_frame(dl, sel, &ray) {
            sculpting = true; // cloth pin painting owns the mouse
        }
        if sculpting {
            gizmo_hot = true;
        }
        match sel {
            Some(s) if self.tool != Tool::Hand && self.tool != Tool::Custom && self.show_gizmos && !sculpting => {
                let hovered = self.scene_hovered;
                self.update_gizmo(dl, s, &ray, hovered);
                gizmo_hot = self.views.scene_view.gizmo.hover_axis >= 0 || self.views.scene_view.gizmo.dragging;
            }
            _ => {
                let g = &mut self.views.scene_view.gizmo;
                g.hover_axis = -1;
                g.dragging = false;
                g.active_axis = -1;
            }
        }
        let icon_hit = if self.show_gizmos { self.draw_scene_icons(dl, !gizmo_hot) } else { None };
        if let Some(s) = sel
            && self.show_gizmos
            && self.tool != Tool::Hand
        {
            self.draw_gizmo(dl, s);
        }
        let view_proj = self.views.scene_view.view_matrix * self.views.scene_view.proj_matrix;
        if self.show_gizmos && self.draw_scene_handles(dl, pos, w as i32, h as i32, view_proj, gizmo_hot) {
            gizmo_hot = true; // Editor.OnSceneGUI / Handles
        }
        if !self.cam.mode_2d && self.draw_orientation_gizmo(dl, pos, w) {
            gizmo_hot = true;
        }
        // Click selects on release; dragging from empty space draws a selection rectangle.
        if self.scene_hovered && dl.clicked(0) && !dl.alt && self.camera_drag == 0 && !gizmo_hot {
            self.views.scene_view.box_armed = true;
            self.views.scene_view.box_active = false;
            self.views.scene_view.box_start = dl.mouse;
        }
        if self.views.scene_view.box_armed {
            if self.camera_drag != 0 || self.views.scene_view.gizmo.dragging {
                self.views.scene_view.box_armed = false;
                self.views.scene_view.box_active = false;
            } else if dl.down(0) {
                let bs = self.views.scene_view.box_start;
                let (dx, dy) = (dl.mouse.x - bs.x, dl.mouse.y - bs.y);
                if !self.views.scene_view.box_active && dx * dx + dy * dy > 25.0 {
                    self.views.scene_view.box_active = true;
                }
                if self.views.scene_view.box_active {
                    let a = Vec2::new(bs.x.min(dl.mouse.x), bs.y.min(dl.mouse.y));
                    let b = Vec2::new(bs.x.max(dl.mouse.x), bs.y.max(dl.mouse.y));
                    dl.push_clip_rect(pos, full);
                    dl.add_rect_filled(a, b, gui::rgba(90, 140, 230, 40), 0.0);
                    dl.add_rect(a, b, gui::rgba(120, 170, 255, 200), 0.0, 1.0);
                    dl.pop_clip_rect();
                }
            } else {
                if self.views.scene_view.box_active {
                    let bs = self.views.scene_view.box_start;
                    self.box_select(bs, dl.mouse, pos, Vec2::new(w, h), dl.shift || dl.ctrl);
                } else {
                    // Icons win over geometry.
                    let hit = icon_hit.or_else(|| self.pick_object(&ray));
                    match hit {
                        Some(id) if dl.ctrl => self.toggle_select(id),
                        Some(id) if dl.shift => {
                            if !self.is_selected(id) {
                                self.extra_selection.push(id);
                            }
                        }
                        _ => self.select(hit.unwrap_or(0)),
                    }
                }
                self.views.scene_view.box_armed = false;
                self.views.scene_view.box_active = false;
            }
        }

        // Stats label (the Statistics overlay shows more).
        let stats_overlay = self.views.overlays.overlays.iter().any(|o| o.id == "stats" && o.visible);
        if !stats_overlay {
            let s = self.renderer.as_ref().map(|r| *r.stats()).unwrap_or_default();
            let txt = format!("{} draw calls   {} tris   {} lights", s.draw_calls, s.triangles, s.lights);
            let ts = dl.calc_text_size(&txt);
            dl.add_text(Vec2::new(pos.x + w - ts.x - 8.0, pos.y + 6.0), gui::rgba(220, 220, 225, 170), &txt);
        }
    }

    /// An asset dropped on the Scene view at screen point `m` (the view's image at `pos`, `w` x `h`).
    pub(super) fn scene_view_asset_drop(&mut self, path: &str, m: Vec2, pos: Vec2, w: f32, h: f32) {
        let Some(ty) = self.db().find_by_path(path).map(|r| (r.asset_type, r.guid.to_string())) else { return };
        if !self.editing() {
            return;
        }
        let (dnx, dny) = ((m.x - pos.x) / w * 2.0 - 1.0, 1.0 - (m.y - pos.y) / h * 2.0);
        let dray = zengine_assets::screen_ray(
            &self.views.scene_view.view_matrix,
            &self.views.scene_view.proj_matrix,
            dnx,
            dny,
        );
        // Where the cursor points: the first surface, else the ground (XZ plane, XY in 2D mode), else in front of
        // the camera.
        let mut at = dray.origin + dray.dir * 10.0;
        let ground = if self.cam.mode_2d { Vec3::new(0.0, 0.0, 1.0) } else { Vec3::new(0.0, 1.0, 0.0) };
        if let Some(hit) = self.raycast_scene(&dray, &FastSet::default()) {
            at = hit.point;
        } else if let Some(t) = ray_plane(&dray, Vec3::ZERO, ground)
            && t > 0.0
        {
            at = dray.at(t);
        }
        let under = self.pick_object(&dray);
        match ty.0 {
            AssetType::Prefab | AssetType::Model | AssetType::Custom => {
                if let Some(go) = self.instantiate_prefab_asset(path, None) {
                    self.scene_mut().transform_mut(go).local_position = at;
                }
            }
            AssetType::Mesh | AssetType::Texture if ty.0 == AssetType::Mesh || under.is_none() => {
                let name = std::path::Path::new(path).file_stem().map(|s| s.to_string_lossy().into_owned());
                let go = {
                    let mut scene = self.scene_mut();
                    let go = scene.create(&name.unwrap_or_default(), None);
                    if ty.0 == AssetType::Mesh {
                        if let Some(c) = scene.add_component(go, "MeshRenderer")
                            && let Some(mr) = scene.get_as_mut::<MeshRenderer>(c)
                        {
                            mr.mesh = ty.1.clone();
                        }
                    } else if let Some(c) = scene.add_component(go, "SpriteRenderer")
                        && let Some(sr) = scene.get_as_mut::<SpriteRenderer>(c)
                    {
                        sr.sprite = ty.1.clone();
                    }
                    scene.transform_mut(go).local_position = at;
                    go
                };
                self.select(go);
                self.mark_changed("Create Object");
            }
            AssetType::Scene => self.drop_on_hierarchy_object(None, "ZENGINE_ASSET", path),
            _ => {
                if let Some(u) = under {
                    // Material, texture, audio, script, animation.
                    self.drop_on_hierarchy_object(Some(u), "ZENGINE_ASSET", path);
                    self.select(u);
                }
            }
        }
    }

    /// Terrain sculpting with the brush under the mouse (edit mode, terrain selected): true when the brush owns
    /// the mouse.
    pub(super) fn terrain_sculpt_frame(&mut self, dl: &Canvas, sel: Option<ObjectId>, ray: &Ray) -> bool {
        let Some(sel) = sel else {
            self.views.scene_view.terrain_hover_cache = None;
            return false;
        };
        let tid = self.scene().find_component::<Terrain>(sel);
        if !self.views.scene_view.terrain_sculpt
            || tid.is_none()
            || !self.scene_hovered
            || self.camera_drag != 0
            || dl.alt
            || !self.editing()
        {
            self.views.scene_view.terrain_hover_cache = None;
            return false;
        }
        let Some(tid) = tid else { return false };
        let painting = dl.down(0);
        let hit_point = if painting {
            self.views.scene_view.terrain_hover_cache = None;
            zengine_assets::raycast_terrain(&mut self.scene_mut(), sel, ray, 0.0).map(|h| h.point)
        } else {
            // Only raycast the selected terrain when the mouse, camera, or terrain actually changed.
            let mouse_bits = [dl.mouse.x.to_bits(), dl.mouse.y.to_bits()];
            let mut h = std::collections::hash_map::DefaultHasher::new();
            for v in [
                self.cam.position.x,
                self.cam.position.y,
                self.cam.position.z,
                self.cam.yaw,
                self.cam.pitch,
                self.cam.fov,
                self.cam.pivot_distance,
            ] {
                v.to_bits().hash(&mut h);
            }
            self.cam.ortho.hash(&mut h);
            let cam_sig = h.finish();
            let terrain_ver = {
                let s = self.scene();
                s.component_version(tid) ^ s.transform_version(sel).rotate_left(17)
            };
            if let Some((c_sel, c_mouse, c_cam, c_ver, c_pt)) = self.views.scene_view.terrain_hover_cache
                && c_sel == sel
                && c_mouse == mouse_bits
                && c_cam == cam_sig
                && c_ver == terrain_ver
            {
                c_pt
            } else {
                let pt = zengine_assets::raycast_terrain(&mut self.scene_mut(), sel, ray, 0.0).map(|h| h.point);
                self.views.scene_view.terrain_hover_cache = Some((sel, mouse_bits, cam_sig, terrain_ver, pt));
                pt
            }
        };
        let Some(hit_point) = hit_point else { return false };
        let local = self.scene().local_to_world(sel).inverse().transform_point(hit_point);
        let (mode, radius, strength) = (
            self.workspace.panels.terrain_mode,
            self.workspace.panels.terrain_radius,
            self.workspace.panels.terrain_strength,
        );
        let ring =
            if dl.shift && mode == 0 { Color::rgba(1.0, 0.4, 0.3, 1.0) } else { Color::rgba(0.4, 0.9, 1.0, 1.0) };
        if let Some(r) = self.renderer.as_mut() {
            r.draw_circle(
                hit_point + Vec3::new(0.0, 0.05, 0.0),
                Vec3::new(1.0, 0.0, 0.0),
                Vec3::new(0.0, 0.0, 1.0),
                radius,
                ring,
                false,
                48,
            );
        }
        if painting {
            if !self.views.scene_view.terrain_stroke {
                self.views.scene_view.terrain_stroke = true;
                self.views.scene_view.terrain_flatten_target = local.y;
            }
            let dir = if dl.shift && mode == 0 { -1.0 } else { 1.0 };
            let amount =
                if mode == 0 { strength * self.delta_time * dir } else { (strength * self.delta_time * 0.5).min(1.0) };
            let target = self.views.scene_view.terrain_flatten_target;
            if let Some(t) = self.scene_mut().get_as_mut::<Terrain>(tid) {
                t.brush(local.x, local.z, radius, amount, mode, target);
            }
            self.mark_changed("Sculpt Terrain");
        } else {
            self.views.scene_view.terrain_stroke = false;
        }
        true
    }

    /// Scene icons of cameras, lights and audio sources: flat screen-space symbols on the Scene view canvas;
    /// clicking one selects its object. Returns the object under the mouse.
    pub(super) fn draw_scene_icons(&mut self, dl: &mut Canvas, pickable: bool) -> Option<ObjectId> {
        struct Icon {
            go: ObjectId,
            p: Vec2,
            depth: f32,
            kind: i32,
            selected: bool,
            tint: Color,
        }
        let view_proj = self.views.scene_view.view_matrix * self.views.scene_view.proj_matrix;
        let o = self.views.scene_view.image_min;
        let (w, h) = (self.views.scene_view.image_size.x, self.views.scene_view.image_size.y);
        let (cam_pos, cam_fwd) = (self.cam.position, self.cam.forward());
        let cats = self.workspace.editor_scripting.gizmo_cats.clone();
        let mut icons = Vec::new();
        let mut names = HashMap::new();
        {
            let scene = self.scene();
            let mut seen_icons: zengine_core::FastSet<ObjectId> = zengine_core::FastSet::default();
            let mut push_icon = |go: ObjectId, kind: i32, tint: Color| {
                if !seen_icons.insert(go) || !scene.active_in_hierarchy(go) || !self.is_scene_visible(&scene, go) {
                    return;
                }
                let p = scene.position(go);
                let depth = (p - cam_pos).dot(cam_fwd);
                if !self.cam.ortho && depth < 0.05 {
                    return;
                }
                let n = view_proj.project(p);
                let sp = Vec2::new(o.x + (n.x * 0.5 + 0.5) * w, o.y + (0.5 - n.y * 0.5) * h);
                if sp.x < o.x - 20.0 || sp.y < o.y - 20.0 || sp.x > o.x + w + 20.0 || sp.y > o.y + h + 20.0 {
                    return;
                }
                icons.push(Icon { go, p: sp, depth, kind, selected: self.is_selected(go), tint });
                names.insert(go, scene.get(go).map(|g| g.name.clone()).unwrap_or_default());
            };
            if cats.cameras {
                for e in scene.entries::<Camera>() {
                    push_icon(e.owner, 0, Color::rgba(0.75, 0.82, 0.95, 1.0));
                }
            }
            if cats.lights {
                for e in scene.entries::<Light>() {
                    let c = e.data.color;
                    let kind = if e.data.light_type == LightType::Point as i32 {
                        2
                    } else if e.data.light_type == LightType::Spot as i32 {
                        3
                    } else {
                        1
                    };
                    push_icon(e.owner, kind, Color::rgba(0.55 + c.r * 0.45, 0.55 + c.g * 0.45, 0.45 + c.b * 0.35, 1.0));
                }
            }
            if cats.audio {
                let tint = Color::rgba(0.6, 0.78, 1.0, 1.0);
                for e in scene.entries::<AudioSource>() {
                    push_icon(e.owner, 4, tint);
                }
                for e in scene.entries::<AudioReverbZone>() {
                    push_icon(e.owner, 4, tint);
                }
            }
        }
        icons.sort_by(|a, b| b.depth.total_cmp(&a.depth)); // far first
        let mut hover = None;
        if pickable && dl.hovered && self.camera_drag == 0 {
            for ic in icons.iter().rev() {
                if (dl.mouse.x - ic.p.x).abs() <= 12.0 && (dl.mouse.y - ic.p.y).abs() <= 12.0 {
                    hover = Some(ic.go);
                    break;
                }
            }
        }
        for ic in &icons {
            let hot = Some(ic.go) == hover;
            // Far icons fade a little.
            let fade = if self.cam.ortho { 1.0 } else { (1.15 - ic.depth / 80.0).clamp(0.45, 1.0) };
            let base = if ic.selected { Color::rgba(1.0, 0.86, 0.35, 1.0) } else { ic.tint };
            let fg = col32(base, fade);
            let bg = gui::rgba(24, 25, 30, (170.0 * fade) as u32);
            let edge = if hot { gui::rgba(255, 255, 255, 230) } else { gui::rgba(10, 10, 12, (200.0 * fade) as u32) };
            let c = ic.p;
            dl.add_circle_filled(c, 11.0, bg);
            dl.add_circle(c, 11.0, edge, if hot { 1.5 } else { 1.0 });
            match ic.kind {
                0 => {
                    // Camera: body + lens.
                    dl.add_rect_filled(Vec2::new(c.x - 6.5, c.y - 4.0), Vec2::new(c.x + 2.5, c.y + 4.0), fg, 1.5);
                    dl.add_triangle_filled(
                        Vec2::new(c.x + 2.5, c.y),
                        Vec2::new(c.x + 7.0, c.y - 4.0),
                        Vec2::new(c.x + 7.0, c.y + 4.0),
                        fg,
                    );
                    dl.add_circle_filled(Vec2::new(c.x - 4.0, c.y - 5.5), 2.0, fg);
                    dl.add_circle_filled(Vec2::new(c.x + 0.5, c.y - 5.5), 2.0, fg);
                }
                1 | 3 => {
                    // Directional / spot: sun with rays.
                    dl.add_circle_filled(c, 3.6, fg);
                    for i in 0..8 {
                        let a = i as f32 / 8.0 * 2.0 * PI;
                        let d = Vec2::new(a.cos(), a.sin());
                        dl.add_line(
                            Vec2::new(c.x + d.x * 5.5, c.y + d.y * 5.5),
                            Vec2::new(c.x + d.x * 8.0, c.y + d.y * 8.0),
                            fg,
                            1.4,
                        );
                    }
                    if ic.kind == 3 {
                        dl.add_circle(c, 5.0, fg, 1.0);
                    }
                }
                2 => {
                    // Point: bulb.
                    dl.add_circle_filled(Vec2::new(c.x, c.y - 1.5), 4.8, fg);
                    dl.add_rect_filled(Vec2::new(c.x - 2.5, c.y + 3.0), Vec2::new(c.x + 2.5, c.y + 6.5), fg, 1.0);
                }
                _ => {
                    // Audio: speaker.
                    dl.add_rect_filled(Vec2::new(c.x - 6.0, c.y - 2.5), Vec2::new(c.x - 3.0, c.y + 2.5), fg, 0.0);
                    dl.add_quad_filled(
                        Vec2::new(c.x - 3.0, c.y - 2.5),
                        Vec2::new(c.x + 1.5, c.y - 6.0),
                        Vec2::new(c.x + 1.5, c.y + 6.0),
                        Vec2::new(c.x - 3.0, c.y + 2.5),
                        fg,
                    );
                    dl.add_line(Vec2::new(c.x + 4.0, c.y - 3.0), Vec2::new(c.x + 5.5, c.y), fg, 1.2);
                    dl.add_line(Vec2::new(c.x + 5.5, c.y), Vec2::new(c.x + 4.0, c.y + 3.0), fg, 1.2);
                }
            }
        }
        if let Some(h) = hover {
            dl.set_tooltip(names.get(&h).map(String::as_str).unwrap_or(""));
        }
        hover
    }

    /// Orientation gizmo (top-right corner): axis handles align the view, the centre toggles perspective /
    /// orthographic. True while the pointer is over it.
    pub(super) fn draw_orientation_gizmo(&mut self, dl: &mut Canvas, img_min: Vec2, width: f32) -> bool {
        struct Axis {
            dir: Vec3,
            color: gui::Col32,
            label: Option<&'static str>,
            p: Vec2,
            depth: f32,
        }
        let r = 32.0;
        let c = Vec2::new(img_min.x + width - r - 22.0, img_min.y + r + 40.0);
        let (right, up, fwd) = (self.cam.right(), self.cam.up(), self.cam.forward());
        let (cx, cy, cz) = (gui::rgba(226, 82, 76, 255), gui::rgba(140, 208, 74, 255), gui::rgba(74, 138, 232, 255));
        let axis = |dir: Vec3, color, label| Axis { dir, color, label, p: Vec2::default(), depth: 0.0 };
        let mut axes = [
            axis(Vec3::new(1.0, 0.0, 0.0), cx, Some("X")),
            axis(Vec3::new(-1.0, 0.0, 0.0), cx, None),
            axis(Vec3::new(0.0, 1.0, 0.0), cy, Some("Y")),
            axis(Vec3::new(0.0, -1.0, 0.0), cy, None),
            axis(Vec3::new(0.0, 0.0, 1.0), cz, Some("Z")),
            axis(Vec3::new(0.0, 0.0, -1.0), cz, None),
        ];
        for a in &mut axes {
            a.p = Vec2::new(c.x + a.dir.dot(right) * r, c.y - a.dir.dot(up) * r);
            a.depth = a.dir.dot(fwd); // > 0: points away from the viewer
        }
        let mut order = [0usize, 1, 2, 3, 4, 5];
        order.sort_by(|&a, &b| axes[b].depth.total_cmp(&axes[a].depth)); // far to near
        let m = dl.mouse;
        let dist2 = |p: Vec2| (m.x - p.x) * (m.x - p.x) + (m.y - p.y) * (m.y - p.y);
        let mut hovered = None;
        for &k in order.iter().rev() {
            // Nearest handle wins; axes along the view line overlap the centre.
            let a = &axes[k];
            let off = dist2d(a.p, c);
            if off > r * 0.3 && dist2(a.p) < 9.0 * 9.0 {
                hovered = Some(k);
                break;
            }
        }
        let proj_label = if self.cam.ortho { "Iso" } else { "Persp" };
        let ls = dl.calc_text_size(proj_label);
        let lp = Vec2::new(c.x - ls.x * 0.5, c.y + r + 12.0);
        let over_label = m.x >= lp.x - 4.0 && m.x <= lp.x + ls.x + 4.0 && m.y >= lp.y - 2.0 && m.y <= lp.y + ls.y + 2.0;
        let over_center = hovered.is_none() && dist2(c) < 10.0 * 10.0;
        let over = dl.hovered && (dist2(c) < (r + 12.0) * (r + 12.0) || over_label);

        dl.add_circle_filled(c, r + 12.0, gui::rgba(30, 31, 36, if over { 200 } else { 150 }));
        for &k in &order {
            let a = &axes[k];
            let hot = over && hovered == Some(k);
            if let Some(label) = a.label {
                dl.add_line(c, a.p, a.color, 2.0);
                dl.add_circle_filled(a.p, 8.5, a.color);
                let ts = dl.calc_text_size(label);
                dl.add_text(Vec2::new(a.p.x - ts.x * 0.5, a.p.y - ts.y * 0.5), gui::rgba(20, 20, 24, 255), label);
            } else {
                let faded = (a.color & 0x00FF_FFFF) | (110u32 << 24);
                dl.add_circle_filled(a.p, 6.5, faded);
            }
            if hot {
                dl.add_circle(a.p, 10.0, gui::rgba(255, 255, 255, 230), 1.5);
            }
        }
        let center_col =
            if over && over_center { gui::rgba(255, 255, 255, 255) } else { gui::rgba(205, 205, 212, 230) };
        let (ca, cb) = (Vec2::new(c.x - 5.0, c.y - 5.0), Vec2::new(c.x + 5.0, c.y + 5.0));
        if self.cam.ortho {
            dl.add_rect(ca, cb, center_col, 1.0, 2.0);
        } else {
            dl.add_rect_filled(ca, cb, center_col, 1.0);
        }
        dl.add_rect_filled(
            Vec2::new(lp.x - 4.0, lp.y - 1.0),
            Vec2::new(lp.x + ls.x + 4.0, lp.y + ls.y + 1.0),
            gui::rgba(30, 31, 36, 170),
            3.0,
        );
        let label_col = if over && over_label { gui::rgba(255, 255, 255, 255) } else { gui::rgba(215, 215, 222, 200) };
        dl.add_text(lp, label_col, proj_label);

        if over && dl.clicked(0) && !dl.alt {
            if let Some(k) = hovered {
                self.align_scene_view(-axes[k].dir); // look from the clicked axis towards the pivot
            } else if over_center || over_label {
                self.cam.ortho.toggle();
            }
        }
        if over && let Some(k) = hovered {
            const NAMES: [&str; 6] = ["Right", "Left", "Top", "Bottom", "Front", "Back"];
            dl.set_tooltip(&format!("{} view", NAMES[k]));
        }
        over
    }
}
