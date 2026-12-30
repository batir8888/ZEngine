//! Editor scripting and UI tools: the C# editor API (menus, windows, inspectors, gizmos, handles, settings pages,
//! shortcuts, custom tools, services, --execute-method), the IDE command lines, the UI Builder, the UI Toolkit
//! Debugger and the samples window.
//!
//! The managed-code test needs .NET: ZEngine.dll comes from `ZENGINE_MANAGED_DIR` or is built with `dotnet build`;
//! without .NET it is skipped. CoreCLR cannot be started twice in a process, so a single test starts it.

use std::path::{Path, PathBuf};
use std::process::Command;

use zengine_core::Json;
use zengine_editor::app::{Args, EditorApp, Tool};
use zengine_editor::gui;
use zengine_editor::host::{self, UiHost};
use zengine_editor::imtk::ui;
use zengine_editor::menu;
use zengine_editor::panels::editor_scripting::{
    self, CanvasInput, HandleDraw, RecordingCanvas, editor_service, parse_menu_shortcut, script_window_root,
};
use zengine_editor::panels::script_ide::{
    SolutionFormat, parse_solution_format, rider_args, solution_for, solution_format_name, vs_code_args,
};
use zengine_editor::shortcuts::KeyCombo;
use zengine_math::Vec2;
use zengine_scene::components::ScriptComponent;
use zengine_ui::uitk::Element;

const SIZE: Vec2 = Vec2 { x: 1600.0, y: 900.0 };

fn open_app(dir: &Path, exe_dir: Option<&Path>) -> (EditorApp, PathBuf) {
    zengine_editor::platform::set_thread_user_data_dir(Some(dir.join("user")));
    gui::use_local_clipboard(true);
    let root = dir.join("Proj");
    if !root.exists() {
        assert!(zengine_engine::create_project_on_disk(&root, "Proj"));
    }
    let mut app = zengine_editor::new_app(Args::default());
    app.ephemeral = true;
    app.shortcuts.dir = Some(dir.join("Shortcuts"));
    if let Some(e) = exe_dir {
        app.exe_dir = e.to_path_buf();
    } else {
        // No managed runtime: scripting stays off.
        app.exe_dir = dir.join("no-runtime");
    }
    app.register_commands();
    assert!(app.open_project(&root));
    (app, root)
}

fn frames(app: &mut EditorApp, n: usize) {
    for _ in 0..n {
        app.frame(1.0 / 60.0, SIZE);
        app.frame_counter += 1;
    }
}

fn log_count(needle: &str) -> usize {
    zengine_core::log::snapshot().iter().filter(|e| e.message.contains(needle)).count()
}

fn find_text(root: Element, text: &str) -> bool {
    let mut found = false;
    root.visit(&mut |e| {
        if e.text() == text || e.label() == text {
            found = true;
        }
    });
    found
}

fn service(app: &EditorApp, s: &str, a1: &str, a2: &str, f: f32) -> (bool, f32, String) {
    let (mut r, mut out) = (f, String::new());
    let ok = editor_service(&app.service_bridge, s, a1, a2, f, &mut r, &mut out);
    (ok, r, out)
}

#[test]
fn menu_item_shortcuts_parse() {
    let k = parse_menu_shortcut("%#k");
    assert_eq!(k, KeyCombo::new(gui::letter('K'), true, true, false));
    assert_eq!(k.to_text(), "Ctrl+Shift+K");
    assert_eq!(parse_menu_shortcut("^&F5").to_text(), "Ctrl+Alt+F5");
    assert_eq!(parse_menu_shortcut("_DEL").key, gui::Key::Delete);
    assert_eq!(parse_menu_shortcut("#pgdn").to_text(), "Shift+PageDown");
    assert_eq!(parse_menu_shortcut("&3").to_text(), "Alt+3");
    assert!(parse_menu_shortcut("%#").is_empty());
    assert!(parse_menu_shortcut("F13").is_empty());
    assert!(parse_menu_shortcut("").is_empty());
}

#[test]
fn ide_command_lines() {
    assert_eq!(parse_solution_format("sln"), SolutionFormat::Sln);
    assert_eq!(parse_solution_format("slnx"), SolutionFormat::Slnx);
    assert_eq!(parse_solution_format("auto"), SolutionFormat::Auto);
    assert_eq!(parse_solution_format(""), SolutionFormat::Auto);
    for f in [SolutionFormat::Auto, SolutionFormat::Sln, SolutionFormat::Slnx] {
        assert_eq!(parse_solution_format(solution_format_name(f)), f);
    }
    let sln = Path::new("P/Proj.sln");
    let file = Path::new("P/Assets/A.cs");
    assert_eq!(rider_args(sln, Some(file), 12), ["P/Proj.sln", "--line", "12", "P/Assets/A.cs"]);
    assert_eq!(rider_args(sln, Some(file), 0), ["P/Proj.sln", "P/Assets/A.cs"]);
    assert_eq!(rider_args(sln, None, 5), ["P/Proj.sln"]);
    assert_eq!(vs_code_args(Path::new("P"), Some(file), 7), ["P", "-g", "P/Assets/A.cs:7"]);
    assert_eq!(vs_code_args(Path::new("P"), None, 7), ["P"]);
    let dir = tempfile::tempdir().unwrap();
    let (files, _) = zengine_script::solution::write_script_solution(dir.path(), Path::new("managed"));
    assert_eq!(solution_for(&files, SolutionFormat::Sln), files.sln);
    assert_eq!(solution_for(&files, SolutionFormat::Slnx), files.slnx);
    let auto = solution_for(&files, SolutionFormat::Auto);
    assert!(auto == files.sln || auto == files.slnx);
}

#[test]
fn gizmo_settings_round_trip() {
    let dir = tempfile::tempdir().unwrap();
    let (mut app, root) = open_app(dir.path(), None);
    app.workspace.editor_scripting.gizmo_cats.lights = false;
    app.workspace.editor_scripting.gizmo_cats.hidden_scripts.insert("Beacon".into());
    app.snap.move_ = 0.5;
    app.snap.grid = true;
    app.scene_fx.fog = false;
    app.layer_hidden = 5;
    app.handle_center = true;
    app.ephemeral = false;
    app.save_gizmo_settings();
    app.ephemeral = true;
    let text = std::fs::read_to_string(root.join("Library").join("GizmoSettings.json")).unwrap();
    let expected = r#"{
  "cameras": true,
  "lights": false,
  "colliders": true,
  "audio": true,
  "scripts": true,
  "hiddenScripts": [
    "Beacon"
  ],
  "snap": {
    "move": 0.5,
    "rotate": 15.0,
    "scale": 0.10000000149011612,
    "grid": true,
    "gridSize": 1.0
  },
  "sceneFx": {
    "lighting": true,
    "skybox": true,
    "fog": false,
    "imageEffects": true,
    "particles": true,
    "antialiasing": true
  },
  "layerHidden": 5,
  "layerLocked": 0,
  "handleCenter": true,
  "gridOpacity": 1.0
}"#;
    assert_eq!(text, expected);
    app.load_gizmo_settings();
    assert!(
        !app.workspace.editor_scripting.gizmo_cats.lights
            && app.workspace.editor_scripting.gizmo_cats.hidden_scripts.contains("Beacon")
    );
    assert!(app.snap.grid && app.snap.move_ == 0.5 && !app.scene_fx.fog && app.layer_hidden == 5 && app.handle_center);
    // The Gizmos menu.
    let items = menu::record(&mut || app.draw_gizmo_menu(), std::rc::Rc::new(|_: &[i32]| {}));
    assert!(menu::find_item(&items, "Lights").is_some_and(|i| !i.checked));
    assert!(menu::find_item(&items, "Cameras").is_some_and(|i| i.checked));
    assert!(items.iter().any(|i| i.text.contains("no script gizmos")));
    app.shutdown();
}

#[test]
fn editor_services_without_scripts() {
    let dir = tempfile::tempdir().unwrap();
    let (mut app, _root) = open_app(dir.path(), None);
    frames(&mut app, 1);
    let (a, b) = (app.create_object("A", None), app.create_object("B", None));
    frames(&mut app, 1);
    app.sync_service_bridge();
    // Selection: the service bridge answers at once, the editor follows at the next safe point.
    assert!(service(&app, "editor.selection.set", &format!("{a},999999,{b}"), "", 0.0).0);
    assert_eq!(service(&app, "editor.selection.active", "", "", 0.0).2, a.to_string());
    assert_eq!(service(&app, "editor.selection.all", "", "", 0.0).2, format!("{a},{b}"));
    app.run_deferred();
    assert_eq!(app.selected_objects(), vec![a, b]);
    // Tools.
    service(&app, "editor.tool.set", "MyTool", "", 0.0);
    assert_eq!(service(&app, "editor.tool.get", "", "", 0.0).2, "MyTool");
    app.run_deferred();
    assert_eq!((app.tool, app.custom_tool.as_str()), (Tool::Custom, "MyTool"));
    service(&app, "editor.tool.set", "", "", 0.0);
    app.run_deferred();
    assert_eq!(app.tool, Tool::Move);
    // Undo, status, play requests, exit.
    service(&app, "editor.undo.record", "Nudge", "", 0.0);
    service(&app, "editor.status", "Hello", "", 0.0);
    service(&app, "editor.play.enter", "", "", 0.0);
    service(&app, "editor.exit", "", "", 4.0);
    app.run_deferred();
    assert!(app.changed_this_frame && app.change_label == "Nudge" && app.status == "Hello");
    assert_eq!(app.pending_play, 1);
    assert!(app.exit_requested && app.exit_code == 4);
    app.pending_play = 0;
    app.exit_requested = false;
    app.exit_code = -1;
    // Progress, dialogs (answered by themselves without a window), play state.
    service(&app, "editor.progress", "Work: half", "", 0.5);
    assert_eq!(app.script_progress(), (0.5, "Work: half".to_string()));
    service(&app, "editor.progress", "", "", -1.0);
    assert!(app.script_progress().0 < 0.0);
    assert_eq!(service(&app, "editor.dialog", "Q", "Go?\x1fYes\x1fNo\x1f", 0.0).1, 0.0);
    assert_eq!(service(&app, "editor.play.isPaused", "", "", 0.0).1, 0.0);
    assert!(service(&app, "editor.time", "", "", 0.0).1 >= 0.0);
    // Assets.
    let (_, _, guid) = service(&app, "editor.assets.createFolder", "Assets", "Made", 0.0);
    assert!(!guid.is_empty());
    assert_eq!(service(&app, "editor.assets.pathOf", &guid, "", 0.0).2, "Assets/Made");
    assert_eq!(service(&app, "editor.assets.guidOf", "Assets/Made", "", 0.0).2, guid);
    assert_eq!(service(&app, "editor.assets.isFolder", "Assets/Made", "", 0.0).1, 1.0);
    assert_eq!(service(&app, "editor.assets.isFolder", "Assets/Nope", "", 0.0).1, 0.0);
    zengine_core::files::write_text_file(app.db().absolute_path("Assets/Made/Hero Data.txt"), "x").unwrap();
    service(&app, "editor.assets.refresh", "", "", 0.0);
    let found = service(&app, "editor.assets.find", "hero", "Assets/Made", 0.0).2;
    let hero = service(&app, "editor.assets.guidOf", "Assets/Made/Hero Data.txt", "", 0.0).2;
    assert_eq!(found, format!("{hero}\n"));
    assert_eq!(service(&app, "editor.assets.find", "t:Folder made", "", 0.0).2, format!("{guid}\n"));
    assert!(service(&app, "editor.assets.find", "hero", "Assets/Other", 0.0).2.is_empty());
    assert!(service(&app, "editor.assets.all", "", "", 0.0).2.contains("Assets/Made/Hero Data.txt\n"));
    // Not an editor service.
    assert!(!service(&app, "editor.nope", "", "", 0.0).0);
    // Without scripts nothing runs and the batch needs a project.
    assert!(!app.has_managed_inspector("Anything"));
    let mut batch = zengine_editor::new_app(Args::default());
    assert_eq!(batch.run_execute_method_batch(Path::new("")), 2);
    app.shutdown();
}

#[test]
fn ui_builder_edits_and_saves_documents() {
    let dir = tempfile::tempdir().unwrap();
    let (mut app, root) = open_app(dir.path(), None);
    let path = app.create_ui_document_asset("Assets");
    assert_eq!(path, "Assets/NewUIDocument.uxml");
    assert_eq!(
        std::fs::read_to_string(root.join("Assets/NewUIDocument.uss")).unwrap(),
        ".root {\n    flex-grow: 1;\n    padding: 10px;\n}\n"
    );
    assert!(app.db().find_by_path(&path).is_some());
    assert_eq!(app.create_ui_document_asset("Assets"), "Assets/NewUIDocument 1.uxml");
    // Empty window first, then a document through the automation commands.
    app.show.ui_builder = true;
    frames(&mut app, 2);
    assert!(!app.ui_builder_test_command("ub-add:Label"), "no document yet");
    assert!(app.run_test_command(&format!("ub-open:{path}")));
    {
        let ub_rc = zengine_editor::panels::ui_builder_window::ub(&mut app.tools.ui_builder_window);
        let ub = ub_rc.borrow();
        assert_eq!(ub.uss_path, "Assets/NewUIDocument.uss");
        assert!(ub.uss_text.contains("flex-grow"));
        assert_eq!(ub.element_paths().len(), 1);
    }
    frames(&mut app, 2);
    assert!(app.tools.ui_builder_window.host.is_some());
    for c in ["ub-select:0", "ub-add:Button", "ub-attr:name=ok", "ub-style:width=100px", "ub-style:height=20px"] {
        assert!(app.ui_builder_test_command(c), "{c}");
    }
    assert!(app.ui_builder_test_command("ub-style:width=120px"));
    {
        let ub_rc = zengine_editor::panels::ui_builder_window::ub(&mut app.tools.ui_builder_window);
        let ub = ub_rc.borrow();
        assert_eq!(ub.selected, vec![1, 0]);
        let n = ub.selected_node().unwrap();
        assert_eq!(n.ty, "Button");
        assert_eq!(n.attr("name"), Some("ok"));
        assert_eq!(n.attr("style"), Some("width: 120px; height: 20px;"));
        assert!(ub.dirty);
    }
    frames(&mut app, 3);
    // The preview shows the new button, outlined as the selection.
    let host_root = app.tools.ui_builder_window.host.as_ref().unwrap().root();
    let canvas = host_root.q_name("canvas").unwrap();
    let button = canvas.q_name("ok").expect("preview button");
    assert_eq!(button.type_name(), "Button");
    assert_eq!(host::highlight(), button.handle());
    // The hierarchy and inspector follow.
    assert!(find_text(host_root, "Button #ok  \"Button\""));
    assert!(find_text(host_root, "width"));
    // Save writes the document back.
    assert!(app.ui_builder_test_command("ub-save"));
    let text = std::fs::read_to_string(root.join("Assets/NewUIDocument.uxml")).unwrap();
    assert!(text.contains("<ui:Button text=\"Button\" name=\"ok\" style=\"width: 120px; height: 20px;\" />"), "{text}");
    assert!(text.contains("<ui:Style src=\"NewUIDocument.uss\" />"), "{text}");
    assert!(!zengine_editor::panels::ui_builder_window::ub(&mut app.tools.ui_builder_window).borrow().dirty);
    // Undo restores the document before the last edit; deleting and duplicating work on the selection.
    {
        let ub_rc = zengine_editor::panels::ui_builder_window::ub(&mut app.tools.ui_builder_window);
        let mut ub = ub_rc.borrow_mut();
        assert!(ub.can_undo());
        ub.undo();
        assert!(ub.selected.is_empty());
        ub.selected = vec![1, 0];
        ub.duplicate_selected();
        assert_eq!(ub.selected, vec![1, 1]);
        assert_eq!(ub.element_paths().len(), 3);
        ub.move_selected(-1);
        assert_eq!(ub.selected, vec![1, 0]);
        ub.delete_selected();
        assert_eq!(ub.selected, vec![1]);
        assert_eq!(ub.element_paths().len(), 2);
    }
    frames(&mut app, 2);
    app.shutdown();
}

#[test]
fn inline_styles_and_attributes() {
    use zengine_editor::panels::ui_builder_window::{attributes_for, join_inline, parse_inline, set_attr};
    let p = parse_inline(" width : 10px;height:5px ; ;bad");
    assert_eq!(p, vec![("width".into(), "10px".into()), ("height".into(), "5px".into())]);
    assert_eq!(join_inline(&p), "width: 10px; height: 5px;");
    assert_eq!(join_inline(&[("a".into(), "".into()), ("b".into(), "1".into())]), "b: 1;");
    let mut n = zengine_ui::uitk::UxmlNode::default();
    set_attr(&mut n, "text", "Hi");
    set_attr(&mut n, "name", "x");
    set_attr(&mut n, "text", "Ho");
    assert_eq!(n.attributes, vec![("text".into(), "Ho".into()), ("name".into(), "x".into())]);
    set_attr(&mut n, "text", "");
    assert_eq!(n.attributes, vec![("name".into(), "x".into())]);
    assert!(attributes_for("Slider").contains(&"high-value"));
    assert_eq!(attributes_for("VisualElement").len(), 6);
}

#[test]
fn toolkit_debugger_inspects_the_samples_window() {
    let dir = tempfile::tempdir().unwrap();
    let (mut app, _root) = open_app(dir.path(), None);
    app.show.uitk_samples = true;
    app.show.uitk_debugger = true;
    frames(&mut app, 3);
    let samples = app.tools.ui_toolkit_windows.host.as_ref().expect("samples panel").root();
    let counter = samples.q_name("counter").expect("counter label");
    assert_eq!(counter.text(), "Clicked 0 times");
    let list = samples.q_as::<zengine_ui::uitk::ListView>("list", "").unwrap();
    assert_eq!(list.item_count(), 10000);
    // The Pick Element button toggles the pick mode of every panel.
    let pick = app
        .tools
        .ui_debugger_window
        .host
        .as_ref()
        .unwrap()
        .root()
        .q_as::<zengine_ui::uitk::Button>("pick", "")
        .unwrap();
    assert_eq!(pick.text(), "Pick Element");
    let dbg = zengine_editor::panels::ui_debugger_window::dbg_state(&mut app.tools.ui_debugger_window);
    // Choose the samples panel in the dropdown, as a user would.
    let dd = app
        .tools
        .ui_debugger_window
        .host
        .as_ref()
        .unwrap()
        .root()
        .q_as::<zengine_ui::uitk::DropdownField>("panels", "")
        .unwrap();
    let index = dd.choices().iter().position(|c| c == "UI Toolkit Samples").expect("samples panel listed") as i32;
    dd.set_index(index, true);
    dbg.borrow_mut().selected = counter.handle();
    frames(&mut app, 2);
    assert_eq!(host::highlight(), counter.handle());
    let details = app.tools.ui_debugger_window.host.as_ref().unwrap().root().q_name("details").unwrap();
    assert!(find_text(details, &zengine_editor::panels::ui_debugger_window::describe(counter)));
    assert!(
        find_text(details, "Layout") && find_text(details, "Computed style") && find_text(details, "Matched rules")
    );
    app.show.uitk_debugger = false;
    app.shutdown();
}

// ------------------------------------------------------------------ managed code

/// A folder named "managed" with ZEngine.dll (the editor looks for `<exe dir>/managed`), or None when .NET is
/// not available.
fn managed_exe_dir() -> Option<PathBuf> {
    if zengine_script::find_hostfxr().is_none() {
        eprintln!("skipped: hostfxr not found (no .NET runtime installed)");
        return None;
    }
    let base = Path::new(env!("CARGO_TARGET_TMPDIR")).join("zengine-editor-managed");
    let out = base.join("managed");
    if let Some(dir) = std::env::var_os("ZENGINE_MANAGED_DIR").map(PathBuf::from) {
        if !dir.join("ZEngine.dll").exists() {
            return None;
        }
        std::fs::create_dir_all(&out).ok()?;
        for e in std::fs::read_dir(&dir).ok()?.flatten() {
            if e.path().is_file() {
                std::fs::copy(e.path(), out.join(e.file_name())).ok()?;
            }
        }
        return Some(base);
    }
    let csproj = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../managed/ZEngine/ZEngine.csproj");
    if !csproj.exists() {
        eprintln!("skipped: {} not found", csproj.display());
        return None;
    }
    let status = Command::new("dotnet")
        .arg("build")
        .arg(&csproj)
        .args(["-c", "Release", "-o"])
        .arg(&out)
        .args(["--nologo", "-v:minimal"])
        .env("DOTNET_CLI_TELEMETRY_OPTOUT", "1")
        .env("DOTNET_NOLOGO", "1")
        .status();
    match status {
        Ok(s) if s.success() => Some(base),
        Ok(s) => {
            eprintln!("skipped: dotnet build of ZEngine failed ({s})");
            None
        }
        Err(e) => {
            eprintln!("skipped: dotnet is not available ({e})");
            None
        }
    }
}

/// The webcil image of the IL assembly `dll` in its WebAssembly wrapper, as the .NET SDK makes them for browser-wasm
/// (dotnet/runtime, docs/design/mono/webcil.md): a module whose second data segment is the "WbIL" image.
fn webcil(dll: &[u8]) -> Vec<u8> {
    let u16_at = |at: usize| u16::from_le_bytes([dll[at], dll[at + 1]]) as usize;
    let u32_at = |at: usize| u32::from_le_bytes(dll[at..at + 4].try_into().unwrap());
    let pe = u32_at(0x3C) as usize;
    let (sections, optional) = (u16_at(pe + 6), pe + 24);
    let cli = optional + if u16_at(optional) == 0x20B { 224 } else { 208 };
    let table = optional + u16_at(pe + 20);
    let mut image = b"WbIL".to_vec();
    for x in [0u16, 0, sections as u16, 0] {
        image.extend(x.to_le_bytes());
    }
    for x in [u32_at(cli), u32_at(cli + 4), 0, 0] {
        image.extend(x.to_le_bytes());
    }
    let mut raw = 28 + 16 * sections as u32;
    let mut data = Vec::new();
    for s in 0..sections {
        let h = table + 40 * s;
        let size = u32_at(h + 16);
        for x in [u32_at(h + 8), u32_at(h + 12), size, raw] {
            image.extend(x.to_le_bytes());
        }
        let from = u32_at(h + 20) as usize;
        data.extend_from_slice(&dll[from..from + size as usize]);
        raw += size;
    }
    image.extend(data);
    let leb = |mut v: usize, out: &mut Vec<u8>| loop {
        let b = (v & 0x7F) as u8;
        v >>= 7;
        out.push(if v == 0 { b } else { b | 0x80 });
        if v == 0 {
            break;
        }
    };
    let mut section = vec![2u8, 1, 4];
    section.extend((image.len() as u32).to_le_bytes());
    section.push(1);
    leb(image.len(), &mut section);
    section.extend(image);
    let mut wasm = b"\0asm\x01\0\0\0\x0B".to_vec();
    leb(section.len(), &mut wasm);
    wasm.extend(section);
    wasm
}

fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

const TOOLS_MENU: &str = r#"using ZEngine;
using ZEngineEditor;
using ZEngineEditor.EditorTools;
public static class ToolsMenu {
    static int count;
    [MenuItem("Tools/Count %#k", false, 10)] static void Count() { count++; Debug.Log("menu count=" + count); }
    [MenuItem("Tools/Count %#k", true)] static bool CountValid() => count < 2;
    [MenuItem("Tools/Sub/Make Cube", false, 30)] static void Make() {
        var go = GameObject.CreatePrimitive(PrimitiveType.Cube);
        go.name = "MenuCube";
        Undo.RegisterCreatedObjectUndo(go, "Make Cube");
        Selection.activeGameObject = go;
        Debug.Log("active is cube=" + (Selection.activeGameObject == go));
    }
    [MenuItem("CONTEXT/Light/Dim")] static void Dim(MenuCommand c) => Debug.Log("ctx light=" + (c.context is Light));
    [MenuItem("Tools/Open Window")] static void Open() { var w = EditorWindow.GetWindow<MyWindow>("My Win"); w.counter = 41; }
    [MenuItem("Tools/Services")] static void Services() {
        string guid = AssetDatabase.CreateFolder("Assets", "Made");
        Debug.Log("folder " + AssetDatabase.GUIDToAssetPath(guid) + " valid=" + AssetDatabase.IsValidFolder("Assets/Made"));
        EditorUtility.DisplayProgressBar("Work", "half", 0.5f);
        Debug.Log("dialog=" + EditorUtility.DisplayDialog("Q", "Proceed?", "Yes", "No"));
        ToolManager.SetActiveTool<SpinTool>();
        Debug.Log("spin active=" + (ToolManager.activeToolType == typeof(SpinTool)));
    }
    public static void ExitWith() => EditorApplication.Exit(7);
    [MenuItem("Tools/Compute")] static void Compute() {
        if (!SystemInfo.supportsComputeShaders) { Debug.Log("compute menu=unsupported"); return; }
        var cs = ComputeShader.Find("Assets/Shaders/Square.compute");
        int k = cs.FindKernel("Square");
        using var buf = new ComputeBuffer(8, sizeof(int));
        buf.SetData(new[] { 1, 2, 3, 4, 5, 6, 7, 8 });
        cs.SetInt("offset", 100);
        cs.SetBuffer(k, "values", buf);
        cs.Dispatch(k, 1, 1, 1);
        var d = new int[8];
        buf.GetData(d);
        Debug.Log("compute menu=" + d[3]);
    }
}
[EditorTool("Spin")] public class SpinTool : EditorTool { }
public class MyWindow : EditorWindow {
    public int counter;
    [SerializeField] string note = "hi";
    static int guiCalls;
    void CreateGUI() => rootVisualElement.Add(new ZEngine.UIElements.Label("created in CreateGUI"));
    void OnGUI() {
        guiCalls++;
        counter = EditorGUILayout.IntField("Counter", counter);
        using (new EditorGUILayout.HorizontalScope()) {
            note = EditorGUILayout.TextField("Note", note);
            if (GUILayout.Button("+")) counter++;
        }
        EditorGUILayout.HelpBox("help", MessageType.Warning);
    }
    public static void Report() {
        var w = GetWindowIfOpen<MyWindow>();
        Debug.Log("window state " + (w == null ? "none" : w.counter + "/" + w.note + "/" + w.titleContent.text + "/gui=" + (guiCalls > 0)));
    }
}
"#;

const MOVER: &str = r#"using ZEngine;
public class Mover : MonoBehaviour { public float speed = 1; }
public class Beacon : MonoBehaviour {
    public float radius = 2;
    void OnDrawGizmos() { Gizmos.color = Color.red; Gizmos.DrawWireSphere(float3.zero, radius); }
}
"#;

const MOVER_EDITOR: &str = r#"using ZEngine;
using ZEngineEditor;
[CustomEditor(typeof(Mover))]
public class MoverEditor : Editor {
    public override void OnInspectorGUI() {
        serializedObject.Update();
        var speed = serializedObject.FindProperty("speed");
        EditorGUILayout.LabelField("Mover", "custom editor");
        if (speed.floatValue < 5) speed.floatValue = 7.5f;
        serializedObject.ApplyModifiedProperties();
    }
}
[CustomEditor(typeof(Beacon))]
public class BeaconEditor : Editor {
    void OnSceneGUI() {
        var b = (Beacon)target;
        float r = Handles.RadiusHandle(quaternion.identity, b.transform.position, b.radius);
        Handles.Label(b.transform.position, "beacon");
        b.radius = r + 0.5f;
    }
}
static class MySettings {
    static float speed = 3;
    [SettingsProvider] static SettingsProvider Create() => new SettingsProvider("Project/My Game", SettingsScope.Project) {
        guiHandler = search => { speed = EditorGUILayout.FloatField("Speed", speed); } };
    [Shortcut("My Tools/Spawn", "Ctrl+Alt+S")] static void Spawn() => Debug.Log("spawn shortcut ran");
}
"#;

const ATTRIBUTES: &str = r#"using ZEngine;
public enum Kind { Melee, Ranged }
public class Archer : MonoBehaviour {
    [Title("Combat")] public Kind kind = Kind.Melee;
    [ShowIf("kind", Kind.Ranged), FoldoutGroup("Bow")] public float range = 10;
    [OnValueChanged("Recalc")] public int level = 1;
    [ReadOnly] public int power = 10;
    [Required] public Transform target;
    [ShowInInspector] bool Veteran => level >= 10;
    void Recalc() { power = level * 10; }
    [Button("Max Level")] void MaxLevel() { level = 99; Recalc(); }
    [Button, ShowIf("Veteran")] void Retire() { }
}
public class Tagged : MonoBehaviour {
    public bool on;
    [ShowIf("on"), LabelText("Visible Speed")] public float speed = 1;
    [Button] void Ping() => Debug.Log("tagged ping");
}
"#;

/// Whether `text` is shown under `root`: an element has it and none of its containers is hidden.
fn shown_text(root: Element, text: &str) -> bool {
    let mut found = false;
    root.visit(&mut |e| {
        if e.text() != text && e.label() != text {
            return;
        }
        let mut cur = Some(e);
        while let Some(x) = cur {
            if x.inline_style_text().contains("display: none") {
                return;
            }
            cur = x.parent();
        }
        found = true;
    });
    found
}

/// Clicks the button labelled `text` (reported by the next pass).
fn press(root: Element, text: &str) {
    let mut hit = false;
    root.visit(&mut |e| {
        if e.text() == text && e.is::<zengine_ui::uitk::Button>() {
            e.set_user_value("changed", true);
            hit = true;
        }
    });
    assert!(hit, "button {text}");
}

const ECS_PROBE: &str = r#"using ZEngine;
using ZEngine.Entities;
using ZEngine.Transforms;

public struct ProbeVelocity : IComponentData { public float3 Value; public int Ticks; }
public struct ProbeStunned : IComponentData, IEnableableComponent { }
public struct ProbeTrail : IBufferElementData { public float3 Point; }

public partial struct ProbeSpawnSystem : ISystem
{
    public void OnUpdate(ref SystemState state) { }
}

[UpdateAfter(typeof(ProbeSpawnSystem))]
public class ProbeMoveSystem : SystemBase
{
    protected override void OnUpdate()
    {
        foreach (var (t, v) in SystemAPI.Query<RefRW<LocalTransform>, RefRW<ProbeVelocity>>())
        {
            t.ValueRW.Position += v.ValueRO.Value;
            v.ValueRW.Ticks++;
        }
    }
}

public class EcsSpawner : MonoBehaviour
{
    void Start()
    {
        var em = World.DefaultGameObjectInjectionWorld.EntityManager;
        for (int i = 0; i < 3; i++)
        {
            Entity e = em.CreateEntity(typeof(LocalTransform), typeof(ProbeVelocity), typeof(ProbeStunned));
            em.SetName(e, "Probe " + i);
            em.SetComponentData(e, LocalTransform.FromPosition(i, 0, 0));
            em.SetComponentData(e, new ProbeVelocity { Value = new float3(0, 1, 0) });
            em.SetComponentEnabled<ProbeStunned>(e, i != 1);
            em.AddBuffer<ProbeTrail>(e).Add(new ProbeTrail { Point = new float3(1, 2, 3) });
        }
        em.SetName(em.CreateEntity(), "Bare");
        // A GameObject entity: listed as a GameObject, not under the world.
        gameObject.AddComponentData(new ProbeVelocity());
    }
}
"#;

/// The texts shown under `root` that start with `prefix` (hidden recycled rows skipped).
fn texts_starting(root: Element, prefix: &str) -> Vec<String> {
    let mut out = Vec::new();
    root.visit(&mut |e| {
        let t = e.text();
        if t.starts_with(prefix) && shown_text(e, &t) {
            out.push(t);
        }
    });
    out
}

fn add_script(app: &EditorApp, name: &str, ty: &str, fields: Json) -> (zengine_core::ObjectId, zengine_core::ObjectId) {
    let mut s = app.scene_mut();
    let go = s.create(name, None);
    let c = s.add_component(go, "Script").unwrap();
    let sc = s.get_as_mut::<ScriptComponent>(c).unwrap();
    sc.script_type = ty.into();
    sc.fields = fields;
    (go, c)
}

#[test]
fn editor_scripting_with_managed_code() {
    let Some(exe_dir) = managed_exe_dir() else { return };
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("Proj");
    assert!(zengine_engine::create_project_on_disk(&root, "Proj"));
    write(&root.join("Assets/Scripts/Editor/ToolsMenu.cs"), TOOLS_MENU);
    write(
        &root.join("Assets/Shaders/Square.compute"),
        "#pragma kernel Square
RWStructuredBuffer<int> values;
int offset;
[numthreads(8, 1, 1)]
         void Square(uint3 id : SV_DispatchThreadID) { values[id.x] = values[id.x] * values[id.x] + offset; }
",
    );
    write(&root.join("Assets/Scripts/Mover.cs"), MOVER);
    write(&root.join("Assets/Scripts/Editor/MoverEditor.cs"), MOVER_EDITOR);
    write(&root.join("Assets/Scripts/Archer.cs"), ATTRIBUTES);
    write(&root.join("Assets/Scripts/EcsProbe.cs"), ECS_PROBE);
    write(
        &root.join("Assets/Scripts/Editor/TaggedEditor.cs"),
        "using ZEngineEditor;\n[CustomEditor(typeof(Tagged))] public class TaggedEditor : Editor { }\n",
    );
    let (mut app, _) = open_app(dir.path(), Some(&exe_dir));
    assert!(app.engine.scripts().ready(), "scripting did not start");
    assert!(app.engine.scripts_ok(), "{}", app.engine.script_diagnostics());
    frames(&mut app, 2);

    // ---- [MenuItem]s: shortcuts, priorities, submenus, validation, context menus
    app.refresh_script_menus();
    let count = app.script_menus.iter().find(|m| m.path == "Tools/Count").expect("Tools/Count");
    assert_eq!((count.shortcut.as_str(), count.priority, count.validate), ("Ctrl+Shift+K", 10, true));
    assert_eq!(app.shortcut_text("Menu/Tools/Count").as_deref(), Some("Ctrl+Shift+K"));
    let tools =
        |app: &mut EditorApp| menu::record(&mut || app.draw_script_top_menus(), std::rc::Rc::new(|_: &[i32]| {}));
    let items = tools(&mut app);
    assert!(menu::find_item(&items, "Tools/Count").is_some_and(|i| i.enabled));
    assert!(menu::find_item(&items, "Tools/Sub/Make Cube").is_some());
    assert!(!items.iter().any(|i| i.text == "CONTEXT"), "CONTEXT menus are not top menus");
    assert!(app.invoke_script_menu("Tools/Count", 0) && app.invoke_script_menu("Tools/Count", 0));
    assert!(!app.invoke_script_menu("Tools/Count", 0), "disabled by its validate function");
    assert!(menu::find_item(&tools(&mut app), "Tools/Count").is_some_and(|i| !i.enabled));
    assert_eq!((log_count("menu count=2"), log_count("menu count=3")), (1, 0));
    let lamp = app.scene_mut().create("Lamp", None);
    let light = app.scene_mut().add_component(lamp, "Light").unwrap();
    let ctx = menu::record(
        &mut || {
            app.draw_script_menu_items("CONTEXT/Light/", light, false);
        },
        std::rc::Rc::new(|_: &[i32]| {}),
    );
    assert!(menu::find_item(&ctx, "Dim").is_some());
    assert!(app.invoke_script_menu("CONTEXT/Light/Dim", light));
    assert_eq!(log_count("ctx light=True"), 1);
    assert!(!app.invoke_script_menu("Tools/Missing", 0));
    // Compute shaders from a menu run on the editor's renderer, lent to the scripts for the call.
    assert!(app.invoke_script_menu("Tools/Compute", 0));
    assert_eq!(log_count("compute menu=unsupported"), 1, "no renderer yet");
    if let Ok(r) = zengine_render::Renderer::headless() {
        app.renderer = Some(r);
        assert!(app.invoke_script_menu("Tools/Compute", 0));
        assert_eq!(log_count("compute menu=116"), 1);
        assert!(app.renderer.is_some(), "given back after the call");
    }

    // A menu chosen in the menu bar runs after the menu closes; Selection.activeGameObject reaches the editor.
    app.choose_menu_item(&mut |a: &mut EditorApp| a.draw_script_top_menus(), "Tools/Sub/Make Cube");
    assert_eq!(app.pending_menu, vec![("Tools/Sub/Make Cube".to_string(), 0)]);
    frames(&mut app, 2);
    let cube = app.scene().find_by_name("MenuCube").expect("MenuCube");
    assert_eq!(app.selected, cube);
    assert_eq!(log_count("active is cube=True"), 1);

    // ---- editor services from a menu
    assert!(app.invoke_script_menu("Tools/Services", 0));
    assert_eq!(log_count("folder Assets/Made valid=True"), 1);
    assert_eq!(log_count("dialog=True"), 1);
    assert_eq!(log_count("spin active=True"), 1);
    assert_eq!(app.script_progress(), (0.5, "Work: half".to_string()));
    frames(&mut app, 2);
    assert_eq!((app.tool, app.custom_tool.as_str()), (Tool::Custom, "SpinTool"));
    app.refresh_custom_tools();
    let spin =
        app.workspace.editor_scripting.custom_tools.iter().find(|t| t.type_name == "SpinTool").expect("SpinTool");
    assert_eq!(spin.name, "Spin");
    assert!(app.custom_tool_available("SpinTool") && !app.custom_tool_available("Nope"));
    app.set_custom_tool("");
    assert_eq!(app.tool, Tool::Move);
    // The progress bar window shows while the script keeps it open.
    assert!(gui::find_window_by_name("##scriptprogress").is_some());
    let (mut r, mut out) = (0.0, String::new());
    editor_service(&app.service_bridge, "editor.progress", "", "", -1.0, &mut r, &mut out);

    // ---- EditorWindow: opened by a menu, drawn as a dock window, OnGUI building UI Toolkit elements
    app.choose_menu_item(&mut |a: &mut EditorApp| a.draw_script_top_menus(), "Tools/Open Window");
    frames(&mut app, 4);
    let w = app.workspace.editor_scripting.script_windows.first().cloned().expect("script window");
    assert_eq!((w.title.as_str(), w.type_name.as_str()), ("My Win", "MyWindow"));
    assert!(gui::find_window_by_name(&w.window_name()).is_some());
    let wroot = script_window_root(w.id);
    assert_eq!(wroot.child_at(0).name(), "imgui");
    assert!(find_text(wroot, "Counter") && find_text(wroot, "Note") && find_text(wroot, "help"), "OnGUI content");
    assert!(find_text(wroot, "created in CreateGUI"), "CreateGUI content");
    assert_eq!(app.execute_method("MyWindow.Report"), 0);
    assert_eq!(log_count("window state 41/hi/My Win/gui=True"), 1);
    let wm = menu::record(&mut || app.draw_script_window_menu(), std::rc::Rc::new(|_: &[i32]| {}));
    assert!(wm.iter().any(|i| i.text == "My Win"));
    // Window persistence.
    app.ephemeral = false;
    app.save_script_windows();
    app.ephemeral = true;
    let saved = std::fs::read_to_string(app.project_root.join("Library/EditorWindows.json")).unwrap();
    assert!(saved.contains("\"MyWindow\"") && saved.contains("\"counter\": 41"), "{saved}");

    // ---- custom inspectors
    assert!(app.has_managed_inspector("Mover"));
    assert!(!app.has_managed_inspector("ToolsMenu"));
    let (mover, comp) = add_script(&app, "Mover", "Mover", serde_json::json!({"speed": 1}));
    app.select(mover);
    let insp = UiHost::new("Inspector test");
    editor_scripting::run_toolkit_gui(insp.root(), || app.draw_managed_inspector(comp));
    assert_eq!(app.scene().get_as::<ScriptComponent>(comp).unwrap().fields["speed"], serde_json::json!(7.5));
    assert!(find_text(insp.root(), "custom editor"), "the managed inspector built its GUI");
    assert!(app.changed_this_frame && app.change_label == "Edit Script Field");

    // ---- inspector attributes: conditions, messages, buttons and [OnValueChanged] in edit mode
    assert!(!app.has_managed_inspector("Archer"));
    let (archer, acomp) = add_script(&app, "Archer", "Archer", serde_json::json!({"kind": "Melee"}));
    app.select(archer);
    let attrs = UiHost::new("Attributes test");
    let pass = |app: &mut EditorApp| ui::pass(attrs.root(), || app.draw_script_inspector(acomp));
    pass(&mut app);
    let r = attrs.root();
    assert!(shown_text(r, "Combat") && shown_text(r, "Kind") && shown_text(r, "Target is required."));
    assert!(!shown_text(r, "Range") && !shown_text(r, "Bow"), "ShowIf(kind, Ranged) hides the field and its group");
    assert!(shown_text(r, "Max Level") && !shown_text(r, "Retire"));
    app.scene_mut().get_as_mut::<ScriptComponent>(acomp).unwrap().fields["kind"] = serde_json::json!("Ranged");
    pass(&mut app);
    assert!(shown_text(r, "Bow"), "the condition reads the stored field at once");
    press(r, "Max Level");
    app.changed_this_frame = false;
    pass(&mut app);
    app.run_deferred();
    let fields = app.scene().get_as::<ScriptComponent>(acomp).unwrap().fields.clone();
    assert_eq!(
        (fields["level"].clone(), fields["power"].clone()),
        (serde_json::json!(99), serde_json::json!(990)),
        "{fields}"
    );
    assert!(app.changed_this_frame, "the button's changes are recorded for undo");
    app.workspace.panels.inspector_state_cache.clear();
    pass(&mut app);
    assert!(shown_text(r, "Retire"), "ShowIf on a property, read from the edit-mode instance");
    // A [CustomEditor] drawing the default inspector honours the attributes too.
    let (tagged, tcomp) = add_script(&app, "Tagged", "Tagged", serde_json::json!({"on": false}));
    app.select(tagged);
    let tinsp = UiHost::new("Tagged test");
    editor_scripting::run_toolkit_gui(tinsp.root(), || app.draw_managed_inspector(tcomp));
    assert!(!find_text(tinsp.root(), "Visible Speed") && find_text(tinsp.root(), "Ping"));
    app.scene_mut().get_as_mut::<ScriptComponent>(tcomp).unwrap().fields["on"] = serde_json::json!(true);
    editor_scripting::run_toolkit_gui(tinsp.root(), || app.draw_managed_inspector(tcomp));
    assert!(find_text(tinsp.root(), "Visible Speed"));

    // ---- gizmos and scene handles
    let (beacon, bcomp) = add_script(&app, "Beacon", "Beacon", serde_json::json!({"radius": 3}));
    frames(&mut app, 2);
    assert!(app.workspace.editor_scripting.gizmo_types.iter().any(|t| t == "Beacon"));
    assert_eq!(app.engine.gizmo_lines().len(), 96, "three 32-segment circles");
    app.workspace.editor_scripting.gizmo_cats.hidden_scripts.insert("Beacon".into());
    app.update_script_gizmos();
    assert!(app.engine.gizmo_lines().is_empty());
    app.workspace.editor_scripting.gizmo_cats.hidden_scripts.clear();
    app.select(beacon);
    let mut canvas = RecordingCanvas {
        input: CanvasInput { mouse: Vec2::new(-100.0, -100.0), ..Default::default() },
        ..Default::default()
    };
    let view_proj = app.cam.view() * app.cam.projection(800.0 / 600.0);
    let used = app.draw_scene_handles(&mut canvas, Vec2::new(0.0, 0.0), 800, 600, view_proj, false);
    assert!(!used);
    assert_eq!(canvas.clip_depth, 0);
    assert!(canvas.draws.iter().any(|d| matches!(d, HandleDraw::Text(_, _, t) if t == "beacon")));
    assert!(canvas.draws.iter().filter(|d| matches!(d, HandleDraw::Line(..))).count() > 100, "radius handle circles");
    assert_eq!(app.scene().get_as::<ScriptComponent>(bcomp).unwrap().fields["radius"], serde_json::json!(3.5));

    // ---- [SettingsProvider] pages and [Shortcut] commands
    app.refresh_script_extras();
    let pages = app.workspace.editor_scripting.script_settings.as_array().cloned().unwrap_or_default();
    assert!(pages.iter().any(|p| p["label"] == "My Game"), "{pages:?}");
    assert_eq!(app.shortcut_text("Scripts/My Tools/Spawn").as_deref(), Some("Ctrl+Alt+S"));
    assert!(app.run_command("Scripts/My Tools/Spawn"));
    assert_eq!(log_count("spawn shortcut ran"), 1);

    // ---- --execute-method entry points
    assert_eq!(app.execute_method("ToolsMenu.ExitWith"), 7);
    assert!(app.exit_requested);
    app.exit_requested = false;
    app.exit_code = -1;
    assert_eq!(app.execute_method("Nope.Missing"), 1);
    assert!(log_count("--execute-method Nope.Missing failed") >= 1);

    // ---- ECS in the editor: worlds and entities in the Hierarchy, an entity in the Inspector, the Systems window
    use zengine_editor::panels::entities_window::{EcsRow, decode_row};
    let (spawner, _) = add_script(&app, "EcsSpawnerHost", "EcsSpawner", serde_json::json!({}));
    app.select(0);
    app.enter_play();
    assert!(app.engine.state() != zengine_engine::PlayState::Edit, "{}", app.engine.script_diagnostics());
    frames(&mut app, 40);
    let worlds = app.tools.entities_window.worlds.clone();
    let world = worlds.iter().find(|w| w.name == "Default World").expect("the default world in the Hierarchy");
    assert_eq!(world.game_objects, 1, "{world:?}");
    let names: Vec<&str> = world.listed.iter().map(|e| e.2.as_str()).collect();
    assert!(names.contains(&"Probe 0") && names.contains(&"Probe 2") && names.contains(&"Bare"), "{names:?}");
    assert!(!names.contains(&"EcsSpawnerHost"), "GameObject entities show as GameObjects");
    let hier = app.toolkit_host("Hierarchy").expect("Hierarchy").root();
    assert_eq!(texts_starting(hier, "World: Default World ("), vec![world.label()], "the world node opens by itself");
    assert!(find_text(hier, "Probe 1"), "entity rows");
    assert!(find_text(hier, "EcsSpawnerHost") && app.scene().is_alive(spawner));
    let probe = world.listed.iter().find(|e| e.2 == "Probe 1").unwrap().clone();
    let row = zengine_editor::panels::entities_window::entity_row(world.index, probe.0, probe.1);
    assert_eq!(decode_row(row), Some(EcsRow::Entity { world: world.index, index: probe.0, version: probe.1 }));

    // Selecting an entity shows its components (read-only) in the Inspector.
    let e = app.entity_of_row(world.index, probe.0, probe.1);
    app.select_entity(e);
    frames(&mut app, 3);
    let insp = app.tools.entities_window.inspect.clone();
    assert_eq!(insp["exists"], serde_json::json!(true), "{insp}");
    let comps = insp["components"].as_array().unwrap();
    let comp = |ty: &str| comps.iter().find(|c| c["type"] == ty).unwrap_or_else(|| panic!("{ty}: {insp}")).clone();
    let vel = comp("ProbeVelocity");
    assert!(vel["fields"].as_array().unwrap().iter().any(|f| f["name"] == "Value"), "{vel}");
    assert_eq!(comp("ProbeStunned")["enabled"], serde_json::json!(false));
    assert_eq!(comp("ProbeTrail")["length"], serde_json::json!(1));
    assert!(comp("LocalTransform")["fields"].as_array().unwrap().iter().any(|f| f["name"] == "Position"));
    let einsp = app.toolkit_host("Entity Inspector").expect("entity inspector").root();
    assert!(find_text(einsp, "Probe 1") && find_text(einsp, "ProbeVelocity"), "the Inspector shows the entity");
    assert!(find_text(einsp, "ProbeStunned  (disabled)  [Tag]") && find_text(einsp, "ProbeTrail  [Buffer]"));
    // Selecting a GameObject drops the entity.
    app.select(spawner);
    frames(&mut app, 2);
    assert!(app.tools.entities_window.selected.is_none());

    // "t:Type" searches by component type: entities and GameObjects.
    app.workspace.hierarchy_uitk.filter = "t:ProbeStunned".into();
    frames(&mut app, 40);
    let w = app.tools.entities_window.worlds.iter().find(|w| w.name == "Default World").unwrap();
    assert_eq!(w.total, 3, "{w:?}");
    let hier = app.toolkit_host("Hierarchy").unwrap().root();
    assert!(shown_text(hier, "Probe 0") && !shown_text(hier, "Bare") && !shown_text(hier, "EcsSpawnerHost"));
    app.workspace.hierarchy_uitk.filter = "t:EcsSpawner".into();
    frames(&mut app, 40);
    let hier = app.toolkit_host("Hierarchy").unwrap().root();
    assert!(shown_text(hier, "EcsSpawnerHost") && !shown_text(hier, "Probe 0"));
    app.workspace.hierarchy_uitk.filter.clear();

    // The Systems window: groups and systems in update order, entity counts, timings, scheduling, queries.
    app.show.entity_systems = true;
    frames(&mut app, 40);
    let systems = app.tools.entities_window.systems.clone();
    let at = |name: &str| systems.iter().position(|s| s.name == name).unwrap_or_else(|| panic!("{name}: {systems:?}"));
    let sim = at("SimulationSystemGroup");
    let mover = &systems[at("ProbeMoveSystem")];
    assert!(systems[sim].group && systems[sim].depth == 0 && mover.depth == 1, "{systems:?}");
    assert!(at("ProbeSpawnSystem") < at("ProbeMoveSystem") && sim < at("ProbeMoveSystem"));
    assert_eq!(mover.after, vec!["ProbeSpawnSystem".to_string()]);
    assert_eq!(mover.scheduling(), "after ProbeSpawnSystem");
    assert!(mover.enabled && mover.running && mover.ms >= 0.0);
    assert_eq!(mover.entities, 4, "three probes and the GameObject entity: {mover:?}");
    assert!(
        mover.queries.iter().any(|(q, n)| q.contains("RW LocalTransform") && q.contains("RW ProbeVelocity") && *n == 4),
        "{mover:?}"
    );
    assert_eq!(mover.queries.len(), 1, "one query, recorded once over many frames: {mover:?}");
    let sys = app.toolkit_host("Systems").expect("Systems window").root();
    assert!(find_text(sys, "ProbeMoveSystem") && find_text(sys, "after ProbeSpawnSystem"));
    let ty = mover.type_name.clone();
    app.tools.entities_window.selected_system = ty.clone();
    frames(&mut app, 2);
    let sys = app.toolkit_host("Systems").unwrap().root();
    assert!(!texts_starting(sys, "All: RW LocalTransform").is_empty(), "the selected system's queries");
    // Turning a system off stops it.
    app.set_ecs_system_enabled(&ty, false);
    frames(&mut app, 40);
    let mover = app.tools.entities_window.systems.iter().find(|s| s.type_name == ty).unwrap().clone();
    assert!(!mover.enabled && !mover.running, "{mover:?}");
    let ticks = |app: &mut EditorApp| {
        app.refresh_entity_inspector(true);
        app.tools.entities_window.inspect["components"]
            .as_array()
            .and_then(|c| c.iter().find(|c| c["type"] == "ProbeVelocity"))
            .and_then(|c| {
                c["fields"].as_array()?.iter().find(|f| f["name"] == "Ticks")?["value"].as_str()?.parse::<i32>().ok()
            })
            .unwrap_or(-1)
    };
    app.select_entity(e);
    let before = ticks(&mut app);
    frames(&mut app, 5);
    assert!(before > 0 && ticks(&mut app) == before, "a disabled system does not update");
    app.set_ecs_system_enabled(&ty, true);
    frames(&mut app, 5);
    assert!(ticks(&mut app) > before);

    app.exit_play();
    frames(&mut app, 40);
    assert!(app.tools.entities_window.worlds.is_empty() && app.tools.entities_window.selected.is_none());
    let hier = app.toolkit_host("Hierarchy").unwrap().root();
    assert!(texts_starting(hier, "World: ").is_empty(), "no worlds in Edit mode");
    app.show.entity_systems = false;

    // ---- Web builds with scripts: the .NET player (players/web/dotnet/_framework/) in place of the light one, the
    // page that starts it, and the scripts compiled for the web in game.pak; a newer player's files replace the old.
    // Assemblies the game cannot reach stay out, and the boot config in dotnet.js no longer lists them: webcil images
    // stand in for the player's, ZEngine's (the scripts reference it) and the editor scripts' (nothing the player
    // runs references them).
    let players = exe_dir.join("players");
    let _ = std::fs::remove_dir_all(&players);
    let framework = players.join("web").join("dotnet").join("_framework");
    let scripts = root.join("Library/ScriptAssemblies");
    for (name, dll) in [
        ("ZEngine.wasm", exe_dir.join("managed/ZEngine.dll")),
        ("Assembly-CSharp-Editor.wasm", scripts.join("Assembly-CSharp-Editor.dll")),
    ] {
        std::fs::create_dir_all(&framework).unwrap();
        std::fs::write(framework.join(name), webcil(&std::fs::read(&dll).unwrap())).unwrap();
    }
    let assembly = |n: &str| format!(r#"{{"virtualPath": "{n}", "name": "{n}"}}"#);
    let boot = format!(
        r#"start(/*json-start*/{{"mainAssemblyName": "ZEngine.Web", "resources": {{"coreAssembly": [], "assembly": [{}, {}]}}}}/*json-end*/);"#,
        assembly("ZEngine.wasm"),
        assembly("Assembly-CSharp-Editor.wasm")
    );
    write(&framework.join("dotnet.js"), &boot);
    write(&framework.join("old.wasm"), "old");
    let web_out = dir.path().join("WebOut");
    write(&web_out.join("zengine_player.wasm"), "light player of an earlier build");
    // NativeAOT chosen for desktop builds: the web player still runs the scripts on Mono, from game.pak.
    app.engine.settings_mut().build_target = 2;
    app.engine.settings_mut().scripting_backend = 1;
    let (ok, msg) = app.build_player(&web_out);
    assert!(ok, "{msg}");
    assert_eq!(app.tools.build_pipeline.last_build.scripting_backend, "Mono");
    assert!(!web_out.join("zengine_player.wasm").exists() && !web_out.join("zengine_player.wasm.z").exists());
    let js = std::fs::read_to_string(web_out.join("_framework/dotnet.js")).unwrap();
    assert!(js.starts_with("start(/*json-start*/{") && js.ends_with("}/*json-end*/);"), "{js}");
    assert!(js.contains(r#""name": "ZEngine.wasm""#) && !js.contains("Assembly-CSharp-Editor"), "{js}");
    assert!(web_out.join("_framework/ZEngine.wasm.z").is_file());
    assert!(!web_out.join("_framework/Assembly-CSharp-Editor.wasm.z").exists());
    assert!(web_out.join("_framework/old.wasm.z").is_file(), "a module that is no assembly goes as it is");
    let page = std::fs::read_to_string(web_out.join("index.html")).unwrap();
    assert!(page.contains("./_framework/${versioned('dotnet.js')}") && page.contains("game.pak"), "{page}");
    assert!(
        page.contains("navigator.hardwareConcurrency")
            && page.contains("pthreadPoolInitialSize")
            && page.contains("pthreadPoolUnusedSize")
            && page.contains("DOTNET_ThreadPool_ForceMinWorkerThreads")
            && page.contains("DOTNET_ThreadPool_ForceMaxWorkerThreads")
            && page.contains("fixPthreadPoolLoaded"),
        "web-mt worker pool sizing and .NET ThreadPool cap must be in index-dotnet.html"
    );
    let pak = std::fs::read(web_out.join("game.pak")).unwrap();
    let len = u32::from_le_bytes(pak[8..12].try_into().unwrap()) as usize;
    let index: Vec<Json> = serde_json::from_slice(&pak[12..12 + len]).unwrap();
    let paths: Vec<&str> = index.iter().map(|f| f["path"].as_str().unwrap()).collect();
    assert!(paths.contains(&"Library/ScriptAssemblies/Assembly-CSharp.dll"), "{paths:?}");
    assert!(!paths.iter().any(|p| p.ends_with("Editor.dll") || p.starts_with("managed/")), "{paths:?}");
    std::fs::remove_file(framework.join("old.wasm")).unwrap();
    write(&framework.join("dotnet.native.wasm"), "new");
    let (ok, msg) = app.build_player(&web_out);
    assert!(ok, "{msg}");
    assert!(
        !web_out.join("_framework/old.wasm.z").exists() && web_out.join("_framework/dotnet.native.wasm.z").is_file()
    );
    std::fs::remove_dir_all(&players).unwrap();

    // ---- Desktop CoreCLR build: scripts go into game.pak and load back through the VFS bridge ----
    let desktop_out = dir.path().join("DesktopOut");
    let fake_exe = dir.path().join("FakeExe");
    std::fs::create_dir_all(fake_exe.join("managed")).unwrap();
    for entry in std::fs::read_dir(exe_dir.join("managed")).unwrap().flatten() {
        let p = entry.path();
        if p.is_file() {
            let _ = std::fs::copy(&p, fake_exe.join("managed").join(entry.file_name()));
        }
    }
    let player_name = if cfg!(windows) { "zengine-player.exe" } else { "zengine-player" };
    std::fs::write(fake_exe.join(player_name), b"player").unwrap();
    app.exe_dir = fake_exe;
    app.engine.settings_mut().build_target = -1;
    app.engine.settings_mut().scripting_backend = 0;
    // The client package builds even with unfinished server code.
    let server = root.join("Assets/Server");
    let client = root.join("Assets/Client");
    write(&server.join("Game.Server.asmdef"), r#"{"name":"Game.Server","role":"server"}"#);
    write(&client.join("Game.Client.asmdef"), r#"{"name":"Game.Client","role":"client"}"#);
    write(&client.join("View.cs"), "public class ViewProbe : ZEngine.MonoBehaviour {}");
    write(&server.join("Rules.cs"), "#error unfinished server");
    let (ok, msg) = app.build_player(&desktop_out);
    assert!(ok, "{msg}");
    assert!(desktop_out.join("game.pak").is_file());
    assert!(!desktop_out.join("Library").exists(), "ScriptAssemblies live in game.pak, not loose on disk");
    {
        let pak = zengine_core::pak::PakArchive::open(&desktop_out.join("game.pak")).expect("desktop game.pak");
        assert!(pak.has_file("Library/ScriptAssemblies/Assembly-CSharp.dll"));
        assert!(pak.has_file("Library/ScriptAssemblies/Assemblies.json"));
        assert!(pak.has_file("Library/ScriptAssemblies/Game.Client.dll"));
        assert!(!pak.has_file("Library/ScriptAssemblies/Game.Server.dll"));
        assert!(!pak.has_file("Library/ScriptAssemblies/Assembly-CSharp-Editor.dll"));
    }
    {
        // Building the server from the interactive editor must restore client assemblies afterwards.
        write(&server.join("Rules.cs"), "public class RulesProbe : ZEngine.MonoBehaviour {}");
        let server_out = dir.path().join("ServerOut");
        app.engine.settings_mut().server_build = true;
        let (ok, msg) = app.build_player(&server_out);
        assert!(ok, "{msg}");
        assert!(server_out.join("boot.json").is_file());
        let pak = zengine_core::pak::PakArchive::open(&server_out.join("game.pak")).unwrap();
        assert!(pak.has_file("Library/ScriptAssemblies/Game.Server.dll"));
        assert!(!pak.has_file("Library/ScriptAssemblies/Game.Client.dll"));
        assert!(app.engine.scripts().has_type("ViewProbe"));
        assert!(!app.engine.scripts().has_type("RulesProbe"));
    }
    {
        let _guard = zengine_core::files::PakGuard::mount(&desktop_out, desktop_out.join("game.pak")).unwrap();
        let dll = desktop_out.join("Library/ScriptAssemblies/Assembly-CSharp.dll");
        assert!(
            app.engine.scripts().load_assembly(&dll, true),
            "CoreCLR ScriptHost must load Assembly-CSharp.dll directly from game.pak"
        );
    }

    app.shutdown();
}
