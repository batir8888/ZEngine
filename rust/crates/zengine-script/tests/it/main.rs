//! The integration tests of zengine-script in one executable: each file here is a module, so the dependencies
//! are linked once rather than once per file (cargo makes every top-level file of `tests/` its own binary).
//! `runtime.rs` stays a separate binary:
//! CoreCLR cannot be started twice in a process.

mod interop;
mod solution;
mod templates;
