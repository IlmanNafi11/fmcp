//! REST handler for the event log (`GET /api/events`, plan 04 task 4 / T26).
//!
//! Admin-only. Query: `limit` (default 100, max 1000), `server_id`,
//! `level` (`info`/`warn`/`error`). Invalid `limit`/`level` → 400 with a
//! stable code; unknown params are ignored.

use std::str::FromStr;

use axum::Json;
use axum::extract::{Query, State};
use axum::http::StatusCode;
use serde::Deserialize;

use fmcp_core::events::{Event, EventLevel};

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
    pub server_id: Option<String>,
    pub level: Option<String>,
}

/// `GET /api/events?limit=&server_id=&level=` — newest first.
pub async fn list(
    State(state): State<AppState>,
    _admin: AuthedAdmin,
    Query(query): Query<EventQuery>,
) -> Result<Json<Vec<Event>>, ApiError> {
    let limit = parse_limit(query.limit.as_deref())?;
    let level = match query.level.as_deref() {
        Some(text) => Some(EventLevel::from_str(text).map_err(|_| {
            ApiError::new(
                StatusCode::BAD_REQUEST,
                "invalid_level",
                "level must be one of: info, warn, error.",
            )
        })?),
        None => None,
    };
    let source = query.server_id.as_deref().map(|id| {
        fmcp_store::events::EventSource::parse(&format!("server:{id}"))
            .expect("server: prefix always parses")
    });
    let list = state
        .events
        .list(&fmcp_store::events::EventFilter {
            day: fmcp_store::events::current_utc_day(),
            limit,
            level,
            source,
            virtual_key_id: None,
        })
        .await
        .map_err(ApiError::from)?;
    Ok(Json(list.items))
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
