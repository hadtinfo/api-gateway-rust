# Requirement: Phase 0 – ADR, PoC & core benchmark for the Rust API Gateway (Pingora)

Work item: issue-1797083543847237238 | Repo: github:hadtinfo/api-gateway-rust | Base: main | Branch: feature/requirement-1-20261212-1408
Repo state: only README.md and .gitignore exist (greenfield). No code has been started in this node.

## 1. Goal
Validate the architecture and performance of the gateway data-plane core before the MVP: record the decision in an ADR, create the workspace, build a runnable PoC, add CI, and produce a benchmark report against NGINX.

## 2. Users
- Architects/tech leads: approve the ADR.
- Gateway developers: use the workspace, CI and PoC as the base for the MVP.
- Platform/SRE: run the PoC via docker compose and review the benchmark.

## 3. In scope (deliverables)
1. **ADR** (docs/adr/): compare Pingora vs hyper+tower vs extending OSS (agentgateway, River). Include criteria, decision, rationale, risks and mitigations. The ADR also records the proposed decisions on control plane (axum, data plane keeps running from last-good config cache), config (YAML for VM/standalone; Gateway API HTTPRoute/GRPCRoute for K8s, with an architecture supporting both), TLS (rustls + aws-lc-rs, PQ hybrid X25519MLKEM768, FIPS option), policy (Cedar; Wasm/wasmtime in Phase 2), observability (OTLP + Prometheus), distributed rate limit (Redis), security defaults (mTLS, OAuth2.1/OIDC, JWKS rotation, audit log, no plaintext secrets), AI/MCP/A2A phasing.
2. **Cargo workspace** with crates `gateway-core`, `gateway-config`, `gateway-plugins`, `gateway-control-plane`, `gateway-cli`. Only the Phase 0 behaviour is implemented; plugins and control-plane crates may be skeletons.
3. **PoC data plane**:
   - Routing by host/path/method/header.
   - Load balancing: round-robin and least-connections; health checks.
   - Auth: JWT validated via JWKS, and API key.
   - Local token-bucket rate limit per consumer/route.
   - YAML config hot reload without dropping connections.
   - WebSocket proxy and SSE streaming (no buffering, correct incremental delivery).
   - Prometheus metrics and OTLP traces.
4. **CI**: cargo fmt --check, clippy -D warnings, cargo test, cargo deny, cargo audit; cargo-fuzz target for the config parser.
5. **Benchmark** (wrk/oha or k6) vs NGINX on identical hardware: RPS, p50/p99 latency overhead, CPU, RAM; written report with methodology and reproduction steps.
6. README with `docker compose up` instructions and sample upstream(s).

## 4. Out of scope
HTTP/3, Wasm plugins, AI Gateway, developer portal, multi-region, Redis distributed rate limit implementation, Cedar implementation, control-plane functionality, Gateway API implementation (design only in ADR).

## 5. Acceptance criteria (testable)
| # | Criterion | Verification |
|---|---|---|
| A1 | ADR approved, with 3-option comparison, reasons, risks | Reviewer sign-off on PR |
| A2 | `docker compose up` starts gateway + sample upstream; README steps work | Run it; curl routed request returns 200 |
| A3 | Routing, LB (RR, least-conn), health check (unhealthy backend ejected, recovered), JWT/JWKS, API key (401/403 on invalid), rate limit (429 over limit) | Automated unit/integration tests |
| A4 | WebSocket echo and SSE events delivered incrementally | Integration tests |
| A5 | /metrics exposes Prometheus metrics; OTLP spans received by a collector | Test or documented manual check |
| A6 | CI green: fmt, clippy -D warnings, test, deny, audit; no high/critical advisories | CI run |
| A7 | Fuzz target for config parser exists, builds, and runs a smoke run in CI (or documented scheduled job) | CI/fuzz log |
| A8 | Benchmark on 4 vCPU, payload ≤ 1 KB, no plugins: p99 overhead vs direct upstream ≤ 2 ms; idle RAM ≤ 100 MB with 1,000 routes; comparison report vs NGINX | Benchmark report with raw data |
| A9 | 1,000 consecutive hot reloads under 10k RPS: zero 5xx | Load test script and logs |

## 6. Assumptions and open points (defaults chosen; flag if wrong)
- "p99 overhead" = p99 via gateway minus p99 direct to the same upstream, same load profile; load rate for the test to be fixed in the report (assumed moderate, below saturation).
- 10k RPS hot-reload test and benchmark need a 4 vCPU machine; if CI runners cannot do it, these run manually/on a dedicated runner and results are attached.
- Hot reload trigger: file watch and/or SIGHUP; invalid config must be rejected, keeping the old config.
- Pingora supports Linux/macOS builds; a Docker image targets Linux. Pingora's rustls support is limited/experimental, so the TLS choice (rustls+aws-lc-rs vs the Pingora-supported TLS backend) must be checked in a PoC spike and recorded as an ADR risk.
- cargo-audit/deny exceptions must be documented with justification, never silent.
- Secrets (JWKS URLs credentials, API keys) must not be stored in plaintext in sample configs beyond hashed/env-referenced values.
- License is TBD; deny.toml needs an allowed license list, to be confirmed by the owner.

## 7. Risks
Pingora API stability/documentation, TLS backend limits, hot reload under load meeting zero 5xx, performance target depending on hardware, fuzz/CI time.
