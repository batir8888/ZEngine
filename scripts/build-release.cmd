@echo off
rem Usage: scripts\build-release.cmd [dist.ps1 arguments, e.g. -Prefix <folder> -Players linux-x64,web]
rem Builds dist\ for shipping: the player with fat LTO (profile dist, the one games get), the editor and zengine
rem with plain release (no LTO) at the same time. scripts\build-fast.cmd is quicker (thin LTO for the player).
powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0dist.ps1" %*
exit /b %ERRORLEVEL%
