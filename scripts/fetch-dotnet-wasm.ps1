# Installs a .NET SDK with the wasm-tools workload into rust/.dotnet: it builds the web player with C# scripts
# (managed/ZEngine.Web, scripts/players.ps1 -Rid web). A separate SDK, because installing a workload into the system's
# .NET (Program Files) needs administrator rights. The workload brings Emscripten 3.1.56, the version of rust/.emsdk.
param([string]$Version = "10.0.401")

$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
$dest = Join-Path $root "rust\.dotnet"
$exe = Join-Path $dest $(if ($IsLinux -or $IsMacOS) { "dotnet" } else { "dotnet.exe" })
if (-not (Test-Path $exe)) {
    $installer = Join-Path ([IO.Path]::GetTempPath()) "dotnet-install.ps1"
    Invoke-WebRequest https://dot.net/v1/dotnet-install.ps1 -OutFile $installer -UseBasicParsing
    & $installer -Version $Version -InstallDir $dest -NoPath
    if (-not (Test-Path $exe)) { throw "dotnet-install did not install the SDK into $dest" }
}
$env:DOTNET_ROOT = $dest
$env:DOTNET_MULTILEVEL_LOOKUP = "0"
$env:DOTNET_CLI_TELEMETRY_OPTOUT = "1"
& $exe workload install wasm-tools --skip-manifest-update
if ($LASTEXITCODE -ne 0) { throw "dotnet workload install wasm-tools failed" }
Write-Host ".NET SDK $Version with wasm-tools installed in $dest"
