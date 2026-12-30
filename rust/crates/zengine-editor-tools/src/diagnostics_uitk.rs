//! Window contents on UI Toolkit for diagnostics:
//! - Profiler: `CPU` (call tree / flat table + frame graph), `Timeline` (per-thread + GPU flamegraph), `GPU` (root
//!   passes, VRAM budget, render stats, RenderDoc), `GC` (per-frame allocations, pauses, deep script table), `Stats`
//!   (subsystems, native tags, diagnostic switches FR-DIA-06), `Compare` (A/B diff FR-DIA-03), `Audit` (FR-DIA-04),
//!   `Shaders` (DXC cost FR-DIA-05).
//! - Frame Debugger: captured Game view draws with batch break reasons, shader keywords, bound textures, render target
//!   info, and RenderDoc trigger.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use zengine_engine::PlayState;
use zengine_math::{Color, Vec2};
use zengine_platform::Profiler;
use zengine_platform::profiler::{HISTORY, compare_recordings, diag_switches, set_deep_profiling, set_diag_switches};
use zengine_render::FrameEvent;
use zengine_ui::uitk::{
    EventType, Handle, Key, Label, ListView, Painter, PickingMode, Rect, SelectionType, StyleSheet, TextAnchor,
    TreeView, VisualElement, layout_text,
};

use crate::profiler_window::{
    GPU_GROUP, ProfilerTab, Row, SortBy, build_rows, export_chrome_trace, export_folded_stacks, frame_stats,
    is_root_gpu_track, latest_harvested_gpu_ago, load_profiler_recording, over_budget, run_project_audit,
    run_shader_analysis, save_profiler_recording,
};
use zengine_editor_core::app::EditorApp;
use zengine_editor_core::form::Form;

const DIAGNOSTICS_USS: &str = r#"
.prof-tabs { flex-direction: row; align-items: center; padding: 2px 4px; border-bottom-width: 1px; border-color: var(--line); flex-shrink: 0; }
.prof-tab { margin: 0 2px; padding: 2px 8px; border-radius: 3px; background-color: var(--bg-raised); color: var(--text-label); }
.prof-tab--active { background-color: var(--accent); color: #ffffff; -unity-font-style: bold; }
.prof-graph { height: 104px; margin: 4px 4px 4px 4px; background-color: var(--bg-sunken); border-width: 1px; border-color: var(--line); border-radius: 3px; flex-shrink: 0; }
.prof-graph:focus { border-color: var(--accent); }
.prof-timeline { flex-grow: 1; min-height: 200px; margin: 4px; background-color: var(--bg-sunken); border-width: 1px; border-color: var(--line); border-radius: 3px; }
.prof-graph__title { position: absolute; left: 6px; top: 2px; color: var(--text-label); font-size: 90%; }
.prof-summary { flex-direction: row; flex-wrap: wrap; align-items: center; padding: 3px 2px 2px 2px; flex-shrink: 0; min-height: 22px; }
.ed-note { flex-shrink: 0; min-height: 16px; }
.ed-header { flex-shrink: 0; min-height: 20px; }
.prof-chip { padding: 1px 7px; margin: 1px 2px; border-radius: 8px; background-color: var(--bg-raised); color: var(--text); flex-shrink: 0; }
.prof-chip--main { background-color: var(--ok-tint); color: var(--text-strong); -unity-font-style: bold; }
.prof-chip--warn { background-color: var(--warn-tint); color: var(--warn); }
.prof-chip--bad { background-color: var(--error-tint); color: var(--error); }
.prof-sortable:hover { color: var(--text-strong); background-color: var(--bg-raised); }
.prof-row--selected { background-color: var(--selection); }
.prof-row--group .ed-cell { -unity-font-style: italic; }
.prof-name { flex-direction: row; align-items: center; flex-grow: 1; flex-shrink: 1; overflow: hidden; }
.prof-arrow { width: 14px; height: 14px; flex-shrink: 0; }
.prof-warn { color: var(--warn); }
.prof-bad { color: var(--error); }
.prof-ok { color: #56c271; }
.prof-bar { height: 10px; margin: 0 6px; flex-shrink: 0; background-color: var(--input); border-radius: 3px; }
.prof-card { margin: 4px; padding: 6px 8px; background-color: var(--bg-raised); border-width: 1px; border-color: var(--line); border-radius: 4px; min-height: 0; }
.fd-split { flex-direction: row; flex-grow: 1; }
.fd-events { width: 45%; flex-shrink: 0; border-right-width: 1px; border-color: var(--line); }
.fd-details { flex-grow: 1; }
.fd-past { color: var(--text-muted); }
.fd-pass { -unity-font-style: bold; }
.task { padding: 4px 4px 6px 4px; border-bottom-width: 1px; border-color: var(--line); flex-shrink: 0; }
.task .unity-progress-bar { margin: 2px 0 0 0; }
"#;

thread_local! {
    static DIAGNOSTICS_SHEET: Rc<StyleSheet> = StyleSheet::parse(DIAGNOSTICS_USS, "builtin:diagnostics.uss");
}

pub fn use_diagnostics_styles(f: &Form<EditorApp>) {
    f.root().add_style_sheet(DIAGNOSTICS_SHEET.with(|s| s.clone()));
}

#[derive(Default)]
pub struct State {}

const TARGET_FPS: [i32; 4] = [30, 60, 120, 144];
const GRAPH_TOP: f32 = 20.0;
const TRACK_COLOR: Color = Color { r: 0.55, g: 0.95, b: 0.6, a: 1.0 };
const COLUMNS: [(&str, SortBy, i32); 6] = [
    ("Scope", SortBy::Name, 0),
    ("Total ms", SortBy::Total, 66),
    ("Self ms", SortBy::SelfTime, 62),
    ("Calls", SortBy::Calls, 46),
    ("Avg ms", SortBy::Average, 60),
    ("Peak ms", SortBy::Peak, 62),
];
const PCT_WIDTH: i32 = 46;
const BAR_WIDTH: i32 = 70;

const TABS: [(ProfilerTab, &str); 8] = [
    (ProfilerTab::Cpu, "CPU"),
    (ProfilerTab::Timeline, "Timeline"),
    (ProfilerTab::Gpu, "GPU"),
    (ProfilerTab::Gc, "GC"),
    (ProfilerTab::Stats, "Stats"),
    (ProfilerTab::Compare, "Compare"),
    (ProfilerTab::Audit, "Audit"),
    (ProfilerTab::Shaders, "Shaders"),
];

#[derive(Default)]
struct ProfilerView {
    rows: Vec<Row>,
    selected_track: String,
    selected_frame: Option<usize>,
    target_fps: i32,
    budget: f32,
    hierarchy: bool,
    frame_ms: f32,
    hover: Option<usize>,
    dragging: bool,
    timeline_hover: Option<Vec2>,
    timeline_zoom: f32,
}

fn budget_color(ms: f32, budget: f32, alpha: f32) -> Color {
    if !over_budget(ms, budget) {
        Color::rgba(0.32, 0.62, 0.95, alpha)
    } else if !over_budget(ms, budget * 2.0) {
        Color::rgba(0.95, 0.70, 0.25, alpha)
    } else {
        Color::rgba(0.92, 0.35, 0.30, alpha)
    }
}

fn category_color(cat: &str) -> Color {
    match cat {
        "gpu" => Color::rgba(0.24, 0.76, 0.50, 0.92),
        "render" => Color::rgba(0.30, 0.58, 0.95, 0.92),
        "script" => Color::rgba(0.92, 0.66, 0.22, 0.92),
        "physics" => Color::rgba(0.75, 0.42, 0.92, 0.92),
        "audio" => Color::rgba(0.26, 0.76, 0.85, 0.92),
        "ui" => Color::rgba(0.88, 0.40, 0.62, 0.92),
        "ecs" => Color::rgba(0.55, 0.82, 0.32, 0.92),
        "wait" => Color::rgba(0.86, 0.32, 0.30, 0.86),
        "asset" => Color::rgba(0.62, 0.58, 0.92, 0.92),
        _ => Color::rgba(0.45, 0.52, 0.62, 0.92),
    }
}

fn toggle_collapsed(a: &mut EditorApp, key: String) {
    let c = &mut a.tools.profiler_window.collapsed;
    if !c.remove(&key) {
        c.insert(key);
    }
}

pub(crate) trait DiagnosticsExt {
    fn build_profiler_ui(&mut self, f: &mut Form<EditorApp>);
    fn build_frame_debugger_ui(&mut self, f: &mut Form<EditorApp>);
}

impl DiagnosticsExt for EditorApp {
    fn build_profiler_ui(&mut self, f: &mut Form<EditorApp>) {
        use_diagnostics_styles(f);
        let q = f.queue();
        let view = Rc::new(RefCell::new(ProfilerView::default()));

        // Compact module tabs.
        f.begin_row("prof-tabs");
        let mut tab_btns = Vec::new();
        for (tab, label) in TABS {
            let b = f.btn(label, move |a| a.tools.profiler_window.tab = tab, "prof-tab");
            tab_btns.push((b, tab));
        }
        f.flex();
        let rec_btn = f.btn(
            "Rec",
            |a| {
                let mut p = Profiler::get();
                if p.is_recording() {
                    let meta = zengine_platform::profiler::RecordingMeta {
                        engine_version: env!("CARGO_PKG_VERSION").to_owned(),
                        target: "Editor".into(),
                        scene: a.scene().name.clone(),
                        backend: a.renderer.as_ref().map_or_else(|| "none".into(), |r| r.description()),
                        timestamp_utc: zengine_core::time::format(
                            zengine_core::time::utc_now(),
                            "%Y-%m-%d %H:%M:%S UTC",
                        ),
                        ..Default::default()
                    };
                    let rec = p.stop_recording(meta);
                    drop(p);
                    a.tools.profiler_window.recording_a = Some(rec);
                    a.tools.profiler_window.recording_label_a = "Live Capture".into();
                } else {
                    p.start_recording();
                }
            },
            "prof-tab",
        );
        f.on_sync(move |a| {
            for (b, t) in &tab_btns {
                b.el().enable_class("prof-tab--active", a.tools.profiler_window.tab == *t);
            }
            let rec_on = Profiler::get().is_recording();
            rec_btn.el().enable_class("prof-chip--bad", rec_on);
            let want = if rec_on { "Stop" } else { "Rec" };
            if rec_btn.el().text() != want {
                rec_btn.el().set_text(want);
            }
        });
        f.end();

        // Top toolbar.
        f.begin_toolbar();
        f.bool_at("", |a| &mut a.profiler_paused).set_text("Pause");
        f.btn(
            "Reset",
            |a| {
                Profiler::get().reset();
                a.tools.profiler_window.selected_frame = None;
            },
            "",
        );
        let live = f.btn("Live", |a| a.select_profiler_frame(None), "");
        f.show_if(live, |a| a.tools.profiler_window.selected_frame.is_some());
        f.choice(
            "",
            |_| vec!["Hierarchy".into(), "Flat".into()],
            |a| if a.tools.profiler_window.hierarchy { 0 } else { 1 },
            |a, i| a.tools.profiler_window.hierarchy = i == 0,
        )
        .set_inline_style("min-width: 84px; width: 84px");
        f.choice(
            "",
            |_| TARGET_FPS.iter().map(|v| format!("{v} FPS target")).collect(),
            |a| TARGET_FPS.iter().position(|&v| v == a.tools.profiler_window.target_fps).map_or(1, |i| i as i32),
            |a, i| a.tools.profiler_window.target_fps = TARGET_FPS[(i.max(0) as usize).min(TARGET_FPS.len() - 1)],
        )
        .set_inline_style("min-width: 112px; width: 112px");
        f.bool_at("", |a| &mut a.tools.profiler_window.hide_idle).set_text("Hide idle");
        f.flex();
        let search =
            f.text_in("", |a| a.tools.profiler_window.filter.clone(), |a, v| a.tools.profiler_window.filter = v, false);
        search.input().set_placeholder("Filter scopes");
        search.set_style("width", "120px");
        f.btn(
            "Save",
            |a| {
                if let Some(p) =
                    zengine_editor_core::platform::pick_save_file("Save recording", "capture.zprof.json", "json")
                {
                    save_profiler_recording(a, &p);
                }
            },
            "",
        );
        f.btn(
            "Trace",
            |a| {
                if let Some(p) =
                    zengine_editor_core::platform::pick_save_file("Export Chrome Trace", "trace.json", "json")
                {
                    export_chrome_trace(a, &p);
                }
            },
            "",
        );
        f.btn(
            "Export CSV",
            |a| {
                if let Some(p) =
                    zengine_editor_core::platform::pick_save_file("Export profiler data", "profiler.csv", "csv")
                {
                    a.export_profiler_csv(&p);
                }
            },
            "",
        );
        f.end();

        // Summary chips.
        f.begin_row("prof-summary");
        let chip_frame = f.text("", "prof-chip prof-chip--main");
        let chip_avg = f.text("", "prof-chip");
        let chip_p99 = f.text("", "prof-chip");
        let chip_peak = f.text("", "prof-chip");
        let chip_over = f.text("", "prof-chip");
        let chip_gpu = f.text("", "prof-chip");
        let chip_mem = f.text("", "prof-chip");
        f.flex();
        f.end();
        f.on_sync(move |a| {
            let st = &a.tools.profiler_window;
            let budget = st.budget_ms();
            let s = frame_stats(&Profiler::get(), st.selected_frame.unwrap_or(0), budget);
            let set = |l: Handle<Label>, t: String| {
                if l.text() != t {
                    l.set_text(&t);
                }
            };
            set(
                chip_frame,
                match st.selected_frame {
                    Some(ago) => format!("Frame -{ago}: {:.2} ms", s.shown),
                    None => format!("Frame {:.2} ms", s.shown),
                },
            );
            chip_frame
                .enable_class("prof-chip--warn", over_budget(s.shown, budget) && !over_budget(s.shown, budget * 2.0));
            chip_frame.enable_class("prof-chip--bad", over_budget(s.shown, budget * 2.0));
            set(chip_avg, format!("Avg {:.2} ms · {:.0} FPS", s.average, 1000.0 / s.average.max(0.001)));
            set(chip_p99, format!("P99 {:.2} ms", s.p99));
            chip_p99.enable_class("prof-chip--warn", over_budget(s.p99, budget));
            set(chip_peak, format!("Peak {:.2} ms", s.peak));
            set(chip_over, format!("Over budget {}/{}", s.over_budget, s.frames));
            chip_over.enable_class("prof-chip--warn", s.over_budget > 0);
            set(chip_gpu, format!("GPU {:.2} ms", s.gpu));
            set(chip_mem, format!("Memory {:.0} MB", zengine_editor_core::platform::process_memory_mb()));
        });
        f.dyn_text(
            |a| {
                let rs = a.renderer.as_ref().map(|r| *r.stats()).unwrap_or_default();
                let e = &a.engine;
                format!(
                    "Draw calls: {}   Triangles: {}   SetPass: {}   Lights: {}   Culled: {}   Scene objects: {}   State: {}",
                    rs.draw_calls,
                    rs.triangles,
                    rs.set_pass_calls,
                    rs.lights,
                    rs.culled,
                    e.scene().borrow().objects().len(),
                    match e.state() {
                        PlayState::Edit => "Edit",
                        PlayState::Playing => "Playing",
                        _ => "Paused",
                    }
                )
            },
            "ed-note",
        );

        // ============================================================ TAB 1: CPU
        let cpu_box = f.begin_box("");
        cpu_box.set_style("flex-grow", "1");
        f.show_if(cpu_box, |a| a.tools.profiler_window.tab == ProfilerTab::Cpu);

        let graph = f.add(VisualElement::new());
        graph.add_class("prof-graph");
        graph.set_focusable(true);
        let title = graph.add(Label::new(""));
        title.add_class("prof-graph__title");
        title.set_picking_mode(PickingMode::Ignore);
        graph.set_live_content(true);
        let ge = graph.el();
        let v = view.clone();
        graph.set_generate_visual_content(move |p: &mut Painter, r: Rect| {
            let prof = Profiler::get();
            let v = v.borrow();
            let Some(frame) = prof.track("Frame") else { return };
            let rec = prof.recorded();
            let plot = Rect::new(0.0, GRAPH_TOP, r.w, (r.h - GRAPH_TOP - 2.0).max(1.0));
            let top = (frame.peak * 1.15).max(v.budget * 1.3).max(1.0);
            let y_of = |ms: f32| plot.y + plot.h - (ms / top).clamp(0.0, 1.0) * plot.h;
            let bw = plot.w / HISTORY as f32;
            let x_of = |ago: usize| plot.w - (ago + 1) as f32 * bw;
            let scale = ge.panel().map_or(1.0, |p| p.text_scale());
            let st = ge.style();
            let text = |p: &mut Painter, t: &str, x: f32, y: f32, right: bool, c: Color, plate: bool| {
                let tl =
                    layout_text(t, &st.font, st.font_size * 0.85, scale, 0.0, false, TextAnchor::UpperLeft, 0.0, 0.0);
                let x = if right { x - tl.width } else { x };
                let x = x.max(4.0).min(r.w - tl.width - 4.0);
                if plate {
                    let bg = Rect::new(x - 4.0, y - 1.0, tl.width + 8.0, tl.line_height + 2.0);
                    p.fill_rect(bg, Color::rgba(0.09, 0.09, 0.09, 0.88), Some(&[3.0; 4]));
                }
                p.text(&tl, Vec2::new(x, y), c);
            };
            let gap = if bw >= 3.0 { 1.0 } else { 0.0 };
            for ago in 0..rec {
                let ms = frame.history[prof.slot(ago)];
                let y = y_of(ms);
                let c = budget_color(ms, v.budget, if Some(ago) == v.selected_frame { 1.0 } else { 0.8 });
                p.fill_rect(Rect::new(x_of(ago), y, (bw - gap).max(1.0), plot.y + plot.h - y), c, None);
            }
            for (k, ms) in [v.budget, v.budget * 2.0].into_iter().enumerate() {
                if ms < top {
                    let y = y_of(ms).round();
                    p.fill_rect(Rect::new(0.0, y, r.w, 1.0), Color::rgba(0.85, 0.85, 0.85, 0.28), None);
                    let fps = 1000.0 / ms;
                    let label = if k == 0 { format!("{ms:.1} ms · {fps:.0} FPS") } else { format!("{ms:.1} ms") };
                    text(p, &label, r.w - 4.0, y - st.font_size - 1.0, true, Color::rgba(0.75, 0.75, 0.75, 0.9), false);
                }
            }
            if !v.selected_track.is_empty() && v.selected_track != "Frame" && rec > 1 {
                let value = |ago: usize| -> f32 {
                    let slot = prof.slot(ago);
                    if v.selected_track == GPU_GROUP {
                        prof.tracks().iter().filter(|t| is_root_gpu_track(&prof, t.name)).map(|t| t.history[slot]).sum()
                    } else {
                        prof.track(&v.selected_track).map_or(0.0, |t| t.history[slot])
                    }
                };
                p.begin_path();
                for ago in (0..rec).rev() {
                    let pt = Vec2::new(x_of(ago) + bw * 0.5, y_of(value(ago)));
                    if ago == rec - 1 {
                        p.move_to(pt);
                    } else {
                        p.line_to(pt);
                    }
                }
                p.stroke(TRACK_COLOR, 1.5);
            }
            if let Some(ago) = v.selected_frame.filter(|&a| a < rec) {
                let x = x_of(ago);
                let w = bw.max(2.0);
                p.fill_rect(Rect::new(x, plot.y, w, plot.h), Color::rgba(1.0, 1.0, 1.0, 0.28), None);
                let cx = x + w * 0.5;
                let pts = [Vec2::new(cx - 5.0, plot.y - 6.0), Vec2::new(cx + 5.0, plot.y - 6.0), Vec2::new(cx, plot.y)];
                p.triangles(&pts, &[0, 1, 2], Color::rgba(1.0, 1.0, 1.0, 0.95));
            }
            if let Some(ago) = v.hover.filter(|&a| a < rec) {
                let x = x_of(ago) + bw * 0.5;
                p.fill_rect(Rect::new(x.floor(), plot.y, 1.0, plot.h), Color::rgba(1.0, 1.0, 1.0, 0.45), None);
                let slot = prof.slot(ago);
                let mut t = format!("-{ago}: {:.2} ms", frame.history[slot]);
                if let Some(tr) = prof.track(&v.selected_track).filter(|t| t.name != "Frame") {
                    t += &format!("  ·  {} {:.2} ms", tr.name, tr.history[slot]);
                }
                let right = x > r.w * 0.5;
                text(
                    p,
                    &t,
                    if right { x - 6.0 } else { x + 6.0 },
                    plot.y + 2.0,
                    right,
                    Color::rgba(1.0, 1.0, 1.0, 1.0),
                    true,
                );
            }
        });
        let frame_at = move |x: f32| -> usize {
            let w = ge.layout().w.max(1.0);
            let i = ((w - x) / (w / HISTORY as f32)).floor().max(0.0) as usize;
            i.min(Profiler::get().recorded().saturating_sub(1))
        };
        let (v, qq) = (view.clone(), q.clone());
        graph.register_callback(EventType::PointerDown, move |e| {
            if let Some(p) = ge.panel() {
                p.set_focus(Some(ge));
            }
            if e.button == 1 {
                qq.push(|a| a.select_profiler_frame(None));
            } else if e.button == 0 {
                let ago = frame_at(e.local_position.x);
                v.borrow_mut().dragging = true;
                if let Some(p) = ge.panel() {
                    p.capture_pointer(ge);
                }
                qq.push(move |a| a.select_profiler_frame(Some(ago)));
            }
            e.stop_propagation();
        });
        let v = view.clone();
        graph.register_callback(EventType::PointerUp, move |_| {
            if std::mem::take(&mut v.borrow_mut().dragging)
                && let Some(p) = ge.panel()
            {
                p.release_pointer(ge);
            }
        });
        let (v, qq) = (view.clone(), q.clone());
        graph.register_callback(EventType::PointerMove, move |e| {
            let ago = frame_at(e.local_position.x);
            let mut vv = v.borrow_mut();
            if vv.dragging {
                qq.push(move |a| a.select_profiler_frame(Some(ago)));
            }
            if vv.hover != Some(ago) {
                vv.hover = Some(ago);
                ge.mark_dirty_repaint();
            }
        });
        let v = view.clone();
        graph.register_callback(EventType::PointerLeave, move |_| {
            if v.borrow_mut().hover.take().is_some() {
                ge.mark_dirty_repaint();
            }
        });
        let qq = q.clone();
        graph.register_callback(EventType::KeyDown, move |e| {
            let step: Option<i64> = match e.key {
                Key::Left => Some(1),
                Key::Right => Some(-1),
                Key::PageUp => Some(10),
                Key::PageDown => Some(-10),
                Key::Home => Some(i64::MAX / 2),
                Key::End => Some(i64::MIN / 2),
                Key::Escape => {
                    qq.push(|a| a.select_profiler_frame(None));
                    e.stop_propagation();
                    None
                }
                _ => None,
            };
            if let Some(step) = step {
                qq.push(move |a| {
                    let cur = a.tools.profiler_window.selected_frame.unwrap_or(0) as i64;
                    a.select_profiler_frame(Some(cur.saturating_add(step).max(0) as usize));
                });
                e.stop_propagation();
            }
        });

        // Scope table.
        f.begin_row("ed-table-header");
        let mut headers = Vec::new();
        for (text, sort, width) in COLUMNS {
            let l = f.text(text, if width == 0 { "ed-cell ed-cell--grow" } else { "ed-cell ed-cell--right" });
            if width > 0 {
                l.set_style("width", &format!("{width}px"));
            }
            l.add_class("prof-sortable");
            let qq = q.clone();
            l.register_callback(EventType::PointerDown, move |e| {
                if e.button == 0 {
                    qq.push(move |a| a.tools.profiler_window.sort_by(sort));
                }
            });
            headers.push((l, text, sort));
        }
        f.text("% of frame", "ed-cell").set_style("width", &format!("{}px", PCT_WIDTH + BAR_WIDTH + 12));
        f.end();
        f.on_sync(move |a| {
            for &(l, text, sort) in &headers {
                let st = &a.tools.profiler_window;
                let t = if st.sort == sort {
                    format!("{text} {}", if st.descending { "↓" } else { "↑" })
                } else {
                    text.into()
                };
                if l.text() != t {
                    l.set_text(&t);
                }
            }
        });
        let list = f.add(ListView::new());
        list.add_class("ed-list");
        list.add_class("prof-list");
        list.set_fixed_item_height(20.0);
        list.set_selection_type(SelectionType::None);
        let qq = q.clone();
        list.set_make_item(move || {
            let row = VisualElement::new();
            row.add_class("ed-list-row");
            row.add_class("prof-row");
            let re = row.el();
            let name = row.add(VisualElement::new());
            name.add_class("prof-name");
            let arrow = name.add(VisualElement::new());
            arrow.add_class("prof-arrow");
            let ae = arrow.el();
            arrow.set_generate_visual_content(move |p: &mut Painter, r: Rect| {
                if !ae.user_value("children").and_then(|v| v.as_bool()).unwrap_or(false) {
                    return;
                }
                let open = ae.user_value("open").and_then(|v| v.as_bool()).unwrap_or(false);
                let (cx, cy, s) = (r.w * 0.5, r.h * 0.5, r.w.min(r.h) * 0.3);
                let pts = if open {
                    [Vec2::new(cx - s, cy - s * 0.55), Vec2::new(cx + s, cy - s * 0.55), Vec2::new(cx, cy + s * 0.65)]
                } else {
                    [Vec2::new(cx - s * 0.55, cy - s), Vec2::new(cx + s * 0.65, cy), Vec2::new(cx - s * 0.55, cy + s)]
                };
                p.triangles(&pts, &[0, 1, 2], Color::rgba(0.75, 0.75, 0.75, 1.0));
            });
            let q2 = qq.clone();
            arrow.register_callback(EventType::PointerDown, move |e| {
                if e.button != 0 || !ae.user_value("children").and_then(|v| v.as_bool()).unwrap_or(false) {
                    return;
                }
                let key = re.user_value("key").and_then(|v| v.as_str().map(str::to_owned)).unwrap_or_default();
                q2.push(move |a| toggle_collapsed(a, key));
                e.stop_propagation();
            });
            let l = name.add(Label::new(""));
            l.add_class("ed-cell");
            l.add_class("ed-cell--grow");
            for (_, _, w) in &COLUMNS[1..] {
                let l = row.add(Label::new(""));
                l.add_class("ed-cell");
                l.add_class("ed-cell--right");
                l.set_style("width", &format!("{w}px"));
            }
            let pct = row.add(Label::new(""));
            pct.add_class("ed-cell");
            pct.add_class("ed-cell--right");
            pct.add_class("ed-cell--dim");
            pct.set_style("width", &format!("{PCT_WIDTH}px"));
            let bar = row.add(VisualElement::new());
            bar.add_class("prof-bar");
            bar.set_style("width", &format!("{BAR_WIDTH}px"));
            bar.set_live_content(true);
            let be = bar.el();
            bar.set_generate_visual_content(move |p: &mut Painter, r: Rect| {
                let v = be.user_value("v").and_then(|v| v.as_f64()).unwrap_or(0.0) as f32;
                let b = be.user_value("b").and_then(|v| v.as_f64()).unwrap_or(0.0) as f32;
                if v > 0.0 {
                    p.fill_rect(
                        Rect::new(0.0, 0.0, r.w * v.clamp(0.0, 1.0), r.h),
                        budget_color(b, 1.0, 1.0),
                        Some(&[3.0; 4]),
                    );
                }
            });
            let q2 = qq.clone();
            row.register_callback(EventType::PointerDown, move |e| {
                if e.button != 0 {
                    return;
                }
                let key = re.user_value("key").and_then(|v| v.as_str().map(str::to_owned)).unwrap_or_default();
                if e.click_count >= 2 {
                    q2.push(move |a| toggle_collapsed(a, key));
                } else {
                    q2.push(move |a| {
                        let st = &mut a.tools.profiler_window;
                        st.selected_track = if st.selected_track == key { String::new() } else { key };
                    });
                }
            });
            row.upcast()
        });
        let v = view.clone();
        list.set_bind_item(move |row, i| {
            let v = v.borrow();
            let Some(r) = v.rows.get(i as usize) else { return };
            row.set_user_value("key", r.key.as_str());
            row.enable_class("prof-row--selected", r.key == v.selected_track);
            row.enable_class("prof-row--group", r.group);
            let name = row.child_at(0);
            name.set_style("padding-left", &format!("{}px", r.depth as f32 * 14.0));
            let arrow = name.child_at(0);
            arrow.set_user_value("children", r.has_children);
            arrow.set_user_value("open", r.open);
            arrow.mark_dirty_repaint();
            name.child_at(1).set_text(&r.label);
            name.child_at(1).set_tooltip(&r.key);
            let ms = |x: f32| if x < 0.005 { "-".to_owned() } else { format!("{x:.2}") };
            let cells = [ms(r.total), ms(r.self_ms), r.calls.to_string(), ms(r.average), ms(r.peak)];
            for (k, t) in cells.iter().enumerate() {
                let c = row.child_at(k + 1);
                c.set_text(t);
                c.enable_class("ed-cell--dim", t == "-" || t == "0");
            }
            let total = row.child_at(1);
            let bad = over_budget(r.total, v.budget);
            total.enable_class("prof-warn", !bad && r.key != "Frame" && r.total > v.budget * 0.5);
            total.enable_class("prof-bad", bad);
            let share = r.total / v.frame_ms.max(0.01);
            row.child_at(6).set_text(&if share < 0.0005 { String::new() } else { format!("{:.1}%", share * 100.0) });
            let bar = row.child_at(7);
            bar.set_user_value("v", share.min(1.0) as f64);
            bar.set_user_value("b", (r.total / v.budget.max(0.01)) as f64);
            bar.mark_dirty_repaint();
        });
        let empty = f.text("No scopes recorded yet — the table fills while frames are recorded.", "ed-note");
        f.show_if(empty, |_| Profiler::get().tracks().is_empty());
        let v_sync = view.clone();
        f.on_sync(move |a| {
            if !a.profiler_paused && a.tools.profiler_window.selected_frame.is_some() {
                a.tools.profiler_window.selected_frame = None;
            }
            let st = &a.tools.profiler_window;
            let ago = st.selected_frame.unwrap_or(0);
            let (rows, frame_ms, peak) = {
                let prof = Profiler::get();
                let frame = prof.track("Frame");
                (
                    build_rows(&prof, st, ago),
                    frame.map_or(0.0, |t| t.history[prof.slot(ago)]),
                    frame.map_or(0.0, |t| t.peak),
                )
            };
            let mut v = v_sync.borrow_mut();
            let key = (st.selected_track.clone(), st.selected_frame, st.target_fps);
            let selection_changed = key != (v.selected_track.clone(), v.selected_frame, v.target_fps);
            let rows_changed = v.rows != rows || selection_changed || v.hierarchy != st.hierarchy;
            v.rows = rows;
            v.selected_track = st.selected_track.clone();
            v.selected_frame = st.selected_frame;
            v.target_fps = st.target_fps;
            v.budget = st.budget_ms();
            v.hierarchy = st.hierarchy;
            v.frame_ms = frame_ms;
            v.timeline_zoom = st.timeline_zoom;
            let n = v.rows.len() as i32;
            drop(v);
            if list.item_count() != n {
                list.set_item_count(n);
            } else if rows_changed {
                list.refresh_items();
            }
            if !a.profiler_paused || selection_changed {
                graph.mark_dirty_repaint();
            }
            let s = format!("Frame time (peak {peak:.1} ms)");
            if s != title.text() {
                title.set_text(&s);
            }
        });
        f.end();

        // ============================================================ TAB 2: TIMELINE / FLAMEGRAPH
        let tl_box = f.begin_box("");
        tl_box.set_style("flex-grow", "1");
        f.show_if(tl_box, |a| a.tools.profiler_window.tab == ProfilerTab::Timeline);
        f.begin_row("");
        f.bool(
            "Trace",
            |_| zengine_platform::profiler::trace_enabled(),
            |_, on| zengine_platform::profiler::set_trace_enabled(on),
        );
        f.range(
            "Zoom",
            1.0,
            8.0,
            |a| a.tools.profiler_window.timeline_zoom,
            |a, z| a.tools.profiler_window.timeline_zoom = z,
            false,
        )
        .set_inline_style("width: 180px; flex-grow: 0");
        f.btn(
            "Folded",
            |a| {
                if let Some(p) =
                    zengine_editor_core::platform::pick_save_file("Export Folded Stacks", "stacks.folded", "folded")
                {
                    export_folded_stacks(a, &p);
                }
            },
            "",
        );
        f.end();
        let timeline = f.add(VisualElement::new());
        timeline.add_class("prof-timeline");
        timeline.set_live_content(true);
        let tle = timeline.el();
        let tv = view.clone();
        timeline.set_generate_visual_content(move |p: &mut Painter, r: Rect| {
            let prof = Profiler::get();
            let v = tv.borrow();
            let spans = prof.frame_spans(v.selected_frame.unwrap_or(0));
            let scale = tle.panel().map_or(1.0, |pl| pl.text_scale());
            let st = tle.style();
            if spans.is_empty() {
                let tl =
                    layout_text("No spans", &st.font, st.font_size, scale, 0.0, false, TextAnchor::UpperLeft, 0.0, 0.0);
                p.text(&tl, Vec2::new(12.0, 12.0), Color::rgba(0.65, 0.65, 0.65, 0.9));
                return;
            }
            let min_ts = spans.iter().map(|s| s.start_us).fold(f64::INFINITY, f64::min);
            let max_ts = spans.iter().map(|s| s.start_us + s.dur_us).fold(min_ts + 1.0, f64::max);
            let total_us = ((max_ts - min_ts).max(100.0)) / v.timeline_zoom.max(1.0) as f64;
            // Group spans by thread lane.
            let mut lanes: BTreeMap<&str, Vec<&zengine_platform::profiler::TraceSpan>> = BTreeMap::new();
            for sp in spans {
                lanes.entry(sp.thread_name.as_ref()).or_default().push(sp);
            }
            let left_pad = 96.0;
            let plot_w = (r.w - left_pad - 8.0).max(10.0);
            let row_h = 18.0;
            let mut y = 8.0;
            let mut hover_label: Option<String> = None;
            for (lane, items) in lanes {
                let max_depth = items.iter().map(|s| s.depth).max().unwrap_or(0) as f32;
                let lane_h = (max_depth + 1.0) * row_h + 6.0;
                p.fill_rect(Rect::new(0.0, y, r.w, lane_h), Color::rgba(0.14, 0.14, 0.16, 0.65), None);
                let lbl = layout_text(
                    lane,
                    &st.font,
                    st.font_size * 0.85,
                    scale,
                    0.0,
                    false,
                    TextAnchor::UpperLeft,
                    0.0,
                    0.0,
                );
                p.text(&lbl, Vec2::new(6.0, y + 4.0), Color::rgba(0.85, 0.85, 0.88, 0.95));
                for sp in items {
                    let x = left_pad + ((sp.start_us - min_ts) / total_us) as f32 * plot_w;
                    let w = ((sp.dur_us / total_us) as f32 * plot_w).max(2.0);
                    if x > r.w || x + w < left_pad {
                        continue;
                    }
                    let sy = y + 3.0 + sp.depth as f32 * row_h;
                    let rect = Rect::new(x, sy, w.min(r.w - x), row_h - 2.0);
                    p.fill_rect(rect, category_color(&sp.category), Some(&[2.0; 4]));
                    if w > 42.0 {
                        let txt = format!("{} {:.2}", sp.name, sp.dur_us / 1000.0);
                        let tl = layout_text(
                            &txt,
                            &st.font,
                            st.font_size * 0.78,
                            scale,
                            0.0,
                            false,
                            TextAnchor::UpperLeft,
                            0.0,
                            0.0,
                        );
                        p.text(&tl, Vec2::new(x + 3.0, sy + 2.0), Color::rgba(0.06, 0.06, 0.08, 0.95));
                    }
                    if let Some(hp) = v.timeline_hover
                        && hp.x >= rect.x
                        && hp.x <= rect.x + rect.w
                        && hp.y >= rect.y
                        && hp.y <= rect.y + rect.h
                    {
                        hover_label = Some(format!("{} [{}] {:.3} ms", sp.name, sp.thread_name, sp.dur_us / 1000.0));
                    }
                }
                y += lane_h + 4.0;
            }
            if let Some(hl) = hover_label {
                let tl =
                    layout_text(&hl, &st.font, st.font_size * 0.88, scale, 0.0, false, TextAnchor::UpperLeft, 0.0, 0.0);
                let bg = Rect::new(left_pad, r.h - tl.line_height - 10.0, tl.width + 12.0, tl.line_height + 6.0);
                p.fill_rect(bg, Color::rgba(0.07, 0.07, 0.09, 0.92), Some(&[3.0; 4]));
                p.text(&tl, Vec2::new(left_pad + 6.0, r.h - tl.line_height - 7.0), Color::rgba(1.0, 1.0, 1.0, 1.0));
            }
        });
        let tv = view.clone();
        timeline.register_callback(EventType::PointerMove, move |e| {
            tv.borrow_mut().timeline_hover = Some(e.local_position);
            tle.mark_dirty_repaint();
        });
        let tv = view.clone();
        timeline.register_callback(EventType::PointerLeave, move |_| {
            tv.borrow_mut().timeline_hover = None;
            tle.mark_dirty_repaint();
        });
        f.end();

        // ============================================================ TAB 3: GPU
        let gpu_box = f.begin_scroll("prof-card");
        gpu_box.set_style("flex-grow", "1");
        f.show_if(gpu_box, |a| a.tools.profiler_window.tab == ProfilerTab::Gpu);
        f.begin_row("");
        f.btn(
            "RenderDoc Capture",
            |a| match zengine_render::renderdoc::trigger_capture() {
                Ok(n) => a.set_status(&format!("RenderDoc capture triggered (#{n})"), 0),
                Err(e) => a.set_status(&e, 1),
            },
            "",
        );
        f.dyn_text(
            |_| {
                if zengine_render::renderdoc::available() {
                    "RenderDoc: attached".into()
                } else {
                    "RenderDoc: not attached".into()
                }
            },
            "ed-note",
        );
        f.end();
        f.dyn_text(
            |a| {
                let p = Profiler::get();
                let gpu_ago =
                    a.tools.profiler_window.selected_frame.unwrap_or_else(|| latest_harvested_gpu_ago(&p).unwrap_or(0));
                let s = frame_stats(&p, gpu_ago, a.tools.profiler_window.budget_ms());
                let (used, budget) =
                    a.renderer.as_ref().map(|r| (r.gpu_memory_mb(), r.vram_budget_mb())).unwrap_or((0.0, 0.0));
                let rs = a.renderer.as_ref().map(|r| *r.stats()).unwrap_or_default();
                let mut out = format!(
                    "Root GPU: {:.2} ms  (lag {} frames)\nVRAM: {:.1} MB / {:.1} MB\n\
                     Draws: {}  (static {}, instanced {}, skinned {})\n\
                     Triangles: {}   Vertices: {}   SetPass: {}   Shadows: {}\n\
                     Culled: frustum {}  /  occlusion {}\n\nGPU Passes:\n",
                    s.gpu,
                    p.gpu_lag_frames,
                    used,
                    budget,
                    rs.draw_calls,
                    rs.static_draws,
                    rs.instanced_draws,
                    rs.skinned_draws,
                    rs.triangles,
                    rs.vertices,
                    rs.set_pass_calls,
                    rs.shadow_passes,
                    rs.culled_frustum,
                    rs.culled_occlusion,
                );
                let slot = p.slot(gpu_ago);
                let mut gpu_tracks: Vec<_> = p.tracks().iter().filter(|t| t.is_gpu).collect();
                gpu_tracks.sort_by(|x, y| y.history[slot].total_cmp(&x.history[slot]));
                for t in gpu_tracks {
                    let indent = if t.parent.is_some_and(|par| par.starts_with("GPU.")) { "  " } else { "" };
                    out += &format!(
                        "{indent}{:<28} {:>6.3} ms  (avg {:.3}, peak {:.3})\n",
                        t.name, t.history[slot], t.average, t.peak
                    );
                }
                out
            },
            "",
        );
        f.end();

        // ============================================================ TAB 4: GC & SCRIPTS
        let gc_box = f.begin_scroll("prof-card");
        gc_box.set_style("flex-grow", "1");
        f.show_if(gc_box, |a| a.tools.profiler_window.tab == ProfilerTab::Gc);
        f.begin_row("");
        f.bool(
            "Deep script profiling",
            |_| zengine_platform::profiler::deep_profiling_enabled(),
            |a, on| {
                set_deep_profiling(on);
                a.engine.settings_mut().diagnostics.deep_script_profiling = on;
            },
        );
        f.end();
        f.dyn_text(
            |a| {
                let p = Profiler::get();
                let ago = a.tools.profiler_window.selected_frame.unwrap_or(0);
                let c = p.counters(ago).cloned().unwrap_or_default();
                let mut out = format!(
                    "Managed heap: {:.1} MB   Alloc/frame: {:.2} KB   Pause: {:.2}%\nGC gen0/gen1/gen2: {} / {} / {}\n\nScript Samples:\n",
                    c.managed_heap_bytes as f64 / (1024.0 * 1024.0),
                    c.managed_alloc_bytes_frame as f64 / 1024.0,
                    c.gc_pause_pct,
                    c.gc_gen0_frame,
                    c.gc_gen1_frame,
                    c.gc_gen2_frame,
                );
                let samples = p.script_samples(ago);
                if samples.is_empty() {
                    out += "  (Enable Deep script profiling during Play Mode)";
                } else {
                    for sp in samples.iter().take(40) {
                        out += &format!("  {:<42} {:>6.3} ms  x{:<4}  {:.1} KB\n", sp.name, sp.ms, sp.calls, sp.alloc_bytes as f64 / 1024.0);
                    }
                }
                out
            },
            "",
        );
        f.end();

        // ============================================================ TAB 5: SUBSYSTEM STATS & FR-DIA-06 SWITCHES
        let st_box = f.begin_scroll("prof-card");
        st_box.set_style("flex-grow", "1");
        f.show_if(st_box, |a| a.tools.profiler_window.tab == ProfilerTab::Stats);
        f.header("Subsystems");
        f.dyn_text(
            |a| {
                let p3 = a.engine.physics().borrow().stats();
                let p2 = a.engine.physics_2d().borrow().stats();
                let au = a.engine.audio().borrow().stats();
                let ec = a.engine.ecs().borrow().default_world().map(|w| w.stats()).unwrap_or_default();
                let tags = zengine_core::mem_track::snapshot();
                let mut out = format!(
                    "Physics 3D: {} active / {} sleep / {} static, {} colliders, {} contacts, {:.3} ms (sync {:.3}, solve {:.3})\n\
                     Physics 2D: {} active / {} sleep, {} contacts, {:.3} ms\n\
                     Audio: {} voices ({} virt) / {} max, {} Hz, PCM {:.1} KB\n\
                     ECS: {} entities, {} archetypes, {} chunks ({:.1} KB)\n\nNative Tags:\n",
                    p3.active_bodies, p3.sleeping_bodies, p3.static_bodies, p3.colliders, p3.contacts, p3.last_step_ms, p3.sync_in_ms, p3.solver_ms,
                    p2.active_bodies, p2.sleeping_bodies, p2.contacts, p2.last_step_ms,
                    au.active_voices, au.virtual_voices, au.max_voices, au.sample_rate, au.pcm_bytes as f64 / 1024.0,
                    ec.entities, ec.archetypes, ec.chunks, ec.chunk_bytes as f64 / 1024.0,
                );
                for t in tags {
                    if t.live_bytes > 0 || t.peak_bytes > 0 {
                        out += &format!("  {:<12} live {:>8.1} KB  peak {:>8.1} KB  ({} allocs)\n", t.tag, t.live_bytes as f64 / 1024.0, t.peak_bytes as f64 / 1024.0, t.total_allocs);
                    }
                }
                out
            },
            "",
        );
        f.header("Diagnostics Switches (FR-DIA-06)");
        f.bool(
            "D3D12 Debug Layer (restart)",
            |_| diag_switches().d3d12_debug,
            |a, on| {
                let mut sw = diag_switches();
                sw.d3d12_debug = on;
                set_diag_switches(sw);
                a.engine.settings_mut().diagnostics = sw;
            },
        );
        f.bool(
            "Vulkan Validation (restart)",
            |_| diag_switches().vulkan_validation,
            |a, on| {
                let mut sw = diag_switches();
                sw.vulkan_validation = on;
                set_diag_switches(sw);
                a.engine.settings_mut().diagnostics = sw;
            },
        );
        f.bool(
            "Vulkan Strict",
            |_| diag_switches().vulkan_strict,
            |a, on| {
                let mut sw = diag_switches();
                sw.vulkan_strict = on;
                set_diag_switches(sw);
                a.engine.settings_mut().diagnostics = sw;
            },
        );
        f.bool(
            "Leak Checks",
            |_| diag_switches().leak_checks,
            |a, on| {
                let mut sw = diag_switches();
                sw.leak_checks = on;
                set_diag_switches(sw);
                a.engine.settings_mut().diagnostics = sw;
            },
        );
        f.bool(
            "GPU Timestamps",
            |_| diag_switches().gpu_timestamps,
            |a, on| {
                let mut sw = diag_switches();
                sw.gpu_timestamps = on;
                set_diag_switches(sw);
                a.engine.settings_mut().diagnostics = sw;
            },
        );
        f.end();

        // ============================================================ TAB 6: COMPARE (FR-DIA-03)
        let cmp_box = f.begin_scroll("prof-card");
        cmp_box.set_style("flex-grow", "1");
        f.show_if(cmp_box, |a| a.tools.profiler_window.tab == ProfilerTab::Compare);
        f.begin_row("");
        f.btn(
            "Snap A",
            |a| {
                let meta = zengine_platform::profiler::RecordingMeta {
                    target: "Editor".into(),
                    scene: a.scene().name.clone(),
                    ..Default::default()
                };
                a.tools.profiler_window.recording_a = Some(Profiler::get().snapshot_recording(meta));
                a.tools.profiler_window.recording_label_a = "Snap A".into();
            },
            "",
        );
        f.btn(
            "Snap B",
            |a| {
                let meta = zengine_platform::profiler::RecordingMeta {
                    target: "Editor".into(),
                    scene: a.scene().name.clone(),
                    ..Default::default()
                };
                a.tools.profiler_window.recording_b = Some(Profiler::get().snapshot_recording(meta));
                a.tools.profiler_window.recording_label_b = "Snap B".into();
            },
            "",
        );
        f.btn(
            "Load A",
            |a| {
                if let Some(p) = zengine_editor_core::platform::pick_open_file("Load Recording A", "json") {
                    load_profiler_recording(a, &p, false);
                }
            },
            "",
        );
        f.btn(
            "Load B",
            |a| {
                if let Some(p) = zengine_editor_core::platform::pick_open_file("Load Recording B", "json") {
                    load_profiler_recording(a, &p, true);
                }
            },
            "",
        );
        f.end();
        f.dyn_text(
            |a| {
                let (Some(ra), Some(rb)) = (&a.tools.profiler_window.recording_a, &a.tools.profiler_window.recording_b)
                else {
                    return "Capture or load recordings A and B.".into();
                };
                let d = compare_recordings(ra, rb);
                let mut out = format!(
                    "A: {} ({} frames)  vs  B: {} ({} frames)\n\
                     Avg: {:.2} -> {:.2} ms   P95: {:.2} -> {:.2} ms   P99: {:.2} -> {:.2} ms\n\
                     GPU: {:.2} -> {:.2} ms   Draws: {:.0} -> {:.0}   Alloc: {:.1} -> {:.1} KB/f\n\n\
                     Top Regressions / Deltas:\n",
                    a.tools.profiler_window.recording_label_a,
                    d.base_frames,
                    a.tools.profiler_window.recording_label_b,
                    d.new_frames,
                    d.base_avg_ms,
                    d.new_avg_ms,
                    d.base_p95_ms,
                    d.new_p95_ms,
                    d.base_p99_ms,
                    d.new_p99_ms,
                    d.base_gpu_ms,
                    d.new_gpu_ms,
                    d.base_draw_calls,
                    d.new_draw_calls,
                    d.base_alloc_kb,
                    d.new_alloc_kb,
                );
                for td in d.tracks.iter().take(24) {
                    out += &format!(
                        "  {:<28} {:>6.2} -> {:>6.2} ms  ({:+.2} ms / {:+.1}%)\n",
                        td.name, td.base_avg, td.new_avg, td.delta_ms, td.delta_pct
                    );
                }
                out
            },
            "",
        );
        f.end();

        // ============================================================ TAB 7: AUDIT (FR-DIA-04)
        let aud_box = f.begin_scroll("prof-card");
        aud_box.set_style("flex-grow", "1");
        f.show_if(aud_box, |a| a.tools.profiler_window.tab == ProfilerTab::Audit);
        f.begin_row("");
        f.btn(
            "Run Audit",
            |a| {
                run_project_audit(a);
            },
            "",
        );
        f.choice(
            "",
            |_| vec!["All".into(), "Warn+".into(), "Errors".into()],
            |a| a.tools.profiler_window.audit_min_severity,
            |a, i| a.tools.profiler_window.audit_min_severity = i,
        )
        .set_inline_style("width: 96px; flex-grow: 0");
        f.end();
        f.dyn_text(
            |a| {
                let Some(rep) = &a.tools.profiler_window.audit_json else {
                    return "Run Audit to inspect textures, meshes, shaders, materials, scenes and settings.".into();
                };
                let min_sev = a.tools.profiler_window.audit_min_severity;
                let mut out = format!(
                    "Scanned {} assets  |  {} err  ·  {} warn  ·  {} info\n\n",
                    rep["assets_scanned"].as_u64().unwrap_or(0),
                    rep["errors"].as_u64().unwrap_or(0),
                    rep["warnings"].as_u64().unwrap_or(0),
                    rep["infos"].as_u64().unwrap_or(0),
                );
                for f in rep["findings"].as_array().into_iter().flatten() {
                    let sev = f["severity"].as_str().unwrap_or("info");
                    let rank = match sev {
                        "error" => 2,
                        "warning" => 1,
                        _ => 0,
                    };
                    if rank < min_sev {
                        continue;
                    }
                    out += &format!(
                        "[{}] {} — {}\n  {}\n",
                        sev.to_uppercase(),
                        f["asset"].as_str().unwrap_or(""),
                        f["rule"].as_str().unwrap_or(""),
                        f["message"].as_str().unwrap_or(""),
                    );
                }
                out
            },
            "",
        );
        f.end();

        // ============================================================ TAB 8: SHADERS (FR-DIA-05)
        let sh_box = f.begin_scroll("prof-card");
        sh_box.set_style("flex-grow", "1");
        f.show_if(sh_box, |a| a.tools.profiler_window.tab == ProfilerTab::Shaders);
        f.begin_row("");
        f.btn(
            "Analyze Shaders",
            |a| {
                run_shader_analysis(a);
            },
            "",
        );
        f.end();
        f.dyn_text(
            |a| {
                if a.tools.profiler_window.shader_reports.is_empty() {
                    return "Click Analyze Shaders (uses DXC to inspect SPIR-V instructions, ALU, samples, branches, registers).".into();
                }
                let mut out = format!("{:<24} {:>4} {:<6} {:>6} {:>5} {:>4} {:>4} {:>4} {:>4}\n",
                    "Shader", "Var", "Stage", "Instr", "ALU", "Tex", "Br", "Reg", "CB");
                for rep in &a.tools.profiler_window.shader_reports {
                    let name = rep["name"].as_str().unwrap_or("");
                    let vars = rep["variant_count"].as_u64().unwrap_or(1);
                    for st in rep["stages"].as_array().into_iter().flatten() {
                        out += &format!(
                            "{:<24} {:>4} {:<6} {:>6} {:>5} {:>4} {:>4} {:>4} {:>4}\n",
                            name, vars,
                            st["stage"].as_str().unwrap_or(""),
                            st["instructions"].as_u64().unwrap_or(0),
                            st["alu_ops"].as_u64().unwrap_or(0),
                            st["texture_samples"].as_u64().unwrap_or(0),
                            st["branches"].as_u64().unwrap_or(0),
                            st["estimated_temp_regs"].as_u64().unwrap_or(0),
                            st["cbuffers"].as_u64().unwrap_or(0),
                        );
                        if let Some(err) = st["error"].as_str().filter(|e| !e.is_empty()) {
                            let first = err.lines().next().unwrap_or(err);
                            out += &format!("  ERR: {first}\n");
                        }
                    }
                }
                out
            },
            "",
        );
        f.end();
    }

    fn build_frame_debugger_ui(&mut self, f: &mut Form<EditorApp>) {
        use_diagnostics_styles(f);
        fn total(a: &EditorApp) -> i32 {
            a.renderer.as_ref().map_or(0, |r| r.frame_events().len() as i32)
        }
        fn current(a: &EditorApp) -> i32 {
            if a.tools.frame_debugger.selected < 0 { total(a) - 1 } else { a.tools.frame_debugger.selected }
        }

        f.begin_toolbar();
        let enable = f.btn(
            "Enable",
            |a| {
                a.tools.frame_debugger.enabled = true;
                a.tools.frame_debugger.selected = -1;
                a.show.game = true;
                a.pending_focus_window = "Game".into();
                if a.engine.state() == PlayState::Playing {
                    a.engine.set_paused(true);
                }
            },
            "",
        );
        f.show_if(enable, |a| !a.tools.frame_debugger.enabled);
        let disable = f.btn(
            "Disable",
            |a| {
                a.tools.frame_debugger.enabled = false;
                if let Some(r) = a.renderer.as_mut() {
                    r.set_frame_capture(false, -1);
                }
            },
            "",
        );
        f.show_if(disable, |a| a.tools.frame_debugger.enabled);
        f.btn(
            "RenderDoc",
            |a| match zengine_render::renderdoc::trigger_capture() {
                Ok(n) => a.set_status(&format!("RenderDoc capture triggered (#{n})"), 0),
                Err(e) => a.set_status(&e, 1),
            },
            "",
        );
        let slider = f.range(
            "",
            1.0,
            2.0,
            |a| {
                let t = total(a);
                (if a.tools.frame_debugger.selected < 0 { t } else { a.tools.frame_debugger.selected + 1 }) as f32
            },
            |a, v| {
                let (t, i) = (total(a), v.round() as i32);
                a.tools.frame_debugger.selected = if i >= t { -1 } else { i - 1 };
            },
            true,
        );
        slider.set_inline_style("width: 220px; flex-grow: 0");
        let prev = f.btn(
            "<",
            |a| {
                let shown =
                    if a.tools.frame_debugger.selected < 0 { total(a) } else { a.tools.frame_debugger.selected + 1 };
                a.tools.frame_debugger.selected = (shown - 2).max(0);
            },
            "",
        );
        let next = f.btn(
            ">",
            |a| {
                let t = total(a);
                let shown = if a.tools.frame_debugger.selected < 0 { t } else { a.tools.frame_debugger.selected + 1 };
                a.tools.frame_debugger.selected = if shown >= t - 1 { -1 } else { shown };
            },
            "",
        );
        let count = f.dyn_text(
            |a| {
                let t = total(a);
                let shown = if a.tools.frame_debugger.selected < 0 { t } else { a.tools.frame_debugger.selected + 1 };
                format!("{shown} of {t} events")
            },
            "ed-cell",
        );
        for e in [slider.el(), prev.el(), next.el(), count.el()] {
            f.show_if(e, |a| a.tools.frame_debugger.enabled && total(a) > 0);
        }
        f.on_sync(move |a| {
            let hi = total(a).max(1) as f32;
            if slider.high_value() != hi {
                slider.set_range(1.0, hi);
            }
        });
        let hint = f.text(
            "Captures the Game view: selecting an event draws the frame up to it. GPU pass timings are in the \
             Profiler (GPU.*).",
            "ed-note",
        );
        f.show_if(hint, |a| !a.tools.frame_debugger.enabled);
        f.end();

        let body = f.begin_box("");
        body.set_inline_style("flex-grow: 1");
        f.show_if(body, |a| a.tools.frame_debugger.enabled);
        f.dyn_text(
            |a| {
                let mut per_pass: BTreeMap<String, i32> = BTreeMap::new();
                for ev in a.renderer.as_ref().map_or(&[][..], |r| r.frame_events()) {
                    *per_pass.entry(ev.pass.clone()).or_default() += 1;
                }
                per_pass.iter().map(|(p, c)| format!("{p} {c}   ")).collect()
            },
            "ed-note",
        );
        f.begin_box("fd-split");
        f.begin_box("fd-events");
        const PASS_BASE: u64 = 1 << 32;
        #[derive(Default)]
        struct Shown {
            events: Vec<FrameEvent>,
            passes: Vec<(String, Vec<usize>)>,
            selected: i32,
        }
        let shown = Rc::new(RefCell::new(Shown::default()));
        let tree = f.add(TreeView::new());
        let sh = shown.clone();
        tree.set_children(move |id| {
            let s = sh.borrow();
            if id == 0 {
                (0..s.passes.len() as u64).map(|i| PASS_BASE + i).collect()
            } else if id >= PASS_BASE {
                s.passes
                    .get((id - PASS_BASE) as usize)
                    .map_or_else(Vec::new, |p| p.1.iter().map(|&e| e as u64 + 1).collect())
            } else {
                Vec::new()
            }
        });
        let sh = shown.clone();
        tree.set_parent_of(move |id| {
            if id >= PASS_BASE {
                return 0;
            }
            let s = sh.borrow();
            s.passes.iter().position(|p| p.1.iter().any(|&e| e as u64 + 1 == id)).map_or(0, |p| PASS_BASE + p as u64)
        });
        tree.set_make_item(|| Label::new("").upcast());
        let sh = shown.clone();
        tree.set_bind_item(move |e, id, _| {
            let s = sh.borrow();
            if id >= PASS_BASE {
                let Some(p) = s.passes.get((id - PASS_BASE) as usize) else { return };
                e.set_text(&format!("{}  ({})", p.0, p.1.len()));
                e.add_class("fd-pass");
                e.remove_class("fd-past");
                return;
            }
            let i = id as i64 - 1;
            e.remove_class("fd-pass");
            let text = s.events.get(i as usize).map_or_else(String::new, |ev| format!("{}  {}", i + 1, ev.name));
            e.set_text(&text);
            e.enable_class("fd-past", s.selected >= 0 && i > s.selected as i64);
        });
        let q = f.queue();
        tree.set_on_selection_changed(move |ids| {
            let Some(&id) = ids.first().filter(|&&id| id < PASS_BASE && id > 0) else { return };
            let i = id as i32 - 1;
            q.push(move |a: &mut EditorApp| {
                a.tools.frame_debugger.selected = if i >= total(a) - 1 { -1 } else { i };
            });
        });
        let last_shown = Rc::new(RefCell::new(-2));
        f.on_sync(move |a| {
            let events = a.renderer.as_ref().map_or(&[][..], |r| r.frame_events());
            let changed = {
                let s = shown.borrow();
                s.events.len() != events.len()
                    || s.events.iter().zip(events).any(|(x, y)| x.pass != y.pass || x.name != y.name)
            };
            let cur = current(a);
            if changed {
                let mut s = shown.borrow_mut();
                s.events = events.to_vec();
                s.passes.clear();
                for (i, ev) in s.events.clone().iter().enumerate() {
                    match s.passes.last_mut() {
                        Some(p) if p.0 == ev.pass => p.1.push(i),
                        _ => s.passes.push((ev.pass.clone(), vec![i])),
                    }
                }
                drop(s);
                tree.rebuild();
                *last_shown.borrow_mut() = -2;
            } else if let Some(r) = a.renderer.as_ref() {
                shown.borrow_mut().events = r.frame_events().to_vec();
            }
            shown.borrow_mut().selected = a.tools.frame_debugger.selected;
            if cur != *last_shown.borrow() {
                *last_shown.borrow_mut() = cur;
                if cur >= 0 {
                    tree.set_selected_ids(&[cur as u64 + 1], false);
                    tree.scroll_to_id(cur as u64 + 1);
                }
                tree.refresh_items();
            }
        });
        let empty = f.note("No events yet (is the Game view visible?)");
        f.show_if(empty, |a| total(a) == 0);
        f.end();

        f.begin_scroll("fd-details");
        fn event(a: &EditorApp) -> Option<&FrameEvent> {
            let c = current(a);
            a.renderer.as_ref().and_then(|r| r.frame_events().get(usize::try_from(c).ok()?))
        }
        f.dyn_text(
            |a| event(a).map_or_else(String::new, |e| format!("Event {}: {}", current(a) + 1, e.name)),
            "ed-header",
        );
        let fields: [(&str, fn(&FrameEvent) -> String); 14] = [
            ("Pass", |e| e.pass.clone()),
            ("Render Target", |e| e.render_target.clone()),
            ("Batch Break", |e| e.batch_break_reason.clone()),
            ("Instances", |e| e.instances.to_string()),
            ("Mesh", |e| e.mesh.clone()),
            ("Material", |e| e.material.clone()),
            ("Shader", |e| e.shader.clone()),
            ("Keywords", |e| e.shader_keywords.clone()),
            ("Textures", |e| e.textures.join(", ")),
            ("Blend", |e| e.blend.clone()),
            ("Depth", |e| e.depth.clone()),
            ("Raster", |e| e.raster.clone()),
            ("Triangles", |e| e.triangles.to_string()),
            ("Vertices", |e| e.vertices.to_string()),
        ];
        for (label, get) in fields {
            f.info(label, move |a| {
                let v = event(a).map(get).unwrap_or_default();
                if v.is_empty() { "-".into() } else { v }
            });
        }
        f.end();
        f.end();
        f.end();
    }
}

pub fn build_profiler_ui(app: &mut EditorApp, f: &mut Form<EditorApp>) {
    <EditorApp as DiagnosticsExt>::build_profiler_ui(app, f);
}
pub fn build_frame_debugger_ui(app: &mut EditorApp, f: &mut Form<EditorApp>) {
    <EditorApp as DiagnosticsExt>::build_frame_debugger_ui(app, f);
}
