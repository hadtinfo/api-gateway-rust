//! Pure data-plane building blocks (no Pingora yet): LB, token bucket, API key check.
use sha2::{Digest, Sha256};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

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
            .map(|i| (s + i) % n)
            .find(|&i| healthy[i])
            .or(Some(s % n))
    }
}
impl Default for RoundRobin {
    fn default() -> Self {
        Self::new()
    }
}

pub fn least_conn(inflight: &[usize], healthy: &[bool]) -> Option<usize> {
    let pick = |only_healthy: bool| {
        (0..inflight.len())
            .filter(|&i| !only_healthy || healthy[i])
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
        self.last = now;
        self.tokens = (self.tokens + dt * self.rate).min(self.cap);
        if self.tokens >= 1.0 {
            self.tokens -= 1.0;
            true
        } else {
            false
        }
    }
}

pub fn sha256_hex(s: &str) -> String {
    Sha256::digest(s.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

pub fn ct_eq(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |d, (x, y)| d | (x ^ y)) == 0
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    #[test]
    fn rr_skips_unhealthy_and_fails_open() {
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
    fn bucket() {
        let t0 = Instant::now();
        let mut b = TokenBucket::new(10, 2, t0);
        assert!(b.allow(t0) && b.allow(t0) && !b.allow(t0));
        assert!(b.allow(t0 + Duration::from_millis(150)));
    }
    #[test]
    fn key() {
        assert!(ct_eq(&sha256_hex("k"), &sha256_hex("k")));
        assert!(!ct_eq("a", "b"));
    }
}
