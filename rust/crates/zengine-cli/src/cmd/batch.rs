//! Commands that run zengine-editor / zengine-player as a child process: `build`, `test run`, `scripts exec`,
//! `run`, `editor script`. Their exit codes are translated into the CLI's ([`Kind`]).

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use serde_json::json;
use zengine_core::Json;

use crate::cli::{
    BuildCmd, BuildSub, BuildTarget, EditorCmd, Global, RunArgs, ScriptingBackend, TestCmd, TestPlatform,
};
use crate::exit::{CliError, CliResult, Kind, err};
use crate::output::{Out, Report};
use crate::project;
use crate::spawn::{self, ChildRun, Tool};

fn timeout(g: &Global) -> Option<Duration> {
    g.timeout.map(Duration::from_secs)
}

fn abs(p: &Path) -> PathBuf {
    std::path::absolute(p).unwrap_or_else(|_| p.to_path_buf())
}

/// `--project <root>` plus the global `--log-file`.
fn base_args(g: &Global, root: &Path) -> Vec<OsString> {
    let mut a: Vec<OsString> = vec!["--project".into(), root.as_os_str().into()];
    if let Some(l) = &g.log_file {
        a.push("--log-file".into());
        a.push(abs(l).into());
    }
    a
}

fn modified(p: &Path) -> Option<SystemTime> {
    p.metadata().and_then(|m| m.modified()).ok()
}

/// Read `p` when it was written after `before` (by the run that just finished).
fn fresh_json(p: &Path, before: Option<SystemTime>) -> Option<Json> {
    let m = modified(p)?;
    if before.is_some_and(|b| m <= b) {
        return None;
    }
    serde_json::from_str(&zengine_core::files::read_text_file(p).ok()?).ok()
}

/// The child's error lines, or a fallback message.
fn first_error(run: &ChildRun, fallback: &str) -> String {
    run.errors().first().cloned().unwrap_or_else(|| fallback.to_owned())
}

fn compile_error(run: &ChildRun) -> CliError {
    let diags = run.diagnostics();
    let n = diags.iter().filter(|d| d.severity == "error").count();
    let all: Vec<Json> = diags.iter().map(|d| d.to_json()).collect();
    CliError::new(Kind::CompileErrors, format!("Scripts do not compile ({n} error(s))"))
        .with_diagnostics(diags)
        .with_data(json!({"diagnostics": all}))
        .with_human("")
}

/// `data` of a compile error plus the command's own data.
fn with_diagnostics_data(mut e: CliError, data: Json) -> CliError {
    if let (Some(d), Json::Object(extra)) = (e.data.as_deref_mut(), data)
        && let Json::Object(d) = d
    {
        d.extend(extra);
    }
    e
}

// ------------------------------------------------------------------------------------------------ build

pub fn build(g: &Global, b: &BuildCmd, out: &Out) -> CliResult<Report> {
    match &b.sub {
        Some(BuildSub::Targets) => return Ok(targets(g)),
        Some(BuildSub::Profiles) => return profiles(g),
        Some(BuildSub::Report) => {
            let root = project::find(g.project.as_deref())?;
            let p = root.join("Library").join("LastBuildReport.json");
            let r = fresh_json(&p, None)
                .ok_or_else(|| CliError::new(Kind::NotFound, "No build report yet (Library/LastBuildReport.json)"))?;
            return Ok(Report::new(r.clone()).human(build_summary(&r)));
        }
        None => {}
    }
    let root = project::find(g.project.as_deref())?;
    project::ensure_closed(&root)?;
    let settings = project::settings(&root)?;
    let profile =
        settings.effective_build_profile(b.args.profile.as_deref()).map_err(|e| CliError::new(Kind::NotFound, e))?;
    let out_dir = match &b.args.out {
        Some(o) => abs(o),
        None => settings.default_profile_output(&profile, &root),
    };
    let editor = spawn::find_tool(Tool::Editor, g.editor.as_deref())?;
    let report_path = root.join("Library").join("LastBuildReport.json");
    let before = modified(&report_path);
    let mut args = base_args(g, &root);
    args.push("--build".into());
    args.push(out_dir.as_os_str().into());
    if let Some(name) = &b.args.profile {
        args.push("--build-profile".into());
        args.push(name.into());
    }
    if b.args.development {
        args.push("--development-build".into());
    }
    if let Some(t) = b.args.target {
        args.push("--build-target".into());
        args.push(
            match t {
                BuildTarget::Windows => "windows",
                BuildTarget::Linux => "linux",
                BuildTarget::Web => "web",
            }
            .into(),
        );
    }
    if let Some(backend) = b.args.backend {
        args.push("--scripting-backend".into());
        args.push(
            match backend {
                ScriptingBackend::Coreclr => "coreclr",
                ScriptingBackend::Aot => "aot",
            }
            .into(),
        );
    }
    if b.args.server {
        args.push("--server-build".into());
    }
    out.progress(&format!("Building {} into {}", settings.product_name, out_dir.display()));
    let run = spawn::run(out, &editor, &args, &[], timeout(g))?;
    let report = fresh_json(&report_path, before);
    match run.code {
        0 => {
            let r = report.unwrap_or_else(|| json!({"success": true, "outputPath": out_dir.display().to_string()}));
            let warnings: Vec<String> =
                r["warnings"].as_array().into_iter().flatten().filter_map(|w| w.as_str().map(str::to_owned)).collect();
            Ok(Report::new(r.clone()).human(build_summary(&r)).warnings(warnings))
        }
        2 => err(Kind::ProjectInvalid, first_error(&run, "The editor could not open the project")),
        _ => {
            let msg = report
                .as_ref()
                .and_then(|r| r["error"].as_str().map(str::to_owned))
                .unwrap_or_else(|| first_error(&run, "The build failed"));
            let data = report.unwrap_or(Json::Null);
            if msg.starts_with("Script compilation failed") {
                let diags = spawn::parse_diagnostics(&msg);
                let all: Vec<Json> = diags.iter().map(|d| d.to_json()).collect();
                let mut data = data;
                if let Json::Object(m) = &mut data {
                    m.insert("diagnostics".into(), Json::Array(all));
                }
                return Err(CliError::new(Kind::CompileErrors, "Scripts do not compile")
                    .with_diagnostics(diags)
                    .with_data(data)
                    .with_human(""));
            }
            Err(CliError::new(Kind::BuildFailed, msg).with_data(data))
        }
    }
}

fn build_summary(r: &Json) -> String {
    if r["success"].as_bool() != Some(true) {
        return format!("Build failed: {}", r["error"].as_str().unwrap_or("?"));
    }
    let profile = r["profile"].as_str().filter(|s| !s.is_empty());
    let head = match profile {
        Some(name) => format!("{} / {}", name, r["platform"].as_str().unwrap_or("")),
        None => r["platform"].as_str().unwrap_or("").to_string(),
    };
    format!(
        "Build succeeded: {}\n  {head} ({}), {} files, {:.1} MB, {:.1} s\n  scenes: {}",
        r["outputPath"].as_str().unwrap_or(""),
        if r["developmentBuild"].as_bool() == Some(true) { "development" } else { "release" },
        r["files"].as_array().map_or(0, Vec::len),
        r["totalSize"].as_f64().unwrap_or(0.0) / 1048576.0,
        r["totalMs"].as_f64().unwrap_or(0.0) / 1000.0,
        r["scenes"].as_array().into_iter().flatten().filter_map(Json::as_str).collect::<Vec<_>>().join(", ")
    )
}

fn profiles(g: &Global) -> CliResult<Report> {
    let root = project::find(g.project.as_deref())?;
    let s = project::settings(&root)?;
    if s.build_profiles.is_empty() {
        let eff = s.effective_build_profile(None).expect("legacy fallback");
        let target = zengine_engine::BuildProfile::target_name(eff.target);
        let backend = if eff.target == 2 {
            "mono"
        } else if eff.scripting_backend == 1 {
            "aot"
        } else {
            "coreclr"
        };
        return Ok(Report::new(json!({
            "active": Json::Null,
            "profiles": [],
            "effective": {
                "target": target,
                "scriptingBackend": backend,
                "developmentBuild": eff.development_build,
                "serverBuild": eff.server_build,
                "output": s.default_profile_output(&eff, &root).display().to_string(),
            }
        }))
        .human(format!("No build profiles configured yet (using {target}, {backend}).")));
    }
    let active_idx = s.active_profile_index();
    let list: Vec<Json> = s
        .build_profiles
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let mut j = p.to_json_full();
            if let Some(m) = j.as_object_mut() {
                m.insert("active".into(), json!(active_idx == Some(i)));
                m.insert("resolvedOutput".into(), json!(s.default_profile_output(p, &root).display().to_string()));
            }
            j
        })
        .collect();
    let mut human = Vec::new();
    for (i, p) in s.build_profiles.iter().enumerate() {
        let mark = if active_idx == Some(i) { "*" } else { " " };
        let target = zengine_engine::BuildProfile::target_name(p.target);
        let backend = if p.target == 2 {
            "mono"
        } else if p.scripting_backend == 1 {
            "aot"
        } else {
            "coreclr"
        };
        let kind = if p.target != 2 && p.server_build {
            "server"
        } else if p.development_build {
            "development"
        } else {
            "release"
        };
        let out_dir = s.default_profile_output(p, &root);
        human.push(format!("{mark} {}  ({target}, {backend}, {kind}) -> {}", p.name, out_dir.display()));
    }
    Ok(Report::new(json!({"active": s.active_build_profile, "profiles": list})).human(human.join("\n")))
}

/// This machine's OS builds with both backends; another OS needs its prebuilt player in the editor's
/// `players/<rid>/` (or `ZENGINE_PLAYERS_DIR`) and builds with CoreCLR only. The web needs `players/web/` (or, for
/// an editor in a cargo target folder, the web player built next to it); C# scripts there need the player with .NET,
/// `players/web/dotnet/`, and run on Mono.
fn targets(g: &Global) -> Report {
    let host = if cfg!(windows) { "windows" } else { "linux" };
    let editor_dir =
        spawn::find_tool(Tool::Editor, g.editor.as_deref()).ok().and_then(|e| e.parent().map(Path::to_path_buf));
    let dev_web = editor_dir.as_ref().and_then(|d| d.parent()).map(|t| t.join("wasm32-unknown-emscripten"));
    let players = editor_dir
        .map(|d| d.join("players"))
        .filter(|p| p.is_dir())
        .or_else(|| std::env::var_os("ZENGINE_PLAYERS_DIR").filter(|v| !v.is_empty()).map(PathBuf::from));
    let mut list = Vec::new();
    let mut human = Vec::new();
    for (name, platform, rid, exe) in [
        ("windows", "WindowsStandalone64", "win-x64", "zengine-player.exe"),
        ("linux", "LinuxStandalone64", "linux-x64", "zengine-player"),
    ] {
        let is_host = name == host;
        let player = players.as_ref().map(|p| p.join(rid).join(exe)).filter(|p| p.is_file());
        let available = is_host || player.is_some();
        let backends: &[&str] = if is_host {
            &["coreclr", "aot"]
        } else if available {
            &["coreclr"]
        } else {
            &[]
        };
        list.push(json!({"name": name, "platform": platform, "available": available, "host": is_host,
                         "backends": backends, "player": player.as_ref().map(|p| p.display().to_string())}));
        human.push(match (is_host, available) {
            (true, _) => format!("{name}: this machine (coreclr, aot)"),
            (false, true) => format!("{name}: coreclr (players/{rid})"),
            (false, false) => format!("{name}: not available (no players/{rid} next to the editor)"),
        });
    }
    let web_dirs = players.iter().map(|p| p.join("web"));
    let dev_dirs = dev_web.iter().flat_map(|t| ["dist", "release", "debug"].map(|p| t.join(p)));
    let web = web_dirs.chain(dev_dirs).map(|d| d.join("zengine_player.wasm")).find(|w| w.is_file());
    let dotnet_dirs = players.iter().map(|p| p.join("web")).chain(dev_web.clone()).map(|d| d.join("dotnet"));
    let dotnet = dotnet_dirs.map(|d| d.join("_framework").join("dotnet.js")).find(|f| f.is_file());
    let backends: &[&str] = if web.is_some() && dotnet.is_some() { &["mono"] } else { &[] };
    list.push(json!({"name": "web", "platform": "WebGL", "available": web.is_some(), "host": false,
                     "backends": backends, "player": web.as_ref().map(|p| p.display().to_string()),
                     "dotnetPlayer": dotnet.as_ref().map(|p| p.display().to_string())}));
    human.push(match (&web, &dotnet) {
        (Some(_), Some(_)) => "web: WebGL 2 in the browser, C# scripts on mono (players/web)".to_string(),
        (Some(_), None) => "web: WebGL 2 in the browser, no C# scripts (no players/web/dotnet)".to_string(),
        (None, _) => "web: not available (no players/web next to the editor)".to_string(),
    });
    Report::new(json!({"host": host, "targets": list})).human(human.join("\n"))
}

// ------------------------------------------------------------------------------------------------ test

pub fn test(g: &Global, t: &TestCmd, out: &Out) -> CliResult<Report> {
    let (platform, filter, results) = match t {
        TestCmd::List { platform, filter } => {
            let mode = match platform {
                TestPlatform::Edit => "edit",
                TestPlatform::Play => "play",
                TestPlatform::All => "all",
            };
            return super::live::run_scripts_method(g, "test.list", json!({"platform": mode, "filter": filter}), out);
        }
        TestCmd::Run { platform, filter, results } => (platform, filter, results),
    };
    let root = project::find(g.project.as_deref())?;
    project::ensure_closed(&root)?;
    let editor = spawn::find_tool(Tool::Editor, g.editor.as_deref())?;
    let (flag, modes): (&str, &[&str]) = match platform {
        TestPlatform::Edit => ("editmode", &["EditMode"]),
        TestPlatform::Play => ("playmode", &["PlayMode"]),
        TestPlatform::All => ("all", &["EditMode", "PlayMode"]),
    };
    // Where the editor writes each mode's report (as `run_tests_batch` names them).
    let files: Vec<(&str, PathBuf)> = modes
        .iter()
        .map(|&m| {
            let p = match results {
                None => root.join("TestResults").join(format!("{m}.xml")),
                Some(r) if modes.len() == 1 => abs(r),
                Some(r) => {
                    let r = abs(r);
                    let stem = r.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
                    let ext = r.extension().map(|s| format!(".{}", s.to_string_lossy())).unwrap_or_default();
                    r.with_file_name(format!("{stem}-{m}{ext}"))
                }
            };
            (m, p)
        })
        .collect();
    let before: Vec<Option<SystemTime>> = files.iter().map(|(_, p)| modified(p)).collect();
    let mut args = base_args(g, &root);
    args.extend(["--run-tests".into(), "--test-platform".into(), flag.into()]);
    if let Some(f) = filter {
        args.extend(["--test-filter".into(), f.into()]);
    }
    if let Some(r) = results {
        args.extend(["--test-results".into(), abs(r).into()]);
    }
    out.progress(&format!("Running {flag} tests"));
    let run = spawn::run(out, &editor, &args, &[], timeout(g))?;

    let mut summary = json!({"total": 0, "passed": 0, "failed": 0, "skipped": 0, "inconclusive": 0});
    let mut failures = Vec::new();
    let mut reports = Vec::new();
    for ((mode, path), before) in files.iter().zip(before) {
        let Some(m) = modified(path) else { continue };
        if before.is_some_and(|b| m <= b) {
            continue;
        }
        let Ok(xml) = zengine_core::files::read_text_file(path) else { continue };
        let r = parse_nunit(&xml);
        for k in ["total", "passed", "failed", "skipped", "inconclusive"] {
            summary[k] = json!(summary[k].as_i64().unwrap_or(0) + r[k].as_i64().unwrap_or(0));
        }
        for f in r["failures"].as_array().into_iter().flatten() {
            let mut f = f.clone();
            f["mode"] = json!(mode);
            failures.push(f);
        }
        reports.push(json!({"mode": mode, "file": path.display().to_string()}));
    }
    let data = json!({"platform": flag, "summary": summary, "failures": failures, "results": reports});
    let human = test_summary(&data);
    let mut warnings = Vec::new();
    if summary["total"].as_i64().unwrap_or(0) == 0 {
        let name = match platform {
            TestPlatform::Edit => "edit",
            TestPlatform::Play => "play",
            TestPlatform::All => "all",
        };
        warnings.push(format!(
            "No tests ran: none matched --platform {name}{} (`zengine test list` shows the tests and their mode; \
             Edit Mode tests are editor code, in an Editor folder or an editor-only assembly)",
            filter.as_deref().map(|f| format!(" and --filter {f}")).unwrap_or_default()
        ));
    }
    match run.code {
        0 => Ok(Report::new(data).human(human).warnings(warnings)),
        2 => Err(CliError::new(
            Kind::TestsFailed,
            format!("{} of {} test(s) failed", summary["failed"], summary["total"]),
        )
        .with_data(data)
        .with_human(human)),
        _ if run.contains("Scripts do not compile") => Err(with_diagnostics_data(compile_error(&run), data)),
        _ => Err(CliError::new(Kind::RunFailed, first_error(&run, "The tests could not run")).with_data(data)),
    }
}

fn test_summary(d: &Json) -> String {
    let s = &d["summary"];
    let mut t: String = d["failures"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|f| {
            format!(
                "FAILED {} [{}]\n  {}\n",
                f["fullName"].as_str().unwrap_or(""),
                f["mode"].as_str().unwrap_or(""),
                f["message"].as_str().unwrap_or("").trim().replace('\n', "\n  ")
            )
        })
        .collect();
    t += &format!("{} test(s): {} passed, {} failed, {} skipped", s["total"], s["passed"], s["failed"], s["skipped"]);
    t
}

fn xml_unescape(s: &str) -> String {
    s.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'").replace("&amp;", "&")
}

fn xml_attr(tag: &str, name: &str) -> Option<String> {
    let needle = format!(" {name}=\"");
    let start = tag.find(&needle)? + needle.len();
    let end = tag[start..].find('"')? + start;
    Some(xml_unescape(&tag[start..end]))
}

/// Text of the first `<name>` element in `xml` (CDATA or escaped text).
fn xml_text(xml: &str, name: &str) -> Option<String> {
    let start = xml.find(&format!("<{name}>"))? + name.len() + 2;
    let end = xml[start..].find(&format!("</{name}>"))? + start;
    let body = xml[start..end].trim();
    Some(match body.strip_prefix("<![CDATA[").and_then(|b| b.strip_suffix("]]>")) {
        Some(c) => c.to_owned(),
        None => xml_unescape(body),
    })
}

/// Totals and failed tests of an NUnit 3 result file (as written by ZEngine's TestRunner).
pub fn parse_nunit(xml: &str) -> Json {
    let run_tag = xml.find("<test-run").and_then(|s| xml[s..].find('>').map(|e| &xml[s..s + e])).unwrap_or("");
    let num = |k: &str| xml_attr(run_tag, k).and_then(|v| v.parse::<i64>().ok()).unwrap_or(0);
    let mut failures = Vec::new();
    let mut rest = xml;
    while let Some(s) = rest.find("<test-case ") {
        rest = &rest[s..];
        let tag_end = rest.find('>').unwrap_or(rest.len());
        let tag = &rest[..tag_end];
        let self_closing = tag.ends_with('/');
        let body_end = if self_closing { tag_end } else { rest.find("</test-case>").unwrap_or(rest.len()) };
        let body = &rest[tag_end.min(body_end)..body_end];
        if let Some(result) = xml_attr(tag, "result")
            && (result == "Failed" || result == "Inconclusive")
        {
            failures.push(json!({
                "name": xml_attr(tag, "name").unwrap_or_default(),
                "fullName": xml_attr(tag, "fullname").unwrap_or_default(),
                "result": result,
                "message": xml_text(body, "message").unwrap_or_default(),
                "stackTrace": xml_text(body, "stack-trace").unwrap_or_default(),
            }));
        }
        rest = &rest[body_end.max(1)..];
    }
    json!({
        "total": num("total"),
        "passed": num("passed"),
        "failed": num("failed"),
        "skipped": num("skipped"),
        "inconclusive": num("inconclusive"),
        "failures": failures,
    })
}

// ------------------------------------------------------------------------------------------------ scripts exec

pub fn scripts_exec(g: &Global, method: &str, out: &Out) -> CliResult<Report> {
    let root = project::find(g.project.as_deref())?;
    project::ensure_closed(&root)?;
    let editor = spawn::find_tool(Tool::Editor, g.editor.as_deref())?;
    let mut args = base_args(g, &root);
    args.extend(["--execute-method".into(), method.into()]);
    out.progress(&format!("Running {method}"));
    let run = spawn::run(out, &editor, &args, &[], timeout(g))?;
    let data = json!({"method": method, "exitCode": run.code});
    match run.code {
        0 => Ok(Report::new(data).human(format!("{method} finished"))),
        2 => err(Kind::ProjectInvalid, first_error(&run, "The editor could not open the project")),
        3 if run.contains("compile errors") => Err(with_diagnostics_data(compile_error(&run), data)),
        1 if run.contains("' not found") => {
            Err(CliError::new(Kind::NotFound, first_error(&run, &format!("{method} not found"))).with_data(data))
        }
        1 => Err(CliError::new(Kind::RunFailed, first_error(&run, &format!("{method} failed"))).with_data(data)),
        n => {
            Err(CliError::new(Kind::RunFailed, format!("{method} called EditorApplication.Exit({n})")).with_data(data))
        }
    }
}

// ------------------------------------------------------------------------------------------------ rpc

/// Runs a control-server method on the project's C# code in a hidden editor: `zengine-editor --rpc <method>
/// --rpc-params @<file> --rpc-result <file>`, which opens the project, answers like a running editor and exits.
pub fn rpc(g: &Global, root: &Path, method: &str, params: &Json, out: &Out) -> CliResult<Report> {
    let editor = spawn::find_tool(Tool::Editor, g.editor.as_deref())?;
    let stamp = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    let base = std::env::temp_dir().join(format!("zengine-rpc-{}-{stamp}", std::process::id()));
    let (params_file, result_file) = (base.with_extension("params.json"), base.with_extension("result.json"));
    std::fs::write(&params_file, params.to_string())
        .map_err(|e| CliError::new(Kind::Internal, format!("Cannot write {}: {e}", params_file.display())))?;
    let mut args = base_args(g, root);
    args.extend(["--rpc".into(), method.into(), "--rpc-params".into()]);
    let mut at = OsString::from("@");
    at.push(&params_file);
    args.push(at);
    args.extend(["--rpc-result".into(), result_file.clone().into_os_string()]);
    out.progress(&format!("Opening the project in a hidden editor for {method}"));
    let run = spawn::run(out, &editor, &args, &[], timeout(g));
    let _ = std::fs::remove_file(&params_file);
    let answer = zengine_core::files::read_text_file(&result_file).ok();
    let _ = std::fs::remove_file(&result_file);
    let run = run?;
    if let Some(resp) = answer.as_deref().and_then(|t| serde_json::from_str::<Json>(t).ok()) {
        // The log the code wrote was the child's log, already passed on.
        let strip = |d: &mut Json| {
            if let Json::Object(o) = d {
                o.remove("logs");
            }
        };
        return match zengine_remote::protocol::parse_response(&resp) {
            Ok(mut r) => {
                strip(&mut r.data);
                Ok(r)
            }
            Err(mut e) => {
                if let Some(d) = e.data.as_deref_mut() {
                    strip(d);
                }
                Err(e)
            }
        };
    }
    // The editor ended without an answer (crash, bad project).
    let kind = if run.code == 2 || run.code == 3 { Kind::ProjectInvalid } else { Kind::RunFailed };
    Err(CliError::new(kind, first_error(&run, &format!("The editor exited with code {} without an answer", run.code)))
        .with_data(json!({"method": method, "exitCode": run.code})))
}

// ------------------------------------------------------------------------------------------------ run

/// `--size WIDTHxHEIGHT`.
pub fn parse_size(size: &str) -> CliResult<(u32, u32)> {
    size.split_once(['x', 'X'])
        .and_then(|(w, h)| Some((w.trim().parse::<u32>().ok()?, h.trim().parse::<u32>().ok()?)))
        .filter(|(w, h)| *w > 0 && *h > 0)
        .ok_or_else(|| CliError::new(Kind::Usage, format!("--size '{size}': expected WIDTHxHEIGHT, e.g. 1280x720")))
}

pub fn run_player(g: &Global, r: &RunArgs, out: &Out) -> CliResult<Report> {
    let root = project::find(g.project.as_deref())?;
    let player = spawn::find_tool(Tool::Player, g.player.as_deref())?;
    let mut args: Vec<OsString> = vec!["--project".into(), root.as_os_str().into()];
    let mut warnings = Vec::new();
    if let Some(s) = &r.scene {
        args.extend(["--scene".into(), s.into()]);
    }
    if r.headless {
        args.push("--headless".into());
        if r.frames.is_none() {
            warnings.push("--headless without --frames renders a single frame".to_string());
        }
        if !r.audio {
            args.push("--no-audio".into());
        }
    }
    if let Some(n) = r.frames {
        args.extend(["--frames".into(), n.to_string().into()]);
    }
    let shot = r.screenshot.as_deref().map(abs);
    if let Some(s) = &shot {
        if r.frames.is_none() && !r.headless {
            return err(Kind::Usage, "--screenshot needs --frames (the PNG is the last frame)");
        }
        args.extend(["--screenshot".into(), s.as_os_str().into()]);
    }
    if let Some(size) = &r.size {
        let (w, h) = parse_size(size)?;
        args.extend(["--width".into(), w.to_string().into(), "--height".into(), h.to_string().into()]);
        // A borderless window always covers the monitor, so an explicit --size needs a regular window.
        if !r.headless && !r.server {
            args.extend(["--fullscreen-mode".into(), "windowed".into()]);
        }
    }
    if r.server {
        args.push("--server".into());
    }
    if let Some(t) = r.tickrate {
        args.extend(["--tickrate".into(), t.to_string().into()]);
    }
    if !r.no_compile {
        args.push("--compile".into());
    }
    if let Some(f) = r.fps {
        args.extend(["--fps".into(), f.to_string().into()]);
    }
    let session = g.session.as_deref().and_then(zengine_remote::discovery::sanitize_session);
    let log_file = g.log_file.as_deref().map(abs).unwrap_or_else(|| {
        let base = if r.server { "server" } else { "player" };
        let name = match &session {
            Some(s) => format!("{base}.{s}.log"),
            None => format!("{base}.log"),
        };
        root.join("Logs").join(name)
    });
    args.extend(["--log-file".into(), log_file.as_os_str().into()]);
    let mut envs = Vec::new();
    for e in &r.env {
        let Some((k, v)) = e.split_once('=') else {
            return err(Kind::Usage, format!("--env '{e}': expected KEY=VALUE"));
        };
        envs.push((k.to_owned(), v.to_owned()));
    }
    if r.remote {
        if !envs.is_empty() {
            return err(Kind::Usage, "--env is not passed to a game started with --remote");
        }
        out.progress("Starting the game with its control server");
        return super::live::start_game(g, &root, &player, &args, r.remote_port, &log_file);
    }
    let shot_before = shot.as_deref().and_then(modified);
    let run = spawn::run(out, &player, &args, &envs, timeout(g))?;
    let screenshot = shot.filter(|s| modified(s).is_some_and(|m| shot_before.is_none_or(|b| m > b)));
    let errors = run.errors();
    let data = json!({
        "exitCode": run.code,
        "screenshot": screenshot.as_ref().map(|s| s.display().to_string()),
        "logFile": log_file.display().to_string(),
        "logErrors": errors,
    });
    if let Some(s) = &r.screenshot
        && screenshot.is_none()
        && run.code == 0
    {
        warnings.push(format!("No screenshot was written to {}", s.display()));
    }
    if run.code == 0 {
        if !errors.is_empty() {
            warnings.push(format!("{} error(s) in the game log (data.logErrors)", errors.len()));
        }
        let human = match &screenshot {
            Some(s) => format!("The game ran and exited normally; screenshot: {}", s.display()),
            None => "The game ran and exited normally".to_string(),
        };
        return Ok(Report::new(data).human(human).warnings(warnings));
    }
    let diags = run.diagnostics();
    if diags.iter().any(|d| d.severity == "error") {
        return Err(with_diagnostics_data(compile_error(&run), data));
    }
    let why = match run.code {
        1 => "The player could not start (window, renderer or engine)",
        2 => "The game could not start",
        101 => "The game thread panicked",
        _ => "The game exited with an error",
    };
    Err(CliError::new(Kind::RunFailed, format!("{why} (exit {}): {}", run.code, first_error(&run, "see the log")))
        .with_data(data))
}

// ------------------------------------------------------------------------------------------------ editor script

pub fn editor(g: &Global, e: &EditorCmd, out: &Out) -> CliResult<Report> {
    let EditorCmd::Script { file, window, scene } = e else { unreachable!("editor script only") };
    let root = project::find(g.project.as_deref())?;
    let script = abs(file);
    let text = zengine_core::files::read_text_file(&script)
        .map_err(|e| CliError::new(Kind::NotFound, format!("Cannot read {}: {e}", script.display())))?;
    project::ensure_closed(&root)?;
    let editor = spawn::find_tool(Tool::Editor, g.editor.as_deref())?;
    let shots = script_screenshots(&text);
    let before: Vec<Option<SystemTime>> = shots.iter().map(|p| modified(p)).collect();
    let mut args = base_args(g, &root);
    args.extend(["--test-script".into(), script.as_os_str().into()]);
    if !window {
        args.push("--headless".into());
    }
    if let Some(s) = scene {
        args.extend(["--scene".into(), s.into()]);
    }
    let run = spawn::run(out, &editor, &args, &[], timeout(g))?;
    let written: Vec<String> = shots
        .iter()
        .zip(before)
        .filter(|(p, b)| modified(p).is_some_and(|m| b.is_none_or(|b| m > b)))
        .map(|(p, _)| p.display().to_string())
        .collect();
    let data = json!({"exitCode": run.code, "screenshots": written, "logErrors": run.errors()});
    if run.code != 0 {
        let crash = std::env::temp_dir().join("ZEngine").join("Crashes");
        return Err(CliError::new(
            Kind::RunFailed,
            format!(
                "The editor exited with code {} ({}); crash reports, if any: {}",
                run.code,
                first_error(&run, "see the log"),
                crash.display()
            ),
        )
        .with_data(data));
    }
    let human = format!("Script finished; {} screenshot(s)\n{}", written.len(), written.join("\n"));
    Ok(Report::new(data).human(human))
}

/// The `screenshot` paths of a test script (JSON with // and /* */ comments).
fn script_screenshots(text: &str) -> Vec<PathBuf> {
    let Ok(j) = serde_json::from_str::<Json>(&strip_comments(text)) else { return Vec::new() };
    j["steps"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|s| s["screenshot"].as_str())
        .map(|s| abs(Path::new(s)))
        .collect()
}

fn strip_comments(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = String::with_capacity(s.len());
    let (mut i, mut in_str) = (0, false);
    while i < b.len() {
        let c = b[i];
        if in_str {
            if c == b'\\' && i + 1 < b.len() {
                out.push_str(&s[i..i + 2]);
                i += 2;
                continue;
            }
            in_str = c != b'"';
        } else if c == b'"' {
            in_str = true;
        } else if c == b'/' && b.get(i + 1) == Some(&b'/') {
            while i < b.len() && b[i] != b'\n' {
                i += 1;
            }
            continue;
        } else if c == b'/' && b.get(i + 1) == Some(&b'*') {
            i += 2;
            while i + 1 < b.len() && !(b[i] == b'*' && b[i + 1] == b'/') {
                i += 1;
            }
            i += 2;
            continue;
        }
        let ch = s[i..].chars().next().unwrap_or(' ');
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nunit() {
        let xml = r#"<?xml version="1.0"?><test-run id="0" total="3" passed="1" failed="1" inconclusive="0" skipped="1">
<test-suite type="Assembly"><test-case id="2" name="Ok" fullname="T.Ok" result="Passed" />
<test-case id="3" name="Bad" fullname="T.Bad &amp; co" result="Failed"><failure><message><![CDATA[Expected 1 but was 2]]></message>
<stack-trace><![CDATA[at T.Bad()]]></stack-trace></failure></test-case>
<test-case id="4" name="Skip" fullname="T.Skip" result="Skipped"><reason><message><![CDATA[later]]></message></reason></test-case>
</test-suite></test-run>"#;
        let r = parse_nunit(xml);
        assert_eq!(r["total"], 3);
        assert_eq!(r["failed"], 1);
        let f = &r["failures"][0];
        assert_eq!(f["fullName"], "T.Bad & co");
        assert_eq!(f["message"], "Expected 1 but was 2");
        assert_eq!(f["stackTrace"], "at T.Bad()");
        assert_eq!(r["failures"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn script_shots() {
        // Relative paths are made absolute; a "C:/..." path is absolute only on Windows.
        let s = "{\"steps\": [ // first\n {\"wait\": 2, \"screenshot\": \"shots/a.png\"}, /* b */ {\"quit\": true}]}";
        assert_eq!(script_screenshots(s), vec![abs(Path::new("shots/a.png"))]);
    }
}
