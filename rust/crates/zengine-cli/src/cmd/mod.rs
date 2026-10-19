//! Command implementations, one module per group.

mod asset;
mod batch;
pub(crate) mod live;
mod meta;
mod package;
mod prefab;
mod project;
mod scene;
mod schema;
mod scripts;
mod shader;


use crate::cli::{Cli, Cmd};
use crate::exit::{CliResult, Kind};
use crate::output::{Out, Report};

pub fn run(cli: &Cli, out: &Out) -> CliResult<Report> {
    let path = cli.command.path();
    if cli.global.live && crate::registry::rpc(&path).is_none() {
        return Err(crate::exit::CliError::new(
            Kind::Usage,
            format!("`{path}` does not run through the editor; --live is for scene, prefab, asset and project commands"),
        ));
    }
    let r = dispatch(cli, out);
    // A command that failed before writing leaves the project as it was, without the .meta files it created.
    if let Err(e) = &r
        && matches!(
            e.kind,
            Kind::Usage | Kind::NotFound | Kind::ValidationFailed | Kind::AlreadyExists | Kind::ProjectInvalid
        )
    {
        crate::workspace::discard_new_metas();
    }
    r
}

fn dispatch(cli: &Cli, out: &Out) -> CliResult<Report> {
    let g = &cli.global;
    match &cli.command {
        Cmd::Version => meta::version(),
        Cmd::Commands => meta::commands(),
        Cmd::Doctor => meta::doctor(g),
        Cmd::Completion { shell } => meta::completion(*shell),
        Cmd::Project(p) => project::run(g, p, out),
        Cmd::Build(b) => batch::build(g, b, out),
        Cmd::Test(t) => batch::test(g, t, out),
        Cmd::Scripts(s) => scripts::run(g, s, out),
        Cmd::Custom(c) => scripts::custom(g, c, out),
        Cmd::Run(r) => batch::run_player(g, r, out),
        Cmd::Editor(e) => live::editor(g, e, out),
        Cmd::Play(c) => live::play(g, c),
        Cmd::Profile(c) => live::profile(g, c),
        Cmd::Scene(c) => scene::run(g, c, out),
        Cmd::Prefab(c) => prefab::run(g, c),
        Cmd::Asset(c) => asset::run(g, c),
        Cmd::Schema(c) => schema::run(g, c, out),
        Cmd::Package(c) => package::run(g, c),
        Cmd::Shader(c) => shader::run(g, c, out),
    }
}
