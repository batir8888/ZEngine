//! Scene view overlays on UI Toolkit (C++ `OverlaysUITK.cpp`): the contents of the built-in overlays (Tools, View
//! Options, Snapping, Camera, Statistics) and the overlay frames — elements of the Scene view canvas' panel with a
//! header (collapse arrow, title; dragging moves the overlay, dropped near a corner it docks there; right-click
//! opens the dock menu) over the content (a built-in overlay's form, or a script `[Overlay]`'s OnGUI as UI Toolkit
//! elements). The overlay list and its persistence are in `overlays`.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashSet};
use std::rc::Rc;

use zengine_math::{Color, Vec2};
use zengine_ui::uitk::{Element, EventType, Handle, Label, Painter, PickingMode, Rect, StyleSheet, VisualElement};
use serde_json::json;

use crate::app::{EditorApp, Tool, defer};
use crate::form::{self, Form};
use crate::icons::{line, tri};
use crate::panels::canvas_uitk::Canvas;
use crate::panels::views_uitk::{DRAW_MODES, save_snap, set_mode_2d};

/// The elements of one overlay.
struct SceneOverlayUi {
    bx: Element,
    content: Element,
    title: Handle<Label>,
    collapsed: Rc<Cell<bool>>,
    /// The content is hidden (collapsed) / the box's placement, as last set on the elements.
    content_hidden: bool,
    placed: Option<(i64, i64)>,
    form: Option<Form<EditorApp>>,
}

/// The overlay being dragged by its header (shared with the header's event callbacks).
#[derive(Default)]
struct Drag {
    id: String,
    offset: Vec2,
    dragging: bool,
}

#[derive(Default)]
pub struct State {
    ui: BTreeMap<String, SceneOverlayUi>,
    layer: Option<Element>,
    drag: Rc<RefCell<Drag>>,
}

const OVERLAY_USS: &str = r#"
.ov { flex-grow: 1; background-color: rgba(0, 0, 0, 0); padding: 1px 0; }
.ov .unity-button { min-height: 18px; margin: 1px 0; }
.ov .ov-tool {
    width: 28px; height: 28px; min-height: 0; margin: 1px 0 0 0; padding: 0; border-width: 0; border-radius: 3px;
    background-color: rgba(0, 0, 0, 0); color: #C4C4C4; font-size: 10.5px;
}
.ov .ov-tool:hover { background-color: #464646; }
.ov .ov-tool--on, .ov .ov-tool--on:hover { background-color: #46607C; color: #FFFFFF; }
.ov .unity-base-field { margin: 1px 0; }
.ov .unity-base-field__label { width: 70px; min-width: 40px; }
.ov .unity-toggle .unity-toggle__input { flex-grow: 0; }
.ov-stat { flex-direction: row; }
.ov-stat .unity-label { padding: 0; white-space: nowrap; }
.ov-stat__label { width: 80px; color: #A8A8A8; }
.ov-note { color: #8A8A8A; padding: 0; white-space: normal; font-size: 11.5px; }
"#;

const OVERLAY_FRAME_USS: &str = r#"
.scene-ovs { position: absolute; left: 0; top: 0; right: 0; bottom: 0; }
.scene-ov { position: absolute; background-color: rgba(42, 42, 42, 0.95); border-width: 1px; border-color: #191919; border-radius: 4px; padding: 2px 6px 4px 6px; min-width: 70px; }
.scene-ov__head { flex-direction: row; align-items: center; min-height: 20px; cursor: move-arrow; }
.scene-ov__arrow { width: 14px; height: 14px; flex-shrink: 0; margin-right: 4px; }
.scene-ov__title { white-space: nowrap; -unity-font-style: bold; padding: 0; }
.scene-ov--toolbar { padding: 0 2px 2px 2px; min-width: 0; }
.scene-ov--toolbar > .scene-ov__head { min-height: 0; height: 8px; }
.scene-ov--toolbar .scene-ov__arrow, .scene-ov--toolbar .scene-ov__title { display: none; }
.scene-ov__content { flex-shrink: 0; }
"#;

thread_local! {
    static SHEET: Rc<StyleSheet> = StyleSheet::parse(OVERLAY_USS, "builtin:overlays.uss");
    static FRAME_SHEET: Rc<StyleSheet> = StyleSheet::parse(OVERLAY_FRAME_USS, "builtin:scene-overlays.uss");
}

/// An arrow from `a` to `b` with a filled head.
fn arrow_line(p: &mut Painter, a: Vec2, b: Vec2, c: Color) {
    let d = Vec2::new(b.x - a.x, b.y - a.y);
    let len = (d.x * d.x + d.y * d.y).sqrt();
    if len <= 0.0 {
        return;
    }
    let d = Vec2::new(d.x / len, d.y / len);
    let n = Vec2::new(-d.y, d.x);
    let base = Vec2::new(b.x - d.x * 3.5, b.y - d.y * 3.5);
    line(p, a, base, c, 1.0);
    tri(p, b, Vec2::new(base.x + n.x * 2.8, base.y + n.y * 2.8), Vec2::new(base.x - n.x * 2.8, base.y - n.y * 2.8), c);
}

/// Unity-style icons of the transform tools (28 x 28 buttons).
fn tool_glyph(p: &mut Painter, r: Rect, c: Color, t: Tool) {
    let (cx, cy) = (r.w * 0.5, r.h * 0.5);
    let v = Vec2::new;
    match t {
        Tool::Hand => {
            let (fx, top) = ([-4.5f32, -1.5, 1.5, 4.5], [-4.0f32, -7.0, -7.0, -5.0]);
            for i in 0..4 {
                line(p, v(cx + fx[i], cy + top[i]), v(cx + fx[i], cy + 1.0), c, 2.0);
            }
            p.fill_rect(Rect::new(cx - 5.5, cy - 1.0, 11.5, 7.5), c, Some(&[2.0, 2.0, 4.0, 4.0]));
            line(p, v(cx - 5.5, cy + 2.0), v(cx - 8.5, cy - 1.5), c, 2.0);
        }
        Tool::Move => {
            arrow_line(p, v(cx, cy), v(cx, cy - 8.0), c);
            arrow_line(p, v(cx, cy), v(cx, cy + 8.0), c);
            arrow_line(p, v(cx, cy), v(cx - 8.0, cy), c);
            arrow_line(p, v(cx, cy), v(cx + 8.0, cy), c);
        }
        Tool::Rotate => {
            p.begin_path();
            p.arc_to(v(cx, cy), 6.5, -60.0, 230.0);
            p.stroke(c, 1.4);
            tri(p, v(cx + 7.0, cy - 9.5), v(cx + 7.5, cy - 2.5), v(cx + 1.5, cy - 5.0), c);
        }
        Tool::Scale => {
            line(p, v(cx - 7.0, cy - 1.0), v(cx - 7.0, cy + 7.6), c, 1.0);
            line(p, v(cx - 7.6, cy + 7.0), v(cx + 1.0, cy + 7.0), c, 1.0);
            line(p, v(cx - 6.0, cy + 6.0), v(cx + 4.0, cy - 4.0), c, 1.0);
            p.fill_rect(Rect::new(cx + 2.5, cy - 7.5, 5.0, 5.0), c, None);
        }
        Tool::Rect => {
            line(p, v(cx - 6.0, cy - 5.0), v(cx + 6.0, cy - 5.0), c, 1.0);
            line(p, v(cx - 6.0, cy + 5.0), v(cx + 6.0, cy + 5.0), c, 1.0);
            line(p, v(cx - 6.0, cy - 5.0), v(cx - 6.0, cy + 5.0), c, 1.0);
            line(p, v(cx + 6.0, cy - 5.0), v(cx + 6.0, cy + 5.0), c, 1.0);
            for i in 0..4 {
                let x = cx + if i & 1 != 0 { 6.0 } else { -6.0 } - 1.75;
                let y = cy + if i & 2 != 0 { 5.0 } else { -5.0 } - 1.75;
                p.fill_rect(Rect::new(x, y, 3.5, 3.5), c, None);
            }
        }
        Tool::Transform => {
            p.begin_path();
            p.arc_to(v(cx, cy), 5.0, 0.0, 360.0);
            p.stroke(c, 1.2);
            arrow_line(p, v(cx, cy - 4.0), v(cx, cy - 9.0), c);
            arrow_line(p, v(cx + 4.0, cy), v(cx + 9.0, cy), c);
            p.fill_rect(Rect::new(cx - 9.0, cy + 5.5, 3.5, 3.5), c, None);
            line(p, v(cx - 6.5, cy + 6.5), v(cx - 3.5, cy + 3.5), c, 1.0);
        }
        Tool::Custom => {}
    }
}

/// Initials of a custom tool's name (its button text; the name is the tooltip).
fn initials(name: &str) -> String {
    let mut s = String::new();
    for (i, ch) in name.chars().enumerate() {
        if s.chars().count() >= 2 {
            break;
        }
        if ch.is_ascii_uppercase() || (i == 0 && ch.is_ascii_alphanumeric()) {
            s.push(ch);
        }
    }
    s
}

impl EditorApp {
    /// The natural content size of a built-in overlay (0: script overlays size themselves).
    pub fn overlay_content_size(&self, id: &str) -> Vec2 {
        const ROW: f32 = 20.0; // an 18 px field or button and its margins
        match id {
            "tools" => {
                let custom = self
                    .editor_scripting
                    .custom_tools
                    .iter()
                    .filter(|t| self.custom_tool_available(&t.type_name))
                    .count();
                Vec2::new(28.0, (6 + custom) as f32 * 29.0 + 1.0)
            }
            "view" => Vec2::new(180.0, 4.0 * ROW + 2.0),
            "snapping" => Vec2::new(220.0, 6.0 * ROW + 40.0),
            "camera" => Vec2::new(230.0, 4.0 * ROW + 2.0),
            "stats" => Vec2::new(220.0, 5.0 * 16.0 + 4.0),
            _ => Vec2::default(),
        }
    }

    /// The content of a built-in overlay.
    pub fn build_overlay_ui(&mut self, f: &mut Form<EditorApp>, id: &str) {
        SHEET.with(|s| f.root().add_style_sheet(s.clone()));
        f.begin_box("ov");
        match id {
            "tools" => {
                let tool = |f: &mut Form<EditorApp>, tip: &str, t: Tool| {
                    let b = f.btn("", move |a| a.tool = t, "ov-tool");
                    b.set_tooltip(tip);
                    let e = b.el();
                    b.set_generate_visual_content(move |p, r| tool_glyph(p, r, e.style().color, t));
                    f.on_sync(move |a| {
                        let on = a.tool == t;
                        if b.has_class("ov-tool--on") != on {
                            b.enable_class("ov-tool--on", on);
                        }
                    });
                };
                tool(f, "View Tool (Q)", Tool::Hand);
                tool(f, "Move Tool (W)", Tool::Move);
                tool(f, "Rotate Tool (E)", Tool::Rotate);
                tool(f, "Scale Tool (R)", Tool::Scale);
                tool(f, "Rect Tool (T)", Tool::Rect);
                tool(f, "Transform Tool (Y)", Tool::Transform);
                f.rebuilding(
                    |a| {
                        let tools = &a.editor_scripting.custom_tools;
                        tools
                            .iter()
                            .filter(|t| a.custom_tool_available(&t.type_name))
                            .map(|t| t.type_name.clone() + "\n")
                            .collect()
                    },
                    |b, a| {
                        let tools: Vec<_> = a
                            .editor_scripting
                            .custom_tools
                            .iter()
                            .filter(|t| a.custom_tool_available(&t.type_name))
                            .cloned()
                            .collect();
                        for ct in tools {
                            let ty = ct.type_name.clone();
                            let ty2 = ty.clone();
                            let btn = b.btn(&initials(&ct.name), move |a| a.set_custom_tool(&ty), "ov-tool");
                            btn.set_tooltip(&ct.name);
                            b.on_sync(move |a| {
                                let on = a.tool == Tool::Custom && a.custom_tool == ty2;
                                if btn.has_class("ov-tool--on") != on {
                                    btn.enable_class("ov-tool--on", on);
                                }
                            });
                        }
                    },
                    "",
                );
            }
            "view" => {
                f.choice(
                    "",
                    |_| DRAW_MODES.iter().map(|s| s.to_string()).collect(),
                    |a| a.draw_mode.clamp(0, 8),
                    |a, m| a.draw_mode = m,
                );
                f.bool_at("", |a| &mut a.show_grid).set_text("Grid");
                f.bool_at("", |a| &mut a.show_gizmos).set_text("Gizmos");
                f.bool("", |a| a.cam.mode_2d, set_mode_2d).set_text("2D");
            }
            "snapping" => {
                f.bool_at_with("", |a| &mut a.snap.grid, save_snap).set_text("Grid snapping");
                f.float_at_with("Grid size", |a| &mut a.snap.grid_size, 0.01, 100.0, save_snap);
                f.text("Increments (hold Ctrl)", "ov-note");
                f.float_at_with("Move", |a| &mut a.snap.move_, 0.01, 100.0, save_snap);
                f.float_at_with("Rotate", |a| &mut a.snap.rotate, 0.1, 180.0, save_snap);
                f.float_at_with("Scale", |a| &mut a.snap.scale, 0.01, 10.0, save_snap);
                f.text("V + drag: vertex snapping; Ctrl+Shift + drag the centre: surface snapping", "ov-note");
            }
            "camera" => {
                f.range_at("Speed", |a| &mut a.overlays.cam_speed, 0.5, 50.0);
                f.range_at("FOV", |a| &mut a.cam.fov, 20.0, 110.0);
                let ortho = f.bool_at("", |a| &mut a.cam.ortho);
                ortho.set_text("Orthographic");
                f.show_if(ortho, |a| !a.cam.mode_2d);
                f.btn("Frame Selected", |a| a.focus_selection(), "");
            }
            "stats" => {
                let row = |f: &mut Form<EditorApp>, label: &str, value: Box<dyn FnMut(&mut EditorApp) -> String>| {
                    f.begin_row("ov-stat");
                    f.text(label, "ov-stat__label");
                    f.dyn_text(value, "");
                    f.end();
                };
                let rs = |a: &EditorApp| a.renderer.as_ref().map(|r| *r.stats()).unwrap_or_default();
                row(f, "Draw calls", Box::new(move |a| rs(a).draw_calls.to_string()));
                row(f, "Triangles", Box::new(move |a| rs(a).triangles.to_string()));
                row(
                    f,
                    "Objects",
                    Box::new(move |a| {
                        let s = rs(a);
                        format!("{} (culled {})", s.objects, s.culled)
                    }),
                );
                row(f, "Lights", Box::new(move |a| rs(a).lights.to_string()));
                row(f, "Frame", Box::new(|a| format!("{:.1} ms", 1000.0 / a.fps_smooth.max(1.0))));
            }
            _ => {}
        }
        f.end();
    }

    /// Creates the elements of one overlay in the overlay layer.
    fn create_overlay_ui(&mut self, layer: Element, idx: usize) -> SceneOverlayUi {
        let o = self.overlays.overlays[idx].clone();
        let bx = VisualElement::new();
        bx.add_class("scene-ov");
        let bx_el = bx.el();
        let head = bx.add(VisualElement::new()).el();
        head.add_class("scene-ov__head");
        if o.id == "tools" {
            // Toolbar-style overlay (Unity's Tools strip): a grip instead of the title.
            bx.add_class("scene-ov--toolbar");
            head.set_generate_visual_content(|p, r| {
                for i in -1..=1 {
                    p.fill_rect(
                        Rect::new(r.w * 0.5 + i as f32 * 4.0 - 1.0, r.h * 0.5 - 1.0, 2.0, 2.0),
                        Color::rgba(0.55, 0.55, 0.55, 1.0),
                        None,
                    );
                }
            });
        }
        let collapsed = Rc::new(Cell::new(o.collapsed));
        let arrow = head.add(VisualElement::new()).el();
        arrow.add_class("scene-ov__arrow");
        arrow.set_live_content(true); // reads the overlay's collapsed state
        let c2 = collapsed.clone();
        arrow.set_generate_visual_content(move |p, r| {
            p.begin_path();
            if c2.get() {
                p.move_to(Vec2::new(r.w * 0.3, r.h * 0.2));
                p.line_to(Vec2::new(r.w * 0.8, r.h * 0.5));
                p.line_to(Vec2::new(r.w * 0.3, r.h * 0.8));
            } else {
                p.move_to(Vec2::new(r.w * 0.2, r.h * 0.3));
                p.line_to(Vec2::new(r.w * 0.8, r.h * 0.3));
                p.line_to(Vec2::new(r.w * 0.5, r.h * 0.8));
            }
            p.close_path();
            p.fill(Color::rgba(0.8, 0.8, 0.85, 1.0));
        });
        let id = o.id.clone();
        let c3 = collapsed.clone();
        arrow.register_callback(EventType::PointerDown, move |e| {
            if e.button != 0 {
                return;
            }
            c3.set(!c3.get());
            arrow.mark_dirty_repaint();
            let id = id.clone();
            defer(move |a| {
                for ov in a.overlays.overlays.iter_mut().filter(|ov| ov.id == id) {
                    ov.collapsed = !ov.collapsed;
                }
                a.save_overlays();
            });
            e.stop_propagation();
        });
        let title = head.add(Label::new(&o.title));
        title.add_class("scene-ov__title");
        let drag = self.overlays_uitk.drag.clone();
        let id = o.id.clone();
        head.register_callback(EventType::PointerDown, move |e| {
            if e.button == 1 {
                let id = id.clone();
                defer(move |a| {
                    a.open_menu(
                        move |a| {
                            if a.overlay_context_items(&id) {
                                a.save_overlays();
                            }
                        },
                        None,
                    )
                });
                e.stop_propagation();
                return;
            }
            let Some(panel) = head.panel() else { return };
            if e.button != 0 {
                return;
            }
            panel.capture_pointer(head);
            let b = bx_el.layout();
            {
                let mut d = drag.borrow_mut();
                d.id = id.clone();
                d.offset = Vec2::new(e.position.x - b.x, e.position.y - b.y);
            }
            let id = id.clone();
            defer(move |a| {
                for ov in a.overlays.overlays.iter_mut().filter(|ov| ov.id == id) {
                    ov.pos = Vec2::new(b.x, b.y);
                }
            });
            e.stop_propagation();
        });
        let drag = self.overlays_uitk.drag.clone();
        let id = o.id.clone();
        head.register_callback(EventType::PointerMove, move |e| {
            let captured = head.panel().is_some_and(|p| p.pointer_capture() == Some(head));
            let pos = {
                let mut d = drag.borrow_mut();
                if d.id != id || !captured {
                    return;
                }
                d.dragging = true;
                Vec2::new(e.position.x - d.offset.x, e.position.y - d.offset.y)
            };
            let id = id.clone();
            defer(move |a| {
                for ov in a.overlays.overlays.iter_mut().filter(|ov| ov.id == id) {
                    ov.dock = 0;
                    ov.pos = pos;
                }
                a.overlays.overlay_dragging = true;
            });
        });
        let drag = self.overlays_uitk.drag.clone();
        let id = o.id.clone();
        head.register_callback(EventType::PointerUp, move |_| {
            if let Some(p) = head.panel() {
                p.release_pointer(head);
            }
            {
                let mut d = drag.borrow_mut();
                if d.id != id {
                    return;
                }
                d.id.clear();
                if !d.dragging {
                    return;
                }
                d.dragging = false;
            }
            // Dropped near a corner: dock there.
            let v = bx_el.parent().map(|l| l.layout()).unwrap_or_default();
            let b = bx_el.layout();
            let id = id.clone();
            defer(move |a| {
                a.overlays.overlay_dragging = false;
                for ov in a.overlays.overlays.iter_mut().filter(|ov| ov.id == id) {
                    let (right, bottom) = (v.w - (ov.pos.x + b.w), v.h - (ov.pos.y + b.h));
                    const SNAP: f32 = 40.0;
                    if ov.pos.x < SNAP && ov.pos.y < SNAP {
                        ov.dock = 1;
                    } else if right < SNAP && ov.pos.y < SNAP {
                        ov.dock = 2;
                    } else if ov.pos.x < SNAP && bottom < SNAP {
                        ov.dock = 3;
                    } else if right < SNAP && bottom < SNAP {
                        ov.dock = 4;
                    }
                }
                a.save_overlays();
            });
        });
        let content = bx.add(VisualElement::new()).el();
        content.add_class("scene-ov__content");
        let mut form = Form::new(content);
        if o.custom {
            bx.set_style("width", "220px"); // script content fills the width
            let ty = o.type_name.clone();
            form.imgui(move |a: &mut EditorApp| {
                a.begin_script_gui_pass();
                a.engine.scripts().call(&json!({"cmd": "overlayGUI", "type": ty}));
                a.end_script_gui_pass();
            });
        } else {
            self.build_overlay_ui(&mut form, &o.id);
        }
        layer.add(bx);
        SceneOverlayUi { bx: bx_el, content, title, collapsed, content_hidden: false, placed: None, form: Some(form) }
    }

    /// The overlays as elements over the Scene view canvas (created, synced and placed every frame; C++
    /// `UpdateSceneOverlaysUITK`). True while an overlay is dragged.
    pub fn update_scene_overlays_uitk(&mut self, view: &mut Canvas) -> bool {
        self.ensure_overlays();
        let (Some(root), Some(panel)) = (view.root(), view.panel().cloned()) else { return false };
        let alive =
            self.overlays_uitk.layer.is_some_and(|l| l.is_alive() && l.panel().is_some_and(|p| Rc::ptr_eq(&p, &panel)));
        if !alive {
            let layer = VisualElement::new();
            layer.add_class("scene-ovs");
            layer.set_picking_mode(PickingMode::Ignore);
            FRAME_SHEET.with(|s| layer.add_style_sheet(s.clone()));
            layer.add_style_sheet(form::form_sheet());
            self.overlays_uitk.layer = Some(root.add(layer).el());
            self.overlays_uitk.ui.clear();
        }
        let layer = self.overlays_uitk.layer.expect("overlay layer");
        let s = panel.scale.get();
        let vs = Vec2::new(view.size().x / s, view.size().y / s);
        let mut stack_y = [0.0f32; 5];
        const MARGIN: f32 = 8.0;
        const SPACING: f32 = 6.0;
        let mut live = HashSet::new();
        let mut ui = std::mem::take(&mut self.overlays_uitk.ui);
        for idx in 0..self.overlays.overlays.len() {
            let o = self.overlays.overlays[idx].clone();
            if !o.visible || (o.custom && !o.available) {
                continue;
            }
            live.insert(o.id.clone());
            if !ui.contains_key(&o.id) {
                let made = self.create_overlay_ui(layer, idx);
                ui.insert(o.id.clone(), made);
            }
            let u = ui.get_mut(&o.id).expect("overlay ui");
            if u.title.text() != o.title {
                u.title.set_text(&o.title);
            }
            if u.collapsed.get() != o.collapsed {
                u.collapsed.set(o.collapsed);
            }
            if u.content_hidden != o.collapsed {
                u.content_hidden = o.collapsed;
                u.content.set_style("display", if o.collapsed { "none" } else { "" });
            }
            if let Some(f) = u.form.as_mut() {
                // Clicks and edits of the last input, then the values of this frame.
                f.apply(self);
                if !o.collapsed {
                    f.sync(self);
                }
            }
            // Placement from the last layout (corner stacks, or the floating position).
            let b = u.bx.layout();
            let size = Vec2::new(b.w.max(40.0), b.h.max(20.0));
            let mut p = match o.dock {
                1 => {
                    let p = Vec2::new(MARGIN, MARGIN + stack_y[1]);
                    stack_y[1] += size.y + SPACING;
                    p
                }
                2 => {
                    let p = Vec2::new(vs.x - size.x - MARGIN - 90.0, MARGIN + stack_y[2]);
                    stack_y[2] += size.y + SPACING;
                    p
                }
                3 => {
                    let p = Vec2::new(MARGIN, vs.y - size.y - MARGIN - stack_y[3]);
                    stack_y[3] += size.y + SPACING;
                    p
                }
                4 => {
                    let p = Vec2::new(vs.x - size.x - MARGIN, vs.y - size.y - MARGIN - stack_y[4]);
                    stack_y[4] += size.y + SPACING;
                    p
                }
                _ => o.pos,
            };
            p.x = p.x.clamp(0.0, (vs.x - 40.0).max(0.0));
            p.y = p.y.clamp(0.0, (vs.y - 24.0).max(0.0));
            let at = (p.x.round() as i64, p.y.round() as i64);
            if u.placed != Some(at) {
                u.placed = Some(at);
                u.bx.set_style("left", &format!("{}px", at.0));
                u.bx.set_style("top", &format!("{}px", at.1));
            }
            self.overlays.overlays[idx].last_size = size;
        }
        // Hidden or removed overlays go away.
        ui.retain(|id, u| {
            let keep = live.contains(id);
            if !keep {
                let _ = u.bx.remove_from_hierarchy();
            }
            keep
        });
        self.overlays_uitk.ui = ui;
        self.overlays.overlay_dragging
    }
}
