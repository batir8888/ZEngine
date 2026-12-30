//! HLSL -> DXIL / SPIR-V with DXC (Microsoft's open-source compiler): in-process via `dxcompiler.dll` on Windows
//! (zero temp files, binary `ID3D12ShaderReflection`), with external `dxc` CLI fallback where the DLL is absent.
//!
//! HLSL stays the engine's single shader language (built-in shaders, `.shader` assets, generated shader graph
//! code). DXC is looked up through `ZENGINE_DXC`, next to the executable (`dxc/bin/x64/dxc.exe`, `dxc/bin/dxc`,
//! `dxc/dxc`), in the workspace's `.dxc` folder for development builds, then on PATH. `ZENGINE_DXC=off` turns the
//! compiler off (a release player: only its precompiled shaders).
//!
//! D3D registers are moved into descriptor set 0 at fixed bases, so one bind group serves a draw:
//! `b<n>` -> binding `CB_BASE + n`, `t<n>` -> `SRV_BASE + n`, `s<n>` -> `SAMPLER_BASE + n`, `u<n>` -> `UAV_BASE + n`.

use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::Duration;

#[cfg(windows)]
mod inproc;

pub const CB_BASE: u32 = 0;
pub const MAX_CB_SLOTS: u32 = 16;
pub const SRV_BASE: u32 = 16;
pub const SAMPLER_BASE: u32 = 64;
pub const UAV_BASE: u32 = 96;

/// Shader stage profiles (shader model 6.0).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    Vertex,
    Fragment,
    Compute,
}

impl Stage {
    fn profile(self) -> &'static str {
        match self {
            Stage::Vertex => "vs_6_0",
            Stage::Fragment => "ps_6_0",
            Stage::Compute => "cs_6_0",
        }
    }

    fn profile_6_6(self) -> &'static str {
        match self {
            Stage::Vertex => "vs_6_6",
            Stage::Fragment => "ps_6_6",
            Stage::Compute => "cs_6_6",
        }
    }
}

fn is_bindless(defines: &[String]) -> bool {
    defines.iter().any(|d| d == "ZENGINE_BINDLESS" || d.starts_with("ZENGINE_BINDLESS="))
}

static DXC: LazyLock<PathBuf> = LazyLock::new(find_dxc);

/// DXC's flags of every DXIL compile (with `-T`, `-E` and the defines).
const DXIL_FLAGS: [&str; 3] = ["-HV", "2018", "-O3"];

/// What a stage's DXIL is made with besides its source, entry, stage and defines: the DXIL cache names it (see
/// `program::compile_dxil_cached`). Bump the number when [`compile_dxil_stage`] changes how it compiles.
pub fn dxil_stage_flavour() -> String {
    format!("{} globals-b15-1", DXIL_FLAGS.join(" "))
}

/// DXC runs of DXIL compiles in this process (a retry for `$Globals` counts too).
static DXIL_RUNS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

pub fn dxil_runs() -> usize {
    DXIL_RUNS.load(std::sync::atomic::Ordering::Relaxed)
}

fn find_dxc() -> PathBuf {
    // Web builds run no processes: only the build's precompiled shaders.
    if cfg!(target_os = "emscripten") {
        return PathBuf::new();
    }
    if let Ok(p) = std::env::var("ZENGINE_DXC") {
        if p.eq_ignore_ascii_case("off") {
            return PathBuf::new();
        }
        if Path::new(&p).is_file() {
            return p.into();
        }
    }
    let exe = if cfg!(windows) { "dxc.exe" } else { "dxc" };
    let arch = if cfg!(target_arch = "aarch64") { "arm64" } else { "x64" };
    let mut candidates = Vec::new();
    if let Some(dir) = std::env::current_exe().ok().and_then(|e| e.parent().map(Path::to_path_buf)) {
        candidates.push(dir.join("dxc").join("bin").join(arch).join(exe));
        candidates.push(dir.join("dxc").join("bin").join(exe));
        candidates.push(dir.join("dxc").join(exe));
    }
    // Development: the workspace keeps a DXC release in rust/.dxc (see scripts/fetch-dxc.ps1).
    let ws = Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("..").join(".dxc");
    candidates.push(ws.join("bin").join(arch).join(exe));
    candidates.push(ws.join("bin").join(exe));
    candidates.into_iter().find(|p| p.is_file()).unwrap_or_else(|| PathBuf::from(exe))
}

/// Why `entry` cannot be compiled when [`dxc_path`] is empty.
fn off_error(entry: &str) -> String {
    if cfg!(target_os = "emscripten") {
        format!("{entry}: web builds cannot compile shaders (only the build's precompiled ones)")
    } else {
        format!("{entry}: the shader compiler is off (ZENGINE_DXC=off)")
    }
}

/// The DXC executable in use (empty: compiling is off).
pub fn dxc_path() -> &'static Path {
    &DXC
}

/// Whether [`dxc_path`] leads to a DXC on this machine.
pub fn found() -> bool {
    let dxc = dxc_path();
    if dxc.as_os_str().is_empty() {
        return false;
    }
    #[cfg(windows)]
    if inproc::dll_next_to(dxc) {
        return true;
    }
    dxc.is_file() || std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d.join(dxc).is_file()))
}

/// Compiles `source` (with `#include`s already resolved) to SPIR-V words. `defines` are `NAME` or `NAME=VALUE`.
/// Errors carry DXC's diagnostics.
pub fn compile(source: &str, entry: &str, stage: Stage, defines: &[String]) -> Result<Vec<u32>, String> {
    let env = if is_bindless(defines) { "vulkan1.2" } else { "vulkan1.1" };
    compile_args(source, entry, stage, defines, &[], env)
}

/// Like [`compile`], with `-fspv-reflect`: the SPIR-V carries the HLSL semantics of the stage inputs
/// (UserSemantic decorations). Used only to map vertex inputs; naga does not read this flavour.
pub fn compile_reflect(source: &str, entry: &str, stage: Stage, defines: &[String]) -> Result<Vec<u32>, String> {
    let env = if is_bindless(defines) { "vulkan1.2" } else { "vulkan1.1" };
    compile_args(source, entry, stage, defines, &["-fspv-reflect"], env)
}

/// A compute kernel with ray queries to SPIR-V (Vulkan 1.2, SPV_KHR_ray_query).
pub fn compile_ray_query(source: &str, entry: &str, defines: &[String]) -> Result<Vec<u32>, String> {
    compile_ray_query_stage(source, entry, Stage::Compute, defines)
}

/// Inline ray queries are legal in graphics as well as compute stages and require the Vulkan 1.2 target.
pub fn compile_ray_query_stage(
    source: &str,
    entry: &str,
    stage: Stage,
    defines: &[String],
) -> Result<Vec<u32>, String> {
    compile_args(source, entry, stage, defines, &[], "vulkan1.2")
}

/// A compute kernel to DXIL (shader model 6.5: ray queries), with DXC's listing (its resource binding table).
/// Registers are DXC's own (space 0); dxil.dll next to DXC signs the code.
pub fn compile_dxil(source: &str, entry: &str, defines: &[String]) -> Result<(Vec<u8>, String), String> {
    dxil(source, entry, "cs_6_5", defines, &[])
}

/// A stage to DXIL (shader model 6.0) for the engine's own D3D12 backend (backlog G-1). The registers stay as the
/// HLSL writes them: the backend's root signature takes `b<n>` as it is. `$Globals` (variables outside a cbuffer)
/// goes to the last constant buffer slot, as in SPIR-V (`-fvk-bind-globals`).
pub fn compile_dxil_stage(source: &str, entry: &str, stage: Stage, defines: &[String]) -> Result<Vec<u8>, String> {
    dxil_stage(source, entry, stage, defines).map(|(code, _)| code)
}

/// [`compile_dxil_stage`] with DXC's listing (its resource binding table).
pub fn compile_dxil_stage_listed(
    source: &str,
    entry: &str,
    stage: Stage,
    defines: &[String],
) -> Result<(Vec<u8>, String), String> {
    dxil_stage(source, entry, stage, defines)
}

/// The register of DXC's reflection/listing that `$Globals` took, if the code has it.
pub fn globals_register(listing: &str) -> Option<u32> {
    cbuffers(listing).into_iter().find(|(name, _)| name == "$Globals").map(|(_, register)| register)
}

/// The cbuffers of DXC's reflection (`ZREFL1`) or CLI text listing with their `b` registers.
fn cbuffers(listing: &str) -> Vec<(String, u32)> {
    if let Some(Ok(regs)) = crate::dxil_reflect::prebuilt_registers(listing) {
        return regs.into_iter().filter_map(|(name, (class, reg))| (class == 'b').then_some((name, reg))).collect();
    }
    listing
        .lines()
        .filter_map(|line| {
            let cols: Vec<&str> = line.trim_start_matches(';').split_whitespace().collect();
            if cols.len() < 7 || cols[1] != "cbuffer" {
                return None;
            }
            Some((cols[0].to_owned(), cols[cols.len() - 2].strip_prefix("cb")?.split(',').next()?.parse().ok()?))
        })
        .collect()
}

/// Fast single-pass scan checking whether `source` declares any non-static, non-resource top-level variable outside
/// `cbuffer`/`struct` blocks (which DXC places into `$Globals`). Lets `dxil_stage` reserve `b0..b14` upfront so
/// shaders with `$Globals` compile in ONE DXC invocation instead of two (backlog G-17.3).
fn source_may_have_globals(source: &str) -> bool {
    let mut depth: i32 = 0;
    let mut in_block_comment = false;
    for raw_line in source.lines() {
        let mut line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with("//") {
            continue;
        }
        // Strip inline comments and track brace depth.
        let mut cleaned = String::with_capacity(line.len());
        let bytes = line.as_bytes();
        let mut i = 0;
        let start_depth = depth;
        while i < bytes.len() {
            if in_block_comment {
                if i + 1 < bytes.len() && bytes[i] == b'*' && bytes[i + 1] == b'/' {
                    in_block_comment = false;
                    i += 2;
                } else {
                    i += 1;
                }
                continue;
            }
            if i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'/' {
                break;
            }
            if i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'*' {
                in_block_comment = true;
                i += 2;
                continue;
            }
            let b = bytes[i];
            if b == b'{' {
                depth += 1;
            } else if b == b'}' {
                depth = (depth - 1).max(0);
            } else if depth == 0 {
                cleaned.push(b as char);
            }
            i += 1;
        }
        if start_depth != 0 || depth != 0 {
            continue;
        }
        line = cleaned.trim();
        if !line.ends_with(';') || line.contains('(') || line.contains(':') {
            continue;
        }
        let first = line.split_whitespace().next().unwrap_or("");
        // Top-level scalar/vector/matrix declaration outside `cbuffer`/`struct`/`static`/`groupshared`/`typedef`.
        if matches!(
            first,
            "float"
                | "float2"
                | "float3"
                | "float4"
                | "float2x2"
                | "float3x3"
                | "float4x4"
                | "float3x4"
                | "float4x3"
                | "half"
                | "half2"
                | "half3"
                | "half4"
                | "int"
                | "int2"
                | "int3"
                | "int4"
                | "uint"
                | "uint2"
                | "uint3"
                | "uint4"
                | "bool"
                | "bool2"
                | "bool3"
                | "bool4"
                | "min16float"
                | "min16float2"
                | "min16float3"
                | "min16float4"
                | "row_major"
                | "column_major"
                | "uniform"
        ) {
            return true;
        }
    }
    false
}

/// Returns true if `source` explicitly binds `cbuffer <name>` to `register(b<reg>)`.
fn source_binds_cbuffer_at(source: &str, name: &str, reg: u32) -> bool {
    let reg_pat = format!("b{reg}");
    for line in source.lines() {
        if let Some(after_cb) = line.find("cbuffer") {
            let rest = &line[after_cb + "cbuffer".len()..];
            let ident = rest.trim_start().split(|c: char| !c.is_ascii_alphanumeric() && c != '_').next().unwrap_or("");
            if ident == name && rest.contains("register") && rest.contains(&reg_pat) {
                return true;
            }
        }
    }
    false
}

/// Validates and checks `$Globals` register assignment on `listing` after compiling with `b0..last-1` reserved.
fn validate_reserved_listing(entry: &str, source: &str, listing: &str, last: u32) -> Result<(), String> {
    if globals_register(listing).is_none() {
        return Ok(());
    }
    let cbs = cbuffers(listing);
    if let Some((name, _)) = cbs.iter().find(|(name, reg)| name != "$Globals" && *reg == last) {
        if source_binds_cbuffer_at(source, name, last) {
            return Err(format!(
                "{entry}: cbuffer {name} uses register(b{last}), which is reserved for variables outside a cbuffer ($Globals)"
            ));
        }
        return Err(format!("{entry}: cbuffer {name} needs register(b<n>) next to variables outside a cbuffer"));
    }
    if let Some((name, _)) = cbs.iter().find(|(name, reg)| name != "$Globals" && *reg > last) {
        return Err(format!("{entry}: cbuffer {name} needs register(b<n>) next to variables outside a cbuffer"));
    }
    Ok(())
}

/// Appends unused `ZEngineReserved` declarations for `CB_BASE..last` so `-flegacy-resource-reservation` places
/// `$Globals` directly onto `b<last>` in a single DXC invocation.
fn with_reserved_slots(source: &str, last: u32) -> String {
    let mut reserved = format!("{source}\n");
    for b in CB_BASE..last {
        reserved += &format!("cbuffer ZEngineReserved{b} : register(b{b}) {{ float4 zengineReserved{b}; }};\n");
    }
    reserved
}

/// DXIL gives `$Globals` the first free `b` register (`cb2` next to `b0` and `b1`), which another stage of the same
/// program may use. When `source` declares top-level uniforms outside a cbuffer, we reserve `b0..b14` on the first
/// compile so `$Globals` lands directly on `b15` in ONE DXC invocation (falling back to a retry only if a macro
/// expanded a hidden global variable, backlog G-17.3).
fn dxil_stage(source: &str, entry: &str, stage: Stage, defines: &[String]) -> Result<(Vec<u8>, String), String> {
    let last = CB_BASE + MAX_CB_SLOTS - 1;
    let profile = if is_bindless(defines) { stage.profile_6_6() } else { stage.profile() };
    if source_may_have_globals(source) {
        let reserved = with_reserved_slots(source, last);
        let (code, listing) = dxil(&reserved, entry, profile, defines, &["-flegacy-resource-reservation"])?;
        validate_reserved_listing(entry, source, &listing, last)?;
        return Ok((code, listing));
    }
    let (code, listing) = dxil(source, entry, profile, defines, &[])?;
    let Some(g_reg) = globals_register(&listing) else {
        return Ok((code, listing));
    };
    if g_reg == last {
        return Ok((code, listing));
    }
    if let Some((name, _)) = cbuffers(&listing).into_iter().find(|(name, reg)| name != "$Globals" && *reg == last) {
        return Err(format!(
            "{entry}: cbuffer {name} uses register(b{last}), which is reserved for variables outside a cbuffer ($Globals)"
        ));
    }
    let reserved = with_reserved_slots(source, last);
    let (code, listing) = dxil(&reserved, entry, profile, defines, &["-flegacy-resource-reservation"])?;
    validate_reserved_listing(entry, source, &listing, last)?;
    Ok((code, listing))
}

pub(crate) fn dxil(
    source: &str,
    entry: &str,
    profile: &str,
    defines: &[String],
    extra: &[&str],
) -> Result<(Vec<u8>, String), String> {
    if dxc_path().as_os_str().is_empty() {
        return Err(off_error(entry));
    }
    DXIL_RUNS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    #[cfg(windows)]
    if let Some(res) = inproc::compile_dxil(source, entry, profile, defines, extra) {
        return res;
    }
    let dir = std::env::temp_dir().join("zengine-dxc");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let stem = format!("{}-dxil-{n}", std::process::id());
    let (hlsl, out, lst) =
        (dir.join(format!("{stem}.hlsl")), dir.join(format!("{stem}.dxil")), dir.join(format!("{stem}.txt")));
    std::fs::write(&hlsl, source).map_err(|e| e.to_string())?;
    let mut args = vec!["-T".to_owned(), profile.to_owned()];
    if !profile.starts_with("lib_") {
        args.extend(["-E".to_owned(), entry.to_owned()]);
    }
    args.extend(DXIL_FLAGS.iter().chain(extra).map(|s| s.to_string()));
    args.extend(defines.iter().map(|d| format!("-D{d}")));
    args.extend([
        "-Fo".into(),
        out.to_string_lossy().into_owned(),
        "-Fc".into(),
        lst.to_string_lossy().into_owned(),
        hlsl.to_string_lossy().into_owned(),
    ]);
    let mut cmd = std::process::Command::new(dxc_path());
    cmd.args(&args);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let result = run_with_timeout(cmd, Duration::from_secs(120));
    let _ = std::fs::remove_file(&hlsl);
    let result = result.map_err(|e| format!("cannot run {}: {e}", dxc_path().display()))?;
    let (code, listing) = (std::fs::read(&out), std::fs::read_to_string(&lst));
    let _ = std::fs::remove_file(&out);
    let _ = std::fs::remove_file(&lst);
    let diag = String::from_utf8_lossy(&result.stderr).replace(hlsl.to_string_lossy().as_ref(), "shader");
    match (code, listing) {
        (Ok(c), Ok(l)) if result.status.success() && !c.is_empty() => Ok((c, l)),
        _ => {
            Err(if diag.trim().is_empty() { format!("dxc failed ({})", result.status) } else { diag.trim().to_owned() })
        }
    }
}

fn compile_args(
    source: &str,
    entry: &str,
    stage: Stage,
    defines: &[String],
    extra: &[&str],
    env: &str,
) -> Result<Vec<u32>, String> {
    if dxc_path().as_os_str().is_empty() {
        return Err(off_error(entry));
    }
    #[cfg(windows)]
    if let Some(res) = inproc::compile_spirv(source, entry, stage, defines, extra, env) {
        return res;
    }
    let dir = std::env::temp_dir().join("zengine-dxc");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    // Unique names per call: compiles run on several threads.
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let stem = format!("{}-{n}", std::process::id());
    let hlsl = dir.join(format!("{stem}.hlsl"));
    let spv = dir.join(format!("{stem}.spv"));
    std::fs::write(&hlsl, source).map_err(|e| e.to_string())?;

    let mut args: Vec<String> = [
        "-spirv",
        "-T",
        stage.profile(),
        "-E",
        entry,
        &format!("-fspv-target-env={env}"),
        "-fvk-use-dx-layout",
        "-HV",
        "2018",
        "-O3",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    args.extend(
        [
            ("-fvk-b-shift", CB_BASE),
            ("-fvk-t-shift", SRV_BASE),
            ("-fvk-s-shift", SAMPLER_BASE),
            ("-fvk-u-shift", UAV_BASE),
        ]
        .into_iter()
        .flat_map(|(flag, base)| [flag.to_string(), base.to_string(), "0".to_string()]),
    );
    args.extend(["-fvk-bind-globals".into(), (CB_BASE + MAX_CB_SLOTS - 1).to_string(), "0".into()]);
    // No -fvk-invert-y: the Vulkan backend flips its viewport, so clip space stays +Y up like D3D's.
    args.extend(defines.iter().map(|d| format!("-D{d}")));
    args.extend(extra.iter().map(|s| s.to_string()));
    args.extend(["-Fo".into(), spv.to_string_lossy().into_owned(), hlsl.to_string_lossy().into_owned()]);

    let mut cmd = std::process::Command::new(dxc_path());
    cmd.args(&args);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let out = run_with_timeout(cmd, Duration::from_secs(120));
    let _ = std::fs::remove_file(&hlsl);
    let out = out.map_err(|e| format!("cannot run {}: {e}", dxc_path().display()))?;
    let bytes = std::fs::read(&spv);
    let _ = std::fs::remove_file(&spv);
    let diag = String::from_utf8_lossy(&out.stderr).replace(hlsl.to_string_lossy().as_ref(), "shader");
    match bytes {
        Ok(b) if out.status.success() && b.len() % 4 == 0 && !b.is_empty() => {
            Ok(b.as_chunks::<4>().0.iter().map(|w| u32::from_le_bytes([w[0], w[1], w[2], w[3]])).collect())
        }
        _ => Err(if diag.trim().is_empty() { format!("dxc failed ({})", out.status) } else { diag.trim().to_owned() }),
    }
}

/// Waits for `cmd` without `thread::sleep(2ms)` polling (backlog G-17.3): on Windows uses OS `WaitForSingleObject`
/// on the child handle with a temp stderr file for instant 0ms wakeup and deadlock-free diagnostics; elsewhere waits
/// directly via `wait_with_output`.
#[cfg(windows)]
fn run_with_timeout(mut cmd: std::process::Command, limit: Duration) -> std::io::Result<std::process::Output> {
    use std::os::windows::io::AsRawHandle;
    use std::process::Stdio;
    use windows::Win32::Foundation::{HANDLE, WAIT_OBJECT_0};
    use windows::Win32::System::Threading::WaitForSingleObject;

    static ERR_COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let err_path = std::env::temp_dir().join("zengine-dxc").join(format!(
        "{}-err-{}.txt",
        std::process::id(),
        ERR_COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    let err_file = std::fs::File::create(&err_path)?;
    let mut child = cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::from(err_file)).spawn()?;
    let timeout_ms = limit.as_millis().min(u32::MAX as u128 - 1) as u32;
    // SAFETY: `child` owns a valid Win32 process handle for the duration of this wait.
    let wait_res = unsafe { WaitForSingleObject(HANDLE(child.as_raw_handle()), timeout_ms) };
    if wait_res != WAIT_OBJECT_0 {
        let _ = child.kill();
    }
    let status = child.wait()?;
    let stderr = std::fs::read(&err_path).unwrap_or_default();
    let _ = std::fs::remove_file(&err_path);
    Ok(std::process::Output { status, stdout: Vec::new(), stderr })
}

#[cfg(not(windows))]
fn run_with_timeout(mut cmd: std::process::Command, limit: Duration) -> std::io::Result<std::process::Output> {
    use std::io::Read;
    use std::process::Stdio;
    let mut child = cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped()).spawn()?;
    let stderr_handle = child.stderr.take().map(|mut pipe| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = pipe.read_to_end(&mut buf);
            buf
        })
    });
    let status = match zengine_platform::os::wait_child_timeout(&mut child, Some(limit))? {
        Some(s) => s,
        None => {
            let _ = child.kill();
            child.wait()?
        }
    };
    let stderr = stderr_handle.and_then(|h| h.join().ok()).unwrap_or_default();
    Ok(std::process::Output { status, stdout: Vec::new(), stderr })
}
