//! The integration tests of zengine-scene in one executable: each file here is a module, so the dependencies
//! are linked once rather than once per file (cargo makes every top-level file of `tests/` its own binary).

mod batches;
mod compat;
mod delta;
mod scene;
