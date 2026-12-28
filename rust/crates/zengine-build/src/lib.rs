//! The git build identifier, embedded at compile time or in the Windows distribution's resources.

#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used))]

/// The commit the engine is built from, as in `533, 7ea07e2, 2026-11-30` (`unknown` without git).
#[cfg(not(all(windows, feature = "dist-stamp")))]
#[inline(never)]
pub fn id() -> &'static str {
    env!("ZENGINE_BUILD")
}

// Keep this independent of RT_VERSION: game exports replace the latter with the game's own version.
#[cfg(all(windows, feature = "dist-stamp"))]
pub const BUILD_ID_RESOURCE: u16 = 101;
#[cfg(all(windows, feature = "dist-stamp"))]
pub const RT_RCDATA: *const u16 = 10 as _;

#[cfg(all(windows, feature = "dist-stamp"))]
pub fn id() -> &'static str {
    use windows_sys::Win32::System::LibraryLoader::{FindResourceW, LoadResource, LockResource, SizeofResource};

    // SAFETY: null selects the main executable. Its resources stay mapped for the process lifetime.
    unsafe {
        let module = std::ptr::null_mut();
        let resource = FindResourceW(module, BUILD_ID_RESOURCE as _, RT_RCDATA);
        if resource.is_null() {
            return "unstamped";
        }
        let size = SizeofResource(module, resource) as usize;
        let data = LockResource(LoadResource(module, resource));
        if data.is_null() || size == 0 {
            return "unknown";
        }
        std::str::from_utf8(std::slice::from_raw_parts(data.cast(), size)).unwrap_or("unknown")
    }
}
