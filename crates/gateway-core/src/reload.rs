//! Hot reload: poll the file (and SIGHUP); invalid config keeps the old snapshot.
use crate::metrics::Metrics;
use crate::sha256_hex;
use crate::state::Runtime;
use arc_swap::ArcSwap;
use std::path::Path;

/// Returns the new content hash when the file changed (whether or not it was valid).
pub fn try_reload(
    path: &Path,
    rt: &ArcSwap<Runtime>,
    metrics: &Metrics,
    last_hash: &str,
) -> Option<String> {
    let src = std::fs::read_to_string(path).ok()?;
    let h = sha256_hex(&src);
    if h == last_hash {
        return None;
    }
    let res = gateway_config::parse(&src)
        .map_err(|e| e.to_string())
        .and_then(|cfg| Runtime::build(cfg, Some(&rt.load())));
    match res {
        Ok(new) => {
            if new.cfg.listen != rt.load().cfg.listen || new.cfg.admin != rt.load().cfg.admin {
                log::warn!("listen/admin changes need a restart; ignored");
            }
            rt.store(std::sync::Arc::new(new));
            metrics.reloads.with_label_values(&["ok"]).inc();
            log::info!("config reloaded");
        }
        Err(e) => {
            metrics.reloads.with_label_values(&["error"]).inc();
            log::error!("config reload failed, keeping previous config: {e}");
        }
    }
    Some(h)
}
