//! Assemble the Pingora server: proxy, admin (/metrics), maintenance (health/reload/JWKS).
use crate::health;
use crate::metrics::Metrics;
use crate::proxy::Gateway;
use crate::reload::try_reload;
use crate::sha256_hex;
use crate::state::Runtime;
use arc_swap::ArcSwap;
use async_trait::async_trait;
use pingora::apps::http_app::ServeHttp;
use pingora::protocols::http::ServerSession;
use pingora::server::{configuration::ServerConf, Server, ShutdownWatch};
use pingora::services::background::{background_service, BackgroundService};
use pingora::services::listening::Service;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

struct Admin {
    metrics: Arc<Metrics>,
}

#[async_trait]
impl ServeHttp for Admin {
    async fn response(&self, s: &mut ServerSession) -> http::Response<Vec<u8>> {
        let (code, ctype, body) = match s.req_header().uri.path() {
            "/metrics" => (200, "text/plain; version=0.0.4", self.metrics.render()),
            "/healthz" => (200, "text/plain", b"ok\n".to_vec()),
            _ => (404, "text/plain", b"not found\n".to_vec()),
        };
        http::Response::builder()
            .status(code)
            .header("content-type", ctype)
            .header("content-length", body.len())
            .body(body)
            .unwrap_or_default()
    }
}

struct Maintenance {
    path: PathBuf,
    rt: Arc<ArcSwap<Runtime>>,
    metrics: Arc<Metrics>,
    initial_hash: String,
}

#[async_trait]
impl BackgroundService for Maintenance {
    async fn start(&self, mut shutdown: ShutdownWatch) {
        let mut hash = self.initial_hash.clone();
        let mut tick = tokio::time::interval(Duration::from_millis(500));
        let mut hup = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::hangup()).ok();
        let mut last_jwks = std::time::Instant::now() - Duration::from_secs(86_400);
        loop {
            tokio::select! {
                _ = shutdown.changed() => return,
                _ = tick.tick() => {}
                _ = async { match hup.as_mut() { Some(h) => { h.recv().await; } None => std::future::pending().await } } => {}
            }
            if let Some(h) = try_reload(&self.path, &self.rt, &self.metrics, &hash) {
                hash = h;
            }
            let rt = self.rt.load_full();
            health::run_due(&rt, &self.metrics).await;
            if let (Some(j), Some(cfg)) = (&rt.jwks, &rt.cfg.jwt) {
                let every = Duration::from_secs(cfg.jwks_refresh_secs.max(5));
                if j.needs_initial_fetch() || last_jwks.elapsed() >= every {
                    last_jwks = std::time::Instant::now();
                    if let Err(e) = j.refresh().await {
                        log::warn!("jwks refresh failed (keeping cached keys): {e}");
                    }
                }
            }
        }
    }
}

/// Build (but do not run) the gateway server from a config file.
pub fn build_server(config_path: &str) -> Result<Server, String> {
    // Pingora's rustls path installs `ring` (no PQ) unless a provider is already
    // installed. Install aws-lc-rs first to get X25519MLKEM768 (ADR 0001 spike).
    #[cfg(feature = "tls-rustls")]
    if rustls::crypto::aws_lc_rs::default_provider()
        .install_default()
        .is_err()
    {
        log::warn!("a rustls crypto provider was already installed");
    }
    let src = std::fs::read_to_string(config_path).map_err(|e| format!("read config: {e}"))?;
    let cfg = gateway_config::parse(&src).map_err(|e| e.to_string())?;
    let listen = cfg.listen.clone();
    let shutdown = cfg.shutdown.clone();
    let admin_addr = cfg.admin.listen.clone();
    let rt = Arc::new(ArcSwap::from_pointee(Runtime::build(cfg, None)?));
    let metrics = Arc::new(Metrics::new());

    let conf = ServerConf {
        threads: 2,
        grace_period_seconds: Some(shutdown.grace_period_seconds),
        graceful_shutdown_timeout_seconds: Some(shutdown.graceful_shutdown_timeout_seconds),
        ..ServerConf::default()
    };
    let mut server = Server::new_with_opt_and_conf(None, conf);
    server.bootstrap();

    let mut proxy = pingora::proxy::http_proxy_service(
        &server.configuration,
        Gateway {
            rt: rt.clone(),
            metrics: metrics.clone(),
            tracer: crate::otel::Tracer::from_env().map(Arc::new),
        },
    );
    match &listen.tls {
        None => proxy.add_tcp(&listen.http),
        #[cfg(any(feature = "tls-rustls", feature = "tls-boring"))]
        Some(t) => {
            // Pingora's rustls path installs `ring` (no PQ) unless a provider is already
            // installed. Install aws-lc-rs first to get X25519MLKEM768 (ADR 0001 spike).
            proxy
                .add_tls(&listen.http, &t.cert, &t.key)
                .map_err(|e| format!("tls listener: {e}"))?
        }
        #[cfg(not(any(feature = "tls-rustls", feature = "tls-boring")))]
        Some(_) => {
            return Err("listen.tls needs a build with feature tls-rustls or tls-boring".into())
        }
    }
    server.add_service(proxy);

    let mut admin = Service::new(
        "admin".to_string(),
        Admin {
            metrics: metrics.clone(),
        },
    );
    admin.add_tcp(&admin_addr);
    server.add_service(admin);

    server.add_service(background_service(
        "maintenance",
        Maintenance {
            path: PathBuf::from(config_path),
            rt,
            metrics,
            initial_hash: sha256_hex(&src),
        },
    ));
    Ok(server)
}
