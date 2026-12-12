//! Sample upstream for the compose demo. One image, behaviour by path:
//!   /healthz -> ok, /sse -> 5 server-sent events, WebSocket upgrade -> echo, other -> "<NAME>: <path>".
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::time::Duration;

fn main() {
    let name = std::env::var("NAME").unwrap_or_else(|_| "upstream".into());
    let port = std::env::var("PORT").unwrap_or_else(|_| "8000".into());
    let l = TcpListener::bind(format!("0.0.0.0:{port}")).expect("bind");
    println!("{name} listening on :{port}");
    for s in l.incoming().flatten() {
        let name = name.clone();
        std::thread::spawn(move || handle(s, &name));
    }
}

fn handle(mut s: TcpStream, name: &str) {
    let mut peek = [0u8; 2048];
    let n = s.peek(&mut peek).unwrap_or(0);
    if String::from_utf8_lossy(&peek[..n])
        .to_lowercase()
        .contains("upgrade: websocket")
    {
        if let Ok(mut ws) = tungstenite::accept(s) {
            while let Ok(m) = ws.read() {
                if (m.is_text() || m.is_binary()) && ws.send(m).is_err() {
                    break;
                }
            }
        }
        return;
    }
    let Ok(clone) = s.try_clone() else { return };
    let mut r = BufReader::new(clone);
    let mut line = String::new();
    if r.read_line(&mut line).is_err() {
        return;
    }
    let path = line.split(' ').nth(1).unwrap_or("/").to_string();
    let mut l = String::new();
    while r.read_line(&mut l).unwrap_or(0) > 0 && l != "\r\n" {
        l.clear();
    }
    if path == "/sse" {
        let _ = s.write_all(b"HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncache-control: no-cache\r\ntransfer-encoding: chunked\r\nconnection: close\r\n\r\n");
        for i in 0..5 {
            let ev = format!("data: {name} tick {i}\n\n");
            if s.write_all(format!("{:x}\r\n{ev}\r\n", ev.len()).as_bytes()).is_err() {
                return;
            }
            let _ = s.flush();
            std::thread::sleep(Duration::from_secs(1));
        }
        let _ = s.write_all(b"0\r\n\r\n");
        return;
    }
    let body = if path == "/healthz" { "ok".to_string() } else { format!("{name}: {path}\n") };
    let _ = write!(
        s,
        "HTTP/1.1 200 OK\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
        body.len()
    );
}
