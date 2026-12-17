//! Error kinds: the stable string token an agent branches on, and the exit code of the `zengine` CLI. The control
//! server sends them in the `data` of JSON-RPC errors, so a live command fails exactly as the offline one.
//!
//! Tokens are never renamed. Exit codes say what happened and whether retrying can help (`retryable`).

use serde_json::{Map, json};
use zengine_core::Json;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Internal,
    Usage,
    ProjectNotFound,
    ProjectInvalid,
    ProjectLocked,
    CompileErrors,
    TestsFailed,
    BuildFailed,
    Unreachable,
    Timeout,
    ValidationFailed,
    NotFound,
    AlreadyExists,
    ToolMissing,
    RunFailed,
    ChecksFailed,
    ResolveFailed,
    RemoteDisabled,
    UnsavedChanges,
    Conflict,
}

impl Kind {
    pub const ALL: [Kind; 20] = [
        Kind::Internal,
        Kind::Usage,
        Kind::ProjectNotFound,
        Kind::ProjectInvalid,
        Kind::ProjectLocked,
        Kind::CompileErrors,
        Kind::TestsFailed,
        Kind::BuildFailed,
        Kind::Unreachable,
        Kind::Timeout,
        Kind::ValidationFailed,
        Kind::NotFound,
        Kind::AlreadyExists,
        Kind::ToolMissing,
        Kind::RunFailed,
        Kind::ChecksFailed,
        Kind::ResolveFailed,
        Kind::RemoteDisabled,
        Kind::UnsavedChanges,
        Kind::Conflict,
    ];

    pub fn token(self) -> &'static str {
        match self {
            Kind::Internal => "INTERNAL",
            Kind::Usage => "USAGE",
            Kind::ProjectNotFound => "PROJECT_NOT_FOUND",
            Kind::ProjectInvalid => "PROJECT_INVALID",
            Kind::ProjectLocked => "PROJECT_LOCKED",
            Kind::CompileErrors => "COMPILE_ERRORS",
            Kind::TestsFailed => "TESTS_FAILED",
            Kind::BuildFailed => "BUILD_FAILED",
            Kind::Unreachable => "UNREACHABLE",
            Kind::Timeout => "TIMEOUT",
            Kind::ValidationFailed => "VALIDATION_FAILED",
            Kind::NotFound => "NOT_FOUND",
            Kind::AlreadyExists => "ALREADY_EXISTS",
            Kind::ToolMissing => "TOOL_MISSING",
            Kind::RunFailed => "RUN_FAILED",
            Kind::ChecksFailed => "CHECKS_FAILED",
            Kind::ResolveFailed => "RESOLVE_FAILED",
            Kind::RemoteDisabled => "REMOTE_DISABLED",
            Kind::UnsavedChanges => "UNSAVED_CHANGES",
            Kind::Conflict => "CONFLICT",
        }
    }

    pub fn exit_code(self) -> i32 {
        match self {
            Kind::Internal
            | Kind::AlreadyExists
            | Kind::ToolMissing
            | Kind::RunFailed
            | Kind::ChecksFailed
            | Kind::ResolveFailed
            | Kind::UnsavedChanges => 1,
            Kind::Usage => 2,
            Kind::ProjectNotFound | Kind::ProjectInvalid => 3,
            Kind::ProjectLocked => 4,
            Kind::CompileErrors => 5,
            Kind::TestsFailed => 6,
            Kind::BuildFailed => 7,
            Kind::Unreachable | Kind::RemoteDisabled => 8,
            Kind::Timeout => 9,
            Kind::ValidationFailed => 10,
            Kind::NotFound => 11,
            Kind::Conflict => 12,
        }
    }

    /// Whether running the same command again (unchanged) may succeed.
    pub fn retryable(self) -> bool {
        matches!(self, Kind::Unreachable | Kind::Timeout | Kind::Conflict)
    }

    /// The kind with this token ([`Kind::token`]); `INTERNAL` for an unknown one.
    pub fn from_token(token: &str) -> Kind {
        Kind::ALL.into_iter().find(|k| k.token() == token).unwrap_or(Kind::Internal)
    }

    pub fn description(self) -> &'static str {
        match self {
            Kind::Internal => "Unexpected failure of the CLI or the engine (see the message and the log)",
            Kind::Usage => "Invalid command line: unknown command or option, missing or malformed value",
            Kind::ProjectNotFound => "No project at --project / ZENGINE_PROJECT / the current folder or its parents",
            Kind::ProjectInvalid => "The project is damaged or was saved by a newer editor",
            Kind::ProjectLocked => {
                "The project is open in an editor; close it first (scene, prefab, asset and settings writes go \
                 through the editor instead when its control server runs)"
            }
            Kind::CompileErrors => "C# scripts (or shaders) do not compile; diagnostics are in errors[]",
            Kind::TestsFailed => "Tests ran and some failed",
            Kind::BuildFailed => "The player build failed",
            Kind::Unreachable => "The editor or player did not answer",
            Kind::Timeout => "The operation did not finish within --timeout",
            Kind::ValidationFailed => "Validation found errors (listed in data)",
            Kind::NotFound => "A named object, asset, setting or method does not exist",
            Kind::AlreadyExists => "The target already exists",
            Kind::ToolMissing => "zengine-editor / zengine-player was not found (use --editor / --player)",
            Kind::RunFailed => "The editor or the game exited with an error",
            Kind::ChecksFailed => "`zengine doctor` found a failing check",
            Kind::ResolveFailed => "Packages/manifest.json could not be resolved (the previous manifest was restored)",
            Kind::RemoteDisabled => {
                "The editor is open but its control server is off (start it with --remote, or enable Preferences > \
                 Allow local agents)"
            }
            Kind::UnsavedChanges => "The editor has unsaved changes (save them, or pass --save / --force)",
            Kind::Conflict => "Optimistic concurrency or scope conflict (re-read the current state and retry)",
        }
    }

    pub fn manifest() -> Json {
        let mut by_code: Vec<Json> = Kind::ALL
            .iter()
            .map(|k| {
                json!({"code": k.exit_code(), "token": k.token(), "retryable": k.retryable(), "description": k.description()})
            })
            .collect();
        by_code.insert(0, json!({"code": 0, "token": null, "retryable": false, "description": "Success"}));
        by_code.push(json!({"code": 130, "token": null, "retryable": false, "description": "Interrupted (Ctrl+C)"}));
        Json::Array(by_code)
    }
}

/// A compiler diagnostic: `path(line,col): error ID: message` (C# Roslyn, DXC).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Diag {
    pub severity: String,
    pub file: String,
    pub line: u32,
    pub col: u32,
    pub id: String,
    pub message: String,
}

impl Diag {
    pub fn to_json(&self) -> Json {
        json!({
            "severity": self.severity,
            "file": self.file,
            "line": self.line,
            "col": self.col,
            "id": self.id,
            "message": self.message,
        })
    }

    pub fn from_json(j: &Json) -> Diag {
        let s = |k: &str| j.get(k).and_then(Json::as_str).unwrap_or("").to_owned();
        let n = |k: &str| j.get(k).and_then(Json::as_u64).unwrap_or(0) as u32;
        Diag {
            severity: s("severity"),
            file: s("file"),
            line: n("line"),
            col: n("col"),
            id: s("id"),
            message: s("message"),
        }
    }
}

/// Diagnostics in `text`, one per line: `path(line,col): error|warning ID: message`.
pub fn parse_diagnostics(text: &str) -> Vec<Diag> {
    text.lines().filter_map(parse_diagnostic).collect()
}

fn parse_diagnostic(line: &str) -> Option<Diag> {
    let line = line.trim();
    let close = line.find("): ")?;
    let open = line[..close].rfind('(')?;
    let (l, c) = line[open + 1..close].split_once(',')?;
    let (l, c) = (l.trim().parse().ok()?, c.trim().parse().ok()?);
    let rest = &line[close + 3..];
    let (severity, rest) = rest.split_once(' ')?;
    if severity != "error" && severity != "warning" {
        return None;
    }
    let (id, message) = rest.split_once(": ")?;
    if id.contains(' ') {
        return None;
    }
    Some(Diag {
        severity: severity.into(),
        file: line[..open].trim().into(),
        line: l,
        col: c,
        id: id.into(),
        message: message.trim().into(),
    })
}

#[derive(Debug)]
pub struct CliError {
    pub kind: Kind,
    pub message: String,
    pub diagnostics: Vec<Diag>,
    /// What the command found before failing (test results, build report, validation issues...).
    pub data: Option<Box<Json>>,
    /// Text printed before the error line in `human` output (else `data` as a list).
    pub human: Option<String>,
}

impl CliError {
    pub fn new(kind: Kind, message: impl Into<String>) -> Self {
        CliError { kind, message: message.into(), diagnostics: Vec::new(), data: None, human: None }
    }

    pub fn with_data(mut self, data: Json) -> Self {
        self.data = Some(Box::new(data));
        self
    }

    pub fn with_human(mut self, text: impl Into<String>) -> Self {
        self.human = Some(text.into());
        self
    }

    pub fn with_diagnostics(mut self, d: Vec<Diag>) -> Self {
        self.diagnostics = d;
        self
    }

    /// The `errors` array of the envelope: the error itself, then each error diagnostic with its location.
    pub fn errors_json(&self) -> Json {
        let mut v = vec![json!({"code": self.kind.token(), "message": self.message})];
        for d in self.diagnostics.iter().filter(|d| d.severity == "error") {
            let mut e = Map::new();
            e.insert("code".into(), json!(self.kind.token()));
            e.insert("message".into(), json!(d.message));
            e.insert("file".into(), json!(d.file));
            e.insert("line".into(), json!(d.line));
            e.insert("col".into(), json!(d.col));
            e.insert("id".into(), json!(d.id));
            v.push(Json::Object(e));
        }
        Json::Array(v)
    }
}

pub type CliResult<T> = Result<T, CliError>;

pub fn err<T>(kind: Kind, message: impl Into<String>) -> CliResult<T> {
    Err(CliError::new(kind, message))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diagnostics() {
        let d = parse_diagnostics(
            "Scripts do not compile:\nAssets/Scripts/A.cs(12,5): error CS1002: ; expected\n\
             Assets/Scripts/B.cs(3,1): warning CS0168: The variable 'x' is declared but never used\nnot (1,2): one",
        );
        assert_eq!(d.len(), 2);
        assert_eq!(d[0].file, "Assets/Scripts/A.cs");
        assert_eq!((d[0].line, d[0].col), (12, 5));
        assert_eq!(d[0].id, "CS1002");
        assert_eq!(d[0].message, "; expected");
        assert_eq!(d[1].severity, "warning");
        assert_eq!(Diag::from_json(&d[0].to_json()), d[0]);
    }

    #[test]
    fn tokens_round_trip() {
        for k in Kind::ALL {
            assert_eq!(Kind::from_token(k.token()), k);
        }
        assert_eq!(Kind::from_token("NO_SUCH"), Kind::Internal);
    }
}
