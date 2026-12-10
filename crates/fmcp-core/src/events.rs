//! Event log domain types + sink trait (plan 04 task 4 / T26).
//!
//! The upstream supervisor lives in `fmcp-mcp`, which cannot depend on
//! `fmcp-store` (the store depends on it). So the event types and the
//! [`EventSink`] trait live here in `fmcp-core`: the supervisor emits
//! through the trait, and `fmcp-store::events::EventsRepo` is the
//! production sink. Detail strings must be client-safe (stable error
//! codes, never raw upstream payloads) — they are persisted and shown
//! to the admin in the Logs page.

use std::future::Future;
use std::pin::Pin;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

use crate::error::FmcpError;

/// Severity of one event-log row. Serializes lowercase (`info`/`warn`/`error`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EventLevel {
    Info,
    Warn,
    Error,
}

impl EventLevel {
    /// Lowercase wire/DB spelling.
    pub fn as_str(&self) -> &'static str {
        match self {
            EventLevel::Info => "info",
            EventLevel::Warn => "warn",
            EventLevel::Error => "error",
        }
    }
}

impl FromStr for EventLevel {
    type Err = FmcpError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "info" => Ok(EventLevel::Info),
            "warn" => Ok(EventLevel::Warn),
            "error" => Ok(EventLevel::Error),
            other => Err(FmcpError::Config(format!("unknown event level: {other}"))),
        }
    }
}

impl std::fmt::Display for EventLevel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// One persisted event-log row (`events` table, migration 0008).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Event {
    pub id: i64,
    /// RFC3339 timestamp, stamped by the repo on append.
    pub at: String,
    pub level: EventLevel,
    /// Upstream server id the event belongs to; `None` for global events.
    pub server_id: Option<String>,
    pub message: String,
    /// Optional client-safe diagnostic detail (stable codes only).
    pub detail: Option<String>,
}

/// Event under construction: the repo stamps `id`/`at` on append.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewEvent {
    pub level: EventLevel,
    pub server_id: Option<String>,
    pub message: String,
    pub detail: Option<String>,
}

/// Where lifecycle events go. Implemented by the store repo (production)
/// and by test recorders; the supervisor only knows this trait.
pub trait EventSink: Send + Sync {
    fn append(
        &self,
        event: NewEvent,
    ) -> Pin<Box<dyn Future<Output = Result<(), FmcpError>> + Send + '_>>;
}

/// Sink that drops every event (manager default when no repo is wired).
#[derive(Debug, Clone, Copy, Default)]
pub struct NoopSink;

impl EventSink for NoopSink {
    fn append(
        &self,
        _event: NewEvent,
    ) -> Pin<Box<dyn Future<Output = Result<(), FmcpError>> + Send + '_>> {
        Box::pin(async { Ok(()) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn level_parsing_and_spelling() {
        for (text, level) in [
            ("info", EventLevel::Info),
            ("warn", EventLevel::Warn),
            ("error", EventLevel::Error),
        ] {
            assert_eq!(EventLevel::from_str(text).unwrap(), level);
            assert_eq!(level.to_string(), text);
            assert_eq!(level.as_str(), text);
        }
        assert!(EventLevel::from_str("bogus").is_err());
        assert!(EventLevel::from_str("").is_err());
        assert!(EventLevel::from_str("INFO").is_err(), "lowercase only");
    }

    #[test]
    fn event_json_roundtrip() {
        let event = Event {
            id: 7,
            at: "2026-12-10T00:00:00Z".into(),
            level: EventLevel::Warn,
            server_id: Some("srv-1".into()),
            message: "reconnecting".into(),
            detail: Some("upstream_unavailable".into()),
        };
        let json = serde_json::to_string(&event).unwrap();
        assert!(json.contains("\"level\":\"warn\""), "{json}");
        let back: Event = serde_json::from_str(&json).unwrap();
        assert_eq!(back, event);
    }
}
