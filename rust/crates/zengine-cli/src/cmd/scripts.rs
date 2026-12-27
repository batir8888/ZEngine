//! `zengine scripts ...` and `zengine cmd ...`: the project's C# code. Compiling, running snippets and the
//! `[CliCommand]` methods need the .NET runtime of an editor: the running one when it has the project open, else a
//! hidden one started for the call ([`live::run_scripts_method`]). `scripts new` and `scripts solution` work on files.

use serde_json::{Map, json};
use zengine_core::Json;

use crate::cli::{CustomCmd, Global, ScriptsCmd};
use crate::exit::{CliError, CliResult, Kind, err};
use crate::output::{Out, Report};
use crate::project;
use crate::spawn::{self, Tool};

use super::{batch, live};

pub fn run(g: &Global, s: &ScriptsCmd, out: &Out) -> CliResult<Report> {
    match s {
        ScriptsCmd::Compile { platform, strict, check_only, server, client } => {
            if *server || *client {
                return compile_role(g, *server, *strict);
            }
            let mut params = json!({"platform": platform.name(), "strict": strict});
            if *check_only {
                params["checkOnly"] = json!(true);
            }
            live::run_scripts_method(g, "scripts.compile", params, out)
        }
        ScriptsCmd::Eval { code, file } => {
            let code = match (code, file) {
                (Some(c), _) => c.clone(),
                (None, Some(f)) => zengine_core::files::read_text_file(f)
                    .map_err(|e| CliError::new(Kind::Usage, format!("Cannot read {}: {e}", f.display())))?,
                (None, None) => return err(Kind::Usage, "Give the snippet, or --file"),
            };
            print_logs(live::run_scripts_method(g, "scripts.eval", json!({"code": code}), out), out)
        }
        ScriptsCmd::New { name, template, dir, w } => live::run_method(
            g,
            "scripts.new",
            json!({"name": name, "template": template, "dir": dir, "dryRun": w.dry_run}),
        ),
        ScriptsCmd::Solution => solution(g),
        ScriptsCmd::Exec { method } => batch::scripts_exec(g, method, out),
    }
}

/// Run Roslyn alone: no editor compilation, import, scene load, or execution of the game's code.
fn compile_role(g: &Global, server: bool, strict: bool) -> CliResult<Report> {
    use zengine_script::{
        HOST_SCRIPT_PLATFORM, ScriptSystem, compile_result_diagnostics, player_script_dir, set_script_role,
    };

    let root = project::find(g.project.as_deref())?;
    let mut defines = project::settings(&root)?.scripting_define_list();
    set_script_role(&mut defines, server);
    let editor = spawn::find_tool(Tool::Editor, g.editor.as_deref()).ok();
    let Some(managed) = super::meta::managed_dir(editor.as_deref()) else {
        return err(Kind::ToolMissing, "Set ZENGINE_MANAGED_DIR to the directory of the editor's ZEngine.dll");
    };
    let scripts = ScriptSystem::new();
    if !scripts.initialize(&managed, &zengine_engine::minimal_native_api()) {
        return err(Kind::ToolMissing, format!("Could not start the script compiler in {}", managed.display()));
    }
    let dir = player_script_dir(&root, server);
    let result = scripts.compile_project(&root, &dir, HOST_SCRIPT_PLATFORM, &defines);
    scripts.shutdown();
    let ok = result.is_ok();
    let diagnostics = compile_result_diagnostics(&dir, ok, &result.unwrap_or_else(|e| e));
    let role = if server { "server" } else { "client" };
    let mut report = zengine_remote::scripts::compile_report(HOST_SCRIPT_PLATFORM, ok, diagnostics, strict)?;
    report.data["role"] = json!(role);
    report.data["output"] = json!(dir);
    report.human.get_or_insert_default().push_str(&format!("\n{role} assemblies in {}", dir.display()));
    Ok(report)
}

/// The log entries the code wrote while it ran (`data.logs`) go to stderr like a child's log.
fn print_logs(r: CliResult<Report>, out: &Out) -> CliResult<Report> {
    let data = match &r {
        Ok(rep) => Some(&rep.data),
        Err(e) => e.data.as_deref(),
    };
    for l in data.and_then(|d| d.get("logs")).and_then(Json::as_array).into_iter().flatten() {
        let level = l.get("level").and_then(Json::as_str).unwrap_or("info");
        out.log(level, l.get("message").and_then(Json::as_str).unwrap_or(""));
    }
    r
}

/// `scripts solution`: the IDE projects, as the editor writes them after compiling.
fn solution(g: &Global) -> CliResult<Report> {
    let root = project::find(g.project.as_deref())?;
    let editor = spawn::find_tool(Tool::Editor, g.editor.as_deref()).ok();
    let Some(managed) = super::meta::managed_dir(editor.as_deref()) else {
        return err(
            Kind::ToolMissing,
            "ZEngine.dll was not found (ZENGINE_MANAGED_DIR, or managed/ next to the editor): the projects reference it",
        );
    };
    let (files, ok) = zengine_script::write_script_solution(&root, &managed);
    if !ok {
        return err(Kind::Internal, format!("Could not write the IDE projects into {}", root.display()));
    }
    let projects: Vec<String> =
        zengine_script::script_project_specs(&root).iter().map(|s| format!("{}.csproj", s.name)).collect();
    let rel = |p: &std::path::Path| p.strip_prefix(&root).unwrap_or(p).to_string_lossy().replace('\\', "/");
    let human = format!("Wrote {}, {} and {}", rel(&files.sln), rel(&files.slnx), projects.join(", "));
    Ok(Report::new(json!({
        "sln": rel(&files.sln),
        "slnx": rel(&files.slnx),
        "projects": projects,
        "managedDir": managed.display().to_string(),
    }))
    .human(human))
}

/// `--arg name=value` (JSON value, or a plain string) and `--args '{...}'` as one object.
fn command_args(pairs: &[String], json_args: Option<&str>) -> CliResult<Json> {
    let mut m = match json_args {
        None => Map::new(),
        Some(t) => match serde_json::from_str::<Json>(t) {
            Ok(Json::Object(o)) => o,
            _ => return err(Kind::Usage, format!("--args must be a JSON object, got '{t}'")),
        },
    };
    for p in pairs {
        let Some((k, v)) = p.split_once('=') else {
            return err(Kind::Usage, format!("--arg '{p}': expected NAME=VALUE"));
        };
        let k = k.trim();
        if k.is_empty() {
            return err(Kind::Usage, format!("--arg '{p}': the name is empty"));
        }
        m.insert(k.to_owned(), serde_json::from_str(v).unwrap_or_else(|_| Json::String(v.to_owned())));
    }
    Ok(Json::Object(m))
}

pub fn custom(g: &Global, c: &CustomCmd, out: &Out) -> CliResult<Report> {
    match c {
        CustomCmd::List => live::run_scripts_method(g, "cmd.list", json!({}), out),
        CustomCmd::Run { name, args, json_args } => {
            let args = command_args(args, json_args.as_deref())?;
            print_logs(live::run_scripts_method(g, "cmd.run", json!({"name": name, "args": args}), out), out)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn args() {
        let a =
            command_args(&["n=3".into(), "name=Boss".into(), "pos=[1,2,3]".into(), "s=\"5\"".into()], None).unwrap();
        assert_eq!(a, json!({"n": 3, "name": "Boss", "pos": [1, 2, 3], "s": "5"}));
        let b = command_args(&["n=4".into()], Some(r#"{"n": 1, "m": true}"#)).unwrap();
        assert_eq!(b, json!({"n": 4, "m": true}));
        assert_eq!(command_args(&["novalue".into()], None).unwrap_err().kind, Kind::Usage);
        assert_eq!(command_args(&[], Some("[1]")).unwrap_err().kind, Kind::Usage);
    }
}
