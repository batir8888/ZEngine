//! Incremental updates of the UI Toolkit: restyling only what changed, layout results kept between passes,
//! transforms without layout. Each test checks the incremental result against a panel built from scratch in the
//! final state (or against the expected value).

use std::path::PathBuf;
use std::rc::Rc;

use zengine_math::{Color, Vec2};
use zengine_ui::font::FontLibrary;
use zengine_ui::uitk::*;

fn font() {
    let f = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../assets/fonts/Roboto-Medium.ttf");
    FontLibrary::get().set_default_font(f);
}

fn panel() -> Panel {
    let p = Panel::new(true);
    p.add_theme_sheet(default_theme("dark"));
    p.set_size(300.0, 400.0);
    p
}

/// Layout rects of every element under the panel root, in pre-order.
fn rects(p: &Panel) -> Vec<Rect> {
    let mut out = Vec::new();
    p.root().visit(&mut |e| out.push(e.layout()));
    out
}

/// An inspector-like tree; `long` and `hidden` select the final state of the parts the tests change.
fn build(p: &Panel, long: bool, hidden: bool) -> (Element, Element) {
    let sv = p.root().add(ScrollView::new(ScrollMode::Vertical));
    sv.el().set_style("flex-grow", "1");
    let mut label = Element::NONE;
    let mut section = Element::NONE;
    for i in 0..12 {
        let f = sv.add(Foldout::new(&format!("Section {i}")));
        f.add(Toggle::new("Enabled"));
        f.add(TextField::new("Name"));
        let l = f.add(Label::new(if i == 5 && long {
            "A much longer text that wraps over several lines in this narrow panel, much longer than before"
        } else {
            "Short"
        }));
        l.el().set_style("white-space", "normal");
        let row = f.add(VisualElement::new());
        row.el().set_style("flex-direction", "row");
        row.add(Button::new("A"));
        row.add(Button::new("B"));
        if i == 5 {
            label = l.el();
        }
        if i == 7 {
            section = f.el();
            if hidden {
                f.el().set_style("display", "none");
            }
        }
    }
    (label, section)
}

#[test]
fn incremental_layout_matches_a_fresh_layout() {
    font();
    let p = panel();
    let (label, section) = build(&p, false, false);
    p.update(0.0);
    // Text that wraps differently, a section hidden, then the panel resized.
    label.set_text("A much longer text that wraps over several lines in this narrow panel, much longer than before");
    p.update(0.0);
    section.set_style("display", "none");
    p.update(0.0);
    p.set_size(260.0, 400.0);
    p.update(0.0);
    p.set_size(300.0, 400.0);
    p.update(0.0);

    let fresh = panel();
    build(&fresh, true, true);
    fresh.update(0.0);
    assert_eq!(rects(&p), rects(&fresh));

    // Shown again: the subtree that was zeroed out gets its layout back.
    section.set_style("display", "");
    p.update(0.0);
    let fresh = panel();
    build(&fresh, true, false);
    fresh.update(0.0);
    assert_eq!(rects(&p), rects(&fresh));
}

#[test]
fn nothing_changed_keeps_the_layout() {
    font();
    let p = panel();
    build(&p, true, false);
    p.update(0.0);
    let before = rects(&p);
    p.request_layout();
    p.update(0.0);
    assert_eq!(rects(&p), before);
}

#[test]
fn inline_styles_reach_children_through_inheritance() {
    font();
    let p = panel();
    let parent = p.root().add(VisualElement::new()).el();
    let child = parent.add(Label::new("x")).el();
    let grandchild = child.add(VisualElement::new()).el();
    p.update(0.0);
    parent.set_style("color", "#ff0000");
    p.update(0.0);
    assert_eq!(grandchild.style().color, Color::rgba(1.0, 0.0, 0.0, 1.0));
    parent.set_style("font-size", "20px");
    p.update(0.0);
    assert_eq!(child.style().font_size, 20.0);
    // `inherit` on a property that is not inherited follows the parent too.
    child.set_style("width", "inherit");
    parent.set_style("width", "40px");
    p.update(0.0);
    assert_eq!(child.layout().w, 40.0);
    parent.set_style("width", "60px");
    p.update(0.0);
    assert_eq!(child.layout().w, 60.0);
}

#[test]
fn ancestor_classes_restyle_descendants() {
    font();
    let p = panel();
    p.root().add_style_sheet(StyleSheet::parse(
        ".hot .leaf { background-color: #00ff00; } #named > .leaf { border-left-width: 3px; }",
        "",
    ));
    let a = p.root().add(VisualElement::new()).el();
    let leaf = a.add(VisualElement::new()).el();
    leaf.add_class("leaf");
    p.update(0.0);
    assert_eq!(leaf.style().background.g, 0.0);
    a.add_class("hot");
    p.update(0.0);
    assert_eq!(leaf.style().background, Color::rgba(0.0, 1.0, 0.0, 1.0));
    a.remove_class("hot");
    p.update(0.0);
    assert_eq!(leaf.style().background.g, 0.0);
    a.set_name("named");
    p.update(0.0);
    assert_eq!(leaf.style().border_width[0], 3.0);
    a.set_name("other");
    p.update(0.0);
    assert_eq!(leaf.style().border_width[0], 0.0);
}

#[test]
fn hover_restyles_without_layout() {
    font();
    let p = panel();
    let b = p.root().add(Button::new("Hover me")).el();
    p.update(0.0);
    let passes = p.layout_passes();
    let r = b.world_bound();
    p.pointer_move(Vec2::new(r.x + 2.0, r.y + 2.0), 0);
    p.update(0.0);
    assert!(b.pseudo_states() & pseudo::HOVER != 0);
    assert_eq!(p.layout_passes(), passes, "a hover colour does not change the layout");
}

#[test]
fn scrolling_moves_content_without_layout() {
    font();
    let p = panel();
    let sv = p.root().add(ScrollView::new(ScrollMode::Vertical));
    sv.el().set_style("height", "100px");
    let mut items = Vec::new();
    for i in 0..30 {
        items.push(sv.add(Label::new(&format!("Item {i}"))).el());
    }
    p.update(0.0);
    let y0 = items[10].world_bound().y;
    let passes = p.layout_passes();
    sv.set_scroll_offset(Vec2::new(0.0, 50.0));
    p.update(0.0);
    assert_eq!(items[10].world_bound().y, y0 - 50.0);
    assert_eq!(p.layout_passes(), passes);
    // Picking follows the moved content (an item scrolled into the 100 px viewport).
    let item = items.iter().copied().find(|i| i.world_bound().y > 20.0).unwrap();
    let r = item.world_bound();
    let hit = p.pick(Vec2::new(r.x + 1.0, r.y + r.h * 0.5));
    assert_eq!(hit, Some(item), "{r:?}");
}

#[test]
fn transform_transitions_move_the_element() {
    font();
    let p = panel();
    let e = p.root().add(VisualElement::new()).el();
    e.set_inline_style("width: 10px; height: 10px; transition: translate 1s linear");
    p.update(0.0);
    let x0 = e.world_bound().x;
    e.set_style("translate", "100px 0");
    p.update(0.0);
    p.update(0.5);
    let x = e.world_bound().x - x0;
    assert!((x - 50.0).abs() < 1.0, "half way: {x}");
    p.update(0.6);
    assert_eq!(e.world_bound().x - x0, 100.0);
}

#[test]
fn text_scale_changes_measure_again() {
    font();
    let p = panel();
    let l = p.root().add(Label::new("Some text")).el();
    l.set_style("align-self", "flex-start");
    p.update(0.0);
    let w1 = l.layout().w;
    p.set_render_scale(2.0);
    p.update(0.0);
    let w2 = l.layout().w;
    let fresh = panel();
    fresh.set_render_scale(2.0);
    let f = fresh.root().add(Label::new("Some text")).el();
    f.set_style("align-self", "flex-start");
    fresh.update(0.0);
    assert_eq!(w2, f.layout().w);
    assert!(w1 > 0.0);
}

#[test]
fn shared_variables_survive_restyles() {
    font();
    let p = panel();
    p.root().add_style_sheet(StyleSheet::parse(".v { --accent: #0000ff; } .v .x { color: var(--accent); }", ""));
    let v = p.root().add(VisualElement::new()).el();
    v.add_class("v");
    let x = v.add(VisualElement::new()).el();
    x.add_class("x");
    p.update(0.0);
    assert_eq!(x.style().color, Color::rgba(0.0, 0.0, 1.0, 1.0));
    let vars = v.style().variables.clone().unwrap();
    v.set_style("width", "10px");
    p.update(0.0);
    assert!(Rc::ptr_eq(&vars, v.style().variables.as_ref().unwrap()));
    assert_eq!(x.style().color, Color::rgba(0.0, 0.0, 1.0, 1.0));
}
