//! Bitbucket Cloud provider: REST API 2.0 through `curl`.
//! Auth from env (first match wins): `BITBUCKET_EMAIL` + `BITBUCKET_API_TOKEN` (Atlassian API token,
//! basic auth), `BITBUCKET_TOKEN` (Bearer; workspace/repository access tokens) or the legacy
//! `BITBUCKET_USERNAME` + `BITBUCKET_APP_PASSWORD` (basic).
//!
//! Public repositories also work without credentials, but unauthenticated Bitbucket allows roughly one API
//! request a minute after a small burst, so without credentials vpr issues as few requests as it can (see
//! [`plan_calls`]) and retries the essential ones once after a 429.

use super::{args, s, u, Fetched, HeadCheck, CALL_TIMEOUT, DIFF_TIMEOUT};
use crate::diff::parse_unified;
use crate::model::*;
use crate::url::PrRef;
use anyhow::{anyhow, bail, Context, Result};
use serde_json::Value;
use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

const API: &str = "https://api.bitbucket.org";

/// Backoff before the single retry of an essential call after a 429 (the unauthenticated window is a minute).
pub const RATE_LIMIT_WAIT: Duration = Duration::from_secs(65);
/// Backoff before the single retry after a 5xx.
pub const SERVER_ERROR_WAIT: Duration = Duration::from_secs(3);
/// Without credentials the watcher polls at most this often (each poll is a request out of a tiny budget).
pub const UNAUTH_WATCH_MIN: Duration = Duration::from_secs(600);
/// Files whose head content is fetched for review context without credentials (one request each).
pub const UNAUTH_CONTEXT_FILES: usize = 5;

/// Neutral note in the inbox (not an error) for people who open Bitbucket PRs without credentials.
pub const INBOX_HINT: &str = "Bitbucket inbox: set BITBUCKET_EMAIL, BITBUCKET_API_TOKEN, BITBUCKET_WORKSPACE";

/// Inbox notes: the Bitbucket enablement hint only when a Bitbucket PR was opened and there are no credentials.
pub fn inbox_hints(seen: bool, authed: bool) -> Vec<String> {
    if seen && !authed {
        vec![INBOX_HINT.to_string()]
    } else {
        Vec::new()
    }
}

static SEEN: AtomicBool = AtomicBool::new(false);

/// Remember that a Bitbucket PR was opened in this process (the inbox then explains how to enable Bitbucket).
pub fn note_seen() {
    SEEN.store(true, Ordering::Relaxed);
}

pub fn seen() -> bool {
    SEEN.load(Ordering::Relaxed)
}

fn parts(r: &PrRef) -> (String, String, u64) {
    match r {
        PrRef::Bitbucket { workspace, repo, id } => (workspace.clone(), repo.clone(), *id),
        _ => unreachable!("bitbucket provider called with non-bitbucket ref"),
    }
}

fn env(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.is_empty())
}

pub fn has_credentials() -> bool {
    env("BITBUCKET_TOKEN").is_some()
        || (env("BITBUCKET_EMAIL").is_some() && env("BITBUCKET_API_TOKEN").is_some())
        || (env("BITBUCKET_USERNAME").is_some() && env("BITBUCKET_APP_PASSWORD").is_some())
}

/// Percent-encode everything but unreserved characters (for query values).
pub fn pct(s: &str) -> String {
    let mut o = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            o.push(b as char);
        } else {
            o.push_str(&format!("%{b:02X}"));
        }
    }
    o
}

/// Percent-encode a repository path, keeping the `/` separators.
pub fn pct_path(p: &str) -> String {
    p.split('/').map(pct).collect::<Vec<_>>().join("/")
}

/// The repository a head-side request goes to: the PR's source repository (a fork) when known, else the PR's own.
fn head_repo_of<'a>(r: &PrRef, head_repo: &'a str) -> std::borrow::Cow<'a, str> {
    if head_repo.is_empty() || !head_repo.contains('/') {
        std::borrow::Cow::Owned(r.repo_slug())
    } else {
        std::borrow::Cow::Borrowed(head_repo)
    }
}

/// Raw content of `path` at commit `sha` in `head_repo` (`ws/repo`; empty = the PR's repository).
pub async fn fetch_file(r: &PrRef, head_repo: &str, sha: &str, path: &str) -> Result<String> {
    super::check_repo_path(path)?;
    let repo = head_repo_of(r, head_repo);
    get_capped(format!("{API}/2.0/repositories/{repo}/src/{sha}/{}", pct_path(path)), Duration::from_secs(30), super::MAX_FILE_OUT).await
}

fn cfg_quote(v: &str) -> String {
    v.replace('\\', "\\\\").replace('"', "\\\"")
}

/// curl config (fed on stdin so secrets never show up in `ps`).
fn auth_config() -> String {
    if let (Some(e), Some(t)) = (env("BITBUCKET_EMAIL"), env("BITBUCKET_API_TOKEN")) {
        format!("user = \"{}:{}\"\n", cfg_quote(&e), cfg_quote(&t))
    } else if let Some(t) = env("BITBUCKET_TOKEN") {
        format!("header = \"Authorization: Bearer {}\"\n", cfg_quote(&t))
    } else if let (Some(u), Some(p)) = (env("BITBUCKET_USERNAME"), env("BITBUCKET_APP_PASSWORD")) {
        format!("user = \"{}:{}\"\n", cfg_quote(&u), cfg_quote(&p))
    } else {
        String::new()
    }
}

/// Split `body\n<status>` as produced by `-w "\n%{http_code}"`.
pub fn split_status(out: &str) -> (&str, u16) {
    match out.rsplit_once('\n') {
        Some((body, code)) => (body, code.trim().parse().unwrap_or(0)),
        None => (out, 0),
    }
}

/// A non-2xx answer from Bitbucket (downcastable from the `anyhow::Error`).
#[derive(Debug, Clone)]
pub struct HttpError {
    pub code: u16,
    pub url: String,
    pub body: String,
    /// Whether the request carried credentials (only changes the advice in the message).
    pub authed: bool,
}

/// The human-readable part of an error body: Bitbucket's `{"error": {"message": ...}}`, else the raw text (clipped).
fn body_message(body: &str) -> String {
    let msg = serde_json::from_str::<Value>(body)
        .ok()
        .and_then(|v| v["error"]["message"].as_str().map(String::from))
        .unwrap_or_else(|| body.trim().to_string());
    msg.chars().take(300).collect::<String>().replace('\n', " ")
}

impl std::fmt::Display for HttpError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let detail = body_message(&self.body);
        let detail = if detail.is_empty() { String::new() } else { format!(": {detail}") };
        match self.code {
            401 | 403 => write!(
                f,
                "Bitbucket returned HTTP {}: set BITBUCKET_EMAIL + BITBUCKET_API_TOKEN (an Atlassian API token with Bitbucket read scopes, \
                 created at id.atlassian.com), or BITBUCKET_TOKEN (a workspace/repository access token); legacy BITBUCKET_USERNAME + \
                 BITBUCKET_APP_PASSWORD still works if your app password has not expired",
                self.code
            ),
            404 if self.authed => write!(f, "Bitbucket returned 404 for {}{detail} (wrong URL, or the credentials have no access)", self.url),
            404 => write!(
                f,
                "Bitbucket returned 404 for {}{detail} (private or nonexistent; set BITBUCKET_EMAIL + BITBUCKET_API_TOKEN for private repositories)",
                self.url
            ),
            429 if self.authed => write!(f, "Bitbucket rate limit hit (HTTP 429); wait a minute and retry"),
            429 => write!(
                f,
                "Bitbucket rate limit hit (HTTP 429): unauthenticated Bitbucket is limited to about one request a minute; \
                 set BITBUCKET_EMAIL + BITBUCKET_API_TOKEN"
            ),
            c => write!(f, "Bitbucket returned HTTP {c} for {}{detail}", self.url),
        }
    }
}

impl std::error::Error for HttpError {}

fn http_error(e: &anyhow::Error) -> Option<&HttpError> {
    e.downcast_ref::<HttpError>()
}

fn is_rate_limit(e: &anyhow::Error) -> bool {
    http_error(e).is_some_and(|h| h.code == 429)
}

type GetFut = Pin<Box<dyn Future<Output = Result<String>> + Send>>;
/// One HTTP GET: (url, time limit, max body bytes) -> body or error. Injectable for tests.
type GetFn = Arc<dyn Fn(String, Duration, usize) -> GetFut + Send + Sync>;
/// Progress sink (shown as the pipeline's progress message while retrying).
pub type Progress = Arc<dyn Fn(&str) + Send + Sync>;

fn debug_enabled() -> bool {
    std::env::var("VPR_DEBUG").is_ok_and(|v| !v.is_empty() && v != "0")
}

/// The real transport: `curl`, with one stderr line per request when `VPR_DEBUG=1`.
async fn curl_get(url: String, limit: Duration, max_out: usize) -> Result<String> {
    let cfg = auth_config();
    let authed = !cfg.is_empty();
    let t0 = std::time::Instant::now();
    let out = super::run_capped(
        "curl",
        args!["-sS", "-L", "-g", "--path-as-is", "--proto", "=https", "--proto-redir", "=https", "--max-time", limit.as_secs(), "--connect-timeout", "10", "-K", "-", "-H", "Accept: application/json, text/plain", "-w", "\n%{http_code}", &url],
        Some(cfg),
        limit + Duration::from_secs(10),
        max_out,
    )
    .await;
    let res = out.and_then(|out| {
        let (body, code) = split_status(&out);
        match code {
            200..=299 => Ok((code, body.to_string())),
            _ => Err(anyhow::Error::new(HttpError { code, url: url.clone(), body: body.chars().take(2000).collect(), authed })),
        }
    });
    if debug_enabled() {
        let code = match &res {
            Ok((c, _)) => c.to_string(),
            Err(e) => http_error(e).map(|h| h.code.to_string()).unwrap_or_else(|| format!("error: {e:#}")),
        };
        eprintln!("vpr: [bb] GET {url} -> {code} ({:.1}s, {})", t0.elapsed().as_secs_f64(), if authed { "authenticated" } else { "no credentials" });
    }
    res.map(|(_, b)| b)
}

/// Transport plus the retry policy; `live()` is the real one, tests build their own.
#[derive(Clone)]
pub struct Client {
    get: GetFn,
    pub authed: bool,
    pub wait_429: Duration,
    pub wait_5xx: Duration,
    progress: Progress,
}

impl Client {
    pub fn live(progress: Progress) -> Client {
        Client {
            get: Arc::new(|u, l, m| Box::pin(curl_get(u, l, m))),
            authed: has_credentials(),
            wait_429: RATE_LIMIT_WAIT,
            wait_5xx: SERVER_ERROR_WAIT,
            progress,
        }
    }

    fn quiet() -> Client {
        Client::live(Arc::new(|_| {}))
    }

    /// For tests: a transport that answers from `get`.
    #[cfg(test)]
    pub fn with_transport(get: GetFn, authed: bool) -> Client {
        Client { get, authed, wait_429: Duration::from_millis(5), wait_5xx: Duration::from_millis(5), progress: Arc::new(|_| {}) }
    }

    #[cfg(test)]
    pub fn with_progress(mut self, p: Progress) -> Client {
        self.progress = p;
        self
    }

    async fn text(&self, url: &str, limit: Duration, max: usize) -> Result<String> {
        (self.get)(url.to_string(), limit, max).await
    }

    /// GET with one retry after a 429 (long backoff) or a 5xx (short): for the calls a PR cannot be shown without.
    async fn text_retry(&self, url: &str, limit: Duration) -> Result<String> {
        match self.text(url, limit, super::MAX_OUT).await {
            Err(e) => {
                let wait = match http_error(&e) {
                    Some(h) if h.code == 429 => self.wait_429,
                    // 555 is Bitbucket's "diff too large / timed out": asking again cannot help.
                    Some(h) if (500..=599).contains(&h.code) && h.code != 555 && !too_large_body(&h.body) => self.wait_5xx,
                    _ => return Err(e),
                };
                let why = if is_rate_limit(&e) { "Bitbucket rate limit".to_string() } else { format!("Bitbucket error HTTP {}", http_error(&e).map(|h| h.code).unwrap_or(0)) };
                (self.progress)(&format!("{why}, retrying in {}s", wait.as_secs().max(1)));
                tokio::time::sleep(wait).await;
                self.text(url, limit, super::MAX_OUT).await
            }
            ok => ok,
        }
    }

    async fn json_retry(&self, url: &str) -> Result<Value> {
        let t = self.text_retry(url, CALL_TIMEOUT).await?;
        serde_json::from_str(&t).with_context(|| format!("invalid JSON from {url}"))
    }

    async fn json(&self, url: &str) -> Result<Value> {
        let t = self.text(url, CALL_TIMEOUT, super::MAX_OUT).await?;
        serde_json::from_str(&t).with_context(|| format!("invalid JSON from {url}"))
    }

    /// Follow `next` links, collecting `values` (bounded).
    async fn paged(&self, url: &str) -> Result<Vec<Value>> {
        let mut out = Vec::new();
        let mut next = Some(url.to_string());
        let mut pages = 0;
        while let Some(u) = next.take() {
            let v = self.json(&u).await?;
            if let Some(a) = v["values"].as_array() {
                out.extend(a.iter().cloned());
            }
            next = v["next"].as_str().map(String::from);
            pages += 1;
            if pages >= 30 {
                break;
            }
        }
        Ok(out)
    }
}

async fn get_capped(url: String, limit: Duration, max_out: usize) -> Result<String> {
    curl_get(url, limit, max_out).await
}

async fn get_json(url: String) -> Result<Value> {
    Client::quiet().json(&url).await
}

async fn get_paged(url: String) -> Result<Vec<Value>> {
    Client::quiet().paged(&url).await
}

fn user_name(u: &Value) -> String {
    u["display_name"]
        .as_str()
        .or_else(|| u["nickname"].as_str())
        .unwrap_or("")
        .to_string()
}

pub fn map_pr(v: &Value, r: &PrRef) -> Pr {
    let (ws, repo, id) = parts(r);
    let reviewers: Vec<String> = v["reviewers"]
        .as_array()
        .map(|a| a.iter().map(user_name).filter(|n| !n.is_empty()).collect())
        .unwrap_or_default();
    Pr {
        provider: "bitbucket".into(),
        url: v["links"]["html"]["href"]
            .as_str()
            .map(String::from)
            .unwrap_or_else(|| format!("https://bitbucket.org/{ws}/{repo}/pull-requests/{id}")),
        number: v["id"].as_u64().unwrap_or(id),
        title: s(v, &["title"]),
        body: s(v, &["description"]),
        author: user_name(&v["author"]),
        state: s(v, &["state"]),
        draft: v["draft"].as_bool().unwrap_or(false),
        base: s(v, &["destination", "branch", "name"]),
        head: s(v, &["source", "branch", "name"]),
        labels: Vec::new(),
        reviewers,
        assignees: Vec::new(),
        created_at: s(v, &["created_on"]),
        updated_at: s(v, &["updated_on"]),
        additions: 0,
        deletions: 0,
        commits: 0,
        commits_list: Vec::new(),
        comments: Vec::new(),
        head_sha: s(v, &["source", "commit", "hash"]),
        base_sha: s(v, &["destination", "commit", "hash"]),
        head_repo: s(v, &["source", "repository", "full_name"]),
        threads: Vec::new(),
    }
}

// ---- @mentions: Bitbucket stores `@{accountid}` in the raw text ----

/// Account id / uuid (without braces) -> display name, from the PR's author, reviewers, participants and comment users.
pub fn mention_names(pr: &Value, comments: &[Value]) -> HashMap<String, String> {
    let mut m = HashMap::new();
    let mut add = |u: &Value| {
        let name = user_name(u);
        if name.is_empty() {
            return;
        }
        if let Some(a) = u["account_id"].as_str().filter(|a| !a.is_empty()) {
            m.entry(a.to_string()).or_insert_with(|| name.clone());
        }
        if let Some(id) = u["uuid"].as_str().map(|x| x.trim_matches(['{', '}'])).filter(|x| !x.is_empty()) {
            m.entry(id.to_string()).or_insert_with(|| name.clone());
        }
    };
    add(&pr["author"]);
    for k in ["reviewers", "participants"] {
        for x in pr[k].as_array().into_iter().flatten() {
            add(if x["user"].is_object() { &x["user"] } else { x });
        }
    }
    for c in comments {
        add(&c["user"]);
    }
    m
}

/// Replace `@{id}` with `@Display Name` (`@user` when the id is unknown).
pub fn replace_mentions(text: &str, names: &HashMap<String, String>) -> String {
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let re = RE.get_or_init(|| regex::Regex::new(r"@\{([^}\s]+)\}").expect("valid regex"));
    if !text.contains("@{") {
        return text.to_string();
    }
    re.replace_all(text, |c: &regex::Captures| {
        let id = c[1].trim_matches(['{', '}']);
        format!("@{}", names.get(id).map(String::as_str).unwrap_or("user"))
    })
    .into_owned()
}

fn apply_mentions(pr: &mut Pr, names: &HashMap<String, String>) {
    pr.body = replace_mentions(&pr.body, names);
    for c in pr.comments.iter_mut() {
        c.body = replace_mentions(&c.body, names);
    }
    for t in pr.threads.iter_mut() {
        for c in t.comments.iter_mut() {
            c.body = replace_mentions(&c.body, names);
        }
    }
}

/// Best-effort review threads from inline comments: replies (by `parent.id`) join their root.
pub fn map_threads(values: &[Value]) -> Vec<Thread> {
    let live: Vec<&Value> = values
        .iter()
        .filter(|c| !c["deleted"].as_bool().unwrap_or(false) && !c["pending"].as_bool().unwrap_or(false) && !s(c, &["content", "raw"]).is_empty())
        .collect();
    let mut root_of: HashMap<u64, u64> = HashMap::new();
    for c in &live {
        let id = c["id"].as_u64().unwrap_or(0);
        let root = c["parent"]["id"].as_u64().map(|p| *root_of.get(&p).unwrap_or(&p)).unwrap_or(id);
        root_of.insert(id, root);
    }
    let mut order: Vec<u64> = Vec::new();
    let mut by: HashMap<u64, Vec<&Value>> = HashMap::new();
    for c in &live {
        let root = root_of[&c["id"].as_u64().unwrap_or(0)];
        by.entry(root).or_insert_with(|| {
            order.push(root);
            Vec::new()
        })
        .push(c);
    }
    let mut out = Vec::new();
    for root in order {
        let mut cs = by.remove(&root).unwrap_or_default();
        cs.sort_by_key(|c| s(c, &["created_on"]));
        let Some(first) = cs.iter().find(|c| c["id"].as_u64() == Some(root)).or(cs.first()) else { continue };
        let Some(path) = first["inline"]["path"].as_str() else { continue };
        let (to, from) = (first["inline"]["to"].as_u64(), first["inline"]["from"].as_u64());
        let line = to.or(from).map(|n| n as u32);
        out.push(Thread {
            path: path.to_string(),
            line,
            start_line: None,
            // Only an old-side-only comment is LEFT; a file-level comment (no line at all) is a RIGHT thread without a line.
            side: if to.is_none() && from.is_some() { "LEFT".into() } else { "RIGHT".into() },
            original_line: line,
            resolved: !first["resolution"].is_null(),
            // Bitbucket reports it under `inline.outdated`; accept a top-level flag as well.
            outdated: first["inline"]["outdated"].as_bool().or_else(|| first["outdated"].as_bool()).unwrap_or(false),
            comments: cs
                .iter()
                .map(|c| ThreadComment { author: user_name(&c["user"]), body: s(c, &["content", "raw"]), created_at: s(c, &["created_on"]) })
                .collect(),
        });
    }
    out
}

/// Fallback when `/diff` fails: build file entries from `/diffstat` (no hunks, marked truncated). A `null` line count
/// (Bitbucket leaves it out for excluded files) is unknown, not zero.
pub fn files_from_diffstat(values: &[Value]) -> Vec<FileDiff> {
    values
        .iter()
        .filter_map(|v| {
            let new = v["new"]["path"].as_str();
            let old = v["old"]["path"].as_str();
            let path = new.or(old)?.to_string();
            let status = match v["status"].as_str().unwrap_or("modified") {
                "added" => FileStatus::Added,
                "removed" => FileStatus::Deleted,
                "renamed" => FileStatus::Renamed,
                _ => FileStatus::Modified,
            };
            let old_path = match (&status, old) {
                (FileStatus::Renamed, Some(o)) if o != path => Some(o.to_string()),
                _ => None,
            };
            let unknown = v["lines_added"].is_null() || v["lines_removed"].is_null();
            let (a, d) = (u(v, "lines_added") as u32, u(v, "lines_removed") as u32);
            Some(FileDiff {
                path,
                old_path,
                status,
                additions: a,
                deletions: d,
                binary: false,
                hunks: Vec::new(),
                truncated: a + d > 0 || unknown,
                analysis: None,
                noise_ratio: 0.0,
                hint: String::new(),
                untested: false,
                viewed_remote: None,
                note: if unknown { "line counts unavailable (the diffstat left them out)".into() } else { String::new() },
            })
        })
        .collect()
}

pub fn map_comments(values: &[Value]) -> Vec<Comment> {
    values
        .iter()
        .filter(|c| !c["deleted"].as_bool().unwrap_or(false) && !c["pending"].as_bool().unwrap_or(false))
        .filter(|c| !s(c, &["content", "raw"]).is_empty())
        .map(|c| Comment {
            author: user_name(&c["user"]),
            body: s(c, &["content", "raw"]),
            path: c["inline"]["path"].as_str().map(String::from),
            line: c["inline"]["to"].as_u64().or_else(|| c["inline"]["from"].as_u64()).map(|n| n as u32),
            created_at: s(c, &["created_on"]),
        })
        .collect()
}

pub fn map_commit(c: &Value) -> Commit {
    let author = c["author"]["user"]["display_name"]
        .as_str()
        .map(String::from)
        .or_else(|| {
            c["author"]["raw"]
                .as_str()
                .map(|r| r.split('<').next().unwrap_or(r).trim().to_string())
        })
        .unwrap_or_default();
    Commit::new(&s(c, &["hash"]), s(c, &["message"]).trim_end(), &author, &s(c, &["date"]))
}

/// Bitbucket lists commits newest-first; we want chronological.
pub fn map_commits(values: &[Value]) -> Vec<Commit> {
    let mut v: Vec<Commit> = values.iter().map(map_commit).collect();
    v.reverse();
    v
}

/// A merged PR's commit list starts with the merge commit (`merge_commit.hash`, abbreviated); it is not part of the
/// PR's own work, so drop it (the list is newest-first).
pub fn drop_merge_commit(values: &[Value], merge: &str) -> Vec<Value> {
    let is_merge = |c: &Value| {
        let h = s(c, &["hash"]);
        !merge.is_empty() && !h.is_empty() && (h.starts_with(merge) || merge.starts_with(&h))
    };
    values.iter().filter(|c| !is_merge(c)).cloned().collect()
}

/// The calls one open of a PR may make, in order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Call {
    Pr,
    Diff,
    Commits,
    Comments,
    /// `/diffstat`: only when the diff itself failed in a way the file list can stand in for.
    Diffstat,
    /// `/commit/{hash}` to expand the abbreviated head sha: only without a usable commits list, and authenticated.
    ResolveHead,
    /// `/commit/{hash}` for the destination (base) sha: best-effort, authenticated only.
    ResolveBase,
}

/// Which calls to make: the pure planning rule. `diff_failed` = the diff came back unusable, `commits_failed` = no
/// commit list (so the head sha is only the abbreviated one). Unauthenticated Bitbucket allows about one request a
/// minute, so everything that can be derived from another answer is.
pub fn plan_calls(authed: bool, diff_failed: bool, commits_failed: bool) -> Vec<Call> {
    let mut v = vec![Call::Pr, Call::Diff, Call::Commits, Call::Comments];
    if diff_failed {
        v.push(Call::Diffstat);
    }
    if authed && commits_failed {
        v.push(Call::ResolveHead);
    }
    if authed {
        v.push(Call::ResolveBase);
    }
    v
}

/// How a failed `/diff` is handled.
#[derive(Debug, PartialEq, Eq)]
pub enum DiffFailure {
    /// Too large / timed out: the diffstat can stand in for it.
    TooLarge,
    /// 404: the source (or destination) is gone, e.g. a deleted branch of a declined PR.
    Gone,
    /// Rate limit or server error that persisted after the retry.
    Retryable,
    Other,
}

fn too_large_body(body: &str) -> bool {
    let b = body.to_ascii_lowercase();
    b.contains("too large") || b.contains("timeout") || b.contains("timed out")
}

pub fn classify_diff_failure(e: &anyhow::Error) -> DiffFailure {
    if let Some(h) = http_error(e) {
        return match h.code {
            404 => DiffFailure::Gone,
            413 | 555 => DiffFailure::TooLarge,
            429 | 500..=599 if too_large_body(&h.body) => DiffFailure::TooLarge,
            429 | 500..=599 => DiffFailure::Retryable,
            _ => DiffFailure::Other,
        };
    }
    let m = format!("{e:#}");
    if m.contains("timed out") || m.contains("refusing to buffer") {
        DiffFailure::TooLarge
    } else {
        DiffFailure::Other
    }
}

pub async fn fetch(r: &PrRef, progress: Progress) -> Result<Fetched> {
    fetch_with(&Client::live(progress), r).await
}

/// Make `e` read as retryable when it is a rate limit / server error.
fn retry_hint(e: anyhow::Error) -> anyhow::Error {
    match http_error(&e).map(|h| h.code) {
        Some(429) | Some(500..=599) => anyhow!("{e:#}\n(the request was retried once; open the PR again later)"),
        _ => e,
    }
}

pub async fn fetch_with(c: &Client, r: &PrRef) -> Result<Fetched> {
    let (ws, repo, id) = parts(r);
    let base = format!("{API}/2.0/repositories/{ws}/{repo}/pullrequests/{id}");
    let mut warnings: Vec<String> = Vec::new();

    // The PR itself first: its state decides how a missing diff is read, its source repository where head files live.
    let pr_v = c.json_retry(&base).await.map_err(retry_hint)?;
    let open = pr_v["state"].as_str().is_none_or(|st| st == "OPEN");
    let diff_url = format!("{base}/diff");
    let commits_url = format!("{base}/commits?pagelen=100");
    let comments_url = format!("{base}/comments?pagelen=100");
    let (diff, commits, comments) = if c.authed {
        let (d, cm, co) = tokio::join!(c.text_retry(&diff_url, DIFF_TIMEOUT), c.paged(&commits_url), c.paged(&comments_url));
        (d, Some(cm), co)
    } else {
        // One request at a time: a burst would spend the whole budget at once and 429 the rest.
        let d = c.text_retry(&diff_url, DIFF_TIMEOUT).await;
        let gone = !open && d.as_ref().err().is_some_and(|e| classify_diff_failure(e) == DiffFailure::Gone);
        let cm = if gone { None } else { Some(c.paged(&commits_url).await) };
        let co = c.paged(&comments_url).await;
        (d, cm, co)
    };

    let mut pr = map_pr(&pr_v, r);

    let files = match diff {
        Ok(text) => parse_unified(&text),
        Err(first) => match classify_diff_failure(&first) {
            DiffFailure::Gone if !open => {
                warnings.push("source branch deleted, diff unavailable (comments and metadata are shown without files)".into());
                Vec::new()
            }
            DiffFailure::TooLarge if plan_calls(c.authed, true, false).contains(&Call::Diffstat) => {
                let stat = c.paged(&format!("{base}/diffstat?pagelen=100")).await;
                match stat {
                    Ok(values) => {
                        eprintln!("vpr: Bitbucket diff unavailable ({first:#}); using diffstat only");
                        warnings.push(format!("Bitbucket's diff was too large or timed out, so only the file list (diffstat) is shown: no hunks, no line-level review ({first:#})"));
                        files_from_diffstat(&values)
                    }
                    Err(e) => bail!("{first:#}\n(diffstat fallback also failed: {e:#})"),
                }
            }
            DiffFailure::Retryable => return Err(retry_hint(first)),
            _ => return Err(first),
        },
    };

    // Commits (newest first): without the merge commit of a merged PR.
    let mut commit_values: Vec<Value> = Vec::new();
    match commits {
        Some(Ok(vals)) => {
            commit_values = if pr.state == "MERGED" { drop_merge_commit(&vals, &s(&pr_v, &["merge_commit", "hash"])) } else { vals };
            pr.commits_list = map_commits(&commit_values);
        }
        Some(Err(e)) if !open && classify_diff_failure(&e) == DiffFailure::Gone => {}
        Some(Err(e)) => warnings.push(format!("the commit list is unavailable ({e:#})")),
        None => {}
    }
    pr.commits = pr.commits_list.len() as u64;

    // The PR payload carries abbreviated hashes (12 chars); the commits list has the full one.
    if let Some(full) = head_from_commits(&commit_values, &pr.head_sha) {
        pr.head_sha = full;
    } else if plan_calls(c.authed, false, true).contains(&Call::ResolveHead) && pr.head_sha.len() < 40 && !pr.head_sha.is_empty() {
        let head_repo = if pr.head_repo.is_empty() { format!("{ws}/{repo}") } else { pr.head_repo.clone() };
        pr.head_sha = resolve_full_sha(c, &format!("{API}/2.0/repositories/{head_repo}"), &pr.head_sha).await;
    }
    if plan_calls(c.authed, false, false).contains(&Call::ResolveBase) {
        pr.base_sha = resolve_full_sha(c, &format!("{API}/2.0/repositories/{ws}/{repo}"), &pr.base_sha).await;
    }

    match comments {
        Ok(cv) => {
            pr.threads = map_threads(&cv);
            pr.comments = map_comments(&cv);
            pr.comments.sort_by(|a, b| a.created_at.cmp(&b.created_at));
            apply_mentions(&mut pr, &mention_names(&pr_v, &cv));
        }
        Err(e) => {
            warnings.push(format!("comments are unavailable ({e:#})"));
            apply_mentions(&mut pr, &mention_names(&pr_v, &[]));
        }
    }
    pr.additions = files.iter().map(|f| f.additions as u64).sum();
    pr.deletions = files.iter().map(|f| f.deletions as u64).sum();
    Ok(Fetched { pr, files, warnings, ci: None })
}

/// The full (40 character) hash of the PR head from the commits list (newest first): the commit the PR payload's
/// abbreviated head hash names, or the first one when the payload has none.
pub fn head_from_commits(values: &[Value], short: &str) -> Option<String> {
    let full = |c: &&Value| s(c, &["hash"]).len() >= 40;
    let pick = if short.is_empty() { values.iter().find(full) } else { values.iter().find(|c| full(c) && s(c, &["hash"]).starts_with(short)) };
    pick.map(|c| s(c, &["hash"]))
}

/// Full 40-character sha for a (possibly abbreviated) hash via `/commit/{hash}`; the input itself when it is already
/// full, empty, or cannot be resolved.
async fn resolve_full_sha(c: &Client, repo_base: &str, hash: &str) -> String {
    if hash.len() >= 40 || hash.is_empty() {
        return hash.to_string();
    }
    match c.json(&format!("{repo_base}/commit/{hash}")).await {
        Ok(v) => full_hash_from_commit(&v, hash),
        Err(_) => hash.to_string(),
    }
}

/// The `hash` of a `/commit/{hash}` payload when it extends `short`, else `short`.
pub fn full_hash_from_commit(v: &Value, short: &str) -> String {
    let h = s(v, &["hash"]);
    if h.len() > short.len() && h.starts_with(short) {
        h
    } else {
        short.to_string()
    }
}

/// A commit of the PR; `head_repo` is the repository holding it (the source fork for a fork PR).
pub async fn fetch_commit(r: &PrRef, head_repo: &str, sha: &str) -> Result<CommitDetail> {
    let repo = head_repo_of(r, head_repo);
    let base = format!("{API}/2.0/repositories/{repo}");
    let (meta, diff) = tokio::join!(get_json(format!("{base}/commit/{sha}")), get_within(format!("{base}/diff/{sha}"), DIFF_TIMEOUT));
    let c = map_commit(&meta?);
    Ok(CommitDetail { sha: c.sha, message: c.message, author: c.author, date: c.date, files: parse_unified(&diff?) })
}

async fn get_within(url: String, limit: Duration) -> Result<String> {
    curl_get(url, limit, super::MAX_OUT).await
}

pub async fn check_head(r: &PrRef, known_head: &str) -> Result<HeadCheck> {
    let (ws, repo, id) = parts(r);
    let base = format!("{API}/2.0/repositories/{ws}/{repo}/pullrequests/{id}");
    let v = get_json(format!("{base}?fields=source.commit.hash")).await?;
    let head = s(&v, &["source", "commit", "hash"]);
    let same = head.is_empty()
        || (!known_head.is_empty() && (known_head.starts_with(&head) || head.starts_with(known_head)));
    if same {
        // One more request for the build statuses, only with credentials (the unauthenticated budget is tiny).
        let ci = if has_credentials() { fetch_ci(&base).await } else { None };
        return Ok(HeadCheck { head_sha: known_head.into(), commits: Vec::new(), ci });
    }
    let c = get_paged(format!("{base}/commits?pagelen=100")).await?;
    Ok(HeadCheck { head_sha: head, commits: map_commits(&c), ci: None })
}

/// Build statuses of a PR (`SUCCESSFUL`, `FAILED`, `STOPPED`, `INPROGRESS`) as [`Ci`].
pub fn map_ci(values: &[Value]) -> Ci {
    let checks = values
        .iter()
        .filter_map(|c| {
            let name = c["name"].as_str().filter(|n| !n.is_empty()).or_else(|| c["key"].as_str()).unwrap_or("").to_string();
            let state = match c["state"].as_str().unwrap_or("") {
                "SUCCESSFUL" => "passing",
                "FAILED" | "STOPPED" => "failing",
                _ => "running",
            };
            let url = c["url"].as_str().filter(|u| u.starts_with("https://") || u.starts_with("http://")).map(String::from);
            (!name.is_empty()).then(|| CiCheck { name, state: state.into(), url })
        })
        .collect();
    super::build_ci(checks, &crate::app::now_iso())
}

async fn fetch_ci(pr_base: &str) -> Option<Ci> {
    match get_paged(format!("{pr_base}/statuses?pagelen=100")).await {
        Ok(v) => Some(map_ci(&v)),
        Err(e) => {
            eprintln!("vpr: Bitbucket build statuses unavailable: {e:#}");
            None
        }
    }
}

/// A branch name that can sit inside a Bitbucket `q=` string literal without escaping tricks.
fn q_safe(branch: &str) -> bool {
    !branch.is_empty() && !branch.chars().any(|c| c == '"' || c == '\\' || c.is_control())
}

fn stack_prs(values: &[Value]) -> Vec<StackPr> {
    values
        .iter()
        .filter_map(|p| Some(StackPr { number: p["id"].as_u64()?, title: s(p, &["title"]), url: s(p, &["links", "html", "href"]), state: s(p, &["state"]).to_ascii_uppercase() }))
        .collect()
}

/// Build statuses and stack neighbours: extra requests, so only with credentials (a no-op without).
pub async fn extras(r: &PrRef, pr: &Pr) -> super::Extras {
    if !has_credentials() {
        return super::Extras::default();
    }
    let (ws, repo, id) = parts(r);
    let repo_base = format!("{API}/2.0/repositories/{ws}/{repo}");
    let ci = fetch_ci(&format!("{repo_base}/pullrequests/{id}")).await;
    let fields = "&fields=values.id,values.title,values.state,values.links.html.href";
    let main = get_json(format!("{repo_base}?fields=mainbranch.name")).await.ok().map(|v| s(&v, &["mainbranch", "name"])).filter(|m| !m.is_empty());
    let Some(main) = main else { return super::Extras { ci, ..Default::default() } };
    let parent = if pr.base != main && q_safe(&pr.base) {
        let q = pct(&format!("source.branch.name=\"{}\" AND state=\"OPEN\"", pr.base));
        get_json(format!("{repo_base}/pullrequests?q={q}&pagelen=3{fields}")).await.ok().and_then(|v| stack_prs(v["values"].as_array().map(|a| a.as_slice()).unwrap_or(&[])).into_iter().next())
    } else {
        None
    };
    let children = if q_safe(&pr.head) {
        let q = pct(&format!("destination.branch.name=\"{}\" AND state=\"OPEN\"", pr.head));
        get_json(format!("{repo_base}/pullrequests?q={q}&pagelen=20{fields}")).await.ok().map(|v| stack_prs(v["values"].as_array().map(|a| a.as_slice()).unwrap_or(&[]))).unwrap_or_default()
    } else {
        Vec::new()
    };
    super::Extras { ci, stack: Some(Stack { parent, children }), linked_issues: Vec::new() }
}

pub fn map_inbox_item(p: &Value) -> InboxPr {
    InboxPr {
        provider: "bitbucket".into(),
        url: s(p, &["links", "html", "href"]),
        repo: s(p, &["destination", "repository", "full_name"]),
        number: u(p, "id"),
        title: s(p, &["title"]),
        author: user_name(&p["author"]),
        draft: p["draft"].as_bool().unwrap_or(false),
        updated_at: s(p, &["updated_on"]),
        additions: None,
        deletions: None,
        changed_files: None,
    }
}

/// Split PRs into (authored by me, reviewer includes me).
pub fn split_inbox(items: &[Value], my_uuid: &str) -> (Vec<InboxPr>, Vec<InboxPr>) {
    let mut authored = Vec::new();
    let mut review = Vec::new();
    for p in items {
        if s(p, &["author", "uuid"]) == my_uuid {
            authored.push(map_inbox_item(p));
        } else if p["reviewers"]
            .as_array()
            .map(|a| a.iter().any(|x| s(x, &["uuid"]) == my_uuid))
            .unwrap_or(false)
        {
            review.push(map_inbox_item(p));
        }
    }
    (authored, review)
}

/// PRs from one repository that list `uuid` as a reviewer.
async fn repo_review_requests(full_name: String, uuid: String) -> Result<Vec<Value>> {
    let q = format!("reviewers.uuid=\"{uuid}\" AND state=\"OPEN\"");
    let url = format!(
        "{API}/2.0/repositories/{full_name}/pullrequests?q={}&fields={}&pagelen=50",
        pct(&q),
        pct("+values.reviewers")
    );
    let v = get_json(url).await?;
    Ok(v["values"].as_array().cloned().unwrap_or_default())
}

const MAX_INBOX_REPOS: usize = 30;

pub async fn inbox() -> Inbox {
    let mut out = Inbox::default();
    if !has_credentials() {
        return out;
    }
    let res: Result<(Vec<InboxPr>, Vec<InboxPr>, Vec<String>)> = async {
        let ws = env("BITBUCKET_WORKSPACE").ok_or_else(|| anyhow!("BITBUCKET_WORKSPACE is not set"))?;
        let me = get_json(format!("{API}/2.0/user")).await.map_err(|e| {
            if env("BITBUCKET_TOKEN").is_some() && env("BITBUCKET_API_TOKEN").is_none() && env("BITBUCKET_APP_PASSWORD").is_none() {
                anyhow!(
                    "the inbox needs an account API token (BITBUCKET_EMAIL + BITBUCKET_API_TOKEN with scopes read:user, read:pullrequest, \
                     read:repository, read:workspace): workspace/repository access tokens (BITBUCKET_TOKEN) cannot list \"my\" PRs ({e})"
                )
            } else {
                e
            }
        })?;
        let uuid = s(&me, &["uuid"]);
        let enc = pct(&uuid);
        // `/workspaces/{ws}/pullrequests/{uuid}` lists the PRs *authored* by the user.
        let authored = get_paged(format!("{API}/2.0/workspaces/{ws}/pullrequests/{enc}?state=OPEN&pagelen=50")).await?;
        let (authored, _) = split_inbox(&authored, &uuid);
        // Review requests: per repository the user is a member of (recently updated first).
        let repos = get_json(format!(
            "{API}/2.0/repositories/{ws}?role=member&sort=-updated_on&pagelen={MAX_INBOX_REPOS}&fields={}",
            pct("values.full_name")
        ))
        .await?;
        let names: Vec<String> = repos["values"]
            .as_array()
            .map(|a| a.iter().filter_map(|r| r["full_name"].as_str().map(String::from)).take(MAX_INBOX_REPOS).collect())
            .unwrap_or_default();
        let results = futures_util::future::join_all(names.iter().map(|n| repo_review_requests(n.clone(), uuid.clone()))).await;
        let mut review = Vec::new();
        let mut errs = Vec::new();
        for (n, r) in names.iter().zip(results) {
            match r {
                Ok(items) => review.extend(items.iter().filter(|p| s(p, &["author", "uuid"]) != uuid).map(map_inbox_item)),
                Err(e) => errs.push(format!("Bitbucket {n}: {e}")),
            }
        }
        Ok((authored, review, errs))
    }
    .await;
    match res {
        Ok((a, r, errs)) => {
            out.authored = a;
            out.review_requested = r;
            // Per-repo failures are usually permission noise; surface at most a couple.
            out.errors.extend(errs.into_iter().take(2));
        }
        Err(e) => out.errors.push(format!("Bitbucket: {e}")),
    }
    out
}

// ---------------------------------------------------------------------------------------------
// Private draft comments: `pending: true` comments, visible only to their author until published on Bitbucket.
// vpr never publishes. The `pending` flag's behaviour is undocumented, so the first comment of every batch is
// checked and removed again when Bitbucket did not keep it as a draft.
// ---------------------------------------------------------------------------------------------

type SendFut = Pin<Box<dyn Future<Output = Result<String>> + Send>>;
/// One HTTP write: (method, url, JSON body) -> response body or error. Injectable for tests.
pub type SendFn = Arc<dyn Fn(&'static str, String, Option<String>) -> SendFut + Send + Sync>;

/// curl config text for a quoted value: also escapes the control characters curl's config parser understands.
fn cfg_quote_full(v: &str) -> String {
    cfg_quote(v).replace('\n', "\\n").replace('\r', "\\r").replace('\t', "\\t")
}

/// The real write transport: `curl -X <method>`; the JSON body travels in the config on stdin (next to the credentials).
async fn curl_send(method: &'static str, url: String, body: Option<String>) -> Result<String> {
    let mut cfg = auth_config();
    let authed = !cfg.is_empty();
    if let Some(b) = &body {
        cfg.push_str(&format!("data-raw = \"{}\"\n", cfg_quote_full(b)));
    }
    let t0 = std::time::Instant::now();
    let mut a = args!["-sS", "-g", "--path-as-is", "--proto", "=https", "--max-time", CALL_TIMEOUT.as_secs(), "--connect-timeout", "10", "-K", "-", "-X", method, "-H", "Accept: application/json", "-w", "\n%{http_code}"];
    if body.is_some() {
        a.extend(args!["-H", "Content-Type: application/json"]);
    }
    a.push(url.clone());
    let out = super::run_capped("curl", a, Some(cfg), CALL_TIMEOUT + Duration::from_secs(10), super::MAX_FILE_OUT).await;
    let res = out.and_then(|out| {
        let (b, code) = split_status(&out);
        match code {
            200..=299 => Ok(b.to_string()),
            _ => Err(anyhow::Error::new(HttpError { code, url: url.clone(), body: b.chars().take(2000).collect(), authed })),
        }
    });
    if debug_enabled() {
        let code = match &res {
            Ok(_) => "ok".to_string(),
            Err(e) => http_error(e).map(|h| h.code.to_string()).unwrap_or_else(|| format!("error: {e:#}")),
        };
        eprintln!("vpr: [bb] {method} {url} -> {code} ({:.1}s)", t0.elapsed().as_secs_f64());
    }
    res
}

pub fn live_sender() -> SendFn {
    Arc::new(|m, u, b| Box::pin(curl_send(m, u, b)))
}

/// Add a hint to a permission error: writing comments needs a token scope the read-only setup may lack.
fn write_error(e: anyhow::Error) -> anyhow::Error {
    match http_error(&e).map(|h| h.code) {
        Some(401) | Some(403) => anyhow!("{e:#}\n(saving comments needs write access: the token needs the pullrequest write scope)"),
        _ => e,
    }
}

fn pr_base(r: &PrRef) -> String {
    let (ws, repo, id) = parts(r);
    format!("{API}/2.0/repositories/{ws}/{repo}/pullrequests/{id}")
}

fn comment_json(n: &NoteIn) -> Value {
    let mut v = serde_json::json!({"content": {"raw": n.body}, "pending": true});
    if let Some(p) = n.path.as_deref().filter(|p| !p.is_empty()) {
        let mut inline = serde_json::json!({"path": p});
        if let Some(line) = n.line {
            // `to` is the line in the new file, `from` the line in the old one (removed lines)
            let key = if n.side.as_deref().is_some_and(|s| s.eq_ignore_ascii_case("LEFT")) { "from" } else { "to" };
            inline[key] = line.into();
        }
        v["inline"] = inline;
    }
    v
}

fn map_draft_comment(c: &Value) -> Option<DraftComment> {
    let id = c["id"].as_u64()?.to_string();
    let (to, from) = (c["inline"]["to"].as_u64(), c["inline"]["from"].as_u64());
    Some(DraftComment {
        id,
        path: c["inline"]["path"].as_str().map(String::from),
        line: to.or(from).map(|n| n as u32),
        side: c["inline"]["path"].as_str().map(|_| if to.is_none() && from.is_some() { "LEFT".to_string() } else { "RIGHT".to_string() }),
        body: s(c, &["content", "raw"]),
        url: c["links"]["html"]["href"].as_str().filter(|u| u.starts_with("https://")).map(String::from),
    })
}

/// The current user's pending, not deleted comments out of a comment listing.
pub fn pending_of(values: &[Value], me_uuid: &str) -> Vec<DraftComment> {
    values
        .iter()
        .filter(|c| c["pending"].as_bool() == Some(true) && !c["deleted"].as_bool().unwrap_or(false))
        .filter(|c| !me_uuid.is_empty() && s(c, &["user", "uuid"]) == me_uuid)
        .filter_map(map_draft_comment)
        .collect()
}

pub fn unavailable_reason() -> &'static str {
    "Bitbucket needs credentials to save draft comments: set BITBUCKET_EMAIL + BITBUCKET_API_TOKEN (the token needs the pullrequest write scope)"
}

async fn my_uuid(c: &Client) -> Result<String> {
    let v = c.json(&format!("{API}/2.0/user")).await?;
    let u = s(&v, &["uuid"]);
    if u.is_empty() {
        bail!("Bitbucket did not say who you are");
    }
    Ok(u)
}

async fn pending_comments(c: &Client, r: &PrRef) -> Result<Vec<DraftComment>> {
    let url = format!("{}/comments?pagelen=100", pr_base(r));
    let (me, all) = tokio::join!(my_uuid(c), c.paged(&url));
    Ok(pending_of(&all?, &me?))
}

/// Read the viewer's pending comments. Without credentials: unavailable with the reason.
pub async fn draft_read(r: &PrRef) -> Draft {
    if !has_credentials() {
        return Draft { reason: Some(unavailable_reason().into()), ..Draft::default() };
    }
    draft_read_with(&Client::quiet(), r).await
}

pub async fn draft_read_with(c: &Client, r: &PrRef) -> Draft {
    if !c.authed {
        return Draft { reason: Some(unavailable_reason().into()), ..Draft::default() };
    }
    match pending_comments(c, r).await {
        Ok(comments) => Draft { available: true, comments, viewed_sync: "unavailable".into(), ..Draft::default() },
        Err(e) => Draft { reason: Some(format!("could not read your draft comments: {e:#}")), ..Draft::default() },
    }
}

/// Create the notes as pending comments. After the first comment that was created, the answer must say `"pending": true`;
/// otherwise that comment is deleted again, the batch stops and an error is returned.
pub async fn draft_add_with(send: &SendFn, r: &PrRef, notes: &[NoteIn]) -> Result<Vec<NoteResult>> {
    let base = pr_base(r);
    let mut results = Vec::new();
    let mut checked = false;
    for n in notes {
        let body = comment_json(n).to_string();
        match send("POST", format!("{base}/comments"), Some(body)).await {
            Ok(text) => {
                let v: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
                let id = v["id"].as_u64();
                if !checked {
                    checked = true;
                    if v["pending"].as_bool() != Some(true) {
                        let mut msg = "Bitbucket did not keep the comment as a draft; it was removed again".to_string();
                        match id {
                            Some(id) => {
                                if let Err(e) = send("DELETE", format!("{base}/comments/{id}"), None).await {
                                    msg = format!(
                                        "Bitbucket did not keep the comment as a draft, and removing it failed ({e:#}). \
                                         The comment may be visible to others: delete comment {id} on Bitbucket yourself."
                                    );
                                }
                            }
                            None => msg = "Bitbucket did not keep the comment as a draft and gave no id to remove it; check the pull request on Bitbucket and delete it if it is there".into(),
                        }
                        bail!("{msg}");
                    }
                }
                results.push(match id {
                    Some(id) => NoteResult { key: n.key.clone(), ok: true, id: Some(id.to_string()), url: v["links"]["html"]["href"].as_str().map(String::from), error: None },
                    None => NoteResult { key: n.key.clone(), ok: false, error: Some("Bitbucket answered without a comment id".into()), ..Default::default() },
                });
            }
            Err(e) => results.push(NoteResult { key: n.key.clone(), ok: false, error: Some(format!("{:#}", write_error(e))), ..Default::default() }),
        }
    }
    Ok(results)
}

pub async fn draft_add(r: &PrRef, notes: &[NoteIn]) -> Result<Vec<NoteResult>> {
    if !has_credentials() {
        bail!("{}", unavailable_reason());
    }
    draft_add_with(&live_sender(), r, notes).await
}

async fn require_pending(c: &Client, r: &PrRef, id: &str) -> Result<()> {
    if pending_comments(c, r).await?.iter().any(|d| d.id == id) {
        Ok(())
    } else {
        bail!("that comment is not one of your draft comments (it may already be deleted or published)")
    }
}

fn need_credentials() -> Result<()> {
    if has_credentials() {
        Ok(())
    } else {
        bail!("{}", unavailable_reason())
    }
}

pub async fn draft_edit(r: &PrRef, id: &str, body: &str) -> Result<()> {
    need_credentials()?;
    require_pending(&Client::quiet(), r, id).await?;
    let b = serde_json::json!({"content": {"raw": body}}).to_string();
    let text = live_sender()("PUT", format!("{}/comments/{id}", pr_base(r)), Some(b)).await.map_err(write_error)?;
    if serde_json::from_str::<Value>(&text).ok().is_some_and(|v| v["pending"].as_bool() == Some(false)) {
        bail!("Bitbucket now reports that comment as published; check it on Bitbucket");
    }
    Ok(())
}

pub async fn draft_delete_comment(r: &PrRef, id: &str) -> Result<()> {
    need_credentials()?;
    require_pending(&Client::quiet(), r, id).await?;
    live_sender()("DELETE", format!("{}/comments/{id}", pr_base(r)), None).await.map(|_| ()).map_err(write_error)
}

/// Delete every pending comment of the current user (nothing else).
pub async fn draft_delete(r: &PrRef) -> Result<()> {
    need_credentials()?;
    let send = live_sender();
    let all = pending_comments(&Client::quiet(), r).await?;
    for d in all {
        send("DELETE", format!("{}/comments/{}", pr_base(r), d.id), None).await.map_err(write_error)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn rf() -> PrRef {
        crate::url::parse("https://bitbucket.org/ws/repo/pull-requests/7").unwrap()
    }

    #[test]
    fn maps_pr() {
        let v = json!({
            "id": 7, "title": "Fix it", "description": "desc", "state": "OPEN", "draft": true,
            "author": {"display_name": "Ann", "uuid": "{a}"},
            "source": {"branch": {"name": "feat"}, "commit": {"hash": "abc"}},
            "destination": {"branch": {"name": "main"}},
            "reviewers": [{"display_name": "Bob"}, {"nickname": "carol"}],
            "created_on": "c", "updated_on": "u",
            "links": {"html": {"href": "https://bitbucket.org/ws/repo/pull-requests/7"}}
        });
        let pr = map_pr(&v, &rf());
        assert_eq!(pr.provider, "bitbucket");
        assert_eq!(pr.number, 7);
        assert_eq!(pr.author, "Ann");
        assert_eq!((pr.base.as_str(), pr.head.as_str()), ("main", "feat"));
        assert_eq!(pr.reviewers, vec!["Bob", "carol"]);
        assert!(pr.draft);
    }

    #[test]
    fn maps_comments_and_commits() {
        let cs = vec![
            json!({"content": {"raw": "general"}, "user": {"display_name": "A"}, "created_on": "t1"}),
            json!({"content": {"raw": "inline"}, "user": {"display_name": "B"}, "created_on": "t2",
                   "inline": {"path": "x.rs", "to": 12, "from": null}}),
            json!({"content": {"raw": "gone"}, "deleted": true, "user": {}, "created_on": "t3"}),
        ];
        let m = map_comments(&cs);
        assert_eq!(m.len(), 2);
        assert_eq!(m[1].path.as_deref(), Some("x.rs"));
        assert_eq!(m[1].line, Some(12));

        let commits = vec![
            json!({"hash": "bbbbbbbbbb", "message": "second\n", "date": "d2", "author": {"raw": "Zed <z@x.io>"}}),
            json!({"hash": "aaaaaaaaaa", "message": "first", "date": "d1", "author": {"user": {"display_name": "Amy"}, "raw": "ignored <a@b>"}}),
        ];
        let cl = map_commits(&commits);
        assert_eq!(cl[0].sha, "aaaaaaaaaa");
        assert_eq!(cl[0].author, "Amy");
        assert_eq!(cl[1].author, "Zed");
        assert_eq!(cl[1].message, "second");
        assert_eq!(cl[1].short_sha, "bbbbbbb");
    }

    #[test]
    fn splits_inbox() {
        let items = vec![
            json!({"id": 1, "title": "mine", "author": {"uuid": "{me}", "display_name": "Me"},
                   "destination": {"repository": {"full_name": "ws/r"}},
                   "links": {"html": {"href": "https://bitbucket.org/ws/r/pull-requests/1"}}, "updated_on": "u"}),
            json!({"id": 2, "title": "theirs", "author": {"uuid": "{o}", "display_name": "O"},
                   "reviewers": [{"uuid": "{me}"}],
                   "destination": {"repository": {"full_name": "ws/r"}},
                   "links": {"html": {"href": "https://bitbucket.org/ws/r/pull-requests/2"}}, "updated_on": "u"}),
            json!({"id": 3, "title": "unrelated", "author": {"uuid": "{o}"}, "reviewers": []}),
        ];
        let (a, r) = split_inbox(&items, "{me}");
        assert_eq!(a.len(), 1);
        assert_eq!(a[0].repo, "ws/r");
        assert_eq!(r.len(), 1);
        assert_eq!(r[0].number, 2);
    }

    #[test]
    fn status_split() {
        assert_eq!(split_status("{\"a\":1}\n200"), ("{\"a\":1}", 200));
        assert_eq!(split_status("line1\nline2\n404"), ("line1\nline2", 404));
    }

    #[test]
    fn config_quoting() {
        assert_eq!(cfg_quote("a\"b\\c"), "a\\\"b\\\\c");
    }

    #[test]
    fn diffstat_fallback() {
        let v = vec![
            json!({"status": "modified", "lines_added": 3, "lines_removed": 1, "old": {"path": "a.rs"}, "new": {"path": "a.rs"}}),
            json!({"status": "renamed", "lines_added": 0, "lines_removed": 0, "old": {"path": "b.rs"}, "new": {"path": "c.rs"}}),
            json!({"status": "removed", "lines_added": 0, "lines_removed": 9, "old": {"path": "d.rs"}, "new": null}),
        ];
        let f = files_from_diffstat(&v);
        assert_eq!(f.len(), 3);
        assert!(f[0].truncated && f[0].additions == 3 && f[0].deletions == 1);
        assert_eq!((f[1].path.as_str(), f[1].old_path.as_deref(), f[1].truncated), ("c.rs", Some("b.rs"), false));
        assert_eq!((f[2].path.as_str(), f[2].status), ("d.rs", FileStatus::Deleted));
    }

    #[test]
    fn bitbucket_defensive_mappings() {
        // outdated under inline.outdated, top-level also accepted, pending comments skipped
        let cs = vec![
            json!({"id": 1, "content": {"raw": "a"}, "user": {}, "created_on": "t1", "inline": {"path": "x.rs", "to": 4, "outdated": true}}),
            json!({"id": 2, "content": {"raw": "b"}, "user": {}, "created_on": "t2", "outdated": true, "inline": {"path": "y.rs", "to": 1}}),
            json!({"id": 3, "content": {"raw": "c"}, "user": {}, "created_on": "t3", "inline": {"path": "z.rs", "to": 1}}),
            json!({"id": 4, "content": {"raw": "draft"}, "pending": true, "user": {}, "created_on": "t4", "inline": {"path": "w.rs", "to": 1}}),
        ];
        let t = map_threads(&cs);
        assert_eq!(t.len(), 3);
        assert!(t[0].outdated && t[1].outdated && !t[2].outdated);
        assert_eq!(map_comments(&cs).len(), 3);
        // short hashes resolve to the full sha only when the payload extends them
        assert_eq!(full_hash_from_commit(&json!({"hash": "abcdef0123456789abcdef0123456789abcdef01"}), "abcdef012345"), "abcdef0123456789abcdef0123456789abcdef01");
        assert_eq!(full_hash_from_commit(&json!({"hash": "ffffffffffff1111"}), "abcdef012345"), "abcdef012345");
        assert_eq!(full_hash_from_commit(&json!({}), "abc"), "abc");
        let v = json!({"id": 7, "destination": {"commit": {"hash": "123456789abc"}}});
        assert_eq!(map_pr(&v, &rf()).base_sha, "123456789abc");
    }

    #[test]
    fn encodes_query() {
        assert_eq!(pct("a b\"{x}\"=+"), "a%20b%22%7Bx%7D%22%3D%2B");
    }


    // ---- Round 11 fixtures (real public PRs of atlassian/atlaskit-mk-2, trimmed) ----

    use std::sync::Mutex;

    const FORK: &str = include_str!("fixtures/bb_fork_3682.json");
    const MERGED: &str = include_str!("fixtures/bb_merged_7088.json");
    const DECLINED: &str = include_str!("fixtures/bb_declined_1896.json");
    const OPEN: &str = include_str!("fixtures/bb_open_8024.json");
    const EXCLUDED_DIFF: &str = include_str!("fixtures/bb_diff_excluded.txt");

    fn fx(s: &str) -> Value {
        serde_json::from_str(s).unwrap()
    }

    fn ref_of(n: u64) -> PrRef {
        crate::url::parse(&format!("https://bitbucket.org/atlassian/atlaskit-mk-2/pull-requests/{n}")).unwrap()
    }

    fn http(code: u16, url: &str, body: &str) -> anyhow::Error {
        anyhow::Error::new(HttpError { code, url: url.into(), body: body.into(), authed: false })
    }

    fn page(values: &Value) -> String {
        json!({"values": values, "next": null}).to_string()
    }

    type Log = Arc<Mutex<Vec<String>>>;

    /// A client whose transport is `script(url, n)` (`n` = how many times that url was asked before); every url is logged.
    fn fake(authed: bool, script: impl Fn(&str, usize) -> Result<String> + Send + Sync + 'static) -> (Client, Log) {
        let log: Log = Arc::default();
        let counts: Arc<Mutex<HashMap<String, usize>>> = Arc::default();
        let l2 = log.clone();
        let get: GetFn = Arc::new(move |url, _limit, _max| {
            l2.lock().unwrap().push(url.clone());
            let n = {
                let mut c = counts.lock().unwrap();
                let e = c.entry(url.clone()).or_insert(0);
                *e += 1;
                *e - 1
            };
            let r = script(&url, n);
            Box::pin(async move { r })
        });
        (Client::with_transport(get, authed), log)
    }

    /// The usual routes of one PR fixture; `diff(n)` answers the n-th `/diff` request.
    fn routes(f: Value, diff: impl Fn(usize) -> Result<String> + Send + Sync + 'static) -> impl Fn(&str, usize) -> Result<String> + Send + Sync + 'static {
        move |url, n| {
            if url.ends_with("/diff") {
                diff(n)
            } else if url.contains("/commits?") {
                if f["commits"].as_array().is_some_and(|c| c.is_empty()) && f["pr"]["state"] != "OPEN" {
                    Err(http(404, url, "{\"type\":\"error\",\"error\":{\"message\":\"gone\"}}"))
                } else {
                    Ok(page(&f["commits"]))
                }
            } else if url.contains("/comments?") {
                Ok(page(&f["comments"]))
            } else if url.contains("/diffstat") {
                Ok(page(&json!([
                    {"status": "modified", "lines_added": 4, "lines_removed": 1, "old": {"path": "a.js"}, "new": {"path": "a.js"}},
                    {"status": "modified", "lines_added": null, "lines_removed": null, "old": {"path": "yarn.lock"}, "new": {"path": "yarn.lock"}}
                ])))
            } else if url.contains("/commit/") {
                Err(http(404, url, "{}"))
            } else {
                Ok(f["pr"].to_string())
            }
        }
    }

    fn short(urls: &[String]) -> Vec<String> {
        urls.iter().map(|u| u.split("/2.0/repositories/").nth(1).unwrap_or(u).to_string()).collect()
    }

    #[test]
    fn head_side_requests_go_to_the_source_repository() {
        let r = ref_of(3682);
        assert_eq!(head_repo_of(&r, "jesstelford/atlaskit-mk-2"), "jesstelford/atlaskit-mk-2");
        // unknown head repository: the PR's own (destination) repository
        assert_eq!(head_repo_of(&r, ""), "atlassian/atlaskit-mk-2");
        assert_eq!(head_repo_of(&r, "garbage"), "atlassian/atlaskit-mk-2");
        let pr = map_pr(&fx(FORK)["pr"], &r);
        assert_eq!(pr.head_repo, "jesstelford/atlaskit-mk-2");
        assert_eq!(pr.base_sha, fx(FORK)["pr"]["destination"]["commit"]["hash"].as_str().unwrap());
        assert!(pr.url.contains("atlassian/atlaskit-mk-2/pull-requests/3682"));
    }

    #[test]
    fn plans_the_minimum_without_credentials() {
        use Call::*;
        // pure: unauthenticated = pr, diff, commits, comments; nothing derivable is requested again
        assert_eq!(plan_calls(false, false, false), vec![Pr, Diff, Commits, Comments]);
        assert_eq!(plan_calls(false, false, true), vec![Pr, Diff, Commits, Comments]);
        // the diffstat only when the diff failed
        assert_eq!(plan_calls(false, true, false), vec![Pr, Diff, Commits, Comments, Diffstat]);
        // credentials: base sha resolved best-effort; head resolved only when the commit list is missing
        assert_eq!(plan_calls(true, false, false), vec![Pr, Diff, Commits, Comments, ResolveBase]);
        assert_eq!(plan_calls(true, false, true), vec![Pr, Diff, Commits, Comments, ResolveHead, ResolveBase]);
    }

    #[tokio::test]
    async fn fork_pr_open_makes_four_requests_and_a_full_head_sha() {
        let f = fx(FORK);
        let (c, log) = fake(false, routes(f.clone(), |_| Ok(EXCLUDED_DIFF.to_string())));
        let got = fetch_with(&c, &ref_of(3682)).await.unwrap();
        let urls = short(&log.lock().unwrap());
        assert_eq!(urls.len(), 4, "{urls:?}");
        assert!(urls[0].ends_with("pullrequests/3682") && urls[1].ends_with("/diff") && urls[2].contains("/commits?") && urls[3].contains("/comments?"));
        assert!(!urls.iter().any(|u| u.contains("diffstat") || u.contains("/commit/")), "{urls:?}");
        assert_eq!(got.pr.head_repo, "jesstelford/atlaskit-mk-2");
        assert_eq!(got.pr.head_sha, "bd5884b0649b98604c74defc651ee3ee8f923fdc");
        assert_eq!(got.pr.commits, 1);
        assert!(got.warnings.is_empty(), "{:?}", got.warnings);
        assert_eq!(got.files.len(), 3);
    }

    #[tokio::test]
    async fn authenticated_open_resolves_the_base_sha_but_not_the_head() {
        let f = fx(OPEN);
        let base = f["pr"]["destination"]["commit"]["hash"].as_str().unwrap().to_string();
        let full = format!("{base}{}", "0".repeat(40 - base.len()));
        let (b2, full2) = (base.clone(), full.clone());
        let routes = routes(f, |_| Ok(String::new()));
        let (c, log) = fake(true, move |url, n| {
            if url.contains(&format!("/commit/{b2}")) {
                Ok(json!({"hash": full2}).to_string())
            } else {
                routes(url, n)
            }
        });
        let got = fetch_with(&c, &ref_of(8024)).await.unwrap();
        let urls = short(&log.lock().unwrap());
        assert_eq!(urls.iter().filter(|u| u.contains("/commit/")).count(), 1, "{urls:?}");
        assert_eq!(got.pr.base_sha, full);
        assert_eq!(got.pr.head_sha.len(), 40);
    }

    #[tokio::test]
    async fn a_429_on_the_diff_is_retried_once_with_progress() {
        let f = fx(OPEN);
        let seen: Arc<Mutex<Vec<String>>> = Arc::default();
        let s2 = seen.clone();
        let (c, log) = fake(false, routes(f, |n| if n == 0 { Err(http(429, "u/diff", "Rate limit for this resource has been exceeded")) } else { Ok(EXCLUDED_DIFF.to_string()) }));
        let c = c.with_progress(Arc::new(move |m| s2.lock().unwrap().push(m.to_string())));
        let got = fetch_with(&c, &ref_of(8024)).await.unwrap();
        assert_eq!(got.files.len(), 3);
        assert!(got.warnings.is_empty());
        let urls = short(&log.lock().unwrap());
        assert_eq!(urls.iter().filter(|u| u.ends_with("/diff")).count(), 2);
        let msgs = seen.lock().unwrap();
        assert!(msgs.len() == 1 && msgs[0].starts_with("Bitbucket rate limit, retrying in "), "{msgs:?}");
    }

    #[tokio::test]
    async fn a_persistent_429_is_a_retryable_error_never_a_diffless_analysis() {
        let f = fx(OPEN);
        let (c, log) = fake(false, routes(f, |_| Err(http(429, "u/diff", ""))));
        let e = match fetch_with(&c, &ref_of(8024)).await {
            Ok(_) => panic!("must not succeed without a diff"),
            Err(e) => format!("{e:#}"),
        };
        assert!(e.contains("unauthenticated Bitbucket is limited to about one request a minute"), "{e}");
        assert!(e.contains("BITBUCKET_EMAIL + BITBUCKET_API_TOKEN"), "{e}");
        let urls = short(&log.lock().unwrap());
        assert_eq!(urls.iter().filter(|u| u.ends_with("/diff")).count(), 2, "one retry only");
        assert!(!urls.iter().any(|u| u.contains("diffstat")), "no diffstat fallback for a rate limit: {urls:?}");
    }

    #[tokio::test]
    async fn a_server_error_is_retried_then_reported() {
        let f = fx(OPEN);
        let (c, _) = fake(false, routes(f, |_| Err(http(502, "u/diff", "bad gateway"))));
        let e = fetch_with(&c, &ref_of(8024)).await.err().map(|e| format!("{e:#}")).unwrap();
        assert!(e.contains("502") && e.contains("retried once"), "{e}");
    }

    #[tokio::test]
    async fn the_diffstat_stands_in_only_for_a_too_large_diff_and_warns() {
        for failure in [http(555, "u/diff", "diff too large"), anyhow!("`curl` timed out after 120s")] {
            let f = fx(OPEN);
            let (code, text) = (http_error(&failure).map(|h| h.code), format!("{failure:#}"));
            let (c, log) = fake(false, routes(f, move |_| Err(match code { Some(c) => http(c, "u/diff", "diff too large"), None => anyhow!("{text}") })));
            let got = fetch_with(&c, &ref_of(8024)).await.unwrap();
            assert!(got.files.iter().all(|f| f.hunks.is_empty()));
            assert_eq!(got.files.len(), 2);
            assert!(got.warnings.iter().any(|w| w.contains("diffstat") && w.contains("no hunks")), "{:?}", got.warnings);
            let urls = short(&log.lock().unwrap());
            assert_eq!(urls.iter().filter(|u| u.contains("diffstat")).count(), 1);
            assert_eq!(urls.iter().filter(|u| u.ends_with("/diff")).count(), 1, "a too-large diff is not retried");
            // null line counts are unknown (truncated + note), not "+0 -0"
            let lock = got.files.iter().find(|f| f.path == "yarn.lock").unwrap();
            assert!(lock.truncated && !lock.note.is_empty());
        }
    }

    #[tokio::test]
    async fn declined_pr_with_a_deleted_branch_keeps_metadata_and_comments() {
        let f = fx(DECLINED);
        let (c, log) = fake(false, routes(f, |_| Err(http(404, "u/diff", "{\"type\":\"error\",\"error\":{\"message\":\"The source or destination could not be found for spec\"}}"))));
        let got = fetch_with(&c, &ref_of(1896)).await.unwrap();
        assert!(got.files.is_empty());
        assert_eq!(got.pr.state, "DECLINED");
        assert!(!got.pr.comments.is_empty());
        assert!(got.warnings.iter().any(|w| w.contains("source branch deleted, diff unavailable")), "{:?}", got.warnings);
        // no diffstat and no commits request for a PR whose source is gone
        let urls = short(&log.lock().unwrap());
        assert_eq!(urls.len(), 3, "{urls:?}");
    }

    #[tokio::test]
    async fn a_404_on_an_open_pr_says_what_bitbucket_said_and_does_not_blame_credentials() {
        let body = "{\"type\":\"error\",\"error\":{\"message\":\"The source or destination could not be found for spec\"}}";
        let f = fx(OPEN);
        let (c, _) = fake(false, routes(f, move |_| Err(http(404, "https://api.bitbucket.org/x/diff", body))));
        let e = fetch_with(&c, &ref_of(8024)).await.err().map(|e| format!("{e:#}")).unwrap();
        assert!(e.contains("The source or destination could not be found for spec"), "{e}");
        assert!(e.contains("private or nonexistent; set BITBUCKET_EMAIL + BITBUCKET_API_TOKEN for private repositories"), "{e}");
        assert!(!e.contains("check your credentials"), "{e}");
        let authed = HttpError { code: 404, url: "u".into(), body: String::new(), authed: true }.to_string();
        assert!(authed.contains("credentials have no access"), "{authed}");
    }

    #[tokio::test]
    async fn a_merged_prs_commit_list_drops_the_merge_commit() {
        let f = fx(MERGED);
        let merge = f["pr"]["merge_commit"]["hash"].as_str().unwrap().to_string();
        assert!(f["commits"][0]["hash"].as_str().unwrap().starts_with(&merge), "fixture: merge commit first");
        let (c, _) = fake(false, routes(f.clone(), |_| Ok(EXCLUDED_DIFF.to_string())));
        let got = fetch_with(&c, &ref_of(7088)).await.unwrap();
        assert_eq!(got.pr.commits, 2);
        assert!(got.pr.commits_list.iter().all(|c| !c.sha.starts_with(&merge)));
        // the head is the PR's own head commit, not the merge commit
        assert!(got.pr.head_sha.starts_with("5609077d6c17") && got.pr.head_sha.len() == 40, "{}", got.pr.head_sha);
        assert_eq!(drop_merge_commit(f["commits"].as_array().unwrap(), &merge).len(), 2);
        assert_eq!(drop_merge_commit(f["commits"].as_array().unwrap(), "").len(), 3);
    }

    #[test]
    fn mentions_become_display_names() {
        let pr = fx(FORK)["pr"].clone();
        let comments = vec![json!({"user": {"display_name": "Zed", "uuid": "{1111-2222}", "account_id": "557058:zed"}})];
        let names = mention_names(&pr, &comments);
        let acct = "557058:d89f19ea-809d-4b0c-bc41-3b06e308e721";
        assert_eq!(replace_mentions(&format!("hi @{{{acct}}}, and @{{557058:zed}} / @{{1111-2222}}"), &names), "hi @jesstelford, and @Zed / @Zed");
        // the participant list is used as well
        assert_eq!(replace_mentions("@{557058:b8ef8c49-c789-4d00-a432-41c7b91a004b}", &names), "@Raja Bellebon");
        // unknown ids and malformed ones
        assert_eq!(replace_mentions("@{557058:nobody} @{ } text @ {x}", &names), "@user @{ } text @ {x}");
        assert_eq!(replace_mentions("no mention [@jesstelford](https://bitbucket.org/jesstelford)", &names), "no mention [@jesstelford](https://bitbucket.org/jesstelford)");
    }

    #[tokio::test]
    async fn mentions_in_the_description_and_comments_are_replaced_in_the_fetched_pr() {
        let mut f = fx(FORK);
        let acct = "557058:d89f19ea-809d-4b0c-bc41-3b06e308e721";
        f["pr"]["description"] = json!(format!("ping @{{{acct}}} and @{{999:ghost}}"));
        f["comments"][0]["content"]["raw"] = json!(format!("thanks @{{{acct}}}"));
        let (c, _) = fake(false, routes(f, |_| Ok(EXCLUDED_DIFF.to_string())));
        let got = fetch_with(&c, &ref_of(3682)).await.unwrap();
        assert_eq!(got.pr.body, "ping @jesstelford and @user");
        assert!(got.pr.comments.iter().any(|c| c.body == "thanks @jesstelford"));
        assert!(got.pr.comments.iter().all(|c| !c.body.contains("@{")));
    }

    #[test]
    fn file_level_inline_comments_are_right_side_threads_without_a_line() {
        let cs = fx(DECLINED)["comments"].clone();
        let file_level: Vec<Value> = cs.as_array().unwrap().iter().filter(|c| c["inline"]["to"].is_null() && c["inline"]["from"].is_null() && c["inline"]["path"].is_string()).cloned().collect();
        assert!(!file_level.is_empty(), "fixture has file-level comments");
        let t = map_threads(&file_level);
        assert!(!t.is_empty());
        for th in &t {
            assert_eq!((th.side.as_str(), th.line, th.original_line), ("RIGHT", None, None));
        }
        // an old-side-only comment stays LEFT
        let left = map_threads(&[json!({"id": 1, "content": {"raw": "x"}, "user": {}, "created_on": "t", "inline": {"path": "a", "from": 3, "to": null}})]);
        assert_eq!((left[0].side.as_str(), left[0].line), ("LEFT", Some(3)));
    }

    #[test]
    fn inbox_hint_only_for_seen_bitbucket_without_credentials() {
        assert_eq!(inbox_hints(true, false), vec!["Bitbucket inbox: set BITBUCKET_EMAIL, BITBUCKET_API_TOKEN, BITBUCKET_WORKSPACE".to_string()]);
        assert!(inbox_hints(false, false).is_empty());
        assert!(inbox_hints(true, true).is_empty());
    }

    #[test]
    fn diffstat_unknown_counts_are_not_zero() {
        let f = files_from_diffstat(&[json!({"status": "modified", "lines_added": null, "lines_removed": null, "old": {"path": "yarn.lock"}, "new": {"path": "yarn.lock"}})]);
        assert!(f[0].truncated && f[0].note.contains("unavailable"));
    }

    #[test]
    fn error_messages() {
        let m = |code, authed| HttpError { code, url: "https://api.bitbucket.org/x".into(), body: "{\"error\":{\"message\":\"nope\"}}".into(), authed }.to_string();
        assert!(m(429, false).contains("unauthenticated Bitbucket is limited to about one request a minute; set BITBUCKET_EMAIL + BITBUCKET_API_TOKEN"));
        assert!(!m(429, true).contains("unauthenticated"));
        assert!(m(404, false).contains("nope"));
        assert!(m(500, false).contains("HTTP 500") && m(500, false).contains("nope"));
        assert!(m(401, false).contains("BITBUCKET_API_TOKEN"));
    }

    #[test]
    fn threads_from_inline_comments() {
        let cs = vec![
            json!({"id": 1, "content": {"raw": "root"}, "user": {"display_name": "A"}, "created_on": "t1", "inline": {"path": "x.rs", "to": 4}}),
            json!({"id": 2, "content": {"raw": "reply"}, "user": {"display_name": "B"}, "created_on": "t2", "parent": {"id": 1}, "inline": {"path": "x.rs", "to": 4}}),
            json!({"id": 3, "content": {"raw": "reply2"}, "user": {"display_name": "A"}, "created_on": "t3", "parent": {"id": 2}, "inline": {"path": "x.rs", "to": 4}}),
            json!({"id": 4, "content": {"raw": "general"}, "user": {"display_name": "C"}, "created_on": "t4"}),
            json!({"id": 5, "content": {"raw": "other"}, "user": {"display_name": "C"}, "created_on": "t5", "inline": {"path": "y.rs", "from": 9, "to": null}}),
        ];
        let t = map_threads(&cs);
        assert_eq!(t.len(), 2);
        assert_eq!((t[0].path.as_str(), t[0].line, t[0].comments.len()), ("x.rs", Some(4), 3));
        assert_eq!((t[1].path.as_str(), t[1].line), ("y.rs", Some(9)));
    }

    #[test]
    fn maps_build_statuses_and_stack_queries() {
        use serde_json::json;
        let ci = map_ci(&[
            json!({"name": "Pipeline #12", "key": "k1", "state": "SUCCESSFUL", "url": "https://bitbucket.org/ws/r/pipelines/12"}),
            json!({"name": "", "key": "sonar", "state": "FAILED", "url": "ftp://x"}),
            json!({"name": "deploy", "state": "INPROGRESS"}),
            json!({"name": "stopped one", "state": "STOPPED"}),
        ]);
        assert_eq!(ci.state, "failing");
        assert_eq!((ci.counts.passing, ci.counts.failing, ci.counts.running, ci.counts.total), (1, 2, 1, 4));
        assert_eq!(ci.checks.iter().find(|c| c.name == "sonar").unwrap().url, None);
        assert_eq!(map_ci(&[]).state, "none");
        assert!(q_safe("feature/x-1") && !q_safe("a\"b") && !q_safe("a\\b") && !q_safe(""));
        let prs = stack_prs(&[json!({"id": 5, "title": "T", "state": "open", "links": {"html": {"href": "https://bitbucket.org/ws/r/pull-requests/5"}}}), json!({"title": "no id"})]);
        assert_eq!(prs.len(), 1);
        assert_eq!((prs[0].number, prs[0].state.as_str()), (5, "OPEN"));
    }

    #[tokio::test]
    async fn without_credentials_extras_cost_no_request() {
        if has_credentials() {
            return; // the environment has real credentials: this test is about the unauthenticated path
        }
        let r = PrRef::Bitbucket { workspace: "ws".into(), repo: "r".into(), id: 1 };
        let e = extras(&r, &Pr::default()).await;
        assert!(e.ci.is_none() && e.stack.is_none() && e.linked_issues.is_empty());
    }
}

#[cfg(test)]
mod draft_tests {
    use super::*;
    use serde_json::json;
    use std::sync::Mutex;

    fn rf() -> PrRef {
        crate::url::parse("https://bitbucket.org/ws/repo/pull-requests/7").unwrap()
    }
    fn note(k: &str, path: Option<&str>, line: Option<u32>, side: Option<&str>) -> NoteIn {
        NoteIn { key: k.into(), path: path.map(String::from), line, side: side.map(String::from), body: format!("body {k}") }
    }

    type SendLog = Arc<Mutex<Vec<(String, String, Option<String>)>>>;

    /// A sender that records (method, url, body) and answers from `script(method, url, call index)`.
    fn sender(script: impl Fn(&str, &str, usize) -> Result<String> + Send + Sync + 'static) -> (SendFn, SendLog) {
        let log: SendLog = Arc::default();
        let l2 = log.clone();
        let f: SendFn = Arc::new(move |m, u, b| {
            let n = {
                let mut l = l2.lock().unwrap();
                l.push((m.to_string(), u.clone(), b));
                l.len() - 1
            };
            let r = script(m, &u, n);
            Box::pin(async move { r })
        });
        (f, log)
    }

    #[test]
    fn builds_pending_comment_bodies() {
        let v = comment_json(&note("a", Some("src/a.rs"), Some(5), None));
        assert_eq!(v["pending"], json!(true));
        assert_eq!(v["inline"], json!({"path": "src/a.rs", "to": 5}));
        let v = comment_json(&note("b", Some("src/a.rs"), Some(9), Some("LEFT")));
        assert_eq!(v["inline"], json!({"path": "src/a.rs", "from": 9}));
        let v = comment_json(&note("c", Some("src/a.rs"), None, None));
        assert_eq!(v["inline"], json!({"path": "src/a.rs"}));
        let v = comment_json(&note("d", None, None, None));
        assert!(v.get("inline").is_none());
        assert_eq!(v["content"]["raw"], "body d");
    }

    #[tokio::test]
    async fn keeps_pending_comments_and_checks_only_the_first() {
        let (send, log) = sender(|_, _, n| Ok(json!({"id": 100 + n, "pending": true, "links": {"html": {"href": "https://bitbucket.org/c"}}}).to_string()));
        let res = draft_add_with(&send, &rf(), &[note("a", Some("a.rs"), Some(1), None), note("b", None, None, None)]).await.unwrap();
        assert_eq!(res.len(), 2);
        assert!(res.iter().all(|r| r.ok));
        assert_eq!(res[0].id.as_deref(), Some("100"));
        let l = log.lock().unwrap();
        assert!(l.iter().all(|(m, u, _)| m == "POST" && u.ends_with("/pullrequests/7/comments")));
    }

    #[tokio::test]
    async fn a_comment_that_is_not_a_draft_is_deleted_and_the_batch_stops() {
        // the first answer says pending: false (or omits the flag) -> delete it, send nothing else
        for first in [json!({"id": 55, "pending": false}), json!({"id": 55})] {
            let (send, log) = sender(move |_, _, _| Ok(first.to_string()));
            let e = draft_add_with(&send, &rf(), &[note("a", None, None, None), note("b", None, None, None)]).await.unwrap_err();
            assert!(e.to_string().contains("did not keep the comment as a draft; it was removed again"), "{e}");
            let l = log.lock().unwrap();
            assert_eq!(l.len(), 2, "one POST, one DELETE, nothing more: {l:?}");
            assert_eq!((l[1].0.as_str(), l[1].1.as_str()), ("DELETE", "https://api.bitbucket.org/2.0/repositories/ws/repo/pullrequests/7/comments/55"));
        }
    }

    #[tokio::test]
    async fn a_failed_cleanup_is_reported_loudly() {
        let (send, _) = sender(|m, _, _| if m == "DELETE" { Err(anyhow!("boom")) } else { Ok(json!({"id": 9, "pending": false}).to_string()) });
        let e = draft_add_with(&send, &rf(), &[note("a", None, None, None)]).await.unwrap_err();
        assert!(e.to_string().contains("delete comment 9 on Bitbucket yourself"), "{e}");
    }

    #[tokio::test]
    async fn one_failed_note_does_not_fail_the_batch() {
        let (send, _) = sender(|_, _, n| if n == 1 { Err(anyhow!("HTTP 400")) } else { Ok(json!({"id": n, "pending": true}).to_string()) });
        let res = draft_add_with(&send, &rf(), &[note("a", None, None, None), note("b", None, None, None), note("c", None, None, None)]).await.unwrap();
        assert_eq!(res.iter().map(|r| r.ok).collect::<Vec<_>>(), vec![true, false, true]);
        assert!(res[1].error.as_deref().unwrap().contains("HTTP 400"));
    }

    #[test]
    fn reads_back_only_my_pending_comments() {
        let v = vec![
            json!({"id": 1, "pending": true, "user": {"uuid": "{me}"}, "content": {"raw": "mine"}, "inline": {"path": "a.rs", "to": 4}, "links": {"html": {"href": "https://bitbucket.org/x"}}}),
            json!({"id": 2, "pending": true, "user": {"uuid": "{other}"}, "content": {"raw": "theirs"}}),
            json!({"id": 3, "pending": false, "user": {"uuid": "{me}"}, "content": {"raw": "published"}}),
            json!({"id": 4, "pending": true, "deleted": true, "user": {"uuid": "{me}"}, "content": {"raw": ""}}),
            json!({"id": 5, "pending": true, "user": {"uuid": "{me}"}, "content": {"raw": "old line"}, "inline": {"path": "b.rs", "from": 8, "to": null}}),
        ];
        let d = pending_of(&v, "{me}");
        assert_eq!(d.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(), vec!["1", "5"]);
        assert_eq!((d[0].line, d[0].side.as_deref()), (Some(4), Some("RIGHT")));
        assert_eq!((d[1].line, d[1].side.as_deref()), (Some(8), Some("LEFT")));
        assert!(pending_of(&v, "").is_empty());
    }

    #[test]
    fn config_quoting_of_a_json_body() {
        let body = comment_json(&NoteIn { key: "k".into(), body: "line1\n\"q\" \\ tab\t".into(), ..Default::default() }).to_string();
        assert!(!cfg_quote_full(&body).contains('\n'));
        assert!(cfg_quote_full("a\nb").contains("\\n"));
    }

    #[tokio::test]
    async fn without_credentials_the_draft_is_unavailable() {
        let c = Client::with_transport(Arc::new(|_, _, _| Box::pin(async { Err(anyhow!("no request expected")) })), false);
        let d = draft_read_with(&c, &rf()).await;
        assert!(!d.available && d.reason.unwrap().contains("credentials"));
        assert_eq!(d.viewed_sync, "unavailable");
    }
}
