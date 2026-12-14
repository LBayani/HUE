//! Windows: DDC/CI (яркость подсветки, VCP 0x10), автозапуск, глобальные горячие клавиши.
use anyhow::{bail, Result};
use std::ptr::{null, null_mut};
use windows_sys::Win32::Devices::Display as dd;
use windows_sys::Win32::Foundation::{BOOL, LPARAM, RECT};
use windows_sys::Win32::Graphics::Gdi as gdi;
use windows_sys::Win32::System::Registry as reg;
use windows_sys::Win32::UI::Input::KeyboardAndMouse as kb;
use windows_sys::Win32::UI::WindowsAndMessaging as wm;

fn w(s: &str) -> Vec<u16> { s.encode_utf16().chain(Some(0)).collect() }

unsafe extern "system" fn cb(h: gdi::HMONITOR, _: gdi::HDC, _: *mut RECT, l: LPARAM) -> BOOL {
    let v = unsafe { &mut *(l as *mut Vec<(gdi::HMONITOR, String)>) };
    let mut mi: gdi::MONITORINFOEXW = unsafe { std::mem::zeroed() };
    mi.monitorInfo.cbSize = std::mem::size_of::<gdi::MONITORINFOEXW>() as u32;
    if unsafe { gdi::GetMonitorInfoW(h, &mut mi as *mut _ as *mut gdi::MONITORINFO) } != 0 {
        let n = mi.szDevice.iter().position(|&c| c == 0).unwrap_or(32);
        v.push((h, String::from_utf16_lossy(&mi.szDevice[..n])));
    }
    1
}
/// Выполнить f с физическим монитором, привязанным к устройству Windows dev (\\.\DISPLAYn).
fn with_phys<T>(dev: &str, f: impl Fn(dd::PHYSICAL_MONITOR) -> Result<T>) -> Result<T> {
    let mut v: Vec<(gdi::HMONITOR, String)> = vec![];
    unsafe { gdi::EnumDisplayMonitors(null_mut(), null(), Some(cb), &mut v as *mut _ as LPARAM) };
    let Some((h, _)) = v.into_iter().find(|(_, d)| d == dev) else { (if crate::i18n::en() { bail!("monitor {dev} not found") } else { bail!("монитор {dev} не найден") }) };
    let mut n = 0u32;
    if unsafe { dd::GetNumberOfPhysicalMonitorsFromHMONITOR(h, &mut n) } == 0 || n == 0 { (if crate::i18n::en() { bail!("DDC/CI is not available for {dev}") } else { bail!("DDC/CI недоступен для {dev}") }) }
    let mut arr: Vec<dd::PHYSICAL_MONITOR> = vec![unsafe { std::mem::zeroed() }; n as usize];
    if unsafe { dd::GetPhysicalMonitorsFromHMONITOR(h, n, arr.as_mut_ptr()) } == 0 { (if crate::i18n::en() { bail!("DDC/CI is not available for {dev}") } else { bail!("DDC/CI недоступен для {dev}") }) }
    let r = f(arr[0]);
    unsafe { dd::DestroyPhysicalMonitors(n, arr.as_ptr()) };
    r
}
/// (текущее, максимум) для VCP-кода.
pub fn ddc_get(dev: &str, code: u8) -> Result<(u32, u32)> {
    with_phys(dev, |p| { let (mut c, mut m, mut t) = (0u32, 0u32, 0);
        if unsafe { dd::GetVCPFeatureAndVCPFeatureReply(p.hPhysicalMonitor, code, &mut t, &mut c, &mut m) } == 0 { (if crate::i18n::en() { bail!("monitor did not answer over DDC/CI (enable DDC/CI in its menu)") } else { bail!("монитор не ответил по DDC/CI (включите DDC/CI в его меню)") }) }
        Ok((c, m)) })
}
pub fn ddc_set(dev: &str, code: u8, val: u32) -> Result<()> {
    with_phys(dev, |p| { if unsafe { dd::SetVCPFeature(p.hPhysicalMonitor, code, val) } == 0 { (if crate::i18n::en() { bail!("monitor rejected the DDC/CI command") } else { bail!("монитор не принял команду DDC/CI") }) } Ok(()) })
}

const RUN: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
pub fn set_autostart(on: bool) -> Result<()> {
    unsafe {
        let mut hk: reg::HKEY = null_mut();
        if reg::RegOpenKeyExW(reg::HKEY_CURRENT_USER, w(RUN).as_ptr(), 0, reg::KEY_SET_VALUE, &mut hk) != 0 { (if crate::i18n::en() { bail!("no access to autostart") } else { bail!("нет доступа к автозапуску") }) }
        let r = if on {
            let cmd = w(&format!("\"{}\" --daemon", std::env::current_exe()?.display()));
            reg::RegSetValueExW(hk, w("HUE").as_ptr(), 0, reg::REG_SZ, cmd.as_ptr() as *const u8, (cmd.len() * 2) as u32)
        } else { reg::RegDeleteValueW(hk, w("HUE").as_ptr()); 0 };
        reg::RegCloseKey(hk);
        if r != 0 { (if crate::i18n::en() { bail!("could not write autostart") } else { bail!("не удалось записать автозапуск") }) }
    }
    Ok(())
}

/// Поток глобальных горячих клавиш. keys: (id, "Ctrl+Shift+F2"). Возвращает id потока (для остановки).
pub fn hotkeys(keys: Vec<(i32, String)>, on: impl Fn(i32) + Send + 'static) -> (u32, Vec<String>) {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let tid = unsafe { windows_sys::Win32::System::Threading::GetCurrentThreadId() };
        let mut bad = vec![];
        for (id, k) in &keys {
            match crate::bright::parse_hotkey(k) {
                Some((m, vk)) if unsafe { kb::RegisterHotKey(null_mut(), *id, m | kb::MOD_NOREPEAT, vk) } != 0 => {}
                _ => bad.push(k.clone()),
            }
        }
        let _ = tx.send((tid, bad));
        let mut msg: wm::MSG = unsafe { std::mem::zeroed() };
        while unsafe { wm::GetMessageW(&mut msg, null_mut(), 0, 0) } > 0 {
            if msg.message == wm::WM_HOTKEY { on(msg.wParam as i32) }
        }
        for (id, _) in &keys { unsafe { kb::UnregisterHotKey(null_mut(), *id) }; }
    });
    rx.recv().unwrap_or((0, vec![]))
}
pub fn stop_hotkeys(tid: u32) { if tid != 0 { unsafe { wm::PostThreadMessageW(tid, wm::WM_QUIT, 0, 0) }; } }
