//! Full new-side file content at the PR head, given to the reviewers (and `ask`) so they can check claims about
//! code outside the diff. Fetched through the provider, concurrently, with timeouts; failures are never fatal.

use crate::model::{FileDiff, FileStatus, Graph, Hunk, ReviewContext};
use crate::provider;
use crate::url::PrRef;
use std::collections::HashMap;
use std::fmt::Write as _;
use std::sync::Arc;

/// Characters of one file; a bigger file is shown as windows around its hunks.
pub const PER_FILE: usize = 30_000;
/// A file with more lines than this is shown as windows around its hunks even if it would fit in `PER_FILE`.
pub const WHOLE_FILE_MAX_LINES: usize = 400;
/// Lines of context around each hunk when a file is too large.
pub const WINDOW: u32 = 80;
/// Never fetch more files than this (highest risk first).
const MAX_FILES: usize = 80;
/// Files bigger than this are not kept at all.
const MAX_FETCH_CHARS: usize = 600_000;
const CONCURRENCY: usize = 8;

/// Head content of the changed files, ordered by review priority (high risk first).
#[derive(Default, Debug)]
pub struct FileContext {
    pub files: Vec<(String, String)>,
    /// Selected files whose head content is not in `files`, with the reason (fetch failed, too large, request budget).
    pub missing: Vec<(String, String)>,
}

impl FileContext {
    pub fn get(&self, path: &str) -> Option<&str> {
        self.files.iter().find(|(p, _)| p == path).map(|(_, c)| c.as_str())
    }
}

/// Files worth fetching: text, not deleted, not generated, not pure noise.
pub fn eligible(f: &FileDiff) -> bool {
    !f.binary
        && f.status != FileStatus::Deleted
        && !f.hunks.is_empty()
        && f.analysis.as_ref().is_none_or(|a| a.kind != "generated")
        && !(f.additions + f.deletions > 0 && f.noise_ratio >= 0.999)
}

/// Eligible files, high risk first, then the more changed ones.
pub fn priority(files: &[FileDiff]) -> Vec<&FileDiff> {
    let mut v: Vec<&FileDiff> = files.iter().filter(|f| eligible(f)).collect();
    v.sort_by_key(|f| (crate::ai::risk_rank(f), std::cmp::Reverse(f.additions + f.deletions)));
    v
}

/// The files whose head content a review gets: high- and medium-risk files plus the files they are related to
/// (graph relationships, either direction). Falls back to the five top-priority files when none is rated.
pub fn review_selection<'a>(files: &'a [FileDiff], graph: Option<&Graph>) -> Vec<&'a FileDiff> {
    let all = priority(files);
    let risky: Vec<&str> = all.iter().filter(|f| crate::ai::risk_rank(f) < 2).map(|f| f.path.as_str()).collect();
    if risky.is_empty() {
        return all.into_iter().take(5).collect();
    }
    let mut keep: std::collections::HashSet<&str> = risky.iter().copied().collect();
    if let Some(g) = graph {
        for rel in &g.relationships {
            if risky.contains(&rel.from.as_str()) {
                keep.insert(rel.to.as_str());
            }
            if risky.contains(&rel.to.as_str()) {
                keep.insert(rel.from.as_str());
            }
        }
    }
    all.into_iter().filter(|f| keep.contains(f.path.as_str())).collect()
}

/// Lines of a file's rendering that the estimate expects: the +-`WINDOW` lines around each hunk, clamped to the start
/// of the file and merged where they overlap. The file length is unknown without fetching, so the last hunk's end is
/// the only upper bound on what exists (a tiny file is not charged for 80 lines of context that are not there).
pub fn estimate_lines(hunks: &[Hunk]) -> usize {
    let mut ranges: Vec<(u32, u32)> = hunks
        .iter()
        .map(|h| {
            let start = h.new_start.max(1);
            let end = (h.new_start + h.new_lines.saturating_sub(1)).max(start);
            (start.saturating_sub(WINDOW).max(1), end + WINDOW)
        })
        .collect();
    // Nothing exists past the last hunk except what the file still has: assume the trailing window only for files
    // whose last hunk is far from the start (small files end close to their last hunk).
    let last_end = ranges.iter().map(|r| r.1 - WINDOW).max().unwrap_or(0);
    let tail = if last_end <= WINDOW { last_end.min(WINDOW) / 2 } else { WINDOW };
    for r in ranges.iter_mut() {
        r.1 = r.1 - WINDOW + tail.min(WINDOW);
    }
    ranges.sort();
    let mut merged: Vec<(u32, u32)> = Vec::new();
    for (a, b) in ranges {
        match merged.last_mut() {
            Some(last) if a <= last.1 + 1 => last.1 = last.1.max(b),
            _ => merged.push((a, b)),
        }
    }
    merged.iter().map(|(a, b)| (b - a + 1) as usize).sum()
}

/// Expected characters of the whole head version of a file, before it is fetched: the last hunk's end is the only lower
/// bound on its length, plus a typical tail.
pub fn estimate_full_chars(f: &FileDiff) -> usize {
    let last_end = f.hunks.iter().map(|h| h.new_start + h.new_lines).max().unwrap_or(0) as usize;
    ((last_end + 40) * 45).min(MAX_FETCH_CHARS)
}

/// Why fetched content is not kept (`None` = usable).
fn unusable(content: &str) -> Option<String> {
    if content.contains('\0') {
        Some("binary content".into())
    } else if content.len() > MAX_FETCH_CHARS {
        Some(format!("file is larger than {MAX_FETCH_CHARS} characters"))
    } else {
        None
    }
}

/// Fetch the head content of changed files: every eligible file (`graph == None`, used by `digest --out`) or the
/// [`review_selection`], from `head_repo` (the fork of a fork PR; empty = the PR's repository). Never fails:
/// unreadable files are skipped and counted in the returned [`ReviewContext`].
pub async fn fetch(r: &PrRef, head_repo: &str, head_sha: &str, files: &[FileDiff], graph: Option<&Graph>) -> (FileContext, ReviewContext) {
    if !provider::is_hex_sha(head_sha) {
        return (FileContext::default(), ReviewContext::default());
    }
    let (parallel, max_files) = provider::context_limits(r, provider::bitbucket::has_credentials(), CONCURRENCY, MAX_FILES);
    let all: Vec<String> = match graph {
        Some(_) => review_selection(files, graph),
        None => priority(files),
    }
    .into_iter()
    .map(|f| f.path.clone())
    .collect();
    let skipped: Vec<(String, String)> = all
        .iter()
        .skip(max_files)
        .map(|p| (p.clone(), format!("not fetched: at most {max_files} files of context are fetched here")))
        .collect();
    let order: Vec<String> = all.into_iter().take(max_files).collect();
    let (r, repo, sha) = (r.clone(), head_repo.to_string(), head_sha.to_string());
    let (got, mut report, mut missing) = fetch_paths(order, parallel, move |path| {
        let (r, repo, sha) = (r.clone(), repo.clone(), sha.clone());
        async move { provider::fetch_file(&r, &repo, &sha, &path).await }
    })
    .await;
    report.failed += skipped.len();
    missing.extend(skipped);
    eprintln!(
        "vpr: [context] fetched {} of {} head file{}{}",
        report.fetched,
        report.fetched + report.failed,
        if report.fetched + report.failed == 1 { "" } else { "s" },
        if report.failed > 0 { format!(" ({} failed: {})", report.failed, report.reason) } else { String::new() }
    );
    (FileContext { files: got, missing }, report)
}

/// Fetch `paths` (at most `parallel` at a time) through `get`; the result keeps `paths` order. After a rate-limit error
/// the remaining files are not requested (they count as failed). Unusable content (huge, binary) is skipped silently.
pub async fn fetch_paths<F, Fut>(paths: Vec<String>, parallel: usize, get: F) -> (Vec<(String, String)>, ReviewContext, Vec<(String, String)>)
where
    F: Fn(String) -> Fut,
    Fut: std::future::Future<Output = anyhow::Result<String>> + Send + 'static,
{
    let sem = Arc::new(tokio::sync::Semaphore::new(parallel.max(1)));
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let mut set = tokio::task::JoinSet::new();
    for path in &paths {
        let (sem, stop, path) = (sem.clone(), stop.clone(), path.clone());
        let fut = get(path.clone());
        set.spawn(async move {
            let _p = sem.acquire().await.ok();
            if stop.load(std::sync::atomic::Ordering::Relaxed) {
                return (path, Err(anyhow::anyhow!("not fetched: stopped after a rate limit")));
            }
            let res = fut.await;
            if res.as_ref().err().is_some_and(|e| format!("{e:#}").to_ascii_lowercase().contains("rate limit")) {
                stop.store(true, std::sync::atomic::Ordering::Relaxed);
            }
            (path, res)
        });
    }
    let mut got: HashMap<String, String> = HashMap::new();
    let mut missing: Vec<(String, String)> = Vec::new();
    let mut report = ReviewContext::default();
    let note = |reason: String, report: &mut ReviewContext| {
        report.failed += 1;
        if report.reason.is_empty() {
            report.reason = reason.chars().take(240).collect();
        }
    };
    while let Some(j) = set.join_next().await {
        match j {
            Ok((path, Ok(c))) => match unusable(&c) {
                None => {
                    got.insert(path, c);
                    report.fetched += 1;
                }
                Some(why) => missing.push((path, why)),
            },
            Ok((path, Err(e))) => {
                // The skipped ones are a consequence; keep the real first cause as the reason.
                let m = format!("{e:#}");
                missing.push((path, m.chars().take(160).collect()));
                if m.starts_with("not fetched: stopped") {
                    report.failed += 1;
                } else {
                    note(m, &mut report);
                }
            }
            Err(_) => note("a fetch task crashed".into(), &mut report),
        }
    }
    let files = paths.iter().filter_map(|p| got.remove(p).map(|c| (p.clone(), c))).collect();
    (files, report, missing)
}

fn numbered(lines: &[&str], from: u32, to: u32, out: &mut String) {
    for n in from..=to {
        if let Some(l) = lines.get(n as usize - 1) {
            let _ = writeln!(out, "{n:>5}  {l}");
        }
    }
}

/// The whole file with new-side line numbers, cut after `max_chars` characters (second value: it was cut).
pub fn render_whole(content: &str, max_chars: usize) -> (String, bool) {
    let lines: Vec<&str> = content.lines().collect();
    let mut out = String::new();
    for (i, l) in lines.iter().enumerate() {
        if out.len() >= max_chars {
            let _ = writeln!(out, "      ... (lines {}-{} not shown)", i + 1, lines.len());
            return (out, true);
        }
        let _ = writeln!(out, "{:>5}  {l}", i + 1);
    }
    (out, false)
}

/// Characters [`render_whole`] needs for `content`.
pub fn whole_chars(content: &str) -> usize {
    content.len() + 7 * content.lines().count()
}

/// Only the lines within `WINDOW` of the hunks, whatever the file size (no character cap).
pub fn render_windowed(content: &str, hunks: &[&Hunk]) -> String {
    let lines: Vec<&str> = content.lines().collect();
    windows(&lines, hunks, usize::MAX)
}

/// Render a file with new-side line numbers: whole when it fits in `cap` and has at most `WHOLE_FILE_MAX_LINES` lines, otherwise only the lines within
/// `WINDOW` of the given hunks. Returns the text and whether it is windowed.
pub fn render_file(content: &str, hunks: &[&Hunk], cap: usize) -> (String, bool) {
    let lines: Vec<&str> = content.lines().collect();
    let total = lines.len() as u32;
    if total == 0 {
        return (String::new(), false);
    }
    let mut out = String::new();
    if content.len() <= cap && lines.len() <= WHOLE_FILE_MAX_LINES {
        numbered(&lines, 1, total, &mut out);
        return (out, false);
    }
    (windows(&lines, hunks, cap), true)
}

fn windows(lines: &[&str], hunks: &[&Hunk], cap: usize) -> String {
    let total = lines.len() as u32;
    let mut out = String::new();
    let mut ranges: Vec<(u32, u32)> = hunks
        .iter()
        .map(|h| {
            let start = h.new_start.max(1);
            let end = (h.new_start + h.new_lines.saturating_sub(1)).max(start);
            (start.saturating_sub(WINDOW).max(1), (end + WINDOW).min(total))
        })
        .collect();
    ranges.sort();
    let mut merged: Vec<(u32, u32)> = Vec::new();
    for (a, b) in ranges {
        match merged.last_mut() {
            Some(last) if a <= last.1 + 1 => last.1 = last.1.max(b),
            _ => merged.push((a, b)),
        }
    }
    let mut prev_end = 0u32;
    for (a, b) in merged {
        if out.len() >= cap {
            let _ = writeln!(out, "      ... (more excerpts omitted for size)");
            break;
        }
        if a > prev_end + 1 {
            let _ = writeln!(out, "      ... (lines {}-{} not shown)", prev_end + 1, a - 1);
        }
        numbered(lines, a, b, &mut out);
        prev_end = b;
    }
    if prev_end < total && out.len() < cap {
        let _ = writeln!(out, "      ... (lines {}-{} not shown)", prev_end + 1, total);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hunk(start: u32, n: u32) -> Hunk {
        Hunk { header: String::new(), old_start: start, old_lines: n, new_start: start, new_lines: n, lines: vec![], noise: None }
    }

    #[test]
    fn small_files_are_whole_and_numbered() {
        let (s, w) = render_file("a\nb\nc\n", &[&hunk(2, 1)], 1000);
        assert!(!w);
        assert_eq!(s, "    1  a\n    2  b\n    3  c\n");
    }

    #[test]
    fn large_files_use_windows_around_hunks() {
        let content: String = (1..=3000).map(|i| format!("line {i}\n")).collect();
        let (s, w) = render_file(&content, &[&hunk(1500, 3)], 5_000);
        assert!(w);
        assert!(s.contains(" 1420  line 1420") && s.contains(" 1582  line 1582"), "{s}");
        assert!(!s.contains("line 1419\n") && !s.contains("line 1583\n"));
        assert!(s.contains("(lines 1-1419 not shown)") && s.contains("(lines 1583-3000 not shown)"));
        // two hunks that overlap are merged into one window
        let (s, _) = render_file(&content, &[&hunk(1500, 3), &hunk(1560, 2)], 5_000);
        assert_eq!(s.matches("not shown").count(), 2);
    }

    #[test]
    fn estimate_clamps_windows_to_small_files_and_merges() {
        // a 20-line file with one hunk covering it: far below the old 160+ lines
        assert!(estimate_lines(&[hunk(1, 20)]) <= 40, "{}", estimate_lines(&[hunk(1, 20)]));
        // two overlapping hunks count their shared window once
        let two = estimate_lines(&[hunk(1000, 5), hunk(1010, 5)]);
        let one = estimate_lines(&[hunk(1000, 15)]);
        assert_eq!(two, one);
        // far apart hunks are charged separately
        assert!(estimate_lines(&[hunk(100, 5), hunk(5000, 5)]) > 2 * 160 - 10);
    }

    #[test]
    fn whole_and_forced_window_renderings() {
        let content: String = (1..=1000).map(|i| format!("line {i}\n")).collect();
        let (whole, cut) = render_whole(&content, usize::MAX);
        assert!(!cut && whole.contains(" 1000  line 1000") && whole.len() == whole_chars(&content));
        let (part, cut) = render_whole(&content, 100);
        assert!(cut && part.contains("not shown"));
        let w = render_windowed(&content, &[&hunk(500, 2)]);
        assert!(w.contains("line 500") && !w.contains("line 100\n") && w.contains("not shown"));
        // a small file that render_file would show whole is still windowed here
        assert!(render_windowed("a\nb\n", &[&hunk(1, 1)]).contains("    1  a"));
    }

    #[test]
    fn long_files_are_windowed_even_when_small() {
        let content: String = (1..=500).map(|i| format!("l{i}\n")).collect();
        let (s, w) = render_file(&content, &[&hunk(250, 2)], 100_000);
        assert!(w && s.contains("not shown") && !s.contains("  l1\n"), "{s}");
    }

    fn fd(path: &str, risk: &str) -> FileDiff {
        FileDiff {
            path: path.into(),
            old_path: None,
            status: FileStatus::Modified,
            additions: 1,
            deletions: 0,
            binary: false,
            hunks: vec![hunk(1, 1)],
            truncated: false,
            analysis: Some(crate::model::Analysis { risk: risk.into(), kind: "logic".into(), ..Default::default() }),
            noise_ratio: 0.0,
            untested: false,
            viewed_remote: None,
            note: String::new(),
            hint: String::new(),
        }
    }

    #[test]
    fn selection_is_risky_files_plus_their_relations() {
        let files = vec![fd("a.rs", "high"), fd("b.rs", "low"), fd("c.rs", "low"), fd("d.rs", "medium")];
        let g = Graph {
            relationships: vec![crate::model::Relationship { from: "b.rs".into(), to: "a.rs".into(), kind: "uses".into(), reason: String::new() }],
            ..Default::default()
        };
        let paths = |v: Vec<&FileDiff>| v.into_iter().map(|f| f.path.clone()).collect::<Vec<_>>();
        assert_eq!(paths(review_selection(&files, Some(&g))), vec!["a.rs", "d.rs", "b.rs"]);
        // nothing rated high/medium: a handful of top files instead of none
        let low = vec![fd("x.rs", "low"), fd("y.rs", "low")];
        assert_eq!(review_selection(&low, None).len(), 2);
    }

    #[test]
    fn eligibility() {
        let mut f = fd("a.rs", "high");
        assert!(eligible(&f));
        f.noise_ratio = 1.0;
        assert!(!eligible(&f));
        f.noise_ratio = 0.0;
        f.status = FileStatus::Deleted;
        assert!(!eligible(&f));
        assert!(estimate_full_chars(&fd("a.rs", "low")) > 0);
    }

    #[tokio::test]
    async fn fetch_paths_reports_failures_and_stops_after_a_rate_limit() {
        let paths: Vec<String> = ["a", "b", "c", "d"].iter().map(|s| s.to_string()).collect();
        let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let c2 = calls.clone();
        // one at a time; the second request is rate limited, so c and d are never asked for
        let (got, rep, missing) = fetch_paths(paths.clone(), 1, move |p| {
            let n = c2.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            async move {
                if n == 0 {
                    Ok(format!("content of {p}"))
                } else {
                    Err(anyhow::anyhow!("Bitbucket rate limit hit (HTTP 429)"))
                }
            }
        })
        .await;
        assert_eq!(got, vec![("a".to_string(), "content of a".to_string())]);
        assert_eq!((rep.fetched, rep.failed), (1, 3));
        assert!(rep.reason.contains("rate limit"), "{}", rep.reason);
        assert_eq!(missing.len(), 3, "every file without content is reported with a reason: {missing:?}");
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 4, "futures are created up front but only the first two ran");
        // ordinary failures do not stop the others
        let (got, rep, missing2) = fetch_paths(paths, 8, |p| async move { if p == "b" { Err(anyhow::anyhow!("404")) } else { Ok(p) } }).await;
        assert_eq!(got.iter().map(|(p, _)| p.as_str()).collect::<Vec<_>>(), ["a", "c", "d"]);
        assert_eq!((rep.fetched, rep.failed, rep.reason.as_str()), (3, 1, "404"));
        assert_eq!(missing2, vec![("b".to_string(), "404".to_string())]);
    }

    #[test]
    fn context_limits_are_small_for_unauthenticated_bitbucket() {
        let bb = PrRef::Bitbucket { workspace: "w".into(), repo: "r".into(), id: 1 };
        let gh = PrRef::GitHub { owner: "o".into(), repo: "r".into(), number: 1 };
        assert_eq!(provider::context_limits(&bb, false, 8, 40), (1, 5));
        assert_eq!(provider::context_limits(&bb, true, 8, 40), (8, 40));
        assert_eq!(provider::context_limits(&gh, false, 8, 40), (8, 40));
    }
}
