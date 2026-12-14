//! HTML-отчёт о подгонке.
use crate::fit::Verdict;
fn sw(x: crate::color::V3, w: f64) -> String {
    let m = crate::color::inv(&crate::color::rgb_to_xyz_matrix(crate::color::SRGB, crate::color::D65_XY)).unwrap();
    let l = crate::color::mul(&m, x.map(|v| v / w));
    let c = l.map(|v| (v.clamp(0.0, 1.0).powf(1.0 / 2.2) * 255.0) as u8);
    format!("<span style='display:inline-block;width:28px;height:16px;background:rgb({},{},{})'></span>", c[0], c[1], c[2])
}
pub fn html(title: &str, v: &Verdict, notes: &[String]) -> String {
    let w = v.rows.iter().find(|r| r.0 == [255; 3]).map(|r| r.1[1]).unwrap_or(100.0);
    let mut s = format!("<!doctype html><meta charset=utf-8><title>{title}</title><body style='font:14px sans-serif;background:#222;color:#ddd'><h2>{title}</h2>\
<p>Оценка: <b>{}</b> · средний ΔE2000 {:.2} · 95% {:.2} · макс {:.2} · серая шкала {:.2} · белый {:.2} · яркость {:.0}% эталона</p><ul>",
        v.grade(), v.mean, v.p95, v.max, v.gray_mean, v.white_de, v.lum_ratio * 100.0);
    for n in notes { s += &format!("<li>{n}</li>") }
    s += "</ul><table cellpadding=3><tr><th>RGB</th><th>Эталон</th><th>Цель</th><th>Y эталона</th><th>Y цели</th><th>ΔE2000</th></tr>";
    for (rgb, r, t, d) in &v.rows {
        s += &format!("<tr><td>{:?}</td><td>{}</td><td>{}</td><td>{:.2}</td><td>{:.2}</td><td style='color:{}'>{:.2}</td></tr>",
            rgb, sw(*r, w), sw(*t, w), r[1], t[1], if *d > 3.0 { "#f66" } else if *d > 1.5 { "#fc6" } else { "#8d8" }, d);
    }
    s + "</table></body>"
}
