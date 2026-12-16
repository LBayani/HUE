<p align="center"><img src="assets/icon.png" width="128" alt="HUE"></p>

# HUE — match monitor colours to a reference with a Pantone Huey colorimeter

**English** · [Русский](#русский)

> **Vibe-coded under user supervision.** The code was written by an AI assistant (Claude, Anthropic) from a technical spec,
> under constant supervision of the repository author, who set the tasks, built and tested it on real hardware and asked for fixes.
> Use at your own risk.

HUE is a free Windows 11 app that makes several monitors show the same colour. It measures a calibrated reference
display with a colorimeter, then builds a profile for every other monitor so whites, greys and colours match.
In the background it can also drive the backlight of all monitors over DDC/CI from the room light level.

**Tested hardware**

| | |
| --- | --- |
| Colorimeter | **Pantone Huey** (GretagMacbeth / X-Rite, USB HID `VID 0971 / PID 2005`, firmware `Cir001`), also Lenovo Huey (`0765:5001`) |
| Reference monitor | **ASUS ProArt PA279CRV** (factory Calman-verified, sRGB preset) |
| Reference without a calibrated monitor | **iPhone / iPad / MacBook** screen through the built-in web page |
| Keyboard | Logitech **MX Keys** (F13 / F14 brightness keys) |
| OS | Windows 11, NVIDIA GPU |

Keywords: monitor calibration, multi-monitor colour matching, colorimeter, Pantone Huey driver, X-Rite Huey, GretagMacbeth Huey,
ICC profile, VCGT, 3D LUT .cube for Nuke / DaVinci Resolve, DDC/CI brightness, ambient light auto-brightness, ASUS ProArt.

### Features
- **Wizard in 5 steps plus an auto-brightness screen**, Russian and English UI (switch RU / EN in the bottom-left corner).
- **Pantone Huey over HID**, no drivers; factory EEPROM is read-only (the app never writes to the sensor).
- **Sensor correction** against the reference (old Huey filters drift) — a 3×3 matrix fitted by weighted least squares.
- **Web reference**: no calibrated monitor? Open the page on an iPhone, iPad or Mac, lay the sensor on it, and calibrate the sensor against the Apple screen. Or use the **sRGB standard** as the reference.
- **Matching**: iterative VCGT curves, ICC v2 profile installed and assigned to the monitor, `.cal` for ArgyllCMS, 3D LUT `.cube` (33³) for Nuke / Resolve, HTML report.
- **Wide-gamut monitors**: when a monitor's gamut is wider than the reference, HUE computes a gamut matrix and writes it into the ICC profile as the Windows 11 **MHC2** tag — Windows then remaps every colour on that screen to the reference (Windows 11, NVIDIA GTX 10xx / AMD RX 400 / Intel 10th gen or newer). Manual curves and hue/saturation tweaks on the “Fine-tune” screen.
- **White balance with the monitor's own buttons (DDC/CI)**: before matching, HUE sets the monitor's R/G/B gains and backlight so its white already matches the reference — curves stay small and Windows never rejects them.
- **Profiles page + curve loader**: what is applied to each monitor, on/off/restore, re-assign; a tray loader puts curves back after sleep, resolution changes or games; one button to lift the Windows gamma-ramp limit.
- **MCP server for AI agents**: Claude, Cursor and other agents can read the monitors and results, run reference / match / verify jobs, measure single colours and tune corrections. Localhost only (`http://127.0.0.1:8766/mcp`); stdio clients use `hue.exe --mcp`.
- **Auto-brightness daemon**: Huey facing the room → backlight of every monitor via DDC/CI; per-monitor brightness calibration so all monitors glow the same in cd/m²; per-monitor backlight trim, one-click “backlight to reference” (white measured by the sensor), levelling to the dimmest monitor; global keys (F13 / F14); start with Windows straight to the tray.
- **Demo mode** with a virtual sensor and monitors — try everything without hardware.

### Build
Windows 10/11 + Rust (`rustup`, MSVC toolchain). Run `build.bat` (tests + release build), then `run.bat`.
Data and profiles: the `data\` folder next to `hue.exe`; if it is not writable (e.g. Program Files) — `%APPDATA%\HUE`.

---

## Русский

> **Вайбкод под наблюдением пользователя.** Код написан ИИ-ассистентом (Claude, Anthropic) по техническому заданию
> и под постоянным контролем автора репозитория: он ставил задачи, собирал и проверял программу на своём железе и указывал, что исправить.
> Используйте на свой риск.

HUE — бесплатная программа для Windows 11, которая делает цвет на нескольких мониторах одинаковым. Она измеряет
откалиброванный эталон колориметром и строит профиль для каждого другого монитора, чтобы белый, серые и цвета совпадали.
В фоне программа может управлять яркостью подсветки всех мониторов по DDC/CI в зависимости от света в комнате.

**Проверенное железо:** колориметр **Pantone Huey** (GretagMacbeth / X-Rite, USB HID `VID 0971 / PID 2005`, прошивка `Cir001`),
эталон **ASUS ProArt PA279CRV** (заводская калибровка Calman, режим sRGB), экран **iPhone / iPad / MacBook** как эталон через веб-страницу,
клавиатура **Logitech MX Keys** (клавиши яркости F13 / F14), Windows 11.

### Возможности
- **Мастер из 5 шагов и экран авто-яркости**, интерфейс на русском и английском (переключатель RU / EN слева снизу).
- **Pantone Huey напрямую по HID**, без драйверов; заводская EEPROM только читается — программа ничего не пишет в датчик.
- **Поправка датчика** по эталону (фильтры старых Huey «плывут») — матрица 3×3 взвешенным МНК.
- **Веб-эталон**: нет откалиброванного монитора? Кнопка «📱 Веб-эталон» → откройте адрес или QR-код на iPhone, iPad или Mac, положите датчик на экран — программа откалибрует датчик по экрану Apple. Эталоном для мониторов можно взять **стандарт sRGB**.
- **Подгонка**: кривые VCGT итерациями, ICC v2 с установкой и назначением монитору, `.cal` для ArgyllCMS, 3D LUT `.cube` 33³ для Nuke / Resolve, HTML-отчёт.
- **Мониторы с широким охватом**: если охват шире эталона, HUE рассчитывает матрицу охвата и записывает её в ICC-профиль тегом Windows 11 **MHC2** — Windows сама пересчитывает все цвета этого экрана под эталон (Windows 11, NVIDIA GTX 10xx / AMD RX 400 / Intel 10-го поколения и новее). Ручные кривые и поправки оттенков на экране «Доводка».
- **Баланс белого кнопками монитора (DDC/CI)**: перед подгонкой HUE сам выставляет усиление R/G/B и подсветку в меню монитора, чтобы его белый уже совпадал с эталоном — кривые остаются слабыми, Windows их не отклоняет.
- **Страница «Профили» и загрузчик кривых**: что применено к каждому монитору, вкл/выкл/вернуть, переназначить; загрузчик в трее возвращает кривые после сна, смены разрешения и игр; кнопка снятия ограничения Windows на гамма-коррекцию.
- **MCP-сервер для ИИ-агентов**: Claude, Cursor и другие агенты видят мониторы и результаты, запускают эталон / подгонку / проверку, замеряют отдельные цвета и подкручивают поправки. Только локально (`http://127.0.0.1:8766/mcp`); для stdio-клиентов — `hue.exe --mcp`.
- **Авто-яркость**: Huey лицом в комнату → яркость подсветки всех мониторов по DDC/CI; калибровка яркости каждого монитора, чтобы все светили одинаково в кд/м²; поправка подсветки каждого монитора, «подсветка под эталон» в один клик (белый меряется датчиком), выравнивание по самому тусклому монитору; глобальные клавиши (F13 / F14); автозапуск сразу в трей.
- **Демо-режим** с виртуальным датчиком и мониторами — всё можно попробовать без железа.

### Сборка
Windows 10/11 + Rust (`rustup`, MSVC). `build.bat` — тесты и сборка, затем `run.bat`.
Данные и профили: папка `data\` рядом с `hue.exe`; если туда писать нельзя (например, Program Files) — `%APPDATA%\HUE`.

### Ограничения
- Цвета вне охвата целевого монитора кривыми не исправить — для Nuke / Resolve используйте 3D LUT.
- Тёмные патчи Huey измеряет медленно и шумно.
- Позиция окна патча на мониторах с разным масштабом Windows может смещаться — окно можно перетащить и растянуть, кнопка «⤢ Вернуть окна на экран» ставит их на место.

Fonts: IBM Plex Sans / IBM Plex Mono — SIL Open Font License (`assets/fonts/OFL-IBM-Plex.txt`).
