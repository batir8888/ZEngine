//! Emits `ZENGINE_BUILD` from git (only this tiny crate rebuilds when `HEAD` moves).

#[allow(dead_code)]
#[path = "../../build-support/exe_info.rs"]
mod exe_info;

fn main() {
    exe_info::emit_build_id();
}
