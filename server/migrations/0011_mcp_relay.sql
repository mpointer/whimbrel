-- Run ONCE against the live control-plane registry (Mike only). Until it runs, the relay routes answer 503 relay_unavailable.
-- MCP relay (docs/superpowers/specs, MCP relay phase 1): one stable label per device, for the computer's relay address.
-- gen goes up when a label changes hands or its device is revoked; tickets carry it and the relay refuses a lower one.
-- Account deletion tombstones a row (account_id and device_id NULL, released_at set): the name is never reused.
-- A released label (released_at_unix_ms set) returns to the same device within 90 days; a label is never given to another device.
CREATE TABLE IF NOT EXISTS mcp_relay_label (
  label TEXT PRIMARY KEY,
  account_id TEXT,
  device_id TEXT,
  created_at_unix_ms INTEGER NOT NULL,
  released_at_unix_ms INTEGER,
  gen INTEGER NOT NULL DEFAULT 0
);
CREATE UNIQUE INDEX IF NOT EXISTS mcp_relay_label_live ON mcp_relay_label(account_id, device_id) WHERE released_at_unix_ms IS NULL;
