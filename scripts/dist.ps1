# Usage: scripts/dist.ps1 [-Config Release|Debug] [-Prefix <folder>] [-NoReadyToRun] [-Fast]
#                         [-Players linux-x64,win-x64,web,web-mt]
# Builds the editor and the player and lays out a relocatable folder (default: dist/) the way the editor and the
# player look for their files next to the executable:
#   zengine-editor(.exe), zengine-player(.exe)   the Rust binaries
#   zengine(.exe)                                 the command line (zengine-cli)
#   managed/        ZEngine.dll and Roslyn (C# scripting; ReadyToRun-precompiled unless -NoReadyToRun)
#   managed/aot/    ZEngine.dll without Roslyn, for NativeAOT player builds
#   packages/       built-in packages
#   fonts/          DefaultFont.ttf (the default runtime UI font)
#   dxc/            the shader compiler (from rust/.dxc, see scripts/fetch-dxc.ps1)
#   players/<rid>/  with -Players: the player, .NET runtime and shader compiler of another OS, for building games
#                   for it from this editor (scripts/players.ps1)
#   players/web[-mt]/  with -Players web,web-mt: the browser players for web builds (zengine-player.js,
#                   zengine_player.wasm; dotnet/_framework/ for games with C# scripts)
param(
    [ValidateSet("Release", "Debug")][string]$Config = "Release",
    [string]$Prefix = "",
    [switch]$NoReadyToRun,
    [switch]$Fast,
    [string[]]$Players = @()
)

$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
if (-not $Prefix) { $Prefix = Join-Path $root "dist" }
$isWin = [System.Environment]::OSVersion.Platform -eq "Win32NT"
$exe = if ($isWin) { ".exe" } else { "" }
$rid = if ($isWin) { "win-x64" } elseif ($IsMacOS) { "osx-arm64" } else { "linux-x64" }

# A running editor can block a late copy after the player was already replaced but before stamping.
# Probe the actual destinations without truncating them, including when -Prefix is relative.
function Assert-DistributionExecutablesWritable {
    if (-not $isWin) { return }
    foreach ($name in "zengine-editor.exe", "zengine-player.exe", "zengine.exe") {
        $path = Join-Path $Prefix $name
        if (-not (Test-Path -LiteralPath $path)) { continue }
        $file = Get-Item -LiteralPath $path -Force
        try {
            [IO.File]::Open($file.FullName, "Open", "Write", "ReadWrite, Delete").Dispose()
        } catch {
            throw "Cannot replace '$($file.FullName)'. Close the program using it or choose another -Prefix. $($_.Exception.GetBaseException().Message)"
        }
    }
}

Assert-DistributionExecutablesWritable
Write-Host "=== Rust: zengine-editor, zengine-player, zengine ($Config$(if ($Fast) { ', fast' }))"
$rust = Join-Path $root "rust"
# Release: the player that ships in games gets fat LTO (profile dist), the editor and the command line plain release
# (no LTO: ~2s link vs ~5m15s thin LTO, frame delta within noise); the two profiles have separate target folders and
# locks, so both cargo runs go at once. -Fast builds the player with thin LTO (dist-thin) for trying a dist out rather
# than shipping games. Debug builds everything with the dev profile.
$builds = if ($Config -eq "Debug") {
    @{ "debug" = @("zengine-editor", "zengine-player", "zengine-cli") }
} elseif ($Fast) {
    @{ "dist-thin" = @("zengine-player"); "release" = @("zengine-editor", "zengine-cli") }
} else {
    @{ "dist" = @("zengine-player"); "release" = @("zengine-editor", "zengine-cli") }
}
# For Windows releases, git changes should only update the distribution copies, never invalidate player LTO.
$stamp = $isWin -and $Config -eq "Release"
$dirty = & (Join-Path $PSScriptRoot "build-dirty.ps1")
if (-not $stamp) { $env:ZENGINE_BUILD_DIRTY = $dirty }
$procs = foreach ($prof in $builds.Keys) {
    $cargoArgs = @("build") + ($builds[$prof] | ForEach-Object { "-p", $_ })
    if ($stamp) {
        $cargoArgs += "--features", "dist-stamp"
        if ($prof -eq "release") { $cargoArgs += "-p", "zengine-build" }
    }
    if ($prof -ne "debug") { $cargoArgs += "--profile", $prof }
    $p = Start-Process cargo -ArgumentList $cargoArgs -WorkingDirectory $rust -NoNewWindow -PassThru
    $null = $p.Handle # keeps ExitCode readable after the process exits
    $p
}
$env:ZENGINE_BUILD_DIRTY = $null
$procs | ForEach-Object { $_.WaitForExit() }
if ($procs | Where-Object { $_.ExitCode -ne 0 }) { throw "cargo build failed" }

# The editor may have started while Cargo was running. Check all three before copying the first.
Assert-DistributionExecutablesWritable
New-Item -ItemType Directory -Force $Prefix | Out-Null
$copies = foreach ($prof in $builds.Keys) {
    foreach ($package in $builds[$prof]) {
        $name = if ($package -eq "zengine-cli") { "zengine" } else { $package }
        Copy-Item -Force (Join-Path $rust "target/$prof/$name$exe") $Prefix -PassThru
    }
}
if ($stamp) {
    Push-Location $rust
    try {
        $env:ZENGINE_BUILD_DIRTY = $dirty
        & (Join-Path $rust "target/release/zengine-stamp.exe") $copies.FullName
        if ($LASTEXITCODE -ne 0) { throw "Stamping Windows executables failed" }
    } finally { $env:ZENGINE_BUILD_DIRTY = $null; Pop-Location }
}

Write-Host "=== Managed runtime (C# 15 / .NET 11)"
$managed = Join-Path $Prefix "managed"
if (Test-Path $managed) { Remove-Item -Recurse -Force $managed }
$csproj = Join-Path $root "managed/ZEngine/ZEngine.csproj"
$env:DOTNET_CLI_TELEMETRY_OPTOUT = "1"
$env:DOTNET_NOLOGO = "1"
if ($NoReadyToRun) {
    & dotnet build $csproj -c Release -o $managed --nologo -v:minimal
} else {
    & dotnet publish $csproj -c Release -r $rid --self-contained false -p:PublishReadyToRun=true -o $managed --nologo -v:minimal
}
if ($LASTEXITCODE -ne 0) { throw "dotnet failed" }
# The NativeAOT flavor builds into its own obj folder, so it does not disturb the regular build's restore.
& dotnet build $csproj -c Release -p:ZEngineAot=true -p:BaseIntermediateOutputPath=obj/aot/ -o (Join-Path $managed "aot") --nologo -v:minimal
if ($LASTEXITCODE -ne 0) { throw "dotnet failed (NativeAOT flavor)" }
Get-ChildItem $managed -Recurse -Filter *.pdb | Remove-Item -Force

Write-Host "=== Packages, fonts, shader compiler, docs"
$packages = Join-Path $Prefix "packages"
if (Test-Path $packages) { Remove-Item -Recurse -Force $packages }
Copy-Item -Recurse (Join-Path $root "packages") $packages
New-Item -ItemType Directory -Force (Join-Path $Prefix "fonts") | Out-Null
Copy-Item -Force (Join-Path $root "assets/fonts/Roboto-Medium.ttf") (Join-Path $Prefix "fonts/DefaultFont.ttf")
# The editor UI font (Inter) with its bold face and licence.
foreach ($f in "Inter-Regular.ttf", "Inter-SemiBold.ttf", "Inter-OFL.txt") {
    Copy-Item -Force (Join-Path $root "assets/fonts/$f") (Join-Path $Prefix "fonts/$f")
}
$dxc = Join-Path $root "rust/.dxc"
if (Test-Path $dxc) {
    $dxcOut = Join-Path $Prefix "dxc"
    if (Test-Path $dxcOut) { Remove-Item -Recurse -Force $dxcOut }
    Copy-Item -Recurse $dxc $dxcOut
} else {
    Write-Warning "rust/.dxc is missing (scripts/fetch-dxc.ps1): the editor and the player will look for DXC on PATH"
}
Copy-Item -Force (Join-Path $root "README.md"), (Join-Path $root "LICENSE"), (Join-Path $root "LICENSE-THIRD-PARTY.md") $Prefix

foreach ($p in ($Players | ForEach-Object { $_ -split "," } | Where-Object { $_ })) {
    & (Join-Path $PSScriptRoot "players.ps1") -Rid $p -Prefix $Prefix -Config $Config
}

Write-Host ""
Write-Host "dist ready: $Prefix"
& (Join-Path $Prefix "zengine$exe") version
