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
    pub upstreams: Vec<Upstream>,
    #[serde(default)]
    pub consumers: Vec<Consumer>,
    #[serde(default)]
    pub routes: Vec<Route>,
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
    let cfg: Config = serde_yaml::from_str(src).map_err(|e| ConfigError::Yaml(e.to_string()))?;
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
        if u.endpoints.is_empty() {
            return invalid(format!("upstream {} has no endpoints", u.name));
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
    fn rejects_bad() {
        assert!(parse("routes: [{name: r, upstream: zz}]").is_err());
        assert!(parse("bogus: 1").is_err());
        assert!(parse("consumers: [{name: c, api_key_sha256: plaintext}]").is_err());
        assert!(parse("\u{0}[").is_err());
    }
}
