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
    /// `app.panels.terrain_*`).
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
    /// Cloth Inspector toggles Edit-mode Scene view pin painting for mesh cloths (`app.panels.cloth_*`).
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
            inside = !inside;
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

// ------------------------------------------------------------------ queries

impl EditorApp {
    /// The handle size at a world position (world units for ~38% of the view's half height).
    pub fn gizmo_size(&self, pos: Vec3) -> f32 {
        let dist = if self.cam.ortho { self.cam.pivot_distance } else { (pos - self.cam.position).length() };
        (dist * (self.cam.fov * 0.5 * DEG2RAD).tan() * 0.38).max(0.01)
    }

    /// A handle axis of `go`: local for the Scale tool and Local space, else world.
    pub fn gizmo_axis(&self, go: ObjectId, axis: usize) -> Vec3 {
        if self.tool == Tool::Scale || self.local_space {
            return self.scene().rotation(go).rotate(UNIT[axis]).normalize();
        }
        UNIT[axis]
    }

    /// Editor-only hidden flag of an object.
    pub fn is_scene_hidden(&self, id: ObjectId) -> bool {
        self.scene_hidden.contains(&id)
    }

    /// Scene view visibility of an object: its own flag and its layer's (the Scene toolbar's Layers menu).
    pub fn is_scene_visible(&self, scene: &Scene, go: ObjectId) -> bool {
        let layer = scene.get(go).map_or(0, |g| g.layer);
        !self.scene_hidden.contains(&go) && (self.layer_hidden >> (layer & 31)) & 1 == 0
    }

    /// Visible and not locked against picking (own flag and layer).
    pub fn is_scene_pickable(&self, scene: &Scene, go: ObjectId) -> bool {
        let layer = scene.get(go).map_or(0, |g| g.layer);
        self.is_scene_visible(scene, go)
            && !self.scene_pick_locked.contains(&go)
            && (self.layer_locked >> (layer & 31)) & 1 == 0
    }

    /// Objects on hidden layers (and locked ones with `locked`) are added to `set`.
    pub fn add_layer_ignores(&self, set: &mut FastSet<ObjectId>, locked: bool) {
        let mask = self.layer_hidden | if locked { self.layer_locked } else { 0 };
        if mask == 0 {
            return;
        }
        let scene = self.scene();
        for &go in scene.objects() {
            let layer = scene.get(go).map_or(0, |g| g.layer);
            if (mask >> (layer & 31)) & 1 != 0 {
                set.insert(go);
            }
        }
    }

    fn object_bounds(&self, go: ObjectId) -> Option<Aabb> {
        zengine_assets::object_bounds(&mut self.db(), &mut self.scene_mut(), go)
    }

    fn hierarchy_bounds(&self, go: ObjectId) -> Option<Aabb> {
        zengine_assets::hierarchy_bounds(&mut self.db(), &mut self.scene_mut(), go)
    }

    fn raycast_scene(&self, ray: &Ray, ignore: &FastSet<ObjectId>) -> Option<RaycastHit> {
        zengine_assets::raycast(&mut self.db(), &mut self.scene_mut(), ray, 0.0, Some(ignore))
    }

    /// The object under a Scene view ray: renderer geometry, then cameras and lights through a small sphere.
    pub fn pick_object(&mut self, ray: &Ray) -> Option<ObjectId> {
        let mut ignore = self.scene_hidden.clone();
        ignore.extend(self.scene_pick_locked.iter().copied());
        self.add_layer_ignores(&mut ignore, true);
        let (mut best, mut best_dist) = (None, 1e30f32);
        if let Some(hit) = self.raycast_scene(ray, &ignore) {
            best = Some(hit.object);
            best_dist = hit.distance;
        }
        // Cameras and lights have no mesh: pick them through a small sphere around their position.
        let scene = self.scene();
        for &go in scene.objects() {
            if scene.find_component::<Camera>(go).is_none() && scene.find_component::<Light>(go).is_none() {
                continue;
            }
            if !scene.active_in_hierarchy(go) || !self.is_scene_pickable(&scene, go) {
                continue;
            }
            let p = scene.position(go);
            let radius = ((p - self.cam.position).length() * 0.035).max(0.05);
            let oc = p - ray.origin;
            let tca = oc.dot(ray.dir);
            if tca < 0.0 {
                continue;
            }
            let d2 = oc.dot(oc) - tca * tca;
            if d2 <= radius * radius && tca < best_dist {
                best = Some(go);
                best_dist = tca;
            }
        }
        best
    }

    /// Which handles the current tool has.
    fn tool_has(&self, kind: i32) -> bool {
        match self.tool {
            Tool::Move => kind == K_MOVE || kind == K_FREE,
            Tool::Rotate => kind == K_ROTATE,
            Tool::Scale => kind == K_SCALE || kind == K_SCALE_ALL,
            Tool::Transform => matches!(kind, K_MOVE | K_ROTATE | K_SCALE | K_SCALE_ALL | K_FREE),
            Tool::Rect => kind == K_RECT || kind == K_RECT_MOVE,
            _ => false,
        }
    }

    /// Rect tool frame: the plane of the two local axes facing the camera (local XY in 2D mode) and the
    /// selection's extent in it.
    pub fn rect_frame(&self, go: ObjectId) -> RectInfo {
        let rot = self.scene().rotation(go);
        let ax = [rot.rotate(UNIT[0]).normalize(), rot.rotate(UNIT[1]).normalize(), rot.rotate(UNIT[2]).normalize()];
        let mut n = 2;
        if !self.cam.mode_2d {
            let mut best = -1.0;
            for (i, a) in ax.iter().enumerate() {
                let d = a.dot(self.cam.forward()).abs();
                if d > best {
                    best = d;
                    n = i;
                }
            }
        }
        let mut r = RectInfo { iu: if n == 0 { 1 } else { 0 }, iv: if n == 2 { 1 } else { 2 }, ..Default::default() };
        r.u = ax[r.iu];
        r.v = ax[r.iv];
        r.n = ax[n];
        r.origin = self.scene().position(go);
        if let Some(b) = self.hierarchy_bounds(go) {
            (r.umin, r.vmin, r.umax, r.vmax) = (1e30, 1e30, -1e30, -1e30);
            for i in 0..8 {
                let c = Vec3::new(
                    if i & 1 != 0 { b.max.x } else { b.min.x },
                    if i & 2 != 0 { b.max.y } else { b.min.y },
                    if i & 4 != 0 { b.max.z } else { b.min.z },
                );
                let (pu, pv) = ((c - r.origin).dot(r.u), (c - r.origin).dot(r.v));
                r.umin = r.umin.min(pu);
                r.umax = r.umax.max(pu);
                r.vmin = r.vmin.min(pv);
                r.vmax = r.vmax.max(pv);
            }
        } else {
            let h = self.gizmo_size(r.origin) * 0.5;
            (r.umin, r.vmin, r.umax, r.vmax) = (-h, -h, h, h);
        }
        if r.umax - r.umin < 1e-3 {
            r.umin -= 0.05;
            r.umax += 0.05;
        }
        if r.vmax - r.vmin < 1e-3 {
            r.vmin -= 0.05;
            r.vmax += 0.05;
        }
        r
    }

    /// The mesh vertex nearest to `mouse` (Scene view image pixels) among visible objects, within `max_px`.
    /// `only`: the vertices of that object's hierarchy (vertex grab); None: everything outside the selection
    /// (the snap target).
    pub fn nearest_vertex(&self, only: Option<ObjectId>, mouse: Vec2, max_px: f32) -> Option<Vec3> {
        let (view, view_proj) =
            (self.scene_view.view_matrix, self.scene_view.view_matrix * self.scene_view.proj_matrix);
        let (w, h) = (self.scene_view.image_size.x, self.scene_view.image_size.y);
        let mut best = max_px * max_px;
        let mut out = None;
        let candidates: Vec<(ObjectId, String, Mat4)> = {
            let scene = self.scene();
            let mut v = Vec::new();
            for &go in scene.objects() {
                if !scene.active_in_hierarchy(go) || !self.is_scene_visible(&scene, go) {
                    continue;
                }
                let mut in_sel = false;
                let mut t = Some(go);
                while let Some(x) = t {
                    if only.map_or(self.is_selected(x), |o| x == o) {
                        in_sel = true;
                    }
                    t = scene.transform(x).parent();
                }
                if only.is_some() != in_sel {
                    continue; // vertex grab: the selection only; target: everything else
                }
                let Some(cid) = scene.find_component::<MeshRenderer>(go) else { continue };
                let Some(e) = scene.component(cid) else { continue };
                let Some(mr) = e.data.downcast_ref::<MeshRenderer>() else { continue };
                if !e.enabled {
                    continue;
                }
                v.push((go, mr.mesh.clone(), scene.local_to_world(go)));
            }
            v
        };
        for (_, mesh_ref, world) in candidates {
            let Some(mesh) = self.db().load_mesh(&mesh_ref) else { continue };
            for vtx in &mesh.vertices {
                let p = world.transform_point(vtx.position);
                if view.transform_point(p).z < 0.01 {
                    continue;
                }
                let nd = view_proj.project(p);
                let (sx, sy) = ((nd.x * 0.5 + 0.5) * w, (0.5 - nd.y * 0.5) * h);
                let d = (sx - mouse.x) * (sx - mouse.x) + (sy - mouse.y) * (sy - mouse.y);
                if d < best {
                    best = d;
                    out = Some(p);
                }
            }
        }
        out
    }

    /// Pivot: the active object's position. Center: the centre of the selected objects' bounds (positions of
    /// objects without bounds).
    pub fn handle_position(&self, go: ObjectId) -> Vec3 {
        if !self.handle_center {
            return self.scene().position(go);
        }
        let mut b = Aabb::default();
        for g in self.selected_objects() {
            match self.object_bounds(g) {
                Some(ob) => b.encapsulate(&ob),
                None => {
                    let p = self.scene().position(g);
                    b.encapsulate_point(p);
                }
            }
        }
        if b.is_valid() { (b.min + b.max) * 0.5 } else { self.scene().position(go) }
    }
}

// ------------------------------------------------------------------ transform handles

impl EditorApp {
    fn record_group_start(&mut self) {
        let objs = self.selected_objects();
        let e = self.engine.clone();
        let scene = e.scene().borrow();
        self.scene_view.group_start = objs
            .into_iter()
            .map(|g| GroupStart {
                id: g,
                pos: scene.position(g),
                rot: scene.rotation(g),
                scale: scene.transform(g).local_scale,
            })
            .collect();
    }

    fn apply_to_group(&mut self, delta: Vec3) {
        let mut scene = self.scene_mut();
        for gs in &self.scene_view.group_start {
            if scene.is_alive(gs.id) {
                scene.set_position(gs.id, gs.pos + delta);
            }
        }
    }

    /// Hover, press and drag of the transform handles (C++ `UpdateGizmo`; `io`: the Scene view canvas, `ray`: the
    /// mouse ray).
    fn update_gizmo(&mut self, io: &Canvas, go: ObjectId, ray: &Ray, hovered: bool) {
        let pos = self.handle_position(go);
        let size = self.gizmo_size(pos);
        let view = self.scene_view.view_matrix;
        let view_proj = view * self.scene_view.proj_matrix;
        let (w, h) = (self.scene_view.image_size.x, self.scene_view.image_size.y);
        let to_screen = |p: Vec3| {
            let n = view_proj.project(p);
            Vec2::new((n.x * 0.5 + 0.5) * w, (1.0 - (n.y * 0.5 + 0.5)) * h)
        };
        let in_front = |p: Vec3| view.transform_point(p).z > 0.01;
        let img = self.scene_view.image_min;
        let mouse = Vec2::new(io.mouse.x - img.x, io.mouse.y - img.y);
        let transform_tool = self.tool == Tool::Transform;
        let ring_r = if transform_tool { size * 1.4 } else { size * 0.9 };
        let scale_at = if transform_tool { size * 0.55 } else { size };

        if !self.scene_view.gizmo.dragging {
            {
                let g = &mut self.scene_view.gizmo;
                g.hover_axis = -1;
                g.hover_kind = -1;
                g.vertex_marker = false;
            }
            if !hovered || self.camera_drag != 0 || io.alt {
                return;
            }
            // Vertex snapping: hold V, grab the selection's vertex nearest to the mouse.
            if io.key_held(Key::V) && (self.tool_has(K_MOVE) || self.tool_has(K_RECT_MOVE)) {
                if let Some(v) = self.nearest_vertex(Some(go), mouse, 60.0) {
                    let g = &mut self.scene_view.gizmo;
                    g.vertex_marker = true;
                    g.vertex_pos = v;
                    g.hover_kind = K_VERTEX;
                    if io.clicked(0) {
                        g.dragging = true;
                        g.active_kind = K_VERTEX;
                        g.start_pos = pos;
                        g.grab_offset = v - pos;
                        g.drag_offset = Vec3::ZERO;
                        self.record_group_start();
                    }
                }
                return;
            }
            let mut best = 1e30f32;
            let mut hover = (-1, -1);
            let mut consider = |kind: i32, axis: i32, d: f32, limit: f32| {
                if d < limit && d < best {
                    best = d;
                    hover = (kind, axis);
                }
            };
            if in_front(pos) {
                let sp = to_screen(pos);
                if self.tool_has(K_SCALE_ALL) {
                    consider(K_SCALE_ALL, 3, dist2d(mouse, sp), 9.0);
                } else if self.tool_has(K_FREE) {
                    consider(K_FREE, 3, (mouse.x - sp.x).abs().max((mouse.y - sp.y).abs()), 7.0);
                }
            }
            if self.tool != Tool::Rect {
                for i in 0..3 {
                    let dir = self.gizmo_axis(go, i);
                    if self.tool_has(K_SCALE) {
                        let c = pos + dir * scale_at;
                        if in_front(c) {
                            if transform_tool {
                                consider(K_SCALE, i as i32, dist2d(mouse, to_screen(c)), 9.0);
                            } else if in_front(pos) {
                                consider(
                                    K_SCALE,
                                    i as i32,
                                    dist_point_segment_2d(mouse, to_screen(pos), to_screen(c)),
                                    10.0,
                                );
                            }
                        }
                    }
                    if self.tool_has(K_MOVE) {
                        let a = pos + dir * if transform_tool { size * 0.7 } else { 0.0 };
                        let b = pos + dir * size * 1.18;
                        if in_front(a) && in_front(b) {
                            let d = dist_point_segment_2d(mouse, to_screen(a), to_screen(b))
                                + if transform_tool { 0.5 } else { 0.0 };
                            consider(K_MOVE, i as i32, d, 10.0);
                        }
                    }
                    if self.tool_has(K_ROTATE)
                        && let Some(t) = ray_plane(ray, pos, dir)
                    {
                        let d = ((ray.at(t) - pos).length() - ring_r).abs();
                        if d < ring_r * 0.1 {
                            consider(K_ROTATE, i as i32, d / (ring_r * 0.1) * 9.0 + 1.0, 10.0);
                        }
                    }
                }
            }
            if self.tool == Tool::Rect {
                let r = self.rect_frame(go);
                let cu = [r.umin, r.umax, r.umax, r.umin];
                let cv = [r.vmax, r.vmax, r.vmin, r.vmin];
                let mut q = [Vec2::default(); 4];
                let mut vis = true;
                for k in 0..4 {
                    let wp = r.origin + r.u * cu[k] + r.v * cv[k];
                    vis = vis && in_front(wp);
                    q[k] = to_screen(wp);
                }
                if vis {
                    for k in 0..8 {
                        consider(K_RECT, k as i32, dist2d(mouse, to_screen(rect_corner(&r, k))), 9.0);
                    }
                    if hover.0 < 0 && point_in_quad(mouse, &q) {
                        hover = (K_RECT_MOVE, 8);
                    }
                }
            }
            self.scene_view.gizmo.hover_kind = hover.0;
            self.scene_view.gizmo.hover_axis = hover.1;
            if hover.0 >= 0 && io.clicked(0) {
                let a = hover.1;
                let (rot, scale) = {
                    let scene = self.scene();
                    (scene.rotation(go), scene.transform(go).local_scale)
                };
                {
                    let g = &mut self.scene_view.gizmo;
                    g.active_axis = a;
                    g.active_kind = hover.0;
                    g.dragging = true;
                    g.start_pos = pos;
                    g.start_rot = rot;
                    g.start_scale = scale;
                    g.start_mouse = mouse;
                    g.drag_offset = Vec3::ZERO;
                    g.drag_angle = 0.0;
                    g.drag_scale = 1.0;
                }
                self.record_group_start();
                match hover.0 {
                    K_ROTATE => {
                        let dir = self.gizmo_axis(go, a as usize);
                        let g = &mut self.scene_view.gizmo;
                        g.axis_dir = dir;
                        g.ref_vec = match ray_plane(ray, pos, dir) {
                            Some(t) => (ray.at(t) - pos).normalize(),
                            None => dir.cross(Vec3::new(0.0, 1.0, 0.0)).normalize(),
                        };
                    }
                    K_MOVE | K_SCALE => {
                        let dir = self.gizmo_axis(go, a as usize);
                        let g = &mut self.scene_view.gizmo;
                        g.axis_dir = dir;
                        g.start_param = ray_line_closest_param(ray, pos, dir);
                        if hover.0 == K_SCALE && transform_tool {
                            g.start_param = scale_at; // cube handles: scale by distance
                        }
                    }
                    K_FREE => {
                        let n = self.cam.forward();
                        let g = &mut self.scene_view.gizmo;
                        g.plane_normal = n;
                        g.plane_start = ray_plane(ray, pos, n).map_or(pos, |t| ray.at(t));
                    }
                    K_RECT | K_RECT_MOVE => {
                        let r = self.rect_frame(go);
                        let g = &mut self.scene_view.gizmo;
                        g.rect = r;
                        g.plane_normal = r.n;
                        g.plane_start = ray_plane(ray, pos, r.n).map_or(pos, |t| ray.at(t));
                    }
                    _ => {}
                }
            }
            return;
        }

        // ---- dragging
        if !io.down(0) {
            let g = &mut self.scene_view.gizmo;
            g.dragging = false;
            g.active_axis = -1;
            g.active_kind = -1;
            g.vertex_marker = false;
            return;
        }
        let inc = io.ctrl && !io.shift;
        let snap = self.snap;
        let snap_grid = |mut p: Vec3, only_axis: i32| {
            if !snap.grid || snap.grid_size <= 0.0 {
                return p;
            }
            for i in 0..3 {
                if only_axis < 0 || only_axis == i as i32 {
                    p[i] = (p[i] / snap.grid_size).round() * snap.grid_size;
                }
            }
            p
        };
        let g = self.scene_view.gizmo;
        match g.active_kind {
            K_MOVE => {
                let param = ray_line_closest_param(ray, g.start_pos, g.axis_dir);
                let mut delta = param - g.start_param;
                if inc {
                    delta = (delta / snap.move_).round() * snap.move_;
                }
                let mut np = g.start_pos + g.axis_dir * delta;
                if !self.local_space && snap.grid {
                    np = snap_grid(np, g.active_axis);
                }
                self.scene_view.gizmo.drag_offset = np - g.start_pos;
                self.apply_to_group(np - g.start_pos);
                self.mark_changed("Move");
            }
            K_FREE => {
                let mut np = g.start_pos;
                if io.ctrl && io.shift {
                    // Surface snapping: the first surface under the mouse outside the dragged objects.
                    let mut ignore = self.scene_hidden.clone();
                    self.add_layer_ignores(&mut ignore, false);
                    {
                        let scene = self.scene();
                        for gs in &self.scene_view.group_start {
                            if scene.is_alive(gs.id) {
                                let mut sub = Vec::new();
                                subtree(&scene, gs.id, &mut sub);
                                ignore.extend(sub);
                            }
                        }
                    }
                    if let Some(hit) = self.raycast_scene(ray, &ignore) {
                        np = hit.point;
                    }
                } else if let Some(t) = ray_plane(ray, g.start_pos, g.plane_normal) {
                    let mut d = ray.at(t) - g.plane_start;
                    if inc {
                        for i in 0..3 {
                            d[i] = (d[i] / snap.move_).round() * snap.move_;
                        }
                    }
                    np = snap_grid(g.start_pos + d, -1);
                }
                self.scene_view.gizmo.drag_offset = np - g.start_pos;
                self.apply_to_group(np - g.start_pos);
                self.mark_changed("Move");
            }
            K_VERTEX => {
                let m = Vec2::new(io.mouse.x - img.x, io.mouse.y - img.y);
                let mut target = self.nearest_vertex(None, m, 14.0);
                if target.is_none() {
                    let mut ignore = self.scene_hidden.clone();
                    self.add_layer_ignores(&mut ignore, false);
                    ignore.extend(self.scene_view.group_start.iter().map(|gs| gs.id));
                    target = self.raycast_scene(ray, &ignore).map(|h| h.point);
                }
                if let Some(t) = target {
                    let np = t - g.grab_offset;
                    self.scene_view.gizmo.drag_offset = np - g.start_pos;
                    self.apply_to_group(np - g.start_pos);
                    self.scene_view.gizmo.vertex_marker = true;
                    self.scene_view.gizmo.vertex_pos = t;
                    self.mark_changed("Vertex Snap");
                }
            }
            K_ROTATE => {
                let Some(t) = ray_plane(ray, g.start_pos, g.axis_dir) else { return };
                let vec = (ray.at(t) - g.start_pos).normalize();
                let mut ang = g.ref_vec.cross(vec).dot(g.axis_dir).atan2(g.ref_vec.dot(vec)) * RAD2DEG;
                if inc {
                    ang = (ang / snap.rotate).round() * snap.rotate;
                }
                self.scene_view.gizmo.drag_angle = ang;
                let dq = Quat::angle_axis(ang, g.axis_dir);
                let center = self.handle_center;
                let mut scene = self.scene_mut();
                scene.set_rotation(go, dq * g.start_rot);
                // Pivot: the others turn around the active object; Center: everything turns around the centre.
                for gs in &self.scene_view.group_start {
                    if (gs.id == go && !center) || !scene.is_alive(gs.id) {
                        continue;
                    }
                    scene.set_position(gs.id, g.start_pos + dq.rotate(gs.pos - g.start_pos));
                    scene.set_rotation(gs.id, dq * gs.rot);
                }
                drop(scene);
                self.mark_changed("Rotate");
            }
            K_SCALE | K_SCALE_ALL => {
                let all = g.active_kind == K_SCALE_ALL;
                let mut factor = if all {
                    1.0 + (mouse.x - g.start_mouse.x - (mouse.y - g.start_mouse.y)) / 120.0
                } else {
                    let param = ray_line_closest_param(ray, g.start_pos, g.axis_dir);
                    if g.start_param.abs() > 1e-4 { param / g.start_param } else { 1.0 }
                };
                factor = factor.clamp(0.01, 100.0);
                if inc {
                    factor = snap.scale.max((factor / snap.scale).round() * snap.scale);
                }
                self.scene_view.gizmo.drag_scale = factor;
                let axis = g.active_axis.clamp(0, 2) as usize;
                let scaled = |s: Vec3| {
                    if all {
                        return s * factor;
                    }
                    let mut s = s;
                    s[axis] *= factor;
                    s
                };
                let center = self.handle_center;
                let mut scene = self.scene_mut();
                scene.transform_mut(go).local_scale = scaled(g.start_scale);
                for gs in &self.scene_view.group_start {
                    if (gs.id == go && !center) || !scene.is_alive(gs.id) {
                        continue;
                    }
                    scene.transform_mut(gs.id).local_scale = scaled(gs.scale);
                    if center {
                        // Center: the offsets from the centre scale too.
                        let mut off = gs.pos - g.start_pos;
                        if all {
                            off *= factor;
                        } else {
                            off = off + g.axis_dir * (off.dot(g.axis_dir) * (factor - 1.0));
                        }
                        scene.set_position(gs.id, g.start_pos + off);
                    }
                }
                drop(scene);
                self.mark_changed("Scale");
            }
            K_RECT | K_RECT_MOVE => {
                let Some(t) = ray_plane(ray, g.start_pos, g.plane_normal) else { return };
                let r = g.rect;
                let d = ray.at(t) - g.plane_start;
                let (mut du, mut dv) = (d.dot(r.u), d.dot(r.v));
                if inc {
                    du = (du / snap.move_).round() * snap.move_;
                    dv = (dv / snap.move_).round() * snap.move_;
                }
                if g.active_kind == K_RECT_MOVE {
                    let np = snap_grid(g.start_pos + r.u * du + r.v * dv, -1);
                    self.scene_view.gizmo.drag_offset = np - g.start_pos;
                    self.apply_to_group(np - g.start_pos);
                    self.mark_changed("Move");
                    return;
                }
                let k = g.active_axis.clamp(0, 7) as usize;
                let (mut umin, mut umax, mut vmin, mut vmax) = (r.umin, r.umax, r.vmin, r.vmax);
                if RECT_HX[k] < 0 {
                    umin = (r.umin + du).min(r.umax - 1e-3);
                }
                if RECT_HX[k] > 0 {
                    umax = (r.umax + du).max(r.umin + 1e-3);
                }
                if RECT_HY[k] < 0 {
                    vmin = (r.vmin + dv).min(r.vmax - 1e-3);
                }
                if RECT_HY[k] > 0 {
                    vmax = (r.vmax + dv).max(r.vmin + 1e-3);
                }
                let su = (umax - umin) / (r.umax - r.umin);
                let mut sv = (vmax - vmin) / (r.vmax - r.vmin);
                if io.shift && RECT_HX[k] != 0 && RECT_HY[k] != 0 {
                    // Shift on a corner keeps the proportions.
                    sv = su;
                    let hh = (r.vmax - r.vmin) * sv;
                    if RECT_HY[k] < 0 {
                        vmin = r.vmax - hh;
                    } else {
                        vmax = r.vmin + hh;
                    }
                }
                let _ = vmax;
                // The opposite edge stays put: the pivot moves with the scaled rectangle.
                let (pu, pv) = (umin - r.umin * su, vmin - r.vmin * sv);
                let mut s = g.start_scale;
                s[r.iu] *= su;
                s[r.iv] *= sv;
                {
                    let mut scene = self.scene_mut();
                    scene.transform_mut(go).local_scale = s;
                    scene.set_position(go, g.start_pos + r.u * pu + r.v * pv);
                }
                self.mark_changed("Rect Transform");
            }
            _ => {}
        }
    }

    /// The transform tools' handles, drawn on the Scene view canvas as screen-space vector shapes (C++
    /// `DrawGizmo`).
    fn draw_gizmo(&mut self, dl: &Canvas, go: ObjectId) {
        let pos = self.handle_position(go);
        let size = self.gizmo_size(pos);
        let (cam_pos, cam_fwd, cam_right, cam_up) =
            (self.cam.position, self.cam.forward(), self.cam.right(), self.cam.up());
        let view_proj = self.scene_view.view_matrix * self.scene_view.proj_matrix;
        let o = self.scene_view.image_min;
        let (w, h) = (self.scene_view.image_size.x, self.scene_view.image_size.y);
        let ortho = self.cam.ortho;
        let transform_tool = self.tool == Tool::Transform;
        let g = self.scene_view.gizmo;
        let depth = |p: Vec3| (p - cam_pos).dot(cam_fwd);
        let proj = |p: Vec3| {
            let n = view_proj.project(p);
            Vec2::new(o.x + (n.x * 0.5 + 0.5) * w, o.y + (0.5 - n.y * 0.5) * h)
        };
        let visible = |p: Vec3| ortho || depth(p) > 0.02;
        // A world segment clipped to the near plane.
        let seg = |mut a: Vec3, mut b: Vec3, c: gui::Col32, th: f32| {
            if !ortho {
                let near_d = 0.02;
                let (da, db) = (depth(a), depth(b));
                if da < near_d && db < near_d {
                    return;
                }
                if da < near_d {
                    a = a + (b - a) * ((near_d - da) / (db - da));
                } else if db < near_d {
                    b = b + (a - b) * ((near_d - db) / (da - db));
                }
            }
            dl.add_line(proj(a), proj(b), c, th);
        };
        // Pixels covered by a world length at p (screen-parallel).
        let px = |p: Vec3, len: f32| dist2d(proj(p), proj(p + cam_right * len));
        let hot = |kind: i32, axis: i32| {
            (g.hover_kind == kind && g.hover_axis == axis) || (g.active_kind == kind && g.active_axis == axis)
        };
        let axes = [self.gizmo_axis(go, 0), self.gizmo_axis(go, 1), self.gizmo_axis(go, 2)];
        let rect_tool = self.tool == Tool::Rect;
        // A cube cap: its projected silhouette faces, lit from the viewer.
        let cube = |c: Vec3, hs: f32, colr: Color| {
            if !visible(c) {
                return;
            }
            let ax = if rect_tool {
                [Vec3::new(hs, 0.0, 0.0), Vec3::new(0.0, hs, 0.0), Vec3::new(0.0, 0.0, hs)]
            } else {
                [axes[0] * hs, axes[1] * hs, axes[2] * hs]
            };
            for k in 0..3 {
                let mut n = ax[k];
                let facing = n.normalize().dot(cam_fwd);
                if facing.abs() < 1e-3 {
                    continue;
                }
                if facing > 0.0 {
                    n *= -1.0; // the face towards the viewer
                }
                let (a, b) = (ax[(k + 1) % 3], ax[(k + 2) % 3]);
                let fc = c + n;
                let shade = 0.65 + 0.35 * facing.abs();
                let sc = Color::rgba(colr.r * shade, colr.g * shade, colr.b * shade, colr.a);
                dl.add_quad_filled(
                    proj(fc - a - b),
                    proj(fc + a - b),
                    proj(fc + a + b),
                    proj(fc - a + b),
                    col32(sc, 1.0),
                );
            }
        };
        // An arrow cone: tip at `tip`, pointing along `dir`.
        let cone = |tip: Vec3, dir: Vec3, len: f32, radius: f32, c: gui::Col32| {
            let base = tip - dir * len;
            if !visible(tip) || !visible(base) {
                return;
            }
            let (t, b) = (proj(tip), proj(base));
            let r = px(base, radius);
            let (dx, dy) = (t.x - b.x, t.y - b.y);
            let l = (dx * dx + dy * dy).sqrt();
            if l < r * 0.6 {
                dl.add_circle_filled(b, r, c); // seen along the axis
                return;
            }
            let (nx, ny) = (-dy / l * r, dx / l * r);
            dl.add_triangle_filled(t, Vec2::new(b.x + nx, b.y + ny), Vec2::new(b.x - nx, b.y - ny), c);
        };
        if g.vertex_marker {
            cube(g.vertex_pos, size * 0.03, HIGHLIGHT);
        }
        if rect_tool {
            let r = self.rect_frame(go);
            let c = Color::rgba(0.95, 0.95, 0.98, 1.0);
            let corners = [
                r.origin + r.u * r.umin + r.v * r.vmax,
                r.origin + r.u * r.umax + r.v * r.vmax,
                r.origin + r.u * r.umax + r.v * r.vmin,
                r.origin + r.u * r.umin + r.v * r.vmin,
            ];
            let edge = col32(if g.hover_kind == K_RECT_MOVE { HIGHLIGHT } else { c }, 1.0);
            for k in 0..4 {
                seg(corners[k], corners[(k + 1) % 4], edge, 1.5);
            }
            for k in 0..8 {
                let p = rect_corner(&r, k);
                if !visible(p) {
                    continue;
                }
                let sp = proj(p);
                let fill = if hot(K_RECT, k as i32) { HIGHLIGHT } else { Color::rgba(0.35, 0.6, 1.0, 1.0) };
                dl.add_circle_filled(sp, 4.5, col32(fill, 1.0));
                dl.add_circle(sp, 4.5, gui::rgba(20, 20, 24, 200), 1.0);
            }
            if visible(pos) {
                dl.add_circle(proj(pos), 4.0, col32(c, 1.0), 1.5); // pivot
            }
            return;
        }
        let axis_w = 2.5;
        let ring = if transform_tool { size * 1.4 } else { size * 0.9 };
        // Rotation rings first (the halves behind the pivot are dimmed), then axes and caps on top.
        if self.tool_has(K_ROTATE) {
            for (i, &dir) in axes.iter().enumerate() {
                let hc = if hot(K_ROTATE, i as i32) { HIGHLIGHT } else { AXIS_COLORS[i] };
                let (front, back) = (col32(hc, 1.0), col32(hc, 0.28));
                let (u, v) = perp_basis(dir);
                let segs = 72;
                let mut prev = pos + u * ring;
                for k in 1..=segs {
                    let a = k as f32 / segs as f32 * 2.0 * PI;
                    let p = pos + u * (a.cos() * ring) + v * (a.sin() * ring);
                    let behind = ((prev + p) * 0.5 - pos).dot(cam_fwd) > 0.0 && !ortho;
                    seg(prev, p, if behind { back } else { front }, if behind { 1.5 } else { axis_w });
                    prev = p;
                }
            }
            if visible(pos) {
                // The view-aligned outline, like Unity's.
                dl.add_circle(proj(pos), px(pos, ring) + 1.0, gui::rgba(255, 255, 255, 50), 1.0);
            }
        }
        // Axes drawn far to near, so the nearest one stays on top.
        let mut order = [0usize, 1, 2];
        order.sort_by(|&a, &b| depth(pos + axes[b]).total_cmp(&depth(pos + axes[a])));
        for i in order {
            let dir = axes[i];
            if self.tool_has(K_MOVE) {
                let c = col32(if hot(K_MOVE, i as i32) { HIGHLIGHT } else { AXIS_COLORS[i] }, 1.0);
                seg(pos, pos + dir * size, c, axis_w);
                cone(pos + dir * size * 1.18, dir, size * 0.22, size * 0.07, c);
            }
            if self.tool_has(K_SCALE) {
                let c = if hot(K_SCALE, i as i32) { HIGHLIGHT } else { AXIS_COLORS[i] };
                let at = if transform_tool { size * 0.55 } else { size };
                if !transform_tool {
                    seg(pos, pos + dir * size, col32(c, 1.0), axis_w);
                }
                cube(pos + dir * at, size * if transform_tool { 0.045 } else { 0.06 }, c);
            }
        }
        if self.tool_has(K_SCALE_ALL) {
            cube(pos, size * 0.05, if hot(K_SCALE_ALL, 3) { HIGHLIGHT } else { Color::rgba(0.85, 0.85, 0.85, 1.0) });
        } else if self.tool_has(K_FREE) && visible(pos) {
            let (u, v) = (cam_right * (size * 0.05), cam_up * (size * 0.05));
            let c = col32(if hot(K_FREE, 3) { HIGHLIGHT } else { Color::rgba(0.85, 0.85, 0.85, 1.0) }, 1.0);
            dl.add_quad(proj(pos - u - v), proj(pos + u - v), proj(pos + u + v), proj(pos - u + v), c, 1.5);
        }

        // ---- the change made by the drag, relative to the values at its start
        if !g.dragging {
            return;
        }
        let fmt = |v: f32| {
            let v = if v.abs() < 5e-4 { 0.0 } else { v };
            format!("{v:+.2}")
        };
        let label = match g.active_kind {
            K_ROTATE => {
                // The swept sector in the ring's plane, from the grabbed direction.
                let axis = g.axis_dir;
                let steps = ((g.drag_angle.abs() / 4.0).ceil() as i32).clamp(1, 90);
                let ci = g.active_axis.clamp(0, 2) as usize;
                let (fill, edge) = (col32(AXIS_COLORS[ci], 0.22), col32(AXIS_COLORS[ci], 0.85));
                let at = |t: f32| g.start_pos + Quat::angle_axis(g.drag_angle * t, axis).rotate(g.ref_vec) * ring;
                if visible(g.start_pos) {
                    let c = proj(g.start_pos);
                    let mut prev = at(0.0);
                    for k in 1..=steps {
                        let p = at(k as f32 / steps as f32);
                        if visible(prev) && visible(p) {
                            dl.add_triangle_filled(c, proj(prev), proj(p), fill);
                        }
                        prev = p;
                    }
                    seg(g.start_pos, at(0.0), edge, 1.5);
                    seg(g.start_pos, at(1.0), edge, 1.5);
                }
                format!("{:.1}\u{b0}", g.drag_angle)
            }
            K_SCALE | K_SCALE_ALL => {
                let s = self.scene().transform(go).local_scale;
                format!("\u{d7}{:.3}   ({:.2}, {:.2}, {:.2})", g.drag_scale, s.x, s.y, s.z)
            }
            K_RECT => {
                let s = self.scene().transform(go).local_scale;
                format!(
                    "Size \u{d7}({:.2}, {:.2}, {:.2})",
                    s.x / g.start_scale.x.max(1e-6),
                    s.y / g.start_scale.y.max(1e-6),
                    s.z / g.start_scale.z.max(1e-6)
                )
            }
            _ => {
                // Move: a line back to where the drag started.
                let d = g.drag_offset;
                if visible(g.start_pos) && visible(g.start_pos + d) {
                    let (a, b) = (proj(g.start_pos), proj(g.start_pos + d));
                    dl.add_line(a, b, gui::rgba(255, 255, 255, 140), 1.0);
                    dl.add_circle_filled(a, 3.0, gui::rgba(255, 255, 255, 160));
                }
                format!("\u{394} {}  {}  {}", fmt(d.x), fmt(d.y), fmt(d.z))
            }
        };
        let anchor = if visible(pos) { proj(pos) } else { dl.mouse };
        let ts = dl.calc_text_size(&label);
        let tl = Vec2::new(anchor.x + 18.0, anchor.y - ts.y - 22.0);
        dl.add_rect_filled(
            Vec2::new(tl.x - 5.0, tl.y - 3.0),
            Vec2::new(tl.x + ts.x + 5.0, tl.y + ts.y + 3.0),
            gui::rgba(24, 24, 28, 210),
            3.0,
        );
        dl.add_text(tl, gui::rgba(235, 235, 240, 255), &label);
    }
}

// ------------------------------------------------------------------ visibility, selection

impl EditorApp {
    /// Scene View/Toggle Visibility (H): hides or shows the selection (and its children) in the Scene view.
    pub fn toggle_selection_visibility(&mut self) {
        if self.selected == 0 {
            return;
        }
        let hide = !self.is_scene_hidden(self.selected);
        let mut ids = self.extra_selection.clone();
        ids.push(self.selected);
        let mut set = std::mem::take(&mut self.scene_hidden);
        for id in ids {
            if self.scene().is_alive(id) {
                self.set_scene_flag(&mut set, id, hide, true);
            }
        }
        self.scene_hidden = set;
        self.save_scene_visibility();
    }

    /// Adds or removes an object (and with `recursive` its descendants) from a visibility / pick-lock set.
    pub fn set_scene_flag(&self, set: &mut FastSet<ObjectId>, go: ObjectId, on: bool, recursive: bool) {
        let ids = if recursive {
            let mut v = Vec::new();
            subtree(&self.scene(), go, &mut v);
            v
        } else {
            vec![go]
        };
        for id in ids {
            if on {
                set.insert(id);
            } else {
                set.remove(&id);
            }
        }
    }

    fn visibility_file(&self) -> std::path::PathBuf {
        self.engine.project_root().join("Library").join("SceneVisibility.json")
    }

    /// Loads the hidden / pick-locked objects of the open scene when the scene changed.
    pub fn sync_scene_visibility(&mut self) {
        let path = self.scene().path.clone();
        if self.scene_view.visibility_loaded && path == self.scene_view.visibility_scene {
            return;
        }
        self.scene_view.visibility_loaded = true;
        self.scene_view.visibility_scene = path.clone();
        self.scene_hidden.clear();
        self.scene_pick_locked.clear();
        if path.is_empty() {
            return;
        }
        let Ok(text) = zengine_core::files::read_text_file(self.visibility_file()) else { return };
        let Ok(j) = serde_json::from_str::<Json>(&text) else { return };
        let Some(s) = j.get(&path).filter(|s| s.is_object()) else { return };
        let ids = |k: &str| -> Vec<ObjectId> {
            s.get(k)
                .and_then(|a| a.as_array())
                .map(|a| a.iter().filter_map(|v| v.as_u64()).map(|v| v as ObjectId).collect())
                .unwrap_or_default()
        };
        self.scene_hidden.extend(ids("hidden"));
        self.scene_pick_locked.extend(ids("locked"));
    }

    /// Writes the open scene's hidden / pick-locked objects to `Library/SceneVisibility.json` (other scenes' entries
    /// are kept).
    pub fn save_scene_visibility(&mut self) {
        if self.scene_view.visibility_scene.is_empty() || self.ephemeral {
            return;
        }
        let file = self.visibility_file();
        let mut j = zengine_core::files::read_text_file(&file)
            .ok()
            .and_then(|t| serde_json::from_str::<Json>(&t).ok())
            .filter(|j| j.is_object())
            .unwrap_or_else(|| Json::Object(Default::default()));
        let sorted = |s: &FastSet<ObjectId>| {
            let mut v: Vec<ObjectId> = s.iter().copied().collect();
            v.sort_unstable();
            Json::from(v)
        };
        let key = self.scene_view.visibility_scene.clone();
        if let Some(o) = j.as_object_mut() {
            if self.scene_hidden.is_empty() && self.scene_pick_locked.is_empty() {
                o.remove(&key);
            } else {
                let mut e = serde_json::Map::new();
                e.insert("hidden".into(), sorted(&self.scene_hidden));
                e.insert("locked".into(), sorted(&self.scene_pick_locked));
                o.insert(key, Json::Object(e));
            }
        }
        if let Some(dir) = file.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = zengine_core::files::write_text_file(&file, &crate::json_dump(&j, 2));
    }

    /// Selects the pickable objects whose bounds centre (or position) projects into the screen rectangle `a`..`b`
    /// of the Scene view image at `img_min` (`additive`: added to the selection).
    pub fn box_select(&mut self, a: Vec2, b: Vec2, img_min: Vec2, img_size: Vec2, additive: bool) {
        let x0 = (a.x.min(b.x) - img_min.x) / img_size.x * 2.0 - 1.0;
        let x1 = (a.x.max(b.x) - img_min.x) / img_size.x * 2.0 - 1.0;
        let y0 = 1.0 - (a.y.max(b.y) - img_min.y) / img_size.y * 2.0;
        let y1 = 1.0 - (a.y.min(b.y) - img_min.y) / img_size.y * 2.0;
        let view = self.scene_view.view_matrix;
        let view_proj = view * self.scene_view.proj_matrix;
        let objects: Vec<ObjectId> = self.scene().objects().to_vec();
        let mut hits = Vec::new();
        for go in objects {
            let ok = {
                let scene = self.scene();
                scene.active_in_hierarchy(go) && self.is_scene_pickable(&scene, go)
            };
            if !ok {
                continue;
            }
            let p = match self.object_bounds(go) {
                Some(bb) => (bb.min + bb.max) * 0.5,
                None => self.scene().position(go),
            };
            if !self.cam.ortho && view.transform_point(p).z <= 0.0 {
                continue; // behind the camera
            }
            let ndc = view_proj.project(p);
            if ndc.x >= x0 && ndc.x <= x1 && ndc.y >= y0 && ndc.y <= y1 {
                hits.push(go);
            }
        }
        if !additive {
            self.select(hits.first().copied().unwrap_or(0));
            if hits.len() > 1 {
                self.extra_selection = hits[1..].to_vec();
            }
            return;
        }
        for id in hits {
            if self.is_selected(id) {
                continue;
            }
            if self.selected == 0 {
                self.select(id);
                continue;
            }
            self.extra_selection.push(id);
        }
    }

    /// Starts the animated turn of the Scene camera to look along `forward` (orientation gizmo).
    pub fn align_scene_view(&mut self, forward: Vec3) {
        let f = forward.normalize();
        let sv = &mut self.scene_view;
        sv.view_from_yaw = self.cam.yaw;
        sv.view_from_pitch = self.cam.pitch;
        sv.view_to_pitch = (-f.y).clamp(-1.0, 1.0).asin() * RAD2DEG;
        sv.view_to_yaw = if f.y.abs() > 0.999 { 0.0 } else { f.x.atan2(f.z) * RAD2DEG };
        while sv.view_to_yaw - sv.view_from_yaw > 180.0 {
            sv.view_to_yaw -= 360.0; // shortest turn
        }
        while sv.view_to_yaw - sv.view_from_yaw < -180.0 {
            sv.view_to_yaw += 360.0;
        }
        sv.view_anim_t = 0.0;
        sv.view_anim = true;
    }
}

// ------------------------------------------------------------------ physics debugger

impl EditorApp {
    /// The collider shapes of one object in a colour (physics debugger).
    fn draw_collider_shapes(&self, r: &mut Renderer, go: ObjectId, gc: Color) {
        let comps: Vec<ObjectId> = self.scene().get(go).map(|g| g.components().to_vec()).unwrap_or_default();
        for cid in comps {
            let is_mesh = self.scene().component(cid).is_some_and(|e| e.data.downcast_ref::<MeshCollider>().is_some());
            if is_mesh {
                // Mesh colliders: the renderer bounds (their computation needs the scene mutably).
                if let Some(b) = self.object_bounds(go) {
                    r.draw_box(&b, gc, true);
                }
                continue;
            }
            let scene = self.scene();
            let (world, ls) = (scene.local_to_world(go), scene.lossy_scale(go));
            let Some(e) = scene.component(cid) else { continue };
            let c = &e.data;
            if let Some(b) = c.downcast_ref::<BoxCollider>() {
                r.draw_oriented_box(&world, b.base.center, b.size * 0.5, gc, true);
            } else if let Some(s) = c.downcast_ref::<SphereCollider>() {
                let center = world.transform_point(s.base.center);
                draw_sphere(r, center, s.radius * ls.x.abs().max(ls.y.abs()).max(ls.z.abs()), gc, 32);
            } else if let Some(cp) = c.downcast_ref::<CapsuleCollider>() {
                let rad = cp.radius * ls.x.abs().max(ls.z.abs());
                let half = (cp.height * ls.y.abs() * 0.5 - rad).max(0.0);
                draw_capsule(r, world.transform_point(cp.base.center), rad, half, gc);
            } else if let Some(cc) = c.downcast_ref::<CharacterController>() {
                let rad = cc.radius * ls.x.abs().max(ls.z.abs());
                let half = (cc.height * ls.y.abs() * 0.5 - rad).max(0.0);
                draw_capsule(r, world.transform_point(cc.center), rad, half, gc);
            } else {
                draw_collider_2d(r, &world, ls, c, gc);
            }
        }
    }

    /// Colliders of every object coloured by body state (static, dynamic awake / sleeping, kinematic, trigger) and
    /// the contacts of the last physics step.
    fn draw_physics_debug(&mut self, r: &mut Renderer) {
        let (bodies, contacts): (Vec<DebugBody>, Vec<DebugContact>) = self.engine.physics().borrow().debug_state();
        let by_go: HashMap<ObjectId, DebugBody> = bodies.iter().map(|b| (b.go, *b)).collect();
        let mut stats = PhysicsDebugStats::default();
        let opts = self.scene_view.phys_debug;
        if opts.colliders {
            let objects: Vec<ObjectId> = self.scene().objects().to_vec();
            for go in objects {
                let (has_collider, trigger) = {
                    let scene = self.scene();
                    if !scene.active_in_hierarchy(go) || !self.is_scene_visible(&scene, go) {
                        continue;
                    }
                    let mut has = false;
                    let mut trig = false;
                    for &cid in scene.get(go).map(|g| g.components()).unwrap_or(&[]) {
                        let Some(e) = scene.component(cid) else { continue };
                        if let Some(t) = collider_trigger(&e.data) {
                            has = true;
                            trig |= t;
                        } else if e.data.downcast_ref::<CharacterController>().is_some() {
                            has = true;
                        }
                    }
                    (has, trig)
                };
                if !has_collider || (opts.selected_only && !self.is_selected(go)) {
                    continue;
                }
                let mut c = Color::rgba(0.55, 0.6, 0.55, 0.8); // static
                if let Some(b) = by_go.get(&go) {
                    if b.sensor || trigger {
                        c = Color::rgba(1.0, 0.85, 0.25, 0.9);
                    } else if b.kinematic {
                        c = Color::rgba(0.75, 0.45, 1.0, 0.95);
                    } else if b.dynamic {
                        c = if b.awake { Color::rgba(0.3, 1.0, 0.4, 1.0) } else { Color::rgba(0.35, 0.55, 1.0, 0.9) };
                    }
                    if b.dynamic && !b.kinematic {
                        if b.awake {
                            stats.awake += 1;
                        } else {
                            stats.sleeping += 1;
                        }
                    }
                } else if trigger {
                    c = Color::rgba(1.0, 0.85, 0.25, 0.9);
                }
                stats.colliders += 1;
                self.draw_collider_shapes(r, go, c);
            }
        }
        if opts.contacts {
            let cc = Color::rgba(1.0, 0.25, 0.2, 1.0);
            for c in &contacts {
                let s = (self.gizmo_size(c.point) * 0.03).max(0.02);
                r.draw_line(c.point - Vec3::new(s, 0.0, 0.0), c.point + Vec3::new(s, 0.0, 0.0), cc, false);
                r.draw_line(c.point - Vec3::new(0.0, s, 0.0), c.point + Vec3::new(0.0, s, 0.0), cc, false);
                r.draw_line(c.point - Vec3::new(0.0, 0.0, s), c.point + Vec3::new(0.0, 0.0, s), cc, false);
                r.draw_line(c.point, c.point + c.normal * (s * 8.0), Color::rgba(1.0, 0.6, 0.2, 1.0), false);
            }
            stats.contacts = contacts.len() as i32;
        }
        self.scene_view.phys_debug_stats = stats;
    }

    /// The bindings of the Physics Debugger's content (`settings_uitk`).
    pub fn physics_debugger_binding() -> PhysicsDebuggerBinding {
        PhysicsDebuggerBinding {
            colliders: |a| &mut a.scene_view.phys_debug.colliders,
            contacts: |a| &mut a.scene_view.phys_debug.contacts,
            selected_only: |a| &mut a.scene_view.phys_debug.selected_only,
            stats: |a| {
                let s = a.scene_view.phys_debug_stats;
                [s.colliders, s.awake, s.sleeping, s.contacts]
            },
        }
    }

    pub fn draw_physics_debugger(&mut self) {
        self.dock_window(
            "Physics Debugger",
            Vec2::new(300.0, 260.0),
            |a| &mut a.show.physics_debugger,
            |app| {
                app.toolkit_window(
                    "Physics Debugger",
                    |f, app| app.build_physics_debugger_ui(f, EditorApp::physics_debugger_binding()),
                    None,
                    0.0,
                    0.0,
                )
            },
        );
    }
}

// ------------------------------------------------------------------ Scene view

impl EditorApp {
    pub fn draw_scene_view(&mut self) {
        let mut open = self.show.scene;
        let shown = crate::dock::dock_begin("Scene", Some(&mut open), 0);
        self.show.scene = open;
        if !shown {
            gui::end();
            self.scene_hovered = false;
            self.scene_focused = false;
            return;
        }
        self.sync_scene_visibility();
        if self.stage.active {
            self.toolkit_panel(
                "Prefab Stage Bar",
                |f, _| {
                    f.root().set_inline_style("background-color: var(--accent-tint); padding: 3px 6px");
                    f.imgui(|app: &mut EditorApp| app.draw_stage_bar(false));
                },
                None,
                30.0,
                0.0,
            );
        }
        // Options row: a UI Toolkit strip; its menus are toolkit popups.
        self.toolkit_window("Scene Toolbar", |f, app| app.build_scene_toolbar_ui(f), None, 26.0, 0.0);
        if self.views_uitk.snap_menu_request {
            self.open_snap_popup(gui::mouse_pos());
            self.views_uitk.snap_menu_request = false;
        }
        let pos = gui::cursor_screen_pos();
        let avail = gui::content_region_avail();
        if avail.x < 8.0 || avail.y < 8.0 {
            gui::end();
            return;
        }
        self.scene_shown = true;
        let (w, h) = (avail.x.floor(), avail.y.floor());
        // The target has device resolution: the UI is drawn stretched by the UI scale, the image stays sharp.
        let ratio = gui::pixel_ratio();
        let (rtw, rth) = ((avail.x * ratio.x).round().max(1.0) as u32, (avail.y * ratio.y).round().max(1.0) as u32);
        if let Some(r) = self.renderer.as_ref() {
            match self.scene_view.scene_rt.as_mut() {
                Some(rt) => r.resize_render_target(rt, rtw, rth),
                None => self.scene_view.scene_rt = Some(r.create_render_target(rtw, rth)),
            }
        }
        self.scene_view.scene_size = Vec2::new(w, h);
        self.scene_view.image_size = Vec2::new(w, h);
        self.scene_view.image_min = pos;
        self.scene_focused = gui::is_window_focused();
        // The view is a canvas: the rendered image, camera navigation, picking and box selection, the transform
        // handles, script Handles, orientation gizmo and labels. The overlays are elements above it.
        let mut view = std::mem::take(&mut self.scene_view.scene_canvas);
        view.draw("##sceneview", Vec2::new(w, h), |dl| self.scene_view_frame(dl, pos, w, h));
        self.scene_view.scene_canvas = view;
        gui::end();
    }

    /// The Scene view canvas' content for one frame.
    fn scene_view_frame(&mut self, dl: &mut Canvas, pos: Vec2, w: f32, h: f32) {
        let dt = gui::io().delta_time;
        let aspect = w / h;
        let full = Vec2::new(pos.x + w, pos.y + h);
        if let Some(rt) = &self.scene_view.scene_rt {
            dl.add_view_image(&rt.unorm_view, pos, full, Vec2::new(0.0, 0.0), Vec2::new(1.0, 1.0), gui::WHITE);
        }
        self.update_scene_overlays_uitk(dl); // overlay panels: elements over the view
        self.scene_hovered = dl.hovered;

        // Asset drop onto the viewport. Prefabs, models and meshes are placed under the cursor (on the surface it
        // hits, else on the ground plane); other assets apply to the object under the cursor, like a Hierarchy drop.
        let drop = dl.dropped().clone();
        if drop.get("type").and_then(|t| t.as_str()) == Some("asset") {
            let path = drop.get("path").and_then(|p| p.as_str()).unwrap_or("").to_string();
            self.scene_view_asset_drop(&path, dl.mouse, pos, w, h);
        }

        // ---- camera control
        if self.scene_hovered && self.camera_drag == 0 && !self.scene_view.gizmo.dragging {
            if dl.clicked(1) {
                self.camera_drag = 1;
            } else if dl.clicked(2) {
                self.camera_drag = 2;
            } else if dl.clicked(0) && dl.alt {
                self.camera_drag = 3;
            }
        }
        if self.camera_drag != 0 {
            self.scene_view.view_anim = false; // manual navigation cancels a view alignment
            let btn = match self.camera_drag {
                1 => 1,
                2 => 2,
                _ => 0,
            };
            if !dl.down(btn) {
                self.camera_drag = 0;
                self.scene_view.warp_skip = 0;
            } else {
                let mut d = dl.mouse_delta;
                if self.scene_view.warp_skip > 0 {
                    self.scene_view.warp_skip -= 1;
                    d = Vec2::default(); // the jump of a cursor wrap
                }
                // Endless navigation: the cursor wraps around the view's edges while the camera is dragged.
                if !self.auto.active {
                    const EDGE: f32 = 3.0;
                    let (x0, y0, x1, y1) = (pos.x + EDGE, pos.y + EDGE, pos.x + w - EDGE, pos.y + h - EDGE);
                    let m = dl.mouse;
                    let mut t = m;
                    if m.x <= x0 {
                        t.x = x1 - 1.0;
                    } else if m.x >= x1 {
                        t.x = x0 + 1.0;
                    }
                    if m.y <= y0 {
                        t.y = y1 - 1.0;
                    } else if m.y >= y1 {
                        t.y = y0 + 1.0;
                    }
                    if (t.x != m.x || t.y != m.y) && x1 > x0 + 8.0 && y1 > y0 + 8.0 {
                        gui::warp_mouse(t);
                        self.scene_view.warp_skip = 2;
                    }
                }
                match self.camera_drag {
                    1 => {
                        self.cam.yaw += d.x * 0.15;
                        self.cam.pitch = (self.cam.pitch + d.y * 0.15).clamp(-89.0, 89.0);
                        let speed = self.overlays.cam_speed * if dl.shift { 3.0 } else { 1.0 } * dt;
                        let mut mv = Vec3::ZERO;
                        if dl.key_held(Key::W) {
                            mv += self.cam.forward();
                        }
                        if dl.key_held(Key::S) {
                            mv -= self.cam.forward();
                        }
                        if dl.key_held(Key::D) {
                            mv += self.cam.right();
                        }
                        if dl.key_held(Key::A) {
                            mv -= self.cam.right();
                        }
                        if dl.key_held(Key::E) {
                            mv += Vec3::new(0.0, 1.0, 0.0);
                        }
                        if dl.key_held(Key::Q) {
                            mv -= Vec3::new(0.0, 1.0, 0.0);
                        }
                        self.cam.position += mv * speed;
                    }
                    2 => {
                        let k = self.cam.pivot_distance.max(0.5) * 0.0016;
                        self.cam.position += self.cam.right() * (-d.x * k) + self.cam.up() * (d.y * k);
                    }
                    _ => {
                        let pivot = self.cam.pivot();
                        self.cam.yaw += d.x * 0.25;
                        self.cam.pitch = (self.cam.pitch + d.y * 0.25).clamp(-89.0, 89.0);
                        self.cam.position = pivot - self.cam.forward() * self.cam.pivot_distance;
                    }
                }
            }
        }
        if self.scene_hovered && dl.wheel != 0.0 && self.camera_drag == 0 {
            let step = dl.wheel * self.cam.pivot_distance * 0.12;
            self.cam.position += self.cam.forward() * step;
            self.cam.pivot_distance = (self.cam.pivot_distance - step).max(0.3);
        }
        // Tool and view keys (Q W E R X F H) are "Scene View" commands of the shortcut manager.

        // ---- matrices, picking, gizmo
        if self.scene_view.view_anim {
            let pivot = self.cam.pivot();
            let sv = &mut self.scene_view;
            sv.view_anim_t = (sv.view_anim_t + dt / 0.25).min(1.0);
            let t = sv.view_anim_t * sv.view_anim_t * (3.0 - 2.0 * sv.view_anim_t);
            self.cam.yaw = sv.view_from_yaw + (sv.view_to_yaw - sv.view_from_yaw) * t;
            self.cam.pitch = sv.view_from_pitch + (sv.view_to_pitch - sv.view_from_pitch) * t;
            self.cam.position = pivot - self.cam.forward() * self.cam.pivot_distance;
            if sv.view_anim_t >= 1.0 {
                sv.view_anim = false;
            }
        }
        if self.cam.mode_2d {
            // 2D mode looks straight along +Z; panning moves in the XY plane.
            self.cam.yaw = 0.0;
            self.cam.pitch = 0.0;
            self.cam.position.z = -50.0;
        }
        self.scene_view.view_matrix = self.cam.view();
        self.scene_view.proj_matrix = self.cam.projection(aspect);
        let mouse = Vec2::new(dl.mouse.x - pos.x, dl.mouse.y - pos.y);
        let (nx, ny) = (mouse.x / w * 2.0 - 1.0, 1.0 - mouse.y / h * 2.0);
        let ray = zengine_assets::screen_ray(&self.scene_view.view_matrix, &self.scene_view.proj_matrix, nx, ny);

        let sel = self.selected_object();
        let mut gizmo_hot = false;
        let mut sculpting = self.terrain_sculpt_frame(dl, sel, &ray);
        if !dl.down(0) {
            self.scene_view.terrain_stroke = false;
        }
        if !sculpting && self.tilemap_scene_tool(&ray) {
            sculpting = true; // tile painting owns the mouse
        }
        if !sculpting && self.cloth_paint_frame(dl, sel, &ray) {
            sculpting = true; // cloth pin painting owns the mouse
        }
        if sculpting {
            gizmo_hot = true;
        }
        match sel {
            Some(s) if self.tool != Tool::Hand && self.tool != Tool::Custom && self.show_gizmos && !sculpting => {
                let hovered = self.scene_hovered;
                self.update_gizmo(dl, s, &ray, hovered);
                gizmo_hot = self.scene_view.gizmo.hover_axis >= 0 || self.scene_view.gizmo.dragging;
            }
            _ => {
                let g = &mut self.scene_view.gizmo;
                g.hover_axis = -1;
                g.dragging = false;
                g.active_axis = -1;
            }
        }
        let icon_hit = if self.show_gizmos { self.draw_scene_icons(dl, !gizmo_hot) } else { None };
        if let Some(s) = sel
            && self.show_gizmos
            && self.tool != Tool::Hand
        {
            self.draw_gizmo(dl, s);
        }
        let view_proj = self.scene_view.view_matrix * self.scene_view.proj_matrix;
        if self.show_gizmos && self.draw_scene_handles(dl, pos, w as i32, h as i32, view_proj, gizmo_hot) {
            gizmo_hot = true; // Editor.OnSceneGUI / Handles
        }
        if !self.cam.mode_2d && self.draw_orientation_gizmo(dl, pos, w) {
            gizmo_hot = true;
        }
        // Click selects on release; dragging from empty space draws a selection rectangle.
        if self.scene_hovered && dl.clicked(0) && !dl.alt && self.camera_drag == 0 && !gizmo_hot {
            self.scene_view.box_armed = true;
            self.scene_view.box_active = false;
            self.scene_view.box_start = dl.mouse;
        }
        if self.scene_view.box_armed {
            if self.camera_drag != 0 || self.scene_view.gizmo.dragging {
                self.scene_view.box_armed = false;
                self.scene_view.box_active = false;
            } else if dl.down(0) {
                let bs = self.scene_view.box_start;
                let (dx, dy) = (dl.mouse.x - bs.x, dl.mouse.y - bs.y);
                if !self.scene_view.box_active && dx * dx + dy * dy > 25.0 {
                    self.scene_view.box_active = true;
                }
                if self.scene_view.box_active {
                    let a = Vec2::new(bs.x.min(dl.mouse.x), bs.y.min(dl.mouse.y));
                    let b = Vec2::new(bs.x.max(dl.mouse.x), bs.y.max(dl.mouse.y));
                    dl.push_clip_rect(pos, full);
                    dl.add_rect_filled(a, b, gui::rgba(90, 140, 230, 40), 0.0);
                    dl.add_rect(a, b, gui::rgba(120, 170, 255, 200), 0.0, 1.0);
                    dl.pop_clip_rect();
                }
            } else {
                if self.scene_view.box_active {
                    let bs = self.scene_view.box_start;
                    self.box_select(bs, dl.mouse, pos, Vec2::new(w, h), dl.shift || dl.ctrl);
                } else {
                    // Icons win over geometry.
                    let hit = icon_hit.or_else(|| self.pick_object(&ray));
                    match hit {
                        Some(id) if dl.ctrl => self.toggle_select(id),
                        Some(id) if dl.shift => {
                            if !self.is_selected(id) {
                                self.extra_selection.push(id);
                            }
                        }
                        _ => self.select(hit.unwrap_or(0)),
                    }
                }
                self.scene_view.box_armed = false;
                self.scene_view.box_active = false;
            }
        }

        // Stats label (the Statistics overlay shows more).
        let stats_overlay = self.overlays.overlays.iter().any(|o| o.id == "stats" && o.visible);
        if !stats_overlay {
            let s = self.renderer.as_ref().map(|r| *r.stats()).unwrap_or_default();
            let txt = format!("{} draw calls   {} tris   {} lights", s.draw_calls, s.triangles, s.lights);
            let ts = dl.calc_text_size(&txt);
            dl.add_text(Vec2::new(pos.x + w - ts.x - 8.0, pos.y + 6.0), gui::rgba(220, 220, 225, 170), &txt);
        }
    }

    /// An asset dropped on the Scene view at screen point `m` (the view's image at `pos`, `w` x `h`).
    fn scene_view_asset_drop(&mut self, path: &str, m: Vec2, pos: Vec2, w: f32, h: f32) {
        let Some(ty) = self.db().find_by_path(path).map(|r| (r.asset_type, r.guid.to_string())) else { return };
        if !self.editing() {
            return;
        }
        let (dnx, dny) = ((m.x - pos.x) / w * 2.0 - 1.0, 1.0 - (m.y - pos.y) / h * 2.0);
        let dray = zengine_assets::screen_ray(&self.scene_view.view_matrix, &self.scene_view.proj_matrix, dnx, dny);
        // Where the cursor points: the first surface, else the ground (XZ plane, XY in 2D mode), else in front of
        // the camera.
        let mut at = dray.origin + dray.dir * 10.0;
        let ground = if self.cam.mode_2d { Vec3::new(0.0, 0.0, 1.0) } else { Vec3::new(0.0, 1.0, 0.0) };
        if let Some(hit) = self.raycast_scene(&dray, &FastSet::default()) {
            at = hit.point;
        } else if let Some(t) = ray_plane(&dray, Vec3::ZERO, ground)
            && t > 0.0
        {
            at = dray.at(t);
        }
        let under = self.pick_object(&dray);
        match ty.0 {
            AssetType::Prefab | AssetType::Model | AssetType::Custom => {
                if let Some(go) = self.instantiate_prefab_asset(path, None) {
                    self.scene_mut().transform_mut(go).local_position = at;
                }
            }
            AssetType::Mesh | AssetType::Texture if ty.0 == AssetType::Mesh || under.is_none() => {
                let name = std::path::Path::new(path).file_stem().map(|s| s.to_string_lossy().into_owned());
                let go = {
                    let mut scene = self.scene_mut();
                    let go = scene.create(&name.unwrap_or_default(), None);
                    if ty.0 == AssetType::Mesh {
                        if let Some(c) = scene.add_component(go, "MeshRenderer")
                            && let Some(mr) = scene.get_as_mut::<MeshRenderer>(c)
                        {
                            mr.mesh = ty.1.clone();
                        }
                    } else if let Some(c) = scene.add_component(go, "SpriteRenderer")
                        && let Some(sr) = scene.get_as_mut::<SpriteRenderer>(c)
                    {
                        sr.sprite = ty.1.clone();
                    }
                    scene.transform_mut(go).local_position = at;
                    go
                };
                self.select(go);
                self.mark_changed("Create Object");
            }
            AssetType::Scene => self.drop_on_hierarchy_object(None, "ZENGINE_ASSET", path),
            _ => {
                if let Some(u) = under {
                    // Material, texture, audio, script, animation.
                    self.drop_on_hierarchy_object(Some(u), "ZENGINE_ASSET", path);
                    self.select(u);
                }
            }
        }
    }

    /// Terrain sculpting with the brush under the mouse (edit mode, terrain selected): true when the brush owns
    /// the mouse.
    fn terrain_sculpt_frame(&mut self, dl: &Canvas, sel: Option<ObjectId>, ray: &Ray) -> bool {
        let Some(sel) = sel else {
            self.scene_view.terrain_hover_cache = None;
            return false;
        };
        let tid = self.scene().find_component::<Terrain>(sel);
        if !self.scene_view.terrain_sculpt
            || tid.is_none()
            || !self.scene_hovered
            || self.camera_drag != 0
            || dl.alt
            || !self.editing()
        {
            self.scene_view.terrain_hover_cache = None;
            return false;
        }
        let Some(tid) = tid else { return false };
        let painting = dl.down(0);
        let hit_point = if painting {
            self.scene_view.terrain_hover_cache = None;
            zengine_assets::raycast_terrain(&mut self.scene_mut(), sel, ray, 0.0).map(|h| h.point)
        } else {
            // Only raycast the selected terrain when the mouse, camera, or terrain actually changed.
            let mouse_bits = [dl.mouse.x.to_bits(), dl.mouse.y.to_bits()];
            let mut h = std::collections::hash_map::DefaultHasher::new();
            for v in [
                self.cam.position.x,
                self.cam.position.y,
                self.cam.position.z,
                self.cam.yaw,
                self.cam.pitch,
                self.cam.fov,
                self.cam.pivot_distance,
            ] {
                v.to_bits().hash(&mut h);
            }
            self.cam.ortho.hash(&mut h);
            let cam_sig = h.finish();
            let terrain_ver = {
                let s = self.scene();
                s.component_version(tid) ^ s.transform_version(sel).rotate_left(17)
            };
            if let Some((c_sel, c_mouse, c_cam, c_ver, c_pt)) = self.scene_view.terrain_hover_cache
                && c_sel == sel
                && c_mouse == mouse_bits
                && c_cam == cam_sig
                && c_ver == terrain_ver
            {
                c_pt
            } else {
                let pt = zengine_assets::raycast_terrain(&mut self.scene_mut(), sel, ray, 0.0).map(|h| h.point);
                self.scene_view.terrain_hover_cache = Some((sel, mouse_bits, cam_sig, terrain_ver, pt));
                pt
            }
        };
        let Some(hit_point) = hit_point else { return false };
        let local = self.scene().local_to_world(sel).inverse().transform_point(hit_point);
        let (mode, radius, strength) =
            (self.panels.terrain_mode, self.panels.terrain_radius, self.panels.terrain_strength);
        let ring =
            if dl.shift && mode == 0 { Color::rgba(1.0, 0.4, 0.3, 1.0) } else { Color::rgba(0.4, 0.9, 1.0, 1.0) };
        if let Some(r) = self.renderer.as_mut() {
            r.draw_circle(
                hit_point + Vec3::new(0.0, 0.05, 0.0),
                Vec3::new(1.0, 0.0, 0.0),
                Vec3::new(0.0, 0.0, 1.0),
                radius,
                ring,
                false,
                48,
            );
        }
        if painting {
            if !self.scene_view.terrain_stroke {
                self.scene_view.terrain_stroke = true;
                self.scene_view.terrain_flatten_target = local.y;
            }
            let dir = if dl.shift && mode == 0 { -1.0 } else { 1.0 };
            let amount =
                if mode == 0 { strength * self.delta_time * dir } else { (strength * self.delta_time * 0.5).min(1.0) };
            let target = self.scene_view.terrain_flatten_target;
            if let Some(t) = self.scene_mut().get_as_mut::<Terrain>(tid) {
                t.brush(local.x, local.z, radius, amount, mode, target);
            }
            self.mark_changed("Sculpt Terrain");
        } else {
            self.scene_view.terrain_stroke = false;
        }
        true
    }

    /// Scene icons of cameras, lights and audio sources: flat screen-space symbols on the Scene view canvas;
    /// clicking one selects its object. Returns the object under the mouse.
    fn draw_scene_icons(&mut self, dl: &mut Canvas, pickable: bool) -> Option<ObjectId> {
        struct Icon {
            go: ObjectId,
            p: Vec2,
            depth: f32,
            kind: i32,
            selected: bool,
            tint: Color,
        }
        let view_proj = self.scene_view.view_matrix * self.scene_view.proj_matrix;
        let o = self.scene_view.image_min;
        let (w, h) = (self.scene_view.image_size.x, self.scene_view.image_size.y);
        let (cam_pos, cam_fwd) = (self.cam.position, self.cam.forward());
        let cats = self.editor_scripting.gizmo_cats.clone();
        let mut icons = Vec::new();
        let mut names = HashMap::new();
        {
            let scene = self.scene();
            let mut seen_icons: zengine_core::FastSet<ObjectId> = zengine_core::FastSet::default();
            let mut push_icon = |go: ObjectId, kind: i32, tint: Color| {
                if !seen_icons.insert(go) || !scene.active_in_hierarchy(go) || !self.is_scene_visible(&scene, go) {
                    return;
                }
                let p = scene.position(go);
                let depth = (p - cam_pos).dot(cam_fwd);
                if !self.cam.ortho && depth < 0.05 {
                    return;
                }
                let n = view_proj.project(p);
                let sp = Vec2::new(o.x + (n.x * 0.5 + 0.5) * w, o.y + (0.5 - n.y * 0.5) * h);
                if sp.x < o.x - 20.0 || sp.y < o.y - 20.0 || sp.x > o.x + w + 20.0 || sp.y > o.y + h + 20.0 {
                    return;
                }
                icons.push(Icon { go, p: sp, depth, kind, selected: self.is_selected(go), tint });
                names.insert(go, scene.get(go).map(|g| g.name.clone()).unwrap_or_default());
            };
            if cats.cameras {
                for e in scene.entries::<Camera>() {
                    push_icon(e.owner, 0, Color::rgba(0.75, 0.82, 0.95, 1.0));
                }
            }
            if cats.lights {
                for e in scene.entries::<Light>() {
                    let c = e.data.color;
                    let kind = if e.data.light_type == LightType::Point as i32 {
                        2
                    } else if e.data.light_type == LightType::Spot as i32 {
                        3
                    } else {
                        1
                    };
                    push_icon(e.owner, kind, Color::rgba(0.55 + c.r * 0.45, 0.55 + c.g * 0.45, 0.45 + c.b * 0.35, 1.0));
                }
            }
            if cats.audio {
                let tint = Color::rgba(0.6, 0.78, 1.0, 1.0);
                for e in scene.entries::<AudioSource>() {
                    push_icon(e.owner, 4, tint);
                }
                for e in scene.entries::<AudioReverbZone>() {
                    push_icon(e.owner, 4, tint);
                }
            }
        }
        icons.sort_by(|a, b| b.depth.total_cmp(&a.depth)); // far first
        let mut hover = None;
        if pickable && dl.hovered && self.camera_drag == 0 {
            for ic in icons.iter().rev() {
                if (dl.mouse.x - ic.p.x).abs() <= 12.0 && (dl.mouse.y - ic.p.y).abs() <= 12.0 {
                    hover = Some(ic.go);
                    break;
                }
            }
        }
        for ic in &icons {
            let hot = Some(ic.go) == hover;
            // Far icons fade a little.
            let fade = if self.cam.ortho { 1.0 } else { (1.15 - ic.depth / 80.0).clamp(0.45, 1.0) };
            let base = if ic.selected { Color::rgba(1.0, 0.86, 0.35, 1.0) } else { ic.tint };
            let fg = col32(base, fade);
            let bg = gui::rgba(24, 25, 30, (170.0 * fade) as u32);
            let edge = if hot { gui::rgba(255, 255, 255, 230) } else { gui::rgba(10, 10, 12, (200.0 * fade) as u32) };
            let c = ic.p;
            dl.add_circle_filled(c, 11.0, bg);
            dl.add_circle(c, 11.0, edge, if hot { 1.5 } else { 1.0 });
            match ic.kind {
                0 => {
                    // Camera: body + lens.
                    dl.add_rect_filled(Vec2::new(c.x - 6.5, c.y - 4.0), Vec2::new(c.x + 2.5, c.y + 4.0), fg, 1.5);
                    dl.add_triangle_filled(
                        Vec2::new(c.x + 2.5, c.y),
                        Vec2::new(c.x + 7.0, c.y - 4.0),
                        Vec2::new(c.x + 7.0, c.y + 4.0),
                        fg,
                    );
                    dl.add_circle_filled(Vec2::new(c.x - 4.0, c.y - 5.5), 2.0, fg);
                    dl.add_circle_filled(Vec2::new(c.x + 0.5, c.y - 5.5), 2.0, fg);
                }
                1 | 3 => {
                    // Directional / spot: sun with rays.
                    dl.add_circle_filled(c, 3.6, fg);
                    for i in 0..8 {
                        let a = i as f32 / 8.0 * 2.0 * PI;
                        let d = Vec2::new(a.cos(), a.sin());
                        dl.add_line(
                            Vec2::new(c.x + d.x * 5.5, c.y + d.y * 5.5),
                            Vec2::new(c.x + d.x * 8.0, c.y + d.y * 8.0),
                            fg,
                            1.4,
                        );
                    }
                    if ic.kind == 3 {
                        dl.add_circle(c, 5.0, fg, 1.0);
                    }
                }
                2 => {
                    // Point: bulb.
                    dl.add_circle_filled(Vec2::new(c.x, c.y - 1.5), 4.8, fg);
                    dl.add_rect_filled(Vec2::new(c.x - 2.5, c.y + 3.0), Vec2::new(c.x + 2.5, c.y + 6.5), fg, 1.0);
                }
                _ => {
                    // Audio: speaker.
                    dl.add_rect_filled(Vec2::new(c.x - 6.0, c.y - 2.5), Vec2::new(c.x - 3.0, c.y + 2.5), fg, 0.0);
                    dl.add_quad_filled(
                        Vec2::new(c.x - 3.0, c.y - 2.5),
                        Vec2::new(c.x + 1.5, c.y - 6.0),
                        Vec2::new(c.x + 1.5, c.y + 6.0),
                        Vec2::new(c.x - 3.0, c.y + 2.5),
                        fg,
                    );
                    dl.add_line(Vec2::new(c.x + 4.0, c.y - 3.0), Vec2::new(c.x + 5.5, c.y), fg, 1.2);
                    dl.add_line(Vec2::new(c.x + 5.5, c.y), Vec2::new(c.x + 4.0, c.y + 3.0), fg, 1.2);
                }
            }
        }
        if let Some(h) = hover {
            dl.set_tooltip(names.get(&h).map(String::as_str).unwrap_or(""));
        }
        hover
    }

    /// Orientation gizmo (top-right corner): axis handles align the view, the centre toggles perspective /
    /// orthographic. True while the pointer is over it.
    fn draw_orientation_gizmo(&mut self, dl: &mut Canvas, img_min: Vec2, width: f32) -> bool {
        struct Axis {
            dir: Vec3,
            color: gui::Col32,
            label: Option<&'static str>,
            p: Vec2,
            depth: f32,
        }
        let r = 32.0;
        let c = Vec2::new(img_min.x + width - r - 22.0, img_min.y + r + 40.0);
        let (right, up, fwd) = (self.cam.right(), self.cam.up(), self.cam.forward());
        let (cx, cy, cz) = (gui::rgba(226, 82, 76, 255), gui::rgba(140, 208, 74, 255), gui::rgba(74, 138, 232, 255));
        let axis = |dir: Vec3, color, label| Axis { dir, color, label, p: Vec2::default(), depth: 0.0 };
        let mut axes = [
            axis(Vec3::new(1.0, 0.0, 0.0), cx, Some("X")),
            axis(Vec3::new(-1.0, 0.0, 0.0), cx, None),
            axis(Vec3::new(0.0, 1.0, 0.0), cy, Some("Y")),
            axis(Vec3::new(0.0, -1.0, 0.0), cy, None),
            axis(Vec3::new(0.0, 0.0, 1.0), cz, Some("Z")),
            axis(Vec3::new(0.0, 0.0, -1.0), cz, None),
        ];
        for a in &mut axes {
            a.p = Vec2::new(c.x + a.dir.dot(right) * r, c.y - a.dir.dot(up) * r);
            a.depth = a.dir.dot(fwd); // > 0: points away from the viewer
        }
        let mut order = [0usize, 1, 2, 3, 4, 5];
        order.sort_by(|&a, &b| axes[b].depth.total_cmp(&axes[a].depth)); // far to near
        let m = dl.mouse;
        let dist2 = |p: Vec2| (m.x - p.x) * (m.x - p.x) + (m.y - p.y) * (m.y - p.y);
        let mut hovered = None;
        for &k in order.iter().rev() {
            // Nearest handle wins; axes along the view line overlap the centre.
            let a = &axes[k];
            let off = dist2d(a.p, c);
            if off > r * 0.3 && dist2(a.p) < 9.0 * 9.0 {
                hovered = Some(k);
                break;
            }
        }
        let proj_label = if self.cam.ortho { "Iso" } else { "Persp" };
        let ls = dl.calc_text_size(proj_label);
        let lp = Vec2::new(c.x - ls.x * 0.5, c.y + r + 12.0);
        let over_label = m.x >= lp.x - 4.0 && m.x <= lp.x + ls.x + 4.0 && m.y >= lp.y - 2.0 && m.y <= lp.y + ls.y + 2.0;
        let over_center = hovered.is_none() && dist2(c) < 10.0 * 10.0;
        let over = dl.hovered && (dist2(c) < (r + 12.0) * (r + 12.0) || over_label);

        dl.add_circle_filled(c, r + 12.0, gui::rgba(30, 31, 36, if over { 200 } else { 150 }));
        for &k in &order {
            let a = &axes[k];
            let hot = over && hovered == Some(k);
            if let Some(label) = a.label {
                dl.add_line(c, a.p, a.color, 2.0);
                dl.add_circle_filled(a.p, 8.5, a.color);
                let ts = dl.calc_text_size(label);
                dl.add_text(Vec2::new(a.p.x - ts.x * 0.5, a.p.y - ts.y * 0.5), gui::rgba(20, 20, 24, 255), label);
            } else {
                let faded = (a.color & 0x00FF_FFFF) | (110u32 << 24);
                dl.add_circle_filled(a.p, 6.5, faded);
            }
            if hot {
                dl.add_circle(a.p, 10.0, gui::rgba(255, 255, 255, 230), 1.5);
            }
        }
        let center_col =
            if over && over_center { gui::rgba(255, 255, 255, 255) } else { gui::rgba(205, 205, 212, 230) };
        let (ca, cb) = (Vec2::new(c.x - 5.0, c.y - 5.0), Vec2::new(c.x + 5.0, c.y + 5.0));
        if self.cam.ortho {
            dl.add_rect(ca, cb, center_col, 1.0, 2.0);
        } else {
            dl.add_rect_filled(ca, cb, center_col, 1.0);
        }
        dl.add_rect_filled(
            Vec2::new(lp.x - 4.0, lp.y - 1.0),
            Vec2::new(lp.x + ls.x + 4.0, lp.y + ls.y + 1.0),
            gui::rgba(30, 31, 36, 170),
            3.0,
        );
        let label_col = if over && over_label { gui::rgba(255, 255, 255, 255) } else { gui::rgba(215, 215, 222, 200) };
        dl.add_text(lp, label_col, proj_label);

        if over && dl.clicked(0) && !dl.alt {
            if let Some(k) = hovered {
                self.align_scene_view(-axes[k].dir); // look from the clicked axis towards the pivot
            } else if over_center || over_label {
                self.cam.ortho = !self.cam.ortho;
            }
        }
        if over && let Some(k) = hovered {
            const NAMES: [&str; 6] = ["Right", "Left", "Top", "Bottom", "Front", "Back"];
            dl.set_tooltip(&format!("{} view", NAMES[k]));
        }
        over
    }
}

// ------------------------------------------------------------------ Game view

impl EditorApp {
    fn game_view_file(&self) -> std::path::PathBuf {
        self.project_root.join("Library").join("GameView.json")
    }

    /// The built-in Game view sizes, then the custom ones and the view settings of `Library/GameView.json`.
    pub fn load_game_view_settings(&mut self) {
        let size = |name: &str, w, h, aspect| GameViewSize { name: name.into(), w, h, aspect };
        let sv = &mut self.scene_view;
        sv.game_sizes = vec![
            size("Free Aspect", 0, 0, 0.0),
            size("16:9", 0, 0, 16.0 / 9.0),
            size("16:10", 0, 0, 16.0 / 10.0),
            size("4:3", 0, 0, 4.0 / 3.0),
            size("5:4", 0, 0, 5.0 / 4.0),
            size("1:1", 0, 0, 1.0),
            size("21:9", 0, 0, 21.0 / 9.0),
            size("Full HD (1920x1080)", 1920, 1080, 0.0),
            size("HD (1280x720)", 1280, 720, 0.0),
            size("QHD (2560x1440)", 2560, 1440, 0.0),
            size("Portrait (1080x1920)", 1080, 1920, 0.0),
        ];
        sv.builtin_game_sizes = sv.game_sizes.len() as i32;
        let Ok(text) = zengine_core::files::read_text_file(self.game_view_file()) else { return };
        let Ok(j) = serde_json::from_str::<Json>(&text) else { return };
        if !j.is_object() {
            return;
        }
        let sv = &mut self.scene_view;
        if let Some(a) = j.get("custom").and_then(|c| c.as_array()) {
            for c in a.iter().filter(|c| c.is_object()) {
                let int = |k: &str| c.get(k).and_then(|v| v.as_i64()).unwrap_or(0) as i32;
                let name = c.get("name").and_then(|v| v.as_str()).unwrap_or("Custom");
                sv.game_sizes.push(size(name, int("w"), int("h"), 0.0));
            }
        }
        let boolean = |k: &str, d: bool| j.get(k).and_then(|v| v.as_bool()).unwrap_or(d);
        sv.game_size_index =
            (j.get("size").and_then(|v| v.as_i64()).unwrap_or(0) as i32).clamp(0, sv.game_sizes.len() as i32 - 1);
        sv.game_scale = (j.get("scale").and_then(|v| v.as_f64()).unwrap_or(0.0) as f32).clamp(0.0, 100.0);
        sv.show_stats = boolean("stats", sv.show_stats);
        sv.game_gizmos = boolean("gizmos", false);
        sv.game_render = boolean("render", true);
        sv.game_display = (j.get("display").and_then(|v| v.as_i64()).unwrap_or(0) as i32).clamp(0, 7);
        self.maximize_on_play = boolean("maximizeOnPlay", false);
        self.scene_view.mute_audio = boolean("muteAudio", false);
    }

    /// The Game view settings as `Library/GameView.json` holds them (C++ key order; "display" only when it is not
    /// Display 1).
    pub fn game_view_settings_json(&self) -> Json {
        let sv = &self.scene_view;
        let custom: Vec<Json> = sv
            .game_sizes
            .iter()
            .skip(sv.builtin_game_sizes.max(0) as usize)
            .map(|s| serde_json::json!({"name": s.name, "w": s.w, "h": s.h}))
            .collect();
        let mut j = serde_json::json!({
            "size": sv.game_size_index,
            "scale": sv.game_scale as f64,
            "stats": sv.show_stats,
            "gizmos": sv.game_gizmos,
            "render": sv.game_render,
            "maximizeOnPlay": self.maximize_on_play,
            "muteAudio": sv.mute_audio,
            "custom": custom,
        });
        if sv.game_display != 0 {
            j["display"] = sv.game_display.into();
        }
        j
    }

    /// The Game view's scale: the chosen one within the slider's range, else the one that fits the window.
    pub fn game_view_scale(&self) -> f32 {
        let sv = &self.scene_view;
        if sv.game_scale > 0.0 { sv.game_scale.clamp(sv.game_fit_scale, sv.game_max_scale) } else { sv.game_fit_scale }
    }

    pub fn save_game_view_settings(&mut self) {
        if self.ephemeral || !self.has_project {
            return;
        }
        let j = self.game_view_settings_json();
        let _ = zengine_core::files::write_text_file(self.game_view_file(), &crate::json_dump(&j, 2));
    }

    pub fn draw_game_view(&mut self) {
        let maximized = self.game_maximized();
        let open = if maximized {
            // Covers the whole dock area while playing; the docked windows keep their places.
            let vp = gui::main_viewport();
            gui::set_next_window_pos(vp.work_pos);
            gui::set_next_window_size(vp.work_size);
            let open = gui::begin("##GameMax", gui::flags::NO_BRING_TO_FRONT_ON_FOCUS);
            if let Some(w) = gui::current_window() {
                gui::bring_window_to_display_front(w);
            }
            self.toolkit_window(
                "Game Maximized Title",
                |f, _| {
                    f.root().set_inline_style(
                        "background-color: var(--bg-chrome); flex-direction: row; align-items: flex-end; padding-left: 2px",
                    );
                    let tab = f.text("Game (Maximized)", "");
                    // As a focused dock tab (dock.rs).
                    tab.set_inline_style(
                        "height: 24px; padding: 0 12px; background-color: var(--bg-panel); border-radius: var(--radius-tab) var(--radius-tab) 0 0; \
                         border-top-width: 2px; border-color: var(--accent); color: var(--text-strong); \
                         -unity-text-align: middle-left",
                    );
                },
                None,
                26.0,
                0.0,
            );
            open
        } else {
            let mut o = self.show.game;
            let shown = crate::dock::dock_begin("Game", Some(&mut o), 0);
            self.show.game = o;
            shown
        };
        if !open {
            gui::end();
            self.game_hovered = false;
            self.game_focused = false;
            return;
        }
        if self.scene_view.game_sizes.is_empty() {
            self.load_game_view_settings();
        }
        self.game_shown = true; // its tab is in front (the target is rendered even when too small to show)

        // ---- toolbar (UI Toolkit)
        let clamp_index = |a: &mut EditorApp| {
            let n = a.scene_view.game_sizes.len() as i32;
            a.scene_view.game_size_index = a.scene_view.game_size_index.clamp(0, (n - 1).max(0));
        };
        clamp_index(self);
        let toolbar_h = if self.views_uitk.game_custom_row { 44.0 } else { 22.0 };
        self.toolkit_window("Game Toolbar", |f, app| app.build_game_toolbar_ui(f), None, toolbar_h, 0.0);
        clamp_index(self);
        let size = self.scene_view.game_sizes[self.scene_view.game_size_index as usize].clone();
        self.engine.audio().borrow_mut().set_muted(self.scene_view.mute_audio);
        self.editor_scripting.game_gizmos = self.scene_view.game_gizmos; // script gizmos are collected for it too

        // ---- size of the render target and of its display
        let avail = gui::content_region_avail();
        if avail.x < 8.0 || avail.y < 8.0 {
            gui::end();
            return;
        }
        let (mut rw, mut rh) = (avail.x, avail.y);
        if size.w > 0 && size.h > 0 {
            rw = size.w as f32;
            rh = size.h as f32;
        } else if size.aspect > 0.0 {
            if rw / rh > size.aspect {
                rw = rh * size.aspect;
            } else {
                rh = rw / size.aspect;
            }
        }
        // As in Unity: the smallest scale shows the whole picture (it fills the window's height or width), larger
        // ones magnify it around the centre of the view.
        let mut fit = (avail.x / rw).min(avail.y / rh);
        if size.w == 0 {
            fit = fit.min(1.0);
        }
        let max_scale = fit.max(1.0) * 5.0;
        self.scene_view.game_fit_scale = fit;
        self.scene_view.game_max_scale = max_scale;
        let mut scale = self.game_view_scale();
        // Aspect / free sizes render at the fitted size (sharp, at device resolution) and zooming magnifies those
        // pixels; fixed resolutions render at their own size.
        if size.w == 0 {
            let ratio = gui::pixel_ratio();
            rw *= ratio.x;
            rh *= ratio.y;
            scale /= ratio.x;
        }
        let (iw, ih) = ((rw as i32).max(1), (rh as i32).max(1));
        if let Some(r) = self.renderer.as_ref() {
            match self.scene_view.game_rt.as_mut() {
                Some(rt) => r.resize_render_target(rt, iw as u32, ih as u32),
                None => self.scene_view.game_rt = Some(r.create_render_target(iw as u32, ih as u32)),
            }
        }
        self.scene_view.game_size = Vec2::new(iw as f32, ih as f32);
        let (dw, dh) = (iw as f32 * scale, ih as f32 * scale);

        // The picture is centred in the view; when it is larger, only its middle part is visible.
        let start = gui::cursor_screen_pos();
        let img_min = Vec2::new(start.x + (avail.x - dw) * 0.5, start.y + (avail.y - dh) * 0.5);
        let vis_min = Vec2::new(img_min.x.max(start.x), img_min.y.max(start.y));
        let vis_max = Vec2::new((img_min.x + dw).min(start.x + avail.x), (img_min.y + dh).min(start.y + avail.y));
        let (vw, vh) = (vis_max.x - vis_min.x, vis_max.y - vis_min.y);
        let uv0 = Vec2::new((vis_min.x - img_min.x) / dw, (vis_min.y - img_min.y) / dh);
        let uv1 = Vec2::new((vis_max.x - img_min.x) / dw, (vis_max.y - img_min.y) / dh);
        gui::set_cursor_screen_pos(vis_min);
        // The view is a canvas (the rendered image and its labels); UI editing draws over it afterwards.
        let mut view = std::mem::take(&mut self.scene_view.game_canvas);
        view.draw("##gameview", Vec2::new(vw, vh), |dl| {
            self.game_hovered = dl.hovered;
            let (img_min, img_max, dw, dh) = (vis_min, vis_max, vw, vh);
            let state = self.engine.state();
            if self.scene_view.game_render {
                if let Some(rt) = &self.scene_view.game_rt {
                    dl.add_view_image(&rt.unorm_view, img_min, img_max, uv0, uv1, gui::WHITE);
                }
            } else {
                dl.add_rect_filled(img_min, img_max, gui::rgba(24, 25, 29, 255), 0.0);
                let msg = "Rendering disabled";
                let ts = dl.calc_text_size(msg);
                dl.add_text(
                    Vec2::new(img_min.x + (dw - ts.x) * 0.5, img_min.y + dh * 0.5),
                    gui::rgba(170, 170, 180, 255),
                    msg,
                );
            }
            if state != PlayState::Edit {
                let c = if state == PlayState::Paused {
                    gui::rgba(230, 160, 40, 255)
                } else {
                    gui::rgba(60, 130, 230, 255)
                };
                dl.add_rect(img_min, img_max, c, 0.0, 2.0);
            }
            let display = self.scene_view.game_display;
            if self.scene_view.game_render && !zengine_engine::display_has_camera(&self.scene(), display) {
                let msg = format!("Display {} No cameras rendering", display + 1);
                let msg = msg.as_str();
                let ts = dl.calc_text_size(msg);
                dl.add_text(
                    Vec2::new(img_min.x + (dw - ts.x) * 0.5, img_min.y + dh * 0.5),
                    gui::rgba(240, 200, 120, 255),
                    msg,
                );
            }
        });
        self.scene_view.game_canvas = view;
        self.game_focused = gui::is_window_focused();

        // Input mapping for scripts (pixels of the render target).
        let ratio = gui::pixel_ratio(); // window client pixels per UI unit
        self.engine.input_origin.set(Vec2::new(img_min.x * ratio.x, img_min.y * ratio.y));
        self.engine.input_scale.set(scale * ratio.x);
        self.engine.screen_width.set(iw);
        self.engine.screen_height.set(ih);

        self.update_ui_editing(img_min, iw, ih, scale);

        if self.scene_view.show_stats {
            // Statistics panel (top-right of the view), above the Game window.
            let (wp, ws) = (gui::window_pos(), gui::window_size());
            self.scene_view.game_stats_screen = (iw, ih);
            self.scene_view.game_stats_scale = scale;
            gui::set_next_window_pos(Vec2::new(wp.x + ws.x - 10.0 - 220.0, wp.y + 66.0));
            gui::set_next_window_size(Vec2::new(220.0, 162.0));
            gui::begin("##gamestats", gui::flags::NO_FOCUS_ON_APPEARING);
            if let Some(w) = gui::current_window() {
                gui::bring_window_to_display_front(w);
            }
            self.toolkit_window("Game Statistics", |f, app| app.build_game_stats_ui(f), None, 0.0, 0.0);
            gui::end();
        }
        gui::end();
    }
}

// ------------------------------------------------------------------ rendering

impl EditorApp {
    /// World lines of the Scene view (C++ `BuildSceneOverlays`): debug lines, nav mesh, ground grid, script
    /// gizmos, camera frustums, light directions and ranges, the selection's colliders, audio ranges and local
    /// volumes, the physics debugger, selection bounds.
    pub fn build_scene_overlays(&mut self) {
        self.draw_nav_mesh_overlay();
        let Some(mut r) = self.renderer.take() else { return };
        self.build_scene_overlays_with(&mut r);
        self.renderer = Some(r);
    }

    fn build_scene_overlays_with(&mut self, r: &mut Renderer) {
        let e = self.engine.clone();
        let cam_pos = self.cam.position;
        for l in e.debug_lines().iter() {
            r.draw_line(l.a, l.b, l.color, true);
        }
        // Ground grid (fades with distance).
        if self.show_grid && self.grid_opacity > 0.0 {
            let k = self.grid_opacity.clamp(0.0, 1.0);
            let dist = cam_pos.y.abs() + 5.0;
            let step = if dist > 40.0 {
                10.0
            } else if dist > 14.0 {
                5.0
            } else {
                1.0
            };
            let n = 40;
            let (cx, cz) = ((cam_pos.x / step).round() * step, (cam_pos.z / step).round() * step);
            let extent = n as f32 * step;
            for i in -n..=n {
                let (x, z) = (cx + i as f32 * step, cz + i as f32 * step);
                let fade = (1.0 - (i as f32).abs() / n as f32) * k;
                let mut c_x = Color::rgba(0.5, 0.5, 0.52, 0.28 * fade);
                let mut c_z = c_x;
                if ((x / step).round() as i64) % 10 == 0 {
                    c_x.a = 0.45 * fade;
                }
                if ((z / step).round() as i64) % 10 == 0 {
                    c_z.a = 0.45 * fade;
                }
                if x.abs() < 1e-3 {
                    c_x = Color::rgba(0.3, 0.5, 0.95, 0.8 * fade); // Z axis (blue)
                }
                if z.abs() < 1e-3 {
                    c_z = Color::rgba(0.92, 0.3, 0.28, 0.8 * fade); // X axis (red)
                }
                r.draw_line(Vec3::new(x, 0.0, cz - extent), Vec3::new(x, 0.0, cz + extent), c_x, true);
                r.draw_line(Vec3::new(cx - extent, 0.0, z), Vec3::new(cx + extent, 0.0, z), c_z, true);
            }
        }
        if !self.show_gizmos {
            return;
        }
        for l in e.gizmo_lines().iter() {
            r.draw_line(l.a, l.b, l.color, true); // OnDrawGizmos...
        }
        let cats = self.editor_scripting.gizmo_cats.clone();
        // Cameras and lights (dense component columns instead of scanning every object in the scene).
        {
            let scene = self.scene();
            if cats.cameras {
                for entry in scene.entries::<Camera>() {
                    let go = entry.owner;
                    if !scene.active_in_hierarchy(go) || !self.is_scene_visible(&scene, go) {
                        continue;
                    }
                    let selected = self.is_selected(go);
                    let p = scene.position(go);
                    let rot = scene.rotation(go);
                    let cam = &entry.data;
                    let c = if selected { Color::rgba(1.0, 0.85, 0.3, 1.0) } else { Color::rgba(0.65, 0.75, 0.9, 0.9) };
                    let len = if selected { 2.0 } else { 1.2 };
                    let hh = (cam.field_of_view * 0.5 * DEG2RAD).tan() * len;
                    let hw = hh * (16.0 / 9.0);
                    let f = p + rot.rotate(Vec3::new(0.0, 0.0, len));
                    let (rt, up) = (rot.rotate(Vec3::new(1.0, 0.0, 0.0)), rot.rotate(Vec3::new(0.0, 1.0, 0.0)));
                    let cs =
                        [f + rt * hw + up * hh, f - rt * hw + up * hh, f - rt * hw - up * hh, f + rt * hw - up * hh];
                    for q in cs {
                        r.draw_line(p, q, c, true);
                    }
                    for k in 0..4 {
                        r.draw_line(cs[k], cs[(k + 1) % 4], c, true);
                    }
                }
            }
            if cats.lights {
                for entry in scene.entries::<Light>() {
                    let go = entry.owner;
                    if !scene.active_in_hierarchy(go) || !self.is_scene_visible(&scene, go) {
                        continue;
                    }
                    let selected = self.is_selected(go);
                    let p = scene.position(go);
                    let s = self.gizmo_size(p) * 0.12;
                    let rot = scene.rotation(go);
                    let l = &entry.data;
                    let c = if selected { Color::rgba(1.0, 0.9, 0.3, 1.0) } else { Color::rgba(0.95, 0.85, 0.45, 0.9) };
                    // (the sun / bulb icon is drawn on the Scene view canvas, draw_scene_icons)
                    if l.light_type != LightType::Point as i32 {
                        let dir = rot.rotate(Vec3::new(0.0, 0.0, 1.0));
                        r.draw_line(p, p + dir * (s * 8.0), c, false);
                        r.draw_arrow_head(p + dir * (s * 8.0), dir, s * 2.0, s * 0.7, c, false);
                    }
                    if l.light_type == LightType::Rectangle as i32 || l.light_type == LightType::Disc as i32 {
                        // The light's shape (it lights along its forward axis).
                        let (rt, up) = (rot.rotate(Vec3::new(1.0, 0.0, 0.0)), rot.rotate(Vec3::new(0.0, 1.0, 0.0)));
                        if l.light_type == LightType::Rectangle as i32 {
                            let (hw, hh) = (l.area_size.x * 0.5, l.area_size.y * 0.5);
                            let cs = [
                                p + rt * hw + up * hh,
                                p - rt * hw + up * hh,
                                p - rt * hw - up * hh,
                                p + rt * hw - up * hh,
                            ];
                            for k in 0..4 {
                                r.draw_line(cs[k], cs[(k + 1) % 4], c, true);
                            }
                        } else {
                            r.draw_circle(p, rt, up, l.area_size.x, c, true, 48);
                        }
                    }
                    if selected && l.light_type != LightType::Directional as i32 {
                        draw_sphere(r, p, l.range, Color::rgba(c.r, c.g, c.b, 0.55), 48);
                    }
                }
            }
        }
        // Colliders, audio ranges and local volumes of the selected object.
        if let Some(sel) = self.selected_object() {
            let skip_colliders = !cats.colliders || self.scene_view.phys_debug.colliders; // the debugger draws them
            let comps: Vec<ObjectId> = self.scene().get(sel).map(|g| g.components().to_vec()).unwrap_or_default();
            let gc = Color::rgba(0.35, 0.95, 0.45, 1.0);
            for cid in comps {
                let is_mesh =
                    self.scene().component(cid).is_some_and(|e| e.data.downcast_ref::<MeshCollider>().is_some());
                if is_mesh {
                    continue; // (the C++ Scene view drew no gizmo for mesh colliders of the selection)
                }
                let scene = self.scene();
                let (world, pos, ls) = (scene.local_to_world(sel), scene.position(sel), scene.lossy_scale(sel));
                let Some(e) = scene.component(cid) else { continue };
                let c = &e.data;
                if cats.audio {
                    if let Some(a) = c.downcast_ref::<AudioSource>().filter(|a| a.spatial_blend > 0.0) {
                        draw_sphere(r, pos, a.min_distance, Color::rgba(0.45, 0.7, 1.0, 0.8), 48);
                        draw_sphere(r, pos, a.max_distance, Color::rgba(0.45, 0.7, 1.0, 0.4), 48);
                    } else if let Some(rz) = c.downcast_ref::<AudioReverbZone>() {
                        draw_sphere(r, pos, rz.min_distance, Color::rgba(0.8, 0.55, 1.0, 0.8), 48);
                        draw_sphere(r, pos, rz.max_distance, Color::rgba(0.8, 0.55, 1.0, 0.4), 48);
                    }
                }
                if let Some(l) = c.downcast_ref::<Light2D>().filter(|l| l.light_type == 1) {
                    // 2D freeform light: its polygon in the sprites' plane.
                    let pts: Vec<Vec3> =
                        l.points().iter().map(|p| world.transform_point(Vec3::new(p[0], p[1], 0.0))).collect();
                    let lc = Color::rgba(1.0, 0.92, 0.45, 0.9);
                    for (i, a) in pts.iter().enumerate() {
                        r.draw_line(*a, pts[(i + 1) % pts.len()], lc, false);
                    }
                }
                if let Some(l) = c.downcast_ref::<Light2D>().filter(|l| l.light_type == 3) {
                    // 2D point light: inner and outer radius in the sprites' plane, and the cone's edges.
                    let lc = Color::rgba(1.0, 0.92, 0.45, 0.9);
                    r.draw_circle(pos, Vec3::RIGHT, Vec3::UP, l.outer_radius, lc, false, 48);
                    if l.inner_radius > 0.0 {
                        r.draw_circle(
                            pos,
                            Vec3::RIGHT,
                            Vec3::UP,
                            l.inner_radius,
                            Color::rgba(1.0, 0.92, 0.45, 0.45),
                            false,
                            48,
                        );
                    }
                    if l.outer_angle < 359.9 {
                        let up = world.transform_point(Vec3::UP) - world.transform_point(Vec3::ZERO);
                        let base = up.y.atan2(up.x);
                        for a in [-0.5, 0.5] {
                            let t = base + (l.outer_angle * a).to_radians();
                            let edge = Vec3::new(t.cos(), t.sin(), 0.0) * l.outer_radius;
                            r.draw_line(pos, pos + edge, lc, false);
                        }
                    }
                }
                if let Some(rp) = c.downcast_ref::<ReflectionProbe>() {
                    // Reflection probe box (world axes) and its blend distance.
                    let (center, half) = (pos + rp.center, rp.size * 0.5);
                    let pc = Color::rgba(1.0, 0.85, 0.35, 0.9);
                    r.draw_box(&Aabb { min: center - half, max: center + half }, pc, true);
                    if rp.blend_distance > 0.0 {
                        let inner =
                            (half - Vec3::new(rp.blend_distance, rp.blend_distance, rp.blend_distance)).max(Vec3::ZERO);
                        r.draw_box(
                            &Aabb { min: center - inner, max: center + inner },
                            Color::rgba(1.0, 0.85, 0.35, 0.35),
                            true,
                        );
                    }
                    draw_sphere(r, pos, 0.25, pc, 24);
                }
                if let Some(vol) = c.downcast_ref::<Volume>().filter(|v| !v.is_global) {
                    // Local post-processing volume.
                    r.draw_oriented_box(&world, Vec3::ZERO, vol.size * 0.5, Color::rgba(0.4, 0.85, 1.0, 0.9), true);
                    if vol.blend_distance > 0.0 {
                        let bd = vol.blend_distance;
                        let pad =
                            Vec3::new(bd / ls.x.abs().max(1e-4), bd / ls.y.abs().max(1e-4), bd / ls.z.abs().max(1e-4));
                        r.draw_oriented_box(
                            &world,
                            Vec3::ZERO,
                            vol.size * 0.5 + pad,
                            Color::rgba(0.4, 0.85, 1.0, 0.35),
                            true,
                        );
                    }
                }
                if skip_colliders || draw_collider_2d(r, &world, ls, c, gc) {
                    continue;
                }
                if let Some(b) = c.downcast_ref::<BoxCollider>() {
                    r.draw_oriented_box(&world, b.base.center, b.size * 0.5, gc, true);
                } else if let Some(s) = c.downcast_ref::<SphereCollider>() {
                    let center = world.transform_point(s.base.center);
                    draw_sphere(r, center, s.radius * ls.x.abs().max(ls.y.abs()).max(ls.z.abs()), gc, 32);
                } else if let Some(cp) = c.downcast_ref::<CapsuleCollider>() {
                    let rad = cp.radius * ls.x.abs().max(ls.z.abs());
                    let half = (cp.height * ls.y.abs() * 0.5 - rad).max(0.0);
                    draw_capsule(r, world.transform_point(cp.base.center), rad, half, gc);
                }
            }
        }
        if let Some(sel) = self.selected_object() {
            self.draw_cloth_gizmos(r, sel, cats.colliders);
        }
        let pd = self.scene_view.phys_debug;
        if pd.colliders || pd.contacts {
            self.draw_physics_debug(r);
        }
        // Selection bounds.
        if let Some(sel) = self.selected_object() {
            if let Some(b) = self.hierarchy_bounds(sel) {
                r.draw_box(&b, Color::rgba(1.0, 0.62, 0.15, 1.0), false);
            }
            for id in self.extra_selection.clone() {
                if self.scene().is_alive(id)
                    && let Some(b) = self.hierarchy_bounds(id)
                {
                    r.draw_box(&b, Color::rgba(1.0, 0.78, 0.45, 1.0), false);
                }
            }
        }
    }

    /// Common visual state signature shared by Scene and Game views in Edit Mode (scene + assets + lighting + settings).
    fn edit_view_common_hash(&self, h: &mut std::collections::hash_map::DefaultHasher) {
        let scene = self.scene();
        let db = self.db();
        scene.uid().hash(h);
        scene.content_version().hash(h);
        scene.structure_version().hash(h);
        scene.active_version().hash(h);
        scene.meta_version().hash(h);
        scene.instances_version().hash(h);
        let env = &scene.settings;
        env.ambient_intensity.to_bits().hash(h);
        env.environment.hash(h);
        env.light_falloff.hash(h);
        for c in [
            env.ambient.r,
            env.ambient.g,
            env.ambient.b,
            env.sky_top.r,
            env.sky_top.g,
            env.sky_top.b,
            env.sky_horizon.r,
            env.sky_horizon.g,
            env.sky_horizon.b,
            env.sky_ground.r,
            env.sky_ground.g,
            env.sky_ground.b,
            env.fog_density,
            env.fog_start,
            env.fog_end,
            env.fog_height_falloff,
            env.fog_base_height,
            env.fog_scatter_intensity,
            env.fog_scatter_exponent,
            env.fog_color.r,
            env.fog_color.g,
            env.fog_color.b,
            env.sky_exposure,
        ] {
            c.to_bits().hash(h);
        }
        env.fog_mode.hash(h);
        env.sky_texture.hash(h);
        env.lighting_data.hash(h);
        db.version().hash(h);
        db.resolve_epoch().hash(h);
        db.cache_generation().hash(h);
        zengine_ui::font::FontLibrary::generation().hash(h);
        let s = self.engine.settings();
        s.shadow_cascades.hash(h);
        s.shadow_distance.to_bits().hash(h);
        s.auto_lighting.hash(h);
        if let Some((a, b)) = s.temporal_upscale() {
            [a.to_bits(), b.to_bits()].hash(h);
        } else {
            0u8.hash(h);
        }
        s.transparency_sort_mode.hash(h);
        for a in [s.transparency_sort_axis.x, s.transparency_sort_axis.y, s.transparency_sort_axis.z] {
            a.to_bits().hash(h);
        }
        self.engine.debug_lines().len().hash(h);
        self.engine.gizmo_lines().len().hash(h);
    }

    /// True when Edit-mode viewports cannot safely reuse the previous render target image.
    fn edit_view_must_render(&self) -> bool {
        !self.editing()
            || !self.args.bench.as_os_str().is_empty()
            || self.auto.active
            || self.frame_debugger.enabled
            || !self.args.screenshot.as_os_str().is_empty()
            || !self.auto.pending_shot.as_os_str().is_empty()
            || !self.engine.screenshot_requests.borrow().is_empty()
            || !self.engine.camera_render_requests.borrow().is_empty()
            || self.particle_preview_live
            || self.animation_editor.preview
            || self.timeline_window.preview
            || self.scene_view.phys_debug.colliders
            || self.scene_view.phys_debug.contacts
            || self.db().has_pending_background_loads()
            || !self.engine.debug_lines().is_empty()
            || !self.engine.gizmo_lines().is_empty()
    }

    // Scene view keeps its own visualization settings, but shares geometry with game cameras.
    fn view_geometry_mode(&self) -> zengine_render::GeometryMode {
        let asset = self.engine.active_pipeline_asset();
        self.engine.settings().effective_render_config(asset.as_deref()).geometry_mode
    }

    fn game_view_signature(&self, rt: &RenderTarget) -> u64 {
        let mut h = std::collections::hash_map::DefaultHasher::new();
        self.edit_view_common_hash(&mut h);
        self.view_geometry_mode().hash(&mut h);
        rt.width.hash(&mut h);
        rt.height.hash(&mut h);
        rt.unorm_view.id.hash(&mut h);
        self.scene_view.game_display.hash(&mut h);
        self.scene_view.game_gizmos.hash(&mut h);
        let ui = self.engine.ui().borrow();
        (ui.hovered(), ui.pressed(), ui.selected()).hash(&mut h);
        h.finish()
    }

    fn scene_view_signature(&self, rt: &RenderTarget, queued_lines: usize) -> u64 {
        let mut h = std::collections::hash_map::DefaultHasher::new();
        self.edit_view_common_hash(&mut h);
        self.view_geometry_mode().hash(&mut h);
        rt.width.hash(&mut h);
        rt.height.hash(&mut h);
        rt.unorm_view.id.hash(&mut h);
        for v in [
            self.cam.position.x,
            self.cam.position.y,
            self.cam.position.z,
            self.cam.yaw,
            self.cam.pitch,
            self.cam.fov,
            self.cam.pivot_distance,
            self.grid_opacity,
        ] {
            v.to_bits().hash(&mut h);
        }
        (
            self.cam.ortho,
            self.cam.mode_2d,
            self.draw_mode,
            self.scene_fx.skybox,
            self.scene_fx.lighting,
            self.scene_fx.fog,
            self.scene_fx.particles,
            self.scene_fx.antialiasing,
            self.scene_fx.post,
            self.show_grid,
            self.show_gizmos,
        )
            .hash(&mut h);
        (
            self.layer_hidden,
            self.scene_hidden.len(),
            self.selected,
            self.extra_selection.len(),
            self.tool,
            self.scene_view.gizmo.hover_axis,
            self.scene_view.gizmo.hover_kind,
            self.scene_view.gizmo.active_axis,
            self.scene_view.gizmo.active_kind,
            self.scene_view.gizmo.dragging,
            self.scene_view.gizmo.vertex_marker,
        )
            .hash(&mut h);
        (
            self.scene_view.terrain_sculpt,
            self.scene_view.cloth_paint,
            self.editor_scripting.gizmo_cats.cameras,
            self.editor_scripting.gizmo_cats.lights,
            self.editor_scripting.gizmo_cats.colliders,
            self.editor_scripting.gizmo_cats.audio,
            self.editor_scripting.gizmo_cats.scripts,
            self.navigation_window.show_nav_mesh,
            self.navigation_window.show_nav_paths,
            queued_lines,
        )
            .hash(&mut h);
        for &id in &self.extra_selection {
            id.hash(&mut h);
        }
        let mut hidden_xor = 0u64;
        for &id in &self.scene_hidden {
            hidden_xor ^= (id as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15);
        }
        hidden_xor.hash(&mut h);
        if let Some((go, _, _, _, pt)) = self.scene_view.terrain_hover_cache {
            go.hash(&mut h);
            if let Some(p) = pt {
                [p.x.to_bits(), p.y.to_bits(), p.z.to_bits()].hash(&mut h);
            }
        }
        h.finish()
    }

    /// Renders the Scene and Game views that were shown this frame into their targets (the Game view first: its
    /// debug lines and, with its Gizmos toggle, script gizmos; lines the Scene view's tools queued during the UI
    /// pass are kept aside for the Scene view). A view whose tab is behind another one is not rendered.
    pub fn render_views(&mut self) {
        self.db().poll_background_loads();
        let must_render = self.edit_view_must_render();
        let Some(mut r) = self.renderer.take() else { return };
        let e = self.engine.clone();
        if (self.show.game || self.game_maximized())
            && self.game_shown
            && self.scene_view.game_render
            && let Some(mut rt) = self.scene_view.game_rt.take()
        {
            let sig = self.game_view_signature(&rt);
            if must_render || self.scene_view.game_render_sig != Some(sig) {
                r.stash_lines();
                for l in e.debug_lines().iter() {
                    r.draw_line(l.a, l.b, l.color, true);
                }
                if self.scene_view.game_gizmos {
                    for l in e.gizmo_lines().iter() {
                        r.draw_line(l.a, l.b, l.color, true);
                    }
                }
                let mut base = self.view_params_base();
                base.draw_debug_lines = true;
                base.temporal_upscale = e.settings().temporal_upscale();
                // The scene's cameras: render texture cameras, then those of the shown display by depth.
                let passes =
                    zengine_engine::camera_passes(&e, rt.width, rt.height, self.scene_view.game_display, &base);
                // The Frame Debugger records the Game view (all of its cameras).
                r.set_frame_capture(self.frame_debugger.enabled, self.frame_debugger.selected);
                if !zengine_engine::draw_camera_passes(&mut r, &e, &passes, &mut rt) {
                    let aspect = rt.width as f32 / rt.height.max(1) as f32;
                    let vp = ViewParams {
                        view: Mat4::look_at_lh(Vec3::new(0.0, 2.0, -6.0), Vec3::ZERO, Vec3::new(0.0, 1.0, 0.0)),
                        proj: Mat4::perspective_fov_lh(60.0 * DEG2RAD, aspect, 0.1, 500.0),
                        camera_pos: Vec3::new(0.0, 2.0, -6.0),
                        clear_color: Color::rgba(0.1, 0.1, 0.1, 1.0),
                        use_skybox: false,
                        ..base
                    };
                    r.render_scene(&mut e.db().borrow_mut(), &mut e.scene().borrow_mut(), &vp, &mut rt);
                }
                let mut ui = UiDrawData::default();
                e.build_ui(rt.width as i32, rt.height as i32, &mut ui);
                r.draw_ui(&ui, &rt);
                r.set_frame_capture(false, -1);
                r.restore_lines();
                // ScreenCapture.CaptureScreenshot: the Game view frame (requests wait while the Game view is hidden).
                let shots = e.take_screenshot_requests();
                if !shots.is_empty()
                    && let Some(px) = r.readback_rgba(&rt)
                {
                    zengine_engine::Engine::save_screenshots(&shots, rt.width, rt.height, &px);
                }
                self.scene_view.game_render_sig = (!must_render).then_some(sig);
                self.scene_view.game_render_count += 1;
            }
            self.scene_view.game_rt = Some(rt);
        }

        if self.show.scene && self.scene_shown && !self.game_maximized() && !self.safe_mode {
            let queued_lines = r.queued_line_count();
            let scene_must =
                must_render || self.scene_view.view_anim || self.camera_drag != 0 || self.scene_view.gizmo.dragging;
            let skip_scene = !scene_must
                && self.scene_view.scene_rt.as_ref().is_some_and(|rt| {
                    let sig = self.scene_view_signature(rt, queued_lines);
                    self.scene_view.scene_render_sig == Some(sig)
                });
            if skip_scene {
                // Drop lines queued by Scene view tools during the skipped frame so they do not accumulate.
                r.clear_lines();
            } else {
                let sig = self.scene_view.scene_rt.as_ref().map(|rt| self.scene_view_signature(rt, queued_lines));
                self.renderer = Some(r);
                self.build_scene_overlays();
                let Some(rr) = self.renderer.take() else { return };
                r = rr;
                if let Some(mut rt) = self.scene_view.scene_rt.take() {
                    let aspect = rt.width as f32 / rt.height.max(1) as f32;
                    let hidden = std::mem::take(&mut self.scene_hidden);
                    {
                        let mut vp = self.view_params_base();
                        vp.view = self.cam.view();
                        vp.proj = self.cam.projection(aspect);
                        vp.camera_pos = self.cam.position;
                        vp.occlusion_culling = false; // the Scene view shows everything
                        vp.clear_color = Color::rgba(0.18, 0.2, 0.24, 1.0);
                        vp.draw_mode = draw_mode_of(self.draw_mode);
                        let overdraw = self.draw_mode == DrawMode::Overdraw as i32;
                        vp.use_skybox = self.scene_fx.skybox && !overdraw;
                        if overdraw {
                            vp.clear_color = Color::rgba(0.0, 0.0, 0.0, 1.0);
                        }
                        vp.hidden = if hidden.is_empty() { None } else { Some(&hidden) };
                        vp.culling_mask = !self.layer_hidden as i32;
                        // Toolbar switches: scene lights or a light from behind the camera, fog, particles,
                        // post-processing.
                        vp.scene_lighting = self.scene_fx.lighting;
                        vp.default_light_dir =
                            (self.cam.forward() + Vec3::new(0.0, -0.6, 0.0) + self.cam.right() * 0.3).normalize();
                        vp.fog = self.scene_fx.fog;
                        vp.particles = self.scene_fx.particles;
                        vp.antialiasing =
                            if self.scene_fx.antialiasing { Antialiasing::Fxaa } else { Antialiasing::Off };
                        if self.scene_fx.post && self.draw_mode == DrawMode::Shaded as i32 {
                            let scene = e.scene().borrow();
                            let mut main: Option<(ObjectId, i32, bool)> = None;
                            for &c in scene.view::<Camera>().iter() {
                                let Some(go) = scene.component_owner(c) else { continue };
                                let Some(ce) = scene.component(c) else { continue };
                                let Some(cam) = ce.data.downcast_ref::<Camera>() else { continue };
                                if ce.enabled && scene.active_in_hierarchy(go) && main.is_none_or(|m| cam.depth < m.1) {
                                    main = Some((go, cam.depth, cam.orthographic));
                                }
                            }
                            // A 2D scene looks here as its camera shows it.
                            vp.auto_lighting &= !main.is_some_and(|m| m.2);
                            vp.gi_view = u64::MAX;
                            vp.post = resolve_camera_post(&scene, main.map(|m| m.0), vp.camera_pos, vp.auto_lighting);
                        } else {
                            vp.auto_lighting = false;
                        }
                        r.render_scene(&mut e.db().borrow_mut(), &mut e.scene().borrow_mut(), &vp, &mut rt);
                    }
                    self.scene_hidden = hidden;
                    self.scene_view.scene_rt = Some(rt);
                    self.scene_view.scene_render_sig = (!scene_must).then_some(sig).flatten();
                    self.scene_view.scene_render_count += 1;
                }
            }
        }
        self.renderer = Some(r);
    }

    /// View parameters from the project settings (shadows, sorting layers, `_Time`).
    fn view_params_base(&self) -> ViewParams<'static> {
        let geometry_mode = self.view_geometry_mode();
        let settings = self.engine.settings();
        ViewParams {
            config: zengine_render::RenderConfig { geometry_mode, ..Default::default() },
            time: if self.editing() { gui::get_time() as f32 } else { self.engine.time.get() as f32 },
            shadow_cascades: settings.shadow_cascades,
            shadow_distance: settings.shadow_distance,
            auto_lighting: settings.auto_lighting,
            sorting_layers: self.engine.sorting_layers_arc(),
            transparency_sort_mode: settings.transparency_sort_mode,
            transparency_sort_axis: settings.transparency_sort_axis,
            ..Default::default()
        }
    }

    /// GameObject > 3D Object > Terrain turns sculpting on.
    pub fn terrain_sculpt_requested(&mut self) {
        self.scene_view.terrain_sculpt = true;
    }

    /// Automation: "physics-debug" (debugger with colliders and contacts), "align-view:x y z" (orientation gizmo),
    /// "box-select:x0 y0 x1 y1" (Scene view image pixels), "toggle-visibility", "game-view-size:`<index>`".
    pub fn scene_view_test_command(&mut self, c: &str) -> bool {
        if c == "physics-debug" {
            self.show.physics_debugger = true;
            self.scene_view.phys_debug.colliders = true;
            self.scene_view.phys_debug.contacts = true;
            return true;
        }
        if c == "toggle-visibility" {
            self.toggle_selection_visibility();
            return true;
        }
        let nums = |s: &str| -> Vec<f32> { s.split_whitespace().filter_map(|x| x.parse().ok()).collect() };
        if let Some(v) = c.strip_prefix("align-view:") {
            let v = nums(v);
            if v.len() == 3 {
                self.align_scene_view(Vec3::new(v[0], v[1], v[2]));
            }
            return true;
        }
        if let Some(v) = c.strip_prefix("box-select:") {
            let v = nums(v);
            if v.len() == 4 {
                let (o, s) = (self.scene_view.image_min, self.scene_view.image_size);
                self.box_select(Vec2::new(o.x + v[0], o.y + v[1]), Vec2::new(o.x + v[2], o.y + v[3]), o, s, false);
            }
            return true;
        }
        false
    }
}

fn draw_mode_of(m: i32) -> DrawMode {
    match m {
        1 => DrawMode::Wireframe,
        2 => DrawMode::ShadedWireframe,
        3 => DrawMode::Unlit,
        4 => DrawMode::LightingOnly,
        5 => DrawMode::Normals,
        6 => DrawMode::UvChecker,
        7 => DrawMode::Overdraw,
        8 => DrawMode::Mipmaps,
        _ => DrawMode::Shaded,
    }
}
