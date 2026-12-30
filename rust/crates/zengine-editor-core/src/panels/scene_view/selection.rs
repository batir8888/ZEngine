//! Scene view visibility flags, box selection, and camera alignment.

use super::*;

// ------------------------------------------------------------------ visibility, selection

impl EditorApp {
    /// Scene View/Toggle Visibility (H): hides or shows the selection (and its children) in the Scene view.
    pub fn toggle_selection_visibility(&mut self) {
        if self.selected == 0 {
            return;
        }
        let hide = !self.is_scene_hidden(self.selected);
        let mut ids = self.extra_selection.clone();
        ids.push(self.selected);
        let mut set = std::mem::take(&mut self.scene_hidden);
        for id in ids {
            if self.scene().is_alive(id) {
                self.set_scene_flag(&mut set, id, hide, true);
            }
        }
        self.scene_hidden = set;
        self.save_scene_visibility();
    }

    /// Adds or removes an object (and with `recursive` its descendants) from a visibility / pick-lock set.
    pub fn set_scene_flag(&self, set: &mut FastSet<ObjectId>, go: ObjectId, on: bool, recursive: bool) {
        let ids = if recursive {
            let mut v = Vec::new();
            subtree(&self.scene(), go, &mut v);
            v
        } else {
            vec![go]
        };
        for id in ids {
            if on {
                set.insert(id);
            } else {
                set.remove(&id);
            }
        }
    }

    pub(super) fn visibility_file(&self) -> std::path::PathBuf {
        self.engine.project_root().join("Library").join("SceneVisibility.json")
    }

    /// Loads the hidden / pick-locked objects of the open scene when the scene changed.
    pub fn sync_scene_visibility(&mut self) {
        let path = self.scene().path.clone();
        if self.views.scene_view.visibility_loaded && path == self.views.scene_view.visibility_scene {
            return;
        }
        self.views.scene_view.visibility_loaded = true;
        self.views.scene_view.visibility_scene = path.clone();
        self.scene_hidden.clear();
        self.scene_pick_locked.clear();
        if path.is_empty() {
            return;
        }
        let Ok(text) = zengine_core::files::read_text_file(self.visibility_file()) else { return };
        let Ok(j) = serde_json::from_str::<Json>(&text) else { return };
        let Some(s) = j.get(&path).filter(|s| s.is_object()) else { return };
        let ids = |k: &str| -> Vec<ObjectId> {
            s.get(k)
                .and_then(|a| a.as_array())
                .map(|a| a.iter().filter_map(|v| v.as_u64()).map(|v| v as ObjectId).collect())
                .unwrap_or_default()
        };
        self.scene_hidden.extend(ids("hidden"));
        self.scene_pick_locked.extend(ids("locked"));
    }

    /// Writes the open scene's hidden / pick-locked objects to `Library/SceneVisibility.json` (other scenes' entries
    /// are kept).
    pub fn save_scene_visibility(&mut self) {
        if self.views.scene_view.visibility_scene.is_empty() || self.ephemeral {
            return;
        }
        let file = self.visibility_file();
        let mut j = zengine_core::files::read_text_file(&file)
            .ok()
            .and_then(|t| serde_json::from_str::<Json>(&t).ok())
            .filter(|j| j.is_object())
            .unwrap_or_else(|| Json::Object(Default::default()));
        let sorted = |s: &FastSet<ObjectId>| {
            let mut v: Vec<ObjectId> = s.iter().copied().collect();
            v.sort_unstable();
            Json::from(v)
        };
        let key = self.views.scene_view.visibility_scene.clone();
        if let Some(o) = j.as_object_mut() {
            if self.scene_hidden.is_empty() && self.scene_pick_locked.is_empty() {
                o.remove(&key);
            } else {
                let mut e = serde_json::Map::new();
                e.insert("hidden".into(), sorted(&self.scene_hidden));
                e.insert("locked".into(), sorted(&self.scene_pick_locked));
                o.insert(key, Json::Object(e));
            }
        }
        if let Some(dir) = file.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = zengine_core::files::write_text_file(&file, &crate::json_dump(&j, 2));
    }

    /// Selects the pickable objects whose bounds centre (or position) projects into the screen rectangle `a`..`b`
    /// of the Scene view image at `img_min` (`additive`: added to the selection).
    pub fn box_select(&mut self, a: Vec2, b: Vec2, img_min: Vec2, img_size: Vec2, additive: bool) {
        let x0 = (a.x.min(b.x) - img_min.x) / img_size.x * 2.0 - 1.0;
        let x1 = (a.x.max(b.x) - img_min.x) / img_size.x * 2.0 - 1.0;
        let y0 = 1.0 - (a.y.max(b.y) - img_min.y) / img_size.y * 2.0;
        let y1 = 1.0 - (a.y.min(b.y) - img_min.y) / img_size.y * 2.0;
        let view = self.views.scene_view.view_matrix;
        let view_proj = view * self.views.scene_view.proj_matrix;
        let objects: Vec<ObjectId> = self.scene().objects().to_vec();
        let mut hits = Vec::new();
        for go in objects {
            let ok = {
                let scene = self.scene();
                scene.active_in_hierarchy(go) && self.is_scene_pickable(&scene, go)
            };
            if !ok {
                continue;
            }
            let p = match self.object_bounds(go) {
                Some(bb) => (bb.min + bb.max) * 0.5,
                None => self.scene().position(go),
            };
            if !self.cam.ortho && view.transform_point(p).z <= 0.0 {
                continue; // behind the camera
            }
            let ndc = view_proj.project(p);
            if ndc.x >= x0 && ndc.x <= x1 && ndc.y >= y0 && ndc.y <= y1 {
                hits.push(go);
            }
        }
        if !additive {
            self.select(hits.first().copied().unwrap_or(0));
            if hits.len() > 1 {
                self.extra_selection = hits[1..].to_vec();
            }
            return;
        }
        for id in hits {
            if self.is_selected(id) {
                continue;
            }
            if self.selected == 0 {
                self.select(id);
                continue;
            }
            self.extra_selection.push(id);
        }
    }

    /// Starts the animated turn of the Scene camera to look along `forward` (orientation gizmo).
    pub fn align_scene_view(&mut self, forward: Vec3) {
        let f = forward.normalize();
        let sv = &mut self.views.scene_view;
        sv.view_from_yaw = self.cam.yaw;
        sv.view_from_pitch = self.cam.pitch;
        sv.view_to_pitch = (-f.y).clamp(-1.0, 1.0).asin() * RAD2DEG;
        sv.view_to_yaw = if f.y.abs() > 0.999 { 0.0 } else { f.x.atan2(f.z) * RAD2DEG };
        while sv.view_to_yaw - sv.view_from_yaw > 180.0 {
            sv.view_to_yaw -= 360.0; // shortest turn
        }
        while sv.view_to_yaw - sv.view_from_yaw < -180.0 {
            sv.view_to_yaw += 360.0;
        }
        sv.view_anim_t = 0.0;
        sv.view_anim = true;
    }
}
