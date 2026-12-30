//! Scene view transform tool gizmos (move, rotate, scale, rect, free, vertex).

use super::*;

// ------------------------------------------------------------------ transform handles

impl EditorApp {
    pub(super) fn record_group_start(&mut self) {
        let objs = self.selected_objects();
        let e = self.engine.clone();
        let scene = e.scene().borrow();
        self.views.scene_view.group_start = objs
            .into_iter()
            .map(|g| GroupStart {
                id: g,
                pos: scene.position(g),
                rot: scene.rotation(g),
                scale: scene.transform(g).local_scale,
            })
            .collect();
    }

    pub(super) fn apply_to_group(&mut self, delta: Vec3) {
        let mut scene = self.scene_mut();
        for gs in &self.views.scene_view.group_start {
            if scene.is_alive(gs.id) {
                scene.set_position(gs.id, gs.pos + delta);
            }
        }
    }

    /// Hover, press and drag of the transform handles (C++ `UpdateGizmo`; `io`: the Scene view canvas, `ray`: the
    /// mouse ray).
    pub(super) fn update_gizmo(&mut self, io: &Canvas, go: ObjectId, ray: &Ray, hovered: bool) {
        let pos = self.handle_position(go);
        let size = self.gizmo_size(pos);
        let view = self.views.scene_view.view_matrix;
        let view_proj = view * self.views.scene_view.proj_matrix;
        let (w, h) = (self.views.scene_view.image_size.x, self.views.scene_view.image_size.y);
        let to_screen = |p: Vec3| {
            let n = view_proj.project(p);
            Vec2::new((n.x * 0.5 + 0.5) * w, (1.0 - (n.y * 0.5 + 0.5)) * h)
        };
        let in_front = |p: Vec3| view.transform_point(p).z > 0.01;
        let img = self.views.scene_view.image_min;
        let mouse = Vec2::new(io.mouse.x - img.x, io.mouse.y - img.y);
        let transform_tool = self.tool == Tool::Transform;
        let ring_r = if transform_tool { size * 1.4 } else { size * 0.9 };
        let scale_at = if transform_tool { size * 0.55 } else { size };

        if !self.views.scene_view.gizmo.dragging {
            {
                let g = &mut self.views.scene_view.gizmo;
                g.hover_axis = -1;
                g.hover_kind = -1;
                g.vertex_marker = false;
            }
            if !hovered || self.camera_drag != 0 || io.alt {
                return;
            }
            // Vertex snapping: hold V, grab the selection's vertex nearest to the mouse.
            if io.key_held(Key::V) && (self.tool_has(K_MOVE) || self.tool_has(K_RECT_MOVE)) {
                if let Some(v) = self.nearest_vertex(Some(go), mouse, 60.0) {
                    let g = &mut self.views.scene_view.gizmo;
                    g.vertex_marker = true;
                    g.vertex_pos = v;
                    g.hover_kind = K_VERTEX;
                    if io.clicked(0) {
                        g.dragging = true;
                        g.active_kind = K_VERTEX;
                        g.start_pos = pos;
                        g.grab_offset = v - pos;
                        g.drag_offset = Vec3::ZERO;
                        self.record_group_start();
                    }
                }
                return;
            }
            let mut best = 1e30f32;
            let mut hover = (-1, -1);
            let mut consider = |kind: i32, axis: i32, d: f32, limit: f32| {
                if d < limit && d < best {
                    best = d;
                    hover = (kind, axis);
                }
            };
            if in_front(pos) {
                let sp = to_screen(pos);
                if self.tool_has(K_SCALE_ALL) {
                    consider(K_SCALE_ALL, 3, dist2d(mouse, sp), 9.0);
                } else if self.tool_has(K_FREE) {
                    consider(K_FREE, 3, (mouse.x - sp.x).abs().max((mouse.y - sp.y).abs()), 7.0);
                }
            }
            if self.tool != Tool::Rect {
                for i in 0..3 {
                    let dir = self.gizmo_axis(go, i);
                    if self.tool_has(K_SCALE) {
                        let c = pos + dir * scale_at;
                        if in_front(c) {
                            if transform_tool {
                                consider(K_SCALE, i as i32, dist2d(mouse, to_screen(c)), 9.0);
                            } else if in_front(pos) {
                                consider(
                                    K_SCALE,
                                    i as i32,
                                    dist_point_segment_2d(mouse, to_screen(pos), to_screen(c)),
                                    10.0,
                                );
                            }
                        }
                    }
                    if self.tool_has(K_MOVE) {
                        let a = pos + dir * if transform_tool { size * 0.7 } else { 0.0 };
                        let b = pos + dir * size * 1.18;
                        if in_front(a) && in_front(b) {
                            let d = dist_point_segment_2d(mouse, to_screen(a), to_screen(b))
                                + if transform_tool { 0.5 } else { 0.0 };
                            consider(K_MOVE, i as i32, d, 10.0);
                        }
                    }
                    if self.tool_has(K_ROTATE)
                        && let Some(t) = ray_plane(ray, pos, dir)
                    {
                        let d = ((ray.at(t) - pos).length() - ring_r).abs();
                        if d < ring_r * 0.1 {
                            consider(K_ROTATE, i as i32, d / (ring_r * 0.1) * 9.0 + 1.0, 10.0);
                        }
                    }
                }
            }
            if self.tool == Tool::Rect {
                let r = self.rect_frame(go);
                let cu = [r.umin, r.umax, r.umax, r.umin];
                let cv = [r.vmax, r.vmax, r.vmin, r.vmin];
                let mut q = [Vec2::default(); 4];
                let mut vis = true;
                for k in 0..4 {
                    let wp = r.origin + r.u * cu[k] + r.v * cv[k];
                    vis = vis && in_front(wp);
                    q[k] = to_screen(wp);
                }
                if vis {
                    for k in 0..8 {
                        consider(K_RECT, k as i32, dist2d(mouse, to_screen(rect_corner(&r, k))), 9.0);
                    }
                    if hover.0 < 0 && point_in_quad(mouse, &q) {
                        hover = (K_RECT_MOVE, 8);
                    }
                }
            }
            self.views.scene_view.gizmo.hover_kind = hover.0;
            self.views.scene_view.gizmo.hover_axis = hover.1;
            if hover.0 >= 0 && io.clicked(0) {
                let a = hover.1;
                let (rot, scale) = {
                    let scene = self.scene();
                    (scene.rotation(go), scene.transform(go).local_scale)
                };
                {
                    let g = &mut self.views.scene_view.gizmo;
                    g.active_axis = a;
                    g.active_kind = hover.0;
                    g.dragging = true;
                    g.start_pos = pos;
                    g.start_rot = rot;
                    g.start_scale = scale;
                    g.start_mouse = mouse;
                    g.drag_offset = Vec3::ZERO;
                    g.drag_angle = 0.0;
                    g.drag_scale = 1.0;
                }
                self.record_group_start();
                match hover.0 {
                    K_ROTATE => {
                        let dir = self.gizmo_axis(go, a as usize);
                        let g = &mut self.views.scene_view.gizmo;
                        g.axis_dir = dir;
                        g.ref_vec = match ray_plane(ray, pos, dir) {
                            Some(t) => (ray.at(t) - pos).normalize(),
                            None => dir.cross(Vec3::new(0.0, 1.0, 0.0)).normalize(),
                        };
                    }
                    K_MOVE | K_SCALE => {
                        let dir = self.gizmo_axis(go, a as usize);
                        let g = &mut self.views.scene_view.gizmo;
                        g.axis_dir = dir;
                        g.start_param = ray_line_closest_param(ray, pos, dir);
                        if hover.0 == K_SCALE && transform_tool {
                            g.start_param = scale_at; // cube handles: scale by distance
                        }
                    }
                    K_FREE => {
                        let n = self.cam.forward();
                        let g = &mut self.views.scene_view.gizmo;
                        g.plane_normal = n;
                        g.plane_start = ray_plane(ray, pos, n).map_or(pos, |t| ray.at(t));
                    }
                    K_RECT | K_RECT_MOVE => {
                        let r = self.rect_frame(go);
                        let g = &mut self.views.scene_view.gizmo;
                        g.rect = r;
                        g.plane_normal = r.n;
                        g.plane_start = ray_plane(ray, pos, r.n).map_or(pos, |t| ray.at(t));
                    }
                    _ => {}
                }
            }
            return;
        }

        // ---- dragging
        if !io.down(0) {
            let g = &mut self.views.scene_view.gizmo;
            g.dragging = false;
            g.active_axis = -1;
            g.active_kind = -1;
            g.vertex_marker = false;
            return;
        }
        let inc = io.ctrl && !io.shift;
        let snap = self.snap;
        let snap_grid = |mut p: Vec3, only_axis: i32| {
            if !snap.grid || snap.grid_size <= 0.0 {
                return p;
            }
            for i in 0..3 {
                if only_axis < 0 || only_axis == i as i32 {
                    p[i] = (p[i] / snap.grid_size).round() * snap.grid_size;
                }
            }
            p
        };
        let g = self.views.scene_view.gizmo;
        match g.active_kind {
            K_MOVE => {
                let param = ray_line_closest_param(ray, g.start_pos, g.axis_dir);
                let mut delta = param - g.start_param;
                if inc {
                    delta = (delta / snap.move_).round() * snap.move_;
                }
                let mut np = g.start_pos + g.axis_dir * delta;
                if !self.local_space && snap.grid {
                    np = snap_grid(np, g.active_axis);
                }
                self.views.scene_view.gizmo.drag_offset = np - g.start_pos;
                self.apply_to_group(np - g.start_pos);
                self.mark_changed("Move");
            }
            K_FREE => {
                let mut np = g.start_pos;
                if io.ctrl && io.shift {
                    // Surface snapping: the first surface under the mouse outside the dragged objects.
                    let mut ignore = self.scene_hidden.clone();
                    self.add_layer_ignores(&mut ignore, false);
                    {
                        let scene = self.scene();
                        for gs in &self.views.scene_view.group_start {
                            if scene.is_alive(gs.id) {
                                let mut sub = Vec::new();
                                subtree(&scene, gs.id, &mut sub);
                                ignore.extend(sub);
                            }
                        }
                    }
                    if let Some(hit) = self.raycast_scene(ray, &ignore) {
                        np = hit.point;
                    }
                } else if let Some(t) = ray_plane(ray, g.start_pos, g.plane_normal) {
                    let mut d = ray.at(t) - g.plane_start;
                    if inc {
                        for i in 0..3 {
                            d[i] = (d[i] / snap.move_).round() * snap.move_;
                        }
                    }
                    np = snap_grid(g.start_pos + d, -1);
                }
                self.views.scene_view.gizmo.drag_offset = np - g.start_pos;
                self.apply_to_group(np - g.start_pos);
                self.mark_changed("Move");
            }
            K_VERTEX => {
                let m = Vec2::new(io.mouse.x - img.x, io.mouse.y - img.y);
                let mut target = self.nearest_vertex(None, m, 14.0);
                if target.is_none() {
                    let mut ignore = self.scene_hidden.clone();
                    self.add_layer_ignores(&mut ignore, false);
                    ignore.extend(self.views.scene_view.group_start.iter().map(|gs| gs.id));
                    target = self.raycast_scene(ray, &ignore).map(|h| h.point);
                }
                if let Some(t) = target {
                    let np = t - g.grab_offset;
                    self.views.scene_view.gizmo.drag_offset = np - g.start_pos;
                    self.apply_to_group(np - g.start_pos);
                    self.views.scene_view.gizmo.vertex_marker = true;
                    self.views.scene_view.gizmo.vertex_pos = t;
                    self.mark_changed("Vertex Snap");
                }
            }
            K_ROTATE => {
                let Some(t) = ray_plane(ray, g.start_pos, g.axis_dir) else { return };
                let vec = (ray.at(t) - g.start_pos).normalize();
                let mut ang = g.ref_vec.cross(vec).dot(g.axis_dir).atan2(g.ref_vec.dot(vec)) * RAD2DEG;
                if inc {
                    ang = (ang / snap.rotate).round() * snap.rotate;
                }
                self.views.scene_view.gizmo.drag_angle = ang;
                let dq = Quat::angle_axis(ang, g.axis_dir);
                let center = self.handle_center;
                let mut scene = self.scene_mut();
                scene.set_rotation(go, dq * g.start_rot);
                // Pivot: the others turn around the active object; Center: everything turns around the centre.
                for gs in &self.views.scene_view.group_start {
                    if (gs.id == go && !center) || !scene.is_alive(gs.id) {
                        continue;
                    }
                    scene.set_position(gs.id, g.start_pos + dq.rotate(gs.pos - g.start_pos));
                    scene.set_rotation(gs.id, dq * gs.rot);
                }
                drop(scene);
                self.mark_changed("Rotate");
            }
            K_SCALE | K_SCALE_ALL => {
                let all = g.active_kind == K_SCALE_ALL;
                let mut factor = if all {
                    1.0 + (mouse.x - g.start_mouse.x - (mouse.y - g.start_mouse.y)) / 120.0
                } else {
                    let param = ray_line_closest_param(ray, g.start_pos, g.axis_dir);
                    if g.start_param.abs() > 1e-4 { param / g.start_param } else { 1.0 }
                };
                factor = factor.clamp(0.01, 100.0);
                if inc {
                    factor = snap.scale.max((factor / snap.scale).round() * snap.scale);
                }
                self.views.scene_view.gizmo.drag_scale = factor;
                let axis = g.active_axis.clamp(0, 2) as usize;
                let scaled = |s: Vec3| {
                    if all {
                        return s * factor;
                    }
                    let mut s = s;
                    s[axis] *= factor;
                    s
                };
                let center = self.handle_center;
                let mut scene = self.scene_mut();
                scene.transform_mut(go).local_scale = scaled(g.start_scale);
                for gs in &self.views.scene_view.group_start {
                    if (gs.id == go && !center) || !scene.is_alive(gs.id) {
                        continue;
                    }
                    scene.transform_mut(gs.id).local_scale = scaled(gs.scale);
                    if center {
                        // Center: the offsets from the centre scale too.
                        let mut off = gs.pos - g.start_pos;
                        if all {
                            off *= factor;
                        } else {
                            off = off + g.axis_dir * (off.dot(g.axis_dir) * (factor - 1.0));
                        }
                        scene.set_position(gs.id, g.start_pos + off);
                    }
                }
                drop(scene);
                self.mark_changed("Scale");
            }
            K_RECT | K_RECT_MOVE => {
                let Some(t) = ray_plane(ray, g.start_pos, g.plane_normal) else { return };
                let r = g.rect;
                let d = ray.at(t) - g.plane_start;
                let (mut du, mut dv) = (d.dot(r.u), d.dot(r.v));
                if inc {
                    du = (du / snap.move_).round() * snap.move_;
                    dv = (dv / snap.move_).round() * snap.move_;
                }
                if g.active_kind == K_RECT_MOVE {
                    let np = snap_grid(g.start_pos + r.u * du + r.v * dv, -1);
                    self.views.scene_view.gizmo.drag_offset = np - g.start_pos;
                    self.apply_to_group(np - g.start_pos);
                    self.mark_changed("Move");
                    return;
                }
                let k = g.active_axis.clamp(0, 7) as usize;
                let (mut umin, mut umax, mut vmin, mut vmax) = (r.umin, r.umax, r.vmin, r.vmax);
                if RECT_HX[k] < 0 {
                    umin = (r.umin + du).min(r.umax - 1e-3);
                }
                if RECT_HX[k] > 0 {
                    umax = (r.umax + du).max(r.umin + 1e-3);
                }
                if RECT_HY[k] < 0 {
                    vmin = (r.vmin + dv).min(r.vmax - 1e-3);
                }
                if RECT_HY[k] > 0 {
                    vmax = (r.vmax + dv).max(r.vmin + 1e-3);
                }
                let su = (umax - umin) / (r.umax - r.umin);
                let mut sv = (vmax - vmin) / (r.vmax - r.vmin);
                if io.shift && RECT_HX[k] != 0 && RECT_HY[k] != 0 {
                    // Shift on a corner keeps the proportions.
                    sv = su;
                    let hh = (r.vmax - r.vmin) * sv;
                    if RECT_HY[k] < 0 {
                        vmin = r.vmax - hh;
                    } else {
                        vmax = r.vmin + hh;
                    }
                }
                let _ = vmax;
                // The opposite edge stays put: the pivot moves with the scaled rectangle.
                let (pu, pv) = (umin - r.umin * su, vmin - r.vmin * sv);
                let mut s = g.start_scale;
                s[r.iu] *= su;
                s[r.iv] *= sv;
                {
                    let mut scene = self.scene_mut();
                    scene.transform_mut(go).local_scale = s;
                    scene.set_position(go, g.start_pos + r.u * pu + r.v * pv);
                }
                self.mark_changed("Rect Transform");
            }
            _ => {}
        }
    }

    /// The transform tools' handles, drawn on the Scene view canvas as screen-space vector shapes (C++
    /// `DrawGizmo`).
    pub(super) fn draw_gizmo(&mut self, dl: &Canvas, go: ObjectId) {
        let pos = self.handle_position(go);
        let size = self.gizmo_size(pos);
        let (cam_pos, cam_fwd, cam_right, cam_up) =
            (self.cam.position, self.cam.forward(), self.cam.right(), self.cam.up());
        let view_proj = self.views.scene_view.view_matrix * self.views.scene_view.proj_matrix;
        let o = self.views.scene_view.image_min;
        let (w, h) = (self.views.scene_view.image_size.x, self.views.scene_view.image_size.y);
        let ortho = self.cam.ortho;
        let transform_tool = self.tool == Tool::Transform;
        let g = self.views.scene_view.gizmo;
        let depth = |p: Vec3| (p - cam_pos).dot(cam_fwd);
        let proj = |p: Vec3| {
            let n = view_proj.project(p);
            Vec2::new(o.x + (n.x * 0.5 + 0.5) * w, o.y + (0.5 - n.y * 0.5) * h)
        };
        let visible = |p: Vec3| ortho || depth(p) > 0.02;
        // A world segment clipped to the near plane.
        let seg = |mut a: Vec3, mut b: Vec3, c: gui::Col32, th: f32| {
            if !ortho {
                let near_d = 0.02;
                let (da, db) = (depth(a), depth(b));
                if da < near_d && db < near_d {
                    return;
                }
                if da < near_d {
                    a = a + (b - a) * ((near_d - da) / (db - da));
                } else if db < near_d {
                    b = b + (a - b) * ((near_d - db) / (da - db));
                }
            }
            dl.add_line(proj(a), proj(b), c, th);
        };
        // Pixels covered by a world length at p (screen-parallel).
        let px = |p: Vec3, len: f32| dist2d(proj(p), proj(p + cam_right * len));
        let hot = |kind: i32, axis: i32| {
            (g.hover_kind == kind && g.hover_axis == axis) || (g.active_kind == kind && g.active_axis == axis)
        };
        let axes = [self.gizmo_axis(go, 0), self.gizmo_axis(go, 1), self.gizmo_axis(go, 2)];
        let rect_tool = self.tool == Tool::Rect;
        // A cube cap: its projected silhouette faces, lit from the viewer.
        let cube = |c: Vec3, hs: f32, colr: Color| {
            if !visible(c) {
                return;
            }
            let ax = if rect_tool {
                [Vec3::new(hs, 0.0, 0.0), Vec3::new(0.0, hs, 0.0), Vec3::new(0.0, 0.0, hs)]
            } else {
                [axes[0] * hs, axes[1] * hs, axes[2] * hs]
            };
            for k in 0..3 {
                let mut n = ax[k];
                let facing = n.normalize().dot(cam_fwd);
                if facing.abs() < 1e-3 {
                    continue;
                }
                if facing > 0.0 {
                    n *= -1.0; // the face towards the viewer
                }
                let (a, b) = (ax[(k + 1) % 3], ax[(k + 2) % 3]);
                let fc = c + n;
                let shade = 0.65 + 0.35 * facing.abs();
                let sc = Color::rgba(colr.r * shade, colr.g * shade, colr.b * shade, colr.a);
                dl.add_quad_filled(
                    proj(fc - a - b),
                    proj(fc + a - b),
                    proj(fc + a + b),
                    proj(fc - a + b),
                    col32(sc, 1.0),
                );
            }
        };
        // An arrow cone: tip at `tip`, pointing along `dir`.
        let cone = |tip: Vec3, dir: Vec3, len: f32, radius: f32, c: gui::Col32| {
            let base = tip - dir * len;
            if !visible(tip) || !visible(base) {
                return;
            }
            let (t, b) = (proj(tip), proj(base));
            let r = px(base, radius);
            let (dx, dy) = (t.x - b.x, t.y - b.y);
            let l = (dx * dx + dy * dy).sqrt();
            if l < r * 0.6 {
                dl.add_circle_filled(b, r, c); // seen along the axis
                return;
            }
            let (nx, ny) = (-dy / l * r, dx / l * r);
            dl.add_triangle_filled(t, Vec2::new(b.x + nx, b.y + ny), Vec2::new(b.x - nx, b.y - ny), c);
        };
        if g.vertex_marker {
            cube(g.vertex_pos, size * 0.03, HIGHLIGHT);
        }
        if rect_tool {
            let r = self.rect_frame(go);
            let c = Color::rgba(0.95, 0.95, 0.98, 1.0);
            let corners = [
                r.origin + r.u * r.umin + r.v * r.vmax,
                r.origin + r.u * r.umax + r.v * r.vmax,
                r.origin + r.u * r.umax + r.v * r.vmin,
                r.origin + r.u * r.umin + r.v * r.vmin,
            ];
            let edge = col32(if g.hover_kind == K_RECT_MOVE { HIGHLIGHT } else { c }, 1.0);
            for k in 0..4 {
                seg(corners[k], corners[(k + 1) % 4], edge, 1.5);
            }
            for k in 0..8 {
                let p = rect_corner(&r, k);
                if !visible(p) {
                    continue;
                }
                let sp = proj(p);
                let fill = if hot(K_RECT, k as i32) { HIGHLIGHT } else { Color::rgba(0.35, 0.6, 1.0, 1.0) };
                dl.add_circle_filled(sp, 4.5, col32(fill, 1.0));
                dl.add_circle(sp, 4.5, gui::rgba(20, 20, 24, 200), 1.0);
            }
            if visible(pos) {
                dl.add_circle(proj(pos), 4.0, col32(c, 1.0), 1.5); // pivot
            }
            return;
        }
        let axis_w = 2.5;
        let ring = if transform_tool { size * 1.4 } else { size * 0.9 };
        // Rotation rings first (the halves behind the pivot are dimmed), then axes and caps on top.
        if self.tool_has(K_ROTATE) {
            for (i, &dir) in axes.iter().enumerate() {
                let hc = if hot(K_ROTATE, i as i32) { HIGHLIGHT } else { AXIS_COLORS[i] };
                let (front, back) = (col32(hc, 1.0), col32(hc, 0.28));
                let (u, v) = perp_basis(dir);
                let segs = 72;
                let mut prev = pos + u * ring;
                for k in 1..=segs {
                    let a = k as f32 / segs as f32 * 2.0 * PI;
                    let p = pos + u * (a.cos() * ring) + v * (a.sin() * ring);
                    let behind = ((prev + p) * 0.5 - pos).dot(cam_fwd) > 0.0 && !ortho;
                    seg(prev, p, if behind { back } else { front }, if behind { 1.5 } else { axis_w });
                    prev = p;
                }
            }
            if visible(pos) {
                // The view-aligned outline, like Unity's.
                dl.add_circle(proj(pos), px(pos, ring) + 1.0, gui::rgba(255, 255, 255, 50), 1.0);
            }
        }
        // Axes drawn far to near, so the nearest one stays on top.
        let mut order = [0usize, 1, 2];
        order.sort_by(|&a, &b| depth(pos + axes[b]).total_cmp(&depth(pos + axes[a])));
        for i in order {
            let dir = axes[i];
            if self.tool_has(K_MOVE) {
                let c = col32(if hot(K_MOVE, i as i32) { HIGHLIGHT } else { AXIS_COLORS[i] }, 1.0);
                seg(pos, pos + dir * size, c, axis_w);
                cone(pos + dir * size * 1.18, dir, size * 0.22, size * 0.07, c);
            }
            if self.tool_has(K_SCALE) {
                let c = if hot(K_SCALE, i as i32) { HIGHLIGHT } else { AXIS_COLORS[i] };
                let at = if transform_tool { size * 0.55 } else { size };
                if !transform_tool {
                    seg(pos, pos + dir * size, col32(c, 1.0), axis_w);
                }
                cube(pos + dir * at, size * if transform_tool { 0.045 } else { 0.06 }, c);
            }
        }
        if self.tool_has(K_SCALE_ALL) {
            cube(pos, size * 0.05, if hot(K_SCALE_ALL, 3) { HIGHLIGHT } else { Color::rgba(0.85, 0.85, 0.85, 1.0) });
        } else if self.tool_has(K_FREE) && visible(pos) {
            let (u, v) = (cam_right * (size * 0.05), cam_up * (size * 0.05));
            let c = col32(if hot(K_FREE, 3) { HIGHLIGHT } else { Color::rgba(0.85, 0.85, 0.85, 1.0) }, 1.0);
            dl.add_quad(proj(pos - u - v), proj(pos + u - v), proj(pos + u + v), proj(pos - u + v), c, 1.5);
        }

        // ---- the change made by the drag, relative to the values at its start
        if !g.dragging {
            return;
        }
        let fmt = |v: f32| {
            let v = if v.abs() < 5e-4 { 0.0 } else { v };
            format!("{v:+.2}")
        };
        let label = match g.active_kind {
            K_ROTATE => {
                // The swept sector in the ring's plane, from the grabbed direction.
                let axis = g.axis_dir;
                let steps = ((g.drag_angle.abs() / 4.0).ceil() as i32).clamp(1, 90);
                let ci = g.active_axis.clamp(0, 2) as usize;
                let (fill, edge) = (col32(AXIS_COLORS[ci], 0.22), col32(AXIS_COLORS[ci], 0.85));
                let at = |t: f32| g.start_pos + Quat::angle_axis(g.drag_angle * t, axis).rotate(g.ref_vec) * ring;
                if visible(g.start_pos) {
                    let c = proj(g.start_pos);
                    let mut prev = at(0.0);
                    for k in 1..=steps {
                        let p = at(k as f32 / steps as f32);
                        if visible(prev) && visible(p) {
                            dl.add_triangle_filled(c, proj(prev), proj(p), fill);
                        }
                        prev = p;
                    }
                    seg(g.start_pos, at(0.0), edge, 1.5);
                    seg(g.start_pos, at(1.0), edge, 1.5);
                }
                format!("{:.1}\u{b0}", g.drag_angle)
            }
            K_SCALE | K_SCALE_ALL => {
                let s = self.scene().transform(go).local_scale;
                format!("\u{d7}{:.3}   ({:.2}, {:.2}, {:.2})", g.drag_scale, s.x, s.y, s.z)
            }
            K_RECT => {
                let s = self.scene().transform(go).local_scale;
                format!(
                    "Size \u{d7}({:.2}, {:.2}, {:.2})",
                    s.x / g.start_scale.x.max(1e-6),
                    s.y / g.start_scale.y.max(1e-6),
                    s.z / g.start_scale.z.max(1e-6)
                )
            }
            _ => {
                // Move: a line back to where the drag started.
                let d = g.drag_offset;
                if visible(g.start_pos) && visible(g.start_pos + d) {
                    let (a, b) = (proj(g.start_pos), proj(g.start_pos + d));
                    dl.add_line(a, b, gui::rgba(255, 255, 255, 140), 1.0);
                    dl.add_circle_filled(a, 3.0, gui::rgba(255, 255, 255, 160));
                }
                format!("\u{394} {}  {}  {}", fmt(d.x), fmt(d.y), fmt(d.z))
            }
        };
        let anchor = if visible(pos) { proj(pos) } else { dl.mouse };
        let ts = dl.calc_text_size(&label);
        let tl = Vec2::new(anchor.x + 18.0, anchor.y - ts.y - 22.0);
        dl.add_rect_filled(
            Vec2::new(tl.x - 5.0, tl.y - 3.0),
            Vec2::new(tl.x + ts.x + 5.0, tl.y + ts.y + 3.0),
            gui::rgba(24, 24, 28, 210),
            3.0,
        );
        dl.add_text(tl, gui::rgba(235, 235, 240, 255), &label);
    }
}
