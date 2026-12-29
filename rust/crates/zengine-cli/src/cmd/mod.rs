//! Command implementations, one module per group.

mod asset;
mod batch;
mod bench;
mod lighting;
pub(crate) mod live;
mod meta;
mod model;
mod package;
mod prefab;
mod project;
mod scene;
mod schema;
mod scripts;
mod shader;
mod skill;

use crate::cli::{Cli, Cmd};
use crate::exit::{CliResult, Kind};
use crate::output::{Out, Report};

pub fn run(cli: &Cli, out: &Out) -> CliResult<Report> {
    let path = cli.command.path();
    if cli.global.live && crate::registry::rpc(&path).is_none() {
        return Err(crate::exit::CliError::new(
            Kind::Usage,
            format!(
                "`{path}` does not run through the editor; --live is for scene, prefab, asset, model, project, scripts, \
                 cmd, schema, test list, and profile commands"
            ),
        ));
    }
    if cli.global.game
        && !crate::registry::rpc(&path).is_some_and(|m| {
            zengine_remote::methods::PLAYER_SCENE_METHODS.contains(&m)
                || zengine_remote::methods::PLAYER_PROFILE_METHODS.contains(&m)
        })
    {
        return Err(crate::exit::CliError::new(
            Kind::Usage,
            format!(
                "`{path}` does not run in the game; --game is for scene tree/get/find/create/delete/rename/reparent/\
                 duplicate/set-active/set-tag/component, prefab instantiate, and profile \
                 capture/trace/recording/memory/rdoc-capture"
            ),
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
        Cmd::Commands { markdown: false } => meta::commands(),
        Cmd::Commands { markdown: true } => {
            let text = crate::registry::markdown(&crate::registry::manifest());
            Ok(Report::new(serde_json::json!({"markdown": text})).human(text))
        }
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
        Cmd::Multiplayer(c) => live::multiplayer(g, c),
        Cmd::Player(c) => live::player(g, c, out),
        Cmd::Profile(c) => live::profile(g, c),
        Cmd::Agent(c) => live::agent(g, c),
        Cmd::Lease(c) => live::lease(g, c),
        Cmd::Scene(c) => scene::run(g, c, out),
        Cmd::Prefab(c) => prefab::run(g, c),
        Cmd::Asset(c) => asset::run(g, c),
        Cmd::Model(c) => model::run(g, c),
        Cmd::Schema(c) => schema::run(g, c, out),
        Cmd::Package(c) => package::run(g, c),
        Cmd::Shader(c) => shader::run(g, c, out),
        Cmd::Lighting(c) => lighting::run(g, c, out),
        Cmd::Bench(c) => bench::run(g, c, out),
        Cmd::Skill(c) => skill::run(g, c),
    }
}
