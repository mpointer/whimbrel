-- Run ONCE against the live control-plane registry BEFORE deploying the version that reads these (Mike only).
-- Hosted backups and account recovery (docs/superpowers/specs/2026-11-29-backups-restore-design.md, phase 2).
-- Additive: new tables and indexes only, and every statement is IF NOT EXISTS, so a re-run is harmless.
-- The server holds ciphertext in R2 and the locked recovery blob here; it never holds a key.
CREATE TABLE IF NOT EXISTS backup_account (
  account_id TEXT PRIMARY KEY,
  recovery_blob TEXT,
  verifier_public_key TEXT,
  recovery_version INTEGER,
  recovery_updated_at_unix_ms INTEGER,
  recovery_fail_count INTEGER NOT NULL DEFAULT 0,
  recovery_fail_window_unix_ms INTEGER NOT NULL DEFAULT 0,
  last_backup_at_unix_ms INTEGER,
  bytes_stored INTEGER NOT NULL DEFAULT 0,
  last_gc_at_unix_ms INTEGER NOT NULL DEFAULT 0,
  stale7_notified_at_unix_ms INTEGER,
  stale30_notified_at_unix_ms INTEGER,
  lapse_notified_at_unix_ms INTEGER,
  lapse_final_notified_at_unix_ms INTEGER,
  bytes_pending INTEGER NOT NULL DEFAULT 0,
  upload_session_id TEXT,
  upload_device_id TEXT,
  upload_session_expires_unix_ms INTEGER,
  recovery_set_by_device TEXT
);

CREATE TABLE IF NOT EXISTS backup_series (
  id TEXT PRIMARY KEY,
  account_id TEXT NOT NULL,
  created_at_unix_ms INTEGER NOT NULL,
  last_upload_at_unix_ms INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS backup_series_account ON backup_series(account_id);

CREATE TABLE IF NOT EXISTS backup_snapshot (
  id TEXT PRIMARY KEY,
  account_id TEXT NOT NULL,
  series_id TEXT NOT NULL,
  kind TEXT NOT NULL DEFAULT 'daily',
  created_at_unix_ms INTEGER NOT NULL,
  verified_at_unix_ms INTEGER,
  retired_at_unix_ms INTEGER,
  keep_until_unix_ms INTEGER,
  bytes INTEGER NOT NULL DEFAULT 0,
  chunk_count INTEGER NOT NULL DEFAULT 0,
  chunk_ids TEXT NOT NULL DEFAULT ''
);
CREATE INDEX IF NOT EXISTS backup_snapshot_account ON backup_snapshot(account_id, series_id);

CREATE TABLE IF NOT EXISTS backup_purge (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  account_id TEXT NOT NULL,
  kind TEXT NOT NULL CHECK(kind IN ('account','retired')),
  due_at_unix_ms INTEGER NOT NULL,
  sweeps_left INTEGER NOT NULL DEFAULT 1,
  created_at_unix_ms INTEGER NOT NULL,
  old_recovery_blob TEXT,
  old_verifier_public_key TEXT,
  old_recovery_version INTEGER
);
CREATE INDEX IF NOT EXISTS backup_purge_due ON backup_purge(due_at_unix_ms);

CREATE TABLE IF NOT EXISTS backup_challenge (
  nonce_hash TEXT PRIMARY KEY,
  account_id TEXT NOT NULL,
  device_public_key TEXT NOT NULL,
  expires_at_unix_ms INTEGER NOT NULL
);
