//! ZEngine Editor executable (C++ `main.cpp`): `zengine-editor [project] [options]`.

zengine_platform::prefer_discrete_gpu!();

/// mimalloc: faster small allocations than the system heap (frame-time temporaries, strings, maps).
#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

fn main() {
    zengine_platform::os::require_supported_cpu();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let code = zengine_editor::main_with_args(args);
    zengine_core::log::flush(); // process::exit skips the log writer
    std::process::exit(code);
}
