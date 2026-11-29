//! Parse GitHub / Bitbucket Cloud pull request URLs.

use anyhow::{bail, Result};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PrRef {
    GitHub { owner: String, repo: String, number: u64 },
    Bitbucket { workspace: String, repo: String, id: u64 },
}

impl PrRef {
    pub fn provider(&self) -> &'static str {
        match self {
            PrRef::GitHub { .. } => "github",
            PrRef::Bitbucket { .. } => "bitbucket",
        }
    }

    pub fn number(&self) -> u64 {
        match self {
            PrRef::GitHub { number, .. } => *number,
            PrRef::Bitbucket { id, .. } => *id,
        }
    }

    /// `owner/repo` (workspace/repo on Bitbucket).
    pub fn repo_slug(&self) -> String {
        match self {
            PrRef::GitHub { owner, repo, .. } => format!("{owner}/{repo}"),
            PrRef::Bitbucket { workspace, repo, .. } => format!("{workspace}/{repo}"),
        }
    }

    /// Normalized URL, also the session-cache key. Owner/workspace and repo are lowercased because both
    /// hosts treat them case-insensitively (the fields keep the case the user typed).
    pub fn canonical_url(&self) -> String {
        match self {
            PrRef::GitHub { owner, repo, number } => {
                format!("https://github.com/{owner}/{repo}/pull/{number}").to_ascii_lowercase()
            }
            PrRef::Bitbucket { workspace, repo, id } => {
                format!("https://bitbucket.org/{workspace}/{repo}/pull-requests/{id}").to_ascii_lowercase()
            }
        }
    }
}

/// Owner / workspace / repo names: `[A-Za-z0-9._-]+`, and not purely dots (`.`, `..`).
pub fn valid_segment(s: &str) -> bool {
    !s.is_empty() && !s.chars().all(|c| c == '.') && s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

fn segment(s: &str, what: &str) -> Result<String> {
    if !valid_segment(s) {
        bail!("invalid {what} {s:?} in the URL: only letters, digits, '.', '_' and '-' are allowed");
    }
    Ok(s.to_string())
}

const EXPECTED: &str = "https://github.com/<owner>/<repo>/pull/<n> or https://bitbucket.org/<workspace>/<repo>/pull-requests/<n>";

pub fn parse(input: &str) -> Result<PrRef> {
    let input = input.trim();
    // A scheme-less `github.com/...` / `bitbucket.org/...` (as copied from an address bar) is fine.
    let rest = input.strip_prefix("https://").or_else(|| input.strip_prefix("http://")).unwrap_or(input);
    if !rest.contains('/') {
        bail!("not a pull request URL: {input:?} (expected {EXPECTED})");
    }
    let rest = rest.split(['?', '#']).next().unwrap_or("");
    let mut parts = rest.split('/').filter(|s| !s.is_empty());
    let host = parts.next().unwrap_or("").to_ascii_lowercase();
    let host = host.strip_prefix("www.").unwrap_or(&host).to_string();
    let segs: Vec<&str> = parts.collect();
    match host.as_str() {
        "github.com" => {
            if segs.len() >= 4 && segs[2] == "pull" {
                if let Ok(n) = segs[3].parse::<u64>() {
                    return Ok(PrRef::GitHub {
                        owner: segment(segs[0], "owner")?,
                        repo: segment(segs[1], "repository name")?,
                        number: n,
                    });
                }
            }
            bail!("not a GitHub pull request URL: {input} (expected {EXPECTED})")
        }
        "bitbucket.org" => {
            if segs.len() >= 4 && matches!(segs[2], "pull-requests" | "pull-request") {
                if let Ok(n) = segs[3].parse::<u64>() {
                    return Ok(PrRef::Bitbucket {
                        workspace: segment(segs[0], "workspace")?,
                        repo: segment(segs[1], "repository name")?,
                        id: n,
                    });
                }
            }
            bail!("not a Bitbucket pull request URL: {input} (expected {EXPECTED})")
        }
        _ => bail!("unsupported host {host:?}: only github.com and bitbucket.org are supported (expected {EXPECTED})"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn github_basic() {
        let r = parse("https://github.com/ianwijma/virtual-assistant/pull/5").unwrap();
        assert_eq!(
            r,
            PrRef::GitHub { owner: "ianwijma".into(), repo: "virtual-assistant".into(), number: 5 }
        );
        assert_eq!(r.canonical_url(), "https://github.com/ianwijma/virtual-assistant/pull/5");
        assert_eq!(r.provider(), "github");
    }

    #[test]
    fn github_trailing_and_query() {
        for u in [
            "https://github.com/o/r/pull/12/files",
            "https://github.com/o/r/pull/12/files?diff=split#diff-abc",
            "https://github.com/o/r/pull/12/",
            "  http://www.github.com/o/r/pull/12?x=1 ",
        ] {
            assert_eq!(parse(u).unwrap().number(), 12, "{u}");
        }
    }

    #[test]
    fn bitbucket() {
        let r = parse("https://bitbucket.org/ws/my-repo/pull-requests/42/diff?w=1").unwrap();
        assert_eq!(
            r,
            PrRef::Bitbucket { workspace: "ws".into(), repo: "my-repo".into(), id: 42 }
        );
        assert_eq!(r.canonical_url(), "https://bitbucket.org/ws/my-repo/pull-requests/42");
    }

    #[test]
    fn url_forms() {
        let bb = PrRef::Bitbucket { workspace: "ws".into(), repo: "r".into(), id: 9 };
        for u in [
            "https://bitbucket.org/ws/r/pull-requests/9",
            "https://bitbucket.org/ws/r/pull-request/9",
            "bitbucket.org/ws/r/pull-requests/9",
            "www.bitbucket.org/ws/r/pull-request/9/diff",
            "  http://bitbucket.org/ws/r/pull-requests/9#comment-1 ",
        ] {
            assert_eq!(parse(u).unwrap(), bb, "{u}");
        }
        let gh = PrRef::GitHub { owner: "o".into(), repo: "r".into(), number: 3 };
        for u in ["github.com/o/r/pull/3", "www.github.com/o/r/pull/3/files", "https://github.com/o/r/pull/3"] {
            assert_eq!(parse(u).unwrap(), gh, "{u}");
        }
        // the error names both hosts
        for bad in ["nonsense", "https://bitbucket.org/ws/r/issues/9", "gitlab.com/o/r/pull/1", "github.com/o/r/pull/x"] {
            let e = parse(bad).unwrap_err().to_string();
            assert!(e.contains("github.com") && e.contains("bitbucket.org"), "{bad}: {e}");
        }
        assert!(parse("github.com/o/r/pull-requests/3").is_err());
    }

    #[test]
    fn segment_validation() {
        for u in [
            "https://github.com/o%2f..%2fx/r/pull/1",
            "https://github.com/o/r$(id)/pull/1",
            "https://github.com/o/../pull/1",
            "https://github.com/../r/pull/1",
            "https://github.com/o:x/r/pull/1",
            "https://github.com/o/r r/pull/1",
            "https://bitbucket.org/w s/r/pull-requests/1",
            "https://bitbucket.org/ws/r%20/pull-requests/1",
            "https://github.com/o/r\u{e9}/pull/1",
        ] {
            let e = parse(u).unwrap_err().to_string();
            assert!(e.contains("invalid"), "{u}: {e}");
        }
        assert!(parse("https://github.com/Some_Org.x/re-po.rs/pull/1").is_ok());
    }

    #[test]
    fn canonical_key_is_case_insensitive() {
        let a = parse("https://github.com/Astral-SH/UV/pull/7").unwrap();
        let b = parse("https://github.com/astral-sh/uv/pull/7/files").unwrap();
        assert_eq!(a.canonical_url(), b.canonical_url());
        assert_eq!(a.canonical_url(), "https://github.com/astral-sh/uv/pull/7");
        // the typed case is kept for API calls and display
        assert_eq!(a.repo_slug(), "Astral-SH/UV");
        let c = parse("https://bitbucket.org/WS/Repo/pull-requests/3").unwrap();
        assert_eq!(c.canonical_url(), "https://bitbucket.org/ws/repo/pull-requests/3");
    }

    #[test]
    fn rejects() {
        assert!(parse("github.com/o/r").is_err());
        assert!(parse("example.com/o/r/pull/1").is_err());
        assert!(parse("https://github.com/o/r/issues/1").is_err());
        assert!(parse("https://github.com/o/r/pull/abc").is_err());
        assert!(parse("https://gitlab.com/o/r/pull/1").is_err());
        assert!(parse("https://bitbucket.org/ws/r/pull/1").is_err());
        assert!(parse("").is_err());
    }
}
