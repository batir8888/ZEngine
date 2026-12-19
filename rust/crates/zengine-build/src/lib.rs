//! The git build identifier (`533, 7ea07e2, 2026-11-30`), kept in a tiny crate with a non-inline accessor so moving
//! `HEAD` keeps `.rmeta` identical and does not recompile `zengine-editor`, `zengine-player` or `zengine-cli`.

#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used))]

/// The commit the engine is built from, as in `533, 7ea07e2, 2026-11-30` (`unknown` without git).
#[inline(never)]
pub fn id() -> &'static str {
    env!("ZENGINE_BUILD")
}
