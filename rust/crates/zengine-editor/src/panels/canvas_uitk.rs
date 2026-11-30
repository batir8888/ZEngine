//! Immediate-mode canvases on UI Toolkit (C++ `CanvasUITK.h` / `.cpp`): the drawing surface of the editor's graph
//! and scene views (Scene / Game view images, Animator and Shader Graph canvases, Timeline lanes, dope sheet, tile
//! palette).
//!
//! A [`Canvas`] is a toolkit element in its own panel ([`UiHost`]). Each frame [`Canvas::draw`] runs the canvas code
//! between the panel's input and its paint: the code reads the input the element received through toolkit events
//! (pointer with capture, wheel, keys, drag & drop) from the canvas' fields and methods, and records shapes that the
//! element paints with the toolkit [`Painter`] (like Unity's `generateVisualContent` / `Painter2D`). Shape and input
//! calls take **screen coordinates** (window-layer units, the coordinates of `gui::mouse_pos`) and [`gui::Col32`]
//! colours, like the C++ `ImDrawList`-shaped API.
//!
//! ```ignore
//! // A canvas lives in the panel module's State (take it out while drawing to keep `&mut EditorApp` available).
//! let mut c = std::mem::take(&mut app.my_window.canvas);
//! c.draw("##graph", Vec2::default(), |c| {
//!     let o = c.origin();
//!     c.add_rect_filled(o, c.max(), gui::rgba(30, 30, 30, 255), 0.0);
//!     if c.hovered && c.clicked(0) { /* ... */ }
//!     c.add_line(o, c.mouse, gui::WHITE, 1.0);
//! });
//! app.my_window.canvas = c;
//! ```
//!
//! Plain-key shortcuts of the editor (W, E, R, F ...) yield to a canvas that has the keyboard: see
//! [`any_has_keyboard`].
//!
//! The API is stable: other panel modules (Animation, Timeline, Shader Graph, Tile Palette, Scene view overlays)
//! build on it. Differences from C++: shape calls take every argument (no defaults; the segment-count overloads are
//! gone), `AddImage(void* srv, ...)` is [`Canvas::add_view_image`] taking a GPU [`View`], `Host()` is
//! [`Canvas::host`] (outside the draw callback) / [`Canvas::root`] + [`Canvas::scale`] (inside it), and
//! `CanvasTooltip(c, fmt, ...)` is `c.set_tooltip(&format!(...))`.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;

use zengine_assets::Texture;
use zengine_core::Json;
use zengine_math::{Color, Vec2};
use zengine_render::resources::View;
use zengine_ui::uitk::{
    Cursor, Element, Event, EventType, Key, Painter, PanelInner, Rect, TextAnchor, VisualElement, layout_text,
    measure_text, modifiers,
};

use crate::gui;
use crate::host::{self, UiHost};

/// Canvases need no state of their own in `EditorApp` (each canvas is owned by the panel that draws it).
#[derive(Default)]
pub struct State {}

thread_local! {
    /// The frame in which a canvas last had the keyboard.
    static KEYBOARD_FRAME: Cell<i32> = const { Cell::new(-10) };
}

/// True while a canvas has the keyboard (its element and window are focused): plain keys (no Ctrl / Alt) belong to
/// the canvas (dope sheet, graph, timeline), not to the editor's global shortcuts.
pub fn any_has_keyboard() -> bool {
    KEYBOARD_FRAME.with(|f| f.get()) >= gui::frame_count() - 1
}

/// A recorded shape: paints itself with the painter (`clips`: the canvas' clip stack while painting).
type Cmd = Box<dyn Fn(&mut Painter, &mut Vec<Rect>)>;

/// Input gathered from the element's events since the last frame (shared with the event callbacks).
#[derive(Default)]
struct Raw {
    origin: Vec2,
    scale: f32,
    mouse: Vec2,
    have_mouse: bool,
    hovered: bool,
    focused: bool,
    ctrl: bool,
    shift: bool,
    alt: bool,
    clicked: [bool; 3],
    double: [bool; 3],
    released: [bool; 3],
    down: [bool; 3],
    press: [Vec2; 3],
    keys: Vec<Key>,
    held: Vec<Key>,
    wheel: f32,
    drag_over: Json,
    dropped: Json,
}

impl Raw {
    fn mods(&mut self, e: &Event) {
        self.ctrl = e.modifiers & modifiers::CTRL != 0;
        self.shift = e.modifiers & modifiers::SHIFT != 0;
        self.alt = e.modifiers & modifiers::ALT != 0;
    }
    fn screen(&self, e: &Event) -> Vec2 {
        let s = if self.scale > 0.0 { self.scale } else { 1.0 };
        Vec2::new(self.origin.x + e.position.x * s, self.origin.y + e.position.y * s)
    }
}

/// `gui::Col32` (R in the low byte) as a toolkit colour.
fn col(c: gui::Col32) -> Color {
    gui::to_color(c)
}

/// The toolkit cursor name of a cursor (the `cursor` style property).
fn cursor_name(c: Cursor) -> &'static str {
    match c {
        Cursor::Text => "text",
        Cursor::ResizeHorizontal => "resize-horizontal",
        Cursor::ResizeVertical => "resize-vertical",
        Cursor::Link => "link",
        Cursor::Move => "move-arrow",
        Cursor::NotAllowed => "not-allowed",
        Cursor::ResizeUpLeft => "resize-up-left",
        Cursor::ResizeUpRight => "resize-up-right",
        Cursor::Arrow => "arrow",
    }
}

/// An immediate-mode canvas element (C++ `UITKCanvas`). See the module docs.
pub struct Canvas {
    debug_name: String,
    host: Option<UiHost>,
    root: Option<Element>,
    element: Option<Element>,
    panel: Option<Rc<PanelInner>>,
    raw: Rc<RefCell<Raw>>,
    cmds: Rc<RefCell<Vec<Cmd>>>,

    // ---- input of this frame (screen coordinates)
    /// The mouse (screen coordinates); stays where it was while the pointer is elsewhere.
    pub mouse: Vec2,
    pub mouse_delta: Vec2,
    /// The pointer is over the canvas element (false while a popup of its panel is open).
    pub hovered: bool,
    /// The element has the toolkit focus (clicked last in its panel).
    pub focused: bool,
    /// Wheel movement this frame (+ away from the user).
    pub wheel: f32,
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,

    origin: Vec2,
    size: Vec2,
    last_mouse: Vec2,
    scale: f32,
    text_scale: f32,
    clicked: [bool; 3],
    double: [bool; 3],
    released: [bool; 3],
    down: [bool; 3],
    press: [Vec2; 3],
    keys: Vec<Key>,
    held: Vec<Key>,
    drag_over: Json,
    dropped: Json,
    tooltip: String,
    cursor: Cursor,
    shown_cursor: Cursor,
    font_size: f32,
    font: String,
    recorded: usize,
}

impl Default for Canvas {
    fn default() -> Self {
        Canvas::new("Canvas")
    }
}

impl Canvas {
    /// A canvas; its panel is created at the first [`Canvas::draw`] (`debug_name`: the panel's name in the UI
    /// Toolkit Debugger).
    pub fn new(debug_name: &str) -> Canvas {
        Canvas {
            debug_name: debug_name.to_string(),
            host: None,
            root: None,
            element: None,
            panel: None,
            raw: Rc::new(RefCell::new(Raw { scale: 1.0, ..Default::default() })),
            cmds: Rc::new(RefCell::new(Vec::new())),
            mouse: Vec2::default(),
            mouse_delta: Vec2::default(),
            hovered: false,
            focused: false,
            wheel: 0.0,
            ctrl: false,
            shift: false,
            alt: false,
            origin: Vec2::default(),
            size: Vec2::default(),
            last_mouse: Vec2::default(),
            scale: 1.0,
            text_scale: 1.0,
            clicked: [false; 3],
            double: [false; 3],
            released: [false; 3],
            down: [false; 3],
            press: [Vec2::default(); 3],
            keys: Vec::new(),
            held: Vec::new(),
            drag_over: Json::Null,
            dropped: Json::Null,
            tooltip: String::new(),
            cursor: Cursor::Arrow,
            shown_cursor: Cursor::Arrow,
            font_size: 13.0,
            font: String::new(),
            recorded: 0,
        }
    }

    fn create(&mut self) {
        let host = UiHost::new(&self.debug_name);
        let root = host.root();
        root.set_inline_style("flex-grow: 1");
        let el = root.add(VisualElement::new()).el();
        el.add_class("zengine-canvas");
        el.set_inline_style("flex-grow: 1; overflow: hidden");
        el.set_focusable(true);
        let cmds = self.cmds.clone();
        el.set_generate_visual_content(move |p, _| {
            let saved = p.clip;
            let mut clips = Vec::new();
            for c in cmds.borrow().iter() {
                c(p, &mut clips);
            }
            p.clip = saved;
        });
        let raw = self.raw.clone();
        el.register_callback(EventType::PointerDown, move |e| {
            {
                let mut r = raw.borrow_mut();
                r.mods(e);
                let b = e.button.clamp(0, 2) as usize;
                r.mouse = r.screen(e);
                r.have_mouse = true;
                r.clicked[b] = true;
                r.double[b] = e.click_count >= 2;
                r.down[b] = true;
                r.press[b] = r.mouse;
            }
            // Focus events re-enter the callbacks: no borrow held.
            if let Some(p) = el.panel() {
                p.set_focus(Some(el));
                p.capture_pointer(el);
            }
            e.stop_propagation();
        });
        let raw = self.raw.clone();
        el.register_callback(EventType::PointerUp, move |e| {
            let release = {
                let mut r = raw.borrow_mut();
                r.mods(e);
                let b = e.button.clamp(0, 2) as usize;
                r.mouse = r.screen(e);
                if r.down[b] {
                    r.released[b] = true;
                }
                r.down[b] = false;
                !r.down.iter().any(|d| *d)
            };
            if release && let Some(p) = el.panel() {
                p.release_pointer(el);
            }
        });
        let raw = self.raw.clone();
        el.register_callback(EventType::PointerMove, move |e| {
            let mut r = raw.borrow_mut();
            r.mods(e);
            r.mouse = r.screen(e);
            r.have_mouse = true;
        });
        let raw = self.raw.clone();
        el.register_callback(EventType::PointerEnter, move |_| raw.borrow_mut().hovered = true);
        let raw = self.raw.clone();
        el.register_callback(EventType::PointerLeave, move |_| raw.borrow_mut().hovered = false);
        let raw = self.raw.clone();
        el.register_callback(EventType::Wheel, move |e| {
            {
                let mut r = raw.borrow_mut();
                r.mods(e);
                r.mouse = r.screen(e);
                r.wheel += -e.delta.y;
            }
            e.stop_propagation();
        });
        let raw = self.raw.clone();
        el.register_callback(EventType::KeyDown, move |e| {
            let mut r = raw.borrow_mut();
            r.mods(e);
            r.keys.push(e.key);
            if !r.held.contains(&e.key) {
                r.held.push(e.key);
            }
        });
        let raw = self.raw.clone();
        el.register_callback(EventType::KeyUp, move |e| {
            let mut r = raw.borrow_mut();
            r.mods(e);
            r.held.retain(|k| *k != e.key);
        });
        let raw = self.raw.clone();
        el.register_callback(EventType::FocusIn, move |_| raw.borrow_mut().focused = true);
        let raw = self.raw.clone();
        el.register_callback(EventType::FocusOut, move |_| {
            let mut r = raw.borrow_mut();
            r.focused = false;
            r.held.clear();
        });
        let raw = self.raw.clone();
        el.register_callback(EventType::DragUpdated, move |e| raw.borrow_mut().drag_over = e.new_value.clone());
        let raw = self.raw.clone();
        el.register_callback(EventType::DragPerform, move |e| raw.borrow_mut().dropped = e.new_value.clone());
        self.root = Some(root);
        self.element = Some(el);
        self.panel = Some(host.panel().clone());
        self.host = Some(host);
    }

    /// Shows the canvas in a `size` region at the window cursor (0: the available space) and runs `draw` for this
    /// frame (after the panel received its input, before it is laid out and painted). The window cursor moves
    /// below the canvas.
    pub fn draw(&mut self, id: &str, mut size: Vec2, draw: impl FnOnce(&mut Canvas)) {
        if self.host.is_none() {
            self.create();
        }
        let avail = gui::content_region_avail();
        if size.x <= 0.0 {
            size.x = avail.x;
        }
        if size.y <= 0.0 {
            size.y = avail.y;
        }
        size.x = size.x.max(1.0);
        size.y = size.y.max(1.0);
        let at = gui::cursor_screen_pos();
        {
            // Event positions of this frame's input map to screen coordinates at the new place.
            let mut r = self.raw.borrow_mut();
            r.origin = at;
            r.scale = self.panel.as_ref().map_or(1.0, |p| p.scale.get());
        }
        let mut host = self.host.take().expect("canvas host");
        host.draw_with(id, size, |h| self.frame(h, at, size, draw));
        self.host = Some(host);
    }

    fn frame(&mut self, h: &UiHost, at: Vec2, size: Vec2, draw: impl FnOnce(&mut Canvas)) {
        let panel = h.panel().clone();
        let el = self.element.expect("canvas element");
        // Coordinates follow the window (it may move between frames: keep the mouse where it is on screen).
        self.origin = at;
        self.size = size;
        self.scale = panel.scale.get();
        self.text_scale = panel.text_scale();
        {
            let r = self.raw.borrow();
            self.mouse = if r.have_mouse { r.mouse } else { gui::io().mouse_pos };
            self.hovered = r.hovered;
            self.focused = r.focused;
            self.ctrl = r.ctrl;
            self.shift = r.shift;
            self.alt = r.alt;
            self.clicked = r.clicked;
            self.double = r.double;
            self.released = r.released;
            self.down = r.down;
            self.press = r.press;
            self.keys = r.keys.clone();
            self.held = r.held.clone();
            self.wheel = r.wheel;
            self.drag_over = r.drag_over.clone();
            self.dropped = r.dropped.clone();
        }
        self.mouse_delta = Vec2::new(self.mouse.x - self.last_mouse.x, self.mouse.y - self.last_mouse.y);
        self.last_mouse = self.mouse;
        // A popup over the canvas (menus) takes the pointer.
        let was_hovered = self.hovered;
        if panel.overlay().child_count() > 0 {
            self.hovered = false;
        }
        self.tooltip.clear();
        self.cursor = Cursor::Arrow;
        self.cmds.borrow_mut().clear();
        let st = el.style();
        self.font_size = if st.font_size > 0.0 { st.font_size } else { 13.0 };
        self.font = st.font.clone();
        if self.focused && h.has_focus() && gui::is_window_focused() {
            KEYBOARD_FRAME.with(|f| f.set(gui::frame_count()));
        }
        draw(self);
        self.hovered = was_hovered;
        self.recorded = self.cmds.borrow().len();
        if el.tooltip() != self.tooltip {
            el.set_tooltip(&self.tooltip);
        }
        if self.cursor != self.shown_cursor {
            self.shown_cursor = self.cursor;
            el.set_style("cursor", cursor_name(self.cursor));
        }
        el.mark_dirty_repaint();
        // Per-frame input is consumed.
        let mut r = self.raw.borrow_mut();
        r.clicked = [false; 3];
        r.double = [false; 3];
        r.released = [false; 3];
        r.keys.clear();
        r.wheel = 0.0;
        r.drag_over = Json::Null;
        r.dropped = Json::Null;
    }

    // ------------------------------------------------------------------ geometry and input of this frame

    /// Screen position of the canvas' top-left corner.
    pub fn origin(&self) -> Vec2 {
        self.origin
    }
    pub fn size(&self) -> Vec2 {
        self.size
    }
    /// Screen position of the bottom-right corner.
    pub fn max(&self) -> Vec2 {
        Vec2::new(self.origin.x + self.size.x, self.origin.y + self.size.y)
    }
    /// Mouse button `b` (0 left, 1 right, 2 middle) went down on the canvas this frame.
    pub fn clicked(&self, b: usize) -> bool {
        self.clicked[b]
    }
    pub fn double_clicked(&self, b: usize) -> bool {
        self.double[b]
    }
    /// Button `b`, pressed on the canvas, was released this frame.
    pub fn released(&self, b: usize) -> bool {
        self.released[b]
    }
    /// Button `b` is held after a press on the canvas (the canvas captures the pointer until release).
    pub fn down(&self, b: usize) -> bool {
        self.down[b]
    }
    /// Held and moved more than `threshold` pixels since the press (C++ default 6).
    pub fn dragging(&self, b: usize, threshold: f32) -> bool {
        if !self.down[b] {
            return false;
        }
        let (dx, dy) = (self.mouse.x - self.press[b].x, self.mouse.y - self.press[b].y);
        dx * dx + dy * dy > threshold * threshold
    }
    /// Where button `b` was last pressed (screen).
    pub fn press_pos(&self, b: usize) -> Vec2 {
        self.press[b]
    }
    /// The key went down this frame while the canvas had the keyboard (auto-repeat included).
    pub fn key_pressed(&self, k: Key) -> bool {
        self.keys.contains(&k)
    }
    /// The key is held down while the canvas has the keyboard.
    pub fn key_held(&self, k: Key) -> bool {
        self.focused && self.held.contains(&k)
    }
    /// Host drag & drop hovering the canvas this frame (`{"type":"asset","path"}` or `{"type":"gameObject","id"}`;
    /// null when none).
    pub fn drag_over(&self) -> &Json {
        &self.drag_over
    }
    /// A payload dropped on the canvas this frame (null when none).
    pub fn dropped(&self) -> &Json {
        &self.dropped
    }

    // ------------------------------------------------------------------ coordinates

    /// Screen -> element-local logical pixels (the element fills its panel).
    fn l(&self, p: Vec2) -> Vec2 {
        let s = if self.scale > 0.0 { self.scale } else { 1.0 };
        Vec2::new((p.x - self.origin.x) / s, (p.y - self.origin.y) / s)
    }
    /// Screen length -> logical.
    fn s(&self, v: f32) -> f32 {
        v / if self.scale > 0.0 { self.scale } else { 1.0 }
    }
    fn push(&self, c: impl Fn(&mut Painter, &mut Vec<Rect>) + 'static) {
        self.cmds.borrow_mut().push(Box::new(c));
    }

    // ------------------------------------------------------------------ shapes (screen coordinates)

    pub fn add_line(&self, a: Vec2, b: Vec2, c: gui::Col32, thickness: f32) {
        let (la, lb, w, c) = (self.l(a), self.l(b), self.s(thickness), col(c));
        self.push(move |p, _| {
            p.begin_path();
            p.move_to(la);
            p.line_to(lb);
            p.stroke(c, w);
        });
    }

    pub fn add_polyline(&self, pts: &[Vec2], c: gui::Col32, thickness: f32) {
        if pts.len() < 2 {
            return;
        }
        let lp: Vec<Vec2> = pts.iter().map(|q| self.l(*q)).collect();
        let (w, c) = (self.s(thickness), col(c));
        self.push(move |p, _| {
            p.begin_path();
            p.move_to(lp[0]);
            for q in &lp[1..] {
                p.line_to(*q);
            }
            p.stroke(c, w);
        });
    }

    fn rect_of(&self, a: Vec2, b: Vec2) -> Rect {
        let (la, lb) = (self.l(a), self.l(b));
        Rect::new(la.x.min(lb.x), la.y.min(lb.y), (lb.x - la.x).abs(), (lb.y - la.y).abs())
    }

    pub fn add_rect_filled(&self, a: Vec2, b: Vec2, c: gui::Col32, rounding: f32) {
        let (r, rr, c) = (self.rect_of(a, b), self.s(rounding), col(c));
        self.push(move |p, _| {
            let radii = [rr; 4];
            p.fill_rect(r, c, if rr > 0.0 { Some(&radii) } else { None });
        });
    }

    /// A rectangle outline (`thickness` inside the rectangle, like a toolkit border).
    pub fn add_rect(&self, a: Vec2, b: Vec2, c: gui::Col32, rounding: f32, thickness: f32) {
        let (r, rr, w, c) = (self.rect_of(a, b), self.s(rounding), self.s(thickness), col(c));
        self.push(move |p, _| {
            let radii = [rr; 4];
            p.border(r, &[w; 4], &[c; 4], Some(&radii));
        });
    }

    pub fn add_triangle_filled(&self, a: Vec2, b: Vec2, c3: Vec2, c: gui::Col32) {
        let (la, lb, lc, c) = (self.l(a), self.l(b), self.l(c3), col(c));
        self.push(move |p, _| {
            p.begin_path();
            p.move_to(la);
            p.line_to(lb);
            p.line_to(lc);
            p.close_path();
            p.fill(c);
        });
    }

    pub fn add_quad_filled(&self, a: Vec2, b: Vec2, c3: Vec2, d: Vec2, c: gui::Col32) {
        let (la, lb, lc, ld, c) = (self.l(a), self.l(b), self.l(c3), self.l(d), col(c));
        self.push(move |p, _| {
            p.begin_path();
            p.move_to(la);
            p.line_to(lb);
            p.line_to(lc);
            p.line_to(ld);
            p.close_path();
            p.fill(c);
        });
    }

    pub fn add_quad(&self, a: Vec2, b: Vec2, c3: Vec2, d: Vec2, c: gui::Col32, thickness: f32) {
        let (la, lb, lc, ld, w, c) = (self.l(a), self.l(b), self.l(c3), self.l(d), self.s(thickness), col(c));
        self.push(move |p, _| {
            p.begin_path();
            p.move_to(la);
            p.line_to(lb);
            p.line_to(lc);
            p.line_to(ld);
            p.close_path();
            p.stroke(c, w);
        });
    }

    pub fn add_circle_filled(&self, center: Vec2, r: f32, c: gui::Col32) {
        let (lc, lr, c) = (self.l(center), self.s(r), col(c));
        self.push(move |p, _| {
            p.begin_path();
            p.arc_to(lc, lr, 0.0, 360.0);
            p.close_path();
            p.fill(c);
        });
    }

    pub fn add_circle(&self, center: Vec2, r: f32, c: gui::Col32, thickness: f32) {
        let (lc, lr, w, c) = (self.l(center), self.s(r), self.s(thickness), col(c));
        self.push(move |p, _| {
            p.begin_path();
            p.arc_to(lc, lr, 0.0, 360.0);
            p.close_path();
            p.stroke(c, w);
        });
    }

    pub fn add_bezier_cubic(&self, p0: Vec2, p1: Vec2, p2: Vec2, p3: Vec2, c: gui::Col32, thickness: f32) {
        let (a, b, c2, d, w, c) = (self.l(p0), self.l(p1), self.l(p2), self.l(p3), self.s(thickness), col(c));
        self.push(move |p, _| {
            p.begin_path();
            p.move_to(a);
            p.bezier_to(b, c2, d);
            p.stroke(c, w);
        });
    }

    /// Text at `pos` (top-left) in the canvas element's font.
    pub fn add_text(&self, pos: Vec2, c: gui::Col32, text: &str) {
        self.add_text_sized(pos, c, text, 0.0);
    }

    /// Text in a given font size (screen pixels; 0: the element's font size).
    pub fn add_text_sized(&self, pos: Vec2, c: gui::Col32, text: &str, font_size: f32) {
        if text.is_empty() {
            return;
        }
        let lp = self.l(pos);
        let fs = if font_size > 0.0 { self.s(font_size) } else { self.font_size };
        let t = layout_text(text, &self.font, fs, self.text_scale, 0.0, false, TextAnchor::UpperLeft, 0.0, 0.0);
        let c = col(c);
        self.push(move |p, _| p.text(&t, lp, c));
    }

    /// Size of a text in screen pixels (element font).
    pub fn calc_text_size(&self, text: &str) -> Vec2 {
        self.calc_text_size_sized(text, 0.0)
    }

    pub fn calc_text_size_sized(&self, text: &str, font_size: f32) -> Vec2 {
        let fs = if font_size > 0.0 { self.s(font_size) } else { self.font_size };
        let m = measure_text(text, &self.font, fs, self.text_scale, 0.0, false, 0.0);
        Vec2::new(m.x * self.scale, m.y * self.scale)
    }

    /// An asset texture stretched over `a`..`b` (`uv0`..`uv1`, tinted).
    pub fn add_image(&self, tex: &Arc<Texture>, a: Vec2, b: Vec2, uv0: Vec2, uv1: Vec2, tint: gui::Col32) {
        let (la, lb) = (self.l(a), self.l(b));
        let r = Rect::new(la.x, la.y, lb.x - la.x, lb.y - la.y);
        let uv = Rect::new(uv0.x, uv0.y, uv1.x - uv0.x, uv1.y - uv0.y);
        let (tex, c) = (tex.clone(), col(tint));
        self.push(move |p, _| p.image(r, Some(&tex), uv, c));
    }

    /// A GPU view (a render target's image) over `a`..`b` (C++ `AddImage(void* srv, ...)`).
    pub fn add_view_image(&self, view: &View, a: Vec2, b: Vec2, uv0: Vec2, uv1: Vec2, tint: gui::Col32) {
        self.add_image(&host::view_texture(view), a, b, uv0, uv1, tint);
    }

    /// Clips the following shapes to `a`..`b` (intersected with the current clip) until [`Canvas::pop_clip_rect`].
    pub fn push_clip_rect(&self, a: Vec2, b: Vec2) {
        let (la, lb) = (self.l(a), self.l(b));
        self.push(move |p, clips| {
            clips.push(p.clip);
            let (wa, wb) = (p.transform.apply(la), p.transform.apply(lb));
            let r = Rect::new(wa.x.min(wb.x), wa.y.min(wb.y), (wb.x - wa.x).abs(), (wb.y - wa.y).abs());
            p.clip = p.clip.intersect(&r);
        });
    }

    pub fn pop_clip_rect(&self) {
        self.push(|p, clips| {
            if let Some(c) = clips.pop() {
                p.clip = c;
            }
        });
    }

    // ------------------------------------------------------------------ feedback

    /// The canvas' tooltip for this frame (shown after the pointer rests on it).
    pub fn set_tooltip(&mut self, text: &str) {
        self.tooltip = text.to_string();
    }
    pub fn tooltip(&self) -> &str {
        &self.tooltip
    }
    /// The mouse cursor over the canvas this frame.
    pub fn set_cursor(&mut self, c: Cursor) {
        self.cursor = c;
    }

    // ------------------------------------------------------------------ the panel

    /// The canvas' panel host (None before the first draw and while the draw callback runs).
    pub fn host(&self) -> Option<&UiHost> {
        self.host.as_ref()
    }
    /// The root of the canvas' panel: other elements (overlays) can be added above the canvas element.
    pub fn root(&self) -> Option<Element> {
        self.root
    }
    /// The canvas element.
    pub fn element(&self) -> Option<Element> {
        self.element
    }
    pub fn panel(&self) -> Option<&Rc<PanelInner>> {
        self.panel.as_ref()
    }
    /// Screen pixels per logical pixel of the panel.
    /// The font size of [`Canvas::add_text`] (the element's style).
    pub fn font_size(&self) -> f32 {
        self.font_size
    }

    pub fn scale(&self) -> f32 {
        self.scale
    }
    /// Shapes recorded by the last draw.
    pub fn shape_count(&self) -> usize {
        self.recorded
    }
}

/// The Scene view canvas as script handles use it (`Handles.*`, `editor_scripting::handles`).
impl crate::panels::editor_scripting::HandleCanvas for Canvas {
    fn input(&self) -> crate::panels::editor_scripting::CanvasInput {
        crate::panels::editor_scripting::CanvasInput {
            mouse: self.mouse,
            mouse_delta: self.mouse_delta,
            clicked: self.clicked,
            released: self.released,
            down: self.down,
            dragging: self.dragging(0, 6.0),
            shift: self.shift,
            ctrl: self.ctrl,
            alt: self.alt,
        }
    }
    fn add_line(&mut self, a: Vec2, b: Vec2, col: gui::Col32, thickness: f32) {
        Canvas::add_line(self, a, b, col, thickness);
    }
    fn add_triangle_filled(&mut self, a: Vec2, b: Vec2, c: Vec2, col: gui::Col32) {
        Canvas::add_triangle_filled(self, a, b, c, col);
    }
    fn add_rect(&mut self, a: Vec2, b: Vec2, col: gui::Col32, thickness: f32) {
        Canvas::add_rect(self, a, b, col, 0.0, thickness);
    }
    fn add_rect_filled(&mut self, a: Vec2, b: Vec2, col: gui::Col32) {
        Canvas::add_rect_filled(self, a, b, col, 0.0);
    }
    fn add_circle(&mut self, c: Vec2, r: f32, col: gui::Col32, thickness: f32) {
        Canvas::add_circle(self, c, r, col, thickness);
    }
    fn add_circle_filled(&mut self, c: Vec2, r: f32, col: gui::Col32) {
        Canvas::add_circle_filled(self, c, r, col);
    }
    fn add_text(&mut self, p: Vec2, col: gui::Col32, text: &str) {
        Canvas::add_text(self, p, col, text);
    }
    fn push_clip_rect(&mut self, a: Vec2, b: Vec2) {
        Canvas::push_clip_rect(self, a, b);
    }
    fn pop_clip_rect(&mut self) {
        Canvas::pop_clip_rect(self);
    }
    fn gui_root(&self) -> Option<Element> {
        self.root
    }
    fn origin(&self) -> Vec2 {
        self.origin
    }
    fn panel_scale(&self) -> f32 {
        self.scale
    }
}
