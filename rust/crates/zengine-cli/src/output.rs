//! Output contract: stdout carries only the result, logs and progress go to stderr.
//!
//! - `json`: one envelope `{ok, command, data, errors, warnings, durationMs}`, also on failure (`ok: false`).
//! - `ndjson`: `{"type":"log",...}` frames while the command runs, always closed by `{"type":"result",...envelope}`.
//! - `human`: readable text on stdout, `error[TOKEN]: ...` and warnings on stderr.

use std::io::Write;
use std::time::Instant;

use serde_json::json;
use zengine_core::Json;

use crate::exit::{CliError, CliResult};

#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum Format {
    Human,
    Json,
    Ndjson,
}

/// A command's successful result.
#[derive(Debug, Default)]
pub struct Report {
    pub data: Json,
    pub warnings: Vec<String>,
    /// Text for `human`; `None` prints `data` as an indented list.
    pub human: Option<String>,
}

impl Report {
    pub fn new(data: Json) -> Self {
        Report { data, ..Default::default() }
    }

    pub fn human(mut self, text: impl Into<String>) -> Self {
        self.human = Some(text.into());
        self
    }

    pub fn warnings(mut self, w: Vec<String>) -> Self {
        self.warnings = w;
        self
    }
}

pub struct Out {
    pub format: Format,
    pub quiet: bool,
    pub command: String,
    start: Instant,
}

impl Out {
    pub fn new(format: Format, quiet: bool, command: String) -> Self {
        Out { format, quiet, command, start: Instant::now() }
    }

    /// A log line of the CLI or of a child process (`level`: info, warning, error, exception).
    pub fn log(&self, level: &str, text: &str) {
        match self.format {
            Format::Ndjson => {
                let frame = json!({"type": "log", "level": level, "message": text});
                let mut o = std::io::stdout().lock();
                let _ = writeln!(o, "{frame}");
                let _ = o.flush();
            }
            _ if self.quiet && level != "error" && level != "exception" => {}
            _ => {
                let mut e = std::io::stderr().lock();
                let _ = writeln!(e, "{text}");
            }
        }
    }

    /// Progress of the CLI itself ("Building...").
    pub fn progress(&self, text: &str) {
        if self.format == Format::Human && !self.quiet {
            eprintln!("{text}");
        } else if self.format == Format::Ndjson {
            let frame = json!({"type": "progress", "message": text});
            println!("{frame}");
        }
    }

    /// Prints the result and returns the process exit code.
    pub fn finish(&self, result: CliResult<Report>) -> i32 {
        let ms = self.start.elapsed().as_millis() as u64;
        let engine = engine_messages();
        let mut result = result;
        if let Ok(r) = &mut result {
            r.warnings.extend(engine.iter().cloned());
        }
        let (code, envelope) = match &result {
            Ok(r) => (
                0,
                json!({
                    "ok": true,
                    "command": self.command,
                    "data": r.data,
                    "errors": [],
                    "warnings": r.warnings,
                    "durationMs": ms,
                }),
            ),
            Err(e) => (
                e.kind.exit_code(),
                json!({
                    "ok": false,
                    "command": self.command,
                    "data": e.data.as_deref().cloned().unwrap_or(Json::Null),
                    "errors": e.errors_json(),
                    "warnings": e.diagnostics.iter().filter(|d| d.severity != "error")
                        .map(|d| format!("{}({},{}): {} {}: {}", d.file, d.line, d.col, d.severity, d.id, d.message))
                        .chain(engine.iter().cloned())
                        .collect::<Vec<_>>(),
                    "durationMs": ms,
                }),
            ),
        };
        let mut o = std::io::stdout().lock();
        match self.format {
            Format::Json => {
                let _ = writeln!(o, "{}", serde_json::to_string_pretty(&envelope).unwrap_or_default());
            }
            Format::Ndjson => {
                let mut frame = envelope;
                if let Json::Object(m) = &mut frame {
                    let mut with_type = serde_json::Map::new();
                    with_type.insert("type".into(), json!("result"));
                    with_type.extend(std::mem::take(m));
                    *m = with_type;
                }
                let _ = writeln!(o, "{frame}");
            }
            Format::Human => match result {
                Ok(r) => {
                    let text = r.human.unwrap_or_else(|| render(&r.data));
                    if !text.is_empty() {
                        let _ = writeln!(o, "{}", text.trim_end());
                    }
                    for w in &r.warnings {
                        eprintln!("warning: {w}");
                    }
                }
                Err(e) => {
                    for w in &engine {
                        eprintln!("warning: {w}");
                    }
                    print_human_error(&e)
                }
            },
        }
        let _ = o.flush();
        code
    }
}

/// Engine warnings and errors logged while the command ran (the engine log does not reach stdout).
fn engine_messages() -> Vec<String> {
    use zengine_core::log::LogLevel;
    zengine_core::log::snapshot()
        .into_iter()
        .filter(|e| e.level != LogLevel::Info)
        .map(|e| format!("engine: {}", e.message))
        .collect()
}

fn print_human_error(e: &CliError) {
    if let Some(h) = &e.human {
        if !h.is_empty() {
            println!("{}", h.trim_end());
        }
    } else if let Some(d) = &e.data
        && !d.is_null()
    {
        let text = render(d);
        if !text.is_empty() {
            println!("{}", text.trim_end());
        }
    }
    for d in &e.diagnostics {
        eprintln!("{}({},{}): {} {}: {}", d.file, d.line, d.col, d.severity, d.id, d.message);
    }
    eprintln!("error[{}]: {}", e.kind.token(), e.message);
}

/// `data` as indented `key: value` lines (the human output of commands without their own text).
pub fn render(v: &Json) -> String {
    let mut s = String::new();
    render_into(v, 0, &mut s);
    s
}

fn scalar(v: &Json) -> Option<String> {
    match v {
        Json::Null => Some("-".into()),
        Json::Bool(b) => Some(b.to_string()),
        Json::Number(n) => Some(n.to_string()),
        Json::String(s) => Some(s.clone()),
        Json::Array(a) if a.iter().all(|x| !x.is_object() && !x.is_array()) => {
            Some(a.iter().filter_map(scalar).collect::<Vec<_>>().join(", "))
        }
        _ => None,
    }
}

fn render_into(v: &Json, indent: usize, s: &mut String) {
    let pad = "  ".repeat(indent);
    match v {
        Json::Object(m) => {
            for (k, x) in m {
                match scalar(x) {
                    Some(t) => s.push_str(&format!("{pad}{k}: {t}\n")),
                    None => {
                        s.push_str(&format!("{pad}{k}:\n"));
                        render_into(x, indent + 1, s);
                    }
                }
            }
        }
        Json::Array(a) => {
            for x in a {
                match scalar(x) {
                    Some(t) => s.push_str(&format!("{pad}- {t}\n")),
                    None => {
                        let mut inner = String::new();
                        render_into(x, indent + 1, &mut inner);
                        let inner = inner.trim_start().to_string();
                        s.push_str(&format!("{pad}- {inner}"));
                    }
                }
            }
        }
        other => s.push_str(&format!("{pad}{}\n", scalar(other).unwrap_or_default())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn render_nested() {
        let v = json!({"name": "Game", "scenes": ["A", "B"], "lock": {"open": false}, "items": [{"a": 1, "b": 2}]});
        assert_eq!(render(&v), "name: Game\nscenes: A, B\nlock:\n  open: false\nitems:\n  - a: 1\n    b: 2\n");
    }
}
