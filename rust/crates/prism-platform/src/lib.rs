//! Prism Engine — platform layer.
//!
//! Port of Os, Platform / PlatformSDL, Jobs, Profiler, DirectoryWatcher, Crash and Http. The Win32 and SDL3
//! window layers are replaced by one winit window; input keeps the engine's Win32 virtual-key codes on every
//! platform, so scripts and the editor see the same key numbers as before.

pub mod crash;
pub mod frame_limiter;
pub mod http;
pub mod input;
pub mod jobs;
pub mod keys;
pub mod os;
pub mod profiler;
pub mod watcher;
pub mod window;

pub use frame_limiter::FrameLimiter;
pub use input::{InputEvent, InputState, PenState, PointerSample, TouchPhase, TouchPoint};
pub use jobs::JobSystem;
pub use profiler::Profiler;
pub use watcher::DirectoryWatcher;
pub use window::Window;
/// The window system crate, for code that handles raw window events ([`window::MessageHook`]: the editor's UI).
pub use winit;
