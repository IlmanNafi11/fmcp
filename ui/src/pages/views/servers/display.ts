import type { AuthMode, ServerStatus, ServerView, Transport } from "../../../api/servers";

/** Transport chip label, exactly the spec's three values. */
export function transportLabel(transport: Transport): string {
  switch (transport) {
    case "streamable_http":
      return "Streamable HTTP";
    case "sse":
      return "SSE";
    case "stdio":
      return "STDIO";
  }
}

/** Card/head meta line: the auth kind in the operator's words. */
export function authLabel(mode: AuthMode): string {
  switch (mode) {
    case "none":
      return "No auth";
    case "api_key":
      return "API key";
    case "oauth2_client_credentials":
      return "OAuth client credentials";
    case "oauth2_code":
      return "OAuth account";
  }
}

/**
 * Status line, spec wording: `Connected · N tools`, else the supervisor's
 * own word (`Connecting`, `Reconnecting · attempt N`, `Needs re-auth`,
 * `Failed`). `Disabled` is the muted variant. The dot beside it is
 * redundant (`docs/design/specs/servers.md` → Accessibility).
 */
export function statusText(status: ServerStatus): string {
  switch (status.status) {
    case "connected":
      return `Connected · ${status.tools} tools`;
    case "reconnecting":
      return `Reconnecting · attempt ${status.attempt}`;
    case "needs_reauth":
      return "Needs re-auth";
    case "failed":
      return "Failed";
    case "connecting":
      return "Connecting";
    case "disabled":
      return "Disabled";
  }
}

/** Tone of the status line, driving dot and text colour. */
export function statusTone(status: ServerStatus): "ok" | "busy" | "error" | "muted" {
  switch (status.status) {
    case "connected":
      return "ok";
    case "connecting":
    case "reconnecting":
      return "busy";
    case "needs_reauth":
    case "failed":
      return "error";
    case "disabled":
      return "muted";
  }
}

/**
 * The gateway endpoint for one server: the API's `base_url` when the
 * deployment sets `public_base_url`, else the same path on the origin the
 * console is served from. Never the upstream URL.
 */
export function gatewayEndpoint(server: Pick<ServerView, "base_url" | "slug">, origin: string): string {
  const base = (server.base_url ?? `${origin.replace(/\/+$/, "")}/mcp/${server.slug}`).replace(
    /\/+$/,
    "",
  );
  return base;
}

/** Visual shortening only: the card drops the scheme, the value copied keeps it. */
export function shortEndpoint(endpoint: string): string {
  return endpoint.replace(/^https?:\/\//, "");
}

/**
 * Menu visibility per the spec: Tools needs an enabled server; Authorize
 * belongs to an OAuth2-code server; Disconnect to any server holding a
 * credential (OAuth grant or API key).
 *
 * The spec also hides Authorize "once an account is connected", but the
 * summary the page receives carries presence flags only (`has_api_key`,
 * `has_oauth_client_secret`, `oauth_client_id`) and no OAuth-grant flag, so
 * a connected row cannot be told apart from one whose grant expired
 * mid-session. Authorize therefore stays available for every OAuth2-code
 * server, which is also the re-authorize path. [INFERENCE: adding a
 * `has_oauth_grant` flag to `AuthSummary` would let this match the spec.]
 */
export function menuCapabilities(server: ServerView): {
  tools: boolean;
  authorize: boolean;
  disconnect: boolean;
} {
  return {
    tools: server.enabled,
    authorize: server.auth_mode === "oauth2_code",
    disconnect: server.auth_mode !== "none",
  };
}
