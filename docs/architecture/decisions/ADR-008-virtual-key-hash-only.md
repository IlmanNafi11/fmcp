# 8. Keep virtual keys hash-only and remove the table copy action

- Status: accepted
- Date: 2026-12-24
- Deciders: @IlmanNafi11 (project owner)
- Related: [contracts.md](../contracts.md) §16–22, [data.md](../data.md) → Virtual keys, [domain.md](../domain.md) → Virtual key pass, Straye `design-project/docs/design/specs/virtual-keys.md` → What must not change, `components.md` → Virtual Key Actions Menu

## Context

The issue asks for a copy button in the Virtual Keys data table that copies the un-masked key value, while keeping the table masked and never offering a reveal. The Straye spec states the opposite of what that requires: "copy copies nothing, because a stored key cannot be recovered; the button explains by tooltip 'Only the last 4 characters are stored'", and its "What must not change" section says the Created dialog is the only surface that ever holds the plaintext.

The running schema agrees with the spec, not the issue: `crates/fmcp-store/migrations/0007_virtual_keys.sql` stores `token_hash` (SHA-256) and `token_prefix`, and `0009`/`0010` deliberately replaced the token-derived prefix with a UUID-derived `display_id` so no token material remains in the database. `fmcp_core::crypto::generate_virtual_key` returns the token once and the store persists only its hash; there is no encryption key column or recovery path. Copying the real value from the table therefore requires either storing recoverable secret material or breaking the "only a hash is stored" invariant.

The owner was asked to choose between encrypting keys at rest (with the existing master `Crypto` key) and keeping hash-only with copy only in the one-time Created dialog. The answer was `create_only` (Owner answer 2026-12-24).

## Options

| Option | What it means | Cost | Risk | Reversible |
|---|---|---|---|---|
| Hash-only, no table copy (chosen) | Table shows the non-secret mask with no copy control; the Created dialog is the only copy surface; a lost key is revoked and replaced | The issue's table-copy requirement is overridden; admins must save a key at creation time (or rotate it) | An admin who loses a key repeats create/rotate, which always works; no secret at rest | Yes, but later reversal needs a migration and a security review |
| Encrypt the key at rest | Add an encrypted-token column sealed with `Crypto`; a copy endpoint decrypts server-side with `no-store`; legacy hash-only rows are uncopyable until rotated | Migration, new secret-bearing column, new read endpoint, key-rotation story for the master key | Widens the blast radius of the master key and of a SQLite file leak; new recovery-shaped surface contradicts the one-time warning | Hard once clients and backups hold ciphertext |
| Show the key again only in the same session | Keep plaintext in browser memory for the session | None on the server; copied out of the page anyway | Reload loses it; session-local secrets are not a recovery model and invite a reveal endpoint | Yes |

## Decision

Virtual keys stay hash-only. The database stores `token_hash` and the non-secret UUID-derived `display_id`; no plaintext, ciphertext, or token tail of the `fmk_` secret is persisted. The plaintext exists only in the `POST /api/virtual-keys` and `POST /api/virtual-keys/{id}/rotate` responses (`Cache-Control: no-store`) and inside the one-time Created dialog. The Virtual Keys table renders the mask `fmk_••••••••••••<last 4 of display_id>` and carries no copy button; the mask is text, not a control. Copy lives in the Created dialog (`Copy` / `Copy and close`), which blocks Escape and scrim dismissal until the key has been copied at least once.

## Consequences

- Easier: the stored database never contains a recoverable credential; the one-time warning is true; the recent `0009`/`0010` invariant (no token material in `display_id`) is preserved.
- Harder: the issue's "copy the un-masked value from the data table" is not built, and a reviewer must read this ADR plus `constraints.md` → Resolved questions to see it was deliberate. Admins who lose a key must rotate it (`ADR-009`), which is now a single menu action.
- Forbidden: a reveal endpoint, any column holding the token or its tail, copy on the table row, and a "show again" action in the row menu.
- Check: store tests assert only `token_hash` and UUID-derived `display_id` are persisted; UI test asserts the table row has no copy button and rendered text never contains a token; handler test asserts `GET /api/virtual-keys` response carries no `token` field.

## Rejected options

- **Encrypt at rest and copy from the table**: rejected by the owner (`copy_storage: create_only`); it stores recoverable credentials and adds an unrecoverable legacy-rows caveat for a requirement the one-time warning already contradicts.
- **Session-local plaintext**: rejected because it still requires a reveal surface and fails after reload.
- **Keep the Straye inert copy button with the tooltip**: rejected because the owner asked for copy to actually work somewhere; the working copy belongs in the Created dialog, and a dead button in every row would mislead.
