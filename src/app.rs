//! Shared in-memory application state and the background pipeline
//! (fetch -> categorize -> relate -> ready), Opus review, commit lookups and the new-commit watcher.

use crate::model::*;
use crate::url::{self, PrRef};
use crate::{ai, analyze, noise, provider};
use anyhow::{anyhow, bail, Result};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};
use tokio::sync::{watch, Semaphore};
use tokio::task::{Id, JoinHandle, JoinSet};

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
    /// The tasks lock is held across bump + abort + spawn + store so two concurrent opens cannot
    /// interleave and leave an old pipeline running.
    pub fn open(self: &Arc<Self>, url_str: &str) -> Result<u64> {
        let r = url::parse(url_str)?;
        let mut t = self.tasks.lock().unwrap();
        for h in [t.pipeline.take(), t.watcher.take(), t.review.take()].into_iter().flatten() {
            h.abort();
        }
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
        eprintln!("vpr: [fetching] {}", r.canonical_url());
        self.tx.send_modify(|v| *v += 1);
        let me = self.clone();
        t.pipeline = Some(tokio::spawn(async move { me.pipeline(gen, r).await }));
        Ok(gen)
    }

    /// Store a task handle only if its generation is still current (else kill it).
    fn store_task(&self, gen: u64, h: JoinHandle<()>, slot: impl FnOnce(&mut Tasks, JoinHandle<()>)) {
        let mut t = self.tasks.lock().unwrap();
        if self.generation() == gen {
            slot(&mut t, h);
        } else {
            h.abort();
        }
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
        noise::annotate_noise(&mut files);
        let patterns = noise::find_patterns(&files);
        noise::add_pattern_hints(&mut files, &patterns);
        let mut warnings: Vec<String> = Vec::new();
        if files.is_empty() && pr.additions + pr.deletions > 0 {
            warnings.push(format!(
                "The diff came back empty although the PR reports +{}/-{} changed lines; nothing can be analysed or reviewed. \
                 Try again, or check access to the repository.",
                pr.additions, pr.deletions
            ));
        }
        let total = files.len() as u32;
        let pre_done = files.iter().filter(|f| f.analysis.is_some()).count() as u32;
        let head = if pr.head_sha.is_empty() { pr.commits_list.last().map(|c| c.sha.clone()).unwrap_or_default() } else { pr.head_sha.clone() };
        let watch = Watch { head_sha: head.clone(), latest_head_sha: head.clone(), new_commits: vec![], checked_at: now_iso() };
        let (pr2, files2, pats2) = (pr.clone(), files.clone(), patterns.clone());
        let err0 = if warnings.is_empty() { None } else { Some(warnings.join("; ")) };
        if !self.update(gen, move |s| {
            s.pr = Some(pr2);
            s.files = files2;
            s.watch = Some(watch);
            s.patterns = pats2;
            s.error = err0;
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

        let sem = Arc::new(Semaphore::new(self.opts.concurrency.max(1)));
        // Everything that must not delay the graph runs here and updates the state itself.
        let mut side: JoinSet<Side> = JoinSet::new();

        // since your last review (GitHub only)
        {
            let (me, r2, head2) = (self.clone(), r.clone(), head.clone());
            let paths: HashSet<String> = files.iter().map(|f| f.path.clone()).collect();
            side.spawn(async move {
                match provider::since_review(&r2, &head2, &paths).await {
                    Ok(Some(sr)) => {
                        me.update(gen, |s| s.since_review = Some(sr));
                    }
                    Ok(None) => {}
                    Err(e) => eprintln!("vpr: since-review unavailable: {e:#}"),
                }
                Side::Other
            });
        }
        // review-once pattern labels (Haiku, one call per cluster, biggest first)
        for p in patterns.iter().take(MAX_LABELLED_PATTERNS) {
            let Some(ex) = files.iter().find(|f| f.path == p.exemplar).cloned() else { continue };
            let (me, pr2, p2, sem2, model) = (self.clone(), pr.clone(), p.clone(), sem.clone(), self.opts.haiku_model.clone());
            side.spawn(async move {
                let _permit = sem2.acquire_owned().await.ok();
                match ai::pattern_label(&model, &pr2, &p2, std::slice::from_ref(&ex)).await {
                    Ok((label, call)) => {
                        me.update(gen, |s| {
                            s.stats.ai_calls += 1;
                            s.stats.cost_usd += call.cost;
                            if let Some(p) = s.patterns.iter_mut().find(|p| p.id == p2.id) {
                                p.label = label;
                            }
                        });
                    }
                    Err(e) => eprintln!("vpr: pattern label failed: {e:#}"),
                }
                Side::Other
            });
        }

        // ---- categorizing (Haiku)
        let batches = make_batches(&files);
        let ctx = Arc::new(ai::pr_context(&pr));
        let mut haiku: JoinSet<BatchOutcome> = JoinSet::new();
        let mut sizes: HashMap<Id, usize> = HashMap::new();
        let ai_total: usize = batches.iter().map(|b| b.len()).sum();
        for batch in batches {
            let model = self.opts.haiku_model.clone();
            let ctx = ctx.clone();
            let sem = sem.clone();
            let n = batch.len();
            let batch_files: Vec<(usize, FileDiff)> = batch.iter().map(|&i| (i, files[i].clone())).collect();
            let h = haiku.spawn(async move {
                let _permit = sem.acquire_owned().await.ok();
                run_batch(&model, &ctx, batch_files).await
            });
            sizes.insert(h.id(), n);
        }
        drop(files);
        let haiku_started = Instant::now();
        let t_start = haiku_started;
        let mut done = pre_done;
        let mut ai_done = 0usize;
        let mut failed = 0usize;
        let mut crashed = 0usize;
        let mut first_err: Option<String> = None;
        let mut haiku_reported = false;
        let mut sonnet_started = false;
        let mut graph_shown = false;
        let mut ready = false;

        loop {
            // Start Sonnet when Haiku is finished, or when >= 90% is done and 10s have passed.
            let ready_enough = ai_total > 0 && ai_done * 10 >= ai_total * 9;
            if !sonnet_started && (haiku.is_empty() || (ready_enough && haiku_started.elapsed() >= SONNET_EARLY_AFTER)) {
                sonnet_started = true;
                eprintln!("vpr: [timing] sonnet stage starts at {:.1}s ({ai_done}/{ai_total} haiku files done)", t_start.elapsed().as_secs_f64());
                let Some((pr_now, files_now)) = self.snapshot_for(gen) else { return Ok(()) };
                let pending = files_now.iter().filter(|f| f.analysis.is_none()).count();
                if !self.update(gen, |s| {
                    s.stage = Stage::Relating;
                    s.progress = Progress {
                        done: 0,
                        total: 1,
                        message: if pending > 0 {
                            format!("Grouping files and finding relationships with Sonnet ({pending} files still being summarised)")
                        } else {
                            "Grouping files and finding relationships with Sonnet".into()
                        },
                    };
                }) {
                    return Ok(());
                }
                let model = self.opts.sonnet_model.clone();
                {
                    let (pr_g, files_g, model_g) = (pr_now.clone(), files_now.clone(), model.clone());
                    side.spawn(async move {
                        let hints = analyze::find_hints(&files_g);
                        if files_g.is_empty() {
                            return Side::Graph(Ok((Graph::default(), None)), hints, files_g);
                        }
                        let r = ai::sonnet(&model_g, &pr_g, &files_g, &hints).await.map(|(g, c)| (g, Some(c)));
                        Side::Graph(r, hints, files_g)
                    });
                }
                {
                    let me = self.clone();
                    side.spawn(async move {
                        match ai::description_check(&model, &pr_now, &files_now).await {
                            Ok(Some((dc, call))) => {
                                me.update(gen, |s| {
                                    s.stats.ai_calls += 1;
                                    s.stats.cost_usd += call.cost;
                                    s.description_check = Some(dc);
                                });
                            }
                            Ok(None) => {}
                            Err(e) => eprintln!("vpr: description check failed: {e:#}"),
                        }
                        Side::Other
                    });
                }
            }

            if haiku.is_empty() && !haiku_reported {
                haiku_reported = true;
                eprintln!("vpr: [timing] haiku done after {:.1}s ({ai_total} files via AI)", t_start.elapsed().as_secs_f64());
                if crashed > 0 {
                    warnings.push(format!("{crashed} Haiku task(s) crashed"));
                }
                if failed > 0 {
                    warnings.push(format!(
                        "Haiku analysis failed for {failed} file(s){}",
                        first_err.clone().map(|e| format!(": {e}")).unwrap_or_default()
                    ));
                }
            }
            if graph_shown && haiku.is_empty() && !ready {
                ready = true;
                let err = if warnings.is_empty() { None } else { Some(warnings.join("; ")) };
                if !self.update(gen, move |s| {
                    s.stage = Stage::Ready;
                    s.error = err;
                    s.progress = Progress { done: 1, total: 1, message: "Ready".into() };
                    refresh_untested(s);
                }) {
                    return Ok(());
                }
                if self.opts.auto_opus {
                    let _ = self.start_review();
                }
            }
            if sonnet_started && haiku.is_empty() && side.is_empty() {
                break;
            }

            let wait = if !sonnet_started && ready_enough {
                SONNET_EARLY_AFTER.saturating_sub(haiku_started.elapsed()).max(Duration::from_millis(10))
            } else {
                Duration::from_secs(3600)
            };
            tokio::select! {
                Some(res) = haiku.join_next_with_id(), if !haiku.is_empty() => {
                    let out = match res {
                        Ok((_, o)) => o,
                        Err(e) => {
                            // The task died (panic): still account for its files so progress completes.
                            let n = sizes.get(&e.id()).copied().unwrap_or(0);
                            crashed += 1;
                            done += n as u32;
                            ai_done += n;
                            failed += n;
                            let (d, graph) = (done, graph_shown);
                            if !self.update(gen, |s| s.progress = haiku_progress(s.stage, graph, d, total)) {
                                return Ok(());
                            }
                            continue;
                        }
                    };
                    done += out.size as u32;
                    ai_done += out.size;
                    failed += out.failed;
                    if first_err.is_none() {
                        first_err = out.err.clone();
                    }
                    let analyses = out.analyses;
                    let (calls, cost, d, graph) = (out.calls, out.cost, done, graph_shown);
                    if !self.update(gen, |s| {
                        for (i, a) in analyses {
                            if let Some(f) = s.files.get_mut(i) {
                                f.analysis = Some(a);
                            }
                        }
                        s.stats.ai_calls += calls;
                        s.stats.cost_usd += cost;
                        s.progress = haiku_progress(s.stage, graph, d, total);
                        if graph {
                            refresh_untested(s);
                        }
                    }) {
                        return Ok(());
                    }
                }
                Some(res) = side.join_next(), if !side.is_empty() => {
                    if let Ok(Side::Graph(result, hints, files_used)) = res {
                        let graph = match result {
                            Ok((g, call)) => {
                                if let Some(c) = call {
                                    eprintln!("vpr: [timing] sonnet call {:.1}s (cli-reported), {:.1}s since start", c.duration_ms as f64 / 1000.0, t_start.elapsed().as_secs_f64());
                                    self.update(gen, |s| {
                                        s.stats.ai_calls += 1;
                                        s.stats.cost_usd += c.cost;
                                    });
                                }
                                g
                            }
                            Err(e) => {
                                warnings.push(format!("Sonnet grouping failed, showing a fallback grouping by directory: {e:#}"));
                                analyze::fallback_graph(&files_used, &hints)
                            }
                        };
                        graph_shown = true;
                        let err = if warnings.is_empty() { None } else { Some(warnings.join("; ")) };
                        if !self.update(gen, move |s| {
                            s.graph = Some(graph);
                            s.error = err;
                            refresh_untested(s);
                        }) {
                            return Ok(());
                        }
                    }
                }
                _ = tokio::time::sleep(wait) => {}
            }
        }
        Ok(())
    }

    /// PR + files of the current generation (None if the generation moved on).
    fn snapshot_for(&self, gen: u64) -> Option<(Pr, Vec<FileDiff>)> {
        let g = self.inner.read().unwrap();
        if g.state.generation != gen {
            return None;
        }
        Some((g.state.pr.clone()?, g.state.files.clone()))
    }

    /// Answer a question about the loaded PR (Haiku for a hunk, Sonnet otherwise).
    pub async fn ask(self: &Arc<Self>, req: ai::AskReq) -> Result<ai::AskAnswer, ai::AskError> {
        let (gen, pr, graph, files) = {
            let g = self.inner.read().unwrap();
            let Some(pr) = g.state.pr.clone() else {
                return Err(ai::AskError::Bad("no PR is loaded yet".into()));
            };
            (g.state.generation, pr, g.state.graph.clone(), g.state.files.clone())
        };
        let (ans, call) = ai::ask(&self.opts.haiku_model, &self.opts.sonnet_model, &pr, graph.as_ref(), &files, &req).await?;
        self.update(gen, |s| {
            s.stats.ai_calls += 1;
            s.stats.cost_usd += call.cost;
        });
        Ok(ans)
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
            if g.state.files.is_empty() {
                return Err("this PR has no changed files to review (the diff came back empty)".into());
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
        self.store_task(gen, h, |t, h| t.review = Some(h));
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
        let mut detail = provider::fetch_commit(&r, &full).await?;
        noise::annotate_noise(&mut detail.files);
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
        self.store_task(gen, h, |t, h| t.watcher = Some(h));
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

/// Start the Sonnet stage this long after Haiku started once >= 90% of the Haiku work is done.
const SONNET_EARLY_AFTER: Duration = Duration::from_secs(10);
const MAX_LABELLED_PATTERNS: usize = 10;

enum Side {
    /// Sonnet result (or failure), the regex hints and the file snapshot it was based on.
    Graph(Result<(Graph, Option<ai::Call>)>, Vec<analyze::Hint>, Vec<FileDiff>),
    Other,
}

fn haiku_progress(stage: Stage, graph_shown: bool, done: u32, total: u32) -> Progress {
    let message = if graph_shown {
        format!("Finishing file analysis with Haiku ({done}/{total})")
    } else if stage == Stage::Relating {
        format!("Grouping with Sonnet; Haiku {done}/{total} files done")
    } else {
        format!("Categorizing files with Haiku ({done}/{total})")
    };
    Progress { done, total, message }
}

/// Recompute the deterministic `untested` flags from the current analyses and relationships.
fn refresh_untested(s: &mut State) {
    let rels = s.graph.as_ref().map(|g| g.relationships.clone()).unwrap_or_default();
    let pats = s.patterns.clone();
    noise::mark_untested(&mut s.files, &rels, &pats);
}

// ---------------------------------------------------------------- Haiku batching

/// Group files needing AI into batches: big diffs alone, only truly tiny ones together.
pub fn make_batches(files: &[FileDiff]) -> Vec<Vec<usize>> {
    const TINY: usize = 500;
    const MAX_FILES: usize = 3;
    const MAX_CHARS: usize = 1200;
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
        if sz >= TINY {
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
        match ai::haiku_batch(model, ctx, &refs).await {
            Ok((got, call)) => {
                out.calls += call.calls;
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
            Err(e) => {
                // Only a process that actually ran counts as a call.
                if e.ran {
                    out.calls += 1;
                    out.cost += e.cost;
                }
                out.err = Some(e.msg.clone());
                if e.fatal {
                    break;
                }
            }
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
        assert_eq!(b.len(), 4); // 3 + 3 + 1 tiny, big alone
        assert_eq!(b.iter().map(|x| x.len()).sum::<usize>(), 8);
        assert!(b.iter().any(|x| x == &vec![7]));
        assert!(b.iter().all(|x| x.len() <= 3));
    }
}
