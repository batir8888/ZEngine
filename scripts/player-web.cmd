@echo off
rem Usage: scripts\player-web.cmd [players.ps1 arguments, e.g. -Prefix <folder> -Config Debug]
rem Lays out dist\players\web\ (the editor builds web games from it): the browser player (WebGPU, WebGL 2 where
rem there is none) and, with the .NET SDK of rust\.dotnet, the one for games with C# scripts. Needs
rem scripts\fetch-emsdk.ps1 and scripts\fetch-dotnet-wasm.ps1 once.
powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0players.ps1" -Rid web %*
exit /b %ERRORLEVEL%
