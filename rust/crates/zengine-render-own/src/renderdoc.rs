//! Optional in-app RenderDoc capture API integration (zero link dependencies).
//!
//! Probes for an already-loaded `renderdoc.dll` (Windows) or `librenderdoc.so` (Linux/Android) when RenderDoc is
//! attached to the process. Calling [`trigger_capture`] when RenderDoc is not attached cleanly returns `Err(...)`.

use std::ffi::c_void;
use std::sync::OnceLock;

/// Subset of `RENDERDOC_API_1_1_2` matching the official C ABI layout.
#[repr(C)]
struct RenderDocApi {
    get_api_version: Option<unsafe extern "C" fn(major: *mut i32, minor: *mut i32, patch: *mut i32)>,
    set_capture_option_u32: Option<unsafe extern "C" fn(opt: i32, val: u32) -> i32>,
    set_capture_option_f32: Option<unsafe extern "C" fn(opt: i32, val: f32) -> i32>,
    get_capture_option_u32: Option<unsafe extern "C" fn(opt: i32) -> u32>,
    get_capture_option_f32: Option<unsafe extern "C" fn(opt: i32) -> f32>,
    set_focus_toggle_keys: Option<unsafe extern "C" fn(keys: *mut i32, num: i32)>,
    set_capture_keys: Option<unsafe extern "C" fn(keys: *mut i32, num: i32)>,
    get_overlay_bits: Option<unsafe extern "C" fn() -> u32>,
    mask_overlay_bits: Option<unsafe extern "C" fn(and_mask: u32, or_mask: u32)>,
    remove_hooks: Option<unsafe extern "C" fn()>,
    unload_crash_handler: Option<unsafe extern "C" fn()>,
    set_capture_file_path_template: Option<unsafe extern "C" fn(path: *const i8)>,
    get_capture_file_path_template: Option<unsafe extern "C" fn() -> *const i8>,
    get_num_captures: Option<unsafe extern "C" fn() -> u32>,
    get_capture: Option<unsafe extern "C" fn(idx: u32, filename: *mut i8, path_len: *mut u32, ts: *mut u64) -> u32>,
    trigger_capture: Option<unsafe extern "C" fn()>,
    is_target_control_connected: Option<unsafe extern "C" fn() -> u32>,
    launch_replay_ui: Option<unsafe extern "C" fn(connect: u32, cmdline: *const i8) -> u32>,
    set_active_window: Option<unsafe extern "C" fn(device: *mut c_void, wnd: *mut c_void)>,
    start_frame_capture: Option<unsafe extern "C" fn(device: *mut c_void, wnd: *mut c_void)>,
    is_frame_capturing: Option<unsafe extern "C" fn() -> u32>,
    end_frame_capture: Option<unsafe extern "C" fn(device: *mut c_void, wnd: *mut c_void) -> u32>,
}

#[cfg(any(windows, target_os = "linux", target_os = "android"))]
const E_RENDERDOC_API_VERSION_1_1_2: i32 = 10102;

struct ApiHandle(*const RenderDocApi);
// SAFETY: RenderDoc's API pointer is process-global and thread-safe for capture triggers.
unsafe impl Send for ApiHandle {}
unsafe impl Sync for ApiHandle {}

static API: OnceLock<Option<ApiHandle>> = OnceLock::new();

#[cfg(windows)]
fn load_api() -> Option<ApiHandle> {
    use windows::Win32::System::LibraryLoader::{GetModuleHandleA, GetProcAddress};
    use windows::core::s;
    type GetApiFn = unsafe extern "C" fn(version: i32, out_api: *mut *mut c_void) -> i32;
    // SAFETY: only probes an already-loaded RenderDoc module; never forces loading an arbitrary DLL.
    unsafe {
        let module = GetModuleHandleA(s!("renderdoc.dll")).ok()?;
        let proc = GetProcAddress(module, s!("RENDERDOC_GetAPI"))?;
        let get_api: GetApiFn = std::mem::transmute(proc);
        let mut ptr: *mut c_void = std::ptr::null_mut();
        if get_api(E_RENDERDOC_API_VERSION_1_1_2, &mut ptr) != 1 || ptr.is_null() {
            return None;
        }
        Some(ApiHandle(ptr.cast::<RenderDocApi>()))
    }
}

#[cfg(all(unix, not(target_os = "emscripten")))]
fn load_api() -> Option<ApiHandle> {
    use std::ffi::c_char;
    const RTLD_NOW: i32 = 2;
    const RTLD_NOLOAD: i32 = 4;
    unsafe extern "C" {
        fn dlopen(filename: *const c_char, flags: i32) -> *mut c_void;
        fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
    }
    type GetApiFn = unsafe extern "C" fn(version: i32, out_api: *mut *mut c_void) -> i32;
    // SAFETY: RTLD_NOLOAD probes whether RenderDoc is already injected into the process.
    unsafe {
        let handle = dlopen(c"librenderdoc.so".as_ptr(), RTLD_NOW | RTLD_NOLOAD);
        if handle.is_null() {
            return None;
        }
        let sym = dlsym(handle, c"RENDERDOC_GetAPI".as_ptr());
        if sym.is_null() {
            return None;
        }
        let get_api: GetApiFn = std::mem::transmute(sym);
        let mut ptr: *mut c_void = std::ptr::null_mut();
        if get_api(E_RENDERDOC_API_VERSION_1_1_2, &mut ptr) != 1 || ptr.is_null() {
            return None;
        }
        Some(ApiHandle(ptr.cast::<RenderDocApi>()))
    }
}

#[cfg(target_os = "emscripten")]
fn load_api() -> Option<ApiHandle> {
    None
}

fn api() -> Option<&'static RenderDocApi> {
    API.get_or_init(load_api).as_ref().map(|h| unsafe { &*h.0 })
}

/// True if RenderDoc is currently injected/attached to this process.
pub fn available() -> bool {
    api().is_some()
}

/// Triggers capture of the next frame in RenderDoc.
pub fn trigger_capture() -> Result<u32, String> {
    let Some(a) = api() else {
        return Err("RenderDoc is not attached to this process (launch editor/player under RenderDoc first)".into());
    };
    let Some(f) = a.trigger_capture else {
        return Err("RenderDoc API does not expose TriggerCapture".into());
    };
    // SAFETY: function pointer comes directly from `RENDERDOC_GetAPI`.
    unsafe { f() };
    let count = a.get_num_captures.map_or(0, |g| unsafe { g() });
    Ok(count)
}

/// Launches the RenderDoc Replay UI attached to this process.
pub fn launch_replay_ui() -> Result<u32, String> {
    let Some(a) = api() else {
        return Err("RenderDoc is not attached to this process".into());
    };
    let Some(f) = a.launch_replay_ui else {
        return Err("RenderDoc API does not expose LaunchReplayUI".into());
    };
    // SAFETY: function pointer comes directly from `RENDERDOC_GetAPI`.
    Ok(unsafe { f(1, std::ptr::null()) })
}

/// Returns the number of captures recorded in this session (0 when RenderDoc is absent).
pub fn num_captures() -> u32 {
    api().and_then(|a| a.get_num_captures).map_or(0, |g| unsafe { g() })
}
