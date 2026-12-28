//! Stamp distribution copies only. Never update Cargo's cached executables (they may be hard links).

#[cfg(windows)]
#[allow(dead_code)]
#[path = "../../../build-support/exe_info.rs"]
mod exe_info;

#[cfg(windows)]
fn stamp(path: &std::path::Path, version: &[u8], id: &str) -> std::io::Result<()> {
    use std::io::Error;
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::System::LibraryLoader::{BeginUpdateResourceW, EndUpdateResourceW, UpdateResourceW};
    use windows_sys::Win32::UI::WindowsAndMessaging::RT_VERSION;
    use zengine_build::RT_RCDATA;

    let wide: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
    // SAFETY: NUL-terminated path, numeric resource ids and buffers valid through EndUpdateResourceW.
    // Keep existing resources (notably the editor icon) and discard both updates on failure.
    unsafe {
        let handle = BeginUpdateResourceW(wide.as_ptr(), 0);
        if handle.is_null() {
            return Err(Error::last_os_error());
        }
        for (ty, name, data) in [(RT_VERSION, 1, version), (RT_RCDATA, zengine_build::BUILD_ID_RESOURCE, id.as_bytes())]
        {
            if UpdateResourceW(handle, ty, name as _, 0x0409, data.as_ptr().cast(), data.len() as u32) == 0 {
                let error = Error::last_os_error();
                EndUpdateResourceW(handle, 1);
                return Err(error);
            }
        }
        if EndUpdateResourceW(handle, 0) == 0 {
            return Err(Error::last_os_error());
        }
    }
    Ok(())
}

#[cfg(windows)]
fn main() -> Result<(), String> {
    use std::path::PathBuf;

    let commit = exe_info::head_commit();
    let id = exe_info::build_id(commit.as_ref());
    for path in std::env::args_os().skip(1).map(PathBuf::from) {
        let exe = [exe_info::EDITOR, exe_info::PLAYER, exe_info::CLI]
            .into_iter()
            .find(|exe| path.file_name().is_some_and(|name| name == exe.file_name))
            .ok_or_else(|| format!("Unknown executable: {}", path.display()))?;
        stamp(&path, &exe_info::version_info(&exe, commit.as_ref()), &id)
            .map_err(|error| format!("Failed to stamp {}: {error}", path.display()))?;
    }
    Ok(())
}

#[cfg(not(windows))]
fn main() -> Result<(), &'static str> {
    Err("zengine-stamp requires Windows")
}

#[cfg(all(test, windows))]
#[test]
fn stamped_copy_reads_its_own_build_id() {
    const ID: &str = "732, 4bda3b1+dirty, 2026-12-27";
    if std::env::var_os("ZENGINE_TEST_STAMPED_COPY").is_some() {
        assert_eq!(zengine_build::id(), ID);
        return;
    }

    let dir = tempfile::tempdir().unwrap();
    let copy = dir.path().join("Renamed game.exe");
    std::fs::copy(std::env::current_exe().unwrap(), &copy).unwrap();
    stamp(&copy, &exe_info::version_info(&exe_info::PLAYER, None), ID).unwrap();
    let status = std::process::Command::new(copy)
        .env("ZENGINE_TEST_STAMPED_COPY", "1")
        .args(["--exact", "stamped_copy_reads_its_own_build_id"])
        .status()
        .unwrap();
    assert!(status.success());
    assert_eq!(zengine_build::id(), "unstamped");
}
