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
    assert_eq!((w.width(), w.height()), (320, 200));
    for _ in 0..5 {
        assert!(w.pump_messages());
    }
    w.set_title("renamed");
    w.request_close();
    assert!(!w.pump_messages());
}
