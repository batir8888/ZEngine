//! The integration tests of zengine-editor in one executable: each file here is a module, so the dependencies
//! are linked once rather than once per file (cargo makes every top-level file of `tests/` its own binary).
//! `scripting_tools.rs` stays a separate binary:
//! CoreCLR cannot be started twice in a process.

mod anim_graph_tiles;
mod app;
mod commands;
mod core_panels;
mod dock;
mod exit;
mod frame_debugger;
mod gui;
mod lighting;
mod scene_views;
mod theme;
mod tools;
mod widgets;
