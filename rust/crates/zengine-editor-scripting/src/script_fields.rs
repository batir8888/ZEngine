//! The default inspector of scripts and ScriptableObjects: the serialized fields of a class drawn from their schema
//! (`ScriptSystem::describe`), shaped by the inspector attributes of `managed/ZEngine/Core/InspectorAttributes.cs`
//! (labels, groups, conditions, messages, value drawers, lists and tables), and the members the class shows besides
//! its fields (`[Button]` methods, `[ShowInInspector]` values; the managed `inspectorMembers` command).
//!
//! Conditions and `$member` labels read a field of the same object, then a field of the component, then a value the
//! managed `inspectorState` command read from the script instance (properties and methods). Buttons, inline buttons
//! and `[OnValueChanged]` methods are collected in [`ValueCtx::invoke`] and called after the pass.

use std::cell::RefCell;
use std::collections::HashMap;

use zengine_assets::{AssetRecord, AssetType};
use zengine_core::{Json, ObjectId};
use zengine_math::Vec2;
use zengine_script::{ScriptFieldInfo, ScriptableClass};
use zengine_ui::uitk::Element;

use zengine_editor_core::form::{ObjectField, ObjectFieldExt};
use zengine_editor_core::gui;
use zengine_editor_core::imtk::{self, ui};
use zengine_editor_core::panels::panels::{asset_display_name, asset_picker_entries, pretty};

static NULL: Json = Json::Null;

/// What script values may reference, and what the Inspector knows of the script instance.
pub use zengine_editor_core::panels::script_fields::{ValueCtx, current_values};

/// Whether an asset fits an asset field: its type, and for ScriptableObject fields (`class`) its class.
fn asset_fits(
    assets: &[(String, String)],
    classes: &[ScriptableClass],
    class: &str,
    rec: &AssetRecord,
    want: AssetType,
) -> bool {
    if !zengine_editor_core::panels::settings_uitk::picker_accepts(want, rec.asset_type) || rec.is_folder {
        return false;
    }
    if want != AssetType::ScriptableObject || class.is_empty() {
        return true;
    }
    let g = rec.guid.to_string();
    let Some((_, c)) = assets.iter().find(|(a, _)| *a == g) else { return false };
    zengine_script::find_scriptable(classes, c).is_some_and(|c| c.is_a(class))
}

// ------------------------------------------------------------------ remembered UI state

thread_local! {
    /// Fold state of lists, structs and foldout groups by "class/path"; missing = the default.
    static FOLDS: RefCell<HashMap<String, bool>> = RefCell::new(HashMap::new());
    /// Selected tab of tab groups and page of paged lists by "class/path".
    static INDICES: RefCell<HashMap<String, usize>> = RefCell::new(HashMap::new());
}

fn fold(key: &str, default: bool) -> bool {
    FOLDS.with(|f| f.borrow().get(key).copied().unwrap_or(default))
}
fn set_fold(key: &str, open: bool) {
    FOLDS.with(|f| {
        if f.borrow().get(key) != Some(&open) {
            f.borrow_mut().insert(key.to_string(), open);
        }
    });
}
fn index(key: &str) -> usize {
    INDICES.with(|f| f.borrow().get(key).copied().unwrap_or(0))
}
fn set_index(key: &str, i: usize) {
    INDICES.with(|f| f.borrow_mut().insert(key.to_string(), i));
}

/// A foldout row remembered under `key` (`push`: its content takes the next items until `tree_pop`).
fn foldout(label: &str, key: &str, default: bool, push: bool) -> bool {
    let mut flags = if fold(key, default) { ui::DEFAULT_OPEN } else { 0 };
    if !push {
        flags |= ui::NO_TREE_PUSH;
    }
    let open = ui::tree_node_ex(&format!("{label}##{key}"), flags);
    set_fold(key, open);
    open
}

// ------------------------------------------------------------------ attribute helpers

fn abool(j: &Json, k: &str) -> bool {
    j.get(k).and_then(Json::as_bool).unwrap_or(false)
}
fn anum(j: &Json, k: &str) -> Option<f64> {
    j.get(k).and_then(Json::as_f64)
}
fn astr<'a>(j: &'a Json, k: &str) -> &'a str {
    j.get(k).and_then(Json::as_str).unwrap_or("")
}
fn aarr<'a>(j: &'a Json, k: &str) -> &'a [Json] {
    j.get(k).and_then(Json::as_array).map_or(&[], Vec::as_slice)
}
fn json_f(j: &Json, i: usize, def: f32) -> f32 {
    j.get(i).and_then(Json::as_f64).map_or(def, |v| v as f32)
}

/// "m_moveSpeed" / "_moveSpeed" / "moveSpeed" -> "Move Speed".
pub(crate) fn nice_name(name: &str) -> String {
    let n = name.strip_prefix("m_").or_else(|| name.strip_prefix('_')).filter(|n| !n.is_empty()).unwrap_or(name);
    pretty(n)
}

fn json_text(v: &Json) -> String {
    match v {
        Json::Null => String::new(),
        Json::String(s) => s.clone(),
        Json::Bool(b) => b.to_string(),
        Json::Number(n) => match n.as_f64() {
            Some(f) if f.fract() == 0.0 && f.abs() < 1e15 => format!("{}", f as i64),
            Some(f) => format!("{:.3}", f).trim_end_matches('0').trim_end_matches('.').to_string(),
            None => n.to_string(),
        },
        _ => v.to_string(),
    }
}

fn truthy(v: &Json) -> bool {
    match v {
        Json::Null => false,
        Json::Bool(b) => *b,
        Json::Number(n) => n.as_f64().is_some_and(|f| f != 0.0),
        Json::String(s) => !s.is_empty(),
        Json::Array(a) => !a.is_empty(),
        Json::Object(o) => {
            if let Some(r) = o.get("$ref") {
                r.as_u64().unwrap_or(0) != 0
            } else if let Some(a) = o.get("$asset") {
                a.as_str().is_some_and(|s| !s.is_empty())
            } else {
                true
            }
        }
    }
}

/// Whether a member value equals a condition operand (flag enums: has the flag).
fn matches(v: &Json, want: &Json) -> bool {
    match (v, want) {
        (Json::String(a), Json::String(b)) => a == b || a.split(", ").any(|p| p == b),
        (Json::Number(a), Json::Number(b)) => (a.as_f64().unwrap_or(0.0) - b.as_f64().unwrap_or(0.0)).abs() < 1e-6,
        (a, Json::Bool(b)) => truthy(a) == *b,
        (a, Json::Null) => !truthy(a),
        (a, b) => a == b,
    }
}

/// The value a condition or label names: a field of the same object, of the component, else read from the instance.
fn member_value<'a>(name: &str, obj: &'a Json, root: &'a Json, ctx: &'a ValueCtx) -> Option<&'a Json> {
    obj.get(name).or_else(|| root.get(name)).or_else(|| ctx.state.get("values").and_then(|v| v.get(name)))
}

/// "member" / "!member", compared with `value` when given. None: the member is unknown.
fn condition(member: &str, value: Option<&Json>, obj: &Json, root: &Json, ctx: &ValueCtx) -> Option<bool> {
    let (neg, name) = match member.strip_prefix('!') {
        Some(n) => (true, n),
        None => (false, member),
    };
    let v = member_value(name, obj, root, ctx)?;
    let r = match value {
        Some(w) => matches(v, w),
        None => truthy(v),
    };
    Some(r != neg)
}

/// (visible, enabled) of a member by its conditions, `[ReadOnly]` and the play mode attributes.
fn visibility(insp: &Json, obj: &Json, root: &Json, ctx: &ValueCtx) -> (bool, bool) {
    let mut visible = true;
    let mut enabled = !abool(insp, "readOnly");
    let (hide, disable) = if ctx.playing { ("hideInPlay", "disableInPlay") } else { ("hideInEdit", "disableInEdit") };
    if abool(insp, hide) {
        visible = false;
    }
    if abool(insp, disable) {
        enabled = false;
    }
    for c in aarr(insp, "conds") {
        let r = condition(astr(c, "member"), c.get("value"), obj, root, ctx);
        match (astr(c, "kind"), r) {
            ("show", Some(false)) | ("hide", Some(true)) => visible = false,
            ("enable", Some(false)) | ("disable", Some(true)) => enabled = false,
            _ => {}
        }
    }
    (visible, enabled)
}

/// The label of a member: `[LabelText]` (a "$member" reads it), else the nicified name.
fn label_of(name: &str, insp: &Json, obj: &Json, root: &Json, ctx: &ValueCtx) -> String {
    match insp.get("label").and_then(Json::as_str) {
        Some(l) if l.len() > 1 && l.starts_with('$') => {
            member_value(&l[1..], obj, root, ctx).map(json_text).unwrap_or_default()
        }
        Some(l) => l.to_string(),
        None => nice_name(name),
    }
}

fn message_kind(j: &Json) -> i32 {
    j.get("type").and_then(Json::as_i64).unwrap_or(1).clamp(0, 3) as i32
}

/// Shows or hides a member's container (and the row holding it).
fn show(c: Element, visible: bool) {
    if c.user_value("hidden").and_then(|v| v.as_bool()).unwrap_or(false) != !visible {
        c.set_user_value("hidden", !visible);
        let d = if visible { "flex" } else { "none" };
        c.set_style("display", d);
        if let Some(p) = c.parent().filter(|p| p.has_class("imtk-line")) {
            p.set_style("display", d);
        }
    }
}

/// The label column of a field row.
fn field_label(label: &str, width: Option<f64>, tooltip: &str) {
    ui::begin_field(&label.replace("##", "#"));
    if let Some(l) = ui::last_item() {
        if let Some(w) = width {
            l.set_style("width", &zengine_editor_core::form::px(w as f32));
            l.set_style("min-width", &zengine_editor_core::form::px(w as f32));
        }
        if l.tooltip() != tooltip {
            l.set_tooltip(tooltip);
        }
    }
}

// ------------------------------------------------------------------ members and groups

/// A member of an inspected object: a serialized field or an extra (`inspectorMembers` entry: button / shown).
#[derive(Clone, Copy)]
enum Member<'a> {
    Field(&'a ScriptFieldInfo),
    Extra(&'a Json),
}

impl<'a> Member<'a> {
    fn name(self) -> &'a str {
        match self {
            Member::Field(f) => &f.name,
            Member::Extra(j) => astr(j, "name"),
        }
    }
    fn inspector(self) -> &'a Json {
        match self {
            Member::Field(f) => &f.inspector,
            Member::Extra(j) => j.get("inspector").unwrap_or(&NULL),
        }
    }
}

/// A group of members (`[FoldoutGroup]`, `[BoxGroup]`, `[TabGroup]`, `[HorizontalGroup]`).
struct Group<'a> {
    path: &'a str,
    def: &'a Json,
    children: Vec<Child>,
}

#[derive(Clone, Copy)]
enum Child {
    Member(usize),
    Group(usize),
}

/// Builds the group tree of `members` (in drawing order): group 0 is the root. A member belongs to its deepest group;
/// a group nests in the longest group path that prefixes its own.
fn group_tree<'a>(members: &[Member<'a>]) -> Vec<Group<'a>> {
    let mut groups = vec![Group { path: "", def: &NULL, children: Vec::new() }];
    let mut defs: Vec<(&'a str, &'a Json)> = Vec::new();
    for m in members {
        for g in aarr(m.inspector(), "groups") {
            let p = astr(g, "path");
            if !p.is_empty() && !defs.iter().any(|(d, _)| *d == p) {
                defs.push((p, g));
            }
        }
    }
    fn ensure<'a>(groups: &mut Vec<Group<'a>>, defs: &[(&'a str, &'a Json)], path: &'a str) -> usize {
        if path.is_empty() {
            return 0;
        }
        if let Some(i) = groups.iter().position(|g| g.path == path) {
            return i;
        }
        let def = defs.iter().find(|(d, _)| *d == path).map_or(&NULL, |(_, j)| *j);
        let mut parent_path = "";
        let mut p = path;
        while let Some(i) = p.rfind('/') {
            p = &p[..i];
            if defs.iter().any(|(d, _)| *d == p) {
                parent_path = p;
                break;
            }
        }
        let parent = ensure(groups, defs, parent_path);
        groups.push(Group { path, def, children: Vec::new() });
        let i = groups.len() - 1;
        groups[parent].children.push(Child::Group(i));
        i
    }
    for (i, m) in members.iter().enumerate() {
        let deepest = aarr(m.inspector(), "groups")
            .iter()
            .map(|g| astr(g, "path"))
            .max_by_key(|p| p.split('/').count())
            .unwrap_or("");
        let g = ensure(&mut groups, &defs, deepest);
        groups[g].children.push(Child::Member(i));
    }
    groups
}

/// Draws members of one object (`obj`: its current values; `root`: the component's) with their groups. Edited
/// fields go to `edits`.
fn draw_members(
    members: &[Member],
    obj: &Json,
    root: &Json,
    key: &str,
    ctx: &ValueCtx,
    edits: &mut Vec<(String, Json)>,
) {
    let mut sorted: Vec<Member> = members.to_vec();
    sorted.sort_by(|a, b| {
        let o = |m: &Member| anum(m.inspector(), "order").unwrap_or(0.0);
        o(a).partial_cmp(&o(b)).unwrap_or(std::cmp::Ordering::Equal)
    });
    let groups = group_tree(&sorted);
    draw_group_children(&groups, 0, &sorted, obj, root, key, ctx, edits);
}

#[allow(clippy::too_many_arguments)]
fn draw_group_children(
    groups: &[Group],
    g: usize,
    members: &[Member],
    obj: &Json,
    root: &Json,
    key: &str,
    ctx: &ValueCtx,
    edits: &mut Vec<(String, Json)>,
) {
    for &c in &groups[g].children {
        match c {
            Child::Member(i) => draw_member(members[i], obj, root, key, ctx, edits),
            Child::Group(i) => draw_group(groups, i, members, obj, root, key, ctx, edits),
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_group(
    groups: &[Group],
    g: usize,
    members: &[Member],
    obj: &Json,
    root: &Json,
    key: &str,
    ctx: &ValueCtx,
    edits: &mut Vec<(String, Json)>,
) {
    let grp = &groups[g];
    let gkey = format!("{key}/[{}]", grp.path);
    let label = astr(grp.def, "label");
    // A group whose members are all hidden is hidden too.
    let Some(outer) = ui::begin_container(&gkey, "sf-group", true, false) else { return };
    let visible = group_visible(groups, g, members, obj, root, ctx);
    show(outer, visible);
    if visible {
        draw_group_body(groups, g, members, obj, root, &gkey, label, ctx, edits);
    }
    ui::end_container();
}

fn group_visible(groups: &[Group], g: usize, members: &[Member], obj: &Json, root: &Json, ctx: &ValueCtx) -> bool {
    groups[g].children.iter().any(|c| match *c {
        Child::Member(i) => visibility(members[i].inspector(), obj, root, ctx).0,
        Child::Group(i) => group_visible(groups, i, members, obj, root, ctx),
    })
}

#[allow(clippy::too_many_arguments)]
fn draw_group_body(
    groups: &[Group],
    g: usize,
    members: &[Member],
    obj: &Json,
    root: &Json,
    gkey: &str,
    label: &str,
    ctx: &ValueCtx,
    edits: &mut Vec<(String, Json)>,
) {
    let grp = &groups[g];
    let gkey = gkey.to_string();
    match astr(grp.def, "kind") {
        "foldout" => {
            let Some(_) = ui::begin_container(&gkey, "sf-foldout-group", true, false) else { return };
            let open = foldout(label, &format!("{}{gkey}", ctx.scope), abool(grp.def, "expanded"), true);
            if let Some(f) = ui::last_item() {
                f.add_class("sf-group-foldout");
            }
            if open {
                draw_group_children(groups, g, members, obj, root, &gkey, ctx, edits);
                ui::tree_pop();
            }
            ui::end_container();
        }
        "horizontal" => {
            let Some(_) = ui::begin_container(&gkey, "sf-hgroup", true, false) else { return };
            if !label.is_empty() {
                ui::text_styled(label, "sf-group-title");
            }
            if ui::begin_container(&format!("{gkey}#row"), "sf-hgroup__row", false, true).is_some() {
                for (n, &c) in grp.children.iter().enumerate() {
                    let Some(col) = ui::begin_container(&format!("{gkey}#{n}"), "sf-hgroup__col", true, false) else {
                        continue;
                    };
                    // `width` of the child's own group (or of this group, for direct members): pixels or a fraction.
                    let width = match c {
                        Child::Group(i) => anum(groups[i].def, "width"),
                        Child::Member(_) => None,
                    }
                    .or_else(|| anum(grp.def, "width").filter(|_| matches!(c, Child::Member(_))));
                    match width {
                        Some(w) if w > 1.0 => {
                            col.set_style("flex-grow", "0");
                            col.set_style("width", &zengine_editor_core::form::px(w as f32));
                        }
                        Some(w) if w > 0.0 => {
                            col.set_style("flex-grow", "0");
                            col.set_style("width", &format!("{}%", (w * 100.0) as i32));
                        }
                        _ => {}
                    }
                    if let Some(lw) = anum(grp.def, "labelWidth") {
                        col.set_user_value("labelWidth", lw);
                    }
                    match c {
                        Child::Member(i) => draw_member(members[i], obj, root, &gkey, ctx, edits),
                        Child::Group(i) => draw_group(groups, i, members, obj, root, &gkey, ctx, edits),
                    }
                    ui::end_container();
                }
                ui::end_container();
            }
            ui::end_container();
        }
        "tabs" => {
            let pages: Vec<usize> = grp
                .children
                .iter()
                .filter_map(|c| match c {
                    Child::Group(i) if astr(groups[*i].def, "kind") == "tab" => Some(*i),
                    _ => None,
                })
                .collect();
            let Some(_) = ui::begin_container(&gkey, "sf-tabs", true, false) else { return };
            let tkey = format!("{}{gkey}", ctx.scope);
            let mut sel = index(&tkey).min(pages.len().saturating_sub(1));
            if !pages.is_empty() {
                let names: Vec<String> = pages.iter().map(|&i| astr(groups[i].def, "label").to_string()).collect();
                if let Some(s) = ui::toolbar(&names, sel as i32) {
                    sel = (s.max(0) as usize).min(pages.len() - 1);
                    set_index(&tkey, sel);
                }
                let page = pages[sel];
                let pkey = format!("{gkey}/{}", groups[page].path);
                if ui::begin_container(&pkey, "sf-tabs__page", true, false).is_some() {
                    draw_group_children(groups, page, members, obj, root, &pkey, ctx, edits);
                    ui::end_container();
                }
            }
            // Members of the tab group outside any tab.
            for &c in &grp.children {
                match c {
                    Child::Member(i) => draw_member(members[i], obj, root, &gkey, ctx, edits),
                    Child::Group(i) if !pages.contains(&i) => {
                        draw_group(groups, i, members, obj, root, &gkey, ctx, edits)
                    }
                    Child::Group(_) => {}
                }
            }
            ui::end_container();
        }
        _ => {
            // Box (and a tab page outside a tab group).
            let Some(_) = ui::begin_container(&gkey, "sf-box", true, false) else { return };
            if !label.is_empty() {
                let cls =
                    if abool(grp.def, "center") { "sf-box__title sf-box__title--center" } else { "sf-box__title" };
                ui::text_styled(label, cls);
            }
            draw_group_children(groups, g, members, obj, root, &gkey, ctx, edits);
            ui::end_container();
        }
    }
}

fn draw_member(m: Member, obj: &Json, root: &Json, key: &str, ctx: &ValueCtx, edits: &mut Vec<(String, Json)>) {
    let insp = m.inspector();
    let name = m.name();
    let (visible, enabled) = visibility(insp, obj, root, ctx);
    let Some(c) = ui::begin_container(&format!("{key}.{name}"), "sf-prop", true, false) else { return };
    show(c, visible);
    if visible {
        // [Space] / [PropertySpace] as margins (a spacer would take a whole row).
        let before =
            anum(insp, "spaceBefore").unwrap_or(0.0) as f32 + if let Member::Field(f) = m { f.space } else { 0.0 };
        let after = anum(insp, "spaceAfter").unwrap_or(0.0) as f32;
        for (k, v) in [("margin-top", before), ("margin-bottom", after)] {
            let px = zengine_editor_core::form::px(v);
            if c.user_value(k).and_then(|x| x.as_f64()) != Some(v as f64) {
                c.set_user_value(k, v as f64);
                c.set_style(k, &px);
            }
        }
        if let Some(col) = insp.get("color").and_then(Json::as_array) {
            let v = |i: usize| col.get(i).and_then(Json::as_f64).unwrap_or(1.0);
            let css = format!(
                "rgba({}, {}, {}, {})",
                (v(0) * 255.0) as i32,
                (v(1) * 255.0) as i32,
                (v(2) * 255.0) as i32,
                v(3)
            );
            c.set_style("color", &css);
        }
        let label_width = anum(insp, "labelWidth")
            .or_else(|| c.parent().and_then(|p| p.user_value("labelWidth")).and_then(|v| v.as_f64()));
        match m {
            Member::Field(f) => {
                let label = label_of(&f.name, insp, obj, root, ctx);
                let current = obj.get(&f.name).unwrap_or(&f.value);
                let mut out = Json::Null;
                let path = format!("{key}.{}", f.name);
                let opts = Opts {
                    label: if abool(insp, "hideLabel") { None } else { Some(&label) },
                    label_width,
                    insp,
                    range: f.has_range.then_some((f.range_min, f.range_max)),
                    min: f.has_min.then_some(f.min_value),
                    enabled,
                    top_level: std::ptr::eq(obj, root),
                };
                if draw_property(f, &opts, current, &mut out, obj, root, &path, ctx) {
                    for method in aarr(insp, "onChanged").iter().filter_map(Json::as_str) {
                        ctx.invoke.borrow_mut().push(method.to_string());
                    }
                    edits.push((f.name.clone(), out));
                }
            }
            Member::Extra(j) => {
                decorations("", insp, obj, root, ctx);
                // [LabelText], else the button's name, else the member's.
                let label = match astr(j, "label") {
                    l if !l.is_empty() && insp.get("label").is_none() => l.to_string(),
                    _ => label_of(name, insp, obj, root, ctx),
                };
                ui::begin_disabled(!enabled);
                if astr(j, "kind") == "button" {
                    let h = anum(j, "height").unwrap_or(0.0) as f32;
                    if ui::button_sized(&format!("{label}##btn.{name}"), Vec2::new(-1.0, h.max(22.0))) {
                        ctx.invoke.borrow_mut().push(name.to_string());
                    }
                    if let Some(b) = ui::last_item() {
                        b.add_class("sf-button");
                    }
                } else {
                    // [ShowInInspector]: the value read from the instance.
                    if !abool(insp, "hideLabel") {
                        field_label(&label, label_width, "");
                    }
                    let text = ctx.state.get("shown").and_then(|s| s.get(name)).and_then(Json::as_str).unwrap_or("-");
                    ui::text_styled(text, "sf-shown");
                }
                ui::end_disabled();
            }
        }
    }
    ui::end_container();
}

/// Header, titles and info boxes above a member.
fn decorations(header: &str, insp: &Json, obj: &Json, root: &Json, ctx: &ValueCtx) {
    if !header.is_empty() {
        ui::text_styled(header, "sf-header");
    }
    for t in aarr(insp, "titles") {
        // The rule goes under the subtitle, else under the title.
        let ruled = t.get("line").and_then(Json::as_bool).unwrap_or(true);
        let sub = astr(t, "subtitle");
        let cls = match (abool(t, "bold"), ruled && sub.is_empty()) {
            (true, true) => "sf-title sf-ruled",
            (true, false) => "sf-title",
            (false, true) => "sf-title sf-title--plain sf-ruled",
            (false, false) => "sf-title sf-title--plain",
        };
        ui::text_styled(astr(t, "text"), cls);
        if !sub.is_empty() {
            ui::text_styled(sub, if ruled { "sf-subtitle sf-ruled" } else { "sf-subtitle" });
        }
    }
    for b in aarr(insp, "infoBoxes") {
        let vis = astr(b, "visibleIf");
        if !vis.is_empty() && condition(vis, None, obj, root, ctx) != Some(true) {
            continue;
        }
        ui::help_box(astr(b, "text"), message_kind(b));
    }
}

// ------------------------------------------------------------------ values

/// How to draw one value: its label, attributes, and the limits inherited by list elements.
struct Opts<'a> {
    /// None: no label (`[HideLabel]`, list elements).
    label: Option<&'a str>,
    label_width: Option<f64>,
    insp: &'a Json,
    range: Option<(f32, f32)>,
    min: Option<f32>,
    enabled: bool,
    /// A field of the component itself (validation messages are reported for those).
    top_level: bool,
}

/// Attributes of a list that apply to its elements.
const ELEMENT_ATTRS: &[&str] = &[
    "minValue",
    "maxValue",
    "suffix",
    "progressBar",
    "toggleButtons",
    "dropdown",
    "colorUsage",
    "displayAsString",
    "minMax",
];

/// A field with its decorations and messages. True when `out` changed.
#[allow(clippy::too_many_arguments)]
fn draw_property(
    f: &ScriptFieldInfo,
    o: &Opts,
    current: &Json,
    out: &mut Json,
    obj: &Json,
    root: &Json,
    key: &str,
    ctx: &ValueCtx,
) -> bool {
    decorations(&f.header, o.insp, obj, root, ctx);
    let indent = anum(o.insp, "indent").unwrap_or(0.0) as f32 * 14.0;
    if indent > 0.0 {
        ui::indent(indent);
    }
    ui::begin_disabled(!o.enabled);
    let changed = draw_value(f, o, current, out, root, key, ctx);
    ui::end_disabled();
    let label = o.label.unwrap_or(&f.name);
    if let Some(r) = o.insp.get("required")
        && is_empty(f, if changed { out } else { current })
    {
        let msg =
            r.get("message").and_then(Json::as_str).map_or_else(|| format!("{label} is required."), str::to_string);
        ui::help_box(&msg, message_kind(r));
    }
    if o.top_level
        && let Some(v) = ctx.state.get("validate").and_then(|v| v.get(&f.name))
    {
        ui::help_box(astr(v, "message"), message_kind(v));
    }
    if indent > 0.0 {
        ui::unindent(indent);
    }
    changed
}

fn is_empty(f: &ScriptFieldInfo, v: &Json) -> bool {
    match f.ty.as_str() {
        "ref" | "asset" | "string" | "list" => !truthy(v),
        _ => v.is_null(),
    }
}

/// One value: lists and structs, else a row of label and editor. True when `out` changed.
fn draw_value(
    f: &ScriptFieldInfo,
    o: &Opts,
    current: &Json,
    out: &mut Json,
    root: &Json,
    key: &str,
    ctx: &ValueCtx,
) -> bool {
    if f.ty == "list" && !f.element.is_empty() {
        return draw_list(f, o, current, out, root, key, ctx);
    }
    if f.ty == "struct" {
        return draw_struct(f, o, current, out, root, key, ctx);
    }
    *out = current.clone();
    if let Some(l) = o.label {
        field_label(l, o.label_width, &f.tooltip);
    }
    let changed = draw_scalar(f, o, current, out, ctx);
    if !f.tooltip.is_empty() && ui::is_item_hovered() {
        ui::set_tooltip(&f.tooltip);
    }
    let suffix = astr(o.insp, "suffix");
    if !suffix.is_empty() {
        ui::same_line();
        ui::text_styled(suffix, "sf-suffix");
    }
    for (i, b) in aarr(o.insp, "inlineButtons").iter().enumerate() {
        ui::same_line();
        if ui::small_button(&format!("{}##inline{i}", astr(b, "label"))) {
            ctx.invoke.borrow_mut().push(astr(b, "method").to_string());
        }
    }
    changed
}

fn clamp_limits(v: f64, insp: &Json) -> f64 {
    let mut v = v;
    if let Some(lo) = anum(insp, "minValue") {
        v = v.max(lo);
    }
    if let Some(hi) = anum(insp, "maxValue") {
        v = v.min(hi);
    }
    v
}

/// The editor of a value that is not a list or a struct.
fn draw_scalar(f: &ScriptFieldInfo, o: &Opts, current: &Json, out: &mut Json, ctx: &ValueCtx) -> bool {
    let insp = o.insp;
    if abool(insp, "displayAsString") {
        ui::text_styled(&display_value(f, current, ctx), "sf-shown");
        return false;
    }
    let dropdown = astr(insp, "dropdown");
    if !dropdown.is_empty() {
        return draw_dropdown(f, dropdown, current, out, ctx);
    }
    let mut changed = false;
    match f.ty.as_str() {
        "int" | "float" => {
            let int = f.ty == "int";
            let cur = current.as_f64().unwrap_or(0.0);
            let mut v = cur;
            if let Some(pb) = insp.get("progressBar") {
                if let Some(x) = progress_bar(pb, cur, int) {
                    v = x;
                }
            } else if let Some((lo, hi)) = o.range {
                if int {
                    let mut i = cur as i32;
                    if ui::slider_int("##v", &mut i, lo as i32, hi as i32) {
                        v = i as f64;
                    }
                } else {
                    let mut x = cur as f32;
                    if ui::slider_float("##v", &mut x, lo, hi) {
                        v = x as f64;
                    }
                }
            } else if int {
                let mut i = cur as i32;
                if ui::drag_int("##v", &mut i, 0, 0) {
                    v = i as f64;
                }
            } else {
                let mut x = cur as f32;
                if ui::drag_float("##v", &mut x, 0.0, 0.0) {
                    v = x as f64;
                }
            }
            if v != cur {
                if let Some(m) = o.min {
                    v = v.max(if int { m.ceil() as f64 } else { m as f64 });
                }
                v = clamp_limits(v, insp);
                *out = if int { Json::from(v.round() as i64) } else { Json::from(v as f32) };
                changed = true;
            }
        }
        "bool" => {
            let mut v = current.as_bool().unwrap_or(false);
            if ui::checkbox("##v", &mut v) {
                *out = Json::from(v);
                changed = true;
            }
        }
        "string" => {
            let mut v = current.as_str().unwrap_or("").to_string();
            if f.lines > 0 {
                // Multi-line text goes below the label, full width.
                ui::new_line();
                ui::set_next_item_width(-1.0);
            }
            if ui::input_text("##v", &mut v, f.lines) {
                *out = Json::from(v);
                changed = true;
            }
        }
        "Vector2" if insp.get("minMax").is_some() => {
            changed = min_max_slider(&insp["minMax"], current, out);
        }
        "Vector2" | "Vector3" | "Vector4" => {
            let n = match f.ty.as_str() {
                "Vector2" => 2,
                "Vector3" => 3,
                _ => 4,
            };
            let mut v = [0.0f32; 4];
            for (i, x) in v.iter_mut().enumerate().take(n) {
                *x = json_f(current, i, 0.0);
            }
            let c = match n {
                2 => {
                    let mut a = [v[0], v[1]];
                    let c = ui::drag_float2("##v", &mut a, 0.0, 0.0);
                    v[..2].copy_from_slice(&a);
                    c
                }
                3 => {
                    let mut a = [v[0], v[1], v[2]];
                    let c = ui::drag_float3("##v", &mut a, 0.0, 0.0);
                    v[..3].copy_from_slice(&a);
                    c
                }
                _ => ui::drag_float4("##v", &mut v, 0.0, 0.0),
            };
            if c {
                *out = Json::Array(v[..n].iter().map(|x| Json::from(clamp_limits(*x as f64, insp) as f32)).collect());
                changed = true;
            }
        }
        "Color" => {
            let mut v =
                [json_f(current, 0, 1.0), json_f(current, 1, 1.0), json_f(current, 2, 1.0), json_f(current, 3, 1.0)];
            let alpha = insp.get("colorUsage").is_none_or(|u| u.get("alpha").and_then(Json::as_bool) != Some(false));
            if alpha {
                if ui::color_edit4("##v", &mut v) {
                    *out = serde_json::json!([v[0], v[1], v[2], v[3]]);
                    changed = true;
                }
            } else {
                let mut c = [v[0], v[1], v[2]];
                if ui::color_edit3("##v", &mut c) {
                    *out = serde_json::json!([c[0], c[1], c[2], 1.0]);
                    changed = true;
                }
            }
        }
        "enum" => changed = draw_enum(f, insp, current, out),
        "asset" => changed = asset_field(f, current, out, ctx),
        "ref" => changed = ref_field(f, current, out, ctx.in_asset),
        _ => ui::text_disabled("(unsupported)"),
    }
    changed
}

/// A value as text (`[DisplayAsString]`, dropdown previews).
fn display_value(f: &ScriptFieldInfo, v: &Json, ctx: &ValueCtx) -> String {
    match f.ty.as_str() {
        "ref" => {
            if let Some(g) = v.get("$asset").and_then(Json::as_str).filter(|s| !s.is_empty()) {
                return stem(&ctx.db.path_from_ref(g));
            }
            let id = v.get("$ref").and_then(Json::as_u64).unwrap_or(0) as ObjectId;
            ctx.scene.get(id).filter(|_| id != 0).map_or("None".to_string(), |g| g.name.clone())
        }
        "asset" => {
            let r = v.get("$asset").and_then(Json::as_str).unwrap_or("");
            if r.is_empty() { "None".to_string() } else { stem(&ctx.db.path_from_ref(r)) }
        }
        "Vector2" | "Vector3" | "Vector4" | "Color" => {
            let parts: Vec<String> = v.as_array().into_iter().flatten().map(json_text).collect();
            format!("({})", parts.join(", "))
        }
        "enum" => pretty(v.as_str().unwrap_or("")),
        _ => json_text(v),
    }
}

fn stem(p: &str) -> String {
    let name = p.rsplit('/').next().unwrap_or(p);
    name.rsplit_once('.').map_or(name, |(s, _)| s).to_string()
}

/// `[ValueDropdown]`: a combo of the values the getter returned.
fn draw_dropdown(f: &ScriptFieldInfo, getter: &str, current: &Json, out: &mut Json, ctx: &ValueCtx) -> bool {
    let items: &[Json] =
        ctx.state.get("dropdowns").and_then(|d| d.get(getter)).and_then(Json::as_array).map_or(&[], Vec::as_slice);
    let preview = items
        .iter()
        .find(|i| i.get("value") == Some(current))
        .map_or_else(|| display_value(f, current, ctx), |i| astr(i, "text").to_string());
    let mut changed = false;
    if ui::begin_combo("##v", &preview) {
        for (n, i) in items.iter().enumerate() {
            let v = i.get("value").unwrap_or(&NULL);
            if ui::selectable(&format!("{}##{n}", astr(i, "text")), v == current) {
                *out = v.clone();
                changed = true;
            }
        }
        if items.is_empty() {
            ui::text_disabled("(no values)");
        }
        ui::end_combo();
    }
    changed
}

fn enum_value(f: &ScriptFieldInfo, name: &str) -> i64 {
    f.enum_names.iter().position(|n| n == name).and_then(|i| f.enum_values.get(i).copied()).unwrap_or(0)
}

/// The flags set in a flag enum value ("A, B").
fn flag_mask(f: &ScriptFieldInfo, v: &Json) -> i64 {
    let s = v.as_str().unwrap_or("");
    if let Ok(n) = s.trim().parse::<i64>() {
        return n;
    }
    s.split(',').map(|p| enum_value(f, p.trim())).fold(0, |a, b| a | b)
}

/// A flag enum value as the names of its flags (as C# `ToString` writes it).
fn flag_text(f: &ScriptFieldInfo, mask: i64) -> String {
    if mask == 0 {
        return f.enum_values.iter().position(|v| *v == 0).map_or("0".into(), |i| f.enum_names[i].clone());
    }
    if let Some(i) = f.enum_values.iter().position(|v| *v == mask) {
        return f.enum_names[i].clone();
    }
    let parts: Vec<&str> = f
        .enum_names
        .iter()
        .zip(&f.enum_values)
        .filter(|(_, v)| **v != 0 && (mask & **v) == **v && (**v as u64).is_power_of_two())
        .map(|(n, _)| n.as_str())
        .collect();
    if parts.is_empty() { mask.to_string() } else { parts.join(", ") }
}

fn draw_enum(f: &ScriptFieldInfo, insp: &Json, current: &Json, out: &mut Json) -> bool {
    let cur = current.as_str().unwrap_or("").to_string();
    let names: Vec<String> = f.enum_names.iter().map(|n| pretty(n)).collect();
    if f.enum_flags && f.enum_values.len() == f.enum_names.len() {
        let mask = flag_mask(f, current);
        // Single bits only: "None" / "All" style combinations are not toggles.
        let bits: Vec<usize> =
            (0..f.enum_values.len()).filter(|&i| (f.enum_values[i] as u64).is_power_of_two()).collect();
        if abool(insp, "toggleButtons") {
            let labels: Vec<String> = bits.iter().map(|&i| names[i].clone()).collect();
            let picked = ui::toolbar(&labels, -1);
            if let Some(row) = ui::last_item() {
                for (n, c) in row.children().into_iter().enumerate() {
                    c.enable_class("sg-toolbar__on", bits.get(n).is_some_and(|&i| mask & f.enum_values[i] != 0));
                }
            }
            if let Some(p) = picked.and_then(|p| bits.get(p.max(0) as usize)) {
                *out = Json::from(flag_text(f, mask ^ f.enum_values[*p]));
                return true;
            }
            return false;
        }
        // A mask menu over the bits (mask_field works on bit indices).
        let mut m = 0i32;
        let mut bit_names = vec![String::new(); 32];
        for &i in &bits {
            let b = f.enum_values[i].trailing_zeros() as usize;
            if b < 32 {
                bit_names[b] = names[i].clone();
                if mask & f.enum_values[i] != 0 {
                    m |= 1 << b;
                }
            }
        }
        let preview = if mask == 0 { "Nothing".to_string() } else { pretty(&flag_text(f, mask)) };
        let before = m;
        if ui::mask_field("##v", &mut m, &bit_names, &preview) && m != before {
            let all: i64 = bits.iter().map(|&i| f.enum_values[i]).fold(0, |a, b| a | b);
            let new = if m == -1 { all } else { m as u32 as i64 };
            *out = Json::from(flag_text(f, new));
            return true;
        }
        return false;
    }
    let sel = f.enum_names.iter().position(|n| *n == cur).map_or(-1, |i| i as i32);
    if abool(insp, "toggleButtons") {
        if let Some(p) = ui::toolbar(&names, sel)
            && let Some(n) = f.enum_names.get(p.max(0) as usize)
            && *n != cur
        {
            *out = Json::from(n.clone());
            return true;
        }
        return false;
    }
    let preview = if sel >= 0 { names[sel as usize].clone() } else { cur.clone() };
    let mut changed = false;
    if ui::begin_combo("##v", &preview) {
        for (i, n) in f.enum_names.iter().enumerate() {
            if ui::selectable(&format!("{}##{i}", names[i]), *n == cur) {
                *out = Json::from(n.clone());
                changed = true;
            }
        }
        ui::end_combo();
    }
    changed
}

fn color32(c: &Json, def: [f32; 4]) -> gui::Col32 {
    let v = |i: usize| c.get(i).and_then(Json::as_f64).map_or(def[i], |x| x as f32);
    gui::from_color(zengine_math::Color::rgba(v(0), v(1), v(2), v(3)))
}

/// `[ProgressBar]`: a bar between the limits with the value on it; dragging sets the value.
fn progress_bar(pb: &Json, value: f64, int: bool) -> Option<f64> {
    let (lo, hi) = (anum(pb, "min").unwrap_or(0.0), anum(pb, "max").unwrap_or(1.0));
    let span = if hi > lo { hi - lo } else { 1.0 };
    let t = ((value - lo) / span).clamp(0.0, 1.0) as f32;
    let fill = color32(pb.get("color").unwrap_or(&NULL), [0.15, 0.47, 0.74, 1.0]);
    let text = if int { format!("{}", value as i64) } else { json_text(&Json::from(value)) };
    let segmented = abool(pb, "segmented") && int && span <= 64.0;
    let r = ui::drag_bar("##bar", 18.0, move |d| {
        let s = d.size();
        d.rect(Vec2::new(0.0, 0.0), s, gui::rgb(0x2A, 0x2A, 0x2A), 3.0, true, 0.0);
        if t > 0.0 {
            d.rect(Vec2::new(0.0, 0.0), Vec2::new(s.x * t, s.y), fill, 3.0, true, 0.0);
        }
        if segmented {
            for i in 1..span as i32 {
                let x = s.x * i as f32 / span as f32;
                d.line(Vec2::new(x, 0.0), Vec2::new(x, s.y), gui::rgba(0x20, 0x20, 0x20, 0xC0), 1.0);
            }
        }
        d.rect(Vec2::new(0.0, 0.0), s, gui::rgb(0x1A, 0x1A, 0x1A), 3.0, false, 1.0);
        let ts = d.text_size(&text);
        d.text(Vec2::new((s.x - ts.x) * 0.5, (s.y - ts.y) * 0.5), gui::rgb(0xEE, 0xEE, 0xEE), &text);
    });
    let (frac, _) = r?;
    let v = lo + frac as f64 * span;
    Some(if int { v.round() } else { v })
}

/// `[MinMaxSlider]` on a Vector2: a range bar between the limits (drag the nearer end), with fields when asked.
fn min_max_slider(mm: &Json, current: &Json, out: &mut Json) -> bool {
    let (lo, hi) = (anum(mm, "min").unwrap_or(0.0) as f32, anum(mm, "max").unwrap_or(1.0) as f32);
    let span = if hi > lo { hi - lo } else { 1.0 };
    let (mut a, mut b) = (json_f(current, 0, lo), json_f(current, 1, hi));
    let (ta, tb) = (((a - lo) / span).clamp(0.0, 1.0), ((b - lo) / span).clamp(0.0, 1.0));
    let mut changed = false;
    if abool(mm, "fields") {
        ui::set_next_item_width(54.0);
        if ui::drag_float("##min", &mut a, 0.0, 0.0) {
            changed = true;
        }
        ui::same_line();
    }
    let r = ui::drag_bar("##range", 18.0, move |d| {
        let s = d.size();
        let y = s.y * 0.5;
        d.rect(Vec2::new(0.0, y - 2.0), Vec2::new(s.x, y + 2.0), gui::rgb(0x2A, 0x2A, 0x2A), 2.0, true, 0.0);
        d.rect(Vec2::new(s.x * ta, y - 2.0), Vec2::new(s.x * tb, y + 2.0), gui::rgb(0x3D, 0x7E, 0xC8), 2.0, true, 0.0);
        for t in [ta, tb] {
            let x = (s.x * t).clamp(5.0, (s.x - 5.0).max(5.0));
            d.rect(
                Vec2::new(x - 5.0, y - 6.0),
                Vec2::new(x + 5.0, y + 6.0),
                gui::rgb(0x99, 0x99, 0x99),
                2.0,
                true,
                0.0,
            );
        }
    });
    if let Some(bar) = ui::last_item() {
        bar.set_tooltip(&format!("{} .. {}", json_text(&Json::from(a)), json_text(&Json::from(b))));
    }
    if let Some((frac, press)) = r {
        let v = lo + frac * span;
        // The end the press started on stays the dragged one.
        let key = "minMaxEnd";
        let bar = ui::last_item();
        let end_b = match bar {
            Some(e) if !press => e.user_value(key).and_then(|v| v.as_bool()).unwrap_or(false),
            _ => (v - a).abs() > (v - b).abs() || (v > b),
        };
        if let Some(e) = bar {
            e.set_user_value(key, end_b);
        }
        if end_b {
            b = v.max(a);
        } else {
            a = v.min(b);
        }
        changed = true;
    }
    if abool(mm, "fields") {
        ui::same_line();
        ui::set_next_item_width(54.0);
        if ui::drag_float("##max", &mut b, 0.0, 0.0) {
            changed = true;
        }
    }
    if changed {
        let a2 = a.clamp(lo, hi);
        let b2 = b.clamp(a2, hi);
        *out = serde_json::json!([a2, b2]);
    }
    changed
}

/// Objects of the open scene a reference field accepts: those with one of the `accepts` components (derived types
/// included), any object for GameObject / Transform fields.
fn ref_choices(ty: &str, accepts: &[String]) -> Vec<(ObjectId, String)> {
    if accepts.is_empty() {
        let any = matches!(ty, "" | "GameObject" | "Transform" | "Component");
        return imtk::scene_objects_matching(if any { "GameObject" } else { ty });
    }
    let fit: std::collections::HashSet<ObjectId> =
        accepts.iter().flat_map(|a| imtk::scene_objects_matching(a)).map(|(id, _)| id).collect();
    imtk::scene_objects_matching("GameObject").into_iter().filter(|(id, _)| fit.contains(id)).collect()
}

/// A scene object / component reference (and `.prefab` assets when `f.ref_type == "GameObject"`): accepts
/// hierarchy drops and (for GameObject) Project window prefab drops; a click pings the object or asset.
fn ref_field(f: &ScriptFieldInfo, current: &Json, out: &mut Json, in_asset: bool) -> bool {
    let allow_prefab = true;
    let asset_ref = current.get("$asset").and_then(Json::as_str).unwrap_or("").to_string();
    let id = current.get("$ref").and_then(Json::as_u64).unwrap_or(0);
    let mut value = if allow_prefab && !asset_ref.is_empty() {
        Json::from(asset_ref)
    } else if id != 0 {
        Json::from(id)
    } else {
        Json::Null
    };
    let (t1, t2, t3) = (f.ref_type.clone(), f.ref_type.clone(), f.ref_type.clone());
    let (a1, a3) = (f.ref_accepts.clone(), f.ref_accepts.clone());
    let changed = ui::object_picker(
        "##v",
        &mut value,
        move || {
            let mut choices: Vec<(String, Json)> = if in_asset {
                Vec::new()
            } else {
                ref_choices(&t1, &a1).into_iter().map(|(id, n)| (n, Json::from(id))).collect()
            };
            if allow_prefab
                && let Some(e) = zengine_engine::Engine::current()
                && let Ok(mut db) = e.db().try_borrow_mut()
            {
                for (label, guid) in asset_picker_entries(&mut db, "Prefab") {
                    choices.push((format!("{label} (Prefab)"), Json::from(guid)));
                }
            }
            choices
        },
        move |v| {
            if let Some(g) = v.as_str().filter(|s| !s.is_empty()) {
                if let Some(e) = zengine_engine::Engine::current()
                    && let Ok(mut db) = e.db().try_borrow_mut()
                {
                    return format!("{} (Prefab)", asset_display_name(&mut db, g));
                }
                return format!("{g} (Prefab)");
            }
            let Some(id) = v.as_u64().filter(|i| *i != 0) else { return String::new() };
            let Some(name) = imtk::scene_object_name(id as ObjectId) else { return "Missing".into() };
            if t2.is_empty() || t2 == "GameObject" || t2 == name { name } else { format!("{name} ({t2})") }
        },
        move |p| {
            let kind = p.get("type").and_then(Json::as_str).unwrap_or("");
            if allow_prefab && kind == "asset" {
                let Some(e) = zengine_engine::Engine::current() else { return Json::Null };
                let Ok(db) = e.db().try_borrow() else { return Json::Null };
                return match db.find_by_path(p.get("path").and_then(Json::as_str).unwrap_or("")) {
                    Some(rec) if rec.asset_type == AssetType::Prefab => Json::from(rec.guid.to_string()),
                    _ => Json::Null,
                };
            }
            if in_asset || kind != "gameObject" {
                return Json::Null;
            }
            let id = p.get("id").and_then(Json::as_u64).unwrap_or(0) as ObjectId;
            if ref_choices(&t3, &a3).iter().any(|(i, _)| *i == id) { Json::from(id) } else { Json::Null }
        },
    );
    if let Some(of) = ui::last_item().and_then(|e| e.downcast::<ObjectField>()) {
        of.set_ping(|v| {
            if let Some(g) = v.as_str().filter(|s| !s.is_empty()).map(str::to_string) {
                zengine_editor_core::app::defer(move |a| {
                    let path = a.db().path_from_ref(&g);
                    if !path.is_empty() {
                        a.ping_asset(&path);
                    }
                });
            } else if let Some(id) = v.as_u64().filter(|i| *i != 0) {
                zengine_editor_core::app::defer(move |a| a.ping_object(id as ObjectId));
            }
        });
    }
    if changed {
        if let Some(g) = value.as_str().filter(|s| !s.is_empty()) {
            *out = serde_json::json!({"$asset": g});
        } else {
            *out = serde_json::json!({"$ref": value.as_u64().unwrap_or(0)});
        }
    }
    changed
}

/// A project asset reference: an object field listing the assets of the field's type (and class, for
/// ScriptableObjects), accepting Project window drops; a click shows the asset.
fn asset_field(f: &ScriptFieldInfo, current: &Json, out: &mut Json, ctx: &ValueCtx) -> bool {
    let r = current.get("$asset").and_then(Json::as_str).unwrap_or("").to_string();
    let mut value = if r.is_empty() { Json::Null } else { Json::from(r) };
    let ty = f.asset_type.clone();
    let class = f.asset_class.clone();
    let want_type = zengine_editor_core::panels::settings_uitk::asset_type_for_picker(&ty);
    let is_so = want_type == AssetType::ScriptableObject;
    let (assets, classes): (std::rc::Rc<[(String, String)]>, std::rc::Rc<[zengine_script::ScriptableClass]>) = if is_so
    {
        (ctx.scriptable_assets.clone(), ctx.scriptable_classes.clone())
    } else {
        (std::rc::Rc::from([]), std::rc::Rc::from([]))
    };
    let (ty2, class2, assets2, classes2) = (ty.clone(), class.clone(), assets.clone(), classes.clone());
    let kind = if class.is_empty() { ty.clone() } else { short_class(&class).to_string() };
    let changed = ui::object_picker(
        "##v",
        &mut value,
        move || {
            let Some(e) = zengine_engine::Engine::current() else { return Vec::new() };
            let Ok(mut db) = e.db().try_borrow_mut() else { return Vec::new() };
            let want = zengine_editor_core::panels::settings_uitk::asset_type_for_picker(&ty);
            let mut entries = asset_picker_entries(&mut db, &ty);
            if want == AssetType::ScriptableObject && !class.is_empty() {
                entries.retain(|(_, g)| {
                    let path = db.path_from_ref(g);
                    db.find_by_path(&path).is_some_and(|rec| asset_fits(&assets, &classes, &class, rec, want))
                });
            }
            entries.into_iter().map(|(l, g)| (l, Json::from(g))).collect()
        },
        move |v| {
            let Some(s) = v.as_str().filter(|s| !s.is_empty()) else { return String::new() };
            let Some(e) = zengine_engine::Engine::current() else { return s.to_string() };
            let Ok(mut db) = e.db().try_borrow_mut() else { return s.to_string() };
            format!("{} ({kind})", asset_display_name(&mut db, s))
        },
        move |p| {
            if p.get("type").and_then(Json::as_str) != Some("asset") {
                return Json::Null;
            }
            let Some(e) = zengine_engine::Engine::current() else { return Json::Null };
            let Ok(db) = e.db().try_borrow() else { return Json::Null };
            let want = zengine_editor_core::panels::settings_uitk::asset_type_for_picker(&ty2);
            match db.find_by_path(p.get("path").and_then(Json::as_str).unwrap_or("")) {
                Some(rec) if asset_fits(&assets2, &classes2, &class2, rec, want) => Json::from(rec.guid.to_string()),
                _ => Json::Null,
            }
        },
    );
    if let Some(of) = ui::last_item().and_then(|e| e.downcast::<ObjectField>()) {
        of.set_ping(|v| {
            let Some(g) = v.as_str().filter(|s| !s.is_empty()).map(str::to_string) else { return };
            zengine_editor_core::app::defer(move |a| {
                let path = a.db().path_from_ref(&g);
                if !path.is_empty() {
                    a.ping_asset(&path);
                }
            });
        });
    }
    if changed {
        *out = serde_json::json!({"$asset": value.as_str().unwrap_or("")});
    }
    changed
}

/// "Game.Configs.Balance" -> "Balance".
fn short_class(name: &str) -> &str {
    name.rsplit(['.', '+']).next().unwrap_or(name)
}

// ------------------------------------------------------------------ structs and lists

fn struct_object_ref<'a>(f: &'a ScriptFieldInfo, current: &'a Json) -> &'a Json {
    static EMPTY_OBJ: std::sync::LazyLock<Json> = std::sync::LazyLock::new(|| Json::Object(Default::default()));
    if current.is_object() {
        current
    } else if f.value.is_object() {
        &f.value
    } else {
        &EMPTY_OBJ
    }
}

/// The fields of a nested struct; `[HideLabel]` draws them inline, without a foldout.
fn draw_struct(
    f: &ScriptFieldInfo,
    o: &Opts,
    current: &Json,
    out: &mut Json,
    root: &Json,
    key: &str,
    ctx: &ValueCtx,
) -> bool {
    let open = match o.label {
        None => true,
        Some(label) => {
            let open = foldout(label, &format!("{}{key}", ctx.scope), false, true);
            if !f.tooltip.is_empty() && ui::is_item_hovered() {
                ui::set_tooltip(&f.tooltip);
            }
            open
        }
    };
    if !open {
        return false;
    }
    let obj_ref = struct_object_ref(f, current);
    let members: Vec<Member> = f.fields.iter().map(Member::Field).collect();
    let mut edits = Vec::new();
    draw_members(&members, obj_ref, root, key, ctx, &mut edits);
    if o.label.is_some() {
        ui::tree_pop();
    }
    if edits.is_empty() {
        return false;
    }
    let mut obj = obj_ref.clone();
    for (name, v) in edits {
        obj[name.as_str()] = v;
    }
    *out = obj;
    true
}

/// The label of a list element: the struct's label field ("" / `[ListDrawerSettings(ListElementLabelName)]`: the
/// first string field) when it is set, else "Element i".
fn element_label(elem: &ScriptFieldInfo, item: &Json, i: usize, label_field: Option<&str>) -> String {
    if elem.ty == "struct" {
        let name = match label_field {
            Some(n) if !n.is_empty() => Some(n),
            _ => elem.fields.iter().find(|c| c.ty == "string").map(|c| c.name.as_str()),
        };
        if let Some(s) = name.and_then(|n| item.get(n)).and_then(Json::as_str).filter(|s| !s.trim().is_empty()) {
            return s.to_string();
        }
    }
    format!("Element {i}")
}

/// A list: a foldout with the size, the elements (an index, the value and a menu each) and add / remove buttons;
/// `[TableList]` shows struct elements as a table, `[ListDrawerSettings]` tunes it.
fn draw_list(
    f: &ScriptFieldInfo,
    o: &Opts,
    current: &Json,
    out: &mut Json,
    root: &Json,
    key: &str,
    ctx: &ValueCtx,
) -> bool {
    let elem = &f.element[0];
    let settings = o.insp.get("list").unwrap_or(&NULL);
    let table = o.insp.get("table").filter(|_| elem.ty == "struct" && !elem.fields.is_empty());
    let read_only = abool(settings, "readOnly") || table.is_some_and(|t| abool(t, "readOnly"));
    let index_labels = match table {
        Some(t) => abool(t, "indexLabels"),
        None => settings.get("indexLabels").and_then(Json::as_bool).unwrap_or(true),
    };
    let per_page = anum(settings, "perPage").or_else(|| table.and_then(|t| anum(t, "perPage"))).unwrap_or(0.0) as usize;
    let per_page = if per_page > 0 { per_page } else { 50 };
    let slice: &[Json] = current.as_array().map_or(&[], Vec::as_slice);
    let mut items_owned: Option<Vec<Json>> = None;
    let mut changed = false;

    // Header: fold arrow, label and the size.
    let fkey = format!("{}{key}", ctx.scope);
    let open = foldout(o.label.unwrap_or(""), &fkey, abool(settings, "expanded"), false);
    if let Some(h) = ui::last_item() {
        h.add_class("sf-list__header");
    }
    if !f.tooltip.is_empty() && ui::is_item_hovered() {
        ui::set_tooltip(&f.tooltip);
    }
    if settings.get("count").and_then(Json::as_bool).unwrap_or(true) {
        ui::same_line();
        ui::set_next_item_width(48.0);
        ui::begin_disabled(read_only);
        let mut n = slice.len() as i32;
        if ui::input_int("##size", &mut n) {
            let n = n.clamp(0, 100000) as usize;
            let items = items_owned.get_or_insert_with(|| slice.to_vec());
            items.truncate(n);
            while items.len() < n {
                // New entries copy the last one.
                let v = items.last().cloned().unwrap_or_else(|| elem.value.clone());
                items.push(v);
            }
            changed = true;
        }
        ui::end_disabled();
        if let Some(s) = ui::last_item() {
            s.add_class("sf-list__size");
            s.set_tooltip("Number of elements");
        }
    }
    if !open {
        if let Some(items) = items_owned
            && changed
        {
            *out = Json::Array(items);
        }
        return changed;
    }

    // Element attributes inherited from the list ([Range] on a float[] limits the elements).
    let mut einsp = serde_json::Map::new();
    if let Some(o) = o.insp.as_object() {
        for k in ELEMENT_ATTRS {
            if let Some(v) = o.get(*k) {
                einsp.insert(k.to_string(), v.clone());
            }
        }
    }
    let einsp = Json::Object(einsp);
    let Some(_) = ui::begin_container(&format!("{key}#items"), "sf-list", true, false) else {
        if let Some(items) = items_owned
            && changed
        {
            *out = Json::Array(items);
        }
        return changed;
    };
    let cur_len = items_owned.as_ref().map_or(slice.len(), Vec::len);
    let pages = cur_len.div_ceil(per_page).max(1);
    let pkey = format!("{fkey}#page");
    let page = index(&pkey).min(pages - 1);
    if pages > 1 {
        ui::text_styled(&format!("Page {} / {}  ({} elements)", page + 1, pages, cur_len), "sf-list__pager");
        ui::same_line();
        if ui::small_button("<##prev") && page > 0 {
            set_index(&pkey, page - 1);
        }
        ui::same_line();
        if ui::small_button(">##next") && page + 1 < pages {
            set_index(&pkey, page + 1);
        }
    }
    if cur_len == 0 {
        ui::text_styled("List is empty", "sf-list__empty");
    }
    let range = page * per_page..((page + 1) * per_page).min(cur_len);
    let mut action: Option<(usize, usize)> = None;
    let menu: &[&str] = &["Move Up", "Move Down", "Duplicate", "", "Remove"];
    if table.is_some() {
        let cols: Vec<&ScriptFieldInfo> = elem.fields.iter().collect();
        let n_cols = cols.len() as i32 + i32::from(index_labels) + i32::from(!read_only);
        if cur_len > 0 && ui::begin_table(&format!("{key}#table"), n_cols) {
            if index_labels {
                ui::table_setup_column("");
            }
            for c in &cols {
                ui::table_setup_column(&label_of(&c.name, &c.inspector, &NULL, root, ctx));
            }
            if !read_only {
                ui::table_setup_column("");
            }
            ui::table_headers_row();
            for i in range.clone() {
                ui::table_next_row();
                if index_labels {
                    ui::table_next_column();
                    ui::text_styled(&i.to_string(), "sf-list__index");
                }
                let item_ref = items_owned.as_deref().unwrap_or(slice);
                let row_ref = struct_object_ref(elem, &item_ref[i]);
                let mut row_edits: Vec<(&str, Json)> = Vec::new();
                for c in &cols {
                    ui::table_next_column();
                    let cur = row_ref.get(&c.name).unwrap_or(&c.value);
                    let mut v = Json::Null;
                    let opts = Opts {
                        label: None,
                        label_width: None,
                        insp: &c.inspector,
                        range: c.has_range.then_some((c.range_min, c.range_max)),
                        min: c.has_min.then_some(c.min_value),
                        enabled: !read_only,
                        top_level: false,
                    };
                    ui::begin_disabled(read_only);
                    let ch = if c.ty == "list" || c.ty == "struct" {
                        ui::text_disabled("...");
                        false
                    } else {
                        draw_value(c, &opts, cur, &mut v, root, &format!("{key}[{i}].{}", c.name), ctx)
                    };
                    ui::end_disabled();
                    if ch {
                        row_edits.push((c.name.as_str(), v));
                    }
                }
                if !read_only {
                    ui::table_next_column();
                    if let Some(a) = ui::menu_button(&format!("##m{i}"), "", "Element", menu) {
                        action = Some((i, a));
                    }
                }
                if !row_edits.is_empty() {
                    let mut row = row_ref.clone();
                    for (name, v) in row_edits {
                        row[name] = v;
                    }
                    let items = items_owned.get_or_insert_with(|| slice.to_vec());
                    items[i] = row;
                    changed = true;
                }
            }
            ui::end_table();
        }
    } else {
        let label_field = settings.get("elementLabel").and_then(Json::as_str);
        for i in range {
            if !read_only {
                if let Some(a) = ui::menu_button(&format!("##m{i}"), "", "Element", menu) {
                    action = Some((i, a));
                }
                ui::same_line();
            }
            let item_ref = &items_owned.as_deref().unwrap_or(slice)[i];
            let label = element_label(elem, item_ref, i, label_field);
            let complex = elem.ty == "struct";
            if index_labels && !complex {
                ui::text_styled(&i.to_string(), "sf-list__index");
                ui::same_line();
            }
            let opts = Opts {
                label: complex.then_some(label.as_str()),
                label_width: None,
                insp: &einsp,
                range: f.has_range.then_some((f.range_min, f.range_max)),
                min: f.has_min.then_some(f.min_value),
                enabled: !read_only,
                top_level: false,
            };
            let mut v = Json::Null;
            ui::begin_disabled(read_only);
            let ch = draw_value(elem, &opts, item_ref, &mut v, root, &format!("{key}[{i}]"), ctx);
            ui::end_disabled();
            if ch {
                let items = items_owned.get_or_insert_with(|| slice.to_vec());
                items[i] = v;
                changed = true;
            }
        }
    }
    if let Some((i, a)) = action {
        let items = items_owned.get_or_insert_with(|| slice.to_vec());
        match a {
            0 if i > 0 => items.swap(i, i - 1),
            1 if i + 1 < items.len() => items.swap(i, i + 1),
            2 => {
                let v = items[i].clone();
                items.insert(i + 1, v);
            }
            4 => {
                items.remove(i);
            }
            _ => {}
        }
        changed = true;
    }
    // Footer: add / remove at the end.
    if !read_only
        && (!abool(settings, "hideAdd") || !abool(settings, "hideRemove"))
        && ui::begin_container(&format!("{key}#footer"), "sf-list__footer", false, true).is_some()
    {
        if !abool(settings, "hideAdd") {
            if ui::small_button("+##add") {
                let items = items_owned.get_or_insert_with(|| slice.to_vec());
                let v = items.last().cloned().unwrap_or_else(|| elem.value.clone());
                items.push(v);
                set_index(&pkey, items.len().saturating_sub(1) / per_page);
                changed = true;
            }
            if let Some(b) = ui::last_item() {
                b.set_tooltip("Add element");
            }
        }
        if !abool(settings, "hideRemove") {
            let empty_now = items_owned.as_ref().map_or(slice.is_empty(), Vec::is_empty);
            ui::begin_disabled(empty_now);
            if ui::small_button("-##remove") && !empty_now {
                let items = items_owned.get_or_insert_with(|| slice.to_vec());
                items.pop();
                changed = true;
            }
            ui::end_disabled();
            if let Some(b) = ui::last_item() {
                b.set_tooltip("Remove the last element");
            }
        }
        ui::end_container();
    }
    ui::end_container();
    if let Some(items) = items_owned
        && changed
    {
        *out = Json::Array(items);
    }
    changed
}

// ------------------------------------------------------------------ entry point

/// Draws the members of a script class: its serialized `fields` with the current `values` (a JSON object) and the
/// `extras` of `inspectorMembers` (buttons, shown values). Returns the edited fields; methods to call are left in
/// `ctx.invoke`.
pub fn draw_script_members(
    fields: &[ScriptFieldInfo],
    extras: &[Json],
    values: &Json,
    ctx: &ValueCtx<'_>,
) -> Vec<(String, Json)> {
    let mut members: Vec<Member> = fields.iter().map(Member::Field).collect();
    members.extend(extras.iter().map(Member::Extra));
    let mut edits = Vec::new();
    draw_members(&members, values, values, "", ctx, &mut edits);
    edits
}
