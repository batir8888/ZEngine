//! Hosts the .NET (CoreCLR) runtime inside the native process. Port of `ManagedRuntime.h/.cpp`.
//!
//! hostfxr of the newest installed .NET host is located the way nethost does it (`DOTNET_ROOT`, the registered
//! install location, the default install folders), the runtime is initialized from
//! `PrismEngine.runtimeconfig.json`, and `PrismEngine.Interop.NativeEntry.Initialize` is bound through
//! `load_assembly_and_get_function_pointer`. Initialize copies the engine's [`NativeApi`] and fills a
//! [`ManagedApi`]. Script assemblies are loaded later by the managed side into a collectible
//! AssemblyLoadContext (`ManagedApi::load_scripts` / `unload_scripts`).

use std::ffi::c_void;
use std::path::{Path, PathBuf};

use libloading::Library;
use prism_core::{log_error, log_info};

use crate::interop::{ManagedApi, NativeApi};

#[cfg(windows)]
const HOSTFXR_LIB: &str = "hostfxr.dll";
#[cfg(target_os = "macos")]
const HOSTFXR_LIB: &str = "libhostfxr.dylib";
#[cfg(all(unix, not(target_os = "macos")))]
const HOSTFXR_LIB: &str = "libhostfxr.so";

/// The host's `char_t`: UTF-16 on Windows, UTF-8 elsewhere.
#[cfg(windows)]
type CharT = u16;
#[cfg(not(windows))]
type CharT = std::ffi::c_char;

type InitForConfigFn =
    unsafe extern "C" fn(config: *const CharT, params: *const c_void, handle: *mut *mut c_void) -> i32;
type GetDelegateFn = unsafe extern "C" fn(handle: *mut c_void, kind: i32, delegate: *mut *mut c_void) -> i32;
type CloseFn = unsafe extern "C" fn(handle: *mut c_void) -> i32;
type LoadAssemblyFn = unsafe extern "C" fn(
    assembly: *const CharT,
    type_name: *const CharT,
    method: *const CharT,
    delegate_type: *const CharT,
    reserved: *mut c_void,
    delegate: *mut *mut c_void,
) -> i32;
type InitFn = unsafe extern "C" fn(native: *const NativeApi, managed: *mut ManagedApi) -> i32;

/// `hostfxr_delegate_type::hdt_load_assembly_and_get_function_pointer`.
const HDT_LOAD_ASSEMBLY_AND_GET_FUNCTION_POINTER: i32 = 5;
/// `UNMANAGEDCALLERSONLY_METHOD`: the method is `[UnmanagedCallersOnly]`, no delegate type.
const UNMANAGED_CALLERS_ONLY_METHOD: *const CharT = usize::MAX as *const CharT;

fn host_string(s: &std::ffi::OsStr) -> Vec<CharT> {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        s.encode_wide().chain(std::iter::once(0)).collect()
    }
    #[cfg(not(windows))]
    {
        use std::os::unix::ffi::OsStrExt;
        s.as_bytes().iter().map(|&b| b as CharT).chain(std::iter::once(0)).collect()
    }
}

fn host_str(s: &str) -> Vec<CharT> {
    host_string(std::ffi::OsStr::new(s))
}

/// Parses "10.0.12" style directory names for ordering (a pre-release suffix ends the number).
pub fn parse_version(s: &str) -> Option<[i32; 3]> {
    let b = s.as_bytes();
    let mut out = [0i32; 3];
    let mut idx = 0;
    let mut i = 0;
    while i < b.len() && idx < 3 {
        if !b[i].is_ascii_digit() {
            return None;
        }
        let mut v: i32 = 0;
        while i < b.len() && b[i].is_ascii_digit() {
            v = v.wrapping_mul(10).wrapping_add((b[i] - b'0') as i32);
            i += 1;
        }
        out[idx] = v;
        idx += 1;
        if i < b.len() {
            if b[i] == b'.' {
                i += 1;
            } else {
                break; // pre-release suffix etc.
            }
        }
    }
    (idx > 0).then_some(out)
}

/// .NET install folders to search, in order: `DOTNET_ROOT`, the registered install location, the defaults.
pub fn dotnet_roots() -> Vec<PathBuf> {
    let mut roots = Vec::new();
    if let Some(env) = std::env::var_os("DOTNET_ROOT").filter(|v| !v.is_empty()) {
        roots.push(PathBuf::from(env));
    }
    #[cfg(windows)]
    {
        if let Some(loc) = registered_install_location() {
            roots.push(loc);
        }
        if let Some(pf) = std::env::var_os("ProgramFiles").filter(|v| !v.is_empty()) {
            roots.push(PathBuf::from(pf).join("dotnet"));
        }
    }
    #[cfg(not(windows))]
    {
        // The location `dotnet` registers on install (written by the installer packages and dotnet-install).
        for reg in ["/etc/dotnet/install_location_x64", "/etc/dotnet/install_location"] {
            if let Ok(text) = prism_core::files::read_text_file(reg) {
                let t = text.trim_end_matches(['\n', '\r', ' ']);
                if !t.is_empty() {
                    roots.push(PathBuf::from(t));
                }
                break;
            }
        }
        for dir in
            ["/usr/share/dotnet", "/usr/lib/dotnet", "/usr/lib64/dotnet", "/opt/dotnet", "/usr/local/share/dotnet"]
        {
            roots.push(PathBuf::from(dir));
        }
        if let Some(home) = std::env::var_os("HOME").filter(|v| !v.is_empty()) {
            roots.push(PathBuf::from(home).join(".dotnet"));
        }
    }
    roots
}

/// `HKLM\SOFTWARE\dotnet\Setup\InstalledVersions\x64\InstallLocation` (32-bit registry view), read through
/// advapi32 loaded at run time.
#[cfg(windows)]
fn registered_install_location() -> Option<PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    type RegGetValueW = unsafe extern "system" fn(
        key: isize,
        sub_key: *const u16,
        value: *const u16,
        flags: u32,
        kind: *mut u32,
        data: *mut c_void,
        size: *mut u32,
    ) -> i32;
    const HKEY_LOCAL_MACHINE: isize = 0x8000_0002u32 as i32 as isize;
    const RRF_RT_REG_SZ: u32 = 0x0000_0002;
    const RRF_SUBKEY_WOW6432KEY: u32 = 0x0002_0000;

    // SAFETY: advapi32 is a system library; RegGetValueW has the declared signature and writes at most `size`
    // bytes into `buf`.
    unsafe {
        let lib = Library::new("advapi32.dll").ok()?;
        let get: libloading::Symbol<RegGetValueW> = lib.get(b"RegGetValueW\0").ok()?;
        let sub = host_str(r"SOFTWARE\dotnet\Setup\InstalledVersions\x64");
        let name = host_str("InstallLocation");
        let mut buf = vec![0u16; 1024];
        let mut size = (buf.len() * 2) as u32;
        let rc = get(
            HKEY_LOCAL_MACHINE,
            sub.as_ptr(),
            name.as_ptr(),
            RRF_RT_REG_SZ | RRF_SUBKEY_WOW6432KEY,
            std::ptr::null_mut(),
            buf.as_mut_ptr().cast(),
            &mut size,
        );
        if rc != 0 {
            return None;
        }
        let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        (len > 0).then(|| PathBuf::from(std::ffi::OsString::from_wide(&buf[..len])))
    }
}

/// Finds hostfxr of the newest installed .NET host. Mirrors the standard nethost lookup.
pub fn find_hostfxr() -> Option<PathBuf> {
    for root in dotnet_roots() {
        let fxr_dir = root.join("host").join("fxr");
        let Ok(entries) = std::fs::read_dir(&fxr_dir) else { continue };
        let mut best: Option<([i32; 3], PathBuf)> = None;
        for e in entries.flatten() {
            if !e.file_type().is_ok_and(|t| t.is_dir()) {
                continue;
            }
            let Some(v) = parse_version(&e.file_name().to_string_lossy()) else { continue };
            let lib = e.path().join(HOSTFXR_LIB);
            if !lib.exists() {
                continue;
            }
            if best.as_ref().is_none_or(|(bv, _)| v > *bv) {
                best = Some((v, lib));
            }
        }
        if let Some((_, lib)) = best {
            return Some(lib);
        }
    }
    None
}

/// The hosted CoreCLR and the managed function table.
#[derive(Default)]
pub struct ManagedRuntime {
    running: bool,
    api: Option<ManagedApi>,
    dir: PathBuf,
    /// The table handed to managed code (it copies it, but it is kept alive like the C++ global was).
    native: Option<Box<NativeApi>>,
}

impl ManagedRuntime {
    pub fn new() -> Self {
        Self::default()
    }

    /// Starts the runtime. `managed_dir` contains PrismEngine.dll and PrismEngine.runtimeconfig.json. Errors are
    /// logged and returned.
    pub fn start(&mut self, managed_dir: &Path, native_api: &NativeApi) -> Result<(), String> {
        if self.running {
            return Ok(());
        }
        let r = self.start_inner(managed_dir, native_api);
        if let Err(e) = &r {
            log_error!("{e}");
        }
        r
    }

    fn start_inner(&mut self, managed_dir: &Path, native_api: &NativeApi) -> Result<(), String> {
        self.dir = managed_dir.to_path_buf();
        let assembly = managed_dir.join("PrismEngine.dll");
        let runtime_config = managed_dir.join("PrismEngine.runtimeconfig.json");
        if !assembly.exists() || !runtime_config.exists() {
            return Err(format!("Managed runtime files not found in '{}'", managed_dir.display()));
        }

        // Locate hostfxr for the installed .NET runtime.
        let hostfxr_path =
            find_hostfxr().ok_or_else(|| format!("{HOSTFXR_LIB} not found. Is the .NET 10 runtime installed?"))?;
        // SAFETY: loading hostfxr runs its initializers, which have no preconditions.
        let lib = unsafe { Library::new(&hostfxr_path) }.map_err(|_| "Failed to load hostfxr".to_owned())?;
        // The CLR cannot be unloaded from a process: hostfxr stays loaded until exit.
        let lib: &'static Library = Box::leak(Box::new(lib));

        // SAFETY: the symbols are the documented hostfxr exports with these signatures.
        let (init_fn, get_delegate, close_fn) = unsafe {
            let init = lib.get::<InitForConfigFn>(b"hostfxr_initialize_for_runtime_config\0");
            let get = lib.get::<GetDelegateFn>(b"hostfxr_get_runtime_delegate\0");
            let close = lib.get::<CloseFn>(b"hostfxr_close\0");
            match (init, get, close) {
                (Ok(i), Ok(g), Ok(c)) => (*i, *g, *c),
                _ => return Err("hostfxr exports missing".to_owned()),
            }
        };

        let config = host_string(runtime_config.as_os_str());
        let mut ctx: *mut c_void = std::ptr::null_mut();
        // SAFETY: `config` is a NUL-terminated host string; `ctx` receives the handle.
        let rc = unsafe { init_fn(config.as_ptr(), std::ptr::null(), &mut ctx) };
        if rc < 0 || ctx.is_null() {
            if !ctx.is_null() {
                // SAFETY: closing the handle hostfxr returned.
                unsafe { close_fn(ctx) };
            }
            return Err(format!("hostfxr_initialize_for_runtime_config failed (0x{:08X})", rc as u32));
        }

        let mut load: *mut c_void = std::ptr::null_mut();
        // SAFETY: valid handle; `load` receives a function pointer.
        let rc = unsafe { get_delegate(ctx, HDT_LOAD_ASSEMBLY_AND_GET_FUNCTION_POINTER, &mut load) };
        // SAFETY: the handle is not used after this.
        unsafe { close_fn(ctx) };
        if rc != 0 || load.is_null() {
            return Err(format!("Failed to obtain load_assembly_and_get_function_pointer (0x{:08X})", rc as u32));
        }
        // SAFETY: hdt_load_assembly_and_get_function_pointer yields a function of this signature.
        let load: LoadAssemblyFn = unsafe { std::mem::transmute::<*mut c_void, LoadAssemblyFn>(load) };

        let asm = host_string(assembly.as_os_str());
        let type_name = host_str("PrismEngine.Interop.NativeEntry, PrismEngine");
        let method = host_str("Initialize");
        let mut init: *mut c_void = std::ptr::null_mut();
        // SAFETY: NUL-terminated host strings; `init` receives the [UnmanagedCallersOnly] entry point.
        let rc = unsafe {
            load(
                asm.as_ptr(),
                type_name.as_ptr(),
                method.as_ptr(),
                UNMANAGED_CALLERS_ONLY_METHOD,
                std::ptr::null_mut(),
                &mut init,
            )
        };
        if rc != 0 || init.is_null() {
            return Err(format!("Failed to bind managed entry point (0x{:08X})", rc as u32));
        }
        // SAFETY: NativeEntry.Initialize is `int Initialize(void* nativeApi, void* managedApi)`.
        let init: InitFn = unsafe { std::mem::transmute::<*mut c_void, InitFn>(init) };

        let native = Box::new(*native_api);
        let mut api = ManagedApi::new();
        // SAFETY: both tables are valid for the call; managed code copies `native` and fills `api`.
        let ok = unsafe { init(&*native, &mut api) };
        if ok == 0 {
            return Err("Managed initialization failed (interop version mismatch?)".to_owned());
        }
        self.native = Some(native);
        self.api = Some(api);
        self.running = true;
        log_info!("CoreCLR started (.NET managed layer loaded from '{}')", managed_dir.display());
        Ok(())
    }

    pub fn shutdown(&mut self) {
        if !self.running {
            return;
        }
        if let Some(f) = self.api.and_then(|a| a.shutdown) {
            // SAFETY: managed entry point without arguments.
            unsafe { f() };
        }
        self.api = None;
        self.running = false;
        // The CLR cannot be unloaded from a process; it stays resident until exit.
    }

    pub fn is_running(&self) -> bool {
        self.running
    }

    /// The managed function table (`None` until the runtime runs).
    pub fn api(&self) -> Option<&ManagedApi> {
        self.api.as_ref()
    }

    pub fn managed_dir(&self) -> &Path {
        &self.dir
    }
}
