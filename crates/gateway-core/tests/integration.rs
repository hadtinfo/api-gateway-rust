//! End-to-end tests: in-process upstreams + the real Pingora gateway on ephemeral ports.
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

static SERIAL: Mutex<()> = Mutex::new(());
fn serial() -> MutexGuard<'static, ()> {
    SERIAL.lock().unwrap_or_else(|e| e.into_inner())
}

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

// ---------- sample upstream (HTTP / WS echo / SSE) ----------
struct Upstream {
    addr: String,
    stop: Arc<AtomicBool>,
}
impl Upstream {
    fn spawn(name: &'static str) -> Upstream {
        Self::spawn_with(move |path, head| match path {
            "/healthz" => (200, "ok".to_string()),
            "/headers" => (200, head.to_string()),
            _ => (200, format!("{name}:{path}")),
        })
    }
    fn spawn_with<F>(f: F) -> Upstream
    where
        F: Fn(&str, &str) -> (u16, String) + Send + Sync + 'static,
    {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        l.set_nonblocking(true).unwrap();
        let addr = l.local_addr().unwrap().to_string();
        let stop = Arc::new(AtomicBool::new(false));
        let (st, f) = (stop.clone(), Arc::new(f));
        std::thread::spawn(move || {
            while !st.load(Ordering::Relaxed) {
                match l.accept() {
                    Ok((s, _)) => {
                        let f = f.clone();
                        std::thread::spawn(move || handle(s, &*f));
                    }
                    Err(_) => std::thread::sleep(Duration::from_millis(20)),
                }
            }
            // listener dropped here: connections are refused afterwards
        });
        Upstream { addr, stop }
    }
    fn kill(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

fn handle<F: Fn(&str, &str) -> (u16, String)>(mut s: TcpStream, f: &F) {
    s.set_nonblocking(false).ok();
    let mut peek = [0u8; 2048];
    let n = s.peek(&mut peek).unwrap_or(0);
    let head_txt = String::from_utf8_lossy(&peek[..n]).to_lowercase();
    if head_txt.contains("upgrade: websocket") {
        if let Ok(mut ws) = tungstenite::accept(s) {
            while let Ok(m) = ws.read() {
                if (m.is_text() || m.is_binary()) && ws.send(m).is_err() {
                    break;
                }
            }
        }
        return;
    }
    let mut r = BufReader::new(s.try_clone().unwrap());
    let mut line = String::new();
    r.read_line(&mut line).ok();
    let path = line.split(' ').nth(1).unwrap_or("/").to_string();
    let mut head = String::new();
    loop {
        let mut l = String::new();
        if r.read_line(&mut l).unwrap_or(0) == 0 || l == "\r\n" {
            break;
        }
        head.push_str(&l.to_lowercase());
    }
    if path == "/sse" {
        let _ = s.write_all(b"HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncache-control: no-cache\r\ntransfer-encoding: chunked\r\nconnection: close\r\n\r\n");
        for i in 0..4 {
            let ev = format!("data: {i}\n\n");
            let _ = s.write_all(format!("{:x}\r\n{ev}\r\n", ev.len()).as_bytes());
            let _ = s.flush();
            std::thread::sleep(Duration::from_millis(300));
        }
        let _ = s.write_all(b"0\r\n\r\n");
        return;
    }
    if path == "/slow" {
        std::thread::sleep(Duration::from_millis(2500));
    }
    let (code, body) = f(path.split('?').next().unwrap(), &head);
    let _ = write!(
        s,
        "HTTP/1.1 {code} X\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
        body.len()
    );
}

// ---------- gateway harness ----------
struct Gw {
    port: u16,
    admin: u16,
    cfg: std::path::PathBuf,
    _dir: tempfile::TempDir,
}
fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .http_status_as_error(false)
        .timeout_global(Some(Duration::from_secs(10)))
        .build()
        .into()
}
fn write_atomic(path: &std::path::Path, s: &str) {
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, s).unwrap();
    std::fs::rename(&tmp, path).unwrap();
}
impl Gw {
    /// `body` is the YAML after the generated listen/admin header.
    fn start(body: impl Fn(u16) -> String) -> Gw {
        let (port, admin) = (free_port(), free_port());
        let dir = tempfile::tempdir().unwrap();
        let cfg = dir.path().join("gw.yaml");
        std::fs::write(&cfg, Gw::full(port, admin, &body(port))).unwrap();
        let p = cfg.to_str().unwrap().to_string();
        std::thread::spawn(move || {
            gateway_core::build_server(&p).expect("build").run_forever();
        });
        let gw = Gw {
            port,
            admin,
            cfg,
            _dir: dir,
        };
        let t = Instant::now();
        while agent()
            .get(&format!("http://127.0.0.1:{admin}/healthz"))
            .call()
            .map(|r| r.status() != 200)
            .unwrap_or(true)
        {
            assert!(
                t.elapsed() < Duration::from_secs(15),
                "gateway did not start"
            );
            std::thread::sleep(Duration::from_millis(100));
        }
        gw
    }
    fn full(port: u16, admin: u16, body: &str) -> String {
        format!("listen: {{http: \"127.0.0.1:{port}\"}}\nadmin: {{listen: \"127.0.0.1:{admin}\"}}\n{body}")
    }
    fn set_config(&self, body: &str) {
        write_atomic(&self.cfg, &Gw::full(self.port, self.admin, body));
    }
    fn get(&self, path: &str) -> (u16, String) {
        self.get_h(path, &[])
    }
    fn get_h(&self, path: &str, h: &[(&str, &str)]) -> (u16, String) {
        let mut r = agent().get(&format!("http://127.0.0.1:{}{path}", self.port));
        for (k, v) in h {
            r = r.header(*k, *v);
        }
        match r.call() {
            Ok(mut resp) => (
                resp.status().as_u16(),
                resp.body_mut().read_to_string().unwrap_or_default(),
            ),
            Err(e) => (0, e.to_string()),
        }
    }
    fn metrics(&self) -> String {
        agent()
            .get(&format!("http://127.0.0.1:{}/metrics", self.admin))
            .call()
            .unwrap()
            .body_mut()
            .read_to_string()
            .unwrap()
    }
}
fn wait_until(secs: u64, mut f: impl FnMut() -> bool) -> bool {
    let t = Instant::now();
    while t.elapsed() < Duration::from_secs(secs) {
        if f() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    false
}
fn ups(name: &str, eps: &[&Upstream], extra: &str) -> String {
    let e: Vec<String> = eps.iter().map(|u| format!("\"{}\"", u.addr)).collect();
    format!(
        "  - {{name: {name}, endpoints: [{}] {extra}}}\n",
        e.join(",")
    )
}

// ---------- tests ----------
#[test]
fn routing_host_path_method_header() {
    let _g = serial();
    let (a, b) = (Upstream::spawn("A"), Upstream::spawn("B"));
    let gw = Gw::start(|_| {
        format!(
            "upstreams:\n{}{}routes:\n  - {{name: ra, match: {{path_prefix: /a}}, upstream: ua}}\n  - {{name: rb, match: {{path_prefix: /b, methods: [GET]}}, upstream: ub}}\n  - {{name: rh, match: {{host: special.test, path_prefix: /}}, upstream: ub}}\n  - {{name: rx, match: {{path_prefix: /x, headers: {{x-pick: b}}}}, upstream: ub}}\n",
            ups("ua", &[&a], ""),
            ups("ub", &[&b], "")
        )
    });
    assert_eq!(gw.get("/a/1"), (200, "A:/a/1".into()));
    assert_eq!(gw.get("/b/2"), (200, "B:/b/2".into()));
    assert_eq!(gw.get("/nothing").0, 404);
    assert_eq!(gw.get_h("/zzz", &[("host", "special.test")]).1, "B:/zzz");
    assert_eq!(gw.get_h("/x", &[("x-pick", "b")]).1, "B:/x");
    assert_eq!(gw.get("/x").0, 404);
    let post = agent()
        .post(&format!("http://127.0.0.1:{}/b/2", gw.port))
        .send("")
        .unwrap();
    assert_eq!(post.status().as_u16(), 404, "method restriction");
}

#[test]
fn round_robin_distributes() {
    let _g = serial();
    let (a, b) = (Upstream::spawn("A"), Upstream::spawn("B"));
    let gw = Gw::start(|_| {
        format!(
            "upstreams:\n{}routes:\n  - {{name: r, match: {{path_prefix: /}}, upstream: u}}\n",
            ups("u", &[&a, &b], "")
        )
    });
    let (mut na, mut nb) = (0, 0);
    for _ in 0..10 {
        let b = gw.get("/").1;
        if b.starts_with("A:") {
            na += 1
        } else if b.starts_with("B:") {
            nb += 1
        }
    }
    assert_eq!((na, nb), (5, 5));
}

#[test]
fn least_conn_avoids_busy_backend() {
    let _g = serial();
    let (a, b) = (Upstream::spawn("A"), Upstream::spawn("B"));
    let gw = Gw::start(|_| {
        format!(
            "upstreams:\n{}routes:\n  - {{name: r, match: {{path_prefix: /}}, upstream: u}}\n",
            ups("u", &[&a, &b], ", algorithm: least_conn")
        )
    });
    let port = gw.port;
    let slow = std::thread::spawn(move || {
        agent()
            .get(&format!("http://127.0.0.1:{port}/slow"))
            .call()
            .unwrap()
            .body_mut()
            .read_to_string()
            .unwrap()
    });
    std::thread::sleep(Duration::from_millis(500)); // slow request is in flight on A
    for _ in 0..5 {
        assert!(gw.get("/q").1.starts_with("B:"), "must avoid busy A");
    }
    assert!(slow.join().unwrap().starts_with("A:"));
}

#[test]
fn health_check_removes_dead_backend() {
    let _g = serial();
    let (a, b) = (Upstream::spawn("A"), Upstream::spawn("B"));
    let gw = Gw::start(|_| {
        format!("upstreams:\n{}routes:\n  - {{name: r, match: {{path_prefix: /}}, upstream: u}}\n",
            ups("u", &[&a, &b], ", health_check_path: /healthz, health_check: {interval_secs: 1, timeout_secs: 1, unhealthy_threshold: 1, healthy_threshold: 1}"))
    });
    b.kill();
    let ok = wait_until(10, || (0..6).all(|_| gw.get("/").1.starts_with("A:")));
    assert!(ok, "dead backend must be removed from rotation");
    let m = gw.metrics();
    assert!(m.contains("gateway_upstream_healthy"), "{m}");
}

struct TestKey {
    pem: &'static str,
    x: &'static str,
    y: &'static str,
}
const K1: TestKey = TestKey {
    pem: include_str!("data/test-k1.pem"),
    x: "1T6xs2OGQhfz-S3nSjcJL6Pmh29W0e7D5pM4GPuyBQ4",
    y: "A2FG2Q-U2V72a0JvP9d5ONbPQX6_HtEQndXJzvGH68c",
};
const K2: TestKey = TestKey {
    pem: include_str!("data/test-k2.pem"),
    x: "IL_reqyfbFVtROw1WCSeejZEkTmqztOpT8wyZyefTmw",
    y: "Iz1vHqrO_2drXPj739F8gksEQcAJq5_2QayGU1sNllc",
};
const OTHER: TestKey = TestKey {
    pem: include_str!("data/test-other.pem"),
    x: "ej4SpVKJyW0P8B1I8FOb1pr1rnhcb5cyBoH7O2OmAyI",
    y: "SjkPQI4E6Jt-zZVCLujqqVe3pPY41D_7PuLObOoM3Hg",
};
fn jwk_for(key: &TestKey, kid: &str) -> serde_json::Value {
    serde_json::json!({"kty":"EC","crv":"P-256","x":key.x,"y":key.y,"kid":kid,"alg":"ES256","use":"sig"})
}
fn token(key: &TestKey, kid: &str, exp_off: i64, alg: jsonwebtoken::Algorithm) -> String {
    use jsonwebtoken::{encode, EncodingKey, Header};
    let ek = if alg == jsonwebtoken::Algorithm::HS256 {
        EncodingKey::from_secret(b"secret").unwrap()
    } else {
        EncodingKey::from_ec_pem(key.pem.as_bytes()).unwrap()
    };
    let mut h = Header::new(alg);
    h.kid = Some(kid.into());
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    let claims =
        serde_json::json!({"sub":"alice","exp": now + exp_off,"iss":"test-iss","aud":"gw"});
    encode(&h, &claims, &ek).unwrap()
}
#[test]
fn jwt_valid_invalid_and_rotation() {
    use jsonwebtoken::Algorithm::{ES256, HS256};
    let _g = serial();
    let a = Upstream::spawn("A");
    let (k1, k2, other) = (&K1, &K2, &OTHER);
    let jwks_body = Arc::new(Mutex::new(
        serde_json::json!({"keys":[jwk_for(k1, "k1")]}).to_string(),
    ));
    let jb = jwks_body.clone();
    let jwks = Upstream::spawn_with(move |_, _| (200, jb.lock().unwrap().clone()));
    let gw = Gw::start(|_| {
        format!(
            "jwt: {{issuer: test-iss, audience: gw, jwks_url: \"http://{}/jwks\", jwks_refresh_secs: 5}}\nupstreams:\n{}routes:\n  - {{name: r, match: {{path_prefix: /}}, upstream: u, auth: jwt}}\n",
            jwks.addr,
            ups("u", &[&a], "")
        )
    });
    let bearer = |t: String| format!("Bearer {t}");
    let good = bearer(token(k1, "k1", 600, ES256));
    assert!(
        wait_until(10, || gw.get_h("/", &[("authorization", &good)]).0 == 200),
        "valid JWT accepted once JWKS is loaded"
    );
    assert_eq!(gw.get("/").0, 401, "missing token");
    for (name, t) in [
        ("expired", token(k1, "k1", -600, ES256)),
        ("bad signature", token(other, "k1", 600, ES256)),
        ("wrong alg", token(k1, "k1", 600, HS256)),
        ("unknown kid", token(other, "nope", 600, ES256)),
    ] {
        assert_eq!(
            gw.get_h("/", &[("authorization", &bearer(t))]).0,
            401,
            "{name}"
        );
    }
    assert_eq!(gw.get_h("/", &[("authorization", "Bearer garbage")]).0, 401);
    // key rotation: IdP publishes k2; gateway picks it up without restart
    *jwks_body.lock().unwrap() = serde_json::json!({"keys":[jwk_for(k2, "k2")]}).to_string();
    let t2 = bearer(token(k2, "k2", 600, ES256));
    assert!(
        wait_until(25, || gw.get_h("/", &[("authorization", &t2)]).0 == 200),
        "rotated key accepted"
    );
    assert!(gw.metrics().contains("gateway_auth_failures_total"));
}

#[test]
fn api_key_auth_and_header_stripping() {
    let _g = serial();
    let a = Upstream::spawn("A");
    let hash = gateway_core::sha256_hex("s3cret");
    let gw = Gw::start(|_| {
        format!(
            "upstreams:\n{}consumers:\n  - {{name: bob, api_key_sha256: \"{hash}\"}}\nroutes:\n  - {{name: r, match: {{path_prefix: /}}, upstream: u, auth: api_key}}\n",
            ups("u", &[&a], "")
        )
    });
    assert_eq!(gw.get("/").0, 401);
    assert_eq!(gw.get_h("/", &[("x-api-key", "wrong")]).0, 401);
    let (c, _) = gw.get_h("/", &[("x-api-key", "s3cret")]);
    assert_eq!(c, 200);
    let (_, head) = gw.get_h(
        "/headers",
        &[("x-api-key", "s3cret"), ("x-consumer", "evil")],
    );
    assert!(
        !head.contains("x-api-key"),
        "credential must not reach upstream: {head}"
    );
    assert!(
        head.contains("x-consumer: bob") && !head.contains("evil"),
        "{head}"
    );
}

#[test]
fn rate_limit_returns_429() {
    let _g = serial();
    let a = Upstream::spawn("A");
    let gw = Gw::start(|_| {
        format!("upstreams:\n{}routes:\n  - {{name: r, match: {{path_prefix: /}}, upstream: u, rate_limit: {{rps: 1, burst: 3}}}}\n", ups("u", &[&a], ""))
    });
    let codes: Vec<u16> = (0..5).map(|_| gw.get("/").0).collect();
    assert_eq!(&codes[..3], &[200, 200, 200]);
    assert_eq!(codes[4], 429, "{codes:?}");
    assert!(gw
        .metrics()
        .contains("gateway_rate_limited_total{route=\"r\"}"));
}

#[test]
fn websocket_echo_and_sse_stream() {
    let _g = serial();
    let a = Upstream::spawn("A");
    let gw = Gw::start(|_| {
        format!(
            "upstreams:\n{}routes:\n  - {{name: r, match: {{path_prefix: /}}, upstream: u}}\n",
            ups("u", &[&a], "")
        )
    });
    // WebSocket
    let (mut ws, resp) = tungstenite::connect(format!("ws://127.0.0.1:{}/ws", gw.port)).unwrap();
    assert_eq!(resp.status().as_u16(), 101);
    ws.send(tungstenite::Message::text("hello")).unwrap();
    assert_eq!(ws.read().unwrap().into_text().unwrap().as_str(), "hello");
    ws.send(tungstenite::Message::text("again")).unwrap();
    assert_eq!(ws.read().unwrap().into_text().unwrap().as_str(), "again");
    drop(ws);
    // SSE: first event must arrive long before the stream ends (no buffering)
    let mut s = TcpStream::connect(("127.0.0.1", gw.port)).unwrap();
    s.write_all(
        b"GET /sse HTTP/1.1\r\nhost: x\r\nconnection: close\r\naccept: text/event-stream\r\n\r\n",
    )
    .unwrap();
    let t0 = Instant::now();
    let mut r = BufReader::new(s);
    let mut first = None;
    let mut events = 0;
    let mut line = String::new();
    while r.read_line(&mut line).unwrap_or(0) > 0 {
        if line.starts_with("data:") {
            events += 1;
            first.get_or_insert(t0.elapsed());
        }
        line.clear();
    }
    assert_eq!(events, 4);
    assert!(
        first.unwrap() < Duration::from_millis(700),
        "first event at {:?}",
        first
    );
    assert!(
        t0.elapsed() > Duration::from_millis(900),
        "stream spans time"
    );
}

#[test]
fn metrics_has_request_counter() {
    let _g = serial();
    let a = Upstream::spawn("A");
    let gw = Gw::start(|_| {
        format!(
            "upstreams:\n{}routes:\n  - {{name: web, match: {{path_prefix: /}}, upstream: u}}\n",
            ups("u", &[&a], "")
        )
    });
    gw.get("/");
    gw.get("/");
    assert!(wait_until(3, || gw.metrics().contains(
        "gateway_requests_total{route=\"web\",status=\"200\"} 2"
    )));
}

#[test]
fn hot_reload_changes_route_without_errors_and_keeps_old_on_invalid() {
    let _g = serial();
    let (a, b) = (Upstream::spawn("A"), Upstream::spawn("B"));
    let mk = |u: &Upstream| {
        format!(
            "upstreams:\n{}routes:\n  - {{name: r, match: {{path_prefix: /}}, upstream: u}}\n",
            ups("u", &[u], "")
        )
    };
    let gw = Gw::start(|_| mk(&a));
    assert!(gw.get("/").1.starts_with("A:"));
    let stop = Arc::new(AtomicBool::new(false));
    let (errs, seen_b) = (Arc::new(Mutex::new(0u32)), Arc::new(AtomicBool::new(false)));
    let port = gw.port;
    let (st, er, sb) = (stop.clone(), errs.clone(), seen_b.clone());
    let load = std::thread::spawn(move || {
        while !st.load(Ordering::Relaxed) {
            match agent().get(&format!("http://127.0.0.1:{port}/")).call() {
                Ok(mut r) if r.status() == 200 => {
                    if r.body_mut().read_to_string().unwrap().starts_with("B:") {
                        sb.store(true, Ordering::Relaxed)
                    }
                }
                _ => *er.lock().unwrap() += 1,
            }
        }
    });
    std::thread::sleep(Duration::from_millis(500));
    write_atomic(&gw.cfg, &Gw::full(gw.port, gw.admin, &mk(&b)));
    assert!(
        wait_until(10, || seen_b.load(Ordering::Relaxed)),
        "new route visible"
    );
    // invalid config: old one stays active, error counted
    write_atomic(&gw.cfg, "routes: [{name: x, upstream: missing}]");
    assert!(wait_until(10, || gw
        .metrics()
        .contains("gateway_config_reload_total{result=\"error\"} 1")));
    assert!(gw.get("/").1.starts_with("B:"), "previous good config kept");
    stop.store(true, Ordering::Relaxed);
    load.join().unwrap();
    assert_eq!(*errs.lock().unwrap(), 0, "no request failed during reload");
    gw.set_config(&mk(&a));
    assert!(wait_until(10, || gw.get("/").1.starts_with("A:")));
}
