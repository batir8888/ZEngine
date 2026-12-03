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
    let items: Vec<_> = (0..30).map(|i| sv.add(Label::new(&format!("Item {i}"))).el()).collect();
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

#[test]
fn text_that_measures_the_same_keeps_the_layout() {
    font();
    let p = panel();
    let column = p.root().add(VisualElement::new()).el();
    let stretched = column.add(Label::new("Frame 1")).el();
    let fitted = column.add(Label::new("1")).el();
    fitted.set_style("align-self", "flex-start");
    p.update(0.0);
    let (passes, width) = (p.layout_passes(), fitted.layout().w);
    // Another text of the same height in a stretched label: only the picture changes.
    stretched.set_text("Frame 2");
    p.update(0.0);
    assert_eq!(p.layout_passes(), passes);
    assert!(p.needs_repaint());
    // A wider text in a label as wide as its text.
    fitted.set_text("1000000");
    p.update(0.0);
    assert_eq!(p.layout_passes(), passes + 1);
    assert!(fitted.layout().w > width);
}

#[test]
fn letter_spacing_is_measured() {
    font();
    let p = panel();
    let plain = p.root().add(Label::new("SPACED")).el();
    let spaced = p.root().add(Label::new("SPACED")).el();
    for l in [plain, spaced] {
        l.set_style("align-self", "flex-start");
        l.set_style("white-space", "normal");
    }
    spaced.set_style("letter-spacing", "4px");
    p.update(0.0);
    assert_eq!(spaced.layout().h, plain.layout().h, "one line");
    assert!((spaced.layout().w - plain.layout().w - 24.0).abs() <= 1.0);
}

#[test]
fn only_a_focused_text_field_repaints_by_itself() {
    font();
    let p = panel();
    let field = p.root().add(TextField::new("Name")).el();
    p.update(0.0);
    let mut dl = DrawList::default();
    p.paint(&mut dl);
    p.update(1.0);
    assert!(!p.needs_repaint(), "an idle panel stays as painted");
    let input = field.q("", "unity-text-input", "").unwrap();
    assert!(input.focus());
    p.update(0.0);
    p.paint(&mut dl);
    p.update(0.3);
    assert!(p.needs_repaint(), "the caret blinks");
    input.blur();
    p.update(0.0);
    p.paint(&mut dl);
    p.update(1.0);
    assert!(!p.needs_repaint());
}

#[test]
fn removing_a_subtree_forgets_what_was_inside() {
    font();
    for destroy in [false, true] {
        let p = panel();
        let section = p.root().add(VisualElement::new()).el();
        let button = section.add(VisualElement::new()).el().add(Button::new("Deep")).el();
        let after = p.root().add(Label::new("after")).el();
        section.set_style("height", "50px");
        p.update(0.0);
        let runs = Rc::new(std::cell::Cell::new(0));
        let r = runs.clone();
        button.schedule(move || r.set(r.get() + 1), 0, 10);
        assert!(button.focus());
        let at = button.world_bound();
        p.pointer_move(Vec2::new(at.x + 1.0, at.y + 1.0), 0);
        p.update(0.02);
        let before = runs.get();
        assert!(before > 0 && p.focused() == Some(button) && p.hovered() == Some(button));
        let kept = if destroy {
            section.remove();
            None
        } else {
            section.remove_from_hierarchy()
        };
        assert_eq!((p.focused(), p.hovered()), (None, None));
        p.update(0.1);
        assert_eq!(runs.get(), before);
        assert_eq!(after.layout().y, 0.0, "the siblings move up");
        drop(kept);
    }
}

#[test]
fn rounded_borders_are_anti_aliased_and_square_ones_are_not() {
    let colors = [Color::rgba(1.0, 1.0, 1.0, 1.0); 4];
    let bounds = Rect::new(10.0, 10.0, 40.0, 20.0);
    let paint = |radius: f32, widths: [f32; 4]| {
        let mut dl = DrawList::default();
        Painter::new(&mut dl).border(bounds, &widths, &colors, Some(&[radius; 4]));
        dl
    };
    let square = paint(0.0, [1.0; 4]);
    assert!(square.vertices.iter().all(|v| v.a == 1.0));
    let rounded = paint(6.0, [1.0; 4]);
    // Half a pixel of fade on each side of the line.
    assert!(rounded.vertices.iter().any(|v| v.a == 0.0));
    let x0 = rounded.vertices.iter().map(|v| v.x).fold(f32::MAX, f32::min);
    assert_eq!(x0, 9.5);
    assert!(rounded.vertices.iter().filter(|v| v.x == 10.5).all(|v| v.a == 1.0));
    // A side without a border stays invisible.
    let top = paint(6.0, [0.0, 2.0, 0.0, 0.0]);
    assert!(top.vertices.iter().filter(|v| v.y > 25.0).all(|v| v.a == 0.0));
}

/// Every item stops at its limit: the flex factors left are zero, though their float sum may not be.
#[test]
fn items_that_all_hit_their_limits_keep_them() {
    let p = panel();
    let row = p.root().add(VisualElement::new()).el();
    let (a, b) = (row.add(VisualElement::new()).el(), row.add(VisualElement::new()).el());
    for i in 0..400 {
        let x = i as f32 * 0.037;
        // Both shrink down to their minimum: the row is narrower than the two together.
        row.set_inline_style(&format!("flex-direction: row; width: {}px; height: 10px", 45.0 + x));
        a.set_inline_style("width: 120px; min-width: 40px");
        b.set_inline_style(&format!("width: {}px; min-width: 20px", 45.0 + x));
        p.update(0.0);
        assert_eq!((a.layout().w, b.layout().w), (40.0, 20.0), "shrink, step {i}");
        // Both grow up to their maximum: the row is wider than the two together.
        row.set_inline_style("flex-direction: row; width: 280px; height: 10px");
        a.set_inline_style(&format!("flex-grow: {}; max-width: 30px", 0.6 + x * 0.1));
        b.set_inline_style(&format!("flex-grow: {}; max-width: 50px", 0.7 + x * 0.03));
        p.update(0.0);
        assert_eq!((a.layout().w, b.layout().w), (30.0, 50.0), "grow, step {i}");
    }
}

/// Layout rects and world bounds of every element of both trees.
fn geometry(p: &Panel) -> Vec<(Rect, Rect)> {
    let mut out = Vec::new();
    p.root().visit(&mut |e| out.push((e.layout(), e.world_bound())));
    out
}

/// A tree whose sizes do not divide evenly, so the rounding of a subtree depends on where it starts.
fn random_tree(parent: Element, next: &mut impl FnMut(usize) -> usize, depth: usize) {
    for _ in 0..2 + next(3) {
        match next(if depth < 3 { 6 } else { 3 }) {
            0 => {
                let l = parent.add(Label::new("item")).el();
                if next(2) == 0 {
                    l.set_style("align-self", "flex-start");
                }
            }
            1 => {
                parent.add(TextField::new("Name"));
            }
            2 => {
                let b = parent.add(Button::new("B")).el();
                b.set_style("flex-grow", "1");
            }
            _ => {
                let c = parent.add(VisualElement::new()).el();
                if next(2) == 0 {
                    c.set_style("flex-direction", "row");
                }
                match next(6) {
                    0 => c.set_style("padding", "1.3px"),
                    1 => c.set_style("width", "73.7%"),
                    2 => c.set_style("flex-grow", "1"),
                    3 => c.set_style("align-items", "center"),
                    4 => c.set_style("justify-content", "space-around"),
                    _ => {}
                }
                random_tree(c, next, depth + 1);
            }
        }
    }
}

#[test]
fn random_edits_match_a_full_layout() {
    font();
    for seed in 0..40u64 {
        let mut state = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
        let mut next = move |n: usize| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state % n as u64) as usize
        };
        let p = panel();
        let sv = p.root().add(ScrollView::new(ScrollMode::Vertical));
        sv.el().set_style("flex-grow", "1");
        random_tree(sv.content_container(), &mut next, 0);
        random_tree(p.root(), &mut next, 1);
        p.update(0.0);
        let mut log = Vec::new();
        for step in 0..60 {
            let mut all = Vec::new();
            sv.content_container().visit(&mut |e| all.push(e));
            let e = all[next(all.len())];
            let own = e != sv.content_container();
            let plain = e.type_name() == "VisualElement";
            let op = next(18);
            log.push(format!("{op} {} {e:?}", e.type_name()));
            match op {
                0 if e.type_name() == "Label" => e.set_text(&"w".repeat(next(60))),
                1 if e.type_name() == "Label" => e.set_text(&format!("item {}", next(10))),
                2 if own => e.set_style("display", if next(2) == 0 { "none" } else { "" }),
                3 if own => e.set_style("height", ["", "7.5px", "20.25px", "33%"][next(4)]),
                4 if own => e.set_style("margin-top", ["", "0.4px", "3px", "2.5px"][next(4)]),
                5 if plain => random_tree(e, &mut next, 3),
                6 if own && next(2) == 0 => e.remove(),
                7 if own => e.bring_to_front(),
                8 => p.set_size(250.0 + next(1000) as f32 * 0.1, 300.0 + next(1000) as f32 * 0.1),
                9 => sv.set_scroll_offset(Vec2::new(0.0, next(400) as f32 * 0.5)),
                10 if own => e.set_style("translate", ["", "3px 1.5px", "10% 0"][next(3)]),
                13 if own => {
                    let v = ["", "absolute"][next(2)];
                    e.set_style("position", v);
                    e.set_style("left", ["", "2.5px", "10%"][next(3)]);
                    e.set_style("right", ["", "1.2px"][next(2)]);
                    e.set_style("bottom", ["", "0.7px"][next(2)]);
                }
                14 if plain => e.set_style("flex-wrap", ["", "wrap", "wrap-reverse"][next(3)]),
                15 if plain => e.set_style("flex-direction", ["", "row", "row-reverse", "column-reverse"][next(4)]),
                16 if own => {
                    e.set_style("min-width", ["", "20.5px", "40%"][next(3)]);
                    e.set_style("max-height", ["", "13.3px", "50%"][next(3)]);
                }
                17 if own => e.set_style("flex-grow", ["", "0", "0.5", "2"][next(4)]),
                11 if own => e.set_style("align-items", ["", "center", "flex-end"][next(3)]),
                12 if e.type_name() == "TextInput" => e.set_text(&"m".repeat(next(30))),
                _ => e.toggle_class("unity-button"),
            }
            p.update(0.0);
            // Two more updates settle what geometry callbacks (scroll bars) asked for.
            p.update(0.0);
            let incremental = geometry(&p);
            p.mark_all_dirty();
            p.update(0.0);
            p.update(0.0);
            let full = geometry(&p);
            assert_eq!(incremental, full, "seed {seed} step {step}: {:?}", &log[log.len().saturating_sub(5)..]);
        }
    }
}

#[test]
fn single_pass_measure_text_matches_layout_text() {
    font();
    let cases = [
        ("", 0.0, false, 0.0),
        ("Hello", 0.0, false, 0.0),
        ("AVATAR To Wa Yo", 0.0, false, 0.0),
        ("AVATAR To Wa Yo", 0.0, false, 2.5),
        ("Line 1\nLine 2\n", 0.0, false, 0.0),
        ("The quick brown fox jumps over the lazy dog", 80.0, true, 0.0),
        ("The quick brown fox jumps over the lazy dog", 80.0, true, 1.5),
        ("Supercalifragilisticexpialidocious word", 60.0, true, 0.0),
        ("Привет мир, проверка кириллицы и переноса строк", 90.0, true, 0.0),
        ("a  b   c\nd e f g h i j", 40.0, true, 0.0),
    ];
    for (text, max_w, wrap, ls) in cases {
        for scale in [1.0, 1.5, 2.0] {
            let m = measure_text(text, "", 14.0, scale, max_w, wrap, ls);
            let l = layout_text(text, "", 14.0, scale, max_w, wrap, TextAnchor::UpperLeft, max_w, ls);
            assert_eq!(
                (m.x, m.y),
                (l.width.ceil(), l.height),
                "mismatch for {text:?} (max_w={max_w}, wrap={wrap}, ls={ls}, scale={scale})"
            );
        }
    }
}

#[test]
fn non_convex_fill_and_rotated_image_have_anti_aliasing_fringe() {
    // Non-convex L-shape: ear-clipped interior plus transparent AA fringe.
    let mut dl = DrawList::default();
    {
        let mut p = Painter::new(&mut dl);
        p.begin_path();
        p.move_to(Vec2::new(10.0, 10.0));
        p.line_to(Vec2::new(60.0, 10.0));
        p.line_to(Vec2::new(60.0, 30.0));
        p.line_to(Vec2::new(30.0, 30.0));
        p.line_to(Vec2::new(30.0, 80.0));
        p.line_to(Vec2::new(10.0, 80.0));
        p.close_path();
        p.fill(Color::rgba(1.0, 0.5, 0.2, 1.0));
    }
    assert_eq!(dl.vertices.len(), 12, "6 interior + 6 fringe vertices");
    let solid = dl.vertices.iter().filter(|v| v.a == 1.0).count();
    let clear = dl.vertices.iter().filter(|v| v.a == 0.0).count();
    assert_eq!((solid, clear), (6, 6));
    assert!(dl.indices.len() >= (4 + 12) * 3, "4 interior + 12 fringe triangles");
    for tri in dl.indices.as_chunks::<3>().0 {
        let (a, b, c) = (dl.vertices[tri[0] as usize], dl.vertices[tri[1] as usize], dl.vertices[tri[2] as usize]);
        let area = (b.x - a.x) * (c.y - a.y) - (b.y - a.y) * (c.x - a.x);
        assert!(area > -1e-4, "triangle must not flip winding: {area}");
    }

    // Razor-thin concave notch: falls back to zero-inset + outward fringe without inverting triangles.
    dl.clear();
    {
        let mut p = Painter::new(&mut dl);
        p.begin_path();
        p.move_to(Vec2::new(0.0, 0.0));
        p.line_to(Vec2::new(40.0, 0.0));
        p.line_to(Vec2::new(40.0, 1.0));
        p.line_to(Vec2::new(1.0, 1.0));
        p.line_to(Vec2::new(1.0, 40.0));
        p.line_to(Vec2::new(0.0, 40.0));
        p.close_path();
        p.fill(Color::rgba(0.2, 0.8, 0.4, 1.0));
    }
    assert_eq!(dl.vertices.iter().filter(|v| v.a == 0.0).count(), 6);
    for tri in dl.indices.as_chunks::<3>().0 {
        let (a, b, c) = (dl.vertices[tri[0] as usize], dl.vertices[tri[1] as usize], dl.vertices[tri[2] as usize]);
        let area = (b.x - a.x) * (c.y - a.y) - (b.y - a.y) * (c.x - a.x);
        assert!(area >= -1e-4, "thin concave polygon must not flip triangles: {area}");
    }

    // Axis-aligned image stays a crisp 4-vertex quad; rotated image gets an 8-vertex AA fringe with clamped UVs.
    let uv = Rect::new(0.25, 0.5, 0.5, 0.25);
    dl.clear();
    {
        let mut p = Painter::new(&mut dl);
        p.image(Rect::new(0.0, 0.0, 40.0, 20.0), None, uv, Color::rgba(1.0, 1.0, 1.0, 1.0));
    }
    assert_eq!(dl.vertices.len(), 4);

    dl.clear();
    {
        let mut p = Painter::new(&mut dl);
        p.transform = Affine::translate(50.0, 50.0) * Affine::rotate(30.0);
        p.image(Rect::new(0.0, 0.0, 40.0, 20.0), None, uv, Color::rgba(1.0, 1.0, 1.0, 1.0));
    }
    assert_eq!(dl.vertices.len(), 8, "4 solid + 4 AA fringe vertices");
    assert_eq!(dl.vertices.iter().filter(|v| v.a == 1.0).count(), 4);
    assert_eq!(dl.vertices.iter().filter(|v| v.a == 0.0).count(), 4);
    for v in &dl.vertices {
        assert!(v.u >= uv.x - 1e-6 && v.u <= uv.x + uv.w + 1e-6, "u out of sub-rect: {}", v.u);
        assert!(v.v >= uv.y - 1e-6 && v.v <= uv.y + uv.h + 1e-6, "v out of sub-rect: {}", v.v);
    }
}
