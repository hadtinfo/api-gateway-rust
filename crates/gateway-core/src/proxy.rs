//! Pingora `ProxyHttp` implementation: route, authenticate, rate-limit, balance.
use crate::auth::{check_api_key, JwtError};
use crate::metrics::Metrics;
use crate::otel::{now_ns, parse_traceparent, SpanData, Tracer};
use crate::state::{Runtime, UpstreamState};
use arc_swap::ArcSwap;
use async_trait::async_trait;
use gateway_config::{AuthMode, ReqView};
use pingora::http::{RequestHeader, ResponseHeader};
use pingora::prelude::*;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Instant;

pub struct Gateway {
    pub rt: Arc<ArcSwap<Runtime>>,
    pub metrics: Arc<Metrics>,
    pub tracer: Option<Arc<Tracer>>,
}

pub struct Ctx {
    rt: Option<Arc<Runtime>>,
    route: String,
    consumer: Option<String>,
    up: Option<(Arc<UpstreamState>, usize)>,
    start: Instant,
    start_ns: u64,
    trace: Option<(String, Option<String>, String)>, // trace id, parent span, own span id
}

impl Drop for Ctx {
    fn drop(&mut self) {
        if let Some((u, i)) = self.up.take() {
            u.inflight[i].fetch_sub(1, Ordering::Relaxed);
        }
    }
}

async fn reply(
    s: &mut Session,
    code: u16,
    msg: &str,
    extra: &[(&'static str, String)],
) -> Result<()> {
    let body = format!("{{\"error\":\"{msg}\"}}");
    let mut h = ResponseHeader::build(code, None)?;
    h.insert_header("content-type", "application/json")?;
    h.insert_header("content-length", body.len().to_string())?;
    for (k, v) in extra {
        h.insert_header(*k, v.as_str())?;
    }
    s.write_response_header(Box::new(h), false).await?;
    s.write_response_body(Some(body.into()), true).await
}

fn bearer(req: &RequestHeader) -> Option<&str> {
    let v = req.headers.get("authorization")?.to_str().ok()?;
    v.strip_prefix("Bearer ")
        .or_else(|| v.strip_prefix("bearer "))
}

#[async_trait]
impl ProxyHttp for Gateway {
    type CTX = Ctx;
    fn new_ctx(&self) -> Ctx {
        Ctx {
            rt: None,
            route: "unmatched".into(),
            consumer: None,
            up: None,
            start: Instant::now(),
            start_ns: now_ns(),
            trace: None,
        }
    }

    async fn request_filter(&self, s: &mut Session, ctx: &mut Ctx) -> Result<bool> {
        self.metrics.active.inc();
        if let Some(t) = &self.tracer {
            let inbound = s
                .req_header()
                .headers
                .get("traceparent")
                .and_then(|v| v.to_str().ok())
                .and_then(parse_traceparent);
            ctx.trace = Some(match inbound {
                Some((tid, parent)) => (tid, Some(parent), t.new_span_id()),
                None => (t.new_trace_id(), None, t.new_span_id()),
            });
        }
        let rt = self.rt.load_full();
        let req = s.req_header();
        let host = req
            .headers
            .get("host")
            .and_then(|h| h.to_str().ok())
            .or_else(|| req.uri.authority().map(|a| a.as_str()))
            .unwrap_or("")
            .to_string();
        let hdrs = req.headers.clone();
        let getter = move |k: &str| {
            hdrs.get(k)
                .and_then(|v| v.to_str().ok())
                .map(str::to_string)
        };
        let found = rt
            .routes
            .find(&ReqView {
                host: &host,
                path: req.uri.path(),
                method: req.method.as_str(),
                header: &getter,
            })
            .cloned();
        ctx.rt = Some(rt.clone());
        let Some(route) = found else {
            reply(s, 404, "no route", &[]).await?;
            return Ok(true);
        };
        ctx.route = route.name.clone();

        match route.auth {
            AuthMode::None => {}
            AuthMode::ApiKey => {
                let key = s
                    .req_header()
                    .headers
                    .get("x-api-key")
                    .and_then(|v| v.to_str().ok());
                ctx.consumer = key.and_then(|k| check_api_key(k, &rt.consumers));
            }
            AuthMode::Jwt => {
                if let (Some(tok), Some(jwks), Some(j)) =
                    (bearer(s.req_header()), &rt.jwks, &rt.cfg.jwt)
                {
                    match jwks
                        .verify(tok, j.issuer.as_deref(), j.audience.as_deref())
                        .await
                    {
                        Ok(sub) => ctx.consumer = Some(sub),
                        Err(JwtError::NoKey) | Err(JwtError::Invalid) => {}
                    }
                }
            }
        }
        if route.auth != AuthMode::None && ctx.consumer.is_none() {
            self.metrics
                .auth_failures
                .with_label_values(&[&route.name])
                .inc();
            reply(
                s,
                401,
                "unauthorized",
                &[("www-authenticate", "Bearer".to_string())],
            )
            .await?;
            return Ok(true);
        }

        if let Some(l) = rt.limiters.get(&route.name) {
            let key = ctx.consumer.clone().unwrap_or_else(|| {
                s.client_addr()
                    .and_then(|a| a.as_inet().map(|i| i.ip().to_string()))
                    .unwrap_or_default()
            });
            if let Err(after) = l.check(&key, Instant::now()) {
                self.metrics
                    .rate_limited
                    .with_label_values(&[&route.name])
                    .inc();
                reply(
                    s,
                    429,
                    "rate limited",
                    &[("retry-after", after.to_string())],
                )
                .await?;
                return Ok(true);
            }
        }
        Ok(false)
    }

    async fn upstream_peer(&self, _s: &mut Session, ctx: &mut Ctx) -> Result<Box<HttpPeer>> {
        let rt = ctx
            .rt
            .as_ref()
            .ok_or_else(|| Error::new(ErrorType::InternalError))?;
        let route = rt
            .cfg
            .routes
            .iter()
            .find(|r| r.name == ctx.route)
            .ok_or_else(|| Error::new(ErrorType::InternalError))?;
        let up = rt
            .upstreams
            .get(&route.upstream)
            .ok_or_else(|| Error::new(ErrorType::InternalError))?
            .clone();
        let i = up
            .pick()
            .ok_or_else(|| Error::new(ErrorType::ConnectNoRoute))?;
        up.inflight[i].fetch_add(1, Ordering::Relaxed);
        let mut peer = HttpPeer::new(up.endpoints[i].as_str(), false, String::new());
        peer.options.connection_timeout = Some(std::time::Duration::from_secs(3));
        ctx.up = Some((up, i));
        Ok(Box::new(peer))
    }

    async fn upstream_request_filter(
        &self,
        s: &mut Session,
        up: &mut RequestHeader,
        ctx: &mut Ctx,
    ) -> Result<()> {
        // never forward gateway credentials or spoofed identity headers
        up.remove_header("x-api-key");
        up.remove_header("x-consumer");
        if let Some(c) = &ctx.consumer {
            up.insert_header("x-consumer", c.as_str())?;
        }
        let ip = s
            .client_addr()
            .and_then(|a| a.as_inet().map(|i| i.ip().to_string()))
            .unwrap_or_default();
        up.insert_header("x-forwarded-for", ip)?;
        if let Some((tid, _, sid)) = &ctx.trace {
            up.insert_header("traceparent", format!("00-{tid}-{sid}-01"))?;
        }
        Ok(())
    }

    async fn logging(&self, s: &mut Session, _e: Option<&Error>, ctx: &mut Ctx) {
        let status = s
            .response_written()
            .map(|r| r.status.as_u16())
            .unwrap_or(502);
        if ctx.rt.is_some() {
            self.metrics.active.dec();
        }
        self.metrics
            .requests
            .with_label_values(&[&ctx.route, &status.to_string()])
            .inc();
        self.metrics
            .duration
            .observe(ctx.start.elapsed().as_secs_f64());
        if let (Some(t), Some((tid, parent, sid))) = (&self.tracer, ctx.trace.take()) {
            let method = s.req_header().method.to_string();
            t.record(SpanData {
                trace_id: tid,
                span_id: sid,
                parent,
                name: format!("{method} {}", ctx.route),
                start_ns: ctx.start_ns,
                end_ns: now_ns(),
                method,
                route: ctx.route.clone(),
                status,
            });
        }
        if let Some((u, i)) = ctx.up.take() {
            u.inflight[i].fetch_sub(1, Ordering::Relaxed);
        }
    }
}
