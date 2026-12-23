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
use fmcp_mcp::types::is_valid_slug;
use fmcp_store::VirtualRepo;
use fmcp_store::r#virtual::{NewVmcp, RuleMode, Vmcp, VmcpToolRule};

use crate::api_error::ApiError;
use crate::middleware::AuthedAdmin;
use crate::state::AppState;

fn repo(state: &AppState) -> VirtualRepo {
    VirtualRepo::new(state.store.pool().clone())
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
}

#[derive(Debug, Deserialize)]
pub struct VmcpToolInput {
    pub server_id: String,
    pub tool_pattern: String,
    pub mode: String,
}

#[derive(Debug, Deserialize)]
pub struct VmcpToolsInput {
    #[serde(default)]
    pub tools: Vec<VmcpToolInput>,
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

async fn view(state: &AppState, vmcp: &Vmcp) -> Result<VmcpView, ApiError> {
    let tools = repo(state).tools_for_vmcp(&vmcp.id).await?;
    Ok(VmcpView {
        vmcp: vmcp.clone(),
        tools,
    })
}

pub async fn list(
    State(state): State<AppState>,
    _admin: AuthedAdmin,
) -> Result<Json<Vec<VmcpView>>, ApiError> {
    let mut out = Vec::new();
    for vmcp in repo(&state).list_vmcps().await? {
        out.push(view(&state, &vmcp).await?);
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
    if !is_valid_slug(&slug) {
        return Err(validation(
            "slug",
            "must be [a-z0-9-]{1,40}, no double hyphen",
        ));
    }
    let name = input
        .name
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| validation("name", "required"))?
        .to_owned();
    let vmcp = repo(&state)
        .create_vmcp(
            &NewVmcp {
                slug,
                name,
                description: input.description.flatten(),
                enabled: true,
            },
            None,
        )
        .await?;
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
        if !is_valid_slug(slug) {
            return Err(validation(
                "slug",
                "must be [a-z0-9-]{1,40}, no double hyphen",
            ));
        }
        vmcp.slug = slug.clone();
    }
    if let Some(name) = &input.name {
        if name.trim().is_empty() {
            return Err(validation("name", "required"));
        }
        vmcp.name = name.clone();
    }
    if let Some(description) = &input.description {
        vmcp.description = description.clone();
    }
    vrepo.update_vmcp(&vmcp, None).await?;
    let stored = vrepo
        .get_vmcp(&id)
        .await?
        .ok_or_else(|| not_found("virtual mcp"))?;
    Ok(Json(view(&state, &stored).await?))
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
    let mut rules = Vec::with_capacity(input.tools.len());
    // Per-request existence cache (same repeated-server N+1 as set_grants).
    let servers = state.mcp_servers_repo();
    let mut server_exists: std::collections::HashMap<&str, bool> = std::collections::HashMap::new();
    for r in &input.tools {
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
        Pattern::parse(&r.tool_pattern)
            .map_err(|_| validation("tool_pattern", "invalid glob pattern"))?;
        let mode = match r.mode.as_str() {
            "include" => RuleMode::Include,
            "exclude" => RuleMode::Exclude,
            _ => return Err(validation("mode", "must be include or exclude")),
        };
        rules.push(VmcpToolRule {
            server_id: r.server_id.clone(),
            tool_pattern: r.tool_pattern.clone(),
            mode,
        });
    }
    vrepo.set_vmcp_tools(&id, &rules).await?;
    Ok(Json(view(&state, &vmcp).await?))
}

fn core_mode(mode: RuleMode) -> CoreMode {
    match mode {
        RuleMode::Include => CoreMode::Include,
        RuleMode::Exclude => CoreMode::Exclude,
    }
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
