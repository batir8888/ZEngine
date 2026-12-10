//! Native window (winit) with the C++ engine's pump-style API: create, then call
//! [`Window::pump_messages`] once per frame.

use std::path::PathBuf;
use std::sync::{Arc, LazyLock, Mutex};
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
    resized: bool,
    closed: bool,
    minimized: bool,
    input_count: u64,
    dropped: Vec<PathBuf>,
    drop_point: Vec2,
    cursor_pos: Vec2,
    lock: CursorLock,
    hook: Option<MessageHook>,
}

pub struct Window {
    event_loop: EventLoop<()>,
    state: State,
}

impl Window {
    /// Creates the window and pumps until it exists.
    pub fn create(title: &str, width: u32, height: u32, visible: bool) -> Result<Window, WindowError> {
        let event_loop = new_event_loop().map_err(WindowError::EventLoop)?;
        let attrs = NativeWindow::default_attributes()
            .with_title(title)
            .with_inner_size(PhysicalSize::new(width, height))
            .with_visible(visible);
        let attrs = with_program_icon(attrs);
        let mut w = Window {
            event_loop,
            state: State {
                attrs: Some(attrs),
                create_error: None,
                window: None,
                width,
                height,
                resized: false,
                closed: false,
                minimized: false,
                input_count: 0,
                dropped: Vec::new(),
                drop_point: Vec2::default(),
                cursor_pos: Vec2::default(),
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
        self.native().set_fullscreen(on.then_some(Fullscreen::Borderless(None)));
    }
    pub fn is_fullscreen(&self) -> bool {
        self.native().fullscreen().is_some()
    }
    /// Device pixels per point of the monitor the window is on (the system display scale: 1.5 at 150 %).
    pub fn scale_factor(&self) -> f32 {
        self.native().scale_factor() as f32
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
        let w = self.native();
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
            input::input().forget_mouse();
        }
        self.state.lock = lock;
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
                    w.set_ime_allowed(true);
                    self.window = Some(Arc::new(w));
                }
                Err(e) => self.create_error = Some(e.to_string()),
            }
        }
    }

    fn device_event(&mut self, _: &ActiveEventLoop, _: DeviceId, event: DeviceEvent) {
        if let DeviceEvent::MouseMotion { delta: (dx, dy) } = event
            && self.lock == CursorLock::Locked
        {
            self.input_count += 1;
            feed(InputEvent::RawMotion(Vec2::new(dx as f32, dy as f32)));
        }
    }

    fn window_event(&mut self, _: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        use WindowEvent as E;
        if matches!(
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
        ) {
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
            E::Focused(false) => feed(InputEvent::FocusLost),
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
    fn translate_input(&mut self, event: &WindowEvent) {
        match event {
            WindowEvent::KeyboardInput { event: k, .. } => {
                let down = k.state == ElementState::Pressed;
                if let PhysicalKey::Code(code) = k.physical_key
                    && let Some(vk) = keys::vk_from_keycode(code)
                {
                    let mut st = input::input();
                    st.on_event(&InputEvent::Key { vk, down });
                    if let Some(generic) = keys::generic_modifier(vk) {
                        // Win32 keeps the generic modifier down while either side is.
                        let (l, r) = match generic {
                            keys::VK_SHIFT => (keys::VK_LSHIFT, keys::VK_RSHIFT),
                            keys::VK_CONTROL => (keys::VK_LCONTROL, keys::VK_RCONTROL),
                            _ => (keys::VK_LMENU, keys::VK_RMENU),
                        };
                        let any = st.key_down(l as i32) || st.key_down(r as i32);
                        st.on_event(&InputEvent::Key { vk: generic, down: any });
                    }
                }
                if down && let Some(text) = &k.text {
                    let mut st = input::input();
                    if keys::types_text(st.key_down(keys::VK_CONTROL as i32), st.key_down(keys::VK_MENU as i32)) {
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
                if self.lock != CursorLock::Locked {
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

/// Text on the system clipboard. Empty when there is none.
pub fn clipboard_text() -> String {
    with_clipboard(|c| c.get_text().unwrap_or_default()).unwrap_or_default()
}

pub fn set_clipboard_text(text: &str) {
    with_clipboard(|c| {
        let _ = c.set_text(text);
    });
}
