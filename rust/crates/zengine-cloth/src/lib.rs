//! ZEngine cloth: hair, tails, skirts and jiggling soft parts (the `Cloth` component of `zengine-scene`).
//!
//! A position based particle solver with a fixed step runs over the bones of chains (Bone Cloth), over spring bones
//! (Bone Spring) or over the vertices of a skinned mesh (Mesh Cloth). Every particle follows the animated pose,
//! held to it by distance, angle, tether and spring constraints, and is pushed out of the cloth colliders.
//!
//! The engine calls [`ClothSystem::restore`] before a frame's logic (bones get their own pose back, so animation
//! and scripts work from it) and [`ClothSystem::update`] after it. The crate runs on one thread: the web player has
//! no others.

#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used))]

mod bones;
mod collide;
mod contact;
mod grid;
mod math;
mod mesh;
mod solver;
mod system;

pub use collide::{Shape, collider_shapes, listed_colliders};
pub use mesh::{PaintVertex, apply_paint_brush, inspect_paint};
pub use solver::{Attribute, Bend, Link, LinkKind, NONE, Topology};
pub use system::{ClothDebug, ClothSystem, DebugParticle, Environment, Preview, preview};
