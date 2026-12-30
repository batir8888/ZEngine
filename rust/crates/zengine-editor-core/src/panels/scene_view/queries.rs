//! Scene view picking, bounds, vertex snapping, and rect frame queries.

use super::*;

// ------------------------------------------------------------------ queries

impl EditorApp {
    /// The handle size at a world position (world units for ~38% of the view's half height).
    pub fn gizmo_size(&self, pos: Vec3) -> f32 {
        let dist = if self.cam.ortho { self.cam.pivot_distance } else { (pos - self.cam.position).length() };
        (dist * (self.cam.fov * 0.5 * DEG2RAD).tan() * 0.38).max(0.01)
    }

    /// A handle axis of `go`: local for the Scale tool and Local space, else world.
    pub fn gizmo_axis(&self, go: ObjectId, axis: usize) -> Vec3 {
        if self.tool == Tool::Scale || self.local_space {
            return self.scene().rotation(go).rotate(UNIT[axis]).normalize();
        }
        UNIT[axis]
    }

    /// Editor-only hidden flag of an object.
    pub fn is_scene_hidden(&self, id: ObjectId) -> bool {
        self.scene_hidden.contains(&id)
    }

    /// Scene view visibility of an object: its own flag and its layer's (the Scene toolbar's Layers menu).
    pub fn is_scene_visible(&self, scene: &Scene, go: ObjectId) -> bool {
        let layer = scene.get(go).map_or(0, |g| g.layer);
        !self.scene_hidden.contains(&go) && (self.layer_hidden >> (layer & 31)) & 1 == 0
    }

    /// Visible and not locked against picking (own flag and layer).
    pub fn is_scene_pickable(&self, scene: &Scene, go: ObjectId) -> bool {
        let layer = scene.get(go).map_or(0, |g| g.layer);
        self.is_scene_visible(scene, go)
            && !self.scene_pick_locked.contains(&go)
            && (self.layer_locked >> (layer & 31)) & 1 == 0
    }

    /// Objects on hidden layers (and locked ones with `locked`) are added to `set`.
    pub fn add_layer_ignores(&self, set: &mut FastSet<ObjectId>, locked: bool) {
        let mask = self.layer_hidden | if locked { self.layer_locked } else { 0 };
        if mask == 0 {
            return;
        }
        let scene = self.scene();
        for &go in scene.objects() {
            let layer = scene.get(go).map_or(0, |g| g.layer);
            if (mask >> (layer & 31)) & 1 != 0 {
                set.insert(go);
            }
        }
    }

    pub(super) fn object_bounds(&self, go: ObjectId) -> Option<Aabb> {
        zengine_assets::object_bounds(&mut self.db(), &mut self.scene_mut(), go)
    }

    pub(super) fn hierarchy_bounds(&self, go: ObjectId) -> Option<Aabb> {
        zengine_assets::hierarchy_bounds(&mut self.db(), &mut self.scene_mut(), go)
    }

    pub(super) fn raycast_scene(&self, ray: &Ray, ignore: &FastSet<ObjectId>) -> Option<RaycastHit> {
        zengine_assets::raycast(&mut self.db(), &mut self.scene_mut(), ray, 0.0, Some(ignore))
    }

    /// The object under a Scene view ray: renderer geometry, then cameras and lights through a small sphere.
    pub fn pick_object(&mut self, ray: &Ray) -> Option<ObjectId> {
        let mut ignore = self.scene_hidden.clone();
        ignore.extend(self.scene_pick_locked.iter().copied());
        self.add_layer_ignores(&mut ignore, true);
        let (mut best, mut best_dist) = (None, 1e30f32);
        if let Some(hit) = self.raycast_scene(ray, &ignore) {
            best = Some(hit.object);
            best_dist = hit.distance;
        }
        // Cameras and lights have no mesh: pick them through a small sphere around their position.
        let scene = self.scene();
        for &go in scene.objects() {
            if scene.find_component::<Camera>(go).is_none() && scene.find_component::<Light>(go).is_none() {
                continue;
            }
            if !scene.active_in_hierarchy(go) || !self.is_scene_pickable(&scene, go) {
                continue;
            }
            let p = scene.position(go);
            let radius = ((p - self.cam.position).length() * 0.035).max(0.05);
            let oc = p - ray.origin;
            let tca = oc.dot(ray.dir);
            if tca < 0.0 {
                continue;
            }
            let d2 = oc.dot(oc) - tca * tca;
            if d2 <= radius * radius && tca < best_dist {
                best = Some(go);
                best_dist = tca;
            }
        }
        best
    }

    /// Which handles the current tool has.
    pub(super) fn tool_has(&self, kind: i32) -> bool {
        match self.tool {
            Tool::Move => kind == K_MOVE || kind == K_FREE,
            Tool::Rotate => kind == K_ROTATE,
            Tool::Scale => kind == K_SCALE || kind == K_SCALE_ALL,
            Tool::Transform => matches!(kind, K_MOVE | K_ROTATE | K_SCALE | K_SCALE_ALL | K_FREE),
            Tool::Rect => kind == K_RECT || kind == K_RECT_MOVE,
            _ => false,
        }
    }

    /// Rect tool frame: the plane of the two local axes facing the camera (local XY in 2D mode) and the
    /// selection's extent in it.
    pub fn rect_frame(&self, go: ObjectId) -> RectInfo {
        let rot = self.scene().rotation(go);
        let ax = [rot.rotate(UNIT[0]).normalize(), rot.rotate(UNIT[1]).normalize(), rot.rotate(UNIT[2]).normalize()];
        let mut n = 2;
        if !self.cam.mode_2d {
            let mut best = -1.0;
            for (i, a) in ax.iter().enumerate() {
                let d = a.dot(self.cam.forward()).abs();
                if d > best {
                    best = d;
                    n = i;
                }
            }
        }
        let mut r = RectInfo { iu: if n == 0 { 1 } else { 0 }, iv: if n == 2 { 1 } else { 2 }, ..Default::default() };
        r.u = ax[r.iu];
        r.v = ax[r.iv];
        r.n = ax[n];
        r.origin = self.scene().position(go);
        if let Some(b) = self.hierarchy_bounds(go) {
            (r.umin, r.vmin, r.umax, r.vmax) = (1e30, 1e30, -1e30, -1e30);
            for i in 0..8 {
                let c = Vec3::new(
                    if i & 1 != 0 { b.max.x } else { b.min.x },
                    if i & 2 != 0 { b.max.y } else { b.min.y },
                    if i & 4 != 0 { b.max.z } else { b.min.z },
                );
                let (pu, pv) = ((c - r.origin).dot(r.u), (c - r.origin).dot(r.v));
                r.umin = r.umin.min(pu);
                r.umax = r.umax.max(pu);
                r.vmin = r.vmin.min(pv);
                r.vmax = r.vmax.max(pv);
            }
        } else {
            let h = self.gizmo_size(r.origin) * 0.5;
            (r.umin, r.vmin, r.umax, r.vmax) = (-h, -h, h, h);
        }
        if r.umax - r.umin < 1e-3 {
            r.umin -= 0.05;
            r.umax += 0.05;
        }
        if r.vmax - r.vmin < 1e-3 {
            r.vmin -= 0.05;
            r.vmax += 0.05;
        }
        r
    }

    /// The mesh vertex nearest to `mouse` (Scene view image pixels) among visible objects, within `max_px`.
    /// `only`: the vertices of that object's hierarchy (vertex grab); None: everything outside the selection
    /// (the snap target).
    pub fn nearest_vertex(&self, only: Option<ObjectId>, mouse: Vec2, max_px: f32) -> Option<Vec3> {
        let (view, view_proj) =
            (self.views.scene_view.view_matrix, self.views.scene_view.view_matrix * self.views.scene_view.proj_matrix);
        let (w, h) = (self.views.scene_view.image_size.x, self.views.scene_view.image_size.y);
        let mut best = max_px * max_px;
        let mut out = None;
        let candidates: Vec<(ObjectId, String, Mat4)> = {
            let scene = self.scene();
            let mut v = Vec::new();
            for &go in scene.objects() {
                if !scene.active_in_hierarchy(go) || !self.is_scene_visible(&scene, go) {
                    continue;
                }
                let mut in_sel = false;
                let mut t = Some(go);
                while let Some(x) = t {
                    if only.map_or(self.is_selected(x), |o| x == o) {
                        in_sel = true;
                    }
                    t = scene.transform(x).parent();
                }
                if only.is_some() != in_sel {
                    continue; // vertex grab: the selection only; target: everything else
                }
                let Some(cid) = scene.find_component::<MeshRenderer>(go) else { continue };
                let Some(e) = scene.component(cid) else { continue };
                let Some(mr) = e.data.downcast_ref::<MeshRenderer>() else { continue };
                if !e.enabled {
                    continue;
                }
                v.push((go, mr.mesh.clone(), scene.local_to_world(go)));
            }
            v
        };
        for (_, mesh_ref, world) in candidates {
            let Some(mesh) = self.db().load_mesh(&mesh_ref) else { continue };
            for vtx in &mesh.vertices {
                let p = world.transform_point(vtx.position);
                if view.transform_point(p).z < 0.01 {
                    continue;
                }
                let nd = view_proj.project(p);
                let (sx, sy) = ((nd.x * 0.5 + 0.5) * w, (0.5 - nd.y * 0.5) * h);
                let d = (sx - mouse.x) * (sx - mouse.x) + (sy - mouse.y) * (sy - mouse.y);
                if d < best {
                    best = d;
                    out = Some(p);
                }
            }
        }
        out
    }

    /// Pivot: the active object's position. Center: the centre of the selected objects' bounds (positions of
    /// objects without bounds).
    pub fn handle_position(&self, go: ObjectId) -> Vec3 {
        if !self.handle_center {
            return self.scene().position(go);
        }
        let mut b = Aabb::default();
        for g in self.selected_objects() {
            match self.object_bounds(g) {
                Some(ob) => b.encapsulate(&ob),
                None => {
                    let p = self.scene().position(g);
                    b.encapsulate_point(p);
                }
            }
        }
        if b.is_valid() { (b.min + b.max) * 0.5 } else { self.scene().position(go) }
    }
}
