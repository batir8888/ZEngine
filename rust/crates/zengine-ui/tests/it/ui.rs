//! Canvas UI and font parts of tests/smoke_ui.cpp: layout math, text, headless rendering of a canvas and
//! pointer interaction. (smoke_ui.cpp has no UIDocument / UI Toolkit checks; those are in smoke_uitk.cpp.)

use std::path::PathBuf;

use zengine_assets::AssetDatabase;
use zengine_core::ObjectId;
use zengine_math::{Color, DEG2RAD, Mat4, Vec2, Vec3};
use zengine_render::{Renderer, UiDrawData, ViewParams};
use zengine_scene::Scene;
use zengine_scene::components::{
    Canvas, CanvasScaleMode, RectTransform, TextAlign, UIButton, UIImage, UISlider, UIText, UIToggle,
    register_builtin_components,
};
use zengine_ui::font::{FontLibrary, next_codepoint};
use zengine_ui::{UiEventKind, UiSystem};

fn near(a: f32, b: f32) -> bool {
    (a - b).abs() < 0.01
}

/// The font the C++ build copies to bin/fonts/DefaultFont.ttf (ZENGINE_DEFAULT_FONT).
fn default_font() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../assets/fonts/Roboto-Medium.ttf")
}

fn make_canvas(s: &mut Scene) -> ObjectId {
    let c = s.create("Canvas", None);
    s.add_component(c, "Canvas").unwrap();
    c
}

fn make_element(s: &mut Scene, parent: ObjectId, name: &str, pos: Vec2, size: Vec2) -> ObjectId {
    let g = s.create(name, Some(parent));
    s.add_component(g, "RectTransform").unwrap();
    let rt = s.get_component_mut::<RectTransform>(g).unwrap();
    rt.anchored_position = pos;
    rt.size_delta = size;
    g
}

fn rt(s: &mut Scene, go: ObjectId) -> &mut RectTransform {
    s.get_component_mut::<RectTransform>(go).unwrap()
}

fn add<'a, T: zengine_scene::Component>(s: &'a mut Scene, go: ObjectId, name: &str) -> (ObjectId, &'a mut T) {
    let id = s.add_component(go, name).unwrap();
    (id, s.get_as_mut::<T>(id).unwrap())
}

fn center(ui: &UiSystem, go: ObjectId) -> Vec2 {
    let (mn, mx) = ui.screen_rect(go).unwrap();
    Vec2::new((mn.x + mx.x) / 2.0, (mn.y + mx.y) / 2.0)
}

#[test]
fn layout() {
    register_builtin_components();
    let mut db = AssetDatabase::new();
    let mut scene = Scene::new();
    let canvas = make_canvas(&mut scene);
    let mut ui = UiSystem::new();
    let mut data = UiDrawData::default();

    // Centered 200x100 element on an 800x600 canvas: screen rect x 300..500, y 250..350.
    let a = make_element(&mut scene, canvas, "A", Vec2::new(0.0, 0.0), Vec2::new(200.0, 100.0));
    ui.build(&scene, &mut db, 800, 600, &mut data);
    let (mn, mx) = ui.screen_rect(a).unwrap();
    assert!(near(mn.x, 300.0) && near(mx.x, 500.0) && near(mn.y, 250.0) && near(mx.y, 350.0), "{mn:?} {mx:?}");

    // Anchored to the top-left corner with the pivot in the corner.
    let b = make_element(&mut scene, canvas, "B", Vec2::new(10.0, -10.0), Vec2::new(50.0, 20.0));
    {
        let r = rt(&mut scene, b);
        r.anchor_min = Vec2::new(0.0, 1.0);
        r.anchor_max = Vec2::new(0.0, 1.0);
        r.pivot = Vec2::new(0.0, 1.0);
    }
    ui.build(&scene, &mut db, 800, 600, &mut data);
    let (mn, mx) = ui.screen_rect(b).unwrap();
    assert!(near(mn.x, 10.0) && near(mn.y, 10.0) && near(mx.x, 60.0) && near(mx.y, 30.0), "{mn:?} {mx:?}");

    // Stretch with a 20 px margin on every side.
    let c = make_element(&mut scene, canvas, "C", Vec2::new(0.0, 0.0), Vec2::new(-40.0, -40.0));
    {
        let r = rt(&mut scene, c);
        r.anchor_min = Vec2::new(0.0, 0.0);
        r.anchor_max = Vec2::new(1.0, 1.0);
    }
    ui.build(&scene, &mut db, 800, 600, &mut data);
    let (mn, mx) = ui.screen_rect(c).unwrap();
    assert!(near(mn.x, 20.0) && near(mn.y, 20.0) && near(mx.x, 780.0) && near(mx.y, 580.0), "{mn:?} {mx:?}");

    // Children are positioned relative to the parent rectangle.
    let d = make_element(&mut scene, c, "D", Vec2::new(0.0, 0.0), Vec2::new(100.0, 100.0));
    ui.build(&scene, &mut db, 800, 600, &mut data);
    let (mn, mx) = ui.screen_rect(d).unwrap();
    assert!(near(mn.x, 350.0) && near(mx.x, 450.0));
    assert!(near(ui.parent_size(d).unwrap().x, 760.0));

    // Scale with screen size: 1000x500 reference on a 2000x1000 target doubles everything.
    {
        let cv = scene.get_component_mut::<Canvas>(canvas).unwrap();
        cv.scale_mode = CanvasScaleMode::ScaleWithScreenSize as i32;
        cv.reference_resolution = Vec2::new(1000.0, 500.0);
    }
    ui.build(&scene, &mut db, 2000, 1000, &mut data);
    assert!(near(ui.pixels_per_unit(a), 2.0));
    let (mn, mx) = ui.screen_rect(a).unwrap();
    assert!(near(mx.x - mn.x, 400.0) && near(mx.y - mn.y, 200.0));

    // Rotation about the pivot keeps the centre and swaps the extents of a 90 degree turn.
    scene.get_component_mut::<Canvas>(canvas).unwrap().scale_mode = CanvasScaleMode::ConstantPixelSize as i32;
    rt(&mut scene, a).rotation = 90.0;
    ui.build(&scene, &mut db, 800, 600, &mut data);
    let (mn, mx) = ui.screen_rect(a).unwrap();
    assert!(near(mx.x - mn.x, 100.0) && near(mx.y - mn.y, 200.0), "{mn:?} {mx:?}");
    assert!(near((mn.x + mx.x) / 2.0, 400.0) && near((mn.y + mx.y) / 2.0, 300.0));
    assert!(ui.last_build_matches(&scene, 800, 600) && !ui.last_build_matches(&scene, 800, 601));
    assert_eq!(ui.build_count(), 6);
}

#[test]
fn interaction() {
    register_builtin_components();
    let mut db = AssetDatabase::new();
    let mut scene = Scene::new();
    let canvas = make_canvas(&mut scene);
    let mut ui = UiSystem::new();
    let mut data = UiDrawData::default();

    let btn_go = make_element(&mut scene, canvas, "Button", Vec2::new(-200.0, 0.0), Vec2::new(160.0, 60.0));
    scene.add_component(btn_go, "UIImage").unwrap();
    let btn = scene.add_component(btn_go, "UIButton").unwrap();

    let tog_go = make_element(&mut scene, canvas, "Toggle", Vec2::new(0.0, 0.0), Vec2::new(40.0, 40.0));
    let (tog, t) = add::<UIToggle>(&mut scene, tog_go, "UIToggle");
    t.is_on = false;

    let sl_go = make_element(&mut scene, canvas, "Slider", Vec2::new(0.0, -150.0), Vec2::new(300.0, 30.0));
    let (sl, s) = add::<UISlider>(&mut scene, sl_go, "UISlider");
    s.value = 0.0;

    // A text label on top of the button must not steal the click (not a raycast target).
    let lbl = make_element(&mut scene, btn_go, "Label", Vec2::new(0.0, 0.0), Vec2::new(160.0, 60.0));
    scene.add_component(lbl, "UIText").unwrap();

    ui.build(&scene, &mut db, 800, 600, &mut data);
    let bc = center(&ui, btn_go);
    assert_eq!(ui.pick(&scene, bc), Some(lbl), "pick takes any element");

    // Hover.
    ui.update(&mut scene, bc, false, true);
    assert!(ui.pointer_over_ui());
    assert_eq!(ui.hovered(), btn_go);
    ui.update(&mut scene, Vec2::new(5.0, 5.0), false, true);
    assert!(!ui.pointer_over_ui());

    // Press + release over the button = click.
    ui.update(&mut scene, bc, true, true);
    assert_eq!(ui.pressed(), btn_go);
    assert!(ui.take_events().is_empty());
    ui.update(&mut scene, bc, false, true);
    let ev = ui.take_events();
    assert!(ev.len() == 1 && ev[0].kind == UiEventKind::Click && ev[0].component == btn, "{ev:?}");

    // Press on the button, release elsewhere: no click.
    ui.update(&mut scene, bc, true, true);
    ui.update(&mut scene, Vec2::new(5.0, 5.0), false, true);
    assert!(ui.take_events().is_empty());

    // Non-interactable buttons do nothing.
    scene.get_as_mut::<UIButton>(btn).unwrap().interactable = false;
    ui.update(&mut scene, bc, true, true);
    ui.update(&mut scene, bc, false, true);
    assert!(ui.take_events().is_empty());
    scene.get_as_mut::<UIButton>(btn).unwrap().interactable = true;

    // Toggle.
    let tc = center(&ui, tog_go);
    ui.update(&mut scene, tc, true, true);
    ui.update(&mut scene, tc, false, true);
    let ev = ui.take_events();
    assert!(ev.len() == 1 && ev[0].kind == UiEventKind::ValueChanged && ev[0].value == 1.0, "{ev:?}");
    assert_eq!(ev[0].component, tog);
    assert!(scene.get_as::<UIToggle>(tog).unwrap().is_on);

    // Slider: dragging to the right end sets the maximum, to the left end the minimum.
    let (mn, mx) = ui.screen_rect(sl_go).unwrap();
    let cy = (mn.y + mx.y) / 2.0;
    ui.update(&mut scene, Vec2::new(mn.x + (mx.x - mn.x) * 0.5, cy), true, true);
    let v = scene.get_as::<UISlider>(sl).unwrap().value;
    assert!(v > 0.4 && v < 0.6, "{v}");
    ui.update(&mut scene, Vec2::new(mx.x + 50.0, cy), true, true); // still dragging outside the rect
    assert!(near(scene.get_as::<UISlider>(sl).unwrap().value, 1.0));
    ui.update(&mut scene, Vec2::new(mx.x + 50.0, cy), false, true);
    assert!(!ui.take_events().is_empty());

    // Input disabled (e.g. game view not focused).
    ui.update(&mut scene, bc, true, false);
    assert!(!ui.pointer_over_ui());
}

#[test]
fn utf8_decoding() {
    let s = "Aж€😀";
    let mut i = 0;
    let mut cps = Vec::new();
    while i < s.len() {
        cps.push(next_codepoint(s, &mut i));
    }
    assert_eq!(cps, s.chars().map(|c| c as u32).collect::<Vec<_>>());
}

#[test]
fn render() {
    register_builtin_components();
    let font = default_font();
    assert!(font.exists(), "{}", font.display());
    {
        let mut lib = FontLibrary::get();
        lib.set_default_font(&font);
        assert!(lib.has_default_font());
        let atlas = lib.atlas(None, "", 32).expect("default font atlas");
        assert!(atlas.glyph('A' as u32).is_some());
        assert!(atlas.glyph(0x416).is_some()); // Cyrillic Zhe
        assert!(atlas.glyph('A' as u32).unwrap().advance > 5.0);
        assert!(atlas.line_height > 20.0);
        // Metrics close to stb_truetype (Roboto-Medium: ascent 1900, descent -500, line gap 0 in
        // font units; ScaleForPixelHeight(32) = 32 / 2400).
        assert!(near(atlas.ascent, 1900.0 * 32.0 / 2400.0) && near(atlas.descent, 500.0 * 32.0 / 2400.0));
        assert!(near(atlas.line_height, 32.0));
        let a = atlas.glyph('A' as u32).unwrap();
        assert!(a.y0 < -15.0 && a.y1 <= 1.0 && a.x1 > a.x0, "{a:?}");
        // Missing code points fall back to '?'; GUID references without a database fall back to the default.
        assert_eq!(atlas.glyph(0x4E00), atlas.glyph('?' as u32));
        let other = lib.atlas(None, "0123456789abcdef0123456789abcdef", 32).expect("fallback");
        assert_eq!(other.glyphs.len(), atlas.glyphs.len());
    }

    let mut db = AssetDatabase::new();
    let mut scene = Scene::new();
    let canvas = make_canvas(&mut scene);
    let red = make_element(&mut scene, canvas, "Red", Vec2::new(0.0, 0.0), Vec2::new(100.0, 60.0));
    add::<UIImage>(&mut scene, red, "UIImage").1.color = Color::rgba(1.0, 0.0, 0.0, 1.0);
    let text = make_element(&mut scene, canvas, "Text", Vec2::new(0.0, -70.0), Vec2::new(300.0, 50.0));
    {
        let tx = add::<UIText>(&mut scene, text, "UIText").1;
        tx.text = "Hello Привет".into();
        tx.font_size = 32.0;
        tx.alignment = TextAlign::MiddleCenter as i32;
        tx.color = Color::rgba(1.0, 1.0, 1.0, 1.0);
    }

    let mut ui = UiSystem::new();
    let mut data = UiDrawData::default();
    ui.build(&scene, &mut db, 320, 200, &mut data);
    assert!(!data.vertices.is_empty());
    assert!(data.batches.len() >= 2); // solid quad + glyph atlas
    assert_eq!(data.vertices.len(), 6 * 12, "one quad for the image, one per non-space glyph");

    let mut r = match Renderer::headless() {
        Ok(r) => r,
        Err(e) if std::env::var_os("CI").is_some() => return eprintln!("renderer unavailable, skipping: {e}"),
        Err(e) => panic!("{e}"),
    };
    let mut rt = r.create_render_target(320, 200);
    let eye = Vec3::new(0.0, 0.0, -5.0);
    let vp = ViewParams {
        camera_pos: eye,
        view: Mat4::look_at_lh(eye, Vec3::ZERO, Vec3::UP),
        proj: Mat4::perspective_fov_lh(60.0 * DEG2RAD, 1.6, 0.1, 50.0),
        clear_color: Color::BLACK,
        use_skybox: false,
        draw_debug_lines: false,
        ..Default::default()
    };
    r.render_scene(&mut db, &mut scene, &vp, &mut rt);
    r.draw_ui(&data, &rt);

    let px = r.readback_rgba(&rt).unwrap();
    let at = |x: usize, y: usize, c: usize| px[(y * 320 + x) * 4 + c] as i32;
    // The red rectangle is centred at (160,100), 100x60 px.
    assert!(at(160, 100, 0) > 240 && at(160, 100, 1) < 15 && at(160, 100, 2) < 15);
    assert!(at(105, 100, 0) < 15); // left of it: untouched background
    // Text sits below (centre y = 100 + 70 = 170): white pixels exist in that band.
    let mut bright = 0;
    for y in 150..190 {
        for x in 40..280 {
            if at(x, y, 0) > 200 && at(x, y, 1) > 200 && at(x, y, 2) > 200 {
                bright += 1;
            }
        }
    }
    println!("text pixels: {bright}");
    assert!(bright > 150, "{bright}");
}
