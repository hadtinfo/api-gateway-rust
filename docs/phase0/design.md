# Design – Phase 0: ADR, PoC & core benchmark (Rust API Gateway on Pingora)

Repo: github:hadtinfo/api-gateway-rust (greenfield: only README.md, .gitignore). No missing source; nothing to modify.

## 1. Smallest viable implementation

### 1.1 Layout
```
Cargo.toml (workspace, resolver 2, pinned pingora version)
rust-toolchain.toml, deny.toml, .github/workflows/ci.yml
docs/adr/0001-data-plane-core.md  (+ 0002..: control plane, config, TLS, policy, observability, security, AI phasing)
crates/
  gateway-config/   serde YAML model + validation + compile to RouteTable (pure, no pingora dep)
  gateway-core/     pingora ProxyHttp impl, router, LB, health, auth, ratelimit, metrics, tracing, reload
  gateway-plugins/  skeleton: `trait Plugin` only (Phase 2)
  gateway-control-plane/ skeleton axum app (/healthz) only
  gateway-cli/      bin `gateway`: run -c cfg.yaml, validate -c cfg.yaml
fuzz/               cargo-fuzz target `parse_config`
deploy/docker-compose.yml, Dockerfile, sample upstream (echo HTTP + WS + SSE), nginx.conf
bench/              scripts (oha/wrk), report template, reload-under-load script
```

### 1.2 Config model (gateway-config)
YAML: `listeners`, `upstreams[{name, algorithm: round_robin|least_conn, endpoints[], health_check{path,interval,unhealthy_threshold,healthy_threshold}}]`, `consumers[{name, api_key_hash (sha256 hex) | env ref}]`, `auth_providers[{jwks_uri, issuer, audience}]`, `routes[{name, match{host,path(prefix|exact),methods,headers}, upstream, auth: none|api_key|jwt, rate_limit{rps,burst,key: consumer|route|ip}}]`.
- `parse(&str) -> Result<Config, ConfigError>` with `deny_unknown_fields`, size/route-count limits, no panics (fuzz target).
- `compile(Config) -> RouteTable`: pre-built indexes (host map → path matcher (matchit/radix) → method/header filter) for 1,000 routes O(log n) match.
- Secrets: only hashes or `${ENV}` references; plaintext key in YAML rejected by validation.

### 1.3 Data plane (gateway-core)
- Pingora `ProxyHttp`; `request_filter`: route match → auth → rate limit; `upstream_peer`: LB select; `logging`: metrics/spans.
- State held in `ArcSwap<RuntimeState>` (RouteTable, balancers, limiters). Each request loads one snapshot → in-flight requests finish on old snapshot; new requests use new one. This is the hot reload mechanism (no listener restart, so connections are not dropped). Trigger: file watch (notify, debounce) + SIGHUP; invalid config → rejected, log + metric `config_reload_total{result}`, old state kept. Preserve health state/limiter buckets/conn counters for unchanged upstreams across reloads (keyed by name+endpoint) to avoid 5xx from "all unhealthy" after reload.
- LB: round-robin (atomic counter), least-conn (atomic in-flight per endpoint, decremented in `logging`). Health check: background tokio task per upstream (HTTP GET), thresholds for eject/recover; if all unhealthy → fail-open pick (avoid blanket 503) and metric.
- Auth: API key (SHA-256 of header `x-api-key`, constant-time compare → consumer; 401 missing/invalid, 403 consumer disabled/not allowed on route). JWT: `jsonwebtoken` validate sig/exp/iss/aud, alg allow-list (no `none`), JWKS cached with background refresh + refresh-on-unknown-kid (rate-limited), keeps last-good on fetch failure.
- Rate limit: in-process token bucket (sharded map, key = consumer|route), 429 + `Retry-After`; stale-bucket eviction. Trait `RateLimiter` so Redis impl can be added later.
- WebSocket: Pingora upgrade pass-through; SSE: no response buffering, no compression, flush per chunk.
- Observability: `/metrics` on separate admin port (prometheus crate: requests_total{route,status}, duration histogram, upstream_health, reload_total, active_conns); tracing + opentelemetry-otlp (batch, sampling configurable), W3C `traceparent` propagated upstream.
- TLS: spike first. Pingora offers openssl/boringssl/s2n and an experimental rustls feature. PoC serves plain HTTP in benchmark; spike task = build with `rustls` feature + aws-lc-rs and test X25519MLKEM768 handshake; outcome recorded in ADR (fallback: Pingora-supported backend for Phase 1, rustls later / terminate PQ at LB).

### 1.4 Interface changes
New only (greenfield): CLI `gateway run|validate`, YAML schema above, admin endpoints `/metrics`, `/healthz`, `/readyz`. No external API compat concerns.

## 2. ADR content (0001)
Criteria: performance/latency, maturity, connection pooling/graceful upgrade, H1/H2/WS/SSE, extensibility, TLS/FIPS, effort, license/governance, security surface.
- A Pingora (chosen): production-proven at Cloudflare scale, pooling/graceful restart/H2 built-in, Apache-2.0, lowest effort to meet perf SLO. Risks: API still pre-1.0 and sparse docs (pin version, wrap behind our own traits), rustls support experimental (spike), C deps (cmake/openssl build) and Linux-first, Cloudflare-driven roadmap.
- B hyper+tower: full control and pure-Rust TLS, but we re-implement pool, graceful reload, H2 edge cases, slow-client protection → highest effort/risk to security; kept as fallback.
- C extend agentgateway / River: fast start (agentgateway has AI/MCP features, uses own proxy core); but external roadmap/control-plane coupling, River is Pingora-based and less active; fork maintenance cost. Revisit for AI/MCP phase learnings.
Also record decisions listed in requirement (axum CP w/ last-good cache, YAML + Gateway API dual front-end over a single internal `Config` IR, Cedar, wasmtime Phase 2, OTLP/Prometheus, Redis RL, security defaults, AI Phase 2 / MCP-A2A Phase 3).

## 3. CI (.github/workflows/ci.yml)
Jobs: `fmt` (cargo fmt --check), `clippy` (-D warnings, all targets), `test` (cargo test --workspace, integration tests spawn gateway + in-process upstreams), `deny` (cargo-deny: advisories, licenses allow-list, bans, sources), `audit` (cargo-audit; fail on high/critical; any ignore documented in deny.toml/audit.toml with justification), `fuzz-smoke` (nightly, cargo fuzz run parse_config -- -max_total_time=60), nightly schedule longer fuzz. Cache with Swatinem/rust-cache. Load tests (benchmark, 10k RPS reload) are manual/dedicated-runner workflow (`workflow_dispatch`).

## 4. Verification plan (maps to A1–A9)
- A2: compose (gateway, sample upstream with /echo, /ws, /sse, nginx for bench profile); CI smoke job `docker compose up -d` + curl 200.
- A3: unit tests (router precedence, host/path/method/header; RR distribution; least-conn picks lowest; health eject/recover with fake upstream; JWT valid/expired/bad sig/unknown kid/alg none; API key 401/403; limiter 429 and refill with fake clock).
- A4: integration: WS echo roundtrip; SSE upstream emits events 200 ms apart and client asserts arrival times are incremental.
- A5: scrape /metrics asserts series; OTLP test with in-process gRPC/HTTP collector mock receiving span.
- A6/A7: CI as above.
- A8: `bench/run.sh` on 4 vCPU: oha fixed-rate (e.g. 5k RPS, below saturation), 3 targets (direct, gateway, nginx) with identical upstream, 1 KB payload, 5 runs, report RPS/p50/p99/CPU(pidstat)/RSS; p99 overhead = gateway − direct. Idle RSS with generated 1,000-route config. Raw data committed in `bench/results/`.
- A9: script runs oha at 10k RPS while looping 1,000 reloads (alternating valid configs, SIGHUP), counts non-2xx; asserts 0 5xx; includes health state continuity.

## 5. Risks
| Risk | Mitigation |
|---|---|
| Pingora API churn/docs | pin version, thin adapter layer, vendor-review upgrades |
| rustls+aws-lc-rs/PQ not supported in Pingora | day-1 spike; ADR records outcome and fallback |
| Reload causes 5xx | ArcSwap snapshots, state carry-over, early test A9 |
| p99 target hardware-dependent | fix load rate/methodology in report; document HW |
| Build deps (cmake, C toolchain) slow CI/Docker | cached builds, multi-stage Dockerfile |
| License undecided | deny.toml allow-list needs owner confirmation (open item) |
| JWKS fetch SSRF / failure | https-only, timeout, size limit, last-good cache |

## 6. Suggested order
1) workspace+CI skeleton, 2) config crate + fuzz, 3) core proxy/routing/LB, 4) auth+RL, 5) reload, 6) WS/SSE, 7) observability, 8) TLS spike → ADR, 9) compose/README, 10) benchmark & report.
