//! App-level settings (nothing to do with one review): `config.toml` in the user's config directory.
//!
//! - Linux and macOS: `$XDG_CONFIG_HOME/vpr/config.toml`, else `~/.config/vpr/config.toml`.
//! - Windows: `%APPDATA%\vpr\config.toml`.
//!
//! The file is never created until a setting is changed. Unknown keys are kept when it is rewritten. A broken file gives one
//! warning on stderr and the defaults (the broken file is moved to `config.toml.broken` before the first rewrite). Writes are
//! atomic (temp file in the same directory, then rename); the directory is created 0700 on Unix.

use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// The settings as the page sees them (`state.config`).
#[derive(Serialize, Clone, Copy, Debug, PartialEq, Eq)]
pub struct Config {
    /// Offer pre-releases (release candidates) as updates.
    pub allow_prereleases: bool,
    /// Look for a newer vpr at startup (`--no-update-check` overrides this for one run).
    pub check_updates: bool,
    /// Dyslexia mode (easy-read): less AI text, plainer words, and a calmer layout. `--easy-read` turns it on for one run.
    pub dyslexia_mode: bool,
}

impl Default for Config {
    fn default() -> Self {
        Config { allow_prereleases: false, check_updates: true, dyslexia_mode: false }
    }
}

/// `POST /api/config` body: only the fields present are changed.
#[derive(Deserialize, Default, Debug, Clone, Copy)]
pub struct ConfigPatch {
    pub allow_prereleases: Option<bool>,
    pub check_updates: Option<bool>,
    pub dyslexia_mode: Option<bool>,
}

fn nonempty(v: Option<std::ffi::OsString>) -> Option<PathBuf> {
    v.filter(|s| !s.is_empty()).map(PathBuf::from)
}

/// Where the file lives, from the environment (`None` when there is no home directory).
pub fn path_from_env(get: impl Fn(&str) -> Option<std::ffi::OsString>) -> Option<PathBuf> {
    let dir = if cfg!(windows) {
        nonempty(get("APPDATA"))?
    } else {
        // XDG: a relative XDG_CONFIG_HOME is invalid and ignored.
        match nonempty(get("XDG_CONFIG_HOME")).filter(|p| p.is_absolute()) {
            Some(x) => x,
            None => nonempty(get("HOME"))?.join(".config"),
        }
    };
    Some(dir.join("vpr").join("config.toml"))
}

pub struct Store {
    path: Option<PathBuf>,
    inner: Mutex<Inner>,
}

struct Inner {
    /// The whole file, so keys vpr does not know survive a rewrite.
    table: toml::Table,
    cfg: Config,
    /// The file existed but could not be used.
    broken: bool,
}

fn read_bool(t: &toml::Table, key: &str, default: bool, warn: &mut Vec<String>) -> bool {
    match t.get(key) {
        None => default,
        Some(toml::Value::Boolean(b)) => *b,
        Some(_) => {
            warn.push(format!("`{key}` must be true or false; using {default}"));
            default
        }
    }
}

fn config_of(t: &toml::Table, warn: &mut Vec<String>) -> Config {
    let d = Config::default();
    Config { allow_prereleases: read_bool(t, "allow_prereleases", d.allow_prereleases, warn), check_updates: read_bool(t, "check_updates", d.check_updates, warn),
        dyslexia_mode: read_bool(t, "dyslexia_mode", d.dyslexia_mode, warn),
    }
}

impl Store {
    /// Read the file at `path` (missing = defaults, silently). Warnings go to stderr.
    pub fn load(path: Option<PathBuf>) -> Store {
        let mut inner = Inner { table: toml::Table::new(), cfg: Config::default(), broken: false };
        if let Some(p) = &path {
            match std::fs::read_to_string(p) {
                Ok(text) => match text.parse::<toml::Table>() {
                    Ok(t) => {
                        let mut warn = Vec::new();
                        inner.cfg = config_of(&t, &mut warn);
                        inner.table = t;
                        for w in warn {
                            eprintln!("vpr: warning: {}: {w}", p.display());
                        }
                    }
                    Err(e) => {
                        inner.broken = true;
                        let why = e.message().lines().next().unwrap_or("syntax error").to_string();
                        eprintln!("vpr: warning: cannot read {} ({why}); using the defaults", p.display());
                    }
                },
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => {
                    inner.broken = true;
                    eprintln!("vpr: warning: cannot read {} ({e}); using the defaults", p.display());
                }
            }
        }
        Store { path, inner: Mutex::new(inner) }
    }

    /// Where the settings file is (or will be written); `None` when there is no config directory.
    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    pub fn get(&self) -> Config {
        self.inner.lock().cfg
    }

    /// Apply `patch` and write the file. On a write error nothing changes in memory.
    pub fn set(&self, patch: ConfigPatch) -> Result<Config, String> {
        let mut g = self.inner.lock();
        let mut cfg = g.cfg;
        if let Some(v) = patch.allow_prereleases {
            cfg.allow_prereleases = v;
        }
        if let Some(v) = patch.check_updates {
            cfg.check_updates = v;
        }
        if let Some(v) = patch.dyslexia_mode {
            cfg.dyslexia_mode = v;
        }
        if cfg == g.cfg {
            return Ok(cfg);
        }
        let Some(path) = &self.path else { return Err("no config directory (HOME is not set)".into()) };
        let mut table = if g.broken { toml::Table::new() } else { g.table.clone() };
        table.insert("allow_prereleases".into(), cfg.allow_prereleases.into());
        table.insert("check_updates".into(), cfg.check_updates.into());
        table.insert("dyslexia_mode".into(), cfg.dyslexia_mode.into());
        if g.broken {
            // Keep what the user wrote: the file is about to be replaced.
            let _ = std::fs::rename(path, path.with_extension("toml.broken"));
        }
        write_atomic(path, &toml::to_string_pretty(&table).map_err(|e| e.to_string())?).map_err(|e| format!("could not write {}: {e}", path.display()))?;
        g.table = table;
        g.cfg = cfg;
        g.broken = false;
        Ok(cfg)
    }
}

fn write_atomic(path: &Path, text: &str) -> std::io::Result<()> {
    use std::io::Write as _;
    let dir = path.parent().filter(|d| !d.as_os_str().is_empty()).ok_or_else(|| std::io::Error::other("no parent directory"))?;
    if !dir.exists() {
        let mut b = std::fs::DirBuilder::new();
        b.recursive(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt as _;
            b.mode(0o700);
        }
        b.create(dir)?;
    }
    let mut tmp = tempfile::Builder::new().prefix(".config-").suffix(".tmp").tempfile_in(dir)?;
    tmp.write_all(text.as_bytes())?;
    tmp.as_file().sync_all()?;
    tmp.persist(path).map_err(|e| e.error)?;
    Ok(())
}

static GLOBAL: OnceLock<Store> = OnceLock::new();

/// The process-wide settings, loaded on first use. Test builds use a throw-away file, never the real one.
pub fn global() -> &'static Store {
    GLOBAL.get_or_init(|| {
        #[cfg(test)]
        {
            let dir = std::env::temp_dir().join(format!("vpr-test-config-{}", std::process::id()));
            Store::load(Some(dir.join("vpr").join("config.toml")))
        }
        #[cfg(not(test))]
        Store::load(path_from_env(|k| std::env::var_os(k)))
    })
}

static EASY_READ_FLAG: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// `--easy-read`: dyslexia mode for this run only (never written to the file).
pub fn force_easy_read() {
    EASY_READ_FLAG.store(true, std::sync::atomic::Ordering::Relaxed);
}

/// The settings in effect: the file's, with `--easy-read` applied.
pub fn current() -> Config {
    let mut c = global().get();
    c.dyslexia_mode |= EASY_READ_FLAG.load(std::sync::atomic::Ordering::Relaxed);
    c
}

/// Is dyslexia mode on right now?
pub fn easy_read() -> bool {
    current().dyslexia_mode
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store_in(dir: &Path) -> Store {
        Store::load(Some(dir.join("vpr").join("config.toml")))
    }

    #[test]
    fn paths_follow_xdg_then_home() {
        let env = |pairs: &'static [(&'static str, &'static str)]| {
            move |k: &str| pairs.iter().find(|(n, _)| *n == k).map(|(_, v)| std::ffi::OsString::from(v))
        };
        if cfg!(windows) {
            assert!(path_from_env(env(&[("APPDATA", "C:\\Users\\a\\AppData\\Roaming")])).unwrap().ends_with("vpr/config.toml"));
        } else {
            assert_eq!(path_from_env(env(&[("XDG_CONFIG_HOME", "/x/cfg"), ("HOME", "/h")])).unwrap(), PathBuf::from("/x/cfg/vpr/config.toml"));
            assert_eq!(path_from_env(env(&[("HOME", "/h")])).unwrap(), PathBuf::from("/h/.config/vpr/config.toml"));
            assert_eq!(path_from_env(env(&[("XDG_CONFIG_HOME", ""), ("HOME", "/h")])).unwrap(), PathBuf::from("/h/.config/vpr/config.toml"));
            assert_eq!(path_from_env(env(&[("XDG_CONFIG_HOME", "relative"), ("HOME", "/h")])).unwrap(), PathBuf::from("/h/.config/vpr/config.toml"));
            assert!(path_from_env(env(&[])).is_none());
        }
    }

    #[test]
    fn nothing_is_created_until_a_setting_changes_and_unknown_keys_survive() {
        let d = tempfile::tempdir().unwrap();
        let s = store_in(d.path());
        assert_eq!(s.get(), Config { allow_prereleases: false, check_updates: true, dyslexia_mode: false });
        assert!(!d.path().join("vpr").exists(), "reading creates nothing");
        // setting a value to what it already is writes nothing either
        s.set(ConfigPatch { check_updates: Some(true), ..Default::default() }).unwrap();
        assert!(!d.path().join("vpr").exists());
        let c = s.set(ConfigPatch { allow_prereleases: Some(true), ..Default::default() }).unwrap();
        assert!(c.allow_prereleases && c.check_updates);
        let file = d.path().join("vpr").join("config.toml");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            assert_eq!(std::fs::metadata(file.parent().unwrap()).unwrap().permissions().mode() & 0o777, 0o700);
        }
        // round trip, with a key vpr does not know
        std::fs::write(&file, "future_setting = \"keep me\"\nallow_prereleases = true\n").unwrap();
        let s2 = store_in(d.path());
        assert!(s2.get().allow_prereleases);
        s2.set(ConfigPatch { check_updates: Some(false), ..Default::default() }).unwrap();
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(text.contains("future_setting") && text.contains("keep me"), "{text}");
        let s3 = store_in(d.path());
        assert_eq!(s3.get(), Config { allow_prereleases: true, check_updates: false, dyslexia_mode: false });
        // no temp files are left behind
        let left: Vec<_> = std::fs::read_dir(file.parent().unwrap()).unwrap().flatten().map(|e| e.file_name()).collect();
        assert_eq!(left.len(), 1, "{left:?}");
    }

    #[test]
    fn dyslexia_mode_round_trips_and_defaults_off() {
        let d = tempfile::tempdir().unwrap();
        let s = store_in(d.path());
        assert!(!s.get().dyslexia_mode);
        let c = s.set(ConfigPatch { dyslexia_mode: Some(true), ..Default::default() }).unwrap();
        assert!(c.dyslexia_mode && c.check_updates && !c.allow_prereleases);
        let file = d.path().join("vpr").join("config.toml");
        assert!(std::fs::read_to_string(&file).unwrap().contains("dyslexia_mode = true"));
        assert!(store_in(d.path()).get().dyslexia_mode);
        store_in(d.path()).set(ConfigPatch { dyslexia_mode: Some(false), ..Default::default() }).unwrap();
        assert!(!store_in(d.path()).get().dyslexia_mode);
        // a wrong type falls back to off
        std::fs::write(&file, "dyslexia_mode = \"yes\"\n").unwrap();
        assert!(!store_in(d.path()).get().dyslexia_mode);
    }

    #[test]
    fn a_broken_file_gives_defaults_and_is_kept_aside_when_replaced() {
        let d = tempfile::tempdir().unwrap();
        let dir = d.path().join("vpr");
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("config.toml");
        std::fs::write(&file, "allow_prereleases = [oops").unwrap();
        let s = store_in(d.path());
        assert_eq!(s.get(), Config::default());
        s.set(ConfigPatch { allow_prereleases: Some(true), ..Default::default() }).unwrap();
        assert!(store_in(d.path()).get().allow_prereleases);
        assert_eq!(std::fs::read_to_string(dir.join("config.toml.broken")).unwrap(), "allow_prereleases = [oops");
        // a value of the wrong type falls back to the default for that key only
        std::fs::write(&file, "allow_prereleases = \"yes\"\ncheck_updates = false\n").unwrap();
        assert_eq!(store_in(d.path()).get(), Config { allow_prereleases: false, check_updates: false, dyslexia_mode: false });
    }

    #[test]
    fn no_home_means_defaults_and_a_clear_error_on_write() {
        let s = Store::load(None);
        assert_eq!(s.get(), Config::default());
        assert!(s.set(ConfigPatch { check_updates: Some(false), ..Default::default() }).is_err());
        assert!(s.get().check_updates, "a failed write changes nothing");
    }
}
