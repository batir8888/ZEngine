//! Window contents on UI Toolkit for diagnostics (C++ `DiagnosticsUITK.cpp`, 346 lines): the Profiler (frame time
//! graph, scope table of `prism_platform::Profiler`). The Background Tasks window is in `tasks.rs`. The Frame
//! Debugger's content (`BuildFrameDebuggerUI`) is not ported: it lists the renderer's captured draw events, and
//! prism-render has no event capture yet (see `frame_debugger`).

use std::rc::Rc;

use prism_engine::PlayState;
use prism_math::{Color, Vec2};
use prism_platform::Profiler;
use prism_ui::uitk::{Label, ListView, Painter, Rect, SelectionType, StyleSheet, VisualElement};

use crate::app::EditorApp;
use crate::form::Form;

const DIAGNOSTICS_USS: &str = r#"
.prof-graph { height: 96px; margin: 4px; background-color: #282828; border-width: 1px; border-color: #232323; border-radius: 3px; flex-shrink: 0; }
.prof-graph__title { position: absolute; left: 6px; top: 2px; color: #A8A8A8; font-size: 11.5px; }
.prof-bar { width: 140px; height: 10px; margin: 0 6px; flex-shrink: 0; background-color: #2A2A2A; border-radius: 3px; }
.fd-split { flex-direction: row; flex-grow: 1; }
.fd-events { width: 45%; flex-shrink: 0; border-right-width: 1px; border-color: #232323; }
.fd-details { flex-grow: 1; }
.fd-past { color: #7F7F7F; }
.fd-pass { -unity-font-style: bold; }
.task { padding: 4px 4px 6px 4px; border-bottom-width: 1px; border-color: #232323; flex-shrink: 0; }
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

impl EditorApp {
    /// The Profiler window's content.
    pub fn build_profiler_ui(&mut self, f: &mut Form<EditorApp>) {
        use_diagnostics_styles(f);
        f.begin_toolbar();
        f.btn("Reset", |_| Profiler::get().reset(), "");
        f.bool_at("", |a| &mut a.profiler_paused).set_text("Pause");
        f.flex();
        f.dyn_text(
            |a| {
                format!(
                    "{:.1} FPS  ({:.2} ms)   Memory: {:.0} MB",
                    a.fps_smooth,
                    1000.0 / a.fps_smooth.max(1.0) as f64,
                    crate::platform::process_memory_mb()
                )
            },
            "",
        );
        f.end();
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

        // Frame-time graph (oldest sample on the left).
        let graph = f.add(VisualElement::new());
        graph.add_class("prof-graph");
        let title = graph.add(Label::new(""));
        title.add_class("prof-graph__title");
        graph.set_live_content(true); // profiler history
        graph.set_generate_visual_content(|p: &mut Painter, r: Rect| {
            let prof = Profiler::get();
            let Some(frame) = prof.tracks().iter().rfind(|t| t.name == "Frame") else { return };
            if frame.history.is_empty() {
                return;
            }
            let n = frame.history.len();
            let w = prof.write_index();
            let peak = frame.history.iter().fold(1.0f32, |m, &v| m.max(v));
            let top = peak * 1.2;
            // 16.7 ms (60 FPS) guide.
            if 16.7 < top {
                let y = r.h - (16.7 / top) * (r.h - 4.0);
                p.fill_rect(Rect::new(0.0, y, r.w, 1.0), Color::rgba(0.35, 0.55, 0.35, 0.6), None);
            }
            p.begin_path();
            for i in 0..n {
                let v = frame.history[(w + i) % n];
                let pt = Vec2::new(r.w * i as f32 / (n - 1).max(1) as f32, r.h - 2.0 - (v / top) * (r.h - 6.0));
                if i == 0 {
                    p.move_to(pt);
                } else {
                    p.line_to(pt);
                }
            }
            p.stroke(Color::rgba(0.45, 0.75, 1.0, 1.0), 1.5);
        });
        f.on_sync(move |a| {
            if !a.profiler_paused {
                graph.mark_dirty_repaint();
            }
            let peak = Profiler::get()
                .tracks()
                .iter()
                .filter(|t| t.name == "Frame")
                .flat_map(|t| t.history.iter().copied())
                .fold(0.0f32, f32::max);
            let s = format!("Frame time (peak {peak:.1} ms)");
            if s != title.text() {
                title.set_text(&s);
            }
        });

        // Scope table.
        f.begin_row("ed-table-header");
        f.text("Scope", "ed-cell ed-cell--grow");
        f.text("Last", "ed-cell ed-cell--right").set_inline_style("width: 64px");
        f.text("Average", "ed-cell ed-cell--right").set_inline_style("width: 74px");
        f.text("Peak", "ed-cell ed-cell--right").set_inline_style("width: 64px");
        f.text("", "ed-cell").set_inline_style("width: 152px");
        f.end();
        let list = f.add(ListView::new());
        list.add_class("ed-list");
        list.set_fixed_item_height(20.0);
        list.set_selection_type(SelectionType::None);
        list.set_make_item(|| {
            let row = VisualElement::new();
            row.add_class("ed-list-row");
            let l = row.add(Label::new(""));
            l.add_class("ed-cell");
            l.add_class("ed-cell--grow");
            for w in [64, 74, 64] {
                let l = row.add(Label::new(""));
                l.add_class("ed-cell");
                l.add_class("ed-cell--right");
                l.set_style("width", &format!("{w}px"));
            }
            let bar = row.add(VisualElement::new());
            bar.add_class("prof-bar");
            bar.set_live_content(true);
            let be = bar.el();
            bar.set_generate_visual_content(move |p: &mut Painter, r: Rect| {
                let v = be.user_value("v").and_then(|v| v.as_f64()).unwrap_or(0.0) as f32;
                if v > 0.0 {
                    p.fill_rect(
                        Rect::new(0.0, 0.0, r.w * v.clamp(0.0, 1.0), r.h),
                        Color::rgba(0.3, 0.55, 0.95, 1.0),
                        Some(&[3.0; 4]),
                    );
                }
            });
            row.upcast()
        });
        list.set_bind_item(|row, i| {
            let prof = Profiler::get();
            let tracks = prof.tracks();
            let Some(t) = tracks.get(i as usize) else { return };
            let frame_avg = tracks.iter().rev().find(|x| x.name == "Frame").map_or(16.0, |x| x.average.max(0.01));
            row.child_at(0).set_text(t.name);
            row.child_at(1).set_text(&format!("{:.2}", t.last));
            row.child_at(2).set_text(&format!("{:.2}", t.average));
            row.child_at(3).set_text(&format!("{:.2}", t.peak));
            let bar = row.child_at(4);
            bar.set_user_value("v", (t.average / frame_avg) as f64);
            bar.mark_dirty_repaint();
        });
        f.on_sync(move |a| {
            let n = Profiler::get().tracks().len() as i32;
            if list.item_count() != n {
                list.set_item_count(n);
            } else if !a.profiler_paused {
                list.refresh_items();
            }
        });
    }
}
