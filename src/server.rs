//! axum routes and the embedded frontend.

use crate::app::Shared;
use axum::extract::{Path, State};
use axum::extract::Request;
use axum::http::{header, HeaderMap, Method, StatusCode};
use axum::middleware::{self, Next};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use futures_util::stream::{self, Stream};
use rust_embed::RustEmbed;
use serde::Deserialize;
use serde_json::json;
use std::convert::Infallible;
use std::sync::Arc;
use std::time::Duration;

/// Whatever is in `web/` at build time is served: `index.html` at `/`, the rest under `/assets/`.
#[derive(RustEmbed)]
#[folder = "web/"]
struct Web;

type App = Arc<Shared>;

/// Loopback-only access control: a web page on another origin must not be able to read the state or
/// trigger reviews (DNS rebinding and cross-site POSTs).
#[derive(Clone)]
struct Guard {
    hosts: Arc<Vec<String>>,
    origins: Arc<Vec<String>>,
}

impl Guard {
    fn new(port: u16) -> Guard {
        let names = ["127.0.0.1", "localhost"];
        Guard {
            hosts: Arc::new(names.iter().map(|n| format!("{n}:{port}")).collect()),
            origins: Arc::new(names.iter().map(|n| format!("http://{n}:{port}")).collect()),
        }
    }

    /// `Err((status, message))` when the request must be rejected.
    fn check(&self, method: &Method, headers: &HeaderMap) -> Result<(), (StatusCode, &'static str)> {
        let host = headers.get(header::HOST).and_then(|v| v.to_str().ok()).unwrap_or("");
        if !self.hosts.iter().any(|h| h.eq_ignore_ascii_case(host)) {
            return Err((StatusCode::FORBIDDEN, "forbidden: unexpected Host header"));
        }
        if let Some(o) = headers.get(header::ORIGIN) {
            let o = o.to_str().unwrap_or("");
            if !self.origins.iter().any(|a| a.eq_ignore_ascii_case(o)) {
                return Err((StatusCode::FORBIDDEN, "forbidden: cross-origin request"));
            }
        }
        if method == Method::POST {
            let ct = headers.get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or("");
            let essence = ct.split(';').next().unwrap_or("").trim();
            if !essence.eq_ignore_ascii_case("application/json") {
                return Err((StatusCode::UNSUPPORTED_MEDIA_TYPE, "POST requires Content-Type: application/json"));
            }
        }
        Ok(())
    }
}

async fn guard(State(g): State<Guard>, req: Request, next: Next) -> Response {
    match g.check(req.method(), req.headers()) {
        Ok(()) => next.run(req).await,
        Err((code, msg)) => (code, Json(json!({"error": msg}))).into_response(),
    }
}

pub fn router(app: App, port: u16) -> Router {
    Router::new()
        .route("/", get(index))
        .route("/assets/{*path}", get(asset))
        .route("/api/state", get(state))
        .route("/api/events", get(events))
        .route("/api/review", post(review))
        .route("/api/open", post(open))
        .route("/api/ask", post(ask))
        .route("/api/inbox", get(inbox))
        .route("/api/session", get(session))
        .route("/api/commit/{sha}", get(commit))
        .with_state(app)
        .layer(middleware::from_fn_with_state(Guard::new(port), guard))
}

async fn index() -> Response {
    match Web::get("index.html") {
        Some(f) => {
            let mut r = Html(f.data.into_owned()).into_response();
            r.headers_mut().insert(header::CACHE_CONTROL, "no-cache".parse().unwrap());
            r
        }
        None => (StatusCode::NOT_FOUND, "frontend not embedded: web/index.html was missing at build time").into_response(),
    }
}

async fn asset(Path(path): Path<String>) -> Response {
    match Web::get(&path) {
        Some(f) => {
            let mime = f.metadata.mimetype().to_string();
            (
                [(header::CONTENT_TYPE, mime), (header::CACHE_CONTROL, "no-cache".to_string())],
                f.data.into_owned(),
            )
                .into_response()
        }
        None => (StatusCode::NOT_FOUND, "not found").into_response(),
    }
}

async fn state(State(app): State<App>) -> Response {
    let mut r = Json(app.snapshot()).into_response();
    r.headers_mut().insert(header::CACHE_CONTROL, "no-store".parse().unwrap());
    r
}

async fn events(State(app): State<App>) -> Sse<impl Stream<Item = Result<Event, Infallible>>> {
    let rx = app.subscribe();
    let s = stream::unfold((rx, app, true), |(mut rx, app, first)| async move {
        if !first {
            if rx.changed().await.is_err() {
                return None;
            }
            // Coalesce bursts of updates.
            tokio::time::sleep(Duration::from_millis(250)).await;
            rx.borrow_and_update();
        }
        let ev = Event::default().event("state").json_data(app.snapshot()).unwrap_or_else(|_| Event::default());
        Some((Ok(ev), (rx, app, false)))
    });
    Sse::new(s).keep_alive(KeepAlive::default())
}

async fn review(State(app): State<App>) -> Response {
    match app.start_review() {
        Ok(()) => (StatusCode::ACCEPTED, Json(json!({"status": "running"}))).into_response(),
        Err(e) => (StatusCode::CONFLICT, Json(json!({"error": e}))).into_response(),
    }
}

#[derive(Deserialize)]
struct OpenReq {
    url: String,
    #[serde(default)]
    refresh: bool,
}

async fn open(State(app): State<App>, Json(req): Json<OpenReq>) -> Response {
    match app.open(&req.url, req.refresh) {
        Ok(gen) => (StatusCode::ACCEPTED, Json(json!({"generation": gen}))).into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, Json(json!({"error": format!("{e:#}")}))).into_response(),
    }
}

async fn ask(State(app): State<App>, Json(req): Json<crate::ai::AskReq>) -> Response {
    match app.ask(req).await {
        Ok(a) => Json(a).into_response(),
        Err(crate::ai::AskError::Bad(m)) => (StatusCode::BAD_REQUEST, Json(json!({"error": m}))).into_response(),
        Err(crate::ai::AskError::Failed(m)) => (StatusCode::BAD_GATEWAY, Json(json!({"error": m}))).into_response(),
    }
}

async fn inbox(State(app): State<App>) -> Response {
    let inbox = crate::provider::inbox().await;
    let mut v = serde_json::to_value(&inbox).unwrap_or_else(|_| json!({}));
    v["session"] = json!(app.session());
    Json(v).into_response()
}

async fn session(State(app): State<App>) -> Response {
    Json(app.session()).into_response()
}

async fn commit(State(app): State<App>, Path(sha): Path<String>) -> Response {
    match app.commit_detail(&sha).await {
        Ok(d) => Json(d).into_response(),
        Err(e) => {
            let msg = format!("{e:#}");
            let code = if msg.contains("invalid commit sha") { StatusCode::BAD_REQUEST } else { StatusCode::BAD_GATEWAY };
            (code, Json(json!({"error": msg}))).into_response()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn h(pairs: &[(&str, &str)]) -> HeaderMap {
        let mut m = HeaderMap::new();
        for (k, v) in pairs {
            m.insert(header::HeaderName::from_bytes(k.as_bytes()).unwrap(), v.parse().unwrap());
        }
        m
    }

    #[test]
    fn guard_rules() {
        let g = Guard::new(7893);
        let get = Method::GET;
        assert!(g.check(&get, &h(&[("host", "127.0.0.1:7893")])).is_ok());
        assert!(g.check(&get, &h(&[("host", "localhost:7893")])).is_ok());
        assert!(g.check(&get, &h(&[("host", "evil.example:7893")])).is_err());
        assert!(g.check(&get, &h(&[("host", "127.0.0.1:80")])).is_err());
        assert!(g.check(&get, &h(&[])).is_err());
        assert!(g.check(&get, &h(&[("host", "localhost:7893"), ("origin", "http://localhost:7893")])).is_ok());
        assert!(g.check(&get, &h(&[("host", "localhost:7893"), ("origin", "https://evil.example")])).is_err());
        assert!(g.check(&get, &h(&[("host", "localhost:7893"), ("origin", "null")])).is_err());
        let post = Method::POST;
        let ok = [("host", "localhost:7893"), ("content-type", "application/json; charset=utf-8")];
        assert!(g.check(&post, &h(&ok)).is_ok());
        assert_eq!(g.check(&post, &h(&[("host", "localhost:7893")])).unwrap_err().0, StatusCode::UNSUPPORTED_MEDIA_TYPE);
        assert!(g.check(&post, &h(&[("host", "localhost:7893"), ("content-type", "text/plain")])).is_err());
    }
}
