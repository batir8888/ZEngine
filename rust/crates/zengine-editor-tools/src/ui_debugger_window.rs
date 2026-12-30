//! The UI Toolkit Debugger (C++ `UIDebuggerWindow.cpp`, FR-UIS-04), built with UI Toolkit: the live panels, the
//! element tree, picking elements in other windows (`host::set_pick_mode` / `host::set_on_pick`), layout and box
//! model, classes and pseudo states, the inline style (editable), matched USS rules and the computed style of the
//! selected element, outlined in its panel with `host::set_highlight`.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::{Rc, Weak};

use zengine_math::{Color, Vec2};
use zengine_ui::uitk::{
    self, Button, DropdownField, Element, EventType, Foldout, Label, Length, ListView, Painter, PanelInner, Rect,
    ScrollMode, ScrollView, StyleSheet, TextAnchor, TextField, Unit, VisualElement, pseudo,
};

use zengine_editor_core::app::EditorApp;
use zengine_editor_core::gui;
use zengine_editor_core::host::{self, UiHost};

const DEBUGGER_USS: &str = r#"
.dbg-toolbar { flex-direction: row; align-items: center; padding: 3px; border-bottom-width: 1px; border-color: var(--line); flex-shrink: 0; }
.dbg-toolbar .unity-dropdown-field { flex-grow: 1; }
.dbg-toolbar .unity-dropdown-field .unity-base-field__label { width: 48px; min-width: 48px; }
.dbg-pick--on { background-color: var(--accent); }
.dbg-split { flex-direction: row; flex-grow: 1; }
.dbg-tree { width: 44%; min-width: 160px; border-right-width: 1px; border-color: var(--line); }
.dbg-tree .unity-list-view { flex-grow: 1; }
.dbg-row { flex-direction: row; align-items: center; height: 20px; }
.dbg-arrow { width: 14px; height: 14px; color: var(--text-label); flex-shrink: 0; }
.dbg-row__label { padding: 0; white-space: nowrap; }
.dbg-details { flex-grow: 1; }
.dbg-details__content { padding: 4px 6px; }
.dbg-title { -unity-font-style: bold; font-size: 105%; padding: 2px 0 4px 0; }
.dbg-line { padding: 0 0 0 2px; white-space: nowrap; }
.dbg-dim { color: var(--text-muted); }
.dbg-rule { margin: 2px 0 6px 0; padding: 3px 5px; background-color: var(--bg-header); border-radius: 3px; }
.dbg-rule__selector { -unity-font-style: bold; color: var(--accent-strong); padding: 0; }
.dbg-boxmodel { height: 150px; margin: 4px 0; }
"#;

#[derive(Clone, Copy, Debug)]
struct Row {
    handle: u32,
    depth: i32,
    has_children: bool,
}

/// The debugger's state, shared with the toolkit callbacks (C++ `g_dbg`).
#[derive(Default)]
pub struct DebuggerState {
    target: Option<Weak<PanelInner>>,
    /// Handle of the selected element (0: none).
    pub selected: u32,
    expanded: HashSet<u32>,
    rows: Vec<Row>,
    version: u64,
    rows_dirty: bool,
    last_details: f64,
    details_for: u32,
    folds: HashMap<String, bool>,
    panels: Vec<Weak<PanelInner>>,
}

impl DebuggerState {
    fn target(&self) -> Option<Rc<PanelInner>> {
        self.target.as_ref().and_then(Weak::upgrade)
    }
}

pub use zengine_editor_core::panels::ui_debugger_window::State;

pub fn dbg_state(s: &mut State) -> Rc<RefCell<DebuggerState>> {
    s.inner
        .get_or_insert_with(|| Box::new(Rc::new(RefCell::new(DebuggerState::default()))))
        .downcast_ref::<Rc<RefCell<DebuggerState>>>()
        .expect("DebuggerState")
        .clone()
}

/// `%g` of a value rounded to two decimals.
fn num(v: f32) -> String {
    let r = ((v * 100.0).round() / 100.0) as f64;
    if r == 0.0 {
        return "0".into();
    }
    let s = format!("{r:.6}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

fn len(l: &Length) -> String {
    match l.unit {
        Unit::Px => format!("{}px", num(l.v)),
        Unit::Percent => format!("{}%", num(l.v)),
        Unit::Auto => "auto".into(),
        Unit::None => "none".into(),
        Unit::Undefined => "-".into(),
    }
}

fn col(c: &Color) -> String {
    format!(
        "rgba({}, {}, {}, {:.2})",
        (c.r * 255.0).round() as i32,
        (c.g * 255.0).round() as i32,
        (c.b * 255.0).round() as i32,
        c.a
    )
}

/// "Type #name .class .class".
pub fn describe(e: Element) -> String {
    let mut s = e.type_name().to_string();
    let n = e.name();
    if !n.is_empty() {
        s += &format!(" #{n}");
    }
    s.extend(e.classes().iter().map(|c| format!(" .{c}")));
    s
}

fn flatten(d: &DebuggerState, e: Element, depth: i32, out: &mut Vec<Row>) {
    out.push(Row { handle: e.handle(), depth, has_children: e.child_count() > 0 });
    if !d.expanded.contains(&e.handle()) {
        return;
    }
    for c in e.children() {
        flatten(d, c, depth + 1, out);
    }
}

fn build_debugger(dbg: &Rc<RefCell<DebuggerState>>) -> UiHost {
    let host = UiHost::new("UI Toolkit Debugger");
    host.panel().add_theme_sheet(StyleSheet::parse(DEBUGGER_USS, "builtin:debugger.uss"));
    let root = host.root();
    let bar = root.add(VisualElement::new());
    bar.add_class("dbg-toolbar");
    let panels = bar.add(DropdownField::new("Panel", Vec::new(), -1));
    panels.set_name("panels");
    let pick = bar.add(Button::new("Pick Element"));
    pick.set_name("pick");
    pick.set_tooltip("Click an element in any UI Toolkit window");
    let split = root.add(VisualElement::new());
    split.add_class("dbg-split");
    let tree_box = split.add(VisualElement::new());
    tree_box.add_class("dbg-tree");
    let tree = tree_box.add(ListView::new());
    tree.set_name("tree");
    tree.set_fixed_item_height(20.0);
    let details = split.add(ScrollView::new(ScrollMode::Vertical));
    details.set_name("details");
    details.add_class("dbg-details");
    details.content().add_class("dbg-details__content");

    let d = dbg.clone();
    panels.register_callback(EventType::Change, move |_| {
        let i = panels.index();
        let mut d = d.borrow_mut();
        if let Some(p) = usize::try_from(i).ok().and_then(|i| d.panels.get(i)).and_then(Weak::upgrade) {
            d.target = Some(Rc::downgrade(&p));
            d.selected = 0;
            d.expanded = HashSet::from([p.root().handle()]);
            d.rows_dirty = true;
        }
    });
    pick.set_clicked(move || {
        host::set_pick_mode(!host::pick_mode());
        pick.enable_class("dbg-pick--on", host::pick_mode());
    });
    let d = dbg.clone();
    host::set_on_pick(Some(Rc::new(move |p: &Rc<PanelInner>, e: Element| {
        if pick.is_alive() {
            pick.remove_class("dbg-pick--on");
        }
        let mut d = d.borrow_mut();
        d.target = Some(Rc::downgrade(p));
        d.selected = e.handle();
        let mut a = e.parent();
        while let Some(x) = a {
            d.expanded.insert(x.handle());
            a = x.parent();
        }
        d.rows_dirty = true;
        d.details_for = 0;
    })));
    tree.set_make_item(|| {
        let row = VisualElement::new();
        row.add_class("dbg-row");
        row.add(VisualElement::new()).add_class("dbg-arrow");
        row.add(Label::new("")).add_class("dbg-row__label");
        row.upcast()
    });
    let d = dbg.clone();
    tree.set_bind_item(move |row, i| {
        let d = d.borrow();
        let Some(r) = usize::try_from(i).ok().and_then(|i| d.rows.get(i)).copied() else { return };
        let e = Element::from_handle(r.handle);
        row.set_user_value("handle", r.handle);
        row.set_style("padding-left", &format!("{}px", 4 + r.depth * 12));
        let arrow = row.child_at(0);
        let (open, kids) = (d.expanded.contains(&r.handle), r.has_children);
        arrow.set_generate_visual_content(move |p: &mut Painter, rc: Rect| {
            if !kids {
                return;
            }
            let c = arrow.style().color;
            let (cx, cy, s) = (rc.w * 0.5, rc.h * 0.5, 3.5);
            let pts = if open {
                [Vec2::new(cx - s, cy - s * 0.5), Vec2::new(cx + s, cy - s * 0.5), Vec2::new(cx, cy + s * 0.7)]
            } else {
                [Vec2::new(cx - s * 0.5, cy - s), Vec2::new(cx + s * 0.7, cy), Vec2::new(cx - s * 0.5, cy + s)]
            };
            p.triangles(&pts, &[0, 1, 2], c);
        });
        arrow.mark_dirty_repaint();
        row.child_at(1).set_text(&e.map_or_else(|| "(destroyed)".to_string(), describe));
    });
    let d = dbg.clone();
    tree.set_on_selection_changed(move |sel| {
        let mut d = d.borrow_mut();
        let Some(r) = sel.first().and_then(|&i| usize::try_from(i).ok()).and_then(|i| d.rows.get(i)).copied() else {
            return;
        };
        d.selected = r.handle;
        d.details_for = 0;
    });
    let d = dbg.clone();
    tree.register_trickle_callback(EventType::PointerDown, move |e| {
        // A press on the arrow expands / collapses the row.
        let mut a = e.target;
        while let Some(x) = a {
            if !x.has_class("dbg-row") {
                a = x.parent();
                continue;
            }
            let h = x.user_value("handle").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
            let ab = x.child_at(0).world_bound();
            if h != 0 && e.position.x >= ab.x - 2.0 && e.position.x <= ab.right() + 2.0 {
                let mut d = d.borrow_mut();
                if !d.expanded.remove(&h) {
                    d.expanded.insert(h);
                }
                d.rows_dirty = true;
            }
            break;
        }
    });
    host
}

/// Rebuilds the details of the selected element.
fn build_details(dbg: &Rc<RefCell<DebuggerState>>, details: Element, sel: Option<Element>, has_target: bool) {
    details.clear();
    let line = |parent: Element, t: &str, dim: bool| {
        let l = parent.add(Label::new(t));
        l.add_class("dbg-line");
        if dim {
            l.add_class("dbg-dim");
        }
    };
    let section = |title: &str| -> Element {
        let f = details.add(Foldout::new(title));
        let open = dbg.borrow().folds.get(title).copied().unwrap_or(true);
        f.set_value(open, false);
        let (d, t) = (dbg.clone(), title.to_string());
        f.register_callback(EventType::Change, move |e| {
            if e.target == Some(f.el()) {
                d.borrow_mut().folds.insert(t.clone(), f.value());
            }
        });
        f.el()
    };
    let Some(sel) = sel else {
        let msg = if has_target {
            "Select an element in the tree, or use Pick Element."
        } else {
            "No UI Toolkit panels are open."
        };
        line(details, msg, true);
        return;
    };
    details.add(Label::new(&describe(sel))).add_class("dbg-title");
    let s = sel.style();
    let (l, wb, cr) = (sel.layout(), sel.world_bound(), sel.content_rect());
    let lay = section("Layout");
    line(lay, &format!("layout: x {}, y {}, {} x {}", num(l.x), num(l.y), num(l.w), num(l.h)), false);
    line(lay, &format!("world: x {}, y {}, {} x {}", num(wb.x), num(wb.y), num(wb.w), num(wb.h)), false);
    line(lay, &format!("content: {} x {}", num(cr.w), num(cr.h)), false);
    // Box model: margin, border, padding, content.
    let bm = lay.add(VisualElement::new());
    bm.add_class("dbg-boxmodel");
    let m: [f32; 4] = std::array::from_fn(|i| s.margin[i].resolve(l.w));
    let b: [f32; 4] = s.border_width;
    let pd: [f32; 4] = std::array::from_fn(|i| s.padding[i].resolve(l.w));
    let size = format!("{} x {}", num(cr.w), num(cr.h));
    let bme = bm.el();
    bm.set_generate_visual_content(move |p: &mut Painter, r: Rect| {
        let fills = [
            Color::rgba(0.85, 0.6, 0.3, 0.35),
            Color::rgba(0.95, 0.85, 0.4, 0.35),
            Color::rgba(0.45, 0.75, 0.45, 0.35),
            Color::rgba(0.35, 0.6, 0.9, 0.45),
        ];
        let names = ["margin", "border", "padding"];
        let vals = [m, b, pd];
        let scale = bme.panel().map_or(1.0, |p| p.text_scale());
        let st = bme.style();
        let text = |p: &mut Painter, t: &str, x: f32, y: f32, center: bool| {
            let tl =
                uitk::layout_text(t, &st.font, st.font_size * 0.85, scale, 0.0, false, TextAnchor::UpperLeft, 0.0, 0.0);
            let x = if center { x - tl.width * 0.5 } else { x };
            p.text(&tl, Vec2::new(x, y - tl.line_height * 0.5), Color::rgba(0.9, 0.9, 0.92, 1.0));
        };
        let mut cur = Rect { x: 2.0, y: 2.0, w: r.w - 4.0, h: r.h - 4.0 };
        for k in 0..3 {
            p.fill_rect(cur, fills[k], None);
            text(p, names[k], cur.x + 4.0, cur.y + 8.0, false);
            let v = vals[k];
            text(p, &num(v[1]), cur.x + cur.w * 0.5, cur.y + 8.0, true);
            text(p, &num(v[3]), cur.x + cur.w * 0.5, cur.bottom() - 8.0, true);
            text(p, &num(v[0]), cur.x + 12.0, cur.y + cur.h * 0.5, true);
            text(p, &num(v[2]), cur.right() - 12.0, cur.y + cur.h * 0.5, true);
            cur = Rect { x: cur.x + 24.0, y: cur.y + 16.0, w: (cur.w - 48.0).max(0.0), h: (cur.h - 32.0).max(0.0) };
        }
        p.fill_rect(cur, fills[3], None);
        text(p, &size, cur.x + cur.w * 0.5, cur.y + cur.h * 0.5, true);
    });
    let cls = section("Classes and states");
    let classes: Vec<String> = sel.classes().iter().map(|c| format!(".{c}")).collect();
    let classes = classes.join("  ");
    line(cls, if classes.is_empty() { "(no classes)" } else { &classes }, classes.is_empty());
    let states = [
        (pseudo::HOVER, ":hover"),
        (pseudo::ACTIVE, ":active"),
        (pseudo::FOCUS, ":focus"),
        (pseudo::CHECKED, ":checked"),
        (pseudo::DISABLED, ":disabled"),
        (pseudo::ROOT, ":root"),
        (pseudo::SELECTED, ":selected"),
    ];
    let ps: String =
        states.iter().filter(|(bit, _)| sel.pseudo_states() & bit != 0).map(|(_, n)| format!("{n} ")).collect();
    line(cls, if ps.is_empty() { "(no pseudo states)" } else { &ps }, ps.is_empty());
    let inl = section("Inline style");
    let tf = inl.add(TextField::new(""));
    tf.set_multiline(true);
    tf.set_value(&sel.inline_style_text(), false);
    let h = sel.handle();
    tf.register_callback(EventType::Change, move |e| {
        if e.target != Some(tf.el()) {
            return;
        }
        if let Some(t) = Element::from_handle(h) {
            t.set_inline_style(&tf.value());
        }
    });
    let rules = section("Matched rules");
    for r in uitk::matched_rules(sel) {
        let bx = rules.add(VisualElement::new());
        bx.add_class("dbg-rule");
        bx.add(Label::new(&r.selector)).add_class("dbg-rule__selector");
        if !r.sheet.is_empty() {
            line(bx.el(), &format!("{}:{}  (specificity {})", r.sheet, r.line, r.specificity), true);
        }
        for d in &r.declarations {
            line(bx.el(), &format!("  {d};"), false);
        }
    }
    let comp = section("Computed style");
    const DIR: [&str; 4] = ["row", "row-reverse", "column", "column-reverse"];
    line(
        comp,
        &format!(
            "display: {}; visibility: {}; position: {}",
            if s.display_none { "none" } else { "flex" },
            if s.hidden { "hidden" } else { "visible" },
            if s.absolute { "absolute" } else { "relative" }
        ),
        false,
    );
    line(
        comp,
        &format!(
            "flex-direction: {}; grow {}, shrink {}, basis {}",
            DIR[(s.flex_direction as usize).min(3)],
            num(s.flex_grow),
            num(s.flex_shrink),
            len(&s.flex_basis)
        ),
        false,
    );
    line(
        comp,
        &format!(
            "width: {}; height: {}; min {} x {}; max {} x {}",
            len(&s.width),
            len(&s.height),
            len(&s.min_width),
            len(&s.min_height),
            len(&s.max_width),
            len(&s.max_height)
        ),
        false,
    );
    let four = |v: &[Length; 4]| format!("{} {} {} {}", len(&v[1]), len(&v[2]), len(&v[3]), len(&v[0]));
    line(comp, &format!("margin: {}", four(&s.margin)), false);
    line(comp, &format!("padding: {}", four(&s.padding)), false);
    let bw = &s.border_width;
    line(comp, &format!("border-width: {} {} {} {}", num(bw[1]), num(bw[2]), num(bw[3]), num(bw[0])), false);
    line(comp, &format!("background-color: {}", col(&s.background)), false);
    line(comp, &format!("color: {}; font-size: {}px", col(&s.color), num(s.font_size)), false);
    line(
        comp,
        &format!(
            "opacity: {}; rotate: {}deg; scale: {} {}",
            num(s.opacity),
            num(s.rotate),
            num(s.scale.x),
            num(s.scale.y)
        ),
        false,
    );
    if !s.background_image.is_empty() {
        line(comp, &format!("background-image: {}", s.background_image), false);
    }
    if let Some(vars) = s.variables.as_ref().filter(|v| !v.is_empty()) {
        let vs = section("Variables");
        let mut names: Vec<String> = vars.iter().map(|(k, v)| format!("{k}: {}", uitk::tokens_text(v))).collect();
        names.sort();
        for n in names {
            line(vs, &n, false);
        }
    }
}

pub(crate) trait UiDebuggerExt {
    fn draw_ui_toolkit_debugger(&mut self);
    fn draw_ui_toolkit_debugger_content(&mut self);
}

impl UiDebuggerExt for EditorApp {
    fn draw_ui_toolkit_debugger(&mut self) {
        gui::set_next_window_pos(Vec2::new(520.0, 90.0));
        self.dock_window(
            "UI Toolkit Debugger",
            Vec2::new(760.0, 560.0),
            |a| &mut a.show.uitk_debugger,
            |app| app.draw_ui_toolkit_debugger_content(),
        );
    }

    fn draw_ui_toolkit_debugger_content(&mut self) {
        let dbg = dbg_state(&mut self.tools.ui_debugger_window);
        let host = self.tools.ui_debugger_window.host.get_or_insert_with(|| build_debugger(&dbg));
        let root = host.root();
        let (Some(panels), Some(tree), Some(details)) = (
            root.q_as::<DropdownField>("panels", ""),
            root.q_as::<ListView>("tree", ""),
            root.q_as::<ScrollView>("details", ""),
        ) else {
            return;
        };
        let own = Rc::downgrade(host.panel());

        // Panels: every live panel except the debugger's own.
        let live: Vec<Rc<PanelInner>> =
            uitk::all_panels().into_iter().filter(|p| !Weak::ptr_eq(&Rc::downgrade(p), &own)).collect();
        {
            let mut d = dbg.borrow_mut();
            let same = live.len() == d.panels.len()
                && live.iter().zip(&d.panels).all(|(a, b)| Weak::ptr_eq(&Rc::downgrade(a), b));
            if !same {
                d.panels = live.iter().map(Rc::downgrade).collect();
                panels.set_choices(
                    live.iter()
                        .map(|p| {
                            let n = p.debug_name.borrow().clone();
                            if n.is_empty() { "Panel".to_string() } else { n }
                        })
                        .collect(),
                );
            }
            if d.target().is_none() {
                d.target = live.first().map(Rc::downgrade);
                d.selected = 0;
                d.expanded.clear();
                if let Some(t) = live.first() {
                    d.expanded.insert(t.root().handle());
                }
                d.rows_dirty = true;
            }
            let target = d.target();
            if let Some(ti) = target.as_ref().and_then(|t| live.iter().position(|p| Rc::ptr_eq(p, t)))
                && panels.index() != ti as i32
            {
                panels.set_index(ti as i32, false);
            }

            // Tree rows.
            if let Some(t) = target.as_ref()
                && (d.rows_dirty || d.version != t.structure_version())
            {
                d.version = t.structure_version();
                d.rows_dirty = false;
                let mut rows = Vec::new();
                flatten(&d, t.root(), 0, &mut rows);
                d.rows = rows;
                let n = d.rows.len() as i32;
                let sel = d.rows.iter().position(|r| r.handle == d.selected).map(|i| i as i32);
                drop(d);
                tree.set_item_count(n);
                tree.refresh_items();
                tree.set_selection(sel.as_slice(), false);
                if let Some(s) = sel {
                    tree.scroll_to_item(s);
                }
            }
        }
        let (target, selected) = {
            let d = dbg.borrow();
            (d.target(), d.selected)
        };
        let sel = Element::from_handle(selected).filter(|e| {
            let p = e.panel();
            matches!((&p, &target), (Some(a), Some(b)) if Rc::ptr_eq(a, b))
        });
        host::set_highlight(sel.map_or(0, |e| e.handle()));

        // Details (rebuilt on selection change and twice a second for live values).
        let now = gui::get_time();
        let rebuild = {
            let d = dbg.borrow();
            d.details_for != d.selected || now - d.last_details > 0.5
        };
        if rebuild {
            {
                let mut d = dbg.borrow_mut();
                d.details_for = d.selected;
                d.last_details = now;
            }
            let keep = details.scroll_offset();
            // Keep the inline style editor while it is being edited.
            let editing = host.panel().focused().is_some_and(|f| details.is_ancestor_of(f));
            if !editing {
                build_details(&dbg, details.el(), sel, target.is_some());
                details.set_scroll_offset(keep);
            }
        }
        host.draw("debugger", Vec2::default());
    }
}

pub fn draw_ui_toolkit_debugger(app: &mut EditorApp) {
    <EditorApp as UiDebuggerExt>::draw_ui_toolkit_debugger(app);
}
