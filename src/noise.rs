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

fn window_hash(r: &Run, at: usize) -> Option<u64> {
    use std::hash::{Hash, Hasher};
    let w = [&r.lines[at].0, &r.lines[at + 1].0, &r.lines[at + 2].0];
    // Trivial windows (braces, one line repeated) say nothing about a move.
    let len: usize = w.iter().map(|x| x.len()).sum();
    if len < 20 || (w[0] == w[1] && w[1] == w[2]) {
        return None;
    }
    let mut h = std::collections::hash_map::DefaultHasher::new();
    for x in w {
        x.hash(&mut h);
        0u8.hash(&mut h);
    }
    Some(h.finish())
}

/// Where a covered line went to / came from.
#[derive(Clone, Copy)]
struct Src {
    /// true when this line is a deletion (so the code moved TO `file`)
    del: bool,
    file: usize,
    line: u32,
}

/// Per-line coverage: a changed line is "moved" when any 3-line window (normalized text) containing it
/// occurs on the opposite side anywhere in the PR. Keyed by (file, hunk, index into hunk.lines).
fn moved_lines(runs: &[Run]) -> HashMap<(usize, usize, usize), Src> {
    // first occurrence of each window per side: hash -> (file, first line number)
    let mut idx: [HashMap<u64, (usize, u32)>; 2] = [HashMap::new(), HashMap::new()];
    for r in runs {
        for at in 0..=r.lines.len() - 3 {
            if let Some(h) = window_hash(r, at) {
                idx[r.del as usize].entry(h).or_insert((r.file, r.lines[at].1));
            }
        }
    }
    let mut out = HashMap::new();
    for r in runs {
        for at in 0..=r.lines.len() - 3 {
            let Some(h) = window_hash(r, at) else { continue };
            let Some(&(file, line)) = idx[!r.del as usize].get(&h) else { continue };
            for k in 0..3 {
                out.entry((r.file, r.hunk, r.lines[at + k].2)).or_insert(Src { del: r.del, file, line });
            }
        }
    }
    out
}

// ---------------------------------------------------------------- substitutions

#[derive(Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Debug)]
struct Sub {
    from: String,
    to: String,
}

impl Sub {
    fn show(&self) -> String {
        format!("{} \u{2192} {}", self.from, self.to)
    }
}

enum Pairing {
    Identical,
    Sub(Sub),
    No,
}

fn spans(s: &str) -> Vec<(usize, usize)> {
    token_re().find_iter(s).map(|m| (m.start(), m.end())).collect()
}

/// Token-level substitution between two lines: trim the common token prefix and suffix; what is left
/// on each side is the substitution. Needs at least one shared token and non-empty, short remainders.
fn sub_of(d: &str, a: &str) -> Pairing {
    let (td, ta) = (spans(d), spans(a));
    let tok = |s: &str, sp: (usize, usize)| -> String { s[sp.0..sp.1].to_string() };
    let mut p = 0;
    while p < td.len() && p < ta.len() && tok(d, td[p]) == tok(a, ta[p]) {
        p += 1;
    }
    let mut q = 0;
    while q < td.len() - p && q < ta.len() - p && tok(d, td[td.len() - 1 - q]) == tok(a, ta[ta.len() - 1 - q]) {
        q += 1;
    }
    let (dm, am) = (&td[p..td.len() - q], &ta[p..ta.len() - q]);
    if dm.is_empty() && am.is_empty() {
        return Pairing::Identical;
    }
    if dm.is_empty() || am.is_empty() || p + q == 0 {
        return Pairing::No;
    }
    let mut de = dm.last().unwrap().1;
    let mut ae = am.last().unwrap().1;
    // `context.Background()` rather than `context.Background`: absorb an identical `()` that follows.
    let dt = &td[td.len() - q..];
    if q >= 2 && tok(d, dt[0]) == "(" && tok(d, dt[1]) == ")" {
        let (la, lb) = (tok(d, *dm.last().unwrap()), tok(a, *am.last().unwrap()));
        if is_ident(&la) && is_ident(&lb) {
            de = dt[1].1;
            ae = ta[ta.len() - q + 1].1;
        }
    }
    let from = d[dm[0].0..de].to_string();
    let to = a[am[0].0..ae].to_string();
    if from.len() > 80 || to.len() > 80 || from.len() + to.len() < 3 {
        return Pairing::No;
    }
    Pairing::Sub(Sub { from, to })
}

/// Pair deleted with added lines inside each change block (monotone, short look-ahead) and return
/// (del index, add index, substitution) for the pairs that are a substitution.
fn pair_hunk(h: &Hunk) -> Vec<(usize, usize, Sub)> {
    let l = &h.lines;
    let mut out = Vec::new();
    let mut i = 0;
    while i < l.len() {
        if l[i].kind == LineKind::Context {
            i += 1;
            continue;
        }
        let mut dels = Vec::new();
        while i < l.len() && l[i].kind == LineKind::Del {
            dels.push(i);
            i += 1;
        }
        let mut adds = Vec::new();
        while i < l.len() && l[i].kind == LineKind::Add {
            adds.push(i);
            i += 1;
        }
        let mut next = 0;
        for &d in &dels {
            if norm(&l[d].text).is_empty() {
                continue;
            }
            let end = (next + 8).min(adds.len());
            for j in next..end {
                if norm(&l[adds[j]].text).is_empty() {
                    continue;
                }
                match sub_of(&l[d].text, &l[adds[j]].text) {
                    Pairing::Sub(s) => {
                        out.push((d, adds[j], s));
                        next = j + 1;
                        break;
                    }
                    Pairing::Identical => {
                        next = j + 1;
                        break;
                    }
                    Pairing::No => {}
                }
            }
        }
    }
    out
}

fn eligible(f: &FileDiff) -> bool {
    let kind = f.analysis.as_ref().map(|a| a.kind.as_str()).unwrap_or("");
    !(f.binary || f.truncated || matches!(kind, "generated" | "asset"))
}

/// Substitution analysis of one file.
struct FileSubs {
    /// (hunk, del index, add index, substitution)
    pairs: Vec<(usize, usize, usize, Sub)>,
    /// Substitutions that together explain >= 80% of the paired lines (at most 3, biggest first).
    qualifying: Vec<Sub>,
}

fn file_subs(f: &FileDiff) -> FileSubs {
    let mut pairs = Vec::new();
    for (hi, h) in f.hunks.iter().enumerate() {
        for (d, a, s) in pair_hunk(h) {
            pairs.push((hi, d, a, s));
        }
    }
    let mut counts: HashMap<&Sub, usize> = HashMap::new();
    for p in &pairs {
        *counts.entry(&p.3).or_default() += 1;
    }
    let mut sorted: Vec<(&Sub, usize)> = counts.into_iter().collect();
    sorted.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
    let mut qualifying = Vec::new();
    let mut cum = 0;
    for (s, n) in sorted.into_iter().take(3) {
        qualifying.push(s.clone());
        cum += n;
        if cum * 5 >= pairs.len() * 4 {
            break;
        }
    }
    if pairs.is_empty() || cum * 5 < pairs.len() * 4 {
        qualifying.clear();
    }
    FileSubs { pairs, qualifying }
}

/// Per file: the shared substitution it belongs to (one shared by >= 3 files), if any.
fn assign_subs(files: &[FileDiff]) -> (Vec<Option<Sub>>, Vec<FileSubs>) {
    let subs: Vec<FileSubs> = files
        .iter()
        .map(|f| if eligible(f) { file_subs(f) } else { FileSubs { pairs: vec![], qualifying: vec![] } })
        .collect();
    let mut support: HashMap<&Sub, usize> = HashMap::new();
    for fs in &subs {
        for s in &fs.qualifying {
            *support.entry(s).or_default() += 1;
        }
    }
    let mut chosen: Vec<Option<Sub>> = subs
        .iter()
        .map(|fs| {
            // most widely shared substitution; ties go to the one with more lines in this file (listed first)
            fs.qualifying.iter().enumerate().filter(|(_, s)| support[s] >= 3).max_by(|a, b| support[a.1].cmp(&support[b.1]).then(b.0.cmp(&a.0))).map(|(_, s)| s.clone())
        })
        .collect();
    // Clusters that shrank below 3 members after files picked their best substitution are dropped.
    let mut members: HashMap<Sub, usize> = HashMap::new();
    for c in chosen.iter().flatten() {
        *members.entry(c.clone()).or_default() += 1;
    }
    for c in chosen.iter_mut() {
        if c.as_ref().map(|s| members[s] < 3).unwrap_or(false) {
            *c = None;
        }
    }
    (chosen, subs)
}

// ---------------------------------------------------------------- annotate

fn pct(n: usize, of: usize) -> usize {
    (n * 100 + of / 2).checked_div(of).unwrap_or(0)
}

fn top_paths(m: &HashMap<usize, usize>, paths: &[String]) -> String {
    let mut v: Vec<(&usize, &usize)> = m.iter().collect();
    v.sort_by(|a, b| b.1.cmp(a.1).then(a.0.cmp(b.0)));
    v.iter().take(2).map(|(i, _)| paths[**i].as_str()).collect::<Vec<_>>().join(", ")
}

/// Annotate every changed line with `noise`, every hunk with `noise` and every file with `noise_ratio`.
pub fn annotate_noise(files: &mut [FileDiff]) {
    for f in files.iter_mut() {
        f.hint.clear();
        for h in f.hunks.iter_mut() {
            h.noise = None;
            for l in h.lines.iter_mut() {
                l.noise = false;
            }
        }
    }
    let paths: Vec<String> = files.iter().map(|f| f.path.clone()).collect();
    let runs = collect_runs(files);
    let moved = moved_lines(&runs);
    drop(runs);
    let (assigned, subs) = assign_subs(files);

    for fi in 0..files.len() {
        // lines flagged as the shared rename-substitution: (hunk, line index)
        let mut renamed: HashSet<(usize, usize)> = HashSet::new();
        if let Some(sub) = &assigned[fi] {
            for (hi, d, a, s) in &subs[fi].pairs {
                if s == sub {
                    renamed.insert((*hi, *d));
                    renamed.insert((*hi, *a));
                }
            }
        }
        let f = &mut files[fi];
        let (mut noisy, mut total) = (0usize, 0usize);
        // for the AI hint: non-blank changed lines, how many are moved, and where to/from
        let (mut nb_total, mut nb_moved, mut nb_sub) = (0usize, 0usize, 0usize);
        let mut src_from: HashMap<usize, usize> = HashMap::new();
        let mut src_to: HashMap<usize, usize> = HashMap::new();
        for hi in 0..f.hunks.len() {
            let h = &mut f.hunks[hi];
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
            let idxs: Vec<usize> = ch.iter().map(|c| c.0).collect();
            let nonblank: Vec<usize> = ch.iter().filter(|c| !norm(c.2).is_empty()).map(|c| c.0).collect();
            nb_total += nonblank.len();
            let whole = if nd == na {
                if rd == ra && !rd.is_empty() {
                    Some(Noise { kind: "moved".into(), detail: "reordered within the hunk".into() })
                } else {
                    Some(Noise { kind: "whitespace".into(), detail: "whitespace-only change".into() })
                }
            } else if let Some((a, b, n)) = rename_of(&rd, &ra) {
                Some(Noise { kind: "rename".into(), detail: format!("{a} \u{2192} {b} \u{00d7}{n}") })
            } else {
                None
            };
            if let Some(n) = whole {
                for &i in &idxs {
                    h.lines[i].noise = true;
                }
                match n.kind.as_str() {
                    "moved" => nb_moved += nonblank.len(),
                    "rename" => nb_sub += nonblank.len(),
                    _ => {}
                }
                noisy += idxs.len();
                h.noise = Some(n);
                continue;
            }
            // line level: moved coverage and the shared substitution
            // (src.del, src file) -> (lines, first source line)
            let mut by_src: HashMap<(bool, usize), (usize, u32)> = HashMap::new();
            let (mut n_moved, mut n_sub) = (0usize, 0usize);
            for &i in &nonblank {
                if let Some(src) = moved.get(&(fi, hi, i)) {
                    h.lines[i].noise = true;
                    n_moved += 1;
                    let e = by_src.entry((src.del, src.file)).or_insert((0, src.line));
                    e.0 += 1;
                    *(if src.del { &mut src_to } else { &mut src_from }).entry(src.file).or_default() += 1;
                } else if renamed.contains(&(hi, i)) {
                    h.lines[i].noise = true;
                    n_sub += 1;
                }
            }
            nb_moved += n_moved;
            nb_sub += n_sub;
            // blank changed lines next to noise are noise too (keeps blocks contiguous)
            for pass in 0..2 {
                let order: Vec<usize> = if pass == 0 { idxs.clone() } else { idxs.iter().rev().copied().collect() };
                let mut prev: Option<(usize, bool)> = None;
                for i in order {
                    let adjacent = prev.map(|(p, _)| if pass == 0 { p + 1 == i } else { i + 1 == p }).unwrap_or(false);
                    if !adjacent {
                        prev = None;
                    }
                    if norm(&h.lines[i].text).is_empty() && prev.map(|p| p.1).unwrap_or(false) {
                        h.lines[i].noise = true;
                    }
                    prev = Some((i, h.lines[i].noise));
                }
            }
            let flagged = idxs.iter().filter(|&&i| h.lines[i].noise).count();
            let flagged_nb = nonblank.iter().filter(|&&i| h.lines[i].noise).count();
            if !nonblank.is_empty() && flagged_nb * 10 >= nonblank.len() * 9 {
                let n = if n_moved >= n_sub {
                    // dominant source: most lines, then lowest file index
                    let ((del, file), (_, line)) = by_src
                        .iter()
                        .max_by(|a, b| (a.1 .0).cmp(&b.1 .0).then((b.0 .1).cmp(&a.0 .1)))
                        .map(|(k, v)| (*k, *v))
                        .unwrap_or_default();
                    let path = &paths[file];
                    let detail = if del { format!("moved to {path}:{line}") } else { format!("moved from {path}:{line}") };
                    Noise { kind: "moved".into(), detail }
                } else {
                    let s = assigned[fi].as_ref().map(|s| s.show()).unwrap_or_default();
                    Noise { kind: "rename".into(), detail: format!("{s} \u{00d7}{}", n_sub.div_ceil(2).max(1)) }
                };
                noisy += idxs.len();
                h.noise = Some(n);
            } else {
                noisy += flagged;
            }
        }
        f.noise_ratio = if total == 0 { 0.0 } else { ((noisy as f64 / total as f64) * 1000.0).round() / 1000.0 };
        let mut notes: Vec<String> = Vec::new();
        if nb_total > 0 && pct(nb_moved, nb_total) >= 10 {
            let mut place = Vec::new();
            if !src_from.is_empty() {
                place.push(format!("from {}", top_paths(&src_from, &paths)));
            }
            if !src_to.is_empty() {
                place.push(format!("to {}", top_paths(&src_to, &paths)));
            }
            let place = if place.is_empty() { "within this file".to_string() } else { place.join("; ") };
            notes.push(format!(
                "{}% of this file's changes are moved code ({place}); the other end of the move is part of this PR, so do not say it cannot be verified.",
                pct(nb_moved, nb_total)
            ));
        }
        if let (Some(s), true) = (&assigned[fi], nb_total > 0 && pct(nb_sub, nb_total) >= 10) {
            notes.push(format!("{}% of this file's changes are the mechanical substitution `{}`.", pct(nb_sub, nb_total), s.show()));
        }
        f.hint = notes.join(" ");
    }
}

/// Append the shared-change hint to the files of each pattern (call after `find_patterns`).
pub fn add_pattern_hints(files: &mut [FileDiff], patterns: &[Pattern]) {
    for p in patterns {
        let what = match &p.substitution {
            Some(s) => format!("the same mechanical change (`{s}`)"),
            None => "the same change".to_string(),
        };
        for path in &p.files {
            if let Some(f) = files.iter_mut().find(|f| &f.path == path) {
                let outlier = p.outliers.contains(path);
                let line = if outlier {
                    format!("This file shares {what} with {} other files but also has other changes.", p.files.len() - 1)
                } else {
                    format!("This file is one of {} files that all carry {what}; it is mechanical and low risk unless the diff shows more.", p.files.len())
                };
                if !f.hint.is_empty() {
                    f.hint.push(' ');
                }
                f.hint.push_str(&line);
            }
        }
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
                    if n.is_empty() || l.noise {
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

/// Non-blank changed lines of a file that are not noise (what a reviewer still has to read).
fn live_lines(f: &FileDiff) -> usize {
    f.hunks
        .iter()
        .filter(|h| h.noise.is_none())
        .flat_map(|h| &h.lines)
        .filter(|l| l.kind != LineKind::Context && !l.noise && !norm(&l.text).is_empty())
        .count()
}

fn changed_nonblank(f: &FileDiff) -> usize {
    f.hunks.iter().flat_map(|h| &h.lines).filter(|l| l.kind != LineKind::Context && !norm(&l.text).is_empty()).count()
}

/// Cluster files that carry the same change: first by a shared token-level substitution, then by
/// (nearly) identical changed lines. Needs noise already annotated.
pub fn find_patterns(files: &[FileDiff]) -> Vec<Pattern> {
    let (assigned, _) = assign_subs(files);
    let mut out: Vec<Pattern> = Vec::new();

    // ---- substitution clusters (merged by identical substitution)
    let mut by_sub: HashMap<Sub, Vec<usize>> = HashMap::new();
    for (i, s) in assigned.iter().enumerate() {
        if let Some(s) = s {
            by_sub.entry(s.clone()).or_default().push(i);
        }
    }
    let mut in_sub: HashSet<usize> = HashSet::new();
    for (sub, members) in by_sub {
        // members are in file order already
        let unexplained = |i: usize| live_lines(&files[i]);
        let is_outlier = |i: usize| {
            let (live, all) = (unexplained(i), changed_nonblank(&files[i]));
            live >= 5 && live * 5 >= all
        };
        let outliers: Vec<usize> = members.iter().copied().filter(|&i| is_outlier(i)).collect();
        let exemplar = members.iter().copied().filter(|i| !outliers.contains(i)).min_by_key(|&i| (unexplained(i), i)).unwrap_or(members[0]);
        in_sub.extend(members.iter().copied());
        out.push(Pattern {
            id: String::new(),
            label: format!("Replace `{}` with `{}` in {} files", sub.from, sub.to, members.len()),
            files: members.iter().map(|&i| files[i].path.clone()).collect(),
            exemplar: files[exemplar].path.clone(),
            outliers: outliers.iter().map(|&i| files[i].path.clone()).collect(),
            substitution: Some(sub.show()),
        });
    }

    // ---- identical-line clusters for everything else
    let mut by_fp: Vec<(Vec<String>, Vec<usize>)> = Vec::new();
    let mut seen: HashMap<Vec<String>, usize> = HashMap::new();
    for (i, f) in files.iter().enumerate() {
        if !eligible(f) || in_sub.contains(&i) {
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
    for c in clusters.into_iter().filter(|c| c.rep_members.len() + c.others.len() >= 3) {
        let mut all: Vec<usize> = c.rep_members.iter().chain(&c.others).copied().collect();
        all.sort_unstable();
        let exemplar = files[*c.rep_members.iter().min().unwrap()].path.clone();
        let mut outliers: Vec<usize> = c.others.clone();
        outliers.sort_unstable();
        let n = all.len();
        out.push(Pattern {
            id: String::new(),
            label: format!("Same change in {n} files"),
            files: all.iter().map(|&i| files[i].path.clone()).collect(),
            exemplar,
            outliers: outliers.iter().map(|&i| files[i].path.clone()).collect(),
            substitution: None,
        });
    }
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
        // the directory names the module; "src" (or another layout directory) names nothing
        let dir = path.rsplit('/').skip(1).find(|d| !matches!(d.to_ascii_lowercase().as_str(), "src" | "lib" | "source" | "sources" | "app" | "pkg"));
        return dir.map(|d| d.to_ascii_lowercase()).unwrap_or_default();
    }
    s
}

/// `needle` occurs in `hay` delimited by non-identifier characters on both sides ("tree" is not in "BTreeMap").
fn has_word(hay: &str, needle: &str) -> bool {
    if needle.is_empty() {
        return false;
    }
    let id = |c: char| c.is_alphanumeric() || c == '_';
    hay.match_indices(needle).any(|(i, m)| {
        !hay[..i].chars().next_back().is_some_and(id) && !hay[i + m.len()..].chars().next().is_some_and(id)
    })
}

fn test_marker_re() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| {
        Regex::new(r"^\s*(#\[cfg\(test\)\]|#\[test\]|#\[tokio::test|mod tests\b|(describe|it|test)(\.(each|skip|only))?\(|func Test\w|def test_\w|@Test\b|class Test\w)").unwrap()
    })
}

fn is_comment(t: &str) -> bool {
    let t = t.trim_start();
    t.starts_with("//")
        || t.starts_with("/*")
        || t.starts_with('*')
        || t.starts_with("--")
        || t.starts_with("\"\"\"")
        || (t.starts_with('#') && !t.starts_with("#[") && !t.starts_with("#!") && !t.starts_with("#include") && !t.starts_with("#define"))
}

/// Added lines that are real logic: not blank, not a comment, not noise.
fn logic_additions(f: &FileDiff) -> usize {
    f.hunks
        .iter()
        .flat_map(|h| &h.lines)
        .filter(|l| l.kind == LineKind::Add && !l.noise && !norm(&l.text).is_empty() && !is_comment(&l.text))
        .count()
}

fn symbol_re() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r"\b(?:fn|func|def|function|class|struct|enum|trait|interface|type)\s+([A-Za-z_][A-Za-z0-9_]{3,})").unwrap())
}

/// Does the (added) text of the PR's test files mention this file: its path (with or without extension), its stem
/// (3+ chars) or a function / type it adds?
fn mentioned_in(test_text: &str, test_lower: &str, f: &FileDiff, st: &str) -> bool {
    if test_text.is_empty() {
        return false;
    }
    let path = f.path.to_ascii_lowercase();
    let no_ext = path.rsplit_once('.').map(|(a, _)| a.to_string()).unwrap_or_else(|| path.clone());
    if has_word(test_lower, &path) || has_word(test_lower, &no_ext) || (st.len() >= 3 && st != "src" && has_word(test_lower, st)) {
        return true;
    }
    f.hunks
        .iter()
        .flat_map(|h| &h.lines)
        .filter(|l| l.kind == LineKind::Add && !l.noise)
        .filter_map(|l| symbol_re().captures(&l.text))
        .any(|c| has_word(test_text, &c[1]))
}

const SOURCE_DIRS: &[&str] = &["src", "lib", "app", "pkg", "source", "sources", "internal", "cmd"];
const TEST_DIRS: &[&str] = &["tests", "test", "__tests__", "spec", "specs", "e2e", "integration", "testdata", "fixtures", "snapshots", "__snapshots__"];
const CONTAINER_DIRS: &[&str] = &["crates", "packages", "apps", "services", "libs", "modules", "plugins", "projects", "components"];

/// The crate / package / module tree a path belongs to, from the path alone: `crates/foo/src/a.rs` and `crates/foo/tests/b.rs`
/// are both `crates/foo`; `src/a.rs` and `tests/b.rs` are both the repository root (`""`).
pub fn package_root(path: &str) -> String {
    let segs: Vec<&str> = path.split('/').collect();
    let dirs = &segs[..segs.len().saturating_sub(1)];
    if dirs.len() >= 2 && CONTAINER_DIRS.contains(&dirs[0]) {
        return format!("{}/{}", dirs[0], dirs[1]);
    }
    if let Some(i) = dirs.iter().position(|d| SOURCE_DIRS.contains(d) || TEST_DIRS.contains(d)) {
        return dirs[..i].join("/");
    }
    dirs.first().map(|d| d.to_string()).unwrap_or_default()
}

/// Do tests in tree `t` count for code in tree `c`? The same tree, a test tree that contains the code tree (a top-level `tests/`
/// covers everything: prefer a miss over a false alarm), or a nested test tree below a non-root code tree.
fn trees_related(c: &str, t: &str) -> bool {
    t.is_empty() || c == t || c.starts_with(&format!("{t}/")) || (!c.is_empty() && t.starts_with(&format!("{c}/")))
}

/// `kind: code` files with real new logic and none of: a `tests` relationship, a changed test file in the same
/// crate/package/module tree (so "40 integration tests in the same crate exercise it" never flags), a test file
/// named after them, a test that mentions them, tests in the file itself. Conservative on purpose (a missed case is better
/// than a false alarm): noise-dominated files, members of a mechanical pattern (the exemplar excepted) and small edits are never
/// flagged. The marker means "no test change in this PR references this file".
pub fn mark_untested(files: &mut [FileDiff], rels: &[Relationship], patterns: &[Pattern]) {
    let tested: HashSet<&str> =
        rels.iter().filter(|r| r.kind == "tests").flat_map(|r| [r.from.as_str(), r.to.as_str()]).collect();
    let pattern_members: HashSet<&str> = patterns
        .iter()
        .flat_map(|p| p.files.iter().filter(|f| **f != p.exemplar).map(|f| f.as_str()))
        .collect();
    let is_test = |f: &FileDiff| match &f.analysis {
        Some(a) if a.kind == "test" => true,
        _ => guess_kind(&f.path) == "test",
    };
    let test_names: Vec<String> =
        files.iter().filter(|f| is_test(f)).map(|f| file_name(&f.path).to_ascii_lowercase()).collect();
    // added lines of all test files in the PR: a test that mentions a file's stem, path or a symbol it adds counts as covering it
    let test_text: String = files
        .iter()
        .filter(|f| is_test(f))
        .flat_map(|f| f.hunks.iter().flat_map(|h| &h.lines))
        .filter(|l| l.kind == LineKind::Add)
        .map(|l| l.text.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    let test_lower = test_text.to_ascii_lowercase();
    // trees in which this PR changes tests (snapshots and fixtures under a test directory count)
    let test_roots: Vec<String> =
        files.iter().filter(|f| is_test(f) && f.status != FileStatus::Deleted && f.additions + f.deletions > 0).map(|f| package_root(&f.path)).collect();
    let flags: Vec<bool> = files
        .iter()
        .map(|f| {
            let code = f.analysis.as_ref().map(|a| a.kind == "code").unwrap_or(false);
            if !code
                || f.status == FileStatus::Deleted
                || f.additions + f.deletions == 0
                || f.noise_ratio >= 0.8
                || tested.contains(f.path.as_str())
                || pattern_members.contains(f.path.as_str())
                || logic_additions(f) < 5
            {
                return false;
            }
            let has_own_tests = f
                .hunks
                .iter()
                .flat_map(|h| &h.lines)
                .any(|l| l.kind == LineKind::Add && test_marker_re().is_match(&l.text));
            if has_own_tests {
                return false;
            }
            let root = package_root(&f.path);
            if test_roots.iter().any(|t| trees_related(&root, t)) {
                return false;
            }
            let st = stem(&f.path);
            if st.len() >= 2 && test_names.iter().any(|n| n.contains(&st)) {
                return false;
            }
            !mentioned_in(&test_text, &test_lower, f, &st)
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
    fn lf_to_crlf_is_whitespace_noise() {
        let t = diff("a.rs", "@@ -1,2 +1,2 @@\n-let x = 1;\n-let y = 2;\n+let x = 1;\r\n+let y = 2;\r\n");
        let n = noise_of(&t);
        assert_eq!(n[0].as_ref().unwrap().kind, "whitespace");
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
    fn mentions_match_identifiers_not_substrings() {
        assert!(has_word("use crate::tree;", "tree"));
        assert!(!has_word("let m: btreemap<u8, u8>;", "tree"));
        assert!(!has_word("anything", ""));
        assert_eq!(stem("src/lib.rs"), "");
        assert_eq!(stem("crates/foo/src/main.rs"), "foo");
        assert_eq!(stem("pkg/widgets/index.ts"), "widgets");
    }

    #[test]
    fn untested_marker() {
        let body: String = format!("@@ -1 +1,8 @@\n a\n{}", (0..7).map(|i| format!("+let v{i} = compute({i});\n")).collect::<String>());
        let mut files = many(&["crates/a/src/auth.rs", "crates/b/src/db.rs", "crates/a/tests/auth_test.rs", "crates/b/src/util/mod.rs", "crates/b/src/readme.md", "crates/c/src/api.rs"], &body);
        analysed(&mut files, &["code", "code", "test", "code", "docs", "code"]);
        let rels = vec![Relationship { from: "crates/a/tests/auth_test.rs".into(), to: "crates/c/src/api.rs".into(), kind: "tests".into(), reason: String::new() }];
        mark_untested(&mut files, &rels, &[]);
        let flags: Vec<(&str, bool)> = files.iter().map(|f| (f.path.as_str(), f.untested)).collect();
        assert_eq!(
            flags,
            vec![
                ("crates/a/src/auth.rs", false), // test file named after it
                ("crates/b/src/db.rs", true),
                ("crates/a/tests/auth_test.rs", false),
                ("crates/b/src/util/mod.rs", true), // stem is the directory: util
                ("crates/b/src/readme.md", false),
                ("crates/c/src/api.rs", false) // tests relationship
            ]
        );
    }

    #[test]
    fn untested_skipped_when_tests_mention_it() {
        let logic = |extra: &str| format!("@@ -1 +1,9 @@\n a\n+{extra}\n{}", (0..7).map(|i| format!("+let v{i} = compute({i});\n")).collect::<String>());
        let mut files = many(&["crates/a/src/db.rs"], &logic("pub fn fetch_rows() {}"));
        files.extend(many(&["crates/b/src/cache.rs"], &logic("pub fn warm() {}")));
        files.extend(many(&["crates/a/tests/it.rs"], "@@ -0,0 +1,2 @@\n+use app::fetch_rows;\n+fn t() { fetch_rows(); }\n"));
        analysed(&mut files, &["code", "code", "test"]);
        mark_untested(&mut files, &[], &[]);
        assert!(!files[0].untested, "a test calls the added function");
        assert!(files[1].untested);
        let mut files = many(&["src/store/cache.rs"], &logic("pub fn warm() {}"));
        files.extend(many(&["tests/it.rs"], "@@ -0,0 +1 @@\n+let c = Cache::new(); // store/cache\n"));
        analysed(&mut files, &["code", "test"]);
        mark_untested(&mut files, &[], &[]);
        assert!(!files[0].untested, "a test mentions the stem");
    }

    #[test]
    fn tests_changed_in_the_same_tree_clear_the_marker() {
        let logic = format!("@@ -1 +1,9 @@\n a\n{}", (0..8).map(|i| format!("+let v{i} = compute({i});\n")).collect::<String>());
        let snap = "@@ -1 +1,2 @@\n a\n+rendered output\n";
        // ~40 integration snapshot tests in the same crate exercise render.rs (their names say nothing about it)
        let mut files = many(&["crates/cli/src/render.rs", "crates/other/src/x.rs", "src/root.rs"], &logic);
        for i in 0..40 {
            files.extend(many(&[&format!("crates/cli/tests/snapshots/case_{i}.snap")], snap));
        }
        files.extend(many(&["crates/cli/tests/cli.rs"], "@@ -0,0 +1,2 @@\n+fn t() {}\n+fn u() {}\n"));
        let mut kinds = vec!["code"; 3];
        kinds.extend(vec!["generated"; 40]);
        kinds.push("test");
        analysed(&mut files, &kinds);
        mark_untested(&mut files, &[], &[]);
        let flag = |p: &str| files.iter().find(|f| f.path == p).unwrap().untested;
        assert!(!flag("crates/cli/src/render.rs"), "tests changed in the same crate");
        assert!(flag("crates/other/src/x.rs"), "a different crate with no test change");
        assert!(flag("src/root.rs"), "the repository root is not inside crates/cli");
        // a changed test directory at the repository root covers everything (prefer a miss over a false alarm)
        let mut files = many(&["crates/other/src/x.rs"], &logic);
        files.extend(many(&["tests/e2e.rs"], "@@ -0,0 +1 @@\n+fn t() {}\n"));
        analysed(&mut files, &["code", "test"]);
        mark_untested(&mut files, &[], &[]);
        assert!(!files[0].untested);
        // a deleted test file is not a test change
        let mut files = many(&["crates/a/src/x.rs", "crates/a/tests/old.rs"], &logic);
        analysed(&mut files, &["code", "test"]);
        files[1].status = FileStatus::Deleted;
        mark_untested(&mut files, &[], &[]);
        assert!(files[0].untested);
        assert_eq!(package_root("crates/foo/src/a.rs"), "crates/foo");
        assert_eq!(package_root("crates/foo/tests/b.rs"), "crates/foo");
        assert_eq!(package_root("src/a.rs"), "");
        assert_eq!(package_root("web/js/a.ts"), "web");
        assert_eq!(package_root("README.md"), "");
        assert!(!trees_related("", "crates/a") && trees_related("crates/a", "") && trees_related("crates/a", "crates/a/x") && !trees_related("crates/a", "crates/ab"));
    }

    #[test]
    fn untested_is_conservative() {
        let logic = |n: usize| format!("@@ -1 +1,{} @@\n a\n{}", n + 1, (0..n).map(|i| format!("+let v{i} = compute({i});\n")).collect::<String>());
        let mut files = many(&["src/small.rs"], &logic(3)); // too few logic lines
        files.extend(many(&["src/big.rs"], &logic(8)));
        files.extend(many(&["src/own.rs"], &format!("{}+#[cfg(test)]\n+mod tests {{}}\n", logic(8).replace(",9 @@", ",11 @@"))));
        files.extend(many(&["src/cmt.rs"], &format!("@@ -1 +1,9 @@\n a\n{}", (0..8).map(|i| format!("+// comment {i}\n")).collect::<String>())));
        files.extend(many(&["src/pat1.rs", "src/pat2.rs", "src/pat3.rs"], &logic(8)));
        files.extend(many(&["src/pure_move.rs"], &logic(8)));
        analysed(&mut files, &["code"; 8]);
        files[7].noise_ratio = 1.0;
        let pats = vec![Pattern {
            id: "p1".into(),
            label: "x".into(),
            files: vec!["src/pat1.rs".into(), "src/pat2.rs".into(), "src/pat3.rs".into()],
            exemplar: "src/pat1.rs".into(),
            outliers: vec![],
            substitution: None,
        }];
        mark_untested(&mut files, &[], &pats);
        let flags: Vec<(&str, bool)> = files.iter().map(|f| (f.path.as_str(), f.untested)).collect();
        assert_eq!(
            flags,
            vec![
                ("src/small.rs", false),
                ("src/big.rs", true),
                ("src/own.rs", false), // tests in the file itself
                ("src/cmt.rs", false),
                ("src/pat1.rs", true), // exemplar still counts
                ("src/pat2.rs", false),
                ("src/pat3.rs", false),
                ("src/pure_move.rs", false)
            ]
        );
    }

    fn lines_of(prefix: char, ls: &[String]) -> String {
        ls.iter().map(|l| format!("{prefix}{l}\n")).collect()
    }

    #[test]
    fn moved_lines_are_covered_per_line() {
        // 12 moved lines inside a bigger hunk with 1 genuinely new line: >= 90% covered
        let block: Vec<String> = (0..12).map(|i| format!("    let value_{i} = compute_something({i});")).collect();
        let mut t = diff("old.rs", &format!("@@ -10,12 +10,0 @@\n{}", lines_of('-', &block)));
        // new side: the block, split by one new line in the middle, plus one new line at the end
        let mut add = lines_of('+', &block[..6]);
        add.push_str("+    brand_new_logic_here();\n");
        add.push_str(&lines_of('+', &block[6..]));
        t.push_str(&diff("new.rs", &format!("@@ -1,0 +1,13 @@\n{add}")));
        let mut files = parse_unified(&t);
        annotate_noise(&mut files);
        // deletion side: fully covered, hunk is moved
        assert_eq!(files[0].hunks[0].noise.as_ref().unwrap().kind, "moved");
        assert!(files[0].hunks[0].noise.as_ref().unwrap().detail.starts_with("moved to new.rs:"));
        assert_eq!(files[0].noise_ratio, 1.0);
        // addition side: 12 of 13 lines are covered by 3-line windows (92%): hunk noise, the new line is not noise
        let h = &files[1].hunks[0];
        assert_eq!(h.noise.as_ref().unwrap().kind, "moved");
        assert!(h.lines.iter().filter(|l| l.noise).count() >= 10);
        assert!(!h.lines[6].noise, "the new line stays visible");
        assert!(files[1].noise_ratio > 0.9);
        assert!(files[1].hint.contains("moved code (from old.rs"), "{}", files[1].hint);
    }

    #[test]
    fn partially_moved_hunk_flags_lines_only() {
        let block: Vec<String> = (0..6).map(|i| format!("    let value_{i} = compute_something({i});")).collect();
        let mut t = diff("old.rs", &format!("@@ -10,6 +10,0 @@\n{}", lines_of('-', &block)));
        let fresh: Vec<String> = (0..6).map(|i| format!("    brand_new_statement_{i}();")).collect();
        t.push_str(&diff("new.rs", &format!("@@ -1,0 +1,12 @@\n{}{}", lines_of('+', &fresh), lines_of('+', &block))));
        let mut files = parse_unified(&t);
        annotate_noise(&mut files);
        let h = &files[1].hunks[0];
        assert!(h.noise.is_none());
        assert_eq!(h.lines.iter().filter(|l| l.noise).count(), 6);
        assert!(h.lines[..6].iter().all(|l| !l.noise) && h.lines[6..].iter().all(|l| l.noise));
        assert!((files[1].noise_ratio - 0.5).abs() < 1e-9);
    }

    fn go_file(i: usize, extra: &str) -> String {
        diff(
            &format!("pkg/svc{i}/handler_test.go"),
            &format!(
                "@@ -10,6 +10,6 @@ func TestHandler{i}(t *testing.T) {{\n \tsvc := newService{i}()\n-\tctx := context.Background()\n+\tctx := t.Context()\n \tres, err := svc.Run(ctx)\n \trequire.NoError(t, err)\n-\tdefer svc.Close(context.Background())\n+\tdefer svc.Close(t.Context())\n{extra}"
            ),
        )
    }

    #[test]
    fn token_substitution_clusters_mechanical_edits() {
        // grafana-style: context.Background() -> t.Context(); every file also differs in unrelated context
        let mut t = String::new();
        for i in 0..6 {
            t.push_str(&go_file(i, ""));
        }
        // one file with a lot of other new logic: member, but an outlier
        let extra: String = (0..8).map(|i| format!("+\tcheckThing{i}(res)\n")).collect();
        t.push_str(&diff(
            "pkg/other/big_test.go",
            &format!("@@ -1,2 +1,10 @@\n-\tctx := context.Background()\n+\tctx := t.Context()\n {}\n{extra}", " \tx()"),
        ));
        // an unrelated file
        t.push_str(&diff("pkg/z.go", "@@ -1 +1 @@\n-\tfoo()\n+\tbar()\n"));
        let mut files = parse_unified(&t);
        annotate_noise(&mut files);
        let ps = find_patterns(&files);
        assert_eq!(ps.len(), 1, "{ps:?}");
        let p = &ps[0];
        assert_eq!(p.files.len(), 7);
        assert_eq!(p.substitution.as_deref(), Some("context.Background() \u{2192} t.Context()"));
        assert_eq!(p.outliers, vec!["pkg/other/big_test.go"]);
        assert_ne!(p.exemplar, "pkg/other/big_test.go");
        // the substituted lines are line-level noise, context lines are not
        let h = &files[0].hunks[0];
        assert!(h.lines.iter().filter(|l| l.noise).count() == 4);
        assert!(h.noise.is_some(), "all changed lines are the substitution -> hunk rename noise");
        assert_eq!(h.noise.as_ref().unwrap().kind, "rename");
        assert_eq!(files[0].noise_ratio, 1.0);
        // hint for the AI
        let mut fs = files.clone();
        add_pattern_hints(&mut fs, &ps);
        assert!(fs[0].hint.contains("context.Background() \u{2192} t.Context()"));
    }

    #[test]
    fn two_distinct_substitutions_still_cluster() {
        // each file: 3x python_file->program_file and 1x a different rename (80% rule)
        let body = "@@ -1,4 +1,4 @@\n-a(self.python_file)\n-b(self.python_file)\n-c(self.python_file)\n-d(self.other_thing)\n+a(self.program_file)\n+b(self.program_file)\n+c(self.program_file)\n+d(self.other_item)\n";
        let files = many(&["a.rs", "b.rs", "c.rs", "d.rs"], body);
        let ps = find_patterns(&files);
        assert_eq!(ps.len(), 1);
        assert_eq!(ps[0].substitution.as_deref(), Some("python_file \u{2192} program_file"));
        assert_eq!(ps[0].files.len(), 4);
    }

}
