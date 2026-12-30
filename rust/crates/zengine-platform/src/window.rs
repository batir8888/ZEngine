//! Native window (winit) with the C++ engine's pump-style API: create, then call
//! [`Window::pump_messages`] once per frame.

#[cfg(windows)]
mod display;

use std::cell::Cell;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use winit::application::ApplicationHandler;
use winit::dpi::{PhysicalPosition, PhysicalSize};
use winit::event::{DeviceEvent, DeviceId, ElementState, Ime, MouseButton, MouseScrollDelta, TouchPhase, WindowEvent};
use winit::event_loop::{ActiveEventLoop, EventLoop};
use winit::keyboard::PhysicalKey;
use winit::platform::pump_events::{EventLoopExtPumpEvents, PumpStatus};
use winit::window::{Cursor, CursorGrabMode, CursorIcon, CustomCursor, Fullscreen, WindowAttributes, WindowId};
use zengine_math::Vec2;

use crate::input::{self, CursorLock, InputEvent, PointerKind, PointerSample};
use crate::keys;
use crate::{DisplayResolution, FullScreenMode};

pub use winit::window::Window as NativeWindow;

/// Optional hook that sees every window event first (editor UI backends use it). Return true to swallow it.
pub type MessageHook = Box<dyn FnMut(&NativeWindow, &WindowEvent) -> bool>;

#[derive(Debug)]
pub enum WindowError {
    EventLoop(winit::error::EventLoopError),
    Create(String),
}

impl std::fmt::Display for WindowError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            WindowError::EventLoop(e) => write!(f, "cannot create the event loop: {e}"),
            WindowError::Create(e) => write!(f, "cannot create the window: {e}"),
        }
    }
}

impl std::error::Error for WindowError {}

struct State {
    attrs: Option<WindowAttributes>,
    create_error: Option<String>,
    window: Option<Arc<NativeWindow>>,
    width: u32,
    height: u32,
    scale_factor: f32,
    cached_resolution: Cell<Option<DisplayResolution>>,
    resized: bool,
    closed: bool,
    minimized: bool,
    input_count: u64,
    dropped: Vec<PathBuf>,
    drop_point: Vec2,
    cursor_pos: Vec2,
    cursor_visible: bool,
    focused: bool,
    lock: CursorLock,
    hook: Option<MessageHook>,
}

pub struct Window {
    #[cfg(windows)]
    display: Option<display::Display>,
    event_loop: EventLoop<()>,
    state: State,
}

impl Window {
    /// Creates the window and pumps until it exists.
    pub fn create(title: &str, width: u32, height: u32, visible: bool) -> Result<Window, WindowError> {
        Self::create_with_mode(title, width, height, visible, FullScreenMode::Windowed)
    }

    /// Start in the requested mode before the renderer reads the drawable size. In borderless mode
    /// the desktop determines the size and the supplied dimensions are for restoring the window.
    pub fn create_with_mode(
        title: &str,
        width: u32,
        height: u32,
        visible: bool,
        mode: FullScreenMode,
    ) -> Result<Window, WindowError> {
        let event_loop = new_event_loop().map_err(WindowError::EventLoop)?;
        let attrs = NativeWindow::default_attributes()
            .with_title(title)
            .with_inner_size(PhysicalSize::new(width.max(1), height.max(1)))
            .with_fullscreen((mode == FullScreenMode::FullScreenWindow).then_some(Fullscreen::Borderless(None)))
            .with_maximized(mode == FullScreenMode::MaximizedWindow)
            .with_visible(visible);
        let attrs = with_program_icon(attrs);
        let mut w = Window {
            #[cfg(windows)]
            display: None,
            event_loop,
            state: State {
                attrs: Some(attrs),
                create_error: None,
                window: None,
                width,
                height,
                scale_factor: 1.0,
                cached_resolution: Cell::new(None),
                resized: false,
                closed: false,
                minimized: false,
                input_count: 0,
                dropped: Vec::new(),
                drop_point: Vec2::default(),
                cursor_pos: Vec2::default(),
                cursor_visible: true,
                focused: true,
                lock: CursorLock::Free,
                hook: None,
            },
        };
        for _ in 0..100 {
            w.pump(Some(Duration::from_millis(10)));
            if let Some(e) = w.state.create_error.take() {
                return Err(WindowError::Create(e));
            }
            if w.state.window.is_some() {
                // Exclusive mode needs the window's monitor to select a video mode.
                if mode == FullScreenMode::ExclusiveFullScreen {
                    let size = (width > 0 && height > 0).then_some((width, height));
                    w.set_fullscreen_mode(mode, size, 0);
                    w.pump_messages();
                }
                #[cfg(windows)]
                {
                    w.display = display::Display::watch(w.native());
                }
                return Ok(w);
            }
        }
        Err(WindowError::Create("the window system never resumed the event loop".into()))
    }

    fn pump(&mut self, timeout: Option<Duration>) {
        if let PumpStatus::Exit(_) = self.event_loop.pump_app_events(timeout, &mut self.state) {
            self.state.closed = true;
        }
    }

    /// Handles pending events; false once the window was closed.
    pub fn pump_messages(&mut self) -> bool {
        self.pump(Some(Duration::ZERO));
        !self.state.closed
    }

    /// Sleeps up to `ms` milliseconds; returns early as soon as an event arrives (and handles it).
    pub fn wait_for_messages(&mut self, ms: f64) {
        if ms > 0.0 {
            self.pump(Some(Duration::from_secs_f64(ms / 1000.0)));
        }
    }

    /// A function other threads call to end a [`Window::wait_for_messages`] early (work arrived for this thread).
    pub fn waker(&self) -> std::sync::Arc<dyn Fn() + Send + Sync> {
        let proxy = std::sync::Mutex::new(self.event_loop.create_proxy());
        std::sync::Arc::new(move || {
            let _ = proxy.lock().unwrap_or_else(|e| e.into_inner()).send_event(());
        })
    }

    /// The native window, for the renderer's surface and for UI backends.
    pub fn native(&self) -> &Arc<NativeWindow> {
        self.state.window.as_ref().expect("window exists after create")
    }

    pub fn set_message_hook(&mut self, hook: Option<MessageHook>) {
        self.state.hook = hook;
    }
    pub fn set_title(&self, title: &str) {
        self.native().set_title(title);
    }
    pub fn width(&self) -> u32 {
        self.state.width
    }
    pub fn height(&self) -> u32 {
        self.state.height
    }
    pub fn is_minimized(&self) -> bool {
        self.state.minimized
    }
    /// False for an active or dimmed display and when the system has reported no state.
    pub fn is_display_off(&self) -> bool {
        #[cfg(windows)]
        {
            self.display.as_ref().is_some_and(display::Display::off)
        }
        #[cfg(not(windows))]
        {
            false
        }
    }

    /// A synchronized present needs a display clock. While the session display is off, render
    /// into the usual offscreen targets and pace the loop without enqueuing a swapchain blit.
    pub fn suspended_present_rate(&self, target_fps: f64) -> Option<f64> {
        self.is_display_off().then(|| {
            let hz = self.current_resolution().refresh_rate as f64;
            if target_fps > 0.0 { target_fps.min(hz) } else { hz }
        })
    }

    pub fn consume_resize(&mut self) -> bool {
        std::mem::take(&mut self.state.resized)
    }
    pub fn request_close(&mut self) {
        self.state.closed = true;
    }
    pub fn cancel_close(&mut self) {
        self.state.closed = false;
    }
    pub fn is_closed(&self) -> bool {
        self.state.closed
    }

    /// Borderless fullscreen on the monitor the window is on; restores the previous placement when turned off.
    pub fn set_fullscreen(&self, on: bool) {
        self.set_fullscreen_mode(if on { FullScreenMode::FullScreenWindow } else { FullScreenMode::Windowed }, None, 0);
    }

    /// Switches between exclusive fullscreen, borderless fullscreen, maximized window, and windowed mode.
    /// When `size` is provided, exclusive fullscreen selects the closest matching monitor video mode and
    /// windowed mode resizes the client area after leaving fullscreen.
    pub fn set_fullscreen_mode(&self, mode: FullScreenMode, size: Option<(u32, u32)>, refresh_rate: u32) {
        let w = self.native();
        match mode {
            FullScreenMode::ExclusiveFullScreen => {
                let target_size = size
                    .filter(|&(rw, rh)| rw > 0 && rh > 0)
                    .or_else(|| {
                        let cur = self.current_resolution();
                        (cur.width > 0 && cur.height > 0).then_some((cur.width, cur.height))
                    })
                    .unwrap_or((self.state.width.max(1), self.state.height.max(1)));
                let best = w.current_monitor().or_else(|| w.primary_monitor()).and_then(|m| {
                    let want_mhz = refresh_rate.saturating_mul(1000);
                    m.video_modes().min_by_key(|vm| {
                        let s = vm.size();
                        let dw = (s.width as i64 - target_size.0 as i64).abs();
                        let dh = (s.height as i64 - target_size.1 as i64).abs();
                        let exact = i64::from(dw != 0 || dh != 0);
                        let area_err = dw + dh;
                        let hz_err = if want_mhz > 0 {
                            (vm.refresh_rate_millihertz() as i64 - want_mhz as i64).abs()
                        } else {
                            -(vm.refresh_rate_millihertz() as i64)
                        };
                        let depth_rank = -(vm.bit_depth() as i64);
                        (exact, area_err, hz_err, depth_rank)
                    })
                });
                match best {
                    Some(vm) => w.set_fullscreen(Some(Fullscreen::Exclusive(vm))),
                    None => w.set_fullscreen(Some(Fullscreen::Borderless(None))),
                }
            }
            FullScreenMode::FullScreenWindow => {
                w.set_fullscreen(Some(Fullscreen::Borderless(None)));
            }
            FullScreenMode::MaximizedWindow => {
                w.set_fullscreen(None);
                w.set_maximized(true);
            }
            FullScreenMode::Windowed => {
                w.set_fullscreen(None);
                w.set_maximized(false);
                if let Some((rw, rh)) = size
                    && rw > 0
                    && rh > 0
                {
                    let _ = w.request_inner_size(PhysicalSize::new(rw, rh));
                }
            }
        }
        self.state.cached_resolution.set(None);
    }

    pub fn fullscreen_mode(&self) -> FullScreenMode {
        let w = self.native();
        match w.fullscreen() {
            Some(Fullscreen::Exclusive(_)) => FullScreenMode::ExclusiveFullScreen,
            Some(Fullscreen::Borderless(_)) => FullScreenMode::FullScreenWindow,
            None if w.is_maximized() => FullScreenMode::MaximizedWindow,
            None => FullScreenMode::Windowed,
        }
    }

    pub fn is_fullscreen(&self) -> bool {
        self.native().fullscreen().is_some()
    }

    /// Current monitor's native resolution and refresh rate (Hz), cached until the window moves, resizes, or
    /// changes monitor/fullscreen mode.
    pub fn current_resolution(&self) -> DisplayResolution {
        if let Some(res) = self.state.cached_resolution.get() {
            return res;
        }
        let w = self.native();
        let res = if let Some(m) = w.current_monitor().or_else(|| w.primary_monitor()) {
            let s = m.size();
            let hz = m.refresh_rate_millihertz().map_or(60, |mhz| mhz.saturating_add(500) / 1000).max(1);
            if s.width > 0 && s.height > 0 {
                DisplayResolution { width: s.width, height: s.height, refresh_rate: hz }
            } else {
                DisplayResolution { width: self.state.width.max(1), height: self.state.height.max(1), refresh_rate: 60 }
            }
        } else {
            DisplayResolution { width: self.state.width.max(1), height: self.state.height.max(1), refresh_rate: 60 }
        };
        self.state.cached_resolution.set(Some(res));
        res
    }

    /// Supported monitor video modes, deduplicated by `(width, height)` keeping the highest refresh rate,
    /// sorted from smallest to largest.
    pub fn available_resolutions(&self) -> Vec<DisplayResolution> {
        let w = self.native();
        let mut by_size: std::collections::BTreeMap<(u32, u32), u32> = std::collections::BTreeMap::new();
        if let Some(m) = w.current_monitor().or_else(|| w.primary_monitor()) {
            for vm in m.video_modes() {
                let s = vm.size();
                if s.width < 640 || s.height < 360 {
                    continue;
                }
                let hz = vm.refresh_rate_millihertz().saturating_add(500) / 1000;
                let entry = by_size.entry((s.width, s.height)).or_insert(0);
                if hz > *entry {
                    *entry = hz.max(1);
                }
            }
        }
        if by_size.is_empty() {
            let cur = self.current_resolution();
            by_size.insert((cur.width, cur.height), cur.refresh_rate);
        }
        by_size
            .into_iter()
            .map(|((width, height), refresh_rate)| DisplayResolution { width, height, refresh_rate })
            .collect()
    }

    /// Device pixels per point of the monitor the window is on (the system display scale: 1.5 at 150 %).
    pub fn scale_factor(&self) -> f32 {
        self.state.scale_factor
    }
    pub fn set_client_size(&self, width: u32, height: u32) {
        if width > 0 && height > 0 && !self.is_fullscreen() {
            let _ = self.native().request_inner_size(PhysicalSize::new(width, height));
        }
    }

    /// Grows with every user input event (keyboard, mouse, touch, resize, focus): tells an idle frame apart.
    pub fn input_count(&self) -> u64 {
        self.state.input_count
    }

    /// Files dropped onto the window since the last call (absolute paths), and where they landed (client pixels).
    pub fn take_dropped_files(&mut self) -> Vec<PathBuf> {
        std::mem::take(&mut self.state.dropped)
    }
    pub fn last_drop_point(&self) -> Vec2 {
        self.state.drop_point
    }

    /// Cursor visibility and lock mode (free, locked to the centre with relative motion, confined).
    pub fn set_cursor_state(&mut self, visible: bool, lock: CursorLock) {
        self.state.cursor_visible = visible;
        self.state.lock = lock;
        if self.state.focused {
            self.state.apply_os_cursor(visible, lock);
        } else {
            // Never trap the user's cursor while another window has focus; re-applied on Focus(true).
            self.state.apply_os_cursor(true, CursorLock::Free);
        }
        if lock == CursorLock::Locked {
            input::input().forget_mouse();
        }
    }

    /// Sets a custom RGBA cursor image with hotspot, or restores the default system cursor when `None`.
    pub fn set_custom_cursor(&mut self, custom: Option<(&[u8], u32, u32, u16, u16)>) {
        match custom {
            Some((rgba, w, h, hx, hy)) if w > 0 && h > 0 && w <= u16::MAX as u32 && h <= u16::MAX as u32 => {
                let hx = hx.min((w - 1) as u16);
                let hy = hy.min((h - 1) as u16);
                match CustomCursor::from_rgba(rgba.to_vec(), w as u16, h as u16, hx, hy) {
                    Ok(source) => {
                        let cursor = self.event_loop.create_custom_cursor(source);
                        self.native().set_cursor(Cursor::Custom(cursor));
                    }
                    Err(e) => {
                        zengine_core::log_warn!("Cursor.SetCursor: invalid custom cursor image: {e}");
                        self.native().set_cursor(Cursor::Icon(CursorIcon::Default));
                    }
                }
            }
            _ => {
                self.native().set_cursor(Cursor::Icon(CursorIcon::Default));
            }
        }
    }
}

/// The executable's own icon (resource 1, embedded by its `build.rs`) on the title bar and taskbar; Windows draws
/// a generic one otherwise. Executables without one (tests) keep the default.
#[cfg(windows)]
fn with_program_icon(attrs: WindowAttributes) -> WindowAttributes {
    use winit::platform::windows::{IconExtWindows, WindowAttributesExtWindows};
    use winit::window::Icon;
    let (Ok(small), Ok(big)) = (Icon::from_resource(1, None), Icon::from_resource(1, None)) else {
        return attrs;
    };
    attrs.with_window_icon(Some(small)).with_taskbar_icon(Some(big))
}

#[cfg(not(windows))]
fn with_program_icon(attrs: WindowAttributes) -> WindowAttributes {
    attrs
}

#[cfg(windows)]
fn new_event_loop() -> Result<EventLoop<()>, winit::error::EventLoopError> {
    use winit::platform::windows::EventLoopBuilderExtWindows;
    // Tests and tools may open windows from a thread other than main.
    EventLoop::builder().with_any_thread(true).build()
}

#[cfg(all(unix, not(target_os = "macos")))]
fn new_event_loop() -> Result<EventLoop<()>, winit::error::EventLoopError> {
    use winit::platform::wayland::EventLoopBuilderExtWayland;
    EventLoop::builder().with_any_thread(true).build()
}

#[cfg(target_os = "macos")]
fn new_event_loop() -> Result<EventLoop<()>, winit::error::EventLoopError> {
    EventLoop::new()
}

fn feed(e: InputEvent) {
    input::input().on_event(&e);
}

impl ApplicationHandler for State {
    fn resumed(&mut self, el: &ActiveEventLoop) {
        if let Some(attrs) = self.attrs.take() {
            match el.create_window(attrs) {
                Ok(w) => {
                    let size = w.inner_size();
                    (self.width, self.height) = (size.width, size.height);
                    self.scale_factor = w.scale_factor() as f32;
                    self.cached_resolution.set(None);
                    w.set_ime_allowed(true);
                    self.window = Some(Arc::new(w));
                }
                Err(e) => self.create_error = Some(e.to_string()),
            }
        }
    }

    fn device_event(&mut self, _: &ActiveEventLoop, _: DeviceId, event: DeviceEvent) {
        if let DeviceEvent::MouseMotion { delta: (dx, dy) } = event
            && self.focused
            && self.lock == CursorLock::Locked
        {
            self.input_count += 1;
            feed(InputEvent::RawMotion(Vec2::new(dx as f32, dy as f32)));
        }
    }

    fn window_event(&mut self, _: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        use WindowEvent as E;
        if let E::ScaleFactorChanged { scale_factor, .. } = event {
            self.scale_factor = scale_factor as f32;
            self.cached_resolution.set(None);
        } else if matches!(event, E::Moved(_)) {
            self.cached_resolution.set(None);
        }
        let synthetic_center = matches!(
            event,
            E::CursorMoved { position: PhysicalPosition { x, y }, .. }
                if self.lock == CursorLock::Locked
                    && self.focused
                    && self.width > 1
                    && self.height > 1
                    && (x as f32 - (self.width / 2) as f32).abs() <= 1.0
                    && (y as f32 - (self.height / 2) as f32).abs() <= 1.0
        );
        if !synthetic_center
            && matches!(
                event,
                E::KeyboardInput { .. }
                    | E::MouseInput { .. }
                    | E::CursorMoved { .. }
                    | E::CursorLeft { .. }
                    | E::MouseWheel { .. }
                    | E::Touch(_)
                    | E::Resized(_)
                    | E::Focused(_)
                    | E::DroppedFile(_)
                    | E::ScaleFactorChanged { .. }
                    | E::Ime(_)
            )
        {
            self.input_count += 1;
        }
        self.translate_input(&event);
        if let (Some(hook), Some(w)) = (self.hook.as_mut(), self.window.as_ref())
            && hook(w, &event)
        {
            return;
        }
        match event {
            E::Resized(size) => {
                self.cached_resolution.set(None);
                if size.width == 0 || size.height == 0 {
                    self.minimized = true;
                } else {
                    self.minimized = false;
                    if (size.width, size.height) != (self.width, self.height) {
                        (self.width, self.height) = (size.width, size.height);
                        self.resized = true;
                    }
                }
            }
            E::Focused(focused) => {
                self.focused = focused;
                if !focused {
                    self.apply_os_cursor(true, CursorLock::Free);
                    feed(InputEvent::FocusLost);
                } else {
                    self.apply_os_cursor(self.cursor_visible, self.lock);
                    if self.lock == CursorLock::Locked {
                        input::input().forget_mouse();
                    }
                }
            }
            E::DroppedFile(path) => {
                self.dropped.push(path);
                self.drop_point = self.cursor_pos;
            }
            E::CloseRequested => self.closed = true,
            _ => {}
        }
    }
}

impl State {
    fn apply_os_cursor(&self, visible: bool, lock: CursorLock) {
        let Some(w) = self.window.as_ref() else { return };
        w.set_cursor_visible(visible);
        let grab = match lock {
            CursorLock::Free => w.set_cursor_grab(CursorGrabMode::None),
            CursorLock::Locked => {
                w.set_cursor_grab(CursorGrabMode::Locked).or_else(|_| w.set_cursor_grab(CursorGrabMode::Confined))
            }
            CursorLock::Confined => w.set_cursor_grab(CursorGrabMode::Confined),
        };
        if grab.is_err() {
            zengine_core::log_warn!("Cursor lock mode {lock:?} is not supported by this window system");
        }
        if lock == CursorLock::Locked {
            self.center_cursor();
        }
    }

    fn center_cursor(&self) {
        let Some(w) = self.window.as_ref() else { return };
        if self.width > 1 && self.height > 1 {
            let cx = (self.width / 2) as f64;
            let cy = (self.height / 2) as f64;
            let _ = w.set_cursor_position(PhysicalPosition::new(cx, cy));
        }
    }

    fn translate_input(&mut self, event: &WindowEvent) {
        match event {
            WindowEvent::KeyboardInput { event: k, .. } => {
                let down = k.state == ElementState::Pressed;
                if let PhysicalKey::Code(code) = k.physical_key
                    && let Some(key) = keys::Key::from_keycode(code)
                {
                    let mut st = input::input();
                    st.on_event(&InputEvent::Key { key, down });
                    if let Some(generic) = key.generic_modifier()
                        && let Some((l, r)) = generic.modifier_sides()
                    {
                        // Keep the generic modifier down while either side is held.
                        let any = st.is_key_down(l) || st.is_key_down(r);
                        st.on_event(&InputEvent::Key { key: generic, down: any });
                    }
                }
                if down && let Some(text) = &k.text {
                    let mut st = input::input();
                    if keys::types_text(st.is_key_down(keys::Key::Control), st.is_key_down(keys::Key::Alt)) {
                        for c in text.chars() {
                            st.on_event(&InputEvent::Char(c));
                        }
                    }
                }
            }
            WindowEvent::Ime(Ime::Commit(text)) => {
                let mut st = input::input();
                for c in text.chars() {
                    st.on_event(&InputEvent::Char(c));
                }
            }
            WindowEvent::MouseInput { state, button, .. } => {
                let b = match button {
                    MouseButton::Left => 0,
                    MouseButton::Right => 1,
                    MouseButton::Middle => 2,
                    MouseButton::Back => 3,
                    MouseButton::Forward => 4,
                    MouseButton::Other(_) => return,
                };
                feed(InputEvent::MouseButton { button: b, down: *state == ElementState::Pressed });
            }
            WindowEvent::CursorMoved { position: PhysicalPosition { x, y }, .. } => {
                self.cursor_pos = Vec2::new(*x as f32, *y as f32);
                if self.lock == CursorLock::Locked {
                    if self.focused && self.width > 1 && self.height > 1 {
                        let cx = (self.width / 2) as f32;
                        let cy = (self.height / 2) as f32;
                        if (self.cursor_pos.x - cx).abs() > 1.0 || (self.cursor_pos.y - cy).abs() > 1.0 {
                            self.center_cursor();
                        }
                    }
                } else {
                    feed(InputEvent::MouseMove(self.cursor_pos));
                }
            }
            WindowEvent::MouseWheel { delta, .. } => {
                let notches = match delta {
                    MouseScrollDelta::LineDelta(_, y) => *y,
                    // 120 units per notch on Windows; touchpads report pixels.
                    MouseScrollDelta::PixelDelta(p) => p.y as f32 / 120.0,
                };
                feed(InputEvent::Wheel(notches));
            }
            WindowEvent::Touch(t) => {
                let pressure = t.force.map_or(1.0, |f| f.normalized() as f32);
                feed(InputEvent::Pointer(PointerSample {
                    kind: PointerKind::Touch,
                    id: t.id as i32,
                    position: Vec2::new(t.location.x as f32, t.location.y as f32),
                    contact: matches!(t.phase, TouchPhase::Started | TouchPhase::Moved),
                    in_range: !matches!(t.phase, TouchPhase::Ended | TouchPhase::Cancelled),
                    canceled: t.phase == TouchPhase::Cancelled,
                    pressure,
                    ..Default::default()
                }));
            }
            _ => {}
        }
    }
}

#[cfg(windows)]
mod clipboard {
    use std::ffi::OsString;
    use std::os::windows::ffi::{OsStrExt, OsStringExt};

    use windows_sys::Win32::Foundation::GlobalFree;
    use windows_sys::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, GetClipboardData, OpenClipboard, SetClipboardData,
    };
    use windows_sys::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};

    const CF_UNICODETEXT: u32 = 13;

    fn open_clipboard_retry() -> bool {
        for attempt in 0..4 {
            // SAFETY: null HWND associates the clipboard with the current task.
            if unsafe { OpenClipboard(std::ptr::null_mut()) } != 0 {
                return true;
            }
            if attempt < 3 {
                std::thread::yield_now();
            }
        }
        false
    }

    pub fn get_text() -> String {
        if !open_clipboard_retry() {
            return String::new();
        }
        let mut out = String::new();
        // SAFETY: clipboard is open; `GetClipboardData(CF_UNICODETEXT)` returns an HGLOBAL holding NUL-terminated UTF-16.
        unsafe {
            let h = GetClipboardData(CF_UNICODETEXT);
            if !h.is_null() {
                let ptr = GlobalLock(h).cast::<u16>();
                if !ptr.is_null() {
                    let mut len = 0usize;
                    while *ptr.add(len) != 0 {
                        len += 1;
                    }
                    let slice = std::slice::from_raw_parts(ptr, len);
                    out = OsString::from_wide(slice).to_string_lossy().into_owned();
                    GlobalUnlock(h);
                }
            }
            CloseClipboard();
        }
        out
    }

    pub fn set_text(text: &str) {
        let wide: Vec<u16> = std::ffi::OsStr::new(text).encode_wide().chain(std::iter::once(0)).collect();
        let bytes = wide.len() * size_of::<u16>();
        // SAFETY: allocate moveable global memory, copy NUL-terminated UTF-16, and hand ownership to the clipboard.
        unsafe {
            let h = GlobalAlloc(GMEM_MOVEABLE, bytes);
            if h.is_null() {
                return;
            }
            let ptr = GlobalLock(h).cast::<u16>();
            if ptr.is_null() {
                GlobalFree(h);
                return;
            }
            std::ptr::copy_nonoverlapping(wide.as_ptr(), ptr, wide.len());
            GlobalUnlock(h);
            if !open_clipboard_retry() {
                GlobalFree(h);
                return;
            }
            EmptyClipboard();
            if SetClipboardData(CF_UNICODETEXT, h).is_null() {
                GlobalFree(h);
            }
            CloseClipboard();
        }
    }
}

#[cfg(not(windows))]
mod clipboard {
    use std::sync::{LazyLock, Mutex};

    /// The clipboard handle lives for the whole process: arboard's X11 backend stops serving the selection when
    /// its last handle is dropped, and a session without a clipboard manager (bare Wayland + XWayland) loses the
    /// copied data at once. One shared handle keeps the server alive; a failed init is retried on the next call.
    static CLIPBOARD: LazyLock<Mutex<Option<arboard::Clipboard>>> = LazyLock::new(|| Mutex::new(None));

    fn with_clipboard<T>(f: impl FnOnce(&mut arboard::Clipboard) -> T) -> Option<T> {
        let mut cb = CLIPBOARD.lock().unwrap_or_else(|e| e.into_inner());
        if cb.is_none() {
            *cb = arboard::Clipboard::new().ok();
        }
        cb.as_mut().map(f)
    }

    pub fn get_text() -> String {
        with_clipboard(|c| c.get_text().unwrap_or_default()).unwrap_or_default()
    }

    pub fn set_text(text: &str) {
        with_clipboard(|c| {
            let _ = c.set_text(text);
        });
    }
}

/// Text on the system clipboard. Empty when there is none.
pub fn clipboard_text() -> String {
    clipboard::get_text()
}

pub fn set_clipboard_text(text: &str) {
    clipboard::set_text(text);
}
