//! OTLP export: runs in its own process because it sets OTEL_* env vars.
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::{mpsc, Arc, Mutex};
use std::time::Duration;

fn serve_once_loop(l: TcpListener, tx: mpsc::Sender<String>, seen: Arc<Mutex<Vec<String>>>) {
    for mut s in l.incoming().flatten() {
        let mut r = BufReader::new(s.try_clone().unwrap());
        let (mut len, mut line, mut path) = (0usize, String::new(), String::new());
        r.read_line(&mut path).ok();
        let mut hdrs = String::new();
        loop {
            line.clear();
            if r.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                break;
            }
            hdrs.push_str(&line.to_lowercase());
            if let Some(v) = line.to_lowercase().strip_prefix("content-length:") {
                len = v.trim().parse().unwrap_or(0);
            }
        }
        let mut body = vec![0u8; len];
        r.read_exact(&mut body).ok();
        let body = String::from_utf8_lossy(&body).to_string();
        if path.contains("/v1/traces") {
            let _ = tx.send(body);
        } else {
            seen.lock().unwrap().push(hdrs); // upstream app: record request headers
        }
        let _ = s.write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\nconnection: close\r\n\r\n{}");
    }
}

#[test]
fn spans_exported_and_traceparent_propagated() {
    let col = TcpListener::bind("127.0.0.1:0").unwrap();
    let col_addr = col.local_addr().unwrap();
    let up = TcpListener::bind("127.0.0.1:0").unwrap();
    let up_addr = up.local_addr().unwrap();
    let (tx, rx) = mpsc::channel();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let (tx2, seen2) = (tx.clone(), seen.clone());
    std::thread::spawn(move || serve_once_loop(col, tx, Arc::new(Mutex::new(vec![]))));
    std::thread::spawn(move || serve_once_loop(up, tx2, seen2));
    std::env::set_var("OTEL_EXPORTER_OTLP_ENDPOINT", format!("http://{col_addr}"));

    let (port, admin) = (
        TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port(),
        TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port(),
    );
    let dir = tempfile::tempdir().unwrap();
    let cfg = dir.path().join("g.yaml");
    std::fs::write(&cfg, format!("listen: {{http: \"127.0.0.1:{port}\"}}\nadmin: {{listen: \"127.0.0.1:{admin}\"}}\nupstreams:\n  - {{name: u, endpoints: [\"{up_addr}\"]}}\nroutes:\n  - {{name: web, match: {{path_prefix: /}}, upstream: u}}\n")).unwrap();
    let p = cfg.to_str().unwrap().to_string();
    std::thread::spawn(move || gateway_core::build_server(&p).unwrap().run_forever());
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .build()
        .into();
    let tp = "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01";
    let mut ok = false;
    for _ in 0..50 {
        if let Ok(r) = agent
            .get(&format!("http://127.0.0.1:{port}/x"))
            .header("traceparent", tp)
            .call()
        {
            if r.status() == 200 {
                ok = true;
                break;
            }
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    assert!(ok, "gateway up");
    let body = rx
        .recv_timeout(Duration::from_secs(10))
        .expect("OTLP export received");
    assert!(
        body.contains("resourceSpans") && body.contains("4bf92f3577b34da6a3ce929d0e0e4736"),
        "{body}"
    );
    assert!(
        body.contains("00f067aa0ba902b7"),
        "parent span id kept: {body}"
    );
    assert!(body.contains("\"http.route\""), "{body}");
    let h = seen.lock().unwrap().join("\n");
    assert!(
        h.contains("traceparent: 00-4bf92f3577b34da6a3ce929d0e0e4736-"),
        "propagated upstream: {h}"
    );
    assert!(
        !h.contains("00f067aa0ba902b7-01"),
        "gateway uses its own span id: {h}"
    );
}
