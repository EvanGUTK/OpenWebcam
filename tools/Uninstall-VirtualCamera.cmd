@echo off
setlocal
powershell.exe -NoProfile -ExecutionPolicy Bypass -File "%~dp0Register-VirtualCamera.ps1" -Unregister
if errorlevel 1 pause
