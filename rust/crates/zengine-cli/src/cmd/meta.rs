//! `version`, `commands`, `doctor`, `completion`.

use std::path::{Path, PathBuf};

use clap::CommandFactory;
use serde_json::json;
use zengine_core::Json;
use zengine_project::{EDITOR_VERSION, PROJECT_FORMAT, VersionCheck, check_project_version, read_project_version};

use crate::cli::{Cli, Global};
use crate::exit::{CliError, CliResult, Kind};
use crate::output::Report;
use crate::project;
use crate::registry;
use crate::spawn::{self, Tool};

pub fn version() -> CliResult<Report> {
    let build = zengine_build::id();
    let data = json!({
        "cli": env!("CARGO_PKG_VERSION"),
        "build": build,
        "editor": EDITOR_VERSION,
        "projectFormat": PROJECT_FORMAT,
        "interopVersion": zengine_script::INTEROP_VERSION,
    });
    let human = format!(
        "zengine {} (build {build})\neditor {EDITOR_VERSION}, project format {PROJECT_FORMAT}, script interop {}",
        env!("CARGO_PKG_VERSION"),
        zengine_script::INTEROP_VERSION
    );
    Ok(Report::new(data).human(human))
}

pub fn commands() -> CliResult<Report> {
    let m = registry::manifest();
    let mut human = String::from("Commands (mode, writes):\n");
    human.extend(m["commands"].as_array().into_iter().flatten().map(|c| {
        format!(
            "  {:<24} {:<8} {}  {}\n",
            c["name"].as_str().unwrap_or(""),
            c["mode"].as_str().unwrap_or(""),
            if c["writes"].as_bool() == Some(true) { "w" } else { " " },
            c["summary"].as_str().unwrap_or("")
        )
    }));
    human += "\nExit codes:\n";
    human.extend(m["exitCodes"].as_array().into_iter().flatten().map(|e| {
        format!(
            "  {:>3} {:<18} {}{}\n",
            e["code"],
            e["token"].as_str().unwrap_or(""),
            e["description"].as_str().unwrap_or(""),
            if e["retryable"].as_bool() == Some(true) { " (retryable)" } else { "" }
        )
    }));
    human += "\nFull manifest with options: zengine commands --json";
    Ok(Report::new(m).human(human))
}

pub fn completion(shell: clap_complete::Shell) -> CliResult<Report> {
    let mut cmd = Cli::command();
    let mut buf = Vec::new();
    clap_complete::generate(shell, &mut cmd, "zengine", &mut buf);
    // The script itself is the output, whatever the format (it is meant to be piped into a file).
    use std::io::Write;
    let _ = std::io::stdout().write_all(&buf);
    std::process::exit(0);
}

struct Checks(Vec<Json>);

impl Checks {
    fn add(&mut self, name: &str, status: &str, detail: impl Into<String>) {
        self.0.push(json!({"name": name, "status": status, "detail": detail.into()}));
    }
}

/// The folder with ZEngine.dll the editor will use (`ZENGINE_MANAGED_DIR`, else `managed/` next to it).
pub(crate) fn managed_dir(editor: Option<&Path>) -> Option<PathBuf> {
    let env = std::env::var_os("ZENGINE_MANAGED_DIR").map(PathBuf::from).filter(|p| !p.as_os_str().is_empty());
    let dir = env.or_else(|| editor.and_then(Path::parent).map(|d| d.join("managed")))?;
    dir.join("ZEngine.dll").is_file().then_some(dir)
}

pub fn doctor(g: &Global) -> CliResult<Report> {
    let mut c = Checks(Vec::new());
    let editor = spawn::find_tool(Tool::Editor, g.editor.as_deref());
    match &editor {
        Ok(p) => c.add("editor", "ok", p.display().to_string()),
        Err(e) => c.add("editor", "fail", e.message.clone()),
    }
    match spawn::find_tool(Tool::Player, g.player.as_deref()) {
        Ok(p) => c.add("player", "ok", p.display().to_string()),
        Err(e) => c.add("player", "fail", e.message.clone()),
    }
    match zengine_script::find_hostfxr() {
        Some(p) => c.add("dotnet", "ok", format!("hostfxr: {}", p.display())),
        None => c.add("dotnet", "fail", "No .NET runtime (hostfxr) found: C# scripts cannot run; install .NET 11"),
    }
    match managed_dir(editor.as_ref().ok().map(PathBuf::as_path)) {
        Some(d) => c.add("managed", "ok", d.display().to_string()),
        None => c.add(
            "managed",
            "fail",
            "ZEngine.dll not found in ZENGINE_MANAGED_DIR or managed/ next to the editor: scripting is disabled \
             (dotnet publish managed/ZEngine/ZEngine.csproj, see README)",
        ),
    }
    let dxc = zengine_render::dxc::dxc_path();
    if dxc.is_file() || spawn::which(&dxc.to_string_lossy()).is_some() {
        c.add("dxc", "ok", dxc.display().to_string());
    } else {
        c.add("dxc", "fail", "DirectX Shader Compiler not found: run scripts/fetch-dxc.ps1 or set ZENGINE_DXC");
    }
    let mut project_json = Json::Null;
    if let Ok(root) = project::find(g.project.as_deref()) {
        let v = read_project_version(&root);
        match check_project_version(&v) {
            VersionCheck::Same => c.add("project version", "ok", format!("{} (format {})", v.editor_version, v.format)),
            VersionCheck::Older => {
                c.add("project version", "warn", "Saved by an older editor: zengine project upgrade")
            }
            VersionCheck::Newer => c.add("project version", "fail", "Saved by a newer editor"),
        }
        match project::editor_pid(&root) {
            None => c.add("project lock", "ok", "No editor has the project open"),
            Some(pid) => c.add(
                "project lock",
                "warn",
                format!("Open in an editor (process {pid}): batch commands will refuse to run"),
            ),
        }
        let dll = root.join("Library").join("ScriptAssemblies").join("Assembly-CSharp.dll");
        if dll.is_file() {
            c.add("scripts", "ok", "Library/ScriptAssemblies/Assembly-CSharp.dll present");
        } else {
            c.add("scripts", "warn", "No compiled scripts yet (the player and the editor compile them on start)");
        }
        project_json = json!(root.display().to_string());
    }
    let failed = c.0.iter().filter(|x| x["status"] == "fail").count();
    let human: String =
        c.0.iter()
            .map(|x| {
                let mark = match x["status"].as_str() {
                    Some("ok") => "ok  ",
                    Some("warn") => "warn",
                    _ => "FAIL",
                };
                format!("[{mark}] {:<16} {}\n", x["name"].as_str().unwrap_or(""), x["detail"].as_str().unwrap_or(""))
            })
            .collect();
    let data = json!({"project": project_json, "checks": c.0});
    if failed > 0 {
        return Err(CliError::new(Kind::ChecksFailed, format!("{failed} check(s) failed"))
            .with_data(data)
            .with_human(human));
    }
    Ok(Report::new(data).human(human))
}
