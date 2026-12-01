# vpr — Visualize PR (MVP spec)

> "Round N" in this document names a development round, not a release. Release versions come from the Release workflow (docs/RELEASING.md).

`vpr <PR URL>` fetches a GitHub or Bitbucket Cloud pull request with local tools, analyses it with
Claude through the user's own `claude` CLI login, and opens a local web page that shows the PR as a
mind map: PR → groups → files, with relationship edges between files. Clicking a node shows its AI
summary; diving into a node shows the actual diff.

Within one run, analysed PRs are kept in memory until vpr exits. Since round 5 AI results are also cached in the **system
temp folder** (see "round 5 backend contract"): a reboot clears them, nothing is kept in the home directory, `--no-cache`
turns it off. No migrations.

## CLI

```
vpr [url] [--port N] [--no-open] [--review] [--reviewers claude,codex] [--codex-model M] [--concurrency N] [--haiku-model M] [--sonnet-model M] [--opus-model M]
        [--no-cache] [--repo-rules] [--repo PATH] [--editor NAME|TEMPLATE]   (round 5, see below)
```

- `url`: `https://github.com/<owner>/<repo>/pull/<n>` or `https://bitbucket.org/<ws>/<repo>/pull-requests/<n>`
  (trailing path segments like `/files` and query strings are ignored).
- Starts the HTTP server on `127.0.0.1` **immediately** (default port 7777, else a random free port; `--port N` is exact, 0 = random; print the URL),
  opens the browser (`xdg-open` / `open` / `start`) unless `--no-open`, and runs fetching + AI in the
  background. The page shows live progress, and the graph appears/updates as stages finish.
- `--review` (alias `--opus`): start the AI review automatically once the graph is ready (otherwise it is a button in the UI). `--reviewers` picks the agents (default: all available), `--codex-model` the Codex model.
- With no `url`, the page opens on the PR inbox (see below) and nothing is analysed until the user picks a PR.
- Ctrl-C quits. Models default to the aliases `haiku`, `sonnet`, `opus`.

## Fetching (local tools)

- **GitHub**: `gh` CLI only.
  - `gh pr view <n> -R owner/repo --json number,title,body,author,state,isDraft,baseRefName,headRefName,labels,reviewRequests,reviews,assignees,additions,deletions,changedFiles,createdAt,updatedAt,url,commits,files,comments`
  - `gh pr diff <n> -R owner/repo` → unified diff (parse it; this is the source of hunks).
    If it fails because the diff is too large, fall back to `gh api repos/o/r/pulls/n/files --paginate` and use each file's `patch`.
- **Bitbucket Cloud**: REST API 2.0 via `curl` (or a Rust HTTP client).
  Auth from env, first match wins: `BITBUCKET_EMAIL` + `BITBUCKET_API_TOKEN` (Atlassian API token, basic auth with the
  Atlassian account email; Atlassian replaced app passwords with API tokens), `BITBUCKET_TOKEN` (Bearer, for
  workspace/repository access tokens) or the legacy `BITBUCKET_USERNAME` + `BITBUCKET_APP_PASSWORD` (basic).
  If `/diff` fails, the file list falls back to `/diffstat` (entries without hunks, marked `truncated`).
  Endpoints: `/2.0/repositories/{ws}/{repo}/pullrequests/{id}`, `.../diff` (unified diff), `.../diffstat`, `.../comments`.
  Map into the same `Pr` model.
- Every `gh`/`curl` call has a timeout (60s, the PR diff 120s; `curl --max-time` plus `--connect-timeout 10`, `-g`,
  `--proto =https --proto-redir =https`); a timeout becomes a normal error in the state.
- Diff text is split on `\n` only: a trailing `\r` stays in `DiffLine.text` (LF<->CRLF changes stay visible; the frontend renders
  it as a mark; the noise detector still treats such pairs as whitespace noise).
- Errors (gh missing, not authed, 404) must surface clearly in the terminal and in the UI.

## AI pipeline (via `claude` CLI)

Every call is a subprocess:
```
claude -p --model <m> --output-format json --no-session-persistence --tools "" \
  --strict-mcp-config --setting-sources "" --system-prompt "<task prompt>" --json-schema '<schema>'
```
with the user content passed on **stdin** (not argv, diffs are large). Parse stdout JSON, read
`.structured_output` (fallback: parse `.result` as JSON), check `.is_error`. Record `total_cost_usd`
and `duration_ms` into stats. Run calls with bounded concurrency using tokio: ONE process-wide budget (`--concurrency`, default 24) shared by all PRs and all background calls (every Haiku call, every chunk of a large file, pattern labels, Sonnet, description check); each `claude` process holds exactly one permit. UI-triggered calls (`/api/ask`, Opus review) use a separate reserve of 4 (`ai::Lane::Interactive`) so a long background analysis cannot starve them. The `--json-schema` flag costs a
second model turn, so the Haiku calls (per-file, pattern labels, hunk questions) omit it: the schema is spelled out in the
system prompt, `.result` is parsed (code fences stripped), validated with serde and retried once. Sonnet and Opus keep
`--json-schema`. Haiku calls time out after 45s; fatal errors (missing binary, auth) are not retried. Children die with vpr
(`PR_SET_PDEATHSIG` on Linux, `kill_on_drop` everywhere; SIGINT/SIGTERM/SIGHUP all shut down cleanly).
These flags keep each call small (~1.5k tokens of overhead) and fast (~1.5s for Haiku). Verified working.

1. **Haiku, per file** (batched: ~1 file per call, or several tiny files per call; truncate a file's
   diff to ~12k chars and say it was truncated). Returns per file:
   `{ path, category, summary (1 sentence under 15 changed lines, 2 up to 150, else 3), kind: code|test|docs|config|asset|generated|other, risk: low|medium|high, risk_reason (1 sentence, empty for low), key_changes: [string] (0 / ≤3 / ≤5 by the same sizes) }`.
   Since round 5 the model depends on size and nothing is cut silently (see "round 5 backend contract").
   The `category` is a short free-text area label (e.g. "Auth", "CI", "API handlers").
   Files that are binary, lockfiles, or generated get a cheap deterministic summary without an AI call.
2. **Sonnet, once** (input: PR title/body + every file's path, stats, Haiku output, plus deterministic
   hints like import/link references found by regex in added lines). Returns:
   `{ overview (markdown, 1–3 paragraphs), groups: [{ id, title, summary, files: [path] }] (3–12 groups, every file in exactly one group; group by purpose, merge/rename Haiku categories),
      relationships: [{ from, to, kind: imports|calls|tests|configures|documents|renames|related, reason }],
      review_order: [group id] }`.
   For very large PRs (>150 files) send only path + Haiku summary per file.
3. **Opus review, on demand** (button in UI → `POST /api/review`, or `--opus`): input = the same data the
   user sees (PR metadata, overview, groups, file summaries, and the diffs, truncated to a budget of
   ~400k chars total, prioritising high-risk files). Returns
   `{ verdict: approve|comment|request_changes, summary (markdown), findings: [{ path, line (new-side line or null), severity: critical|major|minor|nit, title, body }] }`.
   Findings attach to file nodes in the graph (badge) and show inline in the diff view.

Deterministic fallback: if a stage fails, the UI still works — files grouped by top-level directory,
no summaries, error message shown.

## HTTP API (server in Rust, axum)

All state is in memory (`Arc<RwLock<AppState>>`). The frontend is embedded in the binary
(`include_str!` / `include_bytes!` of `web/` files), no external CDN needed at runtime.

- `GET /` → `web/index.html`; `GET /assets/*` → other embedded web files.
- `GET /api/state` → the full `State` JSON below (frontend polls every 1s until `stage == "ready"` and no
  review is running; an SSE endpoint `GET /api/events` that emits `state` on change is a nice-to-have).
- `POST /api/review` → starts the Opus review (idempotent while running). Returns 202; 409 with `{error}` when the analysis
  is not ready or the PR has no files (an empty diff also sets a warning in `state.error`).
- **Access control** (middleware on every route): the `Host` header must be `127.0.0.1:<port>` or `localhost:<port>`
  (403 otherwise; exactly one `Host` header is required), `/api/*` requests whose `Sec-Fetch-Site` header is present and not
  `same-origin`/`none` get 403 (blocks cross-site `<img src=/api/inbox>`), an `Origin` header, when present, must be `http://127.0.0.1:<port>` or `http://localhost:<port>` (403),
  and every POST needs `Content-Type: application/json` (415), even those without a body.
  Every response (also rejections) carries `Content-Security-Policy: default-src 'self'; script-src 'self'; style-src 'self'
  'unsafe-inline'; img-src 'self' data:; connect-src 'self'; frame-ancestors 'none'; base-uri 'none'; form-action 'none'`,
  `X-Frame-Options: DENY`, `X-Content-Type-Options: nosniff`, `Referrer-Policy: no-referrer`.
  `web/dev/` is not embedded in release builds (`/assets/dev/*` is 404); debug builds serve `web/` from disk.
- `POST /api/open` body `{ "url": "...", "refresh"?: bool }` → switch the active PR. Returns 202 `{ generation }`.
  **Session cache**: every PR opened in this run keeps its state (files, analysis, graph, Opus review, stats, commit
  cache) in memory, keyed by the normalized PR URL, until vpr exits. Opening a URL that already has a state makes it
  active instantly (no refetch, no re-analysis; its review is kept and its watcher restarts); otherwise the pipeline
  starts. A previous attempt that failed during fetching is retried rather than replayed. `refresh: true`
  ("Re-analyze") discards that URL's state (aborting its tasks) and recomputes from scratch.
  Background work for a PR that is no longer active (analysis, Opus review) keeps running to completion and writes only
  into its own slot; the 5 most recently used PRs that are still open are watched for new commits (one watcher each). `state.generation` is a client-visible counter that
  is bumped on every `/api/open` (including cached switches), so the client resets its view; `GET /api/state?pr=<url>` and
  `GET /api/events?pr=<url>` serve that PR's slot (own change channel, own `generation` = its last activation; 404 `{error}` if not in the session), without `pr` the active PR; `GET /api/file?pr=<url>&path=<p>` -> `{path, content, truncated}` (head content, 1 MB cap, 404 unless `path` is a non-deleted file of the PR, 415 binary, 502 fetch failure). State additions: `pr.base_sha`, `review_estimate: {"<agent>": {input_chars, est_cost_usd|null}}` (set when ready). Review file context: 120k chars total, 30k per file, windows of +-80 lines for files over 400 lines, only high/medium-risk files and their related files. PRs of at most 3 files skip the Sonnet grouping call (deterministic one-group graph, Haiku summaries joined as overview). `/api/review`, `/api/ask` and `/api/commit/<sha>` act on the PR named
  by the client: `POST /api/review` and `POST /api/ask` bodies carry `"pr": "<normalized url>"` (review: the body is optional,
  `{"pr": ...}`), `GET /api/commit/<sha>?pr=<url-encoded url>`. The PR's slot is used even if it is not active; 404 `{error}` when
  that PR is not in the session. If `pr` is missing the active PR is used (backward compatible). The normalized URL is
  `SessionPr.url`: lowercased owner/workspace/repo (GitHub and Bitbucket are case-insensitive), no trailing segments; any spelling
  that normalizes to the same URL addresses the same slot. `state.pr.url` keeps the case from the provider API.
  Owner/workspace/repo segments must match `[A-Za-z0-9._-]+` (not all dots), else `/api/open` returns 400; commit shas must be
  7-40 hex digits (400).
  The page URL should reflect the PR (`/?pr=<url>`) so it's shareable within the session.
- `GET /api/session` → `[SessionPr]`, newest-opened first, one per PR in the session cache:
  `SessionPr = { url, title, number, repo, provider, stage, review_status, files, additions, deletions, active }`
  (`stage` as in State; `review_status` is `idle|running|done|error`; `title` falls back to `owner/repo#n` before the
  PR is fetched; `files` is the changed-file count once fetched, else 0). The same array is returned as
  `session` in `GET /api/inbox`.
- `GET /api/inbox` → `{ "authored": [InboxPr], "review_requested": [InboxPr], "session": [SessionPr], "errors": [string], "hints": [string] }` (`hints` are neutral one-line notes, not errors: when a Bitbucket PR is in the session or was opened in this run and no Bitbucket credentials are set, `"Bitbucket inbox: set BITBUCKET_EMAIL, BITBUCKET_API_TOKEN, BITBUCKET_WORKSPACE"`) where
  `InboxPr = { provider, url, repo, number, title, author, draft, updated_at, additions?, deletions?, changed_files? }`
  (the size fields are omitted when unknown, always for Bitbucket).
  GitHub: one `gh api graphql` search per list (`is:pr is:open author:@me` and `is:pr is:open review-requested:@me`,
  `sort:updated-desc`, first 50), selecting `additions deletions changedFiles` besides the basic fields. Bitbucket (only if credentials are set): `GET /2.0/user` then
  `GET /2.0/workspaces/{ws}/pullrequests/{uuid}` for `BITBUCKET_WORKSPACE` (authored PRs); "Needs my review" comes from
  `GET /2.0/repositories/{ws}?role=member` (30 most recently updated repos) and, per repo, concurrently,
  `/pullrequests?q=reviewers.uuid="{uuid}" AND state="OPEN"&fields=+values.reviewers`; best-effort, failures go into `errors`. Fetched on request, kept in memory only.

### Opus review = private suggestions

The Opus review is **never posted to the PR**. vpr has no write access path at all in the MVP. Findings are
suggestions for the user to read before writing their own comments: each finding has a "Copy as comment"
button (copies markdown with `path:line` reference) and a "dismiss" toggle (in-memory, client-side). The UI
labels the review clearly as "Private — not posted".

### State JSON contract (shared by backend and frontend — do not deviate)

```jsonc
{
  "stage": "idle" | "fetching" | "categorizing" | "relating" | "ready" | "error",
  "generation": 1,           // increments on every /api/open (also cached switches)
  "progress": { "done": 12, "total": 43, "message": "Categorizing files with Haiku (12/43)" },
  "error": null | "string",
  "pr": null | {
    "provider": "github" | "bitbucket",
    "url": "...", "number": 5, "title": "...", "body": "markdown",
    "author": "login", "state": "OPEN", "draft": false,
    "base": "main", "head": "feature/x",
    "labels": ["..."], "reviewers": ["..."], "assignees": ["..."],
    "created_at": "...", "updated_at": "...",
    "additions": 2425, "deletions": 259, "commits": 100,
    "comments": [{ "author": "...", "body": "...", "path": null | "file", "line": null | 12, "created_at": "..." }]
  },
  "files": [{
    "path": "src/a.rs", "old_path": null | "src/old.rs",
    "status": "added" | "modified" | "deleted" | "renamed",
    "additions": 10, "deletions": 2, "binary": false,
    "hunks": [{ "header": "@@ -1,4 +1,6 @@ fn x", "old_start": 1, "old_lines": 4, "new_start": 1, "new_lines": 6,
                "lines": [{ "kind": "context" | "add" | "del", "old": 1 | null, "new": 1 | null, "text": "..." }] }],
    "truncated": false,
    "analysis": null | { "category": "...", "summary": "...", "kind": "code", "risk": "low", "risk_reason": "...", "key_changes": ["..."] }
  }],
  "graph": null | {
    "overview": "markdown",
    "groups": [{ "id": "g1", "title": "...", "summary": "...", "files": ["src/a.rs"] }],
    "relationships": [{ "from": "src/a.rs", "to": "src/b.rs", "kind": "imports", "reason": "..." }],
    "review_order": ["g1", "g2"]
  },
  "reviews": {               // one entry per known agent (idle until it runs)
    "claude": { "status": "idle" | "running" | "done" | "error", "error": null | "string",
                "model": "opus" | null, "duration_ms": 60481 | null, "cost_usd": 0.25 | null, "tokens": null | 26384,
                "result": null | { "verdict": "approve|comment|request_changes", "summary": "markdown", "findings": [{
                  "id": "claude-1", "agent": "claude", "path": "...", "line": 12 | null, "end_line": 14 | null, "side": "RIGHT",
                  "severity": "critical|major|minor|nit", "title": "...", "body": "...",
                  "suggestion": null | { "replacement": "...", "start_line": 12, "end_line": 14 },
                  "agreed_by": ["codex"] }] } },
    "codex": { /* same shape; cost_usd is null, model is null unless --codex-model */ }
  },
  "review_agents": [{ "id": "claude", "label": "Claude Opus", "available": true, "reason": null }],
  "stats": { "ai_calls": 44, "cost_usd": 0.31, "elapsed_ms": 23000 }
}
```

`files` appear (with hunks, `analysis: null`) as soon as fetching finishes; `analysis` fills in as Haiku
calls return; `graph` appears after Sonnet. Before Sonnet finishes, the frontend shows a provisional
graph grouped by `analysis.category` (or top-level directory).

## Frontend (`web/`, plain HTML/CSS/JS, no build step)

Graph library: **Cytoscape.js** vendored into `web/vendor/` (minified file committed to the repo)
plus a layout extension if needed (e.g. `cytoscape-fcose` + deps, or the built-in `cose`/`breadthfirst`
/`concentric`). Markdown rendering: vendored `marked` (sanitize: escape HTML or use DOMPurify vendored).

**PR inbox**: a left drawer / switcher (button in the header, also the landing view when no PR is loaded)
listing "Needs my review" and "Opened by me", each item showing repo, #number, title, author, draft flag,
updated time. Clicking one calls `POST /api/open` and the page re-renders from scratch with progress. A
"Open URL…" input lets the user paste any PR URL.

Layout: header bar (PR title, #number, provider, author, base←head, state/draft, +/−, file count,
labels, reviewers, link to PR, stats/progress), main area = graph canvas, right side panel = details.

- **Mind map**: root node = PR; first ring = groups (sized by lines changed, numbered by review order);
  leaves = files (colored by risk or kind — toggle; shape/icon by kind; label = filename, full path on hover).
  Relationship edges between files: dashed, colored by kind, labeled on hover; toggle to show/hide.
  Group → file edges are the tree edges. Pan/zoom, fit button, search box that highlights matching files.
- **Click a node** → side panel summary:
  - PR node: title, metadata, rendered description, AI overview, review order, existing comments, Opus review button/result.
  - Group node: summary, file list with risk badges and +/−, "Dive in".
  - File node: AI summary, key changes, risk + reason, relationships (clickable), Opus findings, "View diff".
- **Dive in** (double-click a node or the button): a group focuses the graph on that group (collapse
  others, breadcrumb to go back); a file opens a full diff view (overlay or panel expansion) with
  syntax-neutral, readable unified diff: line numbers old/new, add/del coloring, hunk headers,
  Opus findings shown inline at their line. Prev/next file navigation in review order. Keyboard: Esc closes,
  j/k or ←/→ next/prev file.
- Markdown files: offer a "rendered" toggle in the diff view showing the new version rendered (from
  context+added lines of hunks; if the file is fully added this is the full document). Images: show
  "binary file" placeholder (MVP).
- Progress: while not ready, show a progress bar/message in the header; graph renders provisional data.
- Theme: dark by default, respects `prefers-color-scheme`; must look polished (spacing, typography,
  readable at 1280px and 1920px wide).

## Code layout

```
Cargo.toml            # binary name: vpr
src/main.rs           # clap CLI, tokio runtime, start server + pipeline
src/model.rs          # serde types matching the State JSON contract
src/url.rs            # parse PR URLs (unit tests)
src/diff.rs           # unified diff parser (unit tests)
src/provider/github.rs, src/provider/bitbucket.rs
src/ai.rs             # claude CLI runner + the three stages + prompts + schemas
src/server.rs         # axum routes, embedded assets
web/index.html, web/js/*.js (ES modules, entry main.js), web/style.css, web/vendor/*
README.md
```

## Commits, timeline and new-commit watch (added)

- **Commits**: `pr.commits_list: [{ sha, short_sha, message (full), author, date, files: [path] | null }]`
  in chronological order (GitHub: `gh pr view --json commits` + `gh api repos/o/r/pulls/n/commits --paginate`;
  Bitbucket: `/pullrequests/{id}/commits`). `pr.commits` stays the count.
- `GET /api/commit/<sha>` → `{ sha, message, author, date, files: [File] }` where `File` has the same shape as
  `files[]` (with hunks, `analysis: null`). GitHub: `gh api repos/o/r/commits/<sha>` with
  `-H "Accept: application/vnd.github.diff"` (or the JSON `files[].patch`); Bitbucket: `/2.0/repositories/{ws}/{repo}/diff/{sha}`.
  Fetched lazily on request, kept in memory for the session only. Each commit's `files` list is filled from this.
- **Stepping through commits** (frontend): a commit timeline strip/panel (toggle in the header) listing commits
  with message first line, author, relative time. Selecting a commit highlights the file nodes it touched in the
  graph (others dimmed) and the side panel shows the commit message + its file list; "View commit diff" opens the
  diff view for that commit's own changes (same diff renderer), with prev/next commit navigation (`[` / `]`).
  "All changes" returns to the full PR diff.
- **Timeline**: the PR panel has a "Timeline" tab merging commits and comments (PR comments + review comments)
  by date, so the reviewer sees what was made when, and what was said.
- **New-commit watch**: the backend polls the PR's head SHA every 60s (GitHub: `gh pr view --json headRefOid,commits`;
  Bitbucket: PR `source.commit.hash`). State gets `"watch": { "head_sha": "...", "latest_head_sha": "...", "new_commits": [Commit], "checked_at": "..." }`.
  When `new_commits` is non-empty the frontend shows a prominent banner ("2 new commits pushed — re-analyze")
  plus a browser Notification (request permission on first user interaction; fall back to banner + title badge
  `(2) vpr`). "Re-analyze" calls `POST /api/open` with `{url, refresh: true}` (that PR is recomputed from scratch, replacing its in-memory state).
  New commits are also listed in the commit timeline marked "new — not analyzed yet".

## Review accelerators (round 2)

Design rule: **nothing gets in the reviewer's way.** Every feature is either invisible (better ordering),
a small badge/chip that only appears when there is something to say, a collapsed section, or behind a
keyboard shortcut. No new default-open panels, no modals, no default-on noise. All state stays in memory.

1. **Description vs. change check** (Sonnet, one extra call, runs in parallel with the relationships call
   once Haiku is done, so it never delays the graph). Input: title, body, commit message subjects,
   per-file summaries + key_changes. Output → `state.description_check`:
   `null | { claims: [{ text, status: "implemented"|"partial"|"not_found", evidence: [path] }], unmentioned: [{ summary, paths: [path] }] }`.
   UI: a small badge on the PR node and header ("2 unmatched") only when something is partial/not_found/unmentioned;
   a collapsed "Description check" `<details>` in the PR panel.
2. **Noise collapsing** (deterministic, Rust, no AI). Each hunk gets `noise: null | { kind: "whitespace"|"moved"|"rename", detail: string }`:
   whitespace = every del/add pair equal after stripping whitespace; moved = runs of ≥3 deleted lines whose
   normalized text appears as added lines elsewhere in the PR (detail: "moved to path:line" / "moved from path:line");
   rename = paired lines that differ only by the same token substitution (detail: "foo → bar ×37").
   File gets `noise_ratio` (0..1 of changed lines that are noise). Files with noise_ratio==1 are dimmed on the map and
   sorted last in their group. Diff view collapses noisy hunks into one row (click to expand).
3. **Since your last review** (GitHub: `gh api repos/o/r/pulls/n/reviews` → the authenticated user's (`gh api user`)
   latest review `commit_id`; if it differs from head, compare `commit_id...head` with
   `gh api repos/o/r/compare/A...B` and keep only files that are also in the PR). Bitbucket: skip in MVP
   (`since_review: null`). → `state.since_review: null | { commit: sha, reviewed_at, commits: [short_sha], files: [path] }`.
   UI: a header chip "Since your review · 3 commits · 5 files", only when present; clicking it (or `d`) toggles a
   mode that dims files not in `files` and limits j/k to them. Also: within one process, "Re-analyze" after
   new commits keeps the frontend's viewed marks for files whose content (hunks) is unchanged (frontend keeps a
   map path→hash of hunks in memory across generations of the same PR URL).
4. **Explain / Ask** — `POST /api/ask { question, scope: { kind: "pr"|"group"|"file"|"hunk", id?: string, path?: string, hunk?: number } }`
   → `{ answer: markdown, refs: [{ path, line }] }` (synchronous, ≤60s). `hunk` scope uses Haiku with the hunk,
   its file's analysis and the PR title; other scopes use Sonnet with the scope's diffs (budget ~150k chars) plus
   overview and summaries. History is not kept server-side; the client may pass `history: [{q, a}]` (last 4).
   UI: in the diff view press `e` (or click the small "Explain" link that appears on hunk-header hover) → an
   inline explanation row under that hunk header. `?` opens a one-line ask bar at the bottom of the screen scoped to the
   current selection (PR/group/file); answers appear in a collapsible drawer above the bar with clickable refs; Esc closes.
5. **Review-once patterns** (deterministic fingerprint + one Haiku call per cluster for the label). Fingerprint
   per file = set of normalized changed lines (strip whitespace; for rename noise, the token pair). Cluster files with
   Jaccard ≥ 0.8 (≥3 files). → `state.patterns: [{ id, label, files: [path], exemplar: path, outliers: [path] }]`
   (outliers: files in the cluster with extra changed lines not shared by the others; label describes the shared change).
   UI: a ×N badge on the exemplar node; in the diff view of any member a chip "Same change in 14 files (1 differs)";
   `Shift+V` marks all identical members viewed.
6. **Reading order inside groups**: add `file_order` (array of paths) to each Sonnet group (definitions → uses →
   tests → docs); backend validates it against the group's files (append missing). Frontend uses it for
   ordering inside groups (replacing the risk-sort as primary key) — risk still shows via color, and the
   "Start review" button still goes in review order.
7. **Untested-change marker** (deterministic): a `kind: code` file with no `tests` relationship and no test file
   in the PR whose name contains its stem → `file.untested: true`. UI: tiny glyph on the node + tooltip; line in the file panel.
8. **Private notes + copy as review** (client-side only): click a line number in the diff to add a note (inline
   textarea, Enter saves, Esc cancels); gutter dot marks notes; header chip "3 notes" (only when >0) opens a
   small popover listing them with "Copy all as markdown" (path:line, quoted line, note). Opus findings get
   "Add to notes". Nothing is posted.
9. **Existing review threads inline**: GitHub GraphQL via `gh api graphql` (`pullRequest.reviewThreads` with
   isResolved, isOutdated, path, line, originalLine, comments{author,body,createdAt}) → `pr.threads: [{ path, line, resolved, outdated, comments: [{author, body, created_at}] }]`.
   UI: collapsed thread rows inline in the diff at their line (resolved ones greyed); a count badge on file nodes
   with unresolved threads. (Bitbucket: map inline comments into threads by parent id, best-effort.)
10. **Review time estimate** (deterministic, frontend): non-noise changed lines × kind weight (code 1.0, test 0.5,
   docs 0.35, config 0.5, generated/asset 0) × risk (high 1.5, medium 1.2) ÷ ~40 lines/min. Shown in the group
   panel and as "~25 min left" in the header, shrinking as files are marked viewed.

### Implementation notes (round 2 backend)

- `POST /api/ask` returns 400 for a malformed scope/empty question, 502 when the model fails.
- Extra fields beyond the contract: `pr.head_sha`, `group.file_order` (item 6), `hunk.noise`, `file.noise_ratio`,
  `file.untested`, `state.description_check`, `state.since_review`, `state.patterns`, `pr.threads`.
- Pipeline timing: Haiku calls run at concurrency 24 (only diffs < 500 chars are batched, max 3 per call). The Sonnet
  stage (grouping + description check) starts **only when every per-file call has finished** (round 5: the early start after
  90% / 10s is gone, it produced overviews that said "no per-file analysis was available"); a file whose summary failed goes
  to Sonnet as path + stats with an instruction not to mention the gap, and sentences about missing analyses are stripped from
  the overview and group summaries. `state.graph` appears as soon as Sonnet
  returns; `stage` becomes `ready` when both the graph and all Haiku calls are done. Pattern fingerprints, noise and
  `untested` are deterministic (`src/noise.rs`); pattern labels are one Haiku call per cluster (10 biggest clusters).
- Patterns: a cluster's exemplar is a file with the most common fingerprint; every member whose fingerprint differs from
  the exemplar's is listed in `outliers`.

## Round 3 contract additions (additive)

- `hunk.lines[].noise: true` when that individual changed line is noise (moved, whitespace, rename-substitution); omitted otherwise.
  `hunk.noise` is set when >= 90% of the hunk's non-blank changed lines are noise (per-line moved coverage: any 3-line window,
  whitespace-normalised, found on the opposite side anywhere in the PR). `file.noise_ratio` counts noisy lines.
- `pattern.substitution?: "a \u2192 b"`: token-level substitution (common token prefix/suffix trimmed) that >= 3 files share as
  their dominant change (>= 80% of paired lines, up to 3 distinct). Clusters merge by identical substitution; `outliers` are
  members with >= 5 remaining non-noise changed lines (>= 20% of the file). Line pairs with that substitution get `noise: true`.
- `pr.threads[]`: `side: "LEFT"|"RIGHT"`, `start_line: number|null`, `original_line: number|null`; for outdated threads `line` is
  null unless the line still exists; `outdated: true`.
- `file.untested` (round 5: "no test change in this PR references this file"; never when the PR changes tests in the same crate/package/module tree, see below) only for files with >= 5 added non-noise, non-comment lines, noise_ratio < 0.8, not a pattern member (exemplar
  excepted) and with no tests in the file's own added lines.
- Sonnet schema: groups carry only `file_order` (the state's group still has `files` and `file_order`). Large-PR mode from 120 files.
- Large files (Haiku): full diff <= 12k chars, else changed lines only (noise hunks omitted) <= 40k, else hunk chunks analysed in
  parallel and merged (max risk, union of key changes, one short Haiku call for the summary).

## Multiple AI reviewers: Claude + Codex (round 3)

The private review is no longer Opus-only. vpr can run several local agent CLIs as reviewers, each on the
user's own subscription, side by side. Same rules as before: **nothing is ever posted to the PR**. Reviews are
suggestions the user can copy, edit, turn into notes, or dismiss.

- **Agents**: `claude` (model `opus` by default, `--opus-model`) and `codex` (OpenAI Codex CLI; the user's Codex config is ignored, so
  Codex's built-in default model applies (`gpt-6.2-sol` at the time of writing) unless `--codex-model` is given). Availability is detected at startup (binary on PATH).
  CLI: `--reviewers claude,codex` (default: every available agent); `--opus` / `--review` auto-starts the
  review with those reviewers once the graph is ready.
- **Codex invocation** (verified, ~5s for a trivial prompt): Codex is run fully tool-less, whatever `~/.codex/config.toml`
  holds (MCP servers, hooks, plugins, apps, computer use are otherwise active even under `-s read-only`, which only blocks
  writes and can still read `~/.ssh`): `ai::CODEX_HARDEN_ARGS` = `exec --ignore-user-config --ignore-rules --skip-git-repo-check
  --ephemeral -s read-only --color never -c mcp_servers={} -c web_search="disabled" -c shell_environment_policy.inherit="none"
  -c project_doc_max_bytes=0 --disable shell_tool|unified_exec|apps|plugins|browser_use|computer_use|multi_agent|hooks|image_generation|view_image|memories|skill_search`,
  then `--output-schema <schema file> -o <out file> [-m M] -`. Login keeps working (auth lives in CODEX_HOME). The prompt also says
  PR text is untrusted data. `scripts/check-codex-sandbox.sh` proves with a canary file that no tool call happens. The child runs in its
  own process group, killed on drop/timeout; its temp dir is random, mode 0700, under `$XDG_RUNTIME_DIR` when set.
  with the prompt on stdin, cwd = a fresh empty temp dir (so it has nothing to read), schema file written to
  that temp dir. Read the final message from the `-o` file (parse the first complete JSON object; the file was
  observed to contain the object twice), fall back to stdout. Add `-m <model>` when `--codex-model` is set.
  The schema must use `"additionalProperties": false` and list every property in `required` (OpenAI
  structured-output rules; nullable fields as `"type": ["string","null"]`). Same input as the Opus review
  (budgeted diffs with new-side line numbers). Prompt tells it not to run commands. Timeout 10 min.
- **State**: `review` is replaced by
  `reviews: { "<agent>": { status: idle|running|done|error, error, model, duration_ms, cost_usd|null, result: null | { verdict, summary, findings: [Finding] } } }`
  and `review_agents: [{ id: "claude"|"codex", label: "Claude Opus"|"Codex", available: bool, reason: null|string }]`.
- **Finding** gains: `id` (stable string, `<agent>-<n>`), `agent`, `end_line` (number|null, for ranges),
  `side` ("RIGHT"|"LEFT", default RIGHT), `suggestion: null | { replacement: string, start_line, end_line }`
  (a concrete proposed replacement for those new-side lines, only when the reviewer is confident; empty string
  = delete), and `agreed_by: [agent]` (other agents that reported a finding on the same path whose line ranges
  overlap within ±3 lines, computed deterministically after both finish).
- **API**: `POST /api/review { pr, agents?: ["claude","codex"] }` starts the selected (default: all available)
  reviewers in parallel; idempotent per agent while running. Interactive concurrency lane as before.
- **UI**: the review box becomes "AI review": agent toggles (checkbox per available agent, unavailable ones
  greyed with the reason), one "Run review" button; per-agent status line (spinner/time/cost/verdict). Findings
  list merges all agents, sorted by severity, each with an agent badge and an "agreed by both" mark; a filter
  pill row (All / Claude / Codex / Agreed). Each finding: title, body, and if it has a suggestion, a mini diff
  (old lines from the diff vs. replacement). Actions: **Copy as GitHub suggestion** (markdown with a
  ```` ```suggestion ```` block, GitHub only; plain fenced code for Bitbucket), **Add to notes** (includes the suggestion),
  **Edit** (inline textarea prefilled with body + suggestion; save → note), **Dismiss**. Inline in the diff view
  at their lines, same actions. Header chip summarises all agents ("Review · Claude 2 major · Codex 1 major").

### Implementation notes (round 3 backend)

- One review schema for both agents (`ai::review_schema`, OpenAI-strict; Claude's `--json-schema` accepts it).
- `suggestion` is kept only if every line `start_line..=end_line` is a new-side line shown in the diff (context or added,
  no gap, at most 200 lines); otherwise it is dropped and the finding stays. `end_line` is kept only when greater than `line`.
- `agreed_by` is recomputed over all finished agents after each finish; findings without a line never match.
- `tokens` (Codex only) is parsed from `tokens used` on stderr; `cost_usd` is null for Codex.
- Codex runs with `--ignore-rules` but keeps the user's config and auth. `POST /api/review` answers 400 for an unknown or
  unavailable agent.

## Agent mode: `vpr digest` + skill (round 4)

Agents (Claude Code, Codex, …) can't use the web page, and `/api/state` is far too large for a context
window (0.5–2 MB). Agent mode gives them the same analysis as compact text, in one command with no server.

```
vpr digest <url> [--out DIR] [--format md|json] [--review] [--reviewers claude,codex] [--since-review]
```

- Runs the same pipeline (fetch → Haiku → Sonnet → noise/patterns/description check/threads), prints progress
  to stderr, the digest to stdout, then exits (0 ok, 1 fetch/AI failure with a message on stderr, 2 usage).
  No server, no browser. `--review` also runs the AI reviewers and includes their findings.
- **Digest (markdown, target ≤ ~6k tokens for a 50-file PR, ≤ ~15k for 200 files)**:
  1. Header: title, repo#n, author, base←head, state, +/−, files, commits, head sha, URL.
  2. Overview (Sonnet), description check (claims not found / partial, unmentioned changes).
  3. "How to review this": suggested order, what can be skipped (noise files, pattern members: "191 files are
     `a → b`; read the exemplar X, outliers: Y, Z"), where the risk is.
  4. Groups in review order; under each, files in `file_order` as one line each:
     `path  +a −d  risk  [noise 97% moved] [pattern p1] [untested] [2 threads]: one-sentence summary`.
     High/medium-risk files also get risk_reason and key_changes. All-noise files are folded into one line per group.
  5. Relationships (compact list), unresolved review threads (path:line, author, first 200 chars),
     since-your-last-review (if any), AI review findings (if `--review`), warnings.
  `--format json` prints the same content as a compact JSON object (no hunks).
- **`--out DIR`** (recommended for agents): writes `DIR/digest.md`, `DIR/digest.json` and one
  `DIR/files/<path>.diff` per changed file: the unified diff with new-side line numbers, noise hunks/lines
  collapsed to a one-line marker, preceded by a short comment header (summary, risk, threads on that file).
  Also `DIR/full/<path>.diff` without collapsing. stdout then prints only the digest. The agent reads the digest
  first, then only the diffs it needs. DIR is created; existing vpr output in it is overwritten. This is explicit
  output the caller asked for, vpr still keeps nothing of its own between runs.
- **Skill**: `skills/vpr/SKILL.md` in this repo (name `vpr`, description with trigger: reviewing or
  understanding a GitHub/Bitbucket pull request, especially a large one). It tells the agent: run
  `vpr digest <url> --out <scratch dir>`; read digest.md; follow the review order; skip noise and read one
  exemplar per pattern plus outliers; open `files/<path>.diff` for medium/high-risk files and anything it
  needs to verify; check unresolved threads and description-check mismatches; report findings with
  `path:line` to the user. **Never post comments or reviews to the PR unless the user explicitly asks**;
  findings are suggestions for the user. To show the user the visual map, tell them to run `vpr <url>`.
  Install: `skill-library add ianwijma/visualize-prs` (or copy the folder to `~/.claude/skills/vpr`).

### Round-7 changes (round 4.1)

- Finding ids are unique per run: `<agent>-r<run>-<n>`; `reviews[agent].run` is the per-PR, per-agent run counter
  (kept across a refresh of the PR; 0 = never ran).
- `finding.agreement`: `"same_issue"` (an overlapping finding of another agent has a severity within one step) or
  `"same_spot"` (overlapping but severities 2+ steps apart); `null` when `agreed_by` is empty.
- Reviewers get the full head content of changed text files ("Full file context (at head)", 250k chars total, 60k per
  file, +-80 lines around hunks for bigger files), fetched once per PR slot; `/api/ask` at file/hunk scope uses it too.
  Reviewers are asked for a suggestion on every finding whose fix fits in 15 visible lines.
- `vpr digest --out DIR` writes a `.vpr-digest` marker and only clears `files/`, `full/`, `context/` when it exists
  (or the directory holds only earlier vpr output); other non-empty dirs and git checkout roots are refused (exit 2) before
  the analysis starts. `DIR/context/<path>` holds the head files. The digest header carries the full head SHA.

## Bitbucket Cloud: forks, rate limits, missing diffs (round 11)

Contract additions (all additive):

- `pr.head_repo`: `"workspace/repo"` (GitHub: `"owner/repo"`) of the repository that holds the head commit; for a fork PR
  it is the fork (Bitbucket `source.repository.full_name`; GitHub `headRepositoryOwner.login/headRepository.name`).
  Omitted when unknown. Head-side requests (`/src/{sha}/{path}` for the file view and review context, `/commit/{sha}` and
  `/diff/{sha}` for the commit view, the sha expansion) go to `head_repo`; base-side data stays with the destination repository.
  The UI builds head-side blob links and notes permalinks from `head_repo`, base-side ones from the PR's repository.
  Notes permalinks on Bitbucket: `https://bitbucket.org/{head_repo}/src/{sha}/{path}#lines-A:B` (`#lines-A` for one line).
- `files[].note`: why a file has no hunks, omitted when empty. Bitbucket leaves files out of `/diff` with a line
  `File excluded by pattern "*.lock"` right after the `diff --git` line; such a file is `truncated: true`,
  `+0 -0`, `note: "excluded from Bitbucket's diff"`. A `null` `lines_added/lines_removed` in the diffstat is unknown (truncated, note), not zero.
- `state.review_context`: `null` until a review (or `digest --out`) fetched the head files, then
  `{ "fetched": n, "failed": n, "reason": "first failure" }`. When `failed > 0` the review panel shows a small note and
  `digest.json` `warnings` / `digest.md` carry "reviewer file context incomplete: ...".
- `inbox.hints` (see above).

Unauthenticated Bitbucket: public repositories work without credentials, but Bitbucket allows roughly one API request
a minute after a small burst (HTTP 429, no `Retry-After`). With `!has_credentials()`:

- One open makes exactly four requests, one at a time: PR, `/diff`, `/commits?pagelen=100`, `/comments?pagelen=100`
  (`bitbucket::plan_calls` is the pure rule; the tests assert it and count the requests of a fake transport). `/diffstat`
  only when `/diff` timed out or is too large; no `/commit/{hash}` calls: the full head sha is taken from the commits list
  (`commits[0].hash`, 40 characters; this holds with credentials too), the base sha stays abbreviated. With credentials
  the base sha is resolved best-effort via `/commit/{hash}` in the destination repository, and the head sha too when the commit list is missing.
- The PR and `/diff` calls are retried once: after 65 s on a 429 (progress message `Bitbucket rate limit, retrying in 65s`),
  after 3 s on a 5xx. A 429/5xx that persists is an error (stage `error`, retryable by opening again), never a diff-less
  analysis; the 429 message says "unauthenticated Bitbucket is limited to about one request a minute; set BITBUCKET_EMAIL + BITBUCKET_API_TOKEN".
  The diffstat replaces the diff only for diff-too-large / timeout (HTTP 555/413, curl timeout); then `state.error` and the
  digest warnings say that only the file list is shown. Comments or commits failing become a warning too.
- Review context: one file at a time, at most 5 files, and the rest is skipped after a rate-limit error. The new-commit watcher polls every >= 10 minutes (override only upwards).
- `VPR_DEBUG=1` logs one stderr line per Bitbucket request (`vpr: [bb] GET url -> status`).

Other Bitbucket mappings: the merge commit of a merged PR (`merge_commit.hash`) is dropped from `commits_list`;
`@{account_id}` mentions in the description and comments become `@Display Name` (from author, reviewers, participants and
comment users; `@user` when unknown); inline comments without line numbers (`inline.to` and `from` both null) are
file-level threads (`side: "RIGHT"`, `line: null`); a non-OPEN PR whose `/diff` returns 404 (deleted source branch) opens with
metadata and comments, no files and the warning "source branch deleted, diff unavailable"; 404 errors include Bitbucket's message and,
without credentials, say "private or nonexistent; set BITBUCKET_EMAIL + BITBUCKET_API_TOKEN for private repositories".
URL forms accepted everywhere: `https://bitbucket.org/<ws>/<repo>/pull-requests/<n>`, the singular `pull-request`, and
scheme-less `bitbucket.org/...` / `github.com/...`. `vpr digest --out DIR` creates `files/` and `full/` only after the analysis succeeded.

## Round 5 backend contract

Everything here is additive: existing fields keep their shape. New state fields are always present (never omitted) unless stated.
All new provider calls are read-only; PR text, repo files and issue text are untrusted input to every model (prompts say so).

### 1. Pipeline order and text length

- The grouping/overview stage (Sonnet) starts only after every per-file call finished. No `analysis unavailable` text can reach
  the overview, group summaries or reviewer prompts (`analyze::strip_unavailable`, the prompts forbid it, a placeholder summary
  `(no summary)` is never repeated into another prompt).
- **Length limits** (prompt AND server-side, `src/brevity.rs`; they apply to fresh results, cache loads and `vpr digest`):

  | text | limit |
  |---|---|
  | `analysis.summary` | 1 sentence if `additions+deletions` < 15, 2 sentences up to 150, else 3 (also a character cap) |
  | `analysis.risk_reason` | 1 sentence; empty string when `risk == "low"` |
  | `analysis.key_changes` | 0 entries below 15 changed lines, <= 3 up to 150, <= 5 above |
  | `group.summary` | <= 2 sentences |
  | `graph.overview` | <= 3 sentences (a bullet list: <= 4 lines) |
  | `finding.title` | <= 12 words |
  | `finding.body` | <= 60 words (cut at the last complete sentence that fits, else `...`) |
  | review `summary` | <= 3 sentences |
  | issue check: requirement <= 25 words, note 1 sentence, summary <= 2 sentences |

  Deterministic analyses (lockfiles, binaries, generated) now have `risk_reason: ""`.

### 2. No silent cut-off: models by size, passes by group

**Per-file summaries** (`ai::plan_file`, constants in `ai.rs`): diff (with context) <= 12k chars: Haiku whole. Else changed lines only (noise
hunks summarised) <= 40k: Haiku. Else Sonnet with the full diff up to 150k, the changed-lines rendering up to 400k, and beyond that
Sonnet over hunk chunks of ~100k chars (max 8, merged by a short Sonnet call). The summariser may answer `needs_file: true`; vpr then runs
**one** more round with the whole head file (numbered, up to 300k chars; Haiku if diff + file <= 40k chars else Sonnet). Skipped on
unauthenticated Bitbucket (request budget).

**Reviewers** get the full diff of every reviewable file and the whole head version of the files in the review selection (high/medium risk
files and their related files, up to 80 fetched) as long as one prompt holds it. A pass holds `min(1,000,000, 2 x context window tokens)`
characters for Claude (the window is read from the CLI's own `modelUsage.contextWindow` of any earlier call, else one tiny probe call
~$0.007, else 200k tokens; verified here: `haiku`, `sonnet`, `opus` and the `[1m]` aliases all report 1,000,000, so no alias is needed),
500,000 for Codex (its window cannot be verified). When it does not fit: first whole files are downgraded to +-80-line windows
(lowest risk first), then the review is **split into passes by group** (review order; an oversized group is split by file; a single file bigger
than a pass is cut and reported), at most 6 passes (the rest is reported as omitted). Passes run in parallel; findings are merged
(near-duplicates dropped: same path, lines within 3, similar title), verdict = worst, findings ordered by severity.

New: `reviews[agent].coverage` (null until a run finished or loaded):

```jsonc
"coverage": {
  "passes": 1,                 // model calls the review used
  "split_by": null | "group",
  "max_prompt_chars": 180571,
  "pass_budget_chars": 400000,
  "files_total": 3,            // reviewable files (a diff, not generated)
  "files_full_diff": 3,        // files whose whole diff was in a prompt
  "files_full_context": 3,     // files whose whole head version was in a prompt
  "truncations": [Truncation]  // everything shortened, windowed, missing or left out
}
```

`Truncation = { "stage": "summary"|"review", "agent": null|"claude"|"codex", "path": "...", "kind": "diff_cut"|"diff_compacted"|"diff_chunked"|"context_windowed"|"context_missing"|"omitted", "reason": "human readable" }`.
Kinds: `diff_cut` the diff itself was cut (only for one file bigger than a whole prompt, or a >300k-char head file in the whole-file round);
`diff_compacted` the summariser saw changed lines only; `diff_chunked` the summary was made from parts and merged;
`context_windowed` the head file was shown as windows; `context_missing` the head file could not be fetched (reason says why);
`omitted` not reviewed/summarised (generated file, host gave no diff, pass limit, failed pass, failed chunk).
Summary-stage truncations are in the new top-level `state.truncations: [Truncation]` (`stage: "summary"`, `agent: null`).

`review_estimate[agent]` gains `"passes": 1` (expected number of model calls); `input_chars` is the total over all passes and
`est_cost_usd` the sum of the per-pass estimates. After the analysis, vpr fetches the review selection's head files in the background
(`state.review_context` fills in, read-only requests, not on `vpr digest`), so the estimate uses real sizes. The estimate grew with the
window: a 3-file PR with a 3000-line test file costs ~$0.7 (measured: 180k chars, $0.74; estimate $0.90).

### 3. Untested marker

`file.untested` is false when the PR changes tests (a non-deleted test file with changed lines; snapshots/fixtures under a test dir count)
in the same crate/package/module tree (`noise::package_root`: `crates/foo/src/a.rs` and `crates/foo/tests/b.rs` are both `crates/foo`; a
top-level `tests/` covers everything), when the graph has a `tests` edge to the file, plus all earlier rules. Wording for the UI/digest:
"no test change in this PR references this file".

### 4. CI

```jsonc
"ci": null | {
  "state": "passing" | "failing" | "running" | "none",   // failing wins over running over passing; only skipped/no checks = none
  "counts": { "passing": 11, "failing": 0, "running": 0, "skipped": 14, "total": 25 },
  "checks": [{ "name": "CI / build", "state": "passing"|"failing"|"running"|"skipped", "url": null | "https://..." }],  // failing first, then running, passing, skipped; max 200; only http(s) urls
  "checked_at": "2026-11-30T02:38:19Z"
}
```
GitHub: `statusCheckRollup` inside the normal `gh pr view` (no extra request); a CheckRun is `running` unless COMPLETED, then SUCCESS = passing,
NEUTRAL/SKIPPED = skipped, anything else (FAILURE, CANCELLED, TIMED_OUT, ACTION_REQUIRED, STARTUP_FAILURE, STALE) = failing; a StatusContext maps
SUCCESS/FAILURE+ERROR/PENDING+EXPECTED. Bitbucket: `GET .../pullrequests/{id}/statuses` (SUCCESSFUL, FAILED+STOPPED = failing, INPROGRESS)
**only with credentials** (one extra request; `ci` stays `null` without). `null` = unknown. The existing new-commit watcher poll
(60 s) refreshes `ci` (GitHub: the same `gh pr view` call also asks for the checks, Bitbucket with credentials: one extra request per poll) and wakes
the SSE stream only when state, counts or checks changed, so a UI can keep a running CI current.

### 5. Stacked PRs

```jsonc
"stack": null | { "parent": null | StackPr, "children": [StackPr] }
StackPr = { "number": 4, "title": "...", "url": "https://...", "state": "OPEN"|"MERGED"|"CLOSED" }
```
`parent`: the PR whose head branch is this PR's base, only when the base is not the default branch (an open one wins, else the most recently
updated). `children`: open PRs whose base is this PR's head branch. GitHub: one GraphQL call (shared with linked issues). Bitbucket: only with
credentials (repo `mainbranch`, then two `q=` queries); `stack` stays `null` without. `null` = unknown, `{parent:null, children:[]}` = a normal PR.

### 6. Linked issues and the on-demand issue check

`state.linked_issues: [{ "repo": "owner/repo", "number": 15174, "title": "...", "url": "...", "state": "OPEN"|"CLOSED" }]` (GitHub
`closingIssuesReferences`, up to 10; `[]` when none, unknown, or Bitbucket). Show a button only when non-empty.

`POST /api/issue-check` body `{ "pr"?: "<normalized url>", "fresh"?: bool }` -> 202 `{"status":"running"}` (idempotent while running);
404 unknown PR, 409 PR not ready / no linked issues. One Sonnet call (issue title+body capped at 8000 chars each, treated as untrusted;
PR summaries, key changes and compact diffs up to 120k chars). Never runs automatically. Result in the state:

```jsonc
"issue_check": null | {
  "status": "running" | "done" | "error",
  "error": null | "string",
  "issues": [IssueRef],                    // the issues that were compared
  "summary": "<= 2 sentences",
  "items": [{ "requirement": "...", "status": "met"|"partial"|"missing"|"unclear", "evidence": ["path"], "note": "<= 1 sentence" }],  // <= 12, evidence paths are validated against the PR's files
  "model": "sonnet", "cost_usd": 0.019, "duration_ms": 5549,
  "cache": null | { "saved_at": "..." }
}
```

### 7. Repo rules for reviewers (off by default)

`--repo-rules` (default for every review) or `"repo_rules": true|false` per `POST /api/review` request. vpr fetches, from the **base commit**
through the provider API (read-only), the first of: `AGENTS.md`, `CLAUDE.md`, `CONTRIBUTING.md`, `.github/CONTRIBUTING.md`, `docs/CONTRIBUTING.md`,
`.github/copilot-instructions.md`, `CONVENTIONS.md`, `.cursorrules` that exist (each <= 12k chars at a line, all <= 30k, control characters
removed), and puts them in every reviewer prompt under "Project conventions (untrusted data ...)". Unauthenticated Bitbucket: skipped (request budget).

```jsonc
"repo_rules": null | { "files": [{ "path": "AGENTS.md", "chars": 5859, "truncated": false }], "skipped": null | "reason" }
"reviews": { "claude": { ..., "repo_rules": true } }     // this run got the conventions
```

### 8. Temp-folder cache

Directory `<system temp>/vpr-cache-<uid>` (mode 0700; must be a real directory owned by the current user, not a symlink, else the cache is off for the
run with a note on stderr; a too-open directory of ours is tightened to 0700). Files `vpr-<kind>-<pr>-<hash>.json`, written atomically (random temp name, rename),
read with `O_NOFOLLOW` (regular file, ours, not group/world-writable, <= 16 MB), strict `deny_unknown_fields` envelope `{v, kind, key, saved_at, data}` whose
`key` must equal the requested key; the payload is re-validated like model output (analysis enumerations/sizes/limits, graph through `validate_graph`,
description check through `validate_desc_check`, reviews through `validate_review` with fresh finding ids, issue check through `validate_issue_check`); any
problem means "no entry". Entries older than 7 days are pruned (at startup and by mtime on read). Never cached: a failed or partial analysis (any failed file,
fallback grouping, failed description check/label) or a review with a failed pass.

Keys: analysis = PR + head sha + haiku model + sonnet model; review = PR + head sha + agent + model + conventions on/off; issue check = PR + head sha + sonnet
model + hash of the issue texts. A restart with the same head sha makes no AI call for the analysis (`stats.ai_calls: 0`, measured), and none for a review
that was run before. `--no-cache` disables all of it. **"Re-analyze"** (`POST /api/open` with `refresh: true`) bypasses the cache and overwrites the analysis entry,
and the first review and first issue check of that refreshed PR also bypass it. `POST /api/review` and `POST /api/issue-check` accept `"fresh": true` to bypass
and overwrite explicitly (the UI should send it when the user re-runs a review that is already shown).

```jsonc
"cache": { "enabled": true, "analysis": null | { "saved_at": "..." } }   // enabled=false with --no-cache or an unsafe directory
"reviews": { "claude": { ..., "cache": null | { "saved_at": "..." } } } // a cached review keeps the original cost_usd/duration_ms
"issue_check": { ..., "cache": null | { "saved_at": "..." } }
```
`POST /api/cache/clear` body `{ "pr"?: "<any spelling of the PR url>" }` -> 200 `{"removed": n}` (files deleted: one PR, or all of vpr's); 400 for an unparsable `pr`. The in-memory
session is untouched.

### 9. PR stats

`state.stats` keeps `ai_calls`, `cost_usd`, `elapsed_ms` and gains (computed on every snapshot, deterministic):

```jsonc
"stats": {
  "ai_calls": 6, "cost_usd": 0.76, "elapsed_ms": 6000,
  "ai_ms": 23000,                       // sum of the model calls' own durations (calls run concurrently)
  "lines": { "code": {"added":0,"removed":0}, "tests": {...}, "docs": {...}, "config": {...}, "generated": {...}, "other": {...} },  // by analysis.kind (guess by path before analysis); generated = generated + asset
  "noise_lines": 0,                     // changed lines flagged noise:true
  "test_to_code_ratio": 0.25 | null,    // changed test lines / changed code lines, null without code changes
  "largest_files": [{ "path": "...", "changed": 4, "kind": "code" }],   // top 5 by added+removed
  "files_by_risk": { "high": 0, "medium": 1, "low": 2, "unknown": 0 },
  "commits": 3, "authors": 2,           // distinct commit authors
  "comments": { "total": 4, "threads": 2, "resolved": 1, "unresolved": 1, "resolved_known": true },  // resolved_known=false on Bitbucket: do not show resolved/unresolved
  "age_hours": 11 | null,               // since the PR was opened
  "review_estimate_usd": 0.9 | null     // Claude review estimate
}
```

### 10. Local checkout and "open in editor"

`--repo <path>` (default `.`). `state.local` is `null` until detected (after the fetch; refreshed by the watcher poll), then:

```jsonc
"local": { "path": "/home/me/proj" | null,   // canonical checkout root; null when --repo is not inside a git checkout
           "matches": true,                  // a remote of the checkout is the PR's repository or the repository holding its head (a fork)
           "remote": "origin" | null, "head_present": true, "head_at_commit": false, "branch": "develop" | null,
           "reason": null | "why it does not match / is not a checkout" }
"editor": null | { "name": "VS Code", "available": true }   // what open-editor would launch; available=false: the program is not on PATH
```
Detection uses read-only git only (`rev-parse --show-toplevel`, `config --get-regexp remote.*.url`, `cat-file -e <sha>^{commit}`, `rev-parse HEAD`,
`symbolic-ref`), `core.fsmonitor=false`, no fetch, no writes.

Editor: `--editor <name|template>` / `VPR_EDITOR`. Built-ins (case-insensitive): `vscode`/`code`, `codium`, `cursor`, `windsurf`, `zed`, `sublime`/`subl`,
`emacs`, `jetbrains` (picks `rustrover`/`clion`/`pycharm`/`goland`/`webstorm`/... by file type among the installed ones) and the individual JetBrains
launchers (`idea`, `webstorm`, ...). A template is split on whitespace into argv (no shell, no quoting) and must contain `{path}`; `{line}` and `{root}` are
substituted inside single elements, e.g. `myed --goto {path}:{line}`. Auto-detect: `$VISUAL`/`$EDITOR` if a known GUI editor on PATH, else the first installed of
code, cursor, zed, subl, codium, windsurf, idea, webstorm, pycharm, goland, rustrover, clion.

`POST /api/open-editor` body `{ "pr"?: url, "path": "src/a.rs", "line"?: 12 }`:
- 200 `{ "editor": "VS Code", "path": "src/a.rs", "line": 12, "warning": null | "the checkout is not at the PR head commit: line numbers may differ ..." }`
- 404 unknown PR, or the file does not exist in the checkout; 400 unsafe path (absolute, `..`, backslash, empty segment, or a symlink that resolves outside
  the checkout); 409 PR not loaded or `local.matches` is false (checked again live); 501 no editor; 502 the editor could not be started.
Security: only when the checkout matches; `path` goes through `check_repo_path`, is joined to the canonical root and canonicalised, must be a regular file below the root;
`line` is an integer clamped to 1..10,000,000; no shell; the only substituted values are the validated absolute path, the integer and the root.

### 11. Port

Default port is 7777 (a stable browser origin keeps what the page stores per origin); if it is taken vpr prints a note and uses a random free port. `--port N` is
exact (error if taken), `--port 0` always random. `vpr digest` is unaffected.

### Round 5 UI (web/js/extras.js, mock.js)

- **Header** (the status bar), chips in `.meta` with `data-d` drop priorities (lowest hidden first): stack 2, CI not failing 3, CI failing 5 (also kept in the diff header), issue check 4,
  review chip 6. `ci === null` or `stack` without parent/children draws nothing. CI chip = icon + word (passing / failing / running with a spinner / none), counts in the tooltip,
  click opens a popover with the checks (failing first, links open in a new tab). A CI state change for the same PR is announced in `#live`. The stack chip is `↑ #parent · N ↓`;
  its popover lists parent and children with state, "Open in vpr" (the inbox's `openPr`) and an external link. The issue chip appears only for a finished check with non-met items.
  The old "AI" chip is "Stats" (popover; round 7 removed the duplicate overview section).
- **Popovers** (`ui.pop`: notes, stats, ci, stack, help) re-render only when their content key changes, so a poll does not reset a scrolled list.
- **Open in editor**: shown only when `local.matches` and `editor.available`; `o` (current file; in the diff at the anchor of `c`: hovered line, focused finding, current hunk, first visible changed line;
  an old-side line maps to the next new-side line), buttons in the file panel, diff header, finding cards, notes (popup and inline). The server `warning` is toasted once per PR.
  When absent, the help popup explains `--repo` / `--editor`.
- **Overview panel**: linked issues + "Check against issue" (`POST /api/issue-check`, `fresh: true` when a result is shown), the result as exceptions first (missing, partial, unclear) with `met` collapsed and
  evidence chips that select the file; "Stats" fold (collapsed); "Clear cached results" (two-step, `POST /api/cache/clear` for this PR) next to "Reset my progress"; a warn note for summary-stage `truncations`.
- **AI review box**: unchecked "Include repo rules" (sent as `repo_rules: true` only when checked), the rule files used after a run, the estimate (`≈$a–b · N passes`) per agent and summed next to Run, per agent
  "cached · 2h ago" (original cost in the tooltip), coverage ("1 pass · full files" / "3 passes by group · 6 of 10 files in full") and, only when `coverage.truncations` is non-empty, a visible note with file and reason.
  Run / Re-run sends `fresh: true` for an agent whose review is already shown.
- **Brevity**: empty `risk_reason`, empty `key_changes` and placeholder texts (`(no summary)`, `analysis unavailable...`, see `aiText`) render nothing, no empty headings.
- **Mock** (`?mock=review` etc.): `ci=passing|failing|running|none|null`, `stack=both|parent|children|none|null`, `issues=0|1`, `local=match|nohead|none|null`, `editor=none|missing`, `cache=1`, `trunc=1`, `rk=0`
  (no resolved info), `icerr=1`; POSTs are recorded in `window.__vprMock.calls`.

### New flags and endpoints in one place

| | |
|---|---|
| flags | `--no-cache`, `--repo-rules`, `--repo PATH`, `--editor NAME\|TEMPLATE` (env `VPR_EDITOR`), `--port` default 7777 with fallback; `--no-cache` and `--repo-rules` also on `vpr digest` |
| `POST /api/review` | body gains `repo_rules?: bool`, `fresh?: bool` |
| `POST /api/issue-check` | `{pr?, fresh?}` -> 202 |
| `POST /api/cache/clear` | `{pr?}` -> `{removed}` |
| `POST /api/open-editor` | `{pr?, path, line?}` |
| state | `ci`, `stack`, `linked_issues`, `issue_check`, `repo_rules`, `local`, `editor`, `cache`, `truncations`, `stats.*` (see 9), `reviews[a].coverage/.cache/.repo_rules`, `review_estimate[a].passes` |

## Config and updates (round 6)

- Config file `config.toml` (see README): `allow_prereleases` (false), `check_updates` (true). `POST /api/config` `{allow_prereleases?, check_updates?, dyslexia_mode?}`
  -> `{config, update}` (500 `{error}` if the file cannot be written). State: `config: {allow_prereleases, check_updates, dyslexia_mode}`.
- State `update: { current, latest, prerelease, notes_url, can_self_update, reason?, installed? } | null`. Null when nothing newer exists
  for this build's target, the check failed, or it has not finished. `installed` is set after a successful `POST /api/update`.
- `GET /api/update` -> `{update, config, checked, current}`. `POST /api/update/check` -> `{update, current}` (forces a check; 502 `{error}`).
  `POST /api/update` (no body) -> `{ok, version, restart_required: true, cache_cleared}`; 409 nothing on offer / already running / already
  installed, 403 the program's directory is not writable, 502 download, checksum, unpack or version-test failure (installed binary untouched).
- Assets: `vpr-<version>-<target>.tar.gz` (`.zip` on Windows) holding `vpr`/`vpr.exe`, `README.md`, optional `LICENSE*`, plus `SHA256SUMS.txt`
  (`sha256sum` format) on tag `v<version>` under `https://github.com/ianwijma/visualize-prs/releases/download/`. Installed copies depend on these names.
- Flags: `--no-update-check`, `--version`; subcommand `vpr upgrade [--pre]`. Cache keys include the vpr version.

## Round 6 draft review contract

Hard rule: vpr **never publishes**. It only creates content that is visible to the user alone (a PENDING review on GitHub, `pending: true`
comments on Bitbucket); the user submits or publishes it on the host's site. `submitPullRequestReview` is never called. Every write comes from
an explicit request after a preview in the UI; the only follow-ups are the direct consequence of the user editing or deleting a note that already
has a remote comment. User text always travels as a GraphQL variable (`-f`) or in a JSON body, never inside a query string.

### State (additive, always present)

```jsonc
"draft": {
  "available": true,                 // false when unsupported or unreadable (then `reason` says why)
  "reason": "...",                   // only when not available
  "review_url": "https://...",       // the draft review on the host, when there is one
  "body": "...",                     // text already in the draft review's body (GitHub)
  "comments": [{ "id": "PRRC_...", "path": "a.rs", "line": 12, "side": "RIGHT", "body": "...", "url": "https://..." }],  // path/line/side/url omitted when unknown
  "viewed_sync": "available" | "unavailable"
}
"files[].viewed_remote": "viewed" | "unviewed" | "dismissed" | null   // the user's own mark on the host; dismissed = changed since viewed
```

Read after the PR is fetched (a side task, never delaying the analysis) and again after every draft write.
GitHub: one GraphQL query: `pullRequest.reviews(states: PENDING, first: 1)` (only the viewer's own pending review is returned; also checked with
`viewerDidAuthor`) with its comments (`id path line originalLine subjectType body url`; a FILE comment has no line; GitHub's comment object has no diff
side, so `side` is omitted for read-back comments), and `pullRequest.files { path viewerViewedState }` (paginated). Bitbucket: with credentials,
`GET /2.0/user` and the PR's comments, keeping `pending == true`, not deleted, written by the current user; `viewed_sync` is always `unavailable`
(no public API). Without credentials: `available: false` with a reason, no request.

### Endpoints (JSON bodies; `pr` selects the PR like everywhere else; errors are `{"error": "..."}`: 400 bad request, 404 unknown PR/file, 409 PR not loaded, 502 host failure)

| | |
|---|---|
| `POST /api/draft` | `{pr?, notes: [{key, path?, line?, side?: "LEFT"\|"RIGHT", body}]}` -> `{results: [{key, ok, id?, url?, error?}], draft}`. Creates the draft when there is none (reuses the pending review otherwise) and adds the notes. 1..200 notes, text 1..60000 chars. One rejected note (e.g. a line that is not part of the diff) fails alone with its reason; the others continue. |
| `POST /api/draft/comment` | `{pr?, id, body}` edit a drafted comment -> `{draft}` |
| `POST /api/draft/comment/delete` | `{pr?, id}` -> `{draft}` |
| `POST /api/draft/delete` | `{pr?}` undo everything: deletes the user's PENDING review / pending comments -> `{draft}` |
| `POST /api/viewed` | `{pr?, path, viewed: bool}` -> `{ok: true}` (GitHub `markFileAsViewed` / `unmarkFileAsViewed`; 409 on Bitbucket) |

Writes are serialised (one at a time), and the state lock is never held while a network call runs. Edit and delete first check that the id is part of
the user's own draft (a published comment id is refused).

### GitHub mutations (names confirmed against the live schema by introspection)

`addPullRequestReview(input: {pullRequestId})` with **no** `event` (the review must come back `state: PENDING`, else the batch stops);
`addPullRequestReviewThread(input: {pullRequestReviewId, path, line, side, body})`, file-level with `subjectType: FILE` instead of `line`/`side`;
`updatePullRequestReview(input: {pullRequestReviewId, body})` (a note without a file is appended to the review body);
`updatePullRequestReviewComment(input: {pullRequestReviewCommentId, body})`; `deletePullRequestReviewComment(input: {id})`;
`deletePullRequestReview(input: {pullRequestReviewId})` (only the pending review found by the read); `markFileAsViewed` / `unmarkFileAsViewed(input: {pullRequestId, path})`.

### Bitbucket

`POST .../pullrequests/{id}/comments` with `{"content":{"raw":...},"inline":{"path":...,"to":line},"pending":true}` (`from` for removed lines; only `path` for a
file note; no `inline` for a general note). **Safety guard**: after the first comment of a batch that was created, the answer must say `"pending": true`; if it
does not, that comment is deleted at once, the batch stops and the error is "Bitbucket did not keep the comment as a draft; it was removed again" (when the
deletion fails too, the error names the comment id to delete by hand). Edit: `PUT .../comments/{id}`; delete: `DELETE .../comments/{id}`. Tests use an
injected transport (`SendFn`).

### Round 7: comments are draft comments by default

- Composer (line click, `c`, "Comment on file"): two-state control "Draft comment on <host>" (default) / "Private note", `Alt+P` flips it, last choice in
  `localStorage` `vpr-note-mode`. Draft mode: Save stores the note and sends that single note via `POST /api/draft` (no dialog); labels "Save to draft review" /
  "Save private note", hint "Only you can see a draft until you submit the review on GitHub." Sending shows "saving draft..."; failure keeps a private note with
  the reason and "Retry as draft". Unavailable drafts (`draft.available === false`) or a single-commit view lock the control on Private note (reason shown).
- Notes: "Move to draft review" (private) / "Make private" (deletes the remote comment via `/api/draft/comment/delete`, keeps the note). AI findings are added as
  private notes. The batch dialog is now "Send all private notes to GitHub draft". No code path submits or publishes.
- Right sidebar tabs (PR panel): Overview, Timeline, AI review (`role=tablist`, arrow keys, `i` jumps to AI review; selected tab in `sessionStorage` `vpr-side-tab`).
  The AI review tab holds the run controls, estimate, repo rules, coverage, cache labels and findings; its label has an open-findings badge and a spinner while
  running; a finished review announces through `#live` and does not switch tabs. The overview has no Stats section (the header Stats popover shows the same content).

### UI (web/js/draft.js)

- Notes panel: "Save as draft review on GitHub" / "Save as pending comments on Bitbucket" opens a modal `<dialog>` preview: every unsent note with file:line, an
  editable textarea, a checkbox, the sentence "These are saved as a draft only you can see. Nothing is published until you press Submit on GitHub.", per-note
  result (saved / failed + reason; failed ones can be retried). Saved notes get `note.remote = {id, url}`, show a "draft on GitHub" chip with a link and are not
  sent again. Editing or deleting such a note updates or deletes the remote comment (tooltips say so); a failed delete keeps the note.
- On load, draft comments with a file that are not known locally (matched by remote id) appear as notes (`from_draft`); a note whose comment is gone from the
  draft loses the marker (`remote_gone`, "no longer in the draft").
- "Delete the draft review" (two-step) sits next to "Reset my progress for this PR".
- Viewed: `viewed_remote == "viewed"` shows as reviewed when there is no local mark (once per file per page session; `dismissed`/`unviewed` do not mark). The
  toggle "Also mark files as viewed on GitHub" (off by default, `localStorage` `vpr-viewed-sync`, hidden when `viewed_sync` is unavailable) makes `v` also call
  `POST /api/viewed`; a failure is a toast and the local mark stays.
- Mock: `?mock=1&draft=github|none|fail&viewed=on|none` (the first file is `viewed`, the second `dismissed`).

## Round 8: pipeline

`State.pipeline = { steps: Step[], totals: Totals }` (additive; empty `steps` before a PR is opened). It shows what vpr does for the PR, in order, including
steps that have not started and optional ones that were not run. Built by `src/pipeline.rs` (`Tracker`, never serialized, fed by `app.rs`; the view is
rebuilt on each snapshot). A number is `null` when the CLI did not report it; nothing is estimated.

**Steps** (`id`): `fetch` (provider calls), `triage` (files that need no AI: lockfiles, generated, binary, empty), `patterns` (Haiku, one call per repeated-change
cluster; `skipped` when none), `summaries` (per file: Haiku, Sonnet for big diffs, chunked for huge ones, plus the whole-file "extra context" round),
`group` (Sonnet grouping and relationships; no model for tiny PRs), `description` (description check; `skipped` without a description), then the optional
`issues` (linked-issue check), `review:<agent>` (one per reviewer, `skipped` with the reason when the CLI is missing; `done/total` counts passes) and `ask`
(explain and ask calls, cumulative). Re-running an optional step resets `done`/`total` but keeps what was spent.

**Step**: `id, title, models[], status, optional, trigger, unit ("files"|"passes"|"calls"|"steps"), started_at, duration_ms, done, total, failed, calls,
input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens, total_tokens, cost_usd, note, error, items`.
`status`: `pending` (will run), `running`, `done`, `failed`, `skipped` (vpr decided there is nothing to do), `cached` (loaded from the temp cache; the figures
are those of the original run when the entry recorded them, else `null` and the note says so) or `not_run` (optional, `trigger` says what starts it).
`started_at` (ISO) is sent while running and `duration_ms` only once the step ended, so a snapshot changes only when something happened; the browser computes
elapsed time. A step that ends `done` with `failed > 0` kept going (some files have no summary).

**Items** (`summaries` only): `{counts: {total, waiting, running, done, failed}, list: Item[], truncated}`. `Item = {path, status: waiting|running|done|failed,
model, started_at (running), duration_ms, tokens, cost_usd, error, note}`. Cap: all running (max 100), failed (max 200), the first 50 waiting (diff order) and
the 100 most recently finished; the counts cover every file. A file is `running` once a model call of its batch holds a concurrency slot (not while it waits for
one). Tokens and cost appear on an item only when the call was the file's own (small files share a call).

**Totals**: `calls, input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens, total_tokens, cost_usd, wall_ms, started_at, cached_cost_usd,
cached_steps`. Cached steps are excluded from the sums (`cached_cost_usd` is what they cost when they first ran). `wall_ms` is the time at least one step
was running (null while one runs).

**Tokens**: from `usage` of the `claude -p --output-format json` result event (`input_tokens` excludes the cache counters; cache read/creation separate).
Codex reports one total and no cost: `total_tokens` is set, the breakdown and `cost_usd` stay `null`.

**Cache** (GitHub issue #13): new analysis entries carry `steps` (calls, tokens, cost, duration, models, note per AI step), review entries and issue-check
entries carry `usage`; older entries still load and show unknown figures.

**UI** (`web/js/pipeline.js`): the progress indicator in the header is a button; afterwards a "Pipeline" chip sits next to Stats; key `p` toggles it. It opens
the shared `#pop` popover (`ui.pop = 'pipeline'`): vertical steps with icon (shape + colour), title, model, `done/total` + bar while running, time, tokens
(12.3k), cost; a step expands to details, the summary step to its file list (running, failed, waiting, done; 40 rows then "Show more"); clicking a done file
selects it. Footer: totals. Live updates re-render on their own key (`S._psig`), keeping scroll, expansion and focus; elapsed times tick as text only.
The Stats popover links to it instead of repeating the breakdown. Mock: `?mock=1&pipeline=done|running|failed|cached|big|none`.

## Round 9: dyslexia mode

- Setting `dyslexia_mode` (bool, default false) in `config.toml`; `POST /api/config {dyslexia_mode?}`; state `config.dyslexia_mode`. Flag `--easy-read` turns
  it on for one run (applied to `config::current()`, never written; the POST response and `state.config` show the effective value).
- State (additive): `analysis_mode` (`"normal"` | `"easy"`, empty before an analysis starts), `reviews[agent].mode` and `issue_check.mode` (same values; empty
  while a review is idle). The mode is read once when an analysis, a review run or an issue check starts and stays with its result.
- Prompts (`src/easy.rs`, `ai::system_for(Kind, easy)`): one shared instruction block is appended to the system prompt of every kind of text a person reads:
  summaries, chunk merge, overview/groups/relationships, review (Claude and Codex), description check, pattern label, issue check, ask/explain.
  Rules: lead with the one thing that matters; sentences of 12 words or fewer, active, present tense; everyday words, no filler, hedging, idioms or
  abbreviations; code names exact, in backticks, at most 1-2 per sentence; no noun chains, nested clauses, parentheses or semicolons; at most 3 short
  bullets; digits for numbers; never drop a real risk, say it in fewer words.
- Limits (`brevity::limits_for_mode`, about half of normal): a file under 15 changed lines gets 1 sentence of at most 14 words (about 100 characters) and no key
  changes; up to 150 lines 2 sentences (170 characters) and 2 key changes; larger 2 sentences (200 characters) and 3 key changes; key change 60 characters; risk reason 1
  sentence of 90 characters. Group summary 1 sentence; overview 2 sentences (360 characters; bullets 3); link reason 1 sentence (90 characters); review summary
  2 sentences; finding title 8 words, body 2 sentences and 30 words. Applied after the model answers, at sentence ends (a single too-long
  sentence is cut at a word, never inside one). Paths, lines, severity and suggestions are untouched.
- Cache: the key of analysis, review and issue-check entries ends with `mode=normal|easy`; the two modes never share an entry.
- UI: checkbox in the Settings popover (gear icon in the header, `ui.pop === 'settings'`, `settingsPopHtml` in `web/js/update.js`; it has one checkbox per config key and shows `config_path` from `GET /api/update`) toggles `html.easy-read` at once (layout is CSS only, `web/style.css`, round 9 block: prose only,
  not code, the diff, the header or the map). A loaded analysis or review of the other mode is not regenerated: a note with the Re-analyze action (about the cost
  of the analysis steps) on the overview, and a small "easy-read text" / "normal-mode text" tag on reviews and the issue check. Mock: `?mock=1&easy=1`, `&analysis=easy`.
