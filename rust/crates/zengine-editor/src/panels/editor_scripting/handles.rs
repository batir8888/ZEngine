//! Scene view handles of scripts (`Handles.*` in C#, GuiOp codes 200..299; C++ `SceneOp` and its helpers in
//! `EditorScripting.cpp`) and the scene GUI pass (`Editor.OnSceneGUI`, `SceneView.duringSceneGui`, custom tools).
//!
//! The Scene view hands its canvas to [`EditorApp::draw_scene_handles`] as a [`HandleCanvas`]. While the scripts run,
//! the handles read a copy of the canvas input and record their shapes; the shapes are drawn on the canvas when the
//! scripts return (the C++ code drew straight into the canvas, with the same result).

use std::cell::RefCell;

use serde_json::json;
use zengine_core::Json;
use zengine_math::{Mat4, PI, Quat, Vec2, Vec3};
use zengine_ui::uitk::{Element, VisualElement};

use crate::app::{EditorApp, Tool};
use crate::gui::{self, Col32};
use crate::imtk;

/// The canvas input of this frame (screen coordinates), as the handles see it.
#[derive(Clone, Copy, Debug, Default)]
pub struct CanvasInput {
    pub mouse: Vec2,
    pub mouse_delta: Vec2,
    pub clicked: [bool; 3],
    pub released: [bool; 3],
    pub down: [bool; 3],
    /// Button 0 held and moved past the drag threshold.
    pub dragging: bool,
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
}

/// What the Scene view's canvas (C++ `UITKCanvas`) offers the script handles: its input, shapes in screen
/// coordinates, and the toolkit root that holds the `Handles.BeginGUI` box.
pub trait HandleCanvas {
    fn input(&self) -> CanvasInput;
    fn add_line(&mut self, a: Vec2, b: Vec2, col: Col32, thickness: f32);
    fn add_triangle_filled(&mut self, a: Vec2, b: Vec2, c: Vec2, col: Col32);
    fn add_rect(&mut self, a: Vec2, b: Vec2, col: Col32, thickness: f32);
    fn add_rect_filled(&mut self, a: Vec2, b: Vec2, col: Col32);
    fn add_circle(&mut self, c: Vec2, r: f32, col: Col32, thickness: f32);
    fn add_circle_filled(&mut self, c: Vec2, r: f32, col: Col32);
    fn add_text(&mut self, p: Vec2, col: Col32, text: &str);
    fn push_clip_rect(&mut self, a: Vec2, b: Vec2);
    fn pop_clip_rect(&mut self);
    /// The root element of the canvas's panel (None: no scene GUI box).
    fn gui_root(&self) -> Option<Element>;
    /// Screen position of the canvas's panel.
    fn origin(&self) -> Vec2;
    /// Screen pixels per logical pixel of the canvas's panel.
    fn panel_scale(&self) -> f32;
}

/// A shape recorded by the handles.
#[derive(Clone, Debug, PartialEq)]
pub enum HandleDraw {
    Line(Vec2, Vec2, Col32, f32),
    Triangle(Vec2, Vec2, Vec2, Col32),
    Rect(Vec2, Vec2, Col32, f32),
    RectFilled(Vec2, Vec2, Col32),
    Circle(Vec2, f32, Col32, f32),
    CircleFilled(Vec2, f32, Col32),
    Text(Vec2, Col32, String),
}

/// A canvas that only records (tests, offscreen use).
#[derive(Default)]
pub struct RecordingCanvas {
    pub input: CanvasInput,
    pub draws: Vec<HandleDraw>,
    pub root: Option<Element>,
    pub clip_depth: i32,
}

impl HandleCanvas for RecordingCanvas {
    fn input(&self) -> CanvasInput {
        self.input
    }
    fn add_line(&mut self, a: Vec2, b: Vec2, col: Col32, thickness: f32) {
        self.draws.push(HandleDraw::Line(a, b, col, thickness));
    }
    fn add_triangle_filled(&mut self, a: Vec2, b: Vec2, c: Vec2, col: Col32) {
        self.draws.push(HandleDraw::Triangle(a, b, c, col));
    }
    fn add_rect(&mut self, a: Vec2, b: Vec2, col: Col32, thickness: f32) {
        self.draws.push(HandleDraw::Rect(a, b, col, thickness));
    }
    fn add_rect_filled(&mut self, a: Vec2, b: Vec2, col: Col32) {
        self.draws.push(HandleDraw::RectFilled(a, b, col));
    }
    fn add_circle(&mut self, c: Vec2, r: f32, col: Col32, thickness: f32) {
        self.draws.push(HandleDraw::Circle(c, r, col, thickness));
    }
    fn add_circle_filled(&mut self, c: Vec2, r: f32, col: Col32) {
        self.draws.push(HandleDraw::CircleFilled(c, r, col));
    }
    fn add_text(&mut self, p: Vec2, col: Col32, text: &str) {
        self.draws.push(HandleDraw::Text(p, col, text.to_string()));
    }
    fn push_clip_rect(&mut self, _a: Vec2, _b: Vec2) {
        self.clip_depth += 1;
    }
    fn pop_clip_rect(&mut self) {
        self.clip_depth -= 1;
    }
    fn gui_root(&self) -> Option<Element> {
        self.root
    }
    fn origin(&self) -> Vec2 {
        Vec2::default()
    }
    fn panel_scale(&self) -> f32 {
        1.0
    }
}

fn replay(draws: Vec<HandleDraw>, c: &mut dyn HandleCanvas) {
    for d in draws {
        match d {
            HandleDraw::Line(a, b, col, t) => c.add_line(a, b, col, t),
            HandleDraw::Triangle(a, b, p, col) => c.add_triangle_filled(a, b, p, col),
            HandleDraw::Rect(a, b, col, t) => c.add_rect(a, b, col, t),
            HandleDraw::RectFilled(a, b, col) => c.add_rect_filled(a, b, col),
            HandleDraw::Circle(p, r, col, t) => c.add_circle(p, r, col, t),
            HandleDraw::CircleFilled(p, r, col) => c.add_circle_filled(p, r, col),
            HandleDraw::Text(p, col, t) => c.add_text(p, col, &t),
        }
    }
}

const HOT_COLOR: Col32 = gui::rgba(255, 220, 80, 255);
const AXIS_COLORS: [Col32; 3] =
    [gui::rgba(220, 64, 56, 255), gui::rgba(140, 210, 74, 255), gui::rgba(60, 135, 235, 255)];

/// The handle state (C++ `SceneCtx g_scene`): the view of the current pass and the interaction kept across frames.
struct SceneCtx {
    active: bool,
    view_proj: Mat4,
    cam_pos: Vec3,
    cam_fwd: Vec3,
    cam_right: Vec3,
    cam_up: Vec3,
    ortho: bool,
    min: Vec2,
    size: Vec2,
    io: CanvasInput,
    draws: Vec<HandleDraw>,
    /// Handles.BeginGUI content (UI Toolkit, over the view).
    gui_box: Option<Element>,
    gui_used: bool,
    /// Mouse over the view, no camera drag or built-in gizmo.
    can_interact: bool,
    /// Control ids, in call order.
    counter: i32,
    hot_id: i32,
    next_hot: i32,
    next_hot_dist: f32,
    active_id: i32,
    active_seen: bool,
    start_mouse: Vec2,
    start_pos: Vec3,
    start_radius: f32,
    last_angle: f32,
    px_per_unit: f32,
    drag_screen_dir: Vec2,
    gui_open: bool,
    gui_hovered: bool,
}

impl Default for SceneCtx {
    fn default() -> Self {
        SceneCtx {
            active: false,
            view_proj: Mat4::IDENTITY,
            cam_pos: Vec3::ZERO,
            cam_fwd: Vec3::new(0.0, 0.0, 1.0),
            cam_right: Vec3::new(1.0, 0.0, 0.0),
            cam_up: Vec3::new(0.0, 1.0, 0.0),
            ortho: false,
            min: Vec2::default(),
            size: Vec2::default(),
            io: CanvasInput::default(),
            draws: Vec::new(),
            gui_box: None,
            gui_used: false,
            can_interact: false,
            counter: 0,
            hot_id: 0,
            next_hot: 0,
            next_hot_dist: 1e9,
            active_id: 0,
            active_seen: false,
            start_mouse: Vec2::default(),
            start_pos: Vec3::ZERO,
            start_radius: 0.0,
            last_angle: 0.0,
            px_per_unit: 1.0,
            drag_screen_dir: Vec2::default(),
            gui_open: false,
            gui_hovered: false,
        }
    }
}

thread_local! {
    static SCENE: RefCell<SceneCtx> = RefCell::new(SceneCtx::default());
}

fn color_at(inp: &[f32], i: usize, alpha_mul: f32) -> Col32 {
    let c = |k: usize| (inp[i + k] * 255.0).clamp(0.0, 255.0) as u32;
    gui::rgba(c(0), c(1), c(2), (inp[i + 3] * alpha_mul * 255.0).clamp(0.0, 255.0) as u32)
}
fn v3(inp: &[f32], i: usize) -> Vec3 {
    Vec3::new(inp[i], inp[i + 1], inp[i + 2])
}
fn dist(a: Vec2, b: Vec2) -> f32 {
    ((a.x - b.x) * (a.x - b.x) + (a.y - b.y) * (a.y - b.y)).sqrt()
}

fn basis(n: Vec3) -> (Vec3, Vec3) {
    let nn = n.normalize();
    let u = nn.cross(if nn.y.abs() < 0.99 { Vec3::new(0.0, 1.0, 0.0) } else { Vec3::new(1.0, 0.0, 0.0) }).normalize();
    (u, nn.cross(u))
}

fn arc_points(c: Vec3, n: Vec3, from: Vec3, angle: f32, r: f32, segments: i32) -> Vec<Vec3> {
    let nn = n.normalize();
    let mut f = (from - nn * from.dot(nn)).normalize();
    if f.length() < 1e-6 {
        f = basis(n).0;
    }
    (0..=segments).map(|i| c + Quat::angle_axis(angle * i as f32 / segments as f32, n).rotate(f) * r).collect()
}

fn circle_points(c: Vec3, n: Vec3, r: f32, segments: i32) -> Vec<Vec3> {
    let (u, _) = basis(n);
    arc_points(c, n, u, 360.0, r, segments)
}

fn dist_to_segment(p: Vec2, a: Vec2, b: Vec2) -> f32 {
    let (vx, vy, wx, wy) = (b.x - a.x, b.y - a.y, p.x - a.x, p.y - a.y);
    let l2 = vx * vx + vy * vy;
    let t = if l2 > 1e-6 { ((wx * vx + wy * vy) / l2).clamp(0.0, 1.0) } else { 0.0 };
    let (dx, dy) = (a.x + vx * t - p.x, a.y + vy * t - p.y);
    (dx * dx + dy * dy).sqrt()
}

impl SceneCtx {
    fn depth(&self, p: Vec3) -> f32 {
        (p - self.cam_pos).dot(self.cam_fwd)
    }

    fn to_screen(&self, p: Vec3) -> Option<Vec2> {
        if !self.ortho && self.depth(p) < 0.02 {
            return None;
        }
        let n = self.view_proj.project(p);
        Some(Vec2::new(self.min.x + (n.x * 0.5 + 0.5) * self.size.x, self.min.y + (0.5 - n.y * 0.5) * self.size.y))
    }

    /// Pixels per world unit at `p` (screen-parallel).
    fn px_per_unit_at(&self, p: Vec3) -> f32 {
        let (Some(a), Some(b)) = (self.to_screen(p), self.to_screen(p + self.cam_right)) else { return 1.0 };
        let d = dist(a, b);
        if d > 1e-4 { d } else { 1.0 }
    }

    fn handle_size_at(&self, p: Vec3) -> f32 {
        80.0 / self.px_per_unit_at(p)
    }

    fn segment(&mut self, mut a: Vec3, mut b: Vec3, col: Col32, thickness: f32) {
        if !self.ortho {
            const NEAR: f32 = 0.02;
            let (da, db) = (self.depth(a), self.depth(b));
            if da < NEAR && db < NEAR {
                return;
            }
            if da < NEAR {
                a = a + (b - a) * ((NEAR - da) / (db - da));
            } else if db < NEAR {
                b = b + (a - b) * ((NEAR - db) / (da - db));
            }
        }
        if let (Some(sa), Some(sb)) = (self.to_screen(a), self.to_screen(b)) {
            self.draws.push(HandleDraw::Line(sa, sb, col, thickness.max(1.0)));
        }
    }

    fn polyline(&mut self, pts: &[Vec3], col: Col32, thickness: f32) {
        for w in pts.windows(2) {
            self.segment(w[0], w[1], col, thickness);
        }
    }

    fn filled_fan(&mut self, c: Vec3, rim: &[Vec3], col: Col32) {
        let Some(sc) = self.to_screen(c) else { return };
        for w in rim.windows(2) {
            if let (Some(a), Some(b)) = (self.to_screen(w[0]), self.to_screen(w[1])) {
                self.draws.push(HandleDraw::Triangle(sc, a, b, col));
            }
        }
    }

    fn dist_to_polyline(&self, m: Vec2, pts: &[Vec3]) -> f32 {
        let mut best = 1e9f32;
        for w in pts.windows(2) {
            if let (Some(a), Some(b)) = (self.to_screen(w[0]), self.to_screen(w[1])) {
                best = best.min(dist_to_segment(m, a, b));
            }
        }
        best
    }

    /// Hover bookkeeping: the nearest candidate of a frame becomes hot for the next one.
    fn hover(&mut self, id: i32, d: f32, threshold: f32) -> bool {
        if self.can_interact && self.active_id == 0 && d < threshold && d < self.next_hot_dist {
            self.next_hot = id;
            self.next_hot_dist = d;
        }
        self.hot_id == id || self.active_id == id
    }

    fn begin_drag(&mut self, id: i32) -> bool {
        if self.active_id == 0 && self.hot_id == id && self.can_interact && self.io.clicked[0] {
            self.active_id = id;
            self.start_mouse = self.io.mouse;
            return true;
        }
        false
    }

    fn dragging(&mut self, id: i32) -> bool {
        if self.active_id != id {
            return false;
        }
        self.active_seen = true;
        if !self.io.down[0] {
            self.active_id = 0;
            return false;
        }
        true
    }

    fn draw_cap(&mut self, kind: i32, s: Vec2, px: f32, col: Col32) {
        let h = (px * 0.5).max(3.0);
        let (a, b) = (Vec2::new(s.x - h, s.y - h), Vec2::new(s.x + h, s.y + h));
        self.draws.push(match kind {
            1 => HandleDraw::Rect(a, b, col, 1.5),
            2 => HandleDraw::Circle(s, h, col, 1.5),
            3 | 6 => HandleDraw::CircleFilled(s, h, col),
            _ => HandleDraw::RectFilled(a, b, col),
        });
    }

    /// One axis slider: line from p along dir (world length `len`) with a cap. Writes the dragged position to `out`.
    #[allow(clippy::too_many_arguments)]
    fn slider_handle(&mut self, id: i32, p: Vec3, dir: Vec3, len: f32, col: Col32, cap: i32, out: &mut Vec3) -> bool {
        let tip = p + dir * len;
        let screen = self.to_screen(p).zip(self.to_screen(tip));
        let m = self.io.mouse;
        let hot = match screen {
            Some((sp, st)) => self.hover(id, dist_to_segment(m, sp, st), 7.0),
            None => false,
        };
        if self.begin_drag(id)
            && let Some((sp, st)) = screen
        {
            self.start_pos = p;
            let (dx, dy) = (st.x - sp.x, st.y - sp.y);
            let l = (dx * dx + dy * dy).sqrt();
            self.drag_screen_dir = if l > 1e-4 { Vec2::new(dx / l, dy / l) } else { Vec2::new(1.0, 0.0) };
            self.px_per_unit = if l > 1e-4 { l / len } else { self.px_per_unit_at(p) };
        }
        let mut changed = false;
        if self.dragging(id) {
            let cur = self.io.mouse;
            let along = ((cur.x - self.start_mouse.x) * self.drag_screen_dir.x
                + (cur.y - self.start_mouse.y) * self.drag_screen_dir.y)
                / self.px_per_unit;
            *out = self.start_pos + dir * along;
            changed = true;
        }
        if let Some((sp, st)) = screen {
            let c = if hot { HOT_COLOR } else { col };
            self.segment(p, tip, c, 2.0);
            if cap == 5 || cap == 6 || cap == 0 {
                // Arrow head as a small filled triangle.
                let (mut dx, mut dy) = (st.x - sp.x, st.y - sp.y);
                let l = (dx * dx + dy * dy).sqrt();
                if l > 1e-3 {
                    dx /= l;
                    dy /= l;
                    self.draws.push(HandleDraw::Triangle(
                        Vec2::new(st.x + dx * 10.0, st.y + dy * 10.0),
                        Vec2::new(st.x - dy * 5.0, st.y + dx * 5.0),
                        Vec2::new(st.x + dy * 5.0, st.y - dx * 5.0),
                        c,
                    ));
                }
            } else {
                self.draw_cap(cap, st, 9.0, c);
            }
        }
        changed
    }

    /// The view-plane drag of a free handle started at `start_pos`.
    fn free_drag_target(&self) -> Vec3 {
        let dx = (self.io.mouse.x - self.start_mouse.x) / self.px_per_unit;
        let dy = (self.io.mouse.y - self.start_mouse.y) / self.px_per_unit;
        self.start_pos + self.cam_right * dx - self.cam_up * dy
    }

    fn op(&mut self, op: i32, text: Option<&str>, inp: &[f32], out: &mut [f32]) -> i32 {
        if !self.active {
            if op == 216
                && let Some(o) = out.first_mut()
            {
                *o = 1.0;
            }
            return -1;
        }
        let count = inp.len();
        let need = |n: usize| count >= n;
        self.counter += 1;
        let id = self.counter;
        let write3 = |out: &mut [f32], v: Vec3| {
            if out.len() >= 3 {
                out[0] = v.x;
                out[1] = v.y;
                out[2] = v.z;
            }
        };
        let arg = |i: usize, d: f32| inp.get(i).copied().unwrap_or(d);
        match op {
            200 => {
                // Line: rgba a b thickness
                if need(10) {
                    self.segment(v3(inp, 4), v3(inp, 7), color_at(inp, 0, 1.0), arg(10, 1.0));
                }
                0
            }
            201 => {
                // WireDisc: rgba c n r thickness
                if need(11) {
                    let pts = circle_points(v3(inp, 4), v3(inp, 7), inp[10], 48);
                    self.polyline(&pts, color_at(inp, 0, 1.0), arg(11, 1.0));
                }
                0
            }
            202 => {
                // WireArc: rgba c n from angle r thickness
                if need(15) {
                    let seg = 4.max((inp[13].abs() as i32) / 6);
                    let pts = arc_points(v3(inp, 4), v3(inp, 7), v3(inp, 10), inp[13], inp[14], seg);
                    self.polyline(&pts, color_at(inp, 0, 1.0), arg(15, 1.0));
                }
                0
            }
            203 => {
                // SolidDisc: rgba c n r
                if need(11) {
                    let pts = circle_points(v3(inp, 4), v3(inp, 7), inp[10], 48);
                    self.filled_fan(v3(inp, 4), &pts, color_at(inp, 0, 1.0));
                }
                0
            }
            204 => {
                // SolidArc: rgba c n from angle r
                if need(15) {
                    let seg = 4.max((inp[13].abs() as i32) / 6);
                    let pts = arc_points(v3(inp, 4), v3(inp, 7), v3(inp, 10), inp[13], inp[14], seg);
                    self.filled_fan(v3(inp, 4), &pts, color_at(inp, 0, 1.0));
                }
                0
            }
            205 => {
                // Label: rgba p
                if need(7)
                    && let (Some(s), Some(t)) = (self.to_screen(v3(inp, 4)), text)
                {
                    self.draws.push(HandleDraw::Text(
                        Vec2::new(s.x + 7.0, s.y - 7.0),
                        gui::rgba(0, 0, 0, 180),
                        t.into(),
                    ));
                    self.draws.push(HandleDraw::Text(Vec2::new(s.x + 6.0, s.y - 8.0), color_at(inp, 0, 1.0), t.into()));
                }
                0
            }
            206 => {
                // DottedLine: rgba a b dash
                if !need(10) {
                    return 0;
                }
                let (Some(a), Some(b)) = (self.to_screen(v3(inp, 4)), self.to_screen(v3(inp, 7))) else { return 0 };
                let dash = arg(10, 4.0).max(2.0);
                let (dx, dy) = (b.x - a.x, b.y - a.y);
                let l = (dx * dx + dy * dy).sqrt();
                let col = color_at(inp, 0, 1.0);
                let mut t = 0.0;
                while t < l {
                    let t1 = l.min(t + dash);
                    self.draws.push(HandleDraw::Line(
                        Vec2::new(a.x + dx * t / l, a.y + dy * t / l),
                        Vec2::new(a.x + dx * t1 / l, a.y + dy * t1 / l),
                        col,
                        1.0,
                    ));
                    t += dash * 2.0;
                }
                0
            }
            207 => {
                // Polyline: rgba width points...
                if !need(11) {
                    return 0;
                }
                let pts: Vec<Vec3> = (5..).step_by(3).take_while(|i| i + 2 < count).map(|i| v3(inp, i)).collect();
                self.polyline(&pts, color_at(inp, 0, 1.0), inp[4]);
                0
            }
            210 => {
                // FreeMoveHandle: rgba p size cap -> p
                if !need(9) {
                    return 0;
                }
                let p = v3(inp, 4);
                let Some(s) = self.to_screen(p) else { return 0 };
                let ppu = self.px_per_unit_at(p);
                let px = (inp[7] * ppu).max(8.0);
                let d = dist(self.io.mouse, s);
                let hot = self.hover(id, d, (px * 0.6).max(7.0));
                if self.begin_drag(id) {
                    self.start_pos = p;
                    self.px_per_unit = ppu;
                }
                let mut changed = 0;
                if self.dragging(id) {
                    write3(out, self.free_drag_target());
                    changed = 1;
                }
                self.draw_cap(inp[8] as i32, s, px, if hot { HOT_COLOR } else { color_at(inp, 0, 1.0) });
                changed
            }
            211 => {
                // Slider: rgba p dir size cap -> p
                if !need(12) {
                    return 0;
                }
                let mut r = v3(inp, 4);
                let changed = self.slider_handle(
                    id,
                    v3(inp, 4),
                    v3(inp, 7).normalize(),
                    inp[10],
                    color_at(inp, 0, 1.0),
                    inp[11] as i32,
                    &mut r,
                );
                if changed {
                    write3(out, r);
                }
                changed as i32
            }
            212 => {
                // PositionHandle: p q -> p
                if !need(7) {
                    return 0;
                }
                let p = v3(inp, 0);
                let q = Quat::new(inp[3], inp[4], inp[5], inp[6]);
                let len = self.handle_size_at(p);
                let axes = [Vec3::new(1.0, 0.0, 0.0), Vec3::new(0.0, 1.0, 0.0), Vec3::new(0.0, 0.0, 1.0)];
                let mut r = p;
                let mut changed = false;
                for (a, axis) in axes.iter().enumerate() {
                    let aid = if a == 0 {
                        id
                    } else {
                        self.counter += 1;
                        self.counter
                    };
                    if self.slider_handle(aid, p, q.rotate(*axis).normalize(), len, AXIS_COLORS[a], 5, &mut r) {
                        changed = true;
                    }
                }
                // Centre: free move in the view plane.
                self.counter += 1;
                let cid = self.counter;
                if let Some(s) = self.to_screen(p) {
                    let m = self.io.mouse;
                    let d = (m.x - s.x).abs().max((m.y - s.y).abs());
                    let hot = self.hover(cid, d, 7.0);
                    if self.begin_drag(cid) {
                        self.start_pos = p;
                        self.px_per_unit = self.px_per_unit_at(p);
                    }
                    if self.dragging(cid) {
                        r = self.free_drag_target();
                        changed = true;
                    }
                    self.draws.push(HandleDraw::Rect(
                        Vec2::new(s.x - 5.0, s.y - 5.0),
                        Vec2::new(s.x + 5.0, s.y + 5.0),
                        if hot { HOT_COLOR } else { gui::rgba(220, 220, 220, 230) },
                        1.5,
                    ));
                }
                if changed {
                    write3(out, r);
                }
                changed as i32
            }
            213 => {
                // RotationHandle: p q -> axis, delta degrees
                if !need(7) {
                    return 0;
                }
                let p = v3(inp, 0);
                let q = Quat::new(inp[3], inp[4], inp[5], inp[6]);
                let r = self.handle_size_at(p);
                let axes = [Vec3::new(1.0, 0.0, 0.0), Vec3::new(0.0, 1.0, 0.0), Vec3::new(0.0, 0.0, 1.0)];
                let c = self.to_screen(p);
                let mut result = 0;
                for (a, ax) in axes.iter().enumerate() {
                    let aid = if a == 0 {
                        id
                    } else {
                        self.counter += 1;
                        self.counter
                    };
                    let axis = q.rotate(*ax).normalize();
                    let ring = circle_points(p, axis, r, 64);
                    let hot = c.is_some() && {
                        let d = self.dist_to_polyline(self.io.mouse, &ring);
                        self.hover(aid, d, 6.0)
                    };
                    let m = self.io.mouse;
                    if self.begin_drag(aid)
                        && let Some(c) = c
                    {
                        self.last_angle = (m.y - c.y).atan2(m.x - c.x);
                    }
                    if self.dragging(aid)
                        && let Some(c) = c
                    {
                        let ang = (m.y - c.y).atan2(m.x - c.x);
                        let mut delta = ang - self.last_angle;
                        while delta > PI {
                            delta -= 2.0 * PI;
                        }
                        while delta < -PI {
                            delta += 2.0 * PI;
                        }
                        self.last_angle = ang;
                        let deg = delta * 180.0 / PI * if axis.dot(self.cam_fwd) > 0.0 { 1.0 } else { -1.0 };
                        if deg != 0.0 && out.len() >= 2 {
                            out[0] = a as f32;
                            out[1] = deg;
                            result = 1;
                        }
                    }
                    self.polyline(&ring, if hot { HOT_COLOR } else { AXIS_COLORS[a] }, 2.0);
                }
                if let Some(c) = c {
                    self.draws.push(HandleDraw::Circle(c, 80.0 * 1.1, gui::rgba(200, 200, 200, 120), 1.0));
                }
                result
            }
            214 => {
                // RadiusHandle: rgba p q r -> r
                if !need(12) {
                    return 0;
                }
                let p = v3(inp, 4);
                let q = Quat::new(inp[7], inp[8], inp[9], inp[10]);
                let radius = inp[11].max(0.0);
                let col = color_at(inp, 0, 1.0);
                for axis in [Vec3::new(1.0, 0.0, 0.0), Vec3::new(0.0, 1.0, 0.0), Vec3::new(0.0, 0.0, 1.0)] {
                    let pts = circle_points(p, q.rotate(axis), radius, 48);
                    self.polyline(&pts, col, 1.0);
                }
                let pts = circle_points(p, self.cam_fwd, radius, 48);
                self.polyline(&pts, col, 1.5);
                let dirs = [self.cam_right, self.cam_right * -1.0, self.cam_up, self.cam_up * -1.0];
                let mut result = 0;
                let sp = self.to_screen(p);
                for (k, dir) in dirs.iter().enumerate() {
                    let hid = if k == 0 {
                        id
                    } else {
                        self.counter += 1;
                        self.counter
                    };
                    let h = p + *dir * radius;
                    let (Some(sp), Some(sh)) = (sp, self.to_screen(h)) else { continue };
                    let d = dist(self.io.mouse, sh);
                    let hot = self.hover(hid, d, 7.0);
                    if self.begin_drag(hid) {
                        self.start_radius = radius;
                        let (dx, dy) = (sh.x - sp.x, sh.y - sp.y);
                        let l = (dx * dx + dy * dy).sqrt();
                        self.drag_screen_dir = if l > 1e-3 { Vec2::new(dx / l, dy / l) } else { Vec2::new(1.0, 0.0) };
                        self.px_per_unit = if l > 1e-3 && radius > 1e-4 { l / radius } else { self.px_per_unit_at(p) };
                    }
                    if self.dragging(hid) {
                        let m = self.io.mouse;
                        let along = ((m.x - self.start_mouse.x) * self.drag_screen_dir.x
                            + (m.y - self.start_mouse.y) * self.drag_screen_dir.y)
                            / self.px_per_unit;
                        if let Some(o) = out.first_mut() {
                            *o = (self.start_radius + along).max(0.0);
                        }
                        result = 1;
                    }
                    self.draw_cap(0, sh, 7.0, if hot { HOT_COLOR } else { col });
                }
                result
            }
            215 => {
                // Button: rgba p size pickSize cap -> clicked
                if !need(10) {
                    return 0;
                }
                let p = v3(inp, 4);
                let Some(s) = self.to_screen(p) else { return 0 };
                let ppu = self.px_per_unit_at(p);
                let (px, pick) = ((inp[7] * ppu).max(6.0), (inp[8] * ppu).max(6.0));
                let d = dist(self.io.mouse, s);
                let hot = self.hover(id, d, pick);
                self.begin_drag(id);
                let mut clicked = 0;
                if self.active_id == id {
                    self.active_seen = true;
                    if !self.io.down[0] {
                        clicked = (hot && d < pick) as i32;
                        self.active_id = 0;
                    }
                }
                self.draw_cap(inp[9] as i32, s, px, if hot { HOT_COLOR } else { color_at(inp, 0, 1.0) });
                clicked
            }
            216 => {
                // HandleSize: p -> size
                if need(3)
                    && let Some(o) = out.first_mut()
                {
                    *o = self.handle_size_at(v3(inp, 0));
                }
                0
            }
            217 => {
                // WorldToGUIPoint: p -> xy
                if need(3)
                    && let Some(s) = self.to_screen(v3(inp, 0))
                    && out.len() >= 2
                {
                    out[0] = s.x - self.min.x;
                    out[1] = s.y - self.min.y;
                }
                0
            }
            219 => {
                // Cap: rgba p size kind
                if need(9)
                    && let Some(s) = self.to_screen(v3(inp, 4))
                {
                    let px = (inp[7] * self.px_per_unit_at(v3(inp, 4))).max(6.0);
                    self.draw_cap(inp[8] as i32, s, px, color_at(inp, 0, 1.0));
                }
                0
            }
            // BeginGUI / EndGUI: handled by `scene_op` (they reach into the immediate-mode GUI).
            _ => 0,
        }
    }
}

/// Floats an op writes back (the managed output spans are sized for their op).
pub(super) fn scene_out_len(op: i32) -> usize {
    match op {
        210..=212 => 3,
        213 | 217 => 2,
        214 | 216 => 1,
        _ => 0,
    }
}

/// One `Handles.*` op (GuiOp 200..299) from managed code.
pub(super) fn scene_op(op: i32, text: Option<&str>, inp: &[f32], out: &mut [f32]) -> i32 {
    match op {
        230 => {
            // BeginGUI: the following GUI calls build UI Toolkit elements in a box over the view.
            let open = SCENE.with(|s| {
                let mut s = s.borrow_mut();
                if s.active && !s.gui_open && s.gui_box.is_some_and(|b| b.is_alive()) {
                    s.gui_open = true;
                    s.gui_used = true;
                    s.gui_box
                } else {
                    None
                }
            });
            if let Some(b) = open {
                imtk::begin(b, false);
            }
            0
        }
        231 => {
            end_scene_gui();
            0
        }
        _ => SCENE.with(|s| s.borrow_mut().op(op, text, inp, out)),
    }
}

fn end_scene_gui() {
    let was_open = SCENE.with(|s| std::mem::replace(&mut s.borrow_mut().gui_open, false));
    if was_open {
        imtk::end();
    }
}

impl EditorApp {
    /// Editor.OnSceneGUI of the selected objects' scripts, SceneView.duringSceneGui and the active custom tool, drawn
    /// on the Scene view's canvas (`img_min`, `w` x `h`: the view's image; `view_proj`: its view * projection).
    /// True when a handle or the scene GUI owns the mouse (the Scene view then skips picking).
    pub fn draw_scene_handles(
        &mut self,
        view: &mut dyn HandleCanvas,
        img_min: Vec2,
        w: i32,
        h: i32,
        view_proj: Mat4,
        builtin_hot: bool,
    ) -> bool {
        let e = self.engine.clone();
        if !e.scripts().ready() {
            return false;
        }
        let io = view.input();
        let root = view.gui_root();
        let gui_box = SCENE.with(|s| {
            let mut s = s.borrow_mut();
            s.active = true;
            s.view_proj = view_proj;
            s.cam_pos = self.cam.position;
            s.cam_fwd = self.cam.forward();
            s.cam_right = self.cam.right();
            s.cam_up = self.cam.up();
            s.ortho = self.cam.ortho;
            s.min = img_min;
            s.size = Vec2::new(w as f32, h as f32);
            s.io = io;
            s.draws.clear();
            let stale = match (s.gui_box, root) {
                (Some(b), Some(r)) => !b.is_alive() || b.parent() != Some(r),
                (None, Some(_)) => true,
                _ => false,
            };
            if stale && let Some(r) = root {
                let b = r.add(VisualElement::new());
                b.set_name("scene-gui");
                b.set_inline_style(
                    "position: absolute; left: 110px; top: 8px; width: 270px; background-color: rgba(30, 31, 36, 0.9); \
                     border-width: 1px; border-color: var(--line); border-radius: 4px; padding: 4px",
                );
                s.gui_box = Some(b.el());
            }
            s.gui_used = false;
            s.can_interact = self.scene_hovered && self.camera_drag == 0 && !builtin_hot && !io.alt;
            s.counter = 0;
            s.gui_hovered = false;
            s.active_seen = false;
            s.gui_box
        });
        view.push_clip_rect(img_min, Vec2::new(img_min.x + w as f32, img_min.y + h as f32));

        let mut comps = Vec::new();
        let selection = self.selected_objects();
        let scripts: Vec<(ObjectIdPair, String, Json)> = {
            let scene = self.scene();
            selection
                .iter()
                .flat_map(|&go| {
                    let scene = &scene;
                    scene.get(go).into_iter().flat_map(move |o| {
                        o.components().iter().filter_map(move |&c| {
                            scene
                                .get_as::<zengine_scene::components::ScriptComponent>(c)
                                .map(|sc| ((c, go), sc.script_type.clone(), sc.fields.clone()))
                        })
                    })
                })
                .collect()
        };
        for ((c, go), ty, fields) in scripts {
            if self.has_managed_inspector(&ty) {
                comps.push(json!({"comp": c, "go": go, "type": ty, "fields": fields}));
            }
        }
        // Nothing scripted draws in the Scene view (the last reply said so): skip the managed call, but ask again twice
        // a second and whenever the code or the selection's scripts change (a handler may subscribe at any time).
        let custom_tool = self.tool == Tool::Custom && !self.custom_tool.is_empty();
        let generation = e.scripts().code_generation();
        let st = &mut self.editor_scripting;
        if comps.is_empty() && !custom_tool && st.scene_gui_idle && st.scene_gui_gen == generation && {
            st.scene_gui_skipped += 1;
            st.scene_gui_skipped < 30
        } {
            if let Some(b) = gui_box {
                b.set_style("display", "none");
            }
            view.pop_clip_rect();
            SCENE.with(|s| {
                let mut s = s.borrow_mut();
                s.active = false;
                s.hot_id = 0;
                s.active_id = 0;
            });
            return false;
        }
        st.scene_gui_skipped = 0;
        st.scene_gui_gen = generation;
        let mut ty = 7; // Repaint
        if self.scene_hovered {
            if io.clicked.iter().any(|&c| c) {
                ty = 0;
            }
            if ty == 7 && io.released.iter().any(|&r| r) {
                ty = 1;
            }
            if ty == 7 && io.dragging {
                ty = 3;
            } else if ty == 7 && (io.mouse_delta.x != 0.0 || io.mouse_delta.y != 0.0) {
                ty = 2;
            }
        }
        let button = if io.clicked[1] || io.released[1] {
            1
        } else if io.clicked[2] || io.released[2] {
            2
        } else {
            0
        };
        let pivot = self.cam.pivot();
        let fwd = self.cam.forward();
        let cp = self.cam.position;
        let cmd = json!({
            "cmd": "sceneGUI",
            "comps": comps,
            "tool": if self.tool == Tool::Custom { self.custom_tool.clone() } else { String::new() },
            "selection": selection,
            "view": [cp.x, cp.y, cp.z, fwd.x, fwd.y, fwd.z, pivot.x, pivot.y, pivot.z, if self.cam.ortho { 1 } else { 0 }],
            "event": {
                "type": ty,
                "mouse": [io.mouse.x - img_min.x, io.mouse.y - img_min.y],
                "delta": [io.mouse_delta.x, io.mouse_delta.y],
                "button": button,
                "shift": io.shift,
                "ctrl": io.ctrl,
                "alt": io.alt,
            },
        });
        self.sync_service_mirror();
        super::begin_gui_pass();
        let r = self.with_scripts_renderer(|_| e.scripts().call(&cmd));
        end_scene_gui();
        // The GUI box shows while the script draws into it; the pointer over it belongs to the box, not to the handles.
        let (gui_used, draws) = SCENE.with(|s| {
            let mut s = s.borrow_mut();
            (s.gui_used, std::mem::take(&mut s.draws))
        });
        let mut gui_hovered = false;
        if let Some(b) = gui_box {
            b.set_style("display", if gui_used { "" } else { "none" });
            if gui_used {
                let r = b.world_bound();
                let sc = view.panel_scale();
                let o = view.origin();
                let m = io.mouse;
                gui_hovered = m.x >= o.x + r.x * sc
                    && m.y >= o.y + r.y * sc
                    && m.x < o.x + r.right() * sc
                    && m.y < o.y + r.bottom() * sc;
            }
        }
        super::end_gui_pass();
        replay(draws, view);
        view.pop_clip_rect();
        let (hot, active) = SCENE.with(|s| {
            let mut s = s.borrow_mut();
            s.active = false;
            s.gui_hovered = gui_hovered;
            if s.active_id != 0 && !s.active_seen {
                s.active_id = 0; // the handle is gone
            }
            s.hot_id = s.next_hot;
            s.next_hot = 0;
            s.next_hot_dist = 1e9;
            (s.hot_id, s.active_id)
        });
        if r.is_object() {
            let changes = r.get("changes").cloned().unwrap_or(Json::Array(Vec::new()));
            self.apply_script_changes(&changes);
        }
        self.editor_scripting.scene_gui_idle = r.get("idle").and_then(Json::as_bool).unwrap_or(false);
        let used = r.get("used").and_then(Json::as_bool).unwrap_or(false);
        used || gui_hovered || hot != 0 || active != 0
    }
}

type ObjectIdPair = (zengine_core::ObjectId, zengine_core::ObjectId);
