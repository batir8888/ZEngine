//! The custom window frame (C++ `EditorApp::FrameMessage` / `TitleBarHitTest`): on Windows the system caption is
//! dropped and the editor's title bar takes its place, while the native resize borders, Aero Snap and the system menu
//! stay. The window procedure is subclassed: `WM_NCCALCSIZE` gives the whole window to the client area (minus the
//! side and bottom borders) and `WM_NCHITTEST` reports the empty parts of the title bar as the caption.
//!
//! The hit test runs inside the window procedure, possibly while the editor is in the middle of a frame, so it does
//! not touch the UI: each frame the editor publishes the title bar's height and the rectangles that keep the mouse
//! (buttons, open menus) with [`set_title_bar`]. On other platforms the window manager draws the frame.

use std::cell::RefCell;

use zengine_math::Vec2;

/// A rectangle in client pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PixelRect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl PixelRect {
    fn contains(&self, p: Vec2) -> bool {
        p.x >= self.x && p.y >= self.y && p.x < self.x + self.w && p.y < self.y + self.h
    }
}

#[derive(Default)]
struct State {
    hwnd: isize,
    bar_height: f32,
    interactive: Vec<PixelRect>,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::new(State::default());
}

/// Publishes the title bar for the next hit tests: its height and the parts that keep the mouse, in client pixels.
pub fn set_title_bar(height: f32, interactive: Vec<PixelRect>) {
    STATE.with_borrow_mut(|s| {
        s.bar_height = height;
        s.interactive = interactive;
    });
}

/// Whether a client point of the title bar moves the window (C++ `HTCAPTION`).
pub fn is_caption(p: Vec2) -> bool {
    STATE.with_borrow(|s| p.y >= 0.0 && p.y < s.bar_height && !s.interactive.iter().any(|r| r.contains(p)))
}

/// Whether the editor draws the window buttons (minimize, maximize, close) in its title bar.
pub fn draws_window_buttons() -> bool {
    cfg!(windows)
}

/// Window commands of the title bar's buttons.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    Minimize,
    ToggleMaximize,
    Close,
}

#[cfg(windows)]
mod win {
    use super::*;
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
    use windows_sys::Win32::Graphics::Gdi::ScreenToClient;
    use windows_sys::Win32::UI::HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi};
    use windows_sys::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetClientRect, HTCAPTION, HTCLIENT, HTTOP, HTTOPLEFT, HTTOPRIGHT, IsZoomed, NCCALCSIZE_PARAMS, PostMessageW,
        SC_CLOSE, SC_MAXIMIZE, SC_MINIMIZE, SC_RESTORE, SM_CXPADDEDBORDER, SM_CYFRAME, SWP_FRAMECHANGED,
        SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SetWindowPos, WM_NCCALCSIZE, WM_NCHITTEST,
        WM_NCMOUSELEAVE, WM_NCMOUSEMOVE, WM_SYSCOMMAND,
    };

    const SUBCLASS_ID: usize = 0x5052_534D; // "PRSM"

    fn frame_thickness(hwnd: HWND) -> i32 {
        // SAFETY: plain Win32 queries on our own window.
        unsafe {
            let dpi = GetDpiForWindow(hwnd);
            GetSystemMetricsForDpi(SM_CYFRAME, dpi) + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi)
        }
    }

    unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM, _: usize, _: usize) -> LRESULT {
        // SAFETY: called by Windows with a valid window; lp points to NCCALCSIZE_PARAMS when wp is nonzero.
        unsafe {
            match msg {
                WM_NCCALCSIZE if wp != 0 => {
                    let params = lp as *mut NCCALCSIZE_PARAMS;
                    let top = (*params).rgrc[0].top;
                    DefSubclassProc(hwnd, msg, wp, lp); // left, right and bottom borders
                    (*params).rgrc[0].top = top;
                    if IsZoomed(hwnd) != 0 {
                        (*params).rgrc[0].top += frame_thickness(hwnd);
                    }
                    0
                }
                WM_NCHITTEST => {
                    let hit = DefSubclassProc(hwnd, msg, wp, lp);
                    if hit != HTCLIENT as LRESULT {
                        return hit;
                    }
                    let mut pt = POINT { x: (lp & 0xFFFF) as i16 as i32, y: ((lp >> 16) & 0xFFFF) as i16 as i32 };
                    ScreenToClient(hwnd, &mut pt);
                    if IsZoomed(hwnd) == 0 {
                        let frame = frame_thickness(hwnd);
                        let mut rc = RECT { left: 0, top: 0, right: 0, bottom: 0 };
                        GetClientRect(hwnd, &mut rc);
                        if pt.y < frame {
                            return if pt.x < frame * 2 {
                                HTTOPLEFT
                            } else if pt.x >= rc.right - frame * 2 {
                                HTTOPRIGHT
                            } else {
                                HTTOP
                            } as LRESULT;
                        }
                    }
                    (if is_caption(Vec2::new(pt.x as f32, pt.y as f32)) { HTCAPTION } else { HTCLIENT }) as LRESULT
                }
                WM_NCMOUSEMOVE | WM_NCMOUSELEAVE => {
                    // Over the caption: nothing in the window is hovered.
                    crate::gui::add_mouse_pos_event(-1e6, -1e6);
                    DefSubclassProc(hwnd, msg, wp, lp)
                }
                _ => DefSubclassProc(hwnd, msg, wp, lp),
            }
        }
    }

    pub fn install(hwnd: isize) {
        let h = hwnd as HWND;
        // SAFETY: `h` is the editor's live window, subclassed on its own thread.
        unsafe {
            SetWindowSubclass(h, Some(proc), SUBCLASS_ID, 0);
            SetWindowPos(
                h,
                std::ptr::null_mut(),
                0,
                0,
                0,
                0,
                SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
    }

    pub fn uninstall(hwnd: isize) {
        // SAFETY: removing our own subclass from the window it was installed on.
        unsafe {
            RemoveWindowSubclass(hwnd as HWND, Some(proc), SUBCLASS_ID);
        }
    }

    pub fn is_maximized(hwnd: isize) -> bool {
        // SAFETY: a query on our own window.
        hwnd != 0 && unsafe { IsZoomed(hwnd as HWND) } != 0
    }

    pub fn command(hwnd: isize, c: Command) {
        if hwnd == 0 {
            return;
        }
        let sc = match c {
            Command::Minimize => SC_MINIMIZE,
            Command::ToggleMaximize if is_maximized(hwnd) => SC_RESTORE,
            Command::ToggleMaximize => SC_MAXIMIZE,
            Command::Close => SC_CLOSE,
        };
        // SAFETY: posting a system command to our own window; it goes through the normal close / resize paths.
        unsafe {
            PostMessageW(hwnd as HWND, WM_SYSCOMMAND, sc as WPARAM, 0);
        }
    }
}

/// Drops the system caption of `window` (Windows; elsewhere the window manager keeps its frame).
pub fn install(window: &zengine_platform::window::NativeWindow) {
    #[cfg(windows)]
    {
        use zengine_platform::winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
        let Ok(handle) = window.window_handle() else { return };
        let RawWindowHandle::Win32(h) = handle.as_raw() else { return };
        let hwnd = h.hwnd.get();
        STATE.with_borrow_mut(|s| s.hwnd = hwnd);
        win::install(hwnd);
    }
    #[cfg(not(windows))]
    let _ = window;
}

/// Restores the window procedure (before the window goes away).
pub fn uninstall() {
    let hwnd = STATE.with_borrow_mut(|s| std::mem::take(&mut s.hwnd));
    #[cfg(windows)]
    if hwnd != 0 {
        win::uninstall(hwnd);
    }
    #[cfg(not(windows))]
    let _ = hwnd;
}

/// Whether the window is maximized (the maximize button's icon and tooltip).
pub fn is_maximized() -> bool {
    #[cfg(windows)]
    {
        win::is_maximized(STATE.with_borrow(|s| s.hwnd))
    }
    #[cfg(not(windows))]
    false
}

/// Runs a window button's command (the C++ posted the matching `WM_SYSCOMMAND`).
pub fn command(c: Command) {
    #[cfg(windows)]
    win::command(STATE.with_borrow(|s| s.hwnd), c);
    #[cfg(not(windows))]
    let _ = c;
}
