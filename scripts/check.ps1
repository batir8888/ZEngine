# Usage: scripts/check.ps1 [-Fast] [-Vulkan] [-Wasm] [-Linux] [-All] [-Strict] [-SkipTests]
# Unified verification script for ZEngine:
#   default      cargo fmt --check + clippy --workspace --all-targets + nextest (or cargo test)
#   -Fast        fmt + clippy only (no test execution)
#   -Vulkan      also runs zengine-render integration tests on Vulkan with validation layer (fails on any validation message)
#   -Wasm        also runs `cargo check -p zengine-player --target wasm32-unknown-emscripten` using rust/.emsdk
#   -Linux       also runs `cargo zigbuild check --workspace --all-targets --target x86_64-unknown-linux-gnu`
#   -All         enables -Vulkan, -Wasm and -Linux
#   -Strict      sets ZENGINE_STRICT_TESTS=1 (turns silent test SKIPs into failures)
#   -SkipTests   skips workspace tests (useful with -Wasm / -Linux)
param(
    [switch]$Fast,
    [switch]$Vulkan,
    [switch]$Wasm,
    [switch]$Linux,
    [switch]$All,
    [switch]$Strict,
    [switch]$SkipTests
)

$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
$rust = Join-Path $root "rust"

if ($All) {
    $Vulkan = $true
    $Wasm = $true
    $Linux = $true
}

function Step($title, [scriptblock]$body) {
    Write-Host ""
    Write-Host "=== $title" -ForegroundColor Cyan
    $sw = [Diagnostics.Stopwatch]::StartNew()
    & $body
    $sw.Stop()
    Write-Host ("--- OK ({0:N1}s): {1}" -f $sw.Elapsed.TotalSeconds, $title) -ForegroundColor Green
}

$prevStrict = $env:ZENGINE_STRICT_TESTS
if ($Strict) { $env:ZENGINE_STRICT_TESTS = "1" }

Push-Location $rust
try {
    Step "Formatting (cargo fmt --all -- --check)" {
        & cargo fmt --all -- --check
        if ($LASTEXITCODE -ne 0) { throw "cargo fmt check failed" }
    }

    # Start managed C# tests and ZEngine.dll build in parallel with clippy so nextest's managed.py
    # reuses the prebuilt directory via ZENGINE_PREBUILT_MANAGED_DIR without leaking ZENGINE_MANAGED_DIR
    # into non-CoreCLR tests like zengine-editor::it.
    $managedJob = $null
    $managedOut = Join-Path $rust "target/tmp/zengine-managed-nextest"
    $csTests = Join-Path $root "managed/ZEngine.Tests/ZEngine.Tests.csproj"
    $csLib = Join-Path $root "managed/ZEngine/ZEngine.csproj"
    $prevPrebuiltManaged = $env:ZENGINE_PREBUILT_MANAGED_DIR
    if (-not $Fast -and -not $SkipTests -and (Test-Path $csTests) -and (Get-Command dotnet -ErrorAction SilentlyContinue)) {
        $needManagedBuild = -not $env:ZENGINE_MANAGED_DIR -or -not (Test-Path (Join-Path $env:ZENGINE_MANAGED_DIR "ZEngine.dll"))
        $managedJob = Start-Job -ScriptBlock {
            param($testsProj, $libProj, $outDir, $buildLib)
            $env:DOTNET_CLI_TELEMETRY_OPTOUT = "1"
            $env:DOTNET_NOLOGO = "1"
            $testOut = & dotnet test $testsProj --nologo -v:minimal 2>&1
            $testCode = $LASTEXITCODE
            $buildOut = @()
            $buildCode = 0
            if ($testCode -eq 0 -and $buildLib -and (Test-Path $libProj)) {
                $buildOut = & dotnet build $libProj -c Release -o $outDir --nologo -v:minimal 2>&1
                $buildCode = $LASTEXITCODE
            }
            [PSCustomObject]@{
                TestCode  = $testCode
                TestOut   = ($testOut | Out-String)
                BuildCode = $buildCode
                BuildOut  = ($buildOut | Out-String)
            }
        } -ArgumentList $csTests, $csLib, $managedOut, $needManagedBuild
    }

    $hasNextest = $false
    & cargo nextest --version *> $null
    if ($LASTEXITCODE -eq 0) { $hasNextest = $true }

    try {
        Step "Clippy (cargo clippy --workspace --all-targets -- -D warnings)" {
            & cargo clippy --workspace --all-targets -- -D warnings
            if ($LASTEXITCODE -ne 0) { throw "cargo clippy failed" }
        }

        if (-not $Fast -and -not $SkipTests) {
            if ($managedJob) {
                Step "Managed C# unit tests & runtime build (started in parallel with clippy)" {
                    $res = Receive-Job -Job $managedJob -Wait
                    Remove-Job -Job $managedJob -Force
                    $managedJob = $null
                    if ($res.TestOut) { Write-Host $res.TestOut.TrimEnd() }
                    if ($res.TestCode -ne 0) { throw "dotnet test failed ($($res.TestCode))" }
                    if ($res.BuildOut) { Write-Host $res.BuildOut.TrimEnd() }
                    if ($res.BuildCode -ne 0) { throw "dotnet build of ZEngine failed ($($res.BuildCode))" }
                    if (-not $env:ZENGINE_MANAGED_DIR -and (Test-Path (Join-Path $managedOut "ZEngine.dll"))) {
                        $env:ZENGINE_PREBUILT_MANAGED_DIR = $managedOut
                    }
                }
            }
            if ($Strict) {
                Step "Build editor & player binaries for strict live CLI tests" {
                    & cargo build -p zengine-editor -p zengine-player
                    if ($LASTEXITCODE -ne 0) { throw "cargo build -p zengine-editor -p zengine-player failed" }
                }
            }
            if ($hasNextest) {
                Step "Workspace tests (cargo nextest run --workspace)" {
                    & cargo nextest run --workspace
                    if ($LASTEXITCODE -ne 0) { throw "cargo nextest failed" }
                }
            } else {
                Step "Workspace tests (cargo test --workspace)" {
                    & cargo test --workspace
                    if ($LASTEXITCODE -ne 0) { throw "cargo test failed" }
                }
            }
        }
    } finally {
        if ($managedJob) {
            Stop-Job -Job $managedJob -ErrorAction SilentlyContinue
            Remove-Job -Job $managedJob -Force -ErrorAction SilentlyContinue
        }
        $env:ZENGINE_PREBUILT_MANAGED_DIR = $prevPrebuiltManaged
    }

    if ($Vulkan) {
        Step "Render tests on Vulkan (validation strict)" {
            $prevBackend = $env:ZENGINE_OWN_BACKEND
            $prevDebug = $env:ZENGINE_VULKAN_DEBUG
            $prevVkStrict = $env:ZENGINE_VULKAN_STRICT
            try {
                $env:ZENGINE_OWN_BACKEND = "vulkan"
                $env:ZENGINE_VULKAN_DEBUG = "1"
                $env:ZENGINE_VULKAN_STRICT = "1"
                if ($hasNextest) {
                    & cargo nextest run --test-threads 6 -p zengine-render --test it -E 'not test(/^d3d12::/)'
                    if ($LASTEXITCODE -ne 0) { throw "Vulkan render tests failed" }
                    & cargo nextest run --test-threads 6 -p zengine-model --test it -E 'test(/^(styles|families|dynamics)::/)'
                    if ($LASTEXITCODE -ne 0) { throw "Vulkan model tests failed" }
                } else {
                    & cargo test -p zengine-render --test it -- --skip d3d12::
                    if ($LASTEXITCODE -ne 0) { throw "Vulkan render tests failed" }
                    & cargo test -p zengine-model --test it -- styles:: families:: dynamics::
                    if ($LASTEXITCODE -ne 0) { throw "Vulkan model tests failed" }
                }
            } finally {
                $env:ZENGINE_OWN_BACKEND = $prevBackend
                $env:ZENGINE_VULKAN_DEBUG = $prevDebug
                $env:ZENGINE_VULKAN_STRICT = $prevVkStrict
            }
        }
    }

    if ($Wasm) {
        Step "Web player check (wasm32-unknown-emscripten)" {
            $emsdk = Join-Path $rust ".emsdk"
            $emcc = @("emcc.exe", "emcc.bat", "emcc") | Where-Object { Test-Path (Join-Path $emsdk "upstream/emscripten/$_") } | Select-Object -First 1
            if (-not $emcc) {
                throw "Emscripten SDK not found in rust/.emsdk (run scripts/fetch-emsdk.ps1)"
            }
            $prevEmsdk = $env:EMSDK
            $prevPath = $env:PATH
            $prevCc = $env:CC_wasm32_unknown_emscripten
            $prevCxx = $env:CXX_wasm32_unknown_emscripten
            $prevAr = $env:AR_wasm32_unknown_emscripten
            try {
                $node = Get-ChildItem (Join-Path $emsdk "node") -Directory -ErrorAction SilentlyContinue | Select-Object -First 1
                $python = Get-ChildItem (Join-Path $emsdk "python") -Directory -ErrorAction SilentlyContinue | Select-Object -First 1
                $parts = @((Join-Path $emsdk "upstream/emscripten"))
                if ($node) { $parts += (Join-Path $node.FullName "bin") }
                if ($python) { $parts += $python.FullName }
                $env:EMSDK = $emsdk
                $env:PATH = ($parts -join [IO.Path]::PathSeparator) + [IO.Path]::PathSeparator + $env:PATH
                $env:CC_wasm32_unknown_emscripten = $emcc
                $env:CXX_wasm32_unknown_emscripten = $emcc -replace "^emcc", "em++"
                $env:AR_wasm32_unknown_emscripten = $emcc -replace "^emcc", "emar"
                & cargo check -p zengine-player --target wasm32-unknown-emscripten
                if ($LASTEXITCODE -ne 0) { throw "wasm32-unknown-emscripten check failed" }
            } finally {
                $env:EMSDK = $prevEmsdk
                $env:PATH = $prevPath
                $env:CC_wasm32_unknown_emscripten = $prevCc
                $env:CXX_wasm32_unknown_emscripten = $prevCxx
                $env:AR_wasm32_unknown_emscripten = $prevAr
            }
        }
    }

    if ($Linux) {
        Step "Linux cross-check (x86_64-unknown-linux-gnu)" {
            $triple = "x86_64-unknown-linux-gnu"
            $prevPath = $env:PATH
            try {
                if (-not (Get-Command zig -ErrorAction SilentlyContinue)) {
                    $zigDir = & python -c "import ziglang, os; print(os.path.dirname(ziglang.__file__))" 2>$null
                    if ($LASTEXITCODE -ne 0 -or -not $zigDir) { throw "zig not found: put zig on PATH or run 'pip install ziglang'" }
                    $env:PATH = $zigDir + [IO.Path]::PathSeparator + $env:PATH
                }
                if (-not (Get-Command cargo-zigbuild -ErrorAction SilentlyContinue)) {
                    throw "cargo-zigbuild not found: cargo install cargo-zigbuild"
                }
                $stubs = Join-Path $rust "target/zigbuild-stubs"
                New-Item -ItemType Directory -Force $stubs | Out-Null
                $stubPath = $stubs.Replace("\", "/")
                $overrides = @(
                    "target.$triple.alsa.rustc-link-lib=['asound']",
                    "target.$triple.alsa.rustc-link-search=['$stubPath']",
                    "target.$triple.libudev.rustc-link-lib=['udev']",
                    "target.$triple.libudev.rustc-link-search=['$stubPath']",
                    "target.$triple.libudev.rustc-cfg=['hwdb']"
                )
                $configArgs = @()
                foreach ($o in $overrides) { $configArgs += "--config", $o }
                & cargo-zigbuild check --workspace --all-targets --target $triple @configArgs
                if ($LASTEXITCODE -ne 0) { throw "Linux cross-check failed" }
            } finally {
                $env:PATH = $prevPath
            }
        }
    }
} finally {
    $env:ZENGINE_STRICT_TESTS = $prevStrict
    Pop-Location
}

Write-Host ""
Write-Host "All requested checks passed." -ForegroundColor Green
