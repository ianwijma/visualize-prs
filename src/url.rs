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

    pub fn canonical_url(&self) -> String {
        match self {
            PrRef::GitHub { owner, repo, number } => {
                format!("https://github.com/{owner}/{repo}/pull/{number}")
            }
            PrRef::Bitbucket { workspace, repo, id } => {
                format!("https://bitbucket.org/{workspace}/{repo}/pull-requests/{id}")
            }
        }
    }
}

pub fn parse(input: &str) -> Result<PrRef> {
    let input = input.trim();
    let rest = input
        .strip_prefix("https://")
        .or_else(|| input.strip_prefix("http://"))
        .ok_or_else(|| anyhow::anyhow!("not a URL: {input:?} (expected https://github.com/<owner>/<repo>/pull/<n>)"))?;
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
                        owner: segs[0].to_string(),
                        repo: segs[1].to_string(),
                        number: n,
                    });
                }
            }
            bail!("not a GitHub pull request URL: {input} (expected https://github.com/<owner>/<repo>/pull/<n>)")
        }
        "bitbucket.org" => {
            if segs.len() >= 4 && segs[2] == "pull-requests" {
                if let Ok(n) = segs[3].parse::<u64>() {
                    return Ok(PrRef::Bitbucket {
                        workspace: segs[0].to_string(),
                        repo: segs[1].to_string(),
                        id: n,
                    });
                }
            }
            bail!("not a Bitbucket pull request URL: {input} (expected https://bitbucket.org/<ws>/<repo>/pull-requests/<n>)")
        }
        _ => bail!("unsupported host {host:?}: only github.com and bitbucket.org are supported"),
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
    fn rejects() {
        assert!(parse("github.com/o/r/pull/1").is_err());
        assert!(parse("https://github.com/o/r/issues/1").is_err());
        assert!(parse("https://github.com/o/r/pull/abc").is_err());
        assert!(parse("https://gitlab.com/o/r/pull/1").is_err());
        assert!(parse("https://bitbucket.org/ws/r/pull/1").is_err());
        assert!(parse("").is_err());
    }
}
