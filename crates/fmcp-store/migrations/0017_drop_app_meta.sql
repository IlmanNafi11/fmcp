-- Drop app_meta: the table and its Store::get_meta/set_meta accessors had no
-- production reader or writer (audit D12). Every other table and row stays.
DROP TABLE app_meta;
