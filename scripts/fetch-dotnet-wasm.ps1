# Installs a .NET SDK with the wasm-tools workload into rust/.dotnet: it builds the web player with C# scripts
# (managed/ZEngine.Web, scripts/players.ps1 -Rid web). A separate SDK, because installing a workload into the system's
# .NET (Program Files) needs administrator rights. The workload brings Emscripten 6.0.2 (.NET 11), the version
# scripts/fetch-emsdk.ps1 installs into rust/.emsdk: the engine and the .NET runtime are linked into one module.
param(
    [string]$Version = "11.0.100",
    [switch]$Threads
)

$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
$dest = Join-Path $root "rust\.dotnet"
$exe = Join-Path $dest $(if ($IsLinux -or $IsMacOS) { "dotnet" } else { "dotnet.exe" })
$installed = if (Test-Path $exe) { (& $exe --version) } else { "" }
if ($installed -notlike "$($Version.Split('.')[0]).*") {
    $installer = Join-Path ([IO.Path]::GetTempPath()) "dotnet-install.ps1"
    Invoke-WebRequest https://dot.net/v1/dotnet-install.ps1 -OutFile $installer -UseBasicParsing
    & $installer -Version $Version -InstallDir $dest -NoPath
    if (-not (Test-Path $exe)) { throw "dotnet-install did not install the SDK into $dest" }
}
$env:DOTNET_ROOT = $dest
$env:DOTNET_MULTILEVEL_LOOKUP = "0"
$env:DOTNET_CLI_TELEMETRY_OPTOUT = "1"
$workloads = @("wasm-tools")
if ($Threads) { $workloads += "wasm-experimental" }
& $exe workload install @workloads --skip-manifest-update
if ($LASTEXITCODE -ne 0) { throw "dotnet workload install $($workloads -join ' ') failed" }
Write-Host ".NET SDK $Version with $($workloads -join ', ') installed in $dest"
