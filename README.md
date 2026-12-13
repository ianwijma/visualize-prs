# vpr

See a GitHub or Bitbucket pull request as a map: groups, files and how they connect, with short AI summaries.

vpr never posts to the PR. Comments are saved as a draft that only you can see; you submit it on GitHub yourself.

## Install

```
curl -fsSL https://raw.githubusercontent.com/ianwijma/visualize-prs/develop/install.sh | bash
```

Linux and macOS; on Windows run it inside WSL. Run it again to update, or use `vpr upgrade`.

Other ways: download from the [releases page](https://github.com/ianwijma/visualize-prs/releases), or `cargo install --path .`

### You also need

| Tool | Needed | For |
|---|---|---|
| [`gh`](https://cli.github.com) | yes | reading GitHub PRs (`gh auth login`) |
| [`claude`](https://claude.com/claude-code) | yes | the AI summaries and review |
| [`codex`](https://github.com/openai/codex) | no | a second AI reviewer |
| `git` | no | open files in your editor |

Bitbucket needs a token: see the [guide](docs/GUIDE.md#bitbucket-cloud).

## Use

```
vpr <pull request URL>
vpr              # your PR inbox
vpr --help       # all commands and options
```

Press `?` in the page for the shortcuts.

## Configure

Click the gear icon in the page. No file editing needed.

The settings are saved in `~/.config/vpr/config.toml` (Windows: `%APPDATA%\vpr\config.toml`):

```toml
allow_prereleases = false   # offer release candidates as updates
check_updates = true        # look for a newer vpr at startup
dyslexia_mode = false       # less text, plainer words
```

## More

- [Guide](docs/GUIDE.md): workflow, drafts, cache, cost, Bitbucket, agents
- [Design](docs/SPEC.md)
- [Releasing](docs/RELEASING.md)
- Agent skill: `skill-library add ianwijma/visualize-prs`
