//! ICC v2 (матрица/шейпер + vcgt), 3D LUT .cube, разбор EDID, CGATS .cal.
use crate::color::*;
use crate::fit::{Model, Vcgt};

fn s15(v: f64) -> [u8; 4] { ((v * 65536.0).round() as i32).to_be_bytes() }
fn xyz_tag(v: V3) -> Vec<u8> { let mut t = b"XYZ \0\0\0\0".to_vec(); for x in v { t.extend(s15(x)) } t }
fn desc_tag(s: &str) -> Vec<u8> {
    let a: Vec<u8> = s.chars().map(|c| if c.is_ascii() { c as u8 } else { b'?' }).collect();
    let mut t = b"desc\0\0\0\0".to_vec();
    t.extend(((a.len() + 1) as u32).to_be_bytes()); t.extend(&a); t.push(0);
    t.extend([0u8; 8]); t.extend([0u8; 3]); t.extend([0u8; 67]); t
}
fn text_tag(s: &str) -> Vec<u8> { let mut t = b"text\0\0\0\0".to_vec(); t.extend(s.bytes()); t.push(0); t }
fn curv_tag(c: &[f64]) -> Vec<u8> {
    let mut t = b"curv\0\0\0\0".to_vec(); t.extend((c.len() as u32).to_be_bytes());
    for v in c { t.extend(((v.clamp(0.0, 1.0) * 65535.0).round() as u16).to_be_bytes()) } t
}
fn vcgt_tag(v: &Vcgt) -> Vec<u8> {
    let mut t = b"vcgt\0\0\0\0".to_vec();
    t.extend(0u32.to_be_bytes()); t.extend(3u16.to_be_bytes()); t.extend(256u16.to_be_bytes()); t.extend(2u16.to_be_bytes());
    for ch in v { for x in ch { t.extend(x.to_be_bytes()) } } t
}

fn sf32_tag(m: &M3) -> Vec<u8> { let mut t = b"sf32\0\0\0\0".to_vec(); for r in m { for x in r { t.extend(s15(*x)) } } t }
/// Дата для заголовка ICC (UTC): год, месяц, день, час, минута, секунда — по 2 байта.
fn icc_date(secs: u64) -> [u8; 12] {
    let days = (secs / 86400) as i64; let tod = secs % 86400;
    // civil_from_days (Howard Hinnant)
    let z = days + 719468; let era = z.div_euclid(146097); let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365; let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153; let d = doy - (153 * mp + 2) / 5 + 1; let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + if m <= 2 { 1 } else { 0 };
    let mut o = [0u8; 12];
    for (i, v) in [y as u64, m as u64, d as u64, tod / 3600, tod % 3600 / 60, tod % 60].iter().enumerate() { o[i * 2..i * 2 + 2].copy_from_slice(&(*v as u16).to_be_bytes()) }
    o
}

/// ICC v2 профиль дисплея. model — измерения в калиброванном состоянии (вход = значения приложения).
pub fn icc(desc: &str, model: &Model, vcgt: &Vcgt) -> Vec<u8> { icc_mhc2(desc, model, vcgt, None) }

/// Тег Microsoft MHC2: матрица XYZ→XYZ (3×4, построчно) + тождественные 1D LUT; мин./пик. яркость.
/// LUT калибровки (кривые VCGT) кладётся сюда же — Windows применяет его после матрицы с высокой точностью.
fn mhc2_tag(m: &M3, min_nits: f64, max_nits: f64, lut: &Vcgt) -> Vec<u8> {
    let n = 256u32; let lsz = 8 + 4 * n;
    let mut t = b"MHC2\0\0\0\0".to_vec();
    t.extend(n.to_be_bytes()); t.extend(s15(min_nits)); t.extend(s15(max_nits));
    for off in [36u32, 84, 84 + lsz, 84 + 2 * lsz] { t.extend(off.to_be_bytes()) }
    for r in m { for x in r { t.extend(s15(*x)) } t.extend(s15(0.0)) }
    for ch in lut { t.extend(b"sf32\0\0\0\0"); for &x in ch { t.extend(s15(x as f64 / 65535.0)) } }
    t
}
/// ICC v2 профиль; mhc2 = Some(матрица) — с тегом MHC2 для аппаратной подгонки охвата в Windows 11.
/// С тегом MHC2 кривые живут только в нём (vcgt — тождественный), иначе Windows может применить их дважды или до матрицы.
pub fn icc_mhc2(desc: &str, model: &Model, vcgt: &Vcgt, mhc2: Option<&M3>) -> Vec<u8> {
    let ident = crate::fit::vcgt_identity();
    let w = model.white;
    let wn = w.map(|x| x / w[1]);
    let ad = bradford(wn, D50);
    let pr: Vec<V3> = (0..3).map(|i| mul(&ad, [model.m[0][i] / w[1], model.m[1][i] / w[1], model.m[2][i] / w[1]])).collect();
    // колоранты нормируются так, чтобы R+G+B давали ровно D50 (иначе в Photoshop/Chrome/LittleCMS сдвинется белый)
    let pm: M3 = [0, 1, 2].map(|r| [pr[0][r], pr[1][r], pr[2][r]]);
    let k = inv(&pm).map(|i| mul(&i, D50)).unwrap_or([1.0; 3]);
    let pr: Vec<V3> = (0..3).map(|i| pr[i].map(|x| x * k[i])).collect();
    let trc = |ch: usize| -> Vec<f64> {
        let mx = model.max_c(ch).max(1e-9);
        (0..256).map(|i| { let mut x = [0.0; 3]; x[ch] = i as f64 / 255.0; let c = model.forward(x);
            (mul(&inv_or_id(&model.m), [0, 1, 2].map(|k| c[k] - model.black[k]))[ch] / mx).clamp(0.0, 1.0) }).collect()
    };
    let tags: Vec<(&[u8; 4], Vec<u8>)> = vec![
        (b"desc", desc_tag(desc)), (b"cprt", text_tag("No copyright, HUE MonitorMatch")),
        (b"wtpt", xyz_tag(wn)), (b"chad", sf32_tag(&ad)), (b"rXYZ", xyz_tag(pr[0])), (b"gXYZ", xyz_tag(pr[1])), (b"bXYZ", xyz_tag(pr[2])),
        (b"rTRC", curv_tag(&trc(0))), (b"gTRC", curv_tag(&trc(1))), (b"bTRC", curv_tag(&trc(2))),
        (b"lumi", xyz_tag([0.0, w[1], 0.0])), (b"vcgt", vcgt_tag(if mhc2.is_some() { &ident } else { vcgt })),
    ];
    let mut tags = tags;
    if let Some(m) = mhc2 { tags.push((b"MHC2", mhc2_tag(m, model.black[1].max(0.01), w[1], vcgt))); }
    let mut off = 128 + 4 + 12 * tags.len();
    let mut dir = (tags.len() as u32).to_be_bytes().to_vec();
    let mut body = vec![];
    for (sig, d) in &tags {
        while !(off + body.len()).is_multiple_of(4) { body.push(0) }
        dir.extend(*sig); dir.extend(((off + body.len()) as u32).to_be_bytes()); dir.extend((d.len() as u32).to_be_bytes());
        body.extend(d);
    }
    off = 128 + dir.len() + body.len();
    let mut h = vec![0u8; 128];
    h[0..4].copy_from_slice(&(off as u32).to_be_bytes());
    h[8..12].copy_from_slice(&[2, 0x10, 0, 0]);
    h[12..16].copy_from_slice(b"mntr"); h[16..20].copy_from_slice(b"RGB "); h[20..24].copy_from_slice(b"XYZ ");
    h[24..36].copy_from_slice(&icc_date(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)));
    h[36..40].copy_from_slice(b"acsp"); h[40..44].copy_from_slice(b"MSFT");
    for (i, x) in D50.iter().enumerate() { h[68 + i * 4..72 + i * 4].copy_from_slice(&s15(*x)) }
    h.extend(dir); h.extend(body); h
}

/// 3D LUT эталон→цель: RGB эталона → RGB цели (вход приложения, VCGT загружена).
pub fn cube(refm: &Model, tgt: &Model, s: f64, n: usize) -> String { cube_m(refm, tgt, s, n, &crate::fit::Manual::default()) }
/// 3D LUT с ручной коррекцией оттенков (применяется к входному цвету).
pub fn cube_m(refm: &Model, tgt: &Model, s: f64, n: usize, man: &crate::fit::Manual) -> String {
    let mi = inv_or_id(&tgt.m);
    let mut o = format!("TITLE \"HUE ref->target\"\nLUT_3D_SIZE {n}\n");
    for b in 0..n { for g in 0..n { for r in 0..n {
        let f = |x: usize| x as f64 / (n - 1) as f64;
        let x = refm.forward(crate::fit::hue_adjust([f(r), f(g), f(b)], man)).map(|v| v * s);
        let c = mul(&mi, [0, 1, 2].map(|k| x[k] - tgt.black[k]));
        let o3 = [0, 1, 2].map(|ch| tgt.inverse(ch, c[ch].max(0.0)));
        o += &format!("{:.6} {:.6} {:.6}\n", o3[0], o3[1], o3[2]);
    } } }
    o
}

/// Калибровочные кривые в формате ArgyllCMS .cal (для dispwin).
pub fn cal(v: &Vcgt) -> String {
    let mut o = String::from("CAL\n\nDESCRIPTOR \"HUE\"\nORIGINATOR \"HUE\"\nDEVICE_CLASS \"DISPLAY\"\nCOLOR_REP \"RGB\"\n\nNUMBER_OF_FIELDS 4\nBEGIN_DATA_FORMAT\nRGB_I RGB_R RGB_G RGB_B\nEND_DATA_FORMAT\n\nNUMBER_OF_SETS 256\nBEGIN_DATA\n");
    for i in 0..256 { o += &format!("{:.7} {:.7} {:.7} {:.7}\n", i as f64 / 255.0, v[0][i] as f64 / 65535.0, v[1][i] as f64 / 65535.0, v[2][i] as f64 / 65535.0) }
    o + "END_DATA\n"
}

#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct Edid { pub mfg: String, pub product: u16, pub serial: u32, pub name: String, pub serial_str: String, pub w_cm: u8, pub h_cm: u8 }
pub fn parse_edid(b: &[u8]) -> Option<Edid> {
    if b.len() < 128 || b[0..8] != [0, 255, 255, 255, 255, 255, 255, 0] { return None }
    let id = u16::from_be_bytes([b[8], b[9]]);
    let mfg: String = [10u16, 5, 0].iter().map(|s| (((id >> s) & 31) as u8 + b'A' - 1) as char).collect();
    let mut e = Edid { mfg, product: u16::from_le_bytes([b[10], b[11]]), serial: u32::from_le_bytes([b[12], b[13], b[14], b[15]]), w_cm: b[21], h_cm: b[22], ..Default::default() };
    for d in 0..4 {
        let o = 54 + d * 18;
        if b[o] == 0 && b[o + 1] == 0 {
            let s: String = b[o + 5..o + 18].iter().take_while(|&&c| c != 0x0a).map(|&c| c as char).collect::<String>().trim().to_string();
            match b[o + 3] { 0xFC => e.name = s, 0xFF => e.serial_str = s, _ => {} }
        }
    }
    Some(e)
}
impl Edid { pub fn id(&self) -> String { format!("{}{:04X}_{}", self.mfg, self.product, if self.serial_str.is_empty() { self.serial.to_string() } else { self.serial_str.clone() }) } }

#[cfg(test)]
mod icc_t {
    use super::*;
    #[test]
    fn date_and_colorants() {
        assert_eq!(&icc_date(1797379200)[..6], &[0x07, 0xEA, 0, 12, 0, 16]); // 2026-12-16
        let m = Model { m: rgb_to_xyz_matrix(SRGB, D65_XY).map(|r| r.map(|x| x * 120.0)), black: [0.1; 3], curves: Default::default(), white: xy_to_xyz(D65_XY, 120.1) };
        let p = icc("t", &m, &crate::fit::vcgt_identity());
        let tag = |sig: &[u8; 4]| { let n = u32::from_be_bytes(p[128..132].try_into().unwrap()) as usize;
            (0..n).map(|i| &p[132 + i * 12..144 + i * 12]).find(|e| &e[..4] == sig).map(|e| u32::from_be_bytes(e[4..8].try_into().unwrap()) as usize).unwrap() };
        let xyz = |o: usize| [0, 1, 2].map(|i| i32::from_be_bytes(p[o + 8 + i * 4..o + 12 + i * 4].try_into().unwrap()) as f64 / 65536.0);
        let sum = [0, 1, 2].map(|i| xyz(tag(b"rXYZ"))[i] + xyz(tag(b"gXYZ"))[i] + xyz(tag(b"bXYZ"))[i]);
        for i in 0..3 { assert!((sum[i] - D50[i]).abs() < 2e-4, "{sum:?}") }
        let wt = xyz(tag(b"wtpt"));
        assert!((wt[0] - 0.9505).abs() < 2e-3 && (wt[1] - 1.0).abs() < 1e-4, "{wt:?}");
        assert!(p.windows(4).any(|w| w == b"chad"));
    }
}
