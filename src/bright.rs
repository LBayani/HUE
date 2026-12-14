//! Авто-яркость: кривая «освещённость → кд/м²», калибровочные таблицы DDC → кд/м², горячие клавиши.
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct MonBright { pub managed: bool, /// (значение DDC 0..100, кд/м²)
    pub table: Vec<(u32, f64)>, pub last: Option<u32> }
impl Default for MonBright { fn default() -> Self { MonBright { managed: true, table: vec![], last: None } } }

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Bright {
    pub enabled: bool, pub autostart: bool, pub auto: bool, pub interval_s: u64,
    pub lux_lo: f64, pub lux_hi: f64, pub nits_lo: f64, pub nits_hi: f64,
    pub smooth: f64, pub offset: f64, pub step_pct: f64,
    pub key_up: String, pub key_down: String, pub key_auto: String,
    pub mons: std::collections::HashMap<String, MonBright>,
}
impl Default for Bright {
    fn default() -> Self { Bright { enabled: false, autostart: false, auto: true, interval_s: 5, lux_lo: 5.0, lux_hi: 400.0, nits_lo: 60.0, nits_hi: 160.0,
        smooth: 0.3, offset: 1.0, step_pct: 10.0, key_up: "F14".into(), key_down: "F13".into(), key_auto: "Ctrl+Shift+F3".into(), mons: Default::default() } }
}
impl Bright {
    /// Целевая яркость по освещённости: логарифмическая интерполяция между (lux_lo, nits_lo) и (lux_hi, nits_hi), × ручная поправка.
    pub fn target(&self, lux: f64) -> f64 {
        let (a, b) = (self.lux_lo.max(0.1).ln(), self.lux_hi.max(self.lux_lo + 0.1).ln());
        let t = ((lux.max(0.1).ln() - a) / (b - a)).clamp(0.0, 1.0);
        (self.nits_lo + (self.nits_hi - self.nits_lo) * t) * self.offset
    }
}
/// Значение DDC, дающее яркость nits (линейная интерполяция по таблице, монотонность обеспечивается).
pub fn ddc_for(table: &[(u32, f64)], nits: f64) -> Option<u32> {
    if table.len() < 2 { return None }
    let mut t = table.to_vec();
    t.sort_by_key(|p| p.0);
    for i in 1..t.len() { if t[i].1 < t[i - 1].1 { t[i].1 = t[i - 1].1 } }
    if nits <= t[0].1 { return Some(t[0].0) }
    for w in t.windows(2) {
        if nits <= w[1].1 {
            let d = w[1].1 - w[0].1;
            let f = if d <= 0.0 { 1.0 } else { (nits - w[0].1) / d };
            return Some((w[0].0 as f64 + f * (w[1].0 as f64 - w[0].0 as f64)).round() as u32);
        }
    }
    Some(t[t.len() - 1].0)
}
/// Яркость (кд/м²) при значении DDC.
pub fn nits_at(table: &[(u32, f64)], v: u32) -> Option<f64> {
    if table.len() < 2 { return None }
    let mut t = table.to_vec(); t.sort_by_key(|p| p.0);
    let x = v as f64;
    for w in t.windows(2) { if x <= w[1].0 as f64 { let f = (x - w[0].0 as f64) / ((w[1].0 - w[0].0).max(1) as f64); return Some(w[0].1 + f * (w[1].1 - w[0].1)) } }
    Some(t[t.len() - 1].1)
}
/// Разбор сочетания вида «Ctrl+Shift+F2» → (модификаторы Win32, VK).
pub fn parse_hotkey(s: &str) -> Option<(u32, u32)> {
    let mut m = 0u32; let mut vk = None;
    for p in s.split('+').map(|p| p.trim().to_ascii_lowercase()) {
        match p.as_str() {
            "ctrl" | "control" => m |= 2, "shift" => m |= 4, "alt" => m |= 1, "win" => m |= 8,
            "up" => vk = Some(0x26), "down" => vk = Some(0x28), "pageup" => vk = Some(0x21), "pagedown" => vk = Some(0x22),
            k if k.starts_with('f') && k.len() > 1 => vk = k[1..].parse::<u32>().ok().filter(|n| (1..=24).contains(n)).map(|n| 0x6F + n),
            k if k.len() == 1 && k.chars().all(|c| c.is_ascii_alphanumeric()) => vk = Some(k.to_ascii_uppercase().as_bytes()[0] as u32),
            _ => return None,
        }
    }
    vk.map(|v| (m, v))
}

#[cfg(test)]
mod t {
    use super::*;
    #[test]
    fn curve_and_tables() {
        let b = Bright::default();
        assert!((b.target(1.0) - 60.0).abs() < 1e-9 && (b.target(1000.0) - 160.0).abs() < 1e-9);
        let mid = b.target((5.0f64 * 400.0).sqrt());
        assert!((mid - 110.0).abs() < 1e-6);
        let tab = vec![(0, 40.0), (50, 120.0), (100, 250.0)];
        assert_eq!(ddc_for(&tab, 120.0), Some(50));
        assert_eq!(ddc_for(&tab, 10.0), Some(0));
        assert_eq!(ddc_for(&tab, 185.0), Some(75));
        assert!((nits_at(&tab, 75).unwrap() - 185.0).abs() < 1e-9);
    }
    #[test]
    fn hotkeys() {
        assert_eq!(parse_hotkey("Ctrl+Shift+F2"), Some((6, 0x71)));
        assert_eq!(parse_hotkey("F13"), Some((0, 0x7C)));
        assert_eq!(parse_hotkey("F14"), Some((0, 0x7D)));
        assert_eq!(parse_hotkey("Alt+Up"), Some((1, 0x26)));
        assert_eq!(parse_hotkey("Ctrl+B"), Some((2, b'B' as u32)));
        assert_eq!(parse_hotkey("Ctrl+Foo"), None);
    }
}
