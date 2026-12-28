//! A powered-off session can stall the entire graphics queue behind a synchronized present.
//! Observe the session (including remote sessions), not window focus or the physical console.

use std::cell::Cell;

use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::Power::{
    HPOWERNOTIFY, POWERBROADCAST_SETTING, RegisterPowerSettingNotification, UnregisterPowerSettingNotification,
};
use windows::Win32::System::SystemServices::GUID_SESSION_DISPLAY_STATUS;
use windows::Win32::UI::WindowsAndMessaging::DEVICE_NOTIFY_WINDOW_HANDLE;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows_sys::Win32::UI::WindowsAndMessaging::{PBT_POWERSETTINGCHANGE, WM_POWERBROADCAST};
use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};

// The setting applies to the whole session. Window creation, message dispatch and the
// decision to present all run on the window thread, including for the threaded player.
thread_local! {
    static DISPLAY_OFF: Cell<bool> = const { Cell::new(false) };
}

pub(super) struct Display {
    hwnd: HWND,
    notification: HPOWERNOTIFY,
}

impl Display {
    pub fn watch(window: &super::NativeWindow) -> Option<Self> {
        let RawWindowHandle::Win32(handle) = window.window_handle().ok()?.as_raw() else { return None };
        let hwnd = handle.hwnd.get() as HWND;
        DISPLAY_OFF.set(false);
        // SAFETY: installed on the owning thread before power notifications can arrive.
        unsafe {
            if SetWindowSubclass(hwnd, Some(power_event), 0, 0) == 0 {
                return None;
            }
            match RegisterPowerSettingNotification(
                HANDLE(hwnd),
                &GUID_SESSION_DISPLAY_STATUS,
                DEVICE_NOTIFY_WINDOW_HANDLE,
            ) {
                Ok(notification) => Some(Self { hwnd, notification }),
                Err(_) => {
                    RemoveWindowSubclass(hwnd, Some(power_event), 0);
                    None
                }
            }
        }
    }

    pub fn off(&self) -> bool {
        DISPLAY_OFF.get()
    }
}

impl Drop for Display {
    fn drop(&mut self) {
        // SAFETY: Window drops this registration before its event loop and HWND.
        unsafe {
            let _ = UnregisterPowerSettingNotification(self.notification);
            RemoveWindowSubclass(self.hwnd, Some(power_event), 0);
        }
    }
}

unsafe extern "system" fn power_event(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM, _: usize, _: usize) -> LRESULT {
    // SAFETY: WM_POWERBROADCAST/PBT_POWERSETTINGCHANGE supplies a POWERBROADCAST_SETTING
    // followed by DataLength bytes. The session display state is one DWORD.
    unsafe {
        if msg == WM_POWERBROADCAST && wp == PBT_POWERSETTINGCHANGE as usize && lp != 0 {
            let setting = lp as *const POWERBROADCAST_SETTING;
            if (*setting).PowerSetting == GUID_SESSION_DISPLAY_STATUS && (*setting).DataLength == 4 {
                let state = (&raw const (*setting).Data).cast::<u32>().read_unaligned();
                // Only PowerMonitorOff suspends presentation. Dimmed displays still need frames.
                DISPLAY_OFF.set(state == 0);
            }
        }
        DefSubclassProc(hwnd, msg, wp, lp)
    }
}
