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

function Get-Sha256Hex([string]$text) {
    $sha = [Security.Cryptography.SHA256]::Create()
    try {
        $bytes = [Text.Encoding]::UTF8.GetBytes($text)
        return ([BitConverter]::ToString($sha.ComputeHash($bytes)) -replace "-", "").ToLowerInvariant()
    } finally {
        $sha.Dispose()
    }
}

function Get-DirectorySignature([string]$dir) {
    if (-not (Test-Path -LiteralPath $dir)) { return "" }
    $base = (Resolve-Path -LiteralPath $dir).Path.TrimEnd("\", "/")
    $lines = Get-ChildItem -LiteralPath $base -Recurse -File | Sort-Object FullName | ForEach-Object {
        $rel = $_.FullName.Substring($base.Length).TrimStart("\", "/").Replace("\", "/")
        "$rel|$($_.Length)|$($_.LastWriteTimeUtc.Ticks)"
    }
    return Get-Sha256Hex ($lines -join "`n")
}

function Sync-DirectoryIfChanged([string]$src, [string]$dst) {
    if ((Test-Path -LiteralPath $dst) -and ((Get-DirectorySignature $src) -eq (Get-DirectorySignature $dst))) {
        return $false
    }
    if (Test-Path -LiteralPath $dst) { Remove-Item -Recurse -Force -LiteralPath $dst }
    Copy-Item -Recurse -LiteralPath $src -Destination $dst
    return $true
}

function Copy-FileIfChanged([string]$src, [string]$dst) {
    $s = Get-Item -LiteralPath $src
    if (Test-Path -LiteralPath $dst) {
        $d = Get-Item -LiteralPath $dst
        if ($d.Length -eq $s.Length -and $d.LastWriteTimeUtc -eq $s.LastWriteTimeUtc) { return }
    }
    Copy-Item -Force -LiteralPath $src -Destination $dst
}

function Get-ManagedInputSignature([string]$managedSrc, [string]$cargoToml, [string]$mode, [string]$targetRid) {
    $base = (Resolve-Path -LiteralPath $managedSrc).Path.TrimEnd("\", "/")
    $verMatch = [regex]::Match((Get-Content -Raw -LiteralPath $cargoToml), '(?m)^version\s*=\s*"([0-9]+\.[0-9]+\.[0-9]+)"')
    $engineVer = if ($verMatch.Success) { $verMatch.Groups[1].Value } else { "" }
    $lines = @("ver=$engineVer", "mode=$mode", "rid=$targetRid")
    $files = Get-ChildItem -LiteralPath $base -Recurse -File | Where-Object {
        $rel = $_.FullName.Substring($base.Length).TrimStart("\", "/").Replace("\", "/")
        ($rel -notmatch '(?:^|/)(?:obj|bin)/') -and ($_.Extension -in ".cs", ".csproj", ".props", ".targets")
    } | Sort-Object FullName
    foreach ($f in $files) {
        $rel = $f.FullName.Substring($base.Length).TrimStart("\", "/").Replace("\", "/")
        $lines += "$rel|$($f.Length)|$($f.LastWriteTimeUtc.Ticks)"
    }
    return Get-Sha256Hex ($lines -join "`n")
}

Assert-DistributionExecutablesWritable
New-Item -ItemType Directory -Force $Prefix | Out-Null
$fullPrefix = (Resolve-Path -LiteralPath $Prefix).Path
$rust = Join-Path $root "rust"

# Check whether managed C# outputs need rebuilding; when they do, run dotnet in parallel with Cargo.
$managed = Join-Path $fullPrefix "managed"
$csproj = Join-Path $root "managed/ZEngine/ZEngine.csproj"
$managedMode = if ($NoReadyToRun) { "IL" } else { "R2R" }
$managedSig = Get-ManagedInputSignature (Join-Path $root "managed/ZEngine") (Join-Path $rust "Cargo.toml") $managedMode $rid
$stampDir = Join-Path $rust "target/tmp/dist-stamps"
$managedStampFile = Join-Path $stampDir ("managed-" + (Get-Sha256Hex $fullPrefix.ToLowerInvariant()).Substring(0, 16) + ".stamp")
$managedUpToDate = (Test-Path -LiteralPath $managedStampFile) -and
    (([string](Get-Content -Raw -LiteralPath $managedStampFile)).Trim() -eq $managedSig) -and
    (Test-Path -LiteralPath (Join-Path $managed "ZEngine.dll")) -and
    (Test-Path -LiteralPath (Join-Path $managed "Microsoft.CodeAnalysis.CSharp.dll")) -and
    (Test-Path -LiteralPath (Join-Path $managed "aot/ZEngine.dll"))

$managedJob = $null
if (-not $managedUpToDate) {
    $managedJob = Start-Job -ScriptBlock {
        param($csprojPath, $outDir, $noR2R, $targetRid)
        $env:DOTNET_CLI_TELEMETRY_OPTOUT = "1"
        $env:DOTNET_NOLOGO = "1"
        if (Test-Path -LiteralPath $outDir) { Remove-Item -Recurse -Force -LiteralPath $outDir }
        if ($noR2R) {
            $out1 = & dotnet build $csprojPath -c Release -o $outDir --nologo -v:minimal 2>&1
        } else {
            $out1 = & dotnet publish $csprojPath -c Release -r $targetRid --self-contained false -p:PublishReadyToRun=true -o $outDir --nologo -v:minimal 2>&1
        }
        $code1 = $LASTEXITCODE
        $out2 = @()
        $code2 = 0
        if ($code1 -eq 0) {
            # The NativeAOT flavor builds into its own obj folder, so it does not disturb the regular build's restore.
            $out2 = & dotnet build $csprojPath -c Release -p:ZEngineAot=true -p:BaseIntermediateOutputPath=obj/aot/ -o (Join-Path $outDir "aot") --nologo -v:minimal 2>&1
            $code2 = $LASTEXITCODE
            if ($code2 -eq 0) {
                Get-ChildItem $outDir -Recurse -Filter *.pdb | Remove-Item -Force
            }
        }
        [PSCustomObject]@{
            Code1 = $code1
            Out1  = ($out1 | Out-String)
            Code2 = $code2
            Out2  = ($out2 | Out-String)
        }
    } -ArgumentList $csproj, $managed, [bool]$NoReadyToRun, $rid
}

try {
    Write-Host "=== Rust: zengine-editor, zengine-player, zengine ($Config$(if ($Fast) { ', fast' }))"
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
    # Debug builds keep ZENGINE_BUILD_DIRTY unset so they share the exact dev/test Cargo cache (I-5.1).
    $stamp = $isWin -and $Config -eq "Release"
    $dirty = if ($Config -eq "Release") { & (Join-Path $PSScriptRoot "build-dirty.ps1") } else { "" }
    if (-not $stamp -and $Config -eq "Release") { $env:ZENGINE_BUILD_DIRTY = $dirty }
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
    $copies = foreach ($prof in $builds.Keys) {
        foreach ($package in $builds[$prof]) {
            $name = if ($package -eq "zengine-cli") { "zengine" } else { $package }
            Copy-Item -Force (Join-Path $rust "target/$prof/$name$exe") $fullPrefix -PassThru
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

    if ($managedJob) {
        Write-Host "=== Managed runtime (C# 15 / .NET 11, started in parallel with Cargo)"
        $res = Receive-Job -Job $managedJob -Wait
        Remove-Job -Job $managedJob -Force
        $managedJob = $null
        if ($res.Out1) { Write-Host $res.Out1.TrimEnd() }
        if ($res.Code1 -ne 0) { throw "dotnet failed" }
        if ($res.Out2) { Write-Host $res.Out2.TrimEnd() }
        if ($res.Code2 -ne 0) { throw "dotnet failed (NativeAOT flavor)" }
        New-Item -ItemType Directory -Force $stampDir | Out-Null
        Set-Content -LiteralPath $managedStampFile -Value $managedSig -Encoding ascii
    } else {
        Write-Host "=== Managed runtime (C# 15 / .NET 11): up to date"
    }
} finally {
    if ($managedJob) {
        Stop-Job -Job $managedJob -ErrorAction SilentlyContinue
        Remove-Job -Job $managedJob -Force -ErrorAction SilentlyContinue
    }
}

Write-Host "=== Packages, fonts, shader compiler, docs"
$null = Sync-DirectoryIfChanged (Join-Path $root "packages") (Join-Path $fullPrefix "packages")
$fontsOut = Join-Path $fullPrefix "fonts"
New-Item -ItemType Directory -Force $fontsOut | Out-Null
Copy-FileIfChanged (Join-Path $root "assets/fonts/Roboto-Medium.ttf") (Join-Path $fontsOut "DefaultFont.ttf")
# The editor UI font (Inter) with its bold face and licence.
foreach ($f in "Inter-Regular.ttf", "Inter-SemiBold.ttf", "Inter-OFL.txt") {
    Copy-FileIfChanged (Join-Path $root "assets/fonts/$f") (Join-Path $fontsOut $f)
}
$dxc = Join-Path $root "rust/.dxc"
if (Test-Path $dxc) {
    $null = Sync-DirectoryIfChanged $dxc (Join-Path $fullPrefix "dxc")
} else {
    Write-Warning "rust/.dxc is missing (scripts/fetch-dxc.ps1): the editor and the player will look for DXC on PATH"
}
foreach ($doc in "README.md", "LICENSE", "LICENSE-THIRD-PARTY.md") {
    Copy-FileIfChanged (Join-Path $root $doc) (Join-Path $fullPrefix $doc)
}

foreach ($p in ($Players | ForEach-Object { $_ -split "," } | Where-Object { $_ })) {
    & (Join-Path $PSScriptRoot "players.ps1") -Rid $p -Prefix $fullPrefix -Config $Config
}

Write-Host ""
Write-Host "dist ready: $Prefix"
& (Join-Path $fullPrefix "zengine$exe") version
