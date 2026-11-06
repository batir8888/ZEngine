//! Editing stages (C++ `Stages.cpp`, FR-SV-10): Prefab Mode edits a prefab asset in isolation (the open scene is
//! kept aside and restored, instances update when the prefab is saved), and the preview stage renders assets in
//! the Inspector.

use zengine_assets::{AssetRecord, AssetType};
use zengine_core::{Json, ObjectId};
use zengine_math::{DEG2RAD, Mat4, Quat, Vec2, Vec3};
use zengine_render::{RenderTarget, ViewParams};
use zengine_scene::Scene;
use zengine_scene::components::{Light, MeshRenderer};

use crate::app::{Dialog, EditorApp, EditorCamera};
use crate::imtk::ui;
use crate::undo::UndoStack;

/// Prefab Mode: the prefab being edited and the scene kept aside.
#[derive(Default)]
pub struct PrefabStage {
    pub active: bool,
    pub auto_save: bool,
    pub path: String,
    pub asset_ref: String,
    pub root: ObjectId,
    pub light: ObjectId,
    pub outer_scene: Json,
    pub outer_path: String,
    pub outer_name: String,
    pub outer_dirty: bool,
    pub outer_selected: ObjectId,
    pub outer_cam: EditorCamera,
    pub outer_undo: UndoStack,
}

/// The asset preview of the Inspector.
pub struct PreviewStage {
    pub key: String,
    pub scene: Option<Scene>,
    pub center: Vec3,
    pub radius: f32,
    pub yaw: f32,
    pub pitch: f32,
    pub target: Option<RenderTarget>,
}

impl Default for PreviewStage {
    fn default() -> Self {
        Self {
            key: String::new(),
            scene: None,
            center: Vec3::default(),
            radius: 1.0,
            yaw: 30.0,
            pitch: 20.0,
            target: None,
        }
    }
}

impl EditorApp {
    pub fn open_prefab_stage(&mut self, path: &str) {
        if !self.editing() {
            self.set_status("Stop Play Mode before editing a prefab", 0);
            return;
        }
        let rec = self.db().find_by_path(path).cloned();
        let Some(rec) = rec.filter(|r| r.asset_type == AssetType::Prefab) else { return };
        if self.stage.active {
            if self.stage.path == path {
                return;
            }
            // Unsaved changes: asked first.
            if !self.close_prefab_stage(false) {
                return;
            }
        }
        self.stop_animation_preview();
        let outer = self.scene_snapshot();
        let (outer_path, outer_name) = {
            let s = self.scene();
            (s.path.clone(), s.name.clone())
        };
        self.stage = PrefabStage {
            outer_scene: outer,
            outer_path,
            outer_name,
            outer_dirty: self.engine.scene_dirty(),
            outer_selected: self.selected,
            outer_cam: self.cam,
            ..Default::default()
        };
        std::mem::swap(&mut self.stage.outer_undo, &mut self.undo);
        let guid = rec.guid.to_string();
        let (root, light) = {
            let mut db = self.engine.db().borrow_mut();
            let mut scene = self.engine.scene().borrow_mut();
            scene.clear();
            scene.path.clear();
            scene.name =
                std::path::Path::new(path).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
            // Neutral environment: one directional light that is not part of the prefab.
            let light = scene.create("Prefab Stage Light", None);
            if let Some(c) = scene.add_component(light, "Light")
                && let Some(l) = scene.get_as_mut::<Light>(c)
            {
                l.light_type = 0;
            }
            scene.transform_mut(light).local_rotation = Quat::euler(Vec3::new(50.0, -30.0, 0.0));
            (zengine_assets::prefab::instantiate(&mut db, &mut scene, &guid, None), light)
        };
        let Some(root) = root else {
            self.set_status(&format!("Could not open {path}"), 0);
            let outer = std::mem::take(&mut self.stage.outer_scene);
            self.restore_scene(&outer);
            {
                let mut s = self.scene_mut();
                s.path = self.stage.outer_path.clone();
                s.name = self.stage.outer_name.clone();
            }
            std::mem::swap(&mut self.stage.outer_undo, &mut self.undo);
            self.stage = PrefabStage::default();
            return;
        };
        self.stage.active = true;
        self.stage.path = path.to_string();
        self.stage.asset_ref = guid;
        self.stage.root = root;
        self.stage.light = light;
        self.reset_undo();
        self.engine.clear_scene_dirty();
        self.select(root);
        self.focus_selection();
        self.set_status(&format!("Prefab Mode: {path}"), 0);
    }

    pub fn save_prefab_stage(&mut self) {
        if !self.stage.active {
            return;
        }
        let root = self.stage.root;
        if !self.scene().is_alive(root) {
            self.set_status("The prefab root was deleted; nothing saved", 0);
            return;
        }
        let ok = {
            let mut db = self.engine.db().borrow_mut();
            let mut scene = self.engine.scene().borrow_mut();
            zengine_assets::prefab::apply(&mut db, &mut scene, root)
        };
        if ok {
            self.engine.clear_scene_dirty();
            let msg = format!("Saved prefab {}", self.stage.path);
            self.set_status(&msg, 0);
        } else {
            let msg = format!("Could not save {}", self.stage.path);
            self.set_status(&msg, 0);
        }
    }

    /// Leaves Prefab Mode. Returns false when the user has to decide about unsaved changes first (a dialog is
    /// shown).
    pub fn close_prefab_stage(&mut self, discard: bool) -> bool {
        if !self.stage.active {
            return true;
        }
        if self.engine.scene_dirty() && !discard {
            if self.stage.auto_save {
                self.save_prefab_stage();
            } else {
                self.dialog = Dialog::PrefabUnsaved;
                return false;
            }
        }
        let outer = std::mem::take(&mut self.stage.outer_scene);
        {
            let mut db = self.engine.db().borrow_mut();
            let mut scene = self.engine.scene().borrow_mut();
            zengine_assets::prefab::load_scene(&mut db, &mut scene, &outer);
            scene.path = self.stage.outer_path.clone();
            scene.name = self.stage.outer_name.clone();
            // Instances follow the edited prefab.
            zengine_assets::prefab::sync_all(&mut db, &mut scene);
        }
        if self.stage.outer_dirty {
            self.engine.mark_scene_dirty();
        } else {
            self.engine.clear_scene_dirty();
        }
        std::mem::swap(&mut self.stage.outer_undo, &mut self.undo);
        self.cam = self.stage.outer_cam;
        let sel = self.stage.outer_selected;
        self.stage = PrefabStage::default();
        let alive = self.scene().is_alive(sel);
        self.select(if alive { sel } else { 0 });
        self.set_status("Left Prefab Mode", 0);
        true
    }

    /// The Prefab Mode breadcrumb (immediate-mode items; `compact`: no Save / Auto Save).
    pub fn draw_stage_bar(&mut self, compact: bool) {
        if !self.stage.active || !ui::active() {
            return;
        }
        if ui::small_button("< Back") {
            self.close_prefab_stage(false);
        }
        ui::same_line();
        if !compact {
            let outer =
                if self.stage.outer_name.is_empty() { "Untitled".to_string() } else { self.stage.outer_name.clone() };
            ui::text_disabled(&format!("{outer}  >"));
            ui::same_line();
        }
        let variant = {
            let r = self.stage.asset_ref.clone();
            !zengine_assets::prefab::base_of(&mut self.db(), &r).is_empty()
        };
        let name = self.scene().name.clone();
        ui::text(&format!(
            "{name} ({}){}",
            if variant { "Prefab Variant" } else { "Prefab" },
            if self.engine.scene_dirty() { "*" } else { "" }
        ));
        if compact {
            return;
        }
        ui::same_line();
        if ui::small_button("Save") {
            self.save_prefab_stage();
        }
        ui::same_line();
        ui::checkbox("Auto Save", &mut self.stage.auto_save);
    }

    /// Renders a mesh, material, model or prefab into a small target shown by an immediate-mode item; drag to
    /// orbit.
    pub fn draw_asset_preview(&mut self, rec: &AssetRecord) {
        let r = rec.guid.to_string();
        // Prefabs change while the editor runs (Prefab Mode, nested assets): the preview follows their stamp.
        let key =
            if rec.asset_type == AssetType::Prefab { format!("{r}@{}", self.db().prefab_stamp(&r)) } else { r.clone() };
        if self.preview.key != key {
            self.preview.key = key;
            self.preview.yaw = 30.0;
            self.preview.pitch = 20.0;
            let mut s = Scene::new();
            let light = s.create("Light", None);
            if let Some(c) = s.add_component(light, "Light")
                && let Some(l) = s.get_as_mut::<Light>(c)
            {
                l.light_type = 0;
            }
            s.transform_mut(light).local_rotation = Quat::euler(Vec3::new(45.0, -40.0, 0.0));
            let mut db = self.engine.db().borrow_mut();
            match rec.asset_type {
                AssetType::Mesh | AssetType::Material => {
                    let go = s.create(if rec.asset_type == AssetType::Mesh { "Mesh" } else { "Sphere" }, None);
                    if let Some(c) = s.add_component(go, "MeshRenderer")
                        && let Some(mr) = s.get_as_mut::<MeshRenderer>(c)
                    {
                        if rec.asset_type == AssetType::Mesh {
                            mr.mesh = r.clone();
                            mr.material = "builtin:Default".into();
                        } else {
                            mr.mesh = "builtin:Sphere".into();
                            mr.material = r.clone();
                        }
                    }
                }
                AssetType::Model => {
                    zengine_anim::instantiate_model(&mut db, &mut s, &r, None);
                }
                AssetType::Prefab => {
                    zengine_assets::prefab::instantiate(&mut db, &mut s, &r, None);
                }
                _ => {}
            }
            let mut b: Option<zengine_math::Aabb> = None;
            let ids: Vec<ObjectId> = s.objects().to_vec();
            for id in ids {
                if let Some(ob) = zengine_assets::object_bounds(&mut db, &mut s, id) {
                    b = Some(match b {
                        Some(mut x) => {
                            x.encapsulate(&ob);
                            x
                        }
                        None => ob,
                    });
                }
            }
            self.preview.center = b.map_or(Vec3::default(), |b| b.center());
            self.preview.radius = b.map_or(1.0, |b| b.extents().length().max(0.1));
            self.preview.scene = Some(s);
        }
        if self.preview.scene.is_none() || self.renderer.is_none() {
            return;
        }
        let size = ui::content_region_avail().x.min(256.0);
        let px = (size as u32).max(32);
        let renderer = self.renderer.as_mut().expect("renderer");
        let mut rt = self.preview.target.take().unwrap_or_else(|| renderer.create_render_target(px, px));
        renderer.resize_render_target(&mut rt, px, px);
        let rot = Quat::euler(Vec3::new(self.preview.pitch, self.preview.yaw, 0.0));
        let fwd = rot.rotate(Vec3::new(0.0, 0.0, 1.0));
        let radius = self.preview.radius;
        let dist = radius / (25.0 * DEG2RAD).tan() * 1.1;
        let cam = self.preview.center - fwd * dist;
        let vp = ViewParams {
            camera_pos: cam,
            view: Mat4::look_at_lh(cam, self.preview.center, Vec3::new(0.0, 1.0, 0.0)),
            proj: Mat4::perspective_fov_lh(50.0 * DEG2RAD, 1.0, (dist - radius * 2.0).max(0.01), dist + radius * 2.0),
            clear_color: zengine_math::Color::rgba(0.16, 0.17, 0.19, 1.0),
            use_skybox: false,
            draw_debug_lines: false,
            ..Default::default()
        };
        // Previews do not count in the views' statistics.
        let keep = *renderer.stats();
        {
            let mut db = self.engine.db().borrow_mut();
            renderer.render_scene(&mut db, self.preview.scene.as_mut().expect("scene"), &vp, &mut rt);
        }
        renderer.restore_stats(keep);
        let tex = crate::host::view_texture(&rt.unorm_view);
        self.preview.target = Some(rt);
        ui::separator_text("Preview");
        let d = ui::drag_image("##previewdrag", &tex, Vec2::new(size, size));
        if d.x != 0.0 || d.y != 0.0 {
            self.preview.yaw += d.x * 0.5;
            self.preview.pitch = (self.preview.pitch + d.y * 0.5).clamp(-85.0, 85.0);
        }
        if ui::is_item_hovered() {
            ui::set_tooltip("Drag to rotate");
        }
    }
}
