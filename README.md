# vpr

Visualize a GitHub or Bitbucket Cloud pull request as an AI-annotated mind map: PR, groups, files, with
relationship edges between files. Click a node for a summary, dive in for the diff, step through commits,
and optionally get a private AI review from Claude Opus and/or Codex.

Nothing is written to disk and nothing is ever posted to the PR; within one run, analysed PRs are kept in memory until vpr exits.
vpr only reads from GitHub/Bitbucket and talks to your own `claude` CLI login.

## Install

```
cargo install --path .
```

## Usage

```
vpr https://github.com/<owner>/<repo>/pull/<n>
vpr https://bitbucket.org/<workspace>/<repo>/pull-requests/<n>
vpr                      # opens on your PR inbox
```

Options: `--port N` (default random), `--no-open`, `--review` (alias `--opus`: run the AI review automatically), `--reviewers claude,codex` (default: every installed one), `--codex-model M`,
`--concurrency N` (global budget of concurrent `claude` calls across all PRs, default 24; ask and review have a separate reserve of 4), `--haiku-model`, `--sonnet-model`, `--opus-model`.

vpr starts a server on `127.0.0.1`, prints `vpr → http://127.0.0.1:PORT/`, opens your browser and works in
the background (stage changes are printed to stderr). Ctrl-C quits. While a PR is open (not merged or closed) in this
vpr run, its head is polled every 60s (the 5 most recently used open PRs) and a banner appears when new commits are pushed.
Several browser tabs can show different PRs at once: `/api/state` and `/api/events` take `?pr=<url>`.

## Workflow

1. Start on the landing page / inbox (your authored PRs and PRs waiting for your review, with their size) or pass a URL.
2. Wait for the map: PR, groups, files. It fills in while the analysis runs.
3. Press **Start review** and walk the files with `j`/`k`. `v` marks a file reviewed, `e` explains the current
   hunk, `?` asks a question about it. Click a line number (or press `c`) to add a private note; `n`/`N` jump to the next/previous finding, thread or note. `h` shows all shortcuts.
4. Optionally run the **AI review** with Claude Opus and/or Codex (button, or `--review`). It is private: shown only to you, never posted anywhere.
   Findings can be copied as comment text; where an agent is confident it proposes a replacement, and findings both agents report are marked as agreed.

Switching PRs is instant for PRs already opened in this run: each analysed PR (map and AI reviews) stays in memory until you quit vpr, and a PR still being analysed keeps working in the background.
"This session" in the inbox lists them. **Re-analyze** discards that PR's result and recomputes it. Nothing is persisted:
a new `vpr` run starts from scratch.

Typical time and cost (Haiku + Sonnet, via your `claude` login):

| PR size | Time | Cost |
|---|---|---|
| ~22 files | ~36s | ~$0.15 |
| 150 to 200 files | ~70 to 80s | ~$0.40 to $0.50 |
| Claude Opus review (on demand) | ~1 to 3 min | ~$0.50 to $1.20 (measured on a 22-file PR: $0.94, 129s; it was $1.27, 96s before the file-context budget was cut). The page shows an estimate before you run it |
| 1 to 3 files | ~5 to 10s (one Haiku call; no grouping call) | < $0.01 |
| Codex review (on demand) | ~10s to 2 min | not billed per call: uses your ChatGPT/Codex plan |

## For agents

Agents (Claude Code, Codex, ...) cannot use the web page, so `vpr digest` runs the same analysis with no server and
prints a compact digest (about 3 to 15k tokens instead of a 0.5 to 2 MB state):

```
vpr digest <PR URL> --out DIR [--review] [--reviewers claude,codex] [--format md|json] [--since-review]
```

Progress goes to stderr, the digest to stdout (exit 0 ok, 1 fetch/AI failure, 2 usage). `--out DIR` writes `digest.md`,
`digest.json`, `files/<path>.diff` (new-side line numbers, noise collapsed, header with summary/risk/threads) and
`full/<path>.diff` (uncollapsed). The agent reads the digest first, then only the diffs it needs. Typical cost is the same as
the map (20 to 80s, $0.05 to $0.50); `--review` adds 10s to 3 min. Nothing is ever posted to the PR.

The skill in `skills/vpr/SKILL.md` teaches an agent this workflow. Install it with `skill-library add ianwijma/visualize-prs`
or copy the folder to `~/.claude/skills/vpr`.

## Requirements

- `gh` (GitHub CLI), authenticated (`gh auth login`) for GitHub PRs and the inbox.
- `claude` (Claude Code CLI), logged in. Used for the Haiku (per file), Sonnet (grouping) and Opus (review) stages.
- `codex` (OpenAI Codex CLI), logged in, optional: a second reviewer. It runs read-only in an empty temp directory.
- Bitbucket Cloud: `curl`, plus one of (first match wins) `BITBUCKET_EMAIL` + `BITBUCKET_API_TOKEN` (an Atlassian API
  token created at id.atlassian.com, with Bitbucket read scopes; app passwords were replaced by API tokens),
  `BITBUCKET_TOKEN` (bearer; workspace/repository access token) or the legacy `BITBUCKET_USERNAME` +
  `BITBUCKET_APP_PASSWORD`. For the inbox also set `BITBUCKET_WORKSPACE`. Public repositories work without credentials.
- Rust (stable) to build.

### Bitbucket Cloud

Public repositories work without any credentials, but slowly: unauthenticated Bitbucket allows about one API request a
minute after a small burst. vpr then makes the minimum (PR, diff, commits, comments: four requests), waits and retries
once on a rate limit ("Bitbucket rate limit, retrying in 65s"), fetches at most 5 files of review context and checks for
new commits only every 10 minutes. Set credentials for normal speed, private repositories and the inbox.
`VPR_DEBUG=1` prints every Bitbucket request to stderr. Fork PRs work (head files are read from the fork), and a declined
PR whose branch was deleted still opens with its comments (no diff).

Manual credential test (needs real credentials, which the automated tests cannot have):

1. `export BITBUCKET_EMAIL=... BITBUCKET_API_TOKEN=... BITBUCKET_WORKSPACE=...`, run `vpr <a private PR URL>`: the files
   have hunks, the commits step lists the commits, and opening a file shows its full content at the head.
2. Open the inbox (Pull requests): your Bitbucket PRs are listed under "Needs my review" / "Opened by me".
3. With only `BITBUCKET_TOKEN` set (and the other variables unset), the PR still opens by URL, and the inbox says it needs
   an account API token (`BITBUCKET_EMAIL` + `BITBUCKET_API_TOKEN`).

Bitbucket token scopes: an Atlassian API token needs `read:user`, `read:pullrequest`, `read:repository` and
`read:workspace`. The **inbox** needs an account API token (`BITBUCKET_EMAIL` + `BITBUCKET_API_TOKEN`): workspace and
repository access tokens (`BITBUCKET_TOKEN`) can open a PR by URL but cannot list "my" PRs (`/2.0/user` fails).

## Development

`cargo test`, `cargo clippy`. The frontend in `web/` is embedded at build time (release builds; debug builds read it from disk).
See `docs/SPEC.md` for the design and the State JSON contract.
