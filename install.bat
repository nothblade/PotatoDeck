@echo off
rem PotatoDeck - one click install.
rem Installs the Rust build tools if they are missing, builds PotatoDeck, puts the built files in this
rem folder and makes a Desktop shortcut that starts Voicemeeter Potato with PotatoDeck inside it.
rem   install.bat /buildonly    builds only: no shortcut.
setlocal
cd /d "%~dp0"
title PotatoDeck install
set "TOOLCHAIN=stable-x86_64-pc-windows-gnu"
set "PATH=%USERPROFILE%\.cargo\bin;%PATH%"

echo.
echo  PotatoDeck install
echo  ------------------

rem 1. Voicemeeter itself: PotatoDeck runs inside Voicemeeter Potato (64-bit).
if exist "%ProgramFiles(x86)%\VB\Voicemeeter\voicemeeter8x64.exe" goto have_vm
if exist "%ProgramFiles%\VB\Voicemeeter\voicemeeter8x64.exe" goto have_vm
echo  [!] Voicemeeter Potato was not found on this PC.
echo      PotatoDeck needs it: https://vb-audio.com/Voicemeeter/potato.htm
echo      The install goes on, but PotatoDeck cannot start until Voicemeeter Potato is installed.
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

rem 3. Build the interface (a DLL and a standalone program) and the launcher.
echo  [3/4] Building PotatoDeck. The first time takes a few minutes...
rem The files of a downloaded ZIP carry the date of the upload, which can be older than the last build here.
rem The build tools would then take the old build for up to date and keep it: PotatoDeck's own part is
rem always built anew (the libraries it uses are not).
if exist "target\release" cargo +%TOOLCHAIN% clean --release -p potatodeck
if errorlevel 1 goto fail_build
if exist "launcher\target\release" cargo +%TOOLCHAIN% clean --release -p pd-launch --manifest-path launcher\Cargo.toml
if errorlevel 1 goto fail_build
cargo +%TOOLCHAIN% build --release
if errorlevel 1 goto fail_build
cargo +%TOOLCHAIN% build --release --manifest-path launcher\Cargo.toml
if errorlevel 1 goto fail_build
copy /y "target\release\potatodeck_embed.dll" "potatodeck_embed.dll" >nul
if errorlevel 1 goto fail_copy
copy /y "launcher\target\release\pd-launch.exe" "pd-launch.exe" >nul
if errorlevel 1 goto fail_copy
copy /y "target\release\potatodeck.exe" "PotatoDeck-standalone.exe" >nul
if errorlevel 1 goto fail_copy

if /i "%~1"=="/buildonly" goto built

rem 4. Desktop shortcut.
echo  [4/4] Making the Desktop shortcut...
powershell -NoProfile -ExecutionPolicy Bypass -Command "$s = (New-Object -ComObject WScript.Shell).CreateShortcut([Environment]::GetFolderPath('Desktop') + '\PotatoDeck.lnk'); $s.TargetPath = '%~dp0PotatoDeck.bat'; $s.WorkingDirectory = '%~dp0'; $s.WindowStyle = 7; $s.Save()"
if errorlevel 1 echo  [!] The shortcut could not be made. Start PotatoDeck.bat from this folder.

echo.
echo  Done.
echo  Close Voicemeeter (Menu - Shut Down Voicemeeter), then start PotatoDeck from the Desktop shortcut.
echo.
pause
exit /b 0

:built
echo.
echo  Done. potatodeck_embed.dll, pd-launch.exe and PotatoDeck-standalone.exe are in this folder.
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
goto failed
:fail_copy
echo.
echo  [X] A built file could not be replaced. Close Voicemeeter and PotatoDeck, then run this again.
:failed
echo.
if /i not "%~1"=="/buildonly" pause
exit /b 1
