//! Scene creation, loading, saving, asset prefetching and deferred runtime scene switches.

use std::path::Path;

use zengine_assets::AssetDatabase;
use zengine_core::{Json, ObjectId, files, log_error, log_warn};
use zengine_platform::profile;
use zengine_scene::SceneSerializer;
use zengine_scene::components::{MeshRenderer, SkinnedMeshRenderer, SpriteRenderer};

use super::{Engine, PlayState, dump};

impl Engine {
    pub fn new_scene(&self, name: &str) {
        let mut s = self.scene.borrow_mut();
        if self.state.get() == PlayState::Edit {
            s.clear_recordings();
        }
        s.clear();
        s.name = name.to_owned();
        s.path.clear();
        self.scene_dirty.set(false);
    }

    pub fn open_scene(&self, rel: &str) -> bool {
        let abs = self.db.borrow().absolute_path(rel);
        let Ok(text) = files::read_text_file(&abs) else {
            log_error!("Cannot open scene '{rel}'");
            return false;
        };
        let Ok(doc) = serde_json::from_str::<Json>(&text) else {
            log_error!("Scene '{rel}' is not valid JSON");
            return false;
        };
        if self.state.get() == PlayState::Edit && self.scripts.ready() {
            self.scripts.stop_edit_mode(&self.scene); // OnDisable/OnDestroy before the scene goes
        }
        let strip_editor_only = !self.is_editor();
        {
            let mut s = self.scene.borrow_mut();
            if self.state.get() == PlayState::Edit {
                s.clear_recordings();
            }
            if !SceneSerializer::load(&mut s, &doc) {
                log_error!("Scene '{rel}' has an unsupported format");
                return false;
            }
            s.path = rel.to_owned();
            if strip_editor_only {
                let editor_only: Vec<ObjectId> = s
                    .objects()
                    .iter()
                    .copied()
                    .filter(|&id| s.get(id).is_some_and(|g| g.tag == "EditorOnly"))
                    .collect();
                for id in editor_only {
                    if s.is_alive(id) {
                        s.destroy_immediate(id); // children may already be gone with their parent
                    }
                }
            }
        }
        self.scene_dirty.set(false);
        self.prefetch_scene_assets();
        if self.state.get() != PlayState::Edit {
            self.scripts.prepare(&self.scene);
        }
        true
    }

    /// Textures of the scene's materials and sprites are decoded on worker threads now, instead of one by one on
    /// the main thread during the first frame.
    fn prefetch_scene_assets(&self) {
        let (graphics, audio) = {
            let c = self.config.borrow();
            (c.graphics, c.audio)
        };
        if !graphics {
            return;
        }
        let _p = profile!("Scene.Prefetch");
        let scene = self.scene.borrow();
        let mut db = self.db.borrow_mut();
        let mut refs: Vec<String> = Vec::new();
        let mut seen: Vec<*const zengine_assets::Material> = Vec::new();
        let mut add_material = |db: &mut AssetDatabase, r: &str, refs: &mut Vec<String>| {
            let Some(m) = db.load_material(r) else { return };
            if seen.contains(&std::sync::Arc::as_ptr(&m)) {
                return;
            }
            seen.push(std::sync::Arc::as_ptr(&m));
            let maps = [&m.albedo_map, &m.normal_map, &m.metallic_roughness_map, &m.occlusion_map, &m.emission_map];
            for t in maps.into_iter().chain([&m.detail_albedo_map, &m.detail_normal_map]) {
                if !t.is_empty() {
                    refs.push(t.clone());
                }
            }
            if let Some(props) = m.shader_properties.as_object() {
                for v in props.values() {
                    if let Some(s) = v.as_str() {
                        refs.push(s.to_owned()); // custom shader texture slots
                    }
                }
            }
        };
        let mats: Vec<String> = scene
            .iter::<MeshRenderer>()
            .map(|(_, m)| m.material.clone())
            .chain(scene.iter::<SkinnedMeshRenderer>().map(|(_, m)| m.material.clone()))
            .collect();
        for m in &mats {
            add_material(&mut db, m, &mut refs);
        }
        for (_, sr) in scene.iter::<SpriteRenderer>() {
            if !sr.sprite.is_empty() {
                refs.push(sr.sprite.clone());
            }
        }
        db.prefetch_textures(&refs);
        if audio {
            self.audio.borrow_mut().prefetch(&scene, &db);
        }
    }

    /// Saves the scene to `rel` (empty = its current path).
    pub fn save_scene(&self, rel: &str) -> bool {
        let rel = if rel.is_empty() { self.scene.borrow().path.clone() } else { rel.to_owned() };
        if rel.is_empty() {
            return false;
        }
        let doc = {
            let mut db = self.db.borrow_mut();
            let mut s = self.scene.borrow_mut();
            zengine_assets::prefab::check_for_changes(&mut db, &mut s);
            SceneSerializer::save(&mut s)
        };
        let abs = self.db.borrow().absolute_path(&rel);
        if let Some(dir) = abs.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if files::write_text_file(&abs, &dump(&doc)).is_err() {
            log_error!("Failed to write scene '{rel}'");
            return false;
        }
        {
            let mut s = self.scene.borrow_mut();
            s.name = Path::new(&rel).file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            s.path = rel;
        }
        self.scene_dirty.set(false);
        self.db.borrow_mut().refresh();
        true
    }

    pub fn scene_dirty(&self) -> bool {
        self.scene_dirty.get()
    }
    pub fn mark_scene_dirty(&self) {
        self.scene_dirty.set(true);
    }
    pub fn clear_scene_dirty(&self) {
        self.scene_dirty.set(false);
    }

    /// Replaces the scene with the default object set (camera, light, ground, demo objects).
    pub fn build_default_scene(&self) {
        if self.state.get() == PlayState::Edit && self.scripts.ready() {
            self.scripts.stop_edit_mode(&self.scene);
        }
        let mut s = self.scene.borrow_mut();
        s.clear();
        s.name = "Main".into();
        crate::scaffold::populate_default_scene(&mut s, false);
    }

    /// Loads a scene at the end of the current tick (SceneManager.LoadScene; play mode only).
    pub fn request_scene_load(&self, path: &str) {
        *self.pending_scene_load.borrow_mut() = path.to_owned();
    }

    pub(super) fn process_pending_scene_load(&self) {
        let path = std::mem::take(&mut *self.pending_scene_load.borrow_mut());
        if path.is_empty() {
            return;
        }
        if self.state.get() == PlayState::Edit {
            log_warn!("LoadScene('{path}') ignored: scenes are only loaded by scripts in Play mode");
            return;
        }
        // Validate before tearing anything down, so a bad path leaves the running scene untouched.
        let path = path.replace('\\', "/");
        let abs = self.db.borrow().absolute_path(&path);
        if abs.as_os_str().is_empty() || !abs.is_file() {
            log_error!("LoadScene: scene '{path}' does not exist");
            return;
        }
        let ready = self.scripts.ready();
        if ready {
            self.scripts.end_play(&self.scene);
        }
        self.audio.borrow_mut().end_play();
        self.animation.borrow_mut().end_play();
        self.physics.borrow_mut().shutdown();
        self.physics_2d.borrow_mut().shutdown();
        self.cloth.borrow_mut().clear();
        self.open_scene(&path); // keeps the original edit snapshot so Stop returns to the edited scene
        let settings = self.settings.borrow().clone();
        self.physics.borrow_mut().initialize(&mut self.db.borrow_mut(), &mut self.scene.borrow_mut());
        self.physics_2d.borrow_mut().begin_play(&self.scene.borrow(), settings.gravity_2d, &settings.collision_matrix);
        self.navigation.borrow_mut().attach(&mut self.db.borrow_mut(), &mut self.scene.borrow_mut());
        self.animation.borrow_mut().begin_play();
        if ready {
            self.scripts.begin_play(&self.scene);
        }
        if self.config.borrow().audio {
            self.audio.borrow_mut().begin_play(&self.scene.borrow(), &self.db.borrow());
        }
    }
}
