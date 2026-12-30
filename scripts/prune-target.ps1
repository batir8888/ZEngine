# Usage: scripts/prune-target.ps1 [-MaxAgeDays 7] [-KeepLatest 2] [-Profiles debug,release,dist,dist-thin]
#                                 [-IncludeCrossTargets] [-DryRun]
# Removes stale build artifacts older than -MaxAgeDays from rust/target/<profile>/{incremental,build,deps},
# supporting Cargo's two-level `build/<pkg>/<hash>` layout as well as legacy flat `build`/`deps` layouts.
# Keeps the newest -KeepLatest hashes per crate/package even when older than -MaxAgeDays so warm caches stay intact.
# Coordinate with other active sessions before pruning when sharing rust/target.
param(
    [int]$MaxAgeDays = 7,
    [int]$KeepLatest = 2,
    [string[]]$Profiles = @("debug", "release", "dist", "dist-thin"),
    [switch]$IncludeCrossTargets,
    [switch]$DryRun
)

$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
$targetRoot = Join-Path $root "rust/target"
if (-not (Test-Path -LiteralPath $targetRoot)) {
    Write-Host "No rust/target directory found."
    exit 0
}

$cutoff = (Get-Date).AddDays(-$MaxAgeDays)
$reclaimed = [int64]0
$count = 0

function Get-TreeStats([IO.FileSystemInfo]$item) {
    if (-not $item.PSIsContainer) {
        return [PSCustomObject]@{ Bytes = [int64]$item.Length; LastWrite = $item.LastWriteTime }
    }
    $bytes = [int64]0
    $newest = $item.LastWriteTime
    foreach ($f in Get-ChildItem -LiteralPath $item.FullName -Recurse -File -Force -ErrorAction SilentlyContinue) {
        $bytes += $f.Length
        if ($f.LastWriteTime -gt $newest) { $newest = $f.LastWriteTime }
    }
    return [PSCustomObject]@{ Bytes = $bytes; LastWrite = $newest }
}

function Prune-GroupedEntries($entries) {
    $ordered = $entries | Sort-Object LastWrite -Descending
    $idx = 0
    foreach ($e in $ordered) {
        $idx++
        if ($idx -le $KeepLatest) { continue }
        if ($e.LastWrite -ge $cutoff) { continue }
        $script:reclaimed += $e.Bytes
        $script:count++
        if (-not $DryRun) {
            Remove-Item -LiteralPath $e.Path -Recurse -Force -ErrorAction SilentlyContinue
        }
    }
}

$profileRoots = @()
foreach ($p in ($Profiles | ForEach-Object { $_ -split "," } | Where-Object { $_ })) {
    $d = Join-Path $targetRoot $p
    if (Test-Path -LiteralPath $d) { $profileRoots += $d }
}
if ($IncludeCrossTargets) {
    foreach ($triple in @("x86_64-unknown-linux-gnu", "wasm32-unknown-emscripten", "web-mt")) {
        $base = Join-Path $targetRoot $triple
        if (-not (Test-Path -LiteralPath $base)) { continue }
        foreach ($p in ($Profiles | ForEach-Object { $_ -split "," } | Where-Object { $_ })) {
            $d = Join-Path $base $p
            if (Test-Path -LiteralPath $d) { $profileRoots += $d }
        }
        $sub = Join-Path $base "wasm32-unknown-emscripten"
        if (Test-Path -LiteralPath $sub) {
            foreach ($p in ($Profiles | ForEach-Object { $_ -split "," } | Where-Object { $_ })) {
                $d = Join-Path $sub $p
                if (Test-Path -LiteralPath $d) { $profileRoots += $d }
            }
        }
    }
}

foreach ($profDir in $profileRoots) {
    # 1. incremental/<crate-hash>
    $incDir = Join-Path $profDir "incremental"
    if (Test-Path -LiteralPath $incDir) {
        $groups = @{}
        foreach ($item in Get-ChildItem -LiteralPath $incDir -Directory -Force -ErrorAction SilentlyContinue) {
            $key = ($item.Name -replace '-[^-]+$', '')
            $st = Get-TreeStats $item
            if (-not $groups.ContainsKey($key)) { $groups[$key] = @() }
            $groups[$key] += [PSCustomObject]@{ Path = $item.FullName; Bytes = $st.Bytes; LastWrite = $st.LastWrite }
        }
        foreach ($g in $groups.Values) { Prune-GroupedEntries $g }
    }

    # 2. build/<pkg>/<hash> (Cargo 1.101+ fine-grained layout) or legacy flat build/<pkg-hash>
    $buildDir = Join-Path $profDir "build"
    if (Test-Path -LiteralPath $buildDir) {
        $legacyGroups = @{}
        foreach ($pkg in Get-ChildItem -LiteralPath $buildDir -Directory -Force -ErrorAction SilentlyContinue) {
            $hashDirs = @(Get-ChildItem -LiteralPath $pkg.FullName -Directory -Force -ErrorAction SilentlyContinue |
                Where-Object { $_.Name -match '^[0-9a-f]{16}$' })
            if ($hashDirs.Count -gt 0) {
                $entries = foreach ($h in $hashDirs) {
                    $st = Get-TreeStats $h
                    [PSCustomObject]@{ Path = $h.FullName; Bytes = $st.Bytes; LastWrite = $st.LastWrite }
                }
                Prune-GroupedEntries $entries
            } else {
                $key = ($pkg.Name -replace '-[0-9a-f]{16}$', '')
                $st = Get-TreeStats $pkg
                if (-not $legacyGroups.ContainsKey($key)) { $legacyGroups[$key] = @() }
                $legacyGroups[$key] += [PSCustomObject]@{ Path = $pkg.FullName; Bytes = $st.Bytes; LastWrite = $st.LastWrite }
            }
        }
        foreach ($g in $legacyGroups.Values) { Prune-GroupedEntries $g }
    }

    # 3. legacy deps/
    $depsDir = Join-Path $profDir "deps"
    if (Test-Path -LiteralPath $depsDir) {
        foreach ($item in Get-ChildItem -LiteralPath $depsDir -Force -ErrorAction SilentlyContinue | Where-Object { $_.LastWriteTime -lt $cutoff }) {
            $st = Get-TreeStats $item
            $reclaimed += $st.Bytes
            $count++
            if (-not $DryRun) {
                Remove-Item -LiteralPath $item.FullName -Recurse -Force -ErrorAction SilentlyContinue
            }
        }
    }
}

$gb = $reclaimed / 1GB
$mode = if ($DryRun) { "[DryRun] Would prune" } else { "Pruned" }
Write-Host ("{0} {1} stale item(s) older than {2} day(s), keeping {3} latest per crate ({4:N2} GB)." -f $mode, $count, $MaxAgeDays, $KeepLatest, $gb)
