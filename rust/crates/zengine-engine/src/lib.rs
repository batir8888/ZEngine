//! ZEngine runtime (C++ Engine.h / Engine.cpp, TestSession, Bench): project settings, scene and play
//! mode, and the frame loop over every system.
//!
//! # Ownership
//!
//! [`Engine::new`] returns an `Rc<Engine>`; every method takes `&self`. The engine owns the asset database, the
//! scene and every system, each behind its own `RefCell` (`engine.scene()`, `engine.db()`, `engine.physics()`,
//! `engine.audio()`, `engine.animation()`, `engine.navigation()`, `engine.physics_2d()`, `engine.ui()`); the
//! script system is shared (`engine.scripts()`, interior mutability of its own). Time, screen and input fields
//! are public `Cell`s (`engine.time_scale.set(0.5)`).
//!
//! The reason is the C# bridge: while managed code runs (Update, FixedUpdate, physics and UI callbacks ...), it
//! calls the bridge's `extern "C"` functions, which reach the engine again. So the engine never holds a borrow
//! of the scene or of a system across a call into managed code, and bridge functions borrow what they need for
//! the duration of the call. UI Toolkit document callbacks run while the documents are taken out of the
//! `UiSystem` (`build_ui`, `tick`); a bridge function that needs a document's panel uses
//! `zengine_ui::document_root(component)`, not `engine.ui()`.
//!
//! # The C# bridge
//!
//! C++ reached everything through `Engine::Get()`. Here the thread's current engine is [`Engine::current`]
//! (set by [`Engine::new`] and [`Engine::initialize`], or [`Engine::make_current`]). The [`bridge`] module (port of
//! ScriptBridge.cpp and UITKBridge.cpp) implements every function of the native table; [`native_api`] is what
//! managed code gets unless [`EngineConfig::native_api`] supplies another table ([`minimal_native_api`] is a stub
//! table for tests: logging, time, quit, screen size, scene loading). The bridge releases what scripts created
//! (C++ `UITKBridgeReset`) through a reset hook every engine registers ([`Engine::add_reset_hook`]). The editor
//! plugs its GUI and services in with [`bridge::set_editor_hooks`], the owner of the renderer registers it for
//! compute shaders with [`bridge::set_renderer`].

#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used))]

mod bench;
pub mod bridge;
mod cameras;
mod engine;
mod native;
mod scaffold;
mod settings;
mod test_session;

pub use bench::BenchRecorder;
pub use bridge::native_api;
pub use cameras::{CameraPass, camera_passes, display_has_camera, draw_camera_passes};
pub use engine::{
    DebugLine, Engine, EngineConfig, LoadedScene, PlayState, ResetHook, ScriptTarget, find_main_camera,
    hash_script_sources,
};
pub use native::minimal_native_api;
pub use scaffold::{
    create_multiplayer_project, create_project_from_template, create_project_on_disk, is_project_directory,
};
pub use settings::{
    ANTIALIASING_NAMES, BUILTIN_TAGS, BuildProfile, BuildScene, FULLSCREEN_MODE_NAMES, ProjectSettings, QualityProfile,
    UPSCALING_NAMES,
};
pub use test_session::{TestResult, TestSession};
