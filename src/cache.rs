//! Temp-folder cache for AI results (analysis, reviews, issue check), keyed by PR + head sha + models.
//!
//! The cache lives in the system temp folder on purpose: a reboot clears it, nothing is kept in the home directory.
//! `/tmp` is shared with other users, so every access is defensive:
//! - the directory is `<temp>/vpr-cache-<uid>`, created with mode 0700; it must be a real directory (not a symlink),
//!   owned by the current user and not accessible to others, else the cache is switched off for this run;
//! - files are written atomically (random temp name with `O_EXCL`, then rename) and read with `O_NOFOLLOW`; a file must be
//!   a regular file owned by us and below a size cap;
//! - content is untrusted: strictly deserialized (unknown fields rejected, version and key checked), callers validate the
//!   payload further, and any error means "no cache entry";
//! - entries older than 7 days are pruned.

use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::io::{Read, Write};
#[cfg(unix)]
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

pub const MAX_AGE: Duration = Duration::from_secs(7 * 24 * 3600);
/// Largest cache file read back (a bigger one is ignored).
pub const MAX_FILE_BYTES: u64 = 16 * 1024 * 1024;
const VERSION: u32 = 1;
const PREFIX: &str = "vpr-";

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope<T> {
    v: u32,
    kind: String,
    key: String,
    saved_at: String,
    data: T,
}

/// A cache directory (or none: disabled).
#[derive(Clone, Debug)]
pub struct Cache {
    dir: Option<PathBuf>,
}

#[cfg(unix)]
fn uid() -> u32 {
    // SAFETY: geteuid has no preconditions.
    unsafe { libc::geteuid() }
}

/// Windows: the temp folder is already per user (ACLs), so the cache directory is named `vpr-cache-0` and the owner and
/// mode checks below are skipped.
#[cfg(not(unix))]
fn uid() -> u32 {
    0
}

#[cfg(unix)]
fn owned_by_us(m: &std::fs::Metadata) -> bool {
    m.uid() == uid()
}

#[cfg(not(unix))]
fn owned_by_us(_: &std::fs::Metadata) -> bool {
    true
}

/// Writable by group or others (never true where there are no Unix modes).
#[cfg(unix)]
fn open_to_others(m: &std::fs::Metadata) -> bool {
    m.mode() & 0o022 != 0
}

#[cfg(not(unix))]
fn open_to_others(_: &std::fs::Metadata) -> bool {
    false
}

/// What the cache key is scoped by: entries written by another vpr version are never read (their format or prompts may differ).
const VPR_VERSION: &str = env!("CARGO_PKG_VERSION");

fn scoped(version: &str, key: &str) -> String {
    format!("vpr {version}|{key}")
}

/// FNV-1a 64 bit: a stable file-name hash (not security relevant: the key inside the file is compared on read).
fn fnv(s: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in s.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

fn slug(s: &str) -> String {
    s.chars().map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '-' }).collect::<String>().trim_matches('-').chars().take(60).collect()
}

/// `vpr-<kind>-<pr slug>-<hash>.json` for a cache key. All entries of one PR share the `vpr-<kind>-<pr slug>` part; `pr_prefix`
/// is the part that clearing one PR matches on.
fn file_name(kind: &str, pr: &str, key: &str) -> String {
    format!("{PREFIX}{}-{}-{:016x}.json", slug(kind), slug(pr), fnv(key))
}

fn pr_marker(pr: &str) -> String {
    format!("-{}-", slug(pr))
}

impl Cache {
    pub fn disabled() -> Cache {
        Cache { dir: None }
    }

    pub fn enabled(&self) -> bool {
        self.dir.is_some()
    }

    /// The per-user directory under the system temp folder.
    pub fn open_default() -> Cache {
        Cache::open_in(&std::env::temp_dir())
    }

    /// `<base>/vpr-cache-<uid>`, created 0700 and verified; disabled (with a note on stderr) when it cannot be trusted.
    pub fn open_in(base: &Path) -> Cache {
        let dir = base.join(format!("{PREFIX}cache-{}", uid()));
        match ensure_dir(&dir) {
            Ok(()) => {
                let c = Cache { dir: Some(dir) };
                c.prune(MAX_AGE);
                c
            }
            Err(e) => {
                eprintln!("vpr: cache disabled: {e}");
                Cache::disabled()
            }
        }
    }

    /// Entry for `key` (any string identifying PR, head sha and models). Never trusts the file: `None` on any problem.
    pub fn get<T: DeserializeOwned>(&self, kind: &str, pr: &str, key: &str) -> Option<(T, String)> {
        self.get_as(VPR_VERSION, kind, pr, key)
    }

    fn get_as<T: DeserializeOwned>(&self, version: &str, kind: &str, pr: &str, key: &str) -> Option<(T, String)> {
        let key = scoped(version, key);
        let key = key.as_str();
        let dir = self.dir.as_ref()?;
        let path = dir.join(file_name(kind, pr, key));
        let mut opts = std::fs::OpenOptions::new();
        opts.read(true);
        #[cfg(unix)]
        opts.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
        let mut f = opts.open(&path).ok()?;
        let meta = f.metadata().ok()?;
        if !meta.is_file() || !owned_by_us(&meta) || meta.len() > MAX_FILE_BYTES || open_to_others(&meta) {
            return None;
        }
        if let Ok(modified) = meta.modified() {
            if SystemTime::now().duration_since(modified).is_ok_and(|age| age > MAX_AGE) {
                return None;
            }
        }
        let mut buf = Vec::with_capacity(meta.len() as usize);
        (&mut f).take(MAX_FILE_BYTES + 1).read_to_end(&mut buf).ok()?;
        if buf.len() as u64 > MAX_FILE_BYTES {
            return None;
        }
        let env: Envelope<T> = serde_json::from_slice(&buf).ok()?;
        (env.v == VERSION && env.kind == kind && env.key == key).then_some((env.data, env.saved_at))
    }

    /// Store an entry (atomically). Errors are returned for logging only; a failed save never fails the caller.
    pub fn put<T: Serialize>(&self, kind: &str, pr: &str, key: &str, data: &T, saved_at: &str) -> std::io::Result<()> {
        self.put_as(VPR_VERSION, kind, pr, key, data, saved_at)
    }

    fn put_as<T: Serialize>(&self, version: &str, kind: &str, pr: &str, key: &str, data: &T, saved_at: &str) -> std::io::Result<()> {
        let key = scoped(version, key);
        let key = key.as_str();
        let Some(dir) = &self.dir else { return Ok(()) };
        let env = Envelope { v: VERSION, kind: kind.to_string(), key: key.to_string(), saved_at: saved_at.to_string(), data };
        let bytes = serde_json::to_vec(&env).map_err(std::io::Error::other)?;
        if bytes.len() as u64 > MAX_FILE_BYTES {
            return Err(std::io::Error::other("cache entry too large"));
        }
        // Re-verify right before writing: the directory could have been swapped since startup.
        ensure_dir(dir)?;
        let mut tmp = tempfile::Builder::new().prefix(".vpr-tmp-").tempfile_in(dir)?;
        tmp.write_all(&bytes)?;
        tmp.as_file().sync_all()?;
        tmp.persist(dir.join(file_name(kind, pr, key))).map_err(|e| e.error)?;
        Ok(())
    }

    /// Delete the entries of one PR (`Some(pr key)`) or all of ours; returns how many files went.
    pub fn clear(&self, pr: Option<&str>) -> usize {
        let Some(dir) = &self.dir else { return 0 };
        let marker = pr.map(pr_marker);
        let mut n = 0;
        for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            if !(name.starts_with(PREFIX) && name.ends_with(".json")) || marker.as_ref().is_some_and(|m| !name.contains(m.as_str())) {
                continue;
            }
            if is_our_file(&e.path()) && std::fs::remove_file(e.path()).is_ok() {
                n += 1;
            }
        }
        n
    }

    /// Remove entries older than `max_age` (also stray temp files of a crashed write).
    pub fn prune(&self, max_age: Duration) -> usize {
        let Some(dir) = &self.dir else { return 0 };
        let mut n = 0;
        for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            if !(name.starts_with(PREFIX) || name.starts_with(".vpr-tmp-")) {
                continue;
            }
            let Ok(meta) = std::fs::symlink_metadata(e.path()) else { continue };
            let old = meta.modified().ok().and_then(|m| SystemTime::now().duration_since(m).ok()).is_some_and(|a| a > max_age);
            if old && meta.is_file() && owned_by_us(&meta) && std::fs::remove_file(e.path()).is_ok() {
                n += 1;
            }
        }
        n
    }
}

fn is_our_file(p: &Path) -> bool {
    std::fs::symlink_metadata(p).is_ok_and(|m| m.is_file() && owned_by_us(&m))
}

/// Create (0700) or verify the cache directory: a directory, not a symlink, owned by us, not open to group or others.
fn ensure_dir(dir: &Path) -> std::io::Result<()> {
    let bad = |m: &str| std::io::Error::other(format!("{}: {m}", dir.display()));
    match std::fs::symlink_metadata(dir) {
        Ok(m) => {
            if m.file_type().is_symlink() {
                return Err(bad("is a symlink"));
            }
            if !m.is_dir() {
                return Err(bad("is not a directory"));
            }
            if !owned_by_us(&m) {
                return Err(bad("is owned by another user"));
            }
            #[cfg(unix)]
            if m.mode() & 0o077 != 0 {
                // Ours but too open: tighten it rather than trusting what others may have put there.
                std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            #[allow(unused_mut)]
            let mut b = std::fs::DirBuilder::new();
            #[cfg(unix)]
            b.mode(0o700);
            b.create(dir)?;
            // Re-check what we created (a race could have put something else there).
            return ensure_dir_existing(dir);
        }
        Err(e) => return Err(e),
    }
    Ok(())
}

fn ensure_dir_existing(dir: &Path) -> std::io::Result<()> {
    let m = std::fs::symlink_metadata(dir)?;
    #[cfg(unix)]
    let too_open = m.mode() & 0o077 != 0;
    #[cfg(not(unix))]
    let too_open = false;
    if m.file_type().is_symlink() || !m.is_dir() || !owned_by_us(&m) || too_open {
        return Err(std::io::Error::other(format!("{}: unsafe after creation", dir.display())));
    }
    Ok(())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[derive(Serialize, Deserialize, PartialEq, Debug)]
    struct Data {
        a: u32,
    }

    fn tmp() -> tempfile::TempDir {
        tempfile::tempdir().unwrap()
    }

    #[test]
    fn roundtrip_and_key_check() {
        let base = tmp();
        let c = Cache::open_in(base.path());
        assert!(c.enabled());
        let dir = base.path().join(format!("vpr-cache-{}", uid()));
        assert_eq!(std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777, 0o700);
        c.put("analysis", "https://github.com/o/r/pull/1", "k1", &Data { a: 7 }, "2026-01-01T00:00:00Z").unwrap();
        let (d, at): (Data, String) = c.get("analysis", "https://github.com/o/r/pull/1", "k1").unwrap();
        assert_eq!((d, at.as_str()), (Data { a: 7 }, "2026-01-01T00:00:00Z"));
        assert!(c.get::<Data>("analysis", "https://github.com/o/r/pull/1", "other-key").is_none());
        assert!(c.get::<Data>("review", "https://github.com/o/r/pull/1", "k1").is_none());
        // overwrite
        c.put("analysis", "https://github.com/o/r/pull/1", "k1", &Data { a: 8 }, "t2").unwrap();
        assert_eq!(c.get::<Data>("analysis", "https://github.com/o/r/pull/1", "k1").unwrap().0.a, 8);
    }

    #[test]
    fn untrusted_content_is_ignored() {
        let base = tmp();
        let c = Cache::open_in(base.path());
        let dir = base.path().join(format!("vpr-cache-{}", uid()));
        let pr = "https://github.com/o/r/pull/1";
        c.put("analysis", pr, "k", &Data { a: 1 }, "t").unwrap();
        let sk = scoped(VPR_VERSION, "k");
        let path = dir.join(file_name("analysis", pr, &sk));
        // garbage
        std::fs::write(&path, b"{not json").unwrap();
        assert!(c.get::<Data>("analysis", pr, "k").is_none());
        // unknown field
        std::fs::write(&path, format!(r#"{{"v":1,"kind":"analysis","key":"{sk}","saved_at":"t","data":{{"a":1}},"extra":1}}"#)).unwrap();
        assert!(c.get::<Data>("analysis", pr, "k").is_none());
        // wrong shape of data
        std::fs::write(&path, format!(r#"{{"v":1,"kind":"analysis","key":"{sk}","saved_at":"t","data":{{"a":"x"}}}}"#)).unwrap();
        assert!(c.get::<Data>("analysis", pr, "k").is_none());
        // wrong version
        std::fs::write(&path, format!(r#"{{"v":2,"kind":"analysis","key":"{sk}","saved_at":"t","data":{{"a":1}}}}"#)).unwrap();
        assert!(c.get::<Data>("analysis", pr, "k").is_none());
        // good again
        std::fs::write(&path, format!(r#"{{"v":1,"kind":"analysis","key":"{sk}","saved_at":"t","data":{{"a":1}}}}"#)).unwrap();
        assert!(c.get::<Data>("analysis", pr, "k").is_some());
        // a group- or world-writable file is not trusted
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o666)).unwrap();
        assert!(c.get::<Data>("analysis", pr, "k").is_none());
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        // oversized
        let f = std::fs::File::create(&path).unwrap();
        f.set_len(MAX_FILE_BYTES + 1).unwrap();
        assert!(c.get::<Data>("analysis", pr, "k").is_none());
    }

    #[test]
    fn symlinks_are_never_followed() {
        let base = tmp();
        let c = Cache::open_in(base.path());
        let dir = base.path().join(format!("vpr-cache-{}", uid()));
        let pr = "https://github.com/o/r/pull/1";
        let outside = base.path().join("outside.json");
        let sk = scoped(VPR_VERSION, "k");
        std::fs::write(&outside, format!(r#"{{"v":1,"kind":"analysis","key":"{sk}","saved_at":"t","data":{{"a":1}}}}"#)).unwrap();
        std::os::unix::fs::symlink(&outside, dir.join(file_name("analysis", pr, &sk))).unwrap();
        assert!(c.get::<Data>("analysis", pr, "k").is_none(), "a symlinked entry is ignored");
        // writing replaces the link itself (rename), never writes through it
        c.put("analysis", pr, "k", &Data { a: 5 }, "t").unwrap();
        assert!(std::fs::read_to_string(&outside).unwrap().contains("\"a\":1"));
        assert_eq!(c.get::<Data>("analysis", pr, "k").unwrap().0.a, 5);
        // a symlinked cache directory switches the cache off
        let base2 = tmp();
        let real = base2.path().join("real");
        std::fs::create_dir(&real).unwrap();
        std::os::unix::fs::symlink(&real, base2.path().join(format!("vpr-cache-{}", uid()))).unwrap();
        assert!(!Cache::open_in(base2.path()).enabled());
    }

    #[test]
    fn foreign_or_open_directories() {
        let base = tmp();
        // a plain file in the way
        std::fs::write(base.path().join(format!("vpr-cache-{}", uid())), b"x").unwrap();
        assert!(!Cache::open_in(base.path()).enabled());
        // an existing directory that is too open gets tightened
        let base = tmp();
        let dir = base.path().join(format!("vpr-cache-{}", uid()));
        std::fs::create_dir(&dir).unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o777)).unwrap();
        assert!(Cache::open_in(base.path()).enabled());
        assert_eq!(std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777, 0o700);
    }

    #[test]
    fn clear_and_prune() {
        let base = tmp();
        let c = Cache::open_in(base.path());
        let (p1, p2) = ("https://github.com/o/r/pull/1", "https://github.com/o/r/pull/2");
        c.put("analysis", p1, "a", &Data { a: 1 }, "t").unwrap();
        c.put("review", p1, "b", &Data { a: 2 }, "t").unwrap();
        c.put("analysis", p2, "c", &Data { a: 3 }, "t").unwrap();
        assert_eq!(c.clear(Some(p1)), 2);
        assert!(c.get::<Data>("analysis", p1, "a").is_none() && c.get::<Data>("analysis", p2, "c").is_some());
        // pull/1 must not match pull/12
        let p12 = "https://github.com/o/r/pull/12";
        c.put("analysis", p12, "d", &Data { a: 4 }, "t").unwrap();
        c.put("analysis", p1, "a", &Data { a: 1 }, "t").unwrap();
        assert_eq!(c.clear(Some(p1)), 1);
        assert!(c.get::<Data>("analysis", p12, "d").is_some());
        // prune by age: nothing is old yet, everything is with a zero max age
        assert_eq!(c.prune(MAX_AGE), 0);
        std::thread::sleep(Duration::from_millis(20));
        assert_eq!(c.prune(Duration::from_millis(1)), 2);
        assert_eq!(c.clear(None), 0);
        assert_eq!(Cache::disabled().clear(None), 0);
        assert!(Cache::disabled().get::<Data>("a", "b", "c").is_none());
    }

    #[test]
    fn entries_of_another_vpr_version_are_never_read() {
        let base = tmp();
        let c = Cache::open_in(base.path());
        let pr = "https://github.com/o/r/pull/1";
        c.put_as("0.0.1", "analysis", pr, "k", &Data { a: 1 }, "t").unwrap();
        assert!(c.get_as::<Data>("0.0.1", "analysis", pr, "k").is_some());
        assert!(c.get::<Data>("analysis", pr, "k").is_none(), "an entry from another version is invisible");
        c.put("analysis", pr, "k", &Data { a: 2 }, "t").unwrap();
        assert_eq!(c.get::<Data>("analysis", pr, "k").unwrap().0.a, 2);
        assert_eq!(c.get_as::<Data>("0.0.1", "analysis", pr, "k").unwrap().0.a, 1, "both live side by side until they age out");
    }
}
