//! MCP-сервер HUE (Model Context Protocol, транспорт Streamable HTTP, JSON-ответы).
//! Слушает только 127.0.0.1 — из сети недоступен. Для клиентов со stdio — мост `hue.exe --mcp`.
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;
use std::time::Duration;

pub const PORT: u16 = 8766;
pub const PROTOCOL: &str = "2025-06-18";

/// Обработчик вызова инструмента: имя, аргументы → результат (JSON) или текст ошибки.
pub type Handler = Arc<dyn Fn(&str, &Value) -> Result<Value, String> + Send + Sync>;

pub struct Server { pub port: u16 }

impl Server {
    pub fn start(port: u16, tools: Value, h: Handler) -> std::io::Result<Server> {
        let l = TcpListener::bind(("127.0.0.1", port))?;
        let port = l.local_addr()?.port();
        let tools = Arc::new(tools);
        std::thread::spawn(move || {
            for s in l.incoming().flatten() {
                let (t, h) = (tools.clone(), h.clone());
                std::thread::spawn(move || { let _ = serve(s, &t, &h); });
            }
        });
        Ok(Server { port })
    }
}

/// Обработать одно JSON-RPC сообщение. None — уведомление (ответ не нужен).
pub fn rpc(msg: &Value, tools: &Value, h: &Handler) -> Option<Value> {
    let id = msg.get("id").cloned()?;
    let m = msg["method"].as_str().unwrap_or("");
    let ok = |r: Value| Some(json!({"jsonrpc": "2.0", "id": id, "result": r}));
    match m {
        "initialize" => ok(json!({
            "protocolVersion": msg["params"]["protocolVersion"].as_str().unwrap_or(PROTOCOL),
            "capabilities": {"tools": {}},
            "serverInfo": {"name": "hue", "version": env!("CARGO_PKG_VERSION")},
            "instructions": "HUE matches the colour of several monitors to a calibrated reference using a colorimeter. Start with get_status. Long jobs (start_reference, start_match, verify) run in the background: poll get_status until busy=false. When waiting_for_start=true the user must hang the sensor on the named monitor; ask the user, then call press_start. Never assume the sensor position."
        })),
        "ping" => ok(json!({})),
        "tools/list" => ok(json!({"tools": tools})),
        "tools/call" => {
            let name = msg["params"]["name"].as_str().unwrap_or("");
            let args = msg["params"].get("arguments").cloned().unwrap_or(json!({}));
            let (text, err) = match h(name, &args) { Ok(v) => (serde_json::to_string_pretty(&v).unwrap_or_default(), false), Err(e) => (e, true) };
            ok(json!({"content": [{"type": "text", "text": text}], "isError": err}))
        }
        _ => Some(json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32601, "message": format!("method not found: {m}")}})),
    }
}

fn reply(s: &mut TcpStream, code: &str, body: &str) -> std::io::Result<()> {
    write!(s, "HTTP/1.1 {code}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len())
}

fn serve(mut s: TcpStream, tools: &Value, h: &Handler) -> std::io::Result<()> {
    s.set_read_timeout(Some(Duration::from_secs(10)))?;
    let mut r = BufReader::new(s.try_clone()?);
    let mut line = String::new();
    r.read_line(&mut line)?;
    let (mut len, mut origin, mut ctype, mut chunked) = (0usize, None::<String>, String::new(), false);
    loop {
        let mut hl = String::new();
        if r.read_line(&mut hl)? == 0 || hl.trim().is_empty() { break }
        let (k, v) = hl.split_once(':').unwrap_or(("", ""));
        let v = v.trim();
        match k.trim().to_ascii_lowercase().as_str() {
            "content-length" => len = v.parse().unwrap_or(0),
            "origin" => origin = Some(v.to_ascii_lowercase()),
            "content-type" => ctype = v.to_ascii_lowercase(),
            "transfer-encoding" => chunked = v.to_ascii_lowercase().contains("chunked"),
            _ => {}
        }
    }
    // Защита от сайтов в браузере: запросы с чужим Origin (и «null» из песочницы) отклоняются,
    // а Content-Type должен быть application/json — такой запрос браузер не пошлёт без CORS-разрешения.
    if let Some(o) = &origin { if !origin_ok(o) { return reply(&mut s, "403 Forbidden", "{}") } }
    if !line.starts_with("POST /mcp") { return reply(&mut s, "405 Method Not Allowed", "{}") }
    if !ctype.starts_with("application/json") { return reply(&mut s, "415 Unsupported Media Type", "{}") }
    let body = if chunked { read_chunked(&mut r)? } else { let mut b = vec![0; len.min(1 << 20)]; r.read_exact(&mut b)?; b };
    let Ok(msg) = serde_json::from_slice::<Value>(&body) else { return reply(&mut s, "400 Bad Request", r#"{"jsonrpc":"2.0","id":null,"error":{"code":-32700,"message":"parse error"}}"#) };
    let out = if let Some(a) = msg.as_array() { let v: Vec<Value> = a.iter().filter_map(|m| rpc(m, tools, h)).collect(); if v.is_empty() { None } else { Some(Value::Array(v)) } } else { rpc(&msg, tools, h) };
    match out { Some(v) => reply(&mut s, "200 OK", &v.to_string()), None => reply(&mut s, "202 Accepted", "") }
}

/// Разрешены только страницы с этого же компьютера: http(s)://localhost или 127.0.0.1, с портом или без.
pub fn origin_ok(o: &str) -> bool {
    let rest = o.strip_prefix("http://").or_else(|| o.strip_prefix("https://"));
    let Some(rest) = rest else { return false };
    let host = rest.split('/').next().unwrap_or("");
    let host = host.rsplit_once(':').filter(|(_, p)| p.chars().all(|c| c.is_ascii_digit())).map(|(h, _)| h).unwrap_or(host);
    matches!(host, "localhost" | "127.0.0.1" | "[::1]")
}
fn read_chunked(r: &mut impl BufRead) -> std::io::Result<Vec<u8>> {
    let mut out = vec![];
    loop {
        let mut l = String::new();
        r.read_line(&mut l)?;
        let n = usize::from_str_radix(l.trim().split(';').next().unwrap_or("0"), 16).unwrap_or(0);
        if n == 0 || out.len() + n > 1 << 20 { let mut t = String::new(); let _ = r.read_line(&mut t); return Ok(out) }
        let mut b = vec![0; n]; r.read_exact(&mut b)?; out.extend(b);
        let mut crlf = [0u8; 2]; r.read_exact(&mut crlf)?;
    }
}

/// POST одного сообщения на локальный сервер; Ok(None) — 202 без тела.
pub fn post(port: u16, body: &str) -> std::io::Result<Option<String>> {
    let mut s = TcpStream::connect(("127.0.0.1", port))?;
    s.set_read_timeout(Some(Duration::from_secs(600)))?;
    write!(s, "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nAccept: application/json, text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len())?;
    let mut resp = String::new();
    s.read_to_string(&mut resp)?;
    let b = resp.split_once("\r\n\r\n").map(|x| x.1.trim().to_string()).unwrap_or_default();
    Ok(if b.is_empty() { None } else { Some(b) })
}

/// Мост stdio ↔ HTTP: строки JSON-RPC со stdin → сервер HUE → stdout. Если HUE не запущен — запускает его.
pub fn stdio_bridge(port: u16) {
    let stdin = std::io::stdin();
    let mut out = std::io::stdout();
    let mut launched = false;
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() { continue }
        let mut res = post(port, &line);
        if res.is_err() && !launched {
            launched = true;
            if let Ok(exe) = std::env::current_exe() { let _ = std::process::Command::new(exe).args(["--tray", "--mcp-server"]).spawn(); }
            for _ in 0..60 { std::thread::sleep(Duration::from_millis(500)); res = post(port, &line); if res.is_ok() { break } }
        }
        match res {
            Ok(Some(b)) => { let _ = writeln!(out, "{b}"); }
            Ok(None) => {}
            Err(e) => {
                let id = serde_json::from_str::<Value>(&line).ok().and_then(|v| v.get("id").cloned());
                if let Some(id) = id { let _ = writeln!(out, "{}", json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32000, "message": format!("HUE is not running on 127.0.0.1:{port}: {e}")}})); }
            }
        }
        let _ = out.flush();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mcp_roundtrip() {
        let h: Handler = Arc::new(|n, a| if n == "echo" { Ok(a.clone()) } else { Err("no".into()) });
        let s = Server::start(0, json!([{"name": "echo", "inputSchema": {"type": "object"}}]), h).unwrap();
        let init = post(s.port, r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18"}}"#).unwrap().unwrap();
        assert!(init.contains("\"hue\""));
        assert!(post(s.port, r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#).unwrap().is_none());
        let l = post(s.port, r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#).unwrap().unwrap();
        assert!(l.contains("echo"));
        let c: Value = serde_json::from_str(&post(s.port, r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"echo","arguments":{"x":5}}}"#).unwrap().unwrap()).unwrap();
        assert_eq!(c["result"]["isError"], false);
        assert!(c["result"]["content"][0]["text"].as_str().unwrap().contains('5'));
        let e: Value = serde_json::from_str(&post(s.port, r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"x"}}"#).unwrap().unwrap()).unwrap();
        assert_eq!(e["result"]["isError"], true);
        // чужие сайты и неверный тип содержимого отклоняются
        for (o, ct, code) in [("http://localhost.evil.com", "application/json", "403"), ("null", "application/json", "403"), ("http://127.0.0.1:3000", "text/plain", "415"), ("http://localhost:5173", "application/json", "200")] {
            let mut t = TcpStream::connect(("127.0.0.1", s.port)).unwrap();
            let b = r#"{"jsonrpc":"2.0","id":5,"method":"ping"}"#;
            write!(t, "POST /mcp HTTP/1.1\r\nOrigin: {o}\r\nContent-Type: {ct}\r\nContent-Length: {}\r\n\r\n{b}", b.len()).unwrap();
            let mut resp = String::new(); let _ = t.read_to_string(&mut resp);
            assert!(resp.starts_with(&format!("HTTP/1.1 {code}")), "{o}: {resp}");
        }
        // chunked
        let mut t = TcpStream::connect(("127.0.0.1", s.port)).unwrap();
        let b = r#"{"jsonrpc":"2.0","id":6,"method":"ping"}"#;
        write!(t, "POST /mcp HTTP/1.1\r\nContent-Type: application/json\r\nTransfer-Encoding: chunked\r\n\r\n{:x}\r\n{b}\r\n0\r\n\r\n", b.len()).unwrap();
        let mut resp = String::new(); let _ = t.read_to_string(&mut resp);
        assert!(resp.contains("\"id\":6"), "{resp}");
    }
}
