@echo off
rem PotatoDeck - one click install.
rem Installs the Rust build tools if they are missing, builds PotatoDeck, puts PotatoDeck.exe in this
rem folder, makes a Desktop shortcut and starts it.
rem   install.bat /buildonly    builds only: no shortcut, no start.
setlocal
cd /d "%~dp0"
title PotatoDeck install
set "TOOLCHAIN=stable-x86_64-pc-windows-gnu"
set "PATH=%USERPROFILE%\.cargo\bin;%PATH%"

echo.
echo  PotatoDeck install
echo  ------------------

rem 1. Voicemeeter itself: PotatoDeck only works beside it.
if exist "%ProgramFiles(x86)%\VB\Voicemeeter\VoicemeeterRemote64.dll" goto have_vm
if exist "%ProgramFiles%\VB\Voicemeeter\VoicemeeterRemote64.dll" goto have_vm
echo  [!] Voicemeeter was not found on this PC.
echo      PotatoDeck needs Voicemeeter Potato: https://vb-audio.com/Voicemeeter/potato.htm
echo      The install goes on, but PotatoDeck stays empty until Voicemeeter Potato runs.
echo.
:have_vm

rem 2. The Rust build tools.
where cargo >nul 2>nul
if not errorlevel 1 goto have_cargo
echo  [1/4] Installing the Rust build tools. This takes a few minutes...
curl.exe -sSfL -o "%TEMP%\rustup-init.exe" https://win.rustup.rs/x86_64
if errorlevel 1 goto fail_download
"%TEMP%\rustup-init.exe" -y --profile minimal --default-host x86_64-pc-windows-gnu --default-toolchain stable
if errorlevel 1 goto fail_rust
del "%TEMP%\rustup-init.exe" >nul 2>nul
goto toolchain
:have_cargo
echo  [1/4] The Rust build tools are already here.

:toolchain
echo  [2/4] Checking the toolchain...
rustup toolchain list | findstr /b /c:"%TOOLCHAIN%" >nul
if not errorlevel 1 goto build
rustup toolchain install %TOOLCHAIN% --profile minimal
if errorlevel 1 goto fail_rust

:build

rem 3. Build.
echo  [3/4] Building PotatoDeck. The first time takes a few minutes...
cargo +%TOOLCHAIN% build --release
if errorlevel 1 goto fail_build
copy /y "target\release\potatodeck.exe" "PotatoDeck.exe" >nul
if errorlevel 1 goto fail_copy

if /i "%~1"=="/buildonly" goto built

rem 4. Desktop shortcut, then start.
echo  [4/4] Making the Desktop shortcut...
powershell -NoProfile -ExecutionPolicy Bypass -Command "$s = (New-Object -ComObject WScript.Shell).CreateShortcut([Environment]::GetFolderPath('Desktop') + '\PotatoDeck.lnk'); $s.TargetPath = '%~dp0PotatoDeck.exe'; $s.WorkingDirectory = '%~dp0'; $s.Save()"
if errorlevel 1 echo  [!] The shortcut could not be made. Start PotatoDeck.exe from this folder.

echo.
echo  Done. PotatoDeck is starting.
echo  Later: use the PotatoDeck shortcut on the Desktop.
start "" "%~dp0PotatoDeck.exe"
echo.
pause
exit /b 0

:built
echo.
echo  Done. PotatoDeck.exe is in this folder.
exit /b 0

:fail_download
echo.
echo  [X] The Rust installer could not be downloaded. Check the internet connection and run this again.
goto failed
:fail_rust
echo.
echo  [X] The Rust build tools could not be installed. Install them from https://rustup.rs and run this again.
goto failed
:fail_build
echo.
echo  [X] The build failed. The lines above say why.
echo      If PotatoDeck is running, close it first and run this again.
goto failed
:fail_copy
echo.
echo  [X] PotatoDeck.exe could not be replaced. Close PotatoDeck and run this again.
:failed
echo.
if /i not "%~1"=="/buildonly" pause
exit /b 1
