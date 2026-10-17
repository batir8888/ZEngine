//! Visual Studio through its automation model (C++ `ScriptIde.cpp`: `CallDispatch`, `GetObjectProp`,
//! `GetStringProp`, `FindDte`, `OpenFileInDte`, `VisualStudioWorker`). Late-bound IDispatch calls on the DTE object
//! each running Visual Studio registers in the Running Object Table, so no type library is needed. Windows only.

use std::mem::ManuallyDrop;
use std::path::{Path, PathBuf};
use std::time::Duration;

use windows::Win32::Foundation::{HWND, S_OK, VARIANT_TRUE};
use windows::Win32::System::Com::{
    COINIT_APARTMENTTHREADED, CoInitializeEx, CoTaskMemFree, CoUninitialize, CreateBindCtx, DISPATCH_FLAGS,
    DISPATCH_METHOD, DISPATCH_PROPERTYGET, DISPPARAMS, GetRunningObjectTable, IDispatch, IMoniker,
};
use windows::Win32::System::Variant::{VARIANT, VT_BOOL, VT_BSTR, VT_DISPATCH, VT_I4, VT_I8, VariantClear};
use windows::Win32::UI::WindowsAndMessaging::{
    ASFW_ANY, AllowSetForegroundWindow, IsIconic, SW_RESTORE, SetForegroundWindow, ShowWindow,
};
use windows::core::{BSTR, GUID, Interface, PCWSTR, Result};

use crate::platform;

const LOCALE_USER_DEFAULT: u32 = 0x400;

/// A VARIANT that is cleared (releasing its string or object) when dropped.
struct Variant(VARIANT);

impl Variant {
    fn empty() -> Self {
        Self(VARIANT::default())
    }

    fn int(v: i32) -> Self {
        let mut r = Self::empty();
        let d = unsafe { &mut r.0.Anonymous.Anonymous };
        d.vt = VT_I4;
        d.Anonymous.lVal = v;
        r
    }

    fn bool(v: bool) -> Self {
        let mut r = Self::empty();
        let d = unsafe { &mut r.0.Anonymous.Anonymous };
        d.vt = VT_BOOL;
        d.Anonymous.boolVal = if v { VARIANT_TRUE } else { Default::default() };
        r
    }

    fn string(s: &str) -> Self {
        let mut r = Self::empty();
        let d = unsafe { &mut r.0.Anonymous.Anonymous };
        d.vt = VT_BSTR;
        d.Anonymous.bstrVal = ManuallyDrop::new(BSTR::from(s));
        r
    }

    fn as_dispatch(&self) -> Option<IDispatch> {
        let d = unsafe { &self.0.Anonymous.Anonymous };
        if d.vt != VT_DISPATCH {
            return None;
        }
        unsafe { (*d.Anonymous.pdispVal).clone() }
    }

    fn as_string(&self) -> Option<String> {
        let d = unsafe { &self.0.Anonymous.Anonymous };
        if d.vt != VT_BSTR {
            return None;
        }
        Some(unsafe { d.Anonymous.bstrVal.to_string() })
    }

    fn as_int(&self) -> Option<i64> {
        let d = unsafe { &self.0.Anonymous.Anonymous };
        match d.vt {
            VT_I4 => Some(unsafe { d.Anonymous.lVal } as i64),
            VT_I8 => Some(unsafe { d.Anonymous.llVal }),
            _ => None,
        }
    }
}

impl Drop for Variant {
    fn drop(&mut self) {
        unsafe {
            let _ = VariantClear(&mut self.0);
        }
    }
}

/// Calls the method or property `name` of `d` by name.
fn call_dispatch(d: &IDispatch, name: &str, flags: DISPATCH_FLAGS, args: &[Variant]) -> Result<Variant> {
    let wide: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
    let names = [PCWSTR(wide.as_ptr())];
    let mut id = 0;
    unsafe { d.GetIDsOfNames(&GUID::zeroed(), names.as_ptr(), 1, LOCALE_USER_DEFAULT, &mut id)? };
    // IDispatch takes arguments in reverse order. Shallow copies: Invoke does not take ownership of its arguments.
    let mut rev: Vec<VARIANT> = args.iter().rev().map(|a| unsafe { std::ptr::read(&a.0) }).collect();
    let params = DISPPARAMS {
        rgvarg: if rev.is_empty() { std::ptr::null_mut() } else { rev.as_mut_ptr() },
        rgdispidNamedArgs: std::ptr::null_mut(),
        cArgs: rev.len() as u32,
        cNamedArgs: 0,
    };
    let mut result = Variant::empty();
    unsafe { d.Invoke(id, &GUID::zeroed(), LOCALE_USER_DEFAULT, flags, &params, Some(&mut result.0), None, None)? };
    Ok(result)
}

fn get_object_prop(d: &IDispatch, name: &str) -> Option<IDispatch> {
    call_dispatch(d, name, DISPATCH_PROPERTYGET, &[]).ok()?.as_dispatch()
}

fn get_string_prop(d: &IDispatch, name: &str) -> Option<String> {
    call_dispatch(d, name, DISPATCH_PROPERTYGET, &[]).ok()?.as_string()
}

fn lower(p: &Path) -> String {
    p.to_string_lossy().to_lowercase()
}

/// A running Visual Studio whose loaded solution is one of `solutions` (lowercase full paths). COM must be
/// initialized on the calling thread.
pub fn find_dte(solutions: &[String]) -> Option<IDispatch> {
    unsafe {
        let rot = GetRunningObjectTable(0).ok()?;
        let monikers = rot.EnumRunning().ok()?;
        let ctx = CreateBindCtx(0).ok()?;
        loop {
            let mut next = [None];
            if monikers.Next(&mut next, None) != S_OK {
                return None;
            }
            let mon = next[0].take()?;
            let Ok(name) = mon.GetDisplayName(&ctx, None::<&IMoniker>) else { continue };
            let is_dte = name.to_string().is_ok_and(|n| n.starts_with("!VisualStudio.DTE"));
            CoTaskMemFree(Some(name.0 as *const _));
            if !is_dte {
                continue;
            }
            let Some(dte) = rot.GetObject(&mon).ok().and_then(|unk| unk.cast::<IDispatch>().ok()) else { continue };
            let full = get_object_prop(&dte, "Solution").and_then(|s| get_string_prop(&s, "FullName"));
            if full.is_some_and(|f| !f.is_empty() && solutions.contains(&f.to_lowercase())) {
                return Some(dte);
            }
        }
    }
}

/// Opens `file` in `dte`, goes to `line` (1-based, 0 = none) and brings the IDE to the front.
fn open_file_in_dte(dte: &IDispatch, file: &Path, line: i32) -> bool {
    let Some(ops) = get_object_prop(dte, "ItemOperations") else { return false };
    let arg = [Variant::string(&file.to_string_lossy())];
    // The IDE rejects calls while it is still loading the solution: retry for a while.
    let mut opened = false;
    for _ in 0..40 {
        if call_dispatch(&ops, "OpenFile", DISPATCH_METHOD, &arg).is_ok() {
            opened = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    if !opened {
        return false;
    }

    if line > 0
        && let Some(sel) = get_object_prop(dte, "ActiveDocument").and_then(|doc| get_object_prop(&doc, "Selection"))
    {
        let _ = call_dispatch(&sel, "GotoLine", DISPATCH_METHOD, &[Variant::int(line), Variant::bool(true)]);
    }
    if let Some(win) = get_object_prop(dte, "MainWindow") {
        let _ = call_dispatch(&win, "Activate", DISPATCH_METHOD, &[]);
        if let Some(h) = call_dispatch(&win, "HWnd", DISPATCH_PROPERTYGET, &[]).ok().and_then(|v| v.as_int()) {
            let hwnd = HWND(h as isize as *mut _);
            unsafe {
                if IsIconic(hwnd).as_bool() {
                    let _ = ShowWindow(hwnd, SW_RESTORE);
                }
                let _ = SetForegroundWindow(hwnd);
            }
        }
    }
    true
}

/// Finds (or starts) Visual Studio with the solution and opens the file in it. Runs on a worker thread.
fn worker(devenv: PathBuf, solution: PathBuf, other_solution: PathBuf, file: Option<PathBuf>, line: i32) {
    if unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_err() {
        return;
    }
    let solutions = [lower(&solution), lower(&other_solution)];
    let mut dte = find_dte(&solutions);
    if dte.is_none() {
        let sol = solution.to_string_lossy();
        if !zengine_platform::os::spawn_detached(&devenv, &[&sol]) {
            platform::open_with_shell(&solution);
        }
        // Wait for the new instance to register itself and load the solution (large projects take a while).
        for _ in 0..240 {
            std::thread::sleep(Duration::from_millis(500));
            dte = find_dte(&solutions);
            if dte.is_some() {
                break;
            }
        }
    }
    if let Some(file) = &file
        && !dte.as_ref().is_some_and(|d| open_file_in_dte(d, file, line))
    {
        platform::open_with_shell(file);
    }
    drop(dte);
    unsafe { CoUninitialize() };
}

/// Opens `file` at `line` in the Visual Studio that has `solution` (or `other_solution`, the same project in the
/// other format) loaded, starting one with `solution` when none does. Returns immediately.
pub fn open_in_visual_studio(devenv: &Path, solution: &Path, other_solution: &Path, file: Option<&Path>, line: i32) {
    // The worker brings Visual Studio to the front: let it take the foreground from the editor.
    unsafe {
        let _ = AllowSetForegroundWindow(ASFW_ANY);
    }
    let (devenv, solution, other_solution) =
        (devenv.to_path_buf(), solution.to_path_buf(), other_solution.to_path_buf());
    let file = file.map(Path::to_path_buf);
    std::thread::spawn(move || worker(devenv, solution, other_solution, file, line));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn find_dte_without_matching_solution() {
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).unwrap() };
        assert!(find_dte(&[r"c:\zengine-nonexistent\project.sln".to_string()]).is_none());
        unsafe { CoUninitialize() };
    }

    #[test]
    fn variant_round_trip() {
        assert_eq!(Variant::string("ZEngine").as_string().as_deref(), Some("ZEngine"));
        assert_eq!(Variant::int(42).as_int(), Some(42));
        assert!(Variant::int(42).as_string().is_none());
        assert!(Variant::bool(true).as_dispatch().is_none());
    }
}
