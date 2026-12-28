@echo off
rem Takes PotatoDeck out of Voicemeeter's folder, with its shortcuts. Settings and themes stay.
cd /d "%~dp0"
echo.
powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0install-app.ps1" -Remove
echo.
pause
