//! EGL 1.5 entry points that wgpu's GL backend references but Emscripten (6.0.2, the version .NET's browser runtime
//! uses) does not provide. On Emscripten wgpu takes the EGL 1.4 paths (`eglGetDisplay`, `eglCreateWindowSurface`),
//! so these only satisfy the linker and report failure if ever called.

use std::ffi::c_void;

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
