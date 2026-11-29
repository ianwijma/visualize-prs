mod ai;
mod context;
mod analyze;
mod app;
mod diff;
mod digest;
mod model;
mod noise;
mod provider;
mod server;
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
    /// Port to listen on (0 = random free port).
    #[arg(long, default_value_t = 0)]
    port: u16,
    /// Do not open the browser.
    #[arg(long)]
    no_open: bool,
    /// Start the AI review automatically once the graph is ready (`--opus` is an alias).
    #[arg(long, visible_alias = "opus")]
    review: bool,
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
}

#[derive(Subcommand, Debug)]
enum Cmd {
    /// Analyse a PR without a server and print a compact digest for agents (progress on stderr, digest on stdout).
    Digest(DigestArgs),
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
        match digest::prepare_out(dir) {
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
            match shared.start_review(None, None) {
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

#[tokio::main]
async fn main() -> Result<()> {
    let args = Args::parse();
    if let Some(Cmd::Digest(d)) = args.cmd {
        return run_digest(d).await;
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
    });

    let listener = tokio::net::TcpListener::bind(("127.0.0.1", args.port)).await.map_err(|e| bind_error(args.port, &e))?;
    let addr = listener.local_addr()?;
    let page = format!("http://127.0.0.1:{}/", addr.port());
    eprintln!("vpr \u{2192} {page}");

    let router = server::router(shared.clone(), addr.port());
    if let Some(u) = &args.url {
        shared.open(u, false)?;
    }
    if !args.no_open {
        open_browser(&page);
    }

    let mut sigterm = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    let mut sighup = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::hangup())?;
    tokio::select! {
        r = axum::serve(listener, router) => { r?; }
        _ = tokio::signal::ctrl_c() => { eprintln!("\nvpr: bye"); }
        _ = sigterm.recv() => { eprintln!("vpr: SIGTERM, shutting down"); }
        _ = sighup.recv() => { eprintln!("vpr: SIGHUP, shutting down"); }
    }
    shared.shutdown();
    // Give the aborted tasks a moment to drop (kill_on_drop reaps the `claude` children).
    tokio::time::sleep(Duration::from_millis(150)).await;
    Ok(())
}
