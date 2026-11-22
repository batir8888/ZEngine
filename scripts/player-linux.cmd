@echo off
rem Usage: scripts\player-linux.cmd [players.ps1 arguments, e.g. -Prefix <folder> -Config Debug]
rem Lays out dist\players\linux-x64\ (the editor builds Linux games from it): the player cross-compiled with
rem cargo-zigbuild (cargo install cargo-zigbuild; zig on PATH or pip install ziglang), its .NET runtime and DXC.
powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0players.ps1" -Rid linux-x64 %*
exit /b %ERRORLEVEL%
