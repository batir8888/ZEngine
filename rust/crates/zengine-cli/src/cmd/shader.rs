//! `zengine shader ...`: compiling shaders with DXC as the renderer does (generated property header, `#include`s
//! expanded with `#line` markers, `ZENGINE=1`), with DXC's errors as diagnostics.

use std::path::{Path, PathBuf};

use serde_json::json;
use zengine_assets::{AssetDatabase, AssetType};
use zengine_core::Json;
use zengine_render::dxc::{self, Stage};
use zengine_render::shader::{ComputeShaderAsset, ShaderAsset, expand_includes, resolve_include};
use zengine_render::shadergraph::{ShaderGraph, database_loader, generate_shader};

use crate::cli::{Global, ShaderCacheCmd, ShaderCmd, ShaderStage};
use crate::exit::{CliError, CliResult, Diag, Kind};
use crate::output::{Out, Report};
use crate::project;
use crate::spawn;
use crate::workspace::Workspace;
use zengine_remote::ops::project::walk_all;

pub fn run(g: &Global, cmd: &ShaderCmd, out: &Out) -> CliResult<Report> {
    match cmd {
        ShaderCmd::Compile { file, entry, stage, defines } => compile(g, file, entry.as_deref(), *stage, defines),
        ShaderCmd::Check => check(g, out),
        ShaderCmd::Cache(ShaderCacheCmd::Clear { w }) => cache_clear(w.dry_run),
    }
}

fn stage_of(s: ShaderStage) -> Stage {
    match s {
        ShaderStage::Vs => Stage::Vertex,
        ShaderStage::Ps => Stage::Fragment,
        ShaderStage::Cs => Stage::Compute,
    }
}

fn stage_name(s: Stage) -> &'static str {
    match s {
        Stage::Vertex => "vs",
        Stage::Fragment => "ps",
        Stage::Compute => "cs",
    }
}

/// DXC must be there before anything is reported as a compile error.
fn ensure_dxc() -> CliResult<PathBuf> {
    let p = dxc::dxc_path();
    if p.is_file() {
        return Ok(p.to_path_buf());
    }
    spawn::which(&p.to_string_lossy()).ok_or_else(|| {
        CliError::new(
            Kind::ToolMissing,
            "DXC was not found: set ZENGINE_DXC, put dxc next to zengine (dxc/bin/x64), or run scripts/fetch-dxc.ps1",
        )
    })
}

/// `file:line:col: severity: message` lines of DXC (clang style); other lines are kept on the previous message.
pub fn parse_dxc(text: &str) -> Vec<Diag> {
    let mut out: Vec<Diag> = Vec::new();
    for line in text.lines() {
        let found = ["error", "warning", "note", "fatal error"].iter().find_map(|sev| {
            let key = format!(": {sev}: ");
            line.find(&key).map(|i| (*sev, i, key.len()))
        });
        let Some((sev, i, klen)) = found else { continue };
        let head = &line[..i];
        let mut parts = head.rsplitn(3, ':');
        let (col, ln, file) = (parts.next(), parts.next(), parts.next());
        let (Some(col), Some(ln), Some(file)) = (col, ln, file) else { continue };
        let (Ok(col), Ok(ln)) = (col.trim().parse::<u32>(), ln.trim().parse::<u32>()) else { continue };
        if sev == "note" {
            continue;
        }
        out.push(Diag {
            severity: if sev == "warning" { "warning".into() } else { "error".into() },
            file: file.trim().to_owned(),
            line: ln,
            col,
            id: "DXC".into(),
            message: line[i + klen..].trim().to_owned(),
        });
    }
    out
}

/// One DXC run.
struct Job {
    file: String,
    entry: String,
    stage: Stage,
    source: String,
    defines: Vec<String>,
}

/// What a shader file compiles to: its jobs, or the errors before DXC (parse, includes, graph generation).
fn jobs_for(
    db: &AssetDatabase,
    label: &str,
    text: &str,
    entry: Option<&str>,
    stage: Option<ShaderStage>,
    defines: &[String],
) -> Result<Vec<Job>, Vec<Diag>> {
    let pre = |msg: String| {
        vec![Diag { severity: "error".into(), file: label.into(), line: 0, col: 0, id: "SHADER".into(), message: msg }]
    };
    let ext = Path::new(label).extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    let mut defs: Vec<String> = defines.to_vec();
    defs.push("ZENGINE=1".into());
    let mut resolve = |name: &str, from: &str| resolve_include(db, name, from);
    let job = |entry: &str, stage: Stage, source: &str| Job {
        file: label.to_owned(),
        entry: entry.to_owned(),
        stage,
        source: source.to_owned(),
        defines: defs.clone(),
    };
    match ext.as_str() {
        "shader" | "shadergraph" => {
            let text = if ext == "shadergraph" {
                let g = serde_json::from_str::<Json>(text)
                    .ok()
                    .and_then(|j| ShaderGraph::from_json(&j))
                    .ok_or_else(|| pre("Not a valid shader graph".into()))?;
                let name = Path::new(label).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
                let loader = database_loader(db);
                let out = generate_shader(&g, &name, label, None, 0, &loader);
                if !out.errors.is_empty() {
                    return Err(out.errors.into_iter().flat_map(&pre).collect());
                }
                out.shader_text
            } else {
                text.to_owned()
            };
            let s = ShaderAsset::parse(&text, label);
            if !s.errors.is_empty() {
                return Err(s.errors.iter().flat_map(|e| pre(e.clone())).collect());
            }
            // Every pass: its entry points (or the one asked for) over its own source.
            let mut jobs = Vec::new();
            for p in &s.passes {
                let source = expand_includes(&s.pass_source(p), &s.path, 1, &mut resolve).map_err(pre)?;
                match entry {
                    Some(e) => {
                        let st = match stage {
                            Some(st) => stage_of(st),
                            None if e == p.vertex_entry => Stage::Vertex,
                            None if e == p.fragment_entry => Stage::Fragment,
                            None => continue,
                        };
                        jobs.push(job(e, st, &source));
                    }
                    None => {
                        jobs.push(job(&p.vertex_entry, Stage::Vertex, &source));
                        jobs.push(job(&p.fragment_entry, Stage::Fragment, &source));
                    }
                }
            }
            if let (true, Some(e)) = (jobs.is_empty(), entry) {
                return Err(pre(format!("Give --stage for the entry point '{e}'")));
            }
            Ok(jobs)
        }
        "compute" => {
            let c = ComputeShaderAsset::parse(text, label);
            if !c.errors.is_empty() {
                return Err(c.errors.iter().flat_map(|e| pre(e.clone())).collect());
            }
            let source = expand_includes(&c.source, &c.path, 1, &mut resolve).map_err(pre)?;
            let kernels: Vec<String> = match entry {
                Some(e) => vec![e.to_owned()],
                None => c.kernels.clone(),
            };
            Ok(kernels.iter().map(|k| job(k, Stage::Compute, &source)).collect())
        }
        "shadersubgraph" => Err(pre("A sub graph compiles as part of the shader graphs that use it".into())),
        _ => {
            let Some(st) = stage else {
                return Err(pre("Give --stage vs|ps|cs (and --entry) for an HLSL file".into()));
            };
            let source = expand_includes(text, label, 1, &mut resolve).map_err(pre)?;
            Ok(vec![job(entry.unwrap_or("main"), stage_of(st), &source)])
        }
    }
}

/// Runs the jobs dynamically across all CPU cores (work-stealing); per job: Ok(SPIR-V words) or DXC's diagnostics.
fn run_jobs(jobs: &[Job]) -> Vec<Result<usize, (Vec<Diag>, String)>> {
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};
    if jobs.is_empty() {
        return Vec::new();
    }
    let workers = std::thread::available_parallelism().map_or(4, |n| n.get()).min(jobs.len());
    let next = AtomicUsize::new(0);
    type JobOut = Result<usize, (Vec<Diag>, String)>;
    let slots: Vec<Mutex<Option<JobOut>>> = (0..jobs.len()).map(|_| Mutex::new(None)).collect();
    std::thread::scope(|s| {
        for _ in 0..workers {
            s.spawn(|| {
                loop {
                    let idx = next.fetch_add(1, Ordering::Relaxed);
                    let Some(j) = jobs.get(idx) else { break };
                    let res = match dxc::compile(&j.source, &j.entry, j.stage, &j.defines) {
                        Ok(words) => Ok(words.len()),
                        Err(text) => {
                            let mut d = parse_dxc(&text);
                            if d.is_empty() {
                                d.push(Diag {
                                    severity: "error".into(),
                                    file: j.file.clone(),
                                    line: 0,
                                    col: 0,
                                    id: "DXC".into(),
                                    message: text.lines().next().unwrap_or("compile failed").to_owned(),
                                });
                            }
                            Err((d, text))
                        }
                    };
                    *slots[idx].lock().unwrap_or_else(|e| e.into_inner()) = Some(res);
                }
            });
        }
    });
    slots.into_iter().map(|m| m.into_inner().unwrap_or_else(|e| e.into_inner()).expect("shader job result")).collect()
}

/// The project's asset database when there is a project (for `#include "Assets/..."`), else an empty one.
fn database(g: &Global) -> (Option<Workspace<'static>>, AssetDatabase) {
    match project::find(g.project.as_deref()).and_then(|r| Workspace::open(&r, crate::workspace::Access::Read)) {
        Ok(ws) => (Some(ws), AssetDatabase::new()),
        Err(_) => (None, AssetDatabase::new()),
    }
}

fn compile(
    g: &Global,
    file: &str,
    entry: Option<&str>,
    stage: Option<ShaderStage>,
    defines: &[String],
) -> CliResult<Report> {
    ensure_dxc()?;
    let (ws, empty) = database(g);
    let db = ws.as_ref().map_or(&empty, |w| &w.db);
    // A project asset is labelled by its project path (as the renderer reports it), any other file by its path.
    let (abs, label) = match &ws {
        Some(w) if w.asset(file).is_ok_and(|a| !a.is_folder) => {
            let a = w.asset(file).expect("checked");
            (w.absolute(&a.path), a.path)
        }
        _ => {
            let p = std::path::absolute(file).unwrap_or_else(|_| PathBuf::from(file));
            (p.clone(), p.to_string_lossy().replace('\\', "/"))
        }
    };
    let text = zengine_core::files::read_text_file(&abs)
        .map_err(|e| CliError::new(Kind::NotFound, format!("Cannot read {}: {e}", abs.display())))?;
    let jobs = jobs_for(db, &label, &text, entry, stage, defines)
        .map_err(|d| CliError::new(Kind::CompileErrors, format!("{label} does not compile")).with_diagnostics(d))?;
    let results = run_jobs(&jobs);
    let mut diags = Vec::new();
    let mut entries = Vec::new();
    let mut human = String::new();
    for (j, r) in jobs.iter().zip(&results) {
        match r {
            Ok(words) => {
                human += &format!("ok      {} {} ({} SPIR-V words)\n", stage_name(j.stage), j.entry, words);
                entries.push(json!({"entry": j.entry, "stage": stage_name(j.stage), "ok": true, "spirvWords": words}));
            }
            Err((d, text)) => {
                human += &format!("failed  {} {}\n", stage_name(j.stage), j.entry);
                entries.push(json!({"entry": j.entry, "stage": stage_name(j.stage), "ok": false, "output": text}));
                diags.extend(d.iter().cloned());
            }
        }
    }
    let data =
        json!({"file": label, "entries": entries, "diagnostics": diags.iter().map(Diag::to_json).collect::<Vec<_>>()});
    if results.iter().any(Result::is_err) {
        return Err(CliError::new(Kind::CompileErrors, format!("{label} does not compile"))
            .with_diagnostics(diags)
            .with_data(data)
            .with_human(human));
    }
    let warnings: Vec<String> =
        diags.iter().map(|d| format!("{}({},{}): {}", d.file, d.line, d.col, d.message)).collect();
    Ok(Report::new(data).human(human.trim_end().to_string()).warnings(warnings))
}

fn check(g: &Global, out: &Out) -> CliResult<Report> {
    ensure_dxc()?;
    let ws = Workspace::open(&project::find(g.project.as_deref())?, crate::workspace::Access::Read)?;
    let files: Vec<String> = ws
        .db
        .all()
        .iter()
        .filter(|r| r.path.starts_with("Assets/"))
        .filter(|r| {
            r.asset_type == AssetType::ComputeShader
                || (r.asset_type == AssetType::Shader
                    && (r.path.ends_with(".shader") || r.path.ends_with(".shadergraph")))
        })
        .map(|r| r.path.clone())
        .collect();
    let mut jobs = Vec::new();
    let mut failed: Vec<(String, Vec<Diag>)> = Vec::new();
    for f in &files {
        out.progress(&format!("Compiling {f}"));
        let text = zengine_core::files::read_text_file(ws.absolute(f)).unwrap_or_default();
        match jobs_for(&ws.db, f, &text, None, None, &[]) {
            Ok(j) => jobs.extend(j),
            Err(d) => failed.push((f.clone(), d)),
        }
    }
    let results = run_jobs(&jobs);
    for (j, r) in jobs.iter().zip(&results) {
        if let Err((d, _)) = r {
            match failed.iter_mut().find(|(f, _)| *f == j.file) {
                Some((_, all)) => all.extend(d.iter().cloned()),
                None => failed.push((j.file.clone(), d.clone())),
            }
        }
    }
    let mut human = String::new();
    let list: Vec<Json> = files
        .iter()
        .map(|f| {
            let errs = failed.iter().find(|(x, _)| x == f).map(|(_, d)| d.clone()).unwrap_or_default();
            let n = jobs.iter().filter(|j| &j.file == f).count();
            human += &format!("{}  {f}\n", if errs.is_empty() { "ok    " } else { "failed" });
            json!({"file": f, "ok": errs.is_empty(), "entries": n, "diagnostics": errs.iter().map(Diag::to_json).collect::<Vec<_>>()})
        })
        .collect();
    let nfail = failed.len();
    human += &format!("{} shader(s), {nfail} failed", files.len());
    let data = json!({"shaders": list, "failed": nfail});
    if nfail > 0 {
        let diags: Vec<Diag> = failed.into_iter().flat_map(|(_, d)| d).collect();
        return Err(CliError::new(Kind::CompileErrors, format!("{nfail} shader(s) do not compile"))
            .with_diagnostics(diags)
            .with_data(data)
            .with_human(human));
    }
    Ok(Report::new(data).human(human).warnings(ws.warnings()))
}

fn cache_clear(dry_run: bool) -> CliResult<Report> {
    let dir = zengine_render::program::cache_dir();
    let mut entries = Vec::new();
    walk_all(&dir, &mut entries);
    let (files, bytes) = entries
        .iter()
        .filter_map(|p| p.metadata().ok())
        .filter(|m| m.is_file())
        .fold((0u64, 0u64), |(n, b), m| (n + 1, b + m.len()));
    if !dry_run && dir.exists() {
        std::fs::remove_dir_all(&dir)
            .map_err(|e| CliError::new(Kind::Internal, format!("Cannot delete {}: {e}", dir.display())))?;
    }
    let human = format!(
        "{}{}: {files} files, {:.1} MB",
        if dry_run { "(dry run) would delete " } else { "Deleted " },
        dir.display(),
        bytes as f64 / 1048576.0
    );
    Ok(Report::new(json!({"dir": dir.display().to_string(), "files": files, "bytes": bytes, "dryRun": dry_run}))
        .human(human))
}

#[cfg(test)]
mod tests {
    use super::parse_dxc;

    #[test]
    fn dxc_diagnostics() {
        let text = "Assets/Shaders/Glow.shader:12:5: error: use of undeclared identifier 'foo'\n    foo = 1;\n    ^\n\
                    C:/Shaders/x.hlsl:3:1: warning: implicit truncation\nshader:1:1: note: here\n";
        let d = parse_dxc(text);
        assert_eq!(d.len(), 2);
        assert_eq!((d[0].file.as_str(), d[0].line, d[0].col), ("Assets/Shaders/Glow.shader", 12, 5));
        assert_eq!(d[0].message, "use of undeclared identifier 'foo'");
        assert_eq!((d[1].file.as_str(), d[1].severity.as_str()), ("C:/Shaders/x.hlsl", "warning"));
    }
}
