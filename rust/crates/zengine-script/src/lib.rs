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

/// Desktop scripts compiled directly from a project use the host OS, without editor-only assemblies.
pub const HOST_SCRIPT_PLATFORM: &str = if cfg!(windows) { "WindowsStandalone64" } else { "LinuxStandalone64" };

/// Keep source runs and standalone script builds separate from the editor and from the other network role.
pub fn player_script_dir(project_root: &std::path::Path, server: bool) -> std::path::PathBuf {
    project_root.join("Library").join(if server { "ServerScriptAssemblies" } else { "ClientScriptAssemblies" })
}

/// Project and profile defines must not select the opposite role or enable both at once.
pub fn set_script_role(defines: &mut Vec<String>, server: bool) {
    defines.retain(|d| !matches!(d.trim(), "ZENGINE_CLIENT" | "ZENGINE_SERVER"));
    defines.push(if server { "ZENGINE_SERVER" } else { "ZENGINE_CLIENT" }.into());
}

/// Validate a disk cache before loading it or packing files from it. Only include DLLs this build produced.
pub fn player_script_files(
    dir: &std::path::Path,
    platform: &str,
    server: bool,
) -> Result<Vec<std::path::PathBuf>, String> {
    let path = dir.join("Assemblies.json");
    let role = if server { "server" } else { "client" };
    let invalid = || format!("Incomplete or mismatched {role} script build: {}", path.display());
    let manifest: zengine_core::Json =
        serde_json::from_slice(&std::fs::read(&path).map_err(|_| invalid())?).map_err(|_| invalid())?;
    if manifest["ok"] != true || manifest["platform"] != platform || manifest["role"] != role {
        return Err(invalid());
    }
    let mut files = Vec::new();
    for entry in manifest["assemblies"].as_array().ok_or_else(invalid)? {
        if entry["compiled"] != true {
            continue;
        }
        let name = entry["dll"].as_str().ok_or_else(invalid)?;
        if (entry["role"] != role && entry["role"] != "shared")
            || !name.ends_with(".dll")
            || name.contains(['/', '\\', ':'])
            || !dir.join(name).is_file()
        {
            return Err(invalid());
        }
        files.push(dir.join(name));
    }
    if !files.contains(&dir.join("Assembly-CSharp.dll")) {
        return Err(invalid());
    }
    Ok(files)
}
