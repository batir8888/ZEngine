//! Inspector for `.inputactions` assets (C++ `InputActionsEditor.cpp`): action maps, actions, bindings, composites,
//! control schemes; and new Input Actions assets with a default "Player" map. Edits are written to the file at once
//! (`dump(2)` layout, as the C++ editor wrote it).

use serde_json::json;

use zengine_core::{Json, files};

use crate::app::EditorApp;
use crate::imtk::ui;

/// Control paths offered by the binding picker (same names as the runtime's InputControls).
pub fn control_paths() -> Vec<String> {
    let mut p: Vec<String> = [
        "space",
        "enter",
        "escape",
        "tab",
        "backspace",
        "leftShift",
        "leftCtrl",
        "leftAlt",
        "upArrow",
        "downArrow",
        "leftArrow",
        "rightArrow",
    ]
    .iter()
    .map(|k| format!("<Keyboard>/{k}"))
    .collect();
    p.extend(('a'..='z').map(|c| format!("<Keyboard>/{c}")));
    p.extend((0..=9).map(|d| format!("<Keyboard>/{d}")));
    p.extend((1..=12).map(|f| format!("<Keyboard>/f{f}")));
    p.extend(
        ["leftButton", "rightButton", "middleButton", "position", "delta", "scroll"].map(|m| format!("<Mouse>/{m}")),
    );
    p.extend(
        [
            "buttonSouth",
            "buttonEast",
            "buttonWest",
            "buttonNorth",
            "leftShoulder",
            "rightShoulder",
            "leftTrigger",
            "rightTrigger",
            "start",
            "select",
            "leftStick",
            "rightStick",
            "leftStick/x",
            "leftStick/y",
            "rightStick/x",
            "rightStick/y",
            "leftStickPress",
            "rightStickPress",
            "dpad",
            "dpad/up",
            "dpad/down",
            "dpad/left",
            "dpad/right",
        ]
        .map(|g| format!("<Gamepad>/{g}")),
    );
    p
}

fn binding(action: &str, path: &str, groups: &str) -> Json {
    let mut b = json!({"action": action, "path": path});
    if !groups.is_empty() {
        b["groups"] = Json::from(groups);
    }
    b
}

/// A composite binding and its parts (keyboard defaults).
fn add_composite(bindings: &mut Vec<Json>, action: &str, kind: &str) {
    let mut c = binding(action, kind, "");
    c["isComposite"] = Json::from(true);
    bindings.push(c);
    let parts: &[(&str, &str)] = match kind {
        "2DVector" => {
            &[("up", "<Keyboard>/w"), ("down", "<Keyboard>/s"), ("left", "<Keyboard>/a"), ("right", "<Keyboard>/d")]
        }
        "1DAxis" => &[("negative", "<Keyboard>/a"), ("positive", "<Keyboard>/d")],
        _ => &[("modifier", "<Keyboard>/leftCtrl"), ("button", "<Keyboard>/s")],
    };
    for (name, path) in parts {
        let mut p = binding(action, path, "Keyboard");
        p["name"] = Json::from(*name);
        p["isPartOfComposite"] = Json::from(true);
        bindings.push(p);
    }
}

fn s(j: &Json, k: &str) -> String {
    j.get(k).and_then(Json::as_str).unwrap_or("").to_string()
}
fn b(j: &Json, k: &str) -> bool {
    j.get(k).and_then(Json::as_bool).unwrap_or(false)
}
/// `j[k]` as an array (made one when it is not).
fn arr<'a>(j: &'a mut Json, k: &str) -> &'a mut Vec<Json> {
    if !j.get(k).is_some_and(Json::is_array) {
        j[k] = Json::Array(Vec::new());
    }
    j[k].as_array_mut().expect("array")
}

#[derive(Default)]
pub struct State {
    /// The asset being edited, its document and the selected map / action.
    pub path: String,
    pub doc: Json,
    pub map: i32,
    pub action: i32,
}

/// Entry points other modules call (Project window, Inspector).
impl EditorApp {
    /// A new `.inputactions` asset ("PlayerControls" with a Player map: Move, Look, Jump, Fire): its path.
    pub fn create_input_actions_asset(&mut self, folder: &str) -> String {
        let mut db = self.db();
        let rel = db.unique_path(folder, "PlayerControls", ".inputactions");
        let mut bindings = Vec::new();
        add_composite(&mut bindings, "Move", "2DVector");
        bindings.push(binding("Move", "<Gamepad>/leftStick", "Gamepad"));
        if let Some(last) = bindings.last_mut() {
            last["processors"] = Json::from("stickDeadzone");
        }
        bindings.push(binding("Look", "<Mouse>/delta", "Keyboard"));
        bindings.push(binding("Look", "<Gamepad>/rightStick", "Gamepad"));
        bindings.push(binding("Jump", "<Keyboard>/space", "Keyboard"));
        bindings.push(binding("Jump", "<Gamepad>/buttonSouth", "Gamepad"));
        bindings.push(binding("Fire", "<Mouse>/leftButton", "Keyboard"));
        bindings.push(binding("Fire", "<Gamepad>/rightTrigger", "Gamepad"));
        let actions = json!([
            {"name": "Move", "type": "Value", "expectedControlType": "Vector2"},
            {"name": "Look", "type": "Value", "expectedControlType": "Vector2"},
            {"name": "Jump", "type": "Button"},
            {"name": "Fire", "type": "Button"}
        ]);
        let name = std::path::Path::new(&rel).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        let doc = json!({
            "name": name,
            "maps": [{"name": "Player", "actions": actions, "bindings": bindings}],
            "controlSchemes": [
                {"name": "Keyboard", "devices": ["Keyboard", "Mouse"]},
                {"name": "Gamepad", "devices": ["Gamepad"]}
            ]
        });
        let _ = files::write_text_file(db.absolute_path(&rel), &(crate::json_dump(&doc, 2) + "\n"));
        db.refresh();
        rel
    }

    /// The inspector of an Input Actions asset (immediate-mode items); changes are saved at once.
    pub fn draw_input_actions_inspector(&mut self, path: &str) {
        if self.workspace.input_actions_editor.path != path {
            let st = &mut self.workspace.input_actions_editor;
            st.path = path.to_string();
            let text = files::read_text_file(self.engine.db().borrow().absolute_path(path)).unwrap_or_default();
            st.doc = serde_json::from_str::<Json>(&text).ok().filter(Json::is_object).unwrap_or_else(|| json!({}));
            if st.doc.get("maps").is_none() {
                st.doc["maps"] = json!([]);
            }
            if st.doc.get("controlSchemes").is_none() {
                st.doc["controlSchemes"] = json!([]);
            }
            st.map = 0;
            st.action = 0;
        }
        let st = &mut self.workspace.input_actions_editor;
        let mut changed = false;
        ui::text_disabled(&format!("Scripts: InputActionAsset.Load(\"{path}\")"));

        // ---- maps
        ui::separator_text("Action Maps");
        let n_maps = arr(&mut st.doc, "maps").len();
        for i in 0..n_maps {
            if i > 0 {
                ui::same_line();
            }
            let name = st.doc["maps"][i].get("name").and_then(Json::as_str).unwrap_or("Map").to_string();
            if ui::selectable(&format!("{name}##map{i}"), st.map == i as i32) {
                st.map = i as i32;
                st.action = 0;
            }
        }
        ui::same_line();
        if ui::small_button("+##map") {
            let maps = arr(&mut st.doc, "maps");
            maps.push(json!({"name": format!("Map{}", maps.len() + 1), "actions": [], "bindings": []}));
            st.map = maps.len() as i32 - 1;
            changed = true;
        }
        let n_maps = arr(&mut st.doc, "maps").len() as i32;
        if st.map >= n_maps {
            st.map = n_maps - 1;
        }
        if st.map >= 0 {
            let mi = st.map as usize;
            let map = &mut st.doc["maps"][mi];
            let mut map_name = s(map, "name");
            ui::begin_field("Map Name");
            if ui::input_text("##mapname", &mut map_name, 0) {
                map["name"] = Json::from(map_name);
                changed = true;
            }
            if ui::small_button("Delete Map") {
                arr(&mut st.doc, "maps").remove(mi);
                st.map = 0;
                changed = true;
            } else {
                changed |= draw_map(map, &mut st.action);
            }
        }

        // ---- control schemes
        ui::separator_text("Control Schemes");
        let schemes = arr(&mut st.doc, "controlSchemes");
        let mut remove_scheme = None;
        for (si, sc) in schemes.iter_mut().enumerate() {
            if ui::small_button(&format!("x##scheme{si}")) {
                remove_scheme = Some(si);
            }
            ui::same_line();
            let mut n = s(sc, "name");
            ui::set_next_item_width(110.0);
            if ui::input_text(&format!("##sn{si}"), &mut n, 0) {
                sc["name"] = Json::from(n);
                changed = true;
            }
            ui::same_line();
            for dev in ["Keyboard", "Mouse", "Gamepad"] {
                let devs = arr(sc, "devices");
                let mut on = devs.iter().any(|d| d.as_str() == Some(dev));
                ui::same_line();
                if ui::checkbox(&format!("{dev}##{si}"), &mut on) {
                    if on {
                        devs.push(Json::from(dev));
                    } else {
                        devs.retain(|d| d.as_str() != Some(dev));
                    }
                    changed = true;
                }
            }
        }
        if let Some(i) = remove_scheme {
            schemes.remove(i);
            changed = true;
        }
        if ui::small_button("+ Scheme") {
            schemes.push(json!({"name": "Scheme", "devices": []}));
            changed = true;
        }

        if changed {
            let text = crate::json_dump(&self.workspace.input_actions_editor.doc, 2) + "\n";
            let file = self.db().absolute_path(path);
            let _ = files::write_text_file(&file, &text);
        }
    }
}

/// The actions of a map and the selected action's settings and bindings. True when something changed.
fn draw_map(map: &mut Json, selected: &mut i32) -> bool {
    let mut changed = false;
    // ---- actions
    ui::separator_text("Actions");
    let n = arr(map, "actions").len();
    arr(map, "bindings");
    for a in 0..n {
        let name = s(&map["actions"][a], "name");
        if ui::selectable(&format!("{name}##action{a}"), *selected == a as i32) {
            *selected = a as i32;
        }
    }
    if ui::small_button("+ Action") {
        let actions = arr(map, "actions");
        actions.push(json!({"name": format!("Action{}", actions.len() + 1), "type": "Button"}));
        *selected = actions.len() as i32 - 1;
        changed = true;
    }
    let n = map["actions"].as_array().map_or(0, Vec::len) as i32;
    if *selected < 0 || *selected >= n {
        return changed;
    }
    let ai = *selected as usize;
    let old_name = s(&map["actions"][ai], "name");
    let mut name = old_name.clone();
    ui::separator_text(&format!("Action: {old_name}"));
    ui::begin_field("Name");
    if ui::input_text("##an", &mut name, 0) && !name.is_empty() {
        map["actions"][ai]["name"] = Json::from(name.clone());
        for b in arr(map, "bindings").iter_mut() {
            if s(b, "action") == old_name {
                b["action"] = Json::from(name.clone());
            }
        }
        changed = true;
    } else {
        name = old_name.clone();
    }
    const TYPES: [&str; 3] = ["Value", "Button", "PassThrough"];
    const CONTROLS: [&str; 3] = ["Button", "Axis", "Vector2"];
    {
        let act = &mut map["actions"][ai];
        let t = act.get("type").and_then(Json::as_str).unwrap_or("Button").to_string();
        let ct = act.get("expectedControlType").and_then(Json::as_str).unwrap_or("Button").to_string();
        let mut ti = match t.as_str() {
            "Value" => 0,
            "PassThrough" => 2,
            _ => 1,
        };
        let mut ci = match ct.as_str() {
            "Axis" => 1,
            "Vector2" => 2,
            _ => 0,
        };
        ui::begin_field("Action Type");
        if ui::combo("##at", &mut ti, &TYPES) {
            act["type"] = Json::from(TYPES[ti.clamp(0, 2) as usize]);
            changed = true;
        }
        ui::begin_field("Control Type");
        if ui::combo("##ct", &mut ci, &CONTROLS) {
            act["expectedControlType"] = Json::from(CONTROLS[ci.clamp(0, 2) as usize]);
            changed = true;
        }
        let (mut inter, mut proc_) = (s(act, "interactions"), s(act, "processors"));
        ui::begin_field("Interactions");
        if ui::input_text("##ai", &mut inter, 0) {
            act["interactions"] = Json::from(inter);
            changed = true;
        }
        if ui::is_item_hovered() {
            ui::set_tooltip("press | hold(duration=0.4) | tap(duration=0.2)");
        }
        ui::begin_field("Processors");
        if ui::input_text("##ap", &mut proc_, 0) {
            act["processors"] = Json::from(proc_);
            changed = true;
        }
        if ui::is_item_hovered() {
            ui::set_tooltip("invert; scale(factor=2); normalize; clamp(min=0,max=1); stickDeadzone; axisDeadzone");
        }
    }

    // ---- bindings of the action
    ui::separator_text("Bindings");
    let paths = control_paths();
    let bindings = arr(map, "bindings");
    let mut remove_at = None;
    for (bi, bd) in bindings.iter_mut().enumerate() {
        if s(bd, "action") != name {
            continue;
        }
        let part = b(bd, "isPartOfComposite");
        let composite = b(bd, "isComposite");
        if part {
            ui::indent(18.0);
        }
        if ui::small_button(&format!("x##b{bi}")) {
            remove_at = Some(bi);
        }
        ui::same_line();
        if composite {
            ui::text(&format!("{} (composite)", s(bd, "path")));
        } else {
            if part {
                ui::text(&s(bd, "name"));
                ui::same_line();
            }
            let p = s(bd, "path");
            ui::set_next_item_width(170.0);
            if ui::begin_combo(&format!("##path{bi}"), &p) {
                for c in &paths {
                    if ui::selectable(c, *c == p) {
                        bd["path"] = Json::from(c.clone());
                        changed = true;
                    }
                }
                ui::end_combo();
            }
            ui::same_line();
            let mut groups = s(bd, "groups");
            ui::set_next_item_width(80.0);
            if ui::input_text(&format!("##groups{bi}"), &mut groups, 0) {
                bd["groups"] = Json::from(groups);
                changed = true;
            }
            if ui::is_item_hovered() {
                ui::set_tooltip("Control schemes (';'-separated)");
            }
            let mut bp = s(bd, "processors");
            ui::same_line();
            ui::set_next_item_width(-1.0);
            if ui::input_text(&format!("##bp{bi}"), &mut bp, 0) {
                bd["processors"] = Json::from(bp);
                changed = true;
            }
            if ui::is_item_hovered() {
                ui::set_tooltip("Processors of this binding");
            }
        }
        if part {
            ui::unindent(18.0);
        }
    }
    if let Some(at) = remove_at {
        // Removing a composite removes its parts.
        let mut end = at + 1;
        if b(&bindings[at], "isComposite") {
            while end < bindings.len() && b(&bindings[end], "isPartOfComposite") {
                end += 1;
            }
        }
        bindings.drain(at..end);
        changed = true;
    }
    if ui::small_button("+ Binding") {
        bindings.push(binding(&name, "<Keyboard>/space", ""));
        changed = true;
    }
    ui::same_line();
    if ui::begin_combo("##addcomp", "+ Composite") {
        for k in ["2DVector", "1DAxis", "ButtonWithOneModifier"] {
            if ui::selectable(k, false) {
                add_composite(bindings, &name, k);
                changed = true;
            }
        }
        ui::end_combo();
    }
    if ui::small_button("Delete Action") {
        bindings.retain(|bd| s(bd, "action") != name);
        arr(map, "actions").remove(ai);
        *selected = 0;
        changed = true;
    }
    changed
}
