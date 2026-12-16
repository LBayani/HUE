@echo off
chcp 65001 >nul
cd /d "%~dp0"
rem Сборка + выкладка релиза. Код на GitHub уже обновлён — отсюда git push не делается.
rem Версия, архив без личных данных и публикация — в release.bat (версия берётся из Cargo.toml).
echo === 1/2 Сборка и тесты ===
cargo test --release || (echo ТЕСТЫ НЕ ПРОШЛИ & pause & exit /b 1)
cargo build --release || (echo СБОРКА НЕ УДАЛАСЬ & pause & exit /b 1)
echo === 2/2 Релиз ===
call release.bat
