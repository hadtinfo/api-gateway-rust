# api-gateway-rust

High-performance, secure API Gateway written in Rust.

## Status

Phase 0 — architecture decision (ADR), proof of concept and benchmark of the
data-plane core (planned on [Pingora](https://github.com/cloudflare/pingora)).

## Planned scope (Phase 0)

- L7 routing (host / path / method / header), load balancing, health checks
- JWT (JWKS) and API key authentication
- Local token-bucket rate limiting
- Zero-downtime YAML config hot reload
- WebSocket and SSE streaming proxy
- Prometheus metrics and OpenTelemetry (OTLP) tracing
- CI: fmt, clippy, tests, cargo-deny, cargo-audit, fuzzing
- Benchmark against NGINX

## License

Apache-2.0 — see [LICENSE](LICENSE).

## Phase 0 status
Workspace: `gateway-config` (YAML parse/validate/route table, implemented), `gateway-core` (LB, token bucket, API-key helpers; Pingora proxy **not yet integrated**), other crates are skeletons. See `docs/adr/0001-data-plane-core.md`.
`cargo run -p gateway-cli -- validate -c config.yaml`
