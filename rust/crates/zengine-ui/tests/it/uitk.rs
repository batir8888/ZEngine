//! UI Toolkit smoke test (port of tests/smoke_uitk.cpp, FR-UIS-02): USS parsing and cascade, flex layout, events,
//! controls, transitions, UXML, data binding and painting. The C++ checks and tolerances are kept; each C++
//! `TestX` function is one test here (the C++ file has no UIDocument / scripting parts).

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use serde_json::json;
use zengine_assets::AssetDatabase;
use zengine_core::Json;
use zengine_math::{Color, Vec2};
use zengine_ui::font::FontLibrary;
use zengine_ui::uitk::*;

/// Collects failures like the C++ CHECK macro and reports them all at the end of a test.
struct Checks {
    failures: Vec<String>,
}
impl Checks {
    fn new() -> Self {
        // The font the C++ build copies to bin/fonts/DefaultFont.ttf.
        let font = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../assets/fonts/Roboto-Medium.ttf");
        FontLibrary::get().set_default_font(font);
        Self { failures: Vec::new() }
    }
    fn finish(self) {
        assert!(self.failures.is_empty(), "{} failure(s):\n{}", self.failures.len(), self.failures.join("\n"));
    }
}
macro_rules! check {
    ($c:expr, $cond:expr) => {
        let ok: bool = $cond;
        if !ok {
            $c.failures.push(format!("FAIL line {}: {}", line!(), stringify!($cond)));
        }
    };
}

fn near(a: f32, b: f32, eps: f32) -> bool {
    (a - b).abs() <= eps
}
fn near5(a: f32, b: f32) -> bool {
    near(a, b, 0.5)
}
fn same_color(a: Color, b: Color) -> bool {
    near(a.r, b.r, 0.01) && near(a.g, b.g, 0.01) && near(a.b, b.b, 0.01) && near(a.a, b.a, 0.01)
}
fn rgba(r: f32, g: f32, b: f32, a: f32) -> Color {
    Color::rgba(r, g, b, a)
}
fn v2(x: f32, y: f32) -> Vec2 {
    Vec2::new(x, y)
}

#[test]
fn styles() {
    let mut c = Checks::new();
    let sheet = StyleSheet::parse(
        r#"
        /* comment */
        .panel { --accent: #ff0000; color: #00ff00; font-size: 14px; }
        Label { color: blue; }
        .title { color: var(--accent); }
        #main .title { color: rgb(0, 0, 255); }
        .box > .child:hover { background-color: rgba(255, 255, 255, 0.5); }
        .bad { colr: red; }
        .short { margin: 1px 2px 3px; border-radius: 4px; border: 2px #112233; flex: 2; }
    "#,
        "Assets/UI/test.uss",
    );
    check!(c, sheet.rules.len() == 7);
    check!(c, sheet.errors.len() == 1); // unknown property 'colr'
    check!(c, sheet.rules[3].selectors[0].specificity == 110);

    let panel = Panel::new(false);
    panel.set_size(400.0, 300.0);
    let root = panel.root();
    root.add_style_sheet(sheet.clone());
    let panel_el = root.add(VisualElement::new());
    panel_el.add_class("panel");
    panel_el.set_name("main");
    let plain = panel_el.add(Label::new("plain"));
    let title = panel_el.add(Label::new("title"));
    title.add_class("title");
    let other = root.add(Label::new("other"));
    other.add_class("title");
    let sh = root.add(VisualElement::new());
    sh.add_class("short");
    panel.update(0.0);
    check!(c, same_color(plain.style().color, rgba(0.0, 0.0, 1.0, 1.0))); // type selector beats inherited colour
    check!(c, same_color(title.style().color, rgba(0.0, 0.0, 1.0, 1.0))); // #main .title (110) beats .title (10)
    // .title with no --accent outside .panel: var() fallback -> invalid, Label rule stays
    check!(c, same_color(other.style().color, rgba(0.0, 0.0, 1.0, 1.0)));
    check!(c, near5(plain.style().font_size, 14.0)); // inherited
    title.set_style("color", "#FFFF00"); // inline wins
    panel.update(0.0);
    check!(c, same_color(title.style().color, rgba(1.0, 1.0, 0.0, 1.0)));
    // Shorthands.
    let s = sh.style();
    check!(c, s.margin[1].v == 1.0 && s.margin[2].v == 2.0 && s.margin[3].v == 3.0 && s.margin[0].v == 2.0);
    check!(
        c,
        s.radius[0].v == 4.0
            && s.radius[3].v == 4.0
            && s.border_width[2] == 2.0
            && same_color(s.border_color[0], rgba(0x11 as f32 / 255.0, 0x22 as f32 / 255.0, 0x33 as f32 / 255.0, 1.0))
    );
    check!(c, s.flex_grow == 2.0 && s.flex_basis.unit == Unit::Percent);
    // Inline declarations parse.
    let decls = parse_declarations("width: 50%; height: 20px; --x: 3", None);
    check!(c, decls.len() == 3 && decls[0].prop == Some(Prop::Width));
    c.finish();
}

#[test]
fn layout() {
    let mut c = Checks::new();
    let panel = Panel::new(false);
    panel.set_size(300.0, 200.0);
    let row = panel.root().add(VisualElement::new());
    row.set_inline_style("flex-direction: row; height: 50px; padding: 10px; border-width: 2px; margin: 5px");
    let a = row.add(VisualElement::new());
    a.set_inline_style("flex-grow: 1");
    let b = row.add(VisualElement::new());
    b.set_inline_style("flex-grow: 2");
    let cc = row.add(VisualElement::new());
    cc.set_inline_style("width: 30px");
    let abs = panel.root().add(VisualElement::new());
    abs.set_inline_style("position: absolute; right: 10px; bottom: 10%; width: 25%; height: 20px");
    let lbl = panel.root().add(Label::new("Hello, world"));
    panel.update(0.0);
    // Row: 300 - 2*5 margin - 2*10 padding - 2*2 border = 266 inner; 266 - 30 = 236 split 1:2.
    check!(c, near5(row.layout().w, 290.0) && near5(row.layout().h, 50.0) && near5(row.layout().x, 5.0));
    check!(
        c,
        near5(a.layout().w, 236.0 / 3.0) && near(b.layout().w, 236.0 * 2.0 / 3.0, 1.0) && near5(cc.layout().w, 30.0)
    );
    check!(c, near5(a.layout().x, 12.0) && near5(a.layout().h, 26.0));
    let wb = b.world_bound();
    check!(c, near(wb.x, 5.0 + 12.0 + a.layout().w, 1.0));
    check!(c, near5(abs.layout().x, 300.0 - 10.0 - 75.0) && near5(abs.layout().y, 200.0 - 20.0 - 20.0));
    check!(c, lbl.layout().h > 8.0 && lbl.layout().w > 50.0); // measured text (column stretch gives full width)
    // Wrapping text in a narrow box grows in height.
    let narrow = panel.root().add(Label::new("one two three four five six seven eight nine ten"));
    narrow.set_inline_style("width: 60px");
    panel.update(0.0);
    check!(c, narrow.layout().h > lbl.layout().h * 2.5);
    // Transforms: translate + scale move the world bound, not the layout.
    abs.set_style("translate", "5px 7px");
    abs.set_style("scale", "2");
    panel.update(0.0);
    check!(c, near5(abs.layout().x, 215.0));
    let tb = abs.world_bound();
    check!(c, near5(tb.w, 150.0) && near(tb.x, 215.0 + 5.0 - 37.5, 1.0));
    // display: none removes from layout.
    b.set_style("display", "none");
    panel.update(0.0);
    check!(c, near5(a.layout().w, 236.0));
    c.finish();
}

#[test]
fn events() {
    let mut c = Checks::new();
    let panel = Panel::new(false);
    panel.set_size(300.0, 200.0);
    panel.add_theme_sheet(default_theme("dark"));
    let order = Rc::new(RefCell::new(Vec::<String>::new()));
    let outer = panel.root().add(VisualElement::new());
    outer.set_name("outer");
    outer.set_inline_style("width: 200px; height: 100px");
    let clicks = Rc::new(Cell::new(0));
    let cl = clicks.clone();
    let btn = outer.add(Button::with_click("Press", move || cl.set(cl.get() + 1)));
    btn.set_inline_style("width: 80px; height: 30px");
    let o = order.clone();
    outer.register_trickle_callback(EventType::PointerDown, move |_| o.borrow_mut().push("outer-trickle".into()));
    let o = order.clone();
    outer.register_callback(EventType::PointerDown, move |_| o.borrow_mut().push("outer-bubble".into()));
    let o = order.clone();
    btn.register_callback(EventType::PointerDown, move |_| o.borrow_mut().push("target".into()));
    panel.update(0.0);
    let p = v2(20.0, 10.0);
    check!(c, panel.pick(p) == Some(btn.el()));
    panel.pointer_move(p, 0);
    check!(c, btn.pseudo_states() & pseudo::HOVER != 0);
    check!(c, outer.pseudo_states() & pseudo::HOVER != 0);
    panel.update(0.0);
    let hover_bg = btn.style().background;
    panel.pointer_down(p, 0, 1, 0);
    check!(c, *order.borrow() == vec!["outer-trickle", "target", "outer-bubble"]);
    check!(c, btn.pseudo_states() & pseudo::ACTIVE != 0);
    check!(c, panel.focused() == Some(btn.el()));
    panel.pointer_up(p, 0, 0);
    check!(c, clicks.get() == 1);
    // Release outside: no click.
    panel.pointer_down(p, 0, 1, 0);
    panel.pointer_up(v2(250.0, 150.0), 0, 0);
    check!(c, clicks.get() == 1);
    // Keyboard on the focused button.
    panel.key_down(Key::Enter, 0);
    check!(c, clicks.get() == 2);
    // Disabled elements ignore input.
    btn.set_enabled(false);
    panel.pointer_down(p, 0, 1, 0);
    panel.pointer_up(p, 0, 0);
    check!(c, clicks.get() == 2);
    check!(c, btn.pseudo_states() & pseudo::DISABLED != 0);
    btn.set_enabled(true);
    // StopPropagation in trickle-down stops the rest.
    order.borrow_mut().clear();
    let id = outer.register_trickle_callback(EventType::PointerDown, |e| e.stop_propagation());
    panel.pointer_down(p, 0, 1, 0);
    panel.pointer_up(p, 0, 0);
    check!(c, *order.borrow() == vec!["outer-trickle"]);
    outer.unregister_callback(id);
    // Leaving the panel clears hover.
    panel.pointer_left_panel();
    panel.update(0.0);
    check!(c, btn.pseudo_states() & pseudo::HOVER == 0);
    check!(c, !same_color(btn.style().background, hover_bg));
    // Tab moves focus between focusable elements.
    let tf = panel.root().add(TextField::new("Name"));
    panel.update(0.0);
    panel.set_focus(Some(btn.el()));
    panel.key_down(Key::Tab, 0);
    check!(c, panel.focused() == Some(tf.input().el()));
    c.finish();
}

#[test]
fn transitions() {
    let mut c = Checks::new();
    let panel = Panel::new(false);
    panel.set_size(100.0, 100.0);
    let sheet = StyleSheet::parse(".fade { opacity: 1; transition: opacity 1s linear; } .fade.out { opacity: 0; }", "");
    panel.root().add_style_sheet(sheet);
    let e = panel.root().add(VisualElement::new());
    e.add_class("fade");
    panel.update(0.0);
    check!(c, e.style().opacity == 1.0);
    e.add_class("out");
    panel.update(0.0);
    check!(c, near(e.style().opacity, 1.0, 0.01));
    panel.update(0.5);
    check!(c, near(e.style().opacity, 0.5, 0.02));
    panel.update(0.6);
    check!(c, near(e.style().opacity, 0.0, 0.001));
    // Width transitions re-run layout.
    let w = panel.root().add(VisualElement::new());
    w.set_inline_style("width: 10px; height: 5px; transition: width 0.2s linear");
    panel.update(0.0);
    w.set_style("width", "50px");
    panel.update(0.0);
    panel.update(0.1);
    check!(c, near(w.layout().w, 30.0, 1.0));
    panel.update(0.2);
    check!(c, near5(w.layout().w, 50.0));
    c.finish();
}

#[test]
fn box_shadow_paints_around_the_box() {
    let panel = Panel::new(false);
    panel.set_size(200.0, 200.0);
    let e = panel.root().add(VisualElement::new());
    e.set_inline_style(
        "position: absolute; left: 50px; top: 50px; width: 40px; height: 20px; border-radius: 4px; \
         background-color: #FFFFFF; --sh: rgba(0, 0, 0, 0.5); box-shadow: 0 6px 10px var(--sh)",
    );
    panel.update(0.0);
    let s = e.style();
    assert_eq!(s.shadow, [0.0, 6.0, 10.0, 0.0]);
    assert!(near(s.shadow_color.a, 0.5, 0.01));
    let mut dl = DrawList::default();
    panel.paint(&mut dl);
    // The shadow reaches below the box (offset + blur) with a translucent black.
    let below = dl.vertices.iter().filter(|v| v.y > 75.0 && v.r < 0.01 && v.a > 0.0 && v.a < 0.5).count();
    assert!(below > 0, "no shadow vertices below the box");
    // `none` turns it off.
    e.set_style("box-shadow", "none");
    panel.update(0.0);
    assert_eq!(e.style().shadow_color.a, 0.0);
}

/// A rectangle rounded on some corners only (a dock tab) must not fold its triangles over each other: with a
/// translucent fill (hover overlays) every overlap shows as a light seam.
#[test]
fn rounded_rect_triangles_do_not_overlap() {
    for radii in [[4.0, 4.0, 0.0, 0.0], [0.0, 6.0, 0.0, 6.0], [3.0, 0.0, 0.0, 0.0], [4.0; 4]] {
        let mut dl = DrawList::default();
        let mut p = Painter::new(&mut dl);
        p.fill_rect(Rect::new(0.0, 0.0, 50.0, 20.0), Color::rgba(1.0, 1.0, 1.0, 0.06), Some(&radii));
        // Every vertex stays within the half-pixel anti-aliasing fringe around the rectangle.
        for v in &dl.vertices {
            assert!(v.x >= -0.51 && v.x <= 50.51 && v.y >= -0.51 && v.y <= 20.51, "{radii:?}: vertex {} {}", v.x, v.y);
        }
        // No sample is covered by two triangles.
        let tri: Vec<[Vec2; 3]> = dl
            .indices
            .as_chunks::<3>()
            .0
            .iter()
            .map(|t| t.map(|i| Vec2::new(dl.vertices[i as usize].x, dl.vertices[i as usize].y)))
            .collect();
        let inside = |t: &[Vec2; 3], q: Vec2| {
            let s = |a: Vec2, b: Vec2| (b.x - a.x) * (q.y - a.y) - (b.y - a.y) * (q.x - a.x);
            let (d0, d1, d2) = (s(t[0], t[1]), s(t[1], t[2]), s(t[2], t[0]));
            (d0 > 1e-4 && d1 > 1e-4 && d2 > 1e-4) || (d0 < -1e-4 && d1 < -1e-4 && d2 < -1e-4)
        };
        for y in 0..42 {
            for x in 0..102 {
                let q = Vec2::new(x as f32 * 0.5 - 0.37, y as f32 * 0.5 - 0.29);
                let n = tri.iter().filter(|t| inside(t, q)).count();
                assert!(n <= 1, "{radii:?}: {} {} covered {n} times", q.x, q.y);
            }
        }
    }
}

/// Paint skips subtrees whose kept bounds lie outside the clip. Elements changed while scrolled out of view must
/// come back right: a panel painted at every step draws what a fresh panel with the same changes draws.
#[test]
fn skipped_subtrees_repaint_after_changes_out_of_view() {
    let _c = Checks::new(); // the font
    struct Ui {
        panel: Panel,
        sv: Handle<ScrollView>,
        labels: Vec<Handle<Label>>,
        toggles: Vec<Handle<Toggle>>,
        foldouts: Vec<Handle<Foldout>>,
    }
    let make = || {
        let panel = Panel::new(false);
        panel.set_size(300.0, 300.0);
        panel.add_theme_sheet(default_theme("dark"));
        panel
            .root()
            .add_style_sheet(StyleSheet::parse(".marked { background-color: rgb(200, 30, 30); width: 120px; }", ""));
        let sv = panel.root().add(ScrollView::new(ScrollMode::Vertical));
        sv.set_inline_style("flex-grow: 1");
        let (mut labels, mut toggles, mut foldouts) = (Vec::new(), Vec::new(), Vec::new());
        for i in 0..30 {
            let f = sv.add(Foldout::new(&format!("Section {i}")));
            labels.push(f.add(Label::new(&format!("Line {i}"))));
            toggles.push(f.add(Toggle::new("On")));
            foldouts.push(f);
        }
        Ui { panel, sv, labels, toggles, foldouts }
    };
    let change_above = |u: &Ui| {
        u.labels[1].set_text("A much longer line of text than before");
        u.labels[2].add_class("marked");
        u.toggles[0].set_value(true, false);
        u.foldouts[3].set_value(false, false);
        u.foldouts[4].add(Button::new("Added"));
        u.labels[5].set_inline_style("translate: 40px 0");
    };
    let change_below = |u: &Ui| {
        // Below the view (kept bounds out of the clip), drawn into it: an absolute child added to a section and a
        // label moved up by a style.
        let top = |e: Element| e.world_bound().y - u.sv.content().world_bound().y;
        let up = top(u.foldouts[20].content());
        u.foldouts[20].add(VisualElement::new()).set_inline_style(&format!(
            "position: absolute; top: {}px; width: 100px; height: 30px; background-color: rgb(0, 200, 0)",
            40.0 - up
        ));
        let up = top(u.labels[22].el());
        u.labels[22].set_inline_style(&format!("translate: 0 {}px; color: rgb(0, 0, 250)", 120.0 - up));
    };
    let visible = |dl: &DrawList| {
        let mut out = Vec::new();
        for cmd in &dl.commands {
            let k = &dl.indices[cmd.first_index as usize..(cmd.first_index + cmd.index_count) as usize];
            for t in k.as_chunks::<3>().0 {
                let v = t.map(|i| dl.vertices[i as usize]);
                let (x0, x1) =
                    (v.iter().map(|v| v.x).fold(f32::MAX, f32::min), v.iter().map(|v| v.x).fold(f32::MIN, f32::max));
                let (y0, y1) =
                    (v.iter().map(|v| v.y).fold(f32::MAX, f32::min), v.iter().map(|v| v.y).fold(f32::MIN, f32::max));
                let c = cmd.clip;
                if x1 <= c.x || x0 >= c.right() || y1 <= c.y || y0 >= c.bottom() {
                    continue;
                }
                let q = |f: f32| (f * 64.0).round() as i32;
                let rgb = [v[0].r, v[0].g, v[0].b].map(q);
                out.push((
                    cmd.texture.is_some(),
                    [c.x, c.y, c.w, c.h].map(q),
                    v.map(|v| [v.x, v.y, v.u, v.v, v.a].map(q)),
                    rgb,
                ));
            }
        }
        out
    };

    let a = make();
    let mut dl = DrawList::default();
    a.panel.update(0.0);
    a.panel.paint(&mut dl);
    a.sv.set_scroll_offset(v2(0.0, 100000.0));
    a.panel.update(1.0 / 60.0);
    a.panel.paint(&mut dl);
    a.panel.pointer_move(v2(100.0, 150.0), 0); // hover without a full repaint
    a.panel.update(1.0 / 60.0);
    a.panel.paint(&mut dl);
    change_above(&a); // the first sections, scrolled out above
    a.panel.update(1.0 / 60.0);
    a.panel.paint(&mut dl);
    a.panel.pointer_move(v2(299.0, 299.0), 0);
    a.sv.set_scroll_offset(v2(0.0, 0.0));
    a.panel.update(1.0 / 60.0);
    a.panel.paint(&mut dl);
    a.panel.paint(&mut dl);
    change_below(&a);
    a.panel.update(1.0 / 60.0);
    a.panel.paint(&mut dl);
    let kept = visible(&dl);

    let b = make();
    b.panel.update(0.0);
    change_above(&b);
    b.panel.pointer_move(v2(299.0, 299.0), 0);
    b.panel.update(0.0);
    change_below(&b);
    b.panel.update(0.0);
    let mut fresh = DrawList::default();
    b.panel.paint(&mut fresh);
    let fresh = visible(&fresh);
    assert!(fresh.len() > 100, "{} visible triangles", fresh.len());
    let q = |f: f32| (f * 64.0).round() as i32;
    let green = [0.0, 200.0 / 255.0, 0.0].map(q);
    let blue = [0.0, 0.0, 250.0 / 255.0].map(q);
    assert!(fresh.iter().any(|t| t.3 == green), "the absolute child is in view");
    assert!(fresh.iter().any(|t| t.3 == blue), "the moved label is in view");
    assert_eq!(kept.len(), fresh.len(), "visible triangles");
    let first = kept.iter().zip(&fresh).position(|(x, y)| x != y);
    assert!(
        first.is_none(),
        "triangle {first:?} differs: {:?} vs {:?}",
        first.map(|i| &kept[i]),
        first.map(|i| &fresh[i])
    );
}

/// A box that only layout changes (a sibling shrank, the box grows into it) drops its painted bounds: scrolled
/// out above, it grows down into the view.
#[test]
fn skipped_box_grown_by_layout_repaints() {
    let _c = Checks::new();
    let panel = Panel::new(false);
    panel.set_size(300.0, 300.0);
    panel.add_theme_sheet(default_theme("dark")); // the viewport clips
    let sv = panel.root().add(ScrollView::new(ScrollMode::Vertical));
    sv.set_inline_style("flex-grow: 1");
    let column = sv.add(VisualElement::new());
    column.set_inline_style("height: 100px");
    let grows = column.add(VisualElement::new());
    grows.set_inline_style("flex-grow: 1; background-color: rgb(250, 0, 250)");
    let fixed = column.add(VisualElement::new());
    fixed.set_inline_style("height: 60px");
    sv.add(VisualElement::new()).set_inline_style("height: 1000px");
    panel.update(0.0);
    sv.set_scroll_offset(v2(0.0, 50.0)); // the growing box (0..40) is above the view
    panel.update(0.0);
    let mut dl = DrawList::default();
    panel.paint(&mut dl);
    panel.paint(&mut dl);
    let magenta = |dl: &DrawList| dl.vertices.iter().any(|v| v.r > 0.97 && v.g < 0.01 && v.b > 0.97 && v.a > 0.99);
    assert!(!magenta(&dl), "the box is out of view");
    fixed.set_inline_style("height: 20px"); // the box: 0..80, into the view
    panel.update(1.0 / 60.0);
    panel.paint(&mut dl);
    assert!(magenta(&dl), "the grown box is painted");
}

#[test]
fn controls() {
    let mut c = Checks::new();
    let panel = Panel::new(false);
    panel.set_size(400.0, 400.0);
    panel.add_theme_sheet(default_theme("dark"));
    let clip = Rc::new(RefCell::new(String::new()));
    let cg = clip.clone();
    panel.set_get_clipboard(move || cg.borrow().clone());
    let cs = clip.clone();
    panel.set_set_clipboard(move |s| *cs.borrow_mut() = s.to_string());
    let tf = panel.root().add(TextField::new("Name"));
    let changes = Rc::new(RefCell::new(Vec::<String>::new()));
    let ch = changes.clone();
    tf.register_callback(EventType::Change, move |e| {
        ch.borrow_mut().push(e.new_value.as_str().unwrap_or("").to_string())
    });
    let tg = panel.root().add(Toggle::new("Enabled"));
    let sl = panel.root().add(Slider::new("Volume", 0.0, 10.0));
    let fo = panel.root().add(Foldout::new("Advanced"));
    let inner = fo.add(Label::new("inside"));
    let num = panel.root().add(NumericField::integer("Count"));
    let dd = panel.root().add(DropdownField::new("Mode", vec!["Low".into(), "Medium".into(), "High".into()], 0));
    panel.update(0.0);
    check!(c, inner.panel().is_some_and(|p| panel.is(&p)) && inner.parent() == Some(fo.content()));

    // Text editing.
    let r = tf.input().world_bound();
    let at = v2(r.x + 5.0, r.y + r.h * 0.5);
    panel.pointer_down(at, 0, 1, 0);
    panel.pointer_up(at, 0, 0);
    check!(c, panel.focused() == Some(tf.input().el()) && panel.wants_text_input());
    for ch in "Hello".chars() {
        panel.text_input(ch as u32);
    }
    check!(c, tf.value() == "Hello" && changes.borrow().len() == 5 && changes.borrow().last().unwrap() == "Hello");
    panel.key_down(Key::Backspace, 0);
    check!(c, tf.value() == "Hell");
    panel.key_down(Key::A, modifiers::CTRL);
    panel.key_down(Key::C, modifiers::CTRL);
    check!(c, *clip.borrow() == "Hell");
    for ch in [0x41Fu32, 0x440, 0x438] {
        panel.text_input(ch); // "При" replaces the selection
    }
    check!(c, tf.value() == "\u{41F}\u{440}\u{438}");
    panel.key_down(Key::Left, 0);
    panel.key_down(Key::V, modifiers::CTRL);
    check!(c, tf.value() == "\u{41F}\u{440}Hell\u{438}");
    // Numeric field: typing parses, focus loss reformats.
    panel.set_focus(Some(num.input().el()));
    num.input().select_all();
    for ch in "42".chars() {
        panel.text_input(ch as u32);
    }
    check!(c, num.value() == 42.0);
    panel.set_focus(None);
    check!(c, num.input().text() == "42");

    // Toggle and foldout.
    let tr = tg.checkmark().world_bound();
    let tc = v2(tr.x + 3.0, tr.y + 3.0);
    panel.pointer_down(tc, 0, 1, 0);
    panel.pointer_up(tc, 0, 0);
    check!(c, tg.value() && tg.pseudo_states() & pseudo::CHECKED != 0);
    let before = fo.layout().h;
    let fr = fo.toggle().world_bound();
    panel.pointer_down(v2(fr.x + 5.0, fr.y + 5.0), 0, 1, 0);
    panel.pointer_up(v2(fr.x + 5.0, fr.y + 5.0), 0, 0);
    panel.update(0.0);
    check!(c, !fo.value() && fo.layout().h < before);

    // Slider drag to 3/4 of the track.
    let sr = sl.input_element().unwrap().world_bound();
    let dw = sl.dragger().layout().w;
    let x = sr.x + dw * 0.5 + (sr.w - dw) * 0.75;
    panel.pointer_down(v2(x, sr.y + 8.0), 0, 1, 0);
    panel.pointer_move(v2(x, sr.y + 8.0), 0);
    panel.pointer_up(v2(x, sr.y + 8.0), 0, 0);
    check!(c, near(sl.value(), 7.5, 0.1));
    panel.update(0.0);
    check!(c, near(sl.dragger().world_bound().x, sr.x + (sr.w - dw) * 0.75, 1.0));

    // Dropdown opens a menu in the overlay; choosing an item changes the value and closes it.
    let dr = dd.input_element().unwrap().world_bound();
    panel.pointer_down(v2(dr.x + 5.0, dr.y + 5.0), 0, 1, 0);
    panel.pointer_up(v2(dr.x + 5.0, dr.y + 5.0), 0, 0);
    panel.update(0.0);
    check!(c, panel.overlay().child_count() == 1);
    let items = panel.overlay().query("", "unity-base-dropdown__item", "");
    check!(c, items.len() == 3);
    if items.len() == 3 {
        let ir = items[2].world_bound();
        panel.pointer_move(v2(ir.x + 10.0, ir.y + 5.0), 0);
        panel.pointer_down(v2(ir.x + 10.0, ir.y + 5.0), 0, 1, 0);
        panel.pointer_up(v2(ir.x + 10.0, ir.y + 5.0), 0, 0);
    }
    panel.update(0.0);
    check!(c, dd.value() == "High" && panel.overlay().child_count() == 0);
    c.finish();
}

struct VecSource {
    v: RefCell<Json>,
    sets: Cell<i32>,
}
impl BindingSource for VecSource {
    fn get(&self, _path: &str) -> Json {
        self.v.borrow().clone()
    }
    fn set(&self, _path: &str, n: &Json) -> bool {
        *self.v.borrow_mut() = n.clone();
        self.sets.set(self.sets.get() + 1);
        true
    }
}

/// A bound Vector3Field edited by typing: the bound source and the field must agree.
#[test]
fn bound_vector_typing() {
    let mut c = Checks::new();
    let panel = Panel::new(false);
    panel.set_size(300.0, 100.0);
    panel.add_theme_sheet(default_theme("dark"));
    let vf = panel.root().add(VectorField::new(3));
    vf.set_label("Position");
    vf.set_binding_path("position");
    let src = Rc::new(VecSource { v: RefCell::new(json!([-2.0, 0.5, 0.0])), sets: Cell::new(0) });
    panel.bind(panel.root(), src.clone());
    panel.update(0.0);
    let f0 = vf.fields()[0];
    check!(c, f0.input().text() == "-2");
    let r = f0.input().world_bound();
    let at = v2(r.x + 4.0, r.y + r.h * 0.5);
    panel.pointer_move(at, 0);
    panel.pointer_down(at, 0, 1, 0);
    panel.pointer_up(at, 0, 0);
    panel.update(0.016);
    panel.key_down(Key::A, modifiers::CTRL);
    panel.update(0.016);
    for ch in "3.5".chars() {
        panel.text_input(ch as u32);
        panel.update(0.016);
    }
    panel.key_down(Key::Enter, 0);
    panel.update(0.016);
    println!(
        "typed: text '{}', value {}, source {}, sets {}",
        f0.input().text(),
        f0.value(),
        src.v.borrow(),
        src.sets.get()
    );
    check!(c, f0.input().text() == "3.5");
    check!(c, near(src.v.borrow()[0].as_f64().unwrap_or(0.0) as f32, 3.5, 1e-4));
    c.finish();
}

/// TreeView: flattening, collapse / expand (arrow and keys), selection by id, reveal.
#[test]
fn tree_view() {
    let mut c = Checks::new();
    let panel = Panel::new(false);
    panel.set_size(300.0, 200.0);
    panel.add_theme_sheet(default_theme("dark"));
    // 1 -> {2 -> {4, 5}, 3}; 6 (root siblings 1 and 6)
    let kids: Rc<HashMap<u64, Vec<u64>>> = Rc::new([(0, vec![1, 6]), (1, vec![2, 3]), (2, vec![4, 5])].into());
    let parent: Rc<HashMap<u64, u64>> = Rc::new([(1, 0), (6, 0), (2, 1), (3, 1), (4, 2), (5, 2)].into());
    let tree = panel.root().add(TreeView::new());
    tree.set_inline_style("height: 180px");
    let k = kids.clone();
    tree.set_children(move |id| k.get(&id).cloned().unwrap_or_default());
    let pm = parent.clone();
    tree.set_parent_of(move |id| pm.get(&id).copied().unwrap_or(0));
    tree.set_bind_item(|e, id, _| e.set_text(&format!("node {id}")));
    let selected = Rc::new(RefCell::new(Vec::<u64>::new()));
    let sel = selected.clone();
    tree.set_on_selection_changed(move |ids| *sel.borrow_mut() = ids.to_vec());
    tree.rebuild();
    panel.update(0.0);
    let rows = tree.rows();
    check!(c, rows.len() == 6);
    check!(c, rows[1].id == 2 && rows[1].depth == 1 && rows[1].has_children && rows[2].id == 4);
    tree.set_expanded(2, false);
    check!(c, tree.rows().len() == 4 && !tree.is_expanded(2));
    // Click the arrow of node 1 to collapse it.
    panel.update(0.0);
    let mut row1: Option<Element> = None;
    tree.visit(&mut |v| {
        if v.has_class("unity-tree-view__item") && v.user_value("id").and_then(|j| j.as_u64()) == Some(1) {
            row1 = Some(v);
        }
    });
    check!(c, row1.is_some());
    if let Some(row1) = row1 {
        let ab = row1.child_at(0).world_bound();
        let cpt = v2(ab.x + ab.w * 0.5, ab.y + ab.h * 0.5);
        panel.pointer_down(cpt, 0, 1, 0);
        panel.pointer_up(cpt, 0, 0);
        check!(c, tree.rows().len() == 2 && selected.borrow().is_empty()); // the arrow toggles without selecting
        // Click the label to select; Right expands, Left goes back to the parent.
        panel.update(0.0);
        let lb = row1.child_at(1).world_bound();
        let lc = v2(lb.x + 4.0, lb.y + lb.h * 0.5);
        panel.pointer_down(lc, 0, 1, 0);
        panel.pointer_up(lc, 0, 0);
        check!(c, *selected.borrow() == vec![1]);
        // A selected row keeps its selection colour while hovered.
        panel.pointer_move(lc, 0);
        panel.update(0.0);
        let wrapper = row1.parent().unwrap();
        check!(c, wrapper.style().background.a > 0.5 && wrapper.pseudo_states() & pseudo::HOVER != 0);
        panel.key_down(Key::Right, 0);
        check!(c, tree.is_expanded(1) && tree.rows().len() == 4);
        panel.key_down(Key::Down, 0);
        check!(c, *selected.borrow() == vec![2]);
        panel.key_down(Key::Left, 0);
        check!(c, *selected.borrow() == vec![1]);
    }
    // Reveal a hidden node and select it by id.
    tree.set_expanded(1, false);
    tree.expand_to(5);
    check!(c, tree.is_expanded(1) && tree.is_expanded(2) && tree.rows().len() == 6);
    tree.set_selection_type(SelectionType::Multiple);
    tree.set_selected_ids(&[5, 6], false);
    check!(c, tree.selected_ids() == vec![5, 6]);
    c.finish();
}

fn picker_panel(theme: &str, alpha: bool, value: Color) -> (Panel, Handle<ColorField>) {
    let _font = Checks::new();
    let panel = Panel::new(theme == "dark");
    panel.set_size(322.0, 400.0);
    panel.add_theme_sheet(default_theme(theme));
    let field = panel.root().add(ColorField::new("Tint"));
    field.set_value(value, false);
    field.kind().show_alpha.set(alpha);
    panel.update(0.0);
    (panel, field)
}

fn picker_click(panel: &Panel, e: Element, x: f32, y: f32) {
    let r = e.world_bound();
    let at = v2(r.x + x * r.w, r.y + y * r.h);
    panel.pointer_down(at, 0, 1, 0);
    panel.pointer_up(at, 0, 0);
    panel.update(0.0);
}

#[test]
fn color_picker_drag_and_restore() {
    let original = rgba(0.5, 0.5, 0.5, 0.25);
    let (panel, field) = picker_panel("dark", true, original);
    let changes = Rc::new(Cell::new(0));
    let count = changes.clone();
    field.register_callback(EventType::Change, move |_| count.set(count.get() + 1));
    picker_click(&panel, field.swatch(), 0.5, 0.5);
    let part = |class| panel.overlay().q("", class, "").unwrap();
    let sv = part("unity-color-picker__sv");
    let hue = part("unity-color-picker__hue");
    let hex = part("unity-color-picker__hex").cast::<TextField>();
    let sliders = panel.overlay().query("", "unity-slider", "");
    assert_eq!(sliders.len(), 4);
    assert!(sv.world_bound().w > 200.0 && sv.world_bound().h > 100.0);
    picker_click(&panel, hue, 1.0 / 3.0, 0.5);
    assert_eq!(changes.get(), 0, "hue alone does not change grey");
    picker_click(&panel, sv, 0.75, 0.5);
    assert_eq!(changes.get(), 1);
    assert!(same_color(field.value(), rgba(0.125, 0.5, 0.125, 0.25)));
    assert_eq!(hex.value(), "#20802040");
    assert!(near(sliders[0].cast::<Slider>().value(), 0.125, 1e-5));

    let r = sv.world_bound();
    panel.pointer_down(v2(r.x + 5.0, r.y + 5.0), 0, 1, 0);
    assert_eq!(panel.pointer_capture(), Some(sv));
    panel.pointer_move(v2(r.right() + 12.0, r.bottom() + 12.0), 0);
    assert!(same_color(field.value(), rgba(0.0, 0.0, 0.0, 0.25)));
    let end = v2(r.right() + 12.0, r.y - 12.0);
    panel.pointer_move(end, 0);
    panel.pointer_up(end, 0, 0);
    assert!(panel.pointer_capture().is_none());
    assert!(same_color(field.value(), rgba(0.0, 1.0, 0.0, 0.25)));
    sliders[3].cast::<Slider>().set_value(1.0, true);
    assert_eq!(hex.value(), "#00FF00FF");
    picker_click(&panel, part("unity-color-picker__original"), 0.5, 0.5);
    assert_eq!(field.value(), original);
    assert_eq!(hex.value(), "#80808040");
}

#[test]
fn color_picker_keyboard_and_hex() {
    for alpha in [false, true] {
        let (panel, field) = picker_panel("light", alpha, rgba(1.0, 0.0, 0.0, 0.4));
        panel.set_size(240.0, 270.0);
        panel.update(0.0);
        field.focus();
        panel.key_down(Key::Space, 0);
        panel.update(0.0);
        let menu = panel.overlay().q("", "unity-color-picker", "").unwrap();
        let r = menu.world_bound();
        assert!(r.right() <= 240.0 && r.bottom() <= 270.0, "{r:?}");
        assert_eq!(menu.query("", "unity-slider", "").len(), if alpha { 4 } else { 3 });
        panel.key_down(Key::Left, 0);
        assert!(near(field.value().g, 0.01, 1e-5));
        panel.key_down(Key::Tab, modifiers::SHIFT);
        let hex = menu.q("", "unity-color-picker__hex", "").unwrap().cast::<TextField>();
        assert!(hex.input().has_focus());
        let type_hex = |s: &str| {
            panel.key_down(Key::A, modifiers::CTRL);
            for ch in s.chars() {
                panel.text_input(ch as u32);
            }
            panel.key_down(Key::Enter, 0);
        };
        type_hex("0cf");
        assert!(same_color(field.value(), rgba(0.0, 0.8, 1.0, 0.4)));
        type_hex("#ff008880");
        assert!(same_color(field.value(), rgba(1.0, 0.0, 0.533, if alpha { 0.502 } else { 0.4 })));
        type_hex("#xyz");
        assert_eq!(hex.value(), if alpha { "#FF008880" } else { "#FF0088" });
        let saved = field.value();
        panel.key_down(Key::A, modifiers::CTRL);
        for ch in "000".chars() {
            panel.text_input(ch as u32);
        }
        panel.key_down(Key::Escape, 0);
        assert_eq!(field.value(), saved);
        panel.update(0.0);
        assert_eq!(panel.overlay().child_count(), 0);
        assert!(field.has_focus());
    }
}

#[test]
fn color_picker_gradients_and_transparency() {
    let mut renderer = match zengine_render::Renderer::headless() {
        Ok(r) => r,
        Err(e) if std::env::var_os("CI").is_some() => return eprintln!("renderer unavailable, skipping: {e}"),
        Err(e) => panic!("{e}"),
    };
    for (theme, alpha) in [("dark", true), ("light", false)] {
        let (panel, field) = picker_panel(theme, alpha, rgba(0.95, 0.52, 0.23, 1.0));
        panel.popup_area.set(Rect::new(20.0, 0.0, 282.0, 400.0));
        panel.root().set_style("background-color", "var(--window)");
        panel.root().set_style("padding", "17px");
        panel.update(0.0);
        picker_click(&panel, field.swatch(), 0.5, 0.5);
        let part = |class| panel.overlay().q("", class, "").unwrap();
        let hex = part("unity-color-picker__hex").cast::<TextField>();
        hex.set_value("#3296EFC0", true);
        panel.update(0.0);
        let mut dl = DrawList::default();
        panel.paint(&mut dl);
        let (w, h) = (322, 400);
        renderer.resize_backbuffer(w, h);
        renderer.begin_backbuffer([0.15, 0.15, 0.15, 1.0]);
        renderer.draw_ui_gamma(&dl.to_ui_draw_data(w, h, false));
        let mut back = renderer.create_render_target(1, 1);
        std::mem::swap(renderer.backbuffer(), &mut back);
        let pixels = renderer.readback_rgba(&back).unwrap();
        let red = |x: f32, y: f32| pixels[(y as usize * w as usize + x as usize) * 4];
        let sv = part("unity-color-picker__sv").world_bound();
        assert!(red(sv.x + 2.0, sv.y + 2.0) > 240);
        assert!(red(sv.right() - 2.0, sv.y + 2.0) < 10);
        assert!(red(sv.x + 2.0, sv.bottom() - 2.0) < 10);
        let r = part("unity-color-picker__current").world_bound();
        let x = r.x + 12.0;
        let y = r.y + 2.0;
        // The checker alternates in both directions and is hidden on RGB-only fields.
        assert_eq!(red(x, y) != red(x + 5.0, y), alpha);
        assert_eq!(red(x, y) != red(x, y + 5.0), alpha);
        assert_eq!(red(x, y), red(x + 5.0, y + 5.0));
    }
}

/// Menus: submenus open on hover, keyboard navigation, shortcut column, close callback.
#[test]
fn menus() {
    let mut c = Checks::new();
    let panel = Panel::new(false);
    panel.set_size(600.0, 400.0);
    panel.add_theme_sheet(default_theme("dark"));
    let chosen = Rc::new(RefCell::new(String::new()));
    let closed = Rc::new(Cell::new(false));
    let pick = |name: &'static str| {
        let ch = chosen.clone();
        move || *ch.borrow_mut() = name.to_string()
    };
    let items = vec![
        MenuItem::new("New", pick("New")).with_shortcut("Ctrl+N"),
        MenuItem::separator(),
        MenuItem::submenu("Create", vec![MenuItem::new("Cube", pick("Cube")), MenuItem::new("Sphere", pick("Sphere"))]),
        MenuItem::new("Off", pick("Off")).with_enabled(false),
    ];
    let menu = show_menu(&panel, v2(10.0, 10.0), items.clone(), 0.0);
    let cl = closed.clone();
    on_menu_closed(menu, move || cl.set(true));
    panel.update(0.0);
    check!(c, menu.child_count() == 4);
    let create = menu.child_at(2);
    let cr = create.world_bound();
    panel.pointer_move(v2(cr.x + 10.0, cr.y + cr.h * 0.5), 0);
    panel.update(0.0);
    let layer = menu.parent().unwrap();
    check!(c, layer.child_count() == 2); // the submenu opened beside the row
    if layer.child_count() == 2 {
        let sub = layer.child_at(1);
        check!(c, sub.world_bound().x >= cr.right());
        let sr = sub.child_at(1).world_bound();
        let p = v2(sr.x + 10.0, sr.y + sr.h * 0.5);
        panel.pointer_move(p, 0);
        panel.pointer_down(p, 0, 1, 0);
        panel.pointer_up(p, 0, 0);
        check!(c, *chosen.borrow() == "Sphere");
    }
    panel.update(0.1);
    check!(c, panel.overlay().child_count() == 0 && closed.get());
    // Keyboard: Down skips the separator and the disabled item, Right opens the submenu, Enter chooses.
    chosen.borrow_mut().clear();
    show_menu(&panel, v2(10.0, 10.0), items.clone(), 0.0);
    panel.update(0.0);
    panel.key_down(Key::Down, 0); // New
    panel.key_down(Key::Down, 0); // Create (separator skipped)
    panel.key_down(Key::Right, 0); // opens Create, Cube is hot
    panel.key_down(Key::Enter, 0);
    check!(c, *chosen.borrow() == "Cube");
    panel.update(0.1);
    check!(c, panel.overlay().child_count() == 0);
    // Closing and reopening in one handler keeps the new menu.
    show_menu(&panel, v2(10.0, 10.0), items.clone(), 0.0);
    panel.update(0.0);
    close_menus(&panel);
    show_menu(&panel, v2(40.0, 10.0), items.clone(), 0.0);
    panel.update(0.1);
    check!(c, panel.overlay().child_count() == 1);
    close_menus(&panel);
    panel.update(0.1);
    // Escape closes without choosing.
    chosen.borrow_mut().clear();
    show_menu(&panel, v2(10.0, 10.0), items, 0.0);
    panel.update(0.0);
    panel.key_down(Key::Escape, 0);
    panel.update(0.1);
    check!(c, panel.overlay().child_count() == 0 && chosen.borrow().is_empty());
    c.finish();
}

#[test]
fn scroll_and_list() {
    let mut c = Checks::new();
    let panel = Panel::new(false);
    panel.set_size(200.0, 200.0);
    panel.add_theme_sheet(default_theme("dark"));
    let sv = panel.root().add(ScrollView::new(ScrollMode::Vertical));
    sv.set_inline_style("height: 100px");
    for i in 0..20 {
        sv.add(Label::new(&format!("row {i}"))).set_inline_style("height: 20px");
    }
    panel.update(0.0);
    check!(c, sv.content().child_count() == 20);
    check!(c, near5(sv.max_offset().y, 300.0));
    check!(c, !sv.vertical_scroller().style().display_none);
    let vr = sv.viewport().world_bound();
    panel.wheel(v2(vr.x + 10.0, vr.y + 10.0), v2(0.0, 3.0), 0);
    panel.update(0.0);
    check!(c, near5(sv.scroll_offset().y, 54.0));
    let hit = panel.pick(v2(vr.x + 10.0, vr.y + 10.0));
    // 54 + 10 px into 20 px rows
    check!(c, hit.is_some_and(|h| h.parent() == Some(sv.content()) && h.text() == "row 3"));

    // Virtualised list.
    let lv = panel.root().add(ListView::new());
    lv.set_inline_style("height: 90px");
    lv.set_fixed_item_height(20.0);
    lv.set_selection_type(SelectionType::Multiple);
    let binds = Rc::new(Cell::new(0));
    let b = binds.clone();
    lv.set_bind_item(move |e, i| {
        e.set_text(&format!("item {i}"));
        b.set(b.get() + 1);
    });
    lv.set_item_count(10000);
    panel.update(0.0);
    let rows = lv.scroll_view().content().query("", "unity-list-view__item", "");
    check!(c, rows.len() <= 7 && rows.len() >= 5);
    check!(c, near(lv.scroll_view().max_offset().y, 10000.0 * 20.0 - lv.scroll_view().viewport().layout().h, 1.0));
    lv.scroll_to_item(5000);
    panel.update(0.0);
    let lr = lv.scroll_view().viewport().world_bound();
    let last = panel.pick(v2(lr.x + 10.0, lr.bottom() - 5.0));
    check!(c, last.is_some_and(|l| l.has_class("unity-label") && l.text() == "item 5000"));
    let selected = Rc::new(RefCell::new(Vec::<i32>::new()));
    let s = selected.clone();
    lv.set_on_selection_changed(move |sel| *s.borrow_mut() = sel.to_vec());
    panel.pointer_down(v2(lr.x + 10.0, lr.bottom() - 5.0), 0, 1, 0);
    panel.pointer_up(v2(lr.x + 10.0, lr.bottom() - 5.0), 0, 0);
    check!(c, *selected.borrow() == vec![5000]);
    panel.key_down(Key::Up, 0);
    check!(c, lv.selected_index() == 4999);
    panel.key_down(Key::Down, modifiers::SHIFT);
    check!(c, lv.selected_index() == 5000);
    check!(c, binds.get() < 100);
    c.finish();
}

/// A JSON binding source with dotted paths.
struct JsonSource {
    data: RefCell<Json>,
}
impl BindingSource for JsonSource {
    fn get(&self, path: &str) -> Json {
        let d = self.data.borrow();
        let mut j = &*d;
        for k in path.split('.') {
            match j.get(k) {
                Some(x) => j = x,
                None => return Json::Null,
            }
        }
        j.clone()
    }
    fn set(&self, path: &str, v: &Json) -> bool {
        let mut d = self.data.borrow_mut();
        if path == "player.name" {
            d["player"]["name"] = v.clone();
        } else {
            d[path] = v.clone();
        }
        true
    }
}

fn write(path: &Path, text: &str) {
    zengine_core::files::write_text_file(path, text).unwrap();
}

#[test]
fn uxml_and_binding() {
    let mut c = Checks::new();
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().join("uitk_smoke");
    std::fs::create_dir_all(project.join("Assets/UI/Parts")).unwrap();
    write(
        &project.join("Assets/UI/Main.uss"),
        ".card { padding: 4px; background-color: #333; } .card Label { color: #ff8800; }",
    );
    write(
        &project.join("Assets/UI/Parts/Row.uxml"),
        r#"<ui:UXML xmlns:ui="UnityEngine.UIElements"><ui:Label name="caption" text="Row" /></ui:UXML>"#,
    );
    write(
        &project.join("Assets/UI/Main.uxml"),
        r#"<?xml version="1.0" encoding="utf-8"?>
<ui:UXML xmlns:ui="UnityEngine.UIElements" xmlns:uie="UnityEditor.UIElements">
    <ui:Style src="Main.uss" />
    <ui:Template name="Row" src="Parts/Row.uxml" />
    <!-- a comment -->
    <ui:VisualElement name="card" class="card big" style="width: 200px;">
        <ui:Label name="title">Settings &amp; more</ui:Label>
        <ui:TextField name="player" label="Player" binding-path="player.name" />
        <ui:Toggle label="Sound" binding-path="sound" value="true" />
        <ui:Slider label="Speed" low-value="1" high-value="5" value="2" binding-path="speed" />
        <ui:DropdownField label="Quality" choices="Low, High" index="1" />
        <ui:Instance template="Row" name="row1">
            <ui:AttributeOverrides element-name="caption" text="First row" />
        </ui:Instance>
        <ui:Bogus />
    </ui:VisualElement>
</ui:UXML>"#,
    );
    let mut db = AssetDatabase::new();
    db.set_project_root(&project);
    db.refresh();
    let doc = VisualTreeAsset::load(&db, "Assets/UI/Main.uxml");
    check!(
        c,
        doc.as_ref()
            .is_some_and(|d| d.errors.is_empty() && d.style_sheets.len() == 1 && d.templates.contains_key("Row"))
    );
    let Some(doc) = doc else {
        c.finish();
        return;
    };
    let panel = Panel::new(false);
    panel.set_size(400.0, 400.0);
    panel.add_theme_sheet(default_theme("dark"));
    let first = doc.clone_tree(Some(&db), panel.root());
    panel.update(0.0);
    check!(c, first.is_some_and(|f| f.name() == "card" && f.has_class("big") && near5(f.layout().w, 200.0)));
    let first = first.unwrap();
    let title = panel.root().q_as::<Label>("title", "");
    check!(
        c,
        title
            .is_some_and(|t| t.text() == "Settings & more"
                && same_color(t.style().color, rgba(1.0, 0x88 as f32 / 255.0, 0.0, 1.0)))
    );
    let caption = panel.root().q_as::<Label>("caption", "");
    check!(
        c,
        caption.is_some_and(|cp| cp.text() == "First row" && cp.parent().unwrap().type_name() == "TemplateContainer")
    );
    let toggle = panel.root().q_as::<Toggle>("", "");
    check!(c, toggle.is_some_and(|t| t.value()));
    let dd = panel.root().q_as::<DropdownField>("", "");
    check!(c, dd.is_some_and(|d| d.value() == "High"));
    check!(c, first.child_count() == 7); // the unknown element becomes a plain VisualElement
    // Round trip: serialize and parse again.
    let again = VisualTreeAsset::parse_in(Some(&db), &doc.serialize(), &doc.path);
    check!(c, again.errors.is_empty() && again.root.children.len() == doc.root.children.len());
    check!(c, again.serialize() == doc.serialize());

    // Binding to a JSON source.
    let src =
        Rc::new(JsonSource { data: RefCell::new(json!({"player": {"name": "Ada"}, "sound": false, "speed": 4.0})) });
    panel.bind(first, src.clone());
    panel.update(0.0);
    let player = panel.root().q_as::<TextField>("player", "").unwrap();
    let speed = panel.root().q_as::<Slider>("", "").unwrap();
    let toggle = toggle.unwrap();
    check!(c, player.value() == "Ada" && !toggle.value() && near5(speed.value(), 4.0));
    src.data.borrow_mut()["speed"] = json!(2.5);
    panel.update(0.0);
    check!(c, near(speed.value(), 2.5, 0.01));
    toggle.set_value(true, true);
    check!(c, src.data.borrow()["sound"] == json!(true));
    player.set_value("Grace", true);
    check!(c, src.data.borrow()["player"]["name"] == json!("Grace"));

    // Painting produces geometry and text.
    let mut dl = DrawList::default();
    panel.paint(&mut dl);
    check!(c, !dl.vertices.is_empty() && !dl.commands.is_empty());
    check!(c, dl.commands.iter().any(|cmd| cmd.texture.is_some()));
    let idx: u32 = dl.commands.iter().map(|cmd| cmd.index_count).sum();
    check!(c, idx as usize == dl.indices.len());
    // ... and converts to the renderer's indexed UI draw data (one batch per non-empty command).
    let ui = dl.to_ui_draw_data(400, 400, true);
    check!(c, ui.batches.len() == dl.commands.iter().filter(|cmd| cmd.index_count > 0).count());
    check!(c, ui.indices.len() == dl.indices.len());
    check!(c, ui.vertices.len() == dl.vertices.len());

    panel.unbind(first);
    db.set_project_root(Path::new(""));
    c.finish();
}

#[test]
fn glyphs_snap_to_physical_pixels_without_mipmaps() {
    let mut c = Checks::new();
    for scale in [1.0f32, 1.25, 1.5] {
        for align in [TextAnchor::UpperLeft, TextAnchor::UpperCenter, TextAnchor::UpperRight] {
            let layout = layout_text("RECENT PROJECTS / My Project", "", 13.5, scale, 0.0, false, align, 240.0, 0.0);
            let atlas = layout.atlas.as_ref().expect("font atlas");
            check!(c, !atlas.texture.mipmaps);
            check!(c, !layout.glyphs.is_empty());
            let tex_w = atlas.texture.width as f32;
            let tex_h = atlas.texture.height as f32;
            for g in &layout.glyphs {
                for v in [g.x0 * scale, g.y0 * scale, g.x1 * scale, g.y1 * scale] {
                    check!(c, (v - v.round()).abs() < 1e-3);
                }
                check!(c, near((g.x1 - g.x0) * scale, (g.u1 - g.u0) * tex_w, 1e-3));
                check!(c, near((g.y1 - g.y0) * scale, (g.v1 - g.v0) * tex_h, 1e-3));
            }
        }
    }
    c.finish();
}

#[test]
fn batched_clear_subtree_scroll_and_noop_schedule_no_repaint() {
    let mut c = Checks::new();
    let panel = Panel::new(false);
    panel.set_size(300.0, 200.0);
    let list = panel.root().add(VisualElement::new()).el();
    let other = panel.root().add(VisualElement::new()).el();
    let child_other = other.add(VisualElement::new()).el();
    child_other.set_inline_style("width: 20px; height: 20px");

    let mut handles = Vec::new();
    for i in 0..32 {
        let row = list.add(Button::new(&format!("Row {i}"))).el();
        row.schedule(|| {}, 10, 10);
        handles.push(row);
    }
    panel.update(0.0);
    // Focus and hover inside `list`, then batch-clear all children.
    handles[5].focus();
    let b = handles[5].world_bound();
    panel.pointer_move(Vec2::new(b.x + 2.0, b.y + 2.0), 0);
    check!(c, panel.focused() == Some(handles[5]) && panel.hovered() == Some(handles[5]));
    list.clear();
    check!(c, list.child_count() == 0);
    check!(c, panel.focused().is_none() && panel.hovered().is_none());
    for h in handles {
        check!(c, !h.is_alive());
    }

    // Subtree-scoped extra_translate updates only the scrolled subtree.
    panel.update(0.0);
    let mut dl = DrawList::default();
    panel.paint(&mut dl);
    check!(c, !panel.needs_repaint());
    let before = child_other.world_bound();
    other.set_extra_translate(Vec2::new(10.0, 25.0));
    panel.update(0.0);
    let after = child_other.world_bound();
    check!(c, near(after.x, before.x + 10.0, 0.01) && near(after.y, before.y + 25.0, 0.01));
    panel.paint(&mut dl);
    check!(c, !panel.needs_repaint());

    // A no-op scheduled callback does not force a full panel repaint.
    other.schedule(|| {}, 10, 10);
    panel.update(0.02);
    check!(c, !panel.needs_repaint());
    c.finish();
}

#[test]
fn resizing_document_keeps_root_inline_declarations() {
    let panel = Panel::new(false);
    let root = panel.root();
    root.set_inline_style("background-color: #0000ff; align-items: center; justify-content: center");
    let child = root.add(VisualElement::new());
    child.set_inline_style("width: 80px; height: 40px");
    for (width, height) in [(960.0, 540.0), (800.0, 600.0)] {
        panel.set_size(width, height);
        panel.update(0.0);
        assert!(root.inline_style_text().contains("background-color"));
        assert_eq!(child.layout().x, (width - 80.0) / 2.0);
        assert_eq!(child.layout().y, (height - 40.0) / 2.0);
    }
}
