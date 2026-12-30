//! Progress of operations that block the editor: the start-up screen while a project opens and the build progress
//! window. Both draw frames of their own while the work runs, between the editor's frames: the window's messages are
//! pumped (it stays responsive), the start-up screen fills the window, and the build window is a modal over the
//! editor's last frame with the build's steps, the time they took and a Cancel button.
//!
//! Editor code reports through [`EditorApp::report_progress`]. Code that cannot reach the editor (the engine opening a
//! project) reports through `zengine_core::progress`, whose hook [`EditorApp::with_progress_hook`] installs while it
//! lends the window and the renderer to the screen. Without a visible window (tests, batch builds, headless editors)
//! nothing is drawn and the reports cost nothing.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

use zengine_math::{Color, Vec2};
use zengine_platform::Window;
use zengine_render::Renderer;
use zengine_ui::uitk::{Button, Element, Handle, Label, Painter, ProgressBar, Rect, StyleSheet, VisualElement};

use crate::app::{EDITOR_VERSION, EditorApp};
use crate::gui;
use crate::host::UiHost;

const PROGRESS_USS: &str = r#"
.pg-splash { flex-grow: 1; background-color: var(--bg-app); align-items: center; justify-content: center; }
.pg-card { width: 540px; padding: 30px 34px 26px 34px; background-color: var(--bg-popup); border-radius: 12px; border-width: 1px; border-color: var(--line); }
.pg-brand-row { flex-direction: row; align-items: center; margin: 0 0 26px 0; }
.pg-logo { width: 60px; height: 60px; margin: 0 18px 0 0; flex-shrink: 0; }
.pg-brand { font-size: 28px; -unity-font-style: bold; color: var(--text-strong); padding: 0; }
.pg-version { color: var(--text-muted); padding: 0; }
.pg-name { font-size: 16px; -unity-font-style: bold; color: var(--text-strong); padding: 0; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
.pg-sub { color: var(--text-muted); padding: 2px 0 0 0; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
.pg-step { color: var(--text); padding: 14px 0 6px 0; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
.pg-bar { margin: 0; }
.pg-bar .unity-progress-bar__background { height: 8px; min-height: 8px; border-width: 0; border-radius: 4px; background-color: var(--input); }
.pg-bar .unity-progress-bar__progress { border-radius: 4px; background-color: var(--accent); }
.pg-bar .unity-progress-bar__title-container { display: none; }
.pg-detail-row { flex-direction: row; align-items: center; margin: 6px 0 0 0; }
.pg-detail { flex-grow: 1; flex-shrink: 1; color: var(--text-muted); padding: 0; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
.pg-percent { flex-shrink: 0; color: var(--text-label); padding: 0 0 0 10px; -unity-font-style: bold; }
.pg-modal { flex-grow: 1; background-color: var(--bg-panel); padding: 16px 18px 14px 18px; }
.pg-head { flex-direction: row; align-items: center; }
.pg-title { flex-grow: 1; flex-shrink: 1; font-size: 16px; -unity-font-style: bold; color: var(--text-strong); padding: 0; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
.pg-elapsed { color: var(--text-muted); padding: 0 0 0 10px; flex-shrink: 0; }
.pg-modal .pg-sub { padding: 2px 0 0 0; }
.pg-steps { margin: 14px 0 0 0; padding: 6px 0; border-top-width: 1px; border-color: var(--line); }
.pg-row { flex-direction: row; align-items: center; min-height: 21px; }
.pg-dot { width: 8px; height: 8px; border-radius: 4px; margin: 0 10px 0 4px; flex-shrink: 0; background-color: var(--line-strong); }
.pg-dot--done { background-color: var(--ok); }
.pg-dot--current { background-color: var(--accent); width: 10px; height: 10px; border-radius: 5px; margin: 0 9px 0 3px; }
.pg-row-name { flex-grow: 1; flex-shrink: 1; color: var(--text-muted); padding: 0; }
.pg-row--done .pg-row-name { color: var(--text-label); }
.pg-row--current .pg-row-name { color: var(--text-strong); -unity-font-style: bold; }
.pg-row-time { color: var(--text-muted); padding: 0; flex-shrink: 0; }
.pg-foot { flex-direction: row; justify-content: flex-end; margin: 12px 0 0 0; }
.pg-foot .unity-button { min-width: 90px; min-height: 24px; }
"#;

/// How often a running operation redraws its progress (and pumps the window's messages).
const REDRAW: Duration = Duration::from_millis(33);

/// A step of an operation whose steps are known up front (a build): its row in the list.
struct Step {
    name: String,
    weight: f32,
    row: Element,
    dot: Element,
    time: Handle<Label>,
    ms: Option<f64>,
}

/// A progress screen: what it shows and the toolkit panel it is drawn with.
pub struct ProgressScreen {
    host: UiHost,
    splash: bool,
    title: Handle<Label>,
    step: Handle<Label>,
    bar: Handle<ProgressBar>,
    detail: Handle<Label>,
    percent: Handle<Label>,
    elapsed: Option<Handle<Label>>,
    steps_box: Option<Element>,
    steps: Vec<Step>,
    current: Option<usize>,
    step_text: String,
    fraction: f32,
    start: Instant,
    step_start: Instant,
    last_draw: Option<Instant>,
    cancel: Rc<Cell<bool>>,
    cancel_button: Option<Handle<Button>>,
    ui_scale: f32,
    /// The modal's height as its content measured at the last draw (0: not drawn yet).
    measured: f32,
    /// The editor window that had the focus before the screen (given back at the end).
    focus: Option<gui::WindowId>,
}

fn hex(c: u32) -> Color {
    let b = |s: u32| ((c >> s) & 0xFF) as f32 / 255.0;
    Color::rgba(b(16), b(8), b(0), 1.0)
}

/// The ZEngine mark (`assets/branding/zengine-logo.svg`): a rounded tile with a Z running from cyan to violet.
pub fn paint_logo(p: &mut Painter, r: Rect) {
    let s = r.w.min(r.h) / 1024.0;
    let radius = 216.0 * s;
    p.fill_rect(Rect { x: 64.0 * s, y: 64.0 * s, w: 896.0 * s, h: 896.0 * s }, hex(0x1E222D), Some(&[radius; 4]));
    let pt = |x: f32, y: f32| Vec2::new(x * s, y * s);
    let quads = [
        ([pt(303.6, 252.0), pt(831.6, 252.0), pt(810.2, 386.0), pt(282.2, 386.0)], 0x22D3EE),
        ([pt(576.2, 386.0), pt(810.2, 386.0), pt(447.8, 638.0), pt(213.8, 638.0)], 0x6596F3),
        ([pt(213.8, 638.0), pt(769.8, 638.0), pt(748.4, 772.0), pt(192.4, 772.0)], 0xA855F7),
    ];
    for (q, c) in quads {
        p.triangles(&q, &[0, 1, 2, 0, 2, 3], hex(c));
    }
}

fn add_label(parent: Element, text: &str, cls: &str) -> Handle<Label> {
    let l = parent.add(Label::new(text));
    l.add_class(cls);
    l
}

fn clock(d: Duration) -> String {
    let s = d.as_secs();
    format!("{}:{:02}", s / 60, s % 60)
}

fn ms_text(ms: f64) -> String {
    if ms >= 60000.0 {
        clock(Duration::from_secs_f64(ms / 1000.0))
    } else if ms >= 1000.0 {
        format!("{:.1} s", ms / 1000.0)
    } else {
        format!("{ms:.0} ms")
    }
}

impl ProgressScreen {
    /// A screen titled `title` over `subtitle` (a project's path, a build's output). `splash`: the start-up screen
    /// that fills the window; otherwise a modal window over the editor, with Cancel when `cancellable`.
    pub fn new(title: &str, subtitle: &str, splash: bool, cancellable: bool, ui_scale: f32, build_id: &str) -> Self {
        let host = UiHost::new("Progress");
        host.panel().add_theme_sheet(StyleSheet::parse(PROGRESS_USS, "builtin:progress.uss"));
        let root = host.root();
        let cancel = Rc::new(Cell::new(false));
        let mut cancel_button = None;
        let (mut elapsed, mut steps_box) = (None, None);
        let (title_label, step, bar, detail, percent);
        if splash {
            root.add_class("pg-splash");
            let card = root.add(VisualElement::new()).el();
            card.add_class("pg-card");
            let brand = card.add(VisualElement::new()).el();
            brand.add_class("pg-brand-row");
            let logo = brand.add(VisualElement::new());
            logo.add_class("pg-logo");
            logo.set_generate_visual_content(paint_logo);
            let names = brand.add(VisualElement::new()).el();
            add_label(names, "ZEngine", "pg-brand");
            add_label(names, &format!("Editor {EDITOR_VERSION} (build {build_id})"), "pg-version");
            title_label = add_label(card, title, "pg-name");
            add_label(card, subtitle, "pg-sub");
            step = add_label(card, "", "pg-step");
            bar = card.add(ProgressBar::new());
            let row = card.add(VisualElement::new()).el();
            row.add_class("pg-detail-row");
            detail = add_label(row, "", "pg-detail");
            percent = add_label(row, "", "pg-percent");
        } else {
            root.add_class("pg-modal");
            let head = root.add(VisualElement::new()).el();
            head.add_class("pg-head");
            title_label = add_label(head, title, "pg-title");
            elapsed = Some(add_label(head, "0:00", "pg-elapsed"));
            add_label(root, subtitle, "pg-sub");
            step = add_label(root, "", "pg-step");
            bar = root.add(ProgressBar::new());
            let row = root.add(VisualElement::new()).el();
            row.add_class("pg-detail-row");
            detail = add_label(row, "", "pg-detail");
            percent = add_label(row, "", "pg-percent");
            let list = root.add(VisualElement::new()).el();
            list.add_class("pg-steps");
            list.set_style("display", "none");
            steps_box = Some(list);
            if cancellable {
                let foot = root.add(VisualElement::new()).el();
                foot.add_class("pg-foot");
                let b = foot.add(Button::new("Cancel"));
                let c = cancel.clone();
                b.set_clicked(move || c.set(true));
                b.set_tooltip("Stops the build after the file or step it is working on");
                cancel_button = Some(b);
            }
        }
        bar.add_class("pg-bar");
        bar.kind().low_value.set(0.0);
        bar.kind().high_value.set(1.0);
        let now = Instant::now();
        ProgressScreen {
            host,
            splash,
            title: title_label,
            step,
            bar,
            detail,
            percent,
            elapsed,
            steps_box,
            steps: Vec::new(),
            current: None,
            step_text: String::new(),
            fraction: 0.0,
            start: now,
            step_start: now,
            last_draw: None,
            cancel,
            cancel_button,
            ui_scale,
            measured: 0.0,
            focus: None,
        }
    }

    pub fn set_title(&mut self, title: &str) {
        self.title.set_text(title);
    }

    /// The steps of the operation and their weights in the bar (a build's steps; the start-up screen has none).
    pub fn set_steps(&mut self, steps: &[(&str, f32)]) {
        let Some(list) = self.steps_box else { return };
        list.clear();
        list.set_style("display", if steps.is_empty() { "none" } else { "" });
        self.steps = steps
            .iter()
            .map(|&(name, weight)| {
                let row = list.add(VisualElement::new()).el();
                row.add_class("pg-row");
                let dot = row.add(VisualElement::new()).el();
                dot.add_class("pg-dot");
                add_label(row, name, "pg-row-name");
                let time = add_label(row, "", "pg-row-time");
                Step { name: name.to_string(), weight: weight.max(0.0), row, dot, time, ms: None }
            })
            .collect();
        self.current = None;
    }

    /// Records a report: `fraction` is of the step when the screen has steps, else of the whole operation. True when
    /// the step changed (worth drawing at once).
    pub fn set(&mut self, step: &str, fraction: f32, detail: &str) -> bool {
        let fraction = fraction.clamp(0.0, 1.0);
        let now = Instant::now();
        let index = self.steps.iter().position(|s| s.name == step);
        let mut changed = false;
        if let Some(i) = index
            && self.current != Some(i)
        {
            // Steps before this one are done (skipped ones too).
            if let Some(c) = self.current {
                self.steps[c].ms = Some(now.duration_since(self.step_start).as_secs_f64() * 1000.0);
            }
            self.current = Some(i);
            self.mark_rows();
            changed = true;
        }
        if step != self.step_text {
            self.step_text = step.to_string();
            self.step_start = now;
            self.step.set_text(step);
            self.detail.set_text(detail);
            changed = true;
        } else if !detail.is_empty() && detail != self.detail.text() {
            self.detail.set_text(detail);
        }
        if let Some(i) = index {
            let total: f32 = self.steps.iter().map(|s| s.weight).sum::<f32>().max(1e-6);
            let before: f32 = self.steps[..i].iter().map(|s| s.weight).sum();
            self.fraction = (before + self.steps[i].weight * fraction) / total;
        } else if self.steps.is_empty() {
            self.fraction = self.fraction.max(fraction);
        } else if fraction >= 1.0 && self.current.is_some_and(|c| c < self.steps.len()) {
            // The end: every step is done.
            let c = self.current.unwrap_or(0);
            self.steps[c].ms = Some(now.duration_since(self.step_start).as_secs_f64() * 1000.0);
            self.current = Some(self.steps.len());
            self.mark_rows();
            self.fraction = 1.0;
        }
        changed
    }

    fn mark_rows(&mut self) {
        let cur = self.current.unwrap_or(usize::MAX);
        for (i, s) in self.steps.iter().enumerate() {
            let (done, current) = (i < cur, i == cur);
            s.row.enable_class("pg-row--done", done);
            s.row.enable_class("pg-row--current", current);
            s.dot.enable_class("pg-dot--done", done);
            s.dot.enable_class("pg-dot--current", current);
            if !current {
                s.time.set_text(&s.ms.map(ms_text).unwrap_or_default());
            }
        }
    }

    pub fn cancelled(&self) -> bool {
        self.cancel.get()
    }

    /// Whether the screen is due for a redraw.
    pub fn due(&self) -> bool {
        self.last_draw.is_none_or(|t| t.elapsed() >= REDRAW)
    }

    /// The modal's size: its content measured at the last draw, an estimate before.
    fn modal_size(&self) -> Vec2 {
        if self.measured > 0.0 {
            return Vec2::new(500.0, self.measured);
        }
        let steps = if self.steps.is_empty() { 0.0 } else { 34.0 + 21.0 * self.steps.len() as f32 };
        let foot = if self.cancel_button.is_some() { 36.0 } else { 0.0 };
        Vec2::new(500.0, 110.0 + steps + foot)
    }

    /// Draws a frame of the screen and presents it (the window's messages are pumped first).
    pub fn present(&mut self, window: &mut Window, renderer: &mut Renderer) {
        let now = Instant::now();
        let dt = self.last_draw.map_or(1.0 / 60.0, |t| now.duration_since(t).as_secs_f32());
        self.last_draw = Some(now);
        // A close request stays pending: the editor handles it once the operation is over.
        window.pump_messages();
        if window.consume_resize() {
            renderer.resize_backbuffer(window.width(), window.height());
        }
        if window.is_minimized() || window.is_display_off() {
            return;
        }
        // Labels.
        if self.cancel.get()
            && let Some(b) = self.cancel_button
        {
            b.set_enabled(false);
            b.set_text("Cancelling...");
        }
        self.bar.set_value(self.fraction);
        self.percent.set_text(&format!("{:.0}%", self.fraction * 100.0));
        if let Some(e) = self.elapsed {
            e.set_text(&clock(now.duration_since(self.start)));
        }
        if let Some(s) = self.current.and_then(|i| self.steps.get(i)) {
            s.time.set_text(&ms_text(now.duration_since(self.step_start).as_secs_f64() * 1000.0));
        }

        let size = Vec2::new(window.width() as f32, window.height() as f32);
        gui::set_ui_scale(self.ui_scale);
        gui::new_frame(dt, size);
        let vp = gui::main_viewport();
        if self.splash {
            gui::set_next_window_pos(vp.pos);
            gui::set_next_window_size(vp.size);
            gui::begin("##progress-splash", gui::flags::NO_INPUTS | gui::flags::NO_FOCUS_ON_APPEARING);
            self.host.draw("Progress", Vec2::default());
            gui::end();
        } else {
            gui::keep_previous_frame("##progress");
            gui::set_next_window_pos(vp.pos);
            gui::set_next_window_size(vp.size);
            gui::begin("##progress-dim", gui::flags::NO_INPUTS | gui::flags::TOPMOST);
            if let Some(w) = gui::current_window() {
                gui::bring_window_to_display_front(w);
            }
            gui::add_rect_filled(vp.pos, vp.pos + vp.size, gui::rgba(0, 0, 0, 110));
            gui::end();
            let ms = self.modal_size();
            let c = vp.center();
            gui::set_next_window_pos(Vec2::new((c.x - ms.x * 0.5).floor(), (c.y - ms.y * 0.5).floor()));
            gui::set_next_window_size(ms);
            gui::begin("##progress-modal", gui::flags::MODAL | gui::flags::TOPMOST);
            if let Some(w) = gui::current_window() {
                gui::bring_window_to_display_front(w);
            }
            self.host.draw("Progress", Vec2::default());
            gui::end();
            let root = self.host.root();
            if root.child_count() > 0 {
                let last = root.child_at(root.child_count() - 1).layout();
                // The root's bottom padding (.pg-modal) under the last child.
                self.measured = ((last.y + last.h + 14.0) * self.host.panel().scale.get()).ceil();
            }
        }
        // The editor's backdrop, as its frames.
        renderer.begin_backbuffer(crate::theme::clear_color(crate::theme::color("bg-app")));
        gui::render(renderer);
        renderer.present(false);
    }
}

impl EditorApp {
    /// Opens a progress screen (see the module): `splash` for the start-up screen, else the modal progress window
    /// (with Cancel when `cancellable`). Nothing happens without a visible window.
    pub fn begin_progress(&mut self, title: &str, subtitle: &str, splash: bool, cancellable: bool) {
        if self.window.is_none() || self.renderer.is_none() || self.args.headless || self.batch {
            return;
        }
        let mut s = ProgressScreen::new(title, subtitle, splash, cancellable, self.ui_scale(), self.build_id());
        s.focus = gui::focused_window();
        self.progress = Some(s);
    }

    pub fn set_progress_title(&mut self, title: &str) {
        if let Some(p) = self.progress.as_mut() {
            p.set_title(title);
        }
    }

    pub fn set_progress_steps(&mut self, steps: &[(&str, f32)]) {
        if let Some(p) = self.progress.as_mut() {
            p.set_steps(steps);
        }
    }

    /// Reports progress (`fraction` of the step when the screen has steps, else of the whole operation; `detail`: the
    /// file being worked on, kept until the step changes) and draws the screen when it is due. True when the user
    /// asked to cancel.
    pub fn report_progress(&mut self, step: &str, fraction: f32, detail: &str) -> bool {
        let Some(p) = self.progress.as_mut() else { return false };
        let changed = p.set(step, fraction, detail);
        if (changed || p.due())
            && let (Some(w), Some(r)) = (self.window.as_mut(), self.renderer.as_mut())
        {
            p.present(w, r);
        }
        p.cancelled()
    }

    /// Closes the progress screen; the editor's next frame draws over it.
    pub fn end_progress(&mut self) {
        if let Some(p) = self.progress.take() {
            gui::focus_window(p.focus);
        }
    }

    /// Runs `f` with the window, the renderer and the progress screen lent to the hook of `zengine_core::progress`,
    /// so that code that cannot reach the editor (the engine) draws the screen as it reports; its fractions map to
    /// `lo..hi` of the bar. Without a progress screen, just runs `f`.
    pub fn with_progress_hook<T>(&mut self, lo: f32, hi: f32, f: impl FnOnce(&mut Self) -> T) -> T {
        if self.progress.is_none() || self.window.is_none() || self.renderer.is_none() {
            return f(self);
        }
        let lent = Rc::new(RefCell::new((
            self.progress.take().expect("progress"),
            self.window.take().expect("window"),
            self.renderer.take().expect("renderer"),
        )));
        let hook = lent.clone();
        let prev = zengine_core::progress::set_hook(Some(Box::new(move |stage, fraction| {
            let mut l = hook.borrow_mut();
            let (screen, window, renderer) = &mut *l;
            let changed = screen.set(stage, lo + (hi - lo) * fraction, "");
            if changed || screen.due() {
                screen.present(window, renderer);
            }
        })));
        let out = f(self);
        zengine_core::progress::set_hook(prev); // drops the hook's reference
        let (screen, window, renderer) = Rc::try_unwrap(lent).ok().expect("progress hook released").into_inner();
        self.progress = Some(screen);
        self.window = Some(window);
        self.renderer = Some(renderer);
        out
    }
}
