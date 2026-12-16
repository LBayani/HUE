//! Коррекция датчика, модель дисплея, расчёт VCGT, оценка результата.
use crate::color::*;
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Meas { pub rgb: [u8; 3], pub raw: V3, pub xyz: V3 }

pub type Vcgt = [[u16; 256]; 3];
pub fn vcgt_identity() -> Vcgt { [[0; 256]; 3].map(|_| std::array::from_fn(|i| (i * 257) as u16)) }
pub fn vcgt_at(v: &Vcgt, ch: usize, x: f64) -> f64 {
    let p = x.clamp(0.0, 1.0) * 255.0;
    let i = (p.floor() as usize).min(254);
    let f = p - i as f64;
    (v[ch][i] as f64 * (1.0 - f) + v[ch][i + 1] as f64 * f) / 65535.0
}

/// Взвешенный МНК: M = argmin Σ w‖t − M·m‖².
pub fn fit_matrix(p: &[(V3, V3, f64)]) -> Option<M3> {
    let mut a = [[0.0; 3]; 3];
    let mut b = [[0.0; 3]; 3];
    for (m, t, w) in p {
        for i in 0..3 { for j in 0..3 { a[i][j] += w * m[i] * m[j]; b[i][j] += w * t[i] * m[j]; } }
    }
    let ai = inv(&a)?;
    Some([0, 1, 2].map(|r| mul(&ai, b[r])))
}

/// Вес патча при калибровке датчика по эталону (5.4.1): насыщенный синий и тёмные серые — 0.
pub fn sensor_weight(rgb: [u8; 3]) -> f64 {
    let [r, g, b] = rgb;
    if r == 0 && g == 0 && b > 0 { return 0.0 }
    if r == g && g == b && r < 32 { return 0.0 }
    1.0
}

/// «Истинные» XYZ эталона: стандартные основные, D65, гамма γ, яркость белого yw.
pub fn truth_xyz(rgb: [u8; 3], prim: [[f64; 2]; 3], gamma: f64, yw: f64) -> V3 {
    let m = rgb_to_xyz_matrix(prim, D65_XY);
    let l = rgb.map(|c| (c as f64 / 255.0).powf(gamma));
    mul(&m, l).map(|v| v * yw)
}

pub struct SensorFit { pub m: M3, pub de_before: f64, pub de_after: f64, pub gamma: f64, pub per_patch: Vec<([u8; 3], f64, f64, f64)> }

/// Калибровка датчика: raw-измерения эталона → матрица коррекции.
pub fn sensor_calibration(meas: &[Meas], prim: [[f64; 2]; 3]) -> Option<SensorFit> {
    let w = meas.iter().find(|m| m.rgb == [255, 255, 255])?.raw;
    let k = meas.iter().find(|m| m.rgb == [0, 0, 0]).map(|m| m.raw[1]).unwrap_or(0.0);
    let grays: Vec<(f64, f64)> = meas.iter().filter(|m| m.rgb[0] == m.rgb[1] && m.rgb[1] == m.rgb[2])
        .map(|m| (m.rgb[0] as f64 / 255.0, m.raw[1])).collect();
    let gamma = eff_gamma(&grays, w[1], k);
    let pairs: Vec<(V3, V3, f64)> = meas.iter()
        .map(|m| (m.raw, truth_xyz(m.rgb, prim, gamma, w[1]), sensor_weight(m.rgb))).collect();
    let mat = fit_matrix(&pairs)?;
    let wp = truth_xyz([255; 3], prim, gamma, w[1]);
    let mut pp = vec![];
    let (mut sb, mut sa, mut n) = (0.0, 0.0, 0.0);
    for (raw, t, wt) in &pairs {
        let (b, a) = (de_xyz(*raw, *t, wp), de_xyz(mul(&mat, *raw), *t, wp));
        if *wt > 0.0 { sb += b; sa += a; n += 1.0; }
        pp.push((meas[pp.len()].rgb, b, a, *wt));
    }
    let n = f64::max(n, 1.0);
    Some(SensorFit { m: mat, de_before: sb / n, de_after: sa / n, gamma, per_patch: pp })
}

fn interp(pts: &[(f64, f64)], x: f64) -> f64 {
    if pts.is_empty() { return x }
    if x <= pts[0].0 { return pts[0].1 }
    for w in pts.windows(2) {
        if x <= w[1].0 {
            let d = w[1].0 - w[0].0;
            return if d <= 0.0 { w[1].1 } else { w[0].1 + (w[1].1 - w[0].1) * (x - w[0].0) / d };
        }
    }
    pts[pts.len() - 1].1
}
fn mono(mut p: Vec<(f64, f64)>) -> Vec<(f64, f64)> {
    p.sort_by(|a, b| a.0.total_cmp(&b.0));
    p.dedup_by(|a, b| (a.0 - b.0).abs() < 1e-9);
    for i in 1..p.len() { if p[i].1 < p[i - 1].1 { p[i].1 = p[i - 1].1 } }
    p
}

/// Модель дисплея: XYZ = black + M·[c_r, c_g, c_b], c_ch = curve_ch(вход).
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Model { pub m: M3, pub black: V3, pub curves: [Vec<(f64, f64)>; 3], pub white: V3 }

impl Model {
    /// `vin(ch, v)` — фактическое значение на входе панели (с учётом загруженной VCGT).
    pub fn build(meas: &[Meas], vin: &dyn Fn(usize, f64) -> f64) -> Option<Model> {
        let get = |c: [u8; 3]| meas.iter().find(|m| m.rgb == c).map(|m| m.xyz);
        let k = get([0, 0, 0]).unwrap_or([0.0; 3]);
        let sub = |v: V3| [v[0] - k[0], v[1] - k[1], v[2] - k[2]];
        let (r, g, b) = (sub(get([255, 0, 0])?), sub(get([0, 255, 0])?), sub(get([0, 0, 255])?));
        let m = cols(r, g, b);
        let mi = inv(&m)?;
        let mut cs: [Vec<(f64, f64)>; 3] = Default::default();
        for x in meas.iter().filter(|x| x.rgb[0] == x.rgb[1] && x.rgb[1] == x.rgb[2]) {
            let c = mul(&mi, sub(x.xyz));
            let v = x.rgb[0] as f64 / 255.0;
            for ch in 0..3 { cs[ch].push((vin(ch, v), if x.rgb[0] == 0 { 0.0 } else { c[ch] })) }
        }
        let curves = cs.map(mono);
        Some(Model { m, black: k, white: get([255; 3])?, curves })
    }
    pub fn forward(&self, rgb: [f64; 3]) -> V3 {
        let c = [0, 1, 2].map(|i| interp(&self.curves[i], rgb[i]));
        let x = mul(&self.m, c);
        [0, 1, 2].map(|i| x[i] + self.black[i])
    }
    /// Вход панели, дающий в канале значение c.
    pub fn inverse(&self, ch: usize, c: f64) -> f64 {
        let sw: Vec<(f64, f64)> = self.curves[ch].iter().map(|&(a, b)| (b, a)).collect();
        interp(&sw, c).clamp(0.0, 1.0)
    }
    pub fn max_c(&self, ch: usize) -> f64 { self.curves[ch].last().map(|p| p.1).unwrap_or(1.0) }
}

/// Сдвиг белой точки (визуальная доводка): warm>0 теплее, tint>0 в зелень.
pub fn white_shift(white: V3, warm: f64, tint: f64) -> M3 {
    let xy = xyz_to_xy(white);
    let nxy = [xy[0] + warm * 0.002 - tint * 0.001, xy[1] + warm * 0.0015 + tint * 0.002];
    bradford(xyz_to_xy_unit(xy), xyz_to_xy_unit(nxy))
}
fn xyz_to_xy_unit(xy: [f64; 2]) -> V3 { xy_to_xyz(xy, 1.0) }

/// Цель: XYZ эталона для уровня серого v (линейная интерполяция по серой шкале эталона).
pub fn ref_gray(reference: &[Meas], v: f64) -> V3 {
    let g: Vec<&Meas> = { let mut g: Vec<&Meas> = reference.iter().filter(|m| m.rgb[0] == m.rgb[1] && m.rgb[1] == m.rgb[2]).collect(); g.sort_by_key(|m| m.rgb[0]); g };
    let pts: Vec<f64> = g.iter().map(|m| m.rgb[0] as f64 / 255.0).collect();
    [0, 1, 2].map(|i| interp(&pts.iter().zip(g.iter()).map(|(p, m)| (*p, m.xyz[i])).collect::<Vec<_>>(), v))
}

/// Масштаб яркости s ≤ 1: чтобы белый эталона был достижим на целевом.
pub fn lum_scale(native: &Model, ref_white: V3, shift: &M3) -> f64 {
    let c = mul(&inv_or_id(&native.m), mul(shift, ref_white));
    let mut s: f64 = 1.0;
    for ch in 0..3 { if c[ch] > 0.0 { s = s.min(native.max_c(ch) / c[ch]) } }
    s
}

/// Новая VCGT: model — измерения цели (с текущей VCGT), s — масштаб, shift — сдвиг белого.
pub fn compute_vcgt(reference: &[Meas], model: &Model, s: f64, shift: &M3) -> Vcgt {
    let mi = inv_or_id(&model.m);
    let mut out = [[0u16; 256]; 3];
    for i in 0..256 {
        let v = i as f64 / 255.0;
        let tgt = mul(shift, ref_gray(reference, v)).map(|x| x * s);
        let c = mul(&mi, [0, 1, 2].map(|k| tgt[k] - model.black[k]));
        for ch in 0..3 { out[ch][i] = (model.inverse(ch, c[ch].max(0.0)) * 65535.0).round() as u16 }
    }
    for ch in 0..3 { for i in 1..256 { if out[ch][i] < out[ch][i - 1] { out[ch][i] = out[ch][i - 1] } } }
    out
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct Verdict { pub mean: f64, pub p95: f64, pub max: f64, pub gray_mean: f64, pub white_de: f64, pub lum_ratio: f64, pub rows: Vec<([u8; 3], V3, V3, f64)> }
impl Verdict {
    pub fn grade(&self) -> &'static str {
        if self.mean <= 1.0 && self.max <= 3.0 { crate::i18n::tr("Отлично", "Excellent") } else if self.mean <= 2.0 && self.max <= 4.0 { crate::i18n::tr("Хорошо", "Good") } else { crate::i18n::tr("Требует внимания", "Needs attention") }
    }
}
/// Сравнение цели с эталоном (эталон масштабируется на s).
/// Ожидаемый XYZ патча rgb на цели: эталон × s, со сдвигом белой точки shift.
/// Серые, которых нет в наборе эталона, интерполируются по шкале серого эталона.
pub fn ref_expect(reference: &[Meas], rgb: [u8; 3], s: f64, shift: &M3) -> Option<V3> {
    let x = reference.iter().find(|r| r.rgb == rgb).map(|r| r.xyz)
        .or_else(|| (rgb[0] == rgb[1] && rgb[1] == rgb[2]).then(|| ref_gray(reference, rgb[0] as f64 / 255.0)))?;
    Some(mul(shift, x).map(|v| v * s))
}

pub fn verify(reference: &[Meas], target: &[Meas], s: f64) -> Verdict { verify_shift(reference, target, s, &ID3) }
const ID3: M3 = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
/// Проверка с учётом сдвига белой точки (ползунки «теплее/холоднее», «оттенок»).
pub fn verify_shift(reference: &[Meas], target: &[Meas], s: f64, shift: &M3) -> Verdict {
    let rw = ref_expect(reference, [255; 3], s, shift).unwrap_or(D65.map(|x| x * s));
    let mut rows = vec![];
    let mut gr = vec![];
    for t in target {
        if let Some(rx) = ref_expect(reference, t.rgb, s, shift) {
            let d = de_xyz(rx, t.xyz, rw);
            if t.rgb[0] == t.rgb[1] && t.rgb[1] == t.rgb[2] && t.rgb[0] >= 32 { gr.push(d) }
            rows.push((t.rgb, rx, t.xyz, d));
        }
    }
    let mut ds: Vec<f64> = rows.iter().map(|r| r.3).collect();
    ds.sort_by(|a, b| a.total_cmp(b));
    let n = ds.len().max(1) as f64;
    let tw = target.iter().find(|m| m.rgb == [255; 3]).map(|m| m.xyz).unwrap_or(rw);
    Verdict {
        mean: ds.iter().sum::<f64>() / n,
        p95: ds.get((ds.len().saturating_sub(1) as f64 * 0.95).round() as usize).copied().unwrap_or(0.0),
        max: ds.last().copied().unwrap_or(0.0),
        gray_mean: if gr.is_empty() { 0.0 } else { gr.iter().sum::<f64>() / gr.len() as f64 },
        white_de: de_xyz(rw, tw, rw),
        lum_ratio: tw[1] / rw[1].max(1e-9),
        rows,
    }
}

/// Синтетический эталон «идеальный sRGB»: основные sRGB, D65, гамма 2.2, белый yw кд/м², контраст 1000:1.
pub fn synth_reference(set: &[[u8; 3]], yw: f64) -> Vec<Meas> {
    let k = xy_to_xyz(D65_XY, yw / 1000.0);
    set.iter().map(|&rgb| { let t = truth_xyz(rgb, SRGB, 2.2, yw - k[1]); let x = [0, 1, 2].map(|i| t[i] + k[i]); Meas { rgb, raw: x, xyz: x } }).collect()
}

/// Ручная доводка поверх автоматической подгонки.
/// Кривые (gain/lift/gamma/black/white) действуют на весь экран через VCGT;
/// оттенки и насыщенность основных цветов (hue/sat) — только в 3D LUT.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Manual {
    /// Баланс в светах R/G/B (1 = без изменений).
    pub gain: [f64; 3],
    /// Баланс в тенях R/G/B (подъём чёрного по каналу, 0…0.1).
    pub lift: [f64; 3],
    /// Контраст средних тонов: >1 — темнее середина, <1 — светлее.
    pub gamma: f64,
    /// Общий подъём чёрного (0…0.1).
    pub black: f64,
    /// Яркость белого (0.5…1).
    pub white: f64,
    /// Сдвиг оттенка, градусы, для R, Y, G, C, B, M.
    pub hue: [f64; 6],
    /// Насыщенность, множитель−1, для R, Y, G, C, B, M.
    pub sat: [f64; 6],
}
impl Default for Manual {
    fn default() -> Self { Manual { gain: [1.0; 3], lift: [0.0; 3], gamma: 1.0, black: 0.0, white: 1.0, hue: [0.0; 6], sat: [0.0; 6] } }
}
impl Manual { pub fn curves_default(&self) -> bool { self.gain == [1.0; 3] && self.lift == [0.0; 3] && self.gamma == 1.0 && self.black == 0.0 && self.white == 1.0 } }

/// Применить ручные кривые к VCGT: y = lo + (hi − lo) · base(x)^γ.
pub fn apply_manual(v: &Vcgt, m: &Manual) -> Vcgt {
    let mut o = *v;
    for ch in 0..3 {
        let lo = (m.black + m.lift[ch]).clamp(0.0, 0.3);
        let hi = (m.white * m.gain[ch]).clamp(lo + 0.05, 1.0);
        for i in 0..256 {
            let y = v[ch][i] as f64 / 65535.0;
            o[ch][i] = ((lo + (hi - lo) * y.powf(m.gamma.clamp(0.5, 2.0))) * 65535.0).round().clamp(0.0, 65535.0) as u16;
        }
        for i in 1..256 { if o[ch][i] < o[ch][i - 1] { o[ch][i] = o[ch][i - 1] } }
    }
    o
}

/// Сдвиг оттенка/насыщенности основных и вторичных цветов (для 3D LUT). rgb в 0…1.
pub fn hue_adjust(rgb: [f64; 3], m: &Manual) -> [f64; 3] {
    if m.hue == [0.0; 6] && m.sat == [0.0; 6] { return rgb }
    let [r, g, b] = rgb;
    let (mx, mn) = (r.max(g).max(b), r.min(g).min(b));
    let c = mx - mn;
    if c < 1e-6 { return rgb }
    let mut h = if mx == r { 60.0 * ((g - b) / c).rem_euclid(6.0) } else if mx == g { 60.0 * ((b - r) / c + 2.0) } else { 60.0 * ((r - g) / c + 4.0) };
    let mut s = c / mx;
    // треугольные веса вокруг 0/60/120/180/240/300°
    let w = |k: usize| { let d = ((h - 60.0 * k as f64 + 180.0).rem_euclid(360.0) - 180.0).abs(); (1.0 - d / 60.0).max(0.0) };
    let (mut dh, mut ds) = (0.0, 0.0);
    for k in 0..6 { let wk = w(k); dh += wk * m.hue[k]; ds += wk * m.sat[k]; }
    h = (h + dh).rem_euclid(360.0);
    s = (s * (1.0 + ds)).clamp(0.0, 1.0);
    let v = mx;
    let cc = v * s;
    let x = cc * (1.0 - ((h / 60.0).rem_euclid(2.0) - 1.0).abs());
    let (r1, g1, b1) = match (h / 60.0) as i32 { 0 => (cc, x, 0.0), 1 => (x, cc, 0.0), 2 => (0.0, cc, x), 3 => (0.0, x, cc), 4 => (x, 0.0, cc), _ => (cc, 0.0, x) };
    let k = v - cc;
    [r1 + k, g1 + k, b1 + k]
}

/// Насколько основные цвета цели отличаются от эталона: макс. Δxy по R/G/B.
/// Насколько цели не хватает охвата: для каждого основного цвета эталона — нужный цели RGB;
/// отрицательная доля значит, что этот цвет эталона вне охвата цели. 0 — охват цели покрывает эталон.
pub fn gamut_shortfall(reference: &Model, target: &Model) -> f64 {
    let Some(ti) = inv(&target.m) else { return 1.0 };
    let a = mm(&ti, &reference.m);
    (0..3).map(|j| { let col = [a[0][j], a[1][j], a[2][j]]; let mx = col.iter().cloned().fold(1e-9, f64::max); col.iter().map(|v| (-v / mx).max(0.0)).fold(0.0, f64::max) }).fold(0.0, f64::max)
}
pub fn primaries_gap(reference: &Model, target: &Model) -> f64 {
    (0..3).map(|i| {
        let a = xyz_to_xy([reference.m[0][i], reference.m[1][i], reference.m[2][i]]);
        let b = xyz_to_xy([target.m[0][i], target.m[1][i], target.m[2][i]]);
        (a[0] - b[0]).hypot(a[1] - b[1])
    }).fold(0.0, f64::max)
}

#[cfg(test)]
mod gamut_t {
    use super::*;
    fn model(p: [[f64; 2]; 3]) -> Model { Model { m: rgb_to_xyz_matrix(p, D65_XY).map(|r| r.map(|x| x * 100.0)), black: [0.0; 3], curves: Default::default(), white: [95.0, 100.0, 108.9] } }
    #[test]
    fn wider_vs_narrower() {
        let r = model(SRGB);
        assert!(gamut_shortfall(&r, &model(P3)) < 0.005);
        assert!(gamut_shortfall(&r, &model([[0.60, 0.34], [0.33, 0.55], [0.16, 0.10]])) > 0.05);
    }
}

#[cfg(test)]
mod manual_t {
    use super::*;
    #[test]
    fn manual_curves() {
        let id = vcgt_identity();
        assert_eq!(apply_manual(&id, &Manual::default()), id);
        let m = Manual { black: 0.05, white: 0.8, ..Default::default() };
        let v = apply_manual(&id, &m);
        assert!((v[0][0] as f64 / 65535.0 - 0.05).abs() < 1e-3 && (v[1][255] as f64 / 65535.0 - 0.8).abs() < 1e-3);
        let g = Manual { gain: [0.9, 1.0, 1.0], ..Default::default() };
        assert!(apply_manual(&id, &g)[0][255] < 60000);
    }
    #[test]
    fn hue_shift() {
        let d = Manual::default();
        assert_eq!(hue_adjust([0.2, 0.3, 0.9], &d), [0.2, 0.3, 0.9]);
        // синий → в сторону голубого (+оттенок у B уменьшает угол к 180°)
        let m = Manual { hue: [0.0, 0.0, 0.0, 0.0, -20.0, 0.0], ..Default::default() };
        let o = hue_adjust([0.0, 0.0, 1.0], &m);
        assert!(o[1] > 0.2 && o[0] < 0.01 && (o[2] - 1.0).abs() < 1e-9, "{o:?}");
        // серый не меняется
        assert_eq!(hue_adjust([0.5, 0.5, 0.5], &m), [0.5, 0.5, 0.5]);
    }
}

/// Подгонка охвата (Windows MHC2). Возвращает матрицу A «линейный RGB приложения → линейный RGB панели»,
/// при которой цель с текущими кривыми воспроизводит цвета эталона: A = Mt⁻¹ · s · Mref.
/// target — модель цели, измеренная с загруженной VCGT; reference — модель эталона.
pub fn gamut_matrix(reference: &Model, target: &Model, s: f64) -> Option<M3> {
    let a = mm(&inv(&target.m)?, &reference.m.map(|r| r.map(|x| x * s)));
    // белый должен остаться белым и не выйти за 1
    let w = mul(&a, [1.0; 3]);
    let k = w.iter().cloned().fold(0.0, f64::max).max(1e-9);
    Some(if k > 1.0 { a.map(|r| r.map(|x| x / k)) } else { a })
}
/// Матрица для тега MHC2 (XYZ→XYZ): M = S · A · S⁻¹, S = sRGB→XYZ. Windows применяет S⁻¹·M·S к линейному sRGB.
pub fn mhc2_matrix(a: &M3) -> M3 {
    let s = rgb_to_xyz_matrix(SRGB, D65_XY);
    mm(&mm(&s, a), &inv_or_id(&s))
}
pub fn transpose(m: &M3) -> M3 { [0, 1, 2].map(|i| [0, 1, 2].map(|j| m[j][i])) }
fn srgb_dec(v: f64) -> f64 { if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) } }
fn srgb_enc(v: f64) -> f64 { let v = v.clamp(0.0, 1.0); if v <= 0.0031308 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 } }
/// Как Windows применит матрицу MHC2 к цвету rgb (0…255) — для проверки и демо-режима.
pub fn apply_mhc2(m: &M3, rgb: [u8; 3]) -> [u8; 3] {
    let s = rgb_to_xyz_matrix(SRGB, D65_XY);
    let lin = rgb.map(|c| srgb_dec(c as f64 / 255.0));
    let o = mul(&inv_or_id(&s), mul(m, mul(&s, lin)));
    o.map(|v| (srgb_enc(v) * 255.0).round() as u8)
}
