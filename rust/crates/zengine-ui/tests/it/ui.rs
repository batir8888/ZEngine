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

/// Sliced and tiled images: 9 parts with the sprite border at its size, tiles with cut UVs at the far edges, borders
/// shrunk into a rect smaller than they are; a simple image stays one quad.
#[test]
fn sliced_and_tiled_images() {
    register_builtin_components();
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("Assets")).unwrap();
    assert!(zengine_assets::save_png(&dir.path().join("Assets/Panel.png"), 32, 32, &[255; 32 * 32 * 4]));
    let mut db = AssetDatabase::new();
    db.set_project_root(dir.path());
    db.refresh();
    let mut s = db.texture_import_settings("Assets/Panel.png");
    s.sprite_border = [4, 6, 8, 10]; // left, bottom, right, top
    assert!(db.set_texture_import_settings("Assets/Panel.png", &s));
    let sprite = db.ref_from_path("Assets/Panel.png");

    let mut scene = Scene::new();
    let canvas = make_canvas(&mut scene);
    let el = make_element(&mut scene, canvas, "Panel", Vec2::new(0.0, 0.0), Vec2::new(100.0, 60.0));
    let (img, _) = add::<UIImage>(&mut scene, el, "UIImage");
    let build = |scene: &mut Scene, db: &mut AssetDatabase, f: &dyn Fn(&mut UIImage)| {
        f(scene.get_as_mut::<UIImage>(img).unwrap());
        let mut data = UiDrawData::default();
        UiSystem::new().build(scene, db, 320, 200, &mut data);
        data
    };
    let close = |a: [f32; 2], b: [f32; 2]| (a[0] - b[0]).abs() < 0.01 && (a[1] - b[1]).abs() < 0.01;

    let simple = build(&mut scene, &mut db, &|i| i.sprite = sprite.clone());
    assert_eq!(simple.vertices.len(), 6, "a simple image is one quad");

    // The rect spans x 110..210, y 70..130 in pixels (top-left origin). Quads go bottom row first, left to right;
    // each is two triangles of the corners top-left, top-right, bottom-right / top-left, bottom-right, bottom-left.
    let sliced = build(&mut scene, &mut db, &|i| i.image_type = UIImage::SLICED);
    assert_eq!(sliced.vertices.len(), 9 * 6);
    let corner = &sliced.vertices[0..6]; // bottom-left: 4 x 6 px
    assert!(close(corner[0].pos, [110.0, 124.0]) && close(corner[2].pos, [114.0, 130.0]), "{corner:?}");
    assert!(close(corner[0].uv, [0.0, 1.0 - 6.0 / 32.0]) && close(corner[2].uv, [4.0 / 32.0, 1.0]));
    let middle = &sliced.vertices[4 * 6..5 * 6];
    assert!(close(middle[0].pos, [114.0, 80.0]) && close(middle[2].pos, [202.0, 124.0]), "{middle:?}");
    assert!(
        close(middle[0].uv, [4.0 / 32.0, 10.0 / 32.0]) && close(middle[2].uv, [1.0 - 8.0 / 32.0, 1.0 - 6.0 / 32.0])
    );
    let frame = build(&mut scene, &mut db, &|i| i.fill_center = false);
    assert_eq!(frame.vertices.len(), 8 * 6, "no middle without fillCenter");

    // Tiled: the middle tile is 20 x 16 px, so 88 x 44 px take 5 x 3 tiles; edges 5 + 5 + 3 + 3, corners 4.
    let tiled = build(&mut scene, &mut db, &|i| {
        i.image_type = UIImage::TILED;
        i.fill_center = true;
    });
    assert_eq!(tiled.vertices.len(), (15 + 16 + 4) * 6);
    let last_bottom = &tiled.vertices[5 * 6..6 * 6]; // the bottom edge's fifth tile: 8 of its 20 px
    assert!(close(last_bottom[0].pos, [194.0, 124.0]) && close(last_bottom[2].pos, [202.0, 130.0]), "{last_bottom:?}");
    assert!(close(last_bottom[2].uv, [4.0 / 32.0 + 20.0 / 32.0 * 0.4, 1.0]), "{last_bottom:?}");
    let pixels = build(&mut scene, &mut db, &|i| i.pixels_per_unit_multiplier = 2.0);
    // Half as large: 10 x 8 px tiles over 94 x 52 px make 10 x 7, edges 10 + 10 + 7 + 7.
    assert_eq!(pixels.vertices.len(), (70 + 34 + 4) * 6, "tiles and borders half as large");

    // Borders larger than the rect shrink into it: 4 + 8 into 10 px, 6 + 10 into 8 px; only the corners remain.
    rt(&mut scene, el).size_delta = Vec2::new(10.0, 8.0);
    let small = build(&mut scene, &mut db, &|i| {
        i.image_type = UIImage::SLICED;
        i.pixels_per_unit_multiplier = 1.0;
    });
    assert_eq!(small.vertices.len(), 4 * 6);
    assert!(close(small.vertices[2].pos, [155.0 + 10.0 / 3.0, 104.0]), "{:?}", &small.vertices[0..6]);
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

#[test]
fn a_font_file_finds_its_bold_face_next_to_it() {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../assets/fonts");
    let face = |f: &str| zengine_ui::font::bold_face(&format!("file:{}", dir.join(f).to_string_lossy()));
    assert!(face("Inter-Regular.ttf").is_some_and(|b| b.ends_with("/Inter-SemiBold.ttf")));
    // Roboto ships without a bold face (faux bold), and asset references are not files.
    assert_eq!(face("Roboto-Medium.ttf"), None);
    assert_eq!(zengine_ui::font::bold_face("builtin:Default"), None);
}

#[test]
fn ui1_expand_groups_layouts_masks_scroll_rich_text_nav_and_pointer() {
    use zengine_scene::components::{
        Camera, CanvasGroup, CanvasRenderMode, CanvasScreenMatchMode, ContentSizeFitter, FitMode,
        HorizontalLayoutGroup, LayoutElement, Mask, RectMask2D, ScrollRect, UIOutline, UIShadow, VerticalLayoutGroup,
    };
    use zengine_ui::UiInput;

    register_builtin_components();
    let mut scene = Scene::new();
    let mut db = AssetDatabase::new();
    let mut ui = UiSystem::new();
    let mut data = UiDrawData::default();

    // 1. CanvasScaler Expand mode on 21:9 (2520x1080) with 1920x1080 reference: scale = min(2520/1920, 1080/1080) = 1.0.
    let canvas = scene.create("ExpandCanvas", None);
    let (_, cv) = add::<Canvas>(&mut scene, canvas, "Canvas");
    cv.scale_mode = CanvasScaleMode::ScaleWithScreenSize as i32;
    cv.reference_resolution = Vec2::new(1920.0, 1080.0);
    cv.screen_match_mode = CanvasScreenMatchMode::Expand as i32;

    // 2. VerticalLayoutGroup + ContentSizeFitter + LayoutElement.
    let panel = make_element(&mut scene, canvas, "VBox", Vec2::new(0.0, 0.0), Vec2::new(200.0, 300.0));
    let (_, vlg) = add::<VerticalLayoutGroup>(&mut scene, panel, "VerticalLayoutGroup");
    vlg.base.spacing = 10.0;
    vlg.base.padding_top = 10.0;
    vlg.base.padding_bottom = 10.0;
    vlg.base.child_force_expand_height = false;
    let (_, csf) = add::<ContentSizeFitter>(&mut scene, panel, "ContentSizeFitter");
    csf.vertical_fit = FitMode::PreferredSize as i32;

    let b1_go = make_element(&mut scene, panel, "Btn1", Vec2::new(0.0, 0.0), Vec2::new(100.0, 40.0));
    let (b1, _) = add::<UIButton>(&mut scene, b1_go, "UIButton");
    add::<UIImage>(&mut scene, b1_go, "UIImage");
    let (_, le1) = add::<LayoutElement>(&mut scene, b1_go, "LayoutElement");
    le1.preferred_height = 40.0;

    let b2_go = make_element(&mut scene, panel, "Btn2", Vec2::new(0.0, 0.0), Vec2::new(100.0, 40.0));
    let (b2, _) = add::<UIButton>(&mut scene, b2_go, "UIButton");
    add::<UIImage>(&mut scene, b2_go, "UIImage");
    let (_, le2) = add::<LayoutElement>(&mut scene, b2_go, "LayoutElement");
    le2.preferred_height = 60.0;

    // 3. HorizontalLayoutGroup with 2 children.
    let hbox = make_element(&mut scene, canvas, "HBox", Vec2::new(400.0, 0.0), Vec2::new(220.0, 50.0));
    let (_, hlg) = add::<HorizontalLayoutGroup>(&mut scene, hbox, "HorizontalLayoutGroup");
    hlg.base.spacing = 20.0;
    let hc1 = make_element(&mut scene, hbox, "H1", Vec2::new(0.0, 0.0), Vec2::new(50.0, 50.0));
    let hc2 = make_element(&mut scene, hbox, "H2", Vec2::new(0.0, 0.0), Vec2::new(50.0, 50.0));

    // 4. CanvasGroup blocking raycasts + alpha propagation.
    let cg_go = make_element(&mut scene, canvas, "Group", Vec2::new(-500.0, 0.0), Vec2::new(100.0, 100.0));
    let (_, cg) = add::<CanvasGroup>(&mut scene, cg_go, "CanvasGroup");
    cg.alpha = 0.5;
    cg.blocks_raycasts = false;
    add::<UIImage>(&mut scene, cg_go, "UIImage");

    // 5. RectMask2D + ScrollRect clipping & scrolling.
    let sv = make_element(&mut scene, canvas, "ScrollView", Vec2::new(0.0, -300.0), Vec2::new(200.0, 100.0));
    add::<RectMask2D>(&mut scene, sv, "RectMask2D");
    let content = make_element(&mut scene, sv, "Content", Vec2::new(0.0, 0.0), Vec2::new(200.0, 400.0));
    add::<UIImage>(&mut scene, content, "UIImage");
    let (_, sr) = add::<ScrollRect>(&mut scene, sv, "ScrollRect");
    sr.content = content;
    sr.viewport = sv;

    // 6. Mask with show_mask_graphic = false.
    let mask_go = make_element(&mut scene, canvas, "MaskNode", Vec2::new(-500.0, -300.0), Vec2::new(80.0, 80.0));
    let (_, m) = add::<Mask>(&mut scene, mask_go, "Mask");
    m.show_mask_graphic = false;
    add::<UIImage>(&mut scene, mask_go, "UIImage");

    // 7. Rich Text + Outline + Shadow.
    let rt_go = make_element(&mut scene, canvas, "RichLabel", Vec2::new(500.0, 200.0), Vec2::new(300.0, 80.0));
    let (_, tx) = add::<UIText>(&mut scene, rt_go, "UIText");
    tx.text = "<b>Hi</b> <color=#ff0000>Red</color>".into();
    tx.rich_text = true;
    add::<UIOutline>(&mut scene, rt_go, "UIOutline");
    add::<UIShadow>(&mut scene, rt_go, "UIShadow");

    // 8. WorldSpace canvas in front of a camera.
    let cam_go = scene.create("MainCam", None);
    scene.transform_mut(cam_go).local_position = Vec3::new(0.0, 0.0, -10.0);
    add::<Camera>(&mut scene, cam_go, "Camera");
    let wcanvas = scene.create("WorldCanvas", None);
    scene.transform_mut(wcanvas).local_position = Vec3::new(0.0, 0.0, 0.0);
    let (_, wrt) = add::<RectTransform>(&mut scene, wcanvas, "RectTransform");
    wrt.size_delta = Vec2::new(4.0, 2.0);
    let (_, wcv) = add::<Canvas>(&mut scene, wcanvas, "Canvas");
    wcv.render_mode = CanvasRenderMode::WorldSpace as i32;
    wcv.world_camera = cam_go;
    let wpanel = make_element(&mut scene, wcanvas, "WorldPanel", Vec2::new(0.0, 0.0), Vec2::new(2.0, 1.0));
    add::<UIImage>(&mut scene, wpanel, "UIImage");

    ui.build(&scene, &mut db, 2520, 1080, &mut data);

    // Check Expand scale == 1.0 (not distorted on 21:9).
    assert!(near(ui.pixels_per_unit(panel), 1.0));
    // Check ContentSizeFitter vertical size == padTop(10) + b1(40) + spacing(10) + b2(60) + padBot(10) = 130.
    let (pmn, pmx) = ui.screen_rect(panel).unwrap();
    assert!(near(pmx.y - pmn.y, 130.0), "panel height = {}", pmx.y - pmn.y);
    // Check VerticalLayoutGroup stacked b2 below b1 (screen Y grows downwards).
    let (b1mn, b1mx) = ui.screen_rect(b1_go).unwrap();
    let (b2mn, b2mx) = ui.screen_rect(b2_go).unwrap();
    assert!(b2mn.y > b1mx.y, "b2 ({b2mn:?}) should be below b1 ({b1mx:?})");
    assert!(near(b1mx.y - b1mn.y, 40.0) && near(b2mx.y - b2mn.y, 60.0));
    // Check HorizontalLayoutGroup placed hc2 to the right of hc1.
    let (_, h1mx) = ui.screen_rect(hc1).unwrap();
    let (h2mn, _) = ui.screen_rect(hc2).unwrap();
    assert!(h2mn.x > h1mx.x, "H2 should be right of H1");

    // Check RectMask2D produced a clipped batch.
    assert!(data.batches.iter().any(|b| b.clip.is_some()), "RectMask2D must emit clipped batch");

    // Check WorldSpace canvas projected inside viewport center.
    let (wmn, wmx) = ui.screen_rect(wpanel).expect("world panel projected");
    assert!(wmn.x < 1260.0 && wmx.x > 1260.0 && wmn.y < 540.0 && wmx.y > 540.0, "{wmn:?}..{wmx:?}");

    // Check CanvasGroup blocks_raycasts = false: pointer over cg_go does NOT hit cg_go.
    let cgc = center(&ui, cg_go);
    ui.update_canvases(&mut scene, cgc, false, true, false);
    assert!(!ui.pointer_over_ui(), "CanvasGroup with blocks_raycasts=false must not block raycasts");

    // Check pointer enter / down / up / exit events.
    let b1c = center(&ui, b1_go);
    ui.update_canvases(&mut scene, b1c, false, true, false);
    let pe = ui.take_pointer_events();
    assert!(pe.iter().any(|e| e.kind == UiEventKind::PointerEnter && e.component == b1_go), "{pe:?}");
    ui.update_canvases(&mut scene, b1c, true, true, false);
    let pe = ui.take_pointer_events();
    assert!(pe.iter().any(|e| e.kind == UiEventKind::PointerDown && e.component == b1_go), "{pe:?}");
    ui.update_canvases(&mut scene, b1c, false, true, false);
    let pe = ui.take_pointer_events();
    assert!(pe.iter().any(|e| e.kind == UiEventKind::PointerUp && e.component == b1_go), "{pe:?}");
    let ev = ui.take_events();
    assert!(ev.iter().any(|e| e.kind == UiEventKind::Click && e.component == b1), "{ev:?}");

    // Check keyboard/gamepad focus navigation from Btn1 down to Btn2 and submit!
    ui.set_selected(b1_go);
    assert_eq!(ui.selected(), b1_go);
    ui.update_canvases_with_input(&mut scene, &UiInput { nav_y: -1, enabled: true, ..UiInput::default() }, false);
    assert_eq!(ui.selected(), b2_go, "nav down moved focus to Btn2");
    ui.update_canvases_with_input(&mut scene, &UiInput { submit: true, enabled: true, ..UiInput::default() }, false);
    let ev = ui.take_events();
    assert!(ev.iter().any(|e| e.kind == UiEventKind::Click && e.component == b2), "submit clicked Btn2: {ev:?}");

    // Check ScrollRect wheel scrolling updates content anchored_position & normalized_position.
    let svc = center(&ui, sv);
    let before_y = scene.get_component::<RectTransform>(content).unwrap().anchored_position.y;
    ui.update_canvases_with_input(
        &mut scene,
        &UiInput { mouse: svc, wheel: -2.0, enabled: true, ..UiInput::default() },
        false,
    );
    let after_y = scene.get_component::<RectTransform>(content).unwrap().anchored_position.y;
    assert!(after_y > before_y, "wheel scroll moved content: {before_y} -> {after_y}");
}

#[test]
fn rect_and_screen_to_local() {
    use zengine_scene::components::{Camera, CanvasRenderMode};

    register_builtin_components();
    let mut scene = Scene::new();
    let db = AssetDatabase::new();

    // Scaled ScreenSpaceOverlay canvas: 1920x1080 reference rendered at 960x540 (scale = 0.5).
    let canvas = scene.create("Canvas", None);
    let (_, cv) = add::<Canvas>(&mut scene, canvas, "Canvas");
    cv.scale_mode = CanvasScaleMode::ScaleWithScreenSize as i32;
    cv.reference_resolution = Vec2::new(1920.0, 1080.0);
    cv.match_ = 0.5;
    add::<RectTransform>(&mut scene, canvas, "RectTransform");

    // Stretched panel filling the canvas (sizeDelta == (0, 0), computed rect == 1920x1080).
    let stretched = scene.create("Stretched", Some(canvas));
    let (_, srt) = add::<RectTransform>(&mut scene, stretched, "RectTransform");
    srt.anchor_min = Vec2::new(0.0, 0.0);
    srt.anchor_max = Vec2::new(1.0, 1.0);
    srt.size_delta = Vec2::new(0.0, 0.0);
    srt.pivot = Vec2::new(0.5, 0.5);

    // Rotated & scaled child anchored at bottom-left (100, 200) in canvas units.
    let child = scene.create("Child", Some(canvas));
    let (_, crt) = add::<RectTransform>(&mut scene, child, "RectTransform");
    crt.anchor_min = Vec2::new(0.0, 0.0);
    crt.anchor_max = Vec2::new(0.0, 0.0);
    crt.anchored_position = Vec2::new(100.0, 200.0);
    crt.size_delta = Vec2::new(80.0, 40.0);
    crt.pivot = Vec2::new(0.5, 0.5);
    crt.rotation = 90.0;
    crt.scale = Vec2::new(2.0, 1.0);

    // Query BEFORE any ui.build() call (verifies lazy layout).
    let mut ui = UiSystem::new();
    let [cx, cy, cw, ch] = ui.rect_of(&scene, &db, canvas, 960, 540).expect("canvas rect");
    assert!(near(cx, -960.0) && near(cy, -540.0) && near(cw, 1920.0) && near(ch, 1080.0), "{cx} {cy} {cw} {ch}");

    let [sx, sy, sw, sh] = ui.rect_of(&scene, &db, stretched, 960, 540).expect("stretched rect");
    assert!(near(sx, -960.0) && near(sy, -540.0) && near(sw, 1920.0) && near(sh, 1080.0), "{sx} {sy} {sw} {sh}");

    // Mutating size_delta and pivot on stretched is reflected immediately in rect_of.
    {
        let rt = scene.get_component_mut::<RectTransform>(stretched).unwrap();
        rt.size_delta = Vec2::new(-200.0, -80.0);
        rt.pivot = Vec2::new(0.0, 0.0);
    }
    let [sx2, sy2, sw2, sh2] = ui.rect_of(&scene, &db, stretched, 960, 540).expect("updated rect");
    assert!(near(sx2, 0.0) && near(sy2, 0.0) && near(sw2, 1720.0) && near(sh2, 1000.0), "{sx2} {sy2} {sw2} {sh2}");

    // screen_to_local_point uses bottom-left pixel coordinates (Input.mousePosition / Camera.WorldToScreenPoint).
    let p_center = ui.screen_to_local_point(&scene, &db, canvas, Vec2::new(480.0, 270.0), 0, 960, 540).unwrap();
    assert!(near(p_center.x, 0.0) && near(p_center.y, 0.0), "{p_center:?}");
    let p_bl = ui.screen_to_local_point(&scene, &db, canvas, Vec2::new(0.0, 0.0), 0, 960, 540).unwrap();
    assert!(near(p_bl.x, -960.0) && near(p_bl.y, -540.0), "{p_bl:?}");
    let p_tr = ui.screen_to_local_point(&scene, &db, canvas, Vec2::new(960.0, 540.0), 0, 960, 540).unwrap();
    assert!(near(p_tr.x, 960.0) && near(p_tr.y, 540.0), "{p_tr:?}");

    // Rotated 90° CCW & scaled (2, 1) child: local (+10, 0) maps to canvas (100, 220) -> screen (50, 110) at scale 0.5.
    let p_child = ui.screen_to_local_point(&scene, &db, child, Vec2::new(50.0, 110.0), 0, 960, 540).unwrap();
    assert!(near(p_child.x, 10.0) && near(p_child.y, 0.0), "{p_child:?}");

    // ScreenSpaceCamera with a top-half split-screen camera viewport.
    let cam_go = scene.create("SplitCam", None);
    let (_, cam) = add::<Camera>(&mut scene, cam_go, "Camera");
    cam.viewport_position = Vec2::new(0.0, 0.5);
    cam.viewport_size = Vec2::new(1.0, 0.5);
    let cam_canvas = scene.create("CamCanvas", None);
    let (_, ccv) = add::<Canvas>(&mut scene, cam_canvas, "Canvas");
    ccv.render_mode = CanvasRenderMode::ScreenSpaceCamera as i32;
    ccv.world_camera = cam_go;
    ccv.scale_mode = CanvasScaleMode::ConstantPixelSize as i32;
    add::<RectTransform>(&mut scene, cam_canvas, "RectTransform");

    let [ccx, ccy, ccw, cch] = ui.rect_of(&scene, &db, cam_canvas, 1000, 1000).expect("cam canvas rect");
    assert!(near(ccx, -500.0) && near(ccy, -250.0) && near(ccw, 1000.0) && near(cch, 500.0), "{ccx} {ccy} {ccw} {cch}");
    // Bottom of top-half viewport is y=500 in bottom-left screen coords -> local y = -250.
    let p_cam_bot =
        ui.screen_to_local_point(&scene, &db, cam_canvas, Vec2::new(500.0, 500.0), cam_go, 1000, 1000).unwrap();
    assert!(near(p_cam_bot.x, 0.0) && near(p_cam_bot.y, -250.0), "{p_cam_bot:?}");
    let p_cam_top =
        ui.screen_to_local_point(&scene, &db, cam_canvas, Vec2::new(500.0, 1000.0), cam_go, 1000, 1000).unwrap();
    assert!(near(p_cam_top.x, 0.0) && near(p_cam_top.y, 250.0), "{p_cam_top:?}");
}

#[test]
fn canvas_dirty_cache_and_r8_lazy_font_atlas() {
    register_builtin_components();
    let mut scene = Scene::new();
    let mut db = AssetDatabase::new();

    let canvas = scene.create("Canvas", None);
    let (_, cv) = add::<Canvas>(&mut scene, canvas, "Canvas");
    cv.scale_mode = CanvasScaleMode::ConstantPixelSize as i32;
    add::<RectTransform>(&mut scene, canvas, "RectTransform");

    let label = scene.create("Label", Some(canvas));
    let (_, rt) = add::<RectTransform>(&mut scene, label, "RectTransform");
    rt.size_delta = Vec2::new(300.0, 60.0);
    let (tx_cid, tx) = add::<UIText>(&mut scene, label, "UIText");
    tx.text = "Hello Привет".into();
    tx.font_size = 22.0;

    let mut ui = UiSystem::new();
    let mut draw1 = UiDrawData::default();
    ui.build_canvases(&scene, &mut db, 800, 600, &mut draw1);
    assert_eq!(ui.canvas_rebuild_count(), 1);
    assert!(!draw1.vertices.is_empty());
    // Font atlas texture must be compact R8 with coverage in mips[0] and empty RGBA buffer.
    let font_tex = draw1.batches.iter().find_map(|b| b.texture.as_ref()).expect("font batch");
    assert_eq!(font_tex.format, zengine_assets::TextureFormat::R8);
    assert!(font_tex.rgba.is_empty());
    assert_eq!(font_tex.mips.len(), 1);
    assert_eq!(font_tex.mips[0].len(), (font_tex.width * font_tex.height) as usize);

    // Steady frame with no changes: must hit the cache without rebuilding layout/geometry.
    let mut draw2 = UiDrawData::default();
    ui.build_canvases(&scene, &mut db, 800, 600, &mut draw2);
    assert_eq!(ui.canvas_rebuild_count(), 1);
    assert_eq!(draw1.vertices.len(), draw2.vertices.len());
    assert_eq!(draw1.batches.len(), draw2.batches.len());

    // Mutating UIText bumps its column version and invalidates the cache on the next build.
    scene.get_as_mut::<UIText>(tx_cid).unwrap().text = "Updated".into();
    let mut draw3 = UiDrawData::default();
    ui.build_canvases(&scene, &mut db, 800, 600, &mut draw3);
    assert_eq!(ui.canvas_rebuild_count(), 2);
    assert_ne!(draw3.vertices.len(), draw1.vertices.len());

    // WorldSpace pixel quantization groups nearby pixel sizes into stable buckets.
    assert_eq!(zengine_ui::font::quantize_world_pixel_size(31), zengine_ui::font::quantize_world_pixel_size(32));
    assert_eq!(zengine_ui::font::quantize_world_pixel_size(63), zengine_ui::font::quantize_world_pixel_size(65));
}
