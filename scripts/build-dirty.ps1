# Prints 1 when the sources the programs are built from (rust/, assets/) have uncommitted changes, otherwise nothing:
# the value of ZENGINE_BUILD_DIRTY for dist.ps1 and players.ps1, which marks the build id "+dirty"
# (rust/build-support/exe_info.rs).
$root = Split-Path -Parent $PSScriptRoot
if (Get-Command git -ErrorAction SilentlyContinue) {
    & git -C $root diff --quiet HEAD -- rust assets
    if ($LASTEXITCODE -eq 1 -or (& git -C $root ls-files --others --exclude-standard -- rust assets)) { "1" }
}
# git diff --quiet exits with 1 for "changed": not a failure of the caller.
$global:LASTEXITCODE = 0
