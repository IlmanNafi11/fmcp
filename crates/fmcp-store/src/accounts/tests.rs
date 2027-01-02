use super::*;
use fmcp_mcp::types::{ApiKeyAuth, ApiKeyLocation, AuthMode, McpServerRecord, Transport};
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions};
use std::path::Path;

fn test_crypto() -> Arc<Crypto> {
    Arc::new(Crypto::from_raw_key([9u8; 32]))
}

async fn open_store() -> (tempfile::TempDir, crate::Store) {
    let dir = tempfile::tempdir().unwrap();
    let store = crate::Store::open(&dir.path().join("test.db"))
        .await
        .unwrap();
    (dir, store)
}

fn sample_server(id: &str, slug: &str, auth_mode: AuthMode) -> McpServerRecord {
    let mut env = BTreeMap::new();
    env.insert("ACCOUNT_TOKEN".into(), "env-secret-123".into());
    McpServerRecord {
        id: id.into(),
        slug: slug.into(),
        name: format!("Server {slug}"),
        transport: Transport::StreamableHttp,
        url: Some("https://example.invalid/mcp".into()),
        command: None,
        args: vec![],
        env,
        auth_mode,
        auth_config: AuthConfig {
            api_key: Some(ApiKeyAuth {
                location: ApiKeyLocation::Header,
                name: "Authorization".into(),
                value: "sk-account-secret-123".into(),
            }),
            ..AuthConfig::default()
        },
        enabled: true,
        created_at: "2027-01-01T00:00:00Z".into(),
        updated_at: "2027-01-01T00:00:00Z".into(),
        verified_at: None,
    }
}

async fn seed_server(store: &crate::Store, id: &str, slug: &str) {
    let repo = crate::McpServersRepo::new(store.pool().clone(), test_crypto());
    repo.insert(&sample_server(id, slug, AuthMode::ApiKey))
        .await
        .unwrap();
}

/// Raw server row with no primary account (hand-edited shape), so the
/// account repo's own primary-create/invariant tests exercise it.
async fn seed_bare_server(store: &crate::Store, id: &str, slug: &str) {
    sqlx::query(
        "INSERT INTO mcp_servers (id, slug, name, transport, url, command, args_json, \
             auth_mode, enabled, created_at, updated_at) \
             VALUES (?, ?, 'Server', 'streamable_http', NULL, NULL, '[]', 'api_key', 1, \
             '2027-01-01T00:00:00Z', '2027-01-01T00:00:00Z')",
    )
    .bind(id)
    .bind(slug)
    .execute(store.pool())
    .await
    .unwrap();
}

fn new_account(server_id: &str, name: &str) -> NewAccount {
    let mut env = BTreeMap::new();
    env.insert("ACCOUNT_TOKEN".into(), "account-env-secret".into());
    NewAccount {
        server_id: server_id.into(),
        name: name.into(),
        email: Some("owner@example.com".into()),
        enabled: true,
        auth_config: AuthConfig {
            api_key: Some(ApiKeyAuth {
                location: ApiKeyLocation::Header,
                name: "Authorization".into(),
                value: "sk-account-1".into(),
            }),
            ..AuthConfig::default()
        },
        env,
    }
}

#[tokio::test]
async fn account_crud_roundtrip_and_primary_invariants() {
    let (_dir, store) = open_store().await;
    seed_bare_server(&store, "srv-1", "server-one").await;
    let accounts = AccountsRepo::new(store.pool().clone(), test_crypto());

    let primary = accounts
        .insert_primary(&new_account("srv-1", "Canva work"))
        .await
        .unwrap();
    assert!(primary.is_primary);
    assert_eq!(primary.handle.len(), 8);
    assert!(
        primary
            .handle
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
    );
    assert_eq!(
        primary.handle,
        handle_for_id(&primary.id),
        "handle derives from the immutable id"
    );
    assert_eq!(accounts.list_for_server("srv-1").await.unwrap().len(), 1);

    let second = accounts
        .insert(&new_account("srv-1", "Canva personal"))
        .await
        .unwrap();
    assert!(!second.is_primary);
    assert_ne!(primary.handle, second.handle);
    let listed = accounts.list_for_server("srv-1").await.unwrap();
    assert_eq!(listed.len(), 2);
    assert_eq!(listed[0].id, primary.id, "primary sorts first");
    assert_eq!(
        accounts
            .primary_for_server("srv-1")
            .await
            .unwrap()
            .unwrap()
            .id,
        primary.id
    );
    assert_eq!(
        accounts
            .get_for_server("srv-1", &second.id)
            .await
            .unwrap()
            .unwrap()
            .name,
        "Canva personal"
    );
    assert!(
        accounts
            .get_for_server("srv-1", &primary.id)
            .await
            .unwrap()
            .is_some()
    );

    let secrets = accounts.secrets_for_account(&primary.id).await.unwrap();
    assert_eq!(
        secrets.auth_config.api_key.as_ref().unwrap().value,
        "sk-account-1"
    );
    assert_eq!(
        secrets.env.get("ACCOUNT_TOKEN").unwrap(),
        "account-env-secret"
    );

    let mut updated_auth = secrets.auth_config.clone();
    updated_auth.api_key.as_mut().unwrap().value = "sk-rotated".into();
    let updated = accounts
        .update(
            &second.id,
            &UpdateAccount {
                name: Some("Canva personal (main)".into()),
                email: Some(None),
                enabled: Some(false),
                auth_config: Some(updated_auth),
                env: None,
            },
        )
        .await
        .unwrap();
    assert_eq!(updated.name, "Canva personal (main)");
    assert_eq!(updated.email, None);
    assert!(!updated.enabled);
    assert_eq!(updated.handle, second.handle, "handle is immutable");
    let rotated = accounts.secrets_for_account(&second.id).await.unwrap();
    assert_eq!(
        rotated.auth_config.api_key.as_ref().unwrap().value,
        "sk-rotated"
    );

    assert!(matches!(
        accounts
            .insert_primary(&new_account("srv-1", "Another primary"))
            .await,
        Err(FmcpError::Conflict(_))
    ));
    assert!(matches!(
        accounts.delete(&primary.id).await,
        Err(FmcpError::Conflict(_))
    ));
    accounts.delete(&second.id).await.unwrap();
    assert_eq!(accounts.list_for_server("srv-1").await.unwrap().len(), 1);
    assert!(accounts.get(&second.id).await.unwrap().is_none());
    assert!(matches!(
        accounts.delete(&second.id).await,
        Err(FmcpError::NotFound(_))
    ));
}

#[tokio::test]
async fn empty_name_rejected_and_unknown_server_is_not_found() {
    let (_dir, store) = open_store().await;
    seed_server(&store, "srv-1", "server-one").await;
    let accounts = AccountsRepo::new(store.pool().clone(), test_crypto());
    let mut blank = new_account("srv-1", "   ");
    assert!(accounts.insert(&blank).await.is_err());
    blank.name = "Valid".into();
    blank.server_id = "missing".into();
    assert!(matches!(
        accounts.insert(&blank).await,
        Err(FmcpError::NotFound(_))
    ));
}

async fn open_raw_pre_0018(dir: &Path) -> SqlitePool {
    let options = SqliteConnectOptions::new()
        .filename(dir.join("pre.db"))
        .create_if_missing(true)
        .journal_mode(SqliteJournalMode::Wal)
        .foreign_keys(true);
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(options)
        .await
        .unwrap();
    let migrations_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("migrations");
    let mut files: Vec<_> = std::fs::read_dir(&migrations_dir)
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().to_string())
        .filter(|name| name.ends_with(".sql") && name.as_str() < "0018")
        .collect();
    files.sort();
    for file in files {
        let sql = std::fs::read_to_string(migrations_dir.join(&file)).unwrap();
        sqlx::raw_sql(&sql).execute(&pool).await.unwrap();
    }
    pool
}

#[tokio::test]
async fn migration_0018_backfills_primaries_and_legacy_rows() {
    let dir = tempfile::tempdir().unwrap();
    let pool = open_raw_pre_0018(dir.path()).await;
    let crypto = test_crypto();
    let sample_auth = AuthConfig {
        api_key: Some(ApiKeyAuth {
            location: ApiKeyLocation::Header,
            name: "Authorization".into(),
            value: "sk-legacy-primary".into(),
        }),
        ..AuthConfig::default()
    };
    let mut sample_env = BTreeMap::new();
    sample_env.insert("LEGACY_ENV".into(), "legacy-env-secret".into());
    let seal_legacy = |server_id: &str, auth: &AuthConfig, env: &BTreeMap<String, String>| {
        (
            crypto
                .encrypt_ctx(
                    &serde_json::to_string(auth).unwrap(),
                    &format!("mcp_server:{server_id}:auth_config"),
                )
                .unwrap(),
            crypto
                .encrypt_ctx(
                    &serde_json::to_string(env).unwrap(),
                    &format!("mcp_server:{server_id}:env"),
                )
                .unwrap(),
        )
    };
    let servers = [
        ("srv-api", "api-key", "API server", "api_key"),
        ("srv-oauth", "oauth", "OAuth server", "oauth2_code"),
        ("srv-stdio", "stdio", "STDIO server", "none"),
        ("srv-none", "noauth", "No-auth server", "none"),
    ];
    for (id, slug, name, mode) in servers {
        let (auth_enc, env_enc) = seal_legacy(id, &sample_auth, &sample_env);
        sqlx::query(
            "INSERT INTO mcp_servers (id, slug, name, transport, url, command, args_json, \
                 env_enc, auth_mode, auth_config_enc, enabled, created_at, updated_at) \
                 VALUES (?, ?, ?, 'streamable_http', NULL, NULL, '[]', ?, ?, ?, 1, 't0', 't1')",
        )
        .bind(id)
        .bind(slug)
        .bind(name)
        .bind(&env_enc)
        .bind(mode)
        .bind(&auth_enc)
        .execute(&pool)
        .await
        .unwrap();
    }
    sqlx::query(
        "INSERT INTO oauth_credentials (server_id, credentials_enc, updated_at) \
             VALUES ('srv-oauth', 'v2:legacy-oauth-ciphertext', 't0')",
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO virtual_mcps (id, slug, name, description, created_at, updated_at) \
             VALUES ('vmcp-1', 'design', 'Design', NULL, 't0', 't0')",
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO virtual_mcp_tools (id, vmcp_id, server_id, tool_pattern, mode) \
             VALUES ('rule-1', 'vmcp-1', 'srv-api', '*', 'include'), \
                    ('rule-2', 'vmcp-1', 'srv-oauth', 'list', 'include')",
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO virtual_keys (id, name, token_hash, display_id, created_at) \
             VALUES ('key-1', 'Key', 'hash-1', 'fmk_…abcd', 't0')",
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO virtual_key_grants \
             (id, key_id, target_kind, target_id, server_id, tool_pattern, mode) \
             VALUES ('g-server', 'key-1', 'server', 'srv-api', 'srv-api', '', 'all'), \
                    ('g-vmcp-scoped', 'key-1', 'vmcp', 'vmcp-1', 'srv-oauth', 'list', 'include'), \
                    ('g-vmcp-wide', 'key-1', 'vmcp', 'vmcp-1', '', '', 'all')",
    )
    .execute(&pool)
    .await
    .unwrap();

    let migration = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("migrations/0018_multi_account.sql"),
    )
    .unwrap();
    sqlx::raw_sql(&migration).execute(&pool).await.unwrap();

    let accounts = AccountsRepo::new(pool.clone(), test_crypto());
    let all = accounts.list_all().await.unwrap();
    assert_eq!(all.len(), 4, "one primary account per server row");
    for account in &all {
        assert!(account.is_primary);
        assert_eq!(account.handle.len(), 8);
        assert_eq!(account.handle, handle_for_id(&account.id));
    }
    for (id, _slug, name, _mode) in servers {
        let list = accounts.list_for_server(id).await.unwrap();
        assert_eq!(list.len(), 1, "server {id} has exactly one account");
        assert_eq!(list[0].name, name);
    }

    // Second primary for a server is rejected by the partial unique index.
    let second_primary = sqlx::query(
        "INSERT INTO mcp_server_accounts \
             (id, server_id, name, handle, is_primary, enabled, created_at, updated_at) \
             VALUES ('dup-primary', 'srv-api', 'Dup', 'abcd1234', 1, 1, 't', 't')",
    )
    .execute(&pool)
    .await;
    assert!(
        second_primary.is_err(),
        "partial unique index blocks a second primary"
    );

    let api_primary = accounts
        .primary_for_server("srv-api")
        .await
        .unwrap()
        .unwrap();
    let oauth_primary = accounts
        .primary_for_server("srv-oauth")
        .await
        .unwrap()
        .unwrap();

    // Legacy OAuth row points at the primary account.
    let oauth_account: Option<String> = sqlx::query_scalar(
        "SELECT account_id FROM oauth_credentials WHERE server_id = 'srv-oauth'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(oauth_account.as_deref(), Some(oauth_primary.id.as_str()));

    // VMCP rules carry their server's primary account.
    let rule_accounts: Vec<(String, String)> =
        sqlx::query_as("SELECT server_id, account_id FROM virtual_mcp_tools ORDER BY rowid")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(
        rule_accounts,
        vec![
            ("srv-api".to_string(), api_primary.id.clone()),
            ("srv-oauth".to_string(), oauth_primary.id.clone()),
        ]
    );

    // Grants: direct server -> its primary; scoped VMCP -> scoped server
    // primary; target-wide VMCP -> fan-out to both member primaries.
    let mut grant_rows: Vec<(String, String, Option<String>)> = sqlx::query_as(
            "SELECT target_id, server_id, account_id FROM virtual_key_grants ORDER BY target_id, account_id",
        )
        .fetch_all(&pool)
        .await
        .unwrap();
    grant_rows.sort();
    assert_eq!(
        grant_rows.len(),
        4,
        "3 legacy grants, target-wide fanned to 2"
    );
    assert!(grant_rows.iter().all(|(_, _, account)| account.is_some()));
    assert!(grant_rows.contains(&(
        "srv-api".into(),
        "srv-api".into(),
        Some(api_primary.id.clone())
    )));
    assert!(grant_rows.contains(&(
        "vmcp-1".into(),
        "srv-oauth".into(),
        Some(oauth_primary.id.clone())
    )));
    assert!(grant_rows.contains(&("vmcp-1".into(), "".into(), Some(api_primary.id.clone()))));

    // Legacy columns still work for the old read path.
    let legacy_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM mcp_servers")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(legacy_count, 4);
    let legacy_rules: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM virtual_mcp_tools WHERE server_id = 'srv-api' AND tool_pattern = '*'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(legacy_rules, 1);

    // Boot re-seal moves the copied legacy ciphertext to the account AAD.
    assert_eq!(accounts.migrate_legacy_account_secrets().await.unwrap(), 4);
    let secrets = accounts.secrets_for_account(&api_primary.id).await.unwrap();
    assert_eq!(
        secrets.auth_config.api_key.as_ref().unwrap().value,
        "sk-legacy-primary"
    );
    assert_eq!(secrets.env.get("LEGACY_ENV").unwrap(), "legacy-env-secret");
    assert_eq!(accounts.migrate_legacy_account_secrets().await.unwrap(), 0);
}
#[tokio::test]
async fn migration_0020_preserves_pre_0018_accounts_grants_rules_and_oauth() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("pre-0018.db");
    let pool = sqlx::SqlitePool::connect(&format!("sqlite://{}?mode=rwc", path.display()))
        .await
        .unwrap();
    let mut pre = sqlx::migrate!("./migrations");
    pre.migrations = std::borrow::Cow::Owned(
        pre.migrations
            .iter()
            .filter(|m| m.version <= 17)
            .cloned()
            .collect(),
    );
    pre.run(&pool).await.unwrap();

    for (id, slug, name, mode) in [
        ("srv-api", "api-key", "API server", "api_key"),
        ("srv-oauth", "oauth", "OAuth server", "oauth2_code"),
    ] {
        sqlx::query(
            "INSERT INTO mcp_servers (id, slug, name, transport, url, command, args_json, \
                 env_enc, auth_mode, auth_config_enc, enabled, created_at, updated_at) \
                 VALUES (?, ?, ?, 'streamable_http', NULL, NULL, '[]', ?, ?, ?, 1, 't0', 't1')",
        )
        .bind(id)
        .bind(slug)
        .bind(name)
        .bind(format!("v2:legacy-env-{id}"))
        .bind(mode)
        .bind(format!("v2:legacy-auth-{id}"))
        .execute(&pool)
        .await
        .unwrap();
    }
    sqlx::query(
        "INSERT INTO oauth_credentials (server_id, credentials_enc, updated_at) \
             VALUES ('srv-oauth', 'v2:legacy-oauth-ciphertext', 't0')",
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO virtual_mcps (id, slug, name, description, created_at, updated_at) \
             VALUES ('vmcp-1', 'design', 'Design', NULL, 't0', 't0')",
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO virtual_mcp_tools (id, vmcp_id, server_id, tool_pattern, mode) \
             VALUES ('rule-1', 'vmcp-1', 'srv-api', '*', 'include'), \
                    ('rule-2', 'vmcp-1', 'srv-oauth', 'list', 'include')",
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO virtual_keys (id, name, token_hash, display_id, created_at) \
             VALUES ('key-1', 'Key', 'hash-1', 'fmk_…abcd', 't0')",
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO virtual_key_grants \
             (id, key_id, target_kind, target_id, server_id, tool_pattern, mode) \
             VALUES ('g-server', 'key-1', 'server', 'srv-api', 'srv-api', '', 'all'), \
                    ('g-vmcp-scoped', 'key-1', 'vmcp', 'vmcp-1', 'srv-oauth', 'list', 'include'), \
                    ('g-vmcp-wide', 'key-1', 'vmcp', 'vmcp-1', '', '', 'all')",
    )
    .execute(&pool)
    .await
    .unwrap();
    pool.close().await;

    let store = crate::Store::open(&path).await.unwrap();
    let pool = store.pool();
    let version: i64 = sqlx::query_scalar("SELECT MAX(version) FROM _sqlx_migrations")
        .fetch_one(pool)
        .await
        .unwrap();
    assert_eq!(version, 20);

    let column_names = |table: &'static str| {
        let pool = pool.clone();
        async move {
            let rows: Vec<(String,)> =
                sqlx::query_as("SELECT name FROM pragma_table_info(?) ORDER BY cid")
                    .bind(table)
                    .fetch_all(&pool)
                    .await
                    .unwrap();
            rows.into_iter().map(|(name,)| name).collect::<Vec<_>>()
        }
    };
    let server_columns = column_names("mcp_servers").await;
    assert!(!server_columns.iter().any(|c| c == "auth_config_enc"));
    assert!(!server_columns.iter().any(|c| c == "env_enc"));
    for table in [
        "oauth_credentials",
        "virtual_mcp_tools",
        "virtual_key_grants",
    ] {
        let columns = column_names(table).await;
        assert!(
            !columns.iter().any(|c| c == "server_id"),
            "{table} still carries legacy server_id: {columns:?}"
        );
        let account_not_null: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM pragma_table_info(?) \
                 WHERE name = 'account_id' AND \"notnull\" = 1",
        )
        .bind(table)
        .fetch_one(pool)
        .await
        .unwrap();
        assert_eq!(
            account_not_null, 1,
            "{table}.account_id must be NOT NULL after 0020"
        );
    }
    let oauth_pk: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM pragma_table_info('oauth_credentials') \
             WHERE name = 'account_id' AND pk = 1",
    )
    .fetch_one(pool)
    .await
    .unwrap();
    assert_eq!(oauth_pk, 1, "oauth_credentials.account_id is the PK");

    let accounts = AccountsRepo::new(pool.clone(), test_crypto());
    let all = accounts.list_all().await.unwrap();
    assert_eq!(all.len(), 2, "one primary account per pre-0018 server");
    assert!(all.iter().all(|account| account.is_primary));
    let api_primary = accounts
        .primary_for_server("srv-api")
        .await
        .unwrap()
        .unwrap();
    let oauth_primary = accounts
        .primary_for_server("srv-oauth")
        .await
        .unwrap()
        .unwrap();
    let api_enc: (String, String) =
        sqlx::query_as("SELECT auth_config_enc, env_enc FROM mcp_server_accounts WHERE id = ?")
            .bind(&api_primary.id)
            .fetch_one(pool)
            .await
            .unwrap();
    assert_eq!(
        api_enc,
        (
            "v2:legacy-auth-srv-api".to_string(),
            "v2:legacy-env-srv-api".to_string()
        ),
        "legacy server ciphertext survives on the primary account"
    );

    let oauth_row: (String, String) =
        sqlx::query_as("SELECT account_id, credentials_enc FROM oauth_credentials")
            .fetch_one(pool)
            .await
            .unwrap();
    assert_eq!(
        oauth_row,
        (
            oauth_primary.id.clone(),
            "v2:legacy-oauth-ciphertext".to_string()
        ),
        "OAuth row stays on the primary account with its ciphertext"
    );

    let rules: Vec<(String, String, String, String)> = sqlx::query_as(
        "SELECT a.server_id, t.account_id, t.tool_pattern, t.mode \
             FROM virtual_mcp_tools t \
             JOIN mcp_server_accounts a ON a.id = t.account_id \
             ORDER BY t.rowid",
    )
    .fetch_all(pool)
    .await
    .unwrap();
    assert_eq!(
        rules,
        vec![
            (
                "srv-api".to_string(),
                api_primary.id.clone(),
                "*".to_string(),
                "include".to_string()
            ),
            (
                "srv-oauth".to_string(),
                oauth_primary.id.clone(),
                "list".to_string(),
                "include".to_string()
            ),
        ],
        "every VMCP rule keeps its account and order"
    );

    let mut grants: Vec<(String, String, String, String, String, String)> = sqlx::query_as(
        "SELECT g.target_kind, g.target_id, a.server_id, g.account_id, g.tool_pattern, g.mode \
             FROM virtual_key_grants g \
             JOIN mcp_server_accounts a ON a.id = g.account_id",
    )
    .fetch_all(pool)
    .await
    .unwrap();
    grants.sort();
    let mut expected = vec![
        (
            "server".to_string(),
            "srv-api".to_string(),
            "srv-api".to_string(),
            api_primary.id.clone(),
            String::new(),
            "all".to_string(),
        ),
        (
            "vmcp".to_string(),
            "vmcp-1".to_string(),
            "srv-oauth".to_string(),
            oauth_primary.id.clone(),
            "list".to_string(),
            "include".to_string(),
        ),
        (
            "vmcp".to_string(),
            "vmcp-1".to_string(),
            "srv-api".to_string(),
            api_primary.id.clone(),
            String::new(),
            "all".to_string(),
        ),
        (
            "vmcp".to_string(),
            "vmcp-1".to_string(),
            "srv-oauth".to_string(),
            oauth_primary.id.clone(),
            String::new(),
            "all".to_string(),
        ),
    ];
    expected.sort();
    assert_eq!(
        grants, expected,
        "server, scoped VMCP and fanned target-wide grants all survive"
    );
    let null_accounts: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM virtual_key_grants WHERE account_id IS NULL")
            .fetch_one(pool)
            .await
            .unwrap();
    assert_eq!(null_accounts, 0, "cleanup audit query is zero after 0020");
}

#[tokio::test]
async fn account_oauth_client_config_is_per_account() {
    use fmcp_mcp::types::OAuth2Auth;

    let (_dir, store) = open_store().await;
    seed_server(&store, "srv-oauth", "oauth-server").await;
    let accounts = AccountsRepo::new(store.pool().clone(), test_crypto());
    let primary = accounts
        .primary_for_server("srv-oauth")
        .await
        .unwrap()
        .unwrap();
    let second = accounts
        .insert(&NewAccount {
            server_id: "srv-oauth".into(),
            name: "Second".into(),
            email: None,
            enabled: true,
            auth_config: AuthConfig::default(),
            env: BTreeMap::new(),
        })
        .await
        .unwrap();

    let issued = OAuth2Auth {
        client_id: "dcr-second".into(),
        client_secret: Some("dcr-secret".into()),
        scopes: vec!["read".into()],
        authorize_url: Some("https://example.invalid/authorize".into()),
        token_url: None,
    };
    let saved = accounts
        .save_oauth2_for_account("srv-oauth", &second.id, &issued)
        .await
        .unwrap();
    assert_eq!(saved.client_id, "dcr-second");
    assert_eq!(
        accounts
            .load_oauth2_for_account(&second.id)
            .await
            .unwrap()
            .unwrap()
            .client_id,
        "dcr-second"
    );
    assert!(
        accounts
            .load_oauth2_for_account(&primary.id)
            .await
            .unwrap()
            .is_none(),
        "second account registration must not touch the primary"
    );

    // A manual client already on the account wins over DCR.
    let manual = OAuth2Auth {
        client_id: "manual-second".into(),
        client_secret: Some("manual-secret".into()),
        scopes: vec!["write".into()],
        authorize_url: None,
        token_url: Some("https://example.invalid/token".into()),
    };
    accounts
        .update(
            &second.id,
            &UpdateAccount {
                auth_config: Some(AuthConfig {
                    oauth2: Some(manual.clone()),
                    ..AuthConfig::default()
                }),
                ..UpdateAccount::default()
            },
        )
        .await
        .unwrap();
    let preserved = accounts
        .save_oauth2_for_account("srv-oauth", &second.id, &issued)
        .await
        .unwrap();
    assert_eq!(preserved.client_id, "manual-second");
    assert_eq!(preserved.client_secret.as_deref(), Some("manual-secret"));
    assert_eq!(preserved.scopes, vec!["read".to_string()]);
    assert_eq!(
        preserved.token_url.as_deref(),
        Some("https://example.invalid/token"),
        "an empty issued pin keeps the manual token URL"
    );

    // Replace only when the expected client still matches.
    let replacement = OAuth2Auth {
        client_id: "replacement".into(),
        ..manual.clone()
    };
    assert!(matches!(
        accounts
            .replace_oauth2_for_account("srv-oauth", &second.id, "stale-client", &replacement)
            .await,
        Err(FmcpError::Conflict(_))
    ));
    let replaced = accounts
        .replace_oauth2_for_account("srv-oauth", &second.id, "manual-second", &replacement)
        .await
        .unwrap();
    assert_eq!(replaced.client_id, "replacement");
}
#[tokio::test]
async fn server_repo_exposes_accounts_and_secrets_for_runtime() {
    use fmcp_mcp::manager::ServerRepo as _;

    let (_dir, store) = open_store().await;
    let crypto = test_crypto();
    let repo = crate::McpServersRepo::new(store.pool().clone(), crypto.clone());
    let mut rec = sample_server("srv-multi", "multi", AuthMode::ApiKey);
    rec.auth_config.api_key.as_mut().unwrap().value = "server-mirror".into();
    repo.insert(&rec).await.unwrap();
    let accounts = AccountsRepo::new(store.pool().clone(), crypto);
    let primary = accounts
        .primary_for_server("srv-multi")
        .await
        .unwrap()
        .unwrap();
    let second = accounts
        .insert(&new_account("srv-multi", "Second"))
        .await
        .unwrap();

    let listed = repo.accounts_for_server("srv-multi").await.unwrap();
    assert_eq!(listed.len(), 2);
    assert_eq!(listed[0].id, primary.id);
    assert!(listed[0].is_primary);
    assert_eq!(listed[1].id, second.id);
    assert_eq!(
        repo.get_account(&second.id).await.unwrap().unwrap().name,
        "Second"
    );
    let secrets = repo.secrets_for_account(&second.id).await.unwrap();
    assert_eq!(
        secrets.auth_config.api_key.as_ref().unwrap().value,
        "sk-account-1"
    );
    assert_eq!(
        secrets.env.get("ACCOUNT_TOKEN").unwrap(),
        "account-env-secret"
    );

    let runtime = repo.get_runtime_record("srv-multi").await.unwrap().unwrap();
    assert_eq!(
        runtime.auth_config,
        AuthConfig::default(),
        "runtime metadata skips decrypting the legacy server mirror"
    );
    assert!(runtime.env.is_empty());

    let enabled = repo.enabled_accounts().await.unwrap();
    assert_eq!(
        enabled.iter().map(|a| a.id.clone()).collect::<Vec<_>>(),
        vec![primary.id.clone(), second.id.clone()]
    );
    accounts
        .update(
            &second.id,
            &UpdateAccount {
                enabled: Some(false),
                ..UpdateAccount::default()
            },
        )
        .await
        .unwrap();
    let enabled = repo.enabled_accounts().await.unwrap();
    assert_eq!(
        enabled.iter().map(|a| a.id.clone()).collect::<Vec<_>>(),
        vec![primary.id.clone()],
        "disabled account excluded from boot"
    );
    sqlx::query("UPDATE mcp_servers SET enabled = 0 WHERE id = 'srv-multi'")
        .execute(store.pool())
        .await
        .unwrap();
    assert!(
        repo.enabled_accounts().await.unwrap().is_empty(),
        "disabled server excludes all its accounts"
    );
}
