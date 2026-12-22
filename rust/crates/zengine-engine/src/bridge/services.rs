//! `engine_call`: engine services addressed by name ("prefs.getFloat", "cursor.set", "tile.set", "uitk.query", ...).
//!
//! Returns 0 when the service does not exist. Numbers go to `result`; strings go to `sbuf` and the call returns 1,
//! except the long replies (script fields, editor services, touches, asset text, timeline data, ...) which return
//! the string length + 1 so that callers can retry with a bigger buffer.

use std::borrow::Cow;
use std::collections::HashMap;
use std::ffi::{CStr, c_char};
use std::path::Path;
use std::sync::{Mutex, OnceLock};

use serde_json::json;
use zengine_core::{Json, files};
use zengine_platform::input::{self, TouchPhase};
use zengine_scene::components::{PlayableDirector, ScriptComponent};
use zengine_script::NativeApi;

use super::{atoi, bridge, copy_out, copy_str, editor_hooks, id_of, uitk, world};
use crate::{Engine, PlayState};

thread_local! {
    // An editor script retrieves an oversized result synchronously, before
    // issuing another command. The first call may have mutated the project.
    static EDITOR_REPLY: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
}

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

/// Zero-allocation borrow of a NUL-terminated UTF-8 C string (falls back to owned lossy copy only for invalid UTF-8).
unsafe fn cstr_cow<'a>(p: *const c_char) -> Cow<'a, str> {
    if p.is_null() {
        return Cow::Borrowed("");
    }
    // SAFETY: caller guarantees `p` is a valid NUL-terminated string.
    unsafe { CStr::from_ptr(p) }.to_string_lossy()
}

const MAX_INTERNED_SERVICES: usize = 65_536;

struct ServiceKeyTable {
    names: Vec<&'static str>,
    by_name: HashMap<&'static str, i32>,
}

static SERVICE_KEYS: OnceLock<Mutex<ServiceKeyTable>> = OnceLock::new();

fn service_key_table() -> &'static Mutex<ServiceKeyTable> {
    SERVICE_KEYS.get_or_init(|| Mutex::new(ServiceKeyTable { names: Vec::new(), by_name: HashMap::new() }))
}

fn intern_service_key(name: &str) -> i32 {
    if name.is_empty() {
        return -1;
    }
    let mut table = service_key_table().lock().unwrap_or_else(|e| e.into_inner());
    if let Some(&key) = table.by_name.get(name) {
        return key;
    }
    if table.names.len() >= MAX_INTERNED_SERVICES {
        return -1;
    }
    let Ok(key) = i32::try_from(table.names.len()) else {
        return -1;
    };
    let leaked: &'static str = Box::leak(name.to_owned().into_boxed_str());
    table.names.push(leaked);
    table.by_name.insert(leaked, key);
    key
}

fn resolve_service_key(key: i32) -> Option<&'static str> {
    let idx = usize::try_from(key).ok()?;
    let table = service_key_table().lock().unwrap_or_else(|e| e.into_inner());
    table.names.get(idx).copied()
}

unsafe extern "C" fn service_key(name: *const c_char) -> i32 {
    if name.is_null() {
        return -1;
    }
    // SAFETY: NUL-terminated service name.
    let s = unsafe { cstr_cow(name) };
    intern_service_key(&s)
}

unsafe extern "C" fn service_k(
    key: i32,
    a1: *const c_char,
    a2: *const c_char,
    f: f32,
    result: *mut f32,
    sbuf: *mut c_char,
    scap: i32,
) -> i32 {
    let Some(s) = resolve_service_key(key) else {
        return 0;
    };
    bridge("service_k", 0, |e| {
        // SAFETY: NUL-terminated arguments (or null).
        let (k, v) = unsafe { (cstr_cow(a1), cstr_cow(a2)) };
        let r = Reply { result, sbuf, scap };
        call(e, s, &k, &v, f, &r)
    })
}

fn scene_index_of_path(e: &Engine, path: &str) -> i32 {
    // Slash- and case-insensitive: the same file can be spelled several ways.
    let norm = |p: &str| p.replace('\\', "/").to_ascii_lowercase();
    let want = norm(path);
    let scenes = e.settings().scenes_in_build();
    scenes.iter().position(|p| norm(p) == want).map_or(-1, |i| i as i32)
}

fn scene_active_name(e: &Engine) -> String {
    // The file name, not the name stored inside the file (a copied or renamed scene keeps the old one).
    let scene = e.scene().borrow();
    if scene.path.is_empty() {
        return scene.name.clone();
    }
    let file = scene.path.rsplit(['/', '\\']).next().unwrap_or("");
    file.rfind('.').map_or(file, |d| &file[..d]).to_owned()
}

unsafe extern "C" fn scene_op(op: i32, index: i32, path: *const c_char, buf: *mut c_char, cap: i32) -> i32 {
    let fallback = match op {
        4 | 8 | 9 | 10 | 11 | 12 | 13 => -1,
        _ => 0,
    };
    bridge("scene_op", fallback, |e| match op {
        0 => e.settings().scenes_in_build().len() as i32,
        1 => e.loaded_scenes().len() as i32,
        2 => e.active_scene_handle(),
        3 => i32::from(e.set_active_scene(index)),
        4 => {
            // SAFETY: NUL-terminated path (or null).
            let p = unsafe { cstr_cow(path) };
            scene_index_of_path(e, &p)
        }
        5 => e.pending_scene_op_count() as i32,
        6 => {
            // SAFETY: NUL-terminated path (or null).
            let p = unsafe { cstr_cow(path) };
            e.request_scene_load_additive(&p);
            1
        }
        7 => {
            // SAFETY: NUL-terminated handle/path (or null).
            let p = unsafe { cstr_cow(path) };
            e.request_scene_unload(&p);
            1
        }
        8 => {
            let scenes = e.settings().scenes_in_build();
            usize::try_from(index)
                .ok()
                .and_then(|i| scenes.get(i))
                // SAFETY: `cap` bytes (or null).
                .map_or(-1, |p| unsafe { copy_str(p, buf, cap) })
        }
        9 => {
            let scenes = e.loaded_scenes();
            usize::try_from(index)
                .ok()
                .and_then(|i| scenes.get(i))
                // SAFETY: `cap` bytes (or null).
                .map_or(-1, |sc| unsafe { copy_str(&sc.path, buf, cap) })
        }
        10 => {
            let scenes = e.loaded_scenes();
            usize::try_from(index)
                .ok()
                .and_then(|i| scenes.get(i))
                // SAFETY: `cap` bytes (or null).
                .map_or(-1, |sc| unsafe { copy_str(&sc.name, buf, cap) })
        }
        11 => {
            let scenes = e.loaded_scenes();
            usize::try_from(index).ok().and_then(|i| scenes.get(i)).map_or(-1, |sc| sc.handle)
        }
        12 => {
            let p = e.scene().borrow().path.clone();
            // SAFETY: `cap` bytes (or null).
            unsafe { copy_str(&p, buf, cap) }
        }
        13 => {
            let n = scene_active_name(e);
            // SAFETY: `cap` bytes (or null).
            unsafe { copy_str(&n, buf, cap) }
        }
        _ => fallback,
    })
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
        // SAFETY: NUL-terminated service name and arguments (or null).
        let (s, k, v) = unsafe { (cstr_cow(service), cstr_cow(a1), cstr_cow(a2)) };
        let r = Reply { result, sbuf, scap };
        call(e, &s, &k, &v, f, &r)
    })
}

fn call(e: &Engine, s: &str, k: &str, v: &str, f: f32, r: &Reply) -> i32 {
    if let Some(sub) = s.strip_prefix("profiler.") {
        use zengine_platform::profiler;
        match sub {
            "begin" => {
                profiler::begin_sample(k);
                return r.num(1.0);
            }
            "end" => {
                profiler::end_sample();
                return r.num(1.0);
            }
            "counter" => {
                profiler::Profiler::get().set_counter(k, f as f64);
                return r.num(1.0);
            }
            "getCounter" => {
                let val = profiler::Profiler::get().custom_counters().get(k).copied().unwrap_or(0.0);
                return r.num(val as f32);
            }
            "scriptSample" => {
                let phase = match v {
                    "FixedUpdate" => "Scripts.FixedUpdate",
                    "LateUpdate" => "Scripts.LateUpdate",
                    "Start" => "Scripts.Start",
                    "Awake" => "Scripts.Awake",
                    _ => "Scripts.Update",
                };
                profiler::Profiler::get().record_script_sample_in(phase, k, f as f64, 0);
                return r.num(1.0);
            }
            "deep" => {
                return r.num(if profiler::deep_profiling_enabled() { 1.0 } else { 0.0 });
            }
            "enabled" => {
                if !k.is_empty() && f > 0.5 {
                    profiler::set_thread_name(k);
                }
                return r.num(1.0);
            }
            _ => {}
        }
    }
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
        if s == "editor.takeReply" {
            return EDITOR_REPLY.with(|reply| reply.take().map_or(0, |value| r.large(&value)));
        }
        let once = s.strip_prefix("editor.once.").filter(|name| name.starts_with("editor."));
        if once.is_some() {
            EDITOR_REPLY.with(|reply| reply.take());
        }
        let mut num = r.current().unwrap_or(f);
        let mut out = String::new();
        if !hook(once.unwrap_or(s), k, v, f, &mut num, &mut out) {
            return 0;
        }
        r.num(num);
        let bytes = r.large(&out);
        if once.is_some() && bytes > r.scap {
            EDITOR_REPLY.with(|reply| reply.replace(Some(out)));
        }
        return bytes;
    }
    if let Some(op) = s.strip_prefix("prefs.") {
        return prefs(e, op, k, v, f, r);
    }
    match s {
        "fs.exists" => return i32::from(!k.is_empty() && files::is_file(k)),
        "fs.readText" => {
            return if k.is_empty() { 0 } else { files::read_text_file(k).ok().map_or(0, |t| r.large(&t)) };
        }
        "fs.readBase64" => {
            return if k.is_empty() {
                0
            } else {
                files::read_binary_file(k).ok().map_or(0, |b| r.large(&zengine_core::base64::encode(&b)))
            };
        }
        "scene.count" => return r.num(e.settings().scenes_in_build().len() as f32),
        "scene.pathByIndex" => {
            let scenes = e.settings().scenes_in_build();
            return usize::try_from(atoi(k)).ok().and_then(|i| scenes.get(i)).map_or(0, |p| r.str(p));
        }
        "scene.indexOfPath" => return r.num(scene_index_of_path(e, k) as f32),
        "scene.activePath" => return r.str(&e.scene().borrow().path),
        "scene.activeName" => return r.str(&scene_active_name(e)),
        "scene.pendingCount" => return r.num(e.pending_scene_op_count() as f32),
        "scene.loadedCount" => return r.num(e.loaded_scenes().len() as f32),
        "scene.loadedPathAt" => {
            let scenes = e.loaded_scenes();
            return usize::try_from(atoi(k)).ok().and_then(|i| scenes.get(i)).map_or(0, |sc| r.str(&sc.path));
        }
        "scene.loadedNameAt" => {
            let scenes = e.loaded_scenes();
            return usize::try_from(atoi(k)).ok().and_then(|i| scenes.get(i)).map_or(0, |sc| r.str(&sc.name));
        }
        "scene.loadedHandleAt" => {
            let scenes = e.loaded_scenes();
            return r
                .num(usize::try_from(atoi(k)).ok().and_then(|i| scenes.get(i)).map_or(-1.0, |sc| sc.handle as f32));
        }
        "scene.activeHandle" => return r.num(e.active_scene_handle() as f32),
        "scene.setActive" => return r.num(if e.set_active_scene(atoi(k)) { 1.0 } else { 0.0 }),
        "scene.loadAdditive" => {
            e.request_scene_load_additive(k);
            return r.num(1.0);
        }
        "scene.unload" => {
            e.request_scene_unload(k);
            return r.num(1.0);
        }
        "scene.dontDestroyOnLoad" => {
            let go = k.trim().parse::<u64>().unwrap_or(0) as zengine_core::ObjectId;
            if go != 0 {
                e.dont_destroy_on_load(go);
            }
            return r.num(if go != 0 { 1.0 } else { 0.0 });
        }
        "scene.findComponents" => {
            let include_inactive = v == "1";
            let scene = e.scene().borrow();
            let ids = scene.component_ids_by_name(k, include_inactive);
            let mut out = String::with_capacity(ids.len() * 11);
            for (idx, id) in ids.iter().enumerate() {
                if idx > 0 {
                    out.push(' ');
                }
                let _ = std::fmt::Write::write_fmt(&mut out, format_args!("{id}"));
            }
            return r.large(&out);
        }
        "scene.findFirstComponent" => {
            let include_inactive = v == "1";
            let scene = e.scene().borrow();
            let id = scene.first_component_id_by_name(k, include_inactive).unwrap_or(0);
            return r.str(&id.to_string());
        }
        "scene.findByTag" => {
            let scene = e.scene().borrow();
            let ids = scene.object_ids_by_tag(k);
            let mut out = String::with_capacity(ids.len() * 11);
            for (idx, id) in ids.iter().enumerate() {
                if idx > 0 {
                    out.push(' ');
                }
                let _ = std::fmt::Write::write_fmt(&mut out, format_args!("{id}"));
            }
            return r.large(&out);
        }
        "input.touches" | "input.pen" => return touches(e, s, r),
        "asset.refFromPath" => return r.str(&e.db().borrow().ref_from_path(k)),
        "asset.pathFromRef" => return r.str(&e.db().borrow().path_from_ref(k)),
        "asset.spriteInfo" => {
            if k.is_empty() {
                return 0;
            }
            let mut db = e.db().borrow_mut();
            let Some(tex) = db.load_texture(k) else { return 0 };
            let (base_ref, sub_name) = match zengine_assets::split_sub_ref(k) {
                Some((g, s)) => (g.to_owned(), Some(s)),
                None => (k.to_owned(), None),
            };
            let src_w = if tex.source_width > 0 { tex.source_width } else { tex.width }.max(1) as f32;
            let src_h = if tex.source_height > 0 { tex.source_height } else { tex.height }.max(1) as f32;
            let (name, rect, pivot, border, ppu) = if let Some(sub) = sub_name.and_then(|n| tex.sprite_region(n)) {
                let ppu = if sub.pixels_per_unit > 0.0 {
                    sub.pixels_per_unit
                } else if tex.sprite_pixels_per_unit > 0.0 {
                    tex.sprite_pixels_per_unit
                } else {
                    100.0
                };
                (sub.name.clone(), sub.rect, sub.pivot, sub.border, ppu)
            } else {
                let ppu = if tex.sprite_pixels_per_unit > 0.0 { tex.sprite_pixels_per_unit } else { 100.0 };
                let border = [
                    tex.sprite_border[0] as f32,
                    tex.sprite_border[1] as f32,
                    tex.sprite_border[2] as f32,
                    tex.sprite_border[3] as f32,
                ];
                (tex.name.clone(), [0.0, 0.0, src_w, src_h], tex.sprite_pivot, border, ppu)
            };
            let j = json!({
                "name": name,
                "textureRef": base_ref,
                "texWidth": tex.width,
                "texHeight": tex.height,
                "rect": rect,
                "pivot": pivot,
                "border": border,
                "ppu": ppu
            });
            return r.large(&j.to_string());
        }
        "asset.textureInfo" => {
            if k.is_empty() {
                return 0;
            }
            let mut db = e.db().borrow_mut();
            let Some(tex) = db.load_texture(k) else { return 0 };
            let j = json!({
                "name": tex.name,
                "width": tex.width,
                "height": tex.height,
                "sRGB": tex.srgb,
                "mipmaps": tex.mipmaps,
                "filterMode": tex.filter_mode,
                "wrapMode": tex.wrap_mode
            });
            return r.large(&j.to_string());
        }
        "asset.instantiatePrefab" => {
            if k.is_empty() {
                return 0;
            }
            let parent = if v.is_empty() { None } else { Some(id_of(v)).filter(|&id| id != 0) };
            let go = {
                let mut db = e.db().borrow_mut();
                let mut scene = e.scene().borrow_mut();
                zengine_assets::prefab::instantiate(&mut db, &mut scene, k, parent).unwrap_or(0)
            };
            if go != 0 {
                e.scripts().flush_pending(e.scene());
            }
            return r.num(go as f32);
        }
        "resources.find" | "resources.findAll" => {
            let norm = k.replace('\\', "/").trim_matches('/').to_ascii_lowercase();
            let want_type = v.trim();
            let db = e.db().borrow();
            let type_name = |t: zengine_assets::AssetType| -> &'static str {
                use zengine_assets::AssetType as T;
                match t {
                    T::Prefab => "Prefab",
                    T::Audio => "Audio",
                    T::Texture => "Texture",
                    T::Font => "Font",
                    T::Material => "Material",
                    T::Text => "Text",
                    T::ScriptableObject => "ScriptableObject",
                    T::Animation => "AnimationClip",
                    T::Tile => "Tile",
                    T::VisualTreeAsset => "VisualTreeAsset",
                    T::StyleSheet => "StyleSheet",
                    T::Scene => "Scene",
                    T::Mesh => "Mesh",
                    T::Shader => "Shader",
                    _ => "Other",
                }
            };
            let type_matches = |t: zengine_assets::AssetType| -> bool {
                want_type.is_empty()
                    || want_type.eq_ignore_ascii_case("Object")
                    || type_name(t).eq_ignore_ascii_case(want_type)
                    || (want_type.eq_ignore_ascii_case("Sprite") && t == zengine_assets::AssetType::Texture)
            };
            let rel_in_resources = |asset_path: &str| -> Option<String> {
                let p = asset_path.replace('\\', "/");
                let low = p.to_ascii_lowercase();
                let start = if let Some(idx) = low.rfind("/resources/") {
                    idx + "/resources/".len()
                } else if low.starts_with("resources/") {
                    "resources/".len()
                } else {
                    return None;
                };
                let rest = &p[start..];
                let no_ext = match rest.rfind('.') {
                    Some(dot) if rest.rfind('/').is_none_or(|sl| dot > sl) => &rest[..dot],
                    _ => rest,
                };
                Some(no_ext.to_ascii_lowercase())
            };
            if s == "resources.find" {
                if norm.is_empty() {
                    return r.str("");
                }
                for rec in db.all() {
                    if !type_matches(rec.asset_type) {
                        continue;
                    }
                    if let Some(rel) = rel_in_resources(&rec.path)
                        && rel == norm
                    {
                        return r.str(&format!("{}|{}", rec.guid, type_name(rec.asset_type)));
                    }
                }
                // Check sprite sheet subregions: "Resources/Sheet/SubName" or "Resources/Sheet#SubName".
                if want_type.is_empty()
                    || want_type.eq_ignore_ascii_case("Sprite")
                    || want_type.eq_ignore_ascii_case("Object")
                {
                    let split = norm.rsplit_once('#').or_else(|| norm.rsplit_once('/'));
                    if let Some((parent_rel, sub_low)) = split {
                        for rec in db.all() {
                            if rec.asset_type != zengine_assets::AssetType::Texture {
                                continue;
                            }
                            if let Some(rel) = rel_in_resources(&rec.path)
                                && rel == parent_rel
                            {
                                let meta = db.sprite_meta(&rec.path);
                                if let Some(sr) = meta.sprites.iter().find(|s| s.name.eq_ignore_ascii_case(sub_low)) {
                                    return r.str(&format!("{}#{}|Sprite", rec.guid, sr.name));
                                }
                            }
                        }
                    }
                }
                return r.str("");
            } else {
                let mut lines: Vec<String> = Vec::new();
                for rec in db.all() {
                    if !type_matches(rec.asset_type) {
                        continue;
                    }
                    let Some(rel) = rel_in_resources(&rec.path) else { continue };
                    let exact = !norm.is_empty() && rel == norm;
                    let under = norm.is_empty() || exact || rel.starts_with(&format!("{norm}/"));
                    if !under {
                        continue;
                    }
                    if want_type.eq_ignore_ascii_case("Sprite") && rec.asset_type == zengine_assets::AssetType::Texture
                    {
                        let meta = db.sprite_meta(&rec.path);
                        if !meta.sprites.is_empty() {
                            for sr in &meta.sprites {
                                lines.push(format!("{}#{}|Sprite", rec.guid, sr.name));
                            }
                            continue;
                        }
                    }
                    lines.push(format!("{}|{}", rec.guid, type_name(rec.asset_type)));
                }
                return r.large(&lines.join("\n"));
            }
        }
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
                if let Some(map) = d.bindings.as_object_mut() {
                    if go != 0 {
                        map.insert(track, json!({"$ref": go}));
                    } else {
                        map.remove(&track);
                    }
                }
            }
            if e.state() == PlayState::Edit {
                e.mark_scene_dirty();
            }
            return r.num(1.0);
        }
        // ScreenCapture.CaptureScreenshot(k, superSize f).
        "screen.capture" => {
            if k.is_empty() {
                return 0;
            }
            e.request_screenshot(k, f as i32);
            return 1;
        }
        "screen.safeArea" => {
            let (w, h) = (e.screen_width.get().max(0), e.screen_height.get().max(0));
            return r.str(&format!("0 0 {w} {h}"));
        }
        "cursor.setCursor" => {
            if k.is_empty() {
                *e.custom_cursor.borrow_mut() = None;
                e.custom_cursor_version.set(e.custom_cursor_version.get().wrapping_add(1));
                return 1;
            }
            let tex = e.db().borrow_mut().load_texture(k);
            let Some(tex) = tex else { return 0 };
            if tex.width <= 0 || tex.height <= 0 || tex.rgba.len() < (tex.width as usize * tex.height as usize * 4) {
                return 0;
            }
            let mut parts = v.split_whitespace();
            let hx = parts.next().and_then(|s| s.parse::<f32>().ok()).unwrap_or(0.0).max(0.0) as u16;
            let hy = parts.next().and_then(|s| s.parse::<f32>().ok()).unwrap_or(0.0).max(0.0) as u16;
            *e.custom_cursor.borrow_mut() = Some(crate::engine::CustomCursorRequest {
                rgba: tex.rgba.clone(),
                width: tex.width as u32,
                height: tex.height as u32,
                hotspot_x: hx,
                hotspot_y: hy,
            });
            e.custom_cursor_version.set(e.custom_cursor_version.get().wrapping_add(1));
            return 1;
        }
        "ui.getSelected" => return r.num(e.ui().borrow().selected() as f32),
        "ui.setSelected" => {
            e.ui().borrow_mut().set_selected(id_of(k));
            return 1;
        }
        "ui.rect" => {
            let go = id_of(k);
            let (w, h) = (e.screen_width.get().max(1), e.screen_height.get().max(1));
            let Some([x, y, rw, rh]) = e.ui().borrow_mut().rect_of(&e.scene().borrow(), &e.db().borrow(), go, w, h)
            else {
                return 0;
            };
            return r.str(&format!("{x} {y} {rw} {rh}"));
        }
        "ui.screenToLocal" => {
            let go = id_of(k);
            let mut parts = v.split_whitespace();
            let Some(sx) = parts.next().and_then(|s| s.parse::<f32>().ok()) else { return 0 };
            let Some(sy) = parts.next().and_then(|s| s.parse::<f32>().ok()) else { return 0 };
            let cam_go = parts.next().map_or(0, id_of);
            let (w, h) = (e.screen_width.get().max(1), e.screen_height.get().max(1));
            let Some(p) = e.ui().borrow_mut().screen_to_local_point(
                &e.scene().borrow(),
                &e.db().borrow(),
                go,
                zengine_math::Vec2::new(sx, sy),
                cam_go,
                w,
                h,
            ) else {
                return 0;
            };
            return r.str(&format!("{} {}", p.x, p.y));
        }
        "ui.scrollNormalized" => {
            let mut parts = v.split_whitespace();
            let x = parts.next().and_then(|s| s.parse::<f32>().ok()).unwrap_or(0.0);
            let y = parts.next().and_then(|s| s.parse::<f32>().ok()).unwrap_or(1.0);
            e.ui().borrow().set_scroll_normalized(&mut e.scene().borrow_mut(), id_of(k), zengine_math::Vec2::new(x, y));
            return 1;
        }
        "ui.buttonAddClick" => {
            let btn_cid = id_of(k);
            let entry = if v.trim_start().starts_with('{') {
                let Ok(val) = serde_json::from_str::<Json>(v) else { return 0 };
                let target = val.get("target").and_then(Json::as_u64).unwrap_or(0) as zengine_core::ObjectId;
                let method = val.get("method").and_then(Json::as_str).unwrap_or("").trim();
                if target == 0 || method.is_empty() {
                    return 0;
                }
                let mut obj = json!({"target": {"$ref": target}, "method": method});
                if let Some(arg) = val.get("arg")
                    && !arg.is_null()
                {
                    obj["arg"] = arg.clone();
                }
                if let Some(arg_type) = val.get("argType").and_then(Json::as_str) {
                    obj["argType"] = Json::String(arg_type.to_owned());
                }
                obj
            } else {
                let mut parts = v.splitn(2, ' ');
                let target = parts.next().map_or(0, id_of);
                let method = parts.next().unwrap_or("").trim();
                if target == 0 || method.is_empty() {
                    return 0;
                }
                json!({"target": {"$ref": target}, "method": method})
            };
            let mut scene = e.scene().borrow_mut();
            let Some(btn) = scene.get_as_mut::<zengine_scene::components::UIButton>(btn_cid) else { return 0 };
            if !btn.on_click.is_array() {
                btn.on_click = Json::Array(Vec::new());
            }
            if let Some(arr) = btn.on_click.as_array_mut() {
                arr.push(entry);
            }
            return 1;
        }
        "ui.buttonClearClicks" => {
            let mut scene = e.scene().borrow_mut();
            let Some(btn) = scene.get_as_mut::<zengine_scene::components::UIButton>(id_of(k)) else { return 0 };
            btn.on_click = Json::Array(Vec::new());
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
    if s.starts_with("cloth.") {
        return world::cloth(e, s, k, v, r);
    }
    match s {
        "input.touchSupported" => r.num(if input::touch_supported() { 1.0 } else { 0.0 }),
        "input.gamepadInfo" => {
            let info = input::gamepad_info();
            r.str(&format!("{}|{}|{}|{}", info.kind as i32, info.vendor_id, info.product_id, info.name))
        }
        "audio.playOneShot" => {
            let comp = id_of(k);
            let ok = e.audio().borrow_mut().play_one_shot(&e.scene().borrow(), &e.db().borrow(), comp, v, f);
            r.num(if ok { 1.0 } else { 0.0 })
        }
        "audio.playClipAtPoint" => {
            let mut pos = [0.0f32; 3];
            for (slot, tok) in pos.iter_mut().zip(v.split_whitespace()) {
                *slot = tok.parse::<f32>().unwrap_or(0.0);
            }
            let ok = e.audio().borrow_mut().play_clip_at_point(
                &e.db().borrow(),
                k,
                zengine_math::Vec3::new(pos[0], pos[1], pos[2]),
                f,
            );
            r.num(if ok { 1.0 } else { 0.0 })
        }
        "audio.pause" => {
            e.audio().borrow_mut().pause(id_of(k));
            r.num(1.0)
        }
        "audio.unpause" => {
            e.audio().borrow_mut().unpause(id_of(k));
            r.num(1.0)
        }
        "audio.getTime" => r.num(e.audio().borrow().playback_time(id_of(k))),
        "audio.setTime" => {
            e.audio().borrow_mut().set_playback_time(id_of(k), f);
            r.num(1.0)
        }
        "audio.getListenerPause" => r.num(if e.audio().borrow().listener_pause() { 1.0 } else { 0.0 }),
        "audio.setListenerPause" => {
            e.audio().borrow_mut().set_listener_pause(f != 0.0);
            r.num(1.0)
        }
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
            e.settings_mut().antialiasing = (f as i32).clamp(0, 5);
            1
        }
        "quality.getLevel" => r.num(e.settings().active_quality_level as f32),
        "quality.setLevel" => {
            e.settings_mut().apply_quality_level(f as i32);
            1
        }
        "quality.count" => {
            let s = e.settings();
            r.num(s.quality_profile_names().len() as f32)
        }
        "quality.getName" => {
            let names = e.settings().quality_profile_names();
            let raw_idx = k.parse::<i32>().unwrap_or(f as i32);
            let idx = raw_idx.clamp(0, names.len().saturating_sub(1) as i32) as usize;
            r.str(names.get(idx).map_or("", String::as_str))
        }
        "quality.getShadowDistance" => r.num(e.settings().shadow_distance),
        "quality.setShadowDistance" => {
            e.settings_mut().shadow_distance = f.clamp(1.0, 100_000.0);
            1
        }
        "quality.getShadowCascades" => r.num(e.settings().shadow_cascades as f32),
        "quality.setShadowCascades" => {
            e.settings_mut().shadow_cascades = (f as i32).clamp(1, 4);
            1
        }
        "quality.getShadowResolution" => r.num(e.settings().render_config.shadow_resolution as f32),
        "quality.setShadowResolution" => {
            let mut s = e.settings_mut();
            s.render_config.shadow_resolution =
                zengine_render::clamp_resolution(f.max(0.0) as u32, &zengine_render::SHADOW_RESOLUTIONS);
            1
        }
        "quality.getLodBias" => r.num(e.settings().render_config.lod_bias),
        "quality.setLodBias" => {
            e.settings_mut().render_config.lod_bias = f.clamp(0.1, 8.0);
            1
        }
        "quality.getAnisotropicFiltering" => r.num(e.settings().render_config.anisotropic_filtering as f32),
        "quality.setAnisotropicFiltering" => {
            e.settings_mut().render_config.anisotropic_filtering = (f as i32).clamp(1, 16);
            1
        }
        "pipeline.getAsset" => r.str(&e.settings().render_pipeline),
        "pipeline.setAsset" => {
            e.settings_mut().render_pipeline = k.to_owned();
            *e.pipeline_asset_cache.borrow_mut() = None;
            1
        }
        "pipeline.getPassEnabled" => {
            let c = e.settings().render_config;
            let on = match k {
                "shadows" => c.shadows_enabled,
                "skybox" => c.skybox_enabled,
                "opaque" => c.opaque_enabled,
                "transparent" => c.transparent_enabled,
                "overlays" => c.overlays_enabled,
                "postProcessing" => c.post_processing_enabled,
                _ => false,
            };
            r.num(i32::from(on) as f32)
        }
        "pipeline.setPassEnabled" => {
            let on = f != 0.0;
            let c = &mut e.settings_mut().render_config;
            match k {
                "shadows" => c.shadows_enabled = on,
                "skybox" => c.skybox_enabled = on,
                "opaque" => c.opaque_enabled = on,
                "transparent" => c.transparent_enabled = on,
                "overlays" => c.overlays_enabled = on,
                "postProcessing" => c.post_processing_enabled = on,
                _ => {}
            }
            1
        }
        "pipeline.registerFeature" => {
            let ev = zengine_render::CameraEvent::from_i32(f as i32)
                .unwrap_or(zengine_render::CameraEvent::AfterForwardOpaque);
            let cb = serde_json::from_str::<zengine_core::Json>(v)
                .ok()
                .and_then(|j| zengine_render::CommandBuffer::from_json(&j));
            if let Some(mut cb) = cb {
                if !k.is_empty() && cb.name.is_empty() {
                    cb.name = k.to_owned();
                }
                let mut list = e.pipeline_features.borrow_mut();
                if !cb.name.is_empty() {
                    list.retain(|(prev_ev, prev_cb)| !(*prev_ev == ev && prev_cb.name == cb.name));
                }
                list.push((ev, std::sync::Arc::new(cb)));
                1
            } else {
                0
            }
        }
        "pipeline.removeFeature" => {
            let mut list = e.pipeline_features.borrow_mut();
            let before = list.len();
            list.retain(|(_, cb)| cb.name != k);
            i32::from(list.len() < before)
        }
        "pipeline.clearFeatures" => {
            e.pipeline_features.borrow_mut().clear();
            1
        }
        "physics.setSolverIterations" => {
            let iters = (f as i32).clamp(1, 32) as u32;
            e.settings_mut().physics_tuning.solver_iterations = iters;
            let t = e.settings().physics_tuning;
            e.physics().borrow_mut().set_tuning(t);
            e.physics_2d().borrow_mut().set_tuning(t);
            1
        }
        "physics.getSolverIterations" => r.num(e.settings().physics_tuning.solver_iterations as f32),
        "audio.setSpeedOfSound" => {
            e.settings_mut().audio_config.speed_of_sound = f.clamp(10.0, 5000.0);
            let ac = e.settings().audio_config;
            e.audio().borrow_mut().set_config(ac);
            1
        }
        "audio.getSpeedOfSound" => r.num(e.settings().audio_config.speed_of_sound),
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
        "screen.getFullscreen" => {
            let m = e.fullscreen_mode.get();
            r.num(if m == 0 || m == 1 { 1.0 } else { 0.0 })
        }
        "screen.setFullscreen" => {
            let on = f != 0.0;
            e.fullscreen_request.set(i32::from(on));
            e.fullscreen_mode_request.set(if on { 1 } else { 3 });
            1
        }
        "screen.getFullscreenMode" => r.num(e.fullscreen_mode.get() as f32),
        "screen.setFullscreenMode" => {
            let mode = (f as i32).clamp(0, 3);
            e.fullscreen_mode_request.set(mode);
            e.fullscreen_request.set(i32::from(mode == 0 || mode == 1));
            1
        }
        "screen.setResolution" => {
            e.resolution_request.set([f as i32, atoi(k)]);
            let on = atoi(v) != 0;
            e.fullscreen_request.set(i32::from(on));
            e.fullscreen_mode_request.set(if on { 1 } else { 3 });
            e.refresh_rate_request.set(0);
            1
        }
        "screen.setResolutionMode" => {
            // f: width, k: "height refreshHz", v: FullScreenMode (0..3)
            let mut parts = k.split_whitespace();
            let h = parts.next().map_or(0, atoi);
            let hz = parts.next().map_or(0, atoi).max(0);
            let mode = atoi(v).clamp(0, 3);
            e.resolution_request.set([f as i32, h]);
            e.refresh_rate_request.set(hz);
            e.fullscreen_mode_request.set(mode);
            e.fullscreen_request.set(i32::from(mode == 0 || mode == 1));
            1
        }
        "screen.currentResolution" => {
            let [w, h, hz] = e.current_resolution.get();
            let w = if w > 0 { w } else { e.screen_width.get().max(1) };
            let h = if h > 0 { h } else { e.screen_height.get().max(1) };
            let hz = hz.max(1);
            r.str(&format!("{w}x{h}@{hz}"))
        }
        "screen.resolutions" => {
            let list = e.available_resolutions.borrow();
            let out = if list.is_empty() {
                let [w, h, hz] = e.current_resolution.get();
                let w = if w > 0 { w } else { e.screen_width.get().max(1) };
                let h = if h > 0 { h } else { e.screen_height.get().max(1) };
                format!("{w}x{h}@{}", hz.max(1))
            } else {
                list.iter().map(|[w, h, hz]| format!("{w}x{h}@{hz}")).collect::<Vec<_>>().join(";")
            };
            r.large(&out)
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
    let Some(map) = p.as_object_mut() else { return 0 };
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
    a.service_key = Some(service_key);
    a.service_k = Some(service_k);
    a.scene_op = Some(scene_op);
}
