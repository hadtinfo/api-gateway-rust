//! Control plane skeleton (axum API in a later phase). Data plane must not depend on it at runtime.
pub fn healthz() -> &'static str {
    "ok"
}
