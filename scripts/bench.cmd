@echo off
rem Usage: scripts\bench.cmd [label] [quick]
rem Runs the benchmark suite against build\Release and writes JSON results to build\bench\<label>\ (label defaults to
rem the current commit). Compare two runs with: python tools\bench\compare.py build\bench\<old> build\bench\<new>
rem "quick" measures fewer frames (for smoke-checking the suite itself).
rem Player and editor run headless (no window shown, no swap chain: offscreen rendering, Present paces the GPU).
setlocal EnableDelayedExpansion
set "ROOT=%~dp0.."
set "BIN=%ROOT%\build\Release\bin"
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

echo === Generating the benchmark project
"%BIN%\prism_bench_gen.exe" "%PROJ%" || exit /b 1
echo === Building the player
"%BIN%\prism_editor.exe" --project "%PROJ%" --build "%PROJ%\Build" || exit /b 1

echo === Player
for %%s in (Meshes5k Scripts2k Skinned50 Physics500 TwoD UIHeavy BigWorld Textures100 Anim200 Physics2D500) do (
  "%PROJ%\Build\PrismBench.exe" --headless --scene Assets/Scenes/%%s.scene --bench "%OUT%\player-%%s.json" --frames %FRAMES% --warmup %WARMUP%
  if errorlevel 1 echo FAILED: player %%s
)

echo === Editor
"%BIN%\prism_editor.exe" --headless --project "%PROJ%" --scene Assets/Scenes/Meshes5k.scene --bench "%OUT%\editor-Meshes5k-edit.json" --frames %EFRAMES% --warmup %WARMUP%
"%BIN%\prism_editor.exe" --headless --project "%PROJ%" --scene Assets/Scenes/Meshes5k.scene --select Mesh100 --focus Inspector --bench "%OUT%\editor-Meshes5k-selected.json" --frames %EFRAMES% --warmup %WARMUP%
"%BIN%\prism_editor.exe" --headless --project "%PROJ%" --scene Assets/Scenes/UIHeavy.scene --bench "%OUT%\editor-UIHeavy-edit.json" --frames %EFRAMES% --warmup %WARMUP%
"%BIN%\prism_editor.exe" --headless --project "%PROJ%" --scene Assets/Scenes/Scripts2k.scene --play --bench "%OUT%\editor-Scripts2k-play.json" --frames %EFRAMES% --warmup %WARMUP%
rem Scene view hidden behind the Game tab (a hidden view should cost nothing)
"%BIN%\prism_editor.exe" --headless --project "%PROJ%" --scene Assets/Scenes/Meshes5k.scene --focus Game --bench "%OUT%\editor-Meshes5k-gameTab.json" --frames %EFRAMES% --warmup %WARMUP%
rem Edit-mode scripts with gizmos, a custom inspector and a log line per frame
"%BIN%\prism_editor.exe" --headless --project "%PROJ%" --scene Assets/Scenes/EditorScripts.scene --select Gizmo10 --focus Inspector --bench "%OUT%\editor-EditorScripts-selected.json" --frames %EFRAMES% --warmup %WARMUP%
rem Idle editor with normal pacing (VSync, idle throttling): CPU use, not frame time
"%BIN%\prism_editor.exe" --headless --project "%PROJ%" --scene Assets/Scenes/Meshes5k.scene --paced --bench "%OUT%\editor-Meshes5k-idle.json" --frames %EFRAMES% --warmup %WARMUP%

echo === Micro benchmarks
"%BIN%\prism_bench_micro.exe" "%OUT%\micro.json"

echo === Results in %OUT%
python "%ROOT%\tools\bench\compare.py" "%OUT%"
exit /b 0
