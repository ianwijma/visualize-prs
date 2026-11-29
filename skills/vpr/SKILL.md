---
name: vpr
description: Use when asked to review, summarize or understand a GitHub or Bitbucket pull request (a github.com/.../pull/N or bitbucket.org/.../pull-requests/N URL), especially a large one. Runs `vpr digest` to get a compact, AI-annotated map of the PR (groups, risk, noise, repeated patterns, open threads) so you read only the diffs that matter instead of the whole PR.
---

# vpr: PR digest for agents

`vpr digest` analyses a PR (fetch, per-file summaries, grouping, noise and pattern detection, description check,
open review threads) and writes a compact digest plus per-file diffs. Use it instead of `gh pr diff` for anything
bigger than a handful of files.

## Prerequisites

- `vpr`, `gh` (authenticated) and `claude` on PATH. Install vpr from a checkout of the repo: `cargo install --path .`
- Bitbucket Cloud also needs `BITBUCKET_*` credentials in the environment (see the vpr README).
- Cost and time: about 20 to 80s and $0.05 to $0.50 on the user's Claude subscription (more files, more cost).
  `--review` adds 10s to 3 min and more cost; only use it when the user wants an AI second opinion.

## Hard rule

Never post comments, reviews or approvals to the PR (no `gh pr review`, `gh pr comment`, API writes) unless the user
explicitly asks. Everything you find is a suggestion for the user.

## Commands

```
vpr digest <PR URL> --out <scratch dir>            # recommended: writes files, prints digest.md on stdout
vpr digest <PR URL> --out <scratch dir> --review   # also runs Claude and Codex reviewers, findings in the digest
vpr digest <PR URL> --format json                  # compact JSON on stdout instead of markdown
```

Use a fresh scratch directory (for example `mktemp -d`); vpr overwrites its own output in it. Progress goes to
stderr, so stdout is just the digest. Other flags: `--reviewers claude,codex`, `--since-review` (only files changed since
the user's last review). Exit code 1 means fetch or AI failure (message on stderr), 2 means bad usage.

## Output

```
<dir>/digest.md              read this first (about 3 to 15k tokens)
<dir>/digest.json            the same, machine readable, with every file's summary, risk, pattern, threads
<dir>/files/<path>.diff      one file's diff with new-side line numbers, noise collapsed, header with summary/risk/threads
<dir>/full/<path>.diff       the same without collapsing
```

In digest.md: a header, the overview, the description check (claims not found or partial, changes the description
does not mention), "How to review this" (order, risk, what to skip), groups in review order with one line per file
(`path +add -del · risk [flags]: summary`; high and medium risk files also list why and key changes),
relationships, unresolved threads (`path:line @author`), AI review findings if requested, and warnings.
Flags: `[noise 97% moved]` mostly moved or whitespace changes, `[pattern p1]` same change as other files,
`[untested]` code change without tests, `[N threads]` unresolved review threads.

## Reading strategy (keeps tokens low)

1. Read `digest.md` only. Do not read `digest.json` or `full/` unless you need a specific field or the raw diff.
2. Follow the group order. Skim low-risk lines; the one-line summaries are usually enough.
3. Skip noise-only files. For a pattern (`[pattern pN]`), read the exemplar's diff and the listed outliers; the other
   members are the same change.
4. Open `files/<path>.diff` for every high and medium risk file, for outliers, and for anything you need to verify.
   Use `full/<path>.diff` only when a collapsed marker hides something you need.
5. Check unresolved threads and description-check mismatches against the diffs: is the concern addressed, is the claim true?
6. If something is not in the digest (a callsite, a test), read it in the repository rather than guessing.

## Report

Give the user: what the PR does, the main risks, concrete findings as `path:line` with severity and a short reason,
description mismatches, and what you skipped and why. Say that findings are suggestions and nothing was posted.
To show the user the visual map, tell them to run `vpr <PR URL>` (opens a local page).
