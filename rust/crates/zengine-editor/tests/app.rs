//! The editor application headless: a project opened without a window or renderer, frames driven by hand.

use zengine_editor::app::{Args, Dialog, EditorApp, Tool};
use zengine_editor::gui;
use zengine_math::Vec2;

const SIZE: Vec2 = Vec2 { x: 1600.0, y: 900.0 };

fn open_app(dir: &std::path::Path) -> EditorApp {
    zengine_editor::platform::set_thread_user_data_dir(Some(dir.join("user")));
    gui::use_local_clipboard(true);
    let root = dir.join("Proj");
    assert!(zengine_engine::create_project_on_disk(&root, "Proj"));
    let mut app = EditorApp::new(Args::default());
    app.ephemeral = true;
    app.shortcuts.dir = Some(dir.join("Shortcuts"));
    app.register_commands();
    assert!(app.open_project(&root));
    app
}

fn frames(app: &mut EditorApp, n: usize) {
    for _ in 0..n {
        app.frame(1.0 / 60.0, SIZE);
        app.frame_counter += 1;
    }
}

#[test]
fn opens_a_project_and_draws_the_shell() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = open_app(dir.path());
    frames(&mut app, 3);
    for w in ["##MainMenuBar", "##StatusBar", "##DockHost", "Hierarchy", "Inspector", "Scene", "Project"] {
        let id = gui::find_window_by_name(w).unwrap_or_else(|| panic!("window {w}"));
        assert!(gui::window_visible(id), "{w} visible");
    }
    // Game and Console are inactive tabs: hidden windows.
    let game = gui::find_window_by_name("Game").unwrap();
    assert!(!gui::window_visible(game));
    let data = gui::draw_data();
    assert!(!data.vertices.is_empty() && !data.batches.is_empty());
    app.shutdown();
}

#[test]
fn search_popup_opens_and_finds_commands_and_objects() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = open_app(dir.path());
    frames(&mut app, 2);
    assert!(app.run_test_command("search:save"));
    frames(&mut app, 2);
    let id = gui::find_window_by_name("##search").expect("search window");
    assert!(gui::window_visible(id));
    assert!(app.search.hits.iter().any(|h| h.label == "File/Save" && h.kind == 0), "{:?}", app.search.hits);
    // Scene objects of the default scene.
    app.search.text = "h: camera".into();
    let hits = app.search_hits();
    assert!(hits.iter().any(|h| h.kind == 1 && h.label.contains("Camera")), "{hits:?}");
    // Escape closes it.
    gui::add_key_event(gui::key::ESCAPE, true);
    frames(&mut app, 1);
    gui::add_key_event(gui::key::ESCAPE, false);
    frames(&mut app, 2);
    assert!(!app.show.search);
    app.shutdown();
}

#[test]
fn undo_redo_and_selection() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = open_app(dir.path());
    frames(&mut app, 1);
    let before = app.scene().objects().len();
    let go = app.create_object("Box", Some("Cube"));
    assert_eq!(app.selected, go);
    frames(&mut app, 1); // commits the undo step (mouse up)
    assert!(app.undo.can_undo());
    assert_eq!(app.undo.undo_label(), "Create Object");
    assert_eq!(app.scene().objects().len(), before + 1);
    let dup = app.duplicate_object(go).unwrap();
    frames(&mut app, 1);
    assert_eq!(app.scene().objects().len(), before + 2);
    assert_eq!(app.scene().sibling_index(dup), app.scene().sibling_index(go).map(|i| i + 1));
    app.do_undo();
    assert_eq!(app.scene().objects().len(), before + 1);
    app.do_redo();
    assert_eq!(app.scene().objects().len(), before + 2);
    // Multi-selection, grouping, deletion.
    app.select(go);
    app.toggle_select(dup);
    assert_eq!(app.selected_objects(), vec![go, dup]);
    app.group_selection();
    let group = app.selected;
    assert_eq!(app.scene().get(group).unwrap().name, "Group");
    assert_eq!(app.scene().transform(go).parent(), Some(group));
    frames(&mut app, 1);
    app.delete_selected();
    assert!(!app.scene().is_alive(go) && !app.scene().is_alive(group));
    assert_eq!(app.scene().objects().len(), before);
    frames(&mut app, 1);
    assert_eq!(app.undo.undo_labels().last().map(String::as_str), Some("Delete Object"));
    // Selection history: back returns to an earlier selection that still exists.
    let a = app.create_object("A", None);
    frames(&mut app, 1);
    let b = app.create_object("B", None);
    frames(&mut app, 1);
    assert_eq!(app.selected, b);
    app.selection_step(true);
    assert_eq!(app.selected, a);
    app.selection_step(false);
    assert_eq!(app.selected, b);
    app.shutdown();
}

#[test]
fn shortcuts_run_commands() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = open_app(dir.path());
    frames(&mut app, 1);
    // Ctrl+Shift+N creates an object; W (Scene View context) needs the Scene view to be active.
    let n = app.scene().objects().len();
    gui::add_key_event(gui::key::CONTROL, true);
    gui::add_key_event(gui::key::SHIFT, true);
    gui::add_key_event(gui::letter('N'), true);
    frames(&mut app, 1);
    for k in [gui::letter('N'), gui::key::SHIFT, gui::key::CONTROL] {
        gui::add_key_event(k, false);
    }
    frames(&mut app, 1);
    assert_eq!(app.scene().objects().len(), n + 1);
    app.tool = Tool::Move;
    gui::add_key_event(gui::letter('E'), true);
    frames(&mut app, 1);
    gui::add_key_event(gui::letter('E'), false);
    assert_eq!(app.tool, Tool::Move, "Scene View shortcuts need the Scene view");
    frames(&mut app, 1);
    app.scene_hovered = true;
    gui::add_key_event(gui::letter('E'), true);
    frames(&mut app, 1);
    gui::add_key_event(gui::letter('E'), false);
    assert_eq!(app.tool, Tool::Rotate);
    app.shutdown();
}

#[test]
fn dialogs_and_play_mode() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = open_app(dir.path());
    frames(&mut app, 1);
    app.create_object("Dirty", None);
    frames(&mut app, 1);
    assert!(app.engine.scene_dirty());
    // Opening another scene asks first.
    app.request_open_scene("Assets/Scenes/Main.scene");
    assert_eq!(app.dialog, Dialog::UnsavedChanges);
    frames(&mut app, 2);
    assert!(gui::find_window_by_name("Unsaved Changes").is_some_and(gui::window_visible));
    app.engine.clear_scene_dirty();
    app.proceed_after_unsaved();
    assert_eq!(app.dialog, Dialog::None);
    assert!(app.scene().find_by_name("Dirty").is_none());
    // Play mode round trip restores the scene and resets undo.
    app.enter_play();
    assert!(!app.editing());
    frames(&mut app, 3);
    app.exit_play();
    assert!(app.editing());
    assert!(!app.undo.can_undo());
    app.shutdown();
}

#[test]
fn layouts_switch_and_save() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = open_app(dir.path());
    frames(&mut app, 2);
    app.run_test_command("layout:4 Split");
    frames(&mut app, 2);
    assert_eq!(app.current_layout, "4 Split");
    let saved = zengine_editor::dock::with_dock(|d| d.save());
    assert_eq!(saved, zengine_editor::layouts::preset_tree("4 Split"));
    app.show.profiler = true;
    app.save_layout("Mine");
    assert!(app.user_layouts().contains(&"Mine".to_string()));
    let text = std::fs::read_to_string(app.layout_dir().join("Mine.json")).unwrap();
    let j: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(j["panels"]["profiler"], true);
    assert_eq!(j["dock"], zengine_editor::layouts::preset_tree("4 Split"));
    app.apply_layout("Default");
    assert!(!app.show.profiler);
    app.apply_layout("Mine");
    assert!(app.show.profiler);
    app.delete_layout("Mine");
    assert!(!app.user_layouts().contains(&"Mine".to_string()));
    app.shutdown();
}

#[test]
fn main_menu_records_and_activates_items() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = open_app(dir.path());
    frames(&mut app, 1);
    let titles = zengine_editor::menu::titles(&mut || app.build_main_menus());
    let names: Vec<&str> = titles.iter().map(|(t, _)| t.as_str()).collect();
    assert_eq!(names, ["File", "Edit", "GameObject", "Assets", "Window", "Help"]);
    // GameObject > 3D Object > Sphere, chosen as a click on the recorded item would.
    let n = app.scene().objects().len();
    app.choose_menu_item(&mut |a: &mut EditorApp| a.build_main_menus(), "GameObject/3D Object/Sphere");
    assert_eq!(app.scene().objects().len(), n + 1);
    assert_eq!(app.scene().get(app.selected).unwrap().name, "Sphere");
    // Window > Profiler toggles its flag.
    assert!(!app.show.profiler);
    app.choose_menu_item(&mut |a: &mut EditorApp| a.build_main_menus(), "Window/Profiler");
    assert!(app.show.profiler);
    app.shutdown();
}

#[test]
fn automation_scripts_and_prefab_mode() {
    let steps = zengine_editor::automation::parse_json_with_comments(
        "{ // a comment\n \"steps\": [ {\"click\": [10, 20]}, /* block */ {\"wait\": 1, \"key\": \"Ctrl+S\"}, {\"command\": \"play\"} ] }",
    )
    .unwrap();
    let steps = zengine_editor::automation::build_steps(steps["steps"].as_array().unwrap());
    let ops: Vec<(i32, &str)> = steps.iter().map(|s| (s.frame, s.op.as_str())).collect();
    assert_eq!(ops, vec![(7, "mouse"), (8, "down"), (9, "up"), (10, "keydown"), (11, "keyup"), (13, "command")]);

    let dir = tempfile::tempdir().unwrap();
    let mut app = open_app(dir.path());
    frames(&mut app, 1);
    let go = app.create_object("Crate", Some("Cube"));
    frames(&mut app, 1);
    app.current_folder = "Assets".into();
    assert!(app.run_test_command("make-prefab"));
    let prefab =
        app.db().all().iter().find(|r| r.path.ends_with("Crate.prefab")).map(|r| r.path.clone()).expect("prefab asset");
    let outer_objects = app.scene().objects().len();
    app.open_prefab_stage(&prefab);
    assert!(app.stage.active);
    assert_eq!(app.scene().name, "Crate");
    assert!(app.scene().find_by_name("Prefab Stage Light").is_some());
    // Edit and save the prefab, then go back: the scene's instance follows.
    let root = app.stage.root;
    app.scene_mut().get_mut(root).unwrap().tag = "Player".into();
    app.mark_changed("Tag");
    frames(&mut app, 1);
    app.save_prefab_stage();
    assert!(!app.engine.scene_dirty());
    assert!(app.close_prefab_stage(false));
    assert!(!app.stage.active);
    assert_eq!(app.scene().objects().len(), outer_objects);
    assert_eq!(app.scene().get(go).unwrap().tag, "Player");
    assert_eq!(app.selected, go);
    // Unknown commands are reported.
    assert!(!app.run_test_command("no-such-command"));
    // The preferences file keeps the C++ key order.
    let prefs = zengine_editor::json_dump(&app.preferences_json(), 2);
    assert!(prefs.starts_with("{\n  \"scriptChangesWhilePlaying\": 1,\n  \"autoRefresh\": true,"), "{prefs}");
    app.shutdown();
}
