//! /health — liveness probe, no auth.

use axum::Json;
use serde::Serialize;

#[derive(Debug, Serialize)]
pub struct Health {
    pub status: &'static str,
}

/// Unconditional liveness: reaching this handler proves the process is up.
pub async fn health() -> Json<Health> {
    Json(Health { status: "ok" })
}
