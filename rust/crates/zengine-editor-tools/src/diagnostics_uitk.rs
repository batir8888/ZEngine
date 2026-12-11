//! Window contents on UI Toolkit for diagnostics (C++ `DiagnosticsUITK.cpp`, 346 lines): the Profiler (frame time
//! graph, scope table of `zengine_platform::Profiler`, including the renderer's `"GPU.<pass>"` timings) and the Frame
//! Debugger (the Game view's captured draw events by pass, the selected event's state). The Background Tasks window is
//! in `tasks.rs`.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use zengine_engine::PlayState;
use zengine_math::{Color, Vec2};
use zengine_platform::Profiler;
use zengine_platform::profiler::HISTORY;
use zengine_render::FrameEvent;
use zengine_ui::uitk::{
    EventType, Handle, Key, Label, ListView, Painter, PickingMode, Rect, SelectionType, StyleSheet, TextAnchor,
    TreeView, VisualElement, layout_text,
};

use crate::profiler_window::{GPU_GROUP, Row, SortBy, build_rows, frame_stats, over_budget};
use zengine_editor_core::app::EditorApp;
use zengine_editor_core::form::Form;

const DIAGNOSTICS_USS: &str = r#"
.prof-graph { height: 112px; margin: 5px 4px 4px 4px; background-color: var(--bg-sunken); border-width: 1px; border-color: var(--line); border-radius: 3px; flex-shrink: 0; }
.prof-graph:focus { border-color: var(--accent); }
.prof-graph__title { position: absolute; left: 6px; top: 2px; color: var(--text-label); font-size: 90%; }
.prof-summary { flex-direction: row; flex-wrap: wrap; align-items: center; padding: 3px 2px 0 2px; flex-shrink: 0; }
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
.prof-bar { height: 10px; margin: 0 6px; flex-shrink: 0; background-color: var(--input); border-radius: 3px; }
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

/// Adds the diagnostics styles to a form's root (C++ `UseDiagnosticsStyles`).
pub fn use_diagnostics_styles(f: &Form<EditorApp>) {
    f.root().add_style_sheet(DIAGNOSTICS_SHEET.with(|s| s.clone()));
}

#[derive(Default)]
pub struct State {}

/// FPS targets of the Profiler's budget menu.
const TARGET_FPS: [i32; 4] = [30, 60, 120, 144];
/// Space above the graph's plot for its title.
const GRAPH_TOP: f32 = 20.0;
/// The selected scope's line in the graph.
const TRACK_COLOR: Color = Color { r: 0.55, g: 0.95, b: 0.6, a: 1.0 };
/// Scope table columns after the name: header, sort key, width (0 = the growing name column).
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

/// What the Profiler's graph and table rows read, copied from the app on sync.
#[derive(Default)]
struct ProfilerView {
    rows: Vec<Row>,
    selected_track: String,
    selected_frame: Option<usize>,
    target_fps: i32,
    budget: f32,
    hierarchy: bool,
    /// Milliseconds of the shown frame.
    frame_ms: f32,
    hover: Option<usize>,
    dragging: bool,
}

/// Blue within the budget, amber up to twice the budget, red beyond.
fn budget_color(ms: f32, budget: f32, alpha: f32) -> Color {
    if !over_budget(ms, budget) {
        Color::rgba(0.32, 0.62, 0.95, alpha)
    } else if !over_budget(ms, budget * 2.0) {
        Color::rgba(0.95, 0.70, 0.25, alpha)
    } else {
        Color::rgba(0.92, 0.35, 0.30, alpha)
    }
}

fn toggle_collapsed(a: &mut EditorApp, key: String) {
    let c = &mut a.profiler_window.collapsed;
    if !c.remove(&key) {
        c.insert(key);
    }
}

pub(crate) trait DiagnosticsExt {
    fn build_profiler_ui(&mut self, f: &mut Form<EditorApp>);
    fn build_frame_debugger_ui(&mut self, f: &mut Form<EditorApp>);
}

impl DiagnosticsExt for EditorApp {
    /// The Profiler window's content: toolbar, frame summary, the frame-time graph (click or drag to select a frame,
    /// right click or Esc for the live view, arrow keys step) and the scope table (call tree or flat list, sortable).
    fn build_profiler_ui(&mut self, f: &mut Form<EditorApp>) {
        use_diagnostics_styles(f);
        let q = f.queue();
        // What the graph painter and the table rows read (they have no access to the app).
        let view = Rc::new(RefCell::new(ProfilerView::default()));

        f.begin_toolbar();
        f.bool_at("", |a| &mut a.profiler_paused).set_text("Pause");
        f.tip("Stop recording frames (selecting a frame in the graph pauses too)");
        f.btn(
            "Reset",
            |a| {
                Profiler::get().reset();
                a.profiler_window.selected_frame = None;
            },
            "",
        );
        f.tip("Clear the recorded history");
        let live = f.btn("Live", |a| a.select_profiler_frame(None), "");
        f.tip("Back to the newest frame and resume recording (Esc)");
        f.show_if(live, |a| a.profiler_window.selected_frame.is_some());
        f.space(6.0);
        f.choice(
            "",
            |_| vec!["Hierarchy".into(), "Flat".into()],
            |a| if a.profiler_window.hierarchy { 0 } else { 1 },
            |a, i| a.profiler_window.hierarchy = i == 0,
        )
        .set_inline_style("min-width: 92px; width: 92px");
        f.tip("Call tree (scopes under the scope that enclosed them) or a flat list");
        f.choice(
            "",
            |_| TARGET_FPS.iter().map(|v| format!("{v} FPS target")).collect(),
            |a| TARGET_FPS.iter().position(|&v| v == a.profiler_window.target_fps).map_or(1, |i| i as i32),
            |a, i| a.profiler_window.target_fps = TARGET_FPS[(i.max(0) as usize).min(TARGET_FPS.len() - 1)],
        )
        .set_inline_style("min-width: 118px; width: 118px");
        f.tip("Frame budget the graph colors and the summary measure against");
        f.bool_at("", |a| &mut a.profiler_window.hide_idle).set_text("Hide idle");
        f.tip("Hide scopes that took no time in the shown frame and on average");
        f.flex();
        let search = f.text_in("", |a| a.profiler_window.filter.clone(), |a, v| a.profiler_window.filter = v, false);
        search.input().set_placeholder("Filter scopes");
        search.set_style("width", "150px");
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
        f.tip("Save the recorded frames as CSV (a row per frame, a column per scope)");
        f.end();

        // Summary chips: the shown frame against the budget, then statistics over the history.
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
        chip_frame.set_tooltip("Frame time of the shown frame (the newest one unless a frame is selected)");
        chip_avg.set_tooltip("Average frame time over the recorded history");
        chip_p99.set_tooltip("99th percentile of the frame time: 1% of the frames were slower");
        chip_over.set_tooltip("Frames over the budget of the FPS target");
        chip_gpu.set_tooltip("GPU time of the shown frame (sum of the GPU passes)");
        f.on_sync(move |a| {
            let st = &a.profiler_window;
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
                    "Draw calls: {}   Triangles: {}   Lights: {}   Scene objects: {}   Physics: {}   State: {}",
                    rs.draw_calls,
                    rs.triangles,
                    rs.lights,
                    e.scene().borrow().objects().len(),
                    if e.physics().borrow().active() { "active" } else { "idle" },
                    match e.state() {
                        PlayState::Edit => "Edit",
                        PlayState::Playing => "Playing",
                        _ => "Paused",
                    }
                )
            },
            "ed-note",
        );

        // Frame-time graph: a bar per frame (oldest on the left) colored against the budget, budget guides, the
        // selected scope's line, the selected and hovered frames.
        let graph = f.add(VisualElement::new());
        graph.add_class("prof-graph");
        graph.set_focusable(true);
        let title = graph.add(Label::new(""));
        title.add_class("prof-graph__title");
        title.set_picking_mode(PickingMode::Ignore);
        graph.set_live_content(true); // profiler history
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
            let st = ge.style(); // the editor font, a size smaller
            // A label, on a dark plate when `plate` (so it stays readable over bars and lines).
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
            // Bars.
            let gap = if bw >= 3.0 { 1.0 } else { 0.0 };
            for ago in 0..rec {
                let ms = frame.history[prof.slot(ago)];
                let y = y_of(ms);
                let c = budget_color(ms, v.budget, if Some(ago) == v.selected_frame { 1.0 } else { 0.8 });
                p.fill_rect(Rect::new(x_of(ago), y, (bw - gap).max(1.0), plot.y + plot.h - y), c, None);
            }
            // Budget guides.
            for (k, ms) in [v.budget, v.budget * 2.0].into_iter().enumerate() {
                if ms < top {
                    let y = y_of(ms).round();
                    p.fill_rect(Rect::new(0.0, y, r.w, 1.0), Color::rgba(0.85, 0.85, 0.85, 0.28), None);
                    let fps = 1000.0 / ms;
                    let label = if k == 0 { format!("{ms:.1} ms · {fps:.0} FPS") } else { format!("{ms:.1} ms") };
                    text(p, &label, r.w - 4.0, y - st.font_size - 1.0, true, Color::rgba(0.75, 0.75, 0.75, 0.9), false);
                }
            }
            // The selected scope's history.
            if !v.selected_track.is_empty() && v.selected_track != "Frame" && rec > 1 {
                let value = |ago: usize| -> f32 {
                    let slot = prof.slot(ago);
                    if v.selected_track == GPU_GROUP {
                        prof.tracks().iter().filter(|t| t.name.starts_with("GPU.")).map(|t| t.history[slot]).sum()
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
            // Selected frame: a light column over the bars and a marker above them.
            if let Some(ago) = v.selected_frame.filter(|&a| a < rec) {
                let x = x_of(ago);
                let w = bw.max(2.0);
                p.fill_rect(Rect::new(x, plot.y, w, plot.h), Color::rgba(1.0, 1.0, 1.0, 0.28), None);
                let cx = x + w * 0.5;
                let pts = [Vec2::new(cx - 5.0, plot.y - 6.0), Vec2::new(cx + 5.0, plot.y - 6.0), Vec2::new(cx, plot.y)];
                p.triangles(&pts, &[0, 1, 2], Color::rgba(1.0, 1.0, 1.0, 0.95));
            }
            // Hovered frame: a cursor line and its values.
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
                    let cur = a.profiler_window.selected_frame.unwrap_or(0) as i64;
                    a.select_profiler_frame(Some(cur.saturating_add(step).max(0) as usize));
                });
                e.stop_propagation();
            }
        });

        // Scope table: a header that sorts, a row per scope.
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
                    qq.push(move |a| a.profiler_window.sort_by(sort));
                }
            });
            headers.push((l, text, sort));
        }
        f.text("% of frame", "ed-cell").set_style("width", &format!("{}px", PCT_WIDTH + BAR_WIDTH + 12));
        f.end();
        f.on_sync(move |a| {
            for &(l, text, sort) in &headers {
                let st = &a.profiler_window;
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
                        let st = &mut a.profiler_window;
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
            // Total colored by its share of the budget: a scope over half of it is a hotspot, over all of it a problem.
            // ("Frame" fills the budget whenever VSync paces it, so only going over counts there.)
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
        f.on_sync(move |a| {
            // Resuming recording returns to the live view.
            if !a.profiler_paused && a.profiler_window.selected_frame.is_some() {
                a.profiler_window.selected_frame = None;
            }
            let st = &a.profiler_window;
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
            let mut v = view.borrow_mut();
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
    }

    /// The Frame Debugger window's content (C++ `BuildFrameDebuggerUI`).
    fn build_frame_debugger_ui(&mut self, f: &mut Form<EditorApp>) {
        use_diagnostics_styles(f);
        fn total(a: &EditorApp) -> i32 {
            a.renderer.as_ref().map_or(0, |r| r.frame_events().len() as i32)
        }
        // The event shown last: the selected one, or the last of the frame.
        fn current(a: &EditorApp) -> i32 {
            if a.frame_debugger.selected < 0 { total(a) - 1 } else { a.frame_debugger.selected }
        }

        f.begin_toolbar();
        let enable = f.btn(
            "Enable",
            |a| {
                a.frame_debugger.enabled = true;
                a.frame_debugger.selected = -1;
                a.show.game = true;
                a.pending_focus_window = "Game".into();
                if a.engine.state() == PlayState::Playing {
                    a.engine.set_paused(true); // inspect a still frame
                }
            },
            "",
        );
        f.show_if(enable, |a| !a.frame_debugger.enabled);
        let disable = f.btn(
            "Disable",
            |a| {
                a.frame_debugger.enabled = false;
                if let Some(r) = a.renderer.as_mut() {
                    r.set_frame_capture(false, -1);
                }
            },
            "",
        );
        f.show_if(disable, |a| a.frame_debugger.enabled);
        let slider = f.range(
            "",
            1.0,
            2.0,
            |a| {
                let t = total(a);
                (if a.frame_debugger.selected < 0 { t } else { a.frame_debugger.selected + 1 }) as f32
            },
            |a, v| {
                let (t, i) = (total(a), v.round() as i32);
                a.frame_debugger.selected = if i >= t { -1 } else { i - 1 };
            },
            true,
        );
        slider.set_inline_style("width: 220px; flex-grow: 0");
        let prev = f.btn(
            "<",
            |a| {
                let shown = if a.frame_debugger.selected < 0 { total(a) } else { a.frame_debugger.selected + 1 };
                a.frame_debugger.selected = (shown - 2).max(0);
            },
            "",
        );
        let next = f.btn(
            ">",
            |a| {
                let t = total(a);
                let shown = if a.frame_debugger.selected < 0 { t } else { a.frame_debugger.selected + 1 };
                a.frame_debugger.selected = if shown >= t - 1 { -1 } else { shown };
            },
            "",
        );
        let count = f.dyn_text(
            |a| {
                let t = total(a);
                let shown = if a.frame_debugger.selected < 0 { t } else { a.frame_debugger.selected + 1 };
                format!("{shown} of {t} events")
            },
            "ed-cell",
        );
        for e in [slider.el(), prev.el(), next.el(), count.el()] {
            f.show_if(e, |a| a.frame_debugger.enabled && total(a) > 0);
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
        f.show_if(hint, |a| !a.frame_debugger.enabled);
        f.end();

        let body = f.begin_box("");
        body.set_inline_style("flex-grow: 1");
        f.show_if(body, |a| a.frame_debugger.enabled);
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
        // Event tree: pass nodes (ids from 1 << 32) with their events (index + 1).
        f.begin_box("fd-events");
        const PASS_BASE: u64 = 1 << 32;
        /// What the tree shows: the events, their passes in order, and the event drawn last (-1: whole frame).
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
                a.frame_debugger.selected = if i >= total(a) - 1 { -1 } else { i };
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
                // The same frame again: keep the latest details (triangle counts etc.).
                shown.borrow_mut().events = r.frame_events().to_vec();
            }
            shown.borrow_mut().selected = a.frame_debugger.selected;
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
        // Details of the selected event.
        f.begin_scroll("fd-details");
        fn event(a: &EditorApp) -> Option<&FrameEvent> {
            let c = current(a);
            a.renderer.as_ref().and_then(|r| r.frame_events().get(usize::try_from(c).ok()?))
        }
        f.dyn_text(
            |a| event(a).map_or_else(String::new, |e| format!("Event {}: {}", current(a) + 1, e.name)),
            "ed-header",
        );
        let fields: [(&str, fn(&FrameEvent) -> String); 9] = [
            ("Pass", |e| e.pass.clone()),
            ("Mesh", |e| e.mesh.clone()),
            ("Material", |e| e.material.clone()),
            ("Shader", |e| e.shader.clone()),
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
