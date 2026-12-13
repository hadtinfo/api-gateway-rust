//! SIGTERM behaviour of the real `gateway` binary (Pingora's run_forever exits the
//! process, so this must be a subprocess test).
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

/// Upstream that answers every request after `delay`.
fn slow_upstream(delay: Duration) -> String {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = l.local_addr().unwrap().to_string();
    std::thread::spawn(move || {
        for s in l.incoming().flatten() {
            std::thread::spawn(move || {
                let mut s = s;
                let mut buf = [0u8; 2048];
                let _ = s.read(&mut buf);
                std::thread::sleep(delay);
                let _ = s.write_all(
                    b"HTTP/1.1 200 OK\r\ncontent-length: 4\r\nconnection: close\r\n\r\nslow",
                );
            });
        }
    });
    addr
}

fn http_get(port: u16, path: &str) -> Option<String> {
    let mut s = TcpStream::connect(("127.0.0.1", port)).ok()?;
    s.set_read_timeout(Some(Duration::from_secs(10))).ok()?;
    write!(
        s,
        "GET {path} HTTP/1.1\r\nhost: t\r\nconnection: close\r\n\r\n"
    )
    .ok()?;
    let mut out = String::new();
    s.read_to_string(&mut out).ok()?;
    Some(out)
}

struct Gw {
    child: Child,
    port: u16,
    _dir: tempfile::TempDir,
}
impl Gw {
    fn start(grace: u64, timeout: u64, upstream: &str) -> Gw {
        let (port, admin) = (free_port(), free_port());
        let dir = tempfile::tempdir().unwrap();
        let cfg = dir.path().join("gw.yaml");
        std::fs::write(
            &cfg,
            format!(
                "listen: {{http: \"127.0.0.1:{port}\"}}\nadmin: {{listen: \"127.0.0.1:{admin}\"}}\n\
                 shutdown: {{grace_period_seconds: {grace}, graceful_shutdown_timeout_seconds: {timeout}}}\n\
                 upstreams: [{{name: u, endpoints: [\"{upstream}\"]}}]\n\
                 routes: [{{name: r, match: {{path_prefix: /}}, upstream: u}}]\n"
            ),
        )
        .unwrap();
        let child = Command::new(env!("CARGO_BIN_EXE_gateway"))
            .args(["run", "--config", cfg.to_str().unwrap()])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let t = Instant::now();
        while !http_get(admin, "/healthz").is_some_and(|r| r.contains("200")) {
            assert!(
                t.elapsed() < Duration::from_secs(20),
                "gateway did not start"
            );
            std::thread::sleep(Duration::from_millis(100));
        }
        Gw {
            child,
            port,
            _dir: dir,
        }
    }
    fn sigterm(&self) {
        let st = Command::new("kill")
            .args(["-TERM", &self.child.id().to_string()])
            .status()
            .unwrap();
        assert!(st.success());
    }
    /// Wait for exit; returns elapsed time since `from`.
    fn wait_exit(&mut self, from: Instant, max: Duration) -> Duration {
        loop {
            if self.child.try_wait().unwrap().is_some() {
                return from.elapsed();
            }
            if from.elapsed() > max {
                let _ = self.child.kill();
                panic!("gateway still running {max:?} after SIGTERM");
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}
impl Drop for Gw {
    fn drop(&mut self) {
        let _ = self.child.kill();
    }
}

#[test]
fn sigterm_completes_inflight_request_and_exits_within_configured_time() {
    let up = slow_upstream(Duration::from_millis(1500));
    let mut gw = Gw::start(3, 2, &up);
    let port = gw.port;
    let req = std::thread::spawn(move || http_get(port, "/x"));
    std::thread::sleep(Duration::from_millis(300));
    let t = Instant::now();
    gw.sigterm();
    let resp = req.join().unwrap().expect("in-flight request failed");
    assert!(
        resp.starts_with("HTTP/1.1 200") && resp.ends_with("slow"),
        "{resp}"
    );
    let took = gw.wait_exit(t, Duration::from_secs(3 + 2 + 5));
    // Pingora sleeps the whole grace period before exiting, then <= timeout.
    assert!(
        took >= Duration::from_millis(2800),
        "exited before grace: {took:?}"
    );
    assert!(
        took <= Duration::from_secs(3 + 2 + 2),
        "exit too slow: {took:?}"
    );
}

#[test]
fn zero_grace_exits_quickly() {
    let up = slow_upstream(Duration::from_millis(10));
    let mut gw = Gw::start(0, 1, &up);
    let t = Instant::now();
    gw.sigterm();
    let took = gw.wait_exit(t, Duration::from_secs(6));
    assert!(took <= Duration::from_secs(3), "exit took {took:?}");
}
