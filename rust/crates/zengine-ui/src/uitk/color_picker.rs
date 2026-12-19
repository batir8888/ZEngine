//! The ColorField popup. Keep HSV in the popup so hue survives grey and saturation survives black.
use std::cell::Cell;
use std::rc::Rc;

use zengine_math::{Color, Vec2};

use super::{
    Button, ColorField, Element, EventType, Handle, Key, Painter, PanelInner, Rect, Slider, TextField, Token,
    TokenType, VisualElement, close_menus, modifiers, show_menu, token_to_color,
};

#[derive(Clone, Copy, Default)]
struct Hsv {
    h: f32,
    s: f32,
    v: f32,
}

impl Hsv {
    fn from_rgb(c: Color, prev: Self) -> Self {
        let v = c.r.max(c.g).max(c.b);
        let d = v - c.r.min(c.g).min(c.b);
        let h = if d == 0.0 {
            prev.h
        } else if v == c.r {
            ((c.g - c.b) / d).rem_euclid(6.0) / 6.0
        } else if v == c.g {
            ((c.b - c.r) / d + 2.0) / 6.0
        } else {
            ((c.r - c.g) / d + 4.0) / 6.0
        };
        let s = if v > 0.0 { (d / v).min(1.0) } else { prev.s };
        Self { h, s, v: v.clamp(0.0, 1.0) }
    }

    fn rgb(self, alpha: f32) -> Color {
        let channel = |offset: f32| {
            let k = (self.h * 6.0 + offset) % 6.0;
            self.v * (1.0 - self.s * k.min(4.0 - k).clamp(0.0, 1.0))
        };
        Color::rgba(channel(5.0), channel(3.0), channel(1.0), alpha)
    }

    fn hue(h: f32) -> Color {
        Self { h, s: 1.0, v: 1.0 }.rgb(1.0)
    }
}

fn checker(p: &mut Painter, r: Rect) {
    p.fill_rect(r, Color::rgb(0.8, 0.8, 0.8), None);
    let size = 5.0;
    for row in 0..(r.h / size).ceil() as i32 {
        let y = row as f32 * size;
        let mut x = (row % 2) as f32 * size;
        while x < r.w {
            p.fill_rect(Rect::new(x, y, size.min(r.w - x), size.min(r.h - y)), Color::rgb(0.5, 0.5, 0.5), None);
            x += 2.0 * size;
        }
    }
}

pub(super) fn swatch(p: &mut Painter, r: Rect, mut c: Color, alpha: bool) {
    if !alpha {
        c.a = 1.0;
    } else if c.a < 1.0 {
        checker(p, r);
    }
    p.fill_rect(r, c, None);
}

fn hex_string(c: Color, alpha: bool) -> String {
    let [r, g, b, a] = [c.r, c.g, c.b, c.a].map(|v| (v * 255.0).round() as u8);
    if alpha { format!("#{r:02X}{g:02X}{b:02X}{a:02X}") } else { format!("#{r:02X}{g:02X}{b:02X}") }
}

fn parse_hex(text: &str, alpha: bool, old_alpha: f32) -> Option<Color> {
    let text = text.trim();
    let digits = text.strip_prefix('#').unwrap_or(text);
    if !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let mut c = token_to_color(&Token { ty: TokenType::Hash, text: digits.into(), ..Default::default() })?;
    if !alpha || matches!(digits.len(), 3 | 6) {
        c.a = old_alpha;
    }
    Some(c)
}

fn with_channel(mut c: Color, i: usize, value: f32) -> Color {
    match i {
        0 => c.r = value,
        1 => c.g = value,
        2 => c.b = value,
        _ => c.a = value,
    }
    c
}

struct Picker {
    field: Handle<ColorField>,
    menu: Element,
    sliders: Vec<Handle<Slider>>,
    hex: Handle<TextField>,
    color: Cell<Color>,
    hsv: Cell<Hsv>,
}

impl Picker {
    fn set_rgb(&self, c: Color) {
        self.hsv.set(Hsv::from_rgb(c, self.hsv.get()));
        self.update(c);
    }

    fn update(&self, c: Color) {
        let old = self.color.replace(c);
        for (slider, value) in self.sliders.iter().zip([c.r, c.g, c.b, c.a]) {
            if slider.value() != value {
                slider.set_value(value, false);
            }
        }
        self.hex.set_value(&hex_string(c, self.sliders.len() == 4), false);
        self.menu.mark_dirty_repaint();
        // A change listener may rebuild the inspector and remove the source field.
        if old != c && self.field.is_alive() {
            self.field.set_value(c, true);
        }
    }

    fn paint(&self, p: &mut Painter, r: Rect, hue: bool) {
        let hsv = self.hsv.get();
        let marker = if hue {
            for i in 0..6 {
                let t = i as f32 / 6.0;
                let next = (i + 1) as f32 / 6.0;
                let segment = Rect::new(t * r.w, 0.0, r.w / 6.0, r.h);
                p.gradient_rect(segment, Hsv::hue(t), Hsv::hue(next), false);
            }
            Vec2::new(hsv.h * r.w, r.h * 0.5)
        } else {
            // Two linear gradients give the product of saturation and value without a diagonal seam.
            p.gradient_rect(r, Color::WHITE, Hsv::hue(hsv.h), false);
            p.gradient_rect(r, Color::rgba(0.0, 0.0, 0.0, 0.0), Color::BLACK, true);
            Vec2::new(hsv.s * r.w, (1.0 - hsv.v) * r.h)
        };
        for (width, color) in [(4.0, Color::rgba(0.0, 0.0, 0.0, 0.7)), (2.0, Color::WHITE)] {
            p.begin_path();
            p.arc_to(marker, 5.0, 0.0, 360.0);
            p.close_path();
            p.stroke(color, width);
        }
    }

    fn bind_area(self: &Rc<Self>, area: Element, hue: bool) {
        area.set_focusable(true);
        let picker = self.clone();
        area.set_generate_visual_content(move |p, r| picker.paint(p, r, hue));
        for ty in [EventType::PointerDown, EventType::PointerMove, EventType::PointerUp, EventType::KeyDown] {
            let picker = self.clone();
            area.register_callback(ty, move |ev| {
                let Some(panel) = area.panel() else { return };
                let mut hsv = picker.hsv.get();
                if ty == EventType::KeyDown {
                    match ev.key {
                        Key::Left | Key::Right => {
                            let x = if hue { &mut hsv.h } else { &mut hsv.s };
                            *x = (*x + if ev.key == Key::Left { -0.01 } else { 0.01 }).clamp(0.0, 1.0);
                        }
                        Key::Up | Key::Down if !hue => {
                            hsv.v = (hsv.v + if ev.key == Key::Up { 0.01 } else { -0.01 }).clamp(0.0, 1.0);
                        }
                        _ => return,
                    }
                } else {
                    match ty {
                        EventType::PointerDown if ev.button == 0 => panel.capture_pointer(area),
                        EventType::PointerMove if panel.pointer_capture() == Some(area) => {}
                        EventType::PointerUp if ev.button == 0 && panel.pointer_capture() == Some(area) => {
                            panel.release_pointer(area);
                            return;
                        }
                        _ => return,
                    }
                    let r = area.layout();
                    let x = (ev.local_position.x / r.w.max(1.0)).clamp(0.0, 1.0);
                    if hue {
                        hsv.h = x;
                    } else {
                        hsv.s = x;
                        hsv.v = 1.0 - (ev.local_position.y / r.h.max(1.0)).clamp(0.0, 1.0);
                    }
                }
                ev.prevent_default();
                ev.stop_propagation();
                picker.hsv.set(hsv);
                picker.update(hsv.rgb(picker.color.get().a));
            });
        }
    }
}

pub(super) fn open(panel: &PanelInner, field: Handle<ColorField>, anchor: Rect) {
    let area = panel.popup_area();
    let width = area.w.min(282.0);
    let menu = show_menu(panel, Vec2::new(anchor.x, anchor.bottom() + 1.0), Vec::new(), width);
    menu.add_class("unity-color-picker");
    menu.set_style("width", &format!("{width}px"));
    let original = field.value();
    let alpha = field.kind().show_alpha.get();
    let sv = menu.add(VisualElement::new()).el();
    sv.add_class("unity-color-picker__sv");
    let height = (area.h - if alpha { 176.0 } else { 154.0 }).clamp(48.0, 152.0);
    sv.set_style("height", &format!("{height}px"));
    sv.set_tooltip("Saturation / Value");
    let hue = menu.add(VisualElement::new()).el();
    hue.add_class("unity-color-picker__hue");
    hue.set_tooltip("Hue");

    let mut sliders = Vec::new();
    for label in ["R", "G", "B", "A"].iter().take(if alpha { 4 } else { 3 }) {
        let slider = menu.add(Slider::new(label, 0.0, 1.0));
        slider.show_input_field(true);
        if let Some(f) = slider.input_field() {
            f.set_format("%.4g");
        }
        sliders.push(slider);
    }
    let footer = menu.add(VisualElement::new());
    footer.add_class("unity-color-picker__footer");
    let restore = footer.add(Button::new(""));
    restore.add_class("unity-color-picker__original");
    restore.set_tooltip("Restore original color");
    restore.set_generate_visual_content(move |p, r| {
        swatch(p, r, original, alpha);
        if restore.has_focus() || restore.pseudo_states() & super::pseudo::HOVER != 0 {
            p.border(r, &[2.0; 4], &[Color::BLACK; 4], None);
            p.border(r, &[1.0; 4], &[Color::WHITE; 4], None);
        }
    });
    let current = footer.add(VisualElement::new());
    current.add_class("unity-color-picker__current");
    current.set_tooltip("Current color");
    let hex = footer.add(TextField::new("Hex"));
    hex.add_class("unity-color-picker__hex");
    hex.kind().is_delayed.set(true);
    hex.set_tooltip(if alpha { "#RGB, #RGBA, #RRGGBB or #RRGGBBAA" } else { "#RGB or #RRGGBB" });

    let picker =
        Rc::new(Picker { field, menu, sliders, hex, color: Cell::new(original), hsv: Cell::new(Hsv::default()) });
    picker.set_rgb(original);
    picker.bind_area(sv, false);
    picker.bind_area(hue, true);
    let preview = picker.clone();
    current.set_generate_visual_content(move |p, r| swatch(p, r, preview.color.get(), alpha));
    let reset = picker.clone();
    restore.set_clicked(move || reset.set_rgb(original));
    let mut focus = vec![sv, hue];
    for (i, &slider) in picker.sliders.iter().enumerate() {
        focus.push(slider.el());
        if let Some(f) = slider.input_field() {
            focus.push(f.input().el());
        }
        let track = picker.clone();
        slider.tracker().set_generate_visual_content(move |p, r| {
            let c = Color { a: 1.0, ..track.color.get() };
            if i == 3 {
                checker(p, r);
            }
            p.gradient_rect(r, with_channel(c, i, 0.0), with_channel(c, i, 1.0), false);
        });
        let edit = picker.clone();
        slider.register_callback(EventType::Change, move |ev| {
            if ev.target == Some(slider.el()) {
                ev.stop_propagation();
                let c = with_channel(edit.color.get(), i, slider.value());
                if i == 3 {
                    edit.update(c);
                } else {
                    edit.set_rgb(c);
                }
            }
        });
    }
    let edit = picker.clone();
    hex.register_callback(EventType::Change, move |ev| {
        ev.stop_propagation();
        let c = edit.color.get();
        if let Some(value) = parse_hex(&hex.value(), alpha, c.a) {
            edit.set_rgb(value);
        } else {
            hex.set_value(&hex_string(c, alpha), false);
        }
    });

    // The panel's Tab order covers the root tree, not the overlay.
    focus.extend([restore.el(), hex.input().el()]);
    if let Some(parent) = menu.parent() {
        parent.register_trickle_callback(EventType::KeyDown, move |ev| {
            match ev.key {
                Key::Tab => {
                    let index = focus.iter().position(|&e| Some(e) == ev.target);
                    let next = if ev.modifiers & modifiers::SHIFT != 0 {
                        (index.unwrap_or(0) + focus.len() - 1) % focus.len()
                    } else {
                        index.map_or(0, |i| (i + 1) % focus.len())
                    };
                    focus[next].focus();
                }
                Key::Escape => {
                    if let Some(panel) = menu.panel() {
                        // FocusOut commits a delayed field. Discard an unfinished hex edit first.
                        hex.set_value(&hex_string(picker.color.get(), alpha), false);
                        close_menus(&panel);
                        if field.is_alive() {
                            field.focus();
                        }
                    }
                }
                _ => return,
            }
            ev.stop_propagation();
            ev.prevent_default();
        });
    }
    sv.focus();
}
