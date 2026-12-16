#![cfg_attr(windows, windows_subsystem = "windows")]
//! HUE — сведение цвета мониторов по эталону ASUS ProArt. GUI + мастер.
// Числовой код (матрицы 3×3, кривые по каналам) читается яснее с индексами; длинные типы — кортежи состояния UI.
#![allow(clippy::needless_range_loop, clippy::type_complexity)]
use anyhow::{anyhow, Result};
use eframe::egui::{self, Color32, RichText, ViewportBuilder, ViewportId};
use hue::i18n::tr;
use hue::{bright::*, color::*, export, fit::*, report, sensor::*, sim::*};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

#[derive(Clone, Debug)]
struct Mon { title: String, id: String, dev: String, rect: [i32; 4], px_mm: f64, device_id: String }
#[cfg(windows)]
fn monitors() -> Vec<Mon> {
    hue::win::monitors().into_iter().map(|m| Mon { title: m.title(), id: m.id(), px_mm: m.px_per_mm(), dev: m.dev, rect: m.rect, device_id: m.device_id }).collect()
}
#[cfg(not(windows))]
fn monitors() -> Vec<Mon> {
    (0..2).map(|i| Mon { title: (if hue::i18n::en() { format!("Virtual monitor {}", i + 1) } else { format!("Виртуальный монитор {}", i + 1) }), id: format!("VIRT{i}"), dev: format!("VIRT{i}"), rect: [i * 1920, 0, i * 1920 + 1920, 1080], px_mm: 3.6, device_id: String::new() }).collect()
}

fn now() -> u64 { SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs() }
fn days(t: u64) -> f64 { (now().saturating_sub(t)) as f64 / 86400.0 }
fn v2vec(v: &Vcgt) -> Vec<Vec<u16>> { v.iter().map(|c| c.to_vec()).collect() }
fn vec2v(v: &[Vec<u16>]) -> Vcgt { let mut o = vcgt_identity(); for (oc, x) in o.iter_mut().zip(v) { let n = 256.min(x.len()); oc[..n].copy_from_slice(&x[..n]) } o }
/// Папка данных: рядом с hue.exe (переносная версия), а если туда писать нельзя (Program Files) —
/// в %APPDATA%\HUE. Выбор делается один раз за запуск.
fn data_dir() -> PathBuf {
    static D: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    D.get_or_init(|| {
        let local = std::env::current_exe().ok().and_then(|p| p.parent().map(|p| p.to_path_buf())).unwrap_or_default().join("data");
        let writable = std::fs::create_dir_all(&local).is_ok() && { let t = local.join(".write_test"); let ok = std::fs::write(&t, b"").is_ok(); let _ = std::fs::remove_file(&t); ok };
        if writable { return local }
        let base = std::env::var_os("APPDATA").or_else(|| std::env::var_os("XDG_CONFIG_HOME")).map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config"))).unwrap_or_else(std::env::temp_dir);
        let d = base.join("HUE");
        let _ = std::fs::create_dir_all(&d); d
    }).clone()
}

#[derive(Serialize, Deserialize, Clone, Default)]
struct SensorCorr { #[serde(default)] per_patch: Vec<([u8; 3], f64, f64, f64)>, m: M3, date: u64, ref_id: String, de_before: f64, de_after: f64, gamma: f64, mode: String }
#[derive(Serialize, Deserialize, Clone, Default)]
struct Target { #[serde(default = "yes")] enabled: bool, #[serde(default)] narrow: f64, #[serde(default)] gamut_m: Option<M3>, #[serde(default)] gamut_icc: String, #[serde(default)] gamut_on: bool, #[serde(default)] manual: Manual, #[serde(default)] gap: f64, #[serde(default)] final_meas: Vec<Meas>, vcgt: Vec<Vec<u16>>, backup: Vec<Vec<u16>>, scale: f64, ramp_meas: Vec<Meas>, ramp_vcgt: Vec<Vec<u16>>, warm: f64, tint: f64, verdict: Option<Verdict>, icc: String, date: u64 }
#[derive(Serialize, Deserialize, Clone)]
struct Store { #[serde(default = "yes")] loader: bool, #[serde(default)] cfg_ver: u32, #[serde(default = "yes")] mcp: bool, #[serde(default)] precise_match: bool, #[serde(default)] winphys: HashMap<String, [i32; 4]>, #[serde(default)] lang: Option<String>, #[serde(default)] synth_ref: bool, #[serde(default)] synth_nits: f64, #[serde(default)] winpos: HashMap<String, [f32; 2]>, #[serde(default)] bright: Bright, #[serde(default)] precise: bool, #[serde(default)] win: HashMap<String, [f32; 2]>, sensor: Option<SensorCorr>, reference: Vec<Meas>, ref_id: String, ref_date: u64, passport: String, targets: HashMap<String, Target>, patch_mm: f64, delay_ms: u64, primaries: String, iters: usize }
fn yes() -> bool { true }
impl Default for Store {
    fn default() -> Self { Store { loader: true, cfg_ver: 2, mcp: true, precise_match: false, winphys: HashMap::new(), lang: None, synth_ref: false, synth_nits: 120.0, winpos: HashMap::new(), bright: Bright::default(), precise: false, win: HashMap::new(), sensor: None, reference: vec![], ref_id: String::new(), ref_date: 0, targets: HashMap::new(), patch_mm: 140.0, delay_ms: 150, primaries: "sRGB".into(), iters: 3,
        passport: hue::i18n::tr("PA279CRV: Preset sRGB, яркость 50, контраст 80, 6500K, Gamma 2.2, вход Full, Gain не трогать", "PA279CRV: Preset sRGB, brightness 50, contrast 80, 6500K, Gamma 2.2, input Full, do not touch Gain").into() } }
}
impl Store {
    fn path() -> PathBuf { data_dir().join("hue.json") }
    fn load() -> Store { let mut s: Store = std::fs::read_to_string(Self::path()).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
        if s.cfg_ver < 2 {
            // однократный перенос со старых версий: прежние значения по умолчанию были неудачными
            if s.patch_mm < 120.0 { s.patch_mm = 140.0 }
            if s.delay_ms >= 500 { s.delay_ms = 150 }
            if s.bright.key_up == "Ctrl+Shift+F2" { s.bright.key_up = "F14".into() }
            if s.bright.key_down == "Ctrl+Shift+F1" { s.bright.key_down = "F13".into() }
            s.cfg_ver = 2;
        }
        s.patch_mm = s.patch_mm.clamp(60.0, 300.0); s.delay_ms = s.delay_ms.clamp(50, 2000);
        s }
    fn save(&self) { if let Ok(j) = serde_json::to_string_pretty(self) { let p = Self::path(); let tmp = p.with_extension("json.tmp"); if std::fs::write(&tmp, j).is_ok() { let _ = std::fs::rename(&tmp, &p); } } }
    fn corr(&self) -> M3 { self.sensor.as_ref().map(|s| s.m).unwrap_or([[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]]) }
    fn prim(&self) -> [[f64; 2]; 3] { if self.primaries == "P3" { P3 } else { SRGB } }
}

/// Идёт фоновое задание (замер): демон авто-яркости в это время подсветку не меняет.
static JOB_BUSY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Общее состояние UI ↔ рабочий поток.
#[derive(Default)]
struct Sh { mres: serde_json::Value, drawn: Option<(usize, [u8; 3])>, seen: Option<([u8; 3], V3, Option<V3>, f64)>, wait_go: bool, go: bool, paused: bool, rows: Vec<([u8; 3], f64, V3)>, patches: Vec<(usize, [u8; 3])>, status: String, progress: f32, log: Vec<String>, busy: bool, stop: bool, live: Option<V3> }
impl Sh { fn log(&mut self, s: impl Into<String>) { let s = s.into(); self.status = s.clone(); self.log.push(s); } }

/// Управление кривыми видеокарты (реальные или виртуальные).
#[derive(Clone)]
struct Ramps { rig: Option<Arc<Mutex<Rig>>>, #[cfg_attr(not(windows), allow(dead_code))] devs: Vec<String> }
impl Ramps {
    fn set(&self, i: usize, v: &Vcgt) -> Result<()> {
        if let Some(r) = &self.rig { r.lock().unwrap().vcgt[i] = *v; return Ok(()) }
        #[cfg(windows)] { return hue::win::set_ramp(&self.devs[i], v) }
        #[allow(unreachable_code)] Ok(())
    }
    fn get(&self, i: usize) -> Vcgt {
        if let Some(r) = &self.rig { return r.lock().unwrap().vcgt[i] }
        #[cfg(windows)] { if let Ok(v) = hue::win::get_ramp(&self.devs[i]) { return v } }
        vcgt_identity()
    }
}

struct Ctx { web: Option<Arc<Mutex<hue::web::WebState>>>, total: usize, done: usize, armed: bool, sh: Arc<Mutex<Sh>>, sensor: Box<dyn Sensor>, ramps: Ramps, rig: Option<Arc<Mutex<Rig>>>, ui: egui::Context, delay: u64, undo_ddc: Vec<(usize, String, u8, u32)>, opened: std::cell::Cell<Option<(usize, Instant)>> }
impl Ctx {
    fn show(&self, items: Vec<(usize, [u8; 3])>) {
        // окно на этом мониторе только что появилось — ему нужно время встать на место (под датчик)
        match items.last() { Some(&(m, _)) => { if self.opened.get().map(|x| x.0) != Some(m) { self.opened.set(Some((m, Instant::now()))) } } None => self.opened.set(None) }
        if let Some(r) = &self.rig { r.lock().unwrap().shown = items.last().copied() }
        if let Some(w) = &self.web { w.lock().unwrap().set(items.iter().find(|x| x.0 == WEB).map(|x| x.1)) }
        self.sh.lock().unwrap().patches = items;
        self.ui.request_repaint();
    }
    /// Ждём, пока окно реально нарисует новый цвет, затем короткая пауза на отклик матрицы.
    fn wait_drawn(&self, mon: usize, rgb: [u8; 3]) {
        if mon == WEB {
            // ждём подтверждения от страницы, что кадр нарисован, + запас на экран телефона
            if let Some(w) = &self.web {
                let t = Instant::now();
                loop { let s = w.lock().unwrap(); if s.acked >= s.seq || t.elapsed() > Duration::from_secs(3) { break } drop(s); std::thread::sleep(Duration::from_millis(10)) }
            }
            std::thread::sleep(Duration::from_millis(self.delay + 150));
            return;
        }
        if self.rig.is_none() {
            let t = Instant::now();
            while self.sh.lock().unwrap().drawn != Some((mon, rgb)) && t.elapsed() < Duration::from_millis(1500) { std::thread::sleep(Duration::from_millis(5)) }
            std::thread::sleep(Duration::from_millis(20)); // кадр дошёл до монитора
            if let Some((m, t0)) = self.opened.get().filter(|x| x.0 == mon) { let _ = m; let e = t0.elapsed(); if e < Duration::from_millis(1200) { std::thread::sleep(Duration::from_millis(1200) - e) } }
        }
        std::thread::sleep(Duration::from_millis(self.delay));
    }
    fn web_phase(&self, p: &str) { if let Some(w) = &self.web { w.lock().unwrap().phase(p) } }
    fn stopped(&self) -> bool { self.sh.lock().unwrap().stop }
    fn read(&mut self, n: usize) -> Result<V3> {
        let mut a = [0.0; 3];
        for _ in 0..n { let x = self.sensor.measure()?; for i in 0..3 { a[i] += x[i] / n as f64 } }
        Ok(a)
    }
    /// Измерить набор патчей на мониторе mon.
    /// Ждать «Пуск» (один раз за задание) и снятия паузы.
    fn gate(&mut self, mon: usize) -> Result<()> {
        if !self.armed {
            self.show(vec![(mon, [128; 3])]);
            if mon == WEB { self.web_phase("wait") }
            { let mut s = self.sh.lock().unwrap(); s.wait_go = true; s.status = hue::i18n::tr("Повесьте датчик на серый квадрат и нажмите «Пуск»", "Place the sensor on the grey square and press “Start”").into(); }
            self.ui.request_repaint();
            while !self.sh.lock().unwrap().go { if self.stopped() { return Err(if hue::i18n::en() { anyhow!("Stopped by user") } else { anyhow!("Остановлено пользователем") }) } std::thread::sleep(Duration::from_millis(50)) }
            self.sh.lock().unwrap().wait_go = false;
            if mon == WEB { self.web_phase("measure") }
            self.armed = true;
        }
        while self.sh.lock().unwrap().paused { if self.stopped() { break } std::thread::sleep(Duration::from_millis(50)) }
        if self.stopped() { return Err(if hue::i18n::en() { anyhow!("Stopped by user") } else { anyhow!("Остановлено пользователем") }) }
        Ok(())
    }
    fn run(&mut self, mon: usize, set: &[[u8; 3]], corr: &M3, what: &str) -> Result<Vec<Meas>> { self.run_x(mon, set, corr, what, &|_, _| None) }
    /// expect(rgb, уже измеренное) — ожидаемые XYZ для показа отклонения.
    fn run_x(&mut self, mon: usize, set: &[[u8; 3]], corr: &M3, what: &str, expect: &dyn Fn([u8; 3], &[Meas]) -> Option<V3>) -> Result<Vec<Meas>> {
        let mut out: Vec<Meas> = vec![];
        // яркость белого: из уже снятого белого, иначе грубая оценка в кд/м² (до белого в шкале серого)
        let mut yw: Option<f64> = None;
        for (k, &rgb) in set.iter().enumerate() {
            self.gate(mon)?;
            self.show(vec![(mon, rgb)]);
            self.wait_drawn(mon, rgb);
            let raw = self.read(1)?;
            let dark = raw[1] < 0.05 * yw.unwrap_or(160.0); // < ~8 кд/м², пока белый не снят
            let raw = if dark { let more = self.read(2)?; [0, 1, 2].map(|i| (raw[i] + 2.0 * more[i]) / 3.0) } else { raw }; // тёмные патчи — 3 замера
            if rgb == [255; 3] { yw = Some(raw[1]) }
            let xyz = mul(corr, raw);
            let dev = expect(rgb, &out).map(|e| {
                let wp = expect([255; 3], &out).unwrap_or(e);
                (de_xyz(e, xyz, wp), [0, 1, 2].map(|i| if e[i].abs() > 1e-6 { (xyz[i] / e[i] - 1.0) * 100.0 } else { 0.0 }))
            });
            let wy = expect([255; 3], &out).map(|w| w[1]).or(out.iter().find(|m| m.rgb == [255; 3]).map(|m| m.xyz[1])).unwrap_or(xyz[1].max(1e-6));
            { let mut s = self.sh.lock().unwrap(); s.seen = Some((rgb, xyz, dev.map(|_| expect(rgb, &out).unwrap()), wy)); s.progress = if self.total > 0 { ((self.done + k + 1) as f32 / self.total as f32).min(1.0) } else { (k + 1) as f32 / set.len() as f32 };
              s.status = match dev { Some((d, p)) => format!("{what}: {}/{} RGB {:?} → ΔE {:.2} · X {:+.1}% Y {:+.1}% Z {:+.1}%", k + 1, set.len(), rgb, d, p[0], p[1], p[2]),
                  None => format!("{what}: {}/{} RGB {:?} → Y {:.2}", k + 1, set.len(), rgb, xyz[1]) };
              if let Some((d, p)) = dev { s.rows.push((rgb, d, p)) }
              if mon == WEB && let Some(w) = &self.web { w.lock().unwrap().progress = s.progress } }
            out.push(Meas { rgb, raw, xyz });
        }
        // контроль дрейфа/сдвига датчика по белому
        if let Some(w0) = out.iter().find(|m| m.rgb == [255; 3]).map(|m| m.raw[1]) {
            self.show(vec![(mon, [255; 3])]);
            self.wait_drawn(mon, [255; 3]);
            let w1 = self.read(1)?[1];
            if w0 <= 1e-3 { return Err(if hue::i18n::en() { anyhow!("The sensor does not see the screen (white reads zero)") } else { anyhow!("Датчик не видит экран (белый = 0)") }) }
            if (w1 - w0).abs() / w0 > 0.02 { return Err(if hue::i18n::en() { anyhow!("White changed by {:.1}% — the sensor moved or the monitor has not warmed up", (w1 - w0) / w0 * 100.0) } else { anyhow!("Белый изменился на {:.1}% — датчик сдвинулся или монитор не прогрелся", (w1 - w0) / w0 * 100.0) }) }
        }
        self.done += set.len();
        Ok(out)
    }
}

/// Псевдо-«монитор»: экран телефона/Mac через веб-страницу.
const WEB: usize = usize::MAX;
const I3: M3 = [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]];

// ---------- рабочие операции (выполняются в фоне) ----------
fn do_sensor_cal(c: &mut Ctx, st: &Arc<Mutex<Store>>, ri: usize, rid: &str) -> Result<String> {
    // экран Apple в Safari: цвета страницы — sRGB с управлением цветом
    let prim = if ri == WEB { SRGB } else { st.lock().unwrap().prim() };
    let m = c.run_x(ri, &patchset("sensorcal"), &I3, hue::i18n::tr("Проверяю датчик", "Checking the sensor"),
        &|rgb, done| done.iter().find(|x| x.rgb == [255; 3]).map(|w| truth_xyz(rgb, prim, 2.16, w.raw[1])))?;
    let f = sensor_calibration(&m, prim).ok_or(if hue::i18n::en() { anyhow!("not enough patches") } else { anyhow!("не хватает патчей") })?;
    // защита от испорченной поправки: экран эталона в sRGB даёт гамму ~2.2 и остаток ΔE в пределах нескольких единиц.
    // Если нет — датчик лежал мимо окна, яркость менялась во время замера или эталон не в sRGB: такую поправку не сохраняем.
    if !(1.6..=2.9).contains(&f.gamma) || f.de_after > 4.0 || !f.m.iter().flatten().all(|x| x.is_finite()) {
        return Err(if hue::i18n::en() { anyhow!("The sensor check does not look right (grey gamma {:.2}, residual ΔE {:.1}). Make sure the sensor lies flat on the patch window, the reference is in sRGB mode and auto-brightness is off, then repeat. The previous sensor correction is kept.", f.gamma, f.de_after) }
            else { anyhow!("Проверка датчика выглядит неправдоподобно (гамма серых {:.2}, остаток ΔE {:.1}). Проверьте, что датчик плотно лежит на окне с цветом, эталон в режиме sRGB, авто-яркость выключена, и повторите. Прежняя поправка датчика сохранена.", f.gamma, f.de_after) });
    }
    let mut s = st.lock().unwrap();
    s.sensor = Some(SensorCorr { per_patch: f.per_patch.clone(), m: f.m, date: now(), ref_id: rid.into(), de_before: f.de_before, de_after: f.de_after, gamma: f.gamma, mode: s.primaries.clone() });
    let mut w = String::new();
    // 2.16 — заводская гамма ASUS ProArt в режиме sRGB; для других эталонов не проверяем
    if ri != WEB && rid.starts_with("AUS") && (f.gamma - 2.16).abs() > 0.1 { w += hue::i18n::tr(" Внимание: похоже, настройки эталона изменились (проверьте режим sRGB).", " Warning: the reference settings seem to have changed (check sRGB mode).") }
    if ri == WEB && f.de_after > 2.0 { w += hue::i18n::tr(" Внимание: большой остаток — проверьте, что True Tone и Night Shift выключены.", " Warning: large residual — make sure True Tone and Night Shift are off.") }
    Ok(if hue::i18n::en() { format!("sensor error {:.1} → {:.1}.{w}", f.de_before, f.de_after) } else { format!("ошибка датчика {:.1} → {:.1}.{w}", f.de_before, f.de_after) })
}
fn do_reference(c: &mut Ctx, st: &Arc<Mutex<Store>>, ri: usize, rid: &str) -> Result<String> {
    let corr = st.lock().unwrap().corr();
    let m = c.run(ri, &patchset("standard"), &corr, hue::i18n::tr("Запоминаю цвета эталона", "Recording reference colours"))?;
    let w = m.iter().find(|x| x.rgb == [255; 3]).unwrap().xyz;
    let mut s = st.lock().unwrap();
    s.reference = m; s.ref_id = rid.into(); s.ref_date = now(); s.synth_ref = false;
    Ok(if hue::i18n::en() { format!("white luminance {:.0} cd/m²", w[1]) } else { format!("яркость белого {:.0} кд/м²", w[1]) })
}
fn do_match(c: &mut Ctx, st: &Arc<Mutex<Store>>, ti: usize, tm: &Mon, rname: &str) -> Result<String> {
    let (corr, reference, iters, precise) = { let s = st.lock().unwrap(); (s.corr(), s.reference.clone(), if s.precise_match { s.iters.max(5) } else { s.iters }, s.precise_match) };
    let man = st.lock().unwrap().targets.get(&tm.id).map(|t| t.manual.clone()).unwrap_or_default();
    if reference.is_empty() { return Err(if hue::i18n::en() { anyhow!("do step 2 (reference) first") } else { anyhow!("сначала выполните шаг 2 (эталон)") }) }
    let backup = c.ramps.get(ti);
    let lin = vcgt_identity();
    c.ramps.set(ti, &lin)?;
    let ramp = gray_ramp(if precise { 33 } else { 11 });
    c.total = ramp.len() * (1 + iters) + patchset("quick").len() + patchset("verify").len();
    let native = Model::build(&c.run(ti, &ramp, &corr, hue::i18n::tr("Этап 1 — изучаю монитор", "Stage 1 — studying the monitor"))?, &|_, v| v).ok_or(if hue::i18n::en() { anyhow!("could not measure the monitor") } else { anyhow!("не удалось измерить монитор") })?;
    let rw = reference.iter().find(|m| m.rgb == [255; 3]).unwrap().xyz;
    let (gap, narrow) = Model::build(&reference, &|_, x| x).map(|r| (primaries_gap(&r, &native), gamut_shortfall(&r, &native))).unwrap_or((0.0, 0.0));
    let (warm, tint) = st.lock().unwrap().targets.get(&tm.id).map(|t| (t.warm, t.tint)).unwrap_or((0.0, 0.0));
    let shift = white_shift(rw, warm, tint);
    let sc = lum_scale(&native, rw, &shift);
    let mut v = compute_vcgt(&reference, &native, sc, &shift);
    let mut last = (vec![], lin);
    let mut prev = f64::MAX;
    let mut prev_v = v;
    for it in 0..iters {
        c.ramps.set(ti, &v)?;
        let cur = v;
        let m = c.run_x(ti, &ramp, &corr, &(if hue::i18n::en() { format!("Stage 2 — refining colours, pass {} of {iters} (each pass is more accurate)", it + 1) } else { format!("Этап 2 — уточняю цвета, проход {} из {iters} (каждый проход точнее)", it + 1) }),
            &|rgb, _| ref_expect(&reference, rgb, sc, &shift))?;
        let err = verify_shift(&reference, &m, sc, &shift).gray_mean;
        c.sh.lock().unwrap().log(if hue::i18n::en() { format!("Pass {}: grey difference from reference ΔE {err:.2}", it + 1) } else { format!("Проход {}: отличие серых от эталона ΔE {err:.2}", it + 1) });
        let mdl = Model::build(&m, &|ch, x| vcgt_at(&cur, ch, x)).ok_or_else(|| anyhow!("{}", tr("не удалось построить модель монитора — проверьте датчик", "could not model the monitor — check the sensor")))?;
        let prev_last = std::mem::replace(&mut last, (m, cur));
        if err <= if precise { 0.5 } else { 1.0 } || prev - err < if precise { 0.02 } else { 0.05 } { // совпало или улучшать уже нечего — дальше не крутим
            c.total = c.total.saturating_sub(ramp.len() * (iters - it - 1));
            if err > prev { v = prev_v; last = prev_last } // предыдущие кривые были лучше — и их замеры тоже
            break;
        }
        prev = err;
        prev_v = cur;
        v = compute_vcgt(&reference, &mdl, sc, &shift);
    }
    let v = apply_manual(&v, &man);
    c.ramps.set(ti, &v)?;
    let fin = c.run(ti, &patchset("quick"), &corr, hue::i18n::tr("Этап 3 — сохраняю профиль", "Stage 3 — saving the profile"))?;
    let fm = Model::build(&fin, &|_, x| x).ok_or_else(|| anyhow!("{}", tr("не удалось построить модель монитора — проверьте датчик", "could not model the monitor — check the sensor")))?;
    let refm = Model::build(&reference, &|_, x| x).ok_or_else(|| anyhow!("{}", tr("эталон измерен неполно — повторите шаг «Эталон»", "the reference is incomplete — repeat the “Reference” step")))?;
    let dir = data_dir().join("sessions").join(format!("{}_{}", tm.id, now()));
    std::fs::create_dir_all(&dir)?;
    let icc = dir.join(format!("HUE_{}.icc", tm.id));
    std::fs::write(&icc, export::icc(&format!("HUE {} -> {}", tm.title, rname), &fm, &v))?;
    std::fs::write(dir.join("calibration.cal"), export::cal(&v))?;
    std::fs::write(dir.join("ref_to_target_33.cube"), export::cube_m(&refm, &fm, sc, 33, &man))?;
    // Охват шире эталона → матрица MHC2: Windows 11 сама пересчитывает цвета всего экрана
    let mut gamut_icc = String::new();
    let mut gamut_m = None;
    // только если охват цели покрывает эталон (допуск 5%: крошечный недобор лишь слегка обрежет самый насыщенный цвет)
    if gap > 0.015 && narrow < 0.05
        && let Some(a) = gamut_matrix(&refm, &fm, sc) {
            gamut_m = Some(mhc2_matrix(&a));
            let mut look = refm.clone();
            look.m = look.m.map(|r| r.map(|x| x * sc)); look.black = look.black.map(|x| x * sc); look.white = look.white.map(|x| x * sc);
            let p = dir.join(format!("HUE_{}_gamut.icc", tm.id));
            std::fs::write(&p, export::icc_mhc2(&format!("HUE {} -> {} (gamut)", tm.title, rname), &look, &v, Some(&mhc2_matrix(&a))))?;
            gamut_icc = p.to_string_lossy().into();
        }
    let use_gamut = !gamut_icc.is_empty();
    let cut = (0..3).map(|ch| 1.0 - v[ch][255] as f64 / 65535.0).fold(0.0, f64::max);
    let mut s = st.lock().unwrap();
    let t = s.targets.entry(tm.id.clone()).or_default();
    *t = Target { manual: man.clone(), gap, final_meas: fin.clone(), vcgt: v2vec(&v), backup: if t.backup.is_empty() { v2vec(&backup) } else { t.backup.clone() }, scale: sc,
        ramp_meas: last.0, ramp_vcgt: v2vec(&last.1), warm, tint, verdict: None, icc: icc.to_string_lossy().into(), date: now(), gamut_on: use_gamut, gamut_icc: gamut_icc.clone(), gamut_m, narrow, enabled: true };
    drop(s);
    #[cfg(windows)]
    if c.rig.is_none() { let prof = if use_gamut { PathBuf::from(&gamut_icc) } else { icc.clone() }; if let Err(e) = hue::win::install_icc(&prof, &tm.device_id) { c.sh.lock().unwrap().log(if hue::i18n::en() { format!("Windows profile not assigned: {e}") } else { format!("Профиль Windows не назначен: {e}") }) } }
    if narrow >= 0.05 {
        return Ok(if hue::i18n::en() { format!("This monitor's gamut is narrower than the reference ({:.0}% short on the most saturated colour). Curves match greys and white; the most saturated colours of the reference cannot be shown on this screen.", narrow * 100.0) }
            else { format!("Охват этого монитора уже эталона (самого насыщенного цвета не хватает на {:.0}%). Серые и белый подогнаны; самые насыщенные цвета эталона этот экран показать не может.", narrow * 100.0) });
    }
    if use_gamut {
        return Ok(if hue::i18n::en() { format!("This monitor has a wider gamut than the reference (Δxy {gap:.3}). HUE has turned on automatic gamut matching: Windows 11 now recalculates every colour on this screen to the reference. Press “Check” to confirm. If saturated colours did not change, your graphics driver does not support it — then use the monitor's sRGB mode or the 3D LUT.") }
            else { format!("У этого монитора охват шире эталона (Δxy {gap:.3}). HUE включил автоматическую подгонку охвата: Windows 11 теперь пересчитывает все цвета этого экрана под эталон. Нажмите «Проверить», чтобы убедиться. Если насыщенные цвета не изменились — драйвер видеокарты этого не умеет, тогда используйте режим sRGB монитора или 3D LUT.") });
    }
    Ok(if cut > 0.15 { hue::i18n::tr("Совет: убавьте яркость или цвет кнопками монитора и повторите — так будет плавнее.", "Tip: lower brightness or colour with the monitor buttons and repeat — the result will be smoother.").into() } else { String::new() })
}
/// Баланс белого «кнопками монитора» через DDC/CI: усиление R/G/B и подсветка подбираются так, чтобы белый монитора
/// без всяких кривых совпал с белым эталона. Тогда кривым видеокарты почти нечего исправлять: больше уровней, Windows их не отклоняет.
fn do_hw_balance(c: &mut Ctx, st: &Arc<Mutex<Store>>, ti: usize, tm: &Mon) -> Result<String> {
    let (corr, reference) = { let s = st.lock().unwrap(); (s.corr(), s.reference.clone()) };
    let rw = reference.iter().find(|m| m.rgb == [255; 3]).map(|m| m.xyz).ok_or_else(|| anyhow!("{}", tr("Сначала измерьте эталон (шаг «Эталон»).", "Measure the reference first (“Reference” step).")))?;
    let txy = xyz_to_xy(rw);
    let t1 = xy_to_xyz(txy, 1.0);
    let rig = c.rig.clone();
    let codes = [0x16u8, 0x18, 0x1A];
    let no_rgb = || anyhow!("{}", tr("Монитор не даёт менять R/G/B по DDC/CI. В его меню включите DDC/CI и цветовой режим «Пользовательский» (User), затем повторите.", "The monitor does not allow R/G/B changes over DDC/CI. In its menu turn on DDC/CI and the “User” colour mode, then try again."));
    let (mut g, mut gmax) = ([0i32; 3], [100i32; 3]);
    for (k, code) in codes.iter().enumerate() {
        let (v, m) = vcp_get(&rig, ti, &tm.dev, *code).map_err(|_| no_rgb())?;
        g[k] = v as i32; gmax[k] = m.max(1) as i32;
        c.undo_ddc.push((ti, tm.dev.clone(), *code, v));
    }
    let (b0, _) = vcp_get(&rig, ti, &tm.dev, 0x10).unwrap_or((50, 100));
    c.undo_ddc.push((ti, tm.dev.clone(), 0x10, b0));
    c.ramps.set(ti, &vcgt_identity())?; // меряем «голый» монитор, без кривых видеокарты
    c.total = 24;
    // мониторы применяют команды DDC с задержкой, особенно усиление R/G/B
    let settle = || std::thread::sleep(Duration::from_millis(if rig.is_some() { 10 } else { 2000 }));
    let lab = tr("Баланс белого: меряю белый", "White balance: measuring white");
    fn white(c: &mut Ctx, ti: usize, corr: &M3, lab: &str) -> Result<V3> { Ok(c.run(ti, &[[255; 3]], corr, lab)?[0].xyz) }
    let w_start = white(c, ti, &corr, lab)?;
    // слушается ли монитор команд яркости (в режиме sRGB многие AOC её блокируют)
    let bt = if b0 > 30 { b0 - 20 } else { b0 + 20 };
    vcp_set(&rig, ti, &tm.dev, 0x10, bt)?; settle();
    let w_b = white(c, ti, &corr, lab)?;
    vcp_set(&rig, ti, &tm.dev, 0x10, b0)?; settle();
    let bright_ok = (w_b[1] - w_start[1]).abs() / w_start[1].max(1e-6) > 0.03;
    // итерации: чувствительность белого к каждому каналу → решение «уменьшать только лишние каналы»
    let mut w = white(c, ti, &corr, lab)?;
    let mut rgb_note = String::new();
    'bal: for _ in 0..3 {
        let xy = xyz_to_xy(w);
        if (xy[0] - txy[0]).hypot(xy[1] - txy[1]) < 0.0015 { break }
        let mut j = [[0.0f64; 3]; 3];
        for k in 0..3 {
            let d = if g[k] > 25 { -20 } else { 20 };
            vcp_set(&rig, ti, &tm.dev, codes[k], (g[k] + d) as u32)?; settle();
            let wk = white(c, ti, &corr, lab)?;
            vcp_set(&rig, ti, &tm.dev, codes[k], g[k] as u32)?;
            for r in 0..3 { j[r][k] = (wk[r] - w[r]) / d as f64 }
        }
        settle();
        // отклик белого на шаг 20 по каждому каналу, % от яркости
        let resp: Vec<f64> = (0..3).map(|k| (0..3).map(|r| j[r][k].abs()).sum::<f64>() * 20.0 / w[1].max(1e-6) * 100.0).collect();
        if resp.iter().any(|x| *x < 1.0) {
            // монитор принял команды, но цвет не поменялся — баланс сделают кривые видеокарты
            for k in 0..3 { let _ = vcp_set(&rig, ti, &tm.dev, codes[k], g[k] as u32); }
            rgb_note = if hue::i18n::en() { format!(" R/G/B over DDC barely change the white (R {:.1}%, G {:.1}%, B {:.1}%) — this monitor ignores them; white will be balanced by the curves.", resp[0], resp[1], resp[2]) }
                else { format!(" R/G/B по DDC почти не меняют белый (R {:.1}%, G {:.1}%, B {:.1}%) — монитор их игнорирует; белый выровняют кривые при подгонке.", resp[0], resp[1], resp[2]) };
            break 'bal;
        }
        // W + J·d = s·T: фиксируем один канал (d=0), два других и s ищем; берём вариант, где каналы только убавляются и белый ярче
        let mut best: Option<([f64; 3], f64)> = None;
        for f in 0..3 {
            let (a, b) = ((f + 1) % 3, (f + 2) % 3);
            let m: M3 = [[j[0][a], j[0][b], -t1[0]], [j[1][a], j[1][b], -t1[1]], [j[2][a], j[2][b], -t1[2]]];
            let Some(mi) = inv(&m) else { continue };
            let x = mul(&mi, [-w[0], -w[1], -w[2]]);
            let mut d = [0.0; 3]; d[a] = x[0]; d[b] = x[1];
            let ok = (0..3).all(|k| { let n = g[k] as f64 + d[k]; n >= 5.0 && n <= gmax[k] as f64 + 0.5 }) && x[2] > 0.0;
            if ok && best.map(|(_, s)| x[2] > s).unwrap_or(true) { best = Some((d, x[2])) }
        }
        let Some((d, _)) = best else { break 'bal };
        for k in 0..3 { g[k] = (g[k] as f64 + d[k]).round().clamp(5.0, gmax[k] as f64) as i32; vcp_set(&rig, ti, &tm.dev, codes[k], g[k] as u32)?; }
        settle();
        w = white(c, ti, &corr, lab)?;
    }
    // яркость белого — как у эталона, подсветкой
    let mut bl = b0;
    let bnote: String = if bright_ok {
        let (v, y) = hue::bright::search_backlight(rw[1], |v| { vcp_set(&rig, ti, &tm.dev, 0x10, v)?; settle(); Ok(white(c, ti, &corr, lab)?[1]) })?;
        vcp_set(&rig, ti, &tm.dev, 0x10, v)?; bl = v;
        settle();
        w = white(c, ti, &corr, lab)?;
        if hue::i18n::en() { format!(" Backlight {v} → {y:.0} cd/m² (reference {:.0}).", rw[1]) } else { format!(" Подсветка {v} → {y:.0} кд/м² (эталон {:.0}).", rw[1]) }
    } else {
        tr(" Монитор не меняет яркость по DDC (часто так в режиме sRGB) — яркость не подгонялась.", " The monitor ignores brightness over DDC (often in sRGB mode) — brightness was not matched.").into()
    };
    { let mut s = st.lock().unwrap(); s.bright.mons.entry(tm.id.clone()).or_default().last = Some(bl); s.save(); }
    c.undo_ddc.clear(); // успех: новые настройки монитора оставляем
    let bnote = format!("{bnote}{rgb_note}");
    let (a, b) = (xyz_to_xy(w_start), xyz_to_xy(w));
    let de = de_xyz(rw.map(|x| x * w[1] / rw[1]), w, rw.map(|x| x * w[1] / rw[1]));
    Ok(if hue::i18n::en() { format!("White without curves: x {:.4} y {:.4} → x {:.4} y {:.4} (reference x {:.4} y {:.4}, ΔE {de:.1}). R/G/B gains {} / {} / {}.{bnote} Now press “Match” for this monitor.", a[0], a[1], b[0], b[1], txy[0], txy[1], g[0], g[1], g[2]) }
        else { format!("Белый без кривых: x {:.4} y {:.4} → x {:.4} y {:.4} (эталон x {:.4} y {:.4}, ΔE {de:.1}). Усиление R/G/B {} / {} / {}.{bnote} Теперь нажмите «Подогнать» для этого монитора.", a[0], a[1], b[0], b[1], txy[0], txy[1], g[0], g[1], g[2]) })
}

/// Проверка, что Windows действительно применила профиль с матрицей MHC2: белый при нейтральных кривых видеокарты
/// должен совпасть с белым после подгонки. Если нет (драйвер не поддерживает, выключено управление цветом) —
/// возвращаемся к обычному профилю и кривым видеокарты, чтобы монитор не остался без коррекции.
fn check_mhc2(c: &mut Ctx, st: &Arc<Mutex<Store>>, ti: usize, tm: &Mon) -> Result<Option<String>> {
    let (corr, t) = { let s = st.lock().unwrap(); (s.corr(), s.targets.get(&tm.id).cloned()) };
    let Some(t) = t else { return Ok(None) };
    if !(t.gamut_on && t.gamut_m.is_some()) || c.rig.is_some() { return Ok(None) }
    let Some(fw) = t.final_meas.iter().find(|m| m.rgb == [255; 3]).map(|m| xyz_to_xy(m.xyz)) else { return Ok(None) };
    c.ramps.set(ti, &vcgt_identity())?;
    std::thread::sleep(Duration::from_millis(1500)); // Windows применяет новый профиль не мгновенно
    let m = c.run(ti, &[[255; 3]], &corr, tr("Проверяю, что Windows применила матрицу охвата", "Checking that Windows applied the gamut matrix"))?;
    let w = xyz_to_xy(m[0].xyz);
    let d = (w[0] - fw[0]).hypot(w[1] - fw[1]);
    if d <= 0.004 { return Ok(None) }
    // не применилась: обычный профиль + кривые видеокарты
    { let mut s = st.lock().unwrap(); if let Some(t) = s.targets.get_mut(&tm.id) { t.gamut_on = false } s.save(); }
    c.ramps.set(ti, &vec2v(&t.vcgt))?;
    #[cfg(windows)] { let _ = hue::win::install_icc(std::path::Path::new(&t.icc), &tm.device_id); }
    Ok(Some(if hue::i18n::en() { format!("Windows did not apply the gamut matrix (MHC2) on this monitor (white moved by Δxy {d:.3}), so HUE switched back to the normal profile with graphics-card curves: greys and white match, saturated colours stay wider than the reference. To try MHC2, turn on “Automatically manage color for apps” for this display and switch “Automatic gamut matching” on in “Fine-tune”; otherwise use the monitor's sRGB mode.") }
        else { format!("Windows не применила матрицу охвата (MHC2) на этом мониторе (белый сместился на Δxy {d:.3}), поэтому HUE вернул обычный профиль с кривыми видеокарты: серые и белый совпадают, насыщенные цвета остаются шире эталона. Чтобы попробовать MHC2, включите для этого дисплея «Автоматически управлять цветом для приложений» и включите «Автоподгонку охвата» в «Доводке»; иначе — режим sRGB в меню монитора.") }))
}
fn do_verify(c: &mut Ctx, st: &Arc<Mutex<Store>>, ti: usize, tm: &Mon) -> Result<String> {
    let (corr, reference, t) = { let s = st.lock().unwrap(); (s.corr(), s.reference.clone(), s.targets.get(&tm.id).cloned()) };
    let t = t.ok_or(if hue::i18n::en() { anyhow!("monitor is not matched yet") } else { anyhow!("монитор ещё не подогнан") })?;
    c.ramps.set(ti, &live_ramp(&t))?;
    let sc = t.scale;
    let rw = reference.iter().find(|m| m.rgb == [255; 3]).map(|m| m.xyz).unwrap_or(D65);
    let shift = white_shift(rw, t.warm, t.tint);
    let m = c.run_x(ti, &patchset("verify"), &corr, hue::i18n::tr("Этап 4 — проверяю результат", "Stage 4 — checking the result"), &|rgb, _| ref_expect(&reference, rgb, sc, &shift))?;
    let v = verify_shift(&reference, &m, sc, &shift);
    let notes = vec![(if hue::i18n::en() { format!("Monitor: {}", tm.title) } else { format!("Монитор: {}", tm.title) }), (if hue::i18n::en() { format!("Luminance: {:.0}% of reference", sc * 100.0) } else { format!("Яркость: {:.0}% эталона", sc * 100.0) }),
        hue::i18n::tr("Цвета вне охвата цели не исправляются кривыми — для Nuke/Resolve используйте ref_to_target_33.cube.", "Colours outside the target gamut cannot be fixed with curves — use ref_to_target_33.cube in Nuke/Resolve.").into()];
    std::fs::write(PathBuf::from(&t.icc).with_file_name("report.html"), report::html(&format!("HUE — {}", tm.title), &v, &notes))?;
    let g = v.grade();
    st.lock().unwrap().targets.get_mut(&tm.id).unwrap().verdict = Some(v);
    Ok(g.into())
}

#[derive(PartialEq, Clone, Copy)]
enum SensorKind { Huey, Mock }

struct App {
    store: Arc<Mutex<Store>>, sh: Arc<Mutex<Sh>>, mons: Vec<Mon>, refi: usize, targets: Vec<bool>, cur: usize, step: usize,
    kind: SensorKind, sensor: Arc<Mutex<Option<Box<dyn Sensor>>>>, sensor_name: String, sensor_ok: bool, rig: Option<Arc<Mutex<Rig>>>,
    started: Instant, identify: Option<Instant>, visual: bool,
    web: Option<hue::web::Web>, web_open: bool,
    bs: Arc<Mutex<BState>>, running: Arc<std::sync::atomic::AtomicUsize>, #[cfg_attr(not(windows), allow(dead_code))] hk_tid: u32,
    /// актуальные мониторы и виртуальный стенд — для фоновых потоков (демон, MCP)
    env: Arc<Mutex<(Vec<Mon>, Option<Arc<Mutex<Rig>>>)>>,
    /// сколько раз загрузчик возвращал сбитые кривые; время последнего раза
    loader_fixes: Arc<Mutex<(usize, Option<Instant>)>>,
    /// Геометрия окон патчей, зафиксированная при открытии: [x, y, w, h] — чтобы не дёргать окно каждый кадр.
    vp: HashMap<usize, [f32; 4]>,
    /// Окна патчей, уже поставленные на свой монитор; recenter — вернуть все окна в центр.
    placed: std::collections::HashSet<usize>, recenter: bool,
    /// Образец на экране «Доводка» и предпросмотр 3D LUT.
    pattern: [u8; 3], lut_preview: bool,
    /// MCP: сервер и очередь команд от агентов (выполняются в потоке UI).
    /// отложенная запись профилей по id монитора (несколько мониторов — независимо)
    persist_at: HashMap<String, Instant>, autosave: (Option<Instant>, String),
    mcp: Option<hue::mcp::Server>, mcpq: Arc<Mutex<Vec<(String, serde_json::Value)>>>, mcp_open: bool,
    #[cfg(windows)] tray: bool, frame: u64, hide_pending: bool,
}

impl App {
    fn new() -> App {
        let mons = monitors();
        let store = Store::load();
        hue::i18n::set_en(match store.lang.as_deref() { Some(l) => l == "en", None => !hue::i18n::system_ru() });
        let refi = mons.iter().position(|m| m.id.starts_with("AUS") || m.title.contains("PA279")).or(mons.iter().position(|m| m.id == store.ref_id)).unwrap_or(0);
        let n = mons.len();
        let mut a = App { store: Arc::new(Mutex::new(store)), sh: Default::default(), targets: (0..n).map(|i| i != refi).collect(), mons, refi, cur: 0, step: 0,
            kind: if cfg!(windows) { SensorKind::Huey } else { SensorKind::Mock }, sensor: Default::default(), sensor_name: String::new(), sensor_ok: false, rig: None,
            started: Instant::now(), identify: None, visual: false, web: None, web_open: false, bs: Default::default(), running: Default::default(), hk_tid: 0, env: Default::default(), loader_fixes: Default::default(), vp: HashMap::new(), placed: Default::default(), recenter: false, pattern: [255; 3], lut_preview: false, persist_at: HashMap::new(), autosave: (None, String::new()), mcp: None, mcpq: Default::default(), mcp_open: false, #[cfg(windows)] tray: false, frame: 0, hide_pending: false };
        a.cur = (0..n).find(|&i| a.targets[i]).unwrap_or(0);
        a.connect();
        *a.env.lock().unwrap() = (a.mons.clone(), a.rig.clone());
        a.start_loader();
        for (i, m) in a.mons.iter().enumerate() { a.store.lock().unwrap().bright.mons.entry(m.id.clone()).or_insert(MonBright { managed: i != a.refi, ..Default::default() }); }
        if std::env::args().any(|x| x == "--daemon") { a.store.lock().unwrap().bright.enabled = true; a.step = 5; }
        if a.store.lock().unwrap().bright.enabled { a.start_daemon(); }
        a.start_hotkeys();
        // для проверки: HUE_LANG=en, HUE_WEB=1 — открыть окно веб-эталона при старте
        if let Ok(l) = std::env::var("HUE_LANG") { hue::i18n::set_en(l == "en") }
        if let Some(n) = std::env::var("HUE_STEP").ok().and_then(|v| v.parse().ok()) { a.step = n }
        if std::env::var("HUE_WEB").is_ok() { a.web_open = true; a.web = hue::web::Web::start(0).ok(); }
        a
    }
    /// Мониторы подключили/отключили: перечитать список, сохранить выбор эталона по id.
    fn refresh_monitors(&mut self) {
        if self.sh.lock().unwrap().busy { self.sh.lock().unwrap().log(tr("Сначала дождитесь окончания замера", "Wait until the measurement finishes")); return }
        let ref_id = self.mons.get(self.refi).map(|m| m.id.clone()).unwrap_or_default();
        let cur_id = self.mons.get(self.cur).map(|m| m.id.clone()).unwrap_or_default();
        self.mons = monitors();
        let n = self.mons.len();
        self.refi = self.mons.iter().position(|m| m.id == ref_id).unwrap_or(0);
        self.targets = (0..n).map(|i| i != self.refi).collect();
        self.cur = self.mons.iter().position(|m| m.id == cur_id).filter(|&i| i != self.refi).or((0..n).find(|&i| i != self.refi)).unwrap_or(0);
        self.vp.clear(); self.placed = Default::default();
        // отложенные записи профилей для исчезнувших мониторов отбрасываем
        let ids: Vec<String> = self.mons.iter().map(|m| m.id.clone()).collect();
        self.persist_at.retain(|id, _| ids.contains(id));
        { let mut st = self.store.lock().unwrap(); for (i, m) in self.mons.iter().enumerate() { st.bright.mons.entry(m.id.clone()).or_insert(MonBright { managed: i != self.refi, ..Default::default() }); } }
        if self.kind == SensorKind::Mock { self.connect() } else { *self.env.lock().unwrap() = (self.mons.clone(), self.rig.clone()); }
        self.sh.lock().unwrap().log(if hue::i18n::en() { format!("Monitors found: {n}") } else { format!("Найдено мониторов: {n}") });
    }
    fn ramps(&self) -> Ramps { Ramps { rig: self.rig.clone(), devs: self.mons.iter().map(|m| m.dev.clone()).collect() } }
    fn connect(&mut self) {
        let r: Result<Box<dyn Sensor>> = match self.kind {
            SensorKind::Mock => {
                let rig = Arc::new(Mutex::new(Rig { level: vec![1.0; self.mons.len()], displays: (0..self.mons.len()).map(|i| if i == self.refi { VDisplay::reference() } else { VDisplay::sample(i) }).collect(), shown: None, vcgt: vec![vcgt_identity(); self.mons.len()], gains: vec![[1.0; 3]; self.mons.len()] }));
                self.rig = Some(rig.clone());
                let mut s = VSensor::aged(); s.noise = 0.002;
                Ok(Box::new(Mock { rig, s }))
            }
            SensorKind::Huey => {
                self.rig = None;
                #[cfg(windows)] { Huey::open().map(|h| Box::new(h) as Box<dyn Sensor>) }
                #[cfg(not(windows))] { Err(if hue::i18n::en() { anyhow!("Huey works only on Windows") } else { anyhow!("Huey доступен только в Windows") }) }
            }
        };
        *self.env.lock().unwrap() = (self.mons.clone(), self.rig.clone());
        match r {
            Ok(mut s) => {
                self.sensor_name = s.name(); self.sensor_ok = true;
                if let Ok(Some(e)) = s.eeprom() { let _ = std::fs::write(data_dir().join("huey_eeprom.bin"), e); }
                *self.sensor.lock().unwrap() = Some(s);
            }
            Err(e) => { self.sensor_ok = false; self.sensor_name = format!("{e}"); }
        }
    }
    fn job(&self, ui: &egui::Context, name: &'static str, f: impl FnOnce(&mut Ctx, &Arc<Mutex<Store>>) -> Result<String> + Send + 'static) {
        let Some(sensor) = self.sensor.lock().unwrap().take() else { self.sh.lock().unwrap().log(hue::i18n::tr("Датчик не подключён", "Sensor not connected")); return };
        JOB_BUSY.store(true, std::sync::atomic::Ordering::SeqCst);
        { let mut s = self.sh.lock().unwrap(); s.busy = true; s.stop = false; s.go = false; s.paused = false; s.rows.clear(); s.log(format!("{name}…")); }
        let (sh, slot, store) = (self.sh.clone(), self.sensor.clone(), self.store.clone());
        let mut sensor = sensor;
        sensor.set_integration(if store.lock().unwrap().precise { 1.0 } else { 0.2 });
        let mut c = Ctx { web: self.web.as_ref().map(|w| w.state.clone()), total: 0, done: 0, armed: false, sh: sh.clone(), sensor, ramps: self.ramps(), rig: self.rig.clone(), ui: ui.clone(), delay: store.lock().unwrap().delay_ms, undo_ddc: vec![], opened: Default::default() };
        let n_mons = self.mons.len();
        let ramp0: Vec<Vcgt> = (0..n_mons).map(|i| c.ramps.get(i)).collect();
        std::thread::spawn(move || {
            // паника внутри задания не должна вешать интерфейс и терять датчик
            let r = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f(&mut c, &store))) {
                Ok(r) => r,
                Err(p) => Err(anyhow!("{} {}", tr("внутренняя ошибка:", "internal error:"), p.downcast_ref::<String>().cloned().or_else(|| p.downcast_ref::<&str>().map(|s| s.to_string())).unwrap_or_default())),
            };
            store.clear_poison(); sh.clear_poison(); slot.clear_poison();
            if let Some(w) = &c.web { w.clear_poison() }
            if let Some(r) = &c.rig { r.clear_poison() }
            if r.is_err() {
                // отмена или ошибка: вернуть кривые и подсветку как было до задания
                for (i, v) in ramp0.iter().enumerate() { let _ = c.ramps.set(i, v); }
                for (i, dev, code, v) in c.undo_ddc.drain(..).rev() { let _ = vcp_set(&c.rig, i, &dev, code, v); }
            }
            c.show(vec![]);
            if let Some(w) = &c.web { let mut w = w.lock().unwrap(); if w.used { w.used = false; w.progress = 0.0; w.phase(if r.is_ok() { "done" } else { "stopped" }) } }
            store.lock().unwrap().save();
            *slot.lock().unwrap() = Some(c.sensor);
            let mut s = sh.lock().unwrap();
            s.busy = false;
            JOB_BUSY.store(false, std::sync::atomic::Ordering::SeqCst);
            match r { Ok(m) => s.log(format!("✔ {name}. {m}")), Err(e) => s.log(format!("✖ {name}: {e}")) }
            c.ui.request_repaint();
        });
    }
    fn start_reference(&self, ui: &egui::Context) { self.start_reference_x(ui, false) }
    /// force — заново проверить датчик, даже если поправка свежая. Испорченная поправка (большой остаток) переснимается всегда.
    fn start_reference_x(&self, ui: &egui::Context, force: bool) {
        let (ri, rid) = (self.refi, self.mons[self.refi].id.clone());
        let need_cal = force || self.store.lock().unwrap().sensor.as_ref().map(|s| days(s.date) > 30.0 || s.de_after > 4.0 || !(1.6..=2.9).contains(&s.gamma)).unwrap_or(true);
        self.job(ui, hue::i18n::tr("Эталон готов", "Reference ready"), move |c, st| {
            let a = if need_cal { do_sensor_cal(c, st, ri, &rid)? } else { String::new() };
            let b = do_reference(c, st, ri, &rid)?;
            Ok(format!("{a} {b}"))
        });
    }
    fn start_match(&self, ui: &egui::Context, i: usize) {
        let (tm, rn) = (self.mons[i].clone(), self.mons[self.refi].title.clone());
        self.job(ui, hue::i18n::tr("Монитор подогнан", "Monitor matched"), move |c, st| {
            let mut tip = do_match(c, st, i, &tm, &rn)?;
            if let Some(note) = check_mhc2(c, st, i, &tm)? { tip = note }
            let g = do_verify(c, st, i, &tm)?;
            Ok(if hue::i18n::en() { format!("Result: {g}. {tip}") } else { format!("Результат: {g}. {tip}") })
        });
    }
    fn start_hw_balance(&self, ui: &egui::Context, i: usize) {
        let tm = self.mons[i].clone();
        self.job(ui, tr("Баланс белого (DDC)", "White balance (DDC)"), move |c, st| do_hw_balance(c, st, i, &tm));
    }
    fn start_live(&self, ui: &egui::Context, ti: usize) {
        self.job(ui, hue::i18n::tr("Подсказки для кнопок монитора", "Hints for monitor buttons"), move |c, _| {
            let orig = c.ramps.get(ti);
            c.ramps.set(ti, &vcgt_identity())?;
            c.gate(ti)?;
            c.show(vec![(ti, [255; 3])]);
            while !c.stopped() { let x = c.read(1)?; { let mut s = c.sh.lock().unwrap(); s.live = Some(x); s.seen = Some(([255; 3], x, None, x[1])); } c.ui.request_repaint(); }
            c.ramps.set(ti, &orig)?;
            Ok(String::new())
        });
    }
    fn set_ramp(&self, i: usize, mode: u8) {
        let id = self.mons[i].id.clone();
        // загрузчик кривых восстанавливает только включённую коррекцию; блокировки по очереди: store, потом sh
        let t = { let mut st = self.store.lock().unwrap(); if let Some(x) = st.targets.get_mut(&id) { x.enabled = mode == 0 } st.targets.get(&id).cloned() };
        let mut s = self.sh.lock().unwrap();
        let Some(t) = t else { return };
        let v = match mode { 0 => live_ramp(&t), 1 => vcgt_identity(), _ => vec2v(&t.backup) };
        match self.ramps().set(i, &v) { Ok(_) => s.log([hue::i18n::tr("Коррекция включена", "Correction on"), hue::i18n::tr("Коррекция выключена", "Correction off"), hue::i18n::tr("Возвращено как было", "Restored as it was")][mode as usize]), Err(e) => s.log(if hue::i18n::en() { format!("Error: {e}") } else { format!("Ошибка: {e}") }) }
    }
    /// Ручная доводка: пересчитать кривые сразу (видно на экране), файлы профиля — чуть позже, когда ползунок отпустят.
    fn visual_update(&mut self) {
        let id = self.mons[self.cur].id.clone();
        let mut st = self.store.lock().unwrap();
        let reference = st.reference.clone();
        let Some(t) = st.targets.get_mut(&id) else { return };
        let rv = vec2v(&t.ramp_vcgt);
        let Some(m) = Model::build(&t.ramp_meas, &|ch, x| vcgt_at(&rv, ch, x)) else { return };
        let rw = reference.iter().find(|m| m.rgb == [255; 3]).map(|m| m.xyz).unwrap_or(D65);
        let shift = white_shift(rw, t.warm, t.tint);
        // при сдвиге белой точки пересчитать масштаб яркости, чтобы ни один канал не упёрся в максимум
        let sc = lum_scale(&m, rw, &shift);
        let v = apply_manual(&compute_vcgt(&reference, &m, sc, &shift), &t.manual);
        t.scale = sc; t.vcgt = v2vec(&v);
        let gamut = t.gamut_on && t.gamut_m.is_some();
        drop(st);
        if !gamut { let _ = self.ramps().set(self.cur, &v); }
        self.persist_at.insert(id, Instant::now() + Duration::from_millis(if gamut { 250 } else { 600 }));
    }
    /// Записать доводку в файлы: обычный .icc и .cal, профиль охвата (MHC2) — и назначить его Windows.
    fn persist_target(&self, id: &str) {
        // монитор ищется по id: список мог обновиться, пока запись ждала своей очереди
        let Some(i) = self.mons.iter().position(|m| m.id == id) else { return };
        let (id, title, rname) = (id.to_string(), self.mons[i].title.clone(), self.mons.get(self.refi).map(|m| m.title.clone()).unwrap_or_default());
        let st = self.store.lock().unwrap();
        let Some(t) = st.targets.get(&id) else { return };
        let v = vec2v(&t.vcgt);
        let mut log = vec![];
        if let Some(fm) = Model::build(&t.final_meas, &|_, x| x) {
            let p = PathBuf::from(&t.icc);
            if let Err(e) = std::fs::write(&p, export::icc(&format!("HUE {title} -> {rname}"), &fm, &v)) { log.push(e.to_string()) }
            let _ = std::fs::write(p.with_file_name("calibration.cal"), export::cal(&v));
        }
        let mut prof = PathBuf::from(&t.icc);
        if t.gamut_on
            && let (Some(gm), Some(refm)) = (t.gamut_m, Model::build(&st.reference, &|_, x| x)) {
                let mut look = refm; let sc = t.scale;
                look.m = look.m.map(|r| r.map(|x| x * sc)); look.black = look.black.map(|x| x * sc); look.white = look.white.map(|x| x * sc);
                prof = PathBuf::from(&t.gamut_icc);
                if let Err(e) = std::fs::write(&prof, export::icc_mhc2(&format!("HUE {title} -> {rname} (gamut)"), &look, &v, Some(&gm))) { log.push(e.to_string()) }
            }
        drop(st);
        #[cfg(windows)] if self.rig.is_none() { if let Err(e) = hue::win::install_icc(&prof, &self.mons[i].device_id) { log.push(e.to_string()) } }
        #[cfg(not(windows))] let _ = &prof;
        if t_gamut(&self.store, &id) { let _ = self.ramps().set(i, &vcgt_identity()); }
        self.store.lock().unwrap().save();
        if !log.is_empty() { self.sh.lock().unwrap().log(format!("{} {}", tr("Профиль не сохранён:", "Profile not saved:"), log.join("; "))) }
    }
}

fn t_gamut(st: &Arc<Mutex<Store>>, id: &str) -> bool { st.lock().unwrap().targets.get(id).map(|t| t.gamut_on && t.gamut_m.is_some()).unwrap_or(false) }

fn steps() -> [&'static str; 7] { [hue::i18n::tr("Подготовка", "Prepare"), hue::i18n::tr("Эталон", "Reference"), hue::i18n::tr("Подгонка", "Match"), hue::i18n::tr("Доводка", "Fine-tune"), hue::i18n::tr("Готово", "Done"), hue::i18n::tr("☀ Яркость", "☀ Brightness"), hue::i18n::tr("▤ Профили", "▤ Profiles")] }
// ================= Дизайн: светлая тема, мягкие карточки, линейная графика, один оранжевый акцент =================
const ACC: Color32 = Color32::from_rgb(255, 90, 31);      // оранжевый акцент
const INK: Color32 = Color32::from_rgb(17, 17, 17);       // основной текст и линии
const MUTED: Color32 = Color32::from_rgb(122, 122, 120);  // второстепенный текст
const BAD: Color32 = Color32::from_rgb(190, 30, 30);    // большая ошибка
const LINE: Color32 = Color32::from_rgb(217, 217, 214);   // тонкие линии
const CARD: Color32 = Color32::from_rgb(245, 245, 243);   // карточки
const RAIL: Color32 = Color32::from_rgb(238, 238, 236);   // левая панель
const OK: Color32 = Color32::from_rgb(30, 142, 78);
const WARN: Color32 = Color32::from_rgb(194, 65, 12);

fn setup_style(ctx: &egui::Context) {
    use egui::{FontData, FontDefinitions, FontFamily};
    let mut f = FontDefinitions::default();
    f.font_data.insert("plex".into(), std::sync::Arc::new(FontData::from_static(include_bytes!("../assets/fonts/PlexSans-Regular.ttf"))));
    f.font_data.insert("plex-sb".into(), std::sync::Arc::new(FontData::from_static(include_bytes!("../assets/fonts/PlexSans-SemiBold.ttf"))));
    f.font_data.insert("plex-mono".into(), std::sync::Arc::new(FontData::from_static(include_bytes!("../assets/fonts/PlexMono-Regular.ttf"))));
    let fallback = f.families[&FontFamily::Proportional].clone();
    f.families.get_mut(&FontFamily::Proportional).unwrap().insert(0, "plex".into());
    f.families.get_mut(&FontFamily::Monospace).unwrap().insert(0, "plex-mono".into());
    let mut sb = vec!["plex-sb".to_string()]; sb.extend(fallback);
    f.families.insert(FontFamily::Name("sb".into()), sb);
    ctx.set_fonts(f);
    let mut v = egui::Visuals::light();
    v.panel_fill = Color32::WHITE; v.window_fill = Color32::WHITE; v.extreme_bg_color = CARD; v.faint_bg_color = CARD;
    v.window_corner_radius = 20.into(); v.window_stroke = egui::Stroke::new(1.0_f32, LINE); v.window_shadow = egui::epaint::Shadow { offset: [0, 12], blur: 40, spread: 0, color: Color32::from_black_alpha(28) };
    v.selection.bg_fill = ACC; v.selection.stroke = egui::Stroke::new(1.5_f32, ACC); v.hyperlink_color = ACC;
    for (w, fill) in [(&mut v.widgets.inactive, Color32::from_rgb(236, 236, 233)), (&mut v.widgets.hovered, Color32::from_rgb(226, 226, 222)), (&mut v.widgets.active, Color32::from_rgb(214, 214, 210))] {
        w.bg_fill = fill; w.weak_bg_fill = fill; w.corner_radius = 18.into(); w.bg_stroke = egui::Stroke::new(1.0_f32, Color32::from_rgb(205, 205, 201)); w.fg_stroke = egui::Stroke::new(1.5_f32, INK);
    }
    v.widgets.noninteractive.fg_stroke = egui::Stroke::new(1.0_f32, INK); v.widgets.noninteractive.bg_stroke = egui::Stroke::new(1.0_f32, LINE);
    v.widgets.noninteractive.corner_radius = 12.into();
    ctx.set_visuals(v);
    ctx.style_mut(|s| { s.spacing.item_spacing = egui::vec2(10.0, 10.0); s.spacing.button_padding = egui::vec2(16.0, 8.0); s.spacing.interact_size.y = 32.0;
        s.spacing.slider_width = 260.0; s.visuals.slider_trailing_fill = true; });
}
fn sb(size: f32) -> egui::FontId { egui::FontId::new(size, egui::FontFamily::Name("sb".into())) }
/// Подпись в стиле референса: моноширинная, капсом, приглушённая.
fn mono(t: &str) -> RichText { RichText::new(t.to_uppercase()).monospace().size(12.5).color(MUTED) }
/// Главная кнопка: оранжевая плашка с моноширинной надписью.
fn big(ui: &mut egui::Ui, t: &str) -> bool {
    ui.add(egui::Button::new(RichText::new(t.to_uppercase()).monospace().size(15.0).color(Color32::WHITE)).fill(ACC).corner_radius(6).min_size(egui::vec2(260.0, 46.0))).clicked()
}
/// Второстепенная кнопка: мягкая «пилюля».
fn pill(ui: &mut egui::Ui, t: &str) -> bool { ui.add(egui::Button::new(RichText::new(t).size(15.0)).min_size(egui::vec2(0.0, 36.0))).clicked() }
fn hint(ui: &mut egui::Ui, t: &str) { ui.label(RichText::new(t).size(16.0).color(Color32::from_rgb(52, 52, 50))); }
fn card<R>(ui: &mut egui::Ui, f: impl FnOnce(&mut egui::Ui) -> R) -> R {
    egui::Frame::new().fill(CARD).corner_radius(18).inner_margin(egui::Margin::same(20)).show(ui, |ui| { ui.set_width(ui.available_width()); f(ui) }).inner
}
fn grade_color(g: &str) -> Color32 { if g == hue::i18n::tr("Отлично", "Excellent") { OK } else if g == hue::i18n::tr("Хорошо", "Good") { Color32::from_rgb(94, 143, 30) } else { WARN } }

/// Линейная иллюстрация экрана: тонкие чёрные линии и один оранжевый элемент.
fn art(ui: &mut egui::Ui, kind: usize) {
    let (r, _) = ui.allocate_exact_size(egui::vec2(190.0, 130.0), egui::Sense::hover());
    let p = ui.painter_at(r);
    p.rect_filled(r, 18.0, CARD);
    let s = egui::Stroke::new(1.4f32, INK);
    let c = r.center();
    let at = |x: f32, y: f32| c + egui::vec2(x, y);
    let hatch = |a: egui::Pos2, b: egui::Pos2, n: usize, h: f32, col: Color32| for i in 0..n { let t = i as f32 / (n - 1).max(1) as f32; let q = a + (b - a) * t; p.line_segment([q - egui::vec2(0.0, h), q + egui::vec2(0.0, h)], egui::Stroke::new(1.0f32, col)); };
    match kind {
        0 => { // подготовка: два монитора и связь через датчик
            for x in [-52.0, 52.0] { p.rect_stroke(egui::Rect::from_center_size(at(x, -8.0), egui::vec2(62.0, 42.0)), 4.0, s, egui::StrokeKind::Middle); p.line_segment([at(x, 13.0), at(x, 26.0)], s); p.line_segment([at(x - 14.0, 26.0), at(x + 14.0, 26.0)], s); }
            hatch(at(-20.0, -8.0), at(-8.0, -8.0), 6, 5.0, INK); hatch(at(8.0, -8.0), at(20.0, -8.0), 6, 5.0, INK);
            p.circle_filled(at(0.0, -8.0), 7.0, ACC);
        }
        1 => { // эталон: мишень и датчик
            p.circle_stroke(at(0.0, 0.0), 46.0, egui::Stroke::new(1.0f32, MUTED)); p.circle_stroke(at(0.0, 0.0), 30.0, s);
            p.line_segment([at(-12.0, 0.0), at(12.0, 0.0)], s); p.line_segment([at(0.0, -12.0), at(0.0, 12.0)], s);
            p.circle_filled(at(30.0 * std::f32::consts::FRAC_1_SQRT_2, -30.0 * std::f32::consts::FRAC_1_SQRT_2), 6.0, ACC);
            hatch(at(40.0, -38.0), at(78.0, -38.0), 14, 6.0, ACC);
        }
        2 => { // подгонка: шкала, сходящаяся к цели
            for i in 0..5 { let x = -70.0 + i as f32 * 14.0; p.line_segment([at(x, 30.0 - i as f32 * 3.0), at(x + 4.0, 14.0)], s); }
            hatch(at(5.0, 22.0), at(75.0, 22.0), 26, 9.0, INK);
            p.line_segment([at(-8.0, -50.0), at(0.0, -6.0)], s); p.circle_filled(at(0.0, -6.0), 13.0, ACC);
        }
        3 => { // на глаз: глаз-угол с оранжевой дугой
            p.line_segment([at(-60.0, -38.0), at(55.0, 0.0)], s); p.line_segment([at(-60.0, 38.0), at(55.0, 0.0)], s);
            for i in 0..18 { let a = -0.6 + 1.2 * i as f32 / 17.0; let o = at(-30.0, 0.0); p.line_segment([o + egui::vec2(a.cos() * 22.0, a.sin() * 22.0) * -1.0 + egui::vec2(-2.0, 0.0), o + egui::vec2(a.cos() * 28.0, a.sin() * 28.0) * -1.0], egui::Stroke::new(1.0f32, ACC)); }
            for i in 0..9 { let a = -0.5 + i as f32 / 8.0; let o = at(15.0, 0.0); p.line_segment([o, o + egui::vec2(-a.cos() * 14.0, a.sin() * 14.0)], egui::Stroke::new(1.0f32, INK)); }
            p.circle_filled(at(-48.0, -33.0), 4.0, ACC);
        }
        4 => { // готово: петля и галочка
            p.circle_stroke(at(-26.0, 4.0), 30.0, s); p.circle_stroke(at(30.0, 4.0), 30.0, s);
            p.circle_filled(at(-40.0, -22.0), 13.0, ACC);
            p.line_segment([at(22.0, 6.0), at(29.0, 13.0)], egui::Stroke::new(2.0f32, INK)); p.line_segment([at(29.0, 13.0), at(42.0, -4.0)], egui::Stroke::new(2.0f32, INK));
        }
        _ => { // яркость: лампа-солнце и шкала яркости
            p.circle_stroke(at(-34.0, -4.0), 16.0, s);
            for i in 0..12 { let a = i as f32 * std::f32::consts::TAU / 12.0; let d = egui::vec2(a.cos(), a.sin()); p.line_segment([at(-34.0, -4.0) + d * 22.0, at(-34.0, -4.0) + d * if i % 3 == 0 { 34.0 } else { 28.0 }], s); }
            for i in 0..14 { let x = 10.0 + i as f32 * 5.0; let h = 4.0 + i as f32 * 2.2; p.line_segment([at(x, 30.0), at(x, 30.0 - h)], egui::Stroke::new(1.0f32, if i < 9 { INK } else { LINE })); }
            p.circle_filled(at(10.0 + 8.0 * 5.0, -14.0), 6.0, ACC);
        }
    }
}
/// Заголовок экрана: крупный текст слева, линейная иллюстрация справа.
fn head(ui: &mut egui::Ui, t: &str, kind: usize) {
    ui.horizontal(|ui| {
        ui.vertical(|ui| { ui.add_space(30.0); ui.label(mono(&format!("{:02} / {:02}", kind + 1, steps().len()))); ui.label(RichText::new(t).font(sb(32.0)).color(INK)); });
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| art(ui, kind));
    });
    ui.add_space(6.0);
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        self.frame += 1;
        #[cfg(windows)]
        if self.tray {
            // запуск с Windows: прячемся в трей после первых кадров (раньше eframe сам покажет окно)
            if self.hide_pending && self.frame > 3 { self.hide_pending = false; tray::show(false); }
            // крестик при включённой авто-яркости — свернуть в трей, а не выйти
            if ctx.input(|i| i.viewport().close_requested()) && self.store.lock().unwrap().bright.enabled {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                tray::show(false);
            }
        }
        if self.mons.is_empty() {
            // Windows не сообщила ни одного монитора (удалённый рабочий стол, сбой драйвера) — без них работать нечем
            egui::CentralPanel::default().show(ctx, |ui| {
                ui.add_space(40.0);
                ui.heading(tr("Мониторы не найдены", "No monitors found"));
                hint(ui, tr("Проверьте подключение мониторов и драйвер видеокарты, затем нажмите кнопку ниже.", "Check the monitor cables and the graphics driver, then press the button below."));
                if pill(ui, tr("⟳ Обновить список мониторов", "⟳ Refresh monitor list")) { self.refresh_monitors() }
            });
            self.mcpq.lock().unwrap().clear();
            return;
        }
        self.mcp_pump(ctx);
        // автосохранение: после действий пользователя (клик, клавиша, перетаскивание) настройки пишутся
        // на диск через секунду, если что-то изменилось. В простое программа не просыпается.
        if self.autosave.1.is_empty() { self.autosave.1 = serde_json::to_string(&*self.store.lock().unwrap()).unwrap_or_default() }
        if ctx.input(|i| !i.events.is_empty() || i.pointer.any_released()) { self.autosave.0 = Some(Instant::now() + Duration::from_secs(1)); ctx.request_repaint_after(Duration::from_secs(1)); }
        if let Some(at) = self.autosave.0 {
            if Instant::now() >= at {
                self.autosave.0 = None;
                let j = serde_json::to_string(&*self.store.lock().unwrap()).unwrap_or_default();
                if j != self.autosave.1 { self.store.lock().unwrap().save(); self.autosave.1 = j; }
            } else { ctx.request_repaint_after(at - Instant::now()) }
        }
        let now = Instant::now();
        let due: Vec<String> = self.persist_at.iter().filter(|(_, t)| **t <= now).map(|(k, _)| k.clone()).collect();
        for id in due { self.persist_at.remove(&id); self.persist_target(&id) }
        if let Some(next) = self.persist_at.values().min() { ctx.request_repaint_after(next.saturating_duration_since(now)) }
        let busy = self.sh.lock().unwrap().busy;
        if busy || self.identify.is_some() { ctx.request_repaint_after(Duration::from_millis(100)) }
        // левая панель-«линейка» с шагами, как в референсе
        egui::SidePanel::left("rail").exact_width(214.0).resizable(false).frame(egui::Frame::new().fill(RAIL).inner_margin(egui::Margin::symmetric(20, 22))).show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new("HUE").font(sb(22.0)).color(INK));
                let (r, _) = ui.allocate_exact_size(egui::vec2(10.0, 10.0), egui::Sense::hover());
                ui.painter().circle_filled(r.center(), 4.5, ACC);
            });
            ui.label(mono(tr("одинаковый цвет", "same colour everywhere")));
            ui.add_space(26.0);
            for (i, s) in steps().iter().enumerate() {
                let cur = i == self.step;
                let (r, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 34.0), if busy { egui::Sense::hover() } else { egui::Sense::click() });
                let p = ui.painter();
                // засечки «линейки»
                for k in 0..3 { let y = r.top() + 4.0 + k as f32 * 11.0; p.line_segment([egui::pos2(r.left() + 14.0, y), egui::pos2(r.left() + if k == 1 { 30.0 } else { 22.0 }, y)], egui::Stroke::new(1.0f32, LINE)); }
                if cur {
                    p.add(egui::Shape::convex_polygon(vec![egui::pos2(r.left(), r.center().y - 5.0), egui::pos2(r.left() + 8.0, r.center().y), egui::pos2(r.left(), r.center().y + 5.0)], ACC, egui::Stroke::NONE));
                    p.line_segment([egui::pos2(r.left() + 10.0, r.center().y), egui::pos2(r.left() + 34.0, r.center().y)], egui::Stroke::new(1.5f32, ACC));
                }
                let col = if cur { INK } else if resp.hovered() { Color32::from_rgb(60, 60, 58) } else { MUTED };
                p.text(egui::pos2(r.left() + 42.0, r.center().y), egui::Align2::LEFT_CENTER, s.to_uppercase(), egui::FontId::monospace(13.5), col);
                if resp.clicked() { self.step = i }
            }
            ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
                ui.horizontal(|ui| {
                    let en = hue::i18n::en();
                    for (code, on) in [("RU", !en), ("EN", en)] {
                        if ui.add(egui::Button::new(RichText::new(code).monospace().size(13.0).color(if on { Color32::WHITE } else { INK })).fill(if on { INK } else { Color32::from_rgb(226, 226, 222) })).clicked() && !on {
                            hue::i18n::set_en(code == "EN");
                            { let mut st = self.store.lock().unwrap(); st.lang = Some(code.to_lowercase()); st.save(); }
                            ui.ctx().send_viewport_cmd(egui::ViewportCommand::Title(tr("HUE — одинаковый цвет на всех мониторах", "HUE — the same colour on every monitor").into()));
                            #[cfg(windows)] tray::relabel();
                        }
                    }
                });
                ui.add_space(6.0);
                let online = self.web.as_ref().map(|w| { let s = w.state.lock().unwrap(); s.enabled && s.online() }).unwrap_or(false);
                let lbl = format!("{}{}", tr("📱 Веб-эталон", "📱 Web reference"), if online { "  ●" } else { "" });
                if ui.add(egui::Button::new(RichText::new(lbl).size(15.0).color(if online { OK } else { INK })).fill(if self.web_open { Color32::WHITE } else { Color32::from_rgb(226, 226, 222) }).min_size(egui::vec2(174.0, 38.0))).clicked() { self.web_open = !self.web_open }
                ui.add_space(6.0);
                let lbl = format!("{}{}", tr("🤖 ИИ-агенты (MCP)", "🤖 AI agents (MCP)"), if self.mcp.is_some() { "  ●" } else { "" });
                if ui.add(egui::Button::new(RichText::new(lbl).size(15.0).color(if self.mcp.is_some() { OK } else { INK })).fill(if self.mcp_open { Color32::WHITE } else { Color32::from_rgb(226, 226, 222) }).min_size(egui::vec2(174.0, 38.0))).clicked() { self.mcp_open = !self.mcp_open }
            });
        });
        // нижняя панель: что видит датчик + оранжевая линия прогресса + управление
        egui::TopBottomPanel::bottom("bar").frame(egui::Frame::new().fill(Color32::WHITE).inner_margin(egui::Margin::symmetric(28, 14))).show(ctx, |ui| {
            let (pr, busy2) = { let s = self.sh.lock().unwrap(); (s.progress, s.busy) };
            let (r, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 2.0), egui::Sense::hover());
            ui.painter().rect_filled(r, 0.0, LINE);
            if busy2 { ui.painter().rect_filled(egui::Rect::from_min_size(r.min, egui::vec2(r.width() * pr, 2.0)), 0.0, ACC); }
            ui.add_space(6.0);
            let seen = self.sh.lock().unwrap().seen;
            if let Some(sn) = seen { sensor_view(ui, sn); }
            let s = self.sh.lock().unwrap();
            if s.busy {
                let (wg, pz, stt) = (s.wait_go, s.paused, s.status.clone());
                drop(s);
                let mut act = 0;
                if wg {
                    hint(ui, hue::i18n::tr("Повесьте датчик на серый квадрат (он появился на нужном мониторе) и нажмите «Пуск».", "Place the sensor on the grey square (it appeared on the right monitor) and press “Start”."));
                    ui.horizontal(|ui| { if big(ui, hue::i18n::tr("▶  Пуск", "▶  Start")) { act = 1 }
                                if pill(ui, hue::i18n::tr("Отмена", "Cancel")) { act = 3 }
                        if pill(ui, tr("⤢ Окно не видно? Вернуть на экран", "⤢ Can’t see the window? Bring it back")) { self.recenter = true } });
                } else {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(format!("{:>3.0}%", pr * 100.0)).monospace().size(14.0).color(ACC));
                        ui.label(RichText::new(stt).monospace().size(13.0).color(INK));
                    });
                    ui.horizontal(|ui| { if pill(ui, if pz { hue::i18n::tr("▶ Продолжить", "▶ Resume") } else { hue::i18n::tr("⏸ Пауза", "⏸ Pause") }) { act = 2 }
                        if pill(ui, hue::i18n::tr("■ Остановить", "■ Stop")) { act = 3 }
                        if pill(ui, tr("⤢ Вернуть окна на экран", "⤢ Bring windows back")) { self.recenter = true } });
                }
                let mut s = self.sh.lock().unwrap();
                match act { 1 => s.go = true, 2 => s.paused = !s.paused, 3 => s.stop = true, _ => {} }
            } else if let Some(l) = s.log.last() { ui.label(RichText::new(l).monospace().size(13.0).color(MUTED)); }
        });
        egui::CentralPanel::default().frame(egui::Frame::new().fill(Color32::WHITE).inner_margin(egui::Margin::symmetric(36, 8))).show(ctx, |ui| {
            egui::ScrollArea::vertical().auto_shrink([false; 2]).show(ui, |ui| {
                ui.set_max_width(860.0);
                ui.add_enabled_ui(!busy, |ui| self.screen(ui, ctx));
                ui.add_space(20.0);
            });
        });
        if self.web_open {
            let mut open = true;
            egui::Window::new(RichText::new(tr("📱 Веб-эталон: iPhone / iPad / Mac", "📱 Web reference: iPhone / iPad / Mac")).font(sb(18.0)).color(INK))
                .open(&mut open).resizable(false).collapsible(false).default_width(600.0).frame(egui::Frame::window(&ctx.style()).inner_margin(egui::Margin::same(22)))
                .show(ctx, |ui| ui.add_enabled_ui(!busy, |ui| self.web_panel(ui, ctx)));
            self.web_open = open;
        }
        if self.mcp_open {
            let mut open = true;
            egui::Window::new(RichText::new(tr("🤖 ИИ-агенты (MCP)", "🤖 AI agents (MCP)")).font(sb(18.0)).color(INK))
                .open(&mut open).resizable(false).collapsible(false).default_width(620.0).frame(egui::Frame::window(&ctx.style()).inner_margin(egui::Margin::same(22)))
                .show(ctx, |ui| self.mcp_panel(ui, ctx));
            self.mcp_open = open;
        }
        self.patch_windows(ctx);
    }
}

impl App {
    fn screen(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        match self.step {
            0 => {
                head(ui, hue::i18n::tr("Подготовка", "Prepare"), self.step);
                let warm = self.started.elapsed().as_secs() / 60;
                ui.columns(2, |c| {
                    card(&mut c[0], |ui| {
                        ui.label(mono(tr("Датчик", "Sensor")));
                        if self.sensor_ok { ui.label(RichText::new(format!("✔ {}", self.sensor_name)).size(16.0).color(OK)); }
                        else {
                            ui.label(RichText::new(tr("✖ Датчик не найден. Вставьте Huey в USB.", "✖ Sensor not found. Plug the Huey into USB.")).size(16.0).color(WARN));
                            ui.horizontal_wrapped(|ui| {
                                if pill(ui, tr("Найти снова", "Search again")) { self.kind = SensorKind::Huey; self.connect() }
                                if pill(ui, tr("Попробовать без датчика (демо)", "Try without a sensor (demo)")) { self.kind = SensorKind::Mock; self.connect() }
                            });
                        }
                        ui.add_space(14.0);
                        ui.label(mono(tr("Перед началом", "Before you start")));
                        let items = [
                            (tr("Мониторы включены минимум 30 минут", "Monitors have been on for at least 30 minutes"), warm >= 30),
                            (tr("HDR и «Ночной свет» в Windows выключены", "HDR and Night light are off in Windows"), false),
                            (tr("Эталон в режиме sRGB, его настройки не трогаем", "The reference is in sRGB mode, its settings stay untouched"), false),
                            (tr("В комнате приглушён свет", "The room light is dimmed"), false),
                        ];
                        for (t, done) in items {
                            ui.horizontal(|ui| {
                                let (r, _) = ui.allocate_exact_size(egui::vec2(14.0, 14.0), egui::Sense::hover());
                                if done { ui.painter().circle_filled(r.center(), 6.0, ACC); } else { ui.painter().circle_stroke(r.center(), 5.5, egui::Stroke::new(1.3f32, INK)); }
                                ui.label(RichText::new(t).size(15.5));
                            });
                        }
                        ui.label(mono(&if hue::i18n::en() { format!("warm-up {warm} / 30 min") } else { format!("прогрев {warm} / 30 мин") }));
                    });
                    card(&mut c[1], |ui| {
                        ui.label(mono(tr("Мониторы", "Monitors")));
                        for i in 0..self.mons.len() {
                            let r = i == self.refi;
                            ui.horizontal(|ui| {
                                let (b, _) = ui.allocate_exact_size(egui::vec2(26.0, 26.0), egui::Sense::hover());
                                ui.painter().circle_stroke(b.center(), 12.0, egui::Stroke::new(1.2f32, INK));
                                ui.painter().text(b.center(), egui::Align2::CENTER_CENTER, (i + 1).to_string(), egui::FontId::monospace(13.0), INK);
                                ui.label(RichText::new(&self.mons[i].title).size(15.5));
                            });
                            ui.horizontal(|ui| {
                                ui.add_space(36.0);
                                if r { ui.label(RichText::new(tr("эталон", "reference").to_uppercase()).monospace().size(12.0).color(Color32::WHITE).background_color(ACC)); }
                                else {
                                    ui.label(mono(tr("подгоняем", "to match")));
                                    if ui.small_button(tr("сделать эталоном", "make reference")).clicked() { self.refi = i; self.targets = (0..self.mons.len()).map(|k| k != i).collect(); self.cur = (0..self.mons.len()).find(|&k| k != i).unwrap_or(0) }
                                }
                            });
                        }
                        ui.add_space(6.0);
                        if pill(ui, tr("Какой монитор какой? (показать номера)", "Which monitor is which? (show numbers)")) { self.identify = Some(Instant::now()) }
                        if pill(ui, tr("⟳ Обновить список мониторов", "⟳ Refresh monitor list")) { self.refresh_monitors() }
                    });
                });
                ui.add_space(18.0);
                if big(ui, hue::i18n::tr("Далее  ›", "Next  ›")) { self.step = 1 }
            }
            1 => {
                head(ui, hue::i18n::tr("Эталон", "Reference"), self.step);
                let (ok, info) = { let s = self.store.lock().unwrap(); (s.ref_date > 0 && days(s.ref_date) < 7.0, s.sensor.as_ref().map(|x| (x.de_before, x.de_after))) };
                card(ui, |ui| {
                ui.label(mono(tr("Измерение эталона", "Reference measurement")));
                hint(ui, &(if hue::i18n::en() { format!("The app will record the colours of “{}” and correct the sensor error along the way.", self.mons[self.refi].title) } else { format!("Программа запомнит цвета монитора «{}» и заодно поправит ошибку датчика.", self.mons[self.refi].title) }));
                hint(ui, hue::i18n::tr("Займёт около 3 минут. Нажмите кнопку, повесьте датчик на серый квадрат на эталоне и нажмите «Пуск».", "Takes about 3 minutes. Press the button, place the sensor on the grey square on the reference and press “Start”."));
                ui.add_space(12.0);
                if big(ui, hue::i18n::tr("Измерить эталон", "Measure reference")) { self.start_reference(ctx) }
                });
                if ok { ui.add_space(12.0); card(ui, |ui| {
                    ui.label(RichText::new(hue::i18n::tr("✔ Эталон измерен", "✔ Reference measured")).size(18.0).color(OK));
                    if let Some((b, a)) = info { ui.label(if hue::i18n::en() { format!("Sensor error before correction {b:.1}, after {a:.1} (lower is better)") } else { format!("Ошибка датчика до поправки {b:.1}, после {a:.1} (меньше — лучше)") }); }
                    if big(ui, hue::i18n::tr("Далее  ›", "Next  ›")) { self.step = 2 }
                }); }
                ui.add_space(12.0);
                card(ui, |ui| self.no_reference_ui(ui, ctx));
                let rows = self.sh.lock().unwrap().rows.clone();
                if !rows.is_empty() { ui.collapsing(hue::i18n::tr("Подробности измерения", "Measurement details"), |ui| dev_table(ui, "rows", rows.iter().rev().map(|(c, d, p)| (*c, format!("{d:.2}"), format!("{:+.1}% / {:+.1}% / {:+.1}%", p[0], p[1], p[2]))).collect())); }
            }
            2 => {
                head(ui, hue::i18n::tr("Подгонка мониторов", "Match monitors"), self.step);
                let synth = self.store.lock().unwrap().synth_ref;
                if synth { ui.label(RichText::new(hue::i18n::tr("Эталон — стандарт sRGB: подгоняются все мониторы.", "Reference is the sRGB standard: all monitors are matched.")).color(ACC)); }
                hint(ui, hue::i18n::tr("Нажмите «Подогнать», повесьте датчик на серый квадрат на этом мониторе и нажмите «Пуск». Около 5 минут на монитор.", "Press “Match”, place the sensor on the grey square on that monitor and press “Start”. About 5 minutes per monitor."));
                ui.add_space(10.0);
                let st = self.store.lock().unwrap().targets.clone();
                { let mut st = self.store.lock().unwrap();
                  ui.checkbox(&mut st.precise_match, RichText::new(tr("Точная подгонка — 33 ступени серого, до 5 проходов (дольше, но точнее)", "Precise matching — 33 grey steps, up to 5 passes (slower, more accurate)")).size(15.0)); }
                card(ui, |ui| {
                ui.label(mono(tr("Мониторы", "Monitors")));
                for i in 0..self.mons.len() {
                    if i == self.refi && !synth { continue }
                    match st.get(&self.mons[i].id) {
                        Some(t) if t.narrow >= 0.05 => { ui.label(RichText::new(tr("⚠ Охват уже эталона: самые насыщенные цвета эталона этот монитор не покажет.", "⚠ Narrower gamut than the reference: it cannot show the reference's most saturated colours.")).size(14.0).color(WARN)); }
                        Some(t) if t.gap > 0.015 && !t.gamut_on => { ui.label(RichText::new(tr("⚠ Охват шире эталона: включите «Автоподгонку охвата» в «Доводке» или режим sRGB в меню монитора.", "⚠ Wider gamut than the reference: turn on “Automatic gamut matching” in “Fine-tune” or the monitor's sRGB mode.")).size(14.0).color(WARN)); }
                        _ => {}
                    }
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(format!("{}. {}", i + 1, self.mons[i].title)).size(18.0));
                        match st.get(&self.mons[i].id).and_then(|t| t.verdict.as_ref()) {
                            Some(v) => { ui.label(RichText::new(format!("✔ {}", v.grade())).size(18.0).color(grade_color(v.grade()))); }
                            None => { ui.label(RichText::new(hue::i18n::tr("не подогнан", "not matched")).size(18.0).color(MUTED)); }
                        }
                        if ui.button(tr("Баланс белого (DDC)", "White balance (DDC)")).on_hover_text(tr("Сначала: программа сама подберёт R/G/B и яркость в меню монитора, чтобы его белый совпал с эталоном. Нужен цветовой режим «Пользовательский» и DDC/CI. Около минуты.", "First: the app sets R/G/B and brightness in the monitor menu so its white matches the reference. Needs the “User” colour mode and DDC/CI. About a minute.")).clicked() { self.cur = i; self.start_hw_balance(ctx, i) }
                        if ui.add(egui::Button::new(RichText::new(hue::i18n::tr("Подогнать", "Match").to_uppercase()).monospace().size(14.0).color(Color32::WHITE)).fill(ACC).corner_radius(6)).clicked() { self.cur = i; self.start_match(ctx, i) }
                    });
                }
                });
                ui.add_space(12.0);
                card(ui, |ui| ui.collapsing(hue::i18n::tr("Совет: сначала выровнять яркость кнопками монитора", "Tip: first even out brightness with the monitor buttons"), |ui| {
                    hint(ui, hue::i18n::tr("Так результат будет плавнее. Нажмите «Показать подсказки», повесьте датчик и крутите яркость в меню монитора, пока не станет «✔».", "The result will be smoother. Press “Show hints”, place the sensor and adjust brightness in the monitor menu until you see “✔”."));
                    if ui.button(hue::i18n::tr("Показать подсказки", "Show hints")).clicked() { self.start_live(ctx, self.cur) }
                    self.live_hints(ui);
                }));
                ui.add_space(16.0);
                if big(ui, hue::i18n::tr("Далее  ›", "Next  ›")) { self.step = 3 }
            }
            3 => self.finetune_ui(ui, ctx),
            5 => self.bright_screen(ui, ctx),
            6 => self.profiles_screen(ui),
            _ => {
                head(ui, hue::i18n::tr("Готово", "Done"), self.step);
                let st = self.store.lock().unwrap().targets.clone();
                card(ui, |ui| {
                ui.label(mono(tr("Результаты", "Results")));
                let synth = self.store.lock().unwrap().synth_ref;
                for i in 0..self.mons.len() {
                    if i == self.refi && !synth { continue }
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(format!("{}. {}", i + 1, self.mons[i].title)).size(18.0));
                        if let Some(t) = st.get(&self.mons[i].id) {
                            if let Some(v) = &t.verdict { ui.label(RichText::new(v.grade()).size(18.0).color(grade_color(v.grade()))); }
                            if ui.button(hue::i18n::tr("Вкл", "On")).clicked() { self.set_ramp(i, 0) }
                            if ui.button(hue::i18n::tr("Выкл (сравнить)", "Off (compare)")).clicked() { self.set_ramp(i, 1) }
                            if ui.button(hue::i18n::tr("Вернуть как было", "Restore as it was")).clicked() { self.set_ramp(i, 2) }
                        } else { ui.label(hue::i18n::tr("не подогнан", "not matched")); }
                    });
                }
                });
                ui.add_space(10.0);
                hint(ui, hue::i18n::tr("Повторяйте раз в месяц: датчик и мониторы со временем «плывут».", "Repeat once a month: sensors and monitors drift over time."));
                if ui.button(hue::i18n::tr("Открыть папку с профилями и отчётами", "Open the profiles and reports folder")).clicked() { let _ = std::process::Command::new("explorer").arg(data_dir()).spawn(); }
            }
        }
        ui.add_space(20.0);
        card(ui, |ui| ui.collapsing(RichText::new(tr("Для опытных", "Advanced")).size(15.0), |ui| self.expert(ui)));
    }
    fn target_pick(&mut self, ui: &mut egui::Ui) {
        let synth = self.store.lock().unwrap().synth_ref;
        ui.horizontal(|ui| { ui.label(hue::i18n::tr("Монитор:", "Monitor:")); for i in 0..self.mons.len() { if i != self.refi || synth { ui.radio_value(&mut self.cur, i, format!("{}. {}", i + 1, self.mons[i].title)); } } });
    }
    fn live_hints(&self, ui: &mut egui::Ui) {
        let live = self.sh.lock().unwrap().live;
        let (rw, corr) = { let s = self.store.lock().unwrap(); (s.reference.iter().find(|m| m.rgb == [255; 3]).map(|m| m.xyz), s.corr()) };
        if let (Some(x), Some(r)) = (live, rw) {
            let x = mul(&corr, x);
            let mi = inv(&rgb_to_xyz_matrix(SRGB, D65_XY)).unwrap();
            let (m, mr) = (mul(&mi, x.map(|v| v / x[1])), mul(&mi, r.map(|v| v / r[1])));
            let mut h = vec![];
            if x[1] > r[1] * 1.05 { h.push(hue::i18n::tr("убавьте яркость", "lower brightness").to_string()) } else if x[1] < r[1] * 0.95 { h.push(hue::i18n::tr("прибавьте яркость", "raise brightness").into()) }
            for (i, n) in [hue::i18n::tr("красный", "red"), hue::i18n::tr("зелёный", "green"), hue::i18n::tr("синий", "blue")].iter().enumerate() { if m[i] / mr[i] > 1.01 { h.push(if hue::i18n::en() { format!("lower {n}") } else { format!("убавьте {n}") }) } }
            ui.label(RichText::new(if hue::i18n::en() { format!("Luminance {:.0}% of reference", x[1] / r[1] * 100.0) } else { format!("Яркость {:.0}% от эталона", x[1] / r[1] * 100.0) }).size(20.0));
            ui.label(RichText::new(if h.is_empty() { hue::i18n::tr("✔ отлично", "✔ perfect").into() } else { h.join(", ") }).size(22.0).color(OK));
        }
    }
    fn expert(&mut self, ui: &mut egui::Ui) {
        ui.label(if hue::i18n::en() { format!("Sensor: {}", self.sensor_name) } else { format!("Датчик: {}", self.sensor_name) });
        ui.horizontal(|ui| { ui.radio_value(&mut self.kind, SensorKind::Huey, "Huey"); ui.radio_value(&mut self.kind, SensorKind::Mock, hue::i18n::tr("Демо", "Demo")); if ui.button(hue::i18n::tr("Переподключить", "Reconnect")).clicked() { self.connect() } });
        let mut st = self.store.lock().unwrap();
        if ui.button(tr("Сбросить размер и место окон с цветом", "Reset size and position of colour windows")).clicked() { st.winphys.clear(); st.winpos.clear(); st.win.clear(); self.recenter = true; }
        ui.add(egui::Slider::new(&mut st.patch_mm, 60.0..=300.0).text(hue::i18n::tr("размер окна по умолчанию, мм", "default window size, mm")));
        ui.horizontal(|ui| { ui.label(hue::i18n::tr("Скорость замера:", "Measurement speed:")); ui.radio_value(&mut st.precise, false, hue::i18n::tr("быстро", "fast")); ui.radio_value(&mut st.precise, true, hue::i18n::tr("точно (медленнее, лучше для тёмных)", "precise (slower, better for dark patches)")); });
        ui.add(egui::Slider::new(&mut st.delay_ms, 50..=2000).text(hue::i18n::tr("пауза на отклик матрицы, мс", "panel response delay, ms")));
        ui.add(egui::Slider::new(&mut st.iters, 1..=5).text(hue::i18n::tr("проходов подгонки", "matching passes")));
        egui::ComboBox::from_label(hue::i18n::tr("Режим эталона", "Reference mode")).selected_text(st.primaries.clone()).show_ui(ui, |ui| {
            ui.selectable_value(&mut st.primaries, "sRGB".to_string(), "sRGB"); ui.selectable_value(&mut st.primaries, "P3".to_string(), "DCI-P3"); });
        ui.label(hue::i18n::tr("Паспорт эталона:", "Reference passport:")); ui.text_edit_multiline(&mut st.passport);
        if let Some(s) = &st.sensor { ui.label(if hue::i18n::en() { format!("Sensor correction: {:.0} d, reference gamma {:.2}, ΔE {:.2} → {:.2}", days(s.date), s.gamma, s.de_before, s.de_after) } else { format!("Поправка датчика: {:.0} дн., гамма эталона {:.2}, ΔE {:.2} → {:.2}", days(s.date), s.gamma, s.de_before, s.de_after) }); }
        let force = ui.button(hue::i18n::tr("Пересчитать поправку датчика при следующем измерении эталона", "Recompute sensor correction at next reference measurement")).clicked();
        if force && let Some(s) = st.sensor.as_mut() { s.date = 0 }
        for l in self.sh.lock().unwrap().log.iter().rev().take(8) { ui.label(RichText::new(l).small()); }
    }
    fn patch_windows(&mut self, ctx: &egui::Context) {
        let mut items: Vec<(usize, [u8; 3], String)> = self.sh.lock().unwrap().patches.iter().map(|&(m, c)| (m, c, format!("RGB {} {} {}", c[0], c[1], c[2]))).collect();
        if self.visual && self.step == 3 { let p = self.pattern; let q = if self.lut_preview { self.lut_rgb(p) } else { p };
            items = vec![(self.refi, p, hue::i18n::tr("Эталон", "Reference").into()), (self.cur, q, hue::i18n::tr("Подгоняемый", "Matched monitor").into())] }
        if let Some(t) = self.identify {
            if t.elapsed().as_secs() > 3 { self.identify = None } else { items = (0..self.mons.len()).map(|i| (i, [40, 40, 40], format!("{}", i + 1))).collect() }
        }
        let ppp = ctx.pixels_per_point();
        let mm = self.store.lock().unwrap().patch_mm;
        let waiting = self.sh.lock().unwrap().wait_go;
        let big = self.identify.is_some();
        let open: Vec<usize> = items.iter().map(|x| x.0).collect();
        self.vp.retain(|k, _| open.contains(k)); // окно закрылось — забываем геометрию
        self.placed.retain(|k| open.contains(k));
        if self.recenter { let mut st = self.store.lock().unwrap(); st.winphys.clear(); st.winpos.clear(); st.win.clear(); self.vp.clear(); self.placed.clear(); self.recenter = false; }
        for (m, rgb, label) in items {
            let Some(mon) = self.mons.get(m).cloned() else { continue };
            // геометрию считаем один раз при открытии окна: сохранённая пользователем или по центру монитора
            let g = *self.vp.entry(m).or_insert_with(|| {
                let st = self.store.lock().unwrap();
                let side = (mm * mon.px_mm) as f32 / ppp;
                let [w, h] = if big { [420.0, 420.0] } else { st.win.get(&mon.id).copied().unwrap_or([side + 40.0, side + 76.0]) };
                let (cx, cy) = ((mon.rect[0] + mon.rect[2]) as f32 / 2.0 / ppp, (mon.rect[1] + mon.rect[3]) as f32 / 2.0 / ppp);
                let (l, t, r, b) = (mon.rect[0] as f32 / ppp, mon.rect[1] as f32 / ppp, mon.rect[2] as f32 / ppp, mon.rect[3] as f32 / ppp);
                let on_mon = |p: &[f32; 2]| p[0] >= l - 20.0 && p[1] >= t - 20.0 && p[0] + 100.0 <= r && p[1] + 100.0 <= b;
                let [x, y] = if big { [cx - w / 2.0, cy - h / 2.0] } else { st.winpos.get(&mon.id).copied().filter(on_mon).unwrap_or([cx - w / 2.0, cy - h / 2.0]) };
                let (w, h) = (w.min((r - l) * 0.9), h.min((b - t) * 0.9));
                [x, y, w, h]
            });
            let label = if waiting { hue::i18n::tr("Повесьте датчик сюда. Не помещается — растяните окно за край", "Place the sensor here. Doesn’t fit? Drag the window edge").to_string() } else { label };
            let mut geo = None;
            let title = format!("HUE {} · {}", m + 1, hue::i18n::tr("потяните за край, чтобы увеличить", "drag the edge to enlarge"));
            ctx.show_viewport_immediate(ViewportId::from_hash_of(("patch", m)), ViewportBuilder::default().with_title(title.clone())
                .with_inner_size([g[2], g[3]]).with_position([g[0], g[1]]).with_min_inner_size([200.0, 236.0]).with_resizable(true)
                .with_window_level(egui::WindowLevel::AlwaysOnTop), |c, _| {
                geo = c.input(|i| { let v = i.viewport(); v.outer_rect.zip(v.inner_rect) });
                egui::CentralPanel::default().frame(egui::Frame::NONE.fill(Color32::from_gray(64))).show(c, |ui| {
                    let r = ui.max_rect();
                    // квадрат занимает всё окно, кроме полей и строки подписи — растёт вместе с окном
                    let area = egui::Rect::from_min_max(r.min + egui::vec2(20.0, 20.0), r.max - egui::vec2(20.0, 56.0));
                    let sq = egui::Rect::from_center_size(area.center(), egui::Vec2::splat(area.width().min(area.height()).max(10.0)));
                    ui.painter().rect_filled(sq, 0.0, Color32::from_rgb(rgb[0], rgb[1], rgb[2]));
                    if big { ui.painter().text(sq.center(), egui::Align2::CENTER_CENTER, &label, egui::FontId::proportional(120.0), Color32::WHITE); }
                    else {
                        if waiting { let p = ui.painter(); let cc = sq.center(); let st = egui::Stroke::new(2.0f32, Color32::WHITE);
                            p.line_segment([cc - egui::vec2(20.0, 0.0), cc + egui::vec2(20.0, 0.0)], st); p.line_segment([cc - egui::vec2(0.0, 20.0), cc + egui::vec2(0.0, 20.0)], st); }
                        ui.painter().text(egui::pos2(r.center().x, r.bottom() - 28.0), egui::Align2::CENTER_CENTER, &label, egui::FontId::proportional(16.0), Color32::from_gray(220));
                    }
                    if ui.rect_contains_pointer(sq) { c.set_cursor_icon(egui::CursorIcon::None); }
                });
            });
            // Windows: ставим окно сами в физических пикселях монитора и проверяем, что оно на экране
            #[cfg(windows)]
            {
                let mr = mon.rect;
                let (mw, mh) = (mr[2] - mr[0], mr[3] - mr[1]);
                let inside = |r: &[i32; 4]| {
                    let ix = (r[0] + r[2]).min(mr[2]) - r[0].max(mr[0]);
                    let iy = (r[1] + r[3]).min(mr[3]) - r[1].max(mr[1]);
                    r[2] >= 150 && r[3] >= 150 && ix > 0 && iy > 0 && (ix as i64 * iy as i64) * 10 >= (r[2] as i64 * r[3] as i64) * 7
                };
                if !self.placed.contains(&m) {
                    let side = (mm * mon.px_mm) as i32;
                    let (dw, dh) = ((side + (40.0 * ppp) as i32).min(mw * 9 / 10), (side + (76.0 * ppp) as i32).min(mh * 9 / 10));
                    let saved = if big { None } else { self.store.lock().unwrap().winphys.get(&mon.id).copied().filter(|r| inside(r)) };
                    let r = saved.map(|r| [r[0], r[1], r[2].min(mw), r[3].min(mh)])
                        .unwrap_or([mr[0] + (mw - dw) / 2, mr[1] + (mh - dh) / 2, dw, dh]);
                    if hue::win::place(&title, r) { self.placed.insert(m); }
                } else if !big && self.frame % 15 == 0 {
                    // запоминаем, куда пользователь передвинул/растянул окно — только если оно не свёрнуто и на своём мониторе
                    if let Some((r, iconic)) = hue::win::win_rect(&title) {
                        if !iconic && inside(&r) { self.store.lock().unwrap().winphys.insert(mon.id.clone(), r); }
                        else if !iconic && !inside(&r) && r[0] < -5000 { self.placed.remove(&m); }
                    }
                }
            }
            if !big {
                self.sh.lock().unwrap().drawn = Some((m, rgb));
                // запоминаем, куда пользователь передвинул и как растянул окно (builder при этом не меняется — окно не прыгает)
                if let Some((o, i)) = geo {
                    let mut st = self.store.lock().unwrap();
                    st.win.insert(mon.id.clone(), [i.width(), i.height()]);
                    if o.min.x > -5000.0 && o.min.y > -5000.0 { st.winpos.insert(mon.id.clone(), [o.min.x, o.min.y]); }
                }
            }
        }
    }
}

/// XYZ (абсолютные) → sRGB 8 бит для показа на экране, белый = wy.
fn to_srgb(x: V3, wy: f64) -> Color32 {
    let l = mul(&inv(&rgb_to_xyz_matrix(SRGB, D65_XY)).unwrap(), x.map(|v| v / wy.max(1e-6)));
    let e = l.map(|v| { let v = v.clamp(0.0, 1.0); (if v <= 0.0031308 { 12.92 * v } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 } * 255.0).round() as u8 });
    Color32::from_rgb(e[0], e[1], e[2])
}
/// Панель «что видит датчик»: показано на экране / видит датчик / должно быть.
fn sensor_view(ui: &mut egui::Ui, (rgb, x, exp, wy): ([u8; 3], V3, Option<V3>, f64)) {
    ui.horizontal(|ui| {
        let sw = |ui: &mut egui::Ui, c: Color32, t: &str| { ui.vertical(|ui| {
            let (r, _) = ui.allocate_exact_size(egui::vec2(90.0, 56.0), egui::Sense::hover());
            ui.painter().rect_filled(r, 4.0, c); ui.painter().rect_stroke(r, 4.0, egui::Stroke::new(1.0f32, MUTED), egui::StrokeKind::Inside);
            ui.label(RichText::new(t).small()); }); };
        sw(ui, Color32::from_rgb(rgb[0], rgb[1], rgb[2]), hue::i18n::tr("на экране", "on screen"));
        sw(ui, to_srgb(x, wy), hue::i18n::tr("видит датчик", "sensor sees"));
        if let Some(e) = exp { sw(ui, to_srgb(e, wy), hue::i18n::tr("должно быть", "should be")); }
        ui.vertical(|ui| {
            let xy = xyz_to_xy(x);
            ui.label(RichText::new(if hue::i18n::en() { format!("Luminance {:.1} cd/m²", x[1]) } else { format!("Яркость {:.1} кд/м²", x[1]) }).size(16.0));
            ui.label(format!("x {:.4}  y {:.4}  ·  {:.0} K", xy[0], xy[1], cct(xy)));
            if let Some(e) = exp {
                let d = de_xyz(e, x, xy_to_xyz(D65_XY, wy));
                let p = [0, 1, 2].map(|i| if e[i].abs() > 1e-6 { (x[i] / e[i] - 1.0) * 100.0 } else { 0.0 });
                ui.label(RichText::new(if hue::i18n::en() { format!("Difference ΔE {d:.2}  ·  X {:+.1}%  Y {:+.1}%  Z {:+.1}%", p[0], p[1], p[2]) } else { format!("Отличие ΔE {d:.2}  ·  X {:+.1}%  Y {:+.1}%  Z {:+.1}%", p[0], p[1], p[2]) })
                    .size(16.0).color(if d < 1.0 { OK } else if d < 3.0 { WARN } else { BAD }));
            }
        });
    });
}

fn dev_table(ui: &mut egui::Ui, id: &str, rows: Vec<([u8; 3], String, String)>) {
    egui::ScrollArea::vertical().id_salt(id).max_height(260.0).show(ui, |ui| egui::Grid::new(id).striped(true).show(ui, |ui| {
        ui.label(""); ui.label("RGB"); ui.label("ΔE2000"); ui.label(hue::i18n::tr("Отклонение X / Y / Z", "Deviation X / Y / Z")); ui.end_row();
        for (c, a, b) in rows {
            let (r, _) = ui.allocate_exact_size(egui::vec2(28.0, 16.0), egui::Sense::hover());
            ui.painter().rect_filled(r, 2.0, Color32::from_rgb(c[0], c[1], c[2]));
            ui.label(format!("{} {} {}", c[0], c[1], c[2])); ui.label(a); ui.label(b); ui.end_row();
        }
    }));
}

fn main() -> eframe::Result {
    if std::env::args().any(|x| x == "--mcp") { #[cfg(windows)] hue::win::attach_console(); hue::mcp::stdio_bridge(hue::mcp::PORT); return Ok(()) }
    let daemon = std::env::args().any(|x| x == "--daemon" || x == "--tray");
    { let st = Store::load(); hue::i18n::set_en(match st.lang.as_deref() { Some(l) => l == "en", None => !hue::i18n::system_ru() }); }
    let icon = eframe::icon_data::from_png_bytes(include_bytes!("../assets/icon.png")).expect("icon");
    let opts = eframe::NativeOptions { viewport: ViewportBuilder::default().with_icon(icon.clone()).with_inner_size([1180.0, std::env::var("HUE_H").ok().and_then(|v| v.parse().ok()).unwrap_or(780.0)]).with_title(hue::i18n::tr("HUE — одинаковый цвет на всех мониторах", "HUE — the same colour on every monitor")), ..Default::default() };
    eframe::run_native("HUE", opts, Box::new(|cc| {
        setup_style(&cc.egui_ctx);
        #[allow(unused_mut)]
        let mut app = App::new();
        if app.store.lock().unwrap().mcp || std::env::args().any(|x| x == "--mcp-server") { app.start_mcp(&cc.egui_ctx); }
        #[cfg(windows)] {
            use raw_window_handle::{HasWindowHandle, RawWindowHandle};
            if let Ok(h) = cc.window_handle() { if let RawWindowHandle::Win32(w) = h.as_raw() { tray::set_hwnd(w.hwnd.get()) } }
            app.tray = tray::create(icon.rgba.clone(), icon.width, icon.height);
            app.hide_pending = daemon && app.tray;
            let (st, sh) = (app.store.clone(), app.sh.clone());
            tray::on_quit(move || {
                // идёт замер — останавливаем и ждём, пока задание вернёт кривые и подсветку как было
                if sh.lock().unwrap_or_else(|e| e.into_inner()).busy {
                    sh.lock().unwrap_or_else(|e| e.into_inner()).stop = true;
                    let t = Instant::now();
                    while sh.lock().unwrap_or_else(|e| e.into_inner()).busy && t.elapsed() < Duration::from_secs(15) { std::thread::sleep(Duration::from_millis(50)) }
                }
                st.lock().unwrap_or_else(|e| e.into_inner()).save()
            });
        }
        if daemon && !app.hide_pending { cc.egui_ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true)); }
        Ok(Box::new(app))
    }))
}

// ================= Авто-яркость (демон) =================
#[derive(Default, Clone)]
struct BState { lux: Option<f64>, ema: Option<f64>, target: f64, vals: HashMap<String, u32>, msg: String, kick: bool }

#[cfg(windows)]
fn ddc_set(dev: &str, v: u32) -> Result<()> { hue::winbright::ddc_set(dev, 0x10, v) }
#[cfg(windows)]
fn ddc_get(dev: &str) -> Result<u32> { Ok(hue::winbright::ddc_get(dev, 0x10)?.0) }
#[cfg(not(windows))]
fn fake() -> &'static Mutex<HashMap<String, u32>> { static M: std::sync::OnceLock<Mutex<HashMap<String, u32>>> = std::sync::OnceLock::new(); M.get_or_init(Default::default) }
#[cfg(not(windows))]
fn ddc_set(dev: &str, v: u32) -> Result<()> { fake().lock().unwrap().insert(dev.into(), v); Ok(()) }
#[cfg(not(windows))]
fn ddc_get(dev: &str) -> Result<u32> { Ok(*fake().lock().unwrap().get(dev).unwrap_or(&50)) }

/// Код VCP (DDC/CI) → (текущее, максимум). В виртуальном стенде: 0x10 — подсветка, 0x16/0x18/0x1A — усиление R/G/B.
fn vcp_get(rig: &Option<Arc<Mutex<Rig>>>, i: usize, dev: &str, code: u8) -> Result<(u32, u32)> {
    if let Some(r) = rig {
        let r = r.lock().unwrap();
        return Ok(match code { 0x16 | 0x18 | 0x1A => { let ch = ((code - 0x16) / 2) as usize; ((r.gains.get(i).map(|g| g[ch]).unwrap_or(1.0) * 50.0).round() as u32, 100) }
            _ => (((r.level.get(i).copied().unwrap_or(1.0) - 0.25) / 0.75 * 100.0).round().clamp(0.0, 100.0) as u32, 100) });
    }
    #[cfg(windows)] { hue::winbright::ddc_get(dev, code) }
    #[cfg(not(windows))] { let _ = i; Ok((*fake().lock().unwrap().get(&format!("{dev}:{code}")).unwrap_or(&50), 100)) }
}
fn vcp_set(rig: &Option<Arc<Mutex<Rig>>>, i: usize, dev: &str, code: u8, v: u32) -> Result<()> {
    if code == 0x10 { return set_backlight(rig, i, dev, v) }
    if let Some(r) = rig { let mut r = r.lock().unwrap(); let ch = ((code - 0x16) / 2) as usize; if let Some(g) = r.gains.get_mut(i) { g[ch] = (v as f64 / 50.0).min(1.3) } return Ok(()) }
    #[cfg(windows)] { hue::winbright::ddc_set(dev, code, v) }
    #[cfg(not(windows))] { fake().lock().unwrap().insert(format!("{dev}:{code}"), v); Ok(()) }
}
/// Установить яркость подсветки (и в виртуальном стенде).
fn set_backlight(rig: &Option<Arc<Mutex<Rig>>>, i: usize, dev: &str, v: u32) -> Result<()> {
    if let Some(r) = rig && let Some(l) = r.lock().unwrap().level.get_mut(i) { *l = 0.25 + 0.75 * v as f64 / 100.0 }
    ddc_set(dev, v.min(100))
}

/// Один шаг демона: освещённость → цель → DDC каждому монитору.
fn bright_tick(store: &Arc<Mutex<Store>>, bs: &Arc<Mutex<BState>>, slot: &Arc<Mutex<Option<Box<dyn Sensor>>>>, mons: &[Mon], rig: &Option<Arc<Mutex<Rig>>>) {
    let b = store.lock().unwrap().bright.clone();
    // идёт замер (датчик забрало задание) — подсветку не трогаем, иначе испортим калибровку
    if JOB_BUSY.load(std::sync::atomic::Ordering::SeqCst) { return }
    if b.auto {
        // датчик берём только если он свободен (не идёт калибровка цвета)
        let lux = slot.try_lock().ok().and_then(|mut g| g.as_mut().and_then(|s| s.ambient_lux().ok().flatten()));
        let mut st = bs.lock().unwrap();
        if let Some(l) = lux { st.lux = Some(l); st.ema = Some(st.ema.map(|e| e + b.smooth.clamp(0.05, 1.0) * (l - e)).unwrap_or(l)); }
    }
    let target = { let st = bs.lock().unwrap(); match (b.auto, st.ema) { (true, Some(e)) => b.target(e), _ => (b.nits_lo + b.nits_hi) / 2.0 * b.offset } };
    let mut msg = vec![];
    let mut vals = HashMap::new();
    for (i, m) in mons.iter().enumerate() {
        let Some(mb) = b.mons.get(&m.id) else { continue };
        if !mb.managed { continue }
        let tg = hue::bright::mon_target(&b, target, mb);
        let want = ddc_for(&mb.table, tg).unwrap_or_else(|| (10.0 + 90.0 * ((tg - b.nits_lo) / (b.nits_hi - b.nits_lo).max(1.0)).clamp(0.0, 1.0)).round() as u32).min(100);
        let last = bs.lock().unwrap().vals.get(&m.id).copied().or(mb.last);
        let v = match last { Some(l) if (want as i32 - l as i32).abs() > 8 => if want > l { l + 8 } else { l - 8 }, _ => want }; // плавно, не больше 8 за шаг
        if last != Some(v) && let Err(e) = set_backlight(rig, i, &m.dev, v) { msg.push(format!("{}: {e}", m.title)); continue }
        vals.insert(m.id.clone(), v);
    }
    let mut st = bs.lock().unwrap();
    st.target = target; st.vals.extend(vals.clone());
    st.msg = msg.join("; ");
    drop(st);
    let mut s = store.lock().unwrap();
    for (id, v) in vals { if let Some(mb) = s.bright.mons.get_mut(&id) { mb.last = Some(v) } }
}

impl App {
    /// Загрузчик кривых: Windows и программы (игры, драйвер после сна, смена разрешения) сбрасывают кривые видеокарты.
    /// Раз в 3 секунды сверяем кривые каждого подогнанного монитора с нужными и возвращаем, если сбились.
    fn start_loader(&self) {
        let (store, env, fixes) = (self.store.clone(), self.env.clone(), self.loader_fixes.clone());
        std::thread::spawn(move || loop {
            std::thread::sleep(Duration::from_secs(3));
            if JOB_BUSY.load(std::sync::atomic::Ordering::SeqCst) { continue }
            let want: Vec<(usize, Vcgt)> = {
                let s = store.lock().unwrap_or_else(|e| e.into_inner());
                if !s.loader { continue }
                let (mons, _) = env.lock().unwrap_or_else(|e| e.into_inner()).clone();
                mons.iter().enumerate().filter_map(|(i, m)| s.targets.get(&m.id).filter(|t| t.enabled && !t.vcgt.is_empty()).map(|t| (i, live_ramp(t)))).collect()
            };
            if want.is_empty() { continue }
            let (mons, rig) = env.lock().unwrap_or_else(|e| e.into_inner()).clone();
            let ramps = Ramps { rig, devs: mons.iter().map(|m| m.dev.clone()).collect() };
            for (i, v) in want {
                let cur = ramps.get(i);
                let off = (0..3).flat_map(|ch| (0..256).step_by(15).map(move |k| (ch, k))).any(|(ch, k)| (cur[ch][k] as i32 - v[ch][k] as i32).abs() > 512);
                if off && ramps.set(i, &v).is_ok() { let mut f = fixes.lock().unwrap(); f.0 += 1; f.1 = Some(Instant::now()); }
            }
        });
    }
    fn start_daemon(&mut self) {
        use std::sync::atomic::Ordering::*;
        // каждый запуск получает свой номер; поток работает, пока номер актуален — двух демонов не бывает
        let my = self.running.fetch_add(1, SeqCst) + 1;
        if my.is_multiple_of(2) { self.running.fetch_add(1, SeqCst); }
        let my = self.running.load(SeqCst);
        let (store, bs, slot, env, run) = (self.store.clone(), self.bs.clone(), self.sensor.clone(), self.env.clone(), self.running.clone());
        std::thread::spawn(move || {
            while run.load(SeqCst) == my {
                let (mons, rig) = env.lock().unwrap().clone();
                bright_tick(&store, &bs, &slot, &mons, &rig);
                let iv = store.lock().unwrap().bright.interval_s.max(1) * 10;
                for _ in 0..iv { if run.load(SeqCst) != my || std::mem::take(&mut bs.lock().unwrap().kick) { break } std::thread::sleep(Duration::from_millis(100)) }
            }
        });
    }
    /// Нечётное значение счётчика — демон работает, чётное — остановлен.
    fn stop_daemon(&mut self) { let r = &self.running; if r.load(std::sync::atomic::Ordering::SeqCst) % 2 == 1 { r.fetch_add(1, std::sync::atomic::Ordering::SeqCst); } }
    fn start_hotkeys(&mut self) {
        #[cfg(windows)] {
            hue::winbright::stop_hotkeys(self.hk_tid);
            let b = self.store.lock().unwrap().bright.clone();
            let (store, bs) = (self.store.clone(), self.bs.clone());
            let (tid, bad) = hue::winbright::hotkeys(vec![(1, b.key_up.clone()), (2, b.key_down.clone()), (3, b.key_auto.clone())], move |id| {
                let mut s = store.lock().unwrap();
                let k = 1.0 + s.bright.step_pct / 100.0;
                match id { 1 => s.bright.offset = (s.bright.offset * k).min(4.0), 2 => s.bright.offset = (s.bright.offset / k).max(0.1), _ => s.bright.auto = !s.bright.auto }
                s.save();
                drop(s); // порядок блокировок: store и bs никогда не держатся вместе
                bs.lock().unwrap().kick = true;
            });
            self.hk_tid = tid;
            if !bad.is_empty() { self.sh.lock().unwrap().log(if hue::i18n::en() { format!("Could not assign keys: {} (taken by another app or invalid)", bad.join(", ")) } else { format!("Не удалось назначить клавиши: {} (заняты другой программой или неверная запись)", bad.join(", ")) }) }
        }
    }
    fn start_bright_cal(&self, ui: &egui::Context, which: Vec<usize>) {
        let (mons, rig) = (self.mons.clone(), self.rig.clone());
        self.job(ui, hue::i18n::tr("Калибровка яркости", "Brightness calibration"), move |c, st| {
            let corr = st.lock().unwrap().corr();
            let levels = [0u32, 20, 40, 60, 80, 100];
            c.total = levels.len() * which.len();
            for &i in &which {
                let m = &mons[i];
                c.armed = false; // для каждого монитора — свой «Пуск»
                c.gate(i)?;
                let orig = ddc_get(&m.dev).unwrap_or(50);
                c.undo_ddc.push((i, m.dev.clone(), 0x10, orig));
                let mut tab = vec![];
                for (k, &v) in levels.iter().enumerate() {
                    c.gate(i)?;
                    set_backlight(&rig, i, &m.dev, v)?;
                    c.show(vec![(i, [255; 3])]);
                    std::thread::sleep(Duration::from_millis(1500)); // подсветка устанавливается
                    let y = mul(&corr, c.read(1)?)[1];
                    { let mut s = c.sh.lock().unwrap(); c.done += 1; s.progress = c.done as f32 / c.total as f32;
                      s.status = if hue::i18n::en() { format!("Brightness “{}”: slider {v} → {y:.0} cd/m² ({}/{})", m.title, k + 1, levels.len()) } else { format!("Яркость «{}»: ползунок {v} → {y:.0} кд/м² ({}/{})", m.title, k + 1, levels.len()) }; }
                    tab.push((v, y));
                }
                set_backlight(&rig, i, &m.dev, orig)?;
                c.undo_ddc.pop(); // этот монитор уже вернули сами — при отмене следующего его не трогаем
                st.lock().unwrap().bright.mons.entry(m.id.clone()).or_default().table = tab;
            }
            Ok(String::new())
        });
    }
    /// Подсветка монитора под яркость белого эталона (двоичный поиск по DDC с замерами датчиком).
    fn start_backlight_match(&self, ui: &egui::Context, i: usize) {
        let (mons, rig, bs) = (self.mons.clone(), self.rig.clone(), self.bs.clone());
        self.job(ui, tr("Подсветка под эталон", "Backlight to reference"), move |c, st| {
            let m = &mons[i];
            let (corr, want) = { let s = st.lock().unwrap(); (s.corr(), s.reference.iter().find(|x| x.rgb == [255; 3]).map(|x| x.xyz[1])) };
            let want = want.ok_or_else(|| anyhow::anyhow!(tr("Сначала измерьте эталон (шаг «Эталон»).", "Measure the reference first (“Reference” step).")))?;
            c.total = 9; c.armed = false; c.gate(i)?;
            c.undo_ddc.push((i, m.dev.clone(), 0x10, ddc_get(&m.dev).unwrap_or(50)));
            c.show(vec![(i, [255; 3])]);
            let mut pts = vec![];
            let (v, y) = hue::bright::search_backlight(want, |v| {
                c.gate(i)?;
                set_backlight(&rig, i, &m.dev, v)?;
                std::thread::sleep(Duration::from_millis(1300)); // подсветка устанавливается
                let y = mul(&corr, c.read(1)?)[1];
                pts.push((v, y));
                let mut s = c.sh.lock().unwrap(); c.done += 1; s.progress = (c.done as f32 / c.total as f32).min(0.95);
                s.status = if hue::i18n::en() { format!("“{}”: backlight {v} → {y:.0} cd/m² (reference {want:.0})", m.title) } else { format!("«{}»: подсветка {v} → {y:.0} кд/м² (эталон {want:.0})", m.title) };
                Ok(y)
            })?;
            set_backlight(&rig, i, &m.dev, v)?;
            {
                let mut s = st.lock().unwrap();
                let mb = s.bright.mons.entry(m.id.clone()).or_default();
                mb.last = Some(v);
                bs.lock().unwrap().vals.insert(m.id.clone(), v); // экран «Яркость» и демон сразу видят новое значение
                if mb.table.len() < 2 { pts.sort_by_key(|p| p.0); pts.dedup_by_key(|p| p.0); if pts.len() >= 2 { mb.table = pts } }
                s.save();
            }
            let d = (y / want - 1.0) * 100.0;
            Ok(if d < -3.0 {
                if hue::i18n::en() { format!("“{}” is at maximum backlight ({y:.0} cd/m²) and still {:.0}% dimmer than the reference ({want:.0}). Lower the reference brightness or let auto-brightness level all monitors to the dimmest one.", m.title, -d) }
                else { format!("«{}» на максимуме подсветки ({y:.0} кд/м²) и всё ещё на {:.0}% темнее эталона ({want:.0}). Убавьте яркость эталона или включите в авто-яркости «равнять по самому тусклому».", m.title, -d) }
            } else if hue::i18n::en() { format!("✔ “{}”: backlight {v} → {y:.0} cd/m², reference {want:.0} ({d:+.0}%).", m.title) }
              else { format!("✔ «{}»: подсветка {v} → {y:.0} кд/м², эталон {want:.0} ({d:+.0}%).", m.title) })
        });
    }
    fn bright_screen(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        head(ui, hue::i18n::tr("Авто-яркость", "Auto brightness"), self.step);
        hint(ui, hue::i18n::tr("Программа меряет свет в комнате датчиком Huey и сама меняет яркость подсветки всех мониторов (через DDC/CI), чтобы они светили одинаково.", "The app measures room light with the Huey sensor and adjusts the backlight of every monitor (via DDC/CI) so they all glow the same."));
        ui.label(RichText::new(hue::i18n::tr("Положите Huey лицом в комнату (не на экран). В меню мониторов должен быть включён DDC/CI.", "Lay the Huey facing the room (not on a screen). DDC/CI must be enabled in each monitor’s menu.")).color(WARN));
        ui.add_space(8.0);
        card(ui, |ui| {
        let (mut en, mut au) = { let b = &self.store.lock().unwrap().bright; (b.enabled, b.autostart) };
        ui.horizontal(|ui| {
            if ui.checkbox(&mut en, RichText::new(hue::i18n::tr("Включить авто-яркость", "Enable auto brightness")).size(18.0)).changed() {
                self.store.lock().unwrap().bright.enabled = en;
                if en { self.start_daemon() } else { self.stop_daemon() }
                self.store.lock().unwrap().save();
            }
            if ui.checkbox(&mut au, RichText::new(hue::i18n::tr("Запускать вместе с Windows", "Start with Windows")).size(18.0)).changed() {
                self.store.lock().unwrap().bright.autostart = au;
                #[cfg(windows)] if let Err(e) = hue::winbright::set_autostart(au) { self.sh.lock().unwrap().log(if hue::i18n::en() { format!("Autostart: {e}") } else { format!("Автозапуск: {e}") }) }
                self.store.lock().unwrap().save();
            }
        });
        { let st = self.bs.lock().unwrap().clone(); let b = &self.store.lock().unwrap().bright.clone();
          ui.add_space(8.0);
          ui.horizontal(|ui| {
              let cell = |ui: &mut egui::Ui, l: &str, v: String| { ui.vertical(|ui| { ui.set_min_width(170.0); ui.label(mono(l)); ui.label(RichText::new(v).font(sb(28.0)).color(INK)); }); };
              cell(ui, tr("Свет в комнате", "Room light"), st.ema.map(|l| format!("{l:.0} {}", tr("лк", "lx"))).unwrap_or("—".into()));
              cell(ui, tr("Цель", "Target"), format!("{:.0} {}", st.target, tr("кд/м²", "cd/m²")));
              cell(ui, tr("Режим", "Mode"), format!("{}{}", if b.auto { tr("авто", "auto") } else { tr("вручную", "manual") }, if (b.offset - 1.0).abs() > 0.01 { format!(" {:+.0}%", (b.offset - 1.0) * 100.0) } else { String::new() }));
          });
          if !st.msg.is_empty() { ui.colored_label(WARN, &st.msg); } }
        });
        ui.add_space(12.0);
        let mut cal = None; let mut bl = None; let mut trim_changed = false;
        card(ui, |ui| {
        ui.label(mono(tr("Мониторы", "Monitors")));
        egui::Grid::new("bm").striped(true).show(ui, |ui| {
            ui.label(hue::i18n::tr("Управлять", "Control")); ui.label(hue::i18n::tr("Монитор", "Monitor")); ui.label(hue::i18n::tr("Яркость (DDC)", "Brightness (DDC)")); ui.label(hue::i18n::tr("Калибровка", "Calibration")); ui.label(""); ui.label(tr("Поправка", "Trim")); ui.label(""); ui.end_row();
            let vals = self.bs.lock().unwrap().vals.clone();
            for (i, m) in self.mons.iter().enumerate() {
                let mut s = self.store.lock().unwrap();
                let mb = s.bright.mons.entry(m.id.clone()).or_default();
                ui.checkbox(&mut mb.managed, "");
                ui.label(format!("{}. {}{}", i + 1, m.title, if i == self.refi { hue::i18n::tr(" (эталон)", " (reference)") } else { "" }));
                ui.label(vals.get(&m.id).or(mb.last.as_ref()).map(|v| v.to_string()).unwrap_or("—".into()));
                ui.label(if mb.table.len() >= 2 { if hue::i18n::en() { format!("✔ {:.0}–{:.0} cd/m²", mb.table.first().unwrap().1, mb.table.last().unwrap().1) } else { format!("✔ {:.0}–{:.0} кд/м²", mb.table.first().unwrap().1, mb.table.last().unwrap().1) } } else { hue::i18n::tr("нет — яркость будет примерной", "no — brightness will be approximate").into() });
                if ui.button(hue::i18n::tr("Калибровать", "Calibrate")).clicked() { cal = Some(vec![i]) }
                if ui.add(egui::DragValue::new(&mut mb.trim).range(-50.0..=100.0).speed(0.5).suffix(" %")).on_hover_text(tr("Поправка подсветки этого монитора: + ярче, − темнее", "Backlight trim for this monitor: + brighter, − dimmer")).changed() { trim_changed = true }
                if ui.button(tr("Под эталон", "To reference")).on_hover_text(tr("Повесьте датчик на монитор: программа подберёт подсветку так, чтобы белый был как на эталоне", "Place the sensor on the monitor: the app finds the backlight that makes white as bright as on the reference")).clicked() { bl = Some(i) }
                ui.end_row();
            }
        });
        if let Some(r) = self.mons.get(self.refi)
            && self.store.lock().unwrap().bright.mons.get(&r.id).map(|m| m.managed).unwrap_or(false) {
                ui.colored_label(WARN, hue::i18n::tr("Внимание: цвета подгонялись при той яркости эталона, что была во время замера. Если авто-яркость будет её менять, оттенки на других мониторах могут немного разойтись.", "Note: colours were matched at the reference brightness used during measurement. If auto-brightness changes it, shades on other monitors may drift slightly."));
            }
        if ui.button(RichText::new(hue::i18n::tr("Калибровать яркость всех мониторов", "Calibrate brightness of all monitors")).size(17.0)).clicked() { cal = Some((0..self.mons.len()).filter(|&i| self.store.lock().unwrap().bright.mons.get(&self.mons[i].id).map(|m| m.managed).unwrap_or(false)).collect()) }
        ui.label(RichText::new(hue::i18n::tr("Калибровка: повесьте датчик на белый квадрат, нажмите «Пуск» — программа проверит 6 уровней яркости (≈10 с на монитор). Затем верните датчик лицом в комнату.", "Calibration: place the sensor on the white square and press “Start” — the app checks 6 brightness levels (≈10 s per monitor). Then turn the sensor back to face the room.")).small());
        });
        {
            let mut s = self.store.lock().unwrap();
            if ui.checkbox(&mut s.bright.match_dimmest, tr("Равнять по самому тусклому монитору (не требовать больше, чем он может)", "Level to the dimmest monitor (never ask for more than it can do)")).changed() { trim_changed = true }
        }
        if trim_changed { self.store.lock().unwrap().save(); self.bs.lock().unwrap().kick = true; } // демон применит сам, UI не ждёт DDC
        if let Some(w) = cal { self.start_bright_cal(ctx, w) }
        if let Some(i) = bl { self.start_backlight_match(ctx, i) }
        ui.add_space(8.0);
        let mut kick = false; let mut keys = false;
        ui.add_space(12.0);
        card(ui, |ui| ui.collapsing(RichText::new(tr("Настройки и клавиши", "Settings and keys")).size(15.0), |ui| {
            let mut s = self.store.lock().unwrap();
            let b = &mut s.bright;
            kick |= ui.checkbox(&mut b.auto, hue::i18n::tr("Автоматически по освещённости (иначе — только с клавиатуры)", "Automatic by room light (otherwise keyboard only)")).changed();
            ui.label(hue::i18n::tr("В темноте:", "In the dark:"));
            ui.horizontal(|ui| { kick |= ui.add(egui::Slider::new(&mut b.lux_lo, 0.5..=50.0).text(hue::i18n::tr("лк и меньше →", "lx and less →"))).changed(); kick |= ui.add(egui::Slider::new(&mut b.nits_lo, 20.0..=200.0).text(hue::i18n::tr("кд/м²", "cd/m²"))).changed(); });
            ui.label(hue::i18n::tr("При ярком свете:", "In bright light:"));
            ui.horizontal(|ui| { kick |= ui.add(egui::Slider::new(&mut b.lux_hi, 50.0..=2000.0).logarithmic(true).text(hue::i18n::tr("лк и больше →", "lx and more →"))).changed(); kick |= ui.add(egui::Slider::new(&mut b.nits_hi, 60.0..=400.0).text(hue::i18n::tr("кд/м²", "cd/m²"))).changed(); });
            ui.add(egui::Slider::new(&mut b.interval_s, 1..=60).text(hue::i18n::tr("опрос датчика, с", "sensor polling, s")));
            ui.add(egui::Slider::new(&mut b.smooth, 0.05..=1.0).text(hue::i18n::tr("сглаживание (меньше — плавнее)", "smoothing (lower is smoother)")));
            ui.add(egui::Slider::new(&mut b.step_pct, 2.0..=30.0).text(hue::i18n::tr("шаг клавиш, %", "key step, %")));
            if ui.button(hue::i18n::tr("Сбросить ручную поправку", "Reset manual offset")).clicked() { b.offset = 1.0; kick = true }
            ui.separator();
            ui.label(hue::i18n::tr("Клавиши (глобальные, работают в любой программе):", "Keys (global, work in any app):"));
            for (t, k) in [(hue::i18n::tr("Ярче", "Brighter"), &mut b.key_up), (hue::i18n::tr("Темнее", "Dimmer"), &mut b.key_down), (hue::i18n::tr("Авто вкл/выкл", "Auto on/off"), &mut b.key_auto)] {
                ui.horizontal(|ui| { ui.label(t); ui.text_edit_singleline(k); });
            }
            keys = ui.button(hue::i18n::tr("Применить клавиши", "Apply keys")).clicked();
            ui.label(RichText::new(hue::i18n::tr("MX Keys: клавиши яркости приходят как F13 (темнее) и F14 (ярче) — они уже назначены и управляют всеми мониторами. Если наоборот — поменяйте местами.", "MX Keys: brightness keys arrive as F13 (dimmer) and F14 (brighter) — they are already assigned and control all monitors. If reversed, swap them.")).small());
        }));
        if kick { self.bs.lock().unwrap().kick = true; self.store.lock().unwrap().save(); }
        if keys { self.store.lock().unwrap().save(); self.start_hotkeys(); }
    }
}

// ================= Трей (Windows) =================
#[cfg(windows)]
mod tray {
    use std::cell::RefCell;
    use std::sync::atomic::{AtomicIsize, Ordering};
    use std::sync::OnceLock;
    use tray_icon::menu::{Menu, MenuEvent, MenuItem};
    use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};
    use windows_sys::Win32::UI::WindowsAndMessaging::{SetForegroundWindow, ShowWindow, SW_HIDE, SW_RESTORE};
    static HWND: AtomicIsize = AtomicIsize::new(0);
    static ON_QUIT: OnceLock<Box<dyn Fn() + Send + Sync>> = OnceLock::new();
    // иконка живёт в главном потоке (там же вызываются обработчики меню)
    thread_local! { static TRAY: RefCell<Option<(TrayIcon, MenuItem, MenuItem)>> = const { RefCell::new(None) }; }
    pub fn set_hwnd(h: isize) { HWND.store(h, Ordering::SeqCst) }
    /// Что сделать перед выходом из меню трея (сохранить настройки).
    pub fn on_quit(f: impl Fn() + Send + Sync + 'static) { let _ = ON_QUIT.set(Box::new(f)); }
    /// Показать / спрятать главное окно (напрямую через Win32 — работает, даже когда окно скрыто).
    pub fn show(on: bool) {
        let h = HWND.load(Ordering::SeqCst) as *mut core::ffi::c_void;
        if h.is_null() { return }
        unsafe { ShowWindow(h, if on { SW_RESTORE } else { SW_HIDE }); if on { SetForegroundWindow(h); } }
    }
    fn quit() {
        if let Some(f) = ON_QUIT.get() { f() }
        TRAY.with(|t| drop(t.borrow_mut().take())); // убрать иконку из трея сразу, без «призрака»
        std::process::exit(0)
    }
    /// Подписи меню и подсказки — на текущем языке.
    pub fn relabel() {
        TRAY.with(|t| if let Some((icon, open, q)) = t.borrow().as_ref() {
            open.set_text(hue::i18n::tr("Открыть HUE", "Open HUE"));
            q.set_text(hue::i18n::tr("Выход", "Quit"));
            let _ = icon.set_tooltip(Some(hue::i18n::tr("HUE — одинаковый цвет и авто-яркость", "HUE — same colour and auto brightness")));
        });
    }
    pub fn create(rgba: Vec<u8>, w: u32, h: u32) -> bool {
        let menu = Menu::new();
        let open = MenuItem::with_id("open", hue::i18n::tr("Открыть HUE", "Open HUE"), true, None);
        let q = MenuItem::with_id("quit", hue::i18n::tr("Выход", "Quit"), true, None);
        if menu.append(&open).is_err() || menu.append(&q).is_err() { return false }
        MenuEvent::set_event_handler(Some(std::sync::Arc::new(|e: MenuEvent| {
            if e.id == "open" { show(true) } else if e.id == "quit" { quit() }
        })));
        TrayIconEvent::set_event_handler(Some(|e: TrayIconEvent| match e {
            TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } | TrayIconEvent::DoubleClick { button: MouseButton::Left, .. } => show(true),
            _ => {}
        }));
        let Ok(ic) = Icon::from_rgba(rgba, w, h) else { return false };
        let Ok(icon) = TrayIconBuilder::new().with_icon(ic).with_tooltip(hue::i18n::tr("HUE — одинаковый цвет и авто-яркость", "HUE — same colour and auto brightness"))
            .with_menu(Box::new(menu)).with_menu_on_left_click(false).build() else { return false };
        TRAY.with(|t| *t.borrow_mut() = Some((icon, open, q)));
        true
    }
}

// ================= Нет эталонного монитора: экран Apple через веб + стандарт sRGB =================
fn device_name(agent: &str) -> &'static str {
    if agent.contains("iPhone") { "iPhone" } else if agent.contains("iPad") { "iPad" } else if agent.contains("Macintosh") { "Mac / iPad" } else if agent.contains("Android") { "Android" } else { hue::i18n::tr("устройство", "device") }
}
fn qr(ui: &mut egui::Ui, text: &str, px: f32) {
    let Ok(code) = qrcode::QrCode::new(text) else { return };
    let w = code.width();
    let cols = code.to_colors();
    let m = px / (w + 8) as f32;
    let (r, _) = ui.allocate_exact_size(egui::vec2(px, px), egui::Sense::hover());
    let p = ui.painter();
    p.rect_filled(r, 4.0, Color32::WHITE);
    for (i, c) in cols.iter().enumerate() {
        if *c == qrcode::Color::Dark {
            let (x, y) = ((i % w) as f32, (i / w) as f32);
            p.rect_filled(egui::Rect::from_min_size(r.min + egui::vec2((x + 4.0) * m, (y + 4.0) * m), egui::vec2(m + 0.5, m + 0.5)), 0.0, Color32::BLACK);
        }
    }
}
impl App {
    fn no_reference_ui(&mut self, ui: &mut egui::Ui, _ctx: &egui::Context) {
        ui.collapsing(RichText::new(tr("Нет откалиброванного монитора? Эталон — экран iPhone / iPad / Mac", "No calibrated monitor? Use an iPhone / iPad / Mac screen as reference")).size(18.0), |ui| {
            hint(ui, tr("Шаг А. Откалибруйте датчик по экрану iPhone, iPad или Mac — они настроены на заводе.", "Step A. Calibrate the sensor against an iPhone, iPad or Mac screen — they are factory-calibrated."));
            let online = self.web.as_ref().map(|w| w.state.lock().unwrap().online()).unwrap_or(false);
            ui.horizontal(|ui| {
                if ui.add(egui::Button::new(RichText::new(tr("📱 Открыть веб-эталон", "📱 Open web reference")).size(17.0)).fill(ACC)).clicked() { self.web_open = true }
                if online { ui.label(RichText::new(tr("● устройство подключено", "● device connected")).color(OK)); }
            });
            ui.add_space(10.0);
            hint(ui, hue::i18n::tr("Шаг Б. Эталоном для мониторов взять стандарт sRGB (D65, гамма 2.2) — тогда подгоняются все мониторы.", "Step B. Use the sRGB standard (D65, gamma 2.2) as the reference — then every monitor is matched."));
            let mut st = self.store.lock().unwrap();
            ui.add(egui::Slider::new(&mut st.synth_nits, 60.0..=250.0).text(hue::i18n::tr("яркость белого, кд/м² (обычно 100–140)", "white luminance, cd/m² (usually 100–140)")));
            if ui.button(RichText::new(hue::i18n::tr("Использовать стандарт sRGB как эталон", "Use the sRGB standard as reference")).size(17.0)).clicked() {
                let mut set = patchset("standard");
                for c in patchset("verify").into_iter().chain(patchset("quick")).chain(gray_ramp(11)).chain(patchset("asus36")) { if !set.contains(&c) { set.push(c) } }
                let y = st.synth_nits;
                st.reference = synth_reference(&set, y); st.ref_id = "sRGB".into(); st.ref_date = now(); st.synth_ref = true;
                st.save();
                drop(st);
                self.sh.lock().unwrap().log(if hue::i18n::en() { format!("✔ Reference: sRGB standard, white {y:.0} cd/m². Go to “Match” — every monitor is matched.") } else { format!("✔ Эталон: стандарт sRGB, белый {y:.0} кд/м². Переходите к «Подгонке» — подгоняются все мониторы.") });
            }
        });
    }
}

impl App {
    /// Окно «Веб-эталон»: включить страницу, показать адрес и QR, объяснить шаги, запустить калибровку.
    fn web_panel(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let mut on = self.web.as_ref().map(|w| w.state.lock().unwrap().enabled).unwrap_or(false);
        if ui.checkbox(&mut on, RichText::new(tr("Веб-страница включена", "Web page is on")).size(18.0)).changed() {
            if on && self.web.is_none() {
                match hue::web::Web::start(8765).or_else(|_| hue::web::Web::start(0)) {
                    Ok(w) => self.web = Some(w),
                    Err(e) => self.sh.lock().unwrap().log(format!("{}: {e}", tr("Веб-страница не запустилась", "Web page did not start"))),
                }
            } else if let Some(w) = &self.web { w.state.lock().unwrap().enabled = on }
        }
        let Some(w) = &self.web else {
            hint(ui, tr("Включите — и откройте показанный адрес на iPhone, iPad или Mac в той же Wi-Fi-сети. Экран устройства станет эталоном, по которому программа поправит ошибку датчика.",
                "Turn it on and open the shown address on an iPhone, iPad or Mac on the same Wi-Fi. The device screen becomes the reference used to correct the sensor error."));
            ui.label(RichText::new(tr("Windows может спросить разрешение для сети — разрешите для «Частных сетей».", "Windows may ask for network permission — allow it for “Private networks”.")).small());
            return;
        };
        let (enabled, online, agent) = { let s = w.state.lock().unwrap(); (s.enabled, s.online(), s.agent.clone()) };
        if !enabled { hint(ui, tr("Страница выключена — устройства её не откроют.", "The page is off — devices cannot open it.")); return }
        let urls = w.urls();
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            if let Some(u) = urls.first() { qr(ui, u, 180.0); }
            ui.add_space(10.0);
            ui.vertical(|ui| {
                ui.label(mono(tr("Адрес страницы", "Page address")));
                for u in &urls {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(u).size(24.0).strong().color(INK));
                        if ui.button(tr("Копировать", "Copy")).clicked() { ctx.copy_text(u.clone()) }
                    });
                }
                ui.label(tr("Наведите камеру iPhone на QR-код или введите адрес в Safari.", "Point the iPhone camera at the QR code or type the address in Safari."));
                ui.add_space(8.0);
                if online { ui.label(RichText::new(format!("● {} {}", tr("Подключено:", "Connected:"), device_name(&agent))).size(18.0).color(OK)); }
                else { ui.label(RichText::new(format!("○ {}", tr("Ждём подключения устройства…", "Waiting for a device…"))).size(17.0).color(MUTED)); }
            });
        });
        ui.add_space(8.0);
        ui.label(mono(tr("Что сделать", "What to do")));
        for (i, (r, e)) in [
            ("Откройте адрес на iPhone, iPad или Mac (одна Wi-Fi-сеть с ПК).", "Open the address on an iPhone, iPad or Mac (same Wi-Fi as the PC)."),
            ("На устройстве выключите True Tone, Night Shift и автояркость, яркость — 70–80%.", "On the device, turn off True Tone, Night Shift and auto-brightness; set brightness to 70–80%."),
            ("Нажмите кнопку ниже, положите Huey в круг на экране устройства и нажмите «Пуск».", "Press the button below, lay the Huey in the circle on the device screen and press “Start”."),
            ("Дальше подгоняйте мониторы как обычно: эталоном — ваш эталонный монитор или стандарт sRGB.", "Then match monitors as usual — against your reference monitor or the sRGB standard."),
        ].iter().enumerate() { ui.label(RichText::new(format!("{}. {}", i + 1, tr(r, e))).size(16.0)); }
        ui.add_space(10.0);
        if ui.add_enabled(online, egui::Button::new(RichText::new(tr("Калибровать датчик по этому устройству", "Calibrate the sensor with this device").to_uppercase()).monospace().size(14.0).color(Color32::WHITE))
            .fill(ACC).corner_radius(6).min_size(egui::vec2(340.0, 46.0))).clicked() {
            let dev = format!("web:{}", device_name(&agent));
            self.job(ctx, tr("Датчик откалиброван по экрану устройства", "Sensor calibrated against the device screen"), move |c, st| do_sensor_cal(c, st, WEB, &dev));
        }
        if !online { ui.label(RichText::new(tr("Кнопка станет активной, когда устройство откроет страницу.", "The button becomes active once a device opens the page.")).small().color(MUTED)); }
        if let Some(sc) = &self.store.lock().unwrap().sensor && sc.ref_id.starts_with("web:") {
            ui.label(format!("{} {}: {:.1} → {:.1}", tr("Поправка датчика по", "Sensor correction from"), &sc.ref_id[4..], sc.de_before, sc.de_after));
        }
    }
}

// ================= Доводка: ручные кривые (весь экран) и оттенки (3D LUT) =================
const PATTERNS: [([u8; 3], &str, &str); 8] = [([255, 255, 255], "Белый", "White"), ([128, 128, 128], "Серый 50%", "Grey 50%"), ([26, 26, 26], "Тёмный 10%", "Dark 10%"),
    ([0, 0, 0], "Чёрный", "Black"), ([255, 0, 0], "Красный", "Red"), ([0, 255, 0], "Зелёный", "Green"), ([0, 0, 255], "Синий", "Blue"), ([224, 172, 140], "Телесный", "Skin")];
impl App {
    /// Цвет для цели в предпросмотре LUT: автоматическая подгонка охвата + ручные оттенки.
    fn lut_rgb(&self, p: [u8; 3]) -> [u8; 3] {
        let st = self.store.lock().unwrap();
        let Some(t) = st.targets.get(&self.mons[self.cur].id) else { return p };
        let (Some(rm), Some(tm)) = (Model::build(&st.reference, &|_, x| x), Model::build(&t.final_meas, &|_, x| x)) else { return p };
        let x = rm.forward(hue_adjust(p.map(|c| c as f64 / 255.0), &t.manual)).map(|v| v * t.scale);
        let c = mul(&inv(&tm.m).unwrap_or(I3), [0, 1, 2].map(|k| x[k] - tm.black[k]));
        [0, 1, 2].map(|ch| (tm.inverse(ch, c[ch].max(0.0)) * 255.0).round() as u8)
    }
    fn save_lut(&self) {
        let st = self.store.lock().unwrap();
        let id = self.mons[self.cur].id.clone();
        let Some(t) = st.targets.get(&id) else { return };
        let (Some(rm), Some(tm)) = (Model::build(&st.reference, &|_, x| x), Model::build(&t.final_meas, &|_, x| x)) else { return };
        let dir = PathBuf::from(&t.icc).parent().map(|p| p.to_path_buf()).unwrap_or_else(data_dir);
        let path = dir.join(format!("HUE_{id}_manual_33.cube"));
        let r = std::fs::write(&path, export::cube_m(&rm, &tm, t.scale, 33, &t.manual));
        drop(st);
        self.sh.lock().unwrap().log(match r { Ok(_) => format!("✔ 3D LUT: {}", path.display()), Err(e) => format!("✖ 3D LUT: {e}") });
    }
    fn finetune_ui(&mut self, ui: &mut egui::Ui, _ctx: &egui::Context) {
        head(ui, tr("Доводка (по желанию)", "Fine-tune (optional)"), self.step);
        hint(ui, tr("Если после подгонки монитор всё ещё отличается от эталона — поправьте вручную, сравнивая образцы на обоих экранах.", "If the monitor still differs from the reference after matching, adjust it by hand while comparing samples on both screens."));
        card(ui, |ui| {
            self.target_pick(ui);
            ui.checkbox(&mut self.visual, RichText::new(tr("Показать образец на эталоне и на этом мониторе", "Show the sample on the reference and on this monitor")).size(15.5));
            ui.label(mono(tr("Образец", "Sample")));
            ui.horizontal_wrapped(|ui| {
                for (c, ru, en) in PATTERNS {
                    let sel = self.pattern == c;
                    let (r, resp) = ui.allocate_exact_size(egui::vec2(92.0, 56.0), egui::Sense::click());
                    let p = ui.painter();
                    p.rect_filled(r, 12.0, Color32::WHITE);
                    p.rect_stroke(r, 12.0, egui::Stroke::new(if sel { 2.0f32 } else { 1.0 }, if sel { ACC } else { LINE }), egui::StrokeKind::Inside);
                    p.rect_filled(egui::Rect::from_min_size(r.min + egui::vec2(10.0, 10.0), egui::vec2(20.0, 20.0)), 4.0, Color32::from_rgb(c[0], c[1], c[2]));
                    p.text(r.min + egui::vec2(10.0, 40.0), egui::Align2::LEFT_CENTER, tr(ru, en), egui::FontId::proportional(13.0), INK);
                    if resp.clicked() { self.pattern = c; self.visual = true; }
                }
            });
        });
        let id = self.mons[self.cur].id.clone();
        let has = self.store.lock().unwrap().targets.contains_key(&id);
        if !has { ui.add_space(10.0); card(ui, |ui| hint(ui, tr("Сначала подгоните этот монитор на шаге «Подгонка».", "Match this monitor first on the “Match” step."))); return; }
        let (gap, narrow) = self.store.lock().unwrap().targets.get(&id).map(|t| (t.gap, t.narrow)).unwrap_or((0.0, 0.0));
        if gap > 0.015 && narrow < 0.05 {
            ui.add_space(10.0);
            let (gi, gon, icc, dev) = { let st = self.store.lock().unwrap(); let t = &st.targets[&id]; (t.gamut_icc.clone(), t.gamut_on, t.icc.clone(), self.mons[self.cur].device_id.clone()) };
            card(ui, |ui| {
                ui.label(RichText::new(tr("Автоподгонка охвата (Windows 11)", "Automatic gamut matching (Windows 11)")).font(sb(17.0)).color(INK));
                if gi.is_empty() { hint(ui, tr("Подгоните монитор заново — HUE рассчитает матрицу охвата автоматически.", "Match the monitor again — HUE will compute the gamut matrix automatically.")); }
                else {
                    hint(ui, tr("Матрица в профиле (тег MHC2) пересчитывает насыщенные цвета под эталон на всём экране — в браузере, фото и видео. Нужны Windows 11 и видеокарта NVIDIA GTX 10xx / AMD RX 400 / Intel 10-го поколения или новее.",
                        "A matrix in the profile (MHC2 tag) remaps saturated colours to the reference across the whole screen — browser, photos, video. Needs Windows 11 and an NVIDIA GTX 10xx / AMD RX 400 / Intel 10th gen GPU or newer."));
                    ui.horizontal(|ui| {
                        ui.label(mono(if gon { tr("● ВКЛЮЧЕНА", "● ON") } else { tr("○ ВЫКЛЮЧЕНА", "○ OFF") }).color(if gon { OK } else { MUTED }));
                        let lbl = if gon { tr("Выключить", "Turn off") } else { tr("Включить", "Turn on") };
                        if ui.button(lbl).clicked() {
                            let p = if gon { icc.clone() } else { gi.clone() };
                            #[cfg(windows)] let r = hue::win::install_icc(std::path::Path::new(&p), &dev).map_err(|e| e.to_string());
                            #[cfg(not(windows))] let r: Result<(), String> = { let _ = (&p, &dev); Ok(()) };
                            match r { Ok(()) => { { let mut st = self.store.lock().unwrap(); st.targets.get_mut(&id).unwrap().gamut_on = !gon; st.save(); } let c = self.cur; self.set_ramp(c, 0); }
                                Err(e) => self.sh.lock().unwrap().log(e) }
                        }
                    });
                }
            });
            ui.add_space(10.0);
            card(ui, |ui| {
                ui.label(RichText::new(tr("Охват этого монитора шире эталона", "This monitor’s gamut is wider than the reference")).font(sb(17.0)).color(WARN));
                hint(ui, &if hue::i18n::en() { format!("Its primaries differ by Δxy {gap:.3}. That is why blue looks violet and red looks orange: brightness curves change only lightness and white balance, not the hue of saturated colours.") }
                    else { format!("Основные цвета отличаются на Δxy {gap:.3}. Поэтому синий уходит в фиолетовый, а красный — в оранжевый: кривые яркости меняют только светлоту и баланс белого, но не оттенок насыщенных цветов.") });
                hint(ui, tr("1. Лучший вариант: включите в меню монитора режим sRGB (или «sRGB emulation») и подгоните его заново.\n2. Для Nuke / Resolve: возьмите 3D LUT ниже — он исправляет и оттенки.\n3. На весь экран Windows: загрузите этот 3D LUT в бесплатную программу dwm_lut (github.com/ledoge/dwm_lut).",
                    "1. Best: switch the monitor to its sRGB (or “sRGB emulation”) mode in its menu and match it again.\n2. For Nuke / Resolve: use the 3D LUT below — it fixes hues too.\n3. For the whole Windows desktop: load this 3D LUT into the free dwm_lut app (github.com/ledoge/dwm_lut)."));
            });
        }
        let mut changed = false;
        ui.add_space(10.0);
        card(ui, |ui| {
            ui.label(mono(tr("Кривые — действуют на весь экран сразу", "Curves — apply to the whole screen at once")));
            let mut st = self.store.lock().unwrap();
            let t = st.targets.get_mut(&id).unwrap();
            let m = &mut t.manual;
            changed |= ui.add(egui::Slider::new(&mut m.white, 0.5..=1.0).text(tr("Яркость белого", "White level"))).changed();
            changed |= ui.add(egui::Slider::new(&mut m.black, 0.0..=0.1).text(tr("Уровень чёрного (светлее →)", "Black level (lighter →)"))).changed();
            changed |= ui.add(egui::Slider::new(&mut m.gamma, 0.7..=1.4).text(tr("Контраст средних тонов (← светлее · темнее →)", "Midtone contrast (← lighter · darker →)"))).changed();
            ui.add_space(4.0);
            ui.label(mono(tr("Баланс в светах", "Highlights balance")));
            for (i, n) in ["R", "G", "B"].iter().enumerate() { changed |= ui.add(egui::Slider::new(&mut m.gain[i], 0.8..=1.0).text(*n)).changed(); }
            ui.label(mono(tr("Баланс в тенях", "Shadows balance")));
            for (i, n) in ["R", "G", "B"].iter().enumerate() { changed |= ui.add(egui::Slider::new(&mut m.lift[i], 0.0..=0.05).text(*n)).changed(); }
            ui.label(mono(tr("Белая точка", "White point")));
            changed |= ui.add(egui::Slider::new(&mut t.warm, -5.0..=5.0).text(tr("холоднее ← → теплее", "cooler ← → warmer"))).changed();
            changed |= ui.add(egui::Slider::new(&mut t.tint, -5.0..=5.0).text(tr("розовее ← → зеленее", "pinker ← → greener"))).changed();
            if pill(ui, tr("Сбросить кривые", "Reset curves")) { let h = (t.manual.hue, t.manual.sat); t.manual = Manual { hue: h.0, sat: h.1, ..Default::default() }; t.warm = 0.0; t.tint = 0.0; changed = true; }
        });
        if changed { self.visual_update(); self.store.lock().unwrap().save(); }
        ui.add_space(10.0);
        card(ui, |ui| {
            ui.label(mono(tr("Оттенки — только в 3D LUT (Nuke, Resolve, dwm_lut)", "Hues — 3D LUT only (Nuke, Resolve, dwm_lut)")));
            ui.checkbox(&mut self.lut_preview, RichText::new(tr("Предпросмотр LUT на подгоняемом мониторе", "Preview the LUT on the matched monitor")).size(15.0));
            let names: [(&str, &str); 6] = [
                (tr("Красный", "Red"), tr("розовее ← → оранжевее", "pinker ← → more orange")),
                (tr("Жёлтый", "Yellow"), tr("оранжевее ← → зеленее", "more orange ← → greener")),
                (tr("Зелёный", "Green"), tr("желтее ← → голубее", "yellower ← → more cyan")),
                (tr("Голубой", "Cyan"), tr("зеленее ← → синее", "greener ← → bluer")),
                (tr("Синий", "Blue"), tr("голубее ← → фиолетовее", "more cyan ← → more violet")),
                (tr("Пурпурный", "Magenta"), tr("фиолетовее ← → краснее", "more violet ← → redder")),
            ];
            let mut lut_changed = false;
            let mut st = self.store.lock().unwrap();
            let m = &mut st.targets.get_mut(&id).unwrap().manual;
            egui::Grid::new("hues").num_columns(3).spacing([16.0, 8.0]).show(ui, |ui| {
                ui.label(""); ui.label(mono(tr("оттенок, °", "hue, °"))); ui.label(mono(tr("насыщенность", "saturation"))); ui.end_row();
                for k in 0..6 {
                    ui.label(RichText::new(names[k].0).size(15.0)).on_hover_text(names[k].1);
                    lut_changed |= ui.add(egui::Slider::new(&mut m.hue[k], -30.0..=30.0).text(names[k].1)).changed();
                    lut_changed |= ui.add(egui::Slider::new(&mut m.sat[k], -0.5..=0.5).show_value(true)).changed();
                    ui.end_row();
                }
            });
            if pill(ui, tr("Сбросить оттенки", "Reset hues")) { m.hue = [0.0; 6]; m.sat = [0.0; 6]; lut_changed = true; }
            drop(st);
            if lut_changed { self.store.lock().unwrap().save(); }
            ui.add_space(6.0);
            if big(ui, tr("Сохранить 3D LUT", "Save 3D LUT")) { self.save_lut() }
            ui.label(RichText::new(tr("Файл .cube (33³) — в папке сессии этого монитора. В Nuke: Vectorfield / OCIOFileTransform на вьюере; в Resolve: Monitor LUT; на весь экран Windows: dwm_lut.", "A .cube (33³) file in this monitor’s session folder. Nuke: Vectorfield / OCIOFileTransform on the viewer; Resolve: Monitor LUT; whole Windows desktop: dwm_lut.")).size(13.0).color(MUTED));
        });
        ui.add_space(16.0);
        if big(ui, hue::i18n::tr("Далее  ›", "Next  ›")) { self.visual = false; self.step = 4 }
    }
}

// ================= MCP: агенты помогают калибровать =================
fn mcp_tools() -> serde_json::Value {
    let mon = serde_json::json!({"type": "integer", "description": "Monitor index from get_status"});
    let t = |n: &str, d: &str, props: serde_json::Value, req: &[&str]| serde_json::json!({"name": n, "description": d, "inputSchema": {"type": "object", "properties": props, "required": req}});
    serde_json::json!([
        t("get_status", "Monitors (index, which is the reference, match result ΔE, gamut gap, manual corrections, gamut matching on/off), sensor state, current job, progress, whether HUE waits for the user to press Start, last log lines.", serde_json::json!({}), &[]),
        t("get_measurements", "Measured data for a monitor: reference XYZ per patch, final XYZ of the matched monitor, verification rows (rgb, expected XYZ, measured XYZ, ΔE2000).", serde_json::json!({"monitor": mon}), &["monitor"]),
        t("start_reference", "Background job: (re)calibrate the sensor (if older than 30 days, implausible, or recalibrate_sensor=true) and measure the reference monitor. The user must hang the sensor on the reference monitor. Auto-brightness pauses during jobs.", serde_json::json!({"monitor": {"type": "integer", "description": "Reference monitor index (optional)"}, "recalibrate_sensor": {"type": "boolean", "description": "Force a new sensor correction against the reference"}}), &[]),
        t("start_match", "Background job: match a monitor to the reference, then verify it. For a wider-gamut monitor HUE also builds a Windows 11 MHC2 gamut matrix automatically.", serde_json::json!({"monitor": mon, "precise": {"type": "boolean", "description": "Slower, more patches and passes"}}), &["monitor"]),
        t("verify", "Background job: measure the verification set on a matched monitor and grade it.", serde_json::json!({"monitor": mon}), &["monitor"]),
        t("measure_color", "Show one colour on a monitor and measure it with the sensor (the sensor must already hang on that monitor). Returns XYZ, xyY, the colour expected from the reference and ΔE2000. Poll get_status: result appears in last_measurement.", serde_json::json!({"monitor": mon, "rgb": {"type": "array", "items": {"type": "integer", "minimum": 0, "maximum": 255}, "minItems": 3, "maxItems": 3}}), &["monitor", "rgb"]),
        t("press_start", "Press Start: continue a job that waits for the user to place the sensor. Only call after the user confirmed the sensor is in place.", serde_json::json!({}), &[]),
        t("pause", "Pause or resume the running job.", serde_json::json!({"paused": {"type": "boolean"}}), &["paused"]),
        t("stop", "Stop the running job.", serde_json::json!({}), &[]),
        t("set_manual", "Change manual corrections of a matched monitor and apply them at once (whole screen). Only given fields change. gain[3] 0.8–1 highlights balance R,G,B; lift[3] 0–0.05 shadows; gamma 0.7–1.4 midtones (>1 darker); black 0–0.1; white 0.5–1; warm/tint −5…5 white point (cooler/warmer, magenta/green); hue[6] degrees −30…30 and sat[6] −0.5…0.5 (0 = unchanged, +0.2 = 20% more saturated) for red, yellow, green, cyan, blue, magenta (used in the 3D LUT).", serde_json::json!({"monitor": mon, "gain": {"type": "array", "items": {"type": "number"}}, "lift": {"type": "array", "items": {"type": "number"}}, "gamma": {"type": "number"}, "black": {"type": "number"}, "white": {"type": "number"}, "warm": {"type": "number"}, "tint": {"type": "number"}, "hue": {"type": "array", "items": {"type": "number"}}, "sat": {"type": "array", "items": {"type": "number"}}}), &["monitor"]),
        t("set_correction", "Turn a monitor's calibration curves on, off (to compare) or restore the curves that were there before HUE.", serde_json::json!({"monitor": mon, "mode": {"type": "string", "enum": ["on", "off", "restore"]}}), &["monitor", "mode"]),
        t("set_gamut_matching", "Turn Windows 11 hardware gamut matching (MHC2 profile) on or off for a wider-gamut monitor.", serde_json::json!({"monitor": mon, "on": {"type": "boolean"}}), &["monitor", "on"]),
        t("match_backlight", "Background job: find the backlight (DDC) at which this monitor's white is as bright as the reference's, measuring with the sensor. The user must hang the sensor on the monitor; then press_start.", serde_json::json!({"monitor": mon}), &["monitor"]),
        t("hw_balance", "Background job (run before start_match): set the monitor's own R/G/B gains and backlight over DDC/CI so its white, without any curves, matches the reference. Checks that the monitor obeys DDC (e.g. sRGB mode often locks it). The user must place the sensor; then press_start.", serde_json::json!({"monitor": mon}), &["monitor"]),
        t("set_backlight_trim", "Per-monitor backlight trim for auto-brightness, percent of brightness (−50…+100). Positive = brighter.", serde_json::json!({"monitor": mon, "percent": {"type": "number"}}), &["monitor", "percent"]),
        t("set_backlight", "Set monitor backlight brightness via DDC/CI, 0–100.", serde_json::json!({"monitor": mon, "value": {"type": "integer", "minimum": 0, "maximum": 100}}), &["monitor", "value"]),
    ])
}

impl App {
    fn start_mcp(&mut self, ctx: &egui::Context) {
        let (st, sh, env, bs, q, ui) = (self.store.clone(), self.sh.clone(), self.env.clone(), self.bs.clone(), self.mcpq.clone(), ctx.clone());
        let h: hue::mcp::Handler = Arc::new(move |name, a| { let (mons, rig) = env.lock().unwrap().clone(); mcp_call(name, a, &st, &sh, &bs, &mons, &rig, &q, &ui) });
        match hue::mcp::Server::start(hue::mcp::PORT, mcp_tools(), h) {
            Ok(s) => self.mcp = Some(s),
            Err(e) => self.sh.lock().unwrap().log(if hue::i18n::en() { format!("MCP server did not start: {e}") } else { format!("MCP-сервер не запустился: {e}") }),
        }
    }
    /// Команды агентов, которым нужен поток UI (запуск заданий, кривые).
    fn mcp_pump(&mut self, ctx: &egui::Context) {
        let cmds: Vec<_> = std::mem::take(&mut *self.mcpq.lock().unwrap());
        if self.mons.is_empty() { return }
        for (c, a) in cmds {
            let i = a["monitor"].as_u64().unwrap_or(0) as usize;
            if i >= self.mons.len() { continue }
            match c.as_str() {
                "start_reference" => { if a["monitor"].is_u64() { self.refi = i; self.targets = (0..self.mons.len()).map(|k| k != i).collect() } self.step = 1; self.start_reference_x(ctx, a["recalibrate_sensor"].as_bool().unwrap_or(false)) }
                "start_match" => { self.cur = i; self.step = 2; if let Some(p) = a["precise"].as_bool() { self.store.lock().unwrap().precise_match = p } self.start_match(ctx, i) }
                "verify" => { let tm = self.mons[i].clone(); self.job(ctx, tr("Проверка", "Check"), move |c, st| do_verify(c, st, i, &tm)) }
                "measure_color" => {
                    let rgb = [0, 1, 2].map(|k| a["rgb"][k].as_u64().unwrap_or(0).min(255) as u8);
                    let tid = self.mons[i].id.clone();
                    self.job(ctx, tr("Измерение для агента", "Measurement for the agent"), move |c, st| {
                        c.armed = true;
                        let corr = st.lock().unwrap().corr();
                        let m = c.run(i, &[rgb], &corr, "MCP")?;
                        let x = m.last().map(|m| m.xyz).unwrap_or_default();
                        let s = st.lock().unwrap();
                        let sc = s.targets.get(&tid).map(|t| t.scale).filter(|v| *v > 0.0).unwrap_or(1.0);
                        let rw = s.reference.iter().find(|m| m.rgb == [255; 3]).map(|m| m.xyz.map(|v| v * sc));
                        let exp = s.reference.iter().find(|r| r.rgb == rgb).map(|r| r.xyz)
                            .or_else(|| Model::build(&s.reference, &|_, v| v).map(|r| r.forward(rgb.map(|v| v as f64 / 255.0)))).map(|e| e.map(|v| v * sc));
                        let de = match (exp, rw) { (Some(e), Some(w)) => Some(de_xyz(e, x, w)), _ => None };
                        let xy = xyz_to_xy(x);
                        c.sh.lock().unwrap().mres = serde_json::json!({"monitor": i, "rgb": rgb, "xyz": x, "xyY": [xy[0], xy[1], x[1]], "expected_xyz": exp, "de2000": de, "time": now()});
                        Ok(format!("RGB {rgb:?} → Y {:.1}{}", x[1], de.map(|d| format!(", ΔE {d:.2}")).unwrap_or_default()))
                    });
                }
                "match_backlight" => self.start_backlight_match(ctx, i),
                "hw_balance" => { self.cur = i; self.start_hw_balance(ctx, i) }
                "apply_manual" => {
                    let c0 = self.cur; self.cur = i; self.visual_update(); self.cur = c0;
                    // агент сразу будет мерить — профиль записываем и назначаем немедленно, без задержки
                    let id = self.mons[i].id.clone(); self.persist_at.remove(&id); self.persist_target(&id);
                    self.set_ramp(i, 0);
                }
                "set_correction" => self.set_ramp(i, match a["mode"].as_str() { Some("off") => 1, Some("restore") => 2, _ => 0 }),
                _ => {}
            }
        }
    }
}

fn mcp_idx(mons: &[Mon], a: &serde_json::Value) -> Result<usize, String> {
    let i = a["monitor"].as_u64().ok_or("monitor: index from get_status is required")? as usize;
    if i < mons.len() { Ok(i) } else { Err(format!("monitor {i} does not exist (0…{})", mons.len().saturating_sub(1))) }
}

#[allow(clippy::too_many_arguments)]
fn mcp_call(name: &str, a: &serde_json::Value, st: &Arc<Mutex<Store>>, sh: &Arc<Mutex<Sh>>, bs: &Arc<Mutex<BState>>, mons: &[Mon], rig: &Option<Arc<Mutex<Rig>>>, q: &Arc<Mutex<Vec<(String, serde_json::Value)>>>, ui: &egui::Context) -> Result<serde_json::Value, String> {
    use serde_json::json;
    let queue = |c: &str| { q.lock().unwrap().push((c.into(), a.clone())); ui.request_repaint(); };
    let need_idle = || if sh.lock().unwrap().busy { Err("HUE is busy with another job: wait (poll get_status) or call stop".to_string()) } else { Ok(()) };
    let show = || { #[cfg(windows)] tray::show(true); };
    match name {
        "get_status" => {
            let bl = { let b = bs.lock().unwrap(); (b.ema, b.target) }; // bs не держим вместе со store
            let s = st.lock().unwrap(); let h = sh.lock().unwrap();
            let ms: Vec<_> = mons.iter().enumerate().map(|(i, m)| { let t = s.targets.get(&m.id); json!({
                "index": i, "title": m.title, "id": m.id, "is_reference": m.id == s.ref_id, "matched": t.is_some(),
                "result": t.and_then(|t| t.verdict.as_ref()).map(|v| json!({"grade": v.grade(), "mean_de": v.mean, "p95_de": v.p95, "max_de": v.max, "gray_de": v.gray_mean, "white_de": v.white_de})),
                "gamut_gap_dxy": t.map(|t| t.gap), "gamut_matching_on": t.map(|t| t.gamut_on), "gamut_matching_available": t.map(|t| !t.gamut_icc.is_empty()),
                "manual": t.map(|t| json!({"gain": t.manual.gain, "lift": t.manual.lift, "gamma": t.manual.gamma, "black": t.manual.black, "white": t.manual.white, "hue": t.manual.hue, "sat": t.manual.sat, "warm": t.warm, "tint": t.tint})),
                "backlight": s.bright.mons.get(&m.id).map(|b| json!({"ddc": b.last, "trim_percent": b.trim, "max_nits": hue::bright::max_nits(&b.table)})),
                "profile": t.map(|t| if t.gamut_on { t.gamut_icc.clone() } else { t.icc.clone() }) }) }).collect();
            let n = h.log.len();
            Ok(json!({"monitors": ms, "reference_measured": !s.reference.is_empty(),
                "sensor_correction": s.sensor.as_ref().map(|c| json!({"age_days": days(c.date), "de_before": c.de_before, "de_after": c.de_after, "grey_gamma": c.gamma, "mode": c.mode, "plausible": c.de_after <= 4.0 && (1.6..=2.9).contains(&c.gamma)})),
                "busy": h.busy, "waiting_for_start": h.wait_go, "paused": h.paused, "status": h.status, "progress": h.progress,
                "ambient_lux": bl.0, "brightness_target_nits": bl.1, "last_measurement": h.mres, "log": h.log[n.saturating_sub(15)..]}))
        }
        "get_measurements" => {
            let i = mcp_idx(mons, a)?; let s = st.lock().unwrap();
            let t = s.targets.get(&mons[i].id);
            let rows = |v: &[Meas]| v.iter().map(|m| json!({"rgb": m.rgb, "xyz": m.xyz})).collect::<Vec<_>>();
            Ok(json!({"reference": rows(&s.reference), "final": t.map(|t| rows(&t.final_meas)), "scale": t.map(|t| t.scale),
                "verify": t.and_then(|t| t.verdict.as_ref()).map(|v| v.rows.iter().map(|r| json!({"rgb": r.0, "expected": r.1, "measured": r.2, "de2000": r.3})).collect::<Vec<_>>())}))
        }
        "hw_balance" => { need_idle()?; mcp_idx(mons, a)?; if st.lock().unwrap().reference.is_empty() { return Err("no reference yet: call start_reference first".into()) } show(); queue(name); Ok(json!({"started": true, "note": "ask the user to place the sensor on this monitor (User colour mode, DDC/CI on), then press_start; poll get_status. Afterwards run start_match."})) }
        "match_backlight" => { need_idle()?; mcp_idx(mons, a)?; if st.lock().unwrap().reference.is_empty() { return Err("no reference yet: call start_reference first".into()) } show(); queue(name); Ok(json!({"started": true, "note": "ask the user to place the sensor on this monitor, then press_start; poll get_status"})) }
        "set_backlight_trim" => {
            let i = mcp_idx(mons, a)?; let p = a["percent"].as_f64().ok_or("percent required")?.clamp(-50.0, 100.0);
            { let mut s = st.lock().unwrap(); s.bright.mons.entry(mons[i].id.clone()).or_default().trim = p; s.save(); }
            bs.lock().unwrap().kick = true;
            Ok(json!({"ok": true, "trim_percent": p, "note": "applied by auto-brightness right away (if it is on)"}))
        }
        "start_reference" | "verify" | "start_match" | "measure_color" => {
            need_idle()?;
            if name != "start_reference" || !a["monitor"].is_null() { mcp_idx(mons, a)?; }
            if name == "verify" && !st.lock().unwrap().targets.contains_key(&mons[mcp_idx(mons, a)?].id) { return Err("monitor is not matched yet: call start_match".into()) }
            if name != "start_reference" && st.lock().unwrap().reference.is_empty() { return Err("no reference yet: call start_reference first".into()) }
            show(); queue(name);
            Ok(json!({"started": true, "note": if name == "measure_color" { "poll get_status → last_measurement" } else { "poll get_status; if waiting_for_start=true ask the user to place the sensor, then call press_start" }}))
        }
        "press_start" => { let mut h = sh.lock().unwrap(); if !h.wait_go { return Err("HUE is not waiting for Start".into()) } h.go = true; Ok(json!({"ok": true})) }
        "pause" => { sh.lock().unwrap().paused = a["paused"].as_bool().unwrap_or(true); Ok(json!({"ok": true})) }
        "stop" => { sh.lock().unwrap().stop = true; Ok(json!({"ok": true})) }
        "set_manual" => {
            let i = mcp_idx(mons, a)?;
            {
                let mut s = st.lock().unwrap();
                let t = s.targets.get_mut(&mons[i].id).ok_or("monitor is not matched yet")?;
                let f = |k: &str, lo: f64, hi: f64| a[k].as_f64().map(|v| v.clamp(lo, hi));
                let arr = |k: &str, n: usize, lo: f64, hi: f64| a[k].as_array().filter(|v| v.len() == n).map(|v| v.iter().map(|x| x.as_f64().unwrap_or(0.0).clamp(lo, hi)).collect::<Vec<_>>());
                let m = &mut t.manual;
                if let Some(v) = arr("gain", 3, 0.8, 1.0) { m.gain = [v[0], v[1], v[2]] }
                if let Some(v) = arr("lift", 3, 0.0, 0.05) { m.lift = [v[0], v[1], v[2]] }
                if let Some(v) = arr("hue", 6, -30.0, 30.0) { m.hue.copy_from_slice(&v) }
                if let Some(v) = arr("sat", 6, -0.5, 0.5) { m.sat.copy_from_slice(&v) }
                if let Some(v) = f("gamma", 0.7, 1.4) { m.gamma = v }
                if let Some(v) = f("black", 0.0, 0.1) { m.black = v }
                if let Some(v) = f("white", 0.5, 1.0) { m.white = v }
                if let Some(v) = f("warm", -5.0, 5.0) { t.warm = v }
                if let Some(v) = f("tint", -5.0, 5.0) { t.tint = v }
            }
            queue("apply_manual");
            Ok(json!({"applied": true, "note": "curves applied to the whole screen; hue/sat go to the 3D LUT. Use measure_color or verify to check."}))
        }
        "set_correction" => { mcp_idx(mons, a)?; queue("set_correction"); Ok(json!({"ok": true})) }
        "set_gamut_matching" => {
            let i = mcp_idx(mons, a)?; let on = a["on"].as_bool().unwrap_or(true);
            let mut s = st.lock().unwrap();
            let t = s.targets.get_mut(&mons[i].id).ok_or("monitor is not matched yet")?;
            if on && t.gamut_icc.is_empty() { return Err("no gamut matrix for this monitor (its gamut is not wider than the reference, or it was matched by an older HUE): run start_match".into()) }
            let p = if on { t.gamut_icc.clone() } else { t.icc.clone() };
            #[cfg(windows)] hue::win::install_icc(std::path::Path::new(&p), &mons[i].device_id).map_err(|e| e.to_string())?;
            let _ = &p;
            t.gamut_on = on; s.save(); drop(s);
            q.lock().unwrap().push(("set_correction".into(), json!({"monitor": i, "mode": "on"}))); ui.request_repaint();
            Ok(json!({"ok": true, "profile": p}))
        }
        "set_backlight" => {
            let i = mcp_idx(mons, a)?; let v = a["value"].as_u64().ok_or("value 0–100 required")?.min(100) as u32;
            set_backlight(rig, i, &mons[i].dev, v).map_err(|e| e.to_string())?;
            Ok(json!({"ok": true, "value": v}))
        }
        _ => Err(format!("unknown tool {name}")),
    }
}

impl App {
    fn mcp_panel(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        hint(ui, tr("Подключите Claude, Cursor или другого ИИ-агента: он увидит мониторы и результаты, сможет запускать измерения и подгонку и подкручивать поправки. Перед каждым замером он попросит вас повесить датчик.",
            "Connect Claude, Cursor or another AI agent: it will see the monitors and results, run measurements and matching, and tune corrections. Before each measurement it will ask you to place the sensor."));
        ui.add_space(8.0);
        let on = self.mcp.is_some();
        ui.horizontal(|ui| {
            ui.label(mono(if on { tr("● Сервер работает", "● Server running") } else { tr("○ Сервер выключен", "○ Server off") }).color(if on { OK } else { MUTED }));
            if !on && ui.button(tr("Включить", "Turn on")).clicked() { self.store.lock().unwrap().mcp = true; self.store.lock().unwrap().save(); self.start_mcp(ctx); }
            if on { hint(ui, tr("(выключится после перезапуска, если снять галочку)", "(turns off after restart if unticked)")); }
        });
        let mut keep = self.store.lock().unwrap().mcp;
        if ui.checkbox(&mut keep, tr("Запускать MCP-сервер вместе с HUE", "Start the MCP server with HUE")).changed() { let mut s = self.store.lock().unwrap(); s.mcp = keep; s.save(); }
        ui.add_space(10.0);
        let exe = std::env::current_exe().map(|p| p.to_string_lossy().replace('\\', "\\\\")).unwrap_or_else(|_| "hue.exe".into());
        let port = self.mcp.as_ref().map(|s| s.port).unwrap_or(hue::mcp::PORT);
        let cfg = format!("{{\n  \"mcpServers\": {{\n    \"hue\": {{\n      \"command\": \"{exe}\",\n      \"args\": [\"--mcp\"]\n    }}\n  }}\n}}");
        let url = format!("http://127.0.0.1:{port}/mcp");
        card(ui, |ui| {
            ui.label(mono(tr("1. Claude Desktop / Cursor — добавьте в конфиг MCP", "1. Claude Desktop / Cursor — add to the MCP config")));
            ui.add(egui::TextEdit::multiline(&mut cfg.as_str()).font(egui::TextStyle::Monospace).desired_rows(7).desired_width(f32::INFINITY));
            if ui.button(tr("Скопировать конфиг", "Copy config")).clicked() { ctx.copy_text(cfg.clone()) }
        });
        ui.add_space(8.0);
        card(ui, |ui| {
            ui.label(mono(tr("2. Claude Code и клиенты с HTTP", "2. Claude Code and HTTP clients")));
            let cmd = format!("claude mcp add --transport http hue {url}");
            ui.add(egui::TextEdit::singleline(&mut cmd.as_str()).font(egui::TextStyle::Monospace).desired_width(f32::INFINITY));
            ui.horizontal(|ui| {
                if ui.button(tr("Скопировать команду", "Copy command")).clicked() { ctx.copy_text(cmd.clone()) }
                if ui.button(tr("Скопировать адрес", "Copy URL")).clicked() { ctx.copy_text(url.clone()) }
            });
        });
        ui.add_space(8.0);
        hint(ui, tr("Безопасность: сервер слушает только этот компьютер (127.0.0.1), из сети и с сайтов он недоступен. Датчик агент только читает.",
            "Security: the server listens on this computer only (127.0.0.1); it is not reachable from the network or from websites. The agent only reads the sensor."));
    }
}

/// Кривые для видеокарты: при подгонке охвата они уже внутри профиля MHC2 — тогда нейтральные.
fn live_ramp(t: &Target) -> Vcgt { if t.gamut_on && t.gamut_m.is_some() { vcgt_identity() } else { vec2v(&t.vcgt) } }

// ================= Профили: что применено к каждому монитору, загрузчик кривых, ограничение Windows =================
impl App {
    fn profiles_screen(&mut self, ui: &mut egui::Ui) {
        head(ui, tr("Профили мониторов", "Monitor profiles"), self.step);
        hint(ui, tr("Что сейчас применено к каждому монитору. Включайте, выключайте для сравнения и возвращайте как было — без перекалибровки.", "What is applied to each monitor right now. Turn it on, off to compare, or restore the original — without recalibrating."));
        ui.add_space(10.0);
        let targets = self.store.lock().unwrap().targets.clone();
        let synth = self.store.lock().unwrap().synth_ref;
        for i in 0..self.mons.len() {
            let m = self.mons[i].clone();
            card(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(format!("{}. {}", i + 1, m.title)).font(sb(17.0)).color(INK));
                    if i == self.refi && !synth { ui.label(RichText::new(tr("эталон", "reference").to_uppercase()).monospace().size(12.0).color(Color32::WHITE).background_color(ACC)); }
                });
                match targets.get(&m.id) {
                    None => { hint(ui, if i == self.refi && !synth { tr("Эталон не трогаем: его цвета — образец для остальных.", "The reference is left untouched: its colours are the target for the others.") } else { tr("Не подогнан.", "Not matched.") }); }
                    Some(t) => {
                        let prof = if t.gamut_on { &t.gamut_icc } else { &t.icc };
                        let name = std::path::Path::new(prof).file_name().map(|x| x.to_string_lossy().to_string()).unwrap_or_default();
                        ui.label(mono(&format!("{}  ·  {}", name, fmt_date(t.date))));
                        ui.horizontal(|ui| {
                            ui.label(mono(if t.enabled { tr("● коррекция включена", "● correction on") } else { tr("○ коррекция выключена", "○ correction off") }).color(if t.enabled { OK } else { MUTED }));
                            if t.gamut_on { ui.label(mono(tr("· матрица охвата MHC2", "· MHC2 gamut matrix"))); }
                            if let Some(v) = &t.verdict { ui.label(RichText::new(format!("· {} · ΔE {:.1}", v.grade(), v.mean)).color(grade_color(v.grade()))); }
                        });
                        ui.horizontal(|ui| {
                            if ui.button(tr("Включить", "Turn on")).clicked() { self.set_ramp(i, 0) }
                            if ui.button(tr("Выключить (сравнить)", "Turn off (compare)")).clicked() { self.set_ramp(i, 1) }
                            if ui.button(tr("Вернуть как было до HUE", "Restore as before HUE")).clicked() { self.set_ramp(i, 2) }
                            if ui.button(tr("Назначить профиль заново", "Re-assign profile")).clicked() {
                                #[cfg(windows)] { let r = hue::win::install_icc(std::path::Path::new(prof), &m.device_id); self.sh.lock().unwrap().log(match r { Ok(()) => tr("Профиль назначен", "Profile assigned").to_string(), Err(e) => e.to_string() }); }
                                self.set_ramp(i, 0);
                            }
                            if ui.button(tr("Открыть папку", "Open folder")).clicked() { let _ = std::process::Command::new(if cfg!(windows) { "explorer" } else { "xdg-open" }).arg(if cfg!(windows) { format!("/select,{prof}") } else { std::path::Path::new(prof).parent().map(|p| p.to_string_lossy().to_string()).unwrap_or_default() }).spawn(); }
                        });
                    }
                }
            });
            ui.add_space(8.0);
        }
        ui.add_space(6.0);
        card(ui, |ui| {
            ui.label(RichText::new(tr("Загрузчик кривых", "Curve loader")).font(sb(17.0)).color(INK));
            let mut on = self.store.lock().unwrap().loader;
            if ui.checkbox(&mut on, tr("Следить, чтобы коррекция не слетала (после сна, смены разрешения, игр, обновления драйвера)", "Keep the correction applied (after sleep, resolution changes, games, driver updates)")).changed() { let mut s = self.store.lock().unwrap(); s.loader = on; s.save(); }
            let (n, last) = *self.loader_fixes.lock().unwrap();
            hint(ui, &if n == 0 { tr("Пока сбоев не было. Работает, пока HUE запущен (в том числе в трее).", "No resets so far. Works while HUE is running (tray included).").to_string() }
                else if hue::i18n::en() { format!("Restored {n} times, last {} s ago.", last.map(|t| t.elapsed().as_secs()).unwrap_or(0)) } else { format!("Восстанавливал {n} раз, последний — {} с назад.", last.map(|t| t.elapsed().as_secs()).unwrap_or(0)) });
            hint(ui, tr("Чтобы коррекция была с самого включения ПК, в «☀ Яркость» включите «Запускать вместе с Windows».", "To have the correction from power-on, enable “Start with Windows” on “☀ Brightness”."));
        });
        ui.add_space(8.0);
        card(ui, |ui| {
            ui.label(RichText::new(tr("Ограничение Windows на коррекцию", "Windows limit on correction")).font(sb(17.0)).color(INK));
            hint(ui, tr("Windows по умолчанию не пропускает сильную коррекцию кривыми (например, если белый монитора сильно отличается от эталона). Лучше сначала сделать «Баланс белого (DDC)» на шаге «Подгонка» — тогда коррекция слабая. Если не помогло, снимите ограничение.", "By default Windows refuses strong curve corrections (e.g. when the monitor's white is far from the reference). Prefer “White balance (DDC)” on the “Match” step first — then the correction is small. If that is not enough, lift the limit."));
            #[cfg(windows)] {
                let v = hue::win::gamma_range();
                ui.horizontal(|ui| {
                    ui.label(mono(&match v { Some(256) => tr("● ограничение снято", "● limit lifted").to_string(), Some(x) => format!("GdiIcmGammaRange = {x}"), None => tr("○ стандартное ограничение Windows", "○ default Windows limit").to_string() }).color(if v == Some(256) { OK } else { MUTED }));
                    if v != Some(256) && ui.button(tr("Снять ограничение (спросит права администратора)", "Lift the limit (asks for administrator rights)")).clicked() {
                        let r = hue::win::unlock_gamma_range();
                        self.sh.lock().unwrap().log(match r { Ok(()) => tr("Ограничение снято. Если кривые всё ещё отклоняются — перезагрузите компьютер.", "Limit lifted. If curves are still rejected, restart the computer.").to_string(), Err(e) => e.to_string() });
                    }
                });
            }
            #[cfg(not(windows))] hint(ui, tr("(только в Windows)", "(Windows only)"));
        });
    }
}
/// Дата профиля для подписи.
fn fmt_date(t: u64) -> String { let d = days(t); if d < 1.0 { tr("сегодня", "today").into() } else if hue::i18n::en() { format!("{d:.0} days ago") } else { format!("{d:.0} дн. назад") } }
