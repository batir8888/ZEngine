//! Ordinary builds get their git id here. Windows distributions stamp the final copies instead.

#[allow(dead_code)]
#[path = "../../build-support/exe_info.rs"]
mod exe_info;

fn main() {
    exe_info::emit_build_id();
}
