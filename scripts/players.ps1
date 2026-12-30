# Usage: scripts/players.ps1 -Rid linux-x64|win-x64|web|web-mt [-Prefix <folder>] [-Config Release|Debug]
# Lays out <Prefix>/players/<rid>/ (default: dist/players/<rid>/): what the editor needs to build games for that OS
# from this one (see "Сборка игр под другую ОС" in docs/BUILD.md):
#   zengine-player(.exe)   the player of that OS
#   managed/               ZEngine.dll for its games, plain IL: the ReadyToRun one of the editor's own managed/ loads
#                          on the editor's OS only
#   dotnet/                its .NET runtime (Microsoft.NETCore.App.Runtime.<rid> from NuGet, laid out like an
#                          installation: host/fxr/<version>/, shared/Microsoft.NETCore.App/<version>/)
#   dxc/                   its shader compiler (DirectXShaderCompiler release from GitHub)
# The player of another OS is cross-compiled:
#   linux-x64 on Windows   cargo-zigbuild with zig as the linker (cargo install cargo-zigbuild; zig on PATH or
#                          pip install ziglang), against glibc 2.28 and link stubs of libasound.so.2 and libudev.so.1
#                          (the real libraries are loaded on the Linux machine)
#   win-x64 on Linux       the x86_64-pc-windows-gnu target with mingw-w64 (x86_64-w64-mingw32-gcc)
# -Rid web and -Rid web-mt lay out players/web/ and players/web-mt/ instead: zengine-player.js and zengine_player.wasm,
# the player for browsers (wasm32-unknown-emscripten with the Emscripten SDK of rust/.emsdk, see scripts/fetch-emsdk.ps1),
# dotnet/_framework/ (the player for games with C# scripts: .NET for browser-wasm (Mono) relinked with the engine as a
# static library, built with the .NET SDK of rust/.dotnet, see scripts/fetch-dotnet-wasm.ps1; without it this player is
# skipped). -Rid web-mt builds the multithreaded variant (SharedArrayBuffer /
# pthreads) in its own target dir (rust/target/web-mt) and obj folder (obj/mt/), installing nightly Rust (rust-src) and
# the .NET wasm-experimental workload automatically when missing. Web builds need no shader compiler.
param(
    [Parameter(Mandatory = $true)][ValidateSet("linux-x64", "win-x64", "web", "web-mt")][string]$Rid,
    [string]$Prefix = "",
    [ValidateSet("Release", "Debug")][string]$Config = "Release",
    [switch]$WithFrameworkIl
)

$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
if (-not $Prefix) { $Prefix = Join-Path $root "dist" }
$isWin = [System.Environment]::OSVersion.Platform -eq "Win32NT"
$hostRid = if ($isWin) { "win-x64" } else { "linux-x64" }
$out = Join-Path (Join-Path $Prefix "players") $Rid
$exe = if ($Rid -eq "win-x64") { "zengine-player.exe" } else { "zengine-player" }
$targetDir = if ($Config -eq "Release") { "dist" } else { "debug" }

if ($Rid -eq "web" -or $Rid -eq "web-mt") {
    $webMt = ($Rid -eq "web-mt")
    $emsdk = Join-Path $root "rust/.emsdk"
    # emcc.exe in Emscripten 6 (emcc.bat in 3.1.x), emcc on Linux.
    $emcc = @("emcc.exe", "emcc.bat", "emcc") | Where-Object { Test-Path (Join-Path $emsdk "upstream/emscripten/$_") }
    if (-not $emcc) {
        throw "The Emscripten SDK is not in rust/.emsdk: run scripts/fetch-emsdk.ps1"
    }
    $node = Get-ChildItem (Join-Path $emsdk "node") -Directory | Select-Object -First 1
    $python = Get-ChildItem (Join-Path $emsdk "python") -Directory | Select-Object -First 1
    $env:EMSDK = $emsdk
    $env:PATH = (@((Join-Path $emsdk "upstream/emscripten"), (Join-Path $node.FullName "bin"), $python.FullName) -join
        [IO.Path]::PathSeparator) + [IO.Path]::PathSeparator + $env:PATH
    # rustc (the linker) and cc-rs (C and C++ code such as ufbx and Basis Universal) call emcc.bat on Windows: give
    # them the compilers the SDK has.
    $env:CARGO_TARGET_WASM32_UNKNOWN_EMSCRIPTEN_LINKER = $emcc
    $env:CC_wasm32_unknown_emscripten = $emcc
    $env:AR_wasm32_unknown_emscripten = $emcc -replace "^emcc", "emar"
    $env:CXX_wasm32_unknown_emscripten = $emcc -replace "^emcc", "em++"
    $env:CFLAGS_wasm32_unknown_emscripten = if ($webMt) { "-msimd128 -pthread" } else { "-msimd128" }
    $env:CXXFLAGS_wasm32_unknown_emscripten = if ($webMt) { "-msimd128 -pthread" } else { "-msimd128" }
    $triple = "wasm32-unknown-emscripten"
    $cargoTargetRoot = if ($webMt) { Join-Path $root "rust/target/web-mt" } else { Join-Path $root "rust/target" }
    $targetDirArgs = if ($webMt) { @("--target-dir", $cargoTargetRoot) } else { @() }
    $prevRustflags = $env:CARGO_TARGET_WASM32_UNKNOWN_EMSCRIPTEN_RUSTFLAGS
    $cargoPrefix = @()
    $buildStd = @()
    try {
        if ($webMt) {
            $hasNightly = (& rustup toolchain list) | Where-Object { $_ -match "^nightly-" }
            $hasRustSrc = $false
            if ($hasNightly) {
                $hasRustSrc = (& rustup +nightly component list --installed) | Where-Object { $_ -like "rust-src*" }
            }
            if (-not $hasNightly -or -not $hasRustSrc) {
                Write-Host "=== Installing nightly Rust with rust-src (required for web-mt)"
                & rustup toolchain install nightly --component rust-src
                if ($LASTEXITCODE -ne 0) { throw "rustup toolchain install nightly --component rust-src failed" }
            }
            $cargoPrefix = @("+nightly")
            $buildStd = @("-Z", "build-std=std,panic_abort")
            $env:CARGO_TARGET_WASM32_UNKNOWN_EMSCRIPTEN_RUSTFLAGS = "-C target-feature=+simd128,+atomics,+bulk-memory,+mutable-globals -C link-arg=-pthread -C link-arg=-sPTHREAD_POOL_SIZE=4"
        }
        Write-Host "=== Web player ($triple, rid=$Rid)"
        Push-Location (Join-Path $root "rust")
        try {
            if ($Config -eq "Release") {
                $env:ZENGINE_BUILD_DIRTY = & (Join-Path $PSScriptRoot "build-dirty.ps1")
            }
            if (-not $webMt) {
                & rustup target add $triple
                if ($LASTEXITCODE -ne 0) { throw "rustup target add $triple failed" }
            }
            $cargoArgs = $cargoPrefix + @("build") + $buildStd + $targetDirArgs + @("-p", "zengine-player", "--target", $triple)
            if ($Config -eq "Release") { $cargoArgs += "--profile", "dist" }
            & cargo @cargoArgs
            if ($LASTEXITCODE -ne 0) { throw "cargo build failed" }
        } finally { $env:ZENGINE_BUILD_DIRTY = $null; Pop-Location }
        New-Item -ItemType Directory -Force $out | Out-Null
        foreach ($f in @("zengine-player.js", "zengine_player.wasm")) {
            Copy-Item -Force (Join-Path $cargoTargetRoot "$triple/$targetDir/$f") (Join-Path $out $f)
        }

        # The player with .NET: the engine as a static library, ZEngine.dll without Roslyn (-p:ZEngineWeb=true), and the
        # .NET runtime relinked with both by the wasm-tools workload.
        $dotnetRoot = Join-Path $root "rust/.dotnet"
        $dotnet = Join-Path $dotnetRoot $(if ($isWin) { "dotnet.exe" } else { "dotnet" })
        $mtPack = Join-Path $dotnetRoot "packs/Microsoft.NETCore.App.Runtime.Mono.multithread.browser-wasm"
        if ($webMt -and (-not (Test-Path $dotnet) -or -not (Test-Path $mtPack))) {
            Write-Host "=== Installing .NET wasm-experimental workload (required for web-mt)"
            & (Join-Path $PSScriptRoot "fetch-dotnet-wasm.ps1") -Threads
        }
        $hasMtPack = Test-Path $mtPack
        if (-not (Test-Path $dotnet)) {
            Write-Warning "No .NET SDK with wasm-tools in rust/.dotnet (scripts/fetch-dotnet-wasm.ps1): players/$Rid has no player for games with C# scripts"
        } elseif ($webMt -and -not $hasMtPack) {
            Write-Warning "No multithreaded Mono WASM pack in rust/.dotnet (run scripts/fetch-dotnet-wasm.ps1 -Threads): players/$Rid has no player for games with C# scripts"
        } else {
            Write-Host "=== Web player with .NET (rid=$Rid)"
            $tmp = Join-Path ([IO.Path]::GetTempPath()) ("zengine-web-" + [Guid]::NewGuid())
            Push-Location (Join-Path $root "rust")
            try {
                if ($Config -eq "Release") {
                $env:ZENGINE_BUILD_DIRTY = & (Join-Path $PSScriptRoot "build-dirty.ps1")
            }
                $cargoArgs = $cargoPrefix + @("rustc") + $buildStd + $targetDirArgs + @("-p", "zengine-player", "--lib", "--crate-type", "staticlib", "--target", $triple)
                if ($Config -eq "Release") { $cargoArgs += "--profile", "dist" }
                & cargo @cargoArgs
                if ($LASTEXITCODE -ne 0) { throw "cargo rustc (staticlib) failed" }
            } finally { $env:ZENGINE_BUILD_DIRTY = $null; Pop-Location }
            $env:DOTNET_ROOT = $dotnetRoot
            $env:DOTNET_MULTILEVEL_LOOKUP = "0"
            $env:DOTNET_CLI_TELEMETRY_OPTOUT = "1"
            # The workload's Emscripten cache is frozen, and the WebGPU port (--use-port=emdawnwebgpu) is not in it: link
            # with a copy of it next to the SDK, the port the Emscripten SDK already fetched put in (the link builds it).
            # Without its sanity.txt (the compiler's path on Microsoft's build machine) Emscripten keeps the copy instead of
            # clearing it.
            $sdkCache = Get-ChildItem (Join-Path $dotnetRoot "packs") -Directory -Filter "Microsoft.NET.Runtime.Emscripten.*.Cache.*" |
                ForEach-Object { Get-ChildItem $_.FullName -Directory } | Sort-Object Name | Select-Object -Last 1
            $emCache = Join-Path $dotnetRoot "emcache"
            if (-not (Test-Path (Join-Path $emCache "sysroot"))) {
                Copy-Item -Recurse -Force (Join-Path $sdkCache.FullName "tools/emscripten/cache") $emCache
                Remove-Item -Force (Join-Path $emCache "sanity.txt")
            }
            $sdkPorts = Join-Path $emsdk "upstream/emscripten/cache/ports"
            if (-not (Test-Path (Join-Path $emCache "ports/emdawnwebgpu")) -and (Test-Path (Join-Path $sdkPorts "emdawnwebgpu"))) {
                New-Item -ItemType Directory -Force (Join-Path $emCache "ports") | Out-Null
                Copy-Item -Recurse -Force (Join-Path $sdkPorts "emdawnwebgpu*") (Join-Path $emCache "ports")
            }
            # The wasm build compiles runtime.c again only when the source changes, not the table of native call signatures
            # it includes (wasm_m2n_invoke.g.h, made from NativeApi): with the old object a new signature aborts the game.
            # Drop the compiled objects, a few seconds to make again.
            $webObjRel = if ($webMt) { "obj/mt/" } else { "obj/" }
            $webObj = Join-Path $root "managed/ZEngine.Web/$webObjRel"
            if (Test-Path $webObj) {
                Get-ChildItem $webObj -Recurse -Filter *.o | Where-Object { $_.Directory.Parent.Name -eq "wasm" } |
                    Remove-Item -Force
            }
            try {
                & $dotnet build (Join-Path $root "managed/ZEngine/ZEngine.csproj") -c Release -p:ZEngineWeb=true `
                    -p:BaseIntermediateOutputPath=obj/web/ -o (Join-Path $tmp "zengine")
                if ($LASTEXITCODE -ne 0) { throw "dotnet build of ZEngine (web flavor) failed" }
                $nativeLib = Join-Path $cargoTargetRoot "$triple/$targetDir/libzengine_player.a"
                $publishArgs = @(
                    "publish", (Join-Path $root "managed/ZEngine.Web/ZEngine.Web.csproj"),
                    "-c", "Release", "-o", (Join-Path $tmp "publish"),
                    "-p:BaseIntermediateOutputPath=$webObjRel",
                    "-p:WasmCachePath=$emCache$([IO.Path]::DirectorySeparatorChar)",
                    "-p:ZEngineWebDll=$(Join-Path $tmp 'zengine/ZEngine.dll')",
                    "-p:ZEngineNativeLib=$nativeLib"
                )
                if ($webMt) { $publishArgs += "-p:ZEngineWebThreads=true" }
                & $dotnet @publishArgs
                if ($LASTEXITCODE -ne 0) { throw "dotnet publish of managed/ZEngine.Web failed" }
                $dotnetSubdir = if ($webMt) { "dotnet-mt" } else { "dotnet" }
                $webIlCandidates = @(
                    (Join-Path $tmp "publish/ZEngine.Web.dll"),
                    (Join-Path $root "managed/ZEngine.Web/$webObjRel/Release/net11.0/ZEngine.Web.dll"),
                    (Join-Path $root "managed/ZEngine.Web/bin/Release/net11.0/ZEngine.Web.dll")
                )
                $webIlDll = $webIlCandidates | Where-Object { Test-Path $_ } | Select-Object -First 1
                $zengineIlDll = Join-Path $tmp "zengine/ZEngine.dll"
                # Also next to the cargo target folder, where an editor run from rust/target finds it.
                foreach ($dir in @((Join-Path $out "dotnet"), (Join-Path $root "rust/target/$triple/$dotnetSubdir"))) {
                    if (Test-Path $dir) { Remove-Item -Recurse -Force $dir }
                    New-Item -ItemType Directory -Force $dir | Out-Null
                    Copy-Item -Recurse (Join-Path $tmp "publish/wwwroot/_framework") $dir
                    $ilDir = Join-Path $dir "il"
                    New-Item -ItemType Directory -Force $ilDir | Out-Null
                    if ($webIlDll) { Copy-Item -Force $webIlDll (Join-Path $ilDir "ZEngine.Web.dll") }
                    if (Test-Path $zengineIlDll) { Copy-Item -Force $zengineIlDll (Join-Path $ilDir "ZEngine.dll") }
                    if ($WithFrameworkIl) {
                        $packName = if ($webMt) { "Microsoft.NETCore.App.Runtime.Mono.multithread.browser-wasm" } else { "Microsoft.NETCore.App.Runtime.Mono.browser-wasm" }
                        $packVer = Get-ChildItem (Join-Path $dotnetRoot "packs/$packName") -Directory -ErrorAction SilentlyContinue | Sort-Object Name | Select-Object -Last 1
                        if ($packVer) {
                            $bwRoot = Join-Path $packVer.FullName "runtimes/browser-wasm"
                            $libDir = Get-ChildItem (Join-Path $bwRoot "lib") -Directory -ErrorAction SilentlyContinue | Sort-Object Name | Select-Object -Last 1
                            if ($libDir) { Copy-Item -Force (Join-Path $libDir.FullName "*.dll") $ilDir }
                            $natCore = Join-Path $bwRoot "native/System.Private.CoreLib.dll"
                            if (Test-Path $natCore) { Copy-Item -Force $natCore $ilDir }
                        }
                    }
                }
            } finally {
                if (Test-Path $tmp) { Remove-Item -Recurse -Force $tmp }
            }
        }
    } finally {
        $env:CARGO_TARGET_WASM32_UNKNOWN_EMSCRIPTEN_RUSTFLAGS = $prevRustflags
    }
    Write-Host ""
    Write-Host "players/$Rid ready: $out"
    return
}
$tmp = Join-Path ([IO.Path]::GetTempPath()) ("zengine-players-" + [Guid]::NewGuid())
New-Item -ItemType Directory -Force $tmp, $out | Out-Null

$DxcVersion = "v1.9.2609"
$DxcAsset = @{ "win-x64" = "dxc_2026_09_29.zip"; "linux-x64" = "linux_dxc_2026_09_28.x86_x64.tar.gz" }

function Need($cmd, $hint) {
    if (-not (Get-Command $cmd -ErrorAction SilentlyContinue)) { throw "'$cmd' not found. $hint" }
}

try {
    # ---- the player ----
    $cargoArgs = @("-p", "zengine-player")
    if ($Config -eq "Release") { $cargoArgs += "--profile", "dist" }
    $stamp = $isWin -and $Rid -eq "win-x64" -and $Config -eq "Release"
    if ($stamp) { $cargoArgs += "--features", "dist-stamp" }
    Push-Location (Join-Path $root "rust")
    try {
        $dirty = if ($Config -eq "Release") { & (Join-Path $PSScriptRoot "build-dirty.ps1") } else { "" }
        if (-not $stamp -and $Config -eq "Release") { $env:ZENGINE_BUILD_DIRTY = $dirty }
        if ($Rid -eq $hostRid) {
            Write-Host "=== Player for $Rid (this machine)"
            & cargo build @cargoArgs
            if ($LASTEXITCODE -ne 0) { throw "cargo build failed" }
            $built = Join-Path $root "rust/target/$targetDir/$exe"
        } elseif ($Rid -eq "linux-x64") {
            Write-Host "=== Player for linux-x64 (cargo-zigbuild)"
            $triple = "x86_64-unknown-linux-gnu"
            if (-not (Get-Command zig -ErrorAction SilentlyContinue)) {
                # zig from the ziglang pip package
                $zigDir = & python -c "import ziglang, os; print(os.path.dirname(ziglang.__file__))" 2>$null
                if ($LASTEXITCODE -ne 0 -or -not $zigDir) { throw "zig not found: put zig on PATH or run 'pip install ziglang'" }
                $env:PATH = $zigDir + [IO.Path]::PathSeparator + $env:PATH
            }
            & cargo zigbuild --help *> $null
            if ($LASTEXITCODE -ne 0) { throw "cargo-zigbuild not found: cargo install cargo-zigbuild" }
            & rustup target add $triple
            if ($LASTEXITCODE -ne 0) { throw "rustup target add $triple failed" }
            # Link stubs: every function the -sys crates declare, in libraries with the real sonames.
            # Skip regenerating when both stubs are already newer than Cargo.lock.
            $stubs = Join-Path $root "rust/target/zigbuild-stubs"
            New-Item -ItemType Directory -Force $stubs | Out-Null
            $lockTime = (Get-Item -LiteralPath (Join-Path $root "rust/Cargo.lock")).LastWriteTimeUtc
            $asoundSo = Join-Path $stubs "libasound.so"
            $udevSo = Join-Path $stubs "libudev.so"
            $needStubs = -not (Test-Path -LiteralPath $asoundSo) -or -not (Test-Path -LiteralPath $udevSo) -or
                ((Get-Item -LiteralPath $asoundSo).LastWriteTimeUtc -lt $lockTime) -or
                ((Get-Item -LiteralPath $udevSo).LastWriteTimeUtc -lt $lockTime)
            if ($needStubs) {
                $meta = & cargo metadata --format-version 1 --filter-platform $triple | ConvertFrom-Json
                foreach ($s in @(@{ Crate = "alsa-sys"; Lib = "asound"; Soname = "libasound.so.2" },
                                 @{ Crate = "libudev-sys"; Lib = "udev"; Soname = "libudev.so.1" })) {
                    $pkg = $meta.packages | Where-Object { $_.name -eq $s.Crate } | Select-Object -First 1
                    if (-not $pkg) { throw "$($s.Crate) is not in the dependency tree" }
                    $src = Join-Path (Split-Path -Parent $pkg.manifest_path) "src"
                    $names = Get-ChildItem $src -Recurse -Filter *.rs | Select-String -Pattern "pub fn (\w+)\s*\(" -AllMatches |
                        ForEach-Object { $_.Matches } | ForEach-Object { $_.Groups[1].Value } | Sort-Object -Unique
                    $c = Join-Path $stubs "lib$($s.Lib).c"
                    ($names | ForEach-Object { "void $_(void) {}" }) -join "`n" | Set-Content -Encoding ascii $c
                    & zig cc -target x86_64-linux-gnu.2.28 -shared -o (Join-Path $stubs "lib$($s.Lib).so") $c "-Wl,-soname,$($s.Soname)"
                    if ($LASTEXITCODE -ne 0) { throw "zig cc failed for the $($s.Lib) stub" }
                }
            }
            $stubPath = $stubs.Replace("\", "/")
            # (TOML literal strings: Windows PowerShell drops double quotes from native arguments)
            $overrides = @(
                "target.$triple.alsa.rustc-link-lib=['asound']", "target.$triple.alsa.rustc-link-search=['$stubPath']",
                "target.$triple.libudev.rustc-link-lib=['udev']", "target.$triple.libudev.rustc-link-search=['$stubPath']",
                "target.$triple.libudev.rustc-cfg=['hwdb']"
            )
            $configArgs = @()
            foreach ($o in $overrides) { $configArgs += "--config", $o }
            & cargo zigbuild @cargoArgs --target "$triple.2.28" @configArgs
            if ($LASTEXITCODE -ne 0) { throw "cargo zigbuild failed" }
            $built = Join-Path $root "rust/target/$triple/$targetDir/$exe"
        } else {
            Write-Host "=== Player for win-x64 (mingw-w64)"
            $triple = "x86_64-pc-windows-gnu"
            Need "x86_64-w64-mingw32-gcc" "Install mingw-w64 (Debian/Ubuntu: mingw-w64, Fedora: mingw64-gcc)."
            & rustup target add $triple
            if ($LASTEXITCODE -ne 0) { throw "rustup target add $triple failed" }
            & cargo build @cargoArgs --target $triple
            if ($LASTEXITCODE -ne 0) { throw "cargo build failed" }
            $built = Join-Path $root "rust/target/$triple/$targetDir/$exe"
        }
    } finally { $env:ZENGINE_BUILD_DIRTY = $null; Pop-Location }
    $copy = Copy-Item -Force $built (Join-Path $out $exe) -PassThru
    if ($stamp) {
        Push-Location (Join-Path $root "rust")
        try {
            $env:ZENGINE_BUILD_DIRTY = $dirty
            & cargo run --release -p zengine-build --features dist-stamp -- $copy.FullName
            if ($LASTEXITCODE -ne 0) { throw "Stamping Windows player failed" }
        } finally { $env:ZENGINE_BUILD_DIRTY = $null; Pop-Location }
    }

    # ---- ZEngine.dll, plain IL (Roslyn stays with the editor) ----
    Need "dotnet" "Install the .NET 11 SDK."
    Write-Host "=== Managed runtime for $Rid"
    $managed = Join-Path $out "managed"
    if (Test-Path $managed) { Remove-Item -Recurse -Force $managed }
    & dotnet build (Join-Path $root "managed/ZEngine/ZEngine.csproj") -c Release -o $managed --nologo -v:minimal
    if ($LASTEXITCODE -ne 0) { throw "dotnet build of ZEngine failed" }
    Get-ChildItem $managed -Recurse -Include "*.pdb", "Microsoft.CodeAnalysis*.dll" | Remove-Item -Force

    # ---- the .NET runtime: the version this machine's newest .NET 11 runtime has ----
    $dlCache = Join-Path $root "rust/target/tmp/downloads"
    New-Item -ItemType Directory -Force $dlCache | Out-Null
    $version = & dotnet --list-runtimes | ForEach-Object { if ($_ -match "^Microsoft\.NETCore\.App (11\.\d+\.\d+) ") { $Matches[1] } } |
        Sort-Object { [Version]$_ } | Select-Object -Last 1
    if (-not $version) { throw "no .NET 11 runtime installed (dotnet --list-runtimes)" }
    Write-Host "=== .NET runtime $version for $Rid"
    $id = "microsoft.netcore.app.runtime.$Rid"
    $pkgZip = Join-Path $dlCache "$id.$version.nupkg"
    if (-not (Test-Path -LiteralPath $pkgZip)) {
        $part = "$pkgZip.tmp"
        Invoke-WebRequest -UseBasicParsing -Uri "https://api.nuget.org/v3-flatcontainer/$id/$version/$id.$version.nupkg" -OutFile $part
        Move-Item -Force -LiteralPath $part -Destination $pkgZip
    }
    $pkg = Join-Path $tmp "pkg"
    Expand-Archive -Path $pkgZip -DestinationPath $pkg -Force
    $dotnet = Join-Path $out "dotnet"
    if (Test-Path $dotnet) { Remove-Item -Recurse -Force $dotnet }
    $fxr = Join-Path $dotnet "host/fxr/$version"
    $fw = Join-Path $dotnet "shared/Microsoft.NETCore.App/$version"
    New-Item -ItemType Directory -Force $fxr, $fw | Out-Null
    $hostfxr = if ($Rid -eq "win-x64") { "hostfxr.dll" } else { "libhostfxr.so" }
    Copy-Item (Join-Path $pkg "runtimes/$Rid/lib/net11.0/*") $fw
    Get-ChildItem (Join-Path $pkg "runtimes/$Rid/native") | ForEach-Object {
        Copy-Item $_.FullName $(if ($_.Name -eq $hostfxr) { $fxr } else { $fw })
    }
    Copy-Item (Join-Path $pkg "LICENSE.TXT") (Join-Path $dotnet "LICENSE.txt")
    Copy-Item (Join-Path $pkg "THIRD-PARTY-NOTICES.TXT") (Join-Path $dotnet "ThirdPartyNotices.txt")

    # ---- the shader compiler ----
    Write-Host "=== DXC $DxcVersion for $Rid"
    $asset = $DxcAsset[$Rid]
    $archive = Join-Path $dlCache "dxc-$DxcVersion-$asset"
    if (-not (Test-Path -LiteralPath $archive)) {
        $part = "$archive.tmp"
        Invoke-WebRequest -UseBasicParsing -Uri "https://github.com/microsoft/DirectXShaderCompiler/releases/download/$DxcVersion/$asset" -OutFile $part
        Move-Item -Force -LiteralPath $part -Destination $archive
    }
    $dxc = Join-Path $out "dxc"
    if (Test-Path $dxc) { Remove-Item -Recurse -Force $dxc }
    New-Item -ItemType Directory -Force $dxc | Out-Null
    if ($asset.EndsWith(".zip")) {
        Expand-Archive -Path $archive -DestinationPath $dxc -Force
    } else {
        & tar -xzf $archive -C $dxc
        if ($LASTEXITCODE -ne 0) { throw "tar failed for $asset" }
    }
} finally {
    Remove-Item -Recurse -Force $tmp -ErrorAction SilentlyContinue
}
Write-Host ""
Write-Host "players/$Rid ready: $out"
