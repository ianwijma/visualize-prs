//! Bitbucket Cloud provider: REST API 2.0 through `curl`.
//! Auth from env: `BITBUCKET_TOKEN` (Bearer) or `BITBUCKET_USERNAME` + `BITBUCKET_APP_PASSWORD` (basic).

use super::{run, s, u, Fetched, HeadCheck};
use crate::diff::parse_unified;
use crate::model::*;
use crate::url::PrRef;
use anyhow::{anyhow, bail, Context, Result};
use serde_json::Value;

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
    env("BITBUCKET_TOKEN").is_some() || (env("BITBUCKET_USERNAME").is_some() && env("BITBUCKET_APP_PASSWORD").is_some())
}

fn cfg_quote(v: &str) -> String {
    v.replace('\\', "\\\\").replace('"', "\\\"")
}

/// curl config (fed on stdin so secrets never show up in `ps`).
fn auth_config() -> String {
    if let Some(t) = env("BITBUCKET_TOKEN") {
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

fn get(url: &str) -> impl std::future::Future<Output = Result<String>> {
    let url = url.to_string();
    get_impl(url)
}

async fn get_impl(url: String) -> Result<String> {
    let url = url.as_str();
    let cfg = auth_config();
    let out = run(
        "curl",
        &["-sS", "-L", "-K", "-", "-H", "Accept: application/json, text/plain", "-w", "\n%{http_code}", url],
        Some(&cfg),
    )
    .await?;
    let (body, code) = split_status(&out);
    match code {
        200..=299 => Ok(body.to_string()),
        401 | 403 => bail!(
            "Bitbucket returned HTTP {code}: set BITBUCKET_TOKEN, or BITBUCKET_USERNAME + BITBUCKET_APP_PASSWORD (needs pull request read access)"
        ),
        404 => bail!("Bitbucket returned 404 for {url} (wrong URL, or no access: check your credentials)"),
        _ => bail!("Bitbucket returned HTTP {code} for {url}: {}", body.chars().take(300).collect::<String>()),
    }
}

fn get_json(url: &str) -> impl std::future::Future<Output = Result<Value>> {
    let url = url.to_string();
    get_json_impl(url)
}

async fn get_json_impl(url: String) -> Result<Value> {
    let url = url.as_str();
    let t = get(url).await?;
    serde_json::from_str(&t).with_context(|| format!("invalid JSON from {url}"))
}

/// Follow `next` links, collecting `values` (bounded).
fn get_paged(url: &str) -> impl std::future::Future<Output = Result<Vec<Value>>> {
    let url = url.to_string();
    get_paged_impl(url)
}

async fn get_paged_impl(url: String) -> Result<Vec<Value>> {
    let url = url.as_str();
    let mut out = Vec::new();
    let mut next = Some(url.to_string());
    let mut pages = 0;
    while let Some(u) = next.take() {
        let v = get_json(&u).await?;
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
    }
}

pub fn map_comments(values: &[Value]) -> Vec<Comment> {
    values
        .iter()
        .filter(|c| !c["deleted"].as_bool().unwrap_or(false))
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
    let (pr_v, diff, comments, commits) = tokio::join!(
        get_json(&base),
        get(&format!("{base}/diff")),
        get_paged(&format!("{base}/comments?pagelen=100")),
        get_paged(&format!("{base}/commits?pagelen=100")),
    );
    let mut pr = map_pr(&pr_v?, r);
    let files = parse_unified(&diff?);
    if let Ok(c) = comments {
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

pub async fn fetch_commit(r: &PrRef, sha: &str) -> Result<CommitDetail> {
    let (ws, repo, _) = parts(r);
    let base = format!("{API}/2.0/repositories/{ws}/{repo}");
    let (meta, diff) = tokio::join!(get_json(&format!("{base}/commit/{sha}")), get(&format!("{base}/diff/{sha}")));
    let c = map_commit(&meta?);
    Ok(CommitDetail { sha: c.sha, message: c.message, author: c.author, date: c.date, files: parse_unified(&diff?) })
}

pub async fn check_head(r: &PrRef, known_head: &str) -> Result<HeadCheck> {
    let (ws, repo, id) = parts(r);
    let base = format!("{API}/2.0/repositories/{ws}/{repo}/pullrequests/{id}");
    let v = get_json(&format!("{base}?fields=source.commit.hash")).await?;
    let head = s(&v, &["source", "commit", "hash"]);
    let same = head.is_empty()
        || (!known_head.is_empty() && (known_head.starts_with(&head) || head.starts_with(known_head)));
    if same {
        return Ok(HeadCheck { head_sha: known_head.into(), commits: Vec::new() });
    }
    let c = get_paged(&format!("{base}/commits?pagelen=100")).await?;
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

pub async fn inbox() -> Inbox {
    let mut out = Inbox::default();
    if !has_credentials() {
        return out;
    }
    let res: Result<(Vec<InboxPr>, Vec<InboxPr>)> = async {
        let ws = env("BITBUCKET_WORKSPACE").ok_or_else(|| anyhow!("BITBUCKET_WORKSPACE is not set"))?;
        let me = get_json(&format!("{API}/2.0/user")).await?;
        let uuid = s(&me, &["uuid"]);
        let enc = uuid.replace('{', "%7B").replace('}', "%7D");
        let items = get_paged(&format!("{API}/2.0/workspaces/{ws}/pullrequests/{enc}?state=OPEN&pagelen=50")).await?;
        Ok(split_inbox(&items, &uuid))
    }
    .await;
    match res {
        Ok((a, r)) => {
            out.authored = a;
            out.review_requested = r;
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
}
