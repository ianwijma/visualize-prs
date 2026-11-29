//! Bitbucket Cloud provider: REST API 2.0 through `curl`.
//! Auth from env (first match wins): `BITBUCKET_EMAIL` + `BITBUCKET_API_TOKEN` (Atlassian API token,
//! basic auth), `BITBUCKET_TOKEN` (Bearer; workspace/repository access tokens) or the legacy
//! `BITBUCKET_USERNAME` + `BITBUCKET_APP_PASSWORD` (basic).

use super::{args, s, u, Fetched, HeadCheck, CALL_TIMEOUT, DIFF_TIMEOUT};
use crate::diff::parse_unified;
use crate::model::*;
use crate::url::PrRef;
use anyhow::{anyhow, bail, Context, Result};
use serde_json::Value;
use std::collections::HashMap;

const API: &str = "https://api.bitbucket.org";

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

/// Raw content of `path` at commit `sha`.
pub async fn fetch_file(r: &PrRef, sha: &str, path: &str) -> Result<String> {
    let (ws, repo, _) = parts(r);
    super::check_repo_path(path)?;
    get_capped(format!("{API}/2.0/repositories/{ws}/{repo}/src/{sha}/{}", pct_path(path)), std::time::Duration::from_secs(30), super::MAX_FILE_OUT).await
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

async fn get(url: String) -> Result<String> {
    get_within(url, CALL_TIMEOUT).await
}

/// `curl --max-time` is the primary limit; the outer timeout is a backstop.
async fn get_within(url: String, limit: std::time::Duration) -> Result<String> {
    get_capped(url, limit, super::MAX_OUT).await
}

async fn get_capped(url: String, limit: std::time::Duration, max_out: usize) -> Result<String> {
    let cfg = auth_config();
    let out = super::run_capped(
        "curl",
        args!["-sS", "-L", "-g", "--path-as-is", "--proto", "=https", "--proto-redir", "=https", "--max-time", limit.as_secs(), "--connect-timeout", "10", "-K", "-", "-H", "Accept: application/json, text/plain", "-w", "\n%{http_code}", &url],
        Some(cfg),
        limit + std::time::Duration::from_secs(10),
        max_out,
    )
    .await?;
    let (body, code) = split_status(&out);
    match code {
        200..=299 => Ok(body.to_string()),
        401 | 403 => bail!(
            "Bitbucket returned HTTP {code}: set BITBUCKET_EMAIL + BITBUCKET_API_TOKEN (an Atlassian API token with Bitbucket read scopes, \
             created at id.atlassian.com), or BITBUCKET_TOKEN (a workspace/repository access token); legacy BITBUCKET_USERNAME + \
             BITBUCKET_APP_PASSWORD still works if your app password has not expired"
        ),
        404 => bail!("Bitbucket returned 404 for {url} (wrong URL, or no access: check your credentials)"),
        _ => bail!("Bitbucket returned HTTP {code} for {url}: {}", body.chars().take(300).collect::<String>()),
    }
}

async fn get_json(url: String) -> Result<Value> {
    let t = get(url.clone()).await?;
    serde_json::from_str(&t).with_context(|| format!("invalid JSON from {url}"))
}

/// Follow `next` links, collecting `values` (bounded).
async fn get_paged(url: String) -> Result<Vec<Value>> {
    let mut out = Vec::new();
    let mut next = Some(url);
    let mut pages = 0;
    while let Some(u) = next.take() {
        let v = get_json(u).await?;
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
        threads: Vec::new(),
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
        let line = first["inline"]["to"].as_u64().or_else(|| first["inline"]["from"].as_u64()).map(|n| n as u32);
        out.push(Thread {
            path: path.to_string(),
            line,
            start_line: None,
            side: if first["inline"]["to"].as_u64().is_some() { "RIGHT".into() } else { "LEFT".into() },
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

/// Fallback when `/diff` fails: build file entries from `/diffstat` (no hunks, marked truncated).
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
            let (a, d) = (u(v, "lines_added") as u32, u(v, "lines_removed") as u32);
            Some(FileDiff {
                path,
                old_path,
                status,
                additions: a,
                deletions: d,
                binary: false,
                hunks: Vec::new(),
                truncated: a + d > 0,
                analysis: None,
                noise_ratio: 0.0,
                hint: String::new(),
                untested: false,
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

pub async fn fetch(r: &PrRef) -> Result<Fetched> {
    let (ws, repo, id) = parts(r);
    let base = format!("{API}/2.0/repositories/{ws}/{repo}/pullrequests/{id}");
    let (pr_v, diff, comments, commits, stat) = tokio::join!(
        get_json(base.clone()),
        get_within(format!("{base}/diff"), DIFF_TIMEOUT),
        get_paged(format!("{base}/comments?pagelen=100")),
        get_paged(format!("{base}/commits?pagelen=100")),
        get_paged(format!("{base}/diffstat?pagelen=100")),
    );
    let mut pr = map_pr(&pr_v?, r);
    // The PR payload carries abbreviated hashes (12 chars); resolve the full shas (falls back to the short ones).
    let repo_base = format!("{API}/2.0/repositories/{ws}/{repo}");
    let (head_full, base_full) = tokio::join!(resolve_full_sha(&repo_base, &pr.head_sha), resolve_full_sha(&repo_base, &pr.base_sha));
    pr.head_sha = head_full;
    pr.base_sha = base_full;
    let files = match diff {
        Ok(text) => parse_unified(&text),
        Err(first) => match stat {
            Ok(values) => {
                eprintln!("vpr: Bitbucket diff unavailable ({first:#}); using diffstat only");
                files_from_diffstat(&values)
            }
            Err(e) => bail!("{first:#}\n(diffstat fallback also failed: {e:#})"),
        },
    };
    if let Ok(c) = comments {
        pr.threads = map_threads(&c);
        pr.comments = map_comments(&c);
        pr.comments.sort_by(|a, b| a.created_at.cmp(&b.created_at));
    }
    if let Ok(c) = commits {
        pr.commits_list = map_commits(&c);
    }
    pr.commits = pr.commits_list.len() as u64;
    pr.additions = files.iter().map(|f| f.additions as u64).sum();
    pr.deletions = files.iter().map(|f| f.deletions as u64).sum();
    Ok(Fetched { pr, files })
}

/// Full 40-character sha for a (possibly abbreviated) hash via `/commit/{hash}`; the input itself when it is already
/// full, empty, or cannot be resolved.
async fn resolve_full_sha(repo_base: &str, hash: &str) -> String {
    if hash.len() >= 40 || hash.is_empty() {
        return hash.to_string();
    }
    match get_json(format!("{repo_base}/commit/{hash}")).await {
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

pub async fn fetch_commit(r: &PrRef, sha: &str) -> Result<CommitDetail> {
    let (ws, repo, _) = parts(r);
    let base = format!("{API}/2.0/repositories/{ws}/{repo}");
    let (meta, diff) = tokio::join!(get_json(format!("{base}/commit/{sha}")), get_within(format!("{base}/diff/{sha}"), DIFF_TIMEOUT));
    let c = map_commit(&meta?);
    Ok(CommitDetail { sha: c.sha, message: c.message, author: c.author, date: c.date, files: parse_unified(&diff?) })
}

pub async fn check_head(r: &PrRef, known_head: &str) -> Result<HeadCheck> {
    let (ws, repo, id) = parts(r);
    let base = format!("{API}/2.0/repositories/{ws}/{repo}/pullrequests/{id}");
    let v = get_json(format!("{base}?fields=source.commit.hash")).await?;
    let head = s(&v, &["source", "commit", "hash"]);
    let same = head.is_empty()
        || (!known_head.is_empty() && (known_head.starts_with(&head) || head.starts_with(known_head)));
    if same {
        return Ok(HeadCheck { head_sha: known_head.into(), commits: Vec::new() });
    }
    let c = get_paged(format!("{base}/commits?pagelen=100")).await?;
    Ok(HeadCheck { head_sha: head, commits: map_commits(&c) })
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
}
