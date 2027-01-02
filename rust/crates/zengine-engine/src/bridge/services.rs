//! Engine services addressed by interned key (`service_key` / `service_k`), plus direct binary and owned-buffer
//! bridges (`binary_op`, `alloc_reply`, `free_buf`).
//!
//! Returns 0 when the service does not exist. Numbers go to `result`; strings go to `sbuf` and the call returns 1,
//! except the long replies (script fields, editor services, touches, asset text, timeline data, ...) which return
//! the string length + 1 so that callers can retry with a bigger buffer.

use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::c_char;
use std::fmt::Write as _;
use std::path::Path;
use std::sync::{Mutex, OnceLock};

use serde_json::json;
use zengine_core::{Json, files};
use zengine_platform::input::{self, TouchPhase};
use zengine_scene::components::{
    EmitterTransform, ParticleEmitParams, ParticleSystem, PlayableDirector, ScriptComponent,
};
use zengine_script::NativeApi;

use super::{atoi, bridge, copy_out, copy_str, cstr_cow, editor_hooks, id_of, uitk, world};
use crate::{Engine, PlayState};

thread_local! {
    /// Thread-local mirror of `SERVICE_KEYS.names` so hot `service_k` calls avoid locking the global mutex.
    static LOCAL_SERVICE_NAMES: RefCell<Vec<&'static str>> = const { RefCell::new(Vec::new()) };
}

/// Where a `service_k` answer goes.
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

#[inline]
fn resolve_service_key(key: i32) -> Option<&'static str> {
    let idx = usize::try_from(key).ok()?;
    LOCAL_SERVICE_NAMES.with(|cache| {
        if let Some(&name) = cache.borrow().get(idx) {
            return Some(name);
        }
        let table = service_key_table().lock().unwrap_or_else(|e| e.into_inner());
        let name = table.names.get(idx).copied()?;
        let mut local = cache.borrow_mut();
        let have = local.len();
        if have < table.names.len() {
            local.extend_from_slice(&table.names[have..]);
        }
        Some(name)
    })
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

#[inline]
fn norm_path_byte(b: u8) -> u8 {
    if b == b'\\' { b'/' } else { b.to_ascii_lowercase() }
}

/// Zero-allocation slash- and ASCII-case-insensitive path comparison.
#[inline]
fn eq_path_ci(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).all(|(x, y)| norm_path_byte(x) == norm_path_byte(y))
}

/// Zero-allocation check whether `path` starts with `prefix` followed by `/` or `\`.
#[inline]
fn starts_with_path_dir_ci(path: &str, prefix: &str) -> bool {
    let pb = path.as_bytes();
    let nb = prefix.as_bytes();
    pb.len() > nb.len()
        && matches!(pb[nb.len()], b'/' | b'\\')
        && pb[..nb.len()].iter().zip(nb).all(|(&x, &y)| norm_path_byte(x) == norm_path_byte(y))
}

/// Extracts the extensionless slice after the last `Resources/` segment without heap allocation.
fn rel_in_resources_slice(asset_path: &str) -> Option<&str> {
    const NEEDLE: &[u8] = b"resources";
    let b = asset_path.as_bytes();
    if b.len() <= NEEDLE.len() {
        return None;
    }
    let mut found_start = None;
    for i in (0..=b.len() - NEEDLE.len() - 1).rev() {
        let sep_after = matches!(b[i + NEEDLE.len()], b'/' | b'\\');
        let sep_before = i == 0 || matches!(b[i - 1], b'/' | b'\\');
        if sep_after
            && sep_before
            && b[i..i + NEEDLE.len()].iter().zip(NEEDLE).all(|(&x, &y)| x.to_ascii_lowercase() == y)
        {
            found_start = Some(i + NEEDLE.len() + 1);
            break;
        }
    }
    let rest = &asset_path[found_start?..];
    let last_sep = rest.rfind(['/', '\\']);
    let no_ext = match rest.rfind('.') {
        Some(dot) if last_sep.is_none_or(|sl| dot > sl) => &rest[..dot],
        _ => rest,
    };
    Some(no_ext)
}

fn scene_index_of_path(e: &Engine, path: &str) -> i32 {
    // Slash- and case-insensitive: the same file can be spelled several ways.
    let scenes = e.settings().scenes_in_build();
    scenes.iter().position(|p| eq_path_ci(p, path)).map_or(-1, |i| i as i32)
}

fn scene_active_name_ref(scene: &zengine_scene::Scene) -> &str {
    // The file name, not the name stored inside the file (a copied or renamed scene keeps the old one).
    if scene.path.is_empty() {
        return &scene.name;
    }
    let file = scene.path.rsplit(['/', '\\']).next().unwrap_or("");
    file.rfind('.').map_or(file, |d| &file[..d])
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
            let scene = e.scene().borrow();
            // SAFETY: `cap` bytes (or null).
            unsafe { copy_str(&scene.path, buf, cap) }
        }
        14 => i32::from(e.is_scene_loaded(index)),
        15 => {
            e.request_end_of_frame();
            1
        }
        13 => {
            let scene = e.scene().borrow();
            // SAFETY: `cap` bytes (or null).
            unsafe { copy_str(scene_active_name_ref(&scene), buf, cap) }
        }
        _ => fallback,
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
    if s == "script.getFields" {
        let scene = e.scene().borrow();
        let Some(sc) = scene.get_as::<ScriptComponent>(id_of(k)) else { return 0 };
        return r.large(&dump(&sc.fields));
    }
    if s == "script.setFields" {
        let mut scene = e.scene().borrow_mut();
        let Some(sc) = scene.get_as_mut::<ScriptComponent>(id_of(k)) else { return 0 };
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
        return r.large(&out);
    }
    if let Some(op) = s.strip_prefix("prefs.") {
        return prefs(e, op, k, v, f, r);
    }
    match s {
        "fs.exists" => return i32::from(!k.is_empty() && files::is_file(k)),
        "fs.readText" => {
            return if k.is_empty() { 0 } else { files::read_text_file(k).ok().map_or(0, |t| r.large(&t)) };
        }
        "scene.count" => return r.num(e.settings().scenes_in_build().len() as f32),
        "scene.pathByIndex" => {
            let scenes = e.settings().scenes_in_build();
            return usize::try_from(atoi(k)).ok().and_then(|i| scenes.get(i)).map_or(0, |p| r.str(p));
        }
        "scene.indexOfPath" => return r.num(scene_index_of_path(e, k) as f32),
        "scene.activePath" => return r.str(&e.scene().borrow().path),
        "scene.activeName" => {
            let scene = e.scene().borrow();
            return r.str(scene_active_name_ref(&scene));
        }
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
                "depth": tex.depth,
                "is3D": tex.is_volume(),
                "format": tex.format as i32,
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
            let want_path = k.trim_matches(['/', '\\']);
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
            if s == "resources.find" {
                if want_path.is_empty() {
                    return r.str("");
                }
                for rec in db.all() {
                    if !type_matches(rec.asset_type) {
                        continue;
                    }
                    if let Some(rel) = rel_in_resources_slice(&rec.path)
                        && eq_path_ci(rel, want_path)
                    {
                        return r.str(&format!("{}|{}", rec.guid, type_name(rec.asset_type)));
                    }
                }
                // Check sprite sheet subregions: "Resources/Sheet/SubName" or "Resources/Sheet#SubName".
                if want_type.is_empty()
                    || want_type.eq_ignore_ascii_case("Sprite")
                    || want_type.eq_ignore_ascii_case("Object")
                {
                    let split = want_path.rsplit_once('#').or_else(|| want_path.rsplit_once(['/', '\\']));
                    if let Some((parent_rel, sub_name)) = split {
                        for rec in db.all() {
                            if rec.asset_type != zengine_assets::AssetType::Texture {
                                continue;
                            }
                            if let Some(rel) = rel_in_resources_slice(&rec.path)
                                && eq_path_ci(rel, parent_rel)
                            {
                                let meta = db.sprite_meta(&rec.path);
                                if let Some(sr) = meta.sprites.iter().find(|s| s.name.eq_ignore_ascii_case(sub_name)) {
                                    return r.str(&format!("{}#{}|Sprite", rec.guid, sr.name));
                                }
                            }
                        }
                    }
                }
                return r.str("");
            } else {
                let mut out = String::new();
                for rec in db.all() {
                    if !type_matches(rec.asset_type) {
                        continue;
                    }
                    let Some(rel) = rel_in_resources_slice(&rec.path) else { continue };
                    let under =
                        want_path.is_empty() || eq_path_ci(rel, want_path) || starts_with_path_dir_ci(rel, want_path);
                    if !under {
                        continue;
                    }
                    if want_type.eq_ignore_ascii_case("Sprite") && rec.asset_type == zengine_assets::AssetType::Texture
                    {
                        let meta = db.sprite_meta(&rec.path);
                        if !meta.sprites.is_empty() {
                            for sr in &meta.sprites {
                                if !out.is_empty() {
                                    out.push('\n');
                                }
                                let _ = write!(out, "{}#{}|Sprite", rec.guid, sr.name);
                            }
                            continue;
                        }
                    }
                    if !out.is_empty() {
                        out.push('\n');
                    }
                    let _ = write!(out, "{}|{}", rec.guid, type_name(rec.asset_type));
                }
                return r.large(&out);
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
        "app.dataPath" => r.str(&format!("{}/Assets", e.project_root().display())),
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
            let p = e.active_pipeline();
            r.num(match k {
                "budget" => p.streaming_budget_mb,
                "maxReduction" => p.streaming_max_level_reduction as f32,
                _ => p.texture_streaming as i32 as f32,
            })
        }
        "quality.setStreaming" => {
            e.mutate_active_pipeline(|p| match k {
                "budget" => p.streaming_budget_mb = f.max(0.0),
                "maxReduction" => p.streaming_max_level_reduction = (f as i32).clamp(0, 7),
                _ => p.texture_streaming = f != 0.0,
            });
            1
        }
        // QualitySettings.antiAliasing: active pipeline's AA mode (0..=6).
        "quality.getAntiAliasing" => r.num(e.active_pipeline().antialiasing as f32),
        "quality.setAntiAliasing" => {
            e.mutate_active_pipeline(|p| p.antialiasing = (f as i32).clamp(0, 6));
            1
        }
        "quality.getLevel" => r.num(e.active_quality_level() as f32),
        "quality.setLevel" => {
            e.set_runtime_quality_level(f as i32);
            1
        }
        "quality.count" => r.num(e.settings().quality_level_names().len() as f32),
        "quality.getName" => {
            let names = e.settings().quality_level_names();
            let raw_idx = k.parse::<i32>().unwrap_or(f as i32);
            let idx = raw_idx.clamp(0, names.len().saturating_sub(1) as i32) as usize;
            r.str(names.get(idx).map_or("", String::as_str))
        }
        "quality.getShadowDistance" => r.num(e.active_pipeline().shadow_distance),
        "quality.setShadowDistance" => {
            e.mutate_active_pipeline(|p| p.shadow_distance = f.clamp(1.0, 100_000.0));
            1
        }
        "quality.getShadowCascades" => r.num(e.active_pipeline().shadow_cascades as f32),
        "quality.setShadowCascades" => {
            e.mutate_active_pipeline(|p| p.shadow_cascades = (f as i32).clamp(1, 4));
            1
        }
        "quality.getShadowResolution" => r.num(e.active_pipeline().config.shadow_resolution as f32),
        "quality.setShadowResolution" => {
            e.mutate_active_pipeline(|p| {
                p.config.shadow_resolution =
                    zengine_render::clamp_resolution(f.max(0.0) as u32, &zengine_render::SHADOW_RESOLUTIONS);
            });
            1
        }
        "quality.getLodBias" => r.num(e.active_pipeline().config.lod_bias),
        "quality.setLodBias" => {
            e.mutate_active_pipeline(|p| p.config.lod_bias = f.clamp(0.1, 8.0));
            1
        }
        "quality.getAnisotropicFiltering" => r.num(e.active_pipeline().config.anisotropic_filtering as f32),
        "quality.setAnisotropicFiltering" => {
            e.mutate_active_pipeline(|p| p.config.anisotropic_filtering = (f as i32).clamp(1, 16));
            1
        }
        "pipeline.getAsset" => r.str(&e.active_pipeline_ref()),
        "pipeline.setAsset" => {
            e.set_active_pipeline_ref(k.to_owned());
            1
        }
        "pipeline.getPassEnabled" => {
            let c = e.active_pipeline().config;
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
            e.mutate_active_pipeline(|p| match k {
                "shadows" => p.config.shadows_enabled = on,
                "skybox" => p.config.skybox_enabled = on,
                "opaque" => p.config.opaque_enabled = on,
                "transparent" => p.config.transparent_enabled = on,
                "overlays" => p.config.overlays_enabled = on,
                "postProcessing" => p.config.post_processing_enabled = on,
                _ => {}
            });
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
            e.fullscreen_mode_request.set(if on { 1 } else { 3 });
            1
        }
        "screen.getFullscreenMode" => r.num(e.fullscreen_mode.get() as f32),
        "screen.setFullscreenMode" => {
            let mode = (f as i32).clamp(0, 3);
            e.fullscreen_mode_request.set(mode);
            1
        }
        "screen.setResolution" => {
            e.resolution_request.set([f as i32, atoi(k)]);
            let on = atoi(v) != 0;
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

/// Binary payload bridge (`NativeApi::binary_op`) for zero-JSON / zero-Base64 paths.
#[allow(clippy::too_many_arguments)]
unsafe extern "C" fn binary_op(
    op: i32,
    s1: *const c_char,
    s2: *const c_char,
    in_ptr: *const u8,
    in_len: i32,
    out_ptr: *mut u8,
    out_cap: i32,
) -> i32 {
    let fallback = 0;
    bridge("binary_op", fallback, |e| match op {
        // 1: raw runtime mesh upload (`s1` = existingRef, `s2` = meshName, `in_ptr` = [vcount, icount, flags, raw...]).
        1 => {
            if in_ptr.is_null() || in_len < 12 {
                return 0;
            }
            // SAFETY: `in_ptr` holds `in_len` bytes, and `s1`/`s2` are NUL-terminated or null.
            let (existing, mesh_name, bytes) =
                unsafe { (cstr_cow(s1), cstr_cow(s2), std::slice::from_raw_parts(in_ptr, in_len as usize)) };
            let vcount = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as usize;
            let icount = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]) as usize;
            let flags = u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]);
            let Some(key) = world::upload_runtime_mesh(e, &existing, &mesh_name, vcount, icount, flags, &bytes[12..])
            else {
                return 0;
            };
            // SAFETY: `out_ptr` holds `out_cap` bytes (or null).
            unsafe { copy_str(&key, out_ptr.cast::<c_char>(), out_cap) }
        }
        // 2: binary `scene.findComponents` (`s1` = typeName, `s2` = "1" includeInactive) -> u32 IDs in `out_ptr`.
        2 => {
            // SAFETY: NUL-terminated strings (or null).
            let (tname, inc) = unsafe { (cstr_cow(s1), cstr_cow(s2)) };
            let scene = e.scene().borrow();
            let ids = scene.component_ids_by_name(&tname, inc.as_ref() == "1");
            let max_ids = (out_cap.max(0) as usize) / size_of::<u32>();
            let n = ids.len().min(max_ids);
            if !out_ptr.is_null() && n > 0 {
                // SAFETY: `out_ptr` holds `out_cap >= n * 4` bytes.
                unsafe { std::ptr::copy_nonoverlapping(ids.as_ptr().cast::<u8>(), out_ptr, n * size_of::<u32>()) };
            }
            ids.len() as i32
        }
        // 3: binary `scene.findByTag` (`s1` = tag) -> u32 IDs in `out_ptr`.
        3 => {
            // SAFETY: NUL-terminated tag (or null).
            let tag = unsafe { cstr_cow(s1) };
            let scene = e.scene().borrow();
            let ids = scene.object_ids_by_tag(&tag);
            let max_ids = (out_cap.max(0) as usize) / size_of::<u32>();
            let n = ids.len().min(max_ids);
            if !out_ptr.is_null() && n > 0 {
                // SAFETY: `out_ptr` holds `out_cap >= n * 4` bytes.
                unsafe { std::ptr::copy_nonoverlapping(ids.as_ptr().cast::<u8>(), out_ptr, n * size_of::<u32>()) };
            }
            ids.len() as i32
        }
        // 4: binary `timeline.directors` -> active enabled PlayableDirector u32 IDs in `out_ptr`.
        4 => {
            let scene = e.scene().borrow();
            let view = scene.view::<PlayableDirector>();
            if view.is_empty() {
                return 0;
            }
            let max_ids = (out_cap.max(0) as usize) / size_of::<u32>();
            let mut total = 0usize;
            for &id in view.iter() {
                if let Some(c) = scene.component(id)
                    && c.enabled
                    && scene.active_in_hierarchy(c.owner)
                {
                    if !out_ptr.is_null() && total < max_ids {
                        let dst = unsafe { out_ptr.add(total * size_of::<u32>()) };
                        // SAFETY: `out_ptr` holds `out_cap >= (total + 1) * 4` bytes.
                        unsafe { std::ptr::copy_nonoverlapping(id.to_ne_bytes().as_ptr(), dst, size_of::<u32>()) };
                    }
                    total += 1;
                }
            }
            total as i32
        }
        // 5: binary `ParticleSystem.Emit` (68-byte little-endian payload in `in_ptr`).
        5 => {
            if in_ptr.is_null() || in_len < 68 {
                return 0;
            }
            // SAFETY: `in_ptr` holds at least 68 bytes.
            let b = unsafe { std::slice::from_raw_parts(in_ptr, 68) };
            let ru32 = |o: usize| u32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]]);
            let rf32 = |o: usize| f32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]]);
            let comp = ru32(0);
            let count = ru32(4) as i32;
            let flags = ru32(8);
            let mut scene = e.scene().borrow_mut();
            let Some(owner) = scene.component_owner(comp) else { return 0 };
            let emitter = EmitterTransform::of(&scene, owner);
            let Some(ps) = scene.get_as_mut::<ParticleSystem>(comp) else { return 0 };
            if flags == 0 {
                ps.emit(count, Some(&emitter));
                return 1;
            }
            let params = ParticleEmitParams {
                position: (flags & 1 != 0).then(|| zengine_math::Vec3::new(rf32(12), rf32(16), rf32(20))),
                velocity: (flags & 2 != 0).then(|| zengine_math::Vec3::new(rf32(24), rf32(28), rf32(32))),
                start_lifetime: (flags & 4 != 0).then(|| rf32(36)),
                start_size: (flags & 8 != 0).then(|| rf32(40)),
                start_color: (flags & 16 != 0)
                    .then(|| zengine_math::Color::rgba(rf32(44), rf32(48), rf32(52), rf32(56))),
                rotation: (flags & 32 != 0).then(|| rf32(60)),
                angular_velocity: (flags & 64 != 0).then(|| rf32(64)),
                apply_shape_to_position: flags & 128 != 0,
            };
            ps.emit_with_params(count, Some(&emitter), &params);
            1
        }
        // 6: `MeshRenderer.HasPropertyBlock` (`in_len` carries `comp_id as i32`).
        6 => {
            let comp = in_len as u32;
            let scene = e.scene().borrow();
            let has = scene
                .get_as::<zengine_scene::components::MeshRenderer>(comp)
                .is_some_and(|mr| mr.property_block.as_object().is_some_and(|m| !m.is_empty()));
            i32::from(has)
        }
        // 7: `Camera` projection snapshot (`in_len` = camera comp id) -> 23 f32s (92 bytes) in `out_ptr`.
        7 => {
            if out_ptr.is_null() || out_cap < 23 * 4 {
                return 0;
            }
            let comp = in_len as u32;
            let (mut vals, target_tex) = {
                let scene = e.scene().borrow();
                let Some(entry) = scene.component(comp) else { return 0 };
                let Some(cam) = entry.data.downcast_ref::<zengine_scene::components::Camera>() else { return 0 };
                let owner = entry.owner;
                let pos = scene.position(owner);
                let rot = scene.rotation(owner);
                let flags: u32 =
                    u32::from(cam.orthographic) | (u32::from(cam.physical) << 1) | (((cam.gate_fit as u32) & 0xF) << 2);
                let vals = [
                    pos.x,
                    pos.y,
                    pos.z,
                    rot.x,
                    rot.y,
                    rot.z,
                    rot.w,
                    cam.field_of_view,
                    cam.near_clip,
                    cam.far_clip,
                    cam.ortho_size,
                    cam.viewport_position.x,
                    cam.viewport_position.y,
                    cam.viewport_size.x,
                    cam.viewport_size.y,
                    f32::from_bits(flags),
                    cam.focal_length,
                    cam.sensor_size.x,
                    cam.sensor_size.y,
                    cam.lens_shift.x,
                    cam.lens_shift.y,
                    e.screen_width.get() as f32,
                    e.screen_height.get() as f32,
                ];
                let tex = if cam.target_texture.is_empty() { None } else { Some(cam.target_texture.clone()) };
                (vals, tex)
            };
            if let Some(tex_ref) = target_tex
                && let Some(t) = e.db().borrow_mut().load_texture(&tex_ref).filter(|t| t.render_target)
            {
                vals[21] = t.width as f32;
                vals[22] = t.height as f32;
            }
            // SAFETY: `out_ptr` holds at least 92 bytes.
            unsafe { std::ptr::copy_nonoverlapping(vals.as_ptr().cast::<u8>(), out_ptr, 23 * 4) };
            1
        }
        // 8: 3D `Physics.RaycastBatch` (`in_ptr` = N * 36B commands, `out_ptr` = N * 32B hits).
        8 => {
            if in_ptr.is_null() || out_ptr.is_null() || in_len < 36 || out_cap < 32 {
                return 0;
            }
            let n = ((in_len as usize) / 36).min((out_cap as usize) / 32);
            // SAFETY: bounds checked above.
            let inp = unsafe { std::slice::from_raw_parts(in_ptr, n * 36) };
            // SAFETY: bounds checked above.
            let out = unsafe { std::slice::from_raw_parts_mut(out_ptr, n * 32) };
            let rf = |b: &[u8], o: usize| f32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]]);
            let ri = |b: &[u8], o: usize| i32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]]);
            let write_miss = |dst: &mut [u8]| dst.fill(0);
            let write_hit = |dst: &mut [u8], go: u32, dist: f32, p: zengine_math::Vec3, nm: zengine_math::Vec3| {
                dst[0..4].copy_from_slice(&go.to_le_bytes());
                dst[4..8].copy_from_slice(&dist.to_le_bytes());
                dst[8..12].copy_from_slice(&p.x.to_le_bytes());
                dst[12..16].copy_from_slice(&p.y.to_le_bytes());
                dst[16..20].copy_from_slice(&p.z.to_le_bytes());
                dst[20..24].copy_from_slice(&nm.x.to_le_bytes());
                dst[24..28].copy_from_slice(&nm.y.to_le_bytes());
                dst[28..32].copy_from_slice(&nm.z.to_le_bytes());
            };
            let active = e.physics().borrow().active();
            if active {
                let ph = e.physics().borrow();
                for i in 0..n {
                    let cmd = &inp[i * 36..(i + 1) * 36];
                    let origin = zengine_math::Vec3::new(rf(cmd, 0), rf(cmd, 4), rf(cmd, 8));
                    let dir = zengine_math::Vec3::new(rf(cmd, 12), rf(cmd, 16), rf(cmd, 20));
                    let max_d = rf(cmd, 24);
                    let mask = ri(cmd, 28);
                    let triggers = ri(cmd, 32) != 0;
                    let dst = &mut out[i * 32..(i + 1) * 32];
                    if let Some(h) = ph.raycast(origin, dir, max_d, mask, triggers) {
                        write_hit(dst, h.object, h.distance, h.point, h.normal);
                    } else {
                        write_miss(dst);
                    }
                }
            } else {
                let mut db = e.db().borrow_mut();
                let mut scene = e.scene().borrow_mut();
                for i in 0..n {
                    let cmd = &inp[i * 36..(i + 1) * 36];
                    let origin = zengine_math::Vec3::new(rf(cmd, 0), rf(cmd, 4), rf(cmd, 8));
                    let dir = zengine_math::Vec3::new(rf(cmd, 12), rf(cmd, 16), rf(cmd, 20));
                    let max_d = rf(cmd, 24);
                    let max_d = if max_d > 0.0 { max_d } else { 1e5 };
                    let ray = zengine_math::Ray { origin, dir: dir.normalize() };
                    let dst = &mut out[i * 32..(i + 1) * 32];
                    if let Some(h) = zengine_assets::raycast(&mut db, &mut scene, &ray, max_d, None) {
                        write_hit(dst, h.object, h.distance, h.point, h.normal);
                    } else {
                        write_miss(dst);
                    }
                }
            }
            n as i32
        }
        // 9: `Camera.main` lookup -> camera comp id (O(cameras), checks active "MainCamera" first, else first camera).
        9 => {
            let scene = e.scene().borrow();
            let cams = scene.view::<zengine_scene::components::Camera>();
            for &cid in cams.iter() {
                if let Some(c) = scene.component(cid)
                    && scene.get(c.owner).is_some_and(|o| o.tag == "MainCamera")
                    && scene.active_in_hierarchy(c.owner)
                {
                    return cid as i32;
                }
            }
            // Match `GameObject.FindWithTag("MainCamera")?.GetComponent<Camera>()` when an active object has the tag
            // without a Camera component: return 0 rather than falling back to an untagged camera.
            if scene
                .objects()
                .iter()
                .any(|&g| scene.get(g).is_some_and(|o| o.tag == "MainCamera") && scene.active_in_hierarchy(g))
            {
                return 0;
            }
            cams.first().copied().unwrap_or(0) as i32
        }
        // 10: raw runtime 3D texture upload (`s1` = existingRef, `s2` = name, `in_ptr` = [w, h, d, fmt, flags, raw...]).
        10 => {
            if in_ptr.is_null() || in_len < 20 {
                return 0;
            }
            // SAFETY: `in_ptr` holds `in_len` bytes, and `s1`/`s2` are NUL-terminated or null.
            let (existing, tex_name, bytes) =
                unsafe { (cstr_cow(s1), cstr_cow(s2), std::slice::from_raw_parts(in_ptr, in_len as usize)) };
            let ru32 = |o: usize| u32::from_le_bytes([bytes[o], bytes[o + 1], bytes[o + 2], bytes[o + 3]]);
            let w = ru32(0) as i32;
            let h = ru32(4) as i32;
            let d = ru32(8) as i32;
            let fmt = ru32(12) as i32;
            let flags = ru32(16);
            let Some(key) = world::upload_runtime_tex3d(e, &existing, &tex_name, w, h, d, fmt, flags, &bytes[20..])
            else {
                return 0;
            };
            // SAFETY: `out_ptr` holds `out_cap` bytes (or null).
            unsafe { copy_str(&key, out_ptr.cast::<c_char>(), out_cap) }
        }
        // 11: single `Transform` full read (`in_len` = go_id) -> 17 f32s (pos3, rot4, lossyScale3, localPos3, localRot4).
        11 => {
            if out_ptr.is_null() || out_cap < 17 * 4 {
                return 0;
            }
            let go = in_len as u32;
            let scene = e.scene().borrow();
            if !scene.is_alive(go) {
                return 0;
            }
            let pos = scene.position(go);
            let rot = scene.rotation(go);
            let sc = scene.lossy_scale(go);
            let tr = scene.transform(go);
            let lp = tr.local_position;
            let lr = tr.local_rotation;
            let vals = [
                pos.x, pos.y, pos.z, rot.x, rot.y, rot.z, rot.w, sc.x, sc.y, sc.z, lp.x, lp.y, lp.z, lr.x, lr.y, lr.z,
                lr.w,
            ];
            // SAFETY: `out_ptr` holds at least 68 bytes.
            unsafe { std::ptr::copy_nonoverlapping(vals.as_ptr().cast::<u8>(), out_ptr, 17 * 4) };
            1
        }
        // 12: single `Transform` batched write (`in_len` = go_id, `in_ptr` = 32B: [px,py,pz, qx,qy,qz,qw, mode_u32]).
        // mode 0 = world position + rotation, mode 1 = local position + rotation.
        12 => {
            if in_ptr.is_null() {
                return 0;
            }
            let go = in_len as u32;
            // SAFETY: caller passes 32 bytes.
            let b = unsafe { std::slice::from_raw_parts(in_ptr, 32) };
            let rf = |o: usize| f32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]]);
            let mode = u32::from_le_bytes([b[28], b[29], b[30], b[31]]);
            let p = zengine_math::Vec3::new(rf(0), rf(4), rf(8));
            let q = zengine_math::Quat::new(rf(12), rf(16), rf(20), rf(24)).normalized();
            let mut scene = e.scene().borrow_mut();
            if !scene.is_alive(go) {
                return 0;
            }
            if mode == 1 {
                let mut tr = scene.transform_mut(go);
                tr.local_position = p;
                tr.local_rotation = q;
            } else {
                let (lp, lq) = match scene.transform(go).parent() {
                    Some(parent) => (
                        scene.local_to_world(parent).inverse().transform_point(p),
                        (scene.rotation(parent).inverse() * q).normalized(),
                    ),
                    None => (p, q),
                };
                let mut tr = scene.transform_mut(go);
                tr.local_position = lp;
                tr.local_rotation = lq;
            }
            1
        }
        // 13: `Transform.Find` path lookup (`in_len` = go_id, `s1` = "a/b/c") -> found child go_id or 0.
        13 => {
            let mut cur = in_len as u32;
            // SAFETY: NUL-terminated path (or null).
            let path = unsafe { cstr_cow(s1) };
            if path.is_empty() {
                return 0;
            }
            let scene = e.scene().borrow();
            if !scene.is_alive(cur) {
                return 0;
            }
            let mut matched_any = false;
            for seg in path.split('/') {
                if seg.is_empty() {
                    continue;
                }
                matched_any = true;
                let Some(next) = scene
                    .transform(cur)
                    .children()
                    .iter()
                    .copied()
                    .find(|&ch| scene.get(ch).is_some_and(|o| o.name == seg))
                else {
                    return 0;
                };
                cur = next;
            }
            if matched_any { cur as i32 } else { 0 }
        }
        // 14: `Screen.safeArea` numeric -> 4 f32s [0, 0, w, h] in `out_ptr`.
        14 => {
            if out_ptr.is_null() || out_cap < 16 {
                return 0;
            }
            let vals = [0.0f32, 0.0, e.screen_width.get().max(0) as f32, e.screen_height.get().max(0) as f32];
            // SAFETY: `out_ptr` holds at least 16 bytes.
            unsafe { std::ptr::copy_nonoverlapping(vals.as_ptr().cast::<u8>(), out_ptr, 16) };
            1
        }
        // 15: `Input.touches` numeric -> 10 f32s (40 bytes) per touch in `out_ptr`, returns total count.
        15 => {
            if !e.input_enabled.get() {
                return 0;
            }
            let is = e.input_scale.get().max(1e-3);
            let o = e.input_origin.get();
            let h = e.screen_height.get() as f32;
            let i = input::input();
            let ts = i.touches();
            let max_n = (out_cap.max(0) as usize) / 40;
            if !out_ptr.is_null() {
                for (idx, p) in ts.iter().enumerate().take(max_n) {
                    let phase = match p.phase {
                        TouchPhase::Began => 0.0f32,
                        TouchPhase::Moved => 1.0,
                        TouchPhase::Stationary => 2.0,
                        TouchPhase::Ended => 3.0,
                        TouchPhase::Canceled => 4.0,
                    };
                    let rec = [
                        p.finger_id as f32,
                        (p.position.x - o.x) / is,
                        h - (p.position.y - o.y) / is,
                        p.delta.x / is,
                        -p.delta.y / is,
                        phase,
                        p.pressure,
                        p.radius / is,
                        p.tap_count as f32,
                        0.0,
                    ];
                    // SAFETY: `idx < max_n` guarantees `out_ptr` holds `(idx + 1) * 40` bytes.
                    unsafe { std::ptr::copy_nonoverlapping(rec.as_ptr().cast::<u8>(), out_ptr.add(idx * 40), 40) };
                }
            }
            ts.len() as i32
        }
        // 16: `Pen.Current` numeric -> 16 f32s (64 bytes) in `out_ptr`.
        16 => {
            if out_ptr.is_null() || out_cap < 64 {
                return 0;
            }
            let is = e.input_scale.get().max(1e-3);
            let o = e.input_origin.get();
            let h = e.screen_height.get() as f32;
            let on = e.input_enabled.get();
            let i = input::input();
            let p = i.pen();
            let b = |x: bool| if x { 1.0f32 } else { 0.0 };
            let vals = [
                b(on && p.in_range),
                b(on && p.contact),
                (p.position.x - o.x) / is,
                h - (p.position.y - o.y) / is,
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
            ];
            // SAFETY: `out_ptr` holds at least 64 bytes.
            unsafe { std::ptr::copy_nonoverlapping(vals.as_ptr().cast::<u8>(), out_ptr, 64) };
            1
        }
        // 17: `Gamepad` info numeric -> 3 i32s (kind, vendor, product) at 0..12 + UTF-8 name at 12..; returns name len.
        17 => {
            if out_ptr.is_null() || out_cap < 12 {
                return -1;
            }
            let info = input::gamepad_info();
            let hdr = [info.kind as i32, info.vendor_id as i32, info.product_id as i32];
            // SAFETY: `out_ptr` holds at least 12 bytes.
            unsafe { std::ptr::copy_nonoverlapping(hdr.as_ptr().cast::<u8>(), out_ptr, 12) };
            let name_bytes = info.name.as_bytes();
            let avail = (out_cap as usize).saturating_sub(12);
            let copy_n = name_bytes.len().min(avail);
            if copy_n > 0 {
                // SAFETY: `out_ptr.add(12)` holds `avail >= copy_n` bytes.
                unsafe { std::ptr::copy_nonoverlapping(name_bytes.as_ptr(), out_ptr.add(12), copy_n) };
            }
            name_bytes.len() as i32
        }
        // 18: `SpriteRenderer.bounds` numeric (`in_len` = go_id) -> 6 f32s (center3, size3) in `out_ptr`.
        18 => {
            if out_ptr.is_null() || out_cap < 24 {
                return 0;
            }
            let go = in_len as u32;
            let mut db = e.db().borrow_mut();
            let mut scene = e.scene().borrow_mut();
            let Some(b) = zengine_assets::object_bounds(&mut db, &mut scene, go) else {
                return 0;
            };
            let c = b.center();
            let s = b.max - b.min;
            let vals = [c.x, c.y, c.z, s.x, s.y, s.z];
            // SAFETY: `out_ptr` holds at least 24 bytes.
            unsafe { std::ptr::copy_nonoverlapping(vals.as_ptr().cast::<u8>(), out_ptr, 24) };
            1
        }
        // 19: numeric `Tilemap` / `GridLayout` operations (`in_ptr`: [sub_op: u32, comp_id: u32, ...]).
        19 => {
            if in_ptr.is_null() || in_len < 8 {
                return 0;
            }
            // SAFETY: `in_ptr` holds `in_len` bytes.
            let b = unsafe { std::slice::from_raw_parts(in_ptr, in_len as usize) };
            let ru32 = |o: usize| u32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]]);
            let ri32 = |o: usize| i32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]]);
            let rf32 = |o: usize| f32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]]);
            let sub = ru32(0);
            let comp = ru32(4);
            match sub {
                // 0: grid_of, 1: toCell, 2: toWorld, 3: bounds, 4: cell(flags+color), 7: hasTile, 8: count, 9: get
                0..=4 | 7..=9 => {
                    let scene = e.scene().borrow();
                    let Some(entry) = scene.component(comp) else { return 0 };
                    let owner = entry.owner;
                    if matches!(sub, 0..=2) {
                        let grid = if entry.data.is::<zengine_scene::components::Grid>() {
                            Some(comp)
                        } else if entry.data.is::<zengine_scene::components::Tilemap>() {
                            zengine_scene::components::grid_of(&scene, owner)
                        } else {
                            None
                        };
                        if sub == 0 {
                            return grid.unwrap_or(0) as i32;
                        }
                        let Some(gr) = grid.and_then(|g| scene.get_as::<zengine_scene::components::Grid>(g)) else {
                            return 0;
                        };
                        let w = scene.local_to_world(owner);
                        if sub == 1 {
                            if in_len < 20 || out_ptr.is_null() || out_cap < 8 {
                                return 0;
                            }
                            let (x, y) = gr.local_to_cell(w.inverse().transform_point(zengine_math::Vec3::new(
                                rf32(8),
                                rf32(12),
                                rf32(16),
                            )));
                            let res = [x, y];
                            // SAFETY: `out_ptr` holds at least 8 bytes.
                            unsafe { std::ptr::copy_nonoverlapping(res.as_ptr().cast::<u8>(), out_ptr, 8) };
                            return 1;
                        }
                        if in_len < 16 || out_ptr.is_null() || out_cap < 12 {
                            return 0;
                        }
                        let p = w.transform_point(gr.cell_center_local(ri32(8), ri32(12)));
                        let res = [p.x, p.y, p.z];
                        // SAFETY: `out_ptr` holds at least 12 bytes.
                        unsafe { std::ptr::copy_nonoverlapping(res.as_ptr().cast::<u8>(), out_ptr, 12) };
                        return 1;
                    }
                    let Some(tm) = scene.get_as::<zengine_scene::components::Tilemap>(comp) else { return 0 };
                    match sub {
                        3 => match tm.bounds() {
                            Some((x0, y0, x1, y1)) if !out_ptr.is_null() && out_cap >= 16 => {
                                let res = [x0, y0, x1, y1];
                                // SAFETY: `out_ptr` holds at least 16 bytes.
                                unsafe { std::ptr::copy_nonoverlapping(res.as_ptr().cast::<u8>(), out_ptr, 16) };
                                1
                            }
                            _ => 0,
                        },
                        4 => {
                            if in_len < 16 || out_ptr.is_null() || out_cap < 20 {
                                return 0;
                            }
                            let Some(cell) = tm.cell(ri32(8), ri32(12)) else { return 0 };
                            let col = cell.color;
                            let res = [f32::from_bits(cell.flags as u32), col.r, col.g, col.b, col.a];
                            // SAFETY: `out_ptr` holds at least 20 bytes.
                            unsafe { std::ptr::copy_nonoverlapping(res.as_ptr().cast::<u8>(), out_ptr, 20) };
                            1
                        }
                        7 => {
                            if in_len < 16 {
                                return 0;
                            }
                            i32::from(!tm.tile(ri32(8), ri32(12)).is_empty())
                        }
                        8 => tm.cell_count() as i32,
                        9 => {
                            if in_len < 16 {
                                return 0;
                            }
                            let t = tm.tile(ri32(8), ri32(12));
                            // SAFETY: `out_ptr` holds `out_cap` bytes (or null).
                            unsafe { copy_str(t, out_ptr.cast::<c_char>(), out_cap) }
                        }
                        _ => 0,
                    }
                }
                // 5: setColor, 6: setFlags, 10: setTile, 11: clearAll
                5 | 6 | 10 | 11 => {
                    let mut scene = e.scene().borrow_mut();
                    let Some(tm) = scene.get_as_mut::<zengine_scene::components::Tilemap>(comp) else { return 0 };
                    match sub {
                        5 => {
                            if in_len < 32 {
                                return 0;
                            }
                            tm.set_color(
                                ri32(8),
                                ri32(12),
                                zengine_math::Color::rgba(rf32(16), rf32(20), rf32(24), rf32(28)),
                            );
                            1
                        }
                        6 => {
                            if in_len < 20 {
                                return 0;
                            }
                            tm.set_flags(ri32(8), ri32(12), ri32(16) as u8);
                            1
                        }
                        10 => {
                            if in_len < 20 {
                                return 0;
                            }
                            // SAFETY: NUL-terminated tile reference (or null).
                            let rf = unsafe { cstr_cow(s1) };
                            tm.set_tile(ri32(8), ri32(12), rf.as_ref(), ri32(16) as u8);
                            1
                        }
                        11 => {
                            tm.clear_all();
                            1
                        }
                        _ => 0,
                    }
                }
                _ => 0,
            }
        }
        // 20: UI Toolkit hot operations. A zero result tells scripts to use the service path.
        20 if !in_ptr.is_null() && in_len == 8 => {
            // SAFETY: two u32s, optional NUL-terminated strings and the caller's output buffer.
            let (args, a, b) = unsafe { (std::slice::from_raw_parts(in_ptr, 8), cstr_cow(s1), cstr_cow(s2)) };
            let handle = u32::from_le_bytes([args[0], args[1], args[2], args[3]]);
            let action = u32::from_le_bytes([args[4], args[5], args[6], args[7]]);
            uitk::fast(
                handle,
                action,
                &a,
                &b,
                &Reply { result: std::ptr::null_mut(), sbuf: out_ptr.cast(), scap: out_cap },
            )
        }
        // 21: `Microphone.devices` -> newline-separated UTF-8 device names in `out_ptr`.
        21 => {
            let names = e.audio().borrow().mic_devices().join("\n");
            // SAFETY: `out_ptr` holds `out_cap` bytes (or null).
            unsafe { copy_str(&names, out_ptr.cast::<c_char>(), out_cap) }
        }
        // 22: `Microphone.Start(device, sampleRate)` (`s1` = device name or null/empty, `in_len` = sample_rate) -> actual rate or 0.
        22 => {
            // SAFETY: NUL-terminated UTF-8 or null.
            let dev = unsafe { cstr_cow(s1) };
            let dev_opt = (!dev.is_empty()).then_some(dev.as_ref());
            let sr = if in_len > 0 { in_len as u32 } else { 24_000 };
            match e.audio().borrow_mut().mic_start(dev_opt, sr) {
                Ok(actual) => actual as i32,
                Err(err) => {
                    zengine_core::log_warn!("Microphone.Start failed: {err}");
                    0
                }
            }
        }
        // 23: `Microphone.Stop()`
        23 => {
            e.audio().borrow_mut().mic_stop();
            1
        }
        // 24: `Microphone` status -> `[recording: u32, sample_rate: u32]` (8 bytes) in `out_ptr`.
        24 => {
            if out_ptr.is_null() || out_cap < 8 {
                return 0;
            }
            let audio = e.audio().borrow();
            let rec = u32::from(audio.mic_is_recording());
            let sr = audio.mic_sample_rate();
            let mut buf = [0u8; 8];
            buf[0..4].copy_from_slice(&rec.to_le_bytes());
            buf[4..8].copy_from_slice(&sr.to_le_bytes());
            // SAFETY: `out_ptr` holds at least 8 bytes.
            unsafe { std::ptr::copy_nonoverlapping(buf.as_ptr(), out_ptr, 8) };
            1
        }
        // 25: `Microphone.ReadSamples(out)` -> reads mono f32 samples directly into `out_ptr`; returns sample count.
        25 => {
            if out_ptr.is_null() || out_cap < 4 {
                return 0;
            }
            let count = ((out_cap as usize) / size_of::<f32>()).min(16384);
            if (out_ptr as usize).is_multiple_of(align_of::<f32>()) {
                // SAFETY: `out_ptr` is 4-byte aligned and holds `count` floats.
                let out = unsafe { std::slice::from_raw_parts_mut(out_ptr.cast::<f32>(), count) };
                e.audio().borrow_mut().mic_read(out) as i32
            } else {
                let mut stack = [0.0f32; 1024];
                let want = count.min(stack.len());
                let got = e.audio().borrow_mut().mic_read(&mut stack[..want]);
                if got > 0 {
                    // SAFETY: `out_ptr` holds at least `got * 4` bytes.
                    unsafe {
                        std::ptr::copy_nonoverlapping(stack.as_ptr().cast::<u8>(), out_ptr, got * size_of::<f32>())
                    };
                }
                got as i32
            }
        }
        // 26: `Microphone.InjectSamples(samples)` -> writes mono f32 samples from `in_ptr` (headless/test); returns count.
        26 => {
            if in_ptr.is_null() || in_len < 4 {
                return 0;
            }
            let count = (in_len as usize) / size_of::<f32>();
            if (in_ptr as usize).is_multiple_of(align_of::<f32>()) {
                // SAFETY: `in_ptr` is 4-byte aligned and holds `count` floats.
                let samples = unsafe { std::slice::from_raw_parts(in_ptr.cast::<f32>(), count) };
                e.audio().borrow_mut().mic_inject(samples) as i32
            } else {
                // SAFETY: `in_ptr` holds `count * 4` bytes.
                let bytes = unsafe { std::slice::from_raw_parts(in_ptr, count * size_of::<f32>()) };
                let samples: Vec<f32> = bytes.as_chunks::<4>().0.iter().map(|c| f32::from_le_bytes(*c)).collect();
                e.audio().borrow_mut().mic_inject(&samples) as i32
            }
        }
        // 27: `AudioSource.StartStream` (`in_ptr` = [comp: u32, sample_rate: u32, channels: u32]) -> 1/0.
        27 => {
            if in_ptr.is_null() || in_len < 12 {
                return 0;
            }
            // SAFETY: `in_ptr` holds 12 bytes.
            let b = unsafe { std::slice::from_raw_parts(in_ptr, 12) };
            let comp = u32::from_le_bytes([b[0], b[1], b[2], b[3]]);
            let sr = u32::from_le_bytes([b[4], b[5], b[6], b[7]]);
            let ch = u32::from_le_bytes([b[8], b[9], b[10], b[11]]) as u16;
            let scene = e.scene().borrow();
            i32::from(e.audio().borrow_mut().start_stream(&scene, comp, sr, ch))
        }
        // 28: `AudioSource.PushStreamSamples` (`out_cap` = comp id, `in_ptr` = f32 samples, `in_len` = byte length).
        28 => {
            if in_ptr.is_null() || in_len < 4 || out_cap == 0 {
                return 0;
            }
            let comp = out_cap as u32;
            let count = (in_len as usize) / size_of::<f32>();
            if (in_ptr as usize).is_multiple_of(align_of::<f32>()) {
                // SAFETY: `in_ptr` is 4-byte aligned and holds `count` floats.
                let samples = unsafe { std::slice::from_raw_parts(in_ptr.cast::<f32>(), count) };
                e.audio().borrow_mut().push_stream_samples(comp, samples) as i32
            } else {
                // SAFETY: `in_ptr` holds `count * 4` bytes.
                let bytes = unsafe { std::slice::from_raw_parts(in_ptr, count * size_of::<f32>()) };
                let samples: Vec<f32> = bytes.as_chunks::<4>().0.iter().map(|c| f32::from_le_bytes(*c)).collect();
                e.audio().borrow_mut().push_stream_samples(comp, &samples) as i32
            }
        }
        // 29: `AudioSource.StopStream` (`in_len` = comp id).
        29 => {
            e.audio().borrow_mut().stop_stream(in_len as u32);
            1
        }
        // 30: `AudioSource.StreamBufferedFrames` (`in_len` = comp id) -> buffered frames or -1 if inactive.
        30 => match e.audio().borrow_mut().stream_buffered_frames(in_len as u32) {
            Some(n) => n as i32,
            None => -1,
        },
        _ => fallback,
    })
}

/// Transfers ownership of `bytes` to the caller via `out_ptr`/`out_cap`; returns byte length or -1 on overflow.
unsafe fn hand_off_vec(bytes: Vec<u8>, out_ptr: *mut *mut u8, out_cap: *mut i32) -> i32 {
    if bytes.is_empty() {
        // SAFETY: `out_ptr` and `out_cap` are non-null writable pointers checked by `alloc_reply`.
        unsafe {
            *out_ptr = std::ptr::null_mut();
            *out_cap = 0;
        }
        return 0;
    }
    let (Ok(len), Ok(cap)) = (i32::try_from(bytes.len()), i32::try_from(bytes.capacity())) else {
        return -1;
    };
    let mut owned = std::mem::ManuallyDrop::new(bytes);
    let ptr = owned.as_mut_ptr();
    // SAFETY: `out_ptr` and `out_cap` are non-null writable pointers checked by `alloc_reply`.
    unsafe {
        *out_ptr = ptr;
        *out_cap = cap;
    }
    len
}

unsafe extern "C" fn alloc_reply(
    op: i32,
    a1: *const c_char,
    a2: *const c_char,
    a3: *const c_char,
    out_ptr: *mut *mut u8,
    out_cap: *mut i32,
) -> i32 {
    if !out_ptr.is_null() {
        // SAFETY: caller provides a writable pointer slot.
        unsafe { *out_ptr = std::ptr::null_mut() };
    }
    if !out_cap.is_null() {
        // SAFETY: caller provides a writable capacity slot.
        unsafe { *out_cap = 0 };
    }
    if out_ptr.is_null() || out_cap.is_null() {
        return -1;
    }
    bridge("alloc_reply", -1, |_e| match op {
        // 0: single-execution editor service ("editor.*") returning full UTF-8 bytes without retry.
        0 => {
            // SAFETY: NUL-terminated UTF-8 strings (or null).
            let (svc, k, v) = unsafe { (cstr_cow(a1), cstr_cow(a2), cstr_cow(a3)) };
            if !svc.starts_with("editor.") {
                return -1;
            }
            let Some(hook) = editor_hooks().service else { return -1 };
            let mut num = 0.0f32;
            let mut out = String::new();
            if !hook(&svc, &k, &v, 0.0, &mut num, &mut out) {
                return -1;
            }
            // SAFETY: `out_ptr` and `out_cap` are non-null writable pointers.
            unsafe { hand_off_vec(out.into_bytes(), out_ptr, out_cap) }
        }
        // 1: raw VFS binary read (`a1` = path).
        1 => {
            // SAFETY: NUL-terminated path (or null).
            let path = unsafe { cstr_cow(a1) };
            if path.is_empty() {
                return -1;
            }
            let Ok(bytes) = files::read_binary_file(path.as_ref()) else { return -1 };
            // SAFETY: `out_ptr` and `out_cap` are non-null writable pointers.
            unsafe { hand_off_vec(bytes, out_ptr, out_cap) }
        }
        _ => -1,
    })
}

unsafe extern "C" fn free_buf(ptr: *mut u8, len: i32, cap: i32) {
    if ptr.is_null() || len < 0 || cap < len {
        return;
    }
    // SAFETY: `ptr`, `len`, and `cap` come from `hand_off_vec` in `alloc_reply`.
    unsafe { drop(Vec::from_raw_parts(ptr, len as usize, cap as usize)) };
}

pub(super) fn fill(a: &mut NativeApi) {
    a.service_key = Some(service_key);
    a.service_k = Some(service_k);
    a.scene_op = Some(scene_op);
    a.binary_op = Some(binary_op);
    a.alloc_reply = Some(alloc_reply);
    a.free_buf = Some(free_buf);
}
