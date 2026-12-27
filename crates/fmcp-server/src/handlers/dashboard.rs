//! REST handler for the Dashboard four stat cards (`GET /api/dashboard/summary`,
//! contracts §24).
//!
//! Every number agrees with the corresponding list endpoint at the same
//! snapshot: `servers.total` = `GET /api/mcp-servers` rows, `healthy` =
//! supervisor status `Connected`, `virtual_mcp.total/tools/upstreams` =
//! enabled VMCPs + cached snapshots + rules, `virtual_keys.total` =
//! `GET /api/virtual-keys` rows, `expiring_this_week` = Active keys with
//! `now < expires_at <= now + 7 days`, `requests_today` = gateway rows in
//! the current UTC day (lifecycle rows excluded, nearest-rank p95).

use axum::Json;
use axum::extract::State;
use serde::Serialize;
use time::format_description::well_known::Rfc3339;
use time::{Duration, OffsetDateTime};

use fmcp_mcp::types::ServerStatus;
use fmcp_store::VirtualRepo;
use fmcp_store::events::{TodaySummary, current_utc_day};
use fmcp_store::r#virtual::KeyStatus;

use crate::api_error::ApiError;
use crate::handlers::virtual_mcp::{ServerMap, breakdown};
use crate::middleware::AuthedAdmin;
use crate::state::AppState;

#[derive(Debug, Clone, Copy, Serialize)]
pub struct ServersCard {
    pub total: usize,
    pub healthy: usize,
    pub degraded: usize,
}

#[derive(Debug, Clone, Copy, Serialize)]
pub struct VirtualMcpCard {
    pub total: usize,
    pub tools: usize,
    pub upstreams: usize,
}

#[derive(Debug, Clone, Copy, Serialize)]
pub struct VirtualKeysCard {
    pub total: usize,
    pub expiring_this_week: usize,
}

#[derive(Debug, Clone, Copy, Serialize)]
pub struct RequestsTodayCard {
    pub total: i64,
    pub p95_ms: Option<i64>,
    pub errors: i64,
    pub error_rate: f64,
}

#[derive(Debug, Clone, Copy, Serialize)]
pub struct DashboardSummary {
    pub servers: ServersCard,
    pub virtual_mcp: VirtualMcpCard,
    pub virtual_keys: VirtualKeysCard,
    pub requests_today: RequestsTodayCard,
}

/// `GET /api/dashboard/summary` — four stat cards from live registry state
/// and today's gateway telemetry.
pub async fn summary(
    State(state): State<AppState>,
    _admin: AuthedAdmin,
) -> Result<Json<DashboardSummary>, ApiError> {
    // Servers: same rows and status fallback as GET /api/mcp-servers.
    let records = state.mcp_servers_repo().list().await?;
    let mut healthy = 0usize;
    for rec in &records {
        let status = state.upstreams.status(&rec.id).unwrap_or(if rec.enabled {
            ServerStatus::Connecting
        } else {
            ServerStatus::Disabled
        });
        if matches!(status, ServerStatus::Connected { .. }) {
            healthy += 1;
        }
    }
    let servers = ServersCard {
        total: records.len(),
        healthy,
        degraded: records.len() - healthy,
    };

    // Virtual MCP: enabled VMCPs contribute exposed tools and their attached
    // upstreams through the same breakdown GET /api/virtual-mcp uses;
    // upstreams count distinct servers across enabled VMCPs. Rules come from
    // one indexed read and member servers from the rows already loaded for
    // the servers card, so the cost is independent of VMCP count (audit N3).
    let vrepo = VirtualRepo::new(state.store.pool().clone());
    let vmcp_rows = vrepo.list_vmcps().await?;
    let rules_by_vmcp = vrepo.list_vmcp_rules().await?;
    let servers_by_id: ServerMap = records
        .into_iter()
        .map(|rec| (rec.id.clone(), rec))
        .collect();
    let mut tools = 0usize;
    let mut upstreams: std::collections::HashSet<String> = std::collections::HashSet::new();
    for vmcp in &vmcp_rows {
        if !vmcp.enabled {
            continue;
        }
        let rules = rules_by_vmcp.get(&vmcp.id).cloned().unwrap_or_default();
        let b = breakdown(&state, vmcp, &rules, &servers_by_id).await?;
        tools += b.tools_exposed;
        upstreams.extend(b.servers.into_iter().map(|s| s.server_id));
    }
    let virtual_mcp = VirtualMcpCard {
        total: vmcp_rows.len(),
        tools,
        upstreams: upstreams.len(),
    };

    // Virtual keys: all rows; expiring this week = Active in (now, now+7d].
    let now = OffsetDateTime::now_utc();
    let week_end = now + Duration::days(7);
    let keys = vrepo.list_keys().await?;
    let mut expiring_this_week = 0usize;
    for key in &keys {
        if key.status_at(now) != KeyStatus::Active {
            continue;
        }
        let Some(expires_at) = &key.expires_at else {
            continue;
        };
        let Ok(expires) = OffsetDateTime::parse(expires_at, &Rfc3339) else {
            continue;
        };
        if expires > now && expires <= week_end {
            expiring_this_week += 1;
        }
    }
    let virtual_keys = VirtualKeysCard {
        total: keys.len(),
        expiring_this_week,
    };

    // Requests today: gateway rows only, current UTC day.
    let today: TodaySummary = state.events.today_summary(&current_utc_day()).await?;
    let error_rate = if today.total > 0 {
        today.errors as f64 / today.total as f64
    } else {
        0.0
    };
    let requests_today = RequestsTodayCard {
        total: today.total,
        p95_ms: today.p95_ms,
        errors: today.errors,
        error_rate,
    };

    Ok(Json(DashboardSummary {
        servers,
        virtual_mcp,
        virtual_keys,
        requests_today,
    }))
}
