//! `fmcp` binary: subcommand dispatch, serve wiring, admin creation.

mod cli;

use std::io::BufRead;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use axum::serve::ListenerExt;
use clap::Parser;
use fmcp_core::config::Config;
use fmcp_core::crypto::Crypto;
use fmcp_core::error::FmcpError;
use fmcp_server::{AppState, AppStateBuilder};
use fmcp_store::Store;
use tracing_subscriber::EnvFilter;

use crate::cli::{AdminCommand, Cli, Command};

/// Admin session lifetime; also the cookie `Max-Age`.
const SESSION_TTL: Duration = Duration::from_secs(24 * 60 * 60);

#[tokio::main]
async fn main() -> ExitCode {
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::try_from_default_env().unwrap_or_else(|_| "fmcp=info".into()))
        .with_writer(std::io::stderr)
        .init();

    let cli = Cli::parse();
    let result = match cli.command {
        Command::Serve { config } => serve(config.as_deref()).await,
        Command::Admin { command } => admin(command).await,
        Command::Stdio {
            url,
            key,
            slug,
            allow_cidrs,
        } => stdio_bridge(url, key, slug, allow_cidrs).await,
        Command::Health { url } => return health(&url).await,
    };
    if let Err(err) = result {
        eprintln!("error: {err}");
        return ExitCode::from(1);
    }
    ExitCode::SUCCESS
}

/// `fmcp stdio`: local STDIO ↔ FMCP HTTP bridge for STDIO-only clients.
/// stdout is the MCP channel, so this path must never print to it; all
/// diagnostics go to stderr (tracing writer is stderr in `main`).
async fn stdio_bridge(
    url: String,
    key: String,
    slug: Option<String>,
    allow_cidrs: Option<String>,
) -> Result<(), FmcpError> {
    if let Some(s) = &slug
        && !fmcp_mcp::types::is_valid_slug(s)
    {
        return Err(FmcpError::Config(format!(
            "invalid --slug {s:?}: expected [a-z0-9-]{{1,40}} without leading/trailing/double hyphen"
        )));
    }
    let parsed_cidrs = match &allow_cidrs {
        Some(list) => {
            fmcp_core::config::parse_cidrs(&list.split(',').map(str::trim).collect::<Vec<_>>())?
        }
        None => Vec::new(),
    };
    fmcp_mcp::stdio_bridge::StdioBridge::new(&url, &key, slug.as_deref())?
        .with_allow_cidrs(parsed_cidrs)
        .run()
        .await
}
/// Load config, open the store and crypto, run boot, then serve until a
/// shutdown signal (SIGINT/SIGTERM) arrives.
async fn serve(config_path: Option<&std::path::Path>) -> Result<(), FmcpError> {
    let cfg = Arc::new(Config::load(config_path)?);
    let crypto = Arc::new(Crypto::resolve(cfg.secret_key.as_ref(), &cfg.data_dir)?);
    std::fs::create_dir_all(&cfg.data_dir)
        .map_err(|e| FmcpError::Config(format!("cannot create {}: {e}", cfg.data_dir.display())))?;
    let store = Store::open(&cfg.data_dir.join("fmcp.db")).await?;
    let state = Arc::new(
        AppStateBuilder::new()
            .config(Arc::clone(&cfg))
            .crypto(crypto)
            .store(store)
            .session_ttl(SESSION_TTL)
            .build()?,
    );
    fmcp_server::boot::run_boot(&state).await?;

    // Supervisors were spawned by `run_boot` under the manager's own
    // root token; `serve` owns the process lifecycle, so on shutdown
    // signal we cancel that root via the manager handle below BEFORE
    // returning — otherwise supervisor tasks (and their stdio child
    // processes) would outlive `main` and be SIGKILLed mid-write by
    // whoever stops the process.
    let shutdown_ct = state.upstreams.root_token();

    // TCP_NODELAY on every accepted connection: request-response JSON-RPC
    // fits Nagle's coalescing window, so a Nagle-enabled listener stalls
    // each response behind the peer's delayed ACK (~40 ms on loopback,
    // worse across a real link). axum::serve on a raw TcpListener does
    // not set it; only the convenience constructors do.
    let listener = tokio::net::TcpListener::bind(cfg.http_listen)
        .await
        .map_err(|e| FmcpError::Config(format!("cannot bind {}: {e}", cfg.http_listen)))?;
    let addr = listener
        .local_addr()
        .map_err(|e| FmcpError::Config(format!("cannot read bound address: {e}")))?;
    let listener = listener.tap_io(|tcp| {
        if let Err(e) = tcp.set_nodelay(true) {
            tracing::warn!(error = %e, "failed to set TCP_NODELAY on accepted connection");
        }
    });
    // Startup banner is a contract: tests read the actual bound address here
    // (needed with `http_listen = "127.0.0.1:0"`).
    println!("listening on {addr}");
    use std::io::Write as _;
    std::io::stdout().flush().ok();

    let app = fmcp_server::router((*state).clone());
    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown_signal())
    .await
    .map_err(|e| FmcpError::Internal(format!("http server failed: {e}")))?;
    shutdown_ct.cancel();
    state.telemetry.shutdown().await;
    tracing::info!("server stopped");
    Ok(())
}

async fn shutdown_signal() {
    let ctrl_c = async {
        tokio::signal::ctrl_c().await.ok();
    };
    #[cfg(unix)]
    let terminate = async {
        if let Ok(mut sig) =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            sig.recv().await;
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();
    tokio::select! {
        () = ctrl_c => {},
        () = terminate => {},
    }
}

/// Build the same primitives `serve` uses, without listening.
async fn open_state(cfg: &Config) -> Result<AppState, FmcpError> {
    let crypto = Arc::new(Crypto::resolve(cfg.secret_key.as_ref(), &cfg.data_dir)?);
    std::fs::create_dir_all(&cfg.data_dir)
        .map_err(|e| FmcpError::Config(format!("cannot create {}: {e}", cfg.data_dir.display())))?;
    let store = Store::open(&cfg.data_dir.join("fmcp.db")).await?;
    AppStateBuilder::new()
        .config(Arc::new(cfg.clone()))
        .crypto(crypto)
        .store(store)
        .session_ttl(SESSION_TTL)
        .build()
}

async fn admin(command: AdminCommand) -> Result<(), FmcpError> {
    let AdminCommand::Create {
        email,
        password_stdin,
    } = command;
    let cfg = Config::load(None)?;
    let state = open_state(&cfg).await?;
    let password = read_password(password_stdin)?;
    let admin = state.auth.create_admin(&email, &password).await?;
    println!("created admin {}", admin.email);
    Ok(())
}

/// `fmcp health --url <base>`: GET `<base>/health` (appended when the URL
/// does not already end with it); success only on a 2xx response. The 5 s
/// timeout keeps Docker HEALTHCHECK probes prompt; CLI errors (clap) exit
/// nonzero on their own, so only 0/1 reach the caller.
async fn health(url: &str) -> ExitCode {
    let endpoint = if url.ends_with("/health") {
        url.to_owned()
    } else {
        format!("{}/health", url.trim_end_matches('/'))
    };
    let client = match reqwest::Client::builder()
        .timeout(Duration::from_secs(5))
        .build()
    {
        Ok(client) => client,
        Err(_) => return ExitCode::from(1),
    };
    match client.get(&endpoint).send().await {
        Ok(resp) if resp.status().is_success() => ExitCode::SUCCESS,
        _ => ExitCode::from(1),
    }
}

/// One line from stdin with `--password-stdin`, otherwise prompt twice.
fn read_password(password_stdin: bool) -> Result<String, FmcpError> {
    if password_stdin {
        let mut line = String::new();
        std::io::stdin()
            .lock()
            .read_line(&mut line)
            .map_err(|e| FmcpError::Config(format!("cannot read password from stdin: {e}")))?;
        let password = line.trim_end_matches(['\r', '\n']).to_owned();
        if password.is_empty() {
            return Err(FmcpError::Config("empty password on stdin".into()));
        }
        return Ok(password);
    }
    let first = rpassword::prompt_password("Password: ")
        .map_err(|e| FmcpError::Config(format!("cannot read password: {e}")))?;
    let second = rpassword::prompt_password("Repeat password: ")
        .map_err(|e| FmcpError::Config(format!("cannot read password: {e}")))?;
    if first != second {
        return Err(FmcpError::Config("passwords do not match".into()));
    }
    Ok(first)
}
