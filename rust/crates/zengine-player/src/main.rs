//! ZEngine Player executable: see the `zengine_player` library.

use std::process::ExitCode;

zengine_platform::prefer_discrete_gpu!();

/// mimalloc: faster small allocations than the system heap (frame-time temporaries, strings, maps). Web builds keep
/// Emscripten's allocator.
#[cfg(not(target_os = "emscripten"))]
#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

fn main() -> ExitCode {
    // The game runs on a thread of its own, so that thread's locals (the gamepad poller of zengine-platform's input)
    // are dropped while the process is intact. Dropped at process exit instead, they would join a poller thread
    // Windows has already stopped, and abort. macOS needs the window on the main thread.
    #[cfg(not(any(target_os = "macos", target_os = "emscripten")))]
    let code = std::thread::Builder::new()
        .name("zengine-player".into())
        .stack_size(8 << 20)
        .spawn(zengine_player::player_main)
        .map_or(101, |h| h.join().unwrap_or(101));
    // macOS needs the window on the main thread; web builds have only that thread.
    #[cfg(any(target_os = "macos", target_os = "emscripten"))]
    let code = zengine_player::player_main();
    ExitCode::from(code as u8)
}
