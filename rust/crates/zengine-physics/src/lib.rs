//! Physics (port of Physics.h / Physics2D.h). The C++ engine runs on Box3D and Box2D; this port runs on Rapier
//! (rapier3d for [`PhysicsWorld`], rapier2d for [`Physics2DWorld`]). The API and the scene-side semantics (layers,
//! triggers, events, joints, character controllers, queries) are the same; solver behaviour differs in detail.

#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used))]

mod world2d;
mod world3d;

use zengine_core::ObjectId;
use zengine_math::Vec3;

pub use world2d::*;
pub use world3d::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PhysicsEventKind {
    CollisionEnter,
    CollisionExit,
    TriggerEnter,
    TriggerExit,
    CollisionStay,
    TriggerStay,
}

/// A contact or trigger overlap that started or ended during a step.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PhysicsEvent {
    pub kind: PhysicsEventKind,
    /// Both participants (each receives the event with the other as "other").
    pub a: ObjectId,
    pub b: ObjectId,
    /// Collider component ids of `a` and `b` (0 when unavailable, e.g. CharacterController or Terrain).
    pub collider_a: ObjectId,
    pub collider_b: ObjectId,
    pub normal: Vec3,
    pub point: Vec3,
    pub relative_velocity: Vec3,
    /// From [`Physics2DWorld`] (OnCollisionEnter2D / OnTriggerEnter2D ...).
    pub is_2d: bool,
}

impl PhysicsEvent {
    pub fn new(kind: PhysicsEventKind, a: ObjectId, b: ObjectId) -> Self {
        Self {
            kind,
            a,
            b,
            collider_a: 0,
            collider_b: 0,
            normal: Vec3::ZERO,
            point: Vec3::ZERO,
            relative_velocity: Vec3::ZERO,
            is_2d: false,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ForceMode {
    #[default]
    Force = 0,
    Impulse = 1,
    VelocityChange = 2,
    Acceleration = 3,
}

impl ForceMode {
    pub fn from_i32(v: i32) -> Self {
        match v {
            1 => Self::Impulse,
            2 => Self::VelocityChange,
            3 => Self::Acceleration,
            _ => Self::Force,
        }
    }
}

/// `CharacterController.Move()` result flags (same values as the managed CollisionFlags enum).
pub const COLLISION_SIDES: i32 = 1;
pub const COLLISION_ABOVE: i32 = 2;
pub const COLLISION_BELOW: i32 = 4;

/// Per layer: the layers it collides with (bit i = layer i).
pub type CollisionMatrix = [u32; 32];

/// Solver and integration tuning parameters applied to both 3D and 2D Rapier worlds.
/// Defaults match Rapier 0.36's built-in defaults.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PhysicsTuning {
    /// Constraint velocity solver iterations per step (Rapier default: 4).
    pub solver_iterations: u32,
    /// Internal PGS iterations per solver iteration (Rapier default: 1).
    pub internal_pgs_iterations: u32,
    /// Maximum CCD substeps per step (Rapier default: 1).
    pub max_ccd_substeps: u32,
    /// Allowed penetration slop normalized by `length_unit` (Rapier default: 0.001).
    pub normalized_allowed_linear_error: f32,
    /// Default friction for colliders without an explicit physics material.
    pub default_friction: f32,
    /// Default restitution (bounciness) for colliders without an explicit physics material.
    pub default_restitution: f32,
    /// Linear velocity sleep threshold multiplier (`1.0` = Rapier default).
    pub sleep_threshold: f32,
    /// Whether Transform writes from scripts sync automatically before queries/steps.
    pub auto_sync_transforms: bool,
}

impl Default for PhysicsTuning {
    fn default() -> Self {
        Self {
            solver_iterations: 4,
            internal_pgs_iterations: 1,
            max_ccd_substeps: 1,
            normalized_allowed_linear_error: 0.001,
            default_friction: 0.5,
            default_restitution: 0.0,
            sleep_threshold: 1.0,
            auto_sync_transforms: true,
        }
    }
}

impl PhysicsTuning {
    pub fn clamped(mut self) -> Self {
        self.solver_iterations = self.solver_iterations.clamp(1, 32);
        self.internal_pgs_iterations = self.internal_pgs_iterations.clamp(1, 8);
        self.max_ccd_substeps = self.max_ccd_substeps.clamp(1, 16);
        self.normalized_allowed_linear_error = self.normalized_allowed_linear_error.clamp(0.0001, 0.1);
        self.default_friction = self.default_friction.clamp(0.0, 4.0);
        self.default_restitution = self.default_restitution.clamp(0.0, 1.0);
        self.sleep_threshold = self.sleep_threshold.clamp(0.0, 10.0);
        self
    }

    pub fn to_json(&self) -> serde_json::Value {
        let t = self.clamped();
        serde_json::json!({
            "solverIterations": t.solver_iterations,
            "internalPgsIterations": t.internal_pgs_iterations,
            "maxCcdSubsteps": t.max_ccd_substeps,
            "normalizedAllowedLinearError": t.normalized_allowed_linear_error as f64,
            "defaultFriction": t.default_friction as f64,
            "defaultRestitution": t.default_restitution as f64,
            "sleepThreshold": t.sleep_threshold as f64,
            "autoSyncTransforms": t.auto_sync_transforms,
        })
    }

    pub fn from_json(j: &serde_json::Value) -> Self {
        let mut t = Self::default();
        let Some(o) = j.as_object() else { return t };
        if let Some(v) = o.get("solverIterations").and_then(|v| v.as_u64()) {
            t.solver_iterations = v as u32;
        }
        if let Some(v) = o.get("internalPgsIterations").and_then(|v| v.as_u64()) {
            t.internal_pgs_iterations = v as u32;
        }
        if let Some(v) = o.get("maxCcdSubsteps").and_then(|v| v.as_u64()) {
            t.max_ccd_substeps = v as u32;
        }
        if let Some(v) = o.get("normalizedAllowedLinearError").and_then(|v| v.as_f64()) {
            t.normalized_allowed_linear_error = v as f32;
        }
        if let Some(v) = o.get("defaultFriction").and_then(|v| v.as_f64()) {
            t.default_friction = v as f32;
        }
        if let Some(v) = o.get("defaultRestitution").and_then(|v| v.as_f64()) {
            t.default_restitution = v as f32;
        }
        if let Some(v) = o.get("sleepThreshold").and_then(|v| v.as_f64()) {
            t.sleep_threshold = v as f32;
        }
        if let Some(v) = o.get("autoSyncTransforms").and_then(|v| v.as_bool()) {
            t.auto_sync_transforms = v;
        }
        t.clamped()
    }
}

/// Per-world runtime profiling metrics for 3D and 2D physics (`FR-DIA-01`).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PhysicsStats {
    pub active_bodies: u32,
    pub sleeping_bodies: u32,
    pub static_bodies: u32,
    pub colliders: u32,
    pub contacts: u32,
    pub last_step_ms: f32,
    pub sync_in_ms: f32,
    pub solver_ms: f32,
    pub write_back_ms: f32,
}

/// Whether a world scale component moved away from the one shapes were built with. A lossy scale is decomposed from
/// the world matrix, so it changes in the last bits whenever the object turns: comparing exact values rebuilt every
/// turning body on each check (with 2000 bodies, every spawn rebuilt about half of them).
fn scale_changed(built: f32, now: f32) -> bool {
    (built - now).abs() > 1e-4 * built.abs().max(now.abs()).max(1e-3)
}

/// Returns whether either object of a pair has an active script listening to `phys_bit`.
fn pair_listens_stay(scene: &zengine_scene::Scene, a: ObjectId, b: ObjectId, phys_bit: i32) -> bool {
    for go_id in [a, b] {
        let Some(go) = scene.get(go_id) else { continue };
        for &c in go.components() {
            if let Some(entry) = scene.component(c)
                && entry.enabled
                && let Some(sc) = entry.data.downcast_ref::<zengine_scene::components::ScriptComponent>()
                && sc.created
                && sc.awoken
                && sc.managed_handle != 0
                && (sc.message_mask & phys_bit != 0)
            {
                return true;
            }
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn physics_tuning_clamps_and_roundtrips() {
        let raw = PhysicsTuning {
            solver_iterations: 99,
            internal_pgs_iterations: 0,
            max_ccd_substeps: 50,
            normalized_allowed_linear_error: 5.0,
            default_friction: -1.0,
            default_restitution: 2.0,
            sleep_threshold: 20.0,
            auto_sync_transforms: false,
        };
        let c = raw.clamped();
        assert_eq!(c.solver_iterations, 32);
        assert_eq!(c.internal_pgs_iterations, 1);
        assert_eq!(c.max_ccd_substeps, 16);
        assert!((c.normalized_allowed_linear_error - 0.1).abs() < 1e-6);
        assert_eq!(c.default_friction, 0.0);
        assert_eq!(c.default_restitution, 1.0);
        assert_eq!(c.sleep_threshold, 10.0);
        assert!(!c.auto_sync_transforms);
        let round = PhysicsTuning::from_json(&c.to_json());
        assert_eq!(round, c);
    }
}
