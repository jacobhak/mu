//! HTTP/1 front end for the loopback listener. TLS is the proxy's job.

use crate::broker::{Broker, Deliver};
use crate::error::{BAD_REQUEST, METHOD_NOT_ALLOWED, NOT_FOUND, OpError, TIMEOUT, TOO_LARGE, UNAUTHORIZED};
use crate::pwa;
use bytes::Bytes;
use http_body_util::{BodyExt, Full, Limited};
use hyper::body::Incoming;
use hyper::header::{AUTHORIZATION, CACHE_CONTROL, CONTENT_LENGTH, CONTENT_TYPE, HeaderValue, WWW_AUTHENTICATE};
use hyper::{Method, Request, Response, StatusCode, service::service_fn};
use hyper_util::rt::{TokioIo, TokioTimer};
use std::convert::Infallible;
use std::sync::Arc;
use std::time::Duration;
use tokio::net::TcpListener;
use tokio::sync::Semaphore;

pub const MAX_BODY_BYTES: usize = 4096;
const MAX_CONNECTIONS: usize = 64;
const IO_TIMEOUT: Duration = Duration::from_secs(10);

pub async fn serve<D: Deliver>(listener: TcpListener, broker: Arc<Broker<D>>) -> std::io::Result<()> {
    let slots = Arc::new(Semaphore::new(MAX_CONNECTIONS));
    loop {
        let (stream, _) = listener.accept().await?;
        let Ok(permit) = slots.clone().try_acquire_owned() else {
            continue;
        };
        let broker = broker.clone();
        tokio::spawn(async move {
            let svc = service_fn(move |req| {
                let broker = broker.clone();
                async move { Ok::<_, Infallible>(handle(&broker, req).await) }
            });
            let conn = hyper::server::conn::http1::Builder::new()
                .timer(TokioTimer::new())
                .header_read_timeout(IO_TIMEOUT)
                .serve_connection(TokioIo::new(stream), svc);
            let _ = conn.await;
            drop(permit);
        });
    }
}

async fn handle<D: Deliver>(broker: &Broker<D>, req: Request<Incoming>) -> Response<Full<Bytes>> {
    let path = req.uri().path().to_string();
    if broker.web_vapid_key().is_some()
        && let Some(asset) = pwa::get(&path)
    {
        if req.method() != Method::GET && req.method() != Method::HEAD {
            return error_reply(&METHOD_NOT_ALLOWED);
        }
        let body = if req.method() == Method::HEAD { Bytes::new() } else { Bytes::from_static(asset.body) };
        let mut r = Response::new(Full::new(body));
        *r.status_mut() = StatusCode::OK;
        r.headers_mut().insert(CONTENT_TYPE, HeaderValue::from_static(asset.content_type));
        r.headers_mut().insert(CACHE_CONTROL, HeaderValue::from_static(asset.cache_control));
        if asset.service_worker_allowed {
            r.headers_mut().insert("service-worker-allowed", HeaderValue::from_static("/"));
        }
        return r;
    }
    if path == "/web/vapid-key" {
        if req.method() != Method::GET {
            return error_reply(&METHOD_NOT_ALLOWED);
        }
        let Some(key) = broker.web_vapid_key() else {
            return error_reply(&NOT_FOUND);
        };
        let mut r = reply(StatusCode::OK, serde_json::json!({ "public_key": key }).to_string());
        r.headers_mut().insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
        return r;
    }
    if path == "/web/subscribe" {
        if req.method() != Method::POST {
            return error_reply(&METHOD_NOT_ALLOWED);
        }
        if broker.web_vapid_key().is_none() {
            return error_reply(&NOT_FOUND);
        }
        return match read_body(req).await.and_then(|b| broker.web_subscribe(&b, crate::store::now())) {
            Ok(body) => reply(StatusCode::OK, body),
            Err(e) => error_reply(&e),
        };
    }
    match route_v1(broker, &path, req).await {
        Ok(body) => reply(StatusCode::OK, body),
        Err(e) => error_reply(&e),
    }
}

async fn route_v1<D: Deliver>(broker: &Broker<D>, path: &str, req: Request<Incoming>) -> Result<String, OpError> {
    let op = path
        .strip_prefix("/v1/")
        .filter(|o| matches!(*o, "publish" | "enroll" | "refresh" | "pair" | "remove" | "resolve"));
    let op = op.ok_or(NOT_FOUND)?;
    if req.method() != Method::POST {
        return Err(METHOD_NOT_ALLOWED);
    }
    let auth = req.headers().get(AUTHORIZATION).and_then(|v| v.to_str().ok());
    // Authenticate before reading the body; each credential serves only its own ops.
    let publisher = if op == "publish" {
        Some(broker.publisher(auth).ok_or(UNAUTHORIZED)?)
    } else if broker.is_enroller(auth) {
        None
    } else {
        return Err(UNAUTHORIZED);
    };
    let body = read_body(req).await?;
    match publisher {
        Some(p) => broker.publish(p, &body).await,
        None if op == "pair" => broker.pair(&body, crate::store::now()),
        None if matches!(op, "enroll" | "refresh") && !broker.apns_enabled() => Err(NOT_FOUND),
        None => broker.store.account_op(op, &body, crate::store::now()),
    }
}

async fn read_body(req: Request<Incoming>) -> Result<Bytes, OpError> {
    let declared =
        req.headers().get(CONTENT_LENGTH).and_then(|v| v.to_str().ok()).and_then(|v| v.parse::<usize>().ok());
    if declared.is_some_and(|n| n > MAX_BODY_BYTES) {
        return Err(TOO_LARGE);
    }
    tokio::time::timeout(IO_TIMEOUT, Limited::new(req.into_body(), MAX_BODY_BYTES).collect())
        .await
        .map_err(|_| TIMEOUT)?
        .map_err(|e| if e.is::<http_body_util::LengthLimitError>() { TOO_LARGE } else { BAD_REQUEST })
        .map(|c| c.to_bytes())
}

fn reply(status: StatusCode, body: String) -> Response<Full<Bytes>> {
    let mut r = Response::new(Full::new(Bytes::from(body)));
    *r.status_mut() = status;
    r.headers_mut().insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
    r
}

fn error_reply(e: &OpError) -> Response<Full<Bytes>> {
    let status = StatusCode::from_u16(e.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    let mut r = reply(status, e.body());
    if e.status == 401 {
        r.headers_mut().insert(WWW_AUTHENTICATE, HeaderValue::from_static("Bearer"));
    }
    r
}
