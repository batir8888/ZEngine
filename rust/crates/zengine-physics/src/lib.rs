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
    pub normal: Vec3,
    pub point: Vec3,
    pub relative_velocity: Vec3,
    /// From [`Physics2DWorld`] (OnCollisionEnter2D / OnTriggerEnter2D ...).
    pub is_2d: bool,
}

impl PhysicsEvent {
    pub fn new(kind: PhysicsEventKind, a: ObjectId, b: ObjectId) -> Self {
        Self { kind, a, b, normal: Vec3::ZERO, point: Vec3::ZERO, relative_velocity: Vec3::ZERO, is_2d: false }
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
