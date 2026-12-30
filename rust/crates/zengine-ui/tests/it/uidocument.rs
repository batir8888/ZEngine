//! UIDocument (C++ UIDocument.cpp): UXML documents of the scene drawn by the UI system, scaled like Unity's
//! PanelSettings, picked before the canvases; panels follow the components; asset fonts resolve through the
//! asset database.

use std::path::{Path, PathBuf};

use zengine_assets::AssetDatabase;
use zengine_assets::UiDrawData;
use zengine_math::Vec2;
use zengine_platform::{InputEvent, input};
use zengine_scene::Scene;
use zengine_scene::components::{UIDocument, register_builtin_components};
use zengine_ui::font::FontLibrary;
use zengine_ui::uitk::measure_text;
use zengine_ui::{UiSystem, document_root, install_asset_font_resolver, resolve_asset_fonts};

const UXML: &str = r#"<ui:UXML xmlns:ui="UnityEngine.UIElements">
  <ui:VisualElement name="box" style="position: absolute; left: 100px; top: 100px; width: 400px; height: 200px; background-color: rgb(255, 0, 0);">
    <ui:Label text="Hello" />
  </ui:VisualElement>
</ui:UXML>
"#;

fn font() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../assets/fonts/Roboto-Medium.ttf")
}

fn write(root: &Path, rel: &str, text: &str) {
    let p = root.join(rel);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, text).unwrap();
}

/// Red vertices of the draw data: (min x, max x).
fn red_span(d: &UiDrawData) -> Option<(f32, f32)> {
    let xs: Vec<f32> = d
        .vertices
        .iter()
        .filter(|v| v.color[0] > 0.99 && v.color[1] < 0.01 && v.color[2] < 0.01)
        .map(|v| v.pos[0])
        .collect();
    if xs.is_empty() {
        return None;
    }
    Some((xs.iter().copied().fold(f32::MAX, f32::min), xs.iter().copied().fold(f32::MIN, f32::max)))
}

#[test]
fn documents_draw_scale_and_take_the_pointer() {
    register_builtin_components();
    FontLibrary::get().set_default_font(font());
    let tmp = tempfile::tempdir().unwrap();
    write(tmp.path(), "Assets/UI/Menu.uxml", UXML);
    let mut db = AssetDatabase::new();
    db.set_project_root(tmp.path());
    db.refresh();
    let menu = db.ref_from_path("Assets/UI/Menu.uxml");
    assert!(!menu.is_empty());

    let mut scene = Scene::new();
    let go = scene.create("HUD", None);
    let doc = scene.add(go, UIDocument { source_asset: menu.clone(), ..Default::default() }).unwrap();

    let mut ui = UiSystem::new();
    let mut out = UiDrawData::default();
    ui.build(&scene, &mut db, 1920, 1080, &mut out);
    assert_eq!((out.width, out.height), (1920, 1080));
    let (x0, x1) = red_span(&out).expect("the box is drawn");
    assert!((x0 - 100.0).abs() < 1.0 && (x1 - 500.0).abs() < 1.0, "{x0} {x1}");
    assert!(out.batches.iter().all(|b| b.clip.is_some()));
    let root = document_root(doc).expect("panel registered");
    assert_eq!(root.child_count(), 1);
    assert!(ui.documents().panel_for(doc).is_some());

    // Scale With Screen Size: half the reference resolution halves everything.
    ui.build(&scene, &mut db, 960, 540, &mut out);
    let (x0, x1) = red_span(&out).expect("the box is drawn");
    assert!((x0 - 50.0).abs() < 1.0 && (x1 - 250.0).abs() < 1.0, "{x0} {x1}");

    // Constant pixel size with a scale factor.
    scene.get_as_mut::<UIDocument>(doc).unwrap().scale_mode = 0;
    scene.get_as_mut::<UIDocument>(doc).unwrap().scale_factor = 2.0;
    ui.build(&scene, &mut db, 960, 540, &mut out);
    let (x0, x1) = red_span(&out).expect("the box is drawn");
    assert!((x0 - 200.0).abs() < 1.0 && (x1 - 1000.0).abs() < 1.0, "{x0} {x1}");
    scene.get_as_mut::<UIDocument>(doc).unwrap().scale_mode = 1;
    ui.build(&scene, &mut db, 1920, 1080, &mut out);

    // The document takes the pointer over its elements (the root ignores picking).
    input::input().reset_all();
    ui.update(&mut scene, Vec2::new(150.0, 150.0), false, true);
    assert!(ui.pointer_over_ui());
    ui.update(&mut scene, Vec2::new(1500.0, 900.0), false, true);
    assert!(!ui.pointer_over_ui());
    // A click on an element; nothing focusable there, so no keyboard focus.
    input::input().on_event(&InputEvent::MouseButton { button: 0, down: true });
    ui.update(&mut scene, Vec2::new(150.0, 150.0), true, true);
    assert!(ui.pointer_over_ui());
    assert!(!ui.documents().has_keyboard_focus());
    input::input().reset_all();

    // A disabled component's panel goes away.
    scene.component_mut(doc).unwrap().enabled = false;
    ui.build(&scene, &mut db, 1920, 1080, &mut out);
    assert!(red_span(&out).is_none());
    assert!(ui.documents().panel_for(doc).is_none());
    assert!(document_root(doc).is_none());

    // Re-enabled: a fresh panel; reset forgets it.
    scene.component_mut(doc).unwrap().enabled = true;
    ui.build(&scene, &mut db, 1920, 1080, &mut out);
    assert!(red_span(&out).is_some());
    ui.reset();
    assert!(ui.documents().panel_for(doc).is_none());
}

#[test]
fn sorting_order_draws_higher_documents_last() {
    register_builtin_components();
    FontLibrary::get().set_default_font(font());
    let tmp = tempfile::tempdir().unwrap();
    write(tmp.path(), "Assets/Red.uxml", UXML);
    write(tmp.path(), "Assets/Blue.uxml", &UXML.replace("rgb(255, 0, 0)", "rgb(0, 0, 255)"));
    let mut db = AssetDatabase::new();
    db.set_project_root(tmp.path());
    db.refresh();
    let mut scene = Scene::new();
    let a = scene.create("A", None);
    let red = UIDocument { source_asset: db.ref_from_path("Assets/Red.uxml"), sorting_order: 5, ..Default::default() };
    let red_id = scene.add(a, red).unwrap();
    let b = scene.create("B", None);
    let blue = UIDocument { source_asset: db.ref_from_path("Assets/Blue.uxml"), ..Default::default() };
    let blue_id = scene.add(b, blue).unwrap();

    let mut ui = UiSystem::new();
    let mut out = UiDrawData::default();
    ui.build(&scene, &mut db, 1920, 1080, &mut out);
    let first = |d: &UiDrawData, red: bool| {
        d.vertices.iter().position(|v| {
            if red { v.color[0] > 0.99 && v.color[2] < 0.01 } else { v.color[2] > 0.99 && v.color[0] < 0.01 }
        })
    };
    assert!(first(&out, false).unwrap() < first(&out, true).unwrap(), "blue (order 0) first, red (5) on top");
    scene.get_as_mut::<UIDocument>(blue_id).unwrap().sorting_order = 10;
    ui.build(&scene, &mut db, 1920, 1080, &mut out);
    assert!(first(&out, true).unwrap() < first(&out, false).unwrap());

    // A tie must send the pointer to the last painted panel, not the lowest component id.
    scene.get_as_mut::<UIDocument>(blue_id).unwrap().sorting_order = 5;
    ui.build(&scene, &mut db, 1920, 1080, &mut out);
    assert!(first(&out, true).unwrap() < first(&out, false).unwrap());
    ui.update(&mut scene, Vec2::new(150., 150.), false, true);
    assert!(ui.documents().panel_for(blue_id).unwrap().hovered().is_some());
    assert!(ui.documents().panel_for(red_id).unwrap().hovered().is_none());
}

#[test]
fn asset_fonts_resolve_through_the_database() {
    FontLibrary::get().set_default_font(font());
    let tmp = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(tmp.path().join("Assets/Fonts")).unwrap();
    std::fs::copy(font(), tmp.path().join("Assets/Fonts/Body.ttf")).unwrap();
    let mut db = AssetDatabase::new();
    db.set_project_root(tmp.path());
    db.refresh();
    let guid = db.ref_from_path("Assets/Fonts/Body.ttf");
    assert!(!guid.is_empty());
    install_asset_font_resolver();
    // Unknown references fall back to the default font until the database resolved them.
    let w0 = measure_text("Hello", &guid, 16.0, 1.0, 0.0, false, 0.0);
    assert!(w0.x > 0.0);
    measure_text("Hello", "Assets/Fonts/Body.ttf", 16.0, 1.0, 0.0, false, 0.0);
    measure_text("Hello", "Assets/Fonts/Missing.ttf", 16.0, 1.0, 0.0, false, 0.0);
    assert!(resolve_asset_fonts(&db));
    assert!(!resolve_asset_fonts(&db), "nothing pending any more");
    let w1 = measure_text("Hello", &guid, 16.0, 1.0, 0.0, false, 0.0);
    assert!((w1.x - w0.x).abs() < 0.5, "same font file: {} vs {}", w0.x, w1.x);
}

#[test]
fn idle_document_skips_repaint_and_reuses_cached_geometry() {
    register_builtin_components();
    FontLibrary::get().set_default_font(font());
    let tmp = tempfile::tempdir().unwrap();
    write(tmp.path(), "Assets/UI/Idle.uxml", UXML);
    let mut db = AssetDatabase::new();
    db.set_project_root(tmp.path());
    db.refresh();
    let menu = db.ref_from_path("Assets/UI/Idle.uxml");

    let mut scene = Scene::new();
    let go = scene.create("HUD", None);
    let doc = scene.add(go, UIDocument { source_asset: menu, ..Default::default() }).unwrap();

    let mut ui = UiSystem::new();
    let mut first = UiDrawData::default();
    ui.build(&scene, &mut db, 1920, 1080, &mut first);
    let passes0 = ui.documents().panel_for(doc).unwrap().paint_passes();
    assert!(passes0 >= 1);

    // Second frame with nothing changed: must not call Panel::paint again, yet outputs identical geometry.
    let mut second = UiDrawData::default();
    ui.build(&scene, &mut db, 1920, 1080, &mut second);
    assert_eq!(ui.documents().panel_for(doc).unwrap().paint_passes(), passes0);
    assert_eq!(second.vertices.len(), first.vertices.len());
    assert_eq!(second.batches.len(), first.batches.len());
    for (a, b) in first.vertices.iter().zip(&second.vertices) {
        assert_eq!(a.pos, b.pos);
        assert_eq!(a.uv, b.uv);
        assert_eq!(a.color, b.color);
    }

    // Mutating an element marks the panel dirty and repaints exactly once.
    let root = document_root(doc).unwrap();
    let label = root.q("", "", "Label").unwrap();
    label.set_text("Updated label");
    let mut third = UiDrawData::default();
    ui.build(&scene, &mut db, 1920, 1080, &mut third);
    assert_eq!(ui.documents().panel_for(doc).unwrap().paint_passes(), passes0 + 1);
    let mut fourth = UiDrawData::default();
    ui.build(&scene, &mut db, 1920, 1080, &mut fourth);
    assert_eq!(ui.documents().panel_for(doc).unwrap().paint_passes(), passes0 + 1);

    // Live-content elements keep repainting every frame.
    let box_el = root.q_name("box").unwrap();
    box_el.set_live_content(true);
    box_el.set_generate_visual_content(|_, _| {});
    let mut live1 = UiDrawData::default();
    ui.build(&scene, &mut db, 1920, 1080, &mut live1);
    let live_passes = ui.documents().panel_for(doc).unwrap().paint_passes();
    let mut live2 = UiDrawData::default();
    ui.build(&scene, &mut db, 1920, 1080, &mut live2);
    assert_eq!(ui.documents().panel_for(doc).unwrap().paint_passes(), live_passes + 1);
}
