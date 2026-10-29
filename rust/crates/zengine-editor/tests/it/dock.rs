//! Docking: tree operations, layout, drawing, and layout files byte-compatible with the C++ editor's.

use serde_json::json;
use zengine_editor::dock::{DockManager, Zone, dock_begin, key_of, title_of, with_dock};
use zengine_editor::gui;
use zengine_editor::json_dump;
use zengine_editor::layouts::{PRESETS, preset_tree};
use zengine_math::Vec2;

fn leaf_tabs(d: &DockManager, key: &str) -> Vec<String> {
    d.find_leaf(key).map(|l| d.node(l).tabs.clone()).unwrap_or_default()
}

#[test]
fn layout_file_written_by_the_cpp_editor_round_trips_byte_for_byte() {
    let text =
        std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/dock_layout_cpp.json")).unwrap();
    let text = text.trim_end_matches(['\r', '\n']).replace("\r\n", "\n");
    let j: serde_json::Value = serde_json::from_str(&text).unwrap();
    let mut d = DockManager::default();
    d.load(&j);
    assert!(!d.is_empty());
    assert_eq!(json_dump(&d.save(), 1), text);
}

#[test]
fn presets_dump_like_nlohmann() {
    // dump(1) of the Default preset as the C++ editor writes it (floats widened from float).
    let mut d = DockManager::default();
    d.load(&preset_tree("Default"));
    let s = json_dump(&d.save(), 1);
    assert!(s.starts_with("{\n \"split\": \"h\",\n \"ratio\": 0.17000000178813934,\n \"a\": {\n  \"tabs\": [\n   \"Hierarchy\"\n  ],\n  \"active\": \"Hierarchy\"\n },"));
    for p in PRESETS {
        let mut d = DockManager::default();
        d.load(&preset_tree(p));
        assert_eq!(d.save(), preset_tree(p), "{p}");
    }
    assert_eq!(json_dump(&json!({"tabs": []}), 1), "{\n \"tabs\": []\n}");
}

#[test]
fn docking_splits_tabs_and_removal() {
    let mut d = DockManager::default();
    d.load(&json!({"tabs": ["Scene"], "active": "Scene"}));
    d.dock("Inspector", "Scene", Zone::Right);
    d.dock("Hierarchy", "Scene", Zone::Left);
    d.dock("Console", "Scene", Zone::Bottom);
    d.dock("Game", "Scene", Zone::Center);
    assert!(d.dirty);
    assert_eq!(leaf_tabs(&d, "Scene"), vec!["Scene", "Game"]);
    let s = d.save();
    assert_eq!(s["split"], "h");
    assert_eq!(s["b"]["tabs"], json!(["Inspector"]));
    // Removing the last tab of a group gives its place to the sibling.
    d.dock("Console", "", Zone::Float);
    assert!(d.find_leaf("Console").is_none());
    assert!(d.floating().is_empty(), "a frame is made when the window is drawn");
    d.dock("Hierarchy", "Inspector", Zone::Center);
    assert_eq!(leaf_tabs(&d, "Inspector"), vec!["Inspector", "Hierarchy"]);
    let s = d.save();
    assert_eq!(s["a"]["tabs"], json!(["Scene", "Game"]), "{s}");
    // Docking a window next to itself as the only tab is a no-op.
    let before = d.save();
    d.dock("Scene", "Game", Zone::Left);
    d.dock("Game", "Game", Zone::Right);
    assert_eq!(d.save()["a"]["split"], "h");
    assert_ne!(before, d.save());
    assert_eq!(key_of("Title###id"), "###id");
    assert_eq!(title_of("Title##x"), "Title");
}

#[test]
fn layout_splits_space_between_visible_windows() {
    gui::reset();
    zengine_editor::dock::reset_dock();
    with_dock(|d| d.load(&preset_tree("2 by 3")));
    let pos = Vec2::new(0.0, 32.0);
    let size = Vec2::new(1000.0, 600.0);
    let mut open = [true; 5];
    let names = ["Scene", "Game", "Hierarchy", "Project", "Inspector"];
    let mut shown = [false; 5];
    for _ in 0..3 {
        gui::new_frame(1.0 / 60.0, Vec2::new(1000.0, 700.0));
        with_dock(|d| d.begin_frame(pos, size));
        for (i, n) in names.iter().enumerate() {
            shown[i] = dock_begin(n, Some(&mut open[i]), 0);
            gui::end();
        }
        with_dock(|d| d.end_frame());
    }
    assert_eq!(shown, [true; 5]);
    let scene = gui::window_pos_of(gui::find_window_by_name("Scene").unwrap());
    let game = gui::window_pos_of(gui::find_window_by_name("Game").unwrap());
    // 2 by 3: Scene above Game in the left 55%.
    assert_eq!(scene.x, 0.0);
    assert!(game.y > scene.y);
    let inspector = gui::window_pos_of(gui::find_window_by_name("Inspector").unwrap());
    assert!(inspector.x > 600.0);
    // Closing the Game window: Scene takes the whole column.
    let scene_h = gui::window_size_of(gui::find_window_by_name("Scene").unwrap()).y;
    for _ in 0..3 {
        gui::new_frame(1.0 / 60.0, Vec2::new(1000.0, 700.0));
        with_dock(|d| d.begin_frame(pos, size));
        for (i, n) in names.iter().enumerate() {
            if i == 1 {
                continue;
            }
            dock_begin(n, Some(&mut open[i]), 0);
            gui::end();
        }
        with_dock(|d| d.end_frame());
    }
    let full = gui::window_size_of(gui::find_window_by_name("Scene").unwrap()).y;
    assert!(full > scene_h * 1.5, "{full} vs {scene_h}");
}

#[test]
fn floating_window_gets_a_frame_and_saves_its_rectangle() {
    gui::reset();
    zengine_editor::dock::reset_dock();
    with_dock(|d| d.load(&json!({"tabs": ["Scene"], "active": "Scene"})));
    let mut open = true;
    for _ in 0..3 {
        gui::new_frame(1.0 / 60.0, Vec2::new(1000.0, 700.0));
        with_dock(|d| d.begin_frame(Vec2::new(0.0, 32.0), Vec2::new(1000.0, 600.0)));
        dock_begin("Scene", None, 0);
        gui::end();
        gui::set_next_window_size(Vec2::new(300.0, 200.0));
        assert!(dock_begin("Lighting", Some(&mut open), 0));
        gui::end();
        with_dock(|d| d.end_frame());
    }
    assert!(gui::find_window_by_name("##Float_Lighting").is_some());
    let saved = with_dock(|d| d.save());
    let r = saved["floating"]["Lighting"].as_array().unwrap().clone();
    assert_eq!(r[2], json!(308.0));
    assert_eq!(r[3], json!(230.0));
    // Loading it back restores the frame.
    let mut d = DockManager::default();
    d.load(&saved);
    assert_eq!(d.save()["floating"]["Lighting"], json!(r));
}

/// Draws the dock and the given windows for `n` frames (all closable, flags in `open`).
fn draw_frames(names: &[&str], open: &mut [bool], n: usize) {
    for _ in 0..n {
        gui::new_frame(1.0 / 60.0, Vec2::new(1000.0, 700.0));
        with_dock(|d| d.begin_frame(Vec2::new(0.0, 32.0), Vec2::new(1000.0, 600.0)));
        for (i, w) in names.iter().enumerate() {
            if open[i] {
                dock_begin(w, Some(&mut open[i]), 0);
                gui::end();
            }
        }
        with_dock(|d| d.end_frame());
    }
}

#[test]
fn maximize_fills_the_area_and_restores() {
    gui::reset();
    zengine_editor::dock::reset_dock();
    with_dock(|d| d.load(&preset_tree("Default")));
    let names = ["Hierarchy", "Scene", "Game", "Project", "Console", "Inspector"];
    let mut open = [true; 6];
    draw_frames(&names, &mut open, 3);
    let normal = gui::window_size_of(gui::find_window_by_name("Scene").unwrap());
    with_dock(|d| d.toggle_maximize("Scene"));
    draw_frames(&names, &mut open, 2);
    assert_eq!(with_dock(|d| d.maximized().to_string()), "Scene");
    let scene = gui::find_window_by_name("Scene").unwrap();
    assert_eq!(gui::window_size_of(scene).x, 1000.0);
    assert!(gui::window_size_of(scene).y > normal.y);
    assert!(!gui::window_visible(gui::find_window_by_name("Hierarchy").unwrap()), "other groups are hidden");
    // Maximizing again restores; the saved tree never contains the maximized state.
    let saved = with_dock(|d| d.save());
    assert_eq!(saved, preset_tree("Default"));
    with_dock(|d| d.toggle_maximize("Scene"));
    draw_frames(&names, &mut open, 2);
    assert!(gui::window_visible(gui::find_window_by_name("Hierarchy").unwrap()));
    assert_eq!(gui::window_size_of(gui::find_window_by_name("Scene").unwrap()), normal);
    // Closing the maximized window restores the layout too, and it can be reopened from the history.
    with_dock(|d| {
        d.toggle_maximize("Inspector");
        d.close("Inspector");
    });
    draw_frames(&names, &mut open, 3);
    assert!(!open[5]);
    assert_eq!(with_dock(|d| d.maximized().to_string()), "");
    assert_eq!(with_dock(|d| d.closed_windows().to_vec()), vec!["Inspector".to_string()]);
    assert!(gui::window_visible(gui::find_window_by_name("Hierarchy").unwrap()));
}

#[test]
fn tabs_reorder_cycle_and_close_others() {
    gui::reset();
    zengine_editor::dock::reset_dock();
    with_dock(|d| d.load(&json!({"tabs": ["A", "B", "C"], "active": "A"})));
    let names = ["A", "B", "C"];
    let mut open = [true; 3];
    draw_frames(&names, &mut open, 2);
    with_dock(|d| {
        d.move_tab("C", Some("A"));
        assert_eq!(leaf_tabs(d, "A"), vec!["C", "A", "B"]);
        assert!(d.dirty);
        d.move_tab("C", None);
        assert_eq!(leaf_tabs(d, "A"), vec!["A", "B", "C"]);
        assert_eq!(d.group_tabs("B"), vec!["A", "B", "C"]);
        d.cycle_tab("C", 1);
        assert_eq!(d.node(d.find_leaf("A").unwrap()).active, "A", "wraps around");
        d.cycle_tab("A", -1);
        assert_eq!(d.node(d.find_leaf("A").unwrap()).active, "C");
        d.close_others("B");
    });
    draw_frames(&names, &mut open, 2);
    assert_eq!(open, [false, true, false]);
    assert_eq!(with_dock(|d| d.closed_windows().len()), 2);
}

#[test]
fn edges_of_the_area_split_the_root_and_floating_windows_dock_back() {
    let mut d = DockManager::default();
    d.load(&preset_tree("4 Split"));
    // Console becomes a full-width strip along the bottom.
    d.dock_root("Console", Zone::Bottom);
    let s = d.save();
    assert_eq!(s["split"], "v");
    assert_eq!(s["b"], json!({"tabs": ["Console"], "active": "Console"}));
    assert!((s["ratio"].as_f64().unwrap() - 0.78).abs() < 1e-6);
    // A left edge drop puts the window first.
    d.dock_root("Hierarchy", Zone::Left);
    assert_eq!(d.save()["a"]["tabs"], json!(["Hierarchy"]));
    // Floating a window remembers its place: Scene was the only tab above Hierarchy+Project.
    let mut d = DockManager::default();
    d.load(&preset_tree("4 Split"));
    let original = d.save();
    d.float_at("Scene", Vec2::new(100.0, 100.0));
    assert!(d.find_leaf("Scene").is_none());
    d.dock_back("Scene");
    assert_eq!(d.save(), original, "docked back above its old sibling");
    // A tab of a group returns to that group.
    d.float_at("Console", Vec2::new(100.0, 100.0));
    d.dock_back("Console");
    assert_eq!(leaf_tabs(&d, "Console"), vec!["Inspector", "Console"]);
    // Unknown place: a tab of the largest group.
    d.dock_back("Lighting");
    assert!(d.find_leaf("Lighting").is_some());
}

#[test]
fn menu_requests_name_the_window() {
    let mut d = DockManager::default();
    d.load(&preset_tree("Default"));
    assert!(d.take_menu_request().is_none());
    d.request_menu("Project", Vec2::new(10.0, 20.0));
    let r = d.take_menu_request().unwrap();
    assert_eq!((r.key.as_str(), r.floating, r.pos), ("Project", false, Vec2::new(10.0, 20.0)));
    assert!(d.take_menu_request().is_none());
    d.request_menu("Lighting", Vec2::default());
    assert!(d.take_menu_request().unwrap().floating);
}
