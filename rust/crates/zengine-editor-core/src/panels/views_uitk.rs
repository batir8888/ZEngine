//! The Scene and Game view toolbars on UI Toolkit (C++ `ViewsUITK.cpp`): tool handle rotation and position, grid
//! and snapping, draw mode, 2D, scene lighting / audio / effects, layers (visibility and pick locks), camera
//! settings, gizmos and the overlay menu; Game view sizes (with custom sizes), scale, Maximize On Play, Mute Audio,
//! stats, gizmos and rendering toggles. The views themselves are canvases (`scene_view`); `ToScreen` is
//! [`EditorApp::to_screen`]. Automation: "snap-menu", `"game-size:<name>"`, "game-stats".

use std::rc::Rc;

use zengine_math::{Color, Vec2};
use zengine_ui::uitk::{Button, EventType, Handle, Label, Painter, PickingMode, Rect, StyleSheet, VisualElement};

use crate::app::{EditorApp, Tool};
use crate::form::Form;
use crate::icons::{self, line};
use crate::menu;
use crate::panels::overlays_uitk::{initials, tool_glyph};
use crate::panels::scene_view::GameViewSize;

#[derive(Default)]
pub struct State {
    /// Game toolbar: the custom size row is shown.
    pub game_custom_row: bool,
    /// The Snap settings popup opens at the mouse next frame (a shortcut asked for it).
    pub snap_menu_request: bool,
}

const VIEWS_USS: &str = r#"
.vt { flex-direction: row; align-items: center; flex-grow: 1; padding: 0 3px; background-color: var(--bg-header); border-bottom-width: 1px; border-color: var(--line); }
.vt-row { flex-direction: row; align-items: center; height: 21px; flex-shrink: 0; }
.vt .unity-button {
    min-height: 0; height: 18px; margin: 0 1px; padding: 0 6px; flex-shrink: 0; border-width: 0; border-radius: 2px;
    background-color: rgba(0, 0, 0, 0); color: var(--text);
}
.vt .unity-button:hover { background-color: var(--bg-raised); }
.vt .unity-button:active { background-color: var(--button-hover); }
.vt .vt-tog--on { background-color: var(--button-hover); color: var(--text-strong); }
.vt .vt-tog--on:hover { background-color: var(--button-hover); }
.vt .vt-icon { width: 24px; padding: 0; }
.vt .vt-drop { flex-direction: row; align-items: center; padding: 0 3px 0 6px; }
.vt .vt-more { width: 16px; padding: 0; }
.vt-arrow { width: 10px; height: 10px; margin-left: 3px; flex-shrink: 0; }
.vt .vt-split { width: 13px; padding: 0; margin-left: 0; }
.vt-sep { width: 1px; height: 16px; margin: 0 6px; background-color: var(--bg-sunken); border-right-width: 1px; border-color: var(--line-strong); flex-shrink: 0; }
.vt .vt-tool { width: 26px; height: 22px; padding: 0; margin: 0; border-radius: 3px; }
.vt .vt-tool--on, .vt .vt-tool--on:hover { background-color: var(--button-pressed); color: var(--text-strong); }
.vt-flex { flex-grow: 1; flex-shrink: 1; }
.vt .unity-toggle { margin: 0 6px 0 2px; flex-shrink: 0; }
.vt .unity-toggle .unity-toggle__input { flex-grow: 0; }
.vt .unity-dropdown-field { margin: 0 2px 0 0; flex-shrink: 0; }
.vt .unity-base-popup-field__input { background-color: rgba(0, 0, 0, 0); border-width: 0; min-height: 18px; }
.vt .unity-base-popup-field__input:hover { background-color: var(--bg-raised); }
.vt .unity-base-field > .unity-base-field__label { width: auto; min-width: 0; max-width: none; padding-right: 4px; }
.vt-num { flex-shrink: 0; flex-grow: 0; }
.vt .unity-base-field > .unity-base-field__label { flex-shrink: 0; }
.vt .vt-row > .unity-base-field, .vt .vt-row > .unity-toggle { flex-grow: 0; }
.vt-num .unity-base-field__input { width: 52px; }
.vt-scale { width: 170px; flex-shrink: 0; }
"#;

/// The Scene view's draw modes (`EditorApp::draw_mode`).
pub const DRAW_MODES: [&str; 9] = [
    "Shaded",
    "Wireframe",
    "Shaded Wireframe",
    "Unlit",
    "Lighting Only",
    "Normals",
    "UV Checker",
    "Overdraw",
    "Mipmaps",
];

thread_local! {
    static SHEET: Rc<StyleSheet> = StyleSheet::parse(VIEWS_USS, "builtin:views.uss");
}

fn use_styles(f: &mut Form<EditorApp>) {
    SHEET.with(|s| f.root().add_style_sheet(s.clone()));
}

type Glyph = Rc<dyn Fn(&mut Painter, Rect, Color)>;

/// A small down arrow after a dropdown button's text.
fn arrow(f: &mut Form<EditorApp>) {
    let a = f.add(VisualElement::new()).el();
    a.add_class("vt-arrow");
    a.set_picking_mode(PickingMode::Ignore);
    a.set_generate_visual_content(move |p, r| {
        let (cx, cy) = (r.w * 0.5, r.h * 0.5 + 1.0);
        p.triangles(
            &[Vec2::new(cx - 3.5, cy - 2.0), Vec2::new(cx + 3.5, cy - 2.0), Vec2::new(cx, cy + 2.0)],
            &[0, 1, 2],
            a.style().color,
        );
    });
}

/// A button drawing a glyph in its text colour.
fn glyph_btn(f: &mut Form<EditorApp>, g: Glyph, click: impl Fn(&mut EditorApp) + 'static, cls: &str) -> Handle<Button> {
    let b = f.btn("", click, cls);
    let e = b.el();
    b.set_generate_visual_content(move |p, r| g(p, r, e.style().color));
    b
}

fn arrow_glyph() -> Glyph {
    Rc::new(|p: &mut Painter, r: Rect, c: Color| {
        let (cx, cy) = (r.w * 0.5, r.h * 0.5 + 1.0);
        p.triangles(
            &[Vec2::new(cx - 3.5, cy - 2.0), Vec2::new(cx + 3.5, cy - 2.0), Vec2::new(cx, cy + 2.0)],
            &[0, 1, 2],
            c,
        );
    })
}

/// A toolbar toggle (lit while on), with a glyph or a text.
fn tog(
    f: &mut Form<EditorApp>,
    text: &str,
    get: impl Fn(&mut EditorApp) -> bool + 'static,
    set: impl Fn(&mut EditorApp, bool) + 'static,
    g: Option<Glyph>,
) -> Handle<Button> {
    let get = Rc::new(get);
    let g2 = get.clone();
    let click = move |a: &mut EditorApp| {
        let v = g2(a);
        set(a, !v);
    };
    let b = match g {
        Some(g) => glyph_btn(f, g, click, "vt-icon"),
        None => f.btn(text, click, ""),
    };
    f.on_sync(move |a| {
        let on = get(a);
        if b.has_class("vt-tog--on") != on {
            b.enable_class("vt-tog--on", on);
        }
    });
    b
}

/// A button with a text and a down arrow (opens a menu or a popup); returns the button and its label.
fn drop_btn(f: &mut Form<EditorApp>, text: &str) -> (Handle<Button>, Handle<Label>) {
    let b = f.btn_plain("", "vt-drop");
    f.push(b.el());
    let l = f.text(text, "");
    l.set_picking_mode(PickingMode::Ignore);
    l.set_style("padding", "0");
    arrow(f);
    f.end();
    (b, l)
}

fn sep(f: &mut Form<EditorApp>) {
    f.add(VisualElement::new()).add_class("vt-sep");
}

/// Screen position just below a toolbar element (where its menu opens).
fn below(app: &EditorApp, b: Handle<Button>) -> Vec2 {
    let r = b.world_bound();
    app.to_screen(b.el(), Vec2::new(r.x, r.bottom() + 1.0))
}

// ---- glyphs

fn grid_glyph(p: &mut Painter, r: Rect, c: Color) {
    let (cx, cy, s) = (r.w * 0.5, r.h * 0.5, 6.0);
    for i in [-1.0f32, 1.0] {
        line(p, Vec2::new(cx - s, cy + i * 2.0), Vec2::new(cx + s, cy + i * 2.0), c, 1.0);
        line(p, Vec2::new(cx + i * 2.0, cy - s), Vec2::new(cx + i * 2.0, cy + s), c, 1.0);
    }
    let dim = Color::rgba(c.r, c.g, c.b, c.a * 0.55);
    line(p, Vec2::new(cx - s, cy - s + 0.5), Vec2::new(cx + s, cy - s + 0.5), dim, 1.0);
    line(p, Vec2::new(cx - s, cy + s - 0.5), Vec2::new(cx + s, cy + s - 0.5), dim, 1.0);
}

fn magnet_glyph(p: &mut Painter, r: Rect, c: Color) {
    let (cx, cy) = (r.w * 0.5, r.h * 0.5 + 1.0);
    p.begin_path();
    p.move_to(Vec2::new(cx - 5.0, cy - 6.0));
    p.line_to(Vec2::new(cx - 5.0, cy));
    p.arc_to(Vec2::new(cx, cy), 5.0, 180.0, 0.0);
    p.line_to(Vec2::new(cx + 5.0, cy - 6.0));
    p.stroke(c, 2.2);
    let tip = Color::rgba(0.95, 0.45, 0.40, 1.0);
    p.fill_rect(Rect::new(cx - 6.1, cy - 7.0, 2.2, 2.5), tip, None);
    p.fill_rect(Rect::new(cx + 3.9, cy - 7.0, 2.2, 2.5), tip, None);
}

fn globe_glyph(p: &mut Painter, r: Rect, c: Color) {
    let (cx, cy) = (r.w * 0.5, r.h * 0.5);
    p.begin_path();
    p.arc_to(Vec2::new(cx, cy), 6.0, 0.0, 360.0);
    p.stroke(c, 1.1);
    line(p, Vec2::new(cx - 6.0, cy), Vec2::new(cx + 6.0, cy), c, 1.0);
    p.begin_path();
    p.move_to(Vec2::new(cx, cy - 6.0));
    p.bezier_to(Vec2::new(cx - 4.0, cy - 3.0), Vec2::new(cx - 4.0, cy + 3.0), Vec2::new(cx, cy + 6.0));
    p.bezier_to(Vec2::new(cx + 4.0, cy + 3.0), Vec2::new(cx + 4.0, cy - 3.0), Vec2::new(cx, cy - 6.0));
    p.stroke(c, 1.0);
}

fn local_glyph(p: &mut Painter, r: Rect, c: Color) {
    let (cx, cy) = (r.w * 0.5 - 1.0, r.h * 0.5 + 1.0);
    line(p, Vec2::new(cx - 4.0, cy + 4.0), Vec2::new(cx + 6.0, cy + 1.0), c, 1.3);
    line(p, Vec2::new(cx - 4.0, cy + 4.0), Vec2::new(cx - 2.0, cy - 6.0), c, 1.3);
    p.fill_rect(Rect::new(cx - 5.0, cy + 3.0, 2.0, 2.0), c, None);
}

fn camera_glyph(p: &mut Painter, r: Rect, c: Color) {
    let (cx, cy) = (r.w * 0.5 - 2.0, r.h * 0.5);
    p.fill_rect(Rect::new(cx - 5.0, cy - 4.0, 9.0, 8.0), c, Some(&[1.5; 4]));
    p.triangles(
        &[Vec2::new(cx + 4.0, cy), Vec2::new(cx + 8.0, cy - 4.0), Vec2::new(cx + 8.0, cy + 4.0)],
        &[0, 1, 2],
        c,
    );
}

fn icon_glyph(id: icons::Id) -> Glyph {
    Rc::new(move |p: &mut Painter, r: Rect, c: Color| {
        icons::draw(p, Rect::new(r.w * 0.5 - 7.0, r.h * 0.5 - 7.0, 14.0, 14.0), id, c)
    })
}

/// Turns 2D mode on or off (orthographic, looking along +Z; the 3D projection comes back when leaving).
pub fn set_mode_2d(a: &mut EditorApp, mode_2d: bool) {
    if a.cam.mode_2d == mode_2d {
        return;
    }
    a.cam.mode_2d = mode_2d;
    a.views.scene_view.view_anim = false;
    let c = &mut a.cam;
    if mode_2d {
        // Look straight along +Z at the point the 3D view orbits (the Scene view keeps z at -50).
        let pivot = c.pivot();
        c.ortho_3d = c.ortho;
        c.yaw_3d = c.yaw;
        c.pitch_3d = c.pitch;
        c.ortho = true;
        c.yaw = 0.0;
        c.pitch = 0.0;
        c.position = zengine_math::Vec3::new(pivot.x, pivot.y, -50.0);
    } else {
        // Back to the 3D angles, orbiting the point at the centre of the 2D view with the 2D zoom.
        let pivot = zengine_math::Vec3::new(c.position.x, c.position.y, 0.0);
        c.ortho = c.ortho_3d;
        c.yaw = c.yaw_3d;
        c.pitch = c.pitch_3d;
        let dist = c.pivot_distance;
        c.look_around(pivot, dist);
    }
}

/// Sets the Scene view grid's opacity and saves it with the gizmo settings.
pub fn set_grid_opacity(a: &mut EditorApp, v: f32) {
    a.grid_opacity = v.clamp(0.0, 1.0);
    a.save_gizmo_settings();
}

/// Clamps the snap settings to their minimums and saves them.
pub fn save_snap(a: &mut EditorApp) {
    let s = &mut a.snap;
    s.grid_size = s.grid_size.max(0.01);
    s.move_ = s.move_.max(0.01);
    s.rotate = s.rotate.max(0.1);
    s.scale = s.scale.max(0.01);
    a.save_gizmo_settings();
}

impl EditorApp {
    /// The Snap settings as a toolkit popup form at a screen position.
    pub fn open_snap_popup(&mut self, at: Vec2) {
        self.open_popup_form(
            |f, _| {
                f.bool_at_with("", |a| &mut a.snap.grid, save_snap).set_text("Grid snapping");
                f.float_at_with("Grid size", |a| &mut a.snap.grid_size, 0.01, 100.0, save_snap);
                f.note("Increments (hold Ctrl)");
                f.float_at_with("Move", |a| &mut a.snap.move_, 0.01, 100.0, save_snap);
                f.float_at_with("Rotate", |a| &mut a.snap.rotate, 0.1, 180.0, save_snap);
                f.float_at_with("Scale", |a| &mut a.snap.scale, 0.01, 10.0, save_snap);
                f.note("V + drag: vertex snapping. Ctrl+Shift + drag the centre: surface snapping.");
            },
            at,
            260.0,
        );
    }

    /// The Scene view's Layers menu: per layer, visibility (checked = drawn) and picking (Lock Picking submenu).
    pub fn draw_layers_menu(&mut self) {
        let names = self.engine.settings().layer_names.clone();
        let (hidden0, locked0) = (self.layer_hidden, self.layer_locked);
        if menu::menu_item("Everything", None, self.layer_hidden == 0, true) {
            self.layer_hidden = 0;
        }
        if menu::menu_item("Nothing", None, self.layer_hidden == !0u32, true) {
            self.layer_hidden = !0u32;
        }
        menu::separator();
        for (i, n) in names.iter().enumerate() {
            if n.is_empty() {
                continue;
            }
            let visible = (self.layer_hidden >> i) & 1 == 0;
            if menu::menu_item(&format!("{i}: {n}"), None, visible, true) {
                self.layer_hidden ^= 1u32 << i;
            }
        }
        menu::separator();
        if menu::begin_menu("Lock Picking", true) {
            if menu::menu_item("Nothing Locked", None, self.layer_locked == 0, true) {
                self.layer_locked = 0;
            }
            menu::separator();
            for (i, n) in names.iter().enumerate() {
                if n.is_empty() {
                    continue;
                }
                if menu::menu_item(&format!("{i}: {n}"), None, (self.layer_locked >> i) & 1 != 0, true) {
                    self.layer_locked ^= 1u32 << i;
                }
            }
            menu::end_menu();
        }
        if self.layer_hidden != hidden0 || self.layer_locked != locked0 {
            self.save_gizmo_settings();
        }
    }

    // ------------------------------------------------------------------ Scene view

    pub fn build_scene_toolbar_ui(&mut self, f: &mut Form<EditorApp>) {
        use_styles(f);
        let bar = f.begin_box("vt");
        // Right click on the toolbar: the overlay menu (also ` in the Scene view and the Gizmos menu).
        let q = f.queue();
        bar.register_callback(EventType::ContextClick, move |e| {
            e.stop_propagation();
            q.push(|a: &mut EditorApp| a.open_menu(|a| a.draw_overlay_menu(), None));
        });

        // Transform tools (the former floating Tools overlay) and the custom [EditorTool]s.
        let tool = |f: &mut Form<EditorApp>, tip: &str, t: Tool| {
            let b = f.btn("", move |a| a.tool = t, "vt-tool");
            b.set_tooltip(tip);
            let e = b.el();
            b.set_generate_visual_content(move |p, r| tool_glyph(p, r, e.style().color, t));
            f.on_sync(move |a| {
                let on = a.tool == t;
                if b.has_class("vt-tool--on") != on {
                    b.enable_class("vt-tool--on", on);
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
                let tools = &a.workspace.editor_scripting.custom_tools;
                tools
                    .iter()
                    .filter(|t| a.custom_tool_available(&t.type_name))
                    .map(|t| t.type_name.clone() + "|")
                    .collect()
            },
            |b, a| {
                b.current().set_style("flex-direction", "row");
                let tools: Vec<_> = a
                    .workspace
                    .editor_scripting
                    .custom_tools
                    .iter()
                    .filter(|t| a.custom_tool_available(&t.type_name))
                    .cloned()
                    .collect();
                if !tools.is_empty() {
                    b.add(VisualElement::new()).add_class("vt-sep");
                }
                for ct in tools {
                    let ty = ct.type_name.clone();
                    let ty2 = ty.clone();
                    let btn = b.btn(&initials(&ct.name), move |a| a.set_custom_tool(&ty), "vt-tool");
                    btn.set_tooltip(&ct.name);
                    b.on_sync(move |a| {
                        let on = a.tool == Tool::Custom && a.custom_tool == ty2;
                        if btn.has_class("vt-tool--on") != on {
                            btn.enable_class("vt-tool--on", on);
                        }
                    });
                }
            },
            "",
        );
        sep(f);

        // Tool settings: handle rotation (Global / Local).
        let (space, space_text) = drop_btn(f, "Global");
        space.set_tooltip("Tool handle rotation (hold Ctrl while dragging to snap)");
        let q = f.queue();
        space.set_clicked(move || {
            q.push(move |a: &mut EditorApp| {
                let at = below(a, space);
                a.open_menu(
                    |a| {
                        if menu::menu_item("Global", None, !a.local_space, true) {
                            a.local_space = false;
                        }
                        if menu::menu_item("Local", None, a.local_space, true) {
                            a.local_space = true;
                        }
                    },
                    Some(at),
                );
            })
        });
        let se = space.el();
        space.set_generate_visual_content(move |p, r| {
            let icon = Rect::new(0.0, 0.0, 22.0, r.h);
            if space_text.text() == "Local" {
                local_glyph(p, icon, se.style().color);
            } else {
                globe_glyph(p, icon, se.style().color);
            }
        });
        space.set_style("padding-left", "22px");
        f.on_sync(move |a| {
            let t = if a.local_space { "Local" } else { "Global" };
            if space_text.text() != t {
                space_text.set_text(t);
                space.mark_dirty_repaint();
            }
        });
        // Tool handle position: the active object's pivot or the selection's centre.
        let (pivot, pivot_text) = drop_btn(f, "Pivot");
        pivot.set_tooltip("Tool handle position");
        let q = f.queue();
        pivot.set_clicked(move || {
            q.push(move |a: &mut EditorApp| {
                let at = below(a, pivot);
                a.open_menu(
                    |a| {
                        if menu::menu_item("Pivot", None, !a.handle_center, true) {
                            a.handle_center = false;
                            a.save_gizmo_settings();
                        }
                        if menu::menu_item("Center", None, a.handle_center, true) {
                            a.handle_center = true;
                            a.save_gizmo_settings();
                        }
                    },
                    Some(at),
                );
            })
        });
        f.on_sync(move |a| {
            let t = if a.handle_center { "Center" } else { "Pivot" };
            if pivot_text.text() != t {
                pivot_text.set_text(t);
            }
        });
        sep(f);

        // Grid and snap.
        tog(f, "", |a| a.show_grid, |a, v| a.show_grid = v, Some(Rc::new(grid_glyph)))
            .set_tooltip("Toggle grid visibility");
        let grid = glyph_btn(f, arrow_glyph(), |_| {}, "vt-split");
        grid.set_tooltip("Grid settings");
        let q = f.queue();
        grid.set_clicked(move || {
            q.push(move |a: &mut EditorApp| {
                let at = below(a, grid);
                a.open_popup_form(
                    |p, _| {
                        p.header("Grid");
                        p.bool_at("", |a| &mut a.show_grid).set_text("Show grid");
                        p.range("Opacity", 0.0, 1.0, |a| a.grid_opacity, set_grid_opacity, false);
                    },
                    at,
                    240.0,
                );
            })
        });
        tog(
            f,
            "",
            |a| a.snap.grid,
            |a, v| {
                a.snap.grid = v;
                a.save_gizmo_settings();
            },
            Some(Rc::new(magnet_glyph)),
        )
        .set_tooltip("Grid snapping (hold Ctrl for increment snapping)");
        let snap = f.btn_plain("", "vt-split");
        let g = arrow_glyph();
        let se = snap.el();
        snap.set_generate_visual_content(move |p, r| g(p, r, se.style().color));
        snap.set_tooltip("Snap settings");
        let q = f.queue();
        snap.set_clicked(move || {
            q.push(move |a: &mut EditorApp| {
                let at = below(a, snap);
                a.open_snap_popup(at);
            })
        });

        f.add(VisualElement::new()).add_class("vt-flex");

        // View options: draw mode, 2D, lighting / audio / effects, layers, camera, gizmos, overlays.
        let (mode, mode_text) = drop_btn(f, "Shaded");
        mode.set_tooltip("Draw mode");
        let q = f.queue();
        mode.set_clicked(move || {
            q.push(move |a: &mut EditorApp| {
                let at = below(a, mode);
                a.open_menu(
                    |a| {
                        for (i, m) in DRAW_MODES.iter().enumerate() {
                            if i == 3 || i == 5 {
                                menu::separator();
                            }
                            if menu::menu_item(m, None, a.draw_mode == i as i32, true) {
                                a.draw_mode = i as i32;
                            }
                        }
                    },
                    Some(at),
                );
            })
        });
        f.on_sync(move |a| {
            let t = DRAW_MODES[a.draw_mode.clamp(0, DRAW_MODES.len() as i32 - 1) as usize];
            if mode_text.text() != t {
                mode_text.set_text(t);
            }
        });
        tog(f, "2D", |a| a.cam.mode_2d, set_mode_2d, None).set_tooltip("2D view");
        sep(f);
        // Scene lighting, audio and effects (like Unity's View Options).
        tog(
            f,
            "",
            |a| a.scene_fx.lighting,
            |a, v| {
                a.scene_fx.lighting = v;
                a.save_gizmo_settings();
            },
            Some(icon_glyph(icons::Id::LightPoint)),
        )
        .set_tooltip("Scene lighting (off: a default light from the camera)");
        tog(
            f,
            "",
            |a| !a.views.scene_view.mute_audio,
            |a, on| {
                a.views.scene_view.mute_audio = !on;
                a.save_game_view_settings();
            },
            Some(icon_glyph(icons::Id::Audio)),
        )
        .set_tooltip("Audio (also the Game view's Mute Audio)");
        tog(
            f,
            "",
            |a| a.scene_fx.skybox && a.scene_fx.fog && a.scene_fx.particles,
            |a, on| {
                a.scene_fx.skybox = on;
                a.scene_fx.fog = on;
                a.scene_fx.particles = on;
                a.save_gizmo_settings();
            },
            Some(icon_glyph(icons::Id::Particles)),
        )
        .set_tooltip("Effects: skybox, fog, particles, post-processing");
        let fx = glyph_btn(f, arrow_glyph(), |_| {}, "vt-split");
        fx.set_tooltip("Effects");
        let q = f.queue();
        fx.set_clicked(move || {
            q.push(move |a: &mut EditorApp| {
                let at = below(a, fx);
                a.open_menu(
                    |a| {
                        let item = |a: &mut EditorApp, label: &str, v: fn(&mut EditorApp) -> &mut bool| {
                            let cur = *v(a);
                            if menu::menu_item(label, None, cur, true) {
                                *v(a) = !cur;
                                a.save_gizmo_settings();
                            }
                        };
                        item(a, "Skybox", |a| &mut a.scene_fx.skybox);
                        item(a, "Fog", |a| &mut a.scene_fx.fog);
                        item(a, "Particles", |a| &mut a.scene_fx.particles);
                        item(a, "Post Processing", |a| &mut a.scene_fx.post);
                        item(a, "Anti-aliasing", |a| &mut a.scene_fx.antialiasing);
                    },
                    Some(at),
                );
            })
        });
        sep(f);
        let (layers, layers_text) = drop_btn(f, "Layers");
        layers.set_tooltip("Layers visible and pickable in the Scene view");
        let q = f.queue();
        layers.set_clicked(move || {
            q.push(move |a: &mut EditorApp| {
                let at = below(a, layers);
                a.open_menu(|a| a.draw_layers_menu(), Some(at));
            })
        });
        f.on_sync(move |a| {
            let t = if a.layer_hidden != 0 || a.layer_locked != 0 { "Layers*" } else { "Layers" };
            if layers_text.text() != t {
                layers_text.set_text(t);
            }
        });
        sep(f);
        let camera = glyph_btn(f, Rc::new(camera_glyph), |_| {}, "vt-icon");
        camera.set_tooltip("Scene camera settings");
        let q = f.queue();
        camera.set_clicked(move || {
            q.push(move |a: &mut EditorApp| {
                let at = below(a, camera);
                a.open_popup_form(
                    |p, _| {
                        p.header("Scene Camera");
                        p.range_at("Field of View", |a| &mut a.cam.fov, 20.0, 110.0);
                        p.range_at("Camera Speed", |a| &mut a.views.overlays.cam_speed, 0.5, 50.0);
                        let ortho = p.bool_at("", |a| &mut a.cam.ortho);
                        ortho.set_text("Orthographic");
                        p.show_if(ortho, |a| !a.cam.mode_2d);
                    },
                    at,
                    260.0,
                );
            })
        });
        tog(f, "Gizmos", |a| a.show_gizmos, |a, v| a.show_gizmos = v, None).set_tooltip("Toggle gizmos");
        let cats = glyph_btn(f, arrow_glyph(), |_| {}, "vt-split");
        cats.set_tooltip("Gizmo categories");
        let q = f.queue();
        cats.set_clicked(move || {
            q.push(move |a: &mut EditorApp| {
                let at = below(a, cats);
                a.open_menu(
                    |a| {
                        a.draw_gizmo_menu();
                        menu::separator();
                        if menu::begin_menu("Overlays", true) {
                            a.draw_overlay_menu();
                            menu::end_menu();
                        }
                    },
                    Some(at),
                );
            })
        });
        f.end();
    }

    // ------------------------------------------------------------------ Game view

    pub fn build_game_toolbar_ui(&mut self, f: &mut Form<EditorApp>) {
        use_styles(f);
        let save = |a: &mut EditorApp| a.save_game_view_settings();
        let bx = f.begin_box("vt");
        f.root().set_style("flex-direction", "column");
        bx.set_style("flex-direction", "column");
        bx.set_style("align-items", "stretch");
        f.begin_row("vt-row");
        let display = f.choice(
            "",
            |_| (1..=8).map(|i| format!("Display {i}")).collect(),
            |a| a.views.scene_view.game_display.clamp(0, 7),
            move |a, i| {
                a.views.scene_view.game_display = i;
                save(a);
            },
        );
        display.set_style("width", "90px");
        display.set_tooltip("The display whose cameras the Game view shows (Camera.targetDisplay)");
        f.choice(
            "",
            |a| a.views.scene_view.game_sizes.iter().map(|s| s.name.clone()).collect(),
            |a| a.views.scene_view.game_size_index.clamp(0, (a.views.scene_view.game_sizes.len() as i32 - 1).max(0)),
            move |a, i| {
                a.views.scene_view.game_size_index = i;
                save(a);
            },
        )
        .set_style("width", "170px");
        let plus = f.btn("+", |a| a.views.views_uitk.game_custom_row = !a.views.views_uitk.game_custom_row, "vt-icon");
        plus.set_tooltip("Custom sizes");
        // The range follows the window: from the scale that fits the picture in it up to a few times that.
        let scale = f.range(
            "Scale",
            1.0,
            5.0,
            |a| a.game_view_scale(),
            move |a, v| {
                a.views.scene_view.game_scale = v;
                save(a);
            },
            false,
        );
        f.on_sync(move |a| {
            let (lo, hi) = (a.views.scene_view.game_fit_scale, a.views.scene_view.game_max_scale);
            if lo != scale.low_value() || hi != scale.high_value() {
                scale.set_range(lo, hi);
            }
            let v = a.game_view_scale();
            if v != scale.value() {
                scale.set_value(v, false);
            }
        });
        scale.add_class("vt-scale");
        scale.show_input_field(false);
        scale.set_tooltip("Double-click: fit to the window");
        let q = f.queue();
        scale.register_callback_ex(EventType::PointerDown, true, move |e| {
            if e.click_count == 2 {
                q.push(move |a: &mut EditorApp| {
                    a.views.scene_view.game_scale = 0.0;
                    save(a);
                });
            }
        });
        f.add(VisualElement::new()).add_class("vt-flex");
        let flag = |f: &mut Form<EditorApp>, text: &str, r: fn(&mut EditorApp) -> &mut bool| {
            tog(
                f,
                text,
                move |a| *r(a),
                move |a, v| {
                    *r(a) = v;
                    a.save_game_view_settings();
                },
                None,
            );
        };
        flag(f, "Maximize On Play", |a| &mut a.maximize_on_play);
        flag(f, "Mute Audio", |a| &mut a.views.scene_view.mute_audio);
        flag(f, "Stats", |a| &mut a.views.scene_view.show_stats);
        flag(f, "Gizmos", |a| &mut a.views.scene_view.game_gizmos);
        flag(f, "Render", |a| &mut a.views.scene_view.game_render);
        f.end();

        // Custom sizes: add one, or remove the selected custom size.
        let custom = f.begin_row("vt-row");
        f.show_if(custom, |a| a.views.views_uitk.game_custom_row);
        f.text("Custom size", "ed-cell ed-cell--dim");
        f.int_at("", |a| &mut a.views.scene_view.custom_game_w, -100000, 100000).add_class("vt-num");
        f.text("x", "ed-cell");
        f.int_at("", |a| &mut a.views.scene_view.custom_game_h, -100000, 100000).add_class("vt-num");
        f.btn(
            "Add",
            move |a| {
                let sv = &mut a.views.scene_view;
                let (w, h) = (sv.custom_game_w, sv.custom_game_h);
                if w <= 0 || h <= 0 {
                    return;
                }
                sv.game_sizes.push(GameViewSize { name: format!("{w}x{h}"), w, h, aspect: 0.0 });
                sv.game_size_index = sv.game_sizes.len() as i32 - 1;
                save(a);
            },
            "",
        );
        let remove = f.btn(
            "Remove Selected",
            move |a| {
                let sv = &mut a.views.scene_view;
                if sv.game_size_index < sv.builtin_game_sizes
                    || sv.game_sizes.try_remove(sv.game_size_index as usize).is_none()
                {
                    return;
                }
                if sv.game_size_index >= sv.game_sizes.len() as i32 {
                    sv.game_size_index = 0;
                }
                save(a);
            },
            "",
        );
        f.enable_if(remove, |a| a.views.scene_view.game_size_index >= a.views.scene_view.builtin_game_sizes);
        f.end();
        f.end();
    }

    /// Automation: "snap-menu" (the Snap popup at the mouse), `"game-size:<name>"`, "game-stats" (Statistics on).
    pub fn views_test_command(&mut self, c: &str) -> bool {
        if c == "snap-menu" {
            self.views.views_uitk.snap_menu_request = true;
            return true;
        }
        if c == "game-stats" {
            self.views.scene_view.show_stats = true;
            return true;
        }
        if let Some(name) = c.strip_prefix("game-size:") {
            if self.views.scene_view.game_sizes.is_empty() {
                self.load_game_view_settings();
            }
            if let Some(i) = self.views.scene_view.game_sizes.iter().position(|s| s.name == name) {
                self.views.scene_view.game_size_index = i as i32;
            }
            return true;
        }
        false
    }
}
