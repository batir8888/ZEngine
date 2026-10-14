@echo off
rem Usage: scripts\bench.cmd [label] [quick]
rem Runs the benchmark suite against build\Release and writes JSON results to build\bench\<label>\ (label defaults to
rem the current commit). Compare two runs with: python tools\bench\compare.py build\bench\<old> build\bench\<new>
rem "quick" measures fewer frames (for smoke-checking the suite itself).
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
for %%s in (Meshes5k Scripts2k Skinned50 Physics500 TwoD UIHeavy) do (
  "%PROJ%\Build\PrismBench.exe" --scene Assets/Scenes/%%s.scene --bench "%OUT%\player-%%s.json" --frames %FRAMES% --warmup %WARMUP%
  if errorlevel 1 echo FAILED: player %%s
)

echo === Editor
"%BIN%\prism_editor.exe" --project "%PROJ%" --scene Assets/Scenes/Meshes5k.scene --bench "%OUT%\editor-Meshes5k-edit.json" --frames %EFRAMES% --warmup %WARMUP%
"%BIN%\prism_editor.exe" --project "%PROJ%" --scene Assets/Scenes/Meshes5k.scene --select Mesh100 --focus Inspector --bench "%OUT%\editor-Meshes5k-selected.json" --frames %EFRAMES% --warmup %WARMUP%
"%BIN%\prism_editor.exe" --project "%PROJ%" --scene Assets/Scenes/UIHeavy.scene --bench "%OUT%\editor-UIHeavy-edit.json" --frames %EFRAMES% --warmup %WARMUP%
"%BIN%\prism_editor.exe" --project "%PROJ%" --scene Assets/Scenes/Scripts2k.scene --play --bench "%OUT%\editor-Scripts2k-play.json" --frames %EFRAMES% --warmup %WARMUP%

echo === Micro benchmarks
"%BIN%\prism_bench_micro.exe" "%OUT%\micro.json"

echo === Results in %OUT%
python "%ROOT%\tools\bench\compare.py" "%OUT%"
exit /b 0
