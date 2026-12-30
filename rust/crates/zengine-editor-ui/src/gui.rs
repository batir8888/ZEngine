//! The window layer under the editor's UI Toolkit panels (C++ `Gui.h` / `Gui.cpp`).
//!
//! The editor is drawn as UI Toolkit panels; this layer gives them a place on screen. It keeps a list of windows
//! (rectangles in z-order that code fills every frame between [`begin`] and [`end`]), routes window input to them
//! (hover, focus, mouse capture, keys, text, wheel, cursor shapes), tracks one pressed item at a time, carries drag &
//! drop payloads between panels and turns the windows' triangle lists into one UI draw for the renderer. The API is
//! immediate-mode: windows that are not begun in a frame are not shown.
//!
//! The state is per thread (the C++ context was a process-wide static): every editor runs its UI on one thread, and
//! tests get a fresh layer per test thread. Windows are addressed by [`WindowId`] handles (C++ `Window*`).

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;

use zengine_assets::Texture;
use zengine_math::{Color, Vec2};
use zengine_render::resources::View;
use zengine_render::{Renderer, UiBatch, UiDrawData, UiVertex, UiView};

/// 32-bit colours (RGBA, R in the low byte).
pub type Col32 = u32;

pub const fn rgba(r: u32, g: u32, b: u32, a: u32) -> Col32 {
    r | (g << 8) | (b << 16) | (a << 24)
}
pub const fn rgb(r: u32, g: u32, b: u32) -> Col32 {
    rgba(r, g, b, 255)
}
pub const WHITE: Col32 = 0xFFFF_FFFF;

pub fn to_color(c: Col32) -> Color {
    Color::rgba(
        (c & 0xFF) as f32 / 255.0,
        ((c >> 8) & 0xFF) as f32 / 255.0,
        ((c >> 16) & 0xFF) as f32 / 255.0,
        ((c >> 24) & 0xFF) as f32 / 255.0,
    )
}
pub fn from_color(c: Color) -> Col32 {
    let b = |v: f32| (v * 255.0 + 0.5).clamp(0.0, 255.0) as u32;
    rgba(b(c.r), b(c.g), b(c.b), b(c.a))
}

/// Keys (Win32 virtual-key codes, as `zengine_platform` reports them on every platform).
pub mod key {
    pub const NONE: i32 = 0;
    pub const BACKSPACE: i32 = 0x08;
    pub const TAB: i32 = 0x09;
    pub const ENTER: i32 = 0x0D;
    pub const SHIFT: i32 = 0x10;
    pub const CONTROL: i32 = 0x11;
    pub const ALT: i32 = 0x12;
    pub const ESCAPE: i32 = 0x1B;
    pub const SPACE: i32 = 0x20;
    pub const PAGE_UP: i32 = 0x21;
    pub const PAGE_DOWN: i32 = 0x22;
    pub const END: i32 = 0x23;
    pub const HOME: i32 = 0x24;
    pub const LEFT: i32 = 0x25;
    pub const UP: i32 = 0x26;
    pub const RIGHT: i32 = 0x27;
    pub const DOWN: i32 = 0x28;
    pub const INSERT: i32 = 0x2D;
    pub const DELETE: i32 = 0x2E;
    pub const K0: i32 = 0x30;
    pub const A: i32 = 0x41;
    pub const F1: i32 = 0x70;
    pub const LSHIFT: i32 = 0xA0;
    pub const RSHIFT: i32 = 0xA1;
    pub const LCONTROL: i32 = 0xA2;
    pub const RCONTROL: i32 = 0xA3;
    pub const LMENU: i32 = 0xA4;
    pub const RMENU: i32 = 0xA5;
    pub const MINUS: i32 = 0xBD;
    pub const EQUAL: i32 = 0xBB;
    pub const COMMA: i32 = 0xBC;
    pub const PERIOD: i32 = 0xBE;
    pub const SLASH: i32 = 0xBF;
    pub const SEMICOLON: i32 = 0xBA;
    pub const APOSTROPHE: i32 = 0xDE;
    pub const BACKSLASH: i32 = 0xDC;
    pub const GRAVE: i32 = 0xC0;
    pub const LEFT_BRACKET: i32 = 0xDB;
    pub const RIGHT_BRACKET: i32 = 0xDD;
    pub const COUNT: i32 = 256;
}

pub fn letter(c: char) -> i32 {
    key::A + (c.to_ascii_uppercase() as i32 - 'A' as i32)
}
pub fn digit(d: i32) -> i32 {
    key::K0 + d
}
/// F1..F12.
pub fn function(n: i32) -> i32 {
    key::F1 + n - 1
}

/// Display name of a key ("A", "F5", "LeftArrow"); empty for unknown keys.
pub fn key_name(k: i32) -> String {
    if (key::A..=key::A + 25).contains(&k) {
        return ((b'A' + (k - key::A) as u8) as char).to_string();
    }
    if (key::K0..=key::K0 + 9).contains(&k) {
        return ((b'0' + (k - key::K0) as u8) as char).to_string();
    }
    if (key::F1..=key::F1 + 11).contains(&k) {
        return format!("F{}", k - key::F1 + 1);
    }
    match k {
        key::BACKSPACE => "Backspace",
        key::TAB => "Tab",
        key::ENTER => "Enter",
        key::ESCAPE => "Escape",
        key::SPACE => "Space",
        key::PAGE_UP => "PageUp",
        key::PAGE_DOWN => "PageDown",
        key::END => "End",
        key::HOME => "Home",
        key::LEFT => "LeftArrow",
        key::UP => "UpArrow",
        key::RIGHT => "RightArrow",
        key::DOWN => "DownArrow",
        key::INSERT => "Insert",
        key::DELETE => "Delete",
        key::MINUS => "Minus",
        key::EQUAL => "Equal",
        key::COMMA => "Comma",
        key::PERIOD => "Period",
        key::SLASH => "Slash",
        key::SEMICOLON => "Semicolon",
        key::APOSTROPHE => "Apostrophe",
        key::BACKSLASH => "Backslash",
        key::GRAVE => "GraveAccent",
        key::LEFT_BRACKET => "LeftBracket",
        key::RIGHT_BRACKET => "RightBracket",
        _ => "",
    }
    .to_string()
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Cursor {
    #[default]
    Arrow,
    Text,
    ResizeEW,
    ResizeNS,
    ResizeNWSE,
    ResizeNESW,
    ResizeAll,
    Hand,
    NotAllowed,
}

/// Per-frame input state (C++ `gui::IO`).
#[derive(Clone, Debug)]
pub struct Io {
    pub display_size: Vec2,
    pub delta_time: f32,
    pub mouse_pos: Vec2,
    pub mouse_delta: Vec2,
    pub mouse_down: [bool; 3],
    /// 1 click, 2 double click, ... (on the frame of the click).
    pub mouse_clicked_count: [i32; 3],
    pub mouse_wheel: f32,
    pub mouse_wheel_h: f32,
    pub key_ctrl: bool,
    pub key_shift: bool,
    pub key_alt: bool,
    /// Text typed this frame (taken by the focused text field).
    pub input_chars: Vec<u32>,
    /// A text field has the keyboard (set during the frame, read by shortcuts).
    pub want_text_input: bool,
}

impl Default for Io {
    fn default() -> Self {
        Self {
            display_size: Vec2::default(),
            delta_time: 1.0 / 60.0,
            mouse_pos: Vec2::new(-1e6, -1e6),
            mouse_delta: Vec2::default(),
            mouse_down: [false; 3],
            mouse_clicked_count: [0; 3],
            mouse_wheel: 0.0,
            mouse_wheel_h: 0.0,
            key_ctrl: false,
            key_shift: false,
            key_alt: false,
            input_chars: Vec::new(),
            want_text_input: false,
        }
    }
}

/// Window flags.
pub mod flags {
    pub const NONE: i32 = 0;
    /// Never hovered, never focused (overlays, tooltips).
    pub const NO_INPUTS: i32 = 1 << 0;
    /// Focusing does not raise it (backgrounds, docked windows).
    pub const NO_BRING_TO_FRONT_ON_FOCUS: i32 = 1 << 1;
    pub const NO_FOCUS_ON_APPEARING: i32 = 1 << 2;
    /// Windows below it and non-topmost windows get no input.
    pub const MODAL: i32 = 1 << 3;
    /// Drawn above every other window (popups, tooltips).
    pub const TOPMOST: i32 = 1 << 4;
    /// Laid out but not shown (inactive tabs).
    pub const HIDDEN: i32 = 1 << 5;
}

/// A window of the layer (C++ `gui::Window*`). Handles stay valid for the life of the layer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct WindowId(pub u32);

/// The client rectangle of the main window, and its work area (without the title bar and the status bar).
#[derive(Clone, Copy, Debug, Default)]
pub struct Viewport {
    pub pos: Vec2,
    pub size: Vec2,
    pub work_pos: Vec2,
    pub work_size: Vec2,
}

impl Viewport {
    pub fn center(&self) -> Vec2 {
        Vec2::new(self.pos.x + self.size.x * 0.5, self.pos.y + self.size.y * 0.5)
    }
}

/// One pressed item at a time keeps the mouse until release.
#[derive(Clone, Copy, Debug, Default)]
pub struct ItemState {
    pub hovered: bool,
    pub active: bool,
    pub activated: bool,
    pub deactivated: bool,
}

/// A vertex in screen pixels (UI units).
#[derive(Clone, Copy, Debug, Default)]
pub struct Vertex {
    pub x: f32,
    pub y: f32,
    pub u: f32,
    pub v: f32,
    pub col: Col32,
}

/// Drag & drop between panels: "ZENGINE_ASSET" (path, NUL-terminated), "ZENGINE_GO" (ObjectId, little endian),
/// "SG_PROPERTY" (name).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Payload {
    pub ty: String,
    pub data: Vec<u8>,
    pub label: String,
}

impl Payload {
    pub fn asset(path: &str) -> Self {
        let mut data = path.as_bytes().to_vec();
        data.push(0);
        Self { ty: "ZENGINE_ASSET".into(), data, label: path.rsplit('/').next().unwrap_or(path).to_string() }
    }
    pub fn object(id: zengine_core::ObjectId, label: &str) -> Self {
        Self { ty: "ZENGINE_GO".into(), data: id.to_le_bytes().to_vec(), label: label.to_string() }
    }
    /// The NUL-terminated text of an asset / property payload.
    pub fn text(&self) -> String {
        let bytes = self.data.split_once(|&b| b == 0).map_or(self.data.as_slice(), |(bytes, _)| bytes);
        String::from_utf8_lossy(bytes).into_owned()
    }
    /// The object of a "ZENGINE_GO" payload.
    pub fn object_id(&self) -> Option<zengine_core::ObjectId> {
        (self.ty == "ZENGINE_GO" && self.data.len() >= 4)
            .then(|| u32::from_le_bytes([self.data[0], self.data[1], self.data[2], self.data[3]]))
    }
}

// ------------------------------------------------------------------ context

struct Batch {
    texture: Option<Arc<Texture>>,
    view: Option<View>,
    first: u32,
    count: u32,
    clip: [f32; 4],
}

struct Win {
    handle: u32,
    id: String,
    name: String,
    flags: i32,
    pos: Vec2,
    size: Vec2,
    last_frame: i32,
    cursor: Vec2,
    cursor_max_y: f32,
    vertices: Vec<UiVertex>,
    indices: Vec<u32>,
    batches: Vec<Batch>,
    clip_stack: Vec<[f32; 4]>,
    /// The window that was current when this one began (focus follows the root).
    parent: Option<u32>,
}

#[derive(Clone, Copy)]
enum Ev {
    MousePos(f32, f32),
    MouseButton(usize, bool),
    Wheel(f32, f32),
    Key(i32, bool),
    Char(u32),
    Focus(bool),
}

struct Context {
    io: Io,
    /// Display order, back to front.
    windows: Vec<Win>,
    by_id: HashMap<String, u32>,
    next_handle: u32,
    stack: Vec<u32>,
    hovered: Option<u32>,
    focused: Option<u32>,
    foreground: Option<u32>,
    frame: i32,
    time: f64,
    next_pos: Option<Vec2>,
    next_size: Option<Vec2>,
    next_focus: bool,
    key_down: [bool; 256],
    key_prev_down: [bool; 256],
    key_down_duration: [f32; 256],
    mouse_prev_down: [bool; 3],
    mouse_clicked: [bool; 3],
    mouse_released: [bool; 3],
    mouse_clicked_pos: [Vec2; 3],
    mouse_clicked_time: [f64; 3],
    mouse_click_count: [i32; 3],
    prev_mouse: Vec2,
    raw_mouse: Vec2,
    ui_scale: f32,
    pixel_ratio: Vec2,
    queue: Vec<Ev>,
    active_id: String,
    active_seen: bool,
    payload: Payload,
    dragging: bool,
    dropped: bool,
    drop_frame: i32,
    cursor: Cursor,
    app_focused: bool,
    inset_top: f32,
    inset_bottom: f32,
    mouse_captured: bool,
    /// The cursor is moved there (logical screen position) at the end of the frame ([`warp_mouse`]).
    pending_warp: Option<Vec2>,
}

impl Default for Context {
    fn default() -> Self {
        Self {
            io: Io::default(),
            windows: Vec::new(),
            by_id: HashMap::new(),
            next_handle: 1,
            stack: Vec::new(),
            hovered: None,
            focused: None,
            foreground: None,
            frame: 0,
            time: 0.0,
            next_pos: None,
            next_size: None,
            next_focus: false,
            key_down: [false; 256],
            key_prev_down: [false; 256],
            key_down_duration: [-1.0; 256],
            mouse_prev_down: [false; 3],
            mouse_clicked: [false; 3],
            mouse_released: [false; 3],
            mouse_clicked_pos: [Vec2::default(); 3],
            mouse_clicked_time: [-10.0; 3],
            mouse_click_count: [0; 3],
            prev_mouse: Vec2::new(-1e6, -1e6),
            raw_mouse: Vec2::new(-1e6, -1e6),
            ui_scale: 1.0,
            pixel_ratio: Vec2::new(1.0, 1.0),
            queue: Vec::new(),
            active_id: String::new(),
            active_seen: false,
            payload: Payload::default(),
            dragging: false,
            dropped: false,
            drop_frame: -1,
            cursor: Cursor::Arrow,
            app_focused: true,
            inset_top: 0.0,
            inset_bottom: 0.0,
            mouse_captured: false,
            pending_warp: None,
        }
    }
}

thread_local! {
    static CTX: RefCell<Context> = RefCell::new(Context::default());
}

fn with<R>(f: impl FnOnce(&mut Context) -> R) -> R {
    CTX.with(|c| f(&mut c.borrow_mut()))
}

/// Resets the layer (tests; an editor that reopens its window).
pub fn reset() {
    with(|c| *c = Context::default());
}

/// Drops the GPU views the windows still hold from their last frame (render targets shown in panels). Call before
/// the renderer goes away: this state is a thread-local, and thread-locals are destroyed inside process exit, where
/// the last reference to the GPU device must not end up (the Vulkan driver may already be unloading).
pub fn release_gpu_resources() {
    with(|c| {
        for w in &mut c.windows {
            for b in &mut w.batches {
                b.view = None;
            }
        }
    });
}

fn id_of(name: &str) -> String {
    match name.find("###") {
        Some(p) => name[p..].to_string(),
        None => name.to_string(),
    }
}

fn inside(p: Vec2, pos: Vec2, size: Vec2) -> bool {
    p.x >= pos.x && p.y >= pos.y && p.x < pos.x + size.x && p.y < pos.y + size.y
}

impl Context {
    fn index(&self, h: u32) -> Option<usize> {
        self.windows.iter().position(|w| w.handle == h)
    }
    fn win(&self, h: u32) -> Option<&Win> {
        self.windows.iter().find(|w| w.handle == h)
    }
    fn win_mut(&mut self, h: u32) -> Option<&mut Win> {
        self.windows.iter_mut().find(|w| w.handle == h)
    }
    fn parent_of(&self, h: u32) -> Option<u32> {
        self.win(h).and_then(|w| w.parent)
    }
    fn root(&self, mut h: u32) -> u32 {
        while let Some(p) = self.parent_of(h) {
            h = p;
        }
        h
    }
    fn current(&self) -> Option<u32> {
        self.stack.last().copied()
    }
    fn mouse_clicked_any(&self) -> bool {
        self.mouse_clicked.iter().any(|&b| b)
    }
    fn focus(&mut self, h: Option<u32>) {
        if let Some(h) = h
            && self.win(h).is_some_and(|w| w.flags & flags::NO_INPUTS != 0)
        {
            return;
        }
        self.focused = h;
        if let Some(h) = h
            && self.win(h).is_some_and(|w| w.flags & flags::NO_BRING_TO_FRONT_ON_FOCUS == 0)
        {
            self.bring_to_front(h);
        }
    }
    fn bring_to_front(&mut self, h: u32) {
        if let Some(i) = self.index(h)
            && i + 1 != self.windows.len()
        {
            let w = self.windows.remove(i);
            self.windows.push(w);
        }
    }
    fn is_focused(&self, w: u32) -> bool {
        if !self.app_focused {
            return false;
        }
        let mut f = self.focused;
        while let Some(h) = f {
            if h == w {
                return true;
            }
            f = self.parent_of(h);
        }
        false
    }
    fn is_mouse_down(&self, b: usize) -> bool {
        b < 3 && self.io.mouse_down[b]
    }
    fn draw_target(&self) -> Option<u32> {
        if self.foreground.is_some() && self.stack.is_empty() {
            return self.foreground;
        }
        self.current()
    }
}

// ------------------------------------------------------------------ input events

pub fn io() -> Io {
    with(|c| c.io.clone())
}
pub fn with_io<R>(f: impl FnOnce(&mut Io) -> R) -> R {
    with(|c| f(&mut c.io))
}
pub fn mouse_pos() -> Vec2 {
    with(|c| c.io.mouse_pos)
}
pub fn delta_time() -> f32 {
    with(|c| c.io.delta_time)
}
pub fn display_size() -> Vec2 {
    with(|c| c.io.display_size)
}
pub fn want_text_input() -> bool {
    with(|c| c.io.want_text_input)
}

pub fn add_mouse_pos_event(x: f32, y: f32) {
    with(|c| c.queue.push(Ev::MousePos(x, y)));
}
pub fn add_mouse_button_event(button: i32, down: bool) {
    if (0..3).contains(&button) {
        with(|c| c.queue.push(Ev::MouseButton(button as usize, down)));
    }
}
pub fn add_mouse_wheel_event(wheel_h: f32, wheel: f32) {
    with(|c| c.queue.push(Ev::Wheel(wheel_h, wheel)));
}
pub fn add_key_event(k: i32, down: bool) {
    with(|c| c.queue.push(Ev::Key(k, down)));
}
pub fn add_input_character(ch: u32) {
    with(|c| c.queue.push(Ev::Char(ch)));
}
pub fn add_focus_event(focused: bool) {
    with(|c| c.queue.push(Ev::Focus(focused)));
}

/// Feeds a window event to the layer (the window's message hook; C++ `ProcessMessage`). Never consumes it.
pub fn process_event(
    window: &zengine_platform::window::NativeWindow,
    event: &zengine_platform::winit::event::WindowEvent,
) -> bool {
    use zengine_platform::winit::event::{ElementState, MouseButton, MouseScrollDelta, WindowEvent as E};
    use zengine_platform::winit::keyboard::PhysicalKey;
    match event {
        E::CursorMoved { position, .. } => add_mouse_pos_event(position.x as f32, position.y as f32),
        E::CursorLeft { .. } => add_mouse_pos_event(-1e6, -1e6),
        E::MouseInput { state, button, .. } => {
            let b = match button {
                MouseButton::Left => 0,
                MouseButton::Right => 1,
                MouseButton::Middle => 2,
                _ => return false,
            };
            let down = *state == ElementState::Pressed;
            // Keep the mouse while a button is held, so drags continue outside the window.
            let captured = with(|c| c.mouse_captured);
            if down && !captured {
                with(|c| c.mouse_captured = true);
            }
            add_mouse_button_event(b, down);
            if !down && with(|c| c.mouse_captured && !c.queue_buttons_down()) {
                with(|c| c.mouse_captured = false);
            }
        }
        E::MouseWheel { delta, .. } => {
            let (h, v) = match delta {
                MouseScrollDelta::LineDelta(x, y) => (*x, *y),
                MouseScrollDelta::PixelDelta(p) => (p.x as f32 / 120.0, p.y as f32 / 120.0),
            };
            add_mouse_wheel_event(h, v);
        }
        E::KeyboardInput { event: k, .. } => {
            let down = k.state == ElementState::Pressed;
            if let PhysicalKey::Code(code) = k.physical_key
                && let Some(vk) = zengine_platform::keys::vk_from_keycode(code)
            {
                let vk = vk as i32;
                add_key_event(vk, down);
                // Win32 keeps the generic modifier down while either side is.
                if let Some(generic) = zengine_platform::keys::generic_modifier(vk as u8) {
                    let generic = generic as i32;
                    let (l, r) = match generic {
                        key::SHIFT => (key::LSHIFT, key::RSHIFT),
                        key::CONTROL => (key::LCONTROL, key::RCONTROL),
                        _ => (key::LMENU, key::RMENU),
                    };
                    let any = with(|c| c.queued_key_state(l)) || with(|c| c.queued_key_state(r));
                    add_key_event(generic, any);
                }
            }
            let (ctrl, alt) = with(|c| (c.queued_key_state(key::CONTROL), c.queued_key_state(key::ALT)));
            if down
                && let Some(text) = &k.text
                && zengine_platform::keys::types_text(ctrl, alt)
            {
                for ch in text.chars() {
                    if ch as u32 >= 32 && ch as u32 != 127 {
                        add_input_character(ch as u32);
                    }
                }
            }
        }
        E::Ime(zengine_platform::winit::event::Ime::Commit(text)) => {
            for ch in text.chars() {
                add_input_character(ch as u32);
            }
        }
        E::Focused(f) => add_focus_event(*f),
        _ => {}
    }
    apply_cursor(window);
    false
}

/// Moves the OS cursor to a logical screen position at the end of the frame (endless drags: the Scene view camera
/// wraps the cursor around the view's edges). The next frame's mouse delta does not see the jump.
pub fn warp_mouse(p: Vec2) {
    with(|c| c.pending_warp = Some(p));
}

/// Applies a [`warp_mouse`] request to the window.
pub fn apply_mouse_warp(window: &zengine_platform::window::NativeWindow) {
    let Some((p, phys)) =
        with(|c| c.pending_warp.take().map(|p| (p, Vec2::new(p.x * c.pixel_ratio.x, p.y * c.pixel_ratio.y))))
    else {
        return;
    };
    let at = zengine_platform::winit::dpi::PhysicalPosition::new(phys.x as f64, phys.y as f64);
    if window.set_cursor_position(at).is_ok() {
        with(|c| {
            c.raw_mouse = phys;
            c.prev_mouse = p;
            c.io.mouse_pos = p;
        });
    }
}

/// Shows the cursor shape asked for by the frame (C++ WM_SETCURSOR).
pub fn apply_cursor(window: &zengine_platform::window::NativeWindow) {
    use zengine_platform::winit::window::CursorIcon;
    let icon = match current_cursor() {
        Cursor::Arrow => CursorIcon::Default,
        Cursor::Text => CursorIcon::Text,
        Cursor::ResizeEW => CursorIcon::EwResize,
        Cursor::ResizeNS => CursorIcon::NsResize,
        Cursor::ResizeNWSE => CursorIcon::NwseResize,
        Cursor::ResizeNESW => CursorIcon::NeswResize,
        Cursor::ResizeAll => CursorIcon::Move,
        Cursor::Hand => CursorIcon::Pointer,
        Cursor::NotAllowed => CursorIcon::NotAllowed,
    };
    window.set_cursor(icon);
}

impl Context {
    /// A key's state after the queued events (left/right modifier tracking).
    fn queued_key_state(&self, k: i32) -> bool {
        let mut down = (0..256).contains(&k) && self.key_down[k as usize];
        for e in &self.queue {
            if let Ev::Key(kk, d) = *e
                && kk == k
            {
                down = d;
            }
        }
        down
    }
    fn queue_buttons_down(&self) -> bool {
        let mut down = self.io.mouse_down;
        for e in &self.queue {
            if let Ev::MouseButton(b, d) = *e {
                down[b] = d;
            }
        }
        down.iter().any(|&d| d)
    }
}

// ------------------------------------------------------------------ frame

/// UI scale: the editor is laid out in units that are `scale` back-buffer pixels each. Takes effect at the next
/// [`new_frame`].
pub fn set_ui_scale(s: f32) {
    with(|c| c.ui_scale = s.clamp(0.5, 4.0));
}
/// Device pixels per UI unit of the current frame.
pub fn ui_scale() -> f32 {
    with(|c| c.pixel_ratio.x)
}
pub fn pixel_ratio() -> Vec2 {
    with(|c| c.pixel_ratio)
}

/// Starts a frame: applies the queued input (mouse buttons one change per frame, so quick clicks are seen) and finds
/// the hovered window. `display` is the back buffer size in device pixels.
pub fn new_frame(delta_time: f32, display: Vec2) {
    let click_focus = with(|c| {
        c.frame += 1;
        c.io.delta_time = if delta_time > 0.0 { delta_time } else { 1.0 / 60.0 };
        let us = c.ui_scale.clamp(0.5, 4.0);
        let units = Vec2::new((display.x / us).round().max(1.0), (display.y / us).round().max(1.0));
        c.pixel_ratio = Vec2::new(display.x / units.x, display.y / units.y);
        c.io.display_size = units;
        c.time += c.io.delta_time as f64;
        c.io.mouse_wheel = 0.0;
        c.io.mouse_wheel_h = 0.0;
        c.io.input_chars.clear();
        c.io.want_text_input = false;
        c.key_prev_down = c.key_down;
        let mut button_changed = [false; 3];
        let mut consumed = 0;
        for (i, e) in c.queue.clone().into_iter().enumerate() {
            match e {
                Ev::MousePos(x, y) => c.raw_mouse = Vec2::new(x, y),
                Ev::MouseButton(b, d) => {
                    if button_changed[b] {
                        break;
                    }
                    c.io.mouse_down[b] = d;
                    button_changed[b] = true;
                }
                Ev::Wheel(h, v) => {
                    c.io.mouse_wheel_h += h;
                    c.io.mouse_wheel += v;
                }
                Ev::Key(k, d) => {
                    if k > 0 && k < key::COUNT {
                        c.key_down[k as usize] = d;
                    }
                }
                Ev::Char(ch) => c.io.input_chars.push(ch),
                Ev::Focus(f) => {
                    c.app_focused = f;
                    if !f {
                        c.key_down = [false; 256];
                    }
                }
            }
            consumed = i + 1;
        }
        c.queue.drain(..consumed);
        c.io.mouse_pos = if c.raw_mouse.x > -1e5 {
            Vec2::new(c.raw_mouse.x / c.pixel_ratio.x, c.raw_mouse.y / c.pixel_ratio.y)
        } else {
            c.raw_mouse
        };
        let kd = |k: i32| c.key_down[k as usize];
        c.io.key_ctrl = kd(key::CONTROL) || kd(key::LCONTROL) || kd(key::RCONTROL);
        c.io.key_shift = kd(key::SHIFT) || kd(key::LSHIFT) || kd(key::RSHIFT);
        c.io.key_alt = kd(key::ALT) || kd(key::LMENU) || kd(key::RMENU);
        let valid_prev = c.prev_mouse.x > -1e5 && c.io.mouse_pos.x > -1e5;
        c.io.mouse_delta = if valid_prev { c.io.mouse_pos - c.prev_mouse } else { Vec2::default() };
        c.prev_mouse = c.io.mouse_pos;
        for b in 0..3 {
            c.mouse_clicked[b] = c.io.mouse_down[b] && !c.mouse_prev_down[b];
            c.mouse_released[b] = !c.io.mouse_down[b] && c.mouse_prev_down[b];
            c.io.mouse_clicked_count[b] = 0;
            if c.mouse_clicked[b] {
                let d = c.io.mouse_pos - c.mouse_clicked_pos[b];
                let again = c.time - c.mouse_clicked_time[b] < 0.30 && d.x * d.x + d.y * d.y < 36.0;
                c.mouse_click_count[b] = if again { c.mouse_click_count[b] + 1 } else { 1 };
                c.mouse_clicked_time[b] = c.time;
                c.mouse_clicked_pos[b] = c.io.mouse_pos;
                c.io.mouse_clicked_count[b] = c.mouse_click_count[b];
            }
            c.mouse_prev_down[b] = c.io.mouse_down[b];
        }
        let dt = c.io.delta_time;
        for k in 0..256 {
            let prev = c.key_down_duration[k];
            c.key_down_duration[k] = if c.key_down[k] { if prev < 0.0 { 0.0 } else { prev + dt } } else { -1.0 };
        }
        // Hovered window: the front-most window of the last frame under the mouse (modal windows block those below).
        c.hovered = None;
        let last = c.frame - 1;
        let modal_at = c.windows.iter().rposition(|w| w.last_frame == last && w.flags & flags::MODAL != 0);
        let mut order: Vec<usize> =
            (0..c.windows.len()).filter(|&i| c.windows[i].flags & flags::TOPMOST == 0).collect();
        order.extend((0..c.windows.len()).filter(|&i| c.windows[i].flags & flags::TOPMOST != 0));
        for &idx in order.iter().rev() {
            let w = &c.windows[idx];
            if w.last_frame != last || w.flags & (flags::NO_INPUTS | flags::HIDDEN) != 0 {
                continue;
            }
            // A modal window blocks every window below it and every non-topmost window.
            if let Some(m) = modal_at
                && (idx < m || w.flags & flags::TOPMOST == 0)
            {
                break;
            }
            if inside(c.io.mouse_pos, w.pos, w.size) {
                c.hovered = Some(w.handle);
                break;
            }
        }
        let click = c.mouse_clicked_any();
        // The pressed item is released with the mouse; a press that is no longer drawn lets go.
        if !c.active_id.is_empty() && !c.active_seen {
            c.active_id.clear();
        }
        c.active_seen = false;
        // Drag & drop: dropped on release, gone the frame after.
        if c.dropped && c.drop_frame < c.frame {
            c.dropped = false;
            c.dragging = false;
            c.payload = Payload::default();
        }
        if c.dragging && !c.io.mouse_down[0] {
            c.dropped = true;
            c.drop_frame = c.frame;
        }
        c.cursor = Cursor::Arrow;
        c.foreground = None;
        (click, modal_at.is_some())
    });
    // A click focuses (and raises) the window under the mouse.
    if click_focus.0 {
        with(|c| {
            if let Some(h) = c.hovered {
                c.focus(Some(h));
            } else if !click_focus.1 {
                c.focused = None;
            }
        });
    }
}

/// Keeps the windows of the previous frame on screen as they were drawn, for a frame drawn over a UI that is not
/// running (the build progress window over the editor), but those whose name starts with `except` (the windows the
/// caller draws again). Call it right after [`new_frame`].
pub fn keep_previous_frame(except: &str) {
    with(|c| {
        let f = c.frame;
        for w in c.windows.iter_mut().filter(|w| w.last_frame == f - 1 && !w.name.starts_with(except)) {
            w.last_frame = f;
        }
    });
}

pub fn get_time() -> f64 {
    with(|c| c.time)
}
/// Advances the editor UI clock without running a full GUI frame (headless daemon mode).
pub fn advance_time(delta_time: f64) {
    if delta_time > 0.0 {
        with(|c| c.time += delta_time);
    }
}
pub fn frame_count() -> i32 {
    with(|c| c.frame)
}

pub fn is_mouse_down(b: i32) -> bool {
    (0..3).contains(&b) && with(|c| c.io.mouse_down[b as usize])
}
pub fn is_mouse_clicked(b: i32) -> bool {
    (0..3).contains(&b) && with(|c| c.mouse_clicked[b as usize])
}
pub fn is_mouse_released(b: i32) -> bool {
    (0..3).contains(&b) && with(|c| c.mouse_released[b as usize])
}
pub fn is_mouse_double_clicked(b: i32) -> bool {
    is_mouse_clicked(b) && with(|c| c.io.mouse_clicked_count[b as usize] == 2)
}
/// The mouse moved `threshold` pixels (default 6) since the button went down.
pub fn is_mouse_dragging(b: i32, threshold: Option<f32>) -> bool {
    if !is_mouse_down(b) {
        return false;
    }
    let t = threshold.unwrap_or(6.0);
    with(|c| {
        let d = c.io.mouse_pos - c.mouse_clicked_pos[b as usize];
        d.x * d.x + d.y * d.y >= t * t
    })
}

pub fn is_key_down(k: i32) -> bool {
    k > 0 && k < key::COUNT && with(|c| c.key_down[k as usize])
}
/// Pressed this frame (with `repeat`: also the auto-repeat of a held key).
pub fn is_key_pressed(k: i32, repeat: bool) -> bool {
    if k <= 0 || k >= key::COUNT {
        return false;
    }
    with(|c| {
        let t = c.key_down_duration[k as usize];
        let dt = c.io.delta_time;
        if t == 0.0 {
            return true;
        }
        if !repeat || t <= 0.0 {
            return false;
        }
        const DELAY: f32 = 0.275;
        const RATE: f32 = 0.05;
        if t < DELAY {
            return false;
        }
        let a = ((t - dt - DELAY) / RATE) as i32;
        let b = ((t - DELAY) / RATE) as i32;
        if t - dt < DELAY { true } else { a != b }
    })
}
pub fn is_key_released(k: i32) -> bool {
    k > 0 && k < key::COUNT && with(|c| c.key_prev_down[k as usize] && !c.key_down[k as usize])
}

pub fn set_mouse_cursor(cur: Cursor) {
    with(|c| c.cursor = cur);
}
pub fn current_cursor() -> Cursor {
    with(|c| c.cursor)
}

thread_local! {
    /// Clipboard used when the system clipboard is unavailable (and by tests).
    static LOCAL_CLIPBOARD: RefCell<Option<String>> = const { RefCell::new(None) };
}

/// Keeps the clipboard inside the process (tests and headless runs).
pub fn use_local_clipboard(on: bool) {
    LOCAL_CLIPBOARD.with(|c| *c.borrow_mut() = on.then(String::new));
}
pub fn set_clipboard_text(text: &str) {
    let local = LOCAL_CLIPBOARD.with(|c| {
        let mut c = c.borrow_mut();
        if let Some(s) = c.as_mut() {
            *s = text.to_string();
            true
        } else {
            false
        }
    });
    if !local {
        zengine_platform::window::set_clipboard_text(text);
    }
}
pub fn clipboard_text() -> String {
    LOCAL_CLIPBOARD.with(|c| c.borrow().clone()).unwrap_or_else(zengine_platform::window::clipboard_text)
}

// ------------------------------------------------------------------ windows

pub fn set_next_window_pos(pos: Vec2) {
    with(|c| c.next_pos = Some(pos));
}
pub fn set_next_window_size(size: Vec2) {
    with(|c| c.next_size = Some(size));
}
pub fn set_next_window_focus() {
    with(|c| c.next_focus = true);
}
/// The size requested for the next window, if any.
pub fn peek_next_window_size() -> Option<Vec2> {
    with(|c| c.next_size)
}

/// Begins a window (created on first use). Returns false when hidden; [`end`] must be called either way.
pub fn begin(name: &str, fl: i32) -> bool {
    with(|c| {
        let id = id_of(name);
        let h = match c.by_id.get(&id) {
            Some(&h) => h,
            None => {
                let h = c.next_handle;
                c.next_handle += 1;
                c.by_id.insert(id.clone(), h);
                c.windows.push(Win {
                    handle: h,
                    id,
                    name: String::new(),
                    flags: fl,
                    pos: Vec2::default(),
                    size: Vec2::default(),
                    last_frame: -10,
                    cursor: Vec2::default(),
                    cursor_max_y: 0.0,
                    vertices: Vec::new(),
                    indices: Vec::new(),
                    batches: Vec::new(),
                    clip_stack: Vec::new(),
                    parent: None,
                });
                if fl & (flags::NO_FOCUS_ON_APPEARING | flags::NO_INPUTS | flags::NO_BRING_TO_FRONT_ON_FOCUS) == 0 {
                    c.focused = Some(h);
                }
                h
            }
        };
        let frame = c.frame;
        let parent = c.current();
        let next_pos = c.next_pos.take();
        let next_size = c.next_size.take();
        let next_focus = std::mem::take(&mut c.next_focus);
        let appearing = {
            let w = c.win_mut(h).expect("window");
            let appearing = w.last_frame < frame - 1;
            w.name = name.to_string();
            w.flags = fl;
            if let Some(p) = next_pos {
                w.pos = p;
            }
            if let Some(s) = next_size {
                w.size = s;
            }
            appearing
        };
        if next_focus {
            c.focus(Some(h));
        }
        if appearing && fl & (flags::NO_FOCUS_ON_APPEARING | flags::NO_INPUTS) == 0 && fl & flags::MODAL != 0 {
            c.focus(Some(h));
        }
        let w = c.win_mut(h).expect("window");
        if w.last_frame != frame {
            w.vertices.clear();
            w.indices.clear();
            w.batches.clear();
        }
        w.last_frame = frame;
        w.parent = parent;
        w.cursor = w.pos;
        w.cursor_max_y = w.pos.y;
        w.clip_stack.clear();
        w.clip_stack.push([w.pos.x, w.pos.y, w.pos.x + w.size.x, w.pos.y + w.size.y]);
        c.stack.push(h);
        fl & flags::HIDDEN == 0
    })
}

pub fn end() {
    with(|c| {
        c.stack.pop();
    });
}

pub fn current_window() -> Option<WindowId> {
    with(|c| c.current().map(WindowId))
}
pub fn find_window_by_name(name: &str) -> Option<WindowId> {
    with(|c| c.by_id.get(&id_of(name)).copied().map(WindowId))
}
/// The full name of a window ("Title###id").
pub fn window_name(w: WindowId) -> String {
    with(|c| c.win(w.0).map(|w| w.name.clone()).unwrap_or_default())
}
pub fn window_pos() -> Vec2 {
    with(|c| c.current().and_then(|h| c.win(h)).map(|w| w.pos).unwrap_or_default())
}
pub fn window_size() -> Vec2 {
    with(|c| c.current().and_then(|h| c.win(h)).map(|w| w.size).unwrap_or_default())
}
pub fn window_pos_of(w: WindowId) -> Vec2 {
    with(|c| c.win(w.0).map(|w| w.pos).unwrap_or_default())
}
pub fn window_size_of(w: WindowId) -> Vec2 {
    with(|c| c.win(w.0).map(|w| w.size).unwrap_or_default())
}
/// The window was begun in this frame (and is not hidden).
pub fn window_visible(w: WindowId) -> bool {
    with(|c| c.win(w.0).is_some_and(|x| x.last_frame == c.frame && x.flags & flags::HIDDEN == 0))
}

/// The current window (or a window begun inside it) has the focus.
pub fn is_window_focused() -> bool {
    with(|c| c.current().is_some_and(|h| c.is_focused(h)))
}
pub fn is_window_focused_id(w: WindowId) -> bool {
    with(|c| c.is_focused(w.0))
}
pub fn focused_window() -> Option<WindowId> {
    with(|c| c.focused.map(WindowId))
}
pub fn hovered_window() -> Option<WindowId> {
    with(|c| c.hovered.map(WindowId))
}
pub fn is_window_hovered() -> bool {
    with(|c| {
        let Some(w) = c.current() else { return false };
        let mut h = c.hovered;
        while let Some(x) = h {
            if x == w {
                return true;
            }
            h = c.parent_of(x);
        }
        false
    })
}
/// The root of a window's parent chain (C++ `Root`).
pub fn root_window(w: WindowId) -> WindowId {
    with(|c| WindowId(c.root(w.0)))
}

pub fn set_window_focus(name: &str) {
    if let Some(w) = find_window_by_name(name) {
        focus_window(Some(w));
    }
}
pub fn focus_window(w: Option<WindowId>) {
    with(|c| c.focus(w.map(|w| w.0)));
}
pub fn bring_window_to_display_front(w: WindowId) {
    with(|c| c.bring_to_front(w.0));
}
pub fn bring_window_to_display_back(w: WindowId) {
    with(|c| {
        if let Some(i) = c.index(w.0)
            && i != 0
        {
            let x = c.windows.remove(i);
            c.windows.insert(0, x);
        }
    });
}
pub fn bring_window_to_display_behind(w: WindowId, above: WindowId) {
    if w == above {
        return;
    }
    with(|c| {
        let Some(i) = c.index(w.0) else { return };
        let x = c.windows.remove(i);
        let at = c.index(above.0).unwrap_or(c.windows.len());
        c.windows.insert(at, x);
    });
}
/// Window handles back to front (tests, debugging).
pub fn display_order() -> Vec<WindowId> {
    with(|c| c.windows.iter().map(|w| WindowId(w.handle)).collect())
}

pub fn main_viewport() -> Viewport {
    with(|c| {
        let size = c.io.display_size;
        Viewport {
            pos: Vec2::default(),
            size,
            work_pos: Vec2::new(0.0, c.inset_top),
            work_size: Vec2::new(size.x, (size.y - c.inset_top - c.inset_bottom).max(0.0)),
        }
    })
}
pub fn set_work_insets(top: f32, bottom: f32) {
    with(|c| {
        c.inset_top = top;
        c.inset_bottom = bottom;
    });
}
pub fn viewport_pos() -> Vec2 {
    Vec2::default()
}
pub fn viewport_size() -> Vec2 {
    with(|c| c.io.display_size)
}

// ------------------------------------------------------------------ layout inside the current window

pub fn cursor_screen_pos() -> Vec2 {
    with(|c| c.current().and_then(|h| c.win(h)).map(|w| w.cursor).unwrap_or_default())
}
pub fn set_cursor_screen_pos(p: Vec2) {
    with(|c| {
        if let Some(h) = c.current()
            && let Some(w) = c.win_mut(h)
        {
            w.cursor = p;
            w.cursor_max_y = w.cursor_max_y.max(p.y);
        }
    });
}
pub fn content_region_avail() -> Vec2 {
    with(|c| {
        let Some(w) = c.current().and_then(|h| c.win(h)) else { return Vec2::default() };
        Vec2::new((w.pos.x + w.size.x - w.cursor.x).max(0.0), (w.pos.y + w.size.y - w.cursor.y).max(0.0))
    })
}
/// Advances the cursor below an item of that size.
pub fn dummy(size: Vec2) {
    with(|c| {
        if let Some(h) = c.current()
            && let Some(w) = c.win_mut(h)
        {
            w.cursor.y += size.y;
            w.cursor.x = w.pos.x;
            w.cursor_max_y = w.cursor_max_y.max(w.cursor.y);
        }
    });
}

// ------------------------------------------------------------------ items

/// An interactive rectangle of the current window. One pressed item at a time keeps the mouse until release.
pub fn item(id: &str, pos: Vec2, size: Vec2) -> ItemState {
    with(|c| {
        let mut s = ItemState::default();
        let w = c.current();
        let is_active = {
            let win_id = w.and_then(|h| c.win(h)).map(|w| w.id.as_str()).unwrap_or("");
            c.active_id.len() == win_id.len() + 1 + id.len()
                && c.active_id.as_bytes().get(win_id.len()) == Some(&b'/')
                && c.active_id.starts_with(win_id)
                && c.active_id.ends_with(id)
        };
        let m = c.io.mouse_pos;
        let mut over = inside(m, pos, size);
        if let Some(win) = w.and_then(|h| c.win(h)) {
            let cl = win.clip_stack.last().copied().unwrap_or([0.0; 4]);
            over = over && m.x >= cl[0] && m.y >= cl[1] && m.x < cl[2] && m.y < cl[3];
        }
        let mut window_hovered = false;
        let mut h = c.hovered;
        while let Some(x) = h {
            if Some(x) == w {
                window_hovered = Some(x) == c.hovered;
                break;
            }
            h = c.parent_of(x);
        }
        s.hovered = over && window_hovered && (c.active_id.is_empty() || is_active);
        if is_active {
            c.active_seen = true;
            if !(c.is_mouse_down(0) || c.is_mouse_down(1) || c.is_mouse_down(2)) {
                c.active_id.clear();
                s.deactivated = true;
            } else {
                s.active = true;
            }
        } else if s.hovered && c.mouse_clicked_any() {
            let key = format!("{}/{}", w.and_then(|h| c.win(h)).map(|w| w.id.as_str()).unwrap_or(""), id);
            c.active_id = key;
            c.active_seen = true;
            s.active = true;
            s.activated = true;
        }
        if let Some(h) = w
            && let Some(win) = c.win_mut(h)
        {
            win.cursor = Vec2::new(pos.x, pos.y + size.y);
            win.cursor_max_y = win.cursor_max_y.max(pos.y + size.y);
        }
        s
    })
}

pub fn is_any_item_active() -> bool {
    with(|c| !c.active_id.is_empty())
}

// ------------------------------------------------------------------ drawing

/// Appends an indexed UI Toolkit draw list directly into the current window in a single borrow (no de-indexing,
/// no intermediate per-batch vertex copies, single vertex slice memcpy).
pub fn add_draw_list_indexed(
    vertices: &[UiVertex],
    indices: &[u32],
    commands: &[zengine_ui::uitk::DrawCommand],
    origin: Vec2,
    mut resolve_view: impl FnMut(&Arc<Texture>) -> Option<View>,
) {
    if vertices.is_empty() || commands.is_empty() {
        return;
    }
    with(|c| {
        let Some(h) = c.draw_target() else { return };
        let Some(w) = c.win_mut(h) else { return };
        let parent_clip = *w.clip_stack.last().expect("clip");
        if parent_clip[2] <= parent_clip[0] || parent_clip[3] <= parent_clip[1] {
            return;
        }
        let base_v = w.vertices.len() as u32;
        w.vertices.extend_from_slice(vertices);
        w.indices.reserve(indices.len());
        for cmd in commands {
            if cmd.index_count == 0 {
                continue;
            }
            let cl = [
                parent_clip[0].max(origin.x + cmd.clip.x),
                parent_clip[1].max(origin.y + cmd.clip.y),
                parent_clip[2].min(origin.x + cmd.clip.right()),
                parent_clip[3].min(origin.y + cmd.clip.bottom()),
            ];
            if cl[2] <= cl[0] || cl[3] <= cl[1] {
                continue;
            }
            let view = cmd.texture.as_ref().and_then(&mut resolve_view);
            let texture = if view.is_some() { None } else { cmd.texture.as_ref() };
            let same_tex = |b: &Batch| match (&b.texture, texture) {
                (None, None) => true,
                (Some(a), Some(b)) => Arc::ptr_eq(a, b),
                _ => false,
            };
            let same_view = |b: &Batch| match (&b.view, view.as_ref()) {
                (None, None) => true,
                (Some(a), Some(b)) => a.id == b.id,
                _ => false,
            };
            let merge = w.batches.last().is_some_and(|b| same_tex(b) && same_view(b) && b.clip == cl);
            if !merge {
                w.batches.push(Batch {
                    texture: texture.cloned(),
                    view,
                    first: w.indices.len() as u32,
                    count: 0,
                    clip: cl,
                });
            }
            let start = cmd.first_index as usize;
            let end = start + cmd.index_count as usize;
            w.indices.extend(indices[start..end].iter().map(|&idx| base_v + idx));
            w.batches.last_mut().expect("batch").count += cmd.index_count;
        }
    });
}

/// A triangle list already in [`UiVertex`] form (zero color pack/unpack, direct memcpy via `extend_from_slice`).
pub fn add_ui_triangles(v: &[UiVertex], texture: Option<&Arc<Texture>>, view: Option<&View>) {
    if v.is_empty() {
        return;
    }
    with(|c| {
        let Some(h) = c.draw_target() else { return };
        let Some(w) = c.win_mut(h) else { return };
        let cl = *w.clip_stack.last().expect("clip");
        if cl[2] <= cl[0] || cl[3] <= cl[1] {
            return;
        }
        let same_tex = |b: &Batch| match (&b.texture, texture) {
            (None, None) => true,
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            _ => false,
        };
        let same_view = |b: &Batch| match (&b.view, view) {
            (None, None) => true,
            (Some(a), Some(b)) => a.id == b.id,
            _ => false,
        };
        let merge = w.batches.last().is_some_and(|b| same_tex(b) && same_view(b) && b.clip == cl);
        if !merge {
            w.batches.push(Batch {
                texture: texture.cloned(),
                view: view.cloned(),
                first: w.indices.len() as u32,
                count: 0,
                clip: cl,
            });
        }
        let base_v = w.vertices.len() as u32;
        w.vertices.extend_from_slice(v);
        w.indices.extend(base_v..base_v + v.len() as u32);
        w.batches.last_mut().expect("batch").count += v.len() as u32;
    });
}

/// A triangle list with one texture (None: solid) or GPU view, clipped to the window's clip rectangle.
pub fn add_triangles(v: &[Vertex], texture: Option<&Arc<Texture>>, view: Option<&View>) {
    if v.is_empty() {
        return;
    }
    with(|c| {
        let Some(h) = c.draw_target() else { return };
        let Some(w) = c.win_mut(h) else { return };
        let cl = *w.clip_stack.last().expect("clip");
        if cl[2] <= cl[0] || cl[3] <= cl[1] {
            return;
        }
        let same_tex = |b: &Batch| match (&b.texture, texture) {
            (None, None) => true,
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            _ => false,
        };
        let same_view = |b: &Batch| match (&b.view, view) {
            (None, None) => true,
            (Some(a), Some(b)) => a.id == b.id,
            _ => false,
        };
        let merge = w.batches.last().is_some_and(|b| same_tex(b) && same_view(b) && b.clip == cl);
        if !merge {
            w.batches.push(Batch {
                texture: texture.cloned(),
                view: view.cloned(),
                first: w.indices.len() as u32,
                count: 0,
                clip: cl,
            });
        }
        let base_v = w.vertices.len() as u32;
        w.vertices.reserve(v.len());
        for x in v {
            let col = to_color(x.col);
            w.vertices.push(UiVertex { pos: [x.x, x.y], uv: [x.u, x.v], color: [col.r, col.g, col.b, col.a] });
        }
        w.indices.extend(base_v..base_v + v.len() as u32);
        w.batches.last_mut().expect("batch").count += v.len() as u32;
    });
}

pub fn add_rect_filled(a: Vec2, b: Vec2, col: Col32) {
    let q = |x, y| Vertex { x, y, u: 0.0, v: 0.0, col };
    add_triangles(&[q(a.x, a.y), q(b.x, a.y), q(b.x, b.y), q(a.x, a.y), q(b.x, b.y), q(a.x, b.y)], None, None);
}

pub fn add_rect(a: Vec2, b: Vec2, col: Col32, t: f32) {
    add_rect_filled(a, Vec2::new(b.x, a.y + t), col);
    add_rect_filled(Vec2::new(a.x, b.y - t), b, col);
    add_rect_filled(Vec2::new(a.x, a.y + t), Vec2::new(a.x + t, b.y - t), col);
    add_rect_filled(Vec2::new(b.x - t, a.y + t), Vec2::new(b.x, b.y - t), col);
}

pub fn add_line(a: Vec2, b: Vec2, col: Col32, t: f32) {
    let (dx, dy) = (b.x - a.x, b.y - a.y);
    let l = (dx * dx + dy * dy).sqrt();
    if l < 1e-4 {
        return;
    }
    let (nx, ny) = (-dy / l * t * 0.5, dx / l * t * 0.5);
    let q = |x, y| Vertex { x, y, u: 0.0, v: 0.0, col };
    add_triangles(
        &[
            q(a.x + nx, a.y + ny),
            q(b.x + nx, b.y + ny),
            q(b.x - nx, b.y - ny),
            q(a.x + nx, a.y + ny),
            q(b.x - nx, b.y - ny),
            q(a.x - nx, a.y - ny),
        ],
        None,
        None,
    );
}

/// Intersected with the current clip.
pub fn push_clip_rect(a: Vec2, b: Vec2) {
    with(|c| {
        let Some(h) = c.draw_target() else { return };
        let Some(w) = c.win_mut(h) else { return };
        let cl = *w.clip_stack.last().expect("clip");
        w.clip_stack.push([cl[0].max(a.x), cl[1].max(a.y), cl[2].min(b.x), cl[3].min(b.y)]);
    });
}
pub fn pop_clip_rect() {
    with(|c| {
        let Some(h) = c.draw_target() else { return };
        if let Some(w) = c.win_mut(h)
            && w.clip_stack.len() > 1
        {
            w.clip_stack.pop();
        }
    });
}

/// Drawing above every window this frame.
pub fn begin_foreground() {
    begin("##foreground", flags::NO_INPUTS | flags::TOPMOST);
    with(|c| {
        let size = c.io.display_size;
        let h = c.current().expect("foreground");
        let w = c.win_mut(h).expect("window");
        w.pos = Vec2::default();
        w.size = size;
        *w.clip_stack.last_mut().expect("clip") = [0.0, 0.0, size.x, size.y];
        c.bring_to_front(h);
    });
}
pub fn end_foreground() {
    end();
}

// ------------------------------------------------------------------ drag & drop

/// Starts (or keeps) a drag while the left mouse button is down.
pub fn set_drag_payload(p: Payload) {
    with(|c| {
        if !c.io.mouse_down[0] {
            return;
        }
        c.payload = p;
        c.dragging = true;
        c.dropped = false;
    });
}
/// The payload while dragging, and on the frame it is dropped.
pub fn drag_payload() -> Option<Payload> {
    with(|c| c.dragging.then(|| c.payload.clone()))
}
/// The payload was released this frame.
pub fn is_drag_dropped() -> bool {
    with(|c| c.dragging && c.dropped && c.drop_frame == c.frame)
}

// ------------------------------------------------------------------ render

/// The windows of this frame (back to front, topmost last) as one indexed UI draw.
pub fn draw_data() -> UiDrawData {
    with(|c| {
        let frame = c.frame;
        let visible = |w: &&Win| w.last_frame == frame && w.flags & flags::HIDDEN == 0;
        let total_verts: usize = c.windows.iter().filter(visible).map(|w| w.vertices.len()).sum();
        let total_indices: usize = c.windows.iter().filter(visible).map(|w| w.indices.len()).sum();
        let total_batches: usize = c.windows.iter().filter(visible).map(|w| w.batches.len()).sum();
        let mut data = UiDrawData {
            width: c.io.display_size.x as u32,
            height: c.io.display_size.y as u32,
            vertices: Vec::with_capacity(total_verts),
            indices: Vec::with_capacity(total_indices),
            batches: Vec::with_capacity(total_batches),
        };
        let normal = c.windows.iter().filter(visible).filter(|w| w.flags & flags::TOPMOST == 0);
        let top = c.windows.iter().filter(visible).filter(|w| w.flags & flags::TOPMOST != 0);
        for w in normal.chain(top) {
            let base_v = data.vertices.len() as u32;
            let base_i = data.indices.len() as u32;
            data.vertices.extend_from_slice(&w.vertices);
            data.indices.extend(w.indices.iter().map(|&idx| idx + base_v));
            data.batches.extend(w.batches.iter().map(|b| UiBatch {
                first: b.first + base_i,
                count: b.count,
                texture: b.texture.clone(),
                view: b.view.clone().map(UiView::new),
                clip: Some(b.clip),
            }));
        }
        data
    })
}

/// Draws the windows of this frame into the back buffer.
pub fn render(renderer: &mut Renderer) {
    let data = draw_data();
    renderer.draw_ui_gamma(&data);
}
