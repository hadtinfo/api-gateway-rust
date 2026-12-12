//! Prometheus metrics. Labels are bounded: route *name* only, never raw paths.
use prometheus::{
    Encoder, Histogram, HistogramOpts, IntCounterVec, IntGauge, Opts, Registry, TextEncoder,
};

pub struct Metrics {
    pub registry: Registry,
    pub requests: IntCounterVec,
    pub duration: Histogram,
    pub rate_limited: IntCounterVec,
    pub auth_failures: IntCounterVec,
    pub reloads: IntCounterVec,
    pub active: IntGauge,
    pub upstream_healthy: prometheus::IntGaugeVec,
}

impl Metrics {
    pub fn new() -> Self {
        let r = Registry::new();
        let requests = IntCounterVec::new(
            Opts::new("gateway_requests_total", "Requests by route and status"),
            &["route", "status"],
        )
        .unwrap();
        let duration = Histogram::with_opts(HistogramOpts::new(
            "gateway_request_duration_seconds",
            "Request duration",
        ))
        .unwrap();
        let rate_limited = IntCounterVec::new(
            Opts::new("gateway_rate_limited_total", "Rejected by rate limit"),
            &["route"],
        )
        .unwrap();
        let auth_failures = IntCounterVec::new(
            Opts::new("gateway_auth_failures_total", "Authentication failures"),
            &["route"],
        )
        .unwrap();
        let reloads = IntCounterVec::new(
            Opts::new("gateway_config_reload_total", "Config reloads"),
            &["result"],
        )
        .unwrap();
        let active = IntGauge::new("gateway_active_requests", "In-flight requests").unwrap();
        let upstream_healthy = prometheus::IntGaugeVec::new(
            Opts::new("gateway_upstream_healthy", "1 if endpoint healthy"),
            &["upstream", "endpoint"],
        )
        .unwrap();
        r.register(Box::new(requests.clone())).unwrap();
        r.register(Box::new(duration.clone())).unwrap();
        r.register(Box::new(rate_limited.clone())).unwrap();
        r.register(Box::new(auth_failures.clone())).unwrap();
        r.register(Box::new(reloads.clone())).unwrap();
        r.register(Box::new(active.clone())).unwrap();
        r.register(Box::new(upstream_healthy.clone())).unwrap();
        Self {
            registry: r,
            requests,
            duration,
            rate_limited,
            auth_failures,
            reloads,
            active,
            upstream_healthy,
        }
    }
    pub fn render(&self) -> Vec<u8> {
        let mut buf = Vec::new();
        let _ = TextEncoder::new().encode(&self.registry.gather(), &mut buf);
        buf
    }
}

impl Default for Metrics {
    fn default() -> Self {
        Self::new()
    }
}
