//! 2D physics (port of Physics2D.cpp) on rapier2d: bodies in the XY plane rotating about Z.
//!
//! A Rigidbody2D owns the 2D colliders on its object and on children without their own Rigidbody2D (compound
//! bodies; CompositeCollider2D marks such a group explicitly). Colliders without any Rigidbody2D become static
//! bodies. Joints connect two bodies (or a body and the world); effectors push bodies inside their trigger colliders
//! or change contacts (one-way platforms, conveyor surfaces).
//!
//! The scene stays the source of truth: every step pushes moved transforms and changed components into Rapier
//! (rebuilding a collider when its signature changes) and writes dynamic and kinematic bodies back.

use std::collections::{HashMap, HashSet};
#[cfg(not(target_os = "emscripten"))]
use std::sync::Arc;
use std::sync::OnceLock;

use rapier2d::dynamics::{
    GenericJoint, ImpulseJointHandle, JointAxesMask, JointAxis, LockedAxes, MotorModel, RigidBody, RigidBodyActivation,
    RigidBodyBuilder, RigidBodyHandle, RigidBodyType,
};
use rapier2d::geometry::{
    ActiveCollisionTypes, Collider, ColliderBuilder, ColliderHandle, Group, InteractionGroups, InteractionTestMode,
    SharedShape, SolverFlags,
};
use rapier2d::math::{Pose, Rotation, Vector};
use rapier2d::parry::bounding_volume::BoundingVolume;
use rapier2d::parry::query::ShapeCastOptions;
use rapier2d::parry::shape::{Ball, Cuboid};
use rapier2d::pipeline::{
    ActiveHooks, ContactModificationContext, PairFilterContext, PhysicsHooks, PhysicsWorld as RapierWorld, QueryFilter,
};
use rapier2d::prelude::{Ray, SpringCoefficients};
#[cfg(not(target_os = "emscripten"))]
use rapier2d::rayon::{ThreadPool, ThreadPoolBuilder};
use zengine_core::{FastMap, Json, ObjectId};
use zengine_math::{DEG2RAD, Quat, RAD2DEG, Vec2, Vec3};
use zengine_scene::Scene;
use zengine_scene::components::{
    AreaEffector2D, BuoyancyEffector2D, COLLIDER2D_FAMILY, Collider2DBase, Collider2DRef, JOINT2D_FAMILY, Joint2DRef,
    PlatformEffector2D, PointEffector2D, Rigidbody2D, ScriptComponent, SurfaceEffector2D, points2d,
};

use crate::{CollisionMatrix, ForceMode, PhysicsEvent, PhysicsEventKind, scale_changed};

/// Result of a 2D raycast or shape cast.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct RaycastHit2D {
    pub hit: bool,
    pub game_object: ObjectId,
    /// The collider component that was hit.
    pub collider: ObjectId,
    pub point: Vec2,
    pub normal: Vec2,
    pub distance: f32,
    pub fraction: f32,
}

// ============================================================================ helpers

/// World pose of an object projected onto the XY plane (angle about Z in radians, lossy XY scale).
#[derive(Clone, Copy, Debug)]
struct Pose2D {
    p: Vec2,
    angle: f32,
    scale: Vec2,
}

fn pose_of(scene: &Scene, go: ObjectId) -> Pose2D {
    let m = scene.local_to_world(go);
    let pos = m.translation();
    let right = Vec3::new(m.m[0][0], m.m[0][1], m.m[0][2]);
    let up = Vec3::new(m.m[1][0], m.m[1][1], m.m[1][2]);
    Pose2D {
        p: Vec2::new(pos.x, pos.y),
        angle: right.y.atan2(right.x),
        scale: Vec2::new(right.length().max(1e-6), up.length().max(1e-6)),
    }
}

fn v(p: Vec2) -> Vector {
    Vector::new(p.x, p.y)
}
fn f(p: Vector) -> Vec2 {
    Vec2::new(p.x, p.y)
}
fn rotate(p: Vec2, a: f32) -> Vec2 {
    let (s, c) = a.sin_cos();
    Vec2::new(p.x * c - p.y * s, p.x * s + p.y * c)
}
fn len(p: Vec2) -> f32 {
    (p.x * p.x + p.y * p.y).sqrt()
}
/// Difference of two angles wrapped to [-pi, pi].
fn angle_delta(a: f32, b: f32) -> f32 {
    let d = (a - b) % std::f32::consts::TAU;
    if d > std::f32::consts::PI {
        d - std::f32::consts::TAU
    } else if d < -std::f32::consts::PI {
        d + std::f32::consts::TAU
    } else {
        d
    }
}

/// Ear clipping for concave polygons (counter-clockwise result triangles).
/// Maintains a doubly linked vertex ring and tracks reflex vertices explicitly so each clip is O(R) instead of O(V^2),
/// bringing total work from O(V^3) down to O(V * R) <= O(V^2) with no per-ear heap shifts or fixed step cap.
fn triangulate(mut pts: Vec<Vec2>) -> Vec<[Vec2; 3]> {
    let mut out = Vec::new();
    let n = pts.len();
    if n < 3 {
        return out;
    }
    let area: f32 = (0..n)
        .map(|i| {
            let (a, b) = (pts[i], pts[(i + 1) % n]);
            a.x * b.y - b.x * a.y
        })
        .sum();
    if area < 0.0 {
        pts.reverse();
    }
    if n == 3 {
        out.push([pts[0], pts[1], pts[2]]);
        return out;
    }
    #[inline]
    fn cross(a: Vec2, b: Vec2, c: Vec2) -> f32 {
        (b.x - a.x) * (c.y - a.y) - (b.y - a.y) * (c.x - a.x)
    }

    let mut prev = Vec::from_fn(n, |i| if i == 0 { n - 1 } else { i - 1 });
    let mut next = Vec::from_fn(n, |i| if i + 1 == n { 0 } else { i + 1 });
    let mut alive = vec![true; n];
    let mut is_reflex = vec![false; n];
    let mut reflex_list: Vec<usize> = Vec::new();
    for i in 0..n {
        if cross(pts[prev[i]], pts[i], pts[next[i]]) <= 1e-7 {
            is_reflex[i] = true;
            reflex_list.push(i);
        }
    }

    let is_ear =
        |i: usize, prev: &[usize], next: &[usize], alive: &[bool], is_reflex: &[bool], reflex_list: &[usize]| -> bool {
            if is_reflex[i] {
                return false;
            }
            let (pi, ni) = (prev[i], next[i]);
            let (a, b, c) = (pts[pi], pts[i], pts[ni]);
            let min_x = a.x.min(b.x).min(c.x);
            let max_x = a.x.max(b.x).max(c.x);
            let min_y = a.y.min(b.y).min(c.y);
            let max_y = a.y.max(b.y).max(c.y);
            for &r in reflex_list {
                if !alive[r] || !is_reflex[r] || r == pi || r == i || r == ni {
                    continue;
                }
                let p = pts[r];
                if p.x < min_x || p.x > max_x || p.y < min_y || p.y > max_y {
                    continue;
                }
                if p != a && p != b && p != c && cross(a, b, p) >= 0.0 && cross(b, c, p) >= 0.0 && cross(c, a, p) >= 0.0
                {
                    return false;
                }
            }
            true
        };

    out.reserve(n - 2);
    let mut remaining = n;
    let mut cur = 0usize;
    let mut skipped = 0usize;
    while remaining > 3 && skipped < remaining {
        if is_ear(cur, &prev, &next, &alive, &is_reflex, &reflex_list) {
            let (pi, ni) = (prev[cur], next[cur]);
            out.push([pts[pi], pts[cur], pts[ni]]);
            alive[cur] = false;
            next[pi] = ni;
            prev[ni] = pi;
            remaining -= 1;
            skipped = 0;
            for neighbor in [pi, ni] {
                let now_reflex = cross(pts[prev[neighbor]], pts[neighbor], pts[next[neighbor]]) <= 1e-7;
                if now_reflex && !is_reflex[neighbor] {
                    reflex_list.push(neighbor);
                }
                is_reflex[neighbor] = now_reflex;
            }
            cur = ni;
        } else {
            cur = next[cur];
            skipped += 1;
        }
    }
    if remaining == 3 {
        let a = cur;
        let b = next[a];
        let c = next[b];
        out.push([pts[a], pts[b], pts[c]]);
    }
    out
}

fn is_convex(p: &[Vec2]) -> bool {
    if p.len() < 4 {
        return true;
    }
    let mut sign = 0;
    for i in 0..p.len() {
        let (a, b, c) = (p[i], p[(i + 1) % p.len()], p[(i + 2) % p.len()]);
        let cr = (b.x - a.x) * (c.y - b.y) - (b.y - a.y) * (c.x - b.x);
        let s = if cr > 1e-7 {
            1
        } else if cr < -1e-7 {
            -1
        } else {
            0
        };
        if s == 0 {
            continue;
        }
        if sign == 0 {
            sign = s;
        } else if s != sign {
            return false;
        }
    }
    true
}

fn component_enabled(scene: &Scene, id: ObjectId) -> bool {
    scene.component(id).is_some_and(|e| e.enabled)
}

/// The first enabled component of type `T` on `go`, with its id.
fn enabled_component<T: zengine_scene::Component>(scene: &Scene, go: ObjectId) -> Option<&T> {
    let id = scene.find_component::<T>(go)?;
    if component_enabled(scene, id) { scene.get_as::<T>(id) } else { None }
}

// ============================================================================ contact hooks

/// One-way platforms and conveyor surfaces, by Rapier collider (rebuilt with the colliders).
#[derive(Default)]
struct Hooks {
    /// Cosine of half the platform's surface arc.
    platforms: HashMap<ColliderHandle, f32>,
    /// Conveyor speed.
    surfaces: HashMap<ColliderHandle, f32>,
    /// Pairs of collider component IDs (`(min, max)`) whose contacts and trigger overlaps are ignored.
    ignored_pairs: HashSet<(ObjectId, ObjectId)>,
}

impl Hooks {
    fn is_ignored(&self, ctx: &PairFilterContext) -> bool {
        if self.ignored_pairs.is_empty() {
            return false;
        }
        let (Some(c1), Some(c2)) = (ctx.colliders.get(ctx.collider1), ctx.colliders.get(ctx.collider2)) else {
            return false;
        };
        let (a, b) = (c1.user_data as ObjectId, c2.user_data as ObjectId);
        self.ignored_pairs.contains(&(a.min(b), a.max(b)))
    }
}

// Contact states of a one-way platform manifold (kept in the manifold's user data, like Rapier's own
// `update_as_oneway_platform`): once a contact starts on the wrong side it stays disabled until the bodies separate.
const PLATFORM_UNKNOWN: u32 = 0;
const PLATFORM_ALLOWED: u32 = 1;
const PLATFORM_FORBIDDEN: u32 = 2;

impl PhysicsHooks for Hooks {
    fn filter_contact_pair(&self, ctx: &PairFilterContext) -> Option<SolverFlags> {
        if self.is_ignored(ctx) { None } else { Some(SolverFlags::COMPUTE_RIGID_IMPULSES) }
    }

    fn filter_intersection_pair(&self, ctx: &PairFilterContext) -> bool {
        !self.is_ignored(ctx)
    }

    fn modify_solver_contacts(&self, ctx: &mut ContactModificationContext) {
        if self.platforms.is_empty() && self.surfaces.is_empty() {
            return;
        }
        let sides = [(ctx.collider1, 1.0f32), (ctx.collider2, -1.0f32)];
        let mut platform: [Option<(f32, Vector, f32)>; 2] = [None; 2];
        let mut surface: [Option<(f32, f32)>; 2] = [None; 2];
        let mut any = false;
        for (idx, &(h, side)) in sides.iter().enumerate() {
            if let Some(&cos_half) = self.platforms.get(&h)
                && let Some(c) = ctx.colliders.get(h)
            {
                platform[idx] = Some((side, c.rotation() * Vector::new(0.0, 1.0), cos_half));
                any = true;
            }
            if let Some(&speed) = self.surfaces.get(&h) {
                surface[idx] = Some((side, speed));
                any = true;
            }
        }
        if !any {
            return;
        }
        let Some(m) = ctx.rigid_mut() else { return };
        for (side, up, cos_half) in platform.into_iter().flatten() {
            // The manifold normal points from collider 1 to collider 2: flip it to point away from the platform.
            let n = *m.normal * side;
            let ok = n.dot(up) >= cos_half - 1e-3;
            match *m.user_data {
                PLATFORM_UNKNOWN => {
                    if ok {
                        *m.user_data = PLATFORM_ALLOWED;
                    } else {
                        m.solver_contacts.clear();
                        if m.manifold.local_n1.length_squared() > 0.1 {
                            *m.user_data = PLATFORM_FORBIDDEN;
                        }
                    }
                }
                PLATFORM_FORBIDDEN => {
                    if ok && m.solver_contacts.iter().all(|c| c.dist > 0.0) {
                        *m.user_data = PLATFORM_ALLOWED;
                    } else {
                        m.solver_contacts.clear();
                    }
                }
                _ => {
                    if m.solver_contacts.is_empty() {
                        *m.user_data = PLATFORM_UNKNOWN;
                    }
                }
            }
        }
        for (side, speed) in surface.into_iter().flatten() {
            // Box2D's tangent speed: along the right perpendicular of the normal pointing away from the surface.
            let n = *m.normal * side;
            let t = Vector::new(n.y, -n.x);
            for c in m.solver_contacts.iter_mut() {
                c.tangent_velocity += t * (speed * side);
            }
        }
    }
}

// ============================================================================ world

struct BodyRec {
    handle: RigidBodyHandle,
    /// Rigidbody2D component (0: static body of plain colliders).
    rb: ObjectId,
    /// 0 dynamic, 1 kinematic, 2 static.
    body_type: i32,
    mass: f32,
    /// 0 None, 1 Interpolate, 2 Extrapolate.
    interpolation: i32,
    prev_pos: Vec2,
    prev_angle: f32,
    curr_pos: Vec2,
    curr_angle: f32,
    written_pos: Vec2,
    written_angle: f32,
    seen_version: u32,
    mass_dirty: bool,
    seen: bool,
}

#[derive(Default)]
struct ShapeRec {
    body_go: ObjectId,
    go: ObjectId,
    colliders: Vec<ColliderHandle>,
    /// Hash of what the shapes were built from (`signature`); 0 before the first build.
    signature: u64,
    /// World scale the shapes were built with (compared with a tolerance: see [`scale_changed`]).
    scale: Vec2,
    cached_pose: Option<Pose2D>,
    cached_body_pose: Option<Pose2D>,
    seen_tf_version: u32,
    seen_body_tf_version: u32,
    include_layers: u32,
    exclude_layers: u32,
    seen: bool,
}

const HASH_SEED: u64 = 0xcbf2_9ce4_8422_2325;
const HASH_PRIME: u64 = 0x0100_0000_01b3;

#[inline]
fn hash_u(h: u64, v: u64) -> u64 {
    (h ^ v).wrapping_mul(HASH_PRIME)
}
#[inline]
fn hash_f(h: u64, v: f32) -> u64 {
    hash_u(h, if v == 0.0 { 0 } else { v.to_bits() as u64 })
}
#[inline]
fn hash_base2d(mut h: u64, b: &Collider2DBase) -> u64 {
    h = hash_f(h, b.offset.x);
    h = hash_f(h, b.offset.y);
    h = hash_u(h, u64::from(b.is_trigger));
    h = hash_u(h, u64::from(b.used_by_effector));
    h = hash_u(h, u64::from(b.used_by_composite));
    h = hash_f(h, b.friction);
    h = hash_f(h, b.bounciness);
    h = hash_u(h, b.include_layers as u32 as u64);
    hash_u(h, b.exclude_layers as u32 as u64)
}
fn hash_json(mut h: u64, j: &Json) -> u64 {
    match j {
        Json::Null => hash_u(h, 0),
        Json::Bool(b) => hash_u(h, 1 + u64::from(*b)),
        Json::Number(n) => hash_u(h, n.as_f64().map_or(0, f64::to_bits)),
        Json::String(s) => {
            h = hash_u(h, 3);
            for &b in s.as_bytes() {
                h = hash_u(h, b as u64);
            }
            h
        }
        Json::Array(a) => {
            h = hash_u(h, 4 ^ (a.len() as u64));
            for item in a {
                h = hash_json(h, item);
            }
            h
        }
        Json::Object(o) => {
            h = hash_u(h, 5 ^ (o.len() as u64));
            for (k, v) in o {
                for &b in k.as_bytes() {
                    h = hash_u(h, b as u64);
                }
                h = hash_json(h, v);
            }
            h
        }
    }
}

/// Awake bodies threshold from which a 2D step uses the worker pool (matches 3D).
#[cfg(not(target_os = "emscripten"))]
const PARALLEL_BODIES_2D: usize = 256;

#[cfg(not(target_os = "emscripten"))]
fn worker_pool_2d() -> Option<Arc<ThreadPool>> {
    static POOL: OnceLock<Option<Arc<ThreadPool>>> = OnceLock::new();
    POOL.get_or_init(|| {
        let n = (std::thread::available_parallelism().map_or(1, |n| n.get()) / 2).min(4);
        let pool = ThreadPoolBuilder::new().num_threads(n).thread_name(|i| format!("physics2d-{i}"));
        if n >= 2 { pool.build().ok().map(Arc::new) } else { None }
    })
    .clone()
}

#[cfg(not(target_os = "emscripten"))]
thread_local! {
    static LOCAL_POOL_2D: Option<Arc<ThreadPool>> =
        ThreadPoolBuilder::new().num_threads(1).use_current_thread().build().ok().map(Arc::new);
}

struct JointRec {
    handle: ImpulseJointHandle,
    /// Static helper body of a joint anchored to the world.
    helper: Option<RigidBodyHandle>,
}

/// A touching pair as seen after a step (for enter / exit events).
#[derive(Clone, Copy, Default)]
struct Touch {
    /// Shape pairs of the two collider components that touch.
    count: i32,
    a: ObjectId,
    b: ObjectId,
    normal: Vec2,
    point: Vec2,
    relative_velocity: Vec2,
}

struct Impl {
    world: RapierWorld,
    matrix: CollisionMatrix,
    hooks: Hooks,
    bodies: HashMap<ObjectId, BodyRec>,  // by GameObject
    shapes: HashMap<ObjectId, ShapeRec>, // by collider component
    joints: HashMap<ObjectId, JointRec>, // by joint component
    /// (collider, collider) -> touching shape pairs, from the last step (keys ordered by component id).
    contacts: FastMap<(ObjectId, ObjectId), Touch>,
    /// (sensor collider, visitor collider) -> overlapping shape pairs, from the last step.
    sensor_overlaps: FastMap<(ObjectId, ObjectId), Touch>,
    /// Reusable scratch maps for `step()` / `collect_events()` (avoids per-step allocations).
    before_vel: HashMap<RigidBodyHandle, Vector>,
    next_contacts: FastMap<(ObjectId, ObjectId), Touch>,
    next_sensors: FastMap<(ObjectId, ObjectId), Touch>,
    live_joints_scratch: HashSet<ObjectId>,
    /// Set when a force/torque was applied since the last step (skips per-body reset when false).
    forces: bool,
    // Active Rigidbody2D, Collider2D and Joint2D components (object order), rebuilt when the scene's structure or
    // an object's active state changes instead of scanning every object on every step.
    lists_version: u64,
    active_bodies: Vec<ObjectId>,
    active_colliders: Vec<ObjectId>,
    active_joints: Vec<ObjectId>,
    tuning: crate::PhysicsTuning,
}

fn apply_sleep_threshold(body: &mut RigidBody, scale: f32) {
    let act = body.activation_mut();
    if scale <= 0.0 {
        act.normalized_linear_threshold = -1.0;
        act.angular_threshold = -1.0;
        body.wake_up(true);
    } else {
        act.normalized_linear_threshold = RigidBodyActivation::default_normalized_linear_threshold() * scale;
        act.angular_threshold = RigidBodyActivation::default_angular_threshold() * scale;
    }
}

/// 2D physics world (C++ `Physics2DWorld`).
pub struct Physics2DWorld {
    imp: Option<Box<Impl>>,
    gravity: Vec2,
    tuning: crate::PhysicsTuning,
    stats: crate::PhysicsStats,
    cached_stats: OnceLock<crate::PhysicsStats>,
}

impl Default for Physics2DWorld {
    fn default() -> Self {
        Self {
            imp: None,
            gravity: Vec2::new(0.0, -9.81),
            tuning: crate::PhysicsTuning::default(),
            stats: crate::PhysicsStats::default(),
            cached_stats: OnceLock::new(),
        }
    }
}

impl Physics2DWorld {
    /// Returns live 2D physics counts and the latest step breakdown.
    pub fn stats(&self) -> crate::PhysicsStats {
        *self.cached_stats.get_or_init(|| self.count_stats())
    }

    fn count_stats(&self) -> crate::PhysicsStats {
        let mut st = self.stats;
        if let Some(imp) = &self.imp {
            let mut active = 0u32;
            let mut sleeping = 0u32;
            let mut static_b = 0u32;
            for (_, b) in imp.world.bodies.iter() {
                if b.is_fixed() {
                    static_b += 1;
                } else if b.is_sleeping() {
                    sleeping += 1;
                } else {
                    active += 1;
                }
            }
            st.active_bodies = active;
            st.sleeping_bodies = sleeping;
            st.static_bodies = static_b;
            st.colliders = imp.world.colliders.len() as u32;
            st.contacts = imp.world.narrow_phase.contact_pairs().filter(|p| p.has_any_active_contact()).count() as u32;
        }
        st
    }
}

impl Impl {
    /// The GameObject whose body a collider on `go` belongs to: the closest enabled, simulated Rigidbody2D up the
    /// hierarchy, else `go` itself (a static body).
    fn body_owner(scene: &Scene, go: ObjectId) -> ObjectId {
        let mut t = Some(go);
        while let Some(g) = t {
            if enabled_component::<Rigidbody2D>(scene, g).is_some_and(|rb| rb.simulated) {
                return g;
            }
            t = scene.transform(g).parent();
        }
        go
    }

    fn body_of(&self, go: ObjectId) -> Option<RigidBodyHandle> {
        self.bodies.get(&go).map(|b| b.handle)
    }

    fn groups_for(&self, layer: i32, include_layers: i32, exclude_layers: i32) -> InteractionGroups {
        let l = (layer & 31) as usize;
        let mask = (self.matrix[l] | include_layers as u32) & !(exclude_layers as u32);
        InteractionGroups::new(
            Group::from_bits_retain(1u32 << l),
            Group::from_bits_retain(mask),
            InteractionTestMode::And,
        )
    }

    fn refresh_lists(&mut self, scene: &Scene) {
        if self.lists_version == scene.active_version() {
            return;
        }
        self.lists_version = scene.active_version();
        let active = |c: &ObjectId| scene.component_owner(*c).is_some_and(|go| scene.active_in_hierarchy(go));
        self.active_bodies = scene.view::<Rigidbody2D>().iter().copied().filter(active).collect();
        self.active_colliders = scene.view_family(COLLIDER2D_FAMILY).iter().copied().filter(active).collect();
        self.active_joints = scene.view_family(JOINT2D_FAMILY).iter().copied().filter(active).collect();
    }

    /// Bodies: every simulated Rigidbody2D, and a static body for colliders outside any Rigidbody2D.
    fn ensure_body(&mut self, scene: &Scene, go: ObjectId, rb: Option<(ObjectId, &Rigidbody2D)>) {
        let body_type = rb.map_or(2, |(_, r)| r.body_type.clamp(0, 2));
        let rapier_type = match body_type {
            0 => RigidBodyType::Dynamic,
            1 => RigidBodyType::KinematicPositionBased,
            _ => RigidBodyType::Fixed,
        };
        if !self.bodies.contains_key(&go) {
            let p = pose_of(scene, go);
            let handle = self
                .world
                .insert_body(RigidBodyBuilder::new(rapier_type).pose(Pose::new(v(p.p), p.angle)).user_data(go as u128));
            if body_type == 0 {
                apply_sleep_threshold(&mut self.world.bodies[handle], self.tuning.sleep_threshold);
            }
            self.bodies.insert(
                go,
                BodyRec {
                    handle,
                    rb: 0,
                    body_type,
                    mass: 0.0,
                    interpolation: 0,
                    prev_pos: p.p,
                    prev_angle: p.angle,
                    curr_pos: p.p,
                    curr_angle: p.angle,
                    written_pos: p.p,
                    written_angle: p.angle,
                    seen_version: scene.transform(go).version(),
                    mass_dirty: true,
                    seen: false,
                },
            );
        }
        let Some(br) = self.bodies.get_mut(&go) else { return };
        let body = &mut self.world.bodies[br.handle];
        if br.body_type != body_type {
            body.set_body_type(rapier_type, true);
            if body_type == 0 {
                apply_sleep_threshold(body, self.tuning.sleep_threshold);
            }
            br.body_type = body_type;
            br.mass_dirty = true;
        }
        br.seen = true;
        br.rb = rb.map_or(0, |(id, _)| id);
        let Some((_, rb)) = rb else { return };
        br.interpolation = rb.interpolation.clamp(0, 2);
        if br.mass != rb.mass {
            br.mass = rb.mass;
            br.mass_dirty = true;
        }
        // Only touch what changed (setters flag the body as modified).
        if body.linear_damping() != rb.linear_drag {
            body.set_linear_damping(rb.linear_drag);
        }
        if body.angular_damping() != rb.angular_drag {
            body.set_angular_damping(rb.angular_drag);
        }
        if body.gravity_scale() != rb.gravity_scale {
            body.set_gravity_scale(rb.gravity_scale, true);
        }
        let mut locks = LockedAxes::empty();
        if rb.constraints & 1 != 0 {
            locks |= LockedAxes::TRANSLATION_LOCKED_X;
        }
        if rb.constraints & 2 != 0 {
            locks |= LockedAxes::TRANSLATION_LOCKED_Y;
        }
        if rb.freeze_rotation || (rb.constraints & 4 != 0) {
            locks |= LockedAxes::ROTATION_LOCKED;
        }
        if body.locked_axes() != locks {
            body.set_locked_axes(locks, true);
        }
        if body.is_ccd_enabled() != rb.continuous {
            body.enable_ccd(rb.continuous);
        }
    }

    /// Identifies everything a collider's Rapier shapes are built from except scale (`pc` is the collider's pose,
    /// `pb` is its body's pose when `body_go != go`); direct binary FNV-1a with zero `fmt::Debug` overhead.
    fn signature(
        scene: &Scene,
        c: Collider2DRef,
        pc: &Pose2D,
        pb: Option<&Pose2D>,
        go: ObjectId,
        body_go: ObjectId,
    ) -> u64 {
        let layer = scene.get(go).map_or(0, |g| g.layer);
        let mut h = hash_base2d(HASH_SEED, c.base());
        match c {
            Collider2DRef::Box(x) => {
                h = hash_u(h, 1);
                h = hash_f(h, x.size.x);
                h = hash_f(h, x.size.y);
                h = hash_f(h, x.edge_radius);
            }
            Collider2DRef::Circle(x) => {
                h = hash_u(h, 2);
                h = hash_f(h, x.radius);
            }
            Collider2DRef::Capsule(x) => {
                h = hash_u(h, 3);
                h = hash_f(h, x.size.x);
                h = hash_f(h, x.size.y);
                h = hash_u(h, x.direction as u32 as u64);
            }
            Collider2DRef::Polygon(x) => {
                h = hash_u(h, 4);
                h = hash_json(h, &x.points);
            }
            Collider2DRef::Edge(x) => {
                h = hash_u(h, 5);
                h = hash_f(h, x.edge_radius);
                h = hash_json(h, &x.points);
            }
            Collider2DRef::Tilemap(x) => {
                h = hash_u(h, 6);
                for &b in x.shape_key.as_bytes() {
                    h = hash_u(h, b as u64);
                }
            }
        }
        h = hash_u(h, body_go as u64);
        h = hash_u(h, layer as u32 as u64);
        if body_go != go
            && let Some(pb) = pb
        {
            let q = |v: f32| (v * 1e4).round() as i64 as u64;
            h = hash_u(h, q(pc.p.x - pb.p.x));
            h = hash_u(h, q(pc.p.y - pb.p.y));
            h = hash_u(h, q(pc.angle - pb.angle));
        }
        if let Some(se) = scene.find_component::<SurfaceEffector2D>(go)
            && let Some(c) = scene.get_as::<SurfaceEffector2D>(se)
        {
            h = hash_u(h, 0x5E00 | u64::from(component_enabled(scene, se)));
            h = hash_f(h, c.speed);
        }
        if let Some(pe) = scene.find_component::<PlatformEffector2D>(go)
            && let Some(c) = scene.get_as::<PlatformEffector2D>(pe)
        {
            h = hash_u(h, 0x5F00 | u64::from(component_enabled(scene, pe)));
            h = hash_u(h, u64::from(c.use_one_way));
            h = hash_f(h, c.surface_arc);
        }
        h
    }

    fn build_shapes(&mut self, scene: &Scene, comp: ObjectId, c: Collider2DRef) {
        let rec = &self.shapes[&comp];
        let (go, body_go) = (rec.go, rec.body_go);
        let Some(body) = self.body_of(body_go) else { return };
        let pc = pose_of(scene, go);
        let pb = pose_of(scene, body_go);
        let rel = pc.angle - pb.angle;
        let rel_pos = rotate(pc.p - pb.p, -pb.angle);
        // Body-local point of a collider-local point (the collider's scale applies in its own frame).
        let local = |q: Vec2| rel_pos + rotate(Vec2::new(q.x * pc.scale.x, q.y * pc.scale.y), rel);
        let base = c.base();

        let mut shapes: Vec<(Pose, SharedShape)> = Vec::new();
        let add_polygon = |pts: &[Vec2], radius: f32, shapes: &mut Vec<(Pose, SharedShape)>| {
            if pts.len() < 3 {
                return;
            }
            let pts: Vec<Vector> = pts.iter().map(|&p| v(p)).collect();
            let shape = if radius > 0.0 {
                SharedShape::round_convex_hull(&pts, radius)
            } else {
                SharedShape::convex_hull(&pts)
            };
            if let Some(s) = shape {
                shapes.push((Pose::IDENTITY, s));
            }
        };
        match c {
            Collider2DRef::Box(b) => {
                let h = Vec2::new(b.size.x * 0.5 * pc.scale.x, b.size.y * 0.5 * pc.scale.y);
                let shape = if b.edge_radius > 0.0 {
                    SharedShape::round_cuboid(h.x.abs(), h.y.abs(), b.edge_radius)
                } else {
                    SharedShape::cuboid(h.x.abs(), h.y.abs())
                };
                shapes.push((Pose::new(v(local(base.offset)), rel), shape));
            }
            Collider2DRef::Circle(ci) => {
                let r = ci.radius * pc.scale.x.max(pc.scale.y);
                shapes.push((Pose::from_translation(v(local(base.offset))), SharedShape::ball(r)));
            }
            Collider2DRef::Capsule(cap) => {
                let vertical = cap.direction == 0;
                let diameter = if vertical { cap.size.x * pc.scale.x } else { cap.size.y * pc.scale.y };
                let length = if vertical { cap.size.y * pc.scale.y } else { cap.size.x * pc.scale.x };
                let r = diameter * 0.5;
                let half = (length * 0.5 - r).max(0.0);
                let axis = if vertical { Vec2::new(0.0, 1.0) } else { Vec2::new(1.0, 0.0) };
                let center = local(base.offset);
                let d = rotate(axis, rel) * half;
                let shape = if half < 1e-4 { SharedShape::ball(r) } else { SharedShape::capsule(v(d * -1.0), v(d), r) };
                shapes.push((Pose::from_translation(v(center)), shape));
            }
            Collider2DRef::Polygon(poly) => {
                let pts: Vec<Vec2> = points2d(&poly.points).into_iter().map(|p| local(p + base.offset)).collect();
                if is_convex(&pts) {
                    add_polygon(&pts, 0.0, &mut shapes);
                } else {
                    for tri in triangulate(pts) {
                        add_polygon(&tri, 0.0, &mut shapes);
                    }
                }
            }
            Collider2DRef::Edge(e) => {
                let pts: Vec<Vec2> = points2d(&e.points).into_iter().map(|p| local(p + base.offset)).collect();
                for &[a, b] in pts.array_windows() {
                    let shape = if e.edge_radius > 0.0 {
                        SharedShape::capsule(v(a), v(b), e.edge_radius)
                    } else {
                        SharedShape::segment(v(a), v(b))
                    };
                    shapes.push((Pose::IDENTITY, shape));
                }
            }
            Collider2DRef::Tilemap(tc) => {
                for poly in &tc.polygons {
                    let pts: Vec<Vec2> = poly.iter().map(|&p| local(p + base.offset)).collect();
                    if is_convex(&pts) {
                        add_polygon(&pts, 0.0, &mut shapes);
                    } else {
                        for tri in triangulate(pts) {
                            add_polygon(&tri, 0.0, &mut shapes);
                        }
                    }
                }
            }
        }

        // Effector contact hooks.
        let mut platform = None;
        let mut surface = None;
        if base.used_by_effector {
            surface = enabled_component::<SurfaceEffector2D>(scene, go).map(|se| se.speed);
            platform = enabled_component::<PlatformEffector2D>(scene, go)
                .filter(|pe| pe.use_one_way)
                .map(|pe| (pe.surface_arc * 0.5 * DEG2RAD).cos());
        }
        let mut hooks = if platform.is_some() || surface.is_some() {
            ActiveHooks::MODIFY_SOLVER_CONTACTS
        } else {
            ActiveHooks::empty()
        };
        if self.hooks.ignored_pairs.iter().any(|&(a, b)| a == comp || b == comp) {
            hooks |= ActiveHooks::FILTER_CONTACT_PAIRS | ActiveHooks::FILTER_INTERSECTION_PAIR;
        }
        let groups = self.groups_for(scene.get(go).map_or(0, |g| g.layer), base.include_layers, base.exclude_layers);
        let mut handles = Vec::with_capacity(shapes.len());
        for (pose, shape) in shapes {
            let mut types = ActiveCollisionTypes::default();
            if base.is_trigger {
                types |= ActiveCollisionTypes::KINEMATIC_FIXED | ActiveCollisionTypes::KINEMATIC_KINEMATIC;
            }
            let friction =
                if (base.friction - 0.4).abs() < 1e-6 { self.tuning.default_friction } else { base.friction };
            let restitution =
                if base.bounciness.abs() < 1e-6 { self.tuning.default_restitution } else { base.bounciness };
            let collider = ColliderBuilder::new(shape)
                .position(pose)
                .density(1.0)
                .friction(friction)
                .restitution(restitution)
                .sensor(base.is_trigger)
                .collision_groups(groups)
                .active_hooks(hooks)
                .active_collision_types(types)
                .user_data(comp as u128);
            let h = self.world.insert_collider(collider, Some(body));
            if let Some(cos_half) = platform {
                self.hooks.platforms.insert(h, cos_half);
            }
            if let Some(speed) = surface {
                self.hooks.surfaces.insert(h, speed);
            }
            handles.push(h);
        }
        let Some(rec) = self.shapes.get_mut(&comp) else { return };
        rec.colliders = handles;
        rec.include_layers = base.include_layers as u32;
        rec.exclude_layers = base.exclude_layers as u32;
        if let Some(br) = self.bodies.get_mut(&body_go) {
            br.mass_dirty = true;
        }
    }

    fn remove_colliders(&mut self, handles: &[ColliderHandle]) {
        for &h in handles {
            self.world.remove_collider(h);
            self.hooks.platforms.remove(&h);
            self.hooks.surfaces.remove(&h);
        }
    }

    fn sync(&mut self, scene: &Scene) {
        self.refresh_lists(scene);
        for b in self.bodies.values_mut() {
            b.seen = false;
        }
        for s in self.shapes.values_mut() {
            s.seen = false;
        }
        let rbs = std::mem::take(&mut self.active_bodies);
        for &id in &rbs {
            let Some(rb) = scene.get_as::<Rigidbody2D>(id) else { continue };
            if component_enabled(scene, id)
                && rb.simulated
                && let Some(go) = scene.component_owner(id)
            {
                self.ensure_body(scene, go, Some((id, rb)));
            }
        }
        self.active_bodies = rbs;
        let colliders = std::mem::take(&mut self.active_colliders);
        for &id in &colliders {
            let Some(entry) = scene.component(id) else { continue };
            let Some(c) = Collider2DRef::of(&entry.data) else { continue };
            if !entry.enabled {
                continue;
            }
            let go = entry.owner;
            let owner = Self::body_owner(scene, go);
            if !self.bodies.get(&owner).is_some_and(|b| b.seen) {
                self.ensure_body(scene, owner, None);
            }
            let tf_ver = scene.transform(go).version();
            let body_tf_ver = if owner != go { scene.transform(owner).version() } else { tf_ver };
            let rec = self.shapes.entry(id).or_default();
            rec.seen = true;
            let pc = match rec.cached_pose {
                Some(p) if rec.seen_tf_version == tf_ver && rec.go == go => p,
                _ => {
                    let p = pose_of(scene, go);
                    rec.cached_pose = Some(p);
                    rec.seen_tf_version = tf_ver;
                    p
                }
            };
            let pb = if owner != go {
                let p = match rec.cached_body_pose {
                    Some(p) if rec.seen_body_tf_version == body_tf_ver && rec.body_go == owner => p,
                    _ => {
                        let p = pose_of(scene, owner);
                        rec.cached_body_pose = Some(p);
                        rec.seen_body_tf_version = body_tf_ver;
                        p
                    }
                };
                Some(p)
            } else {
                None
            };
            let sig = Self::signature(scene, c, &pc, pb.as_ref(), go, owner);
            if rec.signature == sig
                && rec.body_go == owner
                && !scale_changed(rec.scale.x, pc.scale.x)
                && !scale_changed(rec.scale.y, pc.scale.y)
            {
                continue;
            }
            let old = std::mem::take(&mut rec.colliders);
            let old_body = rec.body_go;
            rec.body_go = owner;
            rec.go = go;
            rec.signature = sig;
            rec.scale = pc.scale;
            self.remove_colliders(&old);
            if old_body != 0
                && old_body != owner
                && let Some(b) = self.bodies.get_mut(&old_body)
            {
                b.mass_dirty = true;
            }
            self.build_shapes(scene, id, c);
        }
        self.active_colliders = colliders;
        // Gone: shapes of removed colliders, bodies nothing uses any more.
        let gone: Vec<ObjectId> = self.shapes.iter().filter(|(_, s)| !s.seen).map(|(id, _)| *id).collect();
        for id in gone {
            let Some(rec) = self.shapes.remove(&id) else { continue };
            self.remove_colliders(&rec.colliders);
            if let Some(b) = self.bodies.get_mut(&rec.body_go) {
                b.mass_dirty = true;
            }
        }
        for (_, br) in self.bodies.extract_if(|_, b| !b.seen) {
            self.world.remove_body(br.handle);
        }
        self.update_mass(scene);
        // Transforms moved by scripts or the editor since the last step (skip unchanged transform versions).
        for (&go, br) in self.bodies.iter_mut() {
            if !scene.is_alive(go) || (!self.tuning.auto_sync_transforms && br.body_type == 0) {
                continue;
            }
            let ver = scene.transform(go).version();
            if ver == br.seen_version {
                continue;
            }
            br.seen_version = ver;
            let p = pose_of(scene, go);
            let moved = len(p.p - br.written_pos) > 1e-5 || angle_delta(p.angle, br.written_angle).abs() > 1e-5;
            if !moved {
                continue;
            }
            let body = &mut self.world.bodies[br.handle];
            if br.body_type == 1 {
                body.set_next_kinematic_position(Pose::new(v(p.p), p.angle));
            } else {
                body.set_position(Pose::new(v(p.p), p.angle), true);
            }
            br.prev_pos = p.p;
            br.prev_angle = p.angle;
            br.curr_pos = p.p;
            br.curr_angle = p.angle;
            br.written_pos = p.p;
            br.written_angle = p.angle;
        }
        self.sync_joints(scene);
    }

    /// Mass: the Rigidbody2D's mass, shapes give the distribution.
    fn update_mass(&mut self, scene: &Scene) {
        for br in self.bodies.values_mut() {
            if !br.mass_dirty {
                continue;
            }
            br.mass_dirty = false;
            if br.body_type != 0 {
                continue;
            }
            let mass = scene.get_as::<Rigidbody2D>(br.rb).map_or(1.0, |rb| rb.mass);
            let handles: Vec<ColliderHandle> = self.world.bodies[br.handle].colliders().to_vec();
            let area: f32 = handles.iter().filter_map(|h| self.world.colliders.get(*h)).map(Collider::volume).sum();
            let density = if area > 1e-9 { mass / area } else { 0.0 };
            for h in &handles {
                if let Some(c) = self.world.colliders.get_mut(*h) {
                    c.set_density(density);
                }
            }
            let body = &mut self.world.bodies[br.handle];
            // Nothing with an area (edges only, or no collider): a point mass.
            body.set_additional_mass(if area > 1e-9 { 0.0 } else { mass }, true);
            body.recompute_mass_properties_from_colliders(&self.world.colliders);
        }
    }

    fn sync_joints(&mut self, scene: &Scene) {
        if self.active_joints.is_empty() && self.joints.is_empty() {
            return;
        }
        let mut live = std::mem::take(&mut self.live_joints_scratch);
        live.clear();
        let joints = std::mem::take(&mut self.active_joints);
        for &id in &joints {
            let Some(entry) = scene.component(id) else { continue };
            let Some(j) = Joint2DRef::of(&entry.data) else { continue };
            if !entry.enabled {
                continue;
            }
            live.insert(id);
            if let Some(rec) = self.joints.get(&id) {
                if self.world.impulse_joints.get(rec.handle).is_some() {
                    continue;
                }
                // A body it was attached to was removed (with its joints): build it again.
                if let Some(rec) = self.joints.remove(&id)
                    && let Some(h) = rec.helper
                {
                    self.world.remove_body(h);
                }
            }
            let go = entry.owner;
            let Some(a) = self.body_of(Self::body_owner(scene, go)) else { continue };
            let jb = j.base();
            let other = Some(jb.connected_body).filter(|&o| o != 0 && scene.is_alive(o));
            let pa = pose_of(scene, go);
            let mut helper = None;
            let b = match other.and_then(|o| self.body_of(Self::body_owner(scene, o))) {
                Some(b) => b,
                None => {
                    // Anchored to the world: a static helper body at the connected anchor.
                    let world = if jb.auto_configure_connected_anchor {
                        pa.p + rotate(jb.anchor, pa.angle)
                    } else {
                        jb.connected_anchor
                    };
                    let h = self.world.insert_body(RigidBodyBuilder::fixed().translation(v(world)));
                    helper = Some(h);
                    h
                }
            };
            let world_anchor = pa.p + rotate(Vec2::new(jb.anchor.x * pa.scale.x, jb.anchor.y * pa.scale.y), pa.angle);
            let (pose_a, pose_b) = (*self.world.bodies[a].position(), *self.world.bodies[b].position());
            let local_a = pose_a.inverse_transform_point(v(world_anchor));
            let local_b = if jb.auto_configure_connected_anchor || other.is_none() {
                pose_b.inverse_transform_point(v(world_anchor))
            } else {
                v(jb.connected_anchor)
            };
            // Frame 2's rotation makes both frames coincide now: the current relative angle is the reference.
            let rot_b_of_a = |r: Rotation| pose_b.rotation.inverse() * pose_a.rotation * r;
            let frames = |joint: &mut GenericJoint, axis_angle: f32| {
                let r = Rotation::new(axis_angle);
                joint.set_local_frame1(Pose::from_parts(local_a, r));
                joint.set_local_frame2(Pose::from_parts(local_b, rot_b_of_a(r)));
            };
            let world_a = pose_a.transform_point(local_a);
            let world_b = pose_b.transform_point(local_b);
            let start_distance = (world_b - world_a).length();
            let mut joint = match j {
                Joint2DRef::Hinge(h) => {
                    let mut g = GenericJoint::new(JointAxesMask::LOCKED_REVOLUTE_AXES);
                    frames(&mut g, 0.0);
                    if h.use_limits {
                        g.set_limits(JointAxis::AngX, [h.lower_angle * DEG2RAD, h.upper_angle * DEG2RAD]);
                    }
                    if h.use_motor {
                        motor_velocity(&mut g, JointAxis::AngX, h.motor_speed * DEG2RAD, h.max_motor_torque);
                    }
                    g
                }
                Joint2DRef::Distance(d) => {
                    let length = if d.distance >= 0.0 { d.distance } else { start_distance }.max(0.005);
                    let mut g = GenericJoint { coupled_axes: JointAxesMask::LIN_AXES, ..GenericJoint::default() };
                    // Coupled linear axes: LinX is the distance between the anchors.
                    frames(&mut g, 0.0);
                    g.set_limits(JointAxis::LinX, [if d.max_distance_only { 0.0 } else { length }, length]);
                    g
                }
                Joint2DRef::Spring(s) => {
                    let length = if s.distance >= 0.0 { s.distance } else { start_distance }.max(0.005);
                    let mut g = GenericJoint { coupled_axes: JointAxesMask::LIN_AXES, ..GenericJoint::default() };
                    // Coupled linear axes: LinX is the distance between the anchors.
                    frames(&mut g, 0.0);
                    if s.frequency > 0.0 {
                        spring(&mut g, JointAxis::LinX, length, s.frequency, s.damping_ratio);
                    }
                    g
                }
                Joint2DRef::Slider(s) => {
                    let mut g = GenericJoint::new(JointAxesMask::LOCKED_PRISMATIC_AXES);
                    frames(&mut g, s.angle * DEG2RAD);
                    if s.use_limits {
                        g.set_limits(JointAxis::LinX, [s.lower_translation, s.upper_translation]);
                    }
                    if s.use_motor {
                        motor_velocity(&mut g, JointAxis::LinX, s.motor_speed, s.max_motor_force);
                    }
                    g
                }
                Joint2DRef::Wheel(w) => {
                    // Point on a line: free along the suspension axis (sprung) and in rotation (motor).
                    let mut g = GenericJoint::new(JointAxesMask::LIN_Y);
                    frames(&mut g, w.suspension_angle * DEG2RAD);
                    if w.suspension_frequency > 0.0 {
                        spring(&mut g, JointAxis::LinX, 0.0, w.suspension_frequency, w.suspension_damping);
                    }
                    if w.use_motor {
                        motor_velocity(&mut g, JointAxis::AngX, w.motor_speed * DEG2RAD, w.max_motor_torque);
                    }
                    g
                }
                Joint2DRef::Fixed(fj) => {
                    let mut g = GenericJoint::new(JointAxesMask::LOCKED_FIXED_AXES);
                    frames(&mut g, 0.0);
                    if fj.frequency > 0.0 {
                        g.softness = SpringCoefficients::new(fj.frequency, fj.damping_ratio);
                    }
                    g
                }
            };
            joint.set_contacts_enabled(jb.enable_collision);
            let handle = self.world.insert_impulse_joint(a, b, joint);
            self.joints.insert(id, JointRec { handle, helper });
        }
        self.active_joints = joints;
        if self.joints.len() > live.len() {
            for (_, rec) in self.joints.extract_if(|id, _| !live.contains(id)) {
                self.world.impulse_joints.remove(rec.handle, true);
                if let Some(h) = rec.helper {
                    self.world.remove_body(h);
                }
            }
        }
        self.live_joints_scratch = live;
    }

    fn apply_effectors(&mut self, scene: &Scene) {
        let gravity = self.world.gravity;
        for &(sensor, visitor) in self.sensor_overlaps.keys() {
            let (Some(eg), Some(vgo)) =
                (self.shapes.get(&sensor).map(|r| r.go), self.shapes.get(&visitor).map(|r| r.go))
            else {
                continue;
            };
            let Some(sc) = scene.component(sensor).and_then(|e| Collider2DRef::of(&e.data)) else { continue };
            if !sc.base().used_by_effector {
                continue;
            }
            let Some(vb) = self.body_of(Self::body_owner(scene, vgo)) else { continue };
            let aabb = self.shapes.get(&visitor).and_then(|rec| {
                rec.colliders
                    .iter()
                    .filter_map(|h| self.world.colliders.get(*h))
                    .map(|c| c.compute_aabb())
                    .reduce(|a, b| a.merged(&b))
            });
            let body = &mut self.world.bodies[vb];
            if !body.is_dynamic() {
                continue;
            }
            let ep = pose_of(scene, eg);
            let mass = body.mass();
            let vel = body.linvel();
            if let Some(a) = enabled_component::<AreaEffector2D>(scene, eg) {
                let ang = a.force_angle * DEG2RAD + if a.use_global_angle { 0.0 } else { ep.angle };
                body.add_force(Vector::new(ang.cos(), ang.sin()) * a.force_magnitude, true);
                if a.linear_drag > 0.0 {
                    body.add_force(-vel * a.linear_drag * mass, true);
                }
                self.forces = true;
            }
            if let Some(pe) = enabled_component::<PointEffector2D>(scene, eg) {
                let d = f(body.center_of_mass()) - ep.p;
                let dist = (len(d) * pe.distance_scale).max(0.05);
                let dir = d * (1.0 / len(d).max(1e-5));
                let mag = pe.force_magnitude
                    / match pe.force_mode {
                        2 => dist * dist,
                        1 => dist,
                        _ => 1.0,
                    };
                body.add_force(v(dir * mag), true);
                self.forces = true;
            }
            if let Some(bu) = enabled_component::<BuoyancyEffector2D>(scene, eg)
                && let Some(aabb) = aabb
            {
                let surface = ep.p.y + bu.surface_level;
                let h = aabb.maxs.y - aabb.mins.y;
                if h <= 0.0 {
                    continue;
                }
                let submerged = ((surface - aabb.mins.y) / h).clamp(0.0, 1.0);
                if submerged <= 0.0 {
                    continue;
                }
                let area = (aabb.maxs.x - aabb.mins.x) * h * submerged;
                body.add_force(-gravity * (bu.density * area), true);
                body.add_force(-vel * (bu.linear_drag * mass * submerged), true);
                body.add_torque(-body.angvel() * bu.angular_drag * mass * submerged, true);
                self.forces = true;
            }
        }
    }

    /// Dynamic and kinematic bodies back into their transforms (2D: XY position, rotation about Z; Z and tilt are
    /// kept).
    fn write_back(&mut self, scene: &mut Scene) {
        for (&go, br) in self.bodies.iter_mut() {
            if br.body_type == 2 || !scene.is_alive(go) {
                continue;
            }
            let body = &self.world.bodies[br.handle];
            if body.is_sleeping() {
                continue;
            }
            let pose = body.position();
            let (p, a) = (f(pose.translation), pose.rotation.angle());
            br.curr_pos = p;
            br.curr_angle = a;
            if p == br.written_pos && a == br.written_angle {
                continue; // at rest: nothing moved
            }
            let cur = scene.position(go);
            let e = scene.rotation(go).to_euler();
            scene.set_world_pose(go, Vec3::new(p.x, p.y, cur.z), Quat::euler(Vec3::new(e.x, e.y, a * RAD2DEG)));
            br.written_pos = p;
            br.written_angle = a;
            br.seen_version = scene.transform(go).version();
        }
    }

    /// Enter / exit events: the touching collider pairs after this step against the ones after the last.
    /// `before`: the bodies' velocities before the step (a new contact reports the approach speed, not what is left
    /// after the solver resolved it). When `filter_stay_by_scripts` is true, `CollisionStay`/`TriggerStay` events are
    /// skipped for pairs where neither object has a script listening for that callback.
    fn collect_events(
        &mut self,
        scene: &Scene,
        events: &mut Vec<PhysicsEvent>,
        before: &HashMap<RigidBodyHandle, Vector>,
        filter_stay_by_scripts: bool,
    ) {
        let comp_of = |c: &Collider| c.user_data as ObjectId;
        let mut contacts = std::mem::take(&mut self.next_contacts);
        contacts.clear();
        for pair in self.world.narrow_phase.contact_pairs() {
            if !pair.has_any_active_contact() {
                continue;
            }
            let (Some(c1), Some(c2)) =
                (self.world.colliders.get(pair.collider1), self.world.colliders.get(pair.collider2))
            else {
                continue;
            };
            let (k1, k2) = (comp_of(c1), comp_of(c2));
            let (Some(s1), Some(s2)) = (self.shapes.get(&k1), self.shapes.get(&k2)) else { continue };
            let key = (k1.min(k2), k1.max(k2));
            if let Some(t) = contacts.get_mut(&key) {
                t.count += 1;
                continue;
            }
            let mut t = Touch { count: 1, a: s1.go, b: s2.go, ..Touch::default() };
            if let Some(m) = pair.solver_manifolds().iter().find(|m| !m.data.solver_contacts.is_empty()) {
                // Rapier's normal points from collider 1 to 2; the event carries it from B to A (towards the receiver
                // on side A), like the C++.
                t.normal = f(-m.data.normal);
                if let Some(cp) = m.points.first() {
                    t.point = f(c1.position().transform_point(cp.local_p1));
                }
            }
            let vel = |c: &Collider| {
                c.parent().map_or(Vector::ZERO, |h| {
                    before.get(&h).copied().or_else(|| self.world.bodies.get(h).map(|b| b.linvel())).unwrap_or_default()
                })
            };
            t.relative_velocity = f(vel(c1) - vel(c2));
            contacts.insert(key, t);
        }
        let mut sensors = std::mem::take(&mut self.next_sensors);
        sensors.clear();
        for (h1, h2, intersecting) in self.world.narrow_phase.intersection_pairs() {
            if !intersecting {
                continue;
            }
            let (Some(c1), Some(c2)) = (self.world.colliders.get(h1), self.world.colliders.get(h2)) else { continue };
            if c1.is_sensor() == c2.is_sensor() {
                continue; // sensors do not detect sensors
            }
            let (sc, vc) = if c1.is_sensor() { (comp_of(c1), comp_of(c2)) } else { (comp_of(c2), comp_of(c1)) };
            let (Some(s), Some(vis)) = (self.shapes.get(&sc), self.shapes.get(&vc)) else { continue };
            sensors.entry((sc, vc)).and_modify(|t| t.count += 1).or_insert(Touch {
                count: 1,
                a: s.go,
                b: vis.go,
                ..Touch::default()
            });
        }
        let ev = |kind, k: &(ObjectId, ObjectId), t: &Touch| PhysicsEvent {
            kind,
            a: t.a,
            b: t.b,
            collider_a: k.0,
            collider_b: k.1,
            normal: Vec3::new(t.normal.x, t.normal.y, 0.0),
            point: Vec3::new(t.point.x, t.point.y, 0.0),
            relative_velocity: Vec3::new(t.relative_velocity.x, t.relative_velocity.y, 0.0),
            is_2d: true,
        };
        let shapes = &self.shapes;
        // Exits only while both colliders still exist (removed ones end silently, like Box2D's destroyed shapes).
        let alive = |k: &(ObjectId, ObjectId)| shapes.contains_key(&k.0) && shapes.contains_key(&k.1);
        const COL_STAY_2D_BIT: i32 = 1 << 18;
        const TRIG_STAY_2D_BIT: i32 = 1 << 19;
        let has_any_scripts = !filter_stay_by_scripts || !scene.view::<ScriptComponent>().is_empty();
        for (k, t) in &contacts {
            if !self.contacts.contains_key(k) {
                events.push(ev(PhysicsEventKind::CollisionEnter, k, t));
            } else if !filter_stay_by_scripts
                || (has_any_scripts && crate::pair_listens_stay(scene, t.a, t.b, COL_STAY_2D_BIT))
            {
                events.push(ev(PhysicsEventKind::CollisionStay, k, t));
            }
        }
        for (k, t) in &self.contacts {
            if !contacts.contains_key(k) && alive(k) {
                events.push(PhysicsEvent {
                    normal: Vec3::ZERO,
                    point: Vec3::ZERO,
                    ..ev(PhysicsEventKind::CollisionExit, k, t)
                });
            }
        }
        for (k, t) in &sensors {
            if !self.sensor_overlaps.contains_key(k) {
                events.push(ev(PhysicsEventKind::TriggerEnter, k, t));
            } else if !filter_stay_by_scripts
                || (has_any_scripts && crate::pair_listens_stay(scene, t.a, t.b, TRIG_STAY_2D_BIT))
            {
                events.push(ev(PhysicsEventKind::TriggerStay, k, t));
            }
        }
        for (k, t) in &self.sensor_overlaps {
            if !sensors.contains_key(k) && alive(k) {
                events.push(ev(PhysicsEventKind::TriggerExit, k, t));
            }
        }
        self.next_contacts = std::mem::replace(&mut self.contacts, contacts);
        self.next_sensors = std::mem::replace(&mut self.sensor_overlaps, sensors);
    }

    /// A query filter: layer mask and (optionally) triggers.
    fn query_predicate(mask: u32, triggers: bool) -> impl Fn(ColliderHandle, &Collider) -> bool {
        move |_, c| (c.collision_groups().memberships.bits() & mask) != 0 && (triggers || !c.is_sensor())
    }

    fn hit_of(&self, h: ColliderHandle) -> Option<(ObjectId, ObjectId)> {
        let comp = self.world.colliders.get(h)?.user_data as ObjectId;
        Some((comp, self.shapes.get(&comp)?.go))
    }
}

/// A velocity motor (Box2D: motor speed + max force / torque).
fn motor_velocity(g: &mut GenericJoint, axis: JointAxis, speed: f32, max_force: f32) {
    g.set_motor_model(axis, MotorModel::AccelerationBased);
    g.set_motor(axis, 0.0, speed, 0.0, 1.0e4);
    g.set_motor_max_force(axis, max_force);
}

/// A mass-normalized spring towards `rest` (Box2D: hertz + damping ratio).
fn spring(g: &mut GenericJoint, axis: JointAxis, rest: f32, hertz: f32, damping_ratio: f32) {
    let omega = std::f32::consts::TAU * hertz;
    g.set_motor_model(axis, MotorModel::AccelerationBased);
    g.set_motor(axis, rest, 0.0, omega * omega, 2.0 * damping_ratio * omega);
}

impl Physics2DWorld {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn begin_play(&mut self, scene: &Scene, gravity: Vec2, matrix: &CollisionMatrix) {
        self.shutdown();
        self.gravity = gravity;
        let mut world = RapierWorld::new();
        world.gravity = v(gravity);
        let mut imp = Box::new(Impl {
            world,
            matrix: *matrix,
            hooks: Hooks::default(),
            bodies: HashMap::new(),
            shapes: HashMap::new(),
            joints: HashMap::new(),
            contacts: FastMap::default(),
            sensor_overlaps: FastMap::default(),
            before_vel: HashMap::new(),
            next_contacts: FastMap::default(),
            next_sensors: FastMap::default(),
            live_joints_scratch: HashSet::new(),
            forces: false,
            lists_version: u64::MAX,
            active_bodies: Vec::new(),
            active_colliders: Vec::new(),
            active_joints: Vec::new(),
            tuning: self.tuning,
        });
        imp.sync(scene);
        // Fill the broad phase so queries work before the first step (Box2D creates its proxies immediately).
        let Impl { world, hooks, .. } = &mut *imp;
        world.detect_collisions(&*hooks, &());
        self.imp = Some(imp);
    }

    pub fn shutdown(&mut self) {
        self.cached_stats.take();
        self.stats = crate::PhysicsStats::default();
        self.imp = None;
    }

    pub fn active(&self) -> bool {
        self.imp.is_some()
    }

    /// Shifts every 2D rigidbody and interpolation history by `-shift` after a floating-origin rebase.
    pub fn rebase_origin(&mut self, scene: &Scene, shift: Vec2) {
        let Some(imp) = &mut self.imp else { return };
        if shift.x == 0.0 && shift.y == 0.0 {
            return;
        }
        let d = v(shift);
        for (&go, br) in imp.bodies.iter_mut() {
            let body = &mut imp.world.bodies[br.handle];
            let mut p = *body.position();
            p.translation -= d;
            body.set_position(p, false);
            br.prev_pos = br.prev_pos - shift;
            br.curr_pos = br.curr_pos - shift;
            br.written_pos = br.written_pos - shift;
            if scene.is_alive(go) {
                br.seen_version = scene.transform(go).version();
            }
        }
    }

    pub fn set_gravity(&mut self, g: Vec2) {
        self.gravity = g;
        if let Some(imp) = &mut self.imp {
            imp.world.gravity = v(g);
            imp.world.wake_up_all(true);
        }
    }

    pub fn gravity(&self) -> Vec2 {
        self.gravity
    }

    pub fn set_tuning(&mut self, tuning: crate::PhysicsTuning) {
        self.tuning = tuning.clamped();
        if let Some(imp) = &mut self.imp {
            let old_f = imp.tuning.default_friction;
            let old_r = imp.tuning.default_restitution;
            let old_s = imp.tuning.sleep_threshold;
            imp.tuning = self.tuning;
            if (old_s - self.tuning.sleep_threshold).abs() > 1e-6 {
                for (_, b) in imp.world.bodies.iter_mut() {
                    if b.is_dynamic() {
                        apply_sleep_threshold(b, self.tuning.sleep_threshold);
                    }
                }
            }
            if (old_f - self.tuning.default_friction).abs() > 1e-6
                || (old_r - self.tuning.default_restitution).abs() > 1e-6
            {
                for (_, c) in imp.world.colliders.iter_mut() {
                    if (c.friction() - old_f).abs() < 1e-6 {
                        c.set_friction(self.tuning.default_friction);
                    }
                    if (c.restitution() - old_r).abs() < 1e-6 {
                        c.set_restitution(self.tuning.default_restitution);
                    }
                }
            }
        }
    }

    pub fn tuning(&self) -> crate::PhysicsTuning {
        self.tuning
    }

    /// One fixed step: pushes moved transforms, steps, writes dynamic bodies back, appends contact / trigger events.
    pub fn step(&mut self, scene: &mut Scene, dt: f32, events: &mut Vec<PhysicsEvent>) {
        self.step_inner(scene, dt, events, false);
    }

    /// Fixed step for Play Mode: omits `CollisionStay`/`TriggerStay` events when neither object has a listening script.
    pub fn step_for_scripts(&mut self, scene: &mut Scene, dt: f32, events: &mut Vec<PhysicsEvent>) {
        self.step_inner(scene, dt, events, true);
    }

    fn step_inner(&mut self, scene: &mut Scene, dt: f32, events: &mut Vec<PhysicsEvent>, filter_stay: bool) {
        let Some(imp) = &mut self.imp else { return };
        let t0 = std::time::Instant::now();
        imp.sync(scene);
        for br in imp.bodies.values_mut() {
            if br.body_type != 2 {
                let body = &imp.world.bodies[br.handle];
                if !body.is_sleeping() {
                    let pose = body.position();
                    br.prev_pos = f(pose.translation);
                    br.prev_angle = pose.rotation.angle();
                }
            }
        }
        imp.apply_effectors(scene);
        imp.world.integration_parameters.dt = dt;
        imp.world.integration_parameters.num_solver_iterations = self.tuning.solver_iterations.clamp(1, 32) as usize;
        imp.world.integration_parameters.num_internal_pgs_iterations =
            self.tuning.internal_pgs_iterations.clamp(1, 8) as usize;
        imp.world.integration_parameters.max_ccd_substeps = self.tuning.max_ccd_substeps.clamp(1, 16) as usize;
        imp.world.integration_parameters.normalized_allowed_linear_error =
            self.tuning.normalized_allowed_linear_error.clamp(0.0001, 0.1);
        let mut before = std::mem::take(&mut imp.before_vel);
        before.clear();
        for (h, b) in imp.world.bodies.iter() {
            if !b.is_fixed() && !b.is_sleeping() {
                before.insert(h, b.linvel());
            }
        }
        let t1 = std::time::Instant::now();
        {
            #[cfg(not(target_os = "emscripten"))]
            {
                let pool = (imp.world.islands.num_active_bodies() >= PARALLEL_BODIES_2D).then(worker_pool_2d).flatten();
                imp.world.physics_pipeline.set_thread_pool(pool.or_else(|| LOCAL_POOL_2D.with(Clone::clone)));
            }
            let Impl { world, hooks, .. } = &mut **imp;
            world.step_with_events(&*hooks, &());
        }
        let t2 = std::time::Instant::now();
        // Box2D forces last one step; Rapier keeps them until reset (skip scan when no forces were applied).
        if imp.forces {
            imp.forces = false;
            for (_, b) in imp.world.bodies.iter_mut() {
                if b.is_dynamic() {
                    b.reset_forces(false);
                    b.reset_torques(false);
                }
            }
        }
        imp.write_back(scene);
        imp.collect_events(scene, events, &before, filter_stay);
        imp.before_vel = before;
        let t3 = std::time::Instant::now();
        self.cached_stats.take();
        self.stats.sync_in_ms = (t1 - t0).as_secs_f32() * 1000.0;
        self.stats.solver_ms = (t2 - t1).as_secs_f32() * 1000.0;
        self.stats.write_back_ms = (t3 - t2).as_secs_f32() * 1000.0;
        self.stats.last_step_ms = (t3 - t0).as_secs_f32() * 1000.0;
    }

    /// Applies Rigidbody2D interpolation (1 = Interpolate, 2 = Extrapolate) after fixed steps for the remaining
    /// `alpha` fraction of `fixed_dt`. Updates `written_pos`/`written_angle` so the next `sync()` does not mistake
    /// the interpolated pose for a script teleport.
    pub fn interpolate(&mut self, scene: &mut Scene, alpha: f32, fixed_dt: f32) {
        let Some(imp) = &mut self.imp else { return };
        let alpha = alpha.clamp(0.0, 1.0);
        for (&go, br) in imp.bodies.iter_mut() {
            if br.body_type == 2 || br.interpolation == 0 || !scene.is_alive(go) {
                continue;
            }
            let (p, a) = if br.interpolation == 1 {
                let dp = br.curr_pos - br.prev_pos;
                let da = angle_delta(br.curr_angle, br.prev_angle);
                (br.prev_pos + dp * alpha, br.prev_angle + da * alpha)
            } else {
                let b = &imp.world.bodies[br.handle];
                let dt = alpha * fixed_dt;
                (br.curr_pos + f(b.linvel()) * dt, br.curr_angle + b.angvel() * dt)
            };
            if len(p - br.written_pos) <= 1e-6 && angle_delta(a, br.written_angle).abs() <= 1e-6 {
                continue;
            }
            let cur = scene.position(go);
            let e = scene.rotation(go).to_euler();
            scene.set_world_pose(go, Vec3::new(p.x, p.y, cur.z), Quat::euler(Vec3::new(e.x, e.y, a * RAD2DEG)));
            br.written_pos = p;
            br.written_angle = a;
            br.seen_version = scene.transform(go).version();
        }
    }

    // ------------------------------------------------------------------ layer matrix & ignore collision

    pub fn set_collision_matrix(&mut self, matrix: CollisionMatrix) {
        let Some(imp) = &mut self.imp else { return };
        imp.matrix = matrix;
        let shapes = &imp.shapes;
        for (_, c) in imp.world.colliders.iter_mut() {
            let bits = c.collision_groups().memberships.bits();
            let layer = bits.lowest_one().unwrap_or(0) as usize;
            let (inc, exc) =
                shapes.get(&(c.user_data as ObjectId)).map_or((0, 0), |s| (s.include_layers, s.exclude_layers));
            let mask = (matrix[layer.min(31)] | inc) & !exc;
            c.set_collision_groups(InteractionGroups::new(
                Group::from_bits_retain(1u32 << layer.min(31)),
                Group::from_bits_retain(mask),
                InteractionTestMode::And,
            ));
        }
        imp.world.wake_up_all(true);
    }

    pub fn ignore_layer_collision(&mut self, layer1: i32, layer2: i32, ignore: bool) {
        if !(0..32).contains(&layer1) || !(0..32).contains(&layer2) {
            return;
        }
        let Some(imp) = &mut self.imp else { return };
        let (l1, l2) = (layer1 as usize, layer2 as usize);
        let mut m = imp.matrix;
        if ignore {
            m[l1] &= !(1u32 << l2);
            m[l2] &= !(1u32 << l1);
        } else {
            m[l1] |= 1u32 << l2;
            m[l2] |= 1u32 << l1;
        }
        self.set_collision_matrix(m);
    }

    pub fn get_ignore_layer_collision(&self, layer1: i32, layer2: i32) -> Option<bool> {
        if !(0..32).contains(&layer1) || !(0..32).contains(&layer2) {
            return None;
        }
        let imp = self.imp.as_ref()?;
        Some((imp.matrix[layer1 as usize] & (1u32 << layer2 as usize)) == 0)
    }

    pub fn get_layer_collision_mask(&self, layer: i32) -> Option<u32> {
        if !(0..32).contains(&layer) {
            return None;
        }
        let imp = self.imp.as_ref()?;
        Some(imp.matrix[layer as usize])
    }

    pub fn ignore_collision(&mut self, c1: ObjectId, c2: ObjectId, ignore: bool) {
        if c1 == 0 || c2 == 0 || c1 == c2 {
            return;
        }
        let Some(imp) = &mut self.imp else { return };
        let key = (c1.min(c2), c1.max(c2));
        if ignore {
            imp.hooks.ignored_pairs.insert(key);
        } else {
            imp.hooks.ignored_pairs.remove(&key);
        }
        let filter_hooks = ActiveHooks::FILTER_CONTACT_PAIRS | ActiveHooks::FILTER_INTERSECTION_PAIR;
        for cid in [c1, c2] {
            let needs_filter = imp.hooks.ignored_pairs.iter().any(|&(a, b)| a == cid || b == cid);
            if let Some(rec) = imp.shapes.get(&cid) {
                for &h in &rec.colliders {
                    if let Some(c) = imp.world.colliders.get_mut(h) {
                        let mut cur = c.active_hooks();
                        if needs_filter {
                            cur |= filter_hooks;
                        } else {
                            cur.remove(filter_hooks);
                        }
                        c.set_active_hooks(cur);
                    }
                }
            }
        }
        imp.world.wake_up_all(true);
    }

    // ------------------------------------------------------------------ queries (layer mask; triggers optional)

    pub fn raycast(&self, origin: Vec2, direction: Vec2, distance: f32, mask: u32, triggers: bool) -> RaycastHit2D {
        let Some(imp) = &self.imp else { return RaycastHit2D::default() };
        let l = len(direction);
        if l < 1e-8 {
            return RaycastHit2D::default();
        }
        let distance = distance.min(1e6);
        let ray = Ray::new(v(origin), v(direction * (1.0 / l)));
        let pred = Impl::query_predicate(mask, triggers);
        let filter = QueryFilter::default().predicate(&pred);
        let Some((h, i)) = imp.world.cast_ray_and_get_normal(&ray, distance, true, filter) else {
            return RaycastHit2D::default();
        };
        let Some((collider, game_object)) = imp.hit_of(h) else {
            return RaycastHit2D::default();
        };
        RaycastHit2D {
            hit: true,
            game_object,
            collider,
            point: f(ray.point_at(i.time_of_impact)),
            normal: f(i.normal),
            distance: i.time_of_impact,
            fraction: if distance > 0.0 { i.time_of_impact / distance } else { 0.0 },
        }
    }

    /// Every collider along the ray, closest first (one hit per collider).
    pub fn raycast_all(
        &self,
        origin: Vec2,
        direction: Vec2,
        distance: f32,
        mask: u32,
        triggers: bool,
    ) -> Vec<RaycastHit2D> {
        let Some(imp) = &self.imp else { return Vec::new() };
        let l = len(direction);
        if l < 1e-8 {
            return Vec::new();
        }
        let distance = distance.min(1e6);
        let ray = Ray::new(v(origin), v(direction * (1.0 / l)));
        let pred = Impl::query_predicate(mask, triggers);
        let filter = QueryFilter::default().predicate(&pred);
        let mut hits: Vec<RaycastHit2D> = imp
            .world
            .intersect_ray(ray, distance, true, filter)
            .filter_map(|(h, _, i)| {
                let (collider, game_object) = imp.hit_of(h)?;
                Some(RaycastHit2D {
                    hit: true,
                    game_object,
                    collider,
                    point: f(ray.point_at(i.time_of_impact)),
                    normal: f(i.normal),
                    distance: i.time_of_impact,
                    fraction: if distance > 0.0 { i.time_of_impact / distance } else { 0.0 },
                })
            })
            .collect();
        hits.sort_by(|a, b| a.fraction.total_cmp(&b.fraction));
        // One hit per collider (the closest).
        let mut seen = HashSet::new();
        hits.retain(|h| seen.insert(h.collider));
        hits
    }

    fn overlap(
        &self,
        pose: Pose,
        shape: &dyn rapier2d::parry::shape::Shape,
        mask: u32,
        triggers: bool,
    ) -> Vec<ObjectId> {
        let Some(imp) = &self.imp else { return Vec::new() };
        let pred = Impl::query_predicate(mask, triggers);
        let filter = QueryFilter::default().predicate(&pred);
        let mut out = Vec::new();
        for (h, _) in imp.world.intersect_shape(pose, shape, filter) {
            if let Some((_, go)) = imp.hit_of(h)
                && !out.contains(&go)
            {
                out.push(go);
            }
        }
        out
    }

    pub fn overlap_circle(&self, center: Vec2, radius: f32, mask: u32, triggers: bool) -> Vec<ObjectId> {
        self.overlap(Pose::from_translation(v(center)), &Ball::new(radius), mask, triggers)
    }

    pub fn overlap_box(&self, center: Vec2, size: Vec2, angle_deg: f32, mask: u32, triggers: bool) -> Vec<ObjectId> {
        let half = Vector::new(size.x.abs() * 0.5, size.y.abs() * 0.5);
        self.overlap(Pose::new(v(center), angle_deg * DEG2RAD), &Cuboid::new(half), mask, triggers)
    }

    pub fn overlap_point(&self, p: Vec2, mask: u32, triggers: bool) -> Vec<ObjectId> {
        let Some(imp) = &self.imp else { return Vec::new() };
        let pred = Impl::query_predicate(mask, triggers);
        let filter = QueryFilter::default().predicate(&pred);
        let mut out = Vec::new();
        for (h, _) in imp.world.intersect_point(v(p), filter) {
            if let Some((_, go)) = imp.hit_of(h)
                && !out.contains(&go)
            {
                out.push(go);
            }
        }
        out
    }

    fn cast(
        &self,
        pose: Pose,
        shape: &dyn rapier2d::parry::shape::Shape,
        direction: Vec2,
        distance: f32,
        mask: u32,
        triggers: bool,
    ) -> RaycastHit2D {
        let Some(imp) = &self.imp else { return RaycastHit2D::default() };
        let l = len(direction);
        if l < 1e-8 {
            return RaycastHit2D::default();
        }
        let pred = Impl::query_predicate(mask, triggers);
        let filter = QueryFilter::default().predicate(&pred);
        let options = ShapeCastOptions { max_time_of_impact: distance.min(1e6), ..ShapeCastOptions::default() };
        let Some((h, hit)) = imp.world.cast_shape(&pose, v(direction * (1.0 / l)), shape, options, filter) else {
            return RaycastHit2D::default();
        };
        let Some((collider, game_object)) = imp.hit_of(h) else { return RaycastHit2D::default() };
        RaycastHit2D {
            hit: true,
            game_object,
            collider,
            point: f(hit.witness1),
            normal: f(hit.normal1),
            distance: hit.time_of_impact,
            fraction: if distance > 0.0 { hit.time_of_impact / distance } else { 0.0 },
        }
    }

    pub fn circle_cast(
        &self,
        origin: Vec2,
        radius: f32,
        direction: Vec2,
        distance: f32,
        mask: u32,
        triggers: bool,
    ) -> RaycastHit2D {
        self.cast(Pose::from_translation(v(origin)), &Ball::new(radius), direction, distance, mask, triggers)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn box_cast(
        &self,
        origin: Vec2,
        size: Vec2,
        angle_deg: f32,
        direction: Vec2,
        distance: f32,
        mask: u32,
        triggers: bool,
    ) -> RaycastHit2D {
        let half = Vector::new(size.x.abs() * 0.5, size.y.abs() * 0.5);
        self.cast(Pose::new(v(origin), angle_deg * DEG2RAD), &Cuboid::new(half), direction, distance, mask, triggers)
    }

    #[allow(clippy::too_many_arguments)]
    fn cast_all_filtered(
        &self,
        pose: Pose,
        shape: &dyn rapier2d::parry::shape::Shape,
        direction: Vec2,
        distance: f32,
        mask: u32,
        triggers: bool,
        exclude_collider: Option<ObjectId>,
        exclude_body: Option<RigidBodyHandle>,
    ) -> Vec<RaycastHit2D> {
        let Some(imp) = &self.imp else { return Vec::new() };
        let l = len(direction);
        if l < 1e-8 {
            return Vec::new();
        }
        let dir = v(direction * (1.0 / l));
        let max_d = distance.min(1e6);
        let options = ShapeCastOptions { max_time_of_impact: max_d, ..ShapeCastOptions::default() };
        let pred = |h: ColliderHandle, c: &Collider| {
            exclude_collider != Some(c.user_data as ObjectId)
                && exclude_body.is_none_or(|body| c.parent() != Some(body))
                && Impl::query_predicate(mask, triggers)(h, c)
        };
        let dispatcher = imp.world.narrow_phase.query_dispatcher();
        let qp = imp.world.broad_phase.as_query_pipeline(
            dispatcher,
            &imp.world.bodies,
            &imp.world.colliders,
            QueryFilter::default().predicate(&pred),
        );
        let end = Pose::from_parts(pose.translation + dir * max_d, pose.rotation);
        let swept = shape.compute_aabb(&pose).merged(&shape.compute_aabb(&end));
        let mut nearest = FastMap::<ObjectId, RaycastHit2D>::default();
        for (h, c) in qp.intersect_aabb_conservative(swept) {
            let at = c.position();
            let Ok(Some(hit)) =
                dispatcher.cast_shapes(&at.inv_mul(&pose), at.rotation.inverse() * dir, c.shape(), shape, options)
            else {
                continue;
            };
            let Some((collider, game_object)) = imp.hit_of(h) else { continue };
            if nearest.get(&collider).is_some_and(|prev| prev.distance <= hit.time_of_impact) {
                continue;
            }
            nearest.insert(
                collider,
                RaycastHit2D {
                    hit: true,
                    game_object,
                    collider,
                    point: f(at.transform_point(hit.witness1)),
                    normal: f(at.rotation * hit.normal1),
                    distance: hit.time_of_impact,
                    fraction: if distance > 0.0 { hit.time_of_impact / distance } else { 0.0 },
                },
            );
        }
        let mut out: Vec<_> = nearest.into_values().collect();
        out.sort_unstable_by(|a, b| a.distance.total_cmp(&b.distance).then(a.collider.cmp(&b.collider)));
        out
    }

    pub fn circle_cast_all(
        &self,
        origin: Vec2,
        radius: f32,
        direction: Vec2,
        distance: f32,
        mask: u32,
        triggers: bool,
    ) -> Vec<RaycastHit2D> {
        self.cast_all_filtered(
            Pose::from_translation(v(origin)),
            &Ball::new(radius.max(1e-4)),
            direction,
            distance,
            mask,
            triggers,
            None,
            None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn box_cast_all(
        &self,
        origin: Vec2,
        size: Vec2,
        angle_deg: f32,
        direction: Vec2,
        distance: f32,
        mask: u32,
        triggers: bool,
    ) -> Vec<RaycastHit2D> {
        let half = Vector::new(size.x.abs() * 0.5, size.y.abs() * 0.5);
        self.cast_all_filtered(
            Pose::new(v(origin), angle_deg * DEG2RAD),
            &Cuboid::new(half),
            direction,
            distance,
            mask,
            triggers,
            None,
            None,
        )
    }

    /// Casts every sub-shape of `collider` along `direction` for `distance`, ignoring itself (and optionally sibling
    /// colliders attached to the same Rigidbody2D).
    pub fn collider_cast(
        &self,
        collider: ObjectId,
        direction: Vec2,
        distance: f32,
        mask: u32,
        triggers: bool,
        ignore_siblings: bool,
    ) -> Vec<RaycastHit2D> {
        let Some(imp) = &self.imp else { return Vec::new() };
        let Some(rec) = imp.shapes.get(&collider) else { return Vec::new() };
        let exclude_body = if ignore_siblings { imp.body_of(rec.body_go) } else { None };
        let mut best_by_comp: HashMap<ObjectId, RaycastHit2D> = HashMap::new();
        for &h in &rec.colliders {
            let Some(c) = imp.world.colliders.get(h) else { continue };
            let hits = self.cast_all_filtered(
                *c.position(),
                c.shape(),
                direction,
                distance,
                mask,
                triggers,
                Some(collider),
                exclude_body,
            );
            for hit in hits {
                best_by_comp
                    .entry(hit.collider)
                    .and_modify(|cur| {
                        if hit.distance < cur.distance {
                            *cur = hit;
                        }
                    })
                    .or_insert(hit);
            }
        }
        let mut out: Vec<RaycastHit2D> = best_by_comp.into_values().collect();
        out.sort_by(|a, b| a.distance.total_cmp(&b.distance));
        out
    }

    /// World-space 2D axis-aligned bounding box `(min, max)` of a Collider2D component.
    pub fn collider_bounds(&self, scene: &Scene, collider: ObjectId) -> Option<(Vec2, Vec2)> {
        if let Some(imp) = &self.imp
            && let Some(rec) = imp.shapes.get(&collider)
            && !rec.colliders.is_empty()
        {
            let mut aabb: Option<rapier2d::parry::bounding_volume::Aabb> = None;
            for &h in &rec.colliders {
                if let Some(c) = imp.world.colliders.get(h) {
                    let b = c.compute_aabb();
                    aabb = Some(match aabb {
                        None => b,
                        Some(cur) => cur.merged(&b),
                    });
                }
            }
            if let Some(b) = aabb {
                return Some((f(b.mins), f(b.maxs)));
            }
        }
        // Fallback before physics starts or in edit mode: compute from component geometry.
        let entry = scene.component(collider)?;
        let c = Collider2DRef::of(&entry.data)?;
        let p = pose_of(scene, entry.owner);
        let base = c.base();
        let to_world = |loc: Vec2| {
            let s = Vec2::new(loc.x * p.scale.x, loc.y * p.scale.y);
            p.p + rotate(s, p.angle)
        };
        let mut lo = Vec2::new(f32::MAX, f32::MAX);
        let mut hi = Vec2::new(-f32::MAX, -f32::MAX);
        let mut grow = |q: Vec2| {
            lo = Vec2::new(lo.x.min(q.x), lo.y.min(q.y));
            hi = Vec2::new(hi.x.max(q.x), hi.y.max(q.y));
        };
        match c {
            Collider2DRef::Box(b) => {
                let h = b.size * 0.5;
                let o = base.offset;
                for q in [
                    Vec2::new(o.x - h.x, o.y - h.y),
                    Vec2::new(o.x + h.x, o.y - h.y),
                    Vec2::new(o.x + h.x, o.y + h.y),
                    Vec2::new(o.x - h.x, o.y + h.y),
                ] {
                    grow(to_world(q));
                }
            }
            Collider2DRef::Circle(ci) => {
                let center = to_world(base.offset);
                let r = ci.radius.max(0.0) * p.scale.x.abs().max(p.scale.y.abs());
                grow(Vec2::new(center.x - r, center.y - r));
                grow(Vec2::new(center.x + r, center.y + r));
            }
            Collider2DRef::Capsule(ca) => {
                let h = ca.size * 0.5;
                let o = base.offset;
                for q in [
                    Vec2::new(o.x - h.x, o.y - h.y),
                    Vec2::new(o.x + h.x, o.y - h.y),
                    Vec2::new(o.x + h.x, o.y + h.y),
                    Vec2::new(o.x - h.x, o.y + h.y),
                ] {
                    grow(to_world(q));
                }
            }
            Collider2DRef::Polygon(poly) => {
                for pt in points2d(&poly.points) {
                    grow(to_world(pt + base.offset));
                }
            }
            Collider2DRef::Edge(e) => {
                for pt in points2d(&e.points) {
                    grow(to_world(pt + base.offset));
                }
            }
            Collider2DRef::Tilemap(tc) => {
                for poly in &tc.polygons {
                    for &pt in poly {
                        grow(to_world(pt + base.offset));
                    }
                }
            }
        }
        (lo.x <= hi.x && lo.y <= hi.y).then_some((lo, hi))
    }

    /// Closest point on or inside `collider` to world-space `point` (returns `point` itself when inside).
    pub fn closest_point(&self, scene: &Scene, collider: ObjectId, point: Vec2) -> Vec2 {
        if let Some(imp) = &self.imp
            && let Some(rec) = imp.shapes.get(&collider)
            && !rec.colliders.is_empty()
        {
            let qp = v(point);
            let mut best_pt = point;
            let mut best_d2 = f32::MAX;
            for &h in &rec.colliders {
                if let Some(c) = imp.world.colliders.get(h) {
                    let proj = c.shape().project_point(c.position(), qp, true);
                    if proj.is_inside {
                        return point;
                    }
                    let cand = f(proj.point);
                    let d = cand - point;
                    let d2 = d.x * d.x + d.y * d.y;
                    if d2 < best_d2 {
                        best_d2 = d2;
                        best_pt = cand;
                    }
                }
            }
            return best_pt;
        }
        if let Some((lo, hi)) = self.collider_bounds(scene, collider) {
            return Vec2::new(point.x.clamp(lo.x, hi.x), point.y.clamp(lo.y, hi.y));
        }
        point
    }

    // ------------------------------------------------------------------ Rigidbody2D control (by GameObject id)

    fn body(&self, go: ObjectId) -> Option<&rapier2d::dynamics::RigidBody> {
        let imp = self.imp.as_ref()?;
        imp.world.bodies.get(imp.body_of(go)?)
    }

    fn body_mut(&mut self, go: ObjectId) -> Option<&mut rapier2d::dynamics::RigidBody> {
        self.cached_stats.take();
        let imp = self.imp.as_mut()?;
        let h = imp.body_of(go)?;
        imp.world.bodies.get_mut(h)
    }

    /// Linear velocity and angular velocity (degrees per second).
    pub fn velocity(&self, go: ObjectId) -> Option<(Vec2, f32)> {
        self.body(go).map(|b| (f(b.linvel()), b.angvel() * RAD2DEG))
    }

    pub fn set_velocity(&mut self, go: ObjectId, mut vel: Vec2) {
        if let Some(b) = self.body_mut(go) {
            let locks = b.locked_axes();
            if locks.contains(LockedAxes::TRANSLATION_LOCKED_X) {
                vel.x = 0.0;
            }
            if locks.contains(LockedAxes::TRANSLATION_LOCKED_Y) {
                vel.y = 0.0;
            }
            b.set_linvel(v(vel), true);
        }
    }

    pub fn set_angular_velocity(&mut self, go: ObjectId, deg_per_sec: f32) {
        if let Some(b) = self.body_mut(go) {
            let w = if b.locked_axes().contains(LockedAxes::ROTATION_LOCKED) { 0.0 } else { deg_per_sec * DEG2RAD };
            b.set_angvel(w, true);
        }
    }

    /// Force (lasts one step) or impulse; VelocityChange / Acceleration scale by the mass.
    pub fn add_force(&mut self, go: ObjectId, force: Vec2, mode: ForceMode) {
        self.cached_stats.take();
        let Some(imp) = self.imp.as_mut() else { return };
        let Some(h) = imp.body_of(go) else { return };
        let Some(b) = imp.world.bodies.get_mut(h) else { return };
        let m = b.mass();
        match mode {
            ForceMode::Force => {
                b.add_force(v(force), true);
                imp.forces = true;
            }
            ForceMode::Impulse => b.apply_impulse(v(force), true),
            ForceMode::VelocityChange => b.apply_impulse(v(force * m), true),
            ForceMode::Acceleration => {
                b.add_force(v(force * m), true);
                imp.forces = true;
            }
        }
    }

    pub fn add_force_at_position(&mut self, go: ObjectId, force: Vec2, point: Vec2, mode: ForceMode) {
        self.cached_stats.take();
        let Some(imp) = self.imp.as_mut() else { return };
        let Some(h) = imp.body_of(go) else { return };
        let Some(b) = imp.world.bodies.get_mut(h) else { return };
        let m = b.mass();
        match mode {
            ForceMode::Force => {
                b.add_force_at_point(v(force), v(point), true);
                imp.forces = true;
            }
            ForceMode::Impulse => b.apply_impulse_at_point(v(force), v(point), true),
            ForceMode::VelocityChange => b.apply_impulse_at_point(v(force * m), v(point), true),
            ForceMode::Acceleration => {
                b.add_force_at_point(v(force * m), v(point), true);
                imp.forces = true;
            }
        }
    }

    pub fn add_torque(&mut self, go: ObjectId, torque: f32, mode: ForceMode) {
        self.cached_stats.take();
        let Some(imp) = self.imp.as_mut() else { return };
        let Some(h) = imp.body_of(go) else { return };
        let Some(b) = imp.world.bodies.get_mut(h) else { return };
        match mode {
            ForceMode::Impulse | ForceMode::VelocityChange => b.apply_torque_impulse(torque, true),
            ForceMode::Force | ForceMode::Acceleration => {
                b.add_torque(torque, true);
                imp.forces = true;
            }
        }
    }

    /// Moves a body to `p` over the next step (kinematic bodies exactly; dynamic ones by velocity, like Box2D's
    /// target transform over 1/50 s). Keeps a rotation requested by [`Self::move_rotation`] in the same step.
    pub fn move_position(&mut self, go: ObjectId, p: Vec2) {
        let Some(b) = self.body_mut(go) else { return };
        if b.is_kinematic() {
            let rot = b.next_position().rotation;
            b.set_next_kinematic_position(Pose::from_parts(v(p), rot));
        } else if b.is_dynamic() {
            let cur = b.translation();
            b.set_linvel((v(p) - cur) * 50.0, true);
        }
    }

    /// Turns a body to `deg` over the next step, like [`Self::move_position`] (and keeping its target position).
    pub fn move_rotation(&mut self, go: ObjectId, deg: f32) {
        let Some(b) = self.body_mut(go) else { return };
        if b.is_kinematic() {
            let t = b.next_position().translation;
            b.set_next_kinematic_position(Pose::new(t, deg * DEG2RAD));
        } else if b.is_dynamic() {
            b.set_angvel(angle_delta(deg * DEG2RAD, b.rotation().angle()) * 50.0, true);
        }
    }

    /// Teleports a body to `p` immediately (updating interpolation state, without altering velocity).
    pub fn set_position(&mut self, go: ObjectId, p: Vec2) {
        self.cached_stats.take();
        let Some(imp) = self.imp.as_mut() else { return };
        let Some(br) = imp.bodies.get_mut(&go) else { return };
        let body = &mut imp.world.bodies[br.handle];
        let angle = body.rotation().angle();
        body.set_position(Pose::new(v(p), angle), true);
        br.prev_pos = p;
        br.curr_pos = p;
        br.written_pos = p;
    }

    /// Rotates a body to `deg` immediately (works even when `FreezeRotation` is set, updating interpolation state).
    pub fn set_rotation(&mut self, go: ObjectId, deg: f32) {
        self.cached_stats.take();
        let Some(imp) = self.imp.as_mut() else { return };
        let Some(br) = imp.bodies.get_mut(&go) else { return };
        let body = &mut imp.world.bodies[br.handle];
        let pos = Vec2::new(body.translation().x, body.translation().y);
        let angle = deg * DEG2RAD;
        body.set_position(Pose::new(v(pos), angle), true);
        br.prev_angle = angle;
        br.curr_angle = angle;
        br.written_angle = angle;
    }

    pub fn mass(&self, go: ObjectId) -> f32 {
        self.body(go).map_or(0.0, |b| b.mass())
    }

    pub fn is_awake(&self, go: ObjectId) -> bool {
        self.body(go).is_some_and(|b| !b.is_fixed() && !b.is_sleeping())
    }

    pub fn set_awake(&mut self, go: ObjectId, awake: bool) {
        self.cached_stats.take();
        let Some(imp) = self.imp.as_mut() else { return };
        let Some(h) = imp.body_of(go) else { return };
        if awake {
            imp.world.wake_up(h, true);
        } else if let Some(b) = imp.world.bodies.get_mut(h) {
            b.sleep();
        }
    }
}

#[cfg(test)]
mod tuning_tests {
    use super::*;
    use zengine_scene::components::{BoxCollider2D, Collider2DBase};

    #[test]
    fn tuning_applies_defaults_sleep_threshold_and_auto_sync_2d() {
        let mut scene = Scene::default();
        let go = scene.create("Body2D", None);
        scene.add(go, Rigidbody2D::default());
        scene.add(go, BoxCollider2D::default());
        let custom = scene.create("Custom2D", None);
        scene.transform_mut(custom).local_position = Vec3::new(0.0, 50.0, 0.0);
        scene.add(
            custom,
            BoxCollider2D {
                base: Collider2DBase { friction: 0.85, bounciness: 0.25, ..Default::default() },
                ..Default::default()
            },
        );

        let mut world = Physics2DWorld::new();
        world.set_tuning(crate::PhysicsTuning {
            default_friction: 0.75,
            default_restitution: 0.55,
            sleep_threshold: 0.0,
            auto_sync_transforms: false,
            ..Default::default()
        });
        world.begin_play(&scene, Vec2::new(0.0, -9.81), &[u32::MAX; 32]);

        let imp = world.imp.as_ref().unwrap();
        let br = &imp.bodies[&go];
        let b = &imp.world.bodies[br.handle];
        assert!(b.activation().normalized_linear_threshold < 0.0, "sleep_threshold=0 must disable sleep");
        let ch = b.colliders()[0];
        let c = &imp.world.colliders[ch];
        assert!((c.friction() - 0.75).abs() < 1e-5);
        assert!((c.restitution() - 0.55).abs() < 1e-5);

        let c_custom = &imp.world.colliders[imp.world.bodies[imp.bodies[&custom].handle].colliders()[0]];
        assert!((c_custom.friction() - 0.85).abs() < 1e-5);
        assert!((c_custom.restitution() - 0.25).abs() < 1e-5);

        // Moving Transform of a dynamic body while auto_sync_transforms=false must not teleport the body.
        scene.transform_mut(go).local_position = Vec3::new(10.0, 0.0, 0.0);
        let mut events = Vec::new();
        world.step(&mut scene, 1.0 / 60.0, &mut events);
        let pos = scene.position(go);
        assert!(pos.x.abs() < 1e-3, "dynamic 2D body should not sync transform when disabled, got {pos:?}");

        // Live set_tuning updates sleep threshold and default-material colliders.
        world.set_tuning(crate::PhysicsTuning {
            default_friction: 0.3,
            default_restitution: 0.2,
            sleep_threshold: 2.0,
            auto_sync_transforms: true,
            ..Default::default()
        });
        let imp = world.imp.as_ref().unwrap();
        let br = &imp.bodies[&go];
        let expected_sleep = RigidBodyActivation::default_normalized_linear_threshold() * 2.0;
        assert!((imp.world.bodies[br.handle].activation().normalized_linear_threshold - expected_sleep).abs() < 1e-5);
        let c = &imp.world.colliders[imp.world.bodies[br.handle].colliders()[0]];
        assert!((c.friction() - 0.3).abs() < 1e-5);
        assert!((c.restitution() - 0.2).abs() < 1e-5);
    }
}
