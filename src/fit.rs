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
    p.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap());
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
    let c = mul(&inv(&native.m).unwrap(), mul(shift, ref_white));
    let mut s: f64 = 1.0;
    for ch in 0..3 { if c[ch] > 0.0 { s = s.min(native.max_c(ch) / c[ch]) } }
    s
}

/// Новая VCGT: model — измерения цели (с текущей VCGT), s — масштаб, shift — сдвиг белого.
pub fn compute_vcgt(reference: &[Meas], model: &Model, s: f64, shift: &M3) -> Vcgt {
    let mi = inv(&model.m).unwrap();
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
pub fn verify(reference: &[Meas], target: &[Meas], s: f64) -> Verdict {
    let rw = reference.iter().find(|m| m.rgb == [255; 3]).map(|m| m.xyz).unwrap_or(D65).map(|x| x * s);
    let mut rows = vec![];
    let mut gr = vec![];
    for t in target {
        if let Some(r) = reference.iter().find(|r| r.rgb == t.rgb) {
            let rx = r.xyz.map(|x| x * s);
            let d = de_xyz(rx, t.xyz, rw);
            if t.rgb[0] == t.rgb[1] && t.rgb[1] == t.rgb[2] && t.rgb[0] >= 32 { gr.push(d) }
            rows.push((t.rgb, rx, t.xyz, d));
        }
    }
    let mut ds: Vec<f64> = rows.iter().map(|r| r.3).collect();
    ds.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let n = ds.len().max(1) as f64;
    let tw = target.iter().find(|m| m.rgb == [255; 3]).map(|m| m.xyz).unwrap_or(rw);
    Verdict {
        mean: ds.iter().sum::<f64>() / n,
        p95: ds.get(((ds.len() as f64) * 0.95) as usize).or(ds.last()).copied().unwrap_or(0.0),
        max: ds.last().copied().unwrap_or(0.0),
        gray_mean: if gr.is_empty() { 0.0 } else { gr.iter().sum::<f64>() / gr.len() as f64 },
        white_de: de_xyz(rw, tw, rw),
        lum_ratio: tw[1] / rw[1],
        rows,
    }
}

/// Синтетический эталон «идеальный sRGB»: основные sRGB, D65, гамма 2.2, белый yw кд/м², контраст 1000:1.
pub fn synth_reference(set: &[[u8; 3]], yw: f64) -> Vec<Meas> {
    let k = xy_to_xyz(D65_XY, yw / 1000.0);
    set.iter().map(|&rgb| { let t = truth_xyz(rgb, SRGB, 2.2, yw - k[1]); let x = [0, 1, 2].map(|i| t[i] + k[i]); Meas { rgb, raw: x, xyz: x } }).collect()
}
