//! Update check and self-upgrade.
//!
//! - **Check:** the releases of `ianwijma/visualize-prs` are listed through the `curl` binary (generic `User-Agent: vpr`, no
//!   token, nothing about the user), in the background at startup, at most every 6 hours (the answer is kept in the temp cache).
//!   Failures are silent: `state.update` stays `null`.
//! - **Choice:** the newest version above the running one that has an asset for this build's target. Drafts are skipped;
//!   pre-releases only when the running version is one itself or `allow_prereleases` is set. Download URLs are never taken
//!   from the API answer: they are built from the tag and the asset name, under [`DOWNLOAD_PREFIX`].
//! - **Upgrade:** download the archive and `SHA256SUMS.txt` into a private temp dir, verify the SHA-256, unpack only the
//!   expected files, run the new binary with `--version`, then replace the running executable (Unix: write next to it and
//!   `rename` over it; Windows: move the running one to `vpr.old.exe` first). Any failure leaves the installed program as it was.
//!
//! Tests (and nothing else, debug builds only) can point the release source at a local directory with the hidden variables
//! `VPR_UPDATE_API` (URL of a releases JSON) and `VPR_UPDATE_PREFIX` (the base of the download URLs), both `file://` or `http://`.

use crate::cache::Cache;
use crate::provider::{args, run_capped};
use anyhow::{anyhow, bail, Context, Result};
use parking_lot::Mutex;
use semver::Version;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::time::Duration;

pub const REPO: &str = "ianwijma/visualize-prs";
const API_URL: &str = "https://api.github.com/repos/ianwijma/visualize-prs/releases?per_page=30";
/// Everything is downloaded from below this URL (release assets of this repository).
pub const DOWNLOAD_PREFIX: &str = "https://github.com/ianwijma/visualize-prs/releases/download/";
const RELEASES_PAGE: &str = "https://github.com/ianwijma/visualize-prs/releases/tag/";
/// The target triple this binary was built for (set by `build.rs`).
pub const TARGET: &str = env!("VPR_TARGET");
const CURRENT: &str = env!("CARGO_PKG_VERSION");
const CHECK_TTL_SECS: u64 = 6 * 3600;
const SUMS_NAME: &str = "SHA256SUMS.txt";
const MAX_API_BYTES: usize = 4 * 1024 * 1024;

// ------------------------------------------------------------------ releases and the choice

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Asset {
    pub name: String,
}

/// The parts of a GitHub release this module looks at.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Release {
    pub tag_name: String,
    #[serde(default)]
    pub draft: bool,
    #[serde(default)]
    pub prerelease: bool,
    #[serde(default)]
    pub assets: Vec<Asset>,
}

/// A release that can be installed here.
#[derive(Clone, Debug, PartialEq)]
pub struct Candidate {
    pub version: Version,
    pub tag: String,
    pub prerelease: bool,
    pub asset: String,
}

/// `vpr-<version>-<target>.tar.gz` (`.zip` on Windows targets).
pub fn asset_name(version: &str, target: &str) -> String {
    let ext = if target.contains("windows") { "zip" } else { "tar.gz" };
    format!("vpr-{version}-{target}.{ext}")
}

/// The binary inside the archive.
fn bin_name(target: &str) -> &'static str {
    if target.contains("windows") {
        "vpr.exe"
    } else {
        "vpr"
    }
}

/// The newest installable release above `current` (see the module docs for the rules).
pub fn select(releases: &[Release], current: &Version, allow_pre: bool, target: &str) -> Option<Candidate> {
    let pre_ok = allow_pre || !current.pre.is_empty();
    releases
        .iter()
        .filter(|r| !r.draft)
        .filter_map(|r| {
            let version = Version::parse(r.tag_name.strip_prefix('v')?).ok()?;
            // Only `vX.Y.Z[-pre]` tags: the tag is part of the download URL.
            if r.tag_name != format!("v{version}") || !version.build.is_empty() || version <= *current {
                return None;
            }
            let prerelease = r.prerelease || !version.pre.is_empty();
            if prerelease && !pre_ok {
                return None;
            }
            let asset = asset_name(&version.to_string(), target);
            let has = |n: &str| r.assets.iter().any(|a| a.name == n);
            (has(&asset) && has(SUMS_NAME)).then(|| Candidate { version, tag: r.tag_name.clone(), prerelease, asset })
        })
        .max_by(|a, b| a.version.cmp(&b.version))
}

// ------------------------------------------------------------------ where releases come from

#[derive(Clone, Debug)]
pub struct Endpoints {
    pub api: String,
    pub prefix: String,
}

impl Endpoints {
    pub fn live() -> Endpoints {
        #[cfg(debug_assertions)]
        if let (Ok(api), Ok(prefix)) = (std::env::var("VPR_UPDATE_API"), std::env::var("VPR_UPDATE_PREFIX")) {
            if [&api, &prefix].iter().all(|u| u.starts_with("file://") || u.starts_with("http://127.0.0.1")) {
                return Endpoints { api, prefix };
            }
        }
        Endpoints { api: API_URL.into(), prefix: DOWNLOAD_PREFIX.into() }
    }

    fn url(&self, tag: &str, name: &str) -> String {
        format!("{}{tag}/{name}", self.prefix)
    }
}

/// curl's `--proto` value for a URL: only its own scheme (so a redirect can never leave it).
fn proto_of(url: &str) -> Result<&'static str> {
    for p in ["https", "http", "file"] {
        if url.starts_with(&format!("{p}://")) {
            return Ok(match p {
                "https" => "=https",
                "http" => "=http",
                _ => "=file",
            });
        }
    }
    bail!("unsupported URL {url}")
}

async fn fetch_releases(ep: &Endpoints) -> Result<Vec<Release>> {
    let proto = proto_of(&ep.api)?;
    let out = run_capped(
        "curl",
        args![
            "-sS", "--fail", "-L", "--proto", proto, "--proto-redir", proto, "--max-time", "20", "--connect-timeout", "10", "-H", "User-Agent: vpr", "-H",
            "Accept: application/vnd.github+json", &ep.api
        ],
        None,
        Duration::from_secs(30),
        MAX_API_BYTES,
    )
    .await?;
    serde_json::from_str(&out).context("the releases answer is not the expected JSON")
}

async fn download(ep: &Endpoints, tag: &str, name: &str, dest: &Path) -> Result<()> {
    let url = ep.url(tag, name);
    // The only URLs ever fetched: below the release download prefix (checked again here, not only where the list is built).
    if !url.starts_with(&ep.prefix) || name.contains(['/', '\\']) || tag.contains(['/', '\\']) {
        bail!("refusing to download {url}");
    }
    let proto = proto_of(&url)?;
    let args = args!["-sS", "--fail", "-L", "--proto", proto, "--proto-redir", proto, "--max-time", "300", "--connect-timeout", "10", "--max-filesize", "300000000", "-H", "User-Agent: vpr", "-o", dest.display(), &url];
    run_capped("curl", args, None, Duration::from_secs(310), 64 * 1024).await.with_context(|| format!("could not download {name}"))?;
    Ok(())
}

// ------------------------------------------------------------------ shared state

/// What the page shows (`state.update`).
#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct UpdateInfo {
    pub current: String,
    pub latest: String,
    pub prerelease: bool,
    pub notes_url: String,
    pub can_self_update: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// Set once the new version was installed: vpr has to be restarted to use it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub installed: Option<String>,
}

struct Store {
    releases: Option<Vec<Release>>,
    info: Option<UpdateInfo>,
    installed: bool,
    busy: bool,
}

static STORE: Mutex<Store> = Mutex::new(Store { releases: None, info: None, installed: false, busy: false });

pub fn current_version() -> Version {
    Version::parse(CURRENT).expect("CARGO_PKG_VERSION is semver")
}

/// The update on offer, if any (cheap: computed when releases or settings change).
pub fn info() -> Option<UpdateInfo> {
    STORE.lock().info.clone()
}

/// Whether a check has finished (successfully) in this run.
pub fn checked() -> bool {
    STORE.lock().releases.is_some()
}

/// Recompute the offer from the releases already fetched and the current settings (after a settings change).
pub fn recompute() {
    let cfg = crate::config::current();
    let mut g = STORE.lock();
    if g.installed {
        return;
    }
    let Some(releases) = &g.releases else { return };
    let info = select(releases, &current_version(), cfg.allow_prereleases, TARGET).map(|c| {
        let (can, reason) = match self_update_path() {
            Ok(_) => (true, None),
            Err(why) => (false, Some(why)),
        };
        UpdateInfo { current: CURRENT.into(), latest: c.version.to_string(), prerelease: c.prerelease, notes_url: format!("{RELEASES_PAGE}{}", c.tag), can_self_update: can, reason, installed: None }
    });
    g.info = info;
}

/// The running executable, when its directory is writable (so it can be replaced); otherwise why not.
fn self_update_path() -> Result<PathBuf, String> {
    let exe = std::env::current_exe().map_err(|e| format!("cannot tell where vpr is installed ({e})"))?;
    let dir = exe.parent().ok_or_else(|| "cannot tell where vpr is installed".to_string())?;
    match tempfile::Builder::new().prefix(".vpr-probe-").tempfile_in(dir) {
        Ok(_) => Ok(exe),
        Err(_) => Err(format!("vpr is installed in {}, which you cannot write to; upgrade it the way you installed it", dir.display())),
    }
}

fn unix_now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

#[derive(Serialize, Deserialize)]
struct CheckEntry {
    checked_at: u64,
    releases: Vec<Release>,
}

/// Fetch the release list (or reuse the one kept for 6 hours unless `force`) and update the offer.
pub async fn refresh(cache: &Cache, force: bool) -> Result<()> {
    refresh_from(cache, &Endpoints::live(), force).await
}

async fn refresh_from(cache: &Cache, ep: &Endpoints, force: bool) -> Result<()> {
    let now = unix_now();
    let kept = if force { None } else { cache.get::<CheckEntry>("update", "update", &ep.api).map(|(e, _)| e).filter(|e| now.saturating_sub(e.checked_at) < CHECK_TTL_SECS) };
    let releases = match kept {
        Some(e) => e.releases,
        None => {
            let releases = fetch_releases(ep).await?;
            let _ = cache.put("update", "update", &ep.api, &CheckEntry { checked_at: now, releases: releases.clone() }, "");
            releases
        }
    };
    STORE.lock().releases = Some(releases);
    recompute();
    Ok(())
}

/// Startup: look for an update in the background. Silent on any failure.
pub fn spawn_startup_check(shared: std::sync::Arc<crate::app::Shared>) {
    if !crate::config::current().check_updates {
        return;
    }
    tokio::spawn(async move {
        let _ = refresh(&shared.cache(), false).await;
        shared.poke();
    });
}

/// Windows: remove the previous executable that an upgrade moved aside (it could not be deleted while it was running).
pub fn cleanup_old() {
    if cfg!(windows) {
        if let Ok(exe) = std::env::current_exe() {
            let _ = std::fs::remove_file(exe.with_file_name("vpr.old.exe"));
        }
    }
}

// ------------------------------------------------------------------ installing

#[derive(Debug)]
pub enum InstallError {
    /// Nothing to install (no offer, or already installed).
    NoUpdate(String),
    Busy,
    /// The program's directory is not writable.
    Cannot(String),
    Failed(String),
}

impl std::fmt::Display for InstallError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            InstallError::NoUpdate(m) | InstallError::Cannot(m) | InstallError::Failed(m) => f.write_str(m),
            InstallError::Busy => f.write_str("an upgrade is already running"),
        }
    }
}

struct BusyGuard;

impl Drop for BusyGuard {
    fn drop(&mut self) {
        STORE.lock().busy = false;
    }
}

/// `POST /api/update`: install the offered version. The caller clears the AI results cache afterwards.
pub async fn install() -> Result<String, InstallError> {
    let ep = Endpoints::live();
    let cand = {
        let mut g = STORE.lock();
        if g.installed {
            return Err(InstallError::NoUpdate("already upgraded: restart vpr to use the new version".into()));
        }
        if g.busy {
            return Err(InstallError::Busy);
        }
        let cfg = crate::config::current();
        let cand = g.releases.as_ref().and_then(|r| select(r, &current_version(), cfg.allow_prereleases, TARGET));
        let Some(cand) = cand else { return Err(InstallError::NoUpdate("no newer version is on offer".into())) };
        g.busy = true;
        cand
    };
    let _busy = BusyGuard;
    let exe = self_update_path().map_err(InstallError::Cannot)?;
    install_to(&cand, &ep, &exe, TARGET).await.map_err(|e| InstallError::Failed(format!("{e:#}")))?;
    let v = cand.version.to_string();
    let mut g = STORE.lock();
    g.installed = true;
    if let Some(i) = &mut g.info {
        i.latest = v.clone();
        i.installed = Some(v.clone());
    }
    Ok(v)
}

/// Download, verify, unpack, test and put `cand` in place of `exe`. `exe` is untouched unless every step before succeeded.
async fn install_to(cand: &Candidate, ep: &Endpoints, exe: &Path, target: &str) -> Result<()> {
    let tmp = tempfile::Builder::new().prefix("vpr-upgrade-").tempdir().context("could not create a temporary directory")?;
    let dir = tmp.path();
    download(ep, &cand.tag, &cand.asset, &dir.join(&cand.asset)).await?;
    download(ep, &cand.tag, SUMS_NAME, &dir.join(SUMS_NAME)).await?;
    let sums = std::fs::read_to_string(dir.join(SUMS_NAME)).context("could not read SHA256SUMS.txt")?;
    verify_checksum(&dir.join(&cand.asset), &cand.asset, &sums)?;
    let bin = unpack(dir, &cand.asset, bin_name(target)).await?;
    sanity_run(&bin, &cand.version.to_string()).await?;
    replace_exe(&bin, exe)
}

fn sha256_hex(path: &Path) -> std::io::Result<String> {
    use std::io::Read as _;
    let mut f = std::fs::File::open(path)?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// The hash listed for `name` in a `sha256sum`-style file (`<hex>  <name>`, `*` marks binary mode).
fn parse_sums(text: &str, name: &str) -> Option<String> {
    text.lines().find_map(|l| {
        let (hash, file) = l.trim().split_once(char::is_whitespace)?;
        let file = file.trim().trim_start_matches('*');
        (file == name && hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit())).then(|| hash.to_ascii_lowercase())
    })
}

fn verify_checksum(file: &Path, name: &str, sums: &str) -> Result<()> {
    let want = parse_sums(sums, name).ok_or_else(|| anyhow!("{SUMS_NAME} has no checksum for {name}"))?;
    let got = sha256_hex(file).context("could not read the download")?;
    if got != want {
        bail!("checksum mismatch for {name} (expected {want}, got {got}); nothing was installed");
    }
    Ok(())
}

/// Entries an archive may hold: the binary and the documentation next to it, as plain top-level regular files.
fn check_entries(names: &str, verbose: &str, bin: &str) -> Result<()> {
    let names: Vec<&str> = names.lines().map(str::trim_end).filter(|l| !l.is_empty()).collect();
    let types: Vec<char> = verbose.lines().filter(|l| !l.trim().is_empty()).filter_map(|l| l.chars().next()).collect();
    if names.len() != types.len() {
        bail!("cannot read the archive listing");
    }
    for (n, t) in names.iter().zip(&types) {
        let doc = n.eq_ignore_ascii_case("README.md") || (n.starts_with("LICENSE") && n.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-' || b == b'_'));
        if *n != bin && !doc {
            bail!("the archive holds an unexpected entry ({n:?}); refusing to unpack it");
        }
        if *t != '-' {
            bail!("the archive entry {n:?} is not a regular file; refusing to unpack it");
        }
    }
    if names.iter().filter(|n| **n == bin).count() != 1 {
        bail!("the archive does not hold exactly one {bin}");
    }
    Ok(())
}

async fn tool(program: &str, dir: &Path, args: &[&str], limit: Duration) -> Result<String> {
    let mut cmd = tokio::process::Command::new(program);
    cmd.args(args).current_dir(dir).stdin(std::process::Stdio::null()).kill_on_drop(true);
    let out = tokio::time::timeout(limit, cmd.output()).await.map_err(|_| anyhow!("`{program}` timed out"))?.map_err(|e| anyhow!("could not run `{program}`: {e}"))?;
    if !out.status.success() {
        bail!("`{program}` failed: {}", String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

fn tar_program() -> String {
    // Windows: the bundled bsdtar (reads zip); a GNU tar from Git for Windows would come first on some PATHs.
    if cfg!(windows) {
        if let Some(root) = std::env::var_os("SystemRoot") {
            let p = Path::new(&root).join("System32").join("tar.exe");
            if p.is_file() {
                return p.display().to_string();
            }
        }
    }
    "tar".into()
}

/// List the archive, check what it holds, and extract only the binary (into `<dir>/out/`).
async fn unpack(dir: &Path, archive: &str, bin: &str) -> Result<PathBuf> {
    let tar = tar_program();
    let t = Duration::from_secs(60);
    // Relative names with the temp dir as the working directory: no drive letters or colons for tar to misread.
    let names = tool(&tar, dir, &["-tf", archive], t).await?;
    let verbose = tool(&tar, dir, &["-tvf", archive], t).await?;
    check_entries(&names, &verbose, bin)?;
    std::fs::create_dir(dir.join("out")).context("could not create a temporary directory")?;
    tool(&tar, dir, &["-xf", archive, "-C", "out", bin], t).await?;
    let path = dir.join("out").join(bin);
    let meta = std::fs::symlink_metadata(&path).context("the archive did not unpack the binary")?;
    if !meta.is_file() {
        bail!("the unpacked {bin} is not a regular file");
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))?;
    }
    Ok(path)
}

/// The new binary must run and report exactly the expected version.
async fn sanity_run(bin: &Path, version: &str) -> Result<()> {
    let mut cmd = tokio::process::Command::new(bin);
    cmd.arg("--version").stdin(std::process::Stdio::null()).kill_on_drop(true);
    let out = tokio::time::timeout(Duration::from_secs(15), cmd.output())
        .await
        .map_err(|_| anyhow!("the downloaded vpr did not answer `--version`; nothing was installed"))?
        .map_err(|e| anyhow!("the downloaded vpr does not run on this machine ({e}); nothing was installed"))?;
    let said = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if !out.status.success() || said != format!("vpr {version}") {
        bail!("the downloaded vpr reports {said:?} instead of \"vpr {version}\"; nothing was installed");
    }
    Ok(())
}

/// Put `new` in place of the running `exe`, keeping its permissions.
fn replace_exe(new: &Path, exe: &Path) -> Result<()> {
    let dir = exe.parent().ok_or_else(|| anyhow!("cannot tell where vpr is installed"))?;
    // Written next to the target first (same filesystem: the rename below is atomic).
    let mut tmp = tempfile::Builder::new().prefix(".vpr-new-").tempfile_in(dir).context("cannot write next to the installed vpr")?;
    std::io::copy(&mut std::fs::File::open(new)?, tmp.as_file_mut())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = std::fs::metadata(exe).map(|m| m.permissions().mode() & 0o7777).unwrap_or(0o755) | 0o100;
        tmp.as_file().set_permissions(std::fs::Permissions::from_mode(mode))?;
    }
    tmp.as_file().sync_all()?;
    #[cfg(unix)]
    {
        tmp.persist(exe).map_err(|e| anyhow!("could not replace {}: {}", exe.display(), e.error))?;
    }
    #[cfg(not(unix))]
    {
        // A running .exe cannot be overwritten or deleted, but it can be renamed.
        let old = exe.with_file_name("vpr.old.exe");
        let _ = std::fs::remove_file(&old);
        std::fs::rename(exe, &old).map_err(|e| anyhow!("could not move {} aside: {e}", exe.display()))?;
        if let Err(e) = tmp.persist(exe) {
            let _ = std::fs::rename(&old, exe);
            bail!("could not replace {}: {}", exe.display(), e.error);
        }
    }
    Ok(())
}

// ------------------------------------------------------------------ `vpr upgrade`

/// `vpr upgrade [--pre]`: the same as the page's button, from the terminal.
pub async fn upgrade_cli(pre: bool) -> Result<()> {
    let ep = Endpoints::live();
    let releases = fetch_releases(&ep).await.context("could not look for a new version")?;
    let current = current_version();
    let allow = pre || crate::config::current().allow_prereleases;
    let Some(cand) = select(&releases, &current, allow, TARGET) else {
        eprintln!("vpr {current} is up to date.");
        return Ok(());
    };
    let exe = self_update_path().map_err(|e| anyhow!("{e}"))?;
    eprintln!("vpr: upgrading {current} to {} ...", cand.version);
    install_to(&cand, &ep, &exe, TARGET).await?;
    let n = Cache::open_default().clear(None);
    eprintln!("vpr: upgraded to {}. Cached AI results were cleared ({n} files); a running vpr must be restarted to use it.", cand.version);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rel(tag: &str, pre: bool, draft: bool, target: &str) -> Release {
        let v = tag.trim_start_matches('v');
        Release { tag_name: tag.into(), draft, prerelease: pre, assets: vec![Asset { name: asset_name(v, target) }, Asset { name: SUMS_NAME.into() }] }
    }

    const T: &str = "x86_64-unknown-linux-musl";

    fn v(s: &str) -> Version {
        Version::parse(s).unwrap()
    }

    #[test]
    fn stable_users_get_the_newest_stable_release() {
        let rs = vec![rel("v0.5.1", false, false, T), rel("v0.7.0-rc.1", true, false, T), rel("v0.6.0", false, false, T), rel("v0.4.0", false, false, T), rel("v0.9.0", false, true, T)];
        let c = select(&rs, &v("0.5.0"), false, T).unwrap();
        assert_eq!((c.version.to_string().as_str(), c.prerelease, c.asset.as_str()), ("0.6.0", false, "vpr-0.6.0-x86_64-unknown-linux-musl.tar.gz"), "newest by semver, not by list order; no draft, no prerelease");
        assert!(select(&rs, &v("0.6.0"), false, T).is_none(), "equal is not newer");
        assert!(select(&rs, &v("1.0.0"), false, T).is_none());
    }

    #[test]
    fn prereleases_only_when_allowed_or_already_running_one() {
        let rs = vec![rel("v0.6.0", false, false, T), rel("v0.7.0-rc.1", true, false, T), rel("v0.7.0-rc.2", true, false, T)];
        assert_eq!(select(&rs, &v("0.5.0"), false, T).unwrap().version, v("0.6.0"));
        assert_eq!(select(&rs, &v("0.5.0"), true, T).unwrap().version, v("0.7.0-rc.2"));
        let c = select(&rs, &v("0.7.0-rc.1"), false, T).unwrap();
        assert_eq!((c.version, c.prerelease), (v("0.7.0-rc.2"), true), "a prerelease build is offered prereleases");
        // the flag on GitHub counts even when the tag looks stable
        let odd = vec![rel("v0.8.0", true, false, T)];
        assert!(select(&odd, &v("0.5.0"), false, T).is_none());
        assert!(select(&odd, &v("0.5.0"), true, T).is_some());
        // 0.7.0 is newer than 0.7.0-rc.2
        let after = vec![rel("v0.7.0", false, false, T), rel("v0.7.0-rc.2", true, false, T)];
        assert_eq!(select(&after, &v("0.7.0-rc.2"), false, T).unwrap().version, v("0.7.0"));
    }

    #[test]
    fn a_release_without_an_asset_for_this_target_is_not_offered() {
        let rs = vec![rel("v0.6.0", false, false, "aarch64-apple-darwin"), rel("v0.5.5", false, false, T)];
        assert_eq!(select(&rs, &v("0.5.0"), false, T).unwrap().version, v("0.5.5"));
        let mut no_sums = rel("v0.6.0", false, false, T);
        no_sums.assets.retain(|a| a.name != SUMS_NAME);
        assert!(select(&[no_sums], &v("0.5.0"), false, T).is_none(), "no checksums, no update");
        assert!(select(&rs, &v("0.5.0"), false, "x86_64-pc-windows-msvc").is_none());
        assert_eq!(asset_name("1.2.3", "x86_64-pc-windows-msvc"), "vpr-1.2.3-x86_64-pc-windows-msvc.zip");
    }

    #[test]
    fn odd_tags_are_ignored() {
        for tag in ["0.6.0", "v0.6", "vnext", "v0.6.0+build", "v0.6.0/../x", "V0.6.0"] {
            let r = Release { tag_name: tag.into(), draft: false, prerelease: false, assets: rel("v0.6.0", false, false, T).assets };
            assert!(select(&[r], &v("0.5.0"), false, T).is_none(), "{tag}");
        }
    }

    #[test]
    fn the_releases_json_of_github_parses() {
        let json = r#"[{"url":"x","tag_name":"v0.6.0","draft":false,"prerelease":false,"html_url":"h","assets":[{"name":"SHA256SUMS.txt","size":3,"browser_download_url":"u"}],"body":null}]"#;
        let rs: Vec<Release> = serde_json::from_str(json).unwrap();
        assert_eq!(rs[0].assets[0].name, SUMS_NAME);
    }

    #[test]
    fn checksums() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("a.tar.gz");
        std::fs::write(&f, b"hello").unwrap();
        let good = "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824";
        assert_eq!(sha256_hex(&f).unwrap(), good);
        verify_checksum(&f, "a.tar.gz", &format!("{good}  a.tar.gz\n")).unwrap();
        verify_checksum(&f, "a.tar.gz", &format!("{}  other\n{good} *a.tar.gz\n", "0".repeat(64))).unwrap();
        let e = verify_checksum(&f, "a.tar.gz", &format!("{}  a.tar.gz\n", "0".repeat(64))).unwrap_err().to_string();
        assert!(e.contains("checksum mismatch"), "{e}");
        assert!(verify_checksum(&f, "a.tar.gz", &format!("{good}  b.tar.gz\n")).unwrap_err().to_string().contains("no checksum"));
        assert!(verify_checksum(&f, "a.tar.gz", "not a checksum file").is_err());
        assert!(parse_sums("abc  a.tar.gz", "a.tar.gz").is_none(), "short hash");
    }

    #[test]
    fn archive_entries_are_restricted() {
        let ok = |names: &str, verbose: &str| check_entries(names, verbose, "vpr");
        assert!(ok("vpr\nREADME.md\nLICENSE\n", "-rwxr-xr-x a\n-rw-r--r-- b\n-rw-r--r-- c\n").is_ok());
        assert!(ok("vpr\n", "-rwxr-xr-x a\n").is_ok());
        for bad in ["vpr\n../evil\n", "vpr\n/etc/passwd\n", "vpr\nevil.sh\n", "./vpr\n", "vpr\nsub/vpr\n", "README.md\n", "vpr\nvpr\n"] {
            assert!(ok(bad, &"-rwxr-xr-x x\n".repeat(bad.lines().count())).is_err(), "{bad:?}");
        }
        assert!(ok("vpr\n", "lrwxrwxrwx a -> /bin/sh\n").is_err(), "symlinks are refused");
        assert!(ok("vpr\nREADME.md\n", "-rwxr-xr-x a\n").is_err(), "listings must agree");
        assert!(check_entries("vpr.exe\nREADME.md\n", "-rw-a--r-- a\n-rw-a--r-- b\n", "vpr.exe").is_ok());
    }

    #[test]
    fn only_download_urls_below_the_prefix_are_fetched() {
        let ep = Endpoints { api: API_URL.into(), prefix: DOWNLOAD_PREFIX.into() };
        let d = tempfile::tempdir().unwrap();
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        for (tag, name) in [("v1/../../x", "a"), ("v1.0.0", "../a"), ("v1.0.0", "a/b")] {
            let e = rt.block_on(download(&ep, tag, name, &d.path().join("x"))).unwrap_err().to_string();
            assert!(e.contains("refusing"), "{tag} {name}: {e}");
        }
        assert!(proto_of("ftp://x").is_err() && proto_of("https://x").is_ok());
    }

    // ---- the whole path, with a local directory as the release source (no GitHub, no network) ----

    #[cfg(unix)]
    mod e2e {
        use super::*;
        use std::os::unix::fs::PermissionsExt as _;

        const NEW: &str = "9.9.9";

        /// A fake release `v9.9.9` for `T`: a stub `vpr` that prints `vpr <said>`, packed with a README, plus checksums.
        fn fixture(root: &Path, said: &str, extra: Option<&str>) -> Endpoints {
            let rdir = root.join(format!("v{NEW}"));
            let work = root.join("work");
            std::fs::create_dir_all(&rdir).unwrap();
            std::fs::create_dir_all(&work).unwrap();
            std::fs::write(work.join("vpr"), format!("#!/bin/sh\necho 'vpr {said}'\n")).unwrap();
            std::fs::set_permissions(work.join("vpr"), std::fs::Permissions::from_mode(0o755)).unwrap();
            std::fs::write(work.join("README.md"), "readme").unwrap();
            let mut files = vec!["vpr", "README.md"];
            if let Some(x) = extra {
                std::fs::write(work.join(x), "x").unwrap();
                files.push(x);
            }
            let asset = asset_name(NEW, T);
            let st = std::process::Command::new("tar").arg("czf").arg(rdir.join(&asset)).arg("-C").arg(&work).args(&files).status().unwrap();
            assert!(st.success());
            let sum = sha256_hex(&rdir.join(&asset)).unwrap();
            std::fs::write(rdir.join(SUMS_NAME), format!("{sum}  {asset}\n")).unwrap();
            let rels = serde_json::to_string(&vec![rel(&format!("v{NEW}"), false, false, T)]).unwrap();
            std::fs::write(root.join("releases.json"), rels).unwrap();
            Endpoints { api: format!("file://{}/releases.json", root.display()), prefix: format!("file://{}/", root.display()) }
        }

        fn installed_copy(dir: &Path, mode: u32) -> PathBuf {
            let exe = dir.join("vpr");
            std::fs::write(&exe, "#!/bin/sh\necho 'vpr 0.5.0'\n").unwrap();
            std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(mode)).unwrap();
            exe
        }

        async fn offer(ep: &Endpoints) -> Candidate {
            let rs = fetch_releases(ep).await.unwrap();
            select(&rs, &v("0.5.0"), false, T).expect("offered")
        }

        #[tokio::test]
        async fn a_copy_of_the_program_is_replaced_and_keeps_its_permissions() {
            let root = tempfile::tempdir().unwrap();
            let ep = fixture(root.path(), NEW, None);
            let inst = tempfile::tempdir().unwrap();
            let exe = installed_copy(inst.path(), 0o750);
            let cand = offer(&ep).await;
            install_to(&cand, &ep, &exe, T).await.unwrap();
            assert!(std::fs::read_to_string(&exe).unwrap().contains(NEW), "replaced");
            assert_eq!(std::fs::metadata(&exe).unwrap().permissions().mode() & 0o777, 0o750, "permissions kept");
            let left: Vec<_> = std::fs::read_dir(inst.path()).unwrap().flatten().map(|e| e.file_name()).collect();
            assert_eq!(left.len(), 1, "no stray files next to the program: {left:?}");
            // Another test thread can fork while the copy's write handle is still open, which makes the first exec fail
            // with "text file busy" until that child has exec'd. Retry briefly.
            let mut tries = 0;
            let out = loop {
                match std::process::Command::new(&exe).arg("--version").output() {
                    Ok(o) => break o,
                    Err(e) if e.kind() == std::io::ErrorKind::ExecutableFileBusy && tries < 50 => {
                        tries += 1;
                        std::thread::sleep(std::time::Duration::from_millis(20));
                    }
                    Err(e) => panic!("{e}"),
                }
            };
            assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), format!("vpr {NEW}"));
        }

        #[tokio::test]
        async fn a_checksum_mismatch_leaves_the_program_untouched() {
            let root = tempfile::tempdir().unwrap();
            let ep = fixture(root.path(), NEW, None);
            std::fs::write(root.path().join(format!("v{NEW}")).join(SUMS_NAME), format!("{}  {}\n", "a".repeat(64), asset_name(NEW, T))).unwrap();
            let inst = tempfile::tempdir().unwrap();
            let exe = installed_copy(inst.path(), 0o755);
            let before = std::fs::read(&exe).unwrap();
            let e = install_to(&offer(&ep).await, &ep, &exe, T).await.unwrap_err().to_string();
            assert!(e.contains("checksum mismatch"), "{e}");
            assert_eq!(std::fs::read(&exe).unwrap(), before);
            assert_eq!(std::fs::read_dir(inst.path()).unwrap().count(), 1);
        }

        #[tokio::test]
        async fn a_wrong_version_or_a_foreign_archive_entry_is_refused_untouched() {
            let inst = tempfile::tempdir().unwrap();
            let exe = installed_copy(inst.path(), 0o755);
            let before = std::fs::read(&exe).unwrap();
            // the binary says another version than the release
            let root = tempfile::tempdir().unwrap();
            let ep = fixture(root.path(), "9.9.8", None);
            let e = install_to(&offer(&ep).await, &ep, &exe, T).await.unwrap_err().to_string();
            assert!(e.contains("instead of"), "{e}");
            // an extra entry in the archive
            let root2 = tempfile::tempdir().unwrap();
            let ep2 = fixture(root2.path(), NEW, Some("evil.sh"));
            let e = install_to(&offer(&ep2).await, &ep2, &exe, T).await.unwrap_err().to_string();
            assert!(e.contains("unexpected entry"), "{e}");
            // a missing asset file
            std::fs::remove_file(root2.path().join(format!("v{NEW}")).join(asset_name(NEW, T))).unwrap();
            assert!(install_to(&offer(&ep2).await, &ep2, &exe, T).await.is_err());
            assert_eq!(std::fs::read(&exe).unwrap(), before);
        }

        #[tokio::test]
        async fn the_check_is_remembered_in_the_cache_and_a_dead_source_is_just_an_error() {
            let root = tempfile::tempdir().unwrap();
            let ep = fixture(root.path(), NEW, None);
            let cache_base = tempfile::tempdir().unwrap();
            let cache = Cache::open_in(cache_base.path());
            refresh_from(&cache, &ep, false).await.unwrap();
            assert!(checked());
            // source gone: the remembered answer is used (no new request), a forced check fails quietly with an error
            std::fs::remove_file(root.path().join("releases.json")).unwrap();
            refresh_from(&cache, &ep, false).await.unwrap();
            assert!(refresh_from(&cache, &ep, true).await.is_err());
            // no cache and no source: an error, not a panic
            assert!(refresh_from(&Cache::disabled(), &ep, false).await.is_err());
        }
    }
}
