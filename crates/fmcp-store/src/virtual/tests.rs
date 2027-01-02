//! Table-shape tests for the virtual tables: shared fixtures plus the
//! VMCP and key test bodies in the child modules.

mod keys;
mod vmcp;

use std::sync::Arc;

use fmcp_core::crypto::{Crypto, sha256_hex};
use fmcp_mcp::types::{AuthConfig, Transport};

use super::*;
use crate::McpServersRepo;
use fmcp_mcp::types::McpServerRecord;

fn test_crypto() -> Arc<Crypto> {
    Arc::new(Crypto::from_raw_key([7u8; 32]))
}

async fn open_repo() -> (tempfile::TempDir, VirtualRepo) {
    let dir = tempfile::tempdir().unwrap();
    let store = crate::Store::open(&dir.path().join("test.db"))
        .await
        .unwrap();
    let repo = VirtualRepo::new(store.pool.clone());
    (dir, repo)
}

/// A real upstream row so FK targets exist (server_id references).
async fn insert_server(repo: &McpServersRepo, id: &str, slug: &str) {
    repo.insert(&McpServerRecord {
        id: id.into(),
        slug: slug.into(),
        name: "Echo".into(),
        transport: Transport::StreamableHttp,
        url: Some("https://example.invalid/mcp".into()),
        command: None,
        args: vec![],
        env: Default::default(),
        auth_mode: fmcp_mcp::types::AuthMode::None,
        auth_config: AuthConfig::default(),
        enabled: true,
        created_at: "2026-12-09T00:00:00Z".into(),
        updated_at: "2026-12-09T00:00:00Z".into(),
        verified_at: None,
    })
    .await
    .unwrap();
}

async fn mcp_servers(repo: &VirtualRepo) -> McpServersRepo {
    McpServersRepo::new(repo.pool.clone(), test_crypto())
}

async fn seed_primary_server(repo: &VirtualRepo, server_id: &str) -> String {
    let servers = mcp_servers(repo).await;
    insert_server(&servers, server_id, &format!("slug-{server_id}")).await;
    primary_account(repo, server_id).await
}

async fn primary_account(repo: &VirtualRepo, server_id: &str) -> String {
    sqlx::query_scalar("SELECT id FROM mcp_server_accounts WHERE server_id = ? AND is_primary = 1")
        .bind(server_id)
        .fetch_one(repo.pool())
        .await
        .unwrap()
}

async fn insert_extra_account(repo: &VirtualRepo, server_id: &str, name: &str) -> String {
    let accounts = crate::AccountsRepo::new(repo.pool.clone(), test_crypto());
    accounts
        .insert(&crate::NewAccount {
            server_id: server_id.to_owned(),
            name: name.to_owned(),
            email: None,
            enabled: true,
            auth_config: AuthConfig::default(),
            env: Default::default(),
        })
        .await
        .unwrap()
        .id
}

async fn vmcp_tool_rows(repo: &VirtualRepo, vmcp_id: &str) -> i64 {
    sqlx::query_scalar("SELECT COUNT(*) FROM virtual_mcp_tools WHERE vmcp_id = ?")
        .bind(vmcp_id)
        .fetch_one(repo.pool())
        .await
        .unwrap()
}
