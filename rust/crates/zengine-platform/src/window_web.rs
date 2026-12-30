//! The window of a web build: the page's `<canvas id="canvas">` through Emscripten's HTML5 API, with the same
//! pump-style API as the native [`Window`] (winit has no Emscripten backend). Browser events arrive through
//! callbacks between frames and are fed to [`crate::input`] right away; [`Window::pump_messages`] only follows the
//! canvas size. The frame loop itself belongs to the browser: [`run_frames`].

use std::cell::Cell;
use std::ffi::{CStr, CString, c_char, c_int, c_uint, c_ushort, c_void};
use std::path::PathBuf;
use std::sync::Arc;

use raw_window_handle::{
    DisplayHandle, HandleError, HasDisplayHandle, HasWindowHandle, RawDisplayHandle, RawWindowHandle, WebDisplayHandle,
    WebWindowHandle, WindowHandle,
};
use zengine_math::Vec2;

use crate::input::{self, CursorLock, InputEvent, PointerKind, PointerSample};
use crate::keys;
use crate::{DisplayResolution, FullScreenMode};

#[derive(Debug)]
pub enum WindowError {
    Create(String),
}

impl std::fmt::Display for WindowError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            WindowError::Create(e) => write!(f, "cannot create the window: {e}"),
        }
    }
}

impl std::error::Error for WindowError {}

/// The page's canvas as a window handle (a web handle, `data-raw-handle="1"` in the page): the web backends draw to
/// the canvas they find by its selector.
pub struct NativeWindow;

impl HasWindowHandle for NativeWindow {
    fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
        // SAFETY: the canvas lives as long as the page.
        Ok(unsafe { WindowHandle::borrow_raw(RawWindowHandle::Web(WebWindowHandle::new(1))) })
    }
}

impl HasDisplayHandle for NativeWindow {
    fn display_handle(&self) -> Result<DisplayHandle<'_>, HandleError> {
        // SAFETY: the web display handle carries no data.
        Ok(unsafe { DisplayHandle::borrow_raw(RawDisplayHandle::Web(WebDisplayHandle::new())) })
    }
}

pub struct Window {
    native: Arc<NativeWindow>,
    width: u32,
    height: u32,
    canvas_sized: bool,
    resized: bool,
    lock: CursorLock,
}

const CANVAS: &CStr = c"#canvas";

thread_local! {
    /// The canvas backing size per CSS pixel (devicePixelRatio): browser coordinates are CSS pixels.
    static PIXEL_RATIO: Cell<f64> = const { Cell::new(1.0) };
    static LOCKED: Cell<bool> = const { Cell::new(false) };
    static INPUT_COUNT: Cell<u64> = const { Cell::new(0) };
}

impl Window {
    /// Takes over the page's canvas (`title` becomes the page title; `width` x `height` is only used while the
    /// canvas has no layout size yet).
    pub fn create(title: &str, width: u32, height: u32, _visible: bool) -> Result<Window, WindowError> {
        let mut w = Window {
            native: Arc::new(NativeWindow),
            width,
            height,
            canvas_sized: false,
            resized: false,
            lock: CursorLock::Free,
        };
        w.set_title(title);
        w.follow_canvas_size();
        w.resized = false;
        install_callbacks();
        Ok(w)
    }

    /// Browser fullscreen requests wait for a user gesture.
    pub fn create_with_mode(
        title: &str,
        width: u32,
        height: u32,
        visible: bool,
        mode: FullScreenMode,
    ) -> Result<Window, WindowError> {
        let w = Self::create(title, width.max(1), height.max(1), visible)?;
        if mode.is_fullscreen() {
            w.set_fullscreen(true);
        }
        Ok(w)
    }

    /// Sizes the canvas's backing store to its CSS size times the device pixel ratio.
    fn follow_canvas_size(&mut self) {
        let (mut css_w, mut css_h) = (0.0f64, 0.0f64);
        // SAFETY: plain HTML5 API calls on the page's canvas.
        let ratio = unsafe {
            emscripten_get_element_css_size(CANVAS.as_ptr(), &mut css_w, &mut css_h);
            emscripten_get_device_pixel_ratio()
        };
        let ratio = if ratio > 0.0 { ratio } else { 1.0 };
        PIXEL_RATIO.set(ratio);
        let (w, h) = ((css_w * ratio).round() as u32, (css_h * ratio).round() as u32);
        let (w, h) = if w == 0 || h == 0 { (self.width, self.height) } else { (w, h) };
        if !self.canvas_sized || (w, h) != (self.width, self.height) {
            if (w, h) != (self.width, self.height) {
                (self.width, self.height) = (w, h);
                self.resized = true;
            }
            self.canvas_sized = true;
            // SAFETY: as above.
            unsafe { emscripten_set_canvas_element_size(CANVAS.as_ptr(), w as c_int, h as c_int) };
        }
    }

    /// Follows the canvas size; the page never closes the game, so this is always true.
    pub fn pump_messages(&mut self) -> bool {
        self.follow_canvas_size();
        true
    }

    /// Browsers own the frame pacing: nothing to wait for.
    pub fn wait_for_messages(&mut self, _ms: f64) {}

    pub fn waker(&self) -> Arc<dyn Fn() + Send + Sync> {
        Arc::new(|| {})
    }

    pub fn native(&self) -> &Arc<NativeWindow> {
        &self.native
    }

    pub fn set_title(&self, title: &str) {
        if let Ok(t) = CString::new(title) {
            // SAFETY: NUL-terminated string.
            unsafe { emscripten_set_window_title(t.as_ptr()) };
        }
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    pub fn is_minimized(&self) -> bool {
        false
    }

    pub fn is_display_off(&self) -> bool {
        false
    }

    pub fn suspended_present_rate(&self, _target_fps: f64) -> Option<f64> {
        None
    }

    pub fn consume_resize(&mut self) -> bool {
        std::mem::take(&mut self.resized)
    }

    pub fn request_close(&mut self) {}

    pub fn cancel_close(&mut self) {}

    pub fn is_closed(&self) -> bool {
        false
    }

    /// Fullscreen needs a user gesture: the request is deferred to the next one (a click or key press).
    pub fn set_fullscreen(&self, on: bool) {
        // SAFETY: plain HTML5 API calls on the page's canvas.
        unsafe {
            if on {
                emscripten_request_fullscreen(CANVAS.as_ptr(), true);
            } else {
                emscripten_exit_fullscreen();
            }
        }
    }

    pub fn set_fullscreen_mode(&self, mode: FullScreenMode, _size: Option<(u32, u32)>, _refresh_rate: u32) {
        self.set_fullscreen(mode.is_fullscreen());
    }

    pub fn fullscreen_mode(&self) -> FullScreenMode {
        if self.is_fullscreen() { FullScreenMode::FullScreenWindow } else { FullScreenMode::Windowed }
    }

    pub fn is_fullscreen(&self) -> bool {
        let mut s = EmscriptenFullscreenChangeEvent::zeroed();
        // SAFETY: the API fills the struct.
        unsafe { emscripten_get_fullscreen_status(&mut s) == 0 && s.is_fullscreen }
    }

    pub fn current_resolution(&self) -> DisplayResolution {
        DisplayResolution { width: self.width().max(1), height: self.height().max(1), refresh_rate: 60 }
    }

    pub fn available_resolutions(&self) -> Vec<DisplayResolution> {
        vec![self.current_resolution()]
    }

    pub fn scale_factor(&self) -> f32 {
        PIXEL_RATIO.get() as f32
    }

    /// The page lays the canvas out: a script's resolution request does not resize it.
    pub fn set_client_size(&self, _width: u32, _height: u32) {}

    pub fn input_count(&self) -> u64 {
        INPUT_COUNT.get()
    }

    pub fn take_dropped_files(&mut self) -> Vec<PathBuf> {
        Vec::new()
    }

    pub fn last_drop_point(&self) -> Vec2 {
        Vec2::default()
    }

    /// Cursor.visible / lockState. Pointer lock, like fullscreen, waits for the next user gesture.
    pub fn set_cursor_state(&mut self, visible: bool, lock: CursorLock) {
        let script = if visible {
            c"document.getElementById('canvas').style.cursor = ''"
        } else {
            c"document.getElementById('canvas').style.cursor = 'none'"
        };
        // SAFETY: NUL-terminated script; plain HTML5 API calls.
        unsafe {
            emscripten_run_script(script.as_ptr());
            if lock == CursorLock::Locked && self.lock != CursorLock::Locked {
                emscripten_request_pointerlock(CANVAS.as_ptr(), true);
            } else if lock != CursorLock::Locked && self.lock == CursorLock::Locked {
                emscripten_exit_pointerlock();
            }
        }
        self.lock = lock;
        LOCKED.set(lock == CursorLock::Locked);
    }

    /// Sets a custom RGBA cursor image on the HTML5 canvas, or restores the default cursor when `None`.
    pub fn set_custom_cursor(&mut self, custom: Option<(&[u8], u32, u32, u16, u16)>) {
        match custom {
            Some((rgba, w, h, hx, hy)) if w > 0 && h > 0 && rgba.len() >= (w as usize * h as usize * 4) => {
                let mut hex = String::with_capacity(rgba.len() * 2);
                for b in &rgba[..(w as usize * h as usize * 4)] {
                    use std::fmt::Write;
                    let _ = write!(&mut hex, "{b:02x}");
                }
                let js = format!(
                    "(function(){{var c=document.createElement('canvas');c.width={w};c.height={h};var g=c.getContext('2d');var d=g.createImageData({w},{h});var s='{hex}';for(var i=0;i<d.data.length;i++)d.data[i]=parseInt(s.substr(i*2,2),16);g.putImageData(d,0,0);var t=document.getElementById('canvas');if(t)t.style.cursor='url('+c.toDataURL('image/png')+') {hx} {hy}, auto';}})()"
                );
                if let Ok(cs) = std::ffi::CString::new(js) {
                    // SAFETY: NUL-terminated JavaScript snippet.
                    unsafe { emscripten_run_script(cs.as_ptr()) };
                }
            }
            _ => {
                // SAFETY: NUL-terminated JavaScript snippet.
                unsafe { emscripten_run_script(c"document.getElementById('canvas').style.cursor = ''".as_ptr()) };
            }
        }
    }
}

/// Runs `frame` once per browser animation frame until it returns false. Returns right away: the page keeps running
/// the loop after `main` has returned, so `frame` owns everything it needs.
pub fn run_frames(frame: impl FnMut() -> bool + 'static) {
    extern "C" fn tick(arg: *mut c_void) {
        // SAFETY: `arg` is the leaked box below, used only on this thread.
        let frame = unsafe { &mut *(arg as *mut Box<dyn FnMut() -> bool>) };
        if !frame() {
            // SAFETY: plain Emscripten call from inside the loop.
            unsafe { emscripten_cancel_main_loop() };
        }
    }
    let boxed: Box<Box<dyn FnMut() -> bool>> = Box::new(Box::new(frame));
    // SAFETY: the loop calls `tick` with the leaked box for as long as the page lives; 0 fps = requestAnimationFrame.
    // No simulated infinite loop: it unwinds by throwing, which cannot pass the .NET host's frames (managed/ZEngine.Web
    // calls in from Main); the runtime stays alive after main for the loop.
    unsafe { emscripten_set_main_loop_arg(tick, Box::into_raw(boxed) as *mut c_void, 0, 0) };
}

/// The system clipboard is asynchronous in browsers: web builds have none yet.
pub fn clipboard_text() -> String {
    String::new()
}

pub fn set_clipboard_text(_text: &str) {}

// ------------------------------------------------------------------------------------------------ events

fn feed(e: InputEvent) {
    INPUT_COUNT.set(INPUT_COUNT.get() + 1);
    input::input().on_event(&e);
}

/// CSS pixels of the canvas to its backing pixels (the engine's screen coordinates).
fn to_pixels(x: c_int, y: c_int) -> Vec2 {
    let r = PIXEL_RATIO.get();
    Vec2::new((x as f64 * r) as f32, (y as f64 * r) as f32)
}

fn install_callbacks() {
    let canvas = CANVAS.as_ptr();
    // SAFETY: callbacks with the documented signatures; they run on this thread between frames.
    unsafe {
        emscripten_set_keydown_callback_on_thread(
            EVENT_TARGET_WINDOW,
            std::ptr::null_mut(),
            true,
            on_key,
            CALLING_THREAD,
        );
        emscripten_set_keyup_callback_on_thread(
            EVENT_TARGET_WINDOW,
            std::ptr::null_mut(),
            true,
            on_key,
            CALLING_THREAD,
        );
        emscripten_set_mousedown_callback_on_thread(canvas, std::ptr::null_mut(), true, on_mouse, CALLING_THREAD);
        // Releases and moves outside the canvas still count (a drag that leaves it).
        emscripten_set_mouseup_callback_on_thread(
            EVENT_TARGET_WINDOW,
            std::ptr::null_mut(),
            true,
            on_mouse,
            CALLING_THREAD,
        );
        emscripten_set_mousemove_callback_on_thread(canvas, std::ptr::null_mut(), true, on_mouse, CALLING_THREAD);
        emscripten_set_wheel_callback_on_thread(canvas, std::ptr::null_mut(), true, on_wheel, CALLING_THREAD);
        emscripten_set_touchstart_callback_on_thread(canvas, std::ptr::null_mut(), true, on_touch, CALLING_THREAD);
        emscripten_set_touchmove_callback_on_thread(canvas, std::ptr::null_mut(), true, on_touch, CALLING_THREAD);
        emscripten_set_touchend_callback_on_thread(canvas, std::ptr::null_mut(), true, on_touch, CALLING_THREAD);
        emscripten_set_touchcancel_callback_on_thread(canvas, std::ptr::null_mut(), true, on_touch, CALLING_THREAD);
        emscripten_set_blur_callback_on_thread(
            EVENT_TARGET_WINDOW,
            std::ptr::null_mut(),
            true,
            on_blur,
            CALLING_THREAD,
        );
        // The context menu would cover the game on right clicks.
        emscripten_run_script(c"document.getElementById('canvas').oncontextmenu = (e) => e.preventDefault()".as_ptr());
    }
}

fn utf8_field(field: &[c_char; 32]) -> &str {
    // SAFETY: the API NUL-terminates the field within its 32 bytes.
    unsafe { CStr::from_ptr(field.as_ptr()) }.to_str().unwrap_or("")
}

extern "C" fn on_key(kind: c_int, e: *const EmscriptenKeyboardEvent, _: *mut c_void) -> EmBool {
    // SAFETY: the API passes a valid event for the duration of the call.
    let e = unsafe { &*e };
    let down = kind == EMSCRIPTEN_EVENT_KEYDOWN;
    let code = utf8_field(&e.code);
    let mut handled = false;
    if let Some(vk) = keys::vk_from_dom_code(code) {
        let mut st = input::input();
        st.on_event(&InputEvent::Key { vk, down });
        if let Some(generic) = keys::generic_modifier(vk) {
            let (l, r) = match generic {
                keys::VK_SHIFT => (keys::VK_LSHIFT, keys::VK_RSHIFT),
                keys::VK_CONTROL => (keys::VK_LCONTROL, keys::VK_RCONTROL),
                _ => (keys::VK_LMENU, keys::VK_RMENU),
            };
            let any = st.key_down(l as i32) || st.key_down(r as i32);
            st.on_event(&InputEvent::Key { vk: generic, down: any });
        }
        // Keys the page would otherwise act on (scrolling, focus changes, going back).
        handled = matches!(
            vk,
            keys::VK_SPACE
                | keys::VK_TAB
                | keys::VK_BACK
                | keys::VK_LEFT
                | keys::VK_UP
                | keys::VK_RIGHT
                | keys::VK_DOWN
        ) || (keys::VK_PRIOR..=keys::VK_HOME).contains(&vk);
    }
    // `key` is the typed text for printable keys ("a", "Ф", " "), a name otherwise ("Shift", "ArrowLeft").
    let key = utf8_field(&e.key);
    if down && key.chars().count() == 1 && keys::types_text(e.ctrl_key || e.meta_key, e.alt_key) {
        let mut st = input::input();
        for c in key.chars() {
            st.on_event(&InputEvent::Char(c));
        }
    }
    INPUT_COUNT.set(INPUT_COUNT.get() + 1);
    handled
}

extern "C" fn on_mouse(kind: c_int, e: *const EmscriptenMouseEvent, _: *mut c_void) -> EmBool {
    // SAFETY: the API passes a valid event for the duration of the call.
    let e = unsafe { &*e };
    match kind {
        EMSCRIPTEN_EVENT_MOUSEMOVE => {
            if LOCKED.get() {
                feed(InputEvent::RawMotion(to_pixels(e.movement_x, e.movement_y)));
            } else {
                feed(InputEvent::MouseMove(to_pixels(e.target_x, e.target_y)));
            }
        }
        EMSCRIPTEN_EVENT_MOUSEDOWN | EMSCRIPTEN_EVENT_MOUSEUP => {
            // DOM buttons: 0 left, 1 middle, 2 right, 3 back, 4 forward.
            let button = match e.button {
                0 => 0,
                1 => 2,
                2 => 1,
                b => b as usize,
            };
            if button < 5 {
                feed(InputEvent::MouseButton { button, down: kind == EMSCRIPTEN_EVENT_MOUSEDOWN });
            }
        }
        _ => {}
    }
    false
}

extern "C" fn on_wheel(_: c_int, e: *const EmscriptenWheelEvent, _: *mut c_void) -> EmBool {
    // SAFETY: the API passes a valid event for the duration of the call.
    let e = unsafe { &*e };
    // DOM wheel deltas grow downwards: pixels (mode 0, about 100 per notch), lines (1, 3 per notch) or pages.
    let notches = match e.delta_mode {
        0 => -e.delta_y / 100.0,
        1 => -e.delta_y / 3.0,
        _ => -e.delta_y,
    };
    feed(InputEvent::Wheel(notches as f32));
    true // the page must not scroll under the game
}

extern "C" fn on_touch(kind: c_int, e: *const EmscriptenTouchEvent, _: *mut c_void) -> EmBool {
    // SAFETY: the API passes a valid event for the duration of the call.
    let e = unsafe { &*e };
    let ended = matches!(kind, EMSCRIPTEN_EVENT_TOUCHEND | EMSCRIPTEN_EVENT_TOUCHCANCEL);
    for t in e.touches.iter().take(e.num_touches.clamp(0, 32) as usize).filter(|t| t.is_changed) {
        feed(InputEvent::Pointer(PointerSample {
            kind: PointerKind::Touch,
            id: t.identifier,
            position: to_pixels(t.target_x, t.target_y),
            contact: !ended,
            in_range: !ended,
            canceled: kind == EMSCRIPTEN_EVENT_TOUCHCANCEL,
            pressure: 1.0,
            ..Default::default()
        }));
    }
    true // no emulated mouse events, no scrolling or zooming the page
}

extern "C" fn on_blur(_: c_int, _: *const c_void, _: *mut c_void) -> EmBool {
    feed(InputEvent::FocusLost);
    false
}

// ------------------------------------------------------------------------------------------------ html5.h

/// `EM_BOOL`: C `bool` since Emscripten 3.1.62 (an int before; it changes the layout of the event structs).
type EmBool = bool;

const EMSCRIPTEN_EVENT_KEYDOWN: c_int = 2;
const EMSCRIPTEN_EVENT_MOUSEDOWN: c_int = 5;
const EMSCRIPTEN_EVENT_MOUSEUP: c_int = 6;
const EMSCRIPTEN_EVENT_MOUSEMOVE: c_int = 8;
const EMSCRIPTEN_EVENT_TOUCHEND: c_int = 23;
const EMSCRIPTEN_EVENT_TOUCHCANCEL: c_int = 25;

/// `EMSCRIPTEN_EVENT_TARGET_WINDOW`.
const EVENT_TARGET_WINDOW: *const c_char = 2 as *const c_char;
/// `EM_CALLBACK_THREAD_CONTEXT_CALLING_THREAD`.
const CALLING_THREAD: usize = 2;

#[repr(C)]
struct EmscriptenKeyboardEvent {
    timestamp: f64,
    location: c_uint,
    ctrl_key: EmBool,
    shift_key: EmBool,
    alt_key: EmBool,
    meta_key: EmBool,
    repeat: EmBool,
    char_code: c_uint,
    key_code: c_uint,
    which: c_uint,
    key: [c_char; 32],
    code: [c_char; 32],
    char_value: [c_char; 32],
    locale: [c_char; 32],
}

#[repr(C)]
struct EmscriptenMouseEvent {
    timestamp: f64,
    screen_x: c_int,
    screen_y: c_int,
    client_x: c_int,
    client_y: c_int,
    ctrl_key: EmBool,
    shift_key: EmBool,
    alt_key: EmBool,
    meta_key: EmBool,
    button: c_ushort,
    buttons: c_ushort,
    movement_x: c_int,
    movement_y: c_int,
    target_x: c_int,
    target_y: c_int,
    canvas_x: c_int,
    canvas_y: c_int,
    padding: c_int,
}

#[repr(C)]
struct EmscriptenWheelEvent {
    mouse: EmscriptenMouseEvent,
    delta_x: f64,
    delta_y: f64,
    delta_z: f64,
    delta_mode: c_uint,
}

#[repr(C)]
struct EmscriptenTouchPoint {
    identifier: c_int,
    screen_x: c_int,
    screen_y: c_int,
    client_x: c_int,
    client_y: c_int,
    page_x: c_int,
    page_y: c_int,
    is_changed: EmBool,
    on_target: EmBool,
    target_x: c_int,
    target_y: c_int,
    canvas_x: c_int,
    canvas_y: c_int,
}

#[repr(C)]
struct EmscriptenTouchEvent {
    timestamp: f64,
    num_touches: c_int,
    ctrl_key: EmBool,
    shift_key: EmBool,
    alt_key: EmBool,
    meta_key: EmBool,
    touches: [EmscriptenTouchPoint; 32],
}

#[repr(C)]
struct EmscriptenFullscreenChangeEvent {
    is_fullscreen: EmBool,
    fullscreen_enabled: EmBool,
    node_name: [c_char; 128],
    id: [c_char; 128],
    element_width: c_int,
    element_height: c_int,
    screen_width: c_int,
    screen_height: c_int,
}

impl EmscriptenFullscreenChangeEvent {
    fn zeroed() -> Self {
        // SAFETY: plain data; all zeroes is a valid value.
        unsafe { std::mem::zeroed() }
    }
}

type KeyCallback = extern "C" fn(c_int, *const EmscriptenKeyboardEvent, *mut c_void) -> EmBool;
type MouseCallback = extern "C" fn(c_int, *const EmscriptenMouseEvent, *mut c_void) -> EmBool;
type WheelCallback = extern "C" fn(c_int, *const EmscriptenWheelEvent, *mut c_void) -> EmBool;
type TouchCallback = extern "C" fn(c_int, *const EmscriptenTouchEvent, *mut c_void) -> EmBool;
type FocusCallback = extern "C" fn(c_int, *const c_void, *mut c_void) -> EmBool;

unsafe extern "C" {
    fn emscripten_set_main_loop_arg(f: extern "C" fn(*mut c_void), arg: *mut c_void, fps: c_int, infinite: c_int);
    fn emscripten_cancel_main_loop();
    fn emscripten_run_script(script: *const c_char);
    fn emscripten_set_window_title(title: *const c_char);
    fn emscripten_get_device_pixel_ratio() -> f64;
    fn emscripten_get_element_css_size(target: *const c_char, width: *mut f64, height: *mut f64) -> c_int;
    fn emscripten_set_canvas_element_size(target: *const c_char, width: c_int, height: c_int) -> c_int;
    fn emscripten_request_fullscreen(target: *const c_char, defer: EmBool) -> c_int;
    fn emscripten_exit_fullscreen() -> c_int;
    fn emscripten_get_fullscreen_status(status: *mut EmscriptenFullscreenChangeEvent) -> c_int;
    fn emscripten_request_pointerlock(target: *const c_char, defer: EmBool) -> c_int;
    fn emscripten_exit_pointerlock() -> c_int;
    fn emscripten_set_keydown_callback_on_thread(
        target: *const c_char,
        user: *mut c_void,
        capture: EmBool,
        f: KeyCallback,
        thread: usize,
    ) -> c_int;
    fn emscripten_set_keyup_callback_on_thread(
        target: *const c_char,
        user: *mut c_void,
        capture: EmBool,
        f: KeyCallback,
        thread: usize,
    ) -> c_int;
    fn emscripten_set_mousedown_callback_on_thread(
        target: *const c_char,
        user: *mut c_void,
        capture: EmBool,
        f: MouseCallback,
        thread: usize,
    ) -> c_int;
    fn emscripten_set_mouseup_callback_on_thread(
        target: *const c_char,
        user: *mut c_void,
        capture: EmBool,
        f: MouseCallback,
        thread: usize,
    ) -> c_int;
    fn emscripten_set_mousemove_callback_on_thread(
        target: *const c_char,
        user: *mut c_void,
        capture: EmBool,
        f: MouseCallback,
        thread: usize,
    ) -> c_int;
    fn emscripten_set_wheel_callback_on_thread(
        target: *const c_char,
        user: *mut c_void,
        capture: EmBool,
        f: WheelCallback,
        thread: usize,
    ) -> c_int;
    fn emscripten_set_touchstart_callback_on_thread(
        target: *const c_char,
        user: *mut c_void,
        capture: EmBool,
        f: TouchCallback,
        thread: usize,
    ) -> c_int;
    fn emscripten_set_touchmove_callback_on_thread(
        target: *const c_char,
        user: *mut c_void,
        capture: EmBool,
        f: TouchCallback,
        thread: usize,
    ) -> c_int;
    fn emscripten_set_touchend_callback_on_thread(
        target: *const c_char,
        user: *mut c_void,
        capture: EmBool,
        f: TouchCallback,
        thread: usize,
    ) -> c_int;
    fn emscripten_set_touchcancel_callback_on_thread(
        target: *const c_char,
        user: *mut c_void,
        capture: EmBool,
        f: TouchCallback,
        thread: usize,
    ) -> c_int;
    fn emscripten_set_blur_callback_on_thread(
        target: *const c_char,
        user: *mut c_void,
        capture: EmBool,
        f: FocusCallback,
        thread: usize,
    ) -> c_int;
}
