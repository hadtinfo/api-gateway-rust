//! API-key and JWT (JWKS with cache + rotation) authentication.
use crate::{ct_eq, sha256_hex};
use arc_swap::ArcSwap;
use jsonwebtoken::jwk::JwkSet;
use jsonwebtoken::{decode, decode_header, Algorithm, DecodingKey, Validation};
use std::collections::HashMap;
use std::io::Read;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const MAX_JWKS_BYTES: u64 = 1024 * 1024;
const FORCED_REFRESH_MIN_GAP: Duration = Duration::from_secs(10);

/// Returns the consumer name for a valid key. Compares against *every* consumer
/// (no early exit) in constant time.
pub fn check_api_key(presented: &str, consumers: &[(String, String)]) -> Option<String> {
    let h = sha256_hex(presented);
    let mut found: Option<&str> = None;
    for (name, hash) in consumers {
        if ct_eq(&h, hash) {
            found = Some(name);
        }
    }
    found.map(str::to_string)
}

pub struct Jwks {
    pub url: String,
    keys: ArcSwap<HashMap<String, Arc<DecodingKey>>>,
    last_fetch: Mutex<Option<Instant>>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum JwtError {
    Invalid,
    NoKey,
}

impl Jwks {
    pub fn new(url: String) -> Self {
        Self {
            url,
            keys: ArcSwap::from_pointee(HashMap::new()),
            last_fetch: Mutex::new(None),
        }
    }

    fn fetch_blocking(url: &str) -> Result<JwkSet, String> {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(5)))
            .build()
            .into();
        let resp = agent.get(url).call().map_err(|e| e.to_string())?;
        let mut buf = Vec::new();
        resp.into_body()
            .into_reader()
            .take(MAX_JWKS_BYTES)
            .read_to_end(&mut buf)
            .map_err(|e| e.to_string())?;
        serde_json::from_slice(&buf).map_err(|e| e.to_string())
    }

    /// Fetch and swap the key set. On error the last good set is kept.
    pub async fn refresh(&self) -> Result<(), String> {
        *self.last_fetch.lock().unwrap_or_else(|e| e.into_inner()) = Some(Instant::now());
        let url = self.url.clone();
        let set = tokio::task::spawn_blocking(move || Self::fetch_blocking(&url))
            .await
            .map_err(|e| e.to_string())??;
        let mut m = HashMap::new();
        for j in &set.keys {
            if let (Some(kid), Ok(k)) = (j.common.key_id.clone(), DecodingKey::from_jwk(j)) {
                m.insert(kid, Arc::new(k));
            }
        }
        self.keys.store(Arc::new(m));
        Ok(())
    }

    pub fn needs_initial_fetch(&self) -> bool {
        self.keys.load().is_empty()
            && self
                .last_fetch
                .lock()
                .map(|l| l.is_none_or(|t| t.elapsed() > FORCED_REFRESH_MIN_GAP))
                .unwrap_or(false)
    }

    fn may_force_refresh(&self) -> bool {
        self.last_fetch
            .lock()
            .map(|l| l.is_none_or(|t| t.elapsed() >= FORCED_REFRESH_MIN_GAP))
            .unwrap_or(false)
    }

    /// Verify a JWT; returns `sub` (or "jwt") as consumer name.
    pub async fn verify(
        &self,
        token: &str,
        issuer: Option<&str>,
        audience: Option<&str>,
    ) -> Result<String, JwtError> {
        let header = decode_header(token).map_err(|_| JwtError::Invalid)?;
        // Algorithm allow-list: asymmetric only (blocks alg=none / HS* confusion).
        if !matches!(header.alg, Algorithm::RS256 | Algorithm::ES256) {
            return Err(JwtError::Invalid);
        }
        let kid = header.kid.ok_or(JwtError::Invalid)?;
        let mut key = self.keys.load().get(&kid).cloned();
        if key.is_none() && self.may_force_refresh() {
            let _ = self.refresh().await; // rotation: unknown kid -> one rate-limited refresh
            key = self.keys.load().get(&kid).cloned();
        }
        let key = key.ok_or(JwtError::NoKey)?;
        let mut v = Validation::new(header.alg);
        v.leeway = 30;
        v.validate_nbf = true;
        v.required_spec_claims.insert("exp".into());
        if let Some(i) = issuer {
            v.set_issuer(&[i]);
        }
        match audience {
            Some(a) => v.set_audience(&[a]),
            None => v.validate_aud = false,
        }
        let data = decode::<serde_json::Value>(token, &key, &v).map_err(|_| JwtError::Invalid)?;
        Ok(data
            .claims
            .get("sub")
            .and_then(|s| s.as_str())
            .unwrap_or("jwt")
            .to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn api_key() {
        let c = vec![
            ("a".into(), sha256_hex("k1")),
            ("b".into(), sha256_hex("k2")),
        ];
        assert_eq!(check_api_key("k2", &c).as_deref(), Some("b"));
        assert_eq!(check_api_key("nope", &c), None);
        assert_eq!(check_api_key("k1", &[]), None);
    }
}
