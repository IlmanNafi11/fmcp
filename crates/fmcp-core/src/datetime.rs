//! Shared RFC3339 timestamp formatting (one implementation for the workspace).

use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

/// Current UTC time formatted as RFC3339. Formatting a valid UTC timestamp
/// never fails in practice; an empty string is returned as the fallback so
/// callers that need infallible boot paths stay panic-free.
pub fn now_rfc3339() -> String {
    OffsetDateTime::now_utc()
        .format(&Rfc3339)
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn now_rfc3339_is_parseable_and_utc() {
        let now = now_rfc3339();
        assert!(!now.is_empty());
        let parsed = OffsetDateTime::parse(&now, &Rfc3339).unwrap();
        assert!(parsed.year() >= 2020);
    }
}
