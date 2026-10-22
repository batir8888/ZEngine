//! The integration tests of zengine-ui in one executable: each file here is a module, so the dependencies
//! are linked once rather than once per file (cargo makes every top-level file of `tests/` its own binary).

mod ui;
mod uidocument;
mod uitk;
mod uitk_bench;
mod uitk_incremental;
