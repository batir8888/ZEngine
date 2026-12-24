//! `editor.logs` / `player.logs`: the engine log ring buffer (`zengine_core::log`) with sequence numbers, so a
//! client can follow it (`since` the last `seq` it saw).

use serde_json::json;
use zengine_core::Json;
use zengine_core::log::{LogEntry, LogLevel};

use crate::error::{CliResult, Kind, err};
use crate::report::Report;

pub fn level_name(l: LogLevel) -> &'static str {
    match l {
        LogLevel::Info => "info",
        LogLevel::Warning => "warning",
        LogLevel::Error => "error",
        LogLevel::Exception => "exception",
    }
}

/// The level filter: entries at or above it (`info`, `warning`/`warn`, `error`).
pub fn parse_level(s: &str) -> CliResult<LogLevel> {
    Ok(match s {
        "info" | "all" => LogLevel::Info,
        "warn" | "warning" => LogLevel::Warning,
        "error" => LogLevel::Error,
        "exception" => LogLevel::Exception,
        _ => return err(Kind::Usage, format!("Unknown log level '{s}' (info, warning, error)")),
    })
}

/// Entries with their sequence number (the log version when each was written).
pub fn entries() -> (Vec<(u64, LogEntry)>, u64) {
    let (list, version) = zengine_core::log::snapshot_with_version();
    let n = list.len() as u64;
    let numbered = list.into_iter().enumerate().map(|(i, e)| (version - (n - 1 - i as u64), e)).collect();
    (numbered, version)
}

/// Params: `level` (default info), `since` (seq; entries after it), `limit` (the newest N, default 1000).
pub fn query(params: &Json) -> CliResult<Report> {
    use std::fmt::Write as _;
    let level = match params.get("level").and_then(Json::as_str) {
        Some(l) => parse_level(l)?,
        None => LogLevel::Info,
    };
    let since = params.get("since").and_then(Json::as_u64).unwrap_or(0);
    let limit = params.get("limit").and_then(Json::as_u64).unwrap_or(1000) as usize;
    let (all, version) = entries();
    let matched: Vec<(u64, LogEntry)> =
        all.into_iter().filter(|(seq, e)| *seq > since && e.level as i32 >= level as i32).collect();
    let dropped = matched.len().saturating_sub(limit);
    let tail = &matched[dropped..];
    let mut hits = Vec::with_capacity(tail.len());
    let mut human = String::new();
    for (seq, e) in tail {
        let lvl = level_name(e.level);
        let _ = writeln!(human, "[{lvl}] {}", e.message);
        hits.push(json!({"seq": seq, "level": lvl, "time": e.timestamp, "message": e.message}));
    }
    Ok(Report::new(json!({"entries": hits, "last": version, "truncated": dropped})).human(human))
}
