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
    /// Head commit of the PR as reported by the host (not part of the v0.1 contract; additive).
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

#[derive(Serialize, Clone, Debug, PartialEq, Eq, Default)]
pub struct Analysis {
    pub category: String,
    pub summary: String,
    pub kind: String,
    pub risk: String,
    pub risk_reason: String,
    pub key_changes: Vec<String>,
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

#[derive(Serialize, Clone, Debug, Default, PartialEq, Eq)]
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
}

#[derive(Serialize, Clone, Debug, Default)]
pub struct Stats {
    pub ai_calls: u32,
    pub cost_usd: f64,
    pub elapsed_ms: u64,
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

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Claim {
    pub text: String,
    pub status: String,
    pub evidence: Vec<String>,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Unmentioned {
    pub summary: String,
    pub paths: Vec<String>,
}

#[derive(Serialize, Clone, Debug, PartialEq, Default)]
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
    pub watch: Option<Watch>,
    pub description_check: Option<DescriptionCheck>,
    pub since_review: Option<SinceReview>,
    pub patterns: Vec<Pattern>,
    /// Per reviewer agent: expected input size and cost; empty until the PR is ready.
    pub review_estimate: BTreeMap<String, ReviewEstimate>,
    /// How much of the head-file context the reviewers could fetch (null until a review fetched it; additive).
    pub review_context: Option<ReviewContext>,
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
