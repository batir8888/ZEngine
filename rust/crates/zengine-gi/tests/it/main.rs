//! The integration tests of zengine-gi in one executable: each file here is a module, so the dependencies are
//! linked once rather than once per file (cargo makes every top-level file of `tests/` its own binary).

mod bake;
mod bvh;
mod lightmap;
mod occlusion;
mod realtime;
mod sky;
