//! Fetching PR data from GitHub (via `gh`) and Bitbucket Cloud (via `curl`).

pub mod bitbucket;
pub mod github;

use crate::model::{Commit, CommitDetail, FileDiff, Inbox, Pr};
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
}

/// Result of polling the PR head: the head SHA plus the full current commit list.
pub struct HeadCheck {
    pub head_sha: String,
    pub commits: Vec<Commit>,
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

pub async fn run_timeout(program: &'static str, args: Vec<String>, stdin: Option<String>, limit: Duration) -> Result<String> {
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
    let out = match tokio::time::timeout(limit, child.wait_with_output()).await {
        Ok(r) => r?,
        // Dropping the future drops the child; kill_on_drop reaps it.
        Err(_) => bail!("`{program}` timed out after {}s", limit.as_secs()),
    };
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        let err = if err.is_empty() { String::from_utf8_lossy(&out.stdout).trim().to_string() } else { err };
        let sub: Vec<&str> = args.iter().map(String::as_str).filter(|a| !a.starts_with('-')).take(2).collect();
        bail!("`{program} {}` failed: {err}", sub.join(" ").trim());
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

pub async fn fetch(r: &PrRef) -> Result<Fetched> {
    match r {
        PrRef::GitHub { .. } => github::fetch(r).await,
        PrRef::Bitbucket { .. } => bitbucket::fetch(r).await,
    }
}

/// Raw content of one file at a commit of the PR's repository.
pub async fn fetch_file(r: &PrRef, sha: &str, path: &str) -> Result<String> {
    match r {
        PrRef::GitHub { .. } => github::fetch_file(r, sha, path).await,
        PrRef::Bitbucket { .. } => bitbucket::fetch_file(r, sha, path).await,
    }
}

pub async fn fetch_commit(r: &PrRef, sha: &str) -> Result<CommitDetail> {
    match r {
        PrRef::GitHub { .. } => github::fetch_commit(r, sha).await,
        PrRef::Bitbucket { .. } => bitbucket::fetch_commit(r, sha).await,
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
