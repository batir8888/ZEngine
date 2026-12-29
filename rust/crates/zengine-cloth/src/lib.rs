//! ZEngine cloth: hair, tails, skirts and jiggling soft parts (the `Cloth` component of `zengine-scene`).
//!
//! A position based particle solver with a fixed step runs over the bones of chains (Bone Cloth), over spring bones
//! (Bone Spring) or over the vertices of a static or skinned mesh (Mesh Cloth). Closed shells can preserve their
//! animated volume and move freely. Other meshes are anchored to their animated pose.
//!
//! The engine calls [`ClothSystem::restore`] before a frame's logic (bones get their own pose back, so animation
//! and scripts work from it) and [`ClothSystem::update`] after it. Native builds can solve independent cloths
//! in parallel. The web player runs the same solver on one thread.

#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used))]

mod bones;
mod collide;
mod contact;
mod grid;
mod math;
mod mesh;
mod parallel;
#[cfg(target_arch = "x86_64")]
mod simd;
mod solver;
mod system;
mod volume;

pub use collide::{Shape, collider_shapes, listed_colliders};
pub use mesh::{PaintVertex, apply_paint_brush, inspect_paint};
pub use solver::{Attribute, Bend, Link, LinkKind, NONE, Topology};
pub use system::{ClothDebug, ClothSystem, DebugParticle, Environment, Preview, preview};
