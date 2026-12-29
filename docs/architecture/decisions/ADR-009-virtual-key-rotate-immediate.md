# 9. Rotate a virtual key by minting a replacement and revoking the old key immediately

- Status: accepted
- Date: 2026-12-24
- Deciders: @IlmanNafi11 (project owner)
- Related: [contracts.md](../contracts.md) §21, [data.md](../data.md) → Virtual keys, [diagrams/flow-virtual-key-rotate.svg](../diagrams/flow-virtual-key-rotate.svg), Straye `components.md` → Virtual Key Actions Menu → Rotate

## Context

The Straye row menu adds Rotate with the behaviour "mints a replacement, shows the same one-time Created dialog, and keeps the old key valid for 24 hours". The running gateway authenticates a virtual key by SHA-256 hash lookup and rejects `revoked_at` or an expired `expires_at` (`crates/fmcp-auth/src/virtual_key.rs`); it has no grace-period concept. A 24-hour grace window would need a per-key grace column and a rule that an expired-by-rotation key still authenticates until a deadline, while the UI status must read `Revoked` immediately.

Three facts shaped the decision. The owner answered `rotate_grace: immediate` (no grace window) and `rotate_expiry: inherit_absolute` (the replacement keeps the old key's `expires_at`; a never-expiring key stays never). The old key's grants are stored in `virtual_key_grants` keyed by `key_id`; copying them client-side would be a second write path and would race with edits. The Old key's row must stay for audit (existing revoke semantics keep the row).

## Options

| Option | What it means | Cost | Risk | Reversible |
|---|---|---|---|---|
| Immediate revocation in one transaction (chosen) | One `POST .../rotate` mints a replacement with the same name, grants and absolute `expires_at`, copies the grant rows, revokes the old key (`revoked_at = now`), returns the replacement token once; a confirm dialog names the key | Old clients break on the next request; no grace window | A client still on the old key fails immediately and must be reconfigured with the replacement; rotation needs a confirmation so this is not a one-click accident | Mostly; a grace column could be added later without changing the rotate boundary |
| 24-hour grace window | Old key accepted until `rotated_at + 24h`; replacement shares grants; UI shows old row Revoked | New column, auth gate change, status vs auth divergence, expiry interaction with the grace deadline | Two live credentials for a day; harder incident story if the replacement leaks | Harder to remove once clients rely on overlap |
| Reuse the same key id and replace the hash | Rotate updates `token_hash` in place | Keeps row id and grants | Destroys the audit trail of the old credential and contradicts "key shown once" lineage; in-flight sessions cannot be distinguished | Hard |
| Client-side create + copy grants + revoke | UI reads grants, creates a key without grants, replays grants, revokes old | No backend change | Non-atomic: a failure between calls leaves two live keys or a key with partial grants; races with grant edits | Yes, but the failure modes stay |

## Decision

Rotation is a server-side operation, `POST /api/virtual-keys/{id}/rotate`, that runs in one SQLite `BEGIN IMMEDIATE` transaction: the old key must exist and be Active (`revoked_at IS NULL` and not expired), a conditional `UPDATE` sets the old key's `revoked_at` to now (one winner on concurrent calls), a replacement row is inserted with the same `name`, `expiry_preset`, absolute `expires_at` and grants copied row-for-row, `rotation_count = old.rotation_count + 1`, `rotated_from_id = old.id`, `created_by_email = acting admin`, and a fresh `token_hash`; the response is `201` with the replacement view and plaintext token and `Cache-Control: no-store`. The old key fails authentication on the next gateway request with the existing `401 invalid_api_key`. The row menu shows Rotate only on an Active key and asks for confirmation naming the key before calling the endpoint.

## Consequences

- Easier: one atomic operation, no client-side grant replay, old key cannot stay live by accident, and the old row keeps its audit history with a link to its replacement (`rotated_from_id`).
- Harder: rotation is a breaking cutover for every client using the old key, which is why the confirmation names "The old key stops working immediately" and the Created dialog must be shown right after; there is no overlap window. Rotate on an expired key is rejected with `409 key_not_active`; the fix is to create a new key, not to rotate.
- Forbidden: a grace-period auth rule, reusing the key id for a new token, deleting the old row, copying grants in the browser, or letting a failed transaction revoke the old key without minting the replacement.
- Check: handler tests assert a successful rotate returns 201 with a new token, the old token gets `401 invalid_api_key` on the gateway, grants and absolute `expires_at` match the old key, a second rotate returns `409 key_not_active`, and a forced insert failure leaves the old key active; UI test asserts the confirm copy and the Created dialog swap; flow checked by `check-flow.py` and rendered (`plan.md`).

## Rejected options

- **24-hour grace window**: overridden by the owner (`rotate_grace: immediate`) and adds an auth/status trap with no consumer asking for overlap.
- **In-place hash replacement**: erases the old credential's audit history and breaks lineage.
- **Client-side orchestration**: non-atomic and duplicates the grant write path.
- **Restarting the lifetime on rotation**: overridden by the owner (`rotate_expiry: inherit_absolute`); rotation changes the credential, not its lifetime.
