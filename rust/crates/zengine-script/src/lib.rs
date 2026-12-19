//! ZEngine C# scripting: .NET hosting through hostfxr, the script system, script solutions and templates.
//!
//! - [`interop`]: the `#[repr(C)]` native <-> managed tables of `Interop.h` ([`NativeApi`], [`ManagedApi`]).
//! - [`runtime`]: hostfxr discovery and CoreCLR start-up, or the game library of a NativeAOT player
//!   ([`ManagedRuntime`]).
//! - [`system`]: [`ScriptSystem`], the script component lifecycle driven from the engine.
//! - [`solution`]: .sln / .slnx / .csproj generation for external IDEs.
//! - [`templates`]: new-script templates and `create_script_asset`.
//!
//! Scripts are compiled by Roslyn inside the managed runtime (`ManagedApi::compile_project`, reached through
//! [`ScriptSystem::compile_project`]); nothing here runs `dotnet build`.
//!
//! The engine supplies the native side of the interop table (the port of `ScriptBridge.cpp`) and passes it to
//! [`ScriptSystem::initialize`].

#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used))]

pub mod interop;
pub mod runtime;
pub mod solution;
pub mod system;
pub mod templates;

pub use interop::{INTEROP_VERSION, ManagedApi, NativeApi, PhysicsMessage, ScriptMessage};
#[cfg(target_os = "emscripten")]
pub use runtime::set_web_entry;
pub use runtime::{
    AOT_LIBRARY_LINUX, AOT_LIBRARY_WINDOWS, InitFn, ManagedRuntime, aot_library, bundled_dotnet_root, find_hostfxr,
    has_web_entry, runtime_bundle_files, target_runtime_bundle_files,
};
pub use solution::{
    CsprojSpec, ScriptSolutionFiles, build_csproj, build_csproj_default, build_sln, build_sln_single, build_slnx,
    project_guid, script_project_specs, script_solution_name, write_script_solution,
};
pub use system::{
    AnimationEventArgs, CollisionEvent, ScriptFieldInfo, ScriptSystem, ScriptableClass, UiEvent, call_managed,
    compile_diagnostics, compile_project_with, compile_result_diagnostics, find_scriptable,
};
pub use templates::{
    ScriptTemplate, create_from_template, create_script_asset, expand_script_template, script_templates,
};
