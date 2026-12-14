@echo off
cd /d "%~dp0"
if not exist target\release\hue.exe call build.bat
start "" target\release\hue.exe
