//! CLI definition: `fmcp serve`, `fmcp admin create`, `fmcp health`, and
//! `fmcp stdio` (bridge to a running gateway over HTTP).

use std::path::PathBuf;

use clap::{Parser, Subcommand};

/// FMCP — MCP gateway bridge in a single binary.
#[derive(Debug, Parser)]
#[command(name = "fmcp", version, about)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Run the HTTP server (admin API now; MCP inbound in plan 03).
    Serve {
        /// Path to `fmcp.toml`; defaults to `./fmcp.toml` when it exists.
        #[arg(long)]
        config: Option<PathBuf>,
    },
    /// Create an admin account (email + password).
    Admin {
        #[command(subcommand)]
        command: AdminCommand,
    },
    /// Bridge STDIO ↔ FMCP HTTP (for STDIO-only MCP clients).
    Stdio {
        /// FMCP base URL, e.g. `http://127.0.0.1:8080`.
        #[arg(long)]
        url: String,
        /// Virtual key token (`fmk_…`).
        #[arg(long)]
        key: String,
        /// Virtual MCP slug; omit for the union endpoint.
        #[arg(long)]
        slug: Option<String>,
        /// Comma-separated CIDRs (`10.0.0.0/8,192.168.0.0/16`) for a
        /// non-loopback FMCP on a LAN; mirrors `FMCP_UPSTREAM_ALLOW_CIDRS`.
        #[arg(long)]
        allow_cidrs: Option<String>,
    },
    /// Probe `<url>/health` (appended when absent); exit 0 when healthy,
    /// 1 otherwise. Used by the Docker HEALTHCHECK.
    Health {
        /// Base URL, e.g. `http://127.0.0.1:8080`.
        #[arg(long)]
        url: String,
    },
}

#[derive(Debug, Subcommand)]
pub enum AdminCommand {
    /// Create an admin; repeatable (decision 8), duplicate email is an error.
    Create {
        /// Admin email address.
        #[arg(long)]
        email: String,
        /// Read the password from stdin (one line) instead of prompting.
        #[arg(long)]
        password_stdin: bool,
    },
}
