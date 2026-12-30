//! Input state: keyboard ([`Key`]), mouse, typed characters, gamepad, touch and pen.
//!
//! The window feeds [`InputEvent`]s; [`InputState::new_frame`] clears per-frame edges and deltas. One
//! process-wide state is reachable through [`input`], like the static `Input` class of the C++ engine.

use std::sync::{LazyLock, Mutex, MutexGuard};
use std::time::Instant;

use zengine_math::Vec2;

use crate::keys::Key;

/// What the window layer reports, already translated to the engine's conventions.
#[derive(Clone, Debug, PartialEq)]
pub enum InputEvent {
    /// Platform-neutral keyboard key.
    Key {
        key: Key,
        down: bool,
    },
    /// A typed character (control characters are dropped).
    Char(char),
    /// 0 left, 1 right, 2 middle, 3 back, 4 forward.
    MouseButton {
        button: usize,
        down: bool,
    },
    /// Client-space pixels.
    MouseMove(Vec2),
    /// Relative motion while the cursor is locked (the cursor itself does not move).
    RawMotion(Vec2),
    /// Wheel notches (positive away from the user).
    Wheel(f32),
    /// The window lost focus: every key and button is released.
    FocusLost,
    Pointer(PointerSample),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TouchPhase {
    Began,
    Moved,
    Stationary,
    Ended,
    Canceled,
}

/// One finger on a touch screen. Positions are client-space pixels (like the mouse).
#[derive(Clone, Debug, PartialEq)]
pub struct TouchPoint {
    /// Small, stable while the finger stays down (0 = first finger).
    pub finger_id: i32,
    /// System pointer id.
    pub pointer_id: i32,
    pub position: Vec2,
    /// Movement since the previous frame.
    pub delta: Vec2,
    pub phase: TouchPhase,
    /// 0..1 (1 when the screen does not report pressure).
    pub pressure: f32,
    /// Contact radius in pixels.
    pub radius: f32,
    pub tap_count: i32,
    pub start_time: f64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct PenState {
    pub in_range: bool,
    pub contact: bool,
    pub eraser: bool,
    pub barrel: bool,
    pub inverted: bool,
    /// Edges of this frame.
    pub tip_pressed: bool,
    pub tip_released: bool,
    pub barrel_pressed: bool,
    pub position: Vec2,
    pub delta: Vec2,
    /// Pressure 0..1, tilt in degrees, twist 0..359.
    pub pressure: f32,
    pub tilt_x: f32,
    pub tilt_y: f32,
    pub twist: f32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PointerKind {
    #[default]
    Touch,
    Pen,
}

/// One touch or pen report (tests feed the same structure).
#[derive(Clone, Debug, PartialEq)]
pub struct PointerSample {
    pub kind: PointerKind,
    pub id: i32,
    /// Client pixels.
    pub position: Vec2,
    pub contact: bool,
    pub in_range: bool,
    pub canceled: bool,
    pub pressure: f32,
    pub radius: f32,
    pub tilt_x: f32,
    pub tilt_y: f32,
    pub twist: f32,
    pub eraser: bool,
    pub barrel: bool,
    pub inverted: bool,
}

impl Default for PointerSample {
    fn default() -> Self {
        Self {
            kind: PointerKind::Touch,
            id: 0,
            position: Vec2::default(),
            contact: true,
            in_range: true,
            canceled: false,
            pressure: 1.0,
            radius: 0.0,
            tilt_x: 0.0,
            tilt_y: 0.0,
            twist: 0.0,
            eraser: false,
            barrel: false,
            inverted: false,
        }
    }
}

/// Detected physical controller family (DualShock / DualSense vs Xbox / XInput vs Switch).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(i32)]
pub enum GamepadType {
    #[default]
    Unknown = 0,
    Xbox = 1,
    DualShock = 2,
    DualSense = 3,
    Switch = 4,
    Generic = 5,
}

/// Identifying metadata of the currently connected primary gamepad.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GamepadInfo {
    pub kind: GamepadType,
    pub vendor_id: u16,
    pub product_id: u16,
    pub name: String,
}

/// Classifies a gamepad by USB vendor/product IDs and display name.
pub fn classify_gamepad(vendor_id: u16, product_id: u16, name: &str) -> GamepadType {
    let low = name.to_ascii_lowercase();
    if vendor_id == 0x054C {
        // Sony Interactive Entertainment: DualSense (0x0CE6), DualSense Edge (0x0DF2), else DualShock.
        if product_id == 0x0CE6 || product_id == 0x0DF2 || low.contains("dualsense") || low.contains("ps5") {
            return GamepadType::DualSense;
        }
        return GamepadType::DualShock;
    }
    if vendor_id == 0x045E {
        return GamepadType::Xbox;
    }
    if vendor_id == 0x057E {
        return GamepadType::Switch;
    }
    if low.contains("dualsense") || low.contains("ps5") {
        return GamepadType::DualSense;
    }
    if low.contains("dualshock")
        || low.contains("ps4")
        || low.contains("ps3")
        || low.contains("playstation")
        || low.contains("sony")
        || low.contains("wireless controller")
    {
        return GamepadType::DualShock;
    }
    if low.contains("xbox") || low.contains("xinput") {
        return GamepadType::Xbox;
    }
    if low.contains("switch") || low.contains("nintendo") || low.contains("joy-con") || low.contains("pro controller") {
        return GamepadType::Switch;
    }
    if !name.is_empty() { GamepadType::Generic } else { GamepadType::Unknown }
}

/// Gamepad buttons: 0 A, 1 B, 2 X, 3 Y, 4 LB, 5 RB, 6 Back, 7 Start, 8 left stick, 9 right stick,
/// 10..13 d-pad up/down/left/right. Axes: 0 LX, 1 LY, 2 RX, 3 RY, 4 LT, 5 RT.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct GamepadSnapshot {
    pub connected: bool,
    pub buttons: [bool; 16],
    pub axes: [f32; 6],
}

/// Cursor lock modes for [`crate::Window::set_cursor_state`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CursorLock {
    #[default]
    Free,
    /// Locked to the window centre (relative mouse motion).
    Locked,
    Confined,
}

pub struct InputState {
    keys: [bool; Key::COUNT],
    keys_pressed: [bool; Key::COUNT],
    keys_released: [bool; Key::COUNT],
    mouse: [bool; 5],
    mouse_pressed: [bool; 5],
    mouse_released: [bool; 5],
    mouse_pos: Vec2,
    mouse_delta: Vec2,
    have_last_mouse: bool,
    wheel: f32,
    chars: Vec<char>,

    pad: GamepadSnapshot,
    pad_pressed: [bool; 16],

    touches: Vec<TouchPoint>,
    /// Pointer id -> position at the start of the frame.
    frame_pos: Vec<(i32, Vec2)>,
    pen: PenState,
    pen_frame_pos: Vec2,
    last_tap_pos: Vec2,
    last_tap_time: f64,
    last_tap_count: i32,
    epoch: Instant,
}

impl Default for InputState {
    fn default() -> Self {
        Self {
            keys: [false; Key::COUNT],
            keys_pressed: [false; Key::COUNT],
            keys_released: [false; Key::COUNT],
            mouse: [false; 5],
            mouse_pressed: [false; 5],
            mouse_released: [false; 5],
            mouse_pos: Vec2::default(),
            mouse_delta: Vec2::default(),
            have_last_mouse: false,
            wheel: 0.0,
            chars: Vec::new(),
            pad: GamepadSnapshot::default(),
            pad_pressed: [false; 16],
            touches: Vec::new(),
            frame_pos: Vec::new(),
            pen: PenState::default(),
            pen_frame_pos: Vec2::default(),
            last_tap_pos: Vec2::default(),
            last_tap_time: -10.0,
            last_tap_count: 0,
            epoch: Instant::now(),
        }
    }
}

/// Key ids 330..345 address gamepad buttons (the same numbers as the joystick button key codes).
const GAMEPAD_KEY_FIRST: i32 = 330;

impl InputState {
    fn now(&self) -> f64 {
        self.epoch.elapsed().as_secs_f64()
    }

    /// Clears per-frame edges and deltas; `pad` is this frame's gamepad state (if polled).
    pub fn new_frame(&mut self, pad: Option<GamepadSnapshot>) {
        self.pad_pressed = [false; 16];
        if let Some(p) = pad {
            for i in 0..16 {
                if p.buttons[i] && !self.pad.buttons[i] {
                    self.pad_pressed[i] = true;
                }
            }
            self.pad = p;
        }
        self.touch_new_frame();
        self.keys_pressed = [false; Key::COUNT];
        self.keys_released = [false; Key::COUNT];
        self.mouse_pressed = [false; 5];
        self.mouse_released = [false; 5];
        self.mouse_delta = Vec2::default();
        self.wheel = 0.0;
        self.chars.clear();
    }

    pub fn reset_all(&mut self) {
        self.keys = [false; Key::COUNT];
        self.mouse = [false; 5];
    }

    pub fn on_event(&mut self, e: &InputEvent) {
        match *e {
            InputEvent::Key { key, down } => {
                if key == Key::None {
                    return;
                }
                let k = key.index();
                if down && !self.keys[k] {
                    self.keys_pressed[k] = true;
                }
                if !down && self.keys[k] {
                    self.keys_released[k] = true;
                }
                self.keys[k] = down;
            }
            InputEvent::Char(c) => {
                if c as u32 >= 32 && c as u32 != 127 {
                    self.chars.push(c);
                }
            }
            InputEvent::MouseButton { button: b, down } => {
                if b > 4 {
                    return;
                }
                if down && !self.mouse[b] {
                    self.mouse_pressed[b] = true;
                }
                if !down && self.mouse[b] {
                    self.mouse_released[b] = true;
                }
                self.mouse[b] = down;
            }
            InputEvent::MouseMove(p) => {
                if self.have_last_mouse {
                    self.mouse_delta = self.mouse_delta + (p - self.mouse_pos);
                }
                self.mouse_pos = p;
                self.have_last_mouse = true;
            }
            InputEvent::RawMotion(d) => self.mouse_delta = self.mouse_delta + d,
            InputEvent::Wheel(w) => self.wheel += w,
            InputEvent::FocusLost => self.reset_all(),
            InputEvent::Pointer(ref s) => {
                let now = self.now();
                self.on_pointer_at(s, now);
            }
        }
    }

    /// Forgets the last mouse position, so the next move reports no delta (after a cursor warp).
    pub fn warp_mouse(&mut self, p: Vec2) {
        self.mouse_pos = p;
        self.have_last_mouse = true;
    }

    pub fn forget_mouse(&mut self) {
        self.have_last_mouse = false;
    }

    pub fn is_key_down(&self, key: Key) -> bool {
        key != Key::None && self.keys[key.index()]
    }
    pub fn is_key_pressed(&self, key: Key) -> bool {
        key != Key::None && self.keys_pressed[key.index()]
    }
    pub fn is_key_released(&self, key: Key) -> bool {
        key != Key::None && self.keys_released[key.index()]
    }

    /// Queries key state by managed `KeyCode` wire code (0..255) or gamepad button alias (330..345).
    pub fn key_down(&self, code: i32) -> bool {
        if (GAMEPAD_KEY_FIRST..GAMEPAD_KEY_FIRST + 16).contains(&code) {
            return self.gamepad_button_down(code - GAMEPAD_KEY_FIRST);
        }
        (0..256).contains(&code) && Key::from_wire_code(code as u8).is_some_and(|k| self.is_key_down(k))
    }
    /// Queries key-pressed edge by managed `KeyCode` wire code (0..255) or gamepad button alias (330..345).
    pub fn key_pressed(&self, code: i32) -> bool {
        if (GAMEPAD_KEY_FIRST..GAMEPAD_KEY_FIRST + 16).contains(&code) {
            return self.gamepad_button_pressed(code - GAMEPAD_KEY_FIRST);
        }
        (0..256).contains(&code) && Key::from_wire_code(code as u8).is_some_and(|k| self.is_key_pressed(k))
    }
    /// Queries key-released edge by managed `KeyCode` wire code (0..255).
    pub fn key_released(&self, code: i32) -> bool {
        (0..256).contains(&code) && Key::from_wire_code(code as u8).is_some_and(|k| self.is_key_released(k))
    }
    pub fn mouse_down(&self, b: i32) -> bool {
        (0..5).contains(&b) && self.mouse[b as usize]
    }
    pub fn mouse_pressed(&self, b: i32) -> bool {
        (0..5).contains(&b) && self.mouse_pressed[b as usize]
    }
    pub fn mouse_released(&self, b: i32) -> bool {
        (0..5).contains(&b) && self.mouse_released[b as usize]
    }
    pub fn mouse_position(&self) -> Vec2 {
        self.mouse_pos
    }
    pub fn mouse_delta(&self) -> Vec2 {
        self.mouse_delta
    }
    pub fn wheel(&self) -> f32 {
        self.wheel
    }
    /// Characters typed this frame.
    pub fn chars(&self) -> &[char] {
        &self.chars
    }

    pub fn gamepad_connected(&self) -> bool {
        self.pad.connected
    }
    pub fn gamepad_button_down(&self, i: i32) -> bool {
        (0..16).contains(&i) && self.pad.buttons[i as usize]
    }
    pub fn gamepad_button_pressed(&self, i: i32) -> bool {
        (0..16).contains(&i) && self.pad_pressed[i as usize]
    }
    pub fn gamepad_axis(&self, a: i32) -> f32 {
        if (0..6).contains(&a) { self.pad.axes[a as usize] } else { 0.0 }
    }

    /// Touches; those that ended stay listed for one frame.
    pub fn touches(&self) -> &[TouchPoint] {
        &self.touches
    }
    pub fn pen(&self) -> &PenState {
        &self.pen
    }

    fn touch_new_frame(&mut self) {
        // Ended/canceled touches were reported for one frame; the rest start the frame stationary.
        self.touches.retain(|p| !matches!(p.phase, TouchPhase::Ended | TouchPhase::Canceled));
        self.frame_pos.clear();
        for p in &mut self.touches {
            p.phase = TouchPhase::Stationary;
            p.delta = Vec2::default();
            self.frame_pos.push((p.pointer_id, p.position));
        }
        self.pen.tip_pressed = false;
        self.pen.tip_released = false;
        self.pen.barrel_pressed = false;
        self.pen.delta = Vec2::default();
        self.pen_frame_pos = self.pen.position;
    }

    fn set_frame_pos(&mut self, id: i32, p: Vec2) {
        match self.frame_pos.iter_mut().find(|(i, _)| *i == id) {
            Some(e) => e.1 = p,
            None => self.frame_pos.push((id, p)),
        }
    }

    /// Feeds one touch or pen report; `now` is in seconds (tap detection).
    pub fn on_pointer_at(&mut self, s: &PointerSample, now: f64) {
        note_pointer(s.kind);
        if s.kind == PointerKind::Pen {
            let p = &mut self.pen;
            let (was_contact, was_barrel, was_in_range) = (p.contact, p.barrel, p.in_range);
            p.in_range = s.in_range || s.contact;
            p.contact = s.contact;
            if !was_in_range {
                self.pen_frame_pos = s.position;
            }
            p.position = s.position;
            p.delta = p.position - self.pen_frame_pos;
            p.pressure = if s.contact { s.pressure } else { 0.0 };
            p.tilt_x = s.tilt_x;
            p.tilt_y = s.tilt_y;
            p.twist = s.twist;
            p.eraser = s.eraser || s.inverted;
            p.inverted = s.inverted;
            p.barrel = s.barrel;
            p.tip_pressed |= p.contact && !was_contact;
            p.tip_released |= !p.contact && was_contact;
            p.barrel_pressed |= p.barrel && !was_barrel;
            return;
        }
        let live = self
            .touches
            .iter()
            .position(|p| p.pointer_id == s.id && !matches!(p.phase, TouchPhase::Ended | TouchPhase::Canceled));
        let Some(idx) = live else {
            if !s.contact {
                return; // hover or a late update of a finished touch
            }
            // The smallest finger id not in use.
            let finger_id = (0..).find(|f| self.touches.iter().all(|o| o.finger_id != *f)).unwrap_or(0);
            // Taps close in time and place count up (double tap = 2).
            let d = s.position - self.last_tap_pos;
            let tap_count = if now - self.last_tap_time < 0.35 && d.x * d.x + d.y * d.y < 30.0 * 30.0 {
                self.last_tap_count + 1
            } else {
                1
            };
            self.set_frame_pos(s.id, s.position);
            self.touches.push(TouchPoint {
                finger_id,
                pointer_id: s.id,
                position: s.position,
                delta: Vec2::default(),
                phase: TouchPhase::Began,
                pressure: s.pressure,
                radius: s.radius,
                tap_count,
                start_time: now,
            });
            return;
        };
        let frame = self.frame_pos.iter().find(|(i, _)| *i == s.id).map(|e| e.1);
        let p = &mut self.touches[idx];
        if s.contact {
            p.pressure = s.pressure;
        }
        p.radius = s.radius;
        let moved = s.position - p.position;
        p.position = s.position;
        p.delta = p.position - frame.unwrap_or(p.position);
        if s.canceled {
            p.phase = TouchPhase::Canceled;
        } else if !s.contact {
            p.phase = TouchPhase::Ended;
            // A short touch is a tap.
            if now - p.start_time < 0.5 {
                self.last_tap_pos = p.position;
                self.last_tap_time = now;
                self.last_tap_count = p.tap_count;
            }
        } else if p.phase != TouchPhase::Began && (moved.x != 0.0 || moved.y != 0.0) {
            p.phase = TouchPhase::Moved;
        }
    }
}

static INPUT: LazyLock<Mutex<InputState>> = LazyLock::new(|| Mutex::new(InputState::default()));
static GAMEPAD_INFO: LazyLock<Mutex<GamepadInfo>> = LazyLock::new(|| Mutex::new(GamepadInfo::default()));

/// Metadata (controller family, vendor/product IDs, name) of the primary connected gamepad.
pub fn gamepad_info() -> GamepadInfo {
    GAMEPAD_INFO.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

#[cfg(not(target_os = "emscripten"))]
fn update_gamepad_info(vendor: u16, product: u16, name: &str) {
    let mut g = GAMEPAD_INFO.lock().unwrap_or_else(|e| e.into_inner());
    if g.vendor_id == vendor && g.product_id == product && g.name == name {
        return;
    }
    g.vendor_id = vendor;
    g.product_id = product;
    g.name.clear();
    g.name.push_str(name);
    g.kind = classify_gamepad(vendor, product, name);
}

/// The process-wide input state (fed by [`crate::Window`]).
pub fn input() -> MutexGuard<'static, InputState> {
    INPUT.lock().unwrap_or_else(|e| e.into_inner())
}

/// Pen reports were seen this run (platforms that cannot ask the system).
static PEN_SEEN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static TOUCH_SEEN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn note_pointer(kind: PointerKind) {
    let flag = if kind == PointerKind::Pen { &PEN_SEEN } else { &TOUCH_SEEN };
    flag.store(true, std::sync::atomic::Ordering::Relaxed);
}

#[cfg(windows)]
fn digitizer() -> i32 {
    static CACHED: std::sync::OnceLock<i32> = std::sync::OnceLock::new();
    *CACHED.get_or_init(|| {
        const SM_DIGITIZER: i32 = 94;
        // SAFETY: plain system metric query.
        unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetSystemMetrics(SM_DIGITIZER) }
    })
}

/// The device has a touch screen (Input.touchSupported). Windows asks the system; elsewhere: a touch was seen.
pub fn touch_supported() -> bool {
    #[cfg(windows)]
    {
        const NID_INTEGRATED_TOUCH: i32 = 0x01;
        const NID_MULTI_INPUT: i32 = 0x40;
        digitizer() & (NID_MULTI_INPUT | NID_INTEGRATED_TOUCH) != 0
    }
    #[cfg(not(windows))]
    {
        TOUCH_SEEN.load(std::sync::atomic::Ordering::Relaxed)
    }
}

/// A pen digitizer is present (Windows asks the system; elsewhere: a pen report was seen).
pub fn pen_supported() -> bool {
    #[cfg(windows)]
    {
        const NID_INTEGRATED_PEN: i32 = 0x04;
        const NID_EXTERNAL_PEN: i32 = 0x08;
        digitizer() & (NID_INTEGRATED_PEN | NID_EXTERNAL_PEN) != 0
    }
    #[cfg(not(windows))]
    {
        PEN_SEEN.load(std::sync::atomic::Ordering::Relaxed)
    }
}

/// Starts a new input frame: polls the gamepad and clears per-frame edges.
pub fn new_frame() {
    let pad = gamepad::poll();
    input().new_frame(pad);
}

/// Web builds: no gamepad support yet.
#[cfg(target_os = "emscripten")]
mod gamepad {
    pub fn poll() -> Option<super::GamepadSnapshot> {
        None
    }
}

#[cfg(not(target_os = "emscripten"))]
mod gamepad {
    use std::cell::RefCell;
    use std::mem::ManuallyDrop;

    use gilrs::{Axis, Button, Gilrs};

    use super::GamepadSnapshot;

    struct PollerState {
        gilrs: Option<Option<Gilrs>>,
        last_pad: Option<(gilrs::GamepadId, u16, u16)>,
    }

    thread_local! {
        // Never dropped: on Windows, thread-locals of the main thread are destroyed inside ExitProcess, where
        // dropping Gilrs joins its poller thread that is already gone and aborts the process.
        static GILRS: RefCell<ManuallyDrop<PollerState>> =
            const { RefCell::new(ManuallyDrop::new(PollerState { gilrs: None, last_pad: None })) };
    }

    /// Snapshot of the first connected controller (`None` when gamepad support is unavailable).
    pub fn poll() -> Option<GamepadSnapshot> {
        GILRS.with_borrow_mut(|st| {
            let PollerState { gilrs, last_pad } = &mut **st;
            let g = gilrs.get_or_insert_with(|| Gilrs::new().ok()).as_mut()?;
            while g.next_event().is_some() {}
            let Some((id, pad)) = g.gamepads().find(|(_, p)| p.is_connected()) else {
                if last_pad.take().is_some() {
                    super::update_gamepad_info(0, 0, "");
                }
                return Some(GamepadSnapshot::default());
            };
            let key = (id, pad.vendor_id().unwrap_or(0), pad.product_id().unwrap_or(0));
            if *last_pad != Some(key) {
                *last_pad = Some(key);
                super::update_gamepad_info(key.1, key.2, pad.name());
            }
            const BUTTONS: [Button; 14] = [
                Button::South,
                Button::East,
                Button::West,
                Button::North,
                Button::LeftTrigger,
                Button::RightTrigger,
                Button::Select,
                Button::Start,
                Button::LeftThumb,
                Button::RightThumb,
                Button::DPadUp,
                Button::DPadDown,
                Button::DPadLeft,
                Button::DPadRight,
            ];
            let mut s = GamepadSnapshot { connected: true, ..Default::default() };
            for (i, b) in BUTTONS.iter().enumerate() {
                s.buttons[i] = pad.is_pressed(*b);
            }
            s.axes[0] = stick(pad.value(Axis::LeftStickX), 7849);
            s.axes[1] = stick(pad.value(Axis::LeftStickY), 7849);
            s.axes[2] = stick(pad.value(Axis::RightStickX), 8689);
            s.axes[3] = stick(pad.value(Axis::RightStickY), 8689);
            s.axes[4] = pad.button_data(Button::LeftTrigger2).map_or(0.0, |d| d.value());
            s.axes[5] = pad.button_data(Button::RightTrigger2).map_or(0.0, |d| d.value());
            Some(s)
        })
    }

    /// XInput's recommended dead zones, rescaled so the stick still reaches 1.
    fn stick(v: f32, deadzone: i16) -> f32 {
        let dz = deadzone as f32 / 32767.0;
        if v.abs() < dz {
            return 0.0;
        }
        ((v.abs() - dz) / (1.0 - dz)).min(1.0).copysign(v)
    }
}
