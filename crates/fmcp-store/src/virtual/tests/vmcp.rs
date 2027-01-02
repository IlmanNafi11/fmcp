//! VMCP composition and rule-set tests over the real SQLite store.

use super::*;

#[tokio::test]
async fn vmcp_crud_roundtrip() {
    let (_d, repo) = open_repo().await;
    let a = repo
        .create_vmcp(
            &NewVmcp {
                slug: "writing".into(),
                name: "Writing stack".into(),
                description: Some("docs + notes".into()),
                enabled: true,
            },
            None,
        )
        .await
        .unwrap();
    let b = repo
        .create_vmcp(
            &NewVmcp {
                slug: "coding".into(),
                name: "Coding stack".into(),
                description: None,
                enabled: true,
            },
            None,
        )
        .await
        .unwrap();
    assert_ne!(a.id, b.id);
    assert_eq!(repo.get_vmcp(&a.id).await.unwrap().as_ref(), Some(&a));
    assert_eq!(
        repo.get_vmcp_by_slug("writing").await.unwrap().as_ref(),
        Some(&a)
    );
    let listed = repo.list_vmcps().await.unwrap();
    assert_eq!(listed.len(), 2);
}

#[tokio::test]
async fn vmcp_slug_duplicate_conflicts() {
    let (_d, repo) = open_repo().await;
    repo.create_vmcp(
        &NewVmcp {
            slug: "writing".into(),
            name: "one".into(),
            description: None,
            enabled: true,
        },
        None,
    )
    .await
    .unwrap();
    let err = repo
        .create_vmcp(
            &NewVmcp {
                slug: "writing".into(),
                name: "two".into(),
                description: None,
                enabled: true,
            },
            None,
        )
        .await
        .unwrap_err();
    assert!(matches!(err, fmcp_core::error::FmcpError::Conflict(_)));
}

#[tokio::test]
async fn set_vmcp_tools_replaces_and_rules_cascade_on_vmcp_delete() {
    let (_d, repo) = open_repo().await;
    let servers = mcp_servers(&repo).await;
    insert_server(&servers, "srv-1", "echo").await;
    insert_server(&servers, "srv-2", "notion").await;
    let vmcp = repo
        .create_vmcp(
            &NewVmcp {
                slug: "writing".into(),
                name: "Writing".into(),
                description: None,
                enabled: true,
            },
            None,
        )
        .await
        .unwrap();

    repo.set_vmcp_tools(
        &vmcp.id,
        &[
            VmcpToolRule {
                server_id: "srv-1".into(),
                account_id: None,
                tool_pattern: "create_*".into(),
                mode: RuleMode::Include,
            },
            VmcpToolRule {
                server_id: "srv-2".into(),
                account_id: None,
                tool_pattern: "archive_*".into(),
                mode: RuleMode::Exclude,
            },
        ],
    )
    .await
    .unwrap();
    assert_eq!(vmcp_tool_rows(&repo, &vmcp.id).await, 2);

    // Replace semantics: second call overwrites the first set.
    repo.set_vmcp_tools(
        &vmcp.id,
        &[VmcpToolRule {
            server_id: "srv-1".into(),
            account_id: None,
            tool_pattern: "*".into(),
            mode: RuleMode::Include,
        }],
    )
    .await
    .unwrap();
    assert_eq!(vmcp_tool_rows(&repo, &vmcp.id).await, 1);

    // FK cascade: deleting the VMCP removes its rules.
    repo.delete_vmcp(&vmcp.id).await.unwrap();
    assert_eq!(vmcp_tool_rows(&repo, &vmcp.id).await, 0);
    assert!(repo.get_vmcp(&vmcp.id).await.unwrap().is_none());
}

#[tokio::test]
async fn rules_cascade_on_server_delete() {
    let (_d, repo) = open_repo().await;
    let servers = mcp_servers(&repo).await;
    insert_server(&servers, "srv-1", "echo").await;
    let vmcp = repo
        .create_vmcp(
            &NewVmcp {
                slug: "writing".into(),
                name: "Writing".into(),
                description: None,
                enabled: true,
            },
            None,
        )
        .await
        .unwrap();
    repo.set_vmcp_tools(
        &vmcp.id,
        &[VmcpToolRule {
            server_id: "srv-1".into(),
            account_id: None,
            tool_pattern: "*".into(),
            mode: RuleMode::Include,
        }],
    )
    .await
    .unwrap();

    servers.delete("srv-1").await.unwrap();
    assert_eq!(vmcp_tool_rows(&repo, &vmcp.id).await, 0);
}

/// Migration 0014 upgrade path: a pre-0014 database migrated forward
/// reads `enabled = 1` for every existing row, and the CHECK rejects
/// any value outside 0/1.
#[tokio::test]
async fn migration_0014_defaults_existing_rows_to_enabled_and_rejects_other_values() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("legacy.db");
    let pool = sqlx::SqlitePool::connect(&format!("sqlite://{}?mode=rwc", db.display()))
        .await
        .unwrap();
    for sql in [
        include_str!("../../../migrations/0001_init.sql"),
        include_str!("../../../migrations/0002_session_indexes.sql"),
        include_str!("../../../migrations/0003_mcp_servers.sql"),
        include_str!("../../../migrations/0004_oauth_credentials.sql"),
        include_str!("../../../migrations/0005_catalog.sql"),
        include_str!("../../../migrations/0006_virtual_mcp.sql"),
        include_str!("../../../migrations/0007_virtual_keys.sql"),
        include_str!("../../../migrations/0008_event_log.sql"),
        include_str!("../../../migrations/0009_virtual_key_display_id.sql"),
        include_str!("../../../migrations/0010_virtual_key_display_id_backfill.sql"),
        include_str!("../../../migrations/0011_grant_server_scope.sql"),
        include_str!("../../../migrations/0012_password_reset_tokens.sql"),
    ] {
        sqlx::raw_sql(sql).execute(&pool).await.unwrap();
    }
    sqlx::query(
        "INSERT INTO virtual_mcps (id, slug, name, description, created_at, updated_at) \
         VALUES ('vmcp-1', 'design', 'Design', NULL, '2026-01-01T00:00:00Z', \
         '2026-01-01T00:00:00Z')",
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::raw_sql(include_str!(
        "../../../migrations/0014_virtual_mcp_enabled.sql"
    ))
    .execute(&pool)
    .await
    .unwrap();
    let enabled: i64 = sqlx::query_scalar("SELECT enabled FROM virtual_mcps WHERE id = 'vmcp-1'")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(enabled, 1, "existing rows read enabled = 1 after 0014");
    let bad = sqlx::query("UPDATE virtual_mcps SET enabled = 2 WHERE id = 'vmcp-1'")
        .execute(&pool)
        .await;
    assert!(bad.is_err(), "enabled CHECK must reject 2");

    let (_d2, repo2) = open_repo().await;
    let fresh = repo2
        .create_vmcp(
            &NewVmcp {
                slug: "fresh".into(),
                name: "Fresh".into(),
                description: None,
                enabled: true,
            },
            None,
        )
        .await
        .unwrap();
    assert!(fresh.enabled, "fresh creates default enabled");
}

/// Create writes row, slug claim and rules in one transaction: a
/// failed rule write (unknown server FK) leaves zero rows in all three
/// tables; success persists all of them, rules read back in insertion
/// order.
#[tokio::test]
async fn create_vmcp_is_atomic_with_rules_and_keeps_insertion_order() {
    let (_d, repo) = open_repo().await;
    let servers = mcp_servers(&repo).await;
    insert_server(&servers, "srv-b", "b").await;
    insert_server(&servers, "srv-a", "a").await;

    let rules = [
        VmcpToolRule {
            server_id: "srv-b".into(),
            account_id: None,
            tool_pattern: "zeta".into(),
            mode: RuleMode::Include,
        },
        VmcpToolRule {
            server_id: "srv-a".into(),
            account_id: None,
            tool_pattern: "*".into(),
            mode: RuleMode::Include,
        },
    ];
    let vmcp = repo
        .create_vmcp(
            &NewVmcp {
                slug: "design".into(),
                name: "Design".into(),
                description: None,
                enabled: true,
            },
            Some(&rules),
        )
        .await
        .unwrap();
    let expected = vec![
        VmcpToolRule {
            account_id: Some(primary_account(&repo, "srv-b").await),
            ..rules[0].clone()
        },
        VmcpToolRule {
            account_id: Some(primary_account(&repo, "srv-a").await),
            ..rules[1].clone()
        },
    ];
    assert_eq!(repo.tools_for_vmcp(&vmcp.id).await.unwrap(), expected);
    let listed = repo.list_vmcp_rules().await.unwrap();
    assert_eq!(listed.get(&vmcp.id), Some(&expected));
    assert_eq!(vmcp_tool_rows(&repo, &vmcp.id).await, 2);

    // A multi-rule create where the second rule's server is missing
    // must roll back the row, the slug claim and the first rule.
    let bad = [
        rules[0].clone(),
        VmcpToolRule {
            server_id: "missing".into(),
            account_id: None,
            tool_pattern: "*".into(),
            mode: RuleMode::Include,
        },
    ];
    let err = repo
        .create_vmcp(
            &NewVmcp {
                slug: "broken".into(),
                name: "Broken".into(),
                description: None,
                enabled: true,
            },
            Some(&bad),
        )
        .await
        .unwrap_err();
    assert!(matches!(err, FmcpError::Database(_)), "got {err:?}");
    let vmcps: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM virtual_mcps")
        .fetch_one(repo.pool())
        .await
        .unwrap();
    assert_eq!(vmcps, 1, "failed create leaves no VMCP row");
    let slug: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM endpoint_slugs WHERE slug = 'broken'")
        .fetch_one(repo.pool())
        .await
        .unwrap();
    assert_eq!(slug, 0, "failed create leaves no endpoint_slugs row");
    let total_rules: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM virtual_mcp_tools")
        .fetch_one(repo.pool())
        .await
        .unwrap();
    assert_eq!(total_rules, 2, "failed create leaves no extra rule rows");
}

/// `set_vmcp_enabled` flips only the row; the slug claim, rules and
/// key grants survive, and a disabled VMCP still resolves by slug.
#[tokio::test]
async fn set_vmcp_enabled_flips_only_the_row() {
    let (_d, repo) = open_repo().await;
    let servers = mcp_servers(&repo).await;
    insert_server(&servers, "srv-1", "echo").await;
    let vmcp = repo
        .create_vmcp(
            &NewVmcp {
                slug: "design".into(),
                name: "Design".into(),
                description: None,
                enabled: true,
            },
            Some(&[VmcpToolRule {
                server_id: "srv-1".into(),
                account_id: None,
                tool_pattern: "*".into(),
                mode: RuleMode::Include,
            }]),
        )
        .await
        .unwrap();
    let (key, _token) = repo
        .create_key(&NewKey {
            name: "k".into(),
            expires_at: None,
        })
        .await
        .unwrap();
    let primary = primary_account(&repo, "srv-1").await;
    repo.set_grants(
        &key.id,
        &[Grant {
            target: GrantTarget::Vmcp(vmcp.id.clone()),
            server_id: Some("srv-1".into()),
            account_id: Some(primary),
            tool_pattern: None,
            mode: GrantMode::All,
        }],
    )
    .await
    .unwrap();

    repo.set_vmcp_enabled(&vmcp.id, false).await.unwrap();
    assert!(!repo.get_vmcp(&vmcp.id).await.unwrap().unwrap().enabled);
    assert!(
        !repo
            .get_vmcp_by_slug("design")
            .await
            .unwrap()
            .unwrap()
            .enabled
    );
    let slug_owner: String = sqlx::query_scalar(
        "SELECT target_id FROM endpoint_slugs WHERE slug = 'design' AND target_kind = 'vmcp'",
    )
    .fetch_one(repo.pool())
    .await
    .unwrap();
    assert_eq!(slug_owner, vmcp.id);
    assert_eq!(vmcp_tool_rows(&repo, &vmcp.id).await, 1);
    assert_eq!(repo.grants_for_key(&key.id).await.unwrap().len(), 1);

    repo.set_vmcp_enabled(&vmcp.id, true).await.unwrap();
    assert!(repo.get_vmcp(&vmcp.id).await.unwrap().unwrap().enabled);
    let missing = repo.set_vmcp_enabled("nope", false).await.unwrap_err();
    assert!(matches!(missing, FmcpError::NotFound(_)), "got {missing:?}");
}

#[tokio::test]
async fn rules_target_accounts_and_legacy_rows_map_primary() {
    let (_d, repo) = open_repo().await;
    let servers = mcp_servers(&repo).await;
    insert_server(&servers, "srv-1", "echo").await;
    insert_server(&servers, "srv-2", "other").await;
    let accounts = crate::AccountsRepo::new(repo.pool.clone(), test_crypto());
    let primary = accounts
        .primary_for_server("srv-1")
        .await
        .unwrap()
        .expect("primary");
    let other_primary = accounts
        .primary_for_server("srv-2")
        .await
        .unwrap()
        .expect("other primary");
    let second = accounts
        .insert(&crate::NewAccount {
            server_id: "srv-1".into(),
            name: "Personal".into(),
            email: None,
            enabled: true,
            auth_config: AuthConfig::default(),
            env: Default::default(),
        })
        .await
        .unwrap();
    let vmcp = repo
        .create_vmcp(
            &NewVmcp {
                slug: "design".into(),
                name: "Design".into(),
                description: None,
                enabled: true,
            },
            None,
        )
        .await
        .unwrap();
    let rules = vec![
        VmcpToolRule {
            server_id: "srv-1".into(),
            account_id: Some(primary.id.clone()),
            tool_pattern: "echo".into(),
            mode: RuleMode::Include,
        },
        VmcpToolRule {
            server_id: "srv-1".into(),
            account_id: Some(second.id.clone()),
            tool_pattern: "echo".into(),
            mode: RuleMode::Include,
        },
    ];
    repo.set_vmcp_tools(&vmcp.id, &rules).await.unwrap();
    assert_eq!(repo.tools_for_vmcp(&vmcp.id).await.unwrap(), rules);
    assert_eq!(
        repo.list_vmcp_rules().await.unwrap().get(&vmcp.id),
        Some(&rules)
    );

    // 0020 requires account_id and drops the legacy server_id column.
    let null_insert = sqlx::query(
        "INSERT INTO virtual_mcp_tools (id, vmcp_id, account_id, tool_pattern, mode) \
         VALUES ('legacy-row', ?, NULL, '*', 'include')",
    )
    .bind(&vmcp.id)
    .execute(repo.pool())
    .await;
    assert!(
        null_insert.is_err(),
        "virtual_mcp_tools.account_id is NOT NULL after 0020"
    );
    let legacy_columns: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM pragma_table_info('virtual_mcp_tools') WHERE name = 'server_id'",
    )
    .fetch_one(repo.pool())
    .await
    .unwrap();
    assert_eq!(legacy_columns, 0, "0020 drops virtual_mcp_tools.server_id");

    // The server is derived from an explicit account even if server_id
    // disagrees.
    repo.set_vmcp_tools(
        &vmcp.id,
        &[VmcpToolRule {
            server_id: "srv-1".into(),
            account_id: Some(other_primary.id.clone()),
            tool_pattern: "*".into(),
            mode: RuleMode::Include,
        }],
    )
    .await
    .unwrap();
    let read = repo.tools_for_vmcp(&vmcp.id).await.unwrap();
    assert_eq!(read[0].server_id, "srv-2");
    assert_eq!(read[0].account_id, Some(other_primary.id));
}
