//! The integration tests of zengine-engine in one executable: each file here is a module, so the dependencies
//! are linked once rather than once per file (cargo makes every top-level file of `tests/` its own binary).
//! `bench_micro.rs`, `bridge_assemblies.rs`, `bridge_scripting.rs` and `scripting.rs` stay separate binaries:
//! CoreCLR cannot be started twice in a process.

mod bridge;
mod cameras;
mod engine;
mod settings;
