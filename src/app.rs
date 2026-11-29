//! Shared in-memory application state and the background pipeline
//! (fetch -> categorize -> relate -> ready), Opus review, commit lookups and the new-commit watcher.

use crate::model::*;
use crate::url::{self, PrRef};
use crate::{ai, analyze, provider};
use anyhow::{anyhow, bail, Result};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};
use tokio::sync::{watch, Semaphore};
use tokio::task::{JoinHandle, JoinSet};

#[derive(Clone, Debug)]
pub struct Opts {
    pub concurrency: usize,
    pub haiku_model: String,
    pub sonnet_model: String,
    pub opus_model: String,
    pub auto_opus: bool,
    pub watch_interval: Duration,
}

#[derive(Default)]
pub struct AppState {
    pub state: State,
    started: Option<Instant>,
    finished_ms: Option<u64>,
    pr_ref: Option<PrRef>,
    commit_cache: HashMap<String, CommitDetail>,
}

#[derive(Default)]
struct Tasks {
    pipeline: Option<JoinHandle<()>>,
    watcher: Option<JoinHandle<()>>,
    review: Option<JoinHandle<()>>,
}

pub struct Shared {
    inner: RwLock<AppState>,
    tx: watch::Sender<u64>,
    pub opts: Opts,
    tasks: Mutex<Tasks>,
}

pub fn now_iso() -> String {
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0) as i64;
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    // Howard Hinnant's civil_from_days
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z", rem / 3600, (rem % 3600) / 60, rem % 60)
}

impl Shared {
    pub fn new(opts: Opts) -> Arc<Shared> {
        let (tx, _rx) = watch::channel(0u64);
        Arc::new(Shared { inner: RwLock::new(AppState::default()), tx, opts, tasks: Mutex::new(Tasks::default()) })
    }

    pub fn subscribe(&self) -> watch::Receiver<u64> {
        self.tx.subscribe()
    }

    pub fn snapshot(&self) -> State {
        let g = self.inner.read().unwrap();
        let mut s = g.state.clone();
        s.stats.elapsed_ms = match (g.finished_ms, g.started) {
            (Some(ms), _) => ms,
            (None, Some(t)) => t.elapsed().as_millis() as u64,
            _ => 0,
        };
        s
    }

    pub fn generation(&self) -> u64 {
        self.inner.read().unwrap().state.generation
    }

    /// Apply `f` only if `gen` is still current. Returns whether it was applied.
    fn update(&self, gen: u64, f: impl FnOnce(&mut State)) -> bool {
        let mut g = self.inner.write().unwrap();
        if g.state.generation != gen {
            return false;
        }
        let before = g.state.stage;
        f(&mut g.state);
        let after = g.state.stage;
        if matches!(after, Stage::Ready | Stage::Error) && g.finished_ms.is_none() {
            g.finished_ms = g.started.map(|t| t.elapsed().as_millis() as u64);
        }
        if before != after {
            let msg = match after {
                Stage::Error => g.state.error.clone().unwrap_or_default(),
                Stage::Ready => {
                    let s = &g.state.stats;
                    format!(
                        "{} files, {} AI calls, ${:.3}, {:.1}s{}",
                        g.state.files.len(),
                        s.ai_calls,
                        s.cost_usd,
                        g.finished_ms.unwrap_or(0) as f64 / 1000.0,
                        g.state.error.as_ref().map(|e| format!(" (warning: {e})")).unwrap_or_default()
                    )
                }
                _ => g.state.progress.message.clone(),
            };
            eprintln!("vpr: [{}] {}", after.as_str(), msg);
        }
        drop(g);
        self.tx.send_modify(|v| *v += 1);
        true
    }

    fn abort_tasks(&self) {
        let mut t = self.tasks.lock().unwrap();
        for h in [t.pipeline.take(), t.watcher.take(), t.review.take()].into_iter().flatten() {
            h.abort();
        }
    }

    pub fn shutdown(&self) {
        self.abort_tasks();
    }

    /// Switch to another PR: bump generation, drop in-flight work, start from scratch.
    pub fn open(self: &Arc<Self>, url_str: &str) -> Result<u64> {
        let r = url::parse(url_str)?;
        let gen = {
            let mut g = self.inner.write().unwrap();
            let gen = g.state.generation + 1;
            g.state = State {
                stage: Stage::Fetching,
                generation: gen,
                progress: Progress { done: 0, total: 0, message: format!("Fetching {}", r.canonical_url()) },
                ..State::default()
            };
            g.started = Some(Instant::now());
            g.finished_ms = None;
            g.pr_ref = Some(r.clone());
            g.commit_cache.clear();
            gen
        };
        self.abort_tasks();
        eprintln!("vpr: [fetching] {}", r.canonical_url());
        self.tx.send_modify(|v| *v += 1);
        let me = self.clone();
        let h = tokio::spawn(async move { me.pipeline(gen, r).await });
        self.tasks.lock().unwrap().pipeline = Some(h);
        Ok(gen)
    }

    async fn pipeline(self: Arc<Self>, gen: u64, r: PrRef) {
        if let Err(e) = self.run_pipeline(gen, &r).await {
            let msg = format!("{e:#}");
            self.update(gen, |s| {
                s.stage = Stage::Error;
                s.error = Some(msg);
            });
        }
    }

    async fn run_pipeline(self: &Arc<Self>, gen: u64, r: &PrRef) -> Result<()> {
        // ---- fetching
        let fetched = provider::fetch(r).await?;
        let provider::Fetched { pr, mut files } = fetched;
        for f in files.iter_mut() {
            f.analysis = analyze::deterministic_analysis(f);
        }
        let total = files.len() as u32;
        let pre_done = files.iter().filter(|f| f.analysis.is_some()).count() as u32;
        let head = pr.commits_list.last().map(|c| c.sha.clone()).unwrap_or_default();
        let watch = Watch { head_sha: head.clone(), latest_head_sha: head, new_commits: vec![], checked_at: now_iso() };
        let (pr2, files2) = (pr.clone(), files.clone());
        if !self.update(gen, move |s| {
            s.pr = Some(pr2);
            s.files = files2;
            s.watch = Some(watch);
            s.stage = Stage::Categorizing;
            s.progress = Progress {
                done: pre_done,
                total,
                message: format!("Categorizing files with Haiku ({pre_done}/{total})"),
            };
        }) {
            return Ok(());
        }
        self.start_watcher(gen, r.clone());

        // ---- categorizing (Haiku)
        let mut warnings: Vec<String> = Vec::new();
        let batches = make_batches(&files);
        let ctx = Arc::new(ai::pr_context(&pr));
        let sem = Arc::new(Semaphore::new(self.opts.concurrency.max(1)));
        let mut set: JoinSet<BatchOutcome> = JoinSet::new();
        for batch in batches {
            let model = self.opts.haiku_model.clone();
            let ctx = ctx.clone();
            let sem = sem.clone();
            let batch_files: Vec<(usize, FileDiff)> = batch.iter().map(|&i| (i, files[i].clone())).collect();
            set.spawn(async move {
                let _permit = sem.acquire_owned().await.ok();
                run_batch(&model, &ctx, batch_files).await
            });
        }
        let mut done = pre_done;
        let mut failed = 0usize;
        let mut first_err: Option<String> = None;
        while let Some(res) = set.join_next().await {
            let out = match res {
                Ok(o) => o,
                Err(e) => {
                    warnings.push(format!("a Haiku task crashed: {e}"));
                    continue;
                }
            };
            done += out.size as u32;
            failed += out.failed;
            if first_err.is_none() {
                first_err = out.err.clone();
            }
            for (i, a) in &out.analyses {
                files[*i].analysis = Some(a.clone());
            }
            let analyses = out.analyses;
            let (calls, cost) = (out.calls, out.cost);
            let current = self.update(gen, |s| {
                for (i, a) in analyses {
                    if let Some(f) = s.files.get_mut(i) {
                        f.analysis = Some(a);
                    }
                }
                s.stats.ai_calls += calls;
                s.stats.cost_usd += cost;
                s.progress = Progress { done, total, message: format!("Categorizing files with Haiku ({done}/{total})") };
            });
            if !current {
                return Ok(());
            }
        }
        if failed > 0 {
            warnings.push(format!(
                "Haiku analysis failed for {failed} file(s){}",
                first_err.map(|e| format!(": {e}")).unwrap_or_default()
            ));
        }

        // ---- relating (Sonnet)
        if !self.update(gen, |s| {
            s.stage = Stage::Relating;
            s.progress = Progress { done: 0, total: 1, message: "Grouping files and finding relationships with Sonnet".into() };
        }) {
            return Ok(());
        }
        let hints = analyze::find_hints(&files);
        let graph = if files.is_empty() {
            Graph::default()
        } else {
            match ai::sonnet(&self.opts.sonnet_model, &pr, &files, &hints).await {
                Ok((g, call)) => {
                    let (c, d) = (call.cost, call.duration_ms);
                    let _ = d;
                    self.update(gen, |s| {
                        s.stats.ai_calls += 1;
                        s.stats.cost_usd += c;
                    });
                    g
                }
                Err(e) => {
                    warnings.push(format!("Sonnet grouping failed, showing a fallback grouping by directory: {e:#}"));
                    analyze::fallback_graph(&files, &hints)
                }
            }
        };
        let err = if warnings.is_empty() { None } else { Some(warnings.join("; ")) };
        if !self.update(gen, move |s| {
            s.graph = Some(graph);
            s.stage = Stage::Ready;
            s.error = err;
            s.progress = Progress { done: 1, total: 1, message: "Ready".into() };
        }) {
            return Ok(());
        }
        if self.opts.auto_opus {
            let _ = self.start_review();
        }
        Ok(())
    }

    // ------------------------------------------------------------ Opus review

    /// Start the Opus review. Idempotent while running.
    pub fn start_review(self: &Arc<Self>) -> Result<(), String> {
        let (gen, pr, graph, files) = {
            let mut g = self.inner.write().unwrap();
            if g.state.review.status == ReviewStatus::Running {
                return Ok(());
            }
            let (Some(pr), Some(graph)) = (g.state.pr.clone(), g.state.graph.clone()) else {
                return Err("the PR analysis is not ready yet".into());
            };
            if g.state.stage != Stage::Ready {
                return Err("the PR analysis is not ready yet".into());
            }
            g.state.review = Review { status: ReviewStatus::Running, error: None, result: None };
            (g.state.generation, pr, graph, g.state.files.clone())
        };
        self.tx.send_modify(|v| *v += 1);
        eprintln!("vpr: [review] Opus review started");
        let me = self.clone();
        let model = self.opts.opus_model.clone();
        let h = tokio::spawn(async move {
            let t0 = Instant::now();
            match ai::opus(&model, &pr, &graph, &files).await {
                Ok((result, call)) => {
                    let n = result.findings.len();
                    me.update(gen, |s| {
                        s.stats.ai_calls += 1;
                        s.stats.cost_usd += call.cost;
                        s.review = Review { status: ReviewStatus::Done, error: None, result: Some(result) };
                    });
                    eprintln!("vpr: [review] done in {:.1}s, {n} findings", t0.elapsed().as_secs_f64());
                }
                Err(e) => {
                    let msg = format!("{e:#}");
                    eprintln!("vpr: [review] failed: {msg}");
                    me.update(gen, |s| s.review = Review { status: ReviewStatus::Error, error: Some(msg), result: None });
                }
            }
        });
        self.tasks.lock().unwrap().review = Some(h);
        Ok(())
    }

    // ------------------------------------------------------------ commits

    pub async fn commit_detail(self: &Arc<Self>, sha: &str) -> Result<CommitDetail> {
        if !provider::is_hex_sha(sha) {
            bail!("invalid commit sha");
        }
        let sha = sha.to_ascii_lowercase();
        let (gen, r, full) = {
            let g = self.inner.read().unwrap();
            let r = g.pr_ref.clone().ok_or_else(|| anyhow!("no PR is loaded"))?;
            let known = g
                .state
                .pr
                .iter()
                .flat_map(|p| p.commits_list.iter())
                .chain(g.state.watch.iter().flat_map(|w| w.new_commits.iter()))
                .find(|c| c.sha.to_ascii_lowercase().starts_with(&sha))
                .map(|c| c.sha.clone());
            let full = known.unwrap_or(sha.clone());
            if let Some(d) = g.commit_cache.get(&full) {
                return Ok(d.clone());
            }
            (g.state.generation, r, full)
        };
        let detail = provider::fetch_commit(&r, &full).await?;
        let paths: Vec<String> = detail.files.iter().map(|f| f.path.clone()).collect();
        let d2 = detail.clone();
        let mut g = self.inner.write().unwrap();
        if g.state.generation == gen {
            g.commit_cache.insert(full.clone(), d2);
            let st = &mut g.state;
            let in_pr = st.pr.iter_mut().flat_map(|p| p.commits_list.iter_mut());
            let in_new = st.watch.iter_mut().flat_map(|w| w.new_commits.iter_mut());
            for c in in_pr.chain(in_new) {
                if c.sha == full {
                    c.files = Some(paths.clone());
                }
            }
            drop(g);
            self.tx.send_modify(|v| *v += 1);
        }
        Ok(detail)
    }

    // ------------------------------------------------------------ new-commit watch

    fn start_watcher(self: &Arc<Self>, gen: u64, r: PrRef) {
        let me = self.clone();
        let interval = self.opts.watch_interval;
        let h = tokio::spawn(async move {
            loop {
                tokio::time::sleep(interval).await;
                if me.generation() != gen {
                    return;
                }
                me.watch_once(gen, &r).await;
            }
        });
        self.tasks.lock().unwrap().watcher = Some(h);
    }

    async fn watch_once(&self, gen: u64, r: &PrRef) {
        let known = {
            let g = self.inner.read().unwrap();
            match &g.state.watch {
                Some(w) => w.head_sha.clone(),
                None => return,
            }
        };
        let Ok(hc) = provider::check_head(r, &known).await else { return };
        self.update(gen, |s| {
            let analyzed: HashSet<String> =
                s.pr.iter().flat_map(|p| p.commits_list.iter()).map(|c| c.sha.clone()).collect();
            if let Some(w) = s.watch.as_mut() {
                apply_head_check(w, &analyzed, hc, now_iso());
            }
        });
    }
}

/// Fold a head poll into the watch state: `new_commits` = commits the analysis has not seen.
pub fn apply_head_check(w: &mut Watch, analyzed: &HashSet<String>, hc: provider::HeadCheck, now: String) {
    w.checked_at = now;
    if hc.head_sha.is_empty() || hc.head_sha == w.head_sha {
        w.latest_head_sha = w.head_sha.clone();
        w.new_commits.clear();
        return;
    }
    w.latest_head_sha = hc.head_sha.clone();
    let keep: HashMap<String, Option<Vec<String>>> =
        w.new_commits.iter().map(|c| (c.sha.clone(), c.files.clone())).collect();
    w.new_commits = hc
        .commits
        .into_iter()
        .filter(|c| !analyzed.contains(&c.sha))
        .map(|mut c| {
            if let Some(f) = keep.get(&c.sha) {
                c.files = f.clone();
            }
            c
        })
        .collect();
    if w.new_commits.is_empty() {
        // Head moved but no unseen commits were reported (e.g. force-push to an older commit).
        w.new_commits.push(Commit::new(&hc.head_sha, "(head changed)", "", &w.checked_at));
    }
}

// ---------------------------------------------------------------- Haiku batching

/// Group files needing AI into batches: big diffs alone, tiny ones together.
pub fn make_batches(files: &[FileDiff]) -> Vec<Vec<usize>> {
    const TINY: usize = 1500;
    const MAX_FILES: usize = 5;
    const MAX_CHARS: usize = 6000;
    let size = |f: &FileDiff| -> usize {
        f.hunks.iter().map(|h| h.header.len() + h.lines.iter().map(|l| l.text.len() + 1).sum::<usize>()).sum()
    };
    let mut batches: Vec<Vec<usize>> = Vec::new();
    let mut cur: Vec<usize> = Vec::new();
    let mut cur_chars = 0usize;
    for (i, f) in files.iter().enumerate() {
        if f.analysis.is_some() {
            continue;
        }
        let sz = size(f);
        if sz > TINY {
            batches.push(vec![i]);
            continue;
        }
        if !cur.is_empty() && (cur.len() >= MAX_FILES || cur_chars + sz > MAX_CHARS) {
            batches.push(std::mem::take(&mut cur));
            cur_chars = 0;
        }
        cur.push(i);
        cur_chars += sz;
    }
    if !cur.is_empty() {
        batches.push(cur);
    }
    batches
}

struct BatchOutcome {
    size: usize,
    analyses: Vec<(usize, Analysis)>,
    failed: usize,
    err: Option<String>,
    calls: u32,
    cost: f64,
}

async fn run_batch(model: &str, ctx: &str, files: Vec<(usize, FileDiff)>) -> BatchOutcome {
    let size = files.len();
    let mut remaining = files;
    let mut out = BatchOutcome { size, analyses: vec![], failed: 0, err: None, calls: 0, cost: 0.0 };
    for _attempt in 0..2 {
        if remaining.is_empty() {
            break;
        }
        let refs: Vec<&FileDiff> = remaining.iter().map(|(_, f)| f).collect();
        out.calls += 1;
        match ai::haiku_batch(model, ctx, &refs).await {
            Ok((got, call)) => {
                out.cost += call.cost;
                for (path, a) in got {
                    if let Some(pos) = remaining.iter().position(|(_, f)| f.path == path) {
                        let (i, _) = remaining.remove(pos);
                        out.analyses.push((i, a));
                    }
                }
                if !remaining.is_empty() {
                    out.err = Some("model omitted some files in its answer".into());
                }
            }
            Err(e) => out.err = Some(format!("{e:#}")),
        }
    }
    out.failed = remaining.len();
    if out.failed == 0 {
        out.err = None;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diff::parse_unified;

    #[test]
    fn iso_time_shape() {
        let s = now_iso();
        assert_eq!(s.len(), 20);
        assert!(s.starts_with("20") && s.ends_with('Z'));
    }

    #[test]
    fn watch_detects_new_commits() {
        let c = |sha: &str| Commit::new(sha, "m", "a", "d");
        let analyzed: HashSet<String> = ["aaaaaaa1", "bbbbbbb2"].iter().map(|s| s.to_string()).collect();
        let mut w = Watch { head_sha: "bbbbbbb2".into(), latest_head_sha: "bbbbbbb2".into(), ..Default::default() };
        // unchanged head
        let hc = provider::HeadCheck { head_sha: "bbbbbbb2".into(), commits: vec![] };
        apply_head_check(&mut w, &analyzed, hc, "t1".into());
        assert!(w.new_commits.is_empty());
        assert_eq!(w.checked_at, "t1");
        // two new commits
        let hc = provider::HeadCheck {
            head_sha: "ddddddd4".into(),
            commits: vec![c("aaaaaaa1"), c("bbbbbbb2"), c("ccccccc3"), c("ddddddd4")],
        };
        apply_head_check(&mut w, &analyzed, hc, "t2".into());
        assert_eq!(w.latest_head_sha, "ddddddd4");
        assert_eq!(w.head_sha, "bbbbbbb2");
        assert_eq!(w.new_commits.iter().map(|c| c.sha.as_str()).collect::<Vec<_>>(), vec!["ccccccc3", "ddddddd4"]);
        // force-push back: head moves but nothing unseen
        let hc = provider::HeadCheck { head_sha: "aaaaaaa1".into(), commits: vec![c("aaaaaaa1")] };
        apply_head_check(&mut w, &analyzed, hc, "t3".into());
        assert_eq!(w.new_commits.len(), 1);
    }

    #[test]
    fn batching() {
        let mut t = String::new();
        for i in 0..7 {
            t.push_str(&format!("diff --git a/s{i}.rs b/s{i}.rs\n--- a/s{i}.rs\n+++ b/s{i}.rs\n@@ -1 +1 @@\n-a\n+b\n"));
        }
        t.push_str("diff --git a/big.rs b/big.rs\n--- a/big.rs\n+++ b/big.rs\n@@ -1 +1,100 @@\n");
        for _ in 0..100 {
            t.push_str("+0123456789012345678901234567890\n");
        }
        let files = parse_unified(&t);
        let b = make_batches(&files);
        assert_eq!(b.len(), 3); // 5 tiny + 2 tiny + big alone
        assert_eq!(b.iter().map(|x| x.len()).sum::<usize>(), 8);
        assert!(b.iter().any(|x| x == &vec![7]));
    }
}
