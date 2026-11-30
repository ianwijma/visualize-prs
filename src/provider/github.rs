//! GitHub provider: everything goes through the `gh` CLI.

use super::{args, run, run_timeout, s, u, Fetched, HeadCheck, DIFF_TIMEOUT};
use crate::diff::parse_unified;
use crate::model::*;
use crate::url::PrRef;
use anyhow::{anyhow, bail, Context, Result};
use serde_json::Value;

const VIEW_FIELDS: &str = "number,title,body,author,state,isDraft,baseRefName,headRefName,labels,reviewRequests,reviews,assignees,additions,deletions,changedFiles,createdAt,updatedAt,url,commits,files,comments,headRefOid,baseRefOid,headRepository,headRepositoryOwner,statusCheckRollup";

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

async fn api_list(path: String) -> Result<Vec<Value>> {
    let out = run("gh", args!["api", path, "--paginate", "--slurp"], None).await?;
    Ok(flatten_pages(parse_json(&out, &path)?))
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
        head_sha: s(v, &["headRefOid"]),
        base_sha: s(v, &["baseRefOid"]),
        head_repo: head_repo(v),
        threads: Vec::new(),
    }
}

/// Map `statusCheckRollup` (check runs and legacy status contexts) into [`Ci`]; `None` when the field is absent.
pub fn map_ci(v: &Value) -> Option<Ci> {
    let items = v["statusCheckRollup"].as_array()?;
    let checks: Vec<CiCheck> = items
        .iter()
        .filter_map(|c| {
            let (name, state, url) = if c["__typename"].as_str() == Some("StatusContext") || c["context"].is_string() {
                let state = match c["state"].as_str().unwrap_or("") {
                    "SUCCESS" => "passing",
                    "FAILURE" | "ERROR" => "failing",
                    _ => "running", // PENDING, EXPECTED
                };
                (s(c, &["context"]), state, c["targetUrl"].as_str().filter(|u| !u.is_empty()).map(String::from))
            } else {
                let wf = s(c, &["workflowName"]);
                let n = s(c, &["name"]);
                let name = if wf.is_empty() || wf == n { n } else { format!("{wf} / {n}") };
                let state = if c["status"].as_str() != Some("COMPLETED") {
                    "running"
                } else {
                    match c["conclusion"].as_str().unwrap_or("") {
                        "SUCCESS" => "passing",
                        "NEUTRAL" | "SKIPPED" => "skipped",
                        _ => "failing", // FAILURE, TIMED_OUT, CANCELLED, ACTION_REQUIRED, STARTUP_FAILURE, STALE
                    }
                };
                (name, state, c["detailsUrl"].as_str().filter(|u| !u.is_empty()).map(String::from))
            };
            (!name.is_empty()).then(|| CiCheck { name, state: state.into(), url: url.filter(|u| u.starts_with("https://") || u.starts_with("http://")) })
        })
        .collect();
    Some(super::build_ci(checks, &crate::app::now_iso()))
}

/// `owner/repo` of the head repository (a fork, or the PR's own repository); empty when unknown (deleted fork).
pub fn head_repo(v: &Value) -> String {
    let (o, n) = (s(v, &["headRepositoryOwner", "login"]), s(v, &["headRepository", "name"]));
    if o.is_empty() || n.is_empty() {
        String::new()
    } else {
        format!("{o}/{n}")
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

/// Add the "is gh installed/authenticated" hint only when the failure looks like a setup problem
/// (spawn failure or auth error), not for a plain "PR not found".
pub fn with_gh_hint(msg: &str) -> String {
    let l = msg.to_ascii_lowercase();
    let setup = l.contains("was not found in path")
        || l.contains("failed to run")
        || l.contains("gh auth login")
        || l.contains("authentication")
        || l.contains("not logged in")
        || l.contains("bad credentials")
        || l.contains("http 401")
        || l.contains("gh_token");
    if setup {
        format!("{msg}\n(is `gh` installed and authenticated? try `gh auth status`)")
    } else {
        msg.to_string()
    }
}

const THREADS_QUERY: &str = "query($owner:String!,$repo:String!,$n:Int!,$cursor:String){repository(owner:$owner,name:$repo){pullRequest(number:$n){reviewThreads(first:100,after:$cursor){pageInfo{hasNextPage endCursor}nodes{isResolved isOutdated path line startLine originalLine originalStartLine diffSide startDiffSide comments(first:50){nodes{author{login} body createdAt}}}}}}}";

/// Map GraphQL `reviewThreads.nodes` into [`Thread`]s.
pub fn map_threads(nodes: &[Value]) -> Vec<Thread> {
    nodes
        .iter()
        .filter_map(|t| {
            let comments: Vec<ThreadComment> = t["comments"]["nodes"]
                .as_array()?
                .iter()
                .map(|c| ThreadComment {
                    author: s(c, &["author", "login"]),
                    body: s(c, &["body"]),
                    created_at: s(c, &["createdAt"]),
                })
                .collect();
            if comments.is_empty() {
                return None;
            }
            Some(Thread {
                path: s(t, &["path"]),
                // `line` is null on outdated threads whose line is gone: do not fall back to originalLine.
                line: t["line"].as_u64().map(|n| n as u32),
                start_line: if t["line"].is_null() { None } else { t["startLine"].as_u64().map(|n| n as u32) },
                side: if t["diffSide"].as_str() == Some("LEFT") { "LEFT".into() } else { "RIGHT".into() },
                original_line: t["originalLine"].as_u64().map(|n| n as u32),
                resolved: t["isResolved"].as_bool().unwrap_or(false),
                outdated: t["isOutdated"].as_bool().unwrap_or(false),
                comments,
            })
        })
        .collect()
}

async fn fetch_threads(owner: &str, repo: &str, n: &str) -> Result<Vec<Thread>> {
    let mut out = Vec::new();
    let mut cursor: Option<String> = None;
    for _ in 0..20 {
        let q = format!("query={THREADS_QUERY}");
        let (o, rp, nn) = (format!("owner={owner}"), format!("repo={repo}"), format!("n={n}"));
        let mut args: Vec<&str> = vec!["api", "graphql", "-f", &q, "-f", &o, "-f", &rp, "-F", &nn];
        let c;
        if let Some(cur) = &cursor {
            c = format!("cursor={cur}");
            args.extend(["-f", &c]);
        }
        let text = run("gh", args.iter().map(|a| a.to_string()).collect(), None).await?;
        let v = parse_json(&text, "graphql reviewThreads")?;
        let rt = &v["data"]["repository"]["pullRequest"]["reviewThreads"];
        if let Some(nodes) = rt["nodes"].as_array() {
            out.extend(map_threads(nodes));
        }
        if rt["pageInfo"]["hasNextPage"].as_bool().unwrap_or(false) {
            cursor = rt["pageInfo"]["endCursor"].as_str().map(String::from);
            if cursor.is_none() {
                break;
            }
        } else {
            break;
        }
    }
    Ok(out)
}

/// The authenticated user's latest submitted review: (commit_id, submitted_at).
pub fn latest_review_of(reviews: &[Value], me: &str) -> Option<(String, String)> {
    reviews
        .iter()
        .filter(|r| r["user"]["login"].as_str().map(|l| l.eq_ignore_ascii_case(me)).unwrap_or(false))
        .filter(|r| r["state"].as_str() != Some("PENDING") && r["submitted_at"].is_string())
        .max_by(|a, b| s(a, &["submitted_at"]).cmp(&s(b, &["submitted_at"])))
        .map(|r| (s(r, &["commit_id"]), s(r, &["submitted_at"])))
        .filter(|(c, _)| !c.is_empty())
}

/// Map a `compare` response onto the PR's files: commits since the review and files still in the PR.
pub fn map_since_review(
    commit: &str,
    reviewed_at: &str,
    compare: &Value,
    pr_paths: &std::collections::HashSet<String>,
) -> SinceReview {
    let commits = compare["commits"]
        .as_array()
        .map(|a| a.iter().map(|c| s(c, &["sha"]).chars().take(7).collect::<String>()).collect())
        .unwrap_or_default();
    let files = compare["files"]
        .as_array()
        .map(|a| a.iter().map(|f| s(f, &["filename"])).filter(|p| pr_paths.contains(p)).collect())
        .unwrap_or_default();
    SinceReview { commit: commit.to_string(), reviewed_at: reviewed_at.to_string(), commits, files }
}

pub async fn since_review(r: &PrRef, head: &str, pr_paths: &std::collections::HashSet<String>) -> Result<Option<SinceReview>> {
    let (owner, repo, n) = parts(r);
    let me = run("gh", args!["api", "user", "--jq", ".login"], None).await?;
    let me = me.trim();
    let reviews = api_list(format!("repos/{owner}/{repo}/pulls/{n}/reviews")).await?;
    let Some((commit, at)) = latest_review_of(&reviews, me) else { return Ok(None) };
    if head.is_empty() || commit == head {
        return Ok(None);
    }
    let out = run("gh", args!["api", &format!("repos/{owner}/{repo}/compare/{commit}...{head}")], None).await?;
    Ok(Some(map_since_review(&commit, &at, &parse_json(&out, "compare")?, pr_paths)))
}

pub async fn fetch(r: &PrRef) -> Result<Fetched> {
    let (owner, repo, n) = parts(r);
    let slug = format!("{owner}/{repo}");
    let commits_path = format!("repos/{owner}/{repo}/pulls/{n}/commits");
    let comments_path = format!("repos/{owner}/{repo}/pulls/{n}/comments");
    let (view, diff, commits, rc, threads) = tokio::join!(
        run("gh", args!["pr", "view", &n, "-R", &slug, "--json", VIEW_FIELDS], None),
        run_timeout("gh", args!["pr", "diff", &n, "-R", &slug, "--color=never"], None, DIFF_TIMEOUT),
        api_list(commits_path.clone()),
        api_list(comments_path.clone()),
        fetch_threads(&owner, &repo, &n),
    );

    let view = view.map_err(|e| anyhow!("{}", with_gh_hint(&format!("{e}"))))?;
    let view_json = parse_json(&view, "pr view")?;
    let ci = map_ci(&view_json);
    let mut pr = map_pr_view(&view_json, r);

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
    match threads {
        Ok(t) => pr.threads = t,
        Err(e) => eprintln!("vpr: could not load review threads: {e:#}"),
    }

    let files = match diff {
        Ok(text) => parse_unified(&text),
        Err(first) => {
            // Typically "diff too large": fall back to per-file patches.
            let list = api_list(format!("repos/{owner}/{repo}/pulls/{n}/files"))
                .await
                .map_err(|e| anyhow!("{first}\nfallback via API also failed: {e}"))?;
            files_from_api(&list)
        }
    };
    Ok(Fetched { pr, files, warnings: Vec::new(), ci })
}

pub async fn fetch_commit(r: &PrRef, sha: &str) -> Result<CommitDetail> {
    let (owner, repo, _) = parts(r);
    let out = run("gh", args!["api", &format!("repos/{owner}/{repo}/commits/{sha}")], None).await?;
    let v = parse_json(&out, "commit")?;
    let c = map_api_commit(&v);
    let files = v["files"].as_array().cloned().unwrap_or_default();
    Ok(CommitDetail { sha: c.sha, message: c.message, author: c.author, date: c.date, files: files_from_api(&files) })
}

pub async fn check_head(r: &PrRef, known_head: &str) -> Result<HeadCheck> {
    let (owner, repo, n) = parts(r);
    let slug = format!("{owner}/{repo}");
    let out = run("gh", args!["pr", "view", &n, "-R", &slug, "--json", "headRefOid,statusCheckRollup"], None).await?;
    let v = parse_json(&out, "head")?;
    let head = s(&v, &["headRefOid"]);
    let ci = map_ci(&v);
    if head.is_empty() || head == known_head {
        return Ok(HeadCheck { head_sha: head, commits: Vec::new(), ci });
    }
    let list = api_list(format!("repos/{owner}/{repo}/pulls/{n}/commits")).await?;
    Ok(HeadCheck { head_sha: head, commits: list.iter().map(map_api_commit).collect(), ci })
}

const EXTRAS_QUERY: &str = "query($owner:String!,$repo:String!,$n:Int!,$base:String!,$head:String!){repository(owner:$owner,name:$repo){defaultBranchRef{name} \
pullRequest(number:$n){closingIssuesReferences(first:10){nodes{number title url state repository{nameWithOwner}}}} \
parents: pullRequests(headRefName:$base,first:5,orderBy:{field:UPDATED_AT,direction:DESC}){nodes{number title url state}} \
children: pullRequests(baseRefName:$head,states:[OPEN],first:20,orderBy:{field:CREATED_AT,direction:ASC}){nodes{number title url state}}}}";

fn stack_pr(n: &Value) -> Option<StackPr> {
    Some(StackPr { number: n["number"].as_u64()?, title: s(n, &["title"]), url: s(n, &["url"]), state: s(n, &["state"]).to_ascii_uppercase() })
}

/// Map the `EXTRAS_QUERY` answer: linked issues, and the stack neighbours (the parent only when the base is not the default branch).
pub fn map_extras(v: &Value, base: &str, head: &str) -> super::Extras {
    let repo = &v["data"]["repository"];
    let default = s(repo, &["defaultBranchRef", "name"]);
    let linked_issues = repo["pullRequest"]["closingIssuesReferences"]["nodes"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|i| {
                    Some(IssueRef {
                        repo: s(i, &["repository", "nameWithOwner"]),
                        number: i["number"].as_u64()?,
                        title: s(i, &["title"]),
                        url: s(i, &["url"]),
                        state: s(i, &["state"]).to_ascii_uppercase(),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    let nodes = |k: &str| -> Vec<StackPr> { repo[k]["nodes"].as_array().map(|a| a.iter().filter_map(stack_pr).collect()).unwrap_or_default() };
    let parent = if !default.is_empty() && base != default {
        let mut p = nodes("parents");
        // an open parent wins; else the most recently updated one
        let i = p.iter().position(|x| x.state == "OPEN").unwrap_or(0);
        (!p.is_empty()).then(|| p.swap_remove(i))
    } else {
        None
    };
    let children = if head.is_empty() { Vec::new() } else { nodes("children") };
    let stack = (!default.is_empty()).then_some(Stack { parent, children });
    super::Extras { ci: None, stack, linked_issues }
}

pub async fn extras(r: &PrRef, pr: &Pr) -> super::Extras {
    let (owner, repo, n) = parts(r);
    let q = format!("query={EXTRAS_QUERY}");
    let (o, rp, nn, b, h) = (format!("owner={owner}"), format!("repo={repo}"), format!("n={n}"), format!("base={}", pr.base), format!("head={}", pr.head));
    let out = run("gh", args!["api", "graphql", "-f", &q, "-f", &o, "-f", &rp, "-F", &nn, "-f", &b, "-f", &h], None).await;
    match out.and_then(|t| parse_json(&t, "graphql extras")) {
        Ok(v) => map_extras(&v, &pr.base, &pr.head),
        Err(e) => {
            eprintln!("vpr: stack and linked issues unavailable: {e:#}");
            super::Extras::default()
        }
    }
}

/// Title and body of an issue (`repo` is `owner/repo`; the number is passed to gh as an integer argument).
pub async fn fetch_issue(i: &IssueRef) -> Result<crate::ai::IssueDoc> {
    let segs: Vec<&str> = i.repo.split('/').collect();
    if segs.len() != 2 || !segs.iter().all(|x| crate::url::valid_segment(x)) {
        anyhow::bail!("unexpected issue repository {:?}", i.repo);
    }
    let out = run("gh", args!["issue", "view", i.number.to_string(), "-R", &i.repo, "--json", "number,title,body,url"], None).await?;
    let v = parse_json(&out, "issue")?;
    Ok(crate::ai::IssueDoc { repo: i.repo.clone(), number: i.number, title: s(&v, &["title"]), url: s(&v, &["url"]), body: s(&v, &["body"]) })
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
                    additions: p["additions"].as_u64(),
                    deletions: p["deletions"].as_u64(),
                    changed_files: p["changedFiles"].as_u64(),
                })
                .collect()
        })
        .unwrap_or_default()
}

/// One GraphQL search per list; unlike `gh search prs` it returns the size of each PR.
fn inbox_query(search: &str) -> String {
    format!(
        "query {{ search(query: \"{search} sort:updated-desc\", type: ISSUE, first: 50) {{ nodes {{ ... on PullRequest {{ \
         number title url isDraft updatedAt additions deletions changedFiles author {{ login }} repository {{ nameWithOwner }} }} }} }} }}"
    )
}

pub async fn inbox() -> Inbox {
    let q = |search: &'static str| async move {
        let query = inbox_query(search);
        let out = run("gh", args!["api", "graphql", "-f", &format!("query={query}")], None).await?;
        let v = parse_json(&out, "search")?;
        Ok::<_, anyhow::Error>(map_search(&v["data"]["search"]["nodes"]))
    };
    let (a, b) = tokio::join!(q("is:pr is:open author:@me"), q("is:pr is:open review-requested:@me"));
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
            "updatedAt": "u", "url": "https://github.com/o/r/pull/1", "repository": {"nameWithOwner": "o/r"},
            "additions": 5, "deletions": 2, "changedFiles": 3}, {"number": 2}]);
        let m = map_search(&v);
        assert_eq!(m[0].repo, "o/r");
        assert_eq!(m[0].number, 1);
        assert_eq!((m[0].additions, m[0].deletions, m[0].changed_files), (Some(5), Some(2), Some(3)));
        assert_eq!(m[1].changed_files, None);
        assert!(inbox_query("is:pr author:@me").contains("changedFiles"));
    }
}

#[cfg(test)]
mod accel_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn maps_status_check_rollup() {
        let v = json!({"statusCheckRollup": [
            {"__typename": "CheckRun", "name": "build", "workflowName": "CI", "status": "COMPLETED", "conclusion": "SUCCESS", "detailsUrl": "https://github.com/o/r/actions/runs/1"},
            {"__typename": "CheckRun", "name": "lint", "workflowName": "lint", "status": "COMPLETED", "conclusion": "FAILURE", "detailsUrl": "https://ci.example/lint"},
            {"__typename": "CheckRun", "name": "e2e", "workflowName": "", "status": "IN_PROGRESS", "conclusion": "", "detailsUrl": ""},
            {"__typename": "CheckRun", "name": "docs", "status": "COMPLETED", "conclusion": "SKIPPED", "detailsUrl": "javascript:alert(1)"},
            {"__typename": "StatusContext", "context": "deploy/preview", "state": "PENDING", "targetUrl": "https://preview.example"},
            {"__typename": "StatusContext", "context": "legacy", "state": "SUCCESS", "targetUrl": null}
        ]});
        let ci = map_ci(&v).unwrap();
        assert_eq!(ci.state, "failing", "a failing check beats running ones");
        assert_eq!((ci.counts.passing, ci.counts.failing, ci.counts.running, ci.counts.skipped, ci.counts.total), (2, 1, 2, 1, 6));
        let names: Vec<(&str, &str)> = ci.checks.iter().map(|c| (c.name.as_str(), c.state.as_str())).collect();
        assert_eq!(names[0], ("lint", "failing"), "failing first");
        assert!(names.contains(&("CI / build", "passing")) && names.contains(&("deploy/preview", "running")) && names.contains(&("e2e", "running")));
        assert_eq!(ci.checks.iter().find(|c| c.name == "docs").unwrap().url, None, "only http(s) links are exposed");
        assert_eq!(ci.checks.iter().find(|c| c.name == "CI / build").unwrap().url.as_deref(), Some("https://github.com/o/r/actions/runs/1"));
        // overall state
        let only = |c: serde_json::Value| map_ci(&json!({"statusCheckRollup": [c]})).unwrap().state;
        assert_eq!(only(json!({"__typename": "CheckRun", "name": "a", "status": "COMPLETED", "conclusion": "SUCCESS"})), "passing");
        assert_eq!(only(json!({"__typename": "CheckRun", "name": "a", "status": "QUEUED"})), "running");
        assert_eq!(only(json!({"__typename": "CheckRun", "name": "a", "status": "COMPLETED", "conclusion": "CANCELLED"})), "failing");
        assert_eq!(only(json!({"__typename": "CheckRun", "name": "a", "status": "COMPLETED", "conclusion": "NEUTRAL"})), "none");
        assert_eq!(map_ci(&json!({"statusCheckRollup": []})).unwrap().state, "none");
        assert!(map_ci(&json!({})).is_none(), "field absent: unknown, not none");
        assert!(VIEW_FIELDS.contains("statusCheckRollup"));
    }

    #[test]
    fn maps_stack_and_linked_issues() {
        let v = json!({"data": {"repository": {
            "defaultBranchRef": {"name": "main"},
            "pullRequest": {"closingIssuesReferences": {"nodes": [{"number": 7, "title": "Bug", "url": "https://github.com/o/r/issues/7", "state": "OPEN", "repository": {"nameWithOwner": "o/r"}}]}},
            "parents": {"nodes": [{"number": 3, "title": "old", "url": "u3", "state": "MERGED"}, {"number": 4, "title": "base work", "url": "u4", "state": "OPEN"}]},
            "children": {"nodes": [{"number": 9, "title": "next", "url": "u9", "state": "OPEN"}]}
        }}});
        let e = map_extras(&v, "feature/base", "feature/top");
        assert_eq!(e.linked_issues.len(), 1);
        assert_eq!((e.linked_issues[0].repo.as_str(), e.linked_issues[0].number, e.linked_issues[0].state.as_str()), ("o/r", 7, "OPEN"));
        let st = e.stack.unwrap();
        assert_eq!(st.parent.unwrap().number, 4, "the open parent wins over a merged one");
        assert_eq!(st.children.iter().map(|c| c.number).collect::<Vec<_>>(), vec![9]);
        // base is the default branch: no parent, children still listed
        let e = map_extras(&v, "main", "feature/top");
        let st = e.stack.unwrap();
        assert!(st.parent.is_none() && st.children.len() == 1);
        // nothing known about the default branch: no stack at all
        assert!(map_extras(&json!({"data": {"repository": {}}}), "x", "y").stack.is_none());
        assert!(EXTRAS_QUERY.contains("closingIssuesReferences") && EXTRAS_QUERY.contains("headRefName:$base") && EXTRAS_QUERY.contains("baseRefName:$head"));
    }

    #[test]
    fn gh_hint_only_for_setup_problems() {
        let nf = "`gh pr view` failed: GraphQL: Could not resolve to a PullRequest with the number of 99. (repository.pullRequest)";
        assert_eq!(with_gh_hint(nf), nf);
        assert!(with_gh_hint("`gh` was not found in PATH; please install it").contains("gh auth status"));
        assert!(with_gh_hint("`gh pr view` failed: To get started with GitHub CLI, please run:  gh auth login").contains("gh auth status"));
    }

    #[test]
    fn maps_threads() {
        let nodes = vec![
            json!({"isResolved": true, "isOutdated": false, "path": "a.rs", "line": 12, "startLine": 9, "diffSide": "LEFT", "originalLine": 10,
                   "comments": {"nodes": [{"author": {"login": "ann"}, "body": "hm", "createdAt": "t1"},
                                          {"author": null, "body": "ok", "createdAt": "t2"}]}}),
            json!({"isResolved": false, "isOutdated": true, "path": "b.rs", "line": null, "startLine": null, "diffSide": "RIGHT", "originalLine": 7,
                   "comments": {"nodes": [{"author": {"login": "bob"}, "body": "x", "createdAt": "t3"}]}}),
            json!({"path": "c.rs", "comments": {"nodes": []}}),
        ];
        let t = map_threads(&nodes);
        assert_eq!(t.len(), 2);
        assert_eq!((t[0].path.as_str(), t[0].line, t[0].resolved, t[0].outdated), ("a.rs", Some(12), true, false));
        assert_eq!(t[0].comments[1].author, "");
        assert_eq!((t[0].start_line, t[0].side.as_str(), t[0].original_line), (Some(9), "LEFT", Some(10)));
        // outdated thread whose line is gone: line stays null, original_line keeps the old one
        assert_eq!((t[1].line, t[1].start_line, t[1].original_line, t[1].outdated), (None, None, Some(7), true));
        assert_eq!(t[1].side, "RIGHT");
    }

    #[test]
    fn since_review_mapping() {
        let reviews = vec![
            json!({"user": {"login": "Me"}, "state": "COMMENTED", "submitted_at": "2026-01-01T00:00:00Z", "commit_id": "old1"}),
            json!({"user": {"login": "me"}, "state": "APPROVED", "submitted_at": "2026-01-03T00:00:00Z", "commit_id": "abc1234567"}),
            json!({"user": {"login": "me"}, "state": "PENDING", "submitted_at": null, "commit_id": "pending"}),
            json!({"user": {"login": "other"}, "state": "APPROVED", "submitted_at": "2026-01-09T00:00:00Z", "commit_id": "zzz"}),
        ];
        let (c, at) = latest_review_of(&reviews, "me").unwrap();
        assert_eq!((c.as_str(), at.as_str()), ("abc1234567", "2026-01-03T00:00:00Z"));
        assert!(latest_review_of(&reviews, "nobody").is_none());

        let compare = json!({
            "commits": [{"sha": "1111111aaaa"}, {"sha": "2222222bbbb"}],
            "files": [{"filename": "a.rs"}, {"filename": "not_in_pr.rs"}, {"filename": "b.rs"}]
        });
        let paths: std::collections::HashSet<String> = ["a.rs", "b.rs", "c.rs"].iter().map(|s| s.to_string()).collect();
        let sr = map_since_review(&c, &at, &compare, &paths);
        assert_eq!(sr.commit, "abc1234567");
        assert_eq!(sr.commits, vec!["1111111", "2222222"]);
        assert_eq!(sr.files, vec!["a.rs", "b.rs"]);
    }
}

/// Raw content of `path` at commit `sha` (a single file; errors for files over 1 MB or missing ones).
pub async fn fetch_file(r: &PrRef, sha: &str, path: &str) -> Result<String> {
    let (owner, repo, _) = parts(r);
    let ep = format!("repos/{owner}/{repo}/contents/{}?ref={sha}", super::bitbucket::pct_path(path));
    super::run_capped("gh", args!["api", "-H", "Accept: application/vnd.github.raw", ep], None, std::time::Duration::from_secs(30), super::MAX_FILE_OUT).await
}

// ---------------------------------------------------------------------------------------------
// Private draft review (a PENDING review only the viewer can see) and per-file "viewed" marks.
// Hard rule: nothing here publishes. `addPullRequestReview` is never given an `event`, and
// `submitPullRequestReview` is never called. User text always travels as a GraphQL variable (`-f`).
// ---------------------------------------------------------------------------------------------

const DRAFT_READ_QUERY: &str = "query($owner:String!,$repo:String!,$n:Int!,$cursor:String){repository(owner:$owner,name:$repo){pullRequest(number:$n){id \
reviews(states:PENDING,first:1){nodes{id url body state viewerDidAuthor comments(first:100){nodes{id path line originalLine subjectType body url}}}} \
files(first:100,after:$cursor){pageInfo{hasNextPage endCursor}nodes{path viewerViewedState}}}}}";

const PENDING_QUERY: &str = "query($owner:String!,$repo:String!,$n:Int!){repository(owner:$owner,name:$repo){pullRequest(number:$n){id \
reviews(states:PENDING,first:1){nodes{id url body state viewerDidAuthor comments(first:100){nodes{id path line originalLine subjectType body url}}}}}}}";

/// Everything read about the viewer's draft in one pass.
#[derive(Debug, Default)]
pub struct DraftRead {
    pub pr_id: String,
    /// The viewer's PENDING review (id, body), if any.
    pub review: Option<(String, String)>,
    pub draft: Draft,
    /// `path -> "viewed" | "unviewed" | "dismissed"`
    pub viewed: std::collections::HashMap<String, String>,
}

/// Run `gh api graphql`: the query and every variable are separate arguments, never interpolated. `strs` are passed raw
/// (`-f`, so a leading `@` is not a file reference), `ints` typed (`-F`).
async fn gql(query: &str, strs: &[(&str, &str)], ints: &[(&str, i64)]) -> Result<Value> {
    let mut a: Vec<String> = vec!["api".into(), "graphql".into(), "-f".into(), format!("query={query}")];
    for (k, v) in strs {
        a.extend(["-f".into(), format!("{k}={v}")]);
    }
    for (k, v) in ints {
        a.extend(["-F".into(), format!("{k}={v}")]);
    }
    let out = run("gh", a, None).await?;
    let v = parse_json(&out, "graphql")?;
    if let Some(errs) = v["errors"].as_array().filter(|e| !e.is_empty()) {
        let msg: Vec<String> = errs.iter().filter_map(|e| e["message"].as_str().map(String::from)).collect();
        return Err(anyhow!("{}", msg.join("; ")));
    }
    Ok(v)
}

fn viewed_word(state: &str) -> Option<&'static str> {
    match state {
        "VIEWED" => Some("viewed"),
        "UNVIEWED" => Some("unviewed"),
        "DISMISSED" => Some("dismissed"),
        _ => None,
    }
}

fn map_draft_comment(c: &Value) -> Option<DraftComment> {
    let id = c["id"].as_str()?.to_string();
    let file_level = c["subjectType"].as_str() == Some("FILE");
    let line = if file_level { None } else { c["line"].as_u64().or_else(|| c["originalLine"].as_u64()).map(|n| n as u32) };
    Some(DraftComment {
        id,
        path: c["path"].as_str().map(String::from),
        line,
        side: None, // GitHub's comment object does not carry the diff side
        body: s(c, &["body"]),
        url: c["url"].as_str().filter(|u| u.starts_with("https://")).map(String::from),
    })
}

/// The viewer's PENDING review (id, body, url, comments) out of a `reviews(states:PENDING)` answer. Only a review that is
/// PENDING and authored by the viewer counts.
fn pending_of(pr: &Value) -> Option<(String, String, String, Vec<DraftComment>)> {
    let r = pr["reviews"]["nodes"].as_array()?.iter().find(|r| r["state"].as_str() == Some("PENDING") && r["viewerDidAuthor"].as_bool().unwrap_or(true))?;
    let comments = r["comments"]["nodes"].as_array().map(|a| a.iter().filter_map(map_draft_comment).collect()).unwrap_or_default();
    Some((r["id"].as_str()?.to_string(), s(r, &["body"]), s(r, &["url"]), comments))
}

/// Map one page of [`DRAFT_READ_QUERY`] (pure; the first page carries the review).
pub fn map_draft_read(v: &Value) -> DraftRead {
    let pr = &v["data"]["repository"]["pullRequest"];
    let mut out = DraftRead { pr_id: s(pr, &["id"]), ..Default::default() };
    out.draft.available = !out.pr_id.is_empty();
    out.draft.viewed_sync = "available".into();
    if let Some((id, body, url, comments)) = pending_of(pr) {
        out.draft.review_url = Some(url).filter(|u| u.starts_with("https://"));
        out.draft.body = Some(body.clone()).filter(|b| !b.is_empty());
        out.draft.comments = comments;
        out.review = Some((id, body));
    }
    if let Some(files) = pr["files"]["nodes"].as_array() {
        for f in files {
            if let (Some(p), Some(w)) = (f["path"].as_str(), viewed_word(f["viewerViewedState"].as_str().unwrap_or(""))) {
                out.viewed.insert(p.to_string(), w.to_string());
            }
        }
    }
    out
}

/// Read the draft and the viewed marks (read-only). Errors become `available: false` with the reason.
pub async fn draft_read(r: &PrRef) -> DraftRead {
    let (owner, repo, n) = parts(r);
    let n: i64 = n.parse().unwrap_or(0);
    let mut out: Option<DraftRead> = None;
    let mut cursor: Option<String> = None;
    for _ in 0..30 {
        let mut strs: Vec<(&str, &str)> = vec![("owner", &owner), ("repo", &repo)];
        if let Some(c) = &cursor {
            strs.push(("cursor", c));
        }
        let v = match gql(DRAFT_READ_QUERY, &strs, &[("n", n)]).await {
            Ok(v) => v,
            Err(e) => {
                let reason = format!("could not read the draft review: {e:#}");
                return DraftRead { draft: Draft { reason: Some(reason), ..Draft::default() }, ..Default::default() };
            }
        };
        let page = map_draft_read(&v);
        let more = v["data"]["repository"]["pullRequest"]["files"]["pageInfo"]["hasNextPage"].as_bool().unwrap_or(false);
        cursor = v["data"]["repository"]["pullRequest"]["files"]["pageInfo"]["endCursor"].as_str().map(String::from);
        match out.as_mut() {
            None => out = Some(page),
            Some(o) => o.viewed.extend(page.viewed),
        }
        if !more || cursor.is_none() {
            break;
        }
    }
    out.unwrap_or_default()
}

async fn pending_review(r: &PrRef) -> Result<(String, Option<(String, String, String, Vec<DraftComment>)>)> {
    let (owner, repo, n) = parts(r);
    let v = gql(PENDING_QUERY, &[("owner", &owner), ("repo", &repo)], &[("n", n.parse().unwrap_or(0))]).await?;
    let pr = &v["data"]["repository"]["pullRequest"];
    let id = s(pr, &["id"]);
    if id.is_empty() {
        bail!("GitHub did not return the pull request");
    }
    Ok((id, pending_of(pr)))
}

const ADD_REVIEW: &str = "mutation($pr:ID!){addPullRequestReview(input:{pullRequestId:$pr}){pullRequestReview{id url state}}}";
const ADD_THREAD: &str = "mutation($review:ID!,$path:String!,$line:Int!,$side:DiffSide!,$body:String!){addPullRequestReviewThread(input:{pullRequestReviewId:$review,path:$path,line:$line,side:$side,body:$body}){thread{comments(first:1){nodes{id url}}}}}";
const ADD_FILE_THREAD: &str = "mutation($review:ID!,$path:String!,$body:String!){addPullRequestReviewThread(input:{pullRequestReviewId:$review,path:$path,subjectType:FILE,body:$body}){thread{comments(first:1){nodes{id url}}}}}";
const UPDATE_REVIEW: &str = "mutation($review:ID!,$body:String!){updatePullRequestReview(input:{pullRequestReviewId:$review,body:$body}){pullRequestReview{id}}}";
const UPDATE_COMMENT: &str = "mutation($id:ID!,$body:String!){updatePullRequestReviewComment(input:{pullRequestReviewCommentId:$id,body:$body}){pullRequestReviewComment{id}}}";
const DELETE_COMMENT: &str = "mutation($id:ID!){deletePullRequestReviewComment(input:{id:$id}){pullRequestReviewComment{id}}}";
const DELETE_REVIEW: &str = "mutation($id:ID!){deletePullRequestReview(input:{pullRequestReviewId:$id}){pullRequestReview{id}}}";
const MARK_VIEWED: &str = "mutation($pr:ID!,$path:String!){markFileAsViewed(input:{pullRequestId:$pr,path:$path}){clientMutationId}}";
const UNMARK_VIEWED: &str = "mutation($pr:ID!,$path:String!){unmarkFileAsViewed(input:{pullRequestId:$pr,path:$path}){clientMutationId}}";

fn side_of(n: &NoteIn) -> &'static str {
    if n.side.as_deref().is_some_and(|s| s.eq_ignore_ascii_case("LEFT")) {
        "LEFT"
    } else {
        "RIGHT"
    }
}

/// Add the notes to the viewer's draft review (created, never submitted, when there is none). A note GitHub rejects
/// (e.g. a line that is not part of the diff) fails alone; the others continue.
pub async fn draft_add(r: &PrRef, notes: &[NoteIn]) -> Result<Vec<NoteResult>> {
    let (pr_id, pending) = pending_review(r).await?;
    let (review_id, mut review_body) = match pending {
        Some((id, body, _, _)) => (id, body),
        None => {
            let v = gql(ADD_REVIEW, &[("pr", &pr_id)], &[]).await?;
            let rv = &v["data"]["addPullRequestReview"]["pullRequestReview"];
            // Safety: without an `event` the review must come back PENDING. Anything else would mean it was published.
            if rv["state"].as_str() != Some("PENDING") || rv["id"].as_str().is_none() {
                bail!("GitHub did not create a pending review (state {:?}); nothing more was sent", rv["state"].as_str());
            }
            (s(rv, &["id"]), String::new())
        }
    };
    let mut results = Vec::new();
    let mut body_notes: Vec<usize> = Vec::new();
    for (i, n) in notes.iter().enumerate() {
        let res = match (n.path.as_deref().filter(|p| !p.is_empty()), n.line) {
            (Some(p), Some(line)) => gql(ADD_THREAD, &[("review", &review_id), ("path", p), ("side", side_of(n)), ("body", &n.body)], &[("line", line as i64)]).await,
            (Some(p), None) => gql(ADD_FILE_THREAD, &[("review", &review_id), ("path", p), ("body", &n.body)], &[]).await,
            (None, _) => {
                body_notes.push(i);
                results.push(NoteResult { key: n.key.clone(), ok: true, ..Default::default() });
                continue;
            }
        };
        results.push(match res {
            Ok(v) => {
                let c = &v["data"]["addPullRequestReviewThread"]["thread"]["comments"]["nodes"][0];
                match c["id"].as_str() {
                    Some(id) => NoteResult { key: n.key.clone(), ok: true, id: Some(id.to_string()), url: c["url"].as_str().map(String::from), error: None },
                    None => NoteResult { key: n.key.clone(), ok: false, error: Some("GitHub did not accept the comment (is the line part of the diff?)".into()), ..Default::default() },
                }
            }
            Err(e) => NoteResult { key: n.key.clone(), ok: false, error: Some(format!("{e:#}")), ..Default::default() },
        });
    }
    if !body_notes.is_empty() {
        for i in &body_notes {
            if !review_body.trim().is_empty() {
                review_body.push_str("\n\n");
            }
            review_body.push_str(notes[*i].body.trim());
        }
        if let Err(e) = gql(UPDATE_REVIEW, &[("review", &review_id), ("body", &review_body)], &[]).await {
            for i in &body_notes {
                results[*i] = NoteResult { key: notes[*i].key.clone(), ok: false, error: Some(format!("could not add to the review text: {e:#}")), ..Default::default() };
            }
        }
    }
    Ok(results)
}

/// The comment must be in the viewer's own pending review: an id of a published comment is refused.
async fn require_draft_comment(r: &PrRef, id: &str) -> Result<()> {
    let (_, pending) = pending_review(r).await?;
    if pending.is_some_and(|(_, _, _, c)| c.iter().any(|c| c.id == id)) {
        Ok(())
    } else {
        bail!("that comment is not part of your draft review (it may already be deleted or published)")
    }
}

pub async fn draft_edit(r: &PrRef, id: &str, body: &str) -> Result<()> {
    require_draft_comment(r, id).await?;
    gql(UPDATE_COMMENT, &[("id", id), ("body", body)], &[]).await.map(|_| ())
}

pub async fn draft_delete_comment(r: &PrRef, id: &str) -> Result<()> {
    require_draft_comment(r, id).await?;
    gql(DELETE_COMMENT, &[("id", id)], &[]).await.map(|_| ())
}

/// Delete the viewer's PENDING review with all its comments (a submitted review is never touched).
pub async fn draft_delete(r: &PrRef) -> Result<()> {
    let (_, pending) = pending_review(r).await?;
    let Some((id, _, _, _)) = pending else { return Ok(()) };
    gql(DELETE_REVIEW, &[("id", &id)], &[]).await.map(|_| ())
}

pub async fn set_viewed(r: &PrRef, path: &str, viewed: bool) -> Result<()> {
    super::check_repo_path(path)?;
    let (pr_id, _) = pending_review(r).await?;
    gql(if viewed { MARK_VIEWED } else { UNMARK_VIEWED }, &[("pr", &pr_id), ("path", path)], &[]).await.map(|_| ())
}

#[cfg(test)]
mod draft_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn maps_pending_review_and_viewed_states() {
        let v = json!({"data": {"repository": {"pullRequest": {
            "id": "PR_1",
            "reviews": {"nodes": [{"id": "R_1", "url": "https://github.com/o/r/pull/5#pullrequestreview-1", "body": "hello", "state": "PENDING", "viewerDidAuthor": true,
                "comments": {"nodes": [
                    {"id": "C_1", "path": "a.rs", "line": 12, "originalLine": 10, "subjectType": "LINE", "body": "x", "url": "https://github.com/o/r/pull/5#discussion_r1"},
                    {"id": "C_2", "path": "b.rs", "line": null, "originalLine": 3, "subjectType": "LINE", "body": "outdated", "url": "javascript:x"},
                    {"id": "C_3", "path": "c.rs", "line": null, "originalLine": null, "subjectType": "FILE", "body": "file note"}]}}]},
            "files": {"pageInfo": {"hasNextPage": false}, "nodes": [
                {"path": "a.rs", "viewerViewedState": "VIEWED"}, {"path": "b.rs", "viewerViewedState": "DISMISSED"}, {"path": "c.rs", "viewerViewedState": "UNVIEWED"}]}}}}});
        let d = map_draft_read(&v);
        assert!(d.draft.available);
        assert_eq!(d.draft.viewed_sync, "available");
        assert_eq!(d.review.as_ref().unwrap().0, "R_1");
        assert_eq!(d.draft.body.as_deref(), Some("hello"));
        assert_eq!(d.draft.comments.len(), 3);
        assert_eq!((d.draft.comments[0].line, d.draft.comments[0].path.as_deref()), (Some(12), Some("a.rs")));
        assert_eq!(d.draft.comments[1].line, Some(3), "outdated comment keeps its original line");
        assert_eq!(d.draft.comments[1].url, None, "only https links are exposed");
        assert_eq!(d.draft.comments[2].line, None, "file-level comment has no line");
        assert_eq!(d.viewed["a.rs"], "viewed");
        assert_eq!(d.viewed["b.rs"], "dismissed");
        assert_eq!(d.viewed["c.rs"], "unviewed");
    }

    #[test]
    fn only_a_pending_review_of_the_viewer_counts() {
        let submitted = json!({"data": {"repository": {"pullRequest": {"id": "PR_1", "reviews": {"nodes": [{"id": "R", "state": "COMMENTED", "viewerDidAuthor": true, "comments": {"nodes": []}}]}}}}});
        assert!(map_draft_read(&submitted).review.is_none());
        let other = json!({"data": {"repository": {"pullRequest": {"id": "PR_1", "reviews": {"nodes": [{"id": "R", "state": "PENDING", "viewerDidAuthor": false, "comments": {"nodes": []}}]}}}}});
        assert!(map_draft_read(&other).review.is_none());
        let none = json!({"data": {"repository": {"pullRequest": null}}});
        assert!(!map_draft_read(&none).draft.available);
    }

    #[test]
    fn mutations_never_publish_and_take_text_as_variables() {
        for m in [ADD_REVIEW, ADD_THREAD, ADD_FILE_THREAD, UPDATE_REVIEW, UPDATE_COMMENT, DELETE_COMMENT, DELETE_REVIEW, MARK_VIEWED, UNMARK_VIEWED] {
            assert!(!m.contains("submitPullRequestReview"), "{m}");
            assert!(!m.contains("event:"), "a review created with an event would be published: {m}");
            assert!(!m.contains("body:\""), "user text must be a variable: {m}");
        }
        assert!(DRAFT_READ_QUERY.contains("states:PENDING") && DRAFT_READ_QUERY.contains("viewerViewedState"));
        let n = NoteIn { side: Some("left".into()), ..Default::default() };
        assert_eq!(side_of(&n), "LEFT");
        assert_eq!(side_of(&NoteIn { side: Some("junk".into()), ..Default::default() }), "RIGHT");
    }
}
