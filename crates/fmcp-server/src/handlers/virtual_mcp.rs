//! REST handlers for virtual MCPs (`/api/virtual-mcp`).
//!
//! `preview-tools` resolves through the same pure `visible_tools` matcher
//! the MCP inbound path (T17) will use, with a synthetic `all` grant on the
//! VMCP itself, so the UI shows exactly what a fully-granted key would see.

use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use serde::{Deserialize, Serialize};

use fmcp_core::error::FmcpError;
use fmcp_core::grants::{
    GrantMode as CoreMode, GrantTarget as CoreTarget, Pattern, ResolvedGrant, ResolvedVmcpRule,
    ToolDef as CoreToolDef, ToolSource, UpstreamTools, visible_tools,
};
use fmcp_mcp::types::McpServerRecord;
use fmcp_store::Account;
use fmcp_store::r#virtual::{NewVmcp, RuleMode, Vmcp, VmcpToolRule};

use crate::api_error::{ApiError, not_found, validate_slug, validation};
use crate::handlers::mcp_servers::gateway_base_url;
use crate::middleware::AuthedAdmin;
use crate::state::AppState;

/// Server rows keyed by id, loaded once per request so a breakdown never
/// queries per member server (audit N3).
pub(crate) type ServerMap = std::collections::HashMap<String, McpServerRecord>;

/// Every server row in one `list()`; the caller passes it down so a VMCP
/// with N member servers still costs one statement.
pub(crate) async fn server_map(state: &AppState) -> Result<ServerMap, ApiError> {
    Ok(state
        .mcp_servers_repo()
        .list()
        .await?
        .into_iter()
        .map(|rec| (rec.id.clone(), rec))
        .collect())
}

/// Every account grouped by server, loaded once per request.
pub(crate) type AccountMap = std::collections::HashMap<String, Vec<Account>>;

pub(crate) async fn account_map(state: &AppState) -> Result<AccountMap, ApiError> {
    let mut map: AccountMap = std::collections::HashMap::new();
    for account in state.accounts_repo().list_all().await? {
        map.entry(account.server_id.clone())
            .or_default()
            .push(account);
    }
    Ok(map)
}

/// Primary account of a server's account rows, falling back to the first
/// row. Shared by the virtual-keys grant validator and the VMCP views;
/// callers with borrowed rows pass `iter().copied()`.
pub(crate) fn primary_account<'a>(
    accounts: impl IntoIterator<Item = &'a Account>,
) -> Option<&'a Account> {
    let mut first: Option<&Account> = None;
    for account in accounts {
        if first.is_none() {
            first = Some(account);
        }
        if account.is_primary {
            return Some(account);
        }
    }
    first
}

fn find_account<'a>(accounts: &'a AccountMap, account_id: &str) -> Option<&'a Account> {
    accounts.values().flatten().find(|a| a.id == account_id)
}

/// VMCP + its rules; rule mode serializes as `include`/`exclude`.
#[derive(Debug, Clone, Serialize)]
pub struct VmcpView {
    #[serde(flatten)]
    pub vmcp: Vmcp,
    pub base_url: Option<String>,
    pub server_count: usize,
    pub account_count: usize,
    pub tools_exposed: usize,
    pub tools_total: usize,
    pub tools: Vec<VmcpToolRule>,
}

#[derive(Debug, Deserialize)]
pub struct VmcpInput {
    #[serde(default)]
    pub slug: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub description: Option<Option<String>>,
    /// Kept as raw JSON so a non-boolean value becomes a field-named
    /// `validation_error` instead of an axum deserialization rejection.
    #[serde(default)]
    pub enabled: Option<serde_json::Value>,
    /// Kept as raw JSON so malformed rule entries surface as field-named
    /// `validation_error` (`server_id`, `tool_pattern`, `mode`) instead of
    /// an axum deserialization rejection.
    #[serde(default)]
    pub tools: Option<serde_json::Value>,
}

#[derive(Debug, Clone)]
pub struct VmcpToolInput {
    pub account_id: Option<String>,
    pub server_id: Option<String>,
    pub tool_pattern: String,
    pub mode: String,
}

#[derive(Debug, Deserialize)]
pub struct VmcpToolsInput {
    #[serde(default)]
    pub tools: serde_json::Value,
}

/// `preview-tools` envelope: the visible tools plus a per-server
/// staleness map. A member server with no snapshot contributes zero
/// tool rows (so no per-tool flag can carry its staleness) — the map
/// is the only signal that part of the tool universe is missing.
#[derive(Debug, Serialize)]
pub struct PreviewResponse {
    pub tools: Vec<PreviewTool>,
    /// server_id → snapshot stale/absent for EVERY member server named
    /// by a rule, including servers contributing no tools.
    pub stale_by_server: std::collections::HashMap<String, bool>,
}

/// One entry of `preview-tools`:
/// `{ exposed_name, server_slug, server_id, tool, stale }`.
#[derive(Debug, Serialize)]
pub struct PreviewTool {
    pub exposed_name: String,
    pub server_slug: String,
    pub server_id: String,
    pub account_id: String,
    pub account_handle: String,
    pub tool: String,
    /// Originating server's Layer-1 snapshot freshness (same flag the
    /// server-tools endpoint exposes), so the grants editor never
    /// presents a disconnected server's cached tools as fresh.
    pub stale: bool,
}

/// One attached server's read-only breakdown for the View dialog.
#[derive(Debug, Clone, Serialize)]
pub struct VmcpServerView {
    pub server_id: String,
    pub server_slug: String,
    pub server_name: String,
    pub account_id: String,
    pub account_name: String,
    pub account_handle: String,
    pub status: &'static str,
    pub tools_total: usize,
    pub included: Vec<String>,
    pub excluded: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct VmcpDetailView {
    pub vmcp: VmcpView,
    pub servers: Vec<VmcpServerView>,
}

pub(crate) struct Breakdown {
    pub(crate) servers: Vec<VmcpServerView>,
    server_count: usize,
    account_count: usize,
    pub(crate) tools_exposed: usize,
    tools_total: usize,
}

fn core_mode(mode: RuleMode) -> CoreMode {
    match mode {
        RuleMode::Include => CoreMode::Include,
        RuleMode::Exclude => CoreMode::Exclude,
    }
}

fn slug_conflict(slug: &str) -> ApiError {
    ApiError::new(
        StatusCode::CONFLICT,
        "slug_taken",
        format!("`{slug}` is already used by another server."),
    )
}

fn validate_description(description: &Option<String>) -> Result<(), ApiError> {
    if description
        .as_ref()
        .is_some_and(|d| d.chars().count() > 200)
    {
        return Err(validation("description", "must be at most 200 characters"));
    }
    Ok(())
}

fn parse_enabled(input: &VmcpInput) -> Result<Option<bool>, ApiError> {
    match &input.enabled {
        None => Ok(None),
        Some(serde_json::Value::Bool(b)) => Ok(Some(*b)),
        Some(_) => Err(validation("enabled", "must be a boolean")),
    }
}

fn parse_tools(input: &VmcpInput) -> Result<Option<Vec<VmcpToolInput>>, ApiError> {
    match &input.tools {
        None => Ok(None),
        Some(raw) => parse_tools_value(raw).map(Some),
    }
}

fn parse_tools_value(raw: &serde_json::Value) -> Result<Vec<VmcpToolInput>, ApiError> {
    if raw.is_null() {
        return Ok(Vec::new());
    }
    let items = raw
        .as_array()
        .ok_or_else(|| validation("tools", "must be an array"))?;
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        let field = |name: &str| -> Result<String, ApiError> {
            item.get(name)
                .and_then(serde_json::Value::as_str)
                .map(str::to_owned)
                .ok_or_else(|| validation(name, "must be a string"))
        };
        let optional = |name: &str| -> Result<Option<String>, ApiError> {
            match item.get(name) {
                None | Some(serde_json::Value::Null) => Ok(None),
                Some(serde_json::Value::String(v)) => Ok(Some(v.clone())),
                Some(_) => Err(validation(name, "must be a string")),
            }
        };
        let account_id = optional("account_id")?;
        let server_id = optional("server_id")?;
        if account_id.is_none() && server_id.is_none() {
            return Err(validation("server_id", "required"));
        }
        out.push(VmcpToolInput {
            account_id,
            server_id,
            tool_pattern: field("tool_pattern")?,
            mode: field("mode")?,
        });
    }
    Ok(out)
}

/// Validate and convert `VmcpToolInput` rows into store rules. Rules name
/// an account (preferred; the server is derived from it) or a legacy
/// `server_id`, which resolves to that server's primary account; a
/// multi-account server without an account is rejected.
async fn build_rules(
    state: &AppState,
    tools: &[VmcpToolInput],
) -> Result<Vec<VmcpToolRule>, ApiError> {
    let mut rules = Vec::with_capacity(tools.len());
    let servers = server_map(state).await?;
    let accounts = account_map(state).await?;
    let mut seen: Vec<(String, String, String, String)> = Vec::new();
    for r in tools {
        Pattern::parse(&r.tool_pattern)
            .map_err(|_| validation("tool_pattern", "invalid glob pattern"))?;
        let mode = match r.mode.as_str() {
            "include" => RuleMode::Include,
            "exclude" => RuleMode::Exclude,
            _ => return Err(validation("mode", "must be include or exclude")),
        };
        let account = match (&r.account_id, &r.server_id) {
            (Some(account_id), server_id) => {
                let Some(account) = find_account(&accounts, account_id) else {
                    return Err(validation("account_id", "unknown account"));
                };
                if let Some(server_id) = server_id
                    && server_id != &account.server_id
                {
                    return Err(validation(
                        "account_id",
                        "account does not belong to server",
                    ));
                }
                if !servers.contains_key(&account.server_id) {
                    return Err(validation("server_id", "unknown server"));
                }
                account.clone()
            }
            (None, Some(server_id)) => {
                if !servers.contains_key(server_id) {
                    return Err(validation("server_id", "unknown server"));
                }
                let list = accounts.get(server_id).map(Vec::as_slice).unwrap_or(&[]);
                if list.len() > 1 {
                    return Err(validation(
                        "account_id",
                        "required for multi-account server",
                    ));
                }
                let Some(account) = primary_account(list) else {
                    return Err(validation("account_id", "required"));
                };
                account.clone()
            }
            (None, None) => return Err(validation("server_id", "required")),
        };
        let key = (
            account.server_id.clone(),
            account.id.clone(),
            r.tool_pattern.clone(),
            r.mode.clone(),
        );
        if seen.contains(&key) {
            return Err(validation("tools", "duplicate rule"));
        }
        seen.push(key);
        rules.push(VmcpToolRule {
            server_id: account.server_id,
            account_id: Some(account.id),
            tool_pattern: r.tool_pattern.clone(),
            mode,
        });
    }
    Ok(rules)
}

struct AttachedAccount {
    server_id: String,
    account_id: String,
    server_slug: String,
    server_name: String,
    account_name: String,
    account_handle: String,
    account_is_primary: bool,
    multi_account: bool,
    names: Option<Vec<String>>,
    stale: bool,
}

fn attached_accounts(
    state: &AppState,
    rules: &[VmcpToolRule],
    servers: &ServerMap,
    accounts: &AccountMap,
) -> Vec<AttachedAccount> {
    let mut groups: Vec<AttachedAccount> = Vec::new();
    for rule in rules {
        let account = match &rule.account_id {
            Some(account_id) => find_account(accounts, account_id).cloned(),
            None => accounts
                .get(&rule.server_id)
                .and_then(primary_account)
                .cloned(),
        };
        let Some(account) = account else {
            continue;
        };
        if groups.iter().any(|g| g.account_id == account.id) {
            continue;
        }
        let rec = servers.get(&account.server_id);
        let server_slug = rec
            .map(|r| r.slug.clone())
            .unwrap_or_else(|| account.server_id.clone());
        let server_name = rec
            .map(|r| r.name.clone())
            .unwrap_or_else(|| account.server_id.clone());
        let multi_account = accounts
            .get(&account.server_id)
            .is_some_and(|list| list.len() > 1);
        let (names, stale) = match state.upstreams.tools_for_account(&account.id) {
            Some(snap) => {
                let mut names: Vec<String> = snap.tools.into_iter().map(|t| t.name).collect();
                names.sort();
                (Some(names), snap.stale)
            }
            None => (None, true),
        };
        groups.push(AttachedAccount {
            server_id: account.server_id.clone(),
            account_id: account.id.clone(),
            server_slug,
            server_name,
            account_name: account.name.clone(),
            account_handle: account.handle.clone(),
            account_is_primary: account.is_primary,
            multi_account,
            names,
            stale,
        });
    }
    groups
}

fn resolved_rules(
    vmcp: &Vmcp,
    rules: &[VmcpToolRule],
    accounts: &AccountMap,
) -> Vec<ResolvedVmcpRule> {
    rules
        .iter()
        .map(|r| {
            let account_id = r.account_id.clone().or_else(|| {
                accounts
                    .get(&r.server_id)
                    .and_then(primary_account)
                    .map(|a| a.id.clone())
            });
            ResolvedVmcpRule {
                vmcp_id: vmcp.id.clone(),
                vmcp_slug: vmcp.slug.clone(),
                server_id: r.server_id.clone(),
                account_id,
                tool_pattern: Some(r.tool_pattern.clone()),
                mode: core_mode(r.mode),
            }
        })
        .collect()
}

fn upstreams_for(groups: &[AttachedAccount]) -> Vec<UpstreamTools> {
    groups
        .iter()
        .filter_map(|g| {
            let names = g.names.as_ref()?;
            Some(UpstreamTools {
                server_id: g.server_id.clone(),
                slug: g.server_slug.clone(),
                account_id: g.account_id.clone(),
                account_handle: g.account_handle.clone(),
                account_name: g.account_name.clone(),
                account_is_primary: g.account_is_primary,
                multi_account: g.multi_account,
                tools: names
                    .iter()
                    .map(|n| CoreToolDef {
                        name: n.clone(),
                        title: None,
                        description: None,
                        input_schema: serde_json::Value::Null,
                    })
                    .collect(),
            })
        })
        .collect()
}

fn self_grant(vmcp: &Vmcp) -> Vec<ResolvedGrant> {
    vec![ResolvedGrant {
        target: CoreTarget::Vmcp(vmcp.id.clone()),
        server_id: None,
        account_id: None,
        tool_pattern: None,
        mode: CoreMode::All,
    }]
}

/// Per-account rule breakdown from the same matcher the gateway uses.
/// Disabled VMCPs report zero counts (ADR-006) while keeping the cards'
/// status honest.
pub(crate) async fn breakdown(
    state: &AppState,
    vmcp: &Vmcp,
    rules: &[VmcpToolRule],
    servers: &ServerMap,
    accounts: &AccountMap,
) -> Result<Breakdown, ApiError> {
    let groups = attached_accounts(state, rules, servers, accounts);
    let upstreams = upstreams_for(&groups);
    let resolved_rules = resolved_rules(vmcp, rules, accounts);
    let self_grant = self_grant(vmcp);
    let exposed = if vmcp.enabled {
        visible_tools(&self_grant, &resolved_rules, &upstreams)
    } else {
        Vec::new()
    };
    let mut included_by_account: std::collections::HashMap<String, Vec<String>> =
        std::collections::HashMap::new();
    for tool in &exposed {
        if let ToolSource::Vmcp(_, _, account_id, raw) = &tool.source {
            included_by_account
                .entry(account_id.clone())
                .or_default()
                .push(raw.clone());
        }
    }
    let mut server_ids: Vec<String> = Vec::new();
    for g in &groups {
        if !server_ids.contains(&g.server_id) {
            server_ids.push(g.server_id.clone());
        }
    }
    let server_count = server_ids.len();
    let account_count = groups.len();
    let mut servers_out = Vec::with_capacity(account_count);
    for g in groups {
        let mut included = included_by_account
            .remove(&g.account_id)
            .unwrap_or_default();
        included.sort();
        let (status, tools_total, included, excluded) = match &g.names {
            None => ("unavailable", 0, Vec::new(), Vec::new()),
            Some(_) if !vmcp.enabled => {
                // Disabled VMCP: every count reads zero (ADR-006, §12/§14)
                // while the account card still reports that it answered.
                ("ready", 0, Vec::new(), Vec::new())
            }
            Some(all) => {
                let excluded: Vec<String> = all
                    .iter()
                    .filter(|n| !included.contains(n))
                    .cloned()
                    .collect();
                ("ready", all.len(), included, excluded)
            }
        };
        servers_out.push(VmcpServerView {
            server_id: g.server_id,
            server_slug: g.server_slug,
            server_name: g.server_name,
            account_id: g.account_id,
            account_name: g.account_name,
            account_handle: g.account_handle,
            status,
            tools_total,
            included,
            excluded,
        });
    }
    let tools_total = servers_out.iter().map(|s| s.tools_total).sum();
    let tools_exposed = if vmcp.enabled { exposed.len() } else { 0 };
    Ok(Breakdown {
        servers: servers_out,
        server_count,
        account_count,
        tools_exposed,
        tools_total,
    })
}

async fn view_with_rules(
    state: &AppState,
    vmcp: &Vmcp,
    rules: Vec<VmcpToolRule>,
    servers: &ServerMap,
    accounts: &AccountMap,
) -> Result<(VmcpView, Vec<VmcpServerView>), ApiError> {
    let b = breakdown(state, vmcp, &rules, servers, accounts).await?;
    let view = VmcpView {
        vmcp: vmcp.clone(),
        base_url: gateway_base_url(state, &vmcp.slug),
        server_count: b.server_count,
        account_count: b.account_count,
        tools_exposed: b.tools_exposed,
        tools_total: b.tools_total,
        tools: rules,
    };
    Ok((view, b.servers))
}

async fn view(state: &AppState, vmcp: &Vmcp) -> Result<VmcpView, ApiError> {
    let rules = state.virtual_repo().tools_for_vmcp(&vmcp.id).await?;
    let servers = server_map(state).await?;
    let accounts = account_map(state).await?;
    Ok(view_with_rules(state, vmcp, rules, &servers, &accounts)
        .await?
        .0)
}

pub async fn get(
    State(state): State<AppState>,
    _admin: AuthedAdmin,
    Path(id): Path<String>,
) -> Result<Json<VmcpView>, ApiError> {
    let vmcp = state
        .virtual_repo()
        .get_vmcp(&id)
        .await?
        .ok_or_else(|| not_found("virtual mcp"))?;
    Ok(Json(view(&state, &vmcp).await?))
}

/// `GET /api/virtual-mcp/{id}/view` — read-only per-server breakdown for
/// the View dialog. Never writes.
pub async fn view_detail(
    State(state): State<AppState>,
    _admin: AuthedAdmin,
    Path(id): Path<String>,
) -> Result<Json<VmcpDetailView>, ApiError> {
    let vrepo = state.virtual_repo();
    let vmcp = vrepo
        .get_vmcp(&id)
        .await?
        .ok_or_else(|| not_found("virtual mcp"))?;
    let rules = vrepo.tools_for_vmcp(&id).await?;
    let server_rows = server_map(&state).await?;
    let accounts = account_map(&state).await?;
    let (view, servers) = view_with_rules(&state, &vmcp, rules, &server_rows, &accounts).await?;
    Ok(Json(VmcpDetailView {
        vmcp: view,
        servers,
    }))
}

pub async fn list(
    State(state): State<AppState>,
    _admin: AuthedAdmin,
) -> Result<Json<Vec<VmcpView>>, ApiError> {
    let vrepo = state.virtual_repo();
    let vmcp_rows = vrepo.list_vmcps().await?;
    let mut rules_by_vmcp = vrepo.list_vmcp_rules().await?;
    let servers = server_map(&state).await?;
    let accounts = account_map(&state).await?;
    let mut out = Vec::with_capacity(vmcp_rows.len());
    for vmcp in &vmcp_rows {
        let rules = rules_by_vmcp.remove(&vmcp.id).unwrap_or_default();
        out.push(
            view_with_rules(&state, vmcp, rules, &servers, &accounts)
                .await?
                .0,
        );
    }
    Ok(Json(out))
}

pub async fn create(
    State(state): State<AppState>,
    _admin: AuthedAdmin,
    Json(input): Json<VmcpInput>,
) -> Result<(StatusCode, Json<VmcpView>), ApiError> {
    let slug = input
        .slug
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| validation("slug", "required"))?
        .to_owned();
    validate_slug(&slug)?;
    let name = input
        .name
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| validation("name", "required"))?
        .to_owned();
    validate_description(&input.description.clone().flatten())?;
    let enabled = parse_enabled(&input)?.unwrap_or(true);
    let rules = match parse_tools(&input)? {
        Some(tools) => Some(build_rules(&state, &tools).await?),
        None => None,
    };
    let vmcp = state
        .virtual_repo()
        .create_vmcp(
            &NewVmcp {
                slug: slug.clone(),
                name,
                description: input.description.flatten(),
                enabled,
            },
            rules.as_deref(),
        )
        .await
        .map_err(|err| map_slug_conflict(err, &slug))?;
    Ok((StatusCode::CREATED, Json(view(&state, &vmcp).await?)))
}

pub async fn update(
    State(state): State<AppState>,
    _admin: AuthedAdmin,
    Path(id): Path<String>,
    Json(input): Json<VmcpInput>,
) -> Result<Json<VmcpView>, ApiError> {
    let vrepo = state.virtual_repo();
    let mut vmcp = vrepo
        .get_vmcp(&id)
        .await?
        .ok_or_else(|| not_found("virtual mcp"))?;
    if let Some(slug) = &input.slug {
        let slug = slug.trim();
        validate_slug(slug)?;
        vmcp.slug = slug.to_owned();
    }
    if let Some(name) = &input.name {
        if name.trim().is_empty() {
            return Err(validation("name", "required"));
        }
        vmcp.name = name.clone();
    }
    if let Some(description) = &input.description {
        validate_description(description)?;
        vmcp.description = description.clone();
    }
    if let Some(enabled) = parse_enabled(&input)? {
        vmcp.enabled = enabled;
    }
    let rules = match parse_tools(&input)? {
        Some(tools) => Some(build_rules(&state, &tools).await?),
        None => None,
    };
    let update_slug = vmcp.slug.clone();
    vrepo
        .update_vmcp(&vmcp, rules.as_deref())
        .await
        .map_err(|err| map_slug_conflict(err, &update_slug))?;
    let stored = vrepo
        .get_vmcp(&id)
        .await?
        .ok_or_else(|| not_found("virtual mcp"))?;
    Ok(Json(view(&state, &stored).await?))
}

/// Map a store slug conflict to the contract's `409 slug_taken` body.
fn map_slug_conflict(err: FmcpError, slug: &str) -> ApiError {
    match err {
        FmcpError::Conflict(_) => slug_conflict(slug),
        other => other.into(),
    }
}

pub async fn delete(
    State(state): State<AppState>,
    _admin: AuthedAdmin,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    state.virtual_repo().delete_vmcp(&id).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `PUT /api/virtual-mcp/:id/tools` — replace the VMCP's rule set.
pub async fn set_tools(
    State(state): State<AppState>,
    _admin: AuthedAdmin,
    Path(id): Path<String>,
    Json(input): Json<VmcpToolsInput>,
) -> Result<Json<VmcpView>, ApiError> {
    let vrepo = state.virtual_repo();
    let vmcp = vrepo
        .get_vmcp(&id)
        .await?
        .ok_or_else(|| not_found("virtual mcp"))?;
    let tools = parse_tools_value(&input.tools)?;
    let rules = build_rules(&state, &tools).await?;
    vrepo.set_vmcp_tools(&id, &rules).await?;
    Ok(Json(view(&state, &vmcp).await?))
}

/// `GET /api/virtual-mcp/:id/preview-tools` — the VMCP-only view.
/// Unknown VMCP → 404; accounts without a cached snapshot contribute
/// nothing and read stale.
pub async fn preview_tools(
    State(state): State<AppState>,
    _admin: AuthedAdmin,
    Path(id): Path<String>,
) -> Result<Json<PreviewResponse>, ApiError> {
    let vrepo = state.virtual_repo();
    let vmcp = vrepo
        .get_vmcp(&id)
        .await?
        .ok_or_else(|| not_found("virtual mcp"))?;
    let rules = vrepo.tools_for_vmcp(&id).await?;
    let servers = server_map(&state).await?;
    let accounts = account_map(&state).await?;
    let groups = attached_accounts(&state, &rules, &servers, &accounts);
    let upstreams = upstreams_for(&groups);
    let resolved_rules = resolved_rules(&vmcp, &rules, &accounts);
    let self_grant = self_grant(&vmcp);
    let mut stale_by_server: std::collections::HashMap<String, bool> =
        std::collections::HashMap::new();
    let mut stale_by_account: std::collections::HashMap<String, bool> =
        std::collections::HashMap::new();
    let mut slug_by_account: std::collections::HashMap<String, String> =
        std::collections::HashMap::new();
    let mut handle_by_account: std::collections::HashMap<String, String> =
        std::collections::HashMap::new();
    for g in &groups {
        stale_by_server
            .entry(g.server_id.clone())
            .and_modify(|stale| *stale |= g.stale)
            .or_insert(g.stale);
        stale_by_account.insert(g.account_id.clone(), g.stale);
        slug_by_account.insert(g.account_id.clone(), g.server_slug.clone());
        handle_by_account.insert(g.account_id.clone(), g.account_handle.clone());
    }
    let exposed = visible_tools(&self_grant, &resolved_rules, &upstreams);
    let preview: Vec<PreviewTool> = exposed
        .iter()
        .filter_map(|tool| match &tool.source {
            ToolSource::Vmcp(_, server_id, account_id, raw) => Some(PreviewTool {
                exposed_name: tool.exposed_name.clone(),
                server_slug: slug_by_account.get(account_id).cloned().unwrap_or_default(),
                server_id: server_id.clone(),
                account_id: account_id.clone(),
                account_handle: handle_by_account
                    .get(account_id)
                    .cloned()
                    .unwrap_or_default(),
                tool: raw.clone(),
                stale: stale_by_account.get(account_id).copied().unwrap_or(true),
            }),
            ToolSource::Server(_, _, _) => None,
        })
        .collect();
    Ok(Json(PreviewResponse {
        tools: preview,
        stale_by_server,
    }))
}
