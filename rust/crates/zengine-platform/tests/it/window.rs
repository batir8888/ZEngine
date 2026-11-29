//! Opens a real (hidden) window: needs a desktop session, like the C++ smoke tests.

use zengine_platform::Window;

#[test]
fn hidden_window_pumps_messages() {
    let mut w = match Window::create("ZEngine window test", 320, 200, false) {
        Ok(w) => w,
        Err(e) if std::env::var_os("CI").is_some() => {
            eprintln!("skipped: {e}");
            return;
        }
        Err(e) => panic!("{e}"),
    };
    // A tiling compositor (niri, Sway) gives the window a tile of its own size instead of the requested one; the
    // engine only reports what the window system says.
    assert!(w.width() > 0 && w.height() > 0, "the window has no size");
    if (w.width(), w.height()) != (320, 200) {
        eprintln!("note: the window system sized the window {}x{} instead of 320x200", w.width(), w.height());
    }
    for _ in 0..5 {
        assert!(w.pump_messages());
    }
    w.set_title("renamed");
    w.request_close();
    assert!(!w.pump_messages());
}
