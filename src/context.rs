//! Full new-side file content at the PR head, given to the reviewers (and `ask`) so they can check claims about
//! code outside the diff. Fetched through the provider, concurrently, with timeouts; failures are never fatal.

use crate::model::{FileDiff, FileStatus, Graph, Hunk, ReviewContext};
use crate::provider;
use crate::url::PrRef;
use std::collections::HashMap;
use std::fmt::Write as _;
use std::sync::Arc;

/// Characters of file context in one review prompt.
pub const TOTAL_BUDGET: usize = 120_000;
/// Characters of one file; a bigger file is shown as windows around its hunks.
pub const PER_FILE: usize = 30_000;
/// A file with more lines than this is shown as windows around its hunks even if it would fit in `PER_FILE`.
pub const WHOLE_FILE_MAX_LINES: usize = 400;
/// Lines of context around each hunk when a file is too large.
pub const WINDOW: u32 = 80;
/// Never fetch more files than this (highest risk first).
const MAX_FILES: usize = 40;
/// Files bigger than this are not kept at all.
const MAX_FETCH_CHARS: usize = 600_000;
const CONCURRENCY: usize = 8;

/// Head content of the changed files, ordered by review priority (high risk first).
#[derive(Default, Debug)]
pub struct FileContext {
    pub files: Vec<(String, String)>,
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

/// Expected characters of the file-context section of a review prompt, without fetching anything: per selected
/// file the windowed lines (see [`estimate_lines`], about 45 characters per line), capped like the real rendering.
pub fn estimate_chars(files: &[FileDiff], graph: Option<&Graph>) -> usize {
    let total: usize = review_selection(files, graph).into_iter().take(MAX_FILES).map(|f| (estimate_lines(&f.hunks) * 45).min(PER_FILE)).sum();
    total.min(TOTAL_BUDGET)
}

fn usable(content: &str) -> bool {
    content.len() <= MAX_FETCH_CHARS && !content.contains('\0')
}

/// Fetch the head content of changed files: every eligible file (`graph == None`, used by `digest --out`) or the
/// [`review_selection`], from `head_repo` (the fork of a fork PR; empty = the PR's repository). Never fails:
/// unreadable files are skipped and counted in the returned [`ReviewContext`].
pub async fn fetch(r: &PrRef, head_repo: &str, head_sha: &str, files: &[FileDiff], graph: Option<&Graph>) -> (FileContext, ReviewContext) {
    if !provider::is_hex_sha(head_sha) {
        return (FileContext::default(), ReviewContext::default());
    }
    let (parallel, max_files) = provider::context_limits(r, provider::bitbucket::has_credentials(), CONCURRENCY, MAX_FILES);
    let order: Vec<String> = match graph {
        Some(_) => review_selection(files, graph),
        None => priority(files),
    }
    .into_iter()
    .take(max_files)
    .map(|f| f.path.clone())
    .collect();
    let (r, repo, sha) = (r.clone(), head_repo.to_string(), head_sha.to_string());
    let (got, report) = fetch_paths(order, parallel, move |path| {
        let (r, repo, sha) = (r.clone(), repo.clone(), sha.clone());
        async move { provider::fetch_file(&r, &repo, &sha, &path).await }
    })
    .await;
    eprintln!(
        "vpr: [context] fetched {} of {} head file{}{}",
        report.fetched,
        report.fetched + report.failed,
        if report.fetched + report.failed == 1 { "" } else { "s" },
        if report.failed > 0 { format!(" ({} failed: {})", report.failed, report.reason) } else { String::new() }
    );
    (FileContext { files: got }, report)
}

/// Fetch `paths` (at most `parallel` at a time) through `get`; the result keeps `paths` order. After a rate-limit error
/// the remaining files are not requested (they count as failed). Unusable content (huge, binary) is skipped silently.
pub async fn fetch_paths<F, Fut>(paths: Vec<String>, parallel: usize, get: F) -> (Vec<(String, String)>, ReviewContext)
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
    let mut report = ReviewContext::default();
    let note = |reason: String, report: &mut ReviewContext| {
        report.failed += 1;
        if report.reason.is_empty() {
            report.reason = reason.chars().take(240).collect();
        }
    };
    while let Some(j) = set.join_next().await {
        match j {
            Ok((path, Ok(c))) if usable(&c) => {
                got.insert(path, c);
                report.fetched += 1;
            }
            Ok((_, Ok(_))) => {}
            Ok((_, Err(e))) => {
                // The skipped ones are a consequence; keep the real first cause as the reason.
                let m = format!("{e:#}");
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
    (files, report)
}

fn numbered(lines: &[&str], from: u32, to: u32, out: &mut String) {
    for n in from..=to {
        if let Some(l) = lines.get(n as usize - 1) {
            let _ = writeln!(out, "{n:>5}  {l}");
        }
    }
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
        numbered(&lines, a, b, &mut out);
        prev_end = b;
    }
    if prev_end < total && out.len() < cap {
        let _ = writeln!(out, "      ... (lines {}-{} not shown)", prev_end + 1, total);
    }
    (out, true)
}

/// The "Full file context (at head)" prompt section, within `budget` characters. Empty without context.
pub fn render_section(ctx: &FileContext, files: &[FileDiff], budget: usize) -> String {
    if ctx.files.is_empty() {
        return String::new();
    }
    let mut s = String::from(
        "\n## Full file context (at head)\nThe current (new-side) content of changed files, with line numbers. Use it to check claims that depend on \
         code outside the diff. Files that are too large show only the lines around the changed hunks.\n",
    );
    let mut remaining = budget.saturating_sub(s.len());
    let mut omitted: Vec<&str> = Vec::new();
    for (path, content) in &ctx.files {
        let Some(f) = files.iter().find(|f| &f.path == path) else { continue };
        let cap = PER_FILE.min(remaining.saturating_sub(300));
        if cap < 1_000 {
            omitted.push(path);
            continue;
        }
        let hunks: Vec<&Hunk> = f.hunks.iter().collect();
        let (body, windowed) = render_file(content, &hunks, cap);
        let block = format!("\n=== {path}{}\n{body}", if windowed { " (excerpts: +-80 lines around each changed hunk)" } else { " (full file)" });
        remaining = remaining.saturating_sub(block.len());
        s.push_str(&block);
    }
    if !omitted.is_empty() {
        let _ = writeln!(s, "\n[Full content omitted because of the size budget: {}]", omitted.join(", "));
    }
    s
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
    fn estimate_is_capped() {
        let files: Vec<FileDiff> = (0..30).map(|i| fd(&format!("f{i}.rs"), "high")).collect();
        let e = estimate_chars(&files, None);
        assert!(e > 0 && e <= TOTAL_BUDGET, "{e}");
        assert_eq!(estimate_chars(&[], None), 0);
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
        let files = vec![fd("tiny.rs", "high")];
        assert!(estimate_chars(&files, None) < 3_000, "{}", estimate_chars(&files, None));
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
    fn section_respects_budget() {
        let big: String = (1..=5000).map(|i| format!("line number {i} with some padding\n")).collect();
        let mut f = FileDiff {
            path: "a.rs".into(),
            old_path: None,
            status: FileStatus::Modified,
            additions: 1,
            deletions: 0,
            binary: false,
            hunks: vec![hunk(100, 2)],
            truncated: false,
            analysis: None,
            noise_ratio: 0.0,
            untested: false,
            note: String::new(),
            hint: String::new(),
        };
        let ctx = FileContext { files: vec![("a.rs".into(), big)] };
        let s = render_section(&ctx, std::slice::from_ref(&f), 20_000);
        assert!(s.len() < 21_000 && s.contains("excerpts"), "{}", s.len());
        assert!(render_section(&FileContext::default(), std::slice::from_ref(&f), 100).is_empty());
        f.noise_ratio = 1.0;
        assert!(!eligible(&f));
        f.noise_ratio = 0.0;
        f.status = FileStatus::Deleted;
        assert!(!eligible(&f));
    }

    #[tokio::test]
    async fn fetch_paths_reports_failures_and_stops_after_a_rate_limit() {
        let paths: Vec<String> = ["a", "b", "c", "d"].iter().map(|s| s.to_string()).collect();
        let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let c2 = calls.clone();
        // one at a time; the second request is rate limited, so c and d are never asked for
        let (got, rep) = fetch_paths(paths.clone(), 1, move |p| {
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
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 4, "futures are created up front but only the first two ran");
        // ordinary failures do not stop the others
        let (got, rep) = fetch_paths(paths, 8, |p| async move { if p == "b" { Err(anyhow::anyhow!("404")) } else { Ok(p) } }).await;
        assert_eq!(got.iter().map(|(p, _)| p.as_str()).collect::<Vec<_>>(), ["a", "c", "d"]);
        assert_eq!((rep.fetched, rep.failed, rep.reason.as_str()), (3, 1, "404"));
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
