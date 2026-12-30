//! Worker threads (re-exported from `zengine-core`) and OS-specific thread priority helpers.

pub use zengine_core::jobs::JobSystem;

/// Lets the calling thread give way to the game's and the renderer's: work in the background that only wants what is left.
pub fn lower_thread_priority() {
    #[cfg(windows)]
    // SAFETY: the pseudo handle of the current thread is always valid.
    unsafe {
        use windows_sys::Win32::System::Threading::{
            GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL,
        };
        SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
    }
    #[cfg(target_os = "linux")]
    // SAFETY: only changes the niceness of the calling thread (on Linux it is per thread).
    unsafe {
        libc::setpriority(libc::PRIO_PROCESS, 0, 5);
    }
}
