@echo off
chcp 65001 >nul
cd /d "%~dp0"
rem Код уже в https://github.com/LBayani/HUE. Этот файл только выкладывает релиз и заполняет описание.
rem Нужен GitHub CLI: winget install GitHub.cli, затем gh auth login
set VER=v0.1.0
where gh >nul 2>nul || (echo Нет GitHub CLI. Установите: winget install GitHub.cli & pause & exit /b 1)
if not exist HUE-%VER%-windows-x64.zip (echo Нет архива HUE-%VER%-windows-x64.zip рядом с этим файлом & pause & exit /b 1)
gh release create %VER% HUE-%VER%-windows-x64.zip --repo LBayani/HUE --target main --title "HUE %VER%" --notes-file RELEASE_NOTES.md
gh repo edit LBayani/HUE --description "Match monitor colours to a reference with a Pantone Huey colorimeter (ASUS ProArt PA279CRV, iPhone/iPad/Mac web reference), DDC/CI auto-brightness. Rust, Windows 11. Vibe-coded under user supervision." --add-topic monitor-calibration,colorimeter,pantone-huey,x-rite,icc-profile,ddc-ci,asus-proart,color-management,windows,rust,vibe-coding
echo Готово: https://github.com/LBayani/HUE/releases
pause
