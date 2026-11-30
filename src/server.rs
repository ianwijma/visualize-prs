//! axum routes and the embedded frontend.

use crate::app::{EditorError, FileError, ReviewError, ReviewOpts, Shared, TargetError};
use axum::body::Bytes;
use axum::extract::Query;
use axum::extract::{Path, State};
use axum::extract::Request;
use axum::http::{header, HeaderMap, Method, StatusCode};
use axum::middleware::{self, Next};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use futures_util::stream;
use rust_embed::RustEmbed;
use serde::Deserialize;
use serde_json::json;
use std::convert::Infallible;
use std::sync::Arc;
use std::time::Duration;

/// Whatever is in `web/` at build time is served: `index.html` at `/`, the rest under `/assets/`.
///
/// `web/dev/` (mock-mode fixtures, possibly real PR dumps) is never embedded in release builds; debug builds read
/// `web/` from disk and so can still serve it for mock mode.
#[derive(RustEmbed)]
#[folder = "web/"]
#[cfg_attr(not(debug_assertions), exclude = "dev/*")]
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
    fn check(&self, method: &Method, path: &str, headers: &HeaderMap) -> Result<(), (StatusCode, &'static str)> {
        // Exactly one Host header: a second one could be the one a proxy or the app actually honours.
        let mut hosts = headers.get_all(header::HOST).iter();
        let host = match (hosts.next(), hosts.next()) {
            (Some(h), None) => h.to_str().unwrap_or(""),
            _ => "",
        };
        if !self.hosts.iter().any(|h| h.eq_ignore_ascii_case(host)) {
            return Err((StatusCode::FORBIDDEN, "forbidden: unexpected Host header"));
        }
        // Cross-site subresource requests (<img src=/api/inbox>) carry no Origin but do carry Sec-Fetch-Site.
        if path.starts_with("/api/") {
            if let Some(site) = headers.get("sec-fetch-site") {
                let site = site.to_str().unwrap_or("");
                if !site.eq_ignore_ascii_case("same-origin") && !site.eq_ignore_ascii_case("none") {
                    return Err((StatusCode::FORBIDDEN, "forbidden: cross-site request"));
                }
            }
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

const CSP: &str = "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; \
connect-src 'self'; frame-ancestors 'none'; base-uri 'none'; form-action 'none'";

/// Security headers on every response, including rejections.
fn harden(r: &mut Response) {
    let h = r.headers_mut();
    h.insert(header::CONTENT_SECURITY_POLICY, header::HeaderValue::from_static(CSP));
    h.insert(header::X_FRAME_OPTIONS, header::HeaderValue::from_static("DENY"));
    h.insert(header::X_CONTENT_TYPE_OPTIONS, header::HeaderValue::from_static("nosniff"));
    h.insert(header::REFERRER_POLICY, header::HeaderValue::from_static("no-referrer"));
}

async fn guard(State(g): State<Guard>, req: Request, next: Next) -> Response {
    let mut resp = match g.check(req.method(), req.uri().path(), req.headers()) {
        Ok(()) => next.run(req).await,
        Err((code, msg)) => (code, Json(json!({"error": msg}))).into_response(),
    };
    harden(&mut resp);
    resp
}

pub fn router(app: App, port: u16) -> Router {
    Router::new()
        .route("/", get(index))
        .route("/assets/{*path}", get(asset))
        .route("/api/state", get(state))
        .route("/api/events", get(events))
        .route("/api/file", get(file))
        .route("/api/review", post(review))
        .route("/api/open", post(open))
        .route("/api/issue-check", post(issue_check))
        .route("/api/cache/clear", post(cache_clear))
        .route("/api/open-editor", post(open_editor))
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

#[derive(Deserialize)]
struct PrQuery {
    pr: Option<String>,
}

fn unknown_pr(e: TargetError) -> Response {
    (StatusCode::NOT_FOUND, Json(json!({"error": e.to_string()}))).into_response()
}

/// `?pr=<url>`: that PR's state (404 JSON if it is not in this session); without `pr`: the active PR.
async fn state(State(app): State<App>, Query(q): Query<PrQuery>) -> Response {
    match app.snapshot_pr(q.pr.as_deref()) {
        Ok(st) => {
            let mut r = Json(st).into_response();
            r.headers_mut().insert(header::CACHE_CONTROL, "no-store".parse().unwrap());
            r
        }
        Err(e) => unknown_pr(e),
    }
}

/// SSE of `state` events for `?pr=<url>` (its own change channel; 404 JSON if unknown) or the active PR.
async fn events(State(app): State<App>, Query(q): Query<PrQuery>) -> Response {
    let rx = match app.subscribe_pr(q.pr.as_deref()) {
        Ok(rx) => rx,
        Err(e) => return unknown_pr(e),
    };
    let pr = q.pr.clone();
    let s = stream::unfold((rx, app, pr, true), |(mut rx, app, pr, first)| async move {
        if !first {
            if rx.changed().await.is_err() {
                return None;
            }
            // Coalesce bursts of updates.
            tokio::time::sleep(Duration::from_millis(250)).await;
            rx.borrow_and_update();
        }
        // The PR may have been discarded (refresh): end the stream, the client reconnects.
        let st = app.snapshot_pr(pr.as_deref()).ok()?;
        let ev = Event::default().event("state").json_data(st).unwrap_or_else(|_| Event::default());
        Some((Ok::<Event, Infallible>(ev), (rx, app, pr, false)))
    });
    Sse::new(s).keep_alive(KeepAlive::default()).into_response()
}

#[derive(Deserialize)]
struct FileQuery {
    pr: Option<String>,
    path: String,
}

/// Head content of one changed file: `{ path, content, truncated }` (1 MB cap).
async fn file(State(app): State<App>, Query(q): Query<FileQuery>) -> Response {
    match app.file_content(q.pr.as_deref(), &q.path).await {
        Ok(f) => {
            let mut r = Json(f).into_response();
            r.headers_mut().insert(header::CACHE_CONTROL, "no-store".parse().unwrap());
            r
        }
        Err(FileError::NotFound(m)) => (StatusCode::NOT_FOUND, Json(json!({"error": m}))).into_response(),
        Err(FileError::Binary) => (StatusCode::UNSUPPORTED_MEDIA_TYPE, Json(json!({"error": "binary file"}))).into_response(),
        Err(FileError::Failed(m)) => (StatusCode::BAD_GATEWAY, Json(json!({"error": m}))).into_response(),
    }
}

#[derive(Deserialize, Default)]
struct ReviewReq {
    pr: Option<String>,
    agents: Option<Vec<String>>,
    /// Give the reviewers the project's conventions files (default: `--repo-rules`).
    repo_rules: Option<bool>,
    /// Bypass the cache and overwrite it.
    #[serde(default)]
    fresh: bool,
}

/// The body is optional (`{"pr": "<normalized url>"}`); an empty or unparsable body means the active PR.
async fn review(State(app): State<App>, body: Bytes) -> Response {
    let req: ReviewReq = serde_json::from_slice(&body).unwrap_or_default();
    match app.start_review(req.pr.as_deref(), req.agents.as_deref(), ReviewOpts { repo_rules: req.repo_rules, fresh: req.fresh }) {
        Ok(()) => (StatusCode::ACCEPTED, Json(json!({"status": "running"}))).into_response(),
        Err(e) => review_error(e),
    }
}

fn review_error(e: ReviewError) -> Response {
    match e {
        ReviewError::BadRequest(e) => (StatusCode::BAD_REQUEST, Json(json!({"error": e}))).into_response(),
        ReviewError::NotFound(e) => (StatusCode::NOT_FOUND, Json(json!({"error": e}))).into_response(),
        ReviewError::Conflict(e) => (StatusCode::CONFLICT, Json(json!({"error": e}))).into_response(),
    }
}

#[derive(Deserialize, Default)]
struct IssueCheckReq {
    pr: Option<String>,
    #[serde(default)]
    fresh: bool,
}

/// `POST /api/issue-check {pr, fresh?}`: compare the linked issues with the PR (one Sonnet call; on demand only).
async fn issue_check(State(app): State<App>, body: Bytes) -> Response {
    let req: IssueCheckReq = serde_json::from_slice(&body).unwrap_or_default();
    match app.start_issue_check(req.pr.as_deref(), req.fresh) {
        Ok(()) => (StatusCode::ACCEPTED, Json(json!({"status": "running"}))).into_response(),
        Err(e) => review_error(e),
    }
}

#[derive(Deserialize, Default)]
struct CacheClearReq {
    pr: Option<String>,
}

/// `POST /api/cache/clear {pr?}`: delete the temp-folder cache of one PR, or of all.
async fn cache_clear(State(app): State<App>, body: Bytes) -> Response {
    let req: CacheClearReq = serde_json::from_slice(&body).unwrap_or_default();
    match app.clear_cache(req.pr.as_deref()) {
        Ok(n) => Json(json!({"removed": n})).into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, Json(json!({"error": e}))).into_response(),
    }
}

#[derive(Deserialize)]
struct OpenEditorReq {
    pr: Option<String>,
    path: String,
    line: Option<u64>,
}

/// `POST /api/open-editor {pr, path, line}`: open a file of the PR in the editor, inside the matching local checkout.
async fn open_editor(State(app): State<App>, Json(req): Json<OpenEditorReq>) -> Response {
    match app.open_editor(req.pr.as_deref(), &req.path, req.line).await {
        Ok(o) => Json(o).into_response(),
        Err(e) => {
            let (code, m) = match e {
                EditorError::NotFound(m) => (StatusCode::NOT_FOUND, m),
                EditorError::BadPath(m) => (StatusCode::BAD_REQUEST, m),
                EditorError::Conflict(m) => (StatusCode::CONFLICT, m),
                EditorError::Unavailable(m) => (StatusCode::NOT_IMPLEMENTED, m),
                EditorError::Launch(m) => (StatusCode::BAD_GATEWAY, m),
            };
            (code, Json(json!({"error": m}))).into_response()
        }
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
        Err(crate::ai::AskError::NotFound(m)) => (StatusCode::NOT_FOUND, Json(json!({"error": m}))).into_response(),
        Err(crate::ai::AskError::Bad(m)) => (StatusCode::BAD_REQUEST, Json(json!({"error": m}))).into_response(),
        Err(crate::ai::AskError::Failed(m)) => (StatusCode::BAD_GATEWAY, Json(json!({"error": m}))).into_response(),
    }
}

async fn inbox(State(app): State<App>) -> Response {
    let mut inbox = crate::provider::inbox().await;
    inbox.hints.extend(crate::provider::bitbucket::inbox_hints(crate::provider::bitbucket::seen(), crate::provider::bitbucket::has_credentials()));
    let mut v = serde_json::to_value(&inbox).unwrap_or_else(|_| json!({}));
    v["session"] = json!(app.session());
    Json(v).into_response()
}

async fn session(State(app): State<App>) -> Response {
    Json(app.session()).into_response()
}

#[derive(Deserialize)]
struct CommitQuery {
    pr: Option<String>,
}

async fn commit(State(app): State<App>, Path(sha): Path<String>, Query(q): Query<CommitQuery>) -> Response {
    match app.commit_detail(&sha, q.pr.as_deref()).await {
        Ok(d) => Json(d).into_response(),
        Err(e) => {
            let code = if matches!(e.downcast_ref::<TargetError>(), Some(TargetError::Unknown(_))) {
                StatusCode::NOT_FOUND
            } else if matches!(e.downcast_ref::<TargetError>(), Some(TargetError::NoPr)) {
                StatusCode::CONFLICT
            } else if e.to_string().contains("invalid commit sha") {
                StatusCode::BAD_REQUEST
            } else {
                StatusCode::BAD_GATEWAY
            };
            (code, Json(json!({"error": format!("{e:#}")}))).into_response()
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
        assert!(g.check(&get, "/api/state", &h(&[("host", "127.0.0.1:7893")])).is_ok());
        assert!(g.check(&get, "/api/state", &h(&[("host", "localhost:7893")])).is_ok());
        assert!(g.check(&get, "/api/state", &h(&[("host", "evil.example:7893")])).is_err());
        assert!(g.check(&get, "/api/state", &h(&[("host", "127.0.0.1:80")])).is_err());
        assert!(g.check(&get, "/api/state", &h(&[])).is_err());
        assert!(g.check(&get, "/api/state", &h(&[("host", "localhost:7893"), ("origin", "http://localhost:7893")])).is_ok());
        assert!(g.check(&get, "/api/state", &h(&[("host", "localhost:7893"), ("origin", "https://evil.example")])).is_err());
        assert!(g.check(&get, "/api/state", &h(&[("host", "localhost:7893"), ("origin", "null")])).is_err());
        // duplicate Host headers are rejected
        let mut dup = h(&[("host", "localhost:7893")]);
        dup.append(header::HOST, "evil.example".parse().unwrap());
        assert!(g.check(&get, "/api/state", &dup).is_err());
        let mut dup2 = h(&[("host", "localhost:7893")]);
        dup2.append(header::HOST, "localhost:7893".parse().unwrap());
        assert!(g.check(&get, "/", &dup2).is_err());
        // Sec-Fetch-Site: only same-origin / none on /api/*
        let sfs = |v: &str| h(&[("host", "localhost:7893"), ("sec-fetch-site", v)]);
        for ok in ["same-origin", "none"] {
            assert!(g.check(&get, "/api/inbox", &sfs(ok)).is_ok(), "{ok}");
        }
        for bad in ["cross-site", "same-site", "bogus"] {
            assert_eq!(g.check(&get, "/api/inbox", &sfs(bad)).unwrap_err().0, StatusCode::FORBIDDEN, "{bad}");
        }
        assert!(g.check(&get, "/", &sfs("cross-site")).is_ok()); // pages may be framed-checked by CSP; only the API is gated
        let post = Method::POST;
        let ok = [("host", "localhost:7893"), ("content-type", "application/json; charset=utf-8")];
        assert!(g.check(&post, "/api/open", &h(&ok)).is_ok());
        assert_eq!(g.check(&post, "/api/open", &h(&[("host", "localhost:7893")])).unwrap_err().0, StatusCode::UNSUPPORTED_MEDIA_TYPE);
        assert!(g.check(&post, "/api/open", &h(&[("host", "localhost:7893"), ("content-type", "text/plain")])).is_err());
    }

    #[tokio::test]
    async fn security_headers_on_every_response() {
        use tower::ServiceExt;
        let app = crate::app::Shared::new(crate::app::Opts { default_agents: vec![], ..crate::app::Opts::for_test() });
        let router = router(app, 7893);
        for (uri, host, want) in [
            ("/api/state", "localhost:7893", 200),
            ("/api/state?pr=https%3A%2F%2Fgithub.com%2Fo%2Fr%2Fpull%2F9", "localhost:7893", 404),
            ("/api/events?pr=https%3A%2F%2Fgithub.com%2Fo%2Fr%2Fpull%2F9", "localhost:7893", 404),
            ("/api/file?path=a.rs", "localhost:7893", 404),
            ("/api/state", "evil.example", 403),
            ("/nope", "localhost:7893", 404),
        ] {
            let req = Request::builder().uri(uri).header("host", host).body(axum::body::Body::empty()).unwrap();
            let resp = router.clone().oneshot(req).await.unwrap();
            assert_eq!(resp.status().as_u16(), want, "{uri}");
            let h = resp.headers();
            assert!(h[header::CONTENT_SECURITY_POLICY].to_str().unwrap().contains("frame-ancestors 'none'"));
            assert_eq!(h[header::X_FRAME_OPTIONS], "DENY");
            assert_eq!(h[header::X_CONTENT_TYPE_OPTIONS], "nosniff");
            assert_eq!(h[header::REFERRER_POLICY], "no-referrer");
        }
    }
}
