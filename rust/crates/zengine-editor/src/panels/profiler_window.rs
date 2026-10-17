//! The Profiler window (C++ `ProfilerWindow.cpp`; its UI is `build_profiler_ui` in `diagnostics_uitk`): frame time
//! history and the tracks of `zengine_platform::Profiler` as a call tree or a flat list, pause
//! (`EditorApp::profiler_paused`), frame selection, CSV export. This file holds the window's state and the table model.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use zengine_math::Vec2;
use zengine_platform::Profiler;
use zengine_platform::profiler::HISTORY;

use crate::app::EditorApp;

/// The virtual group the GPU pass timings (`"GPU.<pass>"`) are shown under in the call tree.
pub const GPU_GROUP: &str = "GPU";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SortBy {
    Name,
    #[default]
    Total,
    SelfTime,
    Calls,
    Average,
    Peak,
}

pub struct State {
    /// Call tree (scopes nested in the scope that enclosed them) or a flat list.
    pub hierarchy: bool,
    pub sort: SortBy,
    pub descending: bool,
    pub filter: String,
    /// Hides tracks that took no time in the shown frame and on average.
    pub hide_idle: bool,
    /// Frame budget the graph and colors measure against (frames per second).
    pub target_fps: i32,
    /// Track highlighted in the graph (a track name or `GPU_GROUP`).
    pub selected_track: String,
    /// Frame shown in the table, in frames before the newest one; selecting one pauses recording.
    pub selected_frame: Option<usize>,
    /// Collapsed tree nodes.
    pub collapsed: HashSet<String>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            hierarchy: true,
            sort: SortBy::Total,
            descending: true,
            filter: String::new(),
            hide_idle: true,
            target_fps: 60,
            selected_track: String::new(),
            selected_frame: None,
            collapsed: HashSet::new(),
        }
    }
}

impl State {
    pub fn budget_ms(&self) -> f32 {
        1000.0 / self.target_fps.max(1) as f32
    }
    /// Clicking a column header: sorts by it, or flips the order when it is already the sort column.
    pub fn sort_by(&mut self, s: SortBy) {
        if self.sort == s {
            self.descending = !self.descending;
        } else {
            self.sort = s;
            self.descending = s != SortBy::Name;
        }
    }
}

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

pub fn frame_stats(prof: &Profiler, ago: usize, budget_ms: f32) -> FrameStats {
    let n = prof.recorded();
    let mut s = FrameStats { frames: n, ..Default::default() };
    // (Folded from +0: an empty float sum is -0, shown as "-0.00".)
    s.gpu = prof.tracks().iter().filter(|t| t.name.starts_with("GPU.")).fold(0.0, |a, t| a + t.history[prof.slot(ago)]);
    let Some(frame) = prof.track("Frame") else { return s };
    if n == 0 {
        return s;
    }
    let mut v: Vec<f32> = (0..n).map(|ago| frame.history[prof.slot(ago)]).collect();
    s.shown = frame.history[prof.slot(ago)];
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
        if prof.tracks().iter().any(|t| t.name.starts_with("GPU.")) {
            // The group's history is the per-frame sum of its passes.
            let mut hist = [0.0f32; HISTORY];
            let mut calls = 0;
            for t in prof.tracks().iter().filter(|t| t.name.starts_with("GPU.")) {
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

impl EditorApp {
    pub fn draw_profiler(&mut self) {
        self.dock_window(
            "Profiler",
            Vec2::new(720.0, 460.0),
            |a| &mut a.show.profiler,
            |app| app.toolkit_window("Profiler", |f, app| app.build_profiler_ui(f), None, 0.0, 0.0),
        );
    }

    /// Selects a frame of the history (frames before the newest one) and pauses recording so it stays put; `None`
    /// goes back to the live view.
    pub fn select_profiler_frame(&mut self, ago: Option<usize>) {
        let recorded = Profiler::get().recorded();
        match ago {
            Some(a) if recorded > 0 => {
                self.profiler_window.selected_frame = Some(a.min(recorded - 1));
                self.profiler_paused = true;
            }
            _ => {
                if self.profiler_window.selected_frame.take().is_some() {
                    self.profiler_paused = false;
                }
            }
        }
    }

    /// Writes the recorded history as CSV (a row per frame, a column per track).
    pub fn export_profiler_csv(&mut self, path: &Path) -> bool {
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
