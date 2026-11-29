//! axum routes and the embedded frontend.

use crate::app::Shared;
use axum::extract::{Path, State};
use axum::http::{header, StatusCode};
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

pub fn router(app: App) -> Router {
    Router::new()
        .route("/", get(index))
        .route("/assets/{*path}", get(asset))
        .route("/api/state", get(state))
        .route("/api/events", get(events))
        .route("/api/review", post(review))
        .route("/api/open", post(open))
        .route("/api/inbox", get(inbox))
        .route("/api/commit/{sha}", get(commit))
        .with_state(app)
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
}

async fn open(State(app): State<App>, Json(req): Json<OpenReq>) -> Response {
    match app.open(&req.url) {
        Ok(gen) => (StatusCode::ACCEPTED, Json(json!({"generation": gen}))).into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, Json(json!({"error": format!("{e:#}")}))).into_response(),
    }
}

async fn inbox() -> Response {
    Json(crate::provider::inbox().await).into_response()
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
