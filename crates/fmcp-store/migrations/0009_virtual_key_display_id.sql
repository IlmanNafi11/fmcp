-- Rename token_prefix -> display_id and backfill (/ship B4): the old
-- 8-char value was the first 8 chars of the plaintext token (fmk_ + 4
-- base64url chars of secret). New rows derive display_id from the key
-- UUID (non-secret) at insert time; existing rows are backfilled from
-- their id here so no pre-upgrade row keeps a token-derived value under
-- the new name. copy-then-drop keeps the migration atomic; the UPDATE
-- mirrors `VirtualRepo::create_key` exactly (fmk_… + first 4 chars of id).
ALTER TABLE virtual_keys RENAME COLUMN token_prefix TO display_id;
UPDATE virtual_keys SET display_id = 'fmk_…' || substr(id, 1, 4);
