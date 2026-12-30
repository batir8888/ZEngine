//! Shared managed runtime test helpers for `runtime` and `runtime_lifecycle` CoreCLR integration tests.
#![allow(dead_code)]

use std::cell::RefCell;
use std::ffi::{CStr, c_char};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use zengine_core::{Json, ObjectId};
use zengine_scene::Scene;
use zengine_scene::components::ScriptComponent;
use zengine_script::{NativeApi, ScriptSystem};

pub fn managed_dir() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("ZENGINE_MANAGED_DIR").map(PathBuf::from) {
        return dir.join("ZEngine.dll").exists().then_some(dir);
    }
    let csproj = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../managed/ZEngine/ZEngine.csproj");
    if !csproj.exists() {
        eprintln!("skipped: {} not found", csproj.display());
        return None;
    }
    let out = Path::new(env!("CARGO_TARGET_TMPDIR")).join("zengine-managed");
    let status = Command::new("dotnet")
        .arg("build")
        .arg(&csproj)
        .args(["-c", "Release", "-o"])
        .arg(&out)
        .args(["--nologo", "-v:minimal"])
        .env("DOTNET_CLI_TELEMETRY_OPTOUT", "1")
        .env("DOTNET_NOLOGO", "1")
        .status();
    match status {
        Ok(s) if s.success() => Some(out),
        Ok(s) => {
            eprintln!("skipped: dotnet build of ZEngine failed ({s})");
            None
        }
        Err(e) => {
            eprintln!("skipped: dotnet is not available ({e})");
            None
        }
    }
}

static LOG: Mutex<Vec<String>> = Mutex::new(Vec::new());
pub static PLAYING: AtomicBool = AtomicBool::new(false);

unsafe extern "C" fn log(_level: i32, message: *const c_char) {
    // SAFETY: managed code passes a NUL-terminated UTF-8 string.
    let text = unsafe { CStr::from_ptr(message) }.to_string_lossy().into_owned();
    LOG.lock().unwrap().push(text);
}

unsafe extern "C" fn zero() -> usize {
    0
}
unsafe extern "C" fn zero_f32() -> f32 {
    0.0
}
unsafe extern "C" fn axis(_axis: i32) -> f32 {
    0.0
}
unsafe extern "C" fn time_extra(_op: i32, _value: f32) -> f32 {
    0.0
}
unsafe extern "C" fn app_flags() -> i32 {
    PLAYING.load(Ordering::SeqCst) as i32
}
unsafe extern "C" fn go_exists(id: u32) -> i32 {
    (id != 0) as i32
}
unsafe extern "C" fn alloc_reply_none(
    _op: i32,
    _a1: *const c_char,
    _a2: *const c_char,
    _a3: *const c_char,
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
    -1
}
unsafe extern "C" fn free_buf_noop(_ptr: *mut u8, _len: i32, _cap: i32) {}

pub fn stub_api() -> NativeApi {
    let mut api = NativeApi::new();
    let words = size_of::<NativeApi>() / size_of::<usize>();
    let p = (&raw mut api).cast::<usize>();
    for i in 1..words {
        // SAFETY: every member after `size` is an `Option<fn>` slot; a non-null function address is a valid value.
        unsafe { *p.add(i) = zero as *const () as usize };
    }
    api.log = Some(log);
    api.go_exists = Some(go_exists);
    api.go_get_active_in_hierarchy = Some(go_exists); // every object exists and is active (messages reach it)
    api.time_time = Some(zero_f32);
    api.time_delta_time = Some(zero_f32);
    api.time_fixed_delta_time = Some(zero_f32);
    api.time_get_scale = Some(zero_f32);
    api.time_extra = Some(time_extra);
    api.app_flags = Some(app_flags);
    api.input_mouse_wheel = Some(zero_f32);
    api.gamepad_axis = Some(axis);
    api.alloc_reply = Some(alloc_reply_none);
    api.free_buf = Some(free_buf_noop);
    api
}

pub fn logged(prefix: &str) -> Vec<String> {
    LOG.lock().unwrap().iter().filter(|m| m.starts_with(prefix)).cloned().collect()
}

pub fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

pub fn add_script(scene: &RefCell<Scene>, object: &str, ty: &str) -> ObjectId {
    let mut s = scene.borrow_mut();
    let go = s.create(object, None);
    let sc = ScriptComponent { script_type: ty.into(), ..Default::default() };
    s.add(go, sc).unwrap()
}

pub fn handle(scene: &RefCell<Scene>, comp: ObjectId) -> isize {
    scene.borrow().get_as::<ScriptComponent>(comp).map_or(0, |s| s.managed_handle)
}

pub fn live(scripts: &ScriptSystem, scene: &RefCell<Scene>, comp: ObjectId) -> Json {
    scripts.live_fields(handle(scene, comp))
}

pub fn int(j: &Json, key: &str) -> i64 {
    j.get(key).and_then(|v| v.as_i64()).unwrap_or(-1)
}
