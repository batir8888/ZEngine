@echo off
rem Usage: scripts\build-fast.cmd [dist.ps1 arguments, e.g. -Prefix <folder> -Players web]
rem Builds dist\ with thin LTO for the player and plain release for the editor and CLI.
rem For trying the engine out: the player is 1-9% slower than the fat LTO build in scripts\build-release.cmd.
powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0dist.ps1" -Fast %*
exit /b %ERRORLEVEL%
