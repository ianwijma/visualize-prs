//! The pipeline view (`State.pipeline`): the ordered steps vpr runs for a PR, what each has done so far, what it still
//! has to do and what it cost. A [`Tracker`] lives next to the state (never serialized) and is fed by the orchestration in
//! `app.rs`; [`Tracker::view`] turns it into the capped, serializable [`Pipeline`] on every snapshot.
//!
//! Numbers are only ever what the CLIs reported: a token or cost field is `null` when it is unknown, never a guess.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeSet, HashMap, VecDeque};
use std::time::Instant;

/// Most items of the file-summary step that are sent: every running file up to `CAP_RUNNING`, failed ones up to
/// `CAP_FAILED`, the first `CAP_WAITING` waiting files (in diff order) and the `CAP_DONE` most recently finished ones.
/// The counts in `items.counts` always cover every file.
pub const CAP_RUNNING: usize = 100;
pub const CAP_FAILED: usize = 200;
pub const CAP_WAITING: usize = 50;
pub const CAP_DONE: usize = 100;

// ------------------------------------------------------------------------------------------------ tokens

/// Tokens of one or more model calls. A field is `None` when the CLI did not report it. Claude reports four counters
/// (`input` excludes the cache counters); Codex reports one total, kept in `reported_total`.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Usage {
    pub input: Option<u64>,
    pub output: Option<u64>,
    pub cache_read: Option<u64>,
    pub cache_creation: Option<u64>,
    pub reported_total: Option<u64>,
}

fn plus(a: Option<u64>, b: Option<u64>) -> Option<u64> {
    match (a, b) {
        (Some(x), Some(y)) => Some(x + y),
        (x, y) => x.or(y),
    }
}

impl Usage {
    /// `usage` of a `claude -p --output-format json` result event (all `None` when the event carries none).
    pub fn from_event(ev: &Value) -> Usage {
        let u = &ev["usage"];
        if !u.is_object() {
            return Usage::default();
        }
        Usage {
            input: u["input_tokens"].as_u64(),
            output: u["output_tokens"].as_u64(),
            cache_read: u["cache_read_input_tokens"].as_u64(),
            cache_creation: u["cache_creation_input_tokens"].as_u64(),
            reported_total: None,
        }
    }

    /// Only a single total is known (Codex).
    pub fn total_only(total: Option<u64>) -> Usage {
        Usage { reported_total: total, ..Usage::default() }
    }

    pub fn add(&mut self, o: &Usage) {
        self.input = plus(self.input, o.input);
        self.output = plus(self.output, o.output);
        self.cache_read = plus(self.cache_read, o.cache_read);
        self.cache_creation = plus(self.cache_creation, o.cache_creation);
        self.reported_total = plus(self.reported_total, o.reported_total);
    }

    /// Every known counter summed; `None` when nothing is known.
    pub fn total(&self) -> Option<u64> {
        [self.input, self.output, self.cache_read, self.cache_creation, self.reported_total].into_iter().fold(None, plus)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Spend {
    calls: u32,
    usage: Usage,
    cost: Option<f64>,
}

impl Spend {
    fn add(&mut self, calls: u32, cost: Option<f64>, usage: &Usage) {
        self.calls += calls;
        self.usage.add(usage);
        self.cost = match (self.cost, cost) {
            (Some(a), Some(b)) => Some(a + b),
            (a, b) => a.or(b),
        };
    }
}

// ------------------------------------------------------------------------------------------------ contract types

#[derive(Serialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    /// Will run as part of the analysis, has not started.
    Pending,
    Running,
    Done,
    Failed,
    /// vpr decided this step has nothing to do (no description, tiny PR, reviewer not installed, ...).
    Skipped,
    /// The result was loaded from the temp-folder cache; the numbers are those of the run that produced it.
    Cached,
    /// Optional step the user has not started (a review, the issue check, an ask).
    NotRun,
}

#[derive(Serialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ItemStatus {
    Waiting,
    Running,
    Done,
    Failed,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Item {
    pub path: String,
    pub status: ItemStatus,
    /// Model of the latest call for this file (a file that outgrew the cheap model shows the bigger one).
    pub model: Option<String>,
    /// While running: lets the browser compute the elapsed time.
    pub started_at: Option<String>,
    pub duration_ms: Option<u64>,
    /// Tokens and cost only when the file had a call of its own (a call shared by several small files has none).
    pub tokens: Option<u64>,
    pub cost_usd: Option<f64>,
    pub error: Option<String>,
    pub note: Option<String>,
}

#[derive(Serialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ItemCounts {
    pub total: u32,
    pub waiting: u32,
    pub running: u32,
    pub done: u32,
    pub failed: u32,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct ItemList {
    pub counts: ItemCounts,
    /// Running, then failed, then waiting, then done (newest first), each group capped (see `CAP_*`).
    pub list: Vec<Item>,
    /// `list` does not hold every file.
    pub truncated: bool,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Step {
    pub id: String,
    pub title: String,
    pub models: Vec<String>,
    pub status: Status,
    /// The user starts this step (review, issue check, ask); everything else runs on its own.
    pub optional: bool,
    /// What starts an optional step that has not run.
    pub trigger: Option<String>,
    /// "files" | "passes" | "calls" | "steps": what `done` and `total` count.
    pub unit: String,
    pub started_at: Option<String>,
    /// Set once the step ended (null while running: compute it from `started_at`). For a cached step: the original run.
    pub duration_ms: Option<u64>,
    pub done: u32,
    pub total: u32,
    pub failed: u32,
    /// Model calls (`claude`/`codex` processes). For a cached step: the original run's, when recorded.
    pub calls: u32,
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
    pub cache_read_tokens: Option<u64>,
    pub cache_creation_tokens: Option<u64>,
    pub total_tokens: Option<u64>,
    pub cost_usd: Option<f64>,
    pub note: Option<String>,
    pub error: Option<String>,
    pub items: Option<ItemList>,
}

#[derive(Serialize, Clone, Debug, Default, PartialEq)]
pub struct Totals {
    pub calls: u32,
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
    pub cache_read_tokens: Option<u64>,
    pub cache_creation_tokens: Option<u64>,
    pub total_tokens: Option<u64>,
    pub cost_usd: Option<f64>,
    /// Time during which at least one step was running, summed over steps that ended; `null` while a step runs.
    pub wall_ms: Option<u64>,
    /// First step start (the browser computes the running time from it).
    pub started_at: Option<String>,
    /// What the steps loaded from the cache cost when they first ran (not part of the figures above); null when none or unknown.
    pub cached_cost_usd: Option<f64>,
    pub cached_steps: u32,
}

#[derive(Serialize, Clone, Debug, Default, PartialEq)]
pub struct Pipeline {
    pub steps: Vec<Step>,
    /// Figures of the work done in this session (cached steps excluded).
    pub totals: Totals,
}

/// What a finished step stores in a cache entry so a later cache hit can show the original numbers (GitHub issue #13).
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
pub struct StepStat {
    pub id: String,
    pub total: u32,
    pub calls: u32,
    pub usage: Usage,
    pub cost_usd: Option<f64>,
    pub duration_ms: Option<u64>,
    pub models: Vec<String>,
    pub note: Option<String>,
}

/// Why a file's summary needed more than one plain call (shown as the item's note and counted in the step note).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileTag {
    Chunked(usize),
    WholeFile,
    Compacted,
}

impl FileTag {
    fn label(self) -> String {
        match self {
            FileTag::Chunked(n) => format!("split into {n} parts"),
            FileTag::WholeFile => "whole-file round".into(),
            FileTag::Compacted => "changed lines only".into(),
        }
    }
}

/// What the tracker needs to know about the run to name steps and models.
pub struct Plan<'a> {
    pub haiku: &'a str,
    pub sonnet: &'a str,
    pub opus: &'a str,
    pub codex: Option<&'a str>,
    /// (id, label, available, reason when not)
    pub agents: Vec<(&'a str, &'a str, bool, Option<&'a str>)>,
}

// ------------------------------------------------------------------------------------------------ tracker

#[derive(Clone, Debug)]
struct Rec {
    step: Step,
    t: Option<Instant>,
    start_off: Option<u64>,
    spent: Spend,
    orig: Option<Spend>,
}

#[derive(Clone, Debug)]
struct FileItem {
    path: String,
    status: ItemStatus,
    model: Option<String>,
    started: Option<(Instant, String)>,
    duration_ms: Option<u64>,
    tokens: Option<u64>,
    cost: Option<f64>,
    error: Option<String>,
    note: Option<String>,
    escalated: bool,
}

#[derive(Clone, Debug, Default)]
struct FileTrack {
    base_model: String,
    big_model: String,
    items: HashMap<usize, FileItem>,
    waiting: BTreeSet<usize>,
    running: BTreeSet<usize>,
    failed: Vec<usize>,
    recent_done: VecDeque<usize>,
    done: u32,
    escalated: u32,
    chunked: u32,
    whole: u32,
}

#[derive(Clone, Debug, Default)]
pub struct Tracker {
    epoch: Option<Instant>,
    recs: Vec<Rec>,
    files: FileTrack,
}

fn rec(id: &str, title: &str, models: &[&str], unit: &str, status: Status, optional: bool, trigger: Option<&str>) -> Rec {
    Rec {
        step: Step {
            id: id.into(),
            title: title.into(),
            models: models.iter().map(|m| m.to_string()).collect(),
            status,
            optional,
            trigger: trigger.map(String::from),
            unit: unit.into(),
            started_at: None,
            duration_ms: None,
            done: 0,
            total: 0,
            failed: 0,
            calls: 0,
            input_tokens: None,
            output_tokens: None,
            cache_read_tokens: None,
            cache_creation_tokens: None,
            total_tokens: None,
            cost_usd: None,
            note: None,
            error: None,
            items: None,
        },
        t: None,
        start_off: None,
        spent: Spend::default(),
        orig: None,
    }
}

impl Tracker {
    /// The steps of a PR analysis, the fetch already running.
    pub fn analysis(plan: &Plan) -> Tracker {
        let mut recs = vec![
            rec("fetch", "Fetch the PR", &[], "steps", Status::Pending, false, None),
            rec("triage", "Set aside files that need no AI (lockfiles, generated, binary, empty)", &[], "files", Status::Pending, false, None),
            rec("patterns", "Name repeated changes", &[plan.haiku], "calls", Status::Pending, false, None),
            rec("summaries", "Summarise each file", &[plan.haiku, plan.sonnet], "files", Status::Pending, false, None),
            rec("group", "Group files and find relationships", &[plan.sonnet], "calls", Status::Pending, false, None),
            rec("description", "Check the description against the diff", &[plan.sonnet], "calls", Status::Pending, false, None),
            rec("issues", "Check linked issues", &[plan.sonnet], "calls", Status::NotRun, true, Some("runs when you press \u{201c}Check issues\u{201d} (needs a linked issue)")),
        ];
        for (id, label, available, reason) in &plan.agents {
            let model = if *id == "claude" { Some(plan.opus) } else { plan.codex };
            let models: Vec<&str> = model.into_iter().collect();
            let title = format!("AI review: {label}");
            let sid = format!("review:{id}");
            if *available {
                recs.push(rec(&sid, &title, &models, "passes", Status::NotRun, true, Some("runs when you start a review")));
            } else {
                let mut r = rec(&sid, &title, &models, "passes", Status::Skipped, true, Some("runs when you start a review"));
                r.step.note = Some(reason.map(String::from).unwrap_or_else(|| "not available".into()));
                recs.push(r);
            }
        }
        recs.push(rec("ask", "Explain and ask", &[plan.haiku, plan.sonnet], "calls", Status::NotRun, true, Some("runs when you ask a question about a file, group or the PR")));
        let mut t = Tracker { epoch: Some(Instant::now()), recs, files: FileTrack::default() };
        t.files.base_model = plan.haiku.to_string();
        t.files.big_model = plan.sonnet.to_string();
        t.start("fetch");
        t
    }

    fn get(&mut self, id: &str) -> Option<&mut Rec> {
        self.recs.iter_mut().find(|r| r.step.id == id)
    }

    fn off(&self) -> u64 {
        self.epoch.map(|e| e.elapsed().as_millis() as u64).unwrap_or(0)
    }

    /// Begin (or begin again, for a repeated review) a step.
    pub fn start(&mut self, id: &str) {
        let off = self.off();
        let Some(r) = self.get(id) else { return };
        if r.step.status == Status::Running {
            return;
        }
        r.step.status = Status::Running;
        r.step.started_at = Some(crate::app::now_iso());
        r.step.duration_ms = None;
        r.step.error = None;
        r.step.done = 0;
        r.step.failed = 0;
        r.orig = None;
        r.t = Some(Instant::now());
        r.start_off = Some(off);
    }

    /// End a step with `status` (Done, Failed, Skipped); the duration is the time since `start`, when it was started.
    pub fn finish(&mut self, id: &str, status: Status, note: Option<String>) {
        let Some(r) = self.get(id) else { return };
        if matches!(r.step.status, Status::Running) {
            r.step.duration_ms = r.t.map(|t| t.elapsed().as_millis() as u64);
        }
        r.step.status = status;
        if note.is_some() {
            r.step.note = note;
        }
        if status == Status::Done && r.step.total > 0 {
            r.step.done = r.step.done.max(r.step.total.saturating_sub(r.step.failed));
        }
    }

    pub fn fail(&mut self, id: &str, error: &str) {
        if let Some(r) = self.get(id) {
            r.step.error = Some(error.to_string());
        }
        self.finish(id, Status::Failed, None);
    }

    pub fn progress(&mut self, id: &str, done: u32, total: u32) {
        if let Some(r) = self.get(id) {
            r.step.done = done;
            r.step.total = total;
        }
    }

    pub fn set_total(&mut self, id: &str, total: u32) {
        if let Some(r) = self.get(id) {
            r.step.total = total;
        }
    }

    /// One more unit of a step finished (`ok`) or failed.
    pub fn unit_done(&mut self, id: &str, ok: bool) {
        if let Some(r) = self.get(id) {
            if ok {
                r.step.done += 1;
            } else {
                r.step.failed += 1;
            }
        }
    }

    pub fn set_error(&mut self, id: &str, error: &str) {
        if let Some(r) = self.get(id) {
            r.step.error = Some(error.chars().take(300).collect());
        }
    }

    pub fn set_models(&mut self, id: &str, models: &[&str]) {
        if let Some(r) = self.get(id) {
            r.step.models = models.iter().map(|m| m.to_string()).collect();
        }
    }

    pub fn set_note(&mut self, id: &str, note: Option<String>) {
        if let Some(r) = self.get(id) {
            r.step.note = note;
        }
    }

    /// Add the cost of model calls that really ran (cost `None` = the CLI reports none, e.g. Codex).
    pub fn add_spend(&mut self, id: &str, calls: u32, cost: Option<f64>, usage: &Usage) {
        if let Some(r) = self.get(id) {
            r.spent.add(calls, cost, usage);
        }
    }

    /// The step's result came from the cache; `stat` holds the original run's numbers when the entry recorded them.
    pub fn set_cached(&mut self, id: &str, stat: Option<&StepStat>) {
        let Some(r) = self.get(id) else { return };
        r.step.status = Status::Cached;
        r.step.error = None;
        r.orig = stat.map(|s| Spend { calls: s.calls, usage: s.usage, cost: s.cost_usd });
        r.step.duration_ms = stat.and_then(|s| s.duration_ms);
        r.step.started_at = None;
        r.t = None;
        r.start_off = None;
        let from = if stat.is_some() { "from cache" } else { "from cache (original cost and tokens were not recorded)" };
        r.step.note = Some(match stat.and_then(|s| s.note.as_deref()) {
            Some(n) => format!("{n}; {from}"),
            None => from.to_string(),
        });
        if let Some(s) = stat {
            if s.total > 0 {
                r.step.total = s.total;
                r.step.done = s.total;
            }
            if !s.models.is_empty() {
                r.step.models = s.models.clone();
            }
        }
    }

    /// Finish a unit-counted step once every unit reported (failed when none succeeded).
    pub fn settle_units(&mut self, id: &str) {
        let Some(r) = self.get(id) else { return };
        if r.step.status != Status::Running || r.step.total == 0 || r.step.done + r.step.failed < r.step.total {
            return;
        }
        let status = if r.step.done == 0 { Status::Failed } else { Status::Done };
        self.finish(id, status, None);
    }

    /// A step the user runs repeatedly (ask): one more use, with what it cost.
    pub fn note_use(&mut self, id: &str, calls: u32, cost: Option<f64>, usage: &Usage) {
        let Some(r) = self.get(id) else { return };
        r.spent.add(calls, cost, usage);
        r.step.done += 1;
        r.step.total = r.step.done;
        if matches!(r.step.status, Status::NotRun | Status::Pending) {
            r.step.status = Status::Done;
        }
    }

    /// A step that is still running when the pipeline is over reports nothing any more: show that, never a spinner forever.
    pub fn fail_running(&mut self, why: &str) {
        let ids: Vec<String> = self.recs.iter().filter(|r| r.step.status == Status::Running && !r.step.optional).map(|r| r.step.id.clone()).collect();
        for id in ids {
            self.fail(&id, why);
        }
        self.files.settle(why);
    }

    /// The numbers a cache entry stores for the given steps.
    pub fn stats(&self, ids: &[&str]) -> Vec<StepStat> {
        ids.iter()
            .filter_map(|id| self.recs.iter().find(|r| r.step.id == *id))
            .filter(|r| matches!(r.step.status, Status::Done | Status::Cached))
            .map(|r| {
                let sp = if r.step.status == Status::Cached { r.orig.unwrap_or_default() } else { r.spent };
                StepStat {
                    id: r.step.id.clone(),
                    total: r.step.total,
                    calls: sp.calls,
                    usage: sp.usage,
                    cost_usd: sp.cost,
                    duration_ms: r.step.duration_ms,
                    models: r.step.models.clone(),
                    note: if r.step.id == "summaries" { self.files.note() } else { r.step.note.clone() },
                }
            })
            .collect()
    }

    // ---- per-file items of the summary step

    /// The files that need a model call, in diff order (`index` = position in `State.files`).
    pub fn files_init(&mut self, files: impl Iterator<Item = (usize, String)>) {
        let f = &mut self.files;
        for (i, path) in files {
            f.items.insert(
                i,
                FileItem { path, status: ItemStatus::Waiting, model: None, started: None, duration_ms: None, tokens: None, cost: None, error: None, note: None, escalated: false },
            );
            f.waiting.insert(i);
        }
        let total = f.items.len() as u32;
        self.set_total("summaries", total);
    }

    /// A model call that covers these files has started (it holds a slot): they are running now, on `model`.
    pub fn files_running(&mut self, idxs: &[usize], model: &str) {
        let f = &mut self.files;
        for i in idxs {
            let Some(it) = f.items.get_mut(i) else { continue };
            if matches!(it.status, ItemStatus::Done | ItemStatus::Failed) {
                continue;
            }
            if it.status == ItemStatus::Waiting {
                it.status = ItemStatus::Running;
                it.started = Some((Instant::now(), crate::app::now_iso()));
                f.waiting.remove(i);
                f.running.insert(*i);
            }
            it.model = Some(model.to_string());
            if !it.escalated && model != f.base_model {
                it.escalated = true;
                f.escalated += 1;
            }
        }
    }

    pub fn file_tag(&mut self, idx: usize, tag: FileTag) {
        let f = &mut self.files;
        let Some(it) = f.items.get_mut(&idx) else { return };
        match tag {
            FileTag::Chunked(_) => f.chunked += 1,
            FileTag::WholeFile => f.whole += 1,
            FileTag::Compacted => {}
        }
        let l = tag.label();
        it.note = Some(match it.note.take() {
            Some(n) => format!("{n}; {l}"),
            None => l,
        });
    }

    /// The file has its summary. `tokens`/`cost` only when the call(s) were this file's alone.
    pub fn file_done(&mut self, idx: usize, tokens: Option<u64>, cost: Option<f64>) {
        let f = &mut self.files;
        let Some(it) = f.items.get_mut(&idx) else { return };
        if matches!(it.status, ItemStatus::Done | ItemStatus::Failed) {
            return;
        }
        it.duration_ms = it.started.as_ref().map(|(t, _)| t.elapsed().as_millis() as u64);
        it.started = None;
        it.status = ItemStatus::Done;
        it.tokens = tokens;
        it.cost = cost;
        f.waiting.remove(&idx);
        f.running.remove(&idx);
        f.done += 1;
        f.recent_done.push_back(idx);
        while f.recent_done.len() > CAP_DONE {
            f.recent_done.pop_front();
        }
        self.sync_summaries();
    }

    pub fn file_failed(&mut self, idx: usize, error: &str, tokens: Option<u64>, cost: Option<f64>) {
        let f = &mut self.files;
        let Some(it) = f.items.get_mut(&idx) else { return };
        if matches!(it.status, ItemStatus::Done | ItemStatus::Failed) {
            return;
        }
        it.duration_ms = it.started.as_ref().map(|(t, _)| t.elapsed().as_millis() as u64);
        it.started = None;
        it.status = ItemStatus::Failed;
        it.error = Some(error.chars().take(300).collect());
        it.tokens = tokens;
        it.cost = cost;
        f.waiting.remove(&idx);
        f.running.remove(&idx);
        f.failed.push(idx);
        self.sync_summaries();
    }

    fn sync_summaries(&mut self) {
        let (done, failed) = (self.files.done, self.files.failed.len() as u32);
        if let Some(r) = self.get("summaries") {
            r.step.done = done;
            r.step.failed = failed;
        }
    }

    // ---- the serializable view

    pub fn view(&self) -> Pipeline {
        if self.recs.is_empty() {
            return Pipeline::default();
        }
        let steps: Vec<Step> = self.recs.iter().map(|r| self.step_view(r)).collect();
        let mut sp = Spend::default();
        let (mut cached_cost, mut cached_steps, mut cached_known) = (0.0f64, 0u32, false);
        let mut running = false;
        let mut iv: Vec<(u64, u64)> = Vec::new();
        for r in &self.recs {
            sp.add(r.spent.calls, r.spent.cost, &r.spent.usage);
            if r.step.status == Status::Cached {
                cached_steps += 1;
                if let Some(c) = r.orig.and_then(|o| o.cost) {
                    cached_cost += c;
                    cached_known = true;
                }
            }
            if r.step.status == Status::Running {
                running = true;
            }
            if let (Some(s), Some(d)) = (r.start_off, r.step.duration_ms) {
                iv.push((s, s + d));
            }
        }
        iv.sort_unstable();
        let mut wall = 0u64;
        let mut cur: Option<(u64, u64)> = None;
        for (s, e) in iv {
            cur = match cur {
                Some((cs, ce)) if s <= ce => Some((cs, ce.max(e))),
                Some((cs, ce)) => {
                    wall += ce - cs;
                    Some((s, e))
                }
                None => Some((s, e)),
            };
        }
        if let Some((cs, ce)) = cur {
            wall += ce - cs;
        }
        let started_at = self.recs.iter().filter_map(|r| r.step.started_at.clone()).min();
        let totals = Totals {
            calls: sp.calls,
            input_tokens: sp.usage.input,
            output_tokens: sp.usage.output,
            cache_read_tokens: sp.usage.cache_read,
            cache_creation_tokens: sp.usage.cache_creation,
            total_tokens: sp.usage.total(),
            cost_usd: sp.cost,
            wall_ms: (!running && started_at.is_some()).then_some(wall),
            started_at,
            cached_cost_usd: cached_known.then_some(cached_cost),
            cached_steps,
        };
        Pipeline { steps, totals }
    }

    fn step_view(&self, r: &Rec) -> Step {
        let mut s = r.step.clone();
        let sp = if s.status == Status::Cached { r.orig.unwrap_or_default() } else { r.spent };
        s.calls = sp.calls;
        s.input_tokens = sp.usage.input;
        s.output_tokens = sp.usage.output;
        s.cache_read_tokens = sp.usage.cache_read;
        s.cache_creation_tokens = sp.usage.cache_creation;
        s.total_tokens = sp.usage.total();
        s.cost_usd = sp.cost;
        if s.status == Status::Running {
            s.duration_ms = None;
        }
        if s.id == "summaries" && !self.files.items.is_empty() {
            if let Some(n) = self.files.note() {
                s.note = Some(match s.note.take() {
                    Some(old) if s.status == Status::Cached => format!("{n}; {old}"),
                    Some(old) => format!("{old}; {n}"),
                    None => n,
                });
            }
            s.items = Some(self.files.view());
        }
        s
    }
}

impl FileTrack {
    fn note(&self) -> Option<String> {
        let mut parts: Vec<String> = Vec::new();
        let plural = |n: u32, w: &str| if n == 1 { format!("{n} {w}") } else { format!("{n} {w}s") };
        if self.escalated > 0 {
            parts.push(format!("{} escalated to {}", plural(self.escalated, "file"), self.big_model));
        }
        if self.chunked > 0 {
            parts.push(format!("{} split into parts", plural(self.chunked, "file")));
        }
        if self.whole > 0 {
            parts.push(format!("{} re-read in full (extra-context round)", plural(self.whole, "file")));
        }
        (!parts.is_empty()).then(|| parts.join("; "))
    }

    /// Files nobody reported on any more (the pipeline ended): failed, so no spinner stays.
    fn settle(&mut self, why: &str) {
        let open: Vec<usize> = self.waiting.iter().chain(self.running.iter()).copied().collect();
        for i in open {
            if let Some(it) = self.items.get_mut(&i) {
                it.status = ItemStatus::Failed;
                it.started = None;
                it.error = Some(why.chars().take(300).collect());
            }
            self.waiting.remove(&i);
            self.running.remove(&i);
            self.failed.push(i);
        }
    }

    fn item(&self, i: usize) -> Item {
        let it = &self.items[&i];
        Item {
            path: it.path.clone(),
            status: it.status,
            model: it.model.clone(),
            started_at: it.started.as_ref().map(|(_, s)| s.clone()),
            duration_ms: it.duration_ms,
            tokens: it.tokens,
            cost_usd: it.cost,
            error: it.error.clone(),
            note: it.note.clone(),
        }
    }

    fn view(&self) -> ItemList {
        let counts = ItemCounts {
            total: self.items.len() as u32,
            waiting: self.waiting.len() as u32,
            running: self.running.len() as u32,
            done: self.done,
            failed: self.failed.len() as u32,
        };
        let mut list: Vec<Item> = Vec::new();
        list.extend(self.running.iter().take(CAP_RUNNING).map(|&i| self.item(i)));
        list.extend(self.failed.iter().take(CAP_FAILED).map(|&i| self.item(i)));
        list.extend(self.waiting.iter().take(CAP_WAITING).map(|&i| self.item(i)));
        list.extend(self.recent_done.iter().rev().map(|&i| self.item(i)));
        let truncated = list.len() < counts.total as usize;
        ItemList { counts, list, truncated }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn plan() -> Plan<'static> {
        Plan {
            haiku: "haiku",
            sonnet: "sonnet",
            opus: "opus",
            codex: None,
            agents: vec![("claude", "Claude Opus", true, None), ("codex", "Codex", false, Some("codex CLI not found"))],
        }
    }

    fn step<'a>(p: &'a Pipeline, id: &str) -> &'a Step {
        p.steps.iter().find(|s| s.id == id).unwrap()
    }

    #[test]
    fn the_initial_pipeline_lists_every_step_in_order_with_optional_ones_not_run() {
        let p = Tracker::analysis(&plan()).view();
        let ids: Vec<&str> = p.steps.iter().map(|s| s.id.as_str()).collect();
        assert_eq!(ids, ["fetch", "triage", "patterns", "summaries", "group", "description", "issues", "review:claude", "review:codex", "ask"]);
        assert_eq!(step(&p, "fetch").status, Status::Running);
        assert!(step(&p, "fetch").started_at.is_some());
        assert_eq!(step(&p, "summaries").status, Status::Pending);
        for id in ["issues", "review:claude", "ask"] {
            let s = step(&p, id);
            assert_eq!((s.status, s.optional), (Status::NotRun, true));
            assert!(s.trigger.is_some(), "{id} says what starts it");
        }
        let x = step(&p, "review:codex");
        assert_eq!(x.status, Status::Skipped);
        assert_eq!(x.note.as_deref(), Some("codex CLI not found"));
        assert_eq!(step(&p, "review:claude").models, ["opus"]);
        // no figure is invented before anything ran
        assert_eq!(p.totals.cost_usd, None);
        assert_eq!(p.totals.total_tokens, None);
        assert_eq!(p.totals.calls, 0);
        assert_eq!(Tracker::default().view(), Pipeline::default());
    }

    #[test]
    fn usage_comes_from_the_cli_event_and_unknown_stays_unknown() {
        let ev = json!({"usage": {"input_tokens": 10, "output_tokens": 5, "cache_read_input_tokens": 100, "cache_creation_input_tokens": 7}});
        let u = Usage::from_event(&ev);
        assert_eq!((u.input, u.output, u.cache_read, u.cache_creation), (Some(10), Some(5), Some(100), Some(7)));
        assert_eq!(u.total(), Some(122));
        assert_eq!(Usage::from_event(&json!({"result": "x"})), Usage::default());
        assert_eq!(Usage::default().total(), None);
        let mut a = Usage { input: Some(1), ..Usage::default() };
        a.add(&Usage { input: Some(2), output: Some(3), ..Usage::default() });
        assert_eq!((a.input, a.output, a.cache_read), (Some(3), Some(3), None));
        assert_eq!(Usage::total_only(Some(900)).total(), Some(900));
    }

    #[test]
    fn totals_sum_real_spend_and_leave_unknown_fields_null() {
        let mut t = Tracker::analysis(&plan());
        t.start("summaries");
        t.add_spend("summaries", 2, Some(0.01), &Usage { input: Some(100), output: Some(20), cache_read: Some(50), ..Usage::default() });
        t.add_spend("summaries", 1, Some(0.02), &Usage { input: Some(10), output: Some(2), ..Usage::default() });
        t.start("review:codex");
        t.add_spend("review:codex", 1, None, &Usage::total_only(Some(5000)));
        let p = t.view();
        let s = step(&p, "summaries");
        assert_eq!((s.calls, s.input_tokens, s.output_tokens, s.cache_read_tokens, s.cache_creation_tokens), (3, Some(110), Some(22), Some(50), None));
        assert!((s.cost_usd.unwrap() - 0.03).abs() < 1e-9);
        let c = step(&p, "review:codex");
        assert_eq!((c.cost_usd, c.input_tokens, c.total_tokens, c.calls), (None, None, Some(5000), 1));
        assert_eq!(p.totals.calls, 4);
        assert_eq!(p.totals.input_tokens, Some(110));
        assert_eq!(p.totals.total_tokens, Some(110 + 22 + 50 + 5000));
        assert!((p.totals.cost_usd.unwrap() - 0.03).abs() < 1e-9, "Codex adds no cost");
        assert_eq!(p.totals.wall_ms, None, "steps are still running");
    }

    #[test]
    fn finishing_steps_sets_duration_and_wall_time_merges_overlaps() {
        let mut t = Tracker::analysis(&plan());
        t.finish("fetch", Status::Done, Some("GitHub".into()));
        let p = t.view();
        let f = step(&p, "fetch");
        assert_eq!((f.status, f.note.as_deref()), (Status::Done, Some("GitHub")));
        assert!(f.duration_ms.is_some() && f.started_at.is_some());
        assert!(p.totals.wall_ms.is_some());
        // two overlapping steps count once
        let mut t = Tracker::analysis(&plan());
        t.finish("fetch", Status::Done, None);
        for r in t.recs.iter_mut() {
            r.start_off = None;
            r.step.duration_ms = None;
        }
        t.recs[0].start_off = Some(0);
        t.recs[0].step.duration_ms = Some(100);
        t.recs[3].start_off = Some(50);
        t.recs[3].step.duration_ms = Some(100);
        t.recs[4].start_off = Some(300);
        t.recs[4].step.duration_ms = Some(10);
        assert_eq!(t.view().totals.wall_ms, Some(160));
    }

    #[test]
    fn cached_steps_show_the_original_numbers_but_stay_out_of_the_totals() {
        let mut t = Tracker::analysis(&plan());
        let stat = StepStat {
            id: "group".into(),
            total: 1,
            calls: 1,
            usage: Usage { input: Some(900), output: Some(100), ..Usage::default() },
            cost_usd: Some(0.05),
            duration_ms: Some(4200),
            models: vec!["sonnet".into()],
            note: None,
        };
        t.set_cached("group", Some(&stat));
        t.set_cached("description", None);
        let p = t.view();
        let g = step(&p, "group");
        assert_eq!((g.status, g.calls, g.input_tokens, g.duration_ms), (Status::Cached, 1, Some(900), Some(4200)));
        assert_eq!(g.cost_usd, Some(0.05));
        assert!(g.note.as_deref().unwrap().contains("from cache"));
        let d = step(&p, "description");
        assert_eq!((d.status, d.cost_usd, d.input_tokens, d.duration_ms), (Status::Cached, None, None, None));
        assert!(d.note.as_deref().unwrap().contains("not recorded"));
        assert_eq!(p.totals.cost_usd, None);
        assert_eq!(p.totals.calls, 0);
        assert_eq!((p.totals.cached_steps, p.totals.cached_cost_usd), (2, Some(0.05)));
        // what a cache entry would store is the original numbers again
        let again = t.stats(&["group", "description"]);
        assert_eq!(again[0].calls, 1);
        assert_eq!(again[1].cost_usd, None);
    }

    #[test]
    fn stats_of_a_real_run_roundtrip_through_json_and_old_entries_still_load() {
        let mut t = Tracker::analysis(&plan());
        t.start("group");
        t.add_spend("group", 1, Some(0.04), &Usage { input: Some(5), output: Some(6), ..Usage::default() });
        t.finish("group", Status::Done, None);
        let s = t.stats(&["group", "patterns"]);
        assert_eq!(s.len(), 1, "a step that did not finish has nothing to store");
        let back: Vec<StepStat> = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert_eq!(back, s);
        let old: StepStat = serde_json::from_str(r#"{"id":"group"}"#).unwrap();
        assert_eq!((old.calls, old.cost_usd), (0, None));
    }

    #[test]
    fn file_items_move_from_waiting_to_running_to_done_or_failed() {
        let mut t = Tracker::analysis(&plan());
        t.start("summaries");
        t.files_init((0..6).map(|i| (i * 2, format!("f{i}.rs"))));
        let p = t.view();
        let l = step(&p, "summaries").items.clone().unwrap();
        assert_eq!((l.counts.total, l.counts.waiting, l.counts.running), (6, 6, 0));
        assert_eq!(step(&p, "summaries").total, 6);

        t.files_running(&[0, 2], "haiku");
        t.files_running(&[4], "sonnet");
        t.file_tag(4, FileTag::Chunked(3));
        t.file_done(0, Some(120), Some(0.001));
        t.file_failed(2, "boom", None, Some(0.002));
        let p = t.view();
        let s = step(&p, "summaries");
        let l = s.items.as_ref().unwrap();
        assert_eq!((l.counts.waiting, l.counts.running, l.counts.done, l.counts.failed), (3, 1, 1, 1));
        assert_eq!((s.done, s.failed, s.total), (1, 1, 6));
        let order: Vec<(&str, ItemStatus)> = l.list.iter().map(|i| (i.path.as_str(), i.status)).collect();
        assert_eq!(order[0], ("f2.rs", ItemStatus::Running));
        assert_eq!(order[1], ("f1.rs", ItemStatus::Failed));
        assert_eq!(order[2], ("f3.rs", ItemStatus::Waiting));
        assert_eq!(order.last().unwrap(), &("f0.rs", ItemStatus::Done));
        assert_eq!(l.list[0].model.as_deref(), Some("sonnet"));
        assert!(l.list[0].started_at.is_some() && l.list[0].duration_ms.is_none());
        assert_eq!(l.list[1].error.as_deref(), Some("boom"));
        let done = l.list.last().unwrap();
        assert_eq!((done.tokens, done.cost_usd), (Some(120), Some(0.001)));
        assert!(s.note.as_deref().unwrap().contains("1 file escalated to sonnet"), "{:?}", s.note);
        assert!(s.note.as_deref().unwrap().contains("1 file split into parts"));
        assert!(!l.truncated);
        // a finished item is final
        t.files_running(&[0], "sonnet");
        t.file_failed(0, "late", None, None);
        assert_eq!(t.view().steps[3].items.as_ref().unwrap().counts.done, 1);
    }

    #[test]
    fn the_item_list_is_capped_but_the_counts_are_complete() {
        let mut t = Tracker::analysis(&plan());
        let n = 5000usize;
        t.files_init((0..n).map(|i| (i, format!("src/f{i}.rs"))));
        let all: Vec<usize> = (0..n).collect();
        t.files_running(&all[..300], "haiku");
        for i in 0..200 {
            t.file_done(i, None, None);
        }
        for i in 200..260 {
            t.file_failed(i, "x", None, None);
        }
        let p = t.view();
        let l = step(&p, "summaries").items.clone().unwrap();
        assert_eq!((l.counts.total, l.counts.done, l.counts.failed, l.counts.running, l.counts.waiting), (5000, 200, 60, 40, 4700));
        assert_eq!(l.list.len(), 40 + 60 + CAP_WAITING + CAP_DONE);
        assert!(l.truncated);
        // the newest finished file comes first among the done ones
        let first_done = l.list.iter().find(|i| i.status == ItemStatus::Done).unwrap();
        assert_eq!(first_done.path, "src/f199.rs");
        // waiting files are the next in diff order
        let first_wait = l.list.iter().find(|i| i.status == ItemStatus::Waiting).unwrap();
        assert_eq!(first_wait.path, "src/f300.rs");
    }

    #[test]
    fn a_pipeline_that_ends_leaves_no_spinner_behind() {
        let mut t = Tracker::analysis(&plan());
        t.finish("fetch", Status::Done, None);
        t.start("summaries");
        t.files_init([(0, "a".to_string()), (1, "b".to_string())].into_iter());
        t.files_running(&[0], "haiku");
        t.start("review:claude");
        t.fail_running("the analysis crashed");
        let p = t.view();
        let s = step(&p, "summaries");
        assert_eq!(s.status, Status::Failed);
        assert_eq!(s.error.as_deref(), Some("the analysis crashed"));
        assert_eq!(s.items.as_ref().unwrap().counts.failed, 2);
        assert_eq!(step(&p, "review:claude").status, Status::Running, "a user-started step is not part of the analysis");
    }

    #[test]
    fn restarting_a_review_resets_progress_but_keeps_what_was_spent() {
        let mut t = Tracker::analysis(&plan());
        t.start("review:claude");
        t.progress("review:claude", 1, 2);
        t.add_spend("review:claude", 2, Some(0.5), &Usage::default());
        t.finish("review:claude", Status::Done, None);
        t.start("review:claude");
        t.add_spend("review:claude", 1, Some(0.25), &Usage::default());
        let p = t.view();
        let s = step(&p, "review:claude");
        assert_eq!((s.status, s.done, s.calls), (Status::Running, 0, 3));
        assert!((s.cost_usd.unwrap() - 0.75).abs() < 1e-9);
        assert_eq!(s.duration_ms, None);
    }
}
