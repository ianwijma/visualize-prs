# vpr

Visualize a GitHub or Bitbucket Cloud pull request as an AI-annotated mind map: PR, groups, files, with
relationship edges between files. Click a node for a summary, dive in for the diff, step through commits,
and optionally get a private Opus review.

Nothing is stored (everything lives in memory for the life of the process) and nothing is ever posted to the PR.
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

Options: `--port N` (default random), `--no-open`, `--opus` (run the Opus review automatically),
`--concurrency N` (parallel Haiku calls, default 24), `--haiku-model`, `--sonnet-model`, `--opus-model`.

vpr starts a server on `127.0.0.1`, prints `vpr → http://127.0.0.1:PORT/`, opens your browser and works in
the background (stage changes are printed to stderr). Ctrl-C quits. While the page is open, the PR head is
polled every 60s and a banner appears when new commits are pushed.

## Requirements

- `gh` (GitHub CLI), authenticated (`gh auth login`) for GitHub PRs and the inbox.
- `claude` (Claude Code CLI), logged in. Used for the Haiku (per file), Sonnet (grouping) and Opus (review) stages.
- Bitbucket Cloud: `curl`, plus one of (first match wins) `BITBUCKET_EMAIL` + `BITBUCKET_API_TOKEN` (an Atlassian API
  token created at id.atlassian.com, with Bitbucket read scopes; app passwords were replaced by API tokens),
  `BITBUCKET_TOKEN` (bearer; workspace/repository access token) or the legacy `BITBUCKET_USERNAME` +
  `BITBUCKET_APP_PASSWORD`. For the inbox also set `BITBUCKET_WORKSPACE`. Public repositories work without credentials.
- Rust (stable) to build.

## Development

`cargo test`, `cargo clippy`. The frontend in `web/` is embedded at build time (release builds; debug builds read it from disk).
See `docs/SPEC.md` for the design and the State JSON contract.
