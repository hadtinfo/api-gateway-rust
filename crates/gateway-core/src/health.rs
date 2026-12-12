//! Active health checks: TCP connect, or HTTP GET when `health_check_path` is set.
use crate::metrics::Metrics;
use crate::state::{Runtime, UpstreamState};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

pub async fn probe(addr: &str, path: Option<&str>, timeout: Duration) -> bool {
    let fut = async {
        let mut s = TcpStream::connect(addr).await.ok()?;
        let Some(p) = path else { return Some(true) };
        let req = format!("GET {p} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\nUser-Agent: gateway-healthcheck\r\n\r\n");
        s.write_all(req.as_bytes()).await.ok()?;
        let mut buf = [0u8; 64];
        let n = s.read(&mut buf).await.ok()?;
        let head = std::str::from_utf8(&buf[..n]).ok()?;
        let code = head.split(' ').nth(1)?;
        Some(code.starts_with('2') || code.starts_with('3'))
    };
    matches!(tokio::time::timeout(timeout, fut).await, Ok(Some(true)))
}

fn due(u: &UpstreamState) -> bool {
    let mut l = u.last_check.lock().unwrap_or_else(|e| e.into_inner());
    let d = l.is_none_or(|t| t.elapsed() >= Duration::from_secs(u.hc.interval_secs));
    if d {
        *l = Some(Instant::now());
    }
    d
}

/// Probe every upstream whose interval elapsed and publish health gauges.
pub async fn run_due(rt: &Runtime, metrics: &Metrics) {
    for u in rt.upstreams.values() {
        if !due(u) {
            continue;
        }
        let mut hs = Vec::new();
        for (i, ep) in u.endpoints.iter().enumerate() {
            let (ep, path, to) = (
                ep.clone(),
                u.path.clone(),
                Duration::from_secs(u.hc.timeout_secs),
            );
            hs.push((
                i,
                tokio::spawn(async move { probe(&ep, path.as_deref(), to).await }),
            ));
        }
        for (i, h) in hs {
            u.observe(i, h.await.unwrap_or(false));
            metrics
                .upstream_healthy
                .with_label_values(&[&u.name, &u.endpoints[i]])
                .set(u.healthy[i].load(std::sync::atomic::Ordering::Relaxed) as i64);
        }
    }
}

pub type SharedRuntime = Arc<arc_swap::ArcSwap<Runtime>>;
