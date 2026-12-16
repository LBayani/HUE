//! Датчики: общий интерфейс, MockBackend, Pantone Huey по HID (только чтение EEPROM).
use crate::color::V3;
use crate::fit::Vcgt;
use crate::sim::{VDisplay, VSensor};
use anyhow::Result;
use std::sync::{Arc, Mutex};

pub trait Sensor: Send {
    fn name(&self) -> String;
    /// Сырые XYZ (кд/м²) по заводской матрице датчика.
    fn measure(&mut self) -> Result<V3>;
    fn ambient_lux(&mut self) -> Result<Option<f64>> { Ok(None) }
    fn eeprom(&mut self) -> Result<Option<Vec<u8>>> { Ok(None) }
    /// Время накопления на ярких патчах, с (быстро ≈ 0,2, точно ≈ 1,0).
    fn set_integration(&mut self, _t: f64) {}
}

/// Состояние виртуального стенда: что показано на каком дисплее и какие кривые загружены.
pub struct Rig { pub level: Vec<f64>, pub displays: Vec<VDisplay>, pub shown: Option<(usize, [u8; 3])>, pub vcgt: Vec<Vcgt>, pub gains: Vec<[f64; 3]> }
pub struct Mock { pub rig: Arc<Mutex<Rig>>, pub s: VSensor }
impl Sensor for Mock {
    fn name(&self) -> String { crate::i18n::tr("Виртуальный датчик (Mock)", "Virtual sensor (mock)").into() }
    fn measure(&mut self) -> Result<V3> {
        std::thread::sleep(std::time::Duration::from_millis(30));
        let r = self.rig.lock().unwrap();
        let Some((d, rgb)) = r.shown else { return Ok([0.0; 3]) };
        let k = r.level.get(d).copied().unwrap_or(1.0);
        let g = r.gains.get(d).copied().unwrap_or([1.0; 3]);
        let x = r.displays[d % r.displays.len()].show_g(rgb, &r.vcgt[d], g).map(|v| v * k);
        drop(r);
        Ok(self.s.read(x))
    }
    fn ambient_lux(&mut self) -> Result<Option<f64>> { Ok(Some(20.0)) }
}

#[cfg(windows)]
pub use huey::Huey;
#[cfg(windows)]
mod huey {
    use super::*;
    use anyhow::{bail, Context};
    const CLOCK: f64 = 1e-6;
    const CAL_FACTOR: f64 = 3.428;
    const AMB_SCALE: f64 = 0.018_133;

    pub struct Huey { pub t_int: f64, dev: hidapi::HidDevice, pub serial: u32, pub lcd: [[f64; 3]; 3], pub dark: [f64; 3], pub status: String }
    impl Huey {
        pub fn open() -> Result<Huey> {
            let api = hidapi::HidApi::new()?;
            let (dev, code): (hidapi::HidDevice, &[u8]) = if let Ok(d) = api.open(0x0971, 0x2005) { (d, b"GrMb" as &[u8]) }
                else { (api.open(0x0765, 0x5001).context(crate::i18n::tr("Huey не найден (VID 0971 / PID 2005)", "Huey not found (VID 0971 / PID 2005)"))?, b"huyL" as &[u8]) };
            let mut h = Huey { t_int: 0.2, dev, serial: 0, lcd: [[0.0; 3]; 3], dark: [0.0; 3], status: String::new() };
            let (st, txt) = h.status()?;
            if st != 0 { let mut p = code.to_vec(); p.resize(7, 0); h.cmd(0x0E, &p, 20000)?; }
            let (st, txt2) = h.status()?;
            if st != 0 { if crate::i18n::en() { bail!("Could not unlock the Huey (status {st:#x})") } else { bail!("Не удалось разблокировать Huey (статус {st:#x})") } }
            h.status = if txt2.is_empty() { txt } else { txt2 };
            h.serial = u32::from_be_bytes(h.regs(0x00, 4)?.try_into().unwrap());
            for i in 0..9 { h.lcd[i / 3][i % 3] = h.reg_f32(0x04 + 4 * i as u8)? }
            for i in 0..3 { h.dark[i] = h.reg_f32(0x67 + 4 * i as u8)? }
            Ok(h)
        }
        fn read8(&self, to: i32) -> Result<[u8; 8]> {
            let mut b = [0u8; 9];
            let n = self.dev.read_timeout(&mut b, to)?;
            let s = if n == 9 && b[0] == 0 { &b[1..9] } else { &b[..n] };
            if s.len() != 8 { if crate::i18n::en() { bail!("HID: expected 8 bytes, got {n}") } else { bail!("HID: ожидалось 8 байт, получено {n}") } }
            Ok(s.try_into().unwrap())
        }
        fn cmd(&self, c: u8, p: &[u8], to2: i32) -> Result<(u8, [u8; 6])> {
            let mut r = [0u8; 9];
            r[1] = c; r[2..2 + p.len()].copy_from_slice(p);
            self.dev.write(&r)?;
            let mut x = self.read8(2000)?;
            let mut n = 0;
            while x[0] == 0x90 { n += 1; if n > 5 { if crate::i18n::en() { bail!("Huey is busy") } else { bail!("Huey занят") } } x = self.read8(to2)?; }
            if x[1] != c { if crate::i18n::en() { bail!("Huey: command {c:#x} echo mismatch") } else { bail!("Huey: эхо команды {c:#x} не совпало") } }
            if c != 0 && x[0] == 0xC0 { if crate::i18n::en() { bail!("Huey is locked") } else { bail!("Huey заблокирован") } }
            if c != 0 && x[0] != 0 { if crate::i18n::en() { bail!("Huey rejected command {c:#x} (status {:#x})", x[0]) } else { bail!("Huey отклонил команду {c:#x} (статус {:#x})", x[0]) } }
            Ok((x[0], x[2..8].try_into().unwrap()))
        }
        fn status(&self) -> Result<(u8, String)> {
            let (s, d) = self.cmd(0x00, &[], 2000)?;
            Ok((s, d.iter().take_while(|&&c| c != 0).map(|&c| c as char).collect()))
        }
        fn reg(&self, a: u8) -> Result<u8> {
            let (_, d) = self.cmd(0x08, &[a], 2000)?;
            if d[0] != a { if crate::i18n::en() { bail!("EEPROM: address {a:#x} mismatch") } else { bail!("EEPROM: адрес {a:#x} не совпал") } }
            Ok(d[1])
        }
        fn regs(&self, a: u8, n: usize) -> Result<Vec<u8>> { (0..n).map(|i| self.reg(a + i as u8)).collect() }
        fn reg_f32(&self, a: u8) -> Result<f64> {
            let b: [u8; 4] = self.regs(a, 4)?.try_into().unwrap();
            let v = f32::from_be_bytes(b) as f64;
            Ok(if b == [0xFF; 4] || !v.is_finite() { 0.0 } else { v })
        }
        fn period(&self, e: [u32; 3]) -> Result<[f64; 3]> {
            let mut p = vec![];
            for x in e { p.extend((x.clamp(1, 65535) as u16).to_be_bytes()) }
            let (_, r) = self.cmd(0x16, &p, 25000)?;
            let (_, g) = self.cmd(0x02, &[], 2000)?;
            let (_, b) = self.cmd(0x03, &[], 2000)?;
            Ok([r, g, b].map(|d| u32::from_be_bytes([d[0], d[1], d[2], d[3]]) as f64))
        }
    }
    impl Sensor for Huey {
        fn name(&self) -> String { format!("Pantone Huey, s/n {} ({})", self.serial, self.status) }
        fn measure(&mut self) -> Result<V3> {
            let r2 = self.period([1, 1, 1])?;
            let poll = 1.0 / CLOCK;
            let tgt = poll * self.t_int; // целевое время накопления в тиках
            let e: [u32; 3] = r2.map(|c| if c <= 0.0 { 1 } else if tgt > 1999.5 * c { 2000 } else { ((tgt / c).floor() + 0.5).max(1.0) as u32 });
            let counts = if e.iter().any(|&x| x > 1) {
                let r3 = self.period(e)?;
                [0, 1, 2].map(|i| if e[i] == 1 { 0.5 * (r2[i] + r3[i]) } else { r3[i] })
            } else { r2 };
            let rgb = [0, 1, 2].map(|i| {
                let f = if counts[i] <= 0.0 { 0.0 } else { e[i] as f64 / (counts[i] * 2.0 * CLOCK) };
                (f - self.dark[i]).max(0.0001)
            });
            Ok(crate::color::mul(&self.lcd, rgb).map(|v| v * CAL_FACTOR))
        }
        fn ambient_lux(&mut self) -> Result<Option<f64>> {
            let (_, d) = self.cmd(0x17, &[0x03, 0x00], 10000)?;
            Ok(Some(u32::from_be_bytes([d[1], d[2], d[3], d[4]]) as f64 * AMB_SCALE))
        }
        fn eeprom(&mut self) -> Result<Option<Vec<u8>>> { Ok(Some(self.regs(0, 0xA0)?)) }
        fn set_integration(&mut self, t: f64) { self.t_int = t.clamp(0.05, 2.0) }
    }
}
