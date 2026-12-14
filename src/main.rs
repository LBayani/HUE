#![cfg_attr(windows, windows_subsystem = "windows")]
//! HUE — сведение цвета мониторов по эталону ASUS ProArt. GUI + мастер.
use anyhow::{anyhow, Result};
use eframe::egui::{self, Color32, RichText, ViewportBuilder, ViewportId};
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
    (0..2).map(|i| Mon { title: format!("Виртуальный монитор {}", i + 1), id: format!("VIRT{i}"), dev: format!("VIRT{i}"), rect: [i * 1920, 0, i * 1920 + 1920, 1080], px_mm: 3.6, device_id: String::new() }).collect()
}

fn now() -> u64 { SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs() }
fn days(t: u64) -> f64 { (now().saturating_sub(t)) as f64 / 86400.0 }
fn v2vec(v: &Vcgt) -> Vec<Vec<u16>> { v.iter().map(|c| c.to_vec()).collect() }
fn vec2v(v: &[Vec<u16>]) -> Vcgt { let mut o = vcgt_identity(); for c in 0..3 { if let Some(x) = v.get(c) { for i in 0..256.min(x.len()) { o[c][i] = x[i] } } } o }
fn data_dir() -> PathBuf {
    let d = std::env::current_exe().ok().and_then(|p| p.parent().map(|p| p.to_path_buf())).unwrap_or_default().join("data");
    let _ = std::fs::create_dir_all(&d); d
}

#[derive(Serialize, Deserialize, Clone, Default)]
struct SensorCorr { #[serde(default)] per_patch: Vec<([u8; 3], f64, f64, f64)>, m: M3, date: u64, ref_id: String, de_before: f64, de_after: f64, gamma: f64, mode: String }
#[derive(Serialize, Deserialize, Clone, Default)]
struct Target { vcgt: Vec<Vec<u16>>, backup: Vec<Vec<u16>>, scale: f64, ramp_meas: Vec<Meas>, ramp_vcgt: Vec<Vec<u16>>, warm: f64, tint: f64, verdict: Option<Verdict>, icc: String, date: u64 }
#[derive(Serialize, Deserialize, Clone)]
struct Store { #[serde(default)] synth_ref: bool, #[serde(default)] synth_nits: f64, #[serde(default)] winpos: HashMap<String, [f32; 2]>, #[serde(default)] bright: Bright, #[serde(default)] precise: bool, #[serde(default)] win: HashMap<String, [f32; 2]>, sensor: Option<SensorCorr>, reference: Vec<Meas>, ref_id: String, ref_date: u64, passport: String, targets: HashMap<String, Target>, patch_mm: f64, delay_ms: u64, primaries: String, iters: usize }
impl Default for Store {
    fn default() -> Self { Store { synth_ref: false, synth_nits: 120.0, winpos: HashMap::new(), bright: Bright::default(), precise: false, win: HashMap::new(), sensor: None, reference: vec![], ref_id: String::new(), ref_date: 0, targets: HashMap::new(), patch_mm: 140.0, delay_ms: 150, primaries: "sRGB".into(), iters: 3,
        passport: "PA279CRV: Preset sRGB, яркость 50, контраст 80, 6500K, Gamma 2.2, вход Full, Gain не трогать".into() } }
}
impl Store {
    fn path() -> PathBuf { data_dir().join("hue.json") }
    fn load() -> Store { let mut s: Store = std::fs::read_to_string(Self::path()).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default(); if s.patch_mm < 120.0 { s.patch_mm = 140.0 } if s.delay_ms >= 500 { s.delay_ms = 150 }
        if s.bright.key_up == "Ctrl+Shift+F2" { s.bright.key_up = "F14".into() }
        if s.bright.key_down == "Ctrl+Shift+F1" { s.bright.key_down = "F13".into() } s }
    fn save(&self) { let _ = std::fs::write(Self::path(), serde_json::to_string_pretty(self).unwrap()); }
    fn corr(&self) -> M3 { self.sensor.as_ref().map(|s| s.m).unwrap_or([[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]]) }
    fn prim(&self) -> [[f64; 2]; 3] { if self.primaries == "P3" { P3 } else { SRGB } }
}

/// Общее состояние UI ↔ рабочий поток.
#[derive(Default)]
struct Sh { drawn: Option<(usize, [u8; 3])>, seen: Option<([u8; 3], V3, Option<V3>, f64)>, wait_go: bool, go: bool, paused: bool, rows: Vec<([u8; 3], f64, V3)>, patches: Vec<(usize, [u8; 3])>, status: String, progress: f32, log: Vec<String>, busy: bool, stop: bool, live: Option<V3>, lux: Option<f64> }
impl Sh { fn log(&mut self, s: impl Into<String>) { let s = s.into(); self.status = s.clone(); self.log.push(s); } }

/// Управление кривыми видеокарты (реальные или виртуальные).
#[derive(Clone)]
struct Ramps { rig: Option<Arc<Mutex<Rig>>>, devs: Vec<String> }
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

struct Ctx { web: Option<Arc<Mutex<hue::web::WebState>>>, total: usize, done: usize, armed: bool, sh: Arc<Mutex<Sh>>, sensor: Box<dyn Sensor>, ramps: Ramps, rig: Option<Arc<Mutex<Rig>>>, ui: egui::Context, delay: u64 }
impl Ctx {
    fn show(&self, items: Vec<(usize, [u8; 3])>) {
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
        }
        std::thread::sleep(Duration::from_millis(self.delay));
    }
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
            { let mut s = self.sh.lock().unwrap(); s.wait_go = true; s.status = "Повесьте датчик на серый квадрат и нажмите «Пуск»".into(); }
            self.ui.request_repaint();
            while !self.sh.lock().unwrap().go { if self.stopped() { return Err(anyhow!("Остановлено пользователем")) } std::thread::sleep(Duration::from_millis(50)) }
            self.sh.lock().unwrap().wait_go = false;
            self.armed = true;
        }
        while self.sh.lock().unwrap().paused { if self.stopped() { break } std::thread::sleep(Duration::from_millis(50)) }
        if self.stopped() { return Err(anyhow!("Остановлено пользователем")) }
        Ok(())
    }
    fn run(&mut self, mon: usize, set: &[[u8; 3]], corr: &M3, what: &str) -> Result<Vec<Meas>> { self.run_x(mon, set, corr, what, &|_, _| None) }
    /// expect(rgb, уже измеренное) — ожидаемые XYZ для показа отклонения.
    fn run_x(&mut self, mon: usize, set: &[[u8; 3]], corr: &M3, what: &str, expect: &dyn Fn([u8; 3], &[Meas]) -> Option<V3>) -> Result<Vec<Meas>> {
        let mut out: Vec<Meas> = vec![];
        let mut yw = f64::MAX;
        for (k, &rgb) in set.iter().enumerate() {
            self.gate(mon)?;
            self.show(vec![(mon, rgb)]);
            self.wait_drawn(mon, rgb);
            let raw = self.read(1)?;
            let raw = if raw[1] < 0.05 * yw.min(1e9) { self.read(3)? } else { raw }; // тёмные патчи — 3 повтора
            if rgb == [255; 3] { yw = raw[1] }
            let xyz = mul(corr, raw);
            let dev = expect(rgb, &out).map(|e| {
                let wp = expect([255; 3], &out).unwrap_or(e);
                (de_xyz(e, xyz, wp), [0, 1, 2].map(|i| if e[i].abs() > 1e-6 { (xyz[i] / e[i] - 1.0) * 100.0 } else { 0.0 }))
            });
            let wy = expect([255; 3], &out).map(|w| w[1]).or(out.iter().find(|m| m.rgb == [255; 3]).map(|m| m.xyz[1])).unwrap_or(xyz[1].max(1e-6));
            { let mut s = self.sh.lock().unwrap(); s.seen = Some((rgb, xyz, dev.map(|_| expect(rgb, &out).unwrap()), wy)); s.progress = if self.total > 0 { ((self.done + k + 1) as f32 / self.total as f32).min(1.0) } else { (k + 1) as f32 / set.len() as f32 };
              s.status = match dev { Some((d, p)) => format!("{what}: {}/{} RGB {:?} → ΔE {:.2} · X {:+.1}% Y {:+.1}% Z {:+.1}%", k + 1, set.len(), rgb, d, p[0], p[1], p[2]),
                  None => format!("{what}: {}/{} RGB {:?} → Y {:.2}", k + 1, set.len(), rgb, xyz[1]) };
              if let Some((d, p)) = dev { s.rows.push((rgb, d, p)) } }
            out.push(Meas { rgb, raw, xyz });
        }
        // контроль дрейфа/сдвига датчика по белому
        if let Some(w0) = out.iter().find(|m| m.rgb == [255; 3]).map(|m| m.raw[1]) {
            self.show(vec![(mon, [255; 3])]);
            std::thread::sleep(Duration::from_millis(self.delay));
            let w1 = self.read(1)?[1];
            if (w1 - w0).abs() / w0 > 0.02 { return Err(anyhow!("Белый изменился на {:.1}% — датчик сдвинулся или монитор не прогрелся", (w1 - w0) / w0 * 100.0)) }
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
    let m = c.run_x(ri, &patchset("sensorcal"), &I3, "Проверяю датчик",
        &|rgb, done| done.iter().find(|x| x.rgb == [255; 3]).map(|w| truth_xyz(rgb, prim, 2.16, w.raw[1])))?;
    let f = sensor_calibration(&m, prim).ok_or(anyhow!("не хватает патчей"))?;
    let mut s = st.lock().unwrap();
    s.sensor = Some(SensorCorr { per_patch: f.per_patch.clone(), m: f.m, date: now(), ref_id: rid.into(), de_before: f.de_before, de_after: f.de_after, gamma: f.gamma, mode: s.primaries.clone() });
    let mut w = String::new();
    if ri != WEB && (f.gamma - 2.16).abs() > 0.1 { w += " Внимание: похоже, настройки ASUS изменились (проверьте режим sRGB)." }
    if ri == WEB && f.de_after > 2.0 { w += " Внимание: большой остаток — проверьте, что True Tone и Night Shift выключены." }
    Ok(format!("ошибка датчика {:.1} → {:.1}.{w}", f.de_before, f.de_after))
}
fn do_reference(c: &mut Ctx, st: &Arc<Mutex<Store>>, ri: usize, rid: &str) -> Result<String> {
    let corr = st.lock().unwrap().corr();
    let m = c.run(ri, &patchset("standard"), &corr, "Запоминаю цвета эталона")?;
    let w = m.iter().find(|x| x.rgb == [255; 3]).unwrap().xyz;
    let mut s = st.lock().unwrap();
    s.reference = m; s.ref_id = rid.into(); s.ref_date = now(); s.synth_ref = false;
    Ok(format!("яркость белого {:.0} кд/м²", w[1]))
}
fn do_match(c: &mut Ctx, st: &Arc<Mutex<Store>>, ti: usize, tm: &Mon, rname: &str) -> Result<String> {
    let (corr, reference, iters) = { let s = st.lock().unwrap(); (s.corr(), s.reference.clone(), s.iters) };
    if reference.is_empty() { return Err(anyhow!("сначала выполните шаг 2 (эталон)")) }
    let backup = c.ramps.get(ti);
    let lin = vcgt_identity();
    c.ramps.set(ti, &lin)?;
    let ramp = gray_ramp(11);
    c.total = ramp.len() * (1 + iters) + patchset("quick").len() + patchset("verify").len();
    let native = Model::build(&c.run(ti, &ramp, &corr, "Этап 1 — изучаю монитор")?, &|_, v| v).ok_or(anyhow!("не удалось измерить монитор"))?;
    let rw = reference.iter().find(|m| m.rgb == [255; 3]).unwrap().xyz;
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
        let m = c.run_x(ti, &ramp, &corr, &format!("Этап 2 — уточняю цвета, проход {} из {iters} (каждый проход точнее)", it + 1),
            &|rgb, _| reference.iter().find(|r| r.rgb == rgb).map(|r| r.xyz.map(|x| x * sc)))?;
        let err = verify(&reference, &m, sc).gray_mean;
        c.sh.lock().unwrap().log(format!("Проход {}: отличие серых от эталона ΔE {err:.2}", it + 1));
        let mdl = Model::build(&m, &|ch, x| vcgt_at(&cur, ch, x)).unwrap();
        last = (m, cur);
        if err <= 1.0 || prev - err < 0.05 { // совпало или улучшать уже нечего — дальше не крутим
            c.total = c.total.saturating_sub(ramp.len() * (iters - it - 1));
            if err > prev { v = prev_v } // предыдущие кривые были лучше
            break;
        }
        prev = err;
        prev_v = cur;
        v = compute_vcgt(&reference, &mdl, sc, &shift);
    }
    c.ramps.set(ti, &v)?;
    let fin = c.run(ti, &patchset("quick"), &corr, "Этап 3 — сохраняю профиль")?;
    let fm = Model::build(&fin, &|_, x| x).unwrap();
    let refm = Model::build(&reference, &|_, x| x).unwrap();
    let dir = data_dir().join("sessions").join(format!("{}_{}", tm.id, now()));
    std::fs::create_dir_all(&dir)?;
    let icc = dir.join(format!("HUE_{}.icc", tm.id));
    std::fs::write(&icc, export::icc(&format!("HUE {} -> {}", tm.title, rname), &fm, &v))?;
    std::fs::write(dir.join("calibration.cal"), export::cal(&v))?;
    std::fs::write(dir.join("ref_to_target_33.cube"), export::cube(&refm, &fm, sc, 33))?;
    let cut = (0..3).map(|ch| 1.0 - v[ch][255] as f64 / 65535.0).fold(0.0, f64::max);
    let mut s = st.lock().unwrap();
    let t = s.targets.entry(tm.id.clone()).or_default();
    *t = Target { vcgt: v2vec(&v), backup: if t.backup.is_empty() { v2vec(&backup) } else { t.backup.clone() }, scale: sc,
        ramp_meas: last.0, ramp_vcgt: v2vec(&last.1), warm, tint, verdict: None, icc: icc.to_string_lossy().into(), date: now() };
    drop(s);
    #[cfg(windows)]
    if c.rig.is_none() { if let Err(e) = hue::win::install_icc(&icc, &tm.device_id) { c.sh.lock().unwrap().log(format!("Профиль Windows не назначен: {e}")) } }
    Ok(if cut > 0.15 { "Совет: убавьте яркость или цвет кнопками монитора и повторите — так будет плавнее.".into() } else { String::new() })
}
fn do_verify(c: &mut Ctx, st: &Arc<Mutex<Store>>, ti: usize, tm: &Mon) -> Result<String> {
    let (corr, reference, t) = { let s = st.lock().unwrap(); (s.corr(), s.reference.clone(), s.targets.get(&tm.id).cloned()) };
    let t = t.ok_or(anyhow!("монитор ещё не подогнан"))?;
    c.ramps.set(ti, &vec2v(&t.vcgt))?;
    let sc = t.scale;
    let m = c.run_x(ti, &patchset("verify"), &corr, "Этап 4 — проверяю результат", &|rgb, _| reference.iter().find(|r| r.rgb == rgb).map(|r| r.xyz.map(|x| x * sc)))?;
    let v = verify(&reference, &m, sc);
    let notes = vec![format!("Монитор: {}", tm.title), format!("Яркость: {:.0}% эталона", sc * 100.0),
        "Цвета вне охвата цели не исправляются кривыми — для Nuke/Resolve используйте ref_to_target_33.cube.".into()];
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
    started: Instant, identify: Option<Instant>, visual: bool, live: bool,
    web: Option<hue::web::Web>,
    bs: Arc<Mutex<BState>>, running: Arc<std::sync::atomic::AtomicBool>, hk_tid: u32,
    /// Геометрия окон патчей, зафиксированная при открытии: [x, y, w, h] — чтобы не дёргать окно каждый кадр.
    vp: HashMap<usize, [f32; 4]>,
    #[cfg(windows)] tray: Option<tray_icon::TrayIcon>, frame: u64, hide_pending: bool,
}

impl App {
    fn new() -> App {
        let mons = monitors();
        let store = Store::load();
        let refi = mons.iter().position(|m| m.id.starts_with("AUS") || m.title.contains("PA279")).or(mons.iter().position(|m| m.id == store.ref_id)).unwrap_or(0);
        let n = mons.len();
        let mut a = App { store: Arc::new(Mutex::new(store)), sh: Default::default(), targets: (0..n).map(|i| i != refi).collect(), mons, refi, cur: 0, step: 0,
            kind: if cfg!(windows) { SensorKind::Huey } else { SensorKind::Mock }, sensor: Default::default(), sensor_name: String::new(), sensor_ok: false, rig: None,
            started: Instant::now(), identify: None, visual: false, live: false, web: None, bs: Default::default(), running: Default::default(), hk_tid: 0, vp: HashMap::new(), #[cfg(windows)] tray: None, frame: 0, hide_pending: false };
        a.cur = (0..n).find(|&i| a.targets[i]).unwrap_or(0);
        a.connect();
        for (i, m) in a.mons.iter().enumerate() { a.store.lock().unwrap().bright.mons.entry(m.id.clone()).or_insert(MonBright { managed: i != a.refi, ..Default::default() }); }
        if std::env::args().any(|x| x == "--daemon") { a.store.lock().unwrap().bright.enabled = true; a.step = 5; }
        if a.store.lock().unwrap().bright.enabled { a.start_daemon(); }
        a.start_hotkeys();
        a
    }
    fn ramps(&self) -> Ramps { Ramps { rig: self.rig.clone(), devs: self.mons.iter().map(|m| m.dev.clone()).collect() } }
    fn connect(&mut self) {
        let r: Result<Box<dyn Sensor>> = match self.kind {
            SensorKind::Mock => {
                let rig = Arc::new(Mutex::new(Rig { level: vec![1.0; self.mons.len()], displays: (0..self.mons.len()).map(|i| if i == self.refi { VDisplay::reference() } else { VDisplay::sample(i) }).collect(), shown: None, vcgt: vec![vcgt_identity(); self.mons.len()] }));
                self.rig = Some(rig.clone());
                let mut s = VSensor::aged(); s.noise = 0.002;
                Ok(Box::new(Mock { rig, s }))
            }
            SensorKind::Huey => {
                self.rig = None;
                #[cfg(windows)] { Huey::open().map(|h| Box::new(h) as Box<dyn Sensor>) }
                #[cfg(not(windows))] { Err(anyhow!("Huey доступен только в Windows")) }
            }
        };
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
        let Some(sensor) = self.sensor.lock().unwrap().take() else { self.sh.lock().unwrap().log("Датчик не подключён"); return };
        { let mut s = self.sh.lock().unwrap(); s.busy = true; s.stop = false; s.go = false; s.paused = false; s.rows.clear(); s.log(format!("{name}…")); }
        let (sh, slot, store) = (self.sh.clone(), self.sensor.clone(), self.store.clone());
        let mut sensor = sensor;
        sensor.set_integration(if store.lock().unwrap().precise { 1.0 } else { 0.2 });
        let mut c = Ctx { web: self.web.as_ref().map(|w| w.state.clone()), total: 0, done: 0, armed: false, sh: sh.clone(), sensor, ramps: self.ramps(), rig: self.rig.clone(), ui: ui.clone(), delay: store.lock().unwrap().delay_ms };
        std::thread::spawn(move || {
            let r = f(&mut c, &store);
            c.show(vec![]);
            store.lock().unwrap().save();
            *slot.lock().unwrap() = Some(c.sensor);
            let mut s = sh.lock().unwrap();
            s.busy = false;
            match r { Ok(m) => s.log(format!("✔ {name}. {m}")), Err(e) => s.log(format!("✖ {name}: {e}")) }
            c.ui.request_repaint();
        });
    }
    fn start_reference(&self, ui: &egui::Context) {
        let (ri, rid) = (self.refi, self.mons[self.refi].id.clone());
        let need_cal = self.store.lock().unwrap().sensor.as_ref().map(|s| days(s.date) > 30.0).unwrap_or(true);
        self.job(ui, "Эталон готов", move |c, st| {
            let a = if need_cal { do_sensor_cal(c, st, ri, &rid)? } else { String::new() };
            let b = do_reference(c, st, ri, &rid)?;
            Ok(format!("{a} {b}"))
        });
    }
    fn start_match(&self, ui: &egui::Context, i: usize) {
        let (tm, rn) = (self.mons[i].clone(), self.mons[self.refi].title.clone());
        self.job(ui, "Монитор подогнан", move |c, st| {
            let tip = do_match(c, st, i, &tm, &rn)?;
            let g = do_verify(c, st, i, &tm)?;
            Ok(format!("Результат: {g}. {tip}"))
        });
    }
    fn start_live(&self, ui: &egui::Context, ti: usize) {
        self.job(ui, "Подсказки для кнопок монитора", move |c, _| {
            c.ramps.set(ti, &vcgt_identity())?;
            c.gate(ti)?;
            c.show(vec![(ti, [255; 3])]);
            while !c.stopped() { let x = c.read(1)?; { let mut s = c.sh.lock().unwrap(); s.live = Some(x); s.seen = Some(([255; 3], x, None, x[1])); } c.ui.request_repaint(); }
            Ok(String::new())
        });
    }
    fn set_ramp(&self, i: usize, mode: u8) {
        let id = self.mons[i].id.clone();
        let t = self.store.lock().unwrap().targets.get(&id).cloned();
        let mut s = self.sh.lock().unwrap();
        let Some(t) = t else { return };
        let v = match mode { 0 => vec2v(&t.vcgt), 1 => vcgt_identity(), _ => vec2v(&t.backup) };
        match self.ramps().set(i, &v) { Ok(_) => s.log(["Коррекция включена", "Коррекция выключена", "Возвращено как было"][mode as usize]), Err(e) => s.log(format!("Ошибка: {e}")) }
    }
    fn visual_update(&self) {
        let id = self.mons[self.cur].id.clone();
        let st = self.store.lock().unwrap();
        let Some(t) = st.targets.get(&id) else { return };
        let rv = vec2v(&t.ramp_vcgt);
        let Some(m) = Model::build(&t.ramp_meas, &|ch, x| vcgt_at(&rv, ch, x)) else { return };
        let rw = st.reference.iter().find(|m| m.rgb == [255; 3]).map(|m| m.xyz).unwrap_or(D65);
        let v = compute_vcgt(&st.reference, &m, t.scale, &white_shift(rw, t.warm, t.tint));
        let _ = self.ramps().set(self.cur, &v);
        drop(st);
        self.store.lock().unwrap().targets.get_mut(&id).unwrap().vcgt = v2vec(&v);
    }
}

const STEPS: [&str; 6] = ["Подготовка", "Эталон", "Подгонка", "На глаз", "Готово", "☀ Яркость"];
fn big(ui: &mut egui::Ui, t: &str) -> bool {
    ui.add(egui::Button::new(RichText::new(t).size(22.0).strong()).min_size(egui::vec2(320.0, 56.0)).fill(Color32::from_rgb(40, 110, 60))).clicked()
}
fn hint(ui: &mut egui::Ui, t: &str) { ui.label(RichText::new(t).size(17.0)); }
fn grade_color(g: &str) -> Color32 { match g { "Отлично" => Color32::LIGHT_GREEN, "Хорошо" => Color32::from_rgb(200, 220, 90), _ => Color32::from_rgb(240, 170, 60) } }

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        self.frame += 1;
        #[cfg(windows)]
        if self.tray.is_some() {
            // запуск с Windows: прячемся в трей после первых кадров (раньше eframe сам покажет окно)
            if self.hide_pending && self.frame > 3 { self.hide_pending = false; tray::show(false); }
            // крестик при включённой авто-яркости — свернуть в трей, а не выйти
            if ctx.input(|i| i.viewport().close_requested()) && self.store.lock().unwrap().bright.enabled {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                tray::show(false);
            }
        }
        let busy = self.sh.lock().unwrap().busy;
        if busy || self.identify.is_some() { ctx.request_repaint_after(Duration::from_millis(100)) }
        // шаги сверху
        egui::TopBottomPanel::top("steps").show(ctx, |ui| { ui.add_space(6.0); ui.horizontal(|ui| {
            for (i, s) in STEPS.iter().enumerate() {
                let txt = RichText::new(format!(" {} {} ", i + 1, s)).size(18.0);
                let txt = if i == self.step { txt.strong().color(Color32::WHITE).background_color(Color32::from_rgb(40, 110, 60)) } else { txt.color(Color32::GRAY) };
                if ui.add_enabled(!busy, egui::Label::new(txt).sense(egui::Sense::click())).clicked() { self.step = i }
                if i < 3 { ui.label(RichText::new("›").size(18.0).color(Color32::DARK_GRAY)); }
            }
        }); ui.add_space(6.0); });
        // строка состояния / управление измерением
        egui::TopBottomPanel::bottom("bar").show(ctx, |ui| { ui.add_space(6.0);
            let seen = self.sh.lock().unwrap().seen;
            if let Some(sn) = seen { sensor_view(ui, sn); ui.separator(); }
            let s = self.sh.lock().unwrap();
            if s.busy {
                let (wg, pz, pr, stt) = (s.wait_go, s.paused, s.progress, s.status.clone());
                drop(s);
                let mut act = 0;
                if wg {
                    hint(ui, "Повесьте датчик на серый квадрат (он появился на нужном мониторе) и нажмите «Пуск».");
                    ui.horizontal(|ui| { if big(ui, "▶  Пуск") { act = 1 } if ui.button(RichText::new("Отмена").size(18.0)).clicked() { act = 3 } });
                } else {
                    ui.add(egui::ProgressBar::new(pr).show_percentage().desired_height(22.0));
                    ui.label(RichText::new(stt).size(15.0));
                    ui.horizontal(|ui| { if ui.button(RichText::new(if pz { "▶ Продолжить" } else { "⏸ Пауза" }).size(18.0)).clicked() { act = 2 }
                        if ui.button(RichText::new("■ Остановить").size(18.0)).clicked() { act = 3 } });
                }
                let mut s = self.sh.lock().unwrap();
                match act { 1 => s.go = true, 2 => s.paused = !s.paused, 3 => s.stop = true, _ => {} }
            } else if let Some(l) = s.log.last() { ui.label(RichText::new(l).size(16.0)); }
            ui.add_space(6.0);
        });
        egui::CentralPanel::default().show(ctx, |ui| { ui.add_space(10.0); ui.add_enabled_ui(!busy, |ui| self.screen(ui, ctx)); });
        self.patch_windows(ctx);
    }
}

impl App {
    fn screen(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        match self.step {
            0 => {
                ui.heading(RichText::new("Подготовка").size(26.0));
                if self.sensor_ok { ui.label(RichText::new(format!("✔ Датчик найден: {}", self.sensor_name)).size(17.0).color(Color32::LIGHT_GREEN)); }
                else {
                    ui.label(RichText::new("✖ Датчик не найден. Вставьте Huey в USB.").size(17.0).color(Color32::from_rgb(240, 120, 100)));
                    ui.horizontal(|ui| { if ui.button("Найти снова").clicked() { self.kind = SensorKind::Huey; self.connect() }
                        if ui.button("Попробовать без датчика (демо)").clicked() { self.kind = SensorKind::Mock; self.connect() } });
                }
                ui.add_space(10.0);
                hint(ui, "Перед началом:");
                let warm = self.started.elapsed().as_secs() / 60;
                for t in ["• мониторы включены минимум 30 минут".to_string(), "• HDR и «Ночной свет» в Windows выключены".into(),
                    "• ASUS в режиме sRGB, его настройки не трогаем".into(), "• в комнате приглушён свет".into(),
                    format!("• программа открыта {warm} мин{}", if warm >= 30 { " ✔" } else { "" })] { hint(ui, &t); }
                ui.add_space(10.0);
                hint(ui, "Мониторы:");
                for i in 0..self.mons.len() {
                    ui.horizontal(|ui| {
                        let r = i == self.refi;
                        ui.label(RichText::new(format!("{}. {}", i + 1, self.mons[i].title)).size(17.0));
                        ui.label(RichText::new(if r { "— эталон" } else { "— подгоняем" }).size(17.0).color(if r { Color32::GOLD } else { Color32::LIGHT_BLUE }));
                        if !r && ui.button("сделать эталоном").clicked() { self.refi = i; self.targets = (0..self.mons.len()).map(|k| k != i).collect(); self.cur = (0..self.mons.len()).find(|&k| k != i).unwrap_or(0) }
                    });
                }
                if ui.button("Какой монитор какой? (показать номера)").clicked() { self.identify = Some(Instant::now()) }
                ui.add_space(16.0);
                if big(ui, "Далее  ›") { self.step = 1 }
            }
            1 => {
                ui.heading(RichText::new("Эталон").size(26.0));
                let (ok, info) = { let s = self.store.lock().unwrap(); (s.ref_date > 0 && days(s.ref_date) < 7.0, s.sensor.as_ref().map(|x| (x.de_before, x.de_after))) };
                hint(ui, &format!("Программа запомнит цвета монитора «{}» и заодно поправит ошибку датчика.", self.mons[self.refi].title));
                hint(ui, "Займёт около 3 минут. Нажмите кнопку, повесьте датчик на серый квадрат на эталоне и нажмите «Пуск».");
                ui.add_space(12.0);
                if big(ui, "Измерить эталон") { self.start_reference(ctx) }
                if ok {
                    ui.add_space(10.0);
                    ui.label(RichText::new("✔ Эталон измерен").size(18.0).color(Color32::LIGHT_GREEN));
                    if let Some((b, a)) = info { ui.label(format!("Ошибка датчика до поправки {b:.1}, после {a:.1} (меньше — лучше)")); }
                    if big(ui, "Далее  ›") { self.step = 2 }
                }
                ui.add_space(14.0);
                ui.separator();
                self.no_reference_ui(ui, ctx);
                let rows = self.sh.lock().unwrap().rows.clone();
                if !rows.is_empty() { ui.collapsing("Подробности измерения", |ui| dev_table(ui, "rows", rows.iter().rev().map(|(c, d, p)| (*c, format!("{d:.2}"), format!("{:+.1}% / {:+.1}% / {:+.1}%", p[0], p[1], p[2]))).collect())); }
            }
            2 => {
                ui.heading(RichText::new("Подгонка мониторов").size(26.0));
                let synth = self.store.lock().unwrap().synth_ref;
                if synth { ui.label(RichText::new("Эталон — стандарт sRGB: подгоняются все мониторы.").color(Color32::GOLD)); }
                hint(ui, "Нажмите «Подогнать», повесьте датчик на серый квадрат на этом мониторе и нажмите «Пуск». Около 5 минут на монитор.");
                ui.add_space(10.0);
                let st = self.store.lock().unwrap().targets.clone();
                for i in 0..self.mons.len() {
                    if i == self.refi && !synth { continue }
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(format!("{}. {}", i + 1, self.mons[i].title)).size(18.0));
                        match st.get(&self.mons[i].id).and_then(|t| t.verdict.as_ref()) {
                            Some(v) => { ui.label(RichText::new(format!("✔ {}", v.grade())).size(18.0).color(grade_color(v.grade()))); }
                            None => { ui.label(RichText::new("не подогнан").size(18.0).color(Color32::GRAY)); }
                        }
                        if ui.add(egui::Button::new(RichText::new("Подогнать").size(18.0)).fill(Color32::from_rgb(40, 110, 60))).clicked() { self.cur = i; self.start_match(ctx, i) }
                    });
                }
                ui.add_space(10.0);
                ui.collapsing("Совет: сначала выровнять яркость кнопками монитора", |ui| {
                    hint(ui, "Так результат будет плавнее. Нажмите «Показать подсказки», повесьте датчик и крутите яркость в меню монитора, пока не станет «✔».");
                    if ui.button("Показать подсказки").clicked() { self.start_live(ctx, self.cur) }
                    self.live_hints(ui);
                });
                ui.add_space(16.0);
                if big(ui, "Далее  ›") { self.step = 3 }
            }
            3 => {
                ui.heading(RichText::new("Сравнение на глаз (по желанию)").size(26.0));
                hint(ui, "Если белый на мониторах всё равно чуть отличается — подвиньте ползунки, пока они не станут одинаковыми.");
                self.target_pick(ui);
                ui.checkbox(&mut self.visual, RichText::new("Показать белые квадраты на обоих мониторах").size(17.0));
                let id = self.mons[self.cur].id.clone();
                let mut ch = false;
                if let Some(t) = self.store.lock().unwrap().targets.get_mut(&id) {
                    ch |= ui.add(egui::Slider::new(&mut t.warm, -5.0..=5.0).text("холоднее ← → теплее")).changed();
                    ch |= ui.add(egui::Slider::new(&mut t.tint, -5.0..=5.0).text("розовее ← → зеленее")).changed();
                } else { hint(ui, "Сначала подгоните этот монитор."); }
                if ch { self.visual_update(); self.store.lock().unwrap().save(); }
                ui.add_space(16.0);
                if big(ui, "Далее  ›") { self.visual = false; self.step = 4 }
            }
            5 => self.bright_screen(ui, ctx),
            _ => {
                ui.heading(RichText::new("Готово").size(26.0));
                let st = self.store.lock().unwrap().targets.clone();
                for i in 0..self.mons.len() {
                    if i == self.refi { continue }
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(format!("{}. {}", i + 1, self.mons[i].title)).size(18.0));
                        if let Some(t) = st.get(&self.mons[i].id) {
                            if let Some(v) = &t.verdict { ui.label(RichText::new(v.grade()).size(18.0).color(grade_color(v.grade()))); }
                            if ui.button("Вкл").clicked() { self.set_ramp(i, 0) }
                            if ui.button("Выкл (сравнить)").clicked() { self.set_ramp(i, 1) }
                            if ui.button("Вернуть как было").clicked() { self.set_ramp(i, 2) }
                        } else { ui.label("не подогнан"); }
                    });
                }
                ui.add_space(10.0);
                hint(ui, "Повторяйте раз в месяц: датчик и мониторы со временем «плывут».");
                if ui.button("Открыть папку с профилями и отчётами").clicked() { let _ = std::process::Command::new("explorer").arg(data_dir()).spawn(); }
            }
        }
        ui.add_space(20.0);
        ui.collapsing("Для опытных", |ui| self.expert(ui));
    }
    fn target_pick(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| { ui.label("Монитор:"); for i in 0..self.mons.len() { if i != self.refi { ui.radio_value(&mut self.cur, i, format!("{}. {}", i + 1, self.mons[i].title)); } } });
    }
    fn live_hints(&self, ui: &mut egui::Ui) {
        let live = self.sh.lock().unwrap().live;
        let (rw, corr) = { let s = self.store.lock().unwrap(); (s.reference.iter().find(|m| m.rgb == [255; 3]).map(|m| m.xyz), s.corr()) };
        if let (Some(x), Some(r)) = (live, rw) {
            let x = mul(&corr, x);
            let mi = inv(&rgb_to_xyz_matrix(SRGB, D65_XY)).unwrap();
            let (m, mr) = (mul(&mi, x.map(|v| v / x[1])), mul(&mi, r.map(|v| v / r[1])));
            let mut h = vec![];
            if x[1] > r[1] * 1.05 { h.push("убавьте яркость".to_string()) } else if x[1] < r[1] * 0.95 { h.push("прибавьте яркость".into()) }
            for (i, n) in ["красный", "зелёный", "синий"].iter().enumerate() { if m[i] / mr[i] > 1.01 { h.push(format!("убавьте {n}")) } }
            ui.label(RichText::new(format!("Яркость {:.0}% от эталона", x[1] / r[1] * 100.0)).size(20.0));
            ui.label(RichText::new(if h.is_empty() { "✔ отлично".into() } else { h.join(", ") }).size(22.0).color(Color32::LIGHT_GREEN));
        }
    }
    fn expert(&mut self, ui: &mut egui::Ui) {
        ui.label(format!("Датчик: {}", self.sensor_name));
        ui.horizontal(|ui| { ui.radio_value(&mut self.kind, SensorKind::Huey, "Huey"); ui.radio_value(&mut self.kind, SensorKind::Mock, "Демо"); if ui.button("Переподключить").clicked() { self.connect() } });
        let mut st = self.store.lock().unwrap();
        ui.add(egui::Slider::new(&mut st.patch_mm, 60.0..=300.0).text("размер окна по умолчанию, мм"));
        ui.horizontal(|ui| { ui.label("Скорость замера:"); ui.radio_value(&mut st.precise, false, "быстро"); ui.radio_value(&mut st.precise, true, "точно (медленнее, лучше для тёмных)"); });
        ui.add(egui::Slider::new(&mut st.delay_ms, 50..=2000).text("пауза на отклик матрицы, мс"));
        ui.add(egui::Slider::new(&mut st.iters, 1..=5).text("проходов подгонки"));
        egui::ComboBox::from_label("Режим эталона").selected_text(st.primaries.clone()).show_ui(ui, |ui| {
            ui.selectable_value(&mut st.primaries, "sRGB".to_string(), "sRGB"); ui.selectable_value(&mut st.primaries, "P3".to_string(), "DCI-P3"); });
        ui.label("Паспорт эталона:"); ui.text_edit_multiline(&mut st.passport);
        if let Some(s) = &st.sensor { ui.label(format!("Поправка датчика: {:.0} дн., гамма эталона {:.2}, ΔE {:.2} → {:.2}", days(s.date), s.gamma, s.de_before, s.de_after)); }
        let force = ui.button("Пересчитать поправку датчика при следующем измерении эталона").clicked();
        if force { if let Some(s) = st.sensor.as_mut() { s.date = 0 } }
        for l in self.sh.lock().unwrap().log.iter().rev().take(8) { ui.label(RichText::new(l).small()); }
    }
    fn patch_windows(&mut self, ctx: &egui::Context) {
        let mut items: Vec<(usize, [u8; 3], String)> = self.sh.lock().unwrap().patches.iter().map(|&(m, c)| (m, c, format!("RGB {} {} {}", c[0], c[1], c[2]))).collect();
        if self.visual && self.step == 3 { items = vec![(self.refi, [255; 3], "Эталон".into()), (self.cur, [255; 3], "Подгоняемый".into())] }
        if let Some(t) = self.identify {
            if t.elapsed().as_secs() > 3 { self.identify = None } else { items = (0..self.mons.len()).map(|i| (i, [40, 40, 40], format!("{}", i + 1))).collect() }
        }
        let ppp = ctx.pixels_per_point();
        let mm = self.store.lock().unwrap().patch_mm;
        let waiting = self.sh.lock().unwrap().wait_go;
        let big = self.identify.is_some();
        let open: Vec<usize> = items.iter().map(|x| x.0).collect();
        self.vp.retain(|k, _| open.contains(k)); // окно закрылось — забываем геометрию
        for (m, rgb, label) in items {
            let Some(mon) = self.mons.get(m).cloned() else { continue };
            // геометрию считаем один раз при открытии окна: сохранённая пользователем или по центру монитора
            let g = *self.vp.entry(m).or_insert_with(|| {
                let st = self.store.lock().unwrap();
                let side = (mm * mon.px_mm) as f32 / ppp;
                let [w, h] = if big { [420.0, 420.0] } else { st.win.get(&mon.id).copied().unwrap_or([side + 40.0, side + 76.0]) };
                let (cx, cy) = ((mon.rect[0] + mon.rect[2]) as f32 / 2.0 / ppp, (mon.rect[1] + mon.rect[3]) as f32 / 2.0 / ppp);
                let [x, y] = if big { [cx - w / 2.0, cy - h / 2.0] } else { st.winpos.get(&mon.id).copied().unwrap_or([cx - w / 2.0, cy - h / 2.0]) };
                [x, y, w, h]
            });
            let label = if waiting { "Повесьте датчик сюда. Не помещается — растяните окно за край".to_string() } else { label };
            let mut geo = None;
            ctx.show_viewport_immediate(ViewportId::from_hash_of(("patch", m)), ViewportBuilder::default().with_title("HUE — потяните за край, чтобы увеличить")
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
            if !big {
                self.sh.lock().unwrap().drawn = Some((m, rgb));
                // запоминаем, куда пользователь передвинул и как растянул окно (builder при этом не меняется — окно не прыгает)
                if let Some((o, i)) = geo {
                    let mut st = self.store.lock().unwrap();
                    st.win.insert(mon.id.clone(), [i.width(), i.height()]);
                    st.winpos.insert(mon.id.clone(), [o.min.x, o.min.y]);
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
            ui.painter().rect_filled(r, 4.0, c); ui.painter().rect_stroke(r, 4.0, egui::Stroke::new(1.0f32, Color32::GRAY), egui::StrokeKind::Inside);
            ui.label(RichText::new(t).small()); }); };
        sw(ui, Color32::from_rgb(rgb[0], rgb[1], rgb[2]), "на экране");
        sw(ui, to_srgb(x, wy), "видит датчик");
        if let Some(e) = exp { sw(ui, to_srgb(e, wy), "должно быть"); }
        ui.vertical(|ui| {
            let xy = xyz_to_xy(x);
            ui.label(RichText::new(format!("Яркость {:.1} кд/м²", x[1])).size(16.0));
            ui.label(format!("x {:.4}  y {:.4}  ·  {:.0} K", xy[0], xy[1], cct(xy)));
            if let Some(e) = exp {
                let d = de_xyz(e, x, xy_to_xyz(D65_XY, wy));
                let p = [0, 1, 2].map(|i| if e[i].abs() > 1e-6 { (x[i] / e[i] - 1.0) * 100.0 } else { 0.0 });
                ui.label(RichText::new(format!("Отличие ΔE {d:.2}  ·  X {:+.1}%  Y {:+.1}%  Z {:+.1}%", p[0], p[1], p[2]))
                    .size(16.0).color(if d < 1.0 { Color32::LIGHT_GREEN } else if d < 3.0 { Color32::from_rgb(230, 210, 90) } else { Color32::from_rgb(240, 140, 90) }));
            }
        });
    });
}

fn dev_table(ui: &mut egui::Ui, id: &str, rows: Vec<([u8; 3], String, String)>) {
    egui::ScrollArea::vertical().id_salt(id).max_height(260.0).show(ui, |ui| egui::Grid::new(id).striped(true).show(ui, |ui| {
        ui.label(""); ui.label("RGB"); ui.label("ΔE2000"); ui.label("Отклонение X / Y / Z"); ui.end_row();
        for (c, a, b) in rows {
            let (r, _) = ui.allocate_exact_size(egui::vec2(28.0, 16.0), egui::Sense::hover());
            ui.painter().rect_filled(r, 2.0, Color32::from_rgb(c[0], c[1], c[2]));
            ui.label(format!("{} {} {}", c[0], c[1], c[2])); ui.label(a); ui.label(b); ui.end_row();
        }
    }));
}

fn main() -> eframe::Result {
    let daemon = std::env::args().any(|x| x == "--daemon");
    let icon = eframe::icon_data::from_png_bytes(include_bytes!("../assets/icon.png")).expect("icon");
    let opts = eframe::NativeOptions { viewport: ViewportBuilder::default().with_icon(icon.clone()).with_inner_size([900.0, 680.0]).with_title("HUE — одинаковый цвет на всех мониторах"), ..Default::default() };
    eframe::run_native("HUE", opts, Box::new(|cc| {
        let mut v = egui::Visuals::dark();
        v.panel_fill = Color32::from_gray(32); v.window_fill = Color32::from_gray(32);
        cc.egui_ctx.set_visuals(v);
        #[allow(unused_mut)]
        let mut app = App::new();
        #[cfg(windows)] {
            use raw_window_handle::{HasWindowHandle, RawWindowHandle};
            if let Ok(h) = cc.window_handle() { if let RawWindowHandle::Win32(w) = h.as_raw() { tray::set_hwnd(w.hwnd.get()) } }
            app.tray = tray::create(icon.rgba.clone(), icon.width, icon.height);
            app.hide_pending = daemon && app.tray.is_some();
        }
        if daemon && !app.hide_pending { cc.egui_ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true)); }
        Ok(Box::new(app))
    }))
}

// ================= Авто-яркость (демон) =================
#[derive(Default)]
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

/// Установить яркость подсветки (и в виртуальном стенде).
fn set_backlight(rig: &Option<Arc<Mutex<Rig>>>, i: usize, dev: &str, v: u32) -> Result<()> {
    if let Some(r) = rig { if let Some(l) = r.lock().unwrap().level.get_mut(i) { *l = 0.25 + 0.75 * v as f64 / 100.0 } }
    ddc_set(dev, v.min(100))
}

/// Один шаг демона: освещённость → цель → DDC каждому монитору.
fn bright_tick(store: &Arc<Mutex<Store>>, bs: &Arc<Mutex<BState>>, slot: &Arc<Mutex<Option<Box<dyn Sensor>>>>, mons: &[Mon], rig: &Option<Arc<Mutex<Rig>>>) {
    let b = store.lock().unwrap().bright.clone();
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
        let want = ddc_for(&mb.table, target).unwrap_or_else(|| (10.0 + 90.0 * ((target - b.nits_lo) / (b.nits_hi - b.nits_lo).max(1.0)).clamp(0.0, 1.0)).round() as u32).min(100);
        let last = bs.lock().unwrap().vals.get(&m.id).copied().or(mb.last);
        let v = match last { Some(l) if (want as i32 - l as i32).abs() > 8 => if want > l { l + 8 } else { l - 8 }, _ => want }; // плавно, не больше 8 за шаг
        if last != Some(v) { if let Err(e) = set_backlight(rig, i, &m.dev, v) { msg.push(format!("{}: {e}", m.title)); continue } }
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
    fn start_daemon(&mut self) {
        use std::sync::atomic::Ordering::*;
        if self.running.swap(true, SeqCst) { return }
        let (store, bs, slot, mons, rig, run) = (self.store.clone(), self.bs.clone(), self.sensor.clone(), self.mons.clone(), self.rig.clone(), self.running.clone());
        std::thread::spawn(move || {
            while run.load(SeqCst) {
                bright_tick(&store, &bs, &slot, &mons, &rig);
                let iv = store.lock().unwrap().bright.interval_s.max(1) * 10;
                for _ in 0..iv { if !run.load(SeqCst) || std::mem::take(&mut bs.lock().unwrap().kick) { break } std::thread::sleep(Duration::from_millis(100)) }
            }
        });
    }
    fn stop_daemon(&mut self) { self.running.store(false, std::sync::atomic::Ordering::SeqCst) }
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
                bs.lock().unwrap().kick = true;
            });
            self.hk_tid = tid;
            if !bad.is_empty() { self.sh.lock().unwrap().log(format!("Не удалось назначить клавиши: {} (заняты другой программой или неверная запись)", bad.join(", "))) }
        }
    }
    fn start_bright_cal(&self, ui: &egui::Context, which: Vec<usize>) {
        let (mons, rig) = (self.mons.clone(), self.rig.clone());
        self.job(ui, "Калибровка яркости", move |c, st| {
            let corr = st.lock().unwrap().corr();
            let levels = [0u32, 20, 40, 60, 80, 100];
            c.total = levels.len() * which.len();
            for &i in &which {
                let m = &mons[i];
                c.armed = false; // для каждого монитора — свой «Пуск»
                c.gate(i)?;
                let orig = ddc_get(&m.dev).unwrap_or(50);
                let mut tab = vec![];
                for (k, &v) in levels.iter().enumerate() {
                    c.gate(i)?;
                    set_backlight(&rig, i, &m.dev, v)?;
                    c.show(vec![(i, [255; 3])]);
                    std::thread::sleep(Duration::from_millis(1500)); // подсветка устанавливается
                    let y = mul(&corr, c.read(1)?)[1];
                    { let mut s = c.sh.lock().unwrap(); c.done += 1; s.progress = c.done as f32 / c.total as f32;
                      s.status = format!("Яркость «{}»: ползунок {v} → {y:.0} кд/м² ({}/{})", m.title, k + 1, levels.len()); }
                    tab.push((v, y));
                }
                set_backlight(&rig, i, &m.dev, orig)?;
                st.lock().unwrap().bright.mons.entry(m.id.clone()).or_default().table = tab;
            }
            Ok(String::new())
        });
    }
    fn bright_screen(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        ui.heading(RichText::new("Авто-яркость").size(26.0));
        hint(ui, "Программа меряет свет в комнате датчиком Huey и сама меняет яркость подсветки всех мониторов (через DDC/CI), чтобы они светили одинаково.");
        ui.label(RichText::new("Положите Huey лицом в комнату (не на экран). В меню мониторов должен быть включён DDC/CI.").color(Color32::from_rgb(230, 200, 120)));
        ui.add_space(8.0);
        let (mut en, mut au) = { let b = &self.store.lock().unwrap().bright; (b.enabled, b.autostart) };
        ui.horizontal(|ui| {
            if ui.checkbox(&mut en, RichText::new("Включить авто-яркость").size(18.0)).changed() {
                self.store.lock().unwrap().bright.enabled = en;
                if en { self.start_daemon() } else { self.stop_daemon() }
                self.store.lock().unwrap().save();
            }
            if ui.checkbox(&mut au, RichText::new("Запускать вместе с Windows").size(18.0)).changed() {
                self.store.lock().unwrap().bright.autostart = au;
                #[cfg(windows)] if let Err(e) = hue::winbright::set_autostart(au) { self.sh.lock().unwrap().log(format!("Автозапуск: {e}")) }
                self.store.lock().unwrap().save();
            }
        });
        { let st = self.bs.lock().unwrap(); let b = &self.store.lock().unwrap().bright;
          ui.label(RichText::new(format!("Свет в комнате: {}   ·   цель: {:.0} кд/м²   ·   режим: {}   ·   ручная поправка {:+.0}%",
            st.ema.map(|l| format!("{l:.0} лк")).unwrap_or("—".into()), st.target, if b.auto { "авто" } else { "вручную" }, (b.offset - 1.0) * 100.0)).size(17.0));
          if !st.msg.is_empty() { ui.colored_label(Color32::from_rgb(240, 140, 90), &st.msg); } }
        ui.add_space(8.0);
        hint(ui, "Мониторы:");
        let mut cal = None;
        egui::Grid::new("bm").striped(true).show(ui, |ui| {
            ui.label("Управлять"); ui.label("Монитор"); ui.label("Яркость (DDC)"); ui.label("Калибровка"); ui.label(""); ui.end_row();
            for (i, m) in self.mons.iter().enumerate() {
                let mut s = self.store.lock().unwrap();
                let mb = s.bright.mons.entry(m.id.clone()).or_default();
                ui.checkbox(&mut mb.managed, "");
                ui.label(format!("{}. {}{}", i + 1, m.title, if i == self.refi { " (эталон)" } else { "" }));
                ui.label(self.bs.lock().unwrap().vals.get(&m.id).or(mb.last.as_ref()).map(|v| v.to_string()).unwrap_or("—".into()));
                ui.label(if mb.table.len() >= 2 { format!("✔ {:.0}–{:.0} кд/м²", mb.table.first().unwrap().1, mb.table.last().unwrap().1) } else { "нет — яркость будет примерной".into() });
                if ui.button("Калибровать").clicked() { cal = Some(vec![i]) }
                ui.end_row();
            }
        });
        if let Some(r) = self.mons.get(self.refi) {
            if self.store.lock().unwrap().bright.mons.get(&r.id).map(|m| m.managed).unwrap_or(false) {
                ui.colored_label(Color32::from_rgb(230, 200, 120), "Внимание: цвет подгонялся при яркости ASUS 50. Если яркость эталона будет меняться, оттенки на других мониторах могут немного разойтись.");
            }
        }
        if ui.button(RichText::new("Калибровать яркость всех мониторов").size(17.0)).clicked() { cal = Some((0..self.mons.len()).filter(|&i| self.store.lock().unwrap().bright.mons.get(&self.mons[i].id).map(|m| m.managed).unwrap_or(false)).collect()) }
        ui.label(RichText::new("Калибровка: повесьте датчик на белый квадрат, нажмите «Пуск» — программа проверит 6 уровней яркости (≈10 с на монитор). Затем верните датчик лицом в комнату.").small());
        if let Some(w) = cal { self.start_bright_cal(ctx, w) }
        ui.add_space(8.0);
        let mut kick = false; let mut keys = false;
        ui.collapsing("Настройки", |ui| {
            let mut s = self.store.lock().unwrap();
            let b = &mut s.bright;
            kick |= ui.checkbox(&mut b.auto, "Автоматически по освещённости (иначе — только с клавиатуры)").changed();
            ui.label("В темноте:");
            ui.horizontal(|ui| { kick |= ui.add(egui::Slider::new(&mut b.lux_lo, 0.5..=50.0).text("лк и меньше →")).changed(); kick |= ui.add(egui::Slider::new(&mut b.nits_lo, 20.0..=200.0).text("кд/м²")).changed(); });
            ui.label("При ярком свете:");
            ui.horizontal(|ui| { kick |= ui.add(egui::Slider::new(&mut b.lux_hi, 50.0..=2000.0).logarithmic(true).text("лк и больше →")).changed(); kick |= ui.add(egui::Slider::new(&mut b.nits_hi, 60.0..=400.0).text("кд/м²")).changed(); });
            ui.add(egui::Slider::new(&mut b.interval_s, 1..=60).text("опрос датчика, с"));
            ui.add(egui::Slider::new(&mut b.smooth, 0.05..=1.0).text("сглаживание (меньше — плавнее)"));
            ui.add(egui::Slider::new(&mut b.step_pct, 2.0..=30.0).text("шаг клавиш, %"));
            if ui.button("Сбросить ручную поправку").clicked() { b.offset = 1.0; kick = true }
            ui.separator();
            ui.label("Клавиши (глобальные, работают в любой программе):");
            for (t, k) in [("Ярче", &mut b.key_up), ("Темнее", &mut b.key_down), ("Авто вкл/выкл", &mut b.key_auto)] {
                ui.horizontal(|ui| { ui.label(t); ui.text_edit_singleline(k); });
            }
            keys = ui.button("Применить клавиши").clicked();
            ui.label(RichText::new("MX Keys: клавиши яркости приходят как F13 (темнее) и F14 (ярче) — они уже назначены и управляют всеми мониторами. Если наоборот — поменяйте местами.").small());
        });
        if kick { self.bs.lock().unwrap().kick = true; self.store.lock().unwrap().save(); }
        if keys { self.store.lock().unwrap().save(); self.start_hotkeys(); }
    }
}

// ================= Трей (Windows) =================
#[cfg(windows)]
mod tray {
    use std::sync::atomic::{AtomicIsize, Ordering};
    use tray_icon::menu::{Menu, MenuEvent, MenuItem};
    use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};
    use windows_sys::Win32::UI::WindowsAndMessaging::{SetForegroundWindow, ShowWindow, SW_HIDE, SW_RESTORE};
    static HWND: AtomicIsize = AtomicIsize::new(0);
    pub fn set_hwnd(h: isize) { HWND.store(h, Ordering::SeqCst) }
    /// Показать / спрятать главное окно (напрямую через Win32 — работает, даже когда окно скрыто).
    pub fn show(on: bool) {
        let h = HWND.load(Ordering::SeqCst) as *mut core::ffi::c_void;
        if h.is_null() { return }
        unsafe { ShowWindow(h, if on { SW_RESTORE } else { SW_HIDE }); if on { SetForegroundWindow(h); } }
    }
    pub fn create(rgba: Vec<u8>, w: u32, h: u32) -> Option<TrayIcon> {
        let menu = Menu::new();
        let open = MenuItem::with_id("open", "Открыть HUE", true, None);
        let quit = MenuItem::with_id("quit", "Выход", true, None);
        menu.append(&open).ok()?;
        menu.append(&quit).ok()?;
        MenuEvent::set_event_handler(Some(std::sync::Arc::new(|e: MenuEvent| {
            if e.id == "open" { show(true) } else if e.id == "quit" { std::process::exit(0) }
        })));
        TrayIconEvent::set_event_handler(Some(|e: TrayIconEvent| match e {
            TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } | TrayIconEvent::DoubleClick { button: MouseButton::Left, .. } => show(true),
            _ => {}
        }));
        TrayIconBuilder::new().with_icon(Icon::from_rgba(rgba, w, h).ok()?).with_tooltip("HUE — одинаковый цвет и авто-яркость")
            .with_menu(Box::new(menu)).with_menu_on_left_click(false).build().ok()
    }
}

// ================= Нет эталонного монитора: экран Apple через веб + стандарт sRGB =================
fn device_name(agent: &str) -> &'static str {
    if agent.contains("iPhone") { "iPhone" } else if agent.contains("iPad") { "iPad" } else if agent.contains("Macintosh") { "Mac / iPad" } else if agent.contains("Android") { "Android" } else { "устройство" }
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
    fn no_reference_ui(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        ui.collapsing(RichText::new("Нет откалиброванного монитора? Эталон — экран iPhone / iPad / Mac").size(18.0), |ui| {
            hint(ui, "Шаг А. Калибровка датчика по экрану Apple. У iPhone, iPad и Mac экраны настроены на заводе, а Safari показывает цвета страницы в стандарте sRGB.");
            if self.web.is_none() {
                if big(ui, "Включить веб-страницу") {
                    match hue::web::Web::start(8765).or_else(|_| hue::web::Web::start(0)) {
                        Ok(w) => self.web = Some(w),
                        Err(e) => self.sh.lock().unwrap().log(format!("Веб-страница не запустилась: {e}")),
                    }
                }
                ui.label(RichText::new("Windows может спросить разрешение для сети — разрешите для «Частных сетей».").small());
            }
            if let Some(w) = &self.web {
                let urls = w.urls();
                let (online, agent) = { let s = w.state.lock().unwrap(); (s.online(), s.agent.clone()) };
                ui.horizontal(|ui| {
                    if let Some(u) = urls.first() { qr(ui, u, 170.0); }
                    ui.vertical(|ui| {
                        hint(ui, "Откройте на устройстве (телефон и ПК в одной Wi-Fi-сети):");
                        for u in &urls { ui.label(RichText::new(u).size(22.0).strong().color(Color32::LIGHT_BLUE)); }
                        ui.label("или наведите камеру iPhone на QR-код.");
                        ui.add_space(6.0);
                        if online { ui.label(RichText::new(format!("✔ Подключено: {}", device_name(&agent))).size(18.0).color(Color32::LIGHT_GREEN)); }
                        else { ui.label(RichText::new("Ждём подключения устройства…").size(17.0).color(Color32::GRAY)); }
                    });
                });
                hint(ui, "На устройстве: выключите True Tone, Night Shift и автояркость, яркость ≈ 70–80%. Положите Huey на центр экрана.");
                if ui.add_enabled(online, egui::Button::new(RichText::new("Калибровать датчик по этому устройству").size(18.0)).fill(Color32::from_rgb(40, 110, 60))).clicked() {
                    let dev = format!("web:{}", device_name(&agent));
                    self.job(ctx, "Датчик откалиброван по экрану устройства", move |c, st| do_sensor_cal(c, st, WEB, &dev));
                }
                if let Some(sc) = &self.store.lock().unwrap().sensor { if sc.ref_id.starts_with("web:") {
                    ui.label(format!("Текущая поправка датчика — по {}: ошибка {:.1} → {:.1}", &sc.ref_id[4..], sc.de_before, sc.de_after));
                } }
            }
            ui.add_space(10.0);
            hint(ui, "Шаг Б. Эталоном для мониторов взять стандарт sRGB (D65, гамма 2.2) — тогда подгоняются все мониторы.");
            let mut st = self.store.lock().unwrap();
            ui.add(egui::Slider::new(&mut st.synth_nits, 60.0..=250.0).text("яркость белого, кд/м² (обычно 100–140)"));
            if ui.button(RichText::new("Использовать стандарт sRGB как эталон").size(17.0)).clicked() {
                let mut set = patchset("standard");
                for c in patchset("verify").into_iter().chain(patchset("quick")).chain(gray_ramp(11)).chain(patchset("asus36")) { if !set.contains(&c) { set.push(c) } }
                let y = st.synth_nits;
                st.reference = synth_reference(&set, y); st.ref_id = "sRGB".into(); st.ref_date = now(); st.synth_ref = true;
                st.save();
                drop(st);
                self.sh.lock().unwrap().log(format!("✔ Эталон: стандарт sRGB, белый {y:.0} кд/м². Переходите к «Подгонке» — подгоняются все мониторы."));
            }
        });
    }
}
