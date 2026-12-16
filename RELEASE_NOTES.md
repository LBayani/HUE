**Vibe-coded under user supervision** — written by an AI assistant (Claude) from a spec, built and tested by the repository author on his own hardware. Use at your own risk.
**Вайбкод под наблюдением пользователя** — код написан ИИ-ассистентом (Claude) по ТЗ, собран и проверен автором репозитория на своём железе.

## v0.3.0
- Wide-gamut monitors: automatic gamut matching via Windows 11 MHC2 · автоподгонка охвата через MHC2
- MCP server for AI agents (`hue.exe --mcp`, `http://127.0.0.1:8766/mcp`) · MCP-сервер для ИИ-агентов
- Backlight trim, backlight-to-reference, levelling to the dimmest monitor · поправка подсветки
- Reliability: a failed or cancelled job restores curves and backlight; no UI freeze on errors; deadlock fix · надёжность: отмена возвращает кривые и подсветку
- Correct ICC white point / chad / D50 colorants; narrow-gamut monitors detected · исправлены теги ICC, узкий охват распознаётся
- Settings are saved automatically; data goes to %APPDATA%\\HUE when the program folder is read-only · автосохранение настроек

Windows 10/11 x64. Unzip and run `hue.exe` · Распакуйте и запустите `hue.exe`.

- Pantone Huey (GretagMacbeth / X-Rite, `VID 0971 / PID 2005`) over HID, no drivers · датчик напрямую по HID, без драйверов
- Reference: ASUS ProArt PA279CRV, iPhone / iPad / Mac screen via web page, or the sRGB standard · эталон: ASUS, экран Apple через веб-страницу или стандарт sRGB
- ICC + VCGT, `.cal`, 3D LUT `.cube` for Nuke / Resolve · профили и LUT
- DDC/CI auto-brightness by room light, MX Keys F13 / F14, tray, start with Windows · авто-яркость, трей, автозапуск
- Russian / English UI · интерфейс RU / EN

Not yet verified on real hardware: web-reference flow with a real iPhone + Huey · Не проверено на железе: калибровка по iPhone с настоящим Huey.
