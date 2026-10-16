//! Window contents on UI Toolkit for diagnostics (C++ `DiagnosticsUITK.cpp`, 346 lines): the Profiler (frame time
//! graph, scope table of `prism_platform::Profiler`, including the renderer's `"GPU.<pass>"` timings) and the Frame
//! Debugger (the Game view's captured draw events by pass, the selected event's state). The Background Tasks window is
//! in `tasks.rs`.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use prism_engine::PlayState;
use prism_math::{Color, Vec2};
use prism_platform::Profiler;
use prism_render::FrameEvent;
use prism_ui::uitk::{Label, ListView, Painter, Rect, SelectionType, StyleSheet, TreeView, VisualElement};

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

    /// The Frame Debugger window's content (C++ `BuildFrameDebuggerUI`).
    pub fn build_frame_debugger_ui(&mut self, f: &mut Form<EditorApp>) {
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
