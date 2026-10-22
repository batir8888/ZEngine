//! The integration tests of zengine-physics in one executable: each file here is a module, so the dependencies
//! are linked once rather than once per file (cargo makes every top-level file of `tests/` its own binary).

mod physics2d;
mod physics3d;
