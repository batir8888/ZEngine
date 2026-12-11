//! Shortcuts (key combos, bindings, profiles, conflicts), the undo stack and the menu adapter.

use std::cell::RefCell;
use std::rc::Rc;

use serde_json::json;
use zengine_editor::app::{Args, EditorApp};
use zengine_editor::gui::{self, key};
use zengine_editor::menu;
use zengine_editor::shortcuts::{KeyCombo, ScriptMenuItem, key_name};
use zengine_editor::undo::UndoStack;

#[test]
fn key_combos_parse_and_print() {
    let k = KeyCombo::parse("Ctrl+Shift+S");
    assert_eq!(k, KeyCombo::new(gui::letter('S'), true, true, false));
    assert_eq!(k.to_text(), "Ctrl+Shift+S");
    assert_eq!(KeyCombo::parse("ctrl+alt+p").to_text(), "Ctrl+Alt+P");
    assert_eq!(KeyCombo::parse("F5").key, gui::function(5));
    assert_eq!(KeyCombo::parse("Del").key, key::DELETE);
    assert_eq!(KeyCombo::parse("Esc").key, key::ESCAPE);
    assert_eq!(KeyCombo::parse("Ctrl+Space").to_text(), "Ctrl+Space");
    assert_eq!(KeyCombo::parse("%#t"), KeyCombo::default(), "single-part Unity syntax is not a combo");
    assert_eq!(KeyCombo::parse("%+#+T"), KeyCombo::new(gui::letter('T'), true, true, false));
    assert_eq!(KeyCombo::parse("Ctrl+1").to_text(), "Ctrl+1");
    assert!(KeyCombo::parse("").is_empty() && KeyCombo::default().to_text().is_empty());
    assert_eq!(key_name(key::GRAVE), "Backquote");
    assert_eq!(key_name(0x5B), "");
}

fn app(dir: &std::path::Path) -> EditorApp {
    zengine_editor::platform::set_thread_user_data_dir(Some(dir.join("user")));
    zengine_editor::register_panels();
    let mut a = EditorApp::new(Args::default());
    a.ephemeral = true;
    a.shortcuts.dir = Some(dir.join("Shortcuts"));
    a.register_commands();
    a
}

#[test]
fn bindings_profiles_and_conflicts() {
    let dir = tempfile::tempdir().unwrap();
    let mut a = app(dir.path());
    assert_eq!(a.shortcut_text("File/Save").as_deref(), Some("Ctrl+S"));
    assert_eq!(a.shortcut_text("Edit/Project Settings..."), None);
    // Editing the read-only Default profile makes a Custom copy, saved like the C++ editor saves it.
    a.set_binding("File/Save", KeyCombo::parse("Ctrl+Alt+S"));
    a.set_binding("Edit/Undo", KeyCombo::parse("Ctrl+N"));
    assert_eq!(a.shortcuts.profile, "Custom");
    let text = std::fs::read_to_string(dir.path().join("Shortcuts").join("Custom.json")).unwrap();
    assert_eq!(text, "{\n  \"bindings\": {\n    \"Edit/Undo\": \"Ctrl+N\",\n    \"File/Save\": \"Ctrl+Alt+S\"\n  }\n}");
    // Ctrl+N is now on two Global commands.
    assert_eq!(a.shortcut_conflicts("Edit/Undo"), vec!["File/New Scene".to_string()]);
    assert_eq!(a.shortcut_conflicts("File/New Scene"), vec!["Edit/Undo".to_string()]);
    // Scene View keys do not conflict with Global ones.
    a.set_binding("Tools/Move", KeyCombo::parse("Ctrl+S"));
    assert!(a.shortcut_conflicts("Tools/Move").is_empty());
    // Profiles load back.
    assert_eq!(a.shortcut_profiles(), vec!["Default".to_string(), "Custom".to_string()]);
    a.load_shortcut_profile("Default");
    assert_eq!(a.shortcut_text("File/Save").as_deref(), Some("Ctrl+S"));
    a.load_shortcut_profile("Custom");
    assert_eq!(a.shortcut_text("File/Save").as_deref(), Some("Ctrl+Alt+S"));
    a.delete_shortcut_profile();
    assert_eq!(a.shortcuts.profile, "Default");
    assert_eq!(a.shortcut_profiles(), vec!["Default".to_string()]);
    // [MenuItem] shortcuts of scripts.
    a.script_menus.push(ScriptMenuItem {
        path: "Tools/Do It".into(),
        key: KeyCombo::parse("Ctrl+N"),
        ..Default::default()
    });
    assert_eq!(a.shortcut_text("Menu/Tools/Do It").as_deref(), Some("Ctrl+N"));
    assert!(a.shortcut_conflicts("File/New Scene").contains(&"Menu/Tools/Do It".to_string()));
    assert!(a.run_command("Menu/Tools/Do It"));
    assert_eq!(a.pending_menu, vec![("Tools/Do It".to_string(), 0)]);
}

#[test]
fn pressed_command_prefers_narrower_contexts() {
    gui::reset();
    let dir = tempfile::tempdir().unwrap();
    let mut a = app(dir.path());
    // F is "Scene View/Frame Selected"; bind a Global command to F too.
    a.set_binding("Window/Background Tasks", KeyCombo::parse("F"));
    gui::add_key_event(gui::letter('F'), true);
    gui::new_frame(1.0 / 60.0, zengine_math::Vec2::new(800.0, 600.0));
    assert_eq!(a.pressed_command(false, false).as_deref(), Some("Window/Background Tasks"));
    assert_eq!(a.pressed_command(true, false).as_deref(), Some("Scene View/Frame Selected"));
    // A focused canvas takes plain keys.
    assert_eq!(a.pressed_command(false, true), None);
    gui::new_frame(1.0 / 60.0, zengine_math::Vec2::new(800.0, 600.0));
    assert_eq!(a.pressed_command(true, false), None, "pressed once");
}

#[test]
fn undo_stack_records_changes_only_and_caps_history() {
    use zengine_scene::Scene;

    let mut scene = Scene::new();
    let go = scene.create("Obj", None);
    let mut u = UndoStack::new();
    u.reset(&mut scene);
    assert!(!u.commit(&mut scene, "same"));
    scene.transform_mut(go).local_position.x = 1.0;
    assert!(u.commit(&mut scene, "one"));
    scene.transform_mut(go).local_position.x = 2.0;
    assert!(u.commit(&mut scene, "two"));
    assert_eq!(u.undo_label(), "two");
    assert!(u.undo(&mut scene));
    assert_eq!(scene.transform(go).local_position.x, 1.0);
    assert_eq!(u.redo_labels(), ["two"]);
    assert!(u.undo(&mut scene));
    assert_eq!(scene.transform(go).local_position.x, 0.0);
    assert!(!u.undo(&mut scene));
    assert!(u.redo(&mut scene));
    assert_eq!(scene.transform(go).local_position.x, 1.0);
    assert_eq!(u.undo_labels(), ["one"]);
    // A new change drops the redo steps.
    scene.transform_mut(go).local_position.x = 5.0;
    assert!(u.commit(&mut scene, "five"));
    assert!(!u.can_redo());
    for i in 0..150 {
        scene.transform_mut(go).local_position.x = (100 + i) as f32;
        assert!(u.commit(&mut scene, &format!("s{i}")));
    }
    assert_eq!(u.undo_labels().len(), UndoStack::MAX_STEPS);
    // "one", "five", s0..s149: the last 100 remain.
    assert_eq!(u.undo_labels()[0], "s50");
}

/// Delta undo/redo restores exact scene state (including f64 script fields, hierarchy, components, deletions,
/// reparenting, and settings) without modifying untouched objects or recording spurious no-op steps.
#[test]
fn undo_states_read_back_to_the_same_scene() {
    use zengine_assets::{AssetDatabase, prefab};
    use zengine_scene::Scene;
    use zengine_scene::components::{MeshRenderer, ScriptComponent, register_builtin_components};

    register_builtin_components();
    let mut db = AssetDatabase::new();
    let mut scene = Scene::new();
    for i in 0..50 {
        let go = scene.create(&format!("O{i}"), None);
        scene.transform_mut(go).local_position = zengine_math::Vec3::new(i as f32 * 0.1, 1.0 / 3.0, -0.7);
        scene.add(go, MeshRenderer { mesh: "builtin:Cube".into(), ..Default::default() });
        let c = scene.add_component(go, "Script").unwrap();
        let f = i as f64;
        scene.get_as_mut::<ScriptComponent>(c).unwrap().fields = json!({
            "speed": 0.1 + f * 0.37,
            "third": f / 3.0,
            "single": (0.1f32 * f as f32) as f64,
            "tiny": std::f64::consts::PI * 1e-300 * f,
            "huge": 1e300 / (f + 7.0),
        });
    }
    let before_json = prefab::save_scene(&mut db, &mut scene).to_string();
    let mut u = UndoStack::new();
    u.reset(&mut scene);
    assert!(!u.commit(&mut scene, "nothing"));
    let go = scene.find_by_name("O3").unwrap();
    scene.transform_mut(go).local_position.y += 0.25;
    assert!(u.commit(&mut scene, "move"));
    let after_json = prefab::save_scene(&mut db, &mut scene).to_string();
    for (back, expected) in [(true, &before_json), (false, &after_json)] {
        assert!(if back { u.undo(&mut scene) } else { u.redo(&mut scene) });
        assert_eq!(&prefab::save_scene(&mut db, &mut scene).to_string(), expected);
        assert!(!u.commit(&mut scene, "nothing"));
    }
}

/// Menu code over some state, as the editor writes it.
struct State {
    grid: bool,
    ran: Vec<String>,
}

fn build(s: &mut State) {
    if menu::begin_menu("File", true) {
        if menu::menu_item("New", Some("Ctrl+N"), false, true) {
            s.ran.push("New".into());
        }
        menu::separator();
        menu::separator();
        if menu::begin_menu("Recent", true) {
            if menu::menu_item("A##1", None, false, true) {
                s.ran.push("A".into());
            }
            if menu::menu_item("B", None, false, false) {
                s.ran.push("B".into());
            }
            menu::end_menu();
        }
        menu::caption("Info");
        if menu::menu_item("Quit", None, false, true) {
            s.ran.push("Quit".into());
        }
        menu::separator();
        menu::end_menu();
    }
    if menu::begin_menu("View", true) {
        menu::menu_item_toggle("Grid", None, &mut s.grid, true);
        menu::end_menu();
    }
    menu::begin_menu("Disabled", false);
}

#[test]
fn menus_record_activate_and_toggle() {
    let mut s = State { grid: false, ran: Vec::new() };
    assert!(menu::direct());
    let chosen: Rc<RefCell<Vec<Vec<i32>>>> = Rc::new(RefCell::new(Vec::new()));
    let ch = chosen.clone();
    let items = menu::record(&mut || build(&mut s), Rc::new(move |p: &[i32]| ch.borrow_mut().push(p.to_vec())));
    assert!(s.ran.is_empty(), "recording runs nothing");
    assert_eq!(items.len(), 3);
    let file = &items[0];
    let texts: Vec<&str> = file.children.iter().map(|i| if i.separator { "-" } else { i.text.as_str() }).collect();
    // Doubled and trailing separators are dropped; "##" ids are hidden.
    assert_eq!(texts, ["New", "-", "Recent", "Info", "Quit"]);
    assert_eq!(file.children[0].shortcut, "Ctrl+N");
    assert_eq!(file.children[2].children[0].text, "A");
    assert!(!file.children[2].children[1].enabled);
    assert!(!items[2].enabled && items[2].children.is_empty());
    // Choosing items reports their paths; replaying runs exactly that item.
    (file.children[4].action.as_ref().unwrap())();
    (file.children[2].children[0].action.as_ref().unwrap())();
    (items[1].children[0].action.as_ref().unwrap())();
    let paths = chosen.borrow().clone();
    assert_eq!(paths, vec![vec![0, 2], vec![0, 1, 0], vec![1, 0]]);
    for p in &paths {
        menu::activate(&mut || build(&mut s), p);
    }
    assert_eq!(s.ran, ["Quit", "A"]);
    assert!(s.grid, "the toggle item flipped its flag");
    assert!(menu::find_item(&items, "File/Recent/A").is_some());
    // Disabled items never run.
    menu::activate(&mut || build(&mut s), &[0, 1, 1]);
    assert_eq!(s.ran, ["Quit", "A"]);
    let titles = menu::titles(&mut || build(&mut s));
    assert_eq!(titles, vec![("File".into(), true), ("View".into(), true), ("Disabled".into(), false)]);
    assert!(menu::direct());
}

#[test]
fn popups_record_then_replay() {
    let shown: Rc<RefCell<Vec<Vec<zengine_ui::uitk::MenuItem>>>> = Rc::new(RefCell::new(Vec::new()));
    let sh = shown.clone();
    menu::set_toolkit_popups(Some(Rc::new(|| true)), Some(Rc::new(move |items| sh.borrow_mut().push(items))));
    let mut flags = [false; 2];
    let body = |flags: &mut [bool; 2]| {
        if menu::begin_popup("ctx") {
            menu::checkbox("First", &mut flags[0]);
            menu::checkbox("Second", &mut flags[1]);
            menu::end_popup();
        }
    };
    body(&mut flags);
    assert!(shown.borrow().is_empty(), "not open");
    menu::open_popup("ctx");
    body(&mut flags);
    let items = shown.borrow()[0].clone();
    assert_eq!(items.len(), 2);
    // The user picks "Second": the next frame's body runs it.
    (items[1].action.as_ref().unwrap())();
    body(&mut flags);
    assert_eq!(flags, [false, true]);
    body(&mut flags);
    assert_eq!(flags, [false, true], "once");
    menu::set_toolkit_popups(None, None);
}
