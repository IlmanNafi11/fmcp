/**
 * Post-login redirect target resolution (pure).
 *
 * `?next=` arrives from the URL bar, so it is attacker-controllable:
 * only same-app absolute paths are honored. Protocol-relative
 * (`//evil.com`), backslash-relative (`/\evil.com`), URL-scheme
 * (`javascript:…`) and whitespace/control-prefixed values all fall
 * back to home. An optional router basename prefix (`/workspace`)
 * is stripped so react-router resolves the remainder relatively,
 * and targets pointing back at `/login` normalize to home so login
 * cannot re-enter itself (stale bookmarks from the old bounce loop).
 */
export function safeNextTarget(raw: string | null | undefined): string {
  if (raw === null || raw === undefined) return "/";
  // Leading whitespace/control and scheme-like values are rejected
  // before any prefix handling: browsers trim C0 controls and
  // spaces when parsing `href`s, so " \t//evil" must not sneak past.
  if (/^[\s\u0000-\u001f\u007f]/.test(raw)) return "/";
  if (!raw.startsWith("/") || raw.startsWith("//") || raw.startsWith("/\\")) {
    return "/";
  }
  // Strip the router basename when present (exact segment only:
  // "/workspace" itself maps home; "/workspacefoo" is not stripped).
  const stripped =
    raw === "/workspace"
      ? "/"
      : raw.startsWith("/workspace/")
        ? raw.slice("/workspace".length) || "/"
        : raw;
  // Re-validate AFTER the strip: "/workspace//evil.com" passes the raw
  // pre-checks above but strips to a protocol-relative path.
  if (stripped.startsWith("//") || stripped.startsWith("/\\")) {
    return "/";
  }
  if (
    stripped === "/login" ||
    stripped.startsWith("/login?") ||
    stripped.startsWith("/login#") ||
    stripped.startsWith("/login/")
  ) {
    return "/";
  }
  return stripped;
}
