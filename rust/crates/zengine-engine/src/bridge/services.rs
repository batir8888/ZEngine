//! `engine_call`: engine services addressed by name ("prefs.getFloat", "cursor.set", "tile.set", "uitk.query", ...).
//!
//! Returns 0 when the service does not exist. Numbers go to `result`; strings go to `sbuf` and the call returns 1,
//! except the long replies (script fields, editor services, touches, asset text, timeline data, ...) which return
//! the string length + 1 so that callers can retry with a bigger buffer.

use std::ffi::c_char;
use std::path::Path;

use serde_json::json;
use zengine_core::{Json, files};
use zengine_platform::input::{self, TouchPhase};
use zengine_scene::components::{PlayableDirector, ScriptComponent};
use zengine_script::NativeApi;

use super::{atoi, bridge, copy_out, copy_str, editor_hooks, id_of, text, uitk, world};
use crate::{Engine, PlayState};

/// Where an `engine_call` answer goes.
pub(super) struct Reply {
    result: *mut f32,
    sbuf: *mut c_char,
    scap: i32,
}

impl Reply {
    /// A number; returns 1.
    pub(super) fn num(&self, x: f32) -> i32 {
        if !self.result.is_null() {
            // SAFETY: managed code passes a float or null.
            unsafe { *self.result = x };
        }
        1
    }
    /// A short string; returns 1.
    pub(super) fn str(&self, s: &str) -> i32 {
        // SAFETY: `sbuf` holds `scap` bytes (or is null).
        unsafe { copy_str(s, self.sbuf, self.scap) };
        1
    }
    /// A string the caller may have to fetch again with a bigger buffer; returns its length + 1.
    pub(super) fn large(&self, s: &str) -> i32 {
        // SAFETY: as above.
        unsafe { copy_out(s, self.sbuf, self.scap) }
    }
    /// The number the caller passed in (editor services read and update it).
    fn current(&self) -> Option<f32> {
        // SAFETY: a float or null.
        (!self.result.is_null()).then(|| unsafe { *self.result })
    }
}

unsafe extern "C" fn engine_call(
    service: *const c_char,
    a1: *const c_char,
    a2: *const c_char,
    f: f32,
    result: *mut f32,
    sbuf: *mut c_char,
    scap: i32,
) -> i32 {
    bridge("engine_call", 0, |e| {
        if service.is_null() {
            return 0;
        }
        // SAFETY: NUL-terminated service name.
        let s = unsafe { text(service) };
        let r = Reply { result, sbuf, scap };
        // Getters scripts call every frame: answered before the argument copies and the long chain below.
        match s.as_str() {
            "app.isPlaying" => return r.num(if e.state() != PlayState::Edit { 1.0 } else { 0.0 }),
            "app.isEditor" => return r.num(if e.is_editor() { 1.0 } else { 0.0 }),
            "time.unscaledDelta" => return r.num(e.last_real_delta.get()),
            "time.unscaledTime" => return r.num(e.unscaled_time.get() as f32),
            "time.fixedTime" => return r.num(e.fixed_time.get() as f32),
            _ => {}
        }
        // SAFETY: NUL-terminated arguments (or null).
        let (k, v) = unsafe { (text(a1), text(a2)) };
        call(e, &s, &k, &v, f, &r)
    })
}

fn call(e: &Engine, s: &str, k: &str, v: &str, f: f32, r: &Reply) -> i32 {
    if s == "script.getFields" || s == "script.setFields" {
        let mut scene = e.scene().borrow_mut();
        let Some(sc) = scene.get_as_mut::<ScriptComponent>(id_of(k)) else { return 0 };
        if s == "script.getFields" {
            return r.large(&dump(&sc.fields));
        }
        let Ok(Json::Object(j)) = serde_json::from_str::<Json>(v) else { return 0 };
        if !sc.fields.is_object() {
            sc.fields = json!({});
        }
        for (name, value) in j {
            sc.fields[name] = value;
        }
        drop(scene);
        if e.state() == PlayState::Edit {
            e.mark_scene_dirty();
        }
        return 1;
    }
    if s.starts_with("editor.") {
        let Some(hook) = editor_hooks().service else { return 0 };
        let mut num = r.current().unwrap_or(f);
        let mut out = String::new();
        if !hook(s, k, v, f, &mut num, &mut out) {
            return 0;
        }
        r.num(num);
        return r.large(&out); // lets callers retry a long reply with a larger buffer
    }
    if let Some(op) = s.strip_prefix("prefs.") {
        return prefs(e, op, k, v, f, r);
    }
    match s {
        "audio.setGroupVolume" => {
            e.audio().borrow_mut().set_group_volume(k, f);
            return 1;
        }
        "audio.getGroupVolume" => return r.num(e.audio().borrow().group_volume(k)),
        "audio.snapshot" => return e.audio().borrow_mut().transition_to_snapshot(k, f) as i32,
        "audio.setFloat" => return e.audio().borrow_mut().set_mixer_value(k, f) as i32,
        "audio.getFloat" => return e.audio().borrow().get_mixer_value(k).map_or(0, |x| r.num(x)),
        "audio.setMasterVolume" => {
            e.audio().borrow_mut().set_master_volume(f);
            return 1;
        }
        "audio.getMasterVolume" => return r.num(e.audio().borrow().master_volume()),
        "scene.count" => return r.num(e.settings().scenes_in_build().len() as f32),
        "scene.pathByIndex" => {
            let scenes = e.settings().scenes_in_build();
            return usize::try_from(atoi(k)).ok().and_then(|i| scenes.get(i)).map_or(0, |p| r.str(p));
        }
        "scene.indexOfPath" => {
            // Slash- and case-insensitive: the same file can be spelled several ways.
            let norm = |p: &str| p.replace('\\', "/").to_ascii_lowercase();
            let want = norm(k);
            let scenes = e.settings().scenes_in_build();
            return r.num(scenes.iter().position(|p| norm(p) == want).map_or(-1.0, |i| i as f32));
        }
        "scene.activePath" => return r.str(&e.scene().borrow().path),
        "scene.activeName" => {
            // The file name, not the name stored inside the file (a copied or renamed scene keeps the old one).
            let scene = e.scene().borrow();
            if scene.path.is_empty() {
                return r.str(&scene.name);
            }
            let file = scene.path.rsplit(['/', '\\']).next().unwrap_or("");
            return r.str(file.rfind('.').map_or(file, |d| &file[..d]));
        }
        "app.isBatchMode" => return r.num(if e.batch_mode.get() { 1.0 } else { 0.0 }),
        "input.touches" | "input.pen" => return touches(e, s, r),
        "asset.refFromPath" => return r.str(&e.db().borrow().ref_from_path(k)),
        "asset.pathFromRef" => return r.str(&e.db().borrow().path_from_ref(k)),
        "asset.readText" | "asset.writeText" => {
            // Text of an asset file by reference (timelines and other JSON assets read from scripts).
            let abs = {
                let db = e.db().borrow();
                let path = db.path_from_ref(k);
                if path.is_empty() {
                    return 0;
                }
                db.absolute_path(&path)
            };
            if s == "asset.writeText" {
                if e.state() != PlayState::Edit {
                    return r.num(0.0); // assets are not written while playing
                }
                return r.num(if files::write_text_file(&abs, v).is_ok() { 1.0 } else { 0.0 });
            }
            return match files::read_text_file(&abs) {
                Ok(t) => r.large(&t),
                Err(_) => 0,
            };
        }
        "timeline.directors" => {
            let scene = e.scene().borrow();
            let mut out = String::new();
            for &id in scene.view::<PlayableDirector>().iter() {
                if let Some(c) = scene.component(id)
                    && c.enabled
                    && scene.active_in_hierarchy(c.owner)
                {
                    out += &format!("{id} ");
                }
            }
            return r.large(&out);
        }
        "timeline.director" => {
            let scene = e.scene().borrow();
            let id = id_of(k);
            let (Some(d), Some(owner)) = (scene.get_as::<PlayableDirector>(id), scene.component_owner(id)) else {
                return 0;
            };
            let mut b = serde_json::Map::new();
            if let Some(o) = d.bindings.as_object() {
                for (track, rf) in o {
                    if let Some(x) = rf.as_object().and_then(|o| o.get("$ref")) {
                        b.insert(track.clone(), x.clone());
                    }
                }
            }
            let j = json!({"timeline": d.timeline, "playOnAwake": d.play_on_awake, "wrapMode": d.wrap_mode,
                "initialTime": d.initial_time, "updateMode": d.update_mode, "bindings": b, "gameObject": owner});
            return r.large(&j.to_string());
        }
        "timeline.bind" => {
            // a1: director id; a2: "<trackId> <gameObjectId>" (0 clears)
            {
                let mut scene = e.scene().borrow_mut();
                let Some(d) = scene.get_as_mut::<PlayableDirector>(id_of(k)) else { return r.num(0.0) };
                let mut it = v.split_whitespace();
                let track = it.next().unwrap_or("").to_owned();
                let go = it.next().map_or(0, id_of);
                if !d.bindings.is_object() {
                    d.bindings = json!({});
                }
                let map = d.bindings.as_object_mut().expect("object");
                if go != 0 {
                    map.insert(track, json!({"$ref": go}));
                } else {
                    map.remove(&track);
                }
            }
            if e.state() == PlayState::Edit {
                e.mark_scene_dirty();
            }
            return r.num(1.0);
        }
        "time.unscaledDelta" => return r.num(e.last_real_delta.get()),
        "time.unscaledTime" => return r.num(e.unscaled_time.get() as f32),
        "time.fixedTime" => return r.num(e.fixed_time.get() as f32),
        "time.getCaptureDelta" => return r.num(e.capture_delta_time.get()),
        "time.setCaptureDelta" => {
            e.capture_delta_time.set(if f.is_finite() { f.max(0.0) } else { 0.0 });
            return 1;
        }
        // ScreenCapture.CaptureScreenshot(k, superSize f).
        "screen.capture" => {
            if k.is_empty() {
                return 0;
            }
            e.request_screenshot(k, f as i32);
            return 1;
        }
        "tf.setSibling" => {
            let go = id_of(k);
            let mut scene = e.scene().borrow_mut();
            if !scene.is_alive(go) {
                return 0;
            }
            let parent = scene.transform(go).parent();
            scene.set_parent(go, parent, true, Some((f as i32).max(0) as usize));
            return 1;
        }
        "layer.nameToLayer" => {
            let st = e.settings();
            let i = (!k.is_empty()).then(|| st.layer_names.iter().position(|n| n == k)).flatten();
            return r.num(i.map_or(-1.0, |i| i as f32));
        }
        "layer.layerToName" => {
            let i = atoi(k);
            if !(0..=31).contains(&i) {
                return r.str("");
            }
            return r.str(&e.settings().layer_names[i as usize]);
        }
        _ => {}
    }
    if s.starts_with("uitk.") {
        return uitk::service(e, s, k, v, r);
    }
    if s.starts_with("tile.") {
        return world::tile(e, s, k, v, r);
    }
    if s.starts_with("p2d.") {
        return world::physics_2d(e, s, k, v, r);
    }
    if s.starts_with("anim.") {
        return world::animation(e, s, k, v, r);
    }
    if s.starts_with("shader.") || s.starts_with("render.") || s.starts_with("vfx.") {
        return world::rendering(e, s, k, v, r);
    }
    if s.starts_with("nav.") {
        return world::navigation(e, s, k, v, r);
    }
    if s.starts_with("cloth.") {
        return world::cloth(e, s, k, v, r);
    }
    match s {
        "input.touchSupported" => r.num(if input::touch_supported() { 1.0 } else { 0.0 }),
        "app.dataPath" => r.str(&format!("{}/Assets", e.project_root().to_string_lossy())),
        "app.persistentDataPath" => r.str(&e.persistent_data_path().to_string_lossy().replace('\\', "/")),
        "app.productName" => r.str(&e.settings().product_name),
        "app.companyName" => r.str(&e.settings().company_name),
        "app.version" => r.str(&e.settings().version),
        "app.setTargetFrameRate" => {
            e.target_frame_rate.set(f);
            1
        }
        "app.getTargetFrameRate" => r.num(e.target_frame_rate.get()),
        "app.setVSync" => {
            e.v_sync_count.set(f as i32);
            1
        }
        "app.getVSync" => r.num(e.v_sync_count.get() as f32),
        // QualitySettings.streamingMipmaps*: active, budget (MB), max level reduction.
        "quality.getStreaming" => {
            let s = e.settings();
            r.num(match k {
                "budget" => s.streaming_budget_mb,
                "maxReduction" => s.streaming_max_level_reduction as f32,
                _ => s.texture_streaming as i32 as f32,
            })
        }
        "quality.setStreaming" => {
            let mut s = e.settings_mut();
            match k {
                "budget" => s.streaming_budget_mb = f.max(0.0),
                "maxReduction" => s.streaming_max_level_reduction = (f as i32).clamp(0, 7),
                _ => s.texture_streaming = f != 0.0,
            }
            1
        }
        // QualitySettings.antiAliasing: the values of ProjectSettings::antialiasing.
        "quality.getAntiAliasing" => r.num(e.settings().antialiasing as f32),
        "quality.setAntiAliasing" => {
            e.settings_mut().antialiasing = (f as i32).clamp(0, 4);
            1
        }
        // Texture memory counters of the renderer: "streaming pending uploads current desired target nonStreaming".
        "render.textureMemory" => {
            let s = super::with_renderer(|r| r.streaming_stats()).unwrap_or_default();
            r.str(&format!(
                "{} {} {} {} {} {} {}",
                s.streaming_textures,
                s.pending,
                s.uploads,
                s.current_bytes,
                s.desired_bytes,
                s.target_bytes,
                s.non_streaming_bytes
            ))
        }
        "screen.setFullscreen" => {
            e.fullscreen_request.set(if f != 0.0 { 1 } else { 0 });
            1
        }
        "screen.setResolution" => {
            e.resolution_request.set([f as i32, atoi(k)]);
            e.fullscreen_request.set(atoi(v));
            1
        }
        "cursor.setVisible" => {
            e.cursor_visible.set(if f != 0.0 { 1 } else { 0 });
            1
        }
        "cursor.getVisible" => r.num(e.cursor_visible.get() as f32),
        "cursor.setLock" => {
            e.cursor_lock.set(f as i32);
            1
        }
        "cursor.getLock" => r.num(e.cursor_lock.get() as f32),
        _ => 0,
    }
}

/// Compact JSON (nlohmann `dump()`).
pub(super) fn dump(j: &Json) -> String {
    j.to_string()
}

fn prefs(e: &Engine, op: &str, k: &str, v: &str, f: f32, r: &Reply) -> i32 {
    if op == "save" {
        drop(e.prefs()); // loaded first, as every prefs service does: saving writes the file even if nothing was set
        return e.save_prefs() as i32;
    }
    let mut p = e.prefs();
    if !p.is_object() {
        *p = json!({});
    }
    let map = p.as_object_mut().expect("object");
    match op {
        "has" => r.num(if map.contains_key(k) { 1.0 } else { 0.0 }),
        "getFloat" => r.num(map.get(k).and_then(Json::as_f64).map_or(f, |x| x as f32)),
        "getString" => r.str(map.get(k).and_then(Json::as_str).unwrap_or(v)),
        "setFloat" => {
            map.insert(k.to_owned(), json!(f));
            1
        }
        "setString" => {
            map.insert(k.to_owned(), json!(v));
            1
        }
        "delete" => {
            map.shift_remove(k);
            1
        }
        "deleteAll" => {
            map.clear();
            1
        }
        _ => 0,
    }
}

/// Touches and pen in game-screen pixels (bottom-left origin), like Input.mousePosition.
fn touches(e: &Engine, s: &str, r: &Reply) -> i32 {
    let is = e.input_scale.get().max(1e-3);
    let o = e.input_origin.get();
    let h = e.screen_height.get() as f32;
    let gx = |x: f32| (x - o.x) / is;
    let gy = |y: f32| h - (y - o.y) / is;
    let on = e.input_enabled.get();
    let i = input::input();
    let mut out = String::new();
    if s == "input.touches" {
        if !on {
            return r.str("");
        }
        for p in i.touches() {
            let phase = match p.phase {
                TouchPhase::Began => 0,
                TouchPhase::Moved => 1,
                TouchPhase::Stationary => 2,
                TouchPhase::Ended => 3,
                TouchPhase::Canceled => 4,
            };
            out += &format!(
                "{} {:.3} {:.3} {:.3} {:.3} {} {:.4} {:.3} {} {:.4};",
                p.finger_id,
                gx(p.position.x),
                gy(p.position.y),
                p.delta.x / is,
                -p.delta.y / is,
                phase,
                p.pressure,
                p.radius / is,
                p.tap_count,
                0.0
            );
        }
    } else {
        let p = i.pen();
        let b = |x: bool| x as i32;
        out = format!(
            "{} {} {:.3} {:.3} {:.3} {:.3} {:.4} {:.2} {:.2} {:.2} {} {} {} {} {} {}",
            b(on && p.in_range),
            b(on && p.contact),
            gx(p.position.x),
            gy(p.position.y),
            p.delta.x / is,
            -p.delta.y / is,
            if on { p.pressure } else { 0.0 },
            p.tilt_x,
            p.tilt_y,
            p.twist,
            b(p.eraser),
            b(on && p.barrel),
            b(on && p.tip_pressed),
            b(on && p.tip_released),
            b(on && p.barrel_pressed),
            b(input::pen_supported()),
        );
    }
    drop(i);
    r.large(&out)
}

/// The file name without its extension (C++ `fs::path(p).stem()`).
pub(super) fn stem(path: &str) -> String {
    Path::new(path).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
}

pub(super) fn fill(a: &mut NativeApi) {
    a.engine_call = Some(engine_call);
}
