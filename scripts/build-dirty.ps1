# Prints 1 when what a distribution is built from (rust/, assets/, managed/, packages/) has uncommitted changes,
# otherwise nothing. The value of ZENGINE_BUILD_DIRTY for dist.ps1 and players.ps1, which marks the build id "+dirty"
# (rust/build-support/exe_info.rs).
$root = Split-Path -Parent $PSScriptRoot
if (Get-Command git -ErrorAction SilentlyContinue) {
    $paths = "rust", "assets", "managed", "packages"
    & git -C $root diff --quiet HEAD -- $paths
    if ($LASTEXITCODE -eq 1 -or (& git -C $root ls-files --others --exclude-standard -- $paths)) { "1" }
}
# git diff --quiet exits with 1 for "changed": not a failure of the caller.
$global:LASTEXITCODE = 0
