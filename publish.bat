@echo off
chcp 65001 >nul
cd /d "%~dp0"
rem Публикация HUE в https://github.com/LBayani/HUE (нужны git; для релиза — GitHub CLI "gh", вход: gh auth login)
set VER=v0.1.0

echo === 1/4 Сборка и тесты ===
cargo test --release || (echo ТЕСТЫ НЕ ПРОШЛИ & pause & exit /b 1)
cargo build --release || (echo СБОРКА НЕ УДАЛАСЬ & pause & exit /b 1)

echo === 2/4 Архив релиза ===
if exist release rmdir /s /q release
mkdir release
copy /y target\release\hue.exe release\ >nul
copy /y README.md release\ >nul
powershell -NoProfile -Command "Compress-Archive -Force -Path release\* -DestinationPath HUE-%VER%-windows-x64.zip"

echo === 3/4 Код на GitHub ===
if not exist .git (
  git init -b main
  git remote add origin https://github.com/LBayani/HUE.git
)
git add -A
git commit -m "HUE %VER%: сведение цвета мониторов по эталону, веб-эталон, авто-яркость (вайбкод под наблюдением пользователя)"
git push -u origin main || (echo НЕ УДАЛОСЬ ОТПРАВИТЬ КОД & pause & exit /b 1)

echo === 4/4 Релиз ===
where gh >nul 2>nul || (echo GitHub CLI не найден: загрузите HUE-%VER%-windows-x64.zip вручную на странице Releases & start https://github.com/LBayani/HUE/releases/new & pause & exit /b 0)
gh release create %VER% HUE-%VER%-windows-x64.zip --repo LBayani/HUE --title "HUE %VER%" --notes-file RELEASE_NOTES.md
gh repo edit LBayani/HUE --description "Match monitor colours to a reference with a Pantone Huey colorimeter (ASUS ProArt, iPhone/iPad/Mac web reference), DDC/CI auto-brightness. Rust, Windows. Vibe-coded under user supervision." --add-topic monitor-calibration,colorimeter,pantone-huey,x-rite,icc-profile,ddc-ci,asus-proart,windows,rust,color-management
echo Готово: https://github.com/LBayani/HUE
pause
