@echo off
rem Usage: scripts\build.cmd [config] [target]   (config: Debug|Release, default Release)
setlocal
set "ROOT=%~dp0.."
set "CONFIG=%~1"
if "%CONFIG%"=="" set "CONFIG=Release"
set "TARGET=%~2"
set "BUILD=%ROOT%\build\%CONFIG%"
if not exist "%BUILD%\build.ninja" (
  call "%~dp0dev.cmd" cmake -S "%ROOT%" -B "%BUILD%" -G Ninja -DCMAKE_BUILD_TYPE=%CONFIG%
  if errorlevel 1 exit /b 1
)
if "%TARGET%"=="" (
  call "%~dp0dev.cmd" cmake --build "%BUILD%"
) else (
  call "%~dp0dev.cmd" cmake --build "%BUILD%" --target %TARGET%
)
exit /b %errorlevel%
