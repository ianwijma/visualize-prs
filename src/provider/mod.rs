//! Fetching PR data from GitHub (via `gh`) and Bitbucket Cloud (via `curl`).

pub mod bitbucket;
pub mod github;

use crate::model::{Ci, CiCheck, CiCounts, Commit, CommitDetail, FileDiff, Inbox, IssueRef, Pr, Stack};
use crate::url::PrRef;
use anyhow::{anyhow, bail, Result};
use serde_json::Value;
use std::process::Stdio;
use std::time::Duration;
use tokio::io::AsyncWriteExt;
use tokio::process::Command;

pub async fn since_review(
    r: &PrRef,
    head: &str,
    pr_paths: &std::collections::HashSet<String>,
) -> Result<Option<crate::model::SinceReview>> {
    match r {
        PrRef::GitHub { .. } => github::since_review(r, head, pr_paths).await,
        PrRef::Bitbucket { .. } => Ok(None),
    }
}

pub struct Fetched {
    pub pr: Pr,
    pub files: Vec<FileDiff>,
    /// Things the user should know about the data (e.g. the diff was replaced by a file list); shown as warnings.
    pub warnings: Vec<String>,
    /// CI checks of the head commit when the host returned them with the PR itself (GitHub).
    pub ci: Option<Ci>,
}

/// Result of polling the PR head: the head SHA plus the full current commit list.
pub struct HeadCheck {
    pub head_sha: String,
    pub commits: Vec<Commit>,
    /// CI checks as of this poll (None when the host could not or need not be asked).
    pub ci: Option<Ci>,
}

/// Extra, cheap lookups made once after the PR is fetched (never delay the analysis).
#[derive(Default)]
pub struct Extras {
    /// Only when the PR fetch did not carry the checks itself (Bitbucket with credentials).
    pub ci: Option<Ci>,
    pub stack: Option<Stack>,
    pub linked_issues: Vec<IssueRef>,
}

pub async fn extras(r: &PrRef, pr: &Pr) -> Extras {
    match r {
        PrRef::GitHub { .. } => github::extras(r, pr).await,
        PrRef::Bitbucket { .. } => bitbucket::extras(r, pr).await,
    }
}

// ---- private draft review and "viewed" marks (see github.rs / bitbucket.rs; nothing here ever publishes) ----

/// The viewer's draft plus the host's per-file viewed marks (`path -> viewed|unviewed|dismissed`; empty when unsupported).
pub struct DraftRead {
    pub draft: crate::model::Draft,
    pub viewed: std::collections::HashMap<String, String>,
}

/// Draft writes are serialised: GitHub allows one pending review per user per PR, so two parallel batches must not race to create it.
pub static WRITE_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

pub async fn draft_read(r: &PrRef) -> DraftRead {
    match r {
        PrRef::GitHub { .. } => {
            let d = github::draft_read(r).await;
            DraftRead { draft: d.draft, viewed: d.viewed }
        }
        PrRef::Bitbucket { .. } => DraftRead { draft: bitbucket::draft_read(r).await, viewed: Default::default() },
    }
}

pub async fn draft_add(r: &PrRef, notes: &[crate::model::NoteIn]) -> Result<Vec<crate::model::NoteResult>> {
    match r {
        PrRef::GitHub { .. } => github::draft_add(r, notes).await,
        PrRef::Bitbucket { .. } => bitbucket::draft_add(r, notes).await,
    }
}

pub async fn draft_edit(r: &PrRef, id: &str, body: &str) -> Result<()> {
    match r {
        PrRef::GitHub { .. } => github::draft_edit(r, id, body).await,
        PrRef::Bitbucket { .. } => bitbucket::draft_edit(r, id, body).await,
    }
}

pub async fn draft_delete_comment(r: &PrRef, id: &str) -> Result<()> {
    match r {
        PrRef::GitHub { .. } => github::draft_delete_comment(r, id).await,
        PrRef::Bitbucket { .. } => bitbucket::draft_delete_comment(r, id).await,
    }
}

pub async fn draft_delete(r: &PrRef) -> Result<()> {
    match r {
        PrRef::GitHub { .. } => github::draft_delete(r).await,
        PrRef::Bitbucket { .. } => bitbucket::draft_delete(r).await,
    }
}

pub async fn set_viewed(r: &PrRef, path: &str, viewed: bool) -> Result<()> {
    match r {
        PrRef::GitHub { .. } => github::set_viewed(r, path, viewed).await,
        PrRef::Bitbucket { .. } => bail!("Bitbucket has no API for viewed marks"),
    }
}

/// An issue's title and body (for the on-demand issue check). `repo` is `owner/repo`.
pub async fn fetch_issue(r: &PrRef, issue: &IssueRef) -> Result<crate::ai::IssueDoc> {
    match r {
        PrRef::GitHub { .. } => github::fetch_issue(issue).await,
        PrRef::Bitbucket { .. } => bail!("linked issues are only supported on GitHub"),
    }
}

/// Fold individual checks into the overall CI result: failing wins over running, running over passing; only skipped (or no)
/// checks is `none`.
pub fn build_ci(mut checks: Vec<CiCheck>, now: &str) -> Ci {
    checks.truncate(200);
    let mut counts = CiCounts::default();
    for c in &checks {
        match c.state.as_str() {
            "passing" => counts.passing += 1,
            "failing" => counts.failing += 1,
            "running" => counts.running += 1,
            _ => counts.skipped += 1,
        }
    }
    counts.total = checks.len() as u32;
    let state = if counts.failing > 0 {
        "failing"
    } else if counts.running > 0 {
        "running"
    } else if counts.passing > 0 {
        "passing"
    } else {
        "none"
    };
    // Failing first, then running, then the rest, each by name: what needs attention is on top.
    checks.sort_by(|a, b| {
        let rank = |c: &CiCheck| match c.state.as_str() {
            "failing" => 0,
            "running" => 1,
            "passing" => 2,
            _ => 3,
        };
        rank(a).cmp(&rank(b)).then_with(|| a.name.cmp(&b.name))
    });
    Ci { state: state.into(), counts, checks, checked_at: now.to_string() }
}

/// Make a spawned child die together with vpr (even on SIGKILL/SIGTERM of the parent) on Linux.
/// Elsewhere `kill_on_drop` plus the shutdown path have to be enough.
pub fn harden(cmd: &mut Command) {
    #[cfg(target_os = "linux")]
    {
        // SAFETY: only async-signal-safe calls (prctl, getppid, _exit) happen between fork and exec.
        unsafe {
            cmd.pre_exec(|| {
                libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL);
                // The parent may already be gone.
                if libc::getppid() == 1 {
                    libc::_exit(1);
                }
                Ok(())
            });
        }
    }
    #[cfg(not(target_os = "linux"))]
    let _ = cmd;
}

/// `args!["a", &b]` -> `Vec<String>` (owned, so the call's future borrows nothing).
macro_rules! args {
    ($($a:expr),* $(,)?) => { vec![$(($a).to_string()),*] };
}
pub(crate) use args;

/// Timeout for a normal external call (gh api, curl); the PR diff gets [`DIFF_TIMEOUT`].
pub const CALL_TIMEOUT: Duration = Duration::from_secs(60);
pub const DIFF_TIMEOUT: Duration = Duration::from_secs(120);

/// Run an external program and return stdout. Errors carry stderr text. Killed (and an error
/// returned) when it exceeds `CALL_TIMEOUT`.
pub async fn run(program: &'static str, args: Vec<String>, stdin: Option<String>) -> Result<String> {
    run_timeout(program, args, stdin, CALL_TIMEOUT).await
}

/// Largest stdout accepted from a normal call; a PR diff may be bigger, a single file is capped lower.
pub const MAX_OUT: usize = 64 * 1024 * 1024;
pub const MAX_FILE_OUT: usize = 2 * 1024 * 1024;
const MAX_ERR: usize = 64 * 1024;

pub async fn run_timeout(program: &'static str, args: Vec<String>, stdin: Option<String>, limit: Duration) -> Result<String> {
    run_capped(program, args, stdin, limit, MAX_OUT).await
}

/// Read at most `max` bytes (reads one more to detect overflow); the caller kills the child on overflow.
async fn read_capped<R: tokio::io::AsyncRead + Unpin>(r: Option<R>, max: usize) -> (Vec<u8>, bool) {
    use tokio::io::AsyncReadExt;
    let mut buf = Vec::new();
    let Some(r) = r else { return (buf, false) };
    let mut r = r.take(max as u64 + 1);
    let _ = r.read_to_end(&mut buf).await;
    let over = buf.len() > max;
    buf.truncate(max);
    (buf, over)
}

/// Like [`run_timeout`], but stdout is read incrementally and the child is killed (error) as soon as it
/// writes more than `max_out` bytes, so a hostile or huge response never gets buffered whole.
pub async fn run_capped(program: &'static str, args: Vec<String>, stdin: Option<String>, limit: Duration, max_out: usize) -> Result<String> {
    let mut cmd = Command::new(program);
    cmd.args(&args)
        .stdin(if stdin.is_some() { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    harden(&mut cmd);
    let mut child = cmd.spawn().map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            anyhow!("`{program}` was not found in PATH; please install it")
        } else {
            anyhow!("failed to run `{program}`: {e}")
        }
    })?;
    if let Some(input) = stdin {
        let mut si = child.stdin.take().unwrap();
        let data = input;
        tokio::spawn(async move {
            let _ = si.write_all(data.as_bytes()).await;
        });
    }
    let (so, se) = (child.stdout.take(), child.stderr.take());
    let work = async {
        let ((out, over), (err, _)) = tokio::join!(read_capped(so, max_out), read_capped(se, MAX_ERR));
        if over {
            let _ = child.kill().await;
            return Err(anyhow!("`{program}` produced more than {} MB of output; refusing to buffer it", max_out / (1024 * 1024)));
        }
        let status = child.wait().await?;
        Ok((status, out, err))
    };
    let (status, out, err) = match tokio::time::timeout(limit, work).await {
        Ok(r) => r?,
        // Dropping the future drops the child; kill_on_drop reaps it.
        Err(_) => bail!("`{program}` timed out after {}s", limit.as_secs()),
    };
    if !status.success() {
        let err = String::from_utf8_lossy(&err).trim().to_string();
        let err = if err.is_empty() { String::from_utf8_lossy(&out).trim().to_string() } else { err };
        let sub: Vec<&str> = args.iter().map(String::as_str).filter(|a| !a.starts_with('-')).take(2).collect();
        bail!("`{program} {}` failed: {err}", sub.join(" ").trim());
    }
    Ok(String::from_utf8_lossy(&out).into_owned())
}

/// A repository path that may be sent to a host: relative, no empty, `.` or `..` segment, no NUL/backslash.
pub fn check_repo_path(p: &str) -> Result<()> {
    if p.contains('\\') || crate::digest::safe_rel_path(p).is_none() || p.split('/').any(|s| s.is_empty() || s == "." || s == "..") {
        bail!("refusing unsafe file path: {p:?}");
    }
    Ok(())
}

/// `progress` receives status text while a fetch waits (e.g. out a rate limit).
pub async fn fetch(r: &PrRef, progress: bitbucket::Progress) -> Result<Fetched> {
    match r {
        PrRef::GitHub { .. } => github::fetch(r).await,
        PrRef::Bitbucket { .. } => bitbucket::fetch(r, progress).await,
    }
}

/// Raw content of one file at a commit. `head_repo` (`owner/repo`; empty = the PR's repository) is the repository
/// holding the commit: the fork for a fork PR (Bitbucket only serves head files from there).
pub async fn fetch_file(r: &PrRef, head_repo: &str, sha: &str, path: &str) -> Result<String> {
    check_repo_path(path)?;
    match r {
        PrRef::GitHub { .. } => github::fetch_file(r, sha, path).await,
        PrRef::Bitbucket { .. } => bitbucket::fetch_file(r, head_repo, sha, path).await,
    }
}

pub async fn fetch_commit(r: &PrRef, head_repo: &str, sha: &str) -> Result<CommitDetail> {
    match r {
        PrRef::GitHub { .. } => github::fetch_commit(r, sha).await,
        PrRef::Bitbucket { .. } => bitbucket::fetch_commit(r, head_repo, sha).await,
    }
}

/// (parallel requests, max files) for fetching head-file context: one at a time and few files on unauthenticated
/// Bitbucket, whose budget is about one request a minute.
pub fn context_limits(r: &PrRef, authed: bool, default_parallel: usize, default_files: usize) -> (usize, usize) {
    match r {
        PrRef::Bitbucket { .. } if !authed => (1, bitbucket::UNAUTH_CONTEXT_FILES.min(default_files)),
        _ => (default_parallel, default_files),
    }
}

/// Watcher poll interval: Bitbucket without credentials polls rarely (each poll is one request out of a tiny budget).
pub fn watch_interval(r: &PrRef, authed: bool, base: Duration) -> Duration {
    match r {
        PrRef::Bitbucket { .. } if !authed => base.max(bitbucket::UNAUTH_WATCH_MIN),
        _ => base,
    }
}

pub async fn check_head(r: &PrRef, known_head: &str) -> Result<HeadCheck> {
    match r {
        PrRef::GitHub { .. } => github::check_head(r, known_head).await,
        PrRef::Bitbucket { .. } => bitbucket::check_head(r, known_head).await,
    }
}

pub async fn inbox() -> Inbox {
    let (gh, bb) = tokio::join!(github::inbox(), bitbucket::inbox());
    let mut out = Inbox::default();
    for part in [gh, bb] {
        out.authored.extend(part.authored);
        out.review_requested.extend(part.review_requested);
        out.errors.extend(part.errors);
    }
    let key = |p: &crate::model::InboxPr| std::cmp::Reverse(p.updated_at.clone());
    out.authored.sort_by_key(key);
    out.review_requested.sort_by_key(key);
    out
}

// ---- small JSON helpers shared by both providers ----

pub fn s(v: &Value, path: &[&str]) -> String {
    let mut cur = v;
    for p in path {
        cur = &cur[*p];
    }
    cur.as_str().unwrap_or("").to_string()
}

pub fn u(v: &Value, key: &str) -> u64 {
    v[key].as_u64().unwrap_or(0)
}

pub fn is_hex_sha(s: &str) -> bool {
    (7..=40).contains(&s.len()) && s.chars().all(|c| c.is_ascii_hexdigit())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repo_paths_are_checked_before_any_fetch() {
        for bad in ["", ".", "..", "../x", "a/../b", "a/./b", "/etc/passwd", "a//b", "a/", "a\\b", "a\0b"] {
            assert!(check_repo_path(bad).is_err(), "{bad:?}");
        }
        for ok in ["a.rs", "src/a b/c.rs", ".github/x.yml", "a/.../b"] {
            assert!(check_repo_path(ok).is_ok(), "{ok:?}");
        }
    }

    #[tokio::test]
    async fn fetch_file_rejects_unsafe_paths_without_running_anything() {
        let r = PrRef::GitHub { owner: "o".into(), repo: "r".into(), number: 1 };
        let e = fetch_file(&r, "", "abcdef1", "../../etc/passwd").await.unwrap_err();
        assert!(e.to_string().contains("unsafe"), "{e}");
    }

    #[tokio::test]
    async fn output_is_capped_while_reading() {
        // `yes` never ends: the child must be killed once past the cap instead of buffering forever.
        let t0 = std::time::Instant::now();
        let e = run_capped("yes", vec![], None, Duration::from_secs(30), 100_000).await.unwrap_err();
        assert!(e.to_string().contains("refusing to buffer"), "{e}");
        assert!(t0.elapsed() < Duration::from_secs(10));
        let ok = run_capped("echo", args!["hi"], None, Duration::from_secs(5), 100).await.unwrap();
        assert_eq!(ok.trim(), "hi");
    }

    #[test]
    fn unauthenticated_bitbucket_polls_rarely() {
        let bb = PrRef::Bitbucket { workspace: "w".into(), repo: "r".into(), id: 1 };
        let gh = PrRef::GitHub { owner: "o".into(), repo: "r".into(), number: 1 };
        let base = Duration::from_secs(60);
        assert_eq!(watch_interval(&bb, false, base), Duration::from_secs(600));
        assert_eq!(watch_interval(&bb, false, Duration::from_secs(900)), Duration::from_secs(900));
        assert_eq!(watch_interval(&bb, true, base), base);
        assert_eq!(watch_interval(&gh, false, base), base);
    }
}
