//! The editor's look: one palette of named colours (design tokens) shared by the style sheets of every editor
//! window, as USS variables (`var(--bg-panel)`), and by code that paints ([`color`]), plus the shapes (corner radii,
//! field height, scroll bar width) as USS variables too.
//!
//! [`crate::host::editor_sheet`] declares the variables on every editor panel's root, together with the variables of
//! the built-in dark theme (`--window`, `--button`, ...) mapped onto the palette: stock controls follow it, while
//! games and the UI Builder's preview keep the stock themes. [`CONTROLS_USS`] reshapes stock controls for the editor.
//!
//! Three themes ship ([`THEMES`]): Original, slate, cool and dark, after the ZEngine mark (a slate tile with a
//! cyan-to-violet Z; the accent is the blue in the middle of that gradient); Dark, the neutral greys of the classic
//! editor a step darker; Light. The user picks one in Preferences > Appearance and may change any colour of it and
//! the shapes (Preferences > Customization); [`set`] makes a look current, and editor panels restyle on their next
//! frame.

use std::cell::{Cell, RefCell};

use crate::gui::{Col32, rgb, rgba};

/// The built-in themes, in the order of [`Token::colors`].
pub const THEMES: [&str; 3] = ["Original", "Dark", "Light"];

/// A palette entry: the USS variable `--name` and its colour in each of [`THEMES`].
pub struct Token {
    pub name: &'static str,
    /// The group and label in Preferences.
    pub group: &'static str,
    pub label: &'static str,
    pub colors: [Col32; 3],
}

const fn tok(name: &'static str, group: &'static str, label: &'static str, colors: [Col32; 3]) -> Token {
    Token { name, group, label, colors }
}

const SURFACES: &str = "Surfaces";
const LINES: &str = "Lines";
const TEXT: &str = "Text";
const ACCENT: &str = "Accent";
const CONTROLS: &str = "Controls";
const LISTS: &str = "Lists and scroll bars";
const STATES: &str = "States";
const CANVAS: &str = "Graphs and timelines";
const PLAY: &str = "Play mode";

/// Every token, by group: [Original, Dark, Light].
#[rustfmt::skip]
pub const TOKENS: &[Token] = &[
    // Surfaces, darkest first (in the dark themes).
    tok("bg-app", SURFACES, "App (title bar, status bar, gaps)", [rgb(0x0F, 0x11, 0x15), rgb(0x16, 0x16, 0x16), rgb(0xD5, 0xD9, 0xDF)]),
    tok("bg-chrome", SURFACES, "Tab strips and frames", [rgb(0x16, 0x18, 0x1D), rgb(0x21, 0x21, 0x21), rgb(0xE3, 0xE6, 0xEA)]),
    tok("bg-sunken", SURFACES, "Wells (lists in forms)", [rgb(0x18, 0x1A, 0x1F), rgb(0x28, 0x28, 0x28), rgb(0xEC, 0xEE, 0xF1)]),
    tok("bg-code", SURFACES, "Code and console text", [rgb(0x13, 0x15, 0x19), rgb(0x1E, 0x1E, 0x1E), rgb(0xFA, 0xFB, 0xFC)]),
    tok("bg-panel", SURFACES, "Window content", [rgb(0x1D, 0x20, 0x26), rgb(0x30, 0x30, 0x30), rgb(0xF5, 0xF6, 0xF8)]),
    tok("bg-header", SURFACES, "Toolbars and headers", [rgb(0x23, 0x26, 0x2D), rgb(0x37, 0x37, 0x37), rgb(0xEA, 0xEC, 0xEF)]),
    tok("bg-raised", SURFACES, "Raised blocks, hovered headers", [rgb(0x2B, 0x2F, 0x37), rgb(0x40, 0x40, 0x40), rgb(0xDF, 0xE2, 0xE7)]),
    tok("bg-popup", SURFACES, "Menus, popups, tooltips", [rgb(0x25, 0x28, 0x2F), rgb(0x2A, 0x2A, 0x2A), rgb(0xFF, 0xFF, 0xFF)]),
    tok("shadow", SURFACES, "Shadows of menus and floating windows", [rgba(0, 0, 0, 120), rgba(0, 0, 0, 120), rgba(0x1A, 0x22, 0x30, 46)]),
    // Hover and press overlays of flat buttons on bars (title bar, status bar, tabs): translucent.
    tok("bg-hover", SURFACES, "Hover overlay", [rgba(255, 255, 255, 15), rgba(255, 255, 255, 15), rgba(0, 0, 0, 13)]),
    tok("bg-pressed", SURFACES, "Pressed overlay", [rgba(255, 255, 255, 26), rgba(255, 255, 255, 26), rgba(0, 0, 0, 23)]),
    tok("line", LINES, "Borders", [rgb(0x2C, 0x30, 0x38), rgb(0x1F, 0x1F, 0x1F), rgb(0xD2, 0xD6, 0xDC)]),
    tok("line-soft", LINES, "Soft borders", [rgb(0x25, 0x28, 0x2F), rgb(0x29, 0x29, 0x29), rgb(0xE2, 0xE5, 0xE9)]),
    tok("line-strong", LINES, "Strong borders (buttons, popups)", [rgb(0x3B, 0x40, 0x4A), rgb(0x18, 0x18, 0x18), rgb(0xBC, 0xC2, 0xCB)]),
    tok("text", TEXT, "Text", [rgb(0xC4, 0xC9, 0xD2), rgb(0xC8, 0xC8, 0xC8), rgb(0x2A, 0x2F, 0x37)]),
    tok("text-strong", TEXT, "Strong text (titles, values)", [rgb(0xEE, 0xF1, 0xF5), rgb(0xEE, 0xEE, 0xEE), rgb(0x0E, 0x11, 0x16)]),
    tok("text-label", TEXT, "Labels, inactive tabs", [rgb(0xA6, 0xAD, 0xB9), rgb(0xAA, 0xAA, 0xAA), rgb(0x4A, 0x51, 0x5C)]),
    tok("text-muted", TEXT, "Secondary text", [rgb(0x86, 0x8E, 0x9B), rgb(0x8C, 0x8C, 0x8C), rgb(0x6A, 0x71, 0x7C)]),
    tok("text-dim", TEXT, "Placeholders", [rgb(0x64, 0x6B, 0x77), rgb(0x6C, 0x6C, 0x6C), rgb(0x98, 0x9E, 0xA7)]),
    tok("on-accent", TEXT, "Text on accent", [rgb(0xFF, 0xFF, 0xFF), rgb(0xFF, 0xFF, 0xFF), rgb(0xFF, 0xFF, 0xFF)]),
    // Accent: focus, progress, the active tab, selection.
    tok("accent", ACCENT, "Accent", [rgb(0x4C, 0x8B, 0xF5), rgb(0x3A, 0x79, 0xBB), rgb(0x2F, 0x6F, 0xE4)]),
    tok("accent-hover", ACCENT, "Accent, hovered", [rgb(0x6A, 0x9F, 0xF7), rgb(0x4A, 0x8A, 0xCE), rgb(0x4A, 0x83, 0xEA)]),
    tok("accent-strong", ACCENT, "Accent text and marks (links, carets)", [rgb(0x8D, 0xB8, 0xFF), rgb(0x7F, 0xB4, 0xEE), rgb(0x1D, 0x58, 0xC4)]),
    tok("accent-tint", ACCENT, "Accent-tinted surfaces (drop targets)", [rgb(0x1E, 0x2B, 0x44), rgb(0x23, 0x30, 0x3D), rgb(0xDB, 0xE6, 0xFA)]),
    tok("accent-soft", ACCENT, "Accent wash", [rgba(76, 139, 245, 56), rgba(58, 121, 187, 64), rgba(47, 111, 228, 46)]),
    tok("selection", ACCENT, "Selection", [rgb(0x2B, 0x4A, 0x80), rgb(0x2C, 0x5D, 0x87), rgb(0xC6, 0xD9, 0xFA)]),
    tok("selection-hover", ACCENT, "Selection, hovered", [rgb(0x33, 0x55, 0x8E), rgb(0x34, 0x69, 0x96), rgb(0xB6, 0xCE, 0xF7)]),
    // The brand gradient (the Z of the logo).
    tok("brand-cyan", ACCENT, "Logo gradient start", [rgb(0x22, 0xD3, 0xEE), rgb(0x22, 0xD3, 0xEE), rgb(0x06, 0xB6, 0xD4)]),
    tok("brand-violet", ACCENT, "Logo gradient end", [rgb(0xA8, 0x55, 0xF7), rgb(0xA8, 0x55, 0xF7), rgb(0x93, 0x33, 0xEA)]),
    tok("button", CONTROLS, "Button", [rgb(0x2C, 0x30, 0x38), rgb(0x4A, 0x4A, 0x4A), rgb(0xFF, 0xFF, 0xFF)]),
    tok("button-hover", CONTROLS, "Button, hovered", [rgb(0x36, 0x3B, 0x45), rgb(0x55, 0x55, 0x55), rgb(0xF0, 0xF2, 0xF5)]),
    // Pressed buttons and "on" toggle buttons.
    tok("button-pressed", CONTROLS, "Button, pressed or on", [rgb(0x2D, 0x47, 0x77), rgb(0x46, 0x60, 0x7C), rgb(0xC6, 0xD9, 0xFA)]),
    tok("input", CONTROLS, "Field", [rgb(0x15, 0x17, 0x1B), rgb(0x24, 0x24, 0x24), rgb(0xFF, 0xFF, 0xFF)]),
    tok("input-border", CONTROLS, "Field border", [rgb(0x2E, 0x32, 0x3A), rgb(0x1A, 0x1A, 0x1A), rgb(0xC3, 0xC9, 0xD2)]),
    tok("input-hover", CONTROLS, "Field border, hovered", [rgb(0x47, 0x4D, 0x59), rgb(0x60, 0x60, 0x60), rgb(0x8E, 0x96, 0xA3)]),
    tok("track", CONTROLS, "Slider track", [rgb(0x34, 0x39, 0x43), rgb(0x52, 0x52, 0x52), rgb(0xCD, 0xD2, 0xD9)]),
    tok("dragger", CONTROLS, "Slider knob", [rgb(0xD3, 0xD8, 0xE0), rgb(0xA6, 0xA6, 0xA6), rgb(0xFF, 0xFF, 0xFF)]),
    tok("dragger-hover", CONTROLS, "Slider knob, hovered", [rgb(0xFF, 0xFF, 0xFF), rgb(0xC4, 0xC4, 0xC4), rgb(0xF0, 0xF2, 0xF5)]),
    tok("row-hover", LISTS, "Row, hovered", [rgba(255, 255, 255, 10), rgba(255, 255, 255, 13), rgba(0, 0, 0, 11)]),
    tok("row-alt", LISTS, "Alternate rows", [rgba(255, 255, 255, 5), rgba(255, 255, 255, 6), rgba(0, 0, 0, 6)]),
    tok("scroller", LISTS, "Scroll bar", [rgba(0, 0, 0, 0), rgba(0, 0, 0, 0), rgba(0, 0, 0, 0)]),
    tok("thumb", LISTS, "Scroll bar thumb", [rgb(0x3A, 0x3F, 0x49), rgb(0x55, 0x55, 0x55), rgb(0xBF, 0xC5, 0xCE)]),
    tok("thumb-hover", LISTS, "Scroll bar thumb, hovered", [rgb(0x4B, 0x51, 0x5D), rgb(0x66, 0x66, 0x66), rgb(0xA4, 0xAC, 0xB7)]),
    tok("ok", STATES, "Success", [rgb(0x5F, 0xCB, 0x7E), rgb(0x6F, 0xCF, 0x84), rgb(0x1F, 0x8A, 0x4C)]),
    tok("ok-tint", STATES, "Success background", [rgb(0x1E, 0x36, 0x29), rgb(0x26, 0x3A, 0x2C), rgb(0xDC, 0xF1, 0xE3)]),
    tok("warn", STATES, "Warning", [rgb(0xF2, 0xC1, 0x4E), rgb(0xF2, 0xC1, 0x4E), rgb(0x9E, 0x67, 0x00)]),
    tok("warn-tint", STATES, "Warning background", [rgb(0x3A, 0x31, 0x1E), rgb(0x3D, 0x35, 0x22), rgb(0xFB, 0xEE, 0xD0)]),
    tok("error", STATES, "Error", [rgb(0xFF, 0x6B, 0x60), rgb(0xFF, 0x6E, 0x64), rgb(0xCC, 0x30, 0x26)]),
    tok("error-tint", STATES, "Error background", [rgb(0x45, 0x22, 0x20), rgb(0x48, 0x26, 0x24), rgb(0xFA, 0xDD, 0xDA)]),
    // Destructive actions (the window's close button).
    tok("danger", STATES, "Destructive action", [rgb(0xD9, 0x42, 0x3A), rgb(0xC4, 0x2B, 0x1C), rgb(0xD9, 0x42, 0x3A)]),
    tok("danger-pressed", STATES, "Destructive action, pressed", [rgb(0xB0, 0x35, 0x2E), rgb(0xA0, 0x23, 0x17), rgb(0xB0, 0x35, 0x2E)]),
    // Painted work areas: graphs, timelines, curves, tile palettes.
    tok("canvas", CANVAS, "Background", [rgb(0x1C, 0x1D, 0x21), rgb(0x24, 0x24, 0x24), rgb(0xC9, 0xCD, 0xD3)]),
    tok("canvas-grid", CANVAS, "Grid", [rgb(0x28, 0x2A, 0x2F), rgb(0x2F, 0x2F, 0x2F), rgb(0xBC, 0xC1, 0xC8)]),
    tok("canvas-ruler", CANVAS, "Ruler and track rows", [rgb(0x28, 0x2A, 0x30), rgb(0x30, 0x30, 0x30), rgb(0xDD, 0xE0, 0xE5)]),
    tok("canvas-text", CANVAS, "Ruler text", [rgb(0xAA, 0xAC, 0xB4), rgb(0xAA, 0xAA, 0xAA), rgb(0x4A, 0x51, 0x5C)]),
    // Play mode tints the chrome.
    tok("play-tint", PLAY, "Chrome", [rgb(0x16, 0x1C, 0x33), rgb(0x1D, 0x26, 0x35), rgb(0xC4, 0xD3, 0xEF)]),
    tok("play-bar", PLAY, "Tab strips", [rgb(0x1C, 0x24, 0x40), rgb(0x26, 0x30, 0x3F), rgb(0xD1, 0xDD, 0xF4)]),
];

/// Variables of the built-in dark theme (zengine_ui::uitk::theme) that follow a token: (variable, token). The rest
/// of its variables (`--text`, `--button`, ...) are tokens themselves.
pub const ALIASES: &[(&str, &str)] = &[
    ("window", "bg-panel"),
    ("border", "line"),
    ("focus", "accent"),
    ("menu", "bg-popup"),
    ("menu-hover", "selection"),
    ("box", "bg-header"),
    ("header", "bg-header"),
];

/// Corner radii and sizes of the editor's controls (pixels).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shape {
    /// Buttons, fields, check boxes (`--radius`; small marks use `--radius-small`, one less).
    pub radius: f32,
    /// The top corners of tabs (`--radius-tab`).
    pub tab_radius: f32,
    /// Menus, popups, cards, groups (`--radius-panel`; floating windows use `--radius-large`, two more).
    pub panel_radius: f32,
    /// The height of fields and buttons.
    pub control_height: f32,
    /// The height of tree rows (the Hierarchy and the Project folders; [`row_height`]).
    pub row_height: f32,
    /// The space above and below each field (`--spacing`).
    pub spacing: f32,
    /// The thickness of scroll bars (`--scrollbar`).
    pub scrollbar: f32,
}

impl Default for Shape {
    fn default() -> Shape {
        Shape {
            radius: 4.0,
            tab_radius: 5.0,
            panel_radius: 6.0,
            control_height: 20.0,
            row_height: 22.0,
            spacing: 2.0,
            scrollbar: 9.0,
        }
    }
}

impl Shape {
    /// Values clamped to what the editor lays out well.
    pub fn clamped(self) -> Shape {
        Shape {
            radius: self.radius.clamp(0.0, 9.0),
            tab_radius: self.tab_radius.clamp(0.0, 12.0),
            panel_radius: self.panel_radius.clamp(0.0, 14.0),
            control_height: self.control_height.clamp(16.0, 28.0),
            row_height: self.row_height.clamp(16.0, 30.0),
            spacing: self.spacing.clamp(0.0, 6.0),
            scrollbar: self.scrollbar.clamp(5.0, 16.0),
        }
    }
}

/// A look: one of [`THEMES`] with its colours (one per [`TOKENS`], the theme's own unless changed) and shapes.
#[derive(Clone, Debug, PartialEq)]
pub struct Look {
    pub theme: usize,
    pub colors: Vec<Col32>,
    pub shape: Shape,
}

impl Look {
    /// A built-in theme as it ships.
    pub fn new(theme: usize) -> Look {
        let theme = theme.min(THEMES.len() - 1);
        Look { theme, colors: preset_colors(theme), shape: Shape::default() }
    }

    /// The colour of token `name` (magenta for an unknown name).
    pub fn color(&self, name: &str) -> Col32 {
        token_index(name).map_or(rgb(0xFF, 0x00, 0xFF), |i| self.colors[i])
    }

    /// The look as USS variable declarations (`--bg-app: #0F1115; ...`): the tokens, the dark theme's aliases and
    /// the shapes.
    pub fn variables(&self) -> String {
        let mut s: String =
            TOKENS.iter().zip(&self.colors).map(|(t, c)| format!("--{}: {}; ", t.name, uss_color(*c))).collect();
        for (alias, name) in ALIASES {
            s += &format!("--{alias}: {}; ", uss_color(self.color(name)));
        }
        let sh = self.shape.clamped();
        let px = |v: f32| format!("{}px", v.round().max(0.0));
        s += &format!(
            "--radius-small: {}; --radius: {}; --radius-tab: {}; --radius-panel: {}; --radius-large: {}; \
             --scrollbar: {}; --row-height: {}; --spacing: {}; ",
            px(sh.radius - 1.0),
            px(sh.radius),
            px(sh.tab_radius),
            px(sh.panel_radius),
            px(sh.panel_radius + 2.0),
            px(sh.scrollbar),
            px(sh.row_height),
            px(sh.spacing)
        );
        s
    }
}

/// The colours of built-in theme `theme`, in the order of [`TOKENS`].
pub fn preset_colors(theme: usize) -> Vec<Col32> {
    TOKENS.iter().map(|t| t.colors[theme.min(THEMES.len() - 1)]).collect()
}

pub fn token_index(name: &str) -> Option<usize> {
    TOKENS.iter().position(|t| t.name == name)
}

thread_local! {
    static CURRENT: RefCell<Look> = RefCell::new(Look::new(0));
    static GENERATION: Cell<u64> = const { Cell::new(0) };
}

/// Makes `look` the editor's look; editor panels pick it up on their next frame.
pub fn set(look: Look) {
    CURRENT.with(|c| {
        if *c.borrow() != look {
            *c.borrow_mut() = look;
            GENERATION.with(|g| g.set(g.get() + 1));
        }
    });
}

/// Calls `f` with the current look.
pub fn with<R>(f: impl FnOnce(&Look) -> R) -> R {
    CURRENT.with(|c| f(&c.borrow()))
}

/// Counts changes of the look (style sheets built from it are stale when it moved on).
pub fn generation() -> u64 {
    GENERATION.with(Cell::get)
}

/// The current colour of token `name`, for code that paints.
/// The current look's tree and list row height.
pub fn row_height() -> f32 {
    with(|l| l.shape.clamped().row_height.round())
}

pub fn color(name: &str) -> Col32 {
    with(|l| l.color(name))
}

/// The current look as USS variable declarations.
pub fn variables() -> String {
    with(Look::variables)
}

/// USS text of a colour: `#RRGGBB`, or `rgba(r, g, b, a)` when it is translucent.
pub fn uss_color(c: Col32) -> String {
    let (r, g, b, a) = (c & 0xFF, (c >> 8) & 0xFF, (c >> 16) & 0xFF, c >> 24);
    if a == 255 {
        format!("#{r:02X}{g:02X}{b:02X}")
    } else {
        format!("rgba({r}, {g}, {b}, {})", (a as f32 / 255.0 * 1000.0).round() / 1000.0)
    }
}

/// Parses `#RRGGBB` / `#RRGGBBAA` (as [`uss_color`] and the preferences file write colours).
pub fn parse_color(s: &str) -> Option<Col32> {
    let h = s.strip_prefix('#')?;
    if !(h.len() == 6 || h.len() == 8) || !h.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let ch = |i: usize| u32::from_str_radix(&h[i..i + 2], 16).ok();
    let a = if h.len() == 8 { ch(6)? } else { 255 };
    Some(rgba(ch(0)?, ch(2)?, ch(4)?, a))
}

/// `#RRGGBB`, or `#RRGGBBAA` when translucent (the preferences file).
pub fn hex_color(c: Col32) -> String {
    let (r, g, b, a) = (c & 0xFF, (c >> 8) & 0xFF, (c >> 16) & 0xFF, c >> 24);
    if a == 255 { format!("#{r:02X}{g:02X}{b:02X}") } else { format!("#{r:02X}{g:02X}{b:02X}{a:02X}") }
}

/// A colour as the renderer's clear colour (sRGB components).
pub fn clear_color(c: Col32) -> [f32; 4] {
    let ch = |s: u32| ((c >> s) & 0xFF) as f32 / 255.0;
    [ch(0), ch(8), ch(16), ch(24)]
}

/// Stock controls reshaped for the editor: rounder corners, accent focus and checked states, slim scroll bars.
pub const CONTROLS_USS: &str = r#"
.unity-editor-panel .unity-button { border-radius: var(--radius); border-color: var(--line-strong); }
.unity-editor-panel .unity-button:hover { border-color: var(--input-hover); }
.unity-editor-panel .unity-button:active { border-color: var(--accent); }
.unity-editor-panel .unity-text-input { border-radius: var(--radius); }
.unity-editor-panel .unity-base-popup-field__input { border-radius: var(--radius); border-color: var(--line-strong); }
.unity-editor-panel .unity-color-field__input { border-radius: var(--radius); }
.unity-editor-panel .unity-toggle__checkmark { color: var(--on-accent); border-radius: var(--radius); }
.unity-editor-panel .unity-toggle__checkmark:checked { background-color: var(--accent); border-color: var(--accent); }
.unity-editor-panel .unity-toggle__checkmark:checked:hover { background-color: var(--accent-hover); border-color: var(--accent-hover); }
.unity-editor-panel .unity-foldout__toggle .unity-toggle__checkmark,
.unity-editor-panel .unity-foldout__toggle .unity-toggle__checkmark:checked { background-color: rgba(0, 0, 0, 0); color: var(--text-label); }
.unity-editor-panel .unity-radio-button__checkmark-background { color: var(--accent); }
.unity-editor-panel .unity-base-slider__tracker { background-color: var(--track); }
.unity-editor-panel .unity-base-slider__dragger { border-color: var(--bg-app); }
.unity-editor-panel .unity-progress-bar__background { border-radius: var(--radius); }
.unity-editor-panel .unity-progress-bar__progress { border-radius: var(--radius-small); }
.unity-editor-panel .unity-scroller--vertical { width: var(--scrollbar); }
.unity-editor-panel .unity-scroller--horizontal { height: var(--scrollbar); }
.unity-editor-panel .unity-scroller__dragger { border-radius: var(--radius-small); }
.unity-editor-panel .unity-collection-view__item--selected { color: var(--text-strong); }
.unity-editor-panel .unity-base-dropdown { border-radius: var(--radius-panel); padding: 4px; border-color: var(--line-strong); box-shadow: 0 6px 14px var(--shadow); }
.unity-editor-panel .unity-base-dropdown__item { border-radius: var(--radius); }
.unity-editor-panel .unity-base-dropdown__item:hover, .unity-editor-panel .unity-base-dropdown__item--hot { color: var(--text-strong); }
.unity-editor-panel .unity-base-dropdown__shortcut { color: var(--text-muted); }
.unity-editor-panel .unity-base-dropdown__separator { background-color: var(--line-strong); margin: 4px 6px; }
.unity-editor-panel .unity-help-box { border-radius: var(--radius-panel); border-color: var(--line); }
.unity-editor-panel .unity-tab__header { border-radius: var(--radius) var(--radius) 0 0; }
.unity-editor-panel .unity-button, .unity-editor-panel .unity-base-dropdown__item, .unity-editor-panel .unity-collection-view__item,
.unity-editor-panel .unity-toggle__checkmark, .unity-editor-panel .unity-base-text-field__input {
    transition: background-color 0.12s ease-out, border-color 0.12s ease-out;
}
"#;
