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

/// Declares a lowercase wire enum from one source list: `as_str`, `FromStr`,
/// `Display` and the serde names all come from the same `variant => "wire"`
/// pairs, so the spelling cannot drift between directions (DR16).
macro_rules! wire_enum {
    (
        $(#[$meta:meta])*
        pub enum $name:ident {
            $($variant:ident => $wire:literal),+ $(,)?
        }
        unknown: $label:literal
    ) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
        pub enum $name {
            $(
                #[serde(rename = $wire)]
                $variant,
            )+
        }

        impl $name {
            /// Lowercase wire/DB spelling.
            pub fn as_str(&self) -> &'static str {
                match self {
                    $(Self::$variant => $wire,)+
                }
            }
        }

        impl FromStr for $name {
            type Err = FmcpError;

            fn from_str(s: &str) -> Result<Self, Self::Err> {
                match s {
                    $($wire => Ok(Self::$variant),)+
                    other => Err(FmcpError::Config(format!(
                        concat!("unknown ", $label, ": {}"),
                        other
                    ))),
                }
            }
        }

        impl std::fmt::Display for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str(self.as_str())
            }
        }
    };
}

wire_enum! {
    /// Severity of one event-log row. Serializes lowercase (`debug`/`info`/`warn`/`error`).
    pub enum EventLevel {
        Debug => "debug",
        Info => "info",
        Warn => "warn",
        Error => "error",
    }
    unknown: "event level"
}

impl EventLevel {
    /// All four levels in filter-menu order (most severe first is the UI's
    /// job); the fixed order here keeps facet construction deterministic.
    pub const ALL: [EventLevel; 4] = [
        EventLevel::Debug,
        EventLevel::Info,
        EventLevel::Warn,
        EventLevel::Error,
    ];
}

wire_enum! {
    /// Row family of an `events` row: supervisor/runtime lifecycle or an
    /// authenticated gateway request.
    pub enum EventKind {
        Lifecycle => "lifecycle",
        Gateway => "gateway",
    }
    unknown: "event kind"
}

wire_enum! {
    /// Arrival route kind of a gateway request.
    pub enum EndpointKind {
        Server => "server",
        Vmcp => "vmcp",
        Union => "union",
    }
    unknown: "event endpoint"
}

wire_enum! {
    /// Result family of a gateway request, used for `Requests today` errors.
    pub enum EventOutcome {
        Ok => "ok",
        Error => "error",
    }
    unknown: "event outcome"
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
    /// Selected upstream account id on gateway tool-call rows; `None` on
    /// lifecycle rows and rows with no selected account.
    pub account_id: Option<String>,
    /// Frozen account display-name snapshot captured at emit time; survives
    /// account rename or deletion; `None` when `account_id` is `None`.
    pub account_label: Option<String>,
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
    pub account_id: Option<String>,
    pub account_label: Option<String>,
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
            account_id: None,
            account_label: None,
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
            account_id: None,
            account_label: None,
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
    fn every_variant_round_trips_wire_and_json() {
        macro_rules! check {
            ($ty:ty, $text:expr, $value:expr) => {{
                assert_eq!($value.as_str(), $text);
                assert_eq!($value.to_string(), $text);
                let parsed: $ty = $text.parse().unwrap();
                assert_eq!(parsed, $value);
                let json = serde_json::to_string(&$value).unwrap();
                assert_eq!(json, format!("\"{}\"", $text));
                let back: $ty = serde_json::from_str(&json).unwrap();
                assert_eq!(back, $value);
            }};
        }
        for (text, level) in [
            ("debug", EventLevel::Debug),
            ("info", EventLevel::Info),
            ("warn", EventLevel::Warn),
            ("error", EventLevel::Error),
        ] {
            check!(EventLevel, text, level);
        }
        for (text, kind) in [
            ("lifecycle", EventKind::Lifecycle),
            ("gateway", EventKind::Gateway),
        ] {
            check!(EventKind, text, kind);
        }
        for (text, endpoint) in [
            ("server", EndpointKind::Server),
            ("vmcp", EndpointKind::Vmcp),
            ("union", EndpointKind::Union),
        ] {
            check!(EndpointKind, text, endpoint);
        }
        for (text, outcome) in [("ok", EventOutcome::Ok), ("error", EventOutcome::Error)] {
            check!(EventOutcome, text, outcome);
        }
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
            account_id: None,
            account_label: None,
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
        assert!(lifecycle.account_id.is_none());
        assert!(lifecycle.account_label.is_none());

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
        assert_eq!(gateway.account_id, None);
        assert_eq!(gateway.account_label, None);
        assert_eq!(gateway.message, "tools/call demo completed");

        let clamped = NewEvent::gateway(&ctx, EventLevel::Debug, -5, EventOutcome::Ok, "x");
        assert_eq!(
            clamped.duration_ms,
            Some(0),
            "negative durations clamp to 0"
        );
    }
}
