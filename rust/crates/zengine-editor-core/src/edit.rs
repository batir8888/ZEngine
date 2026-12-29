//! Editing operations shared by every panel (C++ EditorApp.cpp): selection and its history, undo, object creation,
//! duplication and deletion, scene files, play mode, crash backups.

use zengine_core::{Json, ObjectId, log_info};
use zengine_engine::PlayState;
use zengine_math::{Quat, Vec3};
use zengine_scene::components::{EmitterTransform, MeshRenderer, ParticleSystem, WindZone};

use crate::app::{Dialog, EditorApp, SelectionSnapshot};
use crate::gui;
use crate::platform;

/// Marks copied objects on the clipboard (Edit > Copy, Paste).
pub const OBJECTS_CLIPBOARD_FORMAT: &str = "zengine.objects";
/// Marks copied assets on the clipboard (Edit > Copy, Paste in the Project window).
pub const ASSETS_CLIPBOARD_FORMAT: &str = "zengine.assets";

impl EditorApp {
    // ------------------------------------------------------------------ selection

    /// Selects one object (clears the asset selection and the extra objects).
    pub fn select(&mut self, id: ObjectId) {
        self.selected = id;
        self.selected_asset.clear();
        self.extra_selection.clear();
    }

    pub fn is_selected(&self, id: ObjectId) -> bool {
        id != 0 && (id == self.selected || self.extra_selection.contains(&id))
    }

    /// The primary selected object, if it exists.
    pub fn selected_object(&self) -> Option<ObjectId> {
        (self.selected != 0 && self.scene().is_alive(self.selected)).then_some(self.selected)
    }

    /// Ctrl+click: adds or removes an object.
    pub fn toggle_select(&mut self, id: ObjectId) {
        if id == 0 {
            return;
        }
        self.selected_asset.clear();
        if id == self.selected {
            // Promote another selected object (or clear).
            self.selected = self.extra_selection.pop().unwrap_or(0);
            return;
        }
        if let Some(i) = self.extra_selection.iter().position(|&x| x == id) {
            self.extra_selection.remove(i);
            return;
        }
        if self.selected == 0 {
            self.selected = id;
            return;
        }
        self.extra_selection.push(id);
    }

    /// Shift+click: everything between the primary selection and `id` in hierarchy order.
    pub fn range_select(&mut self, id: ObjectId) {
        let order = &self.hierarchy_order_prev;
        let (Some(a), Some(b)) = (order.iter().position(|&x| x == self.selected), order.iter().position(|&x| x == id))
        else {
            self.select(id);
            return;
        };
        if self.selected == 0 {
            self.select(id);
            return;
        }
        let (a, b) = (a.min(b), a.max(b));
        let primary = self.selected;
        self.extra_selection = order[a..=b].iter().copied().filter(|&x| x != primary).collect();
    }

    /// Primary first; descendants of other selected objects are skipped (they move / delete with them).
    pub fn selected_objects(&self) -> Vec<ObjectId> {
        let scene = self.scene();
        let mut all = Vec::with_capacity(1 + self.extra_selection.len());
        if self.selected != 0 && scene.is_alive(self.selected) {
            all.push(self.selected);
        }
        all.extend(self.extra_selection.iter().copied().filter(|&id| scene.is_alive(id)));
        if all.len() <= 1 {
            return all;
        }
        let selected_set: zengine_core::FastSet<ObjectId> = all.iter().copied().collect();
        all.retain(|&g| {
            let mut cur = scene.transform(g).parent();
            while let Some(p) = cur {
                if selected_set.contains(&p) {
                    return false;
                }
                cur = scene.transform(p).parent();
            }
            true
        });
        all
    }

    /// Selection is written in many places, so changes are found by comparing it with the last frame's.
    pub fn track_selection_history(&mut self) {
        if self.selected == self.selection_now.object
            && self.extra_selection == self.selection_now.extra
            && self.selected_asset == self.selection_now.asset
        {
            return;
        }
        let now = SelectionSnapshot {
            object: self.selected,
            extra: self.extra_selection.clone(),
            asset: self.selected_asset.clone(),
        };
        if !self.selection_navigating && !self.selection_now.is_empty() {
            self.selection_back.push(self.selection_now.clone());
            if self.selection_back.len() > 50 {
                self.selection_back.remove(0);
            }
            self.selection_forward.clear();
        }
        self.selection_navigating = false;
        self.selection_now = now;
    }

    /// Goes back (or forward) to the nearest recorded selection that still exists (deleted objects are skipped).
    pub fn selection_step(&mut self, back: bool) {
        loop {
            let s = if back { self.selection_back.pop() } else { self.selection_forward.pop() };
            let Some(mut s) = s else { return };
            {
                let scene = self.scene();
                if s.object != 0 && !scene.is_alive(s.object) {
                    s.object = 0;
                }
                s.extra.retain(|&id| scene.is_alive(id));
            }
            if !s.asset.is_empty() && self.db().find_by_path(&s.asset).is_none() {
                s.asset.clear();
            }
            if s.object == 0
                && let Some(x) = s.extra.pop()
            {
                s.object = x;
            }
            if s.is_empty() || s == self.selection_now {
                continue;
            }
            if !self.selection_now.is_empty() {
                let cur = self.selection_now.clone();
                if back {
                    self.selection_forward.push(cur);
                } else {
                    self.selection_back.push(cur);
                }
            }
            self.selected = s.object;
            self.extra_selection = s.extra.clone();
            self.selected_asset = s.asset.clone();
            self.selection_now = s;
            self.selection_navigating = true;
            return;
        }
    }

    // ------------------------------------------------------------------ undo

    /// The scene as an undo snapshot (prefab instances record their overrides first).
    pub fn scene_snapshot(&self) -> Json {
        let mut db = self.engine.db().borrow_mut();
        let mut scene = self.engine.scene().borrow_mut();
        zengine_assets::prefab::save_scene(&mut db, &mut scene)
    }

    /// Replaces the scene with a snapshot.
    pub fn restore_scene(&self, doc: &Json) -> bool {
        let mut db = self.engine.db().borrow_mut();
        let mut scene = self.engine.scene().borrow_mut();
        scene.clear_recordings();
        zengine_assets::prefab::load_scene(&mut db, &mut scene, doc)
    }

    /// Forgets the undo history; the current scene is the base state.
    pub fn reset_undo(&mut self) {
        let mut scene = self.engine.scene().borrow_mut();
        self.undo.reset(&mut scene);
    }

    /// Something changed the scene this frame: an undo step `label` is recorded once the edit is finished.
    pub fn mark_changed(&mut self, label: &str) {
        if self.editing() {
            self.engine.mark_scene_dirty();
        }
        self.changed_this_frame = true;
        self.change_label = label.to_string();
        self.hierarchy_dirty = true;
    }

    /// Immediately records any pending scene changes as an undo step `label`. Returns whether anything changed.
    pub(crate) fn commit_undo_now(&mut self, label: &str) -> bool {
        self.commit_undo_for(label, None)
    }

    /// Immediately records any pending scene changes as an undo step attributed to `agent_id`.
    pub(crate) fn commit_undo_for(&mut self, label: &str, agent_id: Option<&str>) -> bool {
        let mut scene = self.engine.scene().borrow_mut();
        if scene.has_recorded_prefab_changes() {
            let mut db = self.engine.db().borrow_mut();
            zengine_assets::prefab::refresh_overrides(&mut db, &mut scene);
        }
        self.undo.commit_for(&mut scene, label, agent_id)
    }

    /// Records the undo step of this frame's changes once no mouse button or item is held.
    pub fn commit_undo_if_needed(&mut self) {
        if self.changed_this_frame {
            self.pending_commit = true;
            self.changed_this_frame = false;
        }
        if self.pending_commit && self.editing() && !gui::is_mouse_down(0) && !gui::is_any_item_active() {
            let label = self.change_label.clone();
            self.commit_undo_now(&label);
            self.pending_commit = false;
            if self.stage.active && self.stage.auto_save && self.engine.scene_dirty() {
                self.save_prefab_stage();
            }
        } else if !self.editing() {
            self.pending_commit = false;
        }
    }

    pub fn do_undo(&mut self) {
        if !self.editing() {
            return;
        }
        let undone = {
            let mut scene = self.engine.scene().borrow_mut();
            self.undo.undo(&mut scene)
        };
        if undone {
            {
                let s = self.engine.scene().borrow();
                if !s.is_alive(self.selected) {
                    self.selected = 0;
                }
                self.extra_selection.retain(|&id| s.is_alive(id));
            }
            self.hierarchy_dirty = true;
            self.engine.mark_scene_dirty();
        }
    }

    pub fn do_redo(&mut self) {
        if !self.editing() {
            return;
        }
        let redone = {
            let mut scene = self.engine.scene().borrow_mut();
            self.undo.redo(&mut scene)
        };
        if redone {
            {
                let s = self.engine.scene().borrow();
                if !s.is_alive(self.selected) {
                    self.selected = 0;
                }
                self.extra_selection.retain(|&id| s.is_alive(id));
            }
            self.hierarchy_dirty = true;
            self.engine.mark_scene_dirty();
        }
    }

    // ------------------------------------------------------------------ objects

    /// A new object (with a builtin mesh: a primitive with its collider), selected.
    pub fn create_object(&mut self, name: &str, mesh_name: Option<&str>) -> ObjectId {
        let go = {
            let mut scene = self.scene_mut();
            let go = scene.create(name, None);
            if let Some(mesh) = mesh_name {
                if let Some(c) = scene.add_component(go, "MeshRenderer")
                    && let Some(mr) = scene.get_as_mut::<MeshRenderer>(c)
                {
                    mr.mesh = format!("builtin:{mesh}");
                }
                zengine_scene::components::add_primitive_collider(&mut scene, go, mesh);
                let y = match mesh {
                    "Plane" => 0.0,
                    "Capsule" | "Cylinder" => 1.0,
                    _ => 0.5,
                };
                scene.transform_mut(go).local_position = Vec3::new(0.0, y, 0.0);
            }
            go
        };
        self.select(go);
        self.mark_changed("Create Object");
        go
    }

    /// Adds a component by type name to an object (None when the type is unknown).
    pub fn add_component(&mut self, go: ObjectId, type_name: &str) -> Option<ObjectId> {
        self.scene_mut().add_component(go, type_name)
    }

    /// Edit mode: particle systems of the selected object (and its children) run so they can be tuned.
    pub fn update_particle_preview(&mut self) {
        if !self.editing() {
            self.particle_preview_id = 0;
            self.particle_preview_live = false;
            self.particle_preview_struct_ver = u64::MAX;
            self.particle_preview_ps_ver = u64::MAX;
            return;
        }
        let sel = self.selected_object();
        let id = sel.unwrap_or(0);
        let changed = id != self.particle_preview_id;
        let (struct_ver, ps_ver, any_ps) = {
            let scene = self.scene();
            (
                scene.structure_version(),
                scene.component_type_version::<ParticleSystem>(),
                !scene.view::<ParticleSystem>().is_empty(),
            )
        };
        if !changed
            && !self.particle_preview_live
            && (!any_ps || (struct_ver == self.particle_preview_struct_ver && ps_ver == self.particle_preview_ps_ver))
        {
            return;
        }
        let mut scene = self.scene_mut();
        let mut systems = Vec::new();
        if let Some(root) = sel
            && any_ps
        {
            let mut stack = vec![root];
            while let Some(g) = stack.pop() {
                if let Some(c) = scene.find_component::<ParticleSystem>(g) {
                    systems.push((c, g));
                }
                stack.extend(scene.transform(g).children().iter().copied());
            }
        }
        if changed && (self.particle_preview_live || !systems.is_empty()) {
            // Selection changed: silence systems that were previewed, start the new ones.
            if self.particle_preview_live {
                let all: Vec<ObjectId> = scene.view::<ParticleSystem>().to_vec();
                for c in all {
                    if let Some(ps) = scene.get_as_mut::<ParticleSystem>(c) {
                        ps.stop(true);
                    }
                }
            }
            for &(c, g) in &systems {
                let emitter = EmitterTransform::of(&scene, g);
                if let Some(ps) = scene.get_as_mut::<ParticleSystem>(c)
                    && ps.play_on_awake
                {
                    ps.play(Some(&emitter));
                }
            }
        }
        let live = !systems.is_empty();
        if live {
            let gravity = self.engine.physics().borrow().gravity;
            let wind = WindZone::collect(&scene);
            let dt = self.delta_time;
            for (c, g) in systems {
                let emitter = EmitterTransform::of(&scene, g);
                if let Some(ps) = scene.get_as_mut::<ParticleSystem>(c) {
                    ps.simulate(dt, gravity, Some(&wind), Some(&emitter));
                }
            }
        }
        drop(scene);
        self.particle_preview_id = id;
        self.particle_preview_live = live;
        self.particle_preview_struct_ver = struct_ver;
        self.particle_preview_ps_ver = ps_ver;
    }

    /// Duplicates the selection (each copy right below its original); the copies become the selection.
    pub fn duplicate_selection(&mut self) {
        let objs = self.selected_objects();
        let created: Vec<ObjectId> = objs.into_iter().filter_map(|g| self.duplicate_object(g)).collect();
        if let Some((&first, rest)) = created.split_first() {
            self.selected = first;
            self.extra_selection = rest.to_vec();
        }
    }

    /// A copy of an object and its children, right below the original.
    pub fn duplicate_object(&mut self, go: ObjectId) -> Option<ObjectId> {
        let clone = {
            let mut scene = self.scene_mut();
            let doc = zengine_scene::SceneSerializer::save_subtree(&mut scene, go, true);
            let parent = scene.transform(go).parent();
            let roots = zengine_scene::SceneSerializer::instantiate(&mut scene, &doc, parent);
            let clone = *roots.first()?;
            let prefab_root = scene.get(go).is_some_and(|g| g.prefab_root);
            if !prefab_root {
                // A copy of a part of a prefab instance is just a set of new objects.
                let mut stack = vec![clone];
                while let Some(o) = stack.pop() {
                    if let Some(g) = scene.get_mut(o) {
                        g.prefab_asset.clear();
                        g.prefab_source = 0;
                        g.prefab_root = false;
                        g.prefab_overrides.clear();
                        g.prefab_removed.clear();
                    }
                    stack.extend(scene.transform(o).children().iter().copied());
                }
            }
            if parent.is_none() {
                let (p, r, s) = {
                    let t = scene.transform(go);
                    (t.local_position, t.local_rotation, t.local_scale)
                };
                let mut t = scene.transform_mut(clone);
                t.local_position = p;
                t.local_rotation = r;
                t.local_scale = s;
            }
            // Place right below the original.
            let index = scene.sibling_index(go).map(|i| i + 1);
            scene.set_parent(clone, parent, false, index);
            clone
        };
        self.select(clone);
        self.mark_changed("Duplicate");
        Some(clone)
    }

    /// Places a prefab or model asset (or a custom-imported asset's main mesh) in the scene, selected.
    pub fn instantiate_prefab_asset(&mut self, path: &str, parent: Option<ObjectId>) -> Option<ObjectId> {
        let rec = self.db().find_by_path(path).cloned()?;
        let guid = rec.guid.to_string();
        if rec.asset_type == zengine_assets::AssetType::Custom {
            // Custom-imported asset: an object with its main mesh and first material.
            let manifest = self.db().import_manifest(&guid);
            let (mut mesh, mut material) = (String::new(), String::new());
            if let Some(m) = manifest.as_ref() {
                let main = m.get("main").and_then(|v| v.as_str()).unwrap_or("");
                for o in m.get("objects").and_then(|o| o.as_array()).into_iter().flatten() {
                    let kind = o.get("kind").and_then(|v| v.as_str()).unwrap_or("");
                    let id = o.get("id").and_then(|v| v.as_str()).unwrap_or("");
                    if kind == "mesh" && (mesh.is_empty() || id == main) {
                        mesh = format!("{guid}#{id}");
                    }
                    if kind == "material" && material.is_empty() {
                        material = format!("{guid}#{id}");
                    }
                }
            }
            if mesh.is_empty() {
                self.set_status(&format!("{path} has no mesh to place in the scene"), 0);
                return None;
            }
            let name =
                std::path::Path::new(path).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
            let go = {
                let mut scene = self.scene_mut();
                let go = scene.create(&name, parent);
                if let Some(c) = scene.add_component(go, "MeshRenderer")
                    && let Some(mr) = scene.get_as_mut::<MeshRenderer>(c)
                {
                    mr.mesh = mesh;
                    mr.material = if material.is_empty() { "builtin:Default".into() } else { material };
                }
                go
            };
            self.select(go);
            self.mark_changed("Instantiate");
            return Some(go);
        }
        let root = {
            let mut db = self.engine.db().borrow_mut();
            let mut scene = self.engine.scene().borrow_mut();
            match rec.asset_type {
                zengine_assets::AssetType::Model => zengine_anim::instantiate_model(&mut db, &mut scene, &guid, parent),
                zengine_assets::AssetType::Prefab => {
                    zengine_assets::prefab::instantiate(&mut db, &mut scene, &guid, parent)
                }
                _ => return None,
            }
        };
        let Some(root) = root else {
            self.set_status(&format!("Could not instantiate {path}"), 0);
            return None;
        };
        self.select(root);
        self.mark_changed("Instantiate Prefab");
        Some(root)
    }

    pub fn delete_selected(&mut self) {
        let objs = self.selected_objects();
        if objs.is_empty() {
            return;
        }
        {
            let mut scene = self.scene_mut();
            for id in objs {
                if scene.is_alive(id) {
                    scene.destroy_immediate(id);
                }
            }
        }
        self.selected = 0;
        self.extra_selection.clear();
        self.mark_changed("Delete Object");
    }

    // ------------------------------------------------------------------ clipboard

    /// Whether object commands (copy, paste, select all) apply: the Scene view or the Hierarchy is in use and no
    /// asset is selected.
    pub fn objects_context(&self) -> bool {
        let focused = crate::dock::with_dock(|d| d.focused_key().to_string());
        self.selected_asset.is_empty() && (self.scene_focused || self.scene_hovered || focused == "Hierarchy")
    }

    /// Whether asset commands (copy, paste) apply: an asset is selected, or the Project browser or the Content
    /// Drawer is in use. The drawer is not a dock window: it counts while it is open (it takes the keys).
    pub fn assets_context(&self) -> bool {
        let focused = crate::dock::with_dock(|d| d.focused_key().to_string());
        !self.selected_asset.is_empty() || self.content_drawer_open() || focused == "Project"
    }

    /// Edit > Copy for either context: the selected asset, else the selected objects.
    pub fn copy_command(&mut self) {
        if !self.selected_asset.is_empty() {
            let path = self.selected_asset.clone();
            self.copy_assets_to_clipboard(&[path], false);
        } else if self.objects_context() {
            self.copy_selection();
        }
    }

    /// Edit > Cut for either context (a cut asset stays in place until it is pasted).
    pub fn cut_command(&mut self) {
        if !self.selected_asset.is_empty() {
            let path = self.selected_asset.clone();
            self.copy_assets_to_clipboard(&[path], true);
        } else if self.objects_context() {
            self.cut_selection();
        }
    }

    /// Edit > Paste for either context: into the Project window's folder, else the scene objects.
    pub fn paste_command(&mut self) {
        if self.assets_context() && self.clipboard_has_assets() {
            let folder = self.current_folder.clone();
            self.paste_assets_into(&folder);
        } else if self.objects_context() {
            self.paste_objects();
        }
    }

    /// Edit > Copy: the selected objects (with their children) go to the clipboard as text. Returns how many.
    pub fn copy_selection(&mut self) -> usize {
        let objs = self.selected_objects();
        if objs.is_empty() {
            return 0;
        }
        let items: Vec<Json> = {
            let mut scene = self.scene_mut();
            objs.iter()
                .map(|&g| {
                    let doc = zengine_scene::SceneSerializer::save_subtree(&mut scene, g, true);
                    let t = scene.transform(g);
                    let (p, r, s) = (t.local_position, t.local_rotation, t.local_scale);
                    serde_json::json!({
                        "doc": doc,
                        "position": [p.x, p.y, p.z],
                        "rotation": [r.x, r.y, r.z, r.w],
                        "scale": [s.x, s.y, s.z],
                    })
                })
                .collect()
        };
        let n = items.len();
        let text = serde_json::json!({"format": OBJECTS_CLIPBOARD_FORMAT, "objects": items});
        gui::set_clipboard_text(&serde_json::to_string(&text).unwrap_or_default());
        self.set_status(&format!("Copied {n} object{}", if n == 1 { "" } else { "s" }), 0);
        n
    }

    /// Edit > Cut: copy, then delete.
    pub fn cut_selection(&mut self) {
        if self.editing() && self.copy_selection() > 0 {
            self.delete_selected();
            self.change_label = "Cut".into();
        }
    }

    /// Whether the clipboard holds copied objects.
    pub fn clipboard_has_objects(&self) -> bool {
        gui::clipboard_text().contains(OBJECTS_CLIPBOARD_FORMAT)
    }

    /// Edit > Paste: the copied objects as siblings right below the selection (at the root when nothing is
    /// selected); the pasted objects become the selection. Returns how many.
    pub fn paste_objects(&mut self) -> usize {
        if !self.editing() {
            return 0;
        }
        let Ok(j) = serde_json::from_str::<Json>(&gui::clipboard_text()) else { return 0 };
        if j.get("format").and_then(|f| f.as_str()) != Some(OBJECTS_CLIPBOARD_FORMAT) {
            return 0;
        }
        let items = j.get("objects").and_then(|o| o.as_array()).cloned().unwrap_or_default();
        let anchor = self.selected_object();
        let f = |v: Option<&Json>, i: usize, d: f32| {
            v.and_then(|a| a.get(i)).and_then(|x| x.as_f64()).map_or(d, |x| x as f32)
        };
        let created: Vec<ObjectId> = {
            let mut scene = self.scene_mut();
            let parent = anchor.and_then(|a| scene.transform(a).parent());
            let mut index = anchor.and_then(|a| scene.sibling_index(a)).map(|i| i + 1);
            let mut out = Vec::new();
            for it in &items {
                let Some(doc) = it.get("doc") else { continue };
                let roots = zengine_scene::SceneSerializer::instantiate(&mut scene, doc, parent);
                let Some(&root) = roots.first() else { continue };
                let (p, r, s) = (it.get("position"), it.get("rotation"), it.get("scale"));
                {
                    let mut t = scene.transform_mut(root);
                    t.local_position = Vec3::new(f(p, 0, 0.0), f(p, 1, 0.0), f(p, 2, 0.0));
                    t.local_rotation = Quat { x: f(r, 0, 0.0), y: f(r, 1, 0.0), z: f(r, 2, 0.0), w: f(r, 3, 1.0) };
                    t.local_scale = Vec3::new(f(s, 0, 1.0), f(s, 1, 1.0), f(s, 2, 1.0));
                }
                scene.set_parent(root, parent, false, index);
                index = index.map(|i| i + 1);
                out.push(root);
            }
            out
        };
        let Some((&first, rest)) = created.split_first() else { return 0 };
        self.select(first);
        self.extra_selection = rest.to_vec();
        self.mark_changed("Paste");
        let n = created.len();
        self.set_status(&format!("Pasted {n} object{}", if n == 1 { "" } else { "s" }), 0);
        n
    }

    /// Edit > Select All: every object of the Hierarchy (as listed, expanded rows only), else every root object.
    pub fn select_all_objects(&mut self) {
        let mut all: Vec<ObjectId> = self.hierarchy_order_prev.clone();
        {
            let scene = self.scene();
            all.retain(|&id| scene.is_alive(id));
            if all.is_empty() {
                all = scene.roots().to_vec();
            }
        }
        let Some((&first, rest)) = all.split_first() else { return };
        self.selected_asset.clear();
        self.selected = first;
        self.extra_selection = rest.to_vec();
    }

    /// Edit > Deselect All.
    pub fn deselect_all(&mut self) {
        self.selected = 0;
        self.extra_selection.clear();
        self.selected_asset.clear();
    }

    /// Frames the selection in the Scene view.
    pub fn focus_selection(&mut self) {
        let Some(go) = self.selected_object() else { return };
        let (mut center, mut radius) = (self.scene().position(go), 1.0f32);
        let b = {
            let mut db = self.engine.db().borrow_mut();
            let mut scene = self.engine.scene().borrow_mut();
            zengine_assets::hierarchy_bounds(&mut db, &mut scene, go)
        };
        if let Some(b) = b {
            center = b.center();
            radius = b.extents().length().max(0.5);
        }
        let dist = radius / (self.cam.fov * 0.5 * zengine_math::DEG2RAD).tan() * 1.2;
        self.cam.look_around(center, dist.max(1.5));
    }

    /// Ctrl+G: a new empty object at the centre of the selection becomes the parent of the selected objects.
    pub fn group_selection(&mut self) {
        let mut ids = self.extra_selection.clone();
        if self.selected != 0 {
            ids.insert(0, self.selected);
        }
        let group = {
            let mut scene = self.scene_mut();
            let objs: Vec<ObjectId> = ids.into_iter().filter(|&id| scene.is_alive(id)).collect();
            if objs.is_empty() {
                return;
            }
            // Keep only the top-most selected objects (children move with their parent).
            let roots: Vec<ObjectId> = objs
                .iter()
                .copied()
                .filter(|&g| !objs.iter().any(|&o| o != g && scene.is_descendant_of(g, o)))
                .collect();
            let mut center = roots.iter().fold(Vec3::default(), |c, &g| c + scene.position(g));
            center *= 1.0 / roots.len() as f32;
            let mut parent = scene.transform(roots[0]).parent();
            // Mixed parents: group at the root.
            if roots.iter().any(|&g| scene.transform(g).parent() != parent) {
                parent = None;
            }
            let group = scene.create("Group", parent);
            scene.set_position(group, center);
            for &g in &roots {
                scene.set_parent(g, Some(group), true, None);
            }
            group
        };
        self.select(group);
        self.mark_changed("Group Objects");
    }

    // ------------------------------------------------------------------ scenes

    /// A new scene with a camera and a directional light.
    pub fn new_scene_with_defaults(&mut self) {
        self.engine.new_scene("Untitled");
        {
            let mut scene = self.scene_mut();
            let cam = scene.create("Main Camera", None);
            if let Some(g) = scene.get_mut(cam) {
                g.tag = "MainCamera".into();
            }
            scene.transform_mut(cam).local_position = Vec3::new(0.0, 1.5, -6.0);
            scene.add_component(cam, "Camera");
            let sun = scene.create("Directional Light", None);
            scene.transform_mut(sun).local_rotation = Quat::euler(Vec3::new(50.0, -30.0, 0.0));
            scene.add_component(sun, "Light");
        }
        self.selected = 0;
        self.reset_undo();
        self.engine.clear_scene_dirty();
    }

    pub fn save_current_scene(&mut self, save_as: bool) {
        // Never save the previewed state.
        self.stop_timeline_preview();
        if self.stage.active && !save_as {
            self.save_prefab_stage();
            return;
        }
        if !self.editing() {
            self.set_status("Stop Play Mode before saving", 0);
            return;
        }
        // Never persist a posed animation preview.
        self.stop_animation_preview();
        let (cur_path, name) = {
            let s = self.scene();
            (s.path.clone(), s.name.clone())
        };
        let mut path = cur_path.clone();
        if path.is_empty() || save_as {
            let base = if name.is_empty() { "Untitled".to_string() } else { name };
            let db = self.db();
            path = db.unique_path("Assets/Scenes", &base, ".scene");
            if save_as && !cur_path.is_empty() {
                path = db.unique_path("Assets/Scenes", &format!("{base} Copy"), ".scene");
            }
        }
        if self.engine.save_scene(&path) {
            self.set_status(&format!("Saved {path}"), 0);
            self.clear_scene_backup();
        }
    }

    fn recent_scenes_file(&self) -> std::path::PathBuf {
        self.project_root.join("Library").join("RecentScenes.json")
    }

    fn load_recent_scenes(&mut self) {
        if self.recent_scenes_loaded {
            return;
        }
        self.recent_scenes_loaded = true;
        let text = zengine_core::files::read_text_file(self.recent_scenes_file()).unwrap_or_default();
        self.recent_scene_list = serde_json::from_str::<Vec<String>>(&text).unwrap_or_default();
    }

    fn save_recent_scenes(&self) {
        if self.ephemeral {
            return;
        }
        let text = serde_json::to_string_pretty(&self.recent_scene_list).unwrap_or_default();
        let _ = zengine_core::files::write_text_file(self.recent_scenes_file(), &text);
    }

    /// Recently opened scenes that still exist, most recent first.
    pub fn recent_scenes(&mut self) -> Vec<String> {
        self.load_recent_scenes();
        let root = self.project_root.clone();
        self.recent_scene_list.iter().filter(|p| root.join(p).is_file()).cloned().collect()
    }

    pub fn clear_recent_scenes(&mut self) {
        self.load_recent_scenes();
        self.recent_scene_list.clear();
        self.save_recent_scenes();
    }

    /// Records the open scene in the recent list when it changes (opened, saved under a new name).
    pub fn track_recent_scene(&mut self) {
        let path = self.scene().path.clone();
        if path == self.last_scene_path {
            return;
        }
        self.last_scene_path = path.clone();
        if path.is_empty() || self.stage.active {
            return;
        }
        self.load_recent_scenes();
        self.recent_scene_list.retain(|p| *p != path);
        self.recent_scene_list.insert(0, path);
        self.recent_scene_list.truncate(10);
        self.save_recent_scenes();
    }

    /// Opens a scene, asking about unsaved changes first.
    pub fn request_open_scene(&mut self, path: &str) {
        if !self.editing() {
            self.set_status("Stop Play Mode before opening another scene", 0);
            return;
        }
        if self.stage.active && !self.close_prefab_stage(false) {
            return;
        }
        self.stop_timeline_preview();
        if self.engine.scene_dirty() {
            self.pending_open_scene = path.to_string();
            self.dialog = Dialog::UnsavedChanges;
            return;
        }
        if self.engine.open_scene(path) {
            self.selected = 0;
            self.reset_undo();
        }
    }

    /// After the "unsaved changes" dialog: exit, new scene or the scene that was asked for.
    pub fn proceed_after_unsaved(&mut self) {
        if self.pending_exit {
            self.exit_requested = true;
            if let Some(w) = self.window.as_mut() {
                w.request_close();
            }
        } else if self.pending_open_scene == "<new>" {
            self.new_scene_with_defaults();
        } else if !self.pending_open_scene.is_empty() {
            let p = self.pending_open_scene.clone();
            if self.engine.open_scene(&p) {
                self.selected = 0;
                self.reset_undo();
            }
        }
        self.pending_open_scene.clear();
        self.pending_exit = false;
        self.dialog = Dialog::None;
    }

    /// File > New Scene (asks about unsaved changes).
    pub fn new_scene_command(&mut self) {
        if !self.editing() {
            return;
        }
        if self.engine.scene_dirty() {
            self.pending_open_scene = "<new>".into();
            self.dialog = Dialog::UnsavedChanges;
        } else {
            self.new_scene_with_defaults();
        }
    }

    // ------------------------------------------------------------------ play mode

    pub fn enter_play(&mut self) {
        if !self.editing() {
            return;
        }
        if self.stage.active {
            self.set_status("Leave Prefab Mode to enter Play Mode", 0);
            return;
        }
        self.stop_timeline_preview();
        self.stop_animation_preview();
        if self.prefs.console_clear_on_play {
            zengine_core::log::clear();
        }
        // Awake and OnEnable may use compute shaders: the renderer is lent to scripts meanwhile
        // (and lazily initialized in headless daemon mode only if a script touches the GPU).
        let e = self.engine.clone();
        let allow_lazy = self.headless_daemon();
        let entered = if self.renderer.is_some() || allow_lazy {
            let apis = self.prefs.graphics_apis.clone();
            let renderer_slot = &mut self.renderer;
            let graphics_active = &mut self.graphics_active;
            let mut lend_err: Option<String> = None;
            let ok = zengine_engine::bridge::lend_renderer_lazy(
                || {
                    if renderer_slot.is_none() && allow_lazy {
                        match zengine_render::Renderer::headless_for(&apis) {
                            Ok(r) => {
                                *graphics_active = r.description();
                                *renderer_slot = Some(r);
                            }
                            Err(err) => {
                                lend_err = Some(err);
                                return None;
                            }
                        }
                    }
                    renderer_slot.as_mut().map(std::ptr::NonNull::from)
                },
                || e.enter_play(),
            );
            if let Some(err) = lend_err {
                zengine_core::log_error!("Lazy headless renderer failed: {err}");
            }
            ok
        } else {
            e.enter_play()
        };
        if entered {
            self.focus_window("Game");
            self.set_status("Play Mode", 0);
        } else {
            self.set_status("Cannot enter Play Mode — check the Console", 0);
        }
    }

    pub fn exit_play(&mut self) {
        if self.editing() {
            return;
        }
        self.engine.exit_play();
        if !self.scene().is_alive(self.selected) {
            self.selected = 0;
        }
        self.reset_undo();
        self.pending_commit = false;
    }

    /// Edit/Play: enters or leaves Play mode.
    pub fn toggle_play(&mut self) {
        if self.editing() {
            self.enter_play();
        } else {
            self.exit_play();
        }
    }

    pub fn toggle_pause(&mut self) {
        let st = self.engine.state();
        if st != PlayState::Edit {
            self.engine.set_paused(st != PlayState::Paused);
        }
    }

    pub fn step_frame(&mut self) {
        let st = self.engine.state();
        if st == PlayState::Edit {
            return;
        }
        if st != PlayState::Paused {
            self.engine.set_paused(true);
        }
        self.engine.request_step();
    }

    // ------------------------------------------------------------------ crash safety

    /// Unsaved scene changes are backed up here and offered back after a crash.
    pub fn recovery_file(&self) -> std::path::PathBuf {
        self.project_root.join("Temp").join("Recovery").join("scene.json")
    }

    // A previous session's file belongs to the user until they answer the recovery prompt.
    fn can_write_backup(&self) -> bool {
        self.owns_backup || matches!(self.recovery_file().try_exists(), Ok(false))
    }

    fn finish_backup(&mut self) {
        if let Some(task) = self.backup_task.take() {
            if task.join().unwrap_or(false) {
                self.owns_backup = true;
            } else {
                self.last_backup_version = u64::MAX;
            }
        }
    }

    pub fn backup_scene(&mut self) {
        self.finish_backup();
        if !self.can_write_backup() {
            return;
        }
        let (path, name, ver) = {
            let s = self.scene();
            (s.path.clone(), s.name.clone(), s.content_version())
        };
        let time =
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
        let doc = serde_json::json!({"path": path, "name": name, "time": time, "scene": self.scene_snapshot()});
        if let Ok(text) = serde_json::to_string(&doc)
            && zengine_core::files::write_text_file(self.recovery_file(), &text).is_ok()
        {
            self.last_backup_version = ver;
            self.owns_backup = true;
        }
    }

    /// Periodic 30-second crash-recovery backup: skips unchanged dirty scenes and performs JSON stringification
    /// and disk write on a worker thread so large scenes never stall the main thread.
    pub fn backup_scene_async(&mut self) {
        if self.backup_task.as_ref().is_some_and(|task| !task.is_finished()) {
            return;
        }
        self.finish_backup();
        if !self.can_write_backup() {
            return;
        }
        let (path, name, ver) = {
            let s = self.scene();
            (s.path.clone(), s.name.clone(), s.content_version())
        };
        if ver == self.last_backup_version {
            return;
        }
        let time =
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
        let snapshot = self.scene_snapshot();
        let recovery_path = self.recovery_file();
        self.last_backup_version = ver;
        self.backup_task = Some(std::thread::spawn(move || {
            let doc = serde_json::json!({"path": path, "name": name, "time": time, "scene": snapshot});
            serde_json::to_string(&doc)
                .is_ok_and(|text| zengine_core::files::write_text_file(recovery_path, &text).is_ok())
        }));
    }

    pub fn clear_scene_backup(&mut self) {
        self.finish_backup();
        if std::mem::take(&mut self.owns_backup) {
            let _ = std::fs::remove_file(self.recovery_file());
            self.last_backup_version = u64::MAX;
        }
    }

    pub fn offer_scene_recovery(&mut self) {
        if self.batch || self.args.headless || self.window.is_none() || !platform::has_dialog_owner() {
            return;
        }
        let Ok(text) = zengine_core::files::read_text_file(self.recovery_file()) else { return };
        let Ok(doc) = serde_json::from_str::<Json>(&text) else { return };
        if !doc["scene"].is_object() {
            return;
        }
        let mut name = doc.get("path").and_then(|v| v.as_str()).unwrap_or("").to_string();
        if name.is_empty() {
            name = doc.get("name").and_then(|v| v.as_str()).unwrap_or("Untitled").to_string();
        }
        let secs = doc.get("time").and_then(|v| v.as_i64()).unwrap_or(0);
        let when = platform::local_time_text(secs, "%Y-%m-%d %H:%M");
        let msg = format!(
            "ZEngine Editor did not close properly last time.\n\nRecover the unsaved changes to scene '{name}' (backed up {when})?"
        );
        match platform::message_box("Recover scene", &msg, platform::Buttons::YesNo) {
            platform::Answer::Yes => {}
            platform::Answer::No => {
                self.owns_backup = true;
                self.clear_scene_backup();
                return;
            }
            _ => return,
        }
        if self.restore_scene(&doc["scene"]) {
            self.owns_backup = true;
            self.scene_mut().path = doc.get("path").and_then(|v| v.as_str()).unwrap_or("").to_string();
            self.engine.mark_scene_dirty();
            self.reset_undo();
            self.set_status(&format!("Recovered unsaved changes to {name}"), 0);
        }
    }

    pub fn show_pending_crash_reports(&mut self) {
        let dir = platform::user_data_dir().join("Crashes");
        let reports = zengine_platform::crash::pending_crash_reports(&dir);
        let Some(r) = reports.last() else { return };
        if self.ephemeral {
            return;
        }
        let summary = r.summary.split("\nStack:").next().unwrap_or(&r.summary).trim_end();
        let msg = format!(
            "ZEngine Editor closed unexpectedly.\n\n{summary}\n\nThe report was saved to:\n{}\n\nNothing was sent anywhere. Open the folder?",
            r.folder.display()
        );
        if platform::message_box("Crash report", &msg, platform::Buttons::YesNo) == platform::Answer::Yes {
            platform::open_with_shell(&r.folder);
        }
        zengine_platform::crash::acknowledge_crash_reports(&dir);
        log_info!("Acknowledged {} crash report(s)", reports.len());
    }
}
