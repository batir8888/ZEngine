@echo off
rem Usage: scripts\player-web.cmd [players.ps1 arguments, e.g. -Prefix <folder> -Config Debug]
rem Lays out dist\players\web\ and dist\players\web-mt\ (the editor builds web games from them): the browser player
rem (WebGPU, WebGL 2 where there is none) and, with the .NET SDK of rust\.dotnet, the one for games with C# scripts,
rem both single-threaded and multithreaded (SharedArrayBuffer / pthreads). Needs scripts\fetch-emsdk.ps1 once;
rem nightly Rust (rust-src) and the .NET wasm-experimental workload are installed automatically for web-mt.
powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0players.ps1" -Rid web %*
if errorlevel 1 exit /b %ERRORLEVEL%
powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0players.ps1" -Rid web-mt %*
exit /b %ERRORLEVEL%
