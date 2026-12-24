# Usage: scripts/prune-target.ps1 [-MaxAgeDays 7] [-DryRun]
# Removes stale build artifacts older than -MaxAgeDays from rust/target/debug/{incremental,build,deps}
# without touching active files or wiping the entire target directory.
# Coordinate with other active sessions before pruning when sharing rust/target.
param(
    [int]$MaxAgeDays = 7,
    [switch]$DryRun
)

$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
$debugDir = Join-Path $root "rust/target/debug"
if (-not (Test-Path $debugDir)) {
    Write-Host "No rust/target/debug directory found."
    exit 0
}

$cutoff = (Get-Date).AddDays(-$MaxAgeDays)
$reclaimed = [int64]0
$count = 0

foreach ($sub in @("incremental", "build", "deps")) {
    $dir = Join-Path $debugDir $sub
    if (-not (Test-Path $dir)) { continue }
    $items = Get-ChildItem -Path $dir -Force -ErrorAction SilentlyContinue | Where-Object { $_.LastWriteTime -lt $cutoff }
    foreach ($item in $items) {
        $bytes = if ($item.PSIsContainer) {
            (Get-ChildItem -Path $item.FullName -Recurse -File -Force -ErrorAction SilentlyContinue | Measure-Object -Property Length -Sum).Sum
        } else {
            $item.Length
        }
        if (-not $bytes) { $bytes = 0 }
        $reclaimed += [int64]$bytes
        $count++
        if (-not $DryRun) {
            Remove-Item -Path $item.FullName -Recurse -Force -ErrorAction SilentlyContinue
        }
    }
}

$gb = $reclaimed / 1GB
$mode = if ($DryRun) { "[DryRun] Would prune" } else { "Pruned" }
Write-Host ("{0} {1} stale item(s) older than {2} day(s) ({3:N2} GB)." -f $mode, $count, $MaxAgeDays, $gb)
