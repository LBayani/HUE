@echo off
chcp 65001 >nul
cd /d "%~dp0"
cargo test --release || (echo ТЕСТЫ НЕ ПРОШЛИ & pause & exit /b 1)
cargo build --release || (echo СБОРКА НЕ УДАЛАСЬ & pause & exit /b 1)
echo Готово: target\release\hue.exe
pause
