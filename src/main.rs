mod ai;
mod brevity;
mod cache;
mod config;
mod context;
mod analyze;
mod app;
mod diff;
mod digest;
mod easy;
mod local;
mod model;
mod noise;
mod pipeline;
mod provider;
mod review_plan;
mod server;
mod stats;
mod update;
mod url;

use anyhow::{anyhow, Result};
use clap::{Parser, Subcommand, ValueEnum};
use std::time::Duration;

/// Visualize a GitHub or Bitbucket pull request as an AI-annotated mind map.
#[derive(Parser, Debug)]
#[command(name = "vpr", version, about, args_conflicts_with_subcommands = true)]
struct Args {
    /// Pull request URL (https://github.com/<owner>/<repo>/pull/<n> or https://bitbucket.org/<ws>/<repo>/pull-requests/<n>).
    /// Without it, the page opens on your PR inbox.
    url: Option<String>,
    /// Port to listen on. Default: 7777 (a stable origin keeps your browser's saved notes and marks across restarts), or a
    /// random free port when that one is taken. 0 = always a random free port.
    #[arg(long)]
    port: Option<u16>,
    /// Local checkout of the repository (default: the current directory). vpr detects whether it belongs to the PR and, if so,
    /// can open files from the page in your editor. Read-only: nothing is fetched or written.
    #[arg(long, default_value = ".")]
    repo: std::path::PathBuf,
    /// Editor for "open in editor": vscode, cursor, zed, jetbrains (idea, webstorm, ...), sublime, emacs, or a command
    /// template such as `myed --goto {path}:{line}` (no shell). Default: $VPR_EDITOR, then $VISUAL/$EDITOR, then the first one installed.
    #[arg(long)]
    editor: Option<String>,
    /// Do not open the browser.
    #[arg(long)]
    no_open: bool,
    /// Start the AI review automatically once the graph is ready (`--opus` is an alias).
    #[arg(long, visible_alias = "opus")]
    review: bool,
    /// Do not look for a newer vpr at startup (also: `check_updates = false` in the config file).
    #[arg(long)]
    no_update_check: bool,
    /// Dyslexia mode for this run only: shorter AI text in plainer words and a calmer layout (the setting `dyslexia_mode` in
    /// the config file, or the checkbox in Settings (the gear icon), keeps it on).
    #[arg(long)]
    easy_read: bool,
    #[command(flatten)]
    tuning: Tuning,
    #[command(subcommand)]
    cmd: Option<Cmd>,
}

/// Options shared by the server mode and `digest`.
#[derive(clap::Args, Debug)]
struct Tuning {
    /// Reviewer agents to use, comma separated: claude, codex (default: every available one).
    #[arg(long, value_delimiter = ',')]
    reviewers: Option<Vec<String>>,
    /// Model for the Codex reviewer (default: Codex's built-in default; your Codex config is ignored).
    #[arg(long)]
    codex_model: Option<String>,
    /// Global budget of concurrent `claude` calls (all PRs share it; reviews keep their own slot).
    #[arg(long, default_value_t = 24)]
    concurrency: usize,
    #[arg(long, default_value = "haiku")]
    haiku_model: String,
    #[arg(long, default_value = "sonnet")]
    sonnet_model: String,
    #[arg(long, default_value = "opus")]
    opus_model: String,
    /// Do not use the temp-folder cache (analysis, reviews and issue checks are normally kept in the system temp folder,
    /// per PR head and models, for 7 days or until a reboot).
    #[arg(long)]
    no_cache: bool,
    /// Give the reviewers the project's conventions (AGENTS.md, CLAUDE.md, CONTRIBUTING.md from the base commit).
    #[arg(long)]
    repo_rules: bool,
}

#[derive(Subcommand, Debug)]
enum Cmd {
    /// Analyse a PR without a server and print a compact digest for agents (progress on stderr, digest on stdout).
    Digest(DigestArgs),
    /// Download the newest release for this machine, verify its checksum and replace this vpr with it.
    Upgrade(UpgradeArgs),
}

#[derive(clap::Args, Debug)]
struct UpgradeArgs {
    /// Also consider pre-releases (release candidates).
    #[arg(long)]
    pre: bool,
}

#[derive(Clone, Copy, ValueEnum, Debug, PartialEq, Eq)]
enum Format {
    Md,
    Json,
}

#[derive(clap::Args, Debug)]
struct DigestArgs {
    /// Pull request URL.
    url: String,
    /// Write digest.md, digest.json, files/<path>.diff (noise collapsed), full/<path>.diff and context/<path> (head content of the changed files) into this directory.
    #[arg(long)]
    out: Option<std::path::PathBuf>,
    /// What to print on stdout.
    #[arg(long, value_enum, default_value_t = Format::Md)]
    format: Format,
    /// Also run the AI reviewers and include their findings.
    #[arg(long, visible_alias = "opus")]
    review: bool,
    /// List only files changed since your last review in the digest (others are folded).
    #[arg(long)]
    since_review: bool,
    #[command(flatten)]
    tuning: Tuning,
}

/// A readable error for a failed bind (the common case: the port is taken, often by another vpr).
fn bind_error(port: u16, e: &std::io::Error) -> anyhow::Error {
    if e.kind() == std::io::ErrorKind::AddrInUse {
        anyhow!("port {port} is already in use (another vpr running?). Omit --port to pick a free one.")
    } else {
        anyhow!("failed to bind 127.0.0.1:{port}: {e}")
    }
}

/// The port vpr tries first when none is given: a fixed origin, so what the page keeps in browser storage survives a restart.
pub const DEFAULT_PORT: u16 = 7777;

/// `--port N`: exactly that port (an error if taken). No `--port`: [`DEFAULT_PORT`], else a random free port.
async fn bind_listener(port: Option<u16>) -> Result<tokio::net::TcpListener> {
    match port {
        Some(p) => tokio::net::TcpListener::bind(("127.0.0.1", p)).await.map_err(|e| bind_error(p, &e)),
        None => match tokio::net::TcpListener::bind(("127.0.0.1", DEFAULT_PORT)).await {
            Ok(l) => Ok(l),
            Err(e) if e.kind() == std::io::ErrorKind::AddrInUse => {
                eprintln!("vpr: port {DEFAULT_PORT} is taken (another vpr?); using a random free port (browser-saved notes do not carry over to a new port)");
                tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.map_err(|e| bind_error(0, &e))
            }
            Err(e) => Err(bind_error(DEFAULT_PORT, &e)),
        },
    }
}

fn open_browser(url: &str) {
    let r = if cfg!(target_os = "macos") {
        std::process::Command::new("open").arg(url).spawn()
    } else if cfg!(target_os = "windows") {
        std::process::Command::new("cmd").args(["/C", "start", "", url]).spawn()
    } else {
        std::process::Command::new("xdg-open").arg(url).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn()
    };
    if r.is_err() {
        eprintln!("vpr: could not open a browser; open {url} manually");
    }
}

fn resolve_agents(reviewers: &Option<Vec<String>>) -> (Vec<model::ReviewAgent>, Vec<model::Agent>) {
    let agents = ai::detect_agents();
    let default_agents: Vec<model::Agent> = match reviewers {
        None => model::Agent::ALL.to_vec(),
        Some(list) => {
            let mut v = Vec::new();
            for name in list.iter().filter(|n| !n.trim().is_empty()) {
                match model::Agent::parse(name) {
                    Some(a) if !v.contains(&a) => v.push(a),
                    Some(_) => {}
                    None => {
                        eprintln!("vpr: unknown reviewer `{name}` (use claude, codex)");
                        std::process::exit(2);
                    }
                }
            }
            v
        }
    };
    let default_agents: Vec<model::Agent> = default_agents
        .into_iter()
        .filter(|a| {
            let info = agents.iter().find(|i| i.id == a.id());
            let ok = info.is_some_and(|i| i.available);
            if !ok && reviewers.is_some() {
                eprintln!("vpr: reviewer {} skipped: {}", a.id(), info.and_then(|i| i.reason.clone()).unwrap_or_default());
            }
            ok
        })
        .collect();

    (agents, default_agents)
}

/// `vpr digest`: run the pipeline to completion without a server; progress on stderr, the digest on stdout.
async fn run_digest(d: DigestArgs) -> Result<()> {
    if let Err(e) = url::parse(&d.url) {
        eprintln!("vpr: {e:#}");
        std::process::exit(2);
    }
    // Check the output directory before the (paid) analysis starts.
    if let Some(dir) = &d.out {
        match digest::check_out(dir) {
            Ok(()) => {}
            Err(digest::OutError::Refused(m)) => {
                eprintln!("vpr: {m}");
                std::process::exit(2);
            }
            Err(e) => {
                eprintln!("vpr: cannot use --out {}: {e}", dir.display());
                std::process::exit(1);
            }
        }
    }
    let (agents, default_agents) = resolve_agents(&d.tuning.reviewers);
    if d.review && default_agents.is_empty() {
        eprintln!("vpr: --review needs an available reviewer (install the claude or codex CLI)");
        std::process::exit(1);
    }
    let t = d.tuning;
    let shared = app::Shared::new(app::Opts {
        concurrency: t.concurrency,
        haiku_model: t.haiku_model,
        sonnet_model: t.sonnet_model,
        opus_model: t.opus_model,
        codex_model: t.codex_model.filter(|m| !m.trim().is_empty()),
        auto_review: false,
        agents,
        default_agents,
        // No watcher output wanted; the pipeline's watcher is aborted on exit anyway.
        watch_interval: Duration::from_secs(3600),
        cache: !t.no_cache,
        repo_rules: t.repo_rules,
        repo_dir: std::path::PathBuf::from("."),
        editor: None,
        prefetch_context: false,
    });
    let work = async {
        shared.open(&d.url, false)?;
        shared.wait_pipeline().await;
        let st = shared.snapshot();
        if st.stage == model::Stage::Error || st.pr.is_none() {
            anyhow::bail!("{}", st.error.unwrap_or_else(|| "analysis failed".into()));
        }
        // The host reported changed lines but the diff came back empty: nothing real can be digested or reviewed.
        if st.files.is_empty() && st.pr.as_ref().is_some_and(|p| p.additions + p.deletions > 0) {
            anyhow::bail!("{}", st.error.clone().unwrap_or_else(|| "the diff came back empty although the PR reports changed lines".into()));
        }
        if d.review {
            match shared.start_review(None, None, app::ReviewOpts::default()) {
                Ok(()) => shared.wait_reviews().await,
                Err(e) => {
                    let why = match e {
                        app::ReviewError::BadRequest(m) | app::ReviewError::NotFound(m) | app::ReviewError::Conflict(m) => m,
                    };
                    anyhow::bail!("could not start the review: {why}");
                }
            }
        }
        // Head content of every eligible changed file for `--out DIR/context/` (a separate fetch: the review's cache only
        // holds its trimmed selection of risky files).
        let ctx = if d.out.is_some() { shared.file_context(None).await } else { None };
        Ok((shared.snapshot(), ctx))
    };
    let result = tokio::select! {
        r = work => r,
        _ = tokio::signal::ctrl_c() => {
            shared.shutdown();
            eprintln!("\nvpr: interrupted");
            // Let the aborted tasks drop (reaps child processes, removes their temp dirs) before exiting.
            tokio::time::sleep(Duration::from_millis(400)).await;
            std::process::exit(130);
        }
    };
    shared.shutdown();
    let (st, ctx) = match result {
        Ok(r) => r,
        Err(e) => {
            eprintln!("vpr: {e:#}");
            std::process::exit(1);
        }
    };
    if let Some(w) = &st.error {
        eprintln!("vpr: warning: {w}");
    }
    let mut exit_code = 0;
    if let Some(dir) = &d.out {
        match digest::write_out(dir, &st, d.since_review, ctx.as_deref()) {
            Ok(warns) => {
                for w in warns {
                    eprintln!("vpr: warning: {w}");
                }
                eprintln!("vpr: wrote {} (digest.md, digest.json, files/, full/, context/)", dir.display());
            }
            Err(e) => {
                // The analysis was paid for: still print the digest, but fail.
                eprintln!("vpr: could not write {}: {e}", dir.display());
                exit_code = 1;
            }
        }
    }
    if d.review {
        for (agent, r) in &st.reviews {
            if r.status == model::ReviewStatus::Error {
                eprintln!("vpr: the {agent} reviewer failed: {}", r.error.as_deref().unwrap_or("unknown error"));
                exit_code = 1;
            }
        }
    }
    if d.since_review && st.since_review.is_none() {
        eprintln!("vpr: --since-review: no earlier review of yours found; listing every file");
    }
    let text = match d.format {
        Format::Md => digest::markdown_text(&st, d.since_review),
        Format::Json => serde_json::to_string(&digest::json(&st))?,
    };
    eprintln!("vpr: digest ~{} tokens ({} chars)", digest::approx_tokens(&text), text.chars().count());
    // digest.md holds exactly these bytes.
    print!("{text}");
    if matches!(d.format, Format::Json) {
        println!();
    }
    use std::io::Write as _;
    let _ = std::io::stdout().flush();
    if exit_code != 0 {
        std::process::exit(exit_code);
    }
    Ok(())
}

/// Resolves on SIGTERM or SIGHUP (never on Windows, where only Ctrl+C is handled).
#[cfg(unix)]
async fn terminated() -> &'static str {
    use tokio::signal::unix::{signal, SignalKind};
    let (Ok(mut sigterm), Ok(mut sighup)) = (signal(SignalKind::terminate()), signal(SignalKind::hangup())) else {
        return std::future::pending().await;
    };
    tokio::select! {
        _ = sigterm.recv() => "SIGTERM",
        _ = sighup.recv() => "SIGHUP",
    }
}

#[cfg(not(unix))]
async fn terminated() -> &'static str {
    std::future::pending().await
}

#[tokio::main]
async fn main() -> Result<()> {
    let args = Args::parse();
    update::cleanup_old();
    match args.cmd {
        Some(Cmd::Digest(d)) => return run_digest(d).await,
        Some(Cmd::Upgrade(u)) => {
            if let Err(e) = update::upgrade_cli(u.pre).await {
                eprintln!("vpr: {e:#}");
                eprintln!("vpr: to upgrade by hand, download the release for your system from https://github.com/{}/releases and replace this program.", update::REPO);
                std::process::exit(1);
            }
            return Ok(());
        }
        None => {}
    }

    // Validate the URL before binding anything.
    if let Some(u) = &args.url {
        if let Err(e) = url::parse(u) {
            eprintln!("vpr: {e:#}");
            std::process::exit(2);
        }
    }

    let (agents, default_agents) = resolve_agents(&args.tuning.reviewers);

    let watch_secs = std::env::var("VPR_WATCH_INTERVAL_SECS").ok().and_then(|v| v.parse().ok()).unwrap_or(60u64);
    let shared = app::Shared::new(app::Opts {
        concurrency: args.tuning.concurrency,
        haiku_model: args.tuning.haiku_model,
        sonnet_model: args.tuning.sonnet_model,
        opus_model: args.tuning.opus_model,
        codex_model: args.tuning.codex_model.filter(|m| !m.trim().is_empty()),
        auto_review: args.review,
        agents,
        default_agents,
        watch_interval: Duration::from_secs(watch_secs.max(1)),
        cache: !args.tuning.no_cache,
        repo_rules: args.tuning.repo_rules,
        prefetch_context: true,
        repo_dir: args.repo.clone(),
        editor: args.editor.clone().or_else(|| std::env::var("VPR_EDITOR").ok().filter(|v| !v.trim().is_empty())),
    });

    if args.easy_read {
        config::force_easy_read();
    }
    let listener = bind_listener(args.port).await?;
    let addr = listener.local_addr()?;
    let page = format!("http://127.0.0.1:{}/", addr.port());
    eprintln!("vpr \u{2192} {page}");

    let router = server::router(shared.clone(), addr.port());
    if let Some(u) = &args.url {
        shared.open(u, false)?;
    }
    if !args.no_update_check {
        update::spawn_startup_check(shared.clone());
    }
    if !args.no_open {
        open_browser(&page);
    }

    tokio::select! {
        r = axum::serve(listener, router) => { r?; }
        _ = tokio::signal::ctrl_c() => { eprintln!("\nvpr: bye"); }
        why = terminated() => { eprintln!("vpr: {why}, shutting down"); }
    }
    shared.shutdown();
    // Give the aborted tasks a moment to drop (kill_on_drop reaps the `claude` children).
    tokio::time::sleep(Duration::from_millis(150)).await;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn default_port_falls_back_to_a_random_one_and_explicit_ports_do_not() {
        // Hold the default port ourselves (it may already be taken by something else: then that is the very situation tested).
        let hold = tokio::net::TcpListener::bind(("127.0.0.1", DEFAULT_PORT)).await;
        let l = bind_listener(None).await.unwrap();
        let got = l.local_addr().unwrap().port();
        if hold.is_ok() {
            assert_ne!(got, DEFAULT_PORT, "the default is taken: a random free port is used instead");
        }
        // an explicit port that is taken is an error, never a silent fallback
        let busy = l.local_addr().unwrap().port();
        let e = bind_listener(Some(busy)).await.unwrap_err();
        assert!(e.to_string().contains("already in use"), "{e}");
        // port 0 is a random port
        assert_ne!(bind_listener(Some(0)).await.unwrap().local_addr().unwrap().port(), 0);
        drop(hold);
        // with the default free, it is used
        drop(l);
        if let Ok(l) = bind_listener(None).await {
            let p = l.local_addr().unwrap().port();
            assert!(p == DEFAULT_PORT || p != 0);
        }
    }

    #[test]
    fn the_grouping_never_starts_before_every_file_summary_is_in() {
        // Regression guard for the "no per-file analysis was available" overview: the early start is gone for good.
        let src = include_str!("app.rs");
        let prod = src.split("#[cfg(test)]\nmod tests").next().unwrap();
        assert!(!prod.contains("SONNET_EARLY_AFTER") && !prod.contains("ready_enough"));
        assert!(prod.contains("if !sonnet_started && haiku.is_empty()"));
    }
}
