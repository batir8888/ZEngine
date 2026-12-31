<#
.SYNOPSIS
    Captures a Windows ETW (WPR + xperf) CPU scheduler & context-switch trace for diagnosing rare
    Wait.FrameLimiter oversleep spikes.

.DESCRIPTION
    Starts Windows Performance Recorder (`wpr.exe`) with GeneralProfile + CPU profiles, runs either the
    provided command or waits `-DurationSeconds`, stops the trace into `Temp\frame_pacing.etl`, and
    exports a context-switch summary via `xperf.exe -a cswitch` to `Temp\frame_pacing_cswitch.txt`.

    Requires an elevated Administrator PowerShell session (Windows ETW kernel session requirement).

.EXAMPLE
    .\tools\bench\capture-frame-pacing-etw.ps1 -DurationSeconds 20 -OutDir .\Temp\Etw
.EXAMPLE
    .\tools\bench\capture-frame-pacing-etw.ps1 -Executable .\Temp\Dev\zengine-player.exe -Arguments @('--project', 'C:\path\to\game')
#>
[CmdletBinding()]
param(
    [string]$Executable = '',
    [string[]]$Arguments = @(),
    [int]$DurationSeconds = 15,
    [string]$OutDir = (Join-Path (Split-Path -Parent (Split-Path -Parent $PSScriptRoot)) 'Temp\Etw')
)

$ErrorActionPreference = 'Stop'

$principal = New-Object Security.Principal.WindowsPrincipal([Security.Principal.WindowsIdentity]::GetCurrent())
if (-not $principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
    Write-Error "ETW kernel tracing (wpr.exe) requires an elevated Administrator shell. Re-run this script from an Administrator PowerShell window."
    exit 1
}

$wpr = Get-Command wpr.exe -ErrorAction SilentlyContinue
if (-not $wpr) {
    Write-Error "wpr.exe was not found in PATH. Install Windows Performance Toolkit (Windows ADK)."
    exit 1
}

New-Item -ItemType Directory -Force -Path $OutDir | Out-Null
$etlPath = Join-Path $OutDir 'frame_pacing.etl'
$summaryPath = Join-Path $OutDir 'frame_pacing_cswitch.txt'

Write-Host "Starting ETW trace (GeneralProfile + CPU)..."
& $wpr.Source -start GeneralProfile -start CPU -filemode
if ($LASTEXITCODE -ne 0) {
    Write-Error "wpr.exe -start failed with exit code $LASTEXITCODE"
    exit $LASTEXITCODE
}

try {
    if ($Executable -ne '') {
        Write-Host "Running: $Executable $($Arguments -join ' ')"
        $proc = Start-Process -FilePath $Executable -ArgumentList $Arguments -PassThru -Wait
        Write-Host "Target exited with code $($proc.ExitCode)"
    } else {
        Write-Host "Recording for $DurationSeconds seconds..."
        Start-Sleep -Seconds $DurationSeconds
    }
} finally {
    Write-Host "Stopping ETW trace -> $etlPath"
    & $wpr.Source -stop $etlPath "ZEngine FrameLimiter scheduler diagnostics"
}

$xperf = Get-Command xperf.exe -ErrorAction SilentlyContinue
if ($xperf -and (Test-Path $etlPath)) {
    Write-Host "Exporting context-switch summary -> $summaryPath"
    & $xperf.Source -i $etlPath -o $summaryPath -a cswitch
    if ($LASTEXITCODE -eq 0) {
        Write-Host "Done. Inspect Wait.FrameLimiter spikes against cswitch ready/wait times in: $summaryPath"
    } else {
        Write-Warning "xperf.exe exited with code $LASTEXITCODE; raw trace is still available at $etlPath"
    }
} else {
    Write-Host "Done. Raw ETW trace saved to $etlPath (install xperf / WPA to analyze context switches)."
}
