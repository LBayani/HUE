@echo off
chcp 65001 >nul
cd /d "%~dp0"
rem hue.exe занят, пока программа открыта (в т.ч. в трее) или пока Claude Desktop держит MCP-мост — закрываем
tasklist /fi "imagename eq hue.exe" | find /i "hue.exe" >nul && (echo Закрываю запущенный HUE... & taskkill /f /im hue.exe >nul 2>nul & timeout /t 1 >nul)
cargo test --release || (echo ТЕСТЫ НЕ ПРОШЛИ & pause & exit /b 1)
cargo build --release || (echo СБОРКА НЕ УДАЛАСЬ & pause & exit /b 1)
echo Готово: target\release\hue.exe
pause
