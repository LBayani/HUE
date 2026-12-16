//! HTML-отчёт о подгонке.
use crate::fit::Verdict;
fn sw(x: crate::color::V3, w: f64) -> String {
    let m = crate::color::inv(&crate::color::rgb_to_xyz_matrix(crate::color::SRGB, crate::color::D65_XY)).unwrap();
    let l = crate::color::mul(&m, x.map(|v| v / w));
    let c = l.map(|v| (v.clamp(0.0, 1.0).powf(1.0 / 2.2) * 255.0) as u8);
    format!("<span style='display:inline-block;width:28px;height:16px;background:rgb({},{},{})'></span>", c[0], c[1], c[2])
}
/// Экранирование текста для HTML (названия мониторов и заметки приходят извне).
pub fn esc(s: &str) -> String { s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&#39;") }
pub fn html(title: &str, v: &Verdict, notes: &[String]) -> String {
    use crate::i18n::tr;
    let w = v.rows.iter().find(|r| r.0 == [255; 3]).map(|r| r.1[1]).unwrap_or(100.0);
    let t = esc(title);
    let lang = if crate::i18n::en() { "en" } else { "ru" };
    let mut s = format!("<!doctype html><html lang={lang}><meta charset=utf-8><title>{t}</title><body style='font:14px sans-serif;background:#222;color:#ddd'><h2>{t}</h2>\
<p>{} <b>{}</b> · {} ΔE2000 {:.2} · 95% {:.2} · {} {:.2} · {} {:.2} · {} {:.2} · {} {:.0}%</p><ul>",
        tr("Оценка:", "Grade:"), esc(v.grade()), tr("средний", "mean"), v.mean, v.p95, tr("макс", "max"), v.max, tr("серая шкала", "grey scale"), v.gray_mean,
        tr("белый", "white"), v.white_de, tr("яркость от эталона", "luminance vs reference"), v.lum_ratio * 100.0);
    for n in notes { s += &format!("<li>{}</li>", esc(n)) }
    s += &format!("</ul><table cellpadding=3><tr><th>RGB</th><th>{}</th><th>{}</th><th>{}</th><th>{}</th><th>ΔE2000</th></tr>",
        tr("Эталон", "Reference"), tr("Цель", "Target"), tr("Y эталона", "Reference Y"), tr("Y цели", "Target Y"));
    for (rgb, r, t, d) in &v.rows {
        s += &format!("<tr><td>{:?}</td><td>{}</td><td>{}</td><td>{:.2}</td><td>{:.2}</td><td style='color:{}'>{:.2}</td></tr>",
            rgb, sw(*r, w), sw(*t, w), r[1], t[1], if *d > 3.0 { "#f66" } else if *d > 1.5 { "#fc6" } else { "#8d8" }, d);
    }
    s + "</table></body>"
}

#[cfg(test)]
mod t {
    #[test]
    fn escapes() { assert_eq!(super::esc("<b>\"A&B'"), "&lt;b&gt;&quot;A&amp;B&#39;"); }
}
