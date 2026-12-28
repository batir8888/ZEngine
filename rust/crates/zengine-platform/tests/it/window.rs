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
    #[cfg(windows)]
    exercise_display_notifications(&w);
    w.set_title("renamed");
    w.request_close();
    assert!(!w.pump_messages());
}

#[cfg(windows)]
fn exercise_display_notifications(window: &Window) {
    use windows::Win32::System::SystemServices::GUID_SESSION_DISPLAY_STATUS;
    use windows_sys::Win32::UI::WindowsAndMessaging::{PBT_POWERSETTINGCHANGE, SendMessageW, WM_POWERBROADCAST};
    use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};

    #[repr(C)]
    struct Setting {
        guid: windows::core::GUID,
        length: u32,
        state: u32,
    }

    let RawWindowHandle::Win32(handle) = window.native().window_handle().expect("native window").as_raw() else {
        panic!("expected a Win32 window");
    };
    let notify = |guid, length, state| {
        let setting = Setting { guid, length, state };
        // SAFETY: send a synthetic notification only to this hidden test window on this thread.
        // The payload lives through SendMessageW. No request is made to change monitor power.
        unsafe {
            SendMessageW(
                handle.hwnd.get() as _,
                WM_POWERBROADCAST,
                PBT_POWERSETTINGCHANGE as usize,
                (&raw const setting) as isize,
            );
        }
    };
    let guid = GUID_SESSION_DISPLAY_STATUS;
    let hz = window.current_resolution().refresh_rate as f64;
    notify(guid, 4, 1);
    assert_eq!(window.suspended_present_rate(-1.0), None);
    notify(guid, 4, 0);
    assert_eq!(window.suspended_present_rate(-1.0), Some(hz));
    assert_eq!(window.suspended_present_rate(2.0 * hz), Some(hz));
    assert_eq!(window.suspended_present_rate(hz / 2.0), Some(hz / 2.0));
    notify(windows::core::GUID::zeroed(), 4, 1);
    notify(guid, 0, 1);
    assert_eq!(window.suspended_present_rate(0.0), Some(hz));
    notify(guid, 4, 2);
    assert_eq!(window.suspended_present_rate(0.0), None);
    notify(guid, 4, 0);
    notify(guid, 4, 1);
    assert_eq!(window.suspended_present_rate(0.0), None);
}
