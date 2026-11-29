//! Deterministic review helpers (no AI): noise detection on hunks, change fingerprints for the
//! "review once" patterns, and the untested-change marker. Pure functions, unit tested.

use crate::analyze::guess_kind;
use crate::model::*;
use regex::Regex;
use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

fn norm(s: &str) -> String {
    s.chars().filter(|c| !c.is_whitespace()).collect()
}

fn token_re() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r"[A-Za-z0-9_$]+|[^A-Za-z0-9_$\s]").unwrap())
}

fn is_ident(t: &str) -> bool {
    t.chars().next().map(|c| c.is_ascii_alphabetic() || c == '_' || c == '$').unwrap_or(false)
}

fn tokens(s: &str) -> Vec<&str> {
    token_re().find_iter(s).map(|m| m.as_str()).collect()
}

/// Changed (non-blank) lines of a hunk as (index into hunk.lines, kind, text).
fn changed(h: &Hunk) -> Vec<(usize, LineKind, &str)> {
    h.lines
        .iter()
        .enumerate()
        .filter(|(_, l)| l.kind != LineKind::Context)
        .map(|(i, l)| (i, l.kind, l.text.as_str()))
        .collect()
}

/// If every del/add pair differs only by one and the same identifier substitution, return (old, new, count).
fn rename_of(dels: &[&str], adds: &[&str]) -> Option<(String, String, usize)> {
    if dels.is_empty() || dels.len() != adds.len() {
        return None;
    }
    let mut pair: Option<(String, String)> = None;
    let mut count = 0usize;
    for (d, a) in dels.iter().zip(adds) {
        let (td, ta) = (tokens(d), tokens(a));
        if td.len() != ta.len() {
            return None;
        }
        for (x, y) in td.iter().zip(&ta) {
            if x == y {
                continue;
            }
            if !is_ident(x) || !is_ident(y) {
                return None;
            }
            match &pair {
                None => pair = Some((x.to_string(), y.to_string())),
                Some((px, py)) if px == x && py == y => {}
                _ => return None,
            }
            count += 1;
        }
    }
    pair.map(|(a, b)| (a, b, count))
}

/// A maximal run (>= 3 non-blank lines) of consecutive deleted or added lines inside one hunk.
struct Run {
    file: usize,
    hunk: usize,
    del: bool,
    /// (normalized text, line number on its own side, index into hunk.lines)
    lines: Vec<(String, u32, usize)>,
}

fn collect_runs(files: &[FileDiff]) -> Vec<Run> {
    let mut runs = Vec::new();
    for (fi, f) in files.iter().enumerate() {
        for (hi, h) in f.hunks.iter().enumerate() {
            let mut cur: Option<Run> = None;
            let flush = |cur: &mut Option<Run>, runs: &mut Vec<Run>| {
                if let Some(r) = cur.take() {
                    if r.lines.len() >= 3 {
                        runs.push(r);
                    }
                }
            };
            for (li, l) in h.lines.iter().enumerate() {
                let del = match l.kind {
                    LineKind::Context => {
                        flush(&mut cur, &mut runs);
                        continue;
                    }
                    LineKind::Del => true,
                    LineKind::Add => false,
                };
                if cur.as_ref().map(|r| r.del != del).unwrap_or(false) {
                    flush(&mut cur, &mut runs);
                }
                let r = cur.get_or_insert(Run { file: fi, hunk: hi, del, lines: Vec::new() });
                let n = norm(&l.text);
                if !n.is_empty() {
                    r.lines.push((n, if del { l.old.unwrap_or(0) } else { l.new.unwrap_or(0) }, li));
                }
            }
            flush(&mut cur, &mut runs);
        }
    }
    runs
}

fn window_key(r: &Run, at: usize) -> String {
    format!("{}\0{}\0{}", r.lines[at].0, r.lines[at + 1].0, r.lines[at + 2].0)
}

/// For every run that is a contiguous subsequence of an opposite-kind run: (run index, detail).
fn moved_runs(files: &[FileDiff], runs: &[Run]) -> HashMap<usize, String> {
    let mut idx: HashMap<(bool, String), Vec<(usize, usize)>> = HashMap::new();
    for (ri, r) in runs.iter().enumerate() {
        for at in 0..=r.lines.len() - 3 {
            idx.entry((r.del, window_key(r, at))).or_default().push((ri, at));
        }
    }
    let mut out = HashMap::new();
    for (ri, r) in runs.iter().enumerate() {
        let Some(cands) = idx.get(&(!r.del, window_key(r, 0))) else { continue };
        for &(oi, off) in cands {
            let o = &runs[oi];
            if off + r.lines.len() > o.lines.len() {
                continue;
            }
            if r.lines.iter().zip(&o.lines[off..]).all(|(a, b)| a.0 == b.0) {
                let path = &files[o.file].path;
                let line = o.lines[off].1;
                let detail = if r.del { format!("moved to {path}:{line}") } else { format!("moved from {path}:{line}") };
                out.insert(ri, detail);
                break;
            }
        }
    }
    out
}

/// Annotate every hunk with `noise` and every file with `noise_ratio`.
pub fn annotate_noise(files: &mut [FileDiff]) {
    let runs = collect_runs(files);
    let moved = moved_runs(files, &runs);
    // (file, hunk) -> (covered line indexes, first detail)
    let mut cover: HashMap<(usize, usize), (HashSet<usize>, Option<String>)> = HashMap::new();
    for (ri, detail) in &moved {
        let r = &runs[*ri];
        let e = cover.entry((r.file, r.hunk)).or_default();
        e.0.extend(r.lines.iter().map(|l| l.2));
        if e.1.is_none() || r.del {
            e.1 = Some(detail.clone());
        }
    }
    for (fi, f) in files.iter_mut().enumerate() {
        let (mut noisy, mut total) = (0usize, 0usize);
        for (hi, h) in f.hunks.iter_mut().enumerate() {
            h.noise = None;
            let ch = changed(h);
            total += ch.len();
            if ch.is_empty() {
                continue;
            }
            let dels: Vec<&str> = ch.iter().filter(|c| c.1 == LineKind::Del).map(|c| c.2).collect();
            let adds: Vec<&str> = ch.iter().filter(|c| c.1 == LineKind::Add).map(|c| c.2).collect();
            let nd: Vec<String> = dels.iter().map(|s| norm(s)).filter(|s| !s.is_empty()).collect();
            let na: Vec<String> = adds.iter().map(|s| norm(s)).filter(|s| !s.is_empty()).collect();
            let rd: Vec<&str> = dels.iter().copied().filter(|s| !norm(s).is_empty()).collect();
            let ra: Vec<&str> = adds.iter().copied().filter(|s| !norm(s).is_empty()).collect();
            let noise = if nd == na {
                if rd == ra && !rd.is_empty() {
                    Some(Noise { kind: "moved".into(), detail: "reordered within the hunk".into() })
                } else {
                    Some(Noise { kind: "whitespace".into(), detail: "whitespace-only change".into() })
                }
            } else if let Some((a, b, n)) = rename_of(&rd, &ra) {
                Some(Noise { kind: "rename".into(), detail: format!("{a} \u{2192} {b} \u{00d7}{n}") })
            } else if let Some((covered, detail)) = cover.get(&(fi, hi)) {
                let all = ch.iter().all(|(i, _, t)| norm(t).is_empty() || covered.contains(i));
                if all {
                    Some(Noise { kind: "moved".into(), detail: detail.clone().unwrap_or_default() })
                } else {
                    None
                }
            } else {
                None
            };
            if noise.is_some() {
                noisy += ch.len();
            }
            h.noise = noise;
        }
        f.noise_ratio = if total == 0 { 0.0 } else { ((noisy as f64 / total as f64) * 1000.0).round() / 1000.0 };
    }
}

// ---------------------------------------------------------------- patterns

/// The set of normalized changed lines of a file (rename hunks contribute their token pair).
pub fn fingerprint(f: &FileDiff) -> Vec<String> {
    let mut set: HashSet<String> = HashSet::new();
    for h in &f.hunks {
        match &h.noise {
            Some(n) if n.kind == "rename" => {
                set.insert(format!("R:{}", n.detail.split(" \u{00d7}").next().unwrap_or("")));
            }
            Some(_) => {}
            None => {
                for l in &h.lines {
                    let n = norm(&l.text);
                    if n.is_empty() {
                        continue;
                    }
                    match l.kind {
                        LineKind::Add => {
                            set.insert(format!("+{n}"));
                        }
                        LineKind::Del => {
                            set.insert(format!("-{n}"));
                        }
                        LineKind::Context => {}
                    }
                }
            }
        }
    }
    let mut v: Vec<String> = set.into_iter().collect();
    v.sort();
    v
}

fn jaccard(a: &[String], b: &[String]) -> f64 {
    let (lo, hi) = if a.len() < b.len() { (a.len(), b.len()) } else { (b.len(), a.len()) };
    if hi == 0 || (lo as f64) / (hi as f64) < 0.8 {
        return 0.0;
    }
    let sb: HashSet<&String> = b.iter().collect();
    let inter = a.iter().filter(|x| sb.contains(x)).count();
    inter as f64 / (a.len() + b.len() - inter) as f64
}

/// Cluster files that carry (nearly) the same change. Needs noise already annotated.
pub fn find_patterns(files: &[FileDiff]) -> Vec<Pattern> {
    let mut by_fp: Vec<(Vec<String>, Vec<usize>)> = Vec::new();
    let mut seen: HashMap<Vec<String>, usize> = HashMap::new();
    for (i, f) in files.iter().enumerate() {
        let kind = f.analysis.as_ref().map(|a| a.kind.as_str()).unwrap_or("");
        if f.binary || f.truncated || matches!(kind, "generated" | "asset") {
            continue;
        }
        let fp = fingerprint(f);
        if fp.is_empty() {
            continue;
        }
        match seen.get(&fp) {
            Some(&g) => by_fp[g].1.push(i),
            None => {
                seen.insert(fp.clone(), by_fp.len());
                by_fp.push((fp, vec![i]));
            }
        }
    }
    // Biggest identical groups first so they become cluster representatives.
    by_fp.sort_by(|a, b| b.1.len().cmp(&a.1.len()).then(a.1[0].cmp(&b.1[0])));
    struct Cluster {
        rep: Vec<String>,
        rep_members: Vec<usize>,
        others: Vec<usize>,
    }
    let mut clusters: Vec<Cluster> = Vec::new();
    for (fp, members) in by_fp {
        if let Some(c) = clusters.iter_mut().find(|c| jaccard(&c.rep, &fp) >= 0.8) {
            c.others.extend(members);
        } else {
            clusters.push(Cluster { rep: fp, rep_members: members, others: Vec::new() });
        }
    }
    let mut out: Vec<Pattern> = clusters
        .into_iter()
        .filter(|c| c.rep_members.len() + c.others.len() >= 3)
        .map(|c| {
            let mut all: Vec<usize> = c.rep_members.iter().chain(&c.others).copied().collect();
            all.sort_unstable();
            let exemplar = files[*c.rep_members.iter().min().unwrap()].path.clone();
            let mut outliers: Vec<usize> = c.others.clone();
            outliers.sort_unstable();
            let n = all.len();
            Pattern {
                id: String::new(),
                label: format!("Same change in {n} files"),
                files: all.iter().map(|&i| files[i].path.clone()).collect(),
                exemplar,
                outliers: outliers.iter().map(|&i| files[i].path.clone()).collect(),
            }
        })
        .collect();
    out.sort_by(|a, b| b.files.len().cmp(&a.files.len()).then(a.exemplar.cmp(&b.exemplar)));
    for (i, p) in out.iter_mut().enumerate() {
        p.id = format!("p{}", i + 1);
    }
    out
}

// ---------------------------------------------------------------- untested

fn file_name(p: &str) -> &str {
    p.rsplit('/').next().unwrap_or(p)
}

fn stem(path: &str) -> String {
    let n = file_name(path);
    let s = match n.rsplit_once('.') {
        Some((s, _)) if !s.is_empty() => s,
        _ => n,
    }
    .to_ascii_lowercase();
    if matches!(s.as_str(), "index" | "mod" | "main" | "lib" | "__init__") {
        if let Some(parent) = path.rsplit('/').nth(1) {
            return parent.to_ascii_lowercase();
        }
    }
    s
}

/// `kind: code` files with no `tests` relationship and no test file in the PR named after them.
pub fn mark_untested(files: &mut [FileDiff], rels: &[Relationship]) {
    let tested: HashSet<&str> =
        rels.iter().filter(|r| r.kind == "tests").flat_map(|r| [r.from.as_str(), r.to.as_str()]).collect();
    let is_test = |f: &FileDiff| match &f.analysis {
        Some(a) if a.kind == "test" => true,
        _ => guess_kind(&f.path) == "test",
    };
    let test_names: Vec<String> =
        files.iter().filter(|f| is_test(f)).map(|f| file_name(&f.path).to_ascii_lowercase()).collect();
    let flags: Vec<bool> = files
        .iter()
        .map(|f| {
            let code = f.analysis.as_ref().map(|a| a.kind == "code").unwrap_or(false);
            if !code || f.status == FileStatus::Deleted || f.additions + f.deletions == 0 || tested.contains(f.path.as_str()) {
                return false;
            }
            let st = stem(&f.path);
            !(st.len() >= 2 && test_names.iter().any(|n| n.contains(&st)))
        })
        .collect();
    for (f, u) in files.iter_mut().zip(flags) {
        f.untested = u;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diff::parse_unified;

    fn diff(path: &str, body: &str) -> String {
        format!("diff --git a/{path} b/{path}\n--- a/{path}\n+++ b/{path}\n{body}")
    }

    fn noise_of(text: &str) -> Vec<Option<Noise>> {
        let mut files = parse_unified(text);
        annotate_noise(&mut files);
        files.iter().flat_map(|f| f.hunks.iter().map(|h| h.noise.clone())).collect()
    }

    #[test]
    fn whitespace_hunks() {
        let t = diff("a.rs", "@@ -1,2 +1,2 @@\n-fn  a() {}\n-let x=1;\n+fn a() {}\n+let x = 1;\n");
        let n = noise_of(&t);
        assert_eq!(n[0].as_ref().unwrap().kind, "whitespace");
        // a real change is not noise
        let t = diff("a.rs", "@@ -1 +1 @@\n-let x = 1;\n+let x = 2;\n");
        assert_eq!(noise_of(&t)[0], None);
        // blank lines only
        let t = diff("a.rs", "@@ -1,2 +1,3 @@\n a\n+\n b\n");
        assert_eq!(noise_of(&t)[0].as_ref().unwrap().kind, "whitespace");
    }

    #[test]
    fn rename_hunks() {
        let t = diff("a.rs", "@@ -1,3 +1,3 @@\n-let foo = 1;\n-use(foo);\n-foo.run();\n+let bar = 1;\n+use(bar);\n+bar.run();\n");
        let n = noise_of(&t)[0].clone().unwrap();
        assert_eq!(n.kind, "rename");
        assert_eq!(n.detail, "foo \u{2192} bar \u{00d7}3");
        // two different substitutions: not a rename
        let t = diff("a.rs", "@@ -1,2 +1,2 @@\n-let foo = 1;\n-let baz = 2;\n+let bar = 1;\n+let qux = 2;\n");
        assert_eq!(noise_of(&t)[0], None);
        // number change is not a rename
        let t = diff("a.rs", "@@ -1 +1 @@\n-version 1.2.3\n+version 1.2.4\n");
        assert_eq!(noise_of(&t)[0], None);
    }

    #[test]
    fn moved_across_files() {
        let block = ["fn one() {}", "fn two() {}", "fn three() {}"];
        let del: String = block.iter().map(|l| format!("-{l}\n")).collect();
        let add: String = block.iter().map(|l| format!("+{l}\n")).collect();
        let t = format!(
            "{}{}",
            diff("old.rs", &format!("@@ -10,3 +10,0 @@\n{del}")),
            diff("new.rs", &format!("@@ -0,0 +5,3 @@\n{add}"))
        );
        let mut files = parse_unified(&t);
        annotate_noise(&mut files);
        let a = files[0].hunks[0].noise.clone().unwrap();
        let b = files[1].hunks[0].noise.clone().unwrap();
        assert_eq!((a.kind.as_str(), a.detail.as_str()), ("moved", "moved to new.rs:5"));
        assert_eq!((b.kind.as_str(), b.detail.as_str()), ("moved", "moved from old.rs:10"));
        assert_eq!(files[0].noise_ratio, 1.0);
        // two lines are too few to be called a move
        let t = format!(
            "{}{}",
            diff("old.rs", "@@ -10,2 +10,0 @@\n-fn one() {}\n-fn two() {}\n"),
            diff("new.rs", "@@ -0,0 +5,2 @@\n+fn one() {}\n+fn two() {}\n")
        );
        let mut files = parse_unified(&t);
        annotate_noise(&mut files);
        assert!(files[0].hunks[0].noise.is_none());
        assert_eq!(files[0].noise_ratio, 0.0);
    }

    #[test]
    fn noise_ratio_partial() {
        let t = diff(
            "a.rs",
            "@@ -1 +1 @@\n-a  b\n+a b\n@@ -20,2 +20,2 @@\n-real();\n-change();\n+real2();\n+change2();\n",
        );
        let mut files = parse_unified(&t);
        annotate_noise(&mut files);
        assert!(files[0].hunks[0].noise.is_some());
        assert!(files[0].hunks[1].noise.is_none());
        assert!((files[0].noise_ratio - 0.333).abs() < 1e-9);
    }

    fn many(paths: &[&str], body: &str) -> Vec<FileDiff> {
        let t: String = paths.iter().map(|p| diff(p, body)).collect();
        let mut files = parse_unified(&t);
        annotate_noise(&mut files);
        files
    }

    #[test]
    fn patterns_cluster_identical_changes() {
        let body = "@@ -1 +1,2 @@\n a\n+use crate::log;\n";
        let mut files = many(&["a.rs", "b.rs", "c.rs", "d.rs"], body);
        // one outlier with an extra changed line
        files.extend(many(&["e.rs"], "@@ -1 +1,3 @@\n a\n+use crate::log;\n+use crate::extra;\n"));
        // an unrelated file
        files.extend(many(&["z.rs"], "@@ -1 +1 @@\n-x\n+y\n"));
        let ps = find_patterns(&files);
        assert_eq!(ps.len(), 1);
        assert_eq!(ps[0].id, "p1");
        assert_eq!(ps[0].files.len(), 4);
        assert_eq!(ps[0].exemplar, "a.rs");
        assert!(!ps[0].files.contains(&"z.rs".to_string()));
        // Jaccard of {1 line} vs {2 lines} is 0.5: the outlier is not clustered
        assert!(!ps[0].files.contains(&"e.rs".to_string()));
    }

    #[test]
    fn patterns_outliers_within_cluster() {
        // 5 shared lines in 4 files, one file with one extra line: jaccard 5/6 = 0.83
        let shared: String = (0..5).map(|i| format!("+line{i}\n")).collect();
        let body = format!("@@ -1 +1,6 @@\n a\n{shared}");
        let mut files = many(&["a.rs", "b.rs", "c.rs"], &body);
        files.extend(many(&["d.rs"], &format!("@@ -1 +1,7 @@\n a\n{shared}+extra\n")));
        let ps = find_patterns(&files);
        assert_eq!(ps.len(), 1);
        assert_eq!(ps[0].files, vec!["a.rs", "b.rs", "c.rs", "d.rs"]);
        assert_eq!(ps[0].outliers, vec!["d.rs"]);
    }

    #[test]
    fn rename_patterns_share_token_pair() {
        let a = "@@ -1,2 +1,2 @@\n-let foo = 1;\n-foo.x();\n+let bar = 1;\n+bar.x();\n";
        let b = "@@ -1 +1 @@\n-foo()\n+bar()\n";
        let mut files = many(&["a.rs"], a);
        files.extend(many(&["b.rs", "c.rs"], b));
        let ps = find_patterns(&files);
        assert_eq!(ps.len(), 1);
        assert_eq!(ps[0].files.len(), 3);
    }

    fn analysed(files: &mut [FileDiff], kinds: &[&str]) {
        for (f, k) in files.iter_mut().zip(kinds) {
            f.analysis = Some(Analysis { kind: (*k).into(), ..Default::default() });
        }
    }

    #[test]
    fn untested_marker() {
        let body = "@@ -1 +1 @@\n-x\n+y\n";
        let mut files = many(&["src/auth.rs", "src/db.rs", "tests/auth_test.rs", "src/util/mod.rs", "src/readme.md", "src/api.rs"], body);
        analysed(&mut files, &["code", "code", "test", "code", "docs", "code"]);
        let rels = vec![Relationship { from: "tests/auth_test.rs".into(), to: "src/api.rs".into(), kind: "tests".into(), reason: String::new() }];
        mark_untested(&mut files, &rels);
        let flags: Vec<(&str, bool)> = files.iter().map(|f| (f.path.as_str(), f.untested)).collect();
        assert_eq!(
            flags,
            vec![
                ("src/auth.rs", false), // test file named after it
                ("src/db.rs", true),
                ("tests/auth_test.rs", false),
                ("src/util/mod.rs", true), // stem is the directory: util
                ("src/readme.md", false),
                ("src/api.rs", false) // tests relationship
            ]
        );
    }
}
