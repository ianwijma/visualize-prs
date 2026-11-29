mod ai;
mod analyze;
mod app;
mod diff;
mod model;
mod noise;
mod provider;
mod server;
mod url;

use anyhow::{Context, Result};
use clap::Parser;
use std::time::Duration;

/// Visualize a GitHub or Bitbucket pull request as an AI-annotated mind map.
#[derive(Parser, Debug)]
#[command(name = "vpr", version, about)]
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
    /// Reviewer agents to use, comma separated: claude, codex (default: every available one).
    #[arg(long, value_delimiter = ',')]
    reviewers: Option<Vec<String>>,
    /// Model for the Codex reviewer (default: your Codex config).
    #[arg(long)]
    codex_model: Option<String>,
    /// Maximum number of concurrent Haiku calls.
    #[arg(long, default_value_t = 24)]
    concurrency: usize,
    #[arg(long, default_value = "haiku")]
    haiku_model: String,
    #[arg(long, default_value = "sonnet")]
    sonnet_model: String,
    #[arg(long, default_value = "opus")]
    opus_model: String,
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

#[tokio::main]
async fn main() -> Result<()> {
    let args = Args::parse();

    // Validate the URL before binding anything.
    if let Some(u) = &args.url {
        if let Err(e) = url::parse(u) {
            eprintln!("vpr: {e:#}");
            std::process::exit(2);
        }
    }

    let agents = ai::detect_agents();
    let default_agents: Vec<model::Agent> = match &args.reviewers {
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
            if !ok && args.reviewers.is_some() {
                eprintln!("vpr: reviewer {} skipped: {}", a.id(), info.and_then(|i| i.reason.clone()).unwrap_or_default());
            }
            ok
        })
        .collect();

    let watch_secs = std::env::var("VPR_WATCH_INTERVAL_SECS").ok().and_then(|v| v.parse().ok()).unwrap_or(60u64);
    let shared = app::Shared::new(app::Opts {
        concurrency: args.concurrency,
        haiku_model: args.haiku_model,
        sonnet_model: args.sonnet_model,
        opus_model: args.opus_model,
        codex_model: args.codex_model.filter(|m| !m.trim().is_empty()),
        auto_review: args.review,
        agents,
        default_agents,
        watch_interval: Duration::from_secs(watch_secs.max(1)),
    });

    let listener = tokio::net::TcpListener::bind(("127.0.0.1", args.port)).await.context("failed to bind 127.0.0.1")?;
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
