//! Serde types matching the State JSON contract in docs/SPEC.md.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Serialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
#[serde(rename_all = "lowercase")]
pub enum Stage {
    #[default]
    Idle,
    Fetching,
    Categorizing,
    Relating,
    Ready,
    Error,
}

impl Stage {
    pub fn as_str(&self) -> &'static str {
        match self {
            Stage::Idle => "idle",
            Stage::Fetching => "fetching",
            Stage::Categorizing => "categorizing",
            Stage::Relating => "relating",
            Stage::Ready => "ready",
            Stage::Error => "error",
        }
    }
}

#[derive(Serialize, Clone, Default, Debug)]
pub struct Progress {
    pub done: u32,
    pub total: u32,
    pub message: String,
}

#[derive(Serialize, Clone, Debug)]
pub struct Comment {
    pub author: String,
    pub body: String,
    pub path: Option<String>,
    pub line: Option<u32>,
    pub created_at: String,
}

#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
pub struct Commit {
    pub sha: String,
    pub short_sha: String,
    pub message: String,
    pub author: String,
    pub date: String,
    pub files: Option<Vec<String>>,
}

impl Commit {
    pub fn new(sha: &str, message: &str, author: &str, date: &str) -> Commit {
        Commit {
            sha: sha.to_string(),
            short_sha: sha.chars().take(7).collect(),
            message: message.to_string(),
            author: author.to_string(),
            date: date.to_string(),
            files: None,
        }
    }
}

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct ThreadComment {
    pub author: String,
    pub body: String,
    pub created_at: String,
}

/// An existing review thread (GitHub reviewThreads / Bitbucket inline comment chains).
#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Thread {
    pub path: String,
    /// Line on the current diff side; null when the thread is outdated and its line no longer exists.
    pub line: Option<u32>,
    /// First line of a multi-line thread (null for single-line threads).
    pub start_line: Option<u32>,
    /// "LEFT" (old file) | "RIGHT" (new file)
    pub side: String,
    /// Line at the time the comment was written (additive).
    pub original_line: Option<u32>,
    pub resolved: bool,
    pub outdated: bool,
    pub comments: Vec<ThreadComment>,
}

#[derive(Serialize, Clone, Debug, Default)]
pub struct Pr {
    pub provider: String,
    pub url: String,
    pub number: u64,
    pub title: String,
    pub body: String,
    pub author: String,
    pub state: String,
    pub draft: bool,
    pub base: String,
    pub head: String,
    pub labels: Vec<String>,
    pub reviewers: Vec<String>,
    pub assignees: Vec<String>,
    pub created_at: String,
    pub updated_at: String,
    pub additions: u64,
    pub deletions: u64,
    pub commits: u64,
    pub commits_list: Vec<Commit>,
    pub comments: Vec<Comment>,
    /// Head commit of the PR as reported by the host (not part of the round 1 contract; additive).
    pub head_sha: String,
    /// Base commit the PR targets (GitHub `baseRefOid`, Bitbucket `destination.commit.hash`, resolved to the full sha
    /// when possible); empty if unknown. Lets old-side note links be permalinks (additive).
    pub base_sha: String,
    /// `workspace/repo` (owner/repo on GitHub) holding the head commit: the fork for a fork PR, else the PR's own
    /// repository; empty when unknown. Head-side blob links, file/commit fetches and notes permalinks use it (additive).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub head_repo: String,
    pub threads: Vec<Thread>,
}

#[derive(Serialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "lowercase")]
pub enum LineKind {
    Context,
    Add,
    Del,
}

#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
pub struct DiffLine {
    pub kind: LineKind,
    pub old: Option<u32>,
    pub new: Option<u32>,
    pub text: String,
    /// This individual line is noise (moved / whitespace / rename-substitution); omitted when false.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub noise: bool,
}

#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
pub struct Noise {
    /// "whitespace" | "moved" | "rename"
    pub kind: String,
    pub detail: String,
}

#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
pub struct Hunk {
    pub header: String,
    pub old_start: u32,
    pub old_lines: u32,
    pub new_start: u32,
    pub new_lines: u32,
    pub lines: Vec<DiffLine>,
    pub noise: Option<Noise>,
}

#[derive(Serialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "lowercase")]
pub enum FileStatus {
    Added,
    Modified,
    Deleted,
    Renamed,
}

impl FileStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            FileStatus::Added => "added",
            FileStatus::Modified => "modified",
            FileStatus::Deleted => "deleted",
            FileStatus::Renamed => "renamed",
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, Default)]
#[serde(deny_unknown_fields)]
pub struct Analysis {
    pub category: String,
    pub summary: String,
    pub kind: String,
    pub risk: String,
    pub risk_reason: String,
    pub key_changes: Vec<String>,
    /// The summariser asked for the whole file (one extra round); never serialized.
    #[serde(skip)]
    pub needs_file: bool,
}

#[derive(Serialize, Clone, Debug)]
pub struct FileDiff {
    pub path: String,
    pub old_path: Option<String>,
    pub status: FileStatus,
    pub additions: u32,
    pub deletions: u32,
    pub binary: bool,
    pub hunks: Vec<Hunk>,
    pub truncated: bool,
    pub analysis: Option<Analysis>,
    /// Share (0..1) of changed lines that sit in noisy hunks.
    pub noise_ratio: f64,
    pub untested: bool,
    /// The viewer's "viewed" mark on the host: "viewed" | "unviewed" | "dismissed" (changed since viewed) | null (unknown; additive).
    pub viewed_remote: Option<String>,
    /// Why the hunks are missing (e.g. a file the host left out of its diff); omitted when empty (additive).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub note: String,
    /// Deterministic hint for the AI prompts (moved code share, shared substitution); never serialized.
    #[serde(skip)]
    pub hint: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct Group {
    pub id: String,
    pub title: String,
    pub summary: String,
    pub files: Vec<String>,
    /// Suggested reading order of `files` (definitions, uses, tests, docs); a permutation of `files`.
    #[serde(default)]
    pub file_order: Vec<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct Relationship {
    pub from: String,
    pub to: String,
    pub kind: String,
    pub reason: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
pub struct Graph {
    pub overview: String,
    pub groups: Vec<Group>,
    pub relationships: Vec<Relationship>,
    pub review_order: Vec<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Finding {
    /// Unique per run, `<agent>-r<run>-<n>`: re-running an agent never reuses an id of an earlier run.
    pub id: String,
    pub agent: String,
    pub path: String,
    pub line: Option<u32>,
    pub end_line: Option<u32>,
    /// Always "RIGHT" (new side) for now.
    pub side: String,
    pub severity: String,
    pub title: String,
    pub body: String,
    pub suggestion: Option<Suggestion>,
    /// Other agents that reported an overlapping finding (same path, ranges within 3 lines).
    pub agreed_by: Vec<String>,
    /// `same_issue` (an agreeing finding has a severity within one step) or `same_spot` (same place, severities
    /// differ by 2+ steps); `null` when `agreed_by` is empty.
    #[serde(default)]
    pub agreement: Option<String>,
}

/// Proposed replacement for the new-side lines `start_line..=end_line` (empty string = delete them).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Suggestion {
    pub replacement: String,
    pub start_line: u32,
    pub end_line: u32,
}

/// The reviewer agents vpr can run (local CLIs on the user's own login).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, PartialOrd, Ord)]
pub enum Agent {
    Claude,
    Codex,
}

impl Agent {
    pub const ALL: [Agent; 2] = [Agent::Claude, Agent::Codex];

    pub fn id(self) -> &'static str {
        match self {
            Agent::Claude => "claude",
            Agent::Codex => "codex",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Agent::Claude => "Claude Opus",
            Agent::Codex => "Codex",
        }
    }

    pub fn parse(s: &str) -> Option<Agent> {
        match s.trim().to_ascii_lowercase().as_str() {
            "claude" | "opus" => Some(Agent::Claude),
            "codex" => Some(Agent::Codex),
            _ => None,
        }
    }
}

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct ReviewAgent {
    pub id: &'static str,
    pub label: &'static str,
    pub available: bool,
    pub reason: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct ReviewResult {
    pub verdict: String,
    pub summary: String,
    pub findings: Vec<Finding>,
}

#[derive(Serialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
#[serde(rename_all = "lowercase")]
pub enum ReviewStatus {
    #[default]
    Idle,
    Running,
    Done,
    Error,
}

#[derive(Serialize, Clone, Debug, Default)]
pub struct AgentReview {
    pub status: ReviewStatus,
    pub error: Option<String>,
    /// Model used (`null` for Codex without `--codex-model`: the user's Codex config decides).
    pub model: Option<String>,
    pub duration_ms: Option<u64>,
    /// `null` when the agent does not report a cost (Codex).
    pub cost_usd: Option<f64>,
    /// Tokens used, when the agent reports them (Codex).
    pub tokens: Option<u64>,
    /// Per-PR, per-agent run counter (1 for the first run, 0 while the agent never ran). Part of every finding id.
    pub run: u32,
    pub result: Option<ReviewResult>,
    /// What the reviewer saw: passes, shortened and omitted material (null while idle/running; additive).
    pub coverage: Option<Coverage>,
    /// Set when the result was loaded from the temp-folder cache instead of being computed now (additive).
    pub cache: Option<CacheStamp>,
    /// Project conventions (AGENTS.md, CONTRIBUTING.md, ...) were given to this reviewer (additive).
    pub repo_rules: bool,
    /// Text mode this run was generated in: "normal" | "easy" (dyslexia mode); empty while idle (additive).
    pub mode: String,
}

/// One place where material was shortened, split or left out; never silent.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Truncation {
    /// "summary" (per-file AI summary) | "review"
    pub stage: String,
    /// Reviewer id for `stage == "review"`.
    pub agent: Option<String>,
    pub path: String,
    /// "diff_cut" | "diff_compacted" | "diff_chunked" | "context_windowed" | "context_missing" | "omitted"
    pub kind: String,
    pub reason: String,
}

/// What a reviewer run covered (`reviews[agent].coverage`).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct Coverage {
    /// Number of model calls the review was split into (1 = everything in one prompt).
    pub passes: u32,
    /// "group" when the review was split by group, else null.
    pub split_by: Option<String>,
    /// Characters of the largest prompt that was sent.
    pub max_prompt_chars: u64,
    /// Characters one pass may hold (derived from the model's context window).
    pub pass_budget_chars: u64,
    pub files_total: u32,
    /// Files whose full diff was in a prompt.
    pub files_full_diff: u32,
    /// Files whose full head version was in a prompt.
    pub files_full_context: u32,
    pub truncations: Vec<Truncation>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct CacheStamp {
    pub saved_at: String,
}

#[derive(Serialize, Clone, Debug, Default)]
pub struct Stats {
    pub ai_calls: u32,
    pub cost_usd: f64,
    pub elapsed_ms: u64,
    /// Sum of the model calls' own durations (not wall time; calls run concurrently); additive.
    pub ai_ms: u64,
    /// Deterministic PR numbers, filled in on every snapshot (additive).
    #[serde(flatten)]
    pub detail: crate::stats::PrStats,
}

#[derive(Serialize, Clone, Debug, Default)]
pub struct Watch {
    pub head_sha: String,
    pub latest_head_sha: String,
    pub new_commits: Vec<Commit>,
    pub checked_at: String,
}

#[derive(Serialize, Clone, Debug)]
pub struct CommitDetail {
    pub sha: String,
    pub message: String,
    pub author: String,
    pub date: String,
    pub files: Vec<FileDiff>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Claim {
    pub text: String,
    pub status: String,
    pub evidence: Vec<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Unmentioned {
    pub summary: String,
    pub paths: Vec<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct DescriptionCheck {
    pub claims: Vec<Claim>,
    pub unmentioned: Vec<Unmentioned>,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct SinceReview {
    pub commit: String,
    pub reviewed_at: String,
    pub commits: Vec<String>,
    pub files: Vec<String>,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Pattern {
    pub id: String,
    pub label: String,
    pub files: Vec<String>,
    pub exemplar: String,
    pub outliers: Vec<String>,
    /// Token-level substitution shared by the files, e.g. "context.Background() \u{2192} t.Context()" (additive).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub substitution: Option<String>,
}

/// Rough size and cost of running one reviewer on this PR (`State.review_estimate`, keyed by agent id).
#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct ReviewEstimate {
    /// Characters of the review prompt (PR text, summaries, diffs and the expected file context).
    pub input_chars: u64,
    /// Rough USD at list price (Claude only); `null` when the agent reports no price (Codex).
    pub est_cost_usd: Option<f64>,
    /// Number of model calls the review is expected to need (1 unless the PR is too big for one prompt; additive).
    pub passes: u32,
}

#[derive(Serialize, Clone, Debug, Default)]
pub struct State {
    /// The slot's canonical key (normalized PR URL, `SessionPr.url`): what a client pins and compares on.
    /// `pr.url` comes from the provider and may differ (renamed/transferred repo, redirects). Empty before any PR is opened.
    pub key: String,
    pub stage: Stage,
    pub generation: u64,
    pub progress: Progress,
    pub error: Option<String>,
    pub pr: Option<Pr>,
    pub files: Vec<FileDiff>,
    pub graph: Option<Graph>,
    pub reviews: BTreeMap<String, AgentReview>,
    pub review_agents: Vec<ReviewAgent>,
    pub stats: Stats,
    /// The steps vpr runs for this PR and how far each is (additive; rebuilt from `track` on every snapshot).
    pub pipeline: crate::pipeline::Pipeline,
    /// Bookkeeping behind `pipeline`; never serialized.
    #[serde(skip)]
    pub track: crate::pipeline::Tracker,
    pub watch: Option<Watch>,
    pub description_check: Option<DescriptionCheck>,
    pub since_review: Option<SinceReview>,
    pub patterns: Vec<Pattern>,
    /// Per reviewer agent: expected input size and cost; empty until the PR is ready.
    pub review_estimate: BTreeMap<String, ReviewEstimate>,
    /// How much of the head-file context the reviewers could fetch (null until a review fetched it; additive).
    pub review_context: Option<ReviewContext>,
    /// CI checks of the head commit (null until fetched or when unavailable; additive).
    pub ci: Option<Ci>,
    /// Stacked-PR neighbours (null until looked up; additive).
    pub stack: Option<Stack>,
    /// Issues this PR closes (GitHub `closingIssuesReferences`); empty when none or unknown (additive).
    pub linked_issues: Vec<IssueRef>,
    /// Result of the on-demand issue check (null = never run; additive).
    pub issue_check: Option<IssueCheck>,
    /// Project conventions loaded for the reviewers (null until a review asked for them; additive).
    pub repo_rules: Option<RepoRules>,
    /// Local checkout detection (null when `--repo` is not a git checkout or nothing was checked yet; additive).
    pub local: Option<LocalCheckout>,
    /// The editor `open-editor` would launch (null when none was found; additive).
    pub editor: Option<EditorInfo>,
    /// Temp-folder cache status for this PR (additive).
    pub cache: CacheInfo,
    /// Everything the per-file summaries shortened or split (reviewer truncations live in `reviews[agent].coverage`; additive).
    pub truncations: Vec<Truncation>,
    /// The viewer's private draft review on the host (additive; `available: false` until read or when unsupported).
    pub draft: Draft,
    /// App-level settings from `config.toml` (additive).
    pub config: crate::config::Config,
    /// Text mode the loaded analysis was generated in: "normal" | "easy" (dyslexia mode); empty before an analysis starts (additive).
    pub analysis_mode: String,
    /// A newer vpr that can be installed, or the one just installed (null when none or the check failed; additive).
    pub update: Option<crate::update::UpdateInfo>,
}

/// One comment of the viewer's private draft review (GitHub PENDING review / Bitbucket `pending` comments).
#[derive(Serialize, Clone, Debug, PartialEq, Default)]
pub struct DraftComment {
    pub id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line: Option<u32>,
    /// "LEFT" | "RIGHT" when known.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub side: Option<String>,
    pub body: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

/// The viewer's private draft on the PR. Only the viewer can see it; vpr never publishes it.
#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Draft {
    pub available: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub review_url: Option<String>,
    /// Text already in the draft review's body (GitHub).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
    pub comments: Vec<DraftComment>,
    /// "available" | "unavailable": whether per-file viewed marks can be synced with the host.
    pub viewed_sync: String,
}

impl Default for Draft {
    fn default() -> Self {
        Draft { available: false, reason: None, review_url: None, body: None, comments: Vec::new(), viewed_sync: "unavailable".into() }
    }
}

/// A note the user wants saved into the draft (`POST /api/draft`).
#[derive(Deserialize, Clone, Debug, Default)]
pub struct NoteIn {
    pub key: String,
    pub path: Option<String>,
    pub line: Option<u32>,
    pub side: Option<String>,
    pub body: String,
}

/// Outcome of one note of a draft batch.
#[derive(Serialize, Clone, Debug, PartialEq, Default)]
pub struct NoteResult {
    pub key: String,
    pub ok: bool,
    /// Remote comment id; null when the note went into the review body (GitHub, no file).
    pub id: Option<String>,
    pub url: Option<String>,
    pub error: Option<String>,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct CiCheck {
    pub name: String,
    /// "passing" | "failing" | "running" | "skipped"
    pub state: String,
    pub url: Option<String>,
}

#[derive(Serialize, Clone, Debug, PartialEq, Default)]
pub struct CiCounts {
    pub passing: u32,
    pub failing: u32,
    pub running: u32,
    pub skipped: u32,
    pub total: u32,
}

/// CI result for the head commit.
#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Ci {
    /// "passing" | "failing" | "running" | "none"
    pub state: String,
    pub counts: CiCounts,
    pub checks: Vec<CiCheck>,
    pub checked_at: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct StackPr {
    pub number: u64,
    pub title: String,
    pub url: String,
    /// "OPEN" | "MERGED" | "CLOSED" (as the host reports it, upper-cased)
    pub state: String,
}

#[derive(Serialize, Clone, Debug, PartialEq, Default)]
pub struct Stack {
    /// The PR whose head branch is this PR's base (only when the base is not the default branch).
    pub parent: Option<StackPr>,
    /// Open PRs whose base is this PR's head branch.
    pub children: Vec<StackPr>,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct IssueRef {
    /// `owner/repo` of the issue (may differ from the PR's repository).
    pub repo: String,
    pub number: u64,
    pub title: String,
    pub url: String,
    pub state: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct IssueItem {
    pub requirement: String,
    /// "met" | "partial" | "missing" | "unclear"
    pub status: String,
    pub evidence: Vec<String>,
    pub note: String,
}

#[derive(Serialize, Clone, Debug, PartialEq, Default)]
pub struct IssueCheck {
    /// "running" | "done" | "error"
    pub status: String,
    pub error: Option<String>,
    /// Issues that were compared.
    pub issues: Vec<IssueRef>,
    pub summary: String,
    pub items: Vec<IssueItem>,
    pub model: Option<String>,
    pub cost_usd: Option<f64>,
    pub duration_ms: Option<u64>,
    pub cache: Option<CacheStamp>,
    /// Text mode the check was generated in: "normal" | "easy" (additive).
    pub mode: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct RuleFile {
    pub path: String,
    pub chars: usize,
    pub truncated: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct RepoRules {
    pub files: Vec<RuleFile>,
    /// Why nothing was loaded (e.g. unauthenticated Bitbucket), else null.
    pub skipped: Option<String>,
}

#[derive(Serialize, Clone, Debug, PartialEq, Default)]
pub struct LocalCheckout {
    /// Canonical root of the checkout (null when `--repo` is not inside a git checkout).
    pub path: Option<String>,
    /// A remote of the checkout is this PR's repository (or its fork).
    pub matches: bool,
    pub remote: Option<String>,
    /// The PR's head commit exists in the checkout.
    pub head_present: bool,
    /// `HEAD` of the checkout is the PR's head commit.
    pub head_at_commit: bool,
    pub branch: Option<String>,
    /// Why `matches` is false (or nothing was detected), else null.
    pub reason: Option<String>,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct EditorInfo {
    pub name: String,
    pub available: bool,
}

#[derive(Serialize, Clone, Debug, PartialEq, Default)]
pub struct CacheInfo {
    /// The temp-folder cache is in use (false with `--no-cache` or when no safe directory could be set up).
    pub enabled: bool,
    /// The analysis (summaries, graph, description check) came from the cache; null when computed now.
    pub analysis: Option<CacheStamp>,
}

/// Outcome of fetching head file content for a review.
#[derive(Serialize, Clone, Debug, PartialEq, Default)]
pub struct ReviewContext {
    pub fetched: usize,
    pub failed: usize,
    /// First failure reason (empty when nothing failed).
    pub reason: String,
}

/// A PR as listed in the inbox.
#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct InboxPr {
    pub provider: String,
    pub url: String,
    pub repo: String,
    pub number: u64,
    pub title: String,
    pub author: String,
    pub draft: bool,
    pub updated_at: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub additions: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub deletions: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub changed_files: Option<u64>,
}

#[derive(Serialize, Clone, Debug, Default)]
pub struct Inbox {
    pub authored: Vec<InboxPr>,
    pub review_requested: Vec<InboxPr>,
    pub errors: Vec<String>,
    /// Neutral one-line notes (not errors), e.g. how to enable the Bitbucket inbox (additive).
    pub hints: Vec<String>,
}

/// One PR kept in the in-memory session (`GET /api/session`).
#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct SessionPr {
    pub url: String,
    pub title: String,
    pub number: u64,
    pub repo: String,
    pub provider: String,
    pub stage: Stage,
    pub review_status: ReviewStatus,
    pub files: u64,
    pub additions: u64,
    pub deletions: u64,
    /// Whether this is the PR the page is currently showing.
    pub active: bool,
}
