//! EGL 1.5 entry points that wgpu's GL backend references but Emscripten 3.1.56 (the version .NET's browser runtime
//! uses) does not provide. On Emscripten wgpu takes the EGL 1.4 paths (`eglGetDisplay`, `eglCreateWindowSurface`),
//! so these only satisfy the linker and report failure if ever called.
//!
//! `eglGetProcAddress` is wrapped (the player links with `-Wl,--wrap=eglGetProcAddress`): wgpu loads GL through
//! it, and Emscripten's hands out the sync functions with the 64-bit timeout split in two
//! (`emscripten_glClientWaitSync(sync, flags, lo, hi)`), which wgpu's glow calls with one u64 (a "function signature
//! mismatch" trap on the first fence wait).

use std::ffi::{CStr, c_char, c_void};

unsafe extern "C" {
    fn __real_eglGetProcAddress(name: *const c_char) -> *mut c_void;
    fn emscripten_glClientWaitSync(sync: *mut c_void, flags: u32, timeout_lo: u32, timeout_hi: u32) -> u32;
    fn emscripten_glWaitSync(sync: *mut c_void, flags: u32, timeout_lo: u32, timeout_hi: u32);
}

/// `eglGetProcAddress`: Emscripten's, but the sync functions with the GLES signature.
///
/// # Safety
/// `name` is a NUL-terminated string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn __wrap_eglGetProcAddress(name: *const c_char) -> *mut c_void {
    // SAFETY: EGL callers pass a NUL-terminated name.
    match unsafe { CStr::from_ptr(name) }.to_bytes() {
        b"glClientWaitSync" => client_wait_sync as *mut c_void,
        b"glWaitSync" => wait_sync as *mut c_void,
        // SAFETY: the same contract.
        _ => unsafe { __real_eglGetProcAddress(name) },
    }
}

extern "C" fn client_wait_sync(sync: *mut c_void, flags: u32, timeout: u64) -> u32 {
    // SAFETY: Emscripten's own entry point, with its signature.
    unsafe { emscripten_glClientWaitSync(sync, flags, timeout as u32, (timeout >> 32) as u32) }
}

extern "C" fn wait_sync(sync: *mut c_void, flags: u32, timeout: u64) {
    // SAFETY: as above.
    unsafe { emscripten_glWaitSync(sync, flags, timeout as u32, (timeout >> 32) as u32) }
}

/// `eglGetPlatformDisplay`: EGL_NO_DISPLAY.
#[unsafe(no_mangle)]
pub extern "C" fn eglGetPlatformDisplay(_platform: u32, _native: *mut c_void, _attribs: *const isize) -> *mut c_void {
    std::ptr::null_mut()
}

/// `eglCreatePlatformWindowSurface`: EGL_NO_SURFACE.
#[unsafe(no_mangle)]
pub extern "C" fn eglCreatePlatformWindowSurface(
    _display: *mut c_void,
    _config: *mut c_void,
    _window: *mut c_void,
    _attribs: *const isize,
) -> *mut c_void {
    std::ptr::null_mut()
}
