//! NativeAOT `GameAssembly` project generation, `dotnet publish`, and `aot/ZEngine.dll` freshness check.

use std::path::{Path, PathBuf};
use std::process::{Output, Stdio};

use zengine_core::log_info;

use super::{BUILD_CANCELLED, Target};

/// `dotnet` of an installed .NET SDK: in the .NET roots the runtime host searches, else on PATH.
pub(super) fn dotnet_sdk() -> Option<PathBuf> {
    let name = if cfg!(windows) { "dotnet.exe" } else { "dotnet" };
    let has_sdk = |exe: &Path| exe.is_file() && exe.parent().is_some_and(|d| d.join("sdk").is_dir());
    let path = std::env::var_os("PATH").unwrap_or_default();
    zengine_script::runtime::dotnet_roots()
        .into_iter()
        .chain(std::env::split_paths(&path))
        .map(|d| d.join(name))
        .find(|exe| has_sdk(exe))
}

/// The project NativeAOT compiles: no sources of its own, ZEngine (its NativeAOT flavor, which exports
/// `zengine_initialize`) and the script assemblies, all rooted (scripts are found through reflection), and with
/// `rd_xml` the runtime directives for the generic instantiations their fields use (`rd.xml` next to it).
pub(super) fn aot_project(rid: &str, zengine: &Path, scripts: &[PathBuf], rd_xml: bool, development: bool) -> String {
    let xml = |p: &Path| {
        p.to_string_lossy().replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
    };
    let mut refs = String::new();
    for dll in std::iter::once(zengine).chain(scripts.iter().map(PathBuf::as_path)) {
        let name = dll.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let name = xml(Path::new(&name));
        refs.push_str(&format!(
            "    <Reference Include=\"{name}\"><HintPath>{}</HintPath></Reference>\n    <TrimmerRootAssembly \
             Include=\"{name}\" />\n",
            xml(dll)
        ));
    }
    format!(
        r#"<Project Sdk="Microsoft.NET.Sdk">
  <!-- Written by the ZEngine editor for NativeAOT player builds (rewritten by every build). -->
  <PropertyGroup>
    <TargetFramework>net11.0</TargetFramework>
    <OutputType>Library</OutputType>
    <AssemblyName>GameAssembly</AssemblyName>
    <EnableDefaultItems>false</EnableDefaultItems>
    <PublishAot>true</PublishAot>
    <NativeLib>Shared</NativeLib>
    <RuntimeIdentifier>{rid}</RuntimeIdentifier>
    <InvariantGlobalization>true</InvariantGlobalization>
    <SatelliteResourceLanguages>en</SatelliteResourceLanguages>
    <JsonSerializerIsReflectionEnabledByDefault>true</JsonSerializerIsReflectionEnabledByDefault>
    <SuppressTrimAnalysisWarnings>true</SuppressTrimAnalysisWarnings>
    <NoWarn>$(NoWarn);IL2104;IL3053</NoWarn>
    <DebugType>{debug}</DebugType>
{isa}  </PropertyGroup>
  <ItemGroup>
{refs}    <UnmanagedEntryPointsAssembly Include="ZEngine" />
{rd}  </ItemGroup>
</Project>
"#,
        debug = if development { "portable" } else { "none" },
        // SSE4.2 and POPCNT (every x64 CPU since 2009): the math's Vector128 floor/round paths are hardware ones.
        isa = if rid.ends_with("x64") { "    <IlcInstructionSet>x86-64-v2</IlcInstructionSet>\n" } else { "" },
        rd = if rd_xml { "    <RdXmlFile Include=\"rd.xml\" />\n" } else { "" },
    )
}

/// Runs `cmd` to the end like `Command::output`, calling `tick` every 30 ms meanwhile (the progress window); None when
/// `tick` returned true (cancel): the process is killed.
pub(super) fn output_polled(
    cmd: &mut std::process::Command,
    tick: &mut dyn FnMut() -> bool,
) -> std::io::Result<Option<Output>> {
    use std::io::Read;
    let mut child = cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()?;
    let pipe = |p: Option<Box<dyn Read + Send>>| {
        std::thread::spawn(move || {
            let mut v = Vec::new();
            if let Some(mut p) = p {
                let _ = p.read_to_end(&mut v);
            }
            v
        })
    };
    let stdout = pipe(child.stdout.take().map(|p| Box::new(p) as Box<dyn Read + Send>));
    let stderr = pipe(child.stderr.take().map(|p| Box::new(p) as Box<dyn Read + Send>));
    loop {
        if let Some(status) = child.try_wait()? {
            let stdout = stdout.join().unwrap_or_default();
            let stderr = stderr.join().unwrap_or_default();
            return Ok(Some(Output { status, stdout, stderr }));
        }
        if tick() {
            let _ = child.kill();
            let _ = child.wait();
            return Ok(None);
        }
        std::thread::sleep(std::time::Duration::from_millis(30));
    }
}

/// Compiles ZEngine and the script assemblies with NativeAOT (`dotnet publish` in `dir`, with `dir/rd.xml` when it
/// is there): the game library and, in development builds, its symbols, as (file, name in `managed/`).
pub(super) fn publish_aot(
    target: Target,
    zengine: &Path,
    scripts: &[PathBuf],
    dir: &Path,
    development: bool,
    tick: &mut dyn FnMut() -> bool,
) -> Result<Vec<(PathBuf, String)>, String> {
    let dotnet = dotnet_sdk().ok_or(
        "NativeAOT needs the .NET 11 SDK (https://dot.net), and the platform linker: Visual Studio's \"Desktop \
         development with C++\" on Windows, clang or gcc on Linux",
    )?;
    let project = dir.join("GameAssembly.csproj");
    let publish = dir.join("publish");
    let _ = std::fs::remove_dir_all(&publish);
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let rd_xml = dir.join("rd.xml").is_file();
    zengine_core::files::write_text_file(&project, &aot_project(target.rid(), zengine, scripts, rd_xml, development))
        .map_err(|e| format!("{}: {e}", project.display()))?;
    let mut cmd = std::process::Command::new(&dotnet);
    cmd.arg("publish").arg(&project).args(["-c", "Release", "-nologo", "-v:minimal", "-o"]).arg(&publish);
    cmd.env("DOTNET_CLI_TELEMETRY_OPTOUT", "1").env("DOTNET_NOLOGO", "1").current_dir(dir);
    // The NativeAOT build finds MSVC's linker through vcvarsall.bat, which runs vswhere from PATH.
    if cfg!(windows)
        && let Some(pf) = std::env::var_os("ProgramFiles(x86)")
    {
        let installer = PathBuf::from(pf).join("Microsoft Visual Studio").join("Installer");
        let path = std::env::var_os("PATH").unwrap_or_default();
        let joined = std::env::join_paths(std::iter::once(installer).chain(std::env::split_paths(&path)));
        if let Ok(p) = joined {
            cmd.env("PATH", p);
        }
    }
    log_info!("Build: NativeAOT compile ({} publish {})", dotnet.display(), project.display());
    let out = output_polled(&mut cmd, tick).map_err(|e| format!("Cannot run {}: {e}", dotnet.display()))?;
    let Some(out) = out else { return Err(BUILD_CANCELLED.into()) };
    let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    let lib =
        if target == Target::Windows { zengine_script::AOT_LIBRARY_WINDOWS } else { zengine_script::AOT_LIBRARY_LINUX };
    if !out.status.success() || !publish.join(lib).is_file() {
        let mut errors: Vec<&str> = Vec::new();
        for l in text.lines().map(str::trim).filter(|l| l.contains("error")) {
            if !errors.contains(&l) && errors.len() < 20 {
                errors.push(l);
            }
        }
        let tail: Vec<&str> = text.lines().rev().take(30).collect::<Vec<_>>().into_iter().rev().collect();
        let detail = if errors.is_empty() { tail.join("\n") } else { errors.join("\n") };
        return Err(format!("NativeAOT compilation failed ({}):\n{detail}", project.display()));
    }
    let symbols = if target == Target::Windows { "GameAssembly.pdb" } else { "GameAssembly.so.dbg" };
    let mut files = vec![(publish.join(lib), lib.to_string())];
    if development && publish.join(symbols).is_file() {
        files.push((publish.join(symbols), symbols.to_string()));
    }
    Ok(files)
}

/// Rebuilds `<managed>/aot/ZEngine.dll` automatically when missing or older than `<managed>/ZEngine.dll`
/// (in a source checkout where `managed/ZEngine/ZEngine.csproj` is reachable), preventing stale NativeAOT
/// `TypeLoadException` mismatches after engine API updates.
pub(super) fn ensure_fresh_aot_zengine(managed: &Path, aot_zengine: &Path) -> Result<(), String> {
    let main_dll = managed.join("ZEngine.dll");
    let main_mtime = std::fs::metadata(&main_dll).and_then(|m| m.modified()).ok();
    let aot_mtime = std::fs::metadata(aot_zengine).and_then(|m| m.modified()).ok();
    let stale = match (main_mtime, aot_mtime) {
        (_, None) => true,
        (Some(m), Some(a)) => m > a + std::time::Duration::from_secs(2),
        (None, Some(_)) => false,
    };
    if !stale {
        return Ok(());
    }
    let csproj = managed
        .ancestors()
        .take(4)
        .map(|a| a.join("managed").join("ZEngine").join("ZEngine.csproj"))
        .find(|p| p.is_file());
    let Some(csproj) = csproj else {
        if aot_zengine.is_file() {
            return Err(format!(
                "NativeAOT: {} is older than {}; rebuild the AOT ZEngine.dll if scripts reference newly added APIs",
                aot_zengine.display(),
                main_dll.display()
            ));
        }
        return Ok(());
    };
    let aot_out = managed.join("aot");
    let _ = std::fs::create_dir_all(&aot_out);
    log_info!("Build: refreshing NativeAOT ZEngine.dll ({})", aot_zengine.display());
    let out = std::process::Command::new("dotnet")
        .arg("build")
        .arg(&csproj)
        .args(["-c", "Release", "-p:ZEngineAot=true", "-p:BaseIntermediateOutputPath=obj/aot/", "-o"])
        .arg(&aot_out)
        .args(["--nologo", "-v:minimal"])
        .output()
        .map_err(|e| format!("NativeAOT: failed to run `dotnet build` for AOT ZEngine.dll: {e}"))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        let stdout = String::from_utf8_lossy(&out.stdout);
        return Err(format!("NativeAOT: automatic rebuild of aot/ZEngine.dll failed:\n{stdout}{stderr}"));
    }
    Ok(())
}
