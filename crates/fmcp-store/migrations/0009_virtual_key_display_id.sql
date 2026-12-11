-- Rename token_prefix -> display_id (/ship low): the 8-char value was the
-- first 8 chars of the plaintext token (fmk_ + 4 base64url chars of
-- secret). It is now derived from the key UUID (non-secret) at insert
-- time; existing rows keep their stored value (already exposed to admins
-- only) under the new name. copy-then-drop keeps the migration atomic.
ALTER TABLE virtual_keys RENAME COLUMN token_prefix TO display_id;
