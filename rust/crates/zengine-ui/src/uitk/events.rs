//! Events, keys, modifiers and data binding (UIToolkit.h).

use zengine_core::Json;
use zengine_math::Vec2;

use super::element::Element;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum EventType {
    PointerDown,
    PointerUp,
    #[default]
    PointerMove,
    PointerEnter,
    PointerLeave,
    Click,
    Wheel,
    KeyDown,
    KeyUp,
    TextInput,
    FocusIn,
    FocusOut,
    Change,
    AttachToPanel,
    DetachFromPanel,
    GeometryChanged,
    ContextClick,
    Submit,
    /// Host drag & drop over an element (payload in `new_value`: {"type", "path" | "id"}).
    DragUpdated,
    DragPerform,
}

/// Modifier bits (C++ `Modifiers`).
pub mod modifiers {
    pub const SHIFT: u32 = 1;
    pub const CTRL: u32 = 2;
    pub const ALT: u32 = 4;
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Key {
    #[default]
    None,
    Tab,
    Left,
    Right,
    Up,
    Down,
    Home,
    End,
    PageUp,
    PageDown,
    Backspace,
    Delete,
    Enter,
    Escape,
    Space,
    A,
    C,
    V,
    X,
    Z,
    Y,
    F2,
    // Other letters and keys (editor canvases and shortcuts).
    B,
    D,
    E,
    F,
    G,
    H,
    I,
    J,
    K,
    L,
    M,
    N,
    O,
    P,
    Q,
    R,
    S,
    T,
    U,
    W,
    LeftBracket,
    RightBracket,
}

impl Key {
    /// Maps a Win32 virtual-key code (what `zengine_platform` reports on every platform) to a UI Toolkit key
    /// (C++ `KeyFromVk` in UIDocument.cpp / the editor host). Unknown codes map to `Key::None`.
    pub fn from_vk(vk: i32) -> Key {
        match vk {
            0x09 => Key::Tab,
            0x25 => Key::Left,
            0x27 => Key::Right,
            0x26 => Key::Up,
            0x28 => Key::Down,
            0x24 => Key::Home,
            0x23 => Key::End,
            0x21 => Key::PageUp,
            0x22 => Key::PageDown,
            0x08 => Key::Backspace,
            0x2E => Key::Delete,
            0x0D => Key::Enter,
            0x1B => Key::Escape,
            0x20 => Key::Space,
            0x71 => Key::F2,
            0xDB => Key::LeftBracket,
            0xDD => Key::RightBracket,
            0x41..=0x5A => match vk as u8 {
                b'A' => Key::A,
                b'B' => Key::B,
                b'C' => Key::C,
                b'D' => Key::D,
                b'E' => Key::E,
                b'F' => Key::F,
                b'G' => Key::G,
                b'H' => Key::H,
                b'I' => Key::I,
                b'J' => Key::J,
                b'K' => Key::K,
                b'L' => Key::L,
                b'M' => Key::M,
                b'N' => Key::N,
                b'O' => Key::O,
                b'P' => Key::P,
                b'Q' => Key::Q,
                b'R' => Key::R,
                b'S' => Key::S,
                b'T' => Key::T,
                b'U' => Key::U,
                b'V' => Key::V,
                b'W' => Key::W,
                b'X' => Key::X,
                b'Y' => Key::Y,
                _ => Key::Z,
            },
            _ => Key::None,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Event {
    pub ty: EventType,
    pub target: Option<Element>,
    pub current_target: Option<Element>,
    /// 1 trickle-down, 2 at target, 3 bubble-up.
    pub phase: i32,
    pub stopped: bool,
    pub default_prevented: bool,
    /// Panel coordinates.
    pub position: Vec2,
    /// `current_target`'s local coordinates.
    pub local_position: Vec2,
    /// Wheel / pointer movement.
    pub delta: Vec2,
    pub button: i32,
    pub click_count: i32,
    pub modifiers: u32,
    pub key: Key,
    pub character: u32,
    /// ChangeEvent values.
    pub previous_value: Json,
    pub new_value: Json,
    pub related_target: Option<Element>,
}

impl Event {
    pub fn new(ty: EventType) -> Self {
        Self { ty, ..Default::default() }
    }
    pub fn stop_propagation(&mut self) {
        self.stopped = true;
    }
    pub fn prevent_default(&mut self) {
        self.default_prevented = true;
    }
    /// Whether `target` is `e`.
    pub fn target_is(&self, e: impl Into<Element>) -> bool {
        self.target == Some(e.into())
    }
    /// Whether `current_target` is `e`.
    pub fn current_target_is(&self, e: impl Into<Element>) -> bool {
        self.current_target == Some(e.into())
    }
}

/// Two-way data binding: fields with a binding path read and write values of a source.
pub trait BindingSource {
    fn get(&self, path: &str) -> Json;
    fn set(&self, path: &str, value: &Json) -> bool;
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PickingMode {
    #[default]
    Position,
    Ignore,
}
