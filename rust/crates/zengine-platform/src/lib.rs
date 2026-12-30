//! ZEngine — platform layer.
//!
//! Port of Os, Platform / PlatformSDL, Jobs, Profiler, DirectoryWatcher, Crash and Http. The Win32 and SDL3
//! window layers are replaced by one winit window; input keeps the engine's Win32 virtual-key codes on every
//! platform, so scripts and the editor see the same key numbers as before.

#![cfg_attr(not(test), deny(clippy::unwrap_used))]

pub mod crash;
pub mod frame_limiter;
pub mod http;
pub mod input;
pub mod jobs;
pub mod keys;
pub mod os;
pub mod profiler;
pub mod wake;
pub mod watcher;
#[cfg(not(target_os = "emscripten"))]
pub mod window;
/// Web builds: the page's canvas through Emscripten's HTML5 API.
#[cfg(target_os = "emscripten")]
#[path = "window_web.rs"]
pub mod window;

pub use frame_limiter::FrameLimiter;
pub use input::{InputEvent, InputState, PenState, PointerSample, TouchPhase, TouchPoint};
pub use jobs::{JobSystem, lower_thread_priority};
pub use keys::Key;
pub use profiler::Profiler;
pub use wake::WakeSignal;
pub use watcher::DirectoryWatcher;
pub use window::Window;

/// Window presentation mode matching `ZEngine.FullScreenMode`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(i32)]
pub enum FullScreenMode {
    /// Exclusive hardware fullscreen switching the monitor's video mode.
    ExclusiveFullScreen = 0,
    /// Borderless fullscreen window covering the monitor at desktop resolution.
    FullScreenWindow = 1,
    /// Maximized window with title bar and borders.
    MaximizedWindow = 2,
    /// Standard resizable window.
    #[default]
    Windowed = 3,
}

impl FullScreenMode {
    pub fn from_i32(v: i32) -> Self {
        match v {
            0 => Self::ExclusiveFullScreen,
            1 => Self::FullScreenWindow,
            2 => Self::MaximizedWindow,
            _ => Self::Windowed,
        }
    }

    pub fn is_fullscreen(self) -> bool {
        matches!(self, Self::ExclusiveFullScreen | Self::FullScreenWindow)
    }
}

/// Supported monitor display resolution and refresh rate (Hz).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DisplayResolution {
    pub width: u32,
    pub height: u32,
    pub refresh_rate: u32,
}
/// The window system crate, for code that handles raw window events ([`window::MessageHook`]: the editor's UI).
#[cfg(not(target_os = "emscripten"))]
pub use winit;

/// Hybrid-graphics laptops (NVIDIA Optimus, AMD PowerXpress): asks the driver to run the process on the discrete
/// GPU. The drivers look for these variables among the executable's exports, so the macro goes in the binary crate's
/// `main.rs` and its `build.rs` exports them (`/EXPORT:` on MSVC). The C++ engine got the same through D3D11 on the
/// high-performance DXGI adapter; with Vulkan the driver otherwise profiles the process as an integrated-GPU one.
#[macro_export]
macro_rules! prefer_discrete_gpu {
    () => {
        #[cfg(windows)]
        #[allow(non_upper_case_globals)]
        #[unsafe(no_mangle)]
        #[used]
        pub static NvOptimusEnablement: u32 = 1;
        #[cfg(windows)]
        #[allow(non_upper_case_globals)]
        #[unsafe(no_mangle)]
        #[used]
        pub static AmdPowerXpressRequestHighPerformance: i32 = 1;
    };
}
