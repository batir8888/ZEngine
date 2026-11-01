# Usage: scripts/dist.ps1 [-Config Release|Debug] [-Prefix <folder>] [-NoReadyToRun] [-Players linux-x64,win-x64,web]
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
#   players/web/    with -Players web: the browser players for web builds (zengine-player.js, zengine_player.wasm;
#                   dotnet/_framework/, the one with .NET for games with C# scripts)
param(
    [ValidateSet("Release", "Debug")][string]$Config = "Release",
    [string]$Prefix = "",
    [switch]$NoReadyToRun,
    [string[]]$Players = @()
)

$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
if (-not $Prefix) { $Prefix = Join-Path $root "dist" }
$isWin = [System.Environment]::OSVersion.Platform -eq "Win32NT"
$exe = if ($isWin) { ".exe" } else { "" }
$rid = if ($isWin) { "win-x64" } elseif ($IsMacOS) { "osx-arm64" } else { "linux-x64" }

Write-Host "=== Rust: zengine-editor, zengine-player, zengine ($Config)"
$cargoArgs = @("build", "-p", "zengine-editor", "-p", "zengine-player", "-p", "zengine-cli")
# Release uses the dist profile (fat LTO, see rust/Cargo.toml).
if ($Config -eq "Release") { $cargoArgs += "--profile", "dist" }
Push-Location (Join-Path $root "rust")
try {
    & cargo @cargoArgs
    if ($LASTEXITCODE -ne 0) { throw "cargo build failed" }
} finally { Pop-Location }
$target = Join-Path $root ("rust/target/" + $(if ($Config -eq "Release") { "dist" } else { "debug" }))

New-Item -ItemType Directory -Force $Prefix | Out-Null
foreach ($name in "zengine-editor", "zengine-player", "zengine") {
    Copy-Item -Force (Join-Path $target "$name$exe") $Prefix
}

Write-Host "=== Managed runtime (C# 14 / .NET 10)"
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
Copy-Item -Force (Join-Path $root "README.md"), (Join-Path $root "LICENSE-THIRD-PARTY.md") $Prefix

foreach ($p in ($Players | ForEach-Object { $_ -split "," } | Where-Object { $_ })) {
    & (Join-Path $PSScriptRoot "players.ps1") -Rid $p -Prefix $Prefix -Config $Config
}

Write-Host ""
Write-Host "dist ready: $Prefix"
