//! Shared helpers of the tests that run C# scripts through the bridge.
//!
//! PrismEngine.dll comes from `PRISM_MANAGED_DIR` or is built with `dotnet build`; without .NET the tests are
//! skipped. CoreCLR cannot be started twice in a process, so each test file has a single test that starts it.

#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::process::Command;

use prism_engine::Engine;
use prism_script::find_hostfxr;

/// The folder with PrismEngine.dll, or None (with a message) when .NET is not available.
pub fn managed_dir() -> Option<PathBuf> {
    let dir = if let Some(dir) = std::env::var_os("PRISM_MANAGED_DIR").map(PathBuf::from) {
        dir.join("PrismEngine.dll").exists().then_some(dir)
    } else {
        build_managed()
    }?;
    if find_hostfxr().is_none() {
        eprintln!("skipped: hostfxr not found (no .NET runtime installed)");
        return None;
    }
    Some(dir)
}

fn build_managed() -> Option<PathBuf> {
    let csproj = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../managed/PrismEngine/PrismEngine.csproj");
    if !csproj.exists() {
        eprintln!("skipped: {} not found", csproj.display());
        return None;
    }
    let out = Path::new(env!("CARGO_TARGET_TMPDIR")).join("prism-managed-engine");
    let status = Command::new("dotnet")
        .arg("build")
        .arg(&csproj)
        .args(["-c", "Release", "-o"])
        .arg(&out)
        .args(["--nologo", "-v:minimal"])
        .env("DOTNET_CLI_TELEMETRY_OPTOUT", "1")
        .env("DOTNET_NOLOGO", "1")
        .status();
    match status {
        Ok(s) if s.success() => Some(out),
        Ok(s) => {
            eprintln!("skipped: dotnet build of PrismEngine failed ({s})");
            None
        }
        Err(e) => {
            eprintln!("skipped: dotnet is not available ({e})");
            None
        }
    }
}

pub fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

/// Names of the scene's objects, in creation order.
pub fn names(e: &Engine) -> Vec<String> {
    let s = e.scene().borrow();
    s.objects().iter().filter_map(|&g| s.get(g).map(|o| o.name.clone())).collect()
}

/// An object with exactly this name exists (active or not).
pub fn has(e: &Engine, name: &str) -> bool {
    names(e).iter().any(|n| n == name)
}

/// The last object whose name starts with `prefix` ("" when there is none).
pub fn named(e: &Engine, prefix: &str) -> String {
    names(e).into_iter().rfind(|n| n.starts_with(prefix)).unwrap_or_default()
}

pub fn tick(e: &Engine, n: usize, dt: f32) {
    for _ in 0..n {
        e.tick(dt);
    }
}

/// Log lines containing `needle`.
pub fn log_count(needle: &str) -> usize {
    prism_core::log::snapshot().iter().filter(|e| e.message.contains(needle)).count()
}
