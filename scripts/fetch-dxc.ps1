# Downloads Microsoft's DirectX Shader Compiler (with SPIR-V output) into rust/.dxc for the Rust renderer.
# The Windows SDK's dxc.exe is built without SPIR-V code generation, so the official GitHub release is used.
param([string]$Version = "v1.9.2609", [string]$Asset = "dxc_2026_09_29.zip")

$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
$dest = Join-Path $root "rust\.dxc"
$tmp = Join-Path ([IO.Path]::GetTempPath()) ("zengine-dxc-" + [Guid]::NewGuid())
New-Item -ItemType Directory -Force $tmp | Out-Null
$zip = Join-Path $tmp $Asset
Invoke-WebRequest -UseBasicParsing -Uri "https://github.com/microsoft/DirectXShaderCompiler/releases/download/$Version/$Asset" -OutFile $zip
New-Item -ItemType Directory -Force $dest | Out-Null
Expand-Archive -Path $zip -DestinationPath $dest -Force
Remove-Item -Recurse -Force $tmp
$exe = Join-Path $dest "bin\x64\dxc.exe"
$sig = Get-AuthenticodeSignature $exe
if ($sig.Status -ne "Valid") { throw "dxc.exe signature is $($sig.Status)" }
Write-Host "DXC $Version installed in $dest ($($sig.SignerCertificate.Subject))"
