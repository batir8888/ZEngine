//! Command implementations, one module per group.

mod asset;
mod batch;
mod meta;
mod package;
mod prefab;
mod project;
mod scene;
mod schema;
mod shader;

pub(crate) use project::{collect_refs, files_with_ext as walk_files, read_json, same_value, walk_all};

use crate::cli::{Cli, Cmd};
use crate::exit::{CliResult, Kind};
use crate::output::{Out, Report};

pub fn run(cli: &Cli, out: &Out) -> CliResult<Report> {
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
        Cmd::Scripts(s) => batch::scripts(g, s, out),
        Cmd::Run(r) => batch::run_player(g, r, out),
        Cmd::Editor(e) => batch::editor(g, e, out),
        Cmd::Scene(c) => scene::run(g, c, out),
        Cmd::Prefab(c) => prefab::run(g, c),
        Cmd::Asset(c) => asset::run(g, c),
        Cmd::Schema(c) => schema::run(c),
        Cmd::Package(c) => package::run(g, c),
        Cmd::Shader(c) => shader::run(g, c, out),
    }
}

/// Wildcard match: `*` any run of characters except `/`, `**` any run, `?` one character except `/`.
pub(crate) fn glob(pattern: &str, text: &str) -> bool {
    fn go(p: &[char], t: &[char]) -> bool {
        match p.split_first() {
            None => t.is_empty(),
            Some(('*', rest)) if rest.first() == Some(&'*') => {
                let rest = &rest[1..];
                (0..=t.len()).any(|i| go(rest, &t[i..]))
            }
            Some(('*', rest)) => {
                for i in 0..=t.len() {
                    if go(rest, &t[i..]) {
                        return true;
                    }
                    if i < t.len() && t[i] == '/' {
                        break;
                    }
                }
                false
            }
            Some(('?', rest)) => t.first().is_some_and(|&c| c != '/') && go(rest, &t[1..]),
            Some((c, rest)) => t.first().is_some_and(|x| x.eq_ignore_ascii_case(c)) && go(rest, &t[1..]),
        }
    }
    let p: Vec<char> = pattern.chars().collect();
    let t: Vec<char> = text.chars().collect();
    go(&p, &t)
}

#[cfg(test)]
mod tests {
    use super::glob;

    #[test]
    fn wildcards() {
        assert!(glob("Enemy*", "Enemy (2)"));
        assert!(glob("assets/materials/*", "Assets/Materials/Red.mat"));
        assert!(!glob("Assets/*", "Assets/Materials/Red.mat"));
        assert!(glob("Assets/**.mat", "Assets/Materials/Red.mat"));
        assert!(glob("C?be", "Cube"));
        assert!(!glob("Cube", "Cube 1"));
    }
}
