# Releasing

The [Release workflow](../.github/workflows/release.yml) tests vpr, bumps the version in `Cargo.toml` and `Cargo.lock`,
tags it, builds the binaries and attaches them to a GitHub Release. Nothing is published to crates.io.

Each release has these files:

| File | What it is |
|---|---|
| `vpr-X.Y.Z-x86_64-unknown-linux-musl.tar.gz` | Linux x64 (static) |
| `vpr-X.Y.Z-aarch64-unknown-linux-musl.tar.gz` | Linux arm64 (static) |
| `vpr-X.Y.Z-x86_64-apple-darwin.tar.gz` | macOS Intel |
| `vpr-X.Y.Z-aarch64-apple-darwin.tar.gz` | macOS Apple silicon |
| `vpr-X.Y.Z-x86_64-pc-windows-msvc.zip` | Windows x64 |
| `SHA256SUMS.txt` | `sha256sum` format, one `<hex>  <name>` line per archive |

Each archive holds the binary (`vpr`, `vpr.exe`), `README.md` and a licence file if the repository has one, and nothing else.

**Installed copies depend on these names.** `vpr` (its update banner and `vpr upgrade`, `src/update.rs`) lists the releases of
`ianwijma/visualize-prs`, picks the newest `vX.Y.Z` tag above its own version that has `vpr-<version>-<its target>.<ext>` and
`SHA256SUMS.txt`, downloads both from `github.com/ianwijma/visualize-prs/releases/download/<tag>/`, verifies the checksum, runs the
new binary with `--version` (it must print `vpr <version>`) and replaces itself. Do not rename files, drop `SHA256SUMS.txt`, add other
entries to the archives, rename the repository or use tags other than `vX.Y.Z`. The prerelease flag on GitHub must agree with
the tag (`v1.3.0-rc.1` is a prerelease, `v1.3.0` is not): users only see prereleases when they opted in. Marking a stable release
as **latest** offers it to every installed vpr on its next start.

Windows is supported: the code compiles there (Unix-only parts are `cfg`-gated), and `ci.yml` checks it on every push. Only Ctrl+C
shutdown is handled on Windows, `claude` and `codex` must be `.exe` files on `PATH`, and the release tests only run on Linux.

## Run a release

1. **Actions -> Release -> Run workflow**, on the default branch (`develop`).
2. Pick a **Version bump** (default `patch`): `patch` 1.2.3 -> 1.2.4, `minor` -> 1.3.0, `major` -> 2.0.0.
3. Pick a **Release type** (default `prerelease`, so you never release a stable version by accident): `prerelease` is a release
   candidate (`1.2.3` + `minor` -> `1.3.0-rc.0`, again -> `1.3.0-rc.1`, ...) marked as a prerelease; `release` is stable and marked
   latest (`1.3.0-rc.2` + `minor` -> `1.3.0`). A bigger bump on a candidate starts a new one (`major` + `prerelease` on `1.3.0-rc.2` -> `2.0.0-rc.0`).
4. **Dry run** is ticked by default: everything runs except the push and the GitHub Release; the archives are kept as a workflow
   artifact. Untick it to release for real.
5. **Prerelease identifier** (default `rc`) is only for prereleases (`beta` -> `1.3.0-beta.0`).
6. Wait for **Plan release**, then read the run summary: current and new version, latest release and tag, files, blockers (tag or
   release already exists, a stable version not newer than the latest release), changes since the last release.
7. Click **Review deployments**, tick `release`, **Approve and deploy** (or **Reject**).
8. Check the new release. The workflow does not touch anything in a dry run, but it still waits for the same approval.

### What the jobs do

- **plan:** only the logins in the `RELEASE_ACTORS` variable (default: the repository owner) and only from the default branch; node
  tests (`scripts/*.test.mjs`, `web/js/*.test.mjs`), `cargo clippy -D warnings`, `cargo test`; works out the version
  (`scripts/next-version.mjs`, read from `Cargo.toml`) and writes the summary (`scripts/release/plan.sh`).
- **version:** waits on the `release` environment, sets the version (`scripts/release/set-version.mjs`), checks `Cargo.lock` still
  matches, commits `chore(release): vX.Y.Z` as `github-actions[bot]`, creates an annotated tag, pushes both atomically (fails if the
  branch moved since the plan). Skipped push on a dry run.
- **package:** one job per target (Linux arm64 on `ubuntu-24.04-arm`, macOS Intel built on the arm64 runner), `scripts/release/package.sh`:
  `cargo build --release --locked --target`, archive, check the entries, run the binary's `--version`.
- **release:** collects the archives, writes `SHA256SUMS.txt`, uploads a workflow artifact (always), creates the GitHub Release
  with generated notes unless dry run (marked prerelease when the version contains `-`).

### If it fails

- **package or release failed:** **Re-run failed jobs**. It builds the tag that was already pushed and does not bump again; an
  existing release (or a draft a failed upload left) gets its files replaced.
- **version failed after the push of the commit but before the tag** cannot happen (the push is atomic). If the push is rejected
  because the branch moved, run the workflow again.
- **Plan says the tag or release exists:** a previous run got that far; delete the tag/release if it was a mistake, or pick the next version.
- **A bad release is out:** delete the release and tag (`gh release delete vX.Y.Z --cleanup-tag`) so installed copies stop being offered it;
  copies that already upgraded keep the version until the next one.

## One-time setup

1. The workflow must be on the default branch before **Run workflow** appears.
2. **Settings -> Environments -> New environment** named `release`: tick **Required reviewers** (yourself; leave **Prevent self-review**
   off), and under **Deployment branches and tags** allow `develop`. Without reviewers there is no approval gate.
3. Optional: repository variable `RELEASE_ACTORS` (space- or comma-separated logins) to allow others (they need write access).
4. If `develop` is protected against direct pushes, add **GitHub Actions** to the bypass list; the version job pushes the release commit.
5. Workflow permissions can stay on the read-only default; each job asks for what it needs. No secrets are used (builds are unsigned:
   macOS Gatekeeper and Windows SmartScreen will warn on a downloaded binary; the in-app upgrade fetches with curl, so no quarantine flag is set).
6. Try a dry run first.

## Build locally

```sh
VERSION=0.1.0 TARGET=x86_64-unknown-linux-musl scripts/release/package.sh   # needs the rustup target; writes dist/
node --test scripts/*.test.mjs web/js/*.test.mjs
```

`rustfmt` is not enforced: the code base is not formatted with it, so CI has no fmt check.
