//! Scene & views panels: the immediate-mode canvas, the Scene view (camera, handles, picking, box selection,
//! visibility), the Game view and its settings, the view toolbars, overlays, UI editing, navigation, lighting and
//! the frame debugger window. The editor runs headless (no renderer): nothing is rendered, the views still take
//! input.

use zengine_editor::app::{Args, EditorApp, Tool};
use zengine_editor::gui;
use zengine_editor::panels::canvas_uitk::{Canvas, any_has_keyboard};
use zengine_math::{Vec2, Vec3};
use zengine_scene::components::{NavMeshSurface, RectTransform, UIText};
use zengine_ui::uitk::Key;

const SCREEN: Vec2 = Vec2 { x: 800.0, y: 600.0 };
const SIZE: Vec2 = Vec2 { x: 1600.0, y: 900.0 };

fn v(x: f32, y: f32) -> Vec2 {
    Vec2::new(x, y)
}

// ------------------------------------------------------------------ canvas

/// One frame with the canvas in a window at (100, 100), 300 x 200.
fn canvas_frame(c: &mut Canvas, f: &mut dyn FnMut(&mut Canvas)) {
    gui::new_frame(1.0 / 60.0, SCREEN);
    gui::set_next_window_pos(v(100.0, 100.0));
    gui::set_next_window_size(v(300.0, 200.0));
    gui::begin("Canvas Window", 0);
    c.draw("##c", Vec2::default(), |c| f(c));
    gui::end();
}

#[test]
fn canvas_input_shapes_and_keyboard() {
    gui::reset();
    let mut c = Canvas::new("Test Canvas");
    let mut log: Vec<String> = Vec::new();
    let record = |c: &mut Canvas, log: &mut Vec<String>| {
        if c.clicked(0) {
            log.push(format!("click {} {}", c.mouse.x, c.mouse.y));
        }
        if c.released(0) {
            log.push("release".into());
        }
        if c.wheel != 0.0 {
            log.push(format!("wheel {}", c.wheel));
        }
        if c.key_pressed(Key::W) {
            log.push("W".into());
        }
        c.add_rect_filled(c.origin(), c.max(), gui::rgba(30, 30, 30, 255), 0.0);
        c.add_line(c.origin(), c.mouse, gui::WHITE, 1.0);
        c.add_circle(c.mouse, 4.0, gui::WHITE, 1.0);
        c.add_text(c.origin(), gui::WHITE, "hello");
        c.set_tooltip("tip");
    };
    canvas_frame(&mut c, &mut |c| record(c, &mut log));
    canvas_frame(&mut c, &mut |c| record(c, &mut log));
    assert_eq!(c.origin(), v(100.0, 100.0));
    assert_eq!(c.size(), v(300.0, 200.0));
    assert_eq!(c.shape_count(), 4);
    assert!(c.calc_text_size("hello").x > 10.0);
    // Hover, press, drag and release.
    gui::add_mouse_pos_event(150.0, 160.0);
    canvas_frame(&mut c, &mut |c| record(c, &mut log));
    assert!(c.hovered);
    assert_eq!(c.mouse, v(150.0, 160.0));
    gui::add_mouse_button_event(0, true);
    canvas_frame(&mut c, &mut |c| record(c, &mut log));
    assert!(c.down(0) && c.focused);
    gui::add_mouse_pos_event(170.0, 160.0);
    canvas_frame(&mut c, &mut |c| record(c, &mut log));
    assert!(c.dragging(0, 6.0));
    assert_eq!(c.mouse_delta, v(20.0, 0.0));
    assert_eq!(c.press_pos(0), v(150.0, 160.0));
    gui::add_mouse_button_event(0, false);
    canvas_frame(&mut c, &mut |c| record(c, &mut log));
    assert!(!c.down(0));
    // Wheel and keys (the canvas has the keyboard after the click).
    gui::add_mouse_wheel_event(0.0, 1.0);
    canvas_frame(&mut c, &mut |c| record(c, &mut log));
    gui::add_key_event(gui::Key::W, true);
    canvas_frame(&mut c, &mut |c| record(c, &mut log));
    assert!(c.key_held(Key::W));
    assert!(any_has_keyboard());
    gui::add_key_event(gui::Key::W, false);
    canvas_frame(&mut c, &mut |c| record(c, &mut log));
    assert!(!c.key_held(Key::W));
    assert_eq!(log, vec!["click 150 160", "release", "wheel 1", "W"]);
    assert_eq!(c.tooltip(), "tip");
    // The canvas paints its shapes into the window.
    let d = gui::draw_data();
    assert!(!d.vertices.is_empty());
}

// ------------------------------------------------------------------ the editor

fn open_app(dir: &std::path::Path) -> EditorApp {
    zengine_editor::platform::set_thread_user_data_dir(Some(dir.join("user")));
    gui::reset();
    gui::use_local_clipboard(true);
    let root = dir.join("Proj");
    assert!(zengine_engine::create_project_on_disk(&root, "Proj"));
    let mut app = zengine_editor::new_app(Args::default());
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

/// Screen position of a world point in the Scene view image (last frame's matrices).
fn scene_point(app: &EditorApp, p: Vec3) -> Vec2 {
    let n = (app.views.scene_view.view_matrix * app.views.scene_view.proj_matrix).project(p);
    let (o, s) = (app.views.scene_view.image_min, app.views.scene_view.image_size);
    v(o.x + (n.x * 0.5 + 0.5) * s.x, o.y + (0.5 - n.y * 0.5) * s.y)
}

fn mouse_to(app: &mut EditorApp, p: Vec2) {
    gui::add_mouse_pos_event(p.x, p.y);
    frames(app, 1);
}

fn click(app: &mut EditorApp, p: Vec2) {
    mouse_to(app, p);
    gui::add_mouse_button_event(0, true);
    frames(app, 1);
    gui::add_mouse_button_event(0, false);
    frames(app, 1);
}

fn find(app: &EditorApp, name: &str) -> zengine_core::ObjectId {
    app.scene().find_by_name(name).unwrap_or_else(|| panic!("object {name}"))
}

#[test]
fn scene_view_picks_moves_and_box_selects() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = open_app(dir.path());
    frames(&mut app, 3);
    assert!(app.scene_shown);
    assert!(app.views.scene_view.image_size.x > 100.0 && app.views.scene_view.image_size.y > 100.0);
    // Clicking an object selects it; clicking empty space clears the selection.
    let capsule = find(&app, "Capsule");
    let p = scene_point(&app, Vec3::new(2.0, 1.0, 0.0));
    click(&mut app, p);
    assert!(app.scene_hovered);
    assert_eq!(app.selected, capsule);
    let sky = app.views.scene_view.image_min + v(app.views.scene_view.image_size.x * 0.5, 15.0);
    click(&mut app, sky);
    assert_eq!(app.selected, 0);

    // Move tool: drag the X arrow of the selection.
    app.tool = Tool::Move;
    app.select(capsule);
    frames(&mut app, 1);
    let pos = app.scene().position(capsule);
    let size = app.gizmo_size(pos);
    let handle = scene_point(&app, pos + Vec3::new(size * 0.8, 0.0, 0.0));
    mouse_to(&mut app, handle);
    assert_eq!(
        (app.views.scene_view.gizmo.hover_kind, app.views.scene_view.gizmo.hover_axis),
        (0, 0),
        "X arrow hovered"
    );
    gui::add_mouse_button_event(0, true);
    frames(&mut app, 1);
    assert!(app.views.scene_view.gizmo.dragging);
    mouse_to(&mut app, handle + v(60.0, 0.0));
    gui::add_mouse_button_event(0, false);
    frames(&mut app, 2);
    let moved = app.scene().position(capsule);
    assert!(moved.x > pos.x + 0.2, "moved along X: {moved:?}");
    assert!((moved.y - pos.y).abs() < 1e-4 && (moved.z - pos.z).abs() < 1e-4);
    assert_eq!(app.undo.undo_label(), "Move");
    assert!(!app.views.scene_view.gizmo.dragging);

    // Box selection over the whole view selects the visible objects.
    assert!(app.run_test_command(&format!(
        "box-select:0 0 {} {}",
        app.views.scene_view.image_size.x, app.views.scene_view.image_size.y
    )));
    let mut sel = app.selected_objects();
    sel.sort();
    for name in ["Cube", "Sphere", "Capsule"] {
        assert!(sel.contains(&find(&app, name)), "{name} in {sel:?}");
    }
    // Hidden objects are neither drawn nor picked.
    app.select(capsule);
    app.toggle_selection_visibility();
    assert!(app.is_scene_hidden(capsule));
    frames(&mut app, 1);
    let p = scene_point(&app, app.scene().position(capsule));
    app.select(0);
    click(&mut app, p);
    assert_ne!(app.selected, capsule);
    app.shutdown();
}

#[test]
fn scene_camera_navigates_and_aligns() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = open_app(dir.path());
    frames(&mut app, 2);
    let center = app.views.scene_view.image_min + app.views.scene_view.image_size * 0.5;
    mouse_to(&mut app, center);
    // Wheel zooms towards the pivot.
    let d0 = app.cam.pivot_distance;
    gui::add_mouse_wheel_event(0.0, 1.0);
    frames(&mut app, 1);
    assert!(app.cam.pivot_distance < d0);
    // Right drag looks around (fly).
    let yaw0 = app.cam.yaw;
    gui::add_mouse_button_event(1, true);
    frames(&mut app, 1);
    assert_eq!(app.camera_drag, 1);
    mouse_to(&mut app, center + v(40.0, 0.0));
    gui::add_mouse_button_event(1, false);
    frames(&mut app, 1);
    assert!((app.cam.yaw - (yaw0 + 6.0)).abs() < 1e-3, "yaw {}", app.cam.yaw);
    assert_eq!(app.camera_drag, 0);
    // The orientation gizmo's alignment animates to the axis view.
    assert!(app.run_test_command("align-view:0 -1 0"));
    frames(&mut app, 20);
    assert!(!app.views.scene_view.view_anim);
    assert!((app.cam.pitch - 90.0).abs() < 1e-3 && app.cam.yaw.abs() < 1e-3, "{:?}", app.cam);
    // 2D mode: orthographic along +Z.
    app.cam.pitch = 30.0;
    app.cam.yaw = 45.0;
    let before = app.cam;
    zengine_editor::panels::views_uitk::set_mode_2d(&mut app, true);
    frames(&mut app, 1);
    assert!(app.cam.ortho && app.cam.yaw == 0.0 && app.cam.pitch == 0.0 && app.cam.position.z == -50.0);
    // Leaving it restores the 3D view angles and distance around the point the 2D view was centred on.
    zengine_editor::panels::views_uitk::set_mode_2d(&mut app, false);
    assert!(!app.cam.ortho);
    assert_eq!((app.cam.yaw, app.cam.pitch, app.cam.pivot_distance), (45.0, 30.0, before.pivot_distance));
    let (p0, p1) = (before.pivot(), app.cam.pivot());
    assert!((p1.x - p0.x).abs() < 1e-3 && (p1.y - p0.y).abs() < 1e-3 && p1.z.abs() < 1e-3, "{p0:?} {p1:?}");
    app.shutdown();
}

#[test]
fn scene_visibility_is_saved_per_scene() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = open_app(dir.path());
    app.ephemeral = false;
    frames(&mut app, 2);
    let cube = find(&app, "Cube");
    app.select(cube);
    app.toggle_selection_visibility();
    let file = app.project_root.join("Library").join("SceneVisibility.json");
    let text = std::fs::read_to_string(&file).unwrap();
    let j: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(j["Assets/Scenes/Main.scene"]["hidden"], serde_json::json!([cube]));
    assert_eq!(j["Assets/Scenes/Main.scene"]["locked"], serde_json::json!([]));
    // Shown again: the scene's entry goes away.
    app.toggle_selection_visibility();
    let j: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
    assert!(j.get("Assets/Scenes/Main.scene").is_none());
    app.toggle_selection_visibility();
    // Another scene has its own set; the first one's comes back with it.
    app.engine.clear_scene_dirty();
    app.request_open_scene("Assets/Scenes/Physics.scene");
    frames(&mut app, 2);
    assert!(app.scene_hidden.is_empty());
    app.engine.clear_scene_dirty();
    app.request_open_scene("Assets/Scenes/Main.scene");
    frames(&mut app, 2);
    let cube = find(&app, "Cube");
    assert!(app.is_scene_hidden(cube));
    app.ephemeral = true;
    app.shutdown();
}

#[test]
fn game_view_sizes_and_settings() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = open_app(dir.path());
    app.ephemeral = false;
    app.pending_focus_window = "Game".into();
    frames(&mut app, 3);
    assert!(app.game_shown);
    assert_eq!(app.views.scene_view.builtin_game_sizes, 11);
    // A fixed resolution renders at its own size, scaled to fit.
    assert!(app.run_test_command("game-size:HD (1280x720)"));
    frames(&mut app, 2);
    assert_eq!(app.views.scene_view.game_size, v(1280.0, 720.0));
    assert!(app.views.scene_view.game_fit_scale < 1.0);
    assert_eq!(app.engine.screen_width.get(), 1280);
    // Custom sizes and the toggles are saved in Library/GameView.json.
    app.views.scene_view.game_sizes.push(zengine_editor::panels::scene_view::GameViewSize {
        name: "640x480".into(),
        w: 640,
        h: 480,
        aspect: 0.0,
    });
    app.views.scene_view.game_size_index = 11;
    app.views.scene_view.show_stats = true;
    app.save_game_view_settings();
    let text = std::fs::read_to_string(app.project_root.join("Library").join("GameView.json")).unwrap();
    assert_eq!(
        text,
        "{\n  \"size\": 11,\n  \"scale\": 0.0,\n  \"stats\": true,\n  \"gizmos\": false,\n  \"render\": true,\n  \
         \"maximizeOnPlay\": false,\n  \"muteAudio\": false,\n  \"custom\": [\n    {\n      \"name\": \"640x480\",\n      \
         \"w\": 640,\n      \"h\": 480\n    }\n  ]\n}"
    );
    app.views.scene_view.game_sizes.clear();
    app.load_game_view_settings();
    assert_eq!(app.views.scene_view.game_sizes.len(), 12);
    assert_eq!(app.views.scene_view.game_size_index, 11);
    assert!(app.views.scene_view.show_stats);
    frames(&mut app, 2);
    assert_eq!(app.views.scene_view.game_stats_screen, (640, 480));
    assert!(gui::find_window_by_name("##gamestats").is_some_and(gui::window_visible));
    app.ephemeral = true;
    app.shutdown();
}

#[test]
fn overlays_persist_and_show_in_the_scene_view() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = open_app(dir.path());
    app.ephemeral = false;
    frames(&mut app, 2);
    let ids: Vec<&str> = app.views.overlays.overlays.iter().map(|o| o.id.as_str()).collect();
    // The transform tools are in the Scene view toolbar, not an overlay.
    assert_eq!(ids, ["view", "snapping", "camera", "stats"]);
    assert!(app.run_test_command("overlay:camera|1"));
    assert!(app.run_test_command("overlay:stats"));
    frames(&mut app, 3);
    let cam = app.views.overlays.overlays.iter().find(|o| o.id == "camera").unwrap();
    assert!(cam.visible && cam.dock == 1);
    // Docked top-left: it has been laid out.
    assert!(cam.last_size.y > 20.0, "{:?}", cam.last_size);
    app.save_overlays();
    let file = app.project_root.join("Library").join("Overlays.json");
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(text.starts_with("[\n {\n  \"id\": \"view\",\n  \"title\": \"View Options\",\n"), "{text}");
    assert!(!text.contains("\"tools\""));
    app.views.overlays.overlays.clear();
    app.load_overlays();
    let cam = app.views.overlays.overlays.iter().find(|o| o.id == "camera").unwrap();
    assert!(cam.visible && cam.dock == 1);
    // The header's context menu docks and hides; hidden overlays leave the view.
    let stats = app.views.overlays.overlays.iter().position(|o| o.id == "stats").unwrap();
    assert!(app.views.overlays.overlays[stats].visible);
    app.choose_menu_item(
        &mut |a: &mut EditorApp| {
            a.overlay_context_items("stats");
        },
        "Bottom Right",
    );
    assert_eq!(app.views.overlays.overlays[stats].dock, 4);
    app.choose_menu_item(
        &mut |a: &mut EditorApp| {
            a.overlay_context_items("stats");
        },
        "Hide",
    );
    assert!(!app.views.overlays.overlays[stats].visible);
    frames(&mut app, 1);
    app.ephemeral = true;
    app.shutdown();
}

#[test]
fn ui_elements_are_created_under_a_canvas() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = open_app(dir.path());
    frames(&mut app, 1);
    let button = app.create_ui_element("Button").unwrap();
    let scene = app.scene();
    let canvas = scene.transform(button).parent().expect("canvas parent");
    assert_eq!(scene.get(canvas).unwrap().name, "Canvas");
    assert_eq!(scene.get_component::<RectTransform>(button).unwrap().size_delta, v(180.0, 44.0));
    let label = scene.transform(button).children()[0];
    assert_eq!(scene.get_component::<UIText>(label).unwrap().text, "Button");
    drop(scene);
    // A panel nests under the selected container; a text next to a selected button becomes its sibling.
    app.select(button);
    let text = app.create_ui_element("Text").unwrap();
    assert_eq!(app.scene().transform(text).parent(), Some(canvas));
    let panel = app.create_ui_element("Panel").unwrap();
    app.select(panel);
    let image = app.create_ui_element("Image").unwrap();
    assert_eq!(app.scene().transform(image).parent(), Some(panel));
    assert_eq!(app.selected, image);
    assert!(app.create_ui_element("Nope").is_none());
    frames(&mut app, 1);
    assert_eq!(app.undo.undo_label(), "Create UI");
    app.shutdown();
}

#[test]
fn navigation_bakes_surfaces_into_assets() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = open_app(dir.path());
    frames(&mut app, 1);
    assert_eq!(
        zengine_editor::panels::navigation_window::nav_mesh_path_for("Assets/Scenes/Main.scene", "Floor:1"),
        "Assets/Scenes/Main/NavMesh-Floor_1.navmesh"
    );
    let ground = find(&app, "Ground");
    let surface = {
        let mut scene = app.scene_mut();
        scene.add(ground, NavMeshSurface { use_geometry: 0, ..Default::default() }).unwrap()
    };
    assert!(app.run_test_command("nav-bake"));
    assert!(app.show.navigation);
    assert!(
        app.views.navigation_window.nav_report.starts_with("Ground: "),
        "{}",
        app.views.navigation_window.nav_report
    );
    let asset = app.scene().get_as::<NavMeshSurface>(surface).unwrap().nav_mesh_data.clone();
    assert!(!asset.is_empty());
    let path = app.db().path_from_ref(&asset);
    assert_eq!(path, "Assets/Scenes/Main/NavMesh-Ground.navmesh");
    let data = app.nav_surface_data(surface).expect("baked data");
    assert!(!data.spans.is_empty());
    assert!(app.views.navigation_window.show_nav_mesh);
    frames(&mut app, 2); // the Navigation window draws its content
    app.clear_nav_surface(surface);
    assert!(app.nav_surface_data(surface).is_none());
    app.shutdown();
}

#[test]
fn view_windows_and_automation_commands() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = open_app(dir.path());
    frames(&mut app, 2);
    assert!(app.toolkit_host("Scene Toolbar").is_some());
    assert!(app.run_test_command("physics-debug"));
    assert!(
        app.show.physics_debugger
            && app.views.scene_view.phys_debug.colliders
            && app.views.scene_view.phys_debug.contacts
    );
    assert!(app.run_test_command("frame-debug"));
    assert!(app.tools.frame_debugger.enabled && app.show.game);
    assert!(app.run_test_command("frame-event:3"));
    assert_eq!(app.tools.frame_debugger.selected, 3);
    assert!(app.run_test_command("snap-menu"));
    assert!(app.run_test_command("game-stats"));
    app.show.lighting = true;
    app.show.navigation = true;
    frames(&mut app, 3);
    for w in ["Physics Debugger", "Frame Debugger", "Lighting", "Navigation"] {
        assert!(gui::find_window_by_name(w).is_some(), "window {w}");
    }
    assert!(!app.views.views_uitk.snap_menu_request, "the snap popup opened");
    // Closing the Frame Debugger turns capture off.
    app.show.frame_debugger = false;
    frames(&mut app, 1);
    assert!(!app.tools.frame_debugger.enabled);
    app.shutdown();
}

#[test]
fn delete_key_deletes_objects_selected_in_the_hierarchy() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = open_app(dir.path());
    frames(&mut app, 2);
    let go = app.create_object("Doomed", None);
    app.select(go);
    // The Hierarchy has the focus; the mouse is not over the Scene view.
    assert!(app.run_test_command("focus:Hierarchy"));
    frames(&mut app, 2);
    assert!(!app.scene_hovered && !app.scene_focused);
    gui::add_key_event(gui::Key::Delete, true);
    frames(&mut app, 1);
    gui::add_key_event(gui::Key::Delete, false);
    frames(&mut app, 1);
    assert!(!app.scene().is_alive(go));
    app.shutdown();
}
