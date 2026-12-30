//! `zengine`: the ZEngine command line for developers and AI agents.
//!
//! Every command prints one result on stdout (human text on a terminal, a JSON envelope otherwise) and exits with a
//! code from [`exit::Kind`]. `zengine commands --json` describes every command for tools and agents.

mod cli;
mod cmd;
mod exit;
mod output;
mod project;
mod props;
mod registry;
mod spawn;
mod workspace;

use std::io::IsTerminal;

use clap::Parser;
use serde_json::json;

use crate::cli::Cli;
use crate::exit::{CliError, Kind};
use crate::output::{Format, Out};

fn main() {
    std::process::exit(real_main());
}

fn real_main() -> i32 {
    zengine_basisu_encode::register_encoders();
    zengine_fbx::register();
    // stdout carries only the result: engine messages are collected into `warnings` instead.
    zengine_core::log::set_stdout(false);
    // "zengine" in usage texts, whatever the executable is called (zengine.exe).
    let argv: Vec<std::ffi::OsString> = std::iter::once("zengine".into()).chain(std::env::args_os().skip(1)).collect();
    let cli = match Cli::try_parse_from(&argv) {
        Ok(c) => c,
        Err(e) => return usage_error(&argv, e),
    };
    let format = cli.global.resolved_format();
    let out = Out::new(format, cli.global.quiet, cli.command.path());
    let result = cmd::run(&cli, &out);
    out.finish(result)
}

/// Help and version go to stdout as clap prints them; real usage errors become a `USAGE` result (exit 2).
fn usage_error(argv: &[std::ffi::OsString], e: clap::Error) -> i32 {
    use clap::error::ErrorKind;
    if matches!(e.kind(), ErrorKind::DisplayHelp | ErrorKind::DisplayVersion) {
        let _ = e.print();
        return 0;
    }
    if matches!(e.kind(), ErrorKind::DisplayHelpOnMissingArgumentOrSubcommand) {
        let _ = e.print();
        return Kind::Usage.exit_code();
    }
    let format = sniff_format(argv);
    if format == Format::Human {
        let _ = e.print();
        return Kind::Usage.exit_code();
    }
    let message = e.render().to_string();
    let message = message.lines().next().unwrap_or("").trim_start_matches("error: ").to_string();
    let command: Vec<String> =
        argv.iter().skip(1).map(|a| a.to_string_lossy().into_owned()).take_while(|a| !a.starts_with('-')).collect();
    let out = Out::new(format, false, command.join(" "));
    out.finish(Err(CliError::new(Kind::Usage, message).with_data(json!({"usage": e.render().to_string()}))))
}

/// The output format when the command line did not parse.
fn sniff_format(argv: &[std::ffi::OsString]) -> Format {
    let args: Vec<String> = argv.iter().map(|a| a.to_string_lossy().into_owned()).collect();
    for (i, a) in args.iter().enumerate() {
        if a == "--json" {
            return Format::Json;
        }
        let v = a
            .strip_prefix("--format=")
            .map(str::to_owned)
            .or_else(|| (a == "--format").then(|| args.get(i + 1).cloned().unwrap_or_default()));
        match v.as_deref() {
            Some("json") => return Format::Json,
            Some("ndjson") => return Format::Ndjson,
            Some("human") => return Format::Human,
            _ => {}
        }
    }
    match std::env::var("ZENGINE_FORMAT").ok().as_deref() {
        Some("json") => Format::Json,
        Some("ndjson") => Format::Ndjson,
        Some("human") => Format::Human,
        _ if std::io::stdout().is_terminal() => Format::Human,
        _ => Format::Json,
    }
}
