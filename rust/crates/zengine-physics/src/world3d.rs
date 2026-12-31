//! 3D physics (port of Physics.cpp) on rapier3d: rigid bodies, colliders, triggers, joints, character controllers
//! and queries.
//!
//! Game layers (0..31) are collision group bits: a shape is a member of `1 << layer` and collides with
//! `matrix[layer]`. Queries filter by their own layer mask only. Behaviour that differs from Box3D: friction is
//! averaged (Box3D: geometric mean), the character controller is Rapier's (collide and slide, autostep), contact
//! solving and sleeping follow Rapier's solver.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak};

use rapier3d::control::{CharacterAutostep, CharacterCollision, CharacterLength, KinematicCharacterController};
use rapier3d::parry::bounding_volume::BoundingVolume;
use rapier3d::parry::query::ShapeCastOptions;
use rapier3d::pipeline::PhysicsWorld as RapierWorld;
use rapier3d::prelude::{
    ActiveCollisionTypes, ActiveEvents, CoefficientCombineRule, Collider, ColliderBuilder, ColliderHandle, ColliderSet,
    CollisionEvent, CollisionEventFlags, ContactPair, EventHandler, GenericJointBuilder, Group, ImpulseJointHandle,
    InteractionGroups, InteractionTestMode, JointAxesMask, JointAxis, LockedAxes, MotorModel, Pose, QueryFilter, Ray,
    Real, RigidBody, RigidBodyActivation, RigidBodyBuilder, RigidBodyHandle, RigidBodySet, Rotation, SharedShape,
    SoftBodySet, SoftBodyTearEvent, TriMeshFlags, Vector,
};
#[cfg(not(target_os = "emscripten"))]
use rapier3d::rayon::{ThreadPool, ThreadPoolBuilder};
use zengine_assets::{AssetDatabase, Mesh};
use zengine_core::{FastMap, ObjectId, log_warn};
use zengine_math::{DEG2RAD, Quat, Vec3, cross, dot};
use zengine_scene::components::{
    BoxCollider, COLLIDER_FAMILY, CapsuleCollider, CharacterController, ColliderBase, FixedJoint, HingeJoint,
    JOINT_FAMILY, JointBase, MeshCollider, MeshRenderer, Rigidbody, SphereCollider, SpringJoint, Terrain,
};
use zengine_scene::{Scene, StructureChange, SubtreeChange};

use crate::{
    COLLISION_ABOVE, COLLISION_BELOW, COLLISION_SIDES, CollisionMatrix, ForceMode, PhysicsEvent, PhysicsEventKind,
    scale_changed,
};

/// Marks the sensor capsule that represents a CharacterController (bit of the collider's user data; the low 64
/// bits hold the GameObject id).
const CHARACTER_SHAPE: u128 = 1 << 64;
/// The weight of a character pushing dynamic bodies (kg).
const CHARACTER_MASS: f32 = 70.0;

fn tv(v: Vec3) -> Vector {
    Vector::new(v.x, v.y, v.z)
}
fn fv(v: Vector) -> Vec3 {
    Vec3::new(v.x, v.y, v.z)
}
fn tq(q: Quat) -> Rotation {
    Rotation::from_xyzw(q.x, q.y, q.z, q.w).normalize()
}
fn fq(q: Rotation) -> Quat {
    Quat::new(q.x, q.y, q.z, q.w)
}
fn pose(p: Vec3, q: Quat) -> Pose {
    Pose::from_parts(tv(p), tq(q))
}

fn hash_f(h: u64, f: f32) -> u64 {
    (h ^ f.to_bits() as u64).wrapping_mul(1099511628211)
}
fn hash_u(h: u64, v: u64) -> u64 {
    (h ^ v).wrapping_mul(1099511628211)
}
const HASH_SEED: u64 = 1469598103934665603;

fn go_of(c: &Collider) -> ObjectId {
    (c.user_data & 0xFFFF_FFFF) as ObjectId
}
fn collider_id_of(c: &Collider) -> ObjectId {
    ((c.user_data >> 32) & 0xFFFF_FFFF) as ObjectId
}
fn is_character_shape(c: &Collider) -> bool {
    c.user_data & CHARACTER_SHAPE != 0
}
/// The sensor capsule of a character is solid for queries; real triggers are not.
fn is_trigger_shape(c: &Collider) -> bool {
    c.is_sensor() && !is_character_shape(c)
}

fn rotation_diff(a: Quat, b: Quat) -> f32 {
    (a.x * b.x + a.y * b.y + a.z * b.z + a.w * b.w).abs()
}

/// Frame at `world_point` / `world_rot` expressed in the frame of a body at `body_pos` / `body_rot`.
fn frame_in(body_pos: Vec3, body_rot: Quat, world_point: Vec3, world_rot: Quat) -> Pose {
    let inv = body_rot.inverse();
    pose(inv.rotate(world_point - body_pos), (inv * world_rot).normalized())
}

/// Rotation taking +X (the free axis of a Rapier revolute joint frame) onto `axis`.
fn rotation_from_x(axis: Vec3) -> Quat {
    let x = Vec3::new(1.0, 0.0, 0.0);
    let d = dot(x, axis);
    if d > 0.99999 {
        return Quat::IDENTITY;
    }
    if d < -0.99999 {
        return Quat::angle_axis(180.0, Vec3::new(0.0, 1.0, 0.0));
    }
    let c = cross(x, axis);
    Quat::new(c.x, c.y, c.z, 1.0 + d).normalized()
}

/// Shape of one collider component.
enum ColShape {
    Box(Vec3),
    Sphere(f32),
    Capsule(f32, f32),
    Mesh(String, bool),
}

fn collider_of(scene: &Scene, cid: ObjectId) -> Option<(ColliderBase, ColShape)> {
    if let Some(b) = scene.get_as::<BoxCollider>(cid) {
        return Some((b.base.clone(), ColShape::Box(b.size)));
    }
    if let Some(s) = scene.get_as::<SphereCollider>(cid) {
        return Some((s.base.clone(), ColShape::Sphere(s.radius)));
    }
    if let Some(c) = scene.get_as::<CapsuleCollider>(cid) {
        return Some((c.base.clone(), ColShape::Capsule(c.radius, c.height)));
    }
    if let Some(m) = scene.get_as::<MeshCollider>(cid) {
        return Some((m.base.clone(), ColShape::Mesh(m.mesh.clone(), m.convex)));
    }
    None
}

fn enabled(scene: &Scene, cid: ObjectId) -> bool {
    scene.component(cid).is_some_and(|e| e.enabled)
}

// ---- signatures: anything that requires rebuilding a body ------------------------------------------

/// Mutable access to these columns can change the body, character or joint configuration.
fn physics_versions(scene: &Scene) -> [u64; 10] {
    [
        scene.component_type_version::<BoxCollider>(),
        scene.component_type_version::<SphereCollider>(),
        scene.component_type_version::<CapsuleCollider>(),
        scene.component_type_version::<MeshCollider>(),
        scene.component_type_version::<Terrain>(),
        scene.component_type_version::<Rigidbody>(),
        scene.component_type_version::<CharacterController>(),
        scene.component_type_version::<FixedJoint>(),
        scene.component_type_version::<HingeJoint>(),
        scene.component_type_version::<SpringJoint>(),
    ]
}

/// Everything a body is built from except world scale (borrows components directly — no String clones).
fn body_signature(scene: &Scene, go: ObjectId) -> u64 {
    let Some(obj) = scene.get(go) else { return 0 };
    let mut h = hash_u(HASH_SEED, obj.layer as u32 as u64);
    let hash_col_base = |mut h: u64, cid: ObjectId, base: &ColliderBase| -> u64 {
        h = hash_u(h, cid as u64);
        h = hash_u(h, enabled(scene, cid) as u64);
        for f in [base.center.x, base.center.y, base.center.z] {
            h = hash_f(h, f);
        }
        h = hash_f(h, if base.is_trigger { 1.0 } else { 0.0 });
        h = hash_f(h, base.friction);
        hash_f(h, base.bounciness)
    };
    for &cid in obj.components() {
        let Some(entry) = scene.component(cid) else { continue };
        let data = &entry.data;
        if let Some(t) = data.downcast_ref::<Terrain>() {
            h = hash_u(h, cid as u64);
            h = hash_u(h, t.revision as u64);
            h = hash_u(h, entry.enabled as u64);
            for f in [t.size.x, t.size.y, t.size.z] {
                h = hash_f(h, f);
            }
        } else if let Some(rb) = data.downcast_ref::<Rigidbody>() {
            h = hash_u(h, cid as u64);
            h = hash_u(h, entry.enabled as u64);
            h = hash_f(h, rb.mass);
            for b in [rb.is_kinematic, rb.freeze_rotation, rb.continuous] {
                h = hash_f(h, if b { 1.0 } else { 0.0 });
            }
            for i in 0..3 {
                h = hash_f(h, if rb.freeze_position[i] { 1.0 } else { 0.0 });
                h = hash_f(h, if rb.freeze_rotation_axis[i] { 1.0 } else { 0.0 });
            }
        } else if let Some(b) = data.downcast_ref::<BoxCollider>() {
            h = hash_col_base(h, cid, &b.base);
            for f in [b.size.x, b.size.y, b.size.z] {
                h = hash_f(h, f);
            }
        } else if let Some(s) = data.downcast_ref::<SphereCollider>() {
            h = hash_col_base(h, cid, &s.base);
            h = hash_f(h, s.radius);
        } else if let Some(c) = data.downcast_ref::<CapsuleCollider>() {
            h = hash_col_base(h, cid, &c.base);
            h = hash_f(h, c.radius);
            h = hash_f(h, c.height);
        } else if let Some(m) = data.downcast_ref::<MeshCollider>() {
            h = hash_col_base(h, cid, &m.base);
            for b in m.mesh.bytes() {
                h = hash_u(h, b as u64);
            }
            h = hash_f(h, if m.convex { 1.0 } else { 0.0 });
        }
    }
    h
}

fn character_signature(scene: &Scene, go: ObjectId, cid: ObjectId, cc: &CharacterController) -> u64 {
    let mut h = hash_u(HASH_SEED, cid as u64);
    h = hash_u(h, scene.get(go).map_or(0, |o| o.layer as u32 as u64));
    for f in
        [cc.height, cc.radius, cc.center.x, cc.center.y, cc.center.z, cc.slope_limit, cc.step_offset, cc.skin_width]
    {
        h = hash_f(h, f);
    }
    h
}

enum JointKind {
    Fixed,
    Hinge(HingeJoint),
    Spring(SpringJoint),
}

fn joint_of(scene: &Scene, cid: ObjectId) -> Option<(JointBase, JointKind)> {
    if let Some(j) = scene.get_as::<FixedJoint>(cid) {
        return Some((j.base.clone(), JointKind::Fixed));
    }
    if let Some(j) = scene.get_as::<HingeJoint>(cid) {
        return Some((j.base.clone(), JointKind::Hinge(j.clone())));
    }
    if let Some(j) = scene.get_as::<SpringJoint>(cid) {
        return Some((j.base.clone(), JointKind::Spring(j.clone())));
    }
    None
}

fn joint_signature(scene: &Scene, cid: ObjectId) -> u64 {
    let mut h = hash_u(HASH_SEED, cid as u64);
    let Some((base, kind)) = joint_of(scene, cid) else { return h };
    h = hash_u(h, base.connected_body as u64);
    for f in [base.anchor.x, base.anchor.y, base.anchor.z, if base.enable_collision { 1.0 } else { 0.0 }] {
        h = hash_f(h, f);
    }
    match kind {
        JointKind::Fixed => {}
        JointKind::Hinge(j) => {
            let limits = if j.use_limits { 1.0 } else { 0.0 };
            for f in [j.axis.x, j.axis.y, j.axis.z, limits, j.min_angle, j.max_angle] {
                h = hash_f(h, f);
            }
        }
        JointKind::Spring(j) => {
            for f in [j.frequency, j.damping, j.min_distance, j.max_distance] {
                h = hash_f(h, f);
            }
        }
    }
    h
}

// ---- simulation state ---------------------------------------------------------------------------------

struct BodyInfo {
    handle: RigidBodyHandle,
    dynamic: bool,
    kinematic: bool,
    sensor: bool,
    layer: i32,
    last_pos: Vec3,
    last_rot: Quat,
    signature: u64,
    /// World scale the shapes were built with.
    scale: Vec3,
    /// Cached rigidbody parameters to detect inspector / script changes.
    drag: f32,
    angular_drag: f32,
    use_gravity: bool,
    /// The object's Rigidbody component (dynamic bodies), refreshed by `sync_bodies`.
    rigidbody: Option<ObjectId>,
    /// Transform version at the last step: bodies whose transform did not move are skipped.
    seen_version: u32,
    /// Linear velocity before the current step (dynamic bodies): an impact's relative velocity is the approach speed.
    velocity_before: Vec3,
    colliders: Vec<ColliderHandle>,
}

struct CharInfo {
    /// Kinematic body with a sensor capsule: overlap events + queries.
    body: RigidBodyHandle,
    collider: ColliderHandle,
    /// Cached capsule shape reused across `move_character` calls without heap allocation.
    shape: SharedShape,
    /// Capsule centre.
    pos: Vec3,
    /// Capsule centre relative to the transform origin.
    center: Vec3,
    signature: u64,
    radius: f32,
    half_cyl: f32,
    step_offset: f32,
    slope_limit: f32,
    layer: i32,
    last_velocity: Vec3,
    grounded: bool,
}

struct JointInfo {
    handle: ImpulseJointHandle,
    a: ObjectId,
    b: ObjectId,
    signature: u64,
}

/// Reference count across compound shapes and Stay suppression for this step.
struct ActivePair {
    count: i32,
    reported: bool,
}

struct ContactRecord {
    added: bool,
    sensor: bool,
    a: ObjectId,
    b: ObjectId,
    collider_a: ObjectId,
    collider_b: ObjectId,
    body_a: Option<RigidBodyHandle>,
    body_b: Option<RigidBodyHandle>,
    normal: Vec3,
    point: Vec3,
}

const COLLECTOR_SHARDS: usize = 16;
static NEXT_THREAD_SLOT: AtomicUsize = AtomicUsize::new(0);
thread_local! {
    static THREAD_SLOT: usize = NEXT_THREAD_SLOT.fetch_add(1, Ordering::Relaxed) & (COLLECTOR_SHARDS - 1);
}

/// Sharded collision event collector: each worker thread appends into its own shard, avoiding single-mutex contention
/// during parallel narrow-phase.
struct Collector([Mutex<Vec<ContactRecord>>; COLLECTOR_SHARDS]);

impl Default for Collector {
    fn default() -> Self {
        Self(std::array::from_fn(|_| Mutex::new(Vec::new())))
    }
}

impl Collector {
    fn drain_all(self) -> impl Iterator<Item = ContactRecord> {
        self.0.into_iter().flat_map(|m| m.into_inner().unwrap_or_else(|e| e.into_inner()))
    }
}

impl EventHandler for Collector {
    fn handle_collision_event(
        &self,
        _bodies: &RigidBodySet,
        colliders: &ColliderSet,
        event: CollisionEvent,
        pair: Option<&ContactPair>,
    ) {
        let (h1, h2, flags, added) = match event {
            CollisionEvent::Started(a, b, f) => (a, b, f, true),
            CollisionEvent::Stopped(a, b, f) => (a, b, f, false),
        };
        if flags.contains(CollisionEventFlags::REMOVED) {
            return; // removed colliders: their pairs are dropped with the body
        }
        let (Some(c1), Some(c2)) = (colliders.get(h1), colliders.get(h2)) else { return };
        let mut rec = ContactRecord {
            added,
            sensor: flags.contains(CollisionEventFlags::SENSOR),
            a: go_of(c1),
            b: go_of(c2),
            collider_a: collider_id_of(c1),
            collider_b: collider_id_of(c2),
            body_a: c1.parent(),
            body_b: c2.parent(),
            normal: Vec3::ZERO,
            point: Vec3::ZERO,
        };
        if rec.sensor {
            // A trigger reports what enters it: solid shapes and character capsules. Characters alone (against
            // solids or each other) and trigger/trigger pairs raise nothing.
            match (is_trigger_shape(c1), is_trigger_shape(c2)) {
                (true, false) => {}
                (false, true) => {
                    std::mem::swap(&mut rec.a, &mut rec.b);
                    std::mem::swap(&mut rec.collider_a, &mut rec.collider_b);
                    std::mem::swap(&mut rec.body_a, &mut rec.body_b);
                }
                _ => return,
            }
        } else if added && let Some(m) = pair.and_then(|p| p.manifolds().first()) {
            rec.normal = fv(m.data.normal);
            if let Some(pt) = m.points.first() {
                rec.point = fv(c1.position().transform_point(pt.local_p1));
            }
        }
        let slot = THREAD_SLOT.with(|&s| s);
        self.0[slot].lock().unwrap_or_else(|e| e.into_inner()).push(rec);
    }

    fn handle_contact_force_event(&self, _: Real, _: &RigidBodySet, _: &ColliderSet, _: &ContactPair, _: Real) {}

    fn handle_soft_body_tear_event(&self, _: &SoftBodySet, _: &SoftBodyTearEvent) {}
}

type MeshShapeKey = (usize, bool, [u32; 3], [u32; 3]);

struct Sim {
    w: RapierWorld,
    /// Static anchor for joints without a connected body.
    ground: RigidBodyHandle,
    bodies: HashMap<ObjectId, BodyInfo>,
    characters: HashMap<ObjectId, CharInfo>,
    /// Keyed by joint component id.
    joints: HashMap<ObjectId, JointInfo>,
    structure_version: u64,
    property_versions: [u64; 10],
    change_stamp: u64,
    /// Linear/angular velocity of bodies being rebuilt.
    carried: HashMap<ObjectId, (Vec3, Vec3)>,
    active_pairs: FastMap<(ObjectId, ObjectId, bool), ActivePair>,
    /// Cache of built TriMesh / convex_hull SharedShapes keyed by live Mesh Arc pointer + quantized scale/offset.
    mesh_shape_cache: FastMap<MeshShapeKey, (Weak<Mesh>, SharedShape)>,
    /// Scratch buffer reused across `move_character` calls.
    char_collisions: Vec<CharacterCollision>,
    /// User forces were added since the last step (Rapier keeps them until reset; Box3D clears them per step).
    forces: bool,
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

fn groups(matrix: &CollisionMatrix, layer: i32) -> InteractionGroups {
    let l = (layer & 31) as usize;
    InteractionGroups::new(
        Group::from_bits_retain(1 << l),
        Group::from_bits_retain(matrix[l]),
        InteractionTestMode::And,
    )
}

/// Collision types of a trigger: it also sees kinematic and static bodies (characters walk into static zones).
fn sensor_types() -> ActiveCollisionTypes {
    ActiveCollisionTypes::default() | ActiveCollisionTypes::KINEMATIC_FIXED | ActiveCollisionTypes::KINEMATIC_KINEMATIC
}

/// Static triangle mesh of `mesh` scaled per axis (out-of-range triangles are skipped).
fn trimesh(mesh: &Mesh, scale: Vec3) -> Option<SharedShape> {
    let verts: Vec<Vector> = mesh.vertices.iter().map(|v| tv(v.position.mul_elem(scale))).collect();
    let n = verts.len() as u32;
    let idx: Vec<[u32; 3]> =
        mesh.indices.as_chunks::<3>().0.iter().filter(|t| t.iter().all(|&i| i < n)).copied().collect();
    if idx.is_empty() {
        return None;
    }
    let flags = TriMeshFlags::MERGE_DUPLICATE_VERTICES | TriMeshFlags::DELETE_DEGENERATE_TRIANGLES;
    SharedShape::trimesh_with_flags(verts, idx, flags).ok()
}

/// Awake bodies from which a step runs its parallel parts on the worker pool. Below, handing work to other threads
/// costs more than it saves (piles of boxes and spheres: 300 awake bodies break even, 500 step 20 % faster).
#[cfg(not(target_os = "emscripten"))]
const PARALLEL_BODIES: usize = 256;

/// Worker threads for large steps, shared by every world: half the cores, at most 4 (like the C++ engine's Box3D
/// workers). `None` when that is a single thread.
#[cfg(not(target_os = "emscripten"))]
fn worker_pool() -> Option<Arc<ThreadPool>> {
    static POOL: OnceLock<Option<Arc<ThreadPool>>> = OnceLock::new();
    POOL.get_or_init(|| {
        let n = (std::thread::available_parallelism().map_or(1, |n| n.get()) / 2).min(4);
        let pool = ThreadPoolBuilder::new().num_threads(n).thread_name(|i| format!("physics-{i}"));
        if n >= 2 { pool.build().ok().map(Arc::new) } else { None }
    })
    .clone()
}

#[cfg(not(target_os = "emscripten"))]
thread_local! {
    /// A pool made of the stepping thread alone: small steps run their parallel parts right there (without a pool
    /// of its own a step would hand them to rayon's global pool). The thread stays this pool's worker, so rayon work
    /// started on it later runs there too. `None` on a thread that is already a rayon worker: steps then run in
    /// that thread's pool.
    static LOCAL_POOL: Option<Arc<ThreadPool>> =
        ThreadPoolBuilder::new().num_threads(1).use_current_thread().build().ok().map(Arc::new);
}

impl Sim {
    fn new(gravity: Vec3, tuning: crate::PhysicsTuning) -> Self {
        let mut w = RapierWorld::new();
        w.gravity = tv(gravity);
        let ground = w.insert_body(RigidBodyBuilder::fixed());
        Self {
            w,
            ground,
            bodies: HashMap::new(),
            characters: HashMap::new(),
            joints: HashMap::new(),
            structure_version: u64::MAX,
            property_versions: [0; 10],
            change_stamp: 0,
            carried: HashMap::new(),
            active_pairs: FastMap::default(),
            mesh_shape_cache: FastMap::default(),
            char_collisions: Vec::new(),
            forces: false,
            tuning,
        }
    }

    fn drop_pairs_of(&mut self, go: ObjectId) {
        self.active_pairs.retain(|k, _| k.0 != go && k.1 != go);
    }

    fn remove_bodies_batch(&mut self, removed: &HashSet<ObjectId>) {
        if removed.is_empty() {
            return;
        }
        for &go in removed {
            if let Some(info) = self.bodies.remove(&go) {
                self.w.remove_body(info.handle);
            }
        }
        let w = &mut self.w;
        self.joints.retain(|_, j| {
            let keep = !removed.contains(&j.a) && !removed.contains(&j.b);
            if !keep {
                w.remove_impulse_joint(j.handle);
            }
            keep
        });
        self.active_pairs.retain(|k, _| !removed.contains(&k.0) && !removed.contains(&k.1));
    }

    /// True if `go` currently has any 3D physics component or is already tracked by this simulation.
    fn touches_physics(&self, scene: &Scene, go: ObjectId) -> bool {
        if self.bodies.contains_key(&go) || self.characters.contains_key(&go) {
            return true;
        }
        let Some(obj) = scene.get(go) else { return false };
        for &cid in obj.components() {
            if self.joints.contains_key(&cid) {
                return true;
            }
            if let Some(e) = scene.component(cid) {
                let d = &e.data;
                if d.is::<BoxCollider>()
                    || d.is::<SphereCollider>()
                    || d.is::<CapsuleCollider>()
                    || d.is::<MeshCollider>()
                    || d.is::<Terrain>()
                    || d.is::<Rigidbody>()
                    || d.is::<CharacterController>()
                    || d.is::<FixedJoint>()
                    || d.is::<HingeJoint>()
                    || d.is::<SpringJoint>()
                {
                    return true;
                }
            }
        }
        false
    }

    /// True if `root` or any descendant touches 3D physics (short-circuits immediately on non-physics leaves).
    fn subtree_touches_physics(&self, scene: &Scene, root: ObjectId) -> bool {
        if self.touches_physics(scene, root) {
            return true;
        }
        let Some(obj) = scene.get(root) else { return false };
        if obj.children().is_empty() {
            return false;
        }
        let mut stack: Vec<ObjectId> = obj.children().to_vec();
        while let Some(cur) = stack.pop() {
            if self.touches_physics(scene, cur) {
                return true;
            }
            if let Some(g) = scene.get(cur) {
                stack.extend_from_slice(g.children());
            }
        }
        false
    }

    /// Returns whether any tracked structural/activation change since `self.change_stamp` affects 3D physics.
    fn needs_sync(&mut self, scene: &Scene) -> bool {
        let Some(struct_changes) = scene.changes_since::<StructureChange>(self.change_stamp) else {
            return true;
        };
        let Some(sub_changes) = scene.changes_since::<SubtreeChange>(self.change_stamp) else {
            return true;
        };
        for &(_, go) in struct_changes {
            if go == 0 || self.touches_physics(scene, go) {
                return true;
            }
        }
        for &(_, go) in sub_changes {
            if go == 0 || self.subtree_touches_physics(scene, go) {
                return true;
            }
        }
        false
    }

    /// The shape(s) of one collider. `moving`: mesh colliders become convex hulls.
    #[allow(clippy::too_many_arguments)]
    fn collider_shape(
        &mut self,
        db: &mut AssetDatabase,
        scene: &Scene,
        go: ObjectId,
        shape: &ColShape,
        center: Vec3,
        scale: Vec3,
        moving: bool,
    ) -> Option<(SharedShape, Vec3)> {
        let a = Vec3::new(scale.x.abs(), scale.y.abs(), scale.z.abs());
        let off = center.mul_elem(scale);
        match shape {
            ColShape::Box(size) => {
                let h = |s: f32, k: f32| ((s * k).abs() * 0.5).max(0.005);
                Some((SharedShape::cuboid(h(size.x, a.x), h(size.y, a.y), h(size.z, a.z)), off))
            }
            ColShape::Sphere(r) => Some((SharedShape::ball((r.abs() * a.x.max(a.y).max(a.z)).max(0.005)), off)),
            ColShape::Capsule(r, height) => {
                let r = (r.abs() * a.x.max(a.z)).max(0.005);
                let half = (height.abs() * a.y * 0.5 - r).max(0.005);
                Some((SharedShape::capsule_y(half, r), off))
            }
            ColShape::Mesh(r, convex) => {
                let mesh_ref = if r.is_empty() {
                    scene.get_component::<MeshRenderer>(go).map(|mr| mr.mesh.as_str()).unwrap_or("")
                } else {
                    r.as_str()
                };
                let mesh = db.load_mesh(mesh_ref).filter(|m| !m.vertices.is_empty() && m.indices.len() >= 3)?;
                let is_convex = *convex || moving;
                let qf = |v: f32| (v * 1e4).round() as i32 as u32;
                let s_vec = if is_convex { a } else { Vec3::new(a.x.max(1e-3), a.y.max(1e-3), a.z.max(1e-3)) };
                let o_vec = if is_convex { off } else { Vec3::ZERO };
                let key: MeshShapeKey = (
                    Arc::as_ptr(&mesh) as usize,
                    is_convex,
                    [qf(s_vec.x), qf(s_vec.y), qf(s_vec.z)],
                    [qf(o_vec.x), qf(o_vec.y), qf(o_vec.z)],
                );
                if let Some((weak, cached)) = self.mesh_shape_cache.get(&key)
                    && weak.strong_count() > 0
                    && Weak::as_ptr(weak) == Arc::as_ptr(&mesh)
                {
                    return Some((cached.clone(), Vec3::ZERO));
                }
                let built = if is_convex {
                    let pts: Vec<Vector> = mesh.vertices.iter().map(|v| tv(v.position.mul_elem(a) + off)).collect();
                    let hull = SharedShape::convex_hull(&pts);
                    if hull.is_none() {
                        log_warn!("physics: could not build a convex hull for a mesh collider (degenerate geometry)");
                    }
                    hull?
                } else {
                    let shape = trimesh(&mesh, s_vec);
                    if shape.is_none() {
                        log_warn!("physics: could not build a triangle mesh collider");
                    }
                    shape?
                };
                if self.mesh_shape_cache.len() >= 512 {
                    self.mesh_shape_cache.retain(|_, (w, _)| w.strong_count() > 0);
                }
                self.mesh_shape_cache.insert(key, (Arc::downgrade(&mesh), built.clone()));
                Some((built, Vec3::ZERO))
            }
        }
    }

    fn create_body(&mut self, db: &mut AssetDatabase, scene: &mut Scene, matrix: &CollisionMatrix, go: ObjectId) {
        let rb = scene
            .find_component::<Rigidbody>(go)
            .filter(|&id| enabled(scene, id))
            .and_then(|id| scene.get_as::<Rigidbody>(id))
            .cloned();
        let Some(obj) = scene.get(go) else { return };
        let layer = obj.layer;
        let mut colliders = Vec::new();
        let mut terrain = None;
        for &cid in obj.components() {
            if !enabled(scene, cid) {
                continue;
            }
            if let Some(c) = collider_of(scene, cid) {
                colliders.push((cid, c));
            } else if terrain.is_none() && scene.get_as::<Terrain>(cid).is_some() {
                terrain = Some(cid);
            }
        }
        if colliders.is_empty() && terrain.is_none() {
            return;
        }
        let dynamic = rb.as_ref().is_some_and(|r| !r.is_kinematic);
        let kinematic = rb.as_ref().is_some_and(|r| r.is_kinematic);
        let moving = dynamic || kinematic;
        if moving {
            terrain = None; // terrain meshes are static geometry
        }
        let scale = scene.lossy_scale(go);
        let pos = scene.position(go);
        let rot = scene.rotation(go);

        let mut bd = if dynamic {
            RigidBodyBuilder::dynamic()
        } else if kinematic {
            RigidBodyBuilder::kinematic_position_based()
        } else {
            RigidBodyBuilder::fixed()
        }
        .pose(pose(pos, rot))
        .user_data(go as u128);
        if dynamic && let Some(rb) = &rb {
            let mut locks = LockedAxes::empty();
            let pairs = [
                (rb.freeze_position[0], LockedAxes::TRANSLATION_LOCKED_X),
                (rb.freeze_position[1], LockedAxes::TRANSLATION_LOCKED_Y),
                (rb.freeze_position[2], LockedAxes::TRANSLATION_LOCKED_Z),
                (rb.freeze_rotation || rb.freeze_rotation_axis[0], LockedAxes::ROTATION_LOCKED_X),
                (rb.freeze_rotation || rb.freeze_rotation_axis[1], LockedAxes::ROTATION_LOCKED_Y),
                (rb.freeze_rotation || rb.freeze_rotation_axis[2], LockedAxes::ROTATION_LOCKED_Z),
            ];
            for (on, bit) in pairs {
                if on {
                    locks |= bit;
                }
            }
            bd = bd
                .linear_damping(rb.drag)
                .angular_damping(rb.angular_drag)
                .gravity_scale(if rb.use_gravity { 1.0 } else { 0.0 })
                .ccd_enabled(rb.continuous)
                .locked_axes(locks);
        }
        let handle = self.w.insert_body(bd);
        if dynamic {
            apply_sleep_threshold(&mut self.w.bodies[handle], self.tuning.sleep_threshold);
        }

        let any_solid = terrain.is_some() || colliders.iter().any(|(_, (b, _))| !b.is_trigger);
        let mut info = BodyInfo {
            handle,
            dynamic,
            kinematic,
            sensor: !any_solid,
            layer,
            last_pos: pos,
            last_rot: rot,
            signature: body_signature(scene, go),
            scale,
            drag: rb.as_ref().map_or(-1.0, |r| r.drag),
            angular_drag: rb.as_ref().map_or(-1.0, |r| r.angular_drag),
            use_gravity: rb.as_ref().is_none_or(|r| r.use_gravity),
            rigidbody: None,
            seen_version: u32::MAX,
            velocity_before: Vec3::ZERO,
            colliders: Vec::new(),
        };
        let mut densities = Vec::new();
        for (cid, (base, shape)) in &colliders {
            let Some((shape, off)) = self.collider_shape(db, scene, go, shape, base.center, scale, moving) else {
                continue;
            };
            // Mass comes from the shapes; sensors only contribute when the body has nothing else.
            let density = if base.is_trigger && any_solid { 0.0 } else { 1.0 };
            let friction =
                if (base.friction - 0.5).abs() < 1e-6 { self.tuning.default_friction } else { base.friction };
            let restitution =
                if base.bounciness.abs() < 1e-6 { self.tuning.default_restitution } else { base.bounciness };
            let mut cb = ColliderBuilder::new(shape)
                .translation(tv(off))
                .sensor(base.is_trigger)
                .friction(friction)
                .restitution(restitution)
                .restitution_combine_rule(CoefficientCombineRule::Max)
                .density(density)
                .collision_groups(groups(matrix, layer))
                .active_events(ActiveEvents::COLLISION_EVENTS)
                .user_data(go as u128 | ((*cid as u128) << 32));
            if base.is_trigger {
                cb = cb.active_collision_types(sensor_types());
            }
            let ch = self.w.insert_collider(cb, Some(handle));
            info.colliders.push(ch);
            densities.push(density);
        }
        if let Some(tid) = terrain {
            let s = Vec3::new(
                if scale.x == 0.0 { 1.0 } else { scale.x },
                if scale.y == 0.0 { 1.0 } else { scale.y },
                if scale.z == 0.0 { 1.0 } else { scale.z },
            );
            if let Some(t) = scene.get_as_mut::<Terrain>(tid) {
                let mesh = db.terrain_mesh(tid, t);
                if let Some(shape) = trimesh(&mesh, s) {
                    let cb = ColliderBuilder::new(shape)
                        .friction(0.6)
                        .collision_groups(groups(matrix, layer))
                        .active_events(ActiveEvents::COLLISION_EVENTS)
                        .user_data(go as u128);
                    info.colliders.push(self.w.insert_collider(cb, Some(handle)));
                    densities.push(1.0);
                }
            }
        }
        if info.colliders.is_empty() {
            self.w.remove_body(handle);
            return;
        }
        if dynamic && let Some(rb) = &rb {
            // The rigidbody mass wins over the density-derived one; the inertia scales with the densities.
            let want = rb.mass.max(0.001);
            let body = &mut self.w.bodies[handle];
            body.recompute_mass_properties_from_colliders(&self.w.colliders);
            let mass = body.mass();
            if mass > 1e-6 {
                let k = want / mass;
                for (&ch, &d) in info.colliders.iter().zip(&densities) {
                    self.w.colliders[ch].set_density(d * k);
                }
                self.w.bodies[handle].recompute_mass_properties_from_colliders(&self.w.colliders);
            }
        }
        self.bodies.insert(go, info);
    }

    fn remove_character(&mut self, go: ObjectId) {
        let Some(ci) = self.characters.remove(&go) else { return };
        self.drop_pairs_of(go);
        self.w.remove_body(ci.body);
    }

    fn create_character(&mut self, scene: &Scene, matrix: &CollisionMatrix, go: ObjectId, cid: ObjectId) {
        let Some(cc) = scene.get_as::<CharacterController>(cid).cloned() else { return };
        let scale = scene.lossy_scale(go);
        let (sy, sxz) = (scale.y.abs(), scale.x.abs().max(scale.z.abs()));
        let radius = (cc.radius * sxz).max(0.02);
        let center = cc.center.mul_elem(scale);
        let layer = scene.get(go).map_or(0, |o| o.layer);
        let pos = scene.position(go) + scene.rotation(go).rotate(center);
        let half_cyl = (cc.height * sy * 0.5 - radius).max(0.01);
        // A fixed body that move_character teleports: a kinematic one would keep the velocity of its last move, and
        // Rapier's controller takes over the velocity of any kinematic body it touches (moving platforms), so two
        // characters in contact would carry each other along. A fixed one blocks the others like a wall.
        let body = self.w.insert_body(RigidBodyBuilder::fixed().translation(tv(pos)).user_data(go as u128));
        // A sensor capsule: it reports overlaps with trigger zones (static ones too: fixed-fixed) and is found by
        // queries, without pushing bodies.
        let shape = SharedShape::capsule_y(half_cyl, radius);
        let collider = self.w.insert_collider(
            ColliderBuilder::new(shape.clone())
                .sensor(true)
                .density(0.0)
                .collision_groups(groups(matrix, layer))
                .active_events(ActiveEvents::COLLISION_EVENTS)
                .active_collision_types(sensor_types() | ActiveCollisionTypes::FIXED_FIXED)
                .user_data(go as u128 | CHARACTER_SHAPE),
            Some(body),
        );
        self.characters.insert(
            go,
            CharInfo {
                body,
                collider,
                shape,
                pos,
                center,
                signature: character_signature(scene, go, cid, &cc),
                radius,
                half_cyl,
                step_offset: cc.step_offset * sy,
                slope_limit: cc.slope_limit.clamp(0.0, 89.0),
                layer,
                last_velocity: Vec3::ZERO,
                grounded: false,
            },
        );
    }

    fn create_joint(&mut self, scene: &Scene, go: ObjectId, cid: ObjectId) {
        let Some(ia) = self.bodies.get(&go) else { return };
        let Some((base, kind)) = joint_of(scene, cid) else { return };
        let body_a = ia.handle;
        let mut body_b = self.ground; // fixed to the world when nothing is connected
        let mut other = 0;
        let (mut pos_b, mut rot_b) = (Vec3::ZERO, Quat::IDENTITY);
        if base.connected_body != 0 {
            let Some(ib) = self.bodies.get(&base.connected_body) else { return };
            if !scene.is_alive(base.connected_body) {
                return;
            }
            body_b = ib.handle;
            other = base.connected_body;
            pos_b = scene.position(other);
            rot_b = scene.rotation(other);
        }
        let pos_a = scene.position(go);
        let rot_a = scene.rotation(go);
        let world_anchor = scene.local_to_world(go).transform_point(base.anchor);
        let frames = |world_rot: Quat| {
            (frame_in(pos_a, rot_a, world_anchor, world_rot), frame_in(pos_b, rot_b, world_anchor, world_rot))
        };

        let joint = match kind {
            JointKind::Fixed => {
                let (fa, fb) = frames(rot_a);
                GenericJointBuilder::new(JointAxesMask::LOCKED_FIXED_AXES).local_frame1(fa).local_frame2(fb)
            }
            JointKind::Hinge(hj) => {
                let mut axis = rot_a.rotate(hj.axis).normalize();
                if axis.length() < 1e-4 {
                    axis = Vec3::new(0.0, 1.0, 0.0);
                }
                let (fa, fb) = frames(rotation_from_x(axis));
                let mut b =
                    GenericJointBuilder::new(JointAxesMask::LOCKED_REVOLUTE_AXES).local_frame1(fa).local_frame2(fb);
                if hj.use_limits {
                    let lo = hj.min_angle.clamp(-178.0, 0.0) * DEG2RAD;
                    let hi = hj.max_angle.clamp(0.0, 178.0) * DEG2RAD;
                    b = b.limits(JointAxis::AngX, [lo, hi]);
                }
                b
            }
            JointKind::Spring(sj) => {
                // The two ends attach at the anchor on A and at B's origin (or the anchor's world point).
                let p2 = if other != 0 { pos_b } else { world_anchor };
                let rest = (world_anchor - p2).length().max(0.01);
                let lo = if sj.min_distance > 0.0 { sj.min_distance } else { rest };
                let hi = (if sj.max_distance > 0.0 { sj.max_distance } else { rest }).max(lo);
                let mut b = GenericJointBuilder::new(JointAxesMask::empty())
                    .coupled_axes(JointAxesMask::LIN_AXES)
                    .local_frame1(frame_in(pos_a, rot_a, world_anchor, rot_a))
                    .local_frame2(frame_in(pos_b, rot_b, p2, rot_b));
                if sj.frequency > 0.0 {
                    let omega = 2.0 * std::f32::consts::PI * sj.frequency;
                    b = b
                        .motor_position(JointAxis::LinX, rest, omega * omega, 2.0 * sj.damping * omega)
                        .motor_model(JointAxis::LinX, MotorModel::AccelerationBased)
                        .limits(JointAxis::LinX, [lo, hi]);
                } else if hi > lo + 1e-4 {
                    b = b.limits(JointAxis::LinX, [lo, hi]); // a rope: free between the limits
                } else {
                    b = b.limits(JointAxis::LinX, [rest, rest]); // a rigid rod of the rest length
                }
                b
            }
        }
        .contacts_enabled(base.enable_collision)
        .build();
        let handle = self.w.impulse_joints.insert(body_a, body_b, joint, true);
        self.joints.insert(cid, JointInfo { handle, a: go, b: other, signature: joint_signature(scene, cid) });
    }

    fn sync_bodies(&mut self, db: &mut AssetDatabase, scene: &mut Scene, matrix: &CollisionMatrix) {
        // Remove bodies of destroyed objects or whose collider setup changed (batched so joints/active_pairs scan once).
        let remove: HashSet<ObjectId> = self
            .bodies
            .iter()
            .filter(|(go, info)| {
                !scene.is_alive(**go)
                    || !scene.active_in_hierarchy(**go)
                    || body_signature(scene, **go) != info.signature
                    || {
                        let (a, b) = (info.scale, scene.lossy_scale(**go));
                        scale_changed(a.x, b.x) || scale_changed(a.y, b.y) || scale_changed(a.z, b.z)
                    }
            })
            .map(|(go, _)| *go)
            .collect();
        for &go in &remove {
            // A rebuilt body (mass/collider edited at runtime) keeps its motion.
            let info = &self.bodies[&go];
            if info.dynamic && scene.is_alive(go) && scene.active_in_hierarchy(go) {
                let b = &self.w.bodies[info.handle];
                self.carried.insert(go, (fv(b.linvel()), fv(b.angvel())));
            }
        }
        self.remove_bodies_batch(&remove);
        // Create bodies for new objects: the owners of colliders and terrains, in object order.
        let mut owners: Vec<ObjectId> = scene.view_family(COLLIDER_FAMILY).to_vec();
        owners.extend(scene.view::<Terrain>().iter());
        let mut owners: Vec<ObjectId> = owners.iter().filter_map(|&c| scene.component_owner(c)).collect();
        owners.sort_by_key(|&g| (scene.get(g).map_or(0, |o| o.creation_index()), g));
        owners.dedup();
        for go in owners {
            if !self.bodies.contains_key(&go) && scene.active_in_hierarchy(go) {
                self.create_body(db, scene, matrix, go);
            }
        }

        // Characters.
        let remove: Vec<ObjectId> = self
            .characters
            .iter()
            .filter(|(go, ci)| {
                let cid = scene.is_alive(**go).then(|| scene.find_component::<CharacterController>(**go)).flatten();
                match cid {
                    Some(cid) => {
                        !enabled(scene, cid)
                            || !scene.active_in_hierarchy(**go)
                            || scene
                                .get_as(cid)
                                .is_none_or(|cc| character_signature(scene, **go, cid, cc) != ci.signature)
                    }
                    None => true,
                }
            })
            .map(|(go, _)| *go)
            .collect();
        for go in remove {
            self.remove_character(go);
        }
        let ccs: Vec<ObjectId> = scene.view::<CharacterController>().to_vec();
        for cid in ccs {
            let Some(go) = scene.component_owner(cid) else { continue };
            if !self.characters.contains_key(&go)
                && scene.active_in_hierarchy(go)
                && enabled(scene, cid)
                && scene.find_component::<CharacterController>(go) == Some(cid)
            {
                self.create_character(scene, matrix, go, cid);
            }
        }

        // Joints.
        let remove: Vec<ObjectId> = self
            .joints
            .iter()
            .filter(|(cid, ji)| {
                scene.component(**cid).is_none()
                    || !enabled(scene, **cid)
                    || !self.bodies.contains_key(&ji.a)
                    || (ji.b != 0 && !self.bodies.contains_key(&ji.b))
                    || joint_signature(scene, **cid) != ji.signature
            })
            .map(|(cid, _)| *cid)
            .collect();
        for cid in remove {
            if let Some(ji) = self.joints.remove(&cid) {
                self.w.remove_impulse_joint(ji.handle);
            }
        }
        let joints: Vec<ObjectId> = scene.view_family(JOINT_FAMILY).to_vec();
        for cid in joints {
            let Some(go) = scene.component_owner(cid) else { continue };
            if scene.active_in_hierarchy(go) && enabled(scene, cid) && !self.joints.contains_key(&cid) {
                self.create_joint(scene, go, cid);
            }
        }

        for (go, info) in &mut self.bodies {
            info.rigidbody = if info.dynamic { scene.find_component::<Rigidbody>(*go) } else { None };
        }
    }

    fn apply_filters(&mut self, matrix: &CollisionMatrix) {
        for info in self.bodies.values() {
            for &c in &info.colliders {
                if let Some(c) = self.w.colliders.get_mut(c) {
                    c.set_collision_groups(groups(matrix, info.layer));
                }
            }
        }
        for ci in self.characters.values() {
            if let Some(c) = self.w.colliders.get_mut(ci.collider) {
                c.set_collision_groups(groups(matrix, ci.layer));
            }
        }
    }

    fn is_static(&self, go: ObjectId) -> bool {
        self.bodies.get(&go).is_some_and(|b| !b.dynamic && !b.kinematic)
    }
}

// ---- public API ---------------------------------------------------------------------------------------

/// A closest hit of a query.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Hit {
    pub object: ObjectId,
    pub distance: f32,
    pub point: Vec3,
    pub normal: Vec3,
}

/// Volume swept / tested by shape queries. Capsule end points and the box rotation are relative to the query
/// origin.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum QueryShape {
    Ray,
    Sphere { radius: f32 },
    Box { half_extents: Vec3, rotation: Quat },
    Capsule { p1: Vec3, p2: Vec3, radius: f32 },
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct DebugBody {
    pub go: ObjectId,
    pub dynamic: bool,
    pub kinematic: bool,
    pub sensor: bool,
    pub awake: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct DebugContact {
    pub point: Vec3,
    pub normal: Vec3,
    pub separation: f32,
}

#[derive(Clone, Copy, Debug)]
enum PendingOp {
    Force(Vec3, ForceMode),
    Torque(Vec3, ForceMode),
    Velocity(Vec3),
    AngularVelocity(Vec3),
}

/// The 3D physics world of a playing scene.
pub struct PhysicsWorld {
    sim: Option<Box<Sim>>,
    matrix: CollisionMatrix,
    /// Velocity/force requests for objects whose body does not exist yet (created in the same frame, e.g.
    /// `go.AddComponent<Rigidbody>(); rb.AddForce(...)`): applied right after the next body sync, in order.
    pending: HashMap<ObjectId, Vec<PendingOp>>,
    pub gravity: Vec3,
    tuning: crate::PhysicsTuning,
    stats: crate::PhysicsStats,
    cached_stats: OnceLock<crate::PhysicsStats>,
}

impl Default for PhysicsWorld {
    fn default() -> Self {
        Self::new()
    }
}

/// The query volume as a Rapier shape and its pose at `origin`.
fn query_shape(origin: Vec3, s: &QueryShape) -> (SharedShape, Pose) {
    match *s {
        QueryShape::Ray => (SharedShape::ball(0.001), pose(origin, Quat::IDENTITY)),
        QueryShape::Sphere { radius } => (SharedShape::ball(radius.max(0.001)), pose(origin, Quat::IDENTITY)),
        QueryShape::Box { half_extents: h, rotation } => {
            (SharedShape::cuboid(h.x.max(0.001), h.y.max(0.001), h.z.max(0.001)), pose(origin, rotation))
        }
        QueryShape::Capsule { p1, p2, radius } => {
            let r = radius.max(0.001);
            if (p2 - p1).length() > 1e-5 {
                (SharedShape::capsule(tv(p1), tv(p2), r), pose(origin, Quat::IDENTITY))
            } else {
                // A degenerate capsule is a sphere around its point.
                (SharedShape::ball(r), pose(origin + p1, Quat::IDENTITY))
            }
        }
    }
}

fn layer_pred(mask: i32, triggers: bool) -> impl Fn(ColliderHandle, &Collider) -> bool {
    move |_, c| (c.collision_groups().memberships.bits() & mask as u32) != 0 && (triggers || !is_trigger_shape(c))
}

fn cast_options() -> ShapeCastOptions {
    ShapeCastOptions {
        max_time_of_impact: 1.0,
        target_distance: 0.0,
        stop_at_penetration: true,
        compute_impact_geometry_on_penetration: true,
    }
}

impl PhysicsWorld {
    pub fn new() -> Self {
        Self {
            sim: None,
            matrix: [u32::MAX; 32],
            pending: HashMap::new(),
            gravity: Vec3::new(0.0, -9.81, 0.0),
            tuning: crate::PhysicsTuning::default(),
            stats: crate::PhysicsStats::default(),
            cached_stats: OnceLock::new(),
        }
    }

    pub fn set_tuning(&mut self, tuning: crate::PhysicsTuning) {
        self.tuning = tuning.clamped();
        if let Some(sim) = &mut self.sim {
            let old_f = sim.tuning.default_friction;
            let old_r = sim.tuning.default_restitution;
            let old_s = sim.tuning.sleep_threshold;
            sim.tuning = self.tuning;
            if (old_s - self.tuning.sleep_threshold).abs() > 1e-6 {
                for (_, b) in sim.w.bodies.iter_mut() {
                    if b.is_dynamic() {
                        apply_sleep_threshold(b, self.tuning.sleep_threshold);
                    }
                }
            }
            if (old_f - self.tuning.default_friction).abs() > 1e-6
                || (old_r - self.tuning.default_restitution).abs() > 1e-6
            {
                for (_, c) in sim.w.colliders.iter_mut() {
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

    /// Returns live 3D physics counts and the latest step phase breakdown (also updates `MemTag::Physics`).
    pub fn stats(&self) -> crate::PhysicsStats {
        *self.cached_stats.get_or_init(|| self.count_stats())
    }

    fn count_stats(&self) -> crate::PhysicsStats {
        let mut st = self.stats;
        if let Some(sim) = &self.sim {
            let mut active = 0u32;
            let mut sleeping = 0u32;
            let mut static_b = 0u32;
            for (_, b) in sim.w.bodies.iter() {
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
            st.colliders = sim.w.colliders.len() as u32;
            st.contacts = sim.w.narrow_phase.contact_pairs().filter(|p| p.has_any_active_contact()).count() as u32;
            let est_bytes = (sim.w.bodies.len() * 512 + sim.w.colliders.len() * 256) as u64;
            zengine_core::mem_track::set_live(
                zengine_core::mem_track::MemTag::Physics,
                est_bytes,
                (sim.w.bodies.len() + sim.w.colliders.len()) as u64,
            );
        }
        st
    }

    pub fn set_collision_matrix(&mut self, matrix: &CollisionMatrix) {
        self.matrix = *matrix;
        if let Some(s) = &mut self.sim {
            s.apply_filters(matrix);
        }
    }

    pub fn initialize(&mut self, db: &mut AssetDatabase, scene: &mut Scene) {
        self.shutdown();
        scene.track_changes::<zengine_scene::Transform>();
        scene.track_changes::<StructureChange>();
        scene.track_changes::<SubtreeChange>();
        let mut sim = Box::new(Sim::new(self.gravity, self.tuning));
        sim.sync_bodies(db, scene, &self.matrix);
        sim.property_versions = physics_versions(scene);
        sim.structure_version = scene.active_version();
        sim.change_stamp = scene.change_stamp();
        // Queries see the bodies before the first step (Box3D creates its proxies immediately): the colliders go
        // into the broad phase's tree now; the first step's broad-phase update takes them as changed leaves.
        let w = &mut sim.w;
        let leaves: Vec<_> = w
            .colliders
            .iter()
            .filter(|(_, c)| c.is_enabled())
            .map(|(h, c)| (h, c.compute_broad_phase_aabb(&w.integration_parameters, &w.bodies)))
            .collect();
        for (h, aabb) in leaves {
            w.broad_phase.set_aabb(&w.integration_parameters, h, aabb);
        }
        self.sim = Some(sim);
    }

    pub fn shutdown(&mut self) {
        self.cached_stats.take();
        self.stats = crate::PhysicsStats::default();
        self.sim = None;
        self.pending.clear();
    }

    pub fn active(&self) -> bool {
        self.sim.is_some()
    }

    /// Shifts every simulated rigidbody and character controller by `-shift` after a floating-origin rebase,
    /// preserving velocities, sleep state, and `seen_version` so the next step does not mistake the shift for a teleport.
    pub fn rebase_origin(&mut self, scene: &Scene, shift: Vec3) {
        let Some(sim) = &mut self.sim else { return };
        if shift.x == 0.0 && shift.y == 0.0 && shift.z == 0.0 {
            return;
        }
        let d = tv(shift);
        for (&go, info) in &mut sim.bodies {
            let body = &mut sim.w.bodies[info.handle];
            let mut p = *body.position();
            p.translation -= d;
            body.set_position(p, false);
            info.last_pos -= shift;
            if scene.is_alive(go) {
                info.seen_version = scene.transform(go).version();
            }
        }
        for ci in sim.characters.values_mut() {
            ci.pos -= shift;
            let body = &mut sim.w.bodies[ci.body];
            let mut p = *body.position();
            p.translation -= d;
            body.set_position(p, false);
        }
    }

    fn flush_pending(&mut self) {
        let Some(sim) = &mut self.sim else { return };
        // Rebuilt bodies first: their previous motion is the baseline for requests made in the same frame.
        for (go, (v, w)) in std::mem::take(&mut sim.carried) {
            if let Some(info) = sim.bodies.get(&go).filter(|b| b.dynamic) {
                let b = &mut sim.w.bodies[info.handle];
                b.set_linvel(tv(v), true);
                b.set_angvel(tv(w), true);
            }
        }
        if self.pending.is_empty() {
            return;
        }
        for (go, ops) in std::mem::take(&mut self.pending) {
            if !self.sim.as_ref().is_some_and(|s| s.bodies.contains_key(&go)) {
                continue; // the object has no collider: nothing to push
            }
            for op in ops {
                match op {
                    PendingOp::Force(f, m) => self.add_force(go, f, m),
                    PendingOp::Torque(t, m) => self.add_torque(go, t, m),
                    PendingOp::Velocity(v) => self.set_velocity(go, v),
                    PendingOp::AngularVelocity(v) => self.set_angular_velocity(go, v),
                };
            }
        }
    }

    /// Syncs transforms into the simulation, advances it, and writes results back.
    pub fn step(&mut self, db: &mut AssetDatabase, scene: &mut Scene, dt: f32, events: &mut Vec<PhysicsEvent>) {
        self.step_impl(db, scene, dt, events, false);
    }

    pub fn step_for_scripts(
        &mut self,
        db: &mut AssetDatabase,
        scene: &mut Scene,
        dt: f32,
        events: &mut Vec<PhysicsEvent>,
    ) {
        self.step_impl(db, scene, dt, events, true);
    }

    fn step_impl(
        &mut self,
        db: &mut AssetDatabase,
        scene: &mut Scene,
        dt: f32,
        events: &mut Vec<PhysicsEvent>,
        scripts: bool,
    ) {
        let Some(sim) = &mut self.sim else { return };
        let versions = physics_versions(scene);
        let scale_changed_since_step = || {
            scene.changes_since::<zengine_scene::Transform>(sim.change_stamp).is_none_or(|changes| {
                changes.iter().any(|&(_, go)| {
                    let Some(info) = sim.bodies.get(&go) else { return false };
                    if !scene.is_alive(go) || scene.transform(go).version() == info.seen_version {
                        return false;
                    }
                    let (a, b) = (info.scale, scene.lossy_scale(go));
                    scale_changed(a.x, b.x) || scale_changed(a.y, b.y) || scale_changed(a.z, b.z)
                })
            })
        };
        if versions != sim.property_versions
            || scale_changed_since_step()
            || (sim.structure_version != scene.active_version() && sim.needs_sync(scene))
        {
            sim.sync_bodies(db, scene, &self.matrix);
            sim.property_versions = physics_versions(scene);
        }
        sim.structure_version = scene.active_version();
        sim.change_stamp = scene.change_stamp();
        self.flush_pending();
        let Some(sim) = self.sim.as_mut() else { return };
        sim.w.gravity = tv(self.gravity);
        sim.w.integration_parameters.dt = dt.max(1e-4);
        sim.w.integration_parameters.num_solver_iterations = self.tuning.solver_iterations.clamp(1, 32) as usize;
        sim.w.integration_parameters.num_internal_pgs_iterations =
            self.tuning.internal_pgs_iterations.clamp(1, 8) as usize;
        sim.w.integration_parameters.max_ccd_substeps = self.tuning.max_ccd_substeps.clamp(1, 16) as usize;
        sim.w.integration_parameters.normalized_allowed_linear_error =
            self.tuning.normalized_allowed_linear_error.clamp(0.0001, 0.1);

        let t0 = std::time::Instant::now();
        // Scene -> simulation.
        for (&go, info) in &mut sim.bodies {
            if !scene.is_alive(go) {
                continue;
            }
            // Static and dynamic bodies whose transform did not change since the last step need no update.
            let version = scene.transform(go).version();
            let unchanged = version == info.seen_version;
            if unchanged && !info.kinematic && !info.dynamic {
                continue;
            }
            let (p, r) = if !unchanged || info.kinematic {
                (scene.position(go), scene.rotation(go))
            } else {
                (info.last_pos, info.last_rot)
            };
            let body = &mut sim.w.bodies[info.handle];
            if info.kinematic {
                body.set_next_kinematic_position(pose(p, r));
            } else if !info.dynamic || self.tuning.auto_sync_transforms {
                let moved = (p - info.last_pos).length() > 1e-4 || rotation_diff(r, info.last_rot) < 0.99999;
                if moved {
                    body.set_position(pose(p, r), true);
                    if info.dynamic {
                        body.set_linvel(Vector::ZERO, true);
                        body.set_angvel(Vector::ZERO, true);
                    }
                }
            }
            if info.dynamic
                && let Some(rb) = info.rigidbody.and_then(|c| scene.get_as::<Rigidbody>(c))
            {
                if rb.use_gravity != info.use_gravity {
                    body.set_gravity_scale(if rb.use_gravity { 1.0 } else { 0.0 }, true);
                    info.use_gravity = rb.use_gravity;
                }
                if rb.drag != info.drag || rb.angular_drag != info.angular_drag {
                    body.set_linear_damping(rb.drag);
                    body.set_angular_damping(rb.angular_drag);
                    info.drag = rb.drag;
                    info.angular_drag = rb.angular_drag;
                }
            }
        }
        // Characters follow external teleports of their transform.
        for (&go, ci) in &mut sim.characters {
            if !scene.is_alive(go) {
                continue;
            }
            let want = scene.position(go) + scene.rotation(go).rotate(ci.center);
            if (want - ci.pos).length() > 1e-3 {
                ci.pos = want;
                sim.w.bodies[ci.body].set_position(Pose::from_translation(tv(want)), true);
            }
        }

        for info in sim.bodies.values_mut().filter(|b| b.dynamic) {
            let b = &sim.w.bodies[info.handle];
            info.velocity_before = if b.is_sleeping() { Vec3::ZERO } else { fv(b.linvel()) };
        }
        let t1 = std::time::Instant::now();
        let collector = Collector::default();
        #[cfg(not(target_os = "emscripten"))]
        {
            let pool = (sim.w.islands.num_active_bodies() >= PARALLEL_BODIES).then(worker_pool).flatten();
            sim.w.physics_pipeline.set_thread_pool(pool.or_else(|| LOCAL_POOL.with(Clone::clone)));
        }
        sim.w.step_with_events(&(), &collector);
        let t2 = std::time::Instant::now();
        if sim.forces {
            sim.forces = false;
            for info in sim.bodies.values().filter(|b| b.dynamic) {
                let b = &mut sim.w.bodies[info.handle];
                b.reset_forces(false);
                b.reset_torques(false);
            }
        }

        // Simulation -> scene (sleeping bodies and bodies at rest are skipped without touching scene transforms).
        for (&go, info) in &mut sim.bodies {
            if !scene.is_alive(go) {
                continue;
            }
            let mut version = scene.transform(go).version();
            if info.dynamic {
                let b = &sim.w.bodies[info.handle];
                if b.is_sleeping() && version == info.seen_version {
                    continue;
                }
                let p = fv(b.translation());
                let q = fq(*b.rotation());
                if version != info.seen_version
                    || (p - info.last_pos).length() > 1e-6
                    || rotation_diff(q, info.last_rot) < 0.9999999
                {
                    scene.set_world_pose(go, p, q);
                    info.last_pos = scene.position(go);
                    info.last_rot = scene.rotation(go);
                    version = scene.transform(go).version();
                }
            } else if version != info.seen_version {
                info.last_pos = scene.position(go);
                info.last_rot = scene.rotation(go);
            }
            info.seen_version = version;
        }

        // Contact/overlap events -> enter/exit with per-pair reference counting.
        let t3 = std::time::Instant::now();
        self.cached_stats.take();
        self.stats.sync_in_ms = (t1 - t0).as_secs_f32() * 1000.0;
        self.stats.solver_ms = (t2 - t1).as_secs_f32() * 1000.0;
        self.stats.write_back_ms = (t3 - t2).as_secs_f32() * 1000.0;
        self.stats.last_step_ms = (t3 - t0).as_secs_f32() * 1000.0;
        let velocity = |h: Option<RigidBodyHandle>, go: ObjectId| {
            h.map_or(Vec3::ZERO, |h| match sim.bodies.get(&go) {
                Some(b) if b.dynamic && b.handle == h => b.velocity_before,
                _ => fv(sim.w.bodies[h].linvel()),
            })
        };
        for r in collector.drain_all() {
            if r.a == r.b {
                continue;
            }
            if r.sensor && sim.is_static(r.a) && sim.is_static(r.b) {
                continue; // a trigger needs something that moves
            }
            let key = (r.a.min(r.b), r.a.max(r.b), r.sensor);
            if r.added {
                let pair = sim.active_pairs.entry(key).or_insert(ActivePair { count: 0, reported: true });
                pair.count += 1;
                if pair.count == 1 {
                    let kind = if r.sensor { PhysicsEventKind::TriggerEnter } else { PhysicsEventKind::CollisionEnter };
                    let mut e = PhysicsEvent::new(kind, r.a, r.b);
                    e.collider_a = r.collider_a;
                    e.collider_b = r.collider_b;
                    if !r.sensor {
                        e.normal = r.normal;
                        e.point = r.point;
                        e.relative_velocity = velocity(r.body_a, r.a) - velocity(r.body_b, r.b);
                    }
                    events.push(e);
                }
            } else if let Some(pair) = sim.active_pairs.get_mut(&key) {
                pair.count -= 1;
                if pair.count <= 0 {
                    sim.active_pairs.remove(&key);
                    let kind = if r.sensor { PhysicsEventKind::TriggerExit } else { PhysicsEventKind::CollisionExit };
                    let mut e = PhysicsEvent::new(kind, r.a, r.b);
                    e.collider_a = r.collider_a;
                    e.collider_b = r.collider_b;
                    events.push(e);
                }
            }
        }
        // Read the current manifold, not the point at which the objects first touched.
        if !sim.active_pairs.is_empty()
            && (!scripts || !scene.view::<zengine_scene::components::ScriptComponent>().is_empty())
        {
            let mut stay = |h1, h2, contact: Option<&ContactPair>| {
                let (Some(mut c1), Some(mut c2)) = (sim.w.colliders.get(h1), sim.w.colliders.get(h2)) else { return };
                let sensor = contact.is_none();
                if sensor {
                    if is_trigger_shape(c1) == is_trigger_shape(c2) {
                        return;
                    }
                    if is_trigger_shape(c2) {
                        std::mem::swap(&mut c1, &mut c2);
                    }
                }
                let (a, b) = (go_of(c1), go_of(c2));
                let Some(pair) = sim.active_pairs.get_mut(&(a.min(b), a.max(b), sensor)) else { return };
                if pair.reported {
                    return;
                }
                pair.reported = true;
                if scripts && !crate::pair_listens_stay(scene, a, b, if sensor { 1 << 17 } else { 1 << 16 }) {
                    return;
                }
                let mut e = PhysicsEvent::new(
                    if sensor { PhysicsEventKind::TriggerStay } else { PhysicsEventKind::CollisionStay },
                    a,
                    b,
                );
                e.collider_a = collider_id_of(c1);
                e.collider_b = collider_id_of(c2);
                if let Some(contact) = contact {
                    e.relative_velocity = velocity(c1.parent(), a) - velocity(c2.parent(), b);
                    if let Some(m) = contact.manifolds().first() {
                        e.normal = fv(m.data.normal);
                        if let Some(pt) = m.points.first() {
                            e.point = fv(c1.position().transform_point(pt.local_p1));
                        }
                    }
                }
                events.push(e);
            };
            for p in sim.w.narrow_phase.contact_pairs().filter(|p| p.has_any_active_contact()) {
                stay(p.collider1, p.collider2, Some(p));
            }
            for (a, b, intersecting) in sim.w.narrow_phase.intersection_pairs() {
                if intersecting {
                    stay(a, b, None);
                }
            }
        }
        for pair in sim.active_pairs.values_mut() {
            pair.reported = false;
        }
    }

    // ---- queries -------------------------------------------------------------------------------------

    /// Closest hit of `shape` moved from `origin` along `dir` (normalized internally) up to `max_distance`
    /// (<= 0: unbounded). `layer_mask`: bit i set = objects on layer i are considered (-1: all). Triggers are
    /// ignored unless `triggers`.
    pub fn cast(
        &self,
        origin: Vec3,
        shape: &QueryShape,
        dir: Vec3,
        max_distance: f32,
        layer_mask: i32,
        triggers: bool,
    ) -> Option<Hit> {
        if matches!(shape, QueryShape::Ray) {
            return self.raycast(origin, dir, max_distance, layer_mask, triggers);
        }
        let sim = self.sim.as_ref()?;
        let d = dir.normalize();
        if d.length() < 1e-6 {
            return None;
        }
        let max = if max_distance <= 0.0 { 1e5 } else { max_distance };
        let (s, at) = query_shape(origin, shape);
        let pred = layer_pred(layer_mask, triggers);
        let qp = sim.w.broad_phase.as_query_pipeline(
            sim.w.narrow_phase.query_dispatcher(),
            &sim.w.bodies,
            &sim.w.colliders,
            QueryFilter::new().predicate(&pred),
        );
        let (h, hit) = qp.cast_shape(&at, tv(d * max), &*s, cast_options())?;
        Some(Hit {
            object: go_of(&sim.w.colliders[h]),
            distance: hit.time_of_impact * max,
            point: fv(hit.witness1),
            normal: fv(hit.normal1),
        })
    }

    /// Every object hit along the sweep (nearest hit per object), sorted by distance.
    pub fn cast_all(
        &self,
        origin: Vec3,
        shape: &QueryShape,
        dir: Vec3,
        max_distance: f32,
        layer_mask: i32,
        triggers: bool,
    ) -> Vec<Hit> {
        let Some(sim) = self.sim.as_ref() else { return Vec::new() };
        let d = dir.normalize();
        if d.length() < 1e-6 {
            return Vec::new();
        }
        let max = if max_distance <= 0.0 { 1e5 } else { max_distance };
        let mut hits: Vec<Hit> = Vec::new();
        let layer = layer_pred(layer_mask, triggers);
        if matches!(shape, QueryShape::Ray) {
            let qp = sim.w.broad_phase.as_query_pipeline(
                sim.w.narrow_phase.query_dispatcher(),
                &sim.w.bodies,
                &sim.w.colliders,
                QueryFilter::new().predicate(&layer),
            );
            hits.extend(qp.intersect_ray(Ray::new(tv(origin), tv(d)), max, true).map(|(_, c, hit)| Hit {
                object: go_of(c),
                distance: hit.time_of_impact,
                point: origin + d * hit.time_of_impact,
                normal: fv(hit.normal),
            }));
        } else {
            // Single broad-phase swept-AABB query + narrow-phase cast_shapes per candidate (instead of up to 1024x
            // full BVH cast_shape traversals).
            let (s, at) = query_shape(origin, shape);
            let vel = tv(d * max);
            let end_pose = Pose::from_parts(at.translation + vel, at.rotation);
            let swept_aabb = s.compute_aabb(&at).merged(&s.compute_aabb(&end_pose));
            let dispatcher = sim.w.narrow_phase.query_dispatcher();
            let qp = sim.w.broad_phase.as_query_pipeline(
                dispatcher,
                &sim.w.bodies,
                &sim.w.colliders,
                QueryFilter::new().predicate(&layer),
            );
            let opts = cast_options();
            for (_, c) in qp.intersect_aabb_conservative(swept_aabb) {
                let pos1 = c.position();
                let pos12 = pos1.inv_mul(&at);
                let local_vel12 = pos1.rotation.inverse() * vel;
                if let Ok(Some(hit)) = dispatcher.cast_shapes(&pos12, local_vel12, c.shape(), &*s, opts) {
                    hits.push(Hit {
                        object: go_of(c),
                        distance: hit.time_of_impact * max,
                        point: fv(pos1.transform_point(hit.witness1)),
                        normal: fv(pos1.rotation * hit.normal1),
                    });
                }
            }
        }
        // Several shapes of one object: keep the closest hit.
        let mut nearest: FastMap<ObjectId, Hit> = FastMap::default();
        for h in hits {
            match nearest.get(&h.object) {
                Some(n) if n.distance <= h.distance => {}
                _ => {
                    nearest.insert(h.object, h);
                }
            }
        }
        let mut out: Vec<Hit> = nearest.into_values().collect();
        out.sort_by(|a, b| a.distance.total_cmp(&b.distance).then(a.object.cmp(&b.object)));
        out
    }

    /// Objects whose colliders overlap `shape` placed at `center`, in id order.
    pub fn overlap(&self, center: Vec3, shape: &QueryShape, layer_mask: i32, triggers: bool) -> Vec<ObjectId> {
        let Some(sim) = self.sim.as_ref() else { return Vec::new() };
        let (s, at) = query_shape(center, shape);
        let pred = layer_pred(layer_mask, triggers);
        let qp = sim.w.broad_phase.as_query_pipeline(
            sim.w.narrow_phase.query_dispatcher(),
            &sim.w.bodies,
            &sim.w.colliders,
            QueryFilter::new().predicate(&pred),
        );
        let mut unique: Vec<ObjectId> = qp.intersect_shape(at, &*s).map(|(_, c)| go_of(c)).collect();
        unique.sort_unstable();
        unique.dedup();
        unique
    }

    pub fn raycast(&self, origin: Vec3, dir: Vec3, max_distance: f32, layer_mask: i32, triggers: bool) -> Option<Hit> {
        let sim = self.sim.as_ref()?;
        let d = dir.normalize();
        if d.length() < 1e-6 {
            return None;
        }
        let max = if max_distance <= 0.0 { 1e5 } else { max_distance };
        let pred = layer_pred(layer_mask, triggers);
        let qp = sim.w.broad_phase.as_query_pipeline(
            sim.w.narrow_phase.query_dispatcher(),
            &sim.w.bodies,
            &sim.w.colliders,
            QueryFilter::new().predicate(&pred),
        );
        let (h, hit) = qp.cast_ray_and_get_normal(&Ray::new(tv(origin), tv(d)), max, true)?;
        Some(Hit {
            object: go_of(&sim.w.colliders[h]),
            distance: hit.time_of_impact,
            point: origin + d * hit.time_of_impact,
            normal: fv(hit.normal),
        })
    }

    pub fn sphere_cast(
        &self,
        origin: Vec3,
        dir: Vec3,
        radius: f32,
        max_distance: f32,
        layer_mask: i32,
        triggers: bool,
    ) -> Option<Hit> {
        self.cast(origin, &QueryShape::Sphere { radius }, dir, max_distance, layer_mask, triggers)
    }

    pub fn overlap_sphere(&self, center: Vec3, radius: f32, layer_mask: i32, triggers: bool) -> Vec<ObjectId> {
        self.overlap(center, &QueryShape::Sphere { radius }, layer_mask, triggers)
    }

    pub fn overlap_box(
        &self,
        center: Vec3,
        half_extents: Vec3,
        rotation: Quat,
        layer_mask: i32,
        triggers: bool,
    ) -> Vec<ObjectId> {
        self.overlap(center, &QueryShape::Box { half_extents, rotation }, layer_mask, triggers)
    }

    // ---- rigid bodies ----------------------------------------------------------------------------------

    pub fn velocity(&self, go: ObjectId) -> Option<Vec3> {
        let sim = self.sim.as_ref()?;
        sim.bodies.get(&go).map(|b| fv(sim.w.bodies[b.handle].linvel()))
    }

    pub fn set_velocity(&mut self, go: ObjectId, v: Vec3) -> bool {
        self.cached_stats.take();
        let Some(sim) = &mut self.sim else { return false };
        match sim.bodies.get(&go) {
            // The body is created at the next sync.
            None => self.pending.entry(go).or_default().push(PendingOp::Velocity(v)),
            Some(b) if !b.dynamic => return false,
            Some(b) => sim.w.bodies[b.handle].set_linvel(tv(v), true),
        }
        true
    }

    pub fn angular_velocity(&self, go: ObjectId) -> Option<Vec3> {
        let sim = self.sim.as_ref()?;
        sim.bodies.get(&go).map(|b| fv(sim.w.bodies[b.handle].angvel()))
    }

    pub fn set_angular_velocity(&mut self, go: ObjectId, v: Vec3) -> bool {
        self.cached_stats.take();
        let Some(sim) = &mut self.sim else { return false };
        match sim.bodies.get(&go) {
            None => self.pending.entry(go).or_default().push(PendingOp::AngularVelocity(v)),
            Some(b) if !b.dynamic => return false,
            Some(b) => sim.w.bodies[b.handle].set_angvel(tv(v), true),
        }
        true
    }

    pub fn add_force(&mut self, go: ObjectId, f: Vec3, mode: ForceMode) -> bool {
        self.cached_stats.take();
        let Some(sim) = &mut self.sim else { return false };
        let Some(info) = sim.bodies.get(&go) else {
            self.pending.entry(go).or_default().push(PendingOp::Force(f, mode));
            return true;
        };
        if !info.dynamic {
            return false;
        }
        let b = &mut sim.w.bodies[info.handle];
        let mass = if b.mass() <= 1e-6 { 1.0 } else { b.mass() };
        match mode {
            ForceMode::Force => b.add_force(tv(f), true),
            ForceMode::Impulse => b.apply_impulse(tv(f), true),
            ForceMode::VelocityChange => b.apply_impulse(tv(f * mass), true),
            ForceMode::Acceleration => b.add_force(tv(f * mass), true),
        }
        sim.forces |= matches!(mode, ForceMode::Force | ForceMode::Acceleration);
        true
    }

    pub fn add_torque(&mut self, go: ObjectId, t: Vec3, mode: ForceMode) -> bool {
        self.cached_stats.take();
        let Some(sim) = &mut self.sim else { return false };
        let Some(info) = sim.bodies.get(&go) else {
            self.pending.entry(go).or_default().push(PendingOp::Torque(t, mode));
            return true;
        };
        if !info.dynamic {
            return false;
        }
        let b = &mut sim.w.bodies[info.handle];
        if matches!(mode, ForceMode::Impulse | ForceMode::VelocityChange) {
            b.apply_torque_impulse(tv(t), true);
        } else {
            b.add_torque(tv(t), true);
            sim.forces = true;
        }
        true
    }

    // ---- character controllers ---------------------------------------------------------------------------

    /// Moves the character by `motion` (collide and slide, steps). Returns `COLLISION_*` flags, or -1 when the
    /// object has no character controller.
    pub fn move_character(&mut self, scene: &mut Scene, go: ObjectId, motion: Vec3) -> i32 {
        self.cached_stats.take();
        let Some(sim) = &mut self.sim else { return -1 };
        if !scene.is_alive(go) {
            return -1;
        }
        // The component's current state, not the last sync's: a disabled controller does not move, one enabled or
        // added this frame moves at once.
        let live = scene
            .find_component::<CharacterController>(go)
            .filter(|&cid| enabled(scene, cid) && scene.active_in_hierarchy(go));
        match live {
            None => return -1,
            Some(cid) if !sim.characters.contains_key(&go) => sim.create_character(scene, &self.matrix, go, cid),
            Some(_) => {}
        }
        let Some(ci) = sim.characters.get_mut(&go) else { return -1 };
        // Teleport support: follow the transform if it moved since the last update.
        let want = scene.position(go) + scene.rotation(go).rotate(ci.center);
        if (want - ci.pos).length() > 1e-3 {
            ci.pos = want;
        }
        let dt = 1.0 / 60.0;
        let start = ci.pos;
        let category = 1u32 << (ci.layer & 31);
        let layer_bits = self.matrix[(ci.layer & 31) as usize];
        let own = ci.body;
        // Real triggers never block a character; other characters (sensor capsules) do.
        let pred = move |_: ColliderHandle, c: &Collider| {
            let g = c.collision_groups();
            (g.memberships.bits() & layer_bits) != 0 && (g.filter.bits() & category) != 0 && !is_trigger_shape(c)
        };
        let shape = ci.shape.clone();
        let half_cyl = ci.half_cyl;
        let radius = ci.radius;
        let slope_limit = ci.slope_limit;
        let slope = slope_limit * DEG2RAD;
        let kcc = KinematicCharacterController {
            up: Vector::Y,
            offset: CharacterLength::Absolute(0.01),
            slide: true,
            autostep: (ci.step_offset > 0.01).then_some(CharacterAutostep {
                max_height: CharacterLength::Absolute(ci.step_offset),
                min_width: CharacterLength::Absolute(0.05),
                include_dynamic_bodies: false,
            }),
            max_slope_climb_angle: slope,
            min_slope_slide_angle: slope,
            snap_to_ground: None,
            ..Default::default()
        };
        let mut collisions = std::mem::take(&mut sim.char_collisions);
        collisions.clear();
        let filter = QueryFilter::new().exclude_rigid_body(own).predicate(&pred);
        let moved = {
            let qp = sim.w.broad_phase.as_query_pipeline(
                sim.w.narrow_phase.query_dispatcher(),
                &sim.w.bodies,
                &sim.w.colliders,
                filter,
            );
            kcc.move_shape(dt, &qp, &*shape, &Pose::from_translation(tv(start)), tv(motion), |c| collisions.push(c))
                .translation
        };
        let pos = start + fv(moved);

        // Grounded: a ray from the bottom sphere's centre reaches walkable ground.
        let grounded = {
            let solid = move |h: ColliderHandle, c: &Collider| pred(h, c) && !c.is_sensor();
            let qp = sim.w.broad_phase.as_query_pipeline(
                sim.w.narrow_phase.query_dispatcher(),
                &sim.w.bodies,
                &sim.w.colliders,
                QueryFilter::new().exclude_rigid_body(own).predicate(&solid),
            );
            let cos_slope = (slope_limit * DEG2RAD).cos();
            let length = radius / cos_slope.max(0.2) + 0.06;
            let origin = pos - Vec3::new(0.0, half_cyl, 0.0);
            qp.cast_ray_and_get_normal(&Ray::new(tv(origin), Vector::NEG_Y), length, false)
                .is_some_and(|(_, hit)| hit.normal.y >= cos_slope - 1e-3)
        };

        // Push dynamic bodies the character runs into.
        if !collisions.is_empty() {
            let mut qp = sim.w.broad_phase.as_query_pipeline_mut(
                sim.w.narrow_phase.query_dispatcher(),
                &mut sim.w.bodies,
                &mut sim.w.colliders,
                QueryFilter::new().exclude_rigid_body(own).predicate(&pred),
            );
            kcc.solve_character_collision_impulses(dt, &mut qp, &*shape, CHARACTER_MASS, &collisions);
        }
        sim.char_collisions = collisions;

        let Some(ci) = sim.characters.get_mut(&go) else { return 0 };
        ci.pos = pos;
        ci.grounded = grounded;
        let delta = pos - start;
        ci.last_velocity = delta * (1.0 / dt);
        // The sensor body follows, for trigger overlaps (a teleport: to the other characters it stands still).
        sim.w.bodies[ci.body].set_position(Pose::from_translation(tv(pos)), true);
        let center = ci.center;
        scene.set_position(go, pos - scene.rotation(go).rotate(center));

        let mut flags = 0;
        let req = Vec3::new(motion.x, 0.0, motion.z).length();
        if req > 1e-5 && Vec3::new(delta.x, 0.0, delta.z).length() < req * 0.9 {
            flags |= COLLISION_SIDES;
        }
        if motion.y > 1e-5 && delta.y < motion.y * 0.9 {
            flags |= COLLISION_ABOVE;
        }
        if grounded {
            flags |= COLLISION_BELOW;
        }
        flags
    }

    pub fn character_grounded(&self, go: ObjectId) -> bool {
        self.sim.as_ref().and_then(|s| s.characters.get(&go)).is_some_and(|c| c.grounded)
    }

    pub fn character_velocity(&self, go: ObjectId) -> Option<Vec3> {
        self.sim.as_ref().and_then(|s| s.characters.get(&go)).map(|c| c.last_velocity)
    }

    // ---- debug visualization (FR-PHY-04) ------------------------------------------------------------------

    /// Bodies, and the touching contact points of dynamic bodies.
    pub fn debug_state(&self) -> (Vec<DebugBody>, Vec<DebugContact>) {
        let (mut bodies, mut contacts) = (Vec::new(), Vec::new());
        let Some(sim) = self.sim.as_ref() else { return (bodies, contacts) };
        for (&go, b) in &sim.bodies {
            let Some(body) = sim.w.bodies.get(b.handle) else { continue };
            bodies.push(DebugBody {
                go,
                dynamic: b.dynamic,
                kinematic: b.kinematic,
                sensor: b.sensor,
                awake: !body.is_sleeping(),
            });
            if !b.dynamic {
                continue; // contacts are listed by the dynamic bodies (static-static pairs do not exist)
            }
            for &ch in &b.colliders {
                for pair in sim.w.narrow_phase.contact_pairs_with(ch) {
                    let Some(c1) = sim.w.colliders.get(pair.collider1) else { continue };
                    for m in pair.manifolds() {
                        for p in &m.points {
                            if p.dist > 0.02 {
                                continue; // speculative points that do not touch yet
                            }
                            contacts.push(DebugContact {
                                point: fv(c1.position().transform_point(p.local_p1)),
                                normal: fv(m.data.normal),
                                separation: p.dist,
                            });
                        }
                    }
                }
            }
        }
        (bodies, contacts)
    }
}

#[cfg(test)]
mod tuning_tests {
    use super::*;

    #[test]
    fn tuning_applies_defaults_sleep_threshold_and_auto_sync_3d() {
        let mut db = AssetDatabase::default();
        let mut scene = Scene::default();
        let go = scene.create("Body", None);
        scene.add(go, Rigidbody::default());
        scene.add(go, BoxCollider::default());
        let custom = scene.create("CustomMat", None);
        scene.transform_mut(custom).local_position = Vec3::new(0.0, 0.0, 50.0);
        scene.add(
            custom,
            BoxCollider {
                base: ColliderBase { friction: 0.9, bounciness: 0.3, ..Default::default() },
                ..Default::default()
            },
        );

        let mut world = PhysicsWorld::new();
        world.set_tuning(crate::PhysicsTuning {
            default_friction: 0.8,
            default_restitution: 0.65,
            sleep_threshold: 0.0,
            auto_sync_transforms: false,
            ..Default::default()
        });
        world.initialize(&mut db, &mut scene);

        let sim = world.sim.as_ref().unwrap();
        let info = &sim.bodies[&go];
        let b = &sim.w.bodies[info.handle];
        assert!(b.activation().normalized_linear_threshold < 0.0, "sleep_threshold=0 must disable sleep");
        let c = &sim.w.colliders[info.colliders[0]];
        assert!((c.friction() - 0.8).abs() < 1e-5);
        assert!((c.restitution() - 0.65).abs() < 1e-5);

        let custom_info = &sim.bodies[&custom];
        let cc = &sim.w.colliders[custom_info.colliders[0]];
        assert!((cc.friction() - 0.9).abs() < 1e-5);
        assert!((cc.restitution() - 0.3).abs() < 1e-5);

        // Moving Transform of a dynamic body while auto_sync_transforms=false must not teleport the body.
        scene.transform_mut(go).local_position = Vec3::new(10.0, 0.0, 0.0);
        let mut events = Vec::new();
        world.step(&mut db, &mut scene, 1.0 / 60.0, &mut events);
        let pos = scene.position(go);
        assert!(pos.x.abs() < 1e-3, "dynamic body should not sync transform when disabled, got {pos:?}");

        // Updating sleep_threshold live wakes and applies scaled thresholds.
        world.set_tuning(crate::PhysicsTuning {
            default_friction: 0.2,
            default_restitution: 0.1,
            sleep_threshold: 2.0,
            auto_sync_transforms: true,
            ..Default::default()
        });
        let sim = world.sim.as_ref().unwrap();
        let info = &sim.bodies[&go];
        let expected_sleep = RigidBodyActivation::default_normalized_linear_threshold() * 2.0;
        assert!((sim.w.bodies[info.handle].activation().normalized_linear_threshold - expected_sleep).abs() < 1e-5);
        assert!((sim.w.colliders[info.colliders[0]].friction() - 0.2).abs() < 1e-5);
        assert!((sim.w.colliders[info.colliders[0]].restitution() - 0.1).abs() < 1e-5);
    }
}
