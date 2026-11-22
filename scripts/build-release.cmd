@echo off
rem Usage: scripts\build-release.cmd [dist.ps1 arguments, e.g. -Prefix <folder> -Players linux-x64,web]
rem Builds dist\ for shipping: the player with fat LTO (profile dist, the one games get; ~3.5 min, single-threaded
rem LTO), the editor and zengine with thin LTO (dist-thin) at the same time. scripts\build-fast.cmd is quicker.
powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0dist.ps1" %*
exit /b %ERRORLEVEL%
