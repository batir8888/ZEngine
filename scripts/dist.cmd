@echo off
rem Usage: scripts\dist.cmd [config] [prefix]   (config: Debug|Release, default Release; prefix default: dist)
rem Builds the given configuration and installs editor + player into a relocatable folder.
setlocal
set "ROOT=%~dp0.."
set "CONFIG=%~1"
if "%CONFIG%"=="" set "CONFIG=Release"
set "PREFIX=%~2"
if "%PREFIX%"=="" set "PREFIX=%ROOT%\dist"
set "BUILD=%ROOT%\build\%CONFIG%"

call "%~dp0build.cmd" %CONFIG%
if errorlevel 1 (
  echo Build failed.
  exit /b 1
)

call "%~dp0dev.cmd" cmake --install "%BUILD%" --prefix "%PREFIX%"
if errorlevel 1 (
  echo Install failed.
  exit /b 1
)

echo.
echo dist ready: %PREFIX%
exit /b 0
