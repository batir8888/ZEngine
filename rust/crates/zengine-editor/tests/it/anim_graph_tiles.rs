//! Animation, Timeline, Shader Graph and Tile Palette windows (group C), driven headless: the dope sheet / curve
//! editing state, preview and recording, the Animator controller panels, timeline documents and their panels,
//! shader graph editing / undo / saving, tile painting, palettes, slicing and the tile inspector.

use std::path::Path;

use serde_json::json;
use zengine_anim::{AnimationBinding, AnimationClip, KeyMode};
use zengine_core::Json;
use zengine_editor::app::{Args, EditorApp};
use zengine_editor::gui;
use zengine_editor::panels::animation_editor::fmt_g;
use zengine_editor::panels::tile_palette_window::{compose_flags, orient_offset};
use zengine_editor::panels::timeline_window::{binding_component, snap_time, timeline_doc_duration, track_color};
use zengine_math::{Ray, Vec2, Vec3};
use zengine_scene::components::{PlayableDirector, TILE_FLIP_X, Tilemap};
use zengine_ui::uitk::{Button, Element, Event, EventType};

const SIZE: Vec2 = Vec2 { x: 1600.0, y: 900.0 };

fn open_app(dir: &Path) -> EditorApp {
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

fn cmd(app: &mut EditorApp, c: &str) {
    assert!(app.run_test_command(c), "command {c}");
}

fn window_root(app: &EditorApp, name: &str) -> Element {
    app.toolkit_host(name).unwrap_or_else(|| panic!("toolkit window {name}")).root()
}

fn labels(root: Element) -> Vec<String> {
    root.query("", "", "Label").into_iter().map(|l| l.text()).collect()
}

fn has_button(root: Element, text: &str) -> bool {
    root.query("", "", "Button").into_iter().any(|b| b.downcast::<Button>().is_some() && b.text() == text)
}

fn find(app: &EditorApp, name: &str) -> zengine_core::ObjectId {
    app.scene().find_by_name(name).unwrap_or_else(|| panic!("object {name}"))
}

fn read_json(app: &EditorApp, path: &str) -> Json {
    let file = app.db().absolute_path(path);
    serde_json::from_str(&std::fs::read_to_string(file).unwrap()).unwrap()
}

fn write_file(app: &mut EditorApp, path: &str, text: &str) {
    let file = app.db().absolute_path(path);
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(file, text).unwrap();
    app.db().refresh();
}

// ------------------------------------------------------------------ helpers

#[test]
fn helpers_match_the_cpp_formulas() {
    // Brush orientation: flips first, then quarter turns counter-clockwise.
    assert_eq!(orient_offset(1, 0, 0), (1, 0));
    assert_eq!(orient_offset(1, 0, 1), (0, 1));
    assert_eq!(orient_offset(1, 0, 2), (-1, 0));
    assert_eq!(orient_offset(1, 2, TILE_FLIP_X), (-1, 2));
    assert_eq!(compose_flags(3, 1), 0);
    assert_eq!(compose_flags(TILE_FLIP_X | 1, TILE_FLIP_X | 1), 2);
    // printf %g.
    assert_eq!(fmt_g(0.25, 2), "0.25");
    assert_eq!(fmt_g(1.0, 2), "1");
    assert_eq!(fmt_g(10.0, 2), "10");
    assert_eq!(fmt_g(0.0001, 2), "0.0001");
    assert_eq!(fmt_g(123.0, 2), "1.2e+02");
    assert_eq!(fmt_g(1.23456, 3), "1.23");
    // Timeline helpers.
    assert_eq!(snap_time(0.51, 10.0, true), 0.5);
    assert_eq!(snap_time(-1.0, 10.0, false), 0.0);
    assert_eq!(track_color("Audio", &json!([])), gui::rgba(220, 150, 50, 255));
    let custom = json!([{"name": "Light", "color": [1.0, 0.0, 0.5], "binding": "Light"}]);
    assert_eq!(track_color("Light", &custom), gui::rgba(255, 0, 127, 255));
    assert_eq!(binding_component("Light", &custom), "Light");
    assert_eq!(binding_component("Animation", &custom), "Animator");
    let doc = json!({"tracks": [{"clips": [{"start": 1.0, "duration": 2.5}], "markers": [{"time": 4.0}]}]});
    assert_eq!(timeline_doc_duration(&doc), 4.0);
    assert_eq!(timeline_doc_duration(&json!({"duration": 9.0, "tracks": []})), 9.0);
}

// ------------------------------------------------------------------ tiles

#[test]
fn tiles_paint_box_erase_flood_palettes_and_inspector() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = open_app(dir.path());
    frames(&mut app, 2);
    cmd(&mut app, "create-tilemap:0");
    let map = find(&app, "Tilemap");
    let grid = find(&app, "Grid");
    assert_eq!(app.scene().transform(map).parent(), Some(grid));
    let tm = app.graphs.tile_palette_window.target;
    assert!(app.scene().get_as::<Tilemap>(tm).is_some());
    assert!(app.show.tile_palette);
    assert_eq!(app.graphs.tile_palette_window.tool, 1);

    // A tile asset and a palette.
    let t = zengine_tilemap::TileAsset::default();
    let tile = app.create_tile_asset("Assets", "Grass", &t);
    assert_eq!(tile, "Assets/Grass.tile");
    cmd(&mut app, "create-palette:Assets|Ground");
    assert_eq!(app.db().path_from_ref(&app.graphs.tile_palette_window.palette), "Assets/Ground.palette");
    let pal = read_json(&app, "Assets/Ground.palette");
    assert_eq!(pal["format"], "zengine.palette");

    // Painting.
    cmd(&mut app, "tile-brush:Assets/Grass.tile");
    assert_eq!(app.selected_asset, "Assets/Grass.tile");
    cmd(&mut app, "tile-paint:0 0");
    cmd(&mut app, "tile-box:2 2 4 3");
    let grass = app.db().ref_from_path("Assets/Grass.tile");
    {
        let scene = app.scene();
        let m = scene.get_as::<Tilemap>(tm).unwrap();
        assert_eq!(m.tile(0, 0), grass);
        assert_eq!(m.cell_count(), 1 + 3 * 2);
    }
    cmd(&mut app, "tile-erase:3 2");
    assert_eq!(app.scene().get_as::<Tilemap>(tm).unwrap().cell_count(), 6);
    // Flood fill stays inside the painted border.
    cmd(&mut app, "tile-tool:0");
    assert_eq!(app.graphs.tile_palette_window.tool, 0);
    cmd(&mut app, "tile-flags:5");
    assert_eq!(app.graphs.tile_palette_window.flags, 5);
    cmd(&mut app, "tile-paint:10 10");
    let m = app.scene().get_as::<Tilemap>(tm).unwrap().cell(10, 10).map(|c| c.flags);
    assert_eq!(m, Some(5));
    frames(&mut app, 3);
    assert!(app.engine.scene_dirty());

    // Slicing a sprite sheet into the palette.
    let png = app.db().absolute_path("Assets/Sheet.png");
    assert!(zengine_assets::save_png(&png, 64, 32, &vec![255u8; 64 * 32 * 4]));
    app.db().refresh();
    let pal_ref = app.graphs.tile_palette_window.palette.clone();
    assert_eq!(app.slice_sheet_into_palette(&pal_ref, "Assets/Sheet.png", 2, 1), 2);
    let pal = read_json(&app, "Assets/Ground.palette");
    assert_eq!(pal["cells"].as_array().unwrap().len(), 2);
    let tile1 = read_json(&app, "Assets/Sheet_1.tile");
    assert_eq!(tile1["frames"], json!([1]));
    // A brush from a block of the palette.
    cmd(&mut app, "tile-brush:palette 0 0 1 0");
    assert_eq!(app.graphs.tile_palette_window.brush.len(), 2);
    assert!(app.graphs.tile_palette_window.brush_from_palette);

    // The window: header (tools, tilemap, palette), canvas and status.
    frames(&mut app, 3);
    let header = window_root(&app, "Tile Palette Header");
    for t in ["Select", "Brush", "Box", "Fill", "Erase", "Pick"] {
        assert!(has_button(header, t), "tool {t}");
    }
    let status = window_root(&app, "Tile Palette Status");
    assert!(labels(status).iter().any(|l| l.starts_with("Sheet_0 +1")), "{:?}", labels(status));
    assert!(app.graphs.tile_palette_window.canvas.shape_count() > 0);

    // The slice dialog.
    cmd(&mut app, "slice-dialog:Assets/Sheet.png");
    frames(&mut app, 2);
    assert!(app.toolkit_host("Modal Slice Sprite Sheet").is_some());
    app.graphs.tile_palette_window.slice.open = false;

    // Tile edits through the library (and the inspector of the tile asset).
    cmd(&mut app, "tile-edit:Assets/Grass.tile|{\"kind\": \"rule\"}");
    assert_eq!(read_json(&app, "Assets/Grass.tile")["kind"], "rule");
    cmd(&mut app, "select-asset:Assets/Grass.tile");
    frames(&mut app, 3);

    // Painting in the Scene view with the brush tool: a ray down the tilemap's z axis.
    cmd(&mut app, "tile-brush:Assets/Grass.tile");
    cmd(&mut app, "tile-tool:1");
    gui::add_mouse_button_event(0, true);
    frames(&mut app, 1);
    app.scene_hovered = true;
    let ray = Ray { origin: Vec3::new(7.5, 7.5, -10.0), dir: Vec3::new(0.0, 0.0, 1.0) };
    assert!(app.tilemap_scene_tool(&ray));
    // The cell under the ray (the next frames follow the real mouse in the Scene view).
    assert_eq!((app.graphs.tile_palette_window.hover_x, app.graphs.tile_palette_window.hover_y), (7, 7));
    gui::add_mouse_button_event(0, false);
    frames(&mut app, 1);
    assert_eq!(app.scene().get_as::<Tilemap>(tm).unwrap().tile(7, 7), grass);
}

// ------------------------------------------------------------------ timeline

#[test]
fn timeline_documents_tracks_and_panels() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = open_app(dir.path());
    frames(&mut app, 2);
    let go = app.create_object("Director", None);
    app.select(go);
    cmd(&mut app, "timeline");
    frames(&mut app, 2);
    // No director: the empty state offers to create one.
    let start = window_root(&app, "Timeline Start");
    assert!(has_button(start, "Create Director and Timeline for 'Director'"));
    // The asset (as the button does).
    let path = "Assets/Director Timeline.timeline";
    write_file(
        &mut app,
        path,
        "{\n  \"format\": \"zengine.timeline\",\n  \"version\": 1,\n  \"frameRate\": 60,\n  \"tracks\": []\n}\n",
    );
    let r = app.db().ref_from_path(path);
    {
        let mut scene = app.scene_mut();
        let c = scene.add_component(go, "PlayableDirector").unwrap();
        scene.get_as_mut::<PlayableDirector>(c).unwrap().timeline = r.clone();
    }
    frames(&mut app, 3);
    assert_eq!(app.graphs.timeline_window.director_object, go);
    assert_eq!(app.graphs.timeline_window.asset_ref, r);
    assert!(app.graphs.timeline_window.doc.is_object());
    let toolbar = window_root(&app, "Timeline Toolbar");
    assert!(has_button(toolbar, "+ Track"));
    assert!(labels(toolbar).iter().any(|l| l == &format!("{path}  ->  Director")), "{:?}", labels(toolbar));

    // A track with a clip and a marker track; saved with the C++ layout.
    let id = app.timeline_next_track_id();
    assert_eq!(id, 1);
    let tracks = app.graphs.timeline_window.doc["tracks"].as_array_mut().unwrap();
    tracks.push(json!({"id": 1, "type": "Activation", "name": "Activation Track", "clips": [
        {"start": 0.5, "duration": 2.0, "name": "Active", "data": {}}], "markers": []}));
    tracks.push(json!({"id": 2, "type": "Signal", "name": "Signal Track", "clips": [], "markers": [
        {"time": 3.0, "name": "Boom", "method": ""}]}));
    app.timeline_save();
    let text = std::fs::read_to_string(app.db().absolute_path(path)).unwrap();
    assert!(text.starts_with(
        "{\n  \"format\": \"zengine.timeline\",\n  \"version\": 1,\n  \"frameRate\": 60,\n  \"tracks\": [\n"
    ));
    assert!(text.ends_with("}\n"));
    assert_eq!(app.timeline_duration(), 3.0);
    frames(&mut app, 3);
    let tracks_ui = window_root(&app, "Timeline Tracks");
    assert!(labels(tracks_ui).iter().any(|l| l == "Signal"));

    // Selecting a clip shows its inspector; edits are saved when the edit ends.
    cmd(&mut app, "timeline-select:0 0");
    frames(&mut app, 3);
    let insp = window_root(&app, "Timeline Inspector");
    assert!(has_button(insp, "Delete Clip"));
    if let Some(c) = app.timeline_item(0, "clips", 0) {
        c["duration"] = json!(4.0);
    }
    app.graphs.timeline_window.edited = true;
    frames(&mut app, 2);
    assert_eq!(read_json(&app, path)["tracks"][0]["clips"][0]["duration"], 4.0);
    // Markers and the activation track settings.
    app.graphs.timeline_window.sel_track = 1;
    app.graphs.timeline_window.sel_clip = -1;
    app.graphs.timeline_window.sel_marker = 0;
    frames(&mut app, 3);
    assert!(has_button(window_root(&app, "Timeline Inspector"), "Delete Marker"));
    cmd(&mut app, "timeline-select:0 -1");
    frames(&mut app, 3);
    assert!(labels(window_root(&app, "Timeline Inspector")).iter().any(|l| l == "Post-playback state"));
    // Scrubbing and stopping without scripts: nothing is previewed.
    cmd(&mut app, "timeline-time:1.5");
    assert_eq!(app.graphs.timeline_window.time, 1.5);
    cmd(&mut app, "timeline-stop");
    assert!(!app.graphs.timeline_window.preview);
    assert!(app.graphs.timeline_window.lanes.shape_count() > 0);
}

// ------------------------------------------------------------------ shader graph

#[test]
fn shader_graph_double_click_removes_a_port_in_one_undo_step() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = open_app(dir.path());
    frames(&mut app, 2);
    cmd(&mut app, "create-graph:lit");
    let path = app.selected_asset.clone();
    app.open_shader_graph(&path);
    app.create_graph_node("Custom Function");
    frames(&mut app, 3);

    let id = app.graphs.shader_graph_window.selected;
    let before = app.graphs.shader_graph_window.undo.len();
    let inputs = |a: &EditorApp| a.graphs.shader_graph_window.graph.find(id).unwrap().params["inputs"].clone();
    let original = inputs(&app);
    assert_eq!(original.as_array().unwrap().len(), 1);
    let remove = window_root(&app, "Shader Graph Inspector")
        .query("", "", "Button")
        .into_iter()
        .find(|b| b.text() == "x")
        .expect("remove input");
    // Both callbacks see the same inspector before the next frame rebuilds it.
    for _ in 0..2 {
        let mut event = Event::new(EventType::Click);
        event.target = Some(remove);
        remove.send_event(&mut event);
    }
    frames(&mut app, 2);
    assert_eq!(inputs(&app), json!([]));
    assert_eq!(app.graphs.shader_graph_window.undo.len(), before + 1);
    app.graphs.shader_graph_window.want_undo = true;
    frames(&mut app, 1);
    assert_eq!(inputs(&app), original);
}

#[test]
fn shader_graph_create_edit_undo_and_save() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = open_app(dir.path());
    frames(&mut app, 2);
    cmd(&mut app, "create-graph:lit");
    let path = app.selected_asset.clone();
    assert_eq!(path, "Assets/NewShaderGraph.shadergraph");
    let j = read_json(&app, &path);
    assert_eq!(j["format"], "zengine.shadergraph");
    assert_eq!(j["properties"][0]["name"], "_BaseColor");
    assert_eq!(j["edges"], json!([[2, 0, 1, 0]]));
    cmd(&mut app, &format!("open-graph:{path}"));
    assert!(app.shader_graph_open());
    frames(&mut app, 3);
    let bb = window_root(&app, "Shader Graph Blackboard");
    assert!(labels(bb).iter().any(|l| l == "Properties"));
    assert!(app.toolkit_host("Shader Graph Toolbar").is_some());
    assert!(app.graphs.shader_graph_window.canvas.shape_count() > 0);

    // Nodes and links, one undo step each.
    cmd(&mut app, "graph-add:Multiply|300 100");
    let mul = app.graphs.shader_graph_window.selected;
    assert!(mul >= 0);
    cmd(&mut app, &format!("graph-connect:2 0 {mul} 0"));
    assert!(app.graphs.shader_graph_window.graph.input_edge(mul, 0).is_some());
    assert!(app.graphs.shader_graph_window.dirty);
    frames(&mut app, 3);
    let insp = window_root(&app, "Shader Graph Inspector");
    assert!(labels(insp).iter().any(|l| l == "Multiply"), "{:?}", labels(insp));
    assert!(has_button(insp, "Preview this node"));
    // Undo removes the link, redo puts it back.
    app.graphs.shader_graph_window.want_undo = true;
    frames(&mut app, 1);
    assert!(app.graphs.shader_graph_window.graph.input_edge(mul, 0).is_none());
    app.graphs.shader_graph_window.want_redo = true;
    frames(&mut app, 1);
    assert!(app.graphs.shader_graph_window.graph.input_edge(mul, 0).is_some());
    cmd(&mut app, &format!("graph-preview:{mul}"));
    assert_eq!(app.graphs.shader_graph_window.preview_node, mul);
    cmd(&mut app, "graph-save");
    assert!(!app.graphs.shader_graph_window.dirty);
    let text = std::fs::read_to_string(app.db().absolute_path(&path)).unwrap();
    assert!(text.ends_with("}\n"));
    let j: Json = serde_json::from_str(&text).unwrap();
    assert_eq!(j["nodes"].as_array().unwrap().len(), 3);
    assert_eq!(j["edges"].as_array().unwrap().len(), 2);
    assert!(j.get("groups").is_none());

    // Groups: the inspector edits the selected one; one undo step.
    cmd(&mut app, &format!("graph-group:2 {mul}"));
    let gid = app.graphs.shader_graph_window.selected_group;
    assert_eq!(app.graphs.shader_graph_window.graph.group(gid).map(|g| g.nodes.clone()), Some(vec![2, mul]));
    frames(&mut app, 3);
    let insp = window_root(&app, "Shader Graph Inspector");
    assert!(has_button(insp, "Ungroup"), "{:?}", labels(insp));
    app.graphs.shader_graph_window.want_undo = true;
    frames(&mut app, 1);
    assert!(app.graphs.shader_graph_window.graph.groups.is_empty());
    app.graphs.shader_graph_window.want_redo = true;
    frames(&mut app, 1);
    assert_eq!(app.graphs.shader_graph_window.graph.groups.len(), 1);
    // Zoom and framing: the canvas draws at any zoom; framing fits the nodes.
    cmd(&mut app, "graph-zoom:0.5");
    frames(&mut app, 2);
    assert!(app.graphs.shader_graph_window.canvas.shape_count() > 0);
    assert_eq!(app.graphs.shader_graph_window.zoom, 0.5);
    cmd(&mut app, "graph-frame");
    let z = app.graphs.shader_graph_window.zoom;
    assert!((0.25..=1.0).contains(&z) && z != 0.5, "{z}");
    // Deleting a node takes it out of its group.
    cmd(&mut app, &format!("graph-select:{mul}"));
    assert_eq!(app.graphs.shader_graph_window.selection, [mul]);
    cmd(&mut app, "graph-save");
    let j = read_json(&app, &path);
    assert_eq!(j["groups"][0]["nodes"], json!([2, mul]));
    app.graphs.shader_graph_window.graph.remove_node(mul);
    assert_eq!(app.graphs.shader_graph_window.graph.groups[0].nodes, [2]);

    // Sub graphs.
    let sub = app.create_shader_graph_asset("Assets", true, "Lit");
    assert_eq!(sub, "Assets/NewSubGraph.shadersubgraph");
    assert_eq!(read_json(&app, &sub)["format"], "zengine.shadersubgraph");
    // The generated code window.
    app.graphs.shader_graph_window.show_code = true;
    frames(&mut app, 2);
    assert!(app.toolkit_host("Generated Shader Code").is_some());
}

// ------------------------------------------------------------------ visual effect graph

#[test]
fn vfx_graph_create_edit_undo_save_and_play() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = open_app(dir.path());
    frames(&mut app, 2);
    cmd(&mut app, "create-vfx");
    let path = app.selected_asset.clone();
    assert_eq!(path, "Assets/NewVisualEffect.vfx");
    assert_eq!(read_json(&app, &path)["format"], "zengine.vfx");
    cmd(&mut app, &format!("open-vfx:{path}"));
    assert!(app.vfx_graph_open());
    frames(&mut app, 3);
    let root = window_root(&app, "Visual Effect Graph");
    let l = labels(root);
    for want in ["Properties", "Spawn", "Initialize", "Update", "Output", "Gravity", "Color over Life"] {
        assert!(l.iter().any(|x| x == want), "{want} missing: {l:?}");
    }
    // A block and a property, one undo step each; the block shows after a rebuild.
    cmd(&mut app, "vfx-add:Update|Turbulence");
    cmd(&mut app, "vfx-property:Tint|Color");
    frames(&mut app, 2);
    assert!(labels(window_root(&app, "Visual Effect Graph")).iter().any(|x| x == "Turbulence"));
    assert!(app.graphs.vfx_graph_window.dirty);
    cmd(&mut app, "vfx-undo");
    assert!(app.graphs.vfx_graph_window.asset.properties.is_empty());
    assert!(app.graphs.vfx_graph_window.asset.update.iter().any(|b| b.block_type == "Turbulence"));
    // An operator bound to a setting: Initialize block 0 (Set Lifetime) min = #0 Multiply.
    cmd(&mut app, "vfx-operator:Multiply");
    cmd(&mut app, "vfx-bind:Initialize|0|min|0");
    frames(&mut app, 2);
    assert_eq!(app.graphs.vfx_graph_window.asset.operators.len(), 1);
    assert_eq!(
        app.graphs.vfx_graph_window.asset.initialize[0].settings["min"],
        zengine_render::vfx::VfxValue::Operator(0)
    );
    cmd(&mut app, "vfx-save");
    assert!(!app.graphs.vfx_graph_window.dirty);
    let j = read_json(&app, &path);
    assert_eq!(j["operators"][0]["type"], "Multiply");
    assert_eq!(j["initialize"]["blocks"][0]["settings"]["min"]["operator"], 0);
    let update: Vec<String> =
        j["update"]["blocks"].as_array().unwrap().iter().map(|b| b["type"].as_str().unwrap().to_string()).collect();
    assert_eq!(update, ["Gravity", "Linear Drag", "Turbulence"]);
    // A VisualEffect in the scene plays in the editor (the frame updates effects without errors).
    let go = app.create_object("Sparks", None);
    let guid = app.db().ref_from_path(&path);
    let id = app.scene_mut().add_component(go, "VisualEffect").unwrap();
    app.scene_mut().get_as_mut::<zengine_scene::components::VisualEffect>(id).unwrap().visual_effect_asset = guid;
    frames(&mut app, 5);
    if let Some(r) = app.renderer.as_mut() {
        assert_eq!(r.shader_error(&path), "");
        assert!(r.effect_alive_count(id).is_some(), "the effect has its particle buffer");
    }
}

// ------------------------------------------------------------------ animation

fn write_clip(app: &mut EditorApp, path: &str) {
    let mut c = AnimationClip { name: "Move".into(), ..Default::default() };
    let mut b = AnimationBinding::new("", "Transform", "localPosition.x");
    b.curve.set_key(0.0, 0.0, KeyMode::Linear, 1e-4);
    b.curve.set_key(1.0, 10.0, KeyMode::Linear, 1e-4);
    c.bindings.push(b);
    c.recalculate_length();
    write_file(app, path, &zengine_editor::json_dump(&c.to_json(), 2));
}

#[test]
fn animation_preview_record_keys_and_events() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = open_app(dir.path());
    frames(&mut app, 2);
    let go = app.create_object("Mover", None);
    app.select(go);
    write_clip(&mut app, "Assets/Move.anim");
    cmd(&mut app, "open-clip:Assets/Move.anim");
    assert!(app.show.animation);
    frames(&mut app, 1);
    cmd(&mut app, "focus:Animation");
    frames(&mut app, 3);
    assert_eq!(app.graphs.animation_editor.root_id, go);
    let toolbar = window_root(&app, "Animation Toolbar");
    assert!(labels(toolbar).iter().any(|l| l == "Length 1.00s"));
    let props = window_root(&app, "Animation Properties");
    assert!(has_button(props, "+ Event"));
    assert!(has_button(props, "Add Property"));
    frames(&mut app, 1);
    assert!(labels(props).iter().any(|l| l == "Transform.localPosition.x"), "{:?}", labels(props));
    assert!(app.graphs.animation_editor.sheet.shape_count() > 0);

    // Preview poses the object; stopping restores it.
    cmd(&mut app, "anim-preview");
    cmd(&mut app, "anim-time:0.5");
    frames(&mut app, 1);
    let x = app.scene().transform(go).local_position.x;
    assert!((x - 5.0).abs() < 1e-3, "{x}");
    app.stop_animation_preview();
    assert_eq!(app.scene().transform(go).local_position.x, 0.0);

    // Recording: a change becomes a key at the posed time.
    cmd(&mut app, "anim-preview");
    cmd(&mut app, "anim-record");
    cmd(&mut app, "anim-time:0.25");
    frames(&mut app, 2);
    cmd(&mut app, "set-pos:Mover:2.5,3,0");
    frames(&mut app, 2);
    let clip = app.graphs.animation_editor.clip.clone().unwrap();
    let y = clip.find("", "Transform", "localPosition.y").expect("recorded binding");
    assert_eq!(clip.bindings[y].curve.keys.len(), 2);
    assert_eq!(clip.bindings[y].curve.keys[1].time, 0.25);
    assert_eq!(clip.bindings[y].curve.keys[1].value, 3.0);
    app.stop_animation_preview();
    // Saved once the edit ended.
    frames(&mut app, 2);
    let saved = read_json(&app, "Assets/Move.anim");
    assert!(saved.to_string().contains("localPosition.y"), "{saved}");

    // Key selection shows the key's fields (one per line); events.
    cmd(&mut app, "anim-select:0:1");
    frames(&mut app, 2);
    assert!(labels(window_root(&app, "Animation Properties")).iter().any(|l| l == "Key"));
    app.graphs.animation_editor.time = 0.5;
    let add = window_root(&app, "Animation Properties")
        .query("", "", "Button")
        .into_iter()
        .find(|b| b.text() == "+ Event")
        .unwrap();
    let mut ev = zengine_ui::uitk::Event::new(zengine_ui::uitk::EventType::Click);
    ev.target = Some(add);
    add.send_event(&mut ev);
    frames(&mut app, 3);
    let c = app.graphs.animation_editor.clip.as_ref().unwrap();
    assert_eq!(c.events.len(), 1);
    assert_eq!(c.events[0].function, "OnAnimationEvent");
    assert_eq!(app.graphs.animation_editor.sel_event, 0);
    assert!(has_button(window_root(&app, "Animation Properties"), "0.50s   OnAnimationEvent"));
    // The selected event's fields are labelled, one per line.
    let props = labels(window_root(&app, "Animation Properties"));
    for l in ["Time", "Function", "String", "Float", "Int"] {
        assert!(props.iter().any(|p| p == l), "{l}: {props:?}");
    }

    // Space plays and pauses the preview while the Animation window has the focus (a clicked button does not
    // keep it: Space must not click "+ Event" again).
    assert!(!app.graphs.animation_editor.playing);
    let root = window_root(&app, "Animation Properties");
    let b = root.world_bound();
    let over = app.to_screen(root, Vec2::new(b.x + 20.0, b.y + 40.0));
    gui::add_mouse_pos_event(over.x, over.y);
    frames(&mut app, 1);
    gui::add_key_event(gui::Key::Space, true);
    frames(&mut app, 1);
    gui::add_key_event(gui::Key::Space, false);
    frames(&mut app, 1);
    assert!(app.graphs.animation_editor.preview && app.graphs.animation_editor.playing);
    assert_eq!(app.graphs.animation_editor.clip.as_ref().unwrap().events.len(), 1);
    gui::add_key_event(gui::Key::Space, true);
    frames(&mut app, 1);
    gui::add_key_event(gui::Key::Space, false);
    frames(&mut app, 1);
    assert!(!app.graphs.animation_editor.playing);
}

#[test]
fn animator_controller_panels_and_graph() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = open_app(dir.path());
    frames(&mut app, 2);
    let go = app.create_object("Hero", None);
    app.select(go);
    let path = zengine_anim::create_controller_asset(&mut app.db(), "Assets", "Hero");
    cmd(&mut app, &format!("open-controller:{path}"));
    assert!(app.show.animator);
    // States, a transition and parameters (as the graph's menus and the panels make them).
    {
        let c = app.graphs.animation_editor.ctl.as_mut().unwrap();
        c.states.push(zengine_anim::AnimState { name: "Idle".into(), ..Default::default() });
        c.states.push(zengine_anim::AnimState {
            name: "Run".into(),
            position: Vec2::new(200.0, 0.0),
            ..Default::default()
        });
        c.default_state = "Idle".into();
        c.transitions.push(zengine_anim::AnimTransition {
            from: "Idle".into(),
            to: "Run".into(),
            ..Default::default()
        });
        c.params.push(zengine_anim::AnimParam { name: "Speed".into(), ..Default::default() });
        app.graphs.animation_editor.ctl_dirty = true;
    }
    frames(&mut app, 1);
    cmd(&mut app, "focus:Animator");
    frames(&mut app, 3);
    let params = window_root(&app, "Animator Parameters");
    assert!(labels(params).iter().any(|l| l == "Parameters"));
    assert!(has_button(params, "Base Layer"));
    assert!(app.graphs.animation_editor.graph.shape_count() > 0);
    let saved = read_json(&app, &path);
    assert!(saved.to_string().contains("\"Run\""), "{saved}");

    // The details of a transition, then of a state.
    app.graphs.animation_editor.sel_transition = 0;
    frames(&mut app, 3);
    let details = window_root(&app, "Animator Details");
    assert!(labels(details).iter().any(|l| l == "Transition: Idle -> Run"), "{:?}", labels(details));
    app.graphs.animation_editor.sel_transition = -1;
    app.graphs.animation_editor.sel_state = 1;
    frames(&mut app, 3);
    assert!(labels(window_root(&app, "Animator Details")).iter().any(|l| l == "State"));

    // A second layer is edited through the base fields and saved separately.
    {
        let c = app.graphs.animation_editor.ctl.as_mut().unwrap();
        c.layers.push(zengine_anim::AnimLayer { name: "Upper".into(), weight: 1.0, ..Default::default() });
    }
    app.graphs.animation_editor.layer = 1;
    app.graphs.animation_editor.sel_state = -1;
    app.graphs.animation_editor.ctl_dirty = true;
    frames(&mut app, 3);
    let c = app.graphs.animation_editor.ctl.as_ref().unwrap();
    assert_eq!(c.states.len(), 2, "the base layer is back in place");
    assert!(c.layers[0].states.is_empty());
    let saved = read_json(&app, &path);
    assert!(saved.to_string().contains("\"Upper\""), "{saved}");
    // The other automation commands kept in this module.
    cmd(&mut app, "window:Timeline");
    assert!(app.show.timeline);
    cmd(&mut app, "multi:Hero");
    assert_eq!(app.selected, go);
    cmd(&mut app, "create-particles");
    assert!(app.scene().find_by_name("Particle System").is_some());
}
