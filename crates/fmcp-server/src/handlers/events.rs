//! REST handler for the event log (`GET /api/events`, contracts §23).
//!
//! Admin-only. Returns one UTC day of events as an envelope: newest-first
//! items, exact `total` / `filtered_total`, and cross-filtered facet counts
//! for the three Logs filter menus. Query: `limit` (default 100, clamped to
//! 1..1000), `level` (`debug|info|warn|error`), `source`
//! (`server:<id>`, `vmcp:<id>`, `union`, `gateway`), `virtual_key_id`,
//! `account_id`, `day` (`YYYY-MM-DD`, default today UTC), legacy
//! `server_id=<id>` (equals `source=server:<id>`; disagreeing with `source`
//! is `400 invalid_filter`).
//! Unknown params are ignored.

use std::str::FromStr;

use axum::Json;
use axum::extract::{Query, State};
use axum::http::StatusCode;
use serde::Deserialize;

use fmcp_core::events::EventLevel;
use fmcp_store::events::{EventFilter, EventList, EventSource, current_utc_day, day_bounds};

use crate::api_error::ApiError;
use crate::middleware::AuthedAdmin;
use crate::state::AppState;

/// Default page size when `limit` is absent.
const DEFAULT_LIMIT: u32 = 100;
/// Hard cap: larger requests are clamped, not rejected.
const MAX_LIMIT: u32 = 1_000;

#[derive(Debug, Deserialize)]
pub struct EventQuery {
    pub limit: Option<String>,
    pub level: Option<String>,
    pub source: Option<String>,
    pub virtual_key_id: Option<String>,
    pub account_id: Option<String>,
    pub day: Option<String>,
    /// Legacy alias for `source=server:<id>`.
    pub server_id: Option<String>,
}

/// `GET /api/events?limit=&level=&source=&virtual_key_id=&day=` — the §23
/// envelope for one UTC day.
pub async fn list(
    State(state): State<AppState>,
    _admin: AuthedAdmin,
    Query(query): Query<EventQuery>,
) -> Result<Json<EventList>, ApiError> {
    let limit = parse_limit(query.limit.as_deref())?;
    let level = match query.level.as_deref() {
        Some(text) => Some(EventLevel::from_str(text).map_err(|_| {
            ApiError::new(
                StatusCode::BAD_REQUEST,
                "invalid_level",
                "level must be one of: debug, info, warn, error.",
            )
        })?),
        None => None,
    };
    let day = match query.day.as_deref() {
        Some(text) => {
            day_bounds(text).map_err(|_| {
                ApiError::new(
                    StatusCode::BAD_REQUEST,
                    "invalid_day",
                    "day must be YYYY-MM-DD.",
                )
            })?;
            text.to_owned()
        }
        None => current_utc_day(),
    };
    let source = parse_source(query.source.as_deref(), query.server_id.as_deref())?;
    let filter = EventFilter {
        day,
        limit,
        level,
        source,
        virtual_key_id: query.virtual_key_id.clone().filter(|k| !k.is_empty()),
        account_id: query.account_id.clone().filter(|a| !a.is_empty()),
    };
    let list = state.events.list(&filter).await.map_err(ApiError::from)?;
    Ok(Json(list))
}

/// Resolve `source` + legacy `server_id` into one axis value. Both given
/// and disagreeing is `400 invalid_filter`; `source` wins only when
/// `server_id` is absent.
fn parse_source(
    source: Option<&str>,
    server_id: Option<&str>,
) -> Result<Option<EventSource>, ApiError> {
    let from_source = match source {
        Some(raw) => Some(EventSource::parse(raw).ok_or_else(invalid_source)?),
        None => None,
    };
    let from_server_id = match server_id {
        Some(id) if !id.is_empty() => Some(EventSource::Server(id.to_owned())),
        Some(_) => return Err(invalid_source()),
        None => None,
    };
    match (from_source, from_server_id) {
        (Some(src), Some(alias)) if src != alias => Err(invalid_filter()),
        (Some(src), _) => Ok(Some(src)),
        (None, Some(alias)) => Ok(Some(alias)),
        (None, None) => Ok(None),
    }
}

fn invalid_source() -> ApiError {
    ApiError::new(
        StatusCode::BAD_REQUEST,
        "invalid_source",
        "source must be server:<id>, vmcp:<id>, union or gateway.",
    )
}

fn invalid_filter() -> ApiError {
    ApiError::new(
        StatusCode::BAD_REQUEST,
        "invalid_filter",
        "source and server_id must agree.",
    )
}

fn parse_limit(raw: Option<&str>) -> Result<u32, ApiError> {
    let Some(raw) = raw else {
        return Ok(DEFAULT_LIMIT);
    };
    let parsed: u32 = raw.parse().map_err(|_| {
        ApiError::new(
            StatusCode::BAD_REQUEST,
            "invalid_limit",
            "limit must be a positive integer.",
        )
    })?;
    if parsed == 0 {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "invalid_limit",
            "limit must be a positive integer.",
        ));
    }
    Ok(parsed.min(MAX_LIMIT))
}
