-- Backfill display_id from the key UUID (/ship B4): 0009 renamed
-- token_prefix -> display_id but left token-derived values (the first
-- 8 chars of the plaintext token: fmk_ + 4 base64url chars of secret)
-- in place for pre-existing rows. Rewrite every row's display_id from
-- its id so no row keeps a token-derived value under the new name. The
-- derivation mirrors `VirtualRepo::create_key` exactly (fmk_… + first
-- 4 chars of the UUID). This is a separate migration (not an in-place
-- edit of 0009) because sqlx verifies migration checksums: any
-- database that already applied 0009 must keep passing validation.
UPDATE virtual_keys SET display_id = 'fmk_…' || substr(id, 1, 4);
