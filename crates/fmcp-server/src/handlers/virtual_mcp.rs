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
use fmcp_mcp::types::{McpServerRecord, is_valid_slug};
use fmcp_store::VirtualRepo;
use fmcp_store::slug_registry::is_reserved_slug;
use fmcp_store::r#virtual::{NewVmcp, RuleMode, Vmcp, VmcpToolRule};

use crate::api_error::ApiError;
use crate::handlers::mcp_servers::gateway_base_url;
use crate::middleware::AuthedAdmin;
use crate::state::AppState;

fn repo(state: &AppState) -> VirtualRepo {
    VirtualRepo::new(state.store.pool().clone())
}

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

fn validation(field: &str, reason: &str) -> ApiError {
    ApiError::new(
        StatusCode::BAD_REQUEST,
        "validation_error",
        format!("validation error: {field}: {reason}"),
    )
}

fn not_found(what: &str) -> ApiError {
    ApiError::from(FmcpError::NotFound(format!("{what} not found")))
}

/// VMCP + its rules; rule mode serializes as `include`/`exclude`.
#[derive(Debug, Clone, Serialize)]
pub struct VmcpView {
    #[serde(flatten)]
    pub vmcp: Vmcp,
    pub base_url: Option<String>,
    pub server_count: usize,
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
    pub server_id: String,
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

fn validate_slug(slug: &str) -> Result<(), ApiError> {
    if !is_valid_slug(slug) {
        return Err(validation(
            "slug",
            "must be [a-z0-9-]{1,40}, no double hyphen",
        ));
    }
    if is_reserved_slug(slug) {
        return Err(validation("slug", "reserved endpoint segment"));
    }
    Ok(())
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
        out.push(VmcpToolInput {
            server_id: field("server_id")?,
            tool_pattern: field("tool_pattern")?,
            mode: field("mode")?,
        });
    }
    Ok(out)
}

/// Validate and convert `VmcpToolInput` rows into store rules, reusing a
/// per-request server-existence cache (same N+1 guard as `set_tools`).
async fn build_rules(
    state: &AppState,
    tools: &[VmcpToolInput],
) -> Result<Vec<VmcpToolRule>, ApiError> {
    let mut rules = Vec::with_capacity(tools.len());
    let servers = state.mcp_servers_repo();
    let mut server_exists: std::collections::HashMap<&str, bool> = std::collections::HashMap::new();
    for r in tools {
        Pattern::parse(&r.tool_pattern)
            .map_err(|_| validation("tool_pattern", "invalid glob pattern"))?;
        let mode = match r.mode.as_str() {
            "include" => RuleMode::Include,
            "exclude" => RuleMode::Exclude,
            _ => return Err(validation("mode", "must be include or exclude")),
        };
        let exists = match server_exists.get(r.server_id.as_str()) {
            Some(&e) => e,
            None => {
                let e = servers.get(&r.server_id).await?.is_some();
                server_exists.insert(r.server_id.as_str(), e);
                e
            }
        };
        if !exists {
            return Err(validation("server_id", "unknown server"));
        }
        rules.push(VmcpToolRule {
            server_id: r.server_id.clone(),
            tool_pattern: r.tool_pattern.clone(),
            mode,
        });
    }
    Ok(rules)
}

/// Per-server rule breakdown from the same matcher the gateway uses.
/// Disabled VMCPs report zero counts (ADR-006) while keeping the cards'
/// status honest.
pub(crate) async fn breakdown(
    state: &AppState,
    vmcp: &Vmcp,
    rules: &[VmcpToolRule],
    servers: &ServerMap,
) -> Result<Breakdown, ApiError> {
    let mut attached: Vec<(String, String, String, Option<Vec<String>>)> = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    let mut upstreams: Vec<UpstreamTools> = Vec::new();
    for rule in rules {
        if seen.contains(&rule.server_id) {
            continue;
        }
        seen.push(rule.server_id.clone());
        let (slug, name) = match servers.get(&rule.server_id) {
            Some(r) => (r.slug.clone(), r.name.clone()),
            None => (rule.server_id.clone(), rule.server_id.clone()),
        };
        let names = state.upstreams.tools(&rule.server_id).map(|snap| {
            let mut names: Vec<String> = snap.tools.into_iter().map(|t| t.name).collect();
            names.sort();
            names
        });
        if let Some(names) = &names {
            upstreams.push(UpstreamTools {
                server_id: rule.server_id.clone(),
                slug: slug.clone(),
                tools: names
                    .iter()
                    .map(|n| CoreToolDef {
                        name: n.clone(),
                        title: None,
                        description: None,
                        input_schema: serde_json::Value::Null,
                    })
                    .collect(),
            });
        }
        attached.push((rule.server_id.clone(), slug, name, names));
    }
    let resolved_rules: Vec<ResolvedVmcpRule> = rules
        .iter()
        .map(|r| ResolvedVmcpRule {
            vmcp_id: vmcp.id.clone(),
            vmcp_slug: vmcp.slug.clone(),
            server_id: r.server_id.clone(),
            tool_pattern: Some(r.tool_pattern.clone()),
            mode: core_mode(r.mode),
        })
        .collect();
    let self_grant = vec![ResolvedGrant {
        target: CoreTarget::Vmcp(vmcp.id.clone()),
        server_id: None,
        tool_pattern: None,
        mode: CoreMode::All,
    }];
    let exposed = if vmcp.enabled {
        visible_tools(&self_grant, &resolved_rules, &upstreams)
    } else {
        Vec::new()
    };
    let mut included_by_server: std::collections::HashMap<String, Vec<String>> =
        std::collections::HashMap::new();
    for tool in &exposed {
        if let ToolSource::Vmcp(_, server_id, raw) = &tool.source {
            included_by_server
                .entry(server_id.clone())
                .or_default()
                .push(raw.clone());
        }
    }
    let mut servers = Vec::with_capacity(attached.len());
    for (server_id, slug, name, names) in attached {
        let mut included = included_by_server.remove(&server_id).unwrap_or_default();
        included.sort();
        let (status, tools_total, included, excluded) = match names {
            None => ("unavailable", 0, Vec::new(), Vec::new()),
            Some(_) if !vmcp.enabled => {
                // Disabled VMCP: every count reads zero (ADR-006, §12/§14)
                // while the server card still reports that it answered.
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
        servers.push(VmcpServerView {
            server_id,
            server_slug: slug,
            server_name: name,
            status,
            tools_total,
            included,
            excluded,
        });
    }
    let tools_total = servers.iter().map(|s| s.tools_total).sum();
    let tools_exposed = if vmcp.enabled { exposed.len() } else { 0 };
    Ok(Breakdown {
        server_count: servers.len(),
        servers,
        tools_exposed,
        tools_total,
    })
}

async fn view_with_rules(
    state: &AppState,
    vmcp: &Vmcp,
    rules: Vec<VmcpToolRule>,
    servers: &ServerMap,
) -> Result<(VmcpView, Vec<VmcpServerView>), ApiError> {
    let b = breakdown(state, vmcp, &rules, servers).await?;
    let view = VmcpView {
        vmcp: vmcp.clone(),
        base_url: gateway_base_url(state, &vmcp.slug),
        server_count: b.server_count,
        tools_exposed: b.tools_exposed,
        tools_total: b.tools_total,
        tools: rules,
    };
    Ok((view, b.servers))
}

async fn view(state: &AppState, vmcp: &Vmcp) -> Result<VmcpView, ApiError> {
    let rules = repo(state).tools_for_vmcp(&vmcp.id).await?;
    let servers = server_map(state).await?;
    Ok(view_with_rules(state, vmcp, rules, &servers).await?.0)
}

pub async fn get(
    State(state): State<AppState>,
    _admin: AuthedAdmin,
    Path(id): Path<String>,
) -> Result<Json<VmcpView>, ApiError> {
    let vmcp = repo(&state)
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
    let vrepo = repo(&state);
    let vmcp = vrepo
        .get_vmcp(&id)
        .await?
        .ok_or_else(|| not_found("virtual mcp"))?;
    let rules = vrepo.tools_for_vmcp(&id).await?;
    let server_rows = server_map(&state).await?;
    let (view, servers) = view_with_rules(&state, &vmcp, rules, &server_rows).await?;
    Ok(Json(VmcpDetailView {
        vmcp: view,
        servers,
    }))
}

pub async fn list(
    State(state): State<AppState>,
    _admin: AuthedAdmin,
) -> Result<Json<Vec<VmcpView>>, ApiError> {
    let vrepo = repo(&state);
    let vmcp_rows = vrepo.list_vmcps().await?;
    let mut rules_by_vmcp = vrepo.list_vmcp_rules().await?;
    let servers = server_map(&state).await?;
    let mut out = Vec::with_capacity(vmcp_rows.len());
    for vmcp in &vmcp_rows {
        let rules = rules_by_vmcp.remove(&vmcp.id).unwrap_or_default();
        out.push(view_with_rules(&state, vmcp, rules, &servers).await?.0);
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
    let vmcp = repo(&state)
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
    let vrepo = repo(&state);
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
    repo(&state).delete_vmcp(&id).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `PUT /api/virtual-mcp/:id/tools` — replace the VMCP's rule set.
pub async fn set_tools(
    State(state): State<AppState>,
    _admin: AuthedAdmin,
    Path(id): Path<String>,
    Json(input): Json<VmcpToolsInput>,
) -> Result<Json<VmcpView>, ApiError> {
    let vrepo = repo(&state);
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
/// Unknown VMCP → 404; servers without a cached snapshot contribute nothing.
pub async fn preview_tools(
    State(state): State<AppState>,
    _admin: AuthedAdmin,
    Path(id): Path<String>,
) -> Result<Json<PreviewResponse>, ApiError> {
    let vrepo = repo(&state);
    let vmcp = vrepo
        .get_vmcp(&id)
        .await?
        .ok_or_else(|| not_found("virtual mcp"))?;
    let rules = vrepo.tools_for_vmcp(&id).await?;
    let resolved_rules: Vec<ResolvedVmcpRule> = rules
        .iter()
        .map(|r| ResolvedVmcpRule {
            vmcp_id: vmcp.id.clone(),
            vmcp_slug: vmcp.slug.clone(),
            server_id: r.server_id.clone(),
            tool_pattern: Some(r.tool_pattern.clone()),
            mode: core_mode(r.mode),
        })
        .collect();
    let self_grant = vec![ResolvedGrant {
        target: CoreTarget::Vmcp(vmcp.id.clone()),
        server_id: None,
        tool_pattern: None,
        mode: CoreMode::All,
    }];
    // Gather upstream tools for every server named by a rule.
    let registry = state.mcp_servers_repo();
    let mut upstreams: Vec<UpstreamTools> = Vec::new();
    let mut stale_by_server: std::collections::HashMap<String, bool> =
        std::collections::HashMap::new();
    let mut seen: Vec<String> = Vec::new();
    for rule in &rules {
        if seen.contains(&rule.server_id) {
            continue;
        }
        seen.push(rule.server_id.clone());
        let Some(rec) = registry.get(&rule.server_id).await? else {
            continue;
        };
        let tools = match state.upstreams.tools(&rule.server_id) {
            Some(snap) => {
                stale_by_server.insert(rec.id.clone(), snap.stale);
                snap.tools
                    .into_iter()
                    .map(|t| CoreToolDef {
                        name: t.name,
                        title: t.title,
                        description: t.description,
                        input_schema: t.input_schema,
                    })
                    .collect()
            }
            None => {
                // No snapshot at all: nothing fresh to show (the tool
                // list is empty anyway) — mark stale for honesty.
                stale_by_server.insert(rec.id.clone(), true);
                Vec::new()
            }
        };
        upstreams.push(UpstreamTools {
            server_id: rec.id,
            slug: rec.slug,
            tools,
        });
    }
    let exposed = visible_tools(&self_grant, &resolved_rules, &upstreams);
    let slug_by_server: std::collections::HashMap<&str, &str> = upstreams
        .iter()
        .map(|u| (u.server_id.as_str(), u.slug.as_str()))
        .collect();
    let preview: Vec<PreviewTool> = exposed
        .iter()
        .filter_map(|tool| match &tool.source {
            ToolSource::Vmcp(_, server_id, raw) => Some(PreviewTool {
                exposed_name: tool.exposed_name.clone(),
                server_slug: slug_by_server
                    .get(server_id.as_str())
                    .copied()
                    .unwrap_or_default()
                    .to_owned(),
                server_id: server_id.clone(),
                tool: raw.clone(),
                stale: stale_by_server
                    .get(server_id.as_str())
                    .copied()
                    .unwrap_or(true),
            }),
            ToolSource::Server(_, _) => None,
        })
        .collect();
    Ok(Json(PreviewResponse {
        tools: preview,
        stale_by_server,
    }))
}
