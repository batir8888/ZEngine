@echo off
rem Usage: scripts\bench.cmd [label] [quick]
rem Builds the Rust editor, player and benchmark project generator (cargo --release, rust\target\release) and the
rem managed runtime, runs the benchmark suite and writes JSON results to build\bench\<label>\ (label defaults to the
rem current commit). Compare two runs with: python tools\bench\compare.py build\bench\<old> build\bench\<new>
rem "quick" measures fewer frames (for smoke-checking the suite itself).
rem ZENGINE_BENCH_PROFILE=dist measures another cargo profile (default release), e.g. to weigh dist LTO settings.
rem Player and editor run headless (no window shown, no swap chain: offscreen rendering, Present paces the GPU).
rem They follow the list of graphics APIs (the engine's own Direct3D 12 first); WGPU_BACKEND=dx12 measures wgpu.
setlocal EnableDelayedExpansion
set "ROOT=%~dp0.."
set "RUST=%ROOT%\rust"
set "PROFILE=%ZENGINE_BENCH_PROFILE%"
if "%PROFILE%"=="" set "PROFILE=release"
set "BIN=%RUST%\target\%PROFILE%"
set "EDITOR=%BIN%\zengine-editor.exe"
set "LABEL=%~1"
if "%LABEL%"=="" for /f %%i in ('git -C "%ROOT%" rev-parse --short HEAD') do set "LABEL=%%i"
set "FRAMES=600"
set "WARMUP=120"
set "EFRAMES=300"
if /i "%~2"=="quick" (set "FRAMES=60" & set "WARMUP=30" & set "EFRAMES=60")
set "OUT=%ROOT%\build\bench\%LABEL%"
set "PROJ=%ROOT%\build\bench\project"
if exist "%OUT%" rmdir /s /q "%OUT%"
mkdir "%OUT%"

echo === Building editor, player and generator (%PROFILE%)
pushd "%RUST%"
cargo build --profile %PROFILE% -p zengine-editor -p zengine-player -p zengine-bench
if errorlevel 1 (popd & exit /b 1)
popd
echo === Building the managed runtime
rem ReadyToRun like the shipped editor: startup and first-compile numbers depend on it.
set "DOTNET_CLI_TELEMETRY_OPTOUT=1"
set "DOTNET_NOLOGO=1"
dotnet publish "%ROOT%\managed\ZEngine\ZEngine.csproj" -c Release -r win-x64 --self-contained false -p:PublishReadyToRun=true -o "%BIN%\managed" --nologo -v:minimal || exit /b 1
set "ZENGINE_MANAGED_DIR=%BIN%\managed"
rem The default UI font next to the executables, as in a dist folder (UI-heavy scenes measure text with it).
if not exist "%BIN%\fonts" mkdir "%BIN%\fonts"
copy /y "%ROOT%\assets\fonts\Roboto-Medium.ttf" "%BIN%\fonts\DefaultFont.ttf" >nul || exit /b 1

echo === Generating the benchmark project
"%BIN%\zengine-bench-gen.exe" "%PROJ%" || exit /b 1
echo === Building the player
"%EDITOR%" --project "%PROJ%" --build "%PROJ%\Build" || exit /b 1

echo === Player
for %%s in (Meshes5k Scripts2k Skinned50 Physics500 TwoD UIHeavy BigWorld Textures100 Anim200 Physics2D500) do (
  "%PROJ%\Build\ZEngineBench.exe" --headless --scene Assets/Scenes/%%s.scene --bench "%OUT%\player-%%s.json" --frames %FRAMES% --warmup %WARMUP%
  if errorlevel 1 echo FAILED: player %%s
)

echo === Editor
"%EDITOR%" --headless --project "%PROJ%" --scene Assets/Scenes/Meshes5k.scene --bench "%OUT%\editor-Meshes5k-edit.json" --frames %EFRAMES% --warmup %WARMUP%
"%EDITOR%" --headless --project "%PROJ%" --scene Assets/Scenes/Meshes5k.scene --select Mesh100 --focus Inspector --bench "%OUT%\editor-Meshes5k-selected.json" --frames %EFRAMES% --warmup %WARMUP%
"%EDITOR%" --headless --project "%PROJ%" --scene Assets/Scenes/UIHeavy.scene --bench "%OUT%\editor-UIHeavy-edit.json" --frames %EFRAMES% --warmup %WARMUP%
"%EDITOR%" --headless --project "%PROJ%" --scene Assets/Scenes/Scripts2k.scene --play --bench "%OUT%\editor-Scripts2k-play.json" --frames %EFRAMES% --warmup %WARMUP%
rem Scene view hidden behind the Game tab (a hidden view should cost nothing)
"%EDITOR%" --headless --project "%PROJ%" --scene Assets/Scenes/Meshes5k.scene --focus Game --bench "%OUT%\editor-Meshes5k-gameTab.json" --frames %EFRAMES% --warmup %WARMUP%
rem Edit-mode scripts with gizmos, a custom inspector and a log line per frame
"%EDITOR%" --headless --project "%PROJ%" --scene Assets/Scenes/EditorScripts.scene --select Gizmo10 --focus Inspector --bench "%OUT%\editor-EditorScripts-selected.json" --frames %EFRAMES% --warmup %WARMUP%
rem Idle editor with normal pacing (VSync, idle throttling): CPU use, not frame time
"%EDITOR%" --headless --project "%PROJ%" --scene Assets/Scenes/Meshes5k.scene --paced --bench "%OUT%\editor-Meshes5k-idle.json" --frames %EFRAMES% --warmup %WARMUP%

echo === Micro benchmarks
pushd "%RUST%"
set "ZENGINE_BENCH_MICRO_OUT=%OUT%\micro.json"
cargo test --profile %PROFILE% -q -p zengine-engine --test bench_micro
if errorlevel 1 echo FAILED: micro benchmarks
popd

echo === Results in %OUT%
python "%ROOT%\tools\bench\compare.py" "%OUT%"
exit /b 0
