# ADR 0001: Data-plane core

Status: **Accepted** (approved by owner on 2026-12-12, conditional on the TLS spike below). Date: 2026-12-12.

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
axum control plane separate from data plane (data plane keeps last-good config); one internal `Config` IR with YAML (VM) and Gateway API (K8s) front-ends; rustls + aws-lc-rs TLS (PQ hybrid X25519MLKEM768, optional FIPS) **pending spike — if the spike fails, fall back to BoringSSL (Pingora's supported backend), approved by owner**; Cedar for authz and wasmtime/proxy-wasm plugins (Phase 2); OTLP + Prometheus; Redis distributed rate limit; secure defaults (mTLS, OAuth2.1/OIDC, JWKS rotation, audit log, no plaintext secrets); AI gateway Phase 2, MCP/A2A Phase 3.

## Risks
Pingora pre-1.0 API/docs; rustls support experimental (spike; fallback: supported TLS backend in Phase 1); C build deps (cmake); Cloudflare-driven roadmap; project license resolved: Apache-2.0, deny.toml allow-list approved.
