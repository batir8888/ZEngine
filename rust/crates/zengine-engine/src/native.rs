//! A stub native function table for tests that run managed code without the C# bridge ([`crate::bridge`]).
//!
//! Managed code may call any entry of the table, so every slot is filled: logging, time and quit reach the
//! current engine ([`crate::Engine::current`]); everything else is a stub that does nothing and returns zero
//! (no object, false, 0.0). Pass it through [`crate::EngineConfig::native_api`].

use std::ffi::{CStr, c_char};

use zengine_core::LogLevel;
use zengine_script::NativeApi;

use crate::{Engine, PlayState};

/// Ignores its arguments and returns 0. With the C convention on x64 the caller owns the argument registers and
/// the stack, so it stands in for every function that returns an integer, a pointer-sized value or nothing.
unsafe extern "C" fn zero() -> usize {
    0
}
unsafe extern "C" fn zero_f32() -> f32 {
    0.0
}
unsafe extern "C" fn axis_zero(_axis: i32) -> f32 {
    0.0
}

unsafe extern "C" fn log(level: i32, message: *const c_char) {
    if message.is_null() {
        return;
    }
    // SAFETY: managed code passes a NUL-terminated UTF-8 string.
    let text = unsafe { CStr::from_ptr(message) }.to_string_lossy().into_owned();
    let level = match level {
        2 => LogLevel::Error,
        1 => LogLevel::Warning,
        _ => LogLevel::Info,
    };
    zengine_core::log::write(level, text);
}

unsafe extern "C" fn quit() {
    if let Some(e) = Engine::current() {
        e.quit_requested.set(true);
    }
}

unsafe extern "C" fn time_time() -> f32 {
    Engine::current().map_or(0.0, |e| e.time.get() as f32)
}
unsafe extern "C" fn time_delta_time() -> f32 {
    Engine::current().map_or(0.0, |e| e.delta_time.get())
}
unsafe extern "C" fn time_fixed_delta_time() -> f32 {
    Engine::current().map_or(0.0, |e| e.fixed_delta_time.get())
}
unsafe extern "C" fn time_frame_count() -> i32 {
    Engine::current().map_or(0, |e| e.frame_count.get())
}
unsafe extern "C" fn time_get_scale() -> f32 {
    Engine::current().map_or(1.0, |e| e.time_scale.get())
}
unsafe extern "C" fn time_set_scale(scale: f32) {
    if let Some(e) = Engine::current() {
        e.time_scale.set(scale.max(0.0));
    }
}
unsafe extern "C" fn time_extra(op: i32, value: f32) -> f32 {
    Engine::current().map_or(0.0, |e| match op {
        0 => e.last_real_delta.get(),
        1 => e.unscaled_time.get() as f32,
        2 => e.fixed_time.get() as f32,
        3 => e.capture_delta_time.get(),
        4 => {
            e.capture_delta_time.set(if value.is_finite() { value.max(0.0) } else { 0.0 });
            0.0
        }
        _ => 0.0,
    })
}
unsafe extern "C" fn app_flags() -> i32 {
    Engine::current().map_or(0, |e| {
        let mut f = 0;
        if e.state() != PlayState::Edit {
            f |= 1;
        }
        if e.is_editor() {
            f |= 2;
        }
        if e.batch_mode.get() {
            f |= 4;
        }
        f
    })
}
unsafe extern "C" fn screen_size(wh: *mut i32) {
    if wh.is_null() {
        return;
    }
    let (w, h) = Engine::current().map_or((0, 0), |e| (e.screen_width.get(), e.screen_height.get()));
    // SAFETY: managed code passes room for two ints.
    unsafe {
        *wh = w;
        *wh.add(1) = h;
    }
}
unsafe extern "C" fn scene_load(path: *const c_char) {
    if path.is_null() {
        return;
    }
    // SAFETY: NUL-terminated UTF-8 path.
    let p = unsafe { CStr::from_ptr(path) }.to_string_lossy().into_owned();
    if let Some(e) = Engine::current() {
        e.request_scene_load(&p);
    }
}
unsafe extern "C" fn go_exists(id: u32) -> i32 {
    Engine::current().is_some_and(|e| e.scene().try_borrow().is_ok_and(|s| s.is_alive(id))) as i32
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

/// A complete table: logging, time, quit, screen size, scene loading and object existence go to the current
/// engine, every other entry is a zero stub.
pub fn minimal_native_api() -> NativeApi {
    let mut api = NativeApi::new();
    let words = size_of::<NativeApi>() / size_of::<usize>();
    let p = (&raw mut api).cast::<usize>();
    for i in 1..words {
        // SAFETY: every member after `size` is an `Option<fn>` slot; a non-null function address is a valid value.
        unsafe { *p.add(i) = zero as *const () as usize };
    }
    api.log = Some(log);
    api.quit = Some(quit);
    api.time_time = Some(time_time);
    api.time_delta_time = Some(time_delta_time);
    api.time_fixed_delta_time = Some(time_fixed_delta_time);
    api.time_frame_count = Some(time_frame_count);
    api.time_get_scale = Some(time_get_scale);
    api.time_set_scale = Some(time_set_scale);
    api.time_extra = Some(time_extra);
    api.app_flags = Some(app_flags);
    api.input_mouse_wheel = Some(zero_f32);
    api.gamepad_axis = Some(axis_zero);
    api.screen_size = Some(screen_size);
    api.scene_load = Some(scene_load);
    api.go_exists = Some(go_exists);
    api.alloc_reply = Some(alloc_reply_none);
    api.free_buf = Some(free_buf_noop);
    api
}
