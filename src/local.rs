//! Local checkout detection (read-only git) and "open in editor".
//!
//! Detection only runs a handful of read-only git commands inside the directory given with `--repo` (no fetch, no writes):
//! `rev-parse --show-toplevel`, `config --get-regexp remote\..*\.url`, `cat-file -e <sha>^{commit}`, `rev-parse HEAD`,
//! `symbolic-ref --short -q HEAD`. Launching an editor never goes through a shell: the command template is split into
//! argv elements once, and only `{path}`, `{line}` and `{root}` are substituted inside single elements.

use crate::model::{EditorInfo, LocalCheckout};
use crate::url::PrRef;
use std::path::{Path, PathBuf};
use std::process::Stdio;

/// `owner/repo` (lowercase) of a git remote URL on github.com or bitbucket.org, with the provider name.
pub fn parse_remote(url: &str) -> Option<(&'static str, String)> {
    let u = url.trim();
    let (host, path) = if let Some(rest) = u.strip_prefix("git@") {
        // git@github.com:owner/repo.git
        let (h, p) = rest.split_once(':')?;
        (h.to_string(), p.to_string())
    } else {
        let rest = u.split_once("://").map(|(_, r)| r)?;
        let (authority, p) = rest.split_once('/')?;
        let host = authority.rsplit('@').next()?.split(':').next()?.to_string();
        (host, p.to_string())
    };
    let provider = match host.to_ascii_lowercase().trim_start_matches("www.") {
        "github.com" => "github",
        "bitbucket.org" => "bitbucket",
        _ => return None,
    };
    let path = path.trim_matches('/').trim_end_matches(".git");
    let mut it = path.split('/');
    let (o, r) = (it.next()?, it.next()?);
    if it.next().is_some() || o.is_empty() || r.is_empty() {
        return None;
    }
    Some((provider, format!("{o}/{r}").to_ascii_lowercase()))
}

/// Does one of `remotes` (name, url) point at the PR's repository or at the repository holding its head (a fork)?
/// Returns the matching remote's name.
pub fn match_remote(remotes: &[(String, String)], r: &PrRef, head_repo: &str) -> Option<String> {
    let want_provider = r.provider();
    let base = r.repo_slug().to_ascii_lowercase();
    let head = head_repo.to_ascii_lowercase();
    remotes
        .iter()
        .find(|(_, url)| parse_remote(url).is_some_and(|(p, slug)| p == want_provider && (slug == base || (!head.is_empty() && slug == head))))
        .map(|(n, _)| n.clone())
}

fn git(root: &Path, args: &[&str]) -> Option<String> {
    let out = std::process::Command::new("git")
        .args(["-c", "core.fsmonitor=false", "-C"])
        .arg(root)
        .args(args)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// Parse `git config --get-regexp ^remote\..*\.url$` output lines (`remote.origin.url git@...`).
pub fn parse_remote_config(out: &str) -> Vec<(String, String)> {
    out.lines()
        .filter_map(|l| {
            let (k, v) = l.split_once(' ')?;
            let name = k.strip_prefix("remote.")?.strip_suffix(".url")?;
            Some((name.to_string(), v.trim().to_string()))
        })
        .collect()
}

pub fn same_commit(a: &str, b: &str) -> bool {
    let (a, b) = (a.to_ascii_lowercase(), b.to_ascii_lowercase());
    a.len() >= 7 && b.len() >= 7 && (a.starts_with(&b) || b.starts_with(&a))
}

/// Inspect the checkout at `repo` (read-only). Never fails: problems end up in `reason`.
pub fn detect(repo: &Path, r: &PrRef, head_repo: &str, head_sha: &str) -> LocalCheckout {
    let mut lc = LocalCheckout::default();
    let Some(top) = git(repo, &["rev-parse", "--show-toplevel"]) else {
        lc.reason = Some(format!("{} is not inside a git checkout", repo.display()));
        return lc;
    };
    let root = std::fs::canonicalize(&top).unwrap_or_else(|_| PathBuf::from(&top));
    lc.path = Some(root.to_string_lossy().to_string());
    let remotes = git(&root, &["config", "--get-regexp", r"^remote\..*\.url$"]).map(|o| parse_remote_config(&o)).unwrap_or_default();
    lc.remote = match_remote(&remotes, r, head_repo);
    lc.matches = lc.remote.is_some();
    if !lc.matches {
        lc.reason = Some(format!("no remote of this checkout points at {}{}", r.repo_slug(), if head_repo.is_empty() { String::new() } else { format!(" or {head_repo}") }));
    }
    lc.branch = git(&root, &["symbolic-ref", "--short", "-q", "HEAD"]).filter(|b| !b.is_empty());
    if crate::provider::is_hex_sha(head_sha) {
        lc.head_present = git(&root, &["cat-file", "-e", &format!("{head_sha}^{{commit}}")]).is_some();
        lc.head_at_commit = git(&root, &["rev-parse", "HEAD"]).is_some_and(|h| same_commit(&h, head_sha));
    }
    lc
}

// ------------------------------------------------------------------ editors

/// A resolved editor: a display name and an argv template (`{path}`, `{line}`, `{root}`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Editor {
    pub name: String,
    pub template: Vec<String>,
}

fn t(parts: &[&str]) -> Vec<String> {
    parts.iter().map(|s| s.to_string()).collect()
}

const JETBRAINS: &[&str] = &["idea", "webstorm", "pycharm", "goland", "rustrover", "clion", "phpstorm", "rubymine", "rider", "datagrip"];

/// Built-in editor by name (case-insensitive).
pub fn builtin(name: &str) -> Option<Editor> {
    let n = name.trim().to_ascii_lowercase();
    let (display, template) = match n.as_str() {
        "vscode" | "code" | "vs-code" => ("VS Code", t(&["code", "-g", "{path}:{line}"])),
        "vscodium" | "codium" => ("VSCodium", t(&["codium", "-g", "{path}:{line}"])),
        "cursor" => ("Cursor", t(&["cursor", "-g", "{path}:{line}"])),
        "windsurf" => ("Windsurf", t(&["windsurf", "-g", "{path}:{line}"])),
        "zed" => ("Zed", t(&["zed", "{path}:{line}"])),
        "sublime" | "subl" => ("Sublime Text", t(&["subl", "{path}:{line}"])),
        "emacs" | "emacsclient" => ("Emacs", t(&["emacsclient", "-n", "+{line}", "{path}"])),
        "jetbrains" => ("JetBrains", t(&["idea", "--line", "{line}", "{path}"])),
        other if JETBRAINS.contains(&other) => (other, t(&[other, "--line", "{line}", "{path}"])),
        _ => return None,
    };
    Some(Editor { name: display.to_string(), template })
}

/// Split a custom template on whitespace into argv elements (no shell, no quoting: use a wrapper script for anything fancy).
pub fn custom(template: &str) -> Option<Editor> {
    let argv: Vec<String> = template.split_whitespace().map(String::from).collect();
    let prog = argv.first()?.clone();
    if !argv.iter().any(|a| a.contains("{path}")) {
        return None;
    }
    let name = Path::new(&prog).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or(prog);
    Some(Editor { name, template: argv })
}

fn on_path(bin: &str) -> bool {
    crate::ai::on_path(bin)
}

/// Resolve `--editor` / `VPR_EDITOR`: a built-in name, else a command template, else auto-detect (`$VISUAL`/`$EDITOR` when it is
/// a known GUI editor, then the first installed of code, cursor, zed, subl, a JetBrains launcher).
pub fn resolve_editor(spec: Option<&str>) -> Option<Editor> {
    if let Some(spec) = spec.map(str::trim).filter(|s| !s.is_empty()) {
        return builtin(spec).or_else(|| custom(spec));
    }
    for var in ["VISUAL", "EDITOR"] {
        if let Some(e) = std::env::var(var).ok().and_then(|v| {
            let first = v.split_whitespace().next()?.to_string();
            let base = Path::new(&first).file_name()?.to_string_lossy().to_string();
            builtin(&base)
        }) {
            if on_path(&e.template[0]) {
                return Some(e);
            }
        }
    }
    ["code", "cursor", "zed", "subl", "codium", "windsurf", "idea", "webstorm", "pycharm", "goland", "rustrover", "clion"].iter().find(|b| on_path(b)).and_then(|b| builtin(b))
}

pub fn editor_info(e: &Option<Editor>) -> Option<EditorInfo> {
    e.as_ref().map(|e| EditorInfo { name: e.name.clone(), available: on_path(&e.template[0]) || Path::new(&e.template[0]).is_file() })
}

/// JetBrains launchers differ by product: pick one that matches the file type when `jetbrains` was asked for.
fn jetbrains_for(path: &str) -> Vec<&'static str> {
    let ext = path.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    let first: &[&str] = match ext.as_str() {
        "rs" => &["rustrover", "clion"],
        "py" => &["pycharm"],
        "go" => &["goland"],
        "js" | "ts" | "tsx" | "jsx" | "vue" => &["webstorm"],
        "php" => &["phpstorm"],
        "rb" => &["rubymine"],
        "cs" => &["rider"],
        "c" | "cc" | "cpp" | "h" | "hpp" => &["clion"],
        _ => &[],
    };
    first.iter().chain(JETBRAINS.iter()).copied().collect()
}

/// The argv to run for `editor` opening `file` (absolute, canonical) at `line` inside `root`. Each template element becomes
/// exactly one argument; the values never reach a shell.
pub fn argv_for(editor: &Editor, root: &Path, file: &Path, line: u32) -> Vec<String> {
    let mut argv: Vec<String> = editor
        .template
        .iter()
        .map(|a| a.replace("{path}", &file.to_string_lossy()).replace("{line}", &line.max(1).to_string()).replace("{root}", &root.to_string_lossy()))
        .collect();
    if editor.name == "JetBrains" {
        if let Some(bin) = jetbrains_for(&file.to_string_lossy()).into_iter().find(|b| on_path(b)) {
            argv[0] = bin.to_string();
        }
    }
    argv
}

#[derive(Debug, PartialEq, Eq)]
pub enum PathError {
    /// Not a safe relative path, or it escapes the checkout.
    Invalid(String),
    /// Safe, but there is no such file in the checkout.
    Missing(String),
}

/// Resolve `rel` (a repository path) inside the checkout `root`: it must be a safe relative path, and after canonicalisation
/// (symlinks resolved) a regular file below the canonical root.
pub fn resolve_in_checkout(root: &Path, rel: &str) -> Result<PathBuf, PathError> {
    crate::provider::check_repo_path(rel).map_err(|e| PathError::Invalid(e.to_string()))?;
    let root = std::fs::canonicalize(root).map_err(|e| PathError::Invalid(format!("checkout root: {e}")))?;
    let full = std::fs::canonicalize(root.join(rel)).map_err(|_| PathError::Missing(rel.to_string()))?;
    if !full.starts_with(&root) {
        return Err(PathError::Invalid(format!("{rel} resolves outside the checkout")));
    }
    if !full.is_file() {
        return Err(PathError::Missing(rel.to_string()));
    }
    Ok(full)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gh() -> PrRef {
        PrRef::GitHub { owner: "Owner".into(), repo: "Repo".into(), number: 1 }
    }

    #[test]
    fn remote_urls() {
        for (u, want) in [
            ("https://github.com/Owner/Repo.git", Some(("github", "owner/repo"))),
            ("git@github.com:owner/repo.git", Some(("github", "owner/repo"))),
            ("ssh://git@github.com/owner/repo", Some(("github", "owner/repo"))),
            ("https://user:tok@github.com:443/owner/repo/", Some(("github", "owner/repo"))),
            ("https://bitbucket.org/ws/repo.git", Some(("bitbucket", "ws/repo"))),
            ("git@bitbucket.org:ws/repo.git", Some(("bitbucket", "ws/repo"))),
            ("https://gitlab.com/o/r", None),
            ("https://github.com/owner", None),
            ("https://github.com/a/b/c", None),
            ("/local/path", None),
        ] {
            assert_eq!(parse_remote(u), want.map(|(p, s)| (p, s.to_string())), "{u}");
        }
    }

    #[test]
    fn remote_matching_includes_forks() {
        let remotes = vec![("origin".to_string(), "git@github.com:me/repo.git".to_string()), ("upstream".to_string(), "https://github.com/owner/repo".to_string())];
        assert_eq!(match_remote(&remotes, &gh(), "").as_deref(), Some("upstream"));
        // a fork PR: the head repo is the user's fork, which is the origin remote
        let only_fork = vec![("origin".to_string(), "git@github.com:me/repo.git".to_string())];
        assert_eq!(match_remote(&only_fork, &gh(), "").as_deref(), None);
        assert_eq!(match_remote(&only_fork, &gh(), "me/Repo").as_deref(), Some("origin"));
        // another provider's repository of the same name never matches
        let bb = vec![("origin".to_string(), "https://bitbucket.org/owner/repo.git".to_string())];
        assert_eq!(match_remote(&bb, &gh(), ""), None);
        assert_eq!(parse_remote_config("remote.origin.url git@github.com:a/b.git\nremote.x.pushurl y\nremote.up.url https://github.com/c/d"), vec![("origin".into(), "git@github.com:a/b.git".into()), ("up".into(), "https://github.com/c/d".into())]);
        assert!(same_commit("abcdef1234", "abcdef1") && !same_commit("abcdef1", "abcdef2") && !same_commit("abc", "abc"));
    }

    #[test]
    fn detects_a_real_checkout_read_only() {
        let dir = tempfile::tempdir().unwrap();
        let run = |args: &[&str]| {
            let ok = std::process::Command::new("git").args(args).current_dir(dir.path()).env("GIT_AUTHOR_NAME", "t").env("GIT_AUTHOR_EMAIL", "t@t").env("GIT_COMMITTER_NAME", "t").env("GIT_COMMITTER_EMAIL", "t@t").output().unwrap();
            assert!(ok.status.success(), "{args:?}: {}", String::from_utf8_lossy(&ok.stderr));
            String::from_utf8_lossy(&ok.stdout).trim().to_string()
        };
        run(&["init", "-q", "-b", "main"]);
        run(&["remote", "add", "origin", "git@github.com:owner/repo.git"]);
        std::fs::write(dir.path().join("a.txt"), "x").unwrap();
        run(&["add", "."]);
        run(&["-c", "commit.gpgsign=false", "commit", "-q", "-m", "m"]);
        let sha = run(&["rev-parse", "HEAD"]);
        let lc = detect(dir.path(), &gh(), "", &sha);
        assert!(lc.matches && lc.head_present && lc.head_at_commit, "{lc:?}");
        assert_eq!((lc.remote.as_deref(), lc.branch.as_deref()), (Some("origin"), Some("main")));
        // an unknown commit is not present; HEAD is elsewhere
        let lc = detect(dir.path(), &gh(), "", "0123456789abcdef0123456789abcdef01234567");
        assert!(lc.matches && !lc.head_present && !lc.head_at_commit);
        // another repository
        let other = PrRef::GitHub { owner: "x".into(), repo: "y".into(), number: 2 };
        let lc = detect(dir.path(), &other, "", &sha);
        assert!(!lc.matches && lc.reason.as_deref().unwrap().contains("x/y"));
        // not a checkout
        let plain = tempfile::tempdir().unwrap();
        let lc = detect(plain.path(), &gh(), "", &sha);
        assert!(lc.path.is_none() && !lc.matches && lc.reason.is_some());
    }

    #[test]
    fn editors_resolve_and_build_argv_without_a_shell() {
        let e = builtin("VSCode").unwrap();
        assert_eq!(e.name, "VS Code");
        let root = Path::new("/r");
        assert_eq!(argv_for(&e, root, Path::new("/r/a b;rm -rf.rs"), 12), vec!["code", "-g", "/r/a b;rm -rf.rs:12"]);
        assert_eq!(argv_for(&builtin("zed").unwrap(), root, Path::new("/r/x.rs"), 0), vec!["zed", "/r/x.rs:1"]);
        assert_eq!(argv_for(&builtin("cursor").unwrap(), root, Path::new("/r/x"), 3)[1], "-g");
        let c = custom("myed --root {root} --goto {path}:{line}").unwrap();
        assert_eq!(c.name, "myed");
        assert_eq!(argv_for(&c, root, Path::new("/r/f"), 9), vec!["myed", "--root", "/r", "--goto", "/r/f:9"]);
        // a template without {path} is refused; nothing resolves to a shell
        assert!(custom("myed --goto").is_none() && custom("   ").is_none());
        assert!(resolve_editor(Some("sh -c {path}")).is_some_and(|e| e.template[0] == "sh"), "custom templates are the user's own command line");
        assert!(builtin("jetbrains").is_some() && builtin("rustrover").is_some() && builtin("nope").is_none());
        assert_eq!(jetbrains_for("src/a.rs")[0], "rustrover");
        let info = editor_info(&Some(builtin("zed").unwrap())).unwrap();
        assert_eq!(info.name, "Zed");
        assert!(editor_info(&None).is_none());
    }

    #[test]
    fn paths_must_stay_inside_the_checkout() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(root.join("src/a.rs"), "x").unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::fs::write(outside.path().join("secret"), "s").unwrap();
        std::os::unix::fs::symlink(outside.path().join("secret"), root.join("link")).unwrap();
        std::os::unix::fs::symlink(outside.path(), root.join("dirlink")).unwrap();
        let canon = std::fs::canonicalize(root).unwrap();
        assert_eq!(resolve_in_checkout(root, "src/a.rs").unwrap(), canon.join("src/a.rs"));
        for bad in ["../x", "/etc/passwd", "src/../../x", "a\\b", "", "src//a.rs"] {
            assert!(matches!(resolve_in_checkout(root, bad), Err(PathError::Invalid(_))), "{bad}");
        }
        assert!(matches!(resolve_in_checkout(root, "link"), Err(PathError::Invalid(_))), "symlink out of the checkout");
        assert!(matches!(resolve_in_checkout(root, "dirlink/secret"), Err(PathError::Invalid(_))));
        assert!(matches!(resolve_in_checkout(root, "src/missing.rs"), Err(PathError::Missing(_))));
        assert!(matches!(resolve_in_checkout(root, "src"), Err(PathError::Missing(_))), "a directory is not a file");
    }
}
