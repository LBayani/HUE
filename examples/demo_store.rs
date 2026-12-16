//! Генерирует демо-данные (эталон + подогнанный широкоохватный монитор) для скриншотов интерфейса.
use hue::{fit::*, sim::*};
fn main() {
    let reference = synth_reference(&patchset("standard"), 120.0);
    let mut d = VDisplay::sample(1);
    d.m = hue::color::rgb_to_xyz_matrix([[0.69, 0.30], [0.22, 0.72], [0.15, 0.045]], hue::color::D65_XY).map(|r| r.map(|x| x * 200.0));
    let id = vcgt_identity();
    let meas = |set: &[[u8; 3]]| -> Vec<Meas> { set.iter().map(|&rgb| { let x = d.show(rgb, &id); Meas { rgb, raw: x, xyz: x } }).collect() };
    let ramp = meas(&gray_ramp(11));
    let fin = meas(&patchset("quick"));
    let gap = primaries_gap(&Model::build(&reference, &|_, x| x).unwrap(), &Model::build(&ramp, &|_, x| x).unwrap());
    let v: Vec<Vec<u16>> = id.iter().map(|c| c.to_vec()).collect();
    let j = serde_json::json!({
        "reference": reference, "ref_id": "sRGB", "ref_date": 1797000000u64, "synth_ref": true, "passport": "demo",
        "patch_mm": 140.0, "delay_ms": 150, "primaries": "sRGB", "iters": 3,
        "targets": { "VIRT1": { "vcgt": v, "backup": v, "scale": 1.0, "ramp_meas": ramp, "ramp_vcgt": v, "warm": 0.0, "tint": 0.0,
            "verdict": null, "icc": "/tmp/HUE_VIRT1.icc", "date": 1797000000u64, "gap": gap, "final_meas": fin } }
    });
    let p = std::env::args().nth(1).unwrap();
    std::fs::create_dir_all(std::path::Path::new(&p).parent().unwrap()).unwrap();
    std::fs::write(&p, serde_json::to_string_pretty(&j).unwrap()).unwrap();
    println!("gap {gap:.3}");
}
