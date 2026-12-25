@echo off
rem PotatoDeck - one click update.
rem Downloads the newest version, puts it over the one in this folder and builds it. Settings, themes and
rem logs stay as they are. It also works in the folder of an older version that came without this file.
rem   update.bat /buildonly    no shortcut, no waiting for a key.
setlocal
cd /d "%~dp0"
title PotatoDeck update
if not defined POTATODECK_ZIP set "POTATODECK_ZIP=https://github.com/nothblade/PotatoDeck/archive/refs/heads/main.zip"
set "WORK=%TEMP%\PotatoDeck-update-%RANDOM%%RANDOM%"
set "NEW=%WORK%\PotatoDeck-main"
set "RC=1"

echo.
echo  PotatoDeck update
echo  -----------------

rem A copy made with git is updated with git: its files may hold work of its own.
if exist ".git" goto fail_git
rem The interface cannot be replaced while Voicemeeter has it loaded.
if not exist "potatodeck_embed.dll" goto download
2>nul (>>"potatodeck_embed.dll" call ) || goto fail_open

:download
echo  Downloading the newest version...
mkdir "%WORK%"
if errorlevel 1 goto fail_download
curl.exe -sSfL -o "%WORK%\new.zip" "%POTATODECK_ZIP%"
if errorlevel 1 goto fail_download
"%SystemRoot%\System32\tar.exe" -xf "%WORK%\new.zip" -C "%WORK%"
if errorlevel 1 goto fail_download
if not exist "%NEW%\install.bat" goto fail_download
if not exist "%NEW%\src\lib.rs" goto fail_download

rem Copies only what differs. This file is replaced at the very end, because it is running now.
robocopy "%NEW%" "%~dp0." /E /XF update.bat /R:2 /W:1 /NFL /NDL /NJH /NJS /NP >nul
set "COPIED=%ERRORLEVEL%"
if %COPIED% GEQ 8 goto fail_copy
rem 1 = files were copied, 2 = this folder has files of its own (settings, built files), 4 = mismatches.
set /a "CHANGED=COPIED & 5"
if not "%CHANGED%"=="0" echo building> update.pending
if exist "update.pending" goto build
if not exist "potatodeck_embed.dll" goto build
echo  You already have the newest version.
set "RC=0"
goto finish

:build
echo building> update.pending
call "%~dp0install.bat" %1
if errorlevel 1 goto finish
del "update.pending" >nul 2>nul
set "RC=0"
goto finish_quiet

:fail_git
echo  [X] This folder is a git copy. Update it with "git pull", then run install.bat.
goto finish
:fail_open
echo  [X] PotatoDeck is running. Close Voicemeeter (Menu - Shut Down Voicemeeter), then run this again.
goto finish
:fail_download
echo  [X] The newest version could not be downloaded. Nothing was changed. Check the internet connection.
goto finish
:fail_copy
echo building> update.pending
echo  [X] Some files could not be replaced. Close Voicemeeter and PotatoDeck, then run this again.

:finish
echo.
if /i not "%~1"=="/buildonly" pause
:finish_quiet
rem One line, read before it runs: it may replace this very file.
(if exist "%NEW%\update.bat" if not exist "%~dp0.git" copy /y "%NEW%\update.bat" "%~f0" >nul) & (if exist "%WORK%" rd /s /q "%WORK%") & exit /b %RC%
