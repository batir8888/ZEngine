//! Platform-neutral keyboard keys with explicit boundary mappings to winit `KeyCode`, DOM `KeyboardEvent.code`,
//! and the managed `KeyCode` wire numbering used by C# scripts and `.inputactions` assets.

#[cfg(not(target_os = "emscripten"))]
use winit::keyboard::KeyCode;

macro_rules! define_keys {
    ($( $variant:ident => $wire:expr, )*) => {
        /// Platform-neutral keyboard key.
        #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
        #[repr(u8)]
        pub enum Key {
            #[default]
            None = 0,
            $($variant,)*
        }

        impl Key {
            /// Total number of enum discriminants (including [`Key::None`]).
            pub const COUNT: usize = 1 $(+ { let _ = Key::$variant; 1 })*;

            /// All non-`None` keys in discriminant order.
            pub const ALL: &'static [Key] = &[$(Key::$variant),*];

            /// Index into a `[T; Key::COUNT]` table.
            #[inline]
            pub const fn index(self) -> usize {
                self as usize
            }

            /// Wire code used by C# `KeyCode` and `.inputactions` bindings (`0` for [`Key::None`]).
            #[inline]
            pub const fn to_wire_code(self) -> u8 {
                match self {
                    Key::None => 0,
                    $(Key::$variant => $wire,)*
                }
            }

            /// Converts a C# `KeyCode` / `.inputactions` wire code to a [`Key`].
            #[inline]
            pub const fn from_wire_code(code: u8) -> Option<Key> {
                match code {
                    $($wire => Some(Key::$variant),)*
                    _ => None,
                }
            }
        }
    };
}

define_keys! {
    A => b'A',
    B => b'B',
    C => b'C',
    D => b'D',
    E => b'E',
    F => b'F',
    G => b'G',
    H => b'H',
    I => b'I',
    J => b'J',
    K => b'K',
    L => b'L',
    M => b'M',
    N => b'N',
    O => b'O',
    P => b'P',
    Q => b'Q',
    R => b'R',
    S => b'S',
    T => b'T',
    U => b'U',
    V => b'V',
    W => b'W',
    X => b'X',
    Y => b'Y',
    Z => b'Z',
    Digit0 => b'0',
    Digit1 => b'1',
    Digit2 => b'2',
    Digit3 => b'3',
    Digit4 => b'4',
    Digit5 => b'5',
    Digit6 => b'6',
    Digit7 => b'7',
    Digit8 => b'8',
    Digit9 => b'9',
    Numpad0 => 0x60,
    Numpad1 => 0x61,
    Numpad2 => 0x62,
    Numpad3 => 0x63,
    Numpad4 => 0x64,
    Numpad5 => 0x65,
    Numpad6 => 0x66,
    Numpad7 => 0x67,
    Numpad8 => 0x68,
    Numpad9 => 0x69,
    NumpadMultiply => 0x6A,
    NumpadAdd => 0x6B,
    NumpadSubtract => 0x6D,
    NumpadDecimal => 0x6E,
    NumpadDivide => 0x6F,
    F1 => 0x70,
    F2 => 0x71,
    F3 => 0x72,
    F4 => 0x73,
    F5 => 0x74,
    F6 => 0x75,
    F7 => 0x76,
    F8 => 0x77,
    F9 => 0x78,
    F10 => 0x79,
    F11 => 0x7A,
    F12 => 0x7B,
    F13 => 0x7C,
    F14 => 0x7D,
    F15 => 0x7E,
    F16 => 0x7F,
    F17 => 0x80,
    F18 => 0x81,
    F19 => 0x82,
    F20 => 0x83,
    F21 => 0x84,
    F22 => 0x85,
    F23 => 0x86,
    F24 => 0x87,
    Backspace => 0x08,
    Tab => 0x09,
    Enter => 0x0D,
    Shift => 0x10,
    Control => 0x11,
    Alt => 0x12,
    Pause => 0x13,
    CapsLock => 0x14,
    Escape => 0x1B,
    Space => 0x20,
    PageUp => 0x21,
    PageDown => 0x22,
    End => 0x23,
    Home => 0x24,
    Left => 0x25,
    Up => 0x26,
    Right => 0x27,
    Down => 0x28,
    PrintScreen => 0x2C,
    Insert => 0x2D,
    Delete => 0x2E,
    SuperLeft => 0x5B,
    SuperRight => 0x5C,
    ContextMenu => 0x5D,
    NumLock => 0x90,
    ScrollLock => 0x91,
    ShiftLeft => 0xA0,
    ShiftRight => 0xA1,
    ControlLeft => 0xA2,
    ControlRight => 0xA3,
    AltLeft => 0xA4,
    AltRight => 0xA5,
    Semicolon => 0xBA,
    Equal => 0xBB,
    Comma => 0xBC,
    Minus => 0xBD,
    Period => 0xBE,
    Slash => 0xBF,
    Grave => 0xC0,
    LeftBracket => 0xDB,
    Backslash => 0xDC,
    RightBracket => 0xDD,
    Apostrophe => 0xDE,
    IntlBackslash => 0xE2,
}

macro_rules! key_table {
    ($($name:ident => $key:ident,)*) => {
        impl Key {
            /// Maps a physical key (US layout positions) from winit's `KeyCode` to [`Key`].
            ///
            /// Returns the side-specific modifier; use [`Key::generic_modifier`] to maintain generic
            /// `Shift` / `Control` / `Alt` state alongside left/right keys.
            #[cfg(not(target_os = "emscripten"))]
            pub fn from_keycode(k: KeyCode) -> Option<Key> {
                Some(match k {
                    $(KeyCode::$name => Key::$key,)*
                    _ => return None,
                })
            }

            /// Maps a DOM `KeyboardEvent.code` (web builds) to [`Key`], matching [`Key::from_keycode`].
            #[cfg(target_os = "emscripten")]
            pub fn from_dom_code(code: &str) -> Option<Key> {
                // winit names the OS keys Super; browsers say Meta (older ones OS).
                let code = match code {
                    "MetaLeft" | "OSLeft" => "SuperLeft",
                    "MetaRight" | "OSRight" => "SuperRight",
                    c => c,
                };
                Some(match code {
                    $(stringify!($name) => Key::$key,)*
                    _ => return None,
                })
            }
        }
    };
}

key_table! {
    KeyA => A,
    KeyB => B,
    KeyC => C,
    KeyD => D,
    KeyE => E,
    KeyF => F,
    KeyG => G,
    KeyH => H,
    KeyI => I,
    KeyJ => J,
    KeyK => K,
    KeyL => L,
    KeyM => M,
    KeyN => N,
    KeyO => O,
    KeyP => P,
    KeyQ => Q,
    KeyR => R,
    KeyS => S,
    KeyT => T,
    KeyU => U,
    KeyV => V,
    KeyW => W,
    KeyX => X,
    KeyY => Y,
    KeyZ => Z,
    Digit0 => Digit0,
    Digit1 => Digit1,
    Digit2 => Digit2,
    Digit3 => Digit3,
    Digit4 => Digit4,
    Digit5 => Digit5,
    Digit6 => Digit6,
    Digit7 => Digit7,
    Digit8 => Digit8,
    Digit9 => Digit9,
    Numpad0 => Numpad0,
    Numpad1 => Numpad1,
    Numpad2 => Numpad2,
    Numpad3 => Numpad3,
    Numpad4 => Numpad4,
    Numpad5 => Numpad5,
    Numpad6 => Numpad6,
    Numpad7 => Numpad7,
    Numpad8 => Numpad8,
    Numpad9 => Numpad9,
    NumpadMultiply => NumpadMultiply,
    NumpadAdd => NumpadAdd,
    NumpadSubtract => NumpadSubtract,
    NumpadDecimal => NumpadDecimal,
    NumpadDivide => NumpadDivide,
    NumpadEnter => Enter,
    F1 => F1,
    F2 => F2,
    F3 => F3,
    F4 => F4,
    F5 => F5,
    F6 => F6,
    F7 => F7,
    F8 => F8,
    F9 => F9,
    F10 => F10,
    F11 => F11,
    F12 => F12,
    F13 => F13,
    F14 => F14,
    F15 => F15,
    F16 => F16,
    F17 => F17,
    F18 => F18,
    F19 => F19,
    F20 => F20,
    F21 => F21,
    F22 => F22,
    F23 => F23,
    F24 => F24,
    Backspace => Backspace,
    Tab => Tab,
    Enter => Enter,
    Pause => Pause,
    CapsLock => CapsLock,
    Escape => Escape,
    Space => Space,
    PageUp => PageUp,
    PageDown => PageDown,
    End => End,
    Home => Home,
    ArrowLeft => Left,
    ArrowUp => Up,
    ArrowRight => Right,
    ArrowDown => Down,
    PrintScreen => PrintScreen,
    Insert => Insert,
    Delete => Delete,
    SuperLeft => SuperLeft,
    SuperRight => SuperRight,
    ContextMenu => ContextMenu,
    NumLock => NumLock,
    ScrollLock => ScrollLock,
    ShiftLeft => ShiftLeft,
    ShiftRight => ShiftRight,
    ControlLeft => ControlLeft,
    ControlRight => ControlRight,
    AltLeft => AltLeft,
    AltRight => AltRight,
    Semicolon => Semicolon,
    Equal => Equal,
    Comma => Comma,
    Minus => Minus,
    Period => Period,
    Slash => Slash,
    Backquote => Grave,
    BracketLeft => LeftBracket,
    Backslash => Backslash,
    BracketRight => RightBracket,
    Quote => Apostrophe,
    IntlBackslash => IntlBackslash,
}

impl Key {
    /// Generic `Shift` / `Control` / `Alt` modifier for a side-specific modifier key.
    #[inline]
    pub const fn generic_modifier(self) -> Option<Key> {
        match self {
            Key::ShiftLeft | Key::ShiftRight => Some(Key::Shift),
            Key::ControlLeft | Key::ControlRight => Some(Key::Control),
            Key::AltLeft | Key::AltRight => Some(Key::Alt),
            _ => None,
        }
    }

    /// Left/right modifier pair for a generic modifier key.
    #[inline]
    pub const fn modifier_sides(self) -> Option<(Key, Key)> {
        match self {
            Key::Shift => Some((Key::ShiftLeft, Key::ShiftRight)),
            Key::Control => Some((Key::ControlLeft, Key::ControlRight)),
            Key::Alt => Some((Key::AltLeft, Key::AltRight)),
            _ => None,
        }
    }

    /// Whether this key is a modifier (`Shift`, `Control`, `Alt`, left/right variants, or `Super`).
    #[inline]
    pub const fn is_modifier(self) -> bool {
        matches!(
            self,
            Key::Shift
                | Key::Control
                | Key::Alt
                | Key::ShiftLeft
                | Key::ShiftRight
                | Key::ControlLeft
                | Key::ControlRight
                | Key::AltLeft
                | Key::AltRight
                | Key::SuperLeft
                | Key::SuperRight
        )
    }

    /// Letter key (`'A'..='Z'` / `'a'..='z'`), or [`Key::None`].
    #[inline]
    pub const fn letter(c: char) -> Key {
        match c.to_ascii_uppercase() {
            'A' => Key::A,
            'B' => Key::B,
            'C' => Key::C,
            'D' => Key::D,
            'E' => Key::E,
            'F' => Key::F,
            'G' => Key::G,
            'H' => Key::H,
            'I' => Key::I,
            'J' => Key::J,
            'K' => Key::K,
            'L' => Key::L,
            'M' => Key::M,
            'N' => Key::N,
            'O' => Key::O,
            'P' => Key::P,
            'Q' => Key::Q,
            'R' => Key::R,
            'S' => Key::S,
            'T' => Key::T,
            'U' => Key::U,
            'V' => Key::V,
            'W' => Key::W,
            'X' => Key::X,
            'Y' => Key::Y,
            'Z' => Key::Z,
            _ => Key::None,
        }
    }

    /// Top-row digit key (`0..=9`), or [`Key::None`].
    #[inline]
    pub const fn digit(d: u8) -> Key {
        match d {
            0 => Key::Digit0,
            1 => Key::Digit1,
            2 => Key::Digit2,
            3 => Key::Digit3,
            4 => Key::Digit4,
            5 => Key::Digit5,
            6 => Key::Digit6,
            7 => Key::Digit7,
            8 => Key::Digit8,
            9 => Key::Digit9,
            _ => Key::None,
        }
    }

    /// Function key (`1..=24`), or [`Key::None`].
    #[inline]
    pub const fn function(n: u8) -> Key {
        match n {
            1 => Key::F1,
            2 => Key::F2,
            3 => Key::F3,
            4 => Key::F4,
            5 => Key::F5,
            6 => Key::F6,
            7 => Key::F7,
            8 => Key::F8,
            9 => Key::F9,
            10 => Key::F10,
            11 => Key::F11,
            12 => Key::F12,
            13 => Key::F13,
            14 => Key::F14,
            15 => Key::F15,
            16 => Key::F16,
            17 => Key::F17,
            18 => Key::F18,
            19 => Key::F19,
            20 => Key::F20,
            21 => Key::F21,
            22 => Key::F22,
            23 => Key::F23,
            24 => Key::F24,
            _ => Key::None,
        }
    }

    /// Parses a human-readable key name or numeric wire code (for remote playtesting and scripts).
    pub fn parse_name(raw: &str) -> Option<Key> {
        let s = raw.trim();
        if s.is_empty() {
            return None;
        }
        if let Ok(n) = s.parse::<u8>() {
            return Key::from_wire_code(n);
        }
        let upper = s.to_ascii_uppercase();
        if upper.len() == 1 {
            let b = upper.as_bytes()[0];
            if b.is_ascii_uppercase() {
                return Some(Key::letter(b as char));
            }
            if b.is_ascii_digit() {
                return Some(Key::digit(b - b'0'));
            }
        }
        if let Some(rest) = upper.strip_prefix('F')
            && let Ok(n) = rest.parse::<u8>()
            && (1..=24).contains(&n)
        {
            return Some(Key::function(n));
        }
        Some(match upper.as_str() {
            "ESC" | "ESCAPE" => Key::Escape,
            "TAB" => Key::Tab,
            "ENTER" | "RETURN" => Key::Enter,
            "SPACE" | "SPACEBAR" => Key::Space,
            "BACKSPACE" | "BACK" => Key::Backspace,
            "SHIFT" | "LSHIFT" | "LEFTSHIFT" => Key::Shift,
            "RSHIFT" | "RIGHTSHIFT" => Key::ShiftRight,
            "CTRL" | "CONTROL" | "LCTRL" | "LEFTCONTROL" => Key::Control,
            "RCTRL" | "RIGHTCONTROL" => Key::ControlRight,
            "ALT" | "MENU" | "LALT" | "LEFTALT" => Key::Alt,
            "RALT" | "RIGHTALT" => Key::AltRight,
            "LEFT" | "LEFTARROW" => Key::Left,
            "RIGHT" | "RIGHTARROW" => Key::Right,
            "UP" | "UPARROW" => Key::Up,
            "DOWN" | "DOWNARROW" => Key::Down,
            "DELETE" | "DEL" => Key::Delete,
            "INSERT" | "INS" => Key::Insert,
            "HOME" => Key::Home,
            "END" => Key::End,
            "PAGEUP" | "PGUP" => Key::PageUp,
            "PAGEDOWN" | "PGDN" => Key::PageDown,
            "MINUS" => Key::Minus,
            "EQUAL" => Key::Equal,
            "COMMA" => Key::Comma,
            "PERIOD" => Key::Period,
            "SLASH" => Key::Slash,
            "BACKQUOTE" | "GRAVE" | "GRAVEACCENT" => Key::Grave,
            "LEFTBRACKET" => Key::LeftBracket,
            "RIGHTBRACKET" => Key::RightBracket,
            "SEMICOLON" => Key::Semicolon,
            "APOSTROPHE" => Key::Apostrophe,
            "BACKSLASH" => Key::Backslash,
            _ => return None,
        })
    }
}

/// Whether a key press's text should be typed given the held modifiers. winit reports the plain letter for
/// Ctrl+key (Win32 WM_CHAR gives a control code), so shortcuts like Ctrl+A would type it; AltGr arrives as
/// Ctrl+Alt and must still type.
pub fn types_text(ctrl: bool, alt: bool) -> bool {
    !ctrl || alt
}

#[cfg(test)]
mod tests {
    use super::Key;

    #[test]
    fn wire_codes_round_trip_bijectively() {
        for &k in Key::ALL {
            let code = k.to_wire_code();
            assert_ne!(code, 0, "key {k:?} has zero wire code");
            assert_eq!(Key::from_wire_code(code), Some(k), "key {k:?} failed roundtrip");
        }
        assert_eq!(Key::None.to_wire_code(), 0);
        assert_eq!(Key::from_wire_code(0), None);
    }
}
