//! The command manifest (`zengine commands --json`): built from the clap grammar plus the metadata below, so
//! options never drift from what the CLI parses. A test checks that every command has metadata.

use clap::{Arg, ArgAction, Command, CommandFactory};
use serde_json::{Map, json};
use zengine_core::Json;

use crate::cli::Cli;
use crate::exit::Kind;

/// How a command runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// Reads and writes project files directly (no editor, no .NET, no GPU).
    Offline,
    /// Runs zengine-editor / zengine-player as a child process.
    Batch,
    /// Starts a process and returns at once.
    Launch,
}

impl Mode {
    fn name(self) -> &'static str {
        match self {
            Mode::Offline => "offline",
            Mode::Batch => "batch",
            Mode::Launch => "launch",
        }
    }
}

pub struct Meta {
    pub path: &'static str,
    pub mode: Mode,
    /// Whether the command changes files of the project.
    pub writes: bool,
    /// Error kinds the command can end with (besides USAGE and INTERNAL, which every command can).
    pub errors: &'static [Kind],
}

use Kind::*;
use Mode::*;

const P: Kind = ProjectNotFound;

pub const META: &[Meta] = &[
    Meta { path: "version", mode: Offline, writes: false, errors: &[] },
    Meta { path: "commands", mode: Offline, writes: false, errors: &[] },
    Meta { path: "doctor", mode: Offline, writes: false, errors: &[ChecksFailed] },
    Meta { path: "completion", mode: Offline, writes: false, errors: &[] },
    Meta { path: "project new", mode: Offline, writes: true, errors: &[AlreadyExists] },
    Meta { path: "project info", mode: Offline, writes: false, errors: &[P, ProjectInvalid] },
    Meta { path: "project settings get", mode: Offline, writes: false, errors: &[P, ProjectInvalid, NotFound] },
    Meta {
        path: "project settings set",
        mode: Offline,
        writes: true,
        errors: &[P, ProjectInvalid, ProjectLocked, NotFound, ValidationFailed],
    },
    Meta { path: "project validate", mode: Offline, writes: false, errors: &[P, ValidationFailed] },
    Meta { path: "project upgrade", mode: Offline, writes: true, errors: &[P, ProjectInvalid, ProjectLocked] },
    Meta { path: "project clean", mode: Offline, writes: true, errors: &[P, ProjectLocked] },
    Meta { path: "project open", mode: Launch, writes: false, errors: &[P, ToolMissing] },
    Meta {
        path: "build",
        mode: Batch,
        writes: true,
        errors: &[P, ProjectInvalid, ProjectLocked, CompileErrors, BuildFailed, ToolMissing, Timeout],
    },
    Meta { path: "build report", mode: Offline, writes: false, errors: &[P, NotFound] },
    Meta { path: "build targets", mode: Offline, writes: false, errors: &[] },
    Meta {
        path: "test run",
        mode: Batch,
        writes: false,
        errors: &[P, ProjectInvalid, ProjectLocked, CompileErrors, TestsFailed, ToolMissing, Timeout],
    },
    Meta {
        path: "scripts exec",
        mode: Batch,
        writes: true,
        errors: &[P, ProjectLocked, CompileErrors, NotFound, RunFailed, ToolMissing, Timeout],
    },
    Meta { path: "run", mode: Batch, writes: false, errors: &[P, CompileErrors, RunFailed, ToolMissing, Timeout] },
    Meta {
        path: "editor script",
        mode: Batch,
        writes: false,
        errors: &[P, ProjectLocked, NotFound, RunFailed, ToolMissing, Timeout],
    },
];

#[cfg(test)]
pub fn meta(path: &str) -> Option<&'static Meta> {
    META.iter().find(|m| m.path == path)
}

/// The clap command at a space-separated path ("project settings set").
pub fn find_command<'a>(root: &'a Command, path: &str) -> Option<&'a Command> {
    let mut c = root;
    for part in path.split(' ') {
        c = c.get_subcommands().find(|s| s.get_name() == part)?;
    }
    Some(c)
}

fn arg_json(a: &Arg) -> Json {
    let takes_value = !matches!(
        a.get_action(),
        ArgAction::SetTrue | ArgAction::SetFalse | ArgAction::Count | ArgAction::Help | ArgAction::Version
    );
    let mut m = Map::new();
    m.insert("name".into(), json!(a.get_id().as_str()));
    if let Some(l) = a.get_long() {
        m.insert("long".into(), json!(format!("--{l}")));
    }
    if let Some(s) = a.get_short() {
        m.insert("short".into(), json!(format!("-{s}")));
    }
    m.insert("positional".into(), json!(a.is_positional()));
    m.insert("required".into(), json!(a.is_required_set()));
    m.insert("takesValue".into(), json!(takes_value));
    if matches!(a.get_action(), ArgAction::Append) {
        m.insert("repeatable".into(), json!(true));
    }
    if let Some(names) = a.get_value_names() {
        m.insert("valueName".into(), json!(names.iter().map(|n| n.as_str()).collect::<Vec<_>>().join(" ")));
    }
    let values: Vec<String> = a.get_possible_values().iter().map(|v| v.get_name().to_owned()).collect();
    if takes_value && !values.is_empty() {
        m.insert("values".into(), json!(values));
    }
    let defaults: Vec<String> = a.get_default_values().iter().map(|v| v.to_string_lossy().into_owned()).collect();
    if !defaults.is_empty() {
        m.insert("default".into(), json!(defaults.join(",")));
    }
    if let Some(env) = a.get_env() {
        m.insert("env".into(), json!(env.to_string_lossy()));
    }
    if let Some(h) = a.get_help() {
        m.insert("help".into(), json!(h.to_string()));
    }
    Json::Object(m)
}

fn own_args(c: &Command) -> Vec<Json> {
    c.get_arguments().filter(|a| !a.is_global_set() && !is_builtin(a)).map(arg_json).collect()
}

fn is_builtin(a: &Arg) -> bool {
    matches!(a.get_action(), ArgAction::Help | ArgAction::Version | ArgAction::HelpShort | ArgAction::HelpLong)
}

/// Every command, global option and exit code.
pub fn manifest() -> Json {
    let root = Cli::command();
    let globals: Vec<Json> =
        root.get_arguments().filter(|a| a.is_global_set() && !is_builtin(a)).map(arg_json).collect();
    let commands: Vec<Json> = META
        .iter()
        .filter_map(|m| {
            let c = find_command(&root, m.path)?;
            let mut errors: Vec<&str> = vec![Kind::Usage.token(), Kind::Internal.token()];
            errors.extend(m.errors.iter().map(|k| k.token()));
            Some(json!({
                "name": m.path,
                "summary": c.get_about().map(|s| s.to_string()).unwrap_or_default(),
                "mode": m.mode.name(),
                "writes": m.writes,
                "args": own_args(c),
                "errors": errors,
            }))
        })
        .collect();
    json!({
        "name": "zengine",
        "version": env!("CARGO_PKG_VERSION"),
        "output": {
            "formats": ["human", "json", "ndjson"],
            "envelope": {"ok": "bool", "command": "string", "data": "any", "errors": "[{code, message, file?, line?, col?, id?}]", "warnings": "[string]", "durationMs": "number"},
            "ndjson": "frames {type: log|progress, ...} then exactly one {type: result, ...envelope}",
        },
        "globalOptions": globals,
        "exitCodes": Kind::manifest(),
        "commands": commands,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Runnable clap commands: leaves, and groups that take arguments themselves (`build`).
    fn runnable(c: &Command, prefix: &str, out: &mut Vec<String>) {
        for s in c.get_subcommands() {
            if s.get_name() == "help" {
                continue;
            }
            let path = if prefix.is_empty() { s.get_name().to_owned() } else { format!("{prefix} {}", s.get_name()) };
            let has_subs = s.get_subcommands().any(|x| x.get_name() != "help");
            if !has_subs || s.get_arguments().any(|a| !a.is_global_set() && !is_builtin(a)) {
                out.push(path.clone());
            }
            runnable(s, &path, out);
        }
    }

    #[test]
    fn every_command_has_metadata() {
        let root = Cli::command();
        root.clone().debug_assert();
        let mut paths = Vec::new();
        runnable(&root, "", &mut paths);
        for p in &paths {
            assert!(meta(p).is_some(), "no registry entry for `{p}`");
        }
        for m in META {
            assert!(find_command(&root, m.path).is_some(), "registry entry `{}` is not a command", m.path);
            assert!(paths.contains(&m.path.to_owned()), "`{}` is not runnable", m.path);
        }
    }
}
