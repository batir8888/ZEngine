//! Immediate-mode widgets (`imtk`) and forms (`form`) on headless toolkit panels.

use zengine_editor::form::{Form, FormWindow, editing, row_index};
use zengine_editor::gui;
use zengine_editor::imtk::{self, op, ui};
use zengine_math::{Vec2, Vec4};
use zengine_ui::uitk::{
    Button, ColorField, DropdownField, Element, Event, EventType, Foldout, Label, NumericField, Panel, TextField,
    Toggle, VisualElement,
};

fn panel() -> (Panel, Element) {
    let p = Panel::new(true);
    p.set_size(400.0, 600.0);
    let root = p.root();
    (p, root)
}

#[test]
fn passes_reuse_elements_and_report_edits_once() {
    let (_p, root) = panel();
    let mut v = false;
    let mut f = 1.5f32;
    let mut name = String::from("abc");
    let pass = |v: &mut bool, f: &mut f32, name: &mut String| {
        let mut r = (false, false, false, false);
        ui::pass(root, || {
            ui::text("Hello");
            r.0 = ui::checkbox("Enabled", v);
            r.1 = ui::drag_float("Speed", f, 0.0, 10.0);
            r.2 = ui::input_text("Name", name, 0);
            r.3 = ui::button("Go");
        });
        r
    };
    assert_eq!(pass(&mut v, &mut f, &mut name), (false, false, false, false));
    let count = zengine_ui::uitk::element_count(root);
    // Same calls: the same elements.
    pass(&mut v, &mut f, &mut name);
    assert_eq!(zengine_ui::uitk::element_count(root), count);
    let toggle = root.query("", "", "Toggle")[0].downcast::<Toggle>().unwrap();
    let num = root
        .query("", "", "FloatField")
        .first()
        .copied()
        .or_else(|| root.query("", "unity-base-field", "").into_iter().find(|e| e.is::<NumericField>()))
        .unwrap();
    let num = num.downcast::<NumericField>().unwrap();
    let text = root.query("", "", "TextField")[0].downcast::<TextField>().unwrap();
    let button = root.query("", "", "Button")[0].downcast::<Button>().unwrap();
    assert_eq!(num.value(), 1.5);
    assert_eq!(text.value(), "abc");
    // User edits (as the toolkit reports them), reported by the next pass only.
    toggle.set_value(true, true);
    num.set_value(42.0, true);
    text.set_value("xyz", true);
    let mut ev = Event::new(EventType::Click);
    ev.target = Some(button.el());
    button.el().send_event(&mut ev);
    assert_eq!(pass(&mut v, &mut f, &mut name), (true, true, true, true));
    assert!(v);
    assert_eq!(f, 10.0, "clamped to the range");
    assert_eq!(name, "xyz");
    assert_eq!(pass(&mut v, &mut f, &mut name), (false, false, false, false));
    // Values pushed from code show in the elements.
    f = 3.0;
    pass(&mut v, &mut f, &mut name);
    assert_eq!(num.value(), 3.0);
    // Fewer calls: the rest of the container is removed.
    ui::pass(root, || ui::text("Only"));
    assert_eq!(root.query("", "", "Label").iter().filter(|l| l.text() == "Only").count(), 1);
    assert!(root.query("", "", "Toggle").is_empty());
}

#[test]
fn lines_same_line_and_containers() {
    let (_p, root) = panel();
    ui::pass(root, || {
        ui::begin_field("Position");
        let mut x = 1.0;
        ui::drag_float("##x", &mut x, 0.0, 0.0);
        ui::text("next line");
        if ui::collapsing_header("Section", ui::DEFAULT_OPEN) {
            ui::text("inside");
        }
        if ui::tree_node_ex("Tree", ui::DEFAULT_OPEN) {
            ui::text("child");
            ui::tree_pop();
        }
        ui::begin_table("t", 2);
        ui::table_setup_column("A");
        ui::table_setup_column("B");
        ui::table_headers_row();
        ui::table_next_row();
        ui::table_next_column();
        ui::text("a1");
        ui::table_next_column();
        ui::text("b1");
        ui::end_table();
    });
    let lines = root.query("", "imtk-line", "");
    // begin_field + field share the first line.
    assert_eq!(lines[0].child_count(), 2);
    assert_eq!(lines[0].child_at(0).text(), "Position");
    let tree = root.query("", "imtk-tree", "")[0].downcast::<Foldout>().unwrap();
    assert!(tree.value());
    assert!(root.query("", "imtk-table__row", "").len() == 2);
    let cells = root.query("", "imtk-cell", "");
    assert_eq!(cells.len(), 4);
}

#[test]
fn combos_record_their_body_as_a_menu() {
    let (_p, root) = panel();
    let mut current = 0;
    let items = ["Low", "Medium", "High"];
    let run = |current: &mut i32| {
        ui::pass(root, || {
            if ui::begin_combo("Quality", items[*current as usize]) {
                for (i, it) in items.iter().enumerate() {
                    if ui::selectable(it, i as i32 == *current) {
                        *current = i as i32;
                    }
                }
                ui::end_combo();
            }
        })
    };
    run(&mut current);
    let field = root.query("", "imtk-combo", "")[0];
    assert_eq!(field.query("", "imtk-combo__text", "")[0].text(), "Low");
    // Picking "High" in the menu (what the menu item's action does).
    field.set_user_value("pick", 2);
    field.set_user_value("changed", true);
    run(&mut current);
    assert_eq!(current, 2);
    run(&mut current);
    assert_eq!(field.query("", "imtk-combo__text", "")[0].text(), "High");
    // Combo via GuiOp Popup.
    let mut sel = 1;
    ui::pass(root, || {
        ui::combo("Mode", &mut sel, &["A", "B"]);
    });
    let d = root.query("", "", "DropdownField")[0].downcast::<DropdownField>().unwrap();
    assert_eq!(d.index(), 1);
}

#[test]
fn guiop_backend_calls() {
    let (_p, root) = panel();
    imtk::begin(root, false);
    let mut out = [0.0f32; 4];
    assert_eq!(imtk::call(op::LABEL, "Title", false, None, &[], &mut []), 0);
    imtk::call(op::BEGIN_HORIZONTAL, "", false, None, &[], &mut []);
    imtk::call(op::TOGGLE, "On", false, None, &[1.0], &mut out);
    assert_eq!(out[0], 1.0);
    imtk::call(op::END_HORIZONTAL, "", false, None, &[], &mut []);
    imtk::call(op::COLOR, "Tint", false, None, &[1.0, 0.5, 0.25, 1.0], &mut out);
    assert_eq!(out, [1.0, 0.5, 0.25, 1.0]);
    let open = imtk::call(op::FOLDOUT, "More", false, None, &[1.0], &mut []);
    assert_eq!(open, 1);
    imtk::call(op::HELP_BOX, "", false, Some("Careful"), &[2.0], &mut []);
    imtk::call(op::TOOLBAR, "", false, Some("One\nTwo"), &[1.0], &mut out);
    assert_eq!(out[0], 1.0);
    imtk::end();
    assert_eq!(root.query("", "sg-row", "").len(), 1);
    assert_eq!(root.query("", "", "ColorField")[0].downcast::<ColorField>().unwrap().value().g, 0.5);
    let toolbar = root.query("", "sg-toolbar", "")[0];
    assert!(toolbar.child_at(1).has_class("sg-toolbar__on"));
    assert_eq!(imtk::split_lines("a\nb\n"), vec!["a", "b", ""]);
}

#[test]
fn mask_field_and_drawing_items() {
    let (_p, root) = panel();
    let mut mask = 0b101;
    let names: Vec<String> = ["Default", "", "Water"].iter().map(|s| s.to_string()).collect();
    ui::pass(root, || {
        ui::mask_field("Layers", &mut mask, &names, "Mixed");
        let clicked = ui::draw("canvas", Vec2::new(100.0, 50.0), |d| {
            d.rect(Vec2::new(0.0, 0.0), Vec2::new(10.0, 10.0), gui::WHITE, 0.0, true, 1.0);
        });
        assert!(!clicked);
        ui::text_colored(Vec4::new(1.0, 0.0, 0.0, 1.0), "red");
    });
    let f = root.query("", "imtk-mask", "")[0];
    f.set_user_value("mask", 1);
    f.set_user_value("changed", true);
    ui::pass(root, || {
        assert!(ui::mask_field("Layers", &mut mask, &names, "Default"));
    });
    assert_eq!(mask, 1);
}

// ------------------------------------------------------------------ forms

#[derive(Default)]
struct Ctx {
    flag: bool,
    speed: f32,
    count: i32,
    name: String,
    choice: i32,
    items: Vec<String>,
    clicks: i32,
    color: [f32; 4],
    show_extra: bool,
}

#[test]
fn form_fields_follow_the_context_and_write_edits_back() {
    let (_p, root) = panel();
    let mut ctx = Ctx { speed: 2.5, name: "n".into(), color: [1.0, 0.0, 0.0, 1.0], ..Default::default() };
    let mut f: Form<Ctx> = Form::new(root);
    f.begin_section("General", true);
    let t = f.bool_at("Flag", |c: &mut Ctx| &mut c.flag);
    let s = f.float_at("Speed", |c: &mut Ctx| &mut c.speed, 0.0, 5.0);
    let n = f.int_at("Count", |c: &mut Ctx| &mut c.count, 0, 10);
    let name = f.text_at("Name", |c: &mut Ctx| &mut c.name, true);
    let choice = f.choice_at("Choice", vec!["A".into(), "B".into()], |c: &mut Ctx| &mut c.choice);
    let col = f.color_at("Color", |c: &mut Ctx| &mut c.color, true);
    f.end();
    let b = f.btn("Click", |c: &mut Ctx| c.clicks += 1, "");
    let extra = f.note("extra");
    f.show_if(extra, |c: &mut Ctx| c.show_extra);
    let label = f.dyn_text(|c: &mut Ctx| format!("count={}", c.count), "");
    f.sync(&mut ctx);
    assert!(!t.value());
    assert_eq!(s.value(), 2.5);
    assert_eq!(name.value(), "n");
    assert_eq!(choice.index(), 0);
    assert_eq!(col.value().r, 1.0);
    assert!(!extra.style().display_none, "style resolves later; the inline style is set");
    assert!(extra.inline_style_text().contains("none"));
    assert_eq!(label.text(), "count=0");
    // Edits are queued and applied with the context.
    t.set_value(true, true);
    s.set_value(9.0, true);
    n.set_value(3.4, true);
    name.set_value("renamed", true);
    choice.set_index(1, true);
    let mut ev = Event::new(EventType::Click);
    ev.target = Some(b.el());
    b.el().send_event(&mut ev);
    assert!(!ctx.flag, "nothing changes before apply");
    f.apply(&mut ctx);
    assert!(ctx.flag);
    assert_eq!(ctx.speed, 5.0, "clamped");
    assert_eq!(ctx.count, 3, "rounded");
    assert_eq!(ctx.name, "renamed");
    assert_eq!(ctx.choice, 1);
    assert_eq!(ctx.clicks, 1);
    // Context changes show at the next sync.
    ctx.count = 7;
    ctx.show_extra = true;
    f.sync(&mut ctx);
    assert_eq!(n.value(), 7.0);
    assert_eq!(label.text(), "count=7");
    assert!(!extra.inline_style_text().contains("none"));
    assert!(!editing(t.el()));
}

#[test]
fn rebuilding_blocks_and_lists() {
    let (_p, root) = panel();
    let mut ctx = Ctx { items: vec!["a".into(), "b".into()], ..Default::default() };
    let mut f: Form<Ctx> = Form::new(root);
    let block = f.rebuilding(
        |c: &mut Ctx| c.items.join(","),
        |b, c| {
            for it in &c.items {
                b.text(it, "item");
            }
        },
        "",
    );
    let list = f.list(
        |c: &mut Ctx| c.items.len() as i32,
        || Label::new("").upcast(),
        |c: &mut Ctx, row, i| row.set_text(&c.items[i as usize].to_uppercase()),
        "ed-list",
    );
    f.sync(&mut ctx);
    assert_eq!(block.child_count(), 2);
    ctx.items.push("c".into());
    f.sync(&mut ctx);
    assert_eq!(block.child_count(), 3);
    assert_eq!(block.child_at(2).text(), "c");
    assert_eq!(list.item_count(), 3);
    // The list binds rows when it lays them out; the form fills them with the context.
    let p = root.panel().unwrap();
    p.update(0.016);
    f.apply(&mut ctx);
    let rows: Vec<Element> =
        list.el().query("", "unity-label", "").into_iter().filter(|r| row_index(*r) >= 0).collect();
    assert!(!rows.is_empty());
    for r in &rows {
        assert_eq!(r.text(), ctx.items[row_index(*r) as usize].to_uppercase());
    }
}

#[test]
fn form_window_builds_once_and_draws() {
    gui::reset();
    let mut w: FormWindow<Ctx> = FormWindow::default();
    let mut ctx = Ctx::default();
    let mut builds = 0;
    for _ in 0..3 {
        gui::new_frame(1.0 / 60.0, Vec2::new(800.0, 600.0));
        gui::set_next_window_pos(Vec2::new(0.0, 0.0));
        gui::set_next_window_size(Vec2::new(300.0, 200.0));
        gui::begin("W", 0);
        w.draw(
            &mut ctx,
            "Test Window",
            |f, _| {
                builds += 1;
                f.bool_at("Flag", |c: &mut Ctx| &mut c.flag);
                f.imgui(|c: &mut Ctx| {
                    ui::text(&format!("clicks {}", c.clicks));
                });
            },
            None,
            0.0,
            0.0,
        );
        gui::end();
        ctx.clicks += 1;
    }
    assert_eq!(builds, 1);
    let host = w.host().unwrap();
    assert!(host.root().has_class("ed-window"));
    let labels: Vec<String> = host.root().query("", "", "Label").iter().map(|l| l.text()).collect();
    assert!(labels.iter().any(|t| t == "clicks 2"), "{labels:?}");
    assert!(!gui::draw_data().vertices.is_empty());
    let _ = VisualElement::new();
}
