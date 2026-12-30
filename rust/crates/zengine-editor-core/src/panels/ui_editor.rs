//! Canvas UI in the editor (C++ `UIEditor.cpp`): creating UI elements (GameObject > UI > Canvas, Panel, Text, Image,
//! Button, Toggle, Slider under the selection's canvas, or the first root canvas, or a new one), moving and resizing
//! RectTransforms in the Game view in edit mode (8 handles on the selected rectangle).

use zengine_core::ObjectId;
use zengine_math::{Color, Vec2};
use zengine_scene::Scene;
use zengine_scene::components::{Canvas, RectTransform, TextAlign, UIButton, UIImage, UISlider, UIText, UIToggle};

use crate::app::EditorApp;
use crate::gui;

#[derive(Default)]
pub struct State {
    /// 0 none, 1 move, 2 resize (Game view, edit mode).
    pub ui_drag_mode: i32,
    pub ui_handle_x: i32,
    pub ui_handle_y: i32,
}

fn has_canvas_above(scene: &Scene, go: ObjectId) -> bool {
    let mut t = Some(go);
    while let Some(x) = t {
        if scene.find_component::<Canvas>(x).is_some() {
            return true;
        }
        t = scene.transform(x).parent();
    }
    false
}

fn add_rect_transform(scene: &mut Scene, go: ObjectId, size: Vec2) {
    if let Some(c) = scene.add_component(go, "RectTransform")
        && let Some(rt) = scene.get_as_mut::<RectTransform>(c)
    {
        rt.size_delta = size;
    }
}

fn add_image(scene: &mut Scene, go: ObjectId, color: Option<Color>) {
    if let Some(c) = scene.add_component(go, "UIImage")
        && let Some(img) = scene.get_as_mut::<UIImage>(c)
        && let Some(color) = color
    {
        img.color = color;
    }
}

impl EditorApp {
    /// GameObject > UI > `kind` ("Canvas", "Panel", "Text", "Image", "Button", "Toggle", "Slider"): the new object
    /// (selected), under the selection's canvas (outermost), the first root canvas or a new canvas.
    pub fn create_ui_element(&mut self, kind: &str) -> Option<ObjectId> {
        if !matches!(kind, "Canvas" | "Panel" | "Text" | "Image" | "Button" | "Toggle" | "Slider") {
            return None;
        }
        let sel = self.selected_object();
        let created = {
            let mut scene = self.scene_mut();
            // The target canvas: the selection's canvas (outermost wins), otherwise the first root canvas.
            let mut canvas = None;
            let mut t = sel;
            while let Some(x) = t {
                if scene.find_component::<Canvas>(x).is_some() {
                    canvas = Some(x);
                }
                t = scene.transform(x).parent();
            }
            if canvas.is_none() {
                canvas =
                    scene.objects().iter().copied().find(|&g| {
                        scene.find_component::<Canvas>(g).is_some() && scene.transform(g).parent().is_none()
                    });
            }
            if kind == "Canvas" {
                let c = scene.create("Canvas", None);
                scene.add_component(c, "Canvas");
                c
            } else {
                let canvas = canvas.unwrap_or_else(|| {
                    let c = scene.create("Canvas", None);
                    scene.add_component(c, "Canvas");
                    c
                });
                // Nest under the selected container (a Panel or any plain rect); leaves like buttons add a sibling.
                let mut parent = canvas;
                if let Some(s) = sel
                    && s != canvas
                    && has_canvas_above(&scene, s)
                    && scene.find_component::<RectTransform>(s).is_some()
                {
                    let leaf = scene.find_component::<UIButton>(s).is_some()
                        || scene.find_component::<UIText>(s).is_some()
                        || scene.find_component::<UIToggle>(s).is_some()
                        || scene.find_component::<UISlider>(s).is_some();
                    if !leaf {
                        parent = s;
                    } else if let Some(p) = scene.transform(s).parent() {
                        parent = p;
                    }
                }
                let go = scene.create(kind, Some(parent));
                match kind {
                    "Panel" => {
                        add_rect_transform(&mut scene, go, Vec2::new(320.0, 220.0));
                        add_image(&mut scene, go, Some(Color::rgba(0.08, 0.1, 0.14, 0.7)));
                    }
                    "Image" => {
                        add_rect_transform(&mut scene, go, Vec2::new(100.0, 100.0));
                        add_image(&mut scene, go, None);
                    }
                    "Text" => {
                        add_rect_transform(&mut scene, go, Vec2::new(240.0, 50.0));
                        scene.add_component(go, "UIText");
                    }
                    "Button" => {
                        add_rect_transform(&mut scene, go, Vec2::new(180.0, 44.0));
                        add_image(&mut scene, go, Some(Color::rgba(0.25, 0.32, 0.45, 1.0)));
                        scene.add_component(go, "UIButton");
                        let label = scene.create("Text", Some(go));
                        if let Some(c) = scene.add_component(label, "RectTransform")
                            && let Some(rt) = scene.get_as_mut::<RectTransform>(c)
                        {
                            rt.anchor_min = Vec2::new(0.0, 0.0);
                            rt.anchor_max = Vec2::new(1.0, 1.0);
                            rt.size_delta = Vec2::new(0.0, 0.0);
                        }
                        if let Some(c) = scene.add_component(label, "UIText")
                            && let Some(t) = scene.get_as_mut::<UIText>(c)
                        {
                            t.text = "Button".into();
                            t.alignment = TextAlign::MiddleCenter as i32;
                        }
                    }
                    "Toggle" => {
                        add_rect_transform(&mut scene, go, Vec2::new(32.0, 32.0));
                        scene.add_component(go, "UIToggle");
                    }
                    _ => {
                        add_rect_transform(&mut scene, go, Vec2::new(240.0, 26.0));
                        scene.add_component(go, "UISlider");
                    }
                }
                go
            }
        };
        self.select(created);
        self.mark_changed("Create UI");
        Some(created)
    }
}

/// Entry points other modules call (Game view).
impl EditorApp {
    /// Edit mode: moving and resizing RectTransforms in the Game view image (`img_min`: its screen position,
    /// `iw` x `ih` render target pixels, `scale`: screen pixels per render target pixel). Draws the selected
    /// rectangle and its handles in the current window.
    pub fn update_ui_editing(&mut self, img_min: Vec2, iw: i32, ih: i32, scale: f32) {
        if !self.editing() {
            self.views.ui_editor.ui_drag_mode = 0;
            return;
        }
        let io = gui::io();
        let s = scale.max(1e-3);
        let mouse = Vec2::new((io.mouse_pos.x - img_min.x) / s, (io.mouse_pos.y - img_min.y) / s);
        let inside =
            self.game_hovered && mouse.x >= 0.0 && mouse.y >= 0.0 && mouse.x < iw as f32 && mouse.y < ih as f32;
        let sel = self.selected_object();
        let rt = sel.and_then(|g| self.scene().find_component::<RectTransform>(g));
        let corners = match (sel, rt) {
            (Some(g), Some(_)) => self.engine.ui().borrow().screen_corners(g),
            _ => None,
        };
        // Handles: 8 points (corners + edge midpoints) as (hx, hy) in {-1, 0, 1}.
        let mut handles: Vec<(i32, i32, Vec2)> = Vec::new();
        if let Some(c) = corners {
            // Corners: 0 top-left, 1 top-right, 2 bottom-right, 3 bottom-left (pixels, y down).
            let p = |v: Vec2| Vec2::new(img_min.x + v.x * s, img_min.y + v.y * s);
            let mid = |a: Vec2, b: Vec2| Vec2::new((a.x + b.x) * 0.5, (a.y + b.y) * 0.5);
            handles = vec![
                (-1, 1, p(c[0])),
                (1, 1, p(c[1])),
                (1, -1, p(c[2])),
                (-1, -1, p(c[3])),
                (0, 1, p(mid(c[0], c[1]))),
                (1, 0, p(mid(c[1], c[2]))),
                (0, -1, p(mid(c[2], c[3]))),
                (-1, 0, p(mid(c[3], c[0]))),
            ];
            let col = gui::rgba(255, 210, 70, 255);
            for i in 0..4 {
                gui::add_line(p(c[i]), p(c[(i + 1) % 4]), col, 1.5);
            }
            for h in &handles {
                gui::add_rect_filled(Vec2::new(h.2.x - 4.0, h.2.y - 4.0), Vec2::new(h.2.x + 4.0, h.2.y + 4.0), col);
            }
        }
        let st = &mut self.views.ui_editor;
        if st.ui_drag_mode == 0 && inside && gui::is_mouse_clicked(0) {
            let hit = handles.iter().position(|h| {
                let (dx, dy) = (io.mouse_pos.x - h.2.x, io.mouse_pos.y - h.2.y);
                dx * dx + dy * dy < 8.0 * 8.0
            });
            if let Some(i) = hit {
                st.ui_drag_mode = 2;
                st.ui_handle_x = handles[i].0;
                st.ui_handle_y = handles[i].1;
            } else {
                let picked = self.engine.ui().borrow().pick(&self.scene(), mouse);
                if let Some(p) = picked {
                    self.select(p);
                    self.views.ui_editor.ui_drag_mode = 1;
                }
            }
        }
        if self.views.ui_editor.ui_drag_mode == 0 {
            return;
        }
        let (Some(go), Some(rt)) = (
            self.selected_object(),
            self.selected_object().and_then(|g| self.scene().find_component::<RectTransform>(g)),
        ) else {
            self.views.ui_editor.ui_drag_mode = 0;
            return;
        };
        if !gui::is_mouse_down(0) {
            self.views.ui_editor.ui_drag_mode = 0;
            return;
        }
        if io.mouse_delta.x == 0.0 && io.mouse_delta.y == 0.0 {
            return;
        }
        let ppu = self.engine.ui().borrow().pixels_per_unit(go).max(1e-4);
        // Canvas units, y up.
        let (dx, dy) = (io.mouse_delta.x / (ppu * s), -io.mouse_delta.y / (ppu * s));
        let st = &self.views.ui_editor;
        let (mode, hx, hy) = (st.ui_drag_mode, st.ui_handle_x, st.ui_handle_y);
        if let Some(r) = self.scene_mut().get_as_mut::<RectTransform>(rt) {
            if mode == 1 {
                r.anchored_position.x += dx;
                r.anchored_position.y += dy;
            } else {
                if hx < 0 {
                    r.size_delta.x -= dx;
                    r.anchored_position.x += dx * (1.0 - r.pivot.x);
                }
                if hx > 0 {
                    r.size_delta.x += dx;
                    r.anchored_position.x += dx * r.pivot.x;
                }
                if hy < 0 {
                    r.size_delta.y -= dy;
                    r.anchored_position.y += dy * (1.0 - r.pivot.y);
                }
                if hy > 0 {
                    r.size_delta.y += dy;
                    r.anchored_position.y += dy * r.pivot.y;
                }
            }
        }
        self.mark_changed(if mode == 1 { "Move UI Element" } else { "Resize UI Element" });
    }
}
