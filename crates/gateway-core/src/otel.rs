//! Minimal OTLP/HTTP (JSON) trace exporter + W3C `traceparent` propagation.
//! Enabled only when `OTEL_EXPORTER_OTLP_ENDPOINT` is set. Export is best-effort:
//! a bounded queue drops spans when the collector is slow or down (never blocks requests).
use crate::sha256_hex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{sync_channel, Receiver, SyncSender};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub struct SpanData {
    pub trace_id: String,
    pub span_id: String,
    pub parent: Option<String>,
    pub name: String,
    pub start_ns: u64,
    pub end_ns: u64,
    pub method: String,
    pub route: String,
    pub status: u16,
}

pub struct Tracer {
    tx: SyncSender<SpanData>,
    ctr: AtomicU64,
}

pub fn now_ns() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0)
}

/// Parse `00-<32 hex trace>-<16 hex span>-<flags>`.
pub fn parse_traceparent(v: &str) -> Option<(String, String)> {
    let p: Vec<&str> = v.split('-').collect();
    let hex = |s: &str, n: usize| s.len() == n && s.bytes().all(|b| b.is_ascii_hexdigit());
    if p.len() == 4
        && p[0] == "00"
        && hex(p[1], 32)
        && hex(p[2], 16)
        && p[1] != "0".repeat(32)
        && p[2] != "0".repeat(16)
    {
        Some((p[1].to_ascii_lowercase(), p[2].to_ascii_lowercase()))
    } else {
        None
    }
}

impl Tracer {
    pub fn from_env() -> Option<Tracer> {
        let ep = std::env::var("OTEL_EXPORTER_OTLP_ENDPOINT").ok()?;
        let svc = std::env::var("OTEL_SERVICE_NAME").unwrap_or_else(|_| "api-gateway".into());
        let url = format!("{}/v1/traces", ep.trim_end_matches('/'));
        let (tx, rx) = sync_channel(2048);
        std::thread::Builder::new()
            .name("otlp-export".into())
            .spawn(move || export_loop(rx, url, svc))
            .ok()?;
        Some(Tracer {
            tx,
            ctr: AtomicU64::new(0),
        })
    }
    fn rand_hex(&self, n: usize) -> String {
        let c = self.ctr.fetch_add(1, Ordering::Relaxed);
        let mut h = sha256_hex(&format!(
            "{}-{c}-{:?}",
            now_ns(),
            std::thread::current().id()
        ));
        h.truncate(n);
        h
    }
    pub fn new_trace_id(&self) -> String {
        self.rand_hex(32)
    }
    pub fn new_span_id(&self) -> String {
        self.rand_hex(16)
    }
    pub fn record(&self, s: SpanData) {
        let _ = self.tx.try_send(s); // drop on overflow
    }
}

fn attr(k: &str, v: serde_json::Value) -> serde_json::Value {
    serde_json::json!({"key": k, "value": v})
}

fn to_json(spans: &[SpanData], svc: &str) -> serde_json::Value {
    let list: Vec<_> = spans
        .iter()
        .map(|s| {
            let mut o = serde_json::json!({
                "traceId": s.trace_id, "spanId": s.span_id, "name": s.name, "kind": 2,
                "startTimeUnixNano": s.start_ns.to_string(), "endTimeUnixNano": s.end_ns.to_string(),
                "attributes": [
                    attr("http.request.method", serde_json::json!({"stringValue": s.method})),
                    attr("http.route", serde_json::json!({"stringValue": s.route})),
                    attr("http.response.status_code", serde_json::json!({"intValue": s.status.to_string()})),
                ],
                "status": {"code": if s.status >= 500 { 2 } else { 1 }},
            });
            if let Some(p) = &s.parent {
                o["parentSpanId"] = p.clone().into();
            }
            o
        })
        .collect();
    serde_json::json!({"resourceSpans": [{
        "resource": {"attributes": [attr("service.name", serde_json::json!({"stringValue": svc}))]},
        "scopeSpans": [{"scope": {"name": "gateway-core"}, "spans": list}]
    }]})
}

fn export_loop(rx: Receiver<SpanData>, url: String, svc: String) {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(5)))
        .http_status_as_error(false)
        .build()
        .into();
    let mut batch = Vec::new();
    loop {
        match rx.recv_timeout(Duration::from_millis(500)) {
            Ok(s) => batch.push(s),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(_) => return,
        }
        while batch.len() < 200 {
            match rx.try_recv() {
                Ok(s) => batch.push(s),
                Err(_) => break,
            }
        }
        if !batch.is_empty() {
            let body = to_json(&batch, &svc).to_string();
            if let Err(e) = agent
                .post(&url)
                .header("content-type", "application/json")
                .send(body)
            {
                log::warn!("otlp export failed: {e}");
            }
            batch.clear();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn traceparent() {
        let t = "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01";
        assert_eq!(
            parse_traceparent(t),
            Some((
                "4bf92f3577b34da6a3ce929d0e0e4736".into(),
                "00f067aa0ba902b7".into()
            ))
        );
        assert!(parse_traceparent("garbage").is_none());
        assert!(parse_traceparent(&format!("00-{}-00f067aa0ba902b7-01", "0".repeat(32))).is_none());
    }
}
