//! Plugin API skeleton (Wasm plugins arrive in Phase 2).
pub trait Plugin: Send + Sync {
    fn name(&self) -> &str;
}
