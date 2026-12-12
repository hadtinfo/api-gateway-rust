# Tóm tắt (tiếng Việt)
Giai đoạn 0 mới hoàn thành một phần: workspace 5 crate, config + validate + router, các khối LB/token bucket/API key, ADR 0001 (Proposed), CI, deny.toml, fuzz target. fmt/clippy/test (6 test) đều pass. CHƯA làm: data plane Pingora (proxy, JWT/JWKS, health check, hot reload, WS/SSE, Prometheus/OTLP), docker compose, TLS spike, benchmark so với NGINX, test reload 10k RPS (sandbox thiếu cmake). Cần người xác nhận danh sách license cho deny.toml và quyết định tiếp tục.

# Implementation – Phase 0 (partial)

## Implemented (repo api-gateway-rust, branch feature/requirement-1-20261212-1408; not committed or pushed)
- Cargo workspace with 5 crates: gateway-config, gateway-core, gateway-plugins, gateway-control-plane, gateway-cli.
- gateway-config: YAML model (deny_unknown_fields), size and route-count limits, validation (plaintext API keys rejected; only sha256 or ${ENV}), compile to RouteTable, and host/path/method/header matching by specificity.
- gateway-core: pure building blocks only: round-robin (fails open when no endpoint is healthy), least-conn, token bucket, sha256 and constant-time compare for API keys.
- gateway-cli: `gateway validate -c file`. `run` is not implemented.
- docs/adr/0001-data-plane-core.md: ADR (Pingora chosen, status Proposed, needs approval).
- CI workflow (fmt, clippy -D warnings, test, cargo-deny, rustsec audit, fuzz smoke), deny.toml, and a cargo-fuzz target `parse_config`.

## Verification (run locally)
- `cargo fmt --check`, `cargo clippy --workspace --all-targets -D warnings` and `cargo test --workspace` pass: 6 unit tests, all green.
- cargo-deny, cargo-audit and the fuzz run were NOT executed locally. They are configured in CI only.

## NOT done (gaps against acceptance criteria)
- Pingora data plane: proxying, JWT/JWKS, health-check tasks, hot reload, WS/SSE, Prometheus/OTLP. There is no cmake in the sandbox, and the Pingora integration is a large piece of work.
- docker compose PoC and its README, TLS spike, benchmark vs NGINX, 10k RPS reload test. So the performance and reload criteria are unverified.
- The license allow-list in deny.toml is a placeholder awaiting the owner's decision.
