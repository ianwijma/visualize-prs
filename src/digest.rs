//! Agent mode: render a finished `State` as a compact markdown / JSON digest and as per-file diff text.
//! Pure functions (plus `write_out`, the only code that touches the disk), unit tested on a small fixture.

use crate::model::*;
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt::Write as _;
use std::path::{Component, Path, PathBuf};

/// Rough token estimate (chars / 4), as in the spec.
pub fn approx_tokens(s: &str) -> usize {
    s.chars().count().div_ceil(4)
}

/// Token target: 6k up to 50 files, 15k from 200 files, linear in between.
/// "1 file" / "2 files"
fn count(n: usize, word: &str) -> String {
    format!("{n} {word}{}", if n == 1 { "" } else { "s" })
}

fn token_budget(n_files: usize) -> usize {
    match n_files {
        0..=50 => 6_000,
        200.. => 15_000,
        n => 6_000 + (n - 50) * 60,
    }
}

fn one_line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn clip(s: &str, max: usize) -> String {
    let s = one_line(s);
    if s.chars().count() <= max {
        s
    } else {
        let mut t: String = s.chars().take(max.saturating_sub(1)).collect();
        t.push('\u{2026}');
        t
    }
}

/// First sentence (or the whole text), on one line, at most `max` chars.
fn first_sentence(s: &str, max: usize) -> String {
    let s = one_line(s);
    let cut = s.match_indices(". ").map(|(i, _)| i + 1).next().unwrap_or(s.len());
    clip(&s[..cut], max)
}

fn risk_of(f: &FileDiff) -> &str {
    f.analysis.as_ref().map(|a| a.risk.as_str()).filter(|r| !r.is_empty()).unwrap_or("?")
}

fn is_hot(f: &FileDiff) -> bool {
    matches!(risk_of(f), "high" | "medium")
}

fn changed_lines(f: &FileDiff) -> u32 {
    f.additions + f.deletions
}

/// A file whose changes are all noise (moved/whitespace/rename).
fn is_all_noise(f: &FileDiff) -> bool {
    changed_lines(f) > 0 && f.noise_ratio >= 0.999
}

fn pct(r: f64) -> u32 {
    (r * 100.0).round() as u32
}

/// Dominant noise kind of a file (from its noisy hunks), if any.
fn noise_kind(f: &FileDiff) -> Option<String> {
    let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
    for h in &f.hunks {
        if let Some(n) = &h.noise {
            *counts.entry(n.kind.as_str()).or_default() += h.lines.iter().filter(|l| l.kind != LineKind::Context).count();
        }
    }
    counts.into_iter().max_by_key(|(_, c)| *c).map(|(k, _)| k.to_string())
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Role {
    Exemplar,
    Outlier,
    Member,
}

struct Ctx<'a> {
    st: &'a State,
    files: HashMap<&'a str, &'a FileDiff>,
    /// path -> (pattern index, role)
    pat: HashMap<&'a str, (usize, Role)>,
    /// path -> number of unresolved threads
    threads: HashMap<&'a str, usize>,
    /// Restrict the per-file listing to these paths (`--since-review`).
    only: Option<HashSet<&'a str>>,
}

impl<'a> Ctx<'a> {
    fn new(st: &'a State, since_only: bool) -> Ctx<'a> {
        let files = st.files.iter().map(|f| (f.path.as_str(), f)).collect();
        let mut pat = HashMap::new();
        for (i, p) in st.patterns.iter().enumerate() {
            for f in &p.files {
                let role = if *f == p.exemplar {
                    Role::Exemplar
                } else if p.outliers.contains(f) {
                    Role::Outlier
                } else {
                    Role::Member
                };
                pat.insert(f.as_str(), (i, role));
            }
        }
        let mut threads: HashMap<&str, usize> = HashMap::new();
        if let Some(pr) = &st.pr {
            for t in pr.threads.iter().filter(|t| !t.resolved) {
                *threads.entry(t.path.as_str()).or_default() += 1;
            }
        }
        let only = if since_only { st.since_review.as_ref().map(|s| s.files.iter().map(String::as_str).collect()) } else { None };
        Ctx { st, files, pat, threads, only }
    }

    fn flags(&self, f: &FileDiff) -> String {
        let mut v: Vec<String> = Vec::new();
        let in_pattern = self.pat.contains_key(f.path.as_str());
        if f.noise_ratio >= 0.2 {
            let kind = noise_kind(f).map(|k| if in_pattern && k == "rename" { "substitution".to_string() } else { k });
            v.push(format!("[noise {}%{}]", pct(f.noise_ratio), kind.map(|k| format!(" {k}")).unwrap_or_default()));
        }
        if let Some((i, role)) = self.pat.get(f.path.as_str()) {
            let id = &self.st.patterns[*i].id;
            v.push(match role {
                Role::Exemplar => format!("[pattern {id} exemplar]"),
                Role::Outlier => format!("[pattern {id} outlier]"),
                Role::Member => format!("[pattern {id}]"),
            });
        }
        if f.untested {
            v.push("[untested]".into());
        }
        if f.binary {
            v.push("[binary]".into());
        }
        if f.truncated {
            v.push("[truncated]".into());
        }
        match self.threads.get(f.path.as_str()) {
            Some(1) => v.push("[1 thread]".into()),
            Some(n) => v.push(format!("[{} threads]", n)),
            None => {}
        }
        v.join(" ")
    }
}

/// Backticked paths: listed when few, otherwise grouped per directory.
fn paths_compact(paths: &[&str], by_dir: bool) -> String {
    if !by_dir && paths.len() <= 40 {
        return paths.iter().map(|p| format!("`{p}`")).collect::<Vec<_>>().join(", ");
    }
    let mut dirs: BTreeMap<&str, usize> = BTreeMap::new();
    for p in paths {
        let d = p.rsplit_once('/').map(|(d, _)| d).unwrap_or("");
        *dirs.entry(d).or_default() += 1;
    }
    dirs.into_iter().map(|(d, n)| if d.is_empty() { format!("(root) \u{d7}{n}") } else { format!("`{d}/` \u{d7}{n}") }).collect::<Vec<_>>().join(", ")
}

fn stats(f: &FileDiff) -> String {
    format!("+{} \u{2212}{}", f.additions, f.deletions)
}

fn group_order(st: &State) -> Vec<&Group> {
    let Some(g) = &st.graph else { return vec![] };
    let mut seen = HashSet::new();
    let mut out: Vec<&Group> = Vec::new();
    for id in &g.review_order {
        if let Some(gr) = g.groups.iter().find(|x| &x.id == id) {
            if seen.insert(gr.id.as_str()) {
                out.push(gr);
            }
        }
    }
    for gr in &g.groups {
        if seen.insert(gr.id.as_str()) {
            out.push(gr);
        }
    }
    out
}

/// Files of a group in reading order (file_order, then any member it forgot).
fn group_files(g: &Group) -> Vec<&str> {
    let mut seen = HashSet::new();
    let mut v: Vec<&str> = Vec::new();
    for p in g.file_order.iter().chain(g.files.iter()) {
        if g.files.contains(p) && seen.insert(p.as_str()) {
            v.push(p.as_str());
        }
    }
    v
}

/// Groups to render, each with its files; files no group claims land in a trailing "Other files" group.
fn layout(st: &State) -> Vec<(String, String, Vec<&str>)> {
    let mut out: Vec<(String, String, Vec<&str>)> = Vec::new();
    let mut claimed: HashSet<&str> = HashSet::new();
    for g in group_order(st) {
        let fs: Vec<&str> = group_files(g).into_iter().filter(|p| st.files.iter().any(|f| f.path == *p)).collect();
        claimed.extend(fs.iter().copied());
        out.push((g.title.clone(), crate::brevity::cap_group_summary(&g.summary, false), fs));
    }
    let rest: Vec<&str> = st.files.iter().map(|f| f.path.as_str()).filter(|p| !claimed.contains(p)).collect();
    if !rest.is_empty() {
        let title = if out.is_empty() { "Files" } else { "Other files" };
        out.push((title.to_string(), String::new(), rest));
    }
    out
}

fn file_line(ctx: &Ctx, f: &FileDiff, level: u8, out: &mut String) {
    let flags = ctx.flags(f);
    let hot = is_hot(f);
    let sum = f.analysis.as_ref().map(|a| a.summary.as_str()).unwrap_or("");
    let max = match (hot, level) {
        (true, 0) => 320,
        (true, 1) => 200,
        (true, _) => 140,
        (false, 0) => 200,
        (false, 1) => 110,
        (false, _) => 80,
    };
    // The sentence limit by change size holds here as well, whatever the state holds.
    let lim = crate::brevity::limits_for(f.additions + f.deletions);
    let sum = if hot && level == 0 { crate::brevity::first_sentences(sum, lim.summary_sentences, max) } else { first_sentence(sum, max) };
    let _ = write!(out, "- `{}` {} \u{b7} {}", f.path, stats(f), risk_of(f));
    if !flags.is_empty() {
        let _ = write!(out, " {flags}");
    }
    if !sum.is_empty() {
        let _ = write!(out, ": {sum}");
    }
    out.push('\n');
    if hot && level < 3 {
        if let Some(a) = &f.analysis {
            if !a.risk_reason.trim().is_empty() && a.risk != "low" {
                let _ = writeln!(out, "  - why {}: {}", a.risk, clip(&crate::brevity::first_sentences(&a.risk_reason, 1, 300), if level == 0 { 300 } else { 160 }));
            }
            let n = (if level == 0 { 5 } else { 3 }).min(lim.key_changes);
            let kc: Vec<String> = a.key_changes.iter().take(n).map(|k| clip(k, 140)).collect();
            if !kc.is_empty() {
                let _ = writeln!(out, "  - changes: {}", kc.join("; "));
            }
        }
    }
}

fn render_md(st: &State, level: u8, since_only: bool) -> String {
    let ctx = Ctx::new(st, since_only);
    let mut o = String::new();
    let empty_pr = Pr::default();
    let pr = st.pr.as_ref().unwrap_or(&empty_pr);

    // 1. header
    let _ = writeln!(o, "# {}", if pr.title.is_empty() { "(untitled PR)" } else { &pr.title });
    let repo = repo_slug(&pr.url);
    let _ = writeln!(
        o,
        "{}#{} \u{b7} by {} \u{b7} {} \u{2190} {} \u{b7} {}{} \u{b7} +{} \u{2212}{} \u{b7} {} \u{b7} {} \u{b7} head `{}`",
        repo,
        pr.number,
        pr.author,
        pr.base,
        pr.head,
        pr.state,
        if pr.draft { " (draft)" } else { "" },
        pr.additions,
        pr.deletions,
        count(st.files.len(), "file"),
        count(pr.commits as usize, "commit"),
        pr.head_sha
    );
    let _ = writeln!(o, "{}", pr.url);

    // 2. overview + description check
    if let Some(g) = &st.graph {
        if !g.overview.trim().is_empty() {
            let _ = writeln!(o, "\n## Overview\n{}", crate::brevity::cap_overview(&g.overview, false));
        }
    }
    if let Some(dc) = &st.description_check {
        let bad: Vec<&Claim> = dc.claims.iter().filter(|c| c.status != "implemented").collect();
        if !bad.is_empty() || !dc.unmentioned.is_empty() {
            let _ = writeln!(o, "\n## Description check");
            for c in bad {
                let ev = if c.evidence.is_empty() { String::new() } else { format!(" (evidence: {})", c.evidence.iter().take(4).map(|p| format!("`{p}`")).collect::<Vec<_>>().join(", ")) };
                let _ = writeln!(o, "- {}: {}{}", c.status.replace('_', " "), clip(&c.text, 240), ev);
            }
            for u in &dc.unmentioned {
                let _ = writeln!(o, "- not mentioned in the description: {} ({})", clip(&u.summary, 240), paths_compact(&u.paths.iter().map(String::as_str).take(6).collect::<Vec<_>>(), false));
            }
        }
    }

    // 3. how to review
    let lay = layout(st);
    let _ = writeln!(o, "\n## How to review this");
    if !lay.is_empty() {
        let order: Vec<String> = lay.iter().enumerate().map(|(i, (t, _, _))| format!("{}. {}", i + 1, clip(t, 60))).collect();
        let _ = writeln!(o, "- Order: {}", order.join(" \u{2192} "));
    }
    let high: Vec<&str> = st.files.iter().filter(|f| risk_of(f) == "high").map(|f| f.path.as_str()).collect();
    let med = st.files.iter().filter(|f| risk_of(f) == "medium").count();
    let hot_total = st.files.iter().filter(|f| is_hot(f)).count();
    if hot_total == 0 {
        let _ = writeln!(o, "- Risk: no file is rated medium or high.");
    } else {
        let _ = writeln!(
            o,
            "- Risk: {} high{}, {} medium (all listed below with reasons; open their diffs).",
            high.len(),
            if high.is_empty() { String::new() } else { format!(" ({})", paths_compact(&high.iter().copied().take(10).collect::<Vec<_>>(), false)) },
            med
        );
    }
    let noise_only: Vec<&str> = st.files.iter().filter(|f| is_all_noise(f) && !ctx.pat.contains_key(f.path.as_str())).map(|f| f.path.as_str()).collect();
    if !noise_only.is_empty() {
        let _ = writeln!(o, "- Skip: {} only moved/whitespace/rename noise.", count(noise_only.len(), "file"));
    }
    for p in &st.patterns {
        let outl = if p.outliers.is_empty() { "none".to_string() } else { p.outliers.iter().take(8).map(|x| format!("`{x}`")).collect::<Vec<_>>().join(", ") };
        let sub = p.substitution.as_ref().map(|s| format!(" `{s}`")).unwrap_or_default();
        let _ = writeln!(
            o,
            "- Pattern {} ({}){}: {}. Read the exemplar `{}` only; outliers worth reading: {}.",
            p.id,
            count(p.files.len(), "file"),
            sub,
            clip(&p.label, 140),
            p.exemplar,
            outl
        );
    }
    let untested = st.files.iter().filter(|f| f.untested).count();
    if untested > 0 {
        let _ = writeln!(o, "- {} with no test change in this PR referencing them (marked `[untested]`).", count(untested, "code file"));
    }
    if let Some(sr) = &st.since_review {
        let _ = writeln!(
            o,
            "- Since your last review (at `{}`, {}): {}, {}{}.",
            sr.commit.chars().take(10).collect::<String>(),
            sr.reviewed_at,
            count(sr.commits.len(), "new commit"),
            count(sr.files.len(), "changed file"),
            if sr.files.len() <= 12 { format!(": {}", paths_compact(&sr.files.iter().map(String::as_str).collect::<Vec<_>>(), false)) } else { " (see digest.json)".into() }
        );
    }

    // 4. groups
    let _ = writeln!(o, "\n## Files by group (review order)");
    for (gi, (title, summary, paths)) in lay.iter().enumerate() {
        let fs: Vec<&FileDiff> = paths.iter().filter_map(|p| ctx.files.get(p).copied()).collect();
        let (a, d) = fs.iter().fold((0u32, 0u32), |(a, d), f| (a + f.additions, d + f.deletions));
        let _ = writeln!(o, "\n### {}. {} ({}, +{a} \u{2212}{d})", gi + 1, title, count(fs.len(), "file"));
        if !summary.trim().is_empty() {
            let _ = writeln!(o, "{}", clip(summary, if level == 0 { 400 } else { 200 }));
        }
        let mut noise: Vec<&str> = Vec::new();
        let mut members: BTreeMap<(usize, bool), Vec<&str>> = BTreeMap::new();
        let mut cold: Vec<&FileDiff> = Vec::new();
        let mut skipped_since: Vec<&str> = Vec::new();
        for f in &fs {
            if let Some(only) = &ctx.only {
                if !only.contains(f.path.as_str()) {
                    skipped_since.push(&f.path);
                    continue;
                }
            }
            // Files of the first review-order group are always listed one by one.
            if gi > 0 {
                // Pattern membership first: the exemplar and the outliers are never folded or called noise.
                let role = ctx.pat.get(f.path.as_str());
                if let Some((i, Role::Member)) = role {
                    if !is_hot(f) {
                        members.entry((*i, is_all_noise(f))).or_default().push(&f.path);
                        continue;
                    }
                }
                if role.is_none() {
                    if is_all_noise(f) {
                        noise.push(&f.path);
                        continue;
                    }
                    if !is_hot(f) && level >= 2 {
                        cold.push(f);
                        continue;
                    }
                }
            }
            file_line(&ctx, f, level, &mut o);
        }
        if !cold.is_empty() {
            let names: Vec<&str> = cold.iter().map(|f| f.path.as_str()).collect();
            let _ = writeln!(o, "- {} folded: {}", count(cold.len(), "low-risk file"), paths_compact(&names, level >= 3));
        }
        for ((i, subst_only), ps) in members {
            let p = &st.patterns[i];
            let sub = p.substitution.as_ref().map(|s| format!(" `{s}`")).unwrap_or_default();
            let what = if subst_only { " (substitution only)" } else { "" };
            let _ = writeln!(o, "- pattern {}{what}{} \u{b7} {} identical to `{}`: {}", p.id, sub, count(ps.len(), "more file"), p.exemplar, paths_compact(&ps, level >= 1));
        }
        if !noise.is_empty() {
            let _ = writeln!(o, "- {} (moved/whitespace/rename, skip): {}", count(noise.len(), "noise-only file"), paths_compact(&noise, level >= 1));
        }
        if !skipped_since.is_empty() {
            let _ = writeln!(o, "- {} unchanged since your last review: {}", count(skipped_since.len(), "file"), paths_compact(&skipped_since, true));
        }
    }

    // 5. relationships
    if let Some(g) = &st.graph {
        let max = match level {
            0 => 60,
            1 => 40,
            2 => 20,
            _ => 0,
        };
        if !g.relationships.is_empty() {
            let _ = writeln!(o, "\n## Relationships");
            for r in g.relationships.iter().take(max) {
                let _ = writeln!(o, "- `{}` {} `{}`{}", r.from, r.kind, r.to, if level == 0 && !r.reason.is_empty() { format!(": {}", clip(&r.reason, 100)) } else { String::new() });
            }
            if g.relationships.len() > max {
                let _ = writeln!(o, "- (+{} more in digest.json)", g.relationships.len() - max);
            }
        }
    }

    // threads
    let open: Vec<&Thread> = pr.threads.iter().filter(|t| !t.resolved).collect();
    if !open.is_empty() {
        let max = match level {
            0 => 30,
            1 => 20,
            _ => 10,
        };
        let _ = writeln!(o, "\n## Unresolved review threads ({})", open.len());
        for t in open.iter().take(max) {
            let first = t.comments.first();
            let _ = writeln!(
                o,
                "- `{}{}`{} @{}: {}",
                t.path,
                t.line.or(t.original_line).map(|l| format!(":{l}")).unwrap_or_default(),
                if t.outdated { " (outdated)" } else { "" },
                first.map(|c| c.author.as_str()).unwrap_or("?"),
                clip(first.map(|c| c.body.as_str()).unwrap_or(""), 200)
            );
        }
        if open.len() > max {
            let _ = writeln!(o, "- (+{} more in digest.json)", open.len() - max);
        }
    }

    // review findings
    o.push_str(&review_md(st, level));

    // warnings
    let w = warnings(st);
    if !w.is_empty() {
        let _ = writeln!(o, "\n## Warnings");
        for x in w {
            let _ = writeln!(o, "- {x}");
        }
    }
    let _ = writeln!(
        o,
        "\n---\nvpr digest \u{b7} {} \u{b7} ${:.2} \u{b7} {:.0}s{}",
        count(st.stats.ai_calls as usize, "AI call"),
        st.stats.cost_usd,
        st.stats.elapsed_ms as f64 / 1000.0,
        if level > 0 { format!(" \u{b7} compacted (level {level}); every file with its summary is in digest.json") } else { String::new() }
    );
    o
}

const SEVERITIES: [&str; 4] = ["critical", "major", "minor", "nit"];

fn sev_rank(s: &str) -> usize {
    SEVERITIES.iter().position(|x| *x == s).unwrap_or(SEVERITIES.len())
}

fn review_md(st: &State, level: u8) -> String {
    let done: Vec<(&String, &AgentReview)> = st.reviews.iter().filter(|(_, r)| matches!(r.status, ReviewStatus::Done | ReviewStatus::Error)).collect();
    if done.is_empty() {
        return String::new();
    }
    let mut o = String::from("\n## AI review (suggestions for the user; nothing was posted)\n");
    let mut findings: Vec<&Finding> = Vec::new();
    for (id, r) in &done {
        let label = Agent::parse(id).map(|a| a.label()).unwrap_or(id.as_str());
        match (&r.status, &r.result) {
            (ReviewStatus::Done, Some(res)) => {
                let _ = writeln!(
                    o,
                    "- {label}{}: **{}**, {}. {}",
                    r.model.as_ref().map(|m| format!(" ({m})")).unwrap_or_default(),
                    res.verdict,
                    count(res.findings.len(), "finding"),
                    clip(&crate::brevity::cap_review_summary(&res.summary, false), if level == 0 { 600 } else { 300 })
                );
                findings.extend(res.findings.iter());
            }
            _ => {
                let _ = writeln!(o, "- {label}: failed: {}", clip(r.error.as_deref().unwrap_or("unknown error"), 200));
            }
        }
    }
    findings.sort_by_key(|f| (sev_rank(&f.severity), f.path.clone(), f.line));
    for f in findings {
        let loc = match (f.line, f.end_line) {
            (Some(l), Some(e)) => format!("{}:{l}-{e}", f.path),
            (Some(l), None) => format!("{}:{l}", f.path),
            _ => f.path.clone(),
        };
        let agent = if f.agreed_by.is_empty() {
            f.agent.clone()
        } else if f.agreement.as_deref() == Some("same_spot") {
            format!("{}; {} flagged the same spot, different severity", f.agent, f.agreed_by.join(", "))
        } else {
            format!("{} + {} agree", f.agent, f.agreed_by.join(", "))
        };
        let _ = writeln!(o, "- [{}] `{}` ({}) **{}**: {}", f.severity, loc, agent, clip(&crate::brevity::cap_finding_title(&f.title, false), 120), clip(&crate::brevity::cap_finding_body(&f.body, false), if level == 0 { 500 } else { 250 }));
        if let Some(s) = &f.suggestion {
            let lines = s.replacement.lines().count();
            if lines <= 8 && level == 0 {
                let _ = writeln!(o, "  - suggested replacement for lines {}-{}:", s.start_line, s.end_line);
                let fence = fence_for(&s.replacement);
                let _ = writeln!(o, "    {fence}\n{}\n    {fence}", s.replacement.lines().map(|l| format!("    {l}")).collect::<Vec<_>>().join("\n"));
            } else {
                let _ = writeln!(o, "  - a suggested replacement for lines {}-{} exists (digest.json)", s.start_line, s.end_line);
            }
        }
    }
    o
}

/// A backtick fence longer than any backtick run in `text` (at least three).
fn fence_for(text: &str) -> String {
    let (mut longest, mut cur) = (0usize, 0usize);
    for c in text.chars() {
        if c == '`' {
            cur += 1;
            longest = longest.max(cur);
        } else {
            cur = 0;
        }
    }
    "`".repeat((longest + 1).max(3))
}

fn warnings(st: &State) -> Vec<String> {
    let mut w = Vec::new();
    if let Some(e) = &st.error {
        w.push(clip(e, 400));
    }
    if let Some(rc) = st.review_context.as_ref().filter(|rc| rc.failed > 0) {
        w.push(format!(
            "reviewer file context incomplete: {} of {} could not be fetched ({}); reviewers saw the diff without those files",
            rc.failed,
            count(rc.failed + rc.fetched, "head file"),
            clip(&rc.reason, 160)
        ));
    }
    // Files the host left out of its diff share one note each (a lock file or two is normal).
    let mut noted: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for f in &st.files {
        if f.truncated && !f.note.is_empty() {
            noted.entry(f.note.as_str()).or_default().push(f.path.as_str());
        } else if f.truncated {
            w.push(format!("diff of `{}` was truncated by the host", f.path));
        }
    }
    for (note, paths) in noted {
        let shown: Vec<String> = paths.iter().take(3).map(|p| format!("`{p}`")).collect();
        w.push(format!("{} {note}: {}{}", count(paths.len(), "file"), shown.join(", "), if paths.len() > 3 { ", ..." } else { "" }));
    }
    w.truncate(10);
    w
}

fn repo_slug(url: &str) -> String {
    crate::url::parse(url).map(|r| r.repo_slug()).unwrap_or_else(|_| url.to_string())
}

/// The markdown digest, compacted (never dropping medium/high files) until it fits the token target.
pub fn markdown(st: &State, since_only: bool) -> String {
    let budget = token_budget(st.files.len()) * 4;
    let mut out = String::new();
    for level in 0..=3u8 {
        out = render_md(st, level, since_only);
        if out.chars().count() <= budget {
            break;
        }
    }
    out
}

/// The same content as a compact JSON object (no hunks).
pub fn json(st: &State) -> Value {
    let empty_pr = Pr::default();
    let pr = st.pr.as_ref().unwrap_or(&empty_pr);
    let ctx = Ctx::new(st, false);
    let mut group_of: HashMap<&str, &str> = HashMap::new();
    if let Some(g) = &st.graph {
        for gr in &g.groups {
            for p in &gr.files {
                group_of.insert(p, &gr.id);
            }
        }
    }
    let files: Vec<Value> = st
        .files
        .iter()
        .map(|f| {
            let a = f.analysis.as_ref();
            let threads: Vec<Value> = pr
                .threads
                .iter()
                .filter(|t| t.path == f.path)
                .map(|t| json!({ "line": t.line, "resolved": t.resolved, "outdated": t.outdated, "author": t.comments.first().map(|c| c.author.clone()), "text": t.comments.first().map(|c| clip(&c.body, 200)) }))
                .collect();
            json!({
                "path": f.path,
                "old_path": f.old_path,
                "status": f.status.as_str(),
                "additions": f.additions,
                "deletions": f.deletions,
                "group": group_of.get(f.path.as_str()),
                "kind": a.map(|a| a.kind.as_str()),
                "category": a.map(|a| a.category.as_str()),
                "risk": a.map(|a| a.risk.as_str()),
                "risk_reason": a.map(|a| a.risk_reason.as_str()),
                "summary": a.map(|a| a.summary.as_str()),
                "key_changes": a.map(|a| a.key_changes.clone()),
                "noise_ratio": (f.noise_ratio * 100.0).round() / 100.0,
                "untested": f.untested,
                "binary": f.binary,
                "truncated": f.truncated,
                "pattern": ctx.pat.get(f.path.as_str()).map(|(i, r)| json!({ "id": st.patterns[*i].id, "role": match r { Role::Exemplar => "exemplar", Role::Outlier => "outlier", Role::Member => "member" } })),
                "threads": threads,
            })
        })
        .collect();
    let groups: Vec<Value> = layout(st)
        .into_iter()
        .map(|(title, summary, paths)| {
            let id = st.graph.as_ref().and_then(|g| g.groups.iter().find(|x| x.title == title)).map(|x| x.id.clone());
            json!({ "id": id, "title": title, "summary": summary, "files": paths })
        })
        .collect();
    let threads: Vec<Value> = pr
        .threads
        .iter()
        .filter(|t| !t.resolved)
        .map(|t| json!({ "path": t.path, "line": t.line.or(t.original_line), "outdated": t.outdated, "author": t.comments.first().map(|c| c.author.clone()), "text": t.comments.first().map(|c| clip(&c.body, 200)) }))
        .collect();
    let reviews: BTreeMap<&String, Value> = st
        .reviews
        .iter()
        .filter(|(_, r)| matches!(r.status, ReviewStatus::Done | ReviewStatus::Error))
        .map(|(k, r)| {
            (
                k,
                json!({ "status": r.status, "error": r.error, "model": r.model, "run": r.run, "duration_ms": r.duration_ms, "cost_usd": r.cost_usd,
                        "verdict": r.result.as_ref().map(|x| x.verdict.clone()), "summary": r.result.as_ref().map(|x| x.summary.clone()),
                        "findings": r.result.as_ref().map(|x| x.findings.clone()).unwrap_or_default() }),
            )
        })
        .collect();
    json!({
        "pr": {
            "provider": pr.provider, "url": pr.url, "repo": repo_slug(&pr.url), "number": pr.number, "title": pr.title, "author": pr.author,
            "state": pr.state, "draft": pr.draft, "base": pr.base, "head": pr.head, "head_sha": pr.head_sha, "base_sha": pr.base_sha,
            "additions": pr.additions, "deletions": pr.deletions, "commits": pr.commits, "files": st.files.len(),
        },
        "overview": st.graph.as_ref().map(|g| g.overview.clone()),
        "description_check": st.description_check.as_ref().map(|d| json!({
            "claims": d.claims.iter().map(|c| json!({ "text": c.text, "status": c.status, "evidence": c.evidence })).collect::<Vec<_>>(),
            "unmentioned": d.unmentioned.iter().map(|u| json!({ "summary": u.summary, "paths": u.paths })).collect::<Vec<_>>(),
        })),
        "review_order": st.graph.as_ref().map(|g| g.review_order.clone()),
        "groups": groups,
        "files": files,
        "patterns": st.patterns.iter().map(|p| json!({ "id": p.id, "label": p.label, "substitution": p.substitution, "exemplar": p.exemplar, "outliers": p.outliers, "files": p.files })).collect::<Vec<_>>(),
        "relationships": st.graph.as_ref().map(|g| g.relationships.iter().map(|r| json!({ "from": r.from, "to": r.to, "kind": r.kind, "reason": r.reason })).collect::<Vec<_>>()),
        "unresolved_threads": threads,
        "since_review": st.since_review.as_ref().map(|s| json!({ "commit": s.commit, "reviewed_at": s.reviewed_at, "commits": s.commits, "files": s.files })),
        "reviews": reviews,
        "warnings": warnings(st),
        "stats": { "ai_calls": st.stats.ai_calls, "cost_usd": (st.stats.cost_usd * 1000.0).round() / 1000.0, "elapsed_ms": st.stats.elapsed_ms },
    })
}

/// One file's unified diff with new-side line numbers, preceded by a comment header. With `collapse`,
/// noise hunks and runs of noise lines become one-line markers.
pub fn file_diff(st: &State, f: &FileDiff, collapse: bool) -> String {
    let mut o = String::new();
    let _ = writeln!(o, "# {} ({}) {} \u{b7} risk {}", f.path, f.status.as_str(), stats(f), risk_of(f));
    if let Some(old) = &f.old_path {
        let _ = writeln!(o, "# renamed from {old}");
    }
    if let Some(a) = &f.analysis {
        if !a.summary.is_empty() {
            let _ = writeln!(o, "# summary: {}", one_line(&a.summary));
        }
        if !a.risk_reason.is_empty() {
            let _ = writeln!(o, "# risk: {}", one_line(&a.risk_reason));
        }
    }
    if let Some(pr) = &st.pr {
        for t in pr.threads.iter().filter(|t| t.path == f.path) {
            let c = t.comments.first();
            let _ = writeln!(
                o,
                "# thread at line {} ({}{}) @{}: {}",
                t.line.or(t.original_line).map(|l| l.to_string()).unwrap_or_else(|| "?".into()),
                if t.resolved { "resolved" } else { "unresolved" },
                if t.outdated { ", outdated" } else { "" },
                c.map(|c| c.author.as_str()).unwrap_or("?"),
                clip(c.map(|c| c.body.as_str()).unwrap_or(""), 200)
            );
        }
    }
    if collapse {
        let _ = writeln!(o, "# collapsed view: noise hunks/lines are folded (the unfiltered diff is in full/)");
    }
    let _ = writeln!(o, "# line numbers are new-side; deleted lines have none");
    if f.binary {
        o.push_str("(binary file, no diff)\n");
    }
    if f.truncated {
        o.push_str("(diff truncated by the host)\n");
    }
    for h in &f.hunks {
        let _ = writeln!(o, "{}", h.header);
        if collapse {
            if let Some(n) = &h.noise {
                let changed = h.lines.iter().filter(|l| l.kind != LineKind::Context).count();
                let _ = writeln!(o, "      [noise hunk collapsed: {}, {} ({} changed lines)]", n.kind, n.detail, changed);
                continue;
            }
        }
        let mut run = 0usize;
        for l in &h.lines {
            if collapse && l.noise && l.kind != LineKind::Context {
                run += 1;
                continue;
            }
            if run > 0 {
                let _ = writeln!(o, "      [{} collapsed]", count(run, "noise line"));
                run = 0;
            }
            let text = match l.text.strip_suffix('\r') {
                Some(t) => format!("{t}\u{240d}"),
                None => l.text.clone(),
            };
            match l.kind {
                LineKind::Context => {
                    let _ = writeln!(o, "{:>5}  {text}", l.new.map(|n| n.to_string()).unwrap_or_default());
                }
                LineKind::Add => {
                    let _ = writeln!(o, "{:>5} +{text}", l.new.map(|n| n.to_string()).unwrap_or_default());
                }
                LineKind::Del => {
                    let _ = writeln!(o, "      -{text}");
                }
            }
        }
        if run > 0 {
            let _ = writeln!(o, "      [{} collapsed]", count(run, "noise line"));
        }
    }
    o
}

/// A PR file path as a safe relative path below a directory: rejects empty, absolute, `..`, NUL and
/// Windows-prefix paths. `.` components are dropped.
pub fn safe_rel_path(p: &str) -> Option<PathBuf> {
    if p.is_empty() || p.contains('\0') || p.starts_with('/') || p.starts_with('\\') {
        return None;
    }
    let mut out = PathBuf::new();
    for c in Path::new(p).components() {
        match c {
            Component::Normal(s) => out.push(s),
            Component::CurDir => {}
            _ => return None,
        }
    }
    if out.as_os_str().is_empty() || p.split(['/', '\\']).any(|s| s == "..") {
        return None;
    }
    Some(out)
}

/// `<base>/<rel><suffix>`, creating parent directories; refuses to write through a symlink.
fn write_rel(base: &Path, rel: &Path, suffix: &str, text: &str) -> std::io::Result<()> {
    let mut dir = base.to_path_buf();
    let comps: Vec<_> = rel.components().collect();
    for (i, c) in comps.iter().enumerate() {
        if i + 1 < comps.len() {
            dir.push(c);
            match std::fs::symlink_metadata(&dir) {
                Ok(m) if m.file_type().is_symlink() => return Err(std::io::Error::other("refusing to write through a symlink")),
                Ok(_) => {}
                Err(_) => std::fs::create_dir(&dir)?,
            }
        }
    }
    let mut name = comps.last().map(|c| c.as_os_str().to_os_string()).unwrap_or_default();
    name.push(suffix);
    let target = dir.join(name);
    if std::fs::symlink_metadata(&target).is_ok_and(|m| m.file_type().is_symlink()) {
        return Err(std::io::Error::other("refusing to write through a symlink"));
    }
    write_atomic(&target, text)
}

fn is_symlink(p: &Path) -> bool {
    std::fs::symlink_metadata(p).is_ok_and(|m| m.file_type().is_symlink())
}

/// Write through a temp file in the same directory and rename it over `target`: never follows a symlink at
/// `target` (it is refused, and a rename would replace the link itself, not what it points to).
fn write_atomic(target: &Path, text: &str) -> std::io::Result<()> {
    use std::io::Write as _;
    if is_symlink(target) {
        return Err(std::io::Error::other(format!("refusing to write through a symlink: {}", target.display())));
    }
    let dir = target.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
    tmp.write_all(text.as_bytes())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        tmp.as_file().set_permissions(std::fs::Permissions::from_mode(0o644))?;
    }
    tmp.persist(target).map_err(|e| e.error)?;
    Ok(())
}

fn reset_dir(p: &Path) -> std::io::Result<()> {
    match std::fs::symlink_metadata(p) {
        Ok(m) if m.file_type().is_symlink() => std::fs::remove_file(p),
        Ok(_) => std::fs::remove_dir_all(p),
        Err(_) => Ok(()),
    }
}

/// Marker file that says "vpr owns this directory": only then are `files/`, `full/` and `context/` cleared.
pub const MARKER: &str = ".vpr-digest";

#[derive(Debug)]
pub enum OutError {
    /// The directory is not vpr's and nothing was touched (usage error, exit 2).
    Refused(String),
    Io(std::io::Error),
}

impl std::fmt::Display for OutError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            OutError::Refused(m) => f.write_str(m),
            OutError::Io(e) => e.fmt(f),
        }
    }
}

impl From<std::io::Error> for OutError {
    fn from(e: std::io::Error) -> Self {
        OutError::Io(e)
    }
}

/// True when `p` (a directory) holds nothing but `*.diff` files and directories of them.
fn only_diffs(p: &Path) -> bool {
    let Ok(rd) = std::fs::read_dir(p) else { return false };
    rd.flatten().all(|e| match e.file_type() {
        Ok(t) if t.is_dir() => only_diffs(&e.path()),
        Ok(t) if t.is_file() => e.path().extension().is_some_and(|x| x == "diff"),
        _ => false,
    })
}

/// Decide whether `dir` may be used (and cleared) as digest output; create it and the marker.
/// Without the marker, `dir` must be new/empty, hold only earlier vpr output (digest.md/json plus `files/` and `full/`
/// containing only `.diff` files), and not be a git checkout root. Nothing is deleted before this succeeds.
pub fn prepare_out(dir: &Path) -> Result<(), OutError> {
    check_out(dir)?;
    init_out(dir)
}

/// The validation half of [`prepare_out`]: touches nothing. Run it before the (paid) analysis.
pub fn check_out(dir: &Path) -> Result<(), OutError> {
    // A symlinked marker (or digest file) could point anywhere: it neither counts as ownership nor gets written through.
    for name in [MARKER, "digest.md", "digest.json"] {
        if is_symlink(&dir.join(name)) {
            return Err(OutError::Refused(format!("refusing to use {} as --out: {name} is a symlink", dir.display())));
        }
    }
    let marked = std::fs::symlink_metadata(dir.join(MARKER)).is_ok_and(|m| m.file_type().is_file());
    if dir.exists() && !dir.is_dir() {
        return Err(OutError::Refused(format!("{} exists and is not a directory", dir.display())));
    }
    if !marked && dir.is_dir() {
        let hint = "use a fresh scratch directory (for example `mktemp -d`)";
        if dir.join(".git").exists() {
            return Err(OutError::Refused(format!("refusing to write into {}: it looks like a git checkout; {hint}", dir.display())));
        }
        let mut foreign: Vec<String> = Vec::new();
        for e in std::fs::read_dir(dir)?.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            let ok = match name.as_str() {
                "digest.md" | "digest.json" => true,
                "files" | "full" => only_diffs(&e.path()),
                _ => false,
            };
            if !ok {
                foreign.push(name);
            }
        }
        if !foreign.is_empty() {
            foreign.sort();
            foreign.truncate(5);
            return Err(OutError::Refused(format!(
                "refusing to use {} as --out: it is not empty and has no {MARKER} marker (found: {}); {hint}",
                dir.display(),
                foreign.join(", ")
            )));
        }
    }
    Ok(())
}

/// Create `dir`, clear the previous output and write the marker. Only after the analysis succeeded, so a failed
/// run leaves no empty `files/` and `full/` behind.
pub fn init_out(dir: &Path) -> Result<(), OutError> {
    std::fs::create_dir_all(dir)?;
    for sub in ["files", "full", "context"] {
        reset_dir(&dir.join(sub))?;
    }
    for sub in ["files", "full"] {
        std::fs::create_dir_all(dir.join(sub))?;
    }
    write_atomic(&dir.join(MARKER), "written by vpr digest --out; files/, full/ and context/ in here are replaced on every run\n")?;
    Ok(())
}

/// The markdown digest as written to `digest.md` and printed on stdout: always newline-terminated.
pub fn markdown_text(st: &State, since_only: bool) -> String {
    let mut t = markdown(st, since_only);
    if !t.ends_with('\n') {
        t.push('\n');
    }
    t
}

/// Write `digest.md`, `digest.json`, `files/<path>.diff` (collapsed), `full/<path>.diff` and, when given, the head
/// content `context/<path>` into `dir` (after `prepare_out`). Returns warnings (skipped paths, failed writes).
pub fn write_out(dir: &Path, st: &State, since_only: bool, ctx: Option<&crate::context::FileContext>) -> Result<Vec<String>, OutError> {
    prepare_out(dir)?;
    write_atomic(&dir.join("digest.md"), &markdown_text(st, since_only))?;
    write_atomic(&dir.join("digest.json"), &serde_json::to_string(&json(st)).unwrap_or_default())?;
    let mut warns = Vec::new();
    for f in &st.files {
        let Some(rel) = safe_rel_path(&f.path) else {
            warns.push(format!("skipped unsafe path `{}`", f.path));
            continue;
        };
        for (sub, collapse) in [("files", true), ("full", false)] {
            if let Err(e) = write_rel(&dir.join(sub), &rel, ".diff", &file_diff(st, f, collapse)) {
                warns.push(format!("could not write {sub}/{}.diff: {e}", f.path));
            }
        }
    }
    if ctx.is_some_and(|c| !c.files.is_empty()) {
        std::fs::create_dir_all(dir.join("context"))?;
    }
    for (path, content) in ctx.map(|c| c.files.as_slice()).unwrap_or(&[]) {
        if let Some(rel) = safe_rel_path(path) {
            if let Err(e) = write_rel(&dir.join("context"), &rel, "", content) {
                warns.push(format!("could not write context/{path}: {e}"));
            }
        }
    }
    Ok(warns)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(kind: LineKind, old: Option<u32>, new: Option<u32>, text: &str, noise: bool) -> DiffLine {
        DiffLine { kind, old, new, text: text.into(), noise }
    }

    fn file(path: &str, risk: &str, add: u32, del: u32) -> FileDiff {
        FileDiff {
            path: path.into(),
            old_path: None,
            status: FileStatus::Modified,
            additions: add,
            deletions: del,
            binary: false,
            hunks: vec![Hunk {
                header: "@@ -1,2 +1,2 @@ fn x".into(),
                old_start: 1,
                old_lines: 2,
                new_start: 1,
                new_lines: 2,
                lines: vec![
                    line(LineKind::Context, Some(1), Some(1), "ctx", false),
                    line(LineKind::Del, Some(2), None, "old", false),
                    line(LineKind::Add, None, Some(2), "new", false),
                ],
                noise: None,
            }],
            truncated: false,
            analysis: Some(Analysis {
                category: "Core".into(),
                summary: "Changes the thing. And more detail follows here.".into(),
                kind: "code".into(),
                risk: risk.into(),
                risk_reason: format!("{risk} because reasons"),
                key_changes: vec!["did a".into(), "did b".into()],
                needs_file: false,
            }),
            noise_ratio: 0.0,
            untested: false,
            viewed_remote: None,
            note: String::new(),
            hint: String::new(),
        }
    }

    fn fixture() -> State {
        let mut moved = file("src/moved.rs", "low", 5, 5);
        moved.noise_ratio = 1.0;
        moved.hunks[0].noise = Some(Noise { kind: "moved".into(), detail: "moved to a.rs:3".into() });
        let mut a = file("src/a.rs", "high", 30, 2);
        a.untested = true;
        let mut st = State {
            stage: Stage::Ready,
            pr: Some(Pr {
                provider: "github".into(),
                url: "https://github.com/o/r/pull/7".into(),
                number: 7,
                title: "Add the thing".into(),
                author: "ian".into(),
                state: "OPEN".into(),
                base: "main".into(),
                head: "feat".into(),
                additions: 40,
                deletions: 10,
                commits: 2,
                head_sha: "abcdef1234567890".into(),
                threads: vec![Thread {
                    path: "src/a.rs".into(),
                    line: Some(2),
                    start_line: None,
                    side: "RIGHT".into(),
                    original_line: None,
                    resolved: false,
                    outdated: false,
                    comments: vec![ThreadComment { author: "bob".into(), body: "why?".into(), created_at: String::new() }],
                }],
                ..Pr::default()
            }),
            files: vec![a, file("src/b.rs", "low", 3, 1), moved, file("tests/t.rs", "medium", 4, 0)],
            graph: Some(Graph {
                overview: "Overview text.".into(),
                groups: vec![
                    Group { id: "g1".into(), title: "Core".into(), summary: "Core stuff".into(), files: vec!["src/b.rs".into(), "src/a.rs".into(), "src/moved.rs".into()], file_order: vec!["src/a.rs".into(), "src/b.rs".into()] },
                    Group { id: "g2".into(), title: "Tests".into(), summary: "".into(), files: vec!["tests/t.rs".into()], file_order: vec![] },
                ],
                relationships: vec![Relationship { from: "tests/t.rs".into(), to: "src/a.rs".into(), kind: "tests".into(), reason: "covers".into() }],
                review_order: vec!["g2".into(), "g1".into()],
            }),
            description_check: Some(DescriptionCheck {
                claims: vec![Claim { text: "adds docs".into(), status: "not_found".into(), evidence: vec![] }, Claim { text: "adds x".into(), status: "implemented".into(), evidence: vec![] }],
                unmentioned: vec![],
            }),
            ..State::default()
        };
        st.reviews.insert(
            "claude".into(),
            AgentReview {
                status: ReviewStatus::Done,
                model: Some("opus".into()),
                result: Some(ReviewResult {
                    verdict: "comment".into(),
                    summary: "ok".into(),
                    findings: vec![Finding {
                        id: "claude-1".into(),
                        agent: "claude".into(),
                        path: "src/a.rs".into(),
                        line: Some(2),
                        end_line: None,
                        side: "RIGHT".into(),
                        severity: "major".into(),
                        title: "Bug".into(),
                        body: "It breaks.".into(),
                        suggestion: None,
                        agreed_by: vec!["codex".into()],
                        agreement: Some("same_issue".into()),
                    }],
                }),
                ..AgentReview::default()
            },
        );
        st
    }

    #[test]
    fn markdown_has_the_sections_in_order() {
        let md = markdown(&fixture(), false);
        assert!(md.starts_with("# Add the thing\no/r#7 \u{b7} by ian"), "{md}");
        assert!(md.contains("main \u{2190} feat"));
        assert!(md.contains("## Overview\nOverview text."));
        assert!(md.contains("- not found: adds docs"));
        assert!(!md.contains("adds x"), "implemented claims are not listed");
        // review order: Tests group first
        let (t, c) = (md.find("### 1. Tests").unwrap(), md.find("### 2. Core").unwrap());
        assert!(t < c);
        // file_order puts a.rs before b.rs; a.rs is high risk with reason and changes
        let (a, b) = (md.find("`src/a.rs` +30").unwrap(), md.find("`src/b.rs` +3").unwrap());
        assert!(a < b);
        assert!(md.contains("why high: high because reasons"));
        assert!(md.contains("changes: did a; did b"));
        assert!(md.contains("[untested] [1 thread]"));
        // the all-noise file is folded, not listed as a normal line
        assert!(md.contains("1 noise-only file"));
        assert!(!md.contains("- `src/moved.rs` +5"));
        assert!(md.contains("## Unresolved review threads (1)"));
        assert!(md.contains("`src/a.rs:2` @bob: why?"));
        assert!(md.contains("## AI review"));
        assert!(md.contains("[major] `src/a.rs:2` (claude + codex agree) **Bug**"));
        assert!(md.contains("tests `src/a.rs`: covers"));
    }

    #[test]
    fn json_is_compact_and_complete() {
        let v = json(&fixture());
        assert_eq!(v["pr"]["repo"], "o/r");
        assert_eq!(v["files"].as_array().unwrap().len(), 4);
        assert_eq!(v["files"][0]["group"], "g1");
        assert_eq!(v["groups"][0]["title"], "Tests");
        assert_eq!(v["reviews"]["claude"]["findings"][0]["title"], "Bug");
        assert!(!serde_json::to_string(&v).unwrap().contains("\"hunks\""));
    }

    #[test]
    fn ungrouped_files_and_missing_graph() {
        let mut st = fixture();
        st.graph = None;
        let md = markdown(&st, false);
        assert!(md.contains("### 1. Files (4 files"));
        assert!(md.contains("`src/b.rs`"));
    }

    #[test]
    fn big_pr_is_compacted_but_keeps_hot_files() {
        let mut files = Vec::new();
        let mut paths = Vec::new();
        for i in 0..200 {
            let risk = if i % 40 == 0 { "high" } else if i % 25 == 1 { "medium" } else { "low" };
            let p = format!("pkg/dir{}/file_{i}.go", i % 7);
            let mut f = file(&p, risk, 3, 3);
            f.analysis.as_mut().unwrap().summary = "Updates the call sites to use the new helper everywhere in this package, which was needed for the migration. More.".repeat(2);
            paths.push(p);
            files.push(f);
        }
        let hot: Vec<String> = files.iter().filter(|f| is_hot(f)).map(|f| f.path.clone()).collect();
        let st = State {
            stage: Stage::Ready,
            pr: Some(Pr { url: "https://github.com/o/r/pull/1".into(), ..Pr::default() }),
            files,
            graph: Some(Graph { groups: vec![Group { id: "g".into(), title: "All".into(), summary: String::new(), files: paths.clone(), file_order: paths }], ..Graph::default() }),
            ..State::default()
        };
        let md = markdown(&st, false);
        assert!(approx_tokens(&md) <= 15_000, "{} tokens", approx_tokens(&md));
        for h in &hot {
            assert!(md.contains(&format!("`{h}`")), "missing {h}");
        }
    }

    #[test]
    fn diff_collapses_noise() {
        let mut st = fixture();
        let f = st.files[2].clone();
        let c = file_diff(&st, &f, true);
        assert!(c.contains("[noise hunk collapsed: moved, moved to a.rs:3 (2 changed lines)]"));
        let full = file_diff(&st, &f, false);
        assert!(full.contains("    2 +new") && full.contains("      -old"));
        // line-level noise run
        st.files[0].hunks[0].lines[1].noise = true;
        st.files[0].hunks[0].lines[2].noise = true;
        let c = file_diff(&st, &st.files[0].clone(), true);
        assert!(c.contains("[2 noise lines collapsed]"), "{c}");
        assert!(c.contains("# thread at line 2 (unresolved) @bob: why?"));
        assert!(c.contains("# risk: high because reasons"));
    }

    #[test]
    fn safe_paths() {
        assert_eq!(safe_rel_path("a/b.rs"), Some(PathBuf::from("a/b.rs")));
        assert_eq!(safe_rel_path("./a/./b"), Some(PathBuf::from("a/b")));
        for bad in ["", "/etc/passwd", "../x", "a/../../x", "a/..", "..", "a\0b", "\\x"] {
            assert_eq!(safe_rel_path(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn write_out_creates_files_and_never_escapes() {
        let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("target").join("digest-test");
        let _ = std::fs::remove_dir_all(&base);
        let dir = base.join("out");
        let mut st = fixture();
        st.files.push(file("../evil.rs", "low", 1, 1));
        st.files.push(file("/abs.rs", "low", 1, 1));
        let warns = write_out(&dir, &st, false, None).unwrap();
        assert_eq!(warns.len(), 2, "{warns:?}");
        assert!(dir.join("digest.md").is_file() && dir.join("digest.json").is_file());
        assert!(dir.join("files/src/a.rs.diff").is_file());
        assert!(dir.join("full/tests/t.rs.diff").is_file());
        assert!(!base.join("evil.rs.diff").exists() && !base.join("evil.rs").exists());
        // rerun overwrites cleanly
        assert!(write_out(&dir, &st, false, None).is_ok());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn since_review_folds_other_files() {
        let mut st = fixture();
        st.since_review = Some(SinceReview { commit: "abc".into(), reviewed_at: "t".into(), commits: vec!["x".into()], files: vec!["src/b.rs".into()] });
        let md = markdown(&st, true);
        assert!(md.contains("`src/b.rs` +3"));
        assert!(!md.contains("- `src/a.rs` +30"));
        assert!(md.contains("unchanged since your last review"));
    }

    fn scratch(name: &str) -> PathBuf {
        let d = Path::new(env!("CARGO_MANIFEST_DIR")).join("target").join("digest-test-marker").join(name);
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn out_dir_marker_protects_user_files() {
        // a user directory with its own files/ and full/ is refused and untouched
        let d = scratch("user");
        std::fs::create_dir_all(d.join("files")).unwrap();
        std::fs::create_dir_all(d.join("full")).unwrap();
        std::fs::write(d.join("files/notes.txt"), "mine").unwrap();
        std::fs::write(d.join("full/keep.rs"), "mine").unwrap();
        assert!(matches!(prepare_out(&d), Err(OutError::Refused(_))));
        assert!(matches!(write_out(&d, &fixture(), false, None), Err(OutError::Refused(_))));
        assert!(d.join("files/notes.txt").is_file() && d.join("full/keep.rs").is_file());
        assert!(!d.join(MARKER).exists() && !d.join("digest.md").exists());
        // other unknown content is refused too
        let d2 = scratch("other");
        std::fs::create_dir_all(&d2).unwrap();
        std::fs::write(d2.join("readme.md"), "mine").unwrap();
        assert!(matches!(prepare_out(&d2), Err(OutError::Refused(_))));
        // a git checkout root is refused unless it carries the marker
        let g = scratch("git");
        std::fs::create_dir_all(g.join(".git")).unwrap();
        assert!(matches!(prepare_out(&g), Err(OutError::Refused(m)) if m.contains("git checkout")));
        std::fs::write(g.join(MARKER), "").unwrap();
        assert!(prepare_out(&g).is_ok());
        // old vpr output (only .diff files, no marker) is accepted, gets the marker, and is then cleared
        let o = scratch("old");
        std::fs::create_dir_all(o.join("files/src")).unwrap();
        std::fs::write(o.join("files/src/a.rs.diff"), "x").unwrap();
        std::fs::write(o.join("digest.md"), "old").unwrap();
        assert!(prepare_out(&o).is_ok() && o.join(MARKER).is_file());
        std::fs::write(o.join("files/stale.txt"), "x").unwrap();
        assert!(prepare_out(&o).is_ok(), "marked dirs are cleared");
        assert!(!o.join("files/stale.txt").exists());
        // fresh and empty dirs work; context/ is written and cleared on the next run
        let f = scratch("fresh");
        let ctx = crate::context::FileContext { files: vec![("src/a.rs".into(), "fn a() {}\n".into())], ..Default::default() };
        write_out(&f, &fixture(), false, Some(&ctx)).unwrap();
        assert_eq!(std::fs::read_to_string(f.join("context/src/a.rs")).unwrap(), "fn a() {}\n");
        write_out(&f, &fixture(), false, None).unwrap();
        assert!(!f.join("context/src/a.rs").exists());
        // digest.md is exactly what stdout prints
        assert_eq!(std::fs::read_to_string(f.join("digest.md")).unwrap(), markdown_text(&fixture(), false));
        let _ = std::fs::remove_dir_all(f.parent().unwrap());
    }

    #[test]
    fn suggestion_fence_outgrows_backticks() {
        assert_eq!(fence_for("plain"), "```");
        assert_eq!(fence_for("a ``` b"), "````");
        assert_eq!(fence_for("`````x"), "``````");
        let mut st = fixture();
        let f = &mut st.reviews.get_mut("claude").unwrap().result.as_mut().unwrap().findings[0];
        f.suggestion = Some(Suggestion { replacement: "let s = \"```\";".into(), start_line: 2, end_line: 2 });
        let md = markdown(&st, false);
        assert!(md.contains("    ````\n    let s = \"```\";\n    ````"), "{md}");
    }

    fn pattern_fixture() -> State {
        let mut st = fixture();
        // exemplar is all-noise (substitution only) and low risk; member is the same
        let mut ex = file("src/ex.rs", "low", 2, 2);
        ex.noise_ratio = 1.0;
        ex.hunks[0].noise = Some(Noise { kind: "rename".into(), detail: "a -> b".into() });
        let mut mem = ex.clone();
        mem.path = "src/mem.rs".into();
        let mut out = file("src/out.rs", "low", 3, 3);
        out.noise_ratio = 1.0;
        out.hunks[0].noise = Some(Noise { kind: "rename".into(), detail: "a -> b".into() });
        st.files.extend([ex, mem, out]);
        st.patterns = vec![Pattern { id: "p1".into(), label: "a to b".into(), files: vec!["src/ex.rs".into(), "src/mem.rs".into(), "src/out.rs".into()], exemplar: "src/ex.rs".into(), outliers: vec!["src/out.rs".into()], substitution: Some("a -> b".into()) }];
        let g = st.graph.as_mut().unwrap();
        g.groups[0].files.extend(["src/ex.rs".into(), "src/mem.rs".into(), "src/out.rs".into()]);
        st
    }

    #[test]
    fn pattern_exemplar_is_listed_and_substitution_only_is_labelled() {
        let md = markdown(&pattern_fixture(), false);
        // group 2 ("Core") holds the pattern files: exemplar and outlier are listed, never called noise
        assert!(md.contains("- `src/ex.rs` +2"), "{md}");
        assert!(md.contains("- `src/out.rs` +3"), "{md}");
        assert!(md.contains("[pattern p1 exemplar]") && md.contains("[noise 100% substitution]"), "{md}");
        // the member is folded as a substitution-only pattern member, not as moved/whitespace/rename noise
        assert!(md.contains("pattern p1 (substitution only)"), "{md}");
        assert!(md.contains("1 noise-only file"), "only src/moved.rs is real noise: {md}");
        assert!(!md.contains("`src/mem.rs`: ") || !md.contains("noise-only file (moved/whitespace/rename, skip): `src/mem.rs`"));
        // json agrees on roles
        let v = json(&pattern_fixture());
        assert!(v["files"].as_array().unwrap().iter().any(|f| f["path"] == "src/ex.rs" && f["pattern"]["role"] == "exemplar"));
    }

    #[test]
    fn first_group_files_are_always_listed_individually() {
        let mut st = pattern_fixture();
        st.graph.as_mut().unwrap().review_order = vec!["g1".into(), "g2".into()];
        let md = markdown(&st, false);
        // g1 now comes first: its all-noise and member files are individual lines
        assert!(md.contains("- `src/moved.rs` +5"), "{md}");
        assert!(md.contains("- `src/mem.rs` +2"), "{md}");
    }

    #[test]
    fn symlinked_outputs_are_refused() {
        use std::os::unix::fs::symlink;
        let victim = scratch("victim");
        std::fs::create_dir_all(&victim).unwrap();
        let target = victim.join("secret.txt");
        std::fs::write(&target, "keep").unwrap();
        // digest.md is a symlink to a file elsewhere: refused, target untouched
        let d = scratch("symlink-md");
        std::fs::create_dir_all(&d).unwrap();
        symlink(&target, d.join("digest.md")).unwrap();
        assert!(matches!(prepare_out(&d), Err(OutError::Refused(_))));
        assert!(matches!(write_out(&d, &fixture(), false, None), Err(OutError::Refused(_))));
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "keep");
        // a symlinked marker does not make the directory "owned"
        let d2 = scratch("symlink-marker");
        std::fs::create_dir_all(&d2).unwrap();
        std::fs::write(d2.join("mine.txt"), "x").unwrap();
        symlink(&target, d2.join(MARKER)).unwrap();
        assert!(matches!(prepare_out(&d2), Err(OutError::Refused(_))));
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "keep");
        // write_atomic never follows a link at the target
        let l = victim.join("link");
        symlink(&target, &l).unwrap();
        assert!(write_atomic(&l, "pwned").is_err());
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "keep");
        // and replaces a regular file in place
        write_atomic(&target, "new").unwrap();
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "new");
        let _ = std::fs::remove_dir_all(&victim);
        let _ = std::fs::remove_dir_all(&d);
        let _ = std::fs::remove_dir_all(&d2);
    }

    #[test]
    fn warnings_cover_failed_context_and_excluded_files() {
        let mut st = State { review_context: Some(ReviewContext { fetched: 2, failed: 38, reason: "Bitbucket returned 404".into() }), ..State::default() };
        let mut lock = file("yarn.lock", "low", 0, 0);
        lock.truncated = true;
        lock.note = "excluded from Bitbucket's diff".into();
        st.files = vec![lock];
        let w = warnings(&st);
        assert!(w[0].contains("38 of 40") && w[0].contains("Bitbucket returned 404"), "{w:?}");
        assert!(w[1].contains("1 file excluded from Bitbucket's diff") && w[1].contains("yarn.lock"), "{w:?}");
        assert!(json(&st)["warnings"].as_array().unwrap().len() == 2);
        assert!(markdown(&st, false).contains("38 of 40"));
        st.review_context = Some(ReviewContext { fetched: 5, failed: 0, reason: String::new() });
        assert_eq!(warnings(&st).len(), 1);
    }

    #[test]
    fn a_failed_run_leaves_no_output_directory_behind() {
        let t = tempfile::tempdir().unwrap();
        let out = t.path().join("o");
        check_out(&out).unwrap();
        assert!(!out.exists(), "validation alone creates nothing");
        init_out(&out).unwrap();
        assert!(out.join("files").is_dir() && out.join("full").is_dir() && out.join(MARKER).is_file());
    }
}
