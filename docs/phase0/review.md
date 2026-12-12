# Review độc lập – Giai đoạn 0 (api-gateway-rust)

## Kết luận: **REJECT** (có blocker – chưa đạt tiêu chí nghiệm thu)

Bản giao chỉ là phần nền (workspace, parser/validator/route matcher, vài primitive LB/token bucket, ADR, CI, fuzz target). Phần lõi của Giai đoạn 0 chưa có. Bản giao đã nói rõ điều này; review xác nhận nhận định đó.

## Bằng chứng kiểm thử
- Môi trường review không có `cargo` (`cargo: command not found`) nên **tôi không tự chạy lại** fmt/clippy/test. Kết quả "6 unit test pass" chỉ lấy từ báo cáo của bước implement, chưa được kiểm chứng độc lập.
- `cargo deny`, `cargo audit`, `cargo fuzz`: chưa từng chạy (chỉ có cấu hình CI). Không có bằng chứng "không có cảnh báo high/critical".
- Không có benchmark, không có test hot reload. Không có số liệu nào để nghiệm thu.

## Phát hiện

### Blocker
1. **Không có data plane / PoC** – `gateway-core` chỉ chứa hàm thuần; không có Pingora proxy, JWT/JWKS, health check thực, hot reload, WebSocket/SSE, Prometheus/OTLP. `gateway run` chưa làm. Vị trí: `crates/gateway-core/src/lib.rs`, `crates/gateway-cli/src/main.rs`. Fix: dựng proxy Pingora ở môi trường có cmake, nối với `RouteTable`, RR/least-conn, token bucket.
2. **Thiếu `docker compose up` + README hướng dẫn + upstream mẫu** (tiêu chí nghiệm thu). Fix: thêm `docker-compose.yml`, Dockerfile, config mẫu, README.
3. **Thiếu benchmark so với NGINX** (p99 overhead ≤ 2 ms, RAM idle ≤ 100 MB với 1.000 route) và **test hot reload 1.000 lần dưới 10k RPS không 5xx**. Fix: script oha/wrk/k6 + báo cáo trên máy 4 vCPU; lưu kết quả thật vào repo.
4. **ADR chưa được duyệt** (Status: Proposed) – tiêu chí yêu cầu ADR được duyệt. Cần người duyệt.

### Major
5. **CI chưa được chứng minh xanh**; `deny.toml` có danh sách license tạm (TODO), license dự án chưa quyết định; thiếu mục `[advisories]` ignore/severity rõ ràng và `cargo audit` chưa có lockfile-check thực tế. Fix: chạy cục bộ, chốt allow-list.
6. **Fuzz CI** dùng `cargo install cargo-fuzz` mỗi lần (chậm) và chỉ 60s; chấp nhận cho PoC nhưng nên cache và có corpus.
7. **TLS spike (rustls + aws-lc-rs, X25519MLKEM768)** chưa làm; ADR ghi "pending spike". Pingora hỗ trợ rustls còn experimental – rủi ro đã nêu nhưng chưa được kiểm chứng.

### Minor / nhận xét code
8. `RoundRobin::pick` fail-open khi không có endpoint khỏe (có test) – hợp lý nhưng cần ghi vào tài liệu hành vi; `s % n` khi `AtomicUsize` tràn vẫn an toàn.
9. `least_conn` indexing `healthy[i]` theo độ dài `inflight`: panic nếu hai slice khác độ dài. Fix: dùng `healthy.get(i)` hoặc assert/typed struct.
10. `TokenBucket::allow` cập nhật `last` kể cả khi từ chối – đúng; nhưng chưa có state theo consumer/route và chưa thread-safe (cần `Mutex`/sharded map khi tích hợp).
11. `ct_eq` so sánh độ dài trước nên chỉ an toàn vì đã băm SHA-256 độ dài cố định; nên ghi chú bắt buộc băm trước khi so sánh, hoặc dùng crate `subtle`.
12. Control-plane và plugins là crate rỗng (đúng phạm vi PoC nhưng chưa có tính "data plane chạy khi control plane lỗi").

## Điểm tốt
- Cấu trúc workspace 5 crate đúng yêu cầu; ADR so sánh 3 phương án, có rủi ro; không commit secret; API key lưu dạng hash.

## Việc cần bổ sung để được duyệt
Data plane PoC đầy đủ; docker compose + README; benchmark vs NGINX + test reload 1.000 lần; chạy thật và đính kèm log fmt/clippy/test/deny/audit/fuzz; chốt license; duyệt ADR; TLS spike.
