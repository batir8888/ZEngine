//! UI Toolkit for C# scripts (port of UITKBridge.cpp): element handles, properties, styles, queries, events and
//! list views, exposed as the "uitk.*" services of `engine_call`.
//!
//! Elements are addressed by their handle numbers. Elements scripts create, and elements they detach, are kept in a
//! per-thread table until they are added to a tree or released ([`reset`] drops the rest when play mode ends).
//! Events and ListView callbacks call into managed code synchronously (`ScriptSystem::call`), so C# handlers can
//! stop propagation; no engine borrow is held while they run.

use std::cell::RefCell;
use std::collections::HashMap;

use serde_json::json;
use zengine_core::Json;
use zengine_math::Vec2;
use zengine_render::UiDrawData;
use zengine_ui::uitk::{
    DropdownField, Element, Event, EventType, Key, Label, ListView, Owned, PickingMode, ProgressBar, RadioButtonGroup,
    Rect, ScrollView, Slider, TextField, VisualElement, VisualTreeAsset, create_element, load_style_sheet,
};

use super::id_of;
use super::services::{Reply, dump};
use crate::Engine;

/// BinaryOp 20. Return 0 for an unsupported operation, 1 for success, 2 for a positive class test.
/// Text reads return the full byte count including the terminator, like other large replies.
pub(super) fn fast(handle: u32, action: u32, a: &str, b: &str, reply: &Reply) -> i32 {
    let Some(el) = Element::from_handle(handle) else { return 0 };
    match action {
        0 => return el.with_label_text(|text| reply.large(text)).unwrap_or(0),
        1 if el.is_text_element() => el.set_text(a),
        2 => el.add_class(a),
        3 => el.remove_class(a),
        4 => el.toggle_class(a),
        5 => return 1 + i32::from(el.has_class(a)),
        6 => el.set_style(a, b),
        _ => return 0,
    }
    1
}

/// Elements created by scripts and not (yet) in a tree.
#[derive(Default)]
struct Orphans(HashMap<u32, Owned>);

impl Drop for Orphans {
    /// At thread exit the element registry may already be gone: what is left is not destroyed (the process or
    /// thread is ending; [`reset`] destroys them normally).
    fn drop(&mut self) {
        for (_, e) in self.0.drain() {
            e.into_handle();
        }
    }
}

thread_local! {
    static ORPHANS: RefCell<Orphans> = RefCell::new(Orphans::default());
}

/// Releases the elements scripts created and never attached (C++ `UITKBridgeReset`).
pub fn reset() {
    let orphans = ORPHANS.try_with(|o| std::mem::take(&mut o.borrow_mut().0)).unwrap_or_default();
    drop(orphans); // destroyed outside the table borrow (destruction may run callbacks)
}

fn keep(e: Owned) -> u32 {
    let h = e.handle().handle();
    let old = ORPHANS.with(|o| o.borrow_mut().0.insert(h, e));
    drop(old);
    h
}

fn take(h: u32) -> Option<Owned> {
    ORPHANS.with(|o| o.borrow_mut().0.remove(&h))
}

/// Event names in `EventType` order (C++ `kEventNames`).
const EVENTS: [(&str, EventType); 20] = [
    ("PointerDown", EventType::PointerDown),
    ("PointerUp", EventType::PointerUp),
    ("PointerMove", EventType::PointerMove),
    ("PointerEnter", EventType::PointerEnter),
    ("PointerLeave", EventType::PointerLeave),
    ("Click", EventType::Click),
    ("Wheel", EventType::Wheel),
    ("KeyDown", EventType::KeyDown),
    ("KeyUp", EventType::KeyUp),
    ("TextInput", EventType::TextInput),
    ("FocusIn", EventType::FocusIn),
    ("FocusOut", EventType::FocusOut),
    ("Change", EventType::Change),
    ("AttachToPanel", EventType::AttachToPanel),
    ("DetachFromPanel", EventType::DetachFromPanel),
    ("GeometryChanged", EventType::GeometryChanged),
    ("ContextClick", EventType::ContextClick),
    ("Submit", EventType::Submit),
    ("DragUpdated", EventType::DragUpdated),
    ("DragPerform", EventType::DragPerform),
];

fn event_name(ty: EventType) -> &'static str {
    EVENTS.iter().find(|(_, t)| *t == ty).map_or("", |(n, _)| n)
}

fn event_index(ty: EventType) -> i32 {
    EVENTS.iter().position(|(_, t)| *t == ty).map_or(-1, |i| i as i32)
}

/// ZEngine.KeyCode values (Win32 virtual keys).
fn key_code(k: Key) -> i32 {
    match k {
        Key::Tab => 9,
        Key::Backspace => 8,
        Key::Enter => 13,
        Key::Escape => 27,
        Key::Space => 32,
        Key::PageUp => 33,
        Key::PageDown => 34,
        Key::End => 35,
        Key::Home => 36,
        Key::Left => 37,
        Key::Up => 38,
        Key::Right => 39,
        Key::Down => 40,
        Key::Delete => 46,
        Key::A => 65,
        Key::B => 66,
        Key::C => 67,
        Key::D => 68,
        Key::E => 69,
        Key::F => 70,
        Key::G => 71,
        Key::H => 72,
        Key::I => 73,
        Key::J => 74,
        Key::K => 75,
        Key::L => 76,
        Key::M => 77,
        Key::N => 78,
        Key::O => 79,
        Key::P => 80,
        Key::Q => 81,
        Key::R => 82,
        Key::S => 83,
        Key::T => 84,
        Key::U => 85,
        Key::V => 86,
        Key::W => 87,
        Key::X => 88,
        Key::Y => 89,
        Key::Z => 90,
        Key::F2 => 113,
        Key::LeftBracket => 219,
        Key::RightBracket => 221,
        Key::None => 0,
    }
}

fn rect_json(r: Rect) -> Json {
    json!([r.x, r.y, r.w, r.h])
}

/// A C# callback for `ty` on `el` (registered once per type and phase).
fn hook_event(el: Element, ty: EventType, trickle: bool) {
    let key = format!("__cs_{}{}", event_name(ty), if trickle { "_t" } else { "" });
    if el.user_value(&key).is_some() {
        return;
    }
    let handle = el.handle();
    let ev_idx = event_index(ty);
    let id = el.register_callback_ex(ty, trickle, move |ev: &mut Event| {
        let Some(engine) = Engine::current() else { return };
        let scripts = engine.scripts();
        if !scripts.ready() {
            return;
        }
        let _outer = zengine_platform::profile!("Scripts.UIToolkit");
        let (data, prev_str, new_str) = {
            let _marshal = zengine_platform::profile!("Scripts.UIToolkit.Marshal");
            let rect = if ty == EventType::GeometryChanged
                && let Some(t) = ev.target
            {
                let r = t.layout();
                [r.x, r.y, r.w, r.h]
            } else {
                [0.0; 4]
            };
            let data = zengine_script::interop::UitkEventData {
                handle,
                target: ev.target.map_or(0, |t| t.handle()),
                event_type: ev_idx,
                phase: ev.phase,
                button: ev.button,
                clicks: ev.click_count,
                mods: ev.modifiers as i32,
                key: key_code(ev.key),
                character: ev.character,
                trickle: i32::from(trickle),
                pos: [ev.position.x, ev.position.y],
                local: [ev.local_position.x, ev.local_position.y],
                delta: [ev.delta.x, ev.delta.y],
                rect,
            };
            let (prev_str, new_str) = if ty == EventType::Change {
                (Some(ev.previous_value.to_string()), Some(ev.new_value.to_string()))
            } else {
                (None, None)
            };
            (data, prev_str, new_str)
        };
        let fast = {
            let _handler = zengine_platform::profile!("Scripts.UIToolkit.Handler");
            scripts.dispatch_uitk_event(&data, prev_str.as_deref(), new_str.as_deref())
        };
        if let Some(flags) = fast {
            if (flags & 1) != 0 {
                ev.stop_propagation();
            }
            if (flags & 2) != 0 {
                ev.prevent_default();
            }
            return;
        }
        // Fallback for older managed assemblies without `ManagedApi::uitk_event`.
        let j = {
            let _marshal = zengine_platform::profile!("Scripts.UIToolkit.Marshal");
            let mut j = json!({
                "cmd": "uitkEvent", "h": handle, "type": event_name(ty), "target": ev.target.map_or(0, |t| t.handle()),
                "phase": ev.phase, "pos": [ev.position.x, ev.position.y], "local": [ev.local_position.x, ev.local_position.y],
                "delta": [ev.delta.x, ev.delta.y], "button": ev.button, "clicks": ev.click_count, "mods": ev.modifiers,
                "key": key_code(ev.key), "char": ev.character, "trickle": trickle,
            });
            if ty == EventType::Change {
                j["prev"] = ev.previous_value.clone();
                j["new"] = ev.new_value.clone();
            }
            if ty == EventType::GeometryChanged
                && let Some(t) = ev.target
            {
                j["rect"] = rect_json(t.layout());
            }
            j
        };
        let r = {
            let _handler = zengine_platform::profile!("Scripts.UIToolkit.Handler");
            scripts.call(&j)
        };
        if r.get("stop").and_then(Json::as_bool) == Some(true) {
            ev.stop_propagation();
        }
        if r.get("prevent").and_then(Json::as_bool) == Some(true) {
            ev.prevent_default();
        }
    });
    el.set_user_value(&key, id);
}

fn resolved_style(el: Element, p: &str) -> Json {
    let s = el.style();
    let col = |c: zengine_math::Color| json!([c.r, c.g, c.b, c.a]);
    let l = el.layout();
    match p {
        "width" => json!(l.w),
        "height" => json!(l.h),
        "left" => json!(l.x),
        "top" => json!(l.y),
        "opacity" => json!(s.opacity),
        "color" => col(s.color),
        "backgroundColor" => col(s.background),
        "fontSize" => json!(s.font_size),
        "display" => json!(if s.display_none { "None" } else { "Flex" }),
        "visibility" => json!(if s.hidden { "Hidden" } else { "Visible" }),
        "rotate" => json!(s.rotate),
        "scale" => json!([s.scale.x, s.scale.y]),
        "flexGrow" => json!(s.flex_grow),
        _ => Json::Null,
    }
}

fn entry(e: Element) -> Json {
    json!([e.handle(), e.type_name()])
}

fn ints(v: &Json) -> Vec<i32> {
    v.as_array().map(|a| a.iter().map(|x| x.as_i64().unwrap_or(0) as i32).collect()).unwrap_or_default()
}

fn int(v: &Json) -> i32 {
    v.as_i64().or_else(|| v.as_f64().map(|f| f as i64)).unwrap_or(0) as i32
}

/// A script ListView: rows made and bound by C# (`uitkMakeItem`, `uitkBindItem`), selection reported back.
fn script_list_view(lv: zengine_ui::uitk::Handle<ListView>) {
    let h = lv.handle();
    let call = |j: Json| Engine::current().map_or(Json::Null, |e| e.scripts().call(&j));
    lv.set_make_item(move || {
        let item = Engine::current().and_then(|e| e.scripts().uitk_list_op(0, h, 0, 0, &[])).unwrap_or_else(|| {
            call(json!({"cmd": "uitkMakeItem", "h": h})).get("e").and_then(Json::as_u64).unwrap_or(0) as u32
        });
        take(item).unwrap_or_else(|| Label::new("").upcast())
    });
    lv.set_bind_item(move |item: Element, index: i32| {
        if Engine::current().and_then(|e| e.scripts().uitk_list_op(1, h, item.handle(), index, &[])).is_none() {
            call(json!({"cmd": "uitkBindItem", "h": h, "e": item.handle(), "i": index}));
        }
    });
    lv.set_on_selection_changed(move |sel: &[i32]| {
        if Engine::current().and_then(|e| e.scripts().uitk_list_op(2, h, 0, 0, sel)).is_none() {
            call(json!({"cmd": "uitkSelection", "h": h, "sel": sel, "chosen": false}));
        }
    });
    lv.set_on_items_chosen(move |sel: &[i32]| {
        if Engine::current().and_then(|e| e.scripts().uitk_list_op(3, h, 0, 0, sel)).is_none() {
            call(json!({"cmd": "uitkSelection", "h": h, "sel": sel, "chosen": true}));
        }
    });
    lv.rebuild();
}

/// The "uitk.*" services. `k` is the element handle (or the document / type / asset for the creating calls).
pub(super) fn service(eng: &Engine, s: &str, k: &str, v: &str, r: &Reply) -> i32 {
    let json_reply = |j: &Json| r.large(&dump(j));

    match s {
        "uitk.docRoot" => {
            // UIDocument component id -> root element.
            let doc = id_of(k);
            let mut root = zengine_ui::document_root(doc);
            if root.is_none() {
                // Not drawn yet this frame: build once so the tree exists.
                let mut scratch = UiDrawData::default();
                eng.build_ui(eng.screen_width.get().max(1), eng.screen_height.get().max(1), &mut scratch);
                root = zengine_ui::document_root(doc);
            }
            return r.num(root.map_or(0.0, |e| e.handle() as f32));
        }
        "uitk.create" => {
            let el = create_element(k).unwrap_or_else(|| VisualElement::new().upcast());
            return r.num(keep(el) as f32);
        }
        "uitk.cloneAsset" => {
            // Project path -> a new TemplateContainer.
            let owned = {
                let db = eng.db().borrow();
                let Some(a) = VisualTreeAsset::load(&db, k) else { return r.num(0.0) };
                a.instantiate(Some(&db)).upcast()
            };
            return r.num(keep(owned) as f32);
        }
        _ => {}
    }
    let Some(el) = Element::from_handle(id_of(k)) else { return 0 };
    match s {
        "uitk.type" => r.large(el.type_name()),
        "uitk.release" => {
            if el.parent().is_none() {
                drop(take(el.handle()));
            }
            r.num(1.0)
        }
        "uitk.add" | "uitk.insert" => {
            // v = "child [index]"
            let mut it = v.split_whitespace();
            let ch = it.next().map_or(0, id_of);
            let index = it.next().and_then(super::parse_int_prefix).unwrap_or(-1);
            let Some(child) = Element::from_handle(ch) else { return r.num(0.0) };
            if child == el || child.is_ancestor_of(el) {
                return r.num(0.0);
            }
            let Some(owned) = take(ch).or_else(|| child.remove_from_hierarchy()) else { return r.num(0.0) };
            if s == "uitk.insert" {
                el.insert(usize::try_from(index).unwrap_or(usize::MAX), owned);
            } else {
                el.add(owned);
            }
            r.num(1.0)
        }
        "uitk.remove" => {
            // Detach (keeps the element alive for the script).
            if let Some(owned) = el.remove_from_hierarchy() {
                keep(owned);
            }
            r.num(1.0)
        }
        "uitk.clear" => {
            el.clear();
            r.num(1.0)
        }
        "uitk.children" => {
            // v: "content" (default) or "hierarchy"
            let c = if v == "hierarchy" { el } else { el.content_container() };
            json_reply(&Json::Array(c.children().into_iter().map(entry).collect()))
        }
        "uitk.parent" => {
            // The logical parent: the element whose content container holds `el`.
            let mut p = el.parent();
            if let Some(x) = p
                && let Some(pp) = x.parent()
                && pp.content_container() == x
            {
                p = Some(pp);
            }
            json_reply(&p.map_or(Json::Null, entry))
        }
        "uitk.query" => {
            // v = {"name","class","type"}
            let q: Json = serde_json::from_str(v).unwrap_or(Json::Null);
            let field = |n: &str| q.get(n).and_then(Json::as_str).unwrap_or("").to_owned();
            let found = el.query(&field("name"), &field("class"), &field("type"));
            json_reply(&Json::Array(found.into_iter().filter(|f| *f != el).map(entry).collect()))
        }
        "uitk.class" => {
            // v = "+name" add, "-name" remove, "~name" toggle, "?name" test
            if v.len() < 2 || !v.is_char_boundary(1) {
                return r.num(0.0);
            }
            let c = &v[1..];
            match &v[..1] {
                "+" => el.add_class(c),
                "-" => el.remove_class(c),
                "~" => el.toggle_class(c),
                _ => {}
            }
            r.num(if el.has_class(c) { 1.0 } else { 0.0 })
        }
        "uitk.focus" => {
            if v == "0" {
                el.blur();
            } else {
                el.focus();
            }
            r.num(if el.has_focus() { 1.0 } else { 0.0 })
        }
        "uitk.on" => {
            // v = event name, optionally "|trickle"
            let (name, trickle) = match v.find('|') {
                Some(b) => (&v[..b], &v[b + 1..] == "trickle"),
                None => (v, false),
            };
            match EVENTS.iter().find(|(n, _)| *n == name) {
                Some(&(_, ty)) => {
                    hook_event(el, ty, trickle);
                    r.num(1.0)
                }
                None => r.num(0.0),
            }
        }
        "uitk.clone" => {
            // CloneTree of a UXML path into `el`.
            let db = eng.db().borrow();
            let a = VisualTreeAsset::load(&db, v);
            if let Some(a) = &a {
                a.clone_tree(Some(&db), el);
            }
            r.num(if a.is_some() { 1.0 } else { 0.0 })
        }
        "uitk.styleSheet" => {
            // "+path" / "-path"
            if v.len() < 2 || !v.is_char_boundary(1) {
                return r.num(0.0);
            }
            let Some(sheet) = load_style_sheet(&eng.db().borrow(), &v[1..]) else { return r.num(0.0) };
            if v.starts_with('+') {
                el.add_style_sheet(sheet);
            } else {
                el.remove_style_sheet(&sheet);
            }
            r.num(1.0)
        }
        "uitk.listView" => {
            // Enables script-driven rows (makeItem / bindItem in C#).
            let Some(lv) = el.downcast::<ListView>() else { return r.num(0.0) };
            script_list_view(lv);
            r.num(1.0)
        }
        "uitk.get" => json_reply(&get(el, v)),
        "uitk.set" => {
            // v = {"k": property, "v": value}
            let q: Json = serde_json::from_str(v).unwrap_or(Json::Null);
            if !q.is_object() {
                return r.num(0.0);
            }
            let p = q.get("k").and_then(Json::as_str).unwrap_or("").to_owned();
            let val = q.get("v").cloned().unwrap_or(Json::Null);
            r.num(if set(el, &p, &val) { 1.0 } else { 0.0 })
        }
        _ => 0,
    }
}

fn get(el: Element, p: &str) -> Json {
    match p {
        "name" => return json!(el.name()),
        "text" => return if el.is_text_element() { json!(el.text()) } else { Json::Null },
        "tooltip" => return json!(el.tooltip()),
        "classes" => return json!(el.classes()),
        "enabledSelf" => return json!(el.enabled_self()),
        "enabledInHierarchy" => return json!(el.enabled_in_hierarchy()),
        "focusable" => return json!(el.focusable()),
        "tabIndex" => return json!(el.tab_index()),
        "pickingMode" => return json!(if el.picking_mode() == PickingMode::Ignore { 1 } else { 0 }),
        "bindingPath" => return json!(el.binding_path()),
        "viewDataKey" => return json!(el.view_data_key()),
        "value" => return el.get_value_json(),
        "layout" => return rect_json(el.layout()),
        "worldBound" => return rect_json(el.world_bound()),
        "contentRect" => return rect_json(el.content_rect()),
        "inlineStyle" => return json!(el.inline_style_text()),
        "focused" => return json!(el.has_focus()),
        "label" => return if el.label_element().is_some() { json!(el.label()) } else { Json::Null },
        _ => {}
    }
    if let Some(rest) = p.strip_prefix("resolved.") {
        return resolved_style(el, rest);
    }
    if let Some(d) = el.downcast::<DropdownField>() {
        match p {
            "choices" => return json!(d.choices()),
            "index" => return json!(d.index()),
            _ => {}
        }
    }
    if let Some(sl) = el.downcast::<Slider>() {
        match p {
            "lowValue" => return json!(sl.low_value()),
            "highValue" => return json!(sl.high_value()),
            _ => {}
        }
    }
    if let Some(pb) = el.downcast::<ProgressBar>() {
        match p {
            "lowValue" => return json!(pb.kind().low_value.get()),
            "highValue" => return json!(pb.kind().high_value.get()),
            "title" => return json!(pb.title().el().text()),
            _ => {}
        }
    }
    if let Some(lv) = el.downcast::<ListView>() {
        match p {
            "selection" => return json!(lv.selected_indices()),
            "itemCount" => return json!(lv.item_count()),
            _ => {}
        }
    }
    if let Some(sv) = el.downcast::<ScrollView>()
        && p == "scrollOffset"
    {
        let o = sv.scroll_offset();
        return json!([o.x, o.y]);
    }
    if let Some(tf) = el.downcast::<TextField>() {
        let input = tf.input();
        match p {
            "multiline" => return json!(input.kind().multiline.get()),
            "password" => return json!(input.kind().password.get()),
            _ => {}
        }
    }
    Json::Null
}

/// Returns false when the property is unknown (no UXML attribute of that name either).
fn set(el: Element, p: &str, val: &Json) -> bool {
    let text = || match val {
        Json::String(s) => s.clone(),
        other => dump(other),
    };
    match p {
        "name" => el.set_name(&text()),
        "text" => {
            if el.is_text_element() {
                el.set_text(&text());
            } else {
                el.set_attribute("text", &text());
            }
        }
        "tooltip" => el.set_tooltip(&text()),
        "enabled" => el.set_enabled(val.as_bool() == Some(true)),
        "focusable" => el.set_focusable(val.as_bool() == Some(true)),
        "tabIndex" => el.set_tab_index(if val.is_number() { int(val) } else { 0 }),
        "pickingMode" => el.set_picking_mode(if val.is_number() && int(val) == 1 {
            PickingMode::Ignore
        } else {
            PickingMode::Position
        }),
        "bindingPath" => el.set_binding_path(&text()),
        "viewDataKey" => el.set_view_data_key(&text()),
        "value" => el.set_value_json(val, true),
        "valueNoNotify" => el.set_value_json(val, false),
        "inlineStyle" => el.set_inline_style(&text()),
        "label" => {
            if el.label_element().is_some() {
                el.set_label(&text());
            }
        }
        "itemCount" => {
            if let Some(lv) = el.downcast::<ListView>() {
                lv.set_item_count(int(val));
            }
        }
        "refreshItems" => {
            if let Some(lv) = el.downcast::<ListView>() {
                lv.refresh_items();
            }
        }
        "rebuild" => {
            if let Some(lv) = el.downcast::<ListView>() {
                lv.rebuild();
            }
        }
        "selection" => {
            if let Some(lv) = el.downcast::<ListView>()
                && val.is_array()
            {
                lv.set_selection(&ints(val), true);
            }
        }
        "scrollToItem" => {
            if let Some(lv) = el.downcast::<ListView>() {
                lv.scroll_to_item(int(val));
            }
        }
        "scrollOffset" => {
            if let Some(sv) = el.downcast::<ScrollView>()
                && let Some(a) = val.as_array()
            {
                let f = |i: usize| a.get(i).and_then(Json::as_f64).unwrap_or(0.0) as f32;
                sv.set_scroll_offset(Vec2::new(f(0), f(1)));
            }
        }
        "choices" => {
            let choices: Vec<String> = val
                .as_array()
                .map(|a| a.iter().map(|x| x.as_str().unwrap_or("").to_owned()).collect())
                .unwrap_or_default();
            if let Some(d) = el.downcast::<DropdownField>() {
                d.set_choices(choices);
            } else if let Some(rb) = el.downcast::<RadioButtonGroup>() {
                rb.set_choices(&choices);
            }
        }
        "index" => {
            if let Some(d) = el.downcast::<DropdownField>() {
                d.set_index(int(val), true);
            }
        }
        "title" => {
            if let Some(pb) = el.downcast::<ProgressBar>() {
                pb.set_title(&text());
            }
        }
        _ if let Some(prop) = p.strip_prefix("style.") => el.set_style(prop, &text()),
        _ => {
            if !el.set_attribute(p, &text()) {
                return false; // any UXML attribute (low-value, multiline, ...)
            }
        }
    }
    true
}
