//! CLI definition: `fmcp serve` and `fmcp admin create` (clap derive).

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
