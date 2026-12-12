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

TBD
