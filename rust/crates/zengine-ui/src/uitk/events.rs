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
    /// Maps a platform-neutral [`zengine_platform::Key`] to a UI Toolkit key. Unknown keys map to `Key::None`.
    pub fn from_platform(key: zengine_platform::Key) -> Key {
        use zengine_platform::Key as P;
        match key {
            P::Tab => Key::Tab,
            P::Left => Key::Left,
            P::Right => Key::Right,
            P::Up => Key::Up,
            P::Down => Key::Down,
            P::Home => Key::Home,
            P::End => Key::End,
            P::PageUp => Key::PageUp,
            P::PageDown => Key::PageDown,
            P::Backspace => Key::Backspace,
            P::Delete => Key::Delete,
            P::Enter => Key::Enter,
            P::Escape => Key::Escape,
            P::Space => Key::Space,
            P::F2 => Key::F2,
            P::LeftBracket => Key::LeftBracket,
            P::RightBracket => Key::RightBracket,
            P::A => Key::A,
            P::B => Key::B,
            P::C => Key::C,
            P::D => Key::D,
            P::E => Key::E,
            P::F => Key::F,
            P::G => Key::G,
            P::H => Key::H,
            P::I => Key::I,
            P::J => Key::J,
            P::K => Key::K,
            P::L => Key::L,
            P::M => Key::M,
            P::N => Key::N,
            P::O => Key::O,
            P::P => Key::P,
            P::Q => Key::Q,
            P::R => Key::R,
            P::S => Key::S,
            P::T => Key::T,
            P::U => Key::U,
            P::V => Key::V,
            P::W => Key::W,
            P::X => Key::X,
            P::Y => Key::Y,
            P::Z => Key::Z,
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
