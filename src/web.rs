//! Веб-эталон: маленький HTTP-сервер в локальной сети. Страница на iPhone / iPad / Mac показывает цвет,
//! который задаёт программа, и сообщает, когда кадр нарисован. Только чтение/показ, без внешних зависимостей.
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream, UdpSocket};
use std::sync::{Arc, Mutex};
use std::time::Instant;

#[derive(Default)]
pub struct WebState { pub rgb: Option<[u8; 3]>, pub seq: u64, pub acked: u64, pub seen: Option<Instant>, pub agent: String, pub msg: String }
impl WebState {
    /// Устройство на связи (опрашивало страницу последние 2 с).
    pub fn online(&self) -> bool { self.seen.map(|t| t.elapsed().as_secs_f64() < 2.0).unwrap_or(false) }
    pub fn set(&mut self, rgb: Option<[u8; 3]>) { if self.rgb != rgb { self.rgb = rgb; self.seq += 1; } }
}

pub struct Web { pub state: Arc<Mutex<WebState>>, pub port: u16 }
impl Web {
    pub fn start(port: u16) -> std::io::Result<Web> {
        let l = TcpListener::bind(("0.0.0.0", port))?;
        let port = l.local_addr()?.port();
        let state: Arc<Mutex<WebState>> = Default::default();
        let st = state.clone();
        std::thread::spawn(move || for s in l.incoming().flatten() { let st = st.clone(); std::thread::spawn(move || { let _ = handle(s, &st); }); });
        Ok(Web { state, port })
    }
    /// Адреса, по которым страницу можно открыть с телефона.
    pub fn urls(&self) -> Vec<String> { lan_ip().into_iter().map(|ip| format!("http://{ip}:{}/", self.port)).collect() }
}

/// IP компьютера в локальной сети (без отправки трафика).
pub fn lan_ip() -> Option<String> {
    let s = UdpSocket::bind("0.0.0.0:0").ok()?;
    s.connect("192.168.1.1:80").ok()?;
    Some(s.local_addr().ok()?.ip().to_string())
}

fn handle(mut s: TcpStream, st: &Mutex<WebState>) -> std::io::Result<()> {
    s.set_read_timeout(Some(std::time::Duration::from_secs(3)))?;
    let mut buf = [0u8; 4096];
    let n = s.read(&mut buf)?;
    let req = String::from_utf8_lossy(&buf[..n]);
    let line = req.lines().next().unwrap_or("");
    let path = line.split_whitespace().nth(1).unwrap_or("/");
    let agent = req.lines().find(|l| l.to_ascii_lowercase().starts_with("user-agent:")).map(|l| l[11..].trim().to_string()).unwrap_or_default();
    let (ct, body) = if path.starts_with("/c") {
        let mut w = st.lock().unwrap();
        w.seen = Some(Instant::now());
        if !agent.is_empty() { w.agent = agent }
        let rgb = w.rgb.map(|c| format!("[{},{},{}]", c[0], c[1], c[2])).unwrap_or("null".into());
        ("application/json", format!("{{\"rgb\":{rgb},\"seq\":{},\"msg\":{:?}}}", w.seq, w.msg))
    } else if let Some(q) = path.strip_prefix("/ack?s=") {
        if let Ok(n) = q.parse::<u64>() { let mut w = st.lock().unwrap(); if n > w.acked { w.acked = n } }
        ("text/plain", "ok".into())
    } else { ("text/html; charset=utf-8", PAGE.to_string()) };
    write!(s, "HTTP/1.1 200 OK\r\nContent-Type: {ct}\r\nCache-Control: no-store\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len())?;
    s.flush()
}

const PAGE: &str = r##"<!doctype html><html lang="ru"><head><meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1,viewport-fit=cover,user-scalable=no">
<meta name="apple-mobile-web-app-capable" content="yes"><meta name="theme-color" content="#202020">
<title>HUE — эталон</title><style>
html,body{margin:0;height:100%;background:#202020;color:#ddd;font:17px -apple-system,system-ui,sans-serif;overflow:hidden;touch-action:none}
#c{position:fixed;inset:0}#t{position:fixed;inset:0;display:flex;flex-direction:column;justify-content:center;padding:28px;gap:10px;text-align:left}
#t b{font-size:22px;color:#fff}#t.h{display:none}</style></head><body><div id="c"></div><div id="t">
<b>HUE — экран-эталон</b>
<div>1. Выключите <b>True Tone</b>, <b>Night Shift</b> и автояркость (на Mac — также «Автоматически регулировать яркость»).</div>
<div>2. Поставьте яркость примерно на 70–80% и не трогайте её до конца.</div>
<div>3. Положите датчик Huey на центр экрана и нажмите «Пуск» в программе на ПК.</div>
<div id="s" style="color:#8d8">Связь с программой есть ✔</div></div>
<script>
let seq=-1,lock=null;
async function wake(){try{lock=await navigator.wakeLock.request('screen')}catch(e){}}
document.addEventListener('visibilitychange',()=>{if(document.visibilityState==='visible')wake()});wake();
document.body.addEventListener('click',()=>{const e=document.documentElement;(e.requestFullscreen||e.webkitRequestFullscreen||(()=>{})).call(e)});
async function tick(){try{const r=await fetch('/c',{cache:'no-store'});const j=await r.json();
 document.getElementById('s').textContent='Связь с программой есть ✔';
 if(j.seq!==seq){seq=j.seq;const t=document.getElementById('t'),c=document.getElementById('c');
  if(j.rgb){c.style.background='rgb('+j.rgb.join(',')+')';t.className='h'}else{c.style.background='#202020';t.className=''}
  requestAnimationFrame(()=>requestAnimationFrame(()=>fetch('/ack?s='+seq,{cache:'no-store'})))}}
 catch(e){document.getElementById('s').textContent='Нет связи с программой…'}
 setTimeout(tick,60)}
tick();
</script></body></html>"##;

#[cfg(test)]
mod t {
    use super::*;
    fn get(port: u16, path: &str) -> String {
        let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
        write!(s, "GET {path} HTTP/1.1\r\nHost: x\r\nUser-Agent: iPhone test\r\n\r\n").unwrap();
        let mut r = String::new(); s.read_to_string(&mut r).unwrap(); r
    }
    #[test]
    fn web_roundtrip() {
        let w = Web::start(0).unwrap();
        assert!(get(w.port, "/").contains("HUE — экран-эталон"));
        assert!(get(w.port, "/c").contains("\"rgb\":null"));
        w.state.lock().unwrap().set(Some([10, 20, 30]));
        let r = get(w.port, "/c");
        assert!(r.contains("\"rgb\":[10,20,30]") && r.contains("\"seq\":1"), "{r}");
        get(w.port, "/ack?s=1");
        let st = w.state.lock().unwrap();
        assert_eq!(st.acked, 1); assert!(st.online()); assert_eq!(st.agent, "iPhone test");
    }
}
