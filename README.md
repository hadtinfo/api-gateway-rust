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
Verified in CI (job `docker`: buildx build of both targets + `scripts/smoke-compose.sh`).

**TLS image decision:** the default image is plain HTTP (smaller, no aws-lc build cost). A TLS image is opt-in:
`docker build --target gateway --build-arg FEATURES=gateway-core/tls-rustls .`. TLS is covered by the automated test
`crates/gateway-core/tests/tls.rs` (CI job `tls`), not by compose.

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
cargo deny --all-features check && cargo audit   # audit ignores: .cargo/audit.toml (documented)
cargo test -p gateway-core --features tls-rustls --test tls   # automated TLS test
cd fuzz && cargo +nightly fuzz run parse_config -- -max_total_time=60   # needs cargo-fuzz
```
Integration tests (`crates/gateway-core/tests`) start the real gateway and in-process upstreams on ephemeral ports.

## License
Apache-2.0 — see [LICENSE](LICENSE).

## Hardening (phase 0c)

### Docker images, compose smoke, TLS image decision
`Dockerfile` has two targets (`gateway`, `upstream`); bases `rust:1.100-bookworm` (tag verified to exist) and
`gcr.io/distroless/cc-debian12:nonroot`. **Decision:** the default gateway image is plain HTTP (smaller, no
aws-lc build). A TLS image is opt-in:
`docker build --target gateway --build-arg FEATURES=gateway-core/tls-rustls -t apigw/gateway:tls .`
(mount cert/key and set `listen.tls`). TLS is verified by the automatic test, not by compose.
CI job `docker` builds both targets (buildx + GHA cache), runs `docker compose up -d --no-build`,
`scripts/smoke-compose.sh` (round-robin, API key 401/200, WebSocket, SSE x5, metrics), then `down -v`.

### TLS test
`cargo test -p gateway-core --features tls-rustls --test tls` (CI job `tls`) generates a CA and leaf at run time
(no key committed) and checks TLS 1.3, X25519MLKEM768 negotiation, a proxied 200, and rejection of TLS 1.0/1.1
(raw ClientHello). TLS 1.2 is currently accepted. `examples/tls-spike/run.sh` is kept only as a manual aid.

### Graceful shutdown
Config block (startup only, not hot-reloaded):
```yaml
shutdown: { grace_period_seconds: 5, graceful_shutdown_timeout_seconds: 10 }
```
On SIGTERM Pingora sleeps `grace_period_seconds` unconditionally (in-flight requests keep being served), then
waits up to `graceful_shutdown_timeout_seconds` before dropping connections; long-lived SSE/WebSocket streams
are cut then. Pingora's own defaults are 300 s / 5 s (this is why an unconfigured gateway seems not to exit);
ours are 5 s / 10 s. Worst-case exit = grace + timeout. k3s uses `terminationGracePeriodSeconds: 20`
(5 + 10 + 5 margin). Tested by `crates/gateway-cli/tests/shutdown.rs`.

### k3s
Manifests: `deploy/k3s` (`kubectl apply -k deploy/k3s`; Pod Security `restricted`; ConfigMap `gateway-config`;
probes on admin `/healthz`). Images `apigw/gateway:dev` and `apigw/upstream:dev` must exist on the node (no registry):
```sh
docker build --target gateway  -t apigw/gateway:dev .
docker build --target upstream -t apigw/upstream:dev .
docker save apigw/gateway:dev apigw/upstream:dev | sudo k3s ctr images import -
```
Smoke test: `KUBECONFIG=... scripts/smoke-k3s.sh` (needs kubectl, curl, python3; uses the kubeconfig's current
namespace; deletes everything labelled `app.kubernetes.io/part-of=apigw-smoke` on exit). ConfigMap changes reach
the pod after kubelet sync (up to ~60-90 s); the watcher hashes file content, so the `..data` symlink swap works.

### Audit
`cargo audit`: 0 vulnerabilities. Own YAML parsing uses `serde_norway`; own PEM code uses `rustls-pki-types`.
Four "unmaintained" notices remain, all transitive from pingora 0.9.1 (`unsafe-libyaml`, `derivative`,
`rustls-pemfile`, `chrono`); ignored with reasons in `.cargo/audit.toml` and `deny.toml`. Review on each Pingora upgrade.
