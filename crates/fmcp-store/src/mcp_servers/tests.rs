use super::*;
use fmcp_mcp::auth::ClientConfigBackend as _;
use fmcp_mcp::error::UpstreamError;
use fmcp_mcp::types::{ApiKeyAuth, OAuth2Auth, Transport};

fn test_crypto() -> Arc<Crypto> {
    Arc::new(Crypto::from_raw_key([7u8; 32]))
}

async fn open_repo() -> (tempfile::TempDir, McpServersRepo) {
    let dir = tempfile::tempdir().unwrap();
    let store = crate::Store::open(&dir.path().join("test.db"))
        .await
        .unwrap();
    let repo = McpServersRepo::new(store.pool.clone(), test_crypto());
    (dir, repo)
}

fn sample_record(id: &str, slug: &str) -> McpServerRecord {
    let mut env = BTreeMap::new();
    env.insert("TOKEN".into(), "env-secret-value-xyz".into());
    env.insert("PLAIN".into(), "visible".into());
    let mut headers = BTreeMap::new();
    headers.insert("X-Api-Key".into(), "header-secret-777".into());
    McpServerRecord {
        id: id.into(),
        slug: slug.into(),
        name: "Echo".into(),
        transport: Transport::StreamableHttp,
        url: Some("https://example.invalid/mcp".into()),
        command: None,
        args: vec!["--flag".into()],
        env,
        auth_mode: AuthMode::ApiKey,
        auth_config: AuthConfig {
            api_key: Some(ApiKeyAuth {
                location: ApiKeyLocation::Header,
                name: "Authorization".into(),
                value: "sk-super-secret-123".into(),
            }),
            oauth2: Some(OAuth2Auth {
                client_id: "client-1".into(),
                client_secret: Some("oauth-client-secret-9".into()),
                scopes: vec!["read".into()],
                authorize_url: Some("https://example.invalid/authorize".into()),
                token_url: Some("https://example.invalid/token".into()),
            }),
            headers,
        },
        enabled: true,
        created_at: "2026-12-09T00:00:00Z".into(),
        updated_at: "2026-12-09T00:00:00Z".into(),
        verified_at: Some("2026-12-09T00:00:00Z".into()),
    }
}

const SECRETS: [&str; 4] = [
    "sk-super-secret-123",
    "oauth-client-secret-9",
    "header-secret-777",
    "env-secret-value-xyz",
];

#[tokio::test]
async fn enabled_filters_disabled_rows_before_unsealing() {
    let crypto = test_crypto();
    let dir = tempfile::tempdir().unwrap();
    let store = crate::Store::open(&dir.path().join("test.db"))
        .await
        .unwrap();
    let repo = McpServersRepo::new(store.pool.clone(), crypto.clone());
    for i in 0..4 {
        let mut rec = sample_record(&format!("off-{i}"), &format!("off-{i}"));
        rec.enabled = false;
        repo.insert(&rec).await.unwrap();
    }
    let on = sample_record("on-1", "on-1");
    repo.insert(&on).await.unwrap();
    assert_eq!(crypto.decrypt_count(), 0, "inserts only seal");

    let enabled = fmcp_mcp::manager::ServerRepo::enabled(&repo).await.unwrap();
    assert_eq!(enabled, vec![on.clone()]);
    assert_eq!(
        crypto.decrypt_count(),
        2,
        "only the enabled row is unsealed (auth_config + env)"
    );

    assert_eq!(repo.list().await.unwrap().len(), 5);
    assert_eq!(crypto.decrypt_count(), 12, "list() still unseals every row");
}

#[tokio::test]
async fn full_roundtrip_preserves_all_fields() {
    let (_d, repo) = open_repo().await;
    let rec = sample_record("id-1", "echo");
    repo.insert(&rec).await.unwrap();

    assert_eq!(repo.get("id-1").await.unwrap().as_ref(), Some(&rec));
    assert_eq!(repo.get_by_slug("echo").await.unwrap().as_ref(), Some(&rec));
    assert_eq!(repo.list().await.unwrap(), vec![rec.clone()]);

    let mut updated = rec.clone();
    updated.name = "Echo Renamed".into();
    updated.enabled = false;
    updated.updated_at = "2026-12-10T00:00:00Z".into();
    repo.update(&updated).await.unwrap();
    assert_eq!(repo.get("id-1").await.unwrap().as_ref(), Some(&updated));

    repo.delete("id-1").await.unwrap();
    assert!(repo.get("id-1").await.unwrap().is_none());
    assert!(repo.get_by_slug("echo").await.unwrap().is_none());
    assert!(repo.list().await.unwrap().is_empty());
}

#[tokio::test]
async fn get_many_reads_the_whole_set_including_a_chunk_boundary() {
    let (_d, repo) = open_repo().await;
    // 501 records: the second chunk holds exactly one id.
    for i in 0..501 {
        repo.insert(&sample_record(&format!("id-{i}"), &format!("slug-{i}")))
            .await
            .unwrap();
    }
    let ids: Vec<String> = (0..501)
        .map(|i| format!("id-{i}"))
        .chain(["missing".to_string()])
        .collect();
    let got = repo.get_many(&ids).await.unwrap();
    assert_eq!(
        got.len(),
        501,
        "unknown id must be absent, known ones whole"
    );
    assert_eq!(got.get("id-500").unwrap().name, "Echo");
    assert!(
        got.get("id-500")
            .unwrap()
            .auth_config
            .api_key
            .as_ref()
            .is_some_and(|k| k.value == "sk-super-secret-123"),
        "records come back decrypted"
    );
    assert!(repo.get_many(&[]).await.unwrap().is_empty());
}

#[tokio::test]
async fn redacted_never_carries_secret_values() {
    let (_d, repo) = open_repo().await;
    let rec = sample_record("id-1", "echo");
    repo.insert(&rec).await.unwrap();
    let summary = McpServersRepo::redacted(&repo.get("id-1").await.unwrap().unwrap());

    let dbg = format!("{summary:?}");
    for secret in SECRETS {
        assert!(!dbg.contains(secret), "debug leaked {secret}");
    }
    let json = serde_json::to_string(&summary).unwrap();
    for secret in SECRETS {
        assert!(!json.contains(secret), "json leaked {secret}");
    }
    let value = serde_json::to_value(&summary).unwrap();
    assert!(
        value["auth"].get("auth_mode").is_none(),
        "auth_mode lives once at the top level, not duplicated under auth: {value}"
    );

    assert!(summary.auth.has_api_key);
    assert_eq!(
        summary.auth.api_key_header.as_deref(),
        Some("Authorization")
    );
    assert_eq!(summary.auth.api_key_location, Some(ApiKeyLocation::Header));
    assert!(summary.auth.has_oauth_client_secret);
    assert_eq!(summary.auth.oauth_client_id.as_deref(), Some("client-1"));
    assert_eq!(summary.auth.header_names, vec!["X-Api-Key".to_string()]);
    assert_eq!(
        summary.env_keys,
        vec!["PLAIN".to_string(), "TOKEN".to_string()]
    );
}

#[tokio::test]
async fn duplicate_slug_is_conflict() {
    let (_d, repo) = open_repo().await;
    repo.insert(&sample_record("id-1", "echo")).await.unwrap();
    let err = repo
        .insert(&sample_record("id-2", "echo"))
        .await
        .unwrap_err();
    assert!(matches!(err, FmcpError::Conflict(_)), "got {err:?}");
}

#[tokio::test]
async fn update_unknown_id_is_not_found() {
    let (_d, repo) = open_repo().await;
    let err = repo
        .update(&sample_record("nope", "echo"))
        .await
        .unwrap_err();
    assert!(matches!(err, FmcpError::NotFound(_)), "got {err:?}");
}

#[tokio::test]
async fn db_column_holds_ciphertext_not_plaintext() {
    let (_d, repo) = open_repo().await;
    repo.insert(&sample_record("id-1", "echo")).await.unwrap();
    let (auth_enc, env_enc): (String, String) = sqlx::query_as(
        "SELECT auth_config_enc, env_enc FROM mcp_server_accounts \
             WHERE server_id = ? AND is_primary = 1",
    )
    .bind("id-1")
    .fetch_one(repo.pool())
    .await
    .unwrap();
    for secret in SECRETS {
        assert!(
            !auth_enc.contains(secret),
            "auth_config_enc leaked {secret}"
        );
        assert!(!env_enc.contains(secret), "env_enc leaked {secret}");
    }
    assert!(
        auth_enc.starts_with("v2:"),
        "expected v2 (AAD-bound) token, got {auth_enc}"
    );
    assert!(
        env_enc.starts_with("v2:"),
        "expected v2 (AAD-bound) token, got {env_enc}"
    );
}

#[tokio::test]
async fn client_config_backend_roundtrip_persists_encrypted() {
    let (_d, repo) = open_repo().await;
    let mut rec = sample_record("id-1", "echo");
    rec.auth_mode = AuthMode::OAuth2Code;
    rec.auth_config.oauth2 = Some(OAuth2Auth {
        client_id: String::new(),
        client_secret: None,
        scopes: vec![],
        authorize_url: None,
        token_url: None,
    });
    repo.insert(&rec).await.unwrap();

    let issued = OAuth2Auth {
        client_id: "fmcp-issued-client".into(),
        client_secret: Some("dcr-issued-secret-zzz".into()),
        scopes: vec!["read".into()],
        authorize_url: None,
        token_url: None,
    };
    repo.save_oauth2("id-1", &issued).await.unwrap();

    assert_eq!(
        repo.load_oauth2("id-1").await.unwrap(),
        Some(issued.clone()),
        "DCR-issued client must round-trip through the trait"
    );

    // Every other field of the record is preserved verbatim.
    let mut expected = rec.clone();
    expected.auth_config.oauth2 = Some(issued.clone());
    assert_eq!(repo.get("id-1").await.unwrap().as_ref(), Some(&expected));

    // The raw sealed column must not contain the issued secret.
    let auth_enc: String = sqlx::query_scalar(
        "SELECT auth_config_enc FROM mcp_server_accounts \
             WHERE server_id = 'id-1' AND is_primary = 1",
    )
    .fetch_one(repo.pool())
    .await
    .unwrap();
    assert!(
        !auth_enc.contains("dcr-issued-secret-zzz"),
        "auth_config_enc leaked the DCR-issued secret"
    );

    // Redacted summaries expose only the client_id, never the secret.
    let summary = McpServersRepo::redacted(&expected);
    let json = serde_json::to_string(&summary).unwrap();
    assert!(!json.contains("dcr-issued-secret-zzz"));
    assert!(summary.auth.has_oauth_client_secret);
    assert_eq!(
        summary.auth.oauth_client_id.as_deref(),
        Some("fmcp-issued-client")
    );
}

/// The redirect-repair path replaces a registered-but-refused client
/// even though the stored one looks "manual" (it was), and only while
/// the stored `client_id` still matches what the caller read: a
/// concurrent edit must win, like the CAS in `save_oauth2`.
#[tokio::test]
async fn replace_oauth2_overwrites_matching_client_and_conflicts_on_change() {
    let (_d, repo) = open_repo().await;
    let mut rec = sample_record("id-repair", "repair");
    rec.auth_mode = AuthMode::OAuth2Code;
    rec.auth_config.oauth2 = Some(OAuth2Auth {
        client_id: "legacy-client".into(),
        client_secret: None,
        scopes: vec![],
        authorize_url: None,
        token_url: None,
    });
    repo.insert(&rec).await.unwrap();
    let replacement = OAuth2Auth {
        client_id: "fresh-client".into(),
        client_secret: None,
        scopes: vec![],
        authorize_url: None,
        token_url: None,
    };

    // A concurrent edit between read and write must win: the stored
    // client no longer matches, so nothing is overwritten.
    assert!(
        repo.replace_oauth2("id-repair", "other-client", &replacement)
            .await
            .is_err()
    );
    assert_eq!(
        repo.load_oauth2("id-repair")
            .await
            .unwrap()
            .unwrap()
            .client_id,
        "legacy-client"
    );

    let winner = repo
        .replace_oauth2("id-repair", "legacy-client", &replacement)
        .await
        .unwrap();
    assert_eq!(winner.client_id, "fresh-client");
    assert_eq!(
        repo.load_oauth2("id-repair").await.unwrap().unwrap(),
        replacement
    );

    // Absent oauth2 block: nothing to replace, refuse.
    let mut bare = sample_record("id-bare", "bare");
    bare.auth_mode = AuthMode::OAuth2Code;
    bare.auth_config.oauth2 = None;
    repo.insert(&bare).await.unwrap();
    assert!(
        repo.replace_oauth2("id-bare", "legacy-client", &replacement)
            .await
            .is_err()
    );
}

#[tokio::test]
async fn save_oauth2_preserves_existing_manual_client() {
    let (_d, repo) = open_repo().await;
    let mut rec = sample_record("id-manual", "manual");
    rec.auth_mode = AuthMode::OAuth2Code;
    rec.auth_config.oauth2 = Some(OAuth2Auth {
        client_id: "manual-client".into(),
        client_secret: Some("manual-secret".into()),
        scopes: vec!["admin-scope".into()],
        authorize_url: None,
        token_url: None,
    });
    repo.insert(&rec).await.unwrap();

    let dcr_issued = OAuth2Auth {
        client_id: "dcr-client".into(),
        client_secret: Some("dcr-secret".into()),
        scopes: vec![],
        authorize_url: None,
        token_url: None,
    };
    let winner = repo.save_oauth2("id-manual", &dcr_issued).await.unwrap();
    assert_eq!(winner.client_id, "manual-client");
    assert_eq!(winner.client_secret.as_deref(), Some("manual-secret"));
    assert_eq!(winner.scopes, vec!["admin-scope"]);

    let stored = repo.load_oauth2("id-manual").await.unwrap().unwrap();
    assert_eq!(stored, winner);
    let updated = repo.get("id-manual").await.unwrap().unwrap();
    assert_eq!(updated.name, rec.name);
    assert_eq!(updated.env, rec.env);
}

/// A stale full-record update after another auth write must be rejected,
/// rather than reverting credentials or overwriting concurrent settings.
#[tokio::test]
async fn regular_update_rejects_stale_auth_config_after_dcr_write() {
    let (_d, repo) = open_repo().await;
    let mut initial = sample_record("id-stale", "stale");
    initial.auth_mode = AuthMode::OAuth2Code;
    initial.auth_config.api_key = None;
    initial.auth_config.oauth2 = Some(OAuth2Auth {
        client_id: String::new(),
        client_secret: None,
        scopes: vec!["read".into()],
        authorize_url: None,
        token_url: None,
    });
    repo.insert(&initial).await.unwrap();
    let stale = repo.get("id-stale").await.unwrap().unwrap();
    let dcr_issued = OAuth2Auth {
        client_id: "dcr-client".into(),
        client_secret: Some("dcr-secret".into()),
        scopes: vec!["read".into()],
        authorize_url: None,
        token_url: None,
    };
    repo.save_oauth2("id-stale", &dcr_issued).await.unwrap();
    let after_dcr = repo.get("id-stale").await.unwrap().unwrap();
    let mut operator_update = after_dcr.clone();
    operator_update.name = "operator rename".into();
    repo.update_with_expected_auth(&operator_update, &after_dcr.auth_config)
        .await
        .unwrap();

    let mut stale_update = stale;
    stale_update.enabled = false;
    assert!(matches!(
        repo.update_with_expected_auth(&stale_update, &initial.auth_config)
            .await,
        Err(FmcpError::Conflict(_))
    ));

    let stored = repo.get("id-stale").await.unwrap().unwrap();
    assert_eq!(stored.name, "operator rename");
    assert_eq!(
        stored
            .auth_config
            .oauth2
            .as_ref()
            .map(|oauth| oauth.client_id.as_str()),
        Some("dcr-client"),
        "a stale full-record update must not overwrite DCR credentials"
    );
}
#[tokio::test]
async fn save_oauth2_retries_after_concurrent_manual_client_update() {
    let (_d, repo) = open_repo().await;
    let mut rec = sample_record("id-race", "race");
    rec.auth_mode = AuthMode::OAuth2Code;
    rec.auth_config.oauth2 = Some(OAuth2Auth {
        client_id: String::new(),
        client_secret: None,
        scopes: vec!["read".into()],
        authorize_url: None,
        token_url: None,
    });
    repo.insert(&rec).await.unwrap();
    let account_id: String = sqlx::query_scalar(
        "SELECT id FROM mcp_server_accounts WHERE server_id = 'id-race' AND is_primary = 1",
    )
    .fetch_one(repo.pool())
    .await
    .unwrap();

    let initial_ciphertext: String =
        sqlx::query_scalar("SELECT auth_config_enc FROM mcp_server_accounts WHERE id = ?")
            .bind(&account_id)
            .fetch_one(repo.pool())
            .await
            .unwrap();

    let mut manual_record = rec.clone();
    manual_record.auth_config.oauth2 = Some(OAuth2Auth {
        client_id: "operator-client".into(),
        client_secret: Some("operator-secret".into()),
        scopes: vec!["operator-scope".into()],
        authorize_url: Some("https://idp.example/authorize".into()),
        token_url: Some("https://idp.example/token".into()),
    });
    let manual_ciphertext = repo
        .crypto
        .encrypt_ctx(
            &serde_json::to_string(&manual_record.auth_config).unwrap(),
            &format!("account_auth:{account_id}"),
        )
        .unwrap();
    let initial_literal = initial_ciphertext.replace('\'', "''");
    let manual_literal = manual_ciphertext.replace('\'', "''");
    sqlx::query(&format!(
        "CREATE TRIGGER concurrent_manual_update \
             BEFORE UPDATE OF auth_config_enc ON mcp_server_accounts \
             WHEN OLD.id = '{account_id}' AND OLD.auth_config_enc = '{initial_literal}' \
             BEGIN UPDATE mcp_server_accounts SET auth_config_enc = '{manual_literal}' \
             WHERE id = OLD.id; SELECT RAISE(IGNORE); END"
    ))
    .execute(repo.pool())
    .await
    .unwrap();

    let issued = OAuth2Auth {
        client_id: "dcr-client".into(),
        client_secret: Some("dcr-secret".into()),
        scopes: vec![],
        authorize_url: None,
        token_url: None,
    };
    let winner = repo.save_oauth2("id-race", &issued).await.unwrap();
    assert_eq!(winner.client_id, "operator-client");
    assert_eq!(winner.client_secret.as_deref(), Some("operator-secret"));
    assert_eq!(winner.scopes, vec!["operator-scope"]);
    assert_eq!(
        winner.authorize_url.as_deref(),
        Some("https://idp.example/authorize")
    );
    assert_eq!(
        winner.token_url.as_deref(),
        Some("https://idp.example/token")
    );

    let stored = repo.get("id-race").await.unwrap().unwrap();
    assert_eq!(stored.auth_config.oauth2, Some(winner));
    assert_eq!(stored.name, rec.name);
    assert_eq!(stored.env, rec.env);
    assert_eq!(stored.args, rec.args);
}

/// /ship blocker: `save_oauth2` must merge, not wholesale-replace —
/// a DCR-issued block (pins always `None`) must not destroy operator
/// endpoint pins/scopes already on the record.
#[tokio::test]
async fn save_oauth2_preserves_existing_pins_and_scopes_when_issued_empty() {
    let (_d, repo) = open_repo().await;
    let mut rec = sample_record("id-1", "echo");
    rec.auth_mode = AuthMode::OAuth2Code;
    rec.auth_config.oauth2 = Some(OAuth2Auth {
        client_id: String::new(),
        client_secret: None,
        scopes: vec!["read".into(), "write".into()],
        authorize_url: Some("https://idp.example.com/authorize".into()),
        token_url: Some("https://idp.example.com/token".into()),
    });
    repo.insert(&rec).await.unwrap();

    let issued = OAuth2Auth {
        client_id: "fmcp-issued-client".into(),
        client_secret: Some("dcr-issued-secret-zzz".into()),
        scopes: vec![],
        authorize_url: None,
        token_url: None,
    };
    repo.save_oauth2("id-1", &issued).await.unwrap();

    let stored = repo.load_oauth2("id-1").await.unwrap().expect("stored");
    assert_eq!(stored.client_id, "fmcp-issued-client");
    assert_eq!(
        stored.client_secret.as_deref(),
        Some("dcr-issued-secret-zzz")
    );
    assert_eq!(
        stored.authorize_url.as_deref(),
        Some("https://idp.example.com/authorize"),
        "operator authorize pin must survive DCR persistence"
    );
    assert_eq!(
        stored.token_url.as_deref(),
        Some("https://idp.example.com/token"),
        "operator token pin must survive DCR persistence"
    );
    assert_eq!(
        stored.scopes,
        vec!["read".to_string(), "write".to_string()],
        "operator scopes must survive when issued carries none"
    );
}

/// A row rewritten before every CAS attempt must fail loudly after
/// the bounded retry count instead of spinning forever.
#[tokio::test]
async fn save_oauth2_fails_explicitly_after_bounded_cas_retries() {
    let (_d, repo) = open_repo().await;
    let mut rec = sample_record("id-spin", "spin");
    rec.auth_mode = AuthMode::OAuth2Code;
    rec.auth_config.oauth2 = Some(OAuth2Auth {
        client_id: String::new(),
        client_secret: None,
        scopes: vec!["read".into()],
        authorize_url: None,
        token_url: None,
    });
    repo.insert(&rec).await.unwrap();
    let account_id: String = sqlx::query_scalar(
        "SELECT id FROM mcp_server_accounts WHERE server_id = 'id-spin' AND is_primary = 1",
    )
    .fetch_one(repo.pool())
    .await
    .unwrap();

    // RAISE(IGNORE) aborts every row update for this account, so each
    // CAS statement reports rows_affected = 0 and the loop must
    // exhaust its bounded attempts with an explicit conflict.
    sqlx::query(&format!(
        "CREATE TRIGGER always_race BEFORE UPDATE OF auth_config_enc ON mcp_server_accounts \
             WHEN OLD.id = '{account_id}' \
             BEGIN SELECT RAISE(IGNORE); END"
    ))
    .execute(repo.pool())
    .await
    .unwrap();

    let issued = OAuth2Auth {
        client_id: "dcr-client".into(),
        client_secret: Some("dcr-secret".into()),
        scopes: vec![],
        authorize_url: None,
        token_url: None,
    };
    let err = repo.save_oauth2("id-spin", &issued).await.unwrap_err();
    assert!(
        err.detail().contains("changed concurrently"),
        "explicit conflict expected, got {err:?}"
    );
    let stored = repo.load_oauth2("id-spin").await.unwrap().unwrap();
    assert!(
        stored.client_id.is_empty(),
        "no partial write after exhausted retries"
    );
}

#[tokio::test]
async fn client_config_backend_missing_record_is_static_error() {
    let (_d, repo) = open_repo().await;
    assert!(repo.load_oauth2("nope").await.unwrap().is_none());
    let err = repo
        .save_oauth2("nope", &OAuth2Auth::default())
        .await
        .unwrap_err();
    assert!(
        matches!(&err, UpstreamError::Config(msg) if msg == "oauth client config store unavailable"),
        "store errors must collapse to the static safe message, got {err:?}"
    );
}

#[tokio::test]
async fn transplanted_ciphertext_across_rows_fails_to_decrypt() {
    // AAD binds each sealed column to its row id + column name: copying
    // id-2's env ciphertext into id-1 must fail, not silently decrypt.
    let (_d, repo) = open_repo().await;
    repo.insert(&sample_record("id-1", "echo")).await.unwrap();
    repo.insert(&sample_record("id-2", "echo2")).await.unwrap();
    let env2: String = sqlx::query_scalar(
        "SELECT env_enc FROM mcp_server_accounts \
             WHERE server_id = 'id-2' AND is_primary = 1",
    )
    .fetch_one(repo.pool())
    .await
    .unwrap();
    sqlx::query(
        "UPDATE mcp_server_accounts SET env_enc = ? \
             WHERE server_id = 'id-1' AND is_primary = 1",
    )
    .bind(&env2)
    .execute(repo.pool())
    .await
    .unwrap();
    assert!(
        repo.get("id-1").await.is_err(),
        "transplanted env ciphertext must not decrypt under id-1 context"
    );
}

#[tokio::test]
async fn roundtrip_without_secrets_and_stdio_shape() {
    let (_d, repo) = open_repo().await;
    let mut rec = sample_record("id-9", "local-tool");
    rec.transport = Transport::Stdio;
    rec.url = None;
    rec.command = Some("npx".into());
    rec.args = vec!["-y".into(), "some-mcp".into()];
    rec.auth_mode = AuthMode::None;
    rec.auth_config = AuthConfig::default();
    rec.env.clear();
    repo.insert(&rec).await.unwrap();
    assert_eq!(repo.get("id-9").await.unwrap().as_ref(), Some(&rec));
    let summary = McpServersRepo::redacted(&repo.get("id-9").await.unwrap().unwrap());
    assert!(!summary.auth.has_api_key);
    assert!(!summary.auth.has_oauth_client_secret);
    assert!(summary.env_keys.is_empty());
}

#[tokio::test]
async fn get_missing_returns_none() {
    let (_d, repo) = open_repo().await;
    assert!(repo.get("missing").await.unwrap().is_none());
    assert!(repo.get_by_slug("missing").await.unwrap().is_none());
}

#[tokio::test]
async fn legacy_v1_rows_are_resealed_to_v2_by_migration() {
    // Pre-AAD rows hold v1 tokens (empty context). The contextual read
    // path must reject them before migration, and read back the exact
    // record after the account re-seal pass rewrites them as v2.
    let (_d, repo) = open_repo().await;
    let rec = sample_record("id-1", "echo");
    repo.insert(&rec).await.unwrap();
    let accounts = crate::AccountsRepo::new(repo.pool.clone(), test_crypto());
    let crypto = test_crypto();
    let legacy_auth = crypto
        .encrypt(&serde_json::to_string(&rec.auth_config).unwrap())
        .unwrap();
    let legacy_env = crypto
        .encrypt(&serde_json::to_string(&rec.env).unwrap())
        .unwrap();
    assert!(legacy_auth.starts_with("v1:") && legacy_env.starts_with("v1:"));
    sqlx::query(
        "UPDATE mcp_server_accounts SET auth_config_enc = ?, env_enc = ? \
             WHERE server_id = 'id-1' AND is_primary = 1",
    )
    .bind(&legacy_auth)
    .bind(&legacy_env)
    .execute(repo.pool())
    .await
    .unwrap();

    // Pre-migration: contextual read rejects the legacy tokens.
    assert!(repo.get("id-1").await.is_err());

    assert_eq!(accounts.migrate_legacy_account_secrets().await.unwrap(), 1);
    assert_eq!(repo.get("id-1").await.unwrap().as_ref(), Some(&rec));

    // Idempotent: a second pass finds nothing to do and data survives.
    assert_eq!(accounts.migrate_legacy_account_secrets().await.unwrap(), 0);
    assert_eq!(repo.get("id-1").await.unwrap().as_ref(), Some(&rec));
}

#[tokio::test]
async fn legacy_migration_partial_failure_keeps_good_rows_intact() {
    // migrate_legacy_secrets processes rows one by one. If a later
    // row is corrupt, the pass must fail loudly (boot stops) — but
    // rows already resealed must remain fully readable, never
    // half-migrated. After the corrupt row is repaired, a second
    // pass finishes the job and a third is a no-op.
    let (_d, repo) = open_repo().await;
    let crypto = test_crypto();
    let accounts = crate::AccountsRepo::new(repo.pool.clone(), test_crypto());
    let good = sample_record("id-good", "good");
    let bad = sample_record("id-bad", "bad");
    repo.insert(&good).await.unwrap();
    repo.insert(&bad).await.unwrap();
    let legacy = |rec: &McpServerRecord| {
        (
            crypto
                .encrypt(&serde_json::to_string(&rec.auth_config).unwrap())
                .unwrap(),
            crypto
                .encrypt(&serde_json::to_string(&rec.env).unwrap())
                .unwrap(),
        )
    };
    let (good_auth, good_env) = legacy(&good);
    let (bad_auth, bad_env) = legacy(&bad);
    // Corrupt the bad row's ciphertext (valid hex shape, wrong bytes):
    // keep the v1: prefix so the migration selects it, then break the
    // payload so decrypt must fail.
    let corrupt: String = bad_auth
        .chars()
        .enumerate()
        .map(|(i, c)| if i > 3 { '0' } else { c })
        .collect();
    for (id, auth, env) in [
        ("id-good", &good_auth, &good_env),
        ("id-bad", &corrupt, &bad_env),
    ] {
        sqlx::query(
            "UPDATE mcp_server_accounts SET auth_config_enc = ?, env_enc = ? \
                 WHERE server_id = ? AND is_primary = 1",
        )
        .bind(auth)
        .bind(env)
        .bind(id)
        .execute(repo.pool())
        .await
        .unwrap();
    }

    // Pass 1: must fail on the corrupt row, not silently skip it.
    assert!(
        accounts.migrate_legacy_account_secrets().await.is_err(),
        "corrupt legacy row must abort the migration pass"
    );
    // The good row (resealed before the failure, order-independent:
    // every row is resealed atomically by a single UPDATE) is either
    // fully migrated and readable, or — if processed after the bad
    // row — still legacy and rejected, never readable-but-wrong.
    match repo.get("id-good").await {
        Ok(Some(rec)) => assert_eq!(rec, good, "resealed row must round-trip exactly"),
        Err(_) => {
            // Not yet reached: token must still be the untouched v1.
            let enc: String = sqlx::query_scalar(
                "SELECT auth_config_enc FROM mcp_server_accounts \
                     WHERE server_id = 'id-good' AND is_primary = 1",
            )
            .fetch_one(repo.pool())
            .await
            .unwrap();
            assert!(enc.starts_with("v1:"), "unreached row stays legacy: {enc}");
        }
        Ok(None) => panic!("good row vanished during failed migration"),
    }

    // Repair the corrupt row with its true legacy ciphertext; pass 2
    // must now complete everything, pass 3 must be a no-op.
    sqlx::query(
        "UPDATE mcp_server_accounts SET auth_config_enc = ? \
             WHERE server_id = 'id-bad' AND is_primary = 1",
    )
    .bind(&bad_auth)
    .execute(repo.pool())
    .await
    .unwrap();
    let migrated = accounts.migrate_legacy_account_secrets().await.unwrap();
    assert!(migrated >= 1, "pass 2 must finish the repaired row");
    assert_eq!(repo.get("id-good").await.unwrap().as_ref(), Some(&good));
    assert_eq!(repo.get("id-bad").await.unwrap().as_ref(), Some(&bad));
    assert_eq!(accounts.migrate_legacy_account_secrets().await.unwrap(), 0);
}

#[tokio::test]
async fn transplanted_auth_config_across_rows_fails_to_decrypt() {
    // AAD binds auth_config to its row too (the env direction is covered
    // by transplanted_ciphertext_across_rows_fails_to_decrypt).
    let (_d, repo) = open_repo().await;
    repo.insert(&sample_record("id-1", "echo")).await.unwrap();
    repo.insert(&sample_record("id-2", "echo-2")).await.unwrap();
    let auth2: String = sqlx::query_scalar(
        "SELECT auth_config_enc FROM mcp_server_accounts \
             WHERE server_id = 'id-2' AND is_primary = 1",
    )
    .fetch_one(repo.pool())
    .await
    .unwrap();
    sqlx::query(
        "UPDATE mcp_server_accounts SET auth_config_enc = ? \
             WHERE server_id = 'id-1' AND is_primary = 1",
    )
    .bind(&auth2)
    .execute(repo.pool())
    .await
    .unwrap();
    assert!(repo.get("id-1").await.is_err());
}

#[tokio::test]
async fn transplanted_env_to_auth_column_same_row_fails_to_decrypt() {
    // Cross-column transplant within one row: env ciphertext moved into
    // auth_config_enc must fail (distinct AAD contexts per column).
    let (_d, repo) = open_repo().await;
    repo.insert(&sample_record("id-1", "echo")).await.unwrap();
    let env_enc: String = sqlx::query_scalar(
        "SELECT env_enc FROM mcp_server_accounts \
             WHERE server_id = 'id-1' AND is_primary = 1",
    )
    .fetch_one(repo.pool())
    .await
    .unwrap();
    sqlx::query(
        "UPDATE mcp_server_accounts SET auth_config_enc = ?, env_enc = ? \
             WHERE server_id = 'id-1' AND is_primary = 1",
    )
    .bind(&env_enc)
    .bind(&env_enc)
    .execute(repo.pool())
    .await
    .unwrap();
    assert!(repo.get("id-1").await.is_err());
}
