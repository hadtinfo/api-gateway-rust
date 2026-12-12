//! Data plane: Pingora-based proxy plus pure building blocks (LB, token bucket, key checks).
pub mod auth;
pub mod health;
pub mod metrics;
pub mod otel;
pub mod proxy;
pub mod reload;
pub mod server;
pub mod state;

use sha2::{Digest, Sha256};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;
use subtle::ConstantTimeEq;

pub use server::build_server;

pub struct RoundRobin(AtomicUsize);
impl RoundRobin {
    pub fn new() -> Self {
        Self(AtomicUsize::new(0))
    }
    /// `healthy[i]` marks endpoint health; fails open when none is healthy.
    pub fn pick(&self, healthy: &[bool]) -> Option<usize> {
        let n = healthy.len();
        if n == 0 {
            return None;
        }
        let s = self.0.fetch_add(1, Ordering::Relaxed);
        (0..n)
            .map(|i| (s.wrapping_add(i)) % n)
            .find(|&i| healthy[i])
            .or(Some(s % n))
    }
}
impl Default for RoundRobin {
    fn default() -> Self {
        Self::new()
    }
}

/// Least in-flight endpoint. Never panics when the slices differ in length:
/// only indexes present in both are considered (missing health = unhealthy).
pub fn least_conn(inflight: &[usize], healthy: &[bool]) -> Option<usize> {
    let pick = |only_healthy: bool| {
        (0..inflight.len())
            .filter(|&i| !only_healthy || healthy.get(i).copied().unwrap_or(false))
            .min_by_key(|&i| inflight[i])
    };
    pick(true).or_else(|| pick(false))
}

pub struct TokenBucket {
    rate: f64,
    cap: f64,
    tokens: f64,
    last: Instant,
}
impl TokenBucket {
    pub fn new(rps: u32, burst: u32, now: Instant) -> Self {
        Self {
            rate: rps as f64,
            cap: burst as f64,
            tokens: burst as f64,
            last: now,
        }
    }
    pub fn allow(&mut self, now: Instant) -> bool {
        let dt = now.saturating_duration_since(self.last).as_secs_f64();
        self.last = now.max(self.last);
        self.tokens = (self.tokens + dt * self.rate).min(self.cap);
        if self.tokens >= 1.0 {
            self.tokens -= 1.0;
            true
        } else {
            false
        }
    }
    pub fn idle_since(&self, now: Instant) -> std::time::Duration {
        now.saturating_duration_since(self.last)
    }
    /// Seconds until one token is available (for `Retry-After`).
    pub fn retry_after_secs(&self) -> u64 {
        (((1.0 - self.tokens).max(0.0) / self.rate).ceil() as u64).max(1)
    }
}

/// Thread-safe keyed token buckets with bounded memory.
pub struct RateLimiter {
    rps: u32,
    burst: u32,
    max_keys: usize,
    buckets: std::sync::Mutex<std::collections::HashMap<String, TokenBucket>>,
}
impl RateLimiter {
    pub fn new(rps: u32, burst: u32) -> Self {
        Self {
            rps,
            burst,
            max_keys: 10_000,
            buckets: Default::default(),
        }
    }
    pub fn params(&self) -> (u32, u32) {
        (self.rps, self.burst)
    }
    /// `Ok(())` if allowed, `Err(retry_after_secs)` otherwise.
    pub fn check(&self, key: &str, now: Instant) -> Result<(), u64> {
        let mut m = self.buckets.lock().unwrap_or_else(|e| e.into_inner());
        if !m.contains_key(key) && m.len() >= self.max_keys {
            m.retain(|_, b| b.idle_since(now).as_secs() < 60);
            if m.len() >= self.max_keys {
                m.clear();
            }
        }
        let b = m
            .entry(key.to_string())
            .or_insert_with(|| TokenBucket::new(self.rps, self.burst, now));
        if b.allow(now) {
            Ok(())
        } else {
            Err(b.retry_after_secs())
        }
    }
}

pub fn sha256_hex(s: &str) -> String {
    Sha256::digest(s.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Constant-time equality (length leak only) via `subtle`.
pub fn ct_eq(a: &str, b: &str) -> bool {
    a.as_bytes().ct_eq(b.as_bytes()).into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::time::Duration;
    #[test]
    fn rr() {
        let rr = RoundRobin::new();
        for _ in 0..6 {
            assert_ne!(rr.pick(&[true, false, true]), Some(1));
        }
        assert!(rr.pick(&[false, false]).is_some());
        assert_eq!(rr.pick(&[]), None);
    }
    #[test]
    fn lc() {
        assert_eq!(least_conn(&[3, 1, 2], &[true, true, true]), Some(1));
        assert_eq!(least_conn(&[3, 1, 2], &[true, false, true]), Some(2));
    }
    #[test]
    fn lc_unequal_lengths_no_panic() {
        assert_eq!(least_conn(&[3, 1, 2], &[true]), Some(0));
        assert_eq!(least_conn(&[3, 1], &[true, true, true]), Some(1));
        assert_eq!(least_conn(&[], &[true]), None);
        assert_eq!(least_conn(&[1, 2], &[]), Some(0));
    }
    #[test]
    fn bucket() {
        let t0 = Instant::now();
        let mut b = TokenBucket::new(10, 2, t0);
        assert!(b.allow(t0) && b.allow(t0) && !b.allow(t0));
        assert!(b.allow(t0 + Duration::from_millis(150)));
    }
    #[test]
    fn limiter_concurrent_never_exceeds_burst() {
        let rl = Arc::new(RateLimiter::new(1, 50));
        let t0 = Instant::now();
        let hs: Vec<_> = (0..8)
            .map(|_| {
                let rl = rl.clone();
                std::thread::spawn(move || (0..100).filter(|_| rl.check("k", t0).is_ok()).count())
            })
            .collect();
        let allowed: usize = hs.into_iter().map(|h| h.join().unwrap()).sum();
        assert_eq!(allowed, 50);
    }
    #[test]
    fn key() {
        assert!(ct_eq(&sha256_hex("k"), &sha256_hex("k")));
        assert!(!ct_eq("a", "b"));
        assert!(!ct_eq("a", "ab"));
    }
}
