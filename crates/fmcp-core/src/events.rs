//! Event log domain types + sink trait (plan 04 task 4 / T26, ADR-011).
//!
//! The upstream supervisor lives in `fmcp-mcp`, which cannot depend on
//! `fmcp-store` (the store depends on it). So the event types and the
//! [`EventSink`] trait live here in `fmcp-core`: the supervisor emits
//! through the trait, and `fmcp-store::events::EventsRepo` is the
//! production sink. Detail strings must be client-safe (stable error
//! codes, never raw upstream payloads) — they are persisted and shown
//! to the admin in the Logs page.
//!
//! One row family is either a `lifecycle` event (supervisor/runtime) or a
//! `gateway` request event (authenticated MCP request). Gateway rows carry
//! the frozen virtual-key label snapshot and request timing; lifecycle rows
//! carry none of those.

use std::future::Future;
use std::pin::Pin;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

use crate::error::FmcpError;

/// Severity of one event-log row. Serializes lowercase (`debug`/`info`/`warn`/`error`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EventLevel {
    Debug,
    Info,
    Warn,
    Error,
}

impl EventLevel {
    /// Lowercase wire/DB spelling.
    pub fn as_str(&self) -> &'static str {
        match self {
            EventLevel::Debug => "debug",
            EventLevel::Info => "info",
            EventLevel::Warn => "warn",
            EventLevel::Error => "error",
        }
    }

    /// All four levels in filter-menu order (most severe first is the UI's
    /// job); the fixed order here keeps facet construction deterministic.
    pub const ALL: [EventLevel; 4] = [
        EventLevel::Debug,
        EventLevel::Info,
        EventLevel::Warn,
        EventLevel::Error,
    ];
}

impl FromStr for EventLevel {
    type Err = FmcpError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "debug" => Ok(EventLevel::Debug),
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

/// Row family of an `events` row: supervisor/runtime lifecycle or an
/// authenticated gateway request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EventKind {
    Lifecycle,
    Gateway,
}

impl EventKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            EventKind::Lifecycle => "lifecycle",
            EventKind::Gateway => "gateway",
        }
    }
}

impl FromStr for EventKind {
    type Err = FmcpError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "lifecycle" => Ok(EventKind::Lifecycle),
            "gateway" => Ok(EventKind::Gateway),
            other => Err(FmcpError::Config(format!("unknown event kind: {other}"))),
        }
    }
}

impl std::fmt::Display for EventKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Arrival route kind of a gateway request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EndpointKind {
    Server,
    Vmcp,
    Union,
}

impl EndpointKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            EndpointKind::Server => "server",
            EndpointKind::Vmcp => "vmcp",
            EndpointKind::Union => "union",
        }
    }
}

impl FromStr for EndpointKind {
    type Err = FmcpError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "server" => Ok(EndpointKind::Server),
            "vmcp" => Ok(EndpointKind::Vmcp),
            "union" => Ok(EndpointKind::Union),
            other => Err(FmcpError::Config(format!(
                "unknown event endpoint: {other}"
            ))),
        }
    }
}

impl std::fmt::Display for EndpointKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Result family of a gateway request, used for `Requests today` errors.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EventOutcome {
    Ok,
    Error,
}

impl EventOutcome {
    pub fn as_str(&self) -> &'static str {
        match self {
            EventOutcome::Ok => "ok",
            EventOutcome::Error => "error",
        }
    }
}

impl FromStr for EventOutcome {
    type Err = FmcpError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "ok" => Ok(EventOutcome::Ok),
            "error" => Ok(EventOutcome::Error),
            other => Err(FmcpError::Config(format!("unknown event outcome: {other}"))),
        }
    }
}

impl std::fmt::Display for EventOutcome {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// One persisted event-log row (`events` table, migration 0016).
///
/// Serializes as the `EventView` shape of contracts §23: every column is
/// present, with `null` for the fields a lifecycle row does not have.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Event {
    pub id: i64,
    /// RFC3339 timestamp, stamped by the repo on append.
    pub at: String,
    pub level: EventLevel,
    pub kind: EventKind,
    /// Upstream server id the event belongs to / that served the call.
    pub server_id: Option<String>,
    /// Virtual MCP id on a VMCP-originated path or rejection.
    pub vmcp_id: Option<String>,
    /// Arrival route kind of a gateway request; `None` on lifecycle rows.
    pub endpoint: Option<EndpointKind>,
    /// Authenticated virtual key id on gateway rows.
    pub virtual_key_id: Option<String>,
    /// Frozen `fmk_…xxxx` label snapshot; never token-derived.
    pub virtual_key_display_id: Option<String>,
    /// Server-side handling time of the MCP method, milliseconds.
    pub duration_ms: Option<i64>,
    pub outcome: Option<EventOutcome>,
    pub message: String,
    /// Optional client-safe diagnostic detail (stable codes only).
    pub detail: Option<String>,
}

/// Authenticated request context a gateway telemetry row is built from:
/// the key identity snapshot, the arrival endpoint kind and the resolved
/// target ids. Stamped by the server mount middleware and carried into the
/// inbound handler.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GatewayContext {
    pub endpoint: EndpointKind,
    pub server_id: Option<String>,
    pub vmcp_id: Option<String>,
    pub key_id: String,
    pub key_display_id: String,
}

/// Event under construction: the repo stamps `id`/`at` on append.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewEvent {
    pub level: EventLevel,
    pub kind: EventKind,
    pub server_id: Option<String>,
    pub vmcp_id: Option<String>,
    pub endpoint: Option<EndpointKind>,
    pub virtual_key_id: Option<String>,
    pub virtual_key_display_id: Option<String>,
    pub duration_ms: Option<i64>,
    pub outcome: Option<EventOutcome>,
    pub message: String,
    pub detail: Option<String>,
}

impl NewEvent {
    /// Supervisor/runtime lifecycle event: never carries gateway fields.
    pub fn lifecycle(
        level: EventLevel,
        server_id: Option<String>,
        message: String,
        detail: Option<String>,
    ) -> Self {
        Self {
            level,
            kind: EventKind::Lifecycle,
            server_id,
            vmcp_id: None,
            endpoint: None,
            virtual_key_id: None,
            virtual_key_display_id: None,
            duration_ms: None,
            outcome: None,
            message,
            detail,
        }
    }

    /// Authenticated gateway request event: carries the context snapshot,
    /// timing and outcome; lifecycle fields stay in the same row shape.
    pub fn gateway(
        context: &GatewayContext,
        level: EventLevel,
        duration_ms: i64,
        outcome: EventOutcome,
        message: impl Into<String>,
    ) -> Self {
        Self {
            level,
            kind: EventKind::Gateway,
            server_id: context.server_id.clone(),
            vmcp_id: context.vmcp_id.clone(),
            endpoint: Some(context.endpoint),
            virtual_key_id: Some(context.key_id.clone()),
            virtual_key_display_id: Some(context.key_display_id.clone()),
            duration_ms: Some(duration_ms.max(0)),
            outcome: Some(outcome),
            message: message.into(),
            detail: None,
        }
    }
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

/// Non-blocking sink for gateway telemetry rows. The inbound handler calls
/// `emit` on the response path and never awaits the writer; a full queue
/// drops the event at the sink implementation's discretion.
pub trait GatewaySink: Send + Sync {
    fn emit(&self, event: NewEvent);
}

/// Sink that drops every gateway event (handler default without telemetry).
#[derive(Debug, Clone, Copy, Default)]
pub struct NoopGatewaySink;

impl GatewaySink for NoopGatewaySink {
    fn emit(&self, _event: NewEvent) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn level_parsing_and_spelling() {
        for (text, level) in [
            ("debug", EventLevel::Debug),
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
    fn kind_endpoint_outcome_parsing_and_spelling() {
        for text in ["lifecycle", "gateway"] {
            assert_eq!(EventKind::from_str(text).unwrap().as_str(), text);
        }
        assert!(EventKind::from_str("other").is_err());
        for text in ["server", "vmcp", "union"] {
            assert_eq!(EndpointKind::from_str(text).unwrap().as_str(), text);
        }
        assert!(EndpointKind::from_str("gateway").is_err());
        for text in ["ok", "error"] {
            assert_eq!(EventOutcome::from_str(text).unwrap().as_str(), text);
        }
        assert!(EventOutcome::from_str("fail").is_err());
    }

    #[test]
    fn event_json_roundtrip() {
        let event = Event {
            id: 7,
            at: "2026-12-10T00:00:00Z".into(),
            level: EventLevel::Warn,
            kind: EventKind::Lifecycle,
            server_id: Some("srv-1".into()),
            vmcp_id: None,
            endpoint: None,
            virtual_key_id: None,
            virtual_key_display_id: None,
            duration_ms: None,
            outcome: None,
            message: "reconnecting".into(),
            detail: Some("upstream_unavailable".into()),
        };
        let json = serde_json::to_string(&event).unwrap();
        assert!(json.contains("\"level\":\"warn\""), "{json}");
        assert!(json.contains("\"kind\":\"lifecycle\""), "{json}");
        assert!(json.contains("\"outcome\":null"), "{json}");
        let back: Event = serde_json::from_str(&json).unwrap();
        assert_eq!(back, event);
    }

    #[test]
    fn constructors_set_row_family_fields() {
        let lifecycle = NewEvent::lifecycle(
            EventLevel::Info,
            Some("srv-1".into()),
            "connected".into(),
            None,
        );
        assert_eq!(lifecycle.kind, EventKind::Lifecycle);
        assert!(lifecycle.endpoint.is_none());
        assert!(lifecycle.virtual_key_id.is_none());
        assert!(lifecycle.virtual_key_display_id.is_none());
        assert!(lifecycle.duration_ms.is_none());
        assert!(lifecycle.outcome.is_none());
        assert!(lifecycle.vmcp_id.is_none());

        let ctx = GatewayContext {
            endpoint: EndpointKind::Union,
            server_id: Some("srv-1".into()),
            vmcp_id: None,
            key_id: "key-1".into(),
            key_display_id: "fmk_…4f2a".into(),
        };
        let gateway = NewEvent::gateway(
            &ctx,
            EventLevel::Info,
            41,
            EventOutcome::Ok,
            "tools/call demo completed",
        );
        assert_eq!(gateway.kind, EventKind::Gateway);
        assert_eq!(gateway.endpoint, Some(EndpointKind::Union));
        assert_eq!(gateway.virtual_key_id.as_deref(), Some("key-1"));
        assert_eq!(gateway.virtual_key_display_id.as_deref(), Some("fmk_…4f2a"));
        assert_eq!(gateway.duration_ms, Some(41));
        assert_eq!(gateway.outcome, Some(EventOutcome::Ok));
        assert_eq!(gateway.server_id.as_deref(), Some("srv-1"));
        assert_eq!(gateway.message, "tools/call demo completed");

        let clamped = NewEvent::gateway(&ctx, EventLevel::Debug, -5, EventOutcome::Ok, "x");
        assert_eq!(
            clamped.duration_ms,
            Some(0),
            "negative durations clamp to 0"
        );
    }
}
