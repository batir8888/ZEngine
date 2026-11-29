@echo off
rem Usage: scripts\player-windows.cmd [players.ps1 arguments, e.g. -Prefix <folder> -Config Debug]
rem Lays out dist\players\win-x64\ (the editor builds Windows games from it): the player (fat LTO), its .NET
rem runtime and DXC.
powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0players.ps1" -Rid win-x64 %*
exit /b %ERRORLEVEL%
