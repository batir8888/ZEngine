//! Opening scripts in an external IDE through the generated .sln / .slnx (C++ `ScriptIde.h` / `.cpp`): Visual Studio
//! (found with vswhere), Rider and VS Code; without one the file (or the solution) opens with its default
//! application.
//!
//! Visual Studio is driven through its COM automation model (`vs_automation`) on a worker thread: an instance that
//! already has the solution open is reused, otherwise devenv starts with the solution and the worker waits for it
//! to load; then the file opens, the caret goes to the line and the IDE comes to the front.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

use zengine_script::solution::{ScriptSolutionFiles, write_script_solution};

use crate::app::EditorApp;
use crate::platform;

#[derive(Default)]
pub struct State {}

/// The solution format of Project Settings > Editor (`ProjectSettings::script_solution`: "auto", "sln", "slnx").
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SolutionFormat {
    #[default]
    Auto,
    Sln,
    Slnx,
}

pub fn parse_solution_format(s: &str) -> SolutionFormat {
    match s {
        "sln" => SolutionFormat::Sln,
        "slnx" => SolutionFormat::Slnx,
        _ => SolutionFormat::Auto,
    }
}

pub fn solution_format_name(f: SolutionFormat) -> &'static str {
    match f {
        SolutionFormat::Sln => "sln",
        SolutionFormat::Slnx => "slnx",
        SolutionFormat::Auto => "auto",
    }
}

/// The installed Visual Studio (latest, prereleases included).
#[derive(Clone, Debug, Default)]
pub struct VisualStudio {
    pub devenv: PathBuf,
    pub major: i32,
    pub minor: i32,
    pub found: bool,
}

impl VisualStudio {
    /// .slnx needs Visual Studio 17.10 or later.
    pub fn supports_slnx(&self) -> bool {
        self.major > 17 || (self.major == 17 && self.minor >= 10)
    }
}

fn first_line(s: &str) -> String {
    s.lines().next().unwrap_or("").trim().to_string()
}

/// Visual Studio through vswhere (Windows; looked up once).
pub fn find_visual_studio() -> &'static VisualStudio {
    static VS: OnceLock<VisualStudio> = OnceLock::new();
    VS.get_or_init(|| {
        let mut v = VisualStudio::default();
        if !cfg!(windows) {
            return v;
        }
        let pf86 = zengine_platform::os::get_env("ProgramFiles(x86)");
        if pf86.is_empty() {
            return v;
        }
        let vswhere = Path::new(&pf86).join("Microsoft Visual Studio").join("Installer").join("vswhere.exe");
        if !vswhere.exists() {
            return v;
        }
        let query = |property: &str| {
            Command::new(&vswhere)
                .args([
                    "-latest",
                    "-prerelease",
                    "-products",
                    "*",
                    "-format",
                    "value",
                    "-nologo",
                    "-property",
                    property,
                ])
                .output()
                .map(|o| first_line(&String::from_utf8_lossy(&o.stdout)))
                .unwrap_or_default()
        };
        let exe = query("productPath");
        let ver = query("installationVersion");
        if exe.is_empty() || !Path::new(&exe).exists() {
            return v;
        }
        v.devenv = PathBuf::from(exe);
        let mut parts = ver.split('.').map(|p| p.parse::<i32>().unwrap_or(0));
        v.major = parts.next().unwrap_or(0);
        v.minor = parts.next().unwrap_or(0);
        v.found = true;
        v
    })
}

/// An executable by name: PATH first, then the usual install locations.
fn find_executable(names: &[&str], extra: &[PathBuf]) -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path) {
            for n in names {
                let p = dir.join(n);
                if p.is_file() {
                    return Some(p);
                }
            }
        }
    }
    extra.iter().find(|p| p.is_file()).cloned()
}

/// JetBrains Rider.
pub fn find_rider() -> Option<PathBuf> {
    if cfg!(windows) {
        let mut hits = Vec::new();
        let pf = zengine_platform::os::get_env("ProgramFiles");
        if !pf.is_empty()
            && let Ok(rd) = std::fs::read_dir(Path::new(&pf).join("JetBrains"))
        {
            for e in rd.flatten() {
                if !e.file_name().to_string_lossy().starts_with("JetBrains Rider") {
                    continue;
                }
                let exe = e.path().join("bin").join("rider64.exe");
                if exe.exists() {
                    hits.push(exe);
                }
            }
        }
        let la = zengine_platform::os::get_env("LOCALAPPDATA");
        if !la.is_empty() {
            let exe = Path::new(&la).join("Programs").join("Rider").join("bin").join("rider64.exe");
            if exe.exists() {
                hits.push(exe);
            }
        }
        hits.sort();
        return hits.pop();
    }
    let home = zengine_platform::os::home_directory();
    find_executable(
        &["rider", "rider.sh"],
        &[
            home.join(".local/share/JetBrains/Toolbox/scripts/rider"),
            "/snap/bin/rider".into(),
            "/opt/rider/bin/rider.sh".into(),
            "/usr/local/bin/rider".into(),
        ],
    )
}

/// Visual Studio Code.
pub fn find_vs_code() -> Option<PathBuf> {
    if cfg!(windows) {
        for (var, sub) in [("LOCALAPPDATA", "Programs"), ("ProgramFiles", "")] {
            let base = zengine_platform::os::get_env(var);
            if base.is_empty() {
                continue;
            }
            let mut p = PathBuf::from(base);
            if !sub.is_empty() {
                p.push(sub);
            }
            let exe = p.join("Microsoft VS Code").join("Code.exe");
            if exe.exists() {
                return Some(exe);
            }
        }
        return None;
    }
    find_executable(
        &["code", "codium", "code-insiders"],
        &["/usr/bin/code".into(), "/snap/bin/code".into(), "/usr/local/bin/code".into()],
    )
}

/// The solution `format` resolves to on this machine (Auto: .slnx when the installed Visual Studio supports it,
/// else .sln, which every IDE reads).
pub fn solution_for(files: &ScriptSolutionFiles, format: SolutionFormat) -> PathBuf {
    match format {
        SolutionFormat::Sln => files.sln.clone(),
        SolutionFormat::Slnx => files.slnx.clone(),
        SolutionFormat::Auto => {
            let vs = find_visual_studio();
            if vs.found && vs.supports_slnx() { files.slnx.clone() } else { files.sln.clone() }
        }
    }
}

/// The solution file for this project, after generating the project files (C++ `ResolveSolution`).
pub fn resolve_solution(project_root: &Path, managed_dir: &Path, format: SolutionFormat) -> PathBuf {
    let (files, _) = write_script_solution(project_root, managed_dir);
    solution_for(&files, format)
}

/// Rider's command line: the solution, then `--line N` and the file.
pub fn rider_args(solution: &Path, file: Option<&Path>, line: i32) -> Vec<String> {
    let mut args = vec![solution.to_string_lossy().into_owned()];
    if let Some(f) = file {
        if line > 0 {
            args.push("--line".into());
            args.push(line.to_string());
        }
        args.push(f.to_string_lossy().into_owned());
    }
    args
}

/// VS Code's command line: the project folder, then `-g file:line`.
pub fn vs_code_args(project_root: &Path, file: Option<&Path>, line: i32) -> Vec<String> {
    let mut args = vec![project_root.to_string_lossy().into_owned()];
    if let Some(f) = file {
        args.push("-g".into());
        let mut target = f.to_string_lossy().into_owned();
        if line > 0 {
            target += &format!(":{line}");
        }
        args.push(target);
    }
    args
}

fn spawn(exe: &Path, args: &[String]) -> bool {
    let refs: Vec<&str> = args.iter().map(String::as_str).collect();
    zengine_platform::os::spawn_detached(exe, &refs)
}

/// Opens `file` (a script, or None to only open the project) in the IDE with the project's solution, so that
/// IntelliSense sees every script and the ZEngine API. `line` is 1-based, 0 = none. Returns immediately.
pub fn open_in_ide(project_root: &Path, managed_dir: &Path, format: SolutionFormat, file: Option<&Path>, line: i32) {
    let (files, _) = write_script_solution(project_root, managed_dir);
    let vs = find_visual_studio();
    if vs.found {
        let solution = solution_for(&files, format);
        #[cfg(windows)]
        {
            let other = if solution == files.sln { &files.slnx } else { &files.sln };
            super::vs_automation::open_in_visual_studio(&vs.devenv, &solution, other, file, line);
            return;
        }
        #[cfg(not(windows))]
        {
            let args = match file {
                Some(f) => vec!["/Edit".to_string(), f.to_string_lossy().into_owned()],
                None => vec![solution.to_string_lossy().into_owned()],
            };
            if spawn(&vs.devenv, &args) {
                return;
            }
        }
    }
    // Rider and VS Code take the solution / folder and the file on the command line.
    if let Some(rider) = find_rider() {
        let solution = if format == SolutionFormat::Slnx { &files.slnx } else { &files.sln };
        if spawn(&rider, &rider_args(solution, file, line)) {
            return;
        }
    }
    if let Some(code) = find_vs_code()
        && spawn(&code, &vs_code_args(project_root, file, line))
    {
        return;
    }
    // No known IDE: the system default handles the script, or the solution when there is no script.
    platform::open_with_shell(file.unwrap_or(&files.sln));
}

impl EditorApp {
    /// The managed runtime folder the generated projects reference (next to the executable, or
    /// `ZENGINE_MANAGED_DIR`).
    pub fn ide_managed_dir(&self) -> PathBuf {
        let env = zengine_platform::os::get_env("ZENGINE_MANAGED_DIR");
        if env.is_empty() { self.exe_dir.join("managed") } else { PathBuf::from(env) }
    }

    /// Opens `file` at `line` (1-based, 0 = none) in the IDE, or only the solution when `file` is None.
    pub fn open_in_ide(&mut self, file: Option<&Path>, line: i32) {
        let format = parse_solution_format(&self.engine.settings().script_solution);
        let root = self.project_root.clone();
        open_in_ide(&root, &self.ide_managed_dir(), format, file, line);
    }
}
