@echo off
chcp 65001 >nul
cd /d "%~dp0"
rem close running HUE (tray or MCP bridge) - Windows locks hue.exe while it runs
tasklist /fi "imagename eq hue.exe" 2>nul | find /i "hue.exe" >nul
if not errorlevel 1 (
  echo Закрываю запущенный HUE...
  taskkill /f /im hue.exe >nul 2>nul
  timeout /t 2 >nul
)
cargo test --release
if errorlevel 1 (
  echo ТЕСТЫ НЕ ПРОШЛИ
  pause
  exit /b 1
)
cargo build --release
if errorlevel 1 (
  echo СБОРКА НЕ УДАЛАСЬ
  pause
  exit /b 1
)
echo Готово: target\release\hue.exe
pause
