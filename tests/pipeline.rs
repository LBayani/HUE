use hue::{color::*, export::*, fit::*, sim::*};

fn measure(d: &VDisplay, s: &mut VSensor, set: &[[u8; 3]], v: &Vcgt, corr: &M3) -> Vec<Meas> {
    set.iter().map(|&rgb| { let raw = s.read(d.show(rgb, v)); Meas { rgb, raw, xyz: mul(corr, raw) } }).collect()
}
const ID: M3 = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];

#[test]
fn matrix_fit_recovers() {
    let e: M3 = [[1.1, 0.02, 0.0], [0.0, 0.95, 0.03], [0.01, 0.0, 1.2]];
    let pts: Vec<(V3, V3, f64)> = [[1.0, 2.0, 0.5], [0.3, 0.1, 2.0], [2.0, 1.0, 1.0], [0.5, 0.5, 0.1]].iter()
        .map(|&t| (mul(&e, t), t, 1.0)).collect();
    let m = fit_matrix(&pts).unwrap();
    let r = mm(&m, &e);
    for i in 0..3 { for j in 0..3 { assert!((r[i][j] - ID[i][j]).abs() < 1e-9) } }
}

#[test]
fn sensor_calibration_on_reference() {
    let d = VDisplay::reference();
    let mut s = VSensor::aged();
    let m = measure(&d, &mut s, &patchset("sensorcal"), &vcgt_identity(), &ID);
    assert!(m.len() <= 20);
    let f = sensor_calibration(&m, SRGB).unwrap();
    assert!((f.gamma - 2.16).abs() < 0.05, "gamma {}", f.gamma);
    assert!(f.de_after < 0.5 && f.de_before > 2.0, "{} -> {}", f.de_before, f.de_after);
    let r = mm(&f.m, &s.err); // коррекция должна обратить ошибку датчика
    for i in 0..3 { assert!((r[i][i] - 1.0).abs() < 0.03, "{r:?}") }
}

#[test]
fn full_match_converges() {
    let refd = VDisplay::reference();
    let tgt = VDisplay::sample(1);
    let mut s = VSensor::aged();
    s.noise = 0.002;
    let corr = sensor_calibration(&measure(&refd, &mut s, &patchset("standard"), &vcgt_identity(), &ID), SRGB).unwrap().m;
    let reference = measure(&refd, &mut s, &patchset("standard"), &vcgt_identity(), &corr);
    let ramp = gray_ramp(17);
    let lin = vcgt_identity();
    let native = Model::build(&measure(&tgt, &mut s, &ramp, &lin, &corr), &|_, v| v).unwrap();
    let rw = reference.iter().find(|m| m.rgb == [255; 3]).unwrap().xyz;
    let sh = white_shift(rw, 0.0, 0.0);
    let sc = lum_scale(&native, rw, &sh);
    assert!(sc > 0.9 && sc <= 1.0, "scale {sc}");
    let mut v = compute_vcgt(&reference, &native, sc, &sh);
    for _ in 0..3 {
        let cur = v;
        let mdl = Model::build(&measure(&tgt, &mut s, &ramp, &cur, &corr), &|ch, x| vcgt_at(&cur, ch, x)).unwrap();
        v = compute_vcgt(&reference, &mdl, sc, &sh);
    }
    let ver = verify(&reference, &measure(&tgt, &mut s, &patchset("verify"), &v, &corr), sc);
    let gray: Vec<_> = ver.rows.iter().filter(|r| r.0[0] == r.0[1] && r.0[1] == r.0[2]).collect();
    eprintln!("mean {:.2} gray {:.2} white {:.2} max {:.2}", ver.mean, ver.gray_mean, ver.white_de, ver.max);
    assert!(ver.gray_mean < 1.0 && ver.white_de < 1.0, "{gray:?}");
    // ICC + cube
    let fin = Model::build(&measure(&tgt, &mut s, &patchset("standard"), &v, &corr), &|_, x| x).unwrap();
    let p = icc("HUE test", &fin, &v);
    assert_eq!(u32::from_be_bytes([p[0], p[1], p[2], p[3]]) as usize, p.len());
    assert_eq!(&p[36..40], b"acsp");
    assert_eq!(u32::from_be_bytes([p[128], p[129], p[130], p[131]]), 11);
    let refm = Model::build(&reference, &|_, x| x).unwrap();
    let c = cube(&refm, &fin, sc, 9);
    assert_eq!(c.lines().count(), 2 + 729);
    assert!(cal(&v).contains("NUMBER_OF_SETS 256"));
}

#[test]
fn edid_parse() {
    let mut b = vec![0u8; 128];
    b[0..8].copy_from_slice(&[0, 255, 255, 255, 255, 255, 255, 0]);
    b[8..10].copy_from_slice(&[0x06, 0xB3]); // AUS
    b[10..12].copy_from_slice(&0x27A1u16.to_le_bytes());
    b[21] = 60; b[22] = 34;
    b[54 + 3] = 0xFC; b[54 + 5..54 + 14].copy_from_slice(b"PA279CRV\n");
    let e = parse_edid(&b).unwrap();
    assert_eq!(e.mfg, "AUS"); assert_eq!(e.name, "PA279CRV"); assert_eq!(e.w_cm, 60);
}

#[test]
fn synthetic_reference_works_for_matching() {
    let reference = synth_reference(&patchset("standard"), 120.0);
    let w = reference.iter().find(|m| m.rgb == [255; 3]).unwrap().xyz;
    assert!((w[1] - 120.0).abs() < 1e-6 && (cct(xyz_to_xy(w)) - 6504.0).abs() < 30.0);
    let tgt = VDisplay::sample(0);
    let mut s = VSensor::aged(); s.err = ID;
    let ramp = gray_ramp(11);
    let native = Model::build(&measure(&tgt, &mut s, &ramp, &vcgt_identity(), &ID), &|_, v| v).unwrap();
    let sh = white_shift(w, 0.0, 0.0);
    let sc = lum_scale(&native, w, &sh);
    let mut v = compute_vcgt(&reference, &native, sc, &sh);
    for _ in 0..2 { let cur = v; let m = Model::build(&measure(&tgt, &mut s, &ramp, &cur, &ID), &|ch, x| vcgt_at(&cur, ch, x)).unwrap(); v = compute_vcgt(&reference, &m, sc, &sh); }
    let ver = verify(&reference, &measure(&tgt, &mut s, &patchset("verify"), &v, &ID), sc);
    assert!(ver.gray_mean < 1.0 && ver.white_de < 1.0, "gray {} white {}", ver.gray_mean, ver.white_de);
}

#[test]
fn gamut_correction_wide_monitor() {
    // эталон sRGB; цель — широкий охват (как P3+), уже с подогнанными кривыми
    let reference = synth_reference(&patchset("standard"), 120.0);
    let refm = Model::build(&reference, &|_, x| x).unwrap();
    let mut d = VDisplay::new([[0.69, 0.30], [0.22, 0.72], [0.15, 0.045]], D65_XY, 160.0, [2.2; 3], 0.1);
    let mut s = VSensor::aged(); s.err = ID;
    let ramp = gray_ramp(11);
    let native = Model::build(&measure(&d, &mut s, &ramp, &vcgt_identity(), &ID), &|_, v| v).unwrap();
    let rw = reference.iter().find(|m| m.rgb == [255; 3]).unwrap().xyz;
    let sh = white_shift(rw, 0.0, 0.0);
    let sc = lum_scale(&native, rw, &sh);
    let mut v = compute_vcgt(&reference, &native, sc, &sh);
    for _ in 0..2 { let cur = v; let m = Model::build(&measure(&d, &mut s, &ramp, &cur, &ID), &|ch, x| vcgt_at(&cur, ch, x)).unwrap(); v = compute_vcgt(&reference, &m, sc, &sh); }
    let fin = Model::build(&measure(&d, &mut s, &patchset("quick"), &v, &ID), &|_, x| x).unwrap();
    assert!(primaries_gap(&refm, &native) > 0.03);
    let set = [[255u8, 0, 0], [0, 255, 0], [0, 0, 255], [0, 255, 255], [255, 0, 255], [255, 255, 0], [224, 172, 140], [128, 128, 128]];
    let de = |d: &VDisplay, m: Option<&M3>| -> f64 {
        set.iter().map(|&c| { let c2 = m.map(|m| apply_mhc2(m, c)).unwrap_or(c);
            let r = reference.iter().find(|x| x.rgb == c).map(|x| x.xyz).unwrap_or_else(|| refm.forward(c.map(|v| v as f64 / 255.0)));
            de_xyz(r.map(|x| x * sc), d.show(c2, &v), rw.map(|x| x * sc)) }).sum::<f64>() / set.len() as f64
    };
    let before = de(&d, None);
    let a = gamut_matrix(&refm, &fin, sc).unwrap();
    let m = mhc2_matrix(&a);
    let after = de(&d, Some(&m));
    let wrong = de(&d, Some(&transpose(&m)));
    eprintln!("gamut ΔE before {before:.2} after {after:.2} transposed {wrong:.2}");
    assert!(before > 4.0 && after < 2.0 && after < before / 3.0, "before {before} after {after}");
    // ICC с тегом MHC2 собирается и имеет 12 тегов
    let p = icc_mhc2("t", &fin, &v, Some(&m));
    assert_eq!(u32::from_be_bytes([p[128], p[129], p[130], p[131]]), 12);
    assert!(p.windows(4).any(|w| w == b"MHC2") && p.windows(4).filter(|w| *w == b"sf32").count() == 3);
    // в MHC2 лежат кривые, vcgt — тождественный
    let i = p.windows(8).position(|w| w == b"MHC2\0\0\0\0").unwrap();
    assert_eq!(u32::from_be_bytes(p[i + 8..i + 12].try_into().unwrap()), 256);
    let l = i + 84 + 8 + 4 * 255; let last = u32::from_be_bytes(p[l..l + 4].try_into().unwrap()) as f64 / 65536.0;
    assert!((last - v[0][255] as f64 / 65535.0).abs() < 1e-3);
    d.black = [0.0; 3];
}
