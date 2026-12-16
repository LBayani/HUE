//! Веб-эталон: маленький HTTP-сервер в локальной сети. Страница на iPhone / iPad / Mac показывает цвет,
//! который задаёт программа, и сообщает, когда кадр нарисован. Только чтение/показ, без внешних зависимостей.
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream, UdpSocket};
use std::sync::{Arc, Mutex};
use std::time::Instant;

#[derive(Default)]
pub struct WebState { pub enabled: bool, pub phase: String, pub progress: f32, pub used: bool, pub rgb: Option<[u8; 3]>, pub seq: u64, pub acked: u64, pub seen: Option<Instant>, pub agent: String, pub msg: String }
impl WebState {
    /// Устройство на связи (опрашивало страницу последние 2 с).
    pub fn online(&self) -> bool { self.seen.map(|t| t.elapsed().as_secs_f64() < 2.0).unwrap_or(false) }
    pub fn set(&mut self, rgb: Option<[u8; 3]>) {
        if rgb.is_some() { self.used = true }
        if self.rgb != rgb { self.rgb = rgb; self.seq += 1; } }
    /// Этап для страницы: idle / wait / measure / done / stopped.
    pub fn phase(&mut self, p: &str) { if self.phase != p { self.phase = p.into(); self.seq += 1; } }
}

pub struct Web { pub state: Arc<Mutex<WebState>>, pub port: u16 }
impl Web {
    pub fn start(port: u16) -> std::io::Result<Web> {
        let l = TcpListener::bind(("0.0.0.0", port))?;
        let port = l.local_addr()?.port();
        let state: Arc<Mutex<WebState>> = Arc::new(Mutex::new(WebState { enabled: true, phase: "idle".into(), ..Default::default() }));
        // страница опрашивает /c ~17 раз в секунду: обслуживаем пулом из 4 потоков, а не новым потоком на запрос
        let (tx, rx) = std::sync::mpsc::channel::<TcpStream>();
        let rx = Arc::new(Mutex::new(rx));
        for _ in 0..4 {
            let (rx, st) = (rx.clone(), state.clone());
            std::thread::spawn(move || loop {
                let s = match rx.lock() { Ok(r) => match r.recv() { Ok(s) => s, Err(_) => return }, Err(_) => return };
                let _ = handle(s, &st);
            });
        }
        std::thread::spawn(move || for s in l.incoming().flatten() { if tx.send(s).is_err() { return } });
        Ok(Web { state, port })
    }
    /// Адреса, по которым страницу можно открыть с телефона.
    pub fn urls(&self) -> Vec<String> { lan_ips().into_iter().map(|ip| format!("http://{ip}:{}/", self.port)).collect() }
}

/// IP компьютера в локальной сети (без отправки трафика): маршрут к типичным адресам домашних сетей.
/// Порядок: 192.168.x, 10.x, остальные; 172.16–31 (WSL2, Hyper-V, Docker) — только если других нет.
pub fn lan_ips() -> Vec<String> {
    let mut v: Vec<std::net::Ipv4Addr> = vec![];
    for probe in ["192.168.0.1:80", "192.168.1.1:80", "10.0.0.1:80", "172.16.0.1:80", "1.1.1.1:80"] {
        let Ok(s) = UdpSocket::bind("0.0.0.0:0") else { continue };
        if s.connect(probe).is_err() { continue }
        if let Ok(std::net::SocketAddr::V4(a)) = s.local_addr() { let ip = *a.ip(); if !ip.is_loopback() && !ip.is_unspecified() && !v.contains(&ip) { v.push(ip) } }
    }
    let rank = |ip: &std::net::Ipv4Addr| { let o = ip.octets(); match o { [192, 168, ..] => 0, [10, ..] => 1, [172, b, ..] if (16..32).contains(&b) => 3, _ => 2 } };
    v.sort_by_key(rank);
    if v.iter().any(|ip| rank(ip) < 3) { v.retain(|ip| rank(ip) < 3) }
    v.into_iter().map(|ip| ip.to_string()).collect()
}
pub fn lan_ip() -> Option<String> { lan_ips().into_iter().next() }

fn handle(mut s: TcpStream, st: &Mutex<WebState>) -> std::io::Result<()> {
    s.set_read_timeout(Some(std::time::Duration::from_secs(3)))?;
    // читаем заголовки целиком: запрос может прийти несколькими пакетами
    let mut buf = vec![]; let mut chunk = [0u8; 2048];
    while !buf.windows(4).any(|w| w == b"\r\n\r\n") && buf.len() < 16384 { let n = s.read(&mut chunk)?; if n == 0 { break } buf.extend_from_slice(&chunk[..n]); }
    let req = String::from_utf8_lossy(&buf);
    let line = req.lines().next().unwrap_or("");
    let path = line.split_whitespace().nth(1).unwrap_or("/");
    let agent = req.lines().find(|l| l.to_ascii_lowercase().starts_with("user-agent:")).map(|l| l[11..].trim().to_string()).unwrap_or_default();
    let (ct, body) = if path.starts_with("/c") {
        let mut w = st.lock().unwrap();
        w.seen = Some(Instant::now());
        if !agent.is_empty() { w.agent = agent }
        let rgb = w.rgb.map(|c| format!("[{},{},{}]", c[0], c[1], c[2])).unwrap_or("null".into());
        let ph = if w.enabled { w.phase.clone() } else { "off".into() };
        ("application/json", format!("{{\"rgb\":{rgb},\"seq\":{},\"phase\":{:?},\"progress\":{:.3},\"lang\":{:?}}}", w.seq, ph, w.progress, if crate::i18n::en() { "en" } else { "ru" }))
    } else if let Some(q) = path.strip_prefix("/ack?s=") {
        // подтверждать можно только уже показанные кадры
        if let Ok(n) = q.parse::<u64>() { let mut w = st.lock().unwrap(); if n > w.acked && n <= w.seq { w.acked = n } }
        ("text/plain", "ok".into())
    } else if let Some(f) = path.strip_prefix("/f/") {
        // шрифты IBM Plex (OFL) — раздаём сами: у телефона в локальной сети может не быть интернета
        let data: &[u8] = match f { "sans.woff2" => include_bytes!("../assets/fonts/PlexSans-Regular.woff2"), "sans-sb.woff2" => include_bytes!("../assets/fonts/PlexSans-SemiBold.woff2"),
            "mono.woff2" => include_bytes!("../assets/fonts/PlexMono-Regular.woff2"), _ => b"" };
        write!(s, "HTTP/1.1 200 OK\r\nContent-Type: font/woff2\r\nCache-Control: max-age=86400\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", data.len())?;
        s.write_all(data)?;
        return s.flush();
    } else { ("text/html; charset=utf-8", PAGE.to_string()) };
    write!(s, "HTTP/1.1 200 OK\r\nContent-Type: {ct}\r\nCache-Control: no-store\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len())?;
    s.flush()
}

const PAGE: &str = include_str!("web_page.html");

#[cfg(test)]
mod t {
    use super::*;
    fn get(port: u16, path: &str) -> String {
        for _ in 0..10 {
            let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
            if write!(s, "GET {path} HTTP/1.1\r\nHost: x\r\nUser-Agent: iPhone test\r\n\r\n").is_err() { continue }
            let mut r = String::new(); let _ = s.read_to_string(&mut r);
            if !r.is_empty() { return r }
        }
        panic!("no response")
    }
    #[test]
    fn web_roundtrip() {
        let w = Web::start(0).unwrap();
        assert!(get(w.port, "/").contains("id=\"target\""));
        assert!(get(w.port, "/c").contains("\"rgb\":null"));
        w.state.lock().unwrap().set(Some([10, 20, 30]));
        let r = get(w.port, "/c");
        assert!(r.contains("\"rgb\":[10,20,30]") && r.contains("\"phase\":\"idle\""), "{r}");
        get(w.port, "/ack?s=1");
        let st = w.state.lock().unwrap();
        assert_eq!(st.acked, 1); assert!(st.online()); assert_eq!(st.agent, "iPhone test");
    }
}
