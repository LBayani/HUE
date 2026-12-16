//! Наборы патчей, виртуальный дисплей и виртуальный датчик (MockBackend).
use crate::color::*;
use crate::fit::{vcgt_at, Vcgt};

pub fn patchset(name: &str) -> Vec<[u8; 3]> {
    let lv = |n: usize| (0..n).map(move |i| ((i * 255) as f64 / (n - 1) as f64).round() as u8);
    let mut v: Vec<[u8; 3]> = vec![];
    let prim = |v: &mut Vec<[u8; 3]>, steps: &[u8]| for &s in steps {
        for c in [[s, 0, 0], [0, s, 0], [0, 0, s], [s, s, 0], [s, 0, s], [0, s, s]] { v.push(c) }
    };
    match name {
        "sensorcal" => { // быстрый набор для калибровки датчика: без чёрного и синего (вес 0)
            return vec![[255; 3], [223; 3], [191; 3], [160; 3], [128; 3], [96; 3], [64; 3], [255, 0, 0], [0, 255, 0], [128, 0, 0], [0, 128, 0],
                [0, 255, 255], [255, 0, 255], [255, 255, 0], [194, 150, 130], [115, 82, 68], [98, 122, 157], [214, 126, 44]];
        }
        "quick" => { v.extend(lv(11).map(|g| [g; 3])); prim(&mut v, &[128, 255]); }
        "verify" => {
            v.extend([[255; 3], [0; 3], [255, 0, 0], [0, 255, 0], [0, 0, 255]]);
            v.extend([40u8, 90, 150, 210].map(|g| [g; 3]));
            v.extend([[115, 82, 68], [194, 150, 130], [98, 122, 157], [87, 108, 67], [133, 128, 177], [103, 189, 170],
                [214, 126, 44], [80, 91, 166], [193, 90, 99], [94, 60, 108], [157, 188, 64], [224, 163, 46],
                [56, 61, 150], [70, 148, 73], [175, 54, 60], [231, 199, 31], [187, 86, 149], [8, 133, 161],
                [230, 180, 160], [200, 140, 110], [150, 100, 70], [120, 200, 230], [230, 120, 200], [180, 230, 120]]);
        }
        "asus36" => {
            v.extend(lv(8).map(|g| [g; 3]));
            prim(&mut v, &[64, 128, 191, 255]);
            v.sort_by_key(|c| (c[0] != c[1] || c[1] != c[2]) as u8);
        }
        _ => { // standard
            v.extend(lv(21).map(|g| [g; 3]));
            prim(&mut v, &[64, 128, 191, 255]);
            v.extend(patchset("verify").into_iter().skip(9));
        }
    }
    let mut seen = std::collections::HashSet::new();
    v.retain(|c| seen.insert(*c));
    for need in [[0, 0, 0], [255, 255, 255], [255, 0, 0], [0, 255, 0], [0, 0, 255]] {
        if !v.contains(&need) { v.push(need) }
    }
    v
}
/// Набор серой шкалы для итераций подгонки.
pub fn gray_ramp(n: usize) -> Vec<[u8; 3]> {
    let mut v: Vec<[u8; 3]> = (0..n).map(|i| [((i * 255) as f64 / (n - 1) as f64).round() as u8; 3]).collect();
    v.extend([[255, 0, 0], [0, 255, 0], [0, 0, 255]]);
    v
}

/// Виртуальный дисплей: основные (абсолютные XYZ), гамма по каналам, чёрный.
#[derive(Clone, Debug)]
pub struct VDisplay { pub m: M3, pub gamma: V3, pub black: V3 }
impl VDisplay {
    pub fn new(prim: [[f64; 2]; 3], white: [f64; 2], yw: f64, gamma: V3, black_y: f64) -> Self {
        let m = rgb_to_xyz_matrix(prim, white).map(|r| r.map(|x| x * yw));
        VDisplay { m, gamma, black: xy_to_xyz(white, black_y) }
    }
    pub fn reference() -> Self { Self::new(SRGB, D65_XY, 120.0, [2.16; 3], 0.12) }
    #[allow(clippy::approx_constant)] // 0.318 — координата белой точки, а не 1/π
    pub fn sample(i: usize) -> Self {
        let p = [[0.655, 0.335], [0.31, 0.62], [0.152, 0.055]];
        let w = [[0.305, 0.325], [0.318, 0.335], [0.300, 0.318]][i % 3];
        Self::new(p, w, 150.0 + 30.0 * i as f64, [2.35, 2.25, 2.1], 0.2)
    }
    pub fn show(&self, rgb: [u8; 3], vcgt: &Vcgt) -> V3 { self.show_g(rgb, vcgt, [1.0; 3]) }
    /// С учётом усиления каналов в меню монитора (R/G/B gain по DDC), 1.0 — заводское.
    pub fn show_g(&self, rgb: [u8; 3], vcgt: &Vcgt, g: [f64; 3]) -> V3 {
        let c = [0, 1, 2].map(|i| g[i] * vcgt_at(vcgt, i, rgb[i] as f64 / 255.0).powf(self.gamma[i]));
        let x = mul(&self.m, c);
        [0, 1, 2].map(|i| x[i] + self.black[i])
    }
}
/// Виртуальный датчик со «старением»: raw = E·XYZ + шум.
pub struct VSensor { pub err: M3, pub noise: f64, seed: u64 }
impl VSensor {
    pub fn aged() -> Self { VSensor { err: [[1.04, 0.03, -0.02], [0.01, 0.98, 0.015], [-0.01, 0.04, 1.09]], noise: 0.0, seed: 7 } }
    pub fn read(&mut self, xyz: V3) -> V3 {
        let r = mul(&self.err, xyz);
        r.map(|v| {
            self.seed = self.seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            let u = ((self.seed >> 33) as f64 / (1u64 << 31) as f64) - 0.5;
            v * (1.0 + u * self.noise)
        })
    }
}
