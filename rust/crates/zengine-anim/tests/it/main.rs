//! The integration tests of zengine-anim in one executable: each file here is a module, so the dependencies
//! are linked once rather than once per file (cargo makes every top-level file of `tests/` its own binary).

mod animation;
mod batches;
mod common;
mod fbx;
mod model;
mod model_render;
