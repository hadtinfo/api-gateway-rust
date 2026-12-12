# ADR 0001: Data-plane core

Status: **Accepted** (approved by owner on 2026-12-12; TLS spike completed, see below). Date: 2026-12-12.

## Options
| | A. Pingora | B. hyper+tower | C. Extend agentgateway / River |
|---|---|---|---|
| Perf / maturity | Proven at Cloudflare scale | Good, but we own tuning | Varies; River less active |
| Pool, graceful upgrade, H1/H2 | Built in | Must build | Inherited |
| TLS | OpenSSL/BoringSSL/s2n; rustls experimental | rustls native | Inherited |
| Effort | Low | Highest | Low start, fork upkeep |
| Security surface | Smaller own code | Largest (slow-client, H2 edge cases) | Coupled to external roadmap |
| License | Apache-2.0 | MIT | Apache-2.0 |

## Decision
Option A (Pingora), pinned and wrapped behind our own traits. B is the fallback. C is rejected (roadmap coupling); revisit for AI/MCP phases.

## Related decisions
axum control plane separate from data plane (data plane keeps last-good config); one internal `Config` IR with YAML (VM) and Gateway API (K8s) front-ends; rustls + aws-lc-rs TLS (PQ hybrid X25519MLKEM768, optional FIPS) — **spike PASSED, see below**; BoringSSL stays the pre-approved fallback; Cedar for authz and wasmtime/proxy-wasm plugins (Phase 2); OTLP + Prometheus; Redis distributed rate limit; secure defaults (mTLS, OAuth2.1/OIDC, JWKS rotation, audit log, no plaintext secrets); AI gateway Phase 2, MCP/A2A Phase 3.

## Risks
Pingora pre-1.0 API/docs; rustls support experimental (spike; fallback: supported TLS backend in Phase 1); C build deps (cmake); Cloudflare-driven roadmap; project license resolved: Apache-2.0, deny.toml allow-list approved.

## TLS spike result (2026-12-12) — final choice: **rustls + aws-lc-rs**
Setup: Pingora 0.9.1 feature `rustls` (gateway-core cargo feature `tls-rustls`), listener from `listen.tls {cert,key}`, rustls 0.23.49 client (aws-lc-rs) as probe (`examples/tls-spike`).
- Finding: Pingora's rustls path hard-installs the **`ring`** provider (`pingora_rustls::install_default_crypto_provider`), which has no PQ groups; the handshake negotiated `secp384r1`.
- Fix: install `rustls::crypto::aws_lc_rs::default_provider()` as process default **before** building the Pingora server (done at the top of `build_server`; Pingora ignores the already-installed provider).
- Result: TLS 1.3, `TLS13_AES_256_GCM_SHA384`, key exchange **`X25519MLKEM768`** (post-quantum hybrid), proxied request reached the router (502 only because the probe upstream was intentionally down). Builds in the sandbox (cmake available); `cargo deny --all-features check` passes (aws-lc-sys is ISC/OpenSSL/Apache-2.0).
- Not covered by the spike (follow-ups, Phase 1): mTLS client-cert verification, FIPS build, WebSocket/H2 over TLS, upstream TLS (`HttpPeer` is plain HTTP in 0a), TLS in the automated tests. BoringSSL (`tls-boring` feature) was **not needed and not built**.
- Reproduce: `examples/tls-spike/run.sh`.
- Process note: the default build is plain HTTP; `listen.tls` without `--features tls-rustls` is rejected at start-up (fail closed).
