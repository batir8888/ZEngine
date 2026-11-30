//! UI Toolkit controls (UIToolkitControls.h, UITKControls.cpp): labels, buttons, images, boxes, fields, toggles,
//! text input, numeric fields, sliders, progress bars, foldouts, dropdowns, radio groups, vector and colour fields,
//! tabs. Scroll and collection views are in `collections`, popup menus in `menu`.
//!
//! Class names follow Unity's ("unity-button", "unity-base-field__label", ...) so USS written for Unity mostly
//! applies. C++ subclassing becomes composition: text elements share [`TextData`], fields [`FieldData`].

use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;

use zengine_assets::Texture;
use zengine_core::Json;
use zengine_math::{Color, Vec2};

use super::collections::{ListView, ScrollView, TreeView};
use super::element::{Element, Handle, Kind, Owned, VisualElement};
use super::events::{Event, EventType, Key, modifiers};
use super::geometry::Rect;
use super::layout::MeasureMode;
use super::menu::{MenuItem, show_menu};
use super::paint::{Painter, TextLayout, layout_text, measure_text};
use super::style::{TextAnchor, pseudo};
use super::util::{atoi, c_format, fmt_g, next_cp_index, prev_cp_index, strtod, strtod_full, strtof, utf8};
use super::uxml::register_element;

/// The font a text element is laid out with (the bold face for bold text when the font has one), and whether bold
/// still has to be faked.
fn face_of(s: &super::style::ComputedStyle) -> (Cow<'_, str>, bool) {
    if s.font_style & 1 == 0 {
        return (Cow::Borrowed(&s.font), false);
    }
    match crate::font::bold_face(&s.font) {
        Some(bold) => (Cow::Owned(bold), false),
        None => (Cow::Borrowed(&s.font), true),
    }
}

// ------------------------------------------------------------------ helpers

pub(crate) fn scale_of(e: Element) -> f32 {
    e.panel().map_or(1.0, |p| p.text_scale())
}
pub(crate) fn parse_bool(v: &str) -> bool {
    v == "true" || v == "True" || v == "1"
}
pub(crate) fn split_list(v: &str) -> Vec<String> {
    v.split(',').map(|s| s.trim_matches(' ').to_string()).collect()
}
pub(crate) fn triangle(p: &mut Painter, a: Vec2, b: Vec2, c: Vec2, col: Color) {
    p.convex_polygon(&[a, b, c], col);
}
/// `e` is `root` or inside it.
pub(crate) fn is_in(root: Element, e: Option<Element>) -> bool {
    e.is_some_and(|e| root.contains_element(e))
}
fn px(v: f32) -> String {
    format!("{}px", fmt_g(v as f64))
}
fn json_f64(v: &Json) -> Option<f64> {
    v.as_f64()
}

// ------------------------------------------------------------------ text elements

/// Layout of the painted text (ellipsis applied), kept until the text, style, box or font atlas changes.
#[derive(Default)]
struct PaintLayout {
    text: String,
    font: String,
    font_size: f32,
    scale: f32,
    width: f32,
    letter_spacing: f32,
    align: i32,
    wrap: bool,
    ellipsis: bool,
    /// Glyphs in the atlas when laid out (a grown atlas may have moved them).
    glyphs: usize,
    valid: bool,
    layout: TextLayout,
}

/// The text of text-bearing elements (C++ `TextElement`: Label, Button, ...).
#[derive(Default)]
pub struct TextData {
    pub text: RefCell<String>,
    paint: RefCell<PaintLayout>,
}

impl TextData {
    pub fn new(text: &str) -> Self {
        Self { text: RefCell::new(text.to_string()), paint: RefCell::default() }
    }
    /// TextElement::SetText.
    pub fn set(&self, e: Element, t: &str) {
        if *self.text.borrow() == t {
            return;
        }
        *self.text.borrow_mut() = t.to_string();
        e.mark_dirty_text();
        e.mark_dirty_repaint();
    }
    pub fn set_attribute(&self, e: Element, attr: &str, value: &str) -> bool {
        if attr == "text" {
            self.set(e, value);
            return true;
        }
        e.base_set_attribute(attr, value)
    }
    pub fn has_measure(e: Element) -> bool {
        e.child_count() == 0
    }
    pub fn measure(&self, e: Element, width: f32, wm: MeasureMode, _h: f32, _hm: MeasureMode) -> Vec2 {
        let s = e.style();
        let scale = scale_of(e);
        let wrap = !s.no_wrap && wm != MeasureMode::Undefined;
        let text = self.text.borrow();
        let (font, _) = face_of(&s);
        let mut m = measure_text(
            if text.is_empty() { " " } else { &text },
            &font,
            s.font_size,
            scale,
            if wm != MeasureMode::Undefined { width } else { 0.0 },
            wrap,
            s.letter_spacing,
        );
        if text.is_empty() {
            m.x = 0.0;
        }
        match wm {
            MeasureMode::Exactly => m.x = width,
            MeasureMode::AtMost => m.x = m.x.min(width),
            MeasureMode::Undefined => {}
        }
        m
    }
    pub fn paint(&self, e: Element, p: &mut Painter) {
        let text = self.text.borrow();
        if text.is_empty() {
            return;
        }
        let s = e.style();
        let cr = e.content_rect();
        let scale = scale_of(e);
        let ellipsis = s.ellipsis && s.no_wrap;
        let mut c = self.paint.borrow_mut();
        let atlas_changed = c.layout.atlas.as_ref().is_some_and(|a| a.glyphs.len() != c.glyphs);
        let (font, faux_bold) = face_of(&s);
        if !c.valid
            || c.text != *text
            || c.font != font
            || c.font_size != s.font_size
            || c.scale != scale
            || c.width != cr.w
            || c.letter_spacing != s.letter_spacing
            || c.align != s.text_align as i32
            || c.wrap != !s.no_wrap
            || c.ellipsis != ellipsis
            || atlas_changed
        {
            let mut t =
                layout_text(&text, &font, s.font_size, scale, cr.w, !s.no_wrap, s.text_align, cr.w, s.letter_spacing);
            if ellipsis && t.width > cr.w + 0.5 && cr.w > 0.0 {
                // Longest prefix for which "text…" fits (binary search over code point boundaries).
                let cuts: Vec<usize> = text.char_indices().map(|(i, _)| i).filter(|&i| i > 0).collect();
                let fit = |len: usize| {
                    layout_text(
                        &format!("{}\u{2026}", &text[..len]),
                        &font,
                        s.font_size,
                        scale,
                        cr.w,
                        false,
                        s.text_align,
                        cr.w,
                        s.letter_spacing,
                    )
                };
                let (mut lo, mut hi) = (0usize, cuts.len());
                let mut best = fit(0);
                while lo < hi {
                    let mid = (lo + hi) / 2;
                    let m = fit(cuts[mid]);
                    if m.width <= cr.w + 0.5 {
                        best = m;
                        lo = mid + 1;
                    } else {
                        hi = mid;
                    }
                }
                t = best;
            }
            c.text = text.clone();
            c.font = font.into_owned();
            c.font_size = s.font_size;
            c.scale = scale;
            c.width = cr.w;
            c.letter_spacing = s.letter_spacing;
            c.align = s.text_align as i32;
            c.wrap = !s.no_wrap;
            c.ellipsis = ellipsis;
            c.glyphs = t.atlas.as_ref().map_or(0, |a| a.glyphs.len());
            c.layout = t;
            c.valid = true;
        }
        let t = &c.layout;
        let row = s.text_align as i32 / 3;
        let mut y = cr.y;
        if row == 1 {
            y += ((cr.h - t.height) * 0.5).floor();
        }
        if row == 2 {
            y += cr.h - t.height;
        }
        p.text(t, Vec2::new(cr.x, y), s.color);
        if faux_bold {
            // faux bold: no bold face next to the font file
            p.text(t, Vec2::new(cr.x + 0.6 / scale, y), s.color);
        }
    }
}

macro_rules! text_kind {
    ($t:ty, $name:expr) => {
        impl Kind for $t {
            fn type_name(&self) -> &'static str {
                $name
            }
            fn text_data(&self) -> Option<&TextData> {
                Some(&self.text)
            }
            fn has_measure(&self, e: Element) -> bool {
                TextData::has_measure(e)
            }
            fn measure(&self, e: Element, w: f32, wm: MeasureMode, h: f32, hm: MeasureMode) -> Vec2 {
                self.text.measure(e, w, wm, h, hm)
            }
            fn paint_content(&self, e: Element, p: &mut Painter) {
                self.text.paint(e, p)
            }
            fn set_attribute(&self, e: Element, attr: &str, value: &str) -> bool {
                self.text.set_attribute(e, attr, value)
            }
            fn handle_event(&self, e: Element, ev: &mut Event) {
                self.on_event(e, ev)
            }
        }
    };
}

/// A text element (C++ `TextElement`).
#[derive(Default)]
pub struct TextElement {
    pub text: TextData,
}
impl TextElement {
    #[allow(clippy::new_ret_no_self)]
    pub fn new(text: &str) -> Owned<TextElement> {
        let o = Owned::new(TextElement { text: TextData::new(text) });
        o.add_class("unity-text-element");
        o
    }
    fn on_event(&self, _e: Element, _ev: &mut Event) {}
}
text_kind!(TextElement, "TextElement");

#[derive(Default)]
pub struct Label {
    pub text: TextData,
}
impl Label {
    #[allow(clippy::new_ret_no_self)]
    pub fn new(text: &str) -> Owned<Label> {
        let o = Owned::new(Label { text: TextData::new(text) });
        o.add_class("unity-text-element");
        o.add_class("unity-label");
        o
    }
    fn on_event(&self, _e: Element, _ev: &mut Event) {}
}
text_kind!(Label, "Label");

pub type ClickFn = Rc<dyn Fn()>;

#[derive(Default)]
pub struct Button {
    pub text: TextData,
    pub clicked: RefCell<Option<ClickFn>>,
}
impl Button {
    #[allow(clippy::new_ret_no_self)]
    pub fn new(text: &str) -> Owned<Button> {
        let o = Owned::new(Button { text: TextData::new(text), clicked: RefCell::new(None) });
        o.add_class("unity-text-element");
        o.add_class("unity-button");
        o.set_focusable(true);
        o
    }
    /// A button with a click action.
    pub fn with_click(text: &str, f: impl Fn() + 'static) -> Owned<Button> {
        let o = Self::new(text);
        o.set_clicked(f);
        o
    }
    fn click(&self) {
        let f = self.clicked.borrow().clone();
        if let Some(f) = f {
            f();
        }
    }
    fn on_event(&self, e: Element, ev: &mut Event) {
        if ev.current_target != Some(e) {
            return;
        }
        match ev.ty {
            EventType::PointerDown if ev.button == 0 => {
                e.set_pseudo(pseudo::ACTIVE, true);
                if let Some(p) = e.panel() {
                    p.capture_pointer(e);
                }
            }
            EventType::PointerUp if ev.button == 0 => {
                e.set_pseudo(pseudo::ACTIVE, false);
                if let Some(p) = e.panel() {
                    p.release_pointer(e);
                }
            }
            EventType::Click => {
                self.click();
                ev.stop_propagation();
            }
            EventType::KeyDown if (ev.key == Key::Enter || ev.key == Key::Space) && e.has_focus() => {
                self.click();
                ev.prevent_default();
            }
            _ => {}
        }
    }
}
text_kind!(Button, "Button");

impl Handle<Button> {
    pub fn set_clicked(self, f: impl Fn() + 'static) {
        *self.kind().clicked.borrow_mut() = Some(Rc::new(f));
    }
    pub fn clear_clicked(self) {
        *self.kind().clicked.borrow_mut() = None;
    }
}

// ------------------------------------------------------------------ Image

pub struct Image {
    /// Project path or "builtin:..." (loaded through the panel).
    pub source: RefCell<String>,
    /// Takes precedence over `source`.
    pub texture: RefCell<Option<Arc<Texture>>>,
    pub uv: Cell<Rect>,
    /// 0 stretch, 1 scale-and-crop, 2 scale-to-fit.
    pub scale_mode: Cell<u8>,
    pub tint: Cell<Color>,
}
impl Image {
    #[allow(clippy::new_ret_no_self)]
    pub fn new() -> Owned<Image> {
        let o = Owned::new(Image {
            source: RefCell::new(String::new()),
            texture: RefCell::new(None),
            uv: Cell::new(Rect::new(0.0, 0.0, 1.0, 1.0)),
            scale_mode: Cell::new(2),
            tint: Cell::new(Color::rgba(1.0, 1.0, 1.0, 1.0)),
        });
        o.add_class("unity-image");
        o
    }
    fn resolve(&self, e: Element) -> Option<Arc<Texture>> {
        if let Some(t) = self.texture.borrow().clone() {
            return Some(t);
        }
        let src = self.source.borrow().clone();
        if src.is_empty() {
            return None;
        }
        e.panel().and_then(|p| p.load_texture(&src))
    }
}
impl Kind for Image {
    fn type_name(&self) -> &'static str {
        "Image"
    }
    fn has_measure(&self, e: Element) -> bool {
        e.child_count() == 0
    }
    fn measure(&self, e: Element, width: f32, wm: MeasureMode, height: f32, hm: MeasureMode) -> Vec2 {
        let uv = self.uv.get();
        let mut s =
            self.resolve(e).map_or(Vec2::default(), |t| Vec2::new(t.width as f32 * uv.w, t.height as f32 * uv.h));
        if wm == MeasureMode::Exactly {
            s.x = width;
        }
        if hm == MeasureMode::Exactly {
            s.y = height;
        }
        s
    }
    fn set_attribute(&self, e: Element, attr: &str, value: &str) -> bool {
        match attr {
            "source" | "image" | "src" => {
                *self.source.borrow_mut() = value.to_string();
                e.mark_dirty_layout();
                true
            }
            "scale-mode" => {
                self.scale_mode.set(match value {
                    "StretchToFill" => 0,
                    "ScaleAndCrop" => 1,
                    _ => 2,
                });
                true
            }
            _ => e.base_set_attribute(attr, value),
        }
    }
    fn paint_content(&self, e: Element, p: &mut Painter) {
        let Some(t) = self.resolve(e) else { return };
        let uv = self.uv.get();
        let r = e.content_rect();
        let mut dst = r;
        let mut u = uv;
        let ar = (t.width as f32 * uv.w) / (t.height as f32 * uv.h).max(1.0);
        let rr = r.w / r.h.max(1e-3);
        if self.scale_mode.get() == 2 {
            if ar > rr {
                let h = r.w / ar;
                dst = Rect::new(r.x, r.y + (r.h - h) * 0.5, r.w, h);
            } else {
                let w = r.h * ar;
                dst = Rect::new(r.x + (r.w - w) * 0.5, r.y, w, r.h);
            }
        } else if self.scale_mode.get() == 1 {
            if ar > rr {
                let k = rr / ar;
                u = Rect::new(uv.x + uv.w * (1.0 - k) * 0.5, uv.y, uv.w * k, uv.h);
            } else {
                let k = ar / rr;
                u = Rect::new(uv.x, uv.y + uv.h * (1.0 - k) * 0.5, uv.w, uv.h * k);
            }
        }
        p.image(dst, Some(&t), u, self.tint.get());
    }
}
impl Handle<Image> {
    pub fn set_source(self, s: &str) {
        *self.kind().source.borrow_mut() = s.to_string();
        self.mark_dirty_layout();
        self.mark_dirty_repaint();
    }
    pub fn set_texture(self, t: Option<Arc<Texture>>) {
        *self.kind().texture.borrow_mut() = t;
        self.mark_dirty_layout();
        self.mark_dirty_repaint();
    }
}

// ------------------------------------------------------------------ Box, TemplateContainer, GroupBox, HelpBox

#[derive(Default)]
pub struct BoxElement;
impl Kind for BoxElement {
    fn type_name(&self) -> &'static str {
        "Box"
    }
}
impl BoxElement {
    #[allow(clippy::new_ret_no_self)]
    pub fn new() -> Owned<BoxElement> {
        let o = Owned::new(BoxElement);
        o.add_class("unity-box");
        o
    }
}

#[derive(Default)]
pub struct TemplateContainer {
    pub template_id: RefCell<String>,
}
impl Kind for TemplateContainer {
    fn type_name(&self) -> &'static str {
        "TemplateContainer"
    }
}
impl TemplateContainer {
    #[allow(clippy::new_ret_no_self)]
    pub fn new() -> Owned<TemplateContainer> {
        Owned::new(TemplateContainer::default())
    }
}

pub struct GroupBox {
    pub title: Cell<Handle<Label>>,
}
impl GroupBox {
    #[allow(clippy::new_ret_no_self)]
    pub fn new() -> Owned<GroupBox> {
        let o = Owned::new(GroupBox { title: Cell::new(Handle::NONE) });
        o.add_class("unity-group-box");
        let title = o.hierarchy_add(Label::new(""));
        title.add_class("unity-group-box__label");
        title.set_style("display", "none");
        o.kind().title.set(title);
        o
    }
}
impl Kind for GroupBox {
    fn type_name(&self) -> &'static str {
        "GroupBox"
    }
    fn set_text(&self, _e: Element, t: &str) {
        let title = self.title.get();
        title.set_text(t);
        title.set_style("display", if t.is_empty() { "none" } else { "" });
    }
    fn text(&self, _e: Element) -> String {
        self.title.get().text()
    }
    fn set_attribute(&self, e: Element, attr: &str, value: &str) -> bool {
        if attr == "text" || attr == "label" {
            self.set_text(e, value);
            return true;
        }
        e.base_set_attribute(attr, value)
    }
}
impl Handle<GroupBox> {
    pub fn title(self) -> Handle<Label> {
        self.kind().title.get()
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum HelpBoxType {
    #[default]
    None,
    Info,
    Warning,
    Error,
}

pub struct HelpBox {
    pub label: Cell<Handle<Label>>,
    pub icon: Cell<Element>,
    pub ty: Cell<HelpBoxType>,
}
impl HelpBox {
    #[allow(clippy::new_ret_no_self)]
    pub fn new(text: &str, ty: HelpBoxType) -> Owned<HelpBox> {
        let o = Self::create();
        o.set_text(text);
        o.set_type(ty);
        o
    }
    /// The default-constructed help box (no message type set yet).
    pub fn create() -> Owned<HelpBox> {
        let o = Owned::new(HelpBox {
            label: Cell::new(Handle::NONE),
            icon: Cell::new(Element::NONE),
            ty: Cell::new(HelpBoxType::None),
        });
        o.add_class("unity-help-box");
        let icon = o.hierarchy_add(VisualElement::new());
        icon.add_class("unity-help-box__icon");
        let label = o.hierarchy_add(Label::new(""));
        label.add_class("unity-help-box__label");
        let h = o.handle();
        icon.set_generate_visual_content(move |p, r| {
            let ty = h.kind().ty.get();
            if ty == HelpBoxType::None {
                return;
            }
            let c = match ty {
                HelpBoxType::Error => Color::rgba(0.9, 0.3, 0.28, 1.0),
                HelpBoxType::Warning => Color::rgba(0.95, 0.75, 0.2, 1.0),
                _ => Color::rgba(0.45, 0.7, 1.0, 1.0),
            };
            let s = r.w.min(r.h);
            let rad = [s * 0.5; 4];
            p.fill_rect(Rect::new((r.w - s) * 0.5, (r.h - s) * 0.5, s, s), c, Some(&rad));
        });
        {
            let k = o.kind();
            k.icon.set(icon.el());
            k.label.set(label);
        }
        o
    }
}
impl Kind for HelpBox {
    fn type_name(&self) -> &'static str {
        "HelpBox"
    }
    fn set_text(&self, _e: Element, t: &str) {
        self.label.get().set_text(t);
    }
    fn text(&self, _e: Element) -> String {
        self.label.get().text()
    }
    fn set_attribute(&self, e: Element, attr: &str, value: &str) -> bool {
        match attr {
            "text" => self.set_text(e, value),
            "message-type" => e.cast::<HelpBox>().set_type(match value {
                "Info" => HelpBoxType::Info,
                "Warning" => HelpBoxType::Warning,
                "Error" => HelpBoxType::Error,
                _ => HelpBoxType::None,
            }),
            _ => return e.base_set_attribute(attr, value),
        }
        true
    }
}
impl Handle<HelpBox> {
    pub fn set_type(self, t: HelpBoxType) {
        let icon = {
            let k = self.kind();
            k.ty.set(t);
            k.icon.get()
        };
        icon.set_style("display", if t == HelpBoxType::None { "none" } else { "" });
        self.remove_class("unity-help-box--info");
        self.remove_class("unity-help-box--warning");
        self.remove_class("unity-help-box--error");
        match t {
            HelpBoxType::Info => self.add_class("unity-help-box--info"),
            HelpBoxType::Warning => self.add_class("unity-help-box--warning"),
            HelpBoxType::Error => self.add_class("unity-help-box--error"),
            HelpBoxType::None => {}
        }
    }
    pub fn help_type(self) -> HelpBoxType {
        self.kind().ty.get()
    }
    pub fn label_handle(self) -> Handle<Label> {
        self.kind().label.get()
    }
    pub fn icon(self) -> Element {
        self.kind().icon.get()
    }
}

// ------------------------------------------------------------------ BaseField

/// A labelled input: `[label][input]` (C++ `BaseField`). Values travel as JSON for binding and change events.
pub struct FieldData {
    pub label_element: Cell<Element>,
    pub input_element: Cell<Element>,
}
impl Default for FieldData {
    fn default() -> Self {
        Self { label_element: Cell::new(Element::NONE), input_element: Cell::new(Element::NONE) }
    }
}

/// The BaseField constructor: the label and the input element.
pub fn init_base_field(e: Element) {
    e.add_class("unity-base-field");
    let label = e.hierarchy_add(Label::new(""));
    label.add_class("unity-base-field__label");
    label.set_style("display", "none");
    let input = e.hierarchy_add(VisualElement::new());
    input.add_class("unity-base-field__input");
    let node = super::element::node_of(e);
    let f = node.kind.field_data().expect("field kind");
    f.label_element.set(label.el());
    f.input_element.set(input.el());
}

/// BaseField::SetAttribute.
pub fn field_set_attribute(e: Element, attr: &str, value: &str) -> bool {
    match attr {
        "label" => {
            e.set_label(value);
            true
        }
        "value" => {
            let j = match serde_json::from_str::<Json>(value) {
                Ok(j) if !j.is_object() => j,
                _ => Json::String(value.to_string()),
            };
            e.set_value_json(&j, false);
            true
        }
        _ => e.base_set_attribute(attr, value),
    }
}

/// A plain labelled field (C++ `BaseField` used directly).
#[derive(Default)]
pub struct BaseField {
    pub field: FieldData,
}
impl BaseField {
    #[allow(clippy::new_ret_no_self)]
    pub fn new() -> Owned<BaseField> {
        let o = Owned::new(BaseField::default());
        init_base_field(o.el());
        o
    }
}
impl Kind for BaseField {
    fn type_name(&self) -> &'static str {
        "BaseField"
    }
    fn field_data(&self) -> Option<&FieldData> {
        Some(&self.field)
    }
    fn is_bindable(&self) -> bool {
        true
    }
    fn set_attribute(&self, e: Element, attr: &str, value: &str) -> bool {
        field_set_attribute(e, attr, value)
    }
}

// ------------------------------------------------------------------ Toggle

pub struct Toggle {
    pub field: FieldData,
    pub value: Cell<bool>,
    pub checkmark: Cell<Element>,
    pub text_element: Cell<Handle<Label>>,
}
impl Toggle {
    #[allow(clippy::new_ret_no_self)]
    pub fn new(label: &str) -> Owned<Toggle> {
        let o = Owned::new(Toggle {
            field: FieldData::default(),
            value: Cell::new(false),
            checkmark: Cell::new(Element::NONE),
            text_element: Cell::new(Handle::NONE),
        });
        let e = o.el();
        init_base_field(e);
        o.add_class("unity-toggle");
        o.set_focusable(true);
        let input = e.input_element().unwrap();
        input.add_class("unity-toggle__input");
        let checkmark = input.hierarchy_add(VisualElement::new());
        checkmark.add_class("unity-toggle__checkmark");
        let h = o.handle();
        checkmark.set_generate_visual_content(move |p, r| {
            if !h.value() {
                return;
            }
            let c = h.checkmark().style().color;
            p.begin_path();
            p.move_to(Vec2::new(r.w * 0.2, r.h * 0.52));
            p.line_to(Vec2::new(r.w * 0.42, r.h * 0.74));
            p.line_to(Vec2::new(r.w * 0.8, r.h * 0.28));
            p.stroke(c, (r.w * 0.14).max(1.5));
        });
        let text = input.hierarchy_add(Label::new(""));
        text.add_class("unity-toggle__text");
        text.set_style("display", "none");
        {
            let k = o.kind();
            k.checkmark.set(checkmark.el());
            k.text_element.set(text);
        }
        if !label.is_empty() {
            o.set_label(label);
        }
        o
    }
}
impl Kind for Toggle {
    fn type_name(&self) -> &'static str {
        "Toggle"
    }
    fn field_data(&self) -> Option<&FieldData> {
        Some(&self.field)
    }
    fn is_bindable(&self) -> bool {
        true
    }
    fn get_value_json(&self) -> Json {
        Json::Bool(self.value.get())
    }
    fn set_value_json(&self, e: Element, v: &Json, notify: bool) {
        let b = v.as_bool().unwrap_or_else(|| v.as_f64().is_some_and(|x| x != 0.0));
        e.cast::<Toggle>().set_value(b, notify);
    }
    /// The text to the right of the checkmark.
    fn set_text(&self, _e: Element, t: &str) {
        let te = self.text_element.get();
        te.set_text(t);
        te.set_style("display", if t.is_empty() { "none" } else { "" });
    }
    fn set_attribute(&self, e: Element, attr: &str, value: &str) -> bool {
        match attr {
            "text" => self.set_text(e, value),
            "value" => e.cast::<Toggle>().set_value(parse_bool(value), false),
            _ => return field_set_attribute(e, attr, value),
        }
        true
    }
    fn handle_event(&self, e: Element, ev: &mut Event) {
        if ev.current_target != Some(e) {
            return;
        }
        let h = e.cast::<Toggle>();
        let input = self.field.input_element.get();
        let label = self.field.label_element.get();
        if ev.ty == EventType::Click && (is_in(input, ev.target) || is_in(label, ev.target)) {
            h.set_value(!self.value.get(), true);
            ev.stop_propagation();
        } else if ev.ty == EventType::KeyDown && (ev.key == Key::Space || ev.key == Key::Enter) && e.has_focus() {
            h.set_value(!self.value.get(), true);
            ev.prevent_default();
        }
    }
}
impl Handle<Toggle> {
    pub fn value(self) -> bool {
        self.kind().value.get()
    }
    pub fn set_value(self, v: bool, notify: bool) {
        let (input, checkmark) = {
            let k = self.kind();
            if k.value.get() == v {
                return;
            }
            k.value.set(v);
            (k.field.input_element.get(), k.checkmark.get())
        };
        self.set_pseudo(pseudo::CHECKED, v);
        input.set_pseudo(pseudo::CHECKED, v);
        checkmark.set_pseudo(pseudo::CHECKED, v);
        self.mark_dirty_repaint();
        if notify {
            self.send_change(!v, v);
        }
    }
    pub fn checkmark(self) -> Element {
        self.kind().checkmark.get()
    }
    pub fn text_element(self) -> Handle<Label> {
        self.kind().text_element.get()
    }
}

// ------------------------------------------------------------------ TextInput

pub type ActionFn = Rc<dyn Fn()>;

/// The editable text area used by TextField and the numeric fields.
pub struct TextInput {
    pub text: RefCell<String>,
    pub caret: Cell<usize>,
    pub anchor: Cell<usize>,
    pub multiline: Cell<bool>,
    pub password: Cell<bool>,
    pub read_only: Cell<bool>,
    pub max_length: Cell<i32>,
    pub placeholder: RefCell<String>,
    /// After each edit.
    pub on_text_changed: RefCell<Option<ActionFn>>,
    /// Enter (single line) or focus lost.
    pub on_commit: RefCell<Option<ActionFn>>,
    scroll_x: Cell<f32>,
    last_edit: Cell<f64>,
    blink_task: Cell<i32>,
    dragging: Cell<bool>,
}

fn is_space(c: u8) -> bool {
    c == b' ' || c == b'\t' || c == b'\n'
}
fn prev_word(s: &str, mut i: usize) -> usize {
    let b = s.as_bytes();
    while i > 0 && is_space(b[i - 1]) {
        i -= 1;
    }
    while i > 0 && !is_space(b[i - 1]) {
        i = prev_cp_index(s, i);
    }
    i
}
fn next_word(s: &str, mut i: usize) -> usize {
    let b = s.as_bytes();
    while i < b.len() && !is_space(b[i]) {
        i = next_cp_index(s, i);
    }
    while i < b.len() && is_space(b[i]) {
        i += 1;
    }
    i
}
fn cp_count(s: &str) -> usize {
    s.chars().count()
}

impl TextInput {
    #[allow(clippy::new_ret_no_self)]
    pub fn new() -> Owned<TextInput> {
        let o = Owned::new(TextInput {
            text: RefCell::new(String::new()),
            caret: Cell::new(0),
            anchor: Cell::new(0),
            multiline: Cell::new(false),
            password: Cell::new(false),
            read_only: Cell::new(false),
            max_length: Cell::new(-1),
            placeholder: RefCell::new(String::new()),
            on_text_changed: RefCell::new(None),
            on_commit: RefCell::new(None),
            scroll_x: Cell::new(0.0),
            last_edit: Cell::new(0.0),
            blink_task: Cell::new(0),
            dragging: Cell::new(false),
        });
        o.add_class("unity-text-input");
        o.add_class("unity-base-text-field__input");
        o.set_focusable(true);
        o
    }

    fn display(&self) -> String {
        let t = self.text.borrow();
        if !self.password.get() {
            return t.clone();
        }
        "*".repeat(cp_count(&t))
    }
    fn display_to_text(&self, d: usize) -> usize {
        if !self.password.get() {
            return d;
        }
        let t = self.text.borrow();
        let mut i = 0;
        for _ in 0..d {
            if i >= t.len() {
                break;
            }
            i = next_cp_index(&t, i);
        }
        i
    }
    fn text_to_display(&self, t: usize) -> usize {
        if !self.password.get() {
            return t;
        }
        let s = self.text.borrow();
        s[..t.min(s.len())].chars().count()
    }
    fn layout(&self, e: Element) -> TextLayout {
        let s = e.style();
        let cr = e.content_rect();
        let ml = self.multiline.get();
        layout_text(
            &self.display(),
            &face_of(&s).0,
            s.font_size,
            scale_of(e),
            if ml { cr.w } else { 0.0 },
            ml,
            TextAnchor::UpperLeft,
            0.0,
            s.letter_spacing,
        )
    }
    fn caret_from_point(&self, e: Element, local: Vec2) -> usize {
        let t = self.layout(e);
        let cr = e.content_rect();
        let d = self.display();
        let x = local.x - cr.x + self.scroll_x.get();
        let top = cr.y + if self.multiline.get() { 0.0 } else { ((cr.h - t.line_height) * 0.5).floor() };
        if t.lines.is_empty() {
            return 0;
        }
        let line = if t.line_height > 0.0 { ((local.y - top) / t.line_height).floor() as i32 } else { 0 };
        let line = line.clamp(0, t.lines.len() as i32 - 1) as usize;
        let ln = t.lines[line];
        let mut best = ln.begin;
        let mut best_d = f32::MAX;
        let mut i = ln.begin;
        loop {
            let dd = (t.caret_x[i] - x).abs();
            if dd < best_d {
                best_d = dd;
                best = i;
            }
            if i >= ln.end {
                break;
            }
            i = if i < d.len() { next_cp_index(&d, i) } else { i + 1 };
        }
        self.display_to_text(best)
    }
    fn edited(&self, e: Element) {
        if let Some(p) = e.panel() {
            self.last_edit.set(p.time());
        }
        e.mark_dirty_text();
        e.mark_dirty_repaint();
        self.ensure_caret_visible(e);
        let f = self.on_text_changed.borrow().clone();
        if let Some(f) = f {
            f();
        }
    }
    fn delete_selection(&self) {
        let (c, a) = (self.caret.get(), self.anchor.get());
        if c == a {
            return;
        }
        let (lo, hi) = (c.min(a), c.max(a));
        self.text.borrow_mut().replace_range(lo..hi, "");
        self.caret.set(lo);
        self.anchor.set(lo);
    }
    fn insert(&self, e: Element, s: &str) {
        if self.read_only.get() {
            return;
        }
        self.delete_selection();
        let mut add: String = s.to_string();
        if !self.multiline.get() {
            add.retain(|c| c != '\n');
        }
        if self.max_length.get() >= 0 {
            let n = cp_count(&self.text.borrow());
            let room = (self.max_length.get() as usize).saturating_sub(n);
            let cut = add.char_indices().nth(room).map_or(add.len(), |(i, _)| i);
            add.truncate(cut);
        }
        let caret = self.caret.get();
        self.text.borrow_mut().insert_str(caret, &add);
        self.caret.set(caret + add.len());
        self.anchor.set(self.caret.get());
        self.edited(e);
    }
    fn ensure_caret_visible(&self, e: Element) {
        if self.multiline.get() {
            self.scroll_x.set(0.0);
            return;
        }
        let t = self.layout(e);
        let cr = e.content_rect();
        let d = self.text_to_display(self.caret.get()).min(t.caret_x.len() - 1);
        let x = t.caret_x[d];
        let mut sx = self.scroll_x.get();
        if x - sx > cr.w - 2.0 {
            sx = x - cr.w + 2.0;
        }
        if x - sx < 0.0 {
            sx = x;
        }
        self.scroll_x.set(sx.min((t.width - cr.w + 2.0).max(0.0)).max(0.0));
    }
    fn commit(&self) {
        let f = self.on_commit.borrow().clone();
        if let Some(f) = f {
            f();
        }
    }
    fn has_selection(&self) -> bool {
        self.caret.get() != self.anchor.get()
    }
    fn selected_text(&self) -> String {
        let (c, a) = (self.caret.get(), self.anchor.get());
        self.text.borrow()[c.min(a)..c.max(a)].to_string()
    }
    fn select_all(&self, e: Element) {
        self.anchor.set(0);
        self.caret.set(self.text.borrow().len());
        e.mark_dirty_repaint();
    }
}

impl Kind for TextInput {
    fn type_name(&self) -> &'static str {
        "TextInput"
    }
    fn text(&self, _e: Element) -> String {
        self.text.borrow().clone()
    }
    fn set_text(&self, e: Element, t: &str) {
        if *self.text.borrow() == t {
            return;
        }
        *self.text.borrow_mut() = t.to_string();
        let len = t.len();
        // (Clamped to the text and to a code point boundary.)
        let fix = |i: usize| {
            let mut i = i.min(len);
            while !t.is_char_boundary(i) {
                i -= 1;
            }
            i
        };
        self.caret.set(fix(self.caret.get()));
        self.anchor.set(fix(self.anchor.get()));
        e.mark_dirty_text();
        e.mark_dirty_repaint();
    }
    fn has_measure(&self, _e: Element) -> bool {
        true
    }
    fn measure(&self, e: Element, width: f32, wm: MeasureMode, height: f32, hm: MeasureMode) -> Vec2 {
        let s = e.style();
        let d = self.display();
        let ml = self.multiline.get();
        let mut m = measure_text(
            if d.is_empty() { " " } else { &d },
            &face_of(&s).0,
            s.font_size,
            scale_of(e),
            if ml && wm != MeasureMode::Undefined { width } else { 0.0 },
            ml && wm != MeasureMode::Undefined,
            s.letter_spacing,
        );
        match wm {
            MeasureMode::Exactly => m.x = width,
            MeasureMode::AtMost => m.x = m.x.min(width),
            MeasureMode::Undefined => {}
        }
        if hm == MeasureMode::Exactly {
            m.y = height;
        }
        m
    }
    fn handle_event(&self, e: Element, ev: &mut Event) {
        if ev.current_target != Some(e) {
            return;
        }
        let panel = e.panel();
        let shift = ev.modifiers & modifiers::SHIFT != 0;
        let ctrl = ev.modifiers & modifiers::CTRL != 0;
        match ev.ty {
            EventType::PointerDown => {
                if ev.button != 0 {
                    return;
                }
                e.focus();
                self.caret.set(self.caret_from_point(e, ev.local_position));
                if !shift {
                    self.anchor.set(self.caret.get());
                }
                if ev.click_count == 2 {
                    let t = self.text.borrow().clone();
                    let c = self.caret.get();
                    self.anchor.set(prev_word(&t, c));
                    let mut nc = next_word(&t, c);
                    while nc > self.anchor.get() && is_space(t.as_bytes()[nc - 1]) {
                        nc -= 1;
                    }
                    self.caret.set(nc);
                }
                if ev.click_count >= 3 {
                    self.select_all(e);
                }
                self.dragging.set(ev.click_count < 2);
                if let Some(p) = &panel {
                    p.capture_pointer(e);
                    self.last_edit.set(p.time());
                }
                e.mark_dirty_repaint();
            }
            EventType::PointerMove => {
                if !self.dragging.get() {
                    return;
                }
                self.caret.set(self.caret_from_point(e, ev.local_position));
                self.ensure_caret_visible(e);
                e.mark_dirty_repaint();
            }
            EventType::PointerUp => {
                self.dragging.set(false);
                if let Some(p) = &panel {
                    p.release_pointer(e);
                }
            }
            EventType::TextInput => {
                if ev.character >= 32 && ev.character != 127 && !ctrl {
                    self.insert(e, &utf8(ev.character));
                }
                ev.stop_propagation();
            }
            EventType::FocusIn => {
                // The caret blinks only while focused: a scheduled item repaints the panel each time it runs.
                e.unschedule(self.blink_task.get());
                self.blink_task.set(e.schedule(move || e.mark_dirty_repaint(), 250, 250));
            }
            EventType::FocusOut => {
                e.unschedule(self.blink_task.replace(0));
                self.anchor.set(self.caret.get());
                self.scroll_x.set(0.0);
                self.dragging.set(false);
                self.commit();
                e.mark_dirty_repaint();
            }
            EventType::KeyDown => {
                let mut handled = true;
                let prev_caret = self.caret.get();
                let mv = |to: usize| {
                    self.caret.set(to);
                    if !shift {
                        self.anchor.set(to);
                    }
                };
                let text = self.text.borrow().clone();
                let caret = self.caret.get();
                let ml = self.multiline.get();
                match ev.key {
                    Key::Left => {
                        if self.has_selection() && !shift {
                            mv(caret.min(self.anchor.get()));
                        } else {
                            mv(if ctrl { prev_word(&text, caret) } else { prev_cp_index(&text, caret) });
                        }
                    }
                    Key::Right => {
                        if self.has_selection() && !shift {
                            mv(caret.max(self.anchor.get()));
                        } else {
                            mv(if ctrl { next_word(&text, caret) } else { next_cp_index(&text, caret) });
                        }
                    }
                    Key::Home => {
                        let line_start = if ml && !text.is_empty() {
                            let end = caret.max(1).min(text.len());
                            text.as_bytes()[..end].iter().rposition(|&b| b == b'\n').map_or(0, |p| p + 1)
                        } else {
                            0
                        };
                        mv(line_start);
                        if ctrl {
                            mv(0);
                        }
                    }
                    Key::End => {
                        let nl = text[caret..].find('\n').map(|p| p + caret);
                        mv(match nl {
                            Some(nl) if !ctrl && ml => nl,
                            _ => text.len(),
                        });
                    }
                    Key::Up | Key::Down => {
                        if !ml {
                            handled = false;
                        } else {
                            let t = self.layout(e);
                            let d = self.text_to_display(caret);
                            let mut line = 0i32;
                            for (li, l) in t.lines.iter().enumerate() {
                                if d >= l.begin && d <= l.end {
                                    line = li as i32;
                                }
                            }
                            let target = line + if ev.key == Key::Up { -1 } else { 1 };
                            if target < 0 {
                                mv(0);
                            } else if target >= t.lines.len() as i32 {
                                mv(text.len());
                            } else {
                                let cr = e.content_rect();
                                let p = Vec2::new(cr.x + t.caret_x[d], cr.y + (target as f32 + 0.5) * t.line_height);
                                mv(self.caret_from_point(e, p));
                            }
                        }
                    }
                    Key::Backspace => {
                        if !self.read_only.get() {
                            if !self.has_selection() {
                                self.anchor.set(if ctrl {
                                    prev_word(&text, caret)
                                } else {
                                    prev_cp_index(&text, caret)
                                });
                            }
                            self.delete_selection();
                            self.edited(e);
                        }
                    }
                    Key::Delete => {
                        if !self.read_only.get() {
                            if !self.has_selection() {
                                self.anchor.set(if ctrl {
                                    next_word(&text, caret)
                                } else {
                                    next_cp_index(&text, caret)
                                });
                            }
                            self.delete_selection();
                            self.edited(e);
                        }
                    }
                    Key::Enter => {
                        if ml && !ctrl {
                            self.insert(e, "\n");
                        } else {
                            self.commit();
                        }
                    }
                    Key::Escape => e.blur(),
                    Key::A => {
                        if ctrl {
                            self.select_all(e);
                        } else {
                            handled = false;
                        }
                    }
                    Key::C => {
                        let can = panel.as_ref().is_some_and(|p| p.has_set_clipboard());
                        if ctrl && can && self.has_selection() && !self.password.get() {
                            panel.as_ref().unwrap().set_clipboard(&self.selected_text());
                        } else {
                            handled = ctrl;
                        }
                    }
                    Key::X => {
                        if ctrl && !self.read_only.get() && self.has_selection() {
                            if let Some(p) = panel.as_ref().filter(|p| p.has_set_clipboard())
                                && !self.password.get()
                            {
                                p.set_clipboard(&self.selected_text());
                            }
                            self.delete_selection();
                            self.edited(e);
                        } else {
                            handled = ctrl;
                        }
                    }
                    Key::V => {
                        let clip = if ctrl { panel.as_ref().and_then(|p| p.get_clipboard()) } else { None };
                        match clip {
                            Some(c) => self.insert(e, &c),
                            None => handled = ctrl,
                        }
                    }
                    _ => handled = false,
                }
                if handled {
                    ev.prevent_default();
                    ev.stop_propagation();
                    if prev_caret != self.caret.get()
                        && let Some(p) = &panel
                    {
                        self.last_edit.set(p.time());
                    }
                    self.ensure_caret_visible(e);
                    e.mark_dirty_repaint();
                }
            }
            _ => {}
        }
    }
    fn paint_content(&self, e: Element, p: &mut Painter) {
        let s = e.style();
        let cr = e.content_rect();
        let t = self.layout(e);
        let ml = self.multiline.get();
        let top = cr.y + if ml { 0.0 } else { ((cr.h - t.line_height) * 0.5).floor() };
        let saved_clip = p.clip;
        let a = p.transform.apply(Vec2::new(cr.x, cr.y));
        let b = p.transform.apply(Vec2::new(cr.right(), cr.bottom()));
        p.clip = p.clip.intersect(&Rect::new(a.x.min(b.x), a.y.min(b.y), (b.x - a.x).abs(), (b.y - a.y).abs()));
        let focused = e.has_focus();
        let scroll_x = self.scroll_x.get();
        let placeholder = self.placeholder.borrow().clone();
        if self.text.borrow().is_empty() && !placeholder.is_empty() && !focused {
            let ph = layout_text(
                &placeholder,
                &face_of(&s).0,
                s.font_size,
                scale_of(e),
                0.0,
                false,
                TextAnchor::UpperLeft,
                0.0,
                s.letter_spacing,
            );
            let mut c = s.color;
            c.a *= 0.45;
            p.text(&ph, Vec2::new(cr.x, top), c);
        }
        let (caret, anchor) = (self.caret.get(), self.anchor.get());
        if focused && caret != anchor {
            let sa = self.text_to_display(caret.min(anchor));
            let sb = self.text_to_display(caret.max(anchor));
            for (li, ln) in t.lines.iter().enumerate() {
                let x0 = sa.max(ln.begin);
                let x1 = sb.min(ln.end);
                if x0 > x1 || (x0 == x1 && !(sb > ln.end && sa <= ln.end)) {
                    continue;
                }
                let px0 = t.caret_x[x0] - scroll_x;
                let px1 = t.caret_x[x1] - scroll_x + if sb > ln.end { 4.0 } else { 0.0 };
                p.fill_rect(
                    Rect::new(cr.x + px0, top + li as f32 * t.line_height, (px1 - px0).max(1.0), t.line_height),
                    Color::rgba(0.25, 0.5, 0.95, 0.45),
                    None,
                );
            }
        }
        p.text(&t, Vec2::new(cr.x - scroll_x, top), s.color);
        if face_of(&s).1 {
            p.text(&t, Vec2::new(cr.x - scroll_x + 0.6 / scale_of(e), top), s.color);
        }
        if let Some(panel) = e.panel()
            && focused
            && (panel.time() - self.last_edit.get()).rem_euclid(1.0) < 0.55
            && !self.read_only.get()
        {
            let d = self.text_to_display(caret).min(t.caret_x.len() - 1);
            let mut line = 0;
            for (li, l) in t.lines.iter().enumerate() {
                if d >= l.begin && d <= l.end {
                    line = li;
                    if d < l.end {
                        break;
                    }
                }
            }
            p.fill_rect(
                Rect::new(cr.x + t.caret_x[d] - scroll_x, top + line as f32 * t.line_height, 1.0, t.line_height),
                s.color,
                None,
            );
        }
        p.clip = saved_clip;
    }
}

impl Handle<TextInput> {
    pub fn select_all(self) {
        self.kind().select_all(self.el());
    }
    pub fn has_selection(self) -> bool {
        self.kind().has_selection()
    }
    pub fn selected_text(self) -> String {
        self.kind().selected_text()
    }
    pub fn caret(self) -> usize {
        self.kind().caret.get()
    }
    pub fn anchor(self) -> usize {
        self.kind().anchor.get()
    }
    /// Sets the selection (byte offsets, clamped to the text).
    pub fn set_selection(self, anchor: usize, caret: usize) {
        let k = self.kind();
        let len = k.text.borrow().len();
        k.anchor.set(anchor.min(len));
        k.caret.set(caret.min(len));
        self.mark_dirty_repaint();
    }
    pub fn set_on_text_changed(self, f: impl Fn() + 'static) {
        *self.kind().on_text_changed.borrow_mut() = Some(Rc::new(f));
    }
    pub fn set_on_commit(self, f: impl Fn() + 'static) {
        *self.kind().on_commit.borrow_mut() = Some(Rc::new(f));
    }
    pub fn set_placeholder(self, t: &str) {
        *self.kind().placeholder.borrow_mut() = t.to_string();
        self.mark_dirty_repaint();
    }
    pub fn set_multiline(self, on: bool) {
        self.kind().multiline.set(on);
        self.mark_dirty_layout();
    }
    pub fn set_password(self, on: bool) {
        self.kind().password.set(on);
        self.mark_dirty_layout();
    }
    pub fn set_read_only(self, on: bool) {
        self.kind().read_only.set(on);
    }
    pub fn set_max_length(self, n: i32) {
        self.kind().max_length.set(n);
    }
}

// ------------------------------------------------------------------ TextField

pub struct TextField {
    pub field: FieldData,
    pub input: Cell<Handle<TextInput>>,
    /// Change events only on Enter / focus lost.
    pub is_delayed: Cell<bool>,
    committed: RefCell<String>,
}
impl TextField {
    #[allow(clippy::new_ret_no_self)]
    pub fn new(label: &str) -> Owned<TextField> {
        let o = Owned::new(TextField {
            field: FieldData::default(),
            input: Cell::new(Handle::NONE),
            is_delayed: Cell::new(false),
            committed: RefCell::new(String::new()),
        });
        let e = o.el();
        init_base_field(e);
        o.add_class("unity-text-field");
        o.add_class("unity-base-text-field");
        o.add_class("unity-text-field-base");
        o.set_delegates_focus(true);
        e.input_element().unwrap().remove();
        let input = o.hierarchy_add(TextInput::new());
        input.add_class("unity-base-field__input");
        {
            let k = o.kind();
            k.field.input_element.set(input.el());
            k.input.set(input);
        }
        let h = o.handle();
        input.set_on_text_changed(move || {
            let k = h.kind();
            if k.is_delayed.get() {
                return;
            }
            let now = k.input.get().text();
            let prev = k.committed.replace(now.clone());
            drop(k);
            if prev != now {
                h.send_change(prev, now);
            }
        });
        input.set_on_commit(move || {
            let k = h.kind();
            let now = k.input.get().text();
            if now == *k.committed.borrow() {
                return;
            }
            let prev = k.committed.replace(now.clone());
            drop(k);
            h.send_change(prev, now);
        });
        if !label.is_empty() {
            o.set_label(label);
        }
        o
    }
}
impl Kind for TextField {
    fn type_name(&self) -> &'static str {
        "TextField"
    }
    fn field_data(&self) -> Option<&FieldData> {
        Some(&self.field)
    }
    fn is_bindable(&self) -> bool {
        true
    }
    fn get_value_json(&self) -> Json {
        Json::String(self.input.get().text())
    }
    fn set_value_json(&self, e: Element, v: &Json, notify: bool) {
        let s = v.as_str().map_or_else(|| v.to_string(), str::to_string);
        e.cast::<TextField>().set_value(&s, notify);
    }
    fn text(&self, _e: Element) -> String {
        self.input.get().text()
    }
    fn set_attribute(&self, e: Element, attr: &str, value: &str) -> bool {
        let input = self.input.get();
        let ti = input.kind();
        match attr {
            "value" | "text" => {
                drop(ti);
                e.cast::<TextField>().set_value(value, false);
            }
            "multiline" => {
                ti.multiline.set(parse_bool(value));
                e.enable_class("unity-text-field--multiline", ti.multiline.get());
            }
            "password" => ti.password.set(parse_bool(value)),
            "readonly" | "is-read-only" => ti.read_only.set(parse_bool(value)),
            "max-length" => ti.max_length.set(atoi(value)),
            "placeholder-text" => *ti.placeholder.borrow_mut() = value.to_string(),
            "is-delayed" => self.is_delayed.set(parse_bool(value)),
            _ => {
                drop(ti);
                return field_set_attribute(e, attr, value);
            }
        }
        true
    }
}
impl Handle<TextField> {
    pub fn value(self) -> String {
        self.kind().input.get().text()
    }
    pub fn set_value(self, v: &str, notify: bool) {
        let (prev, input) = {
            let k = self.kind();
            (k.committed.borrow().clone(), k.input.get())
        };
        input.set_text(v);
        *self.kind().committed.borrow_mut() = v.to_string();
        if notify && prev != v {
            self.send_change(prev, v);
        }
    }
    pub fn input(self) -> Handle<TextInput> {
        self.kind().input.get()
    }
    pub fn set_multiline(self, on: bool) {
        self.input().set_multiline(on);
        self.enable_class("unity-text-field--multiline", on);
    }
}

// ------------------------------------------------------------------ numeric fields

/// IntegerField / FloatField / LongField / DoubleField: text input plus dragging the label to change the value.
pub struct NumericField {
    pub field: FieldData,
    pub is_integer: Cell<bool>,
    pub input: Cell<Handle<TextInput>>,
    /// printf format of float values.
    pub format: RefCell<String>,
    value: Cell<f64>,
    dragging: Cell<bool>,
    drag_start: Cell<f64>,
    drag_x: Cell<f32>,
}
/// C++ `IntegerField` (a [`NumericField`] with `is_integer`).
pub type IntegerField = NumericField;
/// C++ `FloatField`.
pub type FloatField = NumericField;

impl NumericField {
    #[allow(clippy::new_ret_no_self)]
    pub fn new(integer: bool, label: &str) -> Owned<NumericField> {
        let o = Owned::new(NumericField {
            field: FieldData::default(),
            is_integer: Cell::new(integer),
            input: Cell::new(Handle::NONE),
            format: RefCell::new("%g".into()),
            value: Cell::new(0.0),
            dragging: Cell::new(false),
            drag_start: Cell::new(0.0),
            drag_x: Cell::new(0.0),
        });
        let e = o.el();
        init_base_field(e);
        o.add_class(if integer { "unity-integer-field" } else { "unity-float-field" });
        o.add_class("unity-base-text-field");
        o.add_class("unity-text-field-base");
        o.set_delegates_focus(true);
        let label_el = e.label_element().unwrap();
        label_el.add_class("unity-base-field__label--draggable");
        e.input_element().unwrap().remove();
        let input = o.hierarchy_add(TextInput::new());
        input.add_class("unity-base-field__input");
        {
            let k = o.kind();
            k.field.input_element.set(input.el());
            k.input.set(input);
        }
        let h = o.handle();
        h.sync();
        input.set_on_text_changed(move || {
            let t = h.input().text();
            if t.is_empty() || t == "-" || t == "." {
                return;
            }
            let Some(v) = strtod_full(&t).filter(|v| v.is_finite()) else { return };
            let (prev, now) = {
                let k = h.kind();
                let prev = k.value.get();
                k.value.set(if k.is_integer.get() { v.round() } else { v });
                (prev, k.value.get())
            };
            if prev != now {
                h.send_change(h.json_of(prev), h.get_value_json());
            }
        });
        input.set_on_commit(move || h.sync());
        o.register_callback(EventType::PointerDown, move |ev| {
            if ev.button != 0 || !is_in(label_el, ev.target) {
                return;
            }
            let k = h.kind();
            k.dragging.set(true);
            k.drag_start.set(k.value.get());
            k.drag_x.set(ev.position.x);
            if let Some(p) = h.panel() {
                p.capture_pointer(h.el());
            }
            ev.stop_propagation();
        });
        o.register_callback(EventType::PointerMove, move |ev| {
            let (dragging, start, x0, integer) = {
                let k = h.kind();
                (k.dragging.get(), k.drag_start.get(), k.drag_x.get(), k.is_integer.get())
            };
            if !dragging {
                return;
            }
            let mut speed = if integer { 0.25 } else { (start.abs() * 0.01).max(0.01) };
            if ev.modifiers & modifiers::SHIFT != 0 {
                speed *= 4.0;
            }
            if ev.modifiers & modifiers::ALT != 0 {
                speed *= 0.25;
            }
            h.set_value(start + (ev.position.x - x0) as f64 * speed, true);
        });
        o.register_callback(EventType::PointerUp, move |_| {
            if !h.kind().dragging.get() {
                return;
            }
            h.kind().dragging.set(false);
            if let Some(p) = h.panel() {
                p.release_pointer(h.el());
            }
        });
        if !label.is_empty() {
            o.set_label(label);
        }
        o
    }
    /// An IntegerField.
    pub fn integer(label: &str) -> Owned<NumericField> {
        Self::new(true, label)
    }
    /// A FloatField.
    pub fn float(label: &str) -> Owned<NumericField> {
        Self::new(false, label)
    }
}
impl Kind for NumericField {
    fn type_name(&self) -> &'static str {
        if self.is_integer.get() { "IntegerField" } else { "FloatField" }
    }
    fn field_data(&self) -> Option<&FieldData> {
        Some(&self.field)
    }
    fn is_bindable(&self) -> bool {
        true
    }
    fn get_value_json(&self) -> Json {
        let v = self.value.get();
        if self.is_integer.get() { Json::from(v as i64) } else { Json::from(v) }
    }
    fn set_value_json(&self, e: Element, v: &Json, notify: bool) {
        if let Some(x) = json_f64(v) {
            e.cast::<NumericField>().set_value(x, notify);
        }
    }
    fn text(&self, _e: Element) -> String {
        self.input.get().text()
    }
    fn set_attribute(&self, e: Element, attr: &str, value: &str) -> bool {
        match attr {
            "value" => e.cast::<NumericField>().set_value(strtod(value), false),
            "is-delayed" => {}
            _ => return field_set_attribute(e, attr, value),
        }
        true
    }
}
impl Handle<NumericField> {
    fn json_of(self, v: f64) -> Json {
        if self.kind().is_integer.get() { Json::from(v as i64) } else { Json::from(v) }
    }
    fn sync(self) {
        let (text, input) = {
            let k = self.kind();
            let v = k.value.get();
            let t = if k.is_integer.get() { format!("{}", v as i64) } else { c_format(&k.format.borrow(), v) };
            (t, k.input.get())
        };
        input.set_text(&text);
    }
    pub fn value(self) -> f64 {
        self.kind().value.get()
    }
    pub fn set_value(self, v: f64, notify: bool) {
        let mut v = v;
        if self.kind().is_integer.get() {
            v = v.round();
        }
        if !v.is_finite() {
            return;
        }
        let (prev, input, dragging) = {
            let k = self.kind();
            let prev = k.value.get();
            k.value.set(v);
            (prev, k.input.get(), k.dragging.get())
        };
        if !input.has_focus() || dragging {
            self.sync();
        }
        if notify && prev != v {
            self.send_change(self.json_of(prev), self.get_value_json());
        }
    }
    pub fn input(self) -> Handle<TextInput> {
        self.kind().input.get()
    }
    pub fn is_integer(self) -> bool {
        self.kind().is_integer.get()
    }
    /// Makes it an integer field (or a float field).
    pub fn set_integer(self, on: bool) {
        self.kind().is_integer.set(on);
        self.set_value(self.value(), false);
        self.sync();
        self.mark_dirty_style();
    }
    pub fn set_format(self, f: &str) {
        *self.kind().format.borrow_mut() = f.to_string();
        self.sync();
    }
}

// ------------------------------------------------------------------ Slider

pub struct Slider {
    pub field: FieldData,
    pub low_value: Cell<f32>,
    pub high_value: Cell<f32>,
    pub page_size: Cell<f32>,
    pub whole_numbers: Cell<bool>,
    pub vertical: Cell<bool>,
    pub tracker: Cell<Element>,
    pub dragger: Cell<Element>,
    pub fill: Cell<Element>,
    pub input_field: Cell<Option<Handle<NumericField>>>,
    value: Cell<f32>,
    dragging: Cell<bool>,
}
/// C++ `SliderInt` (a [`Slider`] with `whole_numbers`).
pub type SliderInt = Slider;

impl Slider {
    #[allow(clippy::new_ret_no_self)]
    pub fn new(label: &str, low: f32, high: f32) -> Owned<Slider> {
        Self::create(false, label, low, high)
    }
    /// A SliderInt.
    pub fn new_int(label: &str, low: f32, high: f32) -> Owned<Slider> {
        Self::create(true, label, low, high)
    }
    fn create(integer: bool, label: &str, low: f32, high: f32) -> Owned<Slider> {
        let o = Owned::new(Slider {
            field: FieldData::default(),
            low_value: Cell::new(low),
            high_value: Cell::new(high),
            page_size: Cell::new(0.0),
            whole_numbers: Cell::new(integer),
            vertical: Cell::new(false),
            tracker: Cell::new(Element::NONE),
            dragger: Cell::new(Element::NONE),
            fill: Cell::new(Element::NONE),
            input_field: Cell::new(None),
            value: Cell::new(0.0),
            dragging: Cell::new(false),
        });
        let e = o.el();
        init_base_field(e);
        o.add_class(if integer { "unity-slider-int" } else { "unity-slider" });
        o.add_class("unity-base-slider");
        o.add_class("unity-base-slider--horizontal");
        o.set_focusable(true);
        let input = e.input_element().unwrap();
        input.add_class("unity-base-slider__input");
        let tracker = input.hierarchy_add(VisualElement::new());
        tracker.add_class("unity-base-slider__tracker");
        let fill = input.hierarchy_add(VisualElement::new());
        fill.add_class("unity-base-slider__fill");
        let dragger = input.hierarchy_add(VisualElement::new());
        dragger.add_class("unity-base-slider__dragger");
        {
            let k = o.kind();
            k.tracker.set(tracker.el());
            k.fill.set(fill.el());
            k.dragger.set(dragger.el());
        }
        let h = o.handle();
        input.register_callback(EventType::GeometryChanged, move |_| h.update_dragger());
        if !label.is_empty() {
            o.set_label(label);
        }
        o
    }
}
impl Kind for Slider {
    fn type_name(&self) -> &'static str {
        if self.whole_numbers.get() { "SliderInt" } else { "Slider" }
    }
    fn field_data(&self) -> Option<&FieldData> {
        Some(&self.field)
    }
    fn is_bindable(&self) -> bool {
        true
    }
    fn get_value_json(&self) -> Json {
        if self.whole_numbers.get() {
            Json::from(self.value.get().round() as i32)
        } else {
            Json::from(self.value.get())
        }
    }
    fn set_value_json(&self, e: Element, v: &Json, notify: bool) {
        if let Some(x) = json_f64(v) {
            e.cast::<Slider>().set_value(x as f32, notify);
        }
    }
    fn set_attribute(&self, e: Element, attr: &str, value: &str) -> bool {
        let h = e.cast::<Slider>();
        match attr {
            "low-value" => {
                self.low_value.set(strtof(value));
                h.set_value(self.value.get(), false);
            }
            "high-value" => {
                self.high_value.set(strtof(value));
                h.set_value(self.value.get(), false);
            }
            "page-size" => self.page_size.set(strtof(value)),
            "value" => h.set_value(strtof(value), false),
            "show-input-field" => h.show_input_field(parse_bool(value)),
            "direction" => self.vertical.set(value == "Vertical"),
            _ => return field_set_attribute(e, attr, value),
        }
        true
    }
    fn handle_event(&self, e: Element, ev: &mut Event) {
        if ev.current_target != Some(e) {
            return;
        }
        let h = e.cast::<Slider>();
        let input = self.field.input_element.get();
        if ev.ty == EventType::PointerDown && ev.button == 0 && is_in(input, ev.target) {
            self.dragging.set(true);
            if let Some(p) = e.panel() {
                p.capture_pointer(e);
            }
            h.set_from_pointer(ev.position);
            self.dragger.get().set_pseudo(pseudo::ACTIVE, true);
        } else if ev.ty == EventType::PointerMove && self.dragging.get() {
            h.set_from_pointer(ev.position);
        } else if ev.ty == EventType::PointerUp && self.dragging.get() {
            self.dragging.set(false);
            self.dragger.get().set_pseudo(pseudo::ACTIVE, false);
            if let Some(p) = e.panel() {
                p.release_pointer(e);
            }
        } else if ev.ty == EventType::KeyDown && e.has_focus() && (ev.key == Key::Left || ev.key == Key::Right) {
            let step =
                if self.whole_numbers.get() { 1.0 } else { (self.high_value.get() - self.low_value.get()) / 100.0 };
            h.set_value(self.value.get() + if ev.key == Key::Right { step } else { -step }, true);
            ev.prevent_default();
        }
    }
}
impl Handle<Slider> {
    pub fn value(self) -> f32 {
        self.kind().value.get()
    }
    pub fn set_value(self, v: f32, notify: bool) {
        let (prev, field) = {
            let k = self.kind();
            let (lo, hi) = (k.low_value.get().min(k.high_value.get()), k.low_value.get().max(k.high_value.get()));
            let mut v = v.clamp(lo, hi);
            if k.whole_numbers.get() {
                v = v.round();
            }
            if v == k.value.get() {
                drop(k);
                self.update_dragger();
                return;
            }
            let prev = k.value.get();
            k.value.set(v);
            (prev, k.input_field.get())
        };
        self.update_dragger();
        let v = self.value();
        if let Some(f) = field {
            f.set_value(v as f64, false);
        }
        if notify {
            let prev_json =
                if self.kind().whole_numbers.get() { Json::from(prev.round() as i32) } else { Json::from(prev) };
            self.send_change(prev_json, self.get_value_json());
        }
    }
    pub fn low_value(self) -> f32 {
        self.kind().low_value.get()
    }
    pub fn high_value(self) -> f32 {
        self.kind().high_value.get()
    }
    pub fn set_range(self, low: f32, high: f32) {
        {
            let k = self.kind();
            k.low_value.set(low);
            k.high_value.set(high);
        }
        self.set_value(self.value(), false);
    }
    pub fn dragger(self) -> Element {
        self.kind().dragger.get()
    }
    pub fn tracker(self) -> Element {
        self.kind().tracker.get()
    }
    pub fn fill(self) -> Element {
        self.kind().fill.get()
    }
    pub fn input_field(self) -> Option<Handle<NumericField>> {
        self.kind().input_field.get()
    }
    pub fn show_input_field(self, on: bool) {
        let cur = self.kind().input_field.get();
        if on && cur.is_none() {
            let f = self.hierarchy_add(NumericField::float(""));
            f.add_class("unity-base-slider__text-field");
            if self.kind().whole_numbers.get() {
                f.kind().is_integer.set(true);
            }
            f.set_value(self.value() as f64, false);
            let h = self;
            f.register_callback(EventType::Change, move |ev| {
                if ev.target != Some(f.el()) {
                    return;
                }
                ev.stop_propagation();
                h.set_value(f.value() as f32, true);
            });
            self.kind().input_field.set(Some(f));
        } else if !on && let Some(f) = cur {
            f.remove();
            self.kind().input_field.set(None);
        }
    }
    fn update_dragger(self) {
        let (input, dragger, fill, t) = {
            let k = self.kind();
            let range = k.high_value.get() - k.low_value.get();
            let t = if range != 0.0 { (k.value.get() - k.low_value.get()) / range } else { 0.0 };
            (k.field.input_element.get(), k.dragger.get(), k.fill.get(), t)
        };
        let iw = input.layout().w;
        let dw = dragger.layout().w;
        let x = t.clamp(0.0, 1.0) * (iw - dw).max(0.0);
        let mut et = dragger.extra_translate();
        if et.x != x {
            et.x = x;
            dragger.set_extra_translate(et);
            dragger.mark_dirty_layout();
        }
        fill.set_style("width", &px(x + dw * 0.5));
        self.mark_dirty_repaint();
    }
    fn set_from_pointer(self, pos: Vec2) {
        let (input, dragger, lo, hi) = {
            let k = self.kind();
            (k.field.input_element.get(), k.dragger.get(), k.low_value.get(), k.high_value.get())
        };
        let l = input.world_to_local(pos);
        let w = input.layout().w;
        let dw = dragger.layout().w;
        let t = if w - dw > 0.0 { (l.x - dw * 0.5) / (w - dw) } else { 0.0 };
        self.set_value(lo + t.clamp(0.0, 1.0) * (hi - lo), true);
    }
}

// ------------------------------------------------------------------ ProgressBar

pub struct ProgressBar {
    pub low_value: Cell<f32>,
    pub high_value: Cell<f32>,
    pub progress: Cell<Element>,
    pub title: Cell<Handle<Label>>,
    value: Cell<f32>,
}
impl ProgressBar {
    #[allow(clippy::new_ret_no_self)]
    pub fn new() -> Owned<ProgressBar> {
        let o = Owned::new(ProgressBar {
            low_value: Cell::new(0.0),
            high_value: Cell::new(100.0),
            progress: Cell::new(Element::NONE),
            title: Cell::new(Handle::NONE),
            value: Cell::new(0.0),
        });
        o.add_class("unity-progress-bar");
        let container = o.hierarchy_add(VisualElement::new());
        container.add_class("unity-progress-bar__container");
        let bg = container.hierarchy_add(VisualElement::new());
        bg.add_class("unity-progress-bar__background");
        let progress = bg.hierarchy_add(VisualElement::new());
        progress.add_class("unity-progress-bar__progress");
        let tc = bg.hierarchy_add(VisualElement::new());
        tc.add_class("unity-progress-bar__title-container");
        let title = tc.hierarchy_add(Label::new(""));
        title.add_class("unity-progress-bar__title");
        {
            let k = o.kind();
            k.progress.set(progress.el());
            k.title.set(title);
        }
        o.set_value(0.0);
        o
    }
}
impl Kind for ProgressBar {
    fn type_name(&self) -> &'static str {
        "ProgressBar"
    }
    fn is_bindable(&self) -> bool {
        true
    }
    fn get_value_json(&self) -> Json {
        Json::from(self.value.get())
    }
    fn set_value_json(&self, e: Element, v: &Json, _notify: bool) {
        if let Some(x) = json_f64(v) {
            e.cast::<ProgressBar>().set_value(x as f32);
        }
    }
    fn set_text(&self, _e: Element, t: &str) {
        self.title.get().set_text(t);
    }
    fn text(&self, _e: Element) -> String {
        self.title.get().text()
    }
    fn set_attribute(&self, e: Element, attr: &str, value: &str) -> bool {
        let h = e.cast::<ProgressBar>();
        match attr {
            "low-value" => {
                self.low_value.set(strtof(value));
                h.set_value(self.value.get());
            }
            "high-value" => {
                self.high_value.set(strtof(value));
                h.set_value(self.value.get());
            }
            "value" => h.set_value(strtof(value)),
            "title" => self.set_text(e, value),
            _ => return e.base_set_attribute(attr, value),
        }
        true
    }
}
impl Handle<ProgressBar> {
    pub fn value(self) -> f32 {
        self.kind().value.get()
    }
    pub fn set_value(self, v: f32) {
        let (t, progress) = {
            let k = self.kind();
            k.value.set(v);
            let range = k.high_value.get() - k.low_value.get();
            let t = if range != 0.0 { ((v - k.low_value.get()) / range).clamp(0.0, 1.0) } else { 0.0 };
            (t, k.progress.get())
        };
        progress.set_style("width", &format!("{}%", fmt_g((t * 100.0) as f64)));
    }
    pub fn set_title(self, t: &str) {
        self.set_text(t);
    }
    pub fn progress(self) -> Element {
        self.kind().progress.get()
    }
    pub fn title(self) -> Handle<Label> {
        self.kind().title.get()
    }
}

// ------------------------------------------------------------------ Foldout

pub struct Foldout {
    pub toggle: Cell<Handle<Toggle>>,
    pub content: Cell<Element>,
    value: Cell<bool>,
}
impl Foldout {
    #[allow(clippy::new_ret_no_self)]
    pub fn new(text: &str) -> Owned<Foldout> {
        let o = Owned::new(Foldout {
            toggle: Cell::new(Handle::NONE),
            content: Cell::new(Element::NONE),
            value: Cell::new(true),
        });
        o.add_class("unity-foldout");
        let toggle = o.hierarchy_add(Toggle::new(""));
        toggle.add_class("unity-foldout__toggle");
        let h = o.handle();
        let checkmark = toggle.checkmark();
        checkmark.set_generate_visual_content(move |p, r| {
            let c = checkmark.style().color;
            let (cx, cy, s) = (r.w * 0.5, r.h * 0.5, r.w.min(r.h) * 0.3);
            if h.value() {
                triangle(
                    p,
                    Vec2::new(cx - s, cy - s * 0.6),
                    Vec2::new(cx + s, cy - s * 0.6),
                    Vec2::new(cx, cy + s * 0.7),
                    c,
                );
            } else {
                triangle(
                    p,
                    Vec2::new(cx - s * 0.6, cy - s),
                    Vec2::new(cx + s * 0.7, cy),
                    Vec2::new(cx - s * 0.6, cy + s),
                    c,
                );
            }
        });
        let content = o.hierarchy_add(VisualElement::new());
        content.add_class("unity-foldout__content");
        {
            let k = o.kind();
            k.toggle.set(toggle);
            k.content.set(content.el());
        }
        toggle.set_value(true, false);
        toggle.register_callback(EventType::Change, move |ev| {
            if ev.target != Some(toggle.el()) {
                return;
            }
            ev.stop_propagation();
            h.set_value(toggle.value(), true);
        });
        o.set_text(text);
        o
    }
}
impl Kind for Foldout {
    fn type_name(&self) -> &'static str {
        "Foldout"
    }
    fn content_container(&self, _e: Element) -> Element {
        self.content.get()
    }
    fn is_bindable(&self) -> bool {
        true
    }
    fn get_value_json(&self) -> Json {
        Json::Bool(self.value.get())
    }
    fn set_value_json(&self, e: Element, v: &Json, notify: bool) {
        if let Some(b) = v.as_bool() {
            e.cast::<Foldout>().set_value(b, notify);
        }
    }
    fn set_text(&self, _e: Element, t: &str) {
        self.toggle.get().set_text(t);
    }
    fn set_attribute(&self, e: Element, attr: &str, value: &str) -> bool {
        match attr {
            "text" => self.set_text(e, value),
            "value" => e.cast::<Foldout>().set_value(parse_bool(value), false),
            _ => return e.base_set_attribute(attr, value),
        }
        true
    }
}
impl Handle<Foldout> {
    pub fn value(self) -> bool {
        self.kind().value.get()
    }
    pub fn set_value(self, open: bool, notify: bool) {
        let (toggle, content) = {
            let k = self.kind();
            (k.toggle.get(), k.content.get())
        };
        toggle.set_value(open, false);
        if open == self.value() {
            return;
        }
        self.kind().value.set(open);
        content.set_style("display", if open { "" } else { "none" });
        self.set_pseudo(pseudo::CHECKED, open);
        if notify {
            self.send_change(!open, open);
        }
    }
    pub fn toggle(self) -> Handle<Toggle> {
        self.kind().toggle.get()
    }
    pub fn content(self) -> Element {
        self.kind().content.get()
    }
}

// ------------------------------------------------------------------ DropdownField

pub struct DropdownField {
    pub field: FieldData,
    pub choices: RefCell<Vec<String>>,
    pub text_element: Cell<Handle<Label>>,
    index: Cell<i32>,
}
impl DropdownField {
    #[allow(clippy::new_ret_no_self)]
    pub fn new(label: &str, choices: Vec<String>, index: i32) -> Owned<DropdownField> {
        let o = Owned::new(DropdownField {
            field: FieldData::default(),
            choices: RefCell::new(Vec::new()),
            text_element: Cell::new(Handle::NONE),
            index: Cell::new(-1),
        });
        let e = o.el();
        init_base_field(e);
        o.add_class("unity-base-popup-field");
        o.add_class("unity-popup-field");
        o.add_class("unity-dropdown-field");
        o.set_focusable(true);
        let input = e.input_element().unwrap();
        input.add_class("unity-base-popup-field__input");
        input.add_class("unity-popup-field__input");
        let text = input.hierarchy_add(Label::new(""));
        text.add_class("unity-base-popup-field__text");
        let arrow = input.hierarchy_add(VisualElement::new());
        arrow.add_class("unity-base-popup-field__arrow");
        arrow.set_generate_visual_content(move |p, r| {
            let c = arrow.style().color;
            let (cx, cy, s) = (r.w * 0.5, r.h * 0.5, r.w.min(r.h) * 0.3);
            triangle(
                p,
                Vec2::new(cx - s, cy - s * 0.5),
                Vec2::new(cx + s, cy - s * 0.5),
                Vec2::new(cx, cy + s * 0.6),
                c,
            );
        });
        o.kind().text_element.set(text);
        o.set_label(label);
        *o.kind().choices.borrow_mut() = choices;
        o.set_index(index, false);
        o
    }
    fn value_str(&self) -> String {
        let i = self.index.get();
        let c = self.choices.borrow();
        if i >= 0 && (i as usize) < c.len() { c[i as usize].clone() } else { String::new() }
    }
}
impl Kind for DropdownField {
    fn type_name(&self) -> &'static str {
        "DropdownField"
    }
    fn field_data(&self) -> Option<&FieldData> {
        Some(&self.field)
    }
    fn is_bindable(&self) -> bool {
        true
    }
    fn get_value_json(&self) -> Json {
        Json::String(self.value_str())
    }
    fn set_value_json(&self, e: Element, v: &Json, notify: bool) {
        let h = e.cast::<DropdownField>();
        if let Some(n) = v.as_f64() {
            h.set_index(n as i32, notify);
            return;
        }
        let Some(s) = v.as_str() else { return };
        let pos = self.choices.borrow().iter().position(|c| c == s);
        match pos {
            Some(i) => h.set_index(i as i32, notify),
            None => {
                self.index.set(-1);
                self.text_element.get().set_text(s);
            }
        }
    }
    fn set_attribute(&self, e: Element, attr: &str, value: &str) -> bool {
        let h = e.cast::<DropdownField>();
        match attr {
            "choices" => {
                *self.choices.borrow_mut() = split_list(value);
                h.set_index(self.index.get(), false);
            }
            "index" => h.set_index(atoi(value), false),
            "value" => self.set_value_json(e, &Json::String(value.to_string()), false),
            _ => return field_set_attribute(e, attr, value),
        }
        true
    }
    fn handle_event(&self, e: Element, ev: &mut Event) {
        if ev.current_target != Some(e) {
            return;
        }
        let input = self.field.input_element.get();
        let open = (ev.ty == EventType::PointerDown && ev.button == 0 && is_in(input, ev.target))
            || (ev.ty == EventType::KeyDown && e.has_focus() && (ev.key == Key::Enter || ev.key == Key::Space));
        let Some(panel) = e.panel().filter(|_| open) else { return };
        let h = e.cast::<DropdownField>();
        let items: Vec<MenuItem> = self
            .choices
            .borrow()
            .iter()
            .enumerate()
            .map(|(i, c)| MenuItem {
                text: c.clone(),
                checked: i as i32 == self.index.get(),
                action: Some(Rc::new(move || h.set_index(i as i32, true))),
                ..Default::default()
            })
            .collect();
        let wb = input.world_bound();
        show_menu(&panel, Vec2::new(wb.x, wb.bottom() + 1.0), items, wb.w);
        ev.stop_propagation();
        ev.prevent_default();
    }
}
impl Handle<DropdownField> {
    pub fn index(self) -> i32 {
        self.kind().index.get()
    }
    pub fn value(self) -> String {
        self.kind().value_str()
    }
    pub fn set_index(self, i: i32, notify: bool) {
        let (prev, now, text) = {
            let k = self.kind();
            let n = k.choices.borrow().len() as i32;
            let i = if i < -1 || i >= n { -1 } else { i };
            let prev = k.value_str();
            k.index.set(i);
            (prev, k.value_str(), k.text_element.get())
        };
        text.set_text(&now);
        if notify && prev != now {
            self.send_change(prev, now);
        }
    }
    pub fn choices(self) -> Vec<String> {
        self.kind().choices.borrow().clone()
    }
    pub fn set_choices(self, c: Vec<String>) {
        *self.kind().choices.borrow_mut() = c;
        self.set_index(self.index(), false);
    }
    pub fn text_element(self) -> Handle<Label> {
        self.kind().text_element.get()
    }
}

// ------------------------------------------------------------------ RadioButtonGroup

pub struct RadioButtonGroup {
    pub field: FieldData,
    buttons: RefCell<Vec<Element>>,
    value: Cell<i32>,
}
impl RadioButtonGroup {
    #[allow(clippy::new_ret_no_self)]
    pub fn new(label: &str) -> Owned<RadioButtonGroup> {
        let o = Owned::new(RadioButtonGroup {
            field: FieldData::default(),
            buttons: RefCell::new(Vec::new()),
            value: Cell::new(-1),
        });
        init_base_field(o.el());
        o.add_class("unity-radio-button-group");
        o.input_element().unwrap().add_class("unity-radio-button-group__container");
        if !label.is_empty() {
            o.set_label(label);
        }
        o
    }
}
impl Kind for RadioButtonGroup {
    fn type_name(&self) -> &'static str {
        "RadioButtonGroup"
    }
    fn field_data(&self) -> Option<&FieldData> {
        Some(&self.field)
    }
    fn is_bindable(&self) -> bool {
        true
    }
    fn get_value_json(&self) -> Json {
        Json::from(self.value.get())
    }
    fn set_value_json(&self, e: Element, v: &Json, notify: bool) {
        if let Some(x) = v.as_f64() {
            e.cast::<RadioButtonGroup>().set_value(x as i32, notify);
        }
    }
    fn set_attribute(&self, e: Element, attr: &str, value: &str) -> bool {
        let h = e.cast::<RadioButtonGroup>();
        match attr {
            "choices" => h.set_choices(&split_list(value)),
            "value" => h.set_value(atoi(value), false),
            _ => return field_set_attribute(e, attr, value),
        }
        true
    }
}
impl Handle<RadioButtonGroup> {
    pub fn set_choices(self, c: &[String]) {
        let input = self.input_element().unwrap();
        input.clear();
        self.kind().buttons.borrow_mut().clear();
        for (i, text) in c.iter().enumerate() {
            let b = VisualElement::new();
            b.add_class("unity-radio-button");
            let dot = b.hierarchy_add(VisualElement::new());
            dot.add_class("unity-radio-button__checkmark-background");
            let raw_b = b.el();
            dot.set_generate_visual_content(move |p, r| {
                if raw_b.pseudo_states() & pseudo::CHECKED == 0 {
                    return;
                }
                let s = r.w.min(r.h) * 0.25;
                p.fill_rect(
                    Rect::new(r.w * 0.5 - s, r.h * 0.5 - s, s * 2.0, s * 2.0),
                    raw_b.style().color,
                    Some(&[s; 4]),
                );
            });
            b.hierarchy_add(Label::new(text)).add_class("unity-radio-button__label");
            let h = self;
            b.register_callback(EventType::Click, move |ev| {
                ev.stop_propagation();
                h.set_value(i as i32, true);
            });
            let added = input.hierarchy_add(b);
            self.kind().buttons.borrow_mut().push(added.el());
        }
        let v = self.kind().value.replace(-2);
        self.set_value(v, false);
    }
    pub fn value(self) -> i32 {
        self.kind().value.get()
    }
    pub fn set_value(self, v: i32, notify: bool) {
        let (prev, buttons) = {
            let k = self.kind();
            if v == k.value.get() {
                return;
            }
            let prev = k.value.replace(v);
            (prev, k.buttons.borrow().clone())
        };
        for (i, b) in buttons.iter().enumerate() {
            b.set_pseudo(pseudo::CHECKED, i as i32 == v);
        }
        self.mark_dirty_repaint();
        if notify && prev >= -1 {
            self.send_change(prev, v);
        }
    }
}

// ------------------------------------------------------------------ VectorField

/// Vector2Field / Vector3Field / Vector4Field: a row of FloatFields; the value is a JSON array.
pub struct VectorField {
    pub field: FieldData,
    pub count: usize,
    pub fields: RefCell<Vec<Handle<NumericField>>>,
}
impl VectorField {
    #[allow(clippy::new_ret_no_self)]
    pub fn new(components: usize) -> Owned<VectorField> {
        let count = components.clamp(2, 4);
        let o = Owned::new(VectorField { field: FieldData::default(), count, fields: RefCell::new(Vec::new()) });
        init_base_field(o.el());
        o.add_class("unity-composite-field");
        o.add_class(match count {
            2 => "unity-vector2-field",
            3 => "unity-vector3-field",
            _ => "unity-vector4-field",
        });
        let input = o.input_element().unwrap();
        input.add_class("unity-composite-field__input");
        let h = o.handle();
        for (i, name) in ["X", "Y", "Z", "W"].iter().take(count).enumerate() {
            let f = input.hierarchy_add(NumericField::float(name));
            f.add_class("unity-composite-field__field");
            if i == 0 {
                f.add_class("unity-composite-field__field--first");
            }
            f.register_callback(EventType::Change, move |ev| {
                if ev.target != Some(f.el()) {
                    return;
                }
                ev.stop_propagation();
                let now = h.get_value_json();
                let mut prev = now.clone();
                if let Some(a) = prev.as_array_mut()
                    && i < a.len()
                {
                    a[i] = ev.previous_value.clone();
                }
                h.send_change(prev, now);
            });
            o.kind().fields.borrow_mut().push(f);
        }
        o
    }
}
impl Kind for VectorField {
    fn type_name(&self) -> &'static str {
        match self.count {
            2 => "Vector2Field",
            3 => "Vector3Field",
            _ => "Vector4Field",
        }
    }
    fn field_data(&self) -> Option<&FieldData> {
        Some(&self.field)
    }
    fn is_bindable(&self) -> bool {
        true
    }
    fn get_value_json(&self) -> Json {
        Json::Array(self.fields.borrow().iter().map(|f| Json::from(f.value() as f32)).collect())
    }
    fn set_value_json(&self, e: Element, v: &Json, notify: bool) {
        let Some(a) = v.as_array() else { return };
        let prev = self.get_value_json();
        let fields = self.fields.borrow().clone();
        for (f, x) in fields.iter().zip(a) {
            if let Some(x) = x.as_f64() {
                f.set_value(x, false);
            }
        }
        let now = self.get_value_json();
        if notify && prev != now {
            e.send_change(prev, now);
        }
    }
    fn set_attribute(&self, e: Element, attr: &str, value: &str) -> bool {
        field_set_attribute(e, attr, value)
    }
}
impl Handle<VectorField> {
    pub fn fields(self) -> Vec<Handle<NumericField>> {
        self.kind().fields.borrow().clone()
    }
}

// ------------------------------------------------------------------ ColorField

pub struct ColorField {
    pub field: FieldData,
    pub show_alpha: Cell<bool>,
    pub swatch: Cell<Element>,
    value: Cell<Color>,
}
impl ColorField {
    #[allow(clippy::new_ret_no_self)]
    pub fn new(label: &str) -> Owned<ColorField> {
        let o = Owned::new(ColorField {
            field: FieldData::default(),
            show_alpha: Cell::new(true),
            swatch: Cell::new(Element::NONE),
            value: Cell::new(Color::rgba(1.0, 1.0, 1.0, 1.0)),
        });
        init_base_field(o.el());
        o.add_class("unity-color-field");
        o.set_focusable(true);
        let input = o.input_element().unwrap();
        input.add_class("unity-color-field__input");
        let swatch = input.hierarchy_add(VisualElement::new());
        swatch.add_class("unity-color-field__color");
        let h = o.handle();
        swatch.set_generate_visual_content(move |p, r| {
            // Checkerboard under translucent colours, opaque colour on top, alpha bar along the bottom.
            let (v, show_alpha) = {
                let k = h.kind();
                (k.value.get(), k.show_alpha.get())
            };
            if v.a < 1.0 {
                let s = 4.0;
                let mut y = 0.0;
                while y < r.h {
                    let mut x = 0.0;
                    while x < r.w {
                        if ((x / s) as i32 + (y / s) as i32) % 2 != 0 {
                            p.fill_rect(
                                Rect::new(x, y, s.min(r.w - x), s.min(r.h - y)),
                                Color::rgba(0.6, 0.6, 0.6, 1.0),
                                None,
                            );
                        }
                        x += s;
                    }
                    y += s;
                }
            }
            p.fill_rect(Rect::new(0.0, 0.0, r.w, r.h), v, None);
            if show_alpha {
                p.fill_rect(Rect::new(0.0, r.h - 2.0, r.w, 2.0), Color::rgba(0.0, 0.0, 0.0, 1.0), None);
                p.fill_rect(Rect::new(0.0, r.h - 2.0, r.w * v.a, 2.0), Color::rgba(1.0, 1.0, 1.0, 1.0), None);
            }
        });
        o.kind().swatch.set(swatch.el());
        if !label.is_empty() {
            o.set_label(label);
        }
        o
    }
}
impl Kind for ColorField {
    fn type_name(&self) -> &'static str {
        "ColorField"
    }
    fn field_data(&self) -> Option<&FieldData> {
        Some(&self.field)
    }
    fn is_bindable(&self) -> bool {
        true
    }
    fn get_value_json(&self) -> Json {
        let v = self.value.get();
        serde_json::json!([v.r, v.g, v.b, v.a])
    }
    fn set_value_json(&self, e: Element, v: &Json, notify: bool) {
        let Some(a) = v.as_array().filter(|a| a.len() >= 3) else { return };
        let g = |i: usize| a.get(i).and_then(Json::as_f64).unwrap_or(1.0) as f32;
        e.cast::<ColorField>().set_value(Color::rgba(g(0), g(1), g(2), if a.len() > 3 { g(3) } else { 1.0 }), notify);
    }
    fn set_attribute(&self, e: Element, attr: &str, value: &str) -> bool {
        field_set_attribute(e, attr, value)
    }
    fn handle_event(&self, e: Element, ev: &mut Event) {
        let input = self.field.input_element.get();
        if ev.current_target != Some(e) || ev.ty != EventType::PointerDown || ev.button != 0 || !is_in(input, ev.target)
        {
            return;
        }
        let Some(panel) = e.panel() else { return };
        // Popup with RGBA sliders.
        let h = e.cast::<ColorField>();
        let wb = input.world_bound();
        let menu = show_menu(&panel, Vec2::new(wb.x, wb.bottom() + 1.0), Vec::new(), wb.w.max(220.0));
        menu.add_class("unity-color-picker");
        let n = if self.show_alpha.get() { 4 } else { 3 };
        for (i, name) in ["R", "G", "B", "A"].iter().take(n).enumerate() {
            let s = Slider::new(name, 0.0, 1.0);
            s.show_input_field(true);
            let v = self.value.get();
            s.set_value([v.r, v.g, v.b, v.a][i], false);
            let raw = s.handle();
            s.register_callback(EventType::Change, move |ev| {
                if ev.target != Some(raw.el()) {
                    return;
                }
                ev.stop_propagation();
                let mut c = h.value();
                match i {
                    0 => c.r = raw.value(),
                    1 => c.g = raw.value(),
                    2 => c.b = raw.value(),
                    _ => c.a = raw.value(),
                }
                h.set_value(c, true);
            });
            menu.hierarchy_add(s);
        }
        ev.stop_propagation();
    }
}
impl Handle<ColorField> {
    pub fn value(self) -> Color {
        self.kind().value.get()
    }
    pub fn set_value(self, c: Color, notify: bool) {
        let prev = self.get_value_json();
        self.kind().value.set(c);
        self.mark_dirty_repaint();
        let now = self.get_value_json();
        if notify && prev != now {
            self.send_change(prev, now);
        }
    }
    pub fn swatch(self) -> Element {
        self.kind().swatch.get()
    }
}

// ------------------------------------------------------------------ tabs

#[derive(Default)]
pub struct Tab {
    pub label: RefCell<String>,
}
impl Tab {
    #[allow(clippy::new_ret_no_self)]
    pub fn new(label: &str) -> Owned<Tab> {
        let o = Owned::new(Tab { label: RefCell::new(label.to_string()) });
        o.add_class("unity-tab");
        o.add_class("unity-tab__content-container");
        o
    }
}
impl Kind for Tab {
    fn type_name(&self) -> &'static str {
        "Tab"
    }
    fn set_attribute(&self, e: Element, attr: &str, value: &str) -> bool {
        if attr == "label" {
            *self.label.borrow_mut() = value.to_string();
            if let Some(tv) = e.parent().and_then(|p| p.parent()).and_then(|p| p.downcast::<TabView>()) {
                tv.refresh_headers();
            }
            return true;
        }
        e.base_set_attribute(attr, value)
    }
}

pub type TabChangedFn = Rc<dyn Fn(i32)>;

pub struct TabView {
    pub header: Cell<Element>,
    pub content: Cell<Element>,
    pub on_tab_changed: RefCell<Option<TabChangedFn>>,
    selected: Cell<i32>,
}
impl TabView {
    #[allow(clippy::new_ret_no_self)]
    pub fn new() -> Owned<TabView> {
        let o = Owned::new(TabView {
            header: Cell::new(Element::NONE),
            content: Cell::new(Element::NONE),
            on_tab_changed: RefCell::new(None),
            selected: Cell::new(0),
        });
        o.add_class("unity-tab-view");
        let header = o.hierarchy_add(VisualElement::new());
        header.add_class("unity-tab-view__header-container");
        let content = o.hierarchy_add(VisualElement::new());
        content.add_class("unity-tab-view__content-container");
        {
            let k = o.kind();
            k.header.set(header.el());
            k.content.set(content.el());
        }
        o
    }
}
impl Kind for TabView {
    fn type_name(&self) -> &'static str {
        "TabView"
    }
    fn content_container(&self, _e: Element) -> Element {
        self.content.get()
    }
    fn on_attach(&self, e: Element) {
        e.cast::<TabView>().refresh_headers();
    }
}
impl Handle<TabView> {
    pub fn add_tab(self, label: &str) -> Handle<Tab> {
        let t = self.kind().content.get().hierarchy_add(Tab::new(label));
        self.refresh_headers();
        t
    }
    pub fn selected_index(self) -> i32 {
        self.kind().selected.get()
    }
    pub fn header(self) -> Element {
        self.kind().header.get()
    }
    pub fn content(self) -> Element {
        self.kind().content.get()
    }
    pub fn set_on_tab_changed(self, f: impl Fn(i32) + 'static) {
        *self.kind().on_tab_changed.borrow_mut() = Some(Rc::new(f));
    }
    pub fn refresh_headers(self) {
        let (header, content) = (self.header(), self.content());
        header.clear();
        let n = content.child_count();
        for i in 0..n {
            let label = content
                .child_at(i)
                .downcast::<Tab>()
                .map_or_else(|| "Tab".to_string(), |t| t.kind().label.borrow().clone());
            let b = Label::new(&label);
            b.add_class("unity-tab__header");
            let h = self;
            b.register_callback(EventType::PointerDown, move |ev| {
                if ev.button == 0 {
                    h.select(i as i32);
                    ev.stop_propagation();
                }
            });
            header.hierarchy_add(b);
        }
        self.select(self.selected_index().clamp(0, (n as i32 - 1).max(0)));
    }
    pub fn select(self, index: i32) {
        let (header, content) = (self.header(), self.content());
        let n = content.child_count() as i32;
        if n == 0 {
            return;
        }
        let index = index.clamp(0, n - 1);
        let changed = index != self.selected_index();
        self.kind().selected.set(index);
        for i in 0..n {
            content.child_at(i as usize).set_style("display", if i == index { "" } else { "none" });
            if (i as usize) < header.child_count() {
                let h = header.child_at(i as usize);
                h.set_pseudo(pseudo::CHECKED, i == index);
                h.enable_class("unity-tab__header--selected", i == index);
            }
        }
        if changed {
            let f = self.kind().on_tab_changed.borrow().clone();
            if let Some(f) = f {
                f(index);
            }
        }
    }
}

// ------------------------------------------------------------------ IMGUIContainer

/// A region drawn by immediate-mode code of the host (the editor's own drawing), like Unity's IMGUIContainer.
/// The host runs `on_gui` inside the element's rectangle after painting the panel and reports the content height.
pub struct ImguiContainer {
    pub on_gui: RefCell<Option<ActionFn>>,
    /// The element's height follows the drawn content.
    pub auto_height: Cell<bool>,
    pub content_height: Cell<f32>,
}
/// C++ name.
pub type IMGUIContainer = ImguiContainer;
impl ImguiContainer {
    #[allow(clippy::new_ret_no_self)]
    pub fn new() -> Owned<ImguiContainer> {
        let o = Owned::new(ImguiContainer {
            on_gui: RefCell::new(None),
            auto_height: Cell::new(true),
            content_height: Cell::new(0.0),
        });
        o.add_class("unity-imgui-container");
        o
    }
    pub fn with_gui(f: impl Fn() + 'static) -> Owned<ImguiContainer> {
        let o = Self::new();
        *o.kind().on_gui.borrow_mut() = Some(Rc::new(f));
        o
    }
}
impl Kind for ImguiContainer {
    fn type_name(&self) -> &'static str {
        "IMGUIContainer"
    }
}

// ------------------------------------------------------------------ factory

pub(crate) fn register_builtin_elements() {
    register_element("VisualElement", || VisualElement::new().upcast());
    register_element("TextElement", || TextElement::new("").upcast());
    register_element("Label", || Label::new("").upcast());
    register_element("Button", || Button::new("").upcast());
    register_element("Image", || Image::new().upcast());
    register_element("Box", || BoxElement::new().upcast());
    register_element("TemplateContainer", || TemplateContainer::new().upcast());
    register_element("GroupBox", || GroupBox::new().upcast());
    register_element("HelpBox", || HelpBox::create().upcast());
    register_element("Toggle", || Toggle::new("").upcast());
    register_element("TextField", || TextField::new("").upcast());
    register_element("IntegerField", || NumericField::integer("").upcast());
    register_element("LongField", || NumericField::integer("").upcast());
    register_element("FloatField", || NumericField::float("").upcast());
    register_element("DoubleField", || NumericField::float("").upcast());
    register_element("Slider", || Slider::new("", 0.0, 10.0).upcast());
    register_element("SliderInt", || Slider::new_int("", 0.0, 10.0).upcast());
    register_element("ProgressBar", || ProgressBar::new().upcast());
    register_element("Foldout", || Foldout::new("").upcast());
    register_element("ScrollView", || ScrollView::new(super::collections::ScrollMode::Vertical).upcast());
    register_element("ListView", || ListView::new().upcast());
    register_element("DropdownField", || DropdownField::new("", Vec::new(), -1).upcast());
    register_element("EnumField", || DropdownField::new("", Vec::new(), -1).upcast());
    register_element("RadioButtonGroup", || RadioButtonGroup::new("").upcast());
    register_element("Vector2Field", || VectorField::new(2).upcast());
    register_element("Vector3Field", || VectorField::new(3).upcast());
    register_element("Vector4Field", || VectorField::new(4).upcast());
    register_element("ColorField", || ColorField::new("").upcast());
    register_element("Tab", || Tab::new("").upcast());
    register_element("TabView", || TabView::new().upcast());
    register_element("IMGUIContainer", || ImguiContainer::new().upcast());
    register_element("TreeView", || TreeView::new().upcast());
}

impl<T: ?Sized> Handle<T> {
    /// A text element (C++ `dynamic_cast<TextElement*>`).
    pub fn is_text_element(self) -> bool {
        super::element::node_of(self).kind.text_data().is_some()
    }
}
