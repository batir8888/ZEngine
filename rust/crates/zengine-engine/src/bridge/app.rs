//! Application, time, input, debug drawing, gamepad, editor GUI, HTTP, image decoding and compute shaders.

use std::ffi::{c_char, c_void};

use serde_json::json;
use zengine_core::{Json, LogLevel};
use zengine_math::Vec2;
use zengine_platform::http::{self, HttpRequestSpec, PollState};
use zengine_platform::input;
use zengine_script::NativeApi;

use super::{bridge, copy_str, editor_hooks, guard, read_color, read3, read3_at, text, with_renderer, write};
use crate::{DebugLine, PlayState};

// ---- application ---------------------------------------------------------------------------------------------------

unsafe extern "C" fn log(level: i32, message: *const c_char) {
    guard("log", (), || {
        let l = match level {
            3 => LogLevel::Exception,
            2 => LogLevel::Error,
            1 => LogLevel::Warning,
            _ => LogLevel::Info,
        };
        // SAFETY: NUL-terminated UTF-8 from managed code.
        zengine_core::log::write(l, unsafe { text(message) });
    })
}

unsafe extern "C" fn quit() {
    bridge("quit", (), |e| e.quit_requested.set(true))
}

// ---- time ----------------------------------------------------------------------------------------------------------

unsafe extern "C" fn time_time() -> f32 {
    bridge("time_time", 0.0, |e| e.time.get() as f32)
}
unsafe extern "C" fn time_delta_time() -> f32 {
    bridge("time_delta_time", 0.0, |e| e.delta_time.get())
}
unsafe extern "C" fn time_fixed_delta_time() -> f32 {
    bridge("time_fixed_delta_time", 0.0, |e| e.fixed_delta_time.get())
}
unsafe extern "C" fn time_frame_count() -> i32 {
    bridge("time_frame_count", 0, |e| e.frame_count.get())
}
unsafe extern "C" fn time_get_scale() -> f32 {
    bridge("time_get_scale", 1.0, |e| e.time_scale.get())
}
unsafe extern "C" fn time_set_scale(scale: f32) {
    bridge("time_set_scale", (), |e| e.time_scale.set(scale.max(0.0)))
}
unsafe extern "C" fn time_extra(op: i32, value: f32) -> f32 {
    bridge("time_extra", 0.0, |e| match op {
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
    bridge("app_flags", 0, |e| {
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

unsafe extern "C" fn runtime_state_op(op: i32, value: i32) -> i32 {
    bridge("runtime_state_op", 0, |e| match op {
        0 => e.target_frame_rate.get() as i32,
        1 => {
            e.target_frame_rate.set(value as f32);
            1
        }
        2 => e.v_sync_count.get(),
        3 => {
            e.v_sync_count.set(value);
            1
        }
        4 => e.active_pipeline().antialiasing,
        5 => {
            e.mutate_active_pipeline(|p| p.antialiasing = value.clamp(0, 6));
            1
        }
        6 => {
            let m = e.fullscreen_mode.get();
            i32::from(m == 0 || m == 1)
        }
        7 => {
            let on = value != 0;
            e.fullscreen_mode_request.set(if on { 1 } else { 3 });
            1
        }
        8 => e.fullscreen_mode.get(),
        9 => {
            let mode = value.clamp(0, 3);
            e.fullscreen_mode_request.set(mode);
            1
        }
        10 => e.cursor_visible.get(),
        11 => {
            e.cursor_visible.set(i32::from(value != 0));
            1
        }
        12 => e.cursor_lock.get(),
        13 => {
            e.cursor_lock.set(value);
            1
        }
        _ => 0,
    })
}

// ---- input ---------------------------------------------------------------------------------------------------------

fn gated(name: &str, f: impl FnOnce(&input::InputState) -> bool) -> i32 {
    bridge(name, 0, |e| (e.input_enabled.get() && f(&input::input())) as i32)
}

unsafe extern "C" fn input_key_down(k: i32) -> i32 {
    gated("input_key_down", |i| i.key_down(k))
}
unsafe extern "C" fn input_key_pressed(k: i32) -> i32 {
    gated("input_key_pressed", |i| i.key_pressed(k))
}
unsafe extern "C" fn input_key_released(k: i32) -> i32 {
    gated("input_key_released", |i| i.key_released(k))
}
unsafe extern "C" fn input_mouse_down(b: i32) -> i32 {
    gated("input_mouse_down", |i| i.mouse_down(b))
}
unsafe extern "C" fn input_mouse_pressed(b: i32) -> i32 {
    gated("input_mouse_pressed", |i| i.mouse_pressed(b))
}
unsafe extern "C" fn input_mouse_released(b: i32) -> i32 {
    gated("input_mouse_released", |i| i.mouse_released(b))
}

/// Game-screen pixels with a bottom-left origin (Input.mousePosition).
unsafe extern "C" fn input_mouse_position(xy: *mut f32) {
    bridge("input_mouse_position", (), |e| {
        let p = input::input().mouse_position();
        let is = e.input_scale.get().max(1e-3);
        let o = e.input_origin.get();
        let x = (p.x - o.x) / is;
        let y = e.screen_height.get() as f32 - (p.y - o.y) / is;
        // SAFETY: room for two floats.
        unsafe { write(xy, &[x, y]) };
    })
}

unsafe extern "C" fn input_mouse_delta(xy: *mut f32) {
    bridge("input_mouse_delta", (), |e| {
        let d = if e.input_enabled.get() { input::input().mouse_delta() } else { Vec2::default() };
        // SAFETY: room for two floats.
        unsafe { write(xy, &[d.x, -d.y]) };
    })
}

unsafe extern "C" fn input_mouse_wheel() -> f32 {
    bridge("input_mouse_wheel", 0.0, |e| if e.input_enabled.get() { input::input().wheel() } else { 0.0 })
}

unsafe extern "C" fn screen_size(wh: *mut i32) {
    bridge("screen_size", (), |e| {
        if !wh.is_null() {
            // SAFETY: room for two ints.
            unsafe {
                *wh = e.screen_width.get();
                *wh.add(1) = e.screen_height.get();
            }
        }
    })
}

unsafe extern "C" fn gamepad_axis(a: i32) -> f32 {
    bridge("gamepad_axis", 0.0, |e| if e.input_enabled.get() { input::input().gamepad_axis(a) } else { 0.0 })
}
unsafe extern "C" fn gamepad_button(b: i32) -> i32 {
    gated("gamepad_button", |i| i.gamepad_button_down(b))
}
unsafe extern "C" fn gamepad_connected() -> i32 {
    guard("gamepad_connected", 0, || input::input().gamepad_connected() as i32)
}

// ---- debug drawing -------------------------------------------------------------------------------------------------

unsafe extern "C" fn debug_draw_line(a: *const f32, b: *const f32, rgba: *const f32, duration: f32) {
    bridge("debug_draw_line", (), |e| {
        // SAFETY: 3, 3 and 4 floats.
        let (a, b, c) = unsafe { (read3(a), read3(b), read_color(rgba)) };
        e.add_debug_line(a, b, c, duration);
    })
}

/// `count` lines of 10 floats: a.xyz, b.xyz, rgba.
unsafe extern "C" fn gizmo_lines(data: *const f32, count: i32) {
    bridge("gizmo_lines", (), |e| {
        if data.is_null() || count <= 0 {
            return;
        }
        let mut lines = e.gizmo_lines();
        lines.reserve(count as usize);
        for i in 0..count as usize {
            // SAFETY: `count` x 10 floats.
            let (a, b, c) = unsafe {
                let d = data.add(i * 10);
                (read3(d), read3_at(d, 3), read_color(d.add(6)))
            };
            lines.push(DebugLine { a, b, color: c, remaining: 0.0 });
        }
    })
}

#[allow(clippy::too_many_arguments)]
unsafe extern "C" fn editor_gui(
    op: i32,
    label: *const c_char,
    text: *const c_char,
    input: *const f32,
    count: i32,
    out: *mut f32,
    sbuf: *mut c_char,
    scap: i32,
) -> i32 {
    guard("editor_gui", -1, || match editor_hooks().gui {
        // SAFETY: the arguments come straight from managed code, as the editor expects them.
        Some(f) => unsafe { f(op, label, text, input, count, out, sbuf, scap) },
        None => -1,
    })
}

// ---- HTTP and images -----------------------------------------------------------------------------------------------

unsafe extern "C" fn http_begin(spec: *const c_char, body: *const u8, body_len: i32) -> i32 {
    guard("http_begin", 0, || {
        // SAFETY: NUL-terminated JSON.
        let j: Json = serde_json::from_str(&unsafe { text(spec) }).unwrap_or(Json::Null);
        let Some(o) = j.as_object() else { return 0 };
        let mut s = HttpRequestSpec {
            method: o.get("method").and_then(Json::as_str).unwrap_or("GET").to_owned(),
            url: o.get("url").and_then(Json::as_str).unwrap_or("").to_owned(),
            timeout_seconds: o.get("timeout").and_then(Json::as_i64).unwrap_or(0).max(0) as u32,
            follow_redirects: o.get("redirects").and_then(Json::as_bool).unwrap_or(true),
            ..Default::default()
        };
        if let Some(h) = o.get("headers").and_then(Json::as_array) {
            for pair in h {
                if let Some([k, v]) = pair.as_array().map(Vec::as_slice) {
                    s.headers.push((k.as_str().unwrap_or("").to_owned(), v.as_str().unwrap_or("").to_owned()));
                }
            }
        }
        if !body.is_null() && body_len > 0 {
            // SAFETY: `body_len` bytes.
            s.body = unsafe { std::slice::from_raw_parts(body, body_len as usize) }.to_vec();
        }
        http::begin(s)
    })
}

/// 0 running, 1 done, -1 unknown; progress = [download, upload, downloaded bytes].
unsafe extern "C" fn http_poll(id: i32, progress: *mut f32) -> i32 {
    guard("http_poll", -1, || {
        let (state, p) = http::poll(id);
        let p = p.map_or([0.0; 3], |p| [p.download, p.upload, p.downloaded_bytes as f32]);
        // SAFETY: room for three floats.
        unsafe { write(progress, &p) };
        match state {
            PollState::Running => 0,
            PollState::Finished => 1,
            PollState::UnknownId => -1,
        }
    })
}

unsafe extern "C" fn http_result(id: i32, info: *mut c_char, info_cap: i32, data: *mut u8, data_cap: i32) -> i32 {
    guard("http_result", -1, || {
        let Some(res) = http::result(id) else { return -1 };
        if !info.is_null() && info_cap > 0 {
            let headers: Vec<Json> = res.headers.iter().map(|(k, v)| json!([k, v])).collect();
            let j = json!({"status": res.status, "kind": res.kind as i32, "error": res.error, "headers": headers});
            // SAFETY: `info_cap` bytes.
            unsafe { copy_str(&j.to_string(), info, info_cap) };
        }
        let n = res.body.len() as i32;
        if !data.is_null() && data_cap >= n && n > 0 {
            // SAFETY: `data_cap` >= n bytes.
            unsafe { std::ptr::copy_nonoverlapping(res.body.as_ptr(), data, n as usize) };
        }
        n
    })
}

unsafe extern "C" fn http_release(id: i32) {
    guard("http_release", (), || http::release(id))
}

/// RGBA8, top row first. Returns w*h*4 (`out` filled when it fits) or -1.
unsafe extern "C" fn decode_image(data: *const u8, len: i32, wh: *mut i32, out: *mut u8, cap: i32) -> i32 {
    guard("decode_image", -1, || {
        if data.is_null() || len <= 0 {
            return -1;
        }
        // SAFETY: `len` bytes.
        let bytes = unsafe { std::slice::from_raw_parts(data, len as usize) };
        let Some((w, h, px)) = http::decode_image(bytes) else { return -1 };
        if !wh.is_null() {
            // SAFETY: room for two ints.
            unsafe {
                *wh = w as i32;
                *wh.add(1) = h as i32;
            }
        }
        if !out.is_null() && cap >= px.len() as i32 {
            // SAFETY: `cap` >= len bytes.
            unsafe { std::ptr::copy_nonoverlapping(px.as_ptr(), out, px.len()) };
        }
        px.len() as i32
    })
}

// ---- compute shaders -----------------------------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
unsafe extern "C" fn compute_call(
    op: i32,
    s1: *const c_char,
    s2: *const c_char,
    ints: *const i32,
    n_ints: i32,
    floats: *const f32,
    n_floats: i32,
    data: *mut c_void,
    bytes: i32,
    out: *mut i32,
) -> i32 {
    bridge("compute_call", -1, |e| {
        if op == 9 {
            return with_renderer(|r| r.compute_shaders()).unwrap_or(false) as i32;
        }
        let int = |i: usize| -> i32 {
            // SAFETY: `n_ints` ints.
            if ints.is_null() || i as i32 >= n_ints { 0 } else { unsafe { *ints.add(i) } }
        };
        let raw = |p: *const u8, n: usize| -> &[u8] {
            // SAFETY: `n` bytes (counts from managed code).
            if p.is_null() || n == 0 { &[] } else { unsafe { std::slice::from_raw_parts(p, n) } }
        };
        let data_len = bytes.max(0) as usize;
        // Fast path for buffer, readback and RTAS ops that do not touch shader assets or `s1`/`s2`.
        match op {
            5 => return with_renderer(|r| r.compute_create_buffer(int(0), int(1))).unwrap_or(-1),
            6 => {
                return with_renderer(|r| {
                    r.compute_set_data(int(0), raw(data.cast(), data_len), int(1).max(0) as usize) as i32
                })
                .unwrap_or(-1);
            }
            7 => {
                let buf: &mut [u8] = if data.is_null() || data_len == 0 {
                    &mut []
                } else {
                    // SAFETY: `bytes` writable bytes.
                    unsafe { std::slice::from_raw_parts_mut(data.cast::<u8>(), data_len) }
                };
                return with_renderer(|r| r.compute_get_data(int(0), buf, int(1).max(0) as usize) as i32).unwrap_or(-1);
            }
            8 => {
                return with_renderer(|r| {
                    r.compute_release_buffer(int(0));
                    1
                })
                .unwrap_or(-1);
            }
            11 => return with_renderer(|r| r.rtas_create(int(0) != 0, int(1) as u32)).unwrap_or(-1),
            12 => {
                return with_renderer(|r| {
                    r.rtas_release(int(0));
                    1
                })
                .unwrap_or(-1);
            }
            14 => {
                return with_renderer(|r| {
                    r.rtas_remove(int(0), int(1), int(2) as u32);
                    1
                })
                .unwrap_or(-1);
            }
            16 => {
                return with_renderer(|r| {
                    r.rtas_clear(int(0));
                    1
                })
                .unwrap_or(-1);
            }
            18 => return with_renderer(|r| r.rtas_instance_count(int(0)) as i32).unwrap_or(-1),
            19 => return with_renderer(|r| r.ray_tracing() as i32).unwrap_or(-1),
            20 => {
                return with_renderer(|r| r.compute_read_start(int(0), int(1).max(0) as usize, int(2).max(0) as usize))
                    .unwrap_or(-1);
            }
            21 => {
                let buf: &mut [u8] = if data.is_null() || data_len == 0 {
                    &mut []
                } else {
                    // SAFETY: `bytes` writable bytes.
                    unsafe { std::slice::from_raw_parts_mut(data.cast::<u8>(), data_len) }
                };
                return with_renderer(|r| r.compute_read_poll(int(0), buf, int(1) != 0)).unwrap_or(-1);
            }
            _ => {}
        }
        // SAFETY: NUL-terminated strings.
        let (mut shader, name) = unsafe { (super::cstr_cow(s1), super::cstr_cow(s2)) };
        let mut db = e.db().borrow_mut();
        if shader.contains('/') || shader.contains('.') {
            shader = std::borrow::Cow::Owned(db.ref_from_path(&shader));
        }
        with_renderer(|r| match op {
            0 => r.compute_find_kernel(&mut db, &shader, &name),
            1 => {
                r.compute_set_value(&mut db, &shader, &name, raw(floats.cast(), n_floats.max(0) as usize * 4));
                1
            }
            2 => {
                r.compute_set_value(&mut db, &shader, &name, raw(ints.cast(), n_ints.max(0) as usize * 4));
                1
            }
            3 => {
                r.compute_set_buffer(&mut db, &shader, int(0), &name, int(1));
                1
            }
            4 => r.compute_dispatch(&mut db, &shader, int(0), int(1) as u32, int(2) as u32, int(3) as u32) as i32,
            10 => match (out.is_null(), r.compute_thread_group_size(&mut db, &shader, int(0))) {
                (false, Some(g)) => {
                    // SAFETY: room for three ints.
                    unsafe {
                        for (i, v) in g.iter().enumerate() {
                            *out.add(i) = *v as i32;
                        }
                    }
                    1
                }
                _ => 0,
            },
            13 => {
                let mut scene = e.scene().borrow_mut();
                r.rtas_add_renderer(&mut db, &mut scene, int(0), int(1) as u32, int(2) as u8, int(3) as u32)
            }
            15 => {
                let mut scene = e.scene().borrow_mut();
                let (mask, id) = match int(2) {
                    1 => (Some(int(3) as u8), None),
                    2 => (None, Some(int(3) as u32)),
                    _ => (None, None),
                };
                r.rtas_update(&mut db, &mut scene, int(0), int(1) as u32, mask, id);
                1
            }
            17 => r.rtas_build(&mut db, &mut e.scene().borrow_mut(), int(0)) as i32,
            22 => {
                // Bind a read-only Texture2D/Texture3D SRV to a compute kernel (`data` = UTF-8 textureRef bytes).
                let tex_ref = std::str::from_utf8(raw(data.cast(), data_len)).unwrap_or("");
                let mut tref = tex_ref.to_owned();
                if tref.contains('/') || tref.contains('.') {
                    let resolved = db.ref_from_path(&tref);
                    if !resolved.is_empty() {
                        tref = resolved;
                    }
                }
                r.compute_set_texture(&mut db, &shader, int(0), &name, &tref);
                1
            }
            _ => -1,
        })
        .unwrap_or(-1)
    })
}

pub(super) fn fill(a: &mut NativeApi) {
    a.log = Some(log);
    a.quit = Some(quit);
    a.time_time = Some(time_time);
    a.time_delta_time = Some(time_delta_time);
    a.time_fixed_delta_time = Some(time_fixed_delta_time);
    a.time_frame_count = Some(time_frame_count);
    a.time_get_scale = Some(time_get_scale);
    a.time_set_scale = Some(time_set_scale);
    a.time_extra = Some(time_extra);
    a.app_flags = Some(app_flags);
    a.runtime_state_op = Some(runtime_state_op);
    a.input_key_down = Some(input_key_down);
    a.input_key_pressed = Some(input_key_pressed);
    a.input_key_released = Some(input_key_released);
    a.input_mouse_down = Some(input_mouse_down);
    a.input_mouse_pressed = Some(input_mouse_pressed);
    a.input_mouse_released = Some(input_mouse_released);
    a.input_mouse_position = Some(input_mouse_position);
    a.input_mouse_delta = Some(input_mouse_delta);
    a.input_mouse_wheel = Some(input_mouse_wheel);
    a.screen_size = Some(screen_size);
    a.debug_draw_line = Some(debug_draw_line);
    a.gamepad_axis = Some(gamepad_axis);
    a.gamepad_button = Some(gamepad_button);
    a.gamepad_connected = Some(gamepad_connected);
    a.editor_gui = Some(editor_gui);
    a.gizmo_lines = Some(gizmo_lines);
    a.http_begin = Some(http_begin);
    a.http_poll = Some(http_poll);
    a.http_result = Some(http_result);
    a.http_release = Some(http_release);
    a.decode_image = Some(decode_image);
    a.compute_call = Some(compute_call);
}
