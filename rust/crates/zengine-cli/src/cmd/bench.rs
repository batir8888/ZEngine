//! `zengine bench ...`: frame-time benchmarks of the player (`zengine-player --headless --bench`) and their
//! comparison (the port of `tools/bench/compare.py`: the same metrics, lower is better except fps, a change beyond
//! the noise threshold is "better" or "worse").

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

use serde_json::json;
use zengine_core::Json;

use crate::cli::{BenchCmd, Global};
use crate::exit::{CliError, CliResult, Kind, err};
use crate::output::{Out, Report};
use crate::project;
use crate::spawn::{self, Tool};

pub fn run(g: &Global, cmd: &BenchCmd, out: &Out) -> CliResult<Report> {
    match cmd {
        BenchCmd::Run { scenes, frames, warmup, out: dir, size, compile } => {
            bench_run(g, scenes, *frames, *warmup, dir.as_deref(), size.as_deref(), *compile, out)
        }
        BenchCmd::Compare { base, new, threshold, fail_on_worse } => compare(base, new, *threshold, *fail_on_worse),
    }
}

// ------------------------------------------------------------------------------------------------ run

#[allow(clippy::too_many_arguments)]
fn bench_run(
    g: &Global,
    scenes: &[String],
    frames: i32,
    warmup: i32,
    dir: Option<&Path>,
    size: Option<&str>,
    compile: bool,
    out: &Out,
) -> CliResult<Report> {
    if frames <= 0 || warmup < 0 {
        return err(Kind::Usage, "--frames must be positive and --warmup not negative");
    }
    let root = project::find(g.project.as_deref())?;
    let player = spawn::find_tool(Tool::Player, g.player.as_deref())?;
    let dir = match dir {
        Some(d) => std::path::absolute(d).unwrap_or_else(|_| d.to_path_buf()),
        None => root.join("Logs").join("Bench").join(timestamp()),
    };
    std::fs::create_dir_all(&dir)
        .map_err(|e| CliError::new(Kind::Internal, format!("Cannot create {}: {e}", dir.display())))?;
    let size = size.map(super::batch::parse_size).transpose()?;
    // No scene: the game's first scene, as the player picks it.
    let list: Vec<Option<&String>> = if scenes.is_empty() { vec![None] } else { scenes.iter().map(Some).collect() };
    let mut results = Vec::new();
    let mut human = format!("{:<28} {:>9} {:>9} {:>9} {:>8}\n", "benchmark", "avg ms", "p95 ms", "p99 ms", "fps");
    for (i, scene) in list.iter().enumerate() {
        let name = scene
            .map(|s| Path::new(s).file_stem().map(|x| x.to_string_lossy().into_owned()).unwrap_or_else(|| s.clone()))
            .unwrap_or_else(|| "start".into());
        let file = dir.join(format!("{name}.json"));
        let _ = std::fs::remove_file(&file);
        let mut args: Vec<OsString> = vec!["--project".into(), root.as_os_str().into(), "--headless".into()];
        args.extend(["--no-audio".into(), "--bench".into(), file.as_os_str().into()]);
        args.extend(["--frames".into(), frames.to_string().into(), "--warmup".into(), warmup.to_string().into()]);
        if let Some(s) = scene {
            args.extend(["--scene".into(), s.into()]);
        }
        if let Some((w, h)) = size {
            args.extend(["--width".into(), w.to_string().into(), "--height".into(), h.to_string().into()]);
        }
        // Compiled once, before the first scene: later runs measure the same code.
        if compile && i == 0 {
            args.push("--compile".into());
        }
        let log = dir.join(format!("{name}.log"));
        args.extend(["--log-file".into(), log.as_os_str().into()]);
        out.progress(&format!("Benchmark {name}: {warmup} warm-up + {frames} measured frames"));
        let timeout = g.timeout.map(std::time::Duration::from_secs);
        let run = spawn::run(out, &player, &args, &[], timeout)?;
        let doc = zengine_core::files::read_text_file(&file).ok().and_then(|t| serde_json::from_str::<Json>(&t).ok());
        let Some(doc) = doc.filter(|_| run.code == 0) else {
            let why = run.errors().first().cloned().unwrap_or_else(|| format!("exit {}", run.code));
            return Err(CliError::new(Kind::RunFailed, format!("Benchmark {name} failed: {why}")).with_data(
                json!({"out": dir.display().to_string(), "results": results, "log": log.display().to_string()}),
            ));
        };
        let f = &doc["frame"];
        let n = |k: &str| f.get(k).and_then(Json::as_f64).map_or("-".into(), |v| format!("{v:.2}"));
        human += &format!("{name:<28} {:>9} {:>9} {:>9} {:>8}\n", n("avg"), n("p95"), n("p99"), n("fps"));
        results.push(json!({"name": name, "scene": scene, "file": file.display().to_string(), "result": doc}));
    }
    human += &format!("Results: {} (`zengine bench compare <base> <new>`)", dir.display());
    Ok(Report::new(json!({"out": dir.display().to_string(), "results": results})).human(human))
}

fn timestamp() -> String {
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    // UTC date-time without a calendar crate: days since 1970 -> civil date (Howard Hinnant's algorithm).
    let (days, rem) = ((secs / 86400) as i64, secs % 86400);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}{m:02}{d:02}-{:02}{:02}{:02}", rem / 3600, rem % 3600 / 60, rem % 60)
}

// ------------------------------------------------------------------------------------------------ compare

/// Result files by name: every `*.json` of a folder, or one file.
fn load(p: &Path) -> CliResult<BTreeMap<String, Json>> {
    let read = |f: &Path| -> CliResult<Json> {
        let text = zengine_core::files::read_text_file(f)
            .map_err(|e| CliError::new(Kind::NotFound, format!("Cannot read {}: {e}", f.display())))?;
        serde_json::from_str(&text)
            .map_err(|e| CliError::new(Kind::Usage, format!("{} is not a benchmark result: {e}", f.display())))
    };
    let stem = |f: &Path| f.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let mut runs = BTreeMap::new();
    if p.is_dir() {
        let mut files: Vec<PathBuf> = std::fs::read_dir(p)
            .map_err(|e| CliError::new(Kind::NotFound, format!("Cannot read {}: {e}", p.display())))?
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|f| f.extension().is_some_and(|x| x == "json"))
            .collect();
        files.sort();
        for f in files {
            runs.insert(stem(&f), read(&f)?);
        }
        if runs.is_empty() {
            return err(Kind::NotFound, format!("No benchmark results (*.json) in {}", p.display()));
        }
    } else if p.is_file() {
        runs.insert(stem(p), read(p)?);
    } else {
        return err(Kind::NotFound, format!("{} does not exist", p.display()));
    }
    Ok(runs)
}

/// One result file as (metric, value) rows, in the order compare.py prints them.
pub fn metrics(doc: &Json) -> Vec<(String, Json)> {
    if doc["app"] == "micro" {
        return doc["results"]
            .as_object()
            .into_iter()
            .flatten()
            .map(|(k, v)| (format!("{k} ({})", v["unit"].as_str().unwrap_or("")), v["value"].clone()))
            .collect();
    }
    let frame = &doc["frame"];
    let mut out: Vec<(String, Json)> = ["avg", "p95", "p99", "max"]
        .into_iter()
        .filter_map(|k| frame.get(k).map(|v| (format!("frame.{k} ms"), v.clone())))
        .collect();
    if let Some(v) = frame.get("fps") {
        out.push(("fps".into(), v.clone()));
    }
    if let Some(v) = doc.get("longFrames") {
        out.push(("frames > 50 ms".into(), v.clone()));
    }
    // Where the slowest frame went: its biggest profiler track (e.g. Present for a compositor stall).
    if let Some(tracks) = doc.pointer("/slowestFrame/tracks").and_then(Json::as_object)
        && let Some((name, ms)) =
            tracks.iter().filter_map(|(k, v)| v.as_f64().map(|v| (k, v))).max_by(|a, b| a.1.total_cmp(&b.1))
    {
        out.push(("slowest frame in".into(), json!(format!("{name} {ms:.0} ms"))));
    }
    out.extend(
        [
            "startupMs",
            "sceneLoadMs",
            "firstFrameMs",
            "projectOpenMs",
            "memoryMB",
            "gpuMemoryMB",
            "cpuPercent",
            "cpuMsPerFrame",
        ]
        .into_iter()
        .filter_map(|k| doc.get(k).map(|v| (k.into(), v.clone()))),
    );
    if let Some(v) = doc.pointer("/managed/allocatedPerFrame") {
        out.push(("managed bytes/frame".into(), v.clone()));
    }
    if let Some(v) = doc.pointer("/managed/gen0") {
        out.push(("managed gen0".into(), v.clone()));
    }
    if let Some(f) = doc.get("focused").and_then(Json::as_bool) {
        out.push(("focused".into(), json!(if f { "yes" } else { "NO (throttled)" })));
    }
    if doc.get("displayOff").and_then(Json::as_bool) == Some(true) {
        out.push(("display went off".into(), json!("yes (not representative)")));
    }
    if let Some(r) = doc.get("renderer") {
        out.push(("drawCalls".into(), r.get("drawCalls").cloned().unwrap_or(Json::Null)));
    }
    let mut tracks: Vec<(&String, &Json)> = doc["tracks"].as_object().into_iter().flatten().collect();
    tracks.sort_by(|a, b| a.0.cmp(b.0));
    out.extend(
        tracks.into_iter().map(|(name, t)| (format!("  {name} ms"), t.get("avg").cloned().unwrap_or(Json::Null))),
    );
    out
}

fn fmt(v: &Json) -> String {
    match v {
        Json::Null => "-".into(),
        Json::Number(n) if n.is_f64() => {
            let f = n.as_f64().unwrap_or(0.0);
            if f.abs() < 100.0 { format!("{f:.3}") } else { format!("{f:.1}") }
        }
        Json::String(s) => s.clone(),
        other => other.to_string(),
    }
}

/// One metric of base and new: the change in percent and whether it is beyond the noise (lower is better, except
/// fps).
pub fn verdict(metric: &str, base: &Json, new: &Json, threshold: f64) -> (Option<f64>, Option<&'static str>) {
    let (Some(a), Some(b)) = (base.as_f64(), new.as_f64()) else { return (None, None) };
    if a == 0.0 {
        return (None, None);
    }
    let pct = (b - a) * 100.0 / a.abs();
    let better = if metric == "fps" { pct > 0.0 } else { pct < 0.0 };
    let v = if pct.abs() < threshold {
        "same"
    } else if better {
        "better"
    } else {
        "worse"
    };
    (Some(pct), Some(v))
}

fn compare(base: &Path, new: &Path, threshold: f64, fail_on_worse: bool) -> CliResult<Report> {
    let a = load(base)?;
    let mut b = load(new)?;
    // Two single files compare with each other whatever their names.
    if base.is_file() && new.is_file() && a.len() == 1 && b.len() == 1 {
        let doc = b.into_values().next().unwrap_or(Json::Null);
        b = BTreeMap::from([(a.keys().next().cloned().unwrap_or_default(), doc)]);
    }
    let names: std::collections::BTreeSet<&String> = a.keys().chain(b.keys()).collect();
    let mut benchmarks = Vec::new();
    let (mut worse, mut better) = (0, 0);
    let mut human = String::new();
    for name in names {
        let ma = a.get(name).map(metrics).unwrap_or_default();
        let mb = b.get(name).map(metrics).unwrap_or_default();
        human += &format!("\n== {name}\n  {:<40} {:>12} {:>12} {:>9}\n", "metric", "base", "new", "change");
        let mut keys: Vec<&String> = ma.iter().map(|(k, _)| k).collect();
        keys.extend(mb.iter().map(|(k, _)| k).filter(|k| !ma.iter().any(|(x, _)| x == *k)));
        let mut rows = Vec::new();
        for k in keys {
            let va = ma.iter().find(|(x, _)| x == k).map(|(_, v)| v.clone()).unwrap_or(Json::Null);
            let vb = mb.iter().find(|(x, _)| x == k).map(|(_, v)| v.clone()).unwrap_or(Json::Null);
            let (pct, v) = verdict(k, &va, &vb, threshold);
            match v {
                Some("worse") => worse += 1,
                Some("better") => better += 1,
                _ => {}
            }
            let change = pct.map(|p| format!("{p:+.1}%")).unwrap_or_default();
            let mark = match v {
                Some("worse") => "  WORSE",
                Some("better") => "  better",
                _ => "",
            };
            human += &format!("  {k:<40} {:>12} {:>12} {:>9}{mark}\n", fmt(&va), fmt(&vb), change);
            rows.push(json!({"metric": k.trim_start(), "base": va, "new": vb, "changePct": pct, "verdict": v}));
        }
        benchmarks.push(
            json!({"name": name, "inBase": a.contains_key(name), "inNew": b.contains_key(name), "metrics": rows}),
        );
    }
    human += &format!("\n{worse} worse, {better} better beyond the {threshold}% noise threshold");
    let data = json!({"threshold": threshold, "worse": worse, "better": better, "benchmarks": benchmarks});
    if fail_on_worse && worse > 0 {
        return Err(CliError::new(Kind::ChecksFailed, format!("{worse} metric(s) got worse beyond {threshold}%"))
            .with_data(data)
            .with_human(human.trim_start().to_owned()));
    }
    Ok(Report::new(data).human(human.trim_start().to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn metrics_and_verdicts() {
        let doc = json!({"frame": {"avg": 4.0, "p95": 6.0, "fps": 250.0}, "startupMs": 900, "renderer": {"drawCalls": 12},
            "managed": {"allocatedPerFrame": 0.0}, "slowestFrame": {"tracks": {"Present": 3.0, "Tick": 9.0}},
            "tracks": {"Render": {"avg": 1.5}, "Engine.Tick": {"avg": 2.0}}});
        let m = metrics(&doc);
        let names: Vec<&str> = m.iter().map(|(k, _)| k.as_str()).collect();
        assert_eq!(names[..4], ["frame.avg ms", "frame.p95 ms", "fps", "slowest frame in"]);
        assert_eq!(m[3].1, "Tick 9 ms");
        assert_eq!(names.last(), Some(&"  Render ms"));
        assert_eq!(verdict("frame.avg ms", &json!(4.0), &json!(5.0), 5.0), (Some(25.0), Some("worse")));
        assert_eq!(verdict("fps", &json!(100.0), &json!(110.0), 5.0), (Some(10.0), Some("better")));
        assert_eq!(verdict("frame.avg ms", &json!(4.0), &json!(4.1), 5.0).1, Some("same"));
        assert_eq!(verdict("x", &json!("a"), &json!(1), 5.0), (None, None));
        let micro = metrics(&json!({"app": "micro", "results": {"spawn.1k": {"value": 3.5, "unit": "ms"}}}));
        assert_eq!(micro, vec![("spawn.1k (ms)".to_string(), json!(3.5))]);
        assert_eq!(timestamp().len(), 15);
    }
}
