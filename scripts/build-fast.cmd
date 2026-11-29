@echo off
rem Usage: scripts\build-fast.cmd [dist.ps1 arguments, e.g. -Prefix <folder> -Players web]
rem Builds dist\ (editor, player, zengine, managed runtime, packages) with thin LTO for all three binaries:
rem ~2.5 min after an engine edit, the player 1-9% slower than the fat one. For trying the engine out, not for
rem shipping games: scripts\build-release.cmd builds the player games get.
powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0dist.ps1" -Fast %*
exit /b %ERRORLEVEL%
