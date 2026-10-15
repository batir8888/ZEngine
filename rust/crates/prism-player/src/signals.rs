//! Ctrl+C / SIGTERM for the dedicated server (C++ `OnConsoleCtrl` / `OnSignal`): the handler only raises a flag the
//! server loop polls. Declared directly against kernel32 / libc, which std links anyway.

use std::sync::atomic::{AtomicBool, Ordering};

static STOP: AtomicBool = AtomicBool::new(false);

/// True once Ctrl+C (or SIGTERM) arrived, or [`request_stop`] was called.
pub fn stop_requested() -> bool {
    STOP.load(Ordering::SeqCst)
}

/// Asks a running server loop to stop after its current tick.
pub fn request_stop() {
    STOP.store(true, Ordering::SeqCst);
}

/// Clears the flag (a new server run starts).
pub fn reset_stop() {
    STOP.store(false, Ordering::SeqCst);
}

#[cfg(windows)]
pub fn install() {
    unsafe extern "system" fn on_console_ctrl(_kind: u32) -> i32 {
        request_stop();
        1
    }
    unsafe extern "system" {
        fn SetConsoleCtrlHandler(handler: Option<unsafe extern "system" fn(u32) -> i32>, add: i32) -> i32;
    }
    // SAFETY: registers a handler that only stores to an atomic.
    unsafe { SetConsoleCtrlHandler(Some(on_console_ctrl), 1) };
}

#[cfg(unix)]
pub fn install() {
    use std::ffi::c_int;
    extern "C" fn on_signal(_sig: c_int) {
        request_stop();
    }
    unsafe extern "C" {
        fn signal(sig: c_int, handler: usize) -> usize;
    }
    const SIGINT: c_int = 2;
    const SIGTERM: c_int = 15;
    // SAFETY: the handler only stores to an atomic, which is async-signal-safe.
    unsafe {
        signal(SIGINT, on_signal as extern "C" fn(c_int) as usize);
        signal(SIGTERM, on_signal as extern "C" fn(c_int) as usize);
    }
}

#[cfg(not(any(windows, unix)))]
pub fn install() {}
