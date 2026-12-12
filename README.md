# api-gateway-rust

High-performance, secure API Gateway in Rust. Data plane: [Pingora](https://github.com/cloudflare/pingora) (see [ADR 0001](docs/adr/0001-data-plane-core.md)).

## Status — Phase 0a (PoC data plane)

Implemented: host/path/method/header routing · round-robin and least-conn load balancing · active health checks ·
JWT (JWKS cache + rotation, RS256/ES256 only) and API-key auth (constant-time) · local token-bucket rate limiting ·
zero-downtime YAML hot reload (invalid file → previous config kept) · WebSocket and SSE proxying ·
Prometheus `/metrics` · OTLP traces + W3C `traceparent` propagation · optional TLS (rustls + aws-lc-rs, X25519MLKEM768).

Not in 0a: benchmark vs NGINX and 10k RPS reload test (Phase 0b), HTTP/3, Wasm plugins, AI gateway, control plane, Gateway API.

## Build & run

Requirements: Rust stable (≥ 1.100), `cmake`, `clang`, `protobuf-compiler`.

```sh
cargo build --release -p gateway-cli
./target/release/gateway validate -c deploy/gateway.example.yaml
./target/release/gateway run --config deploy/gateway.example.yaml   # RUST_LOG=info for logs
```
TLS: `cargo build --release -p gateway-cli --features gateway-core/tls-rustls`, then set `listen.tls: {cert, key}`.
Without the feature a config with `listen.tls` is refused at start-up.

## Docker Compose demo

```sh
cd deploy && docker compose up --build        # gateway :8080, admin/metrics :9090
```
(Not verified inside the build sandbox — it has no Docker daemon; verify manually.)

```sh
curl localhost:8080/web/hello                       # round-robin across http-1 / http-2
curl -i localhost:8080/secure/x                     # 401
curl -i -H 'x-api-key: demo-key' localhost:8080/secure/x   # 200 (key hash is in the sample config)
for i in $(seq 30); do curl -s -o /dev/null -w '%{http_code} ' -H 'x-api-key: demo-key' localhost:8080/secure/x; done   # 429 after burst
curl -N localhost:8080/sse                          # events arrive one per second
websocat ws://localhost:8080/ws                     # echo
curl localhost:9090/metrics | grep gateway_         # gateway_requests_total{route,status}, ...
```
Hot reload: edit `deploy/gateway.example.yaml` (e.g. change a `rps`); applied within ~1 s (or `kill -HUP`). A broken file is
rejected, the old config keeps serving, and `gateway_config_reload_total{result="error"}` increments. `listen`/`admin`
changes need a restart.

## Configuration notes
See `deploy/gateway.example.yaml`. Keys are validated strictly (unknown keys rejected). API keys are never plaintext:
`api_key_sha256` (`printf key | sha256sum`) or `api_key_env: ${VAR}`. Clients send `x-api-key`; JWTs as `Authorization: Bearer`.
Gateway-generated errors: 401 (`WWW-Authenticate`), 404, 429 (`Retry-After`), 502. Credentials are not forwarded upstream;
`x-consumer` carries the authenticated consumer. Rate-limit key = consumer, else client IP.
Tracing: set `OTEL_EXPORTER_OTLP_ENDPOINT=http://collector:4318` (OTLP/HTTP JSON; `OTEL_SERVICE_NAME` optional).

## Development
```sh
cargo fmt --all --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace
cargo deny --all-features check && cargo audit
cd fuzz && cargo +nightly fuzz run parse_config -- -max_total_time=60   # needs cargo-fuzz
```
Integration tests (`crates/gateway-core/tests`) start the real gateway and in-process upstreams on ephemeral ports.

## License
Apache-2.0 — see [LICENSE](LICENSE).
