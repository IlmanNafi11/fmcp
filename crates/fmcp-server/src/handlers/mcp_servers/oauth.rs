//! OAuth2 authorization-code handlers for upstream servers.
//!
//! `authorize` requires an authenticated admin and records that admin as
//! the flow initiator (passed to `OAuthFlow::begin_code_flow`).
//! The global `callback` is the IdP redirect target for every server:
//! it requires the initiating admin's session cookie (SameSite=Lax
//! carries it on the top-level GET redirect) and rejects any other/no
//! session with the generic 403 body, so the response never reveals
//! whether a flow exists or who started it. `POST /api/oauth/complete`
//! is the authenticated paste-URL fallback sharing the same completion
//! path, bound to the calling admin.

use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use fmcp_core::error::FmcpError;
use fmcp_core::net::percent_decode_form;
use fmcp_mcp::types::AuthMode;
use serde::Deserialize;

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use super::apply_change;
use crate::api_error::{ApiError, forbidden, validation};
use crate::middleware::{AuthedAdmin, resolve_admin_from_cookie};
use crate::state::AppState;

/// Failed completion attempts tolerated per admin inside the window
/// before further attempts are refused with the same generic surface
/// (ship#3 L3). Legitimate retries are rare and successes are never
/// counted, so this bounds state-guessing without punishing the
/// initiating admin's slow IdP redirects.
const MAX_OAUTH_ATTEMPTS: usize = 10;
const OAUTH_ATTEMPT_WINDOW: Duration = Duration::from_secs(60);
/// Sweep stale admin entries once the map grows past this size.
const OAUTH_SWEEP_THRESHOLD: usize = 1024;

#[derive(Default)]
struct AttemptState {
    failures: Vec<Instant>,
    in_flight: usize,
}

/// Clock seam for the throttle so window expiry and sweeping can be
/// tested deterministically without sleeping.
type Clock = Arc<dyn Fn() -> Instant + Send + Sync>;

/// Per-admin failed-completion throttle for the global callback and
/// the paste endpoint. In-memory only (process restart clears it —
/// pending flows die with the process too, so no state survives to
/// guess against).
pub struct OAuthAttemptThrottle {
    failures: Mutex<HashMap<String, AttemptState>>,
    now: Clock,
}

impl Default for OAuthAttemptThrottle {
    fn default() -> Self {
        Self::new()
    }
}

impl OAuthAttemptThrottle {
    pub fn new() -> Self {
        Self::with_clock(Arc::new(Instant::now))
    }

    fn with_clock(now: Clock) -> Self {
        Self {
            failures: Mutex::new(HashMap::new()),
            now,
        }
    }

    fn now(&self) -> Instant {
        (self.now)()
    }

    /// Reserve one completion attempt atomically. Reservations bound
    /// concurrent requests as well as the number of retained failures.
    pub fn begin_attempt(&self, admin_id: &str) -> bool {
        let mut map = self.failures.lock().unwrap_or_else(|p| p.into_inner());
        if map.len() >= OAUTH_SWEEP_THRESHOLD {
            let now = self.now();
            map.retain(|_, state| {
                state
                    .failures
                    .retain(|t| now.duration_since(*t) < OAUTH_ATTEMPT_WINDOW);
                !state.failures.is_empty() || state.in_flight > 0
            });
        }
        let state = map.entry(admin_id.to_string()).or_default();
        let now = self.now();
        state
            .failures
            .retain(|t| now.duration_since(*t) < OAUTH_ATTEMPT_WINDOW);
        if state.failures.len() + state.in_flight >= MAX_OAUTH_ATTEMPTS {
            return false;
        }
        state.in_flight += 1;
        true
    }

    /// Release a reservation, adding a timestamp only for failed attempts.
    pub fn finish_attempt(&self, admin_id: &str, failed: bool) {
        let mut map = self.failures.lock().unwrap_or_else(|p| p.into_inner());
        let Some(state) = map.get_mut(admin_id) else {
            return;
        };
        state.in_flight = state.in_flight.saturating_sub(1);
        if failed {
            state.failures.push(self.now());
        }
        if state.failures.is_empty() && state.in_flight == 0 {
            map.remove(admin_id);
        }
    }

    #[cfg(test)]
    pub fn is_limited(&self, admin_id: &str) -> bool {
        let mut map = self.failures.lock().unwrap_or_else(|p| p.into_inner());
        let now = self.now();
        let Some(state) = map.get_mut(admin_id) else {
            return false;
        };
        state
            .failures
            .retain(|t| now.duration_since(*t) < OAUTH_ATTEMPT_WINDOW);
        state.failures.len() + state.in_flight >= MAX_OAUTH_ATTEMPTS
    }

    #[cfg(test)]
    fn tracked_admins(&self) -> usize {
        self.failures
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .len()
    }
}

/// Safe completion failure for the paste endpoint: never reveals
/// whether another admin's flow exists.
fn expired_or_invalid() -> ApiError {
    ApiError::new(
        StatusCode::BAD_REQUEST,
        "validation_error",
        "Authorization expired or invalid. Start authorization again.",
    )
}

/// Map a provider `error` query value onto the text surfaced to the
/// pasting admin. The value is attacker-controllable (anyone can get
/// an admin to paste a crafted redirect URL), so only the RFC 6749
/// §4.1.2.1 codes pass through verbatim; everything else collapses to
/// a generic reason (no control characters, no unbounded echo).
fn provider_error_reason(error: &str) -> &str {
    match error {
        "access_denied"
        | "invalid_request"
        | "unauthorized_client"
        | "unsupported_response_type"
        | "invalid_scope"
        | "server_error"
        | "temporarily_unavailable" => error,
        _ => "authorization failed",
    }
}

/// Build the flow record for one account: the server row with the
/// account's sealed `auth_config` substituted, so per-account client
/// registration and manual clients stay isolated per account.
async fn account_flow_record(
    state: &AppState,
    rec: &fmcp_mcp::types::McpServerRecord,
    account_id: &str,
) -> Result<fmcp_mcp::types::McpServerRecord, ApiError> {
    let account = state
        .accounts_repo()
        .get_for_server(&rec.id, account_id)
        .await?
        .ok_or_else(|| ApiError::from(FmcpError::NotFound(format!("account {account_id}"))))?;
    let secrets = state
        .accounts_repo()
        .secrets_for_account(&account.id)
        .await?;
    let mut flow_rec = rec.clone();
    flow_rec.auth_config = secrets.auth_config;
    Ok(flow_rec)
}

/// `POST /:id/oauth/authorize` → `{ authorize_url, account_id }`.
///
/// Server-level compatibility route: resolves to the server's primary
/// account. The authenticated admin is recorded as the flow initiator so
/// the callback can enforce that only they can complete it. Only
/// `oauth2_code` records may enter a code flow — a record without a
/// stored `oauth2` block is DCR-eligible (automatic client registration
/// at authorize time); every other auth mode is rejected so a stray
/// stored client can never mint/complete a code flow.
pub async fn oauth_authorize(
    State(state): State<AppState>,
    admin: AuthedAdmin,
    Path(id): Path<String>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let rec = state
        .mcp_servers_repo()
        .get(&id)
        .await?
        .ok_or_else(|| ApiError::from(FmcpError::NotFound(format!("mcp server {id}"))))?;
    if rec.auth_mode != AuthMode::OAuth2Code {
        return Err(validation(
            "auth_mode",
            "authorization is only available for oauth2_code servers",
        ));
    }
    match state.accounts_repo().primary_for_server(&id).await? {
        Some(account) => {
            let flow_rec = account_flow_record(&state, &rec, &account.id).await?;
            let pending = state
                .oauth_flow()
                .begin_code_flow_for_account(&flow_rec, &admin.id, &id, &account.id)
                .await
                .map_err(FmcpError::from)?;
            Ok(Json(serde_json::json!({
                "authorize_url": pending.authorize_url,
                "account_id": account.id,
            })))
        }
        None => {
            let pending = state
                .oauth_flow()
                .begin_code_flow(&rec, &admin.id, &id)
                .await
                .map_err(FmcpError::from)?;
            Ok(Json(serde_json::json!({
                "authorize_url": pending.authorize_url,
                "account_id": id,
            })))
        }
    }
}

/// `POST /:id/accounts/{account_id}/oauth/authorize` →
/// `{ authorize_url, account_id }`.
///
/// Starts (or restarts in place) an authorization-code flow for one
/// account. The account id travels with the pending state, so the
/// callback/complete writes only this account's credential row and never
/// fans out to sibling accounts.
pub async fn oauth_authorize_account(
    State(state): State<AppState>,
    admin: AuthedAdmin,
    Path((id, account_id)): Path<(String, String)>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let rec = state
        .mcp_servers_repo()
        .get(&id)
        .await?
        .ok_or_else(|| ApiError::from(FmcpError::NotFound(format!("mcp server {id}"))))?;
    if rec.auth_mode != AuthMode::OAuth2Code {
        return Err(validation(
            "auth_mode",
            "authorization is only available for oauth2_code servers",
        ));
    }
    let flow_rec = account_flow_record(&state, &rec, &account_id).await?;
    let pending = state
        .oauth_flow()
        .begin_code_flow_for_account(&flow_rec, &admin.id, &id, &account_id)
        .await
        .map_err(FmcpError::from)?;
    Ok(Json(serde_json::json!({
        "authorize_url": pending.authorize_url,
        "account_id": account_id,
    })))
}

/// Shared completion tail: exchange the code by state for `admin_id`,
/// then reconnect an enabled server via `apply_change(Updated)` so the
/// fresh token takes effect without a restart. Completion errors are
/// returned raw for each handler to map onto its failure surface; a
/// failed apply after a saved token is the `saved_not_applied` 500.
async fn complete_and_apply(
    state: &AppState,
    admin_id: &str,
    code: &str,
    flow_state: &str,
) -> Result<(String, String), ApiError> {
    let (server_id, account_id) = state
        .oauth_flow()
        .complete_code_flow_for_account(admin_id, code, flow_state)
        .await
        .map_err(FmcpError::from)?;
    let enabled = state
        .mcp_servers_repo()
        .get(&server_id)
        .await?
        .map(|rec| rec.enabled)
        .unwrap_or(false);
    if enabled {
        if state.accounts_repo().get(&account_id).await?.is_some() {
            super::apply_account_change(state, &account_id, fmcp_mcp::manager::Change::Updated)
                .await?;
        } else {
            apply_change(state, &server_id, fmcp_mcp::manager::Change::Updated).await?;
        }
    }
    Ok((server_id, account_id))
}

/// Parsed callback parameters (`code`/`state`/`error`, form-decoded).
struct CallbackParams {
    code: Option<String>,
    state: Option<String>,
    error: Option<String>,
}

/// Parse a raw query string into callback parameters. Empty-after-decode
/// counts as missing (existing rule: an empty code must never consume
/// the pending flow in a token exchange).
fn parse_callback_params(query: &str) -> CallbackParams {
    let mut params = CallbackParams {
        code: None,
        state: None,
        error: None,
    };
    for pair in query.split('&') {
        if let Some((k, v)) = pair.split_once('=') {
            let decoded = percent_decode_form(v);
            match k {
                "code" if !decoded.is_empty() => params.code = Some(decoded),
                "state" if !decoded.is_empty() => params.state = Some(decoded),
                "error" if !decoded.is_empty() => params.error = Some(decoded),
                _ => {}
            }
        }
    }
    params
}

/// `GET /api/oauth/callback?code=&state=` → 302 to the UI.
///
/// The flow is identified by `state` alone (sha256 lookup inside
/// fmcp-mcp); initiator enforcement is atomic in
/// `complete_code_flow_by_state`. A missing/invalid cookie, wrong
/// admin, or unknown state is a generic 403 — never distinguishing
/// "no flow" from "wrong admin", and never burning the real flow.
pub async fn oauth_callback(
    State(state): State<AppState>,
    headers: HeaderMap,
    axum::extract::RawQuery(raw_query): axum::extract::RawQuery,
) -> Result<Response, ApiError> {
    let caller = resolve_admin_from_cookie(&state, &headers)
        .await
        .ok_or_else(forbidden)?;
    let params = parse_callback_params(&raw_query.unwrap_or_default());
    let (Some(code), Some(flow_state)) = (params.code, params.state) else {
        return Err(forbidden());
    };
    if !state
        .oauth_flow()
        .has_state_for_admin(&flow_state, &caller.id)
        .await
        || !state.oauth_throttle.begin_attempt(&caller.id)
    {
        return Err(forbidden());
    }
    if let Err(e) = complete_and_apply(&state, &caller.id, &code, &flow_state).await {
        tracing::warn!(status = %e.status, error = %e, "oauth: callback completion failed");
        if e.body.error.code == "saved_not_applied" {
            // The token was saved and the flow consumed; the only gap is
            // the live reconnect. Surface it to the UI instead of
            // collapsing it into the generic 403.
            state.oauth_throttle.finish_attempt(&caller.id, false);
            return Ok((
                StatusCode::FOUND,
                [("Location", "/workspace/servers?reauth=saved_not_applied")],
            )
                .into_response());
        }
        state.oauth_throttle.finish_attempt(&caller.id, true);
        return Err(forbidden());
    }
    state.oauth_throttle.finish_attempt(&caller.id, false);
    // Back to the servers page; the UI refetches and sees the new status.
    Ok((
        StatusCode::FOUND,
        [("Location", "/workspace/servers?reauth=ok")],
    )
        .into_response())
}

/// `POST /api/oauth/complete` body: the redirect URL (or raw query
/// string) the admin pasted after signing in.
#[derive(Deserialize)]
pub struct CompleteInput {
    pub url: String,
}

/// Extract the query string from a pasted value: parse it as an absolute
/// URL and use its query, otherwise treat the whole string as a raw
/// query string.
fn query_of_pasted(value: &str) -> String {
    let trimmed = value.trim();
    match url::Url::parse(trimmed) {
        Ok(parsed) => parsed.query().unwrap_or_default().to_string(),
        Err(_) => trimmed.to_string(),
    }
}

/// `POST /api/oauth/complete` → `{"status":"complete"}`.
///
/// Bound to the calling admin: only the initiator can complete, and a
/// wrong-admin or unknown-state paste gets the same safe 400 without
/// consuming the real flow. A provider `error` param is sanitized and
/// leaves the flow usable for a retry.
pub async fn oauth_complete(
    State(state): State<AppState>,
    admin: AuthedAdmin,
    Json(input): Json<CompleteInput>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let params = parse_callback_params(&query_of_pasted(&input.url));
    if let Some(error) = params.error {
        // A provider denial is a real failed authorization only when it
        // references a live flow owned by this admin. A crafted paste
        // with a random/absent state must not drain the admin's budget.
        let matches_live_flow = match params.state.as_deref() {
            Some(flow_state) => {
                state
                    .oauth_flow()
                    .has_state_for_admin(flow_state, &admin.id)
                    .await
            }
            None => false,
        };
        if matches_live_flow {
            if !state.oauth_throttle.begin_attempt(&admin.id) {
                return Err(expired_or_invalid());
            }
            state.oauth_throttle.finish_attempt(&admin.id, true);
        }
        return Err(validation(
            "url",
            &format!(
                "The provider did not grant access: {}",
                provider_error_reason(&error)
            ),
        ));
    }
    let (Some(code), Some(flow_state)) = (params.code, params.state) else {
        return Err(validation("url", "missing code or state in pasted URL"));
    };
    if !state.oauth_throttle.begin_attempt(&admin.id) {
        return Err(expired_or_invalid());
    }
    let completion = match complete_and_apply(&state, &admin.id, &code, &flow_state).await {
        Ok(done) => Ok(done),
        Err(e) => {
            tracing::warn!(status = %e.status, error = %e, "oauth: pasted OAuth completion failed");
            if e.body.error.code == "saved_not_applied" {
                state.oauth_throttle.finish_attempt(&admin.id, false);
                return Err(e);
            }
            state.oauth_throttle.finish_attempt(&admin.id, true);
            Err(expired_or_invalid())
        }
    };
    let (_server_id, account_id) = completion?;
    state.oauth_throttle.finish_attempt(&admin.id, false);
    Ok(Json(serde_json::json!({
        "status": "complete",
        "account_id": account_id,
    })))
}

#[cfg(test)]
mod tests {
    use fmcp_core::net::percent_decode_form as percent_decode;

    use super::{
        CompleteInput, MAX_OAUTH_ATTEMPTS, OAUTH_SWEEP_THRESHOLD, OAuthAttemptThrottle,
        parse_callback_params, provider_error_reason, query_of_pasted,
    };

    /// Ship#3 L3: failures accumulate per admin and trip the limit
    /// exactly at the budget; other admins are unaffected.
    #[test]
    fn oauth_throttle_trips_at_budget_per_admin() {
        let throttle = OAuthAttemptThrottle::new();
        assert!(!throttle.is_limited("admin-1"));
        for _ in 0..MAX_OAUTH_ATTEMPTS - 1 {
            assert!(throttle.begin_attempt("admin-1"));
            throttle.finish_attempt("admin-1", true);
        }
        assert!(!throttle.is_limited("admin-1"), "budget not yet hit");
        assert!(throttle.begin_attempt("admin-1"));
        throttle.finish_attempt("admin-1", true);
        assert!(throttle.is_limited("admin-1"), "budget exhausted");
        assert!(!throttle.is_limited("admin-2"), "per-admin isolation");
    }

    #[test]
    fn oauth_throttle_reserves_budget_atomically_for_concurrent_attempts() {
        let throttle = std::sync::Arc::new(OAuthAttemptThrottle::new());
        let accepted = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        std::thread::scope(|scope| {
            for _ in 0..(MAX_OAUTH_ATTEMPTS * 8) {
                let throttle = throttle.clone();
                let accepted = accepted.clone();
                scope.spawn(move || {
                    if throttle.begin_attempt("admin-1") {
                        accepted.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                        throttle.finish_attempt("admin-1", true);
                    }
                });
            }
        });
        assert_eq!(
            accepted.load(std::sync::atomic::Ordering::SeqCst),
            MAX_OAUTH_ATTEMPTS
        );
        assert!(throttle.is_limited("admin-1"));
    }

    #[test]
    fn oauth_throttle_does_not_charge_successful_attempts() {
        let throttle = OAuthAttemptThrottle::new();
        for _ in 0..MAX_OAUTH_ATTEMPTS {
            assert!(throttle.begin_attempt("admin-1"));
            throttle.finish_attempt("admin-1", false);
        }
        assert!(!throttle.is_limited("admin-1"));
    }

    /// Injectable clock pins the 60s window boundary and the sweep:
    /// failures at t=0 release exactly at t=60s, and stale admin entries
    /// are dropped once the map passes the sweep threshold.
    #[test]
    fn oauth_throttle_window_expires_and_sweeps_stale_admins() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicU64, Ordering};
        use std::time::{Duration, Instant};

        let base = Instant::now();
        let millis = Arc::new(AtomicU64::new(0));
        let clock_millis = millis.clone();
        let throttle = OAuthAttemptThrottle::with_clock(Arc::new(move || {
            base + Duration::from_millis(clock_millis.load(Ordering::SeqCst))
        }));

        for _ in 0..MAX_OAUTH_ATTEMPTS {
            assert!(throttle.begin_attempt("admin-window"));
            throttle.finish_attempt("admin-window", true);
        }
        assert!(throttle.is_limited("admin-window"));

        // One millisecond before the window closes the budget is still
        // exhausted; at exactly 60s the failures age out.
        millis.store(59_999, Ordering::SeqCst);
        assert!(throttle.is_limited("admin-window"));
        millis.store(60_000, Ordering::SeqCst);
        assert!(!throttle.is_limited("admin-window"));
        assert!(throttle.begin_attempt("admin-window"));
        throttle.finish_attempt("admin-window", false);

        // Seed stale admins up to the sweep threshold, advance past the
        // window, and verify the next begin prunes them.
        for i in 0..OAUTH_SWEEP_THRESHOLD {
            let admin = format!("stale-{i}");
            assert!(throttle.begin_attempt(&admin));
            throttle.finish_attempt(&admin, true);
        }
        assert_eq!(
            throttle.tracked_admins(),
            OAUTH_SWEEP_THRESHOLD,
            "all admins tracked before the sweep"
        );
        millis.store(120_000, Ordering::SeqCst);
        assert!(throttle.begin_attempt("fresh-admin"));
        assert_eq!(
            throttle.tracked_admins(),
            1,
            "stale entries must be swept past the threshold"
        );
    }

    #[test]
    fn decodes_percent_escapes_and_plus() {
        assert_eq!(percent_decode("a%2Fb%3Dc%2Bd+e"), "a/b=c+d e");
        assert_eq!(percent_decode("%20spaced%20"), " spaced ");
        assert_eq!(percent_decode("plain"), "plain");
    }

    #[test]
    fn invalid_escapes_pass_through_literally() {
        assert_eq!(percent_decode("100%"), "100%");
        assert_eq!(percent_decode("%zz"), "%zz");
        assert_eq!(percent_decode("%2"), "%2");
    }

    #[test]
    fn parse_callback_params_decodes_and_drops_empty() {
        let p = parse_callback_params("code=mo%63k&state=&error=access_denied");
        assert_eq!(p.code.as_deref(), Some("mock"));
        assert_eq!(p.state, None);
        assert_eq!(p.error.as_deref(), Some("access_denied"));
    }

    #[test]
    fn query_of_pasted_prefers_url_query() {
        assert_eq!(
            query_of_pasted("http://127.0.0.1:9/cb?code=a&state=b"),
            "code=a&state=b"
        );
        assert_eq!(query_of_pasted("code=a&state=b"), "code=a&state=b");
        assert_eq!(query_of_pasted("  code=a  "), "code=a");
        assert_eq!(query_of_pasted("not a url at all"), "not a url at all");
    }

    #[test]
    fn query_of_pasted_without_query_is_empty() {
        assert_eq!(query_of_pasted("http://127.0.0.1:9/cb"), "");
    }

    #[test]
    fn complete_input_deserializes_url() {
        let input: CompleteInput = serde_json::from_str(r#"{"url":"http://x/cb?code=a"}"#).unwrap();
        assert_eq!(input.url, "http://x/cb?code=a");
    }

    /// /ship security Low: the provider `error` value is attacker-
    /// controllable; only RFC 6749 codes pass through verbatim.
    #[test]
    fn provider_error_allowlist_passes_rfc_codes() {
        for code in [
            "access_denied",
            "invalid_request",
            "unauthorized_client",
            "unsupported_response_type",
            "invalid_scope",
            "server_error",
            "temporarily_unavailable",
        ] {
            assert_eq!(provider_error_reason(code), code, "{code}");
        }
    }

    #[test]
    fn provider_error_allowlist_genericizes_everything_else() {
        for junk in [
            "",
            "ACCESS_DENIED",
            "access denied",
            "access_denied\nSet-Cookie: evil",
            "x".repeat(500).as_str(),
        ] {
            let shown = provider_error_reason(junk);
            assert!(!shown.contains('\n'), "control chars stripped: {shown:?}");
            assert!(
                shown == "authorization failed" || shown.len() <= 64,
                "junk must collapse generically, got {shown:?}"
            );
        }
    }
}
