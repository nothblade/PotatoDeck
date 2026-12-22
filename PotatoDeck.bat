@echo off
rem Starts Voicemeeter Potato (64-bit) with the PotatoDeck interface loaded inside it.
setlocal
cd /d "%~dp0"
set "VM=%ProgramFiles(x86)%\VB\Voicemeeter\voicemeeter8x64.exe"
if not exist "%VM%" set "VM=%ProgramFiles%\VB\Voicemeeter\voicemeeter8x64.exe"
if not exist "%VM%" goto no_vm
if not exist "pd-launch.exe" goto no_build
if not exist "potatodeck_embed.dll" goto no_build

rem Voicemeeter allows one running copy. If one is already open, a second start only shows that one.
tasklist /fi "imagename eq voicemeeter*" 2>nul | find /i "voicemeeter" >nul
if not errorlevel 1 goto running

"%~dp0pd-launch.exe" "%VM%" "%~dp0potatodeck_embed.dll"
if errorlevel 1 goto failed
exit /b 0

:running
echo.
echo  Voicemeeter is already running.
echo  Close it first (Menu - Shut Down Voicemeeter), then start PotatoDeck again.
goto wait
:no_vm
echo.
echo  Voicemeeter Potato (voicemeeter8x64.exe) was not found.
goto wait
:no_build
echo.
echo  PotatoDeck is not built yet. Run install.bat first.
goto wait
:failed
echo.
echo  PotatoDeck could not be loaded. See pd-launch.log in this folder.
:wait
echo.
pause
exit /b 1
