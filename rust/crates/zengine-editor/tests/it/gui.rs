//! The window layer: hover and focus routing, modal and topmost windows, items, clicks, keys, drag & drop, and the
//! UI Toolkit host on top of it.

use std::cell::Cell;
use std::rc::Rc;

use zengine_editor::gui::{self, Key, flags};
use zengine_editor::host::UiHost;
use zengine_math::Vec2;
use zengine_ui::uitk::{Button, EventType};

const SCREEN: Vec2 = Vec2 { x: 800.0, y: 600.0 };

fn frame(windows: &[(&str, Vec2, Vec2, i32)]) {
    gui::new_frame(1.0 / 60.0, SCREEN);
    for &(name, pos, size, fl) in windows {
        gui::set_next_window_pos(pos);
        gui::set_next_window_size(size);
        gui::begin(name, fl);
        gui::end();
    }
}

fn v(x: f32, y: f32) -> Vec2 {
    Vec2::new(x, y)
}

#[test]
fn hover_follows_z_order_and_clicks_focus_and_raise() {
    gui::reset();
    let ws = [("A", v(0.0, 0.0), v(400.0, 400.0), 0), ("B", v(200.0, 200.0), v(400.0, 400.0), 0)];
    frame(&ws);
    frame(&ws);
    let (a, b) = (gui::find_window_by_name("A").unwrap(), gui::find_window_by_name("B").unwrap());
    // B was created last: on top.
    assert_eq!(gui::display_order(), vec![a, b]);
    gui::add_mouse_pos_event(300.0, 300.0);
    frame(&ws);
    assert_eq!(gui::hovered_window(), Some(b));
    gui::add_mouse_pos_event(100.0, 100.0);
    frame(&ws);
    assert_eq!(gui::hovered_window(), Some(a));
    // A click focuses and raises A.
    gui::add_mouse_button_event(0, true);
    frame(&ws);
    assert!(gui::is_mouse_clicked(0));
    assert_eq!(gui::focused_window(), Some(a));
    assert_eq!(gui::display_order(), vec![b, a]);
    gui::add_mouse_button_event(0, false);
    frame(&ws);
    assert!(gui::is_mouse_released(0));
    // Now A covers the overlap.
    gui::add_mouse_pos_event(300.0, 300.0);
    frame(&ws);
    assert_eq!(gui::hovered_window(), Some(a));
}

#[test]
fn no_inputs_hidden_topmost_and_modal_windows() {
    gui::reset();
    let ws = [
        ("Back", v(0.0, 0.0), v(800.0, 600.0), flags::NO_BRING_TO_FRONT_ON_FOCUS),
        ("Overlay", v(0.0, 0.0), v(800.0, 600.0), flags::NO_INPUTS | flags::TOPMOST),
        ("Tab", v(0.0, 0.0), v(800.0, 600.0), flags::HIDDEN),
    ];
    frame(&ws);
    gui::add_mouse_pos_event(10.0, 10.0);
    frame(&ws);
    // The overlay and the hidden tab get no input.
    assert_eq!(gui::hovered_window(), gui::find_window_by_name("Back"));
    // A topmost popup over everything; a modal blocks the windows below.
    let ws2 = [
        ("Back", v(0.0, 0.0), v(800.0, 600.0), flags::NO_BRING_TO_FRONT_ON_FOCUS),
        ("Modal", v(300.0, 300.0), v(100.0, 100.0), flags::MODAL | flags::TOPMOST),
    ];
    frame(&ws2);
    frame(&ws2);
    assert_eq!(gui::hovered_window(), None, "the modal blocks the window below");
    gui::add_mouse_pos_event(350.0, 350.0);
    frame(&ws2);
    assert_eq!(gui::hovered_window(), gui::find_window_by_name("Modal"));
    // Topmost windows draw after the others whatever their order.
    let data = {
        gui::new_frame(1.0 / 60.0, SCREEN);
        gui::set_next_window_pos(v(0.0, 0.0));
        gui::set_next_window_size(v(10.0, 10.0));
        gui::begin("Top", flags::TOPMOST);
        gui::add_rect_filled(v(0.0, 0.0), v(10.0, 10.0), gui::rgb(255, 0, 0));
        gui::end();
        gui::set_next_window_pos(v(0.0, 0.0));
        gui::set_next_window_size(v(10.0, 10.0));
        gui::begin("Normal", 0);
        gui::add_rect_filled(v(0.0, 0.0), v(10.0, 10.0), gui::rgb(0, 255, 0));
        gui::end();
        gui::draw_data()
    };
    assert_eq!(data.vertices.len(), 12);
    assert_eq!(data.vertices[0].color, [0.0, 1.0, 0.0, 1.0], "normal window first");
    assert_eq!(data.vertices[6].color, [1.0, 0.0, 0.0, 1.0], "topmost window last");
}

#[test]
fn items_keep_the_mouse_and_double_clicks_count() {
    gui::reset();
    gui::add_mouse_pos_event(50.0, 50.0);
    let draw = || {
        gui::new_frame(1.0 / 60.0, SCREEN);
        gui::set_next_window_pos(v(0.0, 0.0));
        gui::set_next_window_size(v(400.0, 400.0));
        gui::begin("W", 0);
        let a = gui::item("a", v(0.0, 0.0), v(100.0, 100.0));
        let b = gui::item("b", v(100.0, 0.0), v(100.0, 100.0));
        gui::end();
        (a, b)
    };
    draw();
    let (a, _) = draw();
    assert!(a.hovered && !a.active);
    gui::add_mouse_button_event(0, true);
    let (a, _) = draw();
    assert!(a.activated && a.active);
    assert!(gui::is_any_item_active());
    // Dragging onto b: a keeps the mouse, b is not hovered.
    gui::add_mouse_pos_event(150.0, 50.0);
    let (a, b) = draw();
    assert!(a.active && !b.hovered);
    assert!(gui::is_mouse_dragging(0, None));
    gui::add_mouse_button_event(0, false);
    let (a, _) = draw();
    assert!(a.deactivated);
    assert!(!gui::is_any_item_active());
    // Two quick clicks at the same place: a double click (press and release in one frame are both seen).
    gui::add_mouse_button_event(0, true);
    gui::add_mouse_button_event(0, false);
    draw();
    assert_eq!(gui::io().mouse_clicked_count[0], 1);
    draw();
    assert!(gui::is_mouse_released(0));
    gui::add_mouse_button_event(0, true);
    draw();
    assert!(gui::is_mouse_double_clicked(0));
}

#[test]
fn keys_modifiers_text_and_repeat() {
    gui::reset();
    gui::add_key_event(Key::Control, true);
    gui::add_key_event(gui::letter('S'), true);
    gui::add_input_character('x' as u32);
    gui::new_frame(0.1, SCREEN);
    assert!(gui::io().key_ctrl && !gui::io().key_shift);
    assert!(gui::is_key_pressed(gui::letter('S'), false));
    assert_eq!(gui::io().input_chars, vec!['x' as u32]);
    // Held: no new press until the repeat delay.
    gui::new_frame(0.1, SCREEN);
    assert!(gui::is_key_down(gui::letter('S')) && !gui::is_key_pressed(gui::letter('S'), true));
    gui::new_frame(0.2, SCREEN);
    assert!(gui::is_key_pressed(gui::letter('S'), true), "repeat after 0.275 s");
    assert!(!gui::is_key_pressed(gui::letter('S'), false));
    gui::add_key_event(gui::letter('S'), false);
    gui::new_frame(0.1, SCREEN);
    assert!(gui::is_key_released(gui::letter('S')));
    // Losing the focus releases every key.
    gui::add_focus_event(false);
    gui::new_frame(0.1, SCREEN);
    assert!(!gui::is_key_down(Key::Control));
    assert_eq!(gui::key_name(gui::function(5)), "F5");
    assert_eq!(gui::key_name(Key::Left), "LeftArrow");
}

#[test]
fn ui_scale_maps_device_pixels_to_units() {
    gui::reset();
    gui::set_ui_scale(2.0);
    gui::add_mouse_pos_event(400.0, 300.0);
    gui::new_frame(1.0 / 60.0, SCREEN);
    assert_eq!(gui::display_size(), v(400.0, 300.0));
    assert_eq!(gui::mouse_pos(), v(200.0, 150.0));
    assert_eq!(gui::pixel_ratio(), v(2.0, 2.0));
}

#[test]
fn drag_and_drop_payloads() {
    gui::reset();
    gui::add_mouse_button_event(0, true);
    gui::new_frame(1.0 / 60.0, SCREEN);
    gui::set_drag_payload(gui::Payload::asset("Assets/Materials/Red.mat"));
    let p = gui::drag_payload().unwrap();
    assert_eq!(p.text(), "Assets/Materials/Red.mat");
    assert_eq!(p.label, "Red.mat");
    assert!(!gui::is_drag_dropped());
    gui::add_mouse_button_event(0, false);
    gui::new_frame(1.0 / 60.0, SCREEN);
    assert!(gui::is_drag_dropped() && gui::drag_payload().is_some());
    gui::new_frame(1.0 / 60.0, SCREEN);
    assert!(gui::drag_payload().is_none());
    let o = gui::Payload::object(42, "Cube");
    assert_eq!(o.object_id(), Some(42));
}

#[test]
fn payload_text_stops_at_the_first_nul_or_the_buffer_end() {
    let mut payload = gui::Payload::default();
    assert_eq!(payload.text(), "");
    payload.data = "цвет".as_bytes().to_vec();
    assert_eq!(payload.text(), "цвет");
    payload.data.extend_from_slice(b"\0ignored\0");
    assert_eq!(payload.text(), "цвет");
    payload.data = b"\0ignored".to_vec();
    assert_eq!(payload.text(), "");
    payload.data = b"\xff\0".to_vec();
    assert_eq!(payload.text(), "\u{fffd}");
}

#[test]
fn clip_rectangles_and_batches() {
    gui::reset();
    gui::new_frame(1.0 / 60.0, SCREEN);
    gui::set_next_window_pos(v(10.0, 10.0));
    gui::set_next_window_size(v(100.0, 100.0));
    gui::begin("W", 0);
    gui::add_rect_filled(v(0.0, 0.0), v(50.0, 50.0), gui::WHITE);
    gui::add_line(v(0.0, 0.0), v(50.0, 0.0), gui::WHITE, 1.0);
    gui::push_clip_rect(v(20.0, 20.0), v(500.0, 500.0));
    gui::add_rect(v(20.0, 20.0), v(40.0, 40.0), gui::WHITE, 1.0);
    gui::pop_clip_rect();
    gui::end();
    let d = gui::draw_data();
    // Same texture and clip: merged; a new clip starts a batch.
    assert_eq!(d.batches.len(), 2);
    assert_eq!(d.batches[0].clip, Some([10.0, 10.0, 110.0, 110.0]));
    assert_eq!(d.batches[1].clip, Some([20.0, 20.0, 110.0, 110.0]));
    assert_eq!(d.batches[0].count, 12);
    assert_eq!(d.batches[1].count, 24);
    assert_eq!(gui::to_color(gui::rgba(255, 0, 0, 255)).r, 1.0);
    assert_eq!(gui::from_color(gui::to_color(0x80FF4020)), 0x80FF4020);
}

#[test]
fn hosted_panel_receives_clicks_and_text() {
    gui::reset();
    gui::use_local_clipboard(true);
    let mut host = UiHost::new("Test");
    let clicked = Rc::new(Cell::new(0));
    let c2 = clicked.clone();
    let b = host.root().add(Button::with_click("Press", move || c2.set(c2.get() + 1)));
    b.set_inline_style("width: 100px; height: 30px");
    let field = host.root().add(zengine_ui::uitk::TextField::new("Name"));
    let changes = Rc::new(Cell::new(0));
    let ch = changes.clone();
    field.register_callback(EventType::Change, move |_| ch.set(ch.get() + 1));
    let draw = |host: &mut UiHost| {
        gui::new_frame(1.0 / 60.0, SCREEN);
        gui::set_next_window_pos(v(100.0, 100.0));
        gui::set_next_window_size(v(300.0, 200.0));
        gui::begin("Panel", 0);
        host.draw("panel", Vec2::default());
        gui::end();
    };
    draw(&mut host);
    draw(&mut host);
    assert_eq!(host.origin(), v(100.0, 100.0));
    let r = b.world_bound();
    gui::add_mouse_pos_event(100.0 + r.x + r.w * 0.5, 100.0 + r.y + r.h * 0.5);
    draw(&mut host);
    gui::add_mouse_button_event(0, true);
    draw(&mut host);
    gui::add_mouse_button_event(0, false);
    draw(&mut host);
    assert_eq!(clicked.get(), 1);
    // Typing into the focused text field.
    let fr = field.input().world_bound();
    gui::add_mouse_pos_event(100.0 + fr.x + 5.0, 100.0 + fr.y + fr.h * 0.5);
    draw(&mut host);
    gui::add_mouse_button_event(0, true);
    draw(&mut host);
    gui::add_mouse_button_event(0, false);
    draw(&mut host);
    for ch in "hey".chars() {
        gui::add_input_character(ch as u32);
    }
    draw(&mut host);
    assert!(gui::want_text_input());
    assert_eq!(field.input().text(), "hey");
    gui::add_key_event(Key::Enter, true);
    draw(&mut host);
    gui::add_key_event(Key::Enter, false);
    draw(&mut host);
    assert_eq!(field.value(), "hey");
    assert!(changes.get() >= 1);
}
