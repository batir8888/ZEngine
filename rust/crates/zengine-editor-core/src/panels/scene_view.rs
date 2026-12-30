//! The Scene and Game views (C++ `SceneView.cpp`): rendering the views into render targets ([`EditorApp::render_views`]),
//! the editor camera (`EditorApp::cam`: fly, pan, orbit, zoom, animated view alignment), picking, box selection,
//! the transform tool handles (move / rotate / scale / rect / transform, `EditorApp::tool`, with increment, grid,
//! vertex and surface snapping), the orientation gizmo, scene icons, collider shapes and the physics debugger,
//! scene visibility (`EditorApp::scene_hidden` / `scene_pick_locked`, saved per scene in
//! `Library/SceneVisibility.json`), the Game view (sizes, scale, statistics, gizmos, render toggle, Mute Audio,
//! Maximize On Play; `Library/GameView.json`) and terrain sculpting.
//!
//! Both views are [`Canvas`] elements: the rendered image, the handles and labels are canvas shapes; the overlays
//! (`overlays_uitk`) are elements of the Scene view canvas' panel. World lines (grid, gizmos, colliders, debug
//! lines) go to the renderer's line list before the Scene view is rendered ([`EditorApp::build_scene_overlays`]).
//!
//! Without a renderer (headless tests) the views still run their input, camera, picking and handles; nothing is
//! rendered. The Frame Debugger captures the Game view's render.

use std::collections::HashMap;
use std::hash::{Hash, Hasher};

use zengine_assets::{AssetType, RaycastHit};
use zengine_core::{FastSet, Json, ObjectId};
use zengine_engine::PlayState;
use zengine_math::{Aabb, Color, DEG2RAD, Mat4, PI, Quat, RAD2DEG, Ray, Vec2, Vec3, ray_line_closest_param, ray_plane};
use zengine_physics::{DebugBody, DebugContact};
use zengine_render::{Antialiasing, DrawMode, RenderTarget, Renderer, UiDrawData, ViewParams};
use zengine_scene::Scene;
use zengine_scene::components::{
    AudioReverbZone, AudioSource, BoxCollider, BoxCollider2D, Camera, CapsuleCollider, CapsuleCollider2D,
    CharacterController, CircleCollider2D, EdgeCollider2D, Joint2DRef, Light, Light2D, LightType, MeshCollider,
    MeshRenderer, PolygonCollider2D, ReflectionProbe, SphereCollider, SpriteRenderer, Terrain, Volume,
    resolve_camera_post,
};
use zengine_ui::uitk::Key;

mod game_view;
mod handles;
mod physics_debug;
mod queries;
mod rendering;
mod selection;
mod view;

use crate::app::{EditorApp, Tool};
use crate::gui;
use crate::panels::canvas_uitk::Canvas;
use crate::panels::settings_uitk::PhysicsDebuggerBinding;

const AXIS_COLORS: [Color; 3] =
    [Color::rgba(0.92, 0.28, 0.25, 1.0), Color::rgba(0.45, 0.82, 0.30, 1.0), Color::rgba(0.30, 0.52, 0.95, 1.0)];
const HIGHLIGHT: Color = Color::rgba(1.0, 0.9, 0.25, 1.0);
const UNIT: [Vec3; 3] = [Vec3::new(1.0, 0.0, 0.0), Vec3::new(0.0, 1.0, 0.0), Vec3::new(0.0, 0.0, 1.0)];

// Handle kinds of the transform tools.
const K_MOVE: i32 = 0;
const K_ROTATE: i32 = 1;
const K_SCALE: i32 = 2;
const K_SCALE_ALL: i32 = 3;
const K_RECT: i32 = 4;
const K_RECT_MOVE: i32 = 5;
const K_FREE: i32 = 6;
const K_VERTEX: i32 = 7;

/// Rect tool handles: (hx, hy) of the 4 corners then the 4 edge midpoints.
const RECT_HX: [i32; 8] = [-1, 1, 1, -1, 0, 1, 0, -1];
const RECT_HY: [i32; 8] = [1, 1, -1, -1, 1, 0, -1, 0];

/// Rect tool: a rectangle in the plane of two local axes (u, v) around the pivot, in world units.
#[derive(Clone, Copy, Debug)]
pub struct RectInfo {
    pub origin: Vec3,
    pub u: Vec3,
    pub v: Vec3,
    pub n: Vec3,
    /// Local axes of u and v (scale components).
    pub iu: usize,
    pub iv: usize,
    pub umin: f32,
    pub umax: f32,
    pub vmin: f32,
    pub vmax: f32,
}

impl Default for RectInfo {
    fn default() -> Self {
        Self {
            origin: Vec3::ZERO,
            u: Vec3::ZERO,
            v: Vec3::ZERO,
            n: Vec3::ZERO,
            iu: 0,
            iv: 1,
            umin: -0.5,
            umax: 0.5,
            vmin: -0.5,
            vmax: 0.5,
        }
    }
}

/// The transform handles' interaction state (C++ `GizmoState`).
#[derive(Clone, Copy, Debug)]
pub struct GizmoState {
    pub hover_axis: i32,
    pub hover_kind: i32,
    pub active_axis: i32,
    pub active_kind: i32,
    pub start_pos: Vec3,
    pub start_scale: Vec3,
    pub axis_dir: Vec3,
    pub start_rot: Quat,
    pub start_param: f32,
    /// Rotate: starting in-plane vector.
    pub ref_vec: Vec3,
    pub start_mouse: Vec2,
    /// Free move / rect: drag plane and the first hit.
    pub plane_normal: Vec3,
    pub plane_start: Vec3,
    pub rect: RectInfo,
    /// Vertex snapping: grabbed vertex - pivot.
    pub grab_offset: Vec3,
    pub vertex_marker: bool,
    pub vertex_pos: Vec3,
    pub dragging: bool,
    /// The change made by the current drag (shown next to the handle): offset, angle (degrees), scale factor.
    pub drag_offset: Vec3,
    pub drag_angle: f32,
    pub drag_scale: f32,
}

impl Default for GizmoState {
    fn default() -> Self {
        Self {
            hover_axis: -1,
            hover_kind: -1,
            active_axis: -1,
            active_kind: -1,
            start_pos: Vec3::ZERO,
            start_scale: Vec3::ONE,
            axis_dir: Vec3::ZERO,
            start_rot: Quat::IDENTITY,
            start_param: 0.0,
            ref_vec: Vec3::ZERO,
            start_mouse: Vec2::default(),
            plane_normal: Vec3::ZERO,
            plane_start: Vec3::ZERO,
            rect: RectInfo::default(),
            drag_offset: Vec3::ZERO,
            drag_angle: 0.0,
            drag_scale: 1.0,
            grab_offset: Vec3::ZERO,
            vertex_marker: false,
            vertex_pos: Vec3::ZERO,
            dragging: false,
        }
    }
}

/// Transforms of the selection when a handle drag began.
#[derive(Clone, Copy, Debug)]
struct GroupStart {
    id: ObjectId,
    pos: Vec3,
    rot: Quat,
    scale: Vec3,
}

/// A Game view size: a fixed resolution (`w` x `h`), an aspect ratio, or free (all zero).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GameViewSize {
    pub name: String,
    pub w: i32,
    pub h: i32,
    pub aspect: f32,
}

/// What the physics debugger draws (C++ `physDebug_`).
#[derive(Clone, Copy, Debug, Default)]
pub struct PhysicsDebugOptions {
    pub colliders: bool,
    pub contacts: bool,
    pub selected_only: bool,
}

/// Counters of the last physics debugger frame (C++ `physDebugStats_`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PhysicsDebugStats {
    pub colliders: i32,
    pub awake: i32,
    pub sleeping: i32,
    pub contacts: i32,
}

pub struct State {
    /// GameObject > 3D Object > Terrain turns sculpting on (the brush settings are the Terrain inspector's,
    /// `app.workspace.panels.terrain_*`).
    pub terrain_sculpt: bool,
    terrain_flatten_target: f32,
    terrain_stroke: bool,
    /// Cached terrain brush hover hit: `(terrain_go, mouse_bits, cam_sig, terrain_ver, hit_point)` so stationary
    /// hover without sculpting does not run a CPU raycast every frame.
    terrain_hover_cache: Option<(ObjectId, [u32; 2], u64, u64, Option<Vec3>)>,
    /// Edit-mode idle render signatures: skip re-rendering Scene/Game viewports when nothing visual changed.
    scene_render_sig: Option<u64>,
    game_render_sig: Option<u64>,
    /// Counters incremented whenever Scene/Game view render actually executes (for tests & profiling).
    pub scene_render_count: u64,
    pub game_render_count: u64,
    /// Cloth Inspector toggles Edit-mode Scene view pin painting for mesh cloths (`app.workspace.panels.cloth_*`).
    pub cloth_paint: bool,
    pub scene_rt: Option<RenderTarget>,
    pub game_rt: Option<RenderTarget>,
    /// Size of the Scene view image / of the Game view's render target (C++ `sceneSize_`, `gameSize_`).
    pub scene_size: Vec2,
    pub game_size: Vec2,
    pub gizmo: GizmoState,
    group_start: Vec<GroupStart>,
    /// Rectangle selection in the Scene view.
    box_armed: bool,
    box_active: bool,
    box_start: Vec2,
    /// Animated view alignment (orientation gizmo).
    pub view_anim: bool,
    /// Frames whose mouse delta the camera ignores after the cursor wrapped around the view.
    pub warp_skip: i32,
    view_anim_t: f32,
    view_from_yaw: f32,
    view_from_pitch: f32,
    view_to_yaw: f32,
    view_to_pitch: f32,
    /// Screen position and size of the Scene view image (C++ `sceneImageMin_`, `sceneImageSize_`).
    pub image_min: Vec2,
    pub image_size: Vec2,
    /// The Scene view's matrices this frame (C++ `sceneView_`, `sceneProj_`).
    pub view_matrix: Mat4,
    pub proj_matrix: Mat4,
    // ---- Game view
    pub game_sizes: Vec<GameViewSize>,
    pub builtin_game_sizes: i32,
    pub game_size_index: i32,
    pub custom_game_w: i32,
    pub custom_game_h: i32,
    /// 0: fit to the window.
    pub game_scale: f32,
    /// The scale that fits the whole picture in the window: the default and the smallest scale.
    pub game_fit_scale: f32,
    /// The largest scale of the slider.
    pub game_max_scale: f32,
    pub show_stats: bool,
    pub game_gizmos: bool,
    pub game_render: bool,
    /// The display the Game view shows (cameras with that `targetDisplay`).
    pub game_display: i32,
    pub mute_audio: bool,
    /// Game view statistics: render target size and display scale.
    pub game_stats_screen: (i32, i32),
    pub game_stats_scale: f32,
    // ---- physics debugger
    pub phys_debug: PhysicsDebugOptions,
    pub phys_debug_stats: PhysicsDebugStats,
    // ---- scene visibility
    visibility_scene: String,
    visibility_loaded: bool,
    scene_canvas: Canvas,
    game_canvas: Canvas,
}

impl Default for State {
    fn default() -> Self {
        Self {
            terrain_sculpt: false,
            terrain_flatten_target: 0.0,
            terrain_stroke: false,
            terrain_hover_cache: None,
            scene_render_sig: None,
            game_render_sig: None,
            scene_render_count: 0,
            game_render_count: 0,
            cloth_paint: false,
            scene_rt: None,
            game_rt: None,
            scene_size: Vec2::default(),
            game_size: Vec2::default(),
            gizmo: GizmoState::default(),
            group_start: Vec::new(),
            box_armed: false,
            box_active: false,
            box_start: Vec2::default(),
            view_anim: false,
            warp_skip: 0,
            view_anim_t: 0.0,
            view_from_yaw: 0.0,
            view_from_pitch: 0.0,
            view_to_yaw: 0.0,
            view_to_pitch: 0.0,
            image_min: Vec2::default(),
            image_size: Vec2::new(1.0, 1.0),
            view_matrix: Mat4::IDENTITY,
            proj_matrix: Mat4::IDENTITY,
            game_sizes: Vec::new(),
            builtin_game_sizes: 0,
            game_size_index: 0,
            custom_game_w: 1920,
            custom_game_h: 1080,
            game_scale: 0.0,
            game_fit_scale: 1.0,
            game_max_scale: 5.0,
            show_stats: false,
            game_gizmos: false,
            game_display: 0,
            game_render: true,
            mute_audio: false,
            game_stats_screen: (0, 0),
            game_stats_scale: 1.0,
            phys_debug: PhysicsDebugOptions::default(),
            phys_debug_stats: PhysicsDebugStats::default(),
            visibility_scene: String::new(),
            visibility_loaded: false,
            scene_canvas: Canvas::new("Scene View"),
            game_canvas: Canvas::new("Game View"),
        }
    }
}

// ------------------------------------------------------------------ helpers

fn dist_point_segment_2d(p: Vec2, a: Vec2, b: Vec2) -> f32 {
    let (ab, ap) = (b - a, p - a);
    let len2 = ab.x * ab.x + ab.y * ab.y;
    let t = if len2 > 1e-6 { ((ap.x * ab.x + ap.y * ab.y) / len2).clamp(0.0, 1.0) } else { 0.0 };
    let c = a + ab * t;
    ((p.x - c.x) * (p.x - c.x) + (p.y - c.y) * (p.y - c.y)).sqrt()
}

fn dist2d(a: Vec2, b: Vec2) -> f32 {
    ((a.x - b.x) * (a.x - b.x) + (a.y - b.y) * (a.y - b.y)).sqrt()
}

fn perp_basis(n: Vec3) -> (Vec3, Vec3) {
    let r = if n.y.abs() > 0.9 { Vec3::new(1.0, 0.0, 0.0) } else { Vec3::new(0.0, 1.0, 0.0) };
    let u = n.cross(r).normalize();
    let v = n.cross(u).normalize();
    (u, v)
}

fn point_in_quad(p: Vec2, q: &[Vec2; 4]) -> bool {
    let mut inside = false;
    let mut j = 3;
    for i in 0..4 {
        if ((q[i].y > p.y) != (q[j].y > p.y)) && (p.x < (q[j].x - q[i].x) * (p.y - q[i].y) / (q[j].y - q[i].y) + q[i].x)
        {
            inside.toggle();
        }
        j = i;
    }
    inside
}

/// A colour with its alpha scaled, as `gui::Col32` (C++ `col` lambdas).
fn col32(c: Color, alpha: f32) -> gui::Col32 {
    gui::from_color(Color::rgba(c.r, c.g, c.b, c.a * alpha))
}

fn rect_corner(r: &RectInfo, k: usize) -> Vec3 {
    let uu = match RECT_HX[k] {
        x if x < 0 => r.umin,
        x if x > 0 => r.umax,
        _ => (r.umin + r.umax) * 0.5,
    };
    let vv = match RECT_HY[k] {
        y if y < 0 => r.vmin,
        y if y > 0 => r.vmax,
        _ => (r.vmin + r.vmax) * 0.5,
    };
    r.origin + r.u * uu + r.v * vv
}

/// The object and all its descendants.
fn subtree(scene: &Scene, go: ObjectId, out: &mut Vec<ObjectId>) {
    out.push(go);
    for &c in scene.transform(go).children() {
        subtree(scene, c, out);
    }
}

/// Points of a PolygonCollider2D / EdgeCollider2D (JSON [[x, y], ...]) moved by `off`.
fn json_points(j: &Json, off: zengine_math::Vec2) -> Vec<zengine_math::Vec2> {
    j.as_array()
        .map(|a| {
            a.iter()
                .filter_map(|p| {
                    let p = p.as_array().filter(|p| p.len() >= 2)?;
                    Some(Vec2::new(p[0].as_f64()? as f32 + off.x, p[1].as_f64()? as f32 + off.y))
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Outlines of a 2D collider in the XY plane of its object (and joint anchors); false for other components.
fn draw_collider_2d(r: &mut Renderer, world: &Mat4, lossy: Vec3, c: &dyn zengine_scene::Component, gc: Color) -> bool {
    let poly = |r: &mut Renderer, pts: &[Vec2], closed: bool| {
        let n = pts.len();
        if n == 0 {
            return;
        }
        let segs = if closed { n } else { n - 1 };
        for i in 0..segs {
            let (a, b) = (pts[i], pts[(i + 1) % n]);
            r.draw_line(
                world.transform_point(Vec3::new(a.x, a.y, 0.0)),
                world.transform_point(Vec3::new(b.x, b.y, 0.0)),
                gc,
                true,
            );
        }
    };
    // A capsule / circle outline built in local space (so it follows the object's rotation).
    let stadium = |r: &mut Renderer, center: Vec2, radius: f32, half_len: f32, vertical: bool| {
        let mut pts = Vec::new();
        let n = 12;
        for end in 0..2 {
            let base = if vertical {
                if end == 0 { 0.0 } else { PI }
            } else if end == 0 {
                -PI * 0.5
            } else {
                PI * 0.5
            };
            let sgn = if end == 0 { 1.0 } else { -1.0 };
            for i in 0..=n {
                let a = base + PI * i as f32 / n as f32;
                let cap = if vertical {
                    Vec2::new(center.x, center.y + sgn * half_len)
                } else {
                    Vec2::new(center.x + sgn * half_len, center.y)
                };
                pts.push(Vec2::new(cap.x + a.cos() * radius, cap.y + a.sin() * radius));
            }
        }
        poly(r, &pts, true);
    };
    if let Some(b) = c.downcast_ref::<BoxCollider2D>() {
        let (h, o) = (Vec2::new(b.size.x * 0.5 + b.edge_radius, b.size.y * 0.5 + b.edge_radius), b.base.offset);
        let pts = [
            Vec2::new(o.x - h.x, o.y - h.y),
            Vec2::new(o.x + h.x, o.y - h.y),
            Vec2::new(o.x + h.x, o.y + h.y),
            Vec2::new(o.x - h.x, o.y + h.y),
        ];
        poly(r, &pts, true);
    } else if let Some(ci) = c.downcast_ref::<CircleCollider2D>() {
        // Circles stay round: the largest of the X / Y scales sets the radius.
        let s = lossy.x.abs().max(lossy.y.abs());
        let center = world.transform_point(Vec3::new(ci.base.offset.x, ci.base.offset.y, 0.0));
        let ax = world.transform_dir(Vec3::new(1.0, 0.0, 0.0)).normalize();
        let ay = world.transform_dir(Vec3::new(0.0, 1.0, 0.0)).normalize();
        r.draw_circle(center, ax, ay, ci.radius * s, gc, true, 32);
    } else if let Some(cp) = c.downcast_ref::<CapsuleCollider2D>() {
        let vertical = cp.direction == 0;
        let radius = (if vertical { cp.size.x } else { cp.size.y }) * 0.5;
        let half_len = ((if vertical { cp.size.y } else { cp.size.x }) * 0.5 - radius).max(0.0);
        stadium(r, cp.base.offset, radius, half_len, vertical);
    } else if let Some(pc) = c.downcast_ref::<PolygonCollider2D>() {
        poly(r, &json_points(&pc.points, pc.base.offset), true);
    } else if let Some(ec) = c.downcast_ref::<EdgeCollider2D>() {
        poly(r, &json_points(&ec.points, ec.base.offset), false);
    } else if let Some(j) = Joint2DRef::of(c) {
        let j = j.base();
        let orange = Color::rgba(1.0, 0.75, 0.2, 1.0);
        let a = world.transform_point(Vec3::new(j.anchor.x, j.anchor.y, 0.0));
        r.draw_circle(a, Vec3::new(1.0, 0.0, 0.0), Vec3::new(0.0, 1.0, 0.0), 0.08, orange, true, 12);
        if !j.auto_configure_connected_anchor && j.connected_body == 0 {
            r.draw_line(a, Vec3::new(j.connected_anchor.x, j.connected_anchor.y, a.z), orange, true);
        }
    } else {
        return false;
    }
    true
}

/// A wire capsule along Y (three circles at each end, four side lines).
fn draw_capsule(r: &mut Renderer, center: Vec3, rad: f32, half_cyl: f32, gc: Color) {
    let (top, bot) = (center + Vec3::new(0.0, half_cyl, 0.0), center - Vec3::new(0.0, half_cyl, 0.0));
    let (x, y, z) = (Vec3::new(1.0, 0.0, 0.0), Vec3::new(0.0, 1.0, 0.0), Vec3::new(0.0, 0.0, 1.0));
    for p in [top, bot] {
        r.draw_circle(p, x, z, rad, gc, true, 24);
        r.draw_circle(p, x, y, rad, gc, true, 24);
        r.draw_circle(p, z, y, rad, gc, true, 24);
    }
    for i in 0..4 {
        let a = i as f32 / 4.0 * 2.0 * PI;
        let off = Vec3::new(a.cos() * rad, 0.0, a.sin() * rad);
        r.draw_line(top + off, bot + off, gc, true);
    }
}

fn draw_sphere(r: &mut Renderer, center: Vec3, rad: f32, c: Color, segments: u32) {
    let (x, y, z) = (Vec3::new(1.0, 0.0, 0.0), Vec3::new(0.0, 1.0, 0.0), Vec3::new(0.0, 0.0, 1.0));
    r.draw_circle(center, x, y, rad, c, true, segments);
    r.draw_circle(center, x, z, rad, c, true, segments);
    r.draw_circle(center, y, z, rad, c, true, segments);
}

/// The trigger flag of a 3D collider (None: not a 3D collider).
fn collider_trigger(c: &dyn zengine_scene::Component) -> Option<bool> {
    if let Some(b) = c.downcast_ref::<BoxCollider>() {
        Some(b.base.is_trigger)
    } else if let Some(s) = c.downcast_ref::<SphereCollider>() {
        Some(s.base.is_trigger)
    } else if let Some(cp) = c.downcast_ref::<CapsuleCollider>() {
        Some(cp.base.is_trigger)
    } else {
        c.downcast_ref::<MeshCollider>().map(|m| m.base.is_trigger)
    }
}
