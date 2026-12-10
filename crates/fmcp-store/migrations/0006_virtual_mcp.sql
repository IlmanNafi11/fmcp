-- Virtual MCP compositions. A VMCP is a named subset of tools from one or
-- more upstream servers, exposed under its own slug (`__<vmcp_slug>__<tool>`).
CREATE TABLE virtual_mcps (
    id TEXT PRIMARY KEY,
    slug TEXT NOT NULL,
    name TEXT NOT NULL,
    description TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE UNIQUE INDEX IF NOT EXISTS idx_virtual_mcps_slug_unique ON virtual_mcps (slug);

-- Per-server tool filter rules of a VMCP. `mode` is include/exclude; include
-- beats exclude at match time (fmcp-core/src/grants.rs). A server without a
-- rule row contributes no tools to the VMCP.
CREATE TABLE virtual_mcp_tools (
    id TEXT PRIMARY KEY,
    vmcp_id TEXT NOT NULL REFERENCES virtual_mcps (id) ON DELETE CASCADE,
    server_id TEXT NOT NULL REFERENCES mcp_servers (id) ON DELETE CASCADE,
    tool_pattern TEXT NOT NULL,
    mode TEXT NOT NULL CHECK (mode IN ('include', 'exclude')),
    UNIQUE (vmcp_id, server_id, tool_pattern, mode)
);

CREATE INDEX IF NOT EXISTS idx_virtual_mcp_tools_vmcp ON virtual_mcp_tools (vmcp_id);
