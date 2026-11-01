# Installs the Emscripten SDK into rust/.emsdk for web builds (wasm32-unknown-emscripten).
# The version is the one .NET's browser-wasm runtime is built with (workload manifest
# microsoft.net.workload.emscripten.current), so the engine can later be linked into dotnet.native.wasm.
param([string]$Version = "3.1.56")

$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
$dest = Join-Path $root "rust\.emsdk"
if (-not (Test-Path (Join-Path $dest "emsdk.bat"))) {
    git clone --depth 1 https://github.com/emscripten-core/emsdk.git $dest
    if ($LASTEXITCODE -ne 0) { throw "git clone emsdk failed" }
}
Push-Location $dest
try {
    & .\emsdk.bat install $Version
    if ($LASTEXITCODE -ne 0) { throw "emsdk install $Version failed" }
    & .\emsdk.bat activate $Version
    if ($LASTEXITCODE -ne 0) { throw "emsdk activate $Version failed" }
} finally {
    Pop-Location
}
Write-Host "Emscripten $Version installed in $dest (scripts\players.ps1 -Rid web builds the web player with it)"
