//! USS: tokenizer, style sheet parser, selector matching, computed styles, the cascade and transitions
//! (UITKStyle.cpp).

use std::cell::OnceCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{LazyLock, RwLock};

use zengine_assets::AssetDatabase;
use zengine_core::{FastMap, FastSet};
use zengine_math::{Color, RAD2DEG, Vec2};

use super::element::{Element, NodeData, node_of};
use super::util::{fmt_g, strtof};

// ------------------------------------------------------------------ lengths and tokens

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Unit {
    #[default]
    Undefined,
    Auto,
    None,
    Px,
    Percent,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Length {
    pub v: f32,
    pub unit: Unit,
}

impl Length {
    pub const fn px(v: f32) -> Self {
        Self { v, unit: Unit::Px }
    }
    pub const fn pct(v: f32) -> Self {
        Self { v, unit: Unit::Percent }
    }
    pub const fn auto() -> Self {
        Self { v: 0.0, unit: Unit::Auto }
    }
    pub const fn none() -> Self {
        Self { v: 0.0, unit: Unit::None }
    }
    pub fn resolve(&self, reference: f32) -> f32 {
        match self.unit {
            Unit::Percent => self.v * reference * 0.01,
            Unit::Px => self.v,
            _ => 0.0,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TokenType {
    #[default]
    Ident,
    Number,
    Dimension,
    Percent,
    Hash,
    String,
    Function,
    Comma,
    Slash,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Token {
    pub ty: TokenType,
    /// Identifier, hash digits, string contents, unit, function name.
    pub text: String,
    pub num: f32,
    /// Function arguments.
    pub args: Vec<Token>,
}

// ------------------------------------------------------------------ properties

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[repr(u16)]
pub enum Prop {
    Display,
    Visibility,
    Overflow,
    Position,
    Left,
    Top,
    Right,
    Bottom,
    Width,
    Height,
    MinWidth,
    MinHeight,
    MaxWidth,
    MaxHeight,
    FlexDirection,
    FlexWrap,
    FlexGrow,
    FlexShrink,
    FlexBasis,
    AlignItems,
    AlignSelf,
    AlignContent,
    JustifyContent,
    MarginLeft,
    MarginTop,
    MarginRight,
    MarginBottom,
    PaddingLeft,
    PaddingTop,
    PaddingRight,
    PaddingBottom,
    BorderLeftWidth,
    BorderTopWidth,
    BorderRightWidth,
    BorderBottomWidth,
    BorderLeftColor,
    BorderTopColor,
    BorderRightColor,
    BorderBottomColor,
    BorderTopLeftRadius,
    BorderTopRightRadius,
    BorderBottomRightRadius,
    BorderBottomLeftRadius,
    BackgroundColor,
    BackgroundImage,
    BackgroundImageTint,
    BackgroundScaleMode,
    Color,
    FontSize,
    Font,
    FontStyle,
    TextAlign,
    WhiteSpace,
    TextOverflow,
    LetterSpacing,
    Opacity,
    Cursor,
    Rotate,
    Scale,
    Translate,
    TransformOrigin,
    TransitionProperty,
    TransitionDuration,
    TransitionTimingFunction,
    TransitionDelay,
    SliceLeft,
    SliceTop,
    SliceRight,
    SliceBottom,
}

impl Prop {
    pub const COUNT: usize = 69;

    pub fn from_index(i: usize) -> Option<Prop> {
        PROPS.get(i).map(|p| p.0)
    }
    pub fn index(self) -> usize {
        self as usize
    }
    /// Offset of `self` from `first` (for the four-sided property groups).
    fn offset(self, first: Prop) -> usize {
        self as usize - first as usize
    }
}

const PROPS: [(Prop, &str, bool); Prop::COUNT] = [
    (Prop::Display, "display", false),
    (Prop::Visibility, "visibility", true),
    (Prop::Overflow, "overflow", false),
    (Prop::Position, "position", false),
    (Prop::Left, "left", false),
    (Prop::Top, "top", false),
    (Prop::Right, "right", false),
    (Prop::Bottom, "bottom", false),
    (Prop::Width, "width", false),
    (Prop::Height, "height", false),
    (Prop::MinWidth, "min-width", false),
    (Prop::MinHeight, "min-height", false),
    (Prop::MaxWidth, "max-width", false),
    (Prop::MaxHeight, "max-height", false),
    (Prop::FlexDirection, "flex-direction", false),
    (Prop::FlexWrap, "flex-wrap", false),
    (Prop::FlexGrow, "flex-grow", false),
    (Prop::FlexShrink, "flex-shrink", false),
    (Prop::FlexBasis, "flex-basis", false),
    (Prop::AlignItems, "align-items", false),
    (Prop::AlignSelf, "align-self", false),
    (Prop::AlignContent, "align-content", false),
    (Prop::JustifyContent, "justify-content", false),
    (Prop::MarginLeft, "margin-left", false),
    (Prop::MarginTop, "margin-top", false),
    (Prop::MarginRight, "margin-right", false),
    (Prop::MarginBottom, "margin-bottom", false),
    (Prop::PaddingLeft, "padding-left", false),
    (Prop::PaddingTop, "padding-top", false),
    (Prop::PaddingRight, "padding-right", false),
    (Prop::PaddingBottom, "padding-bottom", false),
    (Prop::BorderLeftWidth, "border-left-width", false),
    (Prop::BorderTopWidth, "border-top-width", false),
    (Prop::BorderRightWidth, "border-right-width", false),
    (Prop::BorderBottomWidth, "border-bottom-width", false),
    (Prop::BorderLeftColor, "border-left-color", false),
    (Prop::BorderTopColor, "border-top-color", false),
    (Prop::BorderRightColor, "border-right-color", false),
    (Prop::BorderBottomColor, "border-bottom-color", false),
    (Prop::BorderTopLeftRadius, "border-top-left-radius", false),
    (Prop::BorderTopRightRadius, "border-top-right-radius", false),
    (Prop::BorderBottomRightRadius, "border-bottom-right-radius", false),
    (Prop::BorderBottomLeftRadius, "border-bottom-left-radius", false),
    (Prop::BackgroundColor, "background-color", false),
    (Prop::BackgroundImage, "background-image", false),
    (Prop::BackgroundImageTint, "-unity-background-image-tint-color", false),
    (Prop::BackgroundScaleMode, "-unity-background-scale-mode", false),
    (Prop::Color, "color", true),
    (Prop::FontSize, "font-size", true),
    (Prop::Font, "-unity-font", true),
    (Prop::FontStyle, "-unity-font-style", true),
    (Prop::TextAlign, "-unity-text-align", true),
    (Prop::WhiteSpace, "white-space", true),
    (Prop::TextOverflow, "text-overflow", false),
    (Prop::LetterSpacing, "letter-spacing", true),
    (Prop::Opacity, "opacity", false),
    (Prop::Cursor, "cursor", false),
    (Prop::Rotate, "rotate", false),
    (Prop::Scale, "scale", false),
    (Prop::Translate, "translate", false),
    (Prop::TransformOrigin, "transform-origin", false),
    (Prop::TransitionProperty, "transition-property", false),
    (Prop::TransitionDuration, "transition-duration", false),
    (Prop::TransitionTimingFunction, "transition-timing-function", false),
    (Prop::TransitionDelay, "transition-delay", false),
    (Prop::SliceLeft, "-unity-slice-left", false),
    (Prop::SliceTop, "-unity-slice-top", false),
    (Prop::SliceRight, "-unity-slice-right", false),
    (Prop::SliceBottom, "-unity-slice-bottom", false),
];

pub fn prop_name(p: Prop) -> &'static str {
    PROPS[p as usize].1
}
pub fn prop_inherited(p: Prop) -> bool {
    PROPS[p as usize].2
}
pub fn prop_from_name(name: &str) -> Option<Prop> {
    thread_local! {
        static MAP: HashMap<&'static str, Prop> = PROPS.iter().map(|p| (p.1, p.0)).collect();
    }
    MAP.with(|m| m.get(name).copied())
}

// ------------------------------------------------------------------ declarations, selectors, sheets

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Declaration {
    /// Property name (or "--variable").
    pub name: String,
    /// None for custom variables and shorthands.
    pub prop: Option<Prop>,
    pub value: Vec<Token>,
    pub has_var: bool,
}

/// Pseudo-state bits (C++ `PseudoState`).
pub mod pseudo {
    pub const HOVER: u32 = 1;
    pub const ACTIVE: u32 = 2;
    pub const FOCUS: u32 = 4;
    pub const CHECKED: u32 = 8;
    pub const DISABLED: u32 = 16;
    pub const ROOT: u32 = 32;
    pub const SELECTED: u32 = 64;
    pub const INACTIVE: u32 = 128;
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SimpleSelector {
    pub ty: String,
    pub id: String,
    pub classes: Vec<String>,
    /// Pseudo-state bits required.
    pub pseudo: u32,
    /// `:not(:hover)`-style negations of pseudo states.
    pub not_pseudo: u32,
    /// `*`.
    pub any: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ComplexSelector {
    /// Left to right.
    pub parts: Vec<SimpleSelector>,
    /// Between parts: ' ' descendant, '>' child.
    pub combinators: Vec<char>,
    pub specificity: i32,
}

#[derive(Clone, Debug, Default)]
pub struct StyleRule {
    pub selectors: Vec<ComplexSelector>,
    pub declarations: Vec<Declaration>,
    pub line: i32,
}

#[derive(Debug, Default)]
pub struct StyleSheet {
    pub rules: Vec<StyleRule>,
    /// "line N: message".
    pub errors: Vec<String>,
    /// Project path (for resolving url()).
    pub path: String,
    /// `@import url(...)` paths, already resolved.
    pub imports: Vec<String>,
    pub imported_sheets: Vec<Rc<StyleSheet>>,
    /// Selector lookup over the rules and imports, built on first use (sheets are immutable once shared).
    index: OnceCell<RuleIndex>,
}

/// A selector of a sheet's cascade: `order` counts rules over the imports (depth first) and then the sheet's own.
#[derive(Clone, Copy, Debug)]
struct IndexEntry {
    order: u32,
    /// 0: the sheet itself, k: `RuleIndex::sources[k - 1]`.
    src: u32,
    rule: u32,
    selector: u32,
}

/// The selectors of a sheet (and its imports) by the most selective key of their rightmost compound selector
/// (#name, then .class, then type, else universal): an element only tests the selectors it can match.
#[derive(Debug, Default)]
struct RuleIndex {
    sources: Vec<Rc<StyleSheet>>,
    rule_count: u32,
    by_name: FastMap<String, Vec<IndexEntry>>,
    by_class: FastMap<String, Vec<IndexEntry>>,
    by_type: FastMap<String, Vec<IndexEntry>>,
    universal: Vec<IndexEntry>,
}

impl RuleIndex {
    fn build(sheet: &StyleSheet) -> RuleIndex {
        fn add(sh: &StyleSheet, src: u32, ix: &mut RuleIndex) {
            for imp in &sh.imported_sheets {
                ix.sources.push(imp.clone());
                let s = ix.sources.len() as u32;
                add(imp, s, ix);
            }
            for (ri, r) in sh.rules.iter().enumerate() {
                let order = ix.rule_count;
                ix.rule_count += 1;
                for (si, cs) in r.selectors.iter().enumerate() {
                    let Some(last) = cs.parts.last() else { continue };
                    let entry = IndexEntry { order, src, rule: ri as u32, selector: si as u32 };
                    if !last.id.is_empty() {
                        ix.by_name.entry(last.id.clone()).or_default().push(entry);
                    } else if let Some(c) = last.classes.first() {
                        ix.by_class.entry(c.clone()).or_default().push(entry);
                    } else if !last.ty.is_empty() {
                        ix.by_type.entry(last.ty.clone()).or_default().push(entry);
                    } else {
                        ix.universal.push(entry);
                    }
                }
            }
        }
        let mut ix = RuleIndex::default();
        add(sheet, 0, &mut ix);
        ix
    }
    fn sheet<'a>(&'a self, own: &'a StyleSheet, src: u32) -> &'a StyleSheet {
        if src == 0 { own } else { &self.sources[src as usize - 1] }
    }
}

impl StyleSheet {
    fn index(&self) -> &RuleIndex {
        self.index.get_or_init(|| RuleIndex::build(self))
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Align {
    Auto,
    #[default]
    FlexStart,
    Center,
    FlexEnd,
    Stretch,
    SpaceBetween,
    SpaceAround,
    SpaceEvenly,
    Baseline,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TextAnchor {
    #[default]
    UpperLeft,
    UpperCenter,
    UpperRight,
    MiddleLeft,
    MiddleCenter,
    MiddleRight,
    LowerLeft,
    LowerCenter,
    LowerRight,
}

impl TextAnchor {
    pub fn from_index(i: usize) -> TextAnchor {
        [
            TextAnchor::UpperLeft,
            TextAnchor::UpperCenter,
            TextAnchor::UpperRight,
            TextAnchor::MiddleLeft,
            TextAnchor::MiddleCenter,
            TextAnchor::MiddleRight,
            TextAnchor::LowerLeft,
            TextAnchor::LowerCenter,
            TextAnchor::LowerRight,
        ][i.min(8)]
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Cursor {
    #[default]
    Arrow,
    Text,
    ResizeHorizontal,
    ResizeVertical,
    Link,
    Move,
    NotAllowed,
    ResizeUpLeft,
    ResizeUpRight,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Ease {
    #[default]
    Ease,
    Linear,
    EaseIn,
    EaseOut,
    EaseInOut,
}

pub type Variables = FastMap<String, Vec<Token>>;

#[derive(Clone, Debug, PartialEq)]
pub struct ComputedStyle {
    pub display_none: bool,
    pub hidden: bool,
    pub overflow_hidden: bool,
    pub absolute: bool,
    pub left: Length,
    pub top: Length,
    pub right: Length,
    pub bottom: Length,
    pub width: Length,
    pub height: Length,
    pub min_width: Length,
    pub min_height: Length,
    pub max_width: Length,
    pub max_height: Length,
    /// 0 row, 1 row-reverse, 2 column, 3 column-reverse (Unity default: column).
    pub flex_direction: u8,
    /// 0 nowrap, 1 wrap, 2 wrap-reverse.
    pub flex_wrap: u8,
    pub flex_grow: f32,
    pub flex_shrink: f32,
    pub flex_basis: Length,
    pub align_items: Align,
    pub align_self: Align,
    pub align_content: Align,
    pub justify_content: Align,
    /// Left, top, right, bottom.
    pub margin: [Length; 4],
    pub padding: [Length; 4],
    pub border_width: [f32; 4],
    pub border_color: [Color; 4],
    /// Top-left, top-right, bottom-right, bottom-left.
    pub radius: [Length; 4],
    pub background: Color,
    /// Resolved project path / "builtin:..." (empty: none).
    pub background_image: String,
    pub image_tint: Color,
    /// 0 stretch-to-fill, 1 scale-and-crop, 2 scale-to-fit.
    pub scale_mode: u8,
    /// `box-shadow`: offset x, offset y, blur radius, spread (pixels), painted under the background; none while the
    /// colour is transparent.
    pub shadow: [f32; 4],
    pub shadow_color: Color,
    pub color: Color,
    pub font_size: f32,
    /// Font asset reference ("" = default).
    pub font: String,
    /// 0 normal, 1 bold, 2 italic, 3 bold-and-italic.
    pub font_style: u8,
    pub text_align: TextAnchor,
    pub no_wrap: bool,
    pub ellipsis: bool,
    pub letter_spacing: f32,
    pub opacity: f32,
    pub cursor: Cursor,
    /// Degrees.
    pub rotate: f32,
    pub scale: Vec2,
    pub translate: [Length; 2],
    pub origin: [Length; 2],
    pub transition_property: Vec<String>,
    /// Seconds.
    pub transition_duration: Vec<f32>,
    pub transition_delay: Vec<f32>,
    pub transition_ease: Vec<Ease>,
    pub slice: [f32; 4],
    /// Custom properties (--name), inherited; shared between elements until one changes them.
    pub variables: Option<Rc<Variables>>,
}

impl Default for ComputedStyle {
    fn default() -> Self {
        let black = Color::rgba(0.0, 0.0, 0.0, 1.0);
        Self {
            display_none: false,
            hidden: false,
            overflow_hidden: false,
            absolute: false,
            left: Length::default(),
            top: Length::default(),
            right: Length::default(),
            bottom: Length::default(),
            width: Length::auto(),
            height: Length::auto(),
            min_width: Length::default(),
            min_height: Length::default(),
            max_width: Length::none(),
            max_height: Length::none(),
            flex_direction: 2,
            flex_wrap: 0,
            flex_grow: 0.0,
            flex_shrink: 1.0,
            flex_basis: Length::auto(),
            align_items: Align::Stretch,
            align_self: Align::Auto,
            align_content: Align::FlexStart,
            justify_content: Align::FlexStart,
            margin: [Length::default(); 4],
            padding: [Length::default(); 4],
            border_width: [0.0; 4],
            border_color: [black; 4],
            radius: [Length::default(); 4],
            background: Color::rgba(0.0, 0.0, 0.0, 0.0),
            background_image: String::new(),
            image_tint: Color::rgba(1.0, 1.0, 1.0, 1.0),
            scale_mode: 0,
            shadow: [0.0; 4],
            shadow_color: Color::rgba(0.0, 0.0, 0.0, 0.0),
            color: black,
            font_size: 12.0,
            font: String::new(),
            font_style: 0,
            text_align: TextAnchor::UpperLeft,
            no_wrap: false,
            ellipsis: false,
            letter_spacing: 0.0,
            opacity: 1.0,
            cursor: Cursor::Arrow,
            rotate: 0.0,
            scale: Vec2::new(1.0, 1.0),
            translate: [Length::default(); 2],
            origin: [Length::pct(50.0), Length::pct(50.0)],
            transition_property: Vec::new(),
            transition_duration: Vec::new(),
            transition_delay: Vec::new(),
            transition_ease: Vec::new(),
            slice: [0.0; 4],
            variables: None,
        }
    }
}

// ------------------------------------------------------------------ tokenizer

fn is_name_char(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'-' || c == b'_' || c >= 0x80
}

fn is_space(c: u8) -> bool {
    matches!(c, b' ' | b'\t' | b'\n' | b'\r' | 0x0B | 0x0C)
}

fn find_from(s: &str, from: usize, pat: &str) -> Option<usize> {
    s.get(from..).and_then(|t| t.find(pat)).map(|p| p + from)
}

/// Tokenizes a value until ';' / '}' / ')' (not consumed) at depth 0.
fn tokenize_value(s: &str, i: &mut usize, stop_at: u8) -> Vec<Token> {
    let b = s.as_bytes();
    let mut out = Vec::new();
    let peek = |k: usize| if k < b.len() { b[k] } else { 0 };
    while *i < b.len() {
        let c = b[*i];
        if is_space(c) {
            *i += 1;
            continue;
        }
        if c == b'/' && peek(*i + 1) == b'*' {
            *i = find_from(s, *i + 2, "*/").map_or(b.len(), |e| e + 2);
            continue;
        }
        if c == b';' || c == b'}' || c == b')' || (stop_at != 0 && c == stop_at) {
            break;
        }
        if c == b'!' {
            // !important: ignored
            while *i < b.len() && (is_name_char(b[*i]) || b[*i] == b'!') {
                *i += 1;
            }
            continue;
        }
        let mut t = Token::default();
        if c == b',' {
            t.ty = TokenType::Comma;
            *i += 1;
            out.push(t);
            continue;
        }
        if c == b'/' {
            t.ty = TokenType::Slash;
            *i += 1;
            out.push(t);
            continue;
        }
        if c == b'"' || c == b'\'' {
            let mut e = *i + 1;
            while e < b.len() && b[e] != c {
                if b[e] == b'\\' {
                    e += 1;
                }
                e += 1;
            }
            let e = e.min(b.len());
            t.ty = TokenType::String;
            t.text = s[*i + 1..e].to_string();
            *i = (e + 1).min(b.len());
            out.push(t);
            continue;
        }
        if c == b'#' {
            let mut e = *i + 1;
            while e < b.len() && b[e].is_ascii_hexdigit() {
                e += 1;
            }
            t.ty = TokenType::Hash;
            t.text = s[*i + 1..e].to_string();
            *i = e;
            out.push(t);
            continue;
        }
        if c.is_ascii_digit()
            || ((c == b'-' || c == b'+' || c == b'.') && (peek(*i + 1).is_ascii_digit() || peek(*i + 1) == b'.'))
        {
            let mut e = *i;
            if b[e] == b'-' || b[e] == b'+' {
                e += 1;
            }
            while e < b.len() && (b[e].is_ascii_digit() || b[e] == b'.') {
                e += 1;
            }
            if e < b.len()
                && (b[e] == b'e' || b[e] == b'E')
                && e + 1 < b.len()
                && (b[e + 1].is_ascii_digit() || b[e + 1] == b'-')
            {
                e += 2;
                while e < b.len() && b[e].is_ascii_digit() {
                    e += 1;
                }
            }
            t.num = strtof(&s[*i..e]);
            *i = e;
            if *i < b.len() && b[*i] == b'%' {
                t.ty = TokenType::Percent;
                *i += 1;
            } else if *i < b.len() && b[*i].is_ascii_alphabetic() {
                let mut u = *i;
                while u < b.len() && b[u].is_ascii_alphabetic() {
                    u += 1;
                }
                t.ty = TokenType::Dimension;
                t.text = s[*i..u].to_string();
                *i = u;
            } else {
                t.ty = TokenType::Number;
            }
            out.push(t);
            continue;
        }
        if is_name_char(c) {
            let mut e = *i;
            while e < b.len() && is_name_char(b[e]) {
                e += 1;
            }
            t.text = s[*i..e].to_string();
            *i = e;
            if *i < b.len() && b[*i] == b'(' {
                *i += 1;
                t.ty = TokenType::Function;
                let lower = t.text.to_ascii_lowercase();
                t.text = lower.clone();
                if lower == "url" || lower == "resource" {
                    // Unquoted urls are raw text.
                    while *i < b.len() && is_space(b[*i]) {
                        *i += 1;
                    }
                    if *i < b.len() && b[*i] != b'"' && b[*i] != b'\'' {
                        let e2 = find_from(s, *i, ")");
                        let end = e2.unwrap_or(b.len());
                        let text = s[*i..end].trim_end_matches(|ch: char| ch.is_ascii_whitespace()).to_string();
                        t.args.push(Token { ty: TokenType::String, text, ..Default::default() });
                        *i = e2.map_or(b.len(), |e| e + 1);
                        out.push(t);
                        continue;
                    }
                }
                t.args = tokenize_value(s, i, 0);
                if *i < b.len() && b[*i] == b')' {
                    *i += 1;
                }
            } else {
                t.ty = TokenType::Ident;
            }
            out.push(t);
            continue;
        }
        *i += 1; // unknown character
    }
    out
}

fn contains_var(v: &[Token]) -> bool {
    v.iter().any(|t| (t.ty == TokenType::Function && t.text == "var") || contains_var(&t.args))
}

fn pseudo_from_name(n: &str) -> Option<u32> {
    Some(match n {
        "hover" => pseudo::HOVER,
        "active" => pseudo::ACTIVE,
        "focus" => pseudo::FOCUS,
        "checked" => pseudo::CHECKED,
        "disabled" => pseudo::DISABLED,
        "root" => pseudo::ROOT,
        "selected" => pseudo::SELECTED,
        "inactive" => pseudo::INACTIVE,
        "enabled" => 0,
        _ => return None,
    })
}

/// Pseudo states used by sheets in ancestor positions (".a:hover .b"): changing them restyles descendants.
static ANCESTOR_PSEUDO_MASK: AtomicU32 =
    AtomicU32::new(pseudo::CHECKED | pseudo::DISABLED | pseudo::SELECTED | pseudo::FOCUS);

/// Records pseudo states used left of a combinator.
pub fn note_ancestor_pseudo(mask: u32) {
    ANCESTOR_PSEUDO_MASK.fetch_or(mask, Ordering::Relaxed);
}
pub(crate) fn ancestor_pseudo_mask() -> u32 {
    ANCESTOR_PSEUDO_MASK.load(Ordering::Relaxed)
}

/// Classes and names used by sheets in ancestor positions (".a .b", "#n > .b"): changing them restyles
/// descendants; other class and name changes only restyle the element itself.
#[derive(Default)]
struct AncestorKeys {
    classes: FastSet<String>,
    names: FastSet<String>,
}
static ANCESTOR_KEYS: LazyLock<RwLock<AncestorKeys>> = LazyLock::new(Default::default);

fn note_ancestor_keys(parts: &[SimpleSelector]) {
    let known = {
        let k = ANCESTOR_KEYS.read().unwrap_or_else(|e| e.into_inner());
        parts
            .iter()
            .all(|p| p.classes.iter().all(|c| k.classes.contains(c)) && (p.id.is_empty() || k.names.contains(&p.id)))
    };
    if known {
        return;
    }
    let mut k = ANCESTOR_KEYS.write().unwrap_or_else(|e| e.into_inner());
    for p in parts {
        k.classes.extend(p.classes.iter().cloned());
        if !p.id.is_empty() {
            k.names.insert(p.id.clone());
        }
    }
}
pub(crate) fn class_affects_descendants(c: &str) -> bool {
    ANCESTOR_KEYS.read().unwrap_or_else(|e| e.into_inner()).classes.contains(c)
}
pub(crate) fn name_affects_descendants(n: &str) -> bool {
    !n.is_empty() && ANCESTOR_KEYS.read().unwrap_or_else(|e| e.into_inner()).names.contains(n)
}

#[allow(unused_assignments)]
fn parse_selector(text: &str) -> Result<ComplexSelector, String> {
    let b = text.as_bytes();
    let mut out = ComplexSelector::default();
    let mut i = 0;
    let mut cur = SimpleSelector::default();
    let mut have = false;
    let mut pending: char = '\0';
    let read_name = |from: usize| {
        let mut e = from;
        while e < b.len() && is_name_char(b[e]) {
            e += 1;
        }
        e
    };
    macro_rules! flush {
        () => {
            if have {
                if !out.parts.is_empty() {
                    out.combinators.push(if pending != '\0' { pending } else { ' ' });
                }
                out.parts.push(std::mem::take(&mut cur));
                have = false;
                pending = '\0';
            }
        };
    }
    while i < b.len() {
        let c = b[i];
        if is_space(c) {
            flush!();
            i += 1;
            continue;
        }
        if c == b'>' {
            flush!();
            pending = '>';
            i += 1;
            continue;
        }
        if c == b'*' {
            cur.any = true;
            have = true;
            i += 1;
            continue;
        }
        if c == b'.' || c == b'#' || c == b':' {
            let mut e = read_name(i + 1);
            let n = &text[i + 1..e];
            if n.is_empty() {
                return Err(format!("bad selector '{text}'"));
            }
            if c == b'.' {
                cur.classes.push(n.to_string());
            } else if c == b'#' {
                cur.id = n.to_string();
            } else if n == "not" && e < b.len() && b[e] == b'(' {
                let close = find_from(text, e, ")");
                let inner = &text[e + 1..close.unwrap_or(b.len())];
                let inner = inner.strip_prefix(':').unwrap_or(inner);
                let ps = pseudo_from_name(inner).unwrap_or(0);
                if inner == "enabled" {
                    cur.pseudo |= pseudo::DISABLED; // :not(:enabled)
                } else {
                    cur.not_pseudo |= ps;
                }
                e = close.map_or(b.len(), |c| c + 1);
            } else {
                let Some(ps) = pseudo_from_name(n) else {
                    return Err(format!("unknown pseudo-class ':{n}'"));
                };
                if n == "enabled" {
                    cur.not_pseudo |= pseudo::DISABLED;
                } else {
                    cur.pseudo |= ps;
                }
            }
            have = true;
            i = e;
            continue;
        }
        if is_name_char(c) {
            let e = read_name(i);
            cur.ty = text[i..e].to_string();
            have = true;
            i = e;
            continue;
        }
        let ch = text[i..].chars().next().unwrap_or('?');
        return Err(format!("unexpected '{ch}' in selector"));
    }
    flush!();
    let _ = pending;
    if out.parts.is_empty() {
        return Err("empty selector".into());
    }
    let (mut ids, mut cls, mut types) = (0, 0, 0);
    for p in &out.parts {
        ids += i32::from(!p.id.is_empty());
        cls += p.classes.len() as i32 + p.pseudo.count_ones() as i32 + p.not_pseudo.count_ones() as i32;
        types += i32::from(!p.ty.is_empty());
    }
    out.specificity = ids * 100 + cls * 10 + types;
    let mut ancestor = 0;
    for p in &out.parts[..out.parts.len() - 1] {
        ancestor |= p.pseudo | p.not_pseudo;
    }
    if ancestor != 0 {
        note_ancestor_pseudo(ancestor);
    }
    note_ancestor_keys(&out.parts[..out.parts.len() - 1]);
    Ok(out)
}

const SHORTHANDS: [&str; 15] = [
    "margin",
    "padding",
    "border-width",
    "border-color",
    "border-radius",
    "flex",
    "border",
    "transition",
    "background",
    "-unity-slice",
    "border-left",
    "border-right",
    "border-top",
    "border-bottom",
    "box-shadow",
];

fn parse_decl_block(
    s: &str,
    i: &mut usize,
    out: &mut Vec<Declaration>,
    mut errors: Option<&mut Vec<String>>,
    line: &mut i32,
) {
    let b = s.as_bytes();
    while *i < b.len() {
        while *i < b.len() && (is_space(b[*i]) || b[*i] == b';') {
            if b[*i] == b'\n' {
                *line += 1;
            }
            *i += 1;
        }
        if *i + 1 < b.len() && b[*i] == b'/' && b[*i + 1] == b'*' {
            *i = find_from(s, *i + 2, "*/").map_or(b.len(), |e| e + 2);
            continue;
        }
        if *i >= b.len() || b[*i] == b'}' {
            return;
        }
        let colon = find_from(s, *i, ":");
        let stop = s[*i..].find([';', '}']).map(|p| p + *i);
        let Some(colon) = colon.filter(|&c| stop.is_none_or(|st| st >= c)) else {
            if let Some(errors) = errors.as_deref_mut() {
                errors.push(format!("line {line}: expected 'property: value'"));
            }
            *i = stop.unwrap_or(b.len());
            continue;
        };
        let mut name = s[*i..colon].trim_end_matches(|c: char| c.is_ascii_whitespace()).to_string();
        if !name.starts_with("--") {
            name = name.to_ascii_lowercase();
        }
        *i = colon + 1;
        let before = *i;
        let value = tokenize_value(s, i, 0);
        *line += s[before..*i].bytes().filter(|&c| c == b'\n').count() as i32;
        while *i < b.len() && b[*i] == b')' {
            *i += 1; // stray ')'
        }
        let has_var = contains_var(&value);
        let mut d = Declaration { name: name.clone(), prop: None, value, has_var };
        if !name.starts_with("--") {
            let shorthand = SHORTHANDS.contains(&name.as_str());
            d.prop = prop_from_name(&name);
            if d.prop.is_none()
                && !shorthand
                && let Some(errors) = errors.as_deref_mut()
            {
                errors.push(format!("line {line}: unknown property '{name}'"));
            }
            if !shorthand && d.prop.is_none() {
                continue;
            }
        }
        out.push(d);
    }
}

/// Parses "prop: value; prop: value" (inline style attribute).
pub fn parse_declarations(text: &str, errors: Option<&mut Vec<String>>) -> Vec<Declaration> {
    let mut out = Vec::new();
    let mut i = 0;
    let mut line = 1;
    parse_decl_block(text, &mut i, &mut out, errors, &mut line);
    out
}

impl StyleSheet {
    /// Parses USS text. `@import`s are resolved (`imports`) but only loaded by [`StyleSheet::parse_in`] /
    /// [`super::load_style_sheet`], which have the asset database.
    pub fn parse(text: &str, path: &str) -> Rc<StyleSheet> {
        Rc::new(Self::parse_inner(text, path))
    }

    /// Parses USS text and loads its `@import`s through the asset database (C++ `StyleSheet::Parse`).
    pub fn parse_in(db: Option<&AssetDatabase>, text: &str, path: &str) -> Rc<StyleSheet> {
        let mut sheet = Self::parse_inner(text, path);
        if let Some(db) = db {
            for imp in sheet.imports.clone() {
                if let Some(s) = super::uxml::load_style_sheet(db, &imp) {
                    sheet.imported_sheets.push(s);
                }
            }
        }
        Rc::new(sheet)
    }

    fn parse_inner(text: &str, path: &str) -> StyleSheet {
        let mut sheet = StyleSheet { path: path.to_string(), ..Default::default() };
        let b = text.as_bytes();
        let mut i = 0usize;
        let mut line = 1i32;
        loop {
            // Whitespace and comments.
            while i < b.len() {
                if b[i] == b'\n' {
                    line += 1;
                    i += 1;
                } else if is_space(b[i]) {
                    i += 1;
                } else if b[i] == b'/' && i + 1 < b.len() && b[i + 1] == b'*' {
                    let e = find_from(text, i + 2, "*/");
                    let end = e.unwrap_or(b.len());
                    line += text[i..end].bytes().filter(|&c| c == b'\n').count() as i32;
                    i = e.map_or(b.len(), |e| e + 2);
                } else {
                    break;
                }
            }
            if i >= b.len() {
                break;
            }
            if b[i] == b'@' {
                let e = find_from(text, i, ";");
                let at = &text[i..e.unwrap_or(b.len())];
                if at.starts_with("@import") {
                    let mut k = 7;
                    let toks = tokenize_value(at, &mut k, 0);
                    let mut url = String::new();
                    for t in &toks {
                        if t.ty == TokenType::String {
                            url = t.text.clone();
                        }
                        if t.ty == TokenType::Function && !t.args.is_empty() {
                            url = t.args[0].text.clone();
                        }
                    }
                    if !url.is_empty() {
                        sheet.imports.push(super::uxml::resolve_asset_path(path, &url));
                    }
                }
                i = e.map_or(b.len(), |e| e + 1);
                continue;
            }
            let Some(brace) = find_from(text, i, "{") else {
                sheet.errors.push(format!("line {line}: expected '{{'"));
                break;
            };
            let sel_text = &text[i..brace];
            let rule_line = line;
            line += sel_text.bytes().filter(|&c| c == b'\n').count() as i32;
            let mut rule = StyleRule { line: rule_line, ..Default::default() };
            for one in sel_text.split(',') {
                let one = one.trim_matches(|c| c == ' ' || c == '\t' || c == '\r' || c == '\n');
                if one.is_empty() {
                    continue;
                }
                match parse_selector(one) {
                    Ok(cs) => rule.selectors.push(cs),
                    Err(err) => sheet.errors.push(format!("line {rule_line}: {err}")),
                }
            }
            i = brace + 1;
            parse_decl_block(text, &mut i, &mut rule.declarations, Some(&mut sheet.errors), &mut line);
            if i < b.len() && b[i] == b'}' {
                i += 1;
            }
            if !rule.selectors.is_empty() {
                sheet.rules.push(rule);
            }
        }
        sheet
    }
}

// ------------------------------------------------------------------ value helpers

fn named_color(name: &str) -> Option<Color> {
    let c = |r, g, b, a| Some(Color::rgba(r, g, b, a));
    match name {
        "transparent" | "clear" => c(0.0, 0.0, 0.0, 0.0),
        "black" => c(0.0, 0.0, 0.0, 1.0),
        "white" => c(1.0, 1.0, 1.0, 1.0),
        "red" => c(1.0, 0.0, 0.0, 1.0),
        "green" => c(0.0, 0.5, 0.0, 1.0),
        "lime" => c(0.0, 1.0, 0.0, 1.0),
        "blue" => c(0.0, 0.0, 1.0, 1.0),
        "yellow" => c(1.0, 1.0, 0.0, 1.0),
        "cyan" | "aqua" => c(0.0, 1.0, 1.0, 1.0),
        "magenta" | "fuchsia" => c(1.0, 0.0, 1.0, 1.0),
        "gray" | "grey" => c(0.5, 0.5, 0.5, 1.0),
        "orange" => c(1.0, 0.647, 0.0, 1.0),
        "purple" => c(0.5, 0.0, 0.5, 1.0),
        "silver" => c(0.753, 0.753, 0.753, 1.0),
        "navy" => c(0.0, 0.0, 0.5, 1.0),
        "teal" => c(0.0, 0.5, 0.5, 1.0),
        "maroon" => c(0.5, 0.0, 0.0, 1.0),
        "olive" => c(0.5, 0.5, 0.0, 1.0),
        "darkgray" => c(0.663, 0.663, 0.663, 1.0),
        "lightgray" => c(0.827, 0.827, 0.827, 1.0),
        "pink" => c(1.0, 0.753, 0.796, 1.0),
        _ => None,
    }
}

fn hex(s: &str, i: usize, n: usize) -> f32 {
    u32::from_str_radix(&s[i..i + n], 16).unwrap_or(0) as f32 / if n == 1 { 15.0 } else { 255.0 }
}

pub fn token_to_color(t: &Token) -> Option<Color> {
    match t.ty {
        TokenType::Hash => {
            let h = &t.text;
            match h.len() {
                3 | 4 => Some(Color::rgba(
                    hex(h, 0, 1),
                    hex(h, 1, 1),
                    hex(h, 2, 1),
                    if h.len() == 4 { hex(h, 3, 1) } else { 1.0 },
                )),
                6 | 8 => Some(Color::rgba(
                    hex(h, 0, 2),
                    hex(h, 2, 2),
                    hex(h, 4, 2),
                    if h.len() == 8 { hex(h, 6, 2) } else { 1.0 },
                )),
                _ => None,
            }
        }
        TokenType::Ident => named_color(&t.text.to_ascii_lowercase()),
        TokenType::Function if t.text == "rgb" || t.text == "rgba" => {
            let mut v = [0.0, 0.0, 0.0, 1.0];
            let mut n = 0;
            for a in &t.args {
                if n >= 4 {
                    break;
                }
                if a.ty == TokenType::Number {
                    v[n] = a.num;
                    n += 1;
                } else if a.ty == TokenType::Percent {
                    v[n] = a.num * if n < 3 { 2.55 } else { 0.01 };
                    n += 1;
                }
            }
            if n < 3 {
                return None;
            }
            Some(Color::rgba(v[0] / 255.0, v[1] / 255.0, v[2] / 255.0, v[3].clamp(0.0, 1.0)))
        }
        _ => None,
    }
}

pub fn token_to_length(t: &Token) -> Option<Length> {
    match t.ty {
        TokenType::Number => Some(Length::px(t.num)),
        TokenType::Percent => Some(Length::pct(t.num)),
        TokenType::Dimension => match t.text.as_str() {
            "px" => Some(Length::px(t.num)),
            "em" => Some(Length::px(t.num * 12.0)), // approximation
            _ => None,
        },
        TokenType::Ident => match t.text.as_str() {
            "auto" => Some(Length::auto()),
            "none" => Some(Length::none()),
            "initial" => Some(Length::default()),
            _ => None,
        },
        _ => None,
    }
}

fn token_time(t: &Token) -> f32 {
    match t.ty {
        TokenType::Dimension => {
            if t.text == "ms" {
                t.num / 1000.0
            } else {
                t.num
            }
        }
        TokenType::Number => t.num,
        _ => 0.0,
    }
}

fn token_angle(t: &Token) -> f32 {
    if t.ty == TokenType::Dimension {
        match t.text.as_str() {
            "rad" => return t.num * RAD2DEG,
            "turn" => return t.num * 360.0,
            "grad" => return t.num * 0.9,
            _ => {}
        }
    }
    t.num
}

fn url_of(t: &Token, base: &str) -> String {
    if t.ty == TokenType::Function && (t.text == "url" || t.text == "resource") && !t.args.is_empty() {
        let u = &t.args[0].text;
        if t.text == "resource" {
            return if u.starts_with("builtin:") { u.clone() } else { format!("resource:{u}") };
        }
        return super::uxml::resolve_asset_path(base, u);
    }
    if t.ty == TokenType::String {
        return super::uxml::resolve_asset_path(base, &t.text);
    }
    String::new()
}

fn to_align(v: &str, def: Align) -> Align {
    match v {
        "auto" => Align::Auto,
        "flex-start" => Align::FlexStart,
        "center" => Align::Center,
        "flex-end" => Align::FlexEnd,
        "stretch" => Align::Stretch,
        "space-between" => Align::SpaceBetween,
        "space-around" => Align::SpaceAround,
        "space-evenly" => Align::SpaceEvenly,
        "baseline" => Align::Baseline,
        _ => def,
    }
}

/// Splits a token list at commas.
fn split_comma(v: &[Token]) -> Vec<Vec<Token>> {
    let mut out = vec![Vec::new()];
    for t in v {
        if t.ty == TokenType::Comma {
            out.push(Vec::new());
        } else if let Some(last) = out.last_mut() {
            last.push(t.clone());
        }
    }
    out
}

/// var() substitution (recursive, bounded).
fn substitute_vars(input: &[Token], vars: Option<&Variables>, out: &mut Vec<Token>, depth: i32) {
    for t in input {
        if t.ty == TokenType::Function && t.text == "var" && !t.args.is_empty() {
            let name = &t.args[0].text;
            match vars.and_then(|v| v.get(name)) {
                Some(v) if depth < 8 => substitute_vars(v, vars, out, depth + 1),
                _ => {
                    // Fallback after the first comma.
                    let mut after = false;
                    let mut fb = Vec::new();
                    for a in &t.args[1..] {
                        if !after && a.ty == TokenType::Comma {
                            after = true;
                            continue;
                        }
                        if after {
                            fb.push(a.clone());
                        }
                    }
                    substitute_vars(&fb, vars, out, depth + 1);
                }
            }
            continue;
        }
        if t.ty == TokenType::Function && !t.args.is_empty() && contains_var(&t.args) {
            let mut f = Token { ty: t.ty, text: t.text.clone(), num: t.num, args: Vec::new() };
            substitute_vars(&t.args, vars, &mut f.args, depth + 1);
            out.push(f);
            continue;
        }
        out.push(t.clone());
    }
}

/// Expands 1-4 values to (top, right, bottom, left) and returns them as (left, top, right, bottom).
fn box4<T: Copy + Default>(v: &[Token], conv: impl Fn(&Token) -> Option<T>) -> Option<[T; 4]> {
    let n = v.len();
    if n == 0 || n > 4 {
        return None;
    }
    let mut vals = [T::default(); 4];
    for (slot, tok) in vals.iter_mut().zip(v.iter()) {
        *slot = conv(tok)?;
    }
    let top = vals[0];
    let right = if n > 1 { vals[1] } else { top };
    let bottom = if n > 2 { vals[2] } else { top };
    let left = if n > 3 { vals[3] } else { right };
    Some([left, top, right, bottom])
}

fn float_conv(t: &Token) -> Option<f32> {
    (t.ty == TokenType::Number || (t.ty == TokenType::Dimension && t.text == "px")).then_some(t.num)
}

// ------------------------------------------------------------------ applying declarations

pub fn apply_property(
    s: &mut ComputedStyle,
    name: &str,
    prop: Option<Prop>,
    v: &[Token],
    base: &str,
    parent: Option<&ComputedStyle>,
) {
    let Some(t0) = v.first() else { return };
    let kw: &str = if t0.ty == TokenType::Ident { &t0.text } else { "" };
    if kw == "initial" || kw == "unset" {
        if let Some(p) = prop {
            // Restore one property from the defaults (inherit for inherited ones).
            let def = ComputedStyle::default();
            let src = match parent {
                Some(par) if prop_inherited(p) => par,
                _ => &def,
            };
            copy_property(s, src, p);
        }
        return;
    }
    if kw == "inherit"
        && let (Some(par), Some(p)) = (parent, prop)
    {
        copy_property(s, par, p);
        return;
    }
    let Some(prop) = prop else {
        // Shorthands.
        match name {
            "margin" | "padding" => {
                if let Some(b) = box4(v, token_to_length) {
                    if name == "margin" {
                        s.margin = b;
                    } else {
                        s.padding = b;
                    }
                }
            }
            "border-width" => {
                if let Some(b) = box4(v, float_conv) {
                    s.border_width = b;
                }
            }
            "border-color" => {
                if let Some(b) = box4(v, token_to_color) {
                    s.border_color = b;
                }
            }
            "border-radius" => {
                // (top-left, top-right, bottom-right, bottom-left) from 1-4 values
                let mut vals = [Length::default(); 4];
                let mut n = 0;
                for l in v.iter().filter_map(token_to_length) {
                    if n < 4 {
                        vals[n] = l;
                        n += 1;
                    }
                }
                if n > 0 {
                    let b0 = vals[0];
                    let b1 = if n > 1 { vals[1] } else { b0 };
                    let b2 = if n > 2 { vals[2] } else { b0 };
                    let b3 = if n > 3 { vals[3] } else { b1 };
                    s.radius = [b0, b1, b2, b3];
                }
            }
            "-unity-slice" => {
                if let Some(b) = box4(v, float_conv) {
                    s.slice = b;
                }
            }
            "border" | "border-left" | "border-top" | "border-right" | "border-bottom" => {
                let sides = match name {
                    "border-left" => 0..1,
                    "border-top" => 1..2,
                    "border-right" => 2..3,
                    "border-bottom" => 3..4,
                    _ => 0..4,
                };
                for t in v {
                    if let Some(w) = float_conv(t) {
                        s.border_width[sides.clone()].fill(w);
                    } else if let Some(c) = token_to_color(t) {
                        s.border_color[sides.clone()].fill(c);
                    }
                }
            }
            "flex" => {
                if kw == "none" {
                    s.flex_grow = 0.0;
                    s.flex_shrink = 0.0;
                    s.flex_basis = Length::auto();
                } else if kw == "auto" {
                    s.flex_grow = 1.0;
                    s.flex_shrink = 1.0;
                    s.flex_basis = Length::auto();
                } else {
                    let mut n = 0;
                    for t in v {
                        if t.ty == TokenType::Number && n == 0 {
                            s.flex_grow = t.num;
                            s.flex_shrink = 1.0;
                            s.flex_basis = Length::pct(0.0);
                            n += 1;
                        } else if t.ty == TokenType::Number && n == 1 {
                            s.flex_shrink = t.num;
                            n += 1;
                        } else if let Some(l) = token_to_length(t) {
                            s.flex_basis = l;
                        }
                    }
                }
            }
            "transition" => {
                s.transition_property.clear();
                s.transition_duration.clear();
                s.transition_delay.clear();
                s.transition_ease.clear();
                for part in split_comma(v) {
                    let mut p = "all".to_string();
                    let (mut dur, mut delay) = (0.0, 0.0);
                    let mut times = 0;
                    let mut e = Ease::Ease;
                    for t in &part {
                        if t.ty == TokenType::Ident {
                            match t.text.as_str() {
                                "linear" => e = Ease::Linear,
                                "ease" => e = Ease::Ease,
                                "ease-in" => e = Ease::EaseIn,
                                "ease-out" => e = Ease::EaseOut,
                                "ease-in-out" => e = Ease::EaseInOut,
                                other => p = other.to_string(),
                            }
                        } else if t.ty == TokenType::Dimension || t.ty == TokenType::Number {
                            if times == 0 {
                                dur = token_time(t);
                            } else {
                                delay = token_time(t);
                            }
                            times += 1;
                        }
                    }
                    s.transition_property.push(p);
                    s.transition_duration.push(dur);
                    s.transition_delay.push(delay);
                    s.transition_ease.push(e);
                }
            }
            "box-shadow" => {
                // One shadow: <x> <y> [<blur> [<spread>]] <color>, or none.
                s.shadow = [0.0; 4];
                s.shadow_color = Color::rgba(0.0, 0.0, 0.0, 0.0);
                let mut n = 0;
                for t in v {
                    if let Some(c) = token_to_color(t) {
                        s.shadow_color = c;
                    } else if matches!(t.ty, TokenType::Number | TokenType::Dimension) && n < 4 {
                        s.shadow[n] = t.num;
                        n += 1;
                    }
                }
            }
            "background" => {
                for t in v {
                    if let Some(c) = token_to_color(t) {
                        s.background = c;
                    } else if t.ty == TokenType::Function {
                        s.background_image = url_of(t, base);
                    }
                }
            }
            _ => {}
        }
        return;
    };
    let len = |dst: &mut Length| {
        if let Some(l) = token_to_length(t0) {
            *dst = l;
        }
    };
    let col = |dst: &mut Color| {
        if let Some(c) = token_to_color(t0) {
            *dst = c;
        }
    };
    let num = |dst: &mut f32| {
        if matches!(t0.ty, TokenType::Number | TokenType::Dimension | TokenType::Percent) {
            *dst = t0.num;
        }
    };
    use Prop as P;
    match prop {
        P::Display => s.display_none = kw == "none",
        P::Visibility => s.hidden = kw == "hidden",
        P::Overflow => s.overflow_hidden = kw == "hidden" || kw == "scroll",
        P::Position => s.absolute = kw == "absolute",
        P::Left => len(&mut s.left),
        P::Top => len(&mut s.top),
        P::Right => len(&mut s.right),
        P::Bottom => len(&mut s.bottom),
        P::Width => len(&mut s.width),
        P::Height => len(&mut s.height),
        P::MinWidth => len(&mut s.min_width),
        P::MinHeight => len(&mut s.min_height),
        P::MaxWidth => len(&mut s.max_width),
        P::MaxHeight => len(&mut s.max_height),
        P::FlexDirection => {
            s.flex_direction = match kw {
                "row" => 0,
                "row-reverse" => 1,
                "column-reverse" => 3,
                _ => 2,
            }
        }
        P::FlexWrap => {
            s.flex_wrap = match kw {
                "wrap" => 1,
                "wrap-reverse" => 2,
                _ => 0,
            }
        }
        P::FlexGrow => num(&mut s.flex_grow),
        P::FlexShrink => num(&mut s.flex_shrink),
        P::FlexBasis => len(&mut s.flex_basis),
        P::AlignItems => s.align_items = to_align(kw, s.align_items),
        P::AlignSelf => s.align_self = to_align(kw, s.align_self),
        P::AlignContent => s.align_content = to_align(kw, s.align_content),
        P::JustifyContent => s.justify_content = to_align(kw, s.justify_content),
        P::MarginLeft | P::MarginTop | P::MarginRight | P::MarginBottom => {
            len(&mut s.margin[prop.offset(P::MarginLeft)])
        }
        P::PaddingLeft | P::PaddingTop | P::PaddingRight | P::PaddingBottom => {
            len(&mut s.padding[prop.offset(P::PaddingLeft)])
        }
        P::BorderLeftWidth | P::BorderTopWidth | P::BorderRightWidth | P::BorderBottomWidth => {
            num(&mut s.border_width[prop.offset(P::BorderLeftWidth)])
        }
        P::BorderLeftColor | P::BorderTopColor | P::BorderRightColor | P::BorderBottomColor => {
            col(&mut s.border_color[prop.offset(P::BorderLeftColor)])
        }
        P::BorderTopLeftRadius | P::BorderTopRightRadius | P::BorderBottomRightRadius | P::BorderBottomLeftRadius => {
            len(&mut s.radius[prop.offset(P::BorderTopLeftRadius)])
        }
        P::BackgroundColor => col(&mut s.background),
        P::BackgroundImage => s.background_image = if kw == "none" { String::new() } else { url_of(t0, base) },
        P::BackgroundImageTint => col(&mut s.image_tint),
        P::BackgroundScaleMode => {
            s.scale_mode = match kw {
                "scale-and-crop" => 1,
                "scale-to-fit" => 2,
                _ => 0,
            }
        }
        P::Color => col(&mut s.color),
        P::FontSize => {
            if let Some(l) = token_to_length(t0) {
                s.font_size = match parent {
                    Some(par) if l.unit == Unit::Percent => par.font_size * l.v * 0.01,
                    _ => l.v,
                };
            }
        }
        P::Font => s.font = url_of(t0, base),
        P::FontStyle => {
            s.font_style = match kw {
                "bold" => 1,
                "italic" => 2,
                "bold-and-italic" => 3,
                _ => 0,
            }
        }
        P::TextAlign => {
            const A: [&str; 9] = [
                "upper-left",
                "upper-center",
                "upper-right",
                "middle-left",
                "middle-center",
                "middle-right",
                "lower-left",
                "lower-center",
                "lower-right",
            ];
            if let Some(i) = A.iter().position(|a| *a == kw) {
                s.text_align = TextAnchor::from_index(i);
            }
        }
        P::WhiteSpace => s.no_wrap = kw == "nowrap",
        P::TextOverflow => s.ellipsis = kw == "ellipsis",
        P::LetterSpacing => num(&mut s.letter_spacing),
        P::Opacity => num(&mut s.opacity),
        P::Cursor => {
            s.cursor = match kw {
                "arrow" => Cursor::Arrow,
                "text" => Cursor::Text,
                "resize-horizontal" => Cursor::ResizeHorizontal,
                "resize-vertical" => Cursor::ResizeVertical,
                "link" | "pointer" => Cursor::Link,
                "move-arrow" => Cursor::Move,
                "not-allowed" => Cursor::NotAllowed,
                "resize-up-left" => Cursor::ResizeUpLeft,
                "resize-up-right" => Cursor::ResizeUpRight,
                _ => s.cursor,
            }
        }
        P::Rotate => s.rotate = if kw == "none" { 0.0 } else { token_angle(t0) },
        P::Scale => {
            if kw == "none" {
                s.scale = Vec2::new(1.0, 1.0);
            } else {
                s.scale.x = t0.num;
                s.scale.y = v.get(1).map_or(t0.num, |t| t.num);
            }
        }
        P::Translate => {
            if kw == "none" {
                s.translate = [Length::default(); 2];
            } else {
                if let Some(l) = token_to_length(t0) {
                    s.translate[0] = l;
                }
                if let Some(l) = v.get(1).and_then(token_to_length) {
                    s.translate[1] = l;
                }
            }
        }
        P::TransformOrigin => {
            let kw_len = |t: &Token| -> Option<Length> {
                if t.ty == TokenType::Ident {
                    match t.text.as_str() {
                        "left" | "top" => return Some(Length::pct(0.0)),
                        "center" => return Some(Length::pct(50.0)),
                        "right" | "bottom" => return Some(Length::pct(100.0)),
                        _ => {}
                    }
                }
                token_to_length(t)
            };
            if let Some(l) = kw_len(t0) {
                s.origin[0] = l;
            }
            if let Some(l) = v.get(1).and_then(kw_len) {
                s.origin[1] = l;
            }
        }
        P::TransitionProperty => {
            s.transition_property.clear();
            for part in split_comma(v) {
                if let Some(t) = part.first() {
                    s.transition_property.push(t.text.clone());
                }
            }
        }
        P::TransitionDuration | P::TransitionDelay => {
            let dst = if prop == P::TransitionDuration { &mut s.transition_duration } else { &mut s.transition_delay };
            dst.clear();
            for part in split_comma(v) {
                if let Some(t) = part.first() {
                    dst.push(token_time(t));
                }
            }
        }
        P::TransitionTimingFunction => {
            s.transition_ease.clear();
            for part in split_comma(v) {
                let e = part.first().map_or("", |t| t.text.as_str());
                s.transition_ease.push(match e {
                    "linear" => Ease::Linear,
                    "ease-in" => Ease::EaseIn,
                    "ease-out" => Ease::EaseOut,
                    "ease-in-out" => Ease::EaseInOut,
                    _ => Ease::Ease,
                });
            }
        }
        P::SliceLeft | P::SliceTop | P::SliceRight | P::SliceBottom => num(&mut s.slice[prop.offset(P::SliceLeft)]),
    }
}

pub fn copy_property(d: &mut ComputedStyle, s: &ComputedStyle, p: Prop) {
    use Prop as P;
    match p {
        P::Display => d.display_none = s.display_none,
        P::Visibility => d.hidden = s.hidden,
        P::Overflow => d.overflow_hidden = s.overflow_hidden,
        P::Position => d.absolute = s.absolute,
        P::Left => d.left = s.left,
        P::Top => d.top = s.top,
        P::Right => d.right = s.right,
        P::Bottom => d.bottom = s.bottom,
        P::Width => d.width = s.width,
        P::Height => d.height = s.height,
        P::MinWidth => d.min_width = s.min_width,
        P::MinHeight => d.min_height = s.min_height,
        P::MaxWidth => d.max_width = s.max_width,
        P::MaxHeight => d.max_height = s.max_height,
        P::FlexDirection => d.flex_direction = s.flex_direction,
        P::FlexWrap => d.flex_wrap = s.flex_wrap,
        P::FlexGrow => d.flex_grow = s.flex_grow,
        P::FlexShrink => d.flex_shrink = s.flex_shrink,
        P::FlexBasis => d.flex_basis = s.flex_basis,
        P::AlignItems => d.align_items = s.align_items,
        P::AlignSelf => d.align_self = s.align_self,
        P::AlignContent => d.align_content = s.align_content,
        P::JustifyContent => d.justify_content = s.justify_content,
        P::Color => d.color = s.color,
        P::FontSize => d.font_size = s.font_size,
        P::Font => d.font = s.font.clone(),
        P::FontStyle => d.font_style = s.font_style,
        P::TextAlign => d.text_align = s.text_align,
        P::WhiteSpace => d.no_wrap = s.no_wrap,
        P::LetterSpacing => d.letter_spacing = s.letter_spacing,
        P::BackgroundColor => d.background = s.background,
        P::Opacity => d.opacity = s.opacity,
        _ => {
            if let Some(v) = get_animatable(s, p) {
                set_animatable(d, p, &v);
            }
        }
    }
}

// ------------------------------------------------------------------ animatable properties

pub fn get_animatable(s: &ComputedStyle, p: Prop) -> Option<[f32; 4]> {
    use Prop as P;
    let c4 = |c: &Color| Some([c.r, c.g, c.b, c.a]);
    let l1 = |l: &Length| (l.unit == Unit::Px).then_some([l.v, 0.0, 0.0, 0.0]);
    let f1 = |f: f32| Some([f, 0.0, 0.0, 0.0]);
    match p {
        P::Opacity => f1(s.opacity),
        P::BackgroundColor => c4(&s.background),
        P::Color => c4(&s.color),
        P::BackgroundImageTint => c4(&s.image_tint),
        P::BorderLeftColor | P::BorderTopColor | P::BorderRightColor | P::BorderBottomColor => {
            c4(&s.border_color[p.offset(P::BorderLeftColor)])
        }
        P::BorderLeftWidth | P::BorderTopWidth | P::BorderRightWidth | P::BorderBottomWidth => {
            f1(s.border_width[p.offset(P::BorderLeftWidth)])
        }
        P::BorderTopLeftRadius | P::BorderTopRightRadius | P::BorderBottomRightRadius | P::BorderBottomLeftRadius => {
            l1(&s.radius[p.offset(P::BorderTopLeftRadius)])
        }
        P::Width => l1(&s.width),
        P::Height => l1(&s.height),
        P::Left => l1(&s.left),
        P::Top => l1(&s.top),
        P::Right => l1(&s.right),
        P::Bottom => l1(&s.bottom),
        P::MarginLeft | P::MarginTop | P::MarginRight | P::MarginBottom => l1(&s.margin[p.offset(P::MarginLeft)]),
        P::PaddingLeft | P::PaddingTop | P::PaddingRight | P::PaddingBottom => l1(&s.padding[p.offset(P::PaddingLeft)]),
        P::FontSize => f1(s.font_size),
        P::Rotate => f1(s.rotate),
        P::Scale => Some([s.scale.x, s.scale.y, 0.0, 0.0]),
        P::Translate => {
            if s.translate[0].unit == Unit::Percent || s.translate[1].unit == Unit::Percent {
                None
            } else {
                Some([s.translate[0].v, s.translate[1].v, 0.0, 0.0])
            }
        }
        P::FlexGrow => f1(s.flex_grow),
        _ => None,
    }
}

pub fn set_animatable(s: &mut ComputedStyle, p: Prop, v: &[f32; 4]) {
    use Prop as P;
    let c4 = Color::rgba(v[0], v[1], v[2], v[3]);
    match p {
        P::Opacity => s.opacity = v[0],
        P::BackgroundColor => s.background = c4,
        P::Color => s.color = c4,
        P::BackgroundImageTint => s.image_tint = c4,
        P::BorderLeftColor | P::BorderTopColor | P::BorderRightColor | P::BorderBottomColor => {
            s.border_color[p.offset(P::BorderLeftColor)] = c4
        }
        P::BorderLeftWidth | P::BorderTopWidth | P::BorderRightWidth | P::BorderBottomWidth => {
            s.border_width[p.offset(P::BorderLeftWidth)] = v[0]
        }
        P::BorderTopLeftRadius | P::BorderTopRightRadius | P::BorderBottomRightRadius | P::BorderBottomLeftRadius => {
            s.radius[p.offset(P::BorderTopLeftRadius)] = Length::px(v[0])
        }
        P::Width => s.width = Length::px(v[0]),
        P::Height => s.height = Length::px(v[0]),
        P::Left => s.left = Length::px(v[0]),
        P::Top => s.top = Length::px(v[0]),
        P::Right => s.right = Length::px(v[0]),
        P::Bottom => s.bottom = Length::px(v[0]),
        P::MarginLeft | P::MarginTop | P::MarginRight | P::MarginBottom => {
            s.margin[p.offset(P::MarginLeft)] = Length::px(v[0])
        }
        P::PaddingLeft | P::PaddingTop | P::PaddingRight | P::PaddingBottom => {
            s.padding[p.offset(P::PaddingLeft)] = Length::px(v[0])
        }
        P::FontSize => s.font_size = v[0],
        P::Rotate => s.rotate = v[0],
        P::Scale => s.scale = Vec2::new(v[0], v[1]),
        P::Translate => s.translate = [Length::px(v[0]), Length::px(v[1])],
        P::FlexGrow => s.flex_grow = v[0],
        _ => {}
    }
}

/// Properties that change the flex layout or the measured size of text and images.
pub(crate) fn layout_differs(a: &ComputedStyle, b: &ComputedStyle) -> bool {
    a.display_none != b.display_none
        || a.overflow_hidden != b.overflow_hidden
        || a.absolute != b.absolute
        || a.left != b.left
        || a.top != b.top
        || a.right != b.right
        || a.bottom != b.bottom
        || a.width != b.width
        || a.height != b.height
        || a.min_width != b.min_width
        || a.min_height != b.min_height
        || a.max_width != b.max_width
        || a.max_height != b.max_height
        || a.flex_direction != b.flex_direction
        || a.flex_wrap != b.flex_wrap
        || a.flex_grow != b.flex_grow
        || a.flex_shrink != b.flex_shrink
        || a.flex_basis != b.flex_basis
        || a.align_items != b.align_items
        || a.align_self != b.align_self
        || a.align_content != b.align_content
        || a.justify_content != b.justify_content
        || a.margin != b.margin
        || a.padding != b.padding
        || a.border_width != b.border_width
        || a.background_image != b.background_image
        || a.scale_mode != b.scale_mode
        || a.font_size != b.font_size
        || a.font != b.font
        || a.font_style != b.font_style
        || a.text_align != b.text_align
        || a.no_wrap != b.no_wrap
        || a.ellipsis != b.ellipsis
        || a.letter_spacing != b.letter_spacing
        || a.slice != b.slice
}

/// Properties of the element's transform (applied after layout).
pub(crate) fn transform_differs(a: &ComputedStyle, b: &ComputedStyle) -> bool {
    a.rotate != b.rotate || a.scale != b.scale || a.translate != b.translate || a.origin != b.origin
}

pub(crate) fn affects_transform(p: Prop) -> bool {
    matches!(p, Prop::Rotate | Prop::Scale | Prop::Translate)
}

pub fn affects_layout(p: Prop) -> bool {
    use Prop as P;
    !matches!(
        p,
        P::Opacity
            | P::BackgroundColor
            | P::Color
            | P::BackgroundImageTint
            | P::BorderLeftColor
            | P::BorderTopColor
            | P::BorderRightColor
            | P::BorderBottomColor
            | P::BorderTopLeftRadius
            | P::BorderTopRightRadius
            | P::BorderBottomRightRadius
            | P::BorderBottomLeftRadius
            | P::Rotate
            | P::Scale
            | P::Translate
    )
}

pub fn ease_value(e: Ease, t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    match e {
        Ease::Linear => t,
        Ease::EaseIn => t * t * t,
        Ease::EaseOut => {
            let u = 1.0 - t;
            1.0 - u * u * u
        }
        Ease::EaseInOut => {
            if t < 0.5 {
                4.0 * t * t * t
            } else {
                1.0 - (-2.0 * t + 2.0).powf(3.0) / 2.0
            }
        }
        Ease::Ease => t * t * (3.0 - 2.0 * t),
    }
}

// ------------------------------------------------------------------ matching

fn match_simple_data(s: &SimpleSelector, ty: &str, d: &NodeData) -> bool {
    if !s.ty.is_empty() && s.ty != ty {
        return false;
    }
    if !s.id.is_empty() && s.id != d.name {
        return false;
    }
    if !s.classes.iter().all(|c| d.classes.iter().any(|x| x == c)) {
        return false;
    }
    let ps = d.pseudo;
    (ps & s.pseudo) == s.pseudo && (ps & s.not_pseudo) == 0
}

/// Parts `..=part` of `sel` match `e` and its ancestors.
fn match_from(sel: &ComplexSelector, part: usize, e: Option<Element>) -> bool {
    let Some(e) = e else { return false };
    let node = node_of(e);
    let d = node.d.borrow();
    match_part(sel, part, node.kind.type_name(), &d)
}

/// `match_from` for an element whose data is already borrowed, walking a pre-built ancestor slice (closest parent
/// last) to avoid registry lookups during a top-down restyle pass.
fn match_part_with_ancestors(
    sel: &ComplexSelector,
    part: usize,
    ty: &str,
    d: &NodeData,
    ancestors: &[Rc<super::element::Node>],
) -> bool {
    if !match_simple_data(&sel.parts[part], ty, d) {
        return false;
    }
    if part == 0 {
        return true;
    }
    if sel.combinators[part - 1] == '>' {
        let Some((parent, rest)) = ancestors.split_last() else { return false };
        let pd = parent.d.borrow();
        return match_part_with_ancestors(sel, part - 1, parent.kind.type_name(), &pd, rest);
    }
    for i in (0..ancestors.len()).rev() {
        let anc = &ancestors[i];
        let ad = anc.d.borrow();
        if match_part_with_ancestors(sel, part - 1, anc.kind.type_name(), &ad, &ancestors[..i]) {
            return true;
        }
    }
    false
}

/// `match_from` for an element whose data is already borrowed.
fn match_part(sel: &ComplexSelector, part: usize, ty: &str, d: &NodeData) -> bool {
    if !match_simple_data(&sel.parts[part], ty, d) {
        return false;
    }
    if part == 0 {
        return true;
    }
    if sel.combinators[part - 1] == '>' {
        return match_from(sel, part - 1, d.parent);
    }
    let mut a = d.parent;
    while let Some(x) = a {
        let node = node_of(x);
        let xd = node.d.borrow();
        if match_part(sel, part - 1, node.kind.type_name(), &xd) {
            return true;
        }
        a = xd.parent;
    }
    false
}

pub fn selector_matches(sel: &ComplexSelector, e: Element) -> bool {
    !sel.parts.is_empty() && match_from(sel, sel.parts.len() - 1, Some(e))
}

/// Re-serialized USS text of a parsed value (good enough for UXML round trips and debugging views).
pub fn tokens_text(tokens: &[Token]) -> String {
    let mut s = String::new();
    for t in tokens {
        if !s.is_empty() && t.ty != TokenType::Comma {
            s.push(' ');
        }
        match t.ty {
            TokenType::Number => s.push_str(&fmt_g(t.num as f64)),
            TokenType::Dimension => {
                s.push_str(&fmt_g(t.num as f64));
                s.push_str(&t.text);
            }
            TokenType::Percent => {
                s.push_str(&fmt_g(t.num as f64));
                s.push('%');
            }
            TokenType::Hash => {
                s.push('#');
                s.push_str(&t.text);
            }
            TokenType::String => {
                s.push('\'');
                s.push_str(&t.text);
                s.push('\'');
            }
            TokenType::Function => {
                s.push_str(&t.text);
                s.push('(');
                s.push_str(&tokens_text(&t.args));
                s.push(')');
            }
            TokenType::Comma => s.push(','),
            TokenType::Slash => s.push('/'),
            TokenType::Ident => s.push_str(&t.text),
        }
    }
    s
}

fn simple_text(s: &SimpleSelector) -> String {
    let mut t = if s.any { "*".to_string() } else { s.ty.clone() };
    if !s.id.is_empty() {
        t.push('#');
        t.push_str(&s.id);
    }
    for c in &s.classes {
        t.push('.');
        t.push_str(c);
    }
    const P: [(u32, &str); 8] = [
        (pseudo::HOVER, "hover"),
        (pseudo::ACTIVE, "active"),
        (pseudo::FOCUS, "focus"),
        (pseudo::CHECKED, "checked"),
        (pseudo::DISABLED, "disabled"),
        (pseudo::ROOT, "root"),
        (pseudo::SELECTED, "selected"),
        (pseudo::INACTIVE, "inactive"),
    ];
    for (bit, n) in P {
        if s.pseudo & bit != 0 {
            t.push(':');
            t.push_str(n);
        }
        if s.not_pseudo & bit != 0 {
            t.push_str(":not(:");
            t.push_str(n);
            t.push(')');
        }
    }
    t
}

/// A style rule that applies to an element (cascade order), for debugging tools.
#[derive(Clone, Debug, Default)]
pub struct MatchedRule {
    /// Selector text.
    pub selector: String,
    /// The sheet's path ("" for inline).
    pub sheet: String,
    pub line: i32,
    pub specificity: i32,
    /// "property: value".
    pub declarations: Vec<String>,
}

pub fn matched_rules(e: Element) -> Vec<MatchedRule> {
    let mut sheets: Vec<Rc<StyleSheet>> = e.panel().map(|p| p.theme_sheets()).unwrap_or_default();
    let mut chain = Vec::new();
    let mut a = Some(e);
    while let Some(x) = a {
        chain.push(x);
        a = x.parent();
    }
    for x in chain.iter().rev() {
        sheets.extend(x.style_sheets());
    }
    let mut found: Vec<(i32, i32, MatchedRule)> = Vec::new();
    let mut order = 0;
    fn visit(sh: &StyleSheet, e: Element, order: &mut i32, found: &mut Vec<(i32, i32, MatchedRule)>) {
        for imp in &sh.imported_sheets {
            visit(imp, e, order, found);
        }
        for r in &sh.rules {
            for cs in &r.selectors {
                if !selector_matches(cs, e) {
                    continue;
                }
                let mut m = MatchedRule::default();
                for (i, p) in cs.parts.iter().enumerate() {
                    if i > 0 {
                        m.selector += if cs.combinators[i - 1] == '>' { " > " } else { " " };
                    }
                    m.selector += &simple_text(p);
                }
                m.sheet = sh.path.clone();
                m.line = r.line;
                m.specificity = cs.specificity;
                m.declarations =
                    r.declarations.iter().map(|d| format!("{}: {}", d.name, tokens_text(&d.value))).collect();
                found.push((cs.specificity, *order, m));
                break;
            }
            *order += 1;
        }
    }
    for s in &sheets {
        visit(s, e, &mut order, &mut found);
    }
    found.sort_by_key(|f| (f.0, f.1));
    let mut out: Vec<MatchedRule> = found.into_iter().map(|f| f.2).collect();
    let inline = e.inline_declarations();
    if !inline.is_empty() {
        out.push(MatchedRule {
            selector: "inline style".into(),
            declarations: inline.iter().map(|d| format!("{}: {}", d.name, tokens_text(&d.value))).collect(),
            ..Default::default()
        });
    }
    out
}

/// Cache key for sharing identical `ComputedStyle`s within a single restyle pass.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct StyleCacheKey {
    parent: usize,
    len: u8,
    rules: [(usize, u32, u32); 6],
}

/// Reusable buffers and style-sharing cache for a single restyle pass.
#[derive(Default)]
pub(crate) struct StyleScratch {
    /// (specificity, cascade order, sheet index, source index, rule index).
    matches: Vec<(i32, u32, u32, u32, u32)>,
    tmp: Vec<Token>,
    cache: FastMap<StyleCacheKey, (Rc<ComputedStyle>, bool)>,
}

/// Resolves the style of `e` from the sheets (in cascade order) and its inline declarations.
pub fn compute_style(e: Element, parent: Option<&ComputedStyle>, sheets: &[Rc<StyleSheet>]) -> ComputedStyle {
    let mut scratch = StyleScratch::default();
    let parent_rc = parent.map(|p| Rc::new(p.clone()));
    (*compute_style_ex(e, parent_rc.as_ref(), sheets, None, &mut scratch).0).clone()
}

/// `compute_style`, returning a shared `Rc<ComputedStyle>` and whether the result copies a non-inherited property
/// of the parent (`inherit`): the element then has to be restyled whenever the parent's style changes, not only
/// its inherited properties.
pub(crate) fn compute_style_ex(
    e: Element,
    parent: Option<&Rc<ComputedStyle>>,
    sheets: &[Rc<StyleSheet>],
    ancestors: Option<&[Rc<super::element::Node>]>,
    scratch: &mut StyleScratch,
) -> (Rc<ComputedStyle>, bool) {
    let node = node_of(e);
    let d = node.d.borrow();
    let ty = node.kind.type_name();
    // Matching rules: (specificity, cascade order, sheet index, source index, rule index). Only the selectors
    // indexed under the element's name, classes and type (and universal ones) can match; a rule counts once, with
    // its most specific match.
    scratch.matches.clear();
    let matches = &mut scratch.matches;
    let mut base = 0u32;
    for (shi, sh) in sheets.iter().enumerate() {
        let shi = shi as u32;
        let ix = sh.index();
        let mut test = |entries: Option<&Vec<IndexEntry>>| {
            for en in entries.into_iter().flatten() {
                let src = ix.sheet(sh, en.src);
                let rule = &src.rules[en.rule as usize];
                let cs = &rule.selectors[en.selector as usize];
                let matched = match ancestors {
                    Some(anc) => match_part_with_ancestors(cs, cs.parts.len() - 1, ty, &d, anc),
                    None => match_part(cs, cs.parts.len() - 1, ty, &d),
                };
                if matched {
                    matches.push((cs.specificity, base + en.order, shi, en.src, en.rule));
                }
            }
        };
        if !d.name.is_empty() {
            test(ix.by_name.get(d.name.as_str()));
        }
        for c in &d.classes {
            test(ix.by_class.get(c.as_str()));
        }
        test(ix.by_type.get(ty));
        if !ix.universal.is_empty() {
            test(Some(&ix.universal));
        }
        base += ix.rule_count;
    }
    // One entry per rule (several of its selectors may match), then the cascade.
    if matches.len() > 1 {
        matches.sort_unstable_by_key(|m| (m.1, std::cmp::Reverse(m.0)));
        matches.dedup_by_key(|m| m.1);
        matches.sort_unstable_by_key(|m| (m.0, m.1));
    }
    let inline = &d.inline;
    let cache_key = if inline.is_empty() && matches.len() <= 6 {
        let mut rules = [(0usize, 0u32, 0u32); 6];
        for (i, &(_, _, shi, src_i, rule_i)) in matches.iter().enumerate() {
            rules[i] = (Rc::as_ptr(&sheets[shi as usize]) as usize, src_i, rule_i);
        }
        Some(StyleCacheKey { parent: parent.map_or(0, |p| Rc::as_ptr(p) as usize), len: matches.len() as u8, rules })
    } else {
        None
    };
    if let Some(key) = cache_key
        && let Some((cached, uses_parent)) = scratch.cache.get(&key)
    {
        return (cached.clone(), *uses_parent);
    }

    let parent_ref = parent.map(Rc::as_ref);
    let mut out = ComputedStyle::default();
    if let Some(p) = parent_ref {
        out.color = p.color;
        out.font_size = p.font_size;
        out.font = p.font.clone();
        out.font_style = p.font_style;
        out.text_align = p.text_align;
        out.no_wrap = p.no_wrap;
        out.letter_spacing = p.letter_spacing;
        out.hidden = p.hidden;
        out.variables = p.variables.clone();
    }
    // Variables first (they may be used by any declaration of this element).
    let mut own: Option<Variables> = None;
    for &(_, _, shi, src_i, rule_i) in matches.iter() {
        let sh = &sheets[shi as usize];
        let rule = &sh.index().sheet(sh, src_i).rules[rule_i as usize];
        for decl in &rule.declarations {
            if decl.name.starts_with("--") {
                own.get_or_insert_with(|| out.variables.as_deref().cloned().unwrap_or_default())
                    .insert(decl.name.clone(), decl.value.clone());
            }
        }
    }
    for decl in inline {
        if decl.name.starts_with("--") {
            own.get_or_insert_with(|| out.variables.as_deref().cloned().unwrap_or_default())
                .insert(decl.name.clone(), decl.value.clone());
        }
    }
    let has_own_vars = own.is_some();
    if let Some(v) = own {
        out.variables = Some(Rc::new(v));
    }
    let vars = out.variables.clone();
    let mut uses_parent = false;
    let tmp = &mut scratch.tmp;
    let mut apply = |out: &mut ComputedStyle, decl: &Declaration, base: &str| {
        if decl.name.starts_with("--") {
            return;
        }
        let value: &[Token] = if decl.has_var {
            if decl.value.len() == 1
                && decl.value[0].ty == TokenType::Function
                && decl.value[0].text == "var"
                && !decl.value[0].args.is_empty()
                && let Some(resolved) = vars.as_deref().and_then(|v| v.get(&decl.value[0].args[0].text))
                && !contains_var(resolved)
            {
                resolved.as_slice()
            } else {
                tmp.clear();
                substitute_vars(&decl.value, vars.as_deref(), tmp, 0);
                tmp.as_slice()
            }
        } else {
            &decl.value
        };
        if let (Some(p), Some(t)) = (decl.prop, value.first())
            && !prop_inherited(p)
            && t.ty == TokenType::Ident
            && t.text == "inherit"
        {
            uses_parent = true;
        }
        apply_property(out, &decl.name, decl.prop, value, base, parent_ref);
    };
    for &(_, _, shi, src_i, rule_i) in matches.iter() {
        let sh = &sheets[shi as usize];
        let src = sh.index().sheet(sh, src_i);
        let rule = &src.rules[rule_i as usize];
        for decl in &rule.declarations {
            apply(&mut out, decl, &src.path);
        }
    }
    for decl in inline {
        apply(&mut out, decl, "");
    }
    let rc = Rc::new(out);
    if let Some(key) = cache_key
        && !has_own_vars
    {
        scratch.cache.insert(key, (rc.clone(), uses_parent));
    }
    (rc, uses_parent)
}
