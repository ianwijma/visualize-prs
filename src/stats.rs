//! Deterministic PR numbers for `state.stats` (no AI): lines by kind, test-to-code ratio, largest files, risk
//! distribution, commits and authors, comment and thread counts, age, review cost estimate.

use crate::analyze::guess_kind;
use crate::model::{LineKind, State};
use serde::Serialize;
use std::collections::HashSet;

#[derive(Serialize, Clone, Debug, Default, PartialEq)]
pub struct KindLines {
    pub added: u64,
    pub removed: u64,
}

#[derive(Serialize, Clone, Debug, Default, PartialEq)]
pub struct LinesByKind {
    pub code: KindLines,
    pub tests: KindLines,
    pub docs: KindLines,
    pub config: KindLines,
    /// Generated files, lockfiles and assets.
    pub generated: KindLines,
    pub other: KindLines,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct LargeFile {
    pub path: String,
    /// Added + removed lines.
    pub changed: u64,
    pub kind: String,
}

#[derive(Serialize, Clone, Debug, Default, PartialEq)]
pub struct FilesByRisk {
    pub high: u32,
    pub medium: u32,
    pub low: u32,
    /// No analysis (yet).
    pub unknown: u32,
}

#[derive(Serialize, Clone, Debug, Default, PartialEq)]
pub struct CommentStats {
    /// Issue-style comments plus every comment inside review threads.
    pub total: u32,
    pub threads: u32,
    pub resolved: u32,
    pub unresolved: u32,
    /// False when the host does not report whether a thread is resolved (Bitbucket): `resolved`/`unresolved` are then not meaningful.
    pub resolved_known: bool,
}

#[derive(Serialize, Clone, Debug, Default, PartialEq)]
pub struct PrStats {
    pub lines: LinesByKind,
    /// Changed lines flagged as moved/whitespace/rename noise (exact count of `lines[].noise`).
    pub noise_lines: u64,
    /// Changed test lines divided by changed code lines; null when no code changed.
    pub test_to_code_ratio: Option<f64>,
    /// The five files with the most changed lines.
    pub largest_files: Vec<LargeFile>,
    pub files_by_risk: FilesByRisk,
    pub commits: u64,
    /// Distinct commit authors.
    pub authors: u64,
    pub comments: CommentStats,
    /// Hours since the PR was opened; null when its creation time is unknown.
    pub age_hours: Option<u64>,
    /// Estimated cost of the Claude review (USD), when known.
    pub review_estimate_usd: Option<f64>,
}

/// `YYYY-MM-DDTHH:MM:SS[.frac](Z|+HH:MM|-HH:MM)` to unix seconds.
pub fn parse_iso_epoch(s: &str) -> Option<i64> {
    let b = s.trim().as_bytes();
    if b.len() < 19 || b[4] != b'-' || b[7] != b'-' || !(b[10] == b'T' || b[10] == b' ') || b[13] != b':' || b[16] != b':' {
        return None;
    }
    let num = |a: usize, z: usize| -> Option<i64> { std::str::from_utf8(&b[a..z]).ok()?.parse().ok() };
    let (y, mo, d, h, mi, se) = (num(0, 4)?, num(5, 7)?, num(8, 10)?, num(11, 13)?, num(14, 16)?, num(17, 19)?);
    if !(1..=12).contains(&mo) || !(1..=31).contains(&d) || h > 23 || mi > 59 || se > 60 {
        return None;
    }
    let mut i = 19;
    if b.get(i) == Some(&b'.') {
        i += 1;
        while b.get(i).is_some_and(|c| c.is_ascii_digit()) {
            i += 1;
        }
    }
    let offset = match b.get(i) {
        None | Some(b'Z') | Some(b'z') => 0,
        Some(&sign @ (b'+' | b'-')) if b.len() >= i + 6 && b[i + 3] == b':' => {
            let (oh, om) = (num(i + 1, i + 3)?, num(i + 4, i + 6)?);
            let secs = oh * 3600 + om * 60;
            if sign == b'+' {
                secs
            } else {
                -secs
            }
        }
        _ => return None,
    };
    // days from civil (Howard Hinnant)
    let y2 = if mo <= 2 { y - 1 } else { y };
    let era = y2.div_euclid(400);
    let yoe = y2.rem_euclid(400);
    let doy = (153 * (if mo > 2 { mo - 3 } else { mo + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some(days * 86_400 + h * 3600 + mi * 60 + se - offset)
}

pub fn now_epoch() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

pub fn compute(st: &State) -> PrStats {
    compute_at(st, now_epoch())
}

pub fn compute_at(st: &State, now: i64) -> PrStats {
    let mut out = PrStats::default();
    let mut sized: Vec<(u64, &str, &str)> = Vec::new();
    for f in &st.files {
        let kind = f.analysis.as_ref().map(|a| a.kind.as_str()).filter(|k| !k.is_empty()).unwrap_or_else(|| guess_kind(&f.path));
        let (add, del) = (f.additions as u64, f.deletions as u64);
        let bucket = match kind {
            "code" => &mut out.lines.code,
            "test" => &mut out.lines.tests,
            "docs" => &mut out.lines.docs,
            "config" => &mut out.lines.config,
            "generated" | "asset" => &mut out.lines.generated,
            _ => &mut out.lines.other,
        };
        bucket.added += add;
        bucket.removed += del;
        out.noise_lines += f.hunks.iter().flat_map(|h| &h.lines).filter(|l| l.noise && l.kind != LineKind::Context).count() as u64;
        sized.push((add + del, f.path.as_str(), kind));
        match f.analysis.as_ref().map(|a| a.risk.as_str()) {
            Some("high") => out.files_by_risk.high += 1,
            Some("medium") => out.files_by_risk.medium += 1,
            Some(_) => out.files_by_risk.low += 1,
            None => out.files_by_risk.unknown += 1,
        }
    }
    let code = out.lines.code.added + out.lines.code.removed;
    let tests = out.lines.tests.added + out.lines.tests.removed;
    out.test_to_code_ratio = (code > 0).then(|| ((tests as f64 / code as f64) * 100.0).round() / 100.0);
    sized.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(b.1)));
    out.largest_files = sized.into_iter().filter(|s| s.0 > 0).take(5).map(|(c, p, k)| LargeFile { path: p.into(), changed: c, kind: k.into() }).collect();

    if let Some(pr) = &st.pr {
        out.commits = pr.commits.max(pr.commits_list.len() as u64);
        let authors: HashSet<&str> = pr.commits_list.iter().map(|c| c.author.as_str()).filter(|a| !a.is_empty()).collect();
        out.authors = authors.len() as u64;
        let thread_comments: usize = pr.threads.iter().map(|t| t.comments.len()).sum();
        // Bitbucket comments with a path are the inline ones that also form threads.
        let plain = pr.comments.iter().filter(|c| c.path.is_none()).count();
        out.comments = CommentStats {
            total: (plain + thread_comments) as u32,
            threads: pr.threads.len() as u32,
            resolved: pr.threads.iter().filter(|t| t.resolved).count() as u32,
            unresolved: pr.threads.iter().filter(|t| !t.resolved).count() as u32,
            resolved_known: pr.provider == "github",
        };
        out.age_hours = parse_iso_epoch(&pr.created_at).map(|t| (now - t).max(0) as u64 / 3600);
    }
    out.review_estimate_usd = st.review_estimate.get("claude").and_then(|e| e.est_cost_usd);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diff::parse_unified;
    use crate::model::*;

    #[test]
    fn iso_parsing() {
        assert_eq!(parse_iso_epoch("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(parse_iso_epoch("2000-03-01T00:00:00Z"), Some(951_868_800));
        // Bitbucket style: fraction and numeric offset
        assert_eq!(parse_iso_epoch("2000-03-01T01:00:00.123456+01:00"), Some(951_868_800));
        assert_eq!(parse_iso_epoch("2000-03-01T00:00:00-02:30"), Some(951_868_800 + 9000));
        assert_eq!(parse_iso_epoch("nope"), None);
        assert_eq!(parse_iso_epoch("2000-13-01T00:00:00Z"), None);
        // matches the app's own formatter
        let now = crate::app::now_iso();
        assert!((parse_iso_epoch(&now).unwrap() - now_epoch()).abs() < 3);
    }

    #[test]
    fn stats_numbers() {
        let mut files = parse_unified(
            "diff --git a/src/a.rs b/src/a.rs\n--- a/src/a.rs\n+++ b/src/a.rs\n@@ -1,2 +1,4 @@\n a\n-b\n+c\n+d\n+e\ndiff --git a/tests/t.rs b/tests/t.rs\n--- a/tests/t.rs\n+++ b/tests/t.rs\n@@ -1 +1,2 @@\n a\n+b\ndiff --git a/README.md b/README.md\n--- a/README.md\n+++ b/README.md\n@@ -1 +1,2 @@\n a\n+b\n",
        );
        files[0].analysis = Some(Analysis { kind: "code".into(), risk: "high".into(), ..Default::default() });
        files[1].analysis = Some(Analysis { kind: "test".into(), risk: "low".into(), ..Default::default() });
        files[0].hunks[0].lines[3].noise = true;
        let mut st = State { files, ..State::default() };
        st.pr = Some(Pr {
            provider: "github".into(),
            created_at: "2000-03-01T00:00:00Z".into(),
            commits: 2,
            commits_list: vec![Commit::new("a", "m", "ann", "d"), Commit::new("b", "m", "bob", "d"), Commit::new("c", "m", "ann", "d")],
            comments: vec![Comment { author: "x".into(), body: "b".into(), path: None, line: None, created_at: String::new() }],
            threads: vec![
                Thread { path: "a".into(), line: None, start_line: None, side: "RIGHT".into(), original_line: None, resolved: true, outdated: false, comments: vec![ThreadComment { author: "a".into(), body: "b".into(), created_at: String::new() }; 2] },
                Thread { path: "a".into(), line: None, start_line: None, side: "RIGHT".into(), original_line: None, resolved: false, outdated: false, comments: vec![ThreadComment { author: "a".into(), body: "b".into(), created_at: String::new() }] },
            ],
            ..Pr::default()
        });
        let s = compute_at(&st, 951_868_800 + 3 * 3600 + 5);
        assert_eq!((s.lines.code.added, s.lines.code.removed), (3, 1));
        assert_eq!((s.lines.tests.added, s.lines.docs.added), (1, 1));
        assert_eq!(s.test_to_code_ratio, Some(0.25));
        assert_eq!(s.noise_lines, 1);
        assert_eq!(s.largest_files[0], LargeFile { path: "src/a.rs".into(), changed: 4, kind: "code".into() });
        assert_eq!((s.files_by_risk.high, s.files_by_risk.low, s.files_by_risk.unknown), (1, 1, 1));
        assert_eq!((s.commits, s.authors), (3, 2));
        assert_eq!(s.comments, CommentStats { total: 4, threads: 2, resolved: 1, unresolved: 1, resolved_known: true });
        assert_eq!(s.age_hours, Some(3));
        let none = compute_at(&State::default(), 0);
        assert_eq!(none.test_to_code_ratio, None);
        assert_eq!(none.age_hours, None);
    }
}
