//! UI Toolkit panels hosted in windows of the window layer (C++ `UIToolkitHost.h` / `.cpp`): forwards input to the
//! panel and adds its triangles to the current window.
//!
//! The C++ statics (debugger highlight, pick mode, play mode, the tooltip layer, external views) are per thread here,
//! like the panels themselves.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use zengine_assets::Texture;
use zengine_core::{Json, ObjectId};
use zengine_math::{Color, Vec2};
use zengine_render::resources::View;
use zengine_ui::uitk::{
    self, DrawList, Element, Event, EventType, Handle, Key, Kind, Label, Owned, Panel, PanelInner, Rect, StyleSheet,
};

use crate::form;
use crate::gui;
use crate::theme;

// ------------------------------------------------------------------ immediate-mode containers

/// A container filled by immediate-mode code (script OnGUI, `form.imgui`): `build` runs every frame after the panel
/// received its input and before it is laid out, so elements created or changed by the pass show in the same frame.
pub struct ImmediateGui {
    pub build: RefCell<Option<Rc<dyn Fn(Element)>>>,
}

impl Kind for ImmediateGui {
    fn type_name(&self) -> &'static str {
        "ImmediateGUI"
    }
}

impl ImmediateGui {
    #[allow(clippy::new_ret_no_self)]
    pub fn new(build: Option<Rc<dyn Fn(Element)>>) -> Owned<ImmediateGui> {
        let o = Owned::new(ImmediateGui { build: RefCell::new(build) });
        o.add_class("zengine-immediate-gui");
        o
    }
}

// ------------------------------------------------------------------ shared state

/// A per-thread value that is not dropped when its thread ends: panels it holds would reach the toolkit's
/// per-thread registry after that was destroyed (the C++ statics were leaked the same way).
pub struct LeakOnExit<T>(pub Option<T>);

impl<T> Drop for LeakOnExit<T> {
    fn drop(&mut self) {
        if let Some(v) = self.0.take() {
            std::mem::forget(v);
        }
    }
}

thread_local! {
    static HIGHLIGHT: Cell<u32> = const { Cell::new(0) };
    static PICK_MODE: Cell<bool> = const { Cell::new(false) };
    static PLAY_MODE: Cell<bool> = const { Cell::new(false) };
    static ON_PICK: RefCell<Option<Rc<dyn Fn(&Rc<PanelInner>, Element)>>> = const { RefCell::new(None) };
    static TEXTURE_LOADER: RefCell<Option<Rc<dyn Fn(&str) -> Option<Arc<Texture>>>>> = const { RefCell::new(None) };
    static EXTERNAL_VIEWS: RefCell<HashMap<usize, (Arc<Texture>, View)>> = RefCell::new(HashMap::new());
    static VIEW_TEXTURES: RefCell<HashMap<u64, Arc<Texture>>> = RefCell::new(HashMap::new());
    static TIP: RefCell<TipState> = RefCell::new(TipState::default());
    static TIP_HOST: RefCell<LeakOnExit<(UiHost, Handle<Label>)>> = const { RefCell::new(LeakOnExit(None)) };
    /// The editor sheet and the [`theme::generation`] it was built for.
    static EDITOR_SHEET: RefCell<Option<(u64, Rc<StyleSheet>)>> = const { RefCell::new(None) };
}

/// UI Toolkit Debugger: the element outlined in its panel (0: none).
pub fn highlight() -> u32 {
    HIGHLIGHT.with(|c| c.get())
}
pub fn set_highlight(h: u32) {
    HIGHLIGHT.with(|c| c.set(h));
}
/// "Pick an element" mode across panels: the next click selects an element instead of reaching its panel.
pub fn pick_mode() -> bool {
    PICK_MODE.with(|c| c.get())
}
pub fn set_pick_mode(on: bool) {
    PICK_MODE.with(|c| c.set(on));
}
pub fn set_on_pick(f: Option<Rc<dyn Fn(&Rc<PanelInner>, Element)>>) {
    ON_PICK.with(|c| *c.borrow_mut() = f);
}
/// The editor is in Play mode: panel roots get the "play-mode" class (chrome tint).
pub fn play_mode() -> bool {
    PLAY_MODE.with(|c| c.get())
}
pub fn set_play_mode(on: bool) {
    PLAY_MODE.with(|c| c.set(on));
}
/// How panels load textures referenced by path or GUID (installed by the owner of the asset database).
pub fn set_texture_loader(f: Option<Rc<dyn Fn(&str) -> Option<Arc<Texture>>>>) {
    TEXTURE_LOADER.with(|c| *c.borrow_mut() = f);
}

/// A placeholder texture that paints a GPU view directly (render targets drawn by toolkit elements; C++
/// `ExternalViews` + ImTk's `ViewTexture`). The same view gives the same texture.
pub fn view_texture(view: &View) -> Arc<Texture> {
    if let Some(t) = VIEW_TEXTURES.with(|m| m.borrow().get(&view.id).cloned()) {
        EXTERNAL_VIEWS.with(|m| m.borrow_mut().insert(Arc::as_ptr(&t) as usize, (t.clone(), view.clone())));
        return t;
    }
    let t = Arc::new(Texture {
        name: "external view".into(),
        width: 1,
        height: 1,
        source_width: 1,
        source_height: 1,
        srgb: false,
        mipmaps: false,
        ..Texture::default()
    });
    VIEW_TEXTURES.with(|m| m.borrow_mut().insert(view.id, t.clone()));
    EXTERNAL_VIEWS.with(|m| m.borrow_mut().insert(Arc::as_ptr(&t) as usize, (t.clone(), view.clone())));
    t
}

/// Forgets the GPU views behind placeholder textures (see [`crate::gui::release_gpu_resources`]).
pub fn release_external_views() {
    EXTERNAL_VIEWS.with(|m| m.borrow_mut().clear());
    VIEW_TEXTURES.with(|m| m.borrow_mut().clear());
}

/// The view a placeholder texture stands for.
pub fn external_view(t: &Arc<Texture>) -> Option<View> {
    EXTERNAL_VIEWS.with(|m| m.borrow().get(&(Arc::as_ptr(t) as usize)).map(|(_, v)| v.clone()))
}

const EDITOR_FONT_SIZE: &str = "16px";
/// The editor's UI font (Inter; its SemiBold face next to it draws bold text), shipped in `fonts/` next to the
/// editor and in the repository's `assets/fonts` for development builds.
const EDITOR_FONT: &str = "Inter-Regular.ttf";

/// The editor font file: next to the executable, else in the source tree.
fn editor_font_file() -> Option<std::path::PathBuf> {
    let exe = zengine_platform::os::executable_path().parent().map(|d| d.join("fonts").join(EDITOR_FONT));
    let repo = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../assets/fonts").join(EDITOR_FONT);
    exe.into_iter().chain([repo]).find(|p| p.is_file())
}

/// Editor-wide style sheet (font, sizes, the look) shared by every hosted panel; a new one when the look changed.
pub fn editor_sheet() -> Rc<StyleSheet> {
    let generation = theme::generation();
    EDITOR_SHEET.with(|s| {
        let mut s = s.borrow_mut();
        if s.as_ref().is_some_and(|(g, _)| *g != generation) {
            *s = None;
        }
        s.get_or_insert_with(|| {
            let shape = theme::with(|l| l.shape.clamped());
            // The editor font: Inter (see `editor_font_file`), else Segoe UI. Font sizes are ascent-to-descent
            // heights: Inter at 15px matches Segoe UI at 16px.
            let mut font = String::new();
            let mut size = EDITOR_FONT_SIZE.to_string();
            if let Some(f) = editor_font_file() {
                font = std::path::absolute(&f).unwrap_or(f).to_string_lossy().replace('\\', "/");
                size = "15px".into();
            }
            for f in ["C:/Windows/Fonts/segoeui.ttf", "C:/Windows/Fonts/arial.ttf"] {
                if font.is_empty() && std::path::Path::new(f).exists() {
                    font = f.into();
                }
            }
            let mut css = if font.is_empty() {
                format!(".unity-editor-panel {{ font-size: {size}; }}\n")
            } else {
                format!(".unity-editor-panel {{ font-size: {size}; -unity-font: url('file:{font}'); }}\n")
            };
            // The palette (theme.rs) on every editor panel, over the dark theme's variables.
            css += &format!(".unity-editor-panel {{ {}}}\n", theme::variables());
            // Density: 20 px fields and buttons with 2 px above and below by default (Customization).
            let h = shape.control_height.round();
            css += &format!(
                ".unity-editor-panel .unity-base-field {{ min-height: {h}px; margin-top: var(--spacing); \
                 margin-bottom: var(--spacing); }}\n"
            );
            css += &format!(".unity-editor-panel .unity-button {{ min-height: {h}px; }}\n");
            css += &format!(
                ".unity-editor-panel .unity-text-input, .unity-editor-panel .unity-base-popup-field__input \
                     {{ min-height: {}px; }}\n",
                h - 2.0
            );
            css += theme::CONTROLS_USS;
            // Play mode tints the editor's chrome (title bar, dock gaps and tab strips, status bar).
            css += ".play-mode.tb-root, .play-mode .tb-root { background-color: var(--play-tint); }\n";
            css += ".play-mode.dock-root, .play-mode .dock-root { background-color: var(--play-tint); }\n";
            css += ".play-mode .dock-bar { background-color: var(--play-bar); }\n";
            css += ".play-mode .sb { background-color: var(--play-tint); }\n";
            (generation, StyleSheet::parse(&css, "builtin:editor.uss"))
        })
        .1
        .clone()
    })
}

/// Drag & drop from toolkit elements: filled by [`UiHost::drag_source`] when a drag starts on an element
/// ("ZENGINE_GO" with an ObjectId, "ZENGINE_ASSET" with a NUL-terminated path).
pub type DragPayload = gui::Payload;

struct EmitBatch {
    clip_min: Vec2,
    clip_max: Vec2,
    texture: Option<Arc<Texture>>,
    vertices: Vec<gui::Vertex>,
}

#[derive(Default)]
struct TipState {
    text: String,
    shown: String,
    drag: String,
    hover_time: f32,
    frame: i32,
}

/// A UI Toolkit panel drawn in the current window of the window layer (C++ `UIToolkitHost`).
pub struct UiHost {
    panel: Panel,
    list: DrawList,
    overlay_list: DrawList,
    batches: Vec<EmitBatch>,
    overlay_batches: Vec<EmitBatch>,
    batch_origin: Vec2,
    batches_valid: bool,
    imm_handles: Vec<u32>,
    imm_version: u64,
    focused: bool,
    was_hovered: bool,
    last_mouse: Vec2,
    drag_own: bool,
    overlay_frames: i32,
    overlay_first: u32,
    origin: Vec2,
    drag: Option<DragPayload>,
    /// The editor sheet among the panel's theme sheets (replaced when the look changes).
    editor_sheet: Rc<StyleSheet>,
    /// Called when a drag starts on an element: the payload, or None (no drag).
    pub drag_source: Option<Box<dyn Fn(Element) -> Option<DragPayload>>>,
}

impl UiHost {
    pub fn new(debug_name: &str) -> UiHost {
        let panel = Panel::new(true);
        *panel.debug_name.borrow_mut() = debug_name.to_string();
        let sheet = editor_sheet();
        panel.add_theme_sheet(uitk::default_theme("dark"));
        panel.add_theme_sheet(sheet.clone());
        panel.add_theme_sheet(form::form_sheet());
        panel.set_get_clipboard(gui::clipboard_text);
        panel.set_set_clipboard(gui::set_clipboard_text);
        let cache: RefCell<HashMap<String, Option<Arc<Texture>>>> = RefCell::new(HashMap::new());
        panel.set_load_texture(move |path: &str| {
            if let Some(t) = cache.borrow().get(path) {
                return t.clone();
            }
            let loader = TEXTURE_LOADER.with(|c| c.borrow().clone());
            let t = loader.and_then(|l| l(path));
            cache.borrow_mut().insert(path.to_string(), t.clone());
            t
        });
        UiHost {
            panel,
            list: DrawList::default(),
            overlay_list: DrawList::default(),
            batches: Vec::new(),
            overlay_batches: Vec::new(),
            batch_origin: Vec2::new(-1e9, -1e9),
            batches_valid: false,
            imm_handles: Vec::new(),
            imm_version: u64::MAX,
            focused: false,
            was_hovered: false,
            last_mouse: Vec2::new(-1e9, -1e9),
            drag_own: false,
            overlay_frames: 0,
            overlay_first: 0,
            origin: Vec2::default(),
            drag: None,
            editor_sheet: sheet,
            drag_source: None,
        }
    }

    /// Restyles the panel with the current look when it changed since the last frame.
    fn follow_look(&mut self) {
        let sheet = editor_sheet();
        if Rc::ptr_eq(&sheet, &self.editor_sheet) {
            return;
        }
        let sheets = self.panel.theme_sheets();
        self.panel.clear_theme_sheets();
        for s in sheets {
            self.panel.add_theme_sheet(if Rc::ptr_eq(&s, &self.editor_sheet) { sheet.clone() } else { s });
        }
        self.editor_sheet = sheet;
        self.batches_valid = false;
    }

    pub fn panel(&self) -> &Rc<PanelInner> {
        self.panel.inner()
    }
    pub fn root(&self) -> Element {
        self.panel.root()
    }
    pub fn has_focus(&self) -> bool {
        self.focused
    }
    /// Screen position of the panel at the last draw.
    pub fn origin(&self) -> Vec2 {
        self.origin
    }

    /// Lays out, handles input for and draws the panel in a `size` region at the cursor (0: all available space).
    pub fn draw(&mut self, id: &str, size: Vec2) {
        self.draw_with(id, size, |_| {});
    }

    /// [`UiHost::draw`] with `before_paint`, run after the panel received this frame's input and before it is laid
    /// out and painted (immediate canvases; the C++ `beforePaint`).
    pub fn draw_with(&mut self, id: &str, mut size: Vec2, before_paint: impl FnOnce(&UiHost)) {
        let avail = gui::content_region_avail();
        if size.x <= 0.0 {
            size.x = avail.x;
        }
        if size.y <= 0.0 {
            size.y = avail.y;
        }
        size.x = size.x.max(1.0);
        size.y = size.y.max(1.0);
        let raw_origin = gui::cursor_screen_pos();
        let pr = gui::pixel_ratio();
        let origin = Vec2::new((raw_origin.x * pr.x).round() / pr.x, (raw_origin.y * pr.y).round() / pr.y);
        self.origin = origin;
        self.follow_look();
        let p = self.panel.inner().clone();
        p.set_render_scale(gui::pixel_ratio().x);
        let scale = p.scale.get();
        let logical = Vec2::new(size.x / scale, size.y / scale);
        if logical.x != p.size().x || logical.y != p.size().y {
            p.set_size(logical.x, logical.y);
        }
        let play = play_mode();
        if p.root().has_class("play-mode") != play {
            p.root().enable_class("play-mode", play);
        }
        // The panel is one item: it owns mouse input inside its rectangle.
        let item = gui::item(&format!("{id}#{:p}", self as *const UiHost), origin, size);
        let (mut active, mut hovered) = (item.active, item.hovered);
        let io = gui::io();
        let dm = Vec2::new((io.mouse_pos.x - origin.x) / scale, (io.mouse_pos.y - origin.y) / scale);
        // Drags that start on toolkit elements (rows, tiles) carry a payload other panels understand.
        if item.activated && gui::is_mouse_clicked(0) {
            self.drag = None;
            if let (Some(pe), Some(src)) = (p.pick(dm), self.drag_source.as_ref()) {
                self.drag = src(pe);
            }
        }
        if active
            && gui::is_mouse_dragging(0, None)
            && let Some(d) = &self.drag
        {
            gui::set_drag_payload(d.clone());
            self.drag_own = true;
        }
        if self.drag_own && gui::drag_payload().is_none() {
            self.drag_own = false;
            self.drag = None;
        }
        // Payloads over the panel: DragUpdated while hovering, DragPerform on release.
        if let Some(pl) = gui::drag_payload() {
            let m = io.mouse_pos;
            let inside = m.x >= origin.x && m.y >= origin.y && m.x < origin.x + size.x && m.y < origin.y + size.y;
            let mut topmost = hovered || (self.drag_own && inside);
            if !topmost && inside && !gui::is_any_item_active() {
                topmost = gui::is_window_hovered();
            }
            if inside
                && topmost
                && let Some(target) = p.pick(dm)
            {
                let value = payload_json(&pl);
                if !value.is_null() {
                    let ty = if gui::is_drag_dropped() { EventType::DragPerform } else { EventType::DragUpdated };
                    let mut e = Event::new(ty);
                    e.position = dm;
                    e.new_value = value;
                    target.send_event(&mut e);
                }
            }
        }
        // Popups may reach outside the panel (toolbar dropdowns, lists near a window's edge): they get a topmost
        // window of their own for input and painting.
        let vs = gui::viewport_size();
        p.popup_area.set(Rect { x: -origin.x / scale, y: -origin.y / scale, w: vs.x / scale, h: vs.y / scale });
        let mut escaping = false;
        let mut popup_rect = Rect::default();
        // How far the popups' shadows reach past them (the popup window paints that much more).
        let mut shadow_margin = 0.0f32;
        let overlay = p.overlay();
        let popup_window = format!("##uitkpopup_{id}{:p}", self as *const UiHost);
        if overlay.child_count() > 0 {
            let first = overlay.child_at(0).handle();
            if first != self.overlay_first {
                self.overlay_first = first;
                self.overlay_frames = 0;
            }
            let mut any = false;
            for layer in overlay.children() {
                for c in layer.children() {
                    let r = c.world_bound();
                    let s = c.style();
                    if s.shadow_color.a > 0.0 {
                        let [dx, dy, blur, spread] = s.shadow;
                        shadow_margin = shadow_margin.max(dx.abs().max(dy.abs()) + blur + spread);
                    }
                    if !any {
                        popup_rect = r;
                        any = true;
                        continue;
                    }
                    let (x0, y0) = (popup_rect.x.min(r.x), popup_rect.y.min(r.y));
                    popup_rect = Rect {
                        x: x0,
                        y: y0,
                        w: popup_rect.right().max(r.right()) - x0,
                        h: popup_rect.bottom().max(r.bottom()) - y0,
                    };
                }
            }
            let ps = p.size();
            escaping = any
                && (popup_rect.x < 0.0
                    || popup_rect.y < 0.0
                    || popup_rect.right() > ps.x + 0.5
                    || popup_rect.bottom() > ps.y + 0.5);
            if escaping {
                let a = Vec2::new(origin.x + popup_rect.x * scale, origin.y + popup_rect.y * scale);
                let sz = Vec2::new(popup_rect.w * scale, popup_rect.h * scale);
                let m = (shadow_margin * scale).ceil();
                gui::set_next_window_pos(a - Vec2::new(m, m));
                gui::set_next_window_size(sz + Vec2::new(m * 2.0, m * 2.0));
                gui::begin(&popup_window, gui::flags::TOPMOST | gui::flags::NO_FOCUS_ON_APPEARING);
                let pi = gui::item("##hit", a, sz);
                gui::end();
                hovered = hovered || pi.hovered;
                active = active || pi.active;
            }
            // A click outside the panel and its popups closes them (not the click that opened them); Escape too.
            let click_outside = !hovered && !active && (gui::is_mouse_clicked(0) || gui::is_mouse_clicked(1));
            if self.overlay_frames > 0 && (click_outside || gui::is_key_pressed(gui::key::ESCAPE, false)) {
                uitk::close_menus(&p);
            }
            self.overlay_frames += 1;
        } else {
            self.overlay_frames = 0;
            self.overlay_first = 0;
        }
        // Pick mode (UI Toolkit Debugger): clicks select elements instead of reaching the panel.
        if pick_mode() && hovered {
            if gui::is_mouse_clicked(0) {
                let e = p.pick(dm);
                set_pick_mode(false);
                if let (Some(e), Some(f)) = (e, ON_PICK.with(|c| c.borrow().clone())) {
                    f(&p, e);
                }
            }
        } else {
            self.input(origin, hovered, active);
        }
        // Immediate-mode containers rebuild before layout. They are found again only when the hierarchy changed
        // (handles: a container removed by another one's build is skipped).
        if self.imm_version != p.structure_version() || self.imm_version == u64::MAX {
            self.imm_handles.clear();
            let handles = &mut self.imm_handles;
            p.root().visit(&mut |e: Element| {
                if e.is::<ImmediateGui>() {
                    handles.push(e.handle());
                }
            });
            self.imm_version = p.structure_version();
        }
        let mut builds: Vec<(Element, Rc<dyn Fn(Element)>)> = Vec::new();
        for &h in &self.imm_handles {
            let Some(e) = Element::from_handle(h) else { continue };
            if !e.panel().is_some_and(|ep| Rc::ptr_eq(&ep, &p)) {
                continue;
            }
            let Some(g) = e.downcast::<ImmediateGui>() else { continue };
            let Some(b) = g.kind().build.borrow().clone() else { continue };
            let mut shown = true;
            let mut a = Some(e);
            while let Some(x) = a {
                if x.style().display_none {
                    shown = false;
                    break;
                }
                a = x.parent();
            }
            if shown {
                builds.push((e, b));
            }
        }
        for (e, b) in builds {
            if e.is_alive() {
                b(e);
            }
        }
        before_paint(self);
        {
            let _s = zengine_platform::profiler::Scope::new("UITK.Update");
            p.update(io.delta_time);
        }
        // Repaint when something marked the panel dirty (input that changes the picture does) or when it draws live
        // content; otherwise last frame's vertices are reused.
        if p.needs_repaint() || p.has_live_content() || !self.batches_valid {
            let _s = zengine_platform::profiler::Scope::new("UITK.Paint");
            self.list.clear();
            p.paint_root(&mut self.list);
            build_batches(&self.list, origin, &mut self.batches);
            self.batch_origin = origin;
            self.batches_valid = true;
        } else if origin.x != self.batch_origin.x || origin.y != self.batch_origin.y {
            build_batches(&self.list, origin, &mut self.batches);
            self.batch_origin = origin;
        }
        // Toolkit content never paints outside its panel (escaping popups go to their own window).
        gui::push_clip_rect(origin, Vec2::new(origin.x + size.x, origin.y + size.y));
        submit_batches(&self.batches);
        let popup = overlay.child_count() > 0;
        if popup && !escaping {
            self.overlay_list.clear();
            p.paint_overlay(&mut self.overlay_list);
            build_batches(&self.overlay_list, origin, &mut self.overlay_batches);
            submit_batches(&self.overlay_batches);
        }
        gui::pop_clip_rect();
        if popup && escaping {
            let a = Vec2::new(origin.x + popup_rect.x * scale, origin.y + popup_rect.y * scale);
            let m = (shadow_margin * scale).ceil();
            gui::set_next_window_pos(a - Vec2::new(m, m));
            gui::set_next_window_size(Vec2::new(popup_rect.w * scale + m * 2.0, popup_rect.h * scale + m * 2.0));
            gui::begin(&popup_window, gui::flags::TOPMOST | gui::flags::NO_FOCUS_ON_APPEARING);
            self.overlay_list.clear();
            p.paint_overlay(&mut self.overlay_list);
            build_batches(&self.overlay_list, origin, &mut self.overlay_batches);
            submit_batches(&self.overlay_batches);
            gui::end();
        }
        self.draw_debug_overlay(origin, hovered);
        gui::set_cursor_screen_pos(Vec2::new(origin.x, origin.y + size.y));
    }

    fn input(&mut self, origin: Vec2, hovered: bool, active: bool) {
        let p = self.panel.inner().clone();
        let io = gui::io();
        let s = p.scale.get();
        let m = Vec2::new((io.mouse_pos.x - origin.x) / s, (io.mouse_pos.y - origin.y) / s);
        let mods = (if io.key_shift { uitk::modifiers::SHIFT } else { 0 })
            | (if io.key_ctrl { uitk::modifiers::CTRL } else { 0 })
            | (if io.key_alt { uitk::modifiers::ALT } else { 0 });
        let captured = p.pointer_capture().is_some();
        if (hovered || active || captured)
            && (io.mouse_pos.x != self.last_mouse.x || io.mouse_pos.y != self.last_mouse.y)
        {
            p.pointer_move(m, mods);
        }
        self.last_mouse = io.mouse_pos;
        if !hovered && !active && !captured && self.was_hovered {
            p.pointer_left_panel();
        }
        self.was_hovered = hovered;
        for b in 0..3 {
            if gui::is_mouse_clicked(b) && hovered {
                p.pointer_down(m, b, io.mouse_clicked_count[b as usize].max(1), mods);
                self.focused = true;
            } else if gui::is_mouse_clicked(b) && !hovered {
                if self.focused {
                    p.set_focus(None);
                }
                self.focused = false;
            }
            if gui::is_mouse_released(b) && (hovered || active || captured || p.pointer_capture().is_some()) {
                p.pointer_up(m, b, mods);
            }
        }
        if hovered && (io.mouse_wheel != 0.0 || io.mouse_wheel_h != 0.0) {
            p.wheel(m, Vec2::new(-io.mouse_wheel_h, -io.mouse_wheel), mods);
        }
        // An element focused from code (e.g. a search box) takes the keyboard while its window is focused.
        let window_focused = gui::is_window_focused();
        if !self.focused && p.focused().is_some() && window_focused {
            self.focused = true;
        }
        if self.focused && p.focused().is_some() && window_focused {
            for &k in KEYS {
                let key = Key::from_vk(k);
                if gui::is_key_pressed(k, true) {
                    p.key_down(key, mods);
                }
                if gui::is_key_released(k) {
                    p.key_up(key, mods);
                }
            }
            if p.wants_text_input() {
                let chars = gui::with_io(|io| {
                    io.want_text_input = true;
                    std::mem::take(&mut io.input_chars)
                });
                for c in chars {
                    p.text_input(c);
                }
            }
        }
        if hovered || captured {
            use uitk::Cursor as C;
            let cur = match p.current_cursor() {
                C::Text => Some(gui::Cursor::Text),
                C::ResizeHorizontal => Some(gui::Cursor::ResizeEW),
                C::ResizeVertical => Some(gui::Cursor::ResizeNS),
                C::Link => Some(gui::Cursor::Hand),
                C::Move => Some(gui::Cursor::ResizeAll),
                C::NotAllowed => Some(gui::Cursor::NotAllowed),
                C::ResizeUpLeft => Some(gui::Cursor::ResizeNWSE),
                C::ResizeUpRight => Some(gui::Cursor::ResizeNESW),
                _ => None,
            };
            if let Some(c) = cur {
                gui::set_mouse_cursor(c);
            }
            let tip = p.active_tooltip();
            if !tip.is_empty() && hovered {
                show_tooltip(&tip);
            }
        }
    }

    fn draw_debug_overlay(&self, origin: Vec2, hovered: bool) {
        let p = self.panel.inner();
        let s = p.scale.get();
        let mut any = false;
        let mut boxed = |e: Element, fill: gui::Col32, line: gui::Col32| {
            if !any {
                gui::begin_foreground();
                any = true;
            }
            let r = e.world_bound();
            let a = Vec2::new(origin.x + r.x * s, origin.y + r.y * s);
            let b = Vec2::new(origin.x + r.right() * s, origin.y + r.bottom() * s);
            gui::add_rect_filled(a, b, fill);
            gui::add_rect(a, b, line, 1.0);
            let c = e.content_rect();
            let ca = Vec2::new(a.x + c.x * s, a.y + c.y * s);
            let cb = Vec2::new(ca.x + c.w * s, ca.y + c.h * s);
            if c.w < r.w || c.h < r.h {
                gui::add_rect(ca, cb, gui::rgba(110, 220, 120, 200), 1.0);
            }
        };
        if pick_mode() && hovered {
            let m = gui::mouse_pos();
            if let Some(e) = p.pick(Vec2::new((m.x - origin.x) / s, (m.y - origin.y) / s)) {
                boxed(e, gui::rgba(80, 150, 255, 50), gui::rgba(80, 150, 255, 255));
                let name = e.name();
                show_tooltip(&format!("{}{}{}", e.type_name(), if name.is_empty() { "" } else { " #" }, name));
            }
        }
        let h = highlight();
        if h != 0
            && let Some(e) = Element::from_handle(h)
            && e.panel().is_some_and(|ep| Rc::ptr_eq(&ep, p))
        {
            boxed(e, gui::rgba(255, 170, 60, 45), gui::rgba(255, 170, 60, 255));
        }
        if any {
            gui::end_foreground();
        }
    }
}

/// The keys forwarded to a focused panel.
const KEYS: &[i32] = &[
    gui::key::TAB,
    gui::key::LEFT,
    gui::key::RIGHT,
    gui::key::UP,
    gui::key::DOWN,
    gui::key::HOME,
    gui::key::END,
    gui::key::PAGE_UP,
    gui::key::PAGE_DOWN,
    gui::key::BACKSPACE,
    gui::key::DELETE,
    gui::key::ENTER,
    gui::key::ESCAPE,
    gui::key::SPACE,
    gui::key::F1 + 1,
    gui::key::LEFT_BRACKET,
    gui::key::RIGHT_BRACKET,
    0x41,
    0x42,
    0x43,
    0x44,
    0x45,
    0x46,
    0x47,
    0x48,
    0x49,
    0x4A,
    0x4B,
    0x4C,
    0x4D,
    0x4E,
    0x4F,
    0x50,
    0x51,
    0x52,
    0x53,
    0x54,
    0x55,
    0x56,
    0x57,
    0x58,
    0x59,
    0x5A,
];

/// A drag payload as the JSON toolkit elements receive in DragUpdated / DragPerform.
pub fn payload_json(p: &gui::Payload) -> Json {
    match p.ty.as_str() {
        "ZENGINE_ASSET" => serde_json::json!({"type": "asset", "path": p.text()}),
        "ZENGINE_GO" => match p.object_id() {
            Some(id) => serde_json::json!({"type": "gameObject", "id": id as ObjectId}),
            None => Json::Null,
        },
        "SG_PROPERTY" => serde_json::json!({"type": "sgProperty", "name": p.text()}),
        _ => Json::Null,
    }
}

/// The panel's draw list converted to window-layer vertices at `origin`, one batch per draw command.
fn build_batches(list: &DrawList, origin: Vec2, out: &mut Vec<EmitBatch>) {
    let mut n = 0;
    for c in &list.commands {
        if c.index_count == 0 {
            continue;
        }
        if n == out.len() {
            out.push(EmitBatch {
                clip_min: Vec2::default(),
                clip_max: Vec2::default(),
                texture: None,
                vertices: Vec::new(),
            });
        }
        let b = &mut out[n];
        n += 1;
        b.clip_min = Vec2::new(origin.x + c.clip.x, origin.y + c.clip.y);
        b.clip_max = Vec2::new(origin.x + c.clip.right(), origin.y + c.clip.bottom());
        b.texture = c.texture.clone();
        b.vertices.clear();
        b.vertices.reserve(c.index_count as usize);
        for i in c.first_index..c.first_index + c.index_count {
            let dv = &list.vertices[list.indices[i as usize] as usize];
            b.vertices.push(gui::Vertex {
                x: origin.x + dv.x,
                y: origin.y + dv.y,
                u: dv.u,
                v: dv.v,
                col: gui::from_color(Color::rgba(dv.r, dv.g, dv.b, dv.a)),
            });
        }
    }
    out.truncate(n);
}

fn submit_batches(batches: &[EmitBatch]) {
    for b in batches {
        gui::push_clip_rect(b.clip_min, b.clip_max);
        // Render targets shown in the panel (looked up every frame: the view may change).
        let view = b.texture.as_ref().and_then(external_view);
        if view.is_some() {
            gui::add_triangles(&b.vertices, None, view.as_ref());
        } else {
            gui::add_triangles(&b.vertices, b.texture.as_ref(), None);
        }
        gui::pop_clip_rect();
    }
}

// ------------------------------------------------------------------ tooltips

/// Tooltips of all panels, shown by [`draw_tooltip_layer`] above everything. May be called by any code during the
/// frame.
pub fn show_tooltip(text: &str) {
    if text.is_empty() {
        return;
    }
    let frame = gui::frame_count();
    TIP.with(|t| {
        let mut t = t.borrow_mut();
        t.text = text.to_string();
        t.frame = frame;
    });
}

pub fn show_drag_label(text: &str) {
    TIP.with(|t| t.borrow_mut().drag = text.to_string());
}

/// The tooltip layer: a small panel in a topmost window at the mouse; a tooltip appears after the pointer rests on
/// the same element for a moment, a drag label at once. Call once per frame after the windows.
pub fn draw_tooltip_layer() {
    let frame = gui::frame_count();
    let io = gui::io();
    let text = TIP.with(|t| {
        let mut t = t.borrow_mut();
        let fresh = t.frame >= frame - 1;
        let mut drag = std::mem::take(&mut t.drag);
        if drag.is_empty()
            && let Some(p) = gui::drag_payload()
        {
            drag = p.label;
        }
        if !fresh {
            t.text.clear();
            t.shown.clear();
            t.hover_time = 0.0;
        }
        if fresh && t.text != t.shown {
            t.shown = t.text.clone();
            t.hover_time = 0.0;
        }
        if fresh {
            t.hover_time += io.delta_time;
        }
        if gui::is_mouse_down(0) && drag.is_empty() {
            t.hover_time = 0.0;
        }
        if !drag.is_empty() {
            drag
        } else if fresh && t.hover_time > 0.45 {
            t.shown.clone()
        } else {
            String::new()
        }
    });
    if text.is_empty() {
        return;
    }
    let mut slot = TIP_HOST.with(|h| h.borrow_mut().0.take());
    let (host, label) = slot.get_or_insert_with(|| {
        let host = UiHost::new("Tooltips");
        host.root().set_inline_style("background-color: rgba(0, 0, 0, 0); align-items: flex-start");
        let label = host.root().add(Label::new(""));
        label.set_inline_style(
            "background-color: var(--bg-popup); border-width: 1px; border-color: var(--line-strong); border-radius: var(--radius); \
             padding: 3px 8px; color: var(--text-strong); white-space: nowrap; align-self: flex-start; flex-grow: 0",
        );
        (host, label)
    });
    if label.text() != text {
        label.set_text(&text);
    }
    let r = label.layout();
    let s = host.panel().scale.get();
    let size = Vec2::new((r.w * s).max(20.0) + 2.0, (r.h * s).max(18.0) + 2.0);
    let vs = gui::viewport_size();
    let mut at = Vec2::new(io.mouse_pos.x + 14.0, io.mouse_pos.y + 20.0);
    at.x = at.x.min(vs.x - size.x - 4.0);
    if at.y + size.y > vs.y {
        at.y = io.mouse_pos.y - size.y - 6.0;
    }
    gui::set_next_window_pos(at);
    gui::set_next_window_size(Vec2::new(440.0, size.y));
    gui::begin("##uitktooltips", gui::flags::NO_INPUTS | gui::flags::TOPMOST);
    host.draw("tips", Vec2::new(440.0, size.y));
    gui::end();
    TIP_HOST.with(|h| h.borrow_mut().0 = slot);
}

/// Screen position of a panel-space point of an element's panel hosted at `host_origin`.
pub fn to_screen(host: &UiHost, p: Vec2) -> Vec2 {
    let s = host.panel().scale.get();
    Vec2::new(host.origin().x + p.x * s, host.origin().y + p.y * s)
}
