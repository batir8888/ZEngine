//! The integration tests of zengine-player in one executable: each file here is a module, so the dependencies
//! are linked once rather than once per file (cargo makes every top-level file of `tests/` its own binary).

mod common;
mod player_loop;
mod server;
