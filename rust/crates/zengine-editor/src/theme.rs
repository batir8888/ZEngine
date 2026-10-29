//! The editor's look: one palette of named colours (design tokens) shared by the style sheets of every editor
//! window, as USS variables (`var(--bg-panel)`), and by code that paints, as [`Col32`] constants.
//!
//! [`crate::host::editor_sheet`] declares the variables on every editor panel's root, together with the variables of
//! the built-in dark theme (`--window`, `--button`, ...) mapped onto the palette: stock controls follow it, while
//! games and the UI Builder's preview keep the stock themes. [`CONTROLS_USS`] reshapes stock controls for the editor.
//!
//! The palette is slate, cool and dark, after the ZEngine mark (a slate tile with a cyan-to-violet Z); the accent is
//! the blue in the middle of that gradient.

use crate::gui::{Col32, rgb, rgba};

// Surfaces, darkest first.
/// Behind everything: the title bar, the status bar and the gaps between docked windows.
pub const BG_APP: Col32 = rgb(0x0F, 0x11, 0x15);
/// Tab strips, floating window frames, the Start screen.
pub const BG_CHROME: Col32 = rgb(0x16, 0x18, 0x1D);
/// Wells inside a window: lists in forms, the recent projects list.
pub const BG_SUNKEN: Col32 = rgb(0x18, 0x1A, 0x1F);
/// Code views, the console's text.
pub const BG_CODE: Col32 = rgb(0x13, 0x15, 0x19);
/// A window's content.
pub const BG_PANEL: Col32 = rgb(0x1D, 0x20, 0x26);
/// Toolbars, section and table headers.
pub const BG_HEADER: Col32 = rgb(0x23, 0x26, 0x2D);
/// Hovered headers and rows, raised blocks.
pub const BG_RAISED: Col32 = rgb(0x2B, 0x2F, 0x37);
/// Menus, popups, tooltips.
pub const BG_POPUP: Col32 = rgb(0x25, 0x28, 0x2F);
/// Hover and press overlays of flat buttons (title bar, status bar, tabs).
pub const BG_HOVER: Col32 = rgba(255, 255, 255, 15);
pub const BG_PRESSED: Col32 = rgba(255, 255, 255, 26);

// Lines.
pub const LINE: Col32 = rgb(0x2C, 0x30, 0x38);
pub const LINE_SOFT: Col32 = rgb(0x25, 0x28, 0x2F);
pub const LINE_STRONG: Col32 = rgb(0x3B, 0x40, 0x4A);

// Text.
pub const TEXT: Col32 = rgb(0xC4, 0xC9, 0xD2);
pub const TEXT_STRONG: Col32 = rgb(0xEE, 0xF1, 0xF5);
/// Field labels, inactive tab titles.
pub const TEXT_LABEL: Col32 = rgb(0xA6, 0xAD, 0xB9);
/// Secondary text: hints, paths, counters.
pub const TEXT_MUTED: Col32 = rgb(0x86, 0x8E, 0x9B);
/// Placeholders, empty states.
pub const TEXT_DIM: Col32 = rgb(0x64, 0x6B, 0x77);

// Accent: focus, progress, the active tab, selection.
pub const ACCENT: Col32 = rgb(0x4C, 0x8B, 0xF5);
pub const ACCENT_HOVER: Col32 = rgb(0x6A, 0x9F, 0xF7);
/// Accent text and thin marks on dark surfaces (links, drop carets).
pub const ACCENT_STRONG: Col32 = rgb(0x8D, 0xB8, 0xFF);
/// Surfaces tinted by the accent (a maximized window's tab strip, drop targets).
pub const ACCENT_TINT: Col32 = rgb(0x1E, 0x2B, 0x44);
pub const ACCENT_SOFT: Col32 = rgba(76, 139, 245, 56);
pub const SELECTION: Col32 = rgb(0x2B, 0x4A, 0x80);
pub const SELECTION_HOVER: Col32 = rgb(0x33, 0x55, 0x8E);

// The brand gradient (the Z of the logo).
pub const BRAND_CYAN: Col32 = rgb(0x22, 0xD3, 0xEE);
pub const BRAND_VIOLET: Col32 = rgb(0xA8, 0x55, 0xF7);

// Controls.
pub const BUTTON: Col32 = rgb(0x2C, 0x30, 0x38);
pub const BUTTON_HOVER: Col32 = rgb(0x36, 0x3B, 0x45);
/// Pressed buttons and "on" toggle buttons.
pub const BUTTON_PRESSED: Col32 = rgb(0x2D, 0x47, 0x77);
pub const INPUT: Col32 = rgb(0x15, 0x17, 0x1B);
pub const INPUT_BORDER: Col32 = rgb(0x2E, 0x32, 0x3A);
pub const INPUT_HOVER: Col32 = rgb(0x47, 0x4D, 0x59);
pub const THUMB: Col32 = rgb(0x3A, 0x3F, 0x49);
pub const THUMB_HOVER: Col32 = rgb(0x4B, 0x51, 0x5D);
pub const TRACK: Col32 = rgb(0x34, 0x39, 0x43);
pub const DRAGGER: Col32 = rgb(0xD3, 0xD8, 0xE0);

// States.
pub const OK: Col32 = rgb(0x5F, 0xCB, 0x7E);
pub const OK_TINT: Col32 = rgb(0x1E, 0x36, 0x29);
pub const WARN: Col32 = rgb(0xF2, 0xC1, 0x4E);
pub const WARN_TINT: Col32 = rgb(0x3A, 0x31, 0x1E);
pub const ERROR: Col32 = rgb(0xFF, 0x6B, 0x60);
pub const ERROR_TINT: Col32 = rgb(0x45, 0x22, 0x20);
/// Destructive actions (the window's close button).
pub const DANGER: Col32 = rgb(0xD9, 0x42, 0x3A);
pub const DANGER_PRESSED: Col32 = rgb(0xB0, 0x35, 0x2E);

// Play mode tints the chrome.
pub const PLAY_TINT: Col32 = rgb(0x16, 0x1C, 0x33);
pub const PLAY_BAR: Col32 = rgb(0x1C, 0x24, 0x40);

/// Every token: (variable name without `--`, colour). The built-in dark theme's names come last.
pub const TOKENS: &[(&str, Col32)] = &[
    ("bg-app", BG_APP),
    ("bg-chrome", BG_CHROME),
    ("bg-sunken", BG_SUNKEN),
    ("bg-code", BG_CODE),
    ("bg-panel", BG_PANEL),
    ("bg-header", BG_HEADER),
    ("bg-raised", BG_RAISED),
    ("bg-popup", BG_POPUP),
    ("bg-hover", BG_HOVER),
    ("bg-pressed", BG_PRESSED),
    ("line", LINE),
    ("line-soft", LINE_SOFT),
    ("line-strong", LINE_STRONG),
    ("text-label", TEXT_LABEL),
    ("text-muted", TEXT_MUTED),
    ("text-dim", TEXT_DIM),
    ("accent", ACCENT),
    ("accent-hover", ACCENT_HOVER),
    ("accent-strong", ACCENT_STRONG),
    ("accent-tint", ACCENT_TINT),
    ("accent-soft", ACCENT_SOFT),
    ("selection-hover", SELECTION_HOVER),
    ("brand-cyan", BRAND_CYAN),
    ("brand-violet", BRAND_VIOLET),
    ("ok", OK),
    ("ok-tint", OK_TINT),
    ("warn", WARN),
    ("warn-tint", WARN_TINT),
    ("error", ERROR),
    ("error-tint", ERROR_TINT),
    ("danger", DANGER),
    ("danger-pressed", DANGER_PRESSED),
    ("play-tint", PLAY_TINT),
    ("play-bar", PLAY_BAR),
    // The dark theme's variables (zengine_ui::uitk::theme).
    ("text", TEXT),
    ("text-strong", TEXT_STRONG),
    ("window", BG_PANEL),
    ("border", LINE),
    ("button", BUTTON),
    ("button-hover", BUTTON_HOVER),
    ("button-pressed", BUTTON_PRESSED),
    ("input", INPUT),
    ("input-border", INPUT_BORDER),
    ("input-hover", INPUT_HOVER),
    ("focus", ACCENT),
    ("selection", SELECTION),
    ("row-hover", rgba(255, 255, 255, 10)),
    ("row-alt", rgba(255, 255, 255, 5)),
    ("menu", BG_POPUP),
    ("menu-hover", SELECTION),
    ("scroller", rgba(0, 0, 0, 0)),
    ("thumb", THUMB),
    ("thumb-hover", THUMB_HOVER),
    ("track", TRACK),
    ("dragger", DRAGGER),
    ("dragger-hover", rgb(0xFF, 0xFF, 0xFF)),
    ("box", BG_HEADER),
    ("header", BG_HEADER),
];

/// USS text of a colour: `#RRGGBB`, or `rgba(r, g, b, a)` when it is translucent.
pub fn uss_color(c: Col32) -> String {
    let (r, g, b, a) = (c & 0xFF, (c >> 8) & 0xFF, (c >> 16) & 0xFF, c >> 24);
    if a == 255 {
        format!("#{r:02X}{g:02X}{b:02X}")
    } else {
        format!("rgba({r}, {g}, {b}, {})", (a as f32 / 255.0 * 1000.0).round() / 1000.0)
    }
}

/// The palette as USS variable declarations (`--bg-app: #0F1115; ...`).
pub fn variables() -> String {
    TOKENS.iter().map(|(name, c)| format!("--{name}: {}; ", uss_color(*c))).collect()
}

/// A colour as the renderer's clear colour (sRGB components).
pub fn clear_color(c: Col32) -> [f32; 4] {
    let ch = |s: u32| ((c >> s) & 0xFF) as f32 / 255.0;
    [ch(0), ch(8), ch(16), ch(24)]
}

/// Stock controls reshaped for the editor: rounder corners, accent focus and checked states, slim scroll bars.
pub const CONTROLS_USS: &str = r#"
.unity-editor-panel .unity-button { border-radius: 4px; border-color: var(--line-strong); }
.unity-editor-panel .unity-button:hover { border-color: var(--input-hover); }
.unity-editor-panel .unity-button:active { border-color: var(--accent); }
.unity-editor-panel .unity-text-input { border-radius: 4px; }
.unity-editor-panel .unity-base-popup-field__input { border-radius: 4px; border-color: var(--line-strong); }
.unity-editor-panel .unity-color-field__input { border-radius: 4px; }
.unity-editor-panel .unity-toggle__checkmark { color: #FFFFFF; border-radius: 4px; }
.unity-editor-panel .unity-toggle__checkmark:checked { background-color: var(--accent); border-color: var(--accent); }
.unity-editor-panel .unity-toggle__checkmark:checked:hover { background-color: var(--accent-hover); border-color: var(--accent-hover); }
.unity-editor-panel .unity-foldout__toggle .unity-toggle__checkmark,
.unity-editor-panel .unity-foldout__toggle .unity-toggle__checkmark:checked { background-color: rgba(0, 0, 0, 0); color: var(--text-label); }
.unity-editor-panel .unity-radio-button__checkmark-background { color: var(--accent); }
.unity-editor-panel .unity-base-slider__tracker { background-color: var(--track); }
.unity-editor-panel .unity-base-slider__dragger { border-color: var(--bg-app); }
.unity-editor-panel .unity-progress-bar__background { border-radius: 4px; }
.unity-editor-panel .unity-progress-bar__progress { border-radius: 3px; }
.unity-editor-panel .unity-scroller--vertical { width: 9px; }
.unity-editor-panel .unity-scroller--horizontal { height: 9px; }
.unity-editor-panel .unity-scroller__dragger { border-radius: 3px; }
.unity-editor-panel .unity-collection-view__item--selected { color: var(--text-strong); }
.unity-editor-panel .unity-base-dropdown { border-radius: 6px; padding: 4px; border-color: var(--line-strong); }
.unity-editor-panel .unity-base-dropdown__item { border-radius: 4px; }
.unity-editor-panel .unity-base-dropdown__item:hover, .unity-editor-panel .unity-base-dropdown__item--hot { color: var(--text-strong); }
.unity-editor-panel .unity-base-dropdown__shortcut { color: var(--text-muted); }
.unity-editor-panel .unity-base-dropdown__separator { background-color: var(--line-strong); margin: 4px 6px; }
.unity-editor-panel .unity-help-box { border-radius: 6px; border-color: var(--line); }
.unity-editor-panel .unity-tab__header { border-radius: 4px 4px 0 0; }
"#;
