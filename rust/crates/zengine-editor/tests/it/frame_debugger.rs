//! The Frame Debugger window on a headless renderer: the Game view's captured events, stepping through them with
//! the automation commands, and capture turned off when the window closes.

use zengine_editor::app::{Args, EditorApp};
use zengine_editor::gui;
use zengine_math::Vec2;
use zengine_render::Renderer;

const SIZE: Vec2 = Vec2 { x: 1600.0, y: 900.0 };

fn open_app(dir: &std::path::Path) -> Option<EditorApp> {
    let renderer = match Renderer::headless() {
        Ok(r) => r,
        Err(e) if std::env::var_os("CI").is_some() => {
            eprintln!("skipped: {e}");
            return None;
        }
        Err(e) => panic!("{e}"),
    };
    zengine_editor::platform::set_thread_user_data_dir(Some(dir.join("user")));
    gui::reset();
    gui::use_local_clipboard(true);
    let root = dir.join("Proj");
    assert!(zengine_engine::create_project_on_disk(&root, "Proj"));
    zengine_editor::register_panels();
    let mut app = EditorApp::new(Args::default());
    app.ephemeral = true;
    app.shortcuts.dir = Some(dir.join("Shortcuts"));
    app.register_commands();
    assert!(app.open_project(&root));
    app.renderer = Some(renderer);
    Some(app)
}

fn frames(app: &mut EditorApp, n: usize) {
    for _ in 0..n {
        app.frame(1.0 / 60.0, SIZE);
        // As the main loop does after the editor's frame.
        app.render_views();
        app.frame_counter += 1;
    }
}

fn events(app: &EditorApp) -> Vec<(String, String)> {
    app.renderer.as_ref().unwrap().frame_events().iter().map(|e| (e.pass.clone(), e.name.clone())).collect()
}

#[test]
fn frame_debugger_captures_the_game_view() {
    let dir = tempfile::tempdir().unwrap();
    let Some(mut app) = open_app(dir.path()) else { return };
    frames(&mut app, 2);
    assert!(events(&app).is_empty(), "nothing is recorded before the Frame Debugger is enabled");

    assert!(app.run_test_command("frame-debug"));
    frames(&mut app, 4);
    let all = events(&app);
    assert!(gui::find_window_by_name("Frame Debugger").is_some());
    assert!(all.iter().any(|(p, _)| p == "Opaque"), "{all:?}");
    // The default scene's objects show up by name, in passes.
    let opaque: Vec<&str> = all.iter().filter(|(p, _)| p == "Opaque").map(|(_, n)| n.as_str()).collect();
    assert!(!opaque.is_empty() && opaque.iter().all(|n| !n.is_empty()), "{opaque:?}");

    // Selecting an event keeps the whole list (the frame is drawn up to it).
    assert!(app.run_test_command("frame-event:1"));
    frames(&mut app, 2);
    assert_eq!(app.frame_debugger.selected, 1);
    assert_eq!(events(&app), all);

    // Closing the window turns capture off: later frames are no longer recorded.
    app.show.frame_debugger = false;
    frames(&mut app, 2);
    assert!(!app.frame_debugger.enabled);
    let before = app.renderer.as_ref().unwrap().frame_events().len();
    app.engine.scene().borrow_mut().create("Added later", None);
    frames(&mut app, 2);
    assert_eq!(app.renderer.as_ref().unwrap().frame_events().len(), before);
    app.shutdown();
}
