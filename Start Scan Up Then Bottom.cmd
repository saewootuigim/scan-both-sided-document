@echo off
setlocal
title Scan Up Then Bottom

if not exist "%~dp0Scan Up Then Bottom.exe" goto missing_app
start "" /d "%~dp0." "%~dp0Scan Up Then Bottom.exe"
if errorlevel 1 goto launch_failed
exit /b 0

:launch_failed
echo The app could not be started. Check that Windows and WebView2 are installed.
pause
exit /b 1

:missing_app
echo Scan Up Then Bottom.exe is missing. Extract the entire GitHub ZIP or clone the repository again.
pause
exit /b 1
