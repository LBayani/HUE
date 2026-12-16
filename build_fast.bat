@echo off
chcp 65001 >nul
cd /d "%~dp0"
rem fast build without tests: close running HUE, then release build
tasklist /fi "imagename eq hue.exe" 2>nul | find /i "hue.exe" >nul
if not errorlevel 1 (
  echo Закрываю запущенный HUE...
  taskkill /f /im hue.exe >nul 2>nul
  timeout /t 2 >nul
)
cargo build --release
if errorlevel 1 (
  echo СБОРКА НЕ УДАЛАСЬ
  pause
  exit /b 1
)
echo Готово: target\release\hue.exe
pause
