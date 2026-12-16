//! Windows: перечисление мониторов + EDID, гамма-рампы (VCGT), установка ICC.
use crate::export::{parse_edid, Edid};
use crate::fit::Vcgt;
use anyhow::{bail, Result};
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::System::Registry::*;
use windows_sys::Win32::UI::ColorSystem::*;
const CLASS_MONITOR: u32 = 0x6d6e7472;

#[derive(Clone, Debug, Default)]
pub struct Monitor { pub dev: String, pub rect: [i32; 4], pub primary: bool, pub device_id: String, pub edid: Option<Edid> }
impl Monitor {
    pub fn title(&self) -> String {
        let e = self.edid.clone().unwrap_or_default();
        format!("{} {} ({}×{}){}", e.mfg, if e.name.is_empty() { &self.dev } else { &e.name }, self.rect[2] - self.rect[0], self.rect[3] - self.rect[1], if self.primary { " ★" } else { "" })
    }
    pub fn id(&self) -> String { self.edid.as_ref().map(|e| e.id()).unwrap_or_else(|| self.dev.replace(['\\', '.'], "")) }
    /// Пикселей на мм по горизонтали (по EDID), иначе 96 dpi.
    pub fn px_per_mm(&self) -> f64 {
        match &self.edid { Some(e) if e.w_cm > 0 => (self.rect[2] - self.rect[0]) as f64 / (e.w_cm as f64 * 10.0), _ => 96.0 / 25.4 }
    }
}
fn w(s: &str) -> Vec<u16> { s.encode_utf16().chain(Some(0)).collect() }
fn s(b: &[u16]) -> String { String::from_utf16_lossy(&b[..b.iter().position(|&c| c == 0).unwrap_or(b.len())]) }

unsafe extern "system" fn cb(h: HMONITOR, _: HDC, _: *mut RECT, l: LPARAM) -> BOOL {
    let v = unsafe { &mut *(l as *mut Vec<Monitor>) };
    let mut mi: MONITORINFOEXW = unsafe { std::mem::zeroed() };
    mi.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
    if unsafe { GetMonitorInfoW(h, &mut mi as *mut _ as *mut MONITORINFO) } != 0 {
        let r = mi.monitorInfo.rcMonitor;
        v.push(Monitor { dev: s(&mi.szDevice), rect: [r.left, r.top, r.right, r.bottom], primary: mi.monitorInfo.dwFlags & 1 != 0, ..Default::default() });
    }
    1
}

fn read_edid(iface: &str) -> Option<Edid> {
    // \\?\DISPLAY#AUS27A1#5&abc&0&UID4352#{guid} → Enum\DISPLAY\AUS27A1\5&abc&0&UID4352
    let p: Vec<&str> = iface.split('#').collect();
    if p.len() < 3 { return None }
    let key = w(&format!("SYSTEM\\CurrentControlSet\\Enum\\DISPLAY\\{}\\{}\\Device Parameters", p[1], p[2]));
    unsafe {
        let mut hk: HKEY = null_mut();
        if RegOpenKeyExW(HKEY_LOCAL_MACHINE, key.as_ptr(), 0, KEY_READ, &mut hk) != 0 { return None }
        let mut buf = vec![0u8; 1024];
        let mut n = buf.len() as u32;
        let r = RegQueryValueExW(hk, w("EDID").as_ptr(), null(), null_mut(), buf.as_mut_ptr(), &mut n);
        RegCloseKey(hk);
        if r != 0 { return None }
        parse_edid(&buf[..n as usize])
    }
}

pub fn monitors() -> Vec<Monitor> {
    let mut v: Vec<Monitor> = vec![];
    unsafe { EnumDisplayMonitors(null_mut(), null(), Some(cb), &mut v as *mut _ as LPARAM) };
    for m in v.iter_mut() {
        let dn = w(&m.dev);
        let mut dd: DISPLAY_DEVICEW = unsafe { std::mem::zeroed() };
        dd.cb = std::mem::size_of::<DISPLAY_DEVICEW>() as u32;
        if unsafe { EnumDisplayDevicesW(dn.as_ptr(), 0, &mut dd, 0) } != 0 { m.device_id = s(&dd.DeviceID) }
        if unsafe { EnumDisplayDevicesW(dn.as_ptr(), 0, &mut dd, 1) } != 0 { m.edid = read_edid(&s(&dd.DeviceID)) }
    }
    v.sort_by_key(|m| (m.rect[0], m.rect[1]));
    v
}

fn with_dc<T>(dev: &str, f: impl FnOnce(HDC) -> Result<T>) -> Result<T> {
    let d = w(dev);
    let dc = unsafe { CreateDCW(w("DISPLAY").as_ptr(), d.as_ptr(), null(), null()) };
    if dc.is_null() { if crate::i18n::en() { bail!("CreateDC failed for {dev}") } else { bail!("CreateDC не удался для {dev}") } }
    let r = f(dc);
    unsafe { DeleteDC(dc) };
    r
}
pub fn get_ramp(dev: &str) -> Result<Vcgt> {
    with_dc(dev, |dc| { let mut r = [[0u16; 256]; 3];
        if unsafe { GetDeviceGammaRamp(dc, r.as_mut_ptr() as *mut _) } == 0 { if crate::i18n::en() { bail!("GetDeviceGammaRamp failed") } else { bail!("GetDeviceGammaRamp не удался") } } Ok(r) })
}
pub fn set_ramp(dev: &str, r: &Vcgt) -> Result<()> {
    with_dc(dev, |dc| { if unsafe { SetDeviceGammaRamp(dc, r.as_ptr() as *const _) } == 0 {
        if crate::i18n::en() { bail!("Windows rejected the curves (correction too strong, or HDR is on). Fix: “Profiles” → “Lift the Windows limit”, or “White balance (DDC)” on the “Match” step") } else { bail!("Windows отклонила кривые (слишком сильная коррекция или включён HDR). Решение: «Профили» → «Снять ограничение Windows» или «Баланс белого (DDC)» на шаге «Подгонка»") } } Ok(()) })
}
/// Устанавливает ICC в систему и назначает его монитору профилем по умолчанию (текущий пользователь).
pub fn install_icc(path: &std::path::Path, device_id: &str) -> Result<()> {
    let p = w(&path.to_string_lossy());
    let name = w(&path.file_name().unwrap().to_string_lossy());
    let dev = w(device_id);
    let err = |what: &str| { let e = std::io::Error::last_os_error(); if crate::i18n::en() { anyhow::anyhow!("{what}: {e}") } else { anyhow::anyhow!("{what}: {e}") } };
    unsafe {
        if InstallColorProfileW(null(), p.as_ptr()) == 0 { return Err(err(crate::i18n::tr("Windows не установил профиль (InstallColorProfile)", "Windows did not install the profile (InstallColorProfile)"))) }
        if WcsSetUsePerUserProfiles(dev.as_ptr(), CLASS_MONITOR, 1) == 0 { return Err(err(crate::i18n::tr("Не удалось включить личные профили для монитора", "Could not enable per-user profiles for the monitor"))) }
        if WcsAssociateColorProfileWithDevice(WCS_PROFILE_MANAGEMENT_SCOPE_CURRENT_USER, name.as_ptr(), dev.as_ptr()) == 0 { return Err(err(crate::i18n::tr("Не удалось назначить профиль монитору", "Could not assign the profile to the monitor"))) }
        if WcsSetDefaultColorProfile(WCS_PROFILE_MANAGEMENT_SCOPE_CURRENT_USER, dev.as_ptr(), CPT_ICC, CPST_NONE, 0, name.as_ptr()) == 0 { return Err(err(crate::i18n::tr("Не удалось сделать профиль основным", "Could not make the profile the default"))) }
    }
    Ok(())
}

// ---- Окна патчей: ставим их сами в физических пикселях (не зависит от масштаба Windows) ----
use windows_sys::Win32::UI::WindowsAndMessaging as wmx;
/// Прямоугольник окна [x, y, w, h] в физических пикселях и признак «свёрнуто».
pub fn win_rect(title: &str) -> Option<([i32; 4], bool)> {
    let t = w(title);
    unsafe {
        let h = wmx::FindWindowW(null(), t.as_ptr());
        if h.is_null() { return None }
        let mut r: RECT = std::mem::zeroed();
        if wmx::GetWindowRect(h, &mut r) == 0 { return None }
        Some(([r.left, r.top, r.right - r.left, r.bottom - r.top], wmx::IsIconic(h) != 0))
    }
}
/// Поставить окно в r = [x, y, w, h] (физические пиксели), поверх всех. false — окно ещё не создано.
pub fn place(title: &str, r: [i32; 4]) -> bool {
    let t = w(title);
    unsafe {
        let h = wmx::FindWindowW(null(), t.as_ptr());
        if h.is_null() { return false }
        wmx::SetWindowPos(h, wmx::HWND_TOPMOST, r[0], r[1], r[2], r[3], wmx::SWP_NOACTIVATE | wmx::SWP_SHOWWINDOW) != 0
    }
}

/// `hue.exe --mcp`, запущенный вручную из консоли: GUI-программа не получает консоль сама — подключаемся к родительской.
/// Если stdin/stdout уже переданы каналами (так запускает Claude Desktop), ничего не делаем.
pub fn attach_console() {
    use windows_sys::Win32::Foundation::{GENERIC_READ, GENERIC_WRITE, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::Storage::FileSystem::{CreateFileW, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING};
    use windows_sys::Win32::System::Console::{AttachConsole, GetStdHandle, SetStdHandle, ATTACH_PARENT_PROCESS, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE};
    unsafe {
        let h = GetStdHandle(STD_INPUT_HANDLE);
        if !h.is_null() && h != INVALID_HANDLE_VALUE { return }
        if AttachConsole(ATTACH_PARENT_PROCESS) == 0 { return }
        let open = |n: &str| { let w: Vec<u16> = n.encode_utf16().chain([0]).collect(); CreateFileW(w.as_ptr(), GENERIC_READ | GENERIC_WRITE, FILE_SHARE_READ | FILE_SHARE_WRITE, std::ptr::null(), OPEN_EXISTING, 0, std::ptr::null_mut()) };
        SetStdHandle(STD_INPUT_HANDLE, open("CONIN$"));
        SetStdHandle(STD_OUTPUT_HANDLE, open("CONOUT$"));
    }
}

const ICM_KEY: &str = "SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion\\ICM";
/// Текущее значение GdiIcmGammaRange (None — не задано: Windows пропускает только умеренную коррекцию).
pub fn gamma_range() -> Option<u32> {
    use windows_sys::Win32::System::Registry::{RegGetValueW, HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD};
    let (k, v) = (w(ICM_KEY), w("GdiIcmGammaRange"));
    let (mut data, mut size) = (0u32, 4u32);
    let r = unsafe { RegGetValueW(HKEY_LOCAL_MACHINE, k.as_ptr(), v.as_ptr(), RRF_RT_REG_DWORD, null_mut(), &mut data as *mut u32 as *mut _, &mut size) };
    if r == 0 { Some(data) } else { None }
}
/// Снять ограничение: GdiIcmGammaRange = 256. Запрашивает права администратора (окно UAC).
pub fn unlock_gamma_range() -> Result<()> {
    use std::os::windows::process::CommandExt;
    let cmd = format!("Start-Process reg.exe -Verb RunAs -Wait -WindowStyle Hidden -ArgumentList 'add \"HKLM\\{ICM_KEY}\" /v GdiIcmGammaRange /t REG_DWORD /d 256 /f'");
    let st = std::process::Command::new("powershell").args(["-NoProfile", "-Command", &cmd]).creation_flags(0x0800_0000).status()?;
    if !st.success() { if crate::i18n::en() { bail!("cancelled or not allowed") } else { bail!("отменено или нет прав") } }
    Ok(())
}
