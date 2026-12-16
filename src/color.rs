//! Цветовая математика: XYZ, Lab, ΔE2000, матрицы 3×3, модели пространств.
pub type V3 = [f64; 3];
pub type M3 = [[f64; 3]; 3];

pub const D65: V3 = [0.95047, 1.0, 1.08883];
pub const D50: V3 = [0.96422, 1.0, 0.82521];
pub const SRGB: [[f64; 2]; 3] = [[0.64, 0.33], [0.30, 0.60], [0.15, 0.06]];
pub const P3: [[f64; 2]; 3] = [[0.680, 0.320], [0.265, 0.690], [0.150, 0.060]];
pub const D65_XY: [f64; 2] = [0.3127, 0.3290];

pub fn mul(m: &M3, v: V3) -> V3 {
    [0, 1, 2].map(|i| m[i][0] * v[0] + m[i][1] * v[1] + m[i][2] * v[2])
}
pub fn mm(a: &M3, b: &M3) -> M3 {
    let mut r = [[0.0; 3]; 3];
    for i in 0..3 { for j in 0..3 { for k in 0..3 { r[i][j] += a[i][k] * b[k][j]; } } }
    r
}
pub fn det(m: &M3) -> f64 {
    m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1]) - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0])
        + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0])
}
/// Обратная матрица или единичная, если матрица вырождена (датчик соскользнул, NaN) — без паники.
pub fn inv_or_id(m: &M3) -> M3 { inv(m).unwrap_or([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]) }
pub fn inv(m: &M3) -> Option<M3> {
    let d = det(m);
    if d.abs() < 1e-15 { return None; }
    let c = |a: usize, b: usize, x: usize, y: usize| m[a][b] * m[x][y] - m[a][y] * m[x][b];
    Some([
        [c(1, 1, 2, 2) / d, -c(0, 1, 2, 2) / d, c(0, 1, 1, 2) / d],
        [-c(1, 0, 2, 2) / d, c(0, 0, 2, 2) / d, -c(0, 0, 1, 2) / d],
        [c(1, 0, 2, 1) / d, -c(0, 0, 2, 1) / d, c(0, 0, 1, 1) / d],
    ])
}
pub fn xy_to_xyz(xy: [f64; 2], y: f64) -> V3 {
    [xy[0] * y / xy[1], y, (1.0 - xy[0] - xy[1]) * y / xy[1]]
}
pub fn xyz_to_xy(v: V3) -> [f64; 2] {
    let s = v[0] + v[1] + v[2];
    if s <= 0.0 { D65_XY } else { [v[0] / s, v[1] / s] }
}
/// Матрица RGB(лин.)→XYZ по цветностям основных и белого (Y белого = 1).
pub fn rgb_to_xyz_matrix(prim: [[f64; 2]; 3], white: [f64; 2]) -> M3 {
    let p: M3 = {
        let c: Vec<V3> = prim.iter().map(|&xy| xy_to_xyz(xy, 1.0)).collect();
        [[c[0][0], c[1][0], c[2][0]], [c[0][1], c[1][1], c[2][1]], [c[0][2], c[1][2], c[2][2]]]
    };
    let s = mul(&inv_or_id(&p), xy_to_xyz(white, 1.0));
    [0, 1, 2].map(|i| [p[i][0] * s[0], p[i][1] * s[1], p[i][2] * s[2]])
}
/// Матрица по измеренным XYZ основных цветов (столбцы).
pub fn cols(r: V3, g: V3, b: V3) -> M3 {
    [[r[0], g[0], b[0]], [r[1], g[1], b[1]], [r[2], g[2], b[2]]]
}
fn f_lab(t: f64) -> f64 {
    if t > 216.0 / 24389.0 { t.cbrt() } else { (24389.0 / 27.0 * t + 16.0) / 116.0 }
}
pub fn xyz_to_lab(v: V3, wp: V3) -> V3 {
    let d = |i: usize| if wp[i].abs() < 1e-12 { 1e-12 } else { wp[i] };
    let (fx, fy, fz) = (f_lab(v[0] / d(0)), f_lab(v[1] / d(1)), f_lab(v[2] / d(2)));
    [116.0 * fy - 16.0, 500.0 * (fx - fy), 200.0 * (fy - fz)]
}
/// CIEDE2000 (Sharma 2005).
pub fn de2000(l1: V3, l2: V3) -> f64 {
    use std::f64::consts::PI;
    let (dg, rd) = (180.0 / PI, PI / 180.0);
    let c1 = l1[1].hypot(l1[2]);
    let c2 = l2[1].hypot(l2[2]);
    let cb = (c1 + c2) / 2.0;
    let g = 0.5 * (1.0 - (cb.powi(7) / (cb.powi(7) + 25f64.powi(7))).sqrt());
    let a1 = (1.0 + g) * l1[1];
    let a2 = (1.0 + g) * l2[1];
    let c1p = a1.hypot(l1[2]);
    let c2p = a2.hypot(l2[2]);
    let hp = |b: f64, a: f64| if b == 0.0 && a == 0.0 { 0.0 } else { (b.atan2(a) * dg).rem_euclid(360.0) };
    let h1 = hp(l1[2], a1);
    let h2 = hp(l2[2], a2);
    let dl = l2[0] - l1[0];
    let dc = c2p - c1p;
    let mut dh = h2 - h1;
    if c1p * c2p == 0.0 { dh = 0.0 } else if dh > 180.0 { dh -= 360.0 } else if dh < -180.0 { dh += 360.0 }
    let dhh = 2.0 * (c1p * c2p).sqrt() * (dh / 2.0 * rd).sin();
    let lb = (l1[0] + l2[0]) / 2.0;
    let cbp = (c1p + c2p) / 2.0;
    let hb = if c1p * c2p == 0.0 { h1 + h2 } else if (h1 - h2).abs() <= 180.0 { (h1 + h2) / 2.0 }
        else if h1 + h2 < 360.0 { (h1 + h2 + 360.0) / 2.0 } else { (h1 + h2 - 360.0) / 2.0 };
    let t = 1.0 - 0.17 * ((hb - 30.0) * rd).cos() + 0.24 * ((2.0 * hb) * rd).cos()
        + 0.32 * ((3.0 * hb + 6.0) * rd).cos() - 0.20 * ((4.0 * hb - 63.0) * rd).cos();
    let dth = 30.0 * (-((hb - 275.0) / 25.0).powi(2)).exp();
    let rc = 2.0 * (cbp.powi(7) / (cbp.powi(7) + 25f64.powi(7))).sqrt();
    let sl = 1.0 + 0.015 * (lb - 50.0).powi(2) / (20.0 + (lb - 50.0).powi(2)).sqrt();
    let sc = 1.0 + 0.045 * cbp;
    let sh = 1.0 + 0.015 * cbp * t;
    let rt = -(2.0 * dth * rd).sin() * rc;
    ((dl / sl).powi(2) + (dc / sc).powi(2) + (dhh / sh).powi(2) + rt * (dc / sc) * (dhh / sh)).sqrt()
}
/// ΔE2000 двух абсолютных XYZ относительно белого `wp` (абсолютного).
pub fn de_xyz(a: V3, b: V3, wp: V3) -> f64 {
    de2000(xyz_to_lab(a, wp), xyz_to_lab(b, wp))
}
/// Брэдфорд-адаптация от src к dst.
pub fn bradford(src: V3, dst: V3) -> M3 {
    let b: M3 = [[0.8951, 0.2664, -0.1614], [-0.7502, 1.7135, 0.0367], [0.0389, -0.0685, 1.0296]];
    let (s, d) = (mul(&b, src), mul(&b, dst));
    let dg: M3 = [[d[0] / s[0], 0.0, 0.0], [0.0, d[1] / s[1], 0.0], [0.0, 0.0, d[2] / s[2]]];
    mm(&inv(&b).unwrap(), &mm(&dg, &b))
}
/// Коррелированная цветовая температура (McCamy).
pub fn cct(xy: [f64; 2]) -> f64 {
    let den = 0.1858 - xy[1];
    if den.abs() < 1e-9 { return f64::NAN }
    let n = (xy[0] - 0.3320) / den;
    449.0 * n.powi(3) + 3525.0 * n.powi(2) + 6823.3 * n + 5520.33
}
/// Эффективная гамма по серой шкале: среднее log(Y/Yw)/log(v) для v∈[0.1,0.9].
pub fn eff_gamma(points: &[(f64, f64)], yw: f64, yk: f64) -> f64 {
    let g: Vec<f64> = points.iter().filter(|(v, _)| *v > 0.1 && *v < 0.9)
        .map(|(v, y)| (((y - yk) / (yw - yk)).max(1e-6)).ln() / v.ln()).collect();
    if g.is_empty() { 2.2 } else { g.iter().sum::<f64>() / g.len() as f64 }
}

#[cfg(test)]
mod t {
    use super::*;
    #[test]
    fn de2000_sharma() {
        // Пары из таблицы Sharma et al.
        let cases = [([50.0, 2.6772, -79.7751], [50.0, 0.0, -82.7485], 2.0425),
            ([50.0, 3.1571, -77.2803], [50.0, 0.0, -82.7485], 2.8615),
            ([50.0, -1.3802, -84.2814], [50.0, 0.0, -82.7485], 1.0),
            ([50.0, 2.5, 0.0], [73.0, 25.0, -18.0], 27.1492),
            ([22.7233, 20.0904, -46.694], [23.0331, 14.973, -42.5619], 2.0373)];
        for (a, b, e) in cases { assert!((de2000(a, b) - e).abs() < 1e-3, "{a:?} {}", de2000(a, b)); }
    }
    #[test]
    fn srgb_matrix() {
        let m = rgb_to_xyz_matrix(SRGB, D65_XY);
        assert!((m[0][0] - 0.4124).abs() < 1e-3 && (m[1][1] - 0.7152).abs() < 1e-3);
        let i = inv(&m).unwrap();
        let id = mm(&m, &i);
        assert!((id[0][0] - 1.0).abs() < 1e-9 && id[0][1].abs() < 1e-9);
    }
    #[test]
    fn cct_d65() { assert!((cct(D65_XY) - 6504.0).abs() < 20.0); }
}
