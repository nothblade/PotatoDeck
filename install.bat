@echo off
rem PotatoDeck - one click install.
rem Takes the ready-made files of the "app" folder, or builds them from the source, puts them in this
rem folder and in Voicemeeter's folder, and makes shortcuts to PotatoDeck.exe there.
rem   install.bat /build        builds from the source; installs the Rust build tools if they are missing.
rem   install.bat /buildonly    builds only: nothing outside this folder.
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

rem The ready-made files, unless a build was asked for.
if /i "%~1"=="/build" goto source
if /i "%~1"=="/buildonly" goto source
if not exist "app\PotatoDeck.exe" goto source
if not exist "app\potatodeck_embed.dll" goto source
if not exist "app\pd-launch.exe" goto source
echo  Taking the ready-made files...
for %%F in (PotatoDeck.exe potatodeck_embed.dll pd-launch.exe) do copy /y "app\%%F" "%%F" >nul || goto fail_copy
goto install
:source

rem 2. The Rust build tools.
where cargo >nul 2>nul
if not errorlevel 1 goto have_cargo
echo  [1/3] Installing the Rust build tools. This takes a few minutes...
curl.exe -sSfL -o "%TEMP%\rustup-init.exe" https://win.rustup.rs/x86_64
if errorlevel 1 goto fail_download
"%TEMP%\rustup-init.exe" -y --profile minimal --default-host x86_64-pc-windows-gnu --default-toolchain stable
if errorlevel 1 goto fail_rust
del "%TEMP%\rustup-init.exe" >nul 2>nul
goto toolchain
:have_cargo
echo  [1/3] The Rust build tools are already here.

:toolchain
echo  [2/3] Checking the toolchain...
rustup toolchain list | findstr /b /c:"%TOOLCHAIN%" >nul
if not errorlevel 1 goto build
rustup toolchain install %TOOLCHAIN% --profile minimal
if errorlevel 1 goto fail_rust

:build

rem 3. Build the interface (a DLL and a standalone program) and the launcher.
echo  [3/3] Building PotatoDeck. The first time takes a few minutes...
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
copy /y "launcher\target\release\potatodeck-app.exe" "PotatoDeck.exe" >nul
if errorlevel 1 goto fail_copy
copy /y "target\release\potatodeck.exe" "PotatoDeck-standalone.exe" >nul
if errorlevel 1 goto fail_copy

if /i "%~1"=="/buildonly" goto built

:install
rem 4. Into Voicemeeter's folder, with a Desktop and a Start menu shortcut.
echo  Adding PotatoDeck to Voicemeeter's folder...
powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0install-app.ps1"
if errorlevel 1 goto failed

echo.
echo  Done.
echo  Open PotatoDeck from the Desktop or the Start menu. That is all: it opens Voicemeeter with the interface.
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
