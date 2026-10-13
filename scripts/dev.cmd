@echo off
rem Runs a command inside the MSVC x64 developer environment with the VS-bundled CMake and Ninja.
setlocal
set "VSROOT=C:\Program Files\Microsoft Visual Studio\18\Community"
if exist "%VSROOT%\VC\Auxiliary\Build\vcvars64.bat" goto have_vs
set "VSWHERE=%ProgramFiles(x86)%\Microsoft Visual Studio\Installer\vswhere.exe"
if not exist "%VSWHERE%" goto no_vs
for /f "usebackq tokens=*" %%i in (`"%VSWHERE%" -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath`) do set "VSROOT=%%i"
:have_vs
call "%VSROOT%\VC\Auxiliary\Build\vcvars64.bat" >nul
if errorlevel 1 exit /b 1
set "CMK=%VSROOT%\Common7\IDE\CommonExtensions\Microsoft\CMake"
set "PATH=%CMK%\CMake\bin;%CMK%\Ninja;%PATH%"
%*
exit /b %errorlevel%
:no_vs
echo Visual Studio with the C++ workload was not found.
exit /b 1
