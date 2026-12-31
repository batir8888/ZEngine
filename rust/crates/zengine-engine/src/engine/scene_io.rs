//! Scene creation, loading, saving, asset prefetching and deferred runtime scene switches.

use serde_json::json;
use zengine_assets::AssetDatabase;
use zengine_core::{Json, ObjectId, files, log_error, log_warn};
use zengine_platform::profile;
use zengine_scene::components::{MeshRenderer, SkinnedMeshRenderer, SpriteRenderer};
use zengine_scene::{Scene, SceneSerializer};

use super::{Engine, PlayState, dump};

/// Metadata of a scene currently loaded in the runtime.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LoadedScene {
    pub handle: i32,
    pub name: String,
    pub path: String,
}

#[derive(Clone, Debug)]
pub(super) enum SceneOp {
    LoadSingle(String),
    LoadAdditive(String),
    StreamChunk(ObjectId, usize, String),
    StreamHlod(ObjectId, usize, String),
    Unload(String),
}

pub(super) struct AsyncChunkLoad {
    pub(super) streamer_id: ObjectId,
    pub(super) chunk_index: usize,
    pub(super) is_hlod: bool,
    pub(super) path: String,
    pub(super) rx: std::sync::mpsc::Receiver<Result<Json, String>>,
}

pub(super) fn scene_display_name(path: &str, fallback: &str) -> String {
    if path.is_empty() {
        return fallback.to_owned();
    }
    let file = path.rsplit(['/', '\\']).next().unwrap_or(fallback);
    file.rfind('.').map_or(file, |d| &file[..d]).to_owned()
}

fn strip_editor_only_roots(s: &mut Scene, roots: &[ObjectId], strip: bool) {
    if !strip {
        return;
    }
    let mut stack = roots.to_vec();
    let mut editor_only = Vec::new();
    while let Some(id) = stack.pop() {
        if let Some(g) = s.get(id) {
            if g.tag == "EditorOnly" {
                editor_only.push(id);
            } else {
                stack.extend(g.children().iter().copied());
            }
        }
    }
    s.destroy_immediate_batch(&editor_only);
}

impl Engine {
    pub(super) fn alloc_scene_handle(&self) -> i32 {
        let h = self.next_scene_handle.get().max(1);
        self.next_scene_handle.set(h + 1);
        h
    }

    pub fn new_scene(&self, name: &str) {
        let h = self.alloc_scene_handle();
        let mut s = self.scene.borrow_mut();
        if self.state.get() == PlayState::Edit {
            s.clear_recordings();
        }
        s.clear();
        s.name = name.to_owned();
        s.path.clear();
        s.active_scene_handle = h;
        drop(s);
        *self.loaded_scenes.borrow_mut() = vec![LoadedScene { handle: h, name: name.to_owned(), path: String::new() }];
        self.active_scene_handle.set(h);
        self.scene_dirty.set(false);
    }

    pub fn open_scene(&self, rel: &str) -> bool {
        let abs = self.db.borrow().absolute_path(rel);
        let doc = match zengine_scene::sharded::read_scene_doc(&abs) {
            Ok(doc) => doc,
            Err(e) => {
                log_error!("Cannot open scene '{rel}': {e}");
                return false;
            }
        };
        self.open_scene_doc(rel, &doc)
    }

    fn open_scene_doc(&self, rel: &str, doc: &Json) -> bool {
        if self.state.get() == PlayState::Edit && self.scripts.ready() {
            self.scripts.stop_edit_mode(&self.scene); // OnDisable/OnDestroy before the scene goes
        }
        let strip_editor_only = !self.is_editor();
        let h = self.alloc_scene_handle();
        let loaded_name;
        {
            let mut s = self.scene.borrow_mut();
            if self.state.get() == PlayState::Edit {
                s.clear_recordings();
            }
            if !SceneSerializer::load(&mut s, doc) {
                log_error!("Scene '{rel}' has an unsupported format");
                return false;
            }
            s.path = rel.to_owned();
            s.active_scene_handle = h;
            let roots = s.roots().to_vec();
            for r in &roots {
                s.set_scene_handle_recursive(*r, h);
            }
            strip_editor_only_roots(&mut s, &roots, strip_editor_only);
            loaded_name = scene_display_name(rel, &s.name);
        }
        *self.loaded_scenes.borrow_mut() = vec![LoadedScene { handle: h, name: loaded_name, path: rel.to_owned() }];
        self.active_scene_handle.set(h);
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
        let mut seen: zengine_core::FastSet<usize> = zengine_core::FastSet::default();
        let mut add_material = |db: &mut AssetDatabase, r: &str, refs: &mut Vec<String>| {
            let Some(m) = db.load_material(r) else { return };
            if !seen.insert(std::sync::Arc::as_ptr(&m) as usize) {
                return;
            }
            let maps = [&m.albedo_map, &m.normal_map, &m.metallic_roughness_map, &m.occlusion_map, &m.emission_map];
            for t in maps.into_iter().chain([&m.detail_albedo_map, &m.detail_normal_map, &m.detail_mask]) {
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
        for (_, m) in scene.iter::<MeshRenderer>() {
            add_material(&mut db, &m.material, &mut refs);
        }
        for (_, m) in scene.iter::<SkinnedMeshRenderer>() {
            add_material(&mut db, &m.material, &mut refs);
            for sub in m.sub_meshes.iter().skip(1) {
                add_material(&mut db, &sub.material, &mut refs);
            }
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
        let name = scene_display_name(&rel, "");
        let mut doc = {
            let mut db = self.db.borrow_mut();
            let mut s = self.scene.borrow_mut();
            zengine_assets::prefab::check_for_changes(&mut db, &mut s);
            SceneSerializer::save(&s)
        };
        doc["name"] = Json::String(name.clone());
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
            if let Some(entry) =
                self.loaded_scenes.borrow_mut().iter_mut().find(|l| l.handle == self.active_scene_handle.get())
            {
                entry.name.clone_from(&name);
                entry.path.clone_from(&rel);
            }
            s.name = name;
            s.path = rel;
        }
        self.scene_dirty.set(false);
        self.db.borrow_mut().refresh();
        true
    }

    /// Unsaved edits that will still exist after leaving Play Mode.
    pub fn edit_scene_dirty(&self) -> bool {
        if self.play_recording.get() { self.snapshot_scene_dirty.get() } else { self.scene_dirty() }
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
        self.pending_scene_ops.borrow_mut().push(SceneOp::LoadSingle(path.to_owned()));
    }

    /// Loads an additional scene into the active runtime without unloading existing ones (play mode only).
    pub fn request_scene_load_additive(&self, path: &str) {
        self.pending_scene_ops.borrow_mut().push(SceneOp::LoadAdditive(path.to_owned()));
    }

    /// Unloads a loaded scene by handle, path, or name at the end of the current tick (play mode only).
    pub fn request_scene_unload(&self, target: &str) {
        self.pending_scene_ops.borrow_mut().push(SceneOp::Unload(target.to_owned()));
    }

    /// Rebases the scene's floating origin by `shift`, shifting all scene roots, `InstanceBatch`es, `WorldStreamer`
    /// chunk centers, 3D/2D physics bodies (preserving velocities), and debug lines so coordinates stay near zero.
    pub fn rebase_world_origin(&self, shift: zengine_math::Vec3) -> [f64; 3] {
        if shift.x == 0.0 && shift.y == 0.0 && shift.z == 0.0 {
            return self.scene.borrow().world_origin();
        }
        let origin = {
            let mut s = self.scene.borrow_mut();
            let o = s.rebase_origin(shift);
            s.update_world_matrices();
            self.physics.borrow_mut().rebase_origin(&s, shift);
            self.physics_2d.borrow_mut().rebase_origin(&s, zengine_math::Vec2::new(shift.x, shift.y));
            o
        };
        for line in self.debug_lines.borrow_mut().iter_mut() {
            line.a -= shift;
            line.b -= shift;
        }
        origin
    }

    /// Evaluates every enabled, active [`zengine_scene::components::WorldStreamer`] against `anchor` and queues
    /// additive load/unload (or background async) operations for chunks and HLOD proxies crossing distance thresholds.
    /// Automatically rebases the floating origin when an active streamer's `origin_shift_threshold` is exceeded.
    pub fn update_world_streaming(&self, mut anchor: zengine_math::Vec3) -> usize {
        use zengine_scene::components::{ChunkOp, WorldStreamer};
        if self.scene.borrow().view::<WorldStreamer>().is_empty() {
            return 0;
        }
        // Check automatic floating-origin threshold before evaluating chunk distances.
        let shift_needed = {
            let scene = self.scene.borrow();
            let mut threshold = 0.0f32;
            for cid in scene.view::<WorldStreamer>().to_vec() {
                let Some(go) = scene.component_owner(cid) else { continue };
                if !scene.component(cid).is_some_and(|e| e.enabled) || !scene.active_in_hierarchy(go) {
                    continue;
                }
                if let Some(ws) = scene.get_as::<WorldStreamer>(cid)
                    && ws.origin_shift_threshold > 0.0
                    && (threshold == 0.0 || ws.origin_shift_threshold < threshold)
                {
                    threshold = ws.origin_shift_threshold;
                }
            }
            threshold > 0.0 && anchor.length() > threshold
        };
        if shift_needed {
            self.rebase_world_origin(anchor);
            anchor = zengine_math::Vec3::ZERO;
        }

        let norm = |p: &str| p.replace('\\', "/").to_ascii_lowercase();
        let mut loaded_paths: Vec<String> = self.loaded_scenes.borrow().iter().map(|s| norm(&s.path)).collect();
        for pending in self.async_chunk_loads.borrow().iter() {
            loaded_paths.push(norm(&pending.path));
        }
        let mut to_queue: Vec<SceneOp> = Vec::new();
        let mut to_spawn: Vec<(ObjectId, usize, bool, String)> = Vec::new();
        {
            let mut scene = self.scene.borrow_mut();
            let cids = scene.view::<WorldStreamer>().to_vec();
            for cid in cids {
                let Some(go) = scene.component_owner(cid) else { continue };
                if !scene.component(cid).is_some_and(|e| e.enabled) || !scene.active_in_hierarchy(go) {
                    continue;
                }
                let Some(streamer) = scene.get_as_mut::<WorldStreamer>(cid) else { continue };
                let use_async = streamer.async_loading && !cfg!(target_os = "emscripten");
                let ops = streamer.step(anchor);
                for op in ops {
                    match op {
                        ChunkOp::Load(idx) => {
                            let path = streamer.chunks[idx].scene_path.clone();
                            if !loaded_paths.contains(&norm(&path)) {
                                loaded_paths.push(norm(&path));
                                if use_async {
                                    to_spawn.push((cid, idx, false, path));
                                } else {
                                    to_queue.push(SceneOp::StreamChunk(cid, idx, path));
                                }
                            } else if use_async {
                                streamer.mark_loaded(idx, true);
                            }
                        }
                        ChunkOp::Unload(idx) => {
                            let path = streamer.chunks[idx].scene_path.clone();
                            to_queue.push(SceneOp::Unload(path));
                        }
                        ChunkOp::LoadHlod(idx) => {
                            let path = streamer.chunks[idx].hlod_scene_path.clone();
                            if !path.is_empty() && !loaded_paths.contains(&norm(&path)) {
                                loaded_paths.push(norm(&path));
                                if use_async {
                                    to_spawn.push((cid, idx, true, path));
                                } else {
                                    to_queue.push(SceneOp::StreamHlod(cid, idx, path));
                                }
                            } else if use_async {
                                streamer.mark_hlod_loaded(idx, true);
                            }
                        }
                        ChunkOp::UnloadHlod(idx) => {
                            let path = streamer.chunks[idx].hlod_scene_path.clone();
                            if !path.is_empty() {
                                to_queue.push(SceneOp::Unload(path));
                            }
                        }
                    }
                }
            }
        }
        let spawned = to_spawn.len();
        for (streamer_id, chunk_index, is_hlod, path) in to_spawn {
            let norm_path = path.replace('\\', "/");
            let abs = self.db.borrow().absolute_path(&norm_path);
            let (tx, rx) = std::sync::mpsc::sync_channel(1);
            zengine_platform::JobSystem::get().submit(move || {
                let res = if abs.as_os_str().is_empty()
                    || (!files::is_file(&abs)
                        && !files::is_file(zengine_scene::sharded::shard_dir(&abs).join("manifest.json")))
                {
                    Err(format!("scene '{norm_path}' does not exist"))
                } else {
                    zengine_scene::sharded::read_scene_doc(&abs).and_then(|doc| {
                        if doc.get("format").and_then(Json::as_str) == Some("zengine.scene") {
                            Ok(doc)
                        } else {
                            Err(format!("scene '{norm_path}' has an unsupported format"))
                        }
                    })
                };
                let _ = tx.send(res);
            });
            self.async_chunk_loads.borrow_mut().push(AsyncChunkLoad { streamer_id, chunk_index, is_hlod, path, rx });
        }
        let count = to_queue.len() + spawned;
        if !to_queue.is_empty() {
            self.pending_scene_ops.borrow_mut().extend(to_queue);
        }
        count
    }

    /// Number of background chunk scene reads currently in flight.
    pub fn pending_async_chunk_count(&self) -> usize {
        self.async_chunk_loads.borrow().len()
    }

    pub fn pending_scene_op_count(&self) -> usize {
        self.pending_scene_ops.borrow().len()
    }

    /// Marks the root object owning `go` so it survives single-scene loads (`Object.DontDestroyOnLoad`).
    pub fn dont_destroy_on_load(&self, go: ObjectId) {
        self.scene.borrow_mut().set_dont_destroy_on_load(go);
    }

    pub fn loaded_scenes(&self) -> Vec<LoadedScene> {
        self.loaded_scenes.borrow().clone()
    }

    pub fn is_scene_loaded(&self, handle: i32) -> bool {
        self.loaded_scenes.borrow().iter().any(|s| s.handle == handle)
    }

    pub fn active_scene_handle(&self) -> i32 {
        self.active_scene_handle.get()
    }

    fn notify_scene_loaded(&self, loaded: &LoadedScene, mode: i32) {
        if self.scripts.ready() {
            let _ = self.scripts.call(&json!({
                "cmd": "sceneLoaded",
                "name": loaded.name,
                "path": loaded.path,
                "handle": loaded.handle,
                "mode": mode,
            }));
        }
    }

    fn notify_active_scene_changed(&self, prev: Option<&LoadedScene>, next: Option<&LoadedScene>) {
        if self.scripts.ready() {
            let _ = self.scripts.call(&json!({
                "cmd": "activeSceneChanged",
                "oldName": prev.map_or("", |s| s.name.as_str()),
                "oldPath": prev.map_or("", |s| s.path.as_str()),
                "oldHandle": prev.map_or(0, |s| s.handle),
                "newName": next.map_or("", |s| s.name.as_str()),
                "newPath": next.map_or("", |s| s.path.as_str()),
                "newHandle": next.map_or(0, |s| s.handle),
            }));
        }
    }

    fn notify_scene_unloaded(&self, removed: &LoadedScene) {
        if self.scripts.ready() {
            let _ = self.scripts.call(&json!({
                "cmd": "sceneUnloaded",
                "name": removed.name,
                "path": removed.path,
                "handle": removed.handle,
            }));
        }
    }

    pub fn set_active_scene(&self, handle: i32) -> bool {
        let prev_handle = self.active_scene_handle.get();
        let (prev, target) = {
            let list = self.loaded_scenes.borrow();
            let prev = list.iter().find(|s| s.handle == prev_handle).cloned();
            let target = list.iter().find(|s| s.handle == handle).cloned();
            (prev, target)
        };
        let Some(target) = target else {
            return false;
        };
        self.active_scene_handle.set(handle);
        {
            let mut s = self.scene.borrow_mut();
            s.active_scene_handle = handle;
            s.name = target.name.clone();
            s.path = target.path.clone();
        }
        if prev_handle != handle {
            self.notify_active_scene_changed(prev.as_ref(), Some(&target));
        }
        true
    }

    fn read_scene_doc(&self, raw_path: &str, op_name: &str) -> Option<(String, Json)> {
        let path = raw_path.replace('\\', "/");
        let abs = self.db.borrow().absolute_path(&path);
        if abs.as_os_str().is_empty()
            || (!files::is_file(&abs) && !files::is_file(zengine_scene::sharded::shard_dir(&abs).join("manifest.json")))
        {
            log_error!("{op_name}: scene '{path}' does not exist");
            return None;
        }
        let doc = match zengine_scene::sharded::read_scene_doc(&abs) {
            Ok(doc) => doc,
            Err(e) => {
                log_error!("{op_name}: cannot read scene '{path}': {e}");
                return None;
            }
        };
        if doc.get("format").and_then(Json::as_str) != Some("zengine.scene") {
            log_error!("{op_name}: scene '{path}' has an unsupported format");
            return None;
        }
        Some((path, doc))
    }

    pub(super) fn process_pending_scene_load(&self) {
        let ops = std::mem::take(&mut *self.pending_scene_ops.borrow_mut());
        let has_async = !self.async_chunk_loads.borrow().is_empty();
        if ops.is_empty() && !has_async {
            return;
        }
        if self.state.get() == PlayState::Edit {
            if !ops.is_empty() {
                log_warn!("Scene load/unload ignored: scenes are only changed by scripts in Play mode");
            }
            return;
        }
        for op in ops {
            match op {
                SceneOp::LoadSingle(raw) => {
                    self.async_chunk_loads.borrow_mut().clear();
                    self.exec_load_single(&raw);
                }
                SceneOp::LoadAdditive(raw) => {
                    self.exec_load_additive(&raw);
                }
                SceneOp::StreamChunk(cid, index, path) => {
                    if !self.exec_load_additive(&path)
                        && let Some(streamer) =
                            self.scene.borrow_mut().get_as_mut::<zengine_scene::components::WorldStreamer>(cid)
                        && streamer.chunks.get(index).is_some_and(|chunk| chunk.scene_path == path)
                    {
                        streamer.mark_loaded(index, false);
                    }
                }
                SceneOp::StreamHlod(cid, index, path) => {
                    if !self.exec_load_additive(&path)
                        && let Some(streamer) =
                            self.scene.borrow_mut().get_as_mut::<zengine_scene::components::WorldStreamer>(cid)
                        && streamer.chunks.get(index).is_some_and(|chunk| chunk.hlod_scene_path == path)
                    {
                        streamer.mark_hlod_loaded(index, false);
                    }
                }
                SceneOp::Unload(target) => self.exec_unload(&target),
            }
        }
        if has_async {
            let mut ready = Vec::new();
            let mut still_pending = Vec::new();
            for item in std::mem::take(&mut *self.async_chunk_loads.borrow_mut()) {
                match item.rx.try_recv() {
                    Ok(res) => ready.push((item.streamer_id, item.chunk_index, item.is_hlod, item.path, res)),
                    Err(std::sync::mpsc::TryRecvError::Empty) => still_pending.push(item),
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                        ready.push((
                            item.streamer_id,
                            item.chunk_index,
                            item.is_hlod,
                            item.path,
                            Err("chunk loader worker disconnected".into()),
                        ));
                    }
                }
            }
            *self.async_chunk_loads.borrow_mut() = still_pending;
            for (cid, index, is_hlod, path, res) in ready {
                match res {
                    Ok(doc) => {
                        let norm_path = path.replace('\\', "/");
                        let ok = self.exec_load_additive_doc(norm_path, &doc);
                        let mut unload_hlod_path: Option<String> = None;
                        if let Some(streamer) =
                            self.scene.borrow_mut().get_as_mut::<zengine_scene::components::WorldStreamer>(cid)
                        {
                            if is_hlod {
                                streamer.mark_hlod_loaded(index, ok);
                            } else {
                                streamer.mark_loaded(index, ok);
                                // Seamlessly swap out the HLOD proxy on the exact same tick the detail chunk commits.
                                if ok && streamer.is_hlod_loaded(index) {
                                    streamer.mark_hlod_loaded(index, false);
                                    if let Some(c) = streamer.chunks.get(index)
                                        && !c.hlod_scene_path.is_empty()
                                    {
                                        unload_hlod_path = Some(c.hlod_scene_path.clone());
                                    }
                                }
                            }
                        }
                        if let Some(hp) = unload_hlod_path {
                            self.exec_unload(&hp);
                        }
                    }
                    Err(e) => {
                        log_error!("WorldStreamer(Async): failed to load '{path}': {e}");
                        if let Some(streamer) =
                            self.scene.borrow_mut().get_as_mut::<zengine_scene::components::WorldStreamer>(cid)
                        {
                            if is_hlod {
                                streamer.mark_hlod_loaded(index, false);
                            } else {
                                streamer.mark_loaded(index, false);
                            }
                        }
                    }
                }
            }
        }
    }

    fn exec_load_single(&self, raw: &str) {
        let Some((path, doc)) = self.read_scene_doc(raw, "LoadScene") else { return };
        let prev_active = {
            let cur_h = self.active_scene_handle.get();
            self.loaded_scenes.borrow().iter().find(|s| s.handle == cur_h).cloned()
        };
        if !self.scene.borrow().has_dont_destroy() {
            let ready = self.scripts.ready();
            if ready {
                self.scripts.end_play(&self.scene);
            }
            self.audio.borrow_mut().end_play();
            self.animation.borrow_mut().end_play();
            self.physics.borrow_mut().shutdown();
            self.physics_2d.borrow_mut().shutdown();
            self.cloth.borrow_mut().clear();
            self.open_scene_doc(&path, &doc);
            let settings = self.settings.borrow().clone();
            self.physics.borrow_mut().initialize(&mut self.db.borrow_mut(), &mut self.scene.borrow_mut());
            self.physics_2d.borrow_mut().begin_play(
                &self.scene.borrow(),
                settings.gravity_2d,
                &settings.collision_matrix,
            );
            self.navigation.borrow_mut().attach(&mut self.db.borrow_mut(), &mut self.scene.borrow_mut());
            self.animation.borrow_mut().begin_play();
            self.start_particles(None);
            if self.config.borrow().audio {
                self.audio.borrow_mut().begin_play(&self.scene.borrow(), &self.db.borrow());
            }
            if ready {
                self.scripts.begin_play(&self.scene);
            }
            let next_active = self.loaded_scenes.borrow().first().cloned();
            if let Some(loaded) = &next_active {
                self.notify_active_scene_changed(prev_active.as_ref(), Some(loaded));
                self.notify_scene_loaded(loaded, 0);
            }
            return;
        }

        // Preserve DontDestroyOnLoad objects and their live managed script instances.
        self.cloth.borrow_mut().clear();
        let h = self.alloc_scene_handle();
        let strip_editor_only = !self.is_editor();
        let doc_name = {
            let mut s = self.scene.borrow_mut();
            s.destroy_non_persistent();
            s.active_scene_handle = h;
            let Some((name, roots)) = SceneSerializer::load_additive(&mut s, &doc, h) else {
                log_error!("LoadScene: failed to parse scene '{path}'");
                return;
            };
            SceneSerializer::apply_settings(&mut s, &doc);
            strip_editor_only_roots(&mut s, &roots, strip_editor_only);
            s.name = name.clone();
            s.path = path.clone();
            name
        };
        let display = scene_display_name(&path, &doc_name);
        let loaded = LoadedScene { handle: h, name: display, path: path.clone() };
        *self.loaded_scenes.borrow_mut() = vec![loaded.clone()];
        self.active_scene_handle.set(h);
        self.prefetch_scene_assets();
        self.physics.borrow_mut().shutdown();
        self.physics_2d.borrow_mut().shutdown();
        let settings = self.settings.borrow().clone();
        self.physics.borrow_mut().initialize(&mut self.db.borrow_mut(), &mut self.scene.borrow_mut());
        self.physics_2d.borrow_mut().begin_play(&self.scene.borrow(), settings.gravity_2d, &settings.collision_matrix);
        self.navigation.borrow_mut().attach(&mut self.db.borrow_mut(), &mut self.scene.borrow_mut());
        self.start_loaded_scene(h);
        self.notify_active_scene_changed(prev_active.as_ref(), Some(&loaded));
        self.notify_scene_loaded(&loaded, 0);
    }

    fn start_loaded_scene(&self, handle: i32) {
        self.start_particles(Some(handle));
        if self.config.borrow().audio {
            self.audio.borrow_mut().play_on_awake(&self.scene.borrow(), &self.db.borrow(), Some(handle));
        }
        if self.scripts.ready() {
            self.scripts.prepare(&self.scene);
        }
    }

    fn exec_load_additive(&self, raw: &str) -> bool {
        let Some((path, doc)) = self.read_scene_doc(raw, "LoadScene(Additive)") else { return false };
        self.exec_load_additive_doc(path, &doc)
    }

    fn exec_load_additive_doc(&self, path: String, doc: &Json) -> bool {
        let h = self.alloc_scene_handle();
        let strip_editor_only = !self.is_editor();
        let doc_name = {
            let mut s = self.scene.borrow_mut();
            let Some((name, roots)) = SceneSerializer::load_additive(&mut s, doc, h) else {
                log_error!("LoadScene(Additive): failed to parse scene '{path}'");
                return false;
            };
            let origin = s.world_origin();
            if origin != [0.0; 3] {
                for &r in &roots {
                    if s.is_alive(r) {
                        let p = s.transform(r).local_position;
                        let shifted = s.world_to_local_f64([p.x as f64, p.y as f64, p.z as f64]);
                        s.transform_mut(r).local_position = shifted;
                    }
                }
            }
            strip_editor_only_roots(&mut s, &roots, strip_editor_only);
            name
        };
        let display = scene_display_name(&path, &doc_name);
        let loaded = LoadedScene { handle: h, name: display, path };
        self.loaded_scenes.borrow_mut().push(loaded.clone());
        self.prefetch_scene_assets();
        self.navigation.borrow_mut().attach(&mut self.db.borrow_mut(), &mut self.scene.borrow_mut());
        self.start_loaded_scene(h);
        self.notify_scene_loaded(&loaded, 1);
        true
    }

    fn exec_unload(&self, target: &str) {
        let norm = |p: &str| p.replace('\\', "/").to_ascii_lowercase();
        let want = norm(target);
        let wanted_handle = target.trim().parse::<i32>().ok();
        let mut scenes = self.loaded_scenes.borrow_mut();
        let idx = scenes.iter().position(|s| {
            wanted_handle == Some(s.handle) || norm(&s.path) == want || s.name.eq_ignore_ascii_case(target)
        });
        let Some(idx) = idx else { return };
        let removed = scenes.remove(idx);
        let fallback = scenes.last().cloned();
        drop(scenes);

        let mut s = self.scene.borrow_mut();
        s.destroy_scene_objects(removed.handle);
        self.navigation.borrow_mut().attach(&mut self.db.borrow_mut(), &mut s);
        let active_changed = self.active_scene_handle.get() == removed.handle;
        if active_changed {
            match &fallback {
                Some(next) => {
                    self.active_scene_handle.set(next.handle);
                    s.active_scene_handle = next.handle;
                    s.name = next.name.clone();
                    s.path = next.path.clone();
                }
                None => {
                    self.active_scene_handle.set(0);
                    s.active_scene_handle = 0;
                }
            }
        }
        drop(s);
        if self.scripts.ready() {
            self.scripts.prepare(&self.scene);
        }
        self.notify_scene_unloaded(&removed);
        if active_changed {
            self.notify_active_scene_changed(Some(&removed), fallback.as_ref());
        }
    }
}
