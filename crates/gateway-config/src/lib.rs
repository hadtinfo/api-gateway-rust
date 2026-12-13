//! Declarative YAML config: parse, validate, compile to a `RouteTable`.
use serde::Deserialize;
use std::collections::{HashMap, HashSet};

pub const MAX_CONFIG_BYTES: usize = 8 * 1024 * 1024;
pub const MAX_ROUTES: usize = 50_000;

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum ConfigError {
    #[error("config too large")]
    TooLarge,
    #[error("yaml: {0}")]
    Yaml(String),
    #[error("invalid: {0}")]
    Invalid(String),
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Config {
    #[serde(default)]
    pub listen: Listen,
    #[serde(default)]
    pub admin: Admin,
    #[serde(default)]
    pub shutdown: Shutdown,
    pub jwt: Option<Jwt>,
    #[serde(default)]
    pub upstreams: Vec<Upstream>,
    #[serde(default)]
    pub consumers: Vec<Consumer>,
    #[serde(default)]
    pub routes: Vec<Route>,
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Listen {
    #[serde(default = "default_http")]
    pub http: String,
    pub tls: Option<Tls>,
}
fn default_http() -> String {
    "0.0.0.0:8080".into()
}
impl Default for Listen {
    fn default() -> Self {
        Self {
            http: default_http(),
            tls: None,
        }
    }
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Tls {
    pub cert: String,
    pub key: String,
}

/// Graceful-shutdown timing (read at startup only; not hot-reloadable).
///
/// On SIGTERM Pingora sleeps `grace_period_seconds` unconditionally (in-flight requests
/// keep running meanwhile), then gives runtimes `graceful_shutdown_timeout_seconds` to
/// finish before connections are dropped. Pingora's own defaults are 300 s and 5 s; the
/// defaults here (5 s / 10 s) suit Kubernetes. Total worst case = grace + timeout.
#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Shutdown {
    #[serde(default = "d_grace")]
    pub grace_period_seconds: u64,
    #[serde(default = "d_shutdown_timeout")]
    pub graceful_shutdown_timeout_seconds: u64,
}
fn d_grace() -> u64 {
    5
}
fn d_shutdown_timeout() -> u64 {
    10
}
impl Default for Shutdown {
    fn default() -> Self {
        Self {
            grace_period_seconds: d_grace(),
            graceful_shutdown_timeout_seconds: d_shutdown_timeout(),
        }
    }
}

/// Admin listener serving `/metrics` and `/healthz` (kept off the data port).
#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Admin {
    #[serde(default = "default_admin")]
    pub listen: String,
}
fn default_admin() -> String {
    "127.0.0.1:9090".into()
}
impl Default for Admin {
    fn default() -> Self {
        Self {
            listen: default_admin(),
        }
    }
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Jwt {
    pub issuer: Option<String>,
    pub audience: Option<String>,
    pub jwks_url: String,
    #[serde(default = "default_refresh")]
    pub jwks_refresh_secs: u64,
}
fn default_refresh() -> u64 {
    300
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct HealthCheck {
    #[serde(default = "d_interval")]
    pub interval_secs: u64,
    #[serde(default = "d_timeout")]
    pub timeout_secs: u64,
    #[serde(default = "d_thr")]
    pub unhealthy_threshold: u32,
    #[serde(default = "d_thr")]
    pub healthy_threshold: u32,
}
fn d_interval() -> u64 {
    5
}
fn d_timeout() -> u64 {
    2
}
fn d_thr() -> u32 {
    2
}
impl Default for HealthCheck {
    fn default() -> Self {
        Self {
            interval_secs: d_interval(),
            timeout_secs: d_timeout(),
            unhealthy_threshold: d_thr(),
            healthy_threshold: d_thr(),
        }
    }
}

#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum Algorithm {
    #[default]
    RoundRobin,
    LeastConn,
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Upstream {
    pub name: String,
    #[serde(default)]
    pub algorithm: Algorithm,
    pub endpoints: Vec<String>,
    pub health_check_path: Option<String>,
    #[serde(default)]
    pub health_check: HealthCheck,
}

/// Secrets are never plaintext: SHA-256 hex hash or an `${ENV}` reference.
#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Consumer {
    pub name: String,
    pub api_key_sha256: Option<String>,
    pub api_key_env: Option<String>,
}

#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum AuthMode {
    #[default]
    None,
    ApiKey,
    Jwt,
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq, Default)]
#[serde(deny_unknown_fields)]
pub struct Match {
    pub host: Option<String>,
    pub path_prefix: Option<String>,
    pub path_exact: Option<String>,
    #[serde(default)]
    pub methods: Vec<String>,
    #[serde(default)]
    pub headers: HashMap<String, String>,
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct RateLimit {
    pub rps: u32,
    pub burst: u32,
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Route {
    pub name: String,
    #[serde(default, rename = "match")]
    pub matcher: Match,
    pub upstream: String,
    #[serde(default)]
    pub auth: AuthMode,
    pub rate_limit: Option<RateLimit>,
}

fn invalid<T>(m: impl Into<String>) -> Result<T, ConfigError> {
    Err(ConfigError::Invalid(m.into()))
}

/// Parse and validate. Never panics on arbitrary input.
pub fn parse(src: &str) -> Result<Config, ConfigError> {
    if src.len() > MAX_CONFIG_BYTES {
        return Err(ConfigError::TooLarge);
    }
    let cfg: Config = serde_norway::from_str(src).map_err(|e| ConfigError::Yaml(e.to_string()))?;
    validate(&cfg)?;
    Ok(cfg)
}

pub fn validate(cfg: &Config) -> Result<(), ConfigError> {
    if cfg.routes.len() > MAX_ROUTES {
        return invalid("too many routes");
    }
    let mut ups = HashSet::new();
    for u in &cfg.upstreams {
        if !ups.insert(u.name.as_str()) {
            return invalid(format!("duplicate upstream {}", u.name));
        }
        let hc = &u.health_check;
        if hc.interval_secs == 0
            || hc.timeout_secs == 0
            || hc.unhealthy_threshold == 0
            || hc.healthy_threshold == 0
        {
            return invalid(format!(
                "upstream {}: health_check values must be > 0",
                u.name
            ));
        }
        if u.endpoints.is_empty() {
            return invalid(format!("upstream {} has no endpoints", u.name));
        }
    }
    if let Some(t) = &cfg.listen.tls {
        if t.cert.is_empty() || t.key.is_empty() {
            return invalid("listen.tls needs cert and key");
        }
    }
    for c in &cfg.consumers {
        match (&c.api_key_sha256, &c.api_key_env) {
            (Some(h), None) if h.len() == 64 && h.bytes().all(|b| b.is_ascii_hexdigit()) => {}
            (None, Some(e)) if e.starts_with("${") && e.ends_with('}') => {}
            _ => {
                return invalid(format!(
                    "consumer {}: need api_key_sha256 (64 hex) or api_key_env (${{VAR}}); plaintext keys rejected",
                    c.name
                ))
            }
        }
    }
    let mut names = HashSet::new();
    for r in &cfg.routes {
        if !names.insert(r.name.as_str()) {
            return invalid(format!("duplicate route {}", r.name));
        }
        if !ups.contains(r.upstream.as_str()) {
            return invalid(format!("route {}: unknown upstream {}", r.name, r.upstream));
        }
        if r.matcher.path_prefix.is_some() && r.matcher.path_exact.is_some() {
            return invalid(format!("route {}: prefix and exact are exclusive", r.name));
        }
        for p in [&r.matcher.path_prefix, &r.matcher.path_exact]
            .into_iter()
            .flatten()
        {
            if !p.starts_with('/') {
                return invalid(format!("route {}: path must start with /", r.name));
            }
        }
        if r.auth == AuthMode::Jwt && cfg.jwt.is_none() {
            return invalid(format!(
                "route {}: auth jwt requires a `jwt` section",
                r.name
            ));
        }
        if let Some(rl) = &r.rate_limit {
            if rl.rps == 0 || rl.burst == 0 {
                return invalid(format!("route {}: rate_limit must be > 0", r.name));
            }
        }
    }
    Ok(())
}

/// Request attributes used for matching.
pub struct ReqView<'a> {
    pub host: &'a str,
    pub path: &'a str,
    pub method: &'a str,
    pub header: &'a dyn Fn(&str) -> Option<String>,
}

/// Compiled routes: host -> routes sorted by specificity (exact > longest prefix).
pub struct RouteTable {
    by_host: HashMap<String, Vec<Route>>,
    any_host: Vec<Route>,
}

fn specificity(r: &Route) -> (u8, usize) {
    match (&r.matcher.path_exact, &r.matcher.path_prefix) {
        (Some(p), _) => (2, p.len()),
        (_, Some(p)) => (1, p.len()),
        _ => (0, 0),
    }
}

pub fn compile(cfg: &Config) -> RouteTable {
    let mut by_host: HashMap<String, Vec<Route>> = HashMap::new();
    let mut any_host = Vec::new();
    for r in &cfg.routes {
        match &r.matcher.host {
            Some(h) => by_host
                .entry(h.to_ascii_lowercase())
                .or_default()
                .push(r.clone()),
            None => any_host.push(r.clone()),
        }
    }
    for v in by_host.values_mut().chain(std::iter::once(&mut any_host)) {
        v.sort_by_key(|r| std::cmp::Reverse(specificity(r)));
    }
    RouteTable { by_host, any_host }
}

impl RouteTable {
    pub fn find(&self, req: &ReqView<'_>) -> Option<&Route> {
        let host = req
            .host
            .split(':')
            .next()
            .unwrap_or("")
            .to_ascii_lowercase();
        let m = |r: &&Route| route_matches(r, req);
        self.by_host
            .get(&host)
            .and_then(|v| v.iter().find(m))
            .or_else(|| self.any_host.iter().find(m))
    }
}

fn route_matches(r: &Route, req: &ReqView<'_>) -> bool {
    let m = &r.matcher;
    if let Some(p) = &m.path_exact {
        if req.path != p {
            return false;
        }
    }
    if let Some(p) = &m.path_prefix {
        let ok = req.path.starts_with(p.as_str())
            && (p.ends_with('/')
                || req.path.len() == p.len()
                || req.path.as_bytes()[p.len()] == b'/');
        if !ok {
            return false;
        }
    }
    if !m.methods.is_empty() && !m.methods.iter().any(|x| x.eq_ignore_ascii_case(req.method)) {
        return false;
    }
    m.headers
        .iter()
        .all(|(k, v)| (req.header)(k).as_deref() == Some(v.as_str()))
}

#[cfg(test)]
mod tests {
    use super::*;
    const Y: &str = r#"
upstreams:
  - {name: a, endpoints: ["127.0.0.1:1"]}
  - {name: b, algorithm: least_conn, endpoints: ["127.0.0.1:2"]}
consumers:
  - {name: c, api_key_sha256: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"}
routes:
  - {name: root, match: {path_prefix: /}, upstream: a}
  - {name: api, match: {host: Example.com, path_prefix: /api, methods: [GET]}, upstream: b, auth: api_key}
  - {name: exact, match: {path_exact: /api/x}, upstream: b}
  - {name: hdr, match: {path_prefix: /h, headers: {x-t: "1"}}, upstream: b}
"#;
    fn find<'a>(
        t: &'a RouteTable,
        host: &str,
        path: &str,
        m: &str,
        h: Option<&str>,
    ) -> Option<&'a str> {
        let hv = h.map(String::from);
        let f = move |k: &str| if k == "x-t" { hv.clone() } else { None };
        t.find(&ReqView {
            host,
            path,
            method: m,
            header: &f,
        })
        .map(|r| r.name.as_str())
    }
    #[test]
    fn routing() {
        let t = compile(&parse(Y).unwrap());
        assert_eq!(
            find(&t, "example.com:80", "/api/y", "GET", None),
            Some("api")
        );
        assert_eq!(
            find(&t, "example.com", "/api/y", "POST", None),
            Some("root")
        );
        assert_eq!(find(&t, "other", "/api/x", "GET", None), Some("exact"));
        assert_eq!(find(&t, "other", "/apix", "GET", None), Some("root"));
        assert_eq!(find(&t, "o", "/h", "GET", Some("1")), Some("hdr"));
        assert_eq!(find(&t, "o", "/h", "GET", None), Some("root"));
    }
    #[test]
    fn shutdown_defaults_and_override() {
        let c = parse("{}").unwrap();
        assert_eq!(c.shutdown, Shutdown::default());
        assert_eq!(
            (
                c.shutdown.grace_period_seconds,
                c.shutdown.graceful_shutdown_timeout_seconds
            ),
            (5, 10)
        );
        let c = parse("shutdown: {grace_period_seconds: 0, graceful_shutdown_timeout_seconds: 3}")
            .unwrap();
        assert_eq!(c.shutdown.grace_period_seconds, 0);
        assert!(parse("shutdown: {bogus: 1}").is_err());
    }
    // YAML parser parity (serde_yaml -> serde_norway): anchors, duplicate keys, tags, merge
    #[test]
    fn yaml_anchors_and_duplicate_keys() {
        let ok =
            "upstreams:\n  - &u {name: a, endpoints: ['x:1']}\nroutes:\n  - {name: r, upstream: a}";
        assert!(parse(ok).is_ok());
        assert!(
            parse("upstreams: []\nupstreams: []").is_err(),
            "duplicate keys rejected"
        );
        assert!(parse("routes: !!str x").is_err());
        assert!(parse("routes: &a [*a]").is_err());
    }
    #[test]
    fn sample_config_is_valid() {
        let src = include_str!("../../../deploy/gateway.example.yaml");
        assert!(parse(src).is_ok());
    }
    #[test]
    fn rejects_jwt_route_without_jwt_section() {
        let y = "upstreams: [{name: a, endpoints: ['x:1']}]\nroutes: [{name: r, upstream: a, auth: jwt}]";
        assert!(parse(y).is_err());
    }
    #[test]
    fn rejects_bad() {
        assert!(parse("routes: [{name: r, upstream: zz}]").is_err());
        assert!(parse("bogus: 1").is_err());
        assert!(parse("consumers: [{name: c, api_key_sha256: plaintext}]").is_err());
        assert!(parse("\u{0}[").is_err());
    }
}
