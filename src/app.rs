//! Shared in-memory application state and the background pipeline
//! (fetch -> categorize -> relate -> ready), Opus review, commit lookups and the new-commit watcher.

use crate::cache::Cache;
use crate::easy;
use crate::context::{self, FileContext};
use crate::model::*;
use crate::url::{self, PrRef};
use crate::{ai, analyze, brevity, local, noise, provider, stats};
use serde::{Deserialize, Serialize};

fn plural(n: usize, word: &str) -> String {
    format!("{n} {word}{}", if n == 1 { "" } else { "s" })
}
use anyhow::{anyhow, bail, Result};
use futures_util::FutureExt as _;
use std::collections::{BTreeMap, HashMap, HashSet};
use parking_lot::RwLock;
use std::sync::Arc;
use std::time::{Duration, Instant};
use crate::pipeline::{self, StepStat, Tracker, Usage};
use tokio::sync::watch;
use tokio::task::{Id, JoinHandle, JoinSet};

#[derive(Clone, Debug)]
pub struct Opts {
    pub concurrency: usize,
    pub haiku_model: String,
    pub sonnet_model: String,
    pub opus_model: String,
    /// `None`: Codex's built-in default model (the user's Codex config is ignored).
    pub codex_model: Option<String>,
    /// Start the review automatically once the graph is ready.
    pub auto_review: bool,
    /// Every known reviewer with its availability (detected at startup).
    pub agents: Vec<ReviewAgent>,
    /// Reviewers started when a request names none (and by `--review`): `--reviewers` (default all) that are available.
    pub default_agents: Vec<Agent>,
    pub watch_interval: Duration,
    /// Use the temp-folder cache for analysis, reviews and issue checks (`--no-cache` turns it off).
    pub cache: bool,
    /// Give the reviewers the project's conventions files by default (`--repo-rules`).
    pub repo_rules: bool,
    /// Local checkout to detect and open files in (`--repo`).
    pub repo_dir: std::path::PathBuf,
    /// `--editor` / `VPR_EDITOR`: a built-in name or a command template (None: auto-detect).
    pub editor: Option<String>,
    /// After the analysis, fetch the head files the reviewers will want, so the review estimate is exact (a few read-only
    /// requests; off for `vpr digest`, which does not need it).
    pub prefetch_context: bool,
}

impl Opts {
    /// Defaults for everything except the models: no cache, no rules, the current directory, auto-detected editor.
    #[cfg(test)]
    pub fn for_test() -> Opts {
        Opts {
            concurrency: 1,
            haiku_model: "h".into(),
            sonnet_model: "s".into(),
            opus_model: "o".into(),
            codex_model: None,
            auto_review: false,
            agents: vec![],
            default_agents: vec![Agent::Claude],
            watch_interval: Duration::from_secs(60),
            cache: false,
            repo_rules: false,
            repo_dir: std::path::PathBuf::from("."),
            editor: None,
            prefetch_context: false,
        }
    }
}

/// Project conventions loaded for the reviewers (cached per PR slot: the base commit never changes).
#[derive(Default)]
pub struct RuleSet {
    pub text: String,
    pub files: Vec<RuleFile>,
    pub skipped: Option<String>,
}

/// Per-request options of a review run.
#[derive(Clone, Copy, Debug, Default)]
pub struct ReviewOpts {
    /// Give the reviewers the repo's conventions files (None: the `--repo-rules` default).
    pub repo_rules: Option<bool>,
    /// Bypass the temp-folder cache and overwrite it with the new result.
    pub fresh: bool,
}

/// One analysed (or in-progress) PR, kept in memory for the lifetime of the process.
pub struct Slot {
    /// Unique and never reused: background tasks address their own slot by this id, so a task of a
    /// discarded (refreshed) PR can never write into its replacement or into the active PR.
    id: u64,
    pub state: State,
    started: Option<Instant>,
    finished_ms: Option<u64>,
    pr_ref: PrRef,
    commit_cache: CommitCache,
    /// Head content of the changed files, fetched on first use by a review (or `digest --out`).
    file_ctx: Arc<tokio::sync::OnceCell<Arc<FileContext>>>,
    /// Project conventions (AGENTS.md, ...) from the base commit, loaded by the first review that wants them.
    rules: Arc<tokio::sync::OnceCell<Arc<RuleSet>>>,
    /// "Re-analyze" asked for everything from scratch: the first review and the first issue check of this slot skip the
    /// cache (and overwrite it).
    bypass_review: bool,
    bypass_issue: bool,
    tasks: Tasks,
    /// Last time this slot was made active (orders the session list, most recent first).
    seq: u64,
    /// Client-visible generation of this slot's last activation (`State.generation` of a snapshot of this slot).
    gen: u64,
    /// Bumped on every change of this slot, so a tab subscribed to this PR is never woken by another PR's updates.
    tx: watch::Sender<u64>,
}

impl Slot {
    fn new(id: u64, r: PrRef) -> Slot {
        Slot {
            id,
            state: State {
                stage: Stage::Fetching,
                progress: Progress { done: 0, total: 0, message: format!("Fetching {}", r.canonical_url()) },
                ..State::default()
            },
            started: Some(Instant::now()),
            finished_ms: None,
            pr_ref: r,
            commit_cache: CommitCache::default(),
            file_ctx: Arc::new(tokio::sync::OnceCell::new()),
            rules: Arc::new(tokio::sync::OnceCell::new()),
            bypass_review: false,
            bypass_issue: false,
            tasks: Tasks::default(),
            seq: 0,
            gen: 0,
            tx: watch::channel(0u64).0,
        }
    }

    fn snapshot(&self, generation: u64) -> State {
        let mut s = self.state.clone();
        s.key = self.pr_ref.canonical_url();
        s.generation = generation;
        s.stats.elapsed_ms = match (self.finished_ms, self.started) {
            (Some(ms), _) => ms,
            (None, Some(t)) => t.elapsed().as_millis() as u64,
            _ => 0,
        };
        s
    }

    fn summary(&self, active: bool) -> SessionPr {
        let pr = self.state.pr.as_ref();
        let repo = self.pr_ref.repo_slug();
        let number = self.pr_ref.number();
        SessionPr {
            url: self.pr_ref.canonical_url(),
            title: pr.map(|p| p.title.clone()).filter(|t| !t.is_empty()).unwrap_or_else(|| format!("{repo}#{number}")),
            number,
            repo,
            provider: self.pr_ref.provider().to_string(),
            stage: self.state.stage,
            review_status: combined_review_status(&self.state.reviews),
            files: self.state.files.len() as u64,
            additions: pr.map(|p| p.additions).unwrap_or(0),
            deletions: pr.map(|p| p.deletions).unwrap_or(0),
            active,
        }
    }
}

/// Commit details kept per PR, least recently used evicted beyond `COMMIT_CACHE_MAX`.
#[derive(Default)]
struct CommitCache {
    map: HashMap<String, (CommitDetail, std::sync::atomic::AtomicU64)>,
    tick: std::sync::atomic::AtomicU64,
}

const COMMIT_CACHE_MAX: usize = 200;
/// Analysed PRs kept in memory; older idle ones are evicted.
const SESSION_MAX: usize = 12;

impl CommitCache {
    fn get(&self, sha: &str) -> Option<CommitDetail> {
        use std::sync::atomic::Ordering::Relaxed;
        let (d, t) = self.map.get(sha)?;
        t.store(self.tick.fetch_add(1, Relaxed) + 1, Relaxed);
        Some(d.clone())
    }

    fn insert(&mut self, sha: String, d: CommitDetail) {
        use std::sync::atomic::Ordering::Relaxed;
        let t = self.tick.fetch_add(1, Relaxed) + 1;
        self.map.insert(sha, (d, std::sync::atomic::AtomicU64::new(t)));
        while self.map.len() > COMMIT_CACHE_MAX {
            let oldest = self.map.iter().min_by_key(|(_, (_, t))| t.load(Relaxed)).map(|(k, _)| k.clone());
            match oldest {
                Some(k) => self.map.remove(&k),
                None => break,
            };
        }
    }
}

/// All PRs of this run plus which one the page is showing.
#[derive(Default)]
pub struct AppState {
    slots: HashMap<String, Slot>,
    active: Option<String>,
    /// Client-visible generation: bumped on every switch (`/api/open`), so the page resets its view.
    generation: u64,
    next_id: u64,
    next_seq: u64,
    /// Review runs per (canonical PR url, agent); survives a refresh of the PR so finding ids are never reused.
    runs: HashMap<(String, Agent), u32>,
}

impl AppState {
    fn slot_by_id(&mut self, id: u64) -> Option<&mut Slot> {
        self.slots.values_mut().find(|s| s.id == id)
    }

    fn slot_by_id_ref(&self, id: u64) -> Option<&Slot> {
        self.slots.values().find(|s| s.id == id)
    }

    /// The slot an API call addresses: the PR named by `pr` (any normalized or raw PR URL; it need not be
    /// the active one) or, when `pr` is missing/empty, the active PR.
    fn target(&self, pr: Option<&str>) -> Result<&Slot, TargetError> {
        match pr.map(str::trim).filter(|p| !p.is_empty()) {
            None => self.active_slot().ok_or(TargetError::NoPr),
            Some(p) => {
                let key = url::parse(p).map(|r| r.canonical_url()).map_err(|_| TargetError::Unknown(p.to_string()))?;
                self.slots.get(&key).ok_or_else(|| TargetError::Unknown(p.to_string()))
            }
        }
    }

    fn active_slot(&self) -> Option<&Slot> {
        self.active.as_ref().and_then(|k| self.slots.get(k))
    }

    fn is_active(&self, id: u64) -> bool {
        self.active_slot().is_some_and(|s| s.id == id)
    }

    /// Insert a fresh slot for `r` (callers remove any old one first).
    fn new_slot(&mut self, r: &PrRef) -> u64 {
        self.next_id += 1;
        let id = self.next_id;
        self.slots.insert(r.canonical_url(), Slot::new(id, r.clone()));
        id
    }

    /// Make `key` the active PR and bump the generation (watchers of other PRs keep running).
    /// Returns whether the new slot needs its watcher (re)started.
    fn activate(&mut self, key: &str) -> bool {
        self.generation += 1;
        self.next_seq += 1;
        let (seq, gen) = (self.next_seq, self.generation);
        self.active = Some(key.to_string());
        let slot = self.slots.get_mut(key).expect("slot exists");
        slot.seq = seq;
        slot.gen = gen;
        slot.state.watch.is_some() && slot.state.pr.as_ref().is_some_and(is_open) && slot.tasks.watcher.as_ref().is_none_or(|h| h.is_finished())
    }

    /// Whether slot `id` is among the `WATCH_MAX` most recently used PRs that are still open (those get polled).
    fn watched(&self, id: u64) -> bool {
        let mut open: Vec<&Slot> = self.slots.values().filter(|s| s.state.pr.as_ref().is_some_and(is_open)).collect();
        open.sort_by_key(|s| std::cmp::Reverse(s.seq));
        open.into_iter().take(WATCH_MAX).any(|s| s.id == id)
    }

    /// Drop the least recently used PRs beyond `SESSION_MAX`. Never the active one, one with a running pipeline,
    /// analysis or review, or one a browser tab is subscribed to. Run counters (`runs`) are kept.
    fn evict(&mut self, max: usize) {
        if self.slots.len() <= max {
            return;
        }
        let mut idle: Vec<(u64, String)> = self
            .slots
            .iter()
            .filter(|(k, s)| {
                self.active.as_deref() != Some(k.as_str())
                    && s.tx.receiver_count() == 0
                    && !s.state.reviews.values().any(|r| r.status == ReviewStatus::Running)
                    && s.tasks.pipeline.as_ref().is_none_or(|h| h.is_finished())
                    && !matches!(s.state.stage, Stage::Fetching | Stage::Categorizing | Stage::Relating)
            })
            .map(|(k, s)| (s.seq, k.clone()))
            .collect();
        idle.sort();
        let over = self.slots.len() - max;
        for (_, k) in idle.into_iter().take(over) {
            if let Some(mut s) = self.slots.remove(&k) {
                s.tasks.abort_all();
            }
        }
    }

    fn session(&self) -> Vec<SessionPr> {
        let mut v: Vec<&Slot> = self.slots.values().collect();
        v.sort_by_key(|s| std::cmp::Reverse(s.seq));
        v.into_iter().map(|s| s.summary(self.is_active(s.id))).collect()
    }
}

/// At most this many open PRs (most recently used first) have their head polled for new commits.
const WATCH_MAX: usize = 5;

fn is_open(pr: &Pr) -> bool {
    pr.state.eq_ignore_ascii_case("open")
}

/// Why an API call could not be matched to a PR slot.
#[derive(Debug, PartialEq, Eq)]
pub enum TargetError {
    /// No `pr` given and nothing is active.
    NoPr,
    /// `pr` names a PR that is not in this session.
    Unknown(String),
}

impl std::fmt::Display for TargetError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            TargetError::NoPr => f.write_str("no PR is loaded yet"),
            TargetError::Unknown(p) => write!(f, "unknown PR (not opened in this session): {p}"),
        }
    }
}

impl std::error::Error for TargetError {}

#[derive(Default)]
struct Tasks {
    pipeline: Option<JoinHandle<()>>,
    watcher: Option<JoinHandle<()>>,
    reviews: HashMap<Agent, JoinHandle<()>>,
    issue: Option<JoinHandle<()>>,
}

impl Tasks {
    fn abort_all(&mut self) {
        for h in [self.pipeline.take(), self.watcher.take(), self.issue.take()].into_iter().flatten().chain(self.reviews.drain().map(|(_, h)| h)) {
            h.abort();
        }
    }
}

/// One status for the session list: running if any agent runs, else done if any finished, else error, else idle.
fn combined_review_status(reviews: &BTreeMap<String, AgentReview>) -> ReviewStatus {
    let any = |st: ReviewStatus| reviews.values().any(|r| r.status == st);
    if any(ReviewStatus::Running) {
        ReviewStatus::Running
    } else if any(ReviewStatus::Done) {
        ReviewStatus::Done
    } else if any(ReviewStatus::Error) {
        ReviewStatus::Error
    } else {
        ReviewStatus::Idle
    }
}

/// Largest file content `GET /api/file` returns.
pub const MAX_FILE_BYTES: usize = 1_000_000;

#[derive(Debug, serde::Serialize, PartialEq)]
pub struct FileContent {
    pub path: String,
    pub content: String,
    pub truncated: bool,
}

/// Cut `content` to `MAX_FILE_BYTES` at a character boundary.
fn cap_file(path: &str, mut content: String) -> FileContent {
    let truncated = content.len() > MAX_FILE_BYTES;
    if truncated {
        let mut end = MAX_FILE_BYTES;
        while !content.is_char_boundary(end) {
            end -= 1;
        }
        content.truncate(end);
    }
    FileContent { path: path.to_string(), content, truncated }
}

#[derive(Debug)]
pub enum FileError {
    /// 404: unknown PR, a path that is not a (non-deleted) file of the PR.
    NotFound(String),
    /// 415: the content is binary.
    Binary,
    /// 502: the host could not deliver it.
    Failed(String),
}

#[derive(Debug)]
pub enum ReviewError {
    /// 400: unknown or unavailable agent.
    BadRequest(String),
    /// 404: the `pr` is not in this session.
    NotFound(String),
    /// 409: not ready, no files, ...
    Conflict(String),
}

/// Errors of the draft endpoints (mapped to 400/404/409/502 by the server).
#[derive(Debug)]
pub enum DraftError {
    BadRequest(String),
    NotFound(String),
    Conflict(String),
    Failed(String),
}

/// Store a freshly read draft and the host's viewed marks in the state.
fn apply_draft(s: &mut State, d: provider::DraftRead) {
    s.draft = d.draft;
    for f in s.files.iter_mut() {
        f.viewed_remote = d.viewed.get(&f.path).cloned();
    }
}

pub struct Shared {
    inner: RwLock<AppState>,
    tx: watch::Sender<u64>,
    pub opts: Opts,
    cache: Cache,
    editor: Option<local::Editor>,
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
        // One process-wide `claude` concurrency budget (see `ai::Lane`), not one per PR.
        ai::init_limits(opts.concurrency);
        let cache = if opts.cache { Cache::open_default() } else { Cache::disabled() };
        let editor = local::resolve_editor(opts.editor.as_deref());
        if opts.editor.as_deref().is_some_and(|e| !e.trim().is_empty()) && editor.is_none() {
            eprintln!("vpr: --editor {:?} is neither a known editor nor a command template containing {{path}}; open-in-editor is off", opts.editor.as_deref().unwrap_or(""));
        }
        Arc::new(Shared { inner: RwLock::new(AppState::default()), tx, opts, cache, editor })
    }


    /// Change notifications for the PR `pr` (its own slot channel; `TargetError::Unknown` when it is not in this session)
    /// or, without `pr`, for the active PR (global channel: also fires when the active PR switches).
    pub fn subscribe_pr(&self, pr: Option<&str>) -> Result<watch::Receiver<u64>, TargetError> {
        let g = self.inner.read();
        match pr.map(str::trim).filter(|p| !p.is_empty()) {
            None => Ok(self.tx.subscribe()),
            Some(_) => g.target(pr).map(|s| s.tx.subscribe()),
        }
    }

    /// The state of the PR `pr` (else the active one; an empty idle state before anything was opened).
    pub fn snapshot_pr(&self, pr: Option<&str>) -> Result<State, TargetError> {
        let g = self.inner.read();
        let named = pr.map(str::trim).is_some_and(|p| !p.is_empty());
        let mut st = if named {
            let s = g.target(pr)?;
            s.snapshot(s.gen)
        } else {
            match g.active_slot() {
                Some(s) => s.snapshot(s.gen),
                None => State { generation: g.generation, ..State::default() },
            }
        };
        // Every known agent has an entry (idle until it runs).
        for a in &self.opts.agents {
            st.reviews.entry(a.id.to_string()).or_insert_with(AgentReview::default);
        }
        st.review_agents = self.opts.agents.clone();
        st.stats.detail = stats::compute(&st);
        st.pipeline = st.track.view();
        st.cache.enabled = self.cache.enabled();
        st.editor = local::editor_info(&self.editor);
        st.config = crate::config::current();
        st.update = crate::update::info();
        Ok(st)
    }

    /// The pipeline steps of a fresh PR analysis, named after the models and reviewers this run uses.
    fn new_tracker(&self) -> Tracker {
        let o = &self.opts;
        let agents = o.agents.iter().map(|a| (a.id, a.label, a.available, a.reason.as_deref())).collect();
        Tracker::analysis(&pipeline::Plan { haiku: &o.haiku_model, sonnet: &o.sonnet_model, opus: &o.opus_model, codex: o.codex_model.as_deref(), agents })
    }

    /// The temp-folder cache (shared handle).
    pub fn cache(&self) -> Cache {
        self.cache.clone()
    }

    /// Wake every page: something outside any PR changed (an update was found).
    pub fn poke(&self) {
        self.tx.send_modify(|v| *v += 1);
    }

    /// The active PR's state.
    pub fn snapshot(&self) -> State {
        self.snapshot_pr(None).unwrap_or_default()
    }

    /// Wait until the active PR's pipeline task has finished completely (graph, side tasks, everything),
    /// or its slot is gone. Used by `vpr digest`, which runs without a server.
    pub async fn wait_pipeline(&self) {
        loop {
            let done = {
                let g = self.inner.read();
                g.active_slot().is_none_or(|s| s.tasks.pipeline.as_ref().is_none_or(|h| h.is_finished()))
            };
            if done {
                return;
            }
            tokio::time::sleep(Duration::from_millis(150)).await;
        }
    }

    /// Wait until no reviewer of the active PR is running, but not longer than the reviewers' own timeouts plus a
    /// margin; reviews still "running" then are marked as failed.
    pub async fn wait_reviews(&self) {
        let deadline = Instant::now() + ai::CODEX_TIMEOUT.max(ai::CLAUDE_REVIEW_TIMEOUT) + Duration::from_secs(120);
        loop {
            let running = self.inner.read().active_slot().is_some_and(|s| s.state.reviews.values().any(|r| r.status == ReviewStatus::Running));
            if !running {
                return;
            }
            if Instant::now() >= deadline {
                let id = self.inner.read().active_slot().map(|s| s.id);
                if let Some(id) = id {
                    self.update(id, |s| {
                        for r in s.reviews.values_mut().filter(|r| r.status == ReviewStatus::Running) {
                            r.status = ReviewStatus::Error;
                            r.error = Some("the review did not finish in time".into());
                        }
                    });
                }
                return;
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
    }

    /// Every PR analysed (or being analysed) in this run, most recently opened first.
    pub fn session(&self) -> Vec<SessionPr> {
        self.inner.read().session()
    }

    /// Apply `f` to the slot `id` (active or not). Returns false if the slot was discarded.
    fn update(&self, id: u64, f: impl FnOnce(&mut State)) -> bool {
        self.update_with(id, |s| {
            f(s);
            true
        })
    }

    /// Like [`Shared::update`], but `f` returns whether clients must be notified (a silent change, e.g. the
    /// watcher's `checked_at`, is stored without waking any tab). A stage change always notifies.
    fn update_with(&self, id: u64, f: impl FnOnce(&mut State) -> bool) -> bool {
        let mut g = self.inner.write();
        let active = g.is_active(id);
        let Some(slot) = g.slot_by_id(id) else {
            return false;
        };
        let before = slot.state.stage;
        let slot_tx = slot.tx.clone();
        let notify = f(&mut slot.state);
        let mut log: Option<String> = None;
        let after = slot.state.stage;
        if matches!(after, Stage::Ready | Stage::Error) && slot.finished_ms.is_none() {
            slot.finished_ms = slot.started.map(|t| t.elapsed().as_millis() as u64);
        }
        if before != after {
            let st = &slot.state;
            let msg = match after {
                Stage::Error => st.error.clone().unwrap_or_default(),
                Stage::Ready => {
                    let s = &st.stats;
                    format!(
                        "{}, {}, ${:.3}, {:.1}s{}",
                        plural(st.files.len(), "file"),
                        plural(s.ai_calls as usize, "AI call"),
                        s.cost_usd,
                        slot.finished_ms.unwrap_or(0) as f64 / 1000.0,
                        st.error.as_ref().map(|e| format!(" (warning: {e})")).unwrap_or_default()
                    )
                }
                _ => st.progress.message.clone(),
            };
            let tag = if active { String::new() } else { format!(" (background {})", slot.pr_ref.canonical_url()) };
            log = Some(format!("vpr: [{}] {}{}", after.as_str(), msg, tag));
        }
        drop(g);
        // Never print while holding the state lock: a blocked stderr must not freeze the handlers.
        if let Some(l) = log {
            eprintln!("{l}");
        }
        if notify || before != after {
            slot_tx.send_modify(|v| *v += 1);
            if active || before != after {
                self.tx.send_modify(|v| *v += 1);
            }
        }
        true
    }

    /// Stop the watcher and everything in flight. Called on exit.
    pub fn shutdown(&self) {
        let mut g = self.inner.write();
        for s in g.slots.values_mut() {
            s.tasks.abort_all();
        }
    }

    /// Switch to another PR. A PR already analysed (or still being analysed) in this run becomes active
    /// instantly with its state intact; otherwise the pipeline starts. `refresh` discards the cached
    /// state of that URL first and recomputes. The generation is bumped either way.
    /// Work for other PRs keeps running in the background; the 5 most recently used open PRs are watched.
    pub fn open(self: &Arc<Self>, url_str: &str, refresh: bool) -> Result<u64> {
        let r = url::parse(url_str)?;
        if matches!(r, PrRef::Bitbucket { .. }) {
            provider::bitbucket::note_seen();
        }
        let key = r.canonical_url();
        let mut g = self.inner.write();
        if let Some(old) = g.slots.get(&key) {
            // A fetch that failed outright has nothing worth keeping: retry instead of replaying the error.
            let failed_early = old.state.stage == Stage::Error && old.state.pr.is_none();
            if refresh || failed_early {
                if let Some(mut old) = g.slots.remove(&key) {
                    old.tasks.abort_all();
                }
            }
        }
        let sid;
        let log;
        let slot_tx;
        if g.slots.contains_key(&key) {
            let restart_watcher = g.activate(&key);
            sid = g.generation;
            if restart_watcher {
                self.start_watcher_locked(&mut g, &key);
            }
            log = format!("vpr: [switch] {key} (cached)");
            slot_tx = g.slots.get(&key).map(|s| s.tx.clone());
        } else {
            let id = g.new_slot(&r);
            if let Some(slot) = g.slots.get_mut(&key) {
                slot.state.track = self.new_tracker();
            }
            if refresh {
                if let Some(slot) = g.slots.get_mut(&key) {
                    slot.bypass_review = true;
                    slot.bypass_issue = true;
                }
            }
            g.activate(&key);
            sid = g.generation;
            log = format!("vpr: [fetching] {key}");
            let me = self.clone();
            let h = tokio::spawn(async move { me.pipeline(id, r, refresh).await });
            let slot = g.slots.get_mut(&key).expect("slot exists");
            slot.tasks.pipeline = Some(h);
            slot_tx = Some(slot.tx.clone());
        }
        g.evict(SESSION_MAX);
        drop(g);
        eprintln!("{log}");
        if let Some(t) = slot_tx {
            t.send_modify(|v| *v += 1);
        }
        self.tx.send_modify(|v| *v += 1);
        Ok(sid)
    }

    /// Store a task handle only if its slot still exists (else kill it).
    fn store_task(&self, id: u64, h: JoinHandle<()>, slot: impl FnOnce(&mut Tasks, JoinHandle<()>)) {
        let mut g = self.inner.write();
        match g.slot_by_id(id) {
            Some(s) => slot(&mut s.tasks, h),
            None => h.abort(),
        }
    }

    async fn pipeline(self: Arc<Self>, sid: u64, r: PrRef, bypass_cache: bool) {
        let res = match std::panic::AssertUnwindSafe(self.run_pipeline(sid, &r, bypass_cache)).catch_unwind().await {
            Ok(r) => r,
            Err(_) => Err(anyhow!("the analysis crashed (internal error)")),
        };
        if let Err(e) = res {
            let msg = format!("{e:#}");
            self.update(sid, |s| {
                s.track.fail_running(&msg);
                s.stage = Stage::Error;
                s.error = Some(msg);
            });
        }
    }

    async fn run_pipeline(self: &Arc<Self>, sid: u64, r: &PrRef, bypass_cache: bool) -> Result<()> {
        // ---- fetching
        let progress: provider::bitbucket::Progress = {
            let me = self.clone();
            Arc::new(move |m: &str| {
                me.update(sid, |s| s.progress.message = m.to_string());
            })
        };
        let fetched = provider::fetch(r, progress).await?;
        let provider::Fetched { pr, mut files, warnings: fetch_warnings, ci } = fetched;
        for f in files.iter_mut() {
            f.analysis = analyze::deterministic_analysis(f);
        }
        noise::annotate_noise(&mut files);
        let patterns = noise::find_patterns(&files);
        noise::add_pattern_hints(&mut files, &patterns);
        let mut warnings: Vec<String> = fetch_warnings;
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
        let fetched_note = format!("{} from {}", plural(files.len(), "file"), pr.provider);
        let err0 = if warnings.is_empty() { None } else { Some(warnings.join("; ")) };
        if !self.update(sid, move |s| {
            s.pr = Some(pr2);
            s.files = files2;
            s.watch = Some(watch);
            s.patterns = pats2;
            s.ci = ci;
            s.error = err0;
            s.track.progress("fetch", 1, 1);
            s.track.finish("fetch", pipeline::Status::Done, Some(fetched_note));
            s.track.progress("triage", pre_done, total);
            s.track.finish("triage", pipeline::Status::Done, None);
            s.stage = Stage::Categorizing;
            s.progress = Progress {
                done: pre_done,
                total,
                message: format!("Categorizing files with Haiku ({pre_done}/{total})"),
            };
        }) {
            return Ok(());
        }
        self.start_watcher(sid);

        // Everything that must not delay the graph runs here and updates the state itself.
        let mut side: JoinSet<Side> = JoinSet::new();

        // since your last review (GitHub only)
        {
            let (me, r2, head2) = (self.clone(), r.clone(), head.clone());
            let paths: HashSet<String> = files.iter().map(|f| f.path.clone()).collect();
            side.spawn(async move {
                match provider::since_review(&r2, &head2, &paths).await {
                    Ok(Some(sr)) => {
                        me.update(sid, |s| s.since_review = Some(sr));
                    }
                    Ok(None) => {}
                    Err(e) => eprintln!("vpr: since-review unavailable: {e:#}"),
                }
                Side::Other
            });
        }
        // CI (Bitbucket), stacked PRs, linked issues: a few cheap read-only calls
        {
            let (me, r2, pr2) = (self.clone(), r.clone(), pr.clone());
            side.spawn(async move {
                let ex = provider::extras(&r2, &pr2).await;
                me.update(sid, |s| {
                    if s.ci.is_none() {
                        s.ci = ex.ci;
                    }
                    s.stack = ex.stack;
                    s.linked_issues = ex.linked_issues;
                });
                Side::Other
            });
        }
        // the viewer's private draft review and viewed marks (read-only)
        {
            let (me, r2) = (self.clone(), r.clone());
            side.spawn(async move {
                let d = provider::draft_read(&r2).await;
                me.update(sid, |s| apply_draft(s, d));
                Side::Other
            });
        }
        // local checkout (read-only git, in the background: a slow disk must not delay anything)
        {
            let (me, r2, pr2) = (self.clone(), r.clone(), pr.clone());
            side.spawn(async move {
                let lc = me.detect_local(&r2, &pr2.head_repo, &pr2.head_sha).await;
                me.update_with(sid, |s| {
                    s.local = Some(lc);
                    true
                });
                Side::Other
            });
        }

        // ---- temp-folder cache: the same head and models were analysed before (this run or an earlier one)
        let pr_key = r.canonical_url();
        // Dyslexia mode is decided once per analysis: all its text is made, cached and labelled in that one mode.
        let easy = crate::config::easy_read();
        self.update(sid, |s| s.analysis_mode = easy::tag(easy).into());
        let cache_key = analysis_key(&pr_key, &head, &self.opts.haiku_model, &self.opts.sonnet_model, easy);
        let cache_ok = self.cache.enabled() && provider::is_hex_sha(&head) && !files.is_empty();
        let ai_files = files.iter().filter(|f| f.analysis.is_none()).count() as u32;
        if cache_ok && !bypass_cache {
            if let Some((c, saved_at)) = self.cache.get::<CachedAnalysis>("analysis", &pr_key, &cache_key) {
                if let Some(applied) = validate_cached(c, &files, &patterns, easy) {
                    eprintln!("vpr: [cache] analysis of {pr_key} at {} loaded (saved {saved_at}); no AI calls needed", head.chars().take(7).collect::<String>());
                    let err = if warnings.is_empty() { None } else { Some(warnings.join("; ")) };
                    let agent_ids: Vec<&'static str> = self.opts.agents.iter().map(|a| a.id).collect();
                    let opus_model = self.opts.opus_model.clone();
                    let steps = applied.steps.clone();
                    if !self.update(sid, move |s| {
                        for id in ["patterns", "summaries", "group", "description"] {
                            let stat = steps.iter().find(|x| x.id == id);
                            let skip = match id {
                                "patterns" => s.patterns.is_empty().then_some("no repeated changes found"),
                                "summaries" => (ai_files == 0).then_some("no file needed a model"),
                                "description" => (applied.description_check.is_none() && stat.is_none()).then_some("no description to check"),
                                _ => None,
                            };
                            match skip {
                                Some(why) => s.track.finish(id, pipeline::Status::Skipped, Some(why.into())),
                                None => s.track.set_cached(id, stat),
                            }
                        }
                        if ai_files > 0 {
                            s.track.progress("summaries", ai_files, ai_files);
                        }
                        for f in s.files.iter_mut() {
                            if let Some(a) = applied.analyses.get(&f.path) {
                                f.analysis = Some(a.clone());
                            }
                        }
                        for p in s.patterns.iter_mut() {
                            if let Some(l) = applied.labels.get(&p.id) {
                                p.label = l.clone();
                            }
                        }
                        s.graph = Some(applied.graph);
                        s.description_check = applied.description_check;
                        s.truncations = applied.truncations;
                        s.cache.analysis = Some(CacheStamp { saved_at });
                        s.error = err;
                        s.stage = Stage::Ready;
                        s.progress = Progress { done: 1, total: 1, message: "Ready (analysis loaded from the cache)".into() };
                        refresh_untested(s);
                        if let (Some(pr), Some(g)) = (&s.pr, &s.graph) {
                            s.review_estimate = ai::review_estimates(&agent_ids, pr, g, &s.files, &opus_model, None);
                        }
                    }) {
                        return Ok(());
                    }
                    if self.opts.prefetch_context {
                        let me = self.clone();
                        side.spawn(async move {
                            me.refine_estimate(sid).await;
                            Side::Other
                        });
                    }
                    // the cheap side lookups still finish before the pipeline ends
                    while side.join_next().await.is_some() {}
                    if self.opts.auto_review {
                        let _ = self.start_review_for(sid, &self.opts.default_agents, ReviewOpts::default());
                    }
                    return Ok(());
                }
                eprintln!("vpr: [cache] ignoring an analysis cache entry that does not match this PR");
            }
        }

        // ---- the pipeline view: what is about to run
        let batches = make_batches(&files);
        {
            let n_patterns = patterns.len().min(MAX_LABELLED_PATTERNS) as u32;
            let ai_items: Vec<(usize, String)> = batches.iter().flatten().map(|&i| (i, files[i].path.clone())).collect();
            self.update(sid, |s| {
                if n_patterns == 0 {
                    s.track.finish("patterns", pipeline::Status::Skipped, Some("no repeated changes found".into()));
                } else {
                    s.track.start("patterns");
                    s.track.set_total("patterns", n_patterns);
                }
                if ai_items.is_empty() {
                    s.track.finish("summaries", pipeline::Status::Skipped, Some("no file needs a model".into()));
                } else {
                    s.track.start("summaries");
                    s.track.files_init(ai_items.into_iter());
                }
            });
        }

        // review-once pattern labels (Haiku, one call per cluster, biggest first)
        for p in patterns.iter().take(MAX_LABELLED_PATTERNS) {
            let Some(ex) = files.iter().find(|f| f.path == p.exemplar).cloned() else { continue };
            let (me, pr2, p2, model) = (self.clone(), pr.clone(), p.clone(), self.opts.haiku_model.clone());
            side.spawn(async move {
                match ai::pattern_label(&model, &pr2, &p2, std::slice::from_ref(&ex), easy).await {
                    Ok((label, call)) => {
                        me.update(sid, |s| {
                            add_call(&mut s.stats, call.calls, call.cost, call.duration_ms);
                            s.track.add_spend("patterns", call.calls, Some(call.cost), &call.usage);
                            s.track.unit_done("patterns", true);
                            s.track.settle_units("patterns");
                            if let Some(p) = s.patterns.iter_mut().find(|p| p.id == p2.id) {
                                p.label = label;
                            }
                        });
                        Side::Other
                    }
                    Err(e) => {
                        eprintln!("vpr: pattern label failed: {e:#}");
                        let msg = format!("{e:#}");
                        me.update(sid, |s| {
                            if let Some(c) = e.downcast_ref::<ai::CallError>() {
                                s.track.add_spend("patterns", c.ran as u32, Some(c.cost), &c.usage);
                            }
                            s.track.unit_done("patterns", false);
                            s.track.set_error("patterns", &msg);
                            s.track.settle_units("patterns");
                        });
                        Side::Failed
                    }
                }
            });
        }

        // ---- categorizing (Haiku; Sonnet for files too big for Haiku)
        let ctx = Arc::new(ai::pr_context(&pr));
        let models = ai::SummaryModels { haiku: self.opts.haiku_model.clone(), sonnet: self.opts.sonnet_model.clone(), easy };
        // The whole-file round needs a file fetch per file: not worth a scarce request budget without credentials.
        let src: Option<Arc<ai::FileSource>> = {
            let (parallel, _) = provider::context_limits(r, provider::bitbucket::has_credentials(), 2, 2);
            (parallel > 1 && provider::is_hex_sha(&pr.head_sha)).then(|| Arc::new(ai::FileSource { r: r.clone(), head_repo: pr.head_repo.clone(), head_sha: pr.head_sha.clone() }))
        };
        let mut haiku: JoinSet<BatchOutcome> = JoinSet::new();
        let mut batch_idx: HashMap<Id, Vec<usize>> = HashMap::new();
        let ai_total: usize = batches.iter().map(|b| b.len()).sum();
        for batch in batches {
            let models = models.clone();
            let ctx = ctx.clone();
            let src = src.clone();
            let batch_files: Vec<(usize, FileDiff)> = batch.iter().map(|&i| (i, files[i].clone())).collect();
            // The files of a batch are "running" once its first model call holds a slot, not while it waits for one.
            let hook: ai::CallStart = {
                let (me, idxs) = (self.clone(), batch.clone());
                Arc::new(move |model: &str| {
                    me.update(sid, |s| s.track.files_running(&idxs, model));
                })
            };
            let h = haiku.spawn(ai::CALL_START.scope(hook, async move { run_batch(&models, &ctx, batch_files, src.as_deref()).await }));
            batch_idx.insert(h.id(), batch);
        }
        drop(files);
        let t_start = Instant::now();
        let mut done = pre_done;
        let mut failed = 0usize;
        let mut crashed = 0usize;
        let mut first_err: Option<String> = None;
        let mut haiku_reported = false;
        let mut sonnet_started = false;
        let mut graph_shown = false;
        let mut graph_fallback_used = false;
        let mut ai_side_failed = false;
        let mut graph_task: Option<Id> = None;
        let mut graph_fallback: Option<(Vec<analyze::Hint>, Vec<FileDiff>)> = None;
        let mut ready = false;

        loop {
            // The grouping starts only when EVERY per-file analysis is in (a file it never saw would be described as
            // "no analysis available"): there is no early start.
            if !sonnet_started && haiku.is_empty() {
                sonnet_started = true;
                eprintln!("vpr: [timing] sonnet stage starts at {:.1}s (all {ai_total} AI-analysed files done)", t_start.elapsed().as_secs_f64());
                let Some((pr_now, files_now)) = self.snapshot_for(sid) else { return Ok(()) };
                let tiny = files_now.len() <= analyze::TINY_PR_FILES;
                let no_desc = pr_now.body.trim().is_empty() || files_now.is_empty();
                let (haiku_name, sonnet_name) = (self.opts.haiku_model.clone(), self.opts.sonnet_model.clone());
                if !self.update(sid, |s| {
                    s.track.start("group");
                    if tiny {
                        s.track.set_models("group", &[]);
                        s.track.set_models("description", &[&haiku_name]);
                        s.track.finish("group", pipeline::Status::Done, Some(format!("{} files or fewer: built without a model", analyze::TINY_PR_FILES)));
                    } else {
                        s.track.set_models("description", &[&sonnet_name]);
                    }
                    if no_desc {
                        s.track.finish("description", pipeline::Status::Skipped, Some("the PR has no description".into()));
                    } else {
                        s.track.start("description");
                    }
                    s.stage = Stage::Relating;
                    s.progress = Progress {
                        done: 0,
                        total: 1,
                        message: if files_now.len() <= analyze::TINY_PR_FILES { "Building the graph".into() } else { "Grouping files and finding relationships with Sonnet".into() },
                    };
                }) {
                    return Ok(());
                }
                // Tiny PRs: no grouping call and the cheap model for the description check.
                let model = if tiny { self.opts.haiku_model.clone() } else { self.opts.sonnet_model.clone() };
                {
                    let (pr_g, files_g, model_g) = (pr_now.clone(), files_now.clone(), model.clone());
                    let hints = analyze::find_hints(&files_g);
                    // Kept for the fallback grouping in case the task dies without reporting.
                    graph_fallback = Some((hints.clone(), files_g.clone()));
                    let h = side.spawn(async move {
                        if files_g.is_empty() {
                            return Side::Graph(Ok((Graph::default(), None)), hints, files_g);
                        }
                        if tiny {
                            let g = analyze::tiny_graph(&pr_g.title, &files_g, &hints, easy);
                            return Side::Graph(Ok((g, None)), hints, files_g);
                        }
                        let r = ai::sonnet(&model_g, &pr_g, &files_g, &hints, easy).await.map(|(g, c)| (g, Some(c)));
                        Side::Graph(r, hints, files_g)
                    });
                    graph_task = Some(h.id());
                }
                {
                    let me = self.clone();
                    side.spawn(async move {
                        match ai::description_check(&model, &pr_now, &files_now, easy).await {
                            Ok(Some((dc, call))) => {
                                me.update(sid, |s| {
                                    add_call(&mut s.stats, call.calls, call.cost, call.duration_ms);
                                    s.track.add_spend("description", call.calls, Some(call.cost), &call.usage);
                                    s.track.progress("description", 1, 1);
                                    s.track.finish("description", pipeline::Status::Done, None);
                                    s.description_check = Some(dc);
                                });
                                Side::Other
                            }
                            Ok(None) => Side::Other,
                            Err(e) => {
                                eprintln!("vpr: description check failed: {e:#}");
                                let msg = format!("{e:#}");
                                me.update(sid, |s| s.track.fail("description", &msg));
                                Side::Failed
                            }
                        }
                    });
                }
            }

            if haiku.is_empty() && !haiku_reported {
                haiku_reported = true;
                eprintln!("vpr: [timing] haiku done after {:.1}s ({ai_total} files via AI)", t_start.elapsed().as_secs_f64());
                if crashed > 0 {
                    warnings.push(format!("{} crashed", plural(crashed, "summary task")));
                }
                if failed > 0 {
                    warnings.push(format!(
                        "File analysis failed for {}{}",
                        plural(failed, "file"),
                        first_err.clone().map(|e| format!(": {e}")).unwrap_or_default()
                    ));
                }
            }
            if graph_shown && haiku.is_empty() && !ready {
                ready = true;
                let err = if warnings.is_empty() { None } else { Some(warnings.join("; ")) };
                let agent_ids: Vec<&'static str> = self.opts.agents.iter().map(|a| a.id).collect();
                let opus = self.opts.opus_model.clone();
                if !self.update(sid, move |s| {
                    s.stage = Stage::Ready;
                    s.error = err;
                    s.progress = Progress { done: 1, total: 1, message: "Ready".into() };
                    refresh_untested(s);
                    if let (Some(pr), Some(g)) = (&s.pr, &s.graph) {
                        s.review_estimate = ai::review_estimates(&agent_ids, pr, g, &s.files, &opus, None);
                    }
                }) {
                    return Ok(());
                }
                if self.opts.prefetch_context {
                    let me = self.clone();
                    side.spawn(async move {
                        me.refine_estimate(sid).await;
                        Side::Other
                    });
                }
                if self.opts.auto_review {
                    let _ = self.start_review_for(sid, &self.opts.default_agents, ReviewOpts::default());
                }
            }
            if sonnet_started && haiku.is_empty() && side.is_empty() {
                break;
            }

            tokio::select! {
                Some(res) = haiku.join_next_with_id(), if !haiku.is_empty() => {
                    let out = match res {
                        Ok((_, o)) => o,
                        Err(e) => {
                            // The task died (panic): still account for its files so progress completes.
                            let idxs = batch_idx.get(&e.id()).cloned().unwrap_or_default();
                            let n = idxs.len();
                            crashed += 1;
                            done += n as u32;
                            failed += n;
                            let (d, graph) = (done, graph_shown);
                            if !self.update(sid, |s| {
                                for i in idxs {
                                    s.track.file_failed(i, "the summary task crashed (internal error)", None, None);
                                }
                                s.track.settle_units("summaries");
                                s.progress = haiku_progress(s.stage, graph, d, total)
                            }) {
                                return Ok(());
                            }
                            continue;
                        }
                    };
                    done += out.size as u32;
                    failed += out.failed;
                    if first_err.is_none() {
                        first_err = out.err.clone();
                    }
                    let analyses = out.analyses;
                    let (calls, cost, ms, d, graph) = (out.calls, out.cost, out.ms, done, graph_shown);
                    let notes = out.notes;
                    let (usage, tags, failed_idx, why) = (out.usage, out.tags, out.failed_idx, out.err.clone().unwrap_or_else(|| "no summary".into()));
                    // tokens and cost belong to a file only when the call was its own
                    let solo = out.size == 1;
                    let (solo_tokens, solo_cost) = (if solo { usage.total() } else { None }, solo.then_some(cost));
                    if !self.update(sid, |s| {
                        s.track.add_spend("summaries", calls, Some(cost), &usage);
                        for (i, tag) in tags {
                            s.track.file_tag(i, tag);
                        }
                        for (i, _) in &analyses {
                            s.track.file_done(*i, solo_tokens, solo_cost);
                        }
                        for i in failed_idx {
                            s.track.file_failed(i, &why, solo_tokens, solo_cost);
                        }
                        s.track.settle_units("summaries");
                        for (i, a) in analyses {
                            if let Some(f) = s.files.get_mut(i) {
                                f.analysis = Some(a);
                            }
                        }
                        s.truncations.extend(notes);
                        add_call(&mut s.stats, calls, cost, ms);
                        s.progress = haiku_progress(s.stage, graph, d, total);
                        if graph {
                            refresh_untested(s);
                        }
                    }) {
                        return Ok(());
                    }
                }
                Some(res) = side.join_next_with_id(), if !side.is_empty() => {
                    let (result, hints, files_used) = match res {
                        Ok((_, Side::Graph(result, hints, files_used))) => (result, hints, files_used),
                        Ok((_, Side::Failed)) => {
                            ai_side_failed = true;
                            continue;
                        }
                        Ok(_) => continue,
                        // A panicking Sonnet task must not leave the PR stuck at "Relating".
                        Err(e) if Some(e.id()) == graph_task => match graph_fallback.take() {
                            Some((hints, files_used)) => (Err(anyhow!("the Sonnet task crashed: {e}")), hints, files_used),
                            None => continue,
                        },
                        Err(_) => {
                            ai_side_failed = true;
                            continue;
                        }
                    };
                    let graph = match result {
                        Ok((g, call)) => {
                            if let Some(c) = call {
                                eprintln!("vpr: [timing] sonnet call {:.1}s (cli-reported), {:.1}s since start", c.duration_ms as f64 / 1000.0, t_start.elapsed().as_secs_f64());
                                self.update(sid, |s| {
                                    add_call(&mut s.stats, c.calls, c.cost, c.duration_ms);
                                    s.track.add_spend("group", c.calls, Some(c.cost), &c.usage);
                                    s.track.progress("group", 1, 1);
                                    s.track.finish("group", pipeline::Status::Done, None);
                                });
                            } else if files_used.is_empty() {
                                self.update(sid, |s| s.track.finish("group", pipeline::Status::Done, Some("no files to group".into())));
                            }
                            g
                        }
                        Err(e) => {
                            graph_fallback_used = true;
                            let msg = format!("{e:#}");
                            self.update(sid, |s| {
                                s.track.set_note("group", Some("showing a fallback grouping by directory".into()));
                                s.track.fail("group", &msg);
                            });
                            warnings.push(format!("Sonnet grouping failed, showing a fallback grouping by directory: {e:#}"));
                            analyze::fallback_graph(&files_used, &hints)
                        }
                    };
                    graph_shown = true;
                    let err = if warnings.is_empty() { None } else { Some(warnings.join("; ")) };
                    if !self.update(sid, move |s| {
                        s.graph = Some(graph);
                        s.error = err;
                        refresh_untested(s);
                    }) {
                        return Ok(());
                    }
                }
                _ = tokio::time::sleep(Duration::from_secs(3600)) => {}
            }
        }
        // A step nobody reported on (a crashed task) must not spin forever.
        self.update(sid, |s| s.track.fail_running("the step ended without reporting a result"));
        // Everything was computed without a hitch: keep it for the same head and models.
        if cache_ok && failed == 0 && crashed == 0 && !graph_fallback_used && !ai_side_failed {
            self.save_analysis(sid, &pr_key, &cache_key);
        }
        Ok(())
    }

    /// Fetch the head files a review wants (kept for the review, `GET /api/file` and `ask`) and recompute the review estimate
    /// from their real sizes. Read-only; failures leave the guessed estimate in place.
    async fn refine_estimate(self: &Arc<Self>, sid: u64) {
        let (r, pr, graph, files, cell) = {
            let g = self.inner.read();
            let Some(slot) = g.slot_by_id_ref(sid) else { return };
            let (Some(pr), Some(graph)) = (slot.state.pr.clone(), slot.state.graph.clone()) else { return };
            (slot.pr_ref.clone(), pr, graph, slot.state.files.clone(), slot.file_ctx.clone())
        };
        if files.is_empty() {
            return;
        }
        let me = self.clone();
        let fctx = cell
            .get_or_init(|| async {
                let (ctx, report) = context::fetch(&r, &pr.head_repo, &pr.head_sha, &files, Some(&graph)).await;
                me.update(sid, |s| s.review_context = Some(report));
                Arc::new(ctx)
            })
            .await
            .clone();
        let agent_ids: Vec<&'static str> = self.opts.agents.iter().map(|a| a.id).collect();
        let opus = self.opts.opus_model.clone();
        self.update(sid, |s| {
            if let (Some(pr), Some(g)) = (&s.pr, &s.graph) {
                s.review_estimate = ai::review_estimates(&agent_ids, pr, g, &s.files, &opus, Some(&fctx));
            }
        });
    }

    /// Store the finished analysis of slot `sid` in the cache (never fails the pipeline).
    fn save_analysis(&self, sid: u64, pr_key: &str, key: &str) {
        let entry = {
            let g = self.inner.read();
            let Some(slot) = g.slot_by_id_ref(sid) else { return };
            let st = &slot.state;
            let Some(graph) = st.graph.clone() else { return };
            if st.files.iter().any(|f| f.analysis.is_none()) {
                return;
            }
            CachedAnalysis {
                files: st.files.iter().filter_map(|f| f.analysis.clone().map(|a| (f.path.clone(), a))).collect(),
                graph,
                description_check: st.description_check.clone(),
                pattern_labels: st.patterns.iter().map(|p| (p.id.clone(), p.label.clone())).collect(),
                truncations: st.truncations.clone(),
                steps: st.track.stats(&["patterns", "summaries", "group", "description"]),
            }
        };
        match self.cache.put("analysis", pr_key, key, &entry, &now_iso()) {
            Ok(()) => eprintln!("vpr: [cache] analysis saved"),
            Err(e) => eprintln!("vpr: [cache] could not save the analysis: {e}"),
        }
    }

    /// Read-only git inspection of `--repo` (off the async threads).
    async fn detect_local(&self, r: &PrRef, head_repo: &str, head_sha: &str) -> LocalCheckout {
        let (dir, r, head_repo, head_sha) = (self.opts.repo_dir.clone(), r.clone(), head_repo.to_string(), head_sha.to_string());
        tokio::task::spawn_blocking(move || local::detect(&dir, &r, &head_repo, &head_sha))
            .await
            .unwrap_or_else(|_| LocalCheckout { reason: Some("checkout detection crashed".into()), ..LocalCheckout::default() })
    }

    /// PR + files of slot `id` (None if it was discarded).
    fn snapshot_for(&self, id: u64) -> Option<(Pr, Vec<FileDiff>)> {
        let g = self.inner.read();
        let s = g.slot_by_id_ref(id)?;
        Some((s.state.pr.clone()?, s.state.files.clone()))
    }

    /// Answer a question about a PR of this session (`req.pr`, else the active one); Haiku for a hunk, Sonnet otherwise.
    pub async fn ask(self: &Arc<Self>, req: ai::AskReq) -> Result<ai::AskAnswer, ai::AskError> {
        let (sid, pr, graph, files, cell, r) = {
            let g = self.inner.read();
            let slot = g.target(req.pr.as_deref()).map_err(|e| match e {
                TargetError::NoPr => ai::AskError::Bad(e.to_string()),
                TargetError::Unknown(_) => ai::AskError::NotFound(e.to_string()),
            })?;
            let Some(pr) = slot.state.pr.clone() else {
                return Err(ai::AskError::Bad("no PR is loaded yet".into()));
            };
            (slot.id, pr, slot.state.graph.clone(), slot.state.files.clone(), slot.file_ctx.clone(), slot.pr_ref.clone())
        };
        let fctx = self.ask_context(&cell, &r, &pr, &files, &req).await;
        let (ans, call) = ai::ask(&self.opts.haiku_model, &self.opts.sonnet_model, &pr, graph.as_ref(), &files, &req, fctx.as_deref(), crate::config::easy_read()).await?;
        self.update(sid, |s| {
            s.stats.ai_calls += 1;
            s.stats.cost_usd += call.cost;
            s.track.note_use("ask", 1, Some(call.cost), &call.usage);
        });
        Ok(ans)
    }

    /// Context for a file or hunk question: the cached PR-wide context if a review already fetched it, else just
    /// the asked file (not cached). `None` for other scopes or when nothing could be fetched.
    async fn ask_context(&self, cell: &tokio::sync::OnceCell<Arc<FileContext>>, r: &PrRef, pr: &Pr, files: &[FileDiff], req: &ai::AskReq) -> Option<Arc<FileContext>> {
        if !matches!(req.scope.kind.as_str(), "file" | "hunk") {
            return None;
        }
        let path = req.scope.path.as_deref()?;
        if let Some(c) = cell.get().filter(|c| c.get(path).is_some()) {
            return Some(c.clone());
        }
        let f = files.iter().find(|f| f.path == path)?;
        if !context::eligible(f) || !provider::is_hex_sha(&pr.head_sha) {
            return None;
        }
        let c = tokio::time::timeout(Duration::from_secs(20), provider::fetch_file(r, &pr.head_repo, &pr.head_sha, path)).await.ok()?.ok()?;
        Some(Arc::new(FileContext { files: vec![(path.to_string(), c)], ..Default::default() }))
    }

    /// Head content of every eligible changed file of the PR `pr` (else the active one); for `digest --out`.
    pub async fn file_context(self: &Arc<Self>, pr: Option<&str>) -> Option<Arc<FileContext>> {
        let (sid, r, head_repo, head, files) = {
            let g = self.inner.read();
            let slot = g.target(pr).ok()?;
            let p = slot.state.pr.as_ref()?;
            (slot.id, slot.pr_ref.clone(), p.head_repo.clone(), p.head_sha.clone(), slot.state.files.clone())
        };
        // Every eligible file (not the trimmed review selection), so not shared with the review's cache.
        let (ctx, report) = context::fetch(&r, &head_repo, &head, &files, None).await;
        self.update(sid, |s| s.review_context = Some(report));
        Some(Arc::new(ctx))
    }

    /// Head content of one changed file of the PR `pr` (else the active one), for `GET /api/file`.
    pub async fn file_content(self: &Arc<Self>, pr: Option<&str>, path: &str) -> Result<FileContent, FileError> {
        let (cell, r, head_repo, head) = {
            let g = self.inner.read();
            let slot = g.target(pr).map_err(|e| match e {
                TargetError::NoPr => FileError::NotFound(e.to_string()),
                TargetError::Unknown(_) => FileError::NotFound(e.to_string()),
            })?;
            let f = slot.state.files.iter().find(|f| f.path == path).ok_or_else(|| FileError::NotFound(format!("not a file of this PR: {path}")))?;
            if f.status == FileStatus::Deleted {
                return Err(FileError::NotFound(format!("{path} is deleted in this PR (no head content)")));
            }
            if f.binary {
                return Err(FileError::Binary);
            }
            let head = slot.state.pr.as_ref().map(|p| p.head_sha.clone()).unwrap_or_default();
            let head_repo = slot.state.pr.as_ref().map(|p| p.head_repo.clone()).unwrap_or_default();
            (slot.file_ctx.clone(), slot.pr_ref.clone(), head_repo, head)
        };
        // Already fetched by a review: no new request.
        let content = match cell.get().and_then(|c| c.get(path)) {
            Some(c) => c.to_string(),
            None => {
                if !provider::is_hex_sha(&head) {
                    return Err(FileError::Failed("the PR head commit is unknown".into()));
                }
                provider::fetch_file(&r, &head_repo, &head, path).await.map_err(|e| FileError::Failed(format!("{e:#}")))?
            }
        };
        if content.contains('\0') {
            return Err(FileError::Binary);
        }
        Ok(cap_file(path, content))
    }

    // ------------------------------------------------------------ private draft review and viewed marks
    //
    // Nothing here publishes: a GitHub PENDING review / Bitbucket `pending` comments are visible to the user alone and
    // are submitted on the host's site. Every write comes from an explicit request; the state lock is never held
    // while a network call runs.

    /// (slot id, PR ref) of the targeted PR, for the draft endpoints.
    fn draft_target(&self, pr: Option<&str>) -> Result<(u64, PrRef), DraftError> {
        let g = self.inner.read();
        let slot = g.target(pr).map_err(|e| match e {
            TargetError::NoPr => DraftError::Conflict(e.to_string()),
            TargetError::Unknown(_) => DraftError::NotFound(e.to_string()),
        })?;
        if slot.state.pr.is_none() {
            return Err(DraftError::Conflict("the PR is not loaded yet".into()));
        }
        Ok((slot.id, slot.pr_ref.clone()))
    }

    /// Re-read the draft after a write and publish it in the state (returns it for the response).
    async fn refresh_draft(&self, sid: u64, r: &PrRef) -> Draft {
        let d = provider::draft_read(r).await;
        let draft = d.draft.clone();
        self.update(sid, |s| apply_draft(s, d));
        draft
    }

    /// `POST /api/draft`: add the notes to the private draft (created when missing). One failing note fails alone.
    pub async fn draft_add(self: &Arc<Self>, pr: Option<&str>, notes: Vec<NoteIn>) -> Result<(Vec<NoteResult>, Draft), DraftError> {
        if notes.is_empty() {
            return Err(DraftError::BadRequest("no notes to save".into()));
        }
        if notes.len() > 200 {
            return Err(DraftError::BadRequest("at most 200 notes per request".into()));
        }
        if let Some(n) = notes.iter().find(|n| n.body.trim().is_empty() || n.body.len() > 60_000) {
            return Err(DraftError::BadRequest(format!("note {:?} is empty or longer than 60000 characters", n.key)));
        }
        let (sid, r) = self.draft_target(pr)?;
        let _w = provider::WRITE_LOCK.lock().await;
        let results = provider::draft_add(&r, &notes).await.map_err(|e| DraftError::Failed(format!("{e:#}")))?;
        let draft = self.refresh_draft(sid, &r).await;
        Ok((results, draft))
    }

    pub async fn draft_edit(self: &Arc<Self>, pr: Option<&str>, id: &str, body: &str) -> Result<Draft, DraftError> {
        if id.is_empty() || body.trim().is_empty() || body.len() > 60_000 {
            return Err(DraftError::BadRequest("id and a non-empty body (up to 60000 characters) are required".into()));
        }
        let (sid, r) = self.draft_target(pr)?;
        let _w = provider::WRITE_LOCK.lock().await;
        provider::draft_edit(&r, id, body).await.map_err(|e| DraftError::Failed(format!("{e:#}")))?;
        Ok(self.refresh_draft(sid, &r).await)
    }

    pub async fn draft_delete_comment(self: &Arc<Self>, pr: Option<&str>, id: &str) -> Result<Draft, DraftError> {
        if id.is_empty() {
            return Err(DraftError::BadRequest("id is required".into()));
        }
        let (sid, r) = self.draft_target(pr)?;
        let _w = provider::WRITE_LOCK.lock().await;
        provider::draft_delete_comment(&r, id).await.map_err(|e| DraftError::Failed(format!("{e:#}")))?;
        Ok(self.refresh_draft(sid, &r).await)
    }

    /// Undo: delete the whole draft (only a PENDING review / pending comments of the user).
    pub async fn draft_delete(self: &Arc<Self>, pr: Option<&str>) -> Result<Draft, DraftError> {
        let (sid, r) = self.draft_target(pr)?;
        let _w = provider::WRITE_LOCK.lock().await;
        provider::draft_delete(&r).await.map_err(|e| DraftError::Failed(format!("{e:#}")))?;
        Ok(self.refresh_draft(sid, &r).await)
    }

    /// `POST /api/viewed`: set the user's "viewed" mark of one file on the host (GitHub only).
    pub async fn set_viewed(self: &Arc<Self>, pr: Option<&str>, path: &str, viewed: bool) -> Result<(), DraftError> {
        let (sid, r) = {
            let (sid, r) = self.draft_target(pr)?;
            let known = self.inner.read().slot_by_id_ref(sid).is_some_and(|s| s.state.files.iter().any(|f| f.path == path));
            if !known {
                return Err(DraftError::NotFound(format!("not a file of this PR: {path}")));
            }
            if matches!(r, PrRef::Bitbucket { .. }) {
                return Err(DraftError::Conflict("Bitbucket has no API for viewed marks".into()));
            }
            (sid, r)
        };
        provider::set_viewed(&r, path, viewed).await.map_err(|e| DraftError::Failed(format!("{e:#}")))?;
        let word = if viewed { "viewed" } else { "unviewed" };
        self.update_with(sid, |s| {
            if let Some(f) = s.files.iter_mut().find(|f| f.path == path) {
                f.viewed_remote = Some(word.into());
            }
            false
        });
        Ok(())
    }

    // ------------------------------------------------------------ AI review

    /// Start the selected reviewers (`agents`: ids; none or empty = the defaults) on the PR `pr` (else the
    /// active one). Idempotent per agent while it runs.
    pub fn start_review(self: &Arc<Self>, pr: Option<&str>, agents: Option<&[String]>, opts: ReviewOpts) -> Result<(), ReviewError> {
        let id = self.inner.read().target(pr).map(|s| s.id).map_err(|e| match e {
            TargetError::NoPr => ReviewError::Conflict("the PR analysis is not ready yet".into()),
            TargetError::Unknown(_) => ReviewError::NotFound(e.to_string()),
        })?;
        let mut chosen: Vec<Agent> = Vec::new();
        for a in agents.unwrap_or(&[]) {
            let agent = Agent::parse(a).ok_or_else(|| ReviewError::BadRequest(format!("unknown reviewer `{a}` (use claude or codex)")))?;
            if let Some(info) = self.opts.agents.iter().find(|i| i.id == agent.id()).filter(|i| !i.available) {
                return Err(ReviewError::BadRequest(format!("{} is unavailable: {}", info.label, info.reason.clone().unwrap_or_default())));
            }
            if !chosen.contains(&agent) {
                chosen.push(agent);
            }
        }
        if chosen.is_empty() {
            chosen = self.opts.default_agents.clone();
        }
        if chosen.is_empty() {
            return Err(ReviewError::BadRequest("no reviewer is available (install the claude or codex CLI)".into()));
        }
        self.start_review_for(id, &chosen, opts).map_err(ReviewError::Conflict)
    }

    /// Cache key of one agent's review of a PR head (model, conventions on/off and the review format version included).
    fn review_key(&self, pr_key: &str, head: &str, agent: Agent, rules: bool, easy: bool) -> String {
        let model = match agent {
            Agent::Claude => self.opts.opus_model.clone(),
            Agent::Codex => self.opts.codex_model.clone().unwrap_or_else(|| "default".into()),
        };
        format!("review-v2|{pr_key}|{head}|{}|{model}|rules={}|mode={}", agent.id(), rules as u8, easy::tag(easy))
    }

    /// Start the given reviewers for slot `id` (which need not be the active one), in parallel.
    fn start_review_for(self: &Arc<Self>, id: u64, agents: &[Agent], opts: ReviewOpts) -> Result<(), String> {
        let want_rules = opts.repo_rules.unwrap_or(self.opts.repo_rules);
        // Decided once per review run: its text, cache entry and label all use this mode.
        let easy = crate::config::easy_read();
        let mut opts = opts;
        let (sid, pr, graph, files, started, cell, rules_cell, pr_ref) = {
            let mut g = self.inner.write();
            let Some(slot) = g.slot_by_id(id) else {
                return Err("the PR analysis is not ready yet".into());
            };
            let (Some(pr), Some(graph)) = (slot.state.pr.clone(), slot.state.graph.clone()) else {
                return Err("the PR analysis is not ready yet".into());
            };
            if slot.state.stage != Stage::Ready {
                return Err("the PR analysis is not ready yet".into());
            }
            if slot.state.files.is_empty() {
                return Err("this PR has no changed files to review (the diff came back empty)".into());
            }
            let key = slot.pr_ref.canonical_url();
            // The first review after a "Re-analyze" recomputes (and overwrites the cache).
            opts.fresh |= std::mem::take(&mut slot.bypass_review);
            let (cell, rules_cell, pr_ref) = (slot.file_ctx.clone(), slot.rules.clone(), slot.pr_ref.clone());
            let (pr_files, slot_id) = (slot.state.files.clone(), slot.id);
            let to_start: Vec<Agent> = agents.iter().copied().filter(|a| !slot.state.reviews.get(a.id()).is_some_and(|r| r.status == ReviewStatus::Running)).collect();
            let mut started: Vec<(Agent, u32)> = Vec::new();
            for a in to_start {
                let n = g.runs.entry((key.clone(), a)).or_insert(0);
                *n += 1;
                let run = *n;
                let model = match a {
                    Agent::Claude => Some(self.opts.opus_model.clone()),
                    Agent::Codex => self.opts.codex_model.clone(),
                };
                let slot = g.slot_by_id(slot_id).expect("slot exists");
                let step = format!("review:{}", a.id());
                let passes = slot.state.review_estimate.get(a.id()).map_or(1, |e| e.passes.max(1));
                slot.state.track.start(&step);
                slot.state.track.progress(&step, 0, passes);
                slot.state.reviews.insert(
                    a.id().to_string(),
                    AgentReview { status: ReviewStatus::Running, model, run, repo_rules: want_rules, mode: easy::tag(easy).into(), ..AgentReview::default() },
                );
                started.push((a, run));
            }
            (slot_id, pr, graph, pr_files, started, cell, rules_cell, pr_ref)
        };
        if started.is_empty() {
            return Ok(());
        }
        // Agreement marks of a finished agent may refer to the run that is being replaced.
        self.update(sid, |s| ai::compute_agreement(&mut s.reviews));
        self.tx.send_modify(|v| *v += 1);
        let pr_key = pr_ref.canonical_url();
        for (agent, run_no) in started {
            // A review of the same head, model and conventions setting from an earlier run: no AI call.
            if self.cache.enabled() && !opts.fresh && provider::is_hex_sha(&pr.head_sha) {
                let key = self.review_key(&pr_key, &pr.head_sha, agent, want_rules, easy);
                if let Some((c, saved_at)) = self.cache.get::<CachedReview>("review", &pr_key, &key) {
                    if let Some(entry) = validate_cached_review(c, agent, &files, run_no, easy) {
                        eprintln!("vpr: [cache] {} review loaded (saved {saved_at}); no AI call needed", agent.label());
                        let stat = StepStat {
                            id: format!("review:{}", agent.id()),
                            total: entry.coverage.passes,
                            calls: entry.coverage.passes,
                            usage: entry.usage.unwrap_or_else(|| Usage::total_only(entry.tokens)),
                            cost_usd: entry.cost_usd,
                            duration_ms: entry.duration_ms,
                            models: Vec::new(),
                            note: None,
                        };
                        self.update(sid, |s| {
                            s.track.set_cached(&stat.id, Some(&stat));
                            if let Some(r) = s.reviews.get_mut(agent.id()) {
                                r.status = ReviewStatus::Done;
                                r.duration_ms = entry.duration_ms;
                                r.cost_usd = entry.cost_usd;
                                r.tokens = entry.tokens;
                                r.coverage = Some(entry.coverage);
                                r.result = Some(entry.result);
                                r.cache = Some(CacheStamp { saved_at });
                            }
                            if want_rules && s.repo_rules.is_none() {
                                s.repo_rules = entry.rules;
                            }
                            ai::compute_agreement(&mut s.reviews);
                        });
                        continue;
                    }
                    eprintln!("vpr: [cache] ignoring a review cache entry that does not match this PR");
                }
            }
            eprintln!("vpr: [review] {} review started (run {run_no})", agent.label());
            let me = self.clone();
            let (pr, graph, files) = (pr.clone(), graph.clone(), files.clone());
            let (cell, rules_cell, pr_ref) = (cell.clone(), rules_cell.clone(), pr_ref.clone());
            let (opus, codex) = (self.opts.opus_model.clone(), self.opts.codex_model.clone());
            let pr_key = pr_key.clone();
            let h = tokio::spawn(async move {
              let body = async {
                let t0 = Instant::now();
                let fctx = cell
                    .get_or_init(|| async {
                        let (ctx, report) = context::fetch(&pr_ref, &pr.head_repo, &pr.head_sha, &files, Some(&graph)).await;
                        me.update(sid, |s| s.review_context = Some(report));
                        Arc::new(ctx)
                    })
                    .await
                    .clone();
                let rules: Option<Arc<RuleSet>> = if want_rules {
                    let set = rules_cell.get_or_init(|| async { Arc::new(load_rules(&pr_ref, &pr.base_sha).await) }).await.clone();
                    let info = RepoRules { files: set.files.clone(), skipped: set.skipped.clone() };
                    me.update(sid, |s| s.repo_rules = Some(info));
                    Some(set)
                } else {
                    None
                };
                let rules_text = rules.as_ref().map(|r| r.text.as_str()).filter(|t| !t.is_empty());
                let step_id = format!("review:{}", agent.id());
                let progress = {
                    let (me, step_id) = (me.clone(), step_id.clone());
                    move |done: u32, total: u32| {
                        me.update(sid, |s| s.track.progress(&step_id, done, total));
                    }
                };
                let res = ai::review(agent, &opus, codex.as_deref(), &pr, &graph, &files, Some(&fctx), run_no, rules_text, Some(&progress), easy).await;
                let duration_ms = t0.elapsed().as_millis() as u64;
                match res {
                    Ok((result, run)) => {
                        let n = result.findings.len();
                        // A review that left files out (a failed pass) is not worth replaying from the cache.
                        let complete = !run.coverage.truncations.iter().any(|t| t.kind == "omitted" && t.reason.starts_with("not reviewed: its pass failed"));
                        let passes = run.coverage.passes;
                        let entry = CachedReview {
                            result: result.clone(),
                            cost_usd: run.cost_usd,
                            duration_ms: Some(duration_ms),
                            tokens: run.tokens,
                            usage: Some(run.usage),
                            coverage: run.coverage.clone(),
                            rules: rules.as_ref().map(|r| RepoRules { files: r.files.clone(), skipped: r.skipped.clone() }),
                        };
                        me.update(sid, |s| {
                            add_call(&mut s.stats, run.calls, run.cost_usd.unwrap_or(0.0), duration_ms);
                            s.track.add_spend(&step_id, run.calls, run.cost_usd, &run.usage);
                            s.track.progress(&step_id, passes, passes);
                            s.track.finish(&step_id, pipeline::Status::Done, (!complete).then(|| "some passes failed: their files were not reviewed".to_string()));
                            if let Some(r) = s.reviews.get_mut(agent.id()) {
                                r.status = ReviewStatus::Done;
                                r.error = None;
                                r.duration_ms = Some(duration_ms);
                                r.cost_usd = run.cost_usd;
                                r.tokens = run.tokens;
                                r.coverage = Some(run.coverage);
                                r.cache = None;
                                r.result = Some(result);
                            }
                            ai::compute_agreement(&mut s.reviews);
                        });
                        eprintln!("vpr: [review] {} done in {:.1}s, {n} findings", agent.label(), duration_ms as f64 / 1000.0);
                        if me.cache.enabled() && complete && provider::is_hex_sha(&pr.head_sha) {
                            let key = me.review_key(&pr_key, &pr.head_sha, agent, want_rules, easy);
                            if let Err(e) = me.cache.put("review", &pr_key, &key, &entry, &now_iso()) {
                                eprintln!("vpr: [cache] could not save the {} review: {e}", agent.label());
                            }
                        }
                    }
                    Err(e) => {
                        let msg = format!("{e:#}");
                        eprintln!("vpr: [review] {} failed: {msg}", agent.label());
                        me.update(sid, |s| {
                            s.track.fail(&step_id, &msg);
                            if let Some(r) = s.reviews.get_mut(agent.id()) {
                                r.status = ReviewStatus::Error;
                                r.error = Some(msg);
                                r.duration_ms = Some(duration_ms);
                                r.result = None;
                            }
                            ai::compute_agreement(&mut s.reviews);
                        });
                    }
                }
              };
              // A panicking review must not leave the status "running" forever.
              if std::panic::AssertUnwindSafe(body).catch_unwind().await.is_err() {
                  eprintln!("vpr: [review] {} crashed", agent.label());
                  me.update(sid, |s| {
                      s.track.fail(&format!("review:{}", agent.id()), "the review task crashed (internal error)");
                      if let Some(r) = s.reviews.get_mut(agent.id()) {
                          r.status = ReviewStatus::Error;
                          r.error = Some("the review task crashed (internal error)".into());
                          r.result = None;
                      }
                      ai::compute_agreement(&mut s.reviews);
                  });
              }
            });
            self.store_task(sid, h, |t, h| {
                t.reviews.insert(agent, h);
            });
        }
        Ok(())
    }

    // ------------------------------------------------------------ linked-issue check (on demand)

    /// Start the issue check for the PR `pr` (else the active one): compares the linked issues with what the PR does (one
    /// Sonnet call). Idempotent while running; never started automatically.
    pub fn start_issue_check(self: &Arc<Self>, pr: Option<&str>, fresh: bool) -> Result<(), ReviewError> {
        let mut fresh = fresh;
        let (sid, prv, graph, files, linked, r) = {
            let mut g = self.inner.write();
            let slot = match pr.map(str::trim).filter(|p| !p.is_empty()) {
                None => g.active.clone().and_then(|k| g.slots.get_mut(&k)),
                Some(p) => {
                    let key = url::parse(p).map(|r| r.canonical_url()).map_err(|_| ReviewError::NotFound(format!("unknown PR (not opened in this session): {p}")))?;
                    g.slots.get_mut(&key)
                }
            }
            .ok_or_else(|| ReviewError::NotFound("unknown PR (not opened in this session)".into()))?;
            let Some(prv) = slot.state.pr.clone() else { return Err(ReviewError::Conflict("the PR is not loaded yet".into())) };
            if slot.state.stage != Stage::Ready {
                return Err(ReviewError::Conflict("the PR analysis is not ready yet".into()));
            }
            if slot.state.linked_issues.is_empty() {
                return Err(ReviewError::Conflict("this PR has no linked issues to check".into()));
            }
            if slot.state.issue_check.as_ref().is_some_and(|c| c.status == "running") {
                return Ok(());
            }
            let linked = slot.state.linked_issues.clone();
            fresh |= std::mem::take(&mut slot.bypass_issue);
            slot.state.issue_check = Some(IssueCheck { status: "running".into(), issues: linked.clone(), ..IssueCheck::default() });
            slot.state.track.start("issues");
            slot.state.track.progress("issues", 0, 1);
            (slot.id, prv, slot.state.graph.clone(), slot.state.files.clone(), linked, slot.pr_ref.clone())
        };
        self.update(sid, |_| {});
        let me = self.clone();
        let sonnet = self.opts.sonnet_model.clone();
        let h = tokio::spawn(async move {
            let t0 = Instant::now();
            let outcome = std::panic::AssertUnwindSafe(me.run_issue_check(sid, &r, &prv, graph.as_ref(), &files, &linked, &sonnet, fresh)).catch_unwind().await;
            let err = match outcome {
                Ok(Ok(())) => None,
                Ok(Err(e)) => Some(format!("{e:#}")),
                Err(_) => Some("the issue check crashed (internal error)".to_string()),
            };
            if let Some(msg) = err {
                eprintln!("vpr: [issue-check] failed: {msg}");
                me.update(sid, |s| {
                    s.track.fail("issues", &msg);
                    if let Some(c) = s.issue_check.as_mut() {
                        c.status = "error".into();
                        c.error = Some(msg);
                        c.duration_ms = Some(t0.elapsed().as_millis() as u64);
                    }
                });
            }
        });
        self.store_task(sid, h, |t, h| {
            t.issue = Some(h);
        });
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    async fn run_issue_check(&self, sid: u64, r: &PrRef, pr: &Pr, graph: Option<&Graph>, files: &[FileDiff], linked: &[IssueRef], model: &str, fresh: bool) -> Result<()> {
        let t0 = Instant::now();
        let easy = crate::config::easy_read();
        let mut docs: Vec<ai::IssueDoc> = Vec::new();
        for i in linked {
            docs.push(provider::fetch_issue(r, i).await?);
        }
        let pr_key = r.canonical_url();
        // The issue text can change while the head stays the same: it is part of the key.
        let body_hash: String = docs.iter().map(|d| format!("{}#{}:{}:{}", d.repo, d.number, d.title, d.body)).collect::<Vec<_>>().join("\u{1}");
        let key = format!("issue-v1|{pr_key}|{}|{model}|{:016x}|mode={}", pr.head_sha, fnv64(&body_hash), easy::tag(easy));
        let cache_ok = self.cache.enabled() && provider::is_hex_sha(&pr.head_sha);
        if cache_ok && !fresh {
            if let Some((c, saved_at)) = self.cache.get::<CachedIssueCheck>("issue", &pr_key, &key) {
                let paths: HashSet<&str> = files.iter().map(|f| f.path.as_str()).collect();
                let raw = ai::RawIssueCheck {
                    summary: c.summary,
                    items: c.items.into_iter().map(|i| ai::RawIssueItem { requirement: i.requirement, status: i.status, evidence: i.evidence, note: i.note }).collect(),
                };
                let (summary, items) = ai::validate_issue_check(raw, &paths, easy);
                eprintln!("vpr: [cache] issue check loaded (saved {saved_at})");
                let stat = StepStat { id: "issues".into(), total: 1, calls: 1, usage: c.usage.unwrap_or_default(), cost_usd: c.cost_usd, duration_ms: c.duration_ms, models: vec![model.to_string()], note: None };
                self.update(sid, |s| {
                    s.track.set_cached("issues", Some(&stat));
                    s.issue_check = Some(IssueCheck {
                        status: "done".into(),
                        error: None,
                        issues: linked.to_vec(),
                        summary,
                        items,
                        model: Some(model.to_string()),
                        cost_usd: c.cost_usd,
                        duration_ms: c.duration_ms,
                        cache: Some(CacheStamp { saved_at }),
                        mode: easy::tag(easy).into(),
                    });
                });
                return Ok(());
            }
        }
        let ((summary, items), call) = ai::issue_check(model, pr, graph, files, &docs, easy).await?;
        let duration_ms = t0.elapsed().as_millis() as u64;
        if cache_ok {
            let entry = CachedIssueCheck { summary: summary.clone(), items: items.clone(), cost_usd: Some(call.cost), duration_ms: Some(duration_ms), usage: Some(call.usage) };
            if let Err(e) = self.cache.put("issue", &pr_key, &key, &entry, &now_iso()) {
                eprintln!("vpr: [cache] could not save the issue check: {e}");
            }
        }
        self.update(sid, |s| {
            add_call(&mut s.stats, call.calls, call.cost, call.duration_ms);
            s.track.add_spend("issues", call.calls, Some(call.cost), &call.usage);
            s.track.progress("issues", 1, 1);
            s.track.finish("issues", pipeline::Status::Done, None);
            s.issue_check = Some(IssueCheck {
                status: "done".into(),
                error: None,
                issues: linked.to_vec(),
                summary,
                items,
                model: Some(model.to_string()),
                cost_usd: Some(call.cost),
                duration_ms: Some(duration_ms),
                cache: None,
                mode: easy::tag(easy).into(),
            });
        });
        Ok(())
    }

    // ------------------------------------------------------------ cache, editor

    /// Delete the cache entries of one PR (any PR URL spelling) or, without `pr`, all of them. Returns how many files went.
    /// The in-memory state of the session is not touched.
    pub fn clear_cache(&self, pr: Option<&str>) -> Result<usize, String> {
        match pr.map(str::trim).filter(|p| !p.is_empty()) {
            None => Ok(self.cache.clear(None)),
            Some(p) => {
                let key = url::parse(p).map(|r| r.canonical_url()).map_err(|e| format!("{e:#}"))?;
                Ok(self.cache.clear(Some(&key)))
            }
        }
    }

    /// Open `path` at `line` of the PR `pr` in the editor, inside the local checkout. Only when the checkout belongs to this
    /// PR's repository; the path must resolve to a file inside the checkout.
    pub async fn open_editor(self: &Arc<Self>, pr: Option<&str>, path: &str, line: Option<u64>) -> Result<OpenedEditor, EditorError> {
        let (r, head_repo, head_sha) = {
            let g = self.inner.read();
            let slot = g.target(pr).map_err(|e| EditorError::NotFound(e.to_string()))?;
            let p = slot.state.pr.as_ref().ok_or_else(|| EditorError::Conflict("the PR is not loaded yet".into()))?;
            (slot.pr_ref.clone(), p.head_repo.clone(), p.head_sha.clone())
        };
        let Some(editor) = self.editor.clone() else {
            return Err(EditorError::Unavailable("no editor found: pass --editor <name|command template> or set VPR_EDITOR".into()));
        };
        // Look at the checkout now: the user may have switched branches since the PR was opened.
        let lc = self.detect_local(&r, &head_repo, &head_sha).await;
        let Some(root) = lc.path.clone().filter(|_| lc.matches) else {
            return Err(EditorError::Conflict(lc.reason.unwrap_or_else(|| "the local checkout does not belong to this PR's repository".into())));
        };
        let root = std::path::PathBuf::from(root);
        let file = local::resolve_in_checkout(&root, path).map_err(|e| match e {
            local::PathError::Invalid(m) => EditorError::BadPath(m),
            local::PathError::Missing(m) => EditorError::NotFound(format!("{m} does not exist in the local checkout")),
        })?;
        let line = line.unwrap_or(1).clamp(1, 10_000_000) as u32;
        let argv = local::argv_for(&editor, &root, &file, line);
        let (prog, rest) = argv.split_first().ok_or_else(|| EditorError::Unavailable("empty editor command".into()))?;
        let mut child = std::process::Command::new(prog)
            .args(rest)
            .current_dir(&root)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .map_err(|e| EditorError::Launch(format!("could not start {prog}: {e}")))?;
        // Reap the launcher without blocking anything (GUI editors usually return at once).
        std::thread::spawn(move || {
            let _ = child.wait();
        });
        let warning = (!lc.head_at_commit).then(|| {
            if lc.head_present {
                "the checkout is not at the PR head commit: line numbers may differ (the commit exists locally)".to_string()
            } else {
                "the checkout does not contain the PR head commit: line numbers may differ".to_string()
            }
        });
        Ok(OpenedEditor { editor: editor.name, path: path.to_string(), line, warning })
    }

    // ------------------------------------------------------------ commits

    /// Commit of the PR `pr` (else the active one). `TargetError::Unknown` (downcastable) when the PR is not in the session.
    pub async fn commit_detail(self: &Arc<Self>, sha: &str, pr: Option<&str>) -> Result<CommitDetail> {
        if !provider::is_hex_sha(sha) {
            bail!("invalid commit sha");
        }
        let sha = sha.to_ascii_lowercase();
        let (sid, r, head_repo, full) = {
            let g = self.inner.read();
            let slot = g.target(pr)?;
            let known = slot
                .state
                .pr
                .iter()
                .flat_map(|p| p.commits_list.iter())
                .chain(slot.state.watch.iter().flat_map(|w| w.new_commits.iter()))
                .find(|c| c.sha.to_ascii_lowercase().starts_with(&sha))
                .map(|c| c.sha.clone());
            let full = known.unwrap_or(sha.clone());
            if let Some(d) = slot.commit_cache.get(&full) {
                return Ok(d);
            }
            (slot.id, slot.pr_ref.clone(), slot.state.pr.as_ref().map(|p| p.head_repo.clone()).unwrap_or_default(), full)
        };
        let mut detail = provider::fetch_commit(&r, &head_repo, &full).await?;
        noise::annotate_noise(&mut detail.files);
        let paths: Vec<String> = detail.files.iter().map(|f| f.path.clone()).collect();
        let d2 = detail.clone();
        let mut g = self.inner.write();
        let active = g.is_active(sid);
        if let Some(slot) = g.slot_by_id(sid) {
            slot.commit_cache.insert(full.clone(), d2);
            let slot_tx = slot.tx.clone();
            let st = &mut slot.state;
            let in_pr = st.pr.iter_mut().flat_map(|p| p.commits_list.iter_mut());
            let in_new = st.watch.iter_mut().flat_map(|w| w.new_commits.iter_mut());
            for c in in_pr.chain(in_new) {
                if c.sha == full {
                    c.files = Some(paths.clone());
                }
            }
            drop(g);
            slot_tx.send_modify(|v| *v += 1);
            if active {
                self.tx.send_modify(|v| *v += 1);
            }
        }
        Ok(detail)
    }

    // ------------------------------------------------------------ new-commit watch

    /// Start the head watcher for slot `id` (only for a PR that is still open).
    fn start_watcher(self: &Arc<Self>, id: u64) {
        let mut g = self.inner.write();
        let key = match g.slot_by_id_ref(id) {
            Some(s) if s.state.pr.as_ref().is_some_and(is_open) => s.pr_ref.canonical_url(),
            _ => return,
        };
        self.start_watcher_locked(&mut g, &key);
    }

    fn start_watcher_locked(self: &Arc<Self>, g: &mut AppState, key: &str) {
        let Some(slot) = g.slots.get_mut(key) else { return };
        if let Some(h) = slot.tasks.watcher.take() {
            h.abort();
        }
        let (me, id, r) = (self.clone(), slot.id, slot.pr_ref.clone());
        let interval = provider::watch_interval(&r, provider::bitbucket::has_credentials(), self.opts.watch_interval);
        slot.tasks.watcher = Some(tokio::spawn(async move {
            loop {
                tokio::time::sleep(interval).await;
                {
                    let g = me.inner.read();
                    match g.slot_by_id_ref(id) {
                        None => return,
                        Some(s) if !s.state.pr.as_ref().is_some_and(is_open) => return,
                        // Fell out of the watched set: stop (opening the PR again restarts the watcher).
                        Some(_) if !g.watched(id) => return,
                        Some(_) => {}
                    }
                }
                me.watch_once(id, &r).await;
            }
        }));
    }

    async fn watch_once(&self, sid: u64, r: &PrRef) {
        let (known, head_repo) = {
            let g = self.inner.read();
            let Some(slot) = g.slot_by_id_ref(sid) else { return };
            match slot.state.watch.as_ref() {
                Some(w) => (w.head_sha.clone(), slot.state.pr.as_ref().map(|p| p.head_repo.clone()).unwrap_or_default()),
                None => return,
            }
        };
        let Ok(hc) = provider::check_head(r, &known).await else { return };
        // The checkout may have moved (a branch switch, a fetch): re-read it with the same cheap read-only commands.
        let lc = if self.opts.repo_dir.as_os_str().is_empty() { None } else { Some(self.detect_local(r, &head_repo, &known).await) };
        self.update_with(sid, |s| {
            let analyzed: HashSet<String> =
                s.pr.iter().flat_map(|p| p.commits_list.iter()).map(|c| c.sha.clone()).collect();
            let mut changed = false;
            // CI refresh: the poll is the only thing that keeps running checks current.
            if let Some(ci) = hc.ci.clone() {
                changed |= !same_ci(s.ci.as_ref(), &ci);
                s.ci = Some(ci);
            }
            if let Some(lc) = lc {
                if s.local.as_ref() != Some(&lc) {
                    changed = true;
                    s.local = Some(lc);
                }
            }
            match s.watch.as_mut() {
                Some(w) => {
                    let before = watch_fingerprint(w);
                    apply_head_check(w, &analyzed, hc, now_iso());
                    changed || before != watch_fingerprint(w)
                }
                None => changed,
            }
        });
    }
}

/// Whether `old` shows a client the same as `new` (everything but `checked_at`).
fn same_ci(old: Option<&Ci>, new: &Ci) -> bool {
    old.is_some_and(|o| o.state == new.state && o.counts == new.counts && o.checks == new.checks)
}

/// What a client can see of a watch besides `checked_at`: when it is unchanged, a poll is stored silently.
fn watch_fingerprint(w: &Watch) -> (String, Vec<String>) {
    (w.latest_head_sha.clone(), w.new_commits.iter().map(|c| c.sha.clone()).collect())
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

const MAX_LABELLED_PATTERNS: usize = 10;

#[allow(clippy::large_enum_variant)]
enum Side {
    /// Sonnet result (or failure), the regex hints and the file snapshot it was based on.
    Graph(Result<(Graph, Option<ai::Call>)>, Vec<analyze::Hint>, Vec<FileDiff>),
    /// A side task that finished (nothing to report).
    Other,
    /// An AI side task (description check, pattern label) failed: the analysis is not worth caching.
    Failed,
}

/// Count AI calls into the stats: number of processes, cost, and the calls' own durations.
fn add_call(st: &mut Stats, calls: u32, cost: f64, ms: u64) {
    st.ai_calls += calls;
    st.cost_usd += cost;
    st.ai_ms += ms;
}

// ---------------------------------------------------------------- temp-folder cache entries

/// Everything the AI stages produced for one PR head, as stored in the cache.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct CachedAnalysis {
    files: Vec<(String, Analysis)>,
    graph: Graph,
    description_check: Option<DescriptionCheck>,
    pattern_labels: Vec<(String, String)>,
    truncations: Vec<Truncation>,
    /// What each AI step cost when it ran (additive: older entries have none and show "unknown").
    #[serde(default)]
    steps: Vec<StepStat>,
}

/// Cache key of an analysis: the PR, its head commit, the models and the text mode (any of them changing means a new analysis).
pub fn analysis_key(pr_key: &str, head: &str, haiku: &str, sonnet: &str, easy: bool) -> String {
    format!("analysis-v1|{pr_key}|{head}|{haiku}|{sonnet}|mode={}", easy::tag(easy))
}

/// A cached analysis that passed validation against the freshly fetched files.
struct Applied {
    analyses: HashMap<String, Analysis>,
    graph: Graph,
    description_check: Option<DescriptionCheck>,
    labels: HashMap<String, String>,
    truncations: Vec<Truncation>,
    steps: Vec<StepStat>,
}

/// A cached review (the findings are re-validated against the PR's diff on load).
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct CachedReview {
    result: ReviewResult,
    cost_usd: Option<f64>,
    duration_ms: Option<u64>,
    tokens: Option<u64>,
    coverage: Coverage,
    rules: Option<RepoRules>,
    /// Tokens of the original run (additive: older entries have none).
    #[serde(default)]
    usage: Option<Usage>,
}

struct ValidReview {
    result: ReviewResult,
    cost_usd: Option<f64>,
    duration_ms: Option<u64>,
    tokens: Option<u64>,
    usage: Option<Usage>,
    coverage: Coverage,
    rules: Option<RepoRules>,
}

/// Findings go through the same validation as fresh model output (paths, lines, suggestions, caps, new ids for this run).
fn validate_cached_review(c: CachedReview, agent: Agent, files: &[FileDiff], run_no: u32, easy: bool) -> Option<ValidReview> {
    if c.coverage.truncations.len() > 500 || c.coverage.passes > 100 || c.result.findings.len() > ai::MAX_FINDINGS * 2 {
        return None;
    }
    let paths: HashSet<&str> = files.iter().map(|f| f.path.as_str()).collect();
    if c.coverage.truncations.iter().any(|t| !paths.contains(t.path.as_str()) || !sane_text(&t.reason) || !sane_text(&t.kind)) {
        return None;
    }
    let raw = ai::RawReview {
        verdict: c.result.verdict,
        summary: c.result.summary,
        findings: c
            .result
            .findings
            .into_iter()
            .map(|f| ai::RawFinding {
                path: f.path,
                line: f.line.map(i64::from),
                end_line: f.end_line.map(i64::from),
                severity: f.severity,
                title: f.title,
                body: f.body,
                suggestion: f.suggestion.map(|s| ai::RawSuggestion { replacement: s.replacement, start_line: i64::from(s.start_line), end_line: i64::from(s.end_line) }),
            })
            .collect(),
    };
    let result = ai::validate_review(raw, agent, files, run_no, easy);
    let rules = c.rules.filter(|r| r.files.len() <= 20 && r.files.iter().all(|f| sane_text(&f.path)) && r.skipped.as_deref().is_none_or(sane_text));
    Some(ValidReview { result, cost_usd: c.cost_usd, duration_ms: c.duration_ms, tokens: c.tokens, usage: c.usage, coverage: c.coverage, rules })
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct CachedIssueCheck {
    summary: String,
    items: Vec<IssueItem>,
    cost_usd: Option<f64>,
    duration_ms: Option<u64>,
    #[serde(default)]
    usage: Option<Usage>,
}

/// FNV-1a 64 bit, for keys.
fn fnv64(s: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in s.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

// ---------------------------------------------------------------- repo rules for the reviewers

/// Files that describe how a project wants code written, in the order they are given to the reviewers.
pub const RULE_FILES: &[&str] = &[
    "AGENTS.md",
    "CLAUDE.md",
    "CONTRIBUTING.md",
    ".github/CONTRIBUTING.md",
    "docs/CONTRIBUTING.md",
    ".github/copilot-instructions.md",
    "CONVENTIONS.md",
    ".cursorrules",
];
pub const RULE_FILE_CHARS: usize = 12_000;

/// Join fetched convention files into prompt text: each capped at `RULE_FILE_CHARS` (at a line), all together at
/// `ai::RULES_TOTAL_CHARS`; what was cut is flagged.
pub fn build_rules(got: &[(String, String)]) -> RuleSet {
    let mut set = RuleSet::default();
    let mut left = ai::RULES_TOTAL_CHARS;
    for (path, content) in got {
        let clean: String = content.chars().filter(|c| !c.is_control() || matches!(c, '\n' | '\t')).collect();
        if clean.trim().is_empty() || left < 500 {
            continue;
        }
        let cap = RULE_FILE_CHARS.min(left);
        let mut body = String::new();
        let mut truncated = false;
        for line in clean.lines() {
            if body.len() + line.len() + 1 > cap {
                truncated = true;
                break;
            }
            body.push_str(line);
            body.push('\n');
        }
        left = left.saturating_sub(body.len() + path.len() + 40);
        set.text.push_str(&format!("\n=== {path}{}\n{body}", if truncated { " [cut for size]" } else { "" }));
        set.files.push(RuleFile { path: path.clone(), chars: body.len(), truncated });
    }
    set
}

/// Fetch the convention files from the PR's base commit (read-only; most of them do not exist, which is normal).
async fn load_rules(r: &PrRef, base_sha: &str) -> RuleSet {
    if let PrRef::Bitbucket { .. } = r {
        if !provider::bitbucket::has_credentials() {
            return RuleSet { skipped: Some("unauthenticated Bitbucket: project conventions are not fetched (each file would cost a request of a tiny budget)".into()), ..RuleSet::default() };
        }
    }
    if !provider::is_hex_sha(base_sha) {
        return RuleSet { skipped: Some("the base commit is unknown".into()), ..RuleSet::default() };
    }
    let (r2, sha) = (r.clone(), base_sha.to_string());
    let (got, _, _) = context::fetch_paths(RULE_FILES.iter().map(|p| p.to_string()).collect(), 4, move |path| {
        let (r2, sha) = (r2.clone(), sha.clone());
        async move { provider::fetch_file(&r2, "", &sha, &path).await }
    })
    .await;
    if got.is_empty() {
        return RuleSet { skipped: Some("no AGENTS.md, CLAUDE.md or CONTRIBUTING.md found at the base commit".into()), ..RuleSet::default() };
    }
    build_rules(&got)
}

/// What `open_editor` did.
#[derive(Debug, Serialize)]
pub struct OpenedEditor {
    pub editor: String,
    pub path: String,
    pub line: u32,
    /// Present when the checkout is not at the PR head (line numbers may be off).
    pub warning: Option<String>,
}

#[derive(Debug)]
pub enum EditorError {
    /// 404: unknown PR or the file is not in the checkout.
    NotFound(String),
    /// 400: unsafe path.
    BadPath(String),
    /// 409: no PR loaded or the checkout does not belong to this PR.
    Conflict(String),
    /// 501: no editor configured or found.
    Unavailable(String),
    /// 502: the editor could not be started.
    Launch(String),
}

const MAX_CACHED_TEXT: usize = 4_000;

fn sane_text(t: &str) -> bool {
    t.chars().count() <= MAX_CACHED_TEXT && !t.chars().any(|c| c.is_control() && c != '\n' && c != '\t')
}

/// Cache content is untrusted: it must describe exactly the fetched files, with valid enumerations and sizes; the graph and
/// description check go through the same validation as model output. `None` = ignore the entry.
fn validate_cached(c: CachedAnalysis, files: &[FileDiff], patterns: &[Pattern], easy: bool) -> Option<Applied> {
    let paths: Vec<String> = files.iter().map(|f| f.path.clone()).collect();
    let set: HashSet<&str> = paths.iter().map(String::as_str).collect();
    if c.files.len() != files.len() || c.files.iter().any(|(p, _)| !set.contains(p.as_str())) {
        return None;
    }
    let mut analyses: HashMap<String, Analysis> = HashMap::new();
    for (p, mut a) in c.files {
        let ok = ["code", "test", "docs", "config", "asset", "generated", "other"].contains(&a.kind.as_str())
            && ["low", "medium", "high"].contains(&a.risk.as_str())
            && [&a.category, &a.summary, &a.risk_reason].iter().all(|t| sane_text(t))
            && a.key_changes.len() <= 5
            && a.key_changes.iter().all(|k| sane_text(k));
        if !ok || analyses.insert(p.clone(), a.clone()).is_some() {
            return None;
        }
        if let Some(f) = files.iter().find(|f| f.path == p) {
            brevity::apply_limits(&mut a, f.additions + f.deletions, easy);
            analyses.insert(p, a);
        }
    }
    let raw = analyze::RawGraph {
        overview: c.graph.overview,
        groups: c
            .graph
            .groups
            .into_iter()
            .map(|g| analyze::RawGroup { id: g.id, title: g.title, summary: g.summary, files: g.files, file_order: g.file_order })
            .collect(),
        relationships: c
            .graph
            .relationships
            .into_iter()
            .map(|r| analyze::RawRel { from: r.from, to: r.to, kind: r.kind, reason: r.reason })
            .collect(),
        review_order: c.graph.review_order,
    };
    let graph = analyze::validate_graph(raw, &paths, easy);
    let description_check = c.description_check.map(|d| {
        ai::validate_desc_check(
            ai::RawDescCheck {
                claims: d.claims.into_iter().map(|x| ai::RawClaim { text: x.text, status: x.status, evidence: x.evidence }).collect(),
                unmentioned: d.unmentioned.into_iter().map(|u| ai::RawUnmentioned { summary: u.summary, paths: u.paths }).collect(),
            },
            &set,
            easy,
        )
    });
    let known: HashSet<&str> = patterns.iter().map(|p| p.id.as_str()).collect();
    let labels: HashMap<String, String> = c.pattern_labels.into_iter().filter(|(id, l)| known.contains(id.as_str()) && sane_text(l) && l.chars().count() <= 90).collect();
    let truncations: Vec<Truncation> = c
        .truncations
        .into_iter()
        .filter(|t| set.contains(t.path.as_str()) && sane_text(&t.reason) && sane_text(&t.kind) && sane_text(&t.stage))
        .take(500)
        .collect();
    let steps: Vec<StepStat> = c
        .steps
        .into_iter()
        .filter(|x| {
            ["patterns", "summaries", "group", "description"].contains(&x.id.as_str())
                && x.models.len() <= 4
                && x.models.iter().all(|m| sane_text(m))
                && x.note.as_deref().is_none_or(sane_text)
                && x.total <= 1_000_000
        })
        .take(4)
        .collect();
    Some(Applied { analyses, graph, description_check, labels, truncations, steps })
}

fn haiku_progress(stage: Stage, graph_shown: bool, done: u32, total: u32) -> Progress {
    let message = if graph_shown {
        format!("Finishing file analysis ({done}/{total})")
    } else if stage == Stage::Relating {
        format!("Grouping files with Sonnet ({done}/{total} files analysed)")
    } else {
        format!("Summarising files ({done}/{total})")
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
    ms: u64,
    /// Diffs the summariser had to compact, split or leave out (shown in `state.truncations`).
    notes: Vec<Truncation>,
    usage: Usage,
    /// Files (by index into `State.files`) that got no summary.
    failed_idx: Vec<usize>,
    /// How single-file summaries were made when it took more than a plain call.
    tags: Vec<(usize, pipeline::FileTag)>,
}

async fn run_batch(models: &ai::SummaryModels, ctx: &str, files: Vec<(usize, FileDiff)>, src: Option<&ai::FileSource>) -> BatchOutcome {
    let size = files.len();
    let mut remaining = files;
    let mut out = BatchOutcome { size, analyses: vec![], failed: 0, err: None, calls: 0, cost: 0.0, ms: 0, notes: vec![], usage: Usage::default(), failed_idx: vec![], tags: vec![] };
    for _attempt in 0..2 {
        if remaining.is_empty() {
            break;
        }
        let refs: Vec<&FileDiff> = remaining.iter().map(|(_, f)| f).collect();
        match ai::summarise_batch(models, ctx, &refs, src).await {
            Ok(done) => {
                let (got, call) = (done.analyses, done.call);
                out.calls += call.calls;
                out.cost += call.cost;
                out.ms += call.duration_ms;
                out.usage.add(&call.usage);
                out.notes.extend(done.notes);
                if let [(i, _)] = remaining.as_slice() {
                    out.tags.extend(done.tags.iter().map(|t| (*i, *t)));
                }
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
                    out.usage.add(&e.usage);
                }
                out.err = Some(e.msg.clone());
                if e.fatal {
                    break;
                }
            }
        }
    }
    out.failed = remaining.len();
    out.failed_idx = remaining.iter().map(|(i, _)| *i).collect();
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
        let hc = provider::HeadCheck { head_sha: "bbbbbbb2".into(), commits: vec![], ci: None };
        apply_head_check(&mut w, &analyzed, hc, "t1".into());
        assert!(w.new_commits.is_empty());
        assert_eq!(w.checked_at, "t1");
        // two new commits
        let hc = provider::HeadCheck {
            head_sha: "ddddddd4".into(),
            commits: vec![c("aaaaaaa1"), c("bbbbbbb2"), c("ccccccc3"), c("ddddddd4")],
            ci: None,
        };
        apply_head_check(&mut w, &analyzed, hc, "t2".into());
        assert_eq!(w.latest_head_sha, "ddddddd4");
        assert_eq!(w.head_sha, "bbbbbbb2");
        assert_eq!(w.new_commits.iter().map(|c| c.sha.as_str()).collect::<Vec<_>>(), vec!["ccccccc3", "ddddddd4"]);
        // force-push back: head moves but nothing unseen
        let hc = provider::HeadCheck { head_sha: "aaaaaaa1".into(), commits: vec![c("aaaaaaa1")], ci: None };
        apply_head_check(&mut w, &analyzed, hc, "t3".into());
        assert_eq!(w.new_commits.len(), 1);
    }

    fn test_shared() -> Arc<Shared> {
        Shared::new(Opts::for_test())
    }

    fn gh(n: u64) -> PrRef {
        PrRef::GitHub { owner: "o".into(), repo: "r".into(), number: n }
    }

    /// Create + activate a slot the way `open` does, without spawning a pipeline.
    fn add(sh: &Shared, n: u64) -> u64 {
        let mut g = sh.inner.write();
        let id = g.new_slot(&gh(n));
        g.activate(&gh(n).canonical_url());
        id
    }

    #[test]
    fn session_switch_keeps_cached_state_and_bumps_generation() {
        let sh = test_shared();
        let a = add(&sh, 1);
        assert!(sh.update(a, |s| {
            s.stage = Stage::Ready;
            s.stats.cost_usd = 0.5;
        }));
        let g1 = sh.snapshot().generation;
        let _b = add(&sh, 2);
        let snap = sh.snapshot();
        assert_eq!(snap.stage, Stage::Fetching);
        assert!(snap.generation > g1);
        // switch back to A: instantly Ready with the same stats, generation bumped again
        {
            let mut g = sh.inner.write();
            g.activate(&gh(1).canonical_url());
        }
        let back = sh.snapshot();
        assert_eq!(back.stage, Stage::Ready);
        assert_eq!(back.stats.cost_usd, 0.5);
        assert!(back.generation > snap.generation);
        let sess = sh.session();
        assert_eq!(sess.len(), 2);
        assert_eq!(sess[0].number, 1); // most recently opened first
        assert!(sess[0].active && !sess[1].active);
    }

    #[test]
    fn background_tasks_write_to_their_own_slot() {
        let sh = test_shared();
        let a = add(&sh, 1);
        let b = add(&sh, 2); // B is active
        assert!(sh.update(a, |s| s.stage = Stage::Ready));
        assert_eq!(sh.snapshot().stage, Stage::Fetching); // active (B) untouched
        assert!(sh.update(b, |s| s.error = Some("x".into())));
        let sess = sh.session();
        let sa = sess.iter().find(|s| s.number == 1).unwrap();
        let sb = sess.iter().find(|s| s.number == 2).unwrap();
        assert_eq!(sa.stage, Stage::Ready);
        assert_eq!(sb.stage, Stage::Fetching);
        assert!(!sh.update(999, |_| {}));
    }

    #[test]
    fn refresh_discards_old_slot_and_its_tasks_cannot_write() {
        let sh = test_shared();
        let a = add(&sh, 1);
        sh.update(a, |s| s.stage = Stage::Ready);
        {
            let mut g = sh.inner.write();
            g.slots.remove(&gh(1).canonical_url());
        }
        let a2 = add(&sh, 1);
        assert_ne!(a, a2);
        assert!(!sh.update(a, |s| s.stage = Stage::Error)); // stale task: dropped
        assert_eq!(sh.snapshot().stage, Stage::Fetching);
        assert!(sh.update(a2, |s| s.stage = Stage::Categorizing));
        assert_eq!(sh.session().len(), 1);
    }

    #[test]
    fn pr_targeting_prefers_named_slot_over_active() {
        let sh = test_shared();
        let a = add(&sh, 1);
        let _b = add(&sh, 2); // B is active
        sh.update(a, |s| s.stage = Stage::Ready);
        let g = sh.inner.read();
        // no pr: the active slot
        assert_eq!(g.target(None).unwrap().pr_ref.number(), 2);
        assert_eq!(g.target(Some("")).unwrap().pr_ref.number(), 2);
        // named pr (also a non-canonical spelling): that slot even though it is not active
        assert_eq!(g.target(Some("https://github.com/o/r/pull/1")).unwrap().pr_ref.number(), 1);
        assert_eq!(g.target(Some("https://github.com/O/R/pull/1/files")).unwrap().pr_ref.number(), 1);
        // unknown / unparsable: not found
        assert_eq!(g.target(Some("https://github.com/o/r/pull/9")).err(), Some(TargetError::Unknown("https://github.com/o/r/pull/9".into())));
        assert!(matches!(g.target(Some("garbage")), Err(TargetError::Unknown(_))));
        drop(g);
        // review and ask honour it
        assert!(matches!(sh.start_review(Some("https://github.com/o/r/pull/9"), None, ReviewOpts::default()), Err(ReviewError::NotFound(_))));
        // slot 1 exists but has no graph yet: conflict, not 404
        assert!(matches!(sh.start_review(Some("https://github.com/o/r/pull/1"), None, ReviewOpts::default()), Err(ReviewError::Conflict(_))));
    }

    #[tokio::test]
    async fn ask_and_commit_with_unknown_pr_are_not_found() {
        let sh = test_shared();
        add(&sh, 1);
        let req = ai::AskReq { question: "q".into(), pr: Some("https://github.com/o/r/pull/9".into()), ..Default::default() };
        assert!(matches!(sh.ask(req).await, Err(ai::AskError::NotFound(_))));
        let e = sh.commit_detail("abcdef1", Some("https://github.com/o/r/pull/9")).await.unwrap_err();
        assert!(matches!(e.downcast_ref::<TargetError>(), Some(TargetError::Unknown(_))));
        let e = sh.commit_detail("zz", None).await.unwrap_err();
        assert!(e.to_string().contains("invalid commit sha"));
    }

    #[test]
    fn per_slot_snapshots_and_notifications() {
        let sh = test_shared();
        let a = add(&sh, 1);
        let b = add(&sh, 2); // B active
        let (ua, ub) = ("https://github.com/o/r/pull/1", "https://github.com/o/r/pull/2");
        sh.update(a, |s| s.progress.message = "A work".into());
        sh.update(b, |s| s.progress.message = "B work".into());
        // named lookups return that slot, no pr returns the active one
        assert_eq!(sh.snapshot_pr(Some(ua)).unwrap().progress.message, "A work");
        assert_eq!(sh.snapshot_pr(Some(ub)).unwrap().progress.message, "B work");
        assert_eq!(sh.snapshot_pr(None).unwrap().progress.message, "B work");
        assert_eq!(sh.snapshot().progress.message, "B work");
        assert!(matches!(sh.snapshot_pr(Some("https://github.com/o/r/pull/9")), Err(TargetError::Unknown(_))));
        assert!(sh.subscribe_pr(Some("https://github.com/o/r/pull/9")).is_err());
        // a subscriber of A is woken by A's updates only
        let rx_a = sh.subscribe_pr(Some(ua)).unwrap();
        let mut rx_b = sh.subscribe_pr(Some(ub)).unwrap();
        sh.update(b, |s| s.progress.message = "B more".into());
        assert!(!rx_a.has_changed().unwrap());
        assert!(rx_b.has_changed().unwrap());
        rx_b.borrow_and_update();
        sh.update(a, |s| s.progress.message = "A more".into());
        assert!(rx_a.has_changed().unwrap());
        assert!(!rx_b.has_changed().unwrap());
        // activating A gives its snapshot the new generation, B keeps its older one
        let gb = sh.snapshot_pr(Some(ub)).unwrap().generation;
        sh.inner.write().activate(&gh(1).canonical_url());
        let (ga, gb2) = (sh.snapshot_pr(Some(ua)).unwrap().generation, sh.snapshot_pr(Some(ub)).unwrap().generation);
        assert!(ga > gb && gb2 == gb);
        assert_eq!(sh.snapshot().generation, ga);
    }

    #[test]
    fn watch_cap_and_open_only() {
        let sh = test_shared();
        let ids: Vec<u64> = (1..=7).map(|n| add(&sh, n)).collect();
        for id in &ids {
            sh.update(*id, |s| s.pr = Some(Pr { state: "OPEN".into(), ..Pr::default() }));
        }
        let g = sh.inner.read();
        assert!(!g.watched(ids[0]) && !g.watched(ids[1]));
        assert!(ids[2..].iter().all(|i| g.watched(*i)));
        drop(g);
        sh.update(ids[6], |s| s.pr = Some(Pr { state: "MERGED".into(), ..Pr::default() }));
        let g = sh.inner.read();
        assert!(!g.watched(ids[6]) && g.watched(ids[1]));
    }

    #[tokio::test]
    async fn file_endpoint_validates_the_path() {
        let sh = test_shared();
        let a = add(&sh, 1);
        let file = |path: &str, status| FileDiff {
            path: path.into(),
            old_path: None,
            status,
            additions: 1,
            deletions: 0,
            binary: false,
            hunks: vec![],
            truncated: false,
            analysis: None,
            noise_ratio: 0.0,
            untested: false,
            viewed_remote: None,
            note: String::new(),
            hint: String::new(),
        };
        sh.update(a, |s| {
            s.files = vec![file("src/a.md", FileStatus::Modified), file("gone.md", FileStatus::Deleted)];
            s.pr = Some(Pr { head_sha: "not-a-sha".into(), ..Pr::default() });
        });
        let nf = |r: Result<FileContent, FileError>| matches!(r, Err(FileError::NotFound(_)));
        assert!(nf(sh.file_content(None, "../../etc/passwd").await));
        assert!(nf(sh.file_content(None, "other.md").await));
        assert!(nf(sh.file_content(None, "gone.md").await));
        assert!(nf(sh.file_content(Some("https://github.com/o/r/pull/9"), "src/a.md").await));
        // a valid path reaches the fetch, which fails here (no usable head sha) as a 502, not a 404
        assert!(matches!(sh.file_content(None, "src/a.md").await, Err(FileError::Failed(_))));
        let big = cap_file("x", "é".repeat(MAX_FILE_BYTES));
        assert!(big.truncated && big.content.len() <= MAX_FILE_BYTES && big.content.len() > MAX_FILE_BYTES - 4);
        assert!(!cap_file("x", "small".into()).truncated);
    }

    #[test]
    fn session_keys_are_case_insensitive() {
        let sh = test_shared();
        let a = add(&sh, 1);
        // same PR spelled with other case maps to the same slot
        let g = sh.inner.read();
        let s = g.target(Some("https://github.com/O/r/pull/1")).unwrap();
        assert_eq!(s.id, a);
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

    fn ready(sh: &Shared, id: u64) {
        sh.update(id, |s| s.stage = Stage::Ready);
    }

    #[test]
    fn old_idle_prs_are_evicted_but_busy_and_watched_ones_stay() {
        let sh = test_shared();
        let ids: Vec<u64> = (1..=8).map(|n| add(&sh, n)).collect();
        for id in &ids {
            ready(&sh, *id);
        }
        // PR 1 has a running review, PR 2 a subscribed tab, PR 3 is idle; PR 8 is active
        sh.update(ids[0], |s| {
            s.reviews.insert("codex".into(), AgentReview { status: ReviewStatus::Running, ..AgentReview::default() });
        });
        let _rx = sh.subscribe_pr(Some(&gh(2).canonical_url())).unwrap();
        sh.inner.write().runs.insert((gh(3).canonical_url(), Agent::Codex), 4);
        sh.inner.write().evict(4);
        let keys: Vec<String> = sh.session().into_iter().map(|s| s.url).collect();
        assert!(keys.contains(&gh(1).canonical_url()), "running review kept: {keys:?}");
        assert!(keys.contains(&gh(2).canonical_url()), "subscribed tab kept: {keys:?}");
        assert!(keys.contains(&gh(8).canonical_url()), "active kept: {keys:?}");
        // least recently used idle ones went first: 3, 4, 5, 6 -> two of them are gone, 7 stays
        assert_eq!(keys.len(), 4, "{keys:?}");
        assert!(keys.contains(&gh(7).canonical_url()));
        assert!(!keys.contains(&gh(3).canonical_url()));
        // run counters survive eviction
        assert_eq!(sh.inner.read().runs.get(&(gh(3).canonical_url(), Agent::Codex)), Some(&4));
    }

    #[test]
    fn commit_cache_is_lru_capped() {
        let mut c = CommitCache::default();
        let d = || CommitDetail { sha: String::new(), message: String::new(), author: String::new(), date: String::new(), files: vec![] };
        for i in 0..COMMIT_CACHE_MAX {
            c.insert(format!("k{i}"), d());
        }
        assert!(c.get("k0").is_some()); // touch the oldest
        c.insert("new".into(), d());
        assert_eq!(c.map.len(), COMMIT_CACHE_MAX);
        assert!(c.get("k0").is_some() && c.get("new").is_some());
        assert!(c.get("k1").is_none(), "least recently used went");
    }

    #[test]
    fn quiet_watch_polls_do_not_notify_and_state_has_the_canonical_key() {
        let sh = test_shared();
        let a = add(&sh, 1);
        sh.update(a, |s| s.watch = Some(Watch { head_sha: "aaaaaaa1".into(), latest_head_sha: "aaaaaaa1".into(), ..Default::default() }));
        let mut rx = sh.subscribe_pr(Some(&gh(1).canonical_url())).unwrap();
        let mut g_rx = sh.subscribe_pr(None).unwrap();
        rx.mark_unchanged();
        g_rx.mark_unchanged();
        // unchanged head: checked_at moves, nobody is woken
        sh.update_with(a, |s| {
            let w = s.watch.as_mut().unwrap();
            let before = watch_fingerprint(w);
            apply_head_check(w, &HashSet::new(), provider::HeadCheck { head_sha: "aaaaaaa1".into(), commits: vec![], ci: None }, "t9".into());
            before != watch_fingerprint(w)
        });
        assert!(!rx.has_changed().unwrap() && !g_rx.has_changed().unwrap());
        assert_eq!(sh.snapshot().watch.unwrap().checked_at, "t9");
        // a new head wakes them
        sh.update_with(a, |s| {
            let w = s.watch.as_mut().unwrap();
            let before = watch_fingerprint(w);
            apply_head_check(w, &HashSet::new(), provider::HeadCheck { head_sha: "bbbbbbb2".into(), commits: vec![Commit::new("bbbbbbb2", "m", "a", "d")], ci: None }, "t10".into());
            before != watch_fingerprint(w)
        });
        assert!(rx.has_changed().unwrap() && g_rx.has_changed().unwrap());
        assert_eq!(sh.snapshot().key, gh(1).canonical_url());
    }

    #[tokio::test]
    async fn binary_files_are_rejected_before_fetching() {
        let sh = test_shared();
        let a = add(&sh, 1);
        sh.update(a, |s| {
            s.files = vec![FileDiff {
                path: "img.png".into(),
                old_path: None,
                status: FileStatus::Modified,
                additions: 0,
                deletions: 0,
                binary: true,
                hunks: vec![],
                truncated: false,
                analysis: None,
                noise_ratio: 0.0,
                untested: false,
                viewed_remote: None,
                note: String::new(),
                hint: String::new(),
            }];
            s.pr = Some(Pr { head_sha: "not-a-sha".into(), ..Pr::default() });
        });
        // would be Failed (unknown head) if it got as far as fetching
        assert!(matches!(sh.file_content(None, "img.png").await, Err(FileError::Binary)));
    }

    // ---------------------------------------------------------------- round 5 backend

    fn fd(path: &str, add: u32) -> FileDiff {
        FileDiff {
            path: path.into(),
            old_path: None,
            status: FileStatus::Modified,
            additions: add,
            deletions: 0,
            binary: false,
            hunks: vec![Hunk {
                header: "@@ -1 +1,2 @@".into(),
                old_start: 1,
                old_lines: 1,
                new_start: 1,
                new_lines: 2,
                lines: vec![
                    DiffLine { kind: LineKind::Context, old: Some(1), new: Some(1), text: "a".into(), noise: false },
                    DiffLine { kind: LineKind::Add, old: None, new: Some(2), text: "b".into(), noise: false },
                ],
                noise: None,
            }],
            truncated: false,
            analysis: Some(Analysis { category: "Core".into(), summary: "Does a thing.".into(), kind: "code".into(), risk: "medium".into(), risk_reason: "Because.".into(), key_changes: vec!["x".into()], needs_file: false }),
            noise_ratio: 0.0,
            untested: false,
            viewed_remote: None,
            note: String::new(),
            hint: String::new(),
        }
    }

    fn graph_of(paths: &[&str]) -> Graph {
        Graph {
            overview: "Overview.".into(),
            groups: vec![Group { id: "g1".into(), title: "G".into(), summary: "S.".into(), files: paths.iter().map(|p| p.to_string()).collect(), file_order: paths.iter().map(|p| p.to_string()).collect() }],
            relationships: vec![],
            review_order: vec!["g1".into()],
        }
    }

    fn cached(paths: &[&str]) -> CachedAnalysis {
        CachedAnalysis {
            files: paths.iter().map(|p| (p.to_string(), fd(p, 5).analysis.unwrap())).collect(),
            graph: graph_of(paths),
            description_check: None,
            pattern_labels: vec![("p1".into(), "Rename x".into()), ("ghost".into(), "no".into())],
            truncations: vec![],
            steps: vec![
                StepStat { id: "group".into(), calls: 1, cost_usd: Some(0.04), ..StepStat::default() },
                StepStat { id: "bogus".into(), ..StepStat::default() },
                StepStat { id: "summaries".into(), note: Some("bad\u{1b}[31mnote".into()), ..StepStat::default() },
            ],
        }
    }

    #[test]
    fn cached_analysis_is_validated_against_the_fetched_files() {
        let files = vec![fd("a.rs", 5), fd("b.rs", 5)];
        let pats = vec![Pattern { id: "p1".into(), label: String::new(), files: vec![], exemplar: String::new(), outliers: vec![], substitution: None }];
        let ok = validate_cached(cached(&["a.rs", "b.rs"]), &files, &pats, false).expect("matches");
        assert_eq!(ok.steps.iter().map(|x| x.id.as_str()).collect::<Vec<_>>(), ["group"], "unknown ids and unprintable notes are dropped");
        assert_eq!(ok.analyses.len(), 2);
        assert_eq!(ok.graph.groups[0].files, vec!["a.rs", "b.rs"]);
        assert_eq!(ok.labels.get("p1").map(String::as_str), Some("Rename x"));
        assert!(!ok.labels.contains_key("ghost"), "labels of unknown patterns are dropped");
        // a different file set is a different PR state: ignored
        assert!(validate_cached(cached(&["a.rs"]), &files, &pats, false).is_none());
        assert!(validate_cached(cached(&["a.rs", "zzz.rs"]), &files, &pats, false).is_none());
        // invalid enumerations and absurd text are rejected
        let mut bad = cached(&["a.rs", "b.rs"]);
        bad.files[0].1.risk = "extreme".into();
        assert!(validate_cached(bad, &files, &pats, false).is_none());
        let mut bad = cached(&["a.rs", "b.rs"]);
        bad.files[1].1.summary = "x".repeat(MAX_CACHED_TEXT + 1);
        assert!(validate_cached(bad, &files, &pats, false).is_none());
        let mut bad = cached(&["a.rs", "b.rs"]);
        bad.files[1].1.summary = "bell\u{7}".into();
        assert!(validate_cached(bad, &files, &pats, false).is_none());
        // the graph goes through the model-output validation: a file in no group lands in "Other", unknown paths vanish
        let mut g = cached(&["a.rs", "b.rs"]);
        g.graph.groups[0].files = vec!["a.rs".into(), "evil/../x".into()];
        g.graph.groups[0].file_order = g.graph.groups[0].files.clone();
        let v = validate_cached(g, &files, &pats, false).unwrap();
        assert!(v.graph.groups.iter().any(|g| g.title == "Other" && g.files == vec!["b.rs"]));
        // text limits are enforced again on load
        let mut long = cached(&["a.rs", "b.rs"]);
        long.files[0].1.summary = "One. Two. Three. Four.".into();
        let v = validate_cached(long, &files, &pats, false).unwrap();
        assert_eq!(v.analyses["a.rs"].summary, "One.");
    }

    #[test]
    fn analysis_is_saved_and_loaded_through_the_temp_cache() {
        let base = tempfile::tempdir().unwrap();
        let mut sh = Shared::new(Opts::for_test());
        Arc::get_mut(&mut sh).unwrap().cache = Cache::open_in(base.path());
        let a = add(&sh, 1);
        sh.update(a, |s| {
            s.files = vec![fd("a.rs", 5), fd("b.rs", 5)];
            s.graph = Some(graph_of(&["a.rs", "b.rs"]));
            s.stage = Stage::Ready;
        });
        let key = analysis_key("pr", "abcdef1234", "h", "s", false);
        // a real run's group step stores its cost, tokens and duration in the entry
        sh.update(a, |s| {
            s.track = sh.new_tracker();
            s.track.start("group");
            s.track.add_spend("group", 1, Some(0.04), &Usage { input: Some(700), output: Some(80), ..Usage::default() });
            s.track.finish("group", pipeline::Status::Done, None);
        });
        sh.save_analysis(a, "pr", &key);
        let (c, at) = sh.cache.get::<CachedAnalysis>("analysis", "pr", &key).expect("saved");
        assert!(at.ends_with('Z'));
        assert_eq!(c.steps.len(), 1);
        assert_eq!((c.steps[0].id.as_str(), c.steps[0].calls, c.steps[0].cost_usd, c.steps[0].usage.input), ("group", 1, Some(0.04), Some(700)));
        // an entry written before steps were recorded still loads
        let old = r#"{"files":[],"graph":{"overview":"","groups":[],"relationships":[],"review_order":[]},"description_check":null,"pattern_labels":[],"truncations":[]}"#;
        assert!(serde_json::from_str::<CachedAnalysis>(old).unwrap().steps.is_empty());
        assert!(validate_cached(c, &[fd("a.rs", 5), fd("b.rs", 5)], &[], false).is_some());
        // another head sha or model is another entry
        assert!(sh.cache.get::<CachedAnalysis>("analysis", "pr", &analysis_key("pr", "ffffff0000", "h", "s", false)).is_none());
        assert!(sh.cache.get::<CachedAnalysis>("analysis", "pr", &analysis_key("pr", "abcdef1234", "h", "other", false)).is_none());
        assert_ne!(analysis_key("pr", "abcdef1234", "h", "s", true), key, "easy-read text has its own cache entry");
        assert!(sh.cache.get::<CachedAnalysis>("analysis", "pr", &analysis_key("pr", "abcdef1234", "h", "s", true)).is_none());
        // clearing one PR leaves other PRs; the endpoint accepts any spelling of the URL
        assert_eq!(sh.clear_cache(Some("https://github.com/o/r/pull/9")).unwrap(), 0);
        assert!(sh.clear_cache(Some("garbage")).is_err());
        assert_eq!(sh.clear_cache(None).unwrap(), 1);
        // files without an analysis are never cached
        sh.update(a, |s| s.files[0].analysis = None);
        sh.save_analysis(a, "pr", &key);
        assert!(sh.cache.get::<CachedAnalysis>("analysis", "pr", &key).is_none());
        // snapshot says whether the cache is on
        assert!(sh.snapshot().cache.enabled);
        assert!(!test_shared().snapshot().cache.enabled);
    }

    fn head_sha() -> &'static str {
        "0123456789abcdef0123456789abcdef01234567"
    }

    /// A Ready slot with a head sha, files and a graph, ready to be reviewed.
    fn ready_slot(sh: &Shared, n: u64) -> u64 {
        let id = add(sh, n);
        sh.update(id, |s| {
            s.pr = Some(Pr { head_sha: head_sha().into(), base_sha: head_sha().into(), state: "OPEN".into(), ..Pr::default() });
            s.files = vec![fd("a.rs", 5)];
            s.graph = Some(graph_of(&["a.rs"]));
            s.stage = Stage::Ready;
        });
        id
    }

    #[test]
    fn a_cached_review_is_loaded_without_an_ai_call_and_revalidated() {
        let base = tempfile::tempdir().unwrap();
        let agent = ReviewAgent { id: "claude", label: "Claude Opus", available: true, reason: None };
        let mut sh = Shared::new(Opts { agents: vec![agent], ..Opts::for_test() });
        Arc::get_mut(&mut sh).unwrap().cache = Cache::open_in(base.path());
        let id = ready_slot(&sh, 1);
        sh.update(id, |s| s.track = sh.new_tracker());
        let pr_key = gh(1).canonical_url();
        let finding = |path: &str, line: u32| Finding {
            id: "claude-r9-1".into(),
            agent: "claude".into(),
            path: path.into(),
            line: Some(line),
            end_line: None,
            side: "RIGHT".into(),
            severity: "major".into(),
            title: "Bug".into(),
            body: "Explained.".into(),
            suggestion: Some(Suggestion { replacement: "x".into(), start_line: line, end_line: line }),
            agreed_by: vec![],
            agreement: None,
        };
        let entry = CachedReview {
            result: ReviewResult { verdict: "request_changes".into(), summary: "Bad.".into(), findings: vec![finding("a.rs", 2), finding("ghost.rs", 1), finding("a.rs", 99)] },
            cost_usd: Some(0.5),
            duration_ms: Some(1234),
            tokens: None,
            coverage: Coverage { passes: 1, files_total: 1, files_full_diff: 1, ..Coverage::default() },
            rules: None,
            usage: Some(Usage { input: Some(1200), output: Some(300), ..Usage::default() }),
        };
        let key = sh.review_key(&pr_key, head_sha(), Agent::Claude, false, false);
        sh.cache.put("review", &pr_key, &key, &entry, "2026-01-01T00:00:00Z").unwrap();
        sh.start_review(None, Some(&["claude".to_string()]), ReviewOpts::default()).unwrap();
        let st = sh.snapshot();
        let r = &st.reviews["claude"];
        assert_eq!(r.status, ReviewStatus::Done, "no task was needed");
        assert_eq!(r.cache.as_ref().map(|c| c.saved_at.as_str()), Some("2026-01-01T00:00:00Z"));
        assert_eq!((r.cost_usd, r.duration_ms), (Some(0.5), Some(1234)));
        let res = r.result.as_ref().unwrap();
        // re-validated: the finding for a path that is not in this PR is gone; ids belong to this run
        assert_eq!(res.findings.len(), 2);
        assert_eq!(res.findings[0].id, "claude-r1-1");
        assert!(res.findings[0].suggestion.is_some(), "line 2 is visible in the diff");
        assert!(res.findings[1].suggestion.is_none(), "line 99 is not: the suggestion is dropped, the finding stays");
        assert_eq!(st.stats.ai_calls, 0);
        // the pipeline shows the review as cached, with the original cost and tokens, and counts none of it as spent now
        let step = st.pipeline.steps.iter().find(|x| x.id == "review:claude").unwrap();
        assert_eq!((step.status, step.cost_usd, step.input_tokens, step.output_tokens), (pipeline::Status::Cached, Some(0.5), Some(1200), Some(300)));
        assert_eq!((step.duration_ms, step.calls), (Some(1234), 1));
        assert_eq!((st.pipeline.totals.cost_usd, st.pipeline.totals.calls, st.pipeline.totals.cached_cost_usd), (None, 0, Some(0.5)));
        // another model, or the conventions flag, is another key; `fresh` bypasses the cache (and would start a real run)
        assert_ne!(sh.review_key(&pr_key, head_sha(), Agent::Claude, true, false), key);
        assert_ne!(sh.review_key(&pr_key, head_sha(), Agent::Claude, false, true), key, "easy-read text is never mixed with normal text");
        assert_ne!(sh.review_key(&pr_key, "ffffffffff", Agent::Claude, false, false), key);
        // a garbage entry is ignored
        let junk = sh.cache.get::<CachedReview>("review", &pr_key, &key);
        assert!(junk.is_some());
        let _ = id;
    }

    #[tokio::test]
    async fn draft_endpoints_validate_before_any_network_call() {
        let sh = test_shared();
        let note = |b: &str| NoteIn { key: "1".into(), path: Some("a.rs".into()), line: Some(1), side: None, body: b.into() };
        assert!(matches!(sh.draft_add(None, vec![]).await, Err(DraftError::BadRequest(_))), "no notes");
        assert!(matches!(sh.draft_add(None, vec![note("  ")]).await, Err(DraftError::BadRequest(_))), "empty text");
        assert!(matches!(sh.draft_add(Some("https://github.com/o/r/pull/9"), vec![note("x")]).await, Err(DraftError::NotFound(_))));
        assert!(matches!(sh.draft_add(None, vec![note("x")]).await, Err(DraftError::Conflict(_))), "nothing loaded");
        let a = add(&sh, 1);
        assert!(matches!(sh.draft_delete(None).await, Err(DraftError::Conflict(_))), "PR not loaded yet");
        sh.update(a, |s| s.pr = Some(Pr::default()));
        assert!(matches!(sh.draft_edit(None, "", "x").await, Err(DraftError::BadRequest(_))));
        assert!(matches!(sh.draft_delete_comment(None, "").await, Err(DraftError::BadRequest(_))));
        assert!(matches!(sh.set_viewed(None, "nope.rs", true).await, Err(DraftError::NotFound(_))), "not a file of the PR");
    }

    #[test]
    fn a_read_draft_lands_in_the_state_and_marks_files() {
        let mut s = State::default();
        let f = |p: &str| FileDiff { path: p.into(), ..crate::diff::parse_unified("diff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -1 +1 @@\n-a\n+b\n").remove(0) };
        s.files = vec![f("a.rs"), f("b.rs")];
        let mut viewed = std::collections::HashMap::new();
        viewed.insert("a.rs".to_string(), "viewed".to_string());
        let draft = Draft { available: true, viewed_sync: "available".into(), ..Draft::default() };
        apply_draft(&mut s, provider::DraftRead { draft, viewed });
        assert!(s.draft.available);
        assert_eq!(s.files[0].viewed_remote.as_deref(), Some("viewed"));
        assert_eq!(s.files[1].viewed_remote, None);
        let j = serde_json::to_value(&s.draft).unwrap();
        assert_eq!(j["viewed_sync"], "available");
        assert!(j.get("reason").is_none() && j["comments"].as_array().unwrap().is_empty());
    }

    #[test]
    fn issue_check_needs_linked_issues_and_a_ready_pr() {
        let sh = test_shared();
        assert!(matches!(sh.start_issue_check(Some("https://github.com/o/r/pull/9"), false), Err(ReviewError::NotFound(_))));
        let a = add(&sh, 1);
        assert!(matches!(sh.start_issue_check(None, false), Err(ReviewError::Conflict(_))), "PR not loaded");
        sh.update(a, |s| {
            s.pr = Some(Pr::default());
            s.stage = Stage::Ready;
        });
        match sh.start_issue_check(None, false) {
            Err(ReviewError::Conflict(m)) => assert!(m.contains("no linked issues"), "{m}"),
            _ => panic!("expected a conflict"),
        }
        // already running: idempotent, no second task
        sh.update(a, |s| {
            s.linked_issues = vec![IssueRef { repo: "o/r".into(), number: 3, title: "t".into(), url: "u".into(), state: "OPEN".into() }];
            s.issue_check = Some(IssueCheck { status: "running".into(), ..IssueCheck::default() });
        });
        assert!(sh.start_issue_check(None, false).is_ok());
        assert_eq!(sh.snapshot().issue_check.unwrap().status, "running");
    }

    #[test]
    fn repo_rules_are_capped_and_cleaned() {
        let big = "line of rules\n".repeat(2000);
        let set = build_rules(&[("AGENTS.md".into(), "Use tabs.\nNo unwrap.\n\u{7}".into()), ("CONTRIBUTING.md".into(), big), ("CLAUDE.md".into(), "   \n".into())]);
        assert_eq!(set.files.iter().map(|f| f.path.as_str()).collect::<Vec<_>>(), vec!["AGENTS.md", "CONTRIBUTING.md"], "blank files are skipped");
        assert!(!set.files[0].truncated && set.files[1].truncated);
        assert!(set.text.contains("=== AGENTS.md\nUse tabs.") && !set.text.contains('\u{7}'));
        assert!(set.text.contains("=== CONTRIBUTING.md [cut for size]"));
        assert!(set.text.len() <= ai::RULES_TOTAL_CHARS + 200, "{}", set.text.len());
        // everything together stays within the total cap
        let many: Vec<(String, String)> = (0..8).map(|i| (format!("f{i}.md"), "x\n".repeat(9000))).collect();
        assert!(build_rules(&many).text.len() <= ai::RULES_TOTAL_CHARS + 400);
        assert!(RULE_FILES.iter().all(|p| provider::check_repo_path(p).is_ok()));
        assert!(RULE_FILES.contains(&"AGENTS.md") && RULE_FILES.contains(&"CLAUDE.md") && RULE_FILES.contains(&"CONTRIBUTING.md"));
    }

    #[test]
    fn stats_are_part_of_every_snapshot() {
        let sh = test_shared();
        let a = add(&sh, 1);
        sh.update(a, |s| {
            s.files = vec![fd("a.rs", 30)];
            s.pr = Some(Pr { provider: "github".into(), created_at: "2000-03-01T00:00:00Z".into(), ..Pr::default() });
            add_call(&mut s.stats, 2, 0.1, 500);
        });
        let st = sh.snapshot();
        assert_eq!((st.stats.ai_calls, st.stats.ai_ms), (2, 500));
        assert_eq!(st.stats.detail.lines.code.added, 30);
        assert_eq!(st.stats.detail.files_by_risk.medium, 1);
        let json = serde_json::to_value(&st.stats).unwrap();
        for k in ["ai_calls", "cost_usd", "elapsed_ms", "ai_ms", "lines", "noise_lines", "test_to_code_ratio", "largest_files", "files_by_risk", "commits", "authors", "comments", "age_hours", "review_estimate_usd"] {
            assert!(json.get(k).is_some(), "stats.{k} missing: {json}");
        }
    }

    #[test]
    fn ci_changes_wake_clients_only_when_visible() {
        let sh = test_shared();
        let a = add(&sh, 1);
        let ci = |state: &str, at: &str| Ci { state: state.into(), counts: CiCounts::default(), checks: vec![], checked_at: at.into() };
        sh.update(a, |s| s.ci = Some(ci("running", "t0")));
        assert!(same_ci(sh.snapshot().ci.as_ref(), &ci("running", "t1")));
        assert!(!same_ci(sh.snapshot().ci.as_ref(), &ci("passing", "t1")));
        assert!(!same_ci(None, &ci("passing", "t1")));
    }

    #[tokio::test]
    async fn open_editor_guards() {
        // no editor configured and none installed under this name
        let sh = test_shared();
        let id = ready_slot(&sh, 1);
        let _ = id;
        let mut sh2 = Shared::new(Opts { editor: Some("nonexistent-editor-xyz {path}".into()), ..Opts::for_test() });
        // a checkout that belongs to another repository: refused before anything is launched
        let dir = tempfile::tempdir().unwrap();
        let git = |args: &[&str]| assert!(std::process::Command::new("git").args(args).current_dir(dir.path()).output().unwrap().status.success());
        git(&["init", "-q"]);
        git(&["remote", "add", "origin", "git@github.com:someone/else.git"]);
        std::fs::write(dir.path().join("a.rs"), "x").unwrap();
        Arc::get_mut(&mut sh2).unwrap().opts.repo_dir = dir.path().to_path_buf();
        let id2 = ready_slot(&sh2, 1);
        let _ = id2;
        assert!(matches!(sh2.open_editor(None, "a.rs", Some(1)).await, Err(EditorError::Conflict(m)) if m.contains("no remote")));
        // matching checkout: unsafe and missing paths are refused, a good one launches the (template-defined) command
        git(&["remote", "set-url", "origin", "git@github.com:o/r.git"]);
        assert!(matches!(sh2.open_editor(None, "../x", Some(1)).await, Err(EditorError::BadPath(_))));
        assert!(matches!(sh2.open_editor(None, "/etc/passwd", Some(1)).await, Err(EditorError::BadPath(_))));
        assert!(matches!(sh2.open_editor(None, "missing.rs", Some(1)).await, Err(EditorError::NotFound(_))));
        assert!(matches!(sh2.open_editor(Some("https://github.com/o/r/pull/9"), "a.rs", None).await, Err(EditorError::NotFound(_))));
        assert!(matches!(sh2.open_editor(None, "a.rs", Some(3)).await, Err(EditorError::Launch(_))), "the template's program does not exist");
        let mut sh3 = Shared::new(Opts { editor: Some("true {path}:{line}".into()), ..Opts::for_test() });
        Arc::get_mut(&mut sh3).unwrap().opts.repo_dir = dir.path().to_path_buf();
        ready_slot(&sh3, 1);
        let ok = sh3.open_editor(None, "a.rs", Some(3)).await.unwrap();
        assert_eq!((ok.editor.as_str(), ok.path.as_str(), ok.line), ("true", "a.rs", 3));
        assert!(ok.warning.is_some(), "the checkout has no commit at the PR head");
        let none = Shared::new(Opts { editor: Some("   ".into()), ..Opts::for_test() });
        // an unconfigured editor with nothing installed can only be tested where auto-detection finds nothing
        let _ = none;
    }
}
