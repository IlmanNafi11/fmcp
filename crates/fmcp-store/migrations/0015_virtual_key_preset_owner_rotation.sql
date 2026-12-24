-- Virtual key expiry preset, owner and rotation lineage (ADR-008,
-- ADR-009, ADR-010). Additive and nullable/defaulted only: rows created
-- before this migration read expiry_preset = NULL, created_by_email =
-- NULL, rotation_count = 0 and rotated_from_id = NULL, and keep
-- authenticating and carrying their grants exactly as before.
ALTER TABLE virtual_keys ADD COLUMN expiry_preset TEXT
    CHECK (expiry_preset IN ('30d', '90d', '1y', 'never'));
ALTER TABLE virtual_keys ADD COLUMN created_by_email TEXT;
ALTER TABLE virtual_keys ADD COLUMN rotation_count INTEGER NOT NULL DEFAULT 0;
ALTER TABLE virtual_keys ADD COLUMN rotated_from_id TEXT;
