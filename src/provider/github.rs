//! GitHub provider: everything goes through the `gh` CLI.

use super::{run, s, u, Fetched, HeadCheck};
use crate::diff::parse_unified;
use crate::model::*;
use crate::url::PrRef;
use anyhow::{anyhow, Context, Result};
use serde_json::Value;

const VIEW_FIELDS: &str = "number,title,body,author,state,isDraft,baseRefName,headRefName,labels,reviewRequests,reviews,assignees,additions,deletions,changedFiles,createdAt,updatedAt,url,commits,files,comments,headRefOid";

fn parts(r: &PrRef) -> (String, String, String) {
    match r {
        PrRef::GitHub { owner, repo, number } => (owner.clone(), repo.clone(), number.to_string()),
        _ => unreachable!("github provider called with non-github ref"),
    }
}

fn parse_json(text: &str, what: &str) -> Result<Value> {
    serde_json::from_str(text).with_context(|| format!("invalid JSON from gh ({what})"))
}

/// `gh api --paginate --slurp` yields an array of pages; flatten to one array.
fn flatten_pages(v: Value) -> Vec<Value> {
    match v {
        Value::Array(pages) => pages
            .into_iter()
            .flat_map(|p| match p {
                Value::Array(items) => items,
                other => vec![other],
            })
            .collect(),
        other => vec![other],
    }
}

fn api_list(path: &str) -> impl std::future::Future<Output = Result<Vec<Value>>> {
    let path = path.to_string();
    api_list_impl(path)
}

async fn api_list_impl(path: String) -> Result<Vec<Value>> {
    let path = path.as_str();
    let out = run("gh", &["api", path, "--paginate", "--slurp"], None).await?;
    Ok(flatten_pages(parse_json(&out, path)?))
}

pub fn map_pr_view(v: &Value, r: &PrRef) -> Pr {
    let names = |key: &str, field: &str| -> Vec<String> {
        v[key]
            .as_array()
            .map(|a| a.iter().filter_map(|x| x[field].as_str().map(String::from)).collect())
            .unwrap_or_default()
    };
    let mut reviewers: Vec<String> = Vec::new();
    if let Some(a) = v["reviewRequests"].as_array() {
        for x in a {
            let n = x["login"].as_str().or_else(|| x["slug"].as_str()).or_else(|| x["name"].as_str());
            if let Some(n) = n {
                reviewers.push(n.to_string());
            }
        }
    }
    if let Some(a) = v["reviews"].as_array() {
        for x in a {
            if let Some(n) = x["author"]["login"].as_str() {
                reviewers.push(n.to_string());
            }
        }
    }
    let mut seen = std::collections::HashSet::new();
    reviewers.retain(|x| seen.insert(x.clone()));

    let comments = v["comments"]
        .as_array()
        .map(|a| {
            a.iter()
                .map(|c| Comment {
                    author: s(c, &["author", "login"]),
                    body: s(c, &["body"]),
                    path: None,
                    line: None,
                    created_at: s(c, &["createdAt"]),
                })
                .collect()
        })
        .unwrap_or_default();

    let commits_list: Vec<Commit> = v["commits"]
        .as_array()
        .map(|a| {
            a.iter()
                .map(|c| {
                    let head = s(c, &["messageHeadline"]);
                    let body = s(c, &["messageBody"]);
                    let msg = if body.trim().is_empty() { head } else { format!("{head}\n\n{}", body.trim()) };
                    let author = c["authors"][0]["login"]
                        .as_str()
                        .or_else(|| c["authors"][0]["name"].as_str())
                        .unwrap_or("")
                        .to_string();
                    Commit::new(&s(c, &["oid"]), &msg, &author, &s(c, &["committedDate"]))
                })
                .collect()
        })
        .unwrap_or_default();

    Pr {
        provider: "github".into(),
        url: v["url"].as_str().map(String::from).unwrap_or_else(|| r.canonical_url()),
        number: u(v, "number"),
        title: s(v, &["title"]),
        body: s(v, &["body"]),
        author: s(v, &["author", "login"]),
        state: s(v, &["state"]),
        draft: v["isDraft"].as_bool().unwrap_or(false),
        base: s(v, &["baseRefName"]),
        head: s(v, &["headRefName"]),
        labels: names("labels", "name"),
        reviewers,
        assignees: names("assignees", "login"),
        created_at: s(v, &["createdAt"]),
        updated_at: s(v, &["updatedAt"]),
        additions: u(v, "additions"),
        deletions: u(v, "deletions"),
        commits: commits_list.len() as u64,
        commits_list,
        comments,
    }
}

pub fn map_api_commit(c: &Value) -> Commit {
    let author = c["author"]["login"]
        .as_str()
        .or_else(|| c["commit"]["author"]["name"].as_str())
        .unwrap_or("")
        .to_string();
    Commit::new(
        &s(c, &["sha"]),
        &s(c, &["commit", "message"]),
        &author,
        &s(c, &["commit", "author", "date"]),
    )
}

fn map_review_comment(c: &Value) -> Comment {
    Comment {
        author: s(c, &["user", "login"]),
        body: s(c, &["body"]),
        path: c["path"].as_str().map(String::from),
        line: c["line"].as_u64().or_else(|| c["original_line"].as_u64()).map(|n| n as u32),
        created_at: s(c, &["created_at"]),
    }
}

/// Build unified-diff text out of GitHub's `files[]` objects (each with a `patch`).
/// A synthesized `diff --git` header is added so [`parse_unified`] can parse it.
pub fn diff_text_from_api_files(files: &[Value]) -> String {
    let mut out = String::new();
    for f in files {
        let name = s(f, &["filename"]);
        let status = s(f, &["status"]);
        let prev = f["previous_filename"].as_str().unwrap_or(&name).to_string();
        out.push_str(&format!("diff --git a/{prev} b/{name}\n"));
        match status.as_str() {
            "added" => out.push_str("new file mode 100644\n"),
            "removed" => out.push_str("deleted file mode 100644\n"),
            "renamed" => out.push_str(&format!("rename from {prev}\nrename to {name}\n")),
            _ => {}
        }
        if let Some(patch) = f["patch"].as_str() {
            let old = if status == "added" { "/dev/null".to_string() } else { format!("a/{prev}") };
            let new = if status == "removed" { "/dev/null".to_string() } else { format!("b/{name}") };
            out.push_str(&format!("--- {old}\n+++ {new}\n{patch}\n"));
        }
    }
    out
}

/// Parse API files into FileDiffs; files without a patch but with changes are marked truncated.
pub fn files_from_api(files: &[Value]) -> Vec<FileDiff> {
    let mut parsed = parse_unified(&diff_text_from_api_files(files));
    for pf in parsed.iter_mut() {
        if let Some(f) = files.iter().find(|f| f["filename"].as_str() == Some(pf.path.as_str())) {
            let changes = f["changes"].as_u64().unwrap_or(0);
            if f["patch"].is_null() && changes > 0 {
                pf.truncated = true;
                pf.additions = u(f, "additions") as u32;
                pf.deletions = u(f, "deletions") as u32;
            }
        }
    }
    parsed
}

pub async fn fetch(r: &PrRef) -> Result<Fetched> {
    let (owner, repo, n) = parts(r);
    let slug = format!("{owner}/{repo}");
    let commits_path = format!("repos/{owner}/{repo}/pulls/{n}/commits");
    let comments_path = format!("repos/{owner}/{repo}/pulls/{n}/comments");
    let (view, diff, commits, rc) = tokio::join!(
        run("gh", &["pr", "view", &n, "-R", &slug, "--json", VIEW_FIELDS], None),
        run("gh", &["pr", "diff", &n, "-R", &slug, "--color=never"], None),
        api_list(&commits_path),
        api_list(&comments_path),
    );

    let view = view.map_err(|e| anyhow!("{e}\n(is `gh` installed and authenticated? try `gh auth status`)"))?;
    let mut pr = map_pr_view(&parse_json(&view, "pr view")?, r);

    if let Ok(list) = commits {
        let cl: Vec<Commit> = list.iter().map(map_api_commit).collect();
        if !cl.is_empty() {
            pr.commits = cl.len() as u64;
            pr.commits_list = cl;
        }
    }
    if let Ok(list) = rc {
        pr.comments.extend(list.iter().map(map_review_comment));
    }
    pr.comments.sort_by(|a, b| a.created_at.cmp(&b.created_at));

    let files = match diff {
        Ok(text) => parse_unified(&text),
        Err(first) => {
            // Typically "diff too large": fall back to per-file patches.
            let list = api_list(&format!("repos/{owner}/{repo}/pulls/{n}/files"))
                .await
                .map_err(|e| anyhow!("{first}\nfallback via API also failed: {e}"))?;
            files_from_api(&list)
        }
    };
    Ok(Fetched { pr, files })
}

pub async fn fetch_commit(r: &PrRef, sha: &str) -> Result<CommitDetail> {
    let (owner, repo, _) = parts(r);
    let out = run("gh", &["api", &format!("repos/{owner}/{repo}/commits/{sha}")], None).await?;
    let v = parse_json(&out, "commit")?;
    let c = map_api_commit(&v);
    let files = v["files"].as_array().cloned().unwrap_or_default();
    Ok(CommitDetail { sha: c.sha, message: c.message, author: c.author, date: c.date, files: files_from_api(&files) })
}

pub async fn check_head(r: &PrRef, known_head: &str) -> Result<HeadCheck> {
    let (owner, repo, n) = parts(r);
    let slug = format!("{owner}/{repo}");
    let out = run("gh", &["pr", "view", &n, "-R", &slug, "--json", "headRefOid"], None).await?;
    let head = s(&parse_json(&out, "head")?, &["headRefOid"]);
    if head.is_empty() || head == known_head {
        return Ok(HeadCheck { head_sha: head, commits: Vec::new() });
    }
    let list = api_list(&format!("repos/{owner}/{repo}/pulls/{n}/commits")).await?;
    Ok(HeadCheck { head_sha: head, commits: list.iter().map(map_api_commit).collect() })
}

pub fn map_search(v: &Value) -> Vec<InboxPr> {
    v.as_array()
        .map(|a| {
            a.iter()
                .map(|p| InboxPr {
                    provider: "github".into(),
                    url: s(p, &["url"]),
                    repo: s(p, &["repository", "nameWithOwner"]),
                    number: u(p, "number"),
                    title: s(p, &["title"]),
                    author: s(p, &["author", "login"]),
                    draft: p["isDraft"].as_bool().unwrap_or(false),
                    updated_at: s(p, &["updatedAt"]),
                    additions: None,
                    deletions: None,
                })
                .collect()
        })
        .unwrap_or_default()
}

pub async fn inbox() -> Inbox {
    const FIELDS: &str = "number,title,author,isDraft,updatedAt,url,repository";
    let q = |flag: &'static str| async move {
        let out = run(
            "gh",
            &["search", "prs", flag, "--state=open", "--limit", "50", "--json", FIELDS],
            None,
        )
        .await?;
        Ok::<_, anyhow::Error>(map_search(&parse_json(&out, "search")?))
    };
    let (a, b) = tokio::join!(q("--author=@me"), q("--review-requested=@me"));
    let mut inbox = Inbox::default();
    match a {
        Ok(v) => inbox.authored = v,
        Err(e) => inbox.errors.push(format!("GitHub (authored): {e}")),
    }
    match b {
        Ok(v) => inbox.review_requested = v,
        Err(e) => inbox.errors.push(format!("GitHub (review requested): {e}")),
    }
    inbox
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn rf() -> PrRef {
        PrRef::GitHub { owner: "o".into(), repo: "r".into(), number: 5 }
    }

    #[test]
    fn maps_pr_view() {
        let v = json!({
            "number": 5, "title": "T", "body": "B", "author": {"login": "ian"}, "state": "OPEN",
            "isDraft": true, "baseRefName": "main", "headRefName": "feat",
            "labels": [{"name": "bug"}], "reviewRequests": [{"login": "bob"}, {"slug": "team-x"}],
            "reviews": [{"author": {"login": "bob"}}, {"author": {"login": "carol"}}],
            "assignees": [{"login": "ian"}], "additions": 3, "deletions": 1,
            "createdAt": "c", "updatedAt": "u", "url": "https://github.com/o/r/pull/5",
            "commits": [{"oid": "abcdef123456", "messageHeadline": "h", "messageBody": "b\n", "authors": [{"login": "ian"}], "committedDate": "d"}],
            "comments": [{"author": {"login": "x"}, "body": "hi", "createdAt": "t"}]
        });
        let pr = map_pr_view(&v, &rf());
        assert_eq!(pr.author, "ian");
        assert!(pr.draft);
        assert_eq!(pr.reviewers, vec!["bob", "team-x", "carol"]);
        assert_eq!(pr.commits, 1);
        assert_eq!(pr.commits_list[0].short_sha, "abcdef1");
        assert_eq!(pr.commits_list[0].message, "h\n\nb");
        assert_eq!(pr.comments[0].author, "x");
    }

    #[test]
    fn api_files_to_diff() {
        let files = vec![
            json!({"filename": "a.txt", "status": "added", "additions": 1, "deletions": 0, "changes": 1, "patch": "@@ -0,0 +1 @@\n+hi"}),
            json!({"filename": "new.rs", "previous_filename": "old.rs", "status": "renamed", "changes": 0}),
            json!({"filename": "big.json", "status": "modified", "additions": 900, "deletions": 5, "changes": 905}),
        ];
        let parsed = files_from_api(&files);
        assert_eq!(parsed.len(), 3);
        assert_eq!(parsed[0].status, FileStatus::Added);
        assert_eq!(parsed[0].additions, 1);
        assert_eq!(parsed[1].status, FileStatus::Renamed);
        assert_eq!(parsed[1].old_path.as_deref(), Some("old.rs"));
        assert!(parsed[2].truncated);
        assert_eq!(parsed[2].additions, 900);
    }

    #[test]
    fn flattens_slurped_pages() {
        let v = json!([[{"a": 1}, {"a": 2}], [{"a": 3}]]);
        assert_eq!(flatten_pages(v).len(), 3);
    }

    #[test]
    fn maps_search() {
        let v = json!([{"number": 1, "title": "t", "author": {"login": "a"}, "isDraft": false,
            "updatedAt": "u", "url": "https://github.com/o/r/pull/1", "repository": {"nameWithOwner": "o/r"}}]);
        let m = map_search(&v);
        assert_eq!(m[0].repo, "o/r");
        assert_eq!(m[0].number, 1);
    }
}
