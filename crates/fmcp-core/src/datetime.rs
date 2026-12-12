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
        // RFC3339 shape: `YYYY-MM-DDTHH:MM:SS[.frac]Z` — the `Z` suffix is
        // what makes it UTC; an offset form (or a space separator) would
        // silently break consumers comparing timestamps lexicographically.
        assert!(now.ends_with('Z'), "must be UTC (Z suffix): {now}");
        assert_eq!(
            now.matches('T').count(),
            1,
            "exactly one T separator: {now}"
        );
        // `YYYY-MM-DDTHH:MM:SS` is 19 chars; a shorter string means the
        // formatter contract already changed — fail here, not on a slice.
        assert!(now.len() >= 20, "RFC3339 too short to slice: {now}");
        let frac = now[19..now.len() - 1].strip_prefix('.');
        match frac {
            None => assert_eq!(now.len(), 20, "second precision without fraction: {now}"),
            Some(f) => assert!(
                !f.is_empty() && f.bytes().all(|b| b.is_ascii_digit()),
                "fraction must be digits only: {now}"
            ),
        }
        let parsed = OffsetDateTime::parse(&now, &Rfc3339).unwrap();
        assert!(parsed.year() >= 2020);
    }
}
