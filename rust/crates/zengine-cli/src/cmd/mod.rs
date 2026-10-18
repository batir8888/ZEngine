//! Command implementations, one module per group.

mod batch;
mod meta;
mod project;

use crate::cli::{Cli, Cmd};
use crate::exit::CliResult;
use crate::output::{Out, Report};

pub fn run(cli: &Cli, out: &Out) -> CliResult<Report> {
    let g = &cli.global;
    match &cli.command {
        Cmd::Version => meta::version(),
        Cmd::Commands => meta::commands(),
        Cmd::Doctor => meta::doctor(g),
        Cmd::Completion { shell } => meta::completion(*shell),
        Cmd::Project(p) => project::run(g, p, out),
        Cmd::Build(b) => batch::build(g, b, out),
        Cmd::Test(t) => batch::test(g, t, out),
        Cmd::Scripts(s) => batch::scripts(g, s, out),
        Cmd::Run(r) => batch::run_player(g, r, out),
        Cmd::Editor(e) => batch::editor(g, e, out),
    }
}
