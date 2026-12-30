//! Core panels headless (group B): Hierarchy, Inspector, Project and Console on UI Toolkit, the asset inspectors
//! (material, shader, input actions, audio), the Hierarchy / Project menus and drops, script locations.

use zengine_assets::AssetType;
use zengine_core::{Json, ObjectId, log};
use zengine_editor::app::{Args, Dialog, EditorApp};
use zengine_editor::gui;
use zengine_editor::panels::panels::{asset_picker_entries, pretty, script_location_in};
use zengine_math::{Vec2, Vec3};
use zengine_scene::components::{MeshRenderer, SpriteRenderer};
use zengine_ui::uitk::{DropdownField, Element, Event, EventType, Label, TextField, Toggle, TreeView, VectorField};

const SIZE: Vec2 = Vec2 { x: 1600.0, y: 900.0 };

fn open_app(dir: &std::path::Path) -> EditorApp {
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

/// The root element of one of the editor's toolkit windows.
fn panel_root(app: &EditorApp, name: &str) -> Element {
    app.uitk_windows.get(name).and_then(|w| w.host()).map(|h| h.root()).unwrap_or_else(|| panic!("window {name}"))
}

fn labels(root: Element) -> Vec<String> {
    root.query("", "", "Label").iter().map(|l| l.text()).collect()
}

fn has_text(root: Element, text: &str) -> bool {
    let mut hit = false;
    root.visit(&mut |e| {
        if e.text().contains(text) {
            hit = true;
        }
    });
    hit
}

fn write(app: &EditorApp, rel: &str, text: &str) {
    let p = app.project_root.join(rel);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, text).unwrap();
}

#[test]
fn script_locations_and_pretty_names() {
    assert_eq!(
        script_location_in("Assets/Scripts/Player.cs(12,5): error CS1002"),
        Some(("Assets/Scripts/Player.cs".into(), 12))
    );
    assert_eq!(script_location_in("  at Foo.Bar () (at Assets/A.cs:34)"), Some(("Assets/A.cs".into(), 34)));
    assert_eq!(script_location_in("see Assets/B.cs for details"), Some(("Assets/B.cs".into(), 0)));
    assert_eq!(script_location_in("Assets/readme.txt and Assets/C.cs:7"), Some(("Assets/C.cs".into(), 7)));
    assert_eq!(script_location_in("no location"), None);
    assert_eq!(pretty("moveSpeed"), "Move Speed");
    assert_eq!(pretty("useGravity"), "Use Gravity");
    assert_eq!(pretty("HDR"), "HDR");
}

#[test]
fn hierarchy_lists_selects_filters_and_renames() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = open_app(dir.path());
    let parent = app.create_object("Parent", None);
    let child = app.scene_mut().create("Child", Some(parent));
    app.select(0);
    frames(&mut app, 3);
    let root = panel_root(&app, "Hierarchy");
    let tree = root.q_as::<TreeView>("tree", "").expect("tree");
    let roots = app.scene().roots().to_vec();
    let ids: Vec<ObjectId> = tree.rows().iter().filter(|r| r.depth == 0).map(|r| r.id as ObjectId).collect();
    assert_eq!(ids, roots);
    assert_eq!(app.hierarchy_order_prev, tree.rows().iter().map(|r| r.id as ObjectId).collect::<Vec<_>>());

    // A selection made elsewhere is revealed and selected in the tree.
    app.select(child);
    frames(&mut app, 2);
    assert_eq!(tree.selected_ids(), vec![child as u64]);
    assert!(tree.rows().iter().any(|r| r.id == child as u64));

    // Search: a flat list of matches.
    app.workspace.hierarchy_uitk.filter = "chi".into();
    frames(&mut app, 2);
    let rows: Vec<u64> = tree.rows().iter().map(|r| r.id).collect();
    assert_eq!(rows, vec![child as u64]);
    app.workspace.hierarchy_uitk.filter = "nothing like this".into();
    frames(&mut app, 2);
    let empty = root.q_as::<Label>("empty", "").unwrap();
    assert_eq!(empty.text(), "No objects match the search");
    assert!(!empty.style().display_none);
    app.workspace.hierarchy_uitk.filter.clear();
    frames(&mut app, 2);

    // Selecting in the tree selects in the editor.
    tree.set_selected_ids(&[parent as u64], true);
    frames(&mut app, 1);
    assert_eq!(app.selected, parent);

    // Rename in place: a field over the row; its commit renames the object.
    app.renaming_object = parent;
    frames(&mut app, 2);
    let host = app.uitk_windows.get("Hierarchy").and_then(|w| w.host()).unwrap();
    let field = host.panel().overlay().q_as::<TextField>("", "hier-rename").expect("rename field");
    assert_eq!(field.value(), "Parent");
    field.set_value("Renamed", false);
    let commit = field.input().kind().on_commit.borrow().clone().unwrap();
    commit();
    frames(&mut app, 2);
    assert_eq!(app.scene().get(parent).unwrap().name, "Renamed");
    assert_eq!(app.renaming_object, 0);
    assert!(host_overlay_empty(&app, "Hierarchy"));
    app.shutdown();
}

fn host_overlay_empty(app: &EditorApp, name: &str) -> bool {
    let host = app.uitk_windows.get(name).and_then(|w| w.host()).unwrap();
    host.panel().overlay().q_as::<TextField>("", "").is_none()
}

#[test]
fn hierarchy_menus_and_drops() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = open_app(dir.path());
    frames(&mut app, 1);
    let before = app.scene().objects().len();
    app.choose_menu_item(&mut |a: &mut EditorApp| a.draw_hierarchy_create_items(), "Cube");
    app.choose_menu_item(&mut |a: &mut EditorApp| a.draw_hierarchy_create_items(), "Camera");
    assert_eq!(app.scene().objects().len(), before + 2);
    let cam = app.selected;
    assert_eq!(app.scene().get(cam).unwrap().name, "Camera");
    assert!(app.scene().find_component_by_name(cam, "Camera").is_some());
    assert_eq!(app.scene().transform(cam).local_position, Vec3::new(0.0, 1.5, -6.0));
    let cube = app.scene().find_by_name("Cube").unwrap();

    // Context menu: an empty child, a prefab of the object.
    app.choose_menu_item(
        &mut |a: &mut EditorApp| {
            a.draw_hierarchy_context_items(cube);
        },
        "Create Empty Child",
    );
    let kid = app.selected;
    assert_eq!(app.scene().transform(kid).parent(), Some(cube));
    app.choose_menu_item(
        &mut |a: &mut EditorApp| {
            a.draw_hierarchy_context_items(cube);
        },
        "Save as Prefab",
    );
    assert!(app.db().find_by_path("Assets/Cube.prefab").is_some(), "{}", app.status);
    assert!(zengine_assets::prefab::is_instance(&app.scene(), cube));

    // Drops: reparent / unparent, a material onto a renderer, a texture becomes a sprite.
    app.drop_on_hierarchy_object(Some(cam), "ZENGINE_GO", &kid.to_string());
    assert_eq!(app.scene().transform(kid).parent(), Some(cam));
    app.drop_on_hierarchy_object(Some(kid), "ZENGINE_GO", &cam.to_string());
    assert_eq!(app.scene().transform(cam).parent(), None, "no cycles");
    app.drop_on_hierarchy_object(None, "ZENGINE_GO", &kid.to_string());
    assert_eq!(app.scene().transform(kid).parent(), None);
    let mat = app.db().create_material_asset("Assets", "Red");
    app.drop_on_hierarchy_object(Some(cube), "ZENGINE_ASSET", &mat);
    let guid = app.db().ref_from_path(&mat);
    let mr = app.scene().get_component::<MeshRenderer>(cube).unwrap().material.clone();
    assert_eq!(mr, guid);
    let png = app.project_root.join("Assets/Sprite.png");
    zengine_assets::save_png(&png, 2, 2, &[255u8; 16]);
    app.db().refresh();
    app.drop_on_hierarchy_object(Some(kid), "ZENGINE_ASSET", "Assets/Sprite.png");
    let sprite = app.scene().get_component::<SpriteRenderer>(kid).map(|s| s.sprite.clone());
    assert_eq!(sprite, Some(app.db().ref_from_path("Assets/Sprite.png")));
    // Single-instance components are refused.
    app.add_component_by_name(cube, "MeshRenderer", false);
    assert!(app.status.contains("only one is allowed"), "{}", app.status);
    app.add_component_by_name(kid, "UIImage", false);
    assert!(app.scene().find_component_by_name(kid, "RectTransform").is_some());
    app.shutdown();
}

#[test]
fn inspector_binds_fields_filters_and_menus() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = open_app(dir.path());
    let go = app.create_object("Box", Some("Cube"));
    frames(&mut app, 3);
    let root = panel_root(&app, "Inspector");
    let titles: Vec<String> = root.query("", "zengine-component__title", "").iter().map(|t| t.text()).collect();
    assert_eq!(titles[0], "Transform");
    assert!(titles.contains(&"Mesh Renderer".to_string()), "{titles:?}");
    assert!(root.q("", "zengine-add-component", "").is_some());

    // Header: the name field is bound two-way.
    let name = root.q_as::<TextField>("", "zengine-go-header__name").unwrap();
    assert_eq!(name.value(), "Box");
    name.set_value("Crate", true);
    frames(&mut app, 2);
    assert_eq!(app.scene().get(go).unwrap().name, "Crate");
    assert_eq!(app.undo.undo_label(), "Rename");
    // The active toggle.
    let active = root.q_as::<Toggle>("", "zengine-go-header__active").unwrap();
    active.set_value(false, true);
    frames(&mut app, 1);
    assert!(!app.scene().get(go).unwrap().active_self());
    active.set_value(true, true);
    frames(&mut app, 1);

    // Transform position through its vector field; rotation edited as Euler angles.
    let pos = root
        .query("", "", "")
        .into_iter()
        .find(|e| e.binding_path() == "position")
        .and_then(|e| e.downcast::<VectorField>())
        .unwrap();
    pos.el().set_value_json(&serde_json::json!([1.0, 2.0, 3.0]), true);
    frames(&mut app, 2);
    assert_eq!(app.scene().transform(go).local_position, Vec3::new(1.0, 2.0, 3.0));
    assert_eq!(app.undo.undo_label(), "Edit Component");
    let rot = root.query("", "", "").into_iter().find(|e| e.binding_path() == "rotation").unwrap();
    rot.set_value_json(&serde_json::json!([0.0, 90.0, 0.0]), true);
    frames(&mut app, 2);
    let e = app.scene().transform(go).local_rotation.to_euler();
    assert!((e.y - 90.0).abs() < 0.01, "{e:?}");
    // Values changed elsewhere show in the fields.
    app.scene_mut().transform_mut(go).local_position = Vec3::new(5.0, 0.0, 0.0);
    frames(&mut app, 2);
    assert_eq!(pos.el().get_value_json()[0].as_f64(), Some(5.0));

    // Layer dropdown.
    let layer = root.query("", "", "").into_iter().find(|e| e.binding_path() == "layer").unwrap();
    let layer = layer.downcast::<DropdownField>().unwrap();
    assert!(layer.choices().iter().any(|c| c == "0: Default"), "{:?}", layer.choices());

    // Filter: only the matching rows and components stay.
    app.workspace.inspector_uitk.filter = "scale".into();
    frames(&mut app, 3);
    let root = panel_root(&app, "Inspector");
    let shown: Vec<String> = root
        .query("", "zengine-component", "")
        .iter()
        .filter(|b| !b.has_class("insp-hidden"))
        .map(|b| b.q("", "zengine-component__title", "").unwrap().text())
        .collect();
    // Transform's Scale and Mesh Renderer's Scale In Lightmap; the collider has no such row.
    assert_eq!(shown, vec!["Transform".to_string(), "Mesh Renderer".to_string()]);
    let pos = root.query("", "", "").into_iter().find(|e| e.binding_path() == "position").unwrap();
    assert!(pos.has_class("insp-hidden"));
    app.workspace.inspector_uitk.filter.clear();
    frames(&mut app, 3);
    let root = panel_root(&app, "Inspector");
    assert!(root.query("", "insp-hidden", "").is_empty());

    // Adding a component rebuilds the panel.
    app.add_component_by_name(go, "Rigidbody", false);
    frames(&mut app, 2);
    let root = panel_root(&app, "Inspector");
    assert!(labels(root).iter().any(|l| l == "Rigidbody"));
    // The component menu: Remove Component.
    let rb = app.scene().find_component_by_name(go, "Rigidbody").unwrap();
    app.choose_menu_item(
        &mut |a: &mut EditorApp| {
            if a.draw_component_menu_items(go, rb) {
                a.scene_mut().remove_component(rb);
            }
        },
        "Remove Component",
    );
    assert!(app.scene().find_component_by_name(go, "Rigidbody").is_none());

    // Add Component popup opens a search list.
    app.workspace.inspector_uitk.add_component = true;
    frames(&mut app, 1);
    assert!(app.menus.popups.as_ref().is_some_and(|h| h.panel().overlay().child_count() > 0));
    app.shutdown();
}

#[test]
fn project_shows_tiles_creates_renames_and_moves() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = open_app(dir.path());
    frames(&mut app, 2);
    assert!(app.run_test_command("project-create:Folder"));
    assert_eq!(app.renaming_asset, "Assets/New Folder");
    app.renaming_asset.clear();
    assert!(app.run_test_command("project-create:Material"));
    assert_eq!(app.selected_asset, "Assets/New Material.mat");
    assert!(app.run_test_command("project-create:Input Actions"));
    assert_eq!(app.selected_asset, "Assets/PlayerControls.inputactions");
    assert!(app.run_test_command("project-create:Shader/Lit Shader"));
    assert_eq!(app.selected_asset, "Assets/NewLitShader.shader");
    assert!(app.run_test_command("project-create:2D/Rule Tile"));
    assert_eq!(app.selected_asset, "Assets/New Rule Tile.tile");
    assert!(app.run_test_command("project-create:Scene"));
    assert_eq!(app.selected_asset, "Assets/New Scene.scene");
    assert!(app.run_test_command("project-create:Animation Clip"));
    assert!(app.run_test_command("project-create:Audio Mixer"));
    assert_eq!(app.engine.settings().audio_mixer, app.db().ref_from_path("Assets/New Mixer.mixer"));
    frames(&mut app, 2);

    let root = panel_root(&app, "Project");
    let tiles: Vec<String> = root
        .query("", "proj-tile", "")
        .iter()
        .map(|t| t.user_value("path").and_then(|v| v.as_str().map(str::to_string)).unwrap_or_default())
        .collect();
    let folders = tiles.iter().take_while(|t| !t.contains('.')).count();
    assert!(tiles[..folders].contains(&"Assets/New Folder".to_string()), "folders first: {tiles:?}");
    assert!(tiles[folders..].iter().all(|t| t.contains('.')), "folders first: {tiles:?}");
    assert!(tiles.contains(&"Assets/New Material.mat".to_string()));
    // The selected asset's tile is highlighted.
    app.selected_asset = "Assets/New Material.mat".into();
    frames(&mut app, 1);
    let sel: Vec<Element> = root.query("", "proj-tile--selected", "");
    assert_eq!(sel.len(), 1);
    // Search.
    app.workspace.project_uitk.filter = "shader".into();
    frames(&mut app, 1);
    let n = root.query("", "proj-tile", "").len();
    assert_eq!(n, 1);
    app.workspace.project_uitk.filter.clear();

    // Rename keeps the extension and the .meta; moves go into folders.
    assert!(app.rename_asset("Assets/New Material.mat", "Brick"));
    assert!(app.db().find_by_path("Assets/Brick.mat").is_some());
    assert!(app.project_root.join("Assets/Brick.mat.meta").exists());
    assert!(app.move_asset_to_folder("Assets/Brick.mat", "Assets/New Folder"));
    assert!(app.db().find_by_path("Assets/New Folder/Brick.mat").is_some());
    assert!(!app.move_asset_to_folder("Assets/New Folder", "Assets/New Folder"));
    // Cut and copy go through the clipboard; pasting moves or copies (fresh GUIDs).
    app.copy_assets_to_clipboard(&["Assets/New Folder/Brick.mat".into()], true);
    assert!(app.clipboard_has_assets());
    assert_eq!(app.cut_asset, "Assets/New Folder/Brick.mat");
    assert!(app.paste_assets_into("Assets"));
    assert!(app.db().find_by_path("Assets/Brick.mat").is_some());
    assert!(app.db().find_by_path("Assets/New Folder/Brick.mat").is_none());
    assert_eq!(app.selected_asset, "Assets/Brick.mat");
    assert!(app.cut_asset.is_empty(), "the cut is consumed");
    // The cut turned into a copy: pasting again duplicates.
    assert!(app.paste_assets_into("Assets"));
    assert!(app.db().find_by_path("Assets/Brick 1.mat").is_some());
    // A copy keeps the source and takes " 1" on conflicts.
    app.copy_assets_to_clipboard(&["Assets/Brick.mat".into()], false);
    assert!(app.paste_assets_into("Assets/New Folder"));
    assert!(app.db().find_by_path("Assets/New Folder/Brick.mat").is_some());
    assert!(app.db().find_by_path("Assets/Brick.mat").is_some());
    // The commands branch by context: with an asset selected they work on assets.
    app.selected_asset = "Assets/Brick.mat".into();
    assert!(app.run_command("Edit/Copy"));
    assert!(gui::clipboard_text().contains("zengine.assets"));
    assert!(app.run_command("Edit/Paste"));
    assert!(app.db().find_by_path("Assets/Brick 2.mat").is_some());
    // Opening a folder enters it; the breadcrumb follows.
    app.open_asset("Assets/New Folder");
    assert_eq!(app.current_folder, "Assets/New Folder");
    frames(&mut app, 2);
    let crumbs: Vec<String> = root.query("", "proj-crumb", "").iter().map(|b| b.text()).collect();
    assert_eq!(crumbs, vec!["Assets".to_string(), "New Folder".to_string()]);
    let tiles = root.query("", "proj-tile", "");
    assert_eq!(tiles.len(), 1);

    // Rename in place through the field.
    app.renaming_asset = "Assets/New Folder/Brick.mat".into();
    frames(&mut app, 2);
    let host = app.uitk_windows.get("Project").and_then(|w| w.host()).unwrap();
    let field = host.panel().overlay().q_as::<TextField>("", "proj-rename").expect("rename field");
    assert_eq!(field.value(), "Brick");
    field.set_value("Stone", false);
    let commit = field.input().kind().on_commit.borrow().clone().unwrap();
    commit();
    frames(&mut app, 2);
    assert!(app.db().find_by_path("Assets/New Folder/Stone.mat").is_some());

    // Context menu: Duplicate, Delete (asks first).
    let rec = app.db().find_by_path("Assets/New Folder/Stone.mat").cloned().unwrap();
    app.choose_menu_item(
        &mut |a: &mut EditorApp| {
            let mut del = String::new();
            a.draw_asset_context_items(&rec, &mut del);
            if !del.is_empty() {
                a.request_delete_asset(&del);
            }
        },
        "Delete",
    );
    assert_eq!(app.dialog, Dialog::DeleteAsset);
    assert_eq!(app.dialog_text, "Assets/New Folder/Stone.mat");
    app.shutdown();
}

#[test]
fn project_context_menus_share_the_plus_create_entries() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = open_app(dir.path());
    frames(&mut app, 2);

    let noop = || std::rc::Rc::new(|_: &[i32]| {});
    let plus = zengine_editor::menu::record(&mut || app.draw_project_plus_create_items(), noop());
    let background = zengine_editor::menu::record(&mut || app.draw_project_background_items(), noop());
    assert!(app.run_test_command("project-create:Folder"));
    app.renaming_asset.clear();
    let rec = app.db().find_by_path("Assets/New Folder").cloned().unwrap();
    let mut delete_request = String::new();
    let folder = zengine_editor::menu::record(
        &mut || {
            delete_request.clear();
            app.draw_asset_context_items(&rec, &mut delete_request);
        },
        noop(),
    );
    for path in [
        "Folder",
        "C# Script",
        "Material",
        "Render Texture",
        "Shader/Lit Shader",
        "Visual Effects/Visual Effect Graph",
        "Input Actions",
        "UI Toolkit/UI Document",
        "2D/Rule Tile",
        "Audio Mixer",
        "Animation Clip",
        "Animator Controller",
        "Scene",
    ] {
        assert!(zengine_editor::menu::find_item(&plus, path).is_some(), "+ Create lacks {path}");
        assert!(
            zengine_editor::menu::find_item(&background, &format!("Create/{path}")).is_some(),
            "the context menu lacks Create/{path}"
        );
        assert!(
            zengine_editor::menu::find_item(&folder, &format!("Create/{path}")).is_some(),
            "a folder's context menu lacks Create/{path}"
        );
    }
    // The import action of the context menu moved into "+ Create".
    assert!(zengine_editor::menu::find_item(&plus, "Import New Asset...").is_some());
    assert!(zengine_editor::menu::find_item(&background, "Import New Asset...").is_some());

    // The empty area creates in the open folder; a folder's menu creates inside the folder.
    app.choose_menu_item(&mut |a: &mut EditorApp| a.draw_project_background_items(), "Create/Material");
    assert_eq!(app.selected_asset, "Assets/New Material.mat");
    app.choose_menu_item(
        &mut |a: &mut EditorApp| {
            let mut del = String::new();
            a.draw_asset_context_items(&rec, &mut del);
        },
        "Create/Animation Clip",
    );
    assert!(app.db().find_by_path("Assets/New Folder/New Animation.anim").is_some());
    assert_eq!(app.current_folder, "Assets");
    app.shutdown();
}

#[test]
fn project_tree_copies_cuts_and_pastes_folders() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = open_app(dir.path());
    frames(&mut app, 2);
    // Two folders in Assets.
    assert!(app.run_test_command("project-create:Folder"));
    app.renaming_asset.clear();
    assert!(app.rename_asset("Assets/New Folder", "Source"));
    assert!(app.run_test_command("project-create:Folder"));
    app.renaming_asset.clear();
    assert!(app.rename_asset("Assets/New Folder", "Dest"));
    frames(&mut app, 2);

    let root = panel_root(&app, "Project");
    let row = |p: &str| -> Element {
        root.query("", "proj-folder", "")
            .into_iter()
            .find(|r| r.user_value("path").and_then(|v| v.as_str().map(str::to_string)).as_deref() == Some(p))
            .unwrap_or_else(|| panic!("tree row {p}"))
    };
    let press = |e: Element, ty: EventType| {
        let mut ev = Event::new(ty);
        ev.button = if ty == EventType::ContextClick { 1 } else { 0 };
        e.send_event(&mut ev);
    };

    // A click on a folder row selects the folder as an asset and opens it in the content area.
    press(row("Assets/Source"), EventType::PointerDown);
    frames(&mut app, 1);
    assert_eq!(app.selected_asset, "Assets/Source");
    assert_eq!(app.current_folder, "Assets/Source");
    // The Edit commands work on it: the cut is marked and its row is dimmed.
    assert!(app.run_command("Edit/Cut"));
    assert_eq!(app.cut_asset, "Assets/Source");
    frames(&mut app, 1);
    let dimmed: Vec<String> = root
        .query("", "proj-folder--cut", "")
        .iter()
        .map(|r| r.user_value("path").and_then(|v| v.as_str().map(str::to_string)).unwrap_or_default())
        .collect();
    assert_eq!(dimmed, vec!["Assets/Source".to_string()]);
    // Pasting into another folder of the tree moves it.
    press(row("Assets/Dest"), EventType::PointerDown);
    frames(&mut app, 1);
    assert_eq!(app.current_folder, "Assets/Dest");
    assert!(app.run_command("Edit/Paste"));
    assert!(app.db().find_by_path("Assets/Dest/Source").is_some());
    assert!(app.db().find_by_path("Assets/Source").is_none());
    // Copy and paste from the tree duplicates as well (the tree is rebuilt after the move).
    frames(&mut app, 2);
    press(row("Assets/Dest/Source"), EventType::PointerDown);
    frames(&mut app, 1);
    assert!(app.run_command("Edit/Copy"));
    press(row("Assets"), EventType::PointerDown);
    frames(&mut app, 1);
    assert!(app.run_command("Edit/Paste"));
    assert!(app.db().find_by_path("Assets/Source").is_some());
    assert!(app.db().find_by_path("Assets/Dest/Source").is_some(), "a copy keeps the source");
    // Rename in place works on a tree row too (a folder opened in the content area has no tile of its own).
    app.renaming_asset = "Assets/Dest".into();
    frames(&mut app, 2);
    let host = app.uitk_windows.get("Project").and_then(|w| w.host()).unwrap();
    assert!(host.panel().overlay().q_as::<TextField>("", "proj-rename").is_some(), "the row edits its name");
    app.renaming_asset.clear();
    frames(&mut app, 1);
    // The right button opens the asset menu on the row.
    frames(&mut app, 2);
    press(row("Assets/Dest"), EventType::ContextClick);
    frames(&mut app, 1);
    let overlay = app.menu_popup_host().panel().overlay();
    assert!(
        overlay.children().into_iter().any(|c| c.has_class("unity-menu-layer")),
        "the folder's context menu is open"
    );
    // The project roots are database roots: not deleted, renamed or cut.
    app.request_delete_asset("Assets");
    assert!(app.dialog_text.is_empty());
    assert!(!app.rename_asset("Assets", "Other"));
    app.copy_assets_to_clipboard(&["Assets".into()], true);
    assert!(app.cut_asset.is_empty());
    app.shutdown();
}

#[test]
fn console_filters_collapses_and_shows_details() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = open_app(dir.path());
    app.run_test_command("focus:Console");
    frames(&mut app, 2);
    log::clear();
    log::info("hello world");
    log::warn("careful");
    log::info("hello world");
    log::error("NullReferenceException\n  at Player.Update () (at Assets/Player.cs:42)");
    frames(&mut app, 2);
    let rows = app.workspace.console_uitk.rows();
    assert_eq!(rows.len(), 4);
    let root = panel_root(&app, "Console");
    assert_eq!(root.q_as::<Toggle>("f-info", "").unwrap().text_element().text(), "2");
    assert_eq!(root.q_as::<Toggle>("f-error", "").unwrap().text_element().text(), "1");

    // Collapse groups identical messages.
    app.prefs.console_collapse = true;
    frames(&mut app, 1);
    let rows = app.workspace.console_uitk.rows();
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[0].count, 2);
    app.prefs.console_collapse = false;
    // Level filters and search.
    app.workspace.console_uitk.show_info = false;
    frames(&mut app, 1);
    assert_eq!(app.workspace.console_uitk.rows().len(), 2);
    app.workspace.console_uitk.show_info = true;
    app.workspace.console_uitk.search = "CAREFUL".into();
    frames(&mut app, 1);
    assert_eq!(app.workspace.console_uitk.rows().len(), 1);
    assert_eq!(app.workspace.console_uitk.row_message(0).as_deref(), Some("careful"));
    app.workspace.console_uitk.search.clear();
    frames(&mut app, 1);

    // The detail pane shows the selected message; script locations are links.
    app.workspace.console_uitk.selected_log = 3;
    frames(&mut app, 1);
    let lines = app.workspace.console_uitk.detail_lines();
    assert_eq!(lines.len(), 2, "{lines:?}");
    let root = panel_root(&app, "Console");
    let links = root.query("", "con-line--link", "");
    assert_eq!(links.len(), 1);
    assert_eq!(links[0].tooltip(), "Open Assets/Player.cs:42");
    // New messages are appended without refiltering.
    log::info("more");
    frames(&mut app, 1);
    assert_eq!(app.workspace.console_uitk.rows().len(), 5);
    app.shutdown();
}

#[test]
fn asset_inspectors_and_shader_assets() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = open_app(dir.path());
    frames(&mut app, 1);
    // create-shader:<kind>: templates with the asset's name.
    assert!(app.run_test_command("create-shader:0"));
    assert_eq!(app.selected_asset, "Assets/NewUnlitShader.shader");
    let text = std::fs::read_to_string(app.project_root.join("Assets/NewUnlitShader.shader")).unwrap();
    assert!(text.starts_with("Shader \"Custom/NewUnlitShader\""));
    assert!(app.run_test_command("create-shader:2"));
    assert_eq!(app.selected_asset, "Assets/NewComputeShader.compute");
    assert!(
        std::fs::read_to_string(app.project_root.join("Assets/NewComputeShader.compute"))
            .unwrap()
            .contains("#pragma kernel CSMain")
    );

    // The shader asset inspector: render states and properties.
    app.selected_asset = "Assets/NewUnlitShader.shader".into();
    frames(&mut app, 2);
    let root = panel_root(&app, "Asset Inspector");
    assert!(has_text(root, "Custom/NewUnlitShader"));
    assert!(has_text(root, "Cull Back, ZWrite On"));
    assert!(has_text(root, "_MainTex"));
    assert!(has_text(root, "Keyword sets (2 variants"));

    // A material using the custom shader shows its properties.
    let mat = app.db().create_material_asset("Assets", "Custom");
    assert!(app.run_test_command(&format!("material-shader:{mat}|Assets/NewUnlitShader.shader")));
    app.selected_asset = mat.clone();
    frames(&mut app, 2);
    let root = panel_root(&app, "Asset Inspector");
    assert!(has_text(root, "Tiling / Offset"), "{:?}", labels(root));
    assert!(has_text(root, "FOG_ON"));

    // A standard material.
    let std_mat = app.db().create_material_asset("Assets", "Plain");
    app.selected_asset = std_mat;
    frames(&mut app, 2);
    let root = panel_root(&app, "Asset Inspector");
    assert!(has_text(root, "Roughness") && has_text(root, "Blend Mode"));

    // Input Actions: the default asset and its inspector.
    let ia = app.create_input_actions_asset("Assets");
    let doc: Json = serde_json::from_str(&std::fs::read_to_string(app.project_root.join(&ia)).unwrap()).unwrap();
    assert_eq!(doc["name"], "PlayerControls");
    assert_eq!(
        doc["maps"][0]["bindings"][0],
        serde_json::json!({"action": "Move", "path": "2DVector", "isComposite": true})
    );
    assert_eq!(doc["maps"][0]["bindings"].as_array().unwrap().len(), 12);
    let keys: Vec<&String> = doc.as_object().unwrap().keys().collect();
    assert_eq!(keys, ["name", "maps", "controlSchemes"]);
    app.selected_asset = ia.clone();
    frames(&mut app, 2);
    let root = panel_root(&app, "Asset Inspector");
    assert!(has_text(root, "Action: Move"), "{:?}", labels(root));
    assert!(has_text(root, "2DVector (composite)"));

    // Audio mixer.
    let mixer = zengine_audio::create_mixer_asset(&mut app.db(), "Assets", "Mix");
    app.selected_asset = mixer;
    frames(&mut app, 2);
    let root = panel_root(&app, "Asset Inspector");
    assert!(has_text(root, "Not the project's mixer.") && has_text(root, "Exposed Parameters"));

    // Assembly definition.
    write(&app, "Assets/Game/Game.asmdef", "{\n    \"name\": \"Game\"\n}\n");
    app.db().refresh();
    app.selected_asset = "Assets/Game/Game.asmdef".into();
    frames(&mut app, 2);
    let root = panel_root(&app, "Asset Inspector");
    assert!(has_text(root, "Assembly References"));
    assert_eq!(app.workspace.panels.asmdef_doc["name"], "Game");

    // Asset picker entries and names.
    let entries = asset_picker_entries(&mut app.db(), "Material");
    assert!(entries.iter().any(|(l, r)| l == "Default (builtin)" && r == "builtin:Default"));
    assert!(entries.iter().any(|(l, _)| l == "Plain"));
    assert_eq!(app.asset_display_name("builtin:Cube"), "Cube (builtin)");
    assert_eq!(app.asset_display_name(""), "None");
    let mref = app.db().ref_from_path(&mat);
    assert_eq!(app.asset_display_name(&mref), "Custom");
    let r = app.db().find_by_path(&mat).map(|r| r.asset_type);
    assert_eq!(r, Some(AssetType::Material));
    app.shutdown();
}
