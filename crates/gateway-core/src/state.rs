//! Immutable runtime snapshot built from a `Config`; swapped atomically on reload.
use crate::auth::Jwks;
use crate::{least_conn, sha256_hex, RateLimiter, RoundRobin};
use gateway_config::{Algorithm, Config, HealthCheck, RouteTable};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

pub struct UpstreamState {
    pub name: String,
    pub algo: Algorithm,
    pub endpoints: Vec<String>,
    pub path: Option<String>,
    pub hc: HealthCheck,
    pub healthy: Vec<AtomicBool>,
    pub inflight: Vec<AtomicUsize>,
    pub streak: Vec<AtomicU32>, // consecutive results opposite to current state
    pub last_check: Mutex<Option<Instant>>,
    rr: RoundRobin,
}

impl UpstreamState {
    fn new(u: &gateway_config::Upstream) -> Self {
        let n = u.endpoints.len();
        Self {
            name: u.name.clone(),
            algo: u.algorithm,
            endpoints: u.endpoints.clone(),
            path: u.health_check_path.clone(),
            hc: u.health_check.clone(),
            healthy: (0..n).map(|_| AtomicBool::new(true)).collect(),
            inflight: (0..n).map(|_| AtomicUsize::new(0)).collect(),
            streak: (0..n).map(|_| AtomicU32::new(0)).collect(),
            last_check: Mutex::new(None),
            rr: RoundRobin::new(),
        }
    }
    fn same(&self, u: &gateway_config::Upstream) -> bool {
        self.algo == u.algorithm
            && self.endpoints == u.endpoints
            && self.path == u.health_check_path
            && self.hc == u.health_check
    }
    pub fn health_snapshot(&self) -> Vec<bool> {
        self.healthy
            .iter()
            .map(|h| h.load(Ordering::Relaxed))
            .collect()
    }
    pub fn pick(&self) -> Option<usize> {
        let h = self.health_snapshot();
        match self.algo {
            Algorithm::RoundRobin => self.rr.pick(&h),
            Algorithm::LeastConn => {
                let inf: Vec<usize> = self
                    .inflight
                    .iter()
                    .map(|c| c.load(Ordering::Relaxed))
                    .collect();
                least_conn(&inf, &h)
            }
        }
    }
    /// Record one probe result; flips state after the configured threshold.
    pub fn observe(&self, i: usize, ok: bool) {
        let cur = self.healthy[i].load(Ordering::Relaxed);
        if ok == cur {
            self.streak[i].store(0, Ordering::Relaxed);
            return;
        }
        let n = self.streak[i].fetch_add(1, Ordering::Relaxed) + 1;
        let thr = if ok {
            self.hc.healthy_threshold
        } else {
            self.hc.unhealthy_threshold
        };
        if n >= thr {
            self.healthy[i].store(ok, Ordering::Relaxed);
            self.streak[i].store(0, Ordering::Relaxed);
        }
    }
}

pub struct Runtime {
    pub cfg: Config,
    pub routes: RouteTable,
    pub upstreams: HashMap<String, Arc<UpstreamState>>,
    /// (consumer name, sha256 hex of its API key)
    pub consumers: Vec<(String, String)>,
    pub limiters: HashMap<String, Arc<RateLimiter>>,
    pub jwks: Option<Arc<Jwks>>,
}

impl Runtime {
    /// Build a snapshot, reusing health/limiter/JWKS state from `prev` when unchanged.
    pub fn build(cfg: Config, prev: Option<&Runtime>) -> Result<Runtime, String> {
        let mut upstreams = HashMap::new();
        for u in &cfg.upstreams {
            let st = prev
                .and_then(|p| p.upstreams.get(&u.name))
                .filter(|s| s.same(u))
                .cloned()
                .unwrap_or_else(|| Arc::new(UpstreamState::new(u)));
            upstreams.insert(u.name.clone(), st);
        }
        let mut consumers = Vec::new();
        for c in &cfg.consumers {
            let hash = match (&c.api_key_sha256, &c.api_key_env) {
                (Some(h), _) => h.to_ascii_lowercase(),
                (None, Some(e)) => {
                    let var = e.trim_start_matches("${").trim_end_matches('}');
                    let v = std::env::var(var)
                        .map_err(|_| format!("consumer {}: env {var} not set", c.name))?;
                    sha256_hex(&v)
                }
                _ => return Err(format!("consumer {}: no key", c.name)),
            };
            consumers.push((c.name.clone(), hash));
        }
        let mut limiters = HashMap::new();
        for r in &cfg.routes {
            if let Some(rl) = &r.rate_limit {
                let l = prev
                    .and_then(|p| p.limiters.get(&r.name))
                    .filter(|l| l.params() == (rl.rps, rl.burst))
                    .cloned()
                    .unwrap_or_else(|| Arc::new(RateLimiter::new(rl.rps, rl.burst)));
                limiters.insert(r.name.clone(), l);
            }
        }
        let jwks = cfg.jwt.as_ref().map(|j| {
            prev.and_then(|p| p.jwks.clone())
                .filter(|k| k.url == j.jwks_url)
                .unwrap_or_else(|| Arc::new(Jwks::new(j.jwks_url.clone())))
        });
        Ok(Runtime {
            routes: gateway_config::compile(&cfg),
            cfg,
            upstreams,
            consumers,
            limiters,
            jwks,
        })
    }
}
