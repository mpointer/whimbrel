-- Run ONCE against the live control-plane registry (Mike only). Until it runs, the relay behaves as before.
-- Start fresh (POST /v1/backup/start_fresh, docs/superpowers/specs/2026-12-07-backups-c6-start-fresh-design.md):
-- when a device joined by recovery enrol, and the account-level claim that stops two calls making two databases.
-- The ALTER is not idempotent: run this file once. The route answers 503 start_fresh_not_available until it has run.
ALTER TABLE device ADD COLUMN recovery_enrolled_at_unix_ms INTEGER;

CREATE TABLE IF NOT EXISTS start_fresh_claim (
  account_id TEXT PRIMARY KEY,
  request_id TEXT NOT NULL,
  claimed_at_unix_ms INTEGER NOT NULL,
  database_name TEXT,
  done_at_unix_ms INTEGER
);
