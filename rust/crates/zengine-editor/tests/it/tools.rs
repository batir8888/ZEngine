//! Settings, dialogs and tool windows (group D): Preferences, Project Settings, dialogs, toasts, Build Settings and
//! the player build, References / Export / Import Package, Memory Profiler, Profiler, Package Manager, Test Runner,
//! Version Control and Shortcuts, driven headless.

use std::path::{Path, PathBuf};

use zengine_core::Json;
use zengine_editor::app::{Args, Dialog, EditorApp};
use zengine_editor::gui;
use zengine_editor::panels::build_pipeline::{BuildReport, Target, player_file_name};
use zengine_editor::panels::dev_tools_uitk::{aggregate_status, script_location};
use zengine_editor::panels::profiler_window::{SortBy, State as ProfilerState, build_rows, frame_stats};
use zengine_math::Vec2;
use zengine_platform::Profiler;
use zengine_render::GraphicsApi;
use zengine_ui::uitk::{Button, Element, Event, EventType, Label, TextField, Toggle};

const SIZE: Vec2 = Vec2 { x: 1600.0, y: 900.0 };

fn open_app(dir: &Path) -> EditorApp {
    zengine_editor::platform::set_thread_user_data_dir(Some(dir.join("user")));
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

/// The root of a toolkit window drawn before.
fn window_root(app: &EditorApp, name: &str) -> Element {
    app.toolkit_host(name).unwrap_or_else(|| panic!("toolkit window {name}")).root()
}

fn labels(root: Element) -> Vec<String> {
    root.query("", "", "Label").into_iter().map(|l| l.text()).collect()
}

fn has_label(root: Element, text: &str) -> bool {
    labels(root).iter().any(|l| l == text)
}

fn button(root: Element, text: &str) -> Element {
    root.query("", "", "Button")
        .into_iter()
        .find(|b| b.downcast::<Button>().is_some_and(|_| b.text() == text))
        .unwrap_or_else(|| panic!("button {text}"))
}

fn click(e: Element) {
    let mut ev = Event::new(EventType::Click);
    ev.target = Some(e);
    e.send_event(&mut ev);
}

/// A text field by its label.
fn text_field(root: Element, label: &str) -> zengine_ui::uitk::Handle<TextField> {
    root.query("", "", "TextField")
        .into_iter()
        .filter_map(|e| e.downcast::<TextField>())
        .find(|t| t.label_element().is_some_and(|l| l.text() == label))
        .unwrap_or_else(|| panic!("text field {label}"))
}

#[test]
fn helpers_parse_stack_locations_and_aggregate_statuses() {
    assert_eq!(
        script_location("   at Foo.Bar () in Assets/Tests/FooTests.cs:42 "),
        Some(("Assets/Tests/FooTests.cs".to_string(), 42))
    );
    assert_eq!(script_location("at Assets/Readme.txt:3"), None);
    assert_eq!(script_location("no location"), None);
    let s = |v: &[&str]| aggregate_status(&v.iter().map(|x| x.to_string()).collect::<Vec<_>>());
    assert_eq!(s(&["Passed", "Passed"]), "Passed");
    assert_eq!(s(&["Passed", ""]), "");
    assert_eq!(s(&["Passed", "Failed"]), "Failed");
    assert_eq!(s(&["Passed", "Skipped"]), "Skipped");
    assert_eq!(s(&[]), "");
}

#[test]
fn project_settings_and_preferences_edit_the_settings() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = open_app(dir.path());
    app.show.settings = true;
    app.show.prefs = true;
    frames(&mut app, 3);
    let root = window_root(&app, "Project Settings");
    // Text fields write the settings.
    let product = text_field(root, "Product name");
    assert_eq!(product.value(), "Proj");
    product.set_value("Renamed", true);
    frames(&mut app, 1);
    assert_eq!(app.engine.settings().product_name, "Renamed");
    // One page shows at a time: Player first.
    let shown = |name: &str| !root.query(&format!("page:{name}"), "", "")[0].style().display_none;
    assert!(shown("Player") && !shown("Tags & Layers"));
    // Tags: a row per tag, rebuilt when the list changes; "Tags" opens its page.
    app.engine.settings_mut().tags.push("Enemy".into());
    app.settings_section = "Tags".into();
    frames(&mut app, 2);
    assert!(has_label(root, "Enemy"));
    assert!(app.settings_section.is_empty());
    assert!(shown("Tags & Layers") && !shown("Player"));
    // The search lists the pages whose fields match it.
    let search = root.query("", "st-search", "")[0].downcast::<TextField>().unwrap();
    search.set_value("gravity", true);
    frames(&mut app, 2);
    let items: Vec<String> = root.query("", "st-item", "").iter().map(|b| b.text()).collect();
    assert_eq!(items, vec!["Physics".to_string()]);
    assert!(shown("Physics"));
    search.set_value("", true);
    frames(&mut app, 2);
    assert!(root.query("", "st-item", "").len() >= 9);
    // Collision matrix: one toggle per pair of named layers.
    let names = app.engine.settings().layer_names.iter().filter(|n| !n.is_empty()).count();
    assert_eq!(root.query("", "ed-matrix-cell", "").len(), names * names);
    // Save writes ProjectSettings.json.
    click(button(root, "Save"));
    frames(&mut app, 1);
    let text = std::fs::read_to_string(app.project_root.join("ProjectSettings").join("ProjectSettings.json")).unwrap();
    assert!(text.contains("\"Renamed\"") && text.contains("\"Enemy\""), "{text}");
    // Preferences: the UI scale choice maps to the closest preset.
    app.prefs.ui_scale = 1.24;
    app.toolkit_window("Prefs Test", |f, a| a.build_preferences_ui(f), None, 0.0, 0.0);
    let prefs = window_root(&app, "Prefs Test");
    let scale = prefs
        .query("", "", "DropdownField")
        .into_iter()
        .filter_map(|e| e.downcast::<zengine_ui::uitk::DropdownField>())
        .find(|d| d.choices().first().is_some_and(|c| c == "75%"))
        .expect("UI scale");
    assert_eq!(scale.index(), 4);
    app.shutdown();
}

#[test]
fn editor_theme_colours_and_shapes_persist_and_apply() {
    use zengine_editor::theme::{self, Look};
    let dir = tempfile::tempdir().unwrap();
    let mut app = open_app(dir.path());
    std::fs::create_dir_all(dir.path().join("user")).unwrap();
    std::fs::write(
        dir.path().join("user").join("preferences.json"),
        serde_json::json!({
            "theme": 1,
            "editorTheme": "Light",
            "editorColors": {"Light": {"accent": "#112233", "no-such-token": "#000000"}, "Dark": {"bg-panel": "#101010"}},
            "editorShape": {"radius": 0, "scrollbar": 99},
        })
        .to_string(),
    )
    .unwrap();
    app.load_preferences();
    app.apply_look();
    // The theme by name (the old "theme" index is ignored), its changed colours, the shapes clamped.
    assert_eq!(app.prefs.theme, 2);
    theme::with(|l| {
        assert_eq!(l.theme, 2);
        assert_eq!(l.color("accent"), gui::rgb(0x11, 0x22, 0x33));
        assert_eq!(l.color("bg-panel"), Look::new(2).color("bg-panel"));
        assert_eq!((l.shape.radius, l.shape.tab_radius, l.shape.scrollbar), (0.0, 5.0, 16.0));
    });
    // Only changed colours are written, by theme.
    let j = app.preferences_json();
    assert_eq!(j["editorTheme"], "Light");
    assert_eq!(j["editorColors"], serde_json::json!({"Dark": {"bg-panel": "#101010"}, "Light": {"accent": "#112233"}}));
    assert_eq!(j["editorShape"]["radius"], 0.0);
    // Preferences > Customization: the shapes and a field for every colour.
    app.toolkit_window("Prefs Test", |f, a| a.build_preferences_ui(f), None, 0.0, 0.0);
    let root = window_root(&app, "Prefs Test");
    for label in ["Customization", "Control corners", "Field height", "Scroll bar width"] {
        assert!(has_label(root, label), "{label}");
    }
    for t in theme::TOKENS {
        assert!(has_label(root, t.label), "{}", t.label);
    }
    // A colour field changes the current theme's colour at once and is saved.
    let accent = root
        .query("", "", "ColorField")
        .into_iter()
        .filter_map(|e| e.downcast::<zengine_ui::uitk::ColorField>())
        .find(|c| c.label_element().is_some_and(|l| l.text() == "Accent"))
        .expect("Accent field");
    accent.set_value(zengine_math::Color::rgba(1.0, 0.0, 0.0, 1.0), true);
    app.toolkit_window("Prefs Test", |f, a| a.build_preferences_ui(f), None, 0.0, 0.0);
    assert_eq!(theme::color("accent"), gui::rgb(0xFF, 0, 0));
    assert_eq!(app.preferences_json()["editorColors"]["Light"]["accent"], "#FF0000");
    // Reset colours gives the theme its own back; the look follows.
    click(button(root, "Reset colours"));
    app.toolkit_window("Prefs Test", |f, a| a.build_preferences_ui(f), None, 0.0, 0.0);
    assert_eq!(theme::color("accent"), Look::new(2).color("accent"));
    assert!(app.preferences_json()["editorColors"].get("Light").is_none());
    theme::set(Look::new(0));
    app.shutdown();
}

#[test]
fn graphics_api_list_applies_with_a_restart_dialog() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = open_app(dir.path());
    let supported = GraphicsApi::supported();
    assert_eq!(app.prefs.graphics_apis, supported);
    // The preferences file: unknown and unsupported names are dropped, the order is kept.
    let mut saved = vec!["glide".to_string()];
    saved.extend(supported.iter().rev().map(|g| g.key().to_string()));
    std::fs::create_dir_all(dir.path().join("user")).unwrap();
    std::fs::write(
        dir.path().join("user").join("preferences.json"),
        serde_json::json!({"graphicsApis": saved}).to_string(),
    )
    .unwrap();
    app.load_preferences();
    let reversed: Vec<GraphicsApi> = supported.iter().rev().copied().collect();
    assert_eq!(app.prefs.graphics_apis, reversed);
    assert_eq!(app.preferences_json()["graphicsApis"], serde_json::json!(&saved[1..]));
    app.prefs.graphics_apis = supported.clone();
    app.graphics_api_draft = app.prefs.graphics_api_rows();
    app.toolkit_window("Prefs Test", |f, a| a.build_preferences_ui(f), None, 0.0, 0.0);
    let root = window_root(&app, "Prefs Test");
    for g in &supported {
        assert!(has_label(root, g.name()));
    }
    // Apply follows the edits; moving the first API down makes the next one preferred.
    let apply = button(root, "Apply");
    assert!(!apply.enabled_self());
    if supported.len() > 1 {
        let down = root.query("", "bs-glyph", "").into_iter().find(|b| b.tooltip() == "Move down").expect("Move down");
        click(down);
        app.toolkit_window("Prefs Test", |f, a| a.build_preferences_ui(f), None, 0.0, 0.0);
        assert_eq!(app.graphics_api_draft[0].0, supported[1]);
        app.toolkit_window("Prefs Test", |f, a| a.build_preferences_ui(f), None, 0.0, 0.0);
        assert!(apply.enabled_self());
    }
    // The last enabled API cannot be turned off.
    let only = app.graphics_api_draft[0].0;
    for r in app.graphics_api_draft.iter_mut().skip(1) {
        r.1 = false;
    }
    app.toolkit_window("Prefs Test", |f, a| a.build_preferences_ui(f), None, 0.0, 0.0);
    let row = root.query("", "ed-check-row", "").into_iter().next().expect("API row");
    let toggle = row.query("", "", "Toggle").into_iter().find_map(|e| e.downcast::<Toggle>()).expect("API toggle");
    assert!(toggle.value());
    toggle.set_value(false, true);
    app.toolkit_window("Prefs Test", |f, a| a.build_preferences_ui(f), None, 0.0, 0.0);
    assert!(app.graphics_api_draft[0].1);
    if supported.len() == 1 {
        // A single API: nothing to change, nothing to apply.
        assert!(!apply.enabled_self());
        assert_eq!(app.prefs.graphics_apis, supported);
        app.shutdown();
        return;
    }
    // Apply stores the enabled APIs in order and asks for a restart; Later keeps the editor running.
    click(button(root, "Apply"));
    app.toolkit_window("Prefs Test", |f, a| a.build_preferences_ui(f), None, 0.0, 0.0);
    assert_eq!(app.prefs.graphics_apis, vec![only]);
    assert_eq!(app.dialog, Dialog::RestartRequired);
    frames(&mut app, 2);
    let dlg = window_root(&app, "Dialog");
    assert!(has_label(dlg, "Restart the editor to apply it."));
    click(button(dlg, "Later"));
    frames(&mut app, 1);
    assert_eq!(app.dialog, Dialog::None);
    assert!(!app.restart_requested);
    app.shutdown();
}

#[test]
fn lighting_content_edits_the_scene_settings() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = open_app(dir.path());
    frames(&mut app, 1);
    app.toolkit_window("Lighting Test", |f, a| a.build_lighting_ui(f), None, 0.0, 0.0);
    let root = window_root(&app, "Lighting Test");
    let fog = root
        .query("", "", "DropdownField")
        .into_iter()
        .filter_map(|e| e.downcast::<zengine_ui::uitk::DropdownField>())
        .find(|d| d.choices().first().is_some_and(|c| c == "Off"))
        .expect("fog mode");
    fog.set_index(1, true);
    app.toolkit_window("Lighting Test", |f, a| a.build_lighting_ui(f), None, 0.0, 0.0);
    assert_eq!(app.scene().settings.fog_mode, 1);
    frames(&mut app, 1);
    assert!(app.engine.scene_dirty() || app.undo.can_undo());
    app.shutdown();
}

#[test]
fn dialogs_show_and_close() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = open_app(dir.path());
    frames(&mut app, 1);
    app.dialog = Dialog::DeleteAsset;
    app.dialog_text = "Assets/Nothing.txt".into();
    frames(&mut app, 2);
    assert!(gui::find_window_by_name("Delete Asset").is_some_and(gui::window_visible));
    let root = window_root(&app, "Dialog");
    assert!(has_label(root, "Delete 'Assets/Nothing.txt'?"));
    click(button(root, "Cancel"));
    frames(&mut app, 1);
    assert_eq!(app.dialog, Dialog::None);
    // Save Layout: the Save button follows the name.
    app.dialog = Dialog::SaveLayout;
    app.name_buf.clear();
    frames(&mut app, 2);
    let root = window_root(&app, "Dialog");
    assert!(!button(root, "Save").enabled_self());
    app.name_buf = "Mine".into();
    frames(&mut app, 1);
    assert!(button(root, "Save").enabled_self());
    click(button(root, "Cancel"));
    frames(&mut app, 1);
    assert_eq!(app.dialog, Dialog::None);
    // Toasts: a status message shows a toast.
    app.set_status("Hello toast", 1);
    frames(&mut app, 1);
    assert!(gui::find_window_by_name("##Toasts").is_some());
    let host = app.workspace.dialogs_uitk.toast_host.as_ref().expect("toast host");
    assert!(has_label(host.root(), "Hello toast"));
    // Content Drawer slides in and closes with Escape.
    app.toggle_content_drawer();
    frames(&mut app, 3);
    assert!(app.workspace.dialogs_uitk.drawer_t > 0.0);
    gui::add_key_event(gui::Key::Escape, true);
    frames(&mut app, 1);
    gui::add_key_event(gui::Key::Escape, false);
    frames(&mut app, 1);
    assert!(!app.content_drawer_open());
    app.shutdown();
}

/// A fake editor folder: the player executable and a managed runtime file.
fn fake_editor_dir(dir: &Path) -> PathBuf {
    let exe = dir.join("EditorBin");
    std::fs::create_dir_all(exe.join("managed")).unwrap();
    std::fs::write(exe.join(player_file_name()), b"player").unwrap();
    std::fs::write(exe.join("managed").join("ZEngine.dll"), b"dll").unwrap();
    std::fs::write(exe.join("managed").join("Microsoft.CodeAnalysis.dll"), b"roslyn").unwrap();
    std::fs::write(exe.join("managed").join("ZEngine.pdb"), b"pdb").unwrap();
    std::fs::write(
        exe.join("managed").join("ZEngine.runtimeconfig.json"),
        r#"{"runtimeOptions": {"framework": {"name": "Microsoft.NETCore.App", "version": "10.0.0"}}}"#,
    )
    .unwrap();
    // A .NET runtime bundled with the editor: the builds take it from here.
    let dotnet = exe.join("dotnet");
    std::fs::create_dir_all(dotnet.join("host/fxr/10.0.5")).unwrap();
    std::fs::write(dotnet.join("host/fxr/10.0.5").join(HOSTFXR), b"fxr").unwrap();
    for v in ["9.0.0", "10.0.2", "10.0.5"] {
        std::fs::create_dir_all(dotnet.join("shared/Microsoft.NETCore.App").join(v)).unwrap();
        std::fs::write(dotnet.join("shared/Microsoft.NETCore.App").join(v).join("System.Private.CoreLib.dll"), b"c")
            .unwrap();
    }
    std::fs::write(dotnet.join("LICENSE.txt"), b"MIT").unwrap();
    std::fs::write(dotnet.join("dotnet.exe"), b"muxer").unwrap();
    exe
}

const HOSTFXR: &str = if cfg!(windows) { "hostfxr.dll" } else { "libhostfxr.so" };

/// A release build for Windows takes neither DXC's library nor its executable: the game starts from the build's DXIL.
#[cfg(windows)]
#[test]
fn windows_build_leaves_the_dxc_library_out() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = open_app(dir.path());
    frames(&mut app, 1);
    app.exe_dir = fake_editor_dir(dir.path());
    let bin = app.exe_dir.join("dxc").join("bin").join("x64");
    std::fs::create_dir_all(&bin).unwrap();
    for n in ["dxc.exe", "dxcompiler.dll", "dxil.dll"] {
        std::fs::write(bin.join(n), b"x").unwrap();
    }
    let out = dir.path().join("Out");
    let (ok, msg) = app.build_player(&out);
    assert!(ok, "{msg}");
    // The own Direct3D 12 takes the DXIL of the build; only wgpu compiled shaders at the game's start.
    assert!(!out.join("dxc").exists());
}

#[test]
fn player_build_copies_the_game_incrementally() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = open_app(dir.path());
    frames(&mut app, 1);
    let out = dir.path().join("Out");
    // No player next to the editor: a clear failure, saved in the report.
    app.exe_dir = dir.path().join("Empty");
    let (ok, msg) = app.build_player(&out);
    assert!(!ok);
    assert!(msg.contains(player_file_name()), "{msg}");
    let report = std::fs::read_to_string(app.project_root.join("Library").join("LastBuildReport.json")).unwrap();
    assert!(report.contains("\"result\": \"Failed\""));

    app.exe_dir = fake_editor_dir(dir.path());
    let start = app.engine.settings().start_scene.clone();
    app.engine.settings_mut().build_scenes = vec![zengine_engine::BuildScene { path: start.clone(), enabled: true }];
    let (ok, msg) = app.build_player(&out);
    assert!(ok, "{msg}");
    let exe = if cfg!(windows) { "Proj.exe" } else { "Proj" };
    assert!(out.join(exe).is_file());
    assert!(out.join("game.pak").is_file(), "desktop build packs content into game.pak");
    assert!(!out.join("Assets").exists(), "Assets/ is packed into game.pak, not loose on disk");
    assert!(!out.join("Library").exists(), "Library/ is packed into game.pak, not loose on disk");
    assert!(!out.join("ProjectSettings").exists(), "ProjectSettings/ is packed into game.pak");
    let pak = zengine_core::pak::PakArchive::open(&out.join("game.pak")).expect("desktop game.pak");
    assert!(pak.has_file(&start));
    assert!(pak.has_file("ProjectSettings/ProjectSettings.json"));
    assert!(out.join("managed").join("ZEngine.dll").is_file());
    assert!(!out.join("managed").join("Microsoft.CodeAnalysis.dll").exists(), "Roslyn is editor-only");
    assert!(!out.join("managed").join("ZEngine.pdb").exists(), "no symbols outside development builds");
    let dxc_exe = if cfg!(windows) { "dxc/bin/x64/dxc.exe" } else { "dxc/bin/dxc" };
    assert!(!out.join(dxc_exe).exists(), "no shader compiler outside development builds");
    // The .NET runtime goes along: hostfxr, the newest accepted framework and the license, not the muxer.
    let dotnet = out.join("dotnet");
    assert!(dotnet.join("host/fxr/10.0.5").join(HOSTFXR).is_file());
    assert!(dotnet.join("shared/Microsoft.NETCore.App/10.0.5/System.Private.CoreLib.dll").is_file());
    assert!(!dotnet.join("shared/Microsoft.NETCore.App/10.0.2").exists());
    assert!(!dotnet.join("shared/Microsoft.NETCore.App/9.0.0").exists());
    assert!(dotnet.join("LICENSE.txt").is_file() && !dotnet.join("dotnet.exe").exists());
    assert_eq!(app.tools.build_pipeline.last_build_exe, out.join(exe));
    let r = app.tools.build_pipeline.last_build.clone();
    assert!(r.success && r.copied > 0 && r.files.iter().any(|f| f.1 == "Scenes"));
    // The shaders are precompiled inside game.pak: at least the built-in programs' stages.
    let shaders = r.files.iter().filter(|f| f.1 == "Shaders").count();
    assert!(shaders >= zengine_render::renderer::BUILTIN_STAGES.len(), "{shaders} precompiled stages");
    let shipped = pak.dir_children("Library/ShaderCache").map_or(0, |c| c.len());
    assert_eq!(shipped, shaders);
    drop(pak);
    assert!(r.steps.iter().any(|s| s.0 == "Compile shaders"));
    assert!(r.steps.iter().any(|s| s.0 == "Pack game.pak"));
    assert_eq!(r.platform, if cfg!(windows) { "WindowsStandalone64" } else { "LinuxStandalone64" });
    assert!(r.files.array_windows().all(|[a, b]| a.2 >= b.2), "largest first");
    // The report round-trips through its JSON.
    let back = BuildReport::from_json(&r.to_json());
    assert_eq!(back.files, r.files);
    assert_eq!(back.steps.len(), r.steps.len());
    assert_eq!((back.copied, back.skipped, back.total_size), (r.copied, r.skipped, r.total_size));
    // Second build: everything up to date (ProjectSettings.json is saved again by every build); files of earlier
    // builds are removed (Logs stay).
    std::fs::write(out.join("stale.txt"), b"x").unwrap();
    std::fs::create_dir_all(out.join("Logs")).unwrap();
    std::fs::write(out.join("Logs").join("player.log"), b"log").unwrap();
    let (ok, msg) = app.build_player(&out);
    assert!(ok, "{msg}");
    let r = &app.tools.build_pipeline.last_build;
    assert!(r.copied <= 1, "{r:?}");
    assert!(r.skipped > 0);
    assert_eq!(r.removed, 1);
    assert!(!out.join("stale.txt").exists() && out.join("Logs").join("player.log").exists());
    // A dedicated server build has boot.json for the player.
    app.engine.settings_mut().server_build = true;
    let (ok, _) = app.build_player(&out);
    assert!(ok);
    assert!(zengine_player_boot(&out));
    // The other platform: without its prebuilt player the build names the folder it looks in.
    app.engine.settings_mut().server_build = false;
    let other = if cfg!(windows) { Target::Linux } else { Target::Windows };
    app.engine.settings_mut().build_target = if other == Target::Linux { 1 } else { 0 };
    let other_out = dir.path().join("OtherOut");
    let (ok, msg) = app.build_player(&other_out);
    assert!(!ok && msg.contains(&format!("players{}{}", std::path::MAIN_SEPARATOR, other.rid())), "{msg}");
    // With players/<rid>/ (player, managed and .NET runtimes of that OS, DXC) the build takes everything
    // platform-specific there.
    let players = app.exe_dir.join("players").join(other.rid());
    std::fs::create_dir_all(&players).unwrap();
    std::fs::write(players.join(other.player_file_name()), b"other player").unwrap();
    let other_fxr = if other == Target::Windows { "hostfxr.dll" } else { "libhostfxr.so" };
    let dotnet = players.join("dotnet");
    std::fs::create_dir_all(dotnet.join("host/fxr/10.0.7")).unwrap();
    std::fs::write(dotnet.join("host/fxr/10.0.7").join(other_fxr), b"fxr").unwrap();
    let fw = dotnet.join("shared/Microsoft.NETCore.App/10.0.7");
    std::fs::create_dir_all(&fw).unwrap();
    std::fs::write(fw.join("System.Private.CoreLib.dll"), b"c").unwrap();
    // The editor's ZEngine.dll is compiled for its own OS: without the other one's the build fails.
    let (ok, msg) = app.build_player(&other_out);
    let missing = players.join("managed").join("ZEngine.dll");
    assert!(!ok && msg.contains(&missing.display().to_string()), "{msg}");
    std::fs::create_dir_all(players.join("managed")).unwrap();
    std::fs::write(&missing, b"other managed").unwrap();
    let (ok, msg) = app.build_player(&other_out);
    assert!(ok, "{msg}");
    assert_eq!(std::fs::read(other_out.join("managed/ZEngine.dll")).unwrap(), b"other managed");
    let exe = if other == Target::Windows { "Proj.exe" } else { "Proj" };
    assert_eq!(std::fs::read(other_out.join(exe)).unwrap(), b"other player");
    assert!(other_out.join("dotnet/host/fxr/10.0.7").join(other_fxr).is_file());
    assert!(!other_out.join("dotnet/host/fxr/10.0.5").exists(), "not this machine's runtime");
    assert_eq!(app.tools.build_pipeline.last_build.platform, other.platform());
    assert!(app.tools.build_pipeline.last_build_exe.as_os_str().is_empty(), "a build for another OS does not run here");
    if other == Target::Linux {
        // Linux builds ship SPIR-V + compact `.refl` (no DXIL) packed inside game.pak.
        let linux_pak = zengine_core::pak::PakArchive::open(&other_out.join("game.pak")).expect("linux game.pak");
        let linux_shaders: Vec<String> =
            linux_pak.dir_children("Library/ShaderCache").unwrap().iter().map(|e| e.name.clone()).collect();
        assert!(
            !linux_shaders.iter().any(|n| n.ends_with(".dxil")),
            "Linux build must not ship DXIL: {linux_shaders:?}"
        );
        assert!(linux_shaders.iter().any(|n| n.ends_with(".spv")), "Linux build must ship SPIR-V");
        assert!(linux_shaders.iter().any(|n| n.ends_with(".refl")), "Linux build must ship .refl");
        {
            let _mount = zengine_core::pak::PakGuard::mount(&other_out, other_out.join("game.pak")).unwrap();
            let cache = other_out.join("Library/ShaderCache");
            assert!(zengine_core::files::is_dir(&cache));
            zengine_render::program::add_shipped_cache(cache.clone());
            assert!(zengine_render::program::shipped_has_spirv());
            zengine_render::program::remove_shipped_cache(&cache);
        }
        // Built on Windows: a tar.gz keeps the executable bit of the player and packs game.pak.
        let archive = dir.path().join("OtherOut.tar.gz");
        let gz = flate2::read::GzDecoder::new(std::fs::File::open(&archive).unwrap());
        let mut tar = tar::Archive::new(gz);
        let modes: Vec<(String, u32)> = tar
            .entries()
            .unwrap()
            .map(|e| {
                let e = e.unwrap();
                (e.path().unwrap().to_string_lossy().replace('\\', "/"), e.header().mode().unwrap())
            })
            .collect();
        assert!(modes.contains(&("OtherOut/Proj".into(), 0o755)), "{modes:?}");
        assert!(modes.contains(&("OtherOut/game.pak".into(), 0o644)), "{modes:?}");
    }
    // NativeAOT compiles for this machine's OS only, and needs managed/aot/ZEngine.dll (the flavor without Roslyn).
    app.engine.settings_mut().scripting_backend = 1;
    let (ok, msg) = app.build_player(&other_out);
    assert!(!ok && msg.contains("NativeAOT compiles for the OS it runs on only"), "{msg}");
    assert_eq!(app.tools.build_pipeline.last_build.scripting_backend, "NativeAOT");
    app.engine.settings_mut().build_target = -1;
    let (ok, msg) = app.build_player(&out);
    assert!(!ok && msg.contains(&format!("aot{}ZEngine.dll", std::path::MAIN_SEPARATOR)), "{msg}");
    app.engine.settings_mut().scripting_backend = 0;
    // Web: without players/web/ the build names it; with it, the output folder holds the page, the player and
    // game.pak (the game with shaders precompiled for WebGL 2), and Build And Run opens the page.
    app.engine.settings_mut().build_target = 2;
    app.engine.settings_mut().product_name = "A <Web> Game".into();
    // A compressed texture: BC in the project's import cache, ETC1S (Basis) in the web build.
    let px: Vec<u8> = (0..32 * 32).flat_map(|i| [(i % 32 * 8) as u8, (i / 32 * 8) as u8, 70, 255]).collect();
    assert!(zengine_assets::save_png(&app.project_root.join("Assets/Web.png"), 32, 32, &px));
    app.db().refresh();
    let mut s = app.db().texture_import_settings("Assets/Web.png");
    s.compression = 1;
    assert!(app.db().set_texture_import_settings("Assets/Web.png", &s));
    let web_tex = app.db().ref_from_path("Assets/Web.png");
    // Reference Assets/Web.png from the build scene so asset pruning includes it.
    let start_abs = app.project_root.join(&start);
    let start_orig = std::fs::read_to_string(&start_abs).unwrap_or_else(|_| "{}".into());
    std::fs::write(&start_abs, format!("{{\"webTex\":\"{web_tex}\"}}")).unwrap();
    app.db().refresh();
    let web_ptex = format!("Library/Imported/{web_tex}/texture.ptex");
    let format_of = |ptex: &[u8]| i32::from_le_bytes(ptex[40..44].try_into().unwrap());
    let web_out = dir.path().join("WebOut");
    let (ok, msg) = app.build_player(&web_out);
    assert!(!ok && msg.contains(&format!("players{}web", std::path::MAIN_SEPARATOR)), "{msg}");
    let web = app.exe_dir.join("players").join("web");
    std::fs::create_dir_all(&web).unwrap();
    std::fs::write(web.join("zengine-player.js"), b"js").unwrap();
    std::fs::write(web.join("zengine_player.wasm"), b"wasm").unwrap();
    let (ok, msg) = app.build_player(&web_out);
    assert!(ok, "{msg}");
    let mut names: Vec<String> =
        std::fs::read_dir(&web_out).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    names.sort();
    assert_eq!(names, ["game.pak", "index.html", "zengine-player.js", "zengine_player.wasm.z"]);
    let mut wasm = Vec::new();
    let z = std::fs::read(web_out.join("zengine_player.wasm.z")).unwrap();
    std::io::Read::read_to_end(&mut flate2::read::DeflateDecoder::new(&z[..]), &mut wasm).unwrap();
    assert_eq!(wasm, b"wasm", "WebAssembly goes deflated");
    let page = std::fs::read_to_string(web_out.join("index.html")).unwrap();
    assert!(page.contains("<title>A &lt;Web&gt; Game</title>") && page.contains("game.pak"), "{page}");
    assert!(page.contains("fetchWasm('zengine_player.wasm')") && page.contains("deflate-raw"), "{page}");
    let pak = std::fs::read(web_out.join("game.pak")).unwrap();
    assert_eq!(&pak[..8], b"ZENGPAK2");
    let len = u32::from_le_bytes(pak[8..12].try_into().unwrap()) as usize;
    let index: Vec<Json> = serde_json::from_slice(&pak[12..12 + len]).unwrap();
    // Files deflate shrinks go raw-deflated (`packed` bytes), the others as they are; each unpacks to its source.
    let mut at = 12 + len;
    let mut deflated = 0;
    for f in &index {
        let (rel, size) = (f["path"].as_str().unwrap(), f["size"].as_u64().unwrap() as usize);
        let stored = &pak[at..at + f["packed"].as_u64().map_or(size, |n| n as usize)];
        at += stored.len();
        let data = if f.get("packed").is_some() {
            deflated += 1;
            let mut d = Vec::new();
            std::io::Read::read_to_end(&mut flate2::read::DeflateDecoder::new(stored), &mut d).unwrap();
            d
        } else {
            stored.to_vec()
        };
        assert_eq!(data.len(), size, "{rel}");
        if rel == "ProjectSettings/ProjectSettings.json" {
            assert_eq!(data, std::fs::read(app.project_root.join(rel)).unwrap());
        }
        if rel == web_ptex {
            assert_eq!(format_of(&data), zengine_assets::TextureFormat::Basis as i32, "the web build's texture");
        }
    }
    assert_eq!(at, pak.len());
    assert!(deflated > 0, "{index:?}");
    let paths: Vec<&str> = index.iter().map(|f| f["path"].as_str().unwrap()).collect();
    assert!(paths.contains(&start.as_str()), "{paths:?}");
    assert!(paths.contains(&"ProjectSettings/ProjectSettings.json"), "{paths:?}");
    assert!(paths.contains(&web_ptex.as_str()), "{paths:?}");
    // The browser has no system fonts: an editor without fonts/ (run from rust/target) ships the repository's.
    assert!(paths.contains(&"fonts/DefaultFont.ttf"), "{paths:?}");
    // Web builds skip unused desktop BC7 compression when no desktop cache exists, and never create Library/WebBuild.
    assert!(!app.project_root.join(&web_ptex).exists(), "web build skips unused BC7 import");
    assert!(!app.project_root.join("Library/WebBuild").exists(), "web build packs directly without Library/WebBuild");
    // Rebuilding unchanged web build hits incremental game.pak reuse (0 recompressed entries).
    let (ok, msg) = app.build_player(&web_out);
    assert!(ok, "{msg}");
    assert_eq!(app.tools.build_pipeline.last_build.copied, 0, "incremental web pak skips unchanged entries");
    assert!(app.tools.build_pipeline.last_build.skipped > 0);
    // If the project already has a BC7 desktop cache, a web build keeps it intact while shipping Basis in game.pak.
    app.db().import_textures(std::slice::from_ref(&web_tex), false);
    let (ok, msg) = app.build_player(&web_out);
    assert!(ok, "{msg}");
    let project_ptex = std::fs::read(app.project_root.join(&web_ptex)).unwrap();
    assert_eq!(format_of(&project_ptex), zengine_assets::TextureFormat::Bc7 as i32, "the project keeps BC7");
    assert!(!paths.iter().any(|p| p.starts_with("managed/") || p.starts_with("dotnet/")), "{paths:?}");
    let shaders = paths.iter().filter(|p| p.starts_with("Library/ShaderCache/")).count();
    assert!(shaders >= zengine_render::renderer::BUILTIN_STAGES.len(), "{shaders} precompiled stages");
    let r = &app.tools.build_pipeline.last_build;
    assert_eq!(r.platform, "WebGL");
    assert!(r.steps.iter().any(|s| s.0 == "Pack web") && r.steps.iter().any(|s| s.0 == "Encode web textures"));
    assert_eq!(app.tools.build_pipeline.last_build_exe, web_out.join("index.html"));
    // Build And Run serves the folder: the page, the player, nothing outside the folder.
    let url = zengine_editor::panels::web_server::serve(&web_out).unwrap();
    let addr = url.trim_start_matches("http://").trim_end_matches('/').to_owned();
    let get_with = |path: &str, headers: &str| {
        use std::io::{Read, Write};
        let mut s = std::net::TcpStream::connect(&addr).unwrap();
        write!(s, "GET {path} HTTP/1.1\r\nHost: {addr}\r\n{headers}\r\n").unwrap();
        s.shutdown(std::net::Shutdown::Write).unwrap();
        let mut text = String::new();
        s.read_to_string(&mut text).unwrap();
        text
    };
    let get = |path: &str| get_with(path, "");
    let page = get("/");
    assert!(page.starts_with("HTTP/1.1 200") && page.contains("A &lt;Web&gt; Game"), "{page}");
    let js = get("/zengine-player.js?v=1");
    assert!(js.starts_with("HTTP/1.1 200") && js.ends_with("\r\n\r\njs"), "{js}");
    // A file the browser has is answered with 304 and no body, until a build rewrites it.
    let tag = js.lines().find_map(|l| l.strip_prefix("ETag: ")).expect("an ETag").to_owned();
    let again = get_with("/zengine-player.js", &format!("If-None-Match: {tag}\r\n"));
    assert!(again.starts_with("HTTP/1.1 304") && again.ends_with("\r\n\r\n"), "{again}");
    let other = get_with("/zengine-player.js", "If-None-Match: \"0-0\"\r\n");
    assert!(other.starts_with("HTTP/1.1 200"), "{other}");
    // The page names the files by the build's version (a hash of their contents) and keeps them under it.
    let version = page.split("const BUILD = '").nth(1).and_then(|s| s.split('\'').next()).unwrap_or("");
    assert!(version.len() == 16 && version.chars().all(|c| c.is_ascii_hexdigit()), "{version:?}");
    assert!(get("/../Cargo.toml").starts_with("HTTP/1.1 403"));
    assert!(get("/nope.js").starts_with("HTTP/1.1 404"));
    let _ = std::fs::write(&start_abs, start_orig);
    app.shutdown();
}

/// Textures and OBJ meshes go as their import cache alone (the player reads it without the source); the cache of
/// assets the project no longer has stays out.
#[test]
fn player_build_ships_the_import_cache_instead_of_the_sources() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = open_app(dir.path());
    frames(&mut app, 1);
    app.exe_dir = fake_editor_dir(dir.path());
    let root = app.project_root.clone();
    let px: Vec<u8> = (0..16 * 16).flat_map(|i| [(i * 3) as u8, 90, 30, 255]).collect();
    assert!(zengine_assets::save_png(&root.join("Assets/Wall.png"), 16, 16, &px));
    std::fs::write(root.join("Assets/Bad.png"), b"not an image").unwrap();
    std::fs::write(root.join("Assets/Tri.obj"), b"v 0 0 0\nv 1 0 0\nv 0 1 0\nf 1 2 3\n").unwrap();
    // A glTF model with an external .bin (mesh + sparse morph target) and an external image:
    // builds import it into Library/Imported/<guid>/model.pmdl and omit the .gltf, .bin and model-only image.
    std::fs::create_dir_all(root.join("Assets/Tex")).unwrap();
    std::fs::create_dir_all(root.join("Assets/Models")).unwrap();
    assert!(zengine_assets::save_png(&root.join("Assets/Tex/Face Paint.png"), 16, 16, &px));
    let mut bin = Vec::new();
    for f in [0.0f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0] {
        bin.extend_from_slice(&f.to_le_bytes()); // positions (36 bytes)
    }
    for f in [0.0f32, 0.5, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0] {
        bin.extend_from_slice(&f.to_le_bytes()); // morph target 0 position deltas (36 bytes)
    }
    std::fs::write(root.join("Assets/Models/Hero.bin"), &bin).unwrap();
    let gltf = serde_json::json!({
        "asset": {"version": "2.0"},
        "buffers": [{"uri": "Hero.bin", "byteLength": bin.len()}],
        "bufferViews": [
            {"buffer": 0, "byteOffset": 0, "byteLength": 36},
            {"buffer": 0, "byteOffset": 36, "byteLength": 36}
        ],
        "accessors": [
            {"bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3"},
            {"bufferView": 1, "componentType": 5126, "count": 3, "type": "VEC3"}
        ],
        "meshes": [{
            "name": "HeroMesh",
            "extras": {"targetNames": ["Smile"]},
            "primitives": [{
                "attributes": {"POSITION": 0},
                "targets": [{"POSITION": 1}],
                "material": 0
            }]
        }],
        "nodes": [{"name": "HeroNode", "mesh": 0}],
        "scenes": [{"nodes": [0]}],
        "images": [{"uri": "../Tex/Face%20Paint.png"}],
        "textures": [{"source": 0}],
        "materials": [{"pbrMetallicRoughness": {"baseColorTexture": {"index": 0}}}],
    });
    std::fs::write(root.join("Assets/Models/Hero.gltf"), gltf.to_string()).unwrap();
    let orphan = root.join("Library/Imported/0123456789abcdef0123456789abcdef");
    std::fs::create_dir_all(&orphan).unwrap();
    std::fs::write(orphan.join("texture.ptex"), b"PTEX of a deleted texture").unwrap();
    // Baked lighting as the bake writes it (JSON); builds ship it packed, the lightmaps as half floats.
    let lighting = zengine_gi::LightingData {
        lightmaps: vec![zengine_gi::Lightmap {
            width: 2,
            height: 1,
            texels: vec![[0.25, 1.5, 3.0], [0.1, 0.0, 70000.0]],
        }],
        ..Default::default()
    };
    std::fs::write(root.join("Assets/Main.lighting"), lighting.to_json().to_string()).unwrap();
    assert!(zengine_assets::save_png(&root.join("Assets/Unused.png"), 16, 16, &px));
    app.db().refresh();
    let wall = app.db().ref_from_path("Assets/Wall.png");
    let bad = app.db().ref_from_path("Assets/Bad.png");
    let tri = app.db().ref_from_path("Assets/Tri.obj");
    let hero_ref = app.db().ref_from_path("Assets/Models/Hero.gltf");
    let face_paint = app.db().ref_from_path("Assets/Tex/Face Paint.png");
    let main_light = app.db().ref_from_path("Assets/Main.lighting");
    let unused = app.db().ref_from_path("Assets/Unused.png");
    let start = app.engine.settings().start_scene.clone();
    // Reference the scene's assets (NOT Face Paint.png directly — Hero.gltf pulls it as an external image;
    // NOT Unused.png — it must be pruned).
    std::fs::write(
        root.join(&start),
        serde_json::json!({
            "refs": [wall, bad, tri, hero_ref, main_light]
        })
        .to_string(),
    )
    .unwrap();
    app.db().refresh();
    app.engine.settings_mut().build_scenes = vec![zengine_engine::BuildScene { path: start, enabled: true }];

    let out = dir.path().join("Out");
    let (ok, msg) = app.build_player(&out);
    assert!(ok, "{msg}");
    assert!(out.join("game.pak").is_file());
    assert!(!out.join("Assets").exists() && !out.join("Library").exists());
    {
        let pak = zengine_core::pak::PakArchive::open(&out.join("game.pak")).expect("game.pak");
        assert!(!pak.has_file("Assets/Wall.png") && pak.has_file("Assets/Wall.png.meta"));
        assert!(pak.has_file(&format!("Library/Imported/{wall}/texture.ptex")));
        assert!(!pak.has_file("Assets/Unused.png") && !pak.has_file("Assets/Unused.png.meta"));
        assert!(!pak.has_file(&format!("Library/Imported/{unused}/texture.ptex")));
        assert!(!pak.has_file("Assets/Tri.obj") && pak.has_file("Assets/Tri.obj.meta"));
        assert!(pak.has_file(&format!("Library/Imported/{tri}/mesh.pmesh")));
        assert!(pak.has_file("Assets/Bad.png"), "no cache: the source goes");
        // Hero.gltf is shipped as model.pmdl cache: .gltf, .bin and its model-only external image are omitted.
        assert!(!pak.has_file("Assets/Models/Hero.gltf") && pak.has_file("Assets/Models/Hero.gltf.meta"));
        assert!(!pak.has_file("Assets/Models/Hero.bin"), "external glTF .bin must not be shipped when cached");
        assert!(!pak.has_file("Assets/Tex/Face Paint.png"), "model-only image is embedded inside model.pmdl");
        assert!(pak.has_file(&format!("Library/Imported/{hero_ref}/model.pmdl")));
        assert!(
            !pak.has_file(&format!("Library/Imported/{face_paint}/texture.ptex")),
            "model-only external image must not duplicate its texture.ptex in Library/Imported"
        );
        assert!(!pak.has_file("Library/Imported/0123456789abcdef0123456789abcdef/texture.ptex"));
        let text = String::from_utf8(pak.read_file(zengine_assets::CACHE_ONLY_ASSETS).unwrap()).unwrap();
        let index: Json = serde_json::from_str(&text).unwrap();
        let listed: Vec<(&str, &str)> = index["assets"]
            .as_array()
            .unwrap()
            .iter()
            .map(|a| (a["path"].as_str().unwrap(), a["guid"].as_str().unwrap()))
            .collect();
        assert!(listed.contains(&("Assets/Wall.png", wall.as_str())), "{listed:?}");
        assert!(listed.contains(&("Assets/Tri.obj", tri.as_str())), "{listed:?}");
        assert!(listed.contains(&("Assets/Models/Hero.gltf", hero_ref.as_str())), "{listed:?}");
        assert!(!listed.iter().any(|a| a.0 == "Assets/Bad.png"), "{listed:?}");
        assert!(!listed.iter().any(|a| a.0 == "Assets/Tex/Face Paint.png"), "{listed:?}");
    }

    // The build folder as the player opens it: game.pak mounts automatically and assets load from their caches.
    {
        let mut player = zengine_assets::AssetDatabase::new();
        zengine_anim::install(&mut player);
        player.set_project_root(&out);
        player.refresh();
        let t = player.load_texture(&wall).expect("texture from its cache inside game.pak");
        assert_eq!((t.width, t.height), (16, 16));
        assert_eq!(player.load_mesh(&tri).expect("mesh from its cache inside game.pak").vertices.len(), 3);
        let hero = zengine_anim::load_model(&mut player, &hero_ref).expect("model from model.pmdl inside game.pak");
        assert!(hero.textures[0].as_ref().is_some_and(|t| t.width == 16), "embedded image loaded from model.pmdl");
        let hm = hero.meshes[0].primitives[0].mesh.as_ref().expect("hero mesh");
        assert_eq!(hm.vertices.len(), 3);
        assert_eq!(hm.blend_shapes.len(), 1);
        assert_eq!(hm.blend_shapes[0].name, "Smile");
        assert_eq!(hm.blend_shapes[0].vertices, vec![0]);
        let shipped = zengine_core::files::read_binary_file(out.join("Assets/Main.lighting")).unwrap();
        assert!(shipped.starts_with(zengine_gi::data::PACKED_MAGIC_V3));
        let back = zengine_gi::LightingData::from_bytes(&shipped).unwrap();
        let halfs: Vec<[f32; 3]> = lighting.lightmaps[0]
            .texels
            .iter()
            .map(|t| t.map(|v| zengine_math::f32_from_f16(zengine_math::f16_bits(v))))
            .collect();
        assert_eq!(back.lightmaps[0].texels, halfs);
        assert_eq!(back.lightmaps[0].texels[1][2], f32::INFINITY, "past the half range, as the GPU gets it");
        assert!(zengine_gi::data::is_packed_v3(&player, &main_light));
        assert!(zengine_gi::data::load(&player, &main_light).is_some());
    }

    // A changed source goes again (its cache is stale until the next import).
    std::thread::sleep(std::time::Duration::from_millis(20));
    std::fs::write(root.join("Assets/Tri.obj"), b"v 0 0 0\nv 2 0 0\nv 0 2 0\nv 2 2 0\nf 1 2 3\nf 2 4 3\n").unwrap();
    app.db().invalidate_caches();
    let (ok, msg) = app.build_player(&out);
    assert!(ok, "{msg}");
    {
        let pak = zengine_core::pak::PakArchive::open(&out.join("game.pak")).expect("rebuilt game.pak");
        assert!(!pak.has_file("Assets/Tri.obj"), "the build imports OBJ meshes first");
    }
    let mut player = zengine_assets::AssetDatabase::new();
    player.set_project_root(&out);
    player.refresh();
    assert_eq!(player.load_mesh(&tri).unwrap().vertices.len(), 4, "the new mesh: two triangles on four vertices");
    app.shutdown();
}

fn zengine_player_boot(out: &Path) -> bool {
    let text = std::fs::read_to_string(out.join("boot.json")).unwrap_or_default();
    serde_json::from_str::<Json>(&text).ok().and_then(|j| j.get("server").and_then(Json::as_bool)).unwrap_or(false)
}

#[test]
fn build_profiles_window_lists_profiles_scenes_and_report() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = open_app(dir.path());
    app.exe_dir = fake_editor_dir(dir.path());
    app.show.build = true;
    frames(&mut app, 3);
    let root = window_root(&app, "Build Profiles");
    // Starter profiles are created on first open and default to this machine's platform.
    assert_eq!(app.engine.settings().build_profiles.len(), 3);
    let expected_active = if cfg!(windows) { "Windows" } else { "Linux" };
    assert_eq!(app.engine.settings().active_build_profile, expected_active);
    assert!(has_label(root, expected_active));
    let host_btn_label = format!("{expected_active}  (PC)");
    let host_btn = button(root, &host_btn_label);
    let web_btn = button(root, "Web");
    assert!(host_btn.has_class("st-item--on"));
    assert!(!web_btn.has_class("st-item--on"));
    web_btn.panel().unwrap().set_focus(Some(web_btn));
    click(web_btn);
    frames(&mut app, 2);
    assert_eq!(app.engine.settings().active_build_profile, "Web");
    assert!(web_btn.has_class("st-item--on"), "selection highlight must update while the button still has focus");
    assert!(!host_btn.has_class("st-item--on"));
    assert!(has_label(root, "Web"));
    host_btn.panel().unwrap().set_focus(Some(host_btn));
    click(host_btn);
    frames(&mut app, 2);
    assert_eq!(app.engine.settings().active_build_profile, expected_active);
    assert!(host_btn.has_class("st-item--on"));
    assert!(!web_btn.has_class("st-item--on"));
    // An empty list starts from the start scene.
    let start = app.engine.settings().start_scene.clone();
    assert_eq!(app.engine.settings().scenes_in_build(), vec![start.clone()]);
    assert!(has_label(root, &start));
    let out = {
        let s = app.engine.settings();
        s.default_profile_output(s.active_profile().unwrap(), &app.project_root)
    };
    click(button(root, "Build"));
    frames(&mut app, 2);
    assert!(app.tools.build_pipeline.last_build.success, "{:?}", app.tools.build_pipeline.last_build);
    assert_eq!(app.tools.build_pipeline.last_build.profile, expected_active);
    assert!(out.is_dir());
    assert!(has_label(root, "Last Build"));

    // Add, duplicate and delete profiles from the UI.
    click(button(root, "+ Add"));
    frames(&mut app, 2);
    assert_eq!(app.engine.settings().build_profiles.len(), 4);
    assert_eq!(app.engine.settings().active_build_profile, "New Profile");
    click(button(root, "Duplicate"));
    frames(&mut app, 2);
    assert_eq!(app.engine.settings().build_profiles.len(), 5);
    assert_eq!(app.engine.settings().active_build_profile, "New Profile Copy");
    click(button(root, "Delete"));
    frames(&mut app, 2);
    assert_eq!(app.engine.settings().build_profiles.len(), 4);

    // Profile scene override replaces the scene list shipped in the built ProjectSettings.json.
    let alt_scene = "Assets/Scenes/Alt.scene";
    let alt_abs = app.project_root.join(alt_scene);
    std::fs::create_dir_all(alt_abs.parent().unwrap()).unwrap();
    std::fs::write(&alt_abs, "{}").unwrap();
    app.db().refresh();
    {
        let mut s = app.engine.settings_mut();
        let prof = s.active_profile_mut().unwrap();
        prof.override_scenes = true;
        prof.scenes = vec![zengine_engine::BuildScene { path: alt_scene.into(), enabled: true }];
    }
    let override_out = dir.path().join("OverrideOut");
    let (ok, msg) = app.build_player(&override_out);
    assert!(ok, "{msg}");
    assert_eq!(app.tools.build_pipeline.last_build.scenes, vec![alt_scene]);
    let shipped = zengine_engine::ProjectSettings::read(&override_out);
    assert_eq!(shipped.scenes_in_build(), vec![alt_scene]);

    // --build-profile selects a named profile or fails cleanly if missing.
    app.args.build_profile = expected_active.into();
    let host_out = dir.path().join("HostOut");
    let (ok, msg) = app.build_player(&host_out);
    assert!(ok, "{msg}");
    assert_eq!(app.tools.build_pipeline.last_build.profile, expected_active);
    assert_eq!(app.tools.build_pipeline.last_build.scenes, vec![start]);
    app.args.build_profile = "MissingProfile".into();
    let (ok, msg) = app.build_player(&host_out);
    assert!(!ok && msg.contains("MissingProfile"), "{msg}");
    app.shutdown();
}

#[test]
fn asset_tool_windows() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = open_app(dir.path());
    frames(&mut app, 1);
    let start = app.engine.settings().start_scene.clone();
    // References.
    assert!(app.run_test_command(&format!("deps:{start}")));
    frames(&mut app, 3);
    let root = window_root(&app, "References");
    assert!(has_label(root, &format!("Dependencies of {start}")));
    // Export Package: the selected count is on the button.
    assert!(app.run_test_command(&format!("export-package:{start}")));
    app.asset_ops.export_include_deps = false;
    app.refresh_export_dependencies();
    frames(&mut app, 3);
    let root = window_root(&app, "Export Package");
    assert!(root.query("", "", "Button").iter().any(|b| b.text() == "Export 1 asset(s)"), "{:?}", labels(root));
    let pkg = dir.path().join("Test.zenginepackage");
    app.asset_ops.export_path = pkg.to_string_lossy().into_owned();
    frames(&mut app, 1);
    click(button(root, "Export 1 asset(s)"));
    frames(&mut app, 1);
    assert!(pkg.is_file());
    assert!(!app.show.export_package);
    // Import Package lists the package's items.
    app.open_import_package(&pkg);
    frames(&mut app, 3);
    let root = window_root(&app, "Import Package");
    assert!(root.query("", "", "Button").iter().any(|b| b.text().starts_with("Import ")));
    app.shutdown();
}

#[test]
fn memory_profiler_captures_snapshots() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = open_app(dir.path());
    frames(&mut app, 1);
    assert!(app.run_test_command("memory-capture"));
    let files: Vec<PathBuf> = std::fs::read_dir(app.memory_capture_dir()).unwrap().map(|e| e.unwrap().path()).collect();
    assert_eq!(files.len(), 1);
    let snap: Json = serde_json::from_str(&std::fs::read_to_string(&files[0]).unwrap()).unwrap();
    let keys: Vec<&str> = snap.as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(
        keys,
        ["time", "scene", "process", "gpuBreakdown", "nativeTags", "items", "objects", "components", "managed"]
    );
    assert!(snap["objects"].as_u64().unwrap() > 0);
    assert!(
        snap["components"].get("Transform").is_some() || snap["components"].as_object().is_some_and(|c| !c.is_empty())
    );
    frames(&mut app, 3);
    let root = window_root(&app, "Memory Profiler");
    assert!(has_label(root, "Summary"));
    assert!(app.tools.memory_profiler.selected.starts_with("Snapshot "));
    app.shutdown();
}

#[test]
fn profiler_call_tree_rows() {
    let mut p = Profiler::default();
    p.add_in("Render.Scene", None, 4.0);
    p.add_in("Render.Gather", Some("Render.Scene"), 1.0);
    p.add_in("Engine.Tick", None, 2.0);
    p.add("Idle", 0.0);
    p.add("GPU.Opaque", 0.5);
    p.add("GPU.Post", 0.25);
    p.add("Frame", 10.0);
    p.next_frame();
    let mut st = ProfilerState::default();
    let tree = |st: &ProfilerState| -> Vec<(String, u32)> {
        build_rows(&p, st, 0).into_iter().map(|r| (r.label, r.depth)).collect()
    };
    let expect = |v: &[(&str, u32)]| v.iter().map(|&(k, d)| (k.to_string(), d)).collect::<Vec<_>>();
    // Top-level scopes under "Frame", GPU passes in their group, idle scopes hidden, sorted by total.
    assert_eq!(
        tree(&st),
        expect(&[
            ("Frame", 0),
            ("Render.Scene", 1),
            ("Gather", 2),
            ("Engine.Tick", 1),
            ("GPU", 0),
            ("Opaque", 1),
            ("Post", 1)
        ])
    );
    let rows = build_rows(&p, &st, 0);
    let row = |k: &str| rows.iter().find(|r| r.key == k).unwrap().clone();
    assert_eq!((row("Frame").self_ms, row("Render.Scene").self_ms), (4.0, 3.0));
    assert_eq!((row("GPU").total, row("GPU").group, row("Frame").has_children), (0.75, true, true));
    st.collapsed.insert("Frame".into());
    assert_eq!(tree(&st), expect(&[("Frame", 0), ("GPU", 0), ("Opaque", 1), ("Post", 1)]));
    // A filter shows the matches with their ancestors, collapsed or not.
    st.filter = "gath".into();
    assert_eq!(tree(&st), expect(&[("Frame", 0), ("Render.Scene", 1), ("Gather", 2)]));
    st.filter.clear();
    st.hierarchy = false;
    st.hide_idle = false;
    st.sort_by(SortBy::Name);
    let names: Vec<String> = build_rows(&p, &st, 0).into_iter().map(|r| r.key).collect();
    assert_eq!(names, ["Engine.Tick", "Frame", "GPU.Opaque", "GPU.Post", "Idle", "Render.Gather", "Render.Scene"]);
    st.sort_by(SortBy::Name);
    assert_eq!(build_rows(&p, &st, 0)[0].key, "Render.Scene");
    let s = frame_stats(&p, 0, 1000.0 / 60.0);
    assert_eq!((s.frames, s.shown, s.peak, s.over_budget, s.gpu), (1, 10.0, 10.0, 0, 0.75));
}

#[test]
fn profiler_no_double_count_nested_gpu_passes() {
    let mut p = Profiler::default();
    p.add_explicit("GPU.Main", None, 4.0);
    p.add_explicit("GPU.Opaque", Some("GPU.Main"), 2.5);
    p.add_explicit("GPU.Transparent", Some("GPU.Main"), 1.0);
    p.add_explicit("GPU.PostProcess", None, 1.5);
    p.add_explicit("GPU.Post.AA", Some("GPU.PostProcess"), 0.5);
    p.add("Frame", 8.0);
    p.next_frame();
    let st = ProfilerState::default();
    let rows = build_rows(&p, &st, 0);
    let gpu_row = rows.iter().find(|r| r.key == "GPU").unwrap();
    // Root GPU total = GPU.Main (4.0) + GPU.PostProcess (1.5) = 5.5 (NOT 9.5!).
    assert!((gpu_row.total - 5.5).abs() < 1e-4, "got {}", gpu_row.total);
    let s = frame_stats(&p, 0, 1000.0 / 60.0);
    assert!((s.gpu - 5.5).abs() < 1e-4, "got {}", s.gpu);
}

#[test]
fn project_audit_and_shader_variant_estimation() {
    let src = "#pragma multi_compile _ FOG_LINEAR FOG_EXP\n#pragma shader_feature _ EMISSION\n";
    assert_eq!(zengine_editor_tools::project_audit::estimate_shader_variants(src), 6);
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("Assets/Shaders")).unwrap();
    std::fs::write(
        dir.path().join("Assets/Shaders/Heavy.shader"),
        "#pragma multi_compile A B C D\n#pragma multi_compile E F G H\n#pragma multi_compile I J K L\n#pragma multi_compile M N O P\n",
    )
    .unwrap();
    std::fs::create_dir_all(dir.path().join("Assets/Materials")).unwrap();
    std::fs::write(dir.path().join("Assets/Materials/Builtin.mat"), r#"{"albedoMap": "builtin:Checker"}"#).unwrap();
    let mut db = zengine_assets::AssetDatabase::new();
    db.set_project_root(dir.path());
    db.refresh();
    let mut settings = zengine_engine::ProjectSettings::default();
    settings.diagnostics.vulkan_validation = true;
    let rep = zengine_editor_tools::project_audit::audit_project(dir.path(), &mut db, &settings);
    assert!(rep.warnings >= 1);
    assert!(rep.findings.iter().any(|f| f.rule == "debug-validation-on"));
    assert!(rep.findings.iter().any(|f| f.rule == "shader-variant-explosion"));
    assert!(!rep.findings.iter().any(|f| f.rule == "material-missing-texture"));
}

#[test]
fn profiler_and_shortcuts_windows() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = open_app(dir.path());
    app.show.profiler = true;
    frames(&mut app, 4);
    let root = window_root(&app, "Profiler");
    let has_prefix = |root: Element, p: &str| labels(root).iter().any(|l| l.starts_with(p));
    assert!(has_prefix(root, "Frame time (peak"), "{:?}", labels(root));
    assert!(has_prefix(root, "Avg ") && has_prefix(root, "P99 "), "{:?}", labels(root));
    assert!(has_label(root, "Total ms ↓"), "{:?}", labels(root));
    // Selecting a frame pauses recording and shows that frame; Live goes back. (`frame` does not close profiler
    // frames, the main loop does.)
    {
        let mut p = Profiler::get();
        for _ in 0..4 {
            p.add("Frame", 5.0);
            p.next_frame();
        }
    }
    app.select_profiler_frame(Some(2));
    assert!(app.profiler_paused);
    frames(&mut app, 2);
    assert!(has_prefix(root, "Frame -2: "), "{:?}", labels(root));
    click(button(root, "Live"));
    frames(&mut app, 1);
    assert!(!app.profiler_paused && app.tools.profiler_window.selected_frame.is_none());
    // A header sorts the table.
    let header = root.query("", "prof-sortable", "").into_iter().find(|l| l.text() == "Self ms").expect("header");
    let mut ev = Event::new(EventType::PointerDown);
    ev.target = Some(header);
    header.send_event(&mut ev);
    frames(&mut app, 2);
    assert_eq!(app.tools.profiler_window.sort, SortBy::SelfTime);
    assert!(has_label(root, "Self ms ↓"), "{:?}", labels(root));
    // Export writes the history as CSV.
    let csv = dir.path().join("profiler.csv");
    assert!(app.export_profiler_csv(&csv));
    assert!(std::fs::read_to_string(&csv).unwrap().starts_with("frame,"));
    app.show.profiler = false;
    app.show.shortcuts = true;
    frames(&mut app, 4);
    // Shortcuts: a row per command; the filter narrows them; a click starts capturing.
    let root = window_root(&app, "Shortcuts");
    assert!(root.query("", "sc-key", "").len() > 1);
    app.shortcuts.filter = "File/Save".into();
    frames(&mut app, 2);
    assert!(has_label(root, "File/Save"));
    let key = root
        .query("", "sc-key", "")
        .into_iter()
        .find(|k| k.parent().is_some_and(|p| p.child_at(0).text() == "File/Save"));
    click(key.expect("key button"));
    frames(&mut app, 1);
    assert!(app.shortcuts.capturing);
    assert_eq!(app.shortcuts.capture_id, "File/Save");
    app.shutdown();
}

#[test]
fn test_runner_reports_when_tests_cannot_run() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = open_app(dir.path());
    app.show.test_runner = true;
    frames(&mut app, 2);
    let root = window_root(&app, "Test Runner");
    assert!(labels(root).iter().any(|l| l.starts_with("No Edit Mode tests")));
    // No managed runtime in tests: the run does not start.
    assert!(app.run_test_command("run-play-tests"));
    assert_eq!(app.tools.test_runner_window.tab, 1);
    assert!(!app.test_session_running());
    frames(&mut app, 2);
    assert!(labels(root).iter().any(|l| l.starts_with("No Play Mode tests")));
    app.shutdown();
}

#[test]
fn package_manager_adds_and_removes_local_packages() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = open_app(dir.path());
    frames(&mut app, 1);
    let pkg = dir.path().join("LocalPkg");
    std::fs::create_dir_all(pkg.join("Runtime")).unwrap();
    std::fs::write(
        pkg.join("package.json"),
        r#"{"name": "com.test.local", "version": "1.2.0", "displayName": "Local Test", "description": "A test package"}"#,
    )
    .unwrap();
    let spec = format!("file:{}", pkg.to_string_lossy().replace('\\', "/"));
    assert!(app.run_test_command(&format!("pkg-add:com.test.local={spec}")));
    app.packages_wait();
    assert!(
        app.engine.packages().borrow().find("com.test.local").is_some(),
        "{:?}",
        app.tools.package_manager_window.errors
    );
    assert!(app.run_test_command("pkg-select:com.test.local"));
    frames(&mut app, 3);
    let root = window_root(&app, "Package Manager");
    assert!(has_label(root, "Local Test"));
    assert!(root.query("", "", "Button").iter().any(|b| b.text() == "Remove"));
    assert!(app.run_test_command("pkg-remove:com.test.local"));
    app.packages_wait();
    assert!(app.engine.packages().borrow().find("com.test.local").is_none());
    app.shutdown();
}

#[test]
fn version_control_with_git() {
    let Some(git) = zengine_project::vcs::find("Git").filter(|g| g.available()) else {
        eprintln!("git is not installed: skipped");
        return;
    };
    let _ = git;
    let dir = tempfile::tempdir().unwrap();
    let mut app = open_app(dir.path());
    frames(&mut app, 1);
    assert!(app.run_test_command("vcs-mode:Git"));
    let wait_op = |app: &mut EditorApp| {
        for _ in 0..600 {
            frames(app, 1);
            if app.tools.version_control.op.is_none() && app.tools.version_control.status.is_none() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("version control operation did not finish");
    };
    // TEMP may be inside an ignored directory of a parent checkout. Always give the
    // fresh project its own repository before checking status or asking for a revert.
    assert!(app.run_test_command("vcs-init"));
    wait_op(&mut app);
    assert!(app.tools.version_control.output.starts_with("Init"), "{}", app.tools.version_control.output);
    app.vcs_refresh();
    wait_op(&mut app);
    assert!(app.tools.version_control.is_repo);
    let scene = app.engine.settings().start_scene.clone();
    assert!(!app.tools.version_control.files.is_empty());
    assert!(app.vcs_state_of(&scene).is_some(), "{:?}", app.tools.version_control.files);
    assert!(app.vcs_state_of("Assets").is_some(), "folders get a badge");
    // The revert request asks first.
    assert!(app.run_test_command(&format!("vcs-revert-request:{scene}")));
    assert!(app.tools.version_control.confirm_revert.contains(&scene));
    frames(&mut app, 2);
    assert!(gui::find_window_by_name("Revert Changes##vcs").is_some_and(gui::window_visible));
    app.tools.version_control.confirm_revert.clear();
    let root = window_root(&app, "Version Control");
    assert!(labels(root).iter().any(|l| l.ends_with("changed file(s)")));
    app.shutdown();
}

#[test]
fn settings_window_text_field_label_lookup() {
    // The helper finds fields by their label (guards the other tests' lookups).
    let p = zengine_ui::uitk::Panel::new(true);
    let t = p.root().add(TextField::new("Name"));
    assert_eq!(text_field(p.root(), "Name").el(), t.el());
    let _ = Label::new("");
}

#[test]
fn exe_resources_version_and_icon_encoding() {
    use zengine_editor::panels::exe_resources::{ExeMeta, build_icon_resources, build_version_info, parse_version};

    assert_eq!(parse_version("1.2.3.4"), [1, 2, 3, 4]);
    assert_eq!(parse_version("0.6.0-beta.2"), [0, 6, 0, 0]);
    assert_eq!(parse_version("2.5"), [2, 5, 0, 0]);

    let meta = ExeMeta {
        company: "Acme Corp".into(),
        product: "Space Game".into(),
        version: "1.4.2".into(),
        file_name: "Space Game.exe".into(),
        icon_path: None,
    };
    let ver = build_version_info(&meta);
    let utf16 = |s: &str| -> Vec<u8> { s.encode_utf16().flat_map(u16::to_le_bytes).collect() };
    assert!(ver.windows(utf16("Acme Corp").len()).any(|w| w == utf16("Acme Corp")));
    assert!(ver.windows(utf16("Space Game").len()).any(|w| w == utf16("Space Game")));
    assert!(ver.windows(utf16("1.4.2").len()).any(|w| w == utf16("1.4.2")));

    let dir = tempfile::tempdir().unwrap();
    let png = dir.path().join("icon.png");
    let px = vec![200u8; 32 * 32 * 4];
    assert!(zengine_assets::save_png(&png, 32, 32, &px));
    let (icons, group) = build_icon_resources(&png).unwrap();
    assert_eq!(icons.len(), 4);
    assert_eq!(group.len(), 6 + 4 * 14);
    assert!(icons.iter().all(|(_, data)| data.starts_with(b"\x89PNG")));
}

#[cfg(windows)]
#[test]
fn stamp_windows_exe_updates_version_and_icon_resources() {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Foundation::FreeLibrary;
    use windows_sys::Win32::System::LibraryLoader::{
        FindResourceW, LOAD_LIBRARY_AS_DATAFILE, LoadLibraryExW, LoadResource, LockResource, SizeofResource,
    };
    use zengine_editor::panels::exe_resources::{ExeMeta, stamp_windows_exe};

    let dir = tempfile::tempdir().unwrap();
    let exe_copy = dir.path().join("My Custom Game.exe");
    std::fs::copy(std::env::current_exe().unwrap(), &exe_copy).unwrap();

    let png = dir.path().join("app.png");
    let px = vec![120u8; 32 * 32 * 4];
    assert!(zengine_assets::save_png(&png, 32, 32, &px));

    let meta = ExeMeta {
        company: "Studio Z".into(),
        product: "My Custom Game".into(),
        version: "2.1.0".into(),
        file_name: "My Custom Game.exe".into(),
        icon_path: Some(png),
    };
    stamp_windows_exe(&exe_copy, &meta).unwrap();

    let wide: Vec<u16> = exe_copy.as_os_str().encode_wide().chain([0]).collect();
    // SAFETY: `wide` is NUL-terminated UTF-16 and `exe_copy` is loaded purely as a data file.
    unsafe {
        let module = LoadLibraryExW(wide.as_ptr(), std::ptr::null_mut(), LOAD_LIBRARY_AS_DATAFILE);
        assert!(!module.is_null());
        let read_res = |ty: u16, id: u16| -> Vec<u8> {
            let hr = FindResourceW(module, id as usize as *const u16, ty as usize as *const u16);
            assert!(!hr.is_null(), "missing resource type={ty} id={id}");
            let sz = SizeofResource(module, hr) as usize;
            let hg = LoadResource(module, hr);
            assert!(!hg.is_null());
            let ptr = LockResource(hg) as *const u8;
            assert!(!ptr.is_null() && sz > 0);
            std::slice::from_raw_parts(ptr, sz).to_vec()
        };
        let ver = read_res(16, 1);
        let utf16 = |s: &str| -> Vec<u8> { s.encode_utf16().flat_map(u16::to_le_bytes).collect() };
        assert!(ver.windows(utf16("Studio Z").len()).any(|w| w == utf16("Studio Z")));
        assert!(ver.windows(utf16("My Custom Game").len()).any(|w| w == utf16("My Custom Game")));
        assert!(ver.windows(utf16("2.1.0").len()).any(|w| w == utf16("2.1.0")));
        let grp = read_res(14, 1);
        assert_eq!(grp.len(), 6 + 4 * 14);
        for id in 2..=5 {
            assert!(read_res(3, id).starts_with(b"\x89PNG"));
        }
        FreeLibrary(module);
    }
}
