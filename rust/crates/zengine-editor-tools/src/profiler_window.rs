//! The Profiler window (C++ `ProfilerWindow.cpp`; its UI is `build_profiler_ui` in `diagnostics_uitk`): frame time
//! history and the tracks of `zengine_platform::Profiler` as a call tree or a flat list, pause
//! (`EditorApp::profiler_paused`), frame selection, CSV export. This file holds the window's state and the table model.

use std::collections::HashMap;
use std::path::Path;

use zengine_math::Vec2;
use zengine_platform::Profiler;
use zengine_platform::profiler::HISTORY;

use zengine_editor_core::app::EditorApp;

/// The virtual group the GPU pass timings (`"GPU.<pass>"`) are shown under in the call tree.
pub const GPU_GROUP: &str = "GPU";

pub use zengine_editor_core::panels::profiler_window::{ProfilerTab, SortBy, State};

/// A row of the scope table.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Row {
    /// Track name, or `GPU_GROUP` for the GPU group.
    pub key: String,
    /// Shown name: in the tree without the prefix it shares with its parent ("Render.Gather" under "Render.Scene"
    /// is "Gather", "GPU.Opaque" under "GPU" is "Opaque").
    pub label: String,
    pub depth: u32,
    pub has_children: bool,
    pub open: bool,
    pub group: bool,
    /// Milliseconds in the shown frame.
    pub total: f32,
    pub self_ms: f32,
    pub calls: u32,
    pub average: f32,
    pub peak: f32,
}

/// Frame time statistics over the recorded history.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct FrameStats {
    pub frames: usize,
    /// Milliseconds of the shown frame.
    pub shown: f32,
    pub average: f32,
    /// 99th percentile.
    pub p99: f32,
    pub peak: f32,
    /// Frames over the budget.
    pub over_budget: usize,
    /// GPU time of the shown frame (sum of the `GPU.*` tracks).
    pub gpu: f32,
}

/// Whether a frame time is over the budget. VSync-paced frames land on the budget give or take timer jitter, so a few
/// percent over still counts as within it.
pub fn over_budget(ms: f32, budget_ms: f32) -> bool {
    ms > budget_ms * 1.05
}

pub fn is_root_gpu_track(prof: &Profiler, name: &str) -> bool {
    name.starts_with("GPU.") && !prof.track(name).and_then(|t| t.parent).is_some_and(|p| p.starts_with("GPU."))
}

/// Returns the most recent frame (`ago`) whose GPU timestamp harvest has already populated at least one root pass.
pub fn latest_harvested_gpu_ago(prof: &Profiler) -> Option<usize> {
    let n = prof.recorded();
    (0..n).find(|&ago| {
        let slot = prof.slot(ago);
        prof.tracks().iter().filter(|t| is_root_gpu_track(prof, t.name)).fold(0.0f32, |a, t| a + t.history[slot]) > 0.0
    })
}

pub fn frame_stats(prof: &Profiler, ago: usize, budget_ms: f32) -> FrameStats {
    let n = prof.recorded();
    let mut s = FrameStats { frames: n, ..Default::default() };
    // Sum only root GPU passes so nested passes (`GPU.Opaque` inside `GPU.Main`, `GPU.Post.*` inside
    // `GPU.PostProcess`) are never double-counted.
    let slot = prof.slot(ago);
    s.gpu = prof.tracks().iter().filter(|t| is_root_gpu_track(prof, t.name)).fold(0.0, |a, t| a + t.history[slot]);
    // GPU timestamps arrive a few frames late; in live view (`ago == 0`), fall back to the latest harvested root sum.
    if s.gpu == 0.0 && ago == 0 && prof.last_gpu_root_ms > 0.0 {
        s.gpu = prof.last_gpu_root_ms;
    }
    let Some(frame) = prof.track("Frame") else { return s };
    if n == 0 {
        return s;
    }
    let mut v: Vec<f32> = (0..n).map(|ago| frame.history[prof.slot(ago)]).collect();
    s.shown = frame.history[slot];
    s.average = v.iter().sum::<f32>() / n as f32;
    s.over_budget = v.iter().filter(|&&x| over_budget(x, budget_ms)).count();
    v.sort_by(f32::total_cmp);
    s.peak = v[n - 1];
    s.p99 = v[((n as f32 * 0.99).ceil() as usize).clamp(1, n) - 1];
    s
}

struct Node {
    total: f32,
    calls: u32,
    average: f32,
    peak: f32,
    group: bool,
    children: Vec<String>,
}

/// The table rows for frame `ago` (0 = newest) in the window's view mode, sort order and filter.
pub fn build_rows(prof: &Profiler, st: &State, ago: usize) -> Vec<Row> {
    let slot = prof.slot(ago);
    let has_frame = prof.track("Frame").is_some();
    let mut nodes: HashMap<String, Node> = HashMap::new();
    for t in prof.tracks() {
        nodes.insert(
            t.name.to_owned(),
            Node {
                total: t.history[slot],
                calls: t.calls[slot],
                average: t.average,
                peak: t.peak,
                group: false,
                children: Vec::new(),
            },
        );
    }
    // Parent in the tree: GPU passes go to their group, top-level CPU scopes under "Frame" (its self time is then the
    // untracked part of the frame), nested scopes under their recorded parent unless that makes a cycle.
    let parent_of = |name: &str| -> Option<String> {
        if name == "Frame" {
            return None;
        }
        if name.starts_with("GPU.") {
            // Preserve true GPU pass nesting (`GPU.Opaque` under `GPU.Main`, `GPU.Post.*` under `GPU.PostProcess`);
            // only root GPU passes hang directly off the virtual `GPU` group.
            if let Some(p) = prof.track(name).and_then(|t| t.parent)
                && p.starts_with("GPU.")
                && p != name
            {
                return Some(p.to_owned());
            }
            return Some(GPU_GROUP.to_owned());
        }
        let top = || has_frame.then(|| "Frame".to_owned());
        let Some(p) = prof.track(name).and_then(|t| t.parent) else { return top() };
        // Walk up: a cycle or a parent that is not a track falls back to the top level.
        let mut cur = p;
        for _ in 0..64 {
            if cur == name {
                return top();
            }
            match prof.track(cur).and_then(|t| t.parent) {
                Some(next) => cur = next,
                None => return Some(p.to_owned()),
            }
        }
        top()
    };
    let parents: HashMap<&str, Option<String>> = prof.tracks().iter().map(|t| (t.name, parent_of(t.name))).collect();
    let mut roots: Vec<String> = Vec::new();
    if st.hierarchy {
        if prof.tracks().iter().any(|t| is_root_gpu_track(prof, t.name)) {
            // The group's history is the per-frame sum of root GPU passes (never double-counting nested passes).
            let mut hist = [0.0f32; HISTORY];
            let mut calls = 0;
            for t in prof.tracks().iter().filter(|t| is_root_gpu_track(prof, t.name)) {
                for (h, v) in hist.iter_mut().zip(&t.history) {
                    *h += v;
                }
                calls += t.calls[slot];
            }
            let n = prof.recorded().max(1);
            nodes.insert(
                GPU_GROUP.to_owned(),
                Node {
                    total: hist[slot],
                    calls,
                    average: hist.iter().sum::<f32>() / n as f32,
                    peak: hist.iter().copied().fold(0.0, f32::max),
                    group: true,
                    children: Vec::new(),
                },
            );
        }
        for t in prof.tracks() {
            match &parents[t.name] {
                Some(p) if nodes.contains_key(p) => nodes.get_mut(p).unwrap().children.push(t.name.to_owned()),
                _ => roots.push(t.name.to_owned()),
            }
        }
        if nodes.contains_key(GPU_GROUP) {
            roots.push(GPU_GROUP.to_owned());
        }
    } else {
        roots = prof.tracks().iter().map(|t| t.name.to_owned()).collect();
    }

    // Self time: total minus the children's totals (the tree's children, also in the flat list).
    let mut self_ms: HashMap<String, f32> =
        prof.tracks().iter().map(|t| (t.name.to_owned(), t.history[slot])).collect();
    for t in prof.tracks() {
        if let Some(p) = &parents[t.name]
            && let Some(v) = self_ms.get_mut(p)
        {
            *v -= t.history[slot];
        }
    }
    for v in self_ms.values_mut() {
        *v = v.max(0.0);
    }

    let filter = st.filter.trim().to_lowercase();
    let idle = |n: &Node| n.total < 0.0005 && n.average < 0.0005;
    // Whether a node or one of its descendants passes the filter and the idle check.
    fn visible(key: &str, nodes: &HashMap<String, Node>, keep: &dyn Fn(&str, &Node) -> bool, depth: u32) -> bool {
        let Some(n) = nodes.get(key) else { return false };
        keep(key, n) || (depth < 64 && n.children.iter().any(|c| visible(c, nodes, keep, depth + 1)))
    }
    let keep =
        |key: &str, n: &Node| (filter.is_empty() || key.to_lowercase().contains(&filter)) && !(st.hide_idle && idle(n));
    let sort = |keys: &mut Vec<String>| {
        let val = |k: &String| -> f32 {
            let n = &nodes[k];
            match st.sort {
                SortBy::Name => 0.0,
                SortBy::Total => n.total,
                SortBy::SelfTime => self_ms.get(k).copied().unwrap_or(0.0),
                SortBy::Calls => n.calls as f32,
                SortBy::Average => n.average,
                SortBy::Peak => n.peak,
            }
        };
        keys.sort_by(|a, b| {
            let o = if st.sort == SortBy::Name {
                a.to_lowercase().cmp(&b.to_lowercase())
            } else {
                val(a).total_cmp(&val(b)).then_with(|| b.cmp(a))
            };
            if st.descending { o.reverse() } else { o }
        });
    };

    let mut rows = Vec::new();
    let label = |key: &str, parent: &str| -> String {
        let prefix = parent.split_once('.').map_or(parent, |(p, _)| p);
        match key.split_once('.') {
            Some((p, rest)) if !parent.is_empty() && p == prefix => rest.to_owned(),
            _ => key.to_owned(),
        }
    };
    let mut stack: Vec<(String, u32, String)> = Vec::new();
    sort(&mut roots);
    stack.extend(roots.into_iter().rev().map(|k| (k, 0, String::new())));
    while let Some((key, depth, parent)) = stack.pop() {
        let n = &nodes[&key];
        if st.hierarchy {
            if !visible(&key, &nodes, &keep, 0) {
                continue;
            }
        } else if !keep(&key, n) {
            continue;
        }
        let has_children = st.hierarchy && n.children.iter().any(|c| visible(c, &nodes, &keep, 0));
        // A filter shows every match, collapsed or not.
        let open = has_children && (!filter.is_empty() || !st.collapsed.contains(&key));
        rows.push(Row {
            label: label(&key, &parent),
            key: key.clone(),
            depth,
            has_children,
            open,
            group: n.group,
            total: n.total,
            self_ms: if n.group { 0.0 } else { self_ms.get(&key).copied().unwrap_or(0.0) },
            calls: n.calls,
            average: n.average,
            peak: n.peak,
        });
        if open && depth < 64 {
            let mut children = n.children.clone();
            sort(&mut children);
            stack.extend(children.into_iter().rev().map(|k| (k, depth + 1, key.clone())));
        }
    }
    rows
}

pub(crate) trait ProfilerExt {
    fn draw_profiler(&mut self);
    fn select_profiler_frame(&mut self, ago: Option<usize>);
    fn export_profiler_csv(&mut self, path: &Path) -> bool;
}

impl ProfilerExt for EditorApp {
    fn draw_profiler(&mut self) {
        self.dock_window(
            "Profiler",
            Vec2::new(720.0, 460.0),
            |a| &mut a.show.profiler,
            |app| app.toolkit_window("Profiler", |f, app| app.build_profiler_ui(f), None, 0.0, 0.0),
        );
    }

    /// Selects a frame of the history (frames before the newest one) and pauses recording so it stays put; `None`
    /// goes back to the live view.
    fn select_profiler_frame(&mut self, ago: Option<usize>) {
        let recorded = Profiler::get().recorded();
        match ago {
            Some(a) if recorded > 0 => {
                self.tools.profiler_window.selected_frame = Some(a.min(recorded - 1));
                self.profiler_paused = true;
            }
            _ => {
                if self.tools.profiler_window.selected_frame.take().is_some() {
                    self.profiler_paused = false;
                }
            }
        }
    }

    /// Writes the recorded history as CSV (a row per frame, a column per track).
    fn export_profiler_csv(&mut self, path: &Path) -> bool {
        let csv = Profiler::get().to_csv();
        match std::fs::write(path, csv) {
            Ok(()) => {
                self.set_status(&format!("Profiler data exported to {}", path.display()), 0);
                true
            }
            Err(e) => {
                self.set_status(&format!("Profiler export failed: {e}"), 2);
                false
            }
        }
    }
}

pub fn draw_profiler(app: &mut EditorApp) {
    <EditorApp as ProfilerExt>::draw_profiler(app);
}
pub fn select_profiler_frame(app: &mut EditorApp, ago: Option<usize>) {
    <EditorApp as ProfilerExt>::select_profiler_frame(app, ago);
}
pub fn export_profiler_csv(app: &mut EditorApp, path: &Path) -> bool {
    <EditorApp as ProfilerExt>::export_profiler_csv(app, path)
}

/// Captures a `.zprof.json` recording snapshot and writes it to `path`.
pub fn save_profiler_recording(app: &mut EditorApp, path: &Path) -> bool {
    let meta = zengine_platform::profiler::RecordingMeta {
        engine_version: env!("CARGO_PKG_VERSION").to_owned(),
        target: if app.tools.profiler_window.remote_player_url.is_empty() {
            "Editor".into()
        } else {
            app.tools.profiler_window.remote_player_url.clone()
        },
        scene: app.scene().name.clone(),
        backend: app.renderer.as_ref().map_or_else(|| "none".into(), |r| r.description()),
        timestamp_utc: zengine_core::time::format(zengine_core::time::utc_now(), "%Y-%m-%d %H:%M:%S UTC"),
        ..Default::default()
    };
    let rec = {
        let mut p = Profiler::get();
        if p.is_recording() { p.stop_recording(meta) } else { p.snapshot_recording(meta) }
    };
    match zengine_platform::profiler::save_recording(&rec, path) {
        Ok(()) => {
            app.tools.profiler_window.recording_a = Some(rec);
            app.tools.profiler_window.recording_label_a =
                path.file_name().map_or_else(|| "saved".into(), |n| n.to_string_lossy().into_owned());
            app.set_status(&format!("Recording saved to {}", path.display()), 0);
            true
        }
        Err(e) => {
            app.set_status(&format!("Save recording failed: {e}"), 2);
            false
        }
    }
}

/// Loads a `.zprof.json` recording into slot A (or slot B when `as_compare` is true).
pub fn load_profiler_recording(app: &mut EditorApp, path: &Path, as_compare: bool) -> bool {
    match zengine_platform::profiler::load_recording(path) {
        Ok(rec) => {
            let label = path.file_name().map_or_else(|| "loaded".into(), |n| n.to_string_lossy().into_owned());
            if as_compare {
                app.tools.profiler_window.recording_b = Some(rec);
                app.tools.profiler_window.recording_label_b = label;
            } else {
                app.tools.profiler_window.recording_a = Some(rec);
                app.tools.profiler_window.recording_label_a = label;
            }
            app.set_status(&format!("Loaded recording {}", path.display()), 0);
            true
        }
        Err(e) => {
            app.set_status(&format!("Load recording failed: {e}"), 2);
            false
        }
    }
}

/// Exports per-thread CPU + GPU spans as Chrome Trace / Perfetto JSON (`ui.perfetto.dev`).
pub fn export_chrome_trace(app: &mut EditorApp, path: &Path) -> bool {
    let json = Profiler::get().to_chrome_trace_json();
    match std::fs::write(path, json) {
        Ok(()) => {
            app.set_status(&format!("Chrome Trace exported to {}", path.display()), 0);
            true
        }
        Err(e) => {
            app.set_status(&format!("Chrome Trace export failed: {e}"), 2);
            false
        }
    }
}

/// Exports collapsed flamegraph stacks (`.folded`) for speedscope/inferno.
pub fn export_folded_stacks(app: &mut EditorApp, path: &Path) -> bool {
    let folded = Profiler::get().to_folded_stacks();
    match std::fs::write(path, folded) {
        Ok(()) => {
            app.set_status(&format!("Folded stacks exported to {}", path.display()), 0);
            true
        }
        Err(e) => {
            app.set_status(&format!("Folded export failed: {e}"), 2);
            false
        }
    }
}

/// Runs the static project audit (`FR-DIA-04`) and caches JSON results for the Audit tab.
pub fn run_project_audit(app: &mut EditorApp) -> serde_json::Value {
    let root = app.project_root.clone();
    let settings = app.engine.settings().clone();
    let rep = {
        let mut db = app.db();
        crate::project_audit::audit_project(&root, &mut db, &settings)
    };
    let val = serde_json::to_value(&rep).unwrap_or_else(|_| serde_json::json!({}));
    app.tools.profiler_window.audit_json = Some(val.clone());
    app.set_status(&format!("Audit: {} err, {} warn, {} info", rep.errors, rep.warnings, rep.infos), 0);
    val
}

/// Runs DXC shader cost analysis (`FR-DIA-05`) on all `.shader` assets in the project.
pub fn run_shader_analysis(app: &mut EditorApp) -> Vec<serde_json::Value> {
    let paths: Vec<(String, String)> = {
        let db = app.db();
        db.all()
            .iter()
            .filter(|r| !r.is_folder && r.asset_type == zengine_assets::AssetType::Shader)
            .map(|r| {
                let stem =
                    Path::new(&r.path).file_stem().map_or_else(|| r.path.clone(), |s| s.to_string_lossy().into_owned());
                (stem, r.path.clone())
            })
            .collect()
    };
    let mut reports = Vec::new();
    for (name, rel) in paths {
        let abs = app.project_root.join(&rel);
        let Ok(src) = zengine_core::files::read_text_file(&abs) else { continue };
        let variants = crate::project_audit::estimate_shader_variants(&src);
        let asset = zengine_render::shader::ShaderAsset::parse(&src, &rel);
        let rep = if let Some((_, pass)) = asset.forward_passes().next() {
            let db = app.db();
            let expanded =
                zengine_render::shader::expand_includes(&asset.pass_source(pass), &rel, 1, &mut |name, from| {
                    zengine_render::shader::resolve_include(&db, name, from)
                });
            drop(db);
            match expanded {
                Ok(src) => zengine_render::shader_analysis::analyze_shader_asset(
                    &name,
                    &rel,
                    &src,
                    &pass.vertex_entry,
                    &pass.fragment_entry,
                    variants,
                ),
                Err(e) => zengine_render::shader_analysis::ShaderCostReport {
                    name,
                    path: rel,
                    variant_count: variants,
                    stages: vec![zengine_render::shader_analysis::ShaderStageReport {
                        entry: pass.vertex_entry.clone(),
                        stage: "include".into(),
                        error: Some(e),
                        ..Default::default()
                    }],
                },
            }
        } else {
            zengine_render::shader_analysis::ShaderCostReport {
                name,
                path: rel,
                variant_count: variants,
                stages: Vec::new(),
            }
        };
        if let Ok(v) = serde_json::to_value(&rep) {
            reports.push(v);
        }
    }
    app.tools.profiler_window.shader_reports = reports.clone();
    app.set_status(&format!("Analyzed {} shader(s)", reports.len()), 0);
    reports
}
