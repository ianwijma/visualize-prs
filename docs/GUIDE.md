# vpr guide

The full reference. The short version is in the [README](../README.md).

Visualize a GitHub or Bitbucket Cloud pull request as an AI-annotated mind map: PR, groups, files, with
relationship edges between files. Click a node for a summary, dive in for the diff, step through commits,
and optionally get a private AI review from Claude Opus and/or Codex.

Nothing is ever posted to the PR: vpr only reads from GitHub/Bitbucket and talks to your own `claude` CLI login.
Your notes and review progress stay in your browser (localStorage, per PR). AI results are cached in the system temp folder
until a reboot (see [Cache](#cache-notes-and-progress)); nothing else is written to disk.

## Install

```
curl -fsSL https://raw.githubusercontent.com/ianwijma/visualize-prs/develop/install.sh | bash
```

This installs the latest release for your platform into `~/.local/bin` after checking its SHA-256 (Linux and macOS; on
Windows run it inside WSL). If that folder is not on your PATH, the installer adds one line to your shell's startup file (`~/.bashrc`, `~/.zshrc`, fish
config or `~/.profile`) and tells you; `--no-modify-path` only prints the line. It also lists which of `gh`, `claude`, `codex`
and `git` are missing, what each is for and where to get it. Other options, after `bash -s --`: `--pre` (include pre-releases),
`--version X.Y.Z`, `--dir PATH`, `--force`, `--dry-run`. Run it again to update: it upgrades the copy already on your PATH.

From source: `cargo install --path .`

Prebuilt binaries (Linux x64 and arm64 musl, macOS Intel and Apple silicon, Windows x64) are on the
[releases page](https://github.com/ianwijma/visualize-prs/releases): `vpr-<version>-<target>.tar.gz` (`.zip` on Windows) with a
`SHA256SUMS.txt`. Once installed, vpr tells you when a newer release exists (a thin banner; "Upgrade" downloads it, verifies the
SHA-256 and replaces the program; restart vpr afterwards), or run `vpr upgrade [--pre]` in a terminal. The check is one request to
the GitHub API at startup (generic `User-Agent: vpr`, no token, at most every 6 hours; `--no-update-check` or `check_updates = false`
turns it off). Cached AI results are cleared by an upgrade; browser notes are kept.

### Settings file

App-level settings live in `$XDG_CONFIG_HOME/vpr/config.toml` (else `~/.config/vpr/config.toml`; `%APPDATA%\vpr\config.toml` on
Windows). The file is only created when you change a setting in the page: the gear icon in the header opens **Settings**, with a checkbox for each key below:

```toml
allow_prereleases = false   # offer release candidates as updates
check_updates = true        # look for a newer vpr at startup
dyslexia_mode = false       # shorter AI text in plainer words, calmer layout (see below)
```

A broken file gives a warning and the defaults; unknown keys are kept.

### Dyslexia mode (easy-read)

For readers who find long AI text hard: tick "Dyslexia mode" in Settings (the gear icon in the header), set
`dyslexia_mode = true`, or start one run with `vpr --easy-read` (not written to the file). Every AI text a person reads (file summaries,
pattern labels, group titles and summaries, the overview, link reasons, the description and issue checks, Claude and Codex review findings,
explain and ask) is asked for in short sentences with everyday words (one idea each, about 12 words or fewer, at most 3 short bullets, no
filler), and cut to about half of the normal length after the model answers (cut at sentence ends; file paths, line numbers, severity and
suggestions are kept). The page gets larger text, looser line spacing, lines of about 60 characters, left aligned text, no italics and more space
between paragraphs and list items; code and the diff are untouched. No font is downloaded: an installed Atkinson Hyperlegible, Lexend or
OpenDyslexic is used when present. Text already shown is not rewritten (it costs money): the page says "This PR was summarised in normal mode.
Re-analyze to get the easy-read text (about $X)", and the other way round. Easy-read results are cached apart from normal ones.

## Usage

```
vpr https://github.com/<owner>/<repo>/pull/<n>
vpr https://bitbucket.org/<workspace>/<repo>/pull-requests/<n>
vpr                      # opens on your PR inbox
```

Options: `--port N` (default 7777, so the browser keeps your notes at a stable address; a random free port if 7777 is taken, `--port 0` always random), `--no-open`, `--review` (alias `--opus`: run the AI review automatically), `--reviewers claude,codex` (default: every installed one), `--codex-model M`,
`--concurrency N` (global budget of concurrent `claude` calls across all PRs, default 24; ask and review have a separate reserve of 4), `--haiku-model`, `--sonnet-model`, `--opus-model`,
`--no-cache` (do not read or write the temp-folder cache), `--repo-rules` (reviewers always get the repo's rule files, see below),
`--repo PATH` (a local checkout, default `.`; enables "open in editor"), `--editor NAME|TEMPLATE` (or `VPR_EDITOR`), `--easy-read` (dyslexia mode for this run).

vpr starts a server on `127.0.0.1`, prints `vpr → http://127.0.0.1:PORT/`, opens your browser and works in
the background (stage changes are printed to stderr). Ctrl-C quits. While a PR is open (not merged or closed) in this
vpr run, its head is polled every 60s (the 5 most recently used open PRs) and a banner appears when new commits are pushed.
Several browser tabs can show different PRs at once: `/api/state` and `/api/events` take `?pr=<url>`.

## Workflow

1. Start on the landing page / inbox (your authored PRs and PRs waiting for your review, with their size) or pass a URL.
2. Wait for the map: PR, groups, files. It fills in while the analysis runs.
3. Press **Start review** and walk the files with `j`/`k` (Left/Right do not switch files any more). `v` marks a file reviewed, `e` explains the current
   hunk, `h` or `a` asks a question about the selection, `?` shows all shortcuts. Click a line number (or press `c`) to comment: by default the comment is saved to your **draft review** on the host (only you can see it until you submit the review there), or switch the box to **Private note** (`Alt+P`); `i` opens the AI review tab; `n`/`N` jump to the next/previous finding, thread or note;
   `Shift+J`/`Shift+K` jump to the next/previous hunk; `g` switches between the Map and the List (the review order as an outline); `m` opens your notes; `o` opens the file in your editor.
   `p` opens the **pipeline**: the AI steps for this PR (fetch, Haiku file summaries, Sonnet grouping, description check, reviews), what each has done and still has to do, with tokens and cost as the CLIs report them. The progress indicator and the header's Pipeline chip open it too.
4. Optionally run the **AI review** with Claude Opus and/or Codex (button, or `--review`). It is private: shown only to you, never posted anywhere.
   Findings can be copied as comment text; where an agent is confident it proposes a replacement, and findings both agents report are marked as agreed.
   Reviewers read the full diff and the whole head version of the files under review (several passes by group when it does not fit in one prompt), so the review costs more than a diff-only pass;
   the review box shows the estimate and, per agent, how it ran ("1 pass · full files") and which files, if any, were shortened and why.
   Tick **Include repo rules** (or start with `--repo-rules`) to give the reviewers your `AGENTS.md` / `CLAUDE.md` / `CONTRIBUTING.md` from the base commit.

The header is a status bar. Besides the review and mismatch chips it shows **CI** (passing, failing, running or none; click for the list of checks, which updates while it runs), the **stack** a PR belongs to
(`↑ #123 · 2 ↓`: its parent and the open PRs built on it; click to open one in vpr), and a **Stats** button (lines by kind, tests per code line, largest files, risk mix, comments, PR age, AI cost and the review estimate).
When the PR links an issue, the overview lists it with a **Check against issue** button (one Sonnet call, about $0.02, only when you click): requirements that are missing, partial or unclear first, the ones met collapsed.
Comment threads show as small icons in the diff gutter and file header; click one to peek. Notes can open the PR on the host at their line ("Open on GitHub at this line"); vpr copies the note so you can paste it as your own comment.

**Open in editor**: with `--repo PATH` (or when vpr is started inside a checkout of the PR's repository, a fork counts) and an editor on `PATH`, files get an **Open in <editor>** button, and `o` opens the current file
(in the diff at the line `c` would use). Findings and notes have one too. Editors: `vscode`, `codium`, `cursor`, `windsurf`, `zed`, `sublime`, `emacs`, `jetbrains` and the individual JetBrains launchers; or a template
such as `--editor 'myed --goto {path}:{line}'` (no shell; needs `{path}`). Without `--editor`, `$VISUAL`/`$EDITOR` or the first installed one is used. If the checkout is not at the PR's head commit, line numbers may differ (vpr says so once).

Switching PRs is instant for PRs already opened in this run: each analysed PR (map and AI reviews) stays in memory until you quit vpr, and a PR still being analysed keeps working in the background.
"This session" in the inbox lists them. **Re-analyze** discards that PR's result and recomputes it (and makes the next review and issue check of it skip the cache).

### Cache, notes and progress

- **Cache**: analyses, AI reviews and issue checks are saved as JSON in `<system temp>/vpr-cache-<uid>` (mode 0700, entries pruned after 7 days; the OS clears it at reboot). Opening the same PR at the same
  head commit again, even after restarting vpr, costs no AI call; the page marks such results "cached · 2h ago" and shows the original cost. Re-analyze and Re-run always recompute and overwrite.
  `--no-cache` turns it off. To clear it: **Clear cached results** in the PR overview (this PR) or delete the folder.
- **Notes and progress** (private notes, reviewed marks, dismissed findings) live in your browser's localStorage, per PR, not on disk elsewhere and never on the server. Reset them with **Reset my progress for this PR**
  (overview or notes popup). Use the same address (default port 7777) so the browser finds them again.

- **Comments** (round 7): the box that opens on a line has two states, **Draft comment on GitHub** (default; Save sends that one comment to your pending review, no extra dialog) and **Private note** (kept in this browser). The choice is remembered (`vpr-note-mode`). If a send fails (e.g. the line is not in the diff) the text stays as a private note with the reason and **Retry as draft**. Each note has **Move to draft review** / **Make private**; AI findings are added as private notes. vpr never submits the review.
- **Draft review on the host** (optional, explicit): **Send all private notes to GitHub draft** in the notes popup shows a preview of your notes (editable, one checkbox each) and then saves them as a
  *pending* review that only you can see; on Bitbucket (credentials needed, the token needs pull request write access) they become pending comments. vpr never submits or publishes anything: you press Submit on
  GitHub yourself. Notes that are saved carry a "draft on GitHub" marker; editing or deleting such a note updates or deletes its draft comment, and **Delete the draft review** undoes the whole draft. A line comment only
  works on a line that is part of the diff; GitHub's refusal is shown per note. On GitHub, files you marked **viewed** there show as reviewed, and the unchecked option **Also mark files as viewed on GitHub** (off by default)
  makes `v` set the mark there too. Contract: `docs/SPEC.md`, "round 6 draft review contract".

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
