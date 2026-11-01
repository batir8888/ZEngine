//! Win32 virtual-key codes — the engine's key numbering on every platform (scripts use the same values).

#[cfg(not(target_os = "emscripten"))]
use winit::keyboard::KeyCode;

pub const VK_BACK: u8 = 0x08;
pub const VK_TAB: u8 = 0x09;
pub const VK_RETURN: u8 = 0x0D;
pub const VK_SHIFT: u8 = 0x10;
pub const VK_CONTROL: u8 = 0x11;
pub const VK_MENU: u8 = 0x12;
pub const VK_PAUSE: u8 = 0x13;
pub const VK_CAPITAL: u8 = 0x14;
pub const VK_ESCAPE: u8 = 0x1B;
pub const VK_SPACE: u8 = 0x20;
pub const VK_PRIOR: u8 = 0x21;
pub const VK_NEXT: u8 = 0x22;
pub const VK_END: u8 = 0x23;
pub const VK_HOME: u8 = 0x24;
pub const VK_LEFT: u8 = 0x25;
pub const VK_UP: u8 = 0x26;
pub const VK_RIGHT: u8 = 0x27;
pub const VK_DOWN: u8 = 0x28;
pub const VK_SNAPSHOT: u8 = 0x2C;
pub const VK_INSERT: u8 = 0x2D;
pub const VK_DELETE: u8 = 0x2E;
pub const VK_LWIN: u8 = 0x5B;
pub const VK_RWIN: u8 = 0x5C;
pub const VK_APPS: u8 = 0x5D;
pub const VK_NUMPAD0: u8 = 0x60;
pub const VK_MULTIPLY: u8 = 0x6A;
pub const VK_ADD: u8 = 0x6B;
pub const VK_SUBTRACT: u8 = 0x6D;
pub const VK_DECIMAL: u8 = 0x6E;
pub const VK_DIVIDE: u8 = 0x6F;
pub const VK_F1: u8 = 0x70;
pub const VK_NUMLOCK: u8 = 0x90;
pub const VK_SCROLL: u8 = 0x91;
pub const VK_LSHIFT: u8 = 0xA0;
pub const VK_RSHIFT: u8 = 0xA1;
pub const VK_LCONTROL: u8 = 0xA2;
pub const VK_RCONTROL: u8 = 0xA3;
pub const VK_LMENU: u8 = 0xA4;
pub const VK_RMENU: u8 = 0xA5;
pub const VK_OEM_1: u8 = 0xBA;
pub const VK_OEM_PLUS: u8 = 0xBB;
pub const VK_OEM_COMMA: u8 = 0xBC;
pub const VK_OEM_MINUS: u8 = 0xBD;
pub const VK_OEM_PERIOD: u8 = 0xBE;
pub const VK_OEM_2: u8 = 0xBF;
pub const VK_OEM_3: u8 = 0xC0;
pub const VK_OEM_4: u8 = 0xDB;
pub const VK_OEM_5: u8 = 0xDC;
pub const VK_OEM_6: u8 = 0xDD;
pub const VK_OEM_7: u8 = 0xDE;
pub const VK_OEM_102: u8 = 0xE2;

/// The physical keys the engine has a code for (US layout positions), named as winit's `KeyCode` and the DOM's
/// `KeyboardEvent.code` (which winit follows), with their side-specific virtual-key codes.
macro_rules! key_table {
    ($($name:ident => $vk:expr,)*) => {
        /// The virtual-key code of a physical key (US layout positions), or `None` for keys the engine has no code for.
        ///
        /// Returns the side-specific code; Win32 also reports the generic VK_SHIFT / VK_CONTROL / VK_MENU, so
        /// [`generic_modifier`] gives the second code to report for modifiers.
        #[cfg(not(target_os = "emscripten"))]
        pub fn vk_from_keycode(k: KeyCode) -> Option<u8> {
            Some(match k {
                $(KeyCode::$name => $vk,)*
                _ => return None,
            })
        }

        /// The virtual-key code of a DOM `KeyboardEvent.code` (web builds), as [`vk_from_keycode`] does for winit.
        #[cfg(target_os = "emscripten")]
        pub fn vk_from_dom_code(code: &str) -> Option<u8> {
            // winit names the OS keys Super; browsers say Meta (older ones OS).
            let code = match code {
                "MetaLeft" | "OSLeft" => "SuperLeft",
                "MetaRight" | "OSRight" => "SuperRight",
                c => c,
            };
            Some(match code {
                $(stringify!($name) => $vk,)*
                _ => return None,
            })
        }
    };
}

key_table! {
    KeyA => b'A',
    KeyB => b'A' + 1,
    KeyC => b'A' + 2,
    KeyD => b'A' + 3,
    KeyE => b'A' + 4,
    KeyF => b'A' + 5,
    KeyG => b'A' + 6,
    KeyH => b'A' + 7,
    KeyI => b'A' + 8,
    KeyJ => b'A' + 9,
    KeyK => b'A' + 10,
    KeyL => b'A' + 11,
    KeyM => b'A' + 12,
    KeyN => b'A' + 13,
    KeyO => b'A' + 14,
    KeyP => b'A' + 15,
    KeyQ => b'A' + 16,
    KeyR => b'A' + 17,
    KeyS => b'A' + 18,
    KeyT => b'A' + 19,
    KeyU => b'A' + 20,
    KeyV => b'A' + 21,
    KeyW => b'A' + 22,
    KeyX => b'A' + 23,
    KeyY => b'A' + 24,
    KeyZ => b'A' + 25,
    Digit0 => b'0',
    Digit1 => b'0' + 1,
    Digit2 => b'0' + 2,
    Digit3 => b'0' + 3,
    Digit4 => b'0' + 4,
    Digit5 => b'0' + 5,
    Digit6 => b'0' + 6,
    Digit7 => b'0' + 7,
    Digit8 => b'0' + 8,
    Digit9 => b'0' + 9,
    Numpad0 => VK_NUMPAD0,
    Numpad1 => VK_NUMPAD0 + 1,
    Numpad2 => VK_NUMPAD0 + 2,
    Numpad3 => VK_NUMPAD0 + 3,
    Numpad4 => VK_NUMPAD0 + 4,
    Numpad5 => VK_NUMPAD0 + 5,
    Numpad6 => VK_NUMPAD0 + 6,
    Numpad7 => VK_NUMPAD0 + 7,
    Numpad8 => VK_NUMPAD0 + 8,
    Numpad9 => VK_NUMPAD0 + 9,
    NumpadMultiply => VK_MULTIPLY,
    NumpadAdd => VK_ADD,
    NumpadSubtract => VK_SUBTRACT,
    NumpadDecimal => VK_DECIMAL,
    NumpadDivide => VK_DIVIDE,
    NumpadEnter => VK_RETURN,
    F1 => VK_F1,
    F2 => VK_F1 + 1,
    F3 => VK_F1 + 2,
    F4 => VK_F1 + 3,
    F5 => VK_F1 + 4,
    F6 => VK_F1 + 5,
    F7 => VK_F1 + 6,
    F8 => VK_F1 + 7,
    F9 => VK_F1 + 8,
    F10 => VK_F1 + 9,
    F11 => VK_F1 + 10,
    F12 => VK_F1 + 11,
    F13 => VK_F1 + 12,
    F14 => VK_F1 + 13,
    F15 => VK_F1 + 14,
    F16 => VK_F1 + 15,
    F17 => VK_F1 + 16,
    F18 => VK_F1 + 17,
    F19 => VK_F1 + 18,
    F20 => VK_F1 + 19,
    F21 => VK_F1 + 20,
    F22 => VK_F1 + 21,
    F23 => VK_F1 + 22,
    F24 => VK_F1 + 23,
    Backspace => VK_BACK,
    Tab => VK_TAB,
    Enter => VK_RETURN,
    Pause => VK_PAUSE,
    CapsLock => VK_CAPITAL,
    Escape => VK_ESCAPE,
    Space => VK_SPACE,
    PageUp => VK_PRIOR,
    PageDown => VK_NEXT,
    End => VK_END,
    Home => VK_HOME,
    ArrowLeft => VK_LEFT,
    ArrowUp => VK_UP,
    ArrowRight => VK_RIGHT,
    ArrowDown => VK_DOWN,
    PrintScreen => VK_SNAPSHOT,
    Insert => VK_INSERT,
    Delete => VK_DELETE,
    SuperLeft => VK_LWIN,
    SuperRight => VK_RWIN,
    ContextMenu => VK_APPS,
    NumLock => VK_NUMLOCK,
    ScrollLock => VK_SCROLL,
    ShiftLeft => VK_LSHIFT,
    ShiftRight => VK_RSHIFT,
    ControlLeft => VK_LCONTROL,
    ControlRight => VK_RCONTROL,
    AltLeft => VK_LMENU,
    AltRight => VK_RMENU,
    Semicolon => VK_OEM_1,
    Equal => VK_OEM_PLUS,
    Comma => VK_OEM_COMMA,
    Minus => VK_OEM_MINUS,
    Period => VK_OEM_PERIOD,
    Slash => VK_OEM_2,
    Backquote => VK_OEM_3,
    BracketLeft => VK_OEM_4,
    Backslash => VK_OEM_5,
    BracketRight => VK_OEM_6,
    Quote => VK_OEM_7,
    IntlBackslash => VK_OEM_102,
}

/// VK_SHIFT / VK_CONTROL / VK_MENU for a side-specific modifier code.
pub fn generic_modifier(vk: u8) -> Option<u8> {
    match vk {
        VK_LSHIFT | VK_RSHIFT => Some(VK_SHIFT),
        VK_LCONTROL | VK_RCONTROL => Some(VK_CONTROL),
        VK_LMENU | VK_RMENU => Some(VK_MENU),
        _ => None,
    }
}

/// Whether a key press's text should be typed given the held modifiers. winit reports the plain letter for
/// Ctrl+key (Win32 WM_CHAR gives a control code), so shortcuts like Ctrl+A would type it; AltGr arrives as
/// Ctrl+Alt and must still type.
pub fn types_text(ctrl: bool, alt: bool) -> bool {
    !ctrl || alt
}
